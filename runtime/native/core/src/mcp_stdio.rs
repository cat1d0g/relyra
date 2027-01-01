//! Private stdio exchange over pipes opened by the existing authorized,
//! sandboxed MCP launch. No command, child creation or permission operation.
use crate::mcp_json::{Json, MAX_WIRE};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::ptr;
use std::time::{Duration, Instant};

#[repr(i32)]
#[derive(Debug)]
enum Failure {
    Invalid = -1,
    ResponseLarge = -2,
    Timeout = -3,
    Closed = -4,
    Mismatch = -5,
    Flood = -6,
    RequestLarge = -7,
}
type Result<T> = std::result::Result<T, Failure>;

pub(crate) fn pipe(fd: RawFd, access: i32) -> io::Result<File> {
    let owned = unsafe {
        let n = libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0);
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        OwnedFd::from_raw_fd(n)
    };
    let fd = owned.as_raw_fd();
    let mut st = std::mem::MaybeUninit::<libc::stat>::uninit();
    if unsafe { libc::fstat(fd, st.as_mut_ptr()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    let st = unsafe { st.assume_init() };
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if st.st_mode & libc::S_IFMT != libc::S_IFIFO || flags < 0 || flags & libc::O_ACCMODE != access
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not an MCP pipe",
        ));
    }
    if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(File::from(owned))
}

struct Transport {
    input: File,
    output: File,
    buffer: Vec<u8>,
    deadline: Instant,
    failed: bool,
}
impl Transport {
    fn new(input: RawFd, output: RawFd, remaining_ms: u32) -> io::Result<Self> {
        let deadline = Instant::now() + Duration::from_millis(u64::from(remaining_ms.min(25000)));
        Ok(Self {
            input: pipe(input, libc::O_WRONLY)?,
            output: pipe(output, libc::O_RDONLY)?,
            buffer: Vec::new(),
            deadline,
            failed: false,
        })
    }
    fn ready(fd: RawFd, event: i16, deadline: Instant) -> Result<()> {
        loop {
            let left = deadline
                .checked_duration_since(Instant::now())
                .ok_or(Failure::Timeout)?;
            if left.is_zero() {
                return Err(Failure::Timeout);
            }
            let mut item = libc::pollfd {
                fd,
                events: event,
                revents: 0,
            };
            let ms = left.as_millis().max(1).min(i32::MAX as u128) as i32;
            let n = unsafe { libc::poll(&mut item, 1, ms) };
            if n == 0 {
                continue;
            }
            if n < 0 {
                if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(Failure::Closed);
            }
            if item.revents & (event | libc::POLLHUP | libc::POLLERR) == 0 {
                return Err(Failure::Closed);
            }
            return Ok(());
        }
    }
    fn send(&mut self, raw: &[u8]) -> Result<()> {
        if raw.len() >= MAX_WIRE {
            return Err(Failure::RequestLarge);
        }
        let mut wire = Vec::with_capacity(raw.len() + 1);
        wire.extend(raw);
        wire.push(b'\n');
        let mut rest = wire.as_slice();
        while !rest.is_empty() {
            Self::ready(self.input.as_raw_fd(), libc::POLLOUT, self.deadline)?;
            match self.input.write(rest) {
                Ok(0) => return Err(Failure::Closed),
                Ok(n) => rest = &rest[n..],
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                    ) =>
                {
                    continue
                }
                Err(_) => return Err(Failure::Closed),
            }
        }
        Ok(())
    }
    fn receive(&mut self) -> Result<Vec<u8>> {
        loop {
            if let Some(end) = self.buffer.iter().position(|&b| b == b'\n') {
                if end > MAX_WIRE {
                    return Err(Failure::ResponseLarge);
                }
                let rest = self.buffer.split_off(end + 1);
                let mut line = std::mem::replace(&mut self.buffer, rest);
                line.pop();
                return Ok(line);
            }
            if self.buffer.len() > MAX_WIRE {
                return Err(Failure::ResponseLarge);
            }
            Self::ready(self.output.as_raw_fd(), libc::POLLIN, self.deadline)?;
            let mut buf = [0; 16384];
            match self.output.read(&mut buf) {
                Ok(0) => return Err(Failure::Closed),
                Ok(n) => self.buffer.extend_from_slice(&buf[..n]),
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                    ) =>
                {
                    continue
                }
                Err(_) => return Err(Failure::Closed),
            }
        }
    }
    fn request(&mut self, wire: &[u8]) -> Result<Option<Vec<u8>>> {
        if self.failed {
            return Err(Failure::Closed);
        }
        let result = self.exchange(wire);
        if result.is_err() {
            self.failed = true;
        }
        result
    }
    fn exchange(&mut self, wire: &[u8]) -> Result<Option<Vec<u8>>> {
        if wire.len() >= MAX_WIRE {
            return Err(Failure::RequestLarge);
        }
        let request = Json::parse(wire).map_err(|_| Failure::Invalid)?;
        if request.as_object().is_none() {
            return Err(Failure::Invalid);
        }
        self.send(wire)?;
        let Some(id) = request.get("id") else {
            return Ok(None);
        };
        for _ in 0..128 {
            let frame = self.receive()?;
            let reply = Json::parse(&frame).map_err(|_| Failure::Invalid)?;
            if reply.as_object().is_none() {
                return Err(Failure::Invalid);
            }
            if let Some(method) = reply.get("method") {
                if let Some(their_id) = reply.get("id") {
                    let value = if method.as_str() == Some("ping") {
                        Json::object([
                            ("jsonrpc", Json::string("2.0")),
                            ("id", their_id.clone()),
                            ("result", Json::empty()),
                        ])
                    } else {
                        Json::object([
                            ("jsonrpc", Json::string("2.0")),
                            ("id", their_id.clone()),
                            (
                                "error",
                                Json::object([
                                    ("code", Json::integer(-32601)),
                                    ("message", Json::string("Unsupported client operation")),
                                ]),
                            ),
                        ])
                    };
                    let answer = value.canonical().map_err(|_| Failure::Invalid)?;
                    self.send(&answer)?;
                }
                continue;
            }
            if reply.get("id") == Some(id) {
                return Ok(Some(frame));
            }
            return Err(Failure::Mismatch);
        }
        Err(Failure::Flood)
    }
}

/// Caller owns the existing project-sandboxed child and the originals of these
/// pipe descriptors. Each native session owns private CLOEXEC duplicates.
#[no_mangle]
unsafe extern "C" fn lyra_mcp_stdio_new(
    input: i32,
    output: i32,
    remaining_ms: u32,
) -> *mut Transport {
    Transport::new(input, output, remaining_ms)
        .map(|t| Box::into_raw(Box::new(t)))
        .unwrap_or(ptr::null_mut())
}
/// All pointers are exclusively borrowed by this synchronous call; out holds
/// at least MAX_WIRE bytes. Does not launch or signal processes.
#[no_mangle]
unsafe extern "C" fn lyra_mcp_stdio_request(
    session: *mut Transport,
    raw: *const u8,
    len: usize,
    out: *mut u8,
    cap: usize,
) -> i32 {
    if session.is_null() || raw.is_null() || out.is_null() || cap < MAX_WIRE {
        return Failure::Invalid as i32;
    }
    if len >= MAX_WIRE {
        return Failure::RequestLarge as i32;
    }
    let session = unsafe { &mut *session };
    match session.request(unsafe { std::slice::from_raw_parts(raw, len) }) {
        Ok(None) => 0,
        Ok(Some(bytes)) => {
            unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), out, bytes.len()) };
            bytes.len() as i32
        }
        Err(e) => e as i32,
    }
}
#[no_mangle]
unsafe extern "C" fn lyra_mcp_stdio_drop(session: *mut Transport) {
    if !session.is_null() {
        unsafe { drop(Box::from_raw(session)) };
    }
}
