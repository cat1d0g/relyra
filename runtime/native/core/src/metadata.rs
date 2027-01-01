//! Serialize ordinary Linux FUSE attr/entry responses. Policy and size (guest
//! projected length or this handle's dirty length) are provided by the owner
//! filesystem controller after its visibility/version checks.
#[repr(C)]
pub struct MetaPlan {
    pub unique: u64,
    pub node: u64,
    pub size: u64,
    pub seconds: u64,
    pub nanos: u32,
    pub host_mode: u32,
    pub folder: u8,
    pub writable: u8,
    pub kind: u8,
}
fn put_u64(out: &mut [u8], at: usize, value: u64) {
    out[at..at + 8].copy_from_slice(&value.to_le_bytes());
}
fn put_u32(out: &mut [u8], at: usize, value: u32) {
    out[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn payload(plan: &MetaPlan, out: &mut [u8]) -> Option<usize> {
    let prefix = match plan.kind {
        0 => 0,
        1 => 16,
        2 => 40,
        _ => return None,
    };
    let size = prefix + 88;
    if out.len() < size {
        return None;
    }
    out[..size].fill(0);
    if plan.kind == 2 {
        put_u64(out, 0, plan.node);
        put_u64(out, 8, 1);
    }
    let attr = &mut out[prefix..size];
    for (i, v) in [
        plan.node,
        plan.size,
        plan.size.div_ceil(512),
        plan.seconds,
        plan.seconds,
        plan.seconds,
    ]
    .into_iter()
    .enumerate()
    {
        put_u64(attr, i * 8, v);
    }
    let folder = plan.folder != 0;
    let mode = if folder {
        0o040755
    } else {
        0o100644 | (plan.host_mode & 0o111)
    };
    let mode = if plan.writable != 0 {
        mode
    } else {
        mode & !0o222
    };
    for (i, v) in [
        plan.nanos,
        plan.nanos,
        plan.nanos,
        mode,
        if folder { 2 } else { 1 },
        1000,
        1000,
        0,
        4096,
        0,
    ]
    .into_iter()
    .enumerate()
    {
        put_u32(attr, 48 + i * 4, v);
    }
    Some(size)
}
pub fn render_wire(plan: &MetaPlan, out: &mut [u8]) -> usize {
    let (n, error) = match payload(plan, &mut out[16..]) {
        Some(n) => (n, 0),
        None => (0, -22i32),
    };
    let size = 16 + n;
    put_u32(out, 0, size as u32);
    out[4..8].copy_from_slice(&error.to_le_bytes());
    put_u64(out, 8, plan.unique);
    size
}
#[no_mangle]
unsafe extern "C" fn lyra_fuse_meta(plan: &MetaPlan, out: *mut u8, cap: usize) -> i32 {
    if out.is_null() || cap > 128 {
        return -1;
    }
    payload(plan, std::slice::from_raw_parts_mut(out, cap)).map_or(-1, |n| n as i32)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_entry_and_getattr_layout() {
        let mut plan = MetaPlan {
            unique: 31,
            node: 9,
            size: 513,
            seconds: 61,
            nanos: 42,
            host_mode: 0o100755,
            folder: 0,
            writable: 0,
            kind: 2,
        };
        let mut out = [0u8; 144];
        assert_eq!(render_wire(&plan, &mut out), 144);
        assert_eq!(u64::from_le_bytes(out[16..24].try_into().unwrap()), 9);
        let attr = &out[56..];
        assert_eq!(u64::from_le_bytes(attr[16..24].try_into().unwrap()), 2);
        assert_eq!(
            u32::from_le_bytes(attr[60..64].try_into().unwrap()),
            0o100555
        );
        plan.kind = 1;
        assert_eq!(render_wire(&plan, &mut out), 120);
        assert_eq!(&out[16..32], &[0; 16]);
    }
}
