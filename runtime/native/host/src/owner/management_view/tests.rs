use super::*;
use std::io::Write;
use std::os::unix::{
    fs::DirBuilderExt,
    net::{UnixListener, UnixStream},
};
use std::{
    thread,
    time::{Duration, Instant},
};
struct SocketFixture(std::path::PathBuf);
impl SocketFixture {
    fn new() -> Self {
        let mut r = [0u8; 16];
        getrandom::getrandom(&mut r).unwrap();
        let p = std::path::Path::new("/tmp")
            .canonicalize()
            .unwrap()
            .join(format!("lyra-native-observe-{}", crate::hex(&r)));
        std::fs::DirBuilder::new().mode(0o700).create(&p).unwrap();
        Self(p)
    }
    fn pair(&self) -> (ConsoleSession, UnixStream) {
        let path = self.0.join("serial.sock");
        if path.exists() {
            std::fs::remove_file(&path).unwrap();
        }
        let listener = UnixListener::bind(&path).unwrap();
        let console = ConsoleSession::connect(&path, Duration::from_secs(2)).unwrap();
        let (peer, _) = listener.accept().unwrap();
        (console, peer)
    }
}
impl Drop for SocketFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn send(console: &ConsoleSession, peer: &mut UnixStream, bytes: &[u8]) {
    let want = console.cursor().unwrap() + bytes.len() as u64;
    peer.write_all(bytes).unwrap();
    let end = Instant::now() + Duration::from_secs(2);
    while console.cursor().unwrap() < want {
        assert!(Instant::now() < end);
        thread::sleep(Duration::from_millis(5));
    }
}
#[test]
fn actual_serial_observation_required_optional_skill_and_sticky_failure() {
    let catalog = super::super::mount_plan::observation_test_catalog();
    let root = SocketFixture::new();
    let (console, mut peer) = root.pair();
    let status = OwnerVmStatus::Active("running".into());
    let mut tracker = BootTracker::default();
    send(
        &console,
        &mut peer,
        b"LYRA_PREVIEW_READY\nLYRA_SHARE_OK_aaaaaaaa",
    );
    let a = tracker
        .observe(&catalog, &status, Some(&console), FileChannel::Healthy)
        .unwrap();
    assert!(a.ready);
    assert!(a.share_keys.is_empty());
    send(&console,&mut peer,b"aaaaaaaa\nLYRA_SHARE_OK_cccccccccccccccc\nLYRA_SHARE_OK_0000000000000001\nLYRA_SHARE_OK_dddddddddddddddd\n");
    let a = tracker
        .observe(&catalog, &status, Some(&console), FileChannel::Healthy)
        .unwrap();
    assert_eq!(
        a.share_keys,
        BTreeSet::from([*b"aaaaaaaaaaaaaaaa", *b"cccccccccccccccc"])
    );
    assert!(a.skills_mounted);
    assert!(a.sync_errors.is_empty());
    let paused = tracker
        .observe(
            &catalog,
            &OwnerVmStatus::Active("paused".into()),
            Some(&console),
            FileChannel::Healthy,
        )
        .unwrap();
    assert!(paused.ready);
    assert!(!paused.skills_mounted);
    send(&console, &mut peer, b"LYRA_SHARE_FAILED\n");
    let denied = tracker
        .observe(&catalog, &status, Some(&console), FileChannel::Healthy)
        .unwrap();
    assert!(denied.ready);
    assert!(denied.share_keys.is_empty());
    assert!(!denied.skills_mounted);
    assert_eq!(denied.sync_errors, vec!["Не удалось подключить папки VM"]);
    send(&console,&mut peer,b"LYRA_SHARE_OK_aaaaaaaaaaaaaaaa\nLYRA_SHARE_OK_bbbbbbbbbbbbbbbb\nLYRA_SHARE_OK_0000000000000001\n");
    assert!(tracker
        .observe(&catalog, &status, Some(&console), FileChannel::Healthy)
        .unwrap()
        .share_keys
        .is_empty());
    console.close();
    assert_eq!(
        tracker
            .observe(&catalog, &OwnerVmStatus::Stopped, None, FileChannel::Absent)
            .unwrap(),
        BootView::default()
    );
    let (fresh, mut next) = root.pair();
    send(&fresh, &mut next, b"LYRA_PREVIEW_READY\n");
    let next = tracker
        .observe(&catalog, &status, Some(&fresh), FileChannel::Healthy)
        .unwrap();
    assert!(next.ready);
    assert!(next.share_keys.is_empty());
    assert!(next.sync_errors.is_empty());
    let closed = tracker
        .observe(&catalog, &status, Some(&fresh), FileChannel::Closed)
        .unwrap();
    assert!(closed.ready);
    assert_eq!(closed.sync_errors, vec!["Канал файлов VM закрылся"]);
    fresh.close();
}
#[test]
fn native_region_labels_reject_unrepresentable_legacy_text() {
    assert!(matches!(region(RegionStatus::Other), Err(Error::Invalid)));
    assert_eq!(region(RegionStatus::Error).unwrap(), "error");
}

#[test]
fn owner_catalog_uses_verified_evidence_and_existing_session_shape() {
    let status = OwnerVmStatus::Active("paused".into());
    let boot = BootView {
        ready: true,
        share_keys: BTreeSet::from([*b"aaaaaaaaaaaaaaaa"]),
        skills_mounted: false,
        sync_errors: vec![],
    };
    let raw = json!({"name":"lyra-qemu-one","memory_mib":1024,"cpus":2,"region":"utc","bridge_enabled":false,
       "network":"socks5","proxy_address":"localhost:1","disk_gib":6,"disk_allocated_bytes":100,"ssh_port":null,"can_reconfigure":true,
       "mounts":[{"key":"aaaaaaaaaaaaaaaa","mode":"read-write","filters":{"gitignore":true,"lyraignore":true,"private":true}},
        {"key":"bbbbbbbbbbbbbbbb","mode":"read-only","filters":{"gitignore":true,"lyraignore":true,"private":true}}]});
    let view = vm_view(
        raw.clone(),
        ManagementObservation {
            status: &status,
            boot: &boot,
            region: RegionStatus::Pending,
            console_open: true,
            bridge_open: false,
            gateway_enabled: false,
            usage: Some(Usage {
                cpu_percent: 2.5,
                rss_bytes: 1024,
            }),
            migration_hint: Some("fixed-old-hint"),
            paused_harnesses: json!({"codex":"paused"}),
            profile: json!({"username":"ubuntu"}),
        },
    )
    .unwrap();
    assert_eq!(view["state"], "Running");
    assert_eq!(view["ready"], true);
    assert_eq!(view["mounts"][0]["verified"], true);
    assert_eq!(view["mounts"][1]["verified"], false);
    assert_eq!(view["usage"], json!({"cpu_percent":2.5,"rss_bytes":1024}));
    assert_eq!(view["region_status"], "pending");
    assert_eq!(view["proxy_address"], "localhost:1");
    assert_eq!(view["profile"], json!({"username":"ubuntu"}));
    let stopped = vm_view(
        raw,
        ManagementObservation {
            status: &OwnerVmStatus::Stopped,
            boot: &boot,
            region: RegionStatus::Pending,
            console_open: true,
            bridge_open: true,
            gateway_enabled: true,
            usage: Some(Usage {
                cpu_percent: 2.5,
                rss_bytes: 1024,
            }),
            migration_hint: None,
            paused_harnesses: json!({}),
            profile: json!({}),
        },
    )
    .unwrap();
    assert_eq!(stopped["state"], "Stopped");
    assert_eq!(stopped["ready"], false);
    assert_eq!(stopped["mounts"][0]["verified"], false);
    assert!(stopped.get("usage").is_none());
    assert_eq!(stopped["console"], false);
    assert_eq!(stopped["proxy_enabled"], false);
    assert_eq!(stopped["host_bridge"], false);
    let p = Project {
        key: "aaaaaaaaaaaaaaaa".into(),
        root: "/synthetic/a".into(),
        name: "a".into(),
        target: "/home/ubuntu/projects/a".into(),
        identity: [1, 2],
        shared: false,
    };
    let expected = json!({"configured":true,"mounted":true,"state":"Running","mode":"read-write"});
    let catalog = project_catalog(&[p], json!({"vms":[view],"available":true})).unwrap();
    assert_eq!(
        catalog["projects"][0]["sessions"]["lyra-qemu-one"],
        expected
    );
    assert_eq!(catalog["running"], json!(["lyra-qemu-one"]));
}

#[test]
fn catalog_legacy_mount_defaults_and_strict_input() {
    let share: Share = serde_json::from_value(json!({"key":"aaaaaaaaaaaaaaaa"})).unwrap();
    assert_eq!(share.mode, "read-only");
    assert_eq!(
        json!(share.filters),
        json!({"gitignore":true,"lyraignore":true,"private":true})
    );
    for value in [
        json!({"key":"aaaaaaaaaaaaaaaa","filters":{"private":1}}),
        json!({"key":"aaaaaaaaaaaaaaaa","mode":null}),
        json!({"key":"aaaaaaaaaaaaaaaa","path":"/unexpected"}),
    ] {
        assert!(serde_json::from_value::<Share>(value).is_err());
    }
}

#[test]
fn catalog_rejects_bad_evidence_even_without_projects() {
    let mut vm = json!({"name":"lyra-qemu-test","state":"Stopped","mounts":[
        {"key":"aaaaaaaaaaaaaaaa","verified":true,"mode":"read-only"}
    ]});
    assert!(project_catalog(&[], json!({"vms":[vm]})).is_err());
    vm["mounts"][0]["verified"] = json!(false);
    assert!(project_catalog(&[], json!({"vms":[vm]})).is_ok());
    vm["mounts"][0]["mode"] = json!("unknown");
    assert!(project_catalog(&[], json!({"vms":[vm]})).is_err());
}

#[test]
fn observed_proxy_is_only_a_public_endpoint() {
    use super::super::vm_store::Network;
    for invalid in ["host:1080:user:secret", "socks5://host:1080", "host:0", "host:65536"] {
        assert!(Network::observed("socks5", Some(invalid.into())).is_err());
    }
    assert!(Network::observed("unknown", None).is_err());
    assert_eq!(
        Network::observed("socks5", Some("Host_1:1080".into())).unwrap(),
        json!({"network":"socks5","proxy_address":"Host_1:1080"})
    );
    for mode in ["offline", "proxy-lab"] {
        assert_eq!(
            Network::observed(mode, Some("ignored".into())).unwrap(),
            json!({"network":mode,"proxy_address":null})
        );
    }
    assert!(Network::observed("socks5", None).unwrap()["proxy_address"].is_null());
}
