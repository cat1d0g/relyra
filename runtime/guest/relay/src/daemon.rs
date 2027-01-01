//! Linux-only FUSE mount lifecycle; the host remains the source of approved
//! keys and of read/write policy. The daemon never contacts a network.
use crate::{
    manifest::{self, Share},
    wire::{self, Frames},
};
use std::{
    collections::BTreeMap,
    ffi::{CStr, CString},
    fs::{self, File, OpenOptions, Permissions},
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{symlink, PermissionsExt},
        },
    },
    path::{Path, PathBuf},
    sync::atomic::Ordering,
    thread,
    time::{Duration, Instant},
};

const PORT: &str = "/dev/virtio-ports/org.lyra.files";
const HOME: &str = "/home/ubuntu";
const MAP: &str = "/run/lyra-projects.json";
const DIR_FLAGS: i32 = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
fn error(text: &str) -> io::Error {
    io::Error::other(text)
}
fn check(code: i32) -> io::Result<()> {
    if code < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
fn file(fd: i32) -> io::Result<File> {
    if fd < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(unsafe { File::from_raw_fd(fd) })
    }
}
fn remove(path: impl AsRef<Path>) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}
fn marker(line: &str) -> io::Result<()> {
    OpenOptions::new()
        .write(true)
        .open("/dev/console")?
        .write_all(line.as_bytes())
}
pub fn failed() {
    let _ = marker("LYRA_SHARE_FAILED\n");
}

extern "C" fn stop(_: libc::c_int) {
    wire::STOP.store(true, Ordering::Relaxed);
}
fn signals() -> io::Result<()> {
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = stop as *const () as usize;
        libc::sigemptyset(&mut action.sa_mask);
        check(libc::sigaction(
            libc::SIGTERM,
            &action,
            std::ptr::null_mut(),
        ))
    }
}
fn account() -> io::Result<()> {
    // Preserve the fixed canonical Ubuntu account and IDs. No guest-provided
    // username selects a different account or authorizes another home.
    let uid = unsafe { libc::getpwnam(c"ubuntu".as_ptr()) };
    if unsafe { libc::geteuid() } != 0
        || uid.is_null()
        || unsafe { ((*uid).pw_uid, (*uid).pw_gid) } != (1000, 1000)
    {
        return Err(error("Unexpected guest user"));
    }
    Ok(())
}
struct Alias(Option<PathBuf>);
impl Alias {
    fn create(username: &str) -> io::Result<Self> {
        let alias = Path::new("/home").join(username);
        if alias == Path::new(HOME) {
            return Ok(Self(None));
        }
        match fs::symlink_metadata(&alias) {
            Ok(m) if m.file_type().is_symlink() && fs::read_link(&alias)? == Path::new(HOME) => {
                Ok(Self(None))
            }
            Ok(_) => Err(error("Unexpected home alias")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                symlink(HOME, &alias)?;
                Ok(Self(Some(alias)))
            }
            Err(e) => Err(e),
        }
    }
}
impl Drop for Alias {
    fn drop(&mut self) {
        if let Some(alias) = &self.0 {
            if fs::read_link(alias).is_ok_and(|p| p == Path::new(HOME)) {
                let _ = remove(alias);
            }
        }
    }
}
struct Mapping;
impl Mapping {
    fn publish(mapping: &BTreeMap<String, String>) -> io::Result<()> {
        // mkstemp creates a private file beside the map; publish by rename.
        let mut tmp = b"/run/.lyra-projects-XXXXXX\0".to_vec();
        let fd = unsafe { libc::mkstemp(tmp.as_mut_ptr().cast()) };
        let mut f = file(fd)?;
        let name = Path::new(std::ffi::OsStr::from_bytes(&tmp[..tmp.len() - 1]));
        let result = (|| {
            serde_json::to_writer(&mut f, mapping)?;
            f.set_permissions(Permissions::from_mode(0o644))?;
            drop(f);
            fs::rename(name, MAP)
        })();
        let _ = remove(name);
        result
    }
}
impl Drop for Mapping {
    fn drop(&mut self) {
        let _ = remove(MAP);
    }
}

fn open_dir_at(parent: &File, name: &CStr) -> io::Result<File> {
    check(unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o755) }).or_else(|e| {
        if e.kind() == io::ErrorKind::AlreadyExists {
            Ok(())
        } else {
            Err(e)
        }
    })?;
    file(unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), DIR_FLAGS) })
}
fn root_owned(folder: &File) -> io::Result<()> {
    check(unsafe { libc::fchown(folder.as_raw_fd(), 0, 0) })?;
    folder.set_permissions(Permissions::from_mode(0o755))
}
fn mount_id(folder: &File) -> io::Result<String> {
    fs::read_to_string(format!("/proc/self/fdinfo/{}", folder.as_raw_fd()))?
        .lines()
        .find_map(|line| line.strip_prefix("mnt_id:").map(|id| id.trim().to_owned()))
        .ok_or_else(|| error("Mount identity unavailable"))
}

/// The staged raw fixture has ASCII validated mount names and a pinned
/// root-owned projects directory. Record the kernel mount ID without
/// opening a not-yet-initialized FUSE root, and reject stacked/changed
/// targets before selective detach. Not an authority against cooperative
/// guest root races; the host tombstone independently denies old keys.
fn fixture_mount_id(projects: i32, name: &str) -> io::Result<u64> {
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(error("Invalid fixture mount target"));
    }
    tracked_mount_id(projects, name, false)
}
/// Linux mountinfo escapes spaces in validated UTF-8 folder names. Never
/// interpret a path from the guest filesystem as a mount authority; match
/// exactly one pinned parent, target, filesystem kind and kernel mount ID.
fn tracked_mount_id(parent: i32, name: &str, common: bool) -> io::Result<u64> {
    let root = if common {
        "/home/ubuntu/common"
    } else {
        "/home/ubuntu/projects"
    };
    if name.is_empty()
        || matches!(name, "." | "..")
        || name
            .chars()
            .any(|c| c < ' ' || c == '\u{7f}' || c == '/' || c == '\\')
        || fs::read_link(format!("/proc/self/fd/{parent}"))? != Path::new(root)
    {
        return Err(error("Invalid tracked mount target"));
    }
    let target = format!("{root}/{}", name.replace(' ', "\\040"));
    let mut info = String::new();
    File::open("/proc/self/mountinfo")?
        .take(4 * 1024 * 1024 + 1)
        .read_to_string(&mut info)?;
    if info.len() > 4 * 1024 * 1024 {
        return Err(error("Fixture mountinfo too large"));
    }
    let mut result = None;
    for line in info.lines() {
        let fields: Vec<_> = line.split_ascii_whitespace().collect();
        if fields.get(4) != Some(&target.as_str()) {
            continue;
        }
        let separator = fields
            .iter()
            .position(|f| *f == "-")
            .ok_or_else(|| error("Invalid fixture mountinfo"))?;
        if result.is_some()
            || separator < 6
            || fields.get(separator + 1) != Some(&"fuse")
            || fields.get(separator + 2) != Some(&"lyra")
        {
            return Err(error("Unexpected fixture mount identity"));
        }
        result = Some(
            fields[0]
                .parse::<u64>()
                .map_err(|_| error("Invalid fixture mount ID"))?,
        );
    }
    result.ok_or_else(|| error("Fixture mount ID unavailable"))
}

struct Mount {
    share: Share,
    fuse: File,
    // Path through the pinned, root-owned project directory. Even if its
    // parent is moved, mount/unmount cannot select a different project.
    path: CString,
    ready: bool,
    detach_attempted: bool,
    tracked: bool,
    ordinary_live: bool,
    mounted_id: Option<u64>,
    projects_fd: i32,
}
impl Mount {
    fn new(projects: &File, share: Share, tracked: bool, ordinary_live: bool) -> io::Result<Self> {
        let name = CString::new(share.name.as_bytes()).map_err(|_| error("Invalid mount name"))?;
        let target = open_dir_at(projects, &name)?;
        if mount_id(&target)? != mount_id(projects)? {
            return Err(error("Unexpected mount target"));
        }
        let fd_path = format!("/proc/self/fd/{}", target.as_raw_fd());
        if fs::read_dir(&fd_path)?.next().is_some() {
            return Err(error("Mount target is not empty"));
        }
        root_owned(&target)?;
        let path = CString::new(format!(
            "/proc/self/fd/{}/{}",
            projects.as_raw_fd(),
            share.name
        ))
        .map_err(|_| error("Invalid mount target"))?;
        let fuse = OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/fuse")?;
        let options = CString::new(format!(
            "fd={},rootmode=40000,user_id=1000,group_id=1000,default_permissions,max_read=131072",
            fuse.as_raw_fd()
        ))
        .unwrap();
        let flags =
            libc::MS_NOSUID | libc::MS_NODEV | if share.writable { 0 } else { libc::MS_RDONLY };
        check(unsafe {
            libc::mount(
                c"lyra".as_ptr(),
                path.as_ptr(),
                c"fuse".as_ptr(),
                flags,
                options.as_ptr().cast(),
            )
        })?;
        let mut mounted = Self {
            share,
            fuse,
            path,
            ready: false,
            detach_attempted: false,
            tracked,
            ordinary_live,
            mounted_id: None,
            projects_fd: projects.as_raw_fd(),
        };
        if tracked {
            mounted.mounted_id = Some(mounted.read_tracked_id()?);
        }
        Ok(mounted)
    }
    /// Retire this exact retained fixture mount through the existing pinned
    /// root-owned directory, then close only its FUSE connection. No
    /// retry or replacement after an uncertain unmount result.
    fn detach(mut self) -> io::Result<()> {
        self.detach_attempted = true;
        if !self.same_tracked_mount() {
            return Err(error("Fixture mount identity changed"));
        }
        check(unsafe { libc::umount2(self.path.as_ptr(), libc::MNT_DETACH) })
    }
    fn read_tracked_id(&self) -> io::Result<u64> {
        if self.ordinary_live {
            tracked_mount_id(self.projects_fd, &self.share.name, self.share.common)
        } else {
            fixture_mount_id(self.projects_fd, &self.share.name)
        }
    }
    fn same_tracked_mount(&self) -> bool {
        self.tracked && self.mounted_id.is_some() && self.read_tracked_id().ok() == self.mounted_id
    }
}
impl Drop for Mount {
    fn drop(&mut self) {
        if !self.detach_attempted && (!self.tracked || self.same_tracked_mount()) {
            unsafe {
                libc::umount2(self.path.as_ptr(), libc::MNT_DETACH);
            }
        }
    }
}

struct Relay {
    mounts: Vec<Mount>,
    // Drop mounts before the directory FD used to address them.
    projects: File,
    common: File,
    port: File,
    frames: Frames,
    mapping: BTreeMap<String, String>,
    username: String,
    catalog: Vec<u8>,
    revocable: Option<manifest::revocation::RevocableManifest>,
    live: Option<manifest::live::LiveManifest>,
}
impl Relay {
    fn new(
        port: File,
        frames: Frames,
        catalog: Vec<u8>,
        initial: manifest::Manifest,
        revocable: Option<manifest::revocation::RevocableManifest>,
        live: Option<manifest::live::LiveManifest>,
    ) -> io::Result<Self> {
        let home = file(unsafe { libc::open(c"/home/ubuntu".as_ptr(), DIR_FLAGS) })?;
        let projects = open_dir_at(&home, c"projects")?;
        if mount_id(&home)? != mount_id(&projects)? {
            return Err(error("Invalid projects mount directory"));
        }
        root_owned(&projects)?;
        let common = open_dir_at(&home, c"common")?;
        if mount_id(&home)? != mount_id(&common)? {
            return Err(error("Invalid common mount directory"));
        }
        root_owned(&common)?;
        let mut state = Self {
            mounts: Vec::new(),
            projects,
            common,
            port,
            frames,
            mapping: BTreeMap::new(),
            username: initial.username,
            catalog,
            revocable,
            live,
        };
        for share in initial.shares {
            state.add(share)?;
        }
        Ok(state)
    }
    fn add(&mut self, share: Share) -> io::Result<()> {
        let ordinary_live = self.live.is_some();
        let tracked = ordinary_live || self.revocable.is_some();
        if self.revocable.is_some() && share.common {
            return Err(error("Common folder unavailable in fixture mode"));
        }
        let root = if share.common {
            &self.common
        } else {
            &self.projects
        };
        self.mounts
            .push(Mount::new(root, share, tracked, ordinary_live)?);
        Ok(())
    }
    fn refresh(&mut self) -> io::Result<bool> {
        let bytes = self.frames.catalog(&mut self.port, true)?;
        if bytes == self.catalog {
            return Ok(false);
        }
        let next = bytes.to_vec();
        if self.revocable.is_some() {
            return self.refresh_revocable(next);
        }
        if self.live.is_some() {
            return self.refresh_live(next);
        }
        let current = manifest::parse(&next)?;
        let known: Vec<_> = self.mounts.iter().map(|m| &m.share).collect();
        let additions = manifest::additions(&known, current, &self.username)?;
        let mut retry = false;
        let mut changed = false;
        for share in additions {
            // Retry failed new worktree mounts without dropping existing
            // working mounts. Do not cache a partially applied catalog.
            if self.add(share).is_ok() {
                changed = true
            } else {
                retry = true
            }
        }
        if !retry {
            self.catalog = next;
        }
        Ok(changed)
    }
    /// Explicit staged marker mode only. Existing additive production
    /// refresh remains exactly above. The host already tombstoned removed
    /// optional keys, and this validated complete catalog removes only the
    /// corresponding retained mount/map. Existing base FUSE FDs stay live.
    fn refresh_revocable(&mut self, next: Vec<u8>) -> io::Result<bool> {
        let state = self
            .revocable
            .as_mut()
            .ok_or_else(|| error("Missing fixture retirement state"))?;
        if self
            .mounts
            .iter()
            .any(|m| !state.desired().contains(&m.share))
        {
            return Err(error("Unexpected fixture mount"));
        }
        let plan = state.prepare(&next)?;
        let mut changed = false;
        let mut map_changed = false;
        for row in plan.retire() {
            if let Some(i) = self.mounts.iter().position(|m| m.share.key == row.key) {
                if self.mounts[i].share != *row {
                    return Err(error("Fixture retirement identity changed"));
                }
                self.mounts.remove(i).detach()?;
                changed = true;
            }
            if let Some(mapped) = self.mapping.get(&row.name) {
                if mapped.as_bytes() != row.key {
                    return Err(error("Fixture retirement map changed"));
                }
                self.mapping.remove(&row.name);
                map_changed = true;
            }
        }
        if map_changed {
            Mapping::publish(&self.mapping)?;
        }
        let desired = plan.desired().to_vec();
        self.revocable
            .as_mut()
            .ok_or_else(|| error("Missing fixture retirement state"))?
            .publish(plan)?;
        // Retry only currently desired new mounts, never a retired key,
        // including a prior transient failure before mount/ACK.
        for share in desired {
            if self.mounts.iter().any(|m| m.share == share) {
                continue;
            }
            // Staged mode fails closed on any uncertain mount effect;
            // production's previous retry behavior remains unchanged.
            self.add(share)?;
            changed = true;
        }
        self.catalog = next;
        Ok(changed)
    }
    /// Reconcile one complete explicitly marked ordinary manifest. The
    /// host has already retired these key permissions; detach only exact
    /// still-mounted identities before publishing any replacements.
    fn refresh_live(&mut self, next: Vec<u8>) -> io::Result<bool> {
        let state = self
            .live
            .as_ref()
            .ok_or_else(|| error("Missing live catalog"))?;
        if self
            .mounts
            .iter()
            .any(|m| !state.desired().contains(&m.share))
        {
            return Err(error("Unexpected live mount"));
        }
        let (retired, updated) = state.prepare(&next)?;
        let mut changed = false;
        let mut map_changed = false;
        let retired_keys:Vec<_>=retired.iter().map(|row|row.key).collect();
        for row in retired {
            if let Some(i) = self.mounts.iter().position(|m| m.share.key == row.key) {
                if self.mounts[i].share != row {
                    return Err(error("Live mount identity changed"));
                }
                self.mounts.remove(i).detach()?;
                changed = true;
            }
            if !row.common {
                if let Some(value) = self.mapping.get(&row.name) {
                    if value.as_bytes() != row.key {
                        return Err(error("Live map identity changed"));
                    }
                    self.mapping.remove(&row.name);
                    map_changed = true;
                }
            }
        }
        if map_changed {
            Mapping::publish(&self.mapping)?;
        }
        for key in retired_keys {marker(&format!("LYRA_SHARE_RETIRED_{}\n",std::str::from_utf8(&key).map_err(|_|error("Invalid retired key"))?))?;}
        for share in updated.desired() {
            if !self.mounts.iter().any(|m| m.share == *share) {
                self.add(share.clone())?;
                changed = true;
            }
        }
        self.live = Some(updated);
        self.catalog = next;
        Ok(changed)
    }
    fn optional_fixture(&self, key: &[u8; 16]) -> bool {
        self.revocable
            .as_ref()
            .is_some_and(|state| state.is_optional(key))
            || self
                .live
                .as_ref()
                .is_some_and(|state| state.can_retire(key))
    }

    fn ready(&mut self, i: usize) -> io::Result<()> {
        let mount = &mut self.mounts[i];
        if mount.ready {
            return Ok(());
        }
        let key = std::str::from_utf8(&mount.share.key).map_err(|_| error("Invalid share key"))?;
        if !mount.share.common {
            self.mapping
                .insert(mount.share.name.clone(), key.to_owned());
        }
        Mapping::publish(&self.mapping)?;
        marker(&format!("LYRA_SHARE_OK_{key}\n"))?;
        mount.ready = true;
        Ok(())
    }
    fn relay(&mut self) -> io::Result<()> {
        let interval = Duration::from_millis(500);
        let mut next = Instant::now() + interval;
        let mut polls = Vec::with_capacity(128);
        let mut rebuild = true;
        while !wire::stopping() {
            if rebuild {
                polls.clear();
                polls.extend(self.mounts.iter().map(|m| libc::pollfd {
                    fd: m.fuse.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                }));
                rebuild = false;
            }
            let timeout =
                (next.saturating_duration_since(Instant::now()).as_millis() + 1).min(500) as i32;
            let result =
                unsafe { libc::poll(polls.as_mut_ptr(), polls.len() as libc::nfds_t, timeout) };
            if result < 0 {
                let e = io::Error::last_os_error();
                if e.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(e);
            }
            let mut optional_fault = None;
            for (i, poll) in polls.iter().enumerate() {
                if wire::stopping() {
                    return Ok(());
                }
                if poll.revents == 0 {
                    continue;
                }
                let optional = self.optional_fixture(&self.mounts[i].share.key);
                let f = &mut self.mounts[i].fuse;
                let size = match f.read(self.frames.packet()) {
                    Ok(n) => n,
                    Err(e) if e.raw_os_error() == Some(libc::ENODEV) => 0,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e),
                };
                if size == 0 {
                    if optional {
                        optional_fault = Some(self.mounts[i].share.key);
                        break;
                    }
                    if self.mounts.len() != 1 || !self.mounts[i].ready {
                        return Err(error("Project mount disconnected"));
                    }
                    return Ok(());
                }
                if size < 40 {
                    return Err(error("Short FUSE request"));
                }
                let op = u32::from_le_bytes(self.frames.packet()[4..8].try_into().unwrap());
                let reply = self
                    .frames
                    .exchange(&mut self.port, self.mounts[i].share.key, size)?;
                if reply.is_empty() {
                    continue;
                }
                let written = match self.mounts[i].fuse.write(reply) {
                    Ok(n) => n,
                    Err(e) if e.kind() == io::ErrorKind::NotFound => continue, // interrupted syscall
                    Err(e) if e.raw_os_error() == Some(libc::ENODEV) && optional => {
                        optional_fault = Some(self.mounts[i].share.key);
                        break;
                    }
                    Err(e) => return Err(e),
                };
                if written != reply.len() {
                    return Err(error("Short FUSE response"));
                }
                if op == 26 {
                    if reply.get(4..8) != Some(&[0; 4]) {
                        // Optional key could retire between mount and INIT.
                        // Only a subsequent exact marked absence certifies
                        // this expected fault, not a generic INIT failure.
                        if optional {
                            optional_fault = Some(self.mounts[i].share.key);
                            break;
                        }
                        return Err(error("FUSE initialization failed"));
                    }
                    self.ready(i)?;
                }
            }
            if optional_fault.is_some() || Instant::now() >= next {
                rebuild = self.refresh()?;
                if optional_fault.is_some_and(|key| self.mounts.iter().any(|m| m.share.key == key))
                {
                    return Err(error(
                        "Optional fixture mount failed before confirmed retirement",
                    ));
                }
                next = Instant::now() + interval;
            }
        }
        Ok(())
    }
}

pub fn run() -> io::Result<()> {
    signals()?;
    remove(MAP)?;
    let _mapping = Mapping;
    for _ in 0..150 {
        if wire::stopping() {
            return Ok(());
        }
        if Path::new(PORT).exists() {
            break;
        }
        thread::sleep(Duration::from_millis(100));
    }
    if !Path::new(PORT).exists() {
        return Ok(());
    }
    account()?;
    let mut port = OpenOptions::new().read(true).write(true).open(PORT)?;
    let mut frames = Frames::new();
    let catalog = frames.catalog(&mut port, false)?.to_vec();
    let (initial, revocable, live) = if let Ok(initial) = manifest::parse(&catalog) {
        (initial, None, None)
    } else if let Ok(initial) = manifest::live::parse_live(&catalog) {
        let live = manifest::live::LiveManifest::new(&catalog)?;
        (initial, None, Some(live))
    } else {
        let initial = manifest::revocation::parse_marked(&catalog)?.manifest;
        let revocable = manifest::revocation::RevocableManifest::new(&catalog)?;
        (initial, Some(revocable), None)
    };
    let _alias = Alias::create(&initial.username)?;
    Relay::new(port, frames, catalog, initial, revocable, live)?.relay()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn alias_cleanup_only_removes_owned_expected_link() {
        let mut pattern = b"/tmp/lyra-alias-test-XXXXXX\0".to_vec();
        assert!(!unsafe { libc::mkdtemp(pattern.as_mut_ptr().cast()) }.is_null());
        let root = Path::new(std::ffi::OsStr::from_bytes(&pattern[..pattern.len() - 1]));
        let result = (|| -> io::Result<()> {
            let alias = root.join("alias");
            symlink(HOME, &alias)?;
            drop(Alias(Some(alias.clone())));
            assert!(!alias.is_symlink());
            symlink(HOME, &alias)?;
            let owned = Alias(Some(alias.clone()));
            remove(&alias)?;
            symlink(root, &alias)?;
            drop(owned);
            assert_eq!(fs::read_link(&alias)?, root);
            Ok(())
        })();
        let _ = fs::remove_dir_all(root);
        result.unwrap();
    }

    #[test]
    fn mount_target_descriptors_never_follow_links() {
        // No real mounts or privilege needed for this fixture.
        let mut pattern = b"/tmp/lyra-relay-test-XXXXXX\0".to_vec();
        assert!(!unsafe { libc::mkdtemp(pattern.as_mut_ptr().cast()) }.is_null());
        let root = Path::new(std::ffi::OsStr::from_bytes(&pattern[..pattern.len() - 1]));
        let result = (|| -> io::Result<()> {
            let path = CString::new(root.as_os_str().as_bytes()).unwrap();
            let parent = file(unsafe { libc::open(path.as_ptr(), DIR_FLAGS) })?;
            let child = open_dir_at(&parent, c"child")?;
            assert_eq!(mount_id(&child)?, mount_id(&parent)?);
            symlink(root, root.join("link"))?;
            assert!(open_dir_at(&parent, c"link").is_err());
            Ok(())
        })();
        let _ = fs::remove_dir_all(root);
        result.unwrap();
    }
}
