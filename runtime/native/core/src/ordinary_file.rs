//! Generation-owned ordinary project engine. It serves the bytes of a
//! pinned approved view. No external content index or foreign callback.
use super::{file_service as codec, mutation_io, split, HostShare, Meta};
use crate::{
    file_service_mutation::{self as mutation, ApprovedView, EntryStamp, LeafOp, PrepareRename},
    fuse::{self, Decoded},
    handle_lifecycle::{
        FileVersion, HandleTable, PinnedHandle, RenameDisposition, SharedHandle, MAX_HANDLES,
    },
    metadata::{self, MetaPlan},
    namespace::Namespace,
    open_file::MAX_EDIT,
    wire,
};
use codec::{
    errno_map, file_version, header, host, linux, opened, plan, share_version, sort_key, wide, word,
};
use std::{
    collections::HashMap,
    io,
    os::fd::AsFd,
    slice, str,
    sync::{Arc, Mutex},
};

fn err(code: i32) -> io::Error {
    io::Error::from_raw_os_error(code)
}
fn invalid() -> io::Error {
    err(libc::EINVAL)
}
fn stale() -> io::Error {
    err(libc::ESTALE)
}

struct Edit {
    handle: SharedHandle,
}
impl Edit {
    fn open(
        share: &mut HostShare,
        path: &str,
        writable: bool,
        truncate: bool,
        errors: &[i32; 256],
    ) -> io::Result<Self> {
        let v = file_version(HostShare::stat(share, path.as_bytes()).map_err(mutation_io)?)?;
        if writable {
            ApprovedView::allow_write(share, path.as_bytes(), false)?;
        }
        let (parent, leaf) = split(path.as_bytes());
        let dir = ApprovedView::directory(share, parent)?;
        let h = PinnedHandle::open(dir.as_fd(), leaf, path.as_bytes().to_vec(), v, writable)?;
        h.check()?;
        let mut edit = Self {
            handle: Arc::new(Mutex::new(h)),
        };
        if truncate {
            edit.resize(0, errors)?;
        }
        Ok(edit)
    }
    fn prepare(h: &mut PinnedHandle) -> io::Result<()> {
        if !h.writable() {
            return Err(err(libc::EBADF));
        }
        let visible = h.version().length;
        h.ensure_edit(true, visible);
        Ok(())
    }
    fn read(&self, offset: u64, out: &mut [u8], errors: &[i32; 256]) -> io::Result<usize> {
        let h = self.handle.lock().map_err(|_| err(libc::EIO))?;
        let mut p = plan(&h, errors)?;
        p.offset = offset;
        if let Some(state) = h.edit().filter(|s| s.state() >= 0) {
            return state.read(&p, out).map_err(host);
        }
        fuse::checked_read(&p, offset, out).map_err(host)
    }
    fn resize(&mut self, size: u64, errors: &[i32; 256]) -> io::Result<()> {
        let mut h = self.handle.lock().map_err(|_| err(libc::EIO))?;
        Self::prepare(&mut h)?;
        let p = plan(&h, errors)?;
        h.edit_mut()
            .ok_or_else(invalid)?
            .resize(&p, size.min(MAX_EDIT + 1))
            .map_err(host)
    }
    fn write(&mut self, offset: u64, data: &[u8], errors: &[i32; 256]) -> io::Result<()> {
        let mut h = self.handle.lock().map_err(|_| err(libc::EIO))?;
        Self::prepare(&mut h)?;
        let p = plan(&h, errors)?;
        if offset.saturating_add(data.len() as u64) > MAX_EDIT {
            return h
                .edit_mut()
                .ok_or_else(invalid)?
                .resize(&p, MAX_EDIT + 1)
                .map_err(host);
        }
        h.edit_mut()
            .ok_or_else(invalid)?
            .write(&p, offset, data)
            .map_err(host)
    }
    fn reopen(
        &mut self,
        h: &mut PinnedHandle,
        share: &mut HostShare,
        committed: FileVersion,
    ) -> io::Result<()> {
        h.close();
        let result = (|| {
            let path = h.path().ok_or_else(|| err(libc::EBUSY))?.to_vec();
            if ApprovedView::stat(share, &path)? != EntryStamp::File(committed) {
                return Err(err(libc::EBUSY));
            }
            if h.writable() {
                ApprovedView::allow_write(share, &path, false)?;
            }
            let (parent, leaf) = split(&path);
            let dir = ApprovedView::directory(share, parent)?;
            h.reopen(dir.as_fd(), leaf, committed)?;
            h.check()?;
            Ok(())
        })();
        if result.is_err() {
            h.close();
            h.detach();
        }
        result
    }
    fn flush(&mut self, share: &mut HostShare) -> io::Result<Option<FileVersion>> {
        let arc = Arc::clone(&self.handle);
        let mut h = arc.lock().map_err(|_| err(libc::EIO))?;
        if h.edit_state() == -2 {
            return Err(err(libc::EFBIG));
        }
        let Some(data) = h.edit().and_then(|s| s.pending()) else {
            return Ok(None);
        };
        let path = h.path().ok_or_else(|| err(libc::EBUSY))?.to_vec();
        let committed = file_version(
            share
                .replace(&path, share_version(h.version()), data)
                .map_err(mutation_io)?,
        )?;
        self.reopen(&mut h, share, committed)?;
        Ok(Some(committed))
    }
}

struct AttrReply {
    node: u64,
    unique: u64,
    kind: u8,
}
/// The native frame worker borrows this mount exclusively until join.
pub struct OrdinaryMount {
    #[cfg(test)]
    pub(crate) on_request: Option<fn()>,
    share: Box<HostShare>,
    namespace: *mut Namespace,
    owned_namespace: Option<Box<Namespace>>,
    handles: HandleTable,
    edits: HashMap<u64, Edit>,
    errors: [i32; 256],
}
impl OrdinaryMount {
    pub(crate) fn new_plain(share: HostShare) -> Box<Self> {
        let mut ns = Box::new(Namespace::new());
        let namespace = &mut *ns as *mut Namespace;
        Box::new(Self {
            share: Box::new(share),
            namespace,
            owned_namespace: Some(ns),
            #[cfg(test)]
            on_request: None,
            handles: HandleTable::default(),
            edits: HashMap::new(),
            errors: errno_map(),
        })
    }
    pub(crate) fn namespace_ptr(&self) -> *mut Namespace {
        self.namespace
    }
    pub(crate) fn writable(&self) -> bool {
        self.share.writable
    }
    pub(crate) fn owns_namespace(&self) -> bool {
        self.owned_namespace.is_some()
    }
    /// Immutable approved row evidence, not guest manifest data. Verify the
    /// exact historical optional-key codec against the already-pinned view.
    pub(crate) fn approved_row(
        &self,
        key: &str,
        name: &str,
        raw: &[u8],
    ) -> Option<serde_json::Value> {
        if !self.owns_namespace() || raw.len() > 16 * 1024 {
            return None;
        }
        let value = crate::strict_json::parse_utf8(raw).ok()?;
        let row = value.as_object()?;
        if row.len() < 4
            || row.len() > 7
            || row.keys().any(|k| {
                !matches!(
                    k.as_str(),
                    "key" | "path" | "device" | "inode" | "mode" | "filters" | "common"
                )
            })
            || row.get("common").is_some_and(|v|v!=true)
            || row.get("key")?.as_str()? != key
            || row.get("path")?.as_str()? != self.share.root.root.to_str()?
            || self.share.root.root.file_name()?.to_str()? != name
            || row.get("device")?.as_u64()? != self.share.root.identity.0
            || row.get("inode")?.as_u64()? != self.share.root.identity.1
            || (row.contains_key("filters") && !row.contains_key("mode"))
        {
            return None;
        }
        let mode = if let Some(mode) = row.get("mode") {
            mode.as_str()?
        } else {
            "read-only"
        };
        if mode
            != if self.writable() {
                "read-write"
            } else {
                "read-only"
            }
        {
            return None;
        }
        let flags = if let Some(filters) = row.get("filters") {
            let f = filters.as_object()?;
            if f.len() != 3 {
                return None;
            }
            u8::from(f.get("gitignore")?.as_bool()?)
                | (u8::from(f.get("lyraignore")?.as_bool()?) << 1)
                | (u8::from(f.get("private")?.as_bool()?) << 2)
        } else {
            7
        };
        if flags != self.share.flags {
            return None;
        }
        Some(value)
    }
    pub(crate) fn reset(&mut self) -> io::Result<()> {
        self.edits.clear();
        // Namespace object itself stays pinned to its stable catalog slot.
        unsafe {
            *self.namespace = Namespace::new();
        }
        self.handles.reset()
    }
    fn attr(
        &mut self,
        path: &str,
        stat: Meta,
        fh: Option<u64>,
        reply: AttrReply,
        out: &mut [u8],
    ) -> io::Result<usize> {
        let folder = stat.folder();
        let mut size = if folder {
            0
        } else {
            let temp = Edit::open(&mut self.share, path, false, false, &self.errors)?;
            let version = temp.handle.lock().map_err(|_| err(libc::EIO))?.version();
            if version != file_version(stat)? {
                return Err(err(libc::EBUSY));
            }
            version.length
        };
        if !folder {
            if let Some(edit) = fh.and_then(|id| self.edits.get(&id)) {
                let h = edit.handle.lock().map_err(|_| err(libc::EIO))?;
                if h.path() == Some(path.as_bytes()) && h.edit_state() >= 0 {
                    size = h.edit_state() as u64;
                }
            }
        }
        let (seconds, nanos) = if stat.mtime < 0 {
            (0, 0)
        } else {
            (stat.mtime as u64, stat.mtime_ns as u32)
        };
        Ok(metadata::render_wire(
            &MetaPlan {
                node: reply.node,
                unique: reply.unique,
                size,
                seconds,
                nanos,
                host_mode: stat.mode,
                folder: u8::from(folder),
                writable: u8::from(self.writable()),
                kind: reply.kind,
            },
            out,
        ))
    }
    fn entry(&mut self, path: &str, unique: u64, out: &mut [u8]) -> io::Result<usize> {
        let stat = self.share.stat(path.as_bytes()).map_err(mutation_io)?;
        let node = unsafe { &mut *self.namespace }
            .entry(path)
            .ok_or_else(|| err(libc::ENOMEM))?;
        self.attr(
            path,
            stat,
            None,
            AttrReply {
                node,
                unique,
                kind: 2,
            },
            out,
        )
    }
    fn open(&mut self, path: &str, flags: Option<u32>) -> io::Result<u64> {
        if self.handles.len() >= MAX_HANDLES {
            return Err(err(libc::ENOMEM));
        }
        let ns = unsafe { &mut *self.namespace };
        if let Some(flags) = flags {
            let edit = Edit::open(
                &mut self.share,
                path,
                flags & 3 != 0,
                flags & 512 != 0,
                &self.errors,
            )?;
            let id = ns.allocate().ok_or_else(|| err(libc::ENOMEM))?;
            self.handles.insert(id, Some(Arc::clone(&edit.handle)))?;
            self.edits.insert(id, edit);
            Ok(id)
        } else {
            let mut rows = self.share.names(path.as_bytes()).map_err(mutation_io)?;
            rows.sort_by_cached_key(|(name, folder)| (sort_key(name), *folder));
            let mut data = Vec::new();
            for (name, folder) in [(b".".to_vec(), true), (b"..".to_vec(), true)]
                .into_iter()
                .chain(rows)
            {
                data.extend_from_slice(&(name.len() as u32).to_le_bytes());
                data.push(u8::from(folder));
                data.extend_from_slice(&name);
            }
            let id = ns.open_dir(&data).ok_or_else(|| err(libc::ENOMEM))?;
            if let Err(e) = self.handles.insert(id, None) {
                ns.release_dir(id);
                return Err(e);
            }
            Ok(id)
        }
    }
    fn move_paths(&mut self, old: &str, new: Option<&str>) -> io::Result<()> {
        unsafe { &mut *self.namespace }.moved(old, new);
        self.handles.moved(old.as_bytes(), new.map(str::as_bytes))
    }
    fn rename(&mut self, old: &str, new: &str, flags: u32) -> io::Result<()> {
        let PrepareRename::Plan(mut p) =
            mutation::prepare_rename(&mut *self.share, old.as_bytes(), new.as_bytes(), flags)?
        else {
            return Ok(());
        };
        let ids = self.handles.at_path_ids(old.as_bytes())?;
        let mut flushed = None;
        for id in &ids {
            if let Some(v) = self
                .edits
                .get_mut(id)
                .ok_or_else(stale)?
                .flush(&mut self.share)?
            {
                flushed = Some(v);
            }
        }
        let before = p.source_after_flush(&mut *self.share, flushed)?;
        if let (Some(EntryStamp::File(existing)), EntryStamp::File(_)) = (p.destination(), before) {
            let dest = Edit::open(&mut self.share, new, false, false, &self.errors)?;
            if dest.handle.lock().map_err(|_| err(libc::EIO))?.version() != existing {
                return Err(err(libc::EBUSY));
            }
        }
        let result = p.commit(&mut *self.share)?;
        self.move_paths(new, None)?;
        self.move_paths(old, Some(new))?;
        if let (EntryStamp::File(before), EntryStamp::File(staged), EntryStamp::File(after)) =
            (result.before, result.staged, result.after)
        {
            for id in ids {
                let edit = self.edits.get_mut(&id).ok_or_else(stale)?;
                let arc = Arc::clone(&edit.handle);
                let mut h = arc.lock().map_err(|_| err(libc::EIO))?;
                if h.reconcile_rename(before, staged, after)? == RenameDisposition::Reopen {
                    edit.reopen(&mut h, &mut self.share, after)?;
                }
            }
        }
        Ok(())
    }
    fn require_file(&self, fh: u64) -> io::Result<()> {
        // An open descriptor must not outlive a replaced approved root,
        // even in the interval before the next owner observation.
        self.share.root.open().map_err(mutation_io)?;
        if self.handles.get(fh).map_err(|_| stale())?.is_none() {
            return Err(invalid());
        }
        if !self.edits.contains_key(&fh) {
            return Err(err(libc::EIO));
        }
        Ok(())
    }
    fn dispatch(
        &mut self,
        d: &Decoded,
        path: &str,
        target: Option<&str>,
        packet: &mut [u8],
        n: usize,
    ) -> io::Result<usize> {
        let mut count = 0;
        match d.op {
            1 => return self.entry(path, d.unique, packet),
            3 => {
                let body = &packet[40..n];
                if body.len() < 16 {
                    return Err(invalid());
                }
                let fh = if word(body, 0)? & 1 != 0 {
                    Some(wide(body, 8)?)
                } else {
                    None
                };
                let meta = self.share.stat(path.as_bytes()).map_err(mutation_io)?;
                return self.attr(
                    path,
                    meta,
                    fh,
                    AttrReply {
                        node: d.node,
                        unique: d.unique,
                        kind: 1,
                    },
                    packet,
                );
            }
            4 => {
                let body = &packet[40..n];
                ApprovedView::allow_write(&mut *self.share, path.as_bytes(), false)?;
                if body.len() < 24 {
                    return Err(invalid());
                }
                let valid = word(body, 0)?;
                if valid & 6 != 0 {
                    return Err(err(libc::EPERM));
                }
                let mode = if valid & 1 != 0 {
                    Some(word(body, 68)?)
                } else {
                    None
                };
                if valid & 8 != 0 {
                    let size = wide(body, 16)?;
                    if valid & 64 != 0 {
                        let fh = wide(body, 8)?;
                        self.require_file(fh)?;
                        let edit = self.edits.get_mut(&fh).ok_or_else(stale)?;
                        // A handle may only resize the exact path being authorized.
                        if edit.handle.lock().map_err(|_| err(libc::EIO))?.path()
                            != Some(path.as_bytes())
                        {
                            return Err(stale());
                        }
                        edit.resize(size, &self.errors)?;
                        edit.flush(&mut self.share)?;
                    } else {
                        let mut edit =
                            Edit::open(&mut self.share, path, true, false, &self.errors)?;
                        edit.resize(size, &self.errors)?;
                        edit.flush(&mut self.share)?;
                    }
                }
                if let Some(mode) = mode {
                    mutation::simple(&mut *self.share, LeafOp::Chmod { mode }, path.as_bytes())?;
                }
                let meta = self.share.stat(path.as_bytes()).map_err(mutation_io)?;
                return self.attr(
                    path,
                    meta,
                    None,
                    AttrReply {
                        node: d.node,
                        unique: d.unique,
                        kind: 1,
                    },
                    packet,
                );
            }
            8 | 9 | 10 | 11 | 35 => {
                let op = match d.op {
                    8 => LeafOp::Mknod { mode: d.mode },
                    9 => LeafOp::Mkdir { mode: d.mode },
                    10 => LeafOp::Unlink,
                    11 => LeafOp::Rmdir,
                    _ => LeafOp::Create { mode: d.mode },
                };
                mutation::simple(&mut *self.share, op, path.as_bytes())?;
                if matches!(d.op, 10 | 11) {
                    self.move_paths(path, None)?;
                } else {
                    let len = self.entry(path, d.unique, packet)?;
                    if d.op != 35 {
                        return Ok(len);
                    }
                    let fh = self.open(path, Some(d.flags))?;
                    opened(&mut packet[len..len + 16], fh);
                    count = len;
                }
            }
            12 | 45 => self.rename(path, target.ok_or_else(invalid)?, d.flags)?,
            14 | 27 => {
                let flags = if d.op == 14 {
                    Some(word(&packet[40..n], 0)?)
                } else {
                    None
                };
                opened(&mut packet[16..32], self.open(path, flags)?);
                count = 16;
            }
            15 => {
                self.require_file(d.fh)?;
                count = self.edits.get(&d.fh).ok_or_else(stale)?.read(
                    d.offset,
                    &mut packet[16..16 + d.size as usize],
                    &self.errors,
                )?;
            }
            16 => {
                self.require_file(d.fh)?;
                self.edits.get_mut(&d.fh).ok_or_else(stale)?.write(
                    d.offset,
                    &packet[80..n],
                    &self.errors,
                )?;
                packet[16..20].copy_from_slice(&d.size.to_le_bytes());
                packet[20..24].fill(0);
                count = 8;
            }
            18 | 20 | 25 | 29 | 30 => {
                let fh = wide(&packet[40..n], 0)?;
                self.handles.get(fh).map_err(|_| stale())?;
                let flushed = self
                    .edits
                    .get_mut(&fh)
                    .map_or(Ok(None), |edit| edit.flush(&mut self.share));
                if matches!(d.op, 18 | 29) {
                    self.edits.remove(&fh);
                    let released = self.handles.release(fh);
                    unsafe { &mut *self.namespace }.release_dir(fh);
                    flushed?;
                    released?;
                } else {
                    flushed?;
                }
            }
            28 => {
                // Known wrong-type file handle is EINVAL, unknown/released is ESTALE.
                self.handles.get(d.fh).map_err(|_| stale())?;
                return Err(invalid());
            } // valid directory snapshots handled natively before dispatch
            _ => return Err(err(libc::ENOSYS)),
        }
        Ok(header(packet, d.unique, 0, count))
    }
    /// The stock exchange has already decoded and routed this frame with the
    /// exact namespace. Copy routed names before mutating that namespace.
    pub(crate) unsafe fn request_routed(
        &mut self,
        d: &Decoded,
        packet: &mut [u8],
        size: usize,
    ) -> io::Result<usize> {
        if packet.len() != wire::LIMIT || !(40..=wire::LIMIT).contains(&size) {
            return Err(invalid());
        }
        unsafe fn route(p: *const u8, n: usize) -> io::Result<Option<String>> {
            if p.is_null() {
                return Ok(None);
            }
            Ok(Some(
                str::from_utf8(slice::from_raw_parts(p, n))
                    .map_err(|_| invalid())?
                    .to_owned(),
            ))
        }
        #[cfg(test)]
        if let Some(hook) = self.on_request {
            hook();
        }
        if d.error != 0 {
            return Ok(header(packet, d.unique, d.error, 0));
        }
        let path = route(d.path, d.path_len)?.unwrap_or_default();
        let target = route(d.target, d.target_len)?;
        let result = self.dispatch(d, &path, target.as_deref(), packet, size);
        Ok(result.unwrap_or_else(|e| header(packet, d.unique, linux(e), 0)))
    }
}

#[cfg(test)]
unsafe fn lyra_ordinary_mount_reset(ptr: *mut OrdinaryMount) -> i32 {
    ptr.as_mut().map_or(libc::EINVAL, |m| {
        m.reset()
            .err()
            .map_or(0, |e| e.raw_os_error().unwrap_or(libc::EIO))
    })
}
#[cfg(test)]
pub(crate) unsafe fn lyra_ordinary_mount_drop(ptr: *mut OrdinaryMount) {
    if !ptr.is_null() {
        drop(Box::from_raw(ptr));
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::{
        ffi::CString,
        fs,
        os::unix::{ffi::OsStrExt, fs::MetadataExt},
        path::PathBuf,
        ptr,
        sync::atomic::{AtomicU64, Ordering},
    };
    static NEXT: AtomicU64 = AtomicU64::new(1);
    pub(crate) struct Scratch(pub(crate) PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }
    pub(crate) unsafe fn scratch_mount(
        ns: *mut Namespace,
        writable: bool,
    ) -> (Scratch, *mut OrdinaryMount) {
        scratch_mount_named(ns, writable, "project")
    }
    pub(crate) unsafe fn scratch_mount_named(
        ns: *mut Namespace,
        writable: bool,
        name: &str,
    ) -> (Scratch, *mut OrdinaryMount) {
        let dir = std::env::temp_dir().join(format!(
            "lyra-ordinary-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        let dir = Scratch(dir.canonicalize().unwrap());
        let root = dir.0.join(name);
        let rules = dir.0.join("rules");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&rules).unwrap();
        fs::write(root.join("file"), b"fixture").unwrap();
        let meta = fs::metadata(&root).unwrap();
        let c = |p: &std::path::Path| CString::new(p.as_os_str().as_bytes()).unwrap();
        let (root, home, temp) = (c(&root), c(&dir.0), c(&rules));
        let cfg = super::super::Config {
            root: root.as_ptr(),
            home: home.as_ptr(),
            temp: temp.as_ptr(),
            git: c"/usr/bin/git".as_ptr(),
            path: c"/usr/bin:/bin".as_ptr(),
            dev: meta.dev(),
            ino: meta.ino(),
            flags: 4,
            writable: u8::from(writable),
            preview: 0,
        };
        let mut share = ptr::null_mut();
        assert_eq!(super::super::lyra_share_new(&cfg, &mut share), 0);
        let mut engine = OrdinaryMount::new_plain(*Box::from_raw(share));
        if !ns.is_null() {
            engine.owned_namespace = None;
            engine.namespace = ns;
        }
        let mount = Box::into_raw(engine);
        (dir, mount)
    }
    unsafe fn call(mount: &mut OrdinaryMount, op: u32, node: u64, body: &[u8]) -> Vec<u8> {
        let mut packet = vec![0; wire::LIMIT];
        let n = 40 + body.len();
        packet[..4].copy_from_slice(&(n as u32).to_le_bytes());
        packet[4..8].copy_from_slice(&op.to_le_bytes());
        packet[8..16].copy_from_slice(&23u64.to_le_bytes());
        packet[16..24].copy_from_slice(&node.to_le_bytes());
        packet[40..n].copy_from_slice(body);
        let mut d = fuse::decode(&packet[..n]);
        let ns = &mut *mount.namespace;
        let size = if let Some(size) = ns.fast_reply(&d, &mut packet, n) {
            size
        } else {
            ns.route(&mut d, &packet[..n]);
            mount.request_routed(&d, &mut packet, n).unwrap()
        };
        packet.truncate(size);
        packet
    }
    #[test]
    fn ordinary_raw_pinned_write_commit_and_release() {
        unsafe {
            let mut ns = Box::new(Namespace::new());
            let (scratch, engine) = scratch_mount(&mut *ns, true);
            let m = &mut *engine;
            let response = call(m, 1, 1, b"file\0");
            assert_eq!(word(&response, 4).unwrap(), 0);
            let node = wide(&response, 16).unwrap();
            let response = call(m, 14, node, &[2, 0, 0, 0, 0, 0, 0, 0]);
            let fh = wide(&response, 16).unwrap();
            let mut write = vec![0; 42];
            write[..8].copy_from_slice(&fh.to_le_bytes());
            write[8..16].copy_from_slice(&7u64.to_le_bytes());
            write[16..20].copy_from_slice(&2u32.to_le_bytes());
            write[40..].copy_from_slice(b"!!");
            assert_eq!(word(&call(m, 16, node, &write), 4).unwrap(), 0);
            assert_eq!(
                fs::read(scratch.0.join("project/file")).unwrap(),
                b"fixture"
            );
            assert_eq!(word(&call(m, 25, node, &fh.to_le_bytes()), 4).unwrap(), 0);
            assert_eq!(
                fs::read(scratch.0.join("project/file")).unwrap(),
                b"fixture!!"
            );
            assert_eq!(word(&call(m, 18, node, &fh.to_le_bytes()), 4).unwrap(), 0);
            assert_eq!(
                word(&call(m, 25, node, &fh.to_le_bytes()), 4).unwrap() as i32,
                -116
            );
            assert_eq!(lyra_ordinary_mount_reset(engine), 0);
            lyra_ordinary_mount_drop(engine);
        }
    }
    #[test]
    fn ordinary_malformed_bodies_and_wrong_handle_type_match_wire_errors() {
        unsafe {
            let mut ns = Box::new(Namespace::new());
            let (_scratch, engine) = scratch_mount(&mut *ns, true);
            let m = &mut *engine;
            let response = call(m, 1, 1, b"file\0");
            let node = wide(&response, 16).unwrap();
            let errcode = |r: Vec<u8>| word(&r, 4).unwrap() as i32;
            assert_eq!(errcode(call(m, 3, node, &[0; 4])), -22);
            assert_eq!(errcode(call(m, 4, node, &[0; 4])), -22);
            let dir = wide(&call(m, 27, 1, &[0; 8]), 16).unwrap();
            let file = wide(&call(m, 14, node, &[0; 8]), 16).unwrap();
            let mut io = vec![0; 40];
            io[..8].copy_from_slice(&dir.to_le_bytes());
            assert_eq!(errcode(call(m, 15, 1, &io)), -22);
            assert_eq!(errcode(call(m, 16, 1, &io)), -22);
            io[..8].copy_from_slice(&file.to_le_bytes());
            assert_eq!(errcode(call(m, 28, node, &io)), -22);
            io[..8].copy_from_slice(&999999u64.to_le_bytes());
            assert_eq!(errcode(call(m, 28, node, &io)), -116);
            lyra_ordinary_mount_drop(engine);
        }
    }
    #[test]
    fn ordinary_catalog_requires_exact_binding_and_rejects_rebind() {
        unsafe {
            let mut ns = Box::new(Namespace::new());
            let mut other = Box::new(Namespace::new());
            let (_scratch, engine) = scratch_mount(&mut *ns, false);
            let (_second, second) = scratch_mount(&mut *other, false);
            let cat = crate::mount_catalog::lyra_mount_catalog_new(0);
            let key = b"aaaaaaaaaaaaaaaa";
            let name = b"fixture";
            assert_eq!(
                crate::mount_catalog::lyra_mount_catalog_append(
                    cat,
                    key.as_ptr(),
                    16,
                    name.as_ptr(),
                    name.len(),
                    0,
                    0,
                    &mut *ns
                ),
                0
            );
            assert!(!(*cat).activate(false));
            assert!(
                crate::mount_catalog::lyra_mount_catalog_bind_ordinary(
                    cat,
                    key.as_ptr(),
                    16,
                    second
                ) < 0
            );
            assert_eq!(
                crate::mount_catalog::lyra_mount_catalog_bind_ordinary(
                    cat,
                    key.as_ptr(),
                    16,
                    engine
                ),
                0
            );
            assert!((*cat).activate(false));
            assert!(
                crate::mount_catalog::lyra_mount_catalog_bind_ordinary(
                    cat,
                    key.as_ptr(),
                    16,
                    engine
                ) < 0
            );
            assert!(
                crate::mount_catalog::lyra_mount_catalog_append(
                    cat,
                    b"bbbbbbbbbbbbbbbb".as_ptr(),
                    16,
                    b"other".as_ptr(),
                    5,
                    0,
                    0,
                    &mut *other
                ) < 0
            );
            assert_eq!(
                crate::mount_catalog::lyra_mount_catalog_append_ordinary(
                    cat,
                    b"bbbbbbbbbbbbbbbb".as_ptr(),
                    16,
                    b"other".as_ptr(),
                    5,
                    0,
                    second
                ),
                1
            );
            crate::mount_catalog::lyra_mount_catalog_drop(cat);
            lyra_ordinary_mount_drop(engine);
            lyra_ordinary_mount_drop(second);
        }
    }
}
