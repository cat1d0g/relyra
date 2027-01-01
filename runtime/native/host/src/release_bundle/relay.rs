//! Exact previous gzip.compress(level=9,mtime=0) + canonical base64.
//! Use the platform's installed zlib ABI, not a downloaded crate or shell.
use super::{digest, invalid};
use std::io;
use std::os::raw::{c_int, c_uint, c_ulong};

#[link(name = "z")]
unsafe extern "C" {
    fn compressBound(source_len: c_ulong) -> c_ulong;
    fn compress2(
        dest: *mut u8,
        dest_len: *mut c_ulong,
        source: *const u8,
        source_len: c_ulong,
        level: c_int,
    ) -> c_int;
    fn uncompress2(
        dest: *mut u8,
        dest_len: *mut c_ulong,
        source: *const u8,
        source_len: *mut c_ulong,
    ) -> c_int;
    fn crc32(crc: c_ulong, buf: *const u8, len: c_uint) -> c_ulong;
    fn adler32(adler: c_ulong, buf: *const u8, len: c_uint) -> c_ulong;
}
const MAX: usize = 2 * 1024 * 1024;
const HEADER: [u8; 10] = [0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 2, 255];
const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
pub(crate) fn encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let a = chunk[0];
        let b = chunk.get(1).copied().unwrap_or(0);
        let c = chunk.get(2).copied().unwrap_or(0);
        out.push(B64[(a >> 2) as usize] as char);
        out.push(B64[(((a & 3) << 4) | (b >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 {
            B64[(((b & 15) << 2) | (c >> 6)) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            B64[(c & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}
fn decode(s: &str) -> io::Result<Vec<u8>> {
    if s.is_empty() || s.len() > 3 * 1024 * 1024 || !s.len().is_multiple_of(4) {
        return Err(invalid());
    }
    let mut result = Vec::with_capacity(s.len() / 4 * 3);
    for (i, c) in s.as_bytes().as_chunks::<4>().0.iter().enumerate() {
        let last = i + 1 == s.len() / 4;
        let n = |b| {
            B64.iter()
                .position(|v| *v == b)
                .map(|p| p as u8)
                .ok_or_else(invalid)
        };
        let a = n(c[0])?;
        let b = n(c[1])?;
        result.push((a << 2) | (b >> 4));
        if c[2] == b'=' {
            if !last || c[3] != b'=' || b & 15 != 0 {
                return Err(invalid());
            }
            continue;
        }
        let d = n(c[2])?;
        result.push((b << 4) | (d >> 2));
        if c[3] == b'=' {
            if !last || d & 3 != 0 {
                return Err(invalid());
            }
            continue;
        }
        result.push((d << 6) | n(c[3])?);
    }
    Ok(result)
}
fn crc(data: &[u8]) -> u32 {
    // Bounded 2 MiB input, pointer stays alive for the synchronous C call.
    (unsafe { crc32(0, data.as_ptr(), data.len() as c_uint) }) as u32
}
fn gzip(raw: &[u8]) -> io::Result<Vec<u8>> {
    if raw.is_empty() || raw.len() > MAX {
        return Err(invalid());
    }
    let mut len = unsafe { compressBound(raw.len() as c_ulong) };
    if len as usize > MAX + 65536 {
        return Err(invalid());
    }
    let mut compressed = vec![0; len as usize];
    let rc = unsafe {
        compress2(
            compressed.as_mut_ptr(),
            &mut len,
            raw.as_ptr(),
            raw.len() as c_ulong,
            9,
        )
    };
    if rc != 0 || len < 6 || len as usize > compressed.len() {
        return Err(invalid());
    }
    compressed.truncate(len as usize);
    let mut result = HEADER.to_vec();
    // zlib wrapper: two-byte header and four-byte Adler32 footer.
    result.extend_from_slice(&compressed[2..compressed.len() - 4]);
    result.extend_from_slice(&crc(raw).to_le_bytes());
    result.extend_from_slice(&(raw.len() as u32).to_le_bytes());
    Ok(result)
}
pub(crate) fn encoded(raw: &[u8]) -> io::Result<String> {
    Ok(encode(&gzip(raw)?))
}
pub(super) fn receipt(raw: &[u8]) -> io::Result<Vec<u8>> {
    let encoded = encoded(raw)?;
    let version = &digest(raw)[..16];
    // Exactly the previous Python json.dump field order/default spacing.
    Ok(
        format!("{{\"encoded\": \"{encoded}\", \"version\": \"fuse-rust-1-{version}\"}}")
            .into_bytes(),
    )
}
pub(super) fn verify(raw: &[u8], receipt: &[u8]) -> io::Result<()> {
    if raw.is_empty() || raw.len() > MAX || receipt.len() > 4 * 1024 * 1024 {
        return Err(invalid());
    }
    let value = crate::strict_json::parse(receipt).map_err(|_| invalid())?;
    let fields = value.as_object().ok_or_else(invalid)?;
    if fields.len() != 2
        || value["version"].as_str() != Some(format!("fuse-rust-1-{}", &digest(raw)[..16]).as_str())
    {
        return Err(invalid());
    }
    let bytes = decode(value["encoded"].as_str().ok_or_else(invalid)?)?;
    if bytes.len() < 18 || bytes[..10] != HEADER {
        return Err(invalid());
    }
    let n = bytes.len();
    if bytes[n - 8..n - 4] != crc(raw).to_le_bytes()
        || bytes[n - 4..] != (raw.len() as u32).to_le_bytes()
    {
        return Err(invalid());
    }
    // Re-wrap raw deflate with a fixed zlib header and known Adler32;
    // uncompress2 proves exact input consumed and exact approved bytes.
    // No decompression bomb: output capacity is the manifest-approved raw size.
    let mut wrapped = vec![0x78, 0xda];
    wrapped.extend_from_slice(&bytes[10..n - 8]);
    let adler = unsafe { adler32(1, raw.as_ptr(), raw.len() as c_uint) } as u32;
    wrapped.extend_from_slice(&adler.to_be_bytes());
    let mut out = vec![0; raw.len()];
    let mut len = out.len() as c_ulong;
    let mut src = wrapped.len() as c_ulong;
    let rc = unsafe { uncompress2(out.as_mut_ptr(), &mut len, wrapped.as_ptr(), &mut src) };
    if rc != 0 || src as usize != wrapped.len() || len as usize != raw.len() || out != raw {
        return Err(invalid());
    }
    Ok(())
}
