//! Guest half of the same private virtio framing as the host core.
use std::{
    io::{self, Read, Write},
    sync::atomic::{AtomicBool, Ordering},
};
pub const LIMIT: usize = 256 * 1024;
pub const HEADER: usize = 20;
pub static STOP: AtomicBool = AtomicBool::new(false);
pub fn stopping() -> bool {
    STOP.load(Ordering::Relaxed)
}

fn read_exact(r: &mut impl Read, mut target: &mut [u8]) -> io::Result<()> {
    while !target.is_empty() {
        if stopping() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        match r.read(target) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => target = &mut target[n..],
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
fn write_all(w: &mut impl Write, mut data: &[u8]) -> io::Result<()> {
    while !data.is_empty() {
        if stopping() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        match w.write(data) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => data = &data[n..],
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

pub struct Frames {
    request: Vec<u8>,
    response: Vec<u8>,
}
impl Frames {
    pub fn new() -> Self {
        Self {
            request: vec![0; HEADER + LIMIT],
            response: vec![0; LIMIT],
        }
    }
    pub fn packet(&mut self) -> &mut [u8] {
        &mut self.request[HEADER..]
    }
    pub fn exchange(
        &mut self,
        port: &mut (impl Read + Write),
        key: [u8; 16],
        size: usize,
    ) -> io::Result<&[u8]> {
        if size > LIMIT {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.request[..16].copy_from_slice(&key);
        self.request[16..HEADER].copy_from_slice(&(size as u32).to_le_bytes());
        write_all(port, &self.request[..HEADER + size])?;
        let mut length = [0; 4];
        read_exact(port, &mut length)?;
        let n = u32::from_le_bytes(length) as usize;
        if n > LIMIT {
            return Err(io::ErrorKind::InvalidData.into());
        }
        read_exact(port, &mut self.response[..n])?;
        Ok(&self.response[..n])
    }
    pub fn catalog(&mut self, port: &mut (impl Read + Write), refresh: bool) -> io::Result<&[u8]> {
        self.packet()[0] = 1;
        self.exchange(port, [0; 16], usize::from(refresh))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::{os::unix::net::UnixStream, thread};
    #[test]
    fn catalog_poll_packet_and_empty_forget_reply() {
        let (mut host, mut guest) = UnixStream::pair().unwrap();
        let reply = thread::spawn(move || {
            host.set_read_timeout(Some(std::time::Duration::from_secs(2)))
                .unwrap();
            let mut hdr = [0; HEADER];
            Read::read_exact(&mut host, &mut hdr).unwrap();
            assert_eq!(hdr, [0; HEADER]);
            host.write_all(&[3, 0]).unwrap();
            host.write_all(&[0, 0, b'a', b'b', b'c']).unwrap();
            Read::read_exact(&mut host, &mut hdr).unwrap();
            assert_eq!(&hdr[..16], &[0; 16]);
            assert_eq!(&hdr[16..], &[1, 0, 0, 0]);
            let mut poll = [0];
            Read::read_exact(&mut host, &mut poll).unwrap();
            assert_eq!(poll, [1]);
            host.write_all(&[0; 4]).unwrap();
            Read::read_exact(&mut host, &mut hdr).unwrap();
            assert_eq!(&hdr[..16], b"1234567890abcdef");
            assert_eq!(
                u32::from_le_bytes(hdr[16..].try_into().unwrap()) as usize,
                LIMIT
            );
            let mut packet = vec![0; LIMIT];
            Read::read_exact(&mut host, &mut packet).unwrap();
            assert_eq!(packet, vec![0xab; LIMIT]);
            host.write_all(&[0; 4]).unwrap();
        });
        let mut f = Frames::new();
        assert_eq!(f.catalog(&mut guest, false).unwrap(), b"abc");
        assert!(f.catalog(&mut guest, true).unwrap().is_empty());
        f.packet().fill(0xab);
        assert!(f
            .exchange(&mut guest, *b"1234567890abcdef", LIMIT)
            .unwrap()
            .is_empty());
        reply.join().unwrap();
    }
    #[test]
    fn rejects_oversized_response() {
        let (mut host, mut guest) = UnixStream::pair().unwrap();
        host.write_all(&((LIMIT + 1) as u32).to_le_bytes()).unwrap();
        assert!(Frames::new().catalog(&mut guest, false).is_err());
    }
}
