//! Pin independently reviewed executable and complete private shim/module
//! tree. No guest paths, discovery, dependency installation or code copy here.
//! Same-owner concurrent malicious code modification is not OS containment;
//! admitted source must already be private and excluded from guest mounts.
use crate::error::{Error, Result};
use sha2::{Digest, Sha256};
use std::{
    ffi::{CStr, CString},
    fs::{self, File, Metadata, OpenOptions},
    io::Read,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};
const DENY: Error = Error::Project("Reviewed Paseo SDK artifact unavailable or changed");
const MAX_ENTRIES: usize = 8192;
const MAX_FILE: u64 = 32 * 1024 * 1024;
const MAX_TREE: u64 = 128 * 1024 * 1024;
const MAX_NODE: u64 = 256 * 1024 * 1024;
pub(super) const SHIM: &str = "observation.mjs";
const DIR: i32 = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
const RD: i32 = libc::O_RDONLY | libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_CLOEXEC;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Stamp {
    dev: u64,
    ino: u64,
    mode: u32,
    uid: u32,
    gid: u32,
    nlink: u64,
    size: u64,
    mtime: i64,
    mtime_ns: i64,
    ctime: i64,
    ctime_ns: i64,
}
fn stamp(m: &Metadata) -> Stamp {
    Stamp {
        dev: m.dev(),
        ino: m.ino(),
        mode: m.mode(),
        uid: m.uid(),
        gid: m.gid(),
        nlink: m.nlink(),
        size: m.len(),
        mtime: m.mtime(),
        mtime_ns: m.mtime_nsec(),
        ctime: m.ctime(),
        ctime_ns: m.ctime_nsec(),
    }
}
fn private(m: &Metadata, dir: bool) -> bool {
    m.uid() == unsafe { libc::geteuid() }
        && m.mode() & 0o7077 == 0
        && if dir {
            m.is_dir() && m.mode() & 0o700 == 0o700
        } else {
            m.is_file() && m.nlink() == 1 && m.mode() & 0o400 != 0
        }
}
fn executable(m: &Metadata) -> bool {
    m.is_file()
        && (m.uid() == 0 || m.uid() == unsafe { libc::geteuid() })
        && m.nlink() == 1
        && m.mode() & 0o7022 == 0
        && m.mode() & 0o100 != 0
        && m.len() > 0
        && m.len() <= MAX_NODE
}
fn safe_name(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && s.len() <= 255
        && !s
            .bytes()
            .any(|b| b < 32 || b == 127 || matches!(b, b'/' | b'\\'))
}
fn file(fd: i32) -> Result<File> {
    if fd < 0 {
        Err(DENY)
    } else {
        Ok(unsafe { File::from_raw_fd(fd) })
    }
}
fn open_at(parent: &File, name: &CStr, flags: i32) -> Result<File> {
    file(unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags) })
}
fn same_at(parent: &File, name: &CStr, m: &Metadata) -> Result<()> {
    let mut st = std::mem::MaybeUninit::uninit();
    if unsafe {
        libc::fstatat(
            parent.as_raw_fd(),
            name.as_ptr(),
            st.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } < 0
    {
        return Err(DENY);
    }
    let st = unsafe { st.assume_init() };
    #[allow(clippy::unnecessary_cast)]
    if st.st_dev as u64 != m.dev()
        || st.st_ino as u64 != m.ino()
        || st.st_mode as u32 != m.mode()
        || st.st_uid != m.uid()
        || st.st_gid != m.gid()
        || st.st_nlink as u64 != m.nlink()
        || st.st_size as u64 != m.len()
    {
        return Err(DENY);
    }
    Ok(())
}
fn digest_file(f: &mut File, max: u64) -> Result<[u8; 32]> {
    let before = stamp(&f.metadata()?);
    if before.size > max {
        return Err(DENY);
    }
    let mut h = Sha256::new();
    let mut b = [0_u8; 65536];
    let mut len = 0_u64;
    loop {
        let n = f.read(&mut b)?;
        if n == 0 {
            break;
        }
        len = len.checked_add(n as u64).ok_or(DENY)?;
        if len > max || len > before.size {
            return Err(DENY);
        }
        h.update(&b[..n]);
    }
    if len != before.size || stamp(&f.metadata()?) != before {
        return Err(DENY);
    }
    Ok(h.finalize().into())
}
fn canonical_file(path: &Path, flags: i32) -> Result<File> {
    if !path.is_absolute() || path.canonicalize().map_err(|_| DENY)? != path {
        return Err(DENY);
    }
    let fd = OpenOptions::new()
        .read(true)
        .custom_flags(flags)
        .open(path)?;
    if stamp(&fd.metadata()?) != stamp(&fs::symlink_metadata(path)?) {
        return Err(DENY);
    }
    Ok(fd)
}
fn names(dir: &File) -> Result<Vec<String>> {
    let fd = unsafe { libc::openat(dir.as_raw_fd(), c".".as_ptr(), DIR) };
    if fd < 0 {
        return Err(DENY);
    }
    let ptr = unsafe { libc::fdopendir(fd) };
    if ptr.is_null() {
        unsafe { libc::close(fd) };
        return Err(DENY);
    }
    struct Iter(*mut libc::DIR);
    impl Drop for Iter {
        fn drop(&mut self) {
            unsafe {
                libc::closedir(self.0);
            }
        }
    }
    let iter = Iter(ptr);
    let mut result = Vec::new();
    loop {
        #[cfg(target_os = "macos")]
        unsafe {
            *libc::__error() = 0;
        }
        #[cfg(not(target_os = "macos"))]
        unsafe {
            *libc::__errno_location() = 0;
        }
        let entry = unsafe { libc::readdir(iter.0) };
        if entry.is_null() {
            #[cfg(target_os = "macos")]
            let errno = unsafe { *libc::__error() };
            #[cfg(not(target_os = "macos"))]
            let errno = unsafe { *libc::__errno_location() };
            if errno != 0 {
                return Err(DENY);
            }
            break;
        }
        let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }
            .to_str()
            .map_err(|_| DENY)?;
        if matches!(name, "." | "..") {
            continue;
        }
        if !safe_name(name) || result.len() >= MAX_ENTRIES {
            return Err(DENY);
        }
        result.push(name.to_owned());
    }
    result.sort_unstable();
    if result.windows(2).any(|w| w[0] == w[1]) {
        return Err(DENY);
    }
    Ok(result)
}
#[derive(Debug, Eq, PartialEq)]
struct Entry {
    path: String,
    dir: bool,
    stamp: Stamp,
    digest: [u8; 32],
}
fn scan(
    parent: &File,
    prefix: &str,
    entries: &mut Vec<Entry>,
    bytes: &mut u64,
    depth: usize,
) -> Result<()> {
    let before = parent.metadata()?;
    if !private(&before, true) || depth > 32 || entries.len() >= MAX_ENTRIES {
        return Err(DENY);
    }
    entries.push(Entry {
        path: prefix.into(),
        dir: true,
        stamp: stamp(&before),
        digest: [0; 32],
    });
    for component in names(parent)? {
        let path = if prefix.is_empty() {
            component.clone()
        } else {
            format!("{prefix}/{component}")
        };
        if path.len() > 4096 || entries.len() >= MAX_ENTRIES {
            return Err(DENY);
        }
        let name = CString::new(component).map_err(|_| DENY)?;
        // O_NONBLOCK and no-follow avoid opening an untrusted FIFO/symlink;
        // no data is read until regular private file type is confirmed.
        let mut st = std::mem::MaybeUninit::uninit();
        if unsafe {
            libc::fstatat(
                parent.as_raw_fd(),
                name.as_ptr(),
                st.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } < 0
        {
            return Err(DENY);
        }
        let st = unsafe { st.assume_init() };
        #[allow(clippy::unnecessary_cast)]
        let kind = st.st_mode as u32 & 0o170000;
        if kind == 0o040000 {
            let fd = open_at(parent, &name, DIR)?;
            let m = fd.metadata()?;
            same_at(parent, &name, &m)?;
            scan(&fd, &path, entries, bytes, depth + 1)?;
            same_at(parent, &name, &fd.metadata()?)?;
        } else if kind == 0o100000 {
            let mut fd = open_at(parent, &name, RD)?;
            let m = fd.metadata()?;
            if !private(&m, false) || m.len() > MAX_FILE {
                return Err(DENY);
            }
            same_at(parent, &name, &m)?;
            *bytes = bytes.checked_add(m.len()).ok_or(DENY)?;
            if *bytes > MAX_TREE {
                return Err(DENY);
            }
            let digest = digest_file(&mut fd, MAX_FILE)?;
            if stamp(&fd.metadata()?) != stamp(&m) {
                return Err(DENY);
            }
            same_at(parent, &name, &m)?;
            entries.push(Entry {
                path,
                dir: false,
                stamp: stamp(&m),
                digest,
            });
        } else {
            return Err(DENY);
        }
    }
    if stamp(&parent.metadata()?) != stamp(&before) {
        return Err(DENY);
    }
    Ok(())
}
fn tree(root: &File) -> Result<Vec<Entry>> {
    let mut result = Vec::new();
    scan(root, "", &mut result, &mut 0, 0)?;
    result.sort_by(|a, b| a.path.cmp(&b.path));
    if !result
        .iter()
        .any(|e| e.path == SHIM && !e.dir && e.stamp.size > 0)
    {
        return Err(DENY);
    }
    Ok(result)
}
fn isolated_resolution(root: &Path) -> Result<()> {
    // Node's ordinary package resolver cannot fall back to any ancestor's
    // node_modules outside the exact approved tree. Global paths are also
    // disabled in argv, and NODE_PATH/NODE_OPTIONS are absent from env.
    for p in root.ancestors().skip(1) {
        match fs::symlink_metadata(p.join("node_modules")) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            _ => return Err(DENY),
        }
    }
    Ok(())
}
fn sdk_metadata(root: &File, entries: &[Entry]) -> Result<()> {
    if !entries.iter().any(|e| {
        e.path == "node_modules/@getpaseo/client/dist/index.js" && !e.dir && e.stamp.size > 0
    }) {
        return Err(DENY);
    }
    let mut parent = root.try_clone()?;
    for name in [c"node_modules", c"@getpaseo", c"client"] {
        parent = open_at(&parent, name, DIR)?;
        if !private(&parent.metadata()?, true) {
            return Err(DENY);
        }
    }
    let fd = open_at(&parent, c"package.json", RD)?;
    let m = fd.metadata()?;
    if !private(&m, false) || m.len() > 65536 {
        return Err(DENY);
    }
    let mut raw = Vec::new();
    fd.take(65537).read_to_end(&mut raw)?;
    if raw.len() as u64 != m.len() {
        return Err(DENY);
    }
    let v = crate::strict_json::parse(&raw).map_err(|_| DENY)?;
    if v["name"] != "@getpaseo/client" || v["version"] != "0.22.3" || v["type"] != "module" {
        return Err(DENY);
    }
    Ok(())
}
fn tree_digest(entries: &[Entry]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"lyra-reviewed-paseo-observation-v1\0");
    for e in entries {
        h.update((e.path.len() as u64).to_le_bytes());
        h.update(e.path.as_bytes());
        h.update([u8::from(e.dir)]);
        h.update((e.stamp.mode & 0o777).to_le_bytes());
        if !e.dir {
            h.update(e.stamp.size.to_le_bytes());
            h.update(e.digest);
        }
    }
    h.finalize().into()
}
/// Values originate only in a separate trusted artifact review, never from
/// a guest, SDK receipt or self-approving manifest adjacent to the code.
#[derive(Clone, Copy)]
pub(crate) struct ReviewedDigests {
    pub(crate) executable: [u8; 32],
    pub(crate) complete_tree: [u8; 32],
}
pub(crate) struct ReviewedSdk {
    node: PathBuf,
    node_file: File,
    node_stamp: Stamp,
    root: PathBuf,
    root_file: File,
    entries: Vec<Entry>,
    review: ReviewedDigests,
}
impl ReviewedSdk {
    pub(crate) fn admit(node: &Path, root: &Path, review: ReviewedDigests) -> Result<Self> {
        if node.file_name().and_then(|n| n.to_str()) != Some("node") {
            return Err(DENY);
        }
        isolated_resolution(root)?;
        let mut node_file = canonical_file(node, RD)?;
        let m = node_file.metadata()?;
        if !executable(&m) || digest_file(&mut node_file, MAX_NODE)? != review.executable {
            return Err(DENY);
        }
        if node.starts_with(root) {
            return Err(DENY);
        }
        let root_file = canonical_file(root, DIR)?;
        let entries = tree(&root_file)?;
        sdk_metadata(&root_file, &entries)?;
        if tree_digest(&entries) != review.complete_tree {
            return Err(DENY);
        }
        let result = Self {
            node: node.to_owned(),
            node_file,
            node_stamp: stamp(&m),
            root: root.to_owned(),
            root_file,
            entries,
            review,
        };
        result.verify()?;
        Ok(result)
    }
    pub(super) fn verify(&self) -> Result<()> {
        isolated_resolution(&self.root)?;
        if stamp(&self.node_file.metadata()?) != self.node_stamp {
            return Err(DENY);
        }
        let mut live = canonical_file(&self.node, RD)?;
        let m = live.metadata()?;
        if stamp(&m) != self.node_stamp
            || !executable(&m)
            || digest_file(&mut live, MAX_NODE)? != self.review.executable
        {
            return Err(DENY);
        }
        let live_root = canonical_file(&self.root, DIR)?;
        if stamp(&live_root.metadata()?) != stamp(&self.root_file.metadata()?) {
            return Err(DENY);
        }
        let entries = tree(&self.root_file)?;
        sdk_metadata(&self.root_file, &entries)?;
        if entries != self.entries
            || tree_digest(&entries) != self.review.complete_tree
            || stamp(&canonical_file(&self.root, DIR)?.metadata()?)
                != stamp(&self.root_file.metadata()?)
        {
            return Err(DENY);
        }
        Ok(())
    }
    pub(super) fn node(&self) -> &Path {
        &self.node
    }
    pub(super) fn root(&self) -> &Path {
        &self.root
    }
    pub(super) fn shim(&self) -> PathBuf {
        self.root.join(SHIM)
    }
}
#[cfg(test)]
pub(super) fn reviewed_fixture(node: &Path, root: &Path) -> Result<ReviewedDigests> {
    // Test fixture is constructed from known fixed local code before any
    // simulated tamper. No production trust-on-first-use entrypoint exists.
    let mut f = canonical_file(node, RD)?;
    let executable = digest_file(&mut f, MAX_NODE)?;
    let root = canonical_file(root, DIR)?;
    let complete_tree = tree_digest(&tree(&root)?);
    Ok(ReviewedDigests {
        executable,
        complete_tree,
    })
}
