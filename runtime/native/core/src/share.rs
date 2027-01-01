//! Approved host filesystem: pinned directory descriptors, frozen ignore
//! rules, file identities and optimistic atomic commits. All path decisions
//! precede data opens. Unicode matching, private filters and ignored-file
//! checks use the same pinned native view for each approved root.
use crate::{atomic::Stage, open_file::OpenFile};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    ffi::{c_char, CStr, CString, OsStr, OsString},
    fs::{self, File},
    io::{self, Read, Write},
    mem::MaybeUninit,
    os::{
        fd::{AsRawFd, FromRawFd, IntoRawFd},
        unix::ffi::{OsStrExt, OsStringExt},
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    slice,
    sync::{Arc, Mutex, MutexGuard},
    thread,
    time::{Duration, Instant},
};

use crate::file_service_mutation::{
    self, ApprovedView, EntryStamp, FileVersion, LeafOp, PrepareRename, RenamePlan,
};
type Result<T> = std::result::Result<T, Error>;
#[derive(Debug)]
enum Error {
    Io(io::Error),
    Invalid(String),
}
impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
fn invalid(message: impl Into<String>) -> Error {
    Error::Invalid(message.into())
}
fn err(code: i32) -> Error {
    io::Error::from_raw_os_error(code).into()
}

thread_local! { static LAST_ERROR: RefCell<String> = const { RefCell::new(String::new()) }; }
fn status(error: Error) -> i32 {
    let (code, message) = match error {
        Error::Io(e) => (e.raw_os_error().unwrap_or(libc::EIO), e.to_string()),
        Error::Invalid(s) => (-1, s),
    };
    LAST_ERROR.with(|slot| *slot.borrow_mut() = message);
    code
}
fn code(result: Result<()>) -> i32 {
    result.map_or_else(status, |()| 0)
}
#[no_mangle]
pub extern "C" fn lyra_share_error(out: &mut *const u8) -> usize {
    LAST_ERROR.with(|slot| {
        let value = slot.borrow();
        *out = value.as_ptr();
        value.len()
    })
}

fn cstring(raw: &[u8]) -> Result<CString> {
    CString::new(raw).map_err(|_| err(libc::EINVAL))
}
fn component(raw: &[u8]) -> Result<CString> {
    if raw.is_empty() || raw == b"." || raw == b".." || raw.contains(&b'/') {
        return Err(err(libc::EINVAL));
    }
    cstring(raw)
}
fn split(path: &[u8]) -> (&[u8], &[u8]) {
    path.iter()
        .rposition(|&b| b == b'/')
        .map_or((b"", path), |i| (&path[..i], &path[i + 1..]))
}
fn join(parent: &[u8], child: &[u8]) -> Vec<u8> {
    if parent.is_empty() {
        return child.to_vec();
    }
    [parent, b"/", child].concat()
}
fn directory_form(path: &[u8], folder: bool) -> Vec<u8> {
    if folder {
        [path, b"/"].concat()
    } else {
        path.to_vec()
    }
}
fn file(fd: i32) -> Result<File> {
    if fd < 0 {
        Err(io::Error::last_os_error().into())
    } else {
        Ok(unsafe { File::from_raw_fd(fd) })
    }
}
fn checked(result: i32) -> Result<()> {
    if result < 0 {
        Err(io::Error::last_os_error().into())
    } else {
        Ok(())
    }
}
const DIR_FLAGS: i32 = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_DIRECTORY | libc::O_CLOEXEC;
const READ_FLAGS: i32 = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;

#[repr(C)]
#[derive(Default, Debug, Clone, Copy)]
pub struct Meta {
    dev: u64,
    ino: u64,
    size: u64,
    mtime: i64,
    mtime_ns: i64,
    ctime: i64,
    ctime_ns: i64,
    nlink: u64,
    mode: u32,
}
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Version {
    dev: u64,
    ino: u64,
    size: u64,
    mtime: i64,
    mtime_ns: i64,
    ctime: i64,
    ctime_ns: i64,
    mode: u32,
}
impl Meta {
    // dev_t on Darwin is signed, Python exposes the same unsigned device id
    // through stat; ordinary Darwin device numbers are below i32::MAX.
    #[allow(clippy::unnecessary_cast)]
    fn from_stat(st: libc::stat) -> Self {
        Self {
            dev: st.st_dev as u64,
            ino: st.st_ino as u64,
            size: st.st_size.max(0) as u64,
            mtime: st.st_mtime as i64,
            mtime_ns: st.st_mtime_nsec as i64,
            ctime: st.st_ctime as i64,
            ctime_ns: st.st_ctime_nsec as i64,
            nlink: st.st_nlink as u64,
            mode: st.st_mode as u32,
        }
    }
    fn folder(self) -> bool {
        self.mode & 0o170000 == 0o040000
    }
    fn version(self) -> Option<Version> {
        (self.mode & 0o170000 == 0o100000 && self.nlink == 1).then_some(Version {
            dev: self.dev,
            ino: self.ino,
            size: self.size,
            mtime: self.mtime,
            mtime_ns: self.mtime_ns,
            ctime: self.ctime,
            ctime_ns: self.ctime_ns,
            mode: self.mode & 0o7777,
        })
    }
    fn supported(self) -> bool {
        self.folder() || self.version().is_some()
    }
}
fn fstat(fd: &File) -> Result<Meta> {
    let mut st = MaybeUninit::uninit();
    checked(unsafe { libc::fstat(fd.as_raw_fd(), st.as_mut_ptr()) })?;
    Ok(Meta::from_stat(unsafe { st.assume_init() }))
}
fn stat_at(fd: i32, name: &CStr) -> Result<Meta> {
    let mut st = MaybeUninit::uninit();
    checked(unsafe {
        libc::fstatat(
            fd,
            name.as_ptr(),
            st.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    })?;
    Ok(Meta::from_stat(unsafe { st.assume_init() }))
}
fn missing(e: &Error) -> bool {
    matches!(e,Error::Io(e) if e.kind()==io::ErrorKind::NotFound)
}

struct RootGuard {
    root: PathBuf,
    identity: (u64, u64),
}
impl RootGuard {
    fn open(&self) -> Result<File> {
        // Re-open this exact approved name on every operation. A replacement
        // is not silently adopted and the root is never followed via symlink.
        if fs::canonicalize(&self.root)? != self.root {
            return Err(invalid("Папка проекта заменена"));
        }
        let root = cstring(self.root.as_os_str().as_bytes())?;
        let fd = file(unsafe { libc::open(root.as_ptr(), DIR_FLAGS) })?;
        let st = fstat(&fd)?;
        if (st.dev, st.ino) != self.identity {
            return Err(invalid("Папка проекта заменена"));
        }
        Ok(fd)
    }
    fn directory(&self, rel: &[u8]) -> Result<File> {
        let mut fd = self.open()?;
        if !rel.is_empty() {
            for part in rel.split(|&b| b == b'/') {
                let part = component(part)?;
                fd = file(unsafe { libc::openat(fd.as_raw_fd(), part.as_ptr(), DIR_FLAGS) })?;
            }
        }
        Ok(fd)
    }
}

struct DirectoryStream(*mut libc::DIR);
impl Drop for DirectoryStream {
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
fn visit_names(fd: &File, mut visit: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
    // fdopendir takes ownership; open a distinct stream at "." so directory
    // offsets are not shared with any caller.
    let duplicate = file(unsafe { libc::openat(fd.as_raw_fd(), c".".as_ptr(), DIR_FLAGS) })?;
    let raw = duplicate.into_raw_fd();
    let dir = unsafe { libc::fdopendir(raw) };
    if dir.is_null() {
        let error = io::Error::last_os_error();
        unsafe {
            libc::close(raw);
        }
        return Err(error.into());
    }
    let stream = DirectoryStream(dir);
    loop {
        unsafe {
            *errno_ptr() = 0;
        }
        let item = unsafe { libc::readdir(stream.0) };
        if item.is_null() {
            if unsafe { *errno_ptr() } != 0 {
                return Err(io::Error::last_os_error().into());
            }
            break;
        }
        let name = unsafe { CStr::from_ptr((*item).d_name.as_ptr()) }.to_bytes();
        if name != b"." && name != b".." {
            visit(name)?;
        }
    }
    Ok(())
}
fn list_names(fd: &File) -> Result<Vec<Vec<u8>>> {
    let mut names = Vec::new();
    visit_names(fd, |name| {
        names.push(name.to_vec());
        Ok(())
    })?;
    Ok(names)
}

// The same pinned Unicode normalization and exclusion predicate are native.
fn excluded_normalized(name: &[u8], private: bool) -> bool {
    if matches!(name, b".git" | b".lyraignore") || name.starts_with(b".lyra-tmp-") {
        return true;
    }
    private
        && (matches!(
            name,
            b".ds_store"
                | b".env"
                | b".ssh"
                | b".aws"
                | b".gnupg"
                | b".kube"
                | b".config"
                | b".netrc"
                | b".npmrc"
                | b".pypirc"
                | b"id_rsa"
                | b"id_ed25519"
                | b"id_ecdsa"
                | b".git-credentials"
                | b".docker"
        ) || name.starts_with(b".env.")
            || name.starts_with(b"._")
            || [b".pem".as_slice(), b".p12", b".pfx", b".key"]
                .iter()
                .any(|suffix| name.ends_with(suffix)))
}
#[no_mangle]
pub unsafe extern "C" fn lyra_share_excluded(name: *const u8, len: usize, private: u8) -> u8 {
    if name.is_null() || len > 1024 * 1024 {
        return 1;
    }
    // ABI14 takes RAW filesystem bytes (including surrogateescape), not
    // names previously normalized by a Python adapter.
    u8::from(excluded(slice::from_raw_parts(name, len), private != 0))
}
fn excluded(name: &[u8], private: bool) -> bool {
    if name.is_ascii() && !name.iter().any(u8::is_ascii_uppercase) {
        return excluded_normalized(name, private);
    }
    excluded_normalized(&crate::unicode::nfc_casefold_bytes(name), private)
}

struct TempRoot(PathBuf);
impl TempRoot {
    fn new(base: &Path) -> Result<Self> {
        let mut pattern =
            cstring(base.join("lyra-rules-XXXXXX").as_os_str().as_bytes())?.into_bytes_with_nul();
        if unsafe { libc::mkdtemp(pattern.as_mut_ptr().cast()) }.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        pattern.pop();
        Ok(Self(PathBuf::from(OsString::from_vec(pattern))))
    }
}
impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

type ScanEntry = (Vec<u8>, Vec<u8>, bool);

struct Layer {
    name: &'static CStr,
    tree: PathBuf,
    active: bool,
}
struct Rules {
    // Drop removes only this mkdtemp-created private directory.
    temp: TempRoot,
    meta: PathBuf,
    layers: Vec<Layer>,
    known: HashMap<Vec<u8>, bool>,
    frozen: bool,
    private: bool,
    git: OsString,
    path: OsString,
    checks: u64,
}

fn git_check(
    git: &OsStr,
    path: &OsStr,
    meta: &Path,
    tree: &Path,
    input: &[u8],
) -> Result<HashSet<Vec<u8>>> {
    let mut gitdir = OsString::from("--git-dir=");
    gitdir.push(meta);
    let mut child = Command::new(git)
        .arg(gitdir)
        .args([
            "--work-tree=.",
            "-c",
            "core.excludesFile=/dev/null",
            "-c",
            "core.ignorecase=true",
            "check-ignore",
            "--no-index",
            "--stdin",
            "-z",
        ])
        .current_dir(tree)
        .env_clear()
        .env("PATH", path)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("HOME", meta)
        .env("XDG_CONFIG_HOME", meta)
        .env("TMPDIR", meta)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("LC_ALL", "C")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let result = thread::scope(|scope| {
        let writer = scope.spawn(move || stdin.write_all(input));
        let out = scope.spawn(move || {
            // Expected stdout contains only a subset of the submitted paths.
            let mut data = Vec::new();
            stdout
                .by_ref()
                .take(input.len() as u64 + 1)
                .read_to_end(&mut data)?;
            // Drain any unexpected extra bytes, so a failed check cannot stall.
            io::copy(&mut stdout, &mut io::sink())?;
            Ok::<_, io::Error>(data)
        });
        let errors = scope.spawn(move || {
            let mut data = Vec::new();
            stderr.by_ref().take(65536).read_to_end(&mut data)?;
            io::copy(&mut stderr, &mut io::sink())?;
            Ok::<_, io::Error>(data)
        });
        let deadline = Instant::now() + Duration::from_secs(30);
        let exit = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Ok(status),
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(1)),
                Ok(None) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break Err(io::Error::from_raw_os_error(libc::ETIMEDOUT));
                }
                Err(error) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break Err(error);
                }
            }
        };
        let written = writer.join().map_err(|_| invalid("Git stdin failed"))?;
        let output = out.join().map_err(|_| invalid("Git stdout failed"))??;
        let errors = errors.join().map_err(|_| invalid("Git stderr failed"))??;
        let exit = exit?;
        if !matches!(exit.code(), Some(0 | 1)) || !errors.is_empty() || output.len() > input.len() {
            let reason = String::from_utf8_lossy(&errors);
            let reason: String = reason.trim().chars().take(300).collect();
            return Err(invalid(format!(
                "Git не смог проверить правила подключения ({:?}) {reason}",
                exit.code()
            )));
        }
        if let Err(error) = written {
            if error.kind() != io::ErrorKind::BrokenPipe {
                return Err(error.into());
            }
        }
        Ok(output
            .split(|&b| b == 0)
            .filter(|p| !p.is_empty())
            .map(<[u8]>::to_vec)
            .collect())
    });
    result
}

impl Rules {
    fn new(base: &Path, flags: u8, git: OsString, path: OsString) -> Result<Self> {
        let temp = TempRoot::new(base)?;
        let meta = temp.0.join("metadata");
        fs::create_dir_all(meta.join("objects"))?;
        fs::create_dir(meta.join("refs"))?;
        fs::write(meta.join("HEAD"), b"ref: refs/heads/main\n")?;
        let mut layers = Vec::new();
        for (flag, name) in [(1, c".gitignore"), (2, c".lyraignore")] {
            if flags & flag != 0 {
                let tree = temp.0.join(OsStr::from_bytes(&name.to_bytes()[1..]));
                fs::create_dir(&tree)?;
                layers.push(Layer {
                    name,
                    tree,
                    active: false,
                });
            }
        }
        Ok(Self {
            temp,
            meta,
            layers,
            known: HashMap::new(),
            frozen: false,
            private: flags & 4 != 0,
            git,
            path,
            checks: 0,
        })
    }
    fn load(
        &mut self,
        fd: &File,
        rel: &[u8],
        mut budget: Option<&mut project_preview::Limits>,
    ) -> Result<()> {
        if self.frozen {
            return Ok(());
        }
        for layer in &mut self.layers {
            if let Some(limit) = budget.as_deref_mut() {
                limit.time()?;
            }
            let before = match stat_at(fd.as_raw_fd(), layer.name) {
                Ok(st) => st
                    .version()
                    .ok_or_else(|| invalid("Файл правил должен быть обычным файлом"))?,
                Err(e) if missing(&e) => continue,
                Err(e) => return Err(e),
            };
            if let Some(limit) = budget.as_deref_mut() {
                // The old unbounded path retains exact prior behavior.
                if before.size > 1024 * 1024 {
                    return Err(invalid("Некорректный файл правил подключения"));
                }
                limit.rule(before.size)?;
            }
            let mut rule =
                file(unsafe { libc::openat(fd.as_raw_fd(), layer.name.as_ptr(), READ_FLAGS) })?;
            if fstat(&rule)?.version() != Some(before) {
                return Err(err(libc::EBUSY));
            }
            let mut data = Vec::new();
            Read::by_ref(&mut rule)
                .take(1024 * 1024 + 1)
                .read_to_end(&mut data)?;
            if fstat(&rule)?.version() != Some(before) {
                return Err(err(libc::EBUSY));
            }
            if data.len() > 1024 * 1024 || data.contains(&0) {
                return Err(invalid("Некорректный файл правил подключения"));
            }
            if let Some(limit) = budget.as_deref_mut() {
                if data.len() as u64 > before.size {
                    limit.rule(data.len() as u64 - before.size)?;
                }
                limit.time()?;
            }
            let folder = layer.tree.join(OsStr::from_bytes(rel));
            fs::create_dir_all(&folder)?;
            fs::write(folder.join(".gitignore"), data)?;
            layer.active = true;
        }
        Ok(())
    }
    fn update<'a>(&mut self, paths: impl Iterator<Item = &'a Vec<u8>>) -> Result<()> {
        let mut new: HashSet<Vec<u8>> = paths
            .filter(|p| !self.known.contains_key(*p))
            .cloned()
            .collect();
        let plain: Vec<_> = new
            .iter()
            .filter_map(|p| p.strip_suffix(b"/"))
            .filter(|p| !self.known.contains_key(*p))
            .map(<[u8]>::to_vec)
            .collect();
        new.extend(plain);
        if new.is_empty() {
            return Ok(());
        }
        let mut ignored = HashSet::new();
        if self.layers.iter().any(|l| l.active) {
            let mut payload = Vec::new();
            for p in &new {
                payload.extend_from_slice(p);
                payload.push(0);
            }
            for layer in self.layers.iter().filter(|l| l.active) {
                self.checks += 1;
                ignored.extend(git_check(
                    &self.git,
                    &self.path,
                    &self.meta,
                    &layer.tree,
                    &payload,
                )?);
            }
        }
        self.known.extend(new.into_iter().map(|p| {
            let matched = ignored.contains(&p);
            (p, matched)
        }));
        Ok(())
    }
    fn visible(&mut self, rel: &[u8], folder: bool) -> Result<bool> {
        if rel.is_empty() {
            return Ok(true);
        }
        let mut prefix = Vec::new();
        let mut paths = Vec::new();
        let mut parts = rel.split(|&b| b == b'/').peekable();
        while let Some(part) = parts.next() {
            if component(part).is_err() || excluded(part, self.private) {
                return Ok(false);
            }
            prefix = join(&prefix, part);
            paths.push(directory_form(&prefix, parts.peek().is_some() || folder));
        }
        self.update(paths.iter())?;
        Ok(paths.iter().all(|p| !self.known[p]))
    }
    fn classify_entry(&self, fd: &File, rel: &[u8], name: Vec<u8>) -> Result<Option<ScanEntry>> {
        if excluded(&name, self.private) {
            return Ok(None);
        }
        let stat = match stat_at(fd.as_raw_fd(), &component(&name)?) {
            Ok(st) => st,
            Err(e) if missing(&e) => return Ok(None),
            Err(e) => return Err(e),
        };
        if !stat.supported() {
            return Ok(None);
        }
        let key = directory_form(&join(rel, &name), stat.folder());
        Ok(Some((key, name, stat.folder())))
    }
    fn entries(
        &mut self,
        fd: &File,
        rel: &[u8],
        budget: Option<&mut project_preview::Limits>,
    ) -> Result<Vec<ScanEntry>> {
        let mut entries = Vec::new();
        if let Some(limit) = budget {
            // Charge raw names before allocation; same nofollow stat and
            // exclusion as the existing live-share branch.
            visit_names(fd, |name| {
                limit.entry(rel, name)?;
                if let Some(item) = self.classify_entry(fd, rel, name.to_vec())? {
                    entries.push(item);
                }
                Ok(())
            })?;
            limit.time()?;
        } else {
            // Preserve legacy list-all-then-stat ordering and observations.
            for name in list_names(fd)? {
                if let Some(item) = self.classify_entry(fd, rel, name)? {
                    entries.push(item);
                }
            }
        }
        Ok(entries)
    }
    fn scan_each(
        &mut self,
        root: &RootGuard,
        mut budget: Option<&mut project_preview::Limits>,
        mut observe: impl FnMut(Vec<u8>) -> Result<()>,
    ) -> Result<()> {
        let mut folders = vec![Vec::new()];
        while !folders.is_empty() {
            let mut batch = Vec::new();
            // Same complete breadth-first frontier: all rule layers loaded
            // before the one existing batch update, for both callers.
            for rel in folders.drain(..) {
                if let Some(limit) = budget.as_deref_mut() {
                    limit.time()?;
                }
                let fd = root.directory(&rel)?;
                self.load(&fd, &rel, budget.as_deref_mut())?;
                batch.extend(self.entries(&fd, &rel, budget.as_deref_mut())?);
            }
            if let Some(limit) = budget.as_deref_mut() {
                limit.before_git(self.layers.iter().filter(|l| l.active).count())?;
            }
            self.update(batch.iter().map(|item| &item.0))?;
            if let Some(limit) = budget.as_deref_mut() {
                limit.time()?;
            }
            for (key, _, folder) in batch {
                if let Some(limit) = budget.as_deref_mut() {
                    limit.time()?;
                }
                if self.known[&key] {
                    continue;
                }
                if folder {
                    folders.push(key[..key.len() - 1].to_vec());
                } else {
                    observe(key)?;
                }
            }
        }
        self.frozen = true;
        Ok(())
    }
    fn scan(&mut self, root: &RootGuard, preview: bool) -> Result<Vec<Vec<u8>>> {
        let mut files = Vec::new();
        self.scan_each(root, None, |key| {
            if preview {
                files.push(key);
            }
            Ok(())
        })?;
        Ok(files)
    }
}
static COMMIT: Mutex<()> = Mutex::new(());
fn commit() -> Result<MutexGuard<'static, ()>> {
    COMMIT.lock().map_err(|_| err(libc::EIO))
}
// A C ABI caller borrows the exact live guard on the thread that acquired
// it. Native Git apply verifies that capability without reacquiring COMMIT.
thread_local! {
    static BORROWED_COMMIT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
pub(crate) fn held_commit(guard: *const std::ffi::c_void) -> bool {
    !guard.is_null() && BORROWED_COMMIT.with(|slot| slot.get() == guard as usize)
}
#[no_mangle]
pub extern "C" fn lyra_commit_acquire() -> *mut MutexGuard<'static, ()> {
    BORROWED_COMMIT.with(|slot| {
        if slot.get() != 0 {
            return std::ptr::null_mut();
        }
        let guard = commit()
            .map(|guard| Box::into_raw(Box::new(guard)))
            .unwrap_or(std::ptr::null_mut());
        slot.set(guard as usize);
        guard
    })
}
#[no_mangle]
pub unsafe extern "C" fn lyra_commit_release(guard: *mut MutexGuard<'static, ()>) {
    if held_commit(guard.cast()) {
        BORROWED_COMMIT.with(|slot| slot.set(0));
        drop(Box::from_raw(guard));
    }
}

pub struct HostShare {
    root: RootGuard,
    mutation_scope: Arc<()>,
    rules: Rules,
    writable: bool,
    flags: u8,
    preview: Vec<Vec<u8>>,
    scratch: Vec<u8>,
}
impl HostShare {
    fn stat(&mut self, rel: &[u8]) -> Result<Meta> {
        let root = self.root.open()?;
        if rel.is_empty() {
            return fstat(&root);
        }
        if !self.rules.visible(rel, false)? {
            return Err(err(libc::ENOENT));
        }
        let (parent, name) = split(rel);
        let fd = self.root.directory(parent)?;
        let st = stat_at(fd.as_raw_fd(), &component(name)?)?;
        if !st.supported() || st.folder() && !self.rules.visible(rel, true)? {
            return Err(err(libc::ENOENT));
        }
        Ok(st)
    }
    fn names(&mut self, rel: &[u8]) -> Result<Vec<(Vec<u8>, bool)>> {
        self.stat(rel)?;
        let fd = self.root.directory(rel)?;
        let entries = self.rules.entries(&fd, rel, None)?;
        self.rules.update(entries.iter().map(|item| &item.0))?;
        Ok(entries
            .into_iter()
            .filter(|item| !self.rules.known[&item.0])
            .map(|(_, name, folder)| (name, folder))
            .collect())
    }
    fn allow_write(&mut self, rel: &[u8], folder: bool) -> Result<()> {
        if !self.writable {
            return Err(err(libc::EROFS));
        }
        if rel.is_empty() || !self.rules.visible(rel, folder)? {
            return Err(err(libc::EACCES));
        }
        self.root.open()?;
        Ok(())
    }
    fn tree_move(&mut self, old: &[u8], new: &[u8]) -> Result<()> {
        let mut pending = vec![(old.to_vec(), new.to_vec())];
        while let Some((src, dst)) = pending.pop() {
            let children = self.names(&src)?;
            let fd = self.root.directory(&src)?;
            let actual: HashSet<_> = list_names(&fd)?.into_iter().collect();
            if children
                .iter()
                .map(|(name, _)| name.clone())
                .collect::<HashSet<_>>()
                != actual
            {
                return Err(err(libc::EACCES));
            }
            for (name, folder) in children {
                let target = join(&dst, &name);
                if !self.rules.visible(&target, folder)? {
                    return Err(err(libc::EACCES));
                }
                if folder {
                    pending.push((join(&src, &name), target));
                }
            }
        }
        Ok(())
    }
    fn replace(&mut self, rel: &[u8], version: Version, data: &[u8]) -> Result<Meta> {
        self.allow_write(rel, false)?;
        let (parent, name) = split(rel);
        let name = component(name)?;
        let fd = self.root.directory(parent)?;
        let matches = || match stat_at(fd.as_raw_fd(), &name) {
            Ok(st) => Ok(st.version() == Some(version)),
            Err(e) if missing(&e) => Ok(false),
            Err(e) => Err(e),
        };
        if !matches()? {
            return Err(err(libc::EBUSY));
        }
        let mut random = [0u8; 16];
        File::open("/dev/urandom")?.read_exact(&mut random)?;
        let mut temp = String::from(".lyra-tmp-");
        use std::fmt::Write as _;
        for b in random {
            write!(temp, "{b:02x}").unwrap();
        }
        let mut stage = Stage::create(
            &fd,
            cstring(temp.as_bytes())?,
            libc::O_CREAT | libc::O_EXCL | libc::O_WRONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            version.mode,
            data,
        )?;
        let _guard = commit()?;
        // Never publish a pre-staged edit after its approved parent was
        // moved/replaced while waiting for the global commit lock. The
        // already-open directory still pins the stage for safe cleanup.
        let pinned = fstat(&fd)?;
        let live = self.root.directory(parent).and_then(|dir| fstat(&dir));
        if !live.is_ok_and(|st| (st.dev, st.ino) == (pinned.dev, pinned.ino)) || !matches()? {
            return Err(err(libc::EBUSY));
        }
        stage.commit(&name)?;
        stat_at(fd.as_raw_fd(), &name)
    }
    fn export(&mut self, entries: impl Iterator<Item = (Vec<u8>, bool)>) {
        self.scratch.clear();
        for (name, folder) in entries {
            self.scratch
                .extend_from_slice(&(name.len() as u32).to_le_bytes());
            self.scratch.push(u8::from(folder));
            self.scratch.extend_from_slice(&name);
        }
    }
}

fn mutation_io(error: Error) -> io::Error {
    match error {
        Error::Io(e) => e,
        Error::Invalid(s) => io::Error::new(io::ErrorKind::InvalidInput, s),
    }
}
fn mutation_error(error: io::Error) -> Error {
    if error.raw_os_error().is_none() && error.kind() == io::ErrorKind::InvalidInput {
        invalid(error.to_string())
    } else {
        error.into()
    }
}
fn mutation_stamp(meta: Meta) -> EntryStamp {
    if meta.folder() {
        return EntryStamp::Directory {
            dev: meta.dev,
            ino: meta.ino,
        };
    }
    match meta.version() {
        Some(v) => EntryStamp::File(FileVersion {
            dev: v.dev,
            ino: v.ino,
            length: v.size,
            mtime: v.mtime,
            mtime_ns: v.mtime_ns,
            ctime: v.ctime,
            ctime_ns: v.ctime_ns,
            mode: v.mode,
        }),
        None => EntryStamp::Unsupported,
    }
}
impl ApprovedView for HostShare {
    fn scope(&self) -> Arc<()> {
        Arc::clone(&self.mutation_scope)
    }
    fn stat(&mut self, path: &[u8]) -> io::Result<EntryStamp> {
        HostShare::stat(self, path)
            .map(mutation_stamp)
            .map_err(mutation_io)
    }
    fn allow_write(&mut self, path: &[u8], directory: bool) -> io::Result<()> {
        HostShare::allow_write(self, path, directory).map_err(mutation_io)
    }
    fn directory(&mut self, path: &[u8]) -> io::Result<File> {
        self.root.directory(path).map_err(mutation_io)
    }
    fn tree_move(&mut self, old: &[u8], new: &[u8]) -> io::Result<()> {
        HostShare::tree_move(self, old, new).map_err(mutation_io)
    }
    fn current(&self, parent: &File, name: &CStr) -> io::Result<Option<EntryStamp>> {
        match stat_at(parent.as_raw_fd(), name) {
            Ok(meta) => Ok(Some(mutation_stamp(meta))),
            Err(e) if missing(&e) => Ok(None),
            Err(e) => Err(mutation_io(e)),
        }
    }
    fn acquire_commit(&self) -> io::Result<MutexGuard<'static, ()>> {
        commit().map_err(mutation_io)
    }
    fn mutate_leaf(
        &mut self,
        op: LeafOp,
        parent: &File,
        name: &CStr,
        target: Option<(&File, &CStr)>,
    ) -> io::Result<()> {
        crate::atomic::approved_mutate(op, parent, name, target)
    }
}

#[repr(C)]
#[derive(Default)]
pub struct MutationStamp {
    kind: u32,
    version: FileVersion,
}
impl From<Option<EntryStamp>> for MutationStamp {
    fn from(value: Option<EntryStamp>) -> Self {
        match value {
            None => Self::default(),
            Some(EntryStamp::File(version)) => Self { kind: 1, version },
            Some(EntryStamp::Directory { dev, ino }) => Self {
                kind: 2,
                version: FileVersion {
                    dev,
                    ino,
                    ..FileVersion::default()
                },
            },
            Some(EntryStamp::Unsupported) => Self {
                kind: 3,
                version: FileVersion::default(),
            },
        }
    }
}
pub struct MutationHandle(Option<Box<RenamePlan>>);

#[no_mangle]
pub unsafe extern "C" fn lyra_share_mutate(
    share: &mut HostShare,
    op: u32,
    path: *const c_char,
    mode: u32,
) -> i32 {
    let op = match op {
        35 => LeafOp::Create { mode },
        8 => LeafOp::Mknod { mode },
        9 => LeafOp::Mkdir { mode },
        10 => LeafOp::Unlink,
        11 => LeafOp::Rmdir,
        4 => LeafOp::Chmod { mode },
        _ => return status(err(libc::EINVAL)),
    };
    code(bytes(path).and_then(|path| {
        file_service_mutation::simple(share, op, path)
            .map(|_| ())
            .map_err(mutation_error)
    }))
}
#[no_mangle]
pub unsafe extern "C" fn lyra_share_rename_prepare(
    share: &mut HostShare,
    old: *const c_char,
    new: *const c_char,
    flags: u32,
    out: &mut *mut MutationHandle,
) -> i32 {
    *out = std::ptr::null_mut();
    let result = bytes(old).and_then(|old| {
        bytes(new).and_then(|new| {
            file_service_mutation::prepare_rename(share, old, new, flags).map_err(mutation_error)
        })
    });
    match result {
        Ok(PrepareRename::Noop) => 0,
        Ok(PrepareRename::Plan(plan)) => {
            *out = Box::into_raw(Box::new(MutationHandle(Some(plan))));
            0
        }
        Err(e) => status(e),
    }
}
#[no_mangle]
pub unsafe extern "C" fn lyra_share_rename_drop(plan: *mut MutationHandle) {
    if !plan.is_null() {
        drop(Box::from_raw(plan));
    }
}
#[no_mangle]
pub extern "C" fn lyra_share_rename_destination(
    plan: &MutationHandle,
    out: &mut MutationStamp,
) -> i32 {
    code(
        plan.0
            .as_ref()
            .ok_or_else(|| err(libc::EINVAL))
            .map(|p| *out = p.destination().into()),
    )
}
#[no_mangle]
pub unsafe extern "C" fn lyra_share_rename_source(
    share: &mut HostShare,
    plan: &mut MutationHandle,
    flushed: *const FileVersion,
    out: &mut MutationStamp,
) -> i32 {
    code(
        plan.0
            .as_mut()
            .ok_or_else(|| err(libc::EINVAL))
            .and_then(|plan| {
                plan.source_after_flush(share, flushed.as_ref().copied())
                    .map_err(mutation_error)
            })
            .map(|stamp| *out = Some(stamp).into()),
    )
}
#[no_mangle]
pub extern "C" fn lyra_share_rename_projected(
    plan: &mut MutationHandle,
    old: &FileVersion,
    new: &FileVersion,
) -> i32 {
    code(
        plan.0
            .as_mut()
            .ok_or_else(|| err(libc::EINVAL))
            .and_then(|plan| {
                plan.projected_replacement(*old, *new)
                    .map_err(mutation_error)
            }),
    )
}
#[no_mangle]
pub extern "C" fn lyra_share_rename_commit(
    share: &mut HostShare,
    plan: &mut MutationHandle,
    before: &mut MutationStamp,
    staged: &mut MutationStamp,
    after: &mut MutationStamp,
) -> i32 {
    code(
        plan.0
            .take()
            .ok_or_else(|| err(libc::EINVAL))
            .and_then(|plan| plan.commit(share).map_err(mutation_error))
            .map(|result| {
                *before = Some(result.before).into();
                *staged = Some(result.staged).into();
                *after = Some(result.after).into();
            }),
    )
}

unsafe fn bytes<'a>(p: *const c_char) -> Result<&'a [u8]> {
    if p.is_null() {
        Err(err(libc::EINVAL))
    } else {
        Ok(CStr::from_ptr(p).to_bytes())
    }
}
#[repr(C)]
pub struct Config {
    root: *const c_char,
    home: *const c_char,
    temp: *const c_char,
    git: *const c_char,
    path: *const c_char,
    dev: u64,
    ino: u64,
    flags: u8,
    writable: u8,
    preview: u8,
}
// Same already-approved view construction for ordinary mounts and a local
// worktree transaction. The review holds the existing commit mutex before
// building its two frozen rule views, exactly as the prior controller did.
unsafe fn make_share(config: &Config) -> Result<HostShare> {
    let root = PathBuf::from(OsStr::from_bytes(bytes(config.root)?));
    let home = Path::new(OsStr::from_bytes(bytes(config.home)?));
    if !root.is_absolute()
        || root == home
        || root.parent().is_none()
        || config.flags & !7 != 0
        || config.writable > 1
        || config.preview > 1
    {
        return Err(invalid("Invalid project directory or access mode"));
    }
    let root = RootGuard {
        root,
        identity: (config.dev, config.ino),
    };
    root.open()?;
    let base = Path::new(OsStr::from_bytes(bytes(config.temp)?));
    let mut rules = Rules::new(
        base,
        config.flags,
        OsString::from_vec(bytes(config.git)?.to_vec()),
        OsString::from_vec(bytes(config.path)?.to_vec()),
    )?;
    let preview = rules.scan(&root, config.preview != 0)?;
    Ok(HostShare {
        root,
        mutation_scope: Arc::new(()),
        rules,
        writable: config.writable != 0,
        flags: config.flags,
        preview,
        scratch: Vec::new(),
    })
}
/// Reuse exactly the ordinary approved view constructor for the clean
/// owner. Saved rows originate from the native mount authority only.
pub(crate) fn owner_plain_mount(
    row: &serde_json::Value,
    home: &Path,
) -> io::Result<Box<ordinary_file::OrdinaryMount>> {
    let bad = || io::Error::from_raw_os_error(libc::EINVAL);
    let path = Path::new(row["path"].as_str().ok_or_else(bad)?);
    let mode = row
        .get("mode")
        .map(|v| v.as_str().ok_or_else(bad))
        .transpose()?
        .unwrap_or("read-only");
    let writable = match mode {
        "read-write" => 1,
        "read-only" => 0,
        _ => return Err(bad()),
    };
    let flags = if let Some(f) = row.get("filters") {
        if f.as_object().map_or(0, |v| v.len()) != 3 {
            return Err(bad());
        }
        u8::from(f["gitignore"].as_bool().ok_or_else(bad)?)
            | (u8::from(f["lyraignore"].as_bool().ok_or_else(bad)?) << 1)
            | (u8::from(f["private"].as_bool().ok_or_else(bad)?) << 2)
    } else {
        7
    };
    if flags & 4 == 0 {
        return Err(io::Error::from_raw_os_error(libc::EACCES));
    }
    let root = CString::new(path.as_os_str().as_bytes()).map_err(|_| bad())?;
    let home = CString::new(home.as_os_str().as_bytes()).map_err(|_| bad())?;
    let temp = CString::new(std::env::temp_dir().as_os_str().as_bytes()).map_err(|_| bad())?;
    let default_git = c"/usr/bin/git";
    #[cfg(target_os = "macos")]
    let git = {
        let cli = c"/Library/Developer/CommandLineTools/usr/bin/git";
        if unsafe { libc::access(cli.as_ptr(), libc::X_OK) } == 0 {
            cli
        } else {
            default_git
        }
    };
    #[cfg(not(target_os = "macos"))]
    let git = default_git;
    let search = c"/usr/bin:/bin";
    let config = Config {
        root: root.as_ptr(),
        home: home.as_ptr(),
        temp: temp.as_ptr(),
        git: git.as_ptr(),
        path: search.as_ptr(),
        dev: row["device"].as_u64().ok_or_else(bad)?,
        ino: row["inode"].as_u64().ok_or_else(bad)?,
        flags,
        writable,
        preview: 0,
    };
    let share = unsafe { make_share(&config) }.map_err(mutation_io)?;
    Ok(ordinary_file::OrdinaryMount::new_plain(share))
}
#[no_mangle]
pub unsafe extern "C" fn lyra_share_new(config: &Config, out: &mut *mut HostShare) -> i32 {
    *out = std::ptr::null_mut();
    match make_share(config) {
        Ok(share) => {
            *out = Box::into_raw(Box::new(share));
            0
        }
        Err(e) => status(e),
    }
}
// The ordinary owner preview has a single independent read-only admission.
// A successful handle holds this lease through JSON encoding and the
// controller's final authoritative project-index recheck. It is not a
// writable HostShare and cannot be passed to any mutation entrypoint.
static PREVIEW_BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
struct PreviewLease;
impl PreviewLease {
    fn acquire() -> Result<Self> {
        use std::sync::atomic::Ordering;
        PREVIEW_BUSY
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| invalid("Предпросмотр уже выполняется"))?;
        Ok(Self)
    }
}
impl Drop for PreviewLease {
    fn drop(&mut self) {
        PREVIEW_BUSY.store(false, std::sync::atomic::Ordering::Release);
    }
}
pub struct BoundedPreview {
    _lease: PreviewLease,
    root: RootGuard,
    result: project_preview::Preview,
    json: Vec<u8>,
}
impl BoundedPreview {
    fn check(&self) -> Result<()> {
        self.root.open()?;
        self.result.check_deadline()?;
        Ok(())
    }
}
#[no_mangle]
pub unsafe extern "C" fn lyra_share_bounded_preview_new(
    config: &Config,
    out: &mut *mut BoundedPreview,
) -> i32 {
    *out = std::ptr::null_mut();
    let result = (|| -> Result<BoundedPreview> {
        let lease = PreviewLease::acquire()?;
        if config.writable != 0 || config.preview != 1 {
            return Err(invalid("Invalid read-only preview mode"));
        }
        let root = RootGuard {
            root: PathBuf::from(OsStr::from_bytes(bytes(config.root)?)),
            identity: (config.dev, config.ino),
        };
        let result = project_preview::scan(project_preview::PreviewConfig {
            root: &root.root,
            identity: root.identity,
            home: Path::new(OsStr::from_bytes(bytes(config.home)?)),
            rule_temp: Path::new(OsStr::from_bytes(bytes(config.temp)?)),
            git: OsStr::from_bytes(bytes(config.git)?),
            command_path: OsStr::from_bytes(bytes(config.path)?),
            flags: config.flags,
        })?;
        let json = result.json()?;
        let preview = BoundedPreview {
            _lease: lease,
            root,
            result,
            json,
        };
        preview.check()?;
        Ok(preview)
    })();
    code(result.map(|preview| *out = Box::into_raw(Box::new(preview))))
}
#[no_mangle]
pub extern "C" fn lyra_share_bounded_preview_data(
    preview: &BoundedPreview,
    out: &mut *const u8,
    len: &mut usize,
) -> i32 {
    *out = std::ptr::null();
    *len = 0;
    code(preview.check().map(|()| {
        *out = preview.json.as_ptr();
        *len = preview.json.len();
    }))
}
#[no_mangle]
pub extern "C" fn lyra_share_bounded_preview_check(preview: &BoundedPreview) -> i32 {
    code(preview.check())
}
#[no_mangle]
pub unsafe extern "C" fn lyra_share_bounded_preview_drop(preview: *mut BoundedPreview) {
    if !preview.is_null() {
        drop(Box::from_raw(preview));
    }
}
#[no_mangle]
pub unsafe extern "C" fn lyra_share_drop(share: *mut HostShare) {
    drop(Box::from_raw(share));
}
#[no_mangle]
pub extern "C" fn lyra_share_temp(share: &HostShare, out: &mut *const u8) -> usize {
    let path = share.rules.temp.0.as_os_str().as_bytes();
    *out = path.as_ptr();
    path.len()
}
#[no_mangle]
pub extern "C" fn lyra_share_checks(share: &HostShare) -> u64 {
    share.rules.checks
}
#[no_mangle]
pub unsafe extern "C" fn lyra_share_stat(
    share: &mut HostShare,
    path: *const c_char,
    out: &mut Meta,
) -> i32 {
    code(
        bytes(path)
            .and_then(|path| share.stat(path))
            .map(|st| *out = st),
    )
}
#[no_mangle]
pub unsafe extern "C" fn lyra_share_current(fd: i32, name: *const c_char, out: &mut Meta) -> i32 {
    code(
        bytes(name)
            .and_then(component)
            .and_then(|name| stat_at(fd, &name))
            .map(|st| *out = st),
    )
}
#[no_mangle]
pub unsafe extern "C" fn lyra_share_visible(
    share: &mut HostShare,
    path: *const c_char,
    folder: u8,
    out: &mut u8,
) -> i32 {
    code(
        bytes(path)
            .and_then(|path| share.rules.visible(path, folder != 0))
            .map(|value| *out = u8::from(value)),
    )
}
#[no_mangle]
pub unsafe extern "C" fn lyra_share_allow(
    share: &mut HostShare,
    path: *const c_char,
    folder: u8,
) -> i32 {
    code(bytes(path).and_then(|path| share.allow_write(path, folder != 0)))
}
#[no_mangle]
pub unsafe extern "C" fn lyra_share_directory(
    share: &HostShare,
    path: *const c_char,
    out: &mut i32,
) -> i32 {
    code(
        bytes(path)
            .and_then(|path| share.root.directory(path))
            .map(|fd| *out = fd.into_raw_fd()),
    )
}
#[no_mangle]
pub unsafe extern "C" fn lyra_share_names(
    share: &mut HostShare,
    path: *const c_char,
    out: &mut *const u8,
    len: &mut usize,
) -> i32 {
    code(
        bytes(path)
            .and_then(|path| share.names(path))
            .map(|entries| {
                share.export(entries.into_iter());
                *out = share.scratch.as_ptr();
                *len = share.scratch.len();
            }),
    )
}
#[no_mangle]
pub extern "C" fn lyra_share_preview(share: &mut HostShare, out: &mut *const u8, len: &mut usize) {
    let preview = std::mem::take(&mut share.preview);
    share.export(preview.into_iter().map(|name| (name, false)));
    *out = share.scratch.as_ptr();
    *len = share.scratch.len();
}
#[no_mangle]
pub unsafe extern "C" fn lyra_share_tree(
    share: &mut HostShare,
    old: *const c_char,
    new: *const c_char,
) -> i32 {
    code(bytes(old).and_then(|old| bytes(new).and_then(|new| share.tree_move(old, new))))
}
#[no_mangle]
pub unsafe extern "C" fn lyra_share_replace(
    share: &mut HostShare,
    path: *const c_char,
    version: &Version,
    data: *const u8,
    len: usize,
    out: &mut Meta,
) -> i32 {
    if data.is_null() && len != 0 {
        return libc::EINVAL;
    }
    let data = if len == 0 {
        &[]
    } else {
        slice::from_raw_parts(data, len)
    };
    code(
        bytes(path)
            .and_then(|path| share.replace(path, *version, data))
            .map(|st| *out = st),
    )
}
#[no_mangle]
pub unsafe extern "C" fn lyra_share_replace_open(
    share: &mut HostShare,
    path: *const c_char,
    version: &Version,
    file: &OpenFile,
    out: &mut Meta,
) -> i32 {
    let Some(data) = file.pending() else {
        return libc::EINVAL;
    };
    code(
        bytes(path)
            .and_then(|path| share.replace(path, *version, data))
            .map(|st| *out = st),
    )
}

/// Ordinary descriptor-owned pending edit. Reuse the exact existing share
/// replace transaction while the pending buffer is pinned in this handle.
/// No borrowed buffer crosses FFI, and no new path/write authority is created.
#[no_mangle]
pub unsafe extern "C" fn lyra_share_replace_handle(
    share: &mut HostShare,
    path: *const c_char,
    version: &Version,
    handle: &crate::handle_lifecycle::SharedHandle,
    out: &mut Meta,
) -> i32 {
    code((|| {
        let path = bytes(path)?;
        let h = handle.lock().map_err(|_| err(libc::EIO))?;
        let expected = FileVersion {
            dev: version.dev,
            ino: version.ino,
            length: version.size,
            mtime: version.mtime,
            mtime_ns: version.mtime_ns,
            ctime: version.ctime,
            ctime_ns: version.ctime_ns,
            mode: version.mode,
        };
        if !h.writable() || h.path() != Some(path) || h.version() != expected {
            return Err(err(libc::EBUSY));
        }
        let pending = h
            .edit()
            .and_then(|e| e.pending())
            .ok_or_else(|| err(libc::EINVAL))?;
        *out = share.replace(path, *version, pending)?;
        Ok(())
    })())
}

#[path = "file_service.rs"]
pub mod file_service;
#[path = "ordinary_file.rs"]
pub(crate) mod ordinary_file;

#[path = "skill_fuse.rs"]
pub mod skill_fuse;
#[path = "skill_view.rs"]
pub mod skill_view;

#[path = "project_preview.rs"]
pub mod project_preview;

#[path = "worktree_review.rs"]
mod worktree_review;
