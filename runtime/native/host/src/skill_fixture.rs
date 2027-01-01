// Fixed synthetic package capability for the explicit disposable owner mode.
// Not a generic skill import endpoint. No caller path, bytes, provider or ID.
const FIXTURE_SKILL: &str = "native-skill-fixture";
const FIXTURE_MAIN: &[u8] =
    b"---\nname: native-skill-fixture\ndescription: Synthetic FUSE fixture\n---\nfixture\n";
const FIXTURE_ASSET: &[u8] = b"fixture\0\xffbinary";
fn fixture_row(enabled: bool) -> serde_json::Value {
    serde_json::json!({"id":FIXTURE_SKILL,"name":"Native fixture skill","description":"Synthetic FUSE fixture",
        "providers":[],"enabled":enabled,"bundle":{"main":"SKILL.md","files":2,"bytes":FIXTURE_MAIN.len()+FIXTURE_ASSET.len()}})
}
#[derive(Clone, Copy)]
pub(crate) struct FixtureSkillStamp {
    state: (u64, u64),
    directory: (u64, u64),
    bundle: (u64, u64),
    package: (u64, u64),
    main: FileVersion,
    asset: FileVersion,
}
/// Exact owner-writer acknowledgement for the explicit combined fixture.
/// Never serialized or exposed to a guest. Raw registry bytes remain the
/// existing native writer CAS, extended by the exact published file version.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct FixtureSkillReceipt {
    raw: Vec<u8>,
    version: FileVersion,
    present: bool,
}
impl FixtureSkillReceipt {
    pub(crate) fn present(&self) -> bool {
        self.present
    }
}
fn fixture_names(dir: &File, limit: usize) -> Result<std::collections::BTreeSet<Vec<u8>>> {
    let fd = unsafe { libc::openat(dir.as_raw_fd(), c".".as_ptr(), DIR) };
    if fd < 0 {
        return Err(skill_error());
    }
    let iter = unsafe { libc::fdopendir(fd) };
    if iter.is_null() {
        unsafe { libc::close(fd) };
        return Err(skill_error());
    }
    let mut names = std::collections::BTreeSet::new();
    let result = (|| loop {
        #[cfg(target_os = "macos")]
        unsafe {
            *libc::__error() = 0;
        }
        #[cfg(not(target_os = "macos"))]
        unsafe {
            *libc::__errno_location() = 0;
        }
        let entry = unsafe { libc::readdir(iter) };
        if entry.is_null() {
            #[cfg(target_os = "macos")]
            let e = unsafe { *libc::__error() };
            #[cfg(not(target_os = "macos"))]
            let e = unsafe { *libc::__errno_location() };
            return if e == 0 {
                Ok(names)
            } else {
                Err(skill_error())
            };
        }
        let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
        if matches!(name, b"." | b"..") {
            continue;
        }
        if !names.insert(name.to_vec()) || names.len() > limit {
            return Err(skill_error());
        }
    })();
    unsafe {
        libc::closedir(iter);
    }
    result
}
fn fixture_leaf(parent: &File, name: &CStr, bytes: &[u8]) -> Result<FileVersion> {
    let version = skill_mount_version(&stat_at(parent, name)?)?;
    let fd = file(unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), RD) })?;
    check_open(&fd, (version.dev, version.ino), true)?;
    let mut data = Vec::new();
    (&fd)
        .take((bytes.len() + 1) as u64)
        .read_to_end(&mut data)?;
    if data != bytes
        || FileVersion::from_metadata(&fd.metadata()?) != Some(version)
        || skill_mount_version(&stat_at(parent, name)?)? != version
    {
        return Err(skill_error());
    }
    Ok(version)
}
impl FixtureSkillStamp {
    fn registry_present(&self, raw: Option<&[u8]>) -> Result<bool> {
        // Only exact compiled fixture row is valid for this mode, even if an
        // unrelated registry was manually staged by a host process.
        let raw = raw.ok_or_else(skill_error)?;
        let value = skill_decode(Some(raw))?;
        let rows = value["skills"].as_object().ok_or_else(skill_error)?;
        if rows.is_empty() {
            return Ok(false);
        }
        if rows.len() != 1
            || !rows
                .get(FIXTURE_SKILL)
                .is_some_and(|r| *r == fixture_row(true) || *r == fixture_row(false))
        {
            return Err(skill_error());
        }
        Ok(true)
    }
    fn check_package(&self, pkg: &File) -> Result<()> {
        if checked_dir(pkg, true)? != self.package
            || fixture_names(pkg, 2)?
                != std::collections::BTreeSet::from([b"SKILL.md".to_vec(), b"asset.bin".to_vec()])
            || skill_mount_version(&stat_at(pkg, c"SKILL.md")?)? != self.main
            || skill_mount_version(&stat_at(pkg, c"asset.bin")?)? != self.asset
        {
            return Err(skill_error());
        }
        Ok(())
    }
    /// Recheck the exact generated package inside the sole writer lock
    /// immediately before publication, after any staged package move.
    pub(super) fn check_writer_package(
        &self,
        dir: &File,
        removing: bool,
        moved: Option<&File>,
    ) -> Result<()> {
        let bundle = skill_dir(dir, c".lyra-skills", false)?;
        self.check_tree(dir, &bundle, !removing)?;
        if removing {
            self.check_package(moved.ok_or_else(skill_error)?)?;
        }
        skill_dir_live(dir, c".lyra-skills", &bundle)
    }
    fn check_tree(&self, dir: &File, bundle: &File, present: bool) -> Result<()> {
        if checked_dir(dir, true)? != self.directory || checked_dir(bundle, true)? != self.bundle {
            return Err(skill_error());
        }
        let names = fixture_names(bundle, 1)?;
        if !present {
            return if names.is_empty() {
                Ok(())
            } else {
                Err(skill_error())
            };
        }
        if names != std::collections::BTreeSet::from([FIXTURE_SKILL.as_bytes().to_vec()]) {
            return Err(skill_error());
        }
        let name = cstring(FIXTURE_SKILL.as_bytes())?;
        let pkg = skill_dir(bundle, &name, false)?;
        self.check_package(&pkg)?;
        skill_dir_live(bundle, &name, &pkg)?;
        Ok(())
    }
}
impl StateRoot {
    pub(crate) fn fixture_skill_install(&self) -> Result<FixtureSkillStamp> {
        self.fixture_skill_install_inner(false)
            .map(|(stamp, _)| stamp)
    }
    pub(crate) fn fixture_skill_install_checked(
        &self,
    ) -> Result<(FixtureSkillStamp, FixtureSkillReceipt)> {
        let (stamp, receipt) = self.fixture_skill_install_inner(true)?;
        Ok((stamp, receipt.ok_or_else(skill_error)?))
    }
    fn fixture_skill_install_inner(
        &self,
        checked: bool,
    ) -> Result<(FixtureSkillStamp, Option<FixtureSkillReceipt>)> {
        // Existing owner root and exclusive skills lock; only an empty
        // disposable registry can create this synthetic package.
        let (root, dir) = self.skill_lock()?;
        if skill_raw(&dir)?.is_some() {
            return Err(skill_error());
        }
        let directory = checked_dir(&dir, true)?;
        let bundle = skill_dir(&dir, c".lyra-skills", true)?;
        if !fixture_names(&bundle, 0)?.is_empty() {
            return Err(skill_error());
        }
        let bundle_id = checked_dir(&bundle, true)?;
        let mut nonce = [0u8; 16];
        getrandom::getrandom(&mut nonce).map_err(|_| skill_error())?;
        let stage_name = cstring(format!(".import-{}", crate::hex(&nonce)).as_bytes())?;
        if unsafe { libc::mkdirat(dir.as_raw_fd(), stage_name.as_ptr(), 0o700) } < 0 {
            return Err(skill_error());
        }
        let stage = skill_dir(&dir, &stage_name, false)?;
        let package = checked_dir(&stage, true)?;
        write_new(&stage, c"SKILL.md", FIXTURE_MAIN)?;
        write_new(&stage, c"asset.bin", FIXTURE_ASSET)?;
        stage.sync_all()?;
        skill_dir_live(&root, c"skills", &dir)?;
        skill_dir_live(&dir, &stage_name, &stage)?;
        let stamp = FixtureSkillStamp {
            state: self.identity,
            directory,
            bundle: bundle_id,
            package,
            main: fixture_leaf(&stage, c"SKILL.md", FIXTURE_MAIN)?,
            asset: fixture_leaf(&stage, c"asset.bin", FIXTURE_ASSET)?,
        };
        // The existing writer must acquire the lock independently, compare
        // missing registry and exact staging identity, and publish import.
        drop(stage);
        drop(bundle);
        drop(dir);
        drop(root);
        let mut rows = serde_json::Map::new();
        rows.insert(FIXTURE_SKILL.into(), fixture_row(false));
        let next = serde_json::json!({"version":1,"revision":1,"skills":rows});
        let raw = serde_json::to_vec(&next).map_err(|_| skill_error())?;
        let header = serde_json::json!({"folderDevice":directory.0,"folderInode":directory.1,
            "kind":"import","skill":FIXTURE_SKILL,"stage":stage_name.to_str().map_err(|_|skill_error())?,
            "device":package.0,"inode":package.1});
        let version = if checked {
            self.skill_update_inner_versioned(&header, None, &raw, Some((None, &stamp)), || Ok(()))?
                .1
        } else {
            self.skill_update(&header, None, &raw)?;
            None
        };
        // Reconfirm exact generated package and raw registry publication.
        let (_root, dir) = self.skill_lock()?;
        let bundle = skill_dir(&dir, c".lyra-skills", false)?;
        if skill_raw(&dir)?.as_deref() != Some(raw.as_slice()) {
            return Err(skill_error());
        }
        stamp.check_tree(&dir, &bundle, true)?;
        let receipt = if checked {
            let version = version.ok_or_else(skill_error)?;
            if skill_mount_stat(&dir)? != Some(version) {
                return Err(skill_error());
            }
            Some(FixtureSkillReceipt {
                raw,
                version,
                present: true,
            })
        } else {
            None
        };
        Ok((stamp, receipt))
    }
    /// Read-only current receipt proof under the existing shared skills
    /// lock. Never opens package content other than legacy metadata checks.
    pub(crate) fn fixture_skill_revalidate(
        &self,
        stamp: &FixtureSkillStamp,
        expected: &FixtureSkillReceipt,
    ) -> Result<()> {
        if self.identity != stamp.state {
            return Err(skill_error());
        }
        let root = self.root()?;
        let dir = skill_dir(&root, c"skills", false)?;
        if unsafe { libc::flock(dir.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) } < 0 {
            return Err(skill_error());
        }
        let dir = SkillLock(dir);
        let bundle = skill_dir(&dir, c".lyra-skills", false)?;
        if skill_mount_stat(&dir)? != Some(expected.version)
            || skill_raw(&dir)?.as_deref() != Some(expected.raw.as_slice())
            || stamp.registry_present(Some(&expected.raw))? != expected.present
        {
            return Err(skill_error());
        }
        stamp.check_tree(&dir, &bundle, expected.present)?;
        skill_dir_live(&root, c"skills", &dir)?;
        skill_dir_live(&dir, c".lyra-skills", &bundle)?;
        self.verify()?;
        if skill_mount_stat(&dir)? != Some(expected.version) {
            return Err(skill_error());
        }
        Ok(())
    }
    pub(crate) fn fixture_skill_action(
        &self,
        stamp: &FixtureSkillStamp,
        action: &str,
    ) -> Result<serde_json::Value> {
        self.fixture_skill_action_inner(stamp, action, None)
            .map(|(v, _)| v)
    }
    pub(crate) fn fixture_skill_action_checked(
        &self,
        stamp: &FixtureSkillStamp,
        action: &str,
        expected: &FixtureSkillReceipt,
    ) -> Result<(serde_json::Value, FixtureSkillReceipt)> {
        let (value, receipt) = self.fixture_skill_action_inner(stamp, action, Some(expected))?;
        Ok((value, receipt.ok_or_else(skill_error)?))
    }
    fn fixture_skill_action_inner(
        &self,
        stamp: &FixtureSkillStamp,
        action: &str,
        expected: Option<&FixtureSkillReceipt>,
    ) -> Result<(serde_json::Value, Option<FixtureSkillReceipt>)> {
        if self.identity != stamp.state {
            return Err(skill_error());
        }
        let (_root, dir) = self.skill_lock()?;
        let bundle = skill_dir(&dir, c".lyra-skills", false)?;
        let old = skill_raw(&dir)?.ok_or_else(skill_error)?;
        if let Some(receipt) = expected {
            if !receipt.present
                || receipt.raw != old
                || skill_mount_stat(&dir)? != Some(receipt.version)
            {
                return Err(skill_error());
            }
        }
        if !stamp.registry_present(Some(&old))? {
            return Err(skill_error());
        }
        stamp.check_tree(&dir, &bundle, true)?;
        let mut next = skill_decode(Some(&old))?;
        let enabled = next["skills"][FIXTURE_SKILL]["enabled"]
            .as_bool()
            .ok_or_else(skill_error)?;
        let (kind, present, enabled) = match action {
            "enable" if !enabled => ("enable", true, true),
            "disable" if enabled => ("enable", true, false),
            "remove" if !enabled => ("remove", false, false),
            _ => return Err(Error::Project("Synthetic skill transition unavailable")),
        };
        let revision = next["revision"]
            .as_u64()
            .ok_or_else(skill_error)?
            .checked_add(1)
            .filter(|n| *n <= SKILL_REVISION)
            .ok_or_else(skill_error)?;
        next["revision"] = serde_json::json!(revision);
        if present {
            next["skills"][FIXTURE_SKILL] = fixture_row(enabled);
        } else {
            next["skills"]
                .as_object_mut()
                .ok_or_else(skill_error)?
                .remove(FIXTURE_SKILL);
        }
        let raw = serde_json::to_vec(&next).map_err(|_| skill_error())?;
        drop(bundle);
        drop(dir);
        drop(_root);
        let header = serde_json::json!({"folderDevice":stamp.directory.0,
            "folderInode":stamp.directory.1,"kind":kind,"skill":FIXTURE_SKILL});
        let (receipt, version) = if let Some(expected) = expected {
            self.skill_update_inner_versioned(
                &header,
                Some(&old),
                &raw,
                Some((Some(expected.version), stamp)),
                || Ok(()),
            )?
        } else {
            (self.skill_update(&header, Some(&old), &raw)?, None)
        };
        // Only clean the exact generated trash package returned by the
        // native transaction. No arbitrary recursive delete or path input.
        let (_root, dir) = self.skill_lock()?;
        let bundle = skill_dir(&dir, c".lyra-skills", false)?;
        if skill_raw(&dir)?.as_deref() != Some(raw.as_slice()) {
            return Err(skill_error());
        }
        stamp.check_tree(&dir, &bundle, present)?;
        if !present {
            if !skill_keys(&receipt, &["trash", "identity"])
                || receipt["identity"] != serde_json::json!([stamp.package.0, stamp.package.1])
            {
                return Err(skill_error());
            }
            let name = receipt["trash"]
                .as_str()
                .filter(|s| {
                    s.strip_prefix(".removed-")
                        .is_some_and(|x| crate::projects::hex_lower(x, 32, 32))
                })
                .ok_or_else(skill_error)?;
            let trash = cstring(name.as_bytes())?;
            let pkg = skill_dir(&dir, &trash, false)?;
            stamp.check_package(&pkg)?;
            skill_dir_live(&dir, &trash, &pkg)?;
            for leaf in [c"SKILL.md", c"asset.bin"] {
                if unsafe { libc::unlinkat(pkg.as_raw_fd(), leaf.as_ptr(), 0) } < 0 {
                    return Err(skill_error());
                }
            }
            if unsafe { libc::unlinkat(dir.as_raw_fd(), trash.as_ptr(), libc::AT_REMOVEDIR) } < 0 {
                return Err(skill_error());
            }
            let _ = dir.sync_all();
        }
        let committed = if expected.is_some() {
            let version = version.ok_or_else(skill_error)?;
            if skill_mount_stat(&dir)? != Some(version) {
                return Err(skill_error());
            }
            Some(FixtureSkillReceipt {
                raw,
                version,
                present,
            })
        } else {
            None
        };
        Ok((
            serde_json::json!({"installed":present,"enabled":enabled}),
            committed,
        ))
    }
}
