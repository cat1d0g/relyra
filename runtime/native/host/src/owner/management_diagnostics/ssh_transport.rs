//! Included inside the existing ssh_ready module only in an explicit staged
//! fixture or the disposable compile driver. No separate SSH authority,
//! arbitrary command, provider invocation or different child runner.
use super::*;
use crate::owner::management_diagnostics::guest_status::{
    self, GuestQuery, GuestRead, ProbeReply, ReviewedModuleDigest, SyntheticGuestRead, ToolGroup,
};

struct BoundRead<'a> {
    resource: &'a mut SshResource,
    registry: &'a mut Registry,
    store: &'a VmStore,
    handle: &'a DirectHandle,
}
impl<'a> BoundRead<'a> {
    fn capture(
        resource: &'a mut SshResource,
        registry: &'a mut Registry,
        store: &'a VmStore,
        handle: &'a DirectHandle,
    ) -> Result<Self> {
        // SshResource construction already proves exact private supervised
        // fixture root, offline/no-mount/no-bridge, immutable VM and local
        // pinned SSH identity. Repeat that binding before every effect.
        if resource.record.network.persisted() != b"\"offline\""
            || resource.record.hardware.bridge
            || !resource.record.shares.is_empty()
            || store.fixture_skills()
        {
            return Err(stale());
        }
        resource.check(registry, store, handle, true)?;
        Ok(Self {
            resource,
            registry,
            store,
            handle,
        })
    }
}
impl GuestRead for BoundRead<'_> {
    fn read(&mut self, query: GuestQuery) -> Result<ProbeReply> {
        self.resource
            .check(self.registry, self.store, self.handle, true)?;
        // The actual Identity helper accepts only this enum and reuses the
        // same descriptor-pinned OpenSSH pre_exec/argv as fixed readiness.
        let mut cmd = self.resource.identity.diagnostic_command(query)?;
        let reply = self.resource.runner.run(&mut cmd, query.timeout())?;
        self.resource
            .check(self.registry, self.store, self.handle, true)?;
        // Runner bounds stdout/stderr DURING capture, preserves exact child
        // ownership on unknown wait/cleanup and suppresses raw stderr.
        reply.into_diagnostic()
    }
}
struct SyntheticRead<'a> {
    bound: BoundRead<'a>,
    digest: [u8; 32],
}
impl SyntheticRead<'_> {
    fn probe(
        &mut self,
        query: crate::owner::management_diagnostics::status_fixture::StatusProbe,
    ) -> Result<ProbeReply> {
        let b = &mut self.bound;
        b.resource.check(b.registry, b.store, b.handle, true)?;
        let mut cmd = b
            .resource
            .identity
            .status_fixture_command(query, self.digest)?;
        let reply = b.resource.runner.run(&mut cmd, Duration::from_secs(12))?;
        b.resource.check(b.registry, b.store, b.handle, true)?;
        if query
            == crate::owner::management_diagnostics::status_fixture::StatusProbe::FailedProducer
        {
            reply.into_expected_status_failure()
        } else {
            reply.into_diagnostic()
        }
    }
}
impl GuestRead for SyntheticRead<'_> {
    fn read(&mut self, query: GuestQuery) -> Result<ProbeReply> {
        self.probe(
            crate::owner::management_diagnostics::status_fixture::StatusProbe::for_read(query)?,
        )
    }
}
impl SyntheticGuestRead for SyntheticRead<'_> {
    fn failed_producer(&mut self) -> Result<ProbeReply> {
        self.probe(
            crate::owner::management_diagnostics::status_fixture::StatusProbe::FailedProducer,
        )
    }
}
// Authority failures are sticky for this exact retained SSH generation.
// A restored mount/pin receipt never renews authorization. Ordinary cache
// metadata rejection is intentionally outside this gate: no effect entered.
fn archive_binding(failed: &mut bool, result: Result<()>) -> Result<()> {
    if *failed {
        return Err(stale());
    }
    if result.is_err() {
        *failed = true;
    }
    result
}
#[cfg(test)]
#[test]
fn archive_authority_failure_sticks_after_receipt_restore() {
    let mut failed = false;
    assert!(archive_binding(&mut failed, Ok(())).is_ok());
    assert!(archive_binding(&mut failed, Err(stale())).is_err());
    assert!(failed);
    assert!(archive_binding(&mut failed, Ok(())).is_err());
    assert!(archive_binding(&mut false, Ok(())).is_ok()); // distinct generation
}
impl SshResource {
    fn check_archive_binding(
        &mut self,
        registry: &mut Registry,
        store: &VmStore,
        handle: &DirectHandle,
    ) -> Result<()> {
        let result = if self.record.network.persisted() != b"\"offline\""
            || self.record.hardware.bridge
            || !self.record.shares.is_empty()
            || store.fixture_skills()
        {
            Err(stale())
        } else {
            self.check(registry, store, handle, true)
        };
        archive_binding(&mut self.failed, result)
    }
    pub(crate) fn diagnostic_synthetic_archive(
        &mut self,
        registry: &mut Registry,
        store: &VmStore,
        handle: &DirectHandle,
        arch: crate::owner::management_diagnostics::bundle_status::Architecture,
    ) -> Result<serde_json::Value> {
        use crate::owner::management_diagnostics::bundle_status::pinned_archive::{
            ArchiveBytes, PinnedArchive,
        };
        const EXPECTED: ArchiveBytes = ArchiveBytes {
            size: 139,
            digest: [
                0x07, 0xc7, 0x41, 0xae, 0x26, 0xcc, 0xea, 0x78, 0xc0, 0x91, 0x8a, 0x58, 0x4f, 0x04,
                0x92, 0x05, 0x98, 0x2b, 0x7d, 0xbb, 0xc5, 0x87, 0x3b, 0x06, 0x2d, 0x91, 0x99, 0x7b,
                0xc9, 0x53, 0xf1, 0x21,
            ],
        };
        self.check_archive_binding(registry, store, handle)?;
        let deadline = Instant::now() + Duration::from_secs(12);
        let archive = PinnedArchive::capture_fixture(store.state.clone(), arch, deadline, EXPECTED)
            .map_err(|_| Error::Project("Synthetic archive fixture unavailable"))?;
        let stream = archive
            .stream(deadline)
            .map_err(|_| Error::Project("Synthetic archive fixture unavailable"))?;
        self.check_archive_binding(registry, store, handle)?;
        let mut cmd = match self.identity.archive_fixture_command() {
            Ok(command) => command,
            Err(error) => {
                self.failed = true;
                return Err(error);
            }
        };
        let result = self.runner.run_archive(
            &mut cmd,
            stream,
            deadline.saturating_duration_since(Instant::now()),
        )?;
        self.check_archive_binding(registry, store, handle)?;
        if result != EXPECTED || Instant::now() >= deadline {
            return Err(stale());
        }
        Ok(serde_json::json!({"synthetic_fixture":true,"verified":true,"bytes":result.size}))
    }
    pub(crate) fn diagnostic_synthetic_status(
        &mut self,
        registry: &mut Registry,
        store: &VmStore,
        handle: &DirectHandle,
        asset: &crate::release_bundle::ReviewedStatusFilter,
    ) -> Result<serde_json::Value> {
        let alias = self.record.name.clone();
        let bound = BoundRead::capture(self, registry, store, handle)?;
        guest_status::synthetic_fixture_ready(
            &mut SyntheticRead {
                bound,
                digest: asset.digest(),
            },
            &alias,
        )
    }
    pub(crate) fn diagnostic_tools(
        &mut self,
        registry: &mut Registry,
        store: &VmStore,
        handle: &DirectHandle,
        group: ToolGroup,
    ) -> Result<serde_json::Value> {
        let mut read = BoundRead::capture(self, registry, store, handle)?;
        guest_status::tools(&mut read, group)
    }
    pub(crate) fn diagnostic_fixture_paseo(
        &mut self,
        registry: &mut Registry,
        store: &VmStore,
        handle: &DirectHandle,
    ) -> Result<serde_json::Value> {
        let alias = self.record.name.clone();
        let mut read = BoundRead::capture(self, registry, store, handle)?;
        guest_status::fixture_uninstalled_paseo(&mut read, &alias)
    }
    pub(crate) fn diagnostic_paseo(
        &mut self,
        registry: &mut Registry,
        store: &VmStore,
        handle: &DirectHandle,
        digest: Option<ReviewedModuleDigest>,
    ) -> Result<serde_json::Value> {
        let alias = self.record.name.clone();
        let mut read = BoundRead::capture(self, registry, store, handle)?;
        guest_status::paseo_status(&mut read, &alias, digest)
    }
}
