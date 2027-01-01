//! Portable relyra guest pack and explicit offline first-install base import.
//! The release pin is supplied from trusted release metadata, never from the
//! pack being checked. The base is the *unmodified* pinned Canonical image;
//! native VM provisioning still makes its own copy, seed and SSH keys.
use super::*;
use crate::error::{Error, Result};
use std::ffi::OsString;

const MAX_PACK: usize = 6 * 1024 * 1024;
const MAX_IMAGE: u64 = 2 * 1024 * 1024 * 1024;
fn cloud_arch(target: Target) -> &'static str {
    match target.arch {
        Arch::Arm64 => "arm64",
        Arch::X64 => "amd64",
    }
}

fn artifact(bundle: &VerifiedBundle) -> io::Result<Vec<u8>> {
    let arch = cloud_arch(bundle.target);
    let (filename, image_pin) = lyra_runtime_core::vm_image::release(arch).ok_or_else(invalid)?;
    let recipe = lyra_runtime_core::vm_image::recipe(arch).ok_or_else(invalid)?;
    let relay = &bundle.assets[&bundle.target.relay()].bytes;
    // Canonical serialized bytes, independent of input file mtime and absolute path.
    let mut raw = serde_json::to_vec_pretty(&serde_json::json!({
        "format": "relyra-guest-pack-v1",
        "guest_arch": arch,
        "release_manifest_sha256": bundle.pin(),
        "base": {
            "filename": filename, "sha256": image_pin,
            "source": recipe["image"], "mirror": mirror_url(arch)?, "checksums": recipe["checksums"], "signature": recipe["signature"],
            "distribution": "Ubuntu Minimal 24.04 LTS", "modified": false, "included": false
        },
        "relay": {
            "sha256": digest(relay), "size": relay.len(),
            "encoding": "gzip+base64", "content": relay::encoded(relay)?
        },
        "bootstrap": "native cloud-init; fresh per-VM overlays, seed and SSH credentials",
        "not_included": ["Ubuntu base image", "Paseo daemon/plugins", "provider harnesses", "provider credentials", "locale packages", "host compilers and SDKs"]
    })).map_err(io::Error::other)?;
    raw.push(b'\n');
    if raw.len() > MAX_PACK {
        return Err(invalid());
    }
    Ok(raw)
}

fn read_pack(path: &Path) -> io::Result<Vec<u8>> {
    let parent = Tree::open(path.parent().ok_or_else(invalid)?)?;
    let leaf = path.file_name().ok_or_else(invalid)?;
    if parent.path.join(leaf) != path {
        return Err(invalid());
    }
    read_asset_at(&parent.fd, leaf, MAX_PACK, None).map(|(asset, _)| asset.bytes)
}
fn verify_pack(bundle: &VerifiedBundle, path: &Path) -> io::Result<()> {
    if read_pack(path)? != artifact(bundle)? {
        return Err(invalid());
    }
    Ok(())
}
fn unlink(d: &File, name: &OsStr) -> io::Result<()> {
    let n = CString::new(name.as_bytes()).map_err(|_| invalid())?;
    if unsafe { libc::unlinkat(d.as_raw_fd(), n.as_ptr(), 0) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
/// A private, exclusive staging file; no partial asset or overwrite at final
/// name, including concurrent callers. No symlink following.
fn publish(
    parent: &Tree,
    leaf: &OsStr,
    mode: u32,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    publish_checked(parent, leaf, mode, write, || Ok(()))
}
pub(super) fn publish_checked(
    parent: &Tree,
    leaf: &OsStr,
    mode: u32,
    write: impl FnOnce(&mut File) -> io::Result<()>,
    before_publish: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    let mut nonce = [0u8; 16];
    getrandom::getrandom(&mut nonce).map_err(|_| invalid())?;
    let temporary = format!(".relyra-guest-pack-{}", crate::hex(&nonce));
    let temporary = OsStr::new(&temporary);
    let mut file = openat(
        &parent.fd,
        temporary,
        libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
    )?;
    let result = (|| {
        write(&mut file)?;
        file.set_permissions(fs::Permissions::from_mode(mode))?;
        file.sync_all()?;
        if !exact(
            &file.metadata()?,
            &openat(&parent.fd, temporary, libc::O_RDONLY | libc::O_NONBLOCK)?.metadata()?,
        ) || !same(
            &parent.fd.metadata()?,
            &root_file(&parent.path)?.metadata()?,
        ) {
            return Err(invalid());
        }
        before_publish()?;
        distribution::publish_once(&parent.fd, temporary, leaf)
    })();
    if let Err(error) = result {
        let _ = unlink(&parent.fd, temporary);
        return Err(error);
    }
    parent.fd.sync_all()
}

fn stream_checked(
    parent: &Tree,
    leaf: &OsStr,
    expected: &str,
    mut out: impl Write,
) -> io::Result<()> {
    let mut f = openat(&parent.fd, leaf, libc::O_RDONLY | libc::O_NONBLOCK)?;
    let before = f.metadata()?;
    if !regular(&before) || before.len() == 0 || before.len() > MAX_IMAGE {
        return Err(invalid());
    }
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 1024 * 1024];
    let mut total = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > before.len() {
            return Err(invalid());
        }
        hash.update(&buf[..n]);
        out.write_all(&buf[..n])?;
    }
    if total != before.len()
        || crate::hex(&hash.finalize()) != expected
        || !exact(&before, &f.metadata()?)
        || !exact(
            &before,
            &openat(&parent.fd, leaf, libc::O_RDONLY | libc::O_NONBLOCK)?.metadata()?,
        )
        || !same(
            &parent.fd.metadata()?,
            &root_file(&parent.path)?.metadata()?,
        )
    {
        return Err(invalid());
    }
    Ok(())
}

fn import_base(source: &Path, cache: &Path, filename: &str, pin: &str) -> io::Result<()> {
    let dest = Tree::open(cache)?;
    let leaf = OsStr::new(filename);
    // Never replace an existing file, even if it is corrupt. A valid existing
    // cache entry is idempotent and needs no source image to be read again.
    match stream_checked(&dest, leaf, pin, io::sink()) {
        Ok(()) => return Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let src = Tree::open(source.parent().ok_or_else(invalid)?)?;
    let name = source.file_name().ok_or_else(invalid)?;
    if src.path.join(name) != source {
        return Err(invalid());
    }
    publish(&dest, leaf, 0o400, |f| stream_checked(&src, name, pin, f))?;
    stream_checked(&dest, leaf, pin, io::sink())
}

/// Fixed project-owned distribution point for the original Canonical bytes.
/// Neither a pack nor a guest may supply a URL or redirect configuration.
fn mirror_url(arch: &str) -> io::Result<String> {
    let (leaf, _) = lyra_runtime_core::vm_image::release(arch).ok_or_else(invalid)?;
    Ok(format!(
        "https://github.com/cat1d0g/relyra/releases/download/images-20261211/{leaf}"
    ))
}

fn copy_verified(input: impl Read, mut out: impl Write, pin: &str, limit: u64) -> io::Result<()> {
    let mut input = input.take(limit + 1);
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 1024 * 1024];
    let mut total = 0;
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > limit {
            return Err(invalid());
        }
        hash.update(&buf[..n]);
        out.write_all(&buf[..n])?;
    }
    if total == 0 || crate::hex(&hash.finalize()) != pin {
        return Err(invalid());
    }
    Ok(())
}

fn fetch_base(
    cache: &Path,
    filename: &str,
    pin: &str,
    download: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    let dest = Tree::open(cache)?;
    let leaf = OsStr::new(filename);
    match stream_checked(&dest, leaf, pin, io::sink()) {
        Ok(()) => return Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    publish(&dest, leaf, 0o400, download)?;
    stream_checked(&dest, leaf, pin, io::sink())
}

fn official_url(arch: &str) -> io::Result<String> {
    lyra_runtime_core::vm_image::recipe(arch)
        .and_then(|recipe| recipe["image"].as_str().map(str::to_owned))
        .ok_or_else(invalid)
}
fn download_from_known(
    arch: &str,
    mirror: bool,
    pin: &str,
    out: impl Write,
    seconds: u32,
) -> io::Result<()> {
    use std::process::{Command, Stdio};
    let mut curl = Command::new("/usr/bin/curl");
    curl.env_clear()
        .args([
            "--disable",
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--max-redirs",
            "5",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--noproxy",
            "*",
            "--connect-timeout",
            "15",
            "--speed-time",
            "20",
            "--speed-limit",
            "1024",
            "--max-time",
            &seconds.to_string(),
            "--max-filesize",
            "2147483648",
            "--output",
            "-",
            "--",
        ])
        .arg(if mirror {
            mirror_url(arch)?
        } else {
            official_url(arch)?
        })
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = curl.spawn()?;
    let result = child
        .stdout
        .take()
        .ok_or_else(invalid)
        .and_then(|stdout| copy_verified(stdout, out, pin, MAX_IMAGE));
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    result?;
    if !status.success() {
        return Err(invalid());
    }
    Ok(())
}
/// Verify the actual pinned image only when opening the setup wizard. The
/// ordinary catalog remains metadata-only and VM creation verifies separately.
pub(crate) fn setup_status(root: &crate::state::StateRoot) -> Result<&'static str> {
    root.verify()?;
    let cache = Tree::open(&root.path().join("cache/images"))?;
    if !same(&cache.fd.metadata()?, &root.owner_vm_cache()?.metadata()?) {
        return Err(Error::UnsafeDirectory);
    }
    let (filename, pin) = lyra_runtime_core::vm_image::release(cloud_arch(Target::current()?)).ok_or(Error::Invalid)?;
    let state = match stream_checked(&cache, OsStr::new(filename), pin, io::sink()) {
        Ok(()) => "ready",
        Err(e) if e.kind() == io::ErrorKind::NotFound => "missing",
        Err(_) => "invalid",
    };
    root.verify()?;
    if !same(&cache.fd.metadata()?, &root.owner_vm_cache()?.metadata()?) {
        return Err(Error::UnsafeDirectory);
    }
    Ok(state)
}

/// Owner-authenticated first-VM preparation uses exactly the compiled recipe
/// of this already verified Runtime. No guest or serialized URL can enter it.
enum OwnerBaseSource {
    Official,
    Mirror,
    Local(PathBuf),
}
pub(crate) struct OwnerBasePlan {
    root: std::sync::Arc<crate::state::StateRoot>,
    cache: Tree,
    source: OwnerBaseSource,
    arch: &'static str,
    filename: &'static str,
    pin: &'static str,
}
struct CancellableWriter<'a, W> {
    writer: W,
    cancel: &'a std::sync::atomic::AtomicBool,
    deadline: std::time::Instant,
}
impl<W: Write> Write for CancellableWriter<'_, W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.check()?;
        self.writer.write(data)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.check()?;
        self.writer.flush()
    }
}
impl<W> CancellableWriter<'_, W> {
    fn check(&self) -> io::Result<()> {
        if self.cancel.load(std::sync::atomic::Ordering::Acquire)
            || std::time::Instant::now() >= self.deadline
        {
            return Err(io::Error::other("Base preparation stopped"));
        }
        Ok(())
    }
}
impl OwnerBasePlan {
    pub(crate) fn new(
        root: std::sync::Arc<crate::state::StateRoot>,
        data: serde_json::Value,
        _permit: crate::desktop_authority::OwnerPermit,
    ) -> Result<Self> {
        let fields = data.as_object().ok_or(Error::Invalid)?;
        if data["operation"] != "qemu-base-prepare" || data["name"] != "" {
            return Err(Error::Invalid);
        }
        let source = match data["source"].as_str() {
            Some("official") if fields.len() == 3 => OwnerBaseSource::Official,
            Some("mirror") if fields.len() == 3 => OwnerBaseSource::Mirror,
            Some("local") if fields.len() == 4 => {
                let path = PathBuf::from(
                    data["path"]
                        .as_str()
                        .filter(|v| !v.is_empty() && v.len() <= 4096)
                        .ok_or(Error::Invalid)?,
                );
                if !path.is_absolute() {
                    return Err(Error::Invalid);
                }
                OwnerBaseSource::Local(path)
            }
            _ => return Err(Error::Invalid),
        };
        root.verify()?;
        let cache = Tree::open(&root.path().join("cache/images"))?;
        if !same(&cache.fd.metadata()?, &root.owner_vm_cache()?.metadata()?) {
            return Err(Error::UnsafeDirectory);
        }
        let arch = cloud_arch(Target::current()?);
        let (filename, pin) = lyra_runtime_core::vm_image::release(arch).ok_or(Error::Invalid)?;
        root.verify()?;
        Ok(Self {
            root,
            cache,
            source,
            arch,
            filename,
            pin,
        })
    }
    pub(crate) fn run(self, cancel: &std::sync::atomic::AtomicBool) -> Result<serde_json::Value> {
        self.root.verify()?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(300);
        let bounded = |writer| CancellableWriter {
            writer,
            cancel,
            deadline,
        };
        let leaf = OsStr::new(self.filename);
        let result = (|| -> io::Result<()> {
            bounded(io::sink()).check()?;
            match stream_checked(&self.cache, leaf, self.pin, bounded(io::sink())) {
                Ok(()) => return Ok(()),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
            publish_checked(
                &self.cache,
                leaf,
                0o400,
                |f| {
                    let mut out = CancellableWriter {
                        writer: f,
                        cancel,
                        deadline,
                    };
                    if let OwnerBaseSource::Local(source) = &self.source {
                        let src = Tree::open(source.parent().ok_or_else(invalid)?)?;
                        let name = source.file_name().ok_or_else(invalid)?;
                        if src.path.join(name) != *source {
                            return Err(invalid());
                        }
                        stream_checked(&src, name, self.pin, &mut out)?;
                    } else {
                        download_from_known(
                            self.arch,
                            matches!(self.source, OwnerBaseSource::Mirror),
                            self.pin,
                            &mut out,
                            300,
                        )?;
                    }
                    out.check()
                },
                || {
                    bounded(io::sink()).check()?;
                    self.root.verify().map_err(|_| invalid())?;
                    if !same(
                        &self.cache.fd.metadata()?,
                        &self
                            .root
                            .owner_vm_cache()
                            .map_err(|_| invalid())?
                            .metadata()?,
                    ) {
                        return Err(invalid());
                    }
                    Ok(())
                },
            )?;
            stream_checked(&self.cache, leaf, self.pin, io::sink())
        })();
        result.map_err(|_| Error::Project("Official Ubuntu image unavailable or invalid; provide the pinned image locally. Existing files not overwritten"))?;
        self.root.verify()?;
        if !same(
            &self.cache.fd.metadata()?,
            &self.root.owner_vm_cache()?.metadata()?,
        ) {
            return Err(Error::UnsafeDirectory);
        }
        Ok(serde_json::json!({"image_ready":true,"verified":true}))
    }
}
pub(crate) fn cli(action: &str, args: Vec<OsString>) -> Result<()> {
    if args.len()
        != match action {
            "guest-base-prepare" => 5,
            "guest-base-fetch" => 4,
            _ => 3,
        }
    {
        return Err(Error::Invalid);
    }
    let bundle = VerifiedBundle::verify_local(
        Path::new(&args[0]),
        args[1].to_str().ok_or(Error::Invalid)?,
        Target::current()?,
    )
    .map_err(|_| {
        Error::Project("Guest pack requires the trusted matching release bundle and SHA-256 pin")
    })?;
    bundle.verify_current_executable()?;
    let pack = Path::new(&args[2]);
    match action {
        "guest-pack-build" => {
            let dest = Tree::open(pack.parent().ok_or(Error::Invalid)?)?;
            let leaf = pack.file_name().ok_or(Error::Invalid)?;
            if dest.path.join(leaf) != pack {
                return Err(Error::Invalid);
            }
            let bytes = artifact(&bundle)?;
            publish(&dest, leaf, 0o600, |f| f.write_all(&bytes))?;
            verify_pack(&bundle, pack)?;
            println!("{}", digest(&bytes));
        }
        "guest-pack-verify" => {
            verify_pack(&bundle, pack)
                .map_err(|_| Error::Project("Guest pack differs from the trusted release"))?;
            println!(
                "Guest pack verified; Ubuntu base image and optional dependencies are not included"
            );
        }
        "guest-base-prepare" => {
            verify_pack(&bundle, pack)
                .map_err(|_| Error::Project("Guest pack differs from the trusted release"))?;
            let (filename, pin) = lyra_runtime_core::vm_image::release(cloud_arch(bundle.target))
                .ok_or(Error::Invalid)?;
            import_base(Path::new(&args[3]), Path::new(&args[4]), filename, pin)
                .map_err(|_| Error::Project("Pinned Ubuntu image missing, invalid, or cache not private; existing files not overwritten"))?;
            println!("Pinned Ubuntu base verified in cache; optional guest dependencies are not included");
        }
        "guest-base-fetch" => {
            verify_pack(&bundle, pack)
                .map_err(|_| Error::Project("Guest pack differs from the trusted release"))?;
            let arch = cloud_arch(bundle.target);
            let (filename, pin) =
                lyra_runtime_core::vm_image::release(arch).ok_or(Error::Invalid)?;
            fetch_base(Path::new(&args[3]), filename, pin, |f| download_from_known(arch, true, pin, f, 300))
                .map_err(|_| Error::Project("Pinned image unavailable or invalid; provide the official image offline. Existing files not overwritten"))?;
            println!(
                "Pinned Ubuntu mirror image verified; optional guest dependencies are not included"
            );
        }
        _ => return Err(Error::Invalid),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn canceled_write_and_concurrent_publication_leave_only_complete_file() {
        use std::{
            os::unix::fs::DirBuilderExt,
            sync::{
                atomic::{AtomicBool, Ordering},
                Arc, Barrier,
            },
        };
        let mut nonce = [0u8; 16];
        getrandom::getrandom(&mut nonce).unwrap();
        let path = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("relyra-base-cancel-{}", crate::hex(&nonce)));
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        let dest = Tree::open(&path).unwrap();
        let stop = AtomicBool::new(false);
        assert!(publish(&dest, OsStr::new("image"), 0o400, |f| {
            let mut out = CancellableWriter {
                writer: f,
                cancel: &stop,
                deadline: std::time::Instant::now() + std::time::Duration::from_secs(5),
            };
            out.write_all(b"partial")?;
            stop.store(true, Ordering::Release);
            out.write_all(b"rest")
        })
        .is_err());
        assert_eq!(fs::read_dir(&path).unwrap().count(), 0);
        assert!(publish_checked(
            &dest,
            OsStr::new("image"),
            0o400,
            |f| f.write_all(b"complete-cancelled"),
            || Err(invalid())
        )
        .is_err());
        assert_eq!(fs::read_dir(&path).unwrap().count(), 0);
        let barrier = Arc::new(Barrier::new(2));
        let results = std::thread::scope(|s| {
            let one = s.spawn(|| {
                publish(&dest, OsStr::new("image"), 0o400, |f| {
                    f.write_all(b"complete-one")?;
                    barrier.wait();
                    Ok(())
                })
            });
            let two = s.spawn(|| {
                publish(&dest, OsStr::new("image"), 0o400, |f| {
                    f.write_all(b"complete-two")?;
                    barrier.wait();
                    Ok(())
                })
            });
            [one.join().unwrap().is_ok(), two.join().unwrap().is_ok()]
        });
        assert_eq!(results.iter().filter(|v| **v).count(), 1);
        assert_eq!(fs::read_dir(&path).unwrap().count(), 1);
        assert!(matches!(
            fs::read(path.join("image")).unwrap().as_slice(),
            b"complete-one" | b"complete-two"
        ));
        fs::remove_dir_all(&path).unwrap();
    }
    #[test]
    fn official_source_is_exact_pinned_recipe() {
        for arch in ["arm64", "amd64"] {
            assert_eq!(official_url(arch).unwrap(), format!("https://cloud-images.ubuntu.com/minimal/releases/noble/release-20261211/ubuntu-24.04-minimal-cloudimg-{arch}.img"));
        }
        assert!(official_url("../other").is_err());
    }
    #[test]
    fn bounded_verified_mirror_payload() {
        let bytes = b"trusted fixture";
        let pin = digest(bytes);
        let mut out = Vec::new();
        copy_verified(&bytes[..], &mut out, &pin, bytes.len() as u64).unwrap();
        assert_eq!(out, bytes);
        assert!(copy_verified(&bytes[..], io::sink(), &pin, bytes.len() as u64 - 1).is_err());
        assert!(copy_verified(&bytes[..], io::sink(), &"0".repeat(64), 100).is_err());
        assert!(copy_verified(&b""[..], io::sink(), &digest(b""), 100).is_err());
        for arch in ["arm64", "amd64"] {
            let (leaf, _) = lyra_runtime_core::vm_image::release(arch).unwrap();
            assert_eq!(
                mirror_url(arch).unwrap(),
                format!(
                    "https://github.com/cat1d0g/relyra/releases/download/images-20261211/{leaf}"
                )
            );
        }
        assert!(mirror_url("../other").is_err());
    }
    #[test]

    fn immutable_import_and_no_links_or_partial_publication() {
        let mut nonce = [0u8; 16];
        getrandom::getrandom(&mut nonce).unwrap();
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("relyra-guest-pack-test-{}", crate::hex(&nonce)));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        use std::os::unix::fs::DirBuilderExt;
        let result = (|| {
            let src = root.join("source");
            let cache = root.join("cache");
            fs::DirBuilder::new().mode(0o700).create(&src).unwrap();
            fs::DirBuilder::new().mode(0o700).create(&cache).unwrap();
            let original = src.join("original");
            fs::write(&original, b"unmodified official base fixture").unwrap();
            let pin = digest(b"unmodified official base fixture");
            assert!(import_base(&original, &cache, "image", &"0".repeat(64)).is_err());
            assert_eq!(fs::read_dir(&cache).unwrap().count(), 0);
            assert!(fetch_base(&cache, "image", &pin, |f| copy_verified(
                &b"bad"[..],
                f,
                &pin,
                100
            ))
            .is_err());
            assert_eq!(fs::read_dir(&cache).unwrap().count(), 0);
            let linked = src.join("linked");
            std::os::unix::fs::symlink(&original, &linked).unwrap();
            assert!(import_base(&linked, &cache, "image", &pin).is_err());
            fs::remove_file(&linked).unwrap();
            fs::hard_link(&original, &linked).unwrap();
            assert!(import_base(&linked, &cache, "image", &pin).is_err());
            fs::remove_file(&linked).unwrap();
            import_base(&original, &cache, "image", &pin).unwrap();
            import_base(&src.join("missing"), &cache, "image", &pin).unwrap();
            fetch_base(&cache, "image", &pin, |_| {
                panic!("would contact mirror for verified existing image")
            })
            .unwrap();
            assert_eq!(
                fs::read(cache.join("image")).unwrap(),
                fs::read(&original).unwrap()
            );
            assert!(import_base(&original, &cache, "image", &"0".repeat(64)).is_err());
            assert_eq!(fs::read_dir(&cache).unwrap().count(), 1);
        })();
        fs::remove_dir_all(&root).unwrap();
        result
    }
}
