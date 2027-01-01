//! Owner-confirmed, bounded Rust toolchain validation and fixed version probe.
//! No project source, arbitrary command, shell, Cargo or inherited environment.
use super::{Pin, Toolchain, DENIED};
use crate::error::{Error, Result};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::{
        fd::AsRawFd,
        unix::{
            fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt, PermissionsExt},
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
#[path = "toolchain_check.rs"]
mod checked;
pub(super) use checked::{Check, Spec};
const FAILED: Error = Error::Project("Выбранный Rust toolchain не поддерживает проверку");
const LIMIT: u64 = 512 * 1024 * 1024;
const MAX_OUTPUT: usize = 160;
const TIMEOUT: Duration = Duration::from_secs(5);
static POISONED: AtomicBool = AtomicBool::new(false);
// macOS 26.2 dyld ignition opens the literal root as an openat
// anchor and reads the Apple OS cryptex's exact system cache. The
// previous deny-default profile aborted in dyld CacheFinder before main.
// Only the two dyld directories and exact ancestor metadata/existence
// are added, never subpath "/" or broad Preboot, process or sysctl access.
const PROFILE: &str = r#"(version 1)
(deny default)
(deny file-test-existence)
(deny file-read-metadata)
(allow process-exec (literal (param "TOOL")))
(deny process-fork)
(allow file-read-metadata file-test-existence (literal "/") (literal "/private") (literal "/private/tmp")
 (literal "/usr") (literal "/System") (literal "/System/Library") (literal "/dev")
 (literal "/System/Cryptexes") (literal "/System/Cryptexes/OS")
 (literal "/System/Cryptexes/OS/System") (literal "/System/Cryptexes/OS/System/Library")
 (literal "/System/Volumes") (literal "/System/Volumes/Preboot")
 (literal "/System/Volumes/Preboot/Cryptexes") (literal "/System/Volumes/Preboot/Cryptexes/OS")
 (literal "/System/Volumes/Preboot/Cryptexes/OS/System") (literal "/System/Volumes/Preboot/Cryptexes/OS/System/Library"))
(allow file-read* file-test-existence (literal "/"))
(allow file-read* file-test-existence file-map-executable (subpath (param "SNAPSHOT"))
 (subpath "/usr/lib") (subpath "/System/Library/Frameworks")
 (subpath "/System/Library/PrivateFrameworks") (subpath "/private/var/db/dyld")
 (subpath "/System/Cryptexes/OS/System/Library/dyld")
 (subpath "/System/Volumes/Preboot/Cryptexes/OS/System/Library/dyld")
 (literal "/dev/null") (literal "/dev/urandom") (literal "/dev/random") (literal "/dev/zero"))
;; file-read-metadata has an explicit outside deny. Explicitly allow the
;; same approved library/snapshot subpaths; file-read* alone is less
;; specific and dyld stat of an @loader_path/../lib dependency would fail.
(allow file-read-metadata (subpath (param "SNAPSHOT"))
 (subpath "/usr/lib") (subpath "/System/Library/Frameworks")
 (subpath "/System/Library/PrivateFrameworks") (subpath "/private/var/db/dyld")
 (subpath "/System/Cryptexes/OS/System/Library/dyld")
 (subpath "/System/Volumes/Preboot/Cryptexes/OS/System/Library/dyld"))
;; Rust's sysconf(_SC_PAGESIZE) uses the legacy numeric Darwin HW_PAGESIZE
;; selector, registered as hw.pagesize_compat. No other sysctl allowed.
(allow sysctl-read (sysctl-name "hw.pagesize_compat"))
"#;

struct Input {
    pin: Pin,
    rel: PathBuf,
    digest: [u8; 32],
}
fn hash(pin: &Pin) -> Result<[u8; 32]> {
    pin.verify()?;
    let size = pin.stamp.2;
    if size == 0 || size > LIMIT {
        return Err(DENIED);
    }
    let mut h = Sha256::new();
    let mut at = 0;
    let mut buf = [0u8; 65536];
    while at < size {
        let n = pin
            .fd
            .read_at(&mut buf[..(size - at).min(65536) as usize], at)?;
        if n == 0 {
            return Err(DENIED);
        }
        h.update(&buf[..n]);
        at += n as u64;
    }
    pin.verify()?;
    Ok(h.finalize().into())
}
impl Input {
    fn new(path: &Path, rel: PathBuf, executable: bool) -> Result<Self> {
        let pin = Pin::open_checked(path, false, true, executable)?;
        let mut header = [0u8; 16];
        pin.fd.read_exact_at(&mut header, 0)?;
        let cpu = if cfg!(target_arch = "aarch64") {
            0x0100000c_u32
        } else {
            0x01000007_u32
        };
        let ty = if executable { 2_u32 } else { 6_u32 };
        // Initial narrow profile: native thin 64-bit Mach-O, no script,
        // architecture fallback, fat binary or executable dylib.
        if header[..4] != [0xcf, 0xfa, 0xed, 0xfe]
            || u32::from_le_bytes(header[4..8].try_into().unwrap()) != cpu
            || u32::from_le_bytes(header[12..16].try_into().unwrap()) != ty
        {
            return Err(DENIED);
        }
        let digest = hash(&pin)?;
        Ok(Self { pin, rel, digest })
    }
    fn copy(&self, snapshot: &Path) -> Result<()> {
        self.pin.verify()?;
        let path = snapshot.join(&self.rel);
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&path)?;
        let mut at = 0;
        let mut h = Sha256::new();
        let mut buf = [0u8; 65536];
        while at < self.pin.stamp.2 {
            let n = self
                .pin
                .fd
                .read_at(&mut buf[..(self.pin.stamp.2 - at).min(65536) as usize], at)?;
            if n == 0 {
                return Err(DENIED);
            }
            f.write_all(&buf[..n])?;
            h.update(&buf[..n]);
            at += n as u64;
        }
        self.pin.verify()?;
        let actual: [u8; 32] = h.finalize().into();
        if actual != self.digest {
            return Err(DENIED);
        }
        let mode = if self.rel == Path::new("bin/rustc") {
            0o500
        } else {
            0o400
        };
        f.set_permissions(fs::Permissions::from_mode(mode))?;
        Ok(())
    }
}
pub(super) struct Validation {
    lib: Pin,
    inputs: Vec<Input>,
    digest: String,
}
impl Validation {
    pub(super) fn new(t: &Toolchain) -> Result<Self> {
        if !cfg!(target_os = "macos") || unsafe { libc::geteuid() } == 0 {
            return Err(FAILED);
        }
        t.verify()?;
        let lib = Pin::open(&t.root.path.join("lib"), true, true)?;
        let mut drivers = Vec::new();
        // Direct, exact filenames only. A rustup shim directory has neither
        // the pinned native compiler nor these two Rust distribution libs.
        for entry in fs::read_dir(&lib.path)?.take(65) {
            let entry = entry?;
            let name = entry.file_name();
            if let Some(n) = name
                .to_str()
                .and_then(|n| n.strip_prefix("librustc_driver-"))
                .and_then(|n| n.strip_suffix(".dylib"))
            {
                if crate::projects::hex_lower(n, 16, 16) {
                    drivers.push(entry.path());
                }
            }
        }
        if drivers.len() != 1 {
            return Err(FAILED);
        }
        let driver = drivers.pop().unwrap();
        let paths = [
            (&t.rustc.path, PathBuf::from("bin/rustc"), true),
            (
                &driver,
                Path::new("lib").join(driver.file_name().ok_or(DENIED)?),
                false,
            ),
            (
                &lib.path.join("libLLVM.dylib"),
                PathBuf::from("lib/libLLVM.dylib"),
                false,
            ),
        ];
        let mut inputs = Vec::new();
        let mut size = 0u64;
        let mut digest = Sha256::new();
        for (path, rel, exe) in paths {
            let input = Input::new(path, rel, exe)?;
            size = size.checked_add(input.pin.stamp.2).ok_or(DENIED)?;
            if size > LIMIT {
                return Err(DENIED);
            }
            if exe && input.pin.stamp != t.rustc.stamp {
                return Err(DENIED);
            }
            digest.update(input.rel.to_str().ok_or(DENIED)?.as_bytes());
            digest.update([0]);
            digest.update(input.digest);
            inputs.push(input);
        }
        lib.verify()?;
        t.verify()?;
        Ok(Self {
            lib,
            inputs,
            digest: crate::hex(&digest.finalize()),
        })
    }
    pub(super) fn digest(&self) -> String {
        self.digest.clone()
    }
    pub(super) fn run(self) -> Result<String> {
        if POISONED.load(Ordering::Acquire) || !cfg!(target_os = "macos") {
            return Err(FAILED);
        }
        self.lib.verify()?;
        let snapshot = Snapshot::new()?;
        for input in &self.inputs {
            snapshot.verify()?;
            input.copy(&snapshot.path)?;
        }
        self.lib.verify()?;
        snapshot.verify()?;
        run_snapshot(&snapshot)
    }
    pub(super) fn validate(self) -> Result<String> {
        self.lib.verify()?;
        for input in &self.inputs {
            if hash(&input.pin)? != input.digest {
                return Err(DENIED);
            }
        }
        self.lib.verify()?;
        // Pure display-only literal, returned only after owner approval.
        // Never run this command or accept shell text back through an API.
        let path = self
            .inputs
            .first()
            .ok_or(DENIED)?
            .pin
            .path
            .to_str()
            .ok_or(DENIED)?;
        manual_command(path)
    }
}
fn manual_command(path: &str) -> Result<String> {
    if !Path::new(path).is_absolute() || path.chars().any(char::is_control) {
        return Err(DENIED);
    }
    Ok(format!("'{}' --version", path.replace('\'', "'\"'\"'")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            let mut n = [0; 16];
            getrandom::getrandom(&mut n).unwrap();
            let path = Path::new("/tmp")
                .canonicalize()
                .unwrap()
                .join(format!("lyra-toolchain-validation-{}", crate::hex(&n)));
            fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
            for p in ["project", "tools", "tools/bin", "tools/lib"] {
                fs::DirBuilder::new()
                    .mode(0o700)
                    .create(path.join(p))
                    .unwrap();
            }
            Self(path)
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    #[test]
    fn bounded_toolchain_validation_manual_quoting() {
        assert_eq!(
            manual_command("/tmp/tool's $HOME; x/bin/rustc").unwrap(),
            r#"'/tmp/tool'"'"'s $HOME; x/bin/rustc' --version"#
        );
        assert!(manual_command("/tmp/tool\nrustc").is_err());
        assert!(manual_command("rustc").is_err());
    }
    #[test]
    fn bounded_toolchain_validation_reject_non_native_and_changed_bytes() {
        let t = Temp::new();
        let root = t.0.join("tools");
        let binary = root.join("bin/rustc");
        let driver = root.join("lib/librustc_driver-0123456789abcdef.dylib");
        let llvm = root.join("lib/libLLVM.dylib");
        // Header-shaped inert bytes, never execute.
        let write = |p: &Path, kind: u32, mode: u32| {
            let mut b = [0u8; 32];
            b[..4].copy_from_slice(&[0xcf, 0xfa, 0xed, 0xfe]);
            let cpu = if cfg!(target_arch = "aarch64") {
                0x0100000c_u32
            } else {
                0x01000007_u32
            };
            b[4..8].copy_from_slice(&cpu.to_le_bytes());
            b[12..16].copy_from_slice(&kind.to_le_bytes());
            fs::write(p, b).unwrap();
            fs::set_permissions(p, fs::Permissions::from_mode(mode)).unwrap();
        };
        write(&root.join("bin/cargo"), 2, 0o700);
        fs::write(&binary, b"not Mach-O").unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
        write(&driver, 6, 0o600);
        write(&llvm, 6, 0o600);
        assert!(Validation::new(&Toolchain::new(&root).unwrap()).is_err());
        write(&binary, 2, 0o700);
        let validation = Validation::new(&Toolchain::new(&root).unwrap()).unwrap();
        fs::write(llvm, b"changed").unwrap();
        assert!(validation.validate().is_err());
    }
    #[test]
    #[ignore = "explicit trusted toolchain, read-only acceptance; no version execution"]
    fn bounded_toolchain_validation_actual_selected() {
        use super::super::{Approval, Plans, Prepared, Request};
        use crate::projects::Project;
        use serde_json::json;
        let path = PathBuf::from(
            std::env::var_os("LYRA_PROBE_TEST_ROOT").expect("explicit selected toolchain"),
        );
        let t = Temp::new();
        let project_path = t.0.join("project");
        let m = fs::metadata(&project_path).unwrap();
        let project = Project {
            key: "0123456789abcdef".into(),
            root: project_path.to_str().unwrap().into(),
            name: "synthetic".into(),
            target: "/home/ubuntu/projects/synthetic".into(),
            identity: [m.dev(), m.ino()],
            shared: false,
        };
        let request = Request::parse(
            json!({"operation":"build-plan","name":"","project":project.key,"profile":"validate"}),
        )
        .unwrap();
        let prepared = Prepared::new(request, &project).unwrap();
        let m = fs::metadata(&path).unwrap();
        let mut plans = Plans::default();
        let draft = plans
            .prepare(prepared, &project, &path, (m.dev(), m.ino()))
            .unwrap();
        let approval = || {
            Approval::parse(json!({"operation":"build-plan-approve","name":"","draft":draft["draft"],"project":project.key,"profile":"validate"})).unwrap()
        };
        let result = plans.approve(approval(), &project).unwrap();
        assert_eq!(result["status"], "toolchain_validated");
        assert_eq!(result["probe_sha256"], draft["probe_sha256"]);
        assert_eq!(result["probe_executed"], false);
        assert_eq!(result["executed"], false);
        assert_eq!(result["execution_supported"], false);
        assert!(result["manual_command"]
            .as_str()
            .is_some_and(|s| s.ends_with("' --version")));
        assert!(plans.approve(approval(), &project).is_err());
        assert!(fs::read_dir(project_path).unwrap().next().is_none());
    }
}

struct Snapshot {
    path: PathBuf,
    fd: File,
    id: (u64, u64),
}
impl Snapshot {
    fn new() -> Result<Self> {
        let mut n = [0; 16];
        getrandom::getrandom(&mut n).map_err(|_| FAILED)?;
        let path = Path::new("/tmp")
            .canonicalize()?
            .join(format!("lyra-rust-probe-{}", crate::hex(&n)));
        fs::DirBuilder::new().mode(0o700).create(&path)?;
        let fd = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY | libc::O_CLOEXEC)
            .open(&path)?;
        let m = fd.metadata()?;
        let result = Self {
            path,
            fd,
            id: (m.dev(), m.ino()),
        };
        result.verify()?;
        for sub in ["bin", "lib"] {
            fs::DirBuilder::new()
                .mode(0o700)
                .create(result.path.join(sub))?;
        }
        Ok(result)
    }
    fn verify(&self) -> Result<()> {
        let a = self.fd.metadata()?;
        let b = fs::symlink_metadata(&self.path)?;
        if !a.is_dir()
            || !b.is_dir()
            || (a.dev(), a.ino()) != self.id
            || (b.dev(), b.ino()) != self.id
            || a.mode() & 0o7777 != 0o700
            || b.mode() & 0o7777 != 0o700
            || self.path.canonicalize()?.as_os_str() != self.path.as_os_str()
        {
            return Err(FAILED);
        }
        Ok(())
    }
}
impl Drop for Snapshot {
    fn drop(&mut self) {
        if self.verify().is_ok() {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}
fn version(raw: &[u8]) -> Result<String> {
    let s = std::str::from_utf8(raw)
        .map_err(|_| FAILED)?
        .strip_suffix('\n')
        .ok_or(FAILED)?;
    if s.len() > MAX_OUTPUT
        || !s
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b" .()-".contains(&b))
    {
        return Err(FAILED);
    }
    let mut parts = s.split_whitespace();
    if parts.next() != Some("rustc") {
        return Err(FAILED);
    }
    let v = parts.next().ok_or(FAILED)?;
    let base = v.split('-').next().ok_or(FAILED)?;
    let segments = base.split('.').collect::<Vec<_>>();
    if segments.len() != 3
        || !segments
            .iter()
            .all(|p| !p.is_empty() && p.len() <= 3 && p.bytes().all(|x| x.is_ascii_digit()))
    {
        return Err(FAILED);
    }
    if v != base
        && !matches!(
            v.strip_prefix(base),
            Some("-nightly") | Some("-beta") | Some("-dev")
        )
    {
        return Err(FAILED);
    }
    Ok(v.to_owned()) // Do not return stdout, commit hash, paths or diagnostics.
}
fn reap(child: &mut Child) -> Result<()> {
    match child.try_wait() {
        Ok(Some(_)) => Ok(()),
        Ok(None) => {
            if child.kill().is_err() && !child.try_wait().is_ok_and(|s| s.is_some()) {
                POISONED.store(true, Ordering::Release);
                return Err(FAILED);
            }
            if child.wait().is_err() {
                POISONED.store(true, Ordering::Release);
                return Err(FAILED);
            }
            Ok(())
        }
        Err(_) => {
            POISONED.store(true, Ordering::Release);
            Err(FAILED)
        }
    }
}
fn close_extra_fds(command: &mut Command) -> Result<()> {
    // Ensure every possible inherited descriptor is close-on-exec.
    let mut range = std::mem::MaybeUninit::<libc::rlimit>::uninit();
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, range.as_mut_ptr()) } < 0 {
        return Err(FAILED);
    }
    let mut max = unsafe { range.assume_init() }.rlim_cur;
    for entry in fs::read_dir("/dev/fd")? {
        if let Some(fd) = entry?
            .file_name()
            .to_str()
            .and_then(|s| s.parse::<u64>().ok())
        {
            max = max.max(fd.saturating_add(1));
        }
    }
    if max > 1_048_576 {
        return Err(FAILED);
    }
    unsafe {
        command.pre_exec(move || {
            for fd in 3..max as i32 {
                if libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) < 0 {
                    let e = std::io::Error::last_os_error();
                    if e.raw_os_error() != Some(libc::EBADF) {
                        return Err(e);
                    }
                }
            }
            Ok(())
        });
    }
    Ok(())
}
fn run_snapshot(snapshot: &Snapshot) -> Result<String> {
    run_snapshot_impl(snapshot, false)
}
fn run_snapshot_impl(snapshot: &Snapshot, debug: bool) -> Result<String> {
    snapshot.verify()?;
    let tool = snapshot.path.join("bin/rustc");
    let mut command = Command::new("/usr/bin/sandbox-exec");
    command
        .arg("-D")
        .arg(format!(
            "SNAPSHOT={}",
            snapshot.path.to_str().ok_or(FAILED)?
        ))
        .arg("-D")
        .arg(format!("TOOL={}", tool.to_str().ok_or(FAILED)?))
        .arg("-p")
        .arg(PROFILE)
        .arg(&tool)
        .arg("--version")
        .env_clear()
        .current_dir(&snapshot.path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(if cfg!(test) && debug {
            Stdio::inherit()
        } else {
            Stdio::null()
        });
    close_extra_fds(&mut command)?;
    let mut child = command.spawn()?;
    let result = (|| -> Result<String> {
        let mut pipe = child.stdout.take().ok_or(FAILED)?;
        let fd = pipe.as_raw_fd();
        let fl = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if fl < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, fl | libc::O_NONBLOCK) } < 0 {
            return Err(FAILED);
        }
        let deadline = Instant::now() + TIMEOUT;
        let mut bytes = Vec::new();
        let mut buf = [0; 256];
        let mut eof = false;
        loop {
            match pipe.read(&mut buf) {
                Ok(0) => eof = true,
                Ok(n) => {
                    bytes.extend_from_slice(&buf[..n]);
                    if bytes.len() > MAX_OUTPUT {
                        return Err(FAILED);
                    }
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                    ) => {}
                Err(_) => return Err(FAILED),
            }
            if let Some(status) = child.try_wait()? {
                if !status.success() {
                    if cfg!(test) && debug {
                        use std::os::unix::process::ExitStatusExt;
                        eprintln!(
                            "synthetic sandbox exit code {:?}, signal {:?}",
                            status.code(),
                            status.signal()
                        );
                    }
                    return Err(FAILED);
                }
                if eof {
                    if cfg!(test) && debug {
                        eprintln!("synthetic sandbox output length {}", bytes.len());
                    }
                    return version(&bytes);
                }
            }
            if Instant::now() >= deadline {
                return Err(FAILED);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    })();
    reap(&mut child)?;
    snapshot.verify()?;
    result
}

#[cfg(all(test, target_os = "macos"))]
mod execution_tests {
    use super::*;
    #[test]
    fn bounded_toolchain_probe_synthetic_sandbox_and_output() {
        let outside = Snapshot::new().unwrap();
        let marker = outside.path.join("private-marker");
        fs::write(&marker, b"synthetic only").unwrap();
        let snapshot = Snapshot::new().unwrap();
        let source = outside.path.join("fixture.c");
        // Closed-world loopback witness: no external network; a successful
        // connection to this test's listener would fail the containment test.
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();

        // Static synthetic executable: no user source, network, or project
        // access. It returns a version only when all restrictions hold.
        let code = format!(
            r#"
#include <fcntl.h>
#include <unistd.h>
#include <stdlib.h>
#include <sys/wait.h>
#include <sys/stat.h>
#include <spawn.h>
#include <sys/socket.h>
#include <netinet/in.h>
#include <stdio.h>
#include <string.h>
int main(int argc,char **argv){{
 if(argc!=2 || strcmp(argv[1],"--version")!=0 || getenv("HOME") || getenv("PATH") || sysconf(_SC_PAGESIZE)<=0) return 1;
 int fd;pid_t p;char *e[]={{NULL}};
 #if PROBE_MODE==1
 fd=open("{}",O_RDONLY); if(fd<0)return 2;close(fd);
 #elif PROBE_MODE==2
 fd=open("denied-write",O_WRONLY|O_CREAT,0600);if(fd<0)return 3;close(fd);
 #elif PROBE_MODE==3
 p=fork();if(p==0)_exit(0);if(p<0)return 4;waitpid(p,0,0);
 #elif PROBE_MODE==4
 char *same[]={{argv[0],"--child-fixture",NULL}};
 if(posix_spawn(&p,argv[0],NULL,NULL,same,e)!=0)return 5;waitpid(p,0,0);
 #elif PROBE_MODE==5
 char *a[]={{"/usr/bin/printf","rustc 1.99.0\n",NULL}};execve(a[0],a,e);return 6;
 #elif PROBE_MODE==6
 fd=socket(AF_INET,SOCK_STREAM,0);if(fd<0)return 7;
 struct sockaddr_in addr={{0}};addr.sin_family=AF_INET;addr.sin_port=htons({});addr.sin_addr.s_addr=htonl(0x7f000001);
 if(connect(fd,(struct sockaddr *)&addr,sizeof(addr))<0){{close(fd);return 7;}}close(fd);
 #elif PROBE_MODE==7
 if(access("{}",F_OK)!=0)return 8;
 #elif PROBE_MODE==8
 for(;;)sleep(1);
 #elif PROBE_MODE==9
 struct stat info;if(stat("{}", &info)!=0)return 9;
 #endif
 puts("rustc 1.99.0 (synthetic 2026-01-01)");return 0;
}}
"#,
            marker.display(),
            port,
            marker.display(),
            marker.display()
        );
        fs::write(&source, code).unwrap();
        for mode in 0..=9 {
            let tool = snapshot.path.join("bin/rustc");
            if tool.exists() {
                fs::remove_file(&tool).unwrap();
            }
            assert!(Command::new("/usr/bin/cc")
                .arg(&source)
                .arg(format!("-DPROBE_MODE={mode}"))
                .arg("-o")
                .arg(tool)
                .status()
                .unwrap()
                .success());
            let started = Instant::now();
            let answer = run_snapshot_impl(&snapshot, true);
            if mode == 8 {
                assert!(
                    started.elapsed() >= TIMEOUT
                        && started.elapsed() < TIMEOUT + Duration::from_secs(2)
                );
            }
            if mode == 0 {
                assert_eq!(answer.unwrap(), "1.99.0");
            } else {
                assert!(
                    answer.is_err(),
                    "forbidden synthetic operation {mode} returned version"
                );
            }
        }
        assert!(!snapshot.path.join("denied-write").exists());
        assert!(version(b"rustc 1.0.0\nsecret\n").is_err());
        assert!(version(b"rustup 1.0.0\n").is_err());
    }
    #[test]
    #[ignore = "explicit trusted toolchain version only; no project source, use synthetic owner approval"]
    fn bounded_toolchain_probe_actual_version() {
        let path = PathBuf::from(
            std::env::var_os("LYRA_PROBE_TEST_ROOT").expect("explicit selected toolchain"),
        );
        // A synthetic registered project has no source or credentials. The
        // actual selected toolchain is opened read-only, copied, and verified
        // only after the same typed one-shot approval used by the owner.
        use super::super::{Approval, Plans, Prepared, Request};
        use crate::projects::Project;
        use serde_json::json;
        let temp = Snapshot::new().unwrap();
        let project_path = temp.path.join("project");
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&project_path)
            .unwrap();
        let m = fs::metadata(&project_path).unwrap();
        let project = Project {
            key: "0123456789abcdef".into(),
            root: project_path.to_str().unwrap().into(),
            name: "synthetic".into(),
            target: "/home/ubuntu/projects/synthetic".into(),
            identity: [m.dev(), m.ino()],
            shared: false,
        };
        let request = Request::parse(
            json!({"operation":"build-plan","name":"","project":project.key,"profile":"probe"}),
        )
        .unwrap();
        let prepared = Prepared::new(request, &project).unwrap();
        let m = fs::metadata(&path).unwrap();
        let mut plans = Plans::default();
        let draft = plans
            .prepare(prepared, &project, &path, (m.dev(), m.ino()))
            .unwrap();
        let approval = || {
            Approval::parse(json!({"operation":"build-plan-approve","name":"","draft":draft["draft"],"project":project.key,"profile":"probe"})).unwrap()
        };
        let result = plans.approve(approval(), &project).unwrap();
        assert_eq!(result["status"], "probe_complete");
        assert_eq!(result["probe_sha256"], draft["probe_sha256"]);
        assert_eq!(result["probe_executed"], true);
        assert_eq!(result["execution_supported"], false);
        assert_eq!(result["executed"], false);
        assert!(result["probe_version"]
            .as_str()
            .is_some_and(|s| !s.is_empty()));
        assert!(plans.approve(approval(), &project).is_err());
        assert!(fs::read_dir(project_path).unwrap().next().is_none());
    }
}

#[path="host_command.rs"]
pub(crate) mod command;
