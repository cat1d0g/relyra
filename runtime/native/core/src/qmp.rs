//! Own the real QEMU child and its bounded private QMP pipes. Direct CLI and
//! standalone callers share a synchronous protocol, separate from the owner registry.
use std::{
    collections::VecDeque,
    ffi::{c_char, CStr, OsString},
    io::{self, BufRead, BufReader, Read, Write},
    process::{Child, ChildStdin, Command, ExitStatus, Stdio},
    slice,
    sync::{Arc, Condvar, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
#[cfg(unix)]
use std::{ffi::OsStr, os::unix::ffi::OsStrExt, os::unix::process::ExitStatusExt};

const LINE_LIMIT: usize = 1024 * 1024;
const QUEUE_LIMIT: usize = 8 * LINE_LIMIT;
const COUNT_LIMIT: usize = 4096;

#[derive(Default)]
struct Queue {
    lines: VecDeque<Vec<u8>>,
    bytes: usize,
    closed: bool,
}
type Shared = (Mutex<Queue>, Condvar);

struct NativeChild {
    child: Mutex<Option<Child>>,
    state: Arc<Shared>,
    input: Mutex<Option<ChildStdin>>,
    reader: Mutex<Option<JoinHandle<()>>>,
    received: Mutex<Vec<u8>>,
    #[cfg(feature = "host-share")]
    ticket: Mutex<u64>,
}

fn code(status: ExitStatus) -> i64 {
    #[cfg(unix)]
    {
        status
            .code()
            .map(i64::from)
            .unwrap_or_else(|| -i64::from(status.signal().unwrap_or(1)))
    }
    #[cfg(windows)]
    {
        i64::from(status.code().unwrap_or(1) as u32)
    }
    #[cfg(not(any(unix, windows)))]
    {
        i64::from(status.code().unwrap_or(1))
    }
}
fn errno(error: io::Error) -> i32 {
    error.raw_os_error().unwrap_or(5)
}
fn invalid() -> io::Error {
    io::ErrorKind::InvalidInput.into()
}

impl NativeChild {
    fn start(args: Vec<OsString>) -> io::Result<(Self, u32)> {
        let (program, arguments) = args.split_first().ok_or_else(invalid)?;
        let mut child = Command::new(program)
            .args(arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let pid = child.id();
        let pipes = child.stdin.take().zip(child.stdout.take());
        let Some((input, output)) = pipes else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::other("QMP pipes unavailable"));
        };
        let state: Arc<Shared> = Arc::default();
        let worker = state.clone();
        let reader = match thread::Builder::new()
            .name("qmp-reader".into())
            .spawn(move || read_lines(output, &worker))
        {
            Ok(reader) => reader,
            Err(error) => {
                drop(input);
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
        };
        Ok((
            Self {
                child: Mutex::new(Some(child)),
                state,
                input: Mutex::new(Some(input)),
                reader: Mutex::new(Some(reader)),
                received: Mutex::new(Vec::new()),
                #[cfg(feature = "host-share")]
                ticket: Mutex::new(0),
            },
            pid,
        ))
    }
    fn poll(&self) -> io::Result<Option<i64>> {
        let mut owner = self.child.lock().unwrap();
        let child = owner.as_mut().ok_or_else(invalid)?;
        Ok(child.try_wait()?.map(code))
    }
    fn wait(&self, millis: i64) -> io::Result<Option<i64>> {
        let now = Instant::now();
        let until = if millis < 0 {
            None
        } else {
            now.checked_add(Duration::from_millis(millis as u64))
        };
        let mut cadence = Duration::from_micros(500);
        loop {
            if let Some(result) = self.poll()? {
                return Ok(Some(result));
            }
            let delay = until.map_or(cadence, |until| {
                until.saturating_duration_since(Instant::now()).min(cadence)
            });
            if delay.is_zero() {
                return Ok(None);
            }
            // Do not hold the child lock while waiting: other callers may
            // inspect or terminate this exact owned child.
            thread::sleep(delay);
            cadence = (cadence * 2).min(Duration::from_millis(10));
        }
    }
    fn signal(&self, force: bool) -> io::Result<()> {
        let mut owner = self.child.lock().unwrap();
        let child = owner.as_mut().ok_or_else(invalid)?;
        if child.try_wait()?.is_some() {
            return Ok(());
        }
        #[cfg(unix)]
        if !force {
            extern "C" {
                fn kill(pid: i32, signal: i32) -> i32;
            }
            let pid = i32::try_from(child.id()).map_err(|_| invalid())?;
            // The unreaped Child remains exclusively held: its PID cannot
            // be recycled between this check and the graceful SIGTERM.
            if unsafe { kill(pid, 15) } < 0 {
                let error = io::Error::last_os_error();
                if error.raw_os_error() != Some(3) {
                    return Err(error);
                } // ESRCH
            }
            return Ok(());
        }
        #[cfg(not(unix))]
        let _ = force;
        child.kill()
    }
    fn send(&self, data: &[u8]) -> io::Result<()> {
        if data.is_empty() || data.len() > LINE_LIMIT {
            return Err(invalid());
        }
        let mut pipe = self.input.lock().unwrap();
        pipe.as_mut().ok_or_else(invalid)?.write_all(data)
    }
    fn close(&self) {
        let (lock, wake) = &*self.state;
        {
            let mut queue = lock.lock().unwrap();
            queue.closed = true;
            queue.lines.clear();
            queue.bytes = 0;
            wake.notify_all();
        }
        self.input.lock().unwrap().take();
        if let Some(reader) = self.reader.lock().unwrap().take() {
            // Never hang on a descendant which inherited stdout. Normal
            // QEMU exits close the only writer and the reader ends on EOF.
            if reader.is_finished() {
                let _ = reader.join();
            }
        }
    }
    fn abort(&self) -> io::Result<()> {
        self.signal(false)?;
        if self.wait(3000)?.is_none() {
            self.signal(true)?;
            self.wait(-1)?;
        }
        self.close();
        Ok(())
    }
}
impl Drop for NativeChild {
    fn drop(&mut self) {
        self.close();
        // Like dropping Popen, dropping a reference is not permission to
        // kill a VM. Explicit shutdown/abort owns termination. Reap an
        // orphan once it naturally exits, without touching unrelated PIDs.
        if let Some(mut child) = self.child.get_mut().unwrap().take() {
            if child.try_wait().ok().flatten().is_none() {
                let _ = thread::Builder::new()
                    .name("qmp-reap".into())
                    .spawn(move || {
                        let _ = child.wait();
                    });
            }
        }
    }
}

fn read_lines(output: impl io::Read, state: &Shared) {
    let (lock, wake) = state;
    let mut reader = BufReader::new(output);
    loop {
        // read_until itself is unbounded; Take prevents a corrupt producer
        // from allocating arbitrarily much before its next newline.
        let mut line = Vec::new();
        let result = reader
            .by_ref()
            .take((LINE_LIMIT + 1) as u64)
            .read_until(b'\n', &mut line);
        let mut state = lock.lock().unwrap();
        if state.closed
            || !matches!(result, Ok(n) if n > 0)
            || line.len() > LINE_LIMIT
            || state.lines.len() >= COUNT_LIMIT
            || state.bytes + line.len() > QUEUE_LIMIT
        {
            state.closed = true;
            wake.notify_all();
            return;
        }
        state.bytes += line.len();
        state.lines.push_back(line);
        wake.notify_one();
    }
}

fn argument(value: &CStr) -> io::Result<OsString> {
    #[cfg(unix)]
    {
        Ok(OsStr::from_bytes(value.to_bytes()).to_owned())
    }
    #[cfg(not(unix))]
    {
        value.to_str().map(OsString::from).map_err(|_| invalid())
    }
}

#[no_mangle]
unsafe extern "C" fn lyra_qmp_child_new(
    argv: *const *const c_char,
    count: usize,
    pid: &mut u32,
    error: &mut i32,
) -> *mut NativeChild {
    *pid = 0;
    *error = 0;
    let result = (|| -> io::Result<(NativeChild, u32)> {
        if argv.is_null() || count == 0 || count > 16384 {
            return Err(invalid());
        }
        let mut args = Vec::with_capacity(count);
        for &arg in slice::from_raw_parts(argv, count) {
            if arg.is_null() {
                return Err(invalid());
            }
            args.push(argument(CStr::from_ptr(arg))?);
        }
        NativeChild::start(args)
    })();
    match result {
        Ok((child, id)) => {
            *pid = id;
            Box::into_raw(Box::new(child))
        }
        Err(e) => {
            *error = errno(e);
            std::ptr::null_mut()
        }
    }
}
#[no_mangle]
unsafe extern "C" fn lyra_qmp_child_drop(child: *mut NativeChild) {
    drop(Box::from_raw(child))
}
#[no_mangle]
extern "C" fn lyra_qmp_child_close(child: &NativeChild) {
    child.close()
}
#[no_mangle]
extern "C" fn lyra_qmp_child_abort(child: &NativeChild) -> i32 {
    child.abort().map_or_else(|e| -errno(e), |()| 0)
}
#[no_mangle]
extern "C" fn lyra_qmp_child_signal(child: &NativeChild, force: u8) -> i32 {
    child.signal(force != 0).map_or_else(|e| -errno(e), |()| 0)
}

fn status(result: io::Result<Option<i64>>, out: &mut i64) -> i32 {
    match result {
        Ok(Some(code)) => {
            *out = code;
            1
        }
        Ok(None) => 0,
        Err(e) => -errno(e),
    }
}
#[no_mangle]
extern "C" fn lyra_qmp_child_poll(child: &NativeChild, out: &mut i64) -> i32 {
    status(child.poll(), out)
}
#[no_mangle]
extern "C" fn lyra_qmp_child_wait(child: &NativeChild, millis: i64, out: &mut i64) -> i32 {
    status(child.wait(millis), out)
}

#[no_mangle]
unsafe extern "C" fn lyra_qmp_child_send(child: &NativeChild, data: *const u8, len: usize) -> i32 {
    if len == 0 || len > LINE_LIMIT || data.is_null() {
        return -1;
    }
    child
        .send(slice::from_raw_parts(data, len))
        .map_or(-1, |()| 0)
}

fn next_line(state: &Shared, timeout: Duration) -> Result<Vec<u8>, i32> {
    let (lock, wake) = state;
    let mut state = lock.lock().unwrap();
    let until = Instant::now() + timeout;
    loop {
        if let Some(line) = state.lines.pop_front() {
            state.bytes -= line.len();
            return Ok(line);
        }
        if state.closed {
            return Err(-1);
        }
        let remaining = until.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(-2);
        }
        (state, _) = wake.wait_timeout(state, remaining).unwrap();
    }
}

/// Direct Rust API for the standalone host. No ABI pointer or Python pipe
/// owner is involved. Callers must explicitly stop/abort the owned child.
pub struct QmpChild(NativeChild);
impl QmpChild {
    pub fn start(args: Vec<OsString>) -> io::Result<Self> {
        NativeChild::start(args).map(|(child, _)| Self(child))
    }
    pub fn pid(&self) -> u32 {
        self.0
            .child
            .lock()
            .unwrap()
            .as_ref()
            .expect("owned child")
            .id()
    }
    pub fn poll(&self) -> io::Result<Option<i64>> {
        self.0.poll()
    }
    pub fn send(&self, data: &[u8]) -> io::Result<()> {
        self.0.send(data)
    }
    pub fn next(&self, timeout: Duration) -> io::Result<Vec<u8>> {
        next_line(&self.0.state, timeout).map_err(|code| {
            io::Error::from(if code == -2 {
                io::ErrorKind::TimedOut
            } else {
                io::ErrorKind::UnexpectedEof
            })
        })
    }
    /// Small control messages must not block the common state RPC thread.
    #[cfg(all(unix, feature = "host-share"))]
    pub fn send_control(&self, data: &[u8]) -> io::Result<()> {
        use std::os::fd::AsRawFd;
        if data.is_empty() || data.len() > 512 {
            return Err(invalid());
        }
        let mut input = self.0.input.lock().unwrap();
        let pipe = input.as_mut().ok_or_else(invalid)?;
        let fd = pipe.as_raw_fd();
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            return Err(io::Error::last_os_error());
        }
        // POSIX PIPE_BUF >= 512: nonblocking writes are all-or-nothing.
        match pipe.write(data) {
            Ok(n) if n == data.len() => Ok(()),
            Ok(_) => Err(io::ErrorKind::WriteZero.into()),
            Err(e) => Err(e),
        }
    }
    #[cfg(not(all(unix, feature = "host-share")))]
    pub fn send_control(&self, _: &[u8]) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    pub fn signal(&self, force: bool) -> io::Result<()> {
        self.0.signal(force)
    }
    pub fn abort_bounded(&self) -> io::Result<()> {
        self.0.signal(false)?;
        if self.0.wait(3000)?.is_none() {
            self.0.signal(true)?;
            if self.0.wait(5000)?.is_none() {
                return Err(io::Error::from(io::ErrorKind::TimedOut));
            }
        }
        self.0.close();
        Ok(())
    }
    pub fn abort(&self) -> io::Result<()> {
        self.0.abort()
    }
}

// The host copies this owned line before another transport read. Process
// wait/poll/signal do not touch the retained response allocation.
#[no_mangle]
extern "C" fn lyra_qmp_child_next(child: &NativeChild, millis: u32, result: &mut *const u8) -> i32 {
    match next_line(&child.state, Duration::from_millis(millis.into())) {
        Ok(line) => {
            let mut retained = child.received.lock().unwrap();
            *retained = line;
            *result = retained.as_ptr();
            retained.len() as i32
        }
        Err(code) => code,
    }
}
#[cfg(feature = "host-share")]
mod protocol {
    use super::*;
    use serde_json::{json, Value};

    const CLOSED: &str = "QMP closed";
    const TIMEOUT: &str = "QMP timeout";
    const DEFAULT: Duration = Duration::from_secs(10);

    impl NativeChild {
        fn message(&self, end: Instant) -> Result<Value, String> {
            let remaining = end.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(TIMEOUT.into());
            }
            let line = next_line(&self.state, remaining).map_err(|code| {
                if code == -2 {
                    TIMEOUT
                } else {
                    CLOSED
                }
            })?;
            let raw = line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&line);
            match crate::strict_json::parse_utf8(raw) {
                Ok(value) if value.is_object() => Ok(value),
                _ => {
                    self.close();
                    Err(CLOSED.into())
                }
            }
        }

        // Hold one ticket across send and all events. Abort remains independent.
        fn exchange(
            &self,
            command: Option<&str>,
            arguments: Option<Value>,
            timeout: Duration,
        ) -> Result<Value, String> {
            let mut id = self.ticket.lock().map_err(|_| CLOSED)?;
            let op = if let Some(op) = command {
                op
            } else {
                if *id != 0 || self.message(Instant::now() + DEFAULT)?.get("QMP").is_none() {
                    return Err("QMP greeting missing".into());
                }
                "qmp_capabilities"
            };
            *id = id.checked_add(1).ok_or(CLOSED)?;
            let mut request = json!({"execute":op, "id":*id});
            if let Some(args) = arguments {
                request["arguments"] = args;
            }
            let mut wire = serde_json::to_vec(&request).map_err(|_| CLOSED)?;
            wire.push(b'\n');
            self.send(&wire).map_err(|_| CLOSED)?;
            let end = Instant::now() + timeout;
            loop {
                let mut reply = self.message(end)?;
                if reply.get("event").is_some() {
                    continue;
                }
                if reply.get("id").and_then(Value::as_u64) != Some(*id) {
                    return Err("Unexpected QMP response".into());
                }
                if let Some(error) = reply.get("error") {
                    return Err(error.to_string());
                }
                return reply
                    .get_mut("return")
                    .map(Value::take)
                    .ok_or_else(|| "QMP request failed".into());
            }
        }

        fn direct(&self, op: u8, payload: &[u8], millis: u32) -> Result<Value, String> {
            match op {
                0 => self.exchange(None, None, DEFAULT),
                1 => {
                    let (command, args): (String, Option<Value>) =
                        serde_json::from_slice(payload).map_err(|_| "Invalid QMP request")?;
                    self.exchange(Some(&command), args, Duration::from_millis(millis.into()))
                }
                2 => {
                    if self.poll().map_err(|_| CLOSED)?.is_none() {
                        self.exchange(Some("system_powerdown"), None, DEFAULT)?;
                        if self.wait(millis.into()).map_err(|_| CLOSED)?.is_none() {
                            return Err("Guest did not shut down; VM remains running".into());
                        }
                    }
                    self.close();
                    Ok(Value::Null)
                }
                3 => {
                    if self.poll().map_err(|_| CLOSED)?.is_some() {
                        return Ok(json!("Stopped"));
                    }
                    let reply = self.exchange(Some("query-status"), None, DEFAULT)?;
                    let status = reply
                        .get("status")
                        .and_then(Value::as_str)
                        .ok_or("QMP status missing")?;
                    Ok(json!(status))
                }
                _ => Err("Invalid QMP operation".into()),
            }
        }
    }

    impl QmpChild {
        pub fn smoke_status(&self) -> Result<String, &'static str> {
            self.0
                .direct(0, &[], 0)
                .map_err(|_| "QMP handshake failed")?;
            let status = self.0.direct(3, &[], 0).map_err(|_| "QMP request failed")?;
            match status.as_str() {
                Some(s @ ("prelaunch" | "paused")) => Ok(s.into()),
                _ => Err("Unexpected paused VM status"),
            }
        }
    }

    // Same retained-output contract as child_next. The caller serializes
    // both methods through copying the reply; abort never touches received.
    #[no_mangle]
    unsafe extern "C" fn lyra_qmp_direct(
        child: &NativeChild,
        op: u8,
        data: *const u8,
        len: usize,
        millis: u32,
        result: &mut *const u8,
    ) -> i32 {
        if data.is_null() || len > LINE_LIMIT {
            return -1;
        }
        let reply = child.direct(op, unsafe { slice::from_raw_parts(data, len) }, millis);
        let mut retained = child.received.lock().unwrap();
        let Ok(bytes) = serde_json::to_vec(&reply) else {
            return -1;
        };
        *retained = bytes;
        *result = retained.as_ptr();
        retained.len() as i32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_queue_and_eof() {
        let state = Shared::default();
        read_lines(b"a\r\nb\n".as_slice(), &state);
        assert_eq!(next_line(&state, Duration::ZERO), Ok(b"a\r\n".to_vec()));
        assert_eq!(next_line(&state, Duration::ZERO), Ok(b"b\n".to_vec()));
        assert_eq!(next_line(&state, Duration::ZERO), Err(-1));
        assert_eq!(
            next_line(&Shared::default(), Duration::from_millis(1)),
            Err(-2)
        );
        let state = Shared::default();
        read_lines(vec![b'x'; LINE_LIMIT + 1].as_slice(), &state);
        assert_eq!(next_line(&state, Duration::ZERO), Err(-1));
        let state = Shared::default();
        let payload = b"x\n".repeat(COUNT_LIMIT + 1);
        read_lines(payload.as_slice(), &state);
        for _ in 0..COUNT_LIMIT {
            assert_eq!(next_line(&state, Duration::ZERO), Ok(b"x\n".to_vec()));
        }
        assert_eq!(next_line(&state, Duration::ZERO), Err(-1));
    }
}
