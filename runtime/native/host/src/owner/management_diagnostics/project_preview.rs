//! Bounded read-only preview admission for the native owner.
//! A cached exact authoritative session, not a request path, authorizes ordinary preview. The same lease and identity checks apply to Local and fixtures.
use super::super::vm_store::{Share, VmStore};
use crate::{
    error::{Error, Result},
    projects::{controller::Session, Index},
    qmp_registry::DirectSupervisor,
    state::StateRoot,
};
use lyra_runtime_core::project_preview::{self, PreviewConfig};
use serde_json::{json, Value};
use std::{
    ffi::OsStr,
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

// Single nonblocking scan admission per native owner; same guard remains
// held by the one consumed PreparedPreview until its scan/result drops.
#[derive(Default)]
pub(crate) struct PreviewGate(Arc<AtomicBool>);
struct PreviewLease(Arc<AtomicBool>);
impl PreviewGate {
    fn admit(&self) -> Result<PreviewLease> {
        self.0
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| Error::Project("Project preview is already running"))?;
        Ok(PreviewLease(self.0.clone()))
    }
}
impl Drop for PreviewLease {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}
struct OrdinaryScope {
    store: VmStore,
    session: Session,
    supervisor: Arc<DirectSupervisor>,
}
pub(crate) struct PreparedPreview {
    _lease: PreviewLease,
    state: Arc<StateRoot>,
    index_receipt: Option<Vec<u8>>,
    share: Share,
    scratch: PathBuf,
    home: PathBuf,
    flags: u8,
    scratch_identity: (u64, u64),
    ordinary: Option<OrdinaryScope>,
}
fn stale() -> Error {
    Error::Project("Project preview authorization changed")
}
impl PreparedPreview {
    // Integration must obtain this under the same owner auth/admission, then
    // release that mutex before the read-only scan. StateRoot stays owned by
    // the same Arc; exact project/index/root are checked before/after scan.
    pub(crate) fn capture(
        store: &VmStore,
        guard: &DirectSupervisor,
        key: &str,
        filters: &Value,
        gate: &PreviewGate,
    ) -> Result<Self> {
        guard.verify(&store.state)?;
        Self::checked(store, key, filters, gate)
    }
    pub(crate) fn capture_ordinary(
        store: &VmStore,
        guard: Arc<DirectSupervisor>,
        session: &Session,
        key: &str,
        filters: &Value,
        gate: &PreviewGate,
    ) -> Result<Self> {
        guard.verify(&store.state)?;
        Self::prepare(
            store,
            key,
            filters,
            gate,
            Some(OrdinaryScope {
                store: store.clone(),
                session: session.clone(),
                supervisor: guard,
            }),
        )
    }
    fn checked(store: &VmStore, key: &str, filters: &Value, gate: &PreviewGate) -> Result<Self> {
        Self::prepare(store, key, filters, gate, None)
    }
    fn prepare(
        store: &VmStore,
        key: &str,
        filters: &Value,
        gate: &PreviewGate,
        ordinary: Option<OrdinaryScope>,
    ) -> Result<Self> {
        let lease = gate.admit()?;
        let state = store.state.clone();
        // The parent of a persistent Local root need not be private.
        // Use the supervisor-pinned root itself for core's private
        // mkdtemp scratch. Never derive this path from the request.
        let scratch = if ordinary
            .as_ref()
            .is_some_and(|scope| scope.supervisor.is_local_owner())
        {
            state.path()
        } else {
            state.path().parent().ok_or_else(stale)?
        }
        .to_owned();
        let m = fs::symlink_metadata(&scratch)?;
        if !m.is_dir()
            || m.uid() != unsafe { libc::geteuid() }
            || m.mode() & 0o077 != 0
            || scratch.canonicalize()? != scratch
        {
            return Err(stale());
        }
        let index_receipt = state.read("projects.json")?;
        let request = json!([{"key":key,"mode":"read-only","filters":filters}]);
        let mut shares = match &ordinary {
            Some(scope) => store.approve_session_shares(&scope.session, &request)?,
            None => store.approve_shares(&request)?,
        };
        let share = shares.pop().ok_or_else(stale)?;
        if !shares.is_empty()
            || (ordinary.is_none() && share.path != scratch.join("project"))
            || share.mode != "read-only"
        {
            return Err(stale());
        }
        let validated = share.public()["filters"].clone();
        let flags = ["gitignore", "lyraignore", "private"]
            .iter()
            .enumerate()
            .try_fold(0u8, |bits, (i, name)| {
                let b = validated[*name].as_bool().ok_or(Error::Invalid)?;
                Ok::<_, Error>(bits | ((b as u8) << i))
            })?;
        let result = Self {
            _lease: lease,
            state,
            index_receipt,
            share,
            scratch,
            home: store.home().to_owned(),
            flags,
            scratch_identity: (m.dev(), m.ino()),
            ordinary,
        };
        result.verify()?;
        Ok(result)
    }
    fn verify(&self) -> Result<()> {
        self.state.verify()?;
        let m = fs::symlink_metadata(&self.scratch)?;
        if !m.is_dir()
            || m.uid() != unsafe { libc::geteuid() }
            || m.mode() & 0o077 != 0
            || (m.dev(), m.ino()) != self.scratch_identity
            || self.scratch.canonicalize()? != self.scratch
            || self.state.read("projects.json")? != self.index_receipt
        {
            return Err(stale());
        }
        if let Some(scope) = &self.ordinary {
            scope.supervisor.verify(&self.state)?;
            scope
                .store
                .recheck_session_shares(&scope.session, std::slice::from_ref(&self.share))
                .map_err(|_| stale())?;
            scope.supervisor.verify(&self.state)?;
            return Ok(());
        }
        let index = Index::load(&self.state, &self.home)?;
        let p = index
            .projects
            .iter()
            .find(|p| p.key == self.share.key)
            .ok_or_else(stale)?;
        let path = &self.share.path;
        let meta = fs::symlink_metadata(path)?;
        if p.root != path.to_str().ok_or_else(stale)?
            || p.identity != self.share.identity
            || !meta.is_dir()
            || [meta.dev(), meta.ino()] != self.share.identity
            || path.canonicalize()? != *path
        {
            return Err(stale());
        }
        if self.state.read("projects.json")? != self.index_receipt {
            return Err(stale());
        }
        Ok(())
    }
    pub(crate) fn scan(self) -> Result<Vec<u8>> {
        self.verify()?;
        // Fixed locally installed Git, never an executable or PATH from a
        // request. The prior native Git check engine is unchanged.
        let cli = Path::new("/Library/Developer/CommandLineTools/usr/bin/git");
        let git = if cli.is_file() {
            cli
        } else {
            Path::new("/usr/bin/git")
        };
        let result = project_preview::scan(PreviewConfig {
            root: &self.share.path,
            identity: (self.share.identity[0], self.share.identity[1]),
            home: &self.home,
            rule_temp: &self.scratch,
            git: git.as_os_str(),
            command_path: OsStr::new("/usr/bin:/bin"),
            flags: self.flags,
        })?;
        let json = result.json()?;
        self.verify()?;
        result.check_deadline()?;
        Ok(json)
    }
}
// Standard supervised Runtime only: the same underlying read-only scanner,
// with the ordinary state worker's project session and inherited launcher
// proof. No VmPool, fixture/local owner, extra listener or secondary state.
use crate::{
    desktop_authority::OwnerPermit,
    projects::controller::{self, Cache, OwnerCache, PreviewProject},
    qmp_registry::RuntimeGuard,
};
use std::{ffi::OsString, sync::Mutex};

pub(crate) struct RuntimeProjects {
    root: Arc<StateRoot>,
    home: PathBuf,
    scan_home: PathBuf,
    index: Arc<Mutex<OwnerCache>>,
    project_write: Arc<Mutex<()>>,
    supervisor: Arc<RuntimeGuard>,
    gate: PreviewGate,
    path: OsString,
    git: OsString,
}

pub(crate) enum ProjectMutation {
    Legacy(String),
    NamedHome,
    Direct(Value),
}

pub(crate) enum RuntimeAdmission {
    Legacy(RuntimePreviewLease, String),
    Native(Box<PreparedRuntimePreview>),
}

// A legacy adapter request must retain this guard through its reply, even
// if the client disconnects. That prevents two simultaneous preview scans
// during a subsequent explicit project index reload/codec transition.
pub(crate) struct RuntimePreviewLease {
    _lease: PreviewLease,
}

pub(crate) struct PreparedRuntimePreview {
    _lease: RuntimePreviewLease,
    runtime: Arc<RuntimeProjects>,
    session: Session,
    project: PreviewProject,
    flags: u8,
}

pub(crate) enum RuntimePreviewError {
    Owner(Error),
    Scan(std::io::Error),
}
impl From<Error> for RuntimePreviewError {
    fn from(error: Error) -> Self {
        Self::Owner(error)
    }
}
impl From<std::io::Error> for RuntimePreviewError {
    fn from(error: std::io::Error) -> Self {
        Self::Scan(error)
    }
}
impl RuntimePreviewError {
    pub(crate) fn reply(&self) -> (u16, String) {
        match self {
            Self::Owner(error) => (
                error.http_status(),
                match error {
                    Error::State(_) => "Проверьте формат и права файла настроек",
                    other => other.message(),
                }
                .to_owned(),
            ),
            // Preserve the existing NativePreview FFI error representation
            // (errno + the underlying bounded scanner's message).
            Self::Scan(error) => (
                409,
                format!(
                    "Предпросмотр недоступен. [Errno {}] {}",
                    error.raw_os_error().unwrap_or(libc::EIO),
                    error
                ),
            ),
        }
    }
}
impl RuntimeProjects {
    pub(crate) fn new(
        root: Arc<StateRoot>,
        home: PathBuf,
        index: Arc<Mutex<OwnerCache>>,
        project_write: Arc<Mutex<()>>,
        supervisor: RuntimeGuard,
    ) -> Result<Self> {
        root.verify()?;
        supervisor.verify(&root)?;
        let cli = c"/Library/Developer/CommandLineTools/usr/bin/git";
        let git = if cfg!(target_os = "macos")
            && unsafe { libc::access(cli.as_ptr(), libc::X_OK) } == 0
        {
            OsString::from(cli.to_str().map_err(|_| Error::Invalid)?)
        } else {
            OsString::from("git")
        };
        Ok(Self {
            root,
            scan_home: home.canonicalize()?,
            home,
            index,
            project_write,
            supervisor: Arc::new(supervisor),
            gate: PreviewGate::default(),
            path: std::env::var_os("PATH").unwrap_or_else(|| OsString::from("/bin:/usr/bin")),
            git,
        })
    }
    fn verify(&self) -> Result<()> {
        self.root.verify()?;
        self.supervisor.verify(&self.root)
    }
    /// Authenticated standard Runtime catalog mutation, same owner index and
    /// writer gate as saved VM/worktree reference publication. Named-user
    /// tilde syntax is preselected for the historical Python path resolver.
    pub(crate) fn mutation(&self, data: Value, _permit: OwnerPermit) -> Result<ProjectMutation> {
        use crate::{owner::workspace::Request, projects::controller::DirectChange};
        let request = Request::parse(data)?;
        let change = match &request {
            Request::Add(path)
                if path.starts_with('~') && path != "~" && !path.starts_with("~/") =>
            {
                return Ok(ProjectMutation::NamedHome)
            }
            Request::Add(path) => DirectChange::Add {
                path,
                protected: self.root.path(),
            },
            Request::Remove(key) => DirectChange::Remove { key },
            Request::Share { key, shared } => DirectChange::Shared {
                key,
                shared: *shared,
            },
            _ => return Err(Error::Invalid),
        };
        self.verify()?;
        let _writer = self.project_write.lock().map_err(|_| Error::Invalid)?;
        let mut cache = self.index.lock().map_err(|_| Error::Invalid)?;
        if matches!(cache.state(), Cache::Unloaded) {
            let (session, reply) = controller::load(&self.root, &self.home)?;
            cache.select(session, &reply)?;
        }
        if let Cache::Legacy(raw) = cache.state() {
            if self.root.read("projects.json")?.as_deref() != Some(raw) {
                cache.invalidate();
                return Err(Error::State("Project index changed"));
            }
            use sha2::{Digest, Sha256};
            return Ok(ProjectMutation::Legacy(crate::hex(&Sha256::digest(raw))));
        }
        self.verify()?;
        let result = cache.change_direct(&self.root, &self.home, change);
        if matches!(
            &result,
            Err(Error::State(_) | Error::Io(_) | Error::UnsafeDirectory)
        ) {
            cache.invalidate();
        }
        let key = result?;
        self.verify()?;
        Ok(ProjectMutation::Direct(match key {
            Some(key) => json!({"key":key}),
            None => json!({"ok":true}),
        }))
    }
    pub(crate) fn prepare(
        self: &Arc<Self>,
        data: Value,
        _permit: OwnerPermit,
    ) -> Result<RuntimeAdmission> {
        use crate::owner::workspace::Request;
        let Request::Preview { key, filters } = Request::parse(data)? else {
            return Err(Error::Invalid);
        };
        self.verify()?;
        let mut cache = self.index.lock().map_err(|_| Error::Invalid)?;
        if matches!(cache.state(), Cache::Unloaded) {
            // First preview may precede the initial catalog. This is the
            // identical read-time classification, not a fallback from an
            // unsuccessful native approval/scan.
            let (session, reply) = controller::load(&self.root, &self.home)?;
            cache.select(session, &reply)?;
        }
        let lease = || -> Result<RuntimePreviewLease> {
            Ok(RuntimePreviewLease {
                _lease: self.gate.admit().map_err(|_| {
                    Error::Project("Предпросмотр недоступен. Предпросмотр уже выполняется")
                })?,
            })
        };
        let Some(session) = cache.current() else {
            let Cache::Legacy(raw) = cache.state() else {
                return Err(Error::Invalid);
            };
            if self.root.read("projects.json")?.as_deref() != Some(raw) {
                return Err(Error::Project("Разрешение на предпросмотр изменилось"));
            }
            use sha2::{Digest, Sha256};
            return Ok(RuntimeAdmission::Legacy(
                lease()?,
                crate::hex(&Sha256::digest(raw)),
            ));
        };
        let session = session.clone();
        let project = session
            .approve_preview(&self.root, &key, &filters)
            .map_err(|error| match error {
                Error::State("Project index changed") => Error::Project("Project index changed"),
                other => other,
            })?;
        let flags = ["gitignore", "lyraignore", "private"]
            .iter()
            .enumerate()
            .fold(0u8, |bits, (i, flag)| {
                bits | ((filters[*flag].as_bool().unwrap_or(false) as u8) << i)
            });
        self.verify()?;
        Ok(RuntimeAdmission::Native(Box::new(PreparedRuntimePreview {
            _lease: lease()?,
            runtime: self.clone(),
            session,
            project,
            flags,
        })))
    }
}
impl PreparedRuntimePreview {
    fn verify(&self) -> Result<()> {
        self.runtime.verify()?;
        let stale = || Error::Project("Разрешение на предпросмотр изменилось");
        // Both the captured and current typed cache must authorize the
        // same exact index bytes. A legacy/replaced session is not reused.
        let cache = self.runtime.index.lock().map_err(|_| stale())?;
        let current = cache.current().ok_or_else(stale)?;
        self.session
            .verify_current(&self.runtime.root)
            .map_err(|_| stale())?;
        current
            .verify_current(&self.runtime.root)
            .map_err(|_| stale())?;
        self.project.verify().map_err(|_| stale())?;
        self.runtime.verify()?;
        Ok(())
    }
    pub(crate) fn scan(self) -> std::result::Result<Vec<u8>, RuntimePreviewError> {
        self.verify()?;
        let root = Path::new(&self.project.record.root);
        let [device, inode] = self.project.record.identity;
        let result = project_preview::scan(PreviewConfig {
            root,
            identity: (device, inode),
            home: &self.runtime.scan_home,
            rule_temp: self.runtime.root.path(),
            git: &self.runtime.git,
            command_path: &self.runtime.path,
            flags: self.flags,
        })?;
        let bytes = result.json()?;
        self.verify()?;
        result.check_deadline()?;
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    #[test]
    fn exact_index_and_path_scope_before_after_preview() {
        let mut nonce = [0u8; 16];
        getrandom::getrandom(&mut nonce).unwrap();
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("lyra-preview-test-{}", crate::hex(&nonce)));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        struct Clean(PathBuf);
        impl Drop for Clean {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _clean = Clean(root.clone());
        let state = root.join("state");
        let project = root.join("project");
        let other = root.join("other");
        let home = root.join("home");
        let source = root.join("source");
        for p in [&state, &project, &other, &home, &source] {
            fs::DirBuilder::new().mode(0o700).create(p).unwrap();
        }
        let state = Arc::new(StateRoot::open(&state, &source, &home).unwrap());
        let mut idx = Index::load(&state, &home).unwrap();
        let key = idx
            .add(&state, &home, state.path(), project.to_str().unwrap())
            .unwrap();
        let otherkey = idx
            .add(&state, &home, state.path(), other.to_str().unwrap())
            .unwrap();
        fs::write(project.join("public"), b"synthetic").unwrap();
        fs::set_permissions(project.join("public"), fs::Permissions::from_mode(0o600)).unwrap();
        let store = VmStore::new(state.clone(), home.clone(), vec![], false, false).unwrap();
        let gate = PreviewGate::default();
        let filters = json!({"gitignore":false,"lyraignore":false,"private":true});
        assert!(PreparedPreview::checked(&store, &otherkey, &filters, &gate).is_err());
        assert!(
            PreparedPreview::checked(&store, &key, &json!({"gitignore":false}), &gate).is_err()
        );
        let approved = PreparedPreview::checked(&store, &key, &filters, &gate).unwrap();
        assert!(PreparedPreview::checked(&store, &key, &filters, &gate).is_err());
        assert_eq!(
            approved.scan().unwrap(),
            br#"{"count": 1, "files": ["public"]}"#
        );
        let approved = PreparedPreview::checked(&store, &key, &filters, &gate).unwrap();
        idx.shared(&state, &key, true).unwrap();
        assert!(approved.scan().is_err());
        let approved = PreparedPreview::checked(&store, &key, &filters, &gate).unwrap();
        fs::rename(&project, root.join("old-project")).unwrap();
        fs::DirBuilder::new().mode(0o700).create(&project).unwrap();
        assert!(approved.scan().is_err());
    }
}
