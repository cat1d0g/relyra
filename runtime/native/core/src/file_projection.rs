//! Version-bound legitimate mount-path-only projection adapter for the
//! explicit synthetic native file fixture. Reuses pinned descriptor and
//! existing OpenFile state; no arbitrary alias/identity transforms.
use super::{err, host, plan, FixtureSpec};
use crate::{
    handle_lifecycle::{FileVersion, PinnedHandle},
    open_file::{OpenFile, MAX_EDIT},
    project_projection::{
        ApprovedMountPath, ApprovedReadAt, ProjectPathMap, ProjectionError, ProjectionIndex, BLOCK,
    },
};
use std::{
    collections::{HashMap, VecDeque},
    io,
    sync::Arc,
};

const INDEX_BUDGET: usize = 16384;
fn projection_error(e: ProjectionError) -> io::Error {
    match e {
        ProjectionError::Changed => err(libc::EBUSY),
        ProjectionError::TooLarge => err(libc::EFBIG),
        ProjectionError::ForeignIndex => err(libc::ESTALE),
        ProjectionError::InvalidAlias | ProjectionError::Ambiguous => err(libc::EINVAL),
        ProjectionError::Io(e) => e,
    }
}
impl ApprovedReadAt for PinnedHandle {
    fn read_at(&self, offset: u64, out: &mut [u8]) -> io::Result<usize> {
        self.read_at_checked(offset, out)
    }
}
pub(super) struct ProjectionCache {
    map: Arc<ProjectPathMap>,
    indexes: HashMap<FileVersion, Arc<ProjectionIndex>>,
    order: VecDeque<FileVersion>,
    units: usize,
}
impl ProjectionCache {
    pub(super) fn admitted(spec: &FixtureSpec, name: &str) -> io::Result<Self> {
        // The owner has already pinned the exact private disposable project.
        // Derive only its legitimate canonical same-name mount path; no
        // home, username, hostname, temp-dir, network or device alias.
        let map = ProjectPathMap::new(vec![ApprovedMountPath {
            host: spec
                .root
                .to_str()
                .ok_or_else(|| err(libc::EINVAL))?
                .to_owned(),
            guest: format!("/home/ubuntu/projects/{name}"),
        }])
        .map_err(projection_error)?;
        Ok(Self {
            map: Arc::new(map),
            indexes: HashMap::new(),
            order: VecDeque::new(),
            units: 0,
        })
    }
    fn cached(&mut self, version: FileVersion) -> Option<Arc<ProjectionIndex>> {
        let index = self.indexes.get(&version)?.clone();
        self.order.retain(|v| *v != version);
        self.order.push_back(version);
        Some(index)
    }
    pub(super) fn visible(&mut self, version: FileVersion) -> Option<u64> {
        self.cached(version).map(|p| p.length())
    }
    pub(super) fn index(&mut self, h: &PinnedHandle) -> io::Result<PathEdit> {
        h.check()?;
        let version = h.version();
        let index = if let Some(index) = self.cached(version) {
            index
        } else {
            let index = Arc::new(
                self.map
                    .index(h, version.length)
                    .map_err(projection_error)?,
            );
            h.check()?;
            let units = 1 + index.offsets().len();
            while self.units.saturating_add(units) > INDEX_BUDGET {
                let Some(old) = self.order.pop_front() else {
                    break;
                };
                if let Some(evicted) = self.indexes.remove(&old) {
                    self.units -= 1 + evicted.offsets().len();
                }
            }
            self.units += units;
            self.order.push_back(version);
            self.indexes.insert(version, index.clone());
            index
        };
        h.check()?;
        Ok(PathEdit {
            map: Arc::clone(&self.map),
            index,
            version,
        })
    }
}
pub(super) struct PathEdit {
    map: Arc<ProjectPathMap>,
    index: Arc<ProjectionIndex>,
    version: FileVersion,
}
impl PathEdit {
    pub(super) fn visible(&self) -> u64 {
        self.index.length()
    }
    pub(super) fn projected(&self) -> bool {
        self.index.projected()
    }
    fn check(&self, h: &PinnedHandle) -> io::Result<()> {
        if h.version() != self.version {
            return Err(err(libc::EBUSY));
        }
        h.check()
    }
    /// In-place rename changes only ctime; exact PinnedHandle acceptance
    /// occurs first. Never adopt another file's projected bytes.
    pub(super) fn adopt_ctime(
        &mut self,
        before: FileVersion,
        after: FileVersion,
    ) -> io::Result<()> {
        if self.version != before || !before.same_except_ctime(after) {
            return Err(err(libc::EBUSY));
        }
        self.version = after;
        Ok(())
    }
    pub(super) fn read(&self, h: &PinnedHandle, offset: u64, size: usize) -> io::Result<Vec<u8>> {
        self.check(h)?;
        let data = self
            .map
            .read(h, self.version.length, &self.index, offset, size)
            .map_err(projection_error)?;
        self.check(h)?;
        Ok(data)
    }
    /// Projected first writes seed only the exact existing guest-visible
    /// prefix needed by the requested resize/write, matching OpenFile.
    /// No fallback to unprojected raw bytes.
    pub(super) fn prepare(
        &self,
        h: &PinnedHandle,
        state: &mut OpenFile,
        writable: bool,
        size: u64,
        errors: &[i32; 256],
    ) -> io::Result<()> {
        if !self.projected() || state.state() != -1 {
            return Ok(());
        }
        if !writable {
            return Err(err(libc::EBADF));
        }
        if size > MAX_EDIT {
            return state.resize(&plan(h, errors)?, MAX_EDIT + 1).map_err(host);
        }
        let length = size.min(self.visible());
        let mut seed = Vec::new();
        seed.try_reserve_exact(length as usize)
            .map_err(|_| err(libc::ENOMEM))?;
        let mut at = 0;
        while at < length {
            let bytes = self.read(h, at, (length - at).min(BLOCK as u64) as usize)?;
            if bytes.is_empty() {
                return Err(err(libc::EBUSY));
            }
            at += bytes.len() as u64;
            seed.extend(bytes);
        }
        self.check(h)?;
        state.seed(&seed).map_err(host)
    }
    /// Restore only existing project path occurrences from the exact pinned
    /// raw source. Callers hold the descriptor and publish with HostShare's
    /// same native commit lock/version checks.
    pub(super) fn restore(&self, h: &PinnedHandle, edited: &[u8]) -> io::Result<Vec<u8>> {
        self.check(h)?;
        let raw = h.snapshot_for_edit()?;
        let restored = self
            .map
            .restore(&raw, edited, &self.index)
            .map_err(projection_error)?;
        self.check(h)?;
        Ok(restored)
    }
}
