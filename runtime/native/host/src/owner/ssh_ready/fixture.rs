// Included in VmPool ONLY by the isolated test driver. No HTTP, production
// state root, real account, provider, external route or arbitrary command.
pub(crate) fn run_direct_ssh_fixture(
    root: &Path,
    source: &Path,
    home: &Path,
    protected: &Path,
    assets: &Path,
) -> Result<()> {
    use crate::qmp_registry::ssh_ready::{Readiness, SshResource};
    use lyra_runtime_core::vm_lifecycle::{Device, FORWARD_VERSION};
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
    let asset = assets
        .parent()
        .ok_or(Error::Invalid)?
        .join("native/owner-fixture-relay.json");
    let asset = crate::strict_json::parse(&fs::read(asset)?).map_err(|_| Error::Invalid)?;
    let relay = ReviewedRelay::from_reviewed_release(
        asset["encoded"].as_str().ok_or(Error::Invalid)?.into(),
        asset["version"].as_str().ok_or(Error::Invalid)?.into(),
    )?;
    let vm = "lyra-qemu-native-ssh";
    pool.create(
        CreateVm {
            name: vm.into(),
            projects: json!([]),
            network: Network::requested(json!("offline"))?,
            hardware: Hardware::defaults(true, false).update(
                1024,
                1,
                "utc".into(),
                true,
                false,
                None,
            )?,
            disk_gib: 6,
        },
        &relay,
    )?;
    let record = pool.admitted(vm)?;
    let port = record.ssh_port.ok_or(Error::Invalid)?;
    // Existing SSH-enabled guest has a real generated host key in its seed.
    // Force only disposable metadata into the historical pending-bootstrap
    // case and use its different synthetic client public key as a wrong pin.
    let wrong = state.ssh_public(vm)?;
    state.ssh_pin(vm, port, &wrong)?;
    state.marker_write(vm, "ssh-bootstrap", b"pending")?;
    pool.publish(vm)?;
    pool.configure_hardware(
        vm,
        HardwareChange {
            memory: 1024,
            cpus: Some(1),
            region: Some("utc".into()),
            ssh: true,
            bridge: false,
            profile: None,
        },
    )?;
    let record = pool.admitted(vm)?;
    assert_eq!(record.hardware.pending, vec![Device::Ssh]);
    assert!(state.marker_read(vm, "ssh-forwarding-version")?.is_none());
    let mut transport = OwnedTransport::new()?;
    let socket = transport.socket();
    let mut resource =
        SshResource::launch(&mut pool.qmp, &supervisor, &pool.store, &record, &socket)?;
    transport.arm_child();
    let handle = resource.handle().clone();
    let ensure = |ok| {
        if ok {
            Ok(())
        } else {
            Err(Error::Project("Disposable SSH proof assertion failed"))
        }
    };
    let checked = (|| -> Result<()> {
        pool.qmp.direct_ready(&state, &handle)?;
        resource.attach_console(&mut pool.qmp, &pool.store, &handle)?;
        resource.resume(&mut pool.qmp, &pool.store, &handle)?;
        let console = resource.console().ok_or(Error::Invalid)?;
        console.wait(
            lyra_runtime_core::console_session::Marker::ShellPrompt,
            0,
            Instant::now() + Duration::from_secs(150),
        )?;
        // A genuine pinned OpenSSH handshake against the disposable guest
        // must reject this wrong known host, before any fixed readiness.
        let until = Instant::now() + Duration::from_secs(30);
        loop {
            let r = resource.readiness(&mut pool.qmp, &pool.store, &handle)?;
            if r == Readiness::HostPinRejected {
                break;
            }
            ensure(r == Readiness::Unavailable && Instant::now() < until)?;
            std::thread::sleep(Duration::from_millis(250));
        }
        println!("actual OpenSSH changed-host-pin rejection verified");
        // Distinct exact registry child/handle, same owner. No SSH operation
        // may be routed through another generation or VM.
        let other = pool
            .qmp
            .direct_smoke(&state, &supervisor, "lyra-qemu-ssh-other")?;
        let denied = resource.verify(&mut pool.qmp, &pool.store, &other).is_err();
        pool.qmp.direct_abort(&state, &other)?;
        ensure(denied)?;
        resource.bootstrap(&mut pool.qmp, &pool.store, &handle)?;
        ensure(resource.verify(&mut pool.qmp, &pool.store, &handle)?)?;
        ensure(state.marker_read(vm, "ssh-bootstrap")?.is_none())?;
        ensure(
            state.marker_read(vm, "ssh-forwarding-version")?.as_deref()
                == Some(FORWARD_VERSION.as_bytes()),
        )?;
        // The current public key receipt was changed only by the actual
        // serial generation's typed SSH pin effect.
        let saved = state
            .read(&format!("vms/{vm}/hardware.json"))?
            .ok_or(Error::Invalid)?;
        let hw = Hardware::parse(
            crate::strict_json::parse(&saved).map_err(|_| Error::Invalid)?,
            Some(port),
            false,
        )?;
        ensure(hw.pending.is_empty())?;
        ensure(
            resource
                .bootstrap(&mut pool.qmp, &pool.store, &handle)
                .is_err(),
        )?;
        let current = state
            .read(&format!("vms/{vm}/ssh/guest-host.pub"))?
            .ok_or(Error::Invalid)?;
        let actual = std::str::from_utf8(&current)
            .map_err(|_| Error::Invalid)?
            .trim();
        ensure(actual != wrong)?;
        // Out-of-band disposable same-owner pin drift and restoration do
        // not authorize the old identity stamp anew.
        state.ssh_pin(vm, port, &wrong)?;
        ensure(
            resource
                .verify(&mut pool.qmp, &pool.store, &handle)
                .is_err(),
        )?;
        state.ssh_pin(vm, port, actual)?;
        ensure(
            resource
                .verify(&mut pool.qmp, &pool.store, &handle)
                .is_err(),
        )?;
        Ok(())
    })();
    // Exact direct Registry ownership and supervisor, no global PID sweep.
    resource.shutdown(&mut pool.qmp, &pool.store, &handle, checked.is_err())?;
    transport.after_reap()?;
    checked?;
    assert!(pool.qmp.direct_empty());
    assert!(resource
        .verify(&mut pool.qmp, &pool.store, &handle)
        .is_err());
    pool.publish(vm)?;
    pool.remove(vm)?;
    assert!(!root.join("vms").join(vm).exists());
    println!("offline pinned native SSH: actual bootstrap and uname readiness, stale generation and pin drift denied, forward/SSH/pending commits and cleanup verified");
    Ok(())
}
