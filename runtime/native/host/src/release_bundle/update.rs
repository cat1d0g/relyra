//! Owner-enrolled, signed release updates for fresh relyra installations.
//! Never launch downloaded code to validate it; use the existing native verifier.
use super::*;
use crate::{
    error::{Error, Result},
    launcher_supervisor::StoppedRuntime,
};
use std::{
    ffi::OsString,
    io::Cursor,
    process::{Command, Stdio},
};
use zip::ZipArchive;

const REPO: &str = "cat1d0g/relyra";
const BASE: &str = "https://github.com/cat1d0g/relyra/releases";
const MAX_ZIP: usize = 96 * 1024 * 1024;
const MAX_MANIFEST: usize = 32 * 1024;
const ERR: Error = Error::Project("relyra: invalid release, trust configuration or update state");
const STOP: Error = Error::Project("relyra: stop Runtime and all VMs cleanly before updating");
fn require(ok: bool) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(ERR)
    }
}
fn parse<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    serde_json::from_value(crate::strict_json::parse(bytes).map_err(|_| ERR)?).map_err(|_| ERR)
}
fn valid_hash(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn version(s: &str) -> Result<[u32; 3]> {
    let v = s
        .split('.')
        .map(|n| {
            if n.is_empty()
                || n.len() > 10
                || !n.bytes().all(|b| b.is_ascii_digit())
                || n.len() > 1 && n.starts_with('0')
            {
                return Err(ERR);
            }
            n.parse().map_err(|_| ERR)
        })
        .collect::<Result<Vec<_>>>()?;
    v.try_into().map_err(|_| ERR)
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Release {
    schema: u32,
    repository: String,
    version: String,
    artifacts: Vec<Artifact>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Artifact {
    platform: String,
    arch: String,
    filename: String,
    sha256: String,
    size: usize,
    bundle_pin: String,
}
impl Release {
    fn choose(&self, target: Target) -> Result<&Artifact> {
        require(
            self.schema == 1 && self.repository == REPO && (1..=2).contains(&self.artifacts.len()),
        )?;
        version(&self.version)?;
        let mut seen = BTreeSet::new();
        for a in &self.artifacts {
            require(
                a.platform == "macos"
                    && matches!(a.arch.as_str(), "aarch64" | "x86_64")
                    && a.filename == format!("relyra-macos-{}.zip", a.arch)
                    && seen.insert(&a.arch)
                    && valid_hash(&a.sha256)
                    && valid_hash(&a.bundle_pin)
                    && (1..=MAX_ZIP).contains(&a.size),
            )?;
        }
        self.artifacts
            .iter()
            .find(|a| a.platform == target.platform.name() && a.arch == target.arch.guest())
            .ok_or(ERR)
    }
}
#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Installed {
    version: String,
    pin: String,
}
#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Previous {
    release: Installed,
    dir: String,
}
#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Receipt {
    schema: u32,
    key_hash: String,
    current: Installed,
    highest: String,
    previous: Option<Previous>,
    pending: bool,
}
fn checked_receipt(bytes: &[u8], key: &[u8]) -> Result<Receipt> {
    let r: Receipt = parse(bytes)?;
    require(
        r.schema == 1
            && !r.pending
            && r.key_hash == digest(key)
            && valid_hash(&r.current.pin)
            && version(&r.highest)? >= version(&r.current.version)?,
    )?;
    if let Some(p) = &r.previous {
        require(
            valid_hash(&p.release.pin)
                && version(&r.highest)? >= version(&p.release.version)?
                && p.dir.starts_with("backup-")
                && p.dir.len() == 39
                && p.dir[7..].bytes().all(|b| b.is_ascii_hexdigit()),
        )?;
    }
    Ok(r)
}
fn nonce() -> Result<String> {
    let mut n = [0; 16];
    getrandom::getrandom(&mut n).map_err(|_| ERR)?;
    Ok(crate::hex(&n))
}
fn write_new(path: &Path, bytes: &[u8], mode: u32) -> Result<()> {
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    f.set_permissions(fs::Permissions::from_mode(mode))?;
    f.write_all(bytes)?;
    f.sync_all()?;
    Ok(())
}
fn read_private(dir: &Tree, name: &str, max: usize) -> Result<Vec<u8>> {
    Ok(dir.read(name, max, Some(0o600))?.bytes)
}
fn read_input(path: &Path, max: usize) -> Result<Vec<u8>> {
    require(!fs::symlink_metadata(path)?.file_type().is_symlink())?;
    let path = path.canonicalize()?;
    let parent = File::open(path.parent().ok_or(ERR)?)?;
    Ok(
        read_asset_at(&parent, path.file_name().ok_or(ERR)?, max, None)?
            .0
            .bytes,
    )
}
fn create_dir(path: &Path) -> Result<()> {
    fs::DirBuilder::new().mode(0o700).create(path)?;
    Ok(())
}
use std::os::unix::fs::DirBuilderExt;
fn save_receipt(updates: &Tree, r: &Receipt) -> Result<()> {
    let tmp = updates.path.join(format!("receipt-{}.tmp", nonce()?));
    write_new(&tmp, &serde_json::to_vec(r).map_err(|_| ERR)?, 0o600)?;
    fs::rename(tmp, updates.path.join("receipt.json"))?;
    updates.fd.sync_all()?;
    Ok(())
}
fn verify_app(path: &Path, pin: &str, target: Target) -> Result<()> {
    let tree = Tree::open(path)?;
    tree.check(&Layout::from([(
        PathBuf::new(),
        BTreeSet::from(["bundle".into(), "Lyra.command".into(), "Lyra.sh".into()]),
    )]))?;
    let package = VerifiedBundle::verify_local(&path.join("bundle"), pin, target)?;
    let launcher = distribution::script(&package);
    for name in ["Lyra.command", "Lyra.sh"] {
        require(tree.read(name, 4096, Some(0o700))?.bytes == launcher.as_bytes())?;
    }
    Ok(())
}
fn key_line(bytes: &[u8]) -> Result<String> {
    let s = std::str::from_utf8(bytes).map_err(|_| ERR)?;
    let s = s.strip_suffix('\n').unwrap_or(s);
    let mut p = s.split(' ');
    let kind = p.next().ok_or(ERR)?;
    let key = p.next().ok_or(ERR)?;
    require(
        kind == "ssh-ed25519"
            && key.len() == 68
            && key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/'))
            && !s.contains('\r')
            && !s.contains('\n'),
    )?;
    Ok(format!("relyra-release ssh-ed25519 {key}\n"))
}
fn verify_signature(stage: &Path, key: &[u8], manifest: &[u8], sig: &[u8]) -> Result<()> {
    let allowed = stage.join("allowed_signers");
    let signature = stage.join("manifest.json.sig");
    write_new(&allowed, key_line(key)?.as_bytes(), 0o600)?;
    write_new(&signature, sig, 0o600)?;
    let mut child = Command::new("/usr/bin/ssh-keygen")
        .args([
            "-Y",
            "verify",
            "-I",
            "relyra-release",
            "-n",
            "relyra-release",
            "-f",
        ])
        .arg(&allowed)
        .arg("-s")
        .arg(&signature)
        .env_clear()
        .current_dir(stage)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let mut stdin = child.stdin.take().ok_or(ERR)?;
    let written = stdin.write_all(manifest);
    drop(stdin);
    let status = child.wait()?;
    require(written.is_ok() && status.success())
}
fn fetch(url: &str, max: usize, stage: &Path) -> Result<Vec<u8>> {
    // Explicit online commands only. No shell, curlrc, credentials, or non-HTTPS redirects.
    let mut child = Command::new("/usr/bin/curl")
        .args([
            "--disable",
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--max-redirs",
            "4",
            "--connect-timeout",
            "15",
            "--max-time",
            "180",
            "--max-filesize",
            &max.to_string(),
            url,
        ])
        .env_clear()
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .current_dir(stage)
        .spawn()?;
    // Enforce our own streaming cap even on curl versions that don't cap an unknown Content-Length.
    let mut bytes = Vec::new();
    let read = child
        .stdout
        .take()
        .ok_or(ERR)?
        .take(max as u64 + 1)
        .read_to_end(&mut bytes);
    if read.is_err() || bytes.len() > max {
        let _ = child.kill();
    }
    let status = child.wait()?;
    require(read.is_ok() && status.success() && !bytes.is_empty() && bytes.len() <= max)?;
    Ok(bytes)
}
fn zip_stage(bytes: &[u8], path: &Path, a: &Artifact, target: Target) -> Result<()> {
    require(bytes.len() == a.size && digest(bytes) == a.sha256)?;
    let mut zip = ZipArchive::new(Cursor::new(bytes)).map_err(|_| ERR)?;
    zip.validate_header_consistency().map_err(|_| ERR)?;
    let specs = role_specs(target, false, false, false, true, true);
    let mut expected = BTreeMap::new();
    for spec in specs {
        expected.insert(format!("bundle/{}", spec.path), (spec.mode, spec.max));
    }
    expected.insert("bundle/bundle.json".into(), (0o600, 64 * 1024));
    for name in ["Lyra.command", "Lyra.sh"] {
        expected.insert(name.into(), (0o700, 4096));
    }
    require(zip.len() == expected.len())?;
    create_dir(path)?;
    for i in 0..zip.len() {
        let mut member = zip.by_index(i).map_err(|_| ERR)?;
        let name = std::str::from_utf8(member.name_raw())
            .map_err(|_| ERR)?
            .to_owned();
        let (mode, max) = expected.remove(&name).ok_or(ERR)?;
        require(
            member.is_file()
                && !member.is_symlink()
                && member
                    .unix_mode()
                    .is_some_and(|m| matches!(m & 0o170000, 0 | 0o100000) && m & 0o7777 == mode)
                && member.size() <= max as u64,
        )?;
        let mut content = Vec::new();
        (&mut member)
            .take(max as u64 + 1)
            .read_to_end(&mut content)?;
        require(content.len() == member.size() as usize && content.len() <= max)?;
        let p = path.join(&name);
        let mut dir = path.to_owned();
        for part in Path::new(&name).parent().ok_or(ERR)?.components() {
            dir.push(part);
            if !dir.exists() {
                create_dir(&dir)?;
            }
        }
        write_new(&p, &content, mode)?;
    }
    require(expected.is_empty())?;
    let bundle = Tree::open(&path.join("bundle"))?;
    let raw = bundle.read(MANIFEST, 64 * 1024, Some(0o600))?.bytes;
    require(digest(&raw) == a.bundle_pin)?;
    let m: Manifest = parse(&raw)?;
    let paths: BTreeSet<_> = role_specs(target, false, false, false, true, true)
        .into_iter()
        .map(|s| s.path)
        .collect();
    require(m.entries.len() == paths.len() && m.entries.iter().all(|e| paths.contains(&e.path)))?;
    // Required nanosecond stamps come from the already authenticated bundle manifest.
    for e in m.entries {
        let p = path.join("bundle").join(&e.path);
        let f = OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&p)?;
        e.mtime.apply(&f)?;
        f.sync_all()?;
    }
    verify_app(path, &a.bundle_pin, target)?;
    fn sync_tree(p: &Path) -> Result<()> {
        for e in fs::read_dir(p)? {
            let e = e?;
            if e.file_type()?.is_dir() {
                sync_tree(&e.path())?;
            }
        }
        File::open(p)?.sync_all()?;
        Ok(())
    }
    sync_tree(path)
}
fn rename_between(
    from: &Tree,
    from_name: &OsStr,
    to: &Tree,
    to_name: &OsStr,
    flags: u32,
) -> Result<()> {
    require(
        same(&from.fd.metadata()?, &root_file(&from.path)?.metadata()?)
            && same(&to.fd.metadata()?, &root_file(&to.path)?.metadata()?),
    )?;
    let a = CString::new(from_name.as_bytes()).map_err(|_| ERR)?;
    let b = CString::new(to_name.as_bytes()).map_err(|_| ERR)?;
    if unsafe {
        libc::renameatx_np(
            from.fd.as_raw_fd(),
            a.as_ptr(),
            to.fd.as_raw_fd(),
            b.as_ptr(),
            flags,
        )
    } != 0
    {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}
fn update_lock(updates: &Tree) -> Result<File> {
    let f = openat(
        &updates.fd,
        OsStr::new("update.lock"),
        libc::O_RDWR | libc::O_CREAT | libc::O_NONBLOCK,
    )?;
    require(regular(&f.metadata()?) && f.metadata()?.mode() & 0o7777 == 0o600)?;
    require(unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0)?;
    Ok(f)
}
fn activate(
    root: &Tree,
    updates: &Tree,
    r: &Receipt,
    next: &Installed,
    stage: &Path,
) -> Result<()> {
    let stopped = StoppedRuntime::acquire(&root.path.join("state")).map_err(|_| STOP)?;
    let target = Target::current()?;
    verify_app(&root.path.join("app"), &r.current.pin, target)?;
    verify_app(stage, &next.pin, target)?;
    stopped.check().map_err(|_| STOP)?;
    require(stage.parent() == Some(updates.path.as_path()))?;
    let mut new = r.clone();
    new.pending = true;
    save_receipt(updates, &new)?;
    // No unsafe fallback if atomic directory exchange is unavailable.
    if let Err(e) = rename_between(
        root,
        OsStr::new("app"),
        updates,
        stage.file_name().ok_or(ERR)?,
        libc::RENAME_SWAP,
    ) {
        save_receipt(updates, r)?;
        return Err(e);
    }
    root.fd.sync_all()?;
    updates.fd.sync_all()?;
    new.pending = false;
    new.current = next.clone();
    if version(&next.version)? > version(&new.highest)? {
        new.highest = next.version.clone();
        new.previous = Some(Previous {
            release: r.current.clone(),
            dir: stage.file_name().ok_or(ERR)?.to_str().ok_or(ERR)?.into(),
        });
    } else {
        new.previous = None; // Explicit one-step rollback; highest is never reduced.
    }
    save_receipt(updates, &new)?;
    Ok(())
}
const AUTO_FLAG: &str = "auto-enabled";
const AUTO_VALUE: &[u8] = b"relyra-auto-v1\n";
fn auto_enabled(updates: &Tree) -> Result<bool> {
    match fs::symlink_metadata(updates.path.join(AUTO_FLAG)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
        Ok(_) => {
            require(read_private(updates, AUTO_FLAG, 64)? == AUTO_VALUE)?;
            Ok(true)
        }
    }
}
/// Status/configuration only for the already validated native owner layout.
/// There is deliberately no enrollment, network access, apply, or rollback here.
fn enrolled(updates: &Tree) -> Result<Receipt> {
    let key = read_private(updates, "release.pub", 1024)?;
    key_line(&key)?;
    checked_receipt(&read_private(updates, "receipt.json", MAX_MANIFEST)?, &key)
}
fn set_auto(root: &Path, updates: &Tree, r: &Receipt, enabled: bool) -> Result<()> {
    // Refuse to enable or disable a corrupt or pending installation.
    verify_app(&root.join("app"), &r.current.pin, Target::current()?)?;
    let old = auto_enabled(updates)?;
    if enabled && !old {
        write_new(&updates.path.join(AUTO_FLAG), AUTO_VALUE, 0o600)?;
    } else if !enabled && old {
        fs::remove_file(updates.path.join(AUTO_FLAG))?;
    }
    updates.fd.sync_all()?;
    Ok(())
}
fn enrolled_status(root: &Path, updates: &Tree, r: &Receipt) -> Result<serde_json::Value> {
    verify_app(&root.join("app"), &r.current.pin, Target::current()?)?;
    Ok(
        serde_json::json!({"state":"enrolled","current":r.current.version,"highest":r.highest,
        "automatic":auto_enabled(updates)?}),
    )
}
fn status_with_pin(
    layout: &distribution::layout::LayoutScope,
    expected_pin: Option<&str>,
) -> Result<serde_json::Value> {
    layout.verify()?;
    let path = layout.path().join("updates");
    match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Ok(serde_json::json!({"state":"unenrolled"}))
        }
        Err(e) => return Err(e.into()),
        Ok(_) => {}
    }
    let updates = Tree::open(&path)?;
    // Read-only: never create a lock or update directory during status.
    // The owner runtime already holds both native locks, so app swap cannot occur.
    // Concurrent CLI preference changes share this lock when it exists.
    let reader = match openat(
        &updates.fd,
        OsStr::new("update.lock"),
        libc::O_RDONLY | libc::O_NONBLOCK,
    ) {
        Ok(f) => {
            require(
                regular(&f.metadata()?)
                    && f.metadata()?.mode() & 0o7777 == 0o600
                    && same(
                        &f.metadata()?,
                        &fs::symlink_metadata(path.join("update.lock"))?,
                    ),
            )?;
            require(unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) } == 0)?;
            Some(f)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    let r = enrolled(&updates)?;
    if let Some(pin) = expected_pin {
        require(r.current.pin == pin)?;
    }
    let result = enrolled_status(layout.path(), &updates, &r)?;
    layout.verify()?;
    drop(reader);
    Ok(result)
}
pub(crate) fn owner_status(
    layout: &distribution::layout::LayoutScope,
) -> Result<serde_json::Value> {
    status_with_pin(layout, None)
}
// Native launch holds the supervisor admission lock before reaching this gate.
// All launch entrypoints, including app/Lyra.sh and native launch, must respect
// a pending transaction or mismatched enrolled pin. Unenrolled is allowed.
pub(crate) fn verify_launch(layout: &distribution::layout::LayoutScope, pin: &str) -> Result<()> {
    status_with_pin(layout, Some(pin)).map(|_| ())
}
pub(crate) fn owner_configure(
    layout: &distribution::layout::LayoutScope,
    enabled: bool,
) -> Result<serde_json::Value> {
    layout.verify()?;
    let updates = Tree::open(&layout.path().join("updates"))?;
    let _locked = update_lock(&updates)?;
    let r = enrolled(&updates)?;
    set_auto(layout.path(), &updates, &r, enabled)?;
    layout.verify()?;
    enrolled_status(layout.path(), &updates, &r)
}
pub(crate) fn cli(args: Vec<OsString>) -> Result<()> {
    let [cmd, root, rest @ ..] = args.as_slice() else {
        return Err(ERR);
    };
    let root = Tree::open(Path::new(root))?;
    require(read_private(&root, ".relyra-layout-v1", 64)? == b"relyra-layout-v1\n")?;
    let state = root.path.join("state");
    let updates_path = root.path.join("updates");
    let target = Target::current()?;
    if cmd == "auto" {
        require(rest.is_empty())?;
        match fs::symlink_metadata(&updates_path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
            Ok(_) => {}
        }
    }
    if cmd == "enroll" {
        let [v, pin, public] = rest else {
            return Err(ERR);
        };
        let v = v.to_str().ok_or(ERR)?;
        let pin = pin.to_str().ok_or(ERR)?;
        version(v)?;
        require(valid_hash(pin))?;
        let key = read_input(Path::new(public), 1024)?;
        key_line(&key)?;
        // Initialized native state and a clean shutdown are required for enrollment.
        let _stopped = StoppedRuntime::acquire(&state).map_err(|_| STOP)?;
        verify_app(&root.path.join("app"), pin, target)?;
        create_dir(&updates_path)?;
        let updates = Tree::open(&updates_path)?;
        write_new(&updates.path.join("release.pub"), &key, 0o600)?;
        let r = Receipt {
            schema: 1,
            key_hash: digest(&key),
            current: Installed {
                version: v.into(),
                pin: pin.into(),
            },
            highest: v.into(),
            previous: None,
            pending: false,
        };
        save_receipt(&updates, &r)?;
        root.fd.sync_all()?;
        println!("relyra: enrolled {v}");
        return Ok(());
    }
    let updates = Tree::open(&updates_path)?;
    let _locked = update_lock(&updates)?;
    let key = read_private(&updates, "release.pub", 1024)?;
    let r = checked_receipt(&read_private(&updates, "receipt.json", MAX_MANIFEST)?, &key)?;
    // Even when auto downloads are disabled, the launcher must not enter an
    // enrolled installation with an interrupted app exchange or a changed app.
    if cmd == "auto" {
        verify_app(&root.path.join("app"), &r.current.pin, target)?;
        if !auto_enabled(&updates)? {
            return Ok(());
        }
    }
    if cmd == "auto-enable" || cmd == "auto-disable" {
        require(rest.is_empty())?;
        set_auto(&root.path, &updates, &r, cmd == "auto-enable")?;
        return Ok(());
    }
    if cmd == "rollback" {
        require(rest.is_empty())?;
        let prior = r.previous.as_ref().ok_or(ERR)?;
        return activate(
            &root,
            &updates,
            &r,
            &prior.release,
            &updates.path.join(&prior.dir),
        );
    }
    let local = cmd == "apply-local";
    require(
        (local && rest.len() == 3)
            || (!local && rest.is_empty() && (cmd == "check" || cmd == "apply" || cmd == "auto")),
    )?;
    let work = updates.path.join(format!("verify-{}", nonce()?));
    create_dir(&work)?;
    let result = (|| -> Result<()> {
        let manifest = if local {
            read_input(Path::new(&rest[0]), MAX_MANIFEST)?
        } else {
            fetch(
                &format!("{BASE}/latest/download/manifest.json"),
                MAX_MANIFEST,
                &work,
            )?
        };
        let m: Release = parse(&manifest)?;
        let a = m.choose(target)?;
        let sig = if local {
            read_input(Path::new(&rest[1]), 16384)?
        } else {
            fetch(
                &format!("{BASE}/download/v{}/manifest.json.sig", m.version),
                16384,
                &work,
            )?
        };
        verify_signature(&work, &key, &manifest, &sig)?;
        let higher = version(&m.version)? > version(&r.highest)?;
        if cmd == "check" {
            println!(
                "{}",
                serde_json::json!({"current":r.current.version,"highest":r.highest,"latest":m.version,"available":higher})
            );
            return Ok(());
        }
        if cmd == "auto" && !higher {
            return Ok(());
        }
        require(higher)?;
        let bytes = if local {
            read_input(Path::new(&rest[2]), MAX_ZIP)?
        } else {
            fetch(
                &format!("{BASE}/download/v{}/{}", m.version, a.filename),
                a.size,
                &work,
            )?
        };
        let staged = work.join("app");
        zip_stage(&bytes, &staged, a, target)?;
        let stage = updates.path.join(format!("backup-{}", nonce()?));
        rename_between(
            &Tree::open(&work)?,
            OsStr::new("app"),
            &updates,
            stage.file_name().ok_or(ERR)?,
            libc::RENAME_EXCL,
        )?;
        updates.fd.sync_all()?;
        activate(
            &root,
            &updates,
            &r,
            &Installed {
                version: m.version.clone(),
                pin: a.bundle_pin.clone(),
            },
            &stage,
        )?;
        println!("relyra: updated");
        Ok(())
    })();
    // Work owns only its temporary files. An interrupted or uncertain exchange leaves the
    // pending receipt and separate backup, never deletes runtime state or app.
    fs::remove_dir_all(&work)?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::write::SimpleFileOptions;
    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            let p = std::env::temp_dir()
                .canonicalize()
                .unwrap()
                .join(format!("relyra-update-fixture-{}", nonce().unwrap()));
            create_dir(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn fixture_app(path: &Path, variant: &str) -> String {
        let t = Target::current().unwrap();
        create_dir(path).unwrap();
        let mut assets = BTreeMap::new();
        for s in role_specs(t, false, false, false, false, true) {
            let mut b = match s.kind {
                Kind::Host => {
                    let mut b = vec![0; 40];
                    b[..4].copy_from_slice(&0xfeedfacfu32.to_le_bytes());
                    b[4..8].copy_from_slice(
                        &(if t.arch == Arch::Arm64 {
                            0x0100000cu32
                        } else {
                            0x01000007u32
                        })
                        .to_le_bytes(),
                    );
                    b[12..16].copy_from_slice(&2u32.to_le_bytes());
                    b[16..20].copy_from_slice(&1u32.to_le_bytes());
                    b[20..24].copy_from_slice(&8u32.to_le_bytes());
                    b[36..40].copy_from_slice(&8u32.to_le_bytes());
                    b
                }
                Kind::Guest => {
                    let mut b = vec![0; 120];
                    b[..6].copy_from_slice(b"\x7fELF\x02\x01");
                    b[16..18].copy_from_slice(&2u16.to_le_bytes());
                    b[18..20].copy_from_slice(&t.arch.machine().to_le_bytes());
                    b[32..40].copy_from_slice(&64u64.to_le_bytes());
                    b[54..56].copy_from_slice(&56u16.to_le_bytes());
                    b[56..58].copy_from_slice(&1u16.to_le_bytes());
                    b[64..68].copy_from_slice(&1u32.to_le_bytes());
                    b
                }
                _ => format!("synthetic {} {variant}", s.path).into_bytes(),
            };
            // Different host binary too; do not execute this fixture.
            if matches!(s.kind, Kind::Host) {
                b.extend(variant.as_bytes());
            }
            assets.insert(
                s.path,
                Asset {
                    bytes: b,
                    mtime: Time {
                        sec: 1771234567,
                        nsec: 123456789,
                    },
                },
            );
        }
        let pin = finish_kind(&path.join("bundle"), assets, t, false, false, false, true).unwrap();
        let verified = VerifiedBundle::verify_local(&path.join("bundle"), &pin, t).unwrap();
        for name in ["Lyra.command", "Lyra.sh"] {
            write_new(
                &path.join(name),
                distribution::script(&verified).as_bytes(),
                0o700,
            )
            .unwrap();
        }
        pin
    }
    fn archive(path: &Path, extra: Option<&str>) -> Vec<u8> {
        let target = Target::current().unwrap();
        let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let mut files = role_specs(target, false, false, false, true, true)
            .into_iter()
            .map(|s| (format!("bundle/{}", s.path), s.mode))
            .collect::<Vec<_>>();
        files.extend([
            ("Lyra.command".into(), 0o700),
            ("Lyra.sh".into(), 0o700),
            ("bundle/bundle.json".into(), 0o600),
        ]);
        if let Some(extra) = extra {
            files[0].0 = extra.into();
        }
        for (name, mode) in files {
            z.start_file(
                &name,
                SimpleFileOptions::default()
                    .unix_permissions(mode)
                    .compression_method(zip::CompressionMethod::Stored),
            )
            .unwrap();
            let p = path.join(&name);
            if p.starts_with(path) && p.is_file() {
                z.write_all(&fs::read(p).unwrap()).unwrap();
            } else {
                z.write_all(b"synthetic extra").unwrap();
            }
        }
        z.finish().unwrap().into_inner()
    }
    fn state(root: &Path) {
        let state = root.join("state");
        create_dir(&state).unwrap();
        let dir = File::open(&state).unwrap();
        let lock = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(state.join(".runtime-supervisor.lock"))
            .unwrap();
        crate::owner::local_scope::LocalScope::initialize(&state, &dir, &lock, true).unwrap();
        create_dir(&state.join("vms")).unwrap();
        create_dir(&state.join("vms/lyra-qemu-demo")).unwrap();
        write_new(
            &state.join("vms/lyra-qemu-demo/overlay.qcow2"),
            b"synthetic virtual disk",
            0o600,
        )
        .unwrap();
    }
    fn args(values: &[&OsStr]) -> Vec<OsString> {
        values.iter().map(|v| v.to_os_string()).collect()
    }
    #[test]
    fn exact_release_signature_apply_rollback_and_fail_closed() {
        let tmp = Temp::new();
        let root = &tmp.0;
        write_new(
            &root.join(".relyra-layout-v1"),
            b"relyra-layout-v1\n",
            0o600,
        )
        .unwrap();
        cli(args(&[OsStr::new("auto"), root.as_os_str()])).unwrap();
        state(root);
        let old = fixture_app(&root.join("app"), "old");
        create_dir(&root.join("temp")).unwrap();
        let layout = distribution::layout::LayoutScope::detect(
            &root.join("state"),
            &root.join("app/bundle"),
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            owner_status(&layout).unwrap(),
            serde_json::json!({"state":"unenrolled"})
        );
        assert!(owner_configure(&layout, true).is_err());
        verify_launch(&layout, &old).unwrap();
        let next = fixture_app(&root.join("new"), "new");
        let target = Target::current().unwrap();
        let key = root.join("synthetic-key");
        assert!(Command::new("/usr/bin/ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-C", "fixture"])
            .arg("-f")
            .arg(&key)
            .status()
            .unwrap()
            .success());
        let public = root.join("synthetic-key.pub");
        cli(args(&[
            OsStr::new("enroll"),
            root.as_os_str(),
            OsStr::new("1.0.0"),
            OsStr::new(&old),
            public.as_os_str(),
        ]))
        .unwrap();
        assert_eq!(
            owner_status(&layout).unwrap(),
            serde_json::json!({"state":"enrolled","current":"1.0.0","highest":"1.0.0","automatic":false})
        );
        verify_launch(&layout, &old).unwrap();
        assert!(verify_launch(&layout, &"0".repeat(64)).is_err());
        let native_locks = StoppedRuntime::acquire(&root.join("state")).unwrap();
        assert_eq!(owner_configure(&layout, true).unwrap()["automatic"], true);
        assert_eq!(owner_status(&layout).unwrap()["automatic"], true);
        assert_eq!(owner_configure(&layout, false).unwrap()["automatic"], false);
        drop(native_locks);
        let auto = |cmd: &str| cli(args(&[OsStr::new(cmd), root.as_os_str()]));
        auto("auto").unwrap(); // not opted in: must never use the network
        auto("auto-enable").unwrap();
        assert!(auto_enabled(&Tree::open(&root.join("updates")).unwrap()).unwrap());
        auto("auto-disable").unwrap();
        auto("auto").unwrap();
        let updates = Tree::open(&root.join("updates")).unwrap();
        let public_bytes = read_private(&updates, "release.pub", 1024).unwrap();
        let before = checked_receipt(
            &read_private(&updates, "receipt.json", MAX_MANIFEST).unwrap(),
            &public_bytes,
        )
        .unwrap();
        let mut interrupted = before.clone();
        interrupted.pending = true;
        save_receipt(&updates, &interrupted).unwrap();
        assert!(auto("auto").is_err()); // off does not bypass an interrupted manual update
        assert!(verify_launch(&layout, &old).is_err()); // direct launcher cannot bypass pending
        save_receipt(&updates, &before).unwrap();
        verify_launch(&layout, &old).unwrap();
        auto("auto").unwrap();
        let zip = archive(&root.join("new"), None);
        let artifact = Artifact {
            platform: "macos".into(),
            arch: target.arch.guest().into(),
            filename: format!("relyra-macos-{}.zip", target.arch.guest()),
            sha256: digest(&zip),
            size: zip.len(),
            bundle_pin: next.clone(),
        };
        let r = Release {
            schema: 1,
            repository: REPO.into(),
            version: "1.1.0".into(),
            artifacts: vec![artifact],
        };
        let manifest = root.join("manifest.json");
        let signature = root.join("manifest.json.sig");
        let file = root.join("artifact.zip");
        let bytes = serde_json::to_vec(&r).unwrap();
        write_new(&manifest, &bytes, 0o600).unwrap();
        write_new(&file, &zip, 0o600).unwrap();
        assert!(Command::new("/usr/bin/ssh-keygen")
            .args(["-Y", "sign", "-n", "relyra-release", "-f"])
            .arg(&key)
            .arg(&manifest)
            .status()
            .unwrap()
            .success());
        let op = || {
            cli(args(&[
                OsStr::new("apply-local"),
                root.as_os_str(),
                manifest.as_os_str(),
                signature.as_os_str(),
                file.as_os_str(),
            ]))
        };
        // A live owner, cleanup fence, and nonempty snapshot each fail without replacing app.
        let running = StoppedRuntime::acquire(&root.join("state")).unwrap();
        assert!(op().is_err());
        drop(running);
        verify_app(&root.join("app"), &old, target).unwrap();
        let fence = root.join("state/.runtime-cleanup-required");
        write_new(&fence, b"unknown", 0o600).unwrap();
        assert!(op().is_err());
        fs::remove_file(fence).unwrap();
        create_dir(&root.join("state/host-runtime")).unwrap();
        create_dir(&root.join("state/host-runtime/run-unknown")).unwrap();
        assert!(op().is_err());
        fs::remove_dir(root.join("state/host-runtime/run-unknown")).unwrap();
        // Signed bytes changed; detached signature cannot authenticate them.
        fs::write(&manifest, [bytes.as_slice(), b" "].concat()).unwrap();
        assert!(op().is_err());
        fs::write(&manifest, &bytes).unwrap();
        // ZIP digest failure.
        fs::write(&file, b"invalid").unwrap();
        assert!(op().is_err());
        fs::write(&file, &zip).unwrap();
        op().unwrap();
        verify_app(&root.join("app"), &next, target).unwrap();
        assert_eq!(
            fs::read(root.join("state/vms/lyra-qemu-demo/overlay.qcow2")).unwrap(),
            b"synthetic virtual disk"
        );
        assert!(op().is_err()); // same version
        cli(args(&[OsStr::new("rollback"), root.as_os_str()])).unwrap();
        verify_app(&root.join("app"), &old, target).unwrap();
        assert!(op().is_err()); // rollback does not permit replay
        assert!(cli(args(&[OsStr::new("rollback"), root.as_os_str()])).is_err());
    }
    #[test]
    fn rejects_traversal_and_nonstable_versions() {
        let tmp = Temp::new();
        let p = tmp.0.join("fixture");
        let pin = fixture_app(&p, "x");
        let target = Target::current().unwrap();
        let bytes = archive(&p, Some("../outside"));
        let a = Artifact {
            platform: "macos".into(),
            arch: target.arch.guest().into(),
            filename: "".into(),
            sha256: digest(&bytes),
            size: bytes.len(),
            bundle_pin: pin,
        };
        assert!(zip_stage(&bytes, &tmp.0.join("stage"), &a, target).is_err());
        assert!(!tmp.0.join("outside").exists());
        for v in [
            "1.0",
            "01.0.0",
            "1.0.0-alpha",
            "1.2.3+build",
            "1.0.0/..",
            "4294967296.0.0",
        ] {
            assert!(version(v).is_err());
        }
        assert!(version("1.10.0").unwrap() > version("1.2.9").unwrap());
    }
}
