//! Same-process, reserved ordinary read-only skill resource. The existing
//! owner-selected private root and committed registry flock are the sole
//! authority. No callback, mutation or guest-provided path.
use crate::{
    skill_fuse::SkillMount,
    skill_view::{NativeRegistrySource, SkillMountSpec, SkillView},
};
use std::{
    ffi::{c_char, CStr, OsStr},
    io,
    os::unix::ffi::OsStrExt,
    panic::{catch_unwind, AssertUnwindSafe},
    path::PathBuf,
};
#[repr(C)]
pub struct SkillMountConfig {
    pub state_root: *const c_char,
    pub state_device: u64,
    pub state_inode: u64,
    pub skills_device: u64,
    pub skills_inode: u64,
    pub bundle_device: u64,
    pub bundle_inode: u64,
}
/// # Safety
/// Config/path valid until return; out is distinct writable pointer. The
/// returned SkillMount is uniquely owned by the caller.
#[no_mangle]
pub unsafe extern "C" fn lyra_skill_mount_new(
    config: *const SkillMountConfig,
    out: *mut *mut SkillMount,
) -> i32 {
    if config.is_null() || out.is_null() {
        return libc::EINVAL;
    }
    *out = std::ptr::null_mut();
    let result = catch_unwind(AssertUnwindSafe(|| -> io::Result<SkillMount> {
        let c = &*config;
        if c.state_root.is_null()
            || c.state_inode == 0
            || c.skills_inode == 0
            || c.bundle_inode == 0
        {
            return Err(io::Error::from_raw_os_error(libc::EINVAL));
        }
        let spec = SkillMountSpec {
            state_root: PathBuf::from(OsStr::from_bytes(CStr::from_ptr(c.state_root).to_bytes())),
            state_identity: (c.state_device, c.state_inode),
            skills_identity: (c.skills_device, c.skills_inode),
            bundle_identity: (c.bundle_device, c.bundle_inode),
        };
        let source = NativeRegistrySource::new(&spec)?;
        Ok(SkillMount::new(SkillView::for_ordinary_mount(
            spec,
            Box::new(source),
        )?))
    }));
    match result {
        Ok(Ok(mount)) => {
            *out = Box::into_raw(Box::new(mount));
            0
        }
        Ok(Err(e)) => e.raw_os_error().unwrap_or(libc::EIO),
        Err(_) => libc::EIO,
    }
}
/// # Safety
/// Live uniquely borrowed mount; no concurrent request/drop.
#[no_mangle]
pub unsafe extern "C" fn lyra_skill_mount_reset(mount: *mut SkillMount) {
    if let Some(m) = mount.as_mut() {
        m.reset()
    }
}
/// # Safety
/// Uniquely owned mount from new; no further references.
#[no_mangle]
pub unsafe extern "C" fn lyra_skill_mount_drop(mount: *mut SkillMount) {
    if !mount.is_null() {
        drop(Box::from_raw(mount))
    }
}
