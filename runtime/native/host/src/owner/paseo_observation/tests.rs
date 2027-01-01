use super::*;
use crate::error::Result;
use serde_json::{json, Value};
use std::{
    fs,
    os::unix::fs::{symlink, PermissionsExt},
    path::{Path, PathBuf},
    time::Duration,
};
const VM: &str = "lyra-qemu-a";
const KEY: &str = "abcdef0123456789";
const PROJECT: &str = "/home/ubuntu/projects/Project A";
fn query(kind: ScopeKind) -> Query {
    Query::scope(kind, VM, "parent", KEY, PROJECT, Some("srv")).unwrap()
}
fn host_wire() -> Value {
    json!({"vm":VM,"registrationId":"reg","serverId":"srv","localServerId":"local","targetDescription":"ssh://lyra-qemu-a (daemon port 6767)","enabled":true,"status":"online","aliasMatches":1,"registrationMatches":1,"serverMatches":1})
}
fn wire(kind: ScopeKind) -> Value {
    let mut v = json!({"ok":true,"op": match kind {ScopeKind::Shell=>"shell-scope",ScopeKind::Agent=>"agent-scope",ScopeKind::Chat=>"chat-status"},"host":host_wire(),"session":{"routeServerId":"srv","routeAgentId":"parent","agent":"parent","cwd":format!("{PROJECT}/src"),"rawStatus":"idle","archived":false,"background":false,"permission":false,"activeTurn":false,"nextTurnPending":false,"workerLabel":false,"workerMetadata":false}});
    if kind == ScopeKind::Agent {
        v["session"]["provider"] = json!("codex");
    }
    v
}
fn parse(kind: ScopeKind, v: &Value) -> Result<Observation> {
    receipts::parse(&query(kind), &serde_json::to_vec(v).unwrap())
}
#[test]
fn exact_query_and_legacy_receipts() {
    let raw = serde_json::to_vec(&wire(ScopeKind::Shell)).unwrap();
    assert_eq!(
        super::fixture_shell_receipt(VM, "parent", KEY, PROJECT, "srv", &raw).unwrap(),
        json!({"ok":true,"serverId":"srv","agent":"parent","cwd":format!("{PROJECT}/src")})
    );
    let expected = json!({"op":"shell-scope","sourceVm":VM,"sourceAgentId":"parent","projectKey":KEY,"projectPath":PROJECT,"sourceServerId":"srv"});
    assert_eq!(
        serde_json::from_slice::<Value>(&query(ScopeKind::Shell).encoded().unwrap()).unwrap(),
        expected
    );
    let Observation::Shell(s) = parse(ScopeKind::Shell, &wire(ScopeKind::Shell)).unwrap() else {
        panic!("wrong observation")
    };
    assert_eq!(
        s.legacy_receipt(),
        json!({"ok":true,"serverId":"srv","agent":"parent","cwd":format!("{PROJECT}/src")})
    );
    let mut w = wire(ScopeKind::Agent);
    let Observation::Agent(a) = parse(ScopeKind::Agent, &w).unwrap() else {
        panic!("wrong observation")
    };
    let a: AgentObservation = a;
    assert_eq!(a.role, Role::Leader);
    assert_eq!(
        a.legacy_receipt(),
        json!({"ok":true,"role":"leader","provider":"codex"})
    );
    w["session"]["workerLabel"] = true.into();
    let Observation::Agent(a) = parse(ScopeKind::Agent, &w).unwrap() else {
        panic!("wrong observation")
    };
    assert_eq!(a.role, Role::Worker);
    assert!(Query::scope(ScopeKind::Shell, "localhost", "parent", KEY, PROJECT, None).is_err());
    assert!(Query::scope(ScopeKind::Shell, VM, "parent", KEY, "/tmp", None).is_err());
    assert!(Query::scope(ScopeKind::Agent, VM, "../x", KEY, PROJECT, None).is_err());
}
#[test]
fn strict_host_registration_and_chat_status_are_not_authorities() {
    let q = Query::registration(VM, None).unwrap();
    let mut w = json!({"ok":true,"op":"host-registration","host":host_wire()});
    let Observation::Registration(h) =
        receipts::parse(&q, &serde_json::to_vec(&w).unwrap()).unwrap()
    else {
        panic!()
    };
    assert_eq!(h.status, HostStatus::Online);
    w["host"]["status"] = json!("offline");
    w["host"]["serverId"] = Value::Null;
    w["host"]["serverMatches"] = 0.into();
    let Observation::Registration(h) =
        receipts::parse(&q, &serde_json::to_vec(&w).unwrap()).unwrap()
    else {
        panic!()
    };
    assert_eq!(h.status, HostStatus::Offline);
    assert!(h.server_id.is_none());
    assert!(receipts::parse(
        &Query::registration(VM, Some("srv")).unwrap(),
        &serde_json::to_vec(&w).unwrap()
    )
    .is_err());
    let mut s = wire(ScopeKind::Chat);
    for (field, val, expected) in [
        ("nextTurnPending", json!(true), ChatStatus::Running),
        ("permission", json!(true), ChatStatus::Permission),
        ("archived", json!(true), ChatStatus::Archived),
    ] {
        s["session"][field] = val;
        let Observation::Chat(c) = parse(ScopeKind::Chat, &s).unwrap() else {
            panic!()
        };
        assert_eq!(c.status, expected);
    }
    s["op"] = json!("shell-scope");
    assert!(parse(ScopeKind::Shell, &s).is_err());
}
#[test]
fn denies_every_ambiguous_or_unbound_receipt() {
    for (field, value) in [
        ("vm", json!("lyra-qemu-b")),
        ("registrationId", json!("../x")),
        ("serverId", json!("other")),
        ("localServerId", json!("srv")),
        ("targetDescription", json!("tcp://local")),
        ("enabled", false.into()),
        ("status", json!("offline")),
        ("aliasMatches", 2.into()),
        ("registrationMatches", 2.into()),
        ("serverMatches", 2.into()),
    ] {
        let mut w = wire(ScopeKind::Shell);
        w["host"][field] = value;
        assert!(parse(ScopeKind::Shell, &w).is_err(), "{field}");
    }
    for (field, value) in [
        ("routeServerId", json!("other")),
        ("routeAgentId", json!("other")),
        ("agent", json!("other")),
        ("cwd", json!(format!("{PROJECT}-other"))),
        ("cwd", json!(format!("{PROJECT}/../other"))),
        ("cwd", json!(format!("{PROJECT}//other"))),
        ("cwd", json!(format!("{PROJECT}/bad\nname"))),
        ("rawStatus", json!("closed")),
        ("rawStatus", json!("error")),
        ("rawStatus", json!("unknown")),
        ("archived", true.into()),
        ("background", true.into()),
        ("provider", Value::Null),
        ("pendingPermissions", json!([])),
    ] {
        let mut w = wire(ScopeKind::Shell);
        w["session"][field] = value;
        assert!(parse(ScopeKind::Shell, &w).is_err(), "{field}");
    }
    let mut w = wire(ScopeKind::Agent);
    w["session"]["provider"] = json!("codex/model");
    assert!(parse(ScopeKind::Agent, &w).is_err());
    let raw = serde_json::to_string(&wire(ScopeKind::Shell)).unwrap();
    for bytes in [
        raw.replace("\"ok\":true", "\"ok\":true,\"ok\":true")
            .into_bytes(),
        format!("{raw} {{}}").into_bytes(),
        vec![0xff],
        vec![b' '; 8193],
        b"{".to_vec(),
        [b"\xef\xbb\xbf".as_slice(), raw.as_bytes()].concat(),
    ] {
        assert!(receipts::parse(&query(ScopeKind::Shell), &bytes).is_err());
    }
}
struct Fixture {
    base: PathBuf,
    root: PathBuf,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}
fn private_dir(p: &Path) {
    fs::create_dir(p).unwrap();
    fs::set_permissions(p, fs::Permissions::from_mode(0o700)).unwrap();
}
fn private_file(p: &Path, bytes: &[u8]) {
    fs::write(p, bytes).unwrap();
    fs::set_permissions(p, fs::Permissions::from_mode(0o600)).unwrap();
}
const SHIM: &str = include_str!("../../../../../dispatcher-sdk/observation.mjs");
const MOCK_SDK: &str = r#"
export function createPaseoClient(opts){
 if(opts.url!=='ws://127.0.0.1:6767/ws'||opts.connectTimeoutMs!==5000||opts.reconnect.enabled!==false||process.env.NODE_PATH||process.env.NODE_OPTIONS||process.env.PASEO_HOST)throw Error('wrong options');
 const host={metadata:{lyra_vm:'lyra-qemu-a'},registrationId:'reg',serverId:'srv',targetDescription:'ssh://lyra-qemu-a (daemon port 6767)',status:'online',enabled:true};
 const agent={id:'parent',cwd:'/home/ubuntu/projects/Project A/src',status:'idle',provider:'codex',labels:{},metadata:{}};
 return {connect:async()=>{},close:async()=>{},hosts:{list:async()=>({self:{serverId:'local'},hosts:[host]}),client:async(id)=>{if(id!=='srv')throw Error('route');return {dispose:async()=>{},agents:{ref(agentId){if(agentId!=='parent')throw Error('agent');return {address:{serverId:id,agentId},refresh:async()=>({agent})};}},get providers(){throw Error('provider called');}};}},get providers(){throw Error('provider called');}};
}
"#;
fn fixture(shim: &str) -> Fixture {
    let mut nonce = [0_u8; 16];
    getrandom::getrandom(&mut nonce).unwrap();
    let base = std::env::temp_dir().join(format!("lyra-paseo-read-fixture-{}", crate::hex(&nonce)));
    private_dir(&base);
    let base = base.canonicalize().unwrap();
    let root = base.join("snapshot");
    private_dir(&root);
    for path in [
        "node_modules",
        "node_modules/@getpaseo",
        "node_modules/@getpaseo/client",
        "node_modules/@getpaseo/client/dist",
    ] {
        private_dir(&root.join(path));
    }
    private_file(&root.join("observation.mjs"), shim.as_bytes());
    private_file(
        &root.join("node_modules/@getpaseo/client/package.json"),
        br#"{"name":"@getpaseo/client","version":"0.22.3","type":"module"}"#,
    );
    private_file(
        &root.join("node_modules/@getpaseo/client/dist/index.js"),
        MOCK_SDK.as_bytes(),
    );
    Fixture { base, root }
}
fn fake_node(f: &Fixture) -> PathBuf {
    let node = f.base.join("node");
    private_file(&node, b"reviewed fixed mock executable");
    fs::set_permissions(&node, fs::Permissions::from_mode(0o700)).unwrap();
    node
}
fn actual_node() -> PathBuf {
    PathBuf::from(
        std::env::var_os("LYRA_TEST_NODE").expect("explicit installed Node test artifact"),
    )
}
#[test]
fn complete_snapshot_is_pinned_and_requires_independent_review() {
    let f = fixture(SHIM);
    let node = fake_node(&f);
    let review: ReviewedDigests = snapshot::reviewed_fixture(&node, &f.root).unwrap();
    let sdk = ReviewedSdk::admit(&node, &f.root, review).unwrap();
    assert!(sdk.verify().is_ok());
    let path = f.root.join("node_modules/@getpaseo/client/dist/index.js");
    private_file(&path, b"replacement");
    assert!(sdk.verify().is_err());
    assert!(ReviewedSdk::admit(&node, &f.root, review).is_err());
    let f = fixture(SHIM);
    let node = fake_node(&f);
    let review = snapshot::reviewed_fixture(&node, &f.root).unwrap();
    let sdk = ReviewedSdk::admit(&node, &f.root, review).unwrap();
    private_file(&f.root.join("added.mjs"), b"x");
    assert!(sdk.verify().is_err());
    let f = fixture(SHIM);
    let node = fake_node(&f);
    let review = snapshot::reviewed_fixture(&node, &f.root).unwrap();
    let sdk = ReviewedSdk::admit(&node, &f.root, review).unwrap();
    let replaced = f.base.join("replacement");
    private_file(&replaced, b"reviewed fixed mock executable");
    fs::set_permissions(&replaced, fs::Permissions::from_mode(0o700)).unwrap();
    fs::rename(replaced, &node).unwrap();
    assert!(sdk.verify().is_err());
}
#[test]
fn refuses_links_in_snapshot_and_ancestor_module_fallback() {
    let f = fixture(SHIM);
    let node = fake_node(&f);
    let review = snapshot::reviewed_fixture(&node, &f.root).unwrap();
    symlink(f.root.join("observation.mjs"), f.root.join("link")).unwrap();
    assert!(ReviewedSdk::admit(&node, &f.root, review).is_err());
    fs::remove_file(f.root.join("link")).unwrap();
    fs::hard_link(f.root.join("observation.mjs"), f.root.join("hard")).unwrap();
    assert!(ReviewedSdk::admit(&node, &f.root, review).is_err());
    fs::remove_file(f.root.join("hard")).unwrap();
    private_dir(&f.base.join("node_modules"));
    assert!(ReviewedSdk::admit(&node, &f.root, review).is_err());
}
#[test]
#[ignore = "explicit installed Node, offline synthetic SDK only"]
fn fixed_real_node_executes_mock_sdk_entrypoint_only() {
    let node = actual_node();
    let f = fixture(SHIM);
    let review = snapshot::reviewed_fixture(&node, &f.root).unwrap();
    let mut runner = Runner::new(ReviewedSdk::admit(&node, &f.root, review).unwrap());
    assert!(matches!(
        runner
            .observe(&Query::registration(VM, Some("srv")).unwrap())
            .unwrap(),
        Observation::Registration(_)
    ));
    assert!(matches!(
        runner.observe(&query(ScopeKind::Shell)).unwrap(),
        Observation::Shell(_)
    ));
    assert!(matches!(
        runner.observe(&query(ScopeKind::Agent)).unwrap(),
        Observation::Agent(_)
    ));
    assert!(matches!(
        runner.observe(&query(ScopeKind::Chat)).unwrap(),
        Observation::Chat(_)
    ));
    assert!(runner.ready_to_shutdown());
}
#[test]
#[ignore = "explicit installed Node, offline fixed helpers only"]
fn fixed_mock_helpers_reject_oversized_partial_bad_exit_timeout_without_retry() {
    let node = actual_node();
    for shim in [
        r#"for await(const _ of process.stdin){};process.stdout.write('x'.repeat(8193));"#,
        r#"for await(const _ of process.stdin){};process.stdout.write('{');"#,
        r#"for await(const _ of process.stdin){};process.stdout.write('{}');process.exitCode=1;"#,
        r#"for await(const _ of process.stdin){};setTimeout(()=>{},10000);"#,
    ] {
        let f = fixture(shim);
        let review = snapshot::reviewed_fixture(&node, &f.root).unwrap();
        let mut runner = Runner::new(ReviewedSdk::admit(&node, &f.root, review).unwrap());
        assert!(runner
            .fixture_deadline(&query(ScopeKind::Shell), Duration::from_secs(1))
            .is_err());
        assert!(runner.ready_to_shutdown());
    }
}

#[test]
fn rejects_missing_or_unreviewed_module_and_wrong_package_version() {
    let f = fixture(SHIM);
    let node = fake_node(&f);
    let review = snapshot::reviewed_fixture(&node, &f.root).unwrap();
    fs::remove_file(f.root.join("node_modules/@getpaseo/client/dist/index.js")).unwrap();
    assert!(ReviewedSdk::admit(&node, &f.root, review).is_err());
    let f = fixture(SHIM);
    let node = fake_node(&f);
    private_file(
        &f.root.join("node_modules/@getpaseo/client/package.json"),
        br#"{"name":"@getpaseo/client","version":"0.22.4","type":"module"}"#,
    );
    let review = snapshot::reviewed_fixture(&node, &f.root).unwrap();
    assert!(ReviewedSdk::admit(&node, &f.root, review).is_err());
    let f = fixture(SHIM);
    let node = fake_node(&f);
    let review = snapshot::reviewed_fixture(&node, &f.root).unwrap();
    let sdk = ReviewedSdk::admit(&node, &f.root, review).unwrap();
    fs::set_permissions(
        f.root.join("observation.mjs"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    assert!(sdk.verify().is_err());
}
fn hex_digest(s: &str) -> [u8; 32] {
    assert_eq!(s.len(), 64);
    let mut result = [0; 32];
    for (i, o) in result.iter_mut().enumerate() {
        *o = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).unwrap();
    }
    result
}
#[test]
#[ignore = "reviewed official SDK artifact admission only; no Node process/network"]
fn official_sdk_candidate_admission_does_not_execute() {
    let node = actual_node();
    let root =
        PathBuf::from(std::env::var_os("LYRA_SDK_CANDIDATE_ROOT").expect("candidate snapshot"));
    let review = ReviewedDigests {
        executable: hex_digest(&std::env::var("LYRA_SDK_NODE_SHA256").unwrap()),
        complete_tree: hex_digest(&std::env::var("LYRA_SDK_TREE_SHA256").unwrap()),
    };
    let sdk = ReviewedSdk::admit(&node, &root, review).unwrap();
    assert!(sdk.verify().is_ok());
}
