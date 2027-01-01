//! Isolated next native owner prerequisite. Exact same offline restricted
//! localhost guest SSH, only fixed uname readiness and typed legacy bootstrap
//! effects. Not registered in normal Runtime or any production route.
#![allow(dead_code)]
use super::{checked_launch_args, CheckedLaunch, DirectHandle, DirectSupervisor, Registry};
#[cfg(test)]
use crate::state::StateRoot;
use crate::{
    error::{Error, Result},
    owner::{
        mount_plan::LaunchMountPlan,
        vm_store::{
            composed_resources::{self as composition, RawFixtureReceipt},
            RegisteredVm, VmStore,
        },
    },
};
use lyra_runtime_core::{
    console_session::ConsoleSession,
    vm_lifecycle::{self, BootstrapPlan, Device},
    HostTarget,
};
use std::{
    fs, io,
    os::{
        fd::AsRawFd,
        unix::fs::{FileTypeExt, MetadataExt},
    },
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::{Duration, Instant},
};
mod bootstrap;
pub(crate) use bootstrap::encoded as encode_fixed_console_payload;
mod identity;
mod process;
pub(crate) use super::local_ssh_read::Readiness;
use identity::{FixtureCommands, Identity};
use process::{FixtureReply, Runner};
fn stale() -> Error {
    Error::Project("VM SSH identity or generation changed")
}

/// The only constructor that binds a real readiness resource to a QMP
/// child, inside the SAME native Registry that starts/owns it. The caller
/// still holds the exclusive stopped VM lease and private owned transport.
pub(crate) struct SshResource {
    record: RegisteredVm,
    mounts: LaunchMountPlan,
    raw_scope: Option<Arc<RawFixtureReceipt>>,
    identity: Identity,
    handle: DirectHandle,
    runner: Runner,
    console_path: PathBuf,
    transport_id: (u64, u64),
    console: Option<ConsoleSession>,
    console_socket_id: Option<(u64, u64)>,
    forward_marker: Option<Vec<u8>>,
    ssh_marker: Option<Vec<u8>>,
    bootstrap_attempted: bool,
    failed: bool,
}
pub(super) struct PreparedSsh {
    record: RegisteredVm,
    mounts: LaunchMountPlan,
    raw_scope: Option<Arc<RawFixtureReceipt>>,
    identity: Identity,
    runner: Runner,
    console_path: PathBuf,
    transport_id: (u64, u64),
    forward_marker: Option<Vec<u8>>,
    ssh_marker: Option<Vec<u8>>,
}
impl PreparedSsh {
    pub(super) fn prepare(
        guard: &DirectSupervisor,
        store: &VmStore,
        record: &RegisteredVm,
        console: &Path,
        profiles: Option<&super::network_sync::FixtureProfiles>,
        raw_scope: Option<Arc<RawFixtureReceipt>>,
    ) -> Result<Self> {
        guard.verify(&store.state)?;
        let runner = Runner::default();
        if !runner.ready_to_shutdown() {
            return Err(Error::State(
                "Uncertain local SSH cleanup; supervisor required",
            ));
        }
        let record = store.verify_record(record)?;
        let port = record
            .ssh_port
            .filter(|_| record.hardware.ssh)
            .ok_or(Error::Invalid)?;
        let network_allowed = match profiles {
            None => raw_scope.is_none() && record.network.persisted() == b"\"offline\"",
            Some(p) => {
                p.same_state(&store.state)
                    && p.id_for(&record.network).is_ok()
                    && composition::eligible(&record, raw_scope.as_deref())
            }
        };
        if !network_allowed
            || record.hardware.bridge
            || (raw_scope.is_none() && !record.shares.is_empty())
            || store.fixture_skills() != raw_scope.as_ref().is_some_and(|s| s.has_skills())
            || record.hardware.pending.iter().any(|d| *d != Device::Ssh)
        {
            return Err(Error::Project(
                "Only disposable offline SSH fixture is supported",
            ));
        }
        let mounts = LaunchMountPlan::capture(store, &record, store.home())?;
        if mounts.catalog().files_required() != raw_scope.is_some()
            || !mounts.catalog().optional_keys()?.is_empty()
            || mounts.catalog().has_skills() != raw_scope.as_ref().is_some_and(|s| s.has_skills())
        {
            return Err(stale());
        }
        if let Some(raw) = &raw_scope {
            raw.check(store, &record)?;
        }
        let geom = record
            .geometry
            .as_ref()
            .ok_or(Error::State("VM disk geometry unavailable"))?;
        if record.manifest.get("disk_gib").is_some()
            && record.manifest["disk_gib"].as_u64() != Some(u64::from(geom.gib))
        {
            return Err(stale());
        }
        let identity = Identity::capture(store.state.clone(), &record.name, record.dir, port)?;
        let parent = console.parent().ok_or(Error::Invalid)?;
        let transport = fs::symlink_metadata(parent)?;
        if !transport.is_dir()
            || parent.canonicalize()? != parent
            || transport.uid() != unsafe { libc::geteuid() }
            || transport.mode() & 0o077 != 0
        {
            return Err(stale());
        }
        let transport_id = (transport.dev(), transport.ino());
        let forward_marker = store
            .state
            .marker_read(&record.name, "ssh-forwarding-version")?;
        let ssh_marker = store.state.marker_read(&record.name, "ssh-bootstrap")?;
        identity.check()?;
        mounts.revalidate(store)?;
        Ok(Self {
            record,
            mounts,
            raw_scope,
            identity,
            runner,
            console_path: console.to_owned(),
            transport_id,
            forward_marker,
            ssh_marker,
        })
    }
    pub(super) fn port(&self) -> u16 {
        self.identity.port
    }
    pub(super) fn check(&self, store: &VmStore, r: &RegisteredVm, console: &Path) -> Result<()> {
        if !crate::owner::vm_store::composed_resources::exact(&self.record, r)
            || !self.identity.same_state(&store.state)
            || console != self.console_path
        {
            return Err(stale());
        }
        let d = fs::symlink_metadata(console.parent().ok_or(Error::Invalid)?)?;
        if !d.is_dir()
            || (d.dev(), d.ino()) != self.transport_id
            || d.uid() != unsafe { libc::geteuid() }
            || d.mode() & 0o077 != 0
            || console.parent().ok_or(Error::Invalid)?.canonicalize()?
                != console.parent().ok_or(Error::Invalid)?
        {
            return Err(stale());
        }
        self.identity.check()?;
        if let Some(raw) = &self.raw_scope {
            raw.check(store, r)?;
        }
        self.mounts.revalidate(store)
    }
    pub(super) fn bind(self, handle: DirectHandle) -> SshResource {
        let Self {
            record,
            mounts,
            raw_scope,
            identity,
            runner,
            console_path,
            transport_id,
            forward_marker,
            ssh_marker,
        } = self;
        SshResource {
            record,
            mounts,
            raw_scope,
            identity,
            handle,
            runner,
            console_path,
            transport_id,
            console: None,
            console_socket_id: None,
            forward_marker,
            ssh_marker,
            bootstrap_attempted: false,
            failed: false,
        }
    }
}
impl SshResource {
    pub(crate) fn launch(
        registry: &mut Registry,
        guard: &DirectSupervisor,
        store: &VmStore,
        record: &RegisteredVm,
        console: &Path,
    ) -> Result<Self> {
        let prepared = PreparedSsh::prepare(guard, store, record, console, None, None)?;
        let port = prepared.port();
        let record = &prepared.record;
        let target = HostTarget::current().map_err(Error::Project)?;
        let binary = crate::binary(&target)?;
        let spec = CheckedLaunch {
            name: &record.name,
            expected_revision: record.revision.as_deref(),
            console,
            memory: record.hardware.memory,
            cpus: record.hardware.cpus,
            network: 1,
            ssh_port: u32::from(port),
            fixture_port: 0,
            files: false,
            bridge: false,
        };
        let args = checked_launch_args(&store.state, &target, &binary, spec, None)?;
        prepared.check(store, record, console)?;
        let handle = registry.direct_insert(&store.state, &record.name, args)?;
        Ok(prepared.bind(handle))
    }
    pub(super) fn same_raw_scope(&self, raw: Option<&Arc<RawFixtureReceipt>>) -> bool {
        match (&self.raw_scope, raw) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
    pub(super) fn composition_record(&self) -> &RegisteredVm {
        &self.record
    }
    pub(super) fn accept_network_receipt(
        &mut self,
        registry: &mut Registry,
        store: &VmStore,
        h: &DirectHandle,
        before: &RegisteredVm,
        after: &RegisteredVm,
    ) -> Result<()> {
        use crate::owner::vm_store::composed_resources::Kind;
        if h != &self.handle || !composition::exact(before, &self.record) {
            return Err(stale());
        }
        composition::validate_delta(
            Kind::NetworkCas,
            before,
            after,
            Some(&after.network),
            self.raw_scope.as_deref(),
        )?;
        composition::verify_saved(store, after)?;
        self.mounts.accept_live_metadata(store, after)?;
        self.record = after.clone();
        self.check(registry, store, h, true)
    }
    pub(crate) fn handle(&self) -> &DirectHandle {
        &self.handle
    }
    pub(crate) fn mount_plan(&self) -> &LaunchMountPlan {
        &self.mounts
    }
    /// Reconcile after all successful *or partially committed* typed
    /// bootstrap effects. If a durable effect cannot be exactly accounted
    /// for, do not refresh arbitrary current state or retry.
    pub(crate) fn reconcile(
        &mut self,
        registry: &mut Registry,
        store: &VmStore,
        h: &DirectHandle,
        before: &RegisteredVm,
    ) -> Result<RegisteredVm> {
        if h != &self.handle
            || !self.identity.same_state(&store.state)
            || !before.same(self.mounts.record())
            || !self.can_cleanup()
        {
            return Err(stale());
        }
        // Exact actual Registry ownership, whether still active or reaped.
        registry.direct_poll(&store.state, h)?;
        self.identity.check()?;
        let current = store.reconcile_live_ssh(
            before,
            &self.record,
            self.forward_marker.as_deref(),
            self.identity.signature(),
        )?;
        self.mounts.accept_live_metadata(store, &current)?;
        self.record = current.clone();
        Ok(current)
    }
    pub(crate) fn info(
        &mut self,
        registry: &mut Registry,
        store: &VmStore,
        h: &DirectHandle,
        verify: bool,
    ) -> Result<(u16, bool, bool)> {
        self.check(registry, store, h, false)?;
        let running = registry.direct_status(&store.state, h)? == "running";
        let verified = if running && verify {
            self.verify(registry, store, h)?
        } else {
            false
        };
        Ok((self.identity.port, running, verified))
    }
    /// Caller already confirmed exact Registry child reap and release.
    pub(crate) fn after_confirmed_reap(mut self) -> Result<()> {
        if !self.can_cleanup() {
            return Err(Error::State(
                "Uncertain local SSH cleanup; supervisor required",
            ));
        }
        if let Some(console) = self.console.take() {
            console.close();
        }
        Ok(())
    }
    pub(super) fn check(
        &self,
        registry: &mut Registry,
        store: &VmStore,
        h: &DirectHandle,
        running: bool,
    ) -> Result<()> {
        if self.failed
            || h != &self.handle
            || h.name != self.record.name
            || !self.identity.same_state(&store.state)
            || !self.runner.ready_to_shutdown()
        {
            return Err(stale());
        }
        // Verify exact Registry ownership and unreaped child under exclusive
        // guard. Only this logical VM owns the port and exact launch args.
        if registry.direct_poll(&store.state, h)?.is_some() {
            return Err(stale());
        }
        if running && registry.direct_status(&store.state, h)? != "running" {
            return Err(stale());
        }
        if let Some(raw) = &self.raw_scope {
            raw.check(store, &self.record)?;
        }
        self.mounts.verify_attached(store)?;
        store.verify_live_mount_record(&self.record)?;
        let raw = store
            .state
            .read(&format!("vms/{}/hardware.json", self.record.name))?;
        let network = store
            .state
            .read(&format!("vms/{}/network.json", self.record.name))?;
        if raw != self.record.raw_hardware
            || network != self.record.raw_network
            || store
                .state
                .marker_read(&self.record.name, "ssh-forwarding-version")?
                != self.forward_marker
            || store
                .state
                .marker_read(&self.record.name, "ssh-bootstrap")?
                != self.ssh_marker
        {
            return Err(stale());
        }
        self.identity.check()
    }
    fn console_identity(&self) -> Result<(u64, u64)> {
        let parent = self.console_path.parent().ok_or(Error::Invalid)?;
        let d = fs::symlink_metadata(parent)?;
        let s = fs::symlink_metadata(&self.console_path)?;
        if parent.canonicalize()? != parent
            || !d.is_dir()
            || (d.dev(), d.ino()) != self.transport_id
            || d.uid() != unsafe { libc::geteuid() }
            || d.mode() & 0o077 != 0
            || !s.file_type().is_socket()
            || s.uid() != unsafe { libc::geteuid() }
        {
            return Err(stale());
        }
        Ok((s.dev(), s.ino()))
    }
    /// Single actual serial session, established against this launch's
    /// pinned private transport while QEMU remains paused.
    pub(crate) fn attach_console(
        &mut self,
        registry: &mut Registry,
        store: &VmStore,
        h: &DirectHandle,
    ) -> Result<()> {
        self.check(registry, store, h, false)?;
        if self.console.is_some()
            || !matches!(
                registry.direct_status(&store.state, h)?.as_str(),
                "prelaunch" | "paused"
            )
        {
            return Err(stale());
        }
        let id = self.console_identity()?;
        let console = ConsoleSession::connect(&self.console_path, Duration::from_secs(5))?;
        if self.console_identity().ok() != Some(id) {
            console.close();
            return Err(stale());
        }
        self.mounts.revalidate_paused(store)?;
        self.identity.check()?;
        self.console_socket_id = Some(id);
        self.console = Some(console);
        Ok(())
    }
    pub(crate) fn resume(
        &self,
        registry: &mut Registry,
        store: &VmStore,
        h: &DirectHandle,
    ) -> Result<()> {
        self.check(registry, store, h, false)?;
        if self.console.as_ref().is_none_or(|c| c.is_closed())
            || self.console_socket_id != Some(self.console_identity()?)
            || !matches!(
                registry.direct_status(&store.state, h)?.as_str(),
                "prelaunch" | "paused"
            )
        {
            return Err(stale());
        }
        self.mounts.revalidate_paused(store)?;
        self.identity.check()?;
        registry.direct_continue(&store.state, h)
    }
    pub(crate) fn console(&self) -> Option<&ConsoleSession> {
        self.console.as_ref()
    }
    /// Reap through the sole Registry before closing the bound console.
    /// On uncertainty retain the resource for supervisor recovery.
    pub(crate) fn shutdown(
        &mut self,
        registry: &mut Registry,
        store: &VmStore,
        h: &DirectHandle,
        abort: bool,
    ) -> Result<()> {
        if h != &self.handle || !self.identity.same_state(&store.state) || !self.can_cleanup() {
            return Err(stale());
        }
        if abort {
            registry.direct_abort(&store.state, h)?;
        } else {
            registry.direct_shutdown(&store.state, h, Duration::from_secs(30))?;
        }
        if let Some(console) = self.console.take() {
            console.close();
        }
        self.failed = true;
        Ok(())
    }
    pub(crate) fn readiness(
        &mut self,
        registry: &mut Registry,
        store: &VmStore,
        h: &DirectHandle,
    ) -> Result<Readiness> {
        self.check(registry, store, h, true)?;
        let out = self.runner.verify(&self.identity);
        if !self.runner.ready_to_shutdown() {
            self.failed = true;
        }
        let ready = out?;
        self.check(registry, store, h, true)?;
        Ok(ready)
    }
    pub(crate) fn verify(
        &mut self,
        registry: &mut Registry,
        store: &VmStore,
        h: &DirectHandle,
    ) -> Result<bool> {
        Ok(self.readiness(registry, store, h)? == Readiness::Ready)
    }
    pub(crate) fn can_cleanup(&self) -> bool {
        self.runner.ready_to_shutdown()
    }
    /// Existing fixed offline SSH-only bootstrap and forwarding upgrade.
    /// No generic command, mount/bridge/region effect or network enablement.
    pub(crate) fn bootstrap(
        &mut self,
        registry: &mut Registry,
        store: &VmStore,
        h: &DirectHandle,
    ) -> Result<()> {
        self.check(registry, store, h, true)?;
        if self.bootstrap_attempted {
            return Err(stale());
        }
        if self.console_socket_id != Some(self.console_identity()?) {
            return Err(stale());
        }
        let console = self.console.take().ok_or_else(stale)?;
        self.bootstrap_attempted = true;
        let result = bootstrap::run(self, registry, store, h, &console);
        self.console = Some(console);
        if result.is_err() {
            self.failed = true;
        }
        result
    }
}
#[cfg(test)]
mod tests;

#[path = "../management_diagnostics/ssh_transport.rs"]
mod diagnostics_transport;
