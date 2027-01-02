//! Optional, owner-requested cache of exactly reviewed netRo Linux artifacts.
//! Fetch only compiled public HTTPS release URLs, or import offline. Never run on the host.
use super::*;
use crate::error::{Error, Result};
use std::{
    ffi::OsString,
    io::{Seek, SeekFrom},
};

pub(crate) const CACHE: &str = "netro-5.0.1";
pub(crate) const VERSION: &str = "5.0.1";
#[derive(Clone, Copy)]
pub(crate) struct Artifact {
    pub(crate) name: &'static str,
    pub(crate) arch: &'static str,
    pub(crate) size: u64,
    pub(crate) sha: &'static str,
    archive_size: u64,
    archive_sha: &'static str,
}
const ARTIFACTS: [Artifact; 2] = [
    Artifact {
        name: "netro-linux-arm64",
        arch: "aarch64",
        size: 4592568,
        sha: "6bf69b6f121d852d1f8e13a2c007185e2c7057954330005beaab758f42a4e0bc",
        archive_size: 2336180,
        archive_sha: "d1532bef5e3832fa4f299f28f36a1d6475d7b84a891c786ab4a692247f29fa02",
    },
    Artifact {
        name: "netro-linux-x64",
        arch: "x86_64",
        size: 5809608,
        sha: "f3aefafead2a44f0bddd38a7471c4b192bc7515c6d8e8afd92e8cd0c21de3f43",
        archive_size: 2564972,
        archive_sha: "e1120de1638d3316400075766667e8e7710159c07939b808158b655ad2260b8b",
    },
];
fn bad() -> io::Error {
    io::Error::other("Official netRo 5.0.1 cache missing or invalid")
}
fn current() -> io::Result<Artifact> {
    ARTIFACTS
        .iter()
        .find(|a| a.arch == Arch::current().ok().map(|a| a.guest()).unwrap_or(""))
        .copied()
        .ok_or_else(bad)
}
fn same_tree(tree: &Tree) -> io::Result<()> {
    if !same(&tree.fd.metadata()?, &root_file(&tree.path)?.metadata()?) {
        return Err(bad());
    }
    Ok(())
}
pub(crate) fn validate_roster(path: &Path) -> io::Result<()> {
    let tree = Tree::open(path)?;
    for item in fs::read_dir(path)? {
        let item = item?;
        let name = item.file_name();
        let pending = name.to_str().and_then(|n| n.strip_prefix(".pending-"));
        let a = ARTIFACTS
            .iter()
            .find(|a| name == a.name || pending == Some(a.name))
            .ok_or_else(bad)?;
        let m = openat(&tree.fd, &name, libc::O_RDONLY | libc::O_NONBLOCK)?.metadata()?;
        if !regular(&m)
            || !exact(&m, &fs::symlink_metadata(item.path())?)
            || if pending.is_some() {
                !matches!(m.mode() & 0o7777, 0o400 | 0o600) || m.len() > a.size
            } else {
                m.mode() & 0o7777 != 0o400 || m.len() != a.size
            }
        {
            return Err(bad());
        }
    }
    same_tree(&tree)
}
pub(crate) struct Pack {
    tree: Tree,
    file: File,
    stamp: Metadata,
    pub(crate) artifact: Artifact,
}
impl Pack {
    fn open(path: &Path, a: Artifact) -> io::Result<Self> {
        validate_roster(path)?;
        let tree = Tree::open(path)?;
        let mut file = openat(
            &tree.fd,
            OsStr::new(a.name),
            libc::O_RDONLY | libc::O_NONBLOCK,
        )?;
        let stamp = file.metadata()?;
        if !regular(&stamp) || stamp.mode() & 0o7777 != 0o400 || stamp.len() != a.size {
            return Err(bad());
        }
        let mut bytes = Vec::new();
        (&mut file).take(a.size + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 != a.size || digest(&bytes) != a.sha {
            return Err(bad());
        }
        let mut p = Self {
            tree,
            file,
            stamp,
            artifact: a,
        };
        p.check()?;
        p.file.seek(SeekFrom::Start(0))?;
        Ok(p)
    }
    pub(crate) fn cached(state: &Path) -> io::Result<Self> {
        Self::open(&state.join("cache").join(CACHE), current()?)
    }
    pub(crate) fn check(&self) -> io::Result<()> {
        same_tree(&self.tree)?;
        if !exact(&self.stamp, &self.file.metadata()?)
            || !exact(
                &self.stamp,
                &openat(
                    &self.tree.fd,
                    OsStr::new(self.artifact.name),
                    libc::O_RDONLY | libc::O_NONBLOCK,
                )?
                .metadata()?,
            )
        {
            return Err(bad());
        }
        Ok(())
    }
    pub(crate) fn file(&self) -> io::Result<File> {
        self.check()?;
        let mut f = self.file.try_clone()?;
        f.seek(SeekFrom::Start(0))?;
        Ok(f)
    }
}
fn octal(s: &[u8]) -> io::Result<usize> {
    let s = std::str::from_utf8(s)
        .map_err(|_| bad())?
        .trim_matches(['\0', ' ']);
    usize::from_str_radix(s, 8).map_err(|_| bad())
}
fn extract(bytes: &[u8]) -> io::Result<(Artifact, Vec<u8>)> {
    let a = ARTIFACTS
        .iter()
        .find(|a| a.archive_size == bytes.len() as u64 && digest(bytes) == a.archive_sha)
        .copied()
        .ok_or_else(bad)?;
    // No tar paths are ever materialized. Exact archive hash is required before decompression.
    let mut tar = Vec::new();
    flate2::read::GzDecoder::new(bytes)
        .take(a.size + 16385)
        .read_to_end(&mut tar)?;
    if tar.len() as u64 > a.size + 16384 {
        return Err(bad());
    }
    let mut offset = 0usize;
    let mut binary = None;
    let mut version = false;
    while let Some(header) = tar.get(offset..offset + 512) {
        if header.iter().all(|b| *b == 0) {
            break;
        }
        let name = header[..100].split(|b| *b == 0).next().ok_or_else(bad)?;
        let size = octal(&header[124..136])?;
        if !matches!(header[156], 0 | b'0') {
            return Err(bad());
        }
        let data = tar.get(offset + 512..offset + 512 + size).ok_or_else(bad)?;
        if name == a.name.as_bytes()
            && binary.is_none()
            && size as u64 == a.size
            && digest(data) == a.sha
        {
            binary = Some(data.to_vec());
        } else if name == b"VERSION.txt" && !version && size <= 256 {
            version = true;
        } else {
            return Err(bad());
        }
        offset += 512 + size.div_ceil(512) * 512;
    }
    if !version
        || tar
            .get(offset..)
            .is_none_or(|t| t.len() < 1024 || t.iter().any(|b| *b != 0))
    {
        return Err(bad());
    }
    Ok((a, binary.ok_or_else(bad)?))
}
fn prepare(source: &Path, cache: &Path) -> io::Result<Artifact> {
    let mut archive = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(source)?;
    let m = archive.metadata()?;
    if !m.is_file() || m.nlink() != 1 || !ARTIFACTS.iter().any(|a| a.archive_size == m.len()) {
        return Err(bad());
    }
    let mut bytes = Vec::new();
    (&mut archive).take(m.len() + 1).read_to_end(&mut bytes)?;
    if !exact(&m, &archive.metadata()?) {
        return Err(bad());
    }
    let (a, binary) = extract(&bytes)?;
    let parent = Tree::open(cache)?;
    publish_binary(&parent, a, &binary, || same_tree(&parent))?;
    Ok(a)
}
fn publish_binary(
    parent: &Tree,
    a: Artifact,
    binary: &[u8],
    verify: impl Fn() -> io::Result<()>,
) -> io::Result<()> {
    if binary.len() as u64 != a.size || digest(binary) != a.sha {
        return Err(bad());
    }
    verify()?;
    let path = parent.path.join(CACHE);
    match mkdirat(&parent.fd, OsStr::new(CACHE)) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let dest = Tree::open(&path)?;
    if !same(
        &dest.fd.metadata()?,
        &openat(
            &parent.fd,
            OsStr::new(CACHE),
            libc::O_RDONLY | libc::O_DIRECTORY,
        )?
        .metadata()?,
    ) {
        return Err(bad());
    }
    validate_roster(&path)?;
    match Pack::open(&path, a) {
        Ok(_) => return verify(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let pending = format!(".pending-{}", a.name);
    let leaf = OsStr::new(&pending);
    let mut dst = openat(
        &dest.fd,
        leaf,
        libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
    )?;
    let result = (|| -> io::Result<()> {
        dst.write_all(binary)?;
        dst.set_permissions(fs::Permissions::from_mode(0o400))?;
        dst.sync_all()?;
        if !exact(
            &dst.metadata()?,
            &openat(&dest.fd, leaf, libc::O_RDONLY | libc::O_NONBLOCK)?.metadata()?,
        ) {
            return Err(bad());
        }
        same_tree(&dest)?;
        same_tree(parent)?;
        verify()?;
        distribution::publish_once(&dest.fd, leaf, OsStr::new(a.name))?;
        Ok(())
    })();
    if result.is_err() {
        if openat(&dest.fd, leaf, libc::O_RDONLY | libc::O_NONBLOCK)
            .and_then(|f| Ok(same(&f.metadata()?, &dst.metadata()?)))
            .unwrap_or(false)
        {
            if let Ok(n) = CString::new(pending) {
                unsafe {
                    libc::unlinkat(dest.fd.as_raw_fd(), n.as_ptr(), 0);
                }
            }
        }
    }
    result?;
    dest.fd.sync_all()?;
    parent.fd.sync_all()?;
    Pack::open(&path, a)?.check()?;
    verify()
}
fn official_url(a: Artifact) -> &'static str {
    match a.arch {
        "aarch64" => {
            "https://github.com/ALSRKAL/netRo/releases/download/v5.0.1/netro-linux-arm64.tar.gz"
        }
        "x86_64" => {
            "https://github.com/ALSRKAL/netRo/releases/download/v5.0.1/netro-linux-x64.tar.gz"
        }
        _ => unreachable!("only compiled reviewed architectures"),
    }
}
fn read_archive(a: Artifact, input: impl Read) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    input.take(a.archive_size + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != a.archive_size || digest(&bytes) != a.archive_sha {
        return Err(bad());
    }
    Ok(bytes)
}
fn fetch_official(a: Artifact) -> io::Result<Vec<u8>> {
    use std::process::{Command, Stdio};
    // No browser state, user config, proxy credentials, authorization or
    // external VM request. Redirect only over HTTPS, and accept pinned bytes.
    let mut child = Command::new("/usr/bin/curl")
        .env_clear()
        .args([
            "--disable",
            "--fail",
            "--silent",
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
            "10",
            "--speed-time",
            "15",
            "--speed-limit",
            "1024",
            "--max-time",
            "45",
            "--max-filesize",
            &a.archive_size.to_string(),
            "--output",
            "-",
            "--",
            official_url(a),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let result = child
        .stdout
        .take()
        .ok_or_else(bad)
        .and_then(|stdout| read_archive(a, stdout));
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    if !status.success() {
        return Err(bad());
    }
    result
}
fn ensure_cached(
    parent: &Tree,
    a: Artifact,
    download: impl FnOnce(Artifact) -> io::Result<Vec<u8>>,
    verify: impl Fn() -> io::Result<()>,
) -> io::Result<()> {
    verify()?;
    let path = parent.path.join(CACHE);
    match Pack::open(&path, a) {
        Ok(p) => {
            p.check()?;
            return verify();
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let bytes = download(a)?;
    verify()?;
    let (actual, binary) = extract(&bytes)?;
    if a.name != actual.name {
        return Err(bad());
    }
    publish_binary(parent, a, &binary, verify)
}
/// Only called by the explicit owner action, while Runtime already owns
/// its native state. Downloads are never triggered by environment reports.
pub(crate) fn prepare_for_owner(state: &crate::state::StateRoot) -> Result<serde_json::Value> {
    state.verify()?;
    let cache = Tree::open(&state.path().join("cache"))?;
    let verify = || -> io::Result<()> {
        state.verify().map_err(|_| bad())?;
        if !same(
            &cache.fd.metadata()?,
            &state.owner_setup_cache().map_err(|_| bad())?.metadata()?,
        ) {
            return Err(bad());
        }
        same_tree(&cache)
    };
    let a = current()?;
    ensure_cached(&cache, a, fetch_official, verify).map_err(|_| {
        Error::Project(
            "Official netRo package unavailable or invalid; existing cache not overwritten",
        )
    })?;
    Ok(
        serde_json::json!({"state":"verified-cache","component":"netro","version":VERSION,"arch":a.arch,"installed":false}),
    )
}
pub(crate) fn cli(args: Vec<OsString>) -> Result<()> {
    if args.len() != 2 {
        return Err(Error::Invalid);
    }
    let cache = Path::new(&args[1]);
    if cache.file_name() != Some(OsStr::new("cache")) {
        return Err(Error::Invalid);
    }
    let root = cache.parent().ok_or(Error::Invalid)?;
    let scope = crate::owner::local_scope::LocalScope::load(root)?;
    let tree = Tree::open(root)?;
    let mut locks = Vec::new();
    for name in [".runtime-supervisor.lock", ".owner-state.lock"] {
        let f = openat(&tree.fd, OsStr::new(name), libc::O_RDWR | libc::O_NONBLOCK)?;
        if !regular(&f.metadata()?)
            || f.metadata()?.mode() & 0o077 != 0
            || unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0
        {
            return Err(Error::Project(
                "Stop Runtime before preparing its local netRo cache",
            ));
        }
        locks.push((name, f));
    }
    for (name, f) in &locks {
        if !same(
            &f.metadata()?,
            &openat(
                &tree.fd,
                OsStr::new(name),
                libc::O_RDONLY | libc::O_NONBLOCK,
            )?
            .metadata()?,
        ) {
            return Err(Error::Invalid);
        }
    }
    scope.verify(root)?;
    scope.check_roster(true)?;
    let a = prepare(Path::new(&args[0]), cache)?;
    scope.verify(root)?;
    scope.check_roster(true)?;
    println!(
        "{}",
        serde_json::json!({"state":"verified-cache","component":"netro","version":VERSION,"arch":a.arch,"installed":false})
    );
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_unpinned_archive() {
        assert!(extract(b"untrusted").is_err());
    }
    #[test]
    fn official_archive_fixture() {
        use std::os::unix::fs::DirBuilderExt;
        let Some(dir) = std::env::var_os("RELYRA_NETRO_ARCHIVE_FIXTURE") else {
            return;
        };
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("relyra-netro-test-{}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        struct Clean(PathBuf);
        impl Drop for Clean {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _clean = Clean(root.clone());
        for a in ARTIFACTS {
            let path = Path::new(&dir).join(format!("{}.tar.gz", a.name));
            let parent = Tree::open(&root).unwrap();
            let calls = std::cell::Cell::new(0);
            let archive = fs::read(&path).unwrap();
            assert!(read_archive(a, b"bad".as_slice()).is_err());
            assert!(
                ensure_cached(&parent, a, |_| Ok(b"bad".to_vec()), || same_tree(&parent)).is_err()
            );
            ensure_cached(
                &parent,
                a,
                |requested| {
                    assert_eq!(requested.name, a.name);
                    calls.set(calls.get() + 1);
                    read_archive(a, archive.as_slice())
                },
                || same_tree(&parent),
            )
            .unwrap();
            ensure_cached(
                &parent,
                a,
                |_| panic!("verified cache should not fetch"),
                || same_tree(&parent),
            )
            .unwrap();
            assert_eq!(calls.get(), 1);
            let p = Pack::open(&root.join(CACHE), a).unwrap();
            let mut actual = Vec::new();
            p.file().unwrap().read_to_end(&mut actual).unwrap();
            assert_eq!(digest(&actual), a.sha);
            prepare(&path, &root).unwrap();
        }
        let path = root.join(CACHE);
        fs::hard_link(path.join(ARTIFACTS[0].name), path.join("unexpected")).unwrap();
        assert!(validate_roster(&path).is_err());
    }
}
