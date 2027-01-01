use std::io::{self, ErrorKind, IoSlice, Read, Write};

pub const LIMIT: usize = 256 * 1024;
const FUSE_HEADER: usize = 40;

fn invalid() -> io::Error {
    ErrorKind::InvalidData.into()
}

#[derive(Debug, PartialEq, Eq)]
pub enum Request {
    Catalog(bool),
    Packet { size: usize, mount: usize },
}

pub fn read(
    r: &mut impl Read,
    key: &mut [u8; 16],
    data: &mut [u8],
    allowed: &[[u8; 16]],
) -> io::Result<Request> {
    read_checked(r, key, data, |key| {
        allowed.iter().position(|entry| entry == key)
    })
}

/// Resolve the key after reading its header, so an idle frame reader does
/// not retain an obsolete catalog. The caller must authorize again before
/// executing the frame because the body may have arrived after revocation.
pub(crate) fn read_checked(
    r: &mut impl Read,
    key: &mut [u8; 16],
    data: &mut [u8],
    resolve: impl FnOnce(&[u8; 16]) -> Option<usize>,
) -> io::Result<Request> {
    let mut header = [0; 20];
    r.read_exact(&mut header)?;
    key.copy_from_slice(&header[..16]);
    let size = u32::from_le_bytes(header[16..].try_into().unwrap()) as usize;
    if *key == [0; 16] {
        match size {
            0 => return Ok(Request::Catalog(false)),
            1 => {
                let mut tag = [0];
                r.read_exact(&mut tag)?;
                return if tag == [1] {
                    Ok(Request::Catalog(true))
                } else {
                    Err(invalid())
                };
            }
            _ => return Err(invalid()),
        }
    }
    if !(FUSE_HEADER..=LIMIT).contains(&size)
        || size > data.len()
        || !key
            .iter()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
    {
        return Err(invalid());
    }
    // Validate the immutable catalog before reading even one byte of a body.
    // Reuse the matched slot for the namespace instead of scanning twice.
    let mount = resolve(key).ok_or_else(invalid)?;
    r.read_exact(&mut data[..size])?;
    Ok(Request::Packet { size, mount })
}

pub fn send(w: &mut impl Write, data: &[u8]) -> io::Result<()> {
    if data.len() > LIMIT {
        return Err(invalid());
    }
    let header = (data.len() as u32).to_le_bytes();
    let mut parts = [IoSlice::new(&header), IoSlice::new(data)];
    let mut remaining = &mut parts[..];
    while !remaining.is_empty() {
        match w.write_vectored(remaining) {
            Ok(0) => return Err(ErrorKind::WriteZero.into()),
            Ok(n) => IoSlice::advance_slices(&mut remaining, n),
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    const KEY: [u8; 16] = *b"1234abcdeffedcba";
    fn frame(key: [u8; 16], size: u32, body: &[u8]) -> Vec<u8> {
        [key.as_slice(), &size.to_le_bytes(), body].concat()
    }
    struct Pieces<T>(T);
    impl<T: Read> Read for Pieces<T> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = 3.min(buf.len());
            self.0.read(&mut buf[..n])
        }
    }
    impl Write for Pieces<Vec<u8>> {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            let n = 3.min(buf.len());
            self.0.extend_from_slice(&buf[..n]);
            Ok(n)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    #[test]
    fn fragmented_catalog_data_and_short_writes() {
        let mut buf = vec![0; LIMIT];
        let packet = vec![0xfe; LIMIT];
        let mut r = Pieces(Cursor::new(
            [
                frame([0; 16], 0, &[]),
                frame([0; 16], 1, &[1]),
                frame(KEY, LIMIT as u32, &packet),
            ]
            .concat(),
        ));
        let mut key = [0; 16];
        assert_eq!(
            read(&mut r, &mut key, &mut buf, &[KEY]).unwrap(),
            Request::Catalog(false)
        );
        assert_eq!(
            read(&mut r, &mut key, &mut buf, &[KEY]).unwrap(),
            Request::Catalog(true)
        );
        assert_eq!(
            read(&mut r, &mut key, &mut buf, &[KEY]).unwrap(),
            Request::Packet {
                size: LIMIT,
                mount: 0
            }
        );
        assert_eq!(key, KEY);
        assert_eq!(buf, packet);
        let mut w = Pieces(Vec::new());
        send(&mut w, &[]).unwrap();
        send(&mut w, b"1234567").unwrap();
        assert_eq!(w.0, [0, 0, 0, 0, 7, 0, 0, 0, 49, 50, 51, 52, 53, 54, 55]);
    }
    #[test]
    fn invalid_or_truncated_frames_fail_closed() {
        let mut buf = vec![0; LIMIT];
        for bad in [
            frame([0; 16], 1, &[0]),
            frame([0; 16], 2, &[]),
            frame(KEY, 39, &[]),
            frame(KEY, u32::MAX, &[]),
            frame(KEY, 40, &[0; 39]),
            frame([0xff; 16], 40, &[0; 40]),
            vec![0; 19],
        ] {
            assert!(read(&mut &bad[..], &mut [0; 16], &mut buf, &[KEY]).is_err());
        }
        assert!(send(&mut Vec::new(), &vec![0; LIMIT + 1]).is_err());
        let unknown = frame(*b"0123456789abcdef", 40, &[]);
        let mut reader = Cursor::new(unknown);
        assert_eq!(
            read(&mut reader, &mut [0; 16], &mut buf, &[KEY])
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidData
        );
        assert_eq!(reader.position(), 20);
    }
}
