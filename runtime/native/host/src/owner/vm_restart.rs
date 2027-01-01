//! Isolated direct-owner restart prerequisite. Plain offline supervised
//! fixture only; no mount/SSH/gateway/bridge/agent resources. The current
//! LivePool owns both effects and exact Registry receipts. No new executor,
//! arbitrary PID, launch arguments from HTTP, or retry after uncertainty.
use super::*;
use crate::{owner::vm_store::RegisteredVm, qmp_registry::checked_launch_args};

const NOT_RUNNING: Error = Error::Project("VM not running");
const UNCERTAIN_RESTART: Error = Error::State("Native VM restart ownership uncertain");
const RESTART_UNSUPPORTED: Error =
    Error::Project("Only plain offline native VM restart is admitted");

#[derive(PartialEq, Eq)]
struct RestartGeneration<G> {
    child: G,
    terminal: String,
}
impl<G: Eq> RestartGeneration<G> {
    fn distinct(&self, other: &Self) -> bool {
        self.child != other.child && self.terminal != other.terminal
    }
}

/// A stopped/full geometry and mount receipt captured before disruption
/// (native geometry reads pinned file/header; no qemu-img or child launch).
/// Caller retains the exclusive owner/Registry lock until this intent is
/// consumed. Never accept refreshed metadata or a replacement generation.
struct RestartIntent<G> {
    plan: LaunchMountPlan,
    old: RestartGeneration<G>,
}
struct ReadyRestart<G> {
    intent: RestartIntent<G>,
}
impl<G: Eq> RestartIntent<G> {
    fn capture(
        store: &VmStore,
        record: &RegisteredVm,
        old: Option<RestartGeneration<G>>,
        registry_present: bool,
    ) -> Result<Self> {
        if old.is_some() != registry_present {
            return Err(UNCERTAIN_RESTART);
        }
        // Core VmAction::Restart: stopped is an error,
        // never reinterpret restart as start.
        if !registry_present {
            return Err(NOT_RUNNING);
        }
        let old = old.ok_or(NOT_RUNNING)?;
        let plan = LaunchMountPlan::capture(store, record, store.home())?;
        let fresh = plan.record();
        store.live_requirements(fresh).require_offline_fixture()?;
        if plan.catalog().files_required()
            || plan.catalog().has_skills()
            || !plan.catalog().optional_keys()?.is_empty()
        {
            return Err(RESTART_UNSUPPORTED);
        }
        let geometry = fresh
            .geometry
            .as_ref()
            .ok_or(Error::State("VM disk geometry unavailable"))?;
        if fresh.manifest.get("disk_gib").is_some()
            && fresh.manifest["disk_gib"].as_u64() != Some(u64::from(geometry.gib))
        {
            return Err(Error::State(
                "Метаданные диска не совпадают с фактическим размером",
            ));
        }
        plan.revalidate(store)?;
        Ok(Self { plan, old })
    }
    fn before_stop(
        &self,
        store: &VmStore,
        current: Option<&RestartGeneration<G>>,
        registry_present: bool,
    ) -> Result<()> {
        if !registry_present || current != Some(&self.old) {
            return Err(UNCERTAIN_RESTART);
        }
        self.plan.revalidate(store)
    }
    /// One exact stop callback. A failed/ambiguous stop never creates a
    /// start permit, even if a separate observation might look stopped.
    fn stop_verified(
        self,
        store: &VmStore,
        stop: impl FnOnce() -> Result<(bool, bool)>,
    ) -> Result<ReadyRestart<G>> {
        let (live_present, registry_present) = stop()?;
        self.ready_after_reap(store, live_present, registry_present)
    }
    /// Called only after the actual owner's stop returned successful exact
    /// reap and all owned resources closed. Presence of any slot, including
    /// a different generation, is uncertainty, not a permission to start.
    fn ready_after_reap(
        self,
        store: &VmStore,
        live_present: bool,
        registry_present: bool,
    ) -> Result<ReadyRestart<G>> {
        if live_present || registry_present {
            return Err(UNCERTAIN_RESTART);
        }
        self.plan.revalidate(store)?;
        Ok(ReadyRestart { intent: self })
    }
}
impl<G: Eq> ReadyRestart<G> {
    /// Consuming, one start invocation. No retry on stale state, error,
    /// ambiguous response or same generation. Actual start path still
    /// performs its own fresh verified stopped-admission transaction.
    fn start_once(
        self,
        store: &VmStore,
        effect: impl FnOnce(&RegisteredVm) -> Result<RestartGeneration<G>>,
    ) -> Result<()> {
        self.intent.plan.revalidate(store)?;
        let next = effect(self.intent.plan.record())?;
        if !self.intent.old.distinct(&next) {
            return Err(UNCERTAIN_RESTART);
        }
        Ok(())
    }
}
impl LivePool {
    /// This initial native route is explicitly plain offline only. A
    /// different staged mode requires its own real resource/cleanup parity
    /// proof; never silently drop mounts, SSH, gateway or bootstrap.
    pub(crate) fn restart_plain(&mut self, name: &str, expected_terminal: &str) -> Result<()> {
        if expected_terminal.len() != 32
            || !expected_terminal
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
        {
            return Err(Error::Invalid);
        }
        if self.raw_fixture.is_some()
            || self.dynamic_repo.is_some()
            || self.resources_fixture.is_some()
            || self.fixed_shell.is_some()
            || self.skills_fixture
            || self.path_fixture
            || self.ssh_fixture
            || self.network_fixture.is_some()
            || self.pool.store.fixture_skills()
            || self.live_console_owner.is_some()
        {
            return Err(RESTART_UNSUPPORTED);
        }
        let state = self.state();
        self.supervisor.verify(&state)?;
        if self.pool.leases.contains_key(name) {
            return Err(BUSY);
        }
        self.reap(name)?;
        let Some(old) = self.live.get(name) else {
            return Err(if self.pool.qmp.owner_has_vm(&state, name) {
                UNCERTAIN_RESTART
            } else {
                NOT_RUNNING
            });
        };
        if old.terminal != expected_terminal {
            return Err(Error::Project("Сеанс терминала устарел"));
        }
        if old.kind != LiveKind::Disk
            || old.uncertain
            || old.ssh.is_some()
            || old.input_console.is_some()
            || old.files.is_some()
            || old.bridge.is_some()
            || old.gateway.is_some()
            || old.network.is_some()
            || old.dynamic_checkout.is_some()
        {
            return Err(RESTART_UNSUPPORTED);
        }
        old.mount_plan
            .as_ref()
            .ok_or(UNCERTAIN_RESTART)?
            .verify_attached(&self.pool.store)?;
        let old = RestartGeneration {
            child: old.handle.clone(),
            terminal: old.terminal.clone(),
        };
        let intent = RestartIntent::capture(
            &self.pool.store,
            self.pool.record(name)?,
            Some(old),
            self.pool.qmp.owner_has_vm(&state, name),
        )?;

        // Run the SAME safe launch argument validator before destroying
        // the old VM. Only a fresh empty private temporary transport path
        // is allocated here; it is checked and removed before any stop.
        // No child, socket, listener or launch until after verified reap.
        let target = lyra_runtime_core::HostTarget::current().map_err(Error::Project)?;
        let binary = crate::binary(&target)?;
        let validation = OwnedTransport::new()?;
        let socket = validation.socket();
        let record = intent.plan.record();
        let validated = checked_launch_args(
            &state,
            &target,
            &binary,
            CheckedLaunch {
                name,
                expected_revision: record.revision.as_deref(),
                console: &socket,
                memory: record.hardware.memory,
                cpus: record.hardware.cpus,
                network: 1,
                ssh_port: 0,
                fixture_port: 0,
                files: false,
                bridge: false,
            },
            None,
        );
        // No possible child here; use exact checked directory removal.
        validation.after_reap()?;
        validated?;

        self.supervisor.verify(&state)?;
        let old = self.live.get(name).map(|vm| RestartGeneration {
            child: vm.handle.clone(),
            terminal: vm.terminal.clone(),
        });
        intent.before_stop(
            &self.pool.store,
            old.as_ref(),
            self.pool.qmp.owner_has_vm(&state, name),
        )?;
        // Existing graceful QMP stop intentionally retains exact live
        // generation/resources on timeout. A failure MUST exit before start.
        let store = self.pool.store.clone();
        let ready = intent.stop_verified(&store, || {
            self.stop(name)?;
            self.supervisor.verify(&state)?;
            Ok((
                self.live.contains_key(name),
                self.pool.qmp.owner_has_vm(&state, name),
            ))
        })?;
        let mut start_invoked = false;
        let mut start_reported = false;
        let outcome = ready.start_once(&store, |record| {
            if self.pool.leases.contains_key(name)
                || self.failed_cleanup.contains(name)
                || self.live.contains_key(name)
                || self.pool.qmp.owner_has_vm(&state, name)
                || !self.pool.record(name)?.same(record)
            {
                return Err(UNCERTAIN_RESTART);
            }
            start_invoked = true;
            self.start_offline(name)?;
            start_reported = true;
            let next = self.live.get(name).ok_or(UNCERTAIN_RESTART)?;
            if next.kind != LiveKind::Disk
                || next.uncertain
                || !self.pool.qmp.owner_has_vm(&state, name)
            {
                return Err(UNCERTAIN_RESTART);
            }
            Ok(RestartGeneration {
                child: next.handle.clone(),
                terminal: next.terminal.clone(),
            })
        });
        // A new child was reported or is still owned but the exact new
        // generation proof failed. Keep the existing sticky supervisor
        // recovery fence; never admit another start to this overlay.
        if outcome.is_err()
            && (start_reported
                || start_invoked
                    && (self.live.contains_key(name) || self.pool.qmp.owner_has_vm(&state, name)))
        {
            self.failed_cleanup.insert(name.into());
        }
        outcome
    }
}

#[cfg(test)]
#[path = "vm_restart_tests.rs"]
mod tests;
