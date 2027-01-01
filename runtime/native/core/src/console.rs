//! Bounded serial log. It never writes output to disk and never moves the
//! surviving megabyte of console history when an old chunk is evicted.
use std::collections::{HashSet, VecDeque};
use std::slice;

const CAP: usize = 1024 * 1024;
const READY: &[u8] = b"LYRA_LOCALES_APPLIED";
const FAILED: &[u8] = b"LYRA_LOCALES_FAILED";
const OVERLAP: usize = READY.len() - 1;

pub struct Log {
    bytes: VecDeque<u8>,
    end: u64,
    locale: u8,
    observed_ready: bool,
    observed_mounts: HashSet<[u8; 16]>,
}

#[derive(Debug, Eq, PartialEq)]
pub struct Evidence {
    pub ready: bool,
    pub failed: bool,
    pub acknowledged: Vec<[u8; 16]>,
}

impl Evidence {
    pub(crate) fn write(&self, keys: &[[u8; 16]], out: &mut [u8]) -> i32 {
        for (key, seen) in keys.iter().zip(out.iter_mut()) {
            *seen = u8::from(self.acknowledged.contains(key));
        }
        i32::from(self.ready) | (i32::from(self.failed) << 1)
    }
}

/// # Safety
/// Caller exclusively holds this serial log. Tail, key and result buffers
/// are disjoint and valid for len bytes, count keys and count bytes.
#[no_mangle]
pub unsafe extern "C" fn lyra_log_observe(
    log: &mut Log,
    tail: *const u8,
    len: usize,
    keys: *const u8,
    count: usize,
    required: usize,
    monitor: u8,
    blocked: u8,
    out: *mut u8,
) -> i32 {
    if tail.is_null()
        || len > CAP
        || keys.is_null()
        || out.is_null()
        || count > 128
        || required > count
        || monitor > 1
        || blocked > 1
    {
        return -1;
    }
    let tail = slice::from_raw_parts(tail, len);
    let keys = slice::from_raw_parts(keys.cast::<[u8; 16]>(), count);
    let out = slice::from_raw_parts_mut(out, count);
    log.observe(tail, keys, required, monitor != 0, blocked != 0)
        .map_or(-1, |e| e.write(keys, out))
}

impl Log {
    pub(crate) fn observe(
        &mut self,
        tail: &[u8],
        keys: &[[u8; 16]],
        required_count: usize,
        monitor_failures: bool,
        externally_blocked: bool,
    ) -> Option<Evidence> {
        let mut result = vec![0u8; keys.len()];
        let flags = unsafe {
            crate::vm::lyra_vm_evidence(
                tail.as_ptr(),
                tail.len(),
                keys.as_ptr().cast(),
                keys.len(),
                required_count,
                u8::from(monitor_failures),
                result.as_mut_ptr(),
            )
        };
        if flags < 0 {
            return None;
        }
        self.observed_ready |= flags & 1 != 0;
        let failed = monitor_failures && flags & 2 != 0;
        if failed || externally_blocked {
            return Some(Evidence {
                ready: self.observed_ready,
                failed,
                acknowledged: vec![],
            });
        }
        for (&key, seen) in keys.iter().zip(result) {
            if seen != 0 {
                self.observed_mounts.insert(key);
            }
        }
        let mut acknowledged = self.observed_mounts.iter().copied().collect::<Vec<_>>();
        acknowledged.sort();
        Some(Evidence {
            ready: self.observed_ready,
            failed,
            acknowledged,
        })
    }

    fn new() -> Self {
        Self {
            bytes: VecDeque::new(),
            end: 0,
            locale: 0,
            observed_ready: false,
            observed_mounts: HashSet::new(),
        }
    }

    fn copy(&self, start: usize, out: &mut [u8]) {
        let (a, b) = self.bytes.as_slices();
        let first = a.len().saturating_sub(start).min(out.len());
        if first > 0 {
            out[..first].copy_from_slice(&a[start..start + first]);
        }
        let rest = out.len() - first;
        if rest > 0 {
            let at = start.saturating_sub(a.len());
            out[first..].copy_from_slice(&b[at..at + rest]);
        }
    }

    fn append(&mut self, data: &[u8]) {
        if self.locale == 0 {
            // Search across chunk boundaries without joining or scanning history.
            let keep = self.bytes.len().min(OVERLAP);
            let take = data.len().min(OVERLAP);
            let mut seam = [0; OVERLAP * 2];
            self.copy(self.bytes.len() - keep, &mut seam[..keep]);
            seam[keep..keep + take].copy_from_slice(&data[..take]);
            for (marker, code) in [(READY, 1), (FAILED, 2)] {
                let found = |text: &[u8]| text.windows(marker.len()).any(|s| s == marker);
                if found(&seam[..keep + take]) || found(data) {
                    self.locale = code;
                    break;
                }
            }
        }
        let tail = &data[data.len().saturating_sub(CAP)..];
        let discard = (self.bytes.len() + tail.len()).saturating_sub(CAP);
        self.bytes.drain(..discard);
        self.bytes.extend(tail);
        self.end += data.len() as u64;
    }
}

#[no_mangle]
pub extern "C" fn lyra_log_new() -> *mut Log {
    Box::into_raw(Box::new(Log::new()))
}

/// # Safety
/// A unique pointer returned by new; no further calls after drop.
#[no_mangle]
pub unsafe extern "C" fn lyra_log_drop(log: *mut Log) {
    drop(Box::from_raw(log));
}

/// # Safety
/// Exclusive live log and readable input for n bytes (at most one serial read).
#[no_mangle]
pub unsafe extern "C" fn lyra_log_append(log: &mut Log, data: *const u8, n: usize) -> u8 {
    if n > 65536 || data.is_null() || log.end.checked_add(n as u64).is_none() {
        return 255;
    }
    log.append(slice::from_raw_parts(data, n));
    log.locale
}

/// # Safety
/// A live log not concurrently being changed; dst writable for cap bytes.
/// Returns number of copied bytes or -1 if cursor is beyond the end.
#[no_mangle]
pub unsafe extern "C" fn lyra_log_read(
    log: &Log,
    cursor: u64,
    dst: *mut u8,
    cap: usize,
    actual: &mut u64,
) -> i32 {
    if cap > 65536 || dst.is_null() || cursor > log.end {
        return -1;
    }
    let first = log.end - log.bytes.len() as u64;
    *actual = cursor.max(first);
    let count = (log.end - *actual).min(cap as u64) as usize;
    log.copy(
        (*actual - first) as usize,
        slice::from_raw_parts_mut(dst, count),
    );
    count as i32
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_marker_splits_and_rollover() {
        for (marker, code) in [(READY, 1), (FAILED, 2)] {
            for split in 0..=marker.len() {
                let mut log = Log::new();
                log.append(&marker[..split]);
                log.append(&marker[split..]);
                log.append(&vec![0xfe; CAP + 17]);
                assert_eq!(log.locale, code);
                assert_eq!(log.bytes.len(), CAP);
                let mut out = [0; 512];
                let mut actual = 0;
                let n = unsafe { lyra_log_read(&log, 0, out.as_mut_ptr(), out.len(), &mut actual) };
                assert_eq!(n, 512);
                assert_eq!(actual, marker.len() as u64 + 17);
                assert_eq!(out, [0xfe; 512]);
            }
        }
    }
    #[test]
    fn cursors_follow_wrap_without_replaying_or_skipping() {
        let data: Vec<_> = (0..CAP + 9321).map(|i| (i % 251) as u8).collect();
        let mut log = Log::new();
        for part in data.chunks(48583) {
            log.append(part);
        }
        let mut out = vec![0; 65536];
        let mut actual = 0;
        let mut cur = 0;
        while cur < log.end {
            let n = unsafe { lyra_log_read(&log, cur, out.as_mut_ptr(), out.len(), &mut actual) };
            assert!(n > 0);
            assert_eq!(actual, cur.max(9321));
            assert_eq!(
                out[..n as usize],
                data[actual as usize..actual as usize + n as usize]
            );
            cur = actual + n as u64;
        }
        let get = |cur| unsafe { lyra_log_read(&log, cur, [0].as_mut_ptr(), 1, &mut 0) };
        assert_eq!(get(log.end), 0);
        assert_eq!(get(log.end + 1), -1);
    }
}
