//! Native ownership for an already-approved open file. It accepts one leaf
//! name and a controller-approved directory descriptor/version; it does not
//! decide which project/path may be opened, project file contents, or commit.
//! Projected content and dynamic skill visibility remain caller policy.
use crate::open_file::OpenFile;
use std::{
    collections::HashMap,
    ffi::CString,
    fs::{File, Metadata},
    io,
    os::{
        fd::{AsRawFd, BorrowedFd, FromRawFd, RawFd},
        unix::fs::{FileExt, MetadataExt},
    },
    sync::{Arc, Mutex},
};

pub const MAX_HANDLES: usize = 1024;
pub const MAX_EDIT: u64 = 64 * 1024 * 1024;

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub struct FileVersion {
    pub dev: u64,
    pub ino: u64,
    pub length: u64,
    pub mtime: i64,
    pub mtime_ns: i64,
    pub ctime: i64,
    pub ctime_ns: i64,
    pub mode: u32,
}

fn err(n: i32) -> io::Error {
    io::Error::from_raw_os_error(n)
}

impl FileVersion {
    pub fn from_metadata(m: &Metadata) -> Option<Self> {
        (m.is_file() && m.nlink() == 1).then_some(Self {
            dev: m.dev(),
            ino: m.ino(),
            length: m.len(),
            mtime: m.mtime(),
            mtime_ns: m.mtime_nsec(),
            ctime: m.ctime(),
            ctime_ns: m.ctime_nsec(),
            mode: m.mode() & 0o7777,
        })
    }

    /// A rename can change ctime without changing the opened file's data,
    /// identity, mtime or mode. Other differences cannot be adopted.
    pub fn same_except_ctime(self, rhs: Self) -> bool {
        (
            self.dev,
            self.ino,
            self.length,
            self.mtime,
            self.mtime_ns,
            self.mode,
        ) == (
            rhs.dev,
            rhs.ino,
            rhs.length,
            rhs.mtime,
            rhs.mtime_ns,
            rhs.mode,
        )
    }
}

fn leaf(name: &[u8]) -> io::Result<CString> {
    if name.is_empty() || name == b"." || name == b".." || name.contains(&b'/') {
        return Err(err(libc::EINVAL));
    }
    CString::new(name).map_err(|_| err(libc::EINVAL))
}

pub struct PinnedHandle {
    file: Option<File>,
    version: FileVersion,
    path: Option<Vec<u8>>,
    writable: bool,
    // Ordinary host adapter edit state belongs to this exact descriptor.
    // Synthetic fixture edits remain their existing separate Rust type.
    edit: Option<Box<OpenFile>>,
}

impl PinnedHandle {
    /// The caller authorizes the leaf and holds the parent directory until
    /// return. The opened FD must match the exact known single-link version.
    pub fn open(
        parent: BorrowedFd<'_>,
        name: &[u8],
        path: Vec<u8>,
        expected: FileVersion,
        writable: bool,
    ) -> io::Result<Self> {
        let name = leaf(name)?;
        let raw = unsafe {
            libc::openat(
                parent.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
            )
        };
        if raw < 0 {
            return Err(io::Error::last_os_error());
        }
        let file = unsafe { File::from_raw_fd(raw) };
        let handle = Self {
            file: Some(file),
            version: expected,
            path: Some(path),
            writable,
            edit: None,
        };
        handle.check()?;
        Ok(handle)
    }

    pub fn version(&self) -> FileVersion {
        self.version
    }

    pub fn path(&self) -> Option<&[u8]> {
        self.path.as_deref()
    }

    pub(crate) fn writable(&self) -> bool {
        self.writable
    }

    pub(crate) fn ensure_edit(&mut self, raw: bool, visible: u64) -> &mut OpenFile {
        self.edit
            .get_or_insert_with(|| Box::new(OpenFile::new(self.writable, raw, visible)))
    }
    pub(crate) fn edit(&self) -> Option<&OpenFile> {
        self.edit.as_deref()
    }
    pub(crate) fn edit_mut(&mut self) -> Option<&mut OpenFile> {
        self.edit.as_deref_mut()
    }
    pub(crate) fn edit_state(&self) -> i64 {
        self.edit().map_or(-1, OpenFile::state)
    }
    pub(crate) fn edit_ptr(&mut self) -> *mut OpenFile {
        self.edit_mut()
            .map_or(std::ptr::null_mut(), |edit| edit as *mut OpenFile)
    }

    /// For an existing synchronous native read plan or the existing approved
    /// projection reader. Caller keeps the handle alive and does not close it
    /// until that synchronous operation returns.
    pub fn fd(&self) -> io::Result<RawFd> {
        Ok(self
            .file
            .as_ref()
            .ok_or_else(|| err(libc::EBADF))?
            .as_raw_fd())
    }

    pub fn check(&self) -> io::Result<()> {
        let file = self.file.as_ref().ok_or_else(|| err(libc::EBADF))?;
        let current = FileVersion::from_metadata(&file.metadata()?);
        if current == Some(self.version) {
            Ok(())
        } else {
            Err(err(libc::EBUSY))
        }
    }

    /// Native path-only projection reads from this existing approved
    /// descriptor. Keep exact version checks on both sides, including
    /// partial blocks and interrupted read retries in the caller.
    pub(crate) fn read_at_checked(&self, offset: u64, out: &mut [u8]) -> io::Result<usize> {
        self.check()?;
        let n = self
            .file
            .as_ref()
            .ok_or_else(|| err(libc::EBADF))?
            .read_at(out, offset)?;
        self.check()?;
        Ok(n)
    }

    /// Exact original raw bytes for the already-authorized projected edit.
    /// No new projection/identity substitution logic is performed here.
    pub fn snapshot_for_edit(&self) -> io::Result<Vec<u8>> {
        if self.version.length > MAX_EDIT {
            return Err(err(libc::EFBIG));
        }
        self.check()?;
        let file = self.file.as_ref().ok_or_else(|| err(libc::EBADF))?;
        let size = self.version.length as usize;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(size)
            .map_err(|_| err(libc::ENOMEM))?;
        bytes.resize(size, 0);
        let mut start = 0usize;
        while start < size {
            match file.read_at(&mut bytes[start..], start as u64) {
                Ok(0) => return Err(err(libc::EBUSY)),
                Ok(n) => start += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
        self.check()?;
        Ok(bytes)
    }

    pub fn close(&mut self) {
        self.edit = None;
        self.file = None;
    }

    pub fn detach(&mut self) {
        self.path = None;
    }

    /// Detach deleted/replaced destinations; keep descendant paths only for
    /// actual source moves. This does not open or authorize the new path.
    pub fn moved(&mut self, old: &[u8], new: Option<&[u8]>) {
        let Some(path) = self.path.as_ref() else {
            return;
        };
        let Some(suffix) = path.strip_prefix(old) else {
            return;
        };
        if !suffix.is_empty() && suffix.first() != Some(&b'/') {
            return;
        }
        self.path = new.map(|name| [name, suffix].concat());
    }

    /// Only the controller-verified exact committed replacement may become
    /// a subsequent write base. The previous descriptor is dropped first;
    /// failure detaches the handle, never adopting a competing host write.
    pub fn reopen(
        &mut self,
        parent: BorrowedFd<'_>,
        name: &[u8],
        committed: FileVersion,
    ) -> io::Result<()> {
        let path = self.path.take().ok_or_else(|| err(libc::EBUSY))?;
        self.close();
        match Self::open(parent, name, path, committed, self.writable) {
            Ok(next) => {
                *self = next;
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    /// Reconcile an already-authorized rename using exact before/staged/after
    /// metadata. An intervening replacement cannot be adopted as the old
    /// descriptor. Projected save-by-rename may need a fresh authorized open.
    pub fn reconcile_rename(
        &mut self,
        before: FileVersion,
        staged: FileVersion,
        after: FileVersion,
    ) -> io::Result<RenameDisposition> {
        if self.version != before || !staged.same_except_ctime(after) {
            return Ok(RenameDisposition::Unchanged);
        }
        if staged != before {
            return Ok(RenameDisposition::Reopen);
        }
        // The authorized rename has already committed. A later host edit
        // cannot become this descriptor's base, but it must not make the
        // successful rename look as if it never occurred. Leave the old
        // version sticky; the next read/edit will fail its usual check.
        let current = self
            .file
            .as_ref()
            .and_then(|f| f.metadata().ok())
            .and_then(|m| FileVersion::from_metadata(&m));
        if current != Some(after) {
            return Ok(RenameDisposition::Unchanged);
        }
        self.version = after;
        Ok(RenameDisposition::Adopted)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenameDisposition {
    Unchanged,
    Adopted,
    Reopen,
}

pub type SharedHandle = Arc<Mutex<PinnedHandle>>;

/// One mount's per-FUSE-handle registry. Every ordinary adapter callback
/// has one bounded native-assigned slot; its Python object is a retained
/// reference only, never a competing handle-ID map. Fixture users keep the
/// same existing insert/get interface without adapter slots.
#[derive(Default)]
pub struct HandleTable {
    entries: HashMap<u64, Entry>,
    order: Vec<u64>,
}
struct Entry {
    file: Option<SharedHandle>,
    adapter: Option<usize>,
}

impl HandleTable {
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn insert_entry(
        &mut self,
        fh: u64,
        file: Option<SharedHandle>,
        adapter: Option<usize>,
    ) -> io::Result<()> {
        if self.entries.contains_key(&fh)
            || file.as_ref().is_some_and(|new| {
                self.entries
                    .values()
                    .filter_map(|entry| entry.file.as_ref())
                    .any(|old| Arc::ptr_eq(old, new))
            })
        {
            return Err(err(libc::EINVAL));
        }
        if self.entries.len() >= MAX_HANDLES {
            return Err(err(libc::ENOMEM));
        }
        self.entries.insert(fh, Entry { file, adapter });
        self.order.push(fh);
        Ok(())
    }
    pub fn insert(&mut self, fh: u64, file: Option<SharedHandle>) -> io::Result<()> {
        self.insert_entry(fh, file, None)
    }

    pub(crate) fn insert_adapter(
        &mut self,
        fh: u64,
        file: Option<SharedHandle>,
    ) -> io::Result<usize> {
        if self.entries.len() >= MAX_HANDLES {
            return Err(err(libc::ENOMEM));
        }
        let mut occupied = [false; MAX_HANDLES];
        for entry in self.entries.values() {
            if let Some(slot) = entry.adapter {
                occupied[slot] = true
            }
        }
        let slot = occupied
            .iter()
            .position(|v| !*v)
            .ok_or_else(|| err(libc::ENOMEM))?;
        self.insert_entry(fh, file, Some(slot))?;
        Ok(slot)
    }
    pub(crate) fn adapter_slot(&self, fh: u64) -> io::Result<usize> {
        self.entries
            .get(&fh)
            .and_then(|e| e.adapter)
            .ok_or_else(|| err(libc::EBADF))
    }
    pub(crate) fn adapter_ids(&self) -> Vec<u64> {
        self.order
            .iter()
            .copied()
            .filter(|fh| self.entries.get(fh).is_some_and(|e| e.adapter.is_some()))
            .collect()
    }

    pub(crate) fn open_adapter(
        &mut self,
        ns: &mut crate::namespace::Namespace,
        file: Option<SharedHandle>,
        directory: Option<&[u8]>,
    ) -> io::Result<(u64, usize)> {
        if self.entries.len() >= MAX_HANDLES {
            return Err(err(libc::ENOMEM));
        }
        if directory.is_some() && file.is_some() {
            return Err(err(libc::EINVAL));
        }
        let fh = if let Some(rows) = directory {
            ns.open_dir(rows)
        } else {
            ns.allocate()
        }
        .ok_or_else(|| err(libc::ENOMEM))?;
        match self.insert_adapter(fh, file) {
            Ok(slot) => Ok((fh, slot)),
            Err(problem) => {
                ns.release_dir(fh);
                Err(problem)
            }
        }
    }
    pub fn get(&self, fh: u64) -> io::Result<Option<SharedHandle>> {
        self.entries
            .get(&fh)
            .map(|entry| entry.file.clone())
            .ok_or_else(|| err(libc::EBADF))
    }
    pub fn release(&mut self, fh: u64) -> io::Result<()> {
        let entry = self.entries.remove(&fh).ok_or_else(|| err(libc::EBADF))?;
        self.order.retain(|id| *id != fh);
        if let Some(handle) = entry.file {
            match handle.lock() {
                Ok(mut guard) => guard.close(),
                Err(poison) => {
                    poison.into_inner().close();
                    return Err(err(libc::EIO));
                }
            }
        }
        Ok(())
    }
    pub(crate) fn release_adapter(
        &mut self,
        ns: &mut crate::namespace::Namespace,
        fh: u64,
    ) -> io::Result<()> {
        self.adapter_slot(fh)?;
        let result = self.release(fh);
        ns.release_dir(fh);
        result
    }
    pub fn moved(&self, old: &[u8], new: Option<&[u8]>) -> io::Result<()> {
        for handle in self
            .order
            .iter()
            .filter_map(|fh| self.entries.get(fh).and_then(|e| e.file.as_ref()))
        {
            handle.lock().map_err(|_| err(libc::EIO))?.moved(old, new);
        }
        Ok(())
    }
    pub(crate) fn moved_adapter(
        &self,
        ns: &mut crate::namespace::Namespace,
        old: &str,
        new: Option<&str>,
    ) -> io::Result<()> {
        ns.moved(old, new);
        self.moved(old.as_bytes(), new.map(str::as_bytes))
    }
    /// Exactly source-file handles for the existing authorized rename.
    pub fn at_path_ids(&self, path: &[u8]) -> io::Result<Vec<u64>> {
        let mut out = Vec::new();
        for fh in &self.order {
            if let Some(handle) = self.entries.get(fh).and_then(|e| e.file.as_ref()) {
                if handle.lock().map_err(|_| err(libc::EIO))?.path() == Some(path) {
                    out.push(*fh)
                }
            }
        }
        Ok(out)
    }
    #[cfg(test)]
    pub fn at_path(&self, path: &[u8]) -> io::Result<Vec<SharedHandle>> {
        self.at_path_ids(path)?
            .into_iter()
            .map(|fh| self.get(fh)?.ok_or_else(|| err(libc::EIO)))
            .collect()
    }
    pub fn reset(&mut self) -> io::Result<()> {
        let entries = std::mem::take(&mut self.entries);
        self.order.clear();
        let mut failed = false;
        for handle in entries.into_values().filter_map(|e| e.file) {
            match handle.lock() {
                Ok(mut guard) => guard.close(),
                Err(poison) => {
                    poison.into_inner().close();
                    failed = true;
                }
            }
        }
        if failed {
            Err(err(libc::EIO))
        } else {
            Ok(())
        }
    }
    pub(crate) fn reset_adapter(&mut self, ns: &mut crate::namespace::Namespace) -> io::Result<()> {
        let result = self.reset();
        *ns = crate::namespace::Namespace::new();
        result
    }
}

impl Drop for HandleTable {
    fn drop(&mut self) {
        let _ = self.reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        os::{fd::AsFd, unix::fs::symlink},
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };
    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "lyra-handle-fixture-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
        fn dir(&self) -> File {
            File::open(&self.0).unwrap()
        }
        fn version(&self, name: &str) -> FileVersion {
            FileVersion::from_metadata(&fs::symlink_metadata(self.0.join(name)).unwrap()).unwrap()
        }
        fn put(&self, name: &str, data: &[u8]) -> FileVersion {
            fs::write(self.0.join(name), data).unwrap();
            self.version(name)
        }
        fn open(&self, name: &str, writable: bool) -> PinnedHandle {
            PinnedHandle::open(
                self.dir().as_fd(),
                name.as_bytes(),
                name.as_bytes().to_vec(),
                self.version(name),
                writable,
            )
            .unwrap()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn native_adapter_allocation_release_and_failed_directory() {
        let f = Fixture::new();
        f.put("file", b"fixture");
        let file = Arc::new(Mutex::new(f.open("file", true)));
        let mut table = HandleTable::default();
        let mut ns = crate::namespace::Namespace::new();
        let (id, slot) = table
            .open_adapter(&mut ns, Some(file.clone()), None)
            .unwrap();
        assert_eq!(slot, 0);
        assert!(table.open_adapter(&mut ns, None, Some(b"bad")).is_err());
        assert_eq!(table.adapter_ids(), vec![id]);
        file.lock()
            .unwrap()
            .ensure_edit(false, 7)
            .seed(b"pending")
            .unwrap();
        table.release_adapter(&mut ns, id).unwrap();
        assert_eq!(file.lock().unwrap().edit_state(), -1);
        assert!(table.adapter_slot(id).is_err());
        let next = table.open_adapter(&mut ns, None, None).unwrap();
        assert_ne!(id, next.0);
        assert_eq!(next.1, slot);
        assert!(table.release_adapter(&mut ns, id).is_err());
        assert_eq!(table.adapter_ids(), vec![next.0]);
        table.reset_adapter(&mut ns).unwrap();
        assert!(table.adapter_ids().is_empty());
        assert_eq!(fs::read(f.0.join("file")).unwrap(), b"fixture");
    }

    #[test]
    fn exact_descriptor_and_leaf_scope_close() {
        let f = Fixture::new();
        let version = f.put("item", b"fixture");
        let parent = f.dir();
        let mut opened =
            PinnedHandle::open(parent.as_fd(), b"item", b"item".to_vec(), version, true).unwrap();
        assert_eq!(opened.snapshot_for_edit().unwrap(), b"fixture");
        assert_eq!(opened.path(), Some(b"item".as_slice()));
        assert!(opened.writable());
        for leaf in [
            b"".as_slice(),
            b".",
            b"..",
            b"../item",
            b"dir/item",
            b"item\0tail",
        ] {
            assert!(
                PinnedHandle::open(parent.as_fd(), leaf, leaf.to_vec(), version, false).is_err()
            );
        }
        symlink(f.0.join("item"), f.0.join("alias")).unwrap();
        assert!(
            PinnedHandle::open(parent.as_fd(), b"alias", b"alias".to_vec(), version, false)
                .is_err()
        );
        fs::rename(f.0.join("item"), f.0.join("old")).unwrap();
        f.put("item", b"replacement");
        assert!(
            PinnedHandle::open(parent.as_fd(), b"item", b"item".to_vec(), version, false).is_err()
        );
        opened.close();
        opened.close();
        assert_eq!(opened.fd().unwrap_err().raw_os_error(), Some(libc::EBADF));
        assert_eq!(
            opened.check().unwrap_err().raw_os_error(),
            Some(libc::EBADF)
        );
    }

    #[test]
    fn hardlink_and_concurrent_write_invalidate_open_version() {
        let f = Fixture::new();
        f.put("file", b"before");
        let a = f.open("file", true);
        let b = f.open("file", true);
        fs::hard_link(f.0.join("file"), f.0.join("duplicate")).unwrap();
        assert_eq!(a.check().unwrap_err().raw_os_error(), Some(libc::EBUSY));
        assert_eq!(
            b.snapshot_for_edit().unwrap_err().raw_os_error(),
            Some(libc::EBUSY)
        );
        fs::remove_file(f.0.join("duplicate")).unwrap();
        let a = f.open("file", true);
        let b = f.open("file", true);
        let path = f.0.join("file");
        std::thread::spawn(move || fs::write(path, b"changed length").unwrap())
            .join()
            .unwrap();
        assert_eq!(a.check().unwrap_err().raw_os_error(), Some(libc::EBUSY));
        assert_eq!(b.check().unwrap_err().raw_os_error(), Some(libc::EBUSY));
    }

    #[test]
    fn ctime_only_rename_and_safe_reopen() {
        let f = Fixture::new();
        let before = f.put("item", b"before");
        let mut handle = f.open("item", true);
        fs::rename(f.0.join("item"), f.0.join("renamed")).unwrap();
        let after = f.version("renamed");
        handle.moved(b"item", Some(b"renamed"));
        assert_eq!(
            handle.reconcile_rename(before, before, after).unwrap(),
            RenameDisposition::Adopted
        );
        assert!(handle.check().is_ok());
        let staged = f.put("stage", b"saved");
        fs::rename(f.0.join("stage"), f.0.join("renamed")).unwrap();
        let committed = f.version("renamed");
        assert_eq!(
            handle.reconcile_rename(after, staged, committed).unwrap(),
            RenameDisposition::Reopen
        );
        handle
            .reopen(f.dir().as_fd(), b"renamed", committed)
            .unwrap();
        assert_eq!(handle.snapshot_for_edit().unwrap(), b"saved");
        f.put("renamed", b"racing host writer");
        assert!(handle
            .reopen(f.dir().as_fd(), b"renamed", committed)
            .is_err());
        assert_eq!(handle.path(), None);
        assert!(handle.fd().is_err());
    }

    #[test]
    fn table_handles_keep_order_and_detach_by_component() {
        let f = Fixture::new();
        f.put("source", b"A");
        f.put("dest", b"B");
        f.put("sibling", b"C");
        let make = |name| Arc::new(Mutex::new(f.open(name, true)));
        let first = make("source");
        let second = make("source");
        let dest = make("dest");
        let sibling = make("sibling");
        sibling.lock().unwrap().path = Some(b"source-sibling".to_vec());
        let nested = make("source");
        nested.lock().unwrap().path = Some(b"source/nested".to_vec());
        let mut table = HandleTable::default();
        for (fh, v) in [
            (7, &first),
            (2, &second),
            (9, &dest),
            (3, &sibling),
            (8, &nested),
        ] {
            table.insert(fh, Some(Arc::clone(v))).unwrap();
        }
        table.insert(99, None).unwrap();
        assert!(table.insert(100, Some(Arc::clone(&first))).is_err());
        assert!(table.insert(99, None).is_err());
        let at = table.at_path(b"source").unwrap();
        assert_eq!(at.len(), 2);
        assert!(Arc::ptr_eq(&at[0], &first));
        assert!(Arc::ptr_eq(&at[1], &second));
        table.moved(b"dest", None).unwrap();
        table.moved(b"source", Some(b"dest")).unwrap();
        assert_eq!(dest.lock().unwrap().path(), None);
        assert_eq!(first.lock().unwrap().path(), Some(b"dest".as_slice()));
        assert_eq!(
            nested.lock().unwrap().path(),
            Some(b"dest/nested".as_slice())
        );
        assert_eq!(
            sibling.lock().unwrap().path(),
            Some(b"source-sibling".as_slice())
        );
        table.release(7).unwrap();
        assert!(first.lock().unwrap().fd().is_err());
        assert!(second.lock().unwrap().fd().is_ok());
        assert!(table.get(7).is_err());
        table.reset().unwrap();
        assert!(table.is_empty());
        assert!(second.lock().unwrap().fd().is_err());
    }

    #[test]
    fn release_waits_for_inflight_owned_descriptor() {
        let f = Fixture::new();
        f.put("file", b"data");
        let handle = Arc::new(Mutex::new(f.open("file", false)));
        let mut table = HandleTable::default();
        table.insert(1, Some(Arc::clone(&handle))).unwrap();
        let guard = handle.lock().unwrap();
        let (began_tx, began_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || {
            began_tx.send(()).unwrap();
            table.release(1).unwrap();
            done_tx.send(()).unwrap();
        });
        began_rx.recv().unwrap();
        assert!(done_rx.try_recv().is_err());
        assert_eq!(guard.snapshot_for_edit().unwrap(), b"data");
        drop(guard);
        done_rx.recv().unwrap();
        reader.join().unwrap();
        assert!(handle.lock().unwrap().fd().is_err());
    }

    #[test]
    fn initial_hardlink_and_nonregular_file_refused() {
        let f = Fixture::new();
        let version = f.put("item", b"regular");
        fs::hard_link(f.0.join("item"), f.0.join("hard")).unwrap();
        let dir = f.dir();
        assert_eq!(
            PinnedHandle::open(dir.as_fd(), b"item", b"item".to_vec(), version, false)
                .err()
                .unwrap()
                .raw_os_error(),
            Some(libc::EBUSY)
        );
        fs::create_dir(f.0.join("folder")).unwrap();
        assert!(
            PinnedHandle::open(dir.as_fd(), b"folder", b"folder".to_vec(), version, false).is_err()
        );
        let path = CString::new(f.0.join("pipe").as_os_str().as_encoded_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
        // O_NONBLOCK prevents waiting on a FIFO replaced between stat and open.
        assert!(
            PinnedHandle::open(dir.as_fd(), b"pipe", b"pipe".to_vec(), version, false).is_err()
        );
    }

    #[test]
    fn large_snapshot_limit_and_table_limit() {
        let f = Fixture::new();
        f.put("huge", b"");
        File::options()
            .write(true)
            .open(f.0.join("huge"))
            .unwrap()
            .set_len(MAX_EDIT + 1)
            .unwrap();
        let handle = f.open("huge", true);
        assert_eq!(
            handle.snapshot_for_edit().unwrap_err().raw_os_error(),
            Some(libc::EFBIG)
        );
        let mut table = HandleTable::default();
        for fh in 1..=MAX_HANDLES {
            table.insert(fh as u64, None).unwrap();
        }
        assert_eq!(table.len(), MAX_HANDLES);
        assert_eq!(
            table
                .insert((MAX_HANDLES + 1) as u64, None)
                .unwrap_err()
                .raw_os_error(),
            Some(libc::ENOMEM)
        );
    }
}
