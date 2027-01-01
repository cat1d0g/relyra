//! Native read-only managed skill resource view, kept separate from ordinary
//! project content projection. Only the owner-managed private bundle root
//! is eligible; a guest path can never select another host directory.
//! The native owner is the sole registry schema validator and provides an
//! exact immutable receipt under the existing skills-directory flock.
//! No registry/body/disabled IDs are exported through this mount.
use super::{excluded, list_names, mutation_io, stat_at, Meta, RootGuard};
use crate::{
    file_service_mutation::FileVersion,
    fuse::{checked_read, ReadPlan},
    handle_lifecycle::PinnedHandle,
};
use std::{
    collections::BTreeSet,
    ffi::CString,
    fs::File,
    io,
    os::{
        fd::{AsFd, AsRawFd},
        unix::fs::MetadataExt,
    },
    path::PathBuf,
    sync::Arc,
};

pub const SKILL_KEY: [u8; 16] = *b"0000000000000001";
pub const SKILL_NAME: &str = ".lyra-skills";
pub const DIRECT_IO: u32 = 1;
pub const MAX_REGISTRY: usize = 512 * 1024;
const MAX_READ: usize = 131072;

fn err(code: i32) -> io::Error {
    io::Error::from_raw_os_error(code)
}
fn unavailable() -> io::Error {
    err(libc::EIO)
}
fn hidden() -> io::Error {
    err(libc::ENOENT)
}
fn stale() -> io::Error {
    err(libc::ESTALE)
}
fn id(s: &str) -> bool {
    (1..=48).contains(&s.len())
        && s.as_bytes()[0].is_ascii_lowercase()
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !matches!(s, "dispatch" | "dispatch-leader" | "dispatch-worker")
}

/// Receipt from the existing trusted native registry schema validator.
/// Raw bytes remain private; equality includes missing-vs-present, exact
/// raw bytes, file version and skills-directory identity, not revision or
/// a guessed digest alone. Cache may retain only a verified exact version.
#[derive(PartialEq, Eq)]
pub struct RegistrySnapshot {
    directory: (u64, u64),
    version: Option<FileVersion>,
    raw: Option<Vec<u8>>,
    enabled: BTreeSet<String>,
}
impl RegistrySnapshot {
    pub fn from_validated(
        directory: (u64, u64),
        version: Option<FileVersion>,
        raw: Option<Vec<u8>>,
        enabled: BTreeSet<String>,
    ) -> io::Result<Self> {
        if directory.1 == 0
            || enabled.len() > 64
            || enabled.iter().any(|s| !id(s))
            || match (&version, &raw) {
                (None, None) => !enabled.is_empty(),
                (Some(v), Some(bytes)) => {
                    bytes.len() > MAX_REGISTRY || v.length != bytes.len() as u64
                }
                _ => true,
            }
        {
            return Err(unavailable());
        }
        Ok(Self {
            directory,
            version,
            raw,
            enabled,
        })
    }
    pub fn matches_version(&self, directory: (u64, u64), version: Option<FileVersion>) -> bool {
        self.directory == directory && self.version == version
    }
    fn enabled(&self, first: &str) -> bool {
        self.enabled.contains(first)
    }
}

/// This provider is a trusted host-side receipt adapter, not guest input.
/// Both ordinary and staged POSIX sources use the shared native schema and
/// existing committed-state directory flock; no alternate writer or guest
/// authority in the FUSE core.
pub trait SkillRegistrySource: Send {
    fn snapshot(&mut self) -> io::Result<Arc<RegistrySnapshot>>;
}

/// Existing owner-admitted private state directory and exact descendants.
/// All three identities are supplied by the existing authenticated native
/// state owner after checking the fixed names (never from FUSE).
pub struct SkillMountSpec {
    pub state_root: PathBuf,
    pub state_identity: (u64, u64),
    pub skills_identity: (u64, u64),
    pub bundle_identity: (u64, u64),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SkillAttr {
    pub folder: bool,
    pub length: u64,
    pub seconds: i64,
    pub nanos: i64,
    pub host_mode: u32,
    pub identity: (u64, u64),
    pub file: Option<FileVersion>,
}
impl From<Meta> for SkillAttr {
    fn from(m: Meta) -> Self {
        let file = match super::mutation_stamp(m) {
            crate::file_service_mutation::EntryStamp::File(v) => Some(v),
            _ => None,
        };
        Self {
            folder: m.folder(),
            length: if m.folder() { 0 } else { m.size },
            seconds: m.mtime,
            nanos: m.mtime_ns,
            host_mode: m.mode,
            identity: (m.dev, m.ino),
            file,
        }
    }
}
pub struct SkillFile {
    scope: Arc<()>,
    handle: PinnedHandle,
    path: String,
}
impl SkillFile {
    pub fn open_flags(&self) -> u32 {
        DIRECT_IO
    }
    pub fn version(&self) -> FileVersion {
        self.handle.version()
    }
}
pub struct SkillDirectory {
    scope: Arc<()>,
    path: String,
}

pub struct SkillView {
    scope: Arc<()>,
    state: RootGuard,
    skills: RootGuard,
    bundle: RootGuard,
    source: Box<dyn SkillRegistrySource>,
}
impl SkillView {
    pub fn new(spec: SkillMountSpec, source: Box<dyn SkillRegistrySource>) -> io::Result<Self> {
        let mut view = Self::for_ordinary_mount(spec, source)?;
        view.receipt()?;
        Ok(view)
    }
    /// The ordinary mixed file server has always admitted the private
    /// pseudo-root even if registry contents are temporarily unavailable.
    /// No registry-dependent lookup/list/read is allowed without receipt().
    pub(crate) fn for_ordinary_mount(
        spec: SkillMountSpec,
        source: Box<dyn SkillRegistrySource>,
    ) -> io::Result<Self> {
        let skills = spec.state_root.join("skills");
        let bundle = skills.join(SKILL_NAME);
        if !spec.state_root.is_absolute() || spec.state_root.parent().is_none() {
            return Err(unavailable());
        }
        let view = Self {
            scope: Arc::new(()),
            state: RootGuard {
                root: spec.state_root,
                identity: spec.state_identity,
            },
            skills: RootGuard {
                root: skills,
                identity: spec.skills_identity,
            },
            bundle: RootGuard {
                root: bundle,
                identity: spec.bundle_identity,
            },
            source,
        };
        view.verify()?;
        Ok(view)
    }
    fn private(guard: &RootGuard) -> io::Result<File> {
        let file = guard.open().map_err(|_| unavailable())?;
        let m = file.metadata().map_err(|_| unavailable())?;
        if !m.is_dir() || m.uid() != unsafe { libc::geteuid() } || m.mode() & 0o077 != 0 {
            return Err(unavailable());
        }
        Ok(file)
    }
    fn verify(&self) -> io::Result<File> {
        Self::private(&self.state)?;
        Self::private(&self.skills)?;
        Self::private(&self.bundle)
    }
    fn receipt(&mut self) -> io::Result<Arc<RegistrySnapshot>> {
        self.verify()?;
        let receipt = self.source.snapshot().map_err(|_| unavailable())?;
        if receipt.directory != self.skills.identity {
            return Err(unavailable());
        }
        self.verify()?;
        Ok(receipt)
    }
    fn same(&mut self, old: &Arc<RegistrySnapshot>) -> io::Result<Arc<RegistrySnapshot>> {
        let now = self.receipt()?;
        if !Arc::ptr_eq(old, &now) && **old != *now {
            // A registry transition during a request is conservatively
            // rejected. A later fresh request can use the current registry.
            return Err(stale());
        }
        Ok(now)
    }
    fn visible(path: &str, receipt: &RegistrySnapshot) -> bool {
        if path.is_empty() {
            return true;
        }
        let mut parts = path.split('/');
        let Some(first) = parts.next() else {
            return false;
        };
        let safe = |s: &str| {
            !s.is_empty()
                && !matches!(s, "." | "..")
                && !s.contains(['\\', '\0'])
                && !excluded(s.as_bytes(), true)
        };
        receipt.enabled(first) && safe(first) && parts.all(safe)
    }
    // RootGuard's existing descriptor-relative walk refuses links; use
    // existing native filtered visibility and regular/single-link stat.
    fn authorized_stat(&self, path: &str, receipt: &RegistrySnapshot) -> io::Result<Meta> {
        let root = self.verify()?;
        if path.is_empty() {
            return super::fstat(&root).map_err(mutation_io);
        }
        if !Self::visible(path, receipt) {
            return Err(hidden());
        }
        let (parent, leaf) = super::split(path.as_bytes());
        let dir = self.bundle.directory(parent).map_err(mutation_io)?;
        let name = CString::new(leaf).map_err(|_| hidden())?;
        let m = stat_at(dir.as_raw_fd(), &name).map_err(mutation_io)?;
        if !m.supported() || parent.is_empty() && !m.folder() {
            return Err(hidden());
        }
        Ok(m)
    }
    fn root_attr(&self) -> io::Result<SkillAttr> {
        Ok(super::fstat(&self.verify()?).map_err(mutation_io)?.into())
    }
    pub fn stat(&mut self, path: &str) -> io::Result<SkillAttr> {
        // Exactly the existing pseudo-root metadata behavior; no registry
        // contents or names are returned when its registry is unavailable.
        if path.is_empty() {
            return self.root_attr();
        }
        let before = self.receipt()?;
        let a: SkillAttr = self.authorized_stat(path, &before)?.into();
        if SkillAttr::from(self.authorized_stat(path, &before)?) != a {
            return Err(stale());
        }
        self.same(&before)?;
        Ok(a)
    }
    /// Return raw filesystem names; the existing namespace serializer sorts
    /// them using Python-surrogateescape-equivalent ordering. No static
    /// directory snapshot: every READDIR calls this again.
    pub fn names(&mut self, path: &str) -> io::Result<Vec<(Vec<u8>, bool)>> {
        let receipt = self.receipt()?;
        let a: SkillAttr = self.authorized_stat(path, &receipt)?.into();
        if !a.folder {
            return Err(err(libc::ENOTDIR));
        }
        let dir = self
            .bundle
            .directory(path.as_bytes())
            .map_err(mutation_io)?;
        if SkillAttr::from(super::fstat(&dir).map_err(mutation_io)?).identity != a.identity {
            return Err(stale());
        }
        let mut rows = Vec::new();
        for name in list_names(&dir).map_err(mutation_io)? {
            // Existing Python surrogateescape names retain raw bytes.
            // At the root only exact enabled ASCII IDs qualify; inside an
            // already-approved directory the same raw exclusion policy
            // applies to each leaf (no lossy conversion into path authority).
            if name.is_empty()
                || matches!(name.as_slice(), b"." | b"..")
                || name.contains(&b'/')
                || name.contains(&b'\\')
                || name.contains(&0)
                || excluded(&name, true)
                || path.is_empty() && !std::str::from_utf8(&name).is_ok_and(|s| receipt.enabled(s))
            {
                continue;
            }
            let key = CString::new(name.as_slice()).map_err(|_| hidden())?;
            let st = match stat_at(dir.as_raw_fd(), &key).map_err(mutation_io) {
                Ok(m) => m,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            if !st.supported() || path.is_empty() && !st.folder() {
                continue;
            }
            rows.push((name, st.folder()));
        }
        let latest: SkillAttr = self.authorized_stat(path, &receipt)?.into();
        if latest.identity != a.identity || !latest.folder {
            return Err(stale());
        }
        self.same(&receipt)?;
        Ok(rows)
    }
    pub fn open_directory(&mut self, path: &str) -> io::Result<SkillDirectory> {
        if !self.stat(path)?.folder {
            return Err(err(libc::ENOTDIR));
        }
        Ok(SkillDirectory {
            scope: Arc::clone(&self.scope),
            path: path.into(),
        })
    }
    pub fn directory_names(&mut self, h: &SkillDirectory) -> io::Result<Vec<(Vec<u8>, bool)>> {
        if !Arc::ptr_eq(&self.scope, &h.scope) {
            return Err(stale());
        }
        self.names(&h.path)
    }
    pub fn allow_write(&self) -> io::Result<()> {
        Err(err(libc::EROFS))
    }
    pub fn open_file(&mut self, path: &str, flags: u32) -> io::Result<SkillFile> {
        if flags & (3 | 512) != 0 {
            return Err(err(libc::EROFS));
        }
        let receipt = self.receipt()?;
        let meta: SkillAttr = self.authorized_stat(path, &receipt)?.into();
        let version = meta.file.ok_or_else(|| err(libc::EISDIR))?;
        let (parent, leaf) = super::split(path.as_bytes());
        let dir = self.bundle.directory(parent).map_err(mutation_io)?;
        let h = PinnedHandle::open(dir.as_fd(), leaf, path.as_bytes().to_vec(), version, false)?;
        if SkillAttr::from(self.authorized_stat(path, &receipt)?).file != Some(version) {
            return Err(stale());
        }
        h.check()?;
        self.same(&receipt)?;
        Ok(SkillFile {
            scope: Arc::clone(&self.scope),
            handle: h,
            path: path.into(),
        })
    }
    /// A returned buffer contains only raw asset bytes after both live
    /// checks. No guest-side page cache (FOPEN_DIRECT_IO), no pending writes,
    /// no projected text or cached allowlist bypass for an open descriptor.
    pub fn read(&mut self, h: &SkillFile, offset: u64, size: usize) -> io::Result<Vec<u8>> {
        if size > MAX_READ {
            return Err(err(libc::EINVAL));
        }
        if !Arc::ptr_eq(&self.scope, &h.scope) {
            return Err(stale());
        }
        let receipt = self.receipt()?;
        let v = h.handle.version();
        if SkillAttr::from(self.authorized_stat(&h.path, &receipt)?).file != Some(v) {
            return Err(stale());
        }
        let mut data = vec![0; (size as u64).min(v.length.saturating_sub(offset)) as usize];
        let plan = ReadPlan {
            fd: h.handle.fd()?,
            length: v.length,
            dev: v.dev,
            ino: v.ino,
            mtime: v.mtime,
            mtime_ns: v.mtime_ns,
            ctime: v.ctime,
            ctime_ns: v.ctime_ns,
            mode: v.mode,
            ..ReadPlan::default()
        };
        let n = checked_read(&plan, offset, &mut data).map_err(|code| {
            if code == 16 {
                err(libc::EBUSY)
            } else {
                unavailable()
            }
        })?;
        data.truncate(n);
        if SkillAttr::from(self.authorized_stat(&h.path, &receipt)?).file != Some(v) {
            return Err(stale());
        }
        h.handle.check()?;
        self.same(&receipt)?;
        Ok(data)
    }
}

#[cfg(test)]
#[path = "skill_view_tests.rs"]
mod tests;

#[path = "skill_registry_reader.rs"]
mod registry_reader;
pub(crate) use registry_reader::NativeRegistrySource;
