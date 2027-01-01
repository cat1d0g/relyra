//! Ordinary local, read-only exact registry snapshots. The owner-admitted
//! three private directories and the existing shared/nonblocking skills
//! directory flock are the only authority; no creation or writer.
use super::{
    unavailable, RegistrySnapshot, RootGuard, SkillMountSpec, SkillRegistrySource, SkillView,
    MAX_REGISTRY, SKILL_NAME,
};
use crate::{file_service_mutation::FileVersion, skill_registry_schema};
use std::{
    ffi::CStr,
    fs::File,
    io::{self, Read},
    mem::MaybeUninit,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::MetadataExt,
    },
    sync::Arc,
};
const DIR: i32 = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_DIRECTORY | libc::O_CLOEXEC;
const READ: i32 = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;

fn owned(fd: i32) -> io::Result<File> {
    if fd < 0 {
        Err(unavailable())
    } else {
        Ok(unsafe { File::from_raw_fd(fd) })
    }
}
fn open_at(parent: &File, name: &CStr, flags: i32) -> io::Result<File> {
    owned(unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags) })
}
fn private_dir(file: &File, identity: (u64, u64)) -> io::Result<()> {
    let m = file.metadata()?;
    if m.is_dir()
        && m.uid() == unsafe { libc::getuid() }
        && m.mode() & 0o077 == 0
        && (m.dev(), m.ino()) == identity
    {
        Ok(())
    } else {
        Err(unavailable())
    }
}
#[allow(clippy::unnecessary_cast)] // Darwin/Linux st_* widths.
fn registry_stat(dir: &File) -> io::Result<Option<FileVersion>> {
    let mut st = MaybeUninit::<libc::stat>::uninit();
    let rc = unsafe {
        libc::fstatat(
            dir.as_raw_fd(),
            c"registry.json".as_ptr(),
            st.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if rc < 0 {
        return if io::Error::last_os_error().kind() == io::ErrorKind::NotFound {
            Ok(None)
        } else {
            Err(unavailable())
        };
    }
    let st = unsafe { st.assume_init() };
    if st.st_uid != unsafe { libc::getuid() }
        || st.st_mode as u32 & 0o170000 != 0o100000
        || st.st_mode as u32 & 0o077 != 0
        || st.st_nlink != 1
        || st.st_size < 0
        || st.st_size as u64 > MAX_REGISTRY as u64
    {
        return Err(unavailable());
    }
    Ok(Some(FileVersion {
        dev: st.st_dev as u64,
        ino: st.st_ino as u64,
        length: st.st_size as u64,
        mtime: st.st_mtime as i64,
        mtime_ns: st.st_mtime_nsec as i64,
        ctime: st.st_ctime as i64,
        ctime_ns: st.st_ctime_nsec as i64,
        mode: st.st_mode as u32 & 0o7777,
    }))
}
fn file_version(file: &File) -> io::Result<FileVersion> {
    let m = file.metadata()?;
    if m.uid() != unsafe { libc::getuid() }
        || m.mode() & 0o077 != 0
        || m.len() > MAX_REGISTRY as u64
    {
        return Err(unavailable());
    }
    FileVersion::from_metadata(&m).ok_or_else(unavailable)
}
pub(crate) struct NativeRegistrySource {
    state: RootGuard,
    skills: RootGuard,
    bundle: RootGuard,
    cache: Option<Arc<RegistrySnapshot>>,
}
impl NativeRegistrySource {
    pub(crate) fn new(spec: &SkillMountSpec) -> io::Result<Self> {
        if unsafe { libc::getuid() != libc::geteuid() } {
            return Err(unavailable());
        }
        let skills = spec.state_root.join("skills");
        let bundle = skills.join(SKILL_NAME);
        Ok(Self {
            state: RootGuard {
                root: spec.state_root.clone(),
                identity: spec.state_identity,
            },
            skills: RootGuard {
                root: skills,
                identity: spec.skills_identity,
            },
            bundle: RootGuard {
                root: bundle,
                identity: spec.bundle_identity,
            },
            cache: None,
        })
    }
    fn pins_live(&self, root: &File, dir: &File, bundle: &File) -> io::Result<()> {
        // Both captured descriptors and exact private named paths must
        // still designate the same three roots, not a redirected name.
        private_dir(root, self.state.identity)?;
        private_dir(dir, self.skills.identity)?;
        private_dir(bundle, self.bundle.identity)?;
        SkillView::private(&self.state)?;
        SkillView::private(&self.skills)?;
        SkillView::private(&self.bundle)?;
        let named_dir = open_at(root, c"skills", DIR)?;
        private_dir(&named_dir, self.skills.identity)?;
        let named_bundle = open_at(dir, c".lyra-skills", DIR)?;
        private_dir(&named_bundle, self.bundle.identity)
    }
    fn checked_snapshot(&mut self) -> io::Result<Arc<RegistrySnapshot>> {
        let root = SkillView::private(&self.state)?;
        let dir = open_at(&root, c"skills", DIR)?;
        private_dir(&dir, self.skills.identity)?;
        // Drop of this exact independently opened descriptor releases the
        // cooperative flock. It remains held through final identity check.
        if unsafe { libc::flock(dir.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) } < 0 {
            return Err(unavailable());
        }
        let bundle = open_at(&dir, c".lyra-skills", DIR)?;
        self.pins_live(&root, &dir, &bundle)?;
        let version = registry_stat(&dir)?;
        let receipt = if let Some(cached) = self
            .cache
            .as_ref()
            .filter(|v| v.matches_version(self.skills.identity, version))
        {
            Arc::clone(cached)
        } else {
            let raw = if let Some(expected) = version {
                let fd = open_at(&dir, c"registry.json", READ)?;
                if file_version(&fd)? != expected {
                    return Err(unavailable());
                }
                let mut raw = Vec::new();
                (&fd).take(MAX_REGISTRY as u64 + 1).read_to_end(&mut raw)?;
                if raw.len() as u64 != expected.length
                    || file_version(&fd)? != expected
                    || registry_stat(&dir)? != version
                {
                    return Err(unavailable());
                }
                Some(raw)
            } else {
                None
            };
            let ids = skill_registry_schema::enabled_ids(raw.as_deref())?;
            Arc::new(RegistrySnapshot::from_validated(
                self.skills.identity,
                version,
                raw,
                ids,
            )?)
        };
        if registry_stat(&dir)? != version {
            return Err(unavailable());
        }
        self.pins_live(&root, &dir, &bundle)?;
        self.cache = Some(receipt.clone());
        Ok(receipt)
    }
}
impl SkillRegistrySource for NativeRegistrySource {
    fn snapshot(&mut self) -> io::Result<Arc<RegistrySnapshot>> {
        let result = self.checked_snapshot();
        if result.is_err() {
            self.cache = None;
        }
        result.map_err(|_| unavailable())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        io::Write,
        os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
        path::{Path, PathBuf},
        sync::atomic::{AtomicU64, Ordering},
    };
    static NEXT: AtomicU64 = AtomicU64::new(0);
    struct Fixture {
        root: PathBuf,
    }
    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "lyra-native-receipt-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fn dir(p: &Path) {
                fs::DirBuilder::new().mode(0o700).create(p).unwrap()
            }
            dir(&root);
            let root = root.canonicalize().unwrap();
            dir(&root.join("skills"));
            dir(&root.join("skills/.lyra-skills"));
            Self { root }
        }
        fn spec(&self) -> SkillMountSpec {
            fn id(p: &Path) -> (u64, u64) {
                let m = p.metadata().unwrap();
                (m.dev(), m.ino())
            }
            SkillMountSpec {
                state_root: self.root.clone(),
                state_identity: id(&self.root),
                skills_identity: id(&self.root.join("skills")),
                bundle_identity: id(&self.root.join("skills/.lyra-skills")),
            }
        }
        fn registry(&self) -> PathBuf {
            self.root.join("skills/registry.json")
        }
        fn write(&self, raw: &[u8]) {
            let pending = self.root.join("skills/.synthetic-next");
            let mut f = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&pending)
                .unwrap();
            f.write_all(raw).unwrap();
            drop(f);
            fs::rename(pending, self.registry()).unwrap()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
    const ENABLED:&[u8]=br#"{"version":1,"revision":0,"skills":{"visible":{"id":"visible","name":"Fixture","description":"Private synthetic fixture","providers":[],"enabled":true,"bundle":{"main":"SKILL.md","bytes":12,"files":1}}}}"#;
    #[test]
    fn exact_current_snapshots_cache_and_cooperative_lock() {
        let f = Fixture::new();
        let mut src = NativeRegistrySource::new(&f.spec()).unwrap();
        assert!(!src.snapshot().unwrap().enabled("visible"));
        assert!(!f.registry().exists());
        f.write(ENABLED);
        let receipt = src.snapshot().unwrap();
        assert!(receipt.enabled("visible"));
        assert!(Arc::ptr_eq(&receipt, &src.snapshot().unwrap()));
        let lock = File::open(f.root.join("skills")).unwrap();
        assert_eq!(
            unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
            0
        );
        assert!(src.snapshot().is_err());
        assert!(src.cache.is_none());
        drop(lock);
        let new = serde_json::from_slice::<serde_json::Value>(ENABLED).unwrap();
        let mut next = new;
        next["revision"] = 1.into();
        next["skills"]["visible"]["enabled"] = false.into();
        f.write(&serde_json::to_vec(&next).unwrap());
        assert!(!src.snapshot().unwrap().enabled("visible"));
        f.write(ENABLED);
        assert!(src.snapshot().unwrap().enabled("visible"));
        f.write(b"{");
        assert!(src.snapshot().is_err());
        assert!(src.cache.is_none());
        f.write(ENABLED);
        assert!(src.snapshot().unwrap().enabled("visible"));
        let registry = f.registry();
        let alias = registry.with_file_name("alias");
        fs::hard_link(&registry, &alias).unwrap();
        assert!(src.snapshot().is_err());
        fs::remove_file(alias).unwrap();
        fs::set_permissions(&registry, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(src.snapshot().is_err());
        fs::set_permissions(&registry, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(src.snapshot().unwrap().enabled("visible"));
        let bundle = f.root.join("skills/.lyra-skills");
        fs::rename(&bundle, bundle.with_file_name("old-bundle")).unwrap();
        fs::DirBuilder::new().mode(0o700).create(&bundle).unwrap();
        assert!(src.snapshot().is_err());
        assert!(src.cache.is_none());
    }
    #[test]
    fn noncanonical_writer_ineligible_registry_never_admits() {
        let f = Fixture::new();
        let mut src = NativeRegistrySource::new(&f.spec()).unwrap();
        let ok = std::str::from_utf8(ENABLED).unwrap();
        for raw in [
            ok.replace("\"revision\":0", "\"revision\":-0"),
            ok.replace("\"Fixture\"", "\"\\ud800\""),
        ] {
            f.write(raw.as_bytes());
            assert!(src.snapshot().is_err());
            assert!(src.cache.is_none());
        }
        f.write(ENABLED);
        assert!(src.snapshot().unwrap().enabled("visible"));
    }
}
