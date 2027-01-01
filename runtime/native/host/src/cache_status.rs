//! Read-only owner cache presentation. Presence and metadata only, NOT
//! package integrity, install permission or image trust. Actual disk and
//! installation paths continue their independent payload digest checks.
use crate::{
    disk_provision,
    error::{Error, Result},
    owner::management_diagnostics::bundle_status::Architecture,
    state::StateRoot,
};
use lyra_runtime_core::HostTarget;
use serde_json::Value;
#[cfg(test)]
use crate::owner::management_diagnostics::bundle_status;
#[cfg(test)]
use serde_json::json;
use std::{
    ffi::CStr,
    fs::{self, File, Metadata, OpenOptions},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
};

fn invalid() -> Error {
    Error::UnsafeDirectory
}
fn id(m: &Metadata) -> (u64, u64) {
    (m.dev(), m.ino())
}
// Match existing image provisioning modes: readonly public cache metadata
// permitted, but no non-owner writer, symlink, hardlink or nonregular leaf.
fn safe(m: &Metadata, directory: bool) -> bool {
    m.uid() == unsafe { libc::geteuid() }
        && m.mode() & 0o022 == 0
        && if directory {
            m.is_dir()
        } else {
            m.is_file() && m.nlink() == 1
        }
}
fn stamp(m: &Metadata) -> (u64, u64, u64, u32, i64, i64, i64, i64) {
    (
        m.dev(),
        m.ino(),
        m.len(),
        m.mode(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec(),
    )
}
fn at(parent: &File, leaf: &CStr, dir: bool) -> Result<File> {
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            leaf.as_ptr(),
            libc::O_RDONLY
                | libc::O_CLOEXEC
                | libc::O_NOFOLLOW
                | libc::O_NONBLOCK
                | if dir { libc::O_DIRECTORY } else { 0 },
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let f = unsafe { File::from_raw_fd(fd) };
    if !safe(&f.metadata()?, dir) {
        return Err(invalid());
    }
    Ok(f)
}
fn image_observation(
    state: &StateRoot,
    arch: Architecture,
    before_recheck: impl FnOnce(),
) -> Result<()> {
    state.verify()?;
    let root = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(state.path())?;
    let m = root.metadata()?;
    if !safe(&m, true) || id(&m) != id(&fs::symlink_metadata(state.path())?) {
        return Err(invalid());
    }
    let cache = at(&root, c"cache", true)?;
    let images = at(&cache, c"images", true)?;
    let (leaf, _) = disk_provision::release_for(match arch {
        Architecture::Arm64 => "arm64",
        Architecture::Amd64 => "amd64",
    })?;
    let leaf = std::ffi::CString::new(leaf).map_err(|_| Error::Invalid)?;
    let image = at(&images, &leaf, false)?;
    let before = image.metadata()?;
    // No content read, hash, directory enumeration or path returned. Old
    // catalog treats a regular leaf as present; even an empty/bad file is not
    // evidence of actual integrity. Provision will refuse bad content.
    before_recheck();
    let cache2 = at(&root, c"cache", true)?;
    let images2 = at(&cache2, c"images", true)?;
    if id(&cache.metadata()?) != id(&cache2.metadata()?)
        || id(&images.metadata()?) != id(&images2.metadata()?)
        || stamp(&before) != stamp(&image.metadata()?)
        || stamp(&before) != stamp(&at(&images2, &leaf, false)?.metadata()?)
    {
        return Err(invalid());
    }
    state.verify()?;
    if id(&m) != id(&fs::symlink_metadata(state.path())?) {
        return Err(invalid());
    }
    Ok(())
}
fn image_present(state: &StateRoot, arch: Architecture) -> bool {
    image_observation(state, arch, || {}).is_ok()
}
pub(crate) fn qemu(state: &StateRoot, target: &HostTarget) -> Result<(bool, Value)> {
    state.verify()?;
    let arch = Architecture::parse(target.cloud_arch).ok_or(Error::Invalid)?;
    let recipe = lyra_runtime_core::vm_image::recipe(target.cloud_arch).ok_or(Error::Invalid)?;
    let ready = image_present(state, arch);
    state.verify()?;
    Ok((ready, recipe))
}
#[cfg(test)]
pub(crate) fn paseo(state: &StateRoot, arch: Architecture) -> Result<bool> {
    state.verify()?;
    let ready = bundle_status::ready(state, arch);
    state.verify()?;
    Ok(ready)
}
#[cfg(test)]
pub(crate) fn rpc(state: &StateRoot, header: &Value, body: &[u8]) -> Result<(Value, Vec<u8>)> {
    if !body.is_empty() {
        return Err(Error::Invalid);
    }
    let h = header.as_object().ok_or(Error::Invalid)?;
    let response = match h.get("kind").and_then(Value::as_str) {
        Some("qemu") if h.len() == 3 => {
            let target = HostTarget::current().map_err(Error::Project)?;
            let (ready, image) = qemu(state, &target)?;
            json!({"image_ready":ready,"image":image})
        }
        Some("paseo") if h.len() == 4 => {
            let arch = h
                .get("arch")
                .and_then(Value::as_str)
                .and_then(Architecture::parse)
                .ok_or(Error::Invalid)?;
            json!({"bundle_ready":paseo(state,arch)?})
        }
        _ => return Err(Error::Invalid),
    };
    Ok((
        json!({"ok":true}),
        serde_json::to_vec(&response).map_err(|_| Error::Invalid)?,
    ))
}
#[cfg(test)]
#[path = "cache_status_tests.rs"]
mod tests;
