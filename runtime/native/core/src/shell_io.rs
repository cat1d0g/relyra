//! Private transport for an already launched, authorized Host Shell broker.
//! No endpoint selection, project policy, approval decision,
//! filtering, or interpretation of command output belongs here.
use crate::mcp_stdio::pipe;
use crate::shell_child::BrokerChild;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::ptr;
use std::time::{Duration, Instant};

const LINE: usize = 65536;
const OUTPUT: usize = 256 * 1024;
#[repr(i32)]
#[derive(Debug, Clone, Copy)]
enum Failure {
    Io = -1,
    LineTimeout = -2,
    BadLine = -3,
    NoAck = -4,
    Disconnected = -5,
    BadFrame = -6,
    BadExit = -7,
}
type Result<T> = std::result::Result<T, Failure>;

fn poll(items: &mut [libc::pollfd], deadline: Instant, timeout: Failure) -> Result<()> {
    loop {
        let left = deadline
            .checked_duration_since(Instant::now())
            .ok_or(timeout)?;
        if left.is_zero() {
            return Err(timeout);
        }
        let ms = left.as_millis().max(1).min(i32::MAX as u128) as i32;
        let n = unsafe { libc::poll(items.as_mut_ptr(), items.len() as libc::nfds_t, ms) };
        if n == 0 {
            continue;
        }
        if n < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(Failure::Io);
        }
        if items.iter().any(|i| i.revents & libc::POLLNVAL != 0) {
            return Err(Failure::Io);
        }
        return Ok(());
    }
}
fn ready(fd: RawFd, event: i16, deadline: Instant, timeout: Failure) -> Result<()> {
    let mut item = libc::pollfd {
        fd,
        events: event,
        revents: 0,
    };
    poll(std::slice::from_mut(&mut item), deadline, timeout)
}
fn write_all(stream: &mut (impl Write + AsRawFd), data: &[u8], deadline: Instant) -> Result<()> {
    let mut rest = data;
    while !rest.is_empty() {
        ready(stream.as_raw_fd(), libc::POLLOUT, deadline, Failure::Io)?;
        match stream.write(rest) {
            Ok(0) => return Err(Failure::Disconnected),
            Ok(n) => rest = &rest[n..],
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                ) =>
            {
                continue
            }
            Err(_) => return Err(Failure::Io),
        }
    }
    Ok(())
}
fn receive(stream: &mut UnixStream, out: &mut [u8], deadline: Instant) -> Result<()> {
    let mut rest = out;
    while !rest.is_empty() {
        ready(stream.as_raw_fd(), libc::POLLIN, deadline, Failure::Io)?;
        match stream.read(rest) {
            Ok(0) => return Err(Failure::Disconnected),
            Ok(n) => rest = &mut rest[n..],
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                ) =>
            {
                continue
            }
            Err(_) => return Err(Failure::Io),
        }
    }
    Ok(())
}
fn duplicate_socket(fd: RawFd) -> io::Result<UnixStream> {
    let owned = unsafe {
        let n = libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0);
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        OwnedFd::from_raw_fd(n)
    };
    let fd = owned.as_raw_fd();
    let mut addr = std::mem::MaybeUninit::<libc::sockaddr_storage>::zeroed();
    let mut len = std::mem::size_of::<libc::sockaddr_storage>() as libc::socklen_t;
    let mut kind: libc::c_int = 0;
    let mut kind_len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
    let ok = unsafe {
        libc::getpeername(fd, addr.as_mut_ptr().cast(), &mut len) == 0
            && addr.assume_init().ss_family as libc::c_int == libc::AF_UNIX
            && libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_TYPE,
                (&mut kind as *mut libc::c_int).cast(),
                &mut kind_len,
            ) == 0
    };
    if !ok || kind != libc::SOCK_STREAM {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a connected Shell socket",
        ));
    }
    let stream = UnixStream::from(owned);
    stream.set_nonblocking(true)?;
    Ok(stream)
}
#[derive(PartialEq, Eq)]
enum Phase {
    Startup,
    Request,
    Decision,
    Collect,
    Done,
}
struct ShellIo {
    stdin: File,
    stdout: File,
    socket: Option<UnixStream>,
    line: Vec<u8>,
    deadline: Instant,
    phase: Phase,
    child: Option<BrokerChild>,
}
impl ShellIo {
    fn new(input: RawFd, output: RawFd, ms: u32) -> io::Result<Self> {
        Ok(Self {
            stdin: pipe(input, libc::O_WRONLY)?,
            stdout: pipe(output, libc::O_RDONLY)?,
            socket: None,
            line: Vec::new(),
            deadline: Instant::now() + Duration::from_millis(u64::from(ms.min(305000))),
            phase: Phase::Startup,
            child: None,
        })
    }
    fn read_line(&mut self) -> Result<Vec<u8>> {
        loop {
            if let Some(end) = self.line.iter().position(|&b| b == b'\n') {
                if end >= LINE {
                    return Err(Failure::BadLine);
                }
                let rest = self.line.split_off(end + 1);
                let mut out = std::mem::replace(&mut self.line, rest);
                out.pop();
                return Ok(out);
            }
            if self.line.len() >= LINE {
                return Err(Failure::BadLine);
            }
            ready(
                self.stdout.as_raw_fd(),
                libc::POLLIN,
                self.deadline,
                Failure::LineTimeout,
            )?;
            let mut chunk = [0; 4096];
            match self.stdout.read(&mut chunk) {
                Ok(0) => return Err(Failure::BadLine),
                Ok(n) => self.line.extend_from_slice(&chunk[..n]),
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                    ) =>
                {
                    continue
                }
                Err(_) => return Err(Failure::Io),
            }
        }
    }
    fn start(&mut self) -> Result<Vec<u8>> {
        if self.phase != Phase::Startup {
            return Err(Failure::Io);
        }
        self.phase = Phase::Done;
        let line = self.read_line()?;
        self.phase = Phase::Request;
        Ok(line)
    }
    fn request(&mut self, fd: RawFd, body: &[u8]) -> Result<Option<Vec<u8>>> {
        if self.phase != Phase::Request || body.len() > LINE {
            return Err(Failure::Io);
        }
        self.phase = Phase::Done;
        let mut sock = duplicate_socket(fd).map_err(|_| Failure::Io)?;
        let mut frame = vec![0];
        frame.extend_from_slice(&(body.len() as u32).to_be_bytes());
        frame.extend_from_slice(body);
        let five = self.deadline.min(Instant::now() + Duration::from_secs(5));
        write_all(&mut sock, &frame, five)?;
        let mut items = [
            libc::pollfd {
                fd: self.stdout.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: sock.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        if self.line.is_empty() {
            poll(
                &mut items,
                self.deadline.min(Instant::now() + Duration::from_secs(5)),
                Failure::NoAck,
            )?;
        }
        self.socket = Some(sock);
        if !self.line.is_empty()
            || items[0].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0
        {
            let prompt = self.read_line()?;
            if prompt.is_empty() {
                return Err(Failure::BadLine);
            }
            self.phase = Phase::Decision;
            Ok(Some(prompt))
        } else if items[1].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0 {
            self.phase = Phase::Collect;
            Ok(None)
        } else {
            Err(Failure::NoAck)
        }
    }
    fn approve(&mut self, kind: u8, id: u64) -> Result<()> {
        if self.phase != Phase::Decision {
            return Err(Failure::Io);
        }
        self.phase = Phase::Done;
        // The trusted Python owner still compares the exact prompt and checks
        // the pinned project before choosing this existing broker answer.
        let word = match kind {
            0 => "yes",
            1 => "tools",
            2 => "toolchain-basic",
            3 => "toolchain",
            _ => return Err(Failure::Io),
        };
        write_all(
            &mut self.stdin,
            format!("{word} {id}\n").as_bytes(),
            self.deadline,
        )?;
        self.phase = Phase::Collect;
        Ok(())
    }
    fn collect(&mut self, stdout: &mut [u8], stderr: &mut [u8]) -> Result<(u8, [u32; 3])> {
        if self.phase != Phase::Collect || stdout.len() < OUTPUT || stderr.len() < OUTPUT {
            return Err(Failure::Io);
        }
        self.phase = Phase::Done;
        let sock = self.socket.as_mut().ok_or(Failure::Io)?;
        let mut sizes = [0usize, 0usize];
        let mut truncated = false;
        let mut frame = [0u8; LINE];
        loop {
            let mut head = [0; 5];
            receive(sock, &mut head, self.deadline)?;
            let size = u32::from_be_bytes(head[1..].try_into().unwrap()) as usize;
            if !matches!(head[0], 1..=3) || size > LINE {
                return Err(Failure::BadFrame);
            }
            receive(sock, &mut frame[..size], self.deadline)?;
            if head[0] == 3 {
                if size != 1 {
                    return Err(Failure::BadExit);
                }
                return Ok((
                    frame[0],
                    [sizes[0] as u32, sizes[1] as u32, u32::from(truncated)],
                ));
            }
            let target = (head[0] - 1) as usize;
            let take = size.min(OUTPUT - sizes[0] - sizes[1]);
            let dest = if target == 0 {
                &mut *stdout
            } else {
                &mut *stderr
            };
            dest[sizes[target]..sizes[target] + take].copy_from_slice(&frame[..take]);
            sizes[target] += take;
            truncated |= take < size;
        }
    }
}
/// Spawn only the manifest-pinned fixed restricted broker in an owner snapshot.
#[no_mangle]
unsafe extern "C" fn lyra_shell_io_spawn(raw: *const u8, len: usize) -> *mut ShellIo {
    if raw.is_null() || len > 1024 * 1024 {
        return ptr::null_mut();
    }
    let result = (|| -> io::Result<ShellIo> {
        let mut child = BrokerChild::spawn(unsafe { std::slice::from_raw_parts(raw, len) })?;
        let input = child
            .child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("broker pipe missing"))?;
        let output = child
            .child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("broker pipe missing"))?;
        let mut io = ShellIo::new(input.as_raw_fd(), output.as_raw_fd(), 305000)?;
        io.child = Some(child);
        Ok(io)
    })();
    result
        .map(|s| Box::into_raw(Box::new(s)))
        .unwrap_or(ptr::null_mut())
}
/// Consume once, closing all pipes/socket before reaping the owned broker.
#[no_mangle]
unsafe extern "C" fn lyra_shell_io_finish(s: *mut ShellIo) -> i32 {
    if s.is_null() {
        return Failure::Io as i32;
    }
    let mut owned = unsafe { Box::from_raw(s) };
    let child = owned.child.take();
    drop(owned);
    match child {
        None => 0,
        Some(mut c) => {
            if c.finish().is_ok() {
                0
            } else {
                Failure::Io as i32
            }
        }
    }
}
/// Caller retains the original already authorized process and both pipe ends.
/// Native owns only duplicates, closes no other descriptor, never reaps a PID.
#[no_mangle]
unsafe extern "C" fn lyra_shell_io_new(input: i32, output: i32, ms: u32) -> *mut ShellIo {
    ShellIo::new(input, output, ms)
        .map(|s| Box::into_raw(Box::new(s)))
        .unwrap_or(ptr::null_mut())
}
fn line_result(result: Result<Vec<u8>>, out: *mut u8) -> i32 {
    match result {
        Ok(v) => {
            unsafe { ptr::copy_nonoverlapping(v.as_ptr(), out, v.len()) };
            v.len() as i32
        }
        Err(e) => e as i32,
    }
}
/// Disjoint writable buffer of at least LINE bytes; exclusive live handle.
#[no_mangle]
unsafe extern "C" fn lyra_shell_io_start(s: *mut ShellIo, out: *mut u8, cap: usize) -> i32 {
    if s.is_null() || out.is_null() || cap < LINE {
        return Failure::Io as i32;
    }
    line_result(unsafe { &mut *s }.start(), out)
}
/// The connected socket must already be selected/verified by the existing host
/// policy. This function only writes the request and reads the prompt, if any.
#[no_mangle]
unsafe extern "C" fn lyra_shell_io_request(
    s: *mut ShellIo,
    fd: i32,
    body: *const u8,
    len: usize,
    out: *mut u8,
    cap: usize,
) -> i32 {
    if s.is_null() || body.is_null() || out.is_null() || len > LINE || cap < LINE {
        return Failure::Io as i32;
    }
    match (unsafe { &mut *s }).request(fd, unsafe { std::slice::from_raw_parts(body, len) }) {
        Ok(None) => 0,
        Ok(Some(v)) => line_result(Ok(v), out),
        Err(e) => e as i32,
    }
}
/// A host-selected existing decision, only after the actual prompt was read.
#[no_mangle]
unsafe extern "C" fn lyra_shell_io_approve(s: *mut ShellIo, kind: u8, id: u64) -> i32 {
    if s.is_null() {
        return Failure::Io as i32;
    }
    match unsafe { &mut *s }.approve(kind, id) {
        Ok(()) => 0,
        Err(e) => e as i32,
    }
}
/// Exactly two disjoint OUTPUT-byte buffers and 3 writable result words.
#[no_mangle]
unsafe extern "C" fn lyra_shell_io_collect(
    s: *mut ShellIo,
    out: *mut u8,
    err: *mut u8,
    cap: usize,
    meta: *mut u32,
) -> i32 {
    if s.is_null() || out.is_null() || err.is_null() || meta.is_null() || cap < OUTPUT {
        return Failure::Io as i32;
    }
    match (unsafe { &mut *s }).collect(
        unsafe { std::slice::from_raw_parts_mut(out, OUTPUT) },
        unsafe { std::slice::from_raw_parts_mut(err, OUTPUT) },
    ) {
        Ok((exit, values)) => {
            unsafe { ptr::copy_nonoverlapping(values.as_ptr(), meta, 3) };
            i32::from(exit)
        }
        Err(e) => e as i32,
    }
}
#[no_mangle]
unsafe extern "C" fn lyra_shell_io_drop(s: *mut ShellIo) {
    if !s.is_null() {
        unsafe { drop(Box::from_raw(s)) };
    }
}
