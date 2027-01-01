// Included only in the disposable integration build by test_vm_live.py.
// This fixed harness executes no guest command, network request, or user root.

pub(crate) fn run_direct_live_fixture(
    root: &Path,
    source: &Path,
    home: &Path,
    protected: &Path,
    assets: &Path,
) -> Result<()> {
    // Same exact fixture guard as staged native HTTP, no production root or
    // listener. Then create one direct owner StateRoot and one QMP Registry.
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
    let pool = VmPool::load(store, Registry::default())?;
    let mut live = LivePool::from_stopped_pool(pool, supervisor)?;
    let smoke_a = "lyra-qemu-live-smoke-a";
    let smoke_b = "lyra-qemu-live-smoke-b";
    // Actual diskless QEMU children, paused, no disk and no network.
    live.start_smoke(smoke_a)?;
    live.start_smoke(smoke_b)?;
    assert!(
        matches!(live.status(smoke_a)?,OwnerVmStatus::Active(s) if matches!(s.as_str(),"paused"|"prelaunch"))
    );
    assert_ne!(live.pid(smoke_a)?, live.pid(smoke_b)?);
    let lease = live.reserve(&[smoke_a, smoke_b])?;
    assert!(live.stop(smoke_a).is_err());
    assert!(live.reserve(&[smoke_b]).is_err());
    let stale = CrossVmLease {
        names: lease.names.clone(),
        id: lease.id,
    };
    live.release(lease)?;
    let next = live.reserve(&[smoke_a, smoke_b])?;
    assert!(live.release(stale).is_err());
    assert!(live.stop(smoke_b).is_err());
    live.release(next)?;
    assert!(live.reserve(&[smoke_a, "lyra-qemu-unknown"]).is_err());
    assert!(!live.pool.leases.contains_key(smoke_a));
    live.stop(smoke_a)?;
    live.stop(smoke_b)?;
    assert_eq!(live.status(smoke_a)?, OwnerVmStatus::Stopped);
    assert!(live.pool.qmp.direct_empty());
    // Roll back an actually owned paused child at the same startup boundary;
    // exact abort must release the registry before transport cleanup.
    let rollback = "lyra-qemu-rollback";
    let handle = live
        .pool
        .qmp
        .direct_smoke(&state, &live.supervisor, rollback)?;
    live.pool.qmp.direct_ready(&state, &handle)?;
    let mut transport = OwnedTransport::new()?;
    let rollback_dir = transport.path.clone();
    transport.arm_child();
    let v = LiveVm {
        handle,
        kind: LiveKind::Smoke,
        console: None,
        input_console: None,
        ssh: None,
        mount_plan: None,
        boot: BootTracker::default(),
        mount_authority_lost: false,
        files: None,
        bridge: None,
        gateway: None,
        probe_sent: false,
        bridge_probe_sent: false,
        skill_probe_sent: false,
        path_probe_sent: false,
        transport: Some(transport),
        terminal: String::new(),
        uncertain: false,
    };
    assert!(live
        .finish_start(rollback, v, Err(Error::Project("synthetic setup failure")))
        .is_err());
    assert!(!rollback_dir.exists());
    assert!(live.pool.qmp.direct_empty());
    println!("direct native paused smoke, exact rollback and cross-VM lease gates verified");
    if std::env::var_os("LYRA_LIVE_FIXTURE_REAL_DISK").is_some() {
        let asset = assets
            .parent()
            .ok_or(Error::Invalid)?
            .join("native/owner-fixture-relay.json");
        let asset = crate::strict_json::parse(&fs::read(asset)?).map_err(|_| Error::Invalid)?;
        let relay = ReviewedRelay::from_reviewed_release(
            asset["encoded"].as_str().ok_or(Error::Invalid)?.into(),
            asset["version"].as_str().ok_or(Error::Invalid)?.into(),
        )?;
        let vm = "lyra-qemu-native-offline";
        live.pool.create(
            CreateVm {
                name: vm.into(),
                projects: json!([]),
                network: Network::requested(json!("offline"))?,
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
        // Negative admission before any actual process. Existing synthetic
        // SOCKS metadata can be saved but never used by this offline fixture.
        live.pool.configure_network(
            vm,
            Network::requested(json!({"socks5":"fixture.invalid:1080:user:synthetic"}))?,
        )?;
        assert!(live.start_offline(vm).is_err());
        assert!(live.pool.qmp.direct_empty());
        live.pool
            .configure_network(vm, Network::requested(json!("offline"))?)?;
        let record = live.pool.record(vm)?;
        let mut requires = live.pool.store.live_requirements(record);
        requires.files = true;
        assert!(requires.require_offline_fixture().is_err());
        requires.files = false;
        requires.bridge = true;
        assert!(requires.require_offline_fixture().is_err());
        requires.bridge = false;
        requires.ssh = true;
        assert!(requires.require_offline_fixture().is_err());
        requires.ssh = false;
        requires.bootstrap = true;
        assert!(requires.require_offline_fixture().is_err());
        live.start_offline(vm)?;
        assert_eq!(live.status(vm)?, OwnerVmStatus::Active("running".into()));
        assert!(live.pool.remove(vm).is_err());
        let timestamp = live
            .live
            .get(vm)
            .unwrap()
            .transport
            .as_ref()
            .unwrap()
            .path
            .clone();
        let terminal = live.terminal(vm)?;
        let mut cursor = 0;
        let mut tail = Vec::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(150);
        loop {
            let snap = live.console_snapshot(vm, &terminal, cursor)?;
            cursor = snap.cursor;
            tail.extend(snap.output);
            if tail.len() > 65536 {
                tail.drain(..tail.len() - 65536);
            }
            if tail
                .windows(b"LYRA_PREVIEW_READY".len())
                .any(|x| x == b"LYRA_PREVIEW_READY")
                || tail.windows(b"ubuntu@".len()).any(|x| x == b"ubuntu@")
                    && tail.windows(b"$ ".len()).any(|x| x == b"$ ")
            {
                break;
            }
            if std::time::Instant::now() >= deadline {
                return Err(Error::Project("Disposable offline boot not ready"));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(live.console_snapshot(vm, "stale-session", 0).is_err());
        let lease = live.reserve(&[vm])?;
        assert!(live.stop(vm).is_err());
        live.release(lease)?;
        live.stop(vm)?;
        assert_eq!(live.status(vm)?, OwnerVmStatus::Stopped);
        assert!(!timestamp.exists());
        assert!(live.pool.qmp.direct_empty());
        live.pool.remove(vm)?;
        assert!(!root.join("vms").join(vm).exists());
        println!("direct native offline disk boot, console readiness, graceful shutdown, stopped mutation admission and exact cleanup verified");
    }
    live.shutdown_all()?;
    assert!(live.pool.qmp.direct_empty());
    Ok(())
}
