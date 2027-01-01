//! Hot FUSE numeric request decoding and version-checked raw file reads.
//! The mount namespace resolves approved node IDs; the host controller keeps
//! authorization and exact projected content policy. A read plan names only
//! its already-open FD.
#[repr(C)]
#[derive(Default)]
pub struct Decoded {
    pub unique: u64,
    pub node: u64,
    pub fh: u64,
    pub offset: u64,
    pub op: u32,
    pub size: u32,
    pub error: i32,
    pub path: *const u8,
    pub path_len: usize,
    pub target: *const u8,
    pub target_len: usize,
    pub flags: u32,
    pub mode: u32,
}
fn u32_at(data: &[u8], pos: usize) -> u32 {
    u32::from_le_bytes(data[pos..pos + 4].try_into().unwrap())
}
fn u64_at(data: &[u8], pos: usize) -> u64 {
    u64::from_le_bytes(data[pos..pos + 8].try_into().unwrap())
}

pub fn decode(packet: &[u8]) -> Decoded {
    if packet.len() < 40 {
        return Decoded {
            error: 22,
            ..Decoded::default()
        };
    }
    let mut result = Decoded {
        unique: u64_at(packet, 8),
        node: u64_at(packet, 16),
        op: u32_at(packet, 4),
        ..Decoded::default()
    };
    if matches!(result.op, 2 | 42) {
        return result;
    }
    if u32_at(packet, 0) as usize != packet.len() {
        result.error = 22;
        return result;
    }
    if matches!(result.op, 15 | 16 | 28) {
        if packet.len() < 60 {
            result.error = 22;
            return result;
        }
        result.fh = u64_at(packet, 40);
        result.offset = u64_at(packet, 48);
        result.size = u32_at(packet, 56);
        if result.size > 131072 || (result.op == 16 && packet.len() != 80 + result.size as usize) {
            result.error = 22
        }
    }
    result
}

// Standalone decoding is used by direct host/fixture callers. The actual
// VM transport obtains the same decoded fields from lyra_files_next.
#[no_mangle]
unsafe extern "C" fn lyra_fuse_decode(packet: *const u8, len: usize, out: &mut Decoded) {
    *out = if packet.is_null() || len > crate::wire::LIMIT {
        Decoded {
            error: 22,
            ..Decoded::default()
        }
    } else {
        decode(std::slice::from_raw_parts(packet, len))
    };
}

#[repr(C)]
#[derive(Default)]
pub struct ReadPlan {
    pub fd: i32,
    pub size: u32,
    pub unique: u64,
    pub offset: u64,
    pub length: u64,
    pub dev: u64,
    pub ino: u64,
    pub mtime: i64,
    pub mtime_ns: i64,
    pub ctime: i64,
    pub ctime_ns: i64,
    pub mode: u32,
    pub errors: *const i32,
    pub file: *mut crate::open_file::OpenFile,
    pub operation: u32,
}
#[cfg(unix)]
pub fn checked_read(plan: &ReadPlan, offset: u64, data: &mut [u8]) -> Result<usize, i32> {
    use std::{
        fs::File,
        io::ErrorKind,
        mem::ManuallyDrop,
        os::{
            fd::FromRawFd,
            unix::fs::{FileExt, MetadataExt},
        },
    };
    if plan.fd < 0 {
        return Err(9);
    }
    // The controller owns this already-authorized descriptor until the
    // synchronous exchange completes (including both version checks).
    let file = ManuallyDrop::new(unsafe { File::from_raw_fd(plan.fd) });
    let err = |e: std::io::Error| {
        let n = e.raw_os_error().unwrap_or(0);
        if plan.errors.is_null() || !(0..256).contains(&n) {
            5
        } else {
            unsafe { *plan.errors.add(n as usize) }
        }
    };
    let check = || {
        let m = file.metadata().map_err(err)?;
        if !m.is_file()
            || m.nlink() != 1
            || (
                m.dev(),
                m.ino(),
                m.size(),
                m.mtime(),
                m.mtime_nsec(),
                m.ctime(),
                m.ctime_nsec(),
                m.mode() & 0o7777,
            ) != (
                plan.dev,
                plan.ino,
                plan.length,
                plan.mtime,
                plan.mtime_ns,
                plan.ctime,
                plan.ctime_ns,
                plan.mode,
            )
        {
            return Err(16);
        }
        Ok(())
    };
    check()?;
    let n = if offset >= plan.length || data.is_empty() {
        0
    } else {
        loop {
            match file.read_at(data, offset) {
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                outcome => break outcome.map_err(err)?,
            }
        }
    };
    check()?;
    Ok(n)
}
#[cfg(not(unix))]
pub fn checked_read(_: &ReadPlan, _: u64, _: &mut [u8]) -> Result<usize, i32> {
    Err(95)
}

pub fn render_read(plan: &ReadPlan, packet: &mut [u8]) -> usize {
    let count = plan.size as usize;
    let result = if count > 131072 || packet.len() < 80 + count {
        Err(22)
    } else if plan.operation == 16 {
        if plan.file.is_null() {
            Err(22)
        } else {
            let file = unsafe { &mut *plan.file };
            match file.write(plan, plan.offset, &packet[80..80 + count]) {
                Ok(()) => {
                    packet[16..20].copy_from_slice(&plan.size.to_le_bytes());
                    packet[20..24].fill(0);
                    Ok(8)
                }
                Err(code) => Err(code),
            }
        }
    } else if plan.operation == 15 {
        let data = &mut packet[16..16 + count];
        if plan.file.is_null() {
            checked_read(plan, plan.offset, data)
        } else {
            unsafe { &*plan.file }.read(plan, data)
        }
    } else {
        Err(22)
    };
    let (n, code) = match result {
        Ok(n) => (n, 0),
        Err(code) => (0, -code),
    };
    let len = 16 + n;
    packet[..4].copy_from_slice(&(len as u32).to_le_bytes());
    packet[4..8].copy_from_slice(&code.to_le_bytes());
    packet[8..16].copy_from_slice(&plan.unique.to_le_bytes());
    len
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decode_preserves_forget_and_rejects_bad_io_lengths() {
        let mut p = vec![0; 80 + 4];
        let len = p.len() as u32;
        p[..4].copy_from_slice(&len.to_le_bytes());
        p[4..8].copy_from_slice(&16u32.to_le_bytes());
        p[40..48].copy_from_slice(&4u64.to_le_bytes());
        p[48..56].copy_from_slice(&9u64.to_le_bytes());
        p[56..60].copy_from_slice(&4u32.to_le_bytes());
        let d = decode(&p);
        assert_eq!((d.op, d.fh, d.offset, d.size, d.error), (16, 4, 9, 4, 0));
        p[56..60].copy_from_slice(&5u32.to_le_bytes());
        assert_eq!(decode(&p).error, 22);
        p[4..8].copy_from_slice(&2u32.to_le_bytes());
        assert_eq!(decode(&p[..40]).error, 0);
    }
}
