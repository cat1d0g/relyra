//! Staged disposable native owner gateway state service. No production route. Reuses sole Registry, reviewed cached Go/broker
//! and typed saved Network. Only retained synthetic localhost profiles are
//! available here; no real proxy/IP/auth, routing or identity changes.
#![allow(dead_code)]
use super::{
    checked_launch_args,
    ssh_ready::{PreparedSsh, SshResource},
    CheckedLaunch, DirectHandle, DirectSupervisor, Registry,
};
use crate::owner::vm_store::composed_resources::{self as composition, RebaseFence};
mod composed_effects;
use crate::{
    error::{Error, Result},
    owner::{
        mount_plan::LaunchMountPlan,
        vm_store::{Network, RegisteredVm, VmStore},
    },
    state::StateRoot,
    transparent_gateway::{DirectGatewayResource, DirectProxyConfig, ReviewedGatewayBinary},
};
pub(crate) use composed_effects::PeerBinding;
use composed_effects::{Pair, PairEffects};
use lyra_runtime_core::HostTarget;
use serde_json::json;
use std::{
    fs::{self, File},
    os::unix::fs::MetadataExt,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};
mod peers;
pub(crate) mod probe;
mod transaction;
pub(crate) use peers::FixtureProfiles;
use transaction::{Effects, Transaction};
pub(crate) use transaction::{Phase, ProfileId, Ticket};

static POISONED: AtomicBool = AtomicBool::new(false);
static QUARANTINE: Mutex<Vec<(DirectGatewayResource, Arc<FixtureProfiles>)>> =
    Mutex::new(Vec::new());
pub(crate) fn poisoned() -> bool {
    POISONED.load(Ordering::Acquire)
}
fn poison() -> Error {
    POISONED.store(true, Ordering::Release);
    Error::State("Uncertain local gateway cleanup; supervisor required")
}
fn stale() -> Error {
    Error::Project("VM network generation or receipt changed")
}
fn quarantine(g: DirectGatewayResource, profiles: Arc<FixtureProfiles>) {
    POISONED.store(true, Ordering::Release);
    // Keep admitted loopback ports reserved until anchored owner cleanup,
    // not merely the uncertain Go/broker resource.
    QUARANTINE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((g, profiles));
}

struct StaticReceipt {
    bridge: Option<Vec<u8>>,
    ssh: Option<[u8; 32]>,
    marker_mount: Option<Vec<u8>>,
    marker_ssh: Option<Vec<u8>>,
    marker_forward: Option<Vec<u8>>,
}
impl StaticReceipt {
    fn capture(store: &VmStore, r: &RegisteredVm) -> Result<Self> {
        let state = &store.state;
        let n = &r.name;
        Ok(Self {
            bridge: state.read(&format!("vms/{n}/host-bridge.json"))?,
            ssh: state.owner_vm_ssh_signature(n)?,
            marker_mount: state.marker_read(n, "mount-service")?,
            marker_ssh: state.marker_read(n, "ssh-bootstrap")?,
            marker_forward: state.marker_read(n, "ssh-forwarding-version")?,
        })
    }
    fn check(&self, store: &VmStore, r: &RegisteredVm, mounts: &LaunchMountPlan) -> Result<()> {
        store.verify_live_mount_record(r)?;
        mounts.verify_attached(store)?;
        let state = &store.state;
        let n = &r.name;
        let read = |leaf: &str| state.read(&format!("vms/{n}/{leaf}"));
        if read("image.json")?.as_deref() != Some(r.raw_image.as_slice())
            || read("hardware.json")? != r.raw_hardware
            || read("network.json")? != r.raw_network
            || read("host-bridge.json")? != self.bridge
            || state.ssh_load(n)? != r.ssh_port
            || state.owner_vm_ssh_signature(n)? != self.ssh
            || state.marker_read(n, "mount-service")? != self.marker_mount
            || state.marker_read(n, "ssh-bootstrap")? != self.marker_ssh
            || state.marker_read(n, "ssh-forwarding-version")? != self.marker_forward
        {
            return Err(stale());
        }
        store.verify_live_mount_record(r)
    }
}

/// Future explicit disposable mode only. Owns the exact gateway created
/// before this actual QEMU launch and never substitutes another child.
pub(crate) struct LiveNetworkResource {
    record: RegisteredVm,
    mounts: LaunchMountPlan,
    immutable: StaticReceipt,
    handle: DirectHandle,
    profiles: Arc<FixtureProfiles>,
    gateway: Option<DirectGatewayResource>,
    tx: Transaction,
    composed: Option<RebaseFence<DirectHandle>>,
    raw_scope: Option<Arc<composition::RawFixtureReceipt>>,
}
/// Capabilities supplied by the already admitted owner; no raw request
/// path/executable/profile can be converted into these capabilities.
pub(crate) struct LaunchInputs<'a> {
    pub transport: File,
    pub console: &'a Path,
    pub reviewed: ReviewedGatewayBinary,
    pub profiles: Arc<FixtureProfiles>,
}
impl LiveNetworkResource {
    pub(crate) fn launch(
        registry: &mut Registry,
        guard: &DirectSupervisor,
        store: &VmStore,
        record: &RegisteredVm,
        inputs: LaunchInputs<'_>,
    ) -> Result<Self> {
        Self::launch_inner(registry, guard, store, record, inputs, None, None)
    }
    /// Explicit local synthetic bundle only. One prepared SSH identity
    /// and one private transport; network launch owns the only QEMU.
    pub(crate) fn launch_combined(
        registry: &mut Registry,
        guard: &DirectSupervisor,
        store: &VmStore,
        record: &RegisteredVm,
        inputs: LaunchInputs<'_>,
        raw_scope: Option<Arc<composition::RawFixtureReceipt>>,
    ) -> Result<(Self, SshResource)> {
        let prepared = PreparedSsh::prepare(
            guard,
            store,
            record,
            inputs.console,
            Some(&inputs.profiles),
            raw_scope.clone(),
        )?;
        let network = Self::launch_inner(
            registry,
            guard,
            store,
            record,
            inputs,
            Some(&prepared),
            raw_scope,
        )?;
        let ssh = prepared.bind(network.handle.clone());
        Ok((network, ssh))
    }
    fn launch_inner(
        registry: &mut Registry,
        guard: &DirectSupervisor,
        store: &VmStore,
        record: &RegisteredVm,
        inputs: LaunchInputs<'_>,
        prepared: Option<&PreparedSsh>,
        raw_scope: Option<Arc<composition::RawFixtureReceipt>>,
    ) -> Result<Self> {
        let LaunchInputs {
            transport,
            console,
            reviewed,
            profiles,
        } = inputs;
        if poisoned() {
            return Err(poison());
        }
        guard.verify(&store.state)?;
        if !profiles.same_state(&store.state) {
            return Err(stale());
        }
        let record = store.verify_record(record)?;
        let ssh_port = match prepared {
            Some(p) => {
                p.check(store, &record, console)?;
                if !composition::eligible(&record, raw_scope.as_deref())
                    || record.ssh_port != Some(p.port())
                {
                    return Err(stale());
                }
                p.port()
            }
            None if raw_scope.is_none() && !record.hardware.ssh && record.ssh_port.is_none() => 0,
            _ => return Err(stale()),
        };
        if record.hardware.bridge
            || (raw_scope.is_none() && !record.shares.is_empty())
            || store.fixture_skills() != raw_scope.as_ref().is_some_and(|s| s.has_skills())
            || (prepared.is_none() && !record.hardware.pending.is_empty())
            || record
                .hardware
                .pending
                .iter()
                .any(|d| *d != lyra_runtime_core::vm_lifecycle::Device::Ssh)
            || record.hardware.region != "utc"
            || record.hardware.owner_profile()
                != crate::owner::vm_store::Hardware::defaults(false, false).owner_profile()
        {
            return Err(Error::Project("Only disposable local gateway fixture without other devices/bootstrap is supported"));
        }
        let profile = profiles.id_for(&record.network)?;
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
        let geometry = record
            .geometry
            .as_ref()
            .ok_or(Error::State("VM disk geometry unavailable"))?;
        if record.manifest.get("disk_gib").is_some()
            && record.manifest["disk_gib"].as_u64() != Some(u64::from(geometry.gib))
        {
            return Err(stale());
        }
        let immutable = StaticReceipt::capture(store, &record)?;
        // Both actual resource sockets use this same private transport.
        let parent = console.parent().ok_or(Error::Invalid)?;
        let dir = transport.metadata()?;
        let current = fs::symlink_metadata(parent)?;
        if !dir.is_dir()
            || !current.is_dir()
            || (dir.dev(), dir.ino()) != (current.dev(), current.ino())
            || parent.canonicalize()? != parent
            || current.uid() != unsafe { libc::geteuid() }
            || current.mode() & 0o077 != 0
        {
            return Err(stale());
        }
        let target = HostTarget::current().map_err(Error::Project)?;
        let binary = crate::binary(&target)?;
        let spec = CheckedLaunch {
            name: &record.name,
            expected_revision: record.revision.as_deref(),
            console,
            memory: record.hardware.memory,
            cpus: record.hardware.cpus,
            network: 3,
            ssh_port: u32::from(ssh_port),
            fixture_port: 0,
            files: raw_scope.is_some(),
            bridge: false,
        };
        let args = checked_launch_args(&store.state, &target, &binary, spec, None)?;
        mounts.revalidate(store)?;
        immutable.check(store, &record, &mounts)?;
        // Prepare the opaque next generation before allocating any child.
        // Exclusive mutable Registry admission makes this exact; insertion
        // increments the same counter once.
        let tx = Transaction::new(registry.next.checked_add(1).ok_or_else(stale)?, profile)?;
        let mut gateway = match DirectGatewayResource::start_reviewed(
            transport,
            reviewed,
            ssh_port,
            &record.network,
            false,
        ) {
            Ok(g) => g,
            Err(_) => return Err(poison()), // may have launched Go; anchor proof needed
        };
        let result = (|| -> Result<DirectHandle> {
            if !gateway.ready()? || gateway.enabled()? {
                return Err(stale());
            }
            mounts.revalidate(store)?;
            immutable.check(store, &record, &mounts)?;
            if let Some(p) = prepared {
                p.check(store, &record, console)?;
            }
            registry.direct_insert(&store.state, &record.name, args)
        })();
        let handle = match result {
            Ok(h) => h,
            Err(e) => {
                if gateway.close().is_err() {
                    quarantine(gateway, profiles.clone());
                    return Err(poison());
                }
                return Err(e);
            }
        };
        debug_assert_eq!(handle.handle, registry.next);
        let composed = prepared.map(|_| {
            let f = RebaseFence::new(handle.clone());
            match &raw_scope {
                Some(r) => f.with_raw(r.clone()),
                None => f,
            }
        });
        Ok(Self {
            record,
            mounts,
            immutable,
            handle,
            profiles,
            gateway: Some(gateway),
            tx,
            composed,
            raw_scope,
        })
    }
    pub(crate) fn handle(&self) -> &DirectHandle {
        &self.handle
    }
    pub(crate) fn mount_plan(&self) -> &LaunchMountPlan {
        &self.mounts
    }
    pub(crate) fn ticket(&self) -> Ticket {
        self.tx.ticket()
    }
    pub(crate) fn phase(&self) -> Phase {
        self.tx.phase()
    }
    pub(crate) fn enabled(&self) -> bool {
        self.tx.enabled()
    }
    fn gateway(&self) -> Result<&DirectGatewayResource> {
        self.gateway.as_ref().ok_or_else(stale)
    }
    /// Same paused generation, exact saved mount and profile before resume.
    /// Caller connects its one actual private serial session and holds
    /// exclusive owner admission throughout; no new arbitrary console input.
    pub(crate) fn revalidate_paused(
        &self,
        registry: &mut Registry,
        store: &VmStore,
        h: &DirectHandle,
    ) -> Result<()> {
        if h != &self.handle
            || !self.profiles.same_state(&store.state)
            || !matches!(
                registry.direct_status(&store.state, h)?.as_str(),
                "prelaunch" | "paused"
            )
        {
            return Err(stale());
        }
        self.mounts.revalidate_paused(store)?;
        self.immutable.check(store, &self.record, &self.mounts)?;
        if !self.gateway()?.ready()? || self.gateway()?.enabled()? {
            return Err(stale());
        }
        Ok(())
    }
    fn apply(
        &mut self,
        registry: &mut Registry,
        store: &VmStore,
        h: &DirectHandle,
        before: &RegisteredVm,
        expected: Ticket,
        action: Action,
    ) -> Result<Ticket> {
        if poisoned() || self.composed.is_some() {
            return Err(poison());
        }
        // A stale caller/other VM is rejected without disturbing the live
        // authorized gate. An actual saved-state drift in Effects::check
        // below revokes that gate fail closed.
        if h != &self.handle
            || !before.same(&self.record)
            || !self.profiles.same_state(&store.state)
        {
            return Err(stale());
        }
        let gateway = self.gateway.as_ref().ok_or_else(stale)?;
        let mut io = LiveEffects {
            record: &mut self.record,
            mounts: &mut self.mounts,
            immutable: &mut self.immutable,
            pair: None,
            fence: None,
            registry,
            store,
            h,
            profiles: &self.profiles,
            gateway,
        };
        let result = match action {
            Action::Enable(on) => self.tx.set_enabled(expected, on, &mut io),
            Action::Replace(profile) => self.tx.replace(expected, profile, &mut io),
        };
        if self.tx.phase() == Phase::Poisoned {
            POISONED.store(true, Ordering::Release);
        }
        result
    }
    pub(crate) fn observe(
        &mut self,
        registry: &mut Registry,
        store: &VmStore,
        h: &DirectHandle,
    ) -> Result<()> {
        if poisoned() || self.composed.is_some() || h != &self.handle {
            return Err(stale());
        }
        if self.tx.phase() == Phase::DisabledFailure {
            // No retry/re-enable after a failed transaction; report a known
            // disabled gate only if its actual resource still confirms it.
            if !matches!(self.gateway()?.enabled(), Ok(false)) {
                return Err(poison());
            }
            return Ok(());
        }
        let gateway = self.gateway.as_ref().ok_or_else(stale)?;
        let mut io = LiveEffects {
            record: &mut self.record,
            mounts: &mut self.mounts,
            immutable: &mut self.immutable,
            pair: None,
            fence: None,
            registry,
            store,
            h,
            profiles: &self.profiles,
            gateway,
        };
        let result = self.tx.observe(&mut io);
        if self.tx.phase() == Phase::Poisoned {
            POISONED.store(true, Ordering::Release);
        }
        result
    }
    pub(crate) fn set_enabled(
        &mut self,
        registry: &mut Registry,
        store: &VmStore,
        h: &DirectHandle,
        before: &RegisteredVm,
        expected: Ticket,
        on: bool,
    ) -> Result<Ticket> {
        self.apply(registry, store, h, before, expected, Action::Enable(on))
    }
    pub(crate) fn replace(
        &mut self,
        registry: &mut Registry,
        store: &VmStore,
        h: &DirectHandle,
        before: &RegisteredVm,
        expected: Ticket,
        network: &Network,
    ) -> Result<Ticket> {
        // Validate exact existing local profile before any gate change.
        let next = self.profiles.id_for(network)?;
        self.apply(registry, store, h, before, expected, Action::Replace(next))
    }
    /// Exact record reconciliation after a confirmed or partially committed
    /// transition. Caller updates the one cached VmPool record under its
    /// existing owner guard. Unknown durable CAS cannot be accepted by
    /// reloading arbitrary state; no live geometry probe.
    pub(crate) fn reconciled_record(
        &self,
        registry: &mut Registry,
        store: &VmStore,
        h: &DirectHandle,
    ) -> Result<RegisteredVm> {
        if poisoned() || h != &self.handle || !self.profiles.same_state(&store.state) {
            return Err(stale());
        }
        registry.direct_poll(&store.state, h)?; // still the exact owned handle, not a recycled PID
        self.immutable.check(store, &self.record, &self.mounts)?;
        Ok(self.record.clone())
    }
    pub(crate) fn after_confirmed_reap(mut self) -> Result<()> {
        let mut gateway = self.gateway.take().ok_or_else(stale)?;
        if gateway.close().is_err() {
            quarantine(gateway, self.profiles.clone());
            return Err(poison());
        }
        Ok(())
    }
}
impl Drop for LiveNetworkResource {
    fn drop(&mut self) {
        if let Some(g) = self.gateway.take() {
            // Integration must never drop an active resource before reap.
            // Retain its exact ownership and require anchored owner recovery.
            quarantine(g, self.profiles.clone());
        }
    }
}
enum Action {
    Enable(bool),
    Replace(ProfileId),
}
struct LiveEffects<'a> {
    record: &'a mut RegisteredVm,
    mounts: &'a mut LaunchMountPlan,
    immutable: &'a mut StaticReceipt,
    pair: Option<Pair<'a>>,
    fence: Option<&'a mut RebaseFence<DirectHandle>>,
    registry: &'a mut Registry,
    store: &'a VmStore,
    h: &'a DirectHandle,
    profiles: &'a FixtureProfiles,
    gateway: &'a DirectGatewayResource,
}
impl Effects for LiveEffects<'_> {
    fn check(&mut self, profile: ProfileId, enabled: bool) -> Result<()> {
        if self.h.name != self.record.name
            || self
                .registry
                .direct_poll(&self.store.state, self.h)?
                .is_some()
            || self.registry.direct_status(&self.store.state, self.h)? != "running"
            || self.profiles.network(profile)? != self.record.network
        {
            return Err(stale());
        }
        self.immutable.check(self.store, self.record, self.mounts)?;
        if let Some(pair) = &self.pair {
            pair.check(self.registry, self.store, self.h, self.record)?;
            if self
                .fence
                .as_ref()
                .is_none_or(|f| f.phase() != composition::Phase::Ready)
            {
                return Err(stale());
            }
        }
        if !self.gateway.ready()? || self.gateway.enabled()? != enabled {
            return Err(stale());
        }
        Ok(())
    }
    fn disable(&mut self) -> Result<()> {
        self.gateway.set_enabled(false)?;
        if self.gateway.enabled()? {
            return Err(stale());
        }
        Ok(())
    }
    fn persist(&mut self, old: ProfileId, new: ProfileId) -> Result<()> {
        if self.profiles.network(old)? != self.record.network || self.gateway.enabled()? {
            return Err(stale());
        }
        self.immutable.check(self.store, self.record, self.mounts)?;
        if let Some(pair) = self.pair.as_mut() {
            let before = self.record.clone();
            let requested = self.profiles.network(new)?;
            let fence = self.fence.as_deref_mut().ok_or_else(stale)?;
            let mut effects = PairEffects {
                pair: pair.borrow(),
                record: self.record,
                mounts: self.mounts,
                immutable: self.immutable,
                registry: self.registry,
                store: self.store,
                handle: self.h,
                profiles: self.profiles,
                gateway: self.gateway,
            };
            let result = fence.transfer(
                self.h,
                composition::Kind::NetworkCas,
                &before,
                Some(&requested),
                &mut effects,
            );
            if fence.phase() == composition::Phase::Poisoned {
                return Err(poison());
            }
            return result.map(|_| ());
        }
        let network = self.profiles.network(new)?;
        let raw = network.persisted();
        self.store.state.owner_vm_compare_write(
            &self.record.name,
            "network.json",
            self.record.raw_network.as_deref(),
            &raw,
            self.record.dir,
        )?;
        // Exact acknowledged publication, so retain candidate even if
        // subsequent mount/effect validation fails. Caller may reconcile
        // only after confirming the actual expected saved bytes.
        self.record.raw_network = Some(raw);
        self.record.network = network;
        self.immutable.check(self.store, self.record, self.mounts)?;
        self.mounts.accept_live_metadata(self.store, self.record)
    }
    fn replace_disabled(&mut self, new: ProfileId) -> Result<()> {
        let n = self.profiles.network(new)?;
        if n != self.record.network || self.gateway.enabled()? {
            return Err(stale());
        }
        self.gateway
            .replace_disabled(DirectProxyConfig::from_owner_network(&n)?)
    }
    fn enable(&mut self) -> Result<()> {
        if let Some(pair) = self.pair.as_mut() {
            if pair.raw.is_some() {
                // In the mounted fixture every grant/regrant is preceded
                // by actual fixed pinned local readiness while gate off.
                if self.gateway.enabled()? {
                    return Err(stale());
                }
                pair.check(self.registry, self.store, self.h, self.record)?;
                if !pair.ssh.verify(self.registry, self.store, self.h)? {
                    return Err(stale());
                }
                pair.check(self.registry, self.store, self.h, self.record)?;
            }
        }
        self.gateway.set_enabled(true)
    }
}
#[cfg(test)]
mod tests;
