//! Same-process approved FUSE mutation coordinator. No ambient paths, external
//! process, projection implementation or guest-selected host capabilities.
//! Integration supplies the existing HostShare rules, shared commit mutex and
//! existing typed atomic leaf operation; this module owns pinned parent
//! lifetimes, exact snapshots, one-shot rename transaction and revalidation.
pub use crate::handle_lifecycle::FileVersion;
use std::{
    ffi::{CStr, CString},
    fs::File,
    io,
    os::unix::fs::MetadataExt,
    sync::{Arc, MutexGuard},
};

fn err(n: i32) -> io::Error {
    io::Error::from_raw_os_error(n)
}
fn stale() -> io::Error {
    err(libc::EBUSY)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EntryStamp {
    File(FileVersion),
    Directory { dev: u64, ino: u64 },
    Unsupported,
}

impl EntryStamp {
    fn supported(self) -> bool {
        self != Self::Unsupported
    }
    fn directory(self) -> bool {
        matches!(self, Self::Directory { .. })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeafOp {
    Create { mode: u32 },
    Mknod { mode: u32 },
    Mkdir { mode: u32 },
    Unlink,
    Rmdir,
    Chmod { mode: u32 },
    Rename { no_replace: bool },
}

/// An adapter to already-approved native HostShare; no path outside its root
/// can be resolved here. Implementations must use the existing global commit
/// guard and atomic leaf primitive (not acquire a second lock or open an
/// absolute path). Only the controller-provided projection preparation can
/// happen between rename snapshots.
pub trait ApprovedView {
    fn scope(&self) -> Arc<()>;
    fn stat(&mut self, path: &[u8]) -> io::Result<EntryStamp>;
    fn allow_write(&mut self, path: &[u8], directory: bool) -> io::Result<()>;
    fn directory(&mut self, path: &[u8]) -> io::Result<File>;
    fn tree_move(&mut self, old: &[u8], new: &[u8]) -> io::Result<()>;
    fn current(&self, parent: &File, name: &CStr) -> io::Result<Option<EntryStamp>>;
    fn acquire_commit(&self) -> io::Result<MutexGuard<'static, ()>>;
    fn mutate_leaf(
        &mut self,
        op: LeafOp,
        parent: &File,
        name: &CStr,
        target: Option<(&File, &CStr)>,
    ) -> io::Result<()>;
}

#[derive(Clone)]
struct Relative {
    full: Vec<u8>,
    parent: Vec<u8>,
    leaf: CString,
}
impl Relative {
    fn new(path: &[u8]) -> io::Result<Self> {
        // All components must already belong to an approved mount. The
        // directory adapter resolves them without following symlinks.
        if path.is_empty()
            || path
                .split(|&b| b == b'/')
                .any(|p| p.is_empty() || p == b"." || p == b".." || p.contains(&0))
        {
            return Err(err(libc::EINVAL));
        }
        let split = path.iter().rposition(|&b| b == b'/');
        let (parent, leaf) = split.map_or((&[][..], path), |i| (&path[..i], &path[i + 1..]));
        Ok(Self {
            full: path.to_vec(),
            parent: parent.to_vec(),
            leaf: CString::new(leaf).map_err(|_| err(libc::EINVAL))?,
        })
    }
}
struct PinnedParent {
    file: File,
    device: u64,
    inode: u64,
}
impl PinnedParent {
    fn open(view: &mut impl ApprovedView, path: &Relative) -> io::Result<Self> {
        let file = view.directory(&path.parent)?;
        let m = file.metadata()?;
        if !m.is_dir() {
            return Err(err(libc::ENOTDIR));
        }
        Ok(Self {
            file,
            device: m.dev(),
            inode: m.ino(),
        })
    }
    fn verify(&self, view: &mut impl ApprovedView, path: &Relative) -> io::Result<()> {
        // A pinned descriptor is not authority to mutate a directory that
        // has since been moved/replaced outside the approved subtree.
        let live = view.directory(&path.parent).map_err(|_| stale())?;
        let m = live.metadata()?;
        if !m.is_dir() || (m.dev(), m.ino()) != (self.device, self.inode) {
            return Err(stale());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SimpleResult {
    Entry,
    Invalidated,
    Metadata,
}

/// Execute create/mkdir/mknod/unlink/rmdir/chmod using the native approved
/// view, exact leaf snapshots and the existing shared same-process lock.
/// Namespace/handle invalidation and projected size reporting stay above
/// this primitive until the direct file service adopts them.
pub fn simple(view: &mut impl ApprovedView, op: LeafOp, path: &[u8]) -> io::Result<SimpleResult> {
    let relative = Relative::new(path)?;
    if matches!(op, LeafOp::Rename { .. }) {
        return Err(err(libc::EINVAL));
    }
    if let LeafOp::Mknod { mode } = op {
        if mode & 0o170000 != 0o100000 {
            return Err(err(libc::EPERM));
        }
    }
    let folder = matches!(op, LeafOp::Mkdir { .. } | LeafOp::Rmdir);
    view.allow_write(&relative.full, folder)?;
    let parent = PinnedParent::open(view, &relative)?;
    let expected = match op {
        LeafOp::Unlink | LeafOp::Rmdir | LeafOp::Chmod { .. } => {
            let value = view.stat(&relative.full)?;
            if !value.supported() {
                return Err(err(libc::ENOENT));
            }
            Some(value)
        }
        _ => None,
    };
    let _guard = view.acquire_commit()?;
    parent.verify(view, &relative)?;
    view.allow_write(&relative.full, folder)?;
    if view.current(&parent.file, &relative.leaf)? != expected {
        return Err(if expected.is_none() {
            err(libc::EEXIST)
        } else {
            stale()
        });
    }
    view.mutate_leaf(op, &parent.file, &relative.leaf, None)?;
    Ok(match op {
        LeafOp::Unlink | LeafOp::Rmdir => SimpleResult::Invalidated,
        LeafOp::Chmod { .. } => SimpleResult::Metadata,
        _ => SimpleResult::Entry,
    })
}

pub enum PrepareRename {
    Noop,
    Plan(Box<RenamePlan>),
}

/// Prepared against an approved source and destination, with both parents
/// owned for the transaction. No arbitrary path/FD can be substituted after
/// prepare. The old source is sampled only after open-source flush.
pub struct RenamePlan {
    scope: Arc<()>,
    source: Relative,
    target: Relative,
    source_parent: PinnedParent,
    target_parent: PinnedParent,
    destination: Option<EntryStamp>,
    initial_source: EntryStamp,
    directory: bool,
    no_replace: bool,
    before: Option<EntryStamp>,
    staged: Option<EntryStamp>,
    projection_recorded: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenameOutcome {
    pub before: EntryStamp,
    pub staged: EntryStamp,
    pub after: EntryStamp,
}

pub fn prepare_rename(
    view: &mut impl ApprovedView,
    old: &[u8],
    new: &[u8],
    flags: u32,
) -> io::Result<PrepareRename> {
    let source = Relative::new(old)?;
    let target = Relative::new(new)?;
    let row = view.stat(&source.full)?;
    if !row.supported() {
        return Err(err(libc::ENOENT));
    }
    let directory = row.directory();
    view.allow_write(&source.full, directory)?;
    view.allow_write(&target.full, directory)?;
    if flags & !1 != 0 {
        return Err(err(libc::EINVAL));
    }
    if source.full == target.full {
        return Ok(PrepareRename::Noop);
    }
    if directory {
        view.tree_move(&source.full, &target.full)?;
    }
    let source_parent = PinnedParent::open(view, &source)?;
    let target_parent = PinnedParent::open(view, &target)?;
    let destination = view.current(&target_parent.file, &target.leaf)?;
    if let Some(expected) = destination {
        if view.stat(&target.full)? != expected {
            return Err(stale());
        }
        if flags == 1 {
            return Err(err(libc::EEXIST));
        }
    }
    Ok(PrepareRename::Plan(Box::new(RenamePlan {
        scope: view.scope(),
        source,
        target,
        source_parent,
        target_parent,
        destination,
        initial_source: row,
        directory,
        no_replace: flags == 1,
        before: None,
        staged: None,
        projection_recorded: false,
    })))
}
impl RenamePlan {
    pub fn destination(&self) -> Option<EntryStamp> {
        self.destination
    }
    /// Barrier: the file service has flushed the original source's open
    /// writers in existing insertion order. Snapshot its current exact
    /// version now, before any optional projection restore.
    pub fn source_after_flush(
        &mut self,
        view: &mut impl ApprovedView,
        committed_flush: Option<FileVersion>,
    ) -> io::Result<EntryStamp> {
        if !Arc::ptr_eq(&self.scope, &view.scope()) {
            return Err(stale());
        }
        if self.before.is_some() {
            return Err(err(libc::EINVAL));
        }
        self.source_parent.verify(view, &self.source)?;
        self.target_parent.verify(view, &self.target)?;
        let before = view
            .current(&self.source_parent.file, &self.source.leaf)?
            .ok_or_else(|| err(libc::ENOENT))?;
        let expected = match committed_flush {
            Some(version) if matches!(self.initial_source, EntryStamp::File(_)) => {
                EntryStamp::File(version)
            }
            Some(_) => return Err(stale()),
            None => self.initial_source,
        };
        if before != expected
            || !before.supported()
            || before.directory() != self.directory
            || view.stat(&self.source.full)? != before
        {
            return Err(stale());
        }
        self.before = Some(before);
        self.staged = Some(before);
        Ok(before)
    }
    /// Only existing authorized projection-restore code calls this after its
    /// exact checked replacement, and only for source/destination file pairs.
    /// No callback runs while the commit mutex is held.
    pub fn projected_replacement(&mut self, old: FileVersion, new: FileVersion) -> io::Result<()> {
        if self.before != Some(EntryStamp::File(old))
            || self.staged != self.before
            || self.projection_recorded
            || !matches!(self.destination, Some(EntryStamp::File(_)))
        {
            return Err(stale());
        }
        self.staged = Some(EntryStamp::File(new));
        self.projection_recorded = true;
        Ok(())
    }
    /// Consume the plan. There is no replay/reuse path even after failure.
    pub fn commit(self, view: &mut impl ApprovedView) -> io::Result<RenameOutcome> {
        if !Arc::ptr_eq(&self.scope, &view.scope()) {
            return Err(stale());
        }
        let before = self.before.ok_or_else(|| err(libc::EINVAL))?;
        let staged = self.staged.ok_or_else(|| err(libc::EINVAL))?;
        let _guard = view.acquire_commit()?;
        self.source_parent.verify(view, &self.source)?;
        self.target_parent.verify(view, &self.target)?;
        view.allow_write(&self.source.full, self.directory)?;
        view.allow_write(&self.target.full, self.directory)?;
        if self.directory {
            view.tree_move(&self.source.full, &self.target.full)?;
        }
        if view.current(&self.source_parent.file, &self.source.leaf)? != Some(staged)
            || view.current(&self.target_parent.file, &self.target.leaf)? != self.destination
        {
            return Err(stale());
        }
        if view.stat(&self.source.full)? != staged {
            return Err(stale());
        }
        if let Some(expected) = self.destination {
            if view.stat(&self.target.full)? != expected {
                return Err(stale());
            }
        }
        view.mutate_leaf(
            LeafOp::Rename {
                no_replace: self.no_replace,
            },
            &self.source_parent.file,
            &self.source.leaf,
            Some((&self.target_parent.file, &self.target.leaf)),
        )?;
        // A hostile external writer after the successful rename must not
        // turn a completed operation into a false failure. A missing/stale
        // target cannot be adopted by a previously-open handle.
        let after = view
            .current(&self.target_parent.file, &self.target.leaf)
            .ok()
            .flatten()
            .unwrap_or(EntryStamp::Unsupported);
        Ok(RenameOutcome {
            before,
            staged,
            after,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        mem::MaybeUninit,
        os::fd::{AsRawFd, FromRawFd},
        path::PathBuf,
        sync::{
            atomic::{AtomicU64, Ordering},
            Mutex,
        },
    };
    static LOCK: Mutex<()> = Mutex::new(());
    // Test adapter only: production uses existing NativeShare and atomic
    // implementation. The fixture never selects ambient user paths.
    struct View {
        root: PathBuf,
        scope: Arc<()>,
        root_id: (u64, u64),
        writable: bool,
        mutations: usize,
        trees: usize,
    }
    impl View {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let root = std::env::temp_dir().join(format!(
                "lyra-file-service-unit-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&root).unwrap();
            let m = root.metadata().unwrap();
            Self {
                root,
                scope: Arc::new(()),
                root_id: (m.dev(), m.ino()),
                writable: true,
                mutations: 0,
                trees: 0,
            }
        }
        fn put(&self, path: &str, data: &[u8]) {
            let p = self.root.join(path);
            if let Some(d) = p.parent() {
                fs::create_dir_all(d).unwrap();
            }
            fs::write(p, data).unwrap();
        }
        fn visible(path: &[u8]) -> bool {
            !path.split(|&b| b == b'/').any(|p| p == b"hidden")
        }
        fn file(raw: i32) -> io::Result<File> {
            if raw < 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(unsafe { File::from_raw_fd(raw) })
            }
        }
        fn stamp(&mut self, path: &[u8]) -> EntryStamp {
            self.stat(path).unwrap()
        }
    }
    impl Drop for View {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
    #[allow(clippy::unnecessary_cast)]
    fn stamped(m: libc::stat) -> EntryStamp {
        let mode = m.st_mode as u32;
        if mode & 0o170000 == 0o040000 {
            return EntryStamp::Directory {
                dev: m.st_dev as u64,
                ino: m.st_ino as u64,
            };
        }
        if mode & 0o170000 != 0o100000 || m.st_nlink != 1 {
            return EntryStamp::Unsupported;
        }
        EntryStamp::File(FileVersion {
            dev: m.st_dev as u64,
            ino: m.st_ino as u64,
            length: m.st_size as u64,
            mtime: m.st_mtime as i64,
            mtime_ns: m.st_mtime_nsec as i64,
            ctime: m.st_ctime as i64,
            ctime_ns: m.st_ctime_nsec as i64,
            mode: mode & 0o7777,
        })
    }
    impl ApprovedView for View {
        fn scope(&self) -> Arc<()> {
            Arc::clone(&self.scope)
        }
        fn stat(&mut self, path: &[u8]) -> io::Result<EntryStamp> {
            if !Self::visible(path) {
                return Err(err(libc::ENOENT));
            }
            let rel = Relative::new(path)?;
            let fd = self.directory(&rel.parent)?;
            let stamp = self
                .current(&fd, &rel.leaf)?
                .ok_or_else(|| err(libc::ENOENT))?;
            if !stamp.supported() {
                return Err(err(libc::ENOENT));
            }
            Ok(stamp)
        }
        fn allow_write(&mut self, path: &[u8], _: bool) -> io::Result<()> {
            if !self.writable {
                return Err(err(libc::EROFS));
            }
            if !Self::visible(path) {
                return Err(err(libc::EACCES));
            }
            Ok(())
        }
        fn directory(&mut self, path: &[u8]) -> io::Result<File> {
            use std::os::unix::ffi::OsStrExt;
            let name = CString::new(self.root.as_os_str().as_bytes()).unwrap();
            let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
            let mut fd = Self::file(unsafe { libc::open(name.as_ptr(), flags) })?;
            let m = fd.metadata()?;
            if (m.dev(), m.ino()) != self.root_id {
                return Err(stale());
            }
            if !path.is_empty() {
                for part in path.split(|&b| b == b'/') {
                    let part = Relative::new(part)?;
                    fd = Self::file(unsafe {
                        libc::openat(fd.as_raw_fd(), part.leaf.as_ptr(), flags)
                    })?;
                }
            }
            Ok(fd)
        }
        fn tree_move(&mut self, old: &[u8], new: &[u8]) -> io::Result<()> {
            self.trees += 1;
            // Deterministic fixture rule: a child named hidden is inaccessible
            // under either subtree. Production rule implementation is not copied.
            let old = std::str::from_utf8(old).map_err(|_| err(libc::EINVAL))?;
            let new = std::str::from_utf8(new).map_err(|_| err(libc::EINVAL))?;
            fn check(path: &std::path::Path, dest: &str) -> io::Result<()> {
                for item in fs::read_dir(path)? {
                    let item = item?;
                    let target = format!("{dest}/{}", item.file_name().to_string_lossy());
                    if item.file_name() == "hidden" || !View::visible(target.as_bytes()) {
                        return Err(err(libc::EACCES));
                    }
                    if item.file_type()?.is_dir() {
                        check(&item.path(), &target)?;
                    }
                }
                Ok(())
            }
            check(&self.root.join(old), new)
        }
        fn current(&self, parent: &File, name: &CStr) -> io::Result<Option<EntryStamp>> {
            let mut m = MaybeUninit::uninit();
            let rc = unsafe {
                libc::fstatat(
                    parent.as_raw_fd(),
                    name.as_ptr(),
                    m.as_mut_ptr(),
                    libc::AT_SYMLINK_NOFOLLOW,
                )
            };
            if rc < 0 {
                let e = io::Error::last_os_error();
                if e.kind() == io::ErrorKind::NotFound {
                    return Ok(None);
                }
                return Err(e);
            }
            Ok(Some(stamped(unsafe { m.assume_init() })))
        }
        fn acquire_commit(&self) -> io::Result<MutexGuard<'static, ()>> {
            LOCK.lock().map_err(|_| err(libc::EIO))
        }
        fn mutate_leaf(
            &mut self,
            op: LeafOp,
            parent: &File,
            name: &CStr,
            target: Option<(&File, &CStr)>,
        ) -> io::Result<()> {
            let fd = parent.as_raw_fd();
            let rc = match op {
                LeafOp::Create { mode } | LeafOp::Mknod { mode } => {
                    drop(Self::file(unsafe {
                        libc::openat(
                            fd,
                            name.as_ptr(),
                            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW,
                            (mode & 0o777) as libc::c_int,
                        )
                    })?);
                    0
                }
                LeafOp::Mkdir { mode } => unsafe {
                    libc::mkdirat(fd, name.as_ptr(), (mode & 0o777) as libc::mode_t)
                },
                LeafOp::Unlink => unsafe { libc::unlinkat(fd, name.as_ptr(), 0) },
                LeafOp::Rmdir => unsafe { libc::unlinkat(fd, name.as_ptr(), libc::AT_REMOVEDIR) },
                LeafOp::Chmod { mode } => {
                    let file = Self::file(unsafe {
                        libc::openat(
                            fd,
                            name.as_ptr(),
                            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK,
                        )
                    })?;
                    unsafe { libc::fchmod(file.as_raw_fd(), (mode & 0o777) as libc::mode_t) }
                }
                LeafOp::Rename { .. } => {
                    let (target, dst) = target.ok_or_else(|| err(libc::EINVAL))?;
                    unsafe { libc::renameat(fd, name.as_ptr(), target.as_raw_fd(), dst.as_ptr()) }
                }
            };
            if rc < 0 {
                return Err(io::Error::last_os_error());
            }
            self.mutations += 1;
            Ok(())
        }
    }

    fn plan(view: &mut View, old: &[u8], new: &[u8]) -> RenamePlan {
        let PrepareRename::Plan(p) = prepare_rename(view, old, new, 0).unwrap() else {
            panic!("expected plan")
        };
        *p
    }

    #[test]
    fn simple_raw_operations_and_readonly_filtered_denials() {
        let mut v = View::new();
        assert_eq!(
            simple(&mut v, LeafOp::Mkdir { mode: 0o700 }, b"dir").unwrap(),
            SimpleResult::Entry
        );
        assert_eq!(
            simple(&mut v, LeafOp::Create { mode: 0o600 }, b"dir/file").unwrap(),
            SimpleResult::Entry
        );
        assert_eq!(
            simple(&mut v, LeafOp::Chmod { mode: 0o640 }, b"dir/file").unwrap(),
            SimpleResult::Metadata
        );
        assert_eq!(
            v.root.join("dir/file").metadata().unwrap().mode() & 0o777,
            0o640
        );
        for path in [
            b"hidden".as_slice(),
            b".",
            b"../outside",
            b"/absolute",
            b"dir//file",
        ] {
            assert!(simple(&mut v, LeafOp::Create { mode: 0o600 }, path).is_err());
        }
        assert!(simple(&mut v, LeafOp::Mknod { mode: 0o010600 }, b"pipe").is_err());
        assert_eq!(v.mutations, 3);
        v.writable = false;
        assert_eq!(
            simple(&mut v, LeafOp::Unlink, b"dir/file")
                .unwrap_err()
                .raw_os_error(),
            Some(libc::EROFS)
        );
        v.writable = true;
        assert_eq!(
            simple(&mut v, LeafOp::Unlink, b"dir/file").unwrap(),
            SimpleResult::Invalidated
        );
        assert_eq!(
            simple(&mut v, LeafOp::Rmdir, b"dir").unwrap(),
            SimpleResult::Invalidated
        );
        assert!(!v.root.join("dir").exists());
    }
    #[test]
    fn single_commit_and_projected_restore_exact_staged_version() {
        let mut v = View::new();
        v.put("source", b"original");
        v.put("dest", b"destination");
        let mut p = plan(&mut v, b"source", b"dest");
        let before = p.source_after_flush(&mut v, None).unwrap();
        assert!(p.source_after_flush(&mut v, None).is_err());
        let EntryStamp::File(before) = before else {
            panic!()
        };
        // Only a completed authorized restore may supply this exact result.
        v.put("source", b"projected fixture restored");
        let EntryStamp::File(staged) = v.stamp(b"source") else {
            panic!()
        };
        p.projected_replacement(before, staged).unwrap();
        assert!(p.projected_replacement(before, staged).is_err());
        let outcome = p.commit(&mut v).unwrap();
        assert_eq!(outcome.before, EntryStamp::File(before));
        assert_eq!(outcome.staged, EntryStamp::File(staged));
        assert_eq!(
            fs::read(v.root.join("dest")).unwrap(),
            b"projected fixture restored"
        );
        assert_eq!(v.mutations, 1);
    }
    #[test]
    fn preflush_source_is_bound_or_receipted() {
        let mut v = View::new();
        v.put("source", b"A");
        v.put("dest", b"B");
        let mut p = plan(&mut v, b"source", b"dest");
        v.put("source", b"host replaced before flush");
        assert_eq!(
            p.source_after_flush(&mut v, None)
                .unwrap_err()
                .raw_os_error(),
            Some(libc::EBUSY)
        );
        assert_eq!(v.mutations, 0);
        let mut p = plan(&mut v, b"source", b"dest");
        // Emulate the exact native committed version of an actual source
        // flush. The trusted controller will pass this commit receipt, not
        // a new stat guessed from an unverified path.
        v.put("source", b"approved flush");
        let EntryStamp::File(committed) = v.stamp(b"source") else {
            panic!()
        };
        assert_eq!(
            p.source_after_flush(&mut v, Some(committed)).unwrap(),
            EntryStamp::File(committed)
        );
        p.commit(&mut v).unwrap();
        assert_eq!(fs::read(v.root.join("dest")).unwrap(), b"approved flush");
    }

    #[test]
    fn changed_destination_and_changed_source_never_overwrite() {
        let mut v = View::new();
        v.put("source", b"A");
        v.put("dest", b"B");
        let mut p = plan(&mut v, b"source", b"dest");
        p.source_after_flush(&mut v, None).unwrap();
        v.put("dest", b"new destination");
        assert_eq!(
            p.commit(&mut v).unwrap_err().raw_os_error(),
            Some(libc::EBUSY)
        );
        assert_eq!(v.mutations, 0);
        let mut p = plan(&mut v, b"source", b"dest");
        p.source_after_flush(&mut v, None).unwrap();
        v.put("source", b"new source");
        assert_eq!(
            p.commit(&mut v).unwrap_err().raw_os_error(),
            Some(libc::EBUSY)
        );
        assert_eq!(fs::read(v.root.join("dest")).unwrap(), b"new destination");
        assert_eq!(v.mutations, 0);
    }
    #[test]
    fn parent_replacement_denied_even_with_original_pinned_fd() {
        let mut v = View::new();
        v.put("source/item", b"A");
        v.put("dest/item", b"B");
        let mut p = plan(&mut v, b"source/item", b"dest/item");
        p.source_after_flush(&mut v, None).unwrap();
        fs::rename(v.root.join("dest"), v.root.join("old")).unwrap();
        v.put("dest/item", b"new parent");
        assert_eq!(
            p.commit(&mut v).unwrap_err().raw_os_error(),
            Some(libc::EBUSY)
        );
        assert_eq!(fs::read(v.root.join("old/item")).unwrap(), b"B");
        assert_eq!(fs::read(v.root.join("dest/item")).unwrap(), b"new parent");
        assert_eq!(v.mutations, 0);
    }
    #[test]
    fn flags_tree_recheck_and_noop() {
        let mut v = View::new();
        v.put("source", b"A");
        v.put("dest", b"B");
        assert!(matches!(
            prepare_rename(&mut v, b"source", b"source", 0).unwrap(),
            PrepareRename::Noop
        ));
        assert_eq!(
            prepare_rename(&mut v, b"source", b"dest", 1)
                .err()
                .unwrap()
                .raw_os_error(),
            Some(libc::EEXIST)
        );
        assert!(prepare_rename(&mut v, b"source", b"dest", 2).is_err());
        v.put("tree/nested/hidden", b"private");
        assert!(prepare_rename(&mut v, b"tree", b"new-tree", 0).is_err());
        fs::remove_file(v.root.join("tree/nested/hidden")).unwrap();
        v.put("tree/nested/public", b"ok");
        let mut p = plan(&mut v, b"tree", b"new-tree");
        p.source_after_flush(&mut v, None).unwrap();
        v.put("tree/nested/hidden", b"private after prepare");
        assert!(p.commit(&mut v).is_err());
        assert!(v.root.join("tree/nested/hidden").exists());
        assert_eq!(v.mutations, 0);
        assert!(v.trees >= 3);
    }
}
