//! POSIX launcher lifecycle with an unreaped session leader and durable admission fence.
use std::{
    ffi::{CStr, CString},
    fs::{self, File, Metadata},
    io::{self, Read},
    os::{
        fd::{AsRawFd, FromRawFd, RawFd},
        unix::{ffi::OsStrExt, fs::MetadataExt, net::UnixStream, process::CommandExt},
    },
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

const LOCK: &CStr = c".runtime-supervisor.lock";
const MARKER: &CStr = c".runtime-cleanup-required";
const TICK: Duration = Duration::from_millis(25);
const PROOF_TIMEOUT: Duration = Duration::from_secs(5);
fn uncertain() -> io::Error {
    io::Error::other("Runtime cleanup uncertain; verify processes and disks before manual recovery")
}
fn rc(v: libc::c_int) -> io::Result<libc::c_int> {
    if v < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(v)
    }
}
fn same(a: &Metadata, b: &Metadata) -> bool {
    (a.dev(), a.ino()) == (b.dev(), b.ino())
}
fn private_file(m: &Metadata) -> bool {
    m.is_file() && m.uid() == unsafe { libc::getuid() } && m.mode() & 0o077 == 0 && m.nlink() == 1
}
fn private_dir(m: &Metadata) -> bool {
    m.is_dir() && m.uid() == unsafe { libc::getuid() } && m.mode() & 0o077 == 0
}
fn openat(dir: &File, name: &CStr, flags: i32) -> io::Result<File> {
    let fd = rc(unsafe {
        libc::openat(
            dir.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o600,
        )
    })?;
    Ok(unsafe { File::from_raw_fd(fd) })
}
fn metadata_at(dir: &File, name: &CStr) -> io::Result<libc::stat> {
    let mut m = unsafe { std::mem::zeroed() };
    rc(unsafe {
        libc::fstatat(
            dir.as_raw_fd(),
            name.as_ptr(),
            &mut m,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    })?;
    Ok(m)
}
#[allow(clippy::unnecessary_cast)]
fn matches_at(dir: &File, name: &CStr, file: &File) -> io::Result<bool> {
    let m = metadata_at(dir, name)?;
    let f = file.metadata()?;
    Ok((m.st_dev as u64, m.st_ino as u64) == (f.dev(), f.ino()) && private_file(&f))
}

/// No directory creation here: the external reviewed snapshot preparation
/// supplies an existing, canonical private data directory.
pub(crate) struct SupervisorLock {
    path: PathBuf,
    dir: File,
    lock: File,
    marker: Option<File>,
}
impl SupervisorLock {
    fn lock(path: &Path) -> io::Result<Self> {
        Self::lock_impl(path, true)
    }
    fn lock_impl(path: &Path, create: bool) -> io::Result<Self> {
        if path.canonicalize()? != path {
            return Err(uncertain());
        }
        let raw = CString::new(path.as_os_str().as_bytes()).map_err(|_| uncertain())?;
        let fd = rc(unsafe {
            libc::open(
                raw.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        })?;
        let dir = unsafe { File::from_raw_fd(fd) };
        if !private_dir(&dir.metadata()?) || !same(&dir.metadata()?, &fs::symlink_metadata(path)?) {
            return Err(uncertain());
        }
        let flags = libc::O_RDWR | libc::O_NONBLOCK | if create { libc::O_CREAT } else { 0 };
        let lock = openat(&dir, LOCK, flags)?;
        if !matches_at(&dir, LOCK, &lock)? {
            return Err(uncertain());
        }
        rc(unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) })?;
        let result = Self {
            path: path.to_owned(),
            dir,
            lock,
            marker: None,
        };
        result.revalidate()?;
        Ok(result)
    }
    #[cfg(test)]
    pub(crate) fn acquire(path: &Path) -> io::Result<Self> {
        let result = Self::lock(path)?;
        match metadata_at(&result.dir, MARKER) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(result),
            _ => Err(uncertain()),
        }
    }
    /// Reviewed native or transitional Python preparation already held the one flock. exec
    /// preserves that exact description; reacquiring through an unrelated fd
    /// would introduce a gap or self-deadlock.
    fn inherit(path: &Path) -> io::Result<Self> {
        if path.canonicalize()? != path {
            return Err(uncertain());
        }
        let pid = std::env::var(PID_ENV)
            .ok()
            .and_then(|v| v.parse::<u32>().ok());
        if pid != Some(std::process::id()) {
            return Err(uncertain());
        }
        let fd = std::env::var(LOCK_ENV)
            .ok()
            .and_then(|v| v.parse::<i32>().ok())
            .filter(|v| *v >= 3)
            .ok_or_else(uncertain)?;
        let flags = rc(unsafe { libc::fcntl(fd, libc::F_GETFD) })?;
        rc(unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) })?;
        let raw = CString::new(path.as_os_str().as_bytes()).map_err(|_| uncertain())?;
        let raw_dir = rc(unsafe {
            libc::open(
                raw.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        })?;
        let dir = unsafe { File::from_raw_fd(raw_dir) };
        let lock = unsafe { File::from_raw_fd(fd) };
        let mut result = Self {
            path: path.to_owned(),
            dir,
            lock,
            marker: None,
        };
        result.revalidate()?;
        rc(unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) })?;
        result.revalidate()?;
        // The native launch has armed this exact fence before materializing
        // the run snapshot. The inherited lock spans this exec unchanged.
        let marker = openat(&result.dir, MARKER, libc::O_RDWR | libc::O_NONBLOCK)?;
        let recorded = recovery::read(&result, &marker)?;
        if recorded != recovery::Boot::current() {
            return Err(uncertain());
        }
        result.marker = Some(marker);
        Ok(result)
    }
    fn revalidate(&self) -> io::Result<()> {
        if self.path.canonicalize()? != self.path
            || !private_dir(&self.dir.metadata()?)
            || !same(&self.dir.metadata()?, &fs::symlink_metadata(&self.path)?)
            || !matches_at(&self.dir, LOCK, &self.lock)?
        {
            return Err(uncertain());
        }
        Ok(())
    }
    /// Durably arm before starting the child. Even SIGKILL of the launcher
    /// leaves a conservative manual-recovery gate, not stale PID instructions.
    fn arm(&mut self) -> io::Result<()> {
        self.revalidate()?;
        if self.marker.is_some() {
            return Err(uncertain());
        }
        let marker = openat(
            &self.dir,
            MARKER,
            libc::O_RDWR | libc::O_CREAT | libc::O_EXCL,
        )?;
        if let Some(boot) = recovery::Boot::current() {
            recovery::write(self, &marker, &boot)?;
        }
        self.marker = Some(marker);
        self.marker.as_ref().unwrap().sync_all()?;
        self.dir.sync_all()?;
        self.revalidate()?;
        if !matches_at(&self.dir, MARKER, self.marker.as_ref().unwrap())? {
            return Err(uncertain());
        }
        Ok(())
    }
    /// No implicit Drop unlock, marker deletion or cleanup replay.
    fn clear(&mut self) -> io::Result<()> {
        self.revalidate()?;
        let marker = self.marker.as_ref().ok_or_else(uncertain)?;
        if !matches_at(&self.dir, MARKER, marker)? {
            return Err(uncertain());
        }
        rc(unsafe { libc::unlinkat(self.dir.as_raw_fd(), MARKER.as_ptr(), 0) })?;
        self.dir.sync_all()?;
        self.marker = None;
        Ok(())
    }
}

/// Caller holds exact direct child. No Child.poll/try_wait until all group
/// actions are finished (even a zombie pins its PID).
struct Group {
    child: Child,
    pid: libc::pid_t,
    #[cfg(test)]
    deny_group_proof: bool,
}
impl Group {
    fn new(child: Child) -> Self {
        Self {
            pid: child.id() as _,
            child,
            #[cfg(test)]
            deny_group_proof: false,
        }
    }
    fn exit_record(&self) -> io::Result<Option<(i32, i32)>> {
        for _ in 0..8 {
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            if unsafe {
                libc::waitid(
                    libc::P_PID,
                    self.pid as _,
                    &mut info,
                    libc::WEXITED | libc::WNOWAIT | libc::WNOHANG,
                )
            } == 0
            {
                let found = unsafe { info.si_pid() };
                return if found == 0 {
                    Ok(None)
                } else if found == self.pid {
                    Ok(Some((info.si_code, unsafe { info.si_status() })))
                } else {
                    Err(uncertain())
                };
            }
            if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                return Err(uncertain());
            }
        }
        Err(uncertain())
    }
    fn stop_leader(&self) -> io::Result<()> {
        if self.exit_record()?.is_some() {
            return Ok(());
        }
        if unsafe { libc::kill(self.pid, libc::SIGTERM) } == 0
            || io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        {
            Ok(())
        } else {
            Err(uncertain())
        }
    }
    fn assert_group(&self) -> io::Result<()> {
        if self.exit_record()?.is_none() {
            return Err(uncertain());
        }
        let pgid = unsafe { libc::getpgid(self.pid) };
        if pgid == self.pid
            || (cfg!(target_os = "macos")
                && pgid < 0
                && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH))
        {
            Ok(())
        } else {
            Err(uncertain())
        }
    }
    fn zombie_group(&self, timeout: Duration) -> bool {
        self.exit_record().is_ok_and(|r| r.is_some())
            && group_listing(timeout).is_some_and(|rows| prove_zombies(&rows, self.pid))
    }
    fn signal_group(&self, signal: i32) -> io::Result<bool> {
        self.assert_group()?;
        if unsafe { libc::kill(-self.pid, signal) } == 0 {
            return Ok(true);
        }
        let e = io::Error::last_os_error().raw_os_error();
        if e == Some(libc::ESRCH)
            || (cfg!(target_os = "macos")
                && e == Some(libc::EPERM)
                && self.zombie_group(Duration::from_secs(2)))
        {
            Ok(false)
        } else {
            Err(uncertain())
        }
    }
    fn verify_group(&self) -> io::Result<()> {
        #[cfg(test)]
        if self.deny_group_proof {
            return Err(uncertain());
        }
        let deadline = Instant::now() + PROOF_TIMEOUT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(uncertain());
            }
            if self.zombie_group(left.min(Duration::from_secs(2))) {
                return Ok(());
            }
            thread::sleep(left.min(TICK));
        }
    }
    fn clean(&mut self, record: (i32, i32), crash_grace: Duration) -> io::Result<ExitStatus> {
        self.assert_group()?;
        // A genuine clean owner exit should already have drained its QEMU and
        // gateway. Check, never group-signal a normal clean owner.
        if record == (libc::CLD_EXITED, 0) {
            self.verify_group()?;
        } else {
            if self.signal_group(libc::SIGTERM)? {
                thread::sleep(crash_grace);
                self.signal_group(libc::SIGKILL)?;
            }
            self.verify_group()?;
        }
        self.child.wait()
    }
}
pub(crate) fn prove_zombies(rows: &[u8], pid: libc::pid_t) -> bool {
    let Ok(text) = std::str::from_utf8(rows) else {
        return false;
    };
    let mut leader = false;
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let Some(p) = fields.next().and_then(|v| v.parse::<libc::pid_t>().ok()) else {
            return false;
        };
        let Some(g) = fields.next().and_then(|v| v.parse::<libc::pid_t>().ok()) else {
            return false;
        };
        let Some(state) = fields.next() else {
            return false;
        };
        if fields.next().is_some() || p <= 0 || g < 0 {
            return false;
        }
        if g == pid {
            if !state.starts_with('Z') {
                return false;
            }
            leader |= p == pid;
        }
    }
    leader
}
pub(crate) fn group_listing(timeout: Duration) -> Option<Vec<u8>> {
    // Same fixed host status utility as Python's supervisor; bounded output,
    // monotonic timeout and exact utility Child cleanup. No argv/env listing.
    let mut child = Command::new("/bin/ps")
        .args(["-ax", "-o", "pid=,pgid=,stat="])
        .env_clear()
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let result = (|| -> Option<Vec<u8>> {
        let mut out = child.stdout.take()?;
        let fd = out.as_raw_fd();
        nonblocking(fd).ok()?;
        let end = Instant::now() + timeout;
        let mut data = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            if Instant::now() >= end {
                return None;
            }
            match out.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if data.len() + n > 256 * 1024 {
                        return None;
                    }
                    data.extend_from_slice(&buf[..n]);
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) =>
                {
                    thread::sleep(TICK)
                }
                Err(_) => return None,
            }
        }
        loop {
            if let Some(status) = child.try_wait().ok()? {
                return status.success().then_some(data);
            }
            if Instant::now() >= end {
                return None;
            }
            thread::sleep(TICK);
        }
    })();
    if matches!(child.try_wait(), Ok(None)) {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}
fn nonblocking(fd: RawFd) -> io::Result<()> {
    let flags = rc(unsafe { libc::fcntl(fd, libc::F_GETFL) })?;
    rc(unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) })?;
    Ok(())
}
const LEASE_ENV: &str = "LYRA_RUNTIME_SUPERVISOR_LEASE_FD";
const LOCK_ENV: &str = "LYRA_RUNTIME_SUPERVISOR_FD";
const PID_ENV: &str = "LYRA_RUNTIME_SUPERVISOR_PID";

/// Prepared owner command is internal, trusted snapshot path and fixed
/// modes only. No command construction from owner HTTP or guest input.
/// At most one child per acquired lock. Failure leaves marker armed.
pub(crate) struct Supervisor {
    guard: SupervisorLock,
    group: Option<Group>,
    lease: Option<UnixStream>,
    failed: bool,
}
impl Supervisor {
    pub(crate) fn start(guard: SupervisorLock, command: Command) -> io::Result<Self> {
        Self::start_child(guard, command, true)
    }
    /// Transitional existing Python controller uses its inherited lock and PID
    /// watchdog, not the native owner's lease socket protocol.
    fn start_controller(guard: SupervisorLock, command: Command) -> io::Result<Self> {
        Self::start_child(guard, command, false)
    }
    fn start_child(
        mut guard: SupervisorLock,
        mut command: Command,
        native_lease: bool,
    ) -> io::Result<Self> {
        let prearmed = guard.marker.is_some();
        if !prearmed {
            guard.arm()?;
        } else {
            let marker = guard.marker.as_ref().ok_or_else(uncertain)?;
            if recovery::read(&guard, marker)? != recovery::Boot::current() {
                return Err(uncertain());
            }
        }
        let (lease, child_lease) = if native_lease {
            let (parent, child) = UnixStream::pair()?;
            (Some(parent), Some(child))
        } else {
            (None, None)
        };
        let lock_fd = guard.lock.as_raw_fd();
        let lease_fd = child_lease.as_ref().map(AsRawFd::as_raw_fd);
        command
            .env(LOCK_ENV, lock_fd.to_string())
            .env(PID_ENV, std::process::id().to_string());
        if let Some(fd) = lease_fd {
            command.env(LEASE_ENV, fd.to_string());
        } else {
            command.env_remove(LEASE_ENV);
        }
        // SAFETY: child-only syscalls before exec, no allocation except
        // std io error construction. Parent retains CLOEXEC on every fd.
        unsafe {
            command.pre_exec(move || {
                rc(libc::setsid())?;
                for fd in std::iter::once(lock_fd).chain(lease_fd) {
                    let flags = rc(libc::fcntl(fd, libc::F_GETFD))?;
                    rc(libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC))?;
                }
                Ok(())
            });
        }
        let child = match command.spawn() {
            Ok(c) => c,
            Err(e) => {
                // A native launch already owns a materialized snapshot.
                // Leave its durable fence on a failed handoff rather than
                // producing an unfenced orphan snapshot.
                if !prearmed {
                    guard.clear()?;
                }
                return Err(e);
            }
        };
        drop(child_lease);
        Ok(Self {
            guard,
            group: Some(Group::new(child)),
            lease,
            failed: false,
        })
    }
    #[cfg(test)]
    pub(crate) fn stop(&self) -> io::Result<()> {
        if self.failed {
            return Err(uncertain());
        }
        self.group.as_ref().ok_or_else(uncertain)?.stop_leader()
    }
    /// Caller installs SignalLatch once in the launcher entrypoint. Wait
    /// forwards graceful TERM to leader, not the entire live VM group.
    #[cfg(test)]
    pub(crate) fn wait(
        &mut self,
        stop: &AtomicBool,
        crash_grace: Duration,
    ) -> io::Result<ExitStatus> {
        self.wait_with(stop, crash_grace, false, || Ok(()))
    }
    fn wait_with(
        &mut self,
        stop: &AtomicBool,
        crash_grace: Duration,
        retain_on_abnormal: bool,
        after_reap: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<ExitStatus> {
        if self.failed {
            return Err(uncertain());
        }
        // Sticky until every fallible cleanup step succeeds; never replay
        // uncertain group signals after an error.
        self.failed = true;
        let group = self.group.as_mut().ok_or_else(uncertain)?;
        let mut sent = false;
        let record = loop {
            if let Some(record) = group.exit_record()? {
                break record;
            }
            if stop.load(Ordering::Acquire) && !sent {
                group.stop_leader()?;
                sent = true;
            }
            thread::sleep(TICK);
        };
        let status = group.clean(record, crash_grace)?;
        self.group = None;
        self.lease.take();
        // Fixed shell fixture can have an existing broker-owned child in
        // a different process group. Exact owner group reap alone cannot
        // prove cleanup after abnormal owner death, even if dispatch
        // receipt was previously observed. Keep durable marker and snapshot.
        if retain_on_abnormal && !status.success() {
            return Err(uncertain());
        }
        self.guard.revalidate()?;
        let marker = self.guard.marker.as_ref().ok_or_else(uncertain)?;
        if !matches_at(&self.guard.dir, MARKER, marker)? {
            return Err(uncertain());
        }
        after_reap()?;
        self.guard.clear()?;
        self.failed = false;
        Ok(status)
    }
}
impl Drop for Supervisor {
    fn drop(&mut self) {
        // No guessed signals/reap/recovery-marker deletion. EOF requests
        // cooperative owner drain. Retain marker if owner isn't verified.
        self.lease.take();
    }
}

/// Existing native owner verifies exact inherited lock before opening
/// StateRoot. This additional stream is a one-way lifetime lease: EOF means
/// request normal owner teardown; never authorize tools. Owner must poll it
/// and drain owned resources; not yet integrated with production server.
pub(crate) struct OwnerLease(UnixStream);
impl OwnerLease {
    pub(crate) fn inherited() -> io::Result<Self> {
        let parent = std::env::var(PID_ENV)
            .ok()
            .and_then(|v| v.parse::<i32>().ok())
            .filter(|v| *v > 1)
            .ok_or_else(uncertain)?;
        if unsafe { libc::getppid() } != parent
            || unsafe { libc::getpid() } != unsafe { libc::getpgrp() }
            || unsafe { libc::getpid() } != unsafe { libc::getsid(0) }
        {
            return Err(uncertain());
        }
        let fd = std::env::var(LEASE_ENV)
            .ok()
            .and_then(|v| v.parse::<i32>().ok())
            .filter(|v| *v >= 3)
            .ok_or_else(uncertain)?;
        if std::env::var(LOCK_ENV)
            .ok()
            .and_then(|v| v.parse::<i32>().ok())
            == Some(fd)
        {
            return Err(uncertain());
        }
        let flags = rc(unsafe { libc::fcntl(fd, libc::F_GETFD) })?;
        rc(unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) })?;
        let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
        let mut len = std::mem::size_of_val(&addr) as libc::socklen_t;
        rc(unsafe { libc::getpeername(fd, &mut addr as *mut _ as *mut _, &mut len) })?;
        if addr.sun_family as i32 != libc::AF_UNIX {
            return Err(uncertain());
        }
        let stream = unsafe { UnixStream::from_raw_fd(fd) };
        stream.set_nonblocking(true)?;
        std::env::remove_var(LEASE_ENV);
        Ok(Self(stream))
    }
    pub(crate) fn lost(&mut self) -> io::Result<bool> {
        let mut byte = [0];
        match self.0.read(&mut byte) {
            Ok(0) => Ok(true),
            Ok(_) => Err(uncertain()), // never transmits data
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                Ok(false)
            }
            Err(e) => Err(e),
        }
    }
    pub(crate) async fn wait_loss(&mut self) {
        loop {
            if !matches!(self.lost(), Ok(false)) {
                return;
            }
            tokio::time::sleep(TICK).await;
        }
    }
}

static STOP: AtomicBool = AtomicBool::new(false);
extern "C" fn request_stop(_: libc::c_int) {
    STOP.store(true, Ordering::Release);
}
/// Process-wide launcher entrypoint only. Install before spawning; this
/// signal handler touches only a lock-free AtomicBool. Exec restores caught
/// dispositions in the owner. Don't install in a multithreaded library.
pub(crate) fn install_stop_handlers() -> io::Result<&'static AtomicBool> {
    STOP.store(false, Ordering::Release);
    let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
    action.sa_sigaction = request_stop as *const () as usize;
    unsafe { libc::sigemptyset(&mut action.sa_mask) };
    rc(unsafe { libc::sigaction(libc::SIGTERM, &action, std::ptr::null_mut()) })?;
    rc(unsafe { libc::sigaction(libc::SIGINT, &action, std::ptr::null_mut()) })?;
    Ok(&STOP)
}
pub(crate) mod local;
mod recovery;
pub(crate) mod snapshot;
#[cfg(test)]
mod tests;

// Updater never recovers a fence or creates a new native state. Both existing
// locks remain held until the atomic application exchange is durable.
#[cfg(target_os = "macos")]
pub(crate) struct StoppedRuntime {
    guard: SupervisorLock,
    _owner: File,
    scope: crate::owner::local_scope::LocalScope,
}
#[cfg(target_os = "macos")]
impl StoppedRuntime {
    pub(crate) fn acquire(path: &Path) -> crate::error::Result<Self> {
        let scope = crate::owner::local_scope::LocalScope::load(path)?;
        let guard = SupervisorLock::lock_impl(path, false)?;
        let owner = recovery::owner_lock(&guard)?;
        let out = Self { guard, _owner: owner, scope };
        out.check()?;
        Ok(out)
    }
    pub(crate) fn check(&self) -> crate::error::Result<()> {
        self.guard.revalidate()?;
        self.scope.verify(&self.guard.path)?;
        match metadata_at(&self.guard.dir, MARKER) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {},
            _ => return Err(uncertain().into()),
        }
        self.scope.check_roster(true)
    }
}
