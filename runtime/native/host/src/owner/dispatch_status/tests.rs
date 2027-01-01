use super::*;
use crate::desktop_authority::recorded_task::Access;
use std::{
    fs,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

const TASK: &str = "acacacacacacacacacacacacacacacac";
const ID: &str = "c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0";
const A: &str = "lyra-qemu-a";
const B: &str = "lyra-qemu-b";
const K: &str = "aabbccddeeff1234";
const WT: &str = "aabbccddeeff5678";
const LOG: &str = "1111222233334444";
const PARENT: &str = "fixture-parent";
const CHILD: &str = "fixture-child";
const SRC: &str = "source-server";
const DST: &str = "target-server";
const PROJECT: &str = "/home/ubuntu/projects/project";
const CHILD_DIR: &str = "/home/ubuntu/projects/checkout";
fn mk(p: &Path) {
    fs::DirBuilder::new().mode(0o700).create(p).unwrap();
}
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let mut b = [0; 12];
        getrandom::getrandom(&mut b).unwrap();
        let p = std::env::temp_dir().join(format!(
            "lyra-test-native-explicit-status-{}",
            crate::hex(&b)
        ));
        mk(&p);
        let p = fs::canonicalize(p).unwrap();
        for name in ["state", "home", "source", "logical", "project", "checkout"] {
            mk(&p.join(name));
        }
        Self(p)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
struct Lab {
    owner: LiveOwner<'static>,
    dir: Temp,
}
fn mount(vm: &str, key: &str, path: PathBuf, gen: u64) -> Mount {
    Mount {
        vm: vm.to_string(),
        key: key.to_string(),
        path,
        generation: gen,
        revision: 7,
        access: Access::ReadOnly,
    }
}
impl Lab {
    // None: cold; Some(None): reserved without a confirmed child; Some(Some):
    // synthetic confirmed child. Setup is the only creator of jobs or ledgers.
    fn new(state: Option<Option<&str>>, isolate: bool) -> Self {
        let dir = Temp::new();
        let root = Arc::new(
            StateRoot::open(
                &dir.0.join("state"),
                &dir.0.join("source"),
                &dir.0.join("home"),
            )
            .unwrap(),
        );
        let mut jobs = Controller::default();
        let checkout = if isolate { WT } else { K };
        let mut selection = RecordedSelection {
            task: TASK,
            source: A,
            target: B,
            parent: PARENT,
            project: K,
            checkout,
            chat_route: None,
        };
        if let Some(route) = state {
            let mut j = json!({"taskId":TASK,"sourceVm":A,"targetVm":B,"sourceAgentId":PARENT,"projectKey":K,"mode":"read-write","status":"starting","created_at":1});
            if isolate {
                j["targetProjectKey"] = json!(checkout);
            }
            jobs.execute(
                &root,
                &serde_json::to_vec(
                    &json!({"kind":"reserve","job":j,"overlap":[],"isolate":isolate}),
                )
                .unwrap(),
            )
            .unwrap();
            if let Some(s) = route {
                selection.chat_route = Some((SRC, DST, CHILD));
                jobs.execute(&root,&serde_json::to_vec(&json!({"kind":"created","task":TASK,"receipt":{"sourceServerId":SRC,"targetServerId":DST,"childId":CHILD,"status":s}})).unwrap()).unwrap();
            }
        }
        let source = Side {
            checkout: mount(A, K, dir.0.join("project"), 10),
            logical: mount(A, LOG, dir.0.join("logical"), 10),
            guest: PROJECT.into(),
            logical_key: LOG.into(),
        };
        let target = Side {
            checkout: mount(
                B,
                checkout,
                dir.0.join(if isolate { "checkout" } else { "project" }),
                15,
            ),
            logical: mount(B, LOG, dir.0.join("logical"), 15),
            guest: (if isolate { CHILD_DIR } else { PROJECT }).into(),
            logical_key: LOG.into(),
        };
        let facts = Facts {
            source,
            target,
            active: true,
            source_server: SRC.into(),
            target_server: DST.into(),
        };
        Self {
            owner: LiveOwner {
                domain: Arc::new(()),
                state: root,
                selection,
                facts: Mutex::new(facts),
                jobs: Mutex::new(jobs),
            },
            dir,
        }
    }
    fn caller(&self) -> Caller {
        Caller {
            domain: Arc::clone(&self.owner.domain),
            vm: A.into(),
            server: SRC.into(),
            parent: PARENT.into(),
            project: K.into(),
            generation: 10,
        }
    }
    fn file(&self) -> PathBuf {
        self.dir.0.join("state").join(crate::dispatch_jobs::PATH)
    }
    fn journal(&self) -> Vec<u8> {
        fs::read(self.file()).unwrap()
    }
    fn row(&self) -> Value {
        serde_json::from_slice::<Value>(&self.journal()).unwrap()["jobs"][TASK].clone()
    }
    fn known(&self) -> Vec<u8> {
        serde_json::to_vec(
            &json!({"id":ID,"kind":"dispatch-status","project":K,"parent":PARENT,"task":TASK}),
        )
        .unwrap()
    }
    fn read(&self, op: impl FnOnce(&Value) -> Read<Vec<u8>>) -> Read<Value> {
        self.owner.status(&self.caller(), &self.known(), op)
    }
}
fn result(status: &str, summary: Option<&str>) -> Vec<u8> {
    let mut r = json!({"ok":true,"sourceServerId":SRC,"targetServerId":DST,"childId":CHILD,"status":status});
    if let Some(s) = summary {
        r["summary"] = json!(s);
    }
    serde_json::to_vec(&r).unwrap()
}
#[test]
fn explicit_job_status_cold_or_no_child_does_not_observe_or_create() {
    let cold = Lab::new(None, true);
    assert_eq!(cold.read(|_| panic!("unadmitted peer")), Err(Denied));
    assert!(!cold.dir.0.join("state/dispatcher").exists());
    let pending = Lab::new(Some(None), false);
    let raw = pending.journal();
    assert_eq!(
        pending.read(|_| panic!("no child")),
        Ok(json!({"taskId":TASK,"status":"starting"}))
    );
    assert_eq!(raw, pending.journal());
}
#[test]
fn explicit_job_status_checked_worktree_reply_marks_real_kernel_ack_only_and_never_stores_report() {
    for isolate in [false, true] {
        let f = Lab::new(Some(Some("running")), isolate);
        let calls = AtomicUsize::new(0);
        let s = "bounded untrusted fixture result 🐾\nonly";
        let out=f.read(|q|{calls.fetch_add(1,Ordering::Relaxed);assert!(f.owner.facts.try_lock().is_ok()&&f.owner.jobs.try_lock().is_ok());
        let mut want=json!({"op":"status","taskId":TASK,"sourceVm":A,"targetVm":B,"sourceAgentId":PARENT,"projectKey":K,"projectPath":PROJECT,"sourceServerId":SRC,"targetServerId":DST,"childId":CHILD});
        if isolate{want["targetProjectKey"]=json!(WT);want["targetProjectPath"]=json!(CHILD_DIR);}
        assert_eq!(*q,want);Ok(result("idle",Some(s)))});
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        assert_eq!(out, Ok(json!({"taskId":TASK,"status":"idle","summary":s})));
        let row = f.row();
        assert_eq!(row["result_read"], true);
        assert_eq!(row["status"], "idle");
        assert!(row.get("summary").is_none() && row.get("notify_attempted").is_none());
        assert!(!String::from_utf8(f.journal())
            .unwrap()
            .contains("bounded untrusted fixture"));
    }
    let f = Lab::new(Some(Some("running")), true);
    assert_eq!(
        f.read(|_| Ok(result("permission", None))),
        Ok(json!({"taskId":TASK,"status":"permission"}))
    );
    assert!(f.row().get("result_read").is_none());
}
#[test]
fn explicit_job_status_spoofed_authority_or_route_never_reaches_peer() {
    let f = Lab::new(Some(Some("running")), true);
    let before = f.journal();
    for n in 0..6 {
        let mut c = f.caller();
        match n {
            0 => c.domain = Arc::new(()),
            1 => c.vm = B.into(),
            2 => c.parent = "unrelated".into(),
            3 => c.project = WT.into(),
            4 => c.server = DST.into(),
            _ => c.generation += 1,
        }
        assert_eq!(
            f.owner
                .status(&c, &f.known(), |_| panic!("wrong authority")),
            Err(Denied)
        );
    }
    for (k, v) in [
        ("kind", "dispatch-cancel"),
        ("parent", "other"),
        ("task", ID),
        ("id", "bad"),
        ("target", B),
        ("summary", "not allowed"),
        ("project", WT),
    ] {
        let mut req: Value = serde_json::from_slice(&f.known()).unwrap();
        req[k] = json!(v);
        assert_eq!(
            f.owner
                .status(&f.caller(), &serde_json::to_vec(&req).unwrap(), |_| panic!(
                    "wrong intent"
                )),
            Err(Denied)
        );
    }
    assert_eq!(before, f.journal());
}
#[test]
fn explicit_job_status_malformed_or_wrong_peer_receipt_has_no_effect() {
    let f = Lab::new(Some(Some("running")), true);
    let before = f.journal();
    let mut bad = vec![
        b"{}".to_vec(),
        vec![b' '; 24577],
        result("idle", None),
        result("running", Some("ignored?")),
        result("idle", Some("invalid\rcontrol")),
        result("idle", Some(&"😀".repeat(1501))),
        result("unrecognized", None),
    ];
    for (k, v) in [
        ("sourceServerId", json!(DST)),
        ("targetServerId", json!(SRC)),
        ("childId", json!(PARENT)),
        ("summary", Value::Null),
        ("messages", json!([])),
        ("ok", json!(false)),
    ] {
        let mut r: Value = serde_json::from_slice(&result("running", None)).unwrap();
        r[k] = v;
        bad.push(serde_json::to_vec(&r).unwrap());
    }
    bad.push(
        String::from_utf8(result("running", None))
            .unwrap()
            .replacen('{', "{\"ok\":true,", 1)
            .into_bytes(),
    );
    for raw in bad {
        assert_eq!(f.read(|_| Ok(raw)), Err(Denied));
        assert_eq!(f.journal(), before);
    }
    assert_eq!(f.read(|_| Err(Denied)), Err(Denied));
    assert_eq!(f.journal(), before);
}
#[test]
fn explicit_job_status_scope_drift_after_observation_drops_report_without_acking() {
    for n in 0..9 {
        let f = Lab::new(Some(Some("running")), true);
        let before = f.journal();
        assert_eq!(
            f.read(|_| {
                let mut facts = f.owner.facts.try_lock().unwrap();
                match n {
                    0 => facts.active = false,
                    1 => facts.source.checkout.generation += 1,
                    2 => facts.target.logical.revision += 1,
                    3 => facts.source.checkout.access = Access::Disabled,
                    4 => facts.target.checkout.access = Access::Disabled,
                    5 => facts.target.guest = "/home/ubuntu/projects/other".into(),
                    6 => facts.target_server = "new-server".into(),
                    7 => facts.target.logical_key = WT.into(),
                    _ => {
                        let p = facts.target.checkout.path.clone();
                        fs::rename(&p, p.with_file_name("old-checkout")).unwrap();
                        mk(&p);
                    }
                }
                Ok(result("idle", Some("do not deliver")))
            }),
            Err(Denied)
        );
        assert_eq!(before, f.journal());
    }
}
#[test]
fn explicit_job_status_monotonic_terminal_and_external_file_fences() {
    let f = Lab::new(Some(Some("running")), true);
    let final_shape = Mutex::new(Vec::new());
    let out=f.read(|_|{
    let mut jobs=f.owner.jobs.try_lock().unwrap();let row=jobs.prepared_live_row(&f.owner.state,&f.owner.selection).unwrap();
    // Simulate an already accepted independent lifecycle receipt, not a cancel
    // action or SDK call. The user's in-flight observation has become stale.
    jobs.execute(&f.owner.state,&serde_json::to_vec(&json!({"kind":"observe","task":TASK,"route":row,"state":"archived","explicitRead":false,"hasSummary":false,"monitor":false})).unwrap()).unwrap();
    *final_shape.lock().unwrap()=f.journal();Ok(result("idle",Some("stale report")))
 });
    assert_eq!(out, Ok(json!({"taskId":TASK,"status":"archived"})));
    assert_eq!(*final_shape.lock().unwrap(), f.journal());
    assert!(f.row().get("result_read").is_none());
    let f = Lab::new(Some(Some("completed")), false);
    let before = f.journal();
    assert_eq!(
        f.read(|_| Ok(result("running", None))),
        Ok(json!({"taskId":TASK,"status":"completed"}))
    );
    assert_eq!(before, f.journal());
    let f = Lab::new(Some(Some("running")), true);
    let before = f.journal();
    assert_eq!(
        f.read(|_| {
            let p = f.file();
            let old = p.with_file_name("original-fixture");
            fs::rename(&p, &old).unwrap();
            fs::copy(&old, &p).unwrap();
            Ok(result("idle", Some("stale report")))
        }),
        Err(Denied)
    );
    assert_eq!(f.journal(), before);
    let f = Lab::new(Some(Some("running")), true);
    let p = f.dir.0.join("state/dispatcher");
    let old = p.with_file_name("original-fixture-dispatcher");
    assert_eq!(
        f.read(|_| {
            fs::rename(&p, &old).unwrap();
            Ok(result("idle", Some("stale report")))
        }),
        Err(Denied)
    );
    assert!(!p.exists());
}

#[path = "test_process.rs"]
mod test_process;
fn fixed_status_observer(scenario: &str, q: &Value) -> Read<Vec<u8>> {
    use std::{
        io::Write as _,
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    let path = PathBuf::from(
        std::env::var_os("LYRA_EXPLICIT_STATUS_NODE").expect("fixed fixture node required"),
    )
    .canonicalize()
    .unwrap();
    let dir = PathBuf::from(
        std::env::var_os("LYRA_EXPLICIT_STATUS_FIXTURE").expect("fixed fixture directory required"),
    )
    .canonicalize()
    .unwrap();
    assert!(
        path.is_absolute()
            && path.is_file()
            && dir.is_absolute()
            && dir.join("status-proof.mjs").is_file()
            && dir.join("dispatch.mjs").is_file()
    );
    {
        let spawned = Command::new(&path)
            .env_clear()
            .env("HOME", &dir)
            .current_dir(&dir)
            .arg("--permission")
            .arg(format!("--allow-fs-read={}", dir.display()))
            .arg("--no-warnings")
            .arg(dir.join("status-proof.mjs"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| Denied)?;
        let mut child = test_process::Lease::new(spawned);
        let mut input = child.process.stdin.take().ok_or(Denied)?;
        let written = input.write_all(
            &serde_json::to_vec(&json!({"scenario":scenario,"query":q})).map_err(|_| Denied)?,
        );
        drop(input);
        let end = Instant::now() + Duration::from_secs(5);
        let reader = test_process::output(
            child.process.stdout.take().ok_or(Denied)?,
            24576,
            end + Duration::from_secs(1),
        );
        let success = child.until(end)?.success();
        let raw = reader
            .recv_timeout(Duration::from_secs(1))
            .map_err(|_| Denied)??;
        if !success || written.is_err() || raw.is_empty() || raw.len() > 24576 {
            return Err(Denied);
        }
        Ok(raw)
    }
}
#[test]
#[ignore = "explicit offline fixed Node25 peer with the unchanged first-party adapter; no daemon, account, VM or model"]
fn explicit_job_status_original_sdk_adapter_against_fixed_child_ownership_peer() {
    for scenario in [
        "wrong-parent",
        "wrong-parent-server",
        "wrong-project",
        "wrong-task",
        "wrong-child",
        "wrong-cwd",
        "wrong-final",
        "wrong-host",
        "wrong-remote",
        "good",
        "permission",
        "empty-final",
        "unicode",
    ] {
        let f = Lab::new(Some(Some("running")), true);
        let before = f.journal();
        let r = f.read(|q| {
            Ok(fixed_status_observer(scenario, q).expect(
                "fixed SDK peer must exit normally and verify the exact adapter proof/code",
            ))
        });
        match scenario {
            "good" => {
                assert_eq!(
                    r,
                    Ok(
                        json!({"taskId":TASK,"status":"idle","summary":"fixture terminal report repeated"})
                    )
                );
                assert_eq!(f.row()["result_read"], true);
                assert!(!String::from_utf8(f.journal())
                    .unwrap()
                    .contains("fixture terminal report"));
            }
            "unicode" => {
                let v = r.unwrap();
                assert_eq!(v["status"], "idle");
                assert_eq!(v["summary"].as_str().unwrap().encode_utf16().count(), 3000);
                assert!(!String::from_utf8(f.journal()).unwrap().contains('😀'));
            }
            "permission" | "empty-final" => {
                assert_eq!(
                    r,
                    Ok(
                        json!({"taskId":TASK,"status":if scenario=="permission"{"permission"}else{"unknown"}})
                    )
                );
                assert!(f.row().get("result_read").is_none());
            }
            _ => {
                assert_eq!(r, Err(Denied));
                assert_eq!(f.journal(), before);
            }
        }
    }
}

#[test]
#[ignore = "explicit native guest MCP/Bridge socketpair roundtrip; synthetic offline adapter only"]
fn explicit_job_status_real_guest_wait_task_and_owner_bridge() {
    use lyra_runtime_core::{Bridge, OwnerBridgeRead, BRIDGE_REQUEST_BYTES};
    use std::{
        os::fd::OwnedFd,
        os::unix::net::UnixStream,
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    let exe = PathBuf::from(
        std::env::var_os("LYRA_EXPLICIT_STATUS_GUEST_TEST").expect("fixed guest test build"),
    )
    .canonicalize()
    .unwrap();
    assert!(exe.is_absolute() && exe.is_file());
    for case in [
        "allow",
        "poll",
        "permission",
        "unowned",
        "drift",
        "wrong-parent",
        "worker",
    ] {
        let f = Lab::new(Some(Some("running")), true);
        let before = f.journal();
        let home = f.dir.0.join("home");
        mk(&home.join("projects"));
        mk(&home.join("projects/fixture"));
        fs::write(home.join("synthetic-wait-marker"), b"one inert fixture").unwrap();
        fs::write(
            home.join("project-map.json"),
            serde_json::to_vec(&json!({"fixture":K})).unwrap(),
        )
        .unwrap();
        let (a, b) = UnixStream::pair().unwrap();
        let bridge = Bridge::from_owner_stream(a).unwrap();
        let child = Command::new(&exe)
            .env_clear()
            .env("HOME", &home)
            .env("LYRA_SYNTHETIC_GUEST_CASE", case)
            .current_dir(&home)
            .arg("status_socket_fixture::existing_wait_task_fixed_peer")
            .arg("--exact")
            .arg("--ignored")
            .arg("--test-threads=1")
            .stdin(Stdio::from(fs::File::from(OwnedFd::from(b))))
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut guest = test_process::Lease::new(child);
        let report = test_process::output(
            guest.process.stdout.take().unwrap(),
            16384,
            Instant::now() + Duration::from_secs(28),
        );
        let mut intent_ids = std::collections::BTreeSet::new();
        let mut reads = 0;
        let mut observers = 0;
        let end = Instant::now() + Duration::from_secs(22);
        loop {
            assert!(Instant::now() < end, "fixed guest deadline");
            let mut buf = [0; BRIDGE_REQUEST_BYTES];
            match bridge.owner_read(&mut buf) {
                OwnerBridgeRead::Tick => continue,
                OwnerBridgeRead::Closed => break,
                OwnerBridgeRead::Record(n) => {
                    let raw = &buf[..n];
                    let intent = Intent::parse(raw).unwrap();
                    assert!(intent_ids.insert(intent.id));
                    reads += 1;
                    assert!(reads <= if case == "poll" { 2 } else { 1 });
                    assert_eq!(intent.task, TASK);
                    assert_eq!(intent.project, K);
                    assert_eq!(
                        intent.parent,
                        if case == "wrong-parent" {
                            "unrelated-parent"
                        } else {
                            PARENT
                        }
                    );
                    f.owner
                        .answer_wire(&f.caller(), &bridge, raw, |q| {
                            observers += 1;
                            let scenario = match case {
                                "poll" if reads == 1 => "working",
                                "unowned" => "wrong-parent",
                                "permission" => "permission",
                                _ => "good",
                            };
                            let r = fixed_status_observer(scenario, q)
                                .expect("fixed adapter process/checked denial needed");
                            if case == "drift" {
                                f.owner.facts.lock().unwrap().target.checkout.revision += 1;
                            }
                            Ok(r)
                        })
                        .unwrap();
                    if case == "poll" && reads == 1 {
                        assert!(f.row().get("result_read").is_none());
                    }
                }
            }
        }
        let rc = guest
            .until(Instant::now() + Duration::from_secs(5))
            .expect("fixed guest exit");
        let text = String::from_utf8(
            report
                .recv_timeout(Duration::from_secs(1))
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        assert!(
            rc.success() && text.contains("1 passed;") && text.len() <= 16384,
            "fixed guest must verify MCP response; case {case}"
        );
        assert_eq!(
            reads,
            match case {
                "worker" => 0,
                "poll" => 2,
                _ => 1,
            }
        );
        assert_eq!(
            observers,
            match case {
                "worker" | "wrong-parent" => 0,
                "poll" => 2,
                _ => 1,
            }
        );
        if ["allow", "poll"].contains(&case) {
            assert_eq!(f.row()["result_read"], true);
            assert!(!String::from_utf8(f.journal())
                .unwrap()
                .contains("fixture terminal report"));
        } else if case == "permission" {
            assert_eq!(f.row()["status"], "permission");
            assert!(f.row().get("result_read").is_none());
        } else {
            assert_eq!(f.journal(), before);
        }
        assert!(f.row().get("notify_attempted").is_none());
        bridge.owner_close();
    }
}
#[test]
fn explicit_job_status_lost_guest_delivery_does_not_repeat_or_undo_terminal() {
    use lyra_runtime_core::Bridge;
    use std::os::unix::net::UnixStream;
    let f = Lab::new(Some(Some("running")), true);
    let (a, b) = UnixStream::pair().unwrap();
    let bridge = Bridge::from_owner_stream(a).unwrap();
    drop(b);
    let calls = AtomicUsize::new(0);
    assert_eq!(
        f.owner.answer_wire(&f.caller(), &bridge, &f.known(), |_| {
            calls.fetch_add(1, Ordering::Relaxed);
            Ok(result("idle", Some("lost fixture response")))
        }),
        Err(Denied)
    );
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    assert_eq!(f.row()["result_read"], true);
    assert!(!String::from_utf8(f.journal())
        .unwrap()
        .contains("lost fixture response"));
}
