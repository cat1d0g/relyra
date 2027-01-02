//! Same-process private serial console and bootstrap transport. Pure native
//! socket/log/evidence session; the owner still builds trusted payloads,
//! verifies SSH pins and commits existing state markers. No VM, path or
//! command authority is granted here. The fixed receiver and wire markers
//! match the existing Python bootstrap transport. POSIX Unix sockets only.
use crate::console;
use std::{
    io::{self, Write},
    net::Shutdown,
    os::{fd::AsRawFd, unix::net::UnixStream},
    path::Path,
    sync::{Arc, Condvar, Mutex, MutexGuard},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const TICK: Duration = Duration::from_millis(100);
const RETRY: Duration = Duration::from_millis(50);
const TAIL: usize = 65536;
const CHUNK: usize = 800;
const BATCH: usize = 4;
const MAX_PAYLOAD: usize = 16 * 1024 * 1024;
// Generated once from the previous fixed vm_settings.send_script receiver;
// keep the exact one-line shell quoting and never accept a caller command.
const RECEIVER_PREFIX: &str = r###"python3 -c 'exec("import sys,zlib,base64\ncount=int(sys.argv[1]); token=sys.argv[2]; parts=[]\ndef ack(i): print('"'"'LYRA_INPUT_'"'"'+token+'"'"'_'"'"'+str(i),file=sys.stderr,flush=True)\nack(0)\nfor i in range(1,count+1):\n    part=sys.stdin.buffer.readline().strip()\n    if not part: raise EOFError('"'"'Short bootstrap stream'"'"')\n    parts.append(part)\n    if i%4==0 or i==count: ack(i)\nsys.stdout.buffer.write(zlib.decompress(base64.b64decode(b'"'"''"'"'.join(parts),validate=True)))\n")'"###;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LocaleResult {
    Ready,
    Failed,
}

#[derive(Debug, Eq, PartialEq)]
pub struct Snapshot {
    pub start: u64,
    pub cursor: u64,
    pub lost: bool,
    pub exit: Option<i32>,
    pub output: Vec<u8>,
}

pub use crate::console::Evidence;

#[derive(Clone, Copy, Debug)]
pub enum Marker<'a> {
    ShellPrompt,
    DevicesReady,
    ForwardReady,
    RegionStatus,
    SshPin,
    MountAcknowledgement { token: &'a str, key: &'a str },
    LiveShareAcknowledgement {key:&'a str,removed:bool},
    InputAcknowledgement { token: &'a str, count: usize },
}

#[derive(Debug, Eq, PartialEq)]
pub enum MarkerResult {
    Found,
    Region(&'static str),
    SshPin(String),
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "Invalid console request")
}
fn closed() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "Console closed")
}
fn timeout() -> io::Error {
    io::Error::new(
        io::ErrorKind::TimedOut,
        "Console transfer deadline exceeded",
    )
}
fn unavailable() -> io::Error {
    io::Error::other("Console unavailable")
}
fn lock<T>(m: &Mutex<T>) -> io::Result<MutexGuard<'_, T>> {
    m.lock().map_err(|_| unavailable())
}
fn token(value: &str) -> bool {
    value.len() == 16
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}
fn valid_payload(value: &str) -> bool {
    if value.is_empty() || value.len() > MAX_PAYLOAD || !value.len().is_multiple_of(4) {
        return false;
    }
    let body = value.trim_end_matches('=');
    value.len() - body.len() <= 2
        && !body.is_empty()
        && body
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/'))
}
fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    crate::probe::find_subslice(haystack, needle)
}
fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    find(haystack, needle).is_some()
}

impl Marker<'_> {
    fn validate(self) -> io::Result<()> {
        match self {
            Self::MountAcknowledgement { token: nonce, key } if !token(nonce) || !token(key) => {
                Err(invalid())
            }
            Self::InputAcknowledgement { token: nonce, .. } if !token(nonce) => Err(invalid()),
            Self::LiveShareAcknowledgement{key,..} if !token(key)=>Err(invalid()),
            _ => Ok(()),
        }
    }
    fn scan(self, tail: &[u8]) -> Option<MarkerResult> {
        use MarkerResult::Found;
        match self {
            Self::ShellPrompt => {
                let mut rest = tail;
                while let Some(at) = find(rest, b"ubuntu@") {
                    let suffix = &rest[at + 7..];
                    let end = suffix
                        .iter()
                        .position(|b| matches!(*b, b'\r' | b'\n'))
                        .unwrap_or(suffix.len());
                    // Equivalent to ubuntu@[^\r\n]+[\$] : at least one
                    // preceding character, no line crossing.
                    if end > 2 && contains(&suffix[1..end], b"$ ") {
                        return Some(Found);
                    }
                    rest = suffix;
                }
                None
            }
            Self::DevicesReady => contains(tail, b"LYRA_DEVICES_READY").then_some(Found),
            Self::ForwardReady => contains(tail, b"LYRA_FORWARD_READY").then_some(Found),
            Self::RegionStatus => {
                // Match the first complete marker, like the prior regex.
                let mut rest = tail;
                while let Some(at) = find(rest, b"LYRA_REGION_") {
                    let suffix = &rest[at + 12..];
                    for status in ["READY", "MISSING", "INSTALLING", "ERROR"] {
                        if suffix.starts_with(status.as_bytes()) {
                            return Some(MarkerResult::Region(status));
                        }
                    }
                    rest = suffix;
                }
                None
            }
            Self::SshPin => {
                let mut rest = tail;
                const PREFIX: &[u8] = b"LYRA_PIN ssh-ed25519 ";
                while let Some(at) = find(rest, PREFIX) {
                    let start = at + PREFIX.len();
                    let bytes = &rest[start..];
                    let end = bytes.iter().position(|b| {
                        !(b.is_ascii_alphanumeric() || matches!(*b, b'+' | b'/' | b'='))
                    });
                    // The preceding implementation captured a truncated key
                    // if the serial read ended midway through it. Require a
                    // terminating byte so a fragmented pin is never submitted.
                    if let Some(n) = end.filter(|n| *n > 0) {
                        return Some(MarkerResult::SshPin(format!(
                            "ssh-ed25519 {}",
                            std::str::from_utf8(&bytes[..n]).ok()?
                        )));
                    }
                    rest = bytes;
                }
                None
            }
            Self::MountAcknowledgement { token, key } => {
                let begin = format!("LYRA_MOUNT_BEGIN_{token}");
                let ack = format!("LYRA_SHARE_OK_{key}");
                let mut rest = tail;
                while let Some(at) = find(rest, begin.as_bytes()) {
                    let suffix = &rest[at + begin.len()..];
                    let after = suffix
                        .strip_prefix(b"\r\n")
                        .or_else(|| suffix.strip_prefix(b"\n"));
                    if after.is_some_and(|s| contains(s, ack.as_bytes())) {
                        return Some(Found);
                    }
                    rest = suffix;
                }
                None
            }
            Self::LiveShareAcknowledgement{key,removed}=>{
                let word=if removed{"RETIRED"}else{"OK"};
                let marker=format!("LYRA_SHARE_{word}_{key}");
                tail.split(|b|*b==b'\n').take(tail.iter().filter(|b|**b==b'\n').count()).any(|line|line.strip_suffix(b"\r").unwrap_or(line)==marker.as_bytes()).then_some(Found)
            }
            Self::InputAcknowledgement { token, count } => {
                let marker = format!("LYRA_INPUT_{token}_{count}");
                let mut rest = tail;
                while let Some(at) = find(rest, marker.as_bytes()) {
                    let suffix = &rest[at + marker.len()..];
                    if matches!(suffix.first(), Some(b'\r' | b'\n')) {
                        return Some(Found);
                    }
                    rest = suffix;
                }
                None
            }
        }
    }
}

struct State {
    log: Box<console::Log>,
    end: u64,
    locale: Option<LocaleResult>,
    closed: bool,
}
impl State {
    fn new() -> Self {
        // Reuse the existing native bounded log allocation; the session owns
        // the Box and serializes every append/read under its own mutex.
        Self {
            log: unsafe { Box::from_raw(console::lyra_log_new()) },
            end: 0,
            locale: None,
            closed: false,
        }
    }
    fn append(&mut self, data: &[u8]) -> io::Result<()> {
        let end = self
            .end
            .checked_add(data.len() as u64)
            .ok_or_else(unavailable)?;
        let code = unsafe { console::lyra_log_append(&mut self.log, data.as_ptr(), data.len()) };
        self.locale = match code {
            0 => None,
            1 => Some(LocaleResult::Ready),
            2 => Some(LocaleResult::Failed),
            _ => return Err(unavailable()),
        };
        self.end = end;
        Ok(())
    }
    fn snapshot(&self, offset: u64) -> io::Result<Snapshot> {
        if offset > self.end {
            return Err(invalid());
        }
        let cap = (self.end - offset).min(TAIL as u64) as usize;
        let mut output = vec![0; cap];
        let mut actual = 0;
        let count = unsafe {
            console::lyra_log_read(&self.log, offset, output.as_mut_ptr(), cap, &mut actual)
        };
        if count < 0 || count as usize > cap {
            return Err(unavailable());
        }
        output.truncate(count as usize);
        let cursor = actual + count as u64;
        Ok(Snapshot {
            start: actual,
            cursor,
            lost: actual > offset,
            exit: (self.closed && cursor == self.end).then_some(0),
            output,
        })
    }
    fn tail_after(&self, after: u64) -> io::Result<Vec<u8>> {
        self.snapshot(self.end.saturating_sub(TAIL as u64).max(after))
            .map(|s| s.output)
    }
}
type Shared = Arc<(Mutex<State>, Condvar)>;
// A read timeout or shutdown alone may not interrupt a Darwin Unix-stream
// blocking recv in every close race. Poll for at most the existing tick and
// use per-call nonblocking recv, never toggle the shared socket flags (the
// established writer keeps its blocking/write-deadline semantics).
fn poll_read(socket: &UnixStream) -> io::Result<Option<bool>> {
    let mut fd = libc::pollfd {
        fd: socket.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    let ready = unsafe { libc::poll(&mut fd, 1, TICK.as_millis() as libc::c_int) };
    if ready < 0 {
        return Err(io::Error::last_os_error());
    }
    if ready == 0 {
        return Ok(None);
    }
    if fd.revents & libc::POLLNVAL != 0 {
        return Err(closed());
    }
    let terminal = fd.revents & (libc::POLLHUP | libc::POLLERR) != 0;
    if !terminal && fd.revents & libc::POLLIN == 0 {
        return Err(closed());
    }
    Ok(Some(terminal))
}
fn recv_ready(socket: &UnixStream, chunk: &mut [u8], terminal: bool) -> io::Result<usize> {
    let n = unsafe {
        libc::recv(
            socket.as_raw_fd(),
            chunk.as_mut_ptr().cast(),
            chunk.len(),
            libc::MSG_DONTWAIT,
        )
    };
    if n >= 0 {
        return Ok(n as usize);
    }
    let e = io::Error::last_os_error();
    // Drain queued bytes first even with HUP; if there is no remaining
    // input on a terminal readiness, close rather than spin indefinitely.
    if terminal
        && matches!(
            e.kind(),
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
        )
    {
        return Err(closed());
    }
    Err(e)
}
fn read_tick(socket: &UnixStream, chunk: &mut [u8]) -> io::Result<Option<usize>> {
    match poll_read(socket)? {
        None => Ok(None),
        Some(terminal) => recv_ready(socket, chunk, terminal).map(Some),
    }
}

/// One private device session. No subprocess, no persistent output and no
/// remote listener; only the already-approved QEMU serial Unix socket.
pub struct ConsoleSession {
    state: Shared,
    control: Mutex<Option<UnixStream>>,
    writer: Mutex<Option<UnixStream>>,
    reader: Mutex<Option<JoinHandle<()>>>,
}
impl ConsoleSession {
    pub fn connect(path: &Path, wait: Duration) -> io::Result<Self> {
        Self::connect_checked(path, wait, |_| Ok(()))
    }
    /// A native owner may verify the exact peer before any reader or writer
    /// is created. The existing standalone FFI uses the unchanged wrapper.
    pub fn connect_checked(
        path: &Path,
        wait: Duration,
        verify: impl Fn(&UnixStream) -> io::Result<()>,
    ) -> io::Result<Self> {
        let deadline = Instant::now().checked_add(wait).ok_or_else(invalid)?;
        loop {
            match UnixStream::connect(path) {
                Ok(socket) => {
                    verify(&socket)?;
                    return Self::from_stream(socket);
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                    ) =>
                {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Err(timeout());
                    }
                    thread::sleep(RETRY.min(left));
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                    if Instant::now() >= deadline {
                        return Err(timeout());
                    }
                }
                Err(_) => return Err(unavailable()),
            }
        }
    }
    /// Capture a caller-owned full-duplex stream without allocating any
    /// process or opening filesystem paths. The caller owns transport lifetime.
    pub fn from_owner_stream(socket: UnixStream) -> io::Result<Self> {
        Self::from_stream(socket)
    }
    fn from_stream(socket: UnixStream) -> io::Result<Self> {
        socket.set_nonblocking(false)?;
        let read_socket = socket.try_clone()?;
        let writer = socket.try_clone()?;
        let state = Arc::new((Mutex::new(State::new()), Condvar::new()));
        let shared = state.clone();
        let reader = thread::Builder::new()
            .name("lyra-console-reader".into())
            .spawn(move || {
                let mut chunk = [0u8; TAIL];
                loop {
                    if shared.0.lock().map_or(true, |s| s.closed) {
                        break;
                    }
                    match read_tick(&read_socket, &mut chunk) {
                        Ok(None) => continue, // poll already waited at most TICK
                        Ok(Some(0)) => break,
                        Ok(Some(n)) => {
                            let Ok(mut s) = shared.0.lock() else { break };
                            if s.closed || s.append(&chunk[..n]).is_err() {
                                break;
                            }
                            shared.1.notify_all();
                        }
                        Err(e)
                            if matches!(
                                e.kind(),
                                io::ErrorKind::TimedOut
                                    | io::ErrorKind::WouldBlock
                                    | io::ErrorKind::Interrupted
                            ) =>
                        {
                            // Poll/read readiness may be stale or interrupted.
                            // Wait at most one tick instead of spinning; close
                            // notifies this same condition and remains prompt.
                            let Ok(s) = shared.0.lock() else { break };
                            if s.closed {
                                break;
                            }
                            if shared.1.wait_timeout(s, TICK).is_err() {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
                if let Ok(mut s) = shared.0.lock() {
                    s.closed = true;
                    shared.1.notify_all();
                }
            })?;
        Ok(Self {
            state,
            control: Mutex::new(Some(socket)),
            writer: Mutex::new(Some(writer)),
            reader: Mutex::new(Some(reader)),
        })
    }
    pub fn is_closed(&self) -> bool {
        self.state.0.lock().map_or(true, |s| s.closed)
    }
    pub fn cursor(&self) -> io::Result<u64> {
        Ok(lock(&self.state.0)?.end)
    }
    pub fn locale(&self) -> io::Result<Option<LocaleResult>> {
        Ok(lock(&self.state.0)?.locale)
    }
    pub fn snapshot(&self, offset: u64) -> io::Result<Snapshot> {
        lock(&self.state.0)?.snapshot(offset)
    }
    pub fn tail(&self) -> io::Result<Vec<u8>> {
        lock(&self.state.0)?.tail_after(0)
    }
    pub fn send(&self, text: &str, deadline: Option<Instant>) -> io::Result<()> {
        if text.chars().count() > 2048 {
            return Err(invalid());
        }
        let mut slot = lock(&self.writer)?;
        let writer = slot.as_mut().ok_or_else(closed)?;
        self.write_locked(writer, text.as_bytes(), deadline)
    }
    fn write_locked(
        &self,
        writer: &mut UnixStream,
        mut data: &[u8],
        deadline: Option<Instant>,
    ) -> io::Result<()> {
        if self.is_closed() {
            return Err(closed());
        }
        while !data.is_empty() {
            if self.is_closed() {
                return Err(closed());
            }
            let tick = match deadline {
                Some(d) => {
                    let left = d.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Err(timeout());
                    }
                    left.min(TICK)
                }
                None => TICK,
            };
            writer.set_write_timeout(Some(tick))?;
            match writer.write(data) {
                Ok(0) => return Err(closed()),
                Ok(n) => data = &data[n..],
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::TimedOut
                            | io::ErrorKind::WouldBlock
                            | io::ErrorKind::Interrupted
                    ) =>
                {
                    continue
                }
                Err(_) => return Err(closed()),
            }
        }
        Ok(())
    }
    pub fn wait(
        &self,
        marker: Marker<'_>,
        after: u64,
        deadline: Instant,
    ) -> io::Result<MarkerResult> {
        marker.validate()?;
        let mut s = lock(&self.state.0)?;
        if after > s.end {
            return Err(invalid());
        }
        loop {
            if s.closed {
                return Err(closed());
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(timeout());
            }
            if let Some(result) = marker.scan(&s.tail_after(after)?) {
                return Ok(result);
            }
            s = self
                .state
                .1
                .wait_timeout(s, left)
                .map_err(|_| unavailable())?
                .0;
        }
    }
    /// Existing boot evidence, cached per console rather than per Python VM
    /// dictionary. The caller still owns `files.problem` and registry commits;
    /// an independently blocked FUSE adapter prevents fresh acknowledgements.
    pub fn observe(
        &self,
        required: &[[u8; 16]],
        optional: &[[u8; 16]],
        monitor_failures: bool,
        externally_blocked: bool,
    ) -> io::Result<Evidence> {
        let mut s = lock(&self.state.0)?;
        if s.closed {
            return Ok(Evidence {
                ready: false,
                failed: false,
                acknowledged: vec![],
            });
        }
        let mut keys = Vec::new();
        for k in required {
            if !keys.contains(k) {
                keys.push(*k)
            }
        }
        let required_count = keys.len();
        for k in optional {
            if !keys.contains(k) {
                keys.push(*k)
            }
        }
        if keys.len() > 128 {
            return Err(invalid());
        }
        let tail = s.tail_after(0)?;
        s.log
            .observe(
                &tail,
                &keys,
                required_count,
                monitor_failures,
                externally_blocked,
            )
            .ok_or_else(invalid)
    }
    /// Transfer the existing trusted zlib+base64 payload. The receiver is
    /// fixed. No user/agent shell command is accepted in this API. Return the
    /// cursor immediately before transfer for scoping subsequent boot markers.
    pub fn transfer_encoded(
        &self,
        payload: &str,
        nonce: &str,
        overall: Duration,
        ack_timeout: Duration,
    ) -> io::Result<u64> {
        if !valid_payload(payload) || !token(nonce) {
            return Err(invalid());
        }
        let deadline = Instant::now().checked_add(overall).ok_or_else(invalid)?;
        let chunks = payload.as_bytes().chunks(CHUNK).collect::<Vec<_>>();
        let mut slot = lock(&self.writer)?;
        let writer = slot.as_mut().ok_or_else(closed)?;
        let start = self.cursor()?;
        let command = format!("{RECEIVER_PREFIX} {} {nonce} | sh\r", chunks.len());
        if command.chars().count() > 2048 {
            return Err(invalid());
        }
        self.write_locked(writer, command.as_bytes(), Some(deadline))?;
        self.wait_ack(nonce, 0, start, deadline, ack_timeout)?;
        let mut sent = 0;
        for batch in chunks.chunks(BATCH) {
            let since = self.cursor()?;
            for chunk in batch {
                self.write_locked(writer, chunk, Some(deadline))?;
                self.write_locked(writer, b"\r", Some(deadline))?;
            }
            sent += batch.len();
            self.wait_ack(nonce, sent, since, deadline, ack_timeout)?;
        }
        Ok(start)
    }
    fn wait_ack(
        &self,
        nonce: &str,
        count: usize,
        after: u64,
        overall: Instant,
        budget: Duration,
    ) -> io::Result<()> {
        let deadline = Instant::now()
            .checked_add(budget)
            .ok_or_else(invalid)?
            .min(overall);
        self.wait(
            Marker::InputAcknowledgement {
                token: nonce,
                count,
            },
            after,
            deadline,
        )
        .map(|_| ())
        .map_err(|e| {
            // No nonce, serial content or user data in diagnostics.
            io::Error::new(
                e.kind(),
                format!(
                    "Ubuntu не подтвердила передачу настройки устройств (ACK {count}, {})",
                    if self.is_closed() {
                        "консоль закрыта"
                    } else {
                        "таймаут"
                    }
                ),
            )
        })
    }
    pub fn wait_closed(&self, timeout: Duration) -> io::Result<bool> {
        let deadline = Instant::now().checked_add(timeout).ok_or_else(invalid)?;
        let mut state = lock(&self.state.0)?;
        while !state.closed {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(false);
            }
            state = self
                .state
                .1
                .wait_timeout(state, remaining)
                .map_err(|_| unavailable())?
                .0;
        }
        Ok(true)
    }
    pub fn close(&self) {
        if let Ok(mut s) = self.state.0.lock() {
            s.closed = true;
            self.state.1.notify_all();
        }
        // Release all OS descriptors on explicit close, even if an old UI
        // cursor still retains the log object. Shutdown first, outside the
        // writer lock, to wake a blocked write or transfer wait.
        if let Ok(mut control) = self.control.lock() {
            if let Some(socket) = control.take() {
                let _ = socket.shutdown(Shutdown::Both);
            }
        }
        if let Ok(mut slot) = self.reader.lock() {
            if let Some(reader) = slot.take() {
                let _ = reader.join();
            }
        }
        if let Ok(mut writer) = self.writer.lock() {
            writer.take();
        }
    }
}
#[path = "console_session/input_writer.rs"]
pub mod input_writer;

impl Drop for ConsoleSession {
    fn drop(&mut self) {
        self.close();
    }
}

// Same-process bridge. These fixed functions do not expose a path/command API
// to the guest: GuestConsole invokes them with its already approved socket and
// trusted bootstrap payload. The VM owner pipe remains unchanged.
const FFI_INVALID: i32 = -1;
const FFI_TIMEOUT: i32 = -2;
const FFI_CLOSED: i32 = -3;
const FFI_IO: i32 = -4;
const FFI_BUFFER: i32 = -5;
fn code(e: &io::Error) -> i32 {
    match e.kind() {
        io::ErrorKind::InvalidInput => FFI_INVALID,
        io::ErrorKind::TimedOut => FFI_TIMEOUT,
        io::ErrorKind::BrokenPipe => FFI_CLOSED,
        _ => FFI_IO,
    }
}
fn status(result: io::Result<()>) -> i32 {
    match result {
        Ok(()) => 0,
        Err(e) => code(&e),
    }
}

/// # Safety
/// `path` has `len` readable bytes; `out` is a writable pointer slot.
#[no_mangle]
pub unsafe extern "C" fn lyra_console_open(
    path: *const u8,
    len: usize,
    out: *mut *mut ConsoleSession,
) -> i32 {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    if out.is_null() {
        return FFI_INVALID;
    }
    *out = std::ptr::null_mut();
    if path.is_null() || len == 0 || len > 4096 {
        return FFI_INVALID;
    }
    let raw = std::slice::from_raw_parts(path, len);
    if raw.contains(&0) {
        return FFI_INVALID;
    }
    let path = Path::new(OsStr::from_bytes(raw));
    if !path.is_absolute() {
        return FFI_INVALID;
    }
    match ConsoleSession::connect(path, Duration::from_secs(5)) {
        Ok(s) => {
            *out = Box::into_raw(Box::new(s));
            0
        }
        Err(e) => code(&e),
    }
}
/// # Safety
/// Unique pointer returned by open; no concurrent calls or reuse after drop.
#[no_mangle]
pub unsafe extern "C" fn lyra_console_drop(s: *mut ConsoleSession) {
    if !s.is_null() {
        drop(Box::from_raw(s))
    }
}
#[no_mangle]
pub extern "C" fn lyra_console_close(s: &ConsoleSession) {
    s.close()
}
/// Bit 0 closed; locale results 1 ready/2 failed in bits 1..2.
#[no_mangle]
pub extern "C" fn lyra_console_state(s: &ConsoleSession) -> i32 {
    match s.state.0.lock() {
        Ok(v) => {
            i32::from(v.closed)
                | (match v.locale {
                    None => 0,
                    Some(LocaleResult::Ready) => 1,
                    Some(LocaleResult::Failed) => 2,
                } << 1)
        }
        Err(_) => FFI_IO,
    }
}
#[no_mangle]
pub extern "C" fn lyra_console_cursor(s: &ConsoleSession, out: &mut u64) -> i32 {
    match s.cursor() {
        Ok(n) => {
            *out = n;
            0
        }
        Err(e) => code(&e),
    }
}
fn copy_output(data: &[u8], out: *mut u8, cap: usize) -> i32 {
    if out.is_null() || cap > TAIL || data.len() > cap {
        return FFI_BUFFER;
    }
    if !data.is_empty() {
        unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), out, data.len()) }
    }
    data.len() as i32
}
/// # Safety
/// Output points to `cap` writable bytes. Metadata pointers are writable and
/// valid for the duration of this call. Session lifetime is owned by caller.
#[no_mangle]
pub unsafe extern "C" fn lyra_console_snapshot(
    s: &ConsoleSession,
    offset: u64,
    out: *mut u8,
    cap: usize,
    actual: &mut u64,
    cursor: &mut u64,
    lost: &mut u8,
    exit: &mut i32,
) -> i32 {
    match s.snapshot(offset) {
        Ok(data) => {
            let n = copy_output(&data.output, out, cap);
            if n >= 0 {
                *actual = data.start;
                *cursor = data.cursor;
                *lost = u8::from(data.lost);
                *exit = data.exit.unwrap_or(-1)
            }
            n
        }
        Err(e) => code(&e),
    }
}
/// # Safety
/// Output points to `cap` writable bytes; caller keeps the session alive.
#[no_mangle]
pub unsafe extern "C" fn lyra_console_tail(s: &ConsoleSession, out: *mut u8, cap: usize) -> i32 {
    match s.tail() {
        Ok(data) => copy_output(&data, out, cap),
        Err(e) => code(&e),
    }
}
/// # Safety
/// `input` points to `len` readable bytes. Session is live for this call.
#[no_mangle]
pub unsafe extern "C" fn lyra_console_send(
    s: &ConsoleSession,
    input: *const u8,
    len: usize,
    timeout_ms: u64,
) -> i32 {
    if input.is_null() || len > 8192 || timeout_ms > 3_600_000 {
        return FFI_INVALID;
    }
    let Ok(text) = std::str::from_utf8(std::slice::from_raw_parts(input, len)) else {
        return FFI_INVALID;
    };
    let deadline = if timeout_ms == 0 {
        None
    } else {
        Instant::now().checked_add(Duration::from_millis(timeout_ms))
    };
    status(s.send(text, deadline))
}
/// # Safety
/// Input is `len` readable bytes, nonce is exactly 16 readable ASCII bytes;
/// error buffer points to `cap` writable bytes. Caller owns all buffers.
#[no_mangle]
pub unsafe extern "C" fn lyra_console_transfer(
    s: &ConsoleSession,
    input: *const u8,
    len: usize,
    nonce: *const u8,
    start: &mut u64,
    error: *mut u8,
    cap: usize,
) -> i32 {
    if input.is_null()
        || nonce.is_null()
        || len > MAX_PAYLOAD
        || error.is_null()
        || cap == 0
        || cap > 1024
    {
        return FFI_INVALID;
    }
    *error = 0;
    let Ok(payload) = std::str::from_utf8(std::slice::from_raw_parts(input, len)) else {
        return FFI_INVALID;
    };
    let Ok(nonce) = std::str::from_utf8(std::slice::from_raw_parts(nonce, 16)) else {
        return FFI_INVALID;
    };
    match s.transfer_encoded(
        payload,
        nonce,
        Duration::from_secs(120),
        Duration::from_secs(15),
    ) {
        Ok(cursor) => {
            *start = cursor;
            0
        }
        Err(e) => {
            let msg = e.to_string();
            let bytes = msg.as_bytes();
            let n = bytes.len().min(cap - 1);
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), error, n);
            *error.add(n) = 0;
            code(&e)
        }
    }
}
/// # Safety
/// For mount acknowledgement kind, nonce and key point to 16 readable ASCII
/// bytes each; other kinds ignore these pointers. Output has `cap` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn lyra_console_wait(
    s: &ConsoleSession,
    kind: u8,
    after: u64,
    timeout_ms: u64,
    nonce: *const u8,
    key: *const u8,
    out: *mut u8,
    cap: usize,
) -> i32 {
    if timeout_ms == 0 || timeout_ms > 180_000 || out.is_null() || cap > 512 {
        return FFI_INVALID;
    }
    let marker = match kind {
        0 => Marker::ShellPrompt,
        1 => Marker::DevicesReady,
        2 => Marker::ForwardReady,
        3 => Marker::RegionStatus,
        4 => Marker::SshPin,
        5 => {
            if nonce.is_null() || key.is_null() {
                return FFI_INVALID;
            }
            let Ok(nonce) = std::str::from_utf8(std::slice::from_raw_parts(nonce, 16)) else {
                return FFI_INVALID;
            };
            let Ok(key) = std::str::from_utf8(std::slice::from_raw_parts(key, 16)) else {
                return FFI_INVALID;
            };
            Marker::MountAcknowledgement { token: nonce, key }
        }
        _ => return FFI_INVALID,
    };
    match s.wait(
        marker,
        after,
        Instant::now() + Duration::from_millis(timeout_ms),
    ) {
        Ok(MarkerResult::Found) => 0,
        Ok(MarkerResult::Region(value)) => copy_output(value.as_bytes(), out, cap),
        Ok(MarkerResult::SshPin(value)) => copy_output(value.as_bytes(), out, cap),
        Err(e) => code(&e),
    }
}
/// # Safety
/// Keys point to `count` consecutive 16-byte values and output to `count`
/// writable bytes. No retention. Session is live for every concurrent call.
#[no_mangle]
pub unsafe extern "C" fn lyra_console_observe(
    s: &ConsoleSession,
    keys: *const u8,
    count: usize,
    required: usize,
    monitor: u8,
    blocked: u8,
    out: *mut u8,
) -> i32 {
    if keys.is_null()
        || out.is_null()
        || count > 128
        || required > count
        || monitor > 1
        || blocked > 1
    {
        return FFI_INVALID;
    }
    let keys = std::slice::from_raw_parts(keys.cast::<[u8; 16]>(), count);
    let out = std::slice::from_raw_parts_mut(out, count);
    out.fill(0);
    match s.observe(&keys[..required], keys, monitor != 0, blocked != 0) {
        Ok(e) => e.write(keys, out),
        Err(e) => code(&e),
    }
}
#[no_mangle]
pub extern "C" fn lyra_console_wait_closed(s: &ConsoleSession, timeout_ms: u64) -> i32 {
    if timeout_ms > 180_000 {
        return FFI_INVALID;
    }
    match s.wait_closed(Duration::from_millis(timeout_ms)) {
        Ok(closed) => i32::from(closed),
        Err(error) => code(&error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        io::{BufRead, BufReader, Read},
        os::unix::{fs::DirBuilderExt, net::UnixListener},
        path::PathBuf,
        sync::atomic::{AtomicUsize, Ordering},
    };
    const NONCE: &str = "0011223344556677";
    fn until() -> Instant {
        Instant::now() + Duration::from_secs(3)
    }
    fn pair() -> (ConsoleSession, UnixStream) {
        let (host, peer) = UnixStream::pair().unwrap();
        (ConsoleSession::from_stream(host).unwrap(), peer)
    }
    fn wait_cursor(session: &ConsoleSession, target: u64) {
        let deadline = until();
        while session.cursor().unwrap() < target {
            assert!(
                Instant::now() < deadline,
                "reader did not receive expected output"
            );
            thread::sleep(Duration::from_millis(2));
        }
    }
    fn read_line(peer: &mut BufReader<UnixStream>) -> Vec<u8> {
        let mut line = Vec::new();
        assert!(peer.read_until(b'\r', &mut line).unwrap() > 0);
        assert_eq!(line.last(), Some(&b'\r'));
        line
    }
    fn no_line(peer: &mut BufReader<UnixStream>) {
        peer.get_ref()
            .set_read_timeout(Some(Duration::from_millis(70)))
            .unwrap();
        let mut b = Vec::new();
        let error = peer.read_until(b'\r', &mut b).unwrap_err();
        assert!(b.is_empty());
        assert!(matches!(
            error.kind(),
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
        ));
        peer.get_ref()
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
    }

    #[test]
    fn live_share_markers_must_be_complete_and_exact() {
        let add=Marker::LiveShareAcknowledgement{key:NONCE,removed:false};
        let remove=Marker::LiveShareAcknowledgement{key:NONCE,removed:true};
        assert_eq!(add.scan(b"noise\nLYRA_SHARE_OK_0011223344556677\r\n"),Some(MarkerResult::Found));
        assert_eq!(add.scan(b"LYRA_SHARE_OK_0011223344556677"),None);
        assert_eq!(add.scan(b"echo LYRA_SHARE_OK_0011223344556677\n"),None);
        assert_eq!(remove.scan(b"LYRA_SHARE_OK_0011223344556677\r\n"),None);
        assert_eq!(remove.scan(b"LYRA_SHARE_RETIRED_0011223344556677\n"),Some(MarkerResult::Found));
    }

    #[test]
    fn fixed_markers_never_accept_partial_or_wrong_tokens() {
        assert_eq!(
            Marker::ShellPrompt.scan(b"ubuntu@guest$ "),
            Some(MarkerResult::Found)
        );
        assert_eq!(Marker::ShellPrompt.scan(b"ubuntu@$ "), None);
        assert_eq!(Marker::ShellPrompt.scan(b"ubuntu@guest\r$ "), None);
        assert_eq!(Marker::RegionStatus.scan(b"LYRA_REGION_INSTALL"), None);
        assert_eq!(
            Marker::RegionStatus.scan(b"LYRA_REGION_INSTALLING\nLYRA_REGION_READY"),
            Some(MarkerResult::Region("INSTALLING"))
        );
        assert_eq!(Marker::SshPin.scan(b"LYRA_PIN ssh-ed25519 AAAA"), None);
        assert_eq!(
            Marker::SshPin.scan(b"LYRA_PIN ssh-ed25519 AAAA= fixture\r\n"),
            Some(MarkerResult::SshPin("ssh-ed25519 AAAA=".into()))
        );
        let marker = Marker::MountAcknowledgement {
            token: NONCE,
            key: "abcdefghijklmnop",
        };
        assert!(marker.validate().is_err());
        let marker = Marker::MountAcknowledgement {
            token: NONCE,
            key: "0123456789abcdef",
        };
        assert_eq!(
            marker.scan(b"LYRA_SHARE_OK_0123456789abcdef\nLYRA_MOUNT_BEGIN_0011223344556677\r\n"),
            None
        );
        assert_eq!(
            marker.scan(b"LYRA_MOUNT_BEGIN_0011223344556677x\r\nLYRA_SHARE_OK_0123456789abcdef"),
            None
        );
        assert_eq!(
            marker.scan(
                b"LYRA_MOUNT_BEGIN_0011223344556677\r\nnoise\r\nLYRA_SHARE_OK_0123456789abcdef"
            ),
            Some(MarkerResult::Found)
        );
        let ack = Marker::InputAcknowledgement {
            token: NONCE,
            count: 1,
        };
        assert_eq!(ack.scan(b"LYRA_INPUT_0011223344556677_10\r\n"), None);
        assert_eq!(ack.scan(b"LYRA_INPUT_0011223344556677_1"), None);
        assert_eq!(
            ack.scan(b"\x1b[?2004l\rLYRA_INPUT_0011223344556677_1\r"),
            Some(MarkerResult::Found)
        );
    }

    #[test]
    fn fragmented_log_cursor_rollover_locale_and_closed_exit() {
        let (console, mut peer) = pair();
        peer.write_all(b"LYRA_LOCALES_").unwrap();
        wait_cursor(&console, 13);
        assert_eq!(console.locale().unwrap(), None);
        assert_eq!(console.tail().unwrap(), b"LYRA_LOCALES_");
        let count = 1024 * 1024 + 31;
        let writer = thread::spawn(move || {
            peer.write_all(b"APPLIED\r\n").unwrap();
            peer.write_all(&vec![b'x'; count]).unwrap();
        });
        writer.join().unwrap();
        wait_cursor(&console, 13 + 9 + count as u64);
        let deadline = until();
        while !console.is_closed() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(console.locale().unwrap(), Some(LocaleResult::Ready));
        let snapshot = console.snapshot(0).unwrap();
        assert!(snapshot.lost);
        assert_eq!(snapshot.start, 53);
        assert_eq!(snapshot.cursor, 53 + TAIL as u64);
        assert_eq!(snapshot.output, vec![b'x'; TAIL]);
        let end = console.cursor().unwrap();
        let snapshot = console.snapshot(end).unwrap();
        assert_eq!(snapshot.exit, Some(0));
        assert!(snapshot.output.is_empty());
        assert!(console.snapshot(end + 1).is_err());
        console.close();
        console.close();
        assert!(console.reader.lock().unwrap().is_none());
        assert!(console.control.lock().unwrap().is_none());
        assert!(console.writer.lock().unwrap().is_none());
    }

    #[test]
    fn snapshot_and_send_exact_owner_bytes() {
        let (console, mut peer) = pair();
        peer.write_all(b"guest prompt").unwrap();
        wait_cursor(&console, 12);
        let data = console.snapshot(0).unwrap();
        assert_eq!(data.output, b"guest prompt");
        assert_eq!(data.cursor, 12);
        assert!(!data.lost);
        assert_eq!(data.exit, None);
        console.send("id\r", Some(until())).unwrap();
        let mut reply = [0; 3];
        peer.read_exact(&mut reply).unwrap();
        assert_eq!(&reply, b"id\r");
        assert!(console.send(&"🙂".repeat(2049), Some(until())).is_err());
        console.close();
        assert!(console.is_closed());
        assert!(console.send("id", None).is_err());
    }

    #[test]
    fn transfer_ignores_stale_ack_and_waits_for_exact_fresh_fragmented_batches() {
        let (console, mut peer) = pair();
        let stale = b"LYRA_INPUT_0011223344556677_0\r\nLYRA_INPUT_0011223344556677_4\r\n";
        peer.write_all(stale).unwrap();
        wait_cursor(&console, stale.len() as u64);
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let helper = thread::spawn(move || {
            let mut reader = BufReader::new(peer);
            let prefix = read_line(&mut reader);
            assert_eq!(
                String::from_utf8(prefix).unwrap(),
                format!("{RECEIVER_PREFIX} 5 {NONCE} | sh\r")
            );
            // Neither old nonce/count in history, wrong count in the new stream,
            // nor a matching marker without its terminating line boundary works.
            no_line(&mut reader);
            reader
                .get_mut()
                .write_all(
                    b"\x1b[?2004l\rLYRA_INPUT_0011223344556677_01\r\nLYRA_INPUT_0011223344556677_0",
                )
                .unwrap();
            no_line(&mut reader);
            reader.get_mut().write_all(b"\r").unwrap();
            for _ in 0..4 {
                let line = read_line(&mut reader);
                assert_eq!(line.len(), 801);
                assert!(line[..800].iter().all(|b| *b == b'A'));
            }
            // Previously echoed/stale ACK4 must not authorize the fifth chunk.
            no_line(&mut reader);
            reader
                .get_mut()
                .write_all(b"LYRA_INPUT_0011223344556677_40\r\nLYRA_INPUT_")
                .unwrap();
            no_line(&mut reader);
            reader.get_mut().write_all(b"0011223344556677_4\n").unwrap();
            assert_eq!(read_line(&mut reader), b"AAAA\r");
            reader
                .get_mut()
                .write_all(b"LYRA_INPUT_0011223344556677_5\r\n")
                .unwrap();
            // Keep the connection open until the caller can see the final ACK.
            reader
        });
        assert_eq!(
            console
                .transfer_encoded(
                    &"A".repeat(3204),
                    NONCE,
                    Duration::from_secs(3),
                    Duration::from_secs(1)
                )
                .unwrap(),
            stale.len() as u64
        );
        drop(helper.join().unwrap());
        console.close();
    }

    #[test]
    fn large_payload_is_streamed_in_fixed_acknowledged_groups() {
        let (console, peer) = pair();
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        // An incompressible production mount service can exceed the old
        // terminal argv ceiling. The receiver command stays constant-size.
        let payload = "A".repeat(180_004);
        let count = payload.len().div_ceil(CHUNK);
        let expected = payload.clone();
        let helper = thread::spawn(move || {
            let mut reader = BufReader::new(peer);
            let cmd = read_line(&mut reader);
            assert!(cmd.len() < 2048);
            assert_eq!(
                String::from_utf8(cmd).unwrap(),
                format!("{RECEIVER_PREFIX} {count} {NONCE} | sh\r")
            );
            reader
                .get_mut()
                .write_all(format!("LYRA_INPUT_{NONCE}_0\r\n").as_bytes())
                .unwrap();
            let mut data = Vec::new();
            for i in 1..=count {
                let mut line = read_line(&mut reader);
                line.pop();
                assert!(!line.is_empty() && line.len() <= CHUNK);
                data.extend_from_slice(&line);
                if i.is_multiple_of(BATCH) || i == count {
                    reader
                        .get_mut()
                        .write_all(format!("LYRA_INPUT_{NONCE}_{i}\r\n").as_bytes())
                        .unwrap();
                }
            }
            assert_eq!(data, expected.as_bytes());
            reader
        });
        assert_eq!(
            console
                .transfer_encoded(
                    &payload,
                    NONCE,
                    Duration::from_secs(5),
                    Duration::from_secs(1)
                )
                .unwrap(),
            0
        );
        drop(helper.join().unwrap());
        console.close();
    }

    #[test]
    fn invalid_payload_and_expired_ack_never_retry_or_send_chunks() {
        let (console, mut peer) = pair();
        peer.set_read_timeout(Some(Duration::from_millis(30)))
            .unwrap();
        let mut b = [0; 1];
        for value in ["", "ABC", "AB=C", "A;sh", "===="] {
            assert_eq!(
                console
                    .transfer_encoded(value, NONCE, Duration::from_secs(1), Duration::from_secs(1))
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidInput
            )
        }
        assert_eq!(
            console
                .transfer_encoded(
                    "AAAA",
                    "'; injected",
                    Duration::from_secs(1),
                    Duration::from_secs(1)
                )
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert!(peer.read(&mut b).is_err());
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let helper = thread::spawn(move || {
            let mut reader = BufReader::new(peer);
            let cmd = read_line(&mut reader);
            assert!(String::from_utf8(cmd)
                .unwrap()
                .ends_with(" 1 0011223344556677 | sh\r"));
            no_line(&mut reader);
            no_line(&mut reader);
            reader
        });
        let error = console
            .transfer_encoded(
                "AAAA",
                NONCE,
                Duration::from_secs(1),
                Duration::from_millis(45),
            )
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(error.to_string().contains("ACK 0"));
        assert!(!error.to_string().contains(NONCE));
        drop(helper.join().unwrap());
        console.close();
    }

    #[test]
    fn wait_scopes_real_fragmented_markers_and_wakes_on_disconnect() {
        let (console, mut peer) = pair();
        peer.write_all(b"LYRA_DEVICES_READY\r\n").unwrap();
        wait_cursor(&console, 20);
        let after = console.cursor().unwrap();
        assert_eq!(
            console
                .wait(
                    Marker::DevicesReady,
                    after,
                    Instant::now() + Duration::from_millis(25)
                )
                .unwrap_err()
                .kind(),
            io::ErrorKind::TimedOut
        );
        let sender = thread::spawn(move || {
            peer.write_all(b"LYRA_DEV").unwrap();
            thread::sleep(Duration::from_millis(20));
            peer.write_all(b"ICES_READY\r\n").unwrap();
            peer
        });
        assert_eq!(
            console.wait(Marker::DevicesReady, after, until()).unwrap(),
            MarkerResult::Found
        );
        drop(sender.join().unwrap());
        assert_eq!(
            console
                .wait(Marker::ForwardReady, console.cursor().unwrap(), until())
                .unwrap_err()
                .kind(),
            io::ErrorKind::BrokenPipe
        );
        console.close();
        assert!(console.reader.lock().unwrap().is_none());
    }

    #[test]
    fn evidence_persists_across_tail_rollover_but_not_failed_or_blocked_mounts() {
        let (console, mut peer) = pair();
        let a = *b"aaaaaaaaaaaaaaaa";
        let b = *b"bbbbbbbbbbbbbbbb";
        let first =
            b"LYRA_PREVIEW_READY\nLYRA_SHARE_OK_aaaaaaaaaaaaaaaa\nLYRA_SHARE_OK_bbbbbbbbbbbbbbbb\n";
        peer.write_all(first).unwrap();
        wait_cursor(&console, first.len() as u64);
        assert_eq!(
            console.observe(&[a], &[a, b], true, false).unwrap(),
            Evidence {
                ready: true,
                failed: false,
                acknowledged: vec![a, b]
            }
        );
        peer.write_all(&vec![b'x'; TAIL + 5]).unwrap();
        wait_cursor(&console, first.len() as u64 + TAIL as u64 + 5);
        assert_eq!(
            console.observe(&[a], &[a, b], true, false).unwrap(),
            Evidence {
                ready: true,
                failed: false,
                acknowledged: vec![a, b]
            }
        );
        let failed = b"LYRA_SHARE_FAILED\n";
        let end = console.cursor().unwrap();
        peer.write_all(failed).unwrap();
        wait_cursor(&console, end + failed.len() as u64);
        assert_eq!(
            console.observe(&[a], &[a, b], true, false).unwrap(),
            Evidence {
                ready: true,
                failed: true,
                acknowledged: vec![]
            }
        );
        let ack = b"LYRA_SHARE_OK_aaaaaaaaaaaaaaaa\n";
        let end = console.cursor().unwrap();
        peer.write_all(ack).unwrap();
        wait_cursor(&console, end + ack.len() as u64);
        assert_eq!(
            console.observe(&[a], &[a, b], true, true).unwrap(),
            Evidence {
                ready: true,
                failed: false,
                acknowledged: vec![]
            }
        );
        console.close();
        assert_eq!(
            console.observe(&[a], &[a, b], true, false).unwrap(),
            Evidence {
                ready: false,
                failed: false,
                acknowledged: vec![]
            }
        );
    }

    #[test]
    fn read_ready_stale_and_shutdown_race_stay_nonblocking_without_socket_flag_change() {
        let (host, mut peer) = UnixStream::pair().unwrap();
        let flags = unsafe { libc::fcntl(host.as_raw_fd(), libc::F_GETFL) };
        assert!(flags >= 0 && flags & libc::O_NONBLOCK == 0);
        peer.write_all(b"x").unwrap();
        let terminal = poll_read(&host).unwrap().unwrap();
        assert!(!terminal);
        let mut bytes = [0u8; 8];
        assert_eq!(recv_ready(&host, &mut bytes, terminal).unwrap(), 1);
        assert_eq!(bytes[0], b'x');
        // Model the stale readiness window: previous poll indicated a byte,
        // now it has been drained and the peer remains open.
        let (send, receive) = std::sync::mpsc::channel();
        let worker = thread::spawn(move || {
            let error = recv_ready(&host, &mut bytes, terminal).unwrap_err();
            let current = unsafe { libc::fcntl(host.as_raw_fd(), libc::F_GETFL) };
            send.send((error.kind(), current, host)).unwrap();
        });
        let result = receive.recv_timeout(Duration::from_secs(2));
        if result.is_err() {
            drop(peer);
            worker.join().ok();
            panic!("stale readiness blocked");
        }
        let (kind, current, host) = result.unwrap();
        worker.join().unwrap();
        assert_eq!(kind, io::ErrorKind::WouldBlock);
        assert_eq!(flags, current);
        peer.write_all(b"y").unwrap();
        let terminal = poll_read(&host).unwrap().unwrap();
        host.shutdown(Shutdown::Both).unwrap();
        // Close exactly after poll, before recv. The old peer is still
        // alive, but the per-call nonblocking read cannot hang.
        let result = recv_ready(&host, &mut [0u8; 8], terminal);
        assert!(result.is_err() || result.is_ok_and(|n| n <= 1));
    }

    #[test]
    fn repeated_parallel_immediate_close_retains_peer_open() {
        let (send, receive) = std::sync::mpsc::channel();
        let mut workers = Vec::new();
        for _ in 0..4 {
            let send = send.clone();
            workers.push(thread::spawn(move || {
                for _ in 0..40 {
                    let (session, peer) = pair();
                    session.close();
                    assert!(session.is_closed());
                    drop(peer);
                }
                send.send(()).unwrap();
            }));
        }
        for _ in 0..4 {
            receive
                .recv_timeout(Duration::from_secs(8))
                .expect("reader close must finish even while peer remains open");
        }
        for worker in workers {
            worker.join().unwrap();
        }
    }

    #[test]
    fn connect_retries_and_times_out_without_unrelated_resources() {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let directory = PathBuf::from(format!(
            "/tmp/lyra-console-fixture-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(directory.clone());
        let path = directory.join("serial.sock");
        let delayed = path.clone();
        let helper = thread::spawn(move || {
            thread::sleep(Duration::from_millis(80));
            let listener = UnixListener::bind(delayed).unwrap();
            let (peer, _) = listener.accept().unwrap();
            peer
        });
        let console = ConsoleSession::connect(&path, Duration::from_secs(2)).unwrap();
        let peer = helper.join().unwrap();
        console.close();
        drop(peer);
        // Unix socket path still exists but listener was reaped.
        assert_eq!(
            ConsoleSession::connect(&path, Duration::from_millis(60))
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::TimedOut
        );
        assert_eq!(
            ConsoleSession::connect(&directory.join("missing"), Duration::from_millis(60))
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::TimedOut
        );
    }

    #[test]
    fn blocked_writer_has_deadline_and_close_wakes_pending_writer() {
        let (console, _peer) = pair();
        let deadline = Instant::now() + Duration::from_millis(80);
        let data = "x".repeat(2048);
        loop {
            match console.send(&data, Some(deadline)) {
                Ok(()) => continue,
                Err(e) => {
                    assert_eq!(e.kind(), io::ErrorKind::TimedOut);
                    break;
                }
            }
        }
        let console = Arc::new(console);
        let writer = console.clone();
        let join = thread::spawn(move || writer.send(&data, None));
        thread::sleep(Duration::from_millis(30));
        console.close();
        assert!(join.join().unwrap().is_err());
        assert!(console.reader.lock().unwrap().is_none());
    }
}
