//! Direct same-process Linux FUSE 7.31 for explicitly admitted disposable
//! raw, legitimate project-path-only or managed skill fixtures. Ordinary
//! production HostText projection/inverse is intentionally not admitted. A trusted controller must explicitly admit an
//! existing pinned synthetic root, not a path or policy chosen by a guest.
//! Uses the existing HostShare, namespace, handle, edit, metadata, transport,
//! atomic mutation and commit primitives; no new filesystem authority.
use super::{mutation_io, Config, HostShare, Meta, Version};
use crate::{
    file_service_mutation::{self as mutation, ApprovedView, EntryStamp, LeafOp, PrepareRename},
    fuse::{self, ReadPlan},
    handle_lifecycle::{
        FileVersion, HandleTable, PinnedHandle, RenameDisposition, SharedHandle, MAX_HANDLES,
    },
    metadata::{self, MetaPlan},
    namespace::{self, Namespace},
    open_file::OpenFile,
    wire,
};
use std::{
    collections::{HashMap, HashSet},
    ffi::CString,
    io::{self, Read, Write},
    os::{
        fd::AsFd,
        unix::{ffi::OsStrExt, net::UnixStream},
    },
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
};

#[path = "file_projection.rs"]
mod file_projection;
use file_projection::{PathEdit, ProjectionCache};

fn err(code: i32) -> io::Error {
    io::Error::from_raw_os_error(code)
}
fn invalid() -> io::Error {
    err(libc::EINVAL)
}
fn stale() -> io::Error {
    err(libc::ESTALE)
}
const ERRNOS: &[(i32, i32)] = &[
    (libc::EPERM, 1),
    (libc::ENOENT, 2),
    (libc::EIO, 5),
    (libc::EBADF, 9),
    (libc::EAGAIN, 11),
    (libc::ENOMEM, 12),
    (libc::EACCES, 13),
    (libc::EBUSY, 16),
    (libc::EEXIST, 17),
    (libc::ENOTDIR, 20),
    (libc::EISDIR, 21),
    (libc::EINVAL, 22),
    (libc::EFBIG, 27),
    (libc::ENOSPC, 28),
    (libc::EROFS, 30),
    (libc::ENAMETOOLONG, 36),
    (libc::ENOSYS, 38),
    (libc::ENOTEMPTY, 39),
    (libc::ELOOP, 40),
    (libc::ENOTSUP, 95),
    (libc::EOPNOTSUPP, 95),
    (libc::ESTALE, 116),
];
pub(super) fn linux(error: io::Error) -> i32 {
    error
        .raw_os_error()
        .and_then(|n| ERRNOS.iter().find(|p| p.0 == n).map(|p| p.1))
        .unwrap_or(if error.kind() == io::ErrorKind::InvalidInput {
            22
        } else {
            5
        })
}
pub(super) fn host(code: i32) -> io::Error {
    err(ERRNOS
        .iter()
        .find(|p| p.1 == code)
        .map_or(libc::EIO, |p| p.0))
}
pub(super) fn errno_map() -> [i32; 256] {
    let mut result = [5; 256];
    for &(a, b) in ERRNOS {
        if let Some(row) = result.get_mut(a as usize) {
            *row = b;
        }
    }
    result
}
fn cpath(path: &Path) -> io::Result<CString> {
    CString::new(path.as_os_str().as_bytes()).map_err(|_| invalid())
}
pub(super) fn word(data: &[u8], pos: usize) -> io::Result<u32> {
    Ok(u32::from_le_bytes(
        data.get(pos..pos + 4)
            .ok_or_else(invalid)?
            .try_into()
            .unwrap(),
    ))
}
pub(super) fn wide(data: &[u8], pos: usize) -> io::Result<u64> {
    Ok(u64::from_le_bytes(
        data.get(pos..pos + 8)
            .ok_or_else(invalid)?
            .try_into()
            .unwrap(),
    ))
}
pub(super) fn header(out: &mut [u8], unique: u64, error: i32, body: usize) -> usize {
    let len = 16 + body;
    out[..4].copy_from_slice(&(len as u32).to_le_bytes());
    out[4..8].copy_from_slice(&(-error).to_le_bytes());
    out[8..16].copy_from_slice(&unique.to_le_bytes());
    len
}
pub(super) fn opened(out: &mut [u8], fh: u64) {
    out[..8].copy_from_slice(&fh.to_le_bytes());
    out[8..16].fill(0);
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ContentPolicy {
    /// Synthetic data under the explicit trusted disposable fixture.
    DisposableRaw,
    /// Explicit synthetic mount-path projection only, never full HostText.
    DisposableProjectPath,
    Projected,
    Mapped,
    DynamicSkill,
}

/// Owner-supplied admission: no user project, VM command, manifest, or
/// network request may create this configuration. The pinned identity must
/// come from the disposable directory admission step, not the guest.
pub struct FixtureSpec {
    pub key: [u8; 16],
    pub root: PathBuf,
    pub identity: (u64, u64),
    pub home: PathBuf,
    pub rule_temp: PathBuf,
    pub git: PathBuf,
    pub command_path: PathBuf,
    pub rules: u8,
    pub writable: bool,
    pub policy: ContentPolicy,
}
impl FixtureSpec {
    fn validate(&self) -> io::Result<String> {
        if !matches!(
            self.policy,
            ContentPolicy::DisposableRaw | ContentPolicy::DisposableProjectPath
        ) {
            return Err(err(libc::EOPNOTSUPP));
        }
        let name = self
            .root
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(invalid)?;
        // Fixture catalog names are deliberately limited to simple ASCII to
        // avoid implementing another JSON codec. Production naming is not
        // changed. No dynamic catalog updates or reserved skill mount.
        if self.key == *b"0000000000000001"
            || !self
                .key
                .iter()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
            || name.is_empty()
            || name.len() > 255
            || matches!(name, "." | "..")
            || name.eq_ignore_ascii_case(".lyra-skills")
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
            || self.rules & !7 != 0
        {
            return Err(invalid());
        }
        Ok(name.to_owned())
    }
    fn open(&self) -> io::Result<Box<HostShare>> {
        let root = cpath(&self.root)?;
        let home = cpath(&self.home)?;
        let temp = cpath(&self.rule_temp)?;
        let git = cpath(&self.git)?;
        let path = cpath(&self.command_path)?;
        let config = Config {
            root: root.as_ptr(),
            home: home.as_ptr(),
            temp: temp.as_ptr(),
            git: git.as_ptr(),
            path: path.as_ptr(),
            dev: self.identity.0,
            ino: self.identity.1,
            flags: self.rules,
            writable: u8::from(self.writable),
            preview: 0,
        };
        let mut ptr = std::ptr::null_mut();
        // Reuse the identical existing HostShare admission and native
        // ignore-rule snapshot. Strings outlive this synchronous call.
        let status = unsafe { super::lyra_share_new(&config, &mut ptr) };
        if status != 0 {
            return Err(if status < 0 { invalid() } else { err(status) });
        }
        if ptr.is_null() {
            return Err(err(libc::EIO));
        }
        Ok(unsafe { Box::from_raw(ptr) })
    }
}
pub(super) fn file_version(meta: Meta) -> io::Result<FileVersion> {
    match super::mutation_stamp(meta) {
        EntryStamp::File(v) => Ok(v),
        EntryStamp::Directory { .. } => Err(err(libc::EISDIR)),
        EntryStamp::Unsupported => Err(err(libc::ENOENT)),
    }
}
pub(super) fn share_version(v: FileVersion) -> Version {
    Version {
        dev: v.dev,
        ino: v.ino,
        size: v.length,
        mtime: v.mtime,
        mtime_ns: v.mtime_ns,
        ctime: v.ctime,
        ctime_ns: v.ctime_ns,
        mode: v.mode,
    }
}
fn parent_leaf(path: &[u8]) -> (&[u8], &[u8]) {
    super::split(path)
}
pub(super) fn plan(h: &PinnedHandle, errors: &[i32; 256]) -> io::Result<ReadPlan> {
    let v = h.version();
    Ok(ReadPlan {
        fd: h.fd()?,
        length: v.length,
        dev: v.dev,
        ino: v.ino,
        mtime: v.mtime,
        mtime_ns: v.mtime_ns,
        ctime: v.ctime,
        ctime_ns: v.ctime_ns,
        mode: v.mode,
        errors: errors.as_ptr(),
        ..ReadPlan::default()
    })
}
// File names in the native share are bytes. Python sorted str after
// surrogateescape; valid UTF-8 keeps scalar order and invalid bytes become
// U+DC80..DCFF. This sort is only for the existing directory snapshot order.
pub(super) fn sort_key(mut bytes: &[u8]) -> Vec<u32> {
    let mut out = Vec::new();
    while !bytes.is_empty() {
        match std::str::from_utf8(bytes) {
            Ok(s) => {
                out.extend(s.chars().map(u32::from));
                break;
            }
            Err(e) => {
                let n = e.valid_up_to();
                out.extend(
                    std::str::from_utf8(&bytes[..n])
                        .unwrap()
                        .chars()
                        .map(u32::from),
                );
                let bad = e.error_len().unwrap_or(bytes.len() - n);
                out.extend(bytes[n..n + bad].iter().map(|b| 0xdc00 + u32::from(*b)));
                bytes = &bytes[n + bad..];
            }
        }
    }
    out
}

struct Edit {
    handle: SharedHandle,
    writable: bool,
    state: OpenFile,
    projection: Option<PathEdit>,
}
impl Edit {
    fn open(
        share: &mut HostShare,
        path: &str,
        writable: bool,
        truncate: bool,
        errors: &[i32; 256],
        cache: Option<&mut ProjectionCache>,
    ) -> io::Result<Self> {
        let v = file_version(HostShare::stat(share, path.as_bytes()).map_err(mutation_io)?)?;
        if writable {
            ApprovedView::allow_write(share, path.as_bytes(), false)?;
        }
        let (parent, leaf) = parent_leaf(path.as_bytes());
        let dir = ApprovedView::directory(share, parent)?;
        let h = PinnedHandle::open(dir.as_fd(), leaf, path.as_bytes().to_vec(), v, writable)?;
        let projection = cache.map(|c| c.index(&h)).transpose()?;
        let raw = projection.as_ref().is_none_or(|p| !p.projected());
        let visible = projection.as_ref().map_or(v.length, PathEdit::visible);
        let mut edit = Self {
            handle: Arc::new(Mutex::new(h)),
            writable,
            state: OpenFile::new(writable, raw, visible),
            projection,
        };
        if truncate {
            edit.resize(0, errors)?;
        }
        Ok(edit)
    }
    fn read(&self, offset: u64, out: &mut [u8], errors: &[i32; 256]) -> io::Result<usize> {
        let h = self.handle.lock().map_err(|_| err(libc::EIO))?;
        if self.state.state() < 0 {
            if let Some(projected) = self.projection.as_ref().filter(|p| p.projected()) {
                let bytes = projected.read(&h, offset, out.len())?;
                out[..bytes.len()].copy_from_slice(&bytes);
                return Ok(bytes.len());
            }
        }
        let mut p = plan(&h, errors)?;
        p.offset = offset;
        self.state.read(&p, out).map_err(host)
    }
    fn write(&mut self, offset: u64, data: &[u8], errors: &[i32; 256]) -> io::Result<()> {
        if !self.writable {
            return Err(err(libc::EBADF));
        }
        let h = self.handle.lock().map_err(|_| err(libc::EIO))?;
        if let Some(projected) = self.projection.as_ref().filter(|p| p.projected()) {
            let end = offset.saturating_add(data.len() as u64);
            projected.prepare(
                &h,
                &mut self.state,
                self.writable,
                projected.visible().max(end),
                errors,
            )?;
        }
        self.state
            .write(&plan(&h, errors)?, offset, data)
            .map_err(host)
    }
    fn resize(&mut self, size: u64, errors: &[i32; 256]) -> io::Result<()> {
        let h = self.handle.lock().map_err(|_| err(libc::EIO))?;
        if let Some(projected) = self.projection.as_ref().filter(|p| p.projected()) {
            projected.prepare(&h, &mut self.state, self.writable, size, errors)?;
        }
        self.state.resize(&plan(&h, errors)?, size).map_err(host)
    }
    fn reopen(
        &mut self,
        h: &mut PinnedHandle,
        share: &mut HostShare,
        committed: FileVersion,
        cache: Option<&mut ProjectionCache>,
    ) -> io::Result<()> {
        // Already committed; a later competing edit cannot become this
        // handle's new version. Any failure closes/detaches the handle.
        self.state = OpenFile::new(self.writable, true, committed.length);
        self.projection = None;
        let result = (|| {
            let path = h.path().ok_or_else(|| err(libc::EBUSY))?.to_vec();
            if ApprovedView::stat(share, &path)? != EntryStamp::File(committed) {
                return Err(err(libc::EBUSY));
            }
            if self.writable {
                ApprovedView::allow_write(share, &path, false)?;
            }
            let (parent, leaf) = parent_leaf(&path);
            let dir = ApprovedView::directory(share, parent)?;
            h.reopen(dir.as_fd(), leaf, committed)?;
            let projection = cache.map(|c| c.index(h)).transpose()?;
            let raw = projection.as_ref().is_none_or(|p| !p.projected());
            let visible = projection
                .as_ref()
                .map_or(committed.length, PathEdit::visible);
            self.state = OpenFile::new(self.writable, raw, visible);
            self.projection = projection;
            Ok(())
        })();
        if result.is_err() {
            h.close();
            h.detach();
        }
        result
    }
    fn flush(
        &mut self,
        share: &mut HostShare,
        cache: Option<&mut ProjectionCache>,
    ) -> io::Result<Option<FileVersion>> {
        if self.state.state() == -2 {
            return Err(err(libc::EFBIG));
        }
        let Some(data) = self.state.pending() else {
            return Ok(None);
        };
        let arc = Arc::clone(&self.handle);
        let mut h = arc.lock().map_err(|_| err(libc::EIO))?;
        let path = h.path().ok_or_else(|| err(libc::EBUSY))?.to_vec();
        // Raw data stays borrowed. Only an actually mapped original file
        // gets the bounded explicit inverse; new literal guest paths are
        // not globally rewritten. Exact original descriptor version is
        // checked by PathEdit and HostShare's atomic commit.
        let restored = self
            .projection
            .as_ref()
            .filter(|p| p.projected() && !data.is_empty())
            .map(|p| p.restore(&h, data))
            .transpose()?;
        let save = restored.as_deref().unwrap_or(data);
        let committed = file_version(
            share
                .replace(&path, share_version(h.version()), save)
                .map_err(mutation_io)?,
        )?;
        self.reopen(&mut h, share, committed, cache)?;
        Ok(Some(committed))
    }
}

struct AttrReply {
    node: u64,
    unique: u64,
    kind: u8,
}

struct Mount {
    share: Box<HostShare>,
    writable: bool,
    namespace: Namespace,
    handles: HandleTable,
    edits: HashMap<u64, Edit>,
    errors: [i32; 256],
    projection: Option<ProjectionCache>,
}
impl Mount {
    fn new(share: Box<HostShare>, writable: bool, projection: Option<ProjectionCache>) -> Self {
        Self {
            share,
            writable,
            namespace: Namespace::new(),
            handles: HandleTable::default(),
            edits: HashMap::new(),
            errors: errno_map(),
            projection,
        }
    }
    fn reset(&mut self) -> io::Result<()> {
        self.edits.clear();
        self.namespace = Namespace::new();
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
        } else if let Some(cache) = self.projection.as_mut() {
            let v = file_version(stat)?;
            if let Some(size) = cache.visible(v) {
                size
            } else {
                let edit = Edit::open(
                    &mut self.share,
                    path,
                    false,
                    false,
                    &self.errors,
                    Some(cache),
                )?;
                if edit.handle.lock().map_err(|_| err(libc::EIO))?.version() != v {
                    return Err(err(libc::EBUSY));
                }
                edit.projection.as_ref().map_or(v.length, PathEdit::visible)
            }
        } else {
            stat.size
        };
        if let Some(edit) = fh.and_then(|id| self.edits.get(&id)) {
            let h = edit.handle.lock().map_err(|_| err(libc::EIO))?;
            if !folder && h.path() == Some(path.as_bytes()) && edit.state.state() >= 0 {
                size = edit.state.state() as u64;
            }
        }
        let (seconds, nanos) = if stat.mtime < 0 {
            (0, 0)
        } else {
            (stat.mtime as u64, stat.mtime_ns as u32)
        };
        Ok(metadata::render_wire(
            &MetaPlan {
                unique: reply.unique,
                node: reply.node,
                size,
                seconds,
                nanos,
                host_mode: stat.mode,
                folder: u8::from(folder),
                writable: u8::from(self.writable),
                kind: reply.kind,
            },
            out,
        ))
    }
    fn entry(&mut self, path: &str, unique: u64, out: &mut [u8]) -> io::Result<usize> {
        let stat = HostShare::stat(&mut self.share, path.as_bytes()).map_err(mutation_io)?;
        let node = self
            .namespace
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
        if let Some(flags) = flags {
            let edit = Edit::open(
                &mut self.share,
                path,
                flags & 3 != 0,
                flags & 512 != 0,
                &self.errors,
                self.projection.as_mut(),
            )?;
            let id = self.namespace.allocate().ok_or_else(|| err(libc::ENOMEM))?;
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
            // Existing directory snapshot parser/serializer; byte buffer
            // lives throughout call and is copied into the owned namespace.
            let id = unsafe {
                namespace::lyra_namespace_dir_open(&mut self.namespace, data.as_ptr(), data.len())
            };
            if id == 0 {
                return Err(err(libc::ENOMEM));
            }
            if let Err(e) = self.handles.insert(id, None) {
                namespace::lyra_namespace_dir_release(&mut self.namespace, id);
                return Err(e);
            }
            Ok(id)
        }
    }
    fn move_paths(&mut self, old: &str, new: Option<&str>) -> io::Result<()> {
        self.namespace.moved(old, new);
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
                .flush(&mut self.share, self.projection.as_mut())?
            {
                flushed = Some(v);
            }
        }
        let before = p.source_after_flush(&mut *self.share, flushed)?;
        if let (Some(existing), EntryStamp::File(before)) = (p.destination(), before) {
            if let (EntryStamp::File(existing), Some(cache)) = (existing, self.projection.as_mut())
            {
                let dest = Edit::open(
                    &mut self.share,
                    new,
                    false,
                    false,
                    &self.errors,
                    Some(cache),
                )?;
                let dest_h = dest.handle.lock().map_err(|_| err(libc::EIO))?;
                if dest_h.version() != existing {
                    return Err(err(libc::EBUSY));
                }
                if let Some(projected) = dest.projection.as_ref().filter(|p| p.projected()) {
                    let stage = Edit::open(
                        &mut self.share,
                        old,
                        false,
                        false,
                        &self.errors,
                        Some(cache),
                    )?;
                    let stage_h = stage.handle.lock().map_err(|_| err(libc::EIO))?;
                    if stage_h.version() != before {
                        return Err(err(libc::EBUSY));
                    }
                    let edited = stage_h.snapshot_for_edit()?;
                    let restored = projected.restore(&dest_h, &edited)?;
                    if restored != edited {
                        let committed = file_version(
                            self.share
                                .replace(old.as_bytes(), share_version(before), &restored)
                                .map_err(mutation_io)?,
                        )?;
                        p.projected_replacement(before, committed)?;
                    }
                }
            }
        }
        // The one-shot native plan rechecks both approved parents and exact
        // source/destination versions under the same cooperative COMMIT lock.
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
                match h.reconcile_rename(before, staged, after)? {
                    RenameDisposition::Reopen => {
                        edit.reopen(&mut h, &mut self.share, after, self.projection.as_mut())?
                    }
                    RenameDisposition::Adopted => {
                        if let Some(projected) = edit.projection.as_mut() {
                            projected.adopt_ctime(before, after)?;
                        }
                    }
                    RenameDisposition::Unchanged => (),
                }
            }
        }
        Ok(())
    }
    fn dispatch(
        &mut self,
        d: &fuse::Decoded,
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
                let fh = if word(body, 0)? & 1 != 0 {
                    Some(wide(body, 8)?)
                } else {
                    None
                };
                let meta =
                    HostShare::stat(&mut self.share, path.as_bytes()).map_err(mutation_io)?;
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
                        let edit = self.edits.get_mut(&wide(body, 8)?).ok_or_else(stale)?;
                        if edit.handle.lock().map_err(|_| err(libc::EIO))?.path()
                            != Some(path.as_bytes())
                        {
                            return Err(stale());
                        }
                        edit.resize(size, &self.errors)?;
                        edit.flush(&mut self.share, self.projection.as_mut())?;
                    } else {
                        let mut edit = Edit::open(
                            &mut self.share,
                            path,
                            true,
                            false,
                            &self.errors,
                            self.projection.as_mut(),
                        )?;
                        edit.resize(size, &self.errors)?;
                        edit.flush(&mut self.share, self.projection.as_mut())?;
                    }
                }
                if let Some(mode) = mode {
                    mutation::simple(&mut *self.share, LeafOp::Chmod { mode }, path.as_bytes())?;
                }
                let meta =
                    HostShare::stat(&mut self.share, path.as_bytes()).map_err(mutation_io)?;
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
                if d.op == 35 && self.handles.len() >= MAX_HANDLES {
                    return Err(err(libc::ENOMEM));
                }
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
                    count = len; // entry body (len-16) + open body (16)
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
                count = self.edits.get(&d.fh).ok_or_else(stale)?.read(
                    d.offset,
                    &mut packet[16..16 + d.size as usize],
                    &self.errors,
                )?
            }
            16 => {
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
                // Invalid handles must not become arbitrary state access.
                self.handles.get(fh).map_err(|_| stale())?;
                let flushed = self.edits.get_mut(&fh).map_or(Ok(None), |edit| {
                    edit.flush(&mut self.share, self.projection.as_mut())
                });
                if matches!(d.op, 18 | 29) {
                    self.edits.remove(&fh);
                    let released = self.handles.release(fh);
                    namespace::lyra_namespace_dir_release(&mut self.namespace, fh);
                    flushed?;
                    released?;
                } else {
                    flushed?;
                }
            }
            28 => return Err(stale()), // existing snapshot fast reply handled valid IDs
            _ => return Err(err(libc::ENOSYS)),
        }
        Ok(header(packet, d.unique, 0, count))
    }
    fn request(&mut self, packet: &mut [u8], size: usize) -> io::Result<usize> {
        if packet.len() != wire::LIMIT || !(40..=wire::LIMIT).contains(&size) {
            return Err(invalid());
        }
        let mut d = fuse::decode(&packet[..size]);
        if let Some(n) = self.namespace.fast_reply(&d, packet, size) {
            return Ok(n);
        }
        self.namespace.route(&mut d, &packet[..size]);
        if let Some(n) = self.namespace.fast_reply(&d, packet, size) {
            return Ok(n);
        }
        // Namespace owns routed UTF-8 bytes. Copy immediately, before
        // dispatch can modify node mappings or request/reply buffers.
        fn route(p: *const u8, n: usize) -> Option<String> {
            if p.is_null() {
                None
            } else {
                Some(
                    std::str::from_utf8(unsafe { std::slice::from_raw_parts(p, n) })
                        .expect("namespace UTF-8")
                        .to_owned(),
                )
            }
        }
        let path = route(d.path, d.path_len).unwrap_or_default();
        let target = route(d.target, d.target_len);
        let result = self.dispatch(&d, &path, target.as_deref(), packet, size);
        Ok(result.unwrap_or_else(|e| header(packet, d.unique, linux(e), 0)))
    }
}

/// A private immutable catalog/transport. On initial catalog exchange and
/// on disconnection discard all dirty handles (never secretly flush edits).
/// A refresh request leaves handle/node identities unchanged.
pub struct FixtureFileServer {
    keys: Vec<[u8; 16]>,
    mounts: Vec<Mount>,
    catalog: Vec<u8>,
    skill: Option<super::skill_fuse::SkillMount>,
}
impl FixtureFileServer {
    pub fn new(specs: Vec<FixtureSpec>) -> io::Result<Self> {
        Self::new_with_skill(specs, None)
    }
    pub fn new_with_skill(
        specs: Vec<FixtureSpec>,
        skill: Option<super::skill_view::SkillView>,
    ) -> io::Result<Self> {
        if specs.is_empty() || specs.len() + usize::from(skill.is_some()) > 128 {
            return Err(invalid());
        }
        if specs
            .iter()
            .any(|s| s.policy == ContentPolicy::DisposableProjectPath)
            && (specs.len() != 1 || skill.is_some())
        {
            return Err(err(libc::EOPNOTSUPP));
        }

        let mut keys = HashSet::new();
        let mut names = HashSet::new();
        let mut roots = HashSet::new();
        let mut rows = Vec::new();
        for spec in &specs {
            let name = spec.validate()?;
            if !keys.insert(spec.key)
                || !names.insert(name.to_ascii_lowercase())
                || !roots.insert(spec.identity)
            {
                return Err(invalid());
            }
            let key = std::str::from_utf8(&spec.key).unwrap();
            rows.push(format!(
                r#"{{"key":"{key}","name":"{name}","writable":{}}}"#,
                spec.writable
            ));
        }
        let mut keys: Vec<_> = specs.iter().map(|s| s.key).collect();
        if skill.is_some() {
            // The raw FixtureSpec validator already forbids this reserved
            // key/name. Only an independently admitted native SkillView may
            // attach it; no path/capability selected by a FUSE request.
            keys.push(super::skill_view::SKILL_KEY);
            rows.push(
                r#"{"key":"0000000000000001","name":".lyra-skills","writable":false}"#.into(),
            );
        }
        let catalog =
            format!(r#"{{"username":"ubuntu","shares":[{}]}}"#, rows.join(",")).into_bytes();
        let mounts = specs
            .iter()
            .map(|s| {
                let projection = if s.policy == ContentPolicy::DisposableProjectPath {
                    Some(ProjectionCache::admitted(s, &s.validate()?)?)
                } else {
                    None
                };
                Ok(Mount::new(s.open()?, s.writable, projection))
            })
            .collect::<io::Result<_>>()?;
        Ok(Self {
            keys,
            mounts,
            catalog,
            skill: skill.map(super::skill_fuse::SkillMount::new),
        })
    }
    pub fn serve(&mut self, mut stream: impl Read + Write) -> io::Result<()> {
        let result: io::Result<()> = (|| {
            let mut packet = vec![0; wire::LIMIT];
            let mut key = [0; 16];
            loop {
                match wire::read(&mut stream, &mut key, &mut packet, &self.keys)? {
                    wire::Request::Catalog(refresh) => {
                        if !refresh {
                            for mount in &mut self.mounts {
                                mount.reset()?;
                            }
                            if let Some(skill) = self.skill.as_mut() {
                                skill.reset();
                            }
                        }
                        wire::send(&mut stream, &self.catalog)?;
                    }
                    wire::Request::Packet { size, mount } => {
                        let n = if let Some(raw) = self.mounts.get_mut(mount) {
                            raw.request(&mut packet, size)?
                        } else if mount == self.mounts.len() {
                            self.skill
                                .as_mut()
                                .ok_or_else(invalid)?
                                .request(&mut packet, size)?
                        } else {
                            return Err(invalid());
                        };
                        wire::send(&mut stream, &packet[..n])?;
                    }
                }
            }
        })();
        let mut reset = Ok(());
        for mount in &mut self.mounts {
            if let Err(e) = mount.reset() {
                reset = Err(e);
            }
        }
        if let Some(skill) = self.skill.as_mut() {
            skill.reset();
        }
        result.and(reset)
    }
    /// Synchronously transfer the owned stream to a single native worker.
    /// The controller owns the shutdown clone and must drop/close it before
    /// teardown of the approved fixture or its VM.
    pub fn start(mut self, stream: UnixStream) -> io::Result<FixtureFileWorker> {
        let stop = stream.try_clone()?;
        let worker = thread::Builder::new()
            .name("file-fixture".into())
            .spawn(move || self.serve(stream))?;
        Ok(FixtureFileWorker {
            stop: Some(stop),
            worker: Some(worker),
        })
    }
}
pub struct FixtureFileWorker {
    stop: Option<UnixStream>,
    worker: Option<JoinHandle<io::Result<()>>>,
}
impl FixtureFileWorker {
    pub fn finished(&self) -> bool {
        self.worker.as_ref().is_none_or(JoinHandle::is_finished)
    }
    /// Interrupt blocking frame I/O, drop the control descriptor and reap
    /// the worker. Return the actual terminal status (ordinary peer close
    /// or requested shutdown usually reports UnexpectedEof).
    pub fn close(&mut self) -> io::Result<()> {
        if let Some(stop) = self.stop.take() {
            let _ = stop.shutdown(std::net::Shutdown::Both);
        }
        if let Some(worker) = self.worker.take() {
            return worker.join().map_err(|_| err(libc::EIO))?;
        }
        Ok(())
    }
}
impl Drop for FixtureFileWorker {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

#[cfg(test)]
#[path = "file_service_tests.rs"]
mod tests;

#[path = "file_service/dynamic_raw.rs"]
pub mod dynamic_raw;
