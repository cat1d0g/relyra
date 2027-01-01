//! Open edit state shared by direct host callers and the live FUSE loop.
//! The caller owns the authorized descriptor and exact path/version policy;
//! this owns the pending byte buffer, growth limit and poisoned-save state.
use crate::fuse::{checked_read, ReadPlan};
use std::slice;

pub const MAX_EDIT: u64 = 64 * 1024 * 1024;

pub struct OpenFile {
    writable: bool,
    raw: bool,
    visible: u64,
    pending: Option<Vec<u8>>,
    failed: bool,
}

impl OpenFile {
    pub(crate) fn new(writable: bool, raw: bool, visible: u64) -> Self {
        Self {
            writable,
            raw,
            visible,
            pending: None,
            failed: false,
        }
    }
    pub(crate) fn raw(&self) -> bool {
        self.raw
    }
    pub fn state(&self) -> i64 {
        if self.failed {
            -2
        } else {
            self.pending.as_ref().map_or(-1, |b| b.len() as i64)
        }
    }
    pub fn pending(&self) -> Option<&[u8]> {
        if self.failed {
            None
        } else {
            self.pending.as_deref()
        }
    }
    fn poison(&mut self, code: i32) -> i32 {
        self.pending = None;
        self.failed = true;
        code
    }
    fn limit(&mut self, size: u64) -> Result<usize, i32> {
        if !self.writable {
            return Err(9);
        }
        if self.failed || size > MAX_EDIT {
            return Err(self.poison(27));
        }
        Ok(size as usize)
    }
    pub(crate) fn seed(&mut self, data: &[u8]) -> Result<(), i32> {
        self.limit(data.len() as u64)?;
        if self.raw || self.pending.is_some() {
            return Err(22);
        }
        let mut bytes = Vec::new();
        if bytes.try_reserve_exact(data.len()).is_err() {
            return Err(self.poison(12));
        }
        bytes.extend_from_slice(data);
        self.pending = Some(bytes);
        Ok(())
    }
    pub fn resize(&mut self, plan: &ReadPlan, size: u64) -> Result<(), i32> {
        let size = self.limit(size)?;
        if let Some(data) = self.pending.as_mut() {
            if size > data.capacity() {
                let capacity = size
                    .max(data.capacity().saturating_mul(2))
                    .min(MAX_EDIT as usize);
                if data.try_reserve_exact(capacity - data.len()).is_err() {
                    return Err(self.poison(12));
                }
            }
            data.resize(size, 0);
            if size < data.capacity() / 2 {
                data.shrink_to_fit();
            }
            return Ok(());
        }
        // Projected first writes must seed their exact original guest bytes
        // via the controller. Never read unprojected host content as a base.
        if !self.raw {
            return Err(22);
        }
        let mut data = Vec::new();
        if data.try_reserve_exact(size).is_err() {
            return Err(self.poison(12));
        }
        data.resize(size, 0);
        let prefix = (self.visible.min(size as u64)) as usize;
        checked_read(plan, 0, &mut data[..prefix])?;
        self.pending = Some(data);
        Ok(())
    }
    pub fn write(&mut self, plan: &ReadPlan, offset: u64, data: &[u8]) -> Result<(), i32> {
        if !self.writable {
            return Err(9);
        }
        let end = offset
            .checked_add(data.len() as u64)
            .ok_or_else(|| self.poison(27))?;
        let old = self
            .pending
            .as_ref()
            .map_or(self.visible, |b| b.len() as u64);
        self.resize(plan, old.max(end))?;
        self.pending.as_mut().unwrap()[offset as usize..end as usize].copy_from_slice(data);
        Ok(())
    }
    pub fn read(&self, plan: &ReadPlan, data: &mut [u8]) -> Result<usize, i32> {
        if let Some(pending) = self.pending() {
            let start = plan.offset.min(pending.len() as u64) as usize;
            let n = data.len().min(pending.len() - start);
            data[..n].copy_from_slice(&pending[start..start + n]);
            Ok(n)
        } else if self.raw {
            checked_read(plan, plan.offset, data)
        } else {
            Err(22)
        }
    }
}

#[no_mangle]
extern "C" fn lyra_open_new(writable: u8, raw: u8, visible: u64) -> *mut OpenFile {
    Box::into_raw(Box::new(OpenFile::new(writable != 0, raw != 0, visible)))
}
#[no_mangle]
unsafe extern "C" fn lyra_open_drop(file: *mut OpenFile) {
    drop(Box::from_raw(file));
}
#[no_mangle]
extern "C" fn lyra_open_state(file: &OpenFile) -> i64 {
    file.state()
}

// Calls are synchronous. The owner pins the file state and any input bytes.
#[no_mangle]
unsafe extern "C" fn lyra_open_seed(file: &mut OpenFile, data: *const u8, len: usize) -> i32 {
    if len != 0 && data.is_null() {
        return 22;
    }
    if len as u64 > MAX_EDIT {
        return file.limit(len as u64).err().unwrap_or(22);
    }
    file.seed(if len == 0 {
        &[]
    } else {
        slice::from_raw_parts(data, len)
    })
    .map_or_else(|e| e, |()| 0)
}
#[no_mangle]
extern "C" fn lyra_open_resize(file: &mut OpenFile, plan: &ReadPlan, size: u64) -> i32 {
    file.resize(plan, size).map_or_else(|e| e, |()| 0)
}
#[no_mangle]
unsafe extern "C" fn lyra_open_write(
    file: &mut OpenFile,
    plan: &ReadPlan,
    offset: u64,
    data: *const u8,
    len: usize,
) -> i32 {
    if len != 0 && data.is_null() {
        return 22;
    }
    if len as u64 > MAX_EDIT {
        return file.limit(len as u64).err().unwrap_or(22);
    }
    file.write(
        plan,
        offset,
        if len == 0 {
            &[]
        } else {
            slice::from_raw_parts(data, len)
        },
    )
    .map_or_else(|e| e, |()| 0)
}
#[no_mangle]
extern "C" fn lyra_open_view(file: &OpenFile, offset: u64, size: u64, out: &mut *const u8) -> i64 {
    *out = std::ptr::null();
    let Some(bytes) = file.pending() else {
        return -1;
    };
    let start = offset.min(bytes.len() as u64) as usize;
    let n = size.min((bytes.len() - start) as u64) as usize;
    *out = bytes[start..start + n].as_ptr();
    n as i64
}

#[cfg(test)]
mod tests {
    use super::*;
    fn plan() -> ReadPlan {
        ReadPlan::default()
    }
    #[test]
    fn dirty_sparse_resize_and_poison() {
        let mut f = OpenFile::new(true, false, 3);
        f.seed(b"abc").unwrap();
        f.write(&plan(), 5, b"x").unwrap();
        assert_eq!(f.pending().unwrap(), b"abc\0\0x");
        f.resize(&plan(), 2).unwrap();
        assert_eq!(f.pending().unwrap(), b"ab");
        f.resize(&plan(), 7).unwrap();
        assert_eq!(f.pending().unwrap(), b"ab\0\0\0\0\0");
        assert_eq!(f.write(&plan(), MAX_EDIT, b"x"), Err(27));
        assert_eq!(f.state(), -2);
        assert!(f.pending().is_none());
        assert_eq!(f.resize(&plan(), 0), Err(27));
    }
}
