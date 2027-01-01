//! Bounded native stdio transport for an already admitted registered endpoint.
//! No shell, retry, ambient environment, process-name search, provider/network
//! or guest-facing method. Only fixed synthetic admission exists in this slice.
use super::{
    exact_json::{Json, MAX_WIRE},
    plan::AdmittedStdio,
};
use crate::error::{Error, Result};
use std::{
    fs,
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, RawFd},
        unix::{
            fs::{DirBuilderExt, MetadataExt},
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, OnceLock,
    },
    thread,
    time::{Duration, Instant},
};
const TIMEOUT: Duration = Duration::from_secs(25);
const CANCEL_TICK: Duration = Duration::from_millis(25);
const GRACE: Duration = Duration::from_millis(300);
const TERM: Duration = Duration::from_secs(1);
const KILL: Duration = Duration::from_secs(2);
fn unavailable() -> Error {
    Error::Project("MCP отключился или не отвечает")
}
fn invalid() -> Error {
    Error::Project("Некорректный ответ MCP")
}
fn uncertain() -> Error {
    Error::State("MCP process cleanup uncertain; owner recovery required")
}
#[derive(Clone, Default)]
pub(crate) struct Cancel(Arc<AtomicBool>);
impl Cancel {
    pub(crate) fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }
    fn cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}
struct Scratch {
    path: PathBuf,
    identity: (u64, u64),
    remove_on_drop: bool,
}
impl Scratch {
    fn new() -> Result<Self> {
        let mut nonce = [0u8; 16];
        getrandom::getrandom(&mut nonce).map_err(|_| Error::Invalid)?;
        let prefix = if cfg!(test) {
            "lyra-mcp-transport-test-"
        } else {
            "lyra-mcp-"
        };
        let path = std::env::temp_dir()
            .canonicalize()?
            .join(format!("{prefix}{}", crate::hex(&nonce)));
        fs::DirBuilder::new().mode(0o700).create(&path)?;
        let m = fs::symlink_metadata(&path)?;
        if !m.is_dir() || m.uid() != unsafe { libc::geteuid() } || m.mode() & 0o077 != 0 {
            return Err(uncertain());
        }
        Ok(Self {
            path,
            identity: (m.dev(), m.ino()),
            remove_on_drop: true,
        })
    }
    fn cleanup(&mut self) -> Result<()> {
        let m = fs::symlink_metadata(&self.path)?;
        if !m.is_dir()
            || (m.dev(), m.ino()) != self.identity
            || m.uid() != unsafe { libc::geteuid() }
            || m.mode() & 0o077 != 0
            || self.path.canonicalize()? != self.path
            || self.path.parent() != Some(std::env::temp_dir().canonicalize()?.as_path())
        {
            return Err(uncertain());
        }
        fs::remove_dir_all(&self.path)?;
        self.remove_on_drop = false;
        Ok(())
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        if self.remove_on_drop {
            let _ = self.cleanup();
        }
    }
}

/// The exact child starts its own session/process group, like existing Popen.
/// Never reap its leader until all group signals have been issued: WNOWAIT
/// retains the PID against reuse even if the leader exited first. No process
/// names/PID from a peer, and no signal to a group after reaping. A malicious
/// child deliberately escaping its process group remains a limitation of the
/// existing local sandbox; do not claim global process containment.
pub(super) struct Group {
    child: Option<Child>,
    pid: libc::pid_t,
    failed: bool,
    #[cfg(test)]
    deny_group_proof: bool,
}
impl Group {
    pub(super) fn new(child: Child) -> Self {
        Self {
            pid: child.id() as libc::pid_t,
            child: Some(child),
            failed: false,
            #[cfg(test)]
            deny_group_proof: false,
        }
    }
    #[cfg(test)]
    pub(super) fn fixture_pid(&self) -> libc::pid_t {
        self.pid
    }
    #[cfg(test)]
    pub(super) fn kill_fixture_leader(&mut self) -> Result<()> {
        if self.child.is_none() || self.exited()? {
            return Err(uncertain());
        }
        self.child
            .as_mut()
            .ok_or_else(uncertain)?
            .kill()
            .map_err(|_| uncertain())
    }
    fn exited(&self) -> Result<bool> {
        if self.child.is_none() {
            return Ok(true);
        }
        for _ in 0..8 {
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            // SAFETY: this is our unreaped Child's exact pid, valid siginfo.
            let rc = unsafe {
                libc::waitid(
                    libc::P_PID,
                    self.pid as _,
                    &mut info,
                    libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
                )
            };
            if rc == 0 {
                return Ok(unsafe { info.si_pid() } == self.pid);
            }
            if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                return Err(uncertain());
            }
        }
        Err(uncertain())
    }
    pub(super) fn wait_exit(&self, duration: Duration) -> Result<bool> {
        let until = Instant::now() + duration;
        loop {
            if self.exited()? {
                return Ok(true);
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(false);
            }
            thread::sleep(left.min(Duration::from_millis(10)));
        }
    }
    #[cfg(target_os = "macos")]
    fn zombie_group(&self) -> bool {
        #[cfg(test)]
        if self.deny_group_proof {
            return false;
        }
        // Darwin's libproc group listing can omit the unreaped zombie leader.
        // Use the existing Runtime supervisor's exact fixed OS proof (PID,
        // PGID and status only; no command lines/environment, no guessed kill).
        // This is a bounded host process-status utility, not an MCP command.
        if self.child.is_none() || !matches!(self.exited(), Ok(true)) {
            return false;
        }
        let Some(listing) = group_listing() else {
            return false;
        };
        let Ok(text) = std::str::from_utf8(&listing) else {
            return false;
        };
        let mut leader = false;
        for line in text.lines() {
            let mut fields = line.split_whitespace();
            let (Some(pid), Some(group), Some(state)) =
                (fields.next(), fields.next(), fields.next())
            else {
                return false;
            };
            if fields.next().is_some() {
                return false;
            }
            let (Ok(pid), Ok(group)) = (pid.parse::<i32>(), group.parse::<i32>()) else {
                return false;
            };
            if group == self.pid {
                if !state.starts_with('Z') {
                    return false;
                }
                leader |= pid == self.pid;
            }
        }
        leader
    }
    #[cfg(not(target_os = "macos"))]
    fn zombie_group(&self) -> bool {
        false
    } // no unsandboxed non-Darwin MCP path
    fn wait_group_dead(&self) -> Result<()> {
        let end = Instant::now() + KILL;
        loop {
            if self.zombie_group() {
                return Ok(());
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(uncertain());
            }
            thread::sleep(left.min(Duration::from_millis(25)));
        }
    }
    fn signal(&self, signal: libc::c_int) -> Result<()> {
        if self.child.is_none() || self.pid <= 1 {
            return Err(uncertain());
        }
        // Leader is still unreaped; its successful setsid pins this group id.
        if unsafe { libc::kill(-self.pid, signal) } == 0 {
            return Ok(());
        }
        let e = io::Error::last_os_error();
        if e.raw_os_error() == Some(libc::ESRCH)
            || e.raw_os_error() == Some(libc::EPERM) && self.zombie_group()
        {
            Ok(())
        } else {
            #[cfg(test)]
            eprintln!(
                "synthetic group signal failure errno={:?}",
                e.raw_os_error()
            );
            Err(uncertain())
        }
    }
    pub(super) fn cleanup(&mut self) -> Result<()> {
        if self.failed {
            return Err(uncertain());
        }
        if self.child.is_none() {
            return Ok(());
        }
        self.failed = true;
        let graceful = self.wait_exit(GRACE)?;
        self.signal(libc::SIGTERM)?;
        if graceful {
            thread::sleep(Duration::from_millis(50));
        } else {
            let _ = self.wait_exit(TERM)?;
        }
        // Even a gracefully exited leader can have a stubborn descendant
        // retaining stdio. Signal the exact original group before reap.
        self.signal(libc::SIGKILL)?;
        if !self.wait_exit(KILL)? {
            return Err(uncertain());
        }
        // SIGKILL is asynchronous; prove all executing original group
        // members are gone while the leader's WNOWAIT still pins its PID.
        self.wait_group_dead()?;
        self.child
            .as_mut()
            .ok_or_else(uncertain)?
            .wait()
            .map_err(|_| uncertain())?;
        self.child = None;
        self.failed = false;
        Ok(())
    }
}
impl Group {
    // Explicit recovery is verification only, never replay or guessed
    // signalling. Keep the leader unreaped if proof is not available.
    fn verify_quarantined(&mut self) -> Result<()> {
        if self.child.is_none() {
            return Ok(());
        }
        if !self.exited()? {
            return Err(uncertain());
        }
        self.wait_group_dead()?;
        self.child
            .as_mut()
            .ok_or_else(uncertain)?
            .wait()
            .map_err(|_| uncertain())?;
        self.child = None;
        Ok(())
    }
}
struct Quarantine {
    group: Option<Group>,
    scratch: Option<Scratch>,
}
impl Quarantine {
    fn verify(&mut self) -> Result<()> {
        if let Some(g) = self.group.as_mut() {
            g.verify_quarantined()?;
        }
        if let Some(s) = self.scratch.as_mut() {
            s.cleanup()?;
        }
        self.group = None;
        self.scratch = None;
        Ok(())
    }
}
#[derive(Default)]
struct FenceState {
    poisoned: bool,
    active: usize,
    quarantine: Vec<Quarantine>,
}
// In the actual direct owner this is a single retained owner capability.
// Dropping the last handle must not silently dispose of an uncertain Child or
// allow a replacement owner session in this process. Keep exact unreaped
// handles in process-lifetime quarantine; explicit recovery alone can reap.
static LOST_FENCE: AtomicBool = AtomicBool::new(false);
static LOST_ACTIVE: AtomicBool = AtomicBool::new(false);
static ORPHANED_QUARANTINE: OnceLock<Mutex<Vec<Quarantine>>> = OnceLock::new();
pub(crate) struct McpOwnerFence {
    state: Mutex<FenceState>,
}
impl McpOwnerFence {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(FenceState::default()),
        })
    }
    pub(crate) fn ensure_healthy(&self) -> Result<()> {
        if LOST_FENCE.load(Ordering::Acquire)
            || self.state.lock().map_err(|_| uncertain())?.poisoned
        {
            return Err(uncertain());
        }
        Ok(())
    }
    pub(super) fn reserve(&self) -> Result<()> {
        let mut state = self.state.lock().map_err(|_| uncertain())?;
        if LOST_FENCE.load(Ordering::Acquire) || state.poisoned {
            return Err(uncertain());
        }
        state.active = state.active.checked_add(1).ok_or_else(uncertain)?;
        Ok(())
    }
    pub(super) fn complete(&self) -> Result<()> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        match state.active.checked_sub(1) {
            Some(n) => {
                state.active = n;
                Ok(())
            }
            None => {
                state.poisoned = true;
                Err(uncertain())
            }
        }
    }
    fn quarantine(&self, group: Option<Group>, scratch: Option<Scratch>) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.poisoned = true;
        state.active = state.active.saturating_sub(1);
        state.quarantine.push(Quarantine { group, scratch });
    }
    #[cfg(test)]
    pub(super) fn quarantine_fixture_group(&self, group: Group) {
        self.quarantine(Some(group), None);
    }
    /// Call explicitly from existing owner recovery workflow, never automatic
    /// retry. Even when all groups are later proven dead, this owner fence
    /// remains poisoned for new sessions. Owner shutdown must verify this.
    pub(crate) fn verify_quarantine(&self) -> Result<()> {
        let mut state = self.state.lock().map_err(|_| uncertain())?;
        for q in &mut state.quarantine {
            q.verify()?;
        }
        state.quarantine.clear();
        Ok(())
    }
    pub(crate) fn shutdown_ready(&self) -> Result<()> {
        let state = self.state.lock().map_err(|_| uncertain())?;
        let orphaned = match ORPHANED_QUARANTINE.get() {
            Some(q) => !q.lock().map_err(|_| uncertain())?.is_empty(),
            None => false,
        };
        if LOST_ACTIVE.load(Ordering::Acquire)
            || orphaned
            || state.active != 0
            || !state.quarantine.is_empty()
        {
            return Err(uncertain());
        }
        Ok(())
    }
    /// Existing owner explicit recovery only; even after exact proof and reap,
    /// process-wide lost-fence poison permanently prevents any new session.
    pub(crate) fn verify_orphaned_quarantine() -> Result<()> {
        if let Some(q) = ORPHANED_QUARANTINE.get() {
            let mut retained = q.lock().map_err(|_| uncertain())?;
            for entry in &mut *retained {
                entry.verify()?;
            }
            retained.clear();
        }
        if LOST_ACTIVE.load(Ordering::Acquire) {
            return Err(uncertain());
        }
        Ok(())
    }
    #[cfg(test)]
    pub(super) fn allow_orphaned_proof_for_test() {
        if let Some(q) = ORPHANED_QUARANTINE.get() {
            for entry in &mut *q.lock().unwrap() {
                if let Some(g) = entry.group.as_mut() {
                    g.deny_group_proof = false;
                }
            }
        }
    }
    #[cfg(test)]
    pub(super) fn allow_group_proof_for_test(&self) {
        let mut s = self.state.lock().unwrap();
        for q in &mut s.quarantine {
            if let Some(g) = q.group.as_mut() {
                g.deny_group_proof = false;
            }
        }
    }
    #[cfg(test)]
    pub(super) fn quarantined(&self) -> usize {
        self.state.lock().unwrap().quarantine.len()
    }
}
impl Drop for McpOwnerFence {
    fn drop(&mut self) {
        let state = self.state.get_mut().unwrap_or_else(|e| e.into_inner());
        // An owner whose fence ever poisoned cannot be replaced in this
        // same process, even after explicit recovery of its exact resources.
        if state.poisoned || state.active != 0 || !state.quarantine.is_empty() {
            LOST_FENCE.store(true, Ordering::Release);
        }
        if state.active != 0 {
            LOST_ACTIVE.store(true, Ordering::Release);
        }
        if !state.quarantine.is_empty() {
            let mut retained = ORPHANED_QUARANTINE
                .get_or_init(|| Mutex::new(Vec::new()))
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            retained.append(&mut state.quarantine);
        }
    }
}
#[cfg(target_os = "macos")]
fn group_listing() -> Option<Vec<u8>> {
    const LIMIT: usize = 256 * 1024;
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
        let mut output = child.stdout.take()?;
        let fd = output.as_raw_fd();
        nonblocking(fd).ok()?;
        let end = Instant::now() + Duration::from_secs(2);
        let mut data = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            if Instant::now() >= end {
                return None;
            }
            match output.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if n > LIMIT - data.len() {
                        return None;
                    }
                    data.extend_from_slice(&buf[..n]);
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                    ) =>
                {
                    let mut p = libc::pollfd {
                        fd,
                        events: libc::POLLIN,
                        revents: 0,
                    };
                    let r = unsafe { libc::poll(&mut p, 1, 25) };
                    if r < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                        return None;
                    }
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
            thread::sleep(Duration::from_millis(10));
        }
    })();
    // Retain exact Child only; never signal a reaped ps PID. Bounded failure
    // is not a group-death proof and therefore leaves MCP cleanup uncertain.
    if matches!(child.try_wait(), Ok(None)) {
        let _ = child.kill();
        let end = Instant::now() + Duration::from_millis(500);
        while Instant::now() < end {
            if !matches!(child.try_wait(), Ok(None)) {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
    result
}
fn nonblocking(fd: RawFd) -> Result<()> {
    let f = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if f < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, f | libc::O_NONBLOCK) } < 0 {
        return Err(unavailable());
    }
    Ok(())
}

pub(crate) struct StdioTransport {
    group: Option<Group>,
    input: Option<ChildStdin>,
    output: Option<ChildStdout>,
    scratch: Option<Scratch>,
    fence: Arc<McpOwnerFence>,
    buffer: Vec<u8>,
    deadline: Instant,
    cancel: Cancel,
    poisoned: bool,
    closed: bool,
    cleanup_failed: bool,
}
impl StdioTransport {
    pub(crate) fn spawn(
        admitted: AdmittedStdio,
        cancel: Cancel,
        fence: Arc<McpOwnerFence>,
    ) -> Result<Self> {
        Self::spawn_bound(admitted, cancel, fence, TIMEOUT)
    }
    fn spawn_bound(
        admitted: AdmittedStdio,
        cancel: Cancel,
        fence: Arc<McpOwnerFence>,
        timeout: Duration,
    ) -> Result<Self> {
        fence.ensure_healthy()?;
        if !cfg!(target_os = "macos") {
            return Err(Error::Project(
                "Ограниченный MCP stdio доступен только на macOS",
            ));
        }
        let deadline = Instant::now().checked_add(timeout).ok_or(Error::Invalid)?;
        if cancel.cancelled() {
            return Err(unavailable());
        }
        let mut scratch = Scratch::new()?;
        let argv = admitted.render(&scratch.path)?;
        if argv.first().map(String::as_str) != Some("/usr/bin/sandbox-exec")
            || !Path::new("/usr/bin/sandbox-exec").is_file()
        {
            return Err(unavailable());
        }
        let mut command = Command::new("/usr/bin/sandbox-exec");
        command
            .args(&argv[1..])
            .current_dir(admitted.cwd())
            .env_clear()
            .env(
                "PATH",
                "/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin:/usr/local/bin",
            )
            .env("HOME", &scratch.path)
            .env("TMPDIR", &scratch.path)
            .env("XDG_CONFIG_HOME", &scratch.path)
            .env("XDG_CACHE_HOME", &scratch.path)
            .env("LC_ALL", "C")
            .env("PYTHONNOUSERSITE", "1")
            .env("UV_OFFLINE", "1")
            .env("npm_config_offline", "true")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        // SAFETY: only async-signal-safe setsid in the pre-exec child.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() < 0 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(())
                }
            });
        }
        admitted.verify()?;
        fence.ensure_healthy()?;
        if cancel.cancelled() || Instant::now() >= deadline {
            return Err(unavailable());
        }
        fence.reserve()?;
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(_) => {
                fence.complete()?;
                return Err(unavailable());
            }
        };
        scratch.remove_on_drop = false;
        let input = child.stdin.take();
        let output = child.stdout.take();
        let mut transport = Self {
            group: Some(Group::new(child)),
            input,
            output,
            scratch: Some(scratch),
            fence,
            buffer: Vec::new(),
            deadline,
            cancel,
            poisoned: false,
            closed: false,
            cleanup_failed: false,
        };
        let setup = (|| -> Result<()> {
            nonblocking(
                transport
                    .input
                    .as_ref()
                    .ok_or_else(unavailable)?
                    .as_raw_fd(),
            )?;
            nonblocking(
                transport
                    .output
                    .as_ref()
                    .ok_or_else(unavailable)?
                    .as_raw_fd(),
            )?;
            admitted.verify()?;
            transport.fence.ensure_healthy()?;
            Ok(())
        })();
        if let Err(e) = setup {
            transport.close()?;
            return Err(e);
        }
        Ok(transport)
    }
    #[cfg(test)]
    pub(super) fn spawn_test(
        admitted: AdmittedStdio,
        cancel: Cancel,
        fence: Arc<McpOwnerFence>,
        timeout: Duration,
    ) -> Result<Self> {
        Self::spawn_bound(admitted, cancel, fence, timeout)
    }
    #[cfg(test)]
    pub(super) fn scratch_path(&self) -> &Path {
        &self.scratch.as_ref().unwrap().path
    }
    #[cfg(test)]
    pub(super) fn process_id(&self) -> libc::pid_t {
        self.group.as_ref().unwrap().pid
    }
    #[cfg(test)]
    pub(super) fn deny_group_proof_for_test(&mut self) {
        self.group.as_mut().unwrap().deny_group_proof = true;
    }
    fn check(&self) -> Result<()> {
        self.fence.ensure_healthy()?;
        if self.closed
            || self.poisoned
            || self.cancel.cancelled()
            || Instant::now() >= self.deadline
        {
            return Err(unavailable());
        }
        Ok(())
    }
    fn wait_fd(&self, fd: RawFd, events: libc::c_short) -> Result<()> {
        loop {
            self.check()?;
            let remaining = self.deadline.saturating_duration_since(Instant::now());
            let millis = remaining.min(CANCEL_TICK).as_millis().max(1) as libc::c_int;
            let mut p = libc::pollfd {
                fd,
                events,
                revents: 0,
            };
            let r = unsafe { libc::poll(&mut p, 1, millis) };
            if r < 0 {
                if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(unavailable());
            }
            if r == 0 {
                continue;
            }
            if p.revents & events != 0 {
                return Ok(());
            }
            if p.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
                return Err(unavailable());
            }
        }
    }
    fn send(&mut self, value: &Json) -> Result<()> {
        // Arguments/results already receive their own existing bound before
        // entering the envelope. Do not spend their depth/node quota on the
        // JSON-RPC wrapper. Raw parsed peer values have separate hard bounds.
        let mut bytes = value.canonical()?;
        if bytes.len() >= MAX_WIRE {
            return Err(Error::Project("Запрос MCP слишком большой"));
        }
        bytes.push(b'\n');
        let mut remaining = bytes.as_slice();
        while !remaining.is_empty() {
            let fd = self.input.as_ref().ok_or_else(unavailable)?.as_raw_fd();
            self.wait_fd(fd, libc::POLLOUT)?;
            match self
                .input
                .as_mut()
                .ok_or_else(unavailable)?
                .write(remaining)
            {
                Ok(0) => return Err(unavailable()),
                Ok(n) => remaining = &remaining[n..],
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                    ) => {}
                Err(_) => return Err(unavailable()),
            }
        }
        Ok(())
    }
    fn receive(&mut self) -> Result<Json> {
        loop {
            self.check()?;
            if let Some(n) = self.buffer.iter().position(|b| *b == b'\n') {
                if n > MAX_WIRE {
                    return Err(Error::Project("Ответ MCP слишком большой"));
                }
                let tail = self.buffer.split_off(n + 1);
                let line = std::mem::replace(&mut self.buffer, tail);
                return Json::parse(&line[..n]);
            }
            if self.buffer.len() > MAX_WIRE {
                return Err(Error::Project("Ответ MCP слишком большой"));
            }
            let fd = self.output.as_ref().ok_or_else(unavailable)?.as_raw_fd();
            self.wait_fd(fd, libc::POLLIN)?;
            let mut bytes = [0u8; 16384];
            match self
                .output
                .as_mut()
                .ok_or_else(unavailable)?
                .read(&mut bytes)
            {
                Ok(0) => return Err(unavailable()),
                Ok(n) => self.buffer.extend_from_slice(&bytes[..n]),
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) => {}
                Err(_) => return Err(unavailable()),
            }
        }
    }
    fn exchange(&mut self, message: &Json) -> Result<Option<Json>> {
        self.check()?;
        self.send(message)?;
        let Some(id) = message.get("id") else {
            return Ok(None);
        };
        for _ in 0..128 {
            let response = self.receive()?;
            if response.as_object().is_none() {
                return Err(invalid());
            }
            if response.has("method") {
                if let Some(request_id) = response.get("id") {
                    let reply = if response.get("method").and_then(Json::as_str) == Some("ping") {
                        Json::object([
                            ("jsonrpc", Json::string("2.0")),
                            ("id", request_id.clone()),
                            ("result", Json::empty()),
                        ])
                    } else {
                        Json::object([
                            ("jsonrpc", Json::string("2.0")),
                            ("id", request_id.clone()),
                            (
                                "error",
                                Json::object([
                                    ("code", Json::integer(-32601)),
                                    ("message", Json::string("Unsupported client operation")),
                                ]),
                            ),
                        ])
                    };
                    self.send(&reply)?;
                }
                continue;
            }
            if response.get("id") == Some(id) {
                return Ok(Some(response));
            }
            return Err(Error::Project("Ответ MCP не соответствует запросу"));
        }
        Err(Error::Project("Слишком много сообщений MCP"))
    }
    pub(super) fn request(&mut self, message: &Json) -> Result<Option<Json>> {
        let r = self.exchange(message);
        if r.is_err() {
            self.poisoned = true;
        }
        r
    }
    pub(super) fn poison(&mut self) {
        self.poisoned = true;
    }
    pub(crate) fn close(&mut self) -> Result<()> {
        if self.closed {
            return if self.cleanup_failed {
                Err(uncertain())
            } else {
                Ok(())
            };
        }
        self.closed = true;
        self.poisoned = true;
        self.cleanup_failed = true;
        self.input.take();
        let cleanup = self
            .group
            .as_mut()
            .map_or_else(|| Err(uncertain()), Group::cleanup);
        self.output.take();
        let cleanup = cleanup.and_then(|_| self.scratch.as_mut().ok_or_else(uncertain)?.cleanup());
        if cleanup.is_err() {
            // Preserve exact unreaped group and private scratch even if this
            // transport/session value is dropped immediately after failure.
            self.fence
                .quarantine(self.group.take(), self.scratch.take());
            return Err(uncertain());
        }
        self.group = None;
        self.scratch = None;
        self.fence.complete()?;
        self.cleanup_failed = false;
        Ok(())
    }
}
impl Drop for StdioTransport {
    fn drop(&mut self) {
        let _ = self.close();
    }
}
