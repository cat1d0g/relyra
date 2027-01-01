//! POSIX directory-fd operations for the approved host filesystem only.
//! Policy, the shared commit lock and optimistic stat comparison remain in
//! the caller. No ambient process cwd changes or absolute destination paths.
#[cfg(unix)]
mod posix {
    use std::{
        ffi::{c_char, c_int, CStr, CString},
        fs::{File, Permissions},
        io::{self, Write},
        os::{
            fd::{AsRawFd, FromRawFd, IntoRawFd},
            unix::fs::{MetadataExt, PermissionsExt},
        },
    };

    #[cfg(target_os = "macos")]
    type Mode = u16;
    #[cfg(not(target_os = "macos"))]
    type Mode = u32;
    #[cfg(target_os = "macos")]
    const REMOVE_DIR: c_int = 0x80;
    #[cfg(not(target_os = "macos"))]
    const REMOVE_DIR: c_int = 0x200;

    extern "C" {
        fn open(path: *const c_char, flags: c_int, ...) -> c_int;
        fn openat(fd: c_int, path: *const c_char, flags: c_int, ...) -> c_int;
        fn renameat(a: c_int, src: *const c_char, b: c_int, dst: *const c_char) -> c_int;
        fn unlinkat(fd: c_int, name: *const c_char, flags: c_int) -> c_int;
        fn mkdirat(fd: c_int, name: *const c_char, mode: Mode) -> c_int;
        fn fsync(fd: c_int) -> c_int;
    }

    fn file(fd: c_int) -> io::Result<File> {
        if fd < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(unsafe { File::from_raw_fd(fd) })
        }
    }
    fn check(result: c_int) -> io::Result<()> {
        if result < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }
    fn errno(error: io::Error) -> c_int {
        error.raw_os_error().unwrap_or(5)
    }
    fn component(name: &[u8]) -> io::Result<CString> {
        if name.is_empty() || name == b"." || name == b".." || name.contains(&b'/') {
            return Err(io::Error::from_raw_os_error(22));
        }
        CString::new(name).map_err(|_| io::Error::from_raw_os_error(22))
    }
    fn directory(
        root: &CStr,
        rel: &[u8],
        flags: c_int,
        identity: Option<(u64, u64)>,
    ) -> io::Result<File> {
        let mut dir = file(unsafe { open(root.as_ptr(), flags) })?;
        if let Some((dev, ino)) = identity {
            let metadata = dir.metadata()?;
            if (metadata.dev(), metadata.ino()) != (dev, ino) {
                return Err(io::Error::from_raw_os_error(16));
            }
        }
        if !rel.is_empty() {
            for part in rel.split(|&b| b == b'/') {
                let name = component(part)?;
                dir = file(unsafe { openat(dir.as_raw_fd(), name.as_ptr(), flags) })?;
            }
        }
        Ok(dir)
    }

    // flags come only from the Python host adapter, using the platform's
    // O_DIRECTORY|O_NOFOLLOW|O_RDONLY|O_CLOEXEC. No flags supplied by the VM.
    // Success transfers ownership to Python; errors return negative errno.
    #[no_mangle]
    unsafe extern "C" fn lyra_directory_open(
        root: *const c_char,
        rel: *const c_char,
        flags: c_int,
        pin: u8,
        dev: u64,
        ino: u64,
    ) -> c_int {
        if root.is_null() || rel.is_null() {
            return -22;
        }
        directory(
            CStr::from_ptr(root),
            CStr::from_ptr(rel).to_bytes(),
            flags,
            if pin == 0 { None } else { Some((dev, ino)) },
        )
        .map_or_else(|e| -errno(e), File::into_raw_fd)
    }

    /// Execute one authorized mutation relative to already-pinned directory
    /// descriptors. The host policy retains its COMMIT_LOCK/version checks.
    /// No guest-provided flags or absolute/parent path components reach POSIX.
    #[no_mangle]
    unsafe extern "C" fn lyra_host_mutate(
        op: u32,
        fd: c_int,
        name: *const c_char,
        target_fd: c_int,
        target: *const c_char,
        mode: u32,
        flags: c_int,
    ) -> c_int {
        if fd < 0 || name.is_null() {
            return 22;
        }
        let result = (|| -> io::Result<()> {
            let name = component(CStr::from_ptr(name).to_bytes())?;
            match op {
                9 => check(mkdirat(fd, name.as_ptr(), (mode & 0o777) as Mode)),
                8 | 35 => {
                    if op == 8 && mode & 0o170000 != 0o100000 {
                        return Err(io::Error::from_raw_os_error(1));
                    }
                    // openat is variadic; mode_t is promoted to int.
                    drop(file(openat(
                        fd,
                        name.as_ptr(),
                        flags,
                        (mode & 0o777) as c_int,
                    ))?);
                    Ok(())
                }
                10 | 11 => check(unlinkat(
                    fd,
                    name.as_ptr(),
                    if op == 11 { REMOVE_DIR } else { 0 },
                )),
                12 | 45 => {
                    if target_fd < 0 || target.is_null() {
                        return Err(io::Error::from_raw_os_error(22));
                    }
                    let target = component(CStr::from_ptr(target).to_bytes())?;
                    check(renameat(fd, name.as_ptr(), target_fd, target.as_ptr()))
                }
                4 => {
                    let file = file(openat(fd, name.as_ptr(), flags))?;
                    file.set_permissions(Permissions::from_mode(mode & 0o777))
                }
                _ => Err(io::Error::from_raw_os_error(22)),
            }
        })();
        result.map_or_else(errno, |()| 0)
    }

    /// Same existing leaf primitive used by the direct approved coordinator.
    /// No guest-provided platform flags; RENAME_NOREPLACE must reach an atomic
    /// OS primitive, never silently degrade to overwriting renameat.
    #[cfg(feature = "host-share")]
    pub(crate) fn approved_mutate(
        op: crate::file_service_mutation::LeafOp,
        parent: &File,
        name: &CStr,
        target: Option<(&File, &CStr)>,
    ) -> io::Result<()> {
        use crate::file_service_mutation::LeafOp;
        let fd = parent.as_raw_fd();
        let name = component(name.to_bytes())?;
        let (target_fd, target_name) = match target {
            Some((dir, name)) => (dir.as_raw_fd(), Some(component(name.to_bytes())?)),
            None => (-1, None),
        };
        let target_ptr = target_name
            .as_ref()
            .map_or(std::ptr::null(), |n| n.as_ptr());
        let (op, mode, flags) = match op {
            LeafOp::Create { mode } => (
                35,
                mode,
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            ),
            LeafOp::Mknod { mode } => (
                8,
                mode,
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            ),
            LeafOp::Mkdir { mode } => (9, mode, 0),
            LeafOp::Unlink => (10, 0, 0),
            LeafOp::Rmdir => (11, 0, 0),
            LeafOp::Chmod { mode } => (
                4,
                mode,
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
            ),
            LeafOp::Rename { no_replace: false } => (12, 0, 0),
            LeafOp::Rename { no_replace: true } => {
                if target_fd < 0 || target_ptr.is_null() {
                    return Err(io::Error::from_raw_os_error(libc::EINVAL));
                }
                #[cfg(target_os = "macos")]
                return check(unsafe {
                    libc::renameatx_np(fd, name.as_ptr(), target_fd, target_ptr, libc::RENAME_EXCL)
                });
                #[cfg(target_os = "linux")]
                return check(unsafe {
                    libc::renameat2(
                        fd,
                        name.as_ptr(),
                        target_fd,
                        target_ptr,
                        libc::RENAME_NOREPLACE as libc::c_uint,
                    )
                });
                #[cfg(not(any(target_os = "macos", target_os = "linux")))]
                return Err(io::Error::from_raw_os_error(libc::ENOTSUP));
            }
        };
        let code =
            unsafe { lyra_host_mutate(op, fd, name.as_ptr(), target_fd, target_ptr, mode, flags) };
        if code == 0 {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(code))
        }
    }
    pub(crate) struct Stage {
        dir: File,
        name: CString,
        active: bool,
    }

    impl Stage {
        pub(crate) fn create(
            dir: &File,
            name: CString,
            flags: c_int,
            mode: u32,
            data: &[u8],
        ) -> io::Result<Self> {
            if !name.to_bytes().starts_with(b".lyra-tmp-") {
                return Err(io::Error::from_raw_os_error(22));
            }
            let dir = dir.try_clone()?;
            let mut out =
                file(unsafe { openat(dir.as_raw_fd(), name.as_ptr(), flags, 0o600 as c_int) })?;
            let stage = Stage {
                dir,
                name,
                active: true,
            };
            out.write_all(data)?;
            out.set_permissions(Permissions::from_mode(mode & 0o777))?;
            // Keep the previous POSIX fsync contract. File::sync_all on
            // macOS may issue F_FULLFSYNC, which is much slower and changes
            // durability semantics relative to Python os.fsync.
            loop {
                match check(unsafe { fsync(out.as_raw_fd()) }) {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    result => {
                        result?;
                        break;
                    }
                }
            }
            Ok(stage)
        }
        pub(crate) fn commit(&mut self, to: &CStr) -> io::Result<()> {
            let to = component(to.to_bytes())?;
            if !self.active || to == self.name {
                return Err(io::Error::from_raw_os_error(22));
            }
            let fd = self.dir.as_raw_fd();
            check(unsafe { renameat(fd, self.name.as_ptr(), fd, to.as_ptr()) })?;
            self.active = false;
            Ok(())
        }
        fn cleanup(&mut self) -> io::Result<()> {
            if self.active {
                let result =
                    check(unsafe { unlinkat(self.dir.as_raw_fd(), self.name.as_ptr(), 0) });
                match result {
                    Ok(()) => (),
                    Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                    Err(e) => return Err(e),
                }
                self.active = false;
            }
            Ok(())
        }
    }

    impl Drop for Stage {
        fn drop(&mut self) {
            let _ = self.cleanup();
        }
    }

    #[cfg(all(test, feature = "host-share"))]
    mod tests {
        use super::*;
        use std::{
            fs,
            os::unix::{ffi::OsStrExt, fs::symlink},
            path::{Path, PathBuf},
        };

        struct Fixture(PathBuf);
        impl Fixture {
            fn new() -> Self {
                let mut pattern = b"/tmp/lyra-atomic-test-XXXXXX\0".to_vec();
                assert!(!unsafe { libc::mkdtemp(pattern.as_mut_ptr().cast()) }.is_null());
                let root = Path::new(std::ffi::OsStr::from_bytes(&pattern[..pattern.len() - 1]))
                    .to_owned();
                fs::create_dir(root.join("project")).unwrap();
                fs::write(root.join("project/file"), b"old").unwrap();
                Self(root)
            }
        }
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        #[test]
        fn atomic_noreplace_never_overwrites_existing_leaf() {
            use crate::file_service_mutation::LeafOp;
            let fx = Fixture::new();
            let root = fx.0.join("project");
            let parent = File::open(&root).unwrap();
            fs::write(root.join("winner"), b"new host file").unwrap();
            let op = LeafOp::Rename { no_replace: true };
            let error =
                approved_mutate(op, &parent, c"file", Some((&parent, c"winner"))).unwrap_err();
            assert_eq!(error.raw_os_error(), Some(libc::EEXIST));
            assert_eq!(fs::read(root.join("file")).unwrap(), b"old");
            assert_eq!(fs::read(root.join("winner")).unwrap(), b"new host file");
            approved_mutate(op, &parent, c"file", Some((&parent, c"absent"))).unwrap();
            assert!(!root.join("file").exists());
            assert_eq!(fs::read(root.join("absent")).unwrap(), b"old");
        }
        const FLAGS: c_int =
            libc::O_CREAT | libc::O_EXCL | libc::O_WRONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        fn create(folder: &File, mode: u32, data: &[u8]) -> io::Result<Stage> {
            Stage::create(
                folder,
                CString::new(".lyra-tmp-fixture").unwrap(),
                FLAGS,
                mode,
                data,
            )
        }

        #[test]
        fn pinned_stage_and_mode_are_exact() {
            let fx = Fixture::new();
            let folder = File::open(fx.0.join("project")).unwrap();
            let mut stage = create(&folder, 0o6754, b"a\0z").unwrap();
            assert_eq!(fs::read(fx.0.join("project/file")).unwrap(), b"old");
            fs::rename(fx.0.join("project"), fx.0.join("original")).unwrap();
            fs::create_dir(fx.0.join("project")).unwrap();
            fs::write(fx.0.join("project/file"), b"unrelated").unwrap();
            stage.commit(c"file").unwrap();
            drop(stage);
            assert_eq!(fs::read(fx.0.join("original/file")).unwrap(), b"a\0z");
            assert_eq!(
                fs::metadata(fx.0.join("original/file")).unwrap().mode() & 0o7777,
                0o754
            );
            assert_eq!(fs::read(fx.0.join("project/file")).unwrap(), b"unrelated");
            assert!(!fx.0.join("original/.lyra-tmp-fixture").exists());
        }

        #[test]
        fn stage_rejects_collision_and_traversal_then_cleans_up() {
            let fx = Fixture::new();
            let folder = File::open(fx.0.join("project")).unwrap();
            let temp = fx.0.join("project/.lyra-tmp-fixture");
            symlink(fx.0.join("project/file"), &temp).unwrap();
            let collision = match create(&folder, 0o600, b"x") {
                Ok(_) => panic!("stage must not overwrite an existing link"),
                Err(error) => error,
            };
            assert_eq!(collision.kind(), io::ErrorKind::AlreadyExists);
            assert!(fs::symlink_metadata(&temp)
                .unwrap()
                .file_type()
                .is_symlink());
            fs::remove_file(&temp).unwrap();
            let mut stage = create(&folder, 0o600, b"").unwrap();
            for target in [c"../escape", c"/escape", c"..", c".lyra-tmp-fixture"] {
                assert!(stage.commit(target).is_err());
            }
            drop(stage);
            assert!(!temp.exists());
            assert_eq!(fs::read(fx.0.join("project/file")).unwrap(), b"old");
            assert!(!fx.0.join("escape").exists());
        }
    }
}

#[cfg(all(unix, feature = "host-share"))]
pub(crate) use posix::{approved_mutate, Stage};
