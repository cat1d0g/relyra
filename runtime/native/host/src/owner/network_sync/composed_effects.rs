//! Exact sealed paired resource adapter, only the explicit native bundle
//! synthetic local fixture. No new writer, endpoint or executor.
use super::*;
use composition::{Acknowledgment, Kind, RawFixtureReceipt};
use lyra_runtime_core::file_service::FixtureFileWorker;
pub(crate) struct PeerBinding<'a> {
    pub ssh: &'a mut SshResource,
    pub pool: &'a mut RegisteredVm,
    pub files: Option<&'a FixtureFileWorker>,
}

pub(super) struct Pair<'a> {
    pub ssh: &'a mut SshResource,
    pub pool: &'a mut RegisteredVm,
    pub files: Option<&'a FixtureFileWorker>,
    pub raw: Option<&'a Arc<RawFixtureReceipt>>,
}
impl Pair<'_> {
    pub(super) fn borrow(&mut self) -> Pair<'_> {
        Pair {
            ssh: self.ssh,
            pool: self.pool,
            files: self.files,
            raw: self.raw,
        }
    }
    pub(super) fn check_scope(&self, store: &VmStore, record: &RegisteredVm) -> Result<()> {
        if !self.ssh.same_raw_scope(self.raw) {
            return Err(stale());
        }
        match (self.raw, self.files) {
            (None, None) if record.shares.is_empty() => Ok(()),
            (Some(raw), Some(worker))
                if !worker.finished() && self.ssh.console().is_some_and(|c| !c.is_closed()) =>
            {
                raw.check(store, record)
            }
            _ => Err(stale()),
        }
    }
    pub(super) fn check(
        &self,
        registry: &mut Registry,
        store: &VmStore,
        handle: &DirectHandle,
        record: &RegisteredVm,
    ) -> Result<()> {
        self.check_scope(store, record)?;
        if !composition::exact(self.pool, record)
            || !composition::exact(self.ssh.composition_record(), record)
        {
            return Err(stale());
        }
        composition::verify_saved(store, record)?;
        self.ssh.check(registry, store, handle, true)
    }
}
pub(super) struct PairEffects<'a> {
    pub pair: Pair<'a>,
    pub record: &'a mut RegisteredVm,
    pub mounts: &'a mut LaunchMountPlan,
    pub immutable: &'a mut StaticReceipt,
    pub registry: &'a mut Registry,
    pub store: &'a VmStore,
    pub handle: &'a DirectHandle,
    pub profiles: &'a FixtureProfiles,
    pub gateway: &'a DirectGatewayResource,
}
impl PairEffects<'_> {
    fn check_generation(&mut self, h: &DirectHandle) -> Result<()> {
        if h != self.handle
            || h != self.pair.ssh.handle()
            || h.name != self.record.name
            || !self.profiles.same_state(&self.store.state)
            || self.registry.direct_poll(&self.store.state, h)?.is_some()
            || self.registry.direct_status(&self.store.state, h)? != "running"
        {
            return Err(stale());
        }
        self.pair.check_scope(self.store, self.record)
    }
}
impl composition::Effects<DirectHandle> for PairEffects<'_> {
    fn disabled(&mut self, h: &DirectHandle) -> Result<bool> {
        if h != self.handle || h != self.pair.ssh.handle() {
            return Err(stale());
        }
        Ok(self.gateway.ready()? && !self.gateway.enabled()?)
    }
    fn admit(
        &mut self,
        h: &DirectHandle,
        _: Kind,
        before: &RegisteredVm,
        requested: Option<&Network>,
    ) -> Result<()> {
        self.check_generation(h)?;
        if !composition::exact(self.record, before) || self.gateway.enabled()? {
            return Err(stale());
        }
        self.profiles.id_for(&before.network)?;
        if let Some(n) = requested {
            self.profiles.id_for(n)?;
        }
        self.immutable.check(self.store, before, self.mounts)?;
        self.pair.check(self.registry, self.store, h, before)
    }
    fn acknowledge(
        &mut self,
        h: &DirectHandle,
        kind: Kind,
        before: &RegisteredVm,
        requested: Option<&Network>,
    ) -> Result<Acknowledgment> {
        self.check_generation(h)?;
        if self.gateway.enabled()? {
            return Err(stale());
        }
        match kind {
            Kind::SshBootstrap => {
                let completed = self.pair.ssh.bootstrap(self.registry, self.store, h);
                if !self.pair.ssh.can_cleanup() {
                    return Err(poison());
                }
                // Exact typed acknowledgment, even after a known partial
                // effect; never load arbitrary saved current record.
                let current = self
                    .pair
                    .ssh
                    .reconcile(self.registry, self.store, h, before)?;
                if completed.is_ok() {
                    Ok(Acknowledgment::Complete(current))
                } else {
                    Ok(Acknowledgment::PartialSsh(current))
                }
            }
            Kind::NetworkCas => {
                let requested = requested.ok_or_else(stale)?;
                self.profiles.id_for(requested)?;
                self.pair.check(self.registry, self.store, h, before)?;
                let raw = requested.persisted();
                self.store.state.owner_vm_compare_write(
                    &before.name,
                    "network.json",
                    before.raw_network.as_deref(),
                    &raw,
                    before.dir,
                )?;
                let mut after = before.clone();
                after.raw_network = Some(raw);
                after.network = requested.clone();
                Ok(Acknowledgment::Complete(after))
            }
        }
    }
    fn verify_saved(&mut self, h: &DirectHandle, after: &RegisteredVm) -> Result<()> {
        self.check_generation(h)?;
        if self.gateway.enabled()? {
            return Err(stale());
        }
        composition::verify_saved(self.store, after)
    }
    fn rebase_ssh(
        &mut self,
        h: &DirectHandle,
        before: &RegisteredVm,
        after: &RegisteredVm,
    ) -> Result<()> {
        self.verify_saved(h, after)?;
        if composition::exact(self.pair.ssh.composition_record(), after) {
            // Bootstrap::reconcile already moved the same owned SSH
            // resource to the exact acknowledged record; never redo it.
            Ok(())
        } else {
            self.pair
                .ssh
                .accept_network_receipt(self.registry, self.store, h, before, after)
        }
    }
    fn rebase_gateway(
        &mut self,
        h: &DirectHandle,
        before: &RegisteredVm,
        after: &RegisteredVm,
    ) -> Result<()> {
        self.verify_saved(h, after)?;
        if !composition::exact(self.record, before) {
            return Err(stale());
        }
        let receipt = StaticReceipt::capture(self.store, after)?;
        receipt.check(self.store, after, self.mounts)?;
        self.mounts.accept_live_metadata(self.store, after)?;
        *self.immutable = receipt;
        *self.record = after.clone();
        Ok(())
    }
    fn publish(
        &mut self,
        h: &DirectHandle,
        before: &RegisteredVm,
        after: &RegisteredVm,
    ) -> Result<()> {
        self.verify_saved(h, after)?;
        if !composition::exact(self.pair.pool, before)
            || !composition::exact(self.pair.ssh.composition_record(), after)
            || !composition::exact(self.record, after)
        {
            return Err(stale());
        }
        *self.pair.pool = after.clone();
        Ok(())
    }
    fn verify_all(&mut self, h: &DirectHandle, after: &RegisteredVm) -> Result<()> {
        self.verify_saved(h, after)?;
        if !composition::exact(self.record, after) {
            return Err(stale());
        }
        self.immutable.check(self.store, after, self.mounts)?;
        self.pair.check(self.registry, self.store, h, after)
    }
}

impl LiveNetworkResource {
    pub(crate) fn combined(&self) -> bool {
        self.composed.is_some()
    }
    /// Revoke this exact owned gate on observed serial mount ACK loss,
    /// independent of persisted metadata/worker liveness. No arbitrary
    /// process action or retry. Initially disabled boot is unaffected.
    pub(crate) fn invalidate_mount_ack(&mut self, h: &DirectHandle) -> Result<()> {
        if self.raw_scope.is_none() || !self.tx.enabled() {
            return Ok(());
        }
        if h != &self.handle {
            return Err(poison());
        }
        let gateway = self.gateway.as_ref().ok_or_else(poison)?;
        let result = self.tx.observed_mount_loss(|| {
            gateway.set_enabled(false)?;
            if gateway.enabled()? {
                return Err(stale());
            }
            Ok(())
        });
        if self.tx.phase() == Phase::Poisoned {
            return Err(poison());
        }
        result
    }
    pub(crate) fn receipt_recovery_required(&self) -> bool {
        self.composed
            .as_ref()
            .is_some_and(|f| f.phase() != composition::Phase::Ready)
    }
    pub(crate) fn bootstrap_combined(
        &mut self,
        registry: &mut Registry,
        store: &VmStore,
        h: &DirectHandle,
        peer: PeerBinding<'_>,
    ) -> Result<()> {
        let before = self.record.clone();
        let fence = self.composed.as_mut().ok_or_else(stale)?;
        if h != &self.handle || self.tx.phase() != Phase::Healthy || self.tx.enabled() {
            return Err(stale());
        }
        let gateway = self.gateway.as_ref().ok_or_else(stale)?;
        let mut io = PairEffects {
            pair: Pair {
                ssh: peer.ssh,
                pool: peer.pool,
                files: peer.files,
                raw: self.raw_scope.as_ref(),
            },
            record: &mut self.record,
            mounts: &mut self.mounts,
            immutable: &mut self.immutable,
            registry,
            store,
            handle: h,
            profiles: &self.profiles,
            gateway,
        };
        let result = fence.transfer(h, Kind::SshBootstrap, &before, None, &mut io);
        if fence.phase() == composition::Phase::Poisoned {
            return Err(poison());
        }
        result.map(|_| ())
    }
    fn combined_io<'a>(
        &'a mut self,
        registry: &'a mut Registry,
        store: &'a VmStore,
        h: &'a DirectHandle,
        peer: PeerBinding<'a>,
    ) -> Result<(&'a mut Transaction, LiveEffects<'a>)> {
        if poisoned() || h != &self.handle || !self.profiles.same_state(&store.state) {
            return Err(stale());
        }
        let fence = self.composed.as_mut().ok_or_else(stale)?;
        let gateway = self.gateway.as_ref().ok_or_else(stale)?;
        Ok((
            &mut self.tx,
            LiveEffects {
                record: &mut self.record,
                mounts: &mut self.mounts,
                immutable: &mut self.immutable,
                registry,
                store,
                h,
                profiles: &self.profiles,
                gateway,
                pair: Some(Pair {
                    ssh: peer.ssh,
                    pool: peer.pool,
                    files: peer.files,
                    raw: self.raw_scope.as_ref(),
                }),
                fence: Some(fence),
            },
        ))
    }
    pub(crate) fn change_combined(
        &mut self,
        registry: &mut Registry,
        store: &VmStore,
        h: &DirectHandle,
        peer: PeerBinding<'_>,
        request: (Ticket, std::result::Result<Network, bool>),
    ) -> Result<()> {
        let (expected, change) = request;
        let action = match change {
            Ok(n) => Action::Replace(self.profiles.id_for(&n)?),
            Err(on) => Action::Enable(on),
        };
        let (tx, mut io) = self.combined_io(registry, store, h, peer)?;
        let result = match action {
            Action::Enable(on) => tx.set_enabled(expected, on, &mut io),
            Action::Replace(p) => tx.replace(expected, p, &mut io),
        };
        if tx.phase() == Phase::Poisoned {
            return Err(poison());
        }
        result.map(|_| ())
    }
    pub(crate) fn observe_combined(
        &mut self,
        registry: &mut Registry,
        store: &VmStore,
        h: &DirectHandle,
        peer: PeerBinding<'_>,
    ) -> Result<()> {
        if self.tx.phase() == Phase::DisabledFailure {
            // Do not admit any further local SSH or enable operation even
            // if metadata is later restored. Only prove gate disabled.
            if !matches!(self.gateway()?.enabled(), Ok(false)) {
                return Err(poison());
            }
            return Err(stale());
        }
        let (tx, mut io) = self.combined_io(registry, store, h, peer)?;
        let result = tx.observe(&mut io);
        if tx.phase() == Phase::Poisoned {
            return Err(poison());
        }
        result
    }
}
