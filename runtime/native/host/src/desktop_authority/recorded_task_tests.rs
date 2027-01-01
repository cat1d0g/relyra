use super::super::BrowserHeaders;
use super::*;
use std::{
    ffi::OsString,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
};

const TASK: &str = "00000000000000000000000000000001";
const OTHER: &str = "00000000000000000000000000000002";
const SOURCE: &str = "lyra-qemu-a";
const TARGET: &str = "lyra-qemu-b";
const PROJECT: &str = "aabbccddeeff1234";
const CHECKOUT: &str = "aabbccddeeff5678";
fn route() -> RecordedSelection<'static> {
    RecordedSelection {
        task: TASK,
        source: SOURCE,
        parent: "parent",
        project: PROJECT,
        target: TARGET,
        checkout: CHECKOUT,
        chat_route: Some(("source-server", "target-server", "child")),
    }
}
fn dir(path: &Path) {
    fs::DirBuilder::new().mode(0o700).create(path).unwrap()
}
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let mut r = [0; 12];
        getrandom::getrandom(&mut r).unwrap();
        let p = std::env::temp_dir().join(format!("lyra-fixture-recorded-task-{}", crate::hex(&r)));
        dir(&p);
        Self(fs::canonicalize(p).unwrap())
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
#[derive(Debug, PartialEq, Eq)]
struct Shape {
    name: OsString,
    dev: u64,
    ino: u64,
    mode: u32,
    links: u64,
    mtime: (i64, i64),
    data: Vec<u8>,
}
fn tree(path: &Path) -> Vec<Shape> {
    fn walk(root: &Path, p: &Path, out: &mut Vec<Shape>) {
        let m = fs::symlink_metadata(p).unwrap();
        out.push(Shape {
            name: p.strip_prefix(root).unwrap().as_os_str().to_owned(),
            dev: m.dev(),
            ino: m.ino(),
            mode: m.mode(),
            links: m.nlink(),
            mtime: (m.mtime(), m.mtime_nsec()),
            data: if m.is_file() {
                fs::read(p).unwrap()
            } else {
                vec![]
            },
        });
        if m.is_dir() {
            let mut rows = fs::read_dir(p)
                .unwrap()
                .map(|r| r.unwrap().path())
                .collect::<Vec<_>>();
            rows.sort();
            for child in rows {
                walk(root, &child, out)
            }
        }
    }
    let mut out = vec![];
    walk(path, path, &mut out);
    out
}
struct Fixture {
    gate: LocalGate,
    mounts: Arc<OwnerMounts>,
    jobs: Controller,
    state: Arc<StateRoot>,
    storage: PathBuf,
    _tmp: Temp,
}
impl Fixture {
    fn new() -> Self {
        Self::at(28501)
    }
    fn at(port: u16) -> Self {
        let tmp = Temp::new();
        for n in ["state", "source-code", "home", "project", "checkout"] {
            dir(&tmp.0.join(n));
        }
        let storage = tmp.0.join("state");
        let state =
            StateRoot::open(&storage, &tmp.0.join("source-code"), &tmp.0.join("home")).unwrap();
        let mounts = OwnerMounts(Mutex::new([
            Mount {
                vm: SOURCE.into(),
                key: PROJECT.into(),
                generation: 2,
                revision: 1,
                access: Access::ReadOnly,
                path: tmp.0.join("project"),
            },
            Mount {
                vm: TARGET.into(),
                key: CHECKOUT.into(),
                generation: 4,
                revision: 3,
                access: Access::ReadWrite,
                path: tmp.0.join("checkout"),
            },
        ]));
        Self {
            gate: LocalGate::new(port).unwrap(),
            mounts: Arc::new(mounts),
            jobs: Controller::default(),
            state: Arc::new(state),
            storage,
            _tmp: tmp,
        }
    }
    fn permit(&self) -> OwnerPermit {
        permit(&self.gate, b"fixture-browser", b"fixture-owner").unwrap()
    }
    fn reserve(&mut self) {
        self.jobs.execute(&self.state,&serde_json::to_vec(&json!({"kind":"reserve","isolate":true,"overlap":[],"job":{"taskId":TASK,"sourceVm":SOURCE,"sourceAgentId":"parent","targetVm":TARGET,"projectKey":PROJECT,"targetProjectKey":CHECKOUT,"status":"starting","mode":"read-write","created_at":1}})).unwrap()).unwrap();
    }
    fn created(&mut self, state: &str) {
        self.reserve();
        self.jobs.execute(&self.state,&serde_json::to_vec(&json!({"kind":"created","task":TASK,"receipt":{"sourceServerId":"source-server","targetServerId":"target-server","childId":"child","status":state}})).unwrap()).unwrap();
    }
    fn view<'a>(&self, selected: RecordedSelection<'a>) -> Read<BoundView<'a>> {
        BoundView::admit(&self.gate, &self.permit(), &self.mounts, selected)
    }
    fn journal(&self) -> PathBuf {
        self.storage.join(crate::dispatch_jobs::PATH)
    }
}
fn permit(g: &LocalGate, browser: &[u8], owner: &[u8]) -> Option<OwnerPermit> {
    let host = format!("127.0.0.1:{}", g.port());
    let origin = format!("http://{host}");
    g.owner(
        "/api/project",
        &BrowserHeaders {
            host: Some(host.as_bytes()),
            origin: Some(origin.as_bytes()),
            browser: Some(browser),
            owner: Some(owner),
        },
        b"fixture-browser",
        b"fixture-owner",
    )
}
fn request(id: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({"op":"recorded-task-status","taskId":id})).unwrap()
}
fn read(f: &Fixture, v: &BoundView<'_>) -> Read<Value> {
    v.get(Some(f.permit()), &f.jobs, &f.state, &request(TASK))
}
#[test]
fn recorded_task_exact_status_only_and_no_state_change() {
    for s in ["running", "completed", "permission", "failed"] {
        let mut f = Fixture::new();
        f.created(s);
        let before = tree(&f.storage);
        let v = f.view(route()).unwrap();
        for _ in 0..4 {
            assert_eq!(read(&f, &v), Ok(json!({"taskId":TASK,"recordedStatus":s})));
        }
        assert_eq!(tree(&f.storage), before);
    }
}
#[test]
fn recorded_task_never_creates_directory_or_restores_uninitialized_jobs() {
    let mut f = Fixture::new();
    let before = tree(&f.storage);
    {
        let v = f.view(route()).unwrap();
        assert_eq!(read(&f, &v), Err(Denied));
    }
    assert!(!f.storage.join("dispatcher").exists());
    assert_eq!(tree(&f.storage), before);
    f.reserve();
    let v = f
        .view(RecordedSelection {
            chat_route: None,
            ..route()
        })
        .unwrap();
    let starting = tree(&f.storage);
    assert_eq!(
        read(&f, &v),
        Ok(json!({"taskId":TASK,"recordedStatus":"starting"}))
    );
    for _ in 0..3 {
        assert_eq!(
            v.get(
                Some(f.permit()),
                &Controller::default(),
                &f.state,
                &request(TASK)
            ),
            Err(Denied)
        );
    }
    assert_eq!(tree(&f.storage), starting);
    fs::rename(
        f.storage.join("dispatcher"),
        f.storage.join("prior-fixture-dispatcher"),
    )
    .unwrap();
    let removed = tree(&f.storage);
    assert_eq!(read(&f, &v), Err(Denied));
    assert_eq!(tree(&f.storage), removed);
    assert!(!f.storage.join("dispatcher").exists());
}
#[test]
fn recorded_task_owner_request_is_exact_no_scope_or_existence_oracle() {
    let mut f = Fixture::new();
    f.created("running");
    let before = tree(&f.storage);
    let v = f.view(route()).unwrap();
    assert!(permit(&f.gate, b"bad", b"fixture-owner").is_none());
    assert!(permit(&f.gate, b"fixture-browser", b"bad").is_none());
    let other_gate = LocalGate::new(f.gate.port()).unwrap();
    assert!(BoundView::admit(&other_gate, &f.permit(), &f.mounts, route()).is_err());
    assert_eq!(
        v.get(
            permit(&other_gate, b"fixture-browser", b"fixture-owner"),
            &f.jobs,
            &f.state,
            &request(TASK)
        ),
        Err(Denied)
    );
    assert_eq!(v.get(None, &f.jobs, &f.state, &request(TASK)), Err(Denied));
    for raw in [
        request(OTHER),
        request("../jobs.json"),
        request(&"a".repeat(513)),
        format!(r#"{{"op":"recorded-task-status","taskId":"{TASK}","taskId":"{TASK}"}}"#)
            .into_bytes(),
        format!(r#"{{"op":"recorded-task-status","taskId":"{TASK}","parent":"parent"}}"#)
            .into_bytes(),
        br#"{"op":"overview"}"#.to_vec(),
        br#"{"op":"resume"}"#.to_vec(),
        br#"{"op":"read-result","taskId":null}"#.to_vec(),
    ] {
        assert_eq!(
            v.get(Some(f.permit()), &f.jobs, &f.state, &raw),
            Err(Denied)
        );
    }
    for wrong in [
        RecordedSelection {
            parent: "other",
            ..route()
        },
        RecordedSelection {
            source: "lyra-qemu-c",
            ..route()
        },
        RecordedSelection {
            target: "lyra-qemu-c",
            ..route()
        },
        RecordedSelection {
            project: CHECKOUT,
            ..route()
        },
        RecordedSelection {
            checkout: PROJECT,
            ..route()
        },
        RecordedSelection {
            chat_route: None,
            ..route()
        },
        RecordedSelection {
            chat_route: Some(("other", "target-server", "child")),
            ..route()
        },
        RecordedSelection {
            chat_route: Some(("source-server", "other", "child")),
            ..route()
        },
        RecordedSelection {
            chat_route: Some(("source-server", "target-server", "other")),
            ..route()
        },
    ] {
        assert_eq!(f.view(wrong).and_then(|v| read(&f, &v)), Err(Denied));
    }
    let other = f
        .view(RecordedSelection {
            task: OTHER,
            ..route()
        })
        .unwrap();
    assert_eq!(
        other.get(Some(f.permit()), &f.jobs, &f.state, &request(OTHER)),
        Err(Denied)
    );
    assert_eq!(tree(&f.storage), before);
}
#[test]
fn recorded_task_busy_stale_or_replaced_journal_is_never_repaired() {
    let mut f = Fixture::new();
    f.created("running");
    let v = f.view(route()).unwrap();
    {
        let held = f.state.dispatch_lock().unwrap();
        let before = tree(&f.storage);
        assert_eq!(read(&f, &v), Err(Denied));
        assert_eq!(tree(&f.storage), before);
        drop(held);
    }
    assert!(read(&f, &v).is_ok());
    let p = f.journal();
    let bytes = fs::read(&p).unwrap();
    let mut changed = bytes.clone();
    changed.push(b' ');
    fs::write(&p, &changed).unwrap();
    let before = tree(&f.storage);
    assert_eq!(read(&f, &v), Err(Denied));
    assert_eq!(tree(&f.storage), before);
    fs::write(&p, &bytes).unwrap();
    let backup = p.with_file_name("previous-synthetic.json");
    fs::rename(&p, &backup).unwrap();
    fs::copy(&backup, &p).unwrap();
    assert_eq!(fs::read(&p).unwrap(), bytes);
    let before = tree(&f.storage);
    assert_eq!(read(&f, &v), Err(Denied));
    assert_eq!(tree(&f.storage), before);
    fs::remove_file(&p).unwrap();
    let before = tree(&f.storage);
    assert_eq!(read(&f, &v), Err(Denied));
    assert_eq!(tree(&f.storage), before);
    assert!(!p.exists());
}
#[test]
fn recorded_task_revoked_or_drifted_source_target_never_disclose_status() {
    let mut f = Fixture::new();
    f.created("running");
    let before = tree(&f.storage);
    let v = f.view(route()).unwrap();
    for i in [0usize, 1] {
        let original = f.mounts.0.lock().unwrap()[i].clone();
        for n in 0..3 {
            {
                let mut m = f.mounts.0.lock().unwrap();
                match n {
                    0 => m[i].access = Access::Disabled,
                    1 => m[i].revision += 1,
                    _ => m[i].generation += 1,
                };
            }
            assert_eq!(read(&f, &v), Err(Denied));
            f.mounts.0.lock().unwrap()[i] = original.clone();
        }
    }
    let path = f.mounts.0.lock().unwrap()[1].path.clone();
    let old = path.with_file_name("old-synthetic-checkout");
    fs::rename(&path, &old).unwrap();
    dir(&path);
    assert_eq!(read(&f, &v), Err(Denied));
    fs::remove_dir(&path).unwrap();
    std::os::unix::fs::symlink(&old, &path).unwrap();
    assert_eq!(read(&f, &v), Err(Denied));
    assert_eq!(tree(&f.storage), before);
}

