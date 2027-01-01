// Included in VmPool ONLY by isolated actual test driver. Fixed synthetic
// guest destination and retained local mock profiles; no real user data,
// external traffic, shell input route, account, provider or arbitrary target.
pub(crate) fn run_direct_network_fixture(
    root: &Path,
    source: &Path,
    home: &Path,
    protected: &Path,
    assets: &Path,
) -> Result<()> {
    use crate::qmp_registry::network_sync::{
        self,
        probe::{self, Probe},
        FixtureProfiles, LaunchInputs, LiveNetworkResource, Phase, ProfileId,
    };
    let guard = super::fixture::guard(root, protected, assets)?;
    let state = std::sync::Arc::new(crate::state::StateRoot::open(root, source, home)?);
    let supervisor = DirectSupervisor::from_fixture(&state, guard)?;
    let store = VmStore::new(
        state.clone(),
        home.to_owned(),
        vec![protected.to_owned()],
        false,
        false,
    )?;
    let mut pool = VmPool::load(store, Registry::default())?;
    let profiles = FixtureProfiles::for_owner(&supervisor, state.clone())?;
    let relay = super::fixture::reviewed_relay(assets)?;
    let vm = "lyra-qemu-network-fixture";
    pool.create(
        CreateVm {
            name: vm.into(),
            projects: json!([]),
            network: profiles.network(ProfileId::Primary)?,
            hardware: Hardware::defaults(false, false).update(
                1024,
                1,
                "utc".into(),
                false,
                false,
                None,
            )?,
            disk_gib: 6,
        },
        &relay,
    )?;
    let record = pool.admitted(vm)?;
    let mut transport = OwnedTransport::new()?;
    // Private disposable harness cleanup receipt; no process/PID sweep.
    // Python may remove this exact inode only after supervisor proof.
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    let mut receipt = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(
            root.parent()
                .ok_or(Error::Invalid)?
                .join("gateway-transport.json"),
        )?;
    receipt.write_all(
        json!({"path":transport.path,"dev":transport.identity.0,"ino":transport.identity.1})
            .to_string()
            .as_bytes(),
    )?;
    receipt.sync_all()?;
    let reviewed = ReviewedGatewayBinary::from_owner_cache(
        state.owner_vm_gateway_cache()?,
        &assets.parent().ok_or(Error::Invalid)?.join("gateway"),
    )?;
    let socket = transport.socket();
    let resource = LiveNetworkResource::launch(
        &mut pool.qmp,
        &supervisor,
        &pool.store,
        &record,
        LaunchInputs {
            transport: transport.directory_fd()?,
            console: &socket,
            reviewed,
            profiles: profiles.clone(),
        },
    );
    // If Go launch became uncertain, its exact originating transport and
    // retained profile ports survive until anchored fixture-owner recovery.
    if network_sync::poisoned() {
        transport.arm_child();
        return Err(Error::State(
            "Uncertain local gateway cleanup; supervisor required",
        ));
    }
    let mut resource = resource?;
    transport.arm_child();
    let handle = resource.handle().clone();
    let mut console = None;
    let ensure = |ok| {
        if ok {
            Ok(())
        } else {
            Err(Error::Project(
                "Disposable local gateway proof assertion failed",
            ))
        }
    };
    let checked = (|| -> Result<()> {
        pool.qmp.direct_ready(&state, &handle)?;
        console = Some(ConsoleSession::connect(&socket, Duration::from_secs(5))?);
        resource.revalidate_paused(&mut pool.qmp, &pool.store, &handle)?;
        pool.qmp.direct_continue(&state, &handle)?;
        let c = console.as_ref().ok_or(Error::Invalid)?;
        c.wait(
            lyra_runtime_core::console_session::Marker::ShellPrompt,
            0,
            Instant::now() + Duration::from_secs(150),
        )?;
        let initial = probe::send(c, Probe::Once)?;
        wait_network_marker(c, initial, b"LYRA_NET_BLOCKED")?;
        ensure(profiles.stats(ProfileId::Primary).0 == 0)?;
        let previous = pool.record(vm)?.clone();
        let initial_ticket = resource.set_enabled(
            &mut pool.qmp,
            &pool.store,
            &handle,
            &previous,
            resource.ticket(),
            true,
        )?;
        let held = probe::send(c, Probe::Hold)?;
        let after_a = wait_network_marker(c, held, b"LYRA_NET_HELD_A")?;
        // A distinct exact Registry-owned diskless child is rejected as a
        // stale generation before any gate or saved metadata change.
        let other = pool
            .qmp
            .direct_smoke(&state, &supervisor, "lyra-qemu-gateway-other")?;
        let denied = resource
            .set_enabled(
                &mut pool.qmp,
                &pool.store,
                &other,
                &previous,
                initial_ticket,
                false,
            )
            .is_err();
        pool.qmp.direct_abort(&state, &other)?;
        ensure(denied && resource.enabled())?;
        let replaced = resource.replace(
            &mut pool.qmp,
            &pool.store,
            &handle,
            &previous,
            initial_ticket,
            &profiles.network(ProfileId::Secondary)?,
        )?;
        let updated = resource.reconciled_record(&mut pool.qmp, &pool.store, &handle)?;
        ensure(updated.network == profiles.network(ProfileId::Secondary)?)?;
        pool.records.insert(vm.into(), updated.clone());
        wait_network_marker(c, after_a, b"LYRA_NET_REVOKED")?;
        ensure(resource.enabled())?;
        ensure(
            resource
                .set_enabled(
                    &mut pool.qmp,
                    &pool.store,
                    &handle,
                    &updated,
                    initial_ticket,
                    false,
                )
                .is_err(),
        )?;
        ensure(resource.enabled())?;
        let held_b = probe::send(c, Probe::Hold)?;
        let after_b = wait_network_marker(c, held_b, b"LYRA_NET_HELD_B")?;
        let disabled = resource.set_enabled(
            &mut pool.qmp,
            &pool.store,
            &handle,
            &updated,
            replaced,
            false,
        )?;
        wait_network_marker(c, after_b, b"LYRA_NET_REVOKED")?;
        let count_b = profiles.stats(ProfileId::Secondary).0;
        let x = probe::send(c, Probe::Once)?;
        wait_network_marker(c, x, b"LYRA_NET_BLOCKED")?;
        ensure(profiles.stats(ProfileId::Secondary).0 == count_b)?;
        let enabled = resource.set_enabled(
            &mut pool.qmp,
            &pool.store,
            &handle,
            &updated,
            disabled,
            true,
        )?;
        let x = probe::send(c, Probe::Once)?;
        wait_network_marker(c, x, b"LYRA_NET_PROBE_B")?;
        let rejected = resource.replace(
            &mut pool.qmp,
            &pool.store,
            &handle,
            &updated,
            enabled,
            &profiles.network(ProfileId::Reject)?,
        )?;
        let saved = resource.reconciled_record(&mut pool.qmp, &pool.store, &handle)?;
        pool.records.insert(vm.into(), saved.clone());
        let x = probe::send(c, Probe::Once)?;
        wait_network_marker(c, x, b"LYRA_NET_BLOCKED")?;
        ensure(profiles.stats(ProfileId::Reject).0 >= 1 && resource.enabled())?;
        let disabled =
            resource.set_enabled(&mut pool.qmp, &pool.store, &handle, &saved, rejected, false)?;
        // Actual saved profile drift during this generation cannot be
        // silently accepted. Test-only private CAS and byte restoration.
        let original = saved.raw_network.as_deref().ok_or(Error::Invalid)?;
        let drift = profiles.network(ProfileId::Primary)?.persisted();
        state.owner_vm_compare_write(vm, "network.json", Some(original), &drift, saved.dir)?;
        let denied = resource
            .set_enabled(&mut pool.qmp, &pool.store, &handle, &saved, disabled, true)
            .is_err();
        state.owner_vm_compare_write(vm, "network.json", Some(&drift), original, saved.dir)?;
        ensure(denied && resource.phase() == Phase::DisabledFailure && !resource.enabled())?;
        ensure(
            resource
                .set_enabled(&mut pool.qmp, &pool.store, &handle, &saved, disabled, true)
                .is_err(),
        )?;
        let x = probe::send(c, Probe::Once)?;
        wait_network_marker(c, x, b"LYRA_NET_BLOCKED")?;
        println!("actual local-only guest A/B profile switch, retained TCP revocation, disabled/rejected connection, stale generation and saved drift denied");
        Ok(())
    })();
    if network_sync::poisoned() {
        return Err(Error::State(
            "Uncertain local gateway cleanup; supervisor required",
        ));
    }
    if checked.is_err() {
        pool.qmp.direct_abort(&state, &handle)?;
    } else {
        pool.qmp
            .direct_shutdown(&state, &handle, Duration::from_secs(60))?;
    }
    if let Some(c) = console.take() {
        c.close();
    }
    resource.after_confirmed_reap()?;
    transport.after_reap()?;
    profiles.close()?;
    checked?;
    assert!(pool.qmp.direct_empty());
    pool.publish(vm)?;
    pool.remove(vm)?;
    assert!(!root.join("vms").join(vm).exists());
    println!("exact native Go/broker/local peers and QEMU reaped; private transport removed");
    Ok(())
}
fn wait_network_marker(console: &ConsoleSession, mut cursor: u64, marker: &[u8]) -> Result<u64> {
    let deadline = Instant::now() + Duration::from_secs(25);
    let mut tail = Vec::new();
    loop {
        let snap = console.snapshot(cursor)?;
        cursor = snap.cursor;
        tail.extend(snap.output);
        if tail.len() > 65536 {
            tail.drain(..tail.len() - 65536);
        }
        if tail.windows(marker.len()).any(|x| x == marker) {
            return Ok(cursor);
        }
        if tail
            .windows(b"LYRA_NET_UNEXPECTED".len())
            .any(|x| x == b"LYRA_NET_UNEXPECTED")
        {
            return Err(Error::Project(
                "Synthetic gateway revocation witness failed",
            ));
        }
        if Instant::now() >= deadline {
            return Err(Error::Project("Synthetic gateway guest witness timeout"));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}
