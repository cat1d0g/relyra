// Included in the same live VmPool. Only the explicit management fixture
// calls these operations; no project mount, provider, ordinary shell,
// arbitrary SSH or production authority is added.
impl LivePool {
    pub(crate) fn prepare_ordinary_preview(
        &self,
        session: &crate::projects::controller::Session,
        key: &str,
        filters: &Value,
        gate: &crate::owner::management_diagnostics::project_preview::PreviewGate,
    ) -> Result<crate::owner::management_diagnostics::project_preview::PreparedPreview> {
        crate::owner::management_diagnostics::project_preview::PreparedPreview::capture_ordinary(
            &self.pool.store,
            self.supervisor.clone(),
            session,
            key,
            filters,
            gate,
        )
    }
    pub(crate) fn check_management_project(&self, path: &Path) -> Result<()> {
        let state = self.state();
        self.supervisor.verify(&state)?;
        let expected = state.path().parent().ok_or(Error::Invalid)?.join("project");
        let m = fs::symlink_metadata(&expected)?;
        if path != expected
            || !m.is_dir()
            || m.uid() != unsafe { libc::geteuid() }
            || m.mode() & 0o077 != 0
            || expected.canonicalize()? != expected
        {
            return Err(Error::Project(
                "Only the private synthetic preview project is admitted",
            ));
        }
        Ok(())
    }
    pub(crate) fn prepare_management_preview(
        &self,
        key: &str,
        filters: &Value,
        gate: &crate::owner::management_diagnostics::project_preview::PreviewGate,
    ) -> Result<crate::owner::management_diagnostics::project_preview::PreparedPreview> {
        if !self.ssh_fixture {
            return Err(Error::Invalid);
        }
        crate::owner::management_diagnostics::project_preview::PreparedPreview::capture(
            &self.pool.store,
            &self.supervisor,
            key,
            filters,
            gate,
        )
    }
    pub(crate) fn management_tools(
        &mut self,
        name: &str,
        group: crate::owner::management_diagnostics::guest_status::ToolGroup,
    ) -> Result<Value> {
        self.reap(name)?;
        if !self.ssh_fixture || self.pool.leases.contains_key(name) {
            return Err(BUSY);
        }
        let vm = self.live.get_mut(name).ok_or(UNKNOWN)?;
        let resource = vm.ssh.as_mut().ok_or(UNKNOWN)?;
        let result =
            resource.diagnostic_tools(&mut self.pool.qmp, &self.pool.store, &vm.handle, group);
        if !resource.can_cleanup() {
            std::process::exit(1);
        }
        result
    }
    pub(crate) fn management_synthetic_archive(
        &mut self,
        name: &str,
        terminal: &str,
        arch: crate::owner::management_diagnostics::bundle_status::Architecture,
    ) -> Result<Value> {
        self.reap(name)?;
        let authority = self.supervisor.verify(&self.state());
        if !self.ssh_fixture || self.pool.leases.contains_key(name) {
            return Err(BUSY);
        }
        let vm = self.live.get_mut(name).ok_or(UNKNOWN)?;
        if vm.uncertain || vm.mount_authority_lost || terminal != vm.terminal {
            return Err(Error::Project("Synthetic archive generation changed"));
        }
        if let Err(error) = authority {
            vm.mount_authority_lost = true;
            return Err(error);
        }
        let resource = vm.ssh.as_mut().ok_or(UNKNOWN)?;
        let result = resource.diagnostic_synthetic_archive(
            &mut self.pool.qmp,
            &self.pool.store,
            &vm.handle,
            arch,
        );
        if !resource.can_cleanup() {
            std::process::exit(1);
        }
        result
    }
    pub(crate) fn management_synthetic_status(
        &mut self,
        name: &str,
        asset: &crate::release_bundle::ReviewedStatusFilter,
    ) -> Result<Value> {
        self.reap(name)?;
        if !self.ssh_fixture || self.pool.leases.contains_key(name) {
            return Err(BUSY);
        }
        let vm = self.live.get_mut(name).ok_or(UNKNOWN)?;
        let resource = vm.ssh.as_mut().ok_or(UNKNOWN)?;
        let result = resource.diagnostic_synthetic_status(
            &mut self.pool.qmp,
            &self.pool.store,
            &vm.handle,
            asset,
        );
        if !resource.can_cleanup() {
            std::process::exit(1);
        }
        result
    }
    pub(crate) fn management_paseo(&mut self, name: &str) -> Result<Value> {
        self.reap(name)?;
        if !self.ssh_fixture || self.pool.leases.contains_key(name) {
            return Err(BUSY);
        }
        let vm = self.live.get_mut(name).ok_or(UNKNOWN)?;
        let resource = vm.ssh.as_mut().ok_or(UNKNOWN)?;
        // Actual fixture only checks absence via fixed path; an installed
        // CLI is explicitly refused, not invoked or repaired.
        let result =
            resource.diagnostic_fixture_paseo(&mut self.pool.qmp, &self.pool.store, &vm.handle);
        if !resource.can_cleanup() {
            std::process::exit(1);
        }
        result
    }
}
