// Included inside vm_store.rs; exact existing attachment requirements, not
// permission to silently disable transports that are not consolidated yet.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct LiveRequirements {
    pub files: bool,
    pub bridge: bool,
    pub gateway: bool,
    pub ssh: bool,
    pub bootstrap: bool,
}
impl LiveRequirements {
    pub(crate) fn require_offline_fixture(self) -> Result<()> {
        self.require_fixture(false)
    }
    pub(crate) fn require_fixture(self, raw_files: bool) -> Result<()> {
        if self.files != raw_files || self.bridge || self.gateway || self.ssh || self.bootstrap {
            return Err(Error::Project("Configured live attachments/bootstrap are not yet available in the staged native owner"));
        }
        Ok(())
    }
    pub(crate) fn require_resources_fixture(self) -> Result<()> {
        if !self.files || !self.bridge || !self.gateway || self.ssh || self.bootstrap {
            return Err(Error::Project(
                "Only synthetic raw files, mock bridge, and disabled gateway are supported",
            ));
        }
        Ok(())
    }
}
impl VmStore {
    pub(crate) fn fixture_skills(&self) -> bool {
        self.skills
    }
    pub(crate) fn live_requirements(&self, record: &RegisteredVm) -> LiveRequirements {
        let ssh = record.hardware.ssh && record.ssh_port.is_some();
        let bridge = record.hardware.bridge;
        let enabled_pending = record.hardware.pending.iter().any(|d| match d {
            Device::Ssh => ssh,
            Device::Bridge => bridge,
            Device::Region => true,
        });
        // Offline only means actual persisted offline mode, not a legacy lab
        // profile silently substituted at admission. Existing native gateway
        // owner/Go data plane remain unchanged, not exercised by this fixture.
        LiveRequirements {
            files: self.skills || !record.shares.is_empty(),
            bridge,
            gateway: record.network.persisted() != b"\"offline\"",
            ssh,
            bootstrap: enabled_pending,
        }
    }
}
