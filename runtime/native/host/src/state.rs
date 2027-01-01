//! Owner-private state storage. No guest input can choose an absolute path
//! or escape the opened state root. Writes are staged and atomically renamed.
use crate::error::{Error, Result};
#[cfg(unix)]
use crate::vm_registry::{valid_vm_name, vm_private_metadata};
use std::{
    fs,
    path::{Path, PathBuf},
};
pub const MAX_STATE: usize = 1024 * 1024;

#[cfg(unix)]
mod posix {
    use super::*;
    use std::{
        ffi::{CStr, CString},
        fs::File,
        io::{self, Read, Write},
        mem::MaybeUninit,
        sync::{Mutex, MutexGuard},
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::{
                ffi::OsStrExt,
                fs::{MetadataExt, PermissionsExt},
            },
        },
    };
    const DIR: i32 = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    const RD: i32 = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;
    fn bad() -> Error {
        Error::State("Unsafe settings file")
    }
    fn write_parent_error(error: Error) -> Error {
        match error {
            Error::State("Unsafe settings file") => Error::UnsafeDirectory,
            Error::Io(ref e) if matches!(e.raw_os_error(), Some(libc::ENOTDIR | libc::ELOOP)) => {
                Error::UnsafeDirectory
            }
            e => e,
        }
    }
    fn file(fd: i32) -> Result<File> {
        if fd < 0 {
            Err(io::Error::last_os_error().into())
        } else {
            Ok(unsafe { File::from_raw_fd(fd) })
        }
    }
    fn missing(error: &Error) -> bool {
        matches!(error,Error::Io(error) if error.kind()==io::ErrorKind::NotFound)
    }
    fn cstring(raw: &[u8]) -> Result<CString> {
        CString::new(raw).map_err(|_| bad())
    }
    fn checked_dir(fd: &File, private: bool) -> Result<(u64, u64)> {
        let md = fd.metadata()?;
        if !md.is_dir()
            || md.uid() != unsafe { libc::geteuid() }
            || md.mode() & (if private { 0o077 } else { 0o022 }) != 0
        {
            return Err(bad());
        }
        Ok((md.dev(), md.ino()))
    }
    fn stat_at(parent: &File, name: &CStr) -> Result<libc::stat> {
        let mut st = MaybeUninit::uninit();
        if unsafe {
            libc::fstatat(
                parent.as_raw_fd(),
                name.as_ptr(),
                st.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } < 0
        {
            return Err(io::Error::last_os_error().into());
        }
        Ok(unsafe { st.assume_init() })
    }
    #[allow(clippy::unnecessary_cast)]
    fn check_file(st: &libc::stat, private: bool) -> Result<(u64, u64)> {
        if st.st_mode as u32 & 0o170000 != 0o100000
            || st.st_nlink != 1
            || st.st_uid != unsafe { libc::geteuid() }
            || st.st_mode as u32 & (if private { 0o077 } else { 0o022 }) != 0
        {
            return Err(bad());
        }
        Ok((st.st_dev as u64, st.st_ino as u64))
    }
    fn check_open(fd: &File, identity: (u64, u64), private: bool) -> Result<()> {
        let md = fd.metadata()?;
        if !md.is_file()
            || md.nlink() != 1
            || md.uid() != unsafe { libc::geteuid() }
            || md.mode() & (if private { 0o077 } else { 0o022 }) != 0
            || (md.dev(), md.ino()) != identity
        {
            return Err(bad());
        }
        Ok(())
    }
    fn canonical_if_missing(path: &Path) -> Result<PathBuf> {
        if path.exists() {
            return Ok(fs::canonicalize(path)?);
        }
        let mut missing = Vec::new();
        let mut ancestor = path;
        while !ancestor.exists() {
            let name = ancestor.file_name().ok_or_else(bad)?;
            missing.push(name.to_owned());
            ancestor = ancestor.parent().ok_or_else(bad)?;
        }
        let mut result = fs::canonicalize(ancestor)?;
        for component in missing.into_iter().rev() {
            result.push(component);
        }
        Ok(result)
    }
    pub fn overlap(a: &Path, b: &Path) -> Result<bool> {
        let a = canonical_if_missing(a)?;
        let b = canonical_if_missing(b)?;
        if a.starts_with(&b) || b.starts_with(&a) {
            return Ok(true);
        }
        let identity = |path: &Path| fs::metadata(path).ok().map(|m| (m.dev(), m.ino()));
        let ia = identity(&a);
        let ib = identity(&b);
        Ok(
            ia.is_some_and(|id| b.ancestors().any(|p| identity(p) == Some(id)))
                || ib.is_some_and(|id| a.ancestors().any(|p| identity(p) == Some(id))),
        )
    }
    pub struct StateRoot {
        path: PathBuf,
        #[cfg(target_os = "macos")]
        layout: Option<crate::release_bundle::distribution::layout::LayoutScope>,
        identity: (u64, u64),
        lock: File,
        lock_identity: (u64, u64),
        // Both the inherited RPC and ordinary Hyper use this same root.
        // One registry transaction across either thread, under the retained
        // process-wide root flock. Never a second writer or a raw endpoint.
        toolchain_registry: Mutex<()>,
    }
    #[derive(Debug, PartialEq, Eq)]
    pub(crate) struct DispatchSnapshot {
        pub raw: Option<Vec<u8>>,
        folder: (u64, u64),
        file: Option<(u64, u64)>,
    }
    pub(crate) struct DispatchFile<'a> {
        root: &'a StateRoot,
        dir: File,
        identity: (u64, u64),
    }
    impl DispatchFile<'_> {
        fn verify(&self) -> Result<()> {
            let live = self
                .root
                .walk_checked(&StateRoot::parts("dispatcher")?, true)?;
            if checked_dir(&live, true)? != self.identity
                || checked_dir(&self.dir, true)? != self.identity
            {
                return Err(bad());
            }
            Ok(())
        }
        pub fn snapshot(&self) -> Result<DispatchSnapshot> {
            self.verify()?;
            let st = match stat_at(&self.dir, c"jobs.json") {
                Ok(st) => st,
                Err(e) if missing(&e) => {
                    return Ok(DispatchSnapshot {
                        raw: None,
                        folder: self.identity,
                        file: None,
                    })
                }
                Err(e) => return Err(e),
            };
            let identity = check_file(&st, true)?;
            let fd =
                file(unsafe { libc::openat(self.dir.as_raw_fd(), c"jobs.json".as_ptr(), RD) })?;
            check_open(&fd, identity, true)?;
            let before = fd.metadata()?;
            if before.len() > crate::dispatch_layout::MAX_BYTES as u64 {
                return Err(bad());
            }
            let mut raw = Vec::new();
            (&fd)
                .take(crate::dispatch_layout::MAX_BYTES as u64 + 1)
                .read_to_end(&mut raw)?;
            let after = fd.metadata()?;
            if raw.len() as u64 != before.len()
                || before.len() != after.len()
                || before.mtime() != after.mtime()
                || before.mtime_nsec() != after.mtime_nsec()
                || before.ctime() != after.ctime()
                || before.ctime_nsec() != after.ctime_nsec()
                || check_file(&stat_at(&self.dir, c"jobs.json")?, true)? != identity
            {
                return Err(bad());
            }
            self.verify()?;
            Ok(DispatchSnapshot {
                raw: Some(raw),
                folder: self.identity,
                file: Some(identity),
            })
        }
        pub fn publish(&self, expected: &DispatchSnapshot, raw: &[u8]) -> Result<DispatchSnapshot> {
            if raw.len() > crate::dispatch_layout::MAX_BYTES {
                return Err(bad());
            }
            let mut random = [0u8; 16];
            getrandom::getrandom(&mut random).map_err(|_| bad())?;
            let temp = cstring(format!(".jobs.json.{}.tmp", crate::hex(&random)).as_bytes())?;
            let mut out = file(unsafe {
                libc::openat(
                    self.dir.as_raw_fd(),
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
                fd: &self.dir,
                name: temp,
                active: true,
            };
            out.set_permissions(fs::Permissions::from_mode(0o600))?;
            out.write_all(raw)?;
            out.sync_all()?;
            let saved = check_file(&stat_at(&self.dir, &stage.name)?, true)?;
            check_open(&out, saved, true)?;
            if &self.snapshot()? != expected {
                return Err(bad());
            }
            if unsafe {
                libc::renameat(
                    self.dir.as_raw_fd(),
                    stage.name.as_ptr(),
                    self.dir.as_raw_fd(),
                    c"jobs.json".as_ptr(),
                )
            } < 0
            {
                return Err(io::Error::last_os_error().into());
            }
            stage.active = false;
            self.dir.sync_all()?;
            let current = self.snapshot()?;
            if current.file != Some(saved) || current.raw.as_deref() != Some(raw) {
                return Err(bad());
            }
            Ok(current)
        }
    }
    impl StateRoot {
        pub fn open(path: &Path, source: &Path, home: &Path) -> Result<Self> {
            Self::open_class(path, source, home, None)
        }
        pub(crate) fn open_local(
            path: &Path,
            source: &Path,
            home: &Path,
            scope: &crate::owner::local_scope::LocalScope,
        ) -> Result<Self> {
            scope.verify(path)?;
            Self::open_class(path, source, home, Some(scope))
        }
        fn open_class(
            path: &Path,
            source: &Path,
            home: &Path,
            local: Option<&crate::owner::local_scope::LocalScope>,
        ) -> Result<Self> {
            if !path.is_absolute()
                || path == home
                || overlap(path, source)?
                || fs::canonicalize(path)? != path
            {
                return Err(Error::State("Unsafe data directory"));
            }
            let fd =
                file(unsafe { libc::open(cstring(path.as_os_str().as_bytes())?.as_ptr(), DIR) })?;
            let identity = checked_dir(&fd, true)?;
            match (local, stat_at(&fd, c".native-local-owner")) {
                (None, Err(ref e)) if missing(e) => {}
                (Some(scope), Ok(_)) => {
                    scope.verify(path)?;
                }
                _ => return Err(Error::Project("Incompatible Runtime data directory class")),
            }
            // One authoritative writer process per owner root. Keep the
            // lock inode rather than unlinking/recreating it at shutdown.
            let lock = file(unsafe {
                libc::openat(
                    fd.as_raw_fd(),
                    c".owner-state.lock".as_ptr(),
                    libc::O_RDWR
                        | libc::O_CREAT
                        | libc::O_NOFOLLOW
                        | libc::O_NONBLOCK
                        | libc::O_CLOEXEC,
                    0o600 as libc::c_int,
                )
            })?;
            let lock_identity = check_file(&stat_at(&fd, c".owner-state.lock")?, true)?;
            check_open(&lock, lock_identity, true)?;
            if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } < 0 {
                return Err(Error::State(
                    "Owner state is already in use or cannot be locked",
                ));
            }
            match (local, stat_at(&fd, c".native-local-owner")) {
                (None, Err(ref e)) if missing(e) => {}
                (Some(scope), Ok(_)) => {
                    scope.verify(path)?;
                }
                _ => return Err(Error::Project("Incompatible Runtime data directory class")),
            }
            #[cfg(target_os = "macos")]
            let layout = if local.is_some() {
                crate::release_bundle::distribution::layout::LayoutScope::detect(path, source)?
            } else { None };
            Ok(Self {
                path: path.to_owned(),
                #[cfg(target_os = "macos")]
                layout,
                identity,
                lock,
                lock_identity,
                toolchain_registry: Mutex::default(),
            })
        }
        pub fn path(&self) -> &Path {
            &self.path
        }
        /// Entire native installation envelope is reserved for owner-private
        /// files. Legacy explicit state roots retain their original scope.
        pub(crate) fn private_path(&self) -> &Path {
            #[cfg(target_os = "macos")]
            if let Some(layout) = &self.layout { return layout.path(); }
            &self.path
        }
        #[cfg(target_os = "macos")]
        pub(crate) fn update_layout(&self) -> Result<Option<&crate::release_bundle::distribution::layout::LayoutScope>> {
            if let Some(layout) = &self.layout { layout.verify()?; }
            Ok(self.layout.as_ref())
        }
        fn root(&self) -> Result<File> {
            #[cfg(target_os = "macos")]
            if let Some(layout) = &self.layout { layout.verify()?; }
            if fs::canonicalize(&self.path).map_err(|_| bad())? != self.path {
                return Err(bad());
            }
            let fd = file(unsafe {
                libc::open(cstring(self.path.as_os_str().as_bytes())?.as_ptr(), DIR)
            })
            .map_err(|_| bad())?;
            if checked_dir(&fd, true)? != self.identity {
                return Err(bad());
            }
            if check_file(&stat_at(&fd, c".owner-state.lock")?, true)? != self.lock_identity {
                return Err(bad());
            }
            check_open(&self.lock, self.lock_identity, true)?;
            Ok(fd)
        }
        pub fn verify(&self) -> Result<()> {
            self.root().map(|_| ())
        }
        /// Durable owner preference publication fence before deferred effects.
        pub(crate) fn sync_owner_preferences(&self,expected:&[u8])->Result<()> {
            let root=self.root()?;
            root.sync_all()?;
            if self.read("vm-preferences.json")?.as_deref()!=Some(expected){return Err(Error::Invalid);}
            self.verify()
        }
        fn parts(path: &str) -> Result<Vec<CString>> {
            if path.is_empty() || path.starts_with('/') || path.contains('\\') {
                return Err(bad());
            }
            path.split('/')
                .map(|part| {
                    if part.is_empty() || matches!(part, "." | "..") {
                        return Err(bad());
                    }
                    cstring(part.as_bytes())
                })
                .collect()
        }
        fn walk_checked(&self, parts: &[CString], private: bool) -> Result<File> {
            let mut fd = self.root()?;
            for component in parts {
                fd = file(unsafe { libc::openat(fd.as_raw_fd(), component.as_ptr(), DIR) })?;
                checked_dir(&fd, private)?;
            }
            Ok(fd)
        }
        /// Read only the already existing private dispatcher directory.
        /// Unlike dispatch_lock, this cannot create it. The shared flock
        /// excludes a simultaneous existing writer for this bounded read.
        #[cfg(test)]
        pub(crate) fn existing_dispatch_reader(&self) -> Result<DispatchFile<'_>> {
            self.existing_dispatch_lock(libc::LOCK_SH)
        }
        #[cfg(test)]
        pub(crate) fn existing_dispatch_writer(&self) -> Result<DispatchFile<'_>> {
            self.existing_dispatch_lock(libc::LOCK_EX)
        }
        #[cfg(test)]
        fn existing_dispatch_lock(&self, mode: libc::c_int) -> Result<DispatchFile<'_>> {
            let dir = self.walk_checked(&StateRoot::parts("dispatcher")?, true)?;
            let identity = checked_dir(&dir, true)?;
            if unsafe { libc::flock(dir.as_raw_fd(), mode | libc::LOCK_NB) } < 0 {
                return Err(io::Error::last_os_error().into());
            }
            let handle = DispatchFile {
                root: self,
                dir,
                identity,
            };
            handle.verify()?;
            Ok(handle)
        }
        pub(crate) fn dispatch_lock(&self) -> Result<DispatchFile<'_>> {
            let root = self.root()?;
            if unsafe { libc::mkdirat(root.as_raw_fd(), c"dispatcher".as_ptr(), 0o700) } < 0 {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::AlreadyExists {
                    return Err(error.into());
                }
            }
            let dir = file(unsafe { libc::openat(root.as_raw_fd(), c"dispatcher".as_ptr(), DIR) })?;
            let identity = checked_dir(&dir, true)?;
            if unsafe { libc::flock(dir.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } < 0 {
                return Err(io::Error::last_os_error().into());
            }
            let result = DispatchFile {
                root: self,
                dir,
                identity,
            };
            result.verify()?;
            Ok(result)
        }
        pub fn disk_geometry(&self, name: &str) -> Result<crate::disk_provision::Geometry> {
            if !valid_vm_name(name) {
                return Err(Error::Invalid);
            }
            crate::disk_provision::geometry(
                &self.walk_checked(&Self::parts(&format!("vms/{name}"))?, true)?,
            )
        }
        pub fn disk_commit(
            &self,
            name: &str,
            geometry: &crate::disk_provision::Geometry,
            previous: Option<&[u8]>,
            new: &[u8],
        ) -> Result<()> {
            let actual = self.disk_geometry(name)?;
            if !actual.same(geometry) {
                return Err(Error::State("VM disk changed before metadata publication"));
            }
            let manifest: serde_json::Value =
                crate::strict_json::parse(new).map_err(|_| Error::Invalid)?;
            if manifest["verified_sha256"].as_str() != Some(crate::disk_provision::release()?.1)
                || manifest["disk_gib"].as_u64() != Some(u64::from(actual.gib))
            {
                return Err(Error::Invalid);
            }
            self.publish(
                &format!("vms/{name}/image.json"),
                new,
                Some(previous),
                Some(actual.dir),
            )
        }
        pub fn vm_check(&self, name: &str) -> Result<()> {
            if !valid_vm_name(name) {
                return Err(Error::Invalid);
            }
            self.walk_checked(&Self::parts(&format!("vms/{name}"))?, true)?;
            Ok(())
        }
        pub fn read(&self, path: &str) -> Result<Option<Vec<u8>>> {
            self.read_with_mode(path, true)
        }
        pub fn read_reference(&self, path: &str) -> Result<Option<Vec<u8>>> {
            self.read_with_mode(path, false)
        }
        fn read_with_mode(&self, path: &str, private: bool) -> Result<Option<Vec<u8>>> {
            self.read_bounded(path, private, MAX_STATE)
        }
        fn read_bounded(&self, path: &str, private: bool, limit: usize) -> Result<Option<Vec<u8>>> {
            let parts = Self::parts(path)?;
            let (name, parent) = parts.split_last().ok_or_else(bad)?;
            let fd = match self.walk_checked(parent, vm_private_metadata(path).is_some()) {
                Ok(fd) => fd,
                Err(e) if missing(&e) => return Ok(None),
                Err(_) => return Err(bad()),
            };
            let st = match stat_at(&fd, name) {
                Ok(st) => st,
                Err(e) if missing(&e) => return Ok(None),
                Err(_) => return Err(bad()),
            };
            let identity = check_file(&st, private)?;
            if st.st_size < 0 || st.st_size as u64 > limit as u64 {
                return Err(Error::State("Settings too large"));
            }
            let stream = match file(unsafe { libc::openat(fd.as_raw_fd(), name.as_ptr(), RD) }) {
                Ok(stream) => stream,
                Err(e) if missing(&e) => return Ok(None),
                Err(_) => return Err(bad()),
            };
            check_open(&stream, identity, private).map_err(|e| match e {
                Error::Io(_) => Error::State(""),
                e => e,
            })?;
            let mut data = Vec::new();
            stream
                .take(limit as u64 + 1)
                .read_to_end(&mut data)
                .map_err(|_| Error::State(""))?;
            if data.len() > limit {
                return Err(Error::State("Settings too large"));
            }
            Ok(Some(data))
        }
        /// The inherited controller retains exact legacy Python JSON parsing
        /// and serialization. Only this worker may publish a new project index.
        pub fn commit_projects(&self, expected: Option<&[u8]>, data: &[u8]) -> Result<()> {
            if expected.is_some_and(|v| v.len() > MAX_STATE) || data.len() > MAX_STATE {
                return Err(Error::State("Settings too large"));
            }
            self.publish("projects.json", data, Some(expected), None)
        }
        pub(crate) fn pin_worktree_parent(&self, create: bool) -> Result<File> {
            self.verify()?;
            let root = self.root()?;
            if create && unsafe { libc::mkdirat(root.as_raw_fd(), c"worktrees".as_ptr(), 0o700) } != 0
                && io::Error::last_os_error().kind() != io::ErrorKind::AlreadyExists
            {
                return Err(bad());
            }
            self.walk_checked(&Self::parts("worktrees")?, true)
        }
        pub fn check_worktree(&self, name: &str, identity: [u64; 2]) -> Result<()> {
            let component = Self::parts(name)?;
            if component.len() != 1 {
                return Err(Error::Invalid);
            }
            let parent = self.walk_checked(&Self::parts("worktrees")?, true)?;
            let dir =
                file(unsafe { libc::openat(parent.as_raw_fd(), component[0].as_ptr(), DIR) })?;
            let st = dir.metadata()?;
            if identity != [st.dev(), st.ino()] {
                return Err(Error::Project("Worktree replaced"));
            }
            Ok(())
        }
        pub fn publish_harness_policy(
            &self,
            name: &str,
            expected: Option<&[u8]>,
            data: &[u8],
        ) -> Result<()> {
            if !crate::vm_registry::valid_vm_name(name) {
                return Err(Error::Invalid);
            }
            self.publish(
                &format!("vms/{name}/harnesses.json"),
                data,
                Some(expected),
                None,
            )
        }
        pub(crate) fn toolchain_registry_guard(&self) -> Result<MutexGuard<'_, ()>> {
            self.toolchain_registry.lock().map_err(|_| Error::State("Toolchain registry unavailable"))
        }
        pub fn publish_toolchain_registry(&self, expected: Option<&[u8]>, data: &[u8]) -> Result<()> {
            self.publish(crate::toolchain_registry::PATH, data, Some(expected), None)
        }
        pub fn publish_worktrees(&self, expected: Option<&[u8]>, data: &[u8]) -> Result<()> {
            self.publish("worktrees.json", data, Some(expected), None)
        }
        pub(crate) fn read_clean_dispatch(&self) -> Result<Option<Vec<u8>>> {
            self.read_bounded(crate::owner::clean_dispatch::PATH, true, crate::owner::clean_dispatch::MAX_STATE)
        }
        pub(crate) fn publish_clean_dispatch(&self, expected: Option<&[u8]>, data: &[u8]) -> Result<()> {
            if expected.is_some_and(|v|v.len()>crate::owner::clean_dispatch::MAX_STATE) || data.len()>crate::owner::clean_dispatch::MAX_STATE { return Err(Error::Invalid); }
            self.publish(crate::owner::clean_dispatch::PATH,data,Some(expected),None)
        }
        pub(crate) fn read_clean_mcp(&self) -> Result<Option<Vec<u8>>> {
            self.read_bounded(crate::owner::clean_mcp::PATH, true, crate::owner::clean_mcp::MAX_STATE)
        }
        pub(crate) fn publish_clean_mcp(&self, expected: Option<&[u8]>, data: &[u8]) -> Result<()> {
            if expected.is_some_and(|v| v.len() > crate::owner::clean_mcp::MAX_STATE) || data.len() > crate::owner::clean_mcp::MAX_STATE {
                return Err(Error::State("Settings too large"));
            }
            self.publish(crate::owner::clean_mcp::PATH, data, Some(expected), None)
        }
        pub fn publish_mcp_registry(&self, expected: Option<&[u8]>, data: &[u8]) -> Result<()> {
            self.publish("mcp-registry.json", data, Some(expected), None)
        }
        pub fn publish_model_disabled(&self, expected: Option<&[u8]>, data: &[u8]) -> Result<()> {
            self.publish("disabled-models.json", data, Some(expected), None)
        }
        pub fn publish_model_guidance(&self, expected: Option<&[u8]>, data: &[u8]) -> Result<()> {
            self.publish("model-guidance.json", data, Some(expected), None)
        }
        pub fn publish_desktop_capability(
            &self,
            publication: &crate::desktop_authority::LocalPublication,
        ) -> Result<()> {
            self.publish(
                "desktop-lyra-capability.json",
                publication.as_bytes(),
                None,
                None,
            )
        }
        pub fn read_desktop_capability(&self) -> Result<Option<Vec<u8>>> {
            self.read_bounded("desktop-lyra-capability.json", true, 256)
        }
        /// Revoke only the fixed private capability verified by native desktop
        /// authority. No generic write, read or revoke over the owner pipe.
        pub fn revoke_desktop(&self, expected: &[u8]) -> Result<bool> {
            if expected.len() > 256 {
                return Err(Error::State("Settings too large"));
            }
            let name = c"desktop-lyra-capability.json";
            let root = self.root()?;
            let st = match stat_at(&root, name) {
                Ok(st) => st,
                Err(e) if missing(&e) => return Ok(false),
                Err(_) => return Err(bad()),
            };
            let identity = check_file(&st, true)?;
            if st.st_size < 0 || st.st_size > 256 {
                return Err(Error::State("Settings too large"));
            }
            let stream = match file(unsafe { libc::openat(root.as_raw_fd(), name.as_ptr(), RD) }) {
                Ok(stream) => stream,
                Err(e) if missing(&e) => return Ok(false),
                Err(_) => return Err(bad()),
            };
            check_open(&stream, identity, true)?;
            let mut data = Vec::new();
            stream.take(257).read_to_end(&mut data)?;
            if data.len() > 256 {
                return Err(Error::State("Settings too large"));
            }
            if data != expected {
                return Ok(false);
            }
            self.verify()?;
            let current = match stat_at(&root, name) {
                Ok(st) => st,
                Err(e) if missing(&e) => return Ok(false),
                Err(_) => return Err(bad()),
            };
            if check_file(&current, true)? != identity {
                return Ok(false);
            }
            if unsafe { libc::unlinkat(root.as_raw_fd(), name.as_ptr(), 0) } < 0 {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::NotFound {
                    return Ok(false);
                }
                return Err(error.into());
            }
            Ok(true)
        }
        pub fn write(&self, path: &str, data: &[u8]) -> Result<()> {
            if path == "worktrees.json"
                || path == crate::toolchain_registry::PATH
                || matches!(
                    path,
                    "disabled-models.json" | "model-guidance.json" | "desktop-lyra-capability.json"
                )
                || path == crate::dispatch_layout::PATH
                || (crate::vm_registry::vm_file(path).is_some() && path.ends_with("/image.json"))
            {
                return Err(Error::Invalid);
            }
            self.publish(path, data, None, None)
        }
        fn publish(
            &self,
            path: &str,
            data: &[u8],
            expected: Option<Option<&[u8]>>,
            expected_dir: Option<(u64, u64)>,
        ) -> Result<()> {
            if data.len() > MAX_STATE {
                return Err(Error::State("Settings too large"));
            }
            let parts = Self::parts(path)?;
            let (name, parent) = parts.split_last().ok_or_else(bad)?;
            let vm_mode = vm_private_metadata(path);
            let fd = self
                .walk_checked(parent, vm_mode.is_some())
                .map_err(write_parent_error)?;
            let pinned = checked_dir(&fd, vm_mode.is_some()).map_err(write_parent_error)?;
            if expected_dir.is_some_and(|id| id != pinned) {
                return Err(bad());
            }
            // VM metadata is never silently replaced when the existing entry
            // is unsafe. The general owner writer retains its old behavior.
            let previous = if let Some(private) = vm_mode {
                match stat_at(&fd, name) {
                    Ok(st) => Some(check_file(&st, private)?),
                    Err(e) if missing(&e) => None,
                    Err(e) => return Err(e),
                }
            } else {
                None
            };
            let mut bytes = [0u8; 16];
            getrandom::getrandom(&mut bytes).map_err(|_| bad())?;
            let temp = cstring(format!(".lyra-state-{}", crate::hex(&bytes)).as_bytes())?;
            let mut stream = file(unsafe {
                libc::openat(
                    fd.as_raw_fd(),
                    temp.as_ptr(),
                    libc::O_WRONLY
                        | libc::O_CREAT
                        | libc::O_EXCL
                        | libc::O_NOFOLLOW
                        | libc::O_CLOEXEC,
                    0o600 as libc::c_int,
                )
            })?;
            let mut stage = Stage {
                fd: &fd,
                name: temp,
                active: true,
            };
            stream.set_permissions(fs::Permissions::from_mode(0o600))?;
            stream.write_all(data)?;
            if unsafe { libc::fsync(stream.as_raw_fd()) } < 0 {
                return Err(io::Error::last_os_error().into());
            }
            check_open(
                &stream,
                check_file(&stat_at(&fd, &stage.name)?, true)?,
                true,
            )?;
            // Check the previous exact bytes just before publication while
            // the authoritative worker holds the owner lock. An arbitrary
            // external writer that ignores that lock remains unsupported.
            if let Some(expected) = expected {
                if self.read(path)?.as_deref() != expected {
                    return Err(Error::State(if path == "worktrees.json" {
                        "Worktree registry changed"
                    } else if path == crate::toolchain_registry::PATH {
                        "Toolchain registry changed"
                    } else if path.ends_with("/harnesses.json") {
                        "Harness policy changed"
                    } else {
                        if path.ends_with("/image.json") {
                            "VM image metadata changed"
                        } else {
                            "Project index changed"
                        }
                    }));
                }
            }
            if let Some(private) = vm_mode {
                let current = match stat_at(&fd, name) {
                    Ok(st) => Some(check_file(&st, private)?),
                    Err(e) if missing(&e) => None,
                    Err(e) => return Err(e),
                };
                if current != previous {
                    return Err(bad());
                }
            }
            let live = self
                .walk_checked(parent, vm_mode.is_some())
                .map_err(write_parent_error)?;
            if checked_dir(&live, vm_mode.is_some()).map_err(write_parent_error)? != pinned {
                return Err(bad());
            }
            if unsafe {
                libc::renameat(
                    fd.as_raw_fd(),
                    stage.name.as_ptr(),
                    fd.as_raw_fd(),
                    name.as_ptr(),
                )
            } < 0
            {
                return Err(io::Error::last_os_error().into());
            }
            stage.active = false;
            Ok(())
        }
        pub fn vm_names(&self) -> Result<Vec<String>> {
            let parts = Self::parts("vms")?;
            let fd = match self.walk_checked(&parts, true) {
                Ok(fd) => fd,
                Err(e) if missing(&e) => return Ok(vec![]),
                Err(e) => return Err(e),
            };
            // Read only the pinned directory's entries. fdopendir re-opens
            // "." and never follows a VM directory supplied by a caller.
            let raw = unsafe { libc::openat(fd.as_raw_fd(), c".".as_ptr(), DIR) };
            if raw < 0 {
                return Err(io::Error::last_os_error().into());
            }
            let dir = unsafe { libc::fdopendir(raw) };
            if dir.is_null() {
                unsafe { libc::close(raw) };
                return Err(bad());
            }
            struct Dir(*mut libc::DIR);
            impl Drop for Dir {
                fn drop(&mut self) {
                    unsafe {
                        libc::closedir(self.0);
                    }
                }
            }
            let dir = Dir(dir);
            let mut names = Vec::new();
            loop {
                #[cfg(target_os = "macos")]
                unsafe {
                    *libc::__error() = 0;
                }
                #[cfg(not(target_os = "macos"))]
                unsafe {
                    *libc::__errno_location() = 0;
                }
                let entry = unsafe { libc::readdir(dir.0) };
                if entry.is_null() {
                    #[cfg(target_os = "macos")]
                    let error = unsafe { *libc::__error() };
                    #[cfg(not(target_os = "macos"))]
                    let error = unsafe { *libc::__errno_location() };
                    if error != 0 {
                        return Err(io::Error::from_raw_os_error(error).into());
                    }
                    break;
                }
                let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
                if let Ok(name) = name.to_str() {
                    if name.starts_with("lyra-qemu-") {
                        if names.len() >= 16384 {
                            return Err(Error::State("VM registry too large"));
                        }
                        names.push(name.to_owned());
                    }
                }
            }
            Ok(names)
        }
    }
    struct Stage<'a> {
        fd: &'a File,
        name: CString,
        active: bool,
    }
    impl Drop for Stage<'_> {
        fn drop(&mut self) {
            if self.active {
                unsafe {
                    libc::unlinkat(self.fd.as_raw_fd(), self.name.as_ptr(), 0);
                }
            }
        }
    }
    include!("mounts.rs");
    include!("ssh_state.rs");
    include!("skill_state.rs");
    include!("skill_import_state.rs");
    include!("skill_owner.rs");
    mod native_skill_mount_adapter {
        use super::*;
        include!("skill_mount_reader.rs");
    }
    pub(crate) use native_skill_mount_adapter::{FixtureSkillReceipt, FixtureSkillStamp};
    include!("owner/vm_state_io.rs");
}
#[cfg(unix)]
pub use posix::{overlap, StateRoot};
#[cfg(unix)]
pub(crate) use posix::{
    DispatchSnapshot, FixtureSkillReceipt, FixtureSkillStamp, SkillImportResult, SkillImportStage,
    SKILL_CLEANUP_FAILED,
};

#[cfg(not(unix))]
pub struct StateRoot;
#[cfg(not(unix))]
impl StateRoot {
    pub fn ssh_load(&self, _: &str) -> Result<Option<u16>> {
        Err(Error::Invalid)
    }
    pub fn ssh_prepare(
        &self,
        _: &str,
        _: &[u16],
        _: bool,
    ) -> Result<(u16, Option<serde_json::Value>)> {
        Err(Error::Invalid)
    }
    pub fn ssh_public(&self, _: &str) -> Result<String> {
        Err(Error::Invalid)
    }
    pub fn ssh_seed(&self, _: &str) -> Result<serde_json::Value> {
        Err(Error::Invalid)
    }
    pub fn ssh_forget_guest(&self, _: &str) -> Result<()> {
        Err(Error::Invalid)
    }
    pub fn ssh_pin(&self, _: &str, _: u16, _: &str) -> Result<()> {
        Err(Error::Invalid)
    }
    pub fn marker_read(&self, _: &str, _: &str) -> Result<Option<Vec<u8>>> {
        Err(Error::Invalid)
    }
    pub fn marker_write(&self, _: &str, _: &str, _: &[u8]) -> Result<()> {
        Err(Error::Invalid)
    }
    pub fn marker_remove(&self, _: &str, _: &str) -> Result<()> {
        Err(Error::Invalid)
    }
    pub fn mount_check(&self, _: &str, _: bool) -> Result<Option<String>> {
        Err(Error::Invalid)
    }
    pub fn mount_shares(&self, _: &str) -> Result<(Option<Vec<u8>>, Option<String>)> {
        Err(Error::Invalid)
    }
    pub fn mount_commit(&self, _: &str, _: &str, _: bool, _: Option<&str>) -> Result<String> {
        Err(Error::Invalid)
    }
    pub fn open(_: &Path, _: &Path, _: &Path) -> Result<Self> {
        Err(Error::State("Native Windows owner state is not verified"))
    }
    pub fn verify(&self) -> Result<()> {
        Err(Error::Invalid)
    }
    pub fn path(&self) -> &Path {
        Path::new("")
    }
    pub(crate) fn private_path(&self) -> &Path { self.path() }
    pub fn read(&self, _: &str) -> Result<Option<Vec<u8>>> {
        Err(Error::Invalid)
    }
    pub fn read_reference(&self, _: &str) -> Result<Option<Vec<u8>>> {
        Err(Error::Invalid)
    }
    pub fn commit_projects(&self, _: Option<&[u8]>, _: &[u8]) -> Result<()> {
        Err(Error::Invalid)
    }
    pub fn check_worktree(&self, _: &str, _: [u64; 2]) -> Result<()> {
        Err(Error::Invalid)
    }
    pub fn publish_worktrees(&self, _: Option<&[u8]>, _: &[u8]) -> Result<()> {
        Err(Error::Invalid)
    }
    pub fn publish_mcp_registry(&self, _: Option<&[u8]>, _: &[u8]) -> Result<()> {
        Err(Error::Invalid)
    }
    pub fn revoke_desktop(&self, _: &[u8]) -> Result<bool> {
        Err(Error::Invalid)
    }
    pub fn write(&self, _: &str, _: &[u8]) -> Result<()> {
        Err(Error::Invalid)
    }
    pub fn vm_names(&self) -> Result<Vec<String>> {
        Err(Error::Invalid)
    }
    pub fn vm_check(&self, _: &str) -> Result<()> {
        Err(Error::Invalid)
    }
}
#[cfg(not(unix))]
pub fn overlap(_: &Path, _: &Path) -> Result<bool> {
    Err(Error::Invalid)
}
