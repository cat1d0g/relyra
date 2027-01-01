//! Staged synthetic fixture only: one exact native Basic shell operation.
//! Reuses the existing shell-host broker and native bridge slot. No arbitrary
//! command, paths, tools/install grant, output projection, or extra endpoint.
use super::{
    exact, id, id_field_project, FixtureBridgeScope, PaseoShellAuthority, DENY, OWNER_DENY, SCOPE,
    STALE,
};
use crate::{
    error::{Error, Result},
    strict_json,
};
use lyra_runtime_core::{Bridge, OwnerBridgeState};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    ffi::CString,
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Write},
    os::unix::{
        fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
        io::{AsRawFd, RawFd},
        net::UnixStream,
    },
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
    thread,
    time::{Duration, Instant},
};

pub(super) const COMMAND: &str = "umask 077; set -C; printf 'native-owner-shell-fixture\\n' > native-shell-witness.txt && printf 'native-owner-shell-fixture\\n'";
const WITNESS: &str = "native-shell-witness.txt";
const OUTPUT: &[u8] = b"native-owner-shell-fixture\n";
const EXECUTION: Duration = Duration::from_secs(8);
const BROKER_BYTES: u64 = 16 * 1024 * 1024;
const FRAME: usize = 65536;
const TOTAL: usize = 256 * 1024;
const FAILED: Error = Error::Project("Synthetic host shell unavailable");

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
fn inspect_binary(path: &Path) -> Result<(File, Stamp, [u8; 32])> {
    if path.canonicalize()? != path {
        return Err(FAILED);
    }
    let before = fs::symlink_metadata(path)?;
    if !before.is_file()
        || before.uid() != unsafe { libc::geteuid() }
        || before.nlink() != 1
        || before.mode() & 0o022 != 0
        || before.mode() & 0o111 == 0
        || before.len() == 0
        || before.len() > BROKER_BYTES
    {
        return Err(FAILED);
    }
    let mut f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)?;
    let saved = stamp(&before);
    if stamp(&f.metadata()?) != saved {
        return Err(FAILED);
    }
    let mut h = Sha256::new();
    let mut buffer = [0; 8192];
    let mut total = 0u64;
    loop {
        let n = f.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > BROKER_BYTES {
            return Err(FAILED);
        }
        h.update(&buffer[..n]);
    }
    if total != before.len()
        || stamp(&f.metadata()?) != saved
        || stamp(&fs::symlink_metadata(path)?) != saved
    {
        return Err(FAILED);
    }
    Ok((f, saved, h.finalize().into()))
}

/// Construct only from the trusted owner-selected runtime code snapshot, not
/// guest/desktop request data. Pin the already-installed broker; no build,
/// fallback executable or environment-based toolchain during a request.
pub(crate) struct FixedBroker {
    path: PathBuf,
    file: File,
    stamp: Stamp,
    digest: [u8; 32],
    poisoned: AtomicBool,
    active: AtomicBool,
}
impl FixedBroker {
    #[cfg(test)]
    pub(super) fn from_runtime_assets(runtime: &Path) -> Result<Self> {
        if runtime.file_name().and_then(|n| n.to_str()) != Some("runtime")
            || runtime.canonicalize()? != runtime
        {
            return Err(FAILED);
        }
        let path = runtime
            .parent()
            .ok_or(FAILED)?
            .join("shell/target/debug/lyra-shell-host");
        Self::from_path(path)
    }
    pub(crate) fn from_bundle_assets(runtime: &Path, pin: [u8; 32]) -> Result<Self> {
        if !cfg!(target_os = "macos")
            || runtime.file_name().and_then(|n| n.to_str()) != Some("runtime")
            || runtime.canonicalize()? != runtime
        {
            return Err(FAILED);
        }
        let b = Self::from_path(runtime.join("native/lyra-shell-host"))?;
        if b.digest != pin {
            return Err(FAILED);
        }
        Ok(b)
    }
    fn from_path(path: PathBuf) -> Result<Self> {
        let (file, stamp, digest) = inspect_binary(&path)?;
        Ok(Self {
            path,
            file,
            stamp,
            digest,
            poisoned: AtomicBool::new(false),
            active: AtomicBool::new(false),
        })
    }
    pub(crate) fn poisoned(&self) -> bool {
        self.poisoned.load(Ordering::Acquire)
    }
    fn poison(&self) {
        self.poisoned.store(true, Ordering::Release)
    }
    /// Called only after bridge.close, so not-yet-started claims cannot
    /// spawn. Any active admitted broker must certify its own cleanup.
    pub(crate) fn wait_idle(&self) -> Result<()> {
        let until = Instant::now() + Duration::from_secs(12);
        while self.active.load(Ordering::Acquire) {
            if Instant::now() >= until {
                self.poison();
                return Err(FAILED);
            }
            thread::sleep(Duration::from_millis(20));
        }
        if self.poisoned() {
            Err(FAILED)
        } else {
            Ok(())
        }
    }
    fn begin(&self) -> Result<ActiveBroker<'_>> {
        if self.poisoned()
            || self
                .active
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
        {
            return Err(FAILED);
        }
        let guard = ActiveBroker(self);
        if self.poisoned() {
            return Err(FAILED);
        }
        Ok(guard)
    }
    fn verify(&self) -> Result<()> {
        if self.poisoned() {
            return Err(FAILED);
        }
        let (_, now, digest) = inspect_binary(&self.path)?;
        if now != self.stamp || digest != self.digest || stamp(&self.file.metadata()?) != self.stamp
        {
            return Err(FAILED);
        }
        Ok(())
    }
}

struct ActiveBroker<'a>(&'a FixedBroker);
impl Drop for ActiveBroker<'_> {
    fn drop(&mut self) {
        self.0.active.store(false, Ordering::Release)
    }
}

fn witness_path(scope: &FixtureBridgeScope) -> Result<PathBuf> {
    scope.verify()?;
    // Harden the existing disposable bridge scope to the one owner fixture
    // project. No caller path, sibling root or production scope admitted.
    let fixture = scope.state.path().parent().ok_or(SCOPE)?;
    if scope.root != fixture.join("project") {
        return Err(SCOPE);
    }
    Ok(scope.root.join(WITNESS))
}
fn absent(scope: &FixtureBridgeScope) -> Result<()> {
    match fs::symlink_metadata(witness_path(scope)?) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        _ => Err(FAILED),
    }
}
fn checked_witness(scope: &FixtureBridgeScope) -> Result<()> {
    let path = witness_path(scope)?;
    let before = fs::symlink_metadata(&path)?;
    if !before.is_file()
        || before.uid() != unsafe { libc::geteuid() }
        || before.nlink() != 1
        || before.mode() & 0o777 != 0o600
        || before.len() != OUTPUT.len() as u64
    {
        return Err(FAILED);
    }
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(&path)?;
    let saved = stamp(&before);
    if stamp(&file.metadata()?) != saved {
        return Err(FAILED);
    }
    let mut data = [0u8; OUTPUT.len() + 1];
    let mut n = 0;
    while n < data.len() {
        let got = file.read(&mut data[n..])?;
        if got == 0 {
            break;
        }
        n += got;
    }
    if &data[..n] != OUTPUT
        || stamp(&file.metadata()?) != saved
        || stamp(&fs::symlink_metadata(&path)?) != saved
    {
        return Err(FAILED);
    }
    scope.verify()
}

fn wait_read(fd: RawFd, deadline: Instant, cancelled: &impl Fn() -> bool) -> Result<()> {
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if cancelled() || left.is_zero() {
            return Err(FAILED);
        }
        let mut p = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let millis = left.min(Duration::from_millis(50)).as_millis().max(1) as i32;
        let result = unsafe { libc::poll(&mut p, 1, millis) };
        if result < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return Err(FAILED);
        }
        if result > 0 {
            if p.revents & (libc::POLLIN | libc::POLLHUP) != 0 {
                return Ok(());
            }
            return Err(FAILED);
        }
    }
}
fn read_exact(
    r: &mut (impl Read + AsRawFd),
    buf: &mut [u8],
    deadline: Instant,
    cancelled: &impl Fn() -> bool,
) -> Result<()> {
    let mut i = 0;
    while i < buf.len() {
        wait_read(r.as_raw_fd(), deadline, cancelled)?;
        match r.read(&mut buf[i..]) {
            Ok(0) => return Err(FAILED),
            Ok(n) => i += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return Err(FAILED),
        }
    }
    Ok(())
}
fn line(
    r: &mut (impl Read + AsRawFd),
    deadline: Instant,
    cancelled: &impl Fn() -> bool,
) -> Result<Vec<u8>> {
    let mut output = Vec::new();
    for _ in 0..FRAME {
        let mut ch = [0];
        read_exact(r, &mut ch, deadline, cancelled)?;
        if ch[0] == b'\n' {
            return Ok(output);
        }
        output.push(ch[0]);
    }
    Err(FAILED)
}
fn result(
    r: &mut (impl Read + AsRawFd),
    deadline: Instant,
    cancelled: &impl Fn() -> bool,
) -> Result<()> {
    let mut total = 0;
    let mut stdout = Vec::new();
    loop {
        let mut h = [0u8; 5];
        read_exact(r, &mut h, deadline, cancelled)?;
        let n = u32::from_be_bytes(h[1..].try_into().unwrap()) as usize;
        if n > FRAME || !matches!(h[0], 1..=3) {
            return Err(FAILED);
        }
        let mut data = vec![0; n];
        read_exact(r, &mut data, deadline, cancelled)?;
        if h[0] == 3 {
            return if data == [0] && stdout == OUTPUT {
                Ok(())
            } else {
                Err(FAILED)
            };
        }
        total += n;
        // Never deliver unfiltered raw output (including diagnostics) to
        // the guest. Exact fixed stdout and no stderr only.
        if total > TOTAL || h[0] != 1 || stdout.len() + n > OUTPUT.len() {
            return Err(FAILED);
        }
        stdout.extend(data);
        if !OUTPUT.starts_with(&stdout) {
            return Err(FAILED);
        }
    }
}

/// Existing broker owns the command group; a forced broker death cannot
/// certify cleanup of that distinct group. The adapter therefore fences the
/// whole fixture's retained broker on any abnormal/uncertain reaping, closes
/// its native bridge, and never returns operation success or retries.
struct BrokerChild<'a> {
    child: Child,
    broker: &'a FixedBroker,
    transport: Option<PathBuf>,
    finished: bool,
}
impl BrokerChild<'_> {
    fn finish(&mut self) -> Result<()> {
        if self.finished {
            return Err(FAILED);
        }
        self.finished = true;
        let done = || -> Result<bool> {
            // Caller has already closed command socket and both pipes.
            // Broker's TERM handler drops the LocalSet, including Group
            // guard, before normal main exit. Status success and transport
            // disappearance are required; forced termination is uncertain.
            let pid = self.child.id() as i32;
            let clean_status = |status: std::process::ExitStatus| {
                let Some(path) = self.transport.as_ref() else {
                    return false;
                };
                let Some(parent) = path.parent() else {
                    return false;
                };
                status.success()
                    && matches!(fs::symlink_metadata(path),Err(e) if e.kind()==io::ErrorKind::NotFound)
                    && matches!(fs::symlink_metadata(parent),Err(e) if e.kind()==io::ErrorKind::NotFound)
            };
            for (term, wait) in [
                (false, Duration::from_millis(100)),
                (true, Duration::from_secs(2)),
            ] {
                // Only signal a still-waitable exact child after the sole
                // reaper confirms it has not exited. ECHILD/wait failure
                // never permits guessing a possibly recycled PID.
                if term {
                    match self.child.try_wait()? {
                        Some(status) => return Ok(clean_status(status)),
                        None => {
                            if unsafe { libc::kill(pid, libc::SIGTERM) } < 0 {
                                let e = io::Error::last_os_error();
                                if e.raw_os_error() != Some(libc::ESRCH) {
                                    return Err(FAILED);
                                }
                            }
                        }
                    }
                }
                let end = Instant::now() + wait;
                loop {
                    if let Some(status) = self.child.try_wait()? {
                        return Ok(clean_status(status));
                    }
                    if Instant::now() >= end {
                        break;
                    }
                    thread::sleep(Duration::from_millis(20));
                }
            }
            // Force-killing a known waitable broker never proves cleanup of
            // the separate shell group. No signal/wait retry on uncertainty.
            if self.child.try_wait()?.is_none() {
                self.child.kill()?;
                let _ = self.child.wait()?;
            }
            Ok(false)
        };
        let mut done = done;
        match done() {
            Ok(true) => Ok(()),
            _ => {
                self.broker.poison();
                Err(FAILED)
            }
        }
    }
}
impl Drop for BrokerChild<'_> {
    fn drop(&mut self) {
        if !self.finished {
            let _ = self.finish();
        }
    }
}
fn socket_path(raw: &[u8]) -> Result<(PathBuf, Stamp, Stamp)> {
    let text = std::str::from_utf8(raw).map_err(|_| FAILED)?;
    let path = Path::new(text);
    if !path.is_absolute() || path.file_name().and_then(|n| n.to_str()) != Some("shell") {
        return Err(FAILED);
    }
    let parent = path.parent().ok_or(FAILED)?.canonicalize()?;
    if parent.parent() != Some(Path::new("/tmp").canonicalize()?.as_path())
        || !parent
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with(".tmp"))
    {
        return Err(FAILED);
    }
    let dir = fs::symlink_metadata(&parent)?;
    let socket = fs::symlink_metadata(parent.join("shell"))?;
    if !dir.is_dir()
        || dir.uid() != unsafe { libc::geteuid() }
        || dir.mode() & 0o077 != 0
        || !socket.file_type().is_socket()
        || socket.uid() != dir.uid()
    {
        return Err(FAILED);
    }
    Ok((parent.join("shell"), stamp(&dir), stamp(&socket)))
}
fn prompt_id(raw: &[u8], project: &str) -> Result<u64> {
    let p = strict_json::parse(raw).map_err(|_| FAILED)?;
    if !exact(&p, &["id", "workspace", "cwd", "command"])
        || p["workspace"] != project
        || p["cwd"] != "/workspace"
        || p["command"] != COMMAND
    {
        return Err(FAILED);
    }
    p["id"].as_u64().filter(|n| *n > 0).ok_or(FAILED)
}
fn send_request(socket: &mut UnixStream, project: &str) -> Result<()> {
    let raw = serde_json::to_vec(
        &json!({"version":1,"workspace":project,"cwd":"/workspace","command":COMMAND}),
    )
    .map_err(|_| FAILED)?;
    let n = raw.len() as u32;
    socket.write_all(&[0])?;
    socket.write_all(&n.to_be_bytes())?;
    socket.write_all(&raw)?;
    Ok(())
}
fn yes(pipe: &mut ChildStdin, number: u64) -> Result<()> {
    writeln!(pipe, "yes {number}")?;
    pipe.flush()?;
    Ok(())
}
#[cfg(target_os = "macos")]
fn local_peer(socket: &UnixStream) -> bool {
    let mut uid = 0;
    let mut gid = 0;
    (unsafe { libc::getpeereid(socket.as_raw_fd(), &mut uid, &mut gid) }) == 0
        && uid == unsafe { libc::geteuid() }
}
#[cfg(not(target_os = "macos"))]
fn local_peer(_: &UnixStream) -> bool {
    false
}
fn execute(
    scope: &FixtureBridgeScope,
    broker: &FixedBroker,
    deadline: Instant,
    cancelled: &impl Fn() -> bool,
) -> Result<()> {
    let _active = broker.begin()?;
    if !cfg!(target_os = "macos") || cancelled() || Instant::now() >= deadline {
        return Err(FAILED);
    }
    absent(scope)?;
    broker.verify()?;
    let spec =
        serde_json::to_string(&json!({scope.project.as_str():scope.root})).map_err(|_| FAILED)?;
    let mut child = BrokerChild {
        child: Command::new(&broker.path)
            .args(["--roots-json", &spec, "/bin/bash", "8"])
            .env_clear()
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .env("HOME", scope.state.path().parent().ok_or(FAILED)?)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?,
        broker,
        transport: None,
        finished: false,
    };
    let answer = (|| {
        broker.verify()?;
        let mut stdout = child.child.stdout.take().ok_or(FAILED)?;
        let mut stdin = child.child.stdin.take().ok_or(FAILED)?;
        let (path, dir_stat, socket_stat) = socket_path(&line(&mut stdout, deadline, cancelled)?)?;
        child.transport = Some(path.clone());
        let mut socket = UnixStream::connect(&path)?;
        socket.set_write_timeout(Some(Duration::from_secs(1)))?;
        if !local_peer(&socket)
            || stamp(&fs::symlink_metadata(path.parent().ok_or(FAILED)?)?) != dir_stat
            || stamp(&fs::symlink_metadata(&path)?) != socket_stat
        {
            return Err(FAILED);
        }
        send_request(&mut socket, &scope.project)?;
        let number = prompt_id(&line(&mut stdout, deadline, cancelled)?, &scope.project)?;
        // Fresh owner share/index/inode validation after broker I/O, before the
        // actual Basic authorization. No stale admission or tools/install.
        absent(scope)?;
        broker.verify()?;
        if cancelled() || Instant::now() >= deadline {
            return Err(FAILED);
        }
        yes(&mut stdin, number)?;
        result(&mut socket, deadline, cancelled)?;
        checked_witness(scope)?;
        Ok(())
    })();
    // The closure has dropped the socket and pipes even on errors.
    child.finish()?;
    answer
}

/// Only created by atomically consuming the existing owner's native pending
/// slot under the current authenticated Paseo scope. Owner transition and
/// authorization locks must be released before running the broker.
/// Dropping an unfinished claim closes the bridge (never replay).
pub(super) struct FixedClaim<'a> {
    transition: &'a Mutex<()>,
    bridge: &'a Bridge,
    scope: &'a FixtureBridgeScope,
    broker: &'a FixedBroker,
    request: CString,
    allow: bool,
    admitted: bool,
    deadline: Instant,
    finished: bool,
}
pub(super) struct FixedAdmission<'a> {
    pub(super) transition: &'a Mutex<()>,
    pub(super) bridge: &'a Bridge,
    pub(super) scope: &'a FixtureBridgeScope,
    pub(super) broker: &'a FixedBroker,
}
impl<'a> FixedAdmission<'a> {
    /// Caller supplies the actual current Paseo shell authority. It is
    /// checked under the short native approval transition lock; execution
    /// happens after both guards are released. No authorization by command
    /// string, bridge token alone, or a stale desktop session.
    pub(super) fn claim<A: PaseoShellAuthority>(
        &self,
        authority: &A,
        presented: &str,
        approval: &str,
        allow: bool,
    ) -> Option<Result<FixedClaim<'a>>> {
        authority.with_authenticated_shell(presented, || {
            let _short = self.transition.lock().map_err(|_| SCOPE)?;
            if self.broker.poisoned() {
                self.bridge.owner_close();
                return Err(FAILED);
            }
            self.claim_locked(approval, allow)
        })
    }
    fn claim_locked(&self, approval: &str, allow: bool) -> Result<FixedClaim<'a>> {
        let Self {
            transition,
            bridge,
            scope,
            broker,
        } = *self;
        let mut remaining = 0;
        let pending = bridge.owner_view(None, Some(&mut remaining)).ok_or(STALE)?;
        let v = strict_json::parse(pending.as_bytes()).map_err(|_| SCOPE)?;
        if !exact(&v, &["id", "project", "cwd", "command", "approval"])
            || id_field_project(&v)? != scope.project
            || v["cwd"] != "."
            || v["command"] != COMMAND
            || id(&v, "approval", 32)? != approval
            || remaining == 0
        {
            return Err(STALE);
        }
        let request = CString::new(id(&v, "id", 32)?).map_err(|_| SCOPE)?;
        let token = CString::new(approval).map_err(|_| SCOPE)?;
        let record = bridge
            .owner_view(Some(&token), Some(&mut remaining))
            .ok_or(STALE)?;
        if record != pending {
            bridge.owner_close();
            return Err(SCOPE);
        }
        Ok(FixedClaim {
            transition,
            bridge,
            scope,
            broker,
            request,
            allow,
            admitted: scope.verify().is_ok(),
            deadline: Instant::now() + EXECUTION,
            finished: false,
        })
    }
}
impl FixedClaim<'_> {
    pub(super) fn run(mut self) -> Result<()> {
        let cancelled = || self.bridge.owner_state() == OwnerBridgeState::Closed;
        let ok = self.allow
            && self.admitted
            && execute(self.scope, self.broker, self.deadline, &cancelled).is_ok();
        let (exit, stderr, stdout) = if ok {
            (0, "", std::str::from_utf8(OUTPUT).unwrap())
        } else if !self.allow {
            (126, OWNER_DENY, "")
        } else {
            (126, DENY, "")
        };
        let _short = self.transition.lock().map_err(|_| SCOPE)?;
        if self.broker.poisoned() {
            self.bridge.owner_close();
            return Err(FAILED);
        }
        if !self.bridge.owner_finish(&self.request) {
            return Err(STALE);
        }
        self.finished = true;
        let mut wire=serde_json::to_vec(&json!({"id":self.request.to_str().map_err(|_|SCOPE)?,"stdout":stdout,"stderr":stderr,"exit":exit,"truncated":false})).map_err(|_|SCOPE)?;
        wire.push(b'\n');
        self.bridge.owner_write(&wire)?;
        Ok(())
    }
}
impl Drop for FixedClaim<'_> {
    fn drop(&mut self) {
        if !self.finished {
            self.bridge.owner_close();
        }
    }
}

#[cfg(test)]
#[path = "fixed_shell_tests.rs"]
mod tests;
