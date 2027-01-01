//! Conservative literal-presence check. It applies no replacements or
//! boundary rules; a positive result always goes through the original matcher.
use std::slice;

struct Needle {
    bytes: Vec<u8>,
    anchor: usize,
}

impl Needle {
    fn new(bytes: Vec<u8>) -> Self {
        // Prefer distinctive literal bytes. This is purely a search hint:
        // every occurrence of the complete token contains the chosen byte.
        let anchor = bytes
            .iter()
            .enumerate()
            .min_by_key(|(_, b)| match **b {
                128..=255 => 0,
                b'/' | b'\\' | b':' | b'%' | b'-' | b'.' => 1,
                b'0'..=b'9' => 2,
                b'A'..=b'Z' => 3,
                _ => 4,
            })
            .unwrap()
            .0;
        Self { bytes, anchor }
    }
    fn contains(&self, data: &[u8]) -> bool {
        if data.len() < self.bytes.len() {
            return false;
        }
        let mut cursor = self.anchor;
        // An anchor beyond the last feasible start cannot match.
        let end = data.len() - self.bytes.len() + self.anchor + 1;
        let mut attempts = 0;
        while cursor < end {
            let Some(found) = find_byte(&data[cursor..end], self.bytes[self.anchor]) else {
                return false;
            };
            let pos = cursor + found;
            let start = pos - self.anchor;
            if data[start..start + self.bytes.len()] == self.bytes {
                return true;
            }
            cursor = pos + 1;
            attempts += 1;
            if attempts == 64 {
                // Dense anchor bytes (for example repeated slash or dash)
                // must not devolve into a libc call per byte.
                return contains_whole(&data[cursor - self.anchor..], &self.bytes);
            }
        }
        false
    }
}
struct Probe(Vec<Needle>);

#[cfg(unix)]
pub(crate) fn find_byte(data: &[u8], byte: u8) -> Option<usize> {
    use std::ffi::{c_int, c_void};
    extern "C" {
        fn memchr(data: *const c_void, byte: c_int, len: usize) -> *const c_void;
    }
    let found = unsafe { memchr(data.as_ptr().cast(), byte.into(), data.len()) };
    if found.is_null() {
        None
    } else {
        Some(found as usize - data.as_ptr() as usize)
    }
}
#[cfg(not(unix))]
pub(crate) fn find_byte(data: &[u8], byte: u8) -> Option<usize> {
    data.iter().position(|&b| b == byte)
}

#[cfg(unix)]
pub(crate) fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    use std::ffi::c_void;
    extern "C" {
        fn memmem(h: *const c_void, hlen: usize, n: *const c_void, nlen: usize) -> *const c_void;
    }
    let found = unsafe {
        memmem(
            haystack.as_ptr().cast(),
            haystack.len(),
            needle.as_ptr().cast(),
            needle.len(),
        )
    };
    if found.is_null() {
        None
    } else {
        Some(found as usize - haystack.as_ptr() as usize)
    }
}
#[cfg(not(unix))]
pub(crate) fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        Some(0)
    } else {
        haystack
            .windows(needle.len())
            .position(|window| window == needle)
    }
}

pub(crate) fn contains_whole(haystack: &[u8], needle: &[u8]) -> bool {
    find_subslice(haystack, needle).is_some()
}

fn parse(mut raw: &[u8]) -> Option<Probe> {
    let mut keys = Vec::new();
    while !raw.is_empty() {
        let len = u32::from_le_bytes(raw.get(..4)?.try_into().ok()?) as usize;
        raw = &raw[4..];
        if len == 0 || keys.len() >= 1024 {
            return None;
        }
        keys.push(Needle::new(raw.get(..len)?.to_vec()));
        raw = &raw[len..];
    }
    Some(Probe(keys))
}

// The immutable input and probe pointers are owned by the host adapter.
#[no_mangle]
unsafe extern "C" fn lyra_probe_new(raw: *const u8, len: usize) -> *mut Probe {
    if raw.is_null() || len > 4 * 1024 * 1024 {
        return std::ptr::null_mut();
    }
    parse(slice::from_raw_parts(raw, len))
        .map_or(std::ptr::null_mut(), |p| Box::into_raw(Box::new(p)))
}
#[no_mangle]
unsafe extern "C" fn lyra_probe_drop(probe: *mut Probe) {
    drop(Box::from_raw(probe));
}
#[no_mangle]
unsafe extern "C" fn lyra_probe_has(probe: &Probe, data: *const u8, len: usize) -> u8 {
    if data.is_null() {
        return 1;
    } // never accidentally skip the real matcher.
    let bytes = slice::from_raw_parts(data, len);
    u8::from(probe.0.iter().any(|key| key.contains(bytes)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_substrings_not_boundaries() {
        let keys = [
            4u32.to_le_bytes().as_slice(),
            b"abcd",
            2u32.to_le_bytes().as_slice(),
            b"\xc3\xa9",
        ]
        .concat();
        let p = parse(&keys).unwrap();
        for bytes in [
            b"xxabcdyy".as_slice(),
            b"\xc3\xa9".as_slice(),
            b"no".as_slice(),
        ] {
            let expected =
                p.0.iter()
                    .any(|key| bytes.windows(key.bytes.len()).any(|b| b == key.bytes));
            assert_eq!(
                unsafe { lyra_probe_has(&p, bytes.as_ptr(), bytes.len()) },
                u8::from(expected)
            );
        }
        assert!(parse(&[0, 0, 0, 0]).is_none());
    }
}
