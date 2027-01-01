//! FFI for the exclusively file-worker-owned descriptor/handle registry.
//! The caller keeps each Arc wrapper alive through any synchronous ReadPlan
//! exchange; reset/release/close run only after that exchange returns.
use crate::{
    fuse::ReadPlan,
    handle_lifecycle::{
        FileVersion, HandleTable, PinnedHandle, RenameDisposition, SharedHandle, MAX_HANDLES,
    },
};
use std::{
    io,
    os::fd::BorrowedFd,
    ptr, slice,
    sync::{Arc, Mutex},
};

fn errno(error: io::Error) -> i32 {
    error.raw_os_error().unwrap_or(libc::EIO)
}
fn status(r: io::Result<()>) -> i32 {
    r.map_or_else(errno, |_| 0)
}
fn fail() -> io::Error {
    io::Error::from_raw_os_error(libc::EIO)
}
fn invalid() -> i32 {
    libc::EINVAL
}
unsafe fn bytes<'a>(p: *const u8, n: usize) -> Option<&'a [u8]> {
    if n == 0 {
        return Some(&[]);
    }
    (!p.is_null() && n <= isize::MAX as usize).then(|| slice::from_raw_parts(p, n))
}

#[no_mangle]
pub unsafe extern "C" fn lyra_handle_new(
    parent: i32,
    name: *const u8,
    name_len: usize,
    path: *const u8,
    path_len: usize,
    version: *const FileVersion,
    writable: u8,
    out: &mut *mut SharedHandle,
) -> i32 {
    *out = ptr::null_mut();
    let (Some(name), Some(path), Some(version)) = (
        bytes(name, name_len),
        bytes(path, path_len),
        version.as_ref(),
    ) else {
        return invalid();
    };
    if parent < 0 || writable > 1 {
        return invalid();
    }
    match PinnedHandle::open(
        BorrowedFd::borrow_raw(parent),
        name,
        path.to_vec(),
        *version,
        writable == 1,
    ) {
        Ok(handle) => {
            *out = Box::into_raw(Box::new(Arc::new(Mutex::new(handle))));
            0
        }
        Err(e) => errno(e),
    }
}
#[no_mangle]
pub unsafe extern "C" fn lyra_handle_drop(handle: *mut SharedHandle) {
    if !handle.is_null() {
        drop(Box::from_raw(handle));
    }
}
#[no_mangle]
pub extern "C" fn lyra_handle_close(handle: &SharedHandle) -> i32 {
    status(handle.lock().map_err(|_| fail()).map(|mut h| h.close()))
}
#[no_mangle]
pub extern "C" fn lyra_handle_detach(handle: &SharedHandle) -> i32 {
    status(handle.lock().map_err(|_| fail()).map(|mut h| h.detach()))
}
#[no_mangle]
pub extern "C" fn lyra_handle_check(handle: &SharedHandle) -> i32 {
    status(handle.lock().map_err(|_| fail()).and_then(|h| h.check()))
}
#[no_mangle]
pub extern "C" fn lyra_handle_fd(handle: &SharedHandle) -> i32 {
    handle.lock().ok().and_then(|h| h.fd().ok()).unwrap_or(-1)
}
#[no_mangle]
pub extern "C" fn lyra_handle_version(handle: &SharedHandle, out: &mut FileVersion) -> i32 {
    status(
        handle
            .lock()
            .map_err(|_| fail())
            .map(|h| *out = h.version()),
    )
}
// Return -1 for detached, -2 for poisoned; otherwise required length.
// Copy only into an adequate caller-owned buffer (no borrowed path pointers).
#[no_mangle]
pub unsafe extern "C" fn lyra_handle_path(
    handle: &SharedHandle,
    out: *mut u8,
    cap: usize,
) -> isize {
    let Ok(h) = handle.lock() else {
        return -2;
    };
    let Some(path) = h.path() else {
        return -1;
    };
    if !out.is_null() && cap >= path.len() {
        ptr::copy_nonoverlapping(path.as_ptr(), out, path.len());
    }
    path.len() as isize
}
#[no_mangle]
pub unsafe extern "C" fn lyra_handle_reopen(
    handle: &SharedHandle,
    parent: i32,
    name: *const u8,
    len: usize,
    version: *const FileVersion,
) -> i32 {
    let (Some(name), Some(version)) = (bytes(name, len), version.as_ref()) else {
        return invalid();
    };
    if parent < 0 {
        return invalid();
    }
    status(
        handle
            .lock()
            .map_err(|_| fail())
            .and_then(|mut h| h.reopen(BorrowedFd::borrow_raw(parent), name, *version)),
    )
}
#[no_mangle]
pub extern "C" fn lyra_handle_reconcile(
    handle: &SharedHandle,
    before: &FileVersion,
    staged: &FileVersion,
    after: &FileVersion,
    out: &mut u8,
) -> i32 {
    status(
        handle
            .lock()
            .map_err(|_| fail())
            .and_then(|mut h| h.reconcile_rename(*before, *staged, *after))
            .map(|r| {
                *out = match r {
                    RenameDisposition::Unchanged => 0,
                    RenameDisposition::Adopted => 1,
                    RenameDisposition::Reopen => 2,
                }
            }),
    )
}
#[no_mangle]
pub extern "C" fn lyra_handle_plan(
    handle: &SharedHandle,
    errors: *const i32,
    file: *mut crate::open_file::OpenFile,
    out: &mut ReadPlan,
) -> i32 {
    status(handle.lock().map_err(|_| fail()).and_then(|h| {
        let v = h.version();
        *out = ReadPlan {
            fd: h.fd()?,
            length: v.length,
            dev: v.dev,
            ino: v.ino,
            mtime: v.mtime,
            mtime_ns: v.mtime_ns,
            ctime: v.ctime,
            ctime_ns: v.ctime_ns,
            mode: v.mode,
            errors,
            file,
            ..ReadPlan::default()
        };
        Ok(())
    }))
}
// Ordinary owned edit operations use the existing Linux wire errno map.
// The only projection decision is the already-authorized caller's raw flag,
// visible length and exact seed bytes. No transformation is implemented here.
fn linux_errno(error: io::Error, errors: *const i32) -> i32 {
    let n = errno(error);
    if n == 0 || !(0..256).contains(&n) || errors.is_null() {
        5
    } else {
        unsafe { *errors.add(n as usize) }
    }
}
fn owned_plan(h: &PinnedHandle, errors: *const i32) -> io::Result<ReadPlan> {
    let v = h.version();
    Ok(ReadPlan {
        fd: h.fd()?,
        length: v.length,
        dev: v.dev,
        ino: v.ino,
        mtime: v.mtime,
        mtime_ns: v.mtime_ns,
        ctime: v.ctime,
        ctime_ns: v.ctime_ns,
        mode: v.mode,
        errors,
        ..ReadPlan::default()
    })
}
fn edit_status(result: Result<(), i32>) -> i32 {
    result.err().unwrap_or(0)
}

#[no_mangle]
pub extern "C" fn lyra_handle_edit_state(handle: &SharedHandle) -> i64 {
    handle.lock().map_or(-3, |h| h.edit_state())
}

/// The returned length requests an exact already-existing projected read;
/// -1 means no seed required. No file contents leave this call. Bounds and
/// poisoning are enforced before invoking a projected read callback.
#[no_mangle]
pub extern "C" fn lyra_handle_edit_prepare(
    handle: &SharedHandle,
    raw: u8,
    visible: u64,
    wanted: u64,
    errors: *const i32,
    seed: &mut i64,
) -> i32 {
    *seed = -1;
    if raw > 1 {
        return 22;
    }
    let Ok(mut h) = handle.lock() else { return 5 };
    let edit = h.ensure_edit(raw != 0, visible);
    if edit.raw() || edit.state() != -1 {
        return 0;
    }
    if wanted > crate::open_file::MAX_EDIT {
        let plan = match owned_plan(&h, errors) {
            Ok(p) => p,
            Err(e) => return linux_errno(e, errors),
        };
        return edit_status(
            h.edit_mut()
                .expect("owned edit")
                .resize(&plan, crate::open_file::MAX_EDIT + 1),
        );
    }
    if !h.writable() {
        return 9;
    }
    *seed = visible.min(wanted) as i64;
    0
}

#[no_mangle]
pub unsafe extern "C" fn lyra_handle_edit_seed(
    handle: &SharedHandle,
    data: *const u8,
    len: usize,
) -> i32 {
    let Ok(mut h) = handle.lock() else { return 5 };
    let Some(edit) = h.edit_mut() else { return 22 };
    if len as u64 > crate::open_file::MAX_EDIT {
        return edit_status(edit.resize(&ReadPlan::default(), crate::open_file::MAX_EDIT + 1));
    }
    let Some(data) = bytes(data, len) else {
        return 22;
    };
    edit_status(edit.seed(data))
}

#[no_mangle]
pub extern "C" fn lyra_handle_edit_resize(
    handle: &SharedHandle,
    errors: *const i32,
    size: u64,
) -> i32 {
    let Ok(mut h) = handle.lock() else { return 5 };
    let plan = match owned_plan(&h, errors) {
        Ok(p) => p,
        Err(e) => return linux_errno(e, errors),
    };
    let Some(edit) = h.edit_mut() else { return 22 };
    edit_status(edit.resize(&plan, size))
}

#[no_mangle]
pub unsafe extern "C" fn lyra_handle_edit_write(
    handle: &SharedHandle,
    errors: *const i32,
    offset: u64,
    data: *const u8,
    len: usize,
) -> i32 {
    let Ok(mut h) = handle.lock() else { return 5 };
    let plan = match owned_plan(&h, errors) {
        Ok(p) => p,
        Err(e) => return linux_errno(e, errors),
    };
    let Some(edit) = h.edit_mut() else { return 22 };
    if len as u64 > crate::open_file::MAX_EDIT {
        return edit_status(edit.resize(&plan, crate::open_file::MAX_EDIT + 1));
    }
    let Some(data) = bytes(data, len) else {
        return 22;
    };
    edit_status(edit.write(&plan, offset, data))
}

/// Copy the exact existing pending bytes into a caller-owned buffer while
/// holding the descriptor lock. Never return a borrowed edit/buffer pointer.
#[no_mangle]
pub unsafe extern "C" fn lyra_handle_edit_read(
    handle: &SharedHandle,
    start: u64,
    out: *mut u8,
    cap: usize,
) -> i64 {
    if cap as u64 > crate::open_file::MAX_EDIT || (cap != 0 && out.is_null()) {
        return -1;
    }
    let Ok(h) = handle.lock() else { return -1 };
    let Some(data) = h.edit().and_then(|e| e.pending()) else {
        return -1;
    };
    let start = start.min(data.len() as u64) as usize;
    let n = cap.min(data.len() - start);
    if n != 0 {
        ptr::copy_nonoverlapping(data[start..].as_ptr(), out, n)
    }
    n as i64
}

/// Wire plan borrows the descriptor's stable Box only for the existing
/// synchronous/exclusive next exchange. The caller retains the Arc and
/// no reset/release/reopen may run until that exchange returns.
#[no_mangle]
pub extern "C" fn lyra_handle_owned_plan(
    handle: &SharedHandle,
    errors: *const i32,
    op: u32,
    unique: u64,
    offset: u64,
    size: u32,
    raw_clean: u8,
    dynamic: u8,
    out: &mut ReadPlan,
    ready: &mut u8,
) -> i32 {
    *ready = 0;
    if !matches!(op, 15 | 16) || raw_clean > 1 || dynamic > 1 || size > 131072 {
        return 22;
    }
    let Ok(mut h) = handle.lock() else { return 5 };
    if op == 15 && (dynamic != 0 || (raw_clean == 0 && h.edit_state() < 0)) {
        return 0;
    }
    if op == 16 && (!h.writable() || h.edit().is_none()) {
        return 9;
    }
    let mut plan = match owned_plan(&h, errors) {
        Ok(p) => p,
        Err(e) => return linux_errno(e, errors),
    };
    plan.operation = op;
    plan.unique = unique;
    plan.offset = offset;
    plan.size = size;
    plan.file = h.edit_ptr();
    *out = plan;
    *ready = 1;
    0
}

// Copy exact original authorized bytes into an owned allocation. No other
// content/path interpretation occurs here; caller must free the allocation.
#[no_mangle]
pub extern "C" fn lyra_handle_snapshot(
    handle: &SharedHandle,
    out: &mut *mut u8,
    len: &mut usize,
) -> i32 {
    *out = ptr::null_mut();
    *len = 0;
    status(
        handle
            .lock()
            .map_err(|_| fail())
            .and_then(|h| h.snapshot_for_edit())
            .map(|raw| {
                let mut boxed = raw.into_boxed_slice();
                *len = boxed.len();
                *out = boxed.as_mut_ptr();
                std::mem::forget(boxed);
            }),
    )
}
#[no_mangle]
pub unsafe extern "C" fn lyra_handle_bytes_drop(raw: *mut u8, len: usize) {
    if !raw.is_null() {
        drop(Box::from_raw(ptr::slice_from_raw_parts_mut(raw, len)));
    }
}
#[no_mangle]
pub extern "C" fn lyra_handles_new() -> *mut HandleTable {
    Box::into_raw(Box::new(HandleTable::default()))
}
#[no_mangle]
pub unsafe extern "C" fn lyra_handles_drop(table: *mut HandleTable) {
    if !table.is_null() {
        drop(Box::from_raw(table));
    }
}
#[no_mangle]
pub extern "C" fn lyra_handles_len(table: &HandleTable) -> usize {
    table.len()
}
#[no_mangle]
pub unsafe extern "C" fn lyra_handles_insert(
    table: &mut HandleTable,
    fh: u64,
    handle: *const SharedHandle,
) -> i32 {
    status(table.insert(fh, handle.as_ref().map(Arc::clone)))
}
#[no_mangle]
pub extern "C" fn lyra_handles_release(table: &mut HandleTable, fh: u64) -> i32 {
    status(table.release(fh))
}
#[no_mangle]
pub extern "C" fn lyra_handles_reset(table: &mut HandleTable) -> i32 {
    status(table.reset())
}
#[no_mangle]
pub unsafe extern "C" fn lyra_handles_move(
    table: &HandleTable,
    old: *const u8,
    old_len: usize,
    new: *const u8,
    new_len: usize,
) -> i32 {
    let Some(old) = bytes(old, old_len) else {
        return invalid();
    };
    let new = if new.is_null() {
        if new_len != 0 {
            return invalid();
        }
        None
    } else {
        let Some(new) = bytes(new, new_len) else {
            return invalid();
        };
        Some(new)
    };
    status(table.moved(old, new))
}
#[no_mangle]
pub unsafe extern "C" fn lyra_handles_at(
    table: &HandleTable,
    path: *const u8,
    len: usize,
    out: *mut u64,
    cap: usize,
    count: &mut usize,
) -> i32 {
    *count = 0;
    let Some(path) = bytes(path, len) else {
        return invalid();
    };
    if out.is_null() || cap != MAX_HANDLES {
        return invalid();
    }
    status(table.at_path_ids(path).map(|ids| {
        *count = ids.len();
        ptr::copy_nonoverlapping(ids.as_ptr(), out, ids.len());
    }))
}

/// One ordinary mount's native namespace/descriptor/adapter-slot transaction.
/// Directory names are the same already-authorized snapshot bytes; a null
/// directory marks an ordinary file or existing dynamic directory callback.
#[no_mangle]
pub unsafe extern "C" fn lyra_handles_open_adapter(
    table: &mut HandleTable,
    ns: &mut crate::namespace::Namespace,
    handle: *const SharedHandle,
    directory: *const u8,
    len: usize,
    fh: &mut u64,
    slot: &mut usize,
) -> i32 {
    *fh = 0;
    *slot = 0;
    let directory = if directory.is_null() {
        if len != 0 {
            return invalid();
        }
        None
    } else {
        let Some(data) = bytes(directory, len) else {
            return invalid();
        };
        Some(data)
    };
    status(
        table
            .open_adapter(ns, handle.as_ref().map(Arc::clone), directory)
            .map(|(id, index)| {
                *fh = id;
                *slot = index;
            }),
    )
}
#[no_mangle]
pub extern "C" fn lyra_handles_adapter_slot(table: &HandleTable, fh: u64, slot: &mut usize) -> i32 {
    status(table.adapter_slot(fh).map(|index| *slot = index))
}
#[no_mangle]
pub unsafe extern "C" fn lyra_handles_adapter_ids(
    table: &HandleTable,
    out: *mut u64,
    cap: usize,
    count: &mut usize,
) -> i32 {
    *count = 0;
    if out.is_null() || cap != MAX_HANDLES {
        return invalid();
    }
    let ids = table.adapter_ids();
    *count = ids.len();
    ptr::copy_nonoverlapping(ids.as_ptr(), out, ids.len());
    0
}
#[no_mangle]
pub extern "C" fn lyra_handles_release_adapter(
    table: &mut HandleTable,
    ns: &mut crate::namespace::Namespace,
    fh: u64,
) -> i32 {
    status(table.release_adapter(ns, fh))
}
#[no_mangle]
pub extern "C" fn lyra_handles_reset_adapter(
    table: &mut HandleTable,
    ns: &mut crate::namespace::Namespace,
) -> i32 {
    status(table.reset_adapter(ns))
}
#[no_mangle]
pub unsafe extern "C" fn lyra_handles_move_adapter(
    table: &HandleTable,
    ns: &mut crate::namespace::Namespace,
    old: *const u8,
    old_len: usize,
    new: *const u8,
    new_len: usize,
) -> i32 {
    let Some(old) = bytes(old, old_len).and_then(|s| std::str::from_utf8(s).ok()) else {
        return invalid();
    };
    let new = if new.is_null() {
        if new_len != 0 {
            return invalid();
        }
        None
    } else {
        let Some(v) = bytes(new, new_len).and_then(|s| std::str::from_utf8(s).ok()) else {
            return invalid();
        };
        Some(v)
    };
    status(table.moved_adapter(ns, old, new))
}
