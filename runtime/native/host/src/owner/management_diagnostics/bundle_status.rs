//! Existing local cached Paseo package readiness metadata, not installation
//! authorization. Never read or extract the archive body, no network/cache
//! repair and no account data. Exact private descriptors and fixed leaves.
use crate::{state::StateRoot, strict_json};
use std::{
    ffi::CStr,
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
};
const VERSION: &str = "0.22.3";
const META_LIMIT: u64 = 64 * 1024;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Architecture {
    Arm64,
    Amd64,
}
impl Architecture {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "arm64" => Some(Self::Arm64),
            "amd64" => Some(Self::Amd64),
            _ => None,
        }
    }
    fn names(self) -> (&'static str, &'static CStr, &'static CStr) {
        match self {
            Self::Arm64 => (
                "arm64",
                c"paseo-0.22.3-arm64.tar.gz",
                c"paseo-0.22.3-arm64.tar.json",
            ),
            Self::Amd64 => (
                "amd64",
                c"paseo-0.22.3-amd64.tar.gz",
                c"paseo-0.22.3-amd64.tar.json",
            ),
        }
    }
}
fn bad() -> io::Error {
    io::Error::other("Invalid local package readiness metadata")
}
fn private(m: &Metadata, dir: bool) -> bool {
    m.uid() == unsafe { libc::geteuid() }
        && m.mode() & 0o077 == 0
        && if dir {
            m.is_dir()
        } else {
            m.is_file() && m.nlink() == 1
        }
}
fn open(parent: &File, leaf: &CStr, dir: bool) -> io::Result<File> {
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            leaf.as_ptr(),
            libc::O_RDONLY
                | libc::O_NOFOLLOW
                | libc::O_CLOEXEC
                | if dir {
                    libc::O_DIRECTORY
                } else {
                    libc::O_NONBLOCK
                },
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let f = unsafe { File::from_raw_fd(fd) };
    if !private(&f.metadata()?, dir) {
        return Err(bad());
    }
    Ok(f)
}
fn id(m: &Metadata) -> (u64, u64) {
    (m.dev(), m.ino())
}
fn same(a: &Metadata, b: &Metadata) -> bool {
    id(a) == id(b)
        && a.len() == b.len()
        && a.mode() == b.mode()
        && (a.mtime(), a.mtime_nsec(), a.ctime(), a.ctime_nsec())
            == (b.mtime(), b.mtime_nsec(), b.ctime(), b.ctime_nsec())
        && private(b, false)
}
fn inspect(state: &StateRoot, arch: Architecture) -> Option<()> {
    state.verify().ok()?;
    let root = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(state.path())
        .ok()?;
    let m = root.metadata().ok()?;
    if !private(&m, true) || id(&m) != id(&fs::symlink_metadata(state.path()).ok()?) {
        return None;
    }
    let cache = open(&root, c"cache", true).ok()?;
    let paseo = open(&cache, c"paseo", true).ok()?;
    let (a, bundle, desc) = arch.names();
    let archive = open(&paseo, bundle, false).ok()?;
    let mut meta = open(&paseo, desc, false).ok()?;
    let archive_stamp = archive.metadata().ok()?;
    let meta_stamp = meta.metadata().ok()?;
    if archive_stamp.len() == 0
        || archive_stamp.len() >= 1024 * 1024 * 1024
        || meta_stamp.len() > META_LIMIT
    {
        return None;
    }
    let mut raw = Vec::new();
    Read::by_ref(&mut meta)
        .take(META_LIMIT + 1)
        .read_to_end(&mut raw)
        .ok()?;
    if raw.len() as u64 != meta_stamp.len() || !same(&meta_stamp, &meta.metadata().ok()?) {
        return None;
    }
    let v = strict_json::parse(&raw).ok()?;
    if v["version"] != VERSION || v["arch"] != a || v["size"].as_u64() != Some(archive_stamp.len())
    {
        return None;
    }
    let live_cache = open(&root, c"cache", true).ok()?;
    let live_paseo = open(&live_cache, c"paseo", true).ok()?;
    if id(&cache.metadata().ok()?) != id(&live_cache.metadata().ok()?)
        || id(&paseo.metadata().ok()?) != id(&live_paseo.metadata().ok()?)
        || !same(
            &archive_stamp,
            &open(&live_paseo, bundle, false).ok()?.metadata().ok()?,
        )
        || !same(
            &meta_stamp,
            &open(&live_paseo, desc, false).ok()?.metadata().ok()?,
        )
    {
        return None;
    }
    state.verify().ok()?;
    if id(&m) != id(&fs::symlink_metadata(state.path()).ok()?) {
        return None;
    }
    Some(())
}
pub(crate) fn ready(state: &StateRoot, arch: Architecture) -> bool {
    inspect(state, arch).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        os::unix::fs::{symlink, DirBuilderExt, PermissionsExt},
        path::PathBuf,
    };
    #[test]
    fn exact_private_package_metadata_only_no_archive_read() {
        let mut nonce = [0u8; 16];
        getrandom::getrandom(&mut nonce).unwrap();
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("lyra-status-cache-{}", crate::hex(&nonce)));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        struct Clean(PathBuf);
        impl Drop for Clean {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _clean = Clean(root.clone());
        let data = root.join("state");
        let home = root.join("home");
        let source = root.join("source");
        for p in [&data, &home, &source] {
            fs::DirBuilder::new().mode(0o700).create(p).unwrap();
        }
        let state = StateRoot::open(&data, &source, &home).unwrap();
        let cache = data.join("cache");
        fs::DirBuilder::new().mode(0o700).create(&cache).unwrap();
        let paseo = cache.join("paseo");
        fs::DirBuilder::new().mode(0o700).create(&paseo).unwrap();
        let arch = Architecture::parse("arm64").unwrap();
        assert!(Architecture::parse("../../x").is_none());
        assert!(!ready(&state, arch));
        let bundle = paseo.join("paseo-0.22.3-arm64.tar.gz");
        let meta = paseo.join("paseo-0.22.3-arm64.tar.json");
        let write = |p: &std::path::Path, b: &[u8]| {
            fs::write(p, b).unwrap();
            fs::set_permissions(p, fs::Permissions::from_mode(0o600)).unwrap();
        };
        write(&bundle, b"not archive; metadata readiness only");
        let size = fs::metadata(&bundle).unwrap().len();
        let raw =
            serde_json::json!({"version":VERSION,"arch":"arm64","size":size,"sha256":"not-read"})
                .to_string();
        write(&meta, raw.as_bytes());
        assert!(ready(&state, arch));
        assert!(!ready(&state, Architecture::Amd64));
        write(
            &meta,
            b"{\"version\":\"0.22.3\",\"arch\":\"arm64\",\"size\":1}",
        );
        assert!(!ready(&state, arch));
        write(&meta, raw.as_bytes());
        fs::set_permissions(&bundle, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!ready(&state, arch));
        fs::set_permissions(&bundle, fs::Permissions::from_mode(0o600)).unwrap();
        let hard = paseo.join("other");
        fs::hard_link(&bundle, &hard).unwrap();
        assert!(!ready(&state, arch));
        fs::remove_file(hard).unwrap();
        fs::rename(&meta, paseo.join("desc")).unwrap();
        symlink(paseo.join("desc"), &meta).unwrap();
        assert!(!ready(&state, arch));
    }
}

#[path = "pinned_archive.rs"]
pub(crate) mod pinned_archive;
