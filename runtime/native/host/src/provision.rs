//! Private, fixed-input NoCloud provisioning. No owner-state lock is taken:
//! this helper only builds the unpublished stage, never publishes a mount.
use crate::error::{Error, Result};
use lyra_runtime_core::vm_seed::{py_json, user_data, NETWORK};
use serde_json::{json, Value};
use std::{
    ffi::{CStr, CString},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
const MAX_INPUT: usize = 8 * 1024 * 1024;
const MAX_SEED: usize = 16 * 1024 * 1024;
fn invalid() -> Error {
    Error::Project("Invalid VM seed inputs")
}
fn safe_dir(path: &Path) -> Result<()> {
    let st = fs::symlink_metadata(path)?;
    if !st.is_dir()
        || st.uid() != unsafe { libc::geteuid() }
        || st.mode() & 0o077 != 0
        || fs::canonicalize(path)? != path
    {
        return Err(Error::UnsafeDirectory);
    }
    Ok(())
}
fn new_file(path: &Path, data: &[u8], mode: u32) -> Result<()> {
    let mut dst = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    dst.set_permissions(fs::Permissions::from_mode(mode))?;
    dst.write_all(data)?;
    Ok(())
}
fn mkdir(path: &Path) -> Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(0o700).create(path)?;
    Ok(())
}
fn checked_shares(value: &Value) -> Result<()> {
    for share in value.as_array().ok_or_else(invalid)? {
        if share.as_object().map_or(0, |v| v.len()) != 3+usize::from(share.get("common").is_some()) || share.get("common").is_some_and(|v|v!=true) {
            return Err(invalid());
        }
        let name = share["name"].as_str().ok_or_else(invalid)?;
        if name.is_empty()
            || name.len() > 255
            || matches!(name, "." | "..")
            || name
                .chars()
                .any(|c| c < ' ' || c == '\u{7f}' || matches!(c, '/' | '\\'))
            || !matches!(share["mode"].as_str(), Some("read-only" | "read-write"))
            || !share["key"].is_string()
        {
            return Err(invalid());
        }
    }
    Ok(())
}
fn render(
    input: &Value,
    status: Option<&crate::release_bundle::ReviewedStatusFilter>,
) -> Result<(String, String, String)> {
    if let Some(asset) = status {
        if input["arch"].as_str() != Some(asset.guest_arch())
            || input["network"] != "offline"
            || input["bridge"] != false
            || input["shares"] != json!([])
            || input["ssh"].is_null()
        {
            return Err(invalid());
        }
    }
    let name = input["name"].as_str().ok_or_else(invalid)?;
    if !crate::vm_registry::valid_vm_name(name) {
        return Err(invalid());
    }
    checked_shares(&input["shares"])?;
    let user = user_data(input, status.map(|asset| asset.seed_write())).ok_or_else(invalid)?;
    Ok((
        format!("instance-id: {name}\nlocal-hostname: {}\n", guest_hostname(name).ok_or_else(invalid)?),
        user,
        py_json(&input["shares"]),
    ))
}
// The registry ID remains stable; only the real guest's default hostname
// uses the human-chosen creation suffix.
pub(crate) fn guest_hostname(name: &str) -> Option<&str> {
    if !crate::vm_registry::valid_vm_name(name) { return None; }
    let short = name.strip_prefix("lyra-qemu-")?.trim_end_matches('-');
    (!short.is_empty()).then_some(short)
}
#[cfg(test)]
#[test]
fn guest_hostname_uses_only_validated_creation_suffix() {
    assert_eq!(guest_hostname("lyra-qemu-demo"), Some("demo"));
    assert_eq!(guest_hostname("lyra-qemu-demo-"), Some("demo"));
    assert_eq!(guest_hostname("demo"), None);
    assert_eq!(guest_hostname("lyra-qemu-demo;bad"), None);
}

fn find_executable(name: &str) -> Result<PathBuf> {
    for dir in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
        let path = dir.join(name);
        if path.is_file() && fs::metadata(&path)?.mode() & 0o111 != 0 {
            return Ok(fs::canonicalize(path)?);
        }
    }
    Err(Error::Project(
        "Install xorriso to create a NoCloud seed on this platform",
    ))
}
fn iso(seed: &Path, dest: &Path) -> Result<()> {
    if fs::symlink_metadata(dest).is_ok() {
        return Err(invalid());
    }
    let mut command = if cfg!(target_os = "macos") {
        let mut cmd = Command::new("/usr/bin/hdiutil");
        cmd.args(["makehybrid", "-o"])
            .arg(dest)
            .args(["-iso", "-joliet", "-default-volume-name", "cidata"])
            .arg(seed);
        cmd
    } else {
        let mut cmd = Command::new(find_executable("xorriso")?);
        cmd.args([
            "-as", "mkisofs", "-volid", "cidata", "-joliet", "-rock", "-output",
        ])
        .arg(dest)
        .arg(seed);
        cmd
    };
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) => return Err(Error::Project("VM seed ISO creation failed")),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Error::Project("VM seed ISO creation failed"));
            }
        }
    }
    let info = fs::symlink_metadata(dest)?;
    if !info.is_file() || info.uid() != unsafe { libc::geteuid() } || info.nlink() != 1 {
        return Err(invalid());
    }
    fs::set_permissions(dest, fs::Permissions::from_mode(0o600))?;
    Ok(())
}
fn pinned_source(path: &Path) -> Result<File> {
    safe_dir(path)?;
    let fd = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)?;
    let st = fd.metadata()?;
    let current = fs::symlink_metadata(path)?;
    if st.uid() != unsafe { libc::geteuid() }
        || st.mode() & 0o077 != 0
        || (st.dev(), st.ino()) != (current.dev(), current.ino())
    {
        return Err(invalid());
    }
    let duplicate = unsafe {
        libc::openat(
            fd.as_raw_fd(),
            c".".as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if duplicate < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let dir = unsafe { libc::fdopendir(duplicate) };
    if dir.is_null() {
        unsafe { libc::close(duplicate) };
        return Err(invalid());
    }
    let mut names = Vec::new();
    let result: Result<()> = loop {
        #[cfg(target_os = "macos")]
        let errno = unsafe { libc::__error() };
        #[cfg(not(target_os = "macos"))]
        let errno = unsafe { libc::__errno_location() };
        unsafe { *errno = 0 };
        let entry = unsafe { libc::readdir(dir) };
        if entry.is_null() {
            let n = unsafe { *errno };
            break if n == 0 {
                Ok(())
            } else {
                Err(std::io::Error::from_raw_os_error(n).into())
            };
        }
        let raw = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
        if !matches!(raw, b"." | b"..") {
            names.push(raw.to_vec());
        }
    };
    unsafe { libc::closedir(dir) };
    result?;
    names.sort();
    if names
        != [
            b"lyra-shares.json".as_slice(),
            b"meta-data",
            b"network-config",
            b"user-data",
        ]
        .map(|s| s.to_vec())
    {
        return Err(invalid());
    }
    Ok(fd)
}
#[allow(clippy::unnecessary_cast)]
fn copy_input(source: &File, name: &str, dst: &Path, private: bool) -> Result<()> {
    let name = CString::new(name).map_err(|_| invalid())?;
    let mut before = std::mem::MaybeUninit::uninit();
    if unsafe {
        libc::fstatat(
            source.as_raw_fd(),
            name.as_ptr(),
            before.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } < 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    let before = unsafe { before.assume_init() };
    let raw = unsafe {
        libc::openat(
            source.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    };
    if raw < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let input = unsafe { File::from_raw_fd(raw) };
    let info = input.metadata()?;
    if !info.is_file()
        || info.nlink() != 1
        || info.uid() != unsafe { libc::geteuid() }
        || (before.st_dev as u64, before.st_ino as u64) != (info.dev(), info.ino())
        || info.mode() & (if private { 0o077 } else { 0o022 }) != 0
    {
        return Err(invalid());
    }
    let mut data = Vec::new();
    input.take((MAX_SEED + 1) as u64).read_to_end(&mut data)?;
    if data.len() > MAX_SEED {
        return Err(invalid());
    }
    new_file(dst, &data, info.mode() & 0o777)
}
pub fn seed(stage: &Path) -> Result<()> {
    validate_seed_stage(stage)?;
    let mut bytes = Vec::new();
    std::io::stdin()
        .lock()
        .take((MAX_INPUT + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_INPUT {
        return Err(invalid());
    }
    let input = crate::strict_json::parse(&bytes).map_err(|_| invalid())?;
    seed_from_document(stage, &input)
}
include!("owner/seed_input.rs");


#[cfg(test)]
pub(crate) fn fixture_render_for_test(
    input: &Value,
    status: Option<&crate::release_bundle::ReviewedStatusFilter>,
) -> Result<String> {
    Ok(render(input, status)?.1)
}
