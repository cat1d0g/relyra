//! Fresh native state only. The reserved marker name also excludes older
//! launchers, but only the v3 contents and the original lock inodes are valid.
use crate::{
    error::{Error, Result},
    state::overlap,
};
use std::{
    fs::{self, File, OpenOptions},
    io::Read,
    os::unix::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawFd,
    },
    path::{Path, PathBuf},
};

pub(crate) const MARKER: &str = ".native-local-owner";
const DENIED: Error =
    Error::Project("Rust Runtime requires a new or marked private non-Runtime data directory");
#[derive(Clone)]
pub(crate) struct LocalScope {
    root: PathBuf,
    identity: (u64, u64),
    supervisor: (u64, u64),
    owner: (u64, u64),
    marker: (u64, u64),
}
fn id(m: &fs::Metadata) -> (u64, u64) {
    (m.dev(), m.ino())
}
fn private(path: &Path) -> Result<fs::Metadata> {
    let m = fs::symlink_metadata(path)?;
    if !path.is_absolute()
        || path.canonicalize()? != path
        || !m.is_dir()
        || m.uid() != unsafe { libc::geteuid() }
        || m.mode() & 0o077 != 0
    {
        return Err(DENIED);
    }
    Ok(m)
}
fn lock_identity(path: &Path) -> Result<(u64, u64)> {
    let m = fs::symlink_metadata(path)?;
    if !m.is_file()
        || m.nlink() != 1
        || m.uid() != unsafe { libc::geteuid() }
        || m.mode() & 0o077 != 0
    {
        return Err(DENIED);
    }
    Ok(id(&m))
}
fn marker_bytes(
    identity: (u64, u64),
    supervisor: (u64, u64),
    owner: (u64, u64),
    marker: (u64, u64),
) -> Vec<u8> {
    format!(
        "lyra-rust-runtime-v3:{}:{}:{}:{}:{}:{}:{}:{}\n",
        identity.0, identity.1, supervisor.0, supervisor.1, owner.0, owner.1, marker.0, marker.1
    )
    .into_bytes()
}

/// The launcher must check this before creating the first lock or snapshot.
pub(crate) fn check_path(root: &Path, home: &Path, protected: &Path, bundle: &Path) -> Result<()> {
    private(root)?;
    if root == home || overlap(root, protected)? || overlap(root, bundle)? {
        return Err(DENIED);
    }
    if root.starts_with(std::env::temp_dir().canonicalize()?)
        && root
            .parent()
            .and_then(Path::file_name)
            .and_then(|v| v.to_str())
            .is_some_and(|s| s.starts_with("lyra-native-owner-fixture-"))
    {
        return Err(DENIED);
    }
    if std::env::var_os("LYRA_RUST_STATE").as_deref().map(Path::new) != Some(root) {
        return Err(DENIED);
    }
    Ok(())
}
/// A marker is not a request to import older state: absent marker means an
/// absolutely empty directory, except the just-created exact supervisor lock.
pub(crate) fn preflight(root: &Path) -> Result<bool> {
    match fs::symlink_metadata(root.join(MARKER)) {
        Ok(_) => {
            LocalScope::load(root)?;
            Ok(false)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if fs::read_dir(root)?.next().is_some() {
                return Err(DENIED);
            }
            Ok(true)
        }
        Err(e) => Err(e.into()),
    }
}
impl LocalScope {
    pub(crate) fn load(root: &Path) -> Result<Self> {
        let s = Self {
            root: root.to_owned(),
            identity: id(&private(root)?),
            supervisor: lock_identity(&root.join(".runtime-supervisor.lock"))?,
            owner: lock_identity(&root.join(".owner-state.lock"))?,
            marker: lock_identity(&root.join(MARKER))?,
        };
        s.verify(root)?;
        Ok(s)
    }
    pub(crate) fn verify(&self, root: &Path) -> Result<()> {
        if root != self.root
            || id(&private(root)?) != self.identity
            || lock_identity(&root.join(".runtime-supervisor.lock"))? != self.supervisor
            || lock_identity(&root.join(".owner-state.lock"))? != self.owner
        {
            return Err(DENIED);
        }
        let path = root.join(MARKER);
        let f = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(&path)?;
        let before = f.metadata()?;
        if !before.is_file()
            || id(&before) != self.marker
            || before.uid() != unsafe { libc::geteuid() }
            || before.mode() & 0o077 != 0
            || before.nlink() != 1
            || before.len() > 256
        {
            return Err(DENIED);
        }
        let mut bytes = Vec::new();
        (&f).take(257).read_to_end(&mut bytes)?;
        let after = f.metadata()?;
        let named = fs::symlink_metadata(path)?;
        if bytes != marker_bytes(self.identity, self.supervisor, self.owner, self.marker)
            || id(&before) != id(&after)
            || id(&after) != id(&named)
            || before.len() != after.len()
            || before.mtime() != after.mtime()
            || before.mtime_nsec() != after.mtime_nsec()
            || id(&private(root)?) != self.identity
            || lock_identity(&root.join(".runtime-supervisor.lock"))? != self.supervisor
            || lock_identity(&root.join(".owner-state.lock"))? != self.owner
        {
            return Err(DENIED);
        }
        Ok(())
    }
    pub(crate) fn initialize(root: &Path, dir: &File, lock: &File, fresh: bool) -> Result<Self> {
        use std::{io::Write, os::fd::FromRawFd};
        let identity = id(&private(root)?);
        if id(&dir.metadata()?) != identity {
            return Err(DENIED);
        }
        if fresh {
            let entries = fs::read_dir(root)?
                .map(|e| Ok(e?.file_name()))
                .collect::<std::io::Result<Vec<_>>>()?;
            if entries.len() != 1
                || entries[0] != ".runtime-supervisor.lock"
                || id(&lock.metadata()?)
                    != id(&fs::symlink_metadata(
                        root.join(".runtime-supervisor.lock"),
                    )?)
            {
                return Err(DENIED);
            }
            let owner_fd = unsafe {
                libc::openat(
                    dir.as_raw_fd(),
                    c".owner-state.lock".as_ptr(),
                    libc::O_RDWR
                        | libc::O_CREAT
                        | libc::O_EXCL
                        | libc::O_NOFOLLOW
                        | libc::O_CLOEXEC,
                    0o600,
                )
            };
            if owner_fd < 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            let owner_lock = unsafe { File::from_raw_fd(owner_fd) };
            if unsafe { libc::flock(owner_lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
                return Err(DENIED);
            }
            let fd = unsafe {
                libc::openat(
                    dir.as_raw_fd(),
                    c".native-local-owner".as_ptr(),
                    libc::O_WRONLY
                        | libc::O_CREAT
                        | libc::O_EXCL
                        | libc::O_NOFOLLOW
                        | libc::O_CLOEXEC,
                    0o600,
                )
            };
            if fd < 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            let mut f = unsafe { File::from_raw_fd(fd) };
            let supervisor_id = id(&lock.metadata()?);
            let owner_id = id(&owner_lock.metadata()?);
            if lock_identity(&root.join(".runtime-supervisor.lock"))? != supervisor_id
                || lock_identity(&root.join(".owner-state.lock"))? != owner_id
            {
                return Err(DENIED);
            }
            f.write_all(&marker_bytes(
                identity,
                supervisor_id,
                owner_id,
                id(&f.metadata()?),
            ))?;
            f.sync_all()?;
            dir.sync_all()?;
        }
        let scope = Self::load(root)?;
        scope.check_roster(true)?;
        Ok(scope)
    }
    /// Reject configuration for every unported service. Only these native
    /// local artifacts are admissible, even if a stale root was modified.
    pub(crate) fn check_roster(&self, before_run: bool) -> Result<()> {
        self.verify(&self.root)?;
        for entry in fs::read_dir(&self.root)? {
            let e = entry?;
            let name = e.file_name();
            let n = name.to_str().ok_or(DENIED)?;
            match n {
                MARKER | ".runtime-supervisor.lock" | ".owner-state.lock" | "projects.json" | "project-groups.json" | "project-capabilities.json" | "vm-preferences.json" | "worktrees.json" | crate::toolchain_registry::PATH => {
                    let m = fs::symlink_metadata(e.path())?;
                    if !m.is_file()
                        || m.nlink() != 1
                        || m.uid() != unsafe { libc::geteuid() }
                        || m.mode() & 0o077 != 0
                    {
                        return Err(DENIED);
                    }
                }
                // Supervisor has already armed its existing durable
                // recovery fence before the child verifies its inherited
                // lease. Recovery validates the boot-bound contents separately
                // while holding both native locks before admitting a new run.
                ".runtime-cleanup-required" if !before_run => {
                    let m = fs::symlink_metadata(e.path())?;
                    if !m.is_file()
                        || m.nlink() != 1
                        || m.uid() != unsafe { libc::geteuid() }
                        || m.mode() & 0o077 != 0
                        || m.len() > 256
                    {
                        return Err(DENIED);
                    }
                }
                crate::owner::clean_dispatch::PATH => {
                    let m=fs::symlink_metadata(e.path())?;
                    if !m.is_file() || m.nlink()!=1 || m.uid()!=unsafe{libc::geteuid()} || m.mode() & 0o077 !=0 || m.len()>crate::owner::clean_dispatch::MAX_STATE as u64 {return Err(DENIED);}
                }
                crate::owner::clean_mcp::PATH => {
                    let m = fs::symlink_metadata(e.path())?;
                    if !m.is_file() || m.nlink() != 1 || m.uid() != unsafe { libc::geteuid() }
                        || m.mode() & 0o077 != 0 || m.len() > crate::owner::clean_mcp::MAX_STATE as u64
                    {
                        return Err(DENIED);
                    }
                }
                "host-runtime" => {
                    private(&e.path())?;
                    if before_run && fs::read_dir(e.path())?.next().is_some() {
                        return Err(DENIED);
                    }
                }
                "skills" | "worktrees" => { private(&e.path())?; }
                "cache" => {
                    private(&e.path())?;
                    for f in fs::read_dir(e.path())? {
                        let f = f?;
                        if f.file_name() == crate::release_bundle::netro_pack::CACHE {
                            crate::release_bundle::netro_pack::validate_roster(&f.path()).map_err(|_| DENIED)?;
                            continue;
                        }
                        if f.file_name() != "images" && f.file_name() != "locale-packages" && f.file_name() != crate::release_bundle::paseo_pack::CACHE {
                            return Err(DENIED);
                        }
                        private(&f.path())?;
                    }
                }
                "vms" => {
                    private(&e.path())?;
                    for vm in fs::read_dir(e.path())? {
                        let vm = vm?;
                        if !vm
                            .file_name()
                            .to_str()
                            .is_some_and(crate::vm_registry::valid_vm_name)
                        {
                            return Err(DENIED);
                        }
                        private(&vm.path())?;
                        for item in fs::read_dir(vm.path())? {
                            let item = item?;
                            let name = item.file_name();
                            let n = name.to_str().ok_or(DENIED)?;
                            match n {
                                "ssh" => {
                                    private(&item.path())?;
                                    let mut expected = std::collections::BTreeSet::from(["client", "client.pub", "guest-host.pub", "known_hosts", "client.conf", "port.json"]);
                                    for leaf in fs::read_dir(item.path())? {
                                        let leaf = leaf?;
                                        let name = leaf.file_name();
                                        if !name.to_str().is_some_and(|n| expected.remove(n)) { return Err(DENIED); }
                                        let m = fs::symlink_metadata(leaf.path())?;
                                        if !m.is_file() || m.nlink()!=1 || m.uid()!=unsafe { libc::geteuid() } || m.mode() & 0o077 != 0 || m.len()>16384 { return Err(DENIED); }
                                    }
                                    if !expected.is_empty() { return Err(DENIED); }
                                }
                                "seed-data" => {
                                    private(&item.path())?;
                                }
                                "disk-shrink.pending" => {
                                    let m=fs::symlink_metadata(item.path())?;
                                    if !m.is_file()||m.nlink()!=1||m.uid()!=unsafe{libc::geteuid()}||m.mode()&0o077!=0||m.len()>65536{return Err(DENIED);}
                                }
                                n if n.len()==44 && n.starts_with("disk-shrink-") && n[12..].bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)) => {
                                    private(&item.path())?;
                                    for file in fs::read_dir(item.path())? {
                                        let file=file?;let leaf=file.file_name();let leaf=leaf.to_str().ok_or(DENIED)?;
                                        let max=match leaf{"original-image.json"=>65536,"base.qcow2"|"overlay.qcow2"|"source.qcow2"|"disk.raw"|"root.ext4"=>1025*lyra_runtime_core::vm_image::GIB,_=>return Err(DENIED)};
                                        let m=fs::symlink_metadata(file.path())?;
                                        if !m.is_file()||m.nlink()!=1||m.uid()!=unsafe{libc::geteuid()}||m.mode()&0o077!=0||m.len()>max{return Err(DENIED);}
                                    }
                                }
                                "base.qcow2"
                                | "overlay.qcow2"
                                | "image.json"
                                | "network.json"
                                | "host-bridge.json"
                                | "hardware.json"
                                | "seed.iso"
                                | "shares.json"
                                | "mount-revision.json"
                                | "mount-service"
                                | "boot.log" => {
                                    let m = fs::symlink_metadata(item.path())?;
                                    if !m.is_file()
                                        || m.nlink() != 1
                                        || m.uid() != unsafe { libc::geteuid() }
                                        || m.mode() & 0o022 != 0
                                    {
                                        return Err(DENIED);
                                    }
                                }
                                _ => return Err(DENIED),
                            }
                        }
                    }
                }
                _ => return Err(DENIED),
            }
        }
        Ok(())
    }
}
