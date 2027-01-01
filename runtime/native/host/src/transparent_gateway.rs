//! Transparent gateway owner helper. The existing Go Ethernet endpoint is
//! retained; all Internet sockets are still acquired exclusively through the
//! configured SOCKS5 endpoint, using the existing loopback/private restrictions.
//! Credentials are accepted only in the inherited private controller pipe,
//! never argv, stdout/stderr or persistent state.
use crate::error::{Error, Result};
use serde::Deserialize;
use std::{
    collections::HashMap,
    ffi::OsString,
    fs::{self, File},
    io::{self, Read, Write},
    net::{Ipv4Addr, Shutdown, SocketAddr, TcpStream, ToSocketAddrs, UdpSocket},
    os::{
        fd::{AsRawFd, FromRawFd, RawFd},
        unix::{
            fs::{FileTypeExt, MetadataExt, PermissionsExt},
            net::{UnixListener, UnixStream},
            process::CommandExt,
        },
    },
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
const CONNECT: Duration = Duration::from_secs(6);
const REQUEST: Duration = Duration::from_secs(4);
const UDP_IDLE: Duration = Duration::from_secs(45);
const MAX_CONTROL: usize = 4096;
const MAX_TUNNELS: usize = 256;
fn invalid() -> Error {
    Error::Project("Invalid transparent gateway configuration")
}
fn bad_io() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Invalid SOCKS broker exchange")
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proxy {
    host: String,
    port: u16,
    auth: Vec<u8>,
}
impl Proxy {
    fn checked(self) -> Result<Arc<Self>> {
        if !lyra_runtime_core::vm_network::valid_host(&self.host) || self.port == 0 {
            return Err(invalid());
        }
        if !self.auth.is_empty() {
            if self.auth.len() < 5 || self.auth[0] != 1 || self.auth[1] == 0 {
                return Err(invalid());
            }
            let p = 2 + usize::from(self.auth[1]);
            if p >= self.auth.len()
                || self.auth[p] == 0
                || p + 1 + usize::from(self.auth[p]) != self.auth.len()
            {
                return Err(invalid());
            }
        }
        Ok(Arc::new(self))
    }
    fn request(
        &self,
        command: u8,
        target: [u8; 6],
    ) -> io::Result<(TcpStream, Option<Ipv4Addr>, u16)> {
        // Resolve only the configured SOCKS endpoint, never the guest target.
        let mut connected = None;
        let mut last = None;
        for address in (self.host.as_str(), self.port).to_socket_addrs()? {
            match TcpStream::connect_timeout(&address, CONNECT) {
                Ok(stream) => {
                    connected = Some(stream);
                    break;
                }
                Err(e) => last = Some(e),
            }
        }
        let mut stream = connected.ok_or_else(|| last.unwrap_or_else(bad_io))?;
        stream.set_read_timeout(Some(CONNECT))?;
        stream.set_write_timeout(Some(CONNECT))?;
        let method = if self.auth.is_empty() { 0 } else { 2 };
        stream.write_all(&[5, 1, method])?;
        let mut reply = [0; 2];
        stream.read_exact(&mut reply)?;
        if reply != [5, method] {
            return Err(bad_io());
        }
        if method == 2 {
            stream.write_all(&self.auth)?;
            stream.read_exact(&mut reply)?;
            if reply != [1, 0] {
                return Err(bad_io());
            }
        }
        let mut request = [0; 10];
        request[..4].copy_from_slice(&[5, command, 0, 1]);
        request[4..].copy_from_slice(&target);
        stream.write_all(&request)?;
        let mut head = [0; 4];
        stream.read_exact(&mut head)?;
        if head[..3] != [5, 0, 0] {
            return Err(bad_io());
        }
        let bound = match head[3] {
            1 => {
                let mut b = [0; 4];
                stream.read_exact(&mut b)?;
                Some(Ipv4Addr::from(b))
            }
            3 => {
                let mut len = [0];
                stream.read_exact(&mut len)?;
                let mut data = [0; 255];
                stream.read_exact(&mut data[..usize::from(len[0])])?;
                None
            }
            4 => {
                let mut data = [0; 16];
                stream.read_exact(&mut data)?;
                None
            }
            _ => return Err(bad_io()),
        };
        stream.read_exact(&mut reply)?;
        Ok((stream, bound, u16::from_be_bytes(reply)))
    }
    fn connect(&self, target: [u8; 6]) -> io::Result<TcpStream> {
        let stream = self.request(1, target)?.0;
        stream.set_read_timeout(None)?;
        stream.set_write_timeout(None)?;
        Ok(stream)
    }
    fn associate(&self) -> io::Result<(TcpStream, SocketAddr)> {
        let (control, bound, port) = self.request(3, [0; 6])?;
        match (bound, control.peer_addr()?) {
            (Some(bind), SocketAddr::V4(peer))
                if port != 0 && (bind.is_unspecified() || bind == *peer.ip()) =>
            {
                Ok((control, SocketAddr::new((*peer.ip()).into(), port)))
            }
            _ => Err(bad_io()),
        }
    }
}
/// Mirrors the retained Go netip IsGlobalUnicast + !IsPrivate guard for IPv4.
/// The Go endpoint still enforces the original rule; the private broker also
/// rejects out-of-policy/malformed direct requests before any proxy dial.
fn route_allowed(target: [u8; 6]) -> bool {
    let ip = Ipv4Addr::new(target[0], target[1], target[2], target[3]);
    u16::from_be_bytes([target[4], target[5]]) != 0
        && !ip.is_unspecified()
        && !ip.is_loopback()
        && !ip.is_multicast()
        && !ip.is_link_local()
        && !ip.is_broadcast()
        && !ip.is_private()
}
enum Active {
    Tcp(TcpStream, UnixStream),
    Udp(TcpStream, UnixStream),
}
impl Active {
    fn shutdown(&self) {
        match self {
            Self::Tcp(a, b) | Self::Udp(a, b) => {
                let _ = a.shutdown(Shutdown::Both);
                let _ = b.shutdown(Shutdown::Both);
            }
        }
    }
}
struct Inner {
    enabled: bool,
    generation: u64,
    next: u64,
    proxy: Arc<Proxy>,
    active: HashMap<u64, Active>,
}
#[derive(Clone)]
struct Gate(Arc<Mutex<Inner>>);
impl Gate {
    fn new(proxy: Arc<Proxy>) -> Self {
        Self(Arc::new(Mutex::new(Inner {
            enabled: true,
            generation: 0,
            next: 0,
            proxy,
            active: HashMap::new(),
        })))
    }
    fn snapshot(&self) -> Option<(u64, Arc<Proxy>)> {
        let s = self.0.lock().ok()?;
        s.enabled.then(|| (s.generation, s.proxy.clone()))
    }
    fn change(&self, enabled: bool, proxy: Option<Arc<Proxy>>) -> Result<()> {
        let mut s = self.0.lock().map_err(|_| invalid())?;
        if proxy.is_some() && s.enabled {
            return Err(invalid());
        }
        if !enabled {
            s.enabled = false;
            s.generation = s.generation.checked_add(1).ok_or_else(invalid)?;
            for (_, socket) in s.active.drain() {
                socket.shutdown();
            }
        }
        if let Some(proxy) = proxy {
            s.proxy = proxy;
        }
        s.enabled = enabled;
        Ok(())
    }
    fn register(&self, generation: u64, socket: Active) -> Option<Lease> {
        let mut s = self.0.lock().ok()?;
        if !s.enabled || generation != s.generation {
            return None;
        }
        s.next = s.next.checked_add(1)?;
        let id = s.next;
        s.active.insert(id, socket);
        Some(Lease {
            gate: self.clone(),
            id,
        })
    }
    fn send_udp(&self, generation: u64, udp: &UdpSocket, data: &[u8]) -> io::Result<()> {
        let s = self.0.lock().map_err(|_| bad_io())?;
        if !s.enabled || s.generation != generation {
            return Err(bad_io());
        }
        if udp.send(data)? != data.len() {
            return Err(bad_io());
        }
        Ok(())
    }
}
struct Lease {
    gate: Gate,
    id: u64,
}
impl Drop for Lease {
    fn drop(&mut self) {
        if let Ok(mut s) = self.gate.0.lock() {
            // A control EOF is also a revocation. Merely dropping the
            // broker's descriptor would leave an atypically retained
            // SCM_RIGHTS duplicate live and no longer tracked by the gate.
            if let Some(socket) = s.active.remove(&self.id) {
                socket.shutdown();
            }
        }
    }
}
/// Exactly one descriptor and one byte. The original TCP socket stays owned
/// by the broker: shutdown revokes every duplicated SCM_RIGHTS descriptor,
/// even after Go creates its own net.Conn. Never receive ancillary rights.
fn send_socket(unix: &UnixStream, tcp: &TcpStream) -> io::Result<()> {
    let mut tag = *b"1";
    let mut io = libc::iovec {
        iov_base: tag.as_mut_ptr().cast(),
        iov_len: 1,
    };
    let size = unsafe { libc::CMSG_SPACE(std::mem::size_of::<libc::c_int>() as _) } as usize;
    let mut control = vec![0usize; size.div_ceil(std::mem::size_of::<usize>())];
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &mut io;
    msg.msg_iovlen = 1;
    msg.msg_control = control.as_mut_ptr().cast();
    msg.msg_controllen = size as _;
    unsafe {
        let header = libc::CMSG_FIRSTHDR(&msg);
        if header.is_null() {
            return Err(bad_io());
        }
        (*header).cmsg_level = libc::SOL_SOCKET;
        (*header).cmsg_type = libc::SCM_RIGHTS;
        (*header).cmsg_len = libc::CMSG_LEN(std::mem::size_of::<libc::c_int>() as _) as _;
        std::ptr::write_unaligned(
            libc::CMSG_DATA(header).cast::<libc::c_int>(),
            tcp.as_raw_fd(),
        );
    }
    #[cfg(target_os = "macos")]
    {
        let yes: libc::c_int = 1;
        if unsafe {
            libc::setsockopt(
                unix.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_NOSIGPIPE,
                (&yes as *const libc::c_int).cast(),
                std::mem::size_of_val(&yes) as _,
            )
        } != 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    #[cfg(target_os = "linux")]
    let flags = libc::MSG_NOSIGNAL;
    #[cfg(not(target_os = "linux"))]
    let flags = 0;
    loop {
        let n = unsafe { libc::sendmsg(unix.as_raw_fd(), &msg, flags) };
        if n == 1 {
            return Ok(());
        }
        if n >= 0 {
            return Err(bad_io());
        }
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
}
fn poll(fds: &mut [libc::pollfd], timeout: Duration) -> io::Result<usize> {
    let deadline = Instant::now() + timeout;
    loop {
        let ms = deadline
            .saturating_duration_since(Instant::now())
            .as_millis()
            .min(i32::MAX as u128) as i32;
        let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, ms) };
        if n >= 0 {
            return Ok(n as usize);
        }
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
        if Instant::now() >= deadline {
            return Ok(0);
        }
    }
}
fn readable(fd: RawFd) -> libc::pollfd {
    libc::pollfd {
        fd,
        events: libc::POLLIN | libc::POLLHUP | libc::POLLERR,
        revents: 0,
    }
}
fn tunnel(gate: Gate, mut request: UnixStream) -> io::Result<()> {
    let Some((generation, proxy)) = gate.snapshot() else {
        return Ok(());
    };
    request.set_nonblocking(false)?;
    request.set_read_timeout(Some(REQUEST))?;
    request.set_write_timeout(Some(REQUEST))?;
    let mut raw = [0; 7];
    request.read_exact(&mut raw)?;
    let target: [u8; 6] = raw[1..].try_into().map_err(|_| bad_io())?;
    if !route_allowed(target) {
        return Ok(());
    }
    match raw[0] {
        b'T' => {
            let remote = proxy.connect(target)?;
            let Some(_lease) = gate.register(
                generation,
                Active::Tcp(remote.try_clone()?, request.try_clone()?),
            ) else {
                return Ok(());
            };
            send_socket(&request, &remote)?;
            request.set_read_timeout(None)?;
            let _ = request.read(&mut [0; 1]);
            Ok(())
        }
        b'U' => datagrams(gate, generation, proxy, request, target),
        _ => Ok(()),
    }
}
fn datagrams(
    gate: Gate,
    generation: u64,
    proxy: Arc<Proxy>,
    mut request: UnixStream,
    target: [u8; 6],
) -> io::Result<()> {
    let (control, relay) = proxy.associate()?;
    // The sole UDP socket is connected to the TCP peer's negotiated relay,
    // never to the target or any address supplied by the guest.
    let udp = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    udp.connect(relay)?;
    udp.set_write_timeout(Some(REQUEST))?;
    let Some(_lease) = gate.register(
        generation,
        Active::Udp(control.try_clone()?, request.try_clone()?),
    ) else {
        return Ok(());
    };
    let mut header = [0; 10];
    header[3] = 1;
    header[4..].copy_from_slice(&target);
    let mut buf = vec![0u8; 65545];
    loop {
        let mut fds = [
            readable(control.as_raw_fd()),
            readable(request.as_raw_fd()),
            readable(udp.as_raw_fd()),
        ];
        if poll(&mut fds, UDP_IDLE)? == 0 || fds[0].revents != 0 {
            return Ok(());
        }
        if fds[1].revents != 0 {
            let mut size = [0; 2];
            request.read_exact(&mut size)?;
            let n = usize::from(u16::from_be_bytes(size));
            buf[..10].copy_from_slice(&header);
            request.read_exact(&mut buf[10..10 + n])?;
            gate.send_udp(generation, &udp, &buf[..10 + n])?;
        }
        if fds[2].revents != 0 {
            let n = udp.recv(&mut buf[..65535])?;
            if buf[..n].starts_with(&header) {
                request.write_all(&((n - 10) as u16).to_be_bytes())?;
                request.write_all(&buf[10..n])?;
            }
        }
    }
}

fn private_dir(dir: &File) -> Result<()> {
    let st = dir.metadata()?;
    if !st.is_dir() || st.uid() != unsafe { libc::geteuid() } || st.mode() & 0o077 != 0 {
        return Err(Error::UnsafeDirectory);
    }
    Ok(())
}
fn identity(file: &File) -> Result<(u64, u64)> {
    let st = file.metadata()?;
    Ok((st.dev(), st.ino()))
}
fn path_of(dir: &File) -> Result<PathBuf> {
    private_dir(dir)?;
    #[cfg(target_os = "macos")]
    let path = {
        use std::{ffi::CStr, os::unix::ffi::OsStringExt};
        let mut buf = [0i8; libc::PATH_MAX as usize];
        if unsafe { libc::fcntl(dir.as_raw_fd(), libc::F_GETPATH, buf.as_mut_ptr()) } < 0 {
            return Err(io::Error::last_os_error().into());
        }
        PathBuf::from(OsString::from_vec(
            unsafe { CStr::from_ptr(buf.as_ptr()) }.to_bytes().to_vec(),
        ))
    };
    #[cfg(target_os = "linux")]
    let path = fs::read_link(format!("/proc/self/fd/{}", dir.as_raw_fd()))?;
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let path: PathBuf = return Err(Error::Project("Unsupported gateway host"));
    let path = fs::canonicalize(path)?;
    if identity(&File::open(&path)?)? != identity(dir)? {
        return Err(Error::UnsafeDirectory);
    }
    Ok(path)
}
struct CachedBinary {
    dir: File,
    path: PathBuf,
    file: File,
}
impl CachedBinary {
    fn open(dir: File) -> Result<Self> {
        let path = path_of(&dir)?.join("lyra-gateway");
        let file = Self::leaf(&dir)?;
        let result = Self { dir, path, file };
        result.check()?;
        Ok(result)
    }
    fn leaf(dir: &File) -> Result<File> {
        let fd = unsafe {
            libc::openat(
                dir.as_raw_fd(),
                c"lyra-gateway".as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error().into());
        }
        let f = unsafe { File::from_raw_fd(fd) };
        let st = f.metadata()?;
        if !st.is_file()
            || st.uid() != unsafe { libc::geteuid() }
            || st.nlink() != 1
            || st.mode() & 0o022 != 0
            || st.mode() & 0o111 == 0
        {
            return Err(Error::UnsafeDirectory);
        }
        Ok(f)
    }
    fn check(&self) -> Result<()> {
        if path_of(&self.dir)?.join("lyra-gateway") != self.path
            || identity(&Self::leaf(&self.dir)?)? != identity(&self.file)?
        {
            return Err(Error::Project("Cached gateway executable changed"));
        }
        Ok(())
    }
    fn command(&self, transport: &File, ssh: u16) -> Result<Command> {
        self.check()?;
        private_dir(transport)?;
        if ssh != 0 && ssh < 1024 {
            return Err(invalid());
        }
        let mut cmd = Command::new(&self.path);
        cmd.env_clear()
            .env("LC_ALL", "C")
            .args(["ethernet.sock", "broker.sock", &ssh.to_string()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let fd = transport.as_raw_fd();
        // SAFETY: the owner-pinned directory remains open until spawn; the
        // fixed relative socket names resolve inside it, not in user cwd.
        unsafe {
            cmd.pre_exec(move || {
                if libc::fchdir(fd) == 0 {
                    Ok(())
                } else {
                    Err(io::Error::last_os_error())
                }
            });
        }
        Ok(cmd)
    }
}
/// Private listener and generation gate are owned by the same helper.
struct Broker {
    gate: Gate,
    stopping: Arc<std::sync::atomic::AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
    path: PathBuf,
    id: (u64, u64),
}
struct Slots(Arc<AtomicUsize>);
impl Drop for Slots {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}
impl Broker {
    fn start(dir: &File, gate: Gate) -> Result<Self> {
        let path = path_of(dir)?.join("broker.sock");
        if fs::symlink_metadata(&path).is_ok() {
            return Err(Error::UnsafeDirectory);
        }
        let listener = UnixListener::bind(&path)?;
        let st = fs::symlink_metadata(&path)?;
        let id = (st.dev(), st.ino());
        let mut broker = Self {
            gate,
            stopping: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            thread: None,
            path,
            id,
        };
        if !st.file_type().is_socket() || st.uid() != unsafe { libc::geteuid() } {
            return Err(Error::UnsafeDirectory);
        }
        fs::set_permissions(&broker.path, fs::Permissions::from_mode(0o600))?;
        listener.set_nonblocking(true)?;
        let stop = broker.stopping.clone();
        let g = broker.gate.clone();
        let slots = Arc::new(AtomicUsize::new(0));
        broker.thread = Some(thread::Builder::new().name("gateway-broker".into()).spawn(
            move || {
                while !stop.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((socket, _)) => {
                            if slots.fetch_add(1, Ordering::AcqRel) >= MAX_TUNNELS {
                                slots.fetch_sub(1, Ordering::AcqRel);
                                continue;
                            }
                            let slot = Slots(slots.clone());
                            let g = g.clone();
                            // Dropping a failed spawn closure also releases slot.
                            let _ = thread::Builder::new().name("gateway-tunnel".into()).spawn(
                                move || {
                                    let _slot = slot;
                                    let _ = tunnel(g, socket);
                                },
                            );
                        }
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(10))
                        }
                        Err(_) => break,
                    }
                }
                // Unexpected accept failure cannot leave previous data sockets
                // authorized while the process still appears ready.
                let _ = g.change(false, None);
            },
        )?);
        Ok(broker)
    }
    fn close(&mut self) {
        let _ = self.gate.change(false, None);
        self.stopping.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        if fs::symlink_metadata(&self.path)
            .is_ok_and(|s| s.file_type().is_socket() && (s.dev(), s.ino()) == self.id)
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}
impl Drop for Broker {
    fn drop(&mut self) {
        self.close();
    }
}
struct GatewayChild(Child);
impl GatewayChild {
    fn spawn(cmd: &mut Command) -> Result<Self> {
        Ok(Self(cmd.spawn()?))
    }
    fn alive(&mut self) -> Result<bool> {
        Ok(self.0.try_wait()?.is_none())
    }
    fn ready(&mut self, cancel: RawFd, timeout: Duration) -> Result<()> {
        let mut out = self.0.stdout.take().ok_or_else(invalid)?;
        let deadline = Instant::now() + timeout;
        let mut raw = Vec::new();
        loop {
            if !self.alive()? {
                return Err(Error::Project("Gateway exited before readiness"));
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(Error::Project("Gateway startup timed out"));
            }
            let mut fds = [readable(out.as_raw_fd()), readable(cancel)];
            poll(&mut fds, left.min(Duration::from_millis(50)))?;
            if fds[1].revents != 0 {
                return Err(Error::Project("Gateway startup cancelled"));
            }
            if fds[0].revents != 0 {
                let mut buf = [0; 8];
                let n = out.read(&mut buf[..(8 - raw.len())])?;
                if n == 0 {
                    return Err(Error::Project("Gateway exited before readiness"));
                }
                raw.extend_from_slice(&buf[..n]);
                if raw == b"ready\n" && self.alive()? {
                    return Ok(());
                }
                if !b"ready\n".starts_with(&raw) {
                    return Err(Error::Project("Invalid gateway readiness receipt"));
                }
            }
        }
    }
    fn close(&mut self) -> Result<()> {
        // Existing Go gateway exits when stdin reaches EOF.
        drop(self.0.stdin.take());
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if self.0.try_wait()?.is_some() {
                return Ok(());
            }
            if Instant::now() >= deadline {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        self.0.kill()?;
        self.0.wait()?;
        Ok(())
    }
}
impl Drop for GatewayChild {
    fn drop(&mut self) {
        if self.close().is_err() {
            let _ = self.0.kill();
            if self.0.wait().is_err() {
                std::process::abort();
            }
        }
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    enabled: bool,
    proxy: Option<Proxy>,
}
fn read_raw(fd: RawFd, buf: &mut [u8]) -> io::Result<usize> {
    loop {
        let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
        if n >= 0 {
            return Ok(n as usize);
        }
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
}
fn first_proxy(input: RawFd) -> Result<Arc<Proxy>> {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut raw = Vec::new();
    while raw.len() < MAX_CONTROL {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() || poll(&mut [readable(input)], left)? == 0 {
            return Err(invalid());
        }
        let mut b = [0];
        if read_raw(input, &mut b)? != 1 {
            return Err(invalid());
        }
        if b[0] == b'\n' {
            return serde_json::from_slice::<Proxy>(&raw)
                .map_err(|_| invalid())?
                .checked();
        }
        raw.push(b[0]);
    }
    Err(invalid())
}
fn control_loop(
    gate: &Gate,
    broker: &Broker,
    child: &mut GatewayChild,
    input: RawFd,
    out: &mut impl Write,
) -> Result<()> {
    let mut raw = Vec::new();
    while child.alive()? {
        if broker.thread.as_ref().is_some_and(|t| t.is_finished()) {
            return Err(Error::Project("Gateway broker exited"));
        }
        if poll(&mut [readable(input)], Duration::from_millis(100))? == 0 {
            continue;
        }
        let mut chunk = [0; 1024];
        let n = read_raw(input, &mut chunk)?;
        if n == 0 {
            break;
        }
        for &b in &chunk[..n] {
            if b == b'\n' {
                let update: Update = serde_json::from_slice(&raw).map_err(|_| invalid())?;
                raw.clear();
                let proxy = update.proxy.map(Proxy::checked).transpose()?;
                gate.change(update.enabled, proxy)?;
                out.write_all(b"ok\n")?;
                out.flush()?;
            } else {
                if raw.len() >= MAX_CONTROL {
                    return Err(invalid());
                }
                raw.push(b);
            }
        }
    }
    gate.change(false, None)?;
    child.close()
}
fn inherited(fd: i32) -> Result<File> {
    if fd < 3 || unsafe { libc::fcntl(fd, libc::F_GETFD) } < 0 {
        return Err(invalid());
    }
    let f = unsafe { File::from_raw_fd(fd) };
    if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
        return Err(io::Error::last_os_error().into());
    }
    private_dir(&f)?;
    Ok(f)
}
/// CLI adapter contract (owner only): fixed inherited transport dir FD,
/// fixed cached bin dir FD, and localhost SSH port or 0. First bounded
/// stdin JSON line is parsed Proxy; subsequent lines are Update. No
/// command or path, no new listener outside the existing private sockets.
pub(crate) fn helper(args: &mut impl Iterator<Item = OsString>) -> Result<()> {
    fn next<T: std::str::FromStr>(args: &mut impl Iterator<Item = OsString>) -> Result<T> {
        args.next()
            .and_then(|v| v.into_string().ok())
            .and_then(|v| v.parse().ok())
            .ok_or_else(invalid)
    }
    let transport_fd: i32 = next(args)?;
    let bin_fd: i32 = next(args)?;
    let ssh: u16 = next(args)?;
    if transport_fd == bin_fd || args.next().is_some() {
        return Err(invalid());
    }
    let transport = inherited(transport_fd)?;
    let bin = inherited(bin_fd)?;
    let proxy = first_proxy(libc::STDIN_FILENO)?;
    let gate = Gate::new(proxy);
    let mut out = io::stdout().lock();
    let setup = (|| {
        let binary = CachedBinary::open(bin)?;
        let path = path_of(&transport)?.join("ethernet.sock");
        if fs::symlink_metadata(&path).is_ok() {
            return Err(Error::UnsafeDirectory);
        }
        let broker = Broker::start(&transport, gate.clone())?;
        let mut child = GatewayChild::spawn(&mut binary.command(&transport, ssh)?)?;
        binary.check()?;
        child.ready(libc::STDIN_FILENO, Duration::from_secs(10))?;
        let st = fs::symlink_metadata(path)?;
        if !st.file_type().is_socket() || st.uid() != unsafe { libc::geteuid() } {
            return Err(Error::UnsafeDirectory);
        }
        Ok::<_, Error>((broker, child))
    })();
    let (mut broker, mut child) = match setup {
        Ok(pair) => pair,
        Err(_) => {
            out.write_all(b"failed\n")?;
            out.flush()?;
            return Ok(());
        }
    };
    out.write_all(b"ready\n")?;
    out.flush()?;
    let result = control_loop(&gate, &broker, &mut child, libc::STDIN_FILENO, &mut out);
    // Fail closed on any invalid update/owner disconnect/Go death: revoke
    // all data sockets before stopping/closing the broker and child.
    let _ = gate.change(false, None);
    child.close()?;
    broker.close();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        net::TcpListener,
        os::unix::fs::{symlink, DirBuilderExt, OpenOptionsExt},
        sync::mpsc,
    };
    struct Fx(PathBuf);
    impl Fx {
        fn new() -> Self {
            let mut r = [0; 16];
            getrandom::getrandom(&mut r).unwrap();
            let path = std::path::Path::new("/tmp")
                .join(format!("lyra-gateway-test-{:032x}", u128::from_le_bytes(r)));
            fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
            Self(path)
        }
        fn dir(&self) -> File {
            File::open(&self.0).unwrap()
        }
    }
    impl Drop for Fx {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn proxy(port: u16, auth: Vec<u8>) -> Arc<Proxy> {
        Proxy {
            host: "127.0.0.1".into(),
            port,
            auth,
        }
        .checked()
        .unwrap()
    }
    fn target() -> [u8; 6] {
        [192, 0, 2, 50, 1, 187]
    }
    fn listener() -> TcpListener {
        TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap()
    }
    fn receive_fd(unix: &UnixStream) -> TcpStream {
        let mut tag = [0u8; 1];
        let mut vec = libc::iovec {
            iov_base: tag.as_mut_ptr().cast(),
            iov_len: 1,
        };
        let size = unsafe { libc::CMSG_SPACE(std::mem::size_of::<libc::c_int>() as _) } as usize;
        let mut rights = vec![0usize; size.div_ceil(std::mem::size_of::<usize>())];
        let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
        msg.msg_iov = &mut vec;
        msg.msg_iovlen = 1;
        msg.msg_control = rights.as_mut_ptr().cast();
        msg.msg_controllen = size as _;
        assert_eq!(unsafe { libc::recvmsg(unix.as_raw_fd(), &mut msg, 0) }, 1);
        assert_eq!(tag, [b'1']);
        assert_eq!(msg.msg_flags & libc::MSG_CTRUNC, 0);
        let c = unsafe { libc::CMSG_FIRSTHDR(&msg) };
        assert!(!c.is_null());
        let fd = unsafe {
            assert_eq!((*c).cmsg_level, libc::SOL_SOCKET);
            assert_eq!((*c).cmsg_type, libc::SCM_RIGHTS);
            assert_eq!(
                (*c).cmsg_len as usize,
                libc::CMSG_LEN(std::mem::size_of::<libc::c_int>() as _) as usize
            );
            assert!(libc::CMSG_NXTHDR(&msg, c).is_null());
            std::ptr::read_unaligned(libc::CMSG_DATA(c).cast::<libc::c_int>())
        };
        let tcp = unsafe { TcpStream::from_raw_fd(fd) };
        assert!(unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } >= 0);
        tcp
    }
    #[test]
    fn route_and_proxy_schema_refuse_invalid_fields() {
        assert!(route_allowed(target()));
        for ip in [
            [0, 0, 0, 0],
            [127, 0, 0, 1],
            [10, 0, 0, 1],
            [172, 16, 0, 1],
            [192, 168, 0, 1],
            [169, 254, 1, 1],
            [224, 0, 0, 1],
            [255, 255, 255, 255],
        ] {
            let mut t = [0; 6];
            t[..4].copy_from_slice(&ip);
            t[5] = 80;
            assert!(!route_allowed(t));
        }
        assert!(!route_allowed([192, 0, 2, 50, 0, 0]));
        for auth in [
            vec![1, 0, 1, 1, 1],
            vec![1, 1, b'u', 0],
            vec![1, 1, b'u', 2, b'p'],
            vec![2, 1, b'u', 1, b'p'],
        ] {
            assert!(Proxy {
                host: "localhost".into(),
                port: 1234,
                auth
            }
            .checked()
            .is_err());
        }
        assert!(Proxy {
            host: "bad/path".into(),
            port: 1234,
            auth: vec![]
        }
        .checked()
        .is_err());
    }
    #[test]
    fn descriptor_handoff_revokes_duplicate_on_disable() {
        let l = listener();
        let remote = TcpStream::connect(l.local_addr().unwrap()).unwrap();
        let (mut peer, _) = l.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let (ctrl, client) = UnixStream::pair().unwrap();
        let gate = Gate::new(proxy(12345, vec![]));
        let (gen, _) = gate.snapshot().unwrap();
        let _lease = gate
            .register(
                gen,
                Active::Tcp(remote.try_clone().unwrap(), ctrl.try_clone().unwrap()),
            )
            .unwrap();
        send_socket(&ctrl, &remote).unwrap();
        let mut received = receive_fd(&client);
        received.write_all(b"x").unwrap();
        let mut b = [0];
        peer.read_exact(&mut b).unwrap();
        assert_eq!(b, [b'x']);
        gate.change(false, None).unwrap();
        assert!(gate.snapshot().is_none());
        assert_eq!(peer.read(&mut b).unwrap(), 0);
        gate.change(true, None).unwrap();
        assert!(gate.register(gen, Active::Tcp(remote, ctrl)).is_none());
    }
    #[test]
    fn control_eof_or_byte_revokes_retained_scm_duplicate() {
        for byte in [false, true] {
            let l = listener();
            let port = l.local_addr().unwrap().port();
            let mock = thread::spawn(move || {
                let (mut s, _) = l.accept().unwrap();
                s.set_read_timeout(Some(REQUEST)).unwrap();
                let mut h = [0; 3];
                s.read_exact(&mut h).unwrap();
                assert_eq!(h, [5, 1, 0]);
                s.write_all(&[5, 0]).unwrap();
                let mut req = [0; 10];
                s.read_exact(&mut req).unwrap();
                assert_eq!(&req[4..], &target());
                s.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).unwrap();
                // The duplicated TCP fd is still open when control closes.
                assert_eq!(s.read(&mut [0; 1]).unwrap(), 0);
            });
            let gate = Gate::new(proxy(port, vec![]));
            let (server, mut client) = UnixStream::pair().unwrap();
            client.set_read_timeout(Some(REQUEST)).unwrap();
            let g = gate.clone();
            let worker = thread::spawn(move || tunnel(g, server).unwrap());
            client.write_all(b"T").unwrap();
            client.write_all(&target()).unwrap();
            let mut duplicate = receive_fd(&client);
            duplicate.set_read_timeout(Some(REQUEST)).unwrap();
            if byte {
                client.write_all(b"x").unwrap();
            } else {
                drop(client);
            }
            worker.join().unwrap();
            assert_eq!(duplicate.read(&mut [0; 1]).unwrap(), 0);
            mock.join().unwrap();
            assert!(gate.0.lock().unwrap().active.is_empty());
            gate.change(false, None).unwrap();
            assert!(duplicate.write_all(b"x").is_err());
        }
    }
    #[test]
    fn socks_connect_exact_auth_and_target_only_to_mock() {
        let l = listener();
        let port = l.local_addr().unwrap().port();
        let mock = thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            s.set_read_timeout(Some(REQUEST)).unwrap();
            let mut h = [0; 3];
            s.read_exact(&mut h).unwrap();
            assert_eq!(h, [5, 1, 2]);
            s.write_all(&[5, 2]).unwrap();
            let mut auth = [0; 5];
            s.read_exact(&mut auth).unwrap();
            assert_eq!(auth, [1, 1, b'u', 1, b'p']);
            s.write_all(&[1, 0]).unwrap();
            let mut req = [0; 10];
            s.read_exact(&mut req).unwrap();
            assert_eq!(&req[..4], &[5, 1, 0, 1]);
            assert_eq!(&req[4..], &target());
            s.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).unwrap();
            s.write_all(b"ok").unwrap();
        });
        let mut conn = proxy(port, vec![1, 1, b'u', 1, b'p'])
            .connect(target())
            .unwrap();
        let mut out = [0; 2];
        conn.read_exact(&mut out).unwrap();
        assert_eq!(out, *b"ok");
        mock.join().unwrap();
    }
    #[test]
    fn stale_generation_after_proxy_handshake_never_passes_fd() {
        let l = listener();
        let port = l.local_addr().unwrap().port();
        let (ready, started) = mpsc::channel();
        let (resume, go) = mpsc::channel();
        let mock = thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            s.set_read_timeout(Some(REQUEST)).unwrap();
            let mut h = [0; 3];
            s.read_exact(&mut h).unwrap();
            assert_eq!(h, [5, 1, 0]);
            s.write_all(&[5, 0]).unwrap();
            let mut req = [0; 10];
            s.read_exact(&mut req).unwrap();
            ready.send(()).unwrap();
            go.recv_timeout(REQUEST).unwrap();
            s.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).unwrap();
        });
        let gate = Gate::new(proxy(port, vec![]));
        let (server, mut client) = UnixStream::pair().unwrap();
        client.set_read_timeout(Some(REQUEST)).unwrap();
        let g = gate.clone();
        let broker = thread::spawn(move || tunnel(g, server).unwrap());
        client.write_all(b"T").unwrap();
        client.write_all(&target()).unwrap();
        started.recv_timeout(REQUEST).unwrap();
        gate.change(false, None).unwrap();
        gate.change(true, None).unwrap();
        resume.send(()).unwrap();
        assert_eq!(client.read(&mut [0; 1]).unwrap(), 0);
        broker.join().unwrap();
        mock.join().unwrap();
    }
    #[test]
    fn udp_relay_pinned_peer_and_header_filter() {
        let relay = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        relay.set_read_timeout(Some(REQUEST)).unwrap();
        let relay_port = relay.local_addr().unwrap().port();
        let l = listener();
        let port = l.local_addr().unwrap().port();
        let mock = thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            s.set_read_timeout(Some(REQUEST)).unwrap();
            let mut h = [0; 3];
            s.read_exact(&mut h).unwrap();
            assert_eq!(h, [5, 1, 0]);
            s.write_all(&[5, 0]).unwrap();
            let mut req = [0; 10];
            s.read_exact(&mut req).unwrap();
            assert_eq!(req, [5, 3, 0, 1, 0, 0, 0, 0, 0, 0]);
            let p = relay_port.to_be_bytes();
            s.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, p[0], p[1]]).unwrap();
            let mut packet = [0; 64];
            let (n, peer) = relay.recv_from(&mut packet).unwrap();
            assert_eq!(n, 13);
            assert_eq!(&packet[..4], &[0, 0, 0, 1]);
            assert_eq!(&packet[4..10], &target());
            assert_eq!(&packet[10..n], b"abc");
            packet[4] = 1;
            relay.send_to(&packet[..n], peer).unwrap();
            packet[4] = target()[0];
            relay.send_to(&packet[..n], peer).unwrap();
            // The broker closes this associated TCP socket when gate revokes.
            assert_eq!(s.read(&mut [0; 1]).unwrap(), 0);
        });
        let gate = Gate::new(proxy(port, vec![]));
        let (server, mut client) = UnixStream::pair().unwrap();
        client.set_read_timeout(Some(REQUEST)).unwrap();
        let g = gate.clone();
        let thread = thread::spawn(move || {
            let _ = tunnel(g, server);
        });
        client.write_all(b"U").unwrap();
        client.write_all(&target()).unwrap();
        client.write_all(&[0, 3, b'a', b'b', b'c']).unwrap();
        let mut echo = [0; 5];
        client.read_exact(&mut echo).unwrap();
        assert_eq!(echo, [0, 3, b'a', b'b', b'c']);
        gate.change(false, None).unwrap();
        assert_eq!(client.read(&mut [0; 1]).unwrap(), 0);
        thread.join().unwrap();
        mock.join().unwrap();
    }
    #[test]
    fn untrusted_udp_relay_rejected_before_udp_socket() {
        let l = listener();
        let port = l.local_addr().unwrap().port();
        let mock = thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut h = [0; 3];
            s.read_exact(&mut h).unwrap();
            s.write_all(&[5, 0]).unwrap();
            let mut req = [0; 10];
            s.read_exact(&mut req).unwrap();
            s.write_all(&[5, 0, 0, 1, 192, 0, 2, 1, 0, 53]).unwrap();
        });
        assert!(proxy(port, vec![]).associate().is_err());
        mock.join().unwrap();
    }
    #[test]
    fn fixed_cached_binary_and_private_broker_path() {
        let x = Fx::new();
        let path = x.0.join("lyra-gateway");
        let mut f = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o700)
            .open(&path)
            .unwrap();
        f.write_all(b"mock binary metadata only").unwrap();
        drop(f);
        let binary = CachedBinary::open(x.dir()).unwrap();
        let other = Fx::new();
        let cmd = binary.command(&other.dir(), 12345).unwrap();
        assert_eq!(cmd.get_program(), fs::canonicalize(&path).unwrap());
        let args = cmd
            .get_args()
            .map(|s| s.to_string_lossy())
            .collect::<Vec<_>>();
        assert_eq!(args, ["ethernet.sock", "broker.sock", "12345"]);
        fs::rename(&path, x.0.join("old")).unwrap();
        symlink(x.0.join("old"), &path).unwrap();
        assert!(binary.check().is_err());
        let gate = Gate::new(proxy(12345, vec![]));
        let mut broker = Broker::start(&other.dir(), gate).unwrap();
        assert!(fs::symlink_metadata(other.0.join("broker.sock"))
            .unwrap()
            .file_type()
            .is_socket());
        broker.close();
        assert!(!other.0.join("broker.sock").exists());
    }
    #[test]
    fn child_readiness_eof_and_timeout_without_gateway_traffic() {
        let (cancel, _keep) = UnixStream::pair().unwrap();
        let mut cmd = Command::new("/bin/sh");
        cmd.args([
            "-c",
            "printf 'ready\\n'; while IFS= read -r line; do :; done",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
        let mut child = GatewayChild::spawn(&mut cmd).unwrap();
        child
            .ready(cancel.as_raw_fd(), Duration::from_secs(1))
            .unwrap();
        assert!(child.alive().unwrap());
        child.close().unwrap();
        assert!(!child.alive().unwrap());
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "while IFS= read -r line; do :; done"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = GatewayChild::spawn(&mut cmd).unwrap();
        assert!(child
            .ready(cancel.as_raw_fd(), Duration::from_millis(40))
            .is_err());
        child.close().unwrap();
        assert!(!child.alive().unwrap());
    }
    #[test]
    fn typed_updates_and_owner_eof_disable_without_reconnect() {
        let x = Fx::new();
        let gate = Gate::new(proxy(12345, vec![]));
        let broker = Broker::start(&x.dir(), gate.clone()).unwrap();
        let (input, mut owner) = UnixStream::pair().unwrap();
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "while IFS= read -r line; do :; done"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = GatewayChild::spawn(&mut cmd).unwrap();
        let g = gate.clone();
        let worker = thread::spawn(move || {
            let mut out = Vec::new();
            control_loop(&g, &broker, &mut child, input.as_raw_fd(), &mut out).unwrap();
            assert!(!child.alive().unwrap());
            out
        });
        owner.write_all(b"{\"enabled\":false}\n{\"enabled\":true,\"proxy\":{\"host\":\"127.0.0.1\",\"port\":54321,\"auth\":[]}}\n").unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while !gate
            .snapshot()
            .is_some_and(|(g, p)| g == 1 && p.port == 54321)
        {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        drop(owner);
        assert_eq!(worker.join().unwrap(), b"ok\nok\n");
        assert!(gate.snapshot().is_none());
    }
    #[test]
    fn go_child_death_revokes_all_already_passed_descriptors() {
        let x = Fx::new();
        let gate = Gate::new(proxy(12345, vec![]));
        let broker = Broker::start(&x.dir(), gate.clone()).unwrap();
        let l = listener();
        let remote = TcpStream::connect(l.local_addr().unwrap()).unwrap();
        let (mut peer, _) = l.accept().unwrap();
        peer.set_read_timeout(Some(REQUEST)).unwrap();
        let (ctrl, client) = UnixStream::pair().unwrap();
        let (gen, _) = gate.snapshot().unwrap();
        let _lease = gate
            .register(
                gen,
                Active::Tcp(remote.try_clone().unwrap(), ctrl.try_clone().unwrap()),
            )
            .unwrap();
        send_socket(&ctrl, &remote).unwrap();
        let _received = receive_fd(&client);
        let mut child = GatewayChild::spawn(
            Command::new("/bin/sh")
                .args(["-c", "while IFS= read -r line; do :; done"])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null()),
        )
        .unwrap();
        // Only this disposable mock child is signalled.
        child.0.kill().unwrap();
        child.0.wait().unwrap();
        let (input, _owner) = UnixStream::pair().unwrap();
        control_loop(
            &gate,
            &broker,
            &mut child,
            input.as_raw_fd(),
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(peer.read(&mut [0; 1]).unwrap(), 0);
        assert!(gate.snapshot().is_none());
    }
    #[test]
    fn existing_cached_gateway_can_start_and_eof_without_traffic() {
        let Some(path) = std::env::var_os("LYRA_GATEWAY_CACHE_TEST_DIR") else {
            return;
        };
        let binary = CachedBinary::open(File::open(path).unwrap()).unwrap();
        let x = Fx::new();
        let gate = Gate::new(proxy(9, vec![]));
        let mut broker = Broker::start(&x.dir(), gate).unwrap();
        let (cancel, _keep) = UnixStream::pair().unwrap();
        let mut child = GatewayChild::spawn(&mut binary.command(&x.dir(), 0).unwrap()).unwrap();
        child
            .ready(cancel.as_raw_fd(), Duration::from_secs(5))
            .unwrap();
        assert!(fs::symlink_metadata(x.0.join("ethernet.sock"))
            .unwrap()
            .file_type()
            .is_socket());
        child.close().unwrap();
        broker.close();
        assert!(!child.alive().unwrap());
    }
}

include!("owner/live_gateway.rs");
include!("owner/live_gateway_binding.rs");
