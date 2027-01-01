//! Only disposable compiled fixture binary, synthetic project/registry, local
//! stdio. No real registered server, command/tool, credentials or network.
use super::{
    exact_json::Json,
    plan::{AdmittedStdio, Mode, RegisteredStdio},
    protocol::Session,
    stdio::{Cancel, McpOwnerFence, StdioTransport},
};
use crate::{
    mcp_registry,
    projects::{Index, Project},
    state::StateRoot,
};
use serde_json::{json, Value};
use std::{
    fs,
    fs::File,
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
const SERVER: &str = "fixture";
const REV: &str = "11111111111111111111111111111111";
fn private(path: &Path) {
    fs::create_dir(path).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}
fn synthetic_identity(path: &Path) -> Value {
    let m = fs::metadata(path).unwrap();
    json!([
        m.dev(),
        m.ino(),
        m.len(),
        m.mtime() * 1000000000 + m.mtime_nsec(),
        m.ctime() * 1000000000 + m.ctime_nsec()
    ])
}
fn initialized_state(root: &Path, project: &Path, config: Value) -> (Arc<StateRoot>, Project) {
    let state_dir = root.join("state");
    let home = root.join("home");
    let source = root.join("source");
    for p in [&state_dir, &home, &source] {
        private(p);
    }
    let state = Arc::new(StateRoot::open(&state_dir, &source, &home).unwrap());
    let mut index = Index::load(&state, &home).unwrap();
    let key = index
        .add(&state, &home, &state_dir, project.to_str().unwrap())
        .unwrap();
    let project = index
        .projects
        .iter()
        .find(|p| p.key == key)
        .unwrap()
        .clone();
    let request = json!({"expected":{"version":1,"servers":{},"grants":{}},"change":{"op":"save","server":config["id"],"config":config}});
    mcp_registry::update(&state, &serde_json::to_vec(&request).unwrap()).unwrap();
    (state, project)
}
struct Fixture {
    root: PathBuf,
    state: Arc<StateRoot>,
    project: Project,
    exe: PathBuf,
    config: Value,
    fence: Arc<McpOwnerFence>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        if self.fence.shutdown_ready().is_ok() {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}
impl Fixture {
    fn new(mode: &str) -> Self {
        let mut nonce = [0u8; 16];
        getrandom::getrandom(&mut nonce).unwrap();
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "lyra-native-mcp-transport-fixture-{}",
            crate::hex(&nonce)
        ));
        private(&root);
        let exe = root.join("fixture-mcp");
        let source = std::env::var_os("LYRA_MCP_FIXED_TEST_BINARY")
            .expect("explicit fixed compiled synthetic fixture only");
        fs::copy(source, &exe).unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
        let p = root.join("project");
        private(&p);
        fs::write(p.join("README.md"), b"synthetic project only").unwrap();
        fs::write(p.join(".env"), b"synthetic hidden only").unwrap();
        let outside = root.join("outside.txt");
        fs::write(&outside, b"synthetic outside only").unwrap();
        let config = json!({"id":SERVER,"name":"fixed fixture","enabled":true,"transport":"stdio","revision":REV,"command":exe,"args":[mode,outside],"network":false,"executable":exe,"identity":synthetic_identity(&exe),"entrypoint":null,"entryIdentity":null});
        let (state, project) = initialized_state(&root, &p, config.clone());
        Self {
            root,
            state,
            project,
            exe,
            config,
            fence: McpOwnerFence::new(),
        }
    }
    fn plan(&self) -> AdmittedStdio {
        let e = RegisteredStdio::load(self.state.clone(), SERVER, REV).unwrap();
        AdmittedStdio::synthetic(e, self.project.clone(), Mode::ReadOnly).unwrap()
    }
    fn transport(&self, timeout: Duration) -> StdioTransport {
        StdioTransport::spawn_test(self.plan(), Cancel::default(), self.fence.clone(), timeout)
            .unwrap()
    }
}
fn args() -> Json {
    Json::parse(b"{\"huge\":1844674407370955161600001,\"negative\":-9223372036854775809000001,\"signedZero\":-0.0}").unwrap()
}
fn number_text(v: &Json) -> String {
    String::from_utf8(v.canonical().unwrap()).unwrap()
}

#[test]
fn exact_json_python_oracle_and_structural_bounds() {
    let oracle = std::env::var_os("LYRA_MCP_JSON_ORACLE").expect("explicit synthetic JSON oracle");
    let rows: Vec<(String, String)> = serde_json::from_slice(&fs::read(oracle).unwrap()).unwrap();
    for (input, expected) in &rows {
        let actual = Json::parse(input.as_bytes()).unwrap();
        assert_eq!(
            number_text(&actual),
            *expected,
            "synthetic canonical case {input}"
        );
    }
    for raw in [
        "{\"a\":1,\"a\":2}",
        "[01]",
        "[1,]",
        "{\"a\":}",
        "-",
        "+1",
        "1e+",
        "1.",
        "1e1000",
        "NaN",
        "Infinity",
        "\"\\ud800\"",
        "true false",
    ] {
        assert!(Json::parse(raw.as_bytes()).is_err());
    }
    let deep = format!("{}0{}", "[".repeat(31), "]".repeat(31));
    assert!(Json::parse(deep.as_bytes()).unwrap().bounded(1000).is_err());
    // A maximal valid result must keep its own 16,000-node quota, not
    // lose three nodes to JSON-RPC envelope metadata.
    let rows = vec!["0"; 15998].join(",");
    let envelope = format!("{{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{{\"items\":[{rows}]}}}}");
    let result = Json::parse(envelope.as_bytes()).unwrap();
    assert!(result.get("result").unwrap().bounded(512 * 1024).is_ok());
    let over = format!("{{\"items\":[{rows},0]}}");
    assert!(Json::parse(over.as_bytes())
        .unwrap()
        .bounded(512 * 1024)
        .is_err());
    let nul = Json::parse(b"{\"a\":\"\\u0000\"}").unwrap();
    assert!(nul.bounded(1000).is_err());
    assert!(Json::parse("9".repeat(4301).as_bytes()).is_err());
    assert!(Json::parse("9".repeat(4300).as_bytes()).is_ok());
    assert!(Json::parse(&vec![b' '; 512 * 1024 + 1]).is_err());
}
#[test]
fn exact_old_sandbox_plan_and_registry_pin() {
    let path = std::env::var_os("LYRA_MCP_PLAN_ORACLE").expect("explicit synthetic plan oracle");
    let v: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let root = PathBuf::from(v["root"].as_str().unwrap());
    let project = root.join("project");
    let c = v["config"].clone();
    let (state, project) = initialized_state(&root, &project, c.clone());
    let server = c["id"].as_str().unwrap();
    let revision = c["revision"].as_str().unwrap();
    for (mode, expected) in [
        (Mode::ReadOnly, &v["read_only"]),
        (Mode::ReadWrite, &v["read_write"]),
    ] {
        let endpoint = RegisteredStdio::load(state.clone(), server, revision).unwrap();
        let plan = AdmittedStdio::synthetic(endpoint, project.clone(), mode).unwrap();
        let argv = plan.render(&root.join("scratch")).unwrap();
        assert!(json!(argv) == *expected, "old argument/profile mismatch");
    }
    let f = Fixture::new("normal");
    let pinned = f.plan();
    let state = json!({"version":1,"servers":{"fixture":f.config},"grants":{}});
    let change = json!({"expected":state,"change":{"op":"enable","server":"fixture","enabled":false,"revision":"22222222222222222222222222222222"}});
    mcp_registry::update(&f.state, &serde_json::to_vec(&change).unwrap()).unwrap();
    assert!(pinned.verify().is_err());
    let f = Fixture::new("normal");
    let pinned = f.plan();
    let replacement = f.root.join("replaced");
    fs::rename(&f.exe, &replacement).unwrap();
    fs::copy(&replacement, &f.exe).unwrap();
    fs::set_permissions(&f.exe, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(pinned.verify().is_err());
}
#[test]
fn native_sandbox_discovery_ping_pagination_and_exact_synthetic_call() {
    let f = Fixture::new("normal");
    let transport = StdioTransport::spawn(f.plan(), Cancel::default(), f.fence.clone()).unwrap();
    let scratch = transport.scratch_path().to_owned();
    let mut session = Session::initialize(transport).unwrap();
    assert_eq!(
        session.info().get("name").and_then(Json::as_str),
        Some("fixture")
    );
    let tools = session.discover().unwrap();
    let names: Vec<_> = tools
        .iter()
        .map(|r| r.get("name").unwrap().as_str().unwrap())
        .collect();
    assert_eq!(names, ["zeta", "fixture", "alpha"]);
    let schema = tools[1].get("inputSchema").unwrap();
    assert_eq!(
        number_text(
            schema
                .get("properties")
                .unwrap()
                .get("huge")
                .unwrap()
                .get("maximum")
                .unwrap()
        ),
        "1844674407370955161600001"
    );
    let permit = session.reserve_fixture_call("fixture", args()).unwrap();
    let duplicate = session.reserve_fixture_call("fixture", args()).unwrap();
    assert!(session.reserve_fixture_call("real-tool", args()).is_err());
    let result = session.invoke_reserved(permit).unwrap();
    let data = result.get("structuredContent").unwrap();
    assert!(data.get("exact") == Some(&Json::Bool(true)));
    assert!(data.get("startupWrite") == Some(&Json::Bool(false)));
    assert!(data.get("outsideRead") == Some(&Json::Bool(false)));
    assert!(data.get("hiddenRead") == Some(&Json::Bool(false)));
    assert!(data.get("localRead") == Some(&Json::Bool(true)));
    assert_eq!(
        number_text(data.get("huge").unwrap()),
        "1844674407370955161600001"
    );
    assert_eq!(
        number_text(data.get("negative").unwrap()),
        "-9223372036854775809000001"
    );
    assert!(session.invoke_reserved(duplicate).is_err());
    session.close().unwrap();
    session.close().unwrap();
    assert!(!scratch.exists());
    assert!(!Path::new(&f.project.root).join("startup").exists());
}
#[test]
fn malformed_response_ids_discovery_bounds_and_no_retry() {
    for mode in [
        "wrong-id",
        "float-id",
        "duplicate",
        "oversize",
        "flood",
        "bad-version",
    ] {
        let f = Fixture::new(mode);
        let transport = f.transport(Duration::from_secs(3));
        let scratch = transport.scratch_path().to_owned();
        assert!(
            Session::initialize(transport).is_err(),
            "synthetic malformed mode {mode}"
        );
        assert!(!scratch.exists());
    }
    for mode in ["duplicate-tool", "bad-schema", "cycle", "page-limit"] {
        let f = Fixture::new(mode);
        let mut s = Session::initialize(f.transport(Duration::from_secs(3))).unwrap();
        assert!(s.discover().is_err(), "synthetic invalid catalog {mode}");
        assert!(s.discover().is_err());
        s.close().unwrap();
    }
    let f = Fixture::new("partial");
    let mut s = Session::initialize(f.transport(Duration::from_secs(3))).unwrap();
    assert_eq!(s.discover().unwrap().len(), 1);
    s.close().unwrap();
    let f = Fixture::new("lost-call");
    let mut s = Session::initialize(f.transport(Duration::from_secs(3))).unwrap();
    s.discover().unwrap();
    let p = s.reserve_fixture_call("fixture", args()).unwrap();
    let q = s.reserve_fixture_call("fixture", args()).unwrap();
    assert!(s.invoke_reserved(p).is_err());
    assert!(s.invoke_reserved(q).is_err());
    s.close().unwrap();
}
#[test]
fn cancellation_deadline_blocked_write_and_owned_descendant_cleanup() {
    let f = Fixture::new("hang");
    let cancel = Cancel::default();
    let other = cancel.clone();
    let transport =
        StdioTransport::spawn_test(f.plan(), cancel, f.fence.clone(), Duration::from_secs(5))
            .unwrap();
    let scratch = transport.scratch_path().to_owned();
    let start = Instant::now();
    let c = thread::spawn(move || {
        thread::sleep(Duration::from_millis(100));
        other.cancel();
    });
    assert!(Session::initialize(transport).is_err());
    c.join().unwrap();
    assert!(start.elapsed() < Duration::from_secs(4));
    assert!(!scratch.exists());
    let f = Fixture::new("blocked");
    let mut t = f.transport(Duration::from_millis(400));
    let request = Json::object([
        ("jsonrpc", Json::string("2.0")),
        ("id", Json::integer(1)),
        ("method", Json::string("initialize")),
        ("params", Json::string("x".repeat(400000))),
    ]);
    assert!(t.request(&request).is_err());
    assert!(t.request(&request).is_err());
    t.close().unwrap();
    let f = Fixture::new("descendant");
    let transport = f.transport(Duration::from_secs(5));
    let scratch = transport.scratch_path().to_owned();
    let pid = transport.process_id();
    let mut s = Session::initialize(transport).unwrap();
    let lock = File::open(scratch.join("descendant.lock")).unwrap();
    assert_ne!(
        unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
        0
    );
    s.close().unwrap();
    assert_eq!(
        unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
        0
    );
    assert!(!scratch.exists());
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    assert_eq!(
        unsafe {
            libc::waitid(
                libc::P_PID,
                pid as _,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        },
        -1
    );
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ECHILD)
    );
}
fn assert_quarantine_recovery(f: &Fixture, pid: libc::pid_t, scratch: &Path) {
    assert!(f.fence.ensure_healthy().is_err());
    assert!(f.fence.shutdown_ready().is_err());
    assert_eq!(f.fence.quarantined(), 1);
    assert!(scratch.exists());
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    assert_eq!(
        unsafe {
            libc::waitid(
                libc::P_PID,
                pid as _,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        },
        0
    );
    assert_eq!(
        unsafe { info.si_pid() },
        pid,
        "original leader must still be pinned and unreaped"
    );
    assert!(StdioTransport::spawn(f.plan(), Cancel::default(), f.fence.clone()).is_err());
    // Fault was synthetic refusal to certify group death, not a new process
    // operation. Verify exact original group before reap, then remain poisoned.
    f.fence.allow_group_proof_for_test();
    f.fence.verify_quarantine().unwrap();
    assert_eq!(f.fence.quarantined(), 0);
    assert!(!scratch.exists());
    assert!(f.fence.ensure_healthy().is_err());
    f.fence.shutdown_ready().unwrap();
    assert_eq!(
        unsafe {
            libc::waitid(
                libc::P_PID,
                pid as _,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        },
        -1
    );
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ECHILD)
    );
}
#[test]
#[ignore = "sticky owner cleanup poison; run separate test process"]
fn cleanup_uncertainty_propagates_on_initialize_invoke_and_drop() {
    let f = Fixture::new("wrong-id");
    let mut t = f.transport(Duration::from_secs(5));
    let pid = t.process_id();
    let scratch = t.scratch_path().to_owned();
    assert!(f.fence.shutdown_ready().is_err());
    t.deny_group_proof_for_test();
    let error = Session::initialize(t)
        .err()
        .expect("invalid response and uncertain cleanup");
    assert!(matches!(error, crate::error::Error::State(_)));
    assert_quarantine_recovery(&f, pid, &scratch);
    let f = Fixture::new("lost-call");
    let mut t = f.transport(Duration::from_secs(5));
    let pid = t.process_id();
    let scratch = t.scratch_path().to_owned();
    t.deny_group_proof_for_test();
    let mut s = Session::initialize(t).unwrap();
    s.discover().unwrap();
    let a = s.reserve_fixture_call("fixture", args()).unwrap();
    let b = s.reserve_fixture_call("fixture", args()).unwrap();
    let error = s.invoke_reserved(a).err().unwrap();
    assert!(matches!(error, crate::error::Error::State(_)));
    assert!(s.invoke_reserved(b).is_err());
    drop(s);
    assert_quarantine_recovery(&f, pid, &scratch);
    let f = Fixture::new("normal");
    let mut t = f.transport(Duration::from_secs(5));
    let pid = t.process_id();
    let scratch = t.scratch_path().to_owned();
    t.deny_group_proof_for_test();
    let s = Session::initialize(t).unwrap();
    drop(s);
    assert_quarantine_recovery(&f, pid, &scratch);
}

#[test]
#[ignore = "process-wide lost fence poison; run separate test process"]
fn orphaned_fence_drop_retains_group_and_never_admits_replacement() {
    let f = Fixture::new("normal");
    let owner = McpOwnerFence::new();
    let mut t = StdioTransport::spawn_test(
        f.plan(),
        Cancel::default(),
        owner.clone(),
        Duration::from_secs(5),
    )
    .unwrap();
    let pid = t.process_id();
    let scratch = t.scratch_path().to_owned();
    t.deny_group_proof_for_test();
    let s = Session::initialize(t).unwrap();
    drop(s);
    assert_eq!(owner.quarantined(), 1);
    drop(owner);
    assert!(f.fence.ensure_healthy().is_err());
    assert!(f.fence.shutdown_ready().is_err());
    assert!(scratch.exists());
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    assert_eq!(
        unsafe {
            libc::waitid(
                libc::P_PID,
                pid as _,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        },
        0
    );
    assert_eq!(unsafe { info.si_pid() }, pid);
    assert!(StdioTransport::spawn(f.plan(), Cancel::default(), f.fence.clone()).is_err());
    McpOwnerFence::allow_orphaned_proof_for_test();
    McpOwnerFence::verify_orphaned_quarantine().unwrap();
    assert!(!scratch.exists());
    assert_eq!(
        unsafe {
            libc::waitid(
                libc::P_PID,
                pid as _,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        },
        -1
    );
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ECHILD)
    );
    f.fence.shutdown_ready().unwrap();
    assert!(f.fence.ensure_healthy().is_err());
}

#[test]
fn existing_sandbox_group_escape_capability_is_measured_without_orphan() {
    let f = Fixture::new("escape-probe");
    let mut s = Session::initialize(f.transport(Duration::from_secs(5))).unwrap();
    s.discover().unwrap();
    let permit = s.reserve_fixture_call("fixture", Json::empty()).unwrap();
    let r = s.invoke_reserved(permit).unwrap();
    let v = r.get("structuredContent").unwrap();
    let group = v.get("setpgid").unwrap();
    let session = v.get("setsid").unwrap();
    assert!(matches!(group, Json::Bool(_)));
    assert!(matches!(session, Json::Bool(_)));
    // This is a fixed synthetic measurement, not a bypass, and both child
    // probes have exited and been waited by their synthetic parent.
    eprintln!(
        "unchanged sandbox synthetic process-group capability: setpgid={} setsid={}",
        group == &Json::Bool(true),
        session == &Json::Bool(true)
    );
    s.close().unwrap();
}

#[test]
#[ignore = "real shared 25-second MCP deadline; only fixed local fixture"]
fn real_shared_deadline() {
    let f = Fixture::new("hang");
    let start = Instant::now();
    let transport = StdioTransport::spawn(f.plan(), Cancel::default(), f.fence.clone()).unwrap();
    assert!(Session::initialize(transport).is_err());
    assert!(start.elapsed() >= Duration::from_secs(25));
    assert!(start.elapsed() < Duration::from_secs(29));
}

#[path = "containment.rs"]
mod containment;
