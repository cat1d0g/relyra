//! Only the manifest-pinned fixed restricted Host Shell broker, from the
//! already authorized private Runtime snapshot. No generic executable, argv,
//! environment, cwd, project grant, or approval endpoint.
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs::{self, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use std::{ffi::CString, thread};

const MAX_BROKER: u64 = 16 * 1024 * 1024;
const BROKER: &str = "shell/target/debug/lyra-shell-host";
fn denied() -> io::Error {
    io::Error::other("Restricted Shell broker unavailable")
}
type Stamp = (u64, u64, u32, u32, u64, u64, i64, i64, i64, i64);
fn stamp(m: &Metadata) -> Stamp {
    (
        m.dev(),
        m.ino(),
        m.mode(),
        m.uid(),
        m.nlink(),
        m.size(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec(),
    )
}
fn identity(m: &Metadata) -> (u64, u64) {
    (m.dev(), m.ino())
}
fn private_dir(m: &Metadata) -> bool {
    m.is_dir() && m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o077 == 0
}
fn physical_dir(path: &Path) -> io::Result<Metadata> {
    if !path.is_absolute() || path.canonicalize()? != path {
        return Err(denied());
    }
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() {
        return Err(denied());
    }
    Ok(meta)
}
fn overlap(a: &Path, b: &Path) -> io::Result<bool> {
    let ai = identity(&fs::metadata(a)?);
    let bi = identity(&fs::metadata(b)?);
    for p in a.ancestors() {
        if identity(&fs::metadata(p)?) == bi {
            return Ok(true);
        }
    }
    for p in b.ancestors() {
        if identity(&fs::metadata(p)?) == ai {
            return Ok(true);
        }
    }
    Ok(false)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    root: String,
    pin: String,
    key: String,
    project: String,
    device: u64,
    inode: u64,
    home: String,
    selection: Option<Value>,
    protected: Option<Value>,
}
impl Config {
    fn parse(raw: &[u8]) -> io::Result<Self> {
        if !cfg!(target_os = "macos") || unsafe { libc::geteuid() } == 0 || raw.len() > 1024 * 1024
        {
            return Err(denied());
        }
        let value = crate::strict_json::parse_utf8(raw).map_err(|_| denied())?;
        let c: Self = serde_json::from_value(value).map_err(|_| denied())?;
        let ishex = |s: &str, n: usize| {
            s.len() == n
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        };
        if !ishex(&c.pin, 64)
            || !ishex(&c.key, 16)
            || !Path::new(&c.home).is_absolute()
            || c.home.contains('\0')
        {
            return Err(denied());
        }
        if c.selection.is_some() != c.protected.is_some() {
            return Err(denied());
        }
        if let Some(s) = &c.selection {
            let row = s.as_object().ok_or_else(denied)?;
            let keys = ["path", "device", "inode", "binDevice", "binInode"];
            if row.len() != keys.len()
                || keys
                    .iter()
                    .any(|k| !row.get(*k).is_some_and(Value::is_string))
            {
                return Err(denied());
            }
            let path = row["path"].as_str().ok_or_else(denied)?;
            if !Path::new(path).is_absolute() || path.len() > 4096 || path.contains('\0') {
                return Err(denied());
            }
            for k in keys.iter().skip(1) {
                let text = row[*k].as_str().ok_or_else(denied)?;
                let n = text.parse::<u64>().map_err(|_| denied())?;
                if n.to_string() != text {
                    return Err(denied());
                }
            }
            let paths = c
                .protected
                .as_ref()
                .and_then(Value::as_array)
                .filter(|a| !a.is_empty() && a.len() <= 256)
                .ok_or_else(denied)?;
            if paths.iter().any(|p| {
                p.as_str()
                    .is_none_or(|s| !Path::new(s).is_absolute() || s.contains('\0'))
            }) {
                return Err(denied());
            }
        }
        Ok(c)
    }
}
/// Private one-use copy of exact manifest bytes; cleanup never traverses or
/// removes unrelated files. The snapshot root itself remains the owner asset.
struct Artifact {
    dir: PathBuf,
    dir_id: (u64, u64),
    path: PathBuf,
    file_id: Option<(u64, u64)>,
    file_stamp: Option<Stamp>,
}
impl Artifact {
    fn new(root: &Path) -> io::Result<Self> {
        let mut pattern = CString::new(root.join(".shell-broker-XXXXXX").as_os_str().as_bytes())
            .map_err(|_| denied())?
            .into_bytes_with_nul();
        if unsafe { libc::mkdtemp(pattern.as_mut_ptr().cast()) }.is_null() {
            return Err(io::Error::last_os_error());
        }
        pattern.pop();
        let dir = PathBuf::from(std::ffi::OsString::from_vec(pattern));
        let m = fs::symlink_metadata(&dir)?;
        if !private_dir(&m) {
            return Err(denied());
        }
        Ok(Self {
            path: dir.join("lyra-shell-host"),
            dir_id: identity(&m),
            dir,
            file_id: None,
            file_stamp: None,
        })
    }
    fn verify_dir(&self) -> io::Result<()> {
        let m = physical_dir(&self.dir)?;
        if !private_dir(&m) || identity(&m) != self.dir_id {
            return Err(denied());
        }
        Ok(())
    }
    fn verify_copy(&self) -> io::Result<()> {
        self.verify_dir()?;
        let copied = fs::symlink_metadata(&self.path)?;
        if self.file_stamp != Some(stamp(&copied))
            || !copied.is_file()
            || copied.nlink() != 1
            || copied.mode() & 0o777 != 0o500
        {
            return Err(denied());
        }
        Ok(())
    }
    fn cleanup(&mut self) -> io::Result<()> {
        if self.verify_dir().is_err() {
            return Err(denied());
        }
        if let Some(s) = self.file_id {
            let m = fs::symlink_metadata(&self.path)?;
            if !m.is_file()
                || m.nlink() != 1
                || identity(&m) != s
                || m.uid() != unsafe { libc::geteuid() }
            {
                return Err(denied());
            }
            fs::remove_file(&self.path)?;
            self.file_id = None;
        }
        // Never recursive deletion or removing a changed named directory.
        self.verify_dir()?;
        fs::remove_dir(&self.dir)
    }
}
impl Drop for Artifact {
    fn drop(&mut self) {
        let _ = self.cleanup();
    }
}
fn stage(c: &Config) -> io::Result<Artifact> {
    let root = Path::new(&c.root);
    let project = Path::new(&c.project);
    let r = physical_dir(root)?;
    let p = physical_dir(project)?;
    if !private_dir(&r) || identity(&p) != (c.device, c.inode) || overlap(root, project)? {
        return Err(denied());
    }
    let exe = root.join(BROKER);
    if exe.canonicalize()? != exe {
        return Err(denied());
    }
    let before = fs::symlink_metadata(&exe)?;
    if !before.is_file()
        || before.uid() != unsafe { libc::geteuid() }
        || before.nlink() != 1
        || before.mode() & 0o7022 != 0
        || before.mode() & 0o100 == 0
        || before.len() < 4
        || before.len() > MAX_BROKER
    {
        return Err(denied());
    }
    let mut source = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(&exe)?;
    let saved = stamp(&before);
    if stamp(&source.metadata()?) != saved {
        return Err(denied());
    }
    let mut artifact = Artifact::new(root)?;
    artifact.verify_dir()?;
    let mut dest = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&artifact.path)?;
    artifact.file_id = Some(identity(&dest.metadata()?));
    let mut hash = Sha256::new();
    let mut buf = [0u8; 65536];
    let mut total = 0u64;
    let mut magic = [0u8; 4];
    loop {
        let n = source.read(&mut buf)?;
        if n == 0 {
            break;
        }
        if total < 4 {
            let start = total as usize;
            let take = (4 - start).min(n);
            magic[start..start + take].copy_from_slice(&buf[..take]);
        }
        total += n as u64;
        if total > before.len() {
            return Err(denied());
        }
        hash.update(&buf[..n]);
        dest.write_all(&buf[..n])?;
    }
    let dig = format!("{:x}", hash.finalize());
    let mach = u32::from_be_bytes(magic);
    if total != before.len()
        || dig != c.pin
        || !matches!(
            mach,
            0xfeedfacf | 0xcffaedfe | 0xcafebabe | 0xbebafeca | 0xcafebabf | 0xbfbafeca
        )
        || stamp(&source.metadata()?) != saved
        || stamp(&fs::symlink_metadata(&exe)?) != saved
        || exe.canonicalize()? != exe
    {
        return Err(denied());
    }
    dest.set_permissions(fs::Permissions::from_mode(0o500))?;
    let staged = dest.metadata()?;
    if identity(&staged) != artifact.file_id.ok_or_else(denied)?
        || stamp(&staged) != stamp(&fs::symlink_metadata(&artifact.path)?)
        || staged.len() != before.len()
        || staged.nlink() != 1
    {
        return Err(denied());
    }
    artifact.file_stamp = Some(stamp(&staged));
    drop(dest); // macOS may refuse execution while the copy is write-open.
    artifact.verify_dir()?;
    if identity(&physical_dir(root)?) != identity(&r)
        || identity(&physical_dir(project)?) != identity(&p)
    {
        return Err(denied());
    }
    Ok(artifact)
}
pub(super) struct BrokerChild {
    pub(super) child: Child,
    artifact: Artifact,
    completed: bool,
}
impl BrokerChild {
    pub(super) fn spawn(raw: &[u8]) -> io::Result<Self> {
        let c = Config::parse(raw)?;
        let artifact = stage(&c)?;
        let spec = serde_json::to_string(&json!({c.key: c.project})).map_err(|_| denied())?;
        let mut command = Command::new(&artifact.path);
        command.args(["--roots-json", &spec]);
        if let (Some(s), Some(p)) = (c.selection, c.protected) {
            command
                .arg("--toolchain-json")
                .arg(serde_json::to_string(&s).map_err(|_| denied())?)
                .arg("--protected-json")
                .arg(serde_json::to_string(&p).map_err(|_| denied())?);
        }
        command
            .args(["/bin/bash", "300"])
            .env_clear()
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .env("HOME", &c.home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        // Match Python Popen(close_fds=True, restore_signals=True). Child-only
        // async-signal-safe descriptor/handler syscalls; no inherited owner fd.
        let mut limit = std::mem::MaybeUninit::<libc::rlimit>::uninit();
        if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, limit.as_mut_ptr()) } < 0 {
            return Err(io::Error::last_os_error());
        }
        let mut limit = unsafe { limit.assume_init() }.rlim_cur;
        // A descriptor may predate a lowered soft limit. Inspect numbers only
        // before fork; after fork close-on-exec every possible descriptor.
        for entry in fs::read_dir("/dev/fd")? {
            let item = entry?;
            if let Some(fd) = item
                .file_name()
                .to_str()
                .and_then(|s| s.parse::<u64>().ok())
            {
                limit = limit.max(fd.saturating_add(1));
            }
        }
        if limit > 1_048_576 {
            return Err(denied());
        }
        unsafe {
            command.pre_exec(move || {
                for fd in 3..limit as i32 {
                    if libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) < 0 {
                        let e = io::Error::last_os_error();
                        if e.raw_os_error() != Some(libc::EBADF) {
                            return Err(e);
                        }
                    }
                }
                if libc::signal(libc::SIGPIPE, libc::SIG_DFL) == libc::SIG_ERR
                    || libc::signal(libc::SIGXFSZ, libc::SIG_DFL) == libc::SIG_ERR
                {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        artifact.verify_copy()?;
        let child = command.spawn()?;
        Ok(Self {
            child,
            artifact,
            completed: false,
        })
    }
    pub(super) fn finish(&mut self) -> io::Result<()> {
        if self.completed {
            return Ok(());
        }
        self.completed = true;
        // Only this native Child can reap; never signal a reaped or unknown PID.
        let process = (|| {
            if self.child.try_wait()?.is_some() {
                return Ok(());
            }
            let pid = i32::try_from(self.child.id()).map_err(|_| denied())?;
            if unsafe { libc::kill(pid, libc::SIGTERM) } < 0 {
                let e = io::Error::last_os_error();
                if e.raw_os_error() != Some(libc::ESRCH) {
                    return Err(e);
                }
            }
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                if self.child.try_wait()?.is_some() {
                    return Ok(());
                }
                if Instant::now() >= deadline {
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
            if self.child.try_wait()?.is_none() {
                self.child.kill()?;
                self.child.wait()?;
                // As before, only the broker itself can reap its separate
                // sandbox process group. Forced broker termination is uncertain.
                return Err(denied());
            }
            Ok(())
        })();
        let cleaned = self.artifact.cleanup();
        process.and(cleaned)
    }
}
impl Drop for BrokerChild {
    fn drop(&mut self) {
        if !self.completed {
            let _ = self.finish();
        }
    }
}
