// Included inside the POSIX state implementation: all descriptors are rooted
// in the exclusive owner state lock. No arbitrary paths or network transport.
const MOUNT_NAMES: [&str; 3] = ["shares.json", "seed.iso", "seed-data/lyra-shares.json"];
const MAX_ISO: usize = 64 * 1024 * 1024;
const MOUNT_ERROR: &str = "Конфигурация папок повреждена; запуск заблокирован";
const MOUNT_REQUIRED: &str = "Эта VM не поддерживает безопасную перенастройку папок";

fn invalid_mount() -> Error {
    Error::Project(MOUNT_ERROR)
}
fn mount_dir(parent: &File, name: &CStr) -> Result<File> {
    let fd = file(unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), DIR) })?;
    checked_dir(&fd, true)?;
    Ok(fd)
}
fn mount_file(
    parent: &File,
    name: &CStr,
    private: bool,
    max: usize,
    sync: bool,
) -> Result<Option<Vec<u8>>> {
    let st = match stat_at(parent, name) {
        Ok(st) => st,
        Err(e) if missing(&e) => return Ok(None),
        Err(e) => return Err(e),
    };
    let id = check_file(&st, private)?;
    let fd = file(unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), RD) })?;
    check_open(&fd, id, private)?;
    if sync {
        fd.sync_all()?;
    }
    let mut raw = Vec::new();
    fd.take(max as u64 + 1).read_to_end(&mut raw)?;
    if raw.len() > max {
        return Err(invalid_mount());
    }
    Ok(Some(raw))
}
fn digest(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    crate::hex(&Sha256::digest(data))
}
fn mount_hashes(dir: &File, sync: bool) -> Result<serde_json::Value> {
    let seed = mount_dir(dir, c"seed-data")?;
    let mut hashes = serde_json::Map::new();
    for (name, fd, filename, private, max) in [
        (MOUNT_NAMES[0], dir, c"shares.json", true, MAX_STATE),
        (MOUNT_NAMES[1], dir, c"seed.iso", true, MAX_ISO),
        (MOUNT_NAMES[2], &seed, c"lyra-shares.json", false, MAX_STATE),
    ] {
        let raw = mount_file(fd, filename, private, max, sync)?.ok_or_else(invalid_mount)?;
        hashes.insert(name.into(), serde_json::Value::String(digest(&raw)));
    }
    Ok(serde_json::Value::Object(hashes))
}
fn verified_mount(dir: &File, required: bool) -> Result<Option<String>> {
    let revision = mount_file(dir, c"mount-revision.json", true, MAX_STATE, false)?;
    match revision {
        None if required => Err(Error::Project(MOUNT_REQUIRED)),
        None => Ok(None),
        Some(raw) => {
            let value: serde_json::Value =
                serde_json::from_slice(&raw).map_err(|_| invalid_mount())?;
            if value != mount_hashes(dir, false)? {
                return Err(invalid_mount());
            }
            Ok(Some(digest(&raw)))
        }
    }
}
fn rename_mount(src: &File, a: &CStr, dst: &File, b: &CStr) -> Result<()> {
    if unsafe { libc::renameat(src.as_raw_fd(), a.as_ptr(), dst.as_raw_fd(), b.as_ptr()) } < 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}
fn absent(fd: &File, name: &CStr) -> Result<()> {
    match stat_at(fd, name) {
        Err(e) if missing(&e) => Ok(()),
        _ => Err(invalid_mount()),
    }
}
fn write_new(fd: &File, name: &CStr, raw: &[u8]) -> Result<()> {
    let mut stream = file(unsafe {
        libc::openat(
            fd.as_raw_fd(),
            name.as_ptr(),
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o600,
        )
    })?;
    stream.write_all(raw)?;
    stream.sync_all()?;
    Ok(())
}
fn revision_bytes(hashes: &serde_json::Value) -> Vec<u8> {
    format!(
        "{{\"{}\": \"{}\", \"{}\": \"{}\", \"{}\": \"{}\"}}",
        MOUNT_NAMES[0],
        hashes[MOUNT_NAMES[0]].as_str().unwrap(),
        MOUNT_NAMES[1],
        hashes[MOUNT_NAMES[1]].as_str().unwrap(),
        MOUNT_NAMES[2],
        hashes[MOUNT_NAMES[2]].as_str().unwrap()
    )
    .into_bytes()
}
fn validate_seed_entries(fd: &File) -> Result<()> {
    let descriptor = unsafe { libc::openat(fd.as_raw_fd(), c".".as_ptr(), DIR) };
    if descriptor < 0 {
        return Err(io::Error::last_os_error().into());
    }
    let dir = unsafe { libc::fdopendir(descriptor) };
    if dir.is_null() {
        unsafe {
            libc::close(descriptor);
        }
        return Err(invalid_mount());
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
        let entry = unsafe { libc::readdir(dir) };
        if entry.is_null() {
            #[cfg(target_os = "macos")]
            let error = unsafe { *libc::__error() };
            #[cfg(not(target_os = "macos"))]
            let error = unsafe { *libc::__errno_location() };
            if error != 0 {
                return Err(io::Error::from_raw_os_error(error).into());
            }
            return Ok(());
        }
        let n = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
        if matches!(n.to_bytes(), b"." | b"..") {
            continue;
        }
        if !matches!(
            n.to_bytes(),
            b"meta-data" | b"user-data" | b"network-config" | b"lyra-shares.json"
        ) {
            return Err(invalid_mount());
        }
        mount_file(fd, n, n == c"user-data", MAX_ISO, true)?.ok_or_else(invalid_mount)?;
    })();
    unsafe {
        libc::closedir(dir);
    }
    result
}
impl StateRoot {
    fn mount_vm(&self, name: &str) -> Result<File> {
        if !valid_vm_name(name) {
            return Err(Error::Invalid);
        }
        self.walk_checked(&Self::parts(&format!("vms/{name}"))?, true)
    }
    pub fn mount_check(&self, name: &str, required: bool) -> Result<Option<String>> {
        verified_mount(&self.mount_vm(name)?, required)
    }
    pub fn mount_shares(&self, name: &str) -> Result<(Option<Vec<u8>>, Option<String>)> {
        let vm = self.mount_vm(name)?;
        let token = verified_mount(&vm, false)?;
        let raw = mount_file(&vm, c"shares.json", false, MAX_STATE, false)?;
        if let Some(ref expected) = token {
            let revision = mount_file(&vm, c"mount-revision.json", true, MAX_STATE, false)?
                .ok_or_else(invalid_mount)?;
            let value: serde_json::Value =
                serde_json::from_slice(&revision).map_err(|_| invalid_mount())?;
            if digest(&revision) != *expected
                || raw.as_ref().map(|bytes| digest(bytes)).as_deref()
                    != value[MOUNT_NAMES[0]].as_str()
            {
                return Err(invalid_mount());
            }
        }
        Ok((raw, token))
    }
    pub fn mount_commit(
        &self,
        name: &str,
        stage: &str,
        create: bool,
        expected: Option<&str>,
    ) -> Result<String> {
        self.mount_commit_inner(name, stage, create, expected, |_| Ok(()))
    }
    /// Typed ordinary compatibility publication uses the existing stage
    /// transaction and checks actual hashed shares under the project gate.
    pub(crate) fn mount_commit_admitted(
        &self,
        name: &str,
        stage: &str,
        create: bool,
        expected: Option<&str>,
        admit: impl FnMut(&[u8]) -> Result<()>,
    ) -> Result<String> {
        self.mount_commit_checked(name, stage, create, expected, admit, |_| Ok(()))
    }
    fn mount_commit_inner(
        &self,
        name: &str,
        stage: &str,
        create: bool,
        expected: Option<&str>,
        fault: impl FnMut(usize) -> Result<()>,
    ) -> Result<String> {
        self.mount_commit_checked(name, stage, create, expected, |_| Ok(()), fault)
    }
    fn mount_commit_checked(
        &self,
        name: &str,
        stage: &str,
        create: bool,
        expected: Option<&str>,
        mut admit: impl FnMut(&[u8]) -> Result<()>,
        mut fault: impl FnMut(usize) -> Result<()>,
    ) -> Result<String> {
        if !stage.starts_with("mount-update-")
            || stage.len() <= 13
            || stage.len() > 80
            || !stage
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(Error::Invalid);
        }
        let vm = self.mount_vm(name)?;
        let identity = checked_dir(&vm, true)?;
        let staged = mount_dir(&vm, &cstring(stage.as_bytes())?)?;
        let seed = mount_dir(&staged, c"seed-data")?;
        let hashes = mount_hashes(&staged, true)?;
        let staged_shares = mount_file(&staged, c"shares.json", true, MAX_STATE, false)?
            .ok_or_else(invalid_mount)?;
        if hashes[MOUNT_NAMES[0]].as_str() != Some(digest(&staged_shares).as_str()) {
            return Err(invalid_mount());
        }
        admit(&staged_shares)?;
        validate_seed_entries(&seed)?;
        // Validate that inputs still exist and are private before mutating.
        for marker in [
            c".old-shares",
            c".old-iso",
            c".old-guest",
            c".native-revision",
        ] {
            absent(&staged, marker)?;
        }
        for (n, private) in [
            (c"meta-data", false),
            (c"user-data", true),
            (c"network-config", false),
        ] {
            let staged_bytes =
                mount_file(&seed, n, private, MAX_ISO, true)?.ok_or_else(invalid_mount)?;
            if !create {
                let live_seed = mount_dir(&vm, c"seed-data")?;
                if mount_file(&live_seed, n, private, MAX_ISO, false)?.as_deref()
                    != Some(&staged_bytes)
                {
                    return Err(invalid_mount());
                }
            }
        }
        if create {
            if expected.is_some() {
                return Err(Error::Invalid);
            }
            for n in [
                c"shares.json",
                c"seed.iso",
                c"seed-data",
                c"mount-revision.json",
            ] {
                absent(&vm, n)?;
            }
        } else if verified_mount(&vm, true)?.as_deref() != expected {
            return Err(Error::Project("Mount revision changed"));
        }
        if checked_dir(&self.mount_vm(name)?, true)? != identity {
            return Err(invalid_mount());
        }
        let revision = revision_bytes(&hashes);
        let token = digest(&revision);
        write_new(&staged, c".native-revision", &revision)?;
        seed.sync_all()?;
        staged.sync_all()?;
        // A crash cannot be mistaken for an old revision-less VM on create.
        if create {
            write_new(&vm, c"mount-revision.json", b"pending")?;
            vm.sync_all()?;
        }
        let existing_seed = if create {
            None
        } else {
            Some(mount_dir(&vm, c"seed-data")?)
        };
        let (guest_live, guest_new, guest_name) = match &existing_seed {
            Some(fd) => (fd, &seed, c"lyra-shares.json"),
            None => (&vm, &staged, c"seed-data"),
        };
        let entries = [
            (&vm, &staged, c"shares.json", c".old-shares"),
            (&vm, &staged, c"seed.iso", c".old-iso"),
            (guest_live, guest_new, guest_name, c".old-guest"),
        ];
        let mut moved = [false; 3];
        let mut installed = [false; 3];
        let result = (|| {
            for (i, (live, new, n, backup)) in entries.iter().enumerate() {
                if !create {
                    rename_mount(live, n, &staged, backup)?;
                    moved[i] = true;
                    staged.sync_all()?;
                }
                rename_mount(new, n, live, n)?;
                installed[i] = true;
                live.sync_all()?;
                new.sync_all()?;
                fault(i)?;
            }
            if mount_hashes(&vm, false)? != hashes {
                return Err(invalid_mount());
            }
            admit(&staged_shares)?;
            if checked_dir(&self.mount_vm(name)?, true)? != identity {
                return Err(invalid_mount());
            }
            rename_mount(&staged, c".native-revision", &vm, c"mount-revision.json")?;
            Ok(())
        })();
        if result.is_err() {
            let mut rollback_ok = true;
            for (i, (live, new, n, backup)) in entries.iter().enumerate().rev() {
                if installed[i] && rename_mount(live, n, new, n).is_err() {
                    rollback_ok = false;
                }
                if moved[i] && rename_mount(&staged, backup, live, n).is_err() {
                    rollback_ok = false;
                }
                if live.sync_all().is_err() {
                    rollback_ok = false;
                }
            }
            if create && rollback_ok {
                unsafe {
                    libc::unlinkat(vm.as_raw_fd(), c"mount-revision.json".as_ptr(), 0);
                }
            }
            if staged.sync_all().is_err() {
                rollback_ok = false;
            }
            if !rollback_ok {
                return Err(Error::Project("Mount transaction rollback failed"));
            }
            return Err(result.err().unwrap());
        }
        vm.sync_all()?;
        Ok(token)
    }
}

#[cfg(test)]
mod mount_transaction_tests {
    use super::*;
    fn private_file(parent: &Path, name: &str, data: &[u8]) {
        let path = parent.join(name);
        fs::write(&path, data).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    fn directory(path: &Path) {
        fs::create_dir(path).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    fn stage(vm: &Path, name: &str, data: &[u8]) {
        let path = vm.join(name);
        directory(&path);
        directory(&path.join("seed-data"));
        private_file(&path, "shares.json", data);
        private_file(&path, "seed.iso", data);
        for n in [
            "meta-data",
            "user-data",
            "network-config",
            "lyra-shares.json",
        ] {
            private_file(
                &path.join("seed-data"),
                n,
                if n == "lyra-shares.json" {
                    data
                } else {
                    b"constant"
                },
            );
        }
    }
    #[test]
    fn mount_transaction_failure_and_restart() {
        let base = std::env::temp_dir().join(format!("lyra-mount-test-{}", std::process::id()));
        directory(&base);
        let base = base.canonicalize().unwrap();
        let source = base.join("source");
        directory(&source);
        let state = base.join("state");
        directory(&state);
        let vms = state.join("vms");
        directory(&vms);
        let name = "lyra-qemu-test";
        let vm = vms.join(name);
        directory(&vm);
        let root = StateRoot::open(&state, &source, &base).unwrap();
        stage(&vm, "mount-update-initial", b"old");
        let token = root
            .mount_commit(name, "mount-update-initial", true, None)
            .unwrap();
        assert_eq!(root.mount_check(name, true).unwrap(), Some(token.clone()));
        for i in 0..3 {
            let tag = format!("mount-update-fault-{i}");
            stage(&vm, &tag, b"new");
            let failed = root.mount_commit_inner(name, &tag, false, Some(&token), |n| {
                if n == i {
                    Err(Error::Invalid)
                } else {
                    Ok(())
                }
            });
            assert!(failed.is_err());
            assert_eq!(root.mount_check(name, true).unwrap(), Some(token.clone()));
            for file in MOUNT_NAMES {
                assert_eq!(fs::read(vm.join(file)).unwrap(), b"old");
            }
        }
        // A stale project receipt before or after actual renames must not
        // publish a different mount revision or leave partially new files.
        for fail in [1, 2] {
            let tag = format!("mount-update-admission-{fail}");
            stage(&vm, &tag, b"new");
            let mut count = 0;
            let result = root.mount_commit_admitted(name, &tag, false, Some(&token), |raw| {
                assert_eq!(raw, b"new");
                count += 1;
                if count == fail {
                    Err(Error::Invalid)
                } else {
                    Ok(())
                }
            });
            assert!(result.is_err());
            assert_eq!(count, fail);
            assert_eq!(root.mount_check(name, true).unwrap(), Some(token.clone()));
            for file in MOUNT_NAMES {
                assert_eq!(fs::read(vm.join(file)).unwrap(), b"old");
            }
        }
        stage(&vm, "mount-update-success", b"new");
        let new = root
            .mount_commit(name, "mount-update-success", false, Some(&token))
            .unwrap();
        assert_ne!(token, new);
        for n in ["meta-data", "user-data", "network-config"] {
            assert_eq!(fs::read(vm.join("seed-data").join(n)).unwrap(), b"constant");
        }
        assert_eq!(
            root.mount_shares(name).unwrap(),
            (Some(b"new".to_vec()), Some(new))
        );
        // A first publication also rolls back at every ordinary error.
        for fail in 0..3 {
            let name = format!("lyra-qemu-new{fail}");
            let vm = vms.join(&name);
            directory(&vm);
            stage(&vm, "mount-update-initial", b"first");
            assert!(root
                .mount_commit_inner(
                    &name,
                    "mount-update-initial",
                    true,
                    None,
                    |n| if n == fail {
                        Err(invalid_mount())
                    } else {
                        Ok(())
                    }
                )
                .is_err());
            for n in [
                "shares.json",
                "seed.iso",
                "seed-data",
                "mount-revision.json",
            ] {
                assert!(!vm.join(n).exists());
            }
            assert_eq!(
                fs::read(vm.join("mount-update-initial/shares.json")).unwrap(),
                b"first"
            );
        }
        // An interrupted first publication is not accepted as a legacy VM
        // even if all three new payloads happen to have reached disk.
        let interrupted = vms.join("lyra-qemu-interrupted");
        directory(&interrupted);
        directory(&interrupted.join("seed-data"));
        private_file(&interrupted, "shares.json", b"[]");
        private_file(&interrupted, "seed.iso", b"seed");
        private_file(&interrupted.join("seed-data"), "lyra-shares.json", b"[]");
        private_file(&interrupted, "mount-revision.json", b"pending");
        // A killed worker can leave mixed files with the old revision still in
        // place. Reopening must reject that state instead of hiding approvals.
        private_file(&vm, "shares.json", b"interrupted");
        drop(root);
        let reopened = StateRoot::open(&state, &source, &base).unwrap();
        assert!(reopened.mount_check(name, false).is_err());
        assert!(reopened.mount_shares(name).is_err());
        assert!(reopened
            .mount_check("lyra-qemu-interrupted", false)
            .is_err());
        assert!(reopened.mount_shares("lyra-qemu-interrupted").is_err());
        drop(reopened);
        fs::remove_dir_all(base).unwrap();
    }
}
