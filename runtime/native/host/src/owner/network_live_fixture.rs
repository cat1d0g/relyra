// Included in the one native LivePool. Explicit trusted-bundle synthetic
// local gateway mode only: no user endpoints, commands, bridge or files.
/// Existing single-project file policies only. Chosen by the explicit
/// trusted fixture mode, never by a request, guest, or profile update.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum CombinedMountFixture {
    Raw,
    ProjectPath,
    MultiRaw,
    MultiRawSkills,
}
impl CombinedMountFixture {
    fn is_multi(self) -> bool {
        matches!(self, Self::MultiRaw | Self::MultiRawSkills)
    }
    fn has_skills(self) -> bool {
        self == Self::MultiRawSkills
    }
    fn policy(self) -> ContentPolicy {
        match self {
            Self::Raw | Self::MultiRaw | Self::MultiRawSkills => ContentPolicy::DisposableRaw,
            Self::ProjectPath => ContentPolicy::DisposableProjectPath,
        }
    }
    fn marker(self) -> &'static [u8] {
        match self {
            Self::Raw => b"LYRA_RAW_FILE_OK",
            Self::MultiRaw => b"LYRA_MULTI_RAW_FILE_OK",
            Self::MultiRawSkills => b"LYRA_MULTI_RAW_SKILLS_OK",
            Self::ProjectPath => b"LYRA_PROJECT_PATH_OK",
        }
    }
    fn completed(self, lost: bool, output: &[u8]) -> bool {
        // QEMU serial carries terminal carriage-return records as well as
        // LF lines (existing console InputAcknowledgement witness:
        // ESC[?2004l CR marker CR). Require a witnessed left delimiter
        // within this snapshot, and exact whole record with right
        // delimiter. The first segment may be a partial preceding line.
        exact_witness(self.marker(), lost, output)
    }
}
fn exact_witness(marker: &[u8], lost: bool, output: &[u8]) -> bool {
    !lost
        && output
            .split_inclusive(|b| matches!(b, b'\r' | b'\n'))
            .skip(1)
            .any(|record| {
                matches!(record.last(), Some(b'\r' | b'\n'))
                    && &record[..record.len() - 1] == marker
            })
}
#[cfg(test)]
mod combined_mount_witness_tests {
    use super::*;
    #[test]
    fn exact_mode_specific_terminal_evidence_only() {
        let raw = CombinedMountFixture::Raw;
        let path = CombinedMountFixture::ProjectPath;
        for (mode, other) in [
            (raw, path),
            (path, raw),
            (CombinedMountFixture::MultiRaw, raw),
            (raw, CombinedMountFixture::MultiRaw),
        ] {
            let line = [b"\n".as_slice(), mode.marker(), b"\r\n"].concat();
            assert!(mode.completed(false, &line));
            // Exact known terminal framing, previously tested by the
            // native ConsoleSession input ACK scanner.
            let framed = [b"\x1b[?2004l\r".as_slice(), mode.marker(), b"\r"].concat();
            assert!(mode.completed(false, &framed));
            assert!(mode.completed(false, &[b"\n".as_slice(), mode.marker(), b"\n"].concat()));
            assert!(!mode.completed(
                false,
                &[b"\x1b[?2004l".as_slice(), mode.marker(), b"\r"].concat()
            ));
            assert!(!mode.completed(false, &[mode.marker(), b"_suffix\r"].concat()));
            assert!(!mode.completed(true, &line));
            assert!(!mode.completed(false, mode.marker()));
            assert!(!mode.completed(false, &[mode.marker(), b"\r"].concat()));
            assert!(!mode.completed(
                false,
                &[b"prefix".as_slice(), mode.marker(), b"\n"].concat()
            ));
            assert!(!mode.completed(false, &[other.marker(), b"\r\n"].concat()));
            assert!(!mode.completed(false, b"LYRA_NET_PROBE_A\r\n"));
            assert!(!mode.completed(false, &mode.marker()[..mode.marker().len() - 1]));
        }
    }
}
struct LocalNetworkFixture {
    source: PathBuf,
    profiles: Arc<FixtureProfiles>,
    combined: bool,
    mount: Option<CombinedMountFixture>,
}
impl LivePool {
    pub(crate) fn with_network_fixture(
        mut self,
        source: PathBuf,
        combined: bool,
        mount: Option<CombinedMountFixture>,
    ) -> Result<Self> {
        let state = self.state();
        self.supervisor.verify(&state)?;
        if (mount.is_some() && !combined)
            || self.raw_fixture.is_some()
            || self.multi_raw_fixture.is_some()
            || self.resources_fixture.is_some()
            || self.ssh_fixture
            || self.skills_fixture
            || self.path_fixture
            || self.fixed_shell.is_some()
            || self.pool.store.fixture_skills()
                != mount.is_some_and(CombinedMountFixture::has_skills)
            || self.network_fixture.is_some()
        {
            return Err(Error::Invalid);
        }
        ReviewedGatewayBinary::from_owner_cache(state.owner_vm_gateway_cache()?, &source)?;
        let profiles = FixtureProfiles::for_owner(&self.supervisor, state)?;
        self.ssh_fixture = combined;
        self.network_fixture = Some(LocalNetworkFixture {
            source,
            profiles,
            combined,
            mount,
        });
        Ok(self)
    }
    pub(crate) fn check_network_fixture(&self, n: &Network) -> Result<()> {
        self.network_fixture
            .as_ref()
            .ok_or(Error::Invalid)?
            .profiles
            .id_for(n)?;
        Ok(())
    }
    pub(crate) fn network_fixture_profiles(&self) -> Result<Value> {
        let Some(f) = &self.network_fixture else {
            return Ok(Value::Null);
        };
        let public =
            |id| -> Result<Value> { Ok(f.profiles.network(id)?.public()["proxy_address"].clone()) };
        Ok(
            json!({"primary":public(ProfileId::Primary)?,"secondary":public(ProfileId::Secondary)?,"reject":public(ProfileId::Reject)?}),
        )
    }
    pub(crate) fn network_fixture_stats(&self) -> Value {
        let Some(f) = &self.network_fixture else {
            return Value::Null;
        };
        let stats = |id| {
            let (requests, closed) = f.profiles.stats(id);
            json!({"requests":requests,"closed":closed})
        };
        json!({"primary":stats(ProfileId::Primary),"secondary":stats(ProfileId::Secondary),"reject":stats(ProfileId::Reject)})
    }
    pub(crate) fn network_fixture_enabled(&self, name: &str) -> bool {
        self.live
            .get(name)
            .and_then(|v| v.network.as_ref())
            .is_some_and(|n| n.enabled())
    }
    pub(crate) fn network_fixture_view(&self, name: &str) -> Value {
        let Some(n) = self.live.get(name).and_then(|v| v.network.as_ref()) else {
            return Value::Null;
        };
        json!({"enabled":n.enabled(),"phase":match n.phase() { Phase::Healthy=>"healthy", Phase::DisabledFailure=>"disabled_failure", Phase::Poisoned=>"poisoned" },"ticket":n.ticket().label()})
    }
    pub(crate) fn network_fixture_live(&mut self, name: &str) -> Result<bool> {
        self.reap(name)?;
        Ok(self.live.get(name).is_some_and(|v| v.network.is_some()))
    }
    fn start_network_fixture(&mut self, name: &str) -> Result<()> {
        self.reap(name)?;
        let record = self.pool.admitted(name)?;
        let fixture = self.network_fixture.as_ref().ok_or(Error::Invalid)?;
        let state = self.state();
        self.supervisor.verify(&state)?;
        let reviewed = ReviewedGatewayBinary::from_owner_cache(
            state.owner_vm_gateway_cache()?,
            &fixture.source,
        )?;
        let mut nonce = [0u8; 16];
        getrandom::getrandom(&mut nonce).map_err(|_| Error::Invalid)?;
        let mut transport = OwnedTransport::new()?;
        let socket = transport.socket();
        let combined = fixture.combined;
        let (raw_scope, prepared_files) = if let Some(mode) = fixture.mount {
            use crate::owner::vm_store::composed_resources::RawFixtureReceipt;
            let (scope, specs) = if mode.is_multi() {
                if self.path_fixture
                    || self.raw_fixture.is_some()
                    || self.multi_raw_fixture.is_none()
                {
                    return Err(Error::Invalid);
                }
                (
                    if mode.has_skills() {
                        RawFixtureReceipt::capture_pair_skills(
                            &self.supervisor,
                            &self.pool.store,
                            &record,
                            self.combined_skill_authority
                                .clone()
                                .ok_or(Error::Invalid)?,
                        )?
                    } else {
                        RawFixtureReceipt::capture_pair(
                            &self.supervisor,
                            &self.pool.store,
                            &record,
                        )?
                    },
                    self.multi_raw_specs(&record, &transport)?,
                )
            } else {
                if self.path_fixture != (mode == CombinedMountFixture::ProjectPath)
                    || self.raw_fixture.is_none()
                    || self.multi_raw_fixture.is_some()
                {
                    return Err(Error::Invalid);
                }
                (
                    RawFixtureReceipt::capture(&self.supervisor, &self.pool.store, &record)?,
                    vec![self.raw_fixture_spec(&record, &transport, mode.policy())?],
                )
            };
            let skill = if mode.has_skills() {
                Some(state.native_fixture_skill_view(
                    *self.skill_authority.as_ref().ok_or(Error::Invalid)?,
                )?)
            } else {
                None
            };
            let files = PreparedFiles::Immutable(Box::new(FixtureFileServer::new_with_skill(
                specs, skill,
            )?));
            (Some(scope), Some(files))
        } else {
            (None, None)
        };
        let inputs = LaunchInputs {
            transport: transport.directory_fd()?,
            console: &socket,
            reviewed,
            profiles: fixture.profiles.clone(),
        };
        let launched = if combined {
            LiveNetworkResource::launch_combined(
                &mut self.pool.qmp,
                &self.supervisor,
                &self.pool.store,
                &record,
                inputs,
                raw_scope,
            )
            .map(|(network, ssh)| (network, Some(ssh)))
        } else {
            LiveNetworkResource::launch(
                &mut self.pool.qmp,
                &self.supervisor,
                &self.pool.store,
                &record,
                inputs,
            )
            .map(|network| (network, None))
        };
        if network_sync::poisoned() {
            transport.arm_child();
            // Owner exit is abnormal; supervisor retains snapshot and fence.
            std::process::exit(1);
        }
        let (resource, ssh) = launched?;
        transport.arm_child();
        let handle = resource.handle().clone();
        let mut vm = LiveVm {
            clean: None,
            handle,
            kind: LiveKind::Disk,
            console: None,
            input_console: None,
            ssh,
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
            network: Some(Box::new(resource)),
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
        let started = (|| -> Result<()> {
            self.pool.qmp.direct_ready(&state, &vm.handle)?;
            let network = vm.network.as_mut().ok_or(UNKNOWN)?;
            if let Some(files) = prepared_files {
                let stream = vm.transport.as_ref().ok_or(UNKNOWN)?.connect_files()?;
                vm.files = Some(files.start(stream)?);
                if vm.files.as_ref().is_some_and(LiveFiles::finished) {
                    return Err(Error::Project("Native combined file channel closed"));
                }
            }
            if let Some(ssh) = vm.ssh.as_mut() {
                ssh.attach_console(&mut self.pool.qmp, &self.pool.store, &vm.handle)?;
                network.revalidate_paused(&mut self.pool.qmp, &self.pool.store, &vm.handle)?;
                ssh.resume(&mut self.pool.qmp, &self.pool.store, &vm.handle)?;
                let pool = self.pool.records.get_mut(name).ok_or(UNKNOWN)?;
                network.bootstrap_combined(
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
                vm.console = Some(ConsoleSession::connect(&socket, Duration::from_secs(5))?);
                network.revalidate_paused(&mut self.pool.qmp, &self.pool.store, &vm.handle)?;
                self.pool.qmp.direct_continue(&state, &vm.handle)?;
                Ok(())
            }
        })();
        if network_sync::poisoned() || vm.ssh.as_ref().is_some_and(|s| !s.can_cleanup()) {
            std::process::exit(1);
        }
        let failed = started.is_err();
        let result = self.finish_start(name, vm, started);
        if combined && failed {
            self.failed_cleanup.insert(name.into());
        }
        result
    }
    fn network_fixture_change(
        &mut self,
        name: &str,
        terminal: &str,
        ticket: &str,
        change: std::result::Result<Network, bool>,
    ) -> Result<()> {
        self.reap(name)?;
        if self
            .network_fixture
            .as_ref()
            .is_some_and(|f| f.mount.is_some())
        {
            let vm = self.live.get(name).ok_or(UNKNOWN)?;
            let network = vm.network.as_ref().ok_or(UNKNOWN)?;
            if terminal != vm.terminal
                || ticket != network.ticket().label()
                || self.pool.leases.contains_key(name)
            {
                return Err(Error::Project("VM network generation or receipt changed"));
            }
            let grants = match &change {
                Ok(_) => network.enabled(),
                Err(on) => *on,
            };
            if grants {
                let (status, boot, _, _) = self.management_status(name)?;
                let vm = self.live.get_mut(name).ok_or(UNKNOWN)?;
                if !vm.raw_mount_ack(&status, &boot) {
                    vm.observed_raw_mount_loss();
                    return Err(Error::Project("Combined raw fixture mount ACK unavailable"));
                }
            }
        }
        let vm = self.live.get_mut(name).ok_or(UNKNOWN)?;
        let network = vm.network.as_mut().ok_or(UNKNOWN)?;
        if terminal != vm.terminal
            || ticket != network.ticket().label()
            || self.pool.leases.contains_key(name)
        {
            return Err(Error::Project("VM network generation or receipt changed"));
        }
        if network.combined() {
            let ssh = vm.ssh.as_mut().ok_or(UNKNOWN)?;
            let pool = self.pool.records.get_mut(name).ok_or(UNKNOWN)?;
            let expected = network.ticket();
            let result = network.change_combined(
                &mut self.pool.qmp,
                &self.pool.store,
                &vm.handle,
                PeerBinding {
                    ssh,
                    pool,
                    files: vm.files.as_ref().and_then(LiveFiles::immutable),
                },
                (expected, change),
            );
            if network_sync::poisoned() || !ssh.can_cleanup() {
                std::process::exit(1);
            }
            if result.is_err() && network.phase() != Phase::Healthy {
                vm.mount_authority_lost = true;
            }
            return result;
        }
        let before = self.pool.records.get(name).ok_or(UNKNOWN)?;
        let expected = network.ticket();
        let replacing = change.is_ok();
        let result = match change {
            Ok(n) => network.replace(
                &mut self.pool.qmp,
                &self.pool.store,
                &vm.handle,
                before,
                expected,
                &n,
            ),
            Err(on) => network.set_enabled(
                &mut self.pool.qmp,
                &self.pool.store,
                &vm.handle,
                before,
                expected,
                on,
            ),
        };
        if network_sync::poisoned() {
            std::process::exit(1);
        }
        if result.is_ok() || network.phase() != Phase::Healthy {
            match network.reconciled_record(&mut self.pool.qmp, &self.pool.store, &vm.handle) {
                Ok(fresh) => {
                    self.pool.records.insert(name.into(), fresh);
                }
                Err(_) => {
                    vm.mount_authority_lost = true;
                    // A gate-only transition has no metadata CAS. Its proven
                    // sticky-disabled state can be inspected and stopped.
                    // Unknown replacement publication must not be reloaded
                    // as authority, even after a confirmed gate disable.
                    if replacing || result.is_ok() {
                        std::process::exit(1);
                    }
                }
            }
        }
        result.map(|_| ())
    }
    pub(crate) fn network_fixture_replace(
        &mut self,
        name: &str,
        terminal: &str,
        ticket: &str,
        network: Network,
    ) -> Result<()> {
        self.check_network_fixture(&network)?;
        self.network_fixture_change(name, terminal, ticket, Ok(network))
    }
    pub(crate) fn network_fixture_gate(
        &mut self,
        name: &str,
        terminal: &str,
        ticket: &str,
        enabled: bool,
    ) -> Result<()> {
        self.network_fixture_change(name, terminal, ticket, Err(enabled))
    }
    pub(crate) fn network_fixture_probe(
        &mut self,
        name: &str,
        terminal: &str,
        which: Probe,
    ) -> Result<u64> {
        self.reap(name)?;
        if self
            .network_fixture
            .as_ref()
            .and_then(|f| f.mount)
            .is_some_and(CombinedMountFixture::is_multi)
        {
            let vm = self.live.get(name).ok_or(UNKNOWN)?;
            if terminal != vm.terminal || self.pool.leases.contains_key(name) {
                return Err(Error::Project("VM network generation or receipt changed"));
            }
            let (status, boot, _, _) = self.management_status(name)?;
            let vm = self.live.get_mut(name).ok_or(UNKNOWN)?;
            if !vm.raw_mount_ack(&status, &boot) {
                vm.observed_raw_mount_loss();
                return Err(Error::Project(
                    "Combined multi-raw fixture mount ACK unavailable",
                ));
            }
        }
        let vm = self.live.get_mut(name).ok_or(UNKNOWN)?;
        if terminal != vm.terminal || vm.network.is_none() || self.pool.leases.contains_key(name) {
            return Err(Error::Project("VM network generation or receipt changed"));
        }
        if let (Some(network), Some(ssh)) = (vm.network.as_mut(), vm.ssh.as_mut()) {
            let pool = self.pool.records.get_mut(name).ok_or(UNKNOWN)?;
            let result = network.observe_combined(
                &mut self.pool.qmp,
                &self.pool.store,
                &vm.handle,
                PeerBinding {
                    ssh,
                    pool,
                    files: vm.files.as_ref().and_then(LiveFiles::immutable),
                },
            );
            if network_sync::poisoned() || !ssh.can_cleanup() {
                std::process::exit(1);
            }
            result?;
        }
        let console = vm
            .console
            .as_ref()
            .or_else(|| vm.ssh.as_ref().and_then(SshResource::console))
            .ok_or(UNKNOWN)?;
        if let Some(previous) = vm.network_probe {
            let snap = console.snapshot(previous)?;
            if snap.lost
                || ![
                    b"LYRA_NET_PROBE_A".as_slice(),
                    b"LYRA_NET_PROBE_B",
                    b"LYRA_NET_BLOCKED",
                    b"LYRA_NET_REVOKED",
                    b"LYRA_NET_UNEXPECTED",
                ]
                .iter()
                .any(|marker| snap.output.windows(marker.len()).any(|x| x == *marker))
            {
                return Err(Error::Project(
                    "Previous synthetic network probe is not complete",
                ));
            }
        } else if let Some(mode) = self.network_fixture.as_ref().and_then(|f| f.mount) {
            let (witness, cursor) = vm.mount_probe.ok_or(Error::Project(
                "Combined fixture file witness must complete first",
            ))?;
            if witness != mode
                || match mode {
                    CombinedMountFixture::Raw
                    | CombinedMountFixture::MultiRaw
                    | CombinedMountFixture::MultiRawSkills => !vm.probe_sent,
                    CombinedMountFixture::ProjectPath => !vm.path_probe_sent,
                }
            {
                return Err(Error::Project("Combined fixture file witness changed"));
            }
            let snap = console.snapshot(cursor)?;
            if !mode.completed(snap.lost, &snap.output) {
                return Err(Error::Project(
                    "Combined fixture file witness is not complete",
                ));
            }
        } else {
            console.wait(
                lyra_runtime_core::console_session::Marker::ShellPrompt,
                0,
                Instant::now() + Duration::from_secs(1),
            )?;
        }
        if self
            .network_fixture
            .as_ref()
            .and_then(|f| f.mount)
            .is_some_and(CombinedMountFixture::has_skills)
        {
            let cursor = vm.skill_probe.ok_or(Error::Project(
                "Combined fixture skill witness must complete first",
            ))?;
            let snap = console.snapshot(cursor)?;
            if !exact_witness(b"LYRA_MULTI_SKILL_REVOKED_OK", snap.lost, &snap.output) {
                return Err(Error::Project(
                    "Combined fixture skill witness is not complete",
                ));
            }
        }
        // Prearm the one outstanding witness even if sending partially
        // succeeds; no automatic replay or arbitrary console input.
        vm.network_probe = Some(console.cursor()?);
        let cursor = probe::send(console, which)?;
        vm.network_probe = Some(cursor);
        Ok(cursor)
    }
}
