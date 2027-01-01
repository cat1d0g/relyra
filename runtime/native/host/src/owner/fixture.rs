//! Explicit disposable, single-process owner integration. All supported
//! operations use the existing `/api/project` owner capability and same native
//! state/VM service. Live resource modes require explicit private fixture
//! admission; only the resources fixture has synthetic shell pairing.
use super::{
    live_bridge::{FixedDesktopHandle, FixtureDesktopSession, PaseoShellAuthority},
    management_diagnostics::{
        bundle_status, guest_status::ToolGroup, project_preview::PreparedPreview,
    },
    vm_pool::{CombinedMountFixture, CreateVm, HardwareChange, LivePool, ReviewedRelay, VmPool},
    vm_store::{Hardware, Network, Profile, VmStore},
};
use crate::desktop_authority::{DesktopPermit, LocalGate, OwnerPermit};
use crate::{
    error::{Error, Result},
    qmp_registry::{DirectSupervisor, Registry},
    state::{overlap, StateRoot},
};
use lyra_runtime_core::HostTarget;
use serde_json::{json, Value};
use std::{
    fs::{self, File, OpenOptions},
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    sync::Arc,
};
const UNPORTED: Error =
    Error::Project("Staged native owner: live VM and agent operations are not available");
const FIXTURE_ERROR: Error =
    Error::Project("Native owner fixture requires an isolated disposable root and its supervisor");

fn private_dir(p: &Path) -> Result<fs::Metadata> {
    let m = fs::symlink_metadata(p)?;
    if !m.is_dir()
        || m.uid() != unsafe { libc::getuid() }
        || m.mode() & 0o077 != 0
        || p.canonicalize()? != p
    {
        return Err(FIXTURE_ERROR);
    }
    Ok(m)
}
/// This deliberately rejects any production state root even with forged CLI
/// strings. The opt-in normal launcher supplies an already-held, inherited
/// exact supervisor lock and its actual parent/session relationship.
pub(crate) fn fixture_root(root: &Path, protected: &Path) -> Result<()> {
    if root.file_name().and_then(|v| v.to_str()) != Some("state") || overlap(root, protected)? {
        return Err(FIXTURE_ERROR);
    }
    let fixture = root.parent().ok_or(FIXTURE_ERROR)?;
    if !fixture
        .file_name()
        .and_then(|v| v.to_str())
        .is_some_and(|s| s.starts_with("lyra-native-owner-fixture-"))
        || fixture.parent() != Some(std::env::temp_dir().canonicalize()?.as_path())
        || std::env::var_os("LYRA_NATIVE_OWNER_FIXTURE_ROOT")
            .as_deref()
            .map(Path::new)
            != Some(fixture)
    {
        return Err(FIXTURE_ERROR);
    }
    private_dir(fixture)?;
    private_dir(root)?;
    Ok(())
}
pub(crate) fn fixture_paths(root: &Path, protected: &Path, assets: &Path) -> Result<()> {
    fixture_root(root, protected)?;
    let runtime = assets.parent().ok_or(FIXTURE_ERROR)?;
    if assets.file_name().and_then(|v| v.to_str()) != Some("ui")
        || !runtime.starts_with(root.join("host-runtime"))
    {
        return Err(FIXTURE_ERROR);
    }
    private_dir(runtime)?;
    private_dir(assets)?;
    Ok(())
}

pub(crate) fn guard(root: &Path, protected: &Path, assets: &Path) -> Result<File> {
    fixture_paths(root, protected, assets)?;
    inherited_guard(root)
}
pub(crate) use super::local::encode_base64;
use super::local::inherited_guard;
pub(super) fn reviewed_relay(assets: &Path) -> Result<ReviewedRelay> {
    // Fixed private snapshot asset emitted by the existing reviewed offline
    // relay-release gate in the normal launcher. Never supplied by HTTP.
    let path = assets
        .parent()
        .ok_or(FIXTURE_ERROR)?
        .join("native/owner-fixture-relay.json");
    private_dir(path.parent().ok_or(FIXTURE_ERROR)?)?;
    let before = fs::symlink_metadata(&path)?;
    if !before.is_file()
        || before.nlink() != 1
        || before.uid() != unsafe { libc::getuid() }
        || before.mode() & 0o077 != 0
        || before.len() > 4 * 1024 * 1024
    {
        return Err(FIXTURE_ERROR);
    }
    let mut f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&path)?;
    let opened = f.metadata()?;
    if (opened.dev(), opened.ino(), opened.len()) != (before.dev(), before.ino(), before.len()) {
        return Err(FIXTURE_ERROR);
    }
    let mut bytes = Vec::new();
    (&mut f).take(4 * 1024 * 1024 + 1).read_to_end(&mut bytes)?;
    let after = f.metadata()?;
    if bytes.len() as u64 != before.len()
        || (
            after.dev(),
            after.ino(),
            after.len(),
            after.mtime(),
            after.mtime_nsec(),
        ) != (
            opened.dev(),
            opened.ino(),
            opened.len(),
            opened.mtime(),
            opened.mtime_nsec(),
        )
    {
        return Err(FIXTURE_ERROR);
    }
    let current = fs::symlink_metadata(&path)?;
    if (current.dev(), current.ino()) != (before.dev(), before.ino()) {
        return Err(FIXTURE_ERROR);
    }
    let value = crate::strict_json::parse(&bytes).map_err(|_| FIXTURE_ERROR)?;
    if !shape(&value, &["encoded", "version"], &[]) {
        return Err(FIXTURE_ERROR);
    }
    ReviewedRelay::from_reviewed_release(
        text(&value["encoded"])?.into(),
        text(&value["version"])?.into(),
    )
}
fn text(v: &Value) -> Result<&str> {
    v.as_str().ok_or(Error::Invalid)
}
fn boolean(v: &Value) -> Result<bool> {
    v.as_bool().ok_or(Error::Invalid)
}
fn integer(v: &Value) -> Result<u32> {
    v.as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .ok_or(Error::Invalid)
}
fn shape(v: &Value, req: &[&str], opt: &[&str]) -> bool {
    v.as_object().is_some_and(|o| {
        req.iter().all(|k| o.contains_key(*k))
            && o.keys()
                .all(|k| req.contains(&k.as_str()) || opt.contains(&k.as_str()))
    })
}
fn must(v: &Value, req: &[&str], opt: &[&str]) -> Result<()> {
    if shape(v, req, opt) {
        Ok(())
    } else {
        Err(Error::Invalid)
    }
}
fn network(data: &Value) -> Result<Network> {
    let mode = data
        .get("network")
        .map(text)
        .transpose()?
        .unwrap_or("offline");
    let socks = data.get("socks").filter(|v| !v.is_null());
    match (mode, socks) {
        ("offline", None) => Network::requested(json!("offline")),
        ("socks5", Some(s)) => Network::requested(json!({"socks5":text(s)?})),
        _ => Err(Error::Invalid),
    }
}
fn requested_hardware(data: &Value, create: bool) -> Result<HardwareChange> {
    let profile = data
        .get("profile")
        .cloned()
        .map(Profile::parse)
        .transpose()?;
    let memory = data.get("memory").map(integer).transpose()?.unwrap_or(4096);
    let cpus = data.get("cpus").map(integer).transpose()?;
    let region = data.get("region").map(text).transpose()?.map(str::to_owned);
    let ssh = data.get("ssh").map(boolean).transpose()?.unwrap_or(false);
    let bridge = data
        .get(if create { "host_bridge" } else { "bridge" })
        .map(boolean)
        .transpose()?
        .unwrap_or(false);
    Ok(HardwareChange {
        memory,
        cpus,
        region,
        ssh,
        bridge,
        profile,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum FixtureMode {
    Stopped,
    StoppedPickerFixture,
    StoppedConsoleFixture,
    OfflineLive,
    OfflineRestartFixture,
    OfflineRawFixture,
    OfflineDynamicWorktreeFixture,
    OfflineDynamicWorktreeSkillsFixture,
    OfflineResourcesFixture,
    OfflineFixedShellFixture,
    OfflineSkillsFixture,
    OfflinePathFixture,
    OfflineSshFixture,
    OfflineNetworkFixture,
    OfflineCombinedFixture,
    OfflineCombinedRawFixture,
    OfflineCombinedPathFixture,
    OfflineCombinedMultiRawFixture,
    OfflineCombinedMultiRawSkillsFixture,
    OfflineManagementFixture,
    OfflineStatusFixture,
    OfflineArchiveFixture,
    OfflineLiveConsoleFixture,
    OfflineObservationFixture,
}
impl FixtureMode {
    pub(crate) fn parse(value: Option<&std::ffi::OsStr>) -> Result<Self> {
        match value.and_then(|v| v.to_str()) {
            None if value.is_none() => Ok(Self::Stopped),
            Some("stopped-picker-fixture") => Ok(Self::StoppedPickerFixture),
            Some("stopped-console-fixture") => Ok(Self::StoppedConsoleFixture),
            Some("offline-live") => Ok(Self::OfflineLive),
            Some("offline-live-restart-fixture") => Ok(Self::OfflineRestartFixture),
            Some("offline-live-raw-fixture") => Ok(Self::OfflineRawFixture),
            Some("offline-live-dynamic-worktree-fixture") => {
                Ok(Self::OfflineDynamicWorktreeFixture)
            }
            Some("offline-live-dynamic-worktree-skills-fixture") => {
                Ok(Self::OfflineDynamicWorktreeSkillsFixture)
            }
            Some("offline-live-resources-fixture") => Ok(Self::OfflineResourcesFixture),
            Some("offline-live-fixed-shell-fixture") => Ok(Self::OfflineFixedShellFixture),
            Some("offline-live-skills-fixture") => Ok(Self::OfflineSkillsFixture),
            Some("offline-live-path-fixture") => Ok(Self::OfflinePathFixture),
            Some("offline-live-ssh-fixture") => Ok(Self::OfflineSshFixture),
            Some("offline-live-network-fixture") => Ok(Self::OfflineNetworkFixture),
            Some("offline-live-combined-fixture") => Ok(Self::OfflineCombinedFixture),
            Some("offline-live-combined-raw-fixture") => Ok(Self::OfflineCombinedRawFixture),
            Some("offline-live-combined-path-fixture") => Ok(Self::OfflineCombinedPathFixture),
            Some("offline-live-combined-multi-raw-fixture") => {
                Ok(Self::OfflineCombinedMultiRawFixture)
            }
            Some("offline-live-combined-multi-raw-skills-fixture") => {
                Ok(Self::OfflineCombinedMultiRawSkillsFixture)
            }
            Some("offline-live-management-fixture") => Ok(Self::OfflineManagementFixture),
            Some("offline-live-status-fixture") => Ok(Self::OfflineStatusFixture),
            Some("offline-live-archive-stream-fixture") => Ok(Self::OfflineArchiveFixture),
            Some("offline-live-console-input-fixture") => Ok(Self::OfflineLiveConsoleFixture),
            Some("offline-live-observation-fixture") => Ok(Self::OfflineObservationFixture),
            _ => Err(Error::Invalid),
        }
    }
    fn live(self) -> bool {
        !matches!(
            self,
            Self::Stopped | Self::StoppedPickerFixture | Self::StoppedConsoleFixture
        )
    }
    pub(crate) fn picker_fixture(self) -> bool {
        self == Self::StoppedPickerFixture
    }
    pub(crate) fn console_fixture(self) -> bool {
        self == Self::StoppedConsoleFixture
    }
    pub(crate) fn restart_fixture(self) -> bool {
        self == Self::OfflineRestartFixture
    }
    fn raw(self) -> bool {
        matches!(
            self,
            Self::OfflineRawFixture
                | Self::OfflineDynamicWorktreeFixture
                | Self::OfflineDynamicWorktreeSkillsFixture
                | Self::OfflineResourcesFixture
                | Self::OfflineFixedShellFixture
                | Self::OfflineSkillsFixture
                | Self::OfflinePathFixture
                | Self::OfflineObservationFixture
                | Self::OfflineCombinedRawFixture
                | Self::OfflineCombinedPathFixture
                | Self::OfflineCombinedMultiRawFixture
                | Self::OfflineCombinedMultiRawSkillsFixture
        )
    }
    pub(crate) fn dynamic_worktree(self) -> bool {
        matches!(
            self,
            Self::OfflineDynamicWorktreeFixture | Self::OfflineDynamicWorktreeSkillsFixture
        )
    }
    fn path_fixture(self) -> bool {
        matches!(
            self,
            Self::OfflinePathFixture | Self::OfflineCombinedPathFixture
        )
    }
    fn skills(self) -> bool {
        matches!(
            self,
            Self::OfflineSkillsFixture
                | Self::OfflineCombinedMultiRawSkillsFixture
                | Self::OfflineDynamicWorktreeSkillsFixture
        )
    }
    pub(crate) fn resources(self) -> bool {
        matches!(
            self,
            Self::OfflineResourcesFixture | Self::OfflineFixedShellFixture
        )
    }
    pub(crate) fn network_fixture(self) -> bool {
        matches!(
            self,
            Self::OfflineNetworkFixture
                | Self::OfflineCombinedFixture
                | Self::OfflineCombinedRawFixture
                | Self::OfflineCombinedPathFixture
                | Self::OfflineCombinedMultiRawFixture
                | Self::OfflineCombinedMultiRawSkillsFixture
        )
    }
    pub(crate) fn combined_fixture(self) -> bool {
        matches!(
            self,
            Self::OfflineCombinedFixture
                | Self::OfflineCombinedRawFixture
                | Self::OfflineCombinedPathFixture
                | Self::OfflineCombinedMultiRawFixture
                | Self::OfflineCombinedMultiRawSkillsFixture
        )
    }
    pub(crate) fn combined_raw_fixture(self) -> bool {
        self == Self::OfflineCombinedRawFixture
    }
    pub(crate) fn combined_path_fixture(self) -> bool {
        self == Self::OfflineCombinedPathFixture
    }
    pub(crate) fn combined_multi_raw_fixture(self) -> bool {
        matches!(
            self,
            Self::OfflineCombinedMultiRawFixture | Self::OfflineCombinedMultiRawSkillsFixture
        )
    }
    fn combined_mount_fixture(self) -> Option<CombinedMountFixture> {
        match self {
            Self::OfflineCombinedRawFixture => Some(CombinedMountFixture::Raw),
            Self::OfflineCombinedPathFixture => Some(CombinedMountFixture::ProjectPath),
            Self::OfflineCombinedMultiRawFixture => Some(CombinedMountFixture::MultiRaw),
            Self::OfflineCombinedMultiRawSkillsFixture => {
                Some(CombinedMountFixture::MultiRawSkills)
            }
            _ => None,
        }
    }
    pub(crate) fn requires_gateway(self) -> bool {
        self.resources() || self.network_fixture()
    }
    fn no_projects(self) -> bool {
        (self.ssh_fixture() || self.network_fixture()) && self.combined_mount_fixture().is_none()
    }
    pub(crate) fn observation_fixture(self) -> bool {
        self == Self::OfflineObservationFixture
    }
    pub(crate) fn live_console_fixture(self) -> bool {
        self == Self::OfflineLiveConsoleFixture
    }
    fn archive_fixture(self) -> bool {
        self == Self::OfflineArchiveFixture
    }
    pub(crate) fn status_fixture(self) -> bool {
        self == Self::OfflineStatusFixture
    }
    pub(crate) fn management_fixture(self) -> bool {
        self == Self::OfflineManagementFixture
    }
    pub(crate) fn ssh_fixture(self) -> bool {
        matches!(
            self,
            Self::OfflineSshFixture
                | Self::OfflineManagementFixture
                | Self::OfflineCombinedFixture
                | Self::OfflineCombinedRawFixture
                | Self::OfflineCombinedPathFixture
                | Self::OfflineCombinedMultiRawFixture
                | Self::OfflineCombinedMultiRawSkillsFixture
                | Self::OfflineStatusFixture
                | Self::OfflineArchiveFixture
        )
    }
    pub(crate) fn fixed_shell(self) -> bool {
        self == Self::OfflineFixedShellFixture
    }
}

pub(crate) struct FixtureOwner {
    verified_bundle: bool,
    runtime: super::runtime_owner::RuntimeOwner,
    mode: FixtureMode,
    desktop: Option<Arc<FixtureDesktopSession>>,
    status_asset: Option<crate::release_bundle::ReviewedStatusFilter>,
}
impl FixtureOwner {
    pub(crate) fn open(
        root: Arc<StateRoot>,
        home: &Path,
        protected: &Path,
        assets: &Path,
        guard: File,
        mode: FixtureMode,
        admission: FixtureBundleAdmission,
    ) -> Result<Self> {
        let FixtureBundleAdmission {
            verified_bundle,
            shell_pin,
            status_asset,
        } = admission;
        if mode.status_fixture() != status_asset.is_some() {
            return Err(FIXTURE_ERROR);
        }
        let relay = reviewed_relay(assets)?;
        let target = HostTarget::current().map_err(Error::Project)?;
        let _binary = crate::binary(&target)?;
        let store = VmStore::new(
            root.clone(),
            home.to_owned(),
            vec![
                protected.to_owned(),
                assets.parent().ok_or(FIXTURE_ERROR)?.to_owned(),
            ],
            !mode.live() || mode.skills(),
            false,
        )?;
        let mut pool = LivePool::from_stopped_pool(
            VmPool::load(store, Registry::default())?,
            DirectSupervisor::from_fixture(&root, guard)?,
        )?;
        if mode.ssh_fixture() && !mode.combined_fixture() {
            pool = pool.with_ssh_fixture()?;
        }
        if mode.network_fixture() {
            pool = pool.with_network_fixture(
                assets.parent().ok_or(FIXTURE_ERROR)?.join("gateway"),
                mode.combined_fixture(),
                mode.combined_mount_fixture(),
            )?;
        }
        if mode.combined_multi_raw_fixture() {
            pool = pool.with_multi_raw_fixture()?;
        } else if mode.raw() {
            pool = pool.with_raw_fixture()?;
        }
        if mode.dynamic_worktree() {
            pool = pool.with_dynamic_worktree_fixture()?;
        }
        if mode.skills() {
            pool = pool.with_skills_fixture()?;
        }
        if mode.path_fixture() {
            pool = pool.with_path_fixture()?;
        }
        if mode.resources() {
            pool = pool.with_resources_fixture(
                assets.parent().ok_or(FIXTURE_ERROR)?.join("gateway"),
                home.to_owned(),
            )?;
        }
        if mode.fixed_shell() {
            pool = pool.with_fixed_shell(
                assets.parent().ok_or(FIXTURE_ERROR)?,
                shell_pin.ok_or(FIXTURE_ERROR)?,
            )?;
        } else if shell_pin.is_some() {
            return Err(FIXTURE_ERROR);
        }
        let desktop = None;
        let runtime = super::runtime_owner::RuntimeOwner::new(
            root,
            home.to_owned(),
            protected.to_owned(),
            pool,
            relay,
            target,
            mode == FixtureMode::Stopped,
        )?;
        Ok(Self {
            runtime,
            verified_bundle,
            status_asset,
            mode,
            desktop,
        })
    }
    pub(crate) fn bind_desktop(&mut self, gate: &LocalGate) -> Result<()> {
        if self.mode.live_console_fixture() {
            self.runtime.pool.bind_live_console_fixture(gate.clone())?;
        }
        if self.mode.resources() {
            if self.desktop.is_some() {
                return Err(Error::Invalid);
            }
            self.desktop = Some(Arc::new(FixtureDesktopSession::new(gate)?));
        }
        Ok(())
    }
    pub(crate) fn desktop_available(&self) -> bool {
        self.desktop.is_some()
    }
    pub(crate) fn fixed_shell_answer(&self, data: &Value) -> bool {
        self.mode.fixed_shell() && data["op"] == "answer"
    }
    pub(crate) fn fixed_desktop(
        &self,
        permit: &DesktopPermit,
        presented: &str,
        data: &Value,
    ) -> Result<Option<(Arc<FixtureDesktopSession>, FixedDesktopHandle)>> {
        let Some(auth) = &self.desktop else {
            return Ok(None);
        };
        if !self.fixed_shell_answer(data)
            || auth
                .authorized(permit)
                .with_authenticated_shell(presented, || ())
                .is_none()
        {
            return Ok(None);
        }
        let vm = text(&data["vm"])?;
        Ok(Some((auth.clone(), self.runtime.pool.fixed_desktop(vm)?)))
    }
    pub(crate) fn desktop_operation(
        &self,
        permit: &DesktopPermit,
        presented: &str,
        data: Value,
    ) -> Result<(u16, Value)> {
        let Some(auth) = &self.desktop else {
            return Ok((403, json!({})));
        };
        if data == json!({"op":"pair"}) {
            return auth.pair(permit, presented);
        }
        self.runtime
            .pool
            .fixture_desktop_operation(&auth.authorized(permit), presented, data)
    }
    fn fixture_network(&self, data: &Value) -> Result<Network> {
        let n = network(data)?;
        if self.mode.network_fixture() {
            self.runtime.pool.check_network_fixture(&n)?;
        }
        if self.mode.ssh_fixture()
            && !self.mode.combined_fixture()
            && n.persisted() != b"\"offline\""
        {
            return Err(Error::Project(
                "Only disposable offline SSH network is allowed",
            ));
        }
        if self.mode.resources()
            && n.persisted() != Network::requested(json!({"socks5":"127.0.0.1:1"}))?.persisted()
        {
            return Err(Error::Project(
                "Only the fixed disabled synthetic gateway profile is allowed",
            ));
        }
        Ok(n)
    }
    fn fixture_hardware(&self, data: &Value, create: bool) -> Result<HardwareChange> {
        let h = requested_hardware(data, create)?;
        if self.mode.network_fixture()
            && ((!self.mode.combined_fixture() && h.ssh)
                || h.bridge
                || h.region.as_deref().is_some_and(|s| s != "utc")
                || h.profile.as_ref().is_some_and(|p| p != &Profile::default()))
        {
            return Err(Error::Project(
                "Only synthetic local gateway without other devices/bootstrap is allowed",
            ));
        }
        if self.mode.ssh_fixture() && (h.bridge || h.region.as_deref().is_some_and(|s| s != "utc"))
        {
            return Err(Error::Project("Unsupported offline SSH fixture device"));
        }
        if self.mode.resources()
            && (h.ssh || !h.bridge || h.region.as_deref().is_some_and(|s| s != "utc"))
        {
            return Err(Error::Project(
                "Only synthetic host bridge without SSH/bootstrap is allowed",
            ));
        }
        Ok(h)
    }
    fn qemu_catalog(&mut self) -> Result<Value> {
        let mut snapshot = self.runtime.catalog_snapshot()?;
        for (vm, observed) in snapshot.qemu["vms"]
            .as_array_mut()
            .ok_or(Error::Invalid)?
            .iter_mut()
            .zip(snapshot.evidence)
        {
            vm["fixture_file_channel"] = json!(observed.files);
            vm["fixture_bridge_channel"] = json!(observed.bridge);
            vm["fixture_gateway_disabled_ready"] = json!(observed.gateway);
            vm["fixture_skills_mounted"] = json!(observed.boot.skills_mounted);
            if self.mode.network_fixture() {
                vm["fixture_network"] = self.runtime.pool.network_fixture_view(&observed.name);
            }
            if self.mode.dynamic_worktree() {
                vm["fixture_dynamic_checkout"] = self
                    .runtime
                    .pool
                    .dynamic_checkout_view(&observed.name, &observed.boot);
            }
        }
        let mut result = snapshot.qemu;
        let diagnostics = json!({"staged_stopped_owner":!self.mode.live(),"staged_live_owner":self.mode.live(),"staged_raw_fixture_files":self.mode.raw(),"staged_dynamic_worktree_fixture":self.mode.dynamic_worktree(),"staged_dynamic_worktree_skills_fixture":self.mode==FixtureMode::OfflineDynamicWorktreeSkillsFixture,"staged_resources_fixture":self.mode.resources(),"staged_fixed_shell_fixture":self.mode.fixed_shell(),"staged_skills_fixture":self.mode.skills(),"staged_project_path_fixture":self.mode.path_fixture(),"staged_ssh_fixture":self.mode.ssh_fixture(),"staged_network_fixture":self.mode.network_fixture(),"staged_combined_fixture":self.mode.combined_fixture(),"staged_combined_raw_fixture":self.mode.combined_raw_fixture(),"staged_combined_path_fixture":self.mode.combined_path_fixture(),"staged_combined_multi_raw_fixture":self.mode.combined_multi_raw_fixture(),"staged_combined_multi_raw_skills_fixture":self.mode==FixtureMode::OfflineCombinedMultiRawSkillsFixture,"staged_management_fixture":self.mode.management_fixture(),"fixture_network_profiles":self.runtime.pool.network_fixture_profiles()?,"fixture_network_stats":self.runtime.pool.network_fixture_stats()});
        result
            .as_object_mut()
            .ok_or(Error::Invalid)?
            .extend(diagnostics.as_object().ok_or(Error::Invalid)?.clone());

        if self.mode.picker_fixture() {
            result["staged_picker_fixture"] = json!(true);
        }
        if self.mode.console_fixture() {
            result["staged_console_fixture"] = json!(true);
        }
        if self.mode.restart_fixture() {
            result["staged_restart_fixture"] = json!(true);
        }
        if self.mode.status_fixture() {
            result["staged_status_fixture"] = json!(true);
        }
        if self.mode.archive_fixture() {
            result["staged_archive_fixture"] = json!(true);
        }
        if self.mode.live_console_fixture() {
            result["staged_live_console_fixture"] = json!(true);
        }
        Ok(result)
    }
    pub(crate) fn picker_fixture(&self) -> bool {
        self.mode.picker_fixture()
    }
    pub(crate) fn console_fixture(&self) -> bool {
        self.mode.console_fixture()
    }
    fn catalog(&mut self) -> Result<Value> {
        let qemu = self.qemu_catalog()?;
        self.runtime.project_catalog(qemu)
    }
    pub(crate) fn prepare_preview(
        &mut self,
        data: Value,
        permit: OwnerPermit,
    ) -> Result<PreparedPreview> {
        if self.mode == FixtureMode::Stopped {
            return self.runtime.prepare_preview(data, permit);
        }
        if !self.mode.management_fixture() {
            return Err(UNPORTED);
        }
        must(&data, &["operation", "name", "project", "filters"], &[])?;
        if data["operation"] != "preview-share" || data["name"] != "" {
            return Err(Error::Invalid);
        }
        self.runtime.pool.prepare_management_preview(
            text(&data["project"])?,
            &data["filters"],
            &self.runtime.preview_gate,
        )
    }
    pub(crate) fn prepare_observation(
        &mut self,
        data: Value,
        _owner: OwnerPermit,
    ) -> Result<super::paseo_observation::fixture_admission::Pending> {
        use super::paseo_observation::fixture_admission::{Kind, Pending};
        if !self.mode.observation_fixture() {
            return Err(UNPORTED);
        }
        must(&data, &["operation", "name"], &[])?;
        let kind = Kind::operation(text(&data["operation"])?).ok_or(Error::Invalid)?;
        Pending::prepare(
            self.runtime
                .pool
                .fixture_observation_stamp(text(&data["name"])?, &self.runtime.home)?,
            kind,
        )
    }
    pub(crate) fn finish_observation(
        &mut self,
        completed: super::paseo_observation::fixture_admission::Completed,
    ) -> Result<Value> {
        if !self.mode.observation_fixture() {
            return Err(UNPORTED);
        }
        let stamp = self
            .runtime
            .pool
            .fixture_observation_stamp(completed.name(), &self.runtime.home)?;
        completed.finish(stamp)
    }
    pub(crate) fn live_console_fixture(&self) -> bool {
        self.mode.live_console_fixture()
    }
    pub(crate) fn prepare_live_console_input(
        &mut self,
        data: Value,
        owner_permit: &OwnerPermit,
    ) -> Result<
        crate::desktop_authority::console_input::InputTicket<crate::qmp_registry::DirectHandle>,
    > {
        if !self.mode.live_console_fixture() {
            return Err(UNPORTED);
        }
        let request = crate::desktop_authority::console_input::InputRequest::parse(&data)?;
        self.runtime
            .pool
            .prepare_live_console_probe(request, owner_permit)
    }
    pub(crate) fn operation(&mut self, data: Value, owner_permit: OwnerPermit) -> Result<Value> {
        if self.mode == FixtureMode::Stopped {
            // Ordinary typed stopped management controller owns these
            // effects; the disposable wrapper retains only its catalog
            // fixture evidence and private launcher admission.
            return match self.runtime.execute(data, owner_permit)? {
                super::workspace::Reply::Projects => self.catalog(),
                super::workspace::Reply::Vms => self.qemu_catalog(),
                super::workspace::Reply::Json(value) => Ok(value),
            };
        }
        let op = text(&data["operation"])?;
        if self.mode.live_console_fixture()
            && !matches!(
                op,
                "catalog"
                    | "qemu-catalog"
                    | "qemu-create"
                    | "qemu-action"
                    | "qemu-remove"
                    | "qemu-console-open"
                    | "qemu-console-output"
            )
        {
            return Err(UNPORTED);
        }
        if self.mode.archive_fixture()
            && !matches!(
                op,
                "catalog"
                    | "qemu-catalog"
                    | "qemu-create"
                    | "qemu-action"
                    | "qemu-remove"
                    | "qemu-console-open"
                    | "qemu-fixture-archive-checksum"
            )
        {
            return Err(UNPORTED);
        }
        if self.mode.status_fixture()
            && !matches!(
                op,
                "catalog"
                    | "qemu-catalog"
                    | "qemu-create"
                    | "qemu-action"
                    | "qemu-remove"
                    | "paseo-status"
            )
        {
            return Err(UNPORTED);
        }
        if self.mode.console_fixture() && !matches!(op, "catalog" | "qemu-catalog") {
            return Err(UNPORTED);
        }
        if self.mode.picker_fixture() && !matches!(op, "catalog" | "qemu-catalog") {
            // Picker HTTP acceptance is a read-only candidate fixture, not
            // a new project/VM mutation grant. choose is handled outside
            // this mutex by the exact bound Owner picker.
            return Err(Error::Project(
                "This fixture only admits folder chooser and read-only catalog",
            ));
        }
        match op {
            "catalog" => {
                must(&data, &["operation", "name"], &[])?;
                self.catalog()
            }
            "add" => {
                must(&data, &["operation", "name", "path"], &[])?;
                let path = text(&data["path"])?;
                if self.mode.management_fixture() {
                    // Metadata preview only; this project is never admitted
                    // as a live mount by the SSH-only mode.
                    self.runtime
                        .pool
                        .check_management_project(Path::new(path))?;
                } else if self.mode.no_projects() {
                    return Err(Error::Project("This fixture does not admit project mounts"));
                }
                if self.mode.raw() {
                    self.runtime.pool.check_raw_project(Path::new(path))?;
                }
                Ok(
                    json!({"key":self.runtime.index.add(&self.runtime.root,&self.runtime.home,&self.runtime.protected,path)?}),
                )
            }
            "share-project" => {
                must(&data, &["operation", "name", "project", "shared"], &[])?;
                self.runtime.index.shared(
                    &self.runtime.root,
                    text(&data["project"])?,
                    boolean(&data["shared"])?,
                )?;
                Ok(json!({"ok":true}))
            }
            "remove" => {
                must(&data, &["operation", "name", "project"], &[])?;
                self.runtime
                    .index
                    .remove(&self.runtime.root, text(&data["project"])?)?;
                Ok(json!({"ok":true}))
            }
            "qemu-catalog" => {
                must(&data, &["operation", "name"], &[])?;
                self.qemu_catalog()
            }
            "qemu-create" => {
                must(
                    &data,
                    &["operation", "name", "projects"],
                    &[
                        "network",
                        "ssh",
                        "host_bridge",
                        "socks",
                        "profile",
                        "disk_gib",
                        "cpus",
                        "memory",
                        "region",
                    ],
                )?;
                if self.mode.no_projects()
                    && data["projects"].as_array().is_none_or(|p| !p.is_empty())
                {
                    return Err(Error::Project("SSH fixture does not admit project mounts"));
                }
                if self.mode.combined_multi_raw_fixture() {
                    self.runtime
                        .pool
                        .check_multi_raw_projects(&data["projects"])?;
                }
                let h = self.fixture_hardware(&data, true)?;
                let hardware = Hardware::defaults(h.ssh, h.bridge).update(
                    h.memory,
                    h.cpus.unwrap_or(2),
                    h.region.unwrap_or_else(|| "utc".into()),
                    h.ssh,
                    h.bridge,
                    h.profile,
                )?;
                let request = CreateVm {
                    name: text(&data["name"])?.into(),
                    projects: data["projects"].clone(),
                    network: self.fixture_network(&data)?,
                    hardware,
                    disk_gib: data.get("disk_gib").map(integer).transpose()?.unwrap_or(16),
                };
                if self.mode.live_console_fixture()
                    && (request.projects != json!([])
                        || request.network.persisted() != b"\"offline\""
                        || request.hardware.ssh
                        || request.hardware.bridge
                        || request.hardware.region != "utc")
                {
                    return Err(UNPORTED);
                }
                let pool = self.runtime.pool.stopped_pool(text(&data["name"])?)?;
                if let Some(asset) = &self.status_asset {
                    pool.create_status_fixture(request, &self.runtime.relay, asset)?;
                } else {
                    pool.create(request, &self.runtime.relay)?;
                }
                self.qemu_catalog()
            }
            "qemu-configure-hardware" => {
                must(
                    &data,
                    &["operation", "name", "memory", "ssh", "bridge"],
                    &["profile", "cpus", "region"],
                )?;
                let h = self.fixture_hardware(&data, false)?;
                self.runtime
                    .pool
                    .stopped_pool(text(&data["name"])?)?
                    .configure_hardware(text(&data["name"])?, h)?;
                self.qemu_catalog()
            }
            "qemu-configure-network" => {
                let name = text(&data["name"])?;
                if self.mode.network_fixture() && self.runtime.pool.network_fixture_live(name)? {
                    must(
                        &data,
                        &["operation", "name", "network", "terminal", "ticket"],
                        &["socks"],
                    )?;
                    let n = self.fixture_network(&data)?;
                    self.runtime.pool.network_fixture_replace(
                        name,
                        text(&data["terminal"])?,
                        text(&data["ticket"])?,
                        n,
                    )?;
                } else {
                    must(&data, &["operation", "name", "network"], &["socks"])?;
                    let n = self.fixture_network(&data)?;
                    self.runtime
                        .pool
                        .stopped_pool(name)?
                        .configure_network(name, n)?;
                }
                self.qemu_catalog()
            }
            "qemu-proxy-gate" if self.mode.network_fixture() => {
                must(
                    &data,
                    &["operation", "name", "terminal", "ticket", "enabled"],
                    &[],
                )?;
                self.runtime.pool.network_fixture_gate(
                    text(&data["name"])?,
                    text(&data["terminal"])?,
                    text(&data["ticket"])?,
                    boolean(&data["enabled"])?,
                )?;
                self.qemu_catalog()
            }
            "qemu-fixture-network-probe" if self.mode.network_fixture() => {
                must(&data, &["operation", "name", "terminal", "probe"], &[])?;
                let probe = match text(&data["probe"])? {
                    "once" => crate::qmp_registry::network_sync::probe::Probe::Once,
                    "hold" => crate::qmp_registry::network_sync::probe::Probe::Hold,
                    _ => return Err(Error::Invalid),
                };
                let cursor = self.runtime.pool.network_fixture_probe(
                    text(&data["name"])?,
                    text(&data["terminal"])?,
                    probe,
                )?;
                Ok(json!({"cursor":cursor}))
            }
            "qemu-configure-shares" => {
                must(&data, &["operation", "name", "projects"], &[])?;
                if self.mode.no_projects()
                    && data["projects"].as_array().is_none_or(|p| !p.is_empty())
                {
                    return Err(Error::Project("SSH fixture does not admit project mounts"));
                }
                if self.mode.combined_multi_raw_fixture() {
                    self.runtime
                        .pool
                        .check_multi_raw_projects(&data["projects"])?;
                }
                self.runtime
                    .pool
                    .stopped_pool(text(&data["name"])?)?
                    .configure_shares(text(&data["name"])?, &data["projects"])?;
                self.qemu_catalog()
            }
            "qemu-resize-disk" => {
                must(&data, &["operation", "name", "disk_gib"], &[])?;
                self.runtime
                    .pool
                    .stopped_pool(text(&data["name"])?)?
                    .resize(text(&data["name"])?, integer(&data["disk_gib"])?)?;
                self.qemu_catalog()
            }
            "qemu-remove" => {
                must(&data, &["operation", "name"], &[])?;
                self.runtime
                    .pool
                    .stopped_pool(text(&data["name"])?)?
                    .remove(text(&data["name"])?)?;
                self.qemu_catalog()
            }
            "harness-status" if self.mode.management_fixture() => {
                must(&data, &["operation", "name", "harness"], &[])?;
                let group = ToolGroup::parse(text(&data["harness"])?)?;
                self.runtime
                    .pool
                    .management_tools(text(&data["name"])?, group)
            }
            "qemu-fixture-archive-checksum" if self.mode.archive_fixture() => {
                must(&data, &["operation", "name", "terminal"], &[])?;
                let arch = bundle_status::Architecture::parse(self.runtime.target.cloud_arch)
                    .ok_or(Error::Invalid)?;
                self.runtime.pool.management_synthetic_archive(
                    text(&data["name"])?,
                    text(&data["terminal"])?,
                    arch,
                )
            }
            "paseo-status" if self.mode.status_fixture() => {
                must(&data, &["operation", "name"], &[])?;
                self.runtime.pool.management_synthetic_status(
                    text(&data["name"])?,
                    self.status_asset.as_ref().ok_or(FIXTURE_ERROR)?,
                )
            }
            "paseo-status" if self.mode.management_fixture() => {
                must(&data, &["operation", "name"], &[])?;
                let name = text(&data["name"])?;
                let mut status = self.runtime.pool.management_paseo(name)?;
                let arch = bundle_status::Architecture::parse(self.runtime.target.cloud_arch)
                    .ok_or(Error::Invalid)?;
                status["bundle_ready"] = json!(bundle_status::ready(&self.runtime.root, arch));
                let (alias, port, running, _) = self.runtime.pool.ssh_info(name, false)?;
                if !running {
                    return Err(UNPORTED);
                }
                let (_, include) = self.runtime.root.owner_vm_ssh_info(&alias, port)?;
                status["include"] = json!(include);
                Ok(status)
            }
            "qemu-ssh-info" => {
                if self.mode.network_fixture() && !self.mode.combined_fixture() {
                    return Err(UNPORTED);
                }
                must(&data, &["operation", "name", "verify"], &[])?;
                let verify = boolean(&data["verify"])?;
                let name = text(&data["name"])?;
                let (alias, port, running, verified) = if self.mode.ssh_fixture() {
                    self.runtime.pool.ssh_info(name, verify)?
                } else {
                    let (alias, port) = self.runtime.pool.stopped_pool(name)?.ssh_identity(name)?;
                    (alias, port, false, false)
                };
                let (config, include) = self.runtime.root.owner_vm_ssh_info(&alias, port)?;
                Ok(
                    json!({"alias":alias,"port":port,"config":config,"include":include,"verified":verified,"running":running}),
                )
            }
            "qemu-action" if self.mode.live() => {
                let name = text(&data["name"])?;
                let action = text(&data["action"])?;
                if action == "restart" && self.mode.restart_fixture() {
                    must(&data, &["operation", "name", "action", "terminal"], &[])?;
                    self.runtime
                        .pool
                        .restart_plain(name, text(&data["terminal"])?)?;
                } else {
                    must(&data, &["operation", "name", "action"], &[])?;
                    let action = lyra_runtime_core::VmAction::parse(action).ok_or(UNPORTED)?;
                    if action == lyra_runtime_core::VmAction::Restart
                        && !(self.mode == FixtureMode::OfflineLive && self.verified_bundle)
                    {
                        return Err(UNPORTED);
                    }
                    self.runtime.lifecycle(name, action, owner_permit)?;
                }
                self.qemu_catalog()
            }
            "qemu-console-open" if self.mode.live() => {
                must(&data, &["operation", "name"], &[])?;
                Ok(json!({"terminal":self.runtime.pool.terminal(text(&data["name"])?)?}))
            }
            // No general shell input: this one fixed, single-use acceptance
            // probe is unavailable even in the ordinary offline-live fixture.
            "qemu-fixture-dynamic-mount-probe" if self.mode.dynamic_worktree() => {
                must(&data, &["operation", "name", "terminal"], &[])?;
                self.runtime
                    .pool
                    .dynamic_worktree_probe(text(&data["name"])?, text(&data["terminal"])?)?;
                Ok(json!({"sent":true}))
            }
            "qemu-fixture-dynamic-mount-attach" if self.mode.dynamic_worktree() => {
                must(&data, &["operation", "name", "terminal"], &[])?;
                self.runtime
                    .pool
                    .dynamic_worktree_attach(text(&data["name"])?, text(&data["terminal"])?)
            }
            "qemu-fixture-dynamic-mount-revoke" if self.mode.dynamic_worktree() => {
                must(&data, &["operation", "name", "terminal"], &[])?;
                self.runtime
                    .pool
                    .dynamic_worktree_revoke(text(&data["name"])?, text(&data["terminal"])?)?;
                Ok(json!({"revoked":true}))
            }
            "qemu-fixture-raw-file-probe"
                if self.mode == FixtureMode::OfflineRawFixture
                    || self.mode.combined_raw_fixture() =>
            {
                must(&data, &["operation", "name", "terminal"], &[])?;
                self.runtime
                    .pool
                    .raw_file_probe(text(&data["name"])?, text(&data["terminal"])?)?;
                Ok(json!({"sent":true}))
            }
            "qemu-fixture-multi-raw-probe" if self.mode.combined_multi_raw_fixture() => {
                must(&data, &["operation", "name", "terminal"], &[])?;
                self.runtime
                    .pool
                    .multi_raw_file_probe(text(&data["name"])?, text(&data["terminal"])?)?;
                Ok(json!({"sent":true}))
            }
            "fixture-skill-action" if self.mode.skills() => {
                must(&data, &["operation", "name", "action"], &[])?;
                if data["name"] != "" {
                    return Err(Error::Invalid);
                }
                self.runtime
                    .pool
                    .fixture_skill_action(text(&data["action"])?)
            }
            "qemu-fixture-path-probe" if self.mode.path_fixture() => {
                must(&data, &["operation", "name", "terminal"], &[])?;
                self.runtime
                    .pool
                    .path_fixture_probe(text(&data["name"])?, text(&data["terminal"])?)?;
                Ok(json!({"sent":true}))
            }
            "qemu-fixture-skill-probe" if self.mode.skills() => {
                must(&data, &["operation", "name", "terminal"], &[])?;
                self.runtime
                    .pool
                    .skill_fixture_probe(text(&data["name"])?, text(&data["terminal"])?)?;
                Ok(json!({"sent":true}))
            }
            "qemu-fixture-bridge-probe" if self.mode.resources() => {
                must(&data, &["operation", "name", "terminal"], &[])?;
                self.runtime
                    .pool
                    .bridge_fixture_probe(text(&data["name"])?, text(&data["terminal"])?)?;
                Ok(json!({"sent":true}))
            }
            "desktop-approvals-pair" | "desktop-approvals-revoke" if self.mode.resources() => {
                must(&data, &["operation", "name"], &[])?;
                if data["name"] != "" {
                    return Err(Error::Invalid);
                }
                let auth = self.desktop.as_ref().ok_or(Error::Invalid)?;
                if op == "desktop-approvals-pair" {
                    auth.issue(owner_permit)
                } else {
                    auth.revoke(owner_permit)
                }
            }
            "qemu-console-output" if self.mode.live() => {
                must(&data, &["operation", "name", "terminal", "cursor"], &[])?;
                let snapshot = self.runtime.pool.console_snapshot(
                    text(&data["name"])?,
                    text(&data["terminal"])?,
                    data["cursor"].as_u64().ok_or(Error::Invalid)?,
                )?;
                Ok(
                    json!({"output":encode_base64(&snapshot.output),"cursor":snapshot.cursor,"lost":snapshot.lost,"exit":snapshot.exit}),
                )
            }
            _ => Err(UNPORTED),
        }
    }
}


pub(crate) struct FixtureBundleAdmission {
 pub verified_bundle:bool, pub shell_pin:Option<[u8;32]>, pub status_asset:Option<crate::release_bundle::ReviewedStatusFilter>
}
