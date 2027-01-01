//! Read-only owner-local capability report. A positive row is metadata only:
//! it never authorizes or invokes a discovered executable or opens a device.
use crate::error::{Error, Result};
use lyra_runtime_core::HostTarget;
use serde::Serialize;
use std::{
    ffi::{CString, OsStr, OsString},
    fs,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

// Keep POSIX path bytes intact through JSON; the legacy Python CLI renders
// them with its existing fsdecode/surrogateescape and ensure_ascii behavior.
#[derive(Serialize)]
struct Report<'a> {
    system: &'a str,
    arch: &'static str,
    acceleration: &'static str,
    qemu: Option<Vec<u8>>,
    image_tool: Option<Vec<u8>>,
    serial_socket: bool,
    iso_builder: Option<Vec<u8>>,
    kvm_device: Option<bool>,
    host_shell: bool,
    local_ssh: bool,
    proxy: bool,
}
struct Fixed<'a> {
    // These are fixed stock paths in the CLI; tests can use disposable metadata.
    bin: &'a Path,
    kvm: &'a Path,
}
fn executable(path: &Path) -> bool {
    // Python os.access uses the real uid/gid, not just mode bits. No access
    // grant is inferred; this is only the existing informational availability.
    CString::new(path.as_os_str().as_bytes()).is_ok_and(|p| {
        // SAFETY: CString is live and NUL terminated; access is metadata only.
        unsafe { libc::access(p.as_ptr(), libc::X_OK) == 0 }
    })
}
fn default_path() -> OsString {
    // POSIX shutil.which consults os.confstr("CS_PATH") when PATH is absent,
    // which differs from os.defpath on Darwin. Bounded metadata, no process.
    // SAFETY: null buffer with length zero is the specified size query.
    let n = unsafe { libc::confstr(libc::_CS_PATH, std::ptr::null_mut(), 0) };
    if n == 0 || n > 65_536 {
        return OsString::from("/bin:/usr/bin");
    }
    let mut buffer = vec![0u8; n];
    // SAFETY: exactly n writable bytes remain allocated for the duration.
    let actual = unsafe { libc::confstr(libc::_CS_PATH, buffer.as_mut_ptr().cast(), n) };
    if actual != n || buffer.pop() != Some(0) {
        return OsString::from("/bin:/usr/bin");
    }
    OsString::from_vec(buffer)
}
fn which(name: &str, paths: &OsStr) -> Option<PathBuf> {
    // Match POSIX shutil.which: absent PATH uses CS_PATH/os.defpath; empty PATH is
    // none; empty *entry* resolves relative to cwd; preserve the lexical path.
    if paths.is_empty() {
        return None;
    }
    std::env::split_paths(paths)
        .map(|dir| dir.join(name))
        .find(|path| path.exists() && executable(path) && !path.is_dir())
}
fn bytes(path: PathBuf) -> Vec<u8> {
    path.as_os_str().as_bytes().to_vec()
}
fn probe<'a>(
    system: &'a str,
    machine: &str,
    source: &Path,
    paths: &OsStr,
    serial_socket: bool,
    fixed: Fixed<'_>,
) -> Result<Report<'a>> {
    let target = HostTarget::from_platform(system, machine).map_err(Error::Project)?;
    let qemu = which(&format!("qemu-system-{}", target.guest_arch), paths)
        .map(fs::canonicalize)
        .transpose()?
        .map(bytes);
    let shell = source.join("shell/target/debug/lyra-shell-host");
    let nc = fixed.bin.join("nc");
    Ok(Report {
        system,
        arch: target.cloud_arch,
        acceleration: target.accelerator,
        qemu,
        image_tool: which("qemu-img", paths).map(bytes),
        serial_socket,
        iso_builder: if system == "Darwin" {
            Some(b"hdiutil".to_vec())
        } else {
            which("xorriso", paths).map(bytes)
        },
        kvm_device: (system == "Linux").then(|| fixed.kvm.exists()),
        host_shell: system == "Darwin" && shell.is_file() && executable(&shell),
        local_ssh: fixed.bin.join("ssh").is_file() && fixed.bin.join("ssh-keygen").is_file(),
        proxy: nc.is_file() && executable(&nc),
    })
}

pub(crate) fn cli(args: &mut impl Iterator<Item = OsString>) -> Result<()> {
    // Python adapter supplies its actual system/machine and AF_UNIX field to
    // preserve its platform semantics (e.g. a Rosetta Python process).
    fn text(args: &mut impl Iterator<Item = OsString>) -> Result<String> {
        args.next()
            .and_then(|s| s.into_string().ok())
            .ok_or(Error::Invalid)
    }
    let system = text(args)?;
    let machine = text(args)?;
    let source = PathBuf::from(args.next().ok_or(Error::Invalid)?);
    let serial_socket = match text(args)?.as_str() {
        "true" => true,
        "false" => false,
        _ => return Err(Error::Invalid),
    };
    if args.next().is_some() || !source.is_absolute() {
        return Err(Error::Invalid);
    }
    let path = std::env::var_os("PATH").unwrap_or_else(default_path);
    let result = probe(
        &system,
        &machine,
        &source,
        &path,
        serial_socket,
        Fixed {
            bin: Path::new("/usr/bin"),
            kvm: Path::new("/dev/kvm"),
        },
    )?;
    println!(
        "{}",
        serde_json::to_string(&result).map_err(|_| Error::Invalid)?
    );
    Ok(())
}

#[cfg(test)]
mod tests;
