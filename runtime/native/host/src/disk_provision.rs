//! Offline QCOW2 provisioning. The owner pins directory FDs, holds its VM
//! lifecycle gate across a mutation and publishes the manifest afterwards.
//! Do not call prepare/grow on the owner-state IPC thread.
use crate::error::{Error, Result};
use lyra_runtime_core::{
    vm_image::{self, Prefix, GIB},
    HostTarget,
};
use sha2::{Digest, Sha256};
use std::{
    ffi::CString,
    fs::{self, File},
    io::{self, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{FileExt, MetadataExt, PermissionsExt},
    },
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub(crate) mod shrink;
const RESERVE: u64 = GIB / 2;
const BASE: &str = "base.qcow2";
const OVERLAY: &str = "overlay.qcow2";
// The protocol is fixed: QEMU opens only the passed descriptor. Never ask it
// to resolve a backing filename, even when the image claims to be standalone.
const PINNED_DISK: &str = r#"json:{"driver":"qcow2","file":{"driver":"file","filename":"/dev/fd/0","locking":"on"},"backing":null}"#;
pub(crate) fn release() -> Result<(&'static str, &'static str)> {
    release_for(match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "amd64",
        _ => return Err(Error::Project("Unsupported VM architecture")),
    })
}
pub(crate) fn release_for(arch: &str) -> Result<(&'static str, &'static str)> {
    vm_image::release(arch).ok_or(Error::Project("Unsupported VM architecture"))
}
fn invalid() -> Error {
    Error::Project("Invalid QCOW2 disk or backing file")
}
fn stale() -> Error {
    Error::Project("VM disks changed; reload before continuing")
}
fn validate_size(gib: u32) -> Result<u64> {
    if !lyra_runtime_core::vm_lifecycle::valid_disk_size(u64::from(gib)) {
        return Err(Error::Invalid);
    }
    Ok(u64::from(gib) * GIB)
}
fn dir(f: &File, private: bool) -> Result<()> {
    let m = f.metadata()?;
    if !m.is_dir()
        || m.uid() != unsafe { libc::geteuid() }
        || m.mode() & (if private { 0o077 } else { 0o022 }) != 0
    {
        return Err(Error::UnsafeDirectory);
    }
    Ok(())
}
fn leaf(d: &File, name: &str, flags: i32, private: bool) -> Result<File> {
    let name = CString::new(name).map_err(|_| Error::Invalid)?;
    let fd = unsafe {
        libc::openat(
            d.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
            0o600 as libc::c_int,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error().into());
    }
    let f = unsafe { File::from_raw_fd(fd) };
    let m = f.metadata()?;
    if !m.is_file()
        || m.uid() != unsafe { libc::geteuid() }
        || m.nlink() != 1
        || m.mode() & (if private { 0o077 } else { 0o022 }) != 0
    {
        return Err(Error::UnsafeDirectory);
    }
    Ok(f)
}
type Id = (u64, u64);
fn id(f: &File) -> Result<Id> {
    let m = f.metadata()?;
    Ok((m.dev(), m.ino()))
}
fn still(d: &File, name: &str, file: &File) -> Result<()> {
    if id(&leaf(d, name, libc::O_RDONLY, true)?)? != id(file)? {
        return Err(stale());
    }
    Ok(())
}
fn room(d: &File, bytes: u64) -> Result<()> {
    let mut s = std::mem::MaybeUninit::uninit();
    if unsafe { libc::fstatvfs(d.as_raw_fd(), s.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error().into());
    }
    let s = unsafe { s.assume_init() };
    if u128::from(s.f_bavail) * u128::from(s.f_frsize) < u128::from(bytes) + u128::from(RESERVE) {
        return Err(Error::Project("Not enough free disk space"));
    }
    Ok(())
}
// Use a fresh file description for the lock, not the caller's possibly
// shared descriptor (two operations in this process must also conflict).
struct Lock(File);
impl Drop for Lock {
    fn drop(&mut self) {
        unsafe {
            libc::flock(self.0.as_raw_fd(), libc::LOCK_UN);
        }
    }
}
fn locked(d: &File) -> Result<Lock> {
    dir(d, true)?;
    let fd = unsafe {
        libc::openat(
            d.as_raw_fd(),
            c".".as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error().into());
    }
    let lock = unsafe { File::from_raw_fd(fd) };
    if unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(Error::Project("VM disk operation in progress"));
    }
    Ok(Lock(lock))
}
fn at<const N: usize>(f: &File, pos: u64) -> Result<[u8; N]> {
    let mut out = [0; N];
    f.read_exact_at(&mut out, pos)?;
    Ok(out)
}
fn be32(f: &File, pos: u64) -> Result<u32> {
    Ok(u32::from_be_bytes(at(f, pos)?))
}
fn be64(f: &File, pos: u64) -> Result<u64> {
    Ok(u64::from_be_bytes(at(f, pos)?))
}
// Inspect the header directly: safe even for an active overlay. In particular
// never pass an image with an external data file or encrypted payload to QEMU.
fn capacity(f: &File, overlay: bool) -> Result<u64> {
    let prefix = Prefix::decode(&at::<32>(f, 0)?).ok_or_else(invalid)?;
    if be32(f, 32)? != 0 || !(9..=21).contains(&prefix.cluster_bits) {
        return Err(invalid());
    }
    let ver = prefix.version;
    let cluster_bits = prefix.cluster_bits;
    let bytes = prefix.capacity;
    let off = prefix.backing_offset;
    let len = prefix.backing_length;
    if bytes == 0 || bytes > 1024 * GIB {
        return Err(invalid());
    }
    let head = if ver == 3 {
        let flags = be64(f, 72)?;
        if flags & !(1 | 8 | 16) != 0 {
            return Err(invalid());
        }
        let n = be32(f, 100)?;
        if n < 104 || n % 8 != 0 {
            return Err(invalid());
        }
        u64::from(n)
    } else {
        72
    };
    let cluster = 1u64 << cluster_bits;
    if head > cluster || head > f.metadata()?.len() {
        return Err(invalid());
    }
    if overlay {
        if len != BASE.len() as u32
            || off < head
            || off > cluster - u64::from(len)
            || at::<10>(f, off)? != *b"base.qcow2"
            || bytes % GIB != 0
        {
            return Err(invalid());
        }
        let mut p = head;
        let mut format = false;
        let mut end = false;
        while p + 8 <= off {
            let kind = be32(f, p)?;
            let count = u64::from(be32(f, p + 4)?);
            p += 8;
            if kind == 0 {
                if count != 0 {
                    return Err(invalid());
                }
                end = true;
                break;
            }
            if count > off - p {
                return Err(invalid());
            }
            if kind == 0xe2792aca {
                if format || count != 5 || at::<5>(f, p)? != *b"qcow2" {
                    return Err(invalid());
                }
                format = true;
            }
            p += (count + 7) & !7;
        }
        if !format || !end {
            return Err(invalid());
        }
    } else if off != 0 || len != 0 {
        return Err(invalid());
    }
    Ok(bytes)
}
pub(crate) fn tool() -> Result<&'static str> {
    let candidates: &[&str] = if cfg!(target_os = "macos") {
        &["/opt/homebrew/bin/qemu-img", "/usr/local/bin/qemu-img"]
    } else {
        &["/usr/bin/qemu-img", "/usr/local/bin/qemu-img"]
    };
    for &p in candidates {
        if fs::metadata(p).is_ok_and(|m| {
            m.is_file()
                && m.mode() & 0o111 != 0
                && m.mode() & 0o022 == 0
                && (m.uid() == 0 || m.uid() == unsafe { libc::geteuid() })
        }) {
            return Ok(p);
        }
    }
    Err(Error::Project("qemu-img is not installed"))
}
fn run(f: &File, args: &[&str], timeout: Duration) -> Result<()> {
    let mut child = Command::new(tool()?)
        .env_clear()
        .env("LC_ALL", "C")
        .current_dir("/")
        .args(args)
        .stdin(Stdio::from(f.try_clone()?))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    wait_child(&mut child, timeout)
}
fn wait_child(child: &mut std::process::Child, timeout: Duration) -> Result<()> {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(s)) if s.success() => return Ok(()),
            Ok(Some(_)) => return Err(Error::Project("qemu-img refused disk operation")),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Error::Project("qemu-img did not complete"));
            }
        }
    }
}
fn digest(file: &File) -> Result<String> {
    let mut h = Sha256::new();
    let mut b = [0u8; 65536];
    let mut offset = 0;
    let len = file.metadata()?.len();
    let deadline = Instant::now() + Duration::from_secs(120);
    while offset < len {
        if Instant::now() >= deadline {
            return Err(Error::Project("Base checksum timeout"));
        }
        let n = ((len - offset).min(b.len() as u64)) as usize;
        file.read_exact_at(&mut b[..n], offset)?;
        h.update(&b[..n]);
        offset += n as u64;
    }
    if file.metadata()?.len() != len {
        return Err(stale());
    }
    Ok(format!("{:x}", h.finalize()))
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Geometry {
    pub gib: u32,
    pub allocated: u64,
    pub(crate) dir: Id,
    base: Id,
    overlay: Id,
}
impl Geometry {
    pub(crate) fn same(&self, other: &Self) -> bool {
        (self.dir, self.base, self.overlay, self.gib)
            == (other.dir, other.base, other.overlay, other.gib)
    }
}
/// Shared canonical manifest for the local owner. No caller-supplied path or
/// checksum can select a different image.
pub(crate) fn manifest(target: &HostTarget, gib: u32) -> Result<serde_json::Value> {
    validate_size(gib)?;
    let (_, pin) = release()?;
    let mut image = vm_image::recipe(target.cloud_arch).ok_or(Error::Invalid)?;
    image["verified_sha256"] = serde_json::json!(pin);
    image["disk_gib"] = serde_json::json!(gib);
    Ok(image)
}
fn snapshot(d: &File, b: &File, o: &File) -> Result<Geometry> {
    let n = capacity(o, true)?;
    let bm = b.metadata()?;
    if bm.mode() & 0o222 != 0
        || capacity(b, false)? > n
        || !lyra_runtime_core::vm_lifecycle::valid_disk_size(n / GIB)
    {
        return Err(invalid());
    }
    let allocated = bm
        .blocks()
        .saturating_add(o.metadata()?.blocks())
        .saturating_mul(512);
    still(d, BASE, b)?;
    still(d, OVERLAY, o)?;
    Ok(Geometry {
        gib: (n / GIB) as u32,
        allocated,
        dir: id(d)?,
        base: id(b)?,
        overlay: id(o)?,
    })
}
pub(crate) fn geometry(vm: &File) -> Result<Geometry> {
    dir(vm, true)?;
    snapshot(
        vm,
        &leaf(vm, BASE, libc::O_RDONLY, true)?,
        &leaf(vm, OVERLAY, libc::O_RDONLY, true)?,
    )
}
/// Caller provides a fresh, unpublished private directory and discards it on
/// failure. Create-new never overwrites existing entries, including symlinks.
pub(crate) fn prepare(cache: &File, stage: &File, gib: u32) -> Result<Geometry> {
    let (release, pin) = release()?;
    dir(cache, false)?;
    let source = leaf(cache, release, libc::O_RDONLY, false)?;
    prepare_image(&source, stage, pin, gib)
}
// Darwin clones are copy-on-write, not hard links. Source and destination
// are already pinned descriptors; the destination is one fixed leaf in the
// fresh private staging directory. Never resolve a supplied source pathname.
#[cfg(target_os = "macos")]
fn clone_unsupported(e: &io::Error) -> bool {
    e.raw_os_error().is_some_and(|code| {
        [libc::EXDEV, libc::ENOTSUP, libc::EOPNOTSUPP, libc::ENOSYS].contains(&code)
    })
}
#[cfg(target_os = "macos")]
fn clone_metadata_eligible(file: &File) -> Result<bool> {
    // clonefile can preserve extended attributes whereas the byte-copy path
    // never imports them. Do not copy resource forks or arbitrary xattrs with
    // the base image. macOS itself may attach com.apple.provenance metadata.
    let fd = file.as_raw_fd();
    let n = unsafe { libc::flistxattr(fd, std::ptr::null_mut(), 0, 0) };
    if n < 0 {
        return Err(io::Error::last_os_error().into());
    }
    if n == 0 {
        return Ok(true);
    }
    if n > 4096 {
        return Ok(false);
    }
    let mut names = [0u8; 4096];
    let n = unsafe { libc::flistxattr(fd, names.as_mut_ptr().cast(), names.len(), 0) };
    if n < 0 {
        return Err(io::Error::last_os_error().into());
    }
    if n == 0 {
        return Ok(true);
    }
    let bytes = names.get(..n as usize).ok_or_else(invalid)?;
    let names = bytes.strip_suffix(&[0]).ok_or_else(invalid)?;
    Ok(names
        .split(|&b| b == 0)
        .all(|name| name == b"com.apple.provenance"))
}
#[cfg(target_os = "macos")]
fn clone_base(source: &File, stage: &File) -> Result<Option<File>> {
    if match clone_metadata_eligible(source) {
        Ok(eligible) => !eligible,
        Err(Error::Io(e)) if clone_unsupported(&e) => true,
        Err(e) => return Err(e),
    } {
        // Metadata unsuitable for cloning: use create-new byte copy without
        // ever attempting a clone. No arbitrary xattrs are imported.
        return Ok(None);
    }
    // Cloning doesn't require the complete logical source size in free space;
    // still require the same reserve as before for metadata and VM creation.
    room(stage, 0)?;
    // <sys/clonefile.h>: CLONE_NOFOLLOW | CLONE_NOOWNERCOPY. CLONE_ACL is
    // deliberately not requested; a cloned image must belong to this owner.
    const FLAGS: u32 = 0x0001 | 0x0002;
    let rc = unsafe {
        libc::fclonefileat(
            source.as_raw_fd(),
            stage.as_raw_fd(),
            c"base.qcow2".as_ptr(),
            FLAGS,
        )
    };
    if rc != 0 {
        let error = io::Error::last_os_error();
        if !clone_unsupported(&error) {
            return Err(error.into());
        }
        // Only a known unsupported/cross-device filesystem result and a
        // confirmed absent leaf permit fallback. Never unlink or overwrite
        // partial creation, a symlink, or another invocation's destination.
        let mut st = std::mem::MaybeUninit::<libc::stat>::uninit();
        let rc = unsafe {
            libc::fstatat(
                stage.as_raw_fd(),
                c"base.qcow2".as_ptr(),
                st.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if rc != 0 && io::Error::last_os_error().raw_os_error() == Some(libc::ENOENT) {
            return Ok(None);
        }
        return Err(error.into());
    }
    // The pinned source cache may be owner-writable and group-readable.
    // Open the new file without following links and seal it before use.
    let cloned = leaf(stage, BASE, libc::O_RDONLY, false)?;
    if id(source)? == id(&cloned)? || !clone_metadata_eligible(&cloned)? {
        return Err(invalid());
    }
    Ok(Some(cloned))
}
#[cfg(not(target_os = "macos"))]
fn clone_base(_: &File, _: &File) -> Result<Option<File>> {
    Ok(None)
}
fn copy_base(source: &File, stage: &File, source_len: u64) -> Result<File> {
    room(stage, source_len)?;
    let mut b = leaf(
        stage,
        BASE,
        libc::O_RDWR | libc::O_CREAT | libc::O_EXCL,
        true,
    )?;
    let mut count = 0u64;
    let mut chunk = [0; 65536];
    let deadline = Instant::now() + Duration::from_secs(180);
    while count < source_len {
        if Instant::now() >= deadline {
            return Err(Error::Project("Base image copy timeout"));
        }
        let n = (source_len - count).min(chunk.len() as u64) as usize;
        source.read_exact_at(&mut chunk[..n], count)?;
        b.write_all(&chunk[..n])?;
        count += n as u64;
    }
    b.flush()?;
    Ok(b)
}
fn prepare_image(source: &File, stage: &File, pin: &str, gib: u32) -> Result<Geometry> {
    let size = validate_size(gib)?;
    let _hold = locked(stage)?;
    let source_len = source.metadata()?.len();
    if source_len == 0 || source_len > 8 * GIB {
        return Err(invalid());
    }
    let b = match clone_base(source, stage)? {
        Some(cloned) => cloned,
        None => copy_base(source, stage, source_len)?,
    };
    b.set_permissions(fs::Permissions::from_mode(0o400))?;
    b.sync_all()?;
    if b.metadata()?.len() != source_len
        || source.metadata()?.len() != source_len
        || digest(&b)? != pin
    {
        return Err(Error::Project("Base image checksum mismatch"));
    }
    still(stage, BASE, &b)?;
    if capacity(&b, false)? > size {
        return Err(Error::Project("VM disk smaller than base"));
    }
    run(
        &b,
        &["info", "--output=json", PINNED_DISK],
        Duration::from_secs(30),
    )?;
    let o = leaf(
        stage,
        OVERLAY,
        libc::O_RDWR | libc::O_CREAT | libc::O_EXCL,
        true,
    )?;
    // -u only records the fixed backing name; the base has already been
    // validated through its descriptor rather than QEMU's pathname resolver.
    run(
        &o,
        &[
            "create",
            "-u",
            "-f",
            "qcow2",
            "-F",
            "qcow2",
            "-b",
            BASE,
            "/dev/fd/0",
            &size.to_string(),
        ],
        Duration::from_secs(30),
    )?;
    o.sync_all()?;
    let result = snapshot(stage, &b, &o)?;
    if result.gib != gib {
        return Err(invalid());
    }
    stage.sync_all()?;
    Ok(result)
}
pub(crate) fn grow(vm: &File, expected: &Geometry, gib: u32) -> Result<Geometry> {
    grow_image(vm, expected, gib, release()?.1)
}
fn grow_image(vm: &File, expected: &Geometry, gib: u32, pin: &str) -> Result<Geometry> {
    let size = validate_size(gib)?;
    let _hold = locked(vm)?;
    let b = leaf(vm, BASE, libc::O_RDONLY, true)?;
    let o = leaf(vm, OVERLAY, libc::O_RDWR, true)?;
    let now = snapshot(vm, &b, &o)?;
    if (now.dir, now.base, now.overlay, now.gib)
        != (expected.dir, expected.base, expected.overlay, expected.gib)
    {
        return Err(stale());
    }
    if gib <= now.gib {
        return Err(Error::Project("VM disk size must increase"));
    }
    room(vm, 0)?;
    if digest(&b)? != pin {
        return Err(Error::Project("Base image checksum mismatch"));
    }
    still(vm, BASE, &b)?;
    still(vm, OVERLAY, &o)?;
    run(
        &o,
        &["resize", PINNED_DISK, &size.to_string()],
        Duration::from_secs(60),
    )?;
    o.sync_all()?;
    let result = snapshot(vm, &b, &o)?;
    if result.gib != gib {
        return Err(invalid());
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        os::unix::fs::{symlink, DirBuilderExt},
        path::PathBuf,
    };
    struct Fx {
        path: PathBuf,
        vm: File,
        source: File,
        pin: String,
    }
    impl Fx {
        fn new() -> Self {
            let mut r = [0; 16];
            getrandom::getrandom(&mut r).unwrap();
            let path = std::env::temp_dir()
                .join(format!("lyra-test-disk-{:032x}", u128::from_le_bytes(r)));
            fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
            let vm = File::open(&path).unwrap();
            let source = leaf(
                &vm,
                "source",
                libc::O_CREAT | libc::O_EXCL | libc::O_RDWR,
                true,
            )
            .unwrap();
            run(
                &source,
                &["create", "-f", "qcow2", "/dev/fd/0", "16M"],
                Duration::from_secs(5),
            )
            .unwrap();
            let pin = digest(&source).unwrap();
            Self {
                path,
                vm,
                source,
                pin,
            }
        }
        fn ready(&self) -> Geometry {
            prepare_image(&self.source, &self.vm, &self.pin, 3).unwrap()
        }
    }
    impl Drop for Fx {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn darwin_clone_is_independent_and_does_not_overwrite() {
        let x = Fx::new();
        let cloned = match clone_base(&x.source, &x.vm).unwrap() {
            Some(file) => file,
            None => {
                // A non-APFS test volume can legitimately lack cloning.
                let mut info = std::mem::MaybeUninit::<libc::statfs>::uninit();
                assert_eq!(
                    unsafe { libc::fstatfs(x.vm.as_raw_fd(), info.as_mut_ptr()) },
                    0
                );
                let info = unsafe { info.assume_init() };
                let kind = unsafe { std::ffi::CStr::from_ptr(info.f_fstypename.as_ptr()) };
                assert_ne!(
                    kind.to_bytes(),
                    b"apfs",
                    "APFS clone unexpectedly unavailable"
                );
                return;
            }
        };
        assert_ne!(id(&x.source).unwrap(), id(&cloned).unwrap());
        assert_eq!(cloned.metadata().unwrap().nlink(), 1);
        assert_eq!(digest(&cloned).unwrap(), x.pin);
        x.source.write_all_at(b"Changed", 4096).unwrap();
        assert_ne!(digest(&x.source).unwrap(), x.pin);
        assert_eq!(digest(&cloned).unwrap(), x.pin);
        assert!(clone_base(&x.source, &x.vm).is_err());
        assert_eq!(digest(&cloned).unwrap(), x.pin);
        let y = Fx::new();
        symlink(y.path.join("source"), y.path.join(BASE)).unwrap();
        assert!(prepare_image(&y.source, &y.vm, &y.pin, 3).is_err());
        assert!(fs::symlink_metadata(y.path.join(BASE))
            .unwrap()
            .is_symlink());
        assert_eq!(digest(&y.source).unwrap(), y.pin);
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn darwin_nonclone_metadata_uses_clean_byte_copy() {
        let x = Fx::new();
        let attr = c"com.relyra.synthetic-private-fixture";
        let value = b"not-part-of-image";
        let rc = unsafe {
            libc::fsetxattr(
                x.source.as_raw_fd(),
                attr.as_ptr(),
                value.as_ptr().cast(),
                value.len(),
                0,
                0,
            )
        };
        if rc != 0 {
            assert!(clone_unsupported(&io::Error::last_os_error()));
            return;
        }
        assert!(!clone_metadata_eligible(&x.source).unwrap());
        assert!(clone_base(&x.source, &x.vm).unwrap().is_none());
        assert!(!x.path.join(BASE).exists());
        let _ = x.ready();
        let b = leaf(&x.vm, BASE, libc::O_RDONLY, true).unwrap();
        assert_eq!(digest(&b).unwrap(), x.pin);
        assert!(clone_metadata_eligible(&b).unwrap());
        assert_eq!(b.metadata().unwrap().mode() & 0o777, 0o400);
    }
    #[test]
    fn byte_copy_never_overwrites_existing_leaf() {
        let x = Fx::new();
        let existing = leaf(
            &x.vm,
            BASE,
            libc::O_RDWR | libc::O_CREAT | libc::O_EXCL,
            true,
        )
        .unwrap();
        existing.write_all_at(b"sentinel", 0).unwrap();
        assert!(copy_base(&x.source, &x.vm, x.source.metadata().unwrap().len()).is_err());
        assert_eq!(fs::read(x.path.join(BASE)).unwrap(), b"sentinel");
    }
    #[test]
    fn prepare_and_grow_readback() {
        let x = Fx::new();
        let g = x.ready();
        assert_eq!(g.gib, 3);
        assert!(g.allocated > 0 && g.allocated < GIB);
        assert_eq!(geometry(&x.vm).unwrap().gib, 3);
        assert!(prepare_image(&x.source, &x.vm, &x.pin, 3).is_err());
        assert_eq!(grow_image(&x.vm, &g, 4, &x.pin).unwrap().gib, 4);
        assert!(grow_image(&x.vm, &g, 5, &x.pin).is_err());
        assert_eq!(geometry(&x.vm).unwrap().gib, 4);
        let b = leaf(&x.vm, BASE, libc::O_RDONLY, true).unwrap();
        assert_eq!(b.metadata().unwrap().mode() & 0o777, 0o400);
        assert_eq!(digest(&b).unwrap(), x.pin);
    }
    #[test]
    fn bad_digest_or_source_is_rejected_before_overlay_creation() {
        let x = Fx::new();
        assert!(prepare_image(&x.source, &x.vm, &"0".repeat(64), 3).is_err());
        assert!(!x.path.join(OVERLAY).exists());
        let y = Fx::new();
        y.source.write_all_at(&4u64.to_be_bytes(), 72).unwrap();
        let actual = digest(&y.source).unwrap();
        assert!(prepare_image(&y.source, &y.vm, &actual, 3).is_err());
        assert!(!y.path.join(OVERLAY).exists());
    }
    #[test]
    fn refuse_wrong_base_link_or_changed_overlay_inode() {
        let x = Fx::new();
        let g = x.ready();
        let o = leaf(&x.vm, OVERLAY, libc::O_RDWR, true).unwrap();
        let off = be64(&o, 8).unwrap();
        o.write_all_at(b"evil.qcow2", off).unwrap();
        assert!(geometry(&x.vm).is_err());
        o.write_all_at(BASE.as_bytes(), off).unwrap();
        fs::copy(x.path.join(OVERLAY), x.path.join("other")).unwrap();
        fs::rename(x.path.join("other"), x.path.join(OVERLAY)).unwrap();
        assert!(grow_image(&x.vm, &g, 4, &x.pin).is_err());
        assert_eq!(geometry(&x.vm).unwrap().gib, 3);
        assert!(grow_image(&x.vm, &geometry(&x.vm).unwrap(), 4, "wrong").is_err());
    }
    #[test]
    fn symlink_hardlink_and_wrong_mode_are_rejected() {
        let x = Fx::new();
        symlink(x.path.join("source"), x.path.join(BASE)).unwrap();
        assert!(prepare_image(&x.source, &x.vm, &x.pin, 3).is_err());
        assert_eq!(digest(&x.source).unwrap(), x.pin);
        let y = Fx::new();
        let g = y.ready();
        fs::hard_link(y.path.join(OVERLAY), y.path.join("alias")).unwrap();
        assert!(grow_image(&y.vm, &g, 4, &y.pin).is_err());
        fs::remove_file(y.path.join("alias")).unwrap();
        fs::set_permissions(y.path.join(BASE), fs::Permissions::from_mode(0o600)).unwrap();
        assert!(geometry(&y.vm).is_err());
    }
    #[test]
    fn lifecycle_lock_and_request_bounds() {
        let x = Fx::new();
        let g = x.ready();
        let lock = locked(&x.vm).unwrap();
        assert!(grow_image(&x.vm, &g, 4, &x.pin).is_err());
        drop(lock);
        for n in [0, 2, 3, 1025] {
            assert!(grow_image(&x.vm, &g, n, &x.pin).is_err());
        }
        assert_eq!(geometry(&x.vm).unwrap().gib, 3);
    }
    #[test]
    fn corrupt_geometry_and_oversized_base_rejected() {
        let x = Fx::new();
        let g = x.ready();
        let o = leaf(&x.vm, OVERLAY, libc::O_RDWR, true).unwrap();
        o.write_all_at(&(3 * GIB + 1).to_be_bytes(), 24).unwrap();
        assert!(geometry(&x.vm).is_err());
        assert!(grow_image(&x.vm, &g, 4, &x.pin).is_err());
        let y = Fx::new();
        y.source.write_all_at(&(4 * GIB).to_be_bytes(), 24).unwrap();
        let pin = digest(&y.source).unwrap();
        assert!(prepare_image(&y.source, &y.vm, &pin, 3).is_err());
        assert!(!y.path.join(OVERLAY).exists());
    }
    #[test]
    fn expired_child_is_killed_and_reaped() {
        let mut child = Command::new("/bin/sleep")
            .arg("30")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        assert!(wait_child(&mut child, Duration::ZERO).is_err());
        assert!(child.try_wait().unwrap().is_some());
    }
    #[test]
    fn exact_metadata_cas_and_stale_geometry() {
        let x = Fx::new();
        let root_path = x.path.canonicalize().unwrap();
        let vms = root_path.join("vms");
        fs::DirBuilder::new().mode(0o700).create(&vms).unwrap();
        let name = "lyra-qemu-test";
        let directory = vms.join(name);
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        let vm = File::open(&directory).unwrap();
        let g = prepare_image(&x.source, &vm, &x.pin, 3).unwrap();
        let state = crate::state::StateRoot::open(
            &root_path,
            &root_path.with_extension("source"),
            &root_path.with_extension("home"),
        )
        .unwrap();
        let path = format!("vms/{name}/image.json");
        let raw = |gib| {
            serde_json::to_vec(
                &serde_json::json!({"verified_sha256":release().unwrap().1,"disk_gib":gib}),
            )
            .unwrap()
        };
        let old = raw(3);
        state.disk_commit(name, &g, None, &old).unwrap();
        assert!(state.disk_commit(name, &g, None, &old).is_err());
        let next = grow_image(&vm, &g, 4, &x.pin).unwrap();
        let new = raw(4);
        assert!(state.disk_commit(name, &g, Some(&old), &new).is_err());
        assert!(state.disk_commit(name, &next, Some(b"{}"), &new).is_err());
        assert_eq!(state.read(&path).unwrap().unwrap(), old);
        assert!(state.disk_commit(name, &next, Some(&old), &raw(5)).is_err());
        state.disk_commit(name, &next, Some(&old), &new).unwrap();
        assert_eq!(state.read(&path).unwrap().unwrap(), new);
    }
    #[test]
    fn qemu_writer_blocks_resize() {
        use std::io::{BufRead, BufReader};
        let x = Fx::new();
        let g = x.ready();
        // Keep qemu-io's image open. Its first completed info command is the
        // readiness barrier, not a sleep or a guess about process startup.
        let io_tool = std::path::Path::new(tool().unwrap()).with_file_name("qemu-io");
        let mut busy = Command::new(io_tool)
            .current_dir(&x.path)
            .args(["-f", "qcow2", OVERLAY])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut input = busy.stdin.take().unwrap();
        writeln!(input, "info").unwrap();
        input.flush().unwrap();
        let out = busy.stdout.take().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || {
            let mut b = BufReader::new(out);
            let mut s = String::new();
            let _ = tx.send(b.read_line(&mut s).is_ok_and(|n| n > 0));
            let _ = io::copy(&mut b, &mut io::sink());
        });
        let ready = rx.recv_timeout(Duration::from_secs(5));
        let result = if ready == Ok(true) {
            Some(grow_image(&x.vm, &g, 4, &x.pin))
        } else {
            None
        };
        drop(input);
        let _ = busy.kill();
        let _ = busy.wait();
        reader.join().unwrap();
        assert!(result.expect("qemu-io did not open the fixture").is_err());
        assert_eq!(geometry(&x.vm).unwrap().gib, 3);
    }
}
