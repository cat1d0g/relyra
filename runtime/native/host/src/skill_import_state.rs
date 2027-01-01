// Included with the single POSIX state owner. A native background effect
// reads a pinned source and fills an unpublished private stage; only the
// existing state worker can perform the registry CAS/rename.
const SKILL_IMPORT_SOURCE: Error =
    Error::Project("Выберите отдельную локальную папку или ZIP навыка.");
const SKILL_IMPORT_CHANGED: Error = Error::Project("Пакет изменился во время импорта.");
const SKILL_IMPORT_UNCERTAIN: Error = Error::State("Native skill import state uncertain");

fn import_stamp(meta: &fs::Metadata) -> (u64, u64, u32, u64, i64, i64, i64, i64, u64) {
    (
        meta.dev(),
        meta.ino(),
        meta.mode(),
        meta.len(),
        meta.mtime(),
        meta.mtime_nsec(),
        meta.ctime(),
        meta.ctime_nsec(),
        meta.nlink(),
    )
}

pub(crate) struct SkillImportResult {
    row: serde_json::Value,
    receipt: lyra_runtime_core::DirectoryImport,
}
pub(crate) struct SkillImportSource {
    path: PathBuf,
    file: File,
    stamp: (u64, u64, u32, u64, i64, i64, i64, i64, u64),
    main: Option<String>,
    zip: bool,
    fallback: String,
    stage: File,
}
impl SkillImportSource {
    fn verify(&self) -> Result<()> {
        if fs::canonicalize(&self.path).map_err(|_| SKILL_IMPORT_CHANGED)? != self.path
            || import_stamp(&fs::symlink_metadata(&self.path).map_err(|_| SKILL_IMPORT_CHANGED)?)
                != self.stamp
            || import_stamp(&self.file.metadata()?) != self.stamp
        {
            return Err(SKILL_IMPORT_CHANGED);
        }
        Ok(())
    }
    pub(crate) fn copy(self) -> Result<SkillImportResult> {
        self.verify()?;
        let receipt = if self.zip {
            crate::skill_zip::owner_zip_copy(&self.file, &self.stage)?
        } else {
            lyra_runtime_core::owner_directory_copy(&self.file, &self.stage)
                .map_err(Error::Project)?
        };
        self.verify()?;
        let (main, size) = crate::skill_metadata::selected(&receipt, self.main.as_deref())?;
        let parts = skill_path(main)?;
        let (leaf, parents) = parts.split_last().ok_or_else(skill_error)?;
        let mut dir = self.stage.try_clone()?;
        let mut pins = Vec::new();
        for p in parents {
            let child = skill_dir(&dir, p, false)?;
            pins.push((dir, p, child.try_clone()?));
            dir = child;
        }
        let id = check_file(&stat_at(&dir, leaf)?, true)?;
        let file = file(unsafe { libc::openat(dir.as_raw_fd(), leaf.as_ptr(), RD) })?;
        check_open(&file, id, true)?;
        let before = file.metadata()?;
        if before.len() != size {
            return Err(SKILL_IMPORT_CHANGED);
        }
        let header = crate::skill_metadata::read_header(&file, size)?;
        if import_stamp(&file.metadata()?) != import_stamp(&before)
            || check_file(&stat_at(&dir, leaf)?, true)? != id
        {
            return Err(SKILL_IMPORT_CHANGED);
        }
        for (p, n, child) in &pins {
            skill_dir_live(p, n, child)?;
        }
        receipt
            .verify_private_stage(&self.stage)
            .map_err(Error::Project)?;
        let row = crate::skill_metadata::row(&header, &self.fallback, main, &receipt);
        Ok(SkillImportResult { row, receipt })
    }
}
pub(crate) struct SkillImportStage {
    folder: (u64, u64),
    name: CString,
    file: File,
    identity: (u64, u64),
}
impl SkillImportStage {
    fn verify(&self, parent: &File) -> Result<()> {
        if checked_dir(parent, true)? != self.folder
            || checked_dir(&self.file, true)? != self.identity
        {
            return Err(SKILL_IMPORT_UNCERTAIN);
        }
        skill_dir_live(parent, &self.name, &self.file).map_err(|_| SKILL_IMPORT_UNCERTAIN)
    }
}
// Cleanup only the exact pinned private stage, never the source or a
// published bundle. Every descent uses nofollow descriptor-relative lookup;
// refuse an unexpected special/redirected entry rather than follow it.
fn remove_skill_stage_entries(dir: &File, depth: usize, remaining: &mut usize) -> Result<()> {
    if depth > 32 {
        return Err(SKILL_IMPORT_UNCERTAIN);
    }
    let raw = unsafe { libc::openat(dir.as_raw_fd(), c".".as_ptr(), DIR) };
    if raw < 0 {
        return Err(SKILL_IMPORT_UNCERTAIN);
    }
    let iter = unsafe { libc::fdopendir(raw) };
    if iter.is_null() {
        unsafe { libc::close(raw) };
        return Err(SKILL_IMPORT_UNCERTAIN);
    }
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
                Ok(())
            } else {
                Err(SKILL_IMPORT_UNCERTAIN)
            };
        }
        let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_owned();
        if matches!(name.to_bytes(), b"." | b"..") {
            continue;
        }
        *remaining = remaining.checked_sub(1).ok_or(SKILL_IMPORT_UNCERTAIN)?;
        let st = stat_at(dir, &name)?;
        let flags = if st.st_mode as u32 & 0o170000 == 0o040000 {
            let child = skill_dir(dir, &name, false)?;
            remove_skill_stage_entries(&child, depth + 1, remaining)?;
            skill_dir_live(dir, &name, &child)?;
            libc::AT_REMOVEDIR
        } else {
            let id = check_file(&st, true)?;
            let fd = file(unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), RD) })?;
            check_open(&fd, id, true)?;
            if check_file(&stat_at(dir, &name)?, true)? != id {
                return Err(SKILL_IMPORT_UNCERTAIN);
            }
            0
        };
        if unsafe { libc::unlinkat(dir.as_raw_fd(), name.as_ptr(), flags) } != 0 {
            return Err(SKILL_IMPORT_UNCERTAIN);
        }
    })();
    unsafe { libc::closedir(iter) };
    result
}
fn exact_private_skill_name(name: &CStr, prefix: &[u8]) -> bool {
    name.to_bytes().strip_prefix(prefix).is_some_and(|suffix| {
        suffix.len() == 32
            && suffix
                .iter()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    })
}
impl StateRoot {
    pub(crate) fn create_skill_import(
        &self,
        source: &Path,
        home: &Path,
        main: Option<String>,
    ) -> Result<(SkillImportStage, SkillImportSource)> {
        self.create_skill_import_pinned(source, home, main, None)
    }
    pub(crate) fn create_skill_import_pinned(
        &self,
        source: &Path,
        home: &Path,
        main: Option<String>,
        expected: Option<(u64, u64)>,
    ) -> Result<(SkillImportStage, SkillImportSource)> {
        self.verify()?;
        if !source.is_absolute()
            || source.as_os_str().as_bytes().len() > 4096
            || fs::canonicalize(source).map_err(|_| SKILL_IMPORT_SOURCE)? != source
            || source == fs::canonicalize(home).map_err(|_| SKILL_IMPORT_SOURCE)?
            || source.parent().is_none()
            || overlap(source, self.path())?
        {
            return Err(SKILL_IMPORT_SOURCE);
        }
        let before = fs::symlink_metadata(source)?;
        if expected.is_some_and(|id| id != (before.dev(), before.ino())) {
            return Err(SKILL_IMPORT_CHANGED);
        }
        let zip = before.is_file()
            && before.nlink() == 1
            && source
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.eq_ignore_ascii_case("zip"));
        if !before.is_dir() && !zip {
            return Err(SKILL_IMPORT_SOURCE);
        }
        let path = source.to_owned();
        let fallback = (if zip {
            path.file_stem()
        } else {
            path.file_name()
        })
        .and_then(|s| s.to_str())
        .ok_or(SKILL_IMPORT_SOURCE)?
        .to_owned();
        let source_file = file(unsafe {
            libc::open(
                cstring(source.as_os_str().as_bytes())?.as_ptr(),
                if zip { RD } else { DIR },
            )
        })?;
        let stamp = import_stamp(&before);
        if import_stamp(&source_file.metadata()?) != stamp {
            return Err(SKILL_IMPORT_CHANGED);
        }
        if let Some(main) = main.as_deref() {
            lyra_runtime_core::owner_package_path(main).map_err(Error::Project)?;
        }
        let (root, folder) = self.skill_lock()?;
        let folder_id = checked_dir(&folder, true)?;
        // The package mount location is exactly the existing private root.
        let bundle = skill_dir(&folder, c".lyra-skills", true)?;
        skill_dir_live(&folder, c".lyra-skills", &bundle)?;
        let mut random = [0_u8; 16];
        getrandom::getrandom(&mut random).map_err(|_| SKILL_IMPORT_UNCERTAIN)?;
        let stage_name = cstring(format!(".import-{}", crate::hex(&random)).as_bytes())?;
        if unsafe { libc::mkdirat(folder.as_raw_fd(), stage_name.as_ptr(), 0o700) } != 0 {
            return Err(SKILL_IMPORT_UNCERTAIN);
        }
        let stage_file = skill_dir(&folder, &stage_name, false)?;
        let stage = SkillImportStage {
            folder: folder_id,
            name: stage_name,
            identity: checked_dir(&stage_file, true)?,
            file: stage_file,
        };
        stage.verify(&folder)?;
        skill_dir_live(&root, c"skills", &folder)?;
        self.verify()?;
        let input = SkillImportSource {
            path,
            file: source_file,
            stamp,
            main,
            zip,
            fallback,
            stage: stage.file.try_clone()?,
        };
        Ok((stage, input))
    }
    pub(crate) fn discard_skill_import(&self, stage: &SkillImportStage) -> Result<()> {
        if !exact_private_skill_name(&stage.name, b".import-") {
            return Err(SKILL_IMPORT_UNCERTAIN);
        }
        self.discard_private_skill_dir(stage)
    }
    pub(crate) fn purge_skill_tombstone(&self, tombstone: &SkillImportStage) -> Result<()> {
        if !exact_private_skill_name(&tombstone.name, b".removed-") {
            return Err(SKILL_CLEANUP_FAILED);
        }
        self.discard_private_skill_dir(tombstone)
    }
    // Shared descriptor-only removal mechanics, but distinct admission
    // above: an unpublished native import stage is not a committed
    // removal tombstone. No caller path or original package name accepted.
    fn discard_private_skill_dir(&self, stage: &SkillImportStage) -> Result<()> {
        let root = self.root()?;
        let folder = skill_dir(&root, c"skills", false)?;
        stage.verify(&folder)?;
        let mut remaining = SKILL_ENTRIES;
        remove_skill_stage_entries(&stage.file, 0, &mut remaining)?;
        self.verify()?;
        skill_dir_live(&root, c"skills", &folder)?;
        stage.verify(&folder)?;
        if unsafe { libc::unlinkat(folder.as_raw_fd(), stage.name.as_ptr(), libc::AT_REMOVEDIR) }
            != 0
        {
            return Err(SKILL_IMPORT_UNCERTAIN);
        }
        folder.sync_all()?;
        Ok(())
    }
    #[cfg(test)]
    pub(crate) fn publish_skill_import(
        &self,
        stage: &SkillImportStage,
        result: SkillImportResult,
    ) -> Result<serde_json::Value> {
        self.publish_skill_locked(stage, result, self.skill_lock()?)
    }
    pub(crate) fn publish_skill_locked(
        &self,
        stage: &SkillImportStage,
        result: SkillImportResult,
        scope: (File, SkillLock),
    ) -> Result<serde_json::Value> {
        let SkillImportResult { row, receipt } = result;
        receipt
            .verify_private_stage(&stage.file)
            .map_err(Error::Project)?;
        stage.verify(&scope.1)?;
        let raw = skill_raw(&scope.1)?;
        let mut data = owner_skill_data(raw.as_deref())?;
        let id = import_owner_skill(&mut data, row)?;
        let bytes = owner_skill_update_bytes(&mut data)?;
        let header = serde_json::json!({"folderDevice":stage.folder.0,"folderInode":stage.folder.1,
            "kind":"import","skill":id,"stage":stage.name.to_str().map_err(|_|SKILL_IMPORT_UNCERTAIN)?,
            "device":stage.identity.0,"inode":stage.identity.1});
        self.skill_update_locked(scope, &header, raw.as_deref(), &bytes, None, || {
            // The same exact package has been renamed under the owner lock.
            // Any changed entry aborts the existing transaction/rollback.
            receipt
                .verify_private_stage(&stage.file)
                .map_err(Error::Project)
        })?;
        owner_skill_view(&data)
    }
}
