// No guest DNS, route, host command or destination selection. Translate only
// standard CONNECT requests from applications on this VM's loopback.
#[path = "../../../native/proxy_io.rs"]
mod wire;
use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    net::{TcpListener, TcpStream},
    os::fd::AsRawFd,
    time::{Duration, Instant},
};
use wire::invalid;
fn parse(c: &mut TcpStream, http: bool) -> io::Result<Vec<u8>> {
    if http {
        let deadline = Instant::now() + Duration::from_secs(4);
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            if head.len() >= 8192 || Instant::now() > deadline {
                return Err(invalid());
            }
            let mut b = [0];
            c.read_exact(&mut b)?;
            head.push(b[0]);
        }
        let line = std::str::from_utf8(&head)
            .map_err(|_| invalid())?
            .split("\r\n")
            .next()
            .ok_or_else(invalid)?;
        let mut parts = line.split(' ');
        if parts.next() != Some("CONNECT") {
            return Err(invalid());
        }
        let addr = parts.next().ok_or_else(invalid)?;
        if !matches!(parts.next(), Some("HTTP/1.1" | "HTTP/1.0")) || parts.next().is_some() {
            return Err(invalid());
        }
        Ok(addr.to_ascii_lowercase().into_bytes())
    } else {
        let mut head = [0; 2];
        c.read_exact(&mut head)?;
        if head[0] != 5 || head[1] == 0 {
            return Err(invalid());
        }
        let mut methods = vec![0; head[1] as usize];
        c.read_exact(&mut methods)?;
        if !methods.contains(&0) {
            c.write_all(&[5, 255])?;
            return Err(invalid());
        }
        c.write_all(&[5, 0])?;
        let mut req = [0; 5];
        c.read_exact(&mut req)?;
        if req[..4] != [5, 1, 0, 3] || req[4] == 0 {
            return Err(invalid());
        }
        let mut name = vec![0; req[4] as usize];
        c.read_exact(&mut name)?;
        let mut port = [0; 2];
        c.read_exact(&mut port)?;
        name.make_ascii_lowercase();
        name.extend_from_slice(format!(":{}", u16::from_be_bytes(port)).as_bytes());
        Ok(name)
    }
}
fn reply(c: &mut TcpStream, http: bool, ok: bool) -> io::Result<()> {
    if http {
        c.write_all(if ok {
            b"HTTP/1.1 200 Connection Established\r\n\r\n"
        } else {
            b"HTTP/1.1 403 Forbidden\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
        })
    } else {
        c.write_all(&[5, if ok { 0 } else { 2 }, 0, 1, 0, 0, 0, 0, 0, 0])
    }
}
fn serve(mut wire: File, listener: TcpListener, http: bool) -> io::Result<()> {
    wire.write_all(b"R")?;
    loop {
        // Quit on host hangup even with no local clients. Two workers can
        // wake for one accept; the losing worker must return to poll.
        let mut fds = [
            libc::pollfd {
                fd: wire.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: listener.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        if unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) } < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        if fds[0].revents != 0 {
            return Ok(());
        }
        let (mut client, _) = match listener.accept() {
            Ok(c) => c,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
            Err(e) => return Err(e),
        };
        client.set_nonblocking(false)?;
        client.set_read_timeout(Some(Duration::from_secs(4)))?;
        client.set_write_timeout(Some(Duration::from_secs(3)))?;
        let request = match parse(&mut client, http) {
            Ok(r) if !r.is_empty() && r.len() <= 260 => r,
            _ => {
                if http {
                    let _ = reply(&mut client, http, false);
                }
                continue;
            }
        };
        wire::frame(&mut wire, &request)?;
        let mut ready = [0];
        wire.read_exact(&mut ready)?;
        if ready == [0] {
            let _ = reply(&mut client, http, false);
            continue;
        }
        if ready != [1] {
            return Err(invalid());
        }
        let _ = reply(&mut client, http, true);
        wire::tunnel(&mut wire, client)?;
    }
}
pub fn run() -> io::Result<()> {
    let mut files = vec![];
    for i in 0..2 {
        files.push(
            OpenOptions::new()
                .read(true)
                .write(true)
                .open(format!("/dev/virtio-ports/org.lyra.proxy{i}"))?,
        );
    }
    // The service opens only the assigned ports and drops privileges before
    // parsing a single byte. It has no need for root or access to FUSE mounts.
    unsafe {
        if libc::setgroups(0, std::ptr::null()) != 0
            || libc::setgid(65534) != 0
            || libc::setuid(65534) != 0
            || libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    let mut protocol = None;
    for f in &mut files {
        f.write_all(b"LYR1")?;
        let mut b = [0];
        f.read_exact(&mut b)?;
        if !matches!(b[0], 1 | 2) || protocol.is_some_and(|p| p != b[0]) {
            return Err(invalid());
        }
        protocol = Some(b[0]);
    }
    let http = protocol == Some(1);
    let listener = TcpListener::bind(("127.0.0.1", if http { 3128 } else { 1080 }))?;
    listener.set_nonblocking(true)?;
    let other = listener.try_clone()?;
    let file = files.pop().unwrap();
    std::thread::spawn(move || {
        std::process::exit(if serve(file, other, http).is_ok() {
            0
        } else {
            1
        });
    });
    serve(files.pop().unwrap(), listener, http)
}
