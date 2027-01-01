//! Private run snapshot and source identity checks.
use super::{private_dir, same, uncertain, SupervisorLock};
use crate::error::{Error, Result};
use std::{
    ffi::{CStr, CString},
    fs::{self, File},
    io,
    os::fd::AsRawFd,
    path::{Path, PathBuf},
};
pub(super) struct Snapshot {
    run: PathBuf,
    parent: PathBuf,
    run_fd: File,
    parent_fd: File,
}
impl Snapshot {
    pub(super) fn run_path(&self) -> &Path {
        &self.run
    }
    pub(super) fn run_dir(&self) -> &File {
        &self.run_fd
    }
    pub(super) fn validate(root: &Path, assets: &Path) -> Result<Self> {
        let runtime = assets.parent().ok_or(Error::Invalid)?;
        let run = runtime.parent().ok_or(Error::Invalid)?;
        let parent = run.parent().ok_or(Error::Invalid)?;
        if runtime.file_name().and_then(|v| v.to_str()) != Some("runtime")
            || parent != root.join("host-runtime")
            || !run
                .file_name()
                .and_then(|v| v.to_str())
                .is_some_and(|v| v.starts_with("run-"))
            || run.canonicalize()? != run
            || parent.canonicalize()? != parent
        {
            return Err(Error::Invalid);
        }
        let run_fd = File::open(run)?;
        let parent_fd = File::open(parent)?;
        let s = Self {
            run: run.to_owned(),
            parent: parent.to_owned(),
            run_fd,
            parent_fd,
        };
        s.check()?;
        let executable = runtime.join("native/lyra-runtime");
        let actual = std::env::current_exe()?.canonicalize()?;
        use std::os::unix::fs::MetadataExt;
        let m = fs::symlink_metadata(&executable)?;
        if actual != executable
            || executable.canonicalize()? != executable
            || !m.is_file()
            || m.uid() != unsafe { libc::getuid() }
            || m.mode() & 0o077 != 0
            || m.mode() & 0o100 == 0
            || m.nlink() != 1
        {
            return Err(Error::Invalid);
        }
        Ok(s)
    }
    pub(super) fn check(&self) -> io::Result<()> {
        if self.run.canonicalize()? != self.run
            || self.parent.canonicalize()? != self.parent
            || !private_dir(&self.run_fd.metadata()?)
            || !private_dir(&self.parent_fd.metadata()?)
            || !same(&self.run_fd.metadata()?, &fs::symlink_metadata(&self.run)?)
            || !same(
                &self.parent_fd.metadata()?,
                &fs::symlink_metadata(&self.parent)?,
            )
        {
            return Err(uncertain());
        }
        Ok(())
    }
    pub(super) fn clear(self) -> io::Result<()> {
        self.check()?;
        // Rust remove_dir_all does not follow descendant symlinks. Scope is
        // exactly the pinned private run directory, never owner state.
        fs::remove_dir_all(&self.run)?;
        self.parent_fd.sync_all()
    }
}
pub(super) fn ensure_directory(
    parent: &File,
    name: &CStr,
    allow_existing: bool,
) -> io::Result<File> {
    if unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) } < 0 {
        let error = io::Error::last_os_error();
        if !allow_existing || error.kind() != io::ErrorKind::AlreadyExists {
            return Err(error);
        }
    }
    let dir = super::openat(parent, name, libc::O_RDONLY | libc::O_DIRECTORY)?;
    if !private_dir(&dir.metadata()?) {
        return Err(uncertain());
    }
    parent.sync_all()?;
    Ok(dir)
}
pub(super) fn prepare_run(guard: &SupervisorLock) -> io::Result<Snapshot> {
    guard.revalidate()?;
    let parent = guard.path.join("host-runtime");
    let parent_fd = ensure_directory(&guard.dir, c"host-runtime", true)?;
    let mut nonce = [0u8; 16];
    getrandom::getrandom(&mut nonce).map_err(|_| uncertain())?;
    let name = format!("run-{}", crate::hex(&nonce));
    let native = CString::new(name.as_str()).map_err(|_| uncertain())?;
    let run_fd = ensure_directory(&parent_fd, &native, false)?;
    let snapshot = Snapshot {
        run: parent.join(name),
        parent,
        run_fd,
        parent_fd,
    };
    snapshot.check()?;
    Ok(snapshot)
}
pub(super) fn owner_paths() -> Result<(PathBuf, PathBuf)> {
    let home = PathBuf::from(std::env::var_os("HOME").ok_or(Error::Invalid)?).canonicalize()?;
    let protected = if cfg!(target_os = "macos") {
        home.join("Library/Application Support/LyraRuntime")
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share"))
            .join("lyra-runtime")
    };
    if !protected.is_absolute() {
        return Err(Error::Invalid);
    }
    let protected = if protected.exists() {
        protected.canonicalize()?
    } else {
        protected
    };
    Ok((home, protected))
}
