//! Native owner desktop project chooser. Reuse
//! the exact browser OWNER gate, never desktop/guest MCP authority. The
//! existing UI chooses a candidate path then sends a separate `add`; the
//! picker does not resolve, validate project policy, add, mount or grant.
//! No fixture mode launches an actual dialog until explicitly admitted by
//! a future owner integration. No caller executable, script, args or env.
use super::{LocalGate, OwnerPermit};
use crate::error::{Error, Result};
use serde_json::{json, Value};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read},
    os::fd::AsRawFd,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Condvar, Mutex, MutexGuard,
    },
    time::{Duration, Instant},
};

const DIALOG_DEADLINE: Duration = Duration::from_secs(180);
const CLEANUP_DEADLINE: Duration = Duration::from_secs(2);
const OUTPUT_LIMIT: usize = 16 * 1024;
const STDERR_LIMIT: usize = 64 * 1024;
#[cfg(target_os = "macos")]
const PROMPT: &str = r#"POSIX path of (choose folder with prompt "Выберите папку проекта Lyra")"#;
// A literal suffix makes the selected path lossless even when a filename
// contains a newline. No user-controlled text is embedded in the script.
#[cfg(target_os = "macos")]
const SKILL_DIRECTORY_PROMPT: &str = r#"(POSIX path of (choose folder with prompt "Выберите папку скилла Lyra для импорта")) & "!" "#;
#[cfg(target_os = "macos")]
const SKILL_ZIP_PROMPT: &str = r#"(POSIX path of (choose file of type {"zip"} with prompt "Выберите ZIP скилла Lyra для импорта")) & "!" "#;
#[cfg(target_os = "macos")]
const MCP_MANIFEST_PROMPT: &str = r#"(POSIX path of (choose file of type {"json"} with prompt "Выберите JSON-манифест метаданных MCP для регистрации (без запуска сервера)")) & "!" "#;
const MANIFEST_LIMIT: usize = 128 * 1024;
type ManifestStamp = (u64, u64, u64, i64, i64, i64, i64, u32, u32, u64);
fn manifest_stamp(m: &fs::Metadata) -> ManifestStamp {
    (
        m.dev(),
        m.ino(),
        m.len(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec(),
        m.mode(),
        m.uid(),
        m.nlink(),
    )
}
fn manifest_ok(m: &fs::Metadata) -> bool {
    m.is_file()
        && m.nlink() == 1
        && m.uid() == unsafe { libc::geteuid() }
        && m.mode() & 0o022 == 0
        && m.len() > 0
        && m.len() <= MANIFEST_LIMIT as u64
}
/// Only a native fixed local chooser can manufacture this production type.
/// Pin the selected file, then read the bounded bytes after fresh permit
/// admission, without exposing the selected path or launching the manifest.
pub(crate) struct McpManifestSelection {
    path: PathBuf,
    pin: File,
    stamp: ManifestStamp,
}
impl McpManifestSelection {
    fn from_reply(reply: ChoiceReply) -> Result<Self> {
        if reply.0.is_empty() {
            return Err(CANCELED);
        }
        let raw = reply.0.strip_suffix('!').ok_or(OUTPUT_ERROR)?;
        let path = PathBuf::from(raw);
        if raw.chars().any(char::is_control)
            || !path.is_absolute()
            || path.parent().is_none()
            || path.canonicalize()?.as_os_str() != path.as_os_str()
            || !path
                .extension()
                .and_then(|v| v.to_str())
                .is_some_and(|s| s.eq_ignore_ascii_case("json"))
        {
            return Err(OUTPUT_ERROR);
        }
        let before = fs::symlink_metadata(&path)?;
        if !manifest_ok(&before) {
            return Err(OUTPUT_ERROR);
        }
        let pin = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(&path)?;
        let result = Self {
            path,
            pin,
            stamp: manifest_stamp(&before),
        };
        result.verify()?;
        Ok(result)
    }
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
    fn verify(&self) -> Result<()> {
        let held = self.pin.metadata()?;
        let current = fs::symlink_metadata(&self.path)?;
        if !manifest_ok(&held)
            || !manifest_ok(&current)
            || manifest_stamp(&held) != self.stamp
            || manifest_stamp(&current) != self.stamp
            || self.path.canonicalize()?.as_os_str() != self.path.as_os_str()
        {
            return Err(OUTPUT_ERROR);
        }
        Ok(())
    }
    pub(crate) fn read(self) -> Result<Vec<u8>> {
        self.verify()?;
        let mut bytes = Vec::new();
        (&self.pin)
            .take((MANIFEST_LIMIT + 1) as u64)
            .read_to_end(&mut bytes)?;
        self.verify()?;
        if bytes.len() > MANIFEST_LIMIT || bytes.len() as u64 != self.stamp.2 {
            return Err(OUTPUT_ERROR);
        }
        Ok(bytes)
    }
}
#[cfg(target_os = "macos")]
const BUILD_PLAN_PROMPT: &str = r#"(POSIX path of (choose folder with prompt "Выберите установленный Rust toolchain с bin/cargo и bin/rustc для плана сборки (код не запускается)")) & "!" "#;
pub(crate) struct BuildToolchainCandidate(SkillSelection);
impl BuildToolchainCandidate {
    pub(crate) fn path(&self) -> &Path {
        self.0.path()
    }
    pub(crate) fn identity(&self) -> Result<(u64, u64)> {
        self.0.identity()
    }
}
const UNAVAILABLE: Error =
    Error::Project("Графический выбор папки недоступен. Введите путь вручную.");
const BUSY: Error = Error::Project("Выбор папки уже выполняется");
const CANCELED: Error = Error::Project("Выбор папки отменён");
const TIMEOUT: Error = Error::Project("Время выбора папки истекло");
const OUTPUT_ERROR: Error = Error::Project("Некорректный результат выбора папки");
const UNCERTAIN: Error = Error::State("Uncertain folder chooser cleanup");
pub(crate) fn skill_picker_error(error: &Error) -> Option<(u16, &'static str)> {
    match error {
        Error::Project(message) if *message == CANCELED.message() => Some((409, "cancelled")),
        Error::Project(message) if *message == TIMEOUT.message() => Some((408, "timeout")),
        _ => None,
    }
}

/// Non-serializable local selection, pinned until native import admission.
/// No public constructor or path-bound RPC input.
pub(crate) struct SkillSelection {
    path: PathBuf,
    pin: File,
}
impl SkillSelection {
    fn from_reply(reply: ChoiceReply, kind: crate::skills_bridge::SkillSourceKind) -> Result<Self> {
        use crate::skills_bridge::SkillSourceKind::*;
        if reply.0.is_empty() {
            return Err(CANCELED);
        }
        let raw = reply.0.strip_suffix('!').ok_or(OUTPUT_ERROR)?;
        // AppleScript returns folders with one trailing slash. Disallow
        // controls and any alternate spelling, aliases, or symbolic links.
        let raw = if matches!(kind, Directory) {
            raw.strip_suffix('/').unwrap_or(raw)
        } else {
            raw
        };
        let path = PathBuf::from(raw);
        if raw.chars().any(char::is_control)
            || !path.is_absolute()
            || path.parent().is_none()
            || path.canonicalize()?.as_os_str() != path.as_os_str()
        {
            return Err(OUTPUT_ERROR);
        }
        let before = fs::symlink_metadata(&path)?;
        let flags = match kind {
            Directory if before.is_dir() => libc::O_DIRECTORY,
            Zip if before.is_file()
                && before.nlink() == 1
                && path
                    .extension()
                    .and_then(|v| v.to_str())
                    .is_some_and(|s| s.eq_ignore_ascii_case("zip")) =>
            {
                0
            }
            _ => return Err(OUTPUT_ERROR),
        };
        let pin = OpenOptions::new()
            .read(true)
            .custom_flags(flags | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(&path)?;
        let m = pin.metadata()?;
        if (m.dev(), m.ino()) != (before.dev(), before.ino()) {
            return Err(OUTPUT_ERROR);
        }
        Ok(Self { path, pin })
    }
    #[cfg(test)]
    pub(crate) fn synthetic_reply(
        raw: String,
        kind: crate::skills_bridge::SkillSourceKind,
    ) -> Result<Self> {
        Self::from_reply(ChoiceReply(raw), kind)
    }
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
    pub(crate) fn identity(&self) -> Result<(u64, u64)> {
        let held = self.pin.metadata()?;
        let current = fs::symlink_metadata(&self.path)?;
        if self.path.canonicalize()?.as_os_str() != self.path.as_os_str()
            || (held.dev(), held.ino()) != (current.dev(), current.ino())
        {
            return Err(OUTPUT_ERROR);
        }
        Ok((held.dev(), held.ino()))
    }
}

/// One exact existing UI operation. No path, argv, working directory or
/// attached user-controlled picker backend is accepted by this parser.
pub(crate) struct ChoiceRequest(());
impl ChoiceRequest {
    pub(crate) fn parse(data: &Value) -> Result<Self> {
        let fields = data.as_object().ok_or(Error::Invalid)?;
        if fields.len() != 2
            || fields.get("operation").and_then(Value::as_str) != Some("choose")
            || fields.get("name").and_then(Value::as_str) != Some("")
        {
            return Err(Error::Invalid);
        }
        Ok(Self(()))
    }
}
/// Private candidate result. Only the exact authenticated owner response
/// serializes a path, never logs or a desktop/guest route.
pub(crate) struct ChoiceReply(String);
impl ChoiceReply {
    pub(crate) fn into_json(self) -> Value {
        json!({"path": self.0})
    }
}

/// A GUI dialog is an owner-initiated local interaction, not a way to
/// discover the owner's filesystem. The scoped direct native fixture never
/// enables this real mode automatically.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PickerMode {
    #[allow(dead_code)]
    Disabled,
    InteractiveOwner,
    SyntheticFixture,
}

// A possibly relinquished direct child is never signalled again. Retain
// exact handles until process exit if the owning picker is dropped after
// an uncertain wait/kill. The native supervisor must treat shutdown error
// as abnormal and retain its durable recovery marker; not a kill-all claim
// for unrelated OS dialog helpers.
static POISONED: AtomicBool = AtomicBool::new(false);
static QUARANTINE: Mutex<Vec<Child>> = Mutex::new(Vec::new());

#[derive(Default)]
struct State {
    active: bool,
    closed: bool,
    uncertain: Option<Child>,
    poisoned: bool,
}
pub(crate) struct FolderPicker {
    gate: LocalGate,
    mode: PickerMode,
    state: Mutex<State>,
    cv: Condvar,
    cancel: AtomicBool,
}
impl FolderPicker {
    pub(crate) fn new(gate: LocalGate, mode: PickerMode) -> Self {
        Self {
            gate,
            mode,
            state: Mutex::new(State::default()),
            cv: Condvar::new(),
            cancel: AtomicBool::new(false),
        }
    }
    fn lock(&self) -> Result<MutexGuard<'_, State>> {
        self.state.lock().map_err(|_| UNCERTAIN)
    }
    fn reserve(&self, _request: ChoiceRequest, permit: OwnerPermit) -> Result<Lease<'_>> {
        if !Arc::ptr_eq(&self.gate.0, &permit.gate) {
            return Err(Error::Project("Откройте ссылку из терминала Runtime"));
        }
        self.reserve_dialog()
    }
    fn reserve_dialog(&self) -> Result<Lease<'_>> {
        if self.mode == PickerMode::Disabled {
            return Err(UNAVAILABLE);
        }
        let mut state = self.lock()?;
        if state.poisoned || POISONED.load(Ordering::Acquire) {
            return Err(UNCERTAIN);
        }
        if state.closed {
            return Err(CANCELED);
        }
        if state.active {
            return Err(BUSY);
        }
        state.active = true;
        self.cancel.store(false, Ordering::Release);
        Ok(Lease {
            picker: self,
            finished: false,
        })
    }
    /// Call from the existing authenticated blocking HTTP handler only;
    /// reserve first, then release the index/VM/authorization mutex before
    /// waiting on any GUI or OS child. No second owner state writer.
    pub(crate) fn choose(
        &self,
        request: ChoiceRequest,
        permit: OwnerPermit,
    ) -> Result<ChoiceReply> {
        if self.mode != PickerMode::InteractiveOwner {
            return Err(UNAVAILABLE);
        }
        let lease = self.reserve(request, permit)?;
        let outcome = match dialog_command() {
            Ok(mut command) => execute(&mut command, &self.cancel, DIALOG_DEADLINE),
            Err(problem) => Outcome::known(Err(problem)),
        };
        lease.finish(outcome)
    }
    /// Same dialog reservation as the project picker, but a distinct
    /// capability and non-serializable result. Never mint an OwnerPermit.
    pub(crate) fn choose_skill(
        &self,
        kind: crate::skills_bridge::SkillSourceKind,
        _permit: crate::skills_bridge::SkillsPermit,
    ) -> Result<SkillSelection> {
        if self.mode != PickerMode::InteractiveOwner {
            return Err(UNAVAILABLE);
        }
        let mut command = skill_dialog_command(kind)?;
        let lease = self.reserve_dialog()?;
        let reply = lease.finish(execute(&mut command, &self.cancel, DIALOG_DEADLINE))?;
        SkillSelection::from_reply(reply, kind)
    }
    pub(crate) fn choose_mcp_manifest(
        &self,
        _permit: crate::skills_bridge::McpPermit,
    ) -> Result<McpManifestSelection> {
        if self.mode != PickerMode::InteractiveOwner {
            return Err(UNAVAILABLE);
        }
        let mut command = mcp_manifest_command()?;
        let lease = self.reserve_dialog()?;
        let reply = lease.finish(execute(&mut command, &self.cancel, DIALOG_DEADLINE))?;
        McpManifestSelection::from_reply(reply)
    }
    pub(crate) fn choose_build_toolchain(
        &self,
        permit: &OwnerPermit,
    ) -> Result<BuildToolchainCandidate> {
        if self.mode != PickerMode::InteractiveOwner || !Arc::ptr_eq(&self.gate.0, &permit.gate) {
            return Err(UNAVAILABLE);
        }
        #[cfg(target_os = "macos")]
        {
            let mut command = Command::new("/usr/bin/osascript");
            command.args(["-e", BUILD_PLAN_PROMPT]);
            let lease = self.reserve_dialog()?;
            let reply = lease.finish(execute(&mut command, &self.cancel, DIALOG_DEADLINE))?;
            Ok(BuildToolchainCandidate(SkillSelection::from_reply(
                reply,
                crate::skills_bridge::SkillSourceKind::Directory,
            )?))
        }
        #[cfg(not(target_os = "macos"))]
        {
            Err(Error::Project(
                "Выбор toolchain недоступен на этой платформе",
            ))
        }
    }
    /// Owner shutdown closes admission immediately and cancels only the
    /// exact retained dialog child. No long state lock during wait. A lost
    /// child or too-long cancellation is sticky and must fence owner exit.
    pub(crate) fn shutdown(&self) -> Result<()> {
        let mut state = self.lock()?;
        state.closed = true;
        self.cancel.store(true, Ordering::Release);
        let end = Instant::now() + CLEANUP_DEADLINE + Duration::from_secs(1);
        while state.active {
            let remaining = end.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                state.poisoned = true;
                POISONED.store(true, Ordering::Release);
                return Err(UNCERTAIN);
            }
            state = self
                .cv
                .wait_timeout(state, remaining)
                .map_err(|_| UNCERTAIN)?
                .0;
        }
        if state.poisoned || state.uncertain.is_some() || POISONED.load(Ordering::Acquire) {
            Err(UNCERTAIN)
        } else {
            Ok(())
        }
    }
    #[cfg(test)]
    fn mock(
        &self,
        request: ChoiceRequest,
        permit: OwnerPermit,
        cmd: &mut Command,
        time: Duration,
    ) -> Result<ChoiceReply> {
        let lease = self.reserve(request, permit)?;
        lease.finish(execute(cmd, &self.cancel, time))
    }
}
impl Drop for FolderPicker {
    fn drop(&mut self) {
        let state = self.state.get_mut().unwrap_or_else(|e| e.into_inner());
        if let Some(child) = state.uncertain.take() {
            POISONED.store(true, Ordering::Release);
            QUARANTINE
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(child);
        }
    }
}
struct Lease<'a> {
    picker: &'a FolderPicker,
    finished: bool,
}
impl Lease<'_> {
    fn finish(mut self, mut outcome: Outcome) -> Result<ChoiceReply> {
        // Preserve the exact uncertain direct-child handle even if the
        // coordination mutex was poisoned. Never let a failed lock drop
        // an unknown child or accidentally reopen admission.
        let mut state = match self.picker.state.lock() {
            Ok(state) => state,
            Err(poison) => {
                POISONED.store(true, Ordering::Release);
                let mut state = poison.into_inner();
                state.poisoned = true;
                state
            }
        };
        if let Some(child) = outcome.uncertain.take() {
            state.poisoned = true;
            if let Some(old) = state.uncertain.replace(child) {
                QUARANTINE
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(old);
            }
            POISONED.store(true, Ordering::Release);
        }
        state.active = false;
        self.finished = true;
        self.picker.cv.notify_all();
        if state.poisoned || POISONED.load(Ordering::Acquire) {
            Err(UNCERTAIN)
        } else if state.closed || self.picker.cancel.load(Ordering::Acquire) {
            Err(CANCELED)
        } else {
            outcome.result
        }
    }
}
impl Drop for Lease<'_> {
    fn drop(&mut self) {
        if !self.finished {
            // Unexpected unwind cannot silently certify cleanup or permit a
            // second dialog. Supervisor recovery remains authoritative.
            POISONED.store(true, Ordering::Release);
            let mut state = self.picker.state.lock().unwrap_or_else(|e| e.into_inner());
            state.poisoned = true;
            state.active = false;
            self.picker.cv.notify_all();
        }
    }
}

fn dialog_command() -> Result<Command> {
    #[cfg(target_os = "macos")]
    {
        let mut cmd = Command::new("/usr/bin/osascript");
        cmd.args(["-e", PROMPT]);
        Ok(cmd)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        // Fixed system picker only, no arbitrary PATH/user executable.
        // Actual Linux graphical session availability remains unverified.
        if !Path::new("/usr/bin/zenity").is_file() {
            return Err(UNAVAILABLE);
        }
        let mut cmd = Command::new("/usr/bin/zenity");
        cmd.args(["--file-selection", "--directory"]);
        Ok(cmd)
    }
}
fn skill_dialog_command(kind: crate::skills_bridge::SkillSourceKind) -> Result<Command> {
    #[cfg(target_os = "macos")]
    {
        use crate::skills_bridge::SkillSourceKind::*;
        let mut command = Command::new("/usr/bin/osascript");
        command.args([
            "-e",
            match kind {
                Directory => SKILL_DIRECTORY_PROMPT,
                Zip => SKILL_ZIP_PROMPT,
            },
        ]);
        Ok(command)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = kind;
        Err(Error::Project(
            "Выбор источника скилла недоступен на этой платформе",
        ))
    }
}
fn mcp_manifest_command() -> Result<Command> {
    #[cfg(target_os = "macos")]
    {
        let mut cmd = Command::new("/usr/bin/osascript");
        cmd.args(["-e", MCP_MANIFEST_PROMPT]);
        Ok(cmd)
    }
    #[cfg(not(target_os = "macos"))]
    {
        Err(Error::Project(
            "Выбор манифеста MCP недоступен на этой платформе",
        ))
    }
}
fn selected(status: ExitStatus, stdout: Vec<u8>) -> Result<ChoiceReply> {
    if !status.success() {
        // Existing chooser maps cancel/nonzero status to an empty path;
        // stderr and any incidental output are never returned.
        return Ok(ChoiceReply(String::new()));
    }
    let value = String::from_utf8(stdout).map_err(|_| OUTPUT_ERROR)?;
    let path = value.trim_end_matches(['\r', '\n']);
    if path.contains('\0') || (!path.is_empty() && !Path::new(path).is_absolute()) {
        return Err(OUTPUT_ERROR);
    }
    // Preserve lexical spelling, whitespace and Unicode exactly. Existing
    // separate Index::add remains the sole path/inode/protected-root gate.
    Ok(ChoiceReply(path.to_owned()))
}
fn nonblocking(fd: i32) -> Result<()> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}
fn read_pipe(pipe: &mut impl Read, chunk: &mut [u8]) -> Result<Option<usize>> {
    match pipe.read(chunk) {
        Ok(n) => Ok(Some(n)),
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
            ) =>
        {
            Ok(None)
        }
        Err(e) => Err(e.into()),
    }
}
struct Outcome {
    result: Result<ChoiceReply>,
    uncertain: Option<Child>,
}
impl Outcome {
    fn known(result: Result<ChoiceReply>) -> Self {
        Self {
            result,
            uncertain: None,
        }
    }
}
fn execute(cmd: &mut Command, cancel: &AtomicBool, time: Duration) -> Outcome {
    execute_with(cmd, cancel, time, Child::try_wait, cleanup)
}
/// Internal only. Test injection models exact lost direct-child ownership;
/// real caller constructs only the fixed OS picker and never accepts a
/// command line, shell, pathname or child PID from an HTTP request.
fn execute_with(
    cmd: &mut Command,
    cancel: &AtomicBool,
    time: Duration,
    mut wait: impl FnMut(&mut Child) -> io::Result<Option<ExitStatus>>,
    mut clean: impl FnMut(&mut Child) -> Result<()>,
) -> Outcome {
    if cancel.load(Ordering::Acquire) {
        return Outcome::known(Err(CANCELED));
    }
    let Some(end) = Instant::now().checked_add(time) else {
        return Outcome::known(Err(Error::Invalid));
    };
    // Inherit exactly the owner's OS GUI session and supervisor group;
    // no setsid, shell, external command input or credentials arguments.
    let mut child = match cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(e) => return Outcome::known(Err(e.into())),
    };
    let mut reaped = false;
    let mut unknown_wait = false;
    let result = (|| -> Result<ChoiceReply> {
        let mut out = child.stdout.take().ok_or(Error::Invalid)?;
        let mut err = child.stderr.take().ok_or(Error::Invalid)?;
        nonblocking(out.as_raw_fd())?;
        nonblocking(err.as_raw_fd())?;
        let mut stdout = Vec::new();
        let mut stderr_count = 0usize;
        let mut chunk = [0; 4096];
        let mut eof_out = false;
        let mut eof_err = false;
        let mut exit = None;
        loop {
            if cancel.load(Ordering::Acquire) {
                return Err(CANCELED);
            }
            if Instant::now() >= end {
                return Err(TIMEOUT);
            }
            if !eof_out {
                if let Some(n) = read_pipe(&mut out, &mut chunk)? {
                    if stdout.len() + n > OUTPUT_LIMIT {
                        return Err(OUTPUT_ERROR);
                    }
                    stdout.extend_from_slice(&chunk[..n]);
                    eof_out = n == 0;
                }
            }
            if !eof_err {
                if let Some(n) = read_pipe(&mut err, &mut chunk)? {
                    stderr_count += n;
                    if stderr_count > STDERR_LIMIT {
                        return Err(OUTPUT_ERROR);
                    }
                    eof_err = n == 0; // discard all stderr bytes, never report
                }
            }
            if exit.is_none() {
                match wait(&mut child) {
                    Ok(status) => {
                        exit = status;
                        reaped = exit.is_some();
                    }
                    Err(_) => {
                        unknown_wait = true;
                        return Err(UNCERTAIN);
                    }
                }
            }
            if eof_out && eof_err {
                if let Some(status) = exit.take() {
                    return selected(status, stdout);
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    })();
    if result.is_err() && !reaped && (unknown_wait || clean(&mut child).is_err()) {
        // An unknown wait is never followed by kill, wait or replay. A
        // cleanup failure retains the original Child and fences the owner.
        Outcome {
            result: Err(UNCERTAIN),
            uncertain: Some(child),
        }
    } else {
        Outcome::known(result)
    }
}
fn cleanup(child: &mut Child) -> Result<()> {
    // Sole direct-child reaper: only a fresh confirmed running Child can
    // be signalled. No PID/PGID sweep, no signal after reaping or ECHILD.
    if child.try_wait()?.is_some() {
        return Ok(());
    }
    child.kill()?;
    let end = Instant::now() + CLEANUP_DEADLINE;
    loop {
        if child.try_wait()?.is_some() {
            return Ok(());
        }
        if Instant::now() >= end {
            return Err(UNCERTAIN);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[path = "folder_picker_fixture.rs"]
pub(crate) mod fixture;

#[cfg(test)]
#[path = "folder_picker_tests.rs"]
mod tests;
