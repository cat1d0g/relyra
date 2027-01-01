//! A cleanup fence belongs to one boot session. Holding a lock alone cannot
//! prove that detached host children have gone away after a supervisor crash.
//! Only a changed OS boot identity proves that old processes cannot survive.
use super::{matches_at, openat, private_dir, same, uncertain, SupervisorLock, MARKER};
use crate::error::{Error, Result};
use std::{
    fs::{self, File, Metadata},
    io::{self, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{FileExt, MetadataExt},
    },
    path::Path,
};

const PREFIX: &str = "lyra-runtime-fence-v1";
const MAX_RECORD: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Boot(String);
impl Boot {
    fn parse(raw: &str) -> Option<Self> {
        let bytes = raw.as_bytes();
        if bytes.len() != 36
            || !bytes.iter().enumerate().all(|(i, b)| {
                if [8, 13, 18, 23].contains(&i) {
                    *b == b'-'
                } else {
                    b.is_ascii_hexdigit()
                }
            })
            || bytes.iter().all(|b| matches!(b, b'0' | b'-'))
        {
            return None;
        }
        Some(Self(raw.to_ascii_lowercase()))
    }
    pub(super) fn current() -> Option<Self> {
        #[cfg(target_os = "macos")]
        {
            let mut raw = [0u8; 64];
            let mut len = raw.len();
            // Fixed kernel property; neither shell output nor mutable state
            // or wall-clock time is accepted as evidence of a reboot.
            if unsafe {
                libc::sysctlbyname(
                    c"kern.bootsessionuuid".as_ptr(),
                    raw.as_mut_ptr().cast(),
                    &mut len,
                    std::ptr::null_mut(),
                    0,
                )
            } != 0
                || len != 37
                || raw[36] != 0
            {
                return None;
            }
            Self::parse(std::str::from_utf8(&raw[..36]).ok()?)
        }
        #[cfg(target_os = "linux")]
        {
            let raw = fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
            Self::parse(raw.strip_suffix('\n')?)
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            None
        }
    }
}

fn identity(m: &Metadata) -> (u64, u64) {
    (m.dev(), m.ino())
}
fn record(boot: &Boot, guard: &SupervisorLock, marker: &File) -> io::Result<Vec<u8>> {
    let (a, b) = identity(&guard.dir.metadata()?);
    let (c, d) = identity(&guard.lock.metadata()?);
    let (e, f) = identity(&marker.metadata()?);
    Ok(format!("{PREFIX}:{}:{a}:{b}:{c}:{d}:{e}:{f}\n", boot.0).into_bytes())
}

pub(super) fn read(guard: &SupervisorLock, marker: &File) -> io::Result<Option<Boot>> {
    guard.revalidate()?;
    if !matches_at(&guard.dir, MARKER, marker)? {
        return Err(uncertain());
    }
    let before = marker.metadata()?;
    let len = usize::try_from(before.len()).map_err(|_| uncertain())?;
    if len > MAX_RECORD {
        return Err(uncertain());
    }
    let mut raw = vec![0; len];
    marker.read_exact_at(&mut raw, 0)?;
    let after = marker.metadata()?;
    if !same(&before, &after)
        || after.len() != before.len()
        || after.mtime() != before.mtime()
        || after.mtime_nsec() != before.mtime_nsec()
        || !matches_at(&guard.dir, MARKER, marker)?
    {
        return Err(uncertain());
    }
    if raw.is_empty() {
        return Ok(None);
    }
    let text = std::str::from_utf8(&raw).map_err(|_| uncertain())?;
    let id = text
        .strip_prefix(PREFIX)
        .and_then(|v| v.strip_prefix(':'))
        .and_then(|v| v.split(':').next())
        .and_then(Boot::parse)
        .ok_or_else(uncertain)?;
    if record(&id, guard, marker)? != raw {
        return Err(uncertain());
    }
    Ok(Some(id))
}

pub(super) fn write(guard: &SupervisorLock, marker: &File, boot: &Boot) -> io::Result<()> {
    // Never overwrite a nonempty or changed record. A failed/partial write
    // is an invalid fence and remains closed, not a recovery permission.
    if read(guard, marker)?.is_some() {
        return Err(uncertain());
    }
    let mut handle = marker;
    handle.write_all(&record(boot, guard, marker)?)?;
    marker.sync_all()?;
    guard.dir.sync_all()?;
    if read(guard, marker)?.as_ref() != Some(boot) {
        return Err(uncertain());
    }
    Ok(())
}

// State may have another native owner even when the supervisor lock is free.
// Keep the same independently validated writer lock during cleanup.
pub(super) fn owner_lock(guard: &SupervisorLock) -> io::Result<File> {
    let name = c".owner-state.lock";
    let f = openat(&guard.dir, name, libc::O_RDWR | libc::O_NONBLOCK)?;
    if !matches_at(&guard.dir, name, &f)? {
        return Err(uncertain());
    }
    super::rc(unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) })?;
    if !matches_at(&guard.dir, name, &f)? {
        return Err(uncertain());
    }
    Ok(f)
}

fn run_name(name: &str) -> bool {
    name.strip_prefix("run-").is_some_and(|s| {
        s.len() == 32
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}
fn validate_tree(path: &Path, device: u64) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    // Only private regular files and directories on this same filesystem.
    // No symlink traversal, mount crossings, hard-linked files or special nodes.
    if meta.dev() != device || meta.uid() != unsafe { libc::getuid() } || meta.mode() & 0o077 != 0 {
        return Err(uncertain());
    }
    if meta.is_dir() {
        for entry in fs::read_dir(path)? {
            validate_tree(&entry?.path(), device)?;
        }
    } else if !meta.is_file() || meta.nlink() != 1 {
        return Err(uncertain());
    }
    Ok(())
}
fn cleanup_snapshots(guard: &SupervisorLock) -> io::Result<()> {
    let path = guard.path.join("host-runtime");
    let parent = match openat(
        &guard.dir,
        c"host-runtime",
        libc::O_RDONLY | libc::O_DIRECTORY,
    ) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let meta = parent.metadata()?;
    if !private_dir(&meta)
        || meta.dev() != guard.dir.metadata()?.dev()
        || path.canonicalize()? != path
        || !same(&meta, &fs::symlink_metadata(&path)?)
    {
        return Err(uncertain());
    }
    let mut runs = Vec::new();
    for entry in fs::read_dir(&path)? {
        let entry = entry?;
        let name = entry.file_name();
        let current = entry.path();
        let m = fs::symlink_metadata(&current)?;
        if !name.to_str().is_some_and(run_name)
            || !private_dir(&m)
            || current.canonicalize()? != current
        {
            return Err(uncertain());
        }
        validate_tree(&current, meta.dev())?;
        runs.push((current, m));
    }
    // Preflight every run before any deletion. Recheck exact private directory
    // identities and the tree immediately before removal.
    for (run, m) in runs {
        guard.revalidate()?;
        if !same(&meta, &fs::symlink_metadata(&path)?) || !same(&m, &fs::symlink_metadata(&run)?) {
            return Err(uncertain());
        }
        validate_tree(&run, meta.dev())?;
        fs::remove_dir_all(run)?;
        parent.sync_all()?;
    }
    if fs::read_dir(path)?.next().is_some() {
        return Err(uncertain());
    }
    Ok(())
}

const REBOOT: Error = Error::State("Runtime recovery requires a host restart; the previous execution may still have live processes");
const INVALID: Error =
    Error::State("Runtime recovery cannot be verified; the cleanup fence was retained");
pub(super) fn recover(guard: &mut SupervisorLock, current: Option<&Boot>) -> Result<()> {
    let current = current.ok_or(INVALID)?;
    let owner = owner_lock(guard).map_err(|_| INVALID)?;
    let marker =
        openat(&guard.dir, MARKER, libc::O_RDWR | libc::O_NONBLOCK).map_err(|_| INVALID)?;
    match read(guard, &marker).map_err(|_| INVALID)? {
        None => {
            // Old empty v3 fence has no boot evidence. Register today's boot
            // but DO NOT clear it: only a later boot can prove safe recovery.
            write(guard, &marker, current).map_err(|_| INVALID)?;
            Err(REBOOT)
        }
        Some(previous) if previous == *current => Err(REBOOT),
        Some(previous) => {
            // Never replay PIDs, kill guessed processes or touch guest disks.
            // A new boot is sufficient to retire stale private runtime copies.
            cleanup_snapshots(guard).map_err(|_| INVALID)?;
            if !matches_at(&guard.dir, c".owner-state.lock", &owner).map_err(|_| INVALID)?
                || read(guard, &marker).map_err(|_| INVALID)?.as_ref() != Some(&previous)
            {
                return Err(INVALID);
            }
            guard.marker = Some(marker);
            guard.clear().map_err(|_| INVALID)?;
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests;
