// Included in the POSIX state implementation: the same private directory
// flock protects the reader and the complete native package/registry commit.
// Native readers and import completion run on the same state worker.
const SKILL_LIMIT: usize = 512 * 1024;
const SKILL_ENTRIES: usize = 4096;
const SKILL_BYTES: u64 = 512 * 1024 * 1024;
fn skill_error() -> Error {
    Error::Project("Реестр навыков повреждён или недоступен. Исходный файл сохранён.")
}
use lyra_runtime_core::skill_registry_schema::{skill_id, skill_keys, SKILL_REVISION};
fn skill_path(name: &str) -> Result<Vec<CString>> {
    if name.is_empty() || name.len() > 1024 {
        return Err(skill_error());
    }
    let parts = StateRoot::parts(name)?;
    if parts.len() > 32
        || parts.iter().any(|p| {
            let b = p.to_bytes();
            b.len() > 255
                || b.starts_with(b".")
                || b.ends_with(b".")
                || b.ends_with(b" ")
                || b.iter()
                    .any(|c| *c < 32 || *c == 127 || b"<>:\"|?*".contains(c))
        })
    {
        return Err(skill_error());
    }
    Ok(parts)
}
fn skill_decode(raw: Option<&[u8]>) -> Result<serde_json::Value> {
    let v = if let Some(raw) = raw {
        if raw.len() > SKILL_LIMIT || raw.starts_with(b"\xef\xbb\xbf") {
            return Err(skill_error());
        }
        crate::strict_json::parse(raw).map_err(|_| skill_error())?
    } else {
        serde_json::json!({"version":1,"revision":0,"skills":{}})
    };
    lyra_runtime_core::skill_registry_schema::validate(&v, skill_error, |main| {
        skill_path(main)?;
        if !main.to_ascii_lowercase().ends_with(".md") {
            return Err(skill_error());
        }
        Ok(())
    })?;
    Ok(v)
}
fn skill_transition(
    old: &serde_json::Value,
    new: &serde_json::Value,
    key: &str,
    op: &str,
) -> Result<()> {
    if !skill_id(key)
        || old["revision"].as_u64().and_then(|r| r.checked_add(1)) != new["revision"].as_u64()
    {
        return Err(skill_error());
    }
    let mut old_rows = old["skills"].as_object().ok_or_else(skill_error)?.clone();
    let mut new_rows = new["skills"].as_object().ok_or_else(skill_error)?.clone();
    let before = old_rows.shift_remove(key);
    let after = new_rows.shift_remove(key);
    if old_rows != new_rows {
        return Err(skill_error());
    }
    match (op, before, after) {
        ("save", prev, Some(next))
            if next.get("body").is_some()
                && next["enabled"] == false
                && !prev.as_ref().is_some_and(|p| p.get("body").is_none()) =>
        {
            Ok(())
        }
        ("enable", Some(mut prev), Some(next)) if prev["enabled"] != next["enabled"] => {
            prev["enabled"] = next["enabled"].clone();
            if prev == next {
                Ok(())
            } else {
                Err(skill_error())
            }
        }
        ("import", None, Some(next))
            if next.get("bundle").is_some() && next["enabled"] == false =>
        {
            Ok(())
        }
        ("remove", Some(_), None) => Ok(()),
        _ => Err(skill_error()),
    }
}
fn skill_raw(fd: &File) -> Result<Option<Vec<u8>>> {
    let st = match stat_at(fd, c"registry.json") {
        Ok(st) => st,
        Err(e) if missing(&e) => return Ok(None),
        Err(e) => return Err(e),
    };
    let id = check_file(&st, true)?;
    let mut file = file(unsafe { libc::openat(fd.as_raw_fd(), c"registry.json".as_ptr(), RD) })?;
    check_open(&file, id, true)?;
    let mut raw = Vec::new();
    (&mut file)
        .take(SKILL_LIMIT as u64 + 1)
        .read_to_end(&mut raw)?;
    let after = stat_at(fd, c"registry.json")?;
    if raw.len() > SKILL_LIMIT
        || raw.len() as u64 != file.metadata()?.len()
        || raw.len() as u64 != st.st_size as u64
        || check_file(&after, true)? != id
    {
        return Err(skill_error());
    }
    Ok(Some(raw))
}
fn skill_dir(parent: &File, name: &CStr, create: bool) -> Result<File> {
    if create
        && unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) } < 0
        && io::Error::last_os_error().kind() != io::ErrorKind::AlreadyExists
    {
        return Err(skill_error());
    }
    let st = stat_at(parent, name)?;
    let fd = mount_dir(parent, name)?;
    if checked_dir(&fd, true)? != (st.st_dev as u64, st.st_ino as u64) {
        return Err(skill_error());
    }
    Ok(fd)
}
fn skill_dir_live(parent: &File, name: &CStr, fd: &File) -> Result<()> {
    if checked_dir(&skill_dir(parent, name, false)?, true)? != checked_dir(fd, true)? {
        return Err(skill_error());
    }
    Ok(())
}
fn skill_absent(parent: &File, name: &CStr) -> Result<()> {
    match stat_at(parent, name) {
        Err(e) if missing(&e) => Ok(()),
        _ => Err(skill_error()),
    }
}
fn skill_move(src: &File, a: &CStr, dst: &File, b: &CStr) -> Result<()> {
    skill_absent(dst, b)?;
    rename_mount(src, a, dst, b)
}
fn skill_main(dir: &File, main: &str, max: u64) -> Result<()> {
    let parts = skill_path(main)?;
    let (leaf, parents) = parts.split_last().ok_or_else(skill_error)?;
    let mut parent = dir.try_clone()?;
    for p in parents {
        parent = skill_dir(&parent, p, false)?;
    }
    let st = stat_at(&parent, leaf)?;
    let id = check_file(&st, true)?;
    let fd = file(unsafe { libc::openat(parent.as_raw_fd(), leaf.as_ptr(), RD) })?;
    check_open(&fd, id, true)?;
    if fd.metadata()?.len() == 0 || fd.metadata()?.len() > max {
        return Err(skill_error());
    }
    Ok(())
}
#[derive(Default)]
struct SkillCounts {
    entries: usize,
    files: u64,
    bytes: u64,
}
fn skill_scan(dir: &File, depth: usize, c: &mut SkillCounts) -> Result<()> {
    if depth > 32 {
        return Err(skill_error());
    }
    let raw = unsafe { libc::openat(dir.as_raw_fd(), c".".as_ptr(), DIR) };
    if raw < 0 {
        return Err(skill_error());
    }
    let iter = unsafe { libc::fdopendir(raw) };
    if iter.is_null() {
        unsafe { libc::close(raw) };
        return Err(skill_error());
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
            return if e == 0 { Ok(()) } else { Err(skill_error()) };
        }
        let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
        if matches!(name.to_bytes(), b"." | b"..") {
            continue;
        }
        skill_path(name.to_str().map_err(|_| skill_error())?)?;
        c.entries += 1;
        if c.entries > SKILL_ENTRIES {
            return Err(skill_error());
        }
        let st = stat_at(dir, name)?;
        if st.st_mode as u32 & 0o170000 == 0o040000 {
            let child = skill_dir(dir, name, false)?;
            skill_scan(&child, depth + 1, c)?;
            skill_dir_live(dir, name, &child)?;
        } else {
            let id = check_file(&st, true)?;
            let fd = file(unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), RD) })?;
            check_open(&fd, id, true)?;
            let n = fd.metadata()?.len();
            c.files += 1;
            c.bytes = c.bytes.checked_add(n).ok_or_else(skill_error)?;
            if c.bytes > SKILL_BYTES || check_file(&stat_at(dir, name)?, true)? != id {
                return Err(skill_error());
            }
        }
    })();
    unsafe { libc::closedir(iter) };
    result
}
pub(crate) struct SkillLock(File);
impl std::ops::Deref for SkillLock {
    type Target = File;
    fn deref(&self) -> &File {
        &self.0
    }
}
impl Drop for SkillLock {
    fn drop(&mut self) {
        // Explicit release also handles a transient inherited descriptor while
        // a different worker thread forks/execs a child with CLOEXEC.
        unsafe {
            libc::flock(self.0.as_raw_fd(), libc::LOCK_UN);
        }
    }
}
impl StateRoot {
    fn skill_lock(&self) -> Result<(File, SkillLock)> {
        self.try_skill_lock()?.ok_or_else(skill_error)
    }
    pub(crate) fn try_skill_lock(&self) -> Result<Option<(File, SkillLock)>> {
        self.verify()?;
        let root = self.root()?;
        let fd = skill_dir(&root, c"skills", true)?;
        if unsafe { libc::flock(fd.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::WouldBlock {
                return Ok(None);
            }
            return Err(skill_error());
        }
        let fd = SkillLock(fd);
        skill_dir_live(&root, c"skills", &fd)?;
        Ok(Some((root, fd)))
    }
    #[cfg(test)]
    pub fn skill_snapshot(&self) -> Result<(Option<Vec<u8>>, [u64; 2])> {
        let (_root, fd) = self.skill_lock()?;
        let raw = skill_raw(&fd)?;
        skill_decode(raw.as_deref())?;
        let id = checked_dir(&fd, true)?;
        Ok((raw, [id.0, id.1]))
    }
    pub fn skill_update(
        &self,
        header: &serde_json::Value,
        expected: Option<&[u8]>,
        new: &[u8],
    ) -> Result<serde_json::Value> {
        self.skill_update_inner(header, expected, new, || Ok(()))
    }
    fn skill_update_inner(
        &self,
        header: &serde_json::Value,
        expected: Option<&[u8]>,
        new: &[u8],
        before_publish: impl FnOnce() -> Result<()>,
    ) -> Result<serde_json::Value> {
        self.skill_update_inner_versioned(header, expected, new, None, before_publish)
            .map(|(v, _)| v)
    }
    // Existing sole writer; only the explicit synthetic composite fixture
    // opts into versioned CAS + a sealed commit acknowledgement. Ordinary
    // state-RPC writer uses None and retains its exact previous behavior.
    fn skill_update_inner_versioned(
        &self,
        header: &serde_json::Value,
        expected: Option<&[u8]>,
        new: &[u8],
        checked: Option<(
            Option<lyra_runtime_core::file_service_mutation::FileVersion>,
            &native_skill_mount_adapter::FixtureSkillStamp,
        )>,
        before_publish: impl FnOnce() -> Result<()>,
    ) -> Result<(
        serde_json::Value,
        Option<lyra_runtime_core::file_service_mutation::FileVersion>,
    )> {
        self.skill_update_locked(
            self.skill_lock()?,
            header,
            expected,
            new,
            checked,
            before_publish,
        )
    }
    // Typed native owner operations can keep their initial read, decision
    // and publication under the same exact flock. Existing internal fixture
    // paths pass the scope acquired above with unchanged CAS semantics.
    fn skill_update_locked(
        &self,
        (root, fd): (File, SkillLock),
        header: &serde_json::Value,
        expected: Option<&[u8]>,
        new: &[u8],
        checked: Option<(
            Option<lyra_runtime_core::file_service_mutation::FileVersion>,
            &native_skill_mount_adapter::FixtureSkillStamp,
        )>,
        before_publish: impl FnOnce() -> Result<()>,
    ) -> Result<(
        serde_json::Value,
        Option<lyra_runtime_core::file_service_mutation::FileVersion>,
    )> {
        let identity = checked_dir(&fd, true)?;
        if header["folderDevice"].as_u64() != Some(identity.0)
            || header["folderInode"].as_u64() != Some(identity.1)
        {
            return Err(skill_error());
        }
        if let Some((version, _)) = checked {
            if native_skill_mount_adapter::skill_mount_stat(&fd)? != version {
                return Err(skill_error());
            }
        }
        let raw = skill_raw(&fd)?;
        if let Some((version, _)) = checked {
            if native_skill_mount_adapter::skill_mount_stat(&fd)? != version {
                return Err(skill_error());
            }
        }
        if raw.as_deref() != expected {
            return Err(Error::Project("Реестр навыков изменился"));
        }
        let old = skill_decode(raw.as_deref())?;
        let next = skill_decode(Some(new))?;
        let op = header["kind"].as_str().ok_or_else(skill_error)?;
        let key = header["skill"].as_str().ok_or_else(skill_error)?;
        skill_transition(&old, &next, key, op)?;
        let name = cstring(key.as_bytes())?;
        let mut moved = None; // src directory, source name, destination, pinned package identity
        let bundle = if op == "import"
            || op == "remove" && old["skills"][key].get("bundle").is_some()
            || op == "enable"
                && next["skills"][key].get("bundle").is_some()
                && next["skills"][key]["enabled"] == true
        {
            Some(skill_dir(
                &fd,
                c".lyra-skills",
                op == "import" || op == "remove",
            )?)
        } else {
            None
        };
        if op == "import" {
            let stage = header["stage"]
                .as_str()
                .filter(|s| {
                    s.starts_with(".import-")
                        && s.len() > 8
                        && s.len() <= 80
                        && s[8..]
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
                })
                .ok_or_else(skill_error)?;
            let stage = cstring(stage.as_bytes())?;
            let package = skill_dir(&fd, &stage, false)?;
            let identity = checked_dir(&package, true)?;
            if header["device"].as_u64() != Some(identity.0)
                || header["inode"].as_u64() != Some(identity.1)
            {
                return Err(skill_error());
            }
            let row = &next["skills"][key]["bundle"];
            let mut counts = SkillCounts::default();
            skill_scan(&package, 0, &mut counts)?;
            if row["files"].as_u64() != Some(counts.files)
                || row["bytes"].as_u64() != Some(counts.bytes)
            {
                return Err(skill_error());
            }
            skill_main(
                &package,
                row["main"].as_str().ok_or_else(skill_error)?,
                counts.bytes,
            )?;
            skill_dir_live(&root, c"skills", &fd)?;
            skill_dir_live(&fd, &stage, &package)?;
            let dst = bundle.as_ref().ok_or_else(skill_error)?;
            skill_dir_live(&fd, c".lyra-skills", dst)?;
            skill_move(&fd, &stage, dst, &name)?;
            moved = Some((stage, name.clone(), package));
        } else if op == "remove" {
            if let Some(b) = bundle.as_ref() {
                match skill_dir(b, &name, false) {
                    Ok(package) => {
                        let mut nonce = [0; 16];
                        getrandom::getrandom(&mut nonce).map_err(|_| skill_error())?;
                        let trash = cstring(format!(".removed-{}", crate::hex(&nonce)).as_bytes())?;
                        skill_dir_live(&root, c"skills", &fd)?;
                        skill_dir_live(&fd, c".lyra-skills", b)?;
                        skill_dir_live(b, &name, &package)?;
                        skill_move(b, &name, &fd, &trash)?;
                        moved = Some((name.clone(), trash, package));
                    }
                    Err(e) if missing(&e) => (),
                    Err(e) => return Err(e),
                }
            }
        } else if let Some(b) = bundle.as_ref() {
            let package = skill_dir(b, &name, false)?;
            skill_main(
                &package,
                next["skills"][key]["bundle"]["main"]
                    .as_str()
                    .ok_or_else(skill_error)?,
                next["skills"][key]["bundle"]["bytes"]
                    .as_u64()
                    .ok_or_else(skill_error)?,
            )?;
            skill_dir_live(&fd, c".lyra-skills", b)?;
            skill_dir_live(b, &name, &package)?;
        }
        let mut committed_version = None;
        let publish = (|| {
            before_publish()?;
            // Make the directory rename durable before publishing the registry.
            let _ = fd.sync_all();
            if let Some(b) = bundle.as_ref() {
                let _ = b.sync_all();
            }
            let mut nonce = [0; 16];
            getrandom::getrandom(&mut nonce).map_err(|_| skill_error())?;
            let temp = cstring(format!(".registry-{}", crate::hex(&nonce)).as_bytes())?;
            let mut stream = file(unsafe {
                libc::openat(
                    fd.as_raw_fd(),
                    temp.as_ptr(),
                    libc::O_WRONLY
                        | libc::O_CREAT
                        | libc::O_EXCL
                        | libc::O_NOFOLLOW
                        | libc::O_CLOEXEC,
                    0o600,
                )
            })?;
            let mut stage = Stage {
                fd: &fd,
                name: temp,
                active: true,
            };
            stream.set_permissions(fs::Permissions::from_mode(0o600))?;
            stream.write_all(new)?;
            stream.sync_all()?;
            check_open(
                &stream,
                check_file(&stat_at(&fd, &stage.name)?, true)?,
                true,
            )?;
            skill_dir_live(&root, c"skills", &fd)?;
            self.verify()?;
            if skill_raw(&fd)?.as_deref() != expected {
                return Err(skill_error());
            }
            if let Some((version, _)) = checked {
                if native_skill_mount_adapter::skill_mount_stat(&fd)? != version {
                    return Err(skill_error());
                }
            }
            if let Some((_, dst, pkg)) = moved.as_ref() {
                let parent = if op == "import" {
                    let b = bundle.as_ref().ok_or_else(skill_error)?;
                    skill_dir_live(&fd, c".lyra-skills", b)?;
                    b
                } else {
                    &fd
                };
                skill_dir_live(parent, dst, pkg)?;
            }
            if let Some((_, stamp)) = checked {
                stamp.check_writer_package(
                    &fd,
                    op == "remove",
                    moved.as_ref().map(|(_, _, pkg)| pkg),
                )?;
            }
            rename_mount(&fd, &stage.name, &fd, c"registry.json")?;
            stage.active = false;
            // Capture the exact renamed writer-owned file, not just a
            // subsequent arbitrary registry read. No failure after commit
            // may request package rollback.
            if checked.is_some() {
                committed_version = stream.metadata().ok().and_then(|m| {
                    lyra_runtime_core::file_service_mutation::FileVersion::from_metadata(&m)
                });
            }
            // Commit has happened; a later sync failure is not a licence to roll back the package.
            let _ = fd.sync_all();
            if let Some(b) = bundle.as_ref() {
                let _ = b.sync_all();
            }
            Ok(())
        })();
        if let Err(e) = publish {
            if let Some((src, dst, pkg)) = moved.as_ref() {
                if let Some(b) = bundle.as_ref() {
                    let (from, to): (&File, &File) =
                        if op == "import" { (b, &fd) } else { (&fd, b) };
                    if skill_dir_live(from, dst, pkg).is_ok() {
                        let _ = skill_move(from, dst, to, src);
                    }
                }
            }
            return Err(e);
        }
        // A postcommit evidence loss is an uncertain committed effect;
        // fail closed WITHOUT the earlier package-rename rollback.
        if checked.is_some()
            && (committed_version.is_none()
                || native_skill_mount_adapter::skill_mount_stat(&fd)? != committed_version
                || skill_raw(&fd)?.as_deref() != Some(new)
                || native_skill_mount_adapter::skill_mount_stat(&fd)? != committed_version)
        {
            return Err(Error::State(
                "Synthetic skill committed receipt unavailable",
            ));
        }
        if op == "remove" {
            if let Some((_, trash, package)) = moved {
                let id = checked_dir(&package, true)?;
                return Ok((
                    serde_json::json!({"trash":trash.to_str().map_err(|_|skill_error())?,"identity":[id.0,id.1]}),
                    committed_version,
                ));
            }
        }
        Ok((serde_json::json!({}), committed_version))
    }
}

#[cfg(test)]
mod skill_transaction_tests {
    use super::*;
    use serde_json::json;
    fn private_dir(p: &Path) {
        fs::create_dir(p).unwrap();
        fs::set_permissions(p, fs::Permissions::from_mode(0o700)).unwrap();
    }
    struct Temp(PathBuf);
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    #[test]
    fn package_rename_and_registry_rollback_under_same_lock() {
        let mut nonce = [0; 16];
        getrandom::getrandom(&mut nonce).unwrap();
        let path = std::env::temp_dir().join(format!("lyra-skill-test-{}", crate::hex(&nonce)));
        private_dir(&path);
        let temp = Temp(path.canonicalize().unwrap());
        let source = temp.0.join("source");
        private_dir(&source);
        let state = temp.0.join("state");
        private_dir(&state);
        let owner = StateRoot::open(&state, &source, &temp.0).unwrap();
        let (raw, identity) = owner.skill_snapshot().unwrap();
        assert!(raw.is_none());
        let stage = state.join("skills/.import-test");
        private_dir(&stage);
        let main = stage.join("SKILL.md");
        fs::write(&main, b"# Skill").unwrap();
        fs::set_permissions(&main, fs::Permissions::from_mode(0o600)).unwrap();
        let package = stage.metadata().unwrap();
        let item = main.metadata().unwrap();
        let import = json!({"kind":"import","skill":"example","folderDevice":identity[0],"folderInode":identity[1],"stage":".import-test","device":package.dev(),"inode":package.ino()});
        let next = json!({"version":1,"revision":1,"skills":{"example":{"id":"example","name":"Example","description":"Fixture","enabled":false,"providers":[],"bundle":{"main":"SKILL.md","files":1,"bytes":7}}}});
        let proposed = serde_json::to_vec(&next).unwrap();
        let dst = state.join("skills/.lyra-skills/example");
        assert!(matches!(
            owner.skill_update_inner(&import, None, &proposed, || {
                assert!(dst.exists() && !stage.exists());
                Err(Error::Invalid)
            }),
            Err(Error::Invalid)
        ));
        assert!(stage.exists() && !dst.exists());
        assert!(owner.skill_snapshot().unwrap().0.is_none());
        owner.skill_update(&import, None, &proposed).unwrap();
        assert!(!stage.exists() && dst.exists());
        assert_eq!(dst.join("SKILL.md").metadata().unwrap().ino(), item.ino());
        assert_eq!(
            owner.skill_snapshot().unwrap().0.as_deref(),
            Some(proposed.as_slice())
        );
        let mut enabled = next;
        enabled["revision"] = json!(2);
        enabled["skills"]["example"]["enabled"] = json!(true);
        let enabled = serde_json::to_vec(&enabled).unwrap();
        let enable = json!({"kind":"enable","skill":"example","folderDevice":identity[0],"folderInode":identity[1]});
        owner
            .skill_update(&enable, Some(&proposed), &enabled)
            .unwrap();
        let remove = json!({"kind":"remove","skill":"example","folderDevice":identity[0],"folderInode":identity[1]});
        let empty = serde_json::to_vec(&json!({"version":1,"revision":3,"skills":{}})).unwrap();
        assert!(matches!(
            owner.skill_update_inner(&remove, Some(&enabled), &empty, || {
                assert!(!dst.exists());
                Err(Error::Invalid)
            }),
            Err(Error::Invalid)
        ));
        assert!(dst.exists());
        assert_eq!(dst.metadata().unwrap().ino(), package.ino());
        assert_eq!(
            owner.skill_snapshot().unwrap().0.as_deref(),
            Some(enabled.as_slice())
        );
        let receipt = owner.skill_update(&remove, Some(&enabled), &empty).unwrap();
        assert!(!dst.exists());
        assert_eq!(receipt["identity"], json!([package.dev(), package.ino()]));
        assert_eq!(
            owner.skill_snapshot().unwrap().0.as_deref(),
            Some(empty.as_slice())
        );
        let trash = state
            .join("skills")
            .join(receipt["trash"].as_str().unwrap());
        assert_eq!(trash.metadata().unwrap().ino(), package.ino());
    }
}
