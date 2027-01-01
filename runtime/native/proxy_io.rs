// Fixed private virtio stream. Only one connection at a time per lane.
// Zero-length records close the stream in both directions. Framing errors
// retire the entire lane, never resynchronise into a later connection.
use std::{
    io::{self, Read, Write},
    net::{Shutdown, TcpStream},
    os::fd::AsRawFd,
    time::{Duration, Instant},
};
pub const CHUNK: usize = 8192;
pub fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}
pub fn frame(w: &mut impl Write, data: &[u8]) -> io::Result<()> {
    if data.len() > CHUNK {
        return Err(invalid());
    }
    w.write_all(&(data.len() as u16).to_be_bytes())?;
    w.write_all(data)
}
pub fn receive(r: &mut impl Read, data: &mut [u8]) -> io::Result<usize> {
    let mut size = [0; 2];
    r.read_exact(&mut size)?;
    let n = u16::from_be_bytes(size) as usize;
    if n > data.len() {
        return Err(invalid());
    }
    r.read_exact(&mut data[..n])?;
    Ok(n)
}
// After a local close we drain only to the peer's explicit close record.
// All host writes have deadlines. A broken or stalled peer loses the lane.
pub fn tunnel<C: Read + Write + AsRawFd>(wire: &mut C, mut tcp: TcpStream) -> io::Result<()> {
    tcp.set_write_timeout(Some(Duration::from_secs(3)))?;
    let mut data = [0; CHUNK];
    let mut closed = false;
    let mut last = Instant::now();
    loop {
        let mut poll = [
            libc::pollfd {
                fd: wire.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: if closed { -1 } else { tcp.as_raw_fd() },
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        let rc = unsafe { libc::poll(poll.as_mut_ptr(), 2, 500) };
        if rc < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        if closed && last.elapsed() > Duration::from_secs(5) {
            return Err(invalid());
        }
        if poll[0].revents != 0 {
            let n = receive(wire, &mut data)?;
            if n == 0 {
                if !closed {
                    frame(wire, &[])?;
                }
                let _ = tcp.shutdown(Shutdown::Both);
                return Ok(());
            }
            if !closed {
                last = Instant::now();
                if tcp.write_all(&data[..n]).is_err() {
                    frame(wire, &[])?;
                    closed = true;
                }
            }
        }
        if !closed && (poll[1].revents != 0 || last.elapsed() > Duration::from_secs(120)) {
            last = Instant::now();
            let n = if poll[1].revents == 0 {
                0
            } else {
                tcp.read(&mut data).unwrap_or(0)
            };
            frame(wire, &data[..n])?;
            closed = n == 0;
        }
    }
}
