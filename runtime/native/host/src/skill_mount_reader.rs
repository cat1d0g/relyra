// Included in the existing POSIX StateRoot module after skill_state.rs.
// Direct Rust read-only adapter for the managed resource mount. Reuses the
// existing exact owner root lock, registry schema and directory flock; no
// new writer, package import, discovery, network, or generic path endpoint.
use lyra_runtime_core::{
    file_service_mutation::FileVersion,
    skill_view::{RegistrySnapshot, SkillMountSpec, SkillRegistrySource, SkillView},
};
use std::sync::Arc;

fn skill_mount_ids(raw: Option<&[u8]>) -> Result<std::collections::BTreeSet<String>> {
    lyra_runtime_core::skill_registry_schema::enabled_ids(raw).map_err(|_| skill_error())
}
#[allow(clippy::unnecessary_cast)] // Darwin/Linux st_* types differ
fn skill_mount_version(st: &libc::stat) -> Result<FileVersion> {
    check_file(st, true)?;
    if st.st_size < 0 || st.st_size as u64 > SKILL_LIMIT as u64 {
        return Err(skill_error());
    }
    Ok(FileVersion {
        dev: st.st_dev as u64,
        ino: st.st_ino as u64,
        length: st.st_size as u64,
        mtime: st.st_mtime as i64,
        mtime_ns: st.st_mtime_nsec as i64,
        ctime: st.st_ctime as i64,
        ctime_ns: st.st_ctime_nsec as i64,
        mode: st.st_mode as u32 & 0o7777,
    })
}
pub(super) fn skill_mount_stat(dir: &File) -> Result<Option<FileVersion>> {
    match stat_at(dir, c"registry.json") {
        Ok(st) => Ok(Some(skill_mount_version(&st)?)),
        Err(e) if missing(&e) => Ok(None),
        Err(e) => Err(e),
    }
}
struct NativeSkillMountSource {
    state: Arc<StateRoot>,
    directory: (u64, u64),
    bundle: (u64, u64),
    cache: Option<Arc<RegistrySnapshot>>,
    fixture: Option<FixtureSkillStamp>,
    fixture_present: Option<bool>,
}
impl NativeSkillMountSource {
    fn pins_live(&self, root: &File, dir: &File, bundle: &File) -> Result<()> {
        self.state.verify()?;
        skill_dir_live(root, c"skills", dir)?;
        skill_dir_live(dir, c".lyra-skills", bundle)?;
        if checked_dir(dir, true)? != self.directory || checked_dir(bundle, true)? != self.bundle {
            return Err(skill_error());
        }
        Ok(())
    }
    fn checked_snapshot(&mut self) -> Result<Arc<RegistrySnapshot>> {
        let root = self.state.root()?;
        // Never create a directory or registry on a read path. Existing
        // writers take the same exclusive directory flock; a shared,
        // nonblocking reader cannot race a cooperative package publication.
        let dir = skill_dir(&root, c"skills", false)?;
        if unsafe { libc::flock(dir.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) } < 0 {
            return Err(skill_error());
        }
        let dir = SkillLock(dir);
        let bundle = skill_dir(&dir, c".lyra-skills", false)?;
        self.pins_live(&root, &dir, &bundle)?;
        let version = skill_mount_stat(&dir)?;
        let (receipt, present) = if let Some(cached) = self
            .cache
            .as_ref()
            .filter(|v| v.matches_version(self.directory, version))
        {
            (Arc::clone(cached), self.fixture_present)
        } else {
            let raw = if let Some(expected) = version {
                let fd =
                    file(unsafe { libc::openat(dir.as_raw_fd(), c"registry.json".as_ptr(), RD) })?;
                check_open(&fd, (expected.dev, expected.ino), true)?;
                if FileVersion::from_metadata(&fd.metadata()?) != Some(expected) {
                    return Err(skill_error());
                }
                let mut raw = Vec::new();
                (&fd).take(SKILL_LIMIT as u64 + 1).read_to_end(&mut raw)?;
                if raw.len() as u64 != expected.length
                    || FileVersion::from_metadata(&fd.metadata()?) != Some(expected)
                {
                    return Err(skill_error());
                }
                check_open(&fd, (expected.dev, expected.ino), true)?;
                Some(raw)
            } else {
                None
            };
            let ids = skill_mount_ids(raw.as_deref())?;
            let present = self
                .fixture
                .as_ref()
                .map(|f| f.registry_present(raw.as_deref()))
                .transpose()?;
            (
                Arc::new(RegistrySnapshot::from_validated(
                    self.directory,
                    version,
                    raw,
                    ids,
                )?),
                present,
            )
        };
        if let Some(fixture) = self.fixture.as_ref() {
            fixture.check_tree(&dir, &bundle, present.ok_or_else(skill_error)?)?;
        }
        // Full stat stamp and private directory identities must still match
        // even on a hot cache hit or absent registry. Bytes never published
        // if a noncooperative replacement occurs during the checked read.
        if skill_mount_stat(&dir)? != version {
            return Err(skill_error());
        }
        self.pins_live(&root, &dir, &bundle)?;
        self.cache = Some(Arc::clone(&receipt));
        self.fixture_present = present;
        Ok(receipt)
    }
}
impl SkillRegistrySource for NativeSkillMountSource {
    fn snapshot(&mut self) -> io::Result<Arc<RegistrySnapshot>> {
        match self.checked_snapshot() {
            Ok(snapshot) => Ok(snapshot),
            Err(_) => {
                self.cache = None;
                self.fixture_present = None;
                Err(io::Error::from_raw_os_error(libc::EIO))
            }
        }
    }
}
impl StateRoot {
    /// The same fixed owner-admitted reserved skill mount as the ordinary
    /// adapter. Bundle initialization uses the existing locked owner action,
    /// then all three private directory identities are pinned again.
    pub(crate) fn ordinary_skill_spec(&self)->Result<SkillMountSpec>{
        self.skill_read(&serde_json::json!({"operation":"bundle-root"}))?;
        let root=self.root()?;
        let dir=skill_dir(&root,c"skills",false)?;
        let bundle=skill_dir(&dir,c".lyra-skills",false)?;
        let directory=checked_dir(&dir,true)?;
        let bundle_id=checked_dir(&bundle,true)?;
        skill_dir_live(&root,c"skills",&dir)?;
        skill_dir_live(&dir,c".lyra-skills",&bundle)?;
        self.verify()?;
        Ok(SkillMountSpec{state_root:self.path.clone(),state_identity:self.identity,
            skills_identity:directory,bundle_identity:bundle_id})
    }
    /// The owner already admitted these fixed private directories and their
    /// package content; this method opens read-only, pins exact identities,
    /// shares the owner lock, and never accepts a path/ID from the guest.
    #[cfg(test)]
    pub(crate) fn native_skill_view(self: &Arc<Self>) -> Result<SkillView> {
        self.native_skill_view_inner(None)
    }
    pub(crate) fn native_fixture_skill_view(
        self: &Arc<Self>,
        fixture: FixtureSkillStamp,
    ) -> Result<SkillView> {
        if fixture.state != self.identity {
            return Err(skill_error());
        }
        self.native_skill_view_inner(Some(fixture))
    }
    fn native_skill_view_inner(
        self: &Arc<Self>,
        fixture: Option<FixtureSkillStamp>,
    ) -> Result<SkillView> {
        let root = self.root()?;
        let dir = skill_dir(&root, c"skills", false)?;
        let bundle = skill_dir(&dir, c".lyra-skills", false)?;
        let directory = checked_dir(&dir, true)?;
        let bundle_id = checked_dir(&bundle, true)?;
        skill_dir_live(&root, c"skills", &dir)?;
        skill_dir_live(&dir, c".lyra-skills", &bundle)?;
        let source = NativeSkillMountSource {
            state: Arc::clone(self),
            directory,
            bundle: bundle_id,
            cache: None,
            fixture,
            fixture_present: None,
        };
        SkillView::new(
            SkillMountSpec {
                state_root: self.path.clone(),
                state_identity: self.identity,
                skills_identity: directory,
                bundle_identity: bundle_id,
            },
            Box::new(source),
        )
        .map_err(|_| skill_error())
    }
}
include!("skill_fixture.rs");
#[cfg(test)]
#[path = "skill_mount_reader_tests.rs"]
mod skill_mount_reader_tests;
