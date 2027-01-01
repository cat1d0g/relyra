//! Disposable owner pool tests. No real network, guest process, or user data.
use super::{
    vm_pool::{CreateVm, HardwareChange, ReviewedRelay, VmPool},
    vm_store::{Hardware, Network, Profile, VmStore},
};
use crate::{disk_provision, projects::Index, qmp_registry::Registry, state::StateRoot};
use serde_json::json;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
};

const VM: &str = "lyra-qemu-fixture";
struct Fixture {
    tmp: PathBuf,
    root: PathBuf,
    home: PathBuf,
    project: PathBuf,
    state: Arc<StateRoot>,
    key: String,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.tmp);
    }
}
fn private(path: &Path) {
    fs::create_dir(path).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}
fn write(path: &Path, bytes: &[u8]) {
    fs::write(path, bytes).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}
impl Fixture {
    fn new() -> Self {
        let mut random = [0u8; 16];
        getrandom::getrandom(&mut random).unwrap();
        let tmp = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("lyra-native-vm-pool-{}", crate::hex(&random)));
        private(&tmp);
        let root = tmp.join("data");
        let home = tmp.join("home");
        let source = tmp.join("source");
        let project = tmp.join("fixture-project");
        for p in [&root, &home, &source, &project] {
            private(p);
        }
        for p in [
            root.join("vms"),
            root.join("cache"),
            root.join("cache/images"),
        ] {
            private(&p);
        }
        let state = Arc::new(StateRoot::open(&root, &source, &home).unwrap());
        let mut index = Index::load(&state, &home).unwrap();
        let key = index
            .add(&state, &home, &root, project.to_str().unwrap())
            .unwrap();
        Self {
            tmp,
            root,
            home,
            project,
            state,
            key,
        }
    }
    fn pool(&self) -> VmPool {
        VmPool::load(
            VmStore::new(self.state.clone(), self.home.clone(), vec![], true, false).unwrap(),
            Registry::default(),
        )
        .unwrap()
    }
    fn legacy(&self) {
        let vm = self.root.join("vms").join(VM);
        private(&vm);
        for (name, backing) in [("base.qcow2", false), ("overlay.qcow2", true)] {
            let mut cmd = Command::new("qemu-img");
            cmd.current_dir(&vm).args(["create", "-q", "-f", "qcow2"]);
            if backing {
                cmd.args(["-F", "qcow2", "-b", "base.qcow2"]);
            }
            assert!(cmd.args([name, "6G"]).status().unwrap().success());
            fs::set_permissions(
                vm.join(name),
                fs::Permissions::from_mode(if backing { 0o600 } else { 0o400 }),
            )
            .unwrap();
        }
        write(&vm.join("seed.iso"), b"legacy fixture");
        write(
            &vm.join("image.json"),
            serde_json::to_string(
                &json!({"verified_sha256":disk_provision::release().unwrap().1,"disk_gib":6}),
            )
            .unwrap()
            .as_bytes(),
        );
    }
}

#[test]
fn legacy_load_admission_cas_hardware_network_remove() {
    let f = Fixture::new();
    f.legacy();
    let mut pool = f.pool();
    let r = pool.record(VM).unwrap();
    assert_eq!(r.hardware.memory, 4096);
    assert_eq!(r.hardware.cpus, 2);
    assert_eq!(r.geometry.as_ref().unwrap().gib, 6);
    assert_eq!(r.revision, None);
    assert!(r.hardware.pending.is_empty());
    let lease = pool.reserve_external(VM).unwrap();
    assert!(pool.remove(VM).is_err());
    let stale = lease.clone();
    pool.release_external(lease).unwrap();
    let next = pool.reserve_external(VM).unwrap();
    assert!(pool.release_external(stale).is_err());
    pool.release_external(next).unwrap();
    let hardware = HardwareChange {
        memory: 2048,
        cpus: Some(4),
        region: Some("berlin".into()),
        ssh: true,
        bridge: true,
        profile: None,
    };
    pool.configure_hardware(VM, hardware).unwrap();
    let r = pool.record(VM).unwrap();
    assert_eq!(
        r.hardware.pending,
        vec![
            lyra_runtime_core::vm_lifecycle::Device::Region,
            lyra_runtime_core::vm_lifecycle::Device::Ssh,
            lyra_runtime_core::vm_lifecycle::Device::Bridge
        ]
    );
    assert!(!f.root.join("vms").join(VM).join("ssh/guest-host").exists());
    assert_eq!(r.marker.as_deref(), Some(b"pending".as_slice()));
    assert!(pool.ssh_identity(VM).unwrap().1 >= 1024);
    let network =
        Network::requested(json!({"socks5":"socks5://fixture.local:1080:fixture:fixture-secret"}))
            .unwrap();
    pool.configure_network(VM, network).unwrap();
    let view = pool.catalog().to_string();
    assert!(!view.contains("fixture-secret"));
    assert!(view.contains("fixture.local:1080"));
    let path = f.root.join("vms").join(VM).join("network.json");
    write(&path, b"\"offline\"");
    assert!(pool.remove(VM).is_err());
    assert!(pool
        .configure_network(VM, Network::requested(json!("offline")).unwrap())
        .is_err());
    assert_eq!(fs::read(&path).unwrap(), b"\"offline\"");
    let mut pool = f.pool();
    pool.remove(VM).unwrap();
    assert!(!f.root.join("vms").join(VM).exists());
}

#[test]
fn hardware_and_network_legacy_json_and_defaults() {
    let h = Hardware::parse(
        json!({"memory":4096,"ssh":false,"bridge":false,"pending":["ssh","region","ssh"]}),
        None,
        false,
    )
    .unwrap();
    assert_eq!(
        String::from_utf8(h.persisted()).unwrap(),
        r#"{"memory": 4096, "cpus": 2, "region": "utc", "ssh": false, "bridge": false, "pending": ["ssh", "region", "ssh"], "profile": {"username": "ubuntu", "hostname": "lyra.local", "tempdir": "/tmp"}}"#
    );
    assert!(Hardware::parse(
        json!({"memory":4096,"ssh":true,"bridge":false,"pending":[]}),
        None,
        false
    )
    .is_err());
    assert!(Network::requested(json!("proxy-lab")).is_err());
    assert_eq!(
        Network::parse(json!("proxy-dev"), false).unwrap().public()["network"],
        "offline"
    );
    assert!(Network::requested(json!({"socks5":"host:0"})).is_err());
    assert!(Profile::parse(json!({"username":"root","hostname":"a","tempdir":"/tmp"})).is_err());
}

#[test]
fn approved_project_and_collision_guards() {
    let f = Fixture::new();
    let store = VmStore::new(f.state.clone(), f.home.clone(), vec![], true, false).unwrap();
    assert_eq!(
        store.approve_shares(&json!([f.key])).unwrap()[0].path,
        f.project
    );
    assert!(store.approve_shares(&json!([f.key, f.key])).is_err());
    assert!(store
        .approve_shares(&json!([{"key":f.key,"mode":"read-write","path":"/tmp"}]))
        .is_err());
    let old = f.project.with_file_name("moved");
    fs::rename(&f.project, &old).unwrap();
    private(&f.project);
    assert!(store.approve_shares(&json!([f.key])).is_err());
}

#[test]
fn corrupted_vm_is_catalog_error_without_repair() {
    let f = Fixture::new();
    f.legacy();
    let p = f.root.join("vms").join(VM).join("hardware.json");
    write(&p, b"{broken");
    let pool = f.pool();
    assert!(pool.record(VM).is_err());
    assert_eq!(pool.catalog()["errors"][0]["name"], VM);
    assert_eq!(fs::read(p).unwrap(), b"{broken");
}

#[test]
fn exact_legacy_python_reader_oracle() {
    let Some(path) = std::env::var_os("LYRA_OWNER_VM_TEST_ORACLE") else {
        return;
    };
    let rows: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    for row in rows.as_array().unwrap() {
        let kind = row["kind"].as_str().unwrap();
        let value = row["value"].clone();
        let args = row["args"].as_array().unwrap();
        let actual = match kind {
            "hardware" => {
                let ssh = args[0].as_bool().unwrap();
                let bridge = args[1].as_bool().unwrap();
                let result = if value.is_null() {
                    Ok(Hardware::defaults(ssh, bridge))
                } else {
                    Hardware::parse(value, ssh.then_some(32123), bridge)
                };
                result
                    .ok()
                    .map(|h| serde_json::from_slice::<serde_json::Value>(&h.persisted()).unwrap())
            }
            "network" => Network::parse(
                if value.is_null() {
                    json!("offline")
                } else {
                    value
                },
                args[0].as_bool().unwrap(),
            )
            .ok()
            .map(|n| n.public()),
            "profile" => Profile::parse(value.clone()).ok().map(|_| value),
            _ => panic!(),
        };
        assert_eq!(
            actual.unwrap_or(serde_json::Value::Null),
            row["expected"],
            "synthetic reader kind: {kind}"
        );
    }
}

#[test]
fn failed_create_and_qmp_owner_admission() {
    let f = Fixture::new();
    let mut pool = f.pool();
    let relay =
        ReviewedRelay::from_reviewed_release("AAAA".into(), "fuse-rust-1-0123456789abcdef".into())
            .unwrap();
    let request = CreateVm {
        name: VM.into(),
        projects: json!([]),
        network: Network::requested(json!("offline")).unwrap(),
        hardware: Hardware::defaults(false, false),
        disk_gib: 6,
    };
    assert!(pool.create(request, &relay).is_err());
    assert!(!f.root.join("vms").join(VM).exists());
    f.legacy();
    let mut qmp = Registry::default();
    qmp.owner_fixture_attach(&f.state, VM).unwrap();
    let mut pool = VmPool::load(
        VmStore::new(f.state.clone(), f.home.clone(), vec![], true, false).unwrap(),
        qmp,
    )
    .unwrap();
    assert!(pool.remove(VM).is_err());
    assert!(pool
        .configure_network(VM, Network::requested(json!("offline")).unwrap())
        .is_err());
    assert!(f.root.join("vms").join(VM).exists());
}

#[test]
#[ignore = "requires explicit existing reviewed cached Ubuntu and relay test asset; never boots VM"]
fn real_pinned_cache_create_share_resize_remove() {
    let f = Fixture::new();
    let template = PathBuf::from(
        std::env::var_os("LYRA_OWNER_VM_TEST_CACHE").expect("authorized cached image fixture"),
    );
    let (image, _) = disk_provision::release().unwrap();
    let dest = f.root.join("cache/images").join(image);
    fs::copy(template, &dest).unwrap();
    fs::set_permissions(&dest, fs::Permissions::from_mode(0o400)).unwrap();
    let relay = ReviewedRelay::from_reviewed_release(
        fs::read_to_string(std::env::var_os("LYRA_OWNER_VM_TEST_RELAY").unwrap()).unwrap(),
        std::env::var("LYRA_OWNER_VM_TEST_RELAY_VERSION").unwrap(),
    )
    .unwrap();
    let mut pool = f.pool();
    let hardware = Hardware::defaults(true, true)
        .update(4096, 2, "berlin".into(), true, true, None)
        .unwrap();
    let network = Network::requested(json!("offline")).unwrap();
    let created = pool
        .create(
            CreateVm {
                name: VM.into(),
                projects: json!([f.key]),
                network,
                hardware,
                disk_gib: 6,
            },
            &relay,
        )
        .unwrap();
    assert_eq!(created["disk_gib"], 6);
    assert!(pool.ssh_identity(VM).unwrap().1 >= 1024);
    assert!(!f.root.join("vms").join(VM).join("ssh/guest-host").exists());
    assert_eq!(
        pool.record(VM).unwrap().hardware.pending,
        vec![lyra_runtime_core::vm_lifecycle::Device::Region]
    );
    assert_eq!(created["mounts"][0]["key"], f.key);
    let old_revision = pool.record(VM).unwrap().revision.clone();
    pool.configure_shares(VM, &json!([{"key":f.key,"mode":"read-write"}]))
        .unwrap();
    assert_ne!(pool.record(VM).unwrap().revision, old_revision);
    pool.resize(VM, 7).unwrap();
    assert_eq!(pool.record(VM).unwrap().geometry.as_ref().unwrap().gib, 7);
    assert_eq!(pool.record(VM).unwrap().manifest["disk_gib"], 7);
    assert_eq!(pool.record(VM).unwrap().shares[0].mode, "read-write");
    pool.remove(VM).unwrap();
    assert!(!f.root.join("vms").join(VM).exists());
}

#[test]
fn live_ssh_reconcile_exact_partial_effects_and_reject_unrelated_metadata() {
    // Disposable private state and sparse qemu-img fixture, not a running
    // guest. Reconciliation itself never probes the geometry or rewrites.
    use lyra_runtime_core::vm_lifecycle::{Device, FORWARD_VERSION};
    let f = Fixture::new();
    f.legacy();
    let mut pool = f.pool();
    pool.configure_hardware(
        VM,
        HardwareChange {
            memory: 1024,
            cpus: Some(1),
            region: Some("utc".into()),
            ssh: true,
            bridge: false,
            profile: None,
        },
    )
    .unwrap();
    let before = pool.record(VM).unwrap().clone();
    assert_eq!(before.hardware.pending, vec![Device::Ssh]);
    let store = VmStore::new(f.state.clone(), f.home.clone(), vec![], false, false).unwrap();
    let signature = f.state.owner_vm_ssh_signature(VM).unwrap().unwrap();
    let forward = FORWARD_VERSION.as_bytes();
    // Durable forward marker before pin/verification; an error now must not
    // roll it back or clear pending SSH based on an unverified outcome.
    f.state
        .marker_write(VM, "ssh-forwarding-version", forward)
        .unwrap();
    assert!(store
        .reconcile_live_ssh(&before, &before, None, signature)
        .is_err());
    let partial = store
        .reconcile_live_ssh(&before, &before, Some(forward), signature)
        .unwrap();
    assert_eq!(partial.hardware.pending, vec![Device::Ssh]);
    assert!(partial.same(&store.load(VM).unwrap()));
    // Actual typed pin writer publishes the pair; accept only the new exact
    // signature, retaining prior SSH bootstrap marker and pending hardware.
    let key = f.state.ssh_public(VM).unwrap();
    let port = before.ssh_port.unwrap();
    f.state.ssh_pin(VM, port, &key).unwrap();
    let pinned = f.state.owner_vm_ssh_signature(VM).unwrap().unwrap();
    assert_ne!(pinned, signature);
    assert!(store
        .reconcile_live_ssh(&before, &before, Some(forward), signature)
        .is_err());
    assert!(store
        .reconcile_live_ssh(&before, &before, Some(forward), pinned)
        .unwrap()
        .same(&store.load(VM).unwrap()));
    // Exact marker removal and later pending CAS are separate durable
    // checkpoints; neither implies completion of other settings.
    f.state.marker_remove(VM, "ssh-bootstrap").unwrap();
    let mut expected = before.clone();
    expected.marker = None;
    let marked = store
        .reconcile_live_ssh(&before, &expected, Some(forward), pinned)
        .unwrap();
    assert_eq!(marked.hardware.pending, vec![Device::Ssh]);
    assert!(marked.same(&store.load(VM).unwrap()));
    expected.hardware.pending.clear();
    let committed = expected.hardware.persisted();
    f.state
        .owner_vm_compare_write(
            VM,
            "hardware.json",
            before.raw_hardware.as_deref(),
            &committed,
            before.dir,
        )
        .unwrap();
    expected.raw_hardware = Some(committed.clone());
    let actual = store
        .reconcile_live_ssh(&before, &expected, Some(forward), pinned)
        .unwrap();
    assert!(actual.same(&store.load(VM).unwrap()));
    assert_eq!(
        actual.geometry.as_ref().unwrap().gib,
        before.geometry.as_ref().unwrap().gib
    );
    // Even an exact matching on-disk changed memory is not an allowed SSH
    // effect. Do not silently refresh arbitrary currently saved metadata.
    let mut unauthorized = expected.clone();
    unauthorized.hardware.memory = 2048;
    let other = unauthorized.hardware.persisted();
    f.state
        .owner_vm_compare_write(VM, "hardware.json", Some(&committed), &other, before.dir)
        .unwrap();
    unauthorized.raw_hardware = Some(other.clone());
    assert!(store
        .reconcile_live_ssh(&before, &unauthorized, Some(forward), pinned)
        .is_err());
    f.state
        .owner_vm_compare_write(VM, "hardware.json", Some(&other), &committed, before.dir)
        .unwrap();
    let changed_network = b"{\"socks5\": \"127.0.0.1:1\"}";
    f.state
        .owner_vm_compare_write(
            VM,
            "network.json",
            before.raw_network.as_deref(),
            changed_network,
            before.dir,
        )
        .unwrap();
    assert!(store
        .reconcile_live_ssh(&before, &expected, Some(forward), pinned)
        .is_err());
}

#[test]
fn ordinary_session_mount_approval_never_reloads_changed_index_or_directory() {
    let f = Fixture::new();
    let (session, _) = crate::projects::controller::load(&f.state, &f.home).unwrap();
    let session = session.unwrap();
    let store = VmStore::new(f.state.clone(), f.home.clone(), vec![], true, false).unwrap();
    let rows = store
        .approve_session_shares(&session, &json!([f.key]))
        .unwrap();
    store.recheck_session_shares(&session, &rows).unwrap();
    let path = f.root.join("projects.json");
    let raw = fs::read(&path).unwrap();
    let mut changed = raw.clone();
    changed.push(b' ');
    write(&path, &changed);
    assert!(matches!(
        store.approve_session_shares(&session, &json!([f.key])),
        Err(crate::error::Error::State(_))
    ));
    assert!(matches!(
        store.recheck_session_shares(&session, &rows),
        Err(crate::error::Error::State(_))
    ));
    assert_eq!(fs::read(&path).unwrap(), changed);
    write(&path, &raw);
    fs::rename(&f.project, f.tmp.join("old-project")).unwrap();
    private(&f.project);
    assert!(store
        .approve_session_shares(&session, &json!([f.key]))
        .is_err());
    assert!(store.recheck_session_shares(&session, &rows).is_err());
    assert!(fs::read_dir(f.root.join("vms")).unwrap().next().is_none());
}

#[test]
fn stopped_removal_rejects_replaced_directory_and_never_follows_symlinks() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    let parent = f.root.join("vms");
    let vm = parent.join(VM);
    private(&vm);
    let original = f.state.owner_vm_identity(VM).unwrap();
    let old = parent.join("old-fixture");
    fs::rename(&vm, &old).unwrap();
    private(&vm);
    let replacement = f.state.owner_vm_identity(VM).unwrap();
    assert_ne!(original, replacement);
    write(&vm.join("sentinel"), b"replacement");
    assert!(f.state.owner_vm_remove(VM, original).is_err());
    assert_eq!(fs::read(vm.join("sentinel")).unwrap(), b"replacement");
    assert!(old.is_dir());
    let outside = f.tmp.join("outside");
    private(&outside);
    write(&outside.join("sentinel"), b"retained");
    symlink(&outside, vm.join("link")).unwrap();
    assert!(f
        .state
        .owner_vm_remove("lyra-qemu-../outside", replacement)
        .is_err());
    f.state.owner_vm_remove(VM, replacement).unwrap();
    assert!(!vm.exists());
    assert!(old.is_dir());
    assert_eq!(fs::read(outside.join("sentinel")).unwrap(), b"retained");
    assert_eq!(fs::read_dir(&parent).unwrap().count(), 1);
}
