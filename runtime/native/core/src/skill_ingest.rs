//! Copy owner-selected package content into a fresh private staging FD.
//! The owner holds source authority; no execution or registry mutation.
use crate::unicode::nfc_casefold;
use std::{
    collections::{HashMap, HashSet},
    ffi::{CStr, CString},
    fs::File,
    io::{Read, Write},
    mem::MaybeUninit,
    os::fd::{AsRawFd, FromRawFd, IntoRawFd},
    sync::OnceLock,
};

const MAX_BYTES: u64 = 512 * 1024 * 1024;
const MAX_ENTRIES: usize = 4096;
const CHUNK: usize = 128 * 1024;
const DIR: libc::c_int = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
const READ: libc::c_int = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;
#[repr(i32)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Error {
    Io = 1,
    Unsafe = 2,
    Hidden = 3,
    Private = 4,
    Duplicate = 5,
    Collision = 6,
    KeyOrDamaged = 7,
    ChangedFile = 8,
    Special = 9,
    ChangedDirectory = 10,
}
type Result<T> = std::result::Result<T, Error>;
impl From<std::io::Error> for Error {
    fn from(_: std::io::Error) -> Self {
        Self::Io
    }
}
fn checked(ok: bool, error: Error) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(error)
    }
}
fn owned(fd: i32) -> Result<File> {
    if fd < 0 {
        Err(Error::Io)
    } else {
        Ok(unsafe { File::from_raw_fd(fd) })
    }
}
fn clone_fd(fd: i32) -> Result<File> {
    owned(unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0) })
}
fn open_at(parent: &File, name: &CStr, flags: i32, mode: libc::mode_t) -> Result<File> {
    owned(unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            flags,
            mode as libc::c_uint,
        )
    })
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Stamp {
    dev: u64,
    ino: u64,
    mode: u32,
    uid: u32,
    size: i64,
    mtime: i64,
    mtime_ns: i64,
    ctime: i64,
    ctime_ns: i64,
    links: u64,
}
impl Stamp {
    #[allow(clippy::unnecessary_cast)] // Darwin/Linux st_* widths.
    fn from_stat(s: libc::stat) -> Self {
        Self {
            dev: s.st_dev as u64,
            ino: s.st_ino as u64,
            mode: s.st_mode as u32,
            uid: s.st_uid as u32,
            size: s.st_size as i64,
            mtime: s.st_mtime as i64,
            mtime_ns: s.st_mtime_nsec as i64,
            ctime: s.st_ctime as i64,
            ctime_ns: s.st_ctime_nsec as i64,
            links: s.st_nlink as u64,
        }
    }
    fn directory(self) -> bool {
        self.mode & 0o170000 == 0o040000
    }
    fn regular(self) -> bool {
        self.mode & 0o170000 == 0o100000 && self.links == 1
    }
    fn identity(self) -> (u64, u64) {
        (self.dev, self.ino)
    }
}
fn stat(fd: &File) -> Result<Stamp> {
    let mut s = MaybeUninit::uninit();
    checked(
        unsafe { libc::fstat(fd.as_raw_fd(), s.as_mut_ptr()) } == 0,
        Error::Io,
    )?;
    Ok(Stamp::from_stat(unsafe { s.assume_init() }))
}
fn stat_at(fd: &File, name: &CStr) -> Result<Stamp> {
    let mut s = MaybeUninit::uninit();
    checked(
        unsafe {
            libc::fstatat(
                fd.as_raw_fd(),
                name.as_ptr(),
                s.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } == 0,
        Error::Io,
    )?;
    Ok(Stamp::from_stat(unsafe { s.assume_init() }))
}
struct Directory(*mut libc::DIR);
impl Drop for Directory {
    fn drop(&mut self) {
        unsafe {
            libc::closedir(self.0);
        }
    }
}
#[cfg(target_os = "macos")]
unsafe fn errno_ptr() -> *mut i32 {
    libc::__error()
}
#[cfg(not(target_os = "macos"))]
unsafe fn errno_ptr() -> *mut i32 {
    libc::__errno_location()
}
fn visit(fd: &File, mut action: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
    let raw = open_at(fd, c".", DIR, 0)?.into_raw_fd();
    let dir = unsafe { libc::fdopendir(raw) };
    if dir.is_null() {
        unsafe {
            libc::close(raw);
        }
        return Err(Error::Io);
    }
    let dir = Directory(dir);
    loop {
        unsafe {
            *errno_ptr() = 0;
        }
        let entry = unsafe { libc::readdir(dir.0) };
        if entry.is_null() {
            checked(unsafe { *errno_ptr() } == 0, Error::Io)?;
            return Ok(());
        }
        let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
        if name != b"." && name != b".." {
            action(name)?;
        }
    }
}
fn other(c: char) -> bool {
    static RANGE: OnceLock<Vec<(u32, u32)>> = OnceLock::new();
    let ranges = RANGE.get_or_init(|| {
        include_str!("../../host/src/skill_path_other.tsv")
            .lines()
            .filter(|s| !s.starts_with('#'))
            .map(|s| {
                let (a, b) = s.split_once('\t').expect("pinned Unicode table");
                (
                    u32::from_str_radix(a, 16).expect("range"),
                    u32::from_str_radix(b, 16).expect("range"),
                )
            })
            .collect()
    });
    let cp = c as u32;
    let at = ranges.partition_point(|(start, _)| *start <= cp);
    at != 0 && cp <= ranges[at - 1].1
}
fn validate_component(s: &str) -> Result<String> {
    checked(
        !s.is_empty()
            && s.len() <= 255
            && !matches!(s, "." | "..")
            && !s.ends_with(['.', ' '])
            && !s.contains(['\\', '/'])
            && !s.chars().any(|c| other(c) || "<>:\"|?*".contains(c)),
        Error::Unsafe,
    )?;
    let fold = nfc_casefold(s);
    let head = fold.split('.').next().unwrap_or("");
    let device = matches!(head, "con" | "prn" | "aux" | "nul")
        || (head.len() == 4
            && (head.starts_with("com") || head.starts_with("lpt"))
            && matches!(head.as_bytes()[3], b'1'..=b'9'));
    checked(!fold.starts_with('.') && !device, Error::Hidden)?;
    const NAMES: &[&str] = &[
        "credentials",
        "credential",
        "secrets",
        "secret",
        "tokens",
        "auth",
        "passwords",
        "id_rsa",
        "id_ed25519",
        "id_ecdsa",
        "id_dsa",
        "authorized_keys",
        "known_hosts",
    ];
    const FILES: &[&str] = &[
        "credentials.json",
        "credentials.yaml",
        "credentials.yml",
        "credentials.toml",
        "creds.json",
        "credential.json",
        "secrets.json",
        "secrets.yaml",
        "secrets.yml",
        "secret.json",
        "tokens.json",
        "token.json",
        "auth.json",
        "service-account.json",
        "service_account.json",
        "passwords.txt",
        "apikey.txt",
        "api-key.txt",
        "htpasswd",
    ];
    const SUFFIX: &[&str] = &[".pem", ".p12", ".pfx", ".key", ".kdbx", ".keystore", ".jks"];
    checked(
        !NAMES.contains(&fold.as_str())
            && !FILES.contains(&fold.as_str())
            && !SUFFIX.iter().any(|s| fold.ends_with(s)),
        Error::Private,
    )?;
    Ok(fold)
}
/// Validate only the recorded main Markdown path; do not access the filesystem.
fn package_path(main: &str) -> Result<()> {
    checked(!main.is_empty() && main.len() <= 1024, Error::Unsafe)?;
    let parts: Vec<_> = main.split('/').collect();
    checked(parts.len() <= 32, Error::Unsafe)?;
    for component in parts {
        validate_component(component)?;
    }
    Ok(())
}
pub(crate) fn bundle_main(main: &str) -> Result<()> {
    package_path(main)?;
    checked(
        crate::unicode::casefold(main).ends_with(".md"),
        Error::Unsafe,
    )
}
fn ignored(prefix: &[String], name: &[u8]) -> bool {
    (prefix.is_empty() && name == b"__MACOSX")
        || prefix.first().is_some_and(|p| p == "__MACOSX")
        || name == b".DS_Store"
        || name.starts_with(b"._")
}
// Literal equivalent of the historical bounded key-marker regex. Tail from
// the previous 128KiB chunk is retained (128 > maximum marker length).
fn key_marker(data: &[u8]) -> bool {
    const BEGIN: &[u8] = b"-----BEGIN ";
    const END: &[u8] = b"PRIVATE KEY-----";
    for (i, b) in data.iter().enumerate() {
        if *b != b'-' || !data[i..].starts_with(BEGIN) {
            continue;
        }
        let rem = &data[i + BEGIN.len()..];
        for n in 0..=80 {
            if rem.get(n..).is_some_and(|s| s.starts_with(END)) {
                return true;
            }
            if !rem
                .get(n)
                .is_some_and(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == b' ')
            {
                break;
            }
        }
    }
    false
}
struct Package {
    nodes: HashMap<Vec<String>, (Vec<String>, bool)>,
    explicit: HashSet<Vec<String>>,
    files: Vec<(String, u64)>,
    seal: HashMap<String, Stamp>,
    bytes: u64,
    max_bytes: u64,
    max_entries: usize,
}
impl Package {
    fn new(max_bytes: u64, max_entries: usize) -> Result<Self> {
        checked(
            max_bytes <= MAX_BYTES && max_entries <= MAX_ENTRIES,
            Error::Unsafe,
        )?;
        Ok(Self {
            nodes: HashMap::new(),
            explicit: HashSet::new(),
            files: vec![],
            seal: HashMap::new(),
            bytes: 0,
            max_bytes,
            max_entries,
        })
    }
    fn member(&mut self, parts: &[String], folds: &[String], dir: bool) -> Result<()> {
        checked(self.explicit.insert(parts.to_vec()), Error::Duplicate)?;
        for i in 1..=parts.len() {
            let kind = i < parts.len() || dir;
            let key = folds[..i].to_vec();
            let value = (parts[..i].to_vec(), kind);
            if let Some(old) = self.nodes.get(&key) {
                checked(old == &value, Error::Collision)?;
            } else {
                self.nodes.insert(key, value);
                checked(self.nodes.len() <= self.max_entries, Error::Unsafe)?;
            }
        }
        Ok(())
    }
    fn copy(
        &mut self,
        input: &mut impl Read,
        mut output: File,
        path: String,
        size: u64,
    ) -> Result<Stamp> {
        checked(size <= self.max_bytes - self.bytes, Error::Unsafe)?;
        let mut count = 0u64;
        let mut buf = vec![0u8; CHUNK + 128];
        let mut tail = 0usize;
        loop {
            let n = match input.read(&mut buf[tail..tail + CHUNK]) {
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                other => other?,
            };
            if n == 0 {
                break;
            }
            count = count.checked_add(n as u64).ok_or(Error::KeyOrDamaged)?;
            checked(
                count <= size && !key_marker(&buf[..tail + n]),
                Error::KeyOrDamaged,
            )?;
            output.write_all(&buf[tail..tail + n])?;
            let next = (tail + n).min(128);
            buf.copy_within(tail + n - next..tail + n, 0);
            tail = next;
        }
        checked(count == size, Error::ChangedFile)?;
        output.sync_all()?;
        self.files.push((path, count));
        self.bytes += count;
        let final_stamp = stat(&output)?;
        checked(
            final_stamp.regular()
                && final_stamp.size == size as i64
                && final_stamp.uid == unsafe { libc::getuid() }
                && final_stamp.mode & 0o077 == 0,
            Error::Unsafe,
        )?;
        Ok(final_stamp)
    }
    fn walk(
        &mut self,
        source: &File,
        stage: &File,
        parts: &mut Vec<String>,
        folds: &mut Vec<String>,
    ) -> Result<()> {
        let before = stat(source)?;
        checked(before.directory(), Error::Unsafe)?;
        visit(source, |name| {
            if ignored(parts, name) {
                return Ok(());
            }
            let s = std::str::from_utf8(name).map_err(|_| Error::Io)?;
            checked(
                parts.len() < 32
                    && parts.iter().map(|p| p.len() + 1).sum::<usize>() + s.len() <= 1024,
                Error::Unsafe,
            )?;
            let fold = validate_component(s)?;
            parts.push(s.into());
            folds.push(fold);
            let path = parts.join("/");
            checked(path.len() <= 1024, Error::Unsafe)?;
            let name = CString::new(name).map_err(|_| Error::Unsafe)?;
            let meta = stat_at(source, &name)?;
            if meta.directory() {
                self.member(parts, folds, true)?;
                checked(
                    unsafe { libc::mkdirat(stage.as_raw_fd(), name.as_ptr(), 0o700) } == 0,
                    Error::Io,
                )?;
                let target = open_at(stage, &name, DIR, 0)?;
                let src = open_at(source, &name, DIR, 0)?;
                checked(meta == stat(&src)?, Error::Unsafe)?;
                self.walk(&src, &target, parts, folds)?;
                checked(meta == stat_at(source, &name)?, Error::Unsafe)?;
                let complete = stat(&target)?;
                checked(
                    complete == stat_at(stage, &name)?
                        && complete.directory()
                        && complete.uid == unsafe { libc::getuid() }
                        && complete.mode & 0o077 == 0,
                    Error::Unsafe,
                )?;
                checked(self.seal.insert(path, complete).is_none(), Error::Duplicate)?;
            } else {
                checked(meta.regular(), Error::Special)?;
                let src = open_at(source, &name, READ, 0)?;
                checked(meta == stat(&src)?, Error::Unsafe)?;
                let size = u64::try_from(meta.size).map_err(|_| Error::Unsafe)?;
                checked(size <= self.max_bytes - self.bytes, Error::Unsafe)?;
                self.member(parts, folds, false)?;
                let target = open_at(
                    stage,
                    &name,
                    libc::O_WRONLY
                        | libc::O_CREAT
                        | libc::O_EXCL
                        | libc::O_NOFOLLOW
                        | libc::O_CLOEXEC,
                    0o600,
                )?;
                let target_id = stat(&target)?.identity();
                let complete = self.copy(&mut &src, target, path.clone(), size)?;
                checked(
                    meta == stat(&src)? && meta == stat_at(source, &name)?,
                    Error::Unsafe,
                )?;
                let dst = stat_at(stage, &name)?;
                checked(
                    complete == dst && dst.identity() == target_id,
                    Error::Unsafe,
                )?;
                checked(self.seal.insert(path, complete).is_none(), Error::Duplicate)?;
            }
            parts.pop();
            folds.pop();
            Ok(())
        })?;
        checked(before == stat(source)?, Error::ChangedDirectory)
    }
    fn receipt(self) -> Vec<u8> {
        let mut raw = Vec::new();
        raw.extend((self.files.len() as u32).to_le_bytes());
        raw.extend(self.bytes.to_le_bytes());
        for (path, size) in self.files {
            raw.extend((path.len() as u16).to_le_bytes());
            raw.extend(path.as_bytes());
            raw.extend(size.to_le_bytes());
        }
        raw
    }
}
fn stage_copy(
    source: &File,
    stage: &File,
    max_bytes: u64,
    max_entries: usize,
) -> Result<(Package, Stamp)> {
    let src = stat(source)?;
    let dst = stat(stage)?;
    checked(
        src.directory()
            && dst.directory()
            && dst.uid == unsafe { libc::getuid() }
            && dst.mode & 0o077 == 0
            && src.identity() != dst.identity(),
        Error::Unsafe,
    )?;
    visit(stage, |_| Err(Error::Unsafe))?;
    let mut package = Package::new(max_bytes, max_entries)?;
    package.walk(source, stage, &mut vec![], &mut vec![])?;
    checked(
        src == stat(source)? && dst.identity() == stat(stage)?.identity(),
        Error::Unsafe,
    )?;
    Ok((package, stat(stage)?))
}
/// The exact reviewed directory scanner for the same-process private owner.
/// No path policy or registry authority is granted by this receipt.
pub struct DirectoryImport {
    pub files: Vec<(String, u64)>,
    pub bytes: u64,
    stage: Stamp,
    seal: HashMap<String, Stamp>,
}
impl DirectoryImport {
    /// Revalidate exact inode/version of every staged entry including its
    /// name, before metadata publication. This does not open a source path
    /// or follow links; stage root ctime can legitimately change on rename.
    pub fn verify_private_stage(&self, stage: &File) -> std::result::Result<(), &'static str> {
        let verify = (|| {
            let current = stat(stage)?;
            checked(
                current.identity() == self.stage.identity()
                    && current.directory()
                    && current.uid == self.stage.uid
                    && current.mode == self.stage.mode,
                Error::Unsafe,
            )?;
            let mut seen = 0;
            verify_stage_tree(stage, "", &self.seal, &mut seen)?;
            checked(seen == self.seal.len(), Error::ChangedFile)
        })();
        verify.map_err(import_error)
    }
}
fn verify_stage_tree(
    dir: &File,
    prefix: &str,
    seal: &HashMap<String, Stamp>,
    seen: &mut usize,
) -> Result<()> {
    let before = stat(dir)?;
    visit(dir, |name| {
        let name_text = std::str::from_utf8(name).map_err(|_| Error::Unsafe)?;
        let path = if prefix.is_empty() {
            name_text.to_owned()
        } else {
            format!("{prefix}/{name_text}")
        };
        let expected = seal.get(&path).ok_or(Error::ChangedFile)?;
        let name = CString::new(name).map_err(|_| Error::Unsafe)?;
        checked(stat_at(dir, &name)? == *expected, Error::ChangedFile)?;
        let fd = open_at(dir, &name, if expected.directory() { DIR } else { READ }, 0)?;
        checked(stat(&fd)? == *expected, Error::ChangedFile)?;
        *seen += 1;
        if expected.directory() {
            verify_stage_tree(&fd, &path, seal, seen)?;
        }
        checked(
            stat(&fd)? == *expected && stat_at(dir, &name)? == *expected,
            Error::ChangedFile,
        )
    })?;
    checked(before == stat(dir)?, Error::ChangedDirectory)
}
/// Streaming stage writer for an independently validated owner-selected archive.
/// Uses the same path, collision, file-count, byte-count and content rules as directories.
pub struct ArchiveStage<'a> {
    stage: &'a File,
    root: Stamp,
    package: Package,
    dirs: HashMap<String, (u64, u64)>,
}
impl<'a> ArchiveStage<'a> {
    pub fn new(stage: &'a File) -> std::result::Result<Self, &'static str> {
        (|| {
            let root = stat(stage)?;
            checked(
                root.directory() && root.uid == unsafe { libc::getuid() } && root.mode & 0o077 == 0,
                Error::Unsafe,
            )?;
            visit(stage, |_| Err(Error::Unsafe))?;
            Ok(Self {
                stage,
                root,
                package: Package::new(MAX_BYTES, MAX_ENTRIES)?,
                dirs: HashMap::new(),
            })
        })()
        .map_err(import_error)
    }
    fn parent(&mut self, parts: &[String]) -> Result<File> {
        let mut dir = self.stage.try_clone()?;
        let mut path = String::new();
        for p in parts {
            if !path.is_empty() {
                path.push('/');
            }
            path.push_str(p);
            let name = CString::new(p.as_bytes()).map_err(|_| Error::Unsafe)?;
            if !self.dirs.contains_key(&path) {
                checked(
                    unsafe { libc::mkdirat(dir.as_raw_fd(), name.as_ptr(), 0o700) } == 0,
                    Error::Io,
                )?;
            }
            let child = open_at(&dir, &name, DIR, 0)?;
            let stamp = stat(&child)?;
            checked(
                stamp.directory()
                    && stamp.uid == self.root.uid
                    && stamp.mode & 0o077 == 0
                    && stamp == stat_at(&dir, &name)?,
                Error::Unsafe,
            )?;
            let expected = self.dirs.entry(path.clone()).or_insert(stamp.identity());
            checked(*expected == stamp.identity(), Error::ChangedDirectory)?;
            dir = child;
        }
        Ok(dir)
    }
    fn member(
        &mut self,
        path: &str,
        directory: bool,
        input: &mut impl Read,
        size: u64,
    ) -> Result<()> {
        package_path(path)?;
        let parts: Vec<_> = path.split('/').map(str::to_owned).collect();
        let folds = parts
            .iter()
            .map(|p| validate_component(p))
            .collect::<Result<Vec<_>>>()?;
        self.package.member(&parts, &folds, directory)?;
        if directory {
            checked(size == 0, Error::Unsafe)?;
            self.parent(&parts)?;
        } else {
            checked(
                size <= self.package.max_bytes - self.package.bytes,
                Error::Unsafe,
            )?;
            let (leaf, parents) = parts.split_last().ok_or(Error::Unsafe)?;
            let dir = self.parent(parents)?;
            let name = CString::new(leaf.as_bytes()).map_err(|_| Error::Unsafe)?;
            let output = open_at(
                &dir,
                &name,
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o600,
            )?;
            let identity = stat(&output)?.identity();
            let stamp = self.package.copy(input, output, path.to_owned(), size)?;
            checked(
                stamp.identity() == identity && stamp == stat_at(&dir, &name)?,
                Error::ChangedFile,
            )?;
            checked(
                self.package.seal.insert(path.to_owned(), stamp).is_none(),
                Error::Duplicate,
            )?;
        }
        Ok(())
    }
    pub fn directory(&mut self, path: &str) -> std::result::Result<(), &'static str> {
        self.member(path, true, &mut std::io::empty(), 0)
            .map_err(import_error)
    }
    pub fn file(
        &mut self,
        path: &str,
        size: u64,
        reader: &mut impl Read,
    ) -> std::result::Result<(), &'static str> {
        self.member(path, false, reader, size).map_err(import_error)
    }
    pub fn finish(mut self) -> std::result::Result<DirectoryImport, &'static str> {
        (|| {
            let root = stat(self.stage)?;
            checked(
                root.identity() == self.root.identity()
                    && root.mode == self.root.mode
                    && root.uid == self.root.uid,
                Error::ChangedDirectory,
            )?;
            seal_archive_dirs(self.stage, "", &self.dirs, &mut self.package.seal)?;
            checked(
                self.package.seal.len() == self.package.nodes.len(),
                Error::ChangedFile,
            )?;
            let result = DirectoryImport {
                files: self.package.files,
                bytes: self.package.bytes,
                stage: root,
                seal: self.package.seal,
            };
            Ok(result)
        })()
        .map_err(import_error)
        .and_then(|result| {
            result.verify_private_stage(self.stage)?;
            Ok(result)
        })
    }
}
fn seal_archive_dirs(
    dir: &File,
    prefix: &str,
    dirs: &HashMap<String, (u64, u64)>,
    seal: &mut HashMap<String, Stamp>,
) -> Result<()> {
    let before = stat(dir)?;
    visit(dir, |name| {
        let name_text = std::str::from_utf8(name).map_err(|_| Error::Unsafe)?;
        let path = if prefix.is_empty() {
            name_text.to_owned()
        } else {
            format!("{prefix}/{name_text}")
        };
        let name = CString::new(name).map_err(|_| Error::Unsafe)?;
        if let Some(expected) = dirs.get(&path) {
            let child = open_at(dir, &name, DIR, 0)?;
            let stamp = stat(&child)?;
            checked(
                stamp.identity() == *expected
                    && stamp.directory()
                    && stamp.uid == before.uid
                    && stamp.mode & 0o077 == 0,
                Error::ChangedDirectory,
            )?;
            seal_archive_dirs(&child, &path, dirs, seal)?;
            checked(
                stamp == stat(&child)? && stamp == stat_at(dir, &name)?,
                Error::ChangedDirectory,
            )?;
            checked(seal.insert(path, stamp).is_none(), Error::Duplicate)
        } else {
            checked(
                seal.get(&path).copied() == Some(stat_at(dir, &name)?),
                Error::ChangedFile,
            )
        }
    })?;
    checked(before == stat(dir)?, Error::ChangedDirectory)
}
pub fn owner_directory_copy(
    source: &File,
    stage: &File,
) -> std::result::Result<DirectoryImport, &'static str> {
    let (package, stage) =
        stage_copy(source, stage, MAX_BYTES, MAX_ENTRIES).map_err(import_error)?;
    Ok(DirectoryImport {
        files: package.files,
        bytes: package.bytes,
        seal: package.seal,
        stage,
    })
}
pub fn owner_main_path(main: &str) -> std::result::Result<(), &'static str> {
    bundle_main(main).map_err(import_error)
}
pub fn owner_package_path(path: &str) -> std::result::Result<(), &'static str> {
    package_path(path).map_err(import_error)
}
pub fn other_category(c: char) -> bool {
    other(c)
}
fn import_error(e: Error) -> &'static str {
    match e {
        Error::Io => "Не удалось прочитать пакет навыка; импорт отменён.",
        Error::Unsafe => "Небезопасный или слишком большой пакет навыка.",
        Error::Hidden => "Скрытый или зарезервированный файл в пакете навыка.",
        Error::Private => "Пакет содержит приватный файл; импорт отменён.",
        Error::Duplicate => "Повторяющийся путь в пакете навыка.",
        Error::Collision => "Конфликт имён файлов в пакете навыка.",
        Error::KeyOrDamaged => "Пакет содержит приватный ключ или повреждённый файл.",
        Error::ChangedFile => "Файл пакета изменился во время импорта.",
        Error::Special => "Символическая, жёсткая ссылка или специальный файл в пакете.",
        Error::ChangedDirectory => "Каталог пакета изменился во время импорта.",
    }
}
pub struct Receipt(Vec<u8>);
/// Copy an explicitly owner-selected directory into the existing private
/// stage. Both passed FDs remain caller-owned; the operation is synchronous.
/// # Safety
/// FDs must remain owned/open throughout the call and out valid writable.
#[no_mangle]
pub unsafe extern "C" fn lyra_skill_ingest_directory(
    source: i32,
    stage: i32,
    max_bytes: u64,
    max_entries: usize,
    out: *mut *mut Receipt,
) -> i32 {
    if out.is_null() {
        return Error::Unsafe as i32;
    }
    *out = std::ptr::null_mut();
    let result = (|| {
        let src = clone_fd(source)?;
        let dst = clone_fd(stage)?;
        stage_copy(&src, &dst, max_bytes, max_entries).map(|(p, _)| p.receipt())
    })();
    match result {
        Ok(raw) => {
            *out = Box::into_raw(Box::new(Receipt(raw)));
            0
        }
        Err(e) => e as i32,
    }
}
/// # Safety
/// Receipt must be the live handle returned by a successful copy.
#[no_mangle]
pub unsafe extern "C" fn lyra_skill_ingest_data(
    receipt: *const Receipt,
    len: *mut usize,
) -> *const u8 {
    if receipt.is_null() || len.is_null() {
        return std::ptr::null();
    }
    let r = &*receipt;
    *len = r.0.len();
    r.0.as_ptr()
}
/// # Safety
/// Receipt must be live and exclusively owned, or null.
#[no_mangle]
pub unsafe extern "C" fn lyra_skill_ingest_drop(receipt: *mut Receipt) {
    if !receipt.is_null() {
        drop(Box::from_raw(receipt));
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_path_and_marker_policy() {
        assert_eq!(validate_component("CrEdEnTiAlS.JSON"), Err(Error::Private));
        assert_eq!(validate_component("Com1.txt"), Err(Error::Hidden));
        assert_eq!(validate_component("bad\u{ad}name"), Err(Error::Unsafe));
        assert_eq!(validate_component("Straße").unwrap(), "strasse");
        assert!(key_marker(b"-----BEGIN PRIVATE KEY-----"));
        assert!(key_marker(b"-----BEGIN PKCS8 PRIVATE KEY-----"));
        assert!(key_marker(b"-----BEGIN 123 PRIVATE KEY-----"));
        assert!(key_marker(
            b"prefix-----BEGIN OPENSSH PRIVATE KEY-----\nsuffix"
        ));
        assert!(!key_marker(b"-----BEGIN lowercase PRIVATE KEY-----"));
        assert!(key_marker(
            format!("-----BEGIN {}PRIVATE KEY-----", "A".repeat(80)).as_bytes()
        ));
        assert!(!key_marker(
            format!("-----BEGIN {}PRIVATE KEY-----", "A".repeat(81)).as_bytes()
        ));
    }
    #[test]
    fn canonical_collision_and_quota() {
        let mut p = Package::new(32, 3).unwrap();
        p.member(&["Assets".into()], &["assets".into()], true)
            .unwrap();
        assert_eq!(
            p.member(&["assets".into()], &["assets".into()], true),
            Err(Error::Collision)
        );
        let mut p = Package::new(32, 3).unwrap();
        p.member(&["é".into()], &["é".into()], false).unwrap();
        assert_eq!(
            p.member(&["e\u{301}".into()], &["é".into()], false),
            Err(Error::Collision)
        );
        assert!(Package::new(MAX_BYTES + 1, 1).is_err());
    }
}
