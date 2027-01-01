// Included inside vm_pool.rs. Owns the existing VmPool and its sole Registry.
// Explicit disposable modes admit offline/no-files, synthetic raw files, or
// raw files plus disabled synthetic gateway and mock bridge; unsupported
// projection, SSH, actual shell/tools and pending bootstrap fail closed.
use crate::{
    owner::{
        dynamic_mount::{DynamicMountAuthority, FixtureCheckout, FixtureRepo},
        live_bridge::{
            FixedBroker, FixedDesktopHandle, FixtureBridgeResource, FixtureBridgeScope,
            PaseoShellAuthority,
        },
        management_view::{BootTracker, BootView, FileChannel, Usage},
        mount_plan::LaunchMountPlan,
    },
    qmp_registry::{
        network_sync::{
            self,
            probe::{self, Probe},
            FixtureProfiles, LaunchInputs, LiveNetworkResource, PeerBinding, Phase, ProfileId,
        },
        ssh_ready::SshResource,
        CheckedLaunch, DirectHandle, DirectSupervisor,
    },
    transparent_gateway::{DirectGatewayResource, ReviewedGatewayBinary},
};
use lyra_runtime_core::{
    console_session::{ConsoleSession, Snapshot},
    file_service::{
        dynamic_raw::{Attachment, DynamicRawServer, DynamicRawWorker, RawAttachRequest},
        ContentPolicy, FixtureFileServer, FixtureFileWorker, FixtureSpec,
    },
};
use std::{
    fs::{self, File},
    io::ErrorKind,
    os::unix::{
        fs::{DirBuilderExt, FileTypeExt},
        net::UnixStream,
    },
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

struct OwnedTransport {
    path: PathBuf,
    identity: (u64, u64),
    remove_on_drop: bool,
}
impl OwnedTransport {
    fn new() -> Result<Self> {
        let parent = Path::new("/tmp").canonicalize()?;
        let mut nonce = [0u8; 16];
        getrandom::getrandom(&mut nonce).map_err(|_| Error::Invalid)?;
        let path = parent.join(format!("lyra-qc-{}", crate::hex(&nonce)));
        fs::DirBuilder::new().mode(0o700).create(&path)?;
        let m = fs::symlink_metadata(&path)?;
        if !m.is_dir() || m.uid() != unsafe { libc::geteuid() } || m.mode() & 0o077 != 0 {
            return Err(Error::UnsafeDirectory);
        }
        Ok(Self {
            path,
            identity: (m.dev(), m.ino()),
            remove_on_drop: true,
        })
    }
    fn socket(&self) -> PathBuf {
        self.path.join("serial.sock")
    }
    fn files_socket(&self) -> PathBuf {
        self.path.join("files.sock")
    }
    fn connect_files(&self) -> Result<UnixStream> {
        let deadline = Instant::now() + Duration::from_secs(5);
        let path = self.files_socket();
        loop {
            let m = fs::symlink_metadata(&self.path)?;
            if !m.is_dir()
                || (m.dev(), m.ino()) != self.identity
                || m.uid() != unsafe { libc::geteuid() }
                || m.mode() & 0o077 != 0
                || self.path.canonicalize()? != self.path
            {
                return Err(Error::UnsafeDirectory);
            }
            match fs::symlink_metadata(&path) {
                Ok(meta)
                    if meta.file_type().is_socket() && meta.uid() == unsafe { libc::geteuid() } =>
                {
                    match UnixStream::connect(&path) {
                        Ok(stream) => return Ok(stream),
                        Err(e)
                            if matches!(
                                e.kind(),
                                ErrorKind::ConnectionRefused
                                    | ErrorKind::NotFound
                                    | ErrorKind::Interrupted
                            ) => {}
                        Err(e) => return Err(e.into()),
                    }
                }
                Ok(_) => return Err(Error::UnsafeDirectory),
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
            if Instant::now() >= deadline {
                return Err(Error::Project("Native fixture file transport not ready"));
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }
    fn directory_fd(&self) -> Result<File> {
        let file = File::open(&self.path)?;
        let m = file.metadata()?;
        if (m.dev(), m.ino()) != self.identity
            || !m.is_dir()
            || self.path.canonicalize()? != self.path
        {
            return Err(Error::UnsafeDirectory);
        }
        Ok(file)
    }
    fn arm_child(&mut self) {
        self.remove_on_drop = false;
    }
    fn remove_checked(&self) -> Result<()> {
        let m = fs::symlink_metadata(&self.path)?;
        if !m.is_dir()
            || m.uid() != unsafe { libc::geteuid() }
            || m.mode() & 0o077 != 0
            || (m.dev(), m.ino()) != self.identity
            || self.path.canonicalize()? != self.path
            || self.path.parent() != Some(Path::new("/tmp").canonicalize()?.as_path())
        {
            return Err(Error::UnsafeDirectory);
        }
        fs::remove_dir_all(&self.path)?;
        Ok(())
    }
    fn after_reap(mut self) -> Result<()> {
        self.remove_on_drop = false;
        self.remove_checked()
    }
}
impl Drop for OwnedTransport {
    fn drop(&mut self) {
        if self.remove_on_drop {
            let _ = self.remove_checked();
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LiveKind {
    #[allow(dead_code)] // fixed diskless test only
    Smoke,
    Disk,
}
pub(crate) enum PreparedFiles {
    Immutable(Box<FixtureFileServer>),
    Dynamic(DynamicRawServer<DynamicMountAuthority>),
}
impl PreparedFiles {
    pub(crate) fn matches_launch(
        &self,
        state: &crate::state::StateRoot,
        vm: &str,
        revision: Option<&str>,
        other_resources: bool,
    ) -> Result<()> {
        match self {
            Self::Immutable(_) => Ok(()),
            Self::Dynamic(server) => {
                if other_resources {
                    return Err(Error::Invalid);
                }
                server.inspect(|a| a.matches_launch(state, vm, revision))??;
                Ok(())
            }
        }
    }
    fn start(self, stream: UnixStream) -> Result<LiveFiles> {
        Ok(match self {
            Self::Immutable(s) => LiveFiles::Immutable((*s).start(stream)?),
            Self::Dynamic(s) => LiveFiles::Dynamic(s.start(stream)?),
        })
    }
}
enum LiveFiles {
    Native(lyra_runtime_core::OwnerFileSession),
    Immutable(FixtureFileWorker),
    Dynamic(DynamicRawWorker<DynamicMountAuthority>),
}
impl LiveFiles {
    fn finished(&self) -> bool {
        match self {
            Self::Native(s) => !s.ready(),
            Self::Immutable(s) => s.finished(),
            Self::Dynamic(s) => s.finished(),
        }
    }
    fn close(&mut self) -> std::io::Result<()> {
        match self {
            Self::Native(s) => s.close(),
            Self::Immutable(s) => s.close(),
            Self::Dynamic(s) => s.close(),
        }
    }
    fn immutable(&self) -> Option<&FixtureFileWorker> {
        match self {
            Self::Immutable(worker) => Some(worker),
            _ => None,
        }
    }
    fn dynamic(&self) -> Option<&DynamicRawWorker<DynamicMountAuthority>> {
        match self {
            Self::Dynamic(s) => Some(s),
            _ => None,
        }
    }
}
#[path = "live_console_fixture.rs"]
mod live_console_fixture;
use live_console_fixture::LiveConsoleInput;

struct LiveVm {
    clean: Option<clean_vm::Resources>,
    handle: DirectHandle,
    kind: LiveKind,
    console: Option<ConsoleSession>,
    input_console: Option<LiveConsoleInput<DirectHandle>>,
    ssh: Option<SshResource>,
    mount_plan: Option<LaunchMountPlan>,
    boot: BootTracker,
    mount_authority_lost: bool,
    files: Option<LiveFiles>,
    dynamic_generation: Option<[u8; 16]>,
    dynamic_skill_cursor: Option<u64>,
    dynamic_attempted: bool,
    dynamic_checkout: Option<FixtureCheckout>,
    bridge: Option<FixtureBridgeResource>,
    gateway: Option<DirectGatewayResource>,
    network: Option<Box<LiveNetworkResource>>,
    network_probe: Option<u64>,
    mount_probe: Option<(CombinedMountFixture, u64)>,
    skill_probe: Option<u64>,
    probe_sent: bool,
    bridge_probe_sent: bool,
    skill_probe_sent: bool,
    path_probe_sent: bool,
    transport: Option<OwnedTransport>,
    terminal: String,
    uncertain: bool,
}
pub(in crate::owner) fn current_raw_ack(
    status: &OwnerVmStatus,
    boot: &BootView,
    key: &[u8; 16],
    authority_lost: bool,
    console_open: bool,
    file_worker_alive: bool,
) -> bool {
    matches!(status,OwnerVmStatus::Active(s) if s.eq_ignore_ascii_case("running"))
        && boot.ready
        && boot.sync_errors.is_empty()
        && boot.share_keys.contains(key)
        && !authority_lost
        && console_open
        && file_worker_alive
}
fn all_raw_acks(
    status: &OwnerVmStatus,
    boot: &BootView,
    keys: &[[u8; 16]],
    authority_lost: bool,
    console_open: bool,
    file_worker_alive: bool,
) -> bool {
    !keys.is_empty()
        && keys.iter().enumerate().all(|(i, key)| {
            !keys[..i].contains(key)
                && current_raw_ack(
                    status,
                    boot,
                    key,
                    authority_lost,
                    console_open,
                    file_worker_alive,
                )
        })
}
#[cfg(test)]
mod combined_raw_ack_tests {
    use super::*;
    #[test]
    fn all_admitted_keys_required_and_no_duplicate_grant() {
        let a = *b"abcdef0123456789";
        let b = *b"0123456789abcdef";
        let status = OwnerVmStatus::Active("running".into());
        let mut boot = BootView {
            ready: true,
            share_keys: [a, b].into_iter().collect(),
            ..BootView::default()
        };
        assert!(all_raw_acks(&status, &boot, &[a, b], false, true, true));
        assert!(!all_raw_acks(&status, &boot, &[], false, true, true));
        assert!(!all_raw_acks(&status, &boot, &[a, a], false, true, true));
        boot.share_keys.remove(&b);
        assert!(!all_raw_acks(&status, &boot, &[a, b], false, true, true));
        boot.share_keys.insert(b);
        assert!(!all_raw_acks(&status, &boot, &[a, b], true, true, true));
        assert!(!all_raw_acks(&status, &boot, &[a, b], false, true, false));
    }
    #[test]
    fn exact_current_mount_ack_required_even_if_worker_alive() {
        let key = *b"abcdef0123456789";
        let active = OwnerVmStatus::Active("running".into());
        let mut boot = BootView {
            ready: true,
            share_keys: [key].into_iter().collect(),
            ..BootView::default()
        };
        assert!(current_raw_ack(&active, &boot, &key, false, true, true));
        assert!(!current_raw_ack(&active, &boot, &key, false, false, true));
        assert!(!current_raw_ack(&active, &boot, &key, false, true, false));
        assert!(!current_raw_ack(&active, &boot, &key, true, true, true));
        assert!(!current_raw_ack(
            &active,
            &boot,
            b"0123456789abcdef",
            false,
            true,
            true
        ));
        assert!(!current_raw_ack(
            &OwnerVmStatus::Stopped,
            &boot,
            &key,
            false,
            true,
            true
        ));
        boot.sync_errors.push("actual mount failure");
        assert!(!current_raw_ack(&active, &boot, &key, false, true, true));
        boot.sync_errors.clear();
        boot.share_keys.clear();
        assert!(!current_raw_ack(&active, &boot, &key, false, true, true));
        boot.share_keys.insert(key);
        boot.ready = false;
        assert!(!current_raw_ack(&active, &boot, &key, false, true, true));
    }
}
impl LiveVm {
    fn console(&self) -> Option<&ConsoleSession> {
        self.console
            .as_ref()
            .or_else(|| self.clean.as_ref().and_then(clean_vm::Resources::session))
            .or_else(|| self.input_console.as_ref().map(LiveConsoleInput::session))
            .or_else(|| self.ssh.as_ref().and_then(SshResource::console))
    }
    /// Exact current observed raw mount grant predicate, shared by
    /// enable/regrant, fixed file witness and read-side revocation.
    fn raw_mount_ack(&self, status: &OwnerVmStatus, boot: &BootView) -> bool {
        let Some(ssh) = self.ssh.as_ref() else {
            return false;
        };
        // The sealed SSH/gateway receipt admits one exact single root
        // or the complete two-root set. Never certify a subset.
        let shares = &ssh.mount_plan().record().shares;
        let console_open = self.console().is_some_and(|c| !c.is_closed());
        let file_worker_alive = self
            .files
            .as_ref()
            .and_then(LiveFiles::immutable)
            .is_some_and(|w| !w.finished());
        let keys = shares
            .iter()
            .map(|share| <[u8; 16]>::try_from(share.key.as_bytes()))
            .collect::<std::result::Result<Vec<_>, _>>();
        (!ssh.mount_plan().catalog().has_skills() || boot.skills_mounted)
            && keys.is_ok_and(|keys| {
                all_raw_acks(
                    status,
                    boot,
                    &keys,
                    self.mount_authority_lost,
                    console_open,
                    file_worker_alive,
                )
            })
    }
    fn observed_raw_mount_loss(&mut self) {
        if let Some(network) = self.network.as_mut() {
            if network.invalidate_mount_ack(&self.handle).is_err() {
                self.mount_authority_lost = true;
            }
            if network_sync::poisoned() {
                std::process::exit(1);
            }
        }
    }
    /// Existing normal teardown order: reap QEMU first; then close actual
    /// resources. This first fixture has console and directory only.
    fn after_reap(mut self) -> Result<()> {
        let files = if let Some(mut f) = self.files.take() {
            match f.close() {
                Ok(()) => Ok(()),
                Err(e)
                    if matches!(
                        e.kind(),
                        ErrorKind::UnexpectedEof
                            | ErrorKind::ConnectionReset
                            | ErrorKind::BrokenPipe
                            | ErrorKind::NotConnected
                    ) =>
                {
                    Ok(())
                }
                Err(e) => Err(Error::from(e)),
            }
        } else {
            Ok(())
        };
        let bridge = self.bridge.take().map_or(Ok(()), |mut b| b.close());
        let gateway = self.gateway.take().map_or(Ok(()), |mut g| g.close());
        let network = self
            .network
            .take()
            .map_or(Ok(()), |g| g.after_confirmed_reap());
        if let Some(c) = self.console.take() {
            c.close();
        }
        if let Some(input) = self.input_console.take() {
            input.retire_close();
        }
        if let Some(native) = &mut self.clean {
            native.retire_console();
        }
        let ssh = self
            .ssh
            .take()
            .map_or(Ok(()), SshResource::after_confirmed_reap);
        // Every close ran, but the private transport is retained as recovery
        // evidence if any resource cannot certify cleanup; no silent restart.
        files.and(bridge).and(gateway).and(ssh).and(network)?;
        if let Some(native) = self.clean.take() {
            native.after_reap()?;
        }
        if let Some(d) = self.transport.take() {
            d.after_reap()?;
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum OwnerVmStatus {
    Stopped,
    Active(String),
}
#[derive(Debug, Eq, PartialEq)]
#[allow(dead_code)] // future actual host busy gate; isolated test exercises it
pub(crate) struct CrossVmLease {
    names: Vec<String>,
    id: u64,
}

// Exact disposable project, bound once under the verified owner supervisor.
// The ordinary project index cannot turn other roots into raw fixture data.
struct RawFixtureRoot {
    path: PathBuf,
    identity: (u64, u64),
}
impl RawFixtureRoot {
    fn check(&self, path: &Path) -> Result<()> {
        if path != self.path {
            return Err(Error::Project(
                "Only the explicitly admitted synthetic raw fixture project is supported",
            ));
        }
        let m = fs::symlink_metadata(path)?;
        if !m.is_dir()
            || m.uid() != unsafe { libc::geteuid() }
            || m.mode() & 0o077 != 0
            || (m.dev(), m.ino()) != self.identity
            || path.canonicalize()? != path
        {
            return Err(Error::UnsafeDirectory);
        }
        Ok(())
    }
}
pub(crate) struct LivePool {
    // Field order is deliberate: the Registry still owns every QEMU child,
    // and is dropped before transports if root teardown itself is interrupted.
    pool: VmPool,
    supervisor: Arc<DirectSupervisor>,
    live: HashMap<String, LiveVm>,
    raw_fixture: Option<RawFixtureRoot>,
    multi_raw_fixture: Option<[RawFixtureRoot; 2]>,
    dynamic_repo: Option<FixtureRepo>,
    resources_fixture: Option<(PathBuf, PathBuf)>, // reviewed gateway source, owner home
    fixed_shell: Option<Arc<FixedBroker>>,
    skills_fixture: bool,
    path_fixture: bool,
    ssh_fixture: bool,
    network_fixture: Option<LocalNetworkFixture>,
    live_console_owner: Option<crate::desktop_authority::LocalGate>,
    clean_console_owner: Option<crate::desktop_authority::LocalGate>,
    live_file_relay: Option<String>,
    skill_install_attempted: bool,
    skill_authority: Option<crate::state::FixtureSkillStamp>,
    combined_skill_authority:
        Option<Arc<super::vm_store::composed_resources::CombinedSkillAuthority>>,
    failed_cleanup: std::collections::HashSet<String>,
    #[allow(dead_code)]
    next_lease: u64,
}
impl LivePool {
    pub(crate) fn from_stopped_pool(pool: VmPool, supervisor: DirectSupervisor) -> Result<Self> {
        if !pool.leases.is_empty() || !pool.qmp.direct_empty() {
            return Err(BUSY);
        }
        for name in pool.records.keys() {
            if pool.qmp.owner_has_vm(&pool.store.state, name) {
                return Err(STOPPED);
            }
        }
        Ok(Self {
            pool,
            supervisor: Arc::new(supervisor),
            live: HashMap::new(),
            raw_fixture: None,
            multi_raw_fixture: None,
            dynamic_repo: None,
            resources_fixture: None,
            fixed_shell: None,
            skills_fixture: false,
            path_fixture: false,
            ssh_fixture: false,
            network_fixture: None,
            live_console_owner: None,
            clean_console_owner: None,
            live_file_relay: None,
            skill_install_attempted: false,
            skill_authority: None,
            combined_skill_authority: None,
            failed_cleanup: std::collections::HashSet::new(),
            next_lease: 0,
        })
    }
    pub(crate) fn with_ssh_fixture(mut self) -> Result<Self> {
        self.supervisor.verify(&self.state())?;
        if self.raw_fixture.is_some()
            || self.resources_fixture.is_some()
            || self.skills_fixture
            || self.path_fixture
            || self.fixed_shell.is_some()
            || self.pool.store.fixture_skills()
        {
            return Err(Error::Invalid);
        }
        self.ssh_fixture = true;
        Ok(self)
    }
    pub(crate) fn with_raw_fixture(mut self) -> Result<Self> {
        let state = self.state();
        self.supervisor.verify(&state)?;
        let path = state.path().parent().ok_or(Error::Invalid)?.join("project");
        let m = fs::symlink_metadata(&path)?;
        let raw = RawFixtureRoot {
            path,
            identity: (m.dev(), m.ino()),
        };
        raw.check(&raw.path)?;
        self.raw_fixture = Some(raw);
        Ok(self)
    }
    pub(crate) fn with_multi_raw_fixture(mut self) -> Result<Self> {
        let state = self.state();
        self.supervisor.verify(&state)?;
        if self.raw_fixture.is_some()
            || self.multi_raw_fixture.is_some()
            || !self
                .network_fixture
                .as_ref()
                .and_then(|f| f.mount)
                .is_some_and(|m| m.is_multi() && m.has_skills() == self.pool.store.fixture_skills())
            || !self.ssh_fixture
        {
            return Err(Error::Invalid);
        }
        let parent = state.path().parent().ok_or(Error::Invalid)?;
        let pinned = |leaf: &str| -> Result<RawFixtureRoot> {
            let path = parent.join(leaf);
            let m = fs::symlink_metadata(&path)?;
            let root = RawFixtureRoot {
                path,
                identity: (m.dev(), m.ino()),
            };
            root.check(&root.path)?;
            Ok(root)
        };
        let roots = [pinned("project-rw")?, pinned("project-ro")?];
        if roots[0].identity == roots[1].identity {
            return Err(Error::Invalid);
        }
        self.multi_raw_fixture = Some(roots);
        Ok(self)
    }
    pub(crate) fn with_dynamic_worktree_fixture(mut self) -> Result<Self> {
        self.supervisor.verify(&self.state())?;
        if self.dynamic_repo.is_some()
            || self.resources_fixture.is_some()
            || self.skills_fixture
            || self.path_fixture
            || self.ssh_fixture
        {
            return Err(Error::Invalid);
        }
        let raw = self.raw_fixture.as_ref().ok_or(Error::Invalid)?;
        raw.check(&raw.path)?;
        self.dynamic_repo = Some(FixtureRepo::admit(&raw.path)?);
        Ok(self)
    }
    pub(crate) fn with_resources_fixture(mut self, source: PathBuf, home: PathBuf) -> Result<Self> {
        let state = self.state();
        self.supervisor.verify(&state)?;
        if self.raw_fixture.is_none() {
            return Err(Error::Invalid);
        }
        ReviewedGatewayBinary::from_owner_cache(state.owner_vm_gateway_cache()?, &source)?;
        self.resources_fixture = Some((source, home));
        Ok(self)
    }
    pub(crate) fn with_fixed_shell(mut self, runtime: &Path, pin: [u8; 32]) -> Result<Self> {
        self.supervisor.verify(&self.state())?;
        if self.resources_fixture.is_none() || self.fixed_shell.is_some() {
            return Err(Error::Invalid);
        }
        self.fixed_shell = Some(Arc::new(FixedBroker::from_bundle_assets(runtime, pin)?));
        Ok(self)
    }
    pub(crate) fn fixed_desktop(&self, vm: &str) -> Result<FixedDesktopHandle> {
        if self.fixed_shell.as_ref().is_none_or(|b| b.poisoned()) {
            return Err(Error::State("Native fixture shell unavailable"));
        }
        self.live
            .get(vm)
            .and_then(|v| v.bridge.as_ref())
            .and_then(FixtureBridgeResource::fixed_desktop)
            .ok_or(Error::Project("Запрос устарел"))
    }
    pub(crate) fn with_path_fixture(mut self) -> Result<Self> {
        self.supervisor.verify(&self.state())?;
        if self.raw_fixture.is_none()
            || self.resources_fixture.is_some()
            || self.skills_fixture
            || self.pool.store.fixture_skills()
        {
            return Err(Error::Invalid);
        }
        self.path_fixture = true;
        Ok(self)
    }
    pub(crate) fn with_skills_fixture(mut self) -> Result<Self> {
        self.supervisor.verify(&self.state())?;
        let combined = self.multi_raw_fixture.is_some()
            && self.network_fixture.as_ref().and_then(|f| f.mount)
                == Some(CombinedMountFixture::MultiRawSkills);
        if (self.raw_fixture.is_none() && !combined)
            || self.resources_fixture.is_some()
            || !self.pool.store.fixture_skills()
        {
            return Err(Error::Invalid);
        }
        self.skills_fixture = true;
        Ok(self)
    }
    pub(crate) fn fixture_skill_action(&mut self, action: &str) -> Result<Value> {
        if !self.skills_fixture {
            return Err(Error::Invalid);
        }
        let state = self.state();
        self.supervisor.verify(&state)?;
        if action == "install" {
            if self.skill_install_attempted || !self.live.is_empty() {
                return Err(Error::Project("Synthetic skill already attempted"));
            }
            // One-shot generated import; an ambiguous failure is never replayed.
            self.skill_install_attempted = true;
            if self.network_fixture.is_some() || self.dynamic_repo.is_some() {
                let (stamp, receipt) = state.fixture_skill_install_checked()?;
                self.combined_skill_authority = Some(
                    super::vm_store::composed_resources::CombinedSkillAuthority::new(
                        state.clone(),
                        stamp,
                        receipt,
                    )?,
                );
                self.skill_authority = Some(stamp);
            } else {
                self.skill_authority = Some(state.fixture_skill_install()?);
            }
            Ok(json!({"installed":true,"enabled":false}))
        } else if let Some(authority) = &self.combined_skill_authority {
            if action == "remove" && !self.live.is_empty() {
                return Err(Error::Project(
                    "Synthetic skill removal requires stopped VM",
                ));
            }
            let result = authority.transition(&state, action);
            // Both success (exact writer receipt) and failure are observed by
            // the existing live authority check; never refresh stale bytes.
            let names: Vec<_> = self.live.keys().cloned().collect();
            for name in names {
                if self.management_status(&name).is_err() {
                    if let Some(vm) = self.live.get_mut(&name) {
                        vm.observed_raw_mount_loss();
                    }
                }
            }
            result
        } else {
            state.fixture_skill_action(
                self.skill_authority
                    .as_ref()
                    .ok_or(Error::Project("Synthetic skill not installed"))?,
                action,
            )
        }
    }
    pub(crate) fn fixture_resource_state(&self, name: &str) -> (Option<bool>, Option<bool>) {
        let Some(vm) = self.live.get(name) else {
            return (None, None);
        };
        (
            vm.bridge.as_ref().map(|b| !b.closed()),
            vm.gateway
                .as_ref()
                .map(|g| g.ready().unwrap_or(false) && matches!(g.enabled(), Ok(false))),
        )
    }
    pub(crate) fn fixture_desktop_operation<A: PaseoShellAuthority>(
        &self,
        auth: &A,
        presented: &str,
        data: Value,
    ) -> Result<(u16, Value)> {
        if self.resources_fixture.is_none() {
            return Ok((403, json!({})));
        }
        // Outer owner admission lock holds session issuance/revoke and live
        // map; each actual bridge claim still authenticates the current scope.
        if auth.with_authenticated_shell(presented, || ()).is_none() {
            return Ok((403, json!({})));
        }
        if data == json!({"op":"poll"}) {
            let mut rows = Vec::new();
            for vm in self.live.values() {
                if let Some(b) = &vm.bridge {
                    let (status, result) = b.desktop_operation(auth, presented, data.clone())?;
                    if status != 200 {
                        return Ok((status, result));
                    }
                    rows.extend(
                        result["pending"]
                            .as_array()
                            .cloned()
                            .ok_or(Error::Invalid)?,
                    );
                }
            }
            return Ok((200, json!({"pending":rows})));
        }
        if data.get("op").and_then(Value::as_str) != Some("answer") {
            return Err(Error::Invalid);
        }
        let vm = data
            .get("vm")
            .and_then(Value::as_str)
            .ok_or(Error::Invalid)?;
        self.live
            .get(vm)
            .and_then(|v| v.bridge.as_ref())
            .ok_or(Error::Project("Запрос устарел"))?
            .desktop_operation(auth, presented, data)
    }
    fn cleanup_reaped(&mut self, name: &str, vm: LiveVm) -> Result<()> {
        let receipt_uncertain = vm
            .network
            .as_ref()
            .is_some_and(|n| n.receipt_recovery_required());
        match vm.after_reap() {
            Ok(()) if receipt_uncertain => {
                self.failed_cleanup.insert(name.into());
                Err(Error::State("Combined resource receipt recovery required"))
            }
            Ok(()) => Ok(()),
            Err(e) => {
                self.failed_cleanup.insert(name.into());
                Err(e)
            }
        }
    }
    fn raw_fixture_spec(
        &self,
        record: &RegisteredVm,
        transport: &OwnedTransport,
        policy: ContentPolicy,
    ) -> Result<FixtureSpec> {
        let raw = self.raw_fixture.as_ref().ok_or(Error::Invalid)?;
        let [share] = record.shares.as_slice() else {
            return Err(Error::Invalid);
        };
        self.raw_spec_for_share(raw, share, transport, policy)
    }
    fn raw_spec_for_share(
        &self,
        raw: &RawFixtureRoot,
        share: &super::vm_store::Share,
        transport: &OwnedTransport,
        policy: ContentPolicy,
    ) -> Result<FixtureSpec> {
        raw.check(&share.path)?;
        if share.identity != [raw.identity.0, raw.identity.1] {
            return Err(Error::UnsafeDirectory);
        }
        let filters = share.public()["filters"].clone();
        let rules = u8::from(filters["gitignore"].as_bool().ok_or(Error::Invalid)?)
            | (u8::from(filters["lyraignore"].as_bool().ok_or(Error::Invalid)?) << 1)
            | (u8::from(filters["private"].as_bool().ok_or(Error::Invalid)?) << 2);
        let state = self.state();
        Ok(FixtureSpec {
            key: share
                .key
                .as_bytes()
                .try_into()
                .map_err(|_| Error::Invalid)?,
            root: share.path.clone(),
            identity: (share.identity[0], share.identity[1]),
            home: state.path().parent().ok_or(Error::Invalid)?.to_owned(),
            rule_temp: transport.path.clone(),
            git: "/usr/bin/git".into(),
            command_path: "/usr/bin:/bin".into(),
            rules,
            writable: share.mode == "read-write",
            policy,
        })
    }
    fn multi_raw_row_root(&self, share: &super::vm_store::Share) -> Result<&RawFixtureRoot> {
        let roots = self.multi_raw_fixture.as_ref().ok_or(Error::Invalid)?;
        let raw = roots
            .iter()
            .find(|r| r.path == share.path)
            .ok_or(Error::Invalid)?;
        raw.check(&share.path)?;
        if share.identity != [raw.identity.0, raw.identity.1] {
            return Err(Error::UnsafeDirectory);
        }
        Ok(raw)
    }
    fn multi_raw_specs(
        &self,
        record: &RegisteredVm,
        transport: &OwnedTransport,
    ) -> Result<Vec<FixtureSpec>> {
        super::vm_store::composed_resources::RawFixtureReceipt::check_pair_rows(
            &self.pool.store,
            &record.shares,
        )?;
        record
            .shares
            .iter()
            .map(|share| {
                let raw = self.multi_raw_row_root(share)?;
                self.raw_spec_for_share(raw, share, transport, ContentPolicy::DisposableRaw)
            })
            .collect()
    }
    pub(crate) fn check_multi_raw_projects(&self, projects: &Value) -> Result<()> {
        let rows = self.pool.store.approve_shares(projects)?;
        super::vm_store::composed_resources::RawFixtureReceipt::check_pair_rows(
            &self.pool.store,
            &rows,
        )?;
        for row in &rows {
            self.multi_raw_row_root(row)?;
        }
        Ok(())
    }
    pub(crate) fn check_raw_project(&self, path: &Path) -> Result<()> {
        if let Some(roots) = &self.multi_raw_fixture {
            return roots
                .iter()
                .find(|r| r.path == path)
                .ok_or(Error::Project(
                    "Only the explicitly admitted synthetic raw fixture project is supported",
                ))?
                .check(path);
        }
        self.raw_fixture.as_ref().ok_or(Error::Invalid)?.check(path)
    }
    pub(crate) fn file_worker_state(&self, name: &str) -> Option<bool> {
        self.live.get(name)?.files.as_ref().map(|f| !f.finished())
    }
    pub(crate) fn stopped_pool(&mut self, name: &str) -> Result<&mut VmPool> {
        self.reap(name)?;
        Ok(&mut self.pool)
    }
    pub(crate) fn verify_owner(&self) -> Result<()> {
        self.supervisor.verify(&self.pool.store.state)
    }
    pub(crate) fn verify_state(&self, root: &Arc<crate::state::StateRoot>) -> Result<()> {
        if !Arc::ptr_eq(&self.pool.store.state, root) {
            return Err(Error::Invalid);
        }
        self.verify_owner()
    }
    pub(crate) fn pool(&self) -> &VmPool {
        &self.pool
    }
    fn state(&self) -> std::sync::Arc<crate::state::StateRoot> {
        self.pool.store.state.clone()
    }
    fn reap(&mut self, name: &str) -> Result<bool> {
        if self.failed_cleanup.contains(name) {
            return Err(Error::State(
                "Uncertain fixture resource cleanup; supervisor recovery required",
            ));
        }
        let Some(vm) = self.live.get(name) else {
            return Ok(false);
        };
        if vm.uncertain {
            return Err(Error::State(
                "Uncertain QEMU startup; supervisor cleanup required",
            ));
        }
        let state = self.state();
        if self.pool.qmp.direct_poll(&state, &vm.handle)?.is_none() {
            return Ok(false);
        }
        self.pool.qmp.direct_release(&state, &vm.handle)?;
        let vm = self.live.remove(name).ok_or(UNKNOWN)?;
        self.cleanup_reaped(name, vm)?;
        // The metadata was not changed by the no-attachment offline VM.
        // Allocation can change, so refresh only a confirmed same identity.
        if let Ok(fresh) = self.pool.store.load(name) {
            if self.pool.records.get(name).is_some_and(|p| p.same(&fresh)) {
                self.pool.records.insert(name.into(), fresh);
            }
        }
        Ok(true)
    }
    /// Staged fixture only: actual offline disk VM, no SSH, bridge, mounts,
    /// gateway, or pending bootstrap. Any missing adapter is a hard rejection
    /// before spawning a child or allocating a transport directory.
    pub(crate) fn start_offline(&mut self, name: &str) -> Result<()> {
        if self.live_console_owner.is_some() {
            self.plain_console_scope()?;
        }
        if self.network_fixture.is_some() {
            return self.start_network_fixture(name);
        }
        if self.ssh_fixture {
            return self.start_ssh_fixture(name);
        }
        if self.fixed_shell.as_ref().is_some_and(|b| b.poisoned()) {
            return Err(Error::State(
                "Uncertain fixture shell cleanup; supervisor recovery required",
            ));
        }
        self.reap(name)?;
        let record = self.pool.admitted(name)?;
        self.supervisor.verify(&self.state())?;
        let raw = self.raw_fixture.as_ref();
        let resources = self.resources_fixture.as_ref();
        let requires = self.pool.store.live_requirements(&record);
        if resources.is_some() {
            requires.require_resources_fixture()?;
            if record.network.persisted()
                != Network::requested(json!({"socks5":"127.0.0.1:1"}))?.persisted()
            {
                return Err(Error::Project(
                    "Only synthetic disabled fixture upstream is admitted",
                ));
            }
        } else if raw.is_none() {
            requires.require_offline_fixture()?;
        } else {
            requires.require_fixture(true)?;
        }
        if self.path_fixture && (resources.is_some() || self.skills_fixture || raw.is_none()) {
            return Err(Error::Project(
                "Only synthetic same-name project path mapping is admitted",
            ));
        }
        if self.skills_fixture && (resources.is_some() || self.skill_authority.is_none()) {
            return Err(Error::Project(
                "Synthetic skill must be installed before VM start",
            ));
        }
        if self.dynamic_repo.is_some() && self.skills_fixture {
            self.combined_skill_authority
                .as_ref()
                .ok_or(Error::Invalid)?
                .check(&self.pool.store)?;
        }
        if let Some(raw) = raw {
            if record.shares.len() != 1 || self.pool.store.fixture_skills() != self.skills_fixture {
                return Err(Error::Project(
                    "Only one synthetic raw project is supported",
                ));
            }
            let share = &record.shares[0];
            raw.check(&share.path)?;
            if share.identity != [raw.identity.0, raw.identity.1] {
                return Err(Error::UnsafeDirectory);
            }
        }
        // A stopped admission + exact saved share/revision + current
        // authoritative project/worktree registry, all in this same owner.
        let mount_plan =
            LaunchMountPlan::capture(&self.pool.store, &record, self.pool.store.home())?;
        let catalog = mount_plan.catalog();
        // No actual worktree or ordinary content projection adapter yet.
        // Never silently omit additional authorized checkout mounts, or
        // expose them through the synthetic raw/path-only fixture.
        if !catalog.optional_keys()?.is_empty()
            || catalog.files_required() != requires.files
            || catalog.has_skills() != self.skills_fixture
        {
            return Err(Error::Project(
                "Configured live mounts are not yet available in the staged native owner",
            ));
        }
        mount_plan.revalidate(&self.pool.store)?;
        let geom = record
            .geometry
            .as_ref()
            .ok_or(Error::State("VM disk geometry unavailable"))?;
        if record.manifest.get("disk_gib").is_some()
            && record.manifest["disk_gib"].as_u64() != Some(u64::from(geom.gib))
        {
            return Err(Error::State(
                "Метаданные диска не совпадают с фактическим размером",
            ));
        }
        let mut nonce = [0u8; 16];
        getrandom::getrandom(&mut nonce).map_err(|_| Error::Invalid)?;
        let terminal = crate::hex(&nonce);
        let state = self.state();
        let mut prepared = if let Some((source, home)) = resources {
            let share = record.shares.first().ok_or(Error::Invalid)?;
            let bridge = FixtureBridgeScope::from_admitted(
                state.clone(),
                home,
                name,
                record.revision.as_deref().ok_or(Error::Invalid)?,
                &share.key,
            )?;
            let cached =
                ReviewedGatewayBinary::from_owner_cache(state.owner_vm_gateway_cache()?, source)?;
            Some((bridge, cached))
        } else {
            None
        };
        let mut transport = OwnedTransport::new()?;
        let socket = transport.socket();
        let file_server = if self.dynamic_repo.is_some() {
            let launch =
                LaunchMountPlan::capture(&self.pool.store, &record, self.pool.store.home())?;
            let open = if self.skills_fixture {
                DynamicMountAuthority::from_transport_with_skill
            } else {
                DynamicMountAuthority::from_transport
            };
            let auth = open(
                Arc::new(self.pool.store.clone()),
                launch,
                nonce,
                &transport.path,
                &transport.directory_fd()?,
                self.dynamic_repo.as_ref().ok_or(UNKNOWN)?.registry_gate(),
            )?;
            let server = if self.skills_fixture {
                let view = state.native_fixture_skill_view(
                    *self.skill_authority.as_ref().ok_or(Error::Invalid)?,
                )?;
                auth.into_server_with_skill(Some(view))?
            } else {
                auth.into_server()?
            };
            Some(PreparedFiles::Dynamic(server))
        } else if raw.is_some() {
            let skill = if self.skills_fixture {
                Some(state.native_fixture_skill_view(
                    *self.skill_authority.as_ref().ok_or(Error::Invalid)?,
                )?)
            } else {
                None
            };
            Some(PreparedFiles::Immutable(Box::new(
                FixtureFileServer::new_with_skill(
                    vec![self.raw_fixture_spec(
                        &record,
                        &transport,
                        if self.path_fixture {
                            ContentPolicy::DisposableProjectPath
                        } else {
                            ContentPolicy::DisposableRaw
                        },
                    )?],
                    skill,
                )?,
            )))
        } else {
            None
        };
        // A disabled, credential-free synthetic gateway is ready before the QEMU
        // Ethernet socket. Bridge and file services attach while QEMU is paused.
        let mut gateway = None;
        let mut bridge_scope = None;
        if let Some((scope, cached)) = prepared.take() {
            let fd = transport.directory_fd()?;
            transport.arm_child();
            match DirectGatewayResource::start_reviewed(fd, cached, 0, &record.network, false) {
                Ok(g) => {
                    gateway = Some(g);
                    bridge_scope = Some(scope);
                }
                Err(e) => {
                    self.failed_cleanup.insert(name.into());
                    return Err(e);
                }
            }
        }
        let spec = CheckedLaunch {
            name,
            expected_revision: record.revision.as_deref(),
            console: &socket,
            memory: record.hardware.memory,
            cpus: record.hardware.cpus,
            network: if gateway.is_some() { 3 } else { 1 },
            ssh_port: 0,
            fixture_port: 0,
            files: file_server.is_some(),
            bridge: bridge_scope.is_some(),
        };
        let handle = match self.pool.qmp.direct_spawn(
            &state,
            &self.supervisor,
            spec,
            file_server.as_ref(),
            bridge_scope.as_ref().zip(gateway.as_ref()),
        ) {
            Ok(h) => h,
            Err(e) => {
                if let Some(mut g) = gateway {
                    if g.close().is_err() {
                        self.failed_cleanup.insert(name.into());
                        return Err(Error::State("Uncertain fixture gateway cleanup"));
                    }
                    if let Err(err) = transport.after_reap() {
                        self.failed_cleanup.insert(name.into());
                        return Err(err);
                    }
                }
                return Err(e);
            }
        };
        transport.arm_child();
        let mut vm = LiveVm {
            clean: None,
            handle,
            kind: LiveKind::Disk,
            console: None,
            input_console: None,
            ssh: None,
            mount_plan: Some(mount_plan),
            boot: BootTracker::default(),
            mount_authority_lost: false,
            files: None,
            dynamic_generation: if self.dynamic_repo.is_some() {
                Some(nonce)
            } else {
                None
            },
            dynamic_skill_cursor: None,
            dynamic_attempted: false,
            dynamic_checkout: None,
            bridge: None,
            gateway,
            network: None,
            network_probe: None,
            mount_probe: None,
            skill_probe: None,
            probe_sent: false,
            bridge_probe_sent: false,
            skill_probe_sent: false,
            path_probe_sent: false,
            transport: Some(transport),
            terminal,
            uncertain: false,
        };
        let started = (|| -> Result<()> {
            self.pool.qmp.direct_ready(&state, &vm.handle)?;
            let console = ConsoleSession::connect(&socket, Duration::from_secs(5))?;
            if let Some(owner) = &self.live_console_owner {
                vm.input_console = Some(LiveConsoleInput::new(
                    owner.clone(),
                    name.into(),
                    vm.terminal.clone(),
                    vm.handle.clone(),
                    console,
                )?);
            } else {
                vm.console = Some(console);
            }
            if let Some(files) = file_server {
                let stream = vm.transport.as_ref().ok_or(UNKNOWN)?.connect_files()?;
                vm.files = Some(files.start(stream)?);
                if vm.files.as_ref().is_some_and(LiveFiles::finished) {
                    return Err(Error::Project("Native fixture file channel closed"));
                }
            }
            if let Some(scope) = bridge_scope {
                let directory = vm.transport.as_ref().ok_or(UNKNOWN)?;
                vm.bridge = Some(FixtureBridgeResource::connect_paused(
                    scope,
                    &directory.directory_fd()?,
                    &directory.path,
                    self.fixed_shell.clone(),
                )?);
                if vm.bridge.as_ref().is_none_or(FixtureBridgeResource::closed) {
                    return Err(Error::Project("Native fixture bridge closed"));
                }
            }
            vm.mount_plan
                .as_ref()
                .ok_or(UNKNOWN)?
                .revalidate_paused(&self.pool.store)?;
            self.pool.qmp.direct_continue(&state, &vm.handle)?;
            Ok(())
        })();
        self.finish_start(name, vm, started)
    }
    /// The new explicit native-bundle-only offline SSH mode. Exact same
    /// authoritative pool and qmp Registry. No other transport or guest
    /// operation is enabled, and bootstrap is the native fixed typed plan.
    fn start_ssh_fixture(&mut self, name: &str) -> Result<()> {
        self.reap(name)?;
        let record = self.pool.admitted(name)?;
        self.supervisor.verify(&self.state())?;
        let mut nonce = [0u8; 16];
        getrandom::getrandom(&mut nonce).map_err(|_| Error::Invalid)?;
        let state = self.state();
        let mut transport = OwnedTransport::new()?;
        let mut resource = SshResource::launch(
            &mut self.pool.qmp,
            &self.supervisor,
            &self.pool.store,
            &record,
            &transport.socket(),
        )?;
        transport.arm_child();
        let handle = resource.handle().clone();
        let started = (|| -> Result<()> {
            self.pool.qmp.direct_ready(&state, &handle)?;
            resource.attach_console(&mut self.pool.qmp, &self.pool.store, &handle)?;
            resource.resume(&mut self.pool.qmp, &self.pool.store, &handle)?;
            resource.bootstrap(&mut self.pool.qmp, &self.pool.store, &handle)
        })();
        // Lost local SSH child ownership is process-wide. The fixture
        // supervisor owns the exact anchored group; exit abnormal and keep
        // its durable recovery fence rather than serving another request.
        if !resource.can_cleanup() {
            std::process::exit(1);
        }
        let reconciled = resource.reconcile(&mut self.pool.qmp, &self.pool.store, &handle, &record);
        let reconciliation_failed = reconciled.is_err();
        let reconciled = reconciled.map(|fresh| {
            self.pool.records.insert(name.into(), fresh);
        });
        let vm = LiveVm {
            clean: None,
            handle,
            kind: LiveKind::Disk,
            console: None,
            input_console: None,
            ssh: Some(resource),
            mount_plan: None,
            boot: BootTracker::default(),
            mount_authority_lost: false,
            files: None,
            dynamic_generation: None,
            dynamic_skill_cursor: None,
            dynamic_attempted: false,
            dynamic_checkout: None,
            bridge: None,
            gateway: None,
            network: None,
            network_probe: None,
            mount_probe: None,
            skill_probe: None,
            probe_sent: false,
            bridge_probe_sent: false,
            skill_probe_sent: false,
            path_probe_sent: false,
            transport: Some(transport),
            terminal: crate::hex(&nonce),
            uncertain: false,
        };
        let result = self.finish_start(name, vm, started.and(reconciled));
        if reconciliation_failed {
            // Exact QEMU cleanup above, but metadata may have a durable
            // partially committed effect we cannot certify. No same-root
            // retry or reload-and-accept authority; supervisor recovery.
            self.failed_cleanup.insert(name.into());
        }
        result
    }
    pub(crate) fn ssh_info(
        &mut self,
        name: &str,
        verify: bool,
    ) -> Result<(String, u16, bool, bool)> {
        if !self.ssh_fixture {
            return Err(Error::Invalid);
        }
        self.reap(name)?;
        if let Some(vm) = self.live.get_mut(name) {
            let h = &vm.handle;
            let resource = vm.ssh.as_mut().ok_or(UNKNOWN)?;
            if let Some(network) = vm.network.as_mut() {
                let pool = self.pool.records.get_mut(name).ok_or(UNKNOWN)?;
                let observed = network.observe_combined(
                    &mut self.pool.qmp,
                    &self.pool.store,
                    h,
                    PeerBinding {
                        ssh: resource,
                        pool,
                        files: vm.files.as_ref().and_then(LiveFiles::immutable),
                    },
                );
                if network_sync::poisoned() {
                    std::process::exit(1);
                }
                observed?;
            }
            let result = resource.info(&mut self.pool.qmp, &self.pool.store, h, verify);
            if let Some(network) = vm.network.as_mut() {
                let pool = self.pool.records.get_mut(name).ok_or(UNKNOWN)?;
                let observed = network.observe_combined(
                    &mut self.pool.qmp,
                    &self.pool.store,
                    h,
                    PeerBinding {
                        ssh: resource,
                        pool,
                        files: vm.files.as_ref().and_then(LiveFiles::immutable),
                    },
                );
                if network_sync::poisoned() || !resource.can_cleanup() {
                    std::process::exit(1);
                }
                observed?;
            }
            if !resource.can_cleanup() {
                std::process::exit(1);
            }
            let (port, running, verified) = result?;
            return Ok((name.into(), port, running, verified));
        }
        let (alias, port) = self.pool.ssh_identity(name)?;
        Ok((alias, port, false, false))
    }
    /// Internal diskless paused QMP fixture. No HTTP access, no disk/network,
    /// no guest shell, no user-state registration required.
    #[allow(dead_code)] // isolated direct-owner tests and future resource adapters
    pub(crate) fn start_smoke(&mut self, name: &str) -> Result<()> {
        self.reap(name)?;
        if self.live.contains_key(name)
            || self.pool.leases.contains_key(name)
            || self.pool.records.contains_key(name)
        {
            return Err(BUSY);
        }
        let state = self.state();
        let h = self.pool.qmp.direct_smoke(&state, &self.supervisor, name)?;
        let vm = LiveVm {
            clean: None,
            handle: h,
            kind: LiveKind::Smoke,
            console: None,
            input_console: None,
            ssh: None,
            mount_plan: None,
            boot: BootTracker::default(),
            mount_authority_lost: false,
            files: None,
            dynamic_generation: None,
            dynamic_skill_cursor: None,
            dynamic_attempted: false,
            dynamic_checkout: None,
            bridge: None,
            gateway: None,
            network: None,
            network_probe: None,
            mount_probe: None,
            skill_probe: None,
            probe_sent: false,
            bridge_probe_sent: false,
            skill_probe_sent: false,
            path_probe_sent: false,
            transport: None,
            terminal: String::new(),
            uncertain: false,
        };
        let started = self
            .pool
            .qmp
            .direct_ready(&state, &vm.handle)
            .and_then(|_| {
                let status = self.pool.qmp.direct_status(&state, &vm.handle)?;
                if !matches!(status.as_str(), "prelaunch" | "paused") {
                    return Err(Error::Project("Unexpected paused VM status"));
                }
                Ok(())
            });
        self.finish_start(name, vm, started)
    }
    fn finish_start(&mut self, name: &str, mut vm: LiveVm, result: Result<()>) -> Result<()> {
        match result {
            Ok(()) => {
                self.live.insert(name.into(), vm);
                Ok(())
            }
            Err(original) => {
                let state = self.state();
                if self.pool.qmp.direct_abort(&state, &vm.handle).is_err() {
                    vm.uncertain = true;
                    self.live.insert(name.into(), vm);
                    return Err(Error::State(
                        "Uncertain QEMU startup; supervisor cleanup required",
                    ));
                }
                // Confirmed exact child abort precedes closing console/resources;
                // cleanup failure doesn't turn a failed start into a duplicate retry.
                self.cleanup_reaped(name, vm)?;
                Err(original)
            }
        }
    }
    pub(crate) fn status(&mut self, name: &str) -> Result<OwnerVmStatus> {
        self.reap(name)?;
        let Some(vm) = self.live.get(name) else {
            return Ok(OwnerVmStatus::Stopped);
        };
        Ok(OwnerVmStatus::Active(
            self.pool
                .qmp
                .direct_status(&self.pool.store.state, &vm.handle)?,
        ))
    }
    /// Exact current owner-mapped BASE project for the synthetic Paseo status
    /// fixture. No caller-supplied project keys, identities or guest cwd.
    pub(crate) fn fixture_observation_stamp(
        &mut self,
        name: &str,
        home: &Path,
    ) -> Result<crate::owner::paseo_observation::fixture_admission::Stamp> {
        use crate::owner::paseo_observation::fixture_admission::{Facts, Stamp, VM};
        if self.raw_fixture.is_none() || name != VM {
            return Err(Error::Invalid);
        }
        let (status, boot, _, _) = self.management_status(name)?;
        if !matches!(status,OwnerVmStatus::Active(s) if s.eq_ignore_ascii_case("running"))
            || !boot.ready
            || !boot.sync_errors.is_empty()
        {
            return Err(Error::Project("Fixture observation mount unavailable"));
        }
        let state = self.state();
        let vm = self.live.get(name).ok_or(UNKNOWN)?;
        let plan = vm.mount_plan.as_ref().ok_or(UNKNOWN)?;
        let record = plan.record();
        let revision = record.revision.as_ref().ok_or(UNKNOWN)?;
        if vm.mount_authority_lost
            || record.shares.len() != 1
            || vm.files.as_ref().is_none_or(|f| f.finished())
        {
            return Err(Error::Project("Fixture observation mount unavailable"));
        }
        let share = &record.shares[0];
        let key: [u8; 16] = share
            .key
            .as_bytes()
            .try_into()
            .map_err(|_| Error::Invalid)?;
        if !boot.share_keys.contains(&key) {
            return Err(Error::Project("Fixture observation mount unavailable"));
        }
        let index = crate::projects::Index::load(&state, home)?;
        let mut rows = index.projects.iter().filter(|p| {
            p.key == share.key && Path::new(&p.root) == share.path && p.identity == share.identity
        });
        let project = rows.next().ok_or(UNKNOWN)?;
        if rows.next().is_some() {
            return Err(Error::Invalid);
        }
        self.check_raw_project(&share.path)?;
        Ok(Stamp {
            handle: vm.handle.clone(),
            facts: Facts {
                vm: name.to_owned(),
                project: share.key.clone(),
                target: project.target.clone(),
                boot: vm.terminal.clone(),
                revision: revision.clone(),
                identity: share.identity,
                logical: project.identity,
                mode: share.mode.clone(),
                directory: record.dir,
            },
        })
    }
    /// Catalog evidence and numeric usage of this exact live generation.
    /// This does not open a new mount or execute a guest command.
    pub(crate) fn management_status(
        &mut self,
        name: &str,
    ) -> Result<(OwnerVmStatus, BootView, bool, Option<Usage>)> {
        let status = match self.status(name) {
            Ok(s) => s,
            Err(e) => {
                if let Some(vm) = self.live.get_mut(name) {
                    vm.observed_raw_mount_loss();
                }
                return Err(e);
            }
        };
        let state = self.state();
        let Some(vm) = self.live.get_mut(name) else {
            return Ok((status, BootView::default(), false, None));
        };
        if let Some(network) = vm.network.as_mut() {
            let observed = if let Some(ssh) = vm.ssh.as_mut() {
                let pool = self.pool.records.get_mut(name).ok_or(UNKNOWN)?;
                network.observe_combined(
                    &mut self.pool.qmp,
                    &self.pool.store,
                    &vm.handle,
                    PeerBinding {
                        ssh,
                        pool,
                        files: vm.files.as_ref().and_then(LiveFiles::immutable),
                    },
                )
            } else {
                network.observe(&mut self.pool.qmp, &self.pool.store, &vm.handle)
            };
            if observed.is_err() {
                vm.mount_authority_lost = true;
            }
            if network_sync::poisoned() {
                std::process::exit(1);
            }
        }
        let console = vm
            .console
            .as_ref()
            .or_else(|| vm.clean.as_ref().and_then(clean_vm::Resources::session))
            .or_else(|| vm.input_console.as_ref().map(LiveConsoleInput::session))
            .or_else(|| vm.ssh.as_ref().and_then(SshResource::console));
        let console_open = console.is_some_and(|c| !c.is_closed());
        let Some(plan) = vm
            .mount_plan
            .as_ref()
            .or_else(|| vm.ssh.as_ref().map(SshResource::mount_plan))
            .or_else(|| vm.network.as_ref().map(|n| n.mount_plan()))
        else {
            vm.observed_raw_mount_loss();
            return Ok((status, BootView::default(), console_open, None));
        };
        if !self
            .pool
            .records
            .get(name)
            .is_some_and(|r| r.same(plan.record()))
            || plan.verify_attached(&self.pool.store).is_err()
        {
            // Sticky for this resource generation. Never certify an old ACK
            // against a changed saved mount transaction / revoked authority.
            vm.mount_authority_lost = true;
        }
        let files = match &vm.files {
            None => FileChannel::Absent,
            Some(f) if f.finished() => FileChannel::Closed,
            Some(_) => FileChannel::Healthy,
        };
        let dynamic_catalog = if let Some(worker) = vm.files.as_ref().and_then(LiveFiles::dynamic) {
            match worker.inspect(|a| a.catalog().clone()) {
                Ok(c) => Some(c),
                Err(_) => {
                    vm.mount_authority_lost = true;
                    None
                }
            }
        } else {
            None
        };
        let files = if vm.mount_authority_lost && vm.dynamic_generation.is_some() {
            FileChannel::Closed
        } else {
            files
        };
        let mut boot = match vm.boot.observe(
            dynamic_catalog.as_ref().unwrap_or_else(|| plan.catalog()),
            &status,
            console,
            files,
        ) {
            Ok(b) => b,
            Err(e) => {
                vm.observed_raw_mount_loss();
                return Err(e);
            }
        };
        if !vm.raw_mount_ack(&status, &boot) {
            vm.observed_raw_mount_loss();
        }
        if vm.mount_authority_lost {
            if vm.clean.is_some() {
                vm.revoke_native()?;
            }
            boot.share_keys.clear();
            boot.skills_mounted = false;
            boot.sync_errors
                .push("Mount authorization changed; reload before attaching");
        }
        let usage = self.pool.qmp.direct_usage(&state, &vm.handle)?;
        Ok((status, boot, console_open, usage))
    }
    #[allow(dead_code)] // isolated direct-owner tests and future resource adapters
    pub(crate) fn pid(&mut self, name: &str) -> Result<Option<u32>> {
        self.reap(name)?;
        Ok(self.live.get(name).map(|vm| vm.handle.pid()))
    }
    pub(crate) fn terminal(&mut self, name: &str) -> Result<String> {
        self.reap(name)?;
        let vm = self.live.get(name).ok_or(UNKNOWN)?;
        if vm.console().is_none_or(|c| c.is_closed()) {
            return Err(Error::Project("Терминал VM недоступен"));
        }
        Ok(vm.terminal.clone())
    }
    /// Read-only console in this fixture; no guest shell input is authorized.
    pub(crate) fn console_snapshot(
        &mut self,
        name: &str,
        terminal: &str,
        cursor: u64,
    ) -> Result<Snapshot> {
        self.reap(name)?;
        let vm = self.live.get(name).ok_or(UNKNOWN)?;
        if terminal != vm.terminal {
            return Err(Error::Project("Сеанс терминала устарел"));
        }
        Ok(vm.console().ok_or(UNKNOWN)?.snapshot(cursor)?)
    }
    pub(crate) fn dynamic_checkout_view(&self, name: &str, boot: &BootView) -> Value {
        let Some(vm) = self.live.get(name) else {
            return Value::Null;
        };
        let Some(checkout) = vm.dynamic_checkout.as_ref() else {
            return Value::Null;
        };
        json!({"key":std::str::from_utf8(&checkout.key).unwrap_or(""),"name":checkout.name,
            "verified":boot.share_keys.contains(&checkout.key)&&!vm.mount_authority_lost&&boot.sync_errors.is_empty()})
    }
    /// One literal guest probe per actual running native generation.
    /// No arbitrary shell/path, and actual boot/base ACK is required.
    pub(crate) fn dynamic_worktree_probe(&mut self, name: &str, terminal: &str) -> Result<()> {
        if self.dynamic_repo.is_none() {
            return Err(Error::Invalid);
        }
        let (status, boot, _, _) = self.management_status(name)?;
        if !matches!(status,OwnerVmStatus::Active(s) if s.eq_ignore_ascii_case("running"))
            || !boot.ready
            || !boot.sync_errors.is_empty()
            || self.skills_fixture && !boot.skills_mounted
        {
            return Err(Error::Project("Dynamic fixture base not ready"));
        }
        let vm = self.live.get_mut(name).ok_or(UNKNOWN)?;
        let base = vm
            .mount_plan
            .as_ref()
            .ok_or(UNKNOWN)?
            .record()
            .shares
            .first()
            .ok_or(UNKNOWN)?;
        let key: [u8; 16] = base.key.as_bytes().try_into().map_err(|_| Error::Invalid)?;
        if terminal != vm.terminal
            || vm.probe_sent
            || vm.dynamic_generation.is_none()
            || !boot.share_keys.contains(&key)
            || vm.mount_authority_lost
            || vm.files.as_ref().and_then(LiveFiles::dynamic).is_none()
        {
            return Err(Error::Project("Dynamic fixture probe unavailable"));
        }
        let command = dynamic_worktree_command(base.mode == "read-write", self.skills_fixture)?;
        if self.skills_fixture {
            vm.dynamic_skill_cursor = Some(vm.console.as_ref().ok_or(UNKNOWN)?.cursor()?);
        }
        vm.probe_sent = true;
        vm.console
            .as_ref()
            .ok_or(UNKNOWN)?
            .send(&command, Some(Instant::now() + Duration::from_secs(8)))?;
        Ok(())
    }
    /// Owner's exact current VM + terminal decision, derives all scope from
    /// the held Registry/BootTracker/LaunchMountPlan. Checkout ID/commit/path,
    /// evidence and generation are not accepted from caller.
    pub(crate) fn dynamic_worktree_attach(&mut self, name: &str, terminal: &str) -> Result<Value> {
        if self.dynamic_repo.is_none() {
            return Err(Error::Invalid);
        }
        let (status, boot, _, _) = self.management_status(name)?;
        if !matches!(status,OwnerVmStatus::Active(s) if s.eq_ignore_ascii_case("running"))
            || !boot.ready
            || !boot.sync_errors.is_empty()
            || self.skills_fixture && !boot.skills_mounted
        {
            return Err(Error::Project("Dynamic fixture base not ready"));
        }
        let state = self.state();
        let repo = self.dynamic_repo.as_ref().ok_or(UNKNOWN)?;
        let vm = self.live.get_mut(name).ok_or(UNKNOWN)?;
        let generation = vm.dynamic_generation.ok_or(UNKNOWN)?;
        let base = vm
            .mount_plan
            .as_ref()
            .ok_or(UNKNOWN)?
            .record()
            .shares
            .first()
            .ok_or(UNKNOWN)?;
        let key: [u8; 16] = base.key.as_bytes().try_into().map_err(|_| Error::Invalid)?;
        if terminal != vm.terminal
            || !vm.probe_sent
            || vm.dynamic_attempted
            || vm.mount_authority_lost
            || !boot.share_keys.contains(&key)
        {
            return Err(Error::Project("Dynamic worktree approval is stale"));
        }
        let console = vm.console.as_ref().ok_or(UNKNOWN)?;
        let ready = if self.skills_fixture {
            let snap = console.snapshot(vm.dynamic_skill_cursor.ok_or(UNKNOWN)?)?;
            exact_witness(b"LYRA_DYNAMIC_BASE_OPEN", snap.lost, &snap.output)
        } else {
            console
                .tail()?
                .windows(b"LYRA_DYNAMIC_BASE_OPEN".len())
                .any(|x| x == b"LYRA_DYNAMIC_BASE_OPEN")
        };
        if !ready {
            return Err(Error::Project("Dynamic fixture base handle not ready"));
        }
        let worker = vm
            .files
            .as_ref()
            .and_then(LiveFiles::dynamic)
            .ok_or(UNKNOWN)?;
        worker.verify_now()?;
        // Reserve before Git worktree effect; no replay of uncertain
        // checkout creation/registry or mount receipt publication.
        vm.dynamic_attempted = true;
        let checkout = repo.create(&state, name, base)?;
        let req = RawAttachRequest {
            generation,
            key: checkout.key,
            verified_base: [key].into_iter().collect(),
        };
        if worker.attach(&req)? != Attachment::Added {
            return Err(Error::State("Unexpected dynamic mount receipt"));
        }
        let result = json!({"key":std::str::from_utf8(&checkout.key).map_err(|_|Error::Invalid)?,"name":checkout.name});
        vm.dynamic_checkout = Some(checkout);
        Ok(result)
    }
    /// Synthetic-only exact current VM assignment revocation. No actual
    /// worktree deletion or generic path, no reattach after stale authority.
    pub(crate) fn dynamic_worktree_revoke(&mut self, name: &str, terminal: &str) -> Result<()> {
        if self.dynamic_repo.is_none() {
            return Err(Error::Invalid);
        }
        if !matches!(self.status(name)?,OwnerVmStatus::Active(s) if s.eq_ignore_ascii_case("running"))
        {
            return Err(STOPPED);
        }
        if self.skills_fixture {
            let (status, boot, _, _) = self.management_status(name)?;
            let vm = self.live.get(name).ok_or(UNKNOWN)?;
            if terminal != vm.terminal
                || !matches!(status, OwnerVmStatus::Active(s) if s.eq_ignore_ascii_case("running"))
                || !boot.ready
                || !boot.skills_mounted
                || !boot.sync_errors.is_empty()
                || vm.mount_authority_lost
            {
                return Err(Error::Project(
                    "Dynamic skill fixture mount ACK unavailable",
                ));
            }
            let snap = vm
                .console
                .as_ref()
                .ok_or(UNKNOWN)?
                .snapshot(vm.dynamic_skill_cursor.ok_or(UNKNOWN)?)?;
            if !exact_witness(b"LYRA_DYNAMIC_SKILL_REOPEN_OK", snap.lost, &snap.output) {
                return Err(Error::Project(
                    "Dynamic skill fixture witness is not complete",
                ));
            }
        }
        let state = self.state();
        let vm = self.live.get_mut(name).ok_or(UNKNOWN)?;
        if terminal != vm.terminal || vm.mount_authority_lost {
            return Err(Error::Project("Dynamic worktree approval is stale"));
        }
        let worker = vm
            .files
            .as_ref()
            .and_then(LiveFiles::dynamic)
            .ok_or(UNKNOWN)?;
        worker.verify_now()?;
        let checkout = vm
            .dynamic_checkout
            .take()
            .ok_or(Error::Project("Dynamic worktree approval is stale"))?;
        checkout.revoke(&state, name)?;
        // The current exact registry receipt removes just this checkout.
        // Keep base/other handles and the file channel live; an uncertain
        // or global authority failure still fences the generation.
        if worker.verify_now().is_err() {
            vm.mount_authority_lost = true;
            return Err(Error::State("Dynamic worktree revocation not applied"));
        }
        let retired = worker.inspect(|a| {
            a.catalog()
                .share_keys()
                .map(|keys| !keys.contains(&checkout.key))
        });
        if !matches!(retired, Ok(Ok(true))) {
            vm.mount_authority_lost = true;
            return Err(Error::State("Dynamic worktree revocation not certified"));
        }
        // Literal fixed fixture handshake after CAS + native tombstone;
        // not caller command input. No retry on uncertain receipt.
        vm.console.as_ref().ok_or(UNKNOWN)?.send(
            "LYRA_DYNAMIC_REVOKE_NOW\n",
            Some(Instant::now() + Duration::from_secs(8)),
        )?;
        Ok(())
    }
    /// One fixed synthetic guest acceptance command, only in the raw
    /// disposable mode. No caller path, shell input, model, or network.
    /// One fixed synthetic proof of the complete pair with independent
    /// read/write and read-only mounts, no caller content or paths.
    pub(crate) fn multi_raw_file_probe(&mut self, name: &str, terminal: &str) -> Result<()> {
        self.reap(name)?;
        let mode = self
            .network_fixture
            .as_ref()
            .and_then(|f| f.mount)
            .filter(|m| m.is_multi())
            .ok_or(Error::Invalid)?;
        if self.multi_raw_fixture.is_none() {
            return Err(Error::Invalid);
        }
        let current = self.live.get(name).ok_or(UNKNOWN)?;
        if terminal != current.terminal
            || current.probe_sent
            || current.network_probe.is_some()
            || current.mount_probe.is_some()
        {
            return Err(Error::Project(
                "Combined multi-raw fixture witness unavailable",
            ));
        }
        let (status, boot, _, _) = self.management_status(name)?;
        let vm = self.live.get_mut(name).ok_or(UNKNOWN)?;
        if !vm.raw_mount_ack(&status, &boot) {
            vm.observed_raw_mount_loss();
            return Err(Error::Project(
                "Combined multi-raw fixture mount ACK unavailable",
            ));
        }
        let console = vm.console().ok_or(UNKNOWN)?;
        console.wait(
            lyra_runtime_core::console_session::Marker::ShellPrompt,
            0,
            Instant::now() + Duration::from_secs(1),
        )?;
        let script = if mode.has_skills() {
            MULTI_RAW_FIXTURE_PROBE.replace("print('LYRA_MULTI_RAW_FILE_OK')", "assert Path('/home/ubuntu/projects/.lyra-skills').is_mount()\nprint('LYRA_MULTI_RAW_SKILLS_OK')")
        } else {
            MULTI_RAW_FIXTURE_PROBE.to_owned()
        };
        let command = format!(
            "python3 -c \"import base64;exec(base64.b64decode('{}'))\"\n",
            super::fixture::encode_base64(script.as_bytes())
        );
        // Use the existing exact one-shot witness and reserve before send.
        let cursor = console.cursor()?;
        vm.mount_probe = Some((mode, cursor));
        vm.probe_sent = true;
        vm.console()
            .ok_or(UNKNOWN)?
            .send(&command, Some(Instant::now() + Duration::from_secs(8)))?;
        Ok(())
    }
    pub(crate) fn raw_file_probe(&mut self, name: &str, terminal: &str) -> Result<()> {
        self.reap(name)?;
        if self.raw_fixture.is_none() {
            return Err(Error::Invalid);
        }
        let mode = self.network_fixture.as_ref().and_then(|f| f.mount);
        if mode == Some(CombinedMountFixture::ProjectPath) {
            return Err(Error::Invalid);
        }
        let combined = mode == Some(CombinedMountFixture::Raw);
        if combined {
            let (status, boot, _, _) = self.management_status(name)?;
            let vm = self.live.get_mut(name).ok_or(UNKNOWN)?;
            if !vm.raw_mount_ack(&status, &boot) {
                vm.observed_raw_mount_loss();
                return Err(Error::Project("Combined raw fixture mount ACK unavailable"));
            }
            if vm.network_probe.is_some() || vm.mount_probe.is_some() {
                return Err(Error::Project("Combined raw fixture witness unavailable"));
            }
        }
        let vm = self.live.get_mut(name).ok_or(UNKNOWN)?;
        if terminal != vm.terminal
            || vm.probe_sent
            || vm.files.as_ref().is_none_or(LiveFiles::finished)
        {
            return Err(Error::Project("Raw fixture probe unavailable"));
        }
        let console = vm
            .console
            .as_ref()
            .or_else(|| vm.ssh.as_ref().and_then(SshResource::console))
            .ok_or(UNKNOWN)?;
        let tail = console.tail()?;
        let has = |s: &[u8]| tail.windows(s.len()).any(|x| x == s);
        if !has(b"LYRA_PREVIEW_READY") || !has(b"ubuntu@") || !has(b"$ ") {
            return Err(Error::Project("Raw fixture guest not ready"));
        }
        let command = format!(
            "python3 -c \"import base64;exec(base64.b64decode('{}'))\"\n",
            super::fixture::encode_base64(RAW_FIXTURE_PROBE.as_bytes())
        );
        // Reserve once before sending; uncertain delivery is not replayed.
        if combined {
            vm.mount_probe = Some((CombinedMountFixture::Raw, console.cursor()?));
        }
        vm.probe_sent = true;
        console.send(&command, Some(Instant::now() + Duration::from_secs(8)))?;
        Ok(())
    }
    /// Fixed legitimate project path fixture, no general console input.
    /// Expected host bytes remain in the synthetic owner's test directory;
    /// guest script contains only the canonical guest mount path.
    pub(crate) fn path_fixture_probe(&mut self, name: &str, terminal: &str) -> Result<()> {
        self.reap(name)?;
        if !self.path_fixture {
            return Err(Error::Invalid);
        }
        let mode = self.network_fixture.as_ref().and_then(|f| f.mount);
        if mode == Some(CombinedMountFixture::Raw) {
            return Err(Error::Invalid);
        }
        let combined = mode == Some(CombinedMountFixture::ProjectPath);
        if combined {
            let (status, boot, _, _) = self.management_status(name)?;
            let vm = self.live.get_mut(name).ok_or(UNKNOWN)?;
            if !vm.raw_mount_ack(&status, &boot) {
                vm.observed_raw_mount_loss();
                return Err(Error::Project(
                    "Combined path fixture mount ACK unavailable",
                ));
            }
            if vm.network_probe.is_some() || vm.mount_probe.is_some() {
                return Err(Error::Project("Combined path fixture witness unavailable"));
            }
        }
        let command = if combined {
            let raw = self.raw_fixture.as_ref().ok_or(Error::Invalid)?;
            raw.check(&raw.path)?;
            combined_path_witness(&raw.path)?
        } else {
            PATH_FIXTURE_PROBE.to_owned()
        };
        let vm = self.live.get_mut(name).ok_or(UNKNOWN)?;
        if terminal != vm.terminal
            || vm.path_probe_sent
            || vm.files.as_ref().is_none_or(LiveFiles::finished)
        {
            return Err(Error::Project("Synthetic project path probe unavailable"));
        }
        let console = vm
            .console
            .as_ref()
            .or_else(|| vm.ssh.as_ref().and_then(SshResource::console))
            .ok_or(UNKNOWN)?;
        let tail = console.tail()?;
        let has = |s: &[u8]| tail.windows(s.len()).any(|x| x == s);
        if !has(b"LYRA_PREVIEW_READY") || !has(b"ubuntu@") || !has(b"$ ") {
            return Err(Error::Project("Synthetic project path guest not ready"));
        }
        let command = format!(
            "python3 -c \"import base64;exec(base64.b64decode('{}'))\"\n",
            super::fixture::encode_base64(command.as_bytes())
        );
        if combined {
            vm.mount_probe = Some((CombinedMountFixture::ProjectPath, console.cursor()?));
        }
        vm.path_probe_sent = true;
        console.send(&command, Some(Instant::now() + Duration::from_secs(8)))?;
        Ok(())
    }
    /// One fixed synthetic guest script observes an already-open skill FD
    /// through the authorized disable transition. No caller path/content.
    pub(crate) fn skill_fixture_probe(&mut self, name: &str, terminal: &str) -> Result<()> {
        self.reap(name)?;
        if !self.skills_fixture || self.skill_authority.is_none() {
            return Err(Error::Invalid);
        }
        if self.dynamic_repo.is_some() {
            return Err(Error::Project(
                "Use the single dynamic skill fixture witness",
            ));
        }
        if self.combined_skill_authority.is_some() {
            let mode = CombinedMountFixture::MultiRawSkills;
            let (status, boot, _, _) = self.management_status(name)?;
            let vm = self.live.get_mut(name).ok_or(UNKNOWN)?;
            if !vm.raw_mount_ack(&status, &boot) {
                vm.observed_raw_mount_loss();
                return Err(Error::Project("Combined skill mount ACK unavailable"));
            }
            if terminal != vm.terminal
                || vm.skill_probe.is_some()
                || vm.network_probe.is_some()
                || vm.skill_probe_sent
            {
                return Err(Error::Project("Synthetic skill probe unavailable"));
            }
            let (witness, cursor) = vm.mount_probe.ok_or(Error::Invalid)?;
            let console = vm.console().ok_or(UNKNOWN)?;
            let snap = console.snapshot(cursor)?;
            if witness != mode || !mode.completed(snap.lost, &snap.output) {
                return Err(Error::Invalid);
            }
            let script = SKILL_FIXTURE_PROBE
                .replace("/project/raw.txt", "/project-rw/public")
                .replace("raw-project", "rw-updated")
                .replace("LYRA_SKILL_FD_READY", "LYRA_MULTI_SKILL_FD_READY")
                .replace("LYRA_SKILL_REVOKED_OK", "LYRA_MULTI_SKILL_REVOKED_OK");
            let command = format!(
                "python3 -c \"import base64;exec(base64.b64decode('{}'))\"\n",
                super::fixture::encode_base64(script.as_bytes())
            );
            vm.skill_probe = Some(console.cursor()?);
            vm.skill_probe_sent = true;
            vm.console()
                .ok_or(UNKNOWN)?
                .send(&command, Some(Instant::now() + Duration::from_secs(8)))?;
            return Ok(());
        }
        let vm = self.live.get_mut(name).ok_or(UNKNOWN)?;
        if terminal != vm.terminal
            || vm.skill_probe_sent
            || vm.files.as_ref().is_none_or(LiveFiles::finished)
        {
            return Err(Error::Project("Synthetic skill probe unavailable"));
        }
        let console = vm.console.as_ref().ok_or(UNKNOWN)?;
        let tail = console.tail()?;
        let has = |s: &[u8]| tail.windows(s.len()).any(|x| x == s);
        if !has(b"LYRA_PREVIEW_READY") || !has(b"ubuntu@") || !has(b"$ ") {
            return Err(Error::Project("Synthetic skill guest not ready"));
        }
        let command = format!(
            "python3 -c \"import base64;exec(base64.b64decode('{}'))\"\n",
            super::fixture::encode_base64(SKILL_FIXTURE_PROBE.as_bytes())
        );
        vm.skill_probe_sent = true;
        console.send(&command, Some(Instant::now() + Duration::from_secs(8)))?;
        Ok(())
    }
    /// One fixed synthetic guest peer sends only mock frames over the actual
    /// private virtio bridge. No caller-supplied shell, paths, tools or model.
    pub(crate) fn bridge_fixture_probe(&mut self, name: &str, terminal: &str) -> Result<()> {
        self.reap(name)?;
        if self.resources_fixture.is_none() {
            return Err(Error::Invalid);
        }
        let share = self
            .pool
            .record(name)?
            .shares
            .first()
            .ok_or(Error::Invalid)?;
        if !crate::projects::hex_lower(&share.key, 16, 16) {
            return Err(Error::Invalid);
        }
        let project = share.key.clone();
        let vm = self.live.get_mut(name).ok_or(UNKNOWN)?;
        if vm.terminal != terminal
            || vm.bridge_probe_sent
            || vm.bridge.as_ref().is_none_or(FixtureBridgeResource::closed)
            || vm
                .gateway
                .as_ref()
                .is_none_or(|g| !matches!(g.enabled(), Ok(false)))
        {
            return Err(Error::Project("Fixture bridge probe unavailable"));
        }
        let console = vm.console.as_ref().ok_or(UNKNOWN)?;
        let tail = console.tail()?;
        let has = |s: &[u8]| tail.windows(s.len()).any(|x| x == s);
        if !has(b"LYRA_PREVIEW_READY") || !has(b"ubuntu@") || !has(b"$ ") {
            return Err(Error::Project("Fixture guest not ready"));
        }
        let script = if self.fixed_shell.is_some() {
            format!(
                "PROJECT={project:?}\nMOCK={:?}\n{FIXED_SHELL_PROBE}",
                crate::owner::live_bridge::FIXED
            )
        } else {
            format!(
                "PROJECT={project:?}\nMOCK={:?}\n{BRIDGE_FIXTURE_PROBE}",
                crate::owner::live_bridge::MOCK
            )
        };

        let command = format!(
            "python3 -c \"import base64;exec(base64.b64decode('{}'))\"\n",
            super::fixture::encode_base64(script.as_bytes())
        );
        vm.bridge_probe_sent = true;
        console.send(&command, Some(Instant::now() + Duration::from_secs(8)))?;
        Ok(())
    }
    pub(crate) fn stop(&mut self, name: &str) -> Result<()> {
        if self.pool.leases.contains_key(name) {
            return Err(BUSY);
        }
        self.reap(name)?;
        let state = self.state();
        let vm = self
            .live
            .get_mut(name)
            .ok_or(Error::Project("VM not running"))?;
        if let Some(input) = &vm.input_console {
            input.retire_close();
        }
        if let Some(native) = &mut vm.clean {
            native.fence_input();
        }
        match vm.kind {
            LiveKind::Smoke => self.pool.qmp.direct_abort(&state, &vm.handle)?,
            LiveKind::Disk => {
                self.pool
                    .qmp
                    .direct_shutdown(&state, &vm.handle, Duration::from_secs(60))?
            }
        }
        // A graceful timeout above retains the exact QMP handle and all
        // resources; never start another instance using the same disk.
        let vm = self.live.remove(name).ok_or(UNKNOWN)?;
        self.cleanup_reaped(name, vm)
    }
    /// Acquire all VM leases atomically. No PID/path/agent-supplied token, and
    /// an old receipt cannot release a replacement lease on any VM.
    #[allow(dead_code)] // isolated direct-owner tests and future resource adapters
    pub(crate) fn reserve(&mut self, names: &[&str]) -> Result<CrossVmLease> {
        if names.is_empty() {
            return Err(Error::Invalid);
        }
        let mut seen = std::collections::HashSet::new();
        for &name in names {
            if !seen.insert(name) {
                return Err(Error::Invalid);
            }
            self.reap(name)?;
            if !self.live.contains_key(name) || self.pool.leases.contains_key(name) {
                return Err(BUSY);
            }
        }
        self.next_lease = self.next_lease.checked_add(1).ok_or(Error::Invalid)?;
        let id = self.next_lease;
        for &name in names {
            self.pool.leases.insert(name.into(), id);
        }
        Ok(CrossVmLease {
            names: names.iter().map(|n| (*n).into()).collect(),
            id,
        })
    }
    #[allow(dead_code)] // isolated direct-owner tests and future resource adapters
    pub(crate) fn release(&mut self, lease: CrossVmLease) -> Result<()> {
        if lease
            .names
            .iter()
            .any(|n| self.pool.leases.get(n) != Some(&lease.id))
        {
            return Err(BUSY);
        }
        for name in lease.names {
            self.pool.leases.remove(&name);
        }
        Ok(())
    }
    /// Root shutdown follows the established graceful budget, then exact
    /// bounded abort of only the owned child; never treats an uncertain
    /// cleanup as a clean exit. The supervisor owns isolated group recovery.
    pub(crate) fn shutdown_all(&mut self) -> Result<()> {
        if !self.failed_cleanup.is_empty()
            || (self.network_fixture.is_some() && network_sync::poisoned())
        {
            return Err(Error::State("Uncertain fixture resource cleanup"));
        }
        let names: Vec<_> = self.live.keys().cloned().collect();
        let state = self.state();
        for name in names {
            if self.reap(&name)? {
                continue;
            }
            let vm = self.live.get_mut(&name).ok_or(UNKNOWN)?;
            if vm.uncertain {
                return Err(Error::State(
                    "Uncertain QEMU startup; supervisor cleanup required",
                ));
            }
            if let Some(input) = &vm.input_console {
                input.retire_close();
            }
            if let Some(native) = &mut vm.clean {
                native.fence_input();
            }
            let graceful = vm.kind == LiveKind::Disk
                && self
                    .pool
                    .qmp
                    .direct_shutdown(&state, &vm.handle, Duration::from_secs(15))
                    .is_ok();
            if !graceful {
                self.pool.qmp.direct_abort(&state, &vm.handle)?;
            }
            let vm = self.live.remove(&name).ok_or(UNKNOWN)?;
            self.cleanup_reaped(&name, vm)?;
        }
        if let Some(b) = &self.fixed_shell {
            b.wait_idle()?;
        }
        if let Some(fixture) = &self.network_fixture {
            // All exact network and QEMU children were reaped first. Keep
            // ports reserved through failed close and supervisor recovery.
            fixture.profiles.close()?;
            self.network_fixture = None;
        }
        Ok(())
    }
}
impl Drop for LivePool {
    fn drop(&mut self) {
        if (!self.live.is_empty()
            || !self.failed_cleanup.is_empty()
            || self.fixed_shell.as_ref().is_some_and(|b| b.poisoned())
            || self.network_fixture.is_some())
            && self.shutdown_all().is_err()
        {
            std::process::exit(1);
        }
    }
}

include!("network_live_fixture.rs");
include!("management_diagnostics/live_owner.rs");

fn dynamic_worktree_command(writable: bool, skills: bool) -> Result<String> {
    let script = if skills {
        DYNAMIC_WORKTREE_PROBE.replacen("print('LYRA_DYNAMIC_BASE_OPEN',flush=True)", DYNAMIC_SKILL_OPEN, 1)
            .replacen("# Owner sends fixed receipt only after exact host tombstone.", DYNAMIC_SKILL_REVOKE, 1)
            .replacen("os.close(fd);print('LYRA_DYNAMIC_REVOKED_DENIED',flush=True)", "assert os.path.ismount(skillroot) and os.pread(skillfd,99,0)==b'fixture\\x00\\xffbinary'\nos.close(skillfd)\nos.close(fd);print('LYRA_DYNAMIC_REVOKED_DENIED',flush=True)", 1)
    } else {
        DYNAMIC_WORKTREE_PROBE.to_owned()
    };
    let script = format!(
        "WRITABLE={}\n{script}",
        if writable { "True" } else { "False" }
    );
    // Reuse the existing bounded native zlib/base64 encoding for this
    // literal trusted probe. No change to 2048-character console limit.
    let encoded = crate::qmp_registry::ssh_ready::encode_fixed_console_payload(&script)?;
    let command = format!(
        "python3 -c \"import base64,zlib;exec(zlib.decompress(base64.b64decode('{}')))\"\n",
        encoded
    );
    if command.chars().count() > 2048 {
        return Err(Error::Invalid);
    }
    Ok(command)
}
#[cfg(test)]
#[test]
fn dynamic_worktree_fixed_probe_obeys_native_console_limit() {
    for writable in [false, true] {
        for skills in [false, true] {
            let command = dynamic_worktree_command(writable, skills).unwrap();
            assert!(command.chars().count() <= 2048);
            assert!(command.starts_with("python3 -c \"import base64,zlib;"));
        }
    }
}
// Only fixed generated synthetic asset. The checkout witness retains
// both handles through independent owner transitions, then reopens skill
// after acknowledged re-enable. No arbitrary path or guest command.
const DYNAMIC_SKILL_OPEN: &str = r#"skillroot=projects+'/.lyra-skills'
skillpath=skillroot+'/native-skill-fixture/asset.bin'
assert os.path.ismount(skillroot)
try:os.open(skillpath,os.O_WRONLY|os.O_TRUNC)
except OSError as e:assert e.errno in (errno.EROFS,errno.EACCES)
else:raise AssertionError('not readonly skill')
skillfd=os.open(skillpath,os.O_RDONLY)
assert os.pread(skillfd,99,0)==b'fixture\x00\xffbinary'
print('LYRA_DYNAMIC_BASE_OPEN',flush=True)"#;
const DYNAMIC_SKILL_REVOKE: &str = r#"print('LYRA_DYNAMIC_SKILL_READY',flush=True)
deadline=time.monotonic()+35
while time.monotonic()<deadline:
 if 'native-skill-fixture' not in os.listdir(skillroot):break
 time.sleep(.1)
else:raise AssertionError('skill did not revoke')
assert not os.path.exists(skillpath)
try:os.pread(skillfd,99,0)
except OSError as e:assert e.errno in (errno.ENOENT,errno.ESTALE,errno.EIO,errno.EBUSY)
else:raise AssertionError('old skill fd not revoked')
os.close(skillfd)
assert os.pread(fd,99,0)==b'base' and os.pread(w,99,0)==(b'LOST' if WRITABLE else b'base')
print('LYRA_DYNAMIC_SKILL_REVOKED_OK',flush=True)
deadline=time.monotonic()+35
while time.monotonic()<deadline:
 if 'native-skill-fixture' in os.listdir(skillroot):break
 time.sleep(.1)
else:raise AssertionError('skill did not reopen')
skillfd=os.open(skillpath,os.O_RDONLY)
assert os.pread(skillfd,99,0)==b'fixture\x00\xffbinary'
print('LYRA_DYNAMIC_SKILL_REOPEN_OK',flush=True)
# Owner sends fixed receipt only after exact host tombstone."#;

// Synthetic fixed acceptance: retain an existing base FD across actual
// catalog refresh; only the assigned linked checkout becomes visible.
// The writer dirties the checkout and never flushes after revoke.
const DYNAMIC_WORKTREE_PROBE: &str = r#"import os,errno,time
projects='/home/ubuntu/projects'
base=projects+'/project/public'
fd=os.open(base,os.O_RDWR if WRITABLE else os.O_RDONLY)
assert os.pread(fd,99,0)==b'base'
print('LYRA_DYNAMIC_BASE_OPEN',flush=True)
deadline=time.monotonic()+80
while time.monotonic()<deadline:
 names=[n for n in os.listdir(projects) if n.startswith('lyra-wt-') and os.path.ismount(projects+'/'+n)]
 if len(names)==1:break
 assert len(names)<=1;time.sleep(.1)
else:raise AssertionError('assigned checkout not mounted')
root=projects+'/'+names[0]
assert os.pread(fd,99,0)==b'base'
print('LYRA_DYNAMIC_OLD_HANDLE_OK',flush=True)
assert open(root+'/public','rb').read()==b'base'
for n in ('.git','.env','hidden.txt'):assert not os.path.exists(root+'/'+n)
print('LYRA_DYNAMIC_FILTERS_OK',flush=True)
shared=projects+'/project/shared.txt'
if WRITABLE:
 h=os.open(shared,os.O_RDWR);assert os.pwrite(h,b'SHARED',0)==6;os.fsync(h);os.close(h)
 w=os.open(root+'/public',os.O_RDWR)
 assert os.pwrite(w,b'AAAA',0)==4;os.fsync(w)
 assert os.pwrite(w,b'LOST',0)==4
 assert os.pread(w,99,0)==b'LOST'
 print('LYRA_DYNAMIC_DIRTY_READY',flush=True)
else:
 assert open(shared,'rb').read()==b'SHARED'
 print('LYRA_DYNAMIC_SHARED_OK',flush=True)
 try:os.open(root+'/public',os.O_RDWR)
 except OSError as e:assert e.errno in (errno.EROFS,errno.EACCES)
 else:raise AssertionError('checkout not readonly')
 # Retain this independent live read-only checkout FD; relay restart
 # needs a separate transport-lifecycle acceptance fixture.
 w=os.open(root+'/public',os.O_RDONLY);assert os.pread(w,99,0)==b'base'
 print('LYRA_DYNAMIC_READONLY_OK',flush=True)
# Owner sends fixed receipt only after exact host tombstone. Every
# old-FD test must return promptly with a denial, never just hang.
assert input().strip()=='LYRA_DYNAMIC_REVOKE_NOW'
import threading,json
out=[]
def attempt():
 ops=[lambda:os.pread(w,99,0)]
 if WRITABLE:ops += [lambda:os.pwrite(w,b'BAD!',0),lambda:os.fsync(w)]
 for op in ops:
  try:op()
  except OSError as e:out.append(e.errno in (errno.EACCES,errno.EIO,errno.ENOTCONN,errno.ESTALE,errno.ENOENT))
  else:out.append(False)
t=threading.Thread(target=attempt,daemon=True);t.start();t.join(4)
assert out==[True]*(3 if WRITABLE else 1)
# The relay refresh removes the exact optional mount and its map row.
deadline=time.monotonic()+8
while time.monotonic()<deadline:
 if not os.path.ismount(root) and names[0] not in json.load(open('/run/lyra-projects.json')):break
 time.sleep(.1)
else:raise AssertionError('revoked mount still visible')
assert not os.path.exists(root+'/public') and os.pread(fd,99,0)==b'base'
if WRITABLE:
 h=os.open(shared,os.O_RDWR);assert os.pwrite(h,b'SHARED2',0)==7;os.fsync(h);os.close(h)
try:os.close(w)
except OSError:pass
os.close(fd);print('LYRA_DYNAMIC_REVOKED_DENIED',flush=True);print('LYRA_DYNAMIC_REVOKED_OK',flush=True)
"#;

// The synthetic data fixture is generated entirely by the acceptance test.
// This static command cannot read or execute outside the admitted mount.
const RAW_FIXTURE_PROBE: &str = r#"import os,ctypes,errno
r='/home/ubuntu/projects/project/'
assert os.path.ismount(r)
p=r+'public'
assert open(p,'rb').read()==b'original'
assert not os.path.exists(r+'.env')
a=os.open(p,os.O_RDWR);b=os.open(p,os.O_RDWR)
os.pwrite(a,b'first',0);os.pwrite(b,b'stale',0);os.fsync(a)
try:
 os.fsync(b)
except OSError as e:assert e.errno==errno.EBUSY
else:raise AssertionError('stale writer')
os.close(a)
try:os.close(b)
except OSError as e:assert e.errno==errno.EBUSY
a=os.open(r+'stage',os.O_RDWR);os.pwrite(a,b'one',0);os.fsync(a)
os.rename(r+'stage',r+'destination');os.pwrite(a,b'two',3);os.fsync(a);os.close(a)
assert open(r+'destination','rb').read()==b'onetwo'
d=r+'folder';os.mkdir(d);p=d+'/fresh';q=d+'/winner';z=d+'/absent'
with open(p,'xb') as f:f.write(b'created')
with open(q,'xb') as f:f.write(b'winner')
os.chmod(p,0o640)
rename=ctypes.CDLL(None,use_errno=True).renameat2
assert rename(-100,os.fsencode(p),-100,os.fsencode(q),1)==-1 and ctypes.get_errno()==errno.EEXIST
assert rename(-100,os.fsencode(p),-100,os.fsencode(z),1)==0
assert open(q,'rb').read()==b'winner' and open(z,'rb').read()==b'created'
os.unlink(z);os.unlink(q);os.rmdir(d)
print('LYRA_RAW_FILE_OK',flush=True)
"#;

const BRIDGE_FIXTURE_PROBE: &str = r#"import os,json,select,time
fd=os.open('/dev/virtio-ports/org.lyra.host',os.O_RDWR)
def exchange(id,extra=None):
    data={'id':id,'project':PROJECT,'cwd':'.','command':MOCK}
    if extra:data.update(extra)
    wire=json.dumps(data).encode()+b'\n'
    while wire:
        n=os.write(fd,wire);assert n>0;wire=wire[n:]
    result=bytearray();deadline=time.monotonic()+80
    while b'\n' not in result:
        left=deadline-time.monotonic();assert left>0 and select.select([fd],[],[],left)[0]
        block=os.read(fd,4096);assert block;result.extend(block);assert len(result)<=4096
    reply=json.loads(result);assert reply['id']==id and not reply['truncated'];return reply
assert exchange('a'*32)['exit']==0
assert exchange('b'*32)['exit']==126
assert exchange('c'*32,{'kind':'mcp-call'})['exit']==126
os.close(fd)
print('LYRA_NATIVE_BRIDGE_OK',flush=True)
"#;

// Guest sends only the same fixed compiled command or intentionally invalid
// marker; actual owner denial, approval, then no-clobber denial.
const FIXED_SHELL_PROBE: &str = r#"import os,json,select,time
fd=os.open('/dev/virtio-ports/org.lyra.host',os.O_RDWR)
def exchange(id,extra=None):
 data={'id':id,'project':PROJECT,'cwd':'.','command':MOCK}
 if extra:data.update(extra)
 wire=json.dumps(data).encode()+b'\n'
 while wire:
  n=os.write(fd,wire);assert n>0;wire=wire[n:]
 result=bytearray();deadline=time.monotonic()+80
 while b'\n' not in result:
  left=deadline-time.monotonic();assert left>0 and select.select([fd],[],[],left)[0]
  block=os.read(fd,4096);assert block;result.extend(block);assert len(result)<=4096
 reply=json.loads(result);assert reply['id']==id and not reply['truncated'];return reply
assert exchange('a'*32,{'kind':'mcp-call'})['exit']==126
assert exchange('b'*32)['exit']==126
r=exchange('c'*32);assert r['exit']==0 and r['stdout']=='native-owner-shell-fixture\n' and r['stderr']==''
assert exchange('d'*32)['exit']==126
os.close(fd);print('LYRA_FIXED_SHELL_OK',flush=True)
"#;

// Fixed literal, no command parameters or remote connection. The owner
// disables the exact generated skill after the guest's ready receipt.
const SKILL_FIXTURE_PROBE: &str = r#"import os,errno,time
r='/home/ubuntu/projects/.lyra-skills'
k='native-skill-fixture';p=r+'/'+k+'/asset.bin'
assert os.path.ismount(r) and os.listdir(r)==[k]
assert open('/home/ubuntu/projects/project/raw.txt','rb').read()==b'raw-project'
assert open(r+'/'+k+'/SKILL.md','rb').read().endswith(b'fixture\n')
try:os.open(p,os.O_WRONLY|os.O_TRUNC)
except OSError as e:assert e.errno in (errno.EROFS,errno.EACCES)
else:raise AssertionError('not read-only')
h=os.open(p,os.O_RDONLY)
assert os.pread(h,99,0)==b'fixture\x00\xffbinary'
print('LYRA_SKILL_FD_READY',flush=True)
time.sleep(2)
deadline=time.monotonic()+25
while time.monotonic()<deadline:
 try:
  if k not in os.listdir(r):
   break
 except OSError:pass
 time.sleep(.1)
else:raise AssertionError('directory did not revoke')
try:os.pread(h,99,0)
except OSError as e:assert e.errno in (errno.ENOENT,errno.ESTALE,errno.EIO,errno.EBUSY)
else:raise AssertionError('old fd leaked')
assert not os.path.exists(p)
os.close(h)
print('LYRA_SKILL_REVOKED_OK',flush=True)
"#;

/// Only the exact synthetic approved project root is used to calculate
/// expected hashes for fixed binary/near-boundary witnesses. Never read
/// the actual sentinel files on the host or pass the root into the guest
/// command. No extra path mapping, caller content, or identity metadata.
// Compiled synthetic witness. Both project paths are fixed fixture
// mount names; no real user path, commands or bytes from the request.
const MULTI_RAW_FIXTURE_PROBE: &str = r#"from pathlib import Path
import errno
rw=Path('/home/ubuntu/projects/project-rw')
ro=Path('/home/ubuntu/projects/project-ro')
assert (rw/'public').read_bytes()==b'rw-original'
assert (ro/'public').read_bytes()==b'ro-original'
assert not (rw/'ignored.txt').exists()
assert (ro/'ignored.txt').read_bytes()==b'ro-visible'
assert not (rw/'.env').exists() and not (ro/'.env').exists()
(rw/'public').write_bytes(b'rw-updated')
(rw/'guest-created').write_bytes(b'created')
for p in (ro/'public',ro/'guest-created'):
    try:p.write_bytes(b'forbidden')
    except OSError as e:assert e.errno in (errno.EROFS,errno.EACCES,errno.EPERM)
    else:raise AssertionError('read-only accepted write')
assert (ro/'public').read_bytes()==b'ro-original'
assert not (ro/'guest-created').exists()
assert (rw/'public').read_bytes()==b'rw-updated'
print('LYRA_MULTI_RAW_FILE_OK')
"#;
fn combined_path_witness(root: &Path) -> Result<String> {
    use sha2::{Digest, Sha256};
    use std::os::unix::ffi::OsStrExt;
    let host = root.as_os_str().as_bytes();
    let binary = [b"\0\xfffixture:".as_slice(), host, b"/binary\n"].concat();
    let near = [b"root=".as_slice(), host, b"-sibling/file\n"].concat();
    let binary_sha = crate::hex(&Sha256::digest(binary));
    let near_sha = crate::hex(&Sha256::digest(near));
    let end = "print('LYRA_PROJECT_PATH_OK',flush=True)\n";
    let prefix = PATH_FIXTURE_PROBE.strip_suffix(end).ok_or(Error::Invalid)?;
    Ok(format!("{prefix}import hashlib\nassert hashlib.sha256(open(r+'/binary','rb').read()).hexdigest()=='{binary_sha}'\nassert hashlib.sha256(open(r+'/near-boundary','rb').read()).hexdigest()=='{near_sha}'\n{end}"))
}

#[cfg(test)]
mod combined_path_witness_tests {
    use super::*;
    #[test]
    fn fixed_binary_boundary_witness_does_not_embed_synthetic_host_root() {
        let path = Path::new("/synthetic/fixture/project");
        let command = combined_path_witness(path).unwrap();
        assert!(!command.contains(path.to_str().unwrap()));
        assert!(command.contains("open(r+'/binary','rb')"));
        assert!(command.contains("open(r+'/near-boundary','rb')"));
        assert_eq!(command.matches("LYRA_PROJECT_PATH_OK").count(), 1);
        assert!(command.ends_with("print('LYRA_PROJECT_PATH_OK',flush=True)\n"));
        assert!(command.starts_with(
            PATH_FIXTURE_PROBE
                .strip_suffix("print('LYRA_PROJECT_PATH_OK',flush=True)\n")
                .unwrap()
        ));
    }
}
// Literal guest mount reference only; physical fixture root is never sent
// to this command or derived from ambient host identity.
const PATH_FIXTURE_PROBE: &str = r#"import os,errno
r='/home/ubuntu/projects/project';g=r.encode()
assert os.path.ismount(r)
p=r+'/projected'
expected=b'root='+g+b'/file\n' + b'literal='+g+b'/keep\n'
h=os.open(p,os.O_RDWR)
assert os.fstat(h).st_size==len(expected)
assert os.pread(h,200,0)==expected and os.pread(h,9,6)==expected[6:15]
os.pwrite(h,b'extra\n',len(expected));os.fsync(h)
assert os.pread(h,200,0)==expected+b'extra\n'
os.close(h)
p=r+'/save';s=r+'/stage'
data=b'config='+g+b'/target\nnew\n'
h=os.open(s,os.O_CREAT|os.O_RDWR,0o600);os.write(h,data);os.fsync(h)
os.rename(s,p);os.pwrite(h,b'tail\n',len(data));os.fsync(h);os.close(h)
assert open(p,'rb').read()==data+b'tail\n'
p=r+'/ambiguous';s=r+'/bad-stage'
first=b'first='+g+b'/x\n';literal=b'literal='+g+b'/x\n'
with open(s,'xb') as f:f.write(literal+first)
try:os.rename(s,p)
except OSError as e:assert e.errno==errno.EINVAL
else:raise AssertionError('ambiguous inverse')
assert open(p,'rb').read()==first+literal
with open(r+'/new-literal','xb') as f:f.write(g+b'/new')
assert open(r+'/unmapped','rb').read()==b'/fixture/unmapped/not-mounted'
print('LYRA_PROJECT_PATH_OK',flush=True)
"#;

#[path = "vm_restart.rs"]
mod restart;
