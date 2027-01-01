//! Check an explicitly approved set of Rust sources to disposable metadata.
//! The child sees private copies, never the project or toolchain in place.
use super::{
    close_extra_fds, hash, reap, Input, Pin, Snapshot, Toolchain, Validation, DENIED, FAILED,
    POISONED, PROFILE, TIMEOUT,
};
use crate::error::Result;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs,
    io::Read,
    os::{
        fd::AsRawFd,
        unix::{
            fs::{DirBuilderExt, MetadataExt},
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::Ordering,
    time::{Duration, Instant},
};
const SOURCE_MAX: u64 = 64 * 1024;
const TOTAL_SOURCE_MAX: u64 = 512 * 1024;
const MAX_FILES: usize = 32;
const META_MAX: u64 = 160 * 1024 * 1024;
const OUT_MAX: u64 = 8 * 1024 * 1024;
// rustc's JSON also contains rendered source text, arbitrary paths and
// suggestion replacements. Retain only a small bounded subset for the owner.
const DIAGNOSTIC_RAW_LIMIT: usize = 64 * 1024;
const DIAGNOSTIC_COUNT: usize = 12;
const DIAGNOSTIC_MESSAGE_CHARS: usize = 240;
const CHECK_PROFILE: &str = r#"
;; Compiler-created metadata and temporary directory only. Never map these executable.
(allow file-write* (subpath (param "OUTPUT")))
(deny file-map-executable (subpath (param "OUTPUT")))
"#;
const fn target() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "aarch64-apple-darwin"
    } else {
        "x86_64-apple-darwin"
    }
}
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Lib,
    Bin,
}
impl Kind {
    fn label(self) -> &'static str {
        match self {
            Self::Lib => "lib",
            Self::Bin => "bin",
        }
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in super::super) struct Spec {
    entry: String,
    files: Vec<String>,
    kind: Kind,
}
impl Default for Spec {
    fn default() -> Self {
        Self {
            entry: "src/lib.rs".into(),
            files: vec!["src/lib.rs".into()],
            kind: Kind::Lib,
        }
    }
}
fn source_path(raw: &str) -> bool {
    if raw.len() > 200 || !raw.starts_with("src/") || !raw.ends_with(".rs") {
        return false;
    }
    let parts: Vec<_> = raw.split('/').collect();
    (2..=10).contains(&parts.len())
        && parts.iter().all(|p| {
            !p.is_empty()
                && *p != "."
                && *p != ".."
                && !p.starts_with('.')
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.')
        })
}
impl Spec {
    pub(in super::super) fn verify(&self) -> Result<()> {
        if self.files.is_empty()
            || self.files.len() > MAX_FILES
            || !source_path(&self.entry)
            || !self.files.contains(&self.entry)
        {
            return Err(DENIED);
        }
        let mut folded = BTreeSet::new();
        for p in &self.files {
            if !source_path(p) || !folded.insert(p.to_ascii_lowercase()) {
                return Err(DENIED);
            }
        }
        Ok(())
    }
}
#[derive(Default)]
struct DiagnosticCapture {
    raw: Vec<u8>,
    truncated: bool,
}
impl DiagnosticCapture {
    fn append(&mut self, bytes: &[u8]) {
        let n = bytes.len().min(DIAGNOSTIC_RAW_LIMIT - self.raw.len());
        self.raw.extend_from_slice(&bytes[..n]);
        self.truncated |= n != bytes.len();
    }
    fn finish(mut self, passed: bool, snapshot: &Path, paths: &[String]) -> CheckOutcome {
        let mut diagnostics = Vec::new();
        // Ignore trailing partial JSON after the capture cap. rustc emits
        // newline-delimited objects; no unstructured output is published.
        for bytes in self.raw.split_inclusive(|&b| b == b'\n') {
            if self.truncated && !bytes.ends_with(b"\n") {
                break;
            }
            let Ok(v) = serde_json::from_slice::<Value>(bytes) else {
                continue;
            };
            let Some(level @ ("error" | "warning")) = v["level"].as_str() else {
                continue;
            };
            if v["$message_type"] != "diagnostic" {
                continue;
            }
            let Some(raw_message) = v["message"].as_str() else {
                continue;
            };
            if diagnostics.len() == DIAGNOSTIC_COUNT {
                self.truncated = true;
                break;
            }
            let (message, short) = diagnostic_message(raw_message);
            self.truncated |= short;
            let code = v["code"]["code"].as_str().filter(|s| {
                let b = s.as_bytes();
                b.len() == 5 && b[0] == b'E' && b[1..].iter().all(u8::is_ascii_digit)
            });
            let location = v["spans"].as_array().and_then(|spans| {
                spans.iter().find_map(|span| {
                    if span["is_primary"] != true {
                        return None;
                    }
                    let file = span["file_name"].as_str()?;
                    // Never publish the path from the child. Return only an
                    // exact path from the already approved source manifest.
                    let path = paths.iter().find(|p| {
                        file == p.as_str()
                            || Path::new(file) == Path::new("project").join(p)
                            || Path::new(file) == snapshot.join("project").join(p)
                    })?;
                    let line = span["line_start"]
                        .as_u64()
                        .filter(|n| (1..=1_000_000).contains(n))?;
                    let column = span["column_start"]
                        .as_u64()
                        .filter(|n| (1..=1_000_000).contains(n))?;
                    Some(json!({"path":path,"line":line,"column":column}))
                })
            });
            diagnostics
                .push(json!({"level":level,"code":code,"message":message,"location":location}));
        }
        CheckOutcome {
            passed,
            diagnostics,
            diagnostics_truncated: self.truncated,
        }
    }
}
fn diagnostic_message(raw: &str) -> (String, bool) {
    // Drop controls, invisible formatting/bidi characters and any
    // path-looking token; the relative location is emitted separately.
    // In particular never reveal the staging or toolchain absolute path.
    let safe: String = raw
        .chars()
        .map(|c| {
            if c.is_control()
                || matches!(c, '\u{00ad}' | '\u{061c}' | '\u{180e}' |
                    '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' |
                    '\u{2060}'..='\u{206f}' | '\u{feff}')
            {
                ' '
            } else {
                c
            }
        })
        .collect();
    let redacted = safe
        .split_whitespace()
        .map(|word| {
            if word.contains('/') || word.contains('\\') {
                "[путь скрыт]"
            } else {
                word
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    let mut chars = redacted.chars();
    let short = chars.by_ref().take(DIAGNOSTIC_MESSAGE_CHARS).collect();
    (short, chars.next().is_some())
}
pub(in super::super) struct CheckOutcome {
    pub(in super::super) passed: bool,
    pub(in super::super) diagnostics: Vec<Value>,
    pub(in super::super) diagnostics_truncated: bool,
}
pub(in super::super) struct Check {
    version: Validation,
    dirs: Vec<Pin>,
    metadata: Vec<Input>,
    sources: Vec<Input>,
    entry: String,
    kind: Kind,
    source_digest: String,
    digest: String,
}
impl Check {
    pub(in super::super) fn new(project: &Pin, tc: &Toolchain, spec: Spec) -> Result<Self> {
        if !cfg!(target_os = "macos") || !cfg!(any(target_arch = "aarch64", target_arch = "x86_64"))
        {
            return Err(FAILED);
        }
        project.verify()?;
        spec.verify()?;
        let mut files = spec.files;
        files.sort();
        let mut source_dirs = BTreeSet::new();
        let mut dirs = Vec::new();
        let mut sources = Vec::new();
        let mut total_source = 0u64;
        let mut source_digest = Sha256::new();
        source_digest.update(spec.kind.label().as_bytes());
        source_digest.update([0]);
        source_digest.update(spec.entry.as_bytes());
        source_digest.update([0]);
        for rel in files {
            let path = Path::new(&rel);
            for parent in path
                .ancestors()
                .skip(1)
                .filter(|p| !p.as_os_str().is_empty())
            {
                if source_dirs.insert(parent.to_owned()) {
                    dirs.push(Pin::open(&project.path.join(parent), true, false)?);
                }
            }
            let file = Pin::open_checked(&project.path.join(path), false, false, false)?;
            total_source = total_source.checked_add(file.stamp.2).ok_or(DENIED)?;
            if file.stamp.2 == 0 || file.stamp.2 > SOURCE_MAX || total_source > TOTAL_SOURCE_MAX {
                return Err(DENIED);
            }
            let h = hash(&file)?;
            source_digest.update(rel.as_bytes());
            source_digest.update([0]);
            source_digest.update(h);
            sources.push(Input {
                pin: file,
                rel: Path::new("project").join(path),
                digest: h,
            });
        }
        let version = Validation::new(tc)?;
        let rustlib = Pin::open(&version.lib.path.join("rustlib"), true, true)?;
        let platform = Pin::open(&rustlib.path.join(target()), true, true)?;
        let lib = Pin::open(&platform.path.join("lib"), true, true)?;
        let base = Path::new("lib/rustlib").join(target()).join("lib");
        let mut names = Vec::new();
        for (i, e) in fs::read_dir(&lib.path)?.enumerate() {
            if i >= 160 {
                return Err(DENIED);
            }
            let name = e?.file_name().into_string().map_err(|_| DENIED)?;
            if name.ends_with(".rmeta") {
                let (stem, h) = name
                    .strip_suffix(".rmeta")
                    .and_then(|n| n.strip_prefix("lib"))
                    .and_then(|n| n.rsplit_once('-'))
                    .ok_or(DENIED)?;
                if stem.is_empty()
                    || stem.len() > 48
                    || !stem
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
                    || !crate::projects::hex_lower(h, 16, 16)
                {
                    return Err(DENIED);
                }
                names.push(name);
            }
        }
        if names.is_empty() || names.len() > 64 {
            return Err(FAILED);
        }
        names.sort();
        let mut digest = Sha256::new();
        digest.update(version.digest().as_bytes());
        let mut total = 0u64;
        let mut metadata = Vec::new();
        for name in names {
            let file = Pin::open_checked(&lib.path.join(&name), false, true, false)?;
            total = total.checked_add(file.stamp.2).ok_or(DENIED)?;
            if total > META_MAX {
                return Err(DENIED);
            }
            let h = hash(&file)?;
            digest.update(name.as_bytes());
            digest.update([0]);
            digest.update(h);
            metadata.push(Input {
                pin: file,
                rel: base.join(name),
                digest: h,
            });
        }
        dirs.extend([rustlib, platform, lib]);
        for dir in &dirs {
            dir.verify()?
        }
        for source in &sources {
            source.pin.verify()?;
        }
        project.verify()?;
        Ok(Self {
            version,
            dirs,
            metadata,
            sources,
            entry: spec.entry,
            kind: spec.kind,
            source_digest: crate::hex(&source_digest.finalize()),
            digest: crate::hex(&digest.finalize()),
        })
    }
    pub(in super::super) fn manifest(&self) -> Value {
        let files = self
            .sources
            .iter()
            .map(|s| {
                json!({"path":s.rel.strip_prefix("project").expect("fixed prefix"),
            "sha256":crate::hex(&s.digest)})
            })
            .collect::<Vec<_>>();
        json!({"entry":self.entry,"kind":self.kind.label(),"files":files,
            "source_sha256":self.source_digest,"toolchain_sha256": self.digest})
    }
    pub(in super::super) fn run(self) -> Result<CheckOutcome> {
        if POISONED.load(Ordering::Acquire) {
            return Err(FAILED);
        }
        for p in &self.dirs {
            p.verify()?
        }
        self.version.lib.verify()?;
        let snap = Snapshot::new()?;
        let rustlib = snap.path.join("lib/rustlib");
        let platform = rustlib.join(target());
        let out = snap.path.join("out");
        for p in [&rustlib, &platform, &platform.join("lib"), &out] {
            fs::DirBuilder::new().mode(0o700).create(p)?;
        }
        let mut copied_dirs = BTreeSet::<PathBuf>::new();
        for source in &self.sources {
            let mut relative = Vec::new();
            for parent in source
                .rel
                .ancestors()
                .skip(1)
                .filter(|p| !p.as_os_str().is_empty())
            {
                relative.push(parent);
            }
            for parent in relative.into_iter().rev() {
                if copied_dirs.insert(parent.to_owned()) {
                    fs::DirBuilder::new()
                        .mode(0o700)
                        .create(snap.path.join(parent))?;
                }
            }
        }
        for input in self
            .version
            .inputs
            .iter()
            .chain(self.metadata.iter())
            .chain(self.sources.iter())
        {
            input.copy(&snap.path)?;
        }
        for p in &self.dirs {
            p.verify()?
        }
        self.version.lib.verify()?;
        for source in &self.sources {
            source.pin.verify()?;
        }
        let paths = self
            .sources
            .iter()
            .map(|source| {
                source
                    .rel
                    .strip_prefix("project")
                    .expect("fixed source prefix")
                    .to_string_lossy()
                    .into_owned()
            })
            .collect::<Vec<_>>();
        run_compiler(&snap, &out, &self.entry, self.kind, &paths)
    }
}
#[cfg(target_os = "macos")]
fn within_memory(pid: u32) -> Option<bool> {
    let mut info = std::mem::MaybeUninit::<libc::proc_taskinfo>::uninit();
    let size = std::mem::size_of::<libc::proc_taskinfo>() as i32;
    unsafe {
        if libc::proc_pidinfo(
            pid as i32,
            libc::PROC_PIDTASKINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        ) != size
        {
            return None;
        }
        Some(info.assume_init().pti_resident_size <= 512 * 1024 * 1024)
    }
}
#[cfg(not(target_os = "macos"))]
fn within_memory(_: u32) -> Option<bool> {
    None
}
fn run_compiler(
    snap: &Snapshot,
    out: &Path,
    entry: &str,
    kind: Kind,
    paths: &[String],
) -> Result<CheckOutcome> {
    snap.verify()?;
    let tool = snap.path.join("bin/rustc");
    let mut cmd = Command::new("/usr/bin/sandbox-exec");
    cmd.arg("-D")
        .arg(format!("SNAPSHOT={}", snap.path.display()))
        .arg("-D")
        .arg(format!("TOOL={}", tool.display()))
        .arg("-D")
        .arg(format!("OUTPUT={}", out.display()))
        .arg("-p")
        .arg(format!("{PROFILE}{CHECK_PROFILE}"))
        .arg(&tool)
        .args([
            "--edition=2021",
            "--crate-name",
            "lyra_checked",
            "--crate-type",
            kind.label(),
            "--emit=metadata",
            "--cap-lints=allow",
            "--error-format=json",
            "--sysroot",
        ])
        .arg(&snap.path)
        .arg("-o")
        .arg(out.join("result.rmeta"))
        .arg(snap.path.join("project").join(entry))
        .env_clear()
        .env("TMPDIR", out)
        .current_dir(out)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    close_extra_fds(&mut cmd)?;
    unsafe {
        cmd.pre_exec(|| {
            libc::umask(0o077);
            for (kind, max) in [
                (libc::RLIMIT_CPU, 4u64),
                (libc::RLIMIT_FSIZE, OUT_MAX),
                (libc::RLIMIT_CORE, 0),
                (libc::RLIMIT_NOFILE, 128),
            ] {
                let bound = libc::rlimit {
                    rlim_cur: max as _,
                    rlim_max: max as _,
                };
                if libc::setrlimit(kind, &bound) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    let mut child = cmd.spawn()?;
    let deadline = Instant::now() + TIMEOUT;
    let result = (|| -> Result<CheckOutcome> {
        let mut stderr = child.stderr.take().ok_or(FAILED)?;
        let fd = stderr.as_raw_fd();
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            return Err(FAILED);
        }
        let mut capture = DiagnosticCapture::default();
        let mut buffer = [0; 8192];
        let mut exit = None;
        let mut eof = false;
        let status = loop {
            if !eof {
                match stderr.read(&mut buffer) {
                    Ok(0) => eof = true,
                    Ok(n) => capture.append(&buffer[..n]),
                    Err(e)
                        if matches!(
                            e.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                        ) => {}
                    Err(_) => return Err(FAILED),
                }
            }
            if exit.is_none() {
                exit = child.try_wait()?;
            }
            if let Some(status) = exit {
                if eof {
                    break status;
                }
            } else {
                // Resident memory is observed on macOS, not a hard address-space quota.
                match within_memory(child.id()) {
                    Some(true) => {}
                    Some(false) => return Err(FAILED),
                    None => {
                        // Task info may disappear just before waitpid sees exit.
                        exit = child.try_wait()?;
                        if exit.is_none() {
                            if child.kill().is_ok() {
                                exit = Some(child.wait()?);
                            } else {
                                exit = child.try_wait()?;
                                if exit.is_none() {
                                    return Err(FAILED);
                                }
                            }
                        }
                    }
                }
            }
            if Instant::now() >= deadline {
                return Err(FAILED);
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        if !status.success() {
            #[cfg(test)]
            eprintln!("synthetic compiler status {status:?}");
            return if status.code() == Some(1) {
                Ok(capture.finish(false, &snap.path, paths))
            } else {
                Err(FAILED)
            };
        }
        let pin = Pin::open_checked(&out.join("result.rmeta"), false, true, false)?;
        // rustc --crate-type bin --emit=metadata writes a zero-byte artifact
        // after type checking. There is intentionally no binary or rlib output.
        if matches!(kind, Kind::Bin) {
            pin.verify()?;
            return if pin.stamp.2 == 0 {
                Ok(capture.finish(true, &snap.path, paths))
            } else {
                Err(FAILED)
            };
        }
        #[cfg(test)]
        eprintln!("artifact size {}", pin.stamp.2);
        if pin.stamp.2 < 16 || pin.stamp.2 > OUT_MAX {
            return Err(FAILED);
        }
        let mut prefix = [0u8; 4];
        (&pin.fd).read_exact(&mut prefix)?;
        if &prefix != b"rust" || pin.fd.metadata()?.nlink() != 1 {
            return Err(FAILED);
        }
        pin.verify()?;
        Ok(capture.finish(true, &snap.path, paths))
    })();
    reap(&mut child)?;
    snap.verify()?;
    result
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::super::super::{Approval, Plans, Prepared, Request};
    use super::*;
    use crate::projects::Project;
    use serde_json::json;
    #[test]
    fn exact_source_spec_rejects_non_rust_and_aliases() {
        for (entry, files) in [
            ("../lib.rs", vec!["../lib.rs"]),
            ("src/lib.rs", vec!["src/../lib.rs", "src/lib.rs"]),
            ("src/lib.rs", vec!["src/lib.rs", "src/LIB.rs"]),
            ("src/lib.rs", vec!["src/lib.rs", "src/.env.rs"]),
            ("src/lib.rs", vec!["src/lib.rs", "/private/fixture.rs"]),
            ("src/lib.rs", vec!["src/other.rs"]),
            ("src/lib.rs", vec!["src/lib.rs", "Cargo.toml"]),
        ] {
            assert!(Spec {
                entry: entry.into(),
                files: files.into_iter().map(str::to_owned).collect(),
                kind: Kind::Lib
            }
            .verify()
            .is_err());
        }
        assert!(Spec {
            entry: "src/main.rs".into(),
            files: vec!["src/main.rs".into(), "src/nested/mod.rs".into()],
            kind: Kind::Bin
        }
        .verify()
        .is_ok());
    }
    #[test]
    fn diagnostic_output_is_bounded_and_contains_only_approved_locations() {
        let snap = Path::new("/private/tmp/synthetic");
        let paths = vec!["src/lib.rs".into()];
        let line = |message: &str, file: &str| {
            let value = json!({"$message_type":"diagnostic","message":message,"level":"error",
                "code":{"code":"E0308"},"spans":[{"is_primary":true,"file_name":file,"line_start":3,"column_start":6,
                "text":[{"text":"private source line"}]}],"rendered":"private rendered","children":[{"message":"private child"}]});
            format!("{value}\n")
        };
        let mut capture = DiagnosticCapture::default();
        capture.append(
            line(
                "mismatched types /Users/private/account.rs \u{202e}",
                "/private/tmp/synthetic/project/src/lib.rs",
            )
            .as_bytes(),
        );
        capture.append(line("unknown file path", "/Users/private/unapproved.rs").as_bytes());
        for _ in 0..30 {
            capture.append(line("repeated", "src/lib.rs").as_bytes());
        }
        let result = capture.finish(false, snap, &paths);
        assert!(!result.passed && result.diagnostics_truncated);
        assert_eq!(result.diagnostics.len(), DIAGNOSTIC_COUNT);
        assert_eq!(
            result.diagnostics[0],
            json!({"level":"error","code":"E0308","message":"mismatched types [путь скрыт]",
            "location":{"path":"src/lib.rs","line":3,"column":6}})
        );
        assert!(result.diagnostics[1]["location"].is_null());
        let shown = serde_json::to_string(&result.diagnostics).unwrap();
        for secret in [
            "/Users",
            "/private/tmp",
            "private source",
            "private rendered",
            "private child",
            "\u{202e}",
        ] {
            assert!(!shown.contains(secret), "{secret}");
        }
        let mut capture = DiagnosticCapture::default();
        capture.append(&vec![b'x'; DIAGNOSTIC_RAW_LIMIT + 20]);
        assert_eq!(capture.raw.len(), DIAGNOSTIC_RAW_LIMIT);
        let result = capture.finish(false, snap, &paths);
        assert!(result.diagnostics_truncated && result.diagnostics.is_empty());
        let (msg, truncated) = diagnostic_message(&"x".repeat(DIAGNOSTIC_MESSAGE_CHARS + 1));
        assert!(truncated && msg.len() == DIAGNOSTIC_MESSAGE_CHARS);
    }
    #[test]
    #[ignore = "explicit trusted toolchain, offline sandbox, disposable sources"]
    fn bounded_multi_file_check_actual_owner_workflow() {
        let tc = std::path::PathBuf::from(
            std::env::var_os("LYRA_PROBE_TEST_ROOT").expect("explicit selected toolchain"),
        );
        let root = Snapshot::new().unwrap();
        let project_path = root.path.join("project");
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&project_path)
            .unwrap();
        fs::DirBuilder::new()
            .mode(0o700)
            .create(project_path.join("src"))
            .unwrap();
        let m = fs::metadata(&project_path).unwrap();
        let key = "0123456789abcdef";
        let project = Project {
            key: key.into(),
            root: project_path.to_str().unwrap().into(),
            name: "synthetic".into(),
            target: "/home/ubuntu/projects/synthetic".into(),
            identity: [m.dev(), m.ino()],
            shared: false,
        };
        let m = fs::metadata(&tc).unwrap();
        let identity = (m.dev(), m.ino());
        let src = project_path.join("src/lib.rs");
        let module = project_path.join("src/math.rs");
        fs::write(project_path.join("src/hidden.rs"), "pub fn hidden() {}").unwrap();
        fs::write(&module, "pub fn twice(x:i32)->i32{x*2}").unwrap();
        let mut plans = Plans::default();
        for (code, kind) in [
            ("mod math; pub fn double(x:i32)->i32{math::twice(x)}", "ok"),
            ("pub fn bad() -> i32 { false }", "fail"),
            (
                "compile_error!(\"private /Users/synthetic/private.rs\");",
                "redacted",
            ),
            (
                "mod hidden; pub fn missing() { hidden::hidden(); }",
                "hidden",
            ),
            ("mod math; fn main() { let _ = math::twice(2); }", "bin"),
            ("mod math; pub fn before() {}", "changed"),
        ] {
            fs::write(&src, code).unwrap();
            let req = Request::parse(
                json!({"operation":"build-plan","name":"","project":key,"profile":"check","check":{"entry":"src/lib.rs","files":["src/math.rs","src/lib.rs"],"kind":if kind=="bin"{"bin"}else{"lib"}}}),
            )
            .unwrap();
            let draft = plans
                .prepare(
                    Prepared::new(req, &project).unwrap(),
                    &project,
                    &tc,
                    identity,
                )
                .unwrap();
            assert_eq!(draft["check"]["entry"], "src/lib.rs");
            assert_eq!(
                draft["check"]["files"][0]["sha256"],
                crate::hex(&Sha256::digest(code.as_bytes()))
            );
            let approve = || {
                Approval::parse(json!({"operation":"build-plan-approve","name":"","project":key,"profile":"check","draft":draft["draft"]})).unwrap()
            };
            if kind == "changed" {
                fs::write(&module, "pub fn after() {}").unwrap();
            }
            let answer = plans.approve(approve(), &project);
            if kind == "changed" {
                assert!(answer.is_err());
            } else {
                let result = answer.unwrap_or_else(|e| panic!("case {kind}: {e:?}"));
                assert_eq!(result["status"], "check_complete");
                assert_eq!(result["passed"], matches!(kind, "ok" | "bin"));
                assert_eq!(result["compiler_executed"], true);
                assert_eq!(result["check"], draft["check"]);
                assert_eq!(result["executed"], false);
                let diagnostics = result["diagnostics"].as_array().unwrap();
                if kind == "fail" {
                    assert!(
                        diagnostics.iter().any(|d| d["code"] == "E0308"
                            && d["location"]["path"] == "src/lib.rs"
                            && d["message"].as_str().unwrap().contains("mismatched types")),
                        "{diagnostics:?}"
                    );
                }
                if kind == "redacted" {
                    assert!(
                        diagnostics
                            .iter()
                            .any(|d| d["message"].as_str().unwrap().contains("[путь скрыт]")),
                        "{diagnostics:?}"
                    );
                    assert!(!serde_json::to_string(diagnostics)
                        .unwrap()
                        .contains("/Users/synthetic"));
                }
                assert!(plans.status().get("diagnostics").is_none());
            }
            assert!(plans.approve(approve(), &project).is_err());
            assert_eq!(fs::read_dir(&project_path).unwrap().count(), 1);
            assert_eq!(fs::read_dir(project_path.join("src")).unwrap().count(), 3);
        }
    }
}
