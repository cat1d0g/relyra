use super::*;
use crate::{
    disk_provision,
    owner::{
        management_view::{BootView, FileChannel},
        mount_plan::{
            task_checkout::{Attached, Side},
            LaunchMountPlan, MountCatalog,
        },
        vm_pool::OwnerVmStatus,
        vm_store::{shares_bytes, VmStore},
    },
    projects::Index,
    worktrees,
};
use sha2::{Digest, Sha256};
use std::{
    fs,
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    },
    path::{Path, PathBuf},
};
const A: &str = "lyra-qemu-a";
const B: &str = "lyra-qemu-b";
const TASK: &str = "abababababababababababababababab";
const PARENT: &str = "fixture-parent";
const CHILD: &str = "fixture-child";
const SRC: &str = "fixture-server-a";
const DST: &str = "fixture-server-b";
fn mkdir(p: &Path) {
    fs::DirBuilder::new().mode(0o700).create(p).unwrap();
}
fn write(p: &Path, v: &[u8]) {
    fs::write(p, v).unwrap();
    fs::set_permissions(p, fs::Permissions::from_mode(0o600)).unwrap();
}
fn checkout(store: &VmStore, logical: &str, c: &str, vm: &str) -> (String, PathBuf) {
    let name = format!("lyra-wt-{c}-feature");
    let path = store.state.path().join("worktrees").join(&name);
    mkdir(&path);
    let m = fs::symlink_metadata(&path).unwrap();
    let row = json!({"project":logical,"source":logical,"name":name,"commit":"a".repeat(40),"identity":[m.dev(),m.ino()],"vms":[vm]});
    worktrees::update(
        &store.state,
        c,
        vm,
        &serde_json::to_vec(&row).unwrap(),
        true,
    )
    .unwrap();
    (
        crate::hex(&Sha256::digest(path.as_os_str().as_bytes())[..8]),
        path,
    )
}
fn commit(store: &VmStore, vm: &str, roots: &[(&str, &str)], initial: bool) {
    let vm_dir = store.state.path().join("vms").join(vm);
    if initial {
        mkdir(&vm_dir);
        // Private placeholders intentionally have no runnable disk geometry.
        // VmStore's normal metadata checks and mount transaction are real.
        for n in ["base.qcow2", "overlay.qcow2"] {
            write(&vm_dir.join(n), b"fixture");
        }
        write(
            &vm_dir.join("image.json"),
            &serde_json::to_vec(
                &json!({"verified_sha256":disk_provision::release().unwrap().1,"disk_gib":6}),
            )
            .unwrap(),
        );
    }
    let req=Value::Array(roots.iter().map(|(k,m)|json!({"key":k,"mode":m,"filters":{"gitignore":false,"lyraignore":true,"private":true}})).collect());
    let shares = store.approve_shares(&req).unwrap();
    let stage_name = if initial {
        "mount-update-task-initial"
    } else {
        "mount-update-task-replace"
    };
    let stage = vm_dir.join(stage_name);
    mkdir(&stage);
    let seed = stage.join("seed-data");
    mkdir(&seed);
    write(&stage.join("shares.json"), &shares_bytes(&shares));
    write(&stage.join("seed.iso"), b"fixture-only");
    for n in ["meta-data", "user-data", "network-config"] {
        write(&seed.join(n), b"fixture");
    }
    write(
        &seed.join("lyra-shares.json"),
        &serde_json::to_vec(&shares.iter().map(|s| s.guest()).collect::<Vec<_>>()).unwrap(),
    );
    let rev = if initial {
        None
    } else {
        store.state.mount_check(vm, true).unwrap()
    };
    store
        .state
        .mount_commit(vm, stage_name, initial, rev.as_deref())
        .unwrap();
}
struct Active {
    plan: LaunchMountPlan,
    catalog: MountCatalog,
    boot: BootView,
    status: OwnerVmStatus,
    files: FileChannel,
    lost: bool,
    console_open: bool,
}
impl Active {
    fn new(store: &VmStore, vm: &str) -> Self {
        let rec = store.load(vm).unwrap();
        assert!(rec.geometry.is_none());
        let plan = LaunchMountPlan::capture(store, &rec, store.home()).unwrap();
        let catalog = plan.catalog().clone();
        let boot = BootView {
            ready: true,
            share_keys: catalog.share_keys().unwrap(),
            ..Default::default()
        };
        Self {
            plan,
            catalog,
            boot,
            status: OwnerVmStatus::Active("running".into()),
            files: FileChannel::Healthy,
            lost: false,
            console_open: true,
        }
    }
    fn observe(&self, store: &VmStore, vm: &str, project: &str) -> Read<Side> {
        Side::observe(
            store,
            Attached {
                plan: &self.plan,
                catalog: &self.catalog,
                status: &self.status,
                boot: &self.boot,
                files: self.files,
                lost: self.lost,
                console_open: self.console_open,
            },
            vm,
            project,
        )
        .map_err(|_| Denied)
    }
}
struct Registry {
    store: VmStore,
    a: Active,
    b: Active,
}
impl CurrentMounts for Registry {
    fn pair(&mut self, s: &RecordedSelection<'_>) -> Read<Pair> {
        let row = |vm: &str| match vm {
            A => Ok(&self.a),
            B => Ok(&self.b),
            _ => Err(Denied),
        };
        let a = row(s.source)?.observe(&self.store, s.source, s.project)?;
        let b = row(s.target)?.observe(&self.store, s.target, s.checkout)?;
        Pair::bind(s, a, b).map_err(|_| Denied)
    }
}
struct Fixture {
    root: PathBuf,
    store: VmStore,
    logical: String,
    other: String,
    src: String,
    dst: String,
    foreign: String,
    src_dir: PathBuf,
    dst_dir: PathBuf,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
impl Fixture {
    fn new() -> Self {
        let mut r = [0; 12];
        getrandom::getrandom(&mut r).unwrap();
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("lyra-task-lineage-{}", crate::hex(&r)));
        mkdir(&root);
        for n in [
            "state",
            "source",
            "home",
            "project",
            "other",
            "state/vms",
            "state/worktrees",
        ] {
            mkdir(&root.join(n));
        }
        let home = root.join("home");
        let state =
            Arc::new(StateRoot::open(&root.join("state"), &root.join("source"), &home).unwrap());
        let mut index = Index::load(&state, &home).unwrap();
        let logical = index
            .add(
                &state,
                &home,
                state.path(),
                root.join("project").to_str().unwrap(),
            )
            .unwrap();
        let other = index
            .add(
                &state,
                &home,
                state.path(),
                root.join("other").to_str().unwrap(),
            )
            .unwrap();
        let store = VmStore::new(state, home, vec![root.join("source")], false, false).unwrap();
        let (src, src_dir) = checkout(&store, &logical, &"1".repeat(32), A);
        let (dst, dst_dir) = checkout(&store, &logical, &"2".repeat(32), B);
        let (foreign, _) = checkout(&store, &other, &"3".repeat(32), B);
        commit(
            &store,
            A,
            &[(&logical, "read-write"), (&other, "read-only")],
            true,
        );
        commit(
            &store,
            B,
            &[(&logical, "read-only"), (&other, "read-only")],
            true,
        );
        Self {
            root,
            store,
            logical,
            other,
            src,
            dst,
            foreign,
            src_dir,
            dst_dir,
        }
    }
    fn owner<'a>(
        &'a self,
        from: &'a str,
        to: &'a str,
        target: &'a str,
        init: bool,
    ) -> (LiveOwner<'a, MountedFacts<Registry>>, Caller, Vec<u8>) {
        let s = RecordedSelection {
            task: TASK,
            source: A,
            project: from,
            checkout: to,
            target,
            parent: PARENT,
            chat_route: Some((SRC, if target == A { SRC } else { DST }, CHILD)),
        };
        let srv = s.chat_route.unwrap().1;
        let mut jobs = Controller::default();
        if init {
            let req = json!({"kind":"reserve","job":{"taskId":TASK,"sourceVm":A,"targetVm":target,"sourceAgentId":PARENT,"projectKey":from,"targetProjectKey":to,"mode":"read-write","status":"starting","created_at":1},"overlap":[],"isolate":true});
            jobs.execute(&self.store.state, &serde_json::to_vec(&req).unwrap())
                .unwrap();
            let req = json!({"kind":"created","task":TASK,"receipt":{"sourceServerId":SRC,"targetServerId":srv,"childId":CHILD,"status":"running"}});
            jobs.execute(&self.store.state, &serde_json::to_vec(&req).unwrap())
                .unwrap();
        }
        let domain = Arc::new(());
        let actor = || Caller {
            domain: domain.clone(),
            vm: A.into(),
            server: SRC.into(),
            parent: PARENT.into(),
            project: from.into(),
            generation: 10,
        };
        let registry = Registry {
            store: self.store.clone(),
            a: Active::new(&self.store, A),
            b: Active::new(&self.store, B),
        };
        let facts = MountedFacts {
            source_plan: registry.a.plan.task_session_plan(),
            mounts: registry,
            source: actor(),
            target_server: srv.into(),
            active: true,
        };
        let q=serde_json::to_vec(&json!({"kind":"dispatch-status","id":"4".repeat(32),"task":TASK,"project":from,"parent":PARENT})).unwrap();
        (
            LiveOwner {
                domain: domain.clone(),
                state: self.store.state.clone(),
                selection: s,
                facts: Mutex::new(facts),
                jobs: Mutex::new(jobs),
            },
            actor(),
            q,
        )
    }
    fn journal(&self) -> Vec<u8> {
        self.store
            .state
            .read("dispatcher/jobs.json")
            .unwrap()
            .unwrap()
    }
}
fn done(target: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({"ok":true,"sourceServerId":SRC,"targetServerId":target,"childId":CHILD,"status":"idle","summary":"fixed terminal summary"})).unwrap()
}
#[test]
fn checkout_lineage_real_vm_registry_and_isolated_joins_reach_existing_job_terminal_read() {
    for same in [false, true] {
        let f = Fixture::new();
        let (from, to, target, srv) = if same {
            (&f.logical, &f.src, A, SRC)
        } else {
            (&f.src, &f.dst, B, DST)
        };
        let (owner, c, raw) = f.owner(from, to, target, true);
        let answer = owner
            .status(&c, &raw, |query| {
                let expected_src = if same {
                    f.root.join("project")
                } else {
                    f.src_dir.clone()
                };
                let expected_dst = if same { &f.src_dir } else { &f.dst_dir };
                assert_eq!(
                    query["projectPath"],
                    format!(
                        "/home/ubuntu/projects/{}",
                        expected_src.file_name().unwrap().to_str().unwrap()
                    )
                );
                assert_eq!(
                    query["targetProjectPath"],
                    format!(
                        "/home/ubuntu/projects/{}",
                        expected_dst.file_name().unwrap().to_str().unwrap()
                    )
                );
                assert!(!query.to_string().contains(f.root.to_str().unwrap()));
                Ok(done(srv))
            })
            .unwrap();
        assert_eq!(
            answer,
            json!({"taskId":TASK,"status":"idle","summary":"fixed terminal summary"})
        );
        let j = f.journal();
        assert!(!String::from_utf8_lossy(&j).contains("fixed terminal summary"));
        assert_eq!(
            serde_json::from_slice::<Value>(&j).unwrap()["jobs"][TASK]["result_read"],
            true
        );
    }
}
#[test]
fn checkout_lineage_wrong_logical_unattached_or_unverified_block_before_observer() {
    for case in 0..9 {
        let f = Fixture::new();
        let to = if case == 0 { &f.foreign } else { &f.dst };
        let (owner, c, raw) = f.owner(&f.src, to, B, true);
        {
            let mut h = owner.facts.lock().unwrap();
            let reg = &mut h.mounts;
            match case {
                0 => (),
                1 => reg.b.boot.share_keys.clear(),
                2 => {
                    reg.b.boot.share_keys.remove(f.logical.as_bytes());
                }
                3 => reg.a.lost = true,
                4 => reg.b.files = FileChannel::Closed,
                5 => reg.a.boot.ready = false,
                6 => reg.a.status = OwnerVmStatus::Stopped,
                7 => reg.b.boot.sync_errors.push("fixture unavailable"),
                8 => reg.a.console_open = false,
                _ => unreachable!(),
            }
        }
        let old = f.journal();
        assert_eq!(
            owner.status(&c, &raw, |_| panic!("unadmitted")),
            Err(Denied)
        );
        assert_eq!(old, f.journal());
    }
}
#[test]
fn checkout_lineage_reacquires_owner_after_observer_and_never_acks_changed_route() {
    for case in 0..7 {
        let f = Fixture::new();
        let (owner, c, raw) = f.owner(&f.src, &f.dst, B, true);
        let old = f.journal();
        let reply = owner.status(&c, &raw, |_| {
            let mut h = owner.facts.lock().unwrap();
            let reg = &mut h.mounts;
            match case {
                0 => {
                    fs::rename(&f.dst_dir, f.root.join("original")).unwrap();
                    mkdir(&f.dst_dir);
                }
                1 => {
                    let base = f.root.join("project");
                    fs::rename(&base, f.root.join("original")).unwrap();
                    mkdir(&base);
                }
                2 => {
                    reg.b = Active::new(&reg.store, B);
                } // equivalent persisted metadata, different owning plan
                3 => {
                    reg.b.boot.share_keys.remove(f.dst.as_bytes());
                }
                4 => {
                    commit(&reg.store, B, &[(&f.other, "read-only")], false);
                }
                5 => {
                    commit(
                        &reg.store,
                        A,
                        &[(&f.logical, "read-only"), (&f.other, "read-only")],
                        false,
                    );
                }
                6 => h.active = false,
                _ => unreachable!(),
            }
            Ok(done(DST))
        });
        assert_eq!(reply, Err(Denied));
        assert_eq!(old, f.journal());
    }
}
#[test]
fn checkout_lineage_cold_job_has_no_auto_creation_or_live_lookup() {
    let f = Fixture::new();
    let (owner, c, raw) = f.owner(&f.src, &f.dst, B, false);
    assert_eq!(
        owner.status(&c, &raw, |_| panic!("cold job not admitted")),
        Err(Denied)
    );
    assert!(!f.store.state.path().join("dispatcher").exists());
}

#[test]
fn checkout_lineage_new_registry_row_plus_guest_ack_does_not_make_an_attachment() {
    let f = Fixture::new();
    let id = "5".repeat(32);
    let future = f
        .store
        .state
        .path()
        .join("worktrees")
        .join(format!("lyra-wt-{id}-feature"));
    let key = crate::hex(&Sha256::digest(future.as_os_str().as_bytes())[..8]);
    let (owner, c, raw) = f.owner(&f.src, &key, B, true);
    let old = f.journal();
    let mut held = owner.facts.lock().unwrap();
    let (added, _) = checkout(&held.mounts.store, &f.logical, &id, B);
    assert_eq!(key, added);
    held.mounts
        .b
        .boot
        .share_keys
        .insert(key.as_bytes().try_into().unwrap());
    drop(held);
    assert_eq!(
        owner.status(&c, &raw, |_| panic!("new authorized but unattached row")),
        Err(Denied)
    );
    assert_eq!(old, f.journal());
}
#[test]
fn checkout_lineage_old_attached_actor_cannot_use_an_equivalent_reloaded_source_plan() {
    let f = Fixture::new();
    let (owner, c, raw) = f.owner(&f.src, &f.dst, B, true);
    let old = f.journal();
    {
        let mut h = owner.facts.lock().unwrap();
        let next = Active::new(&h.mounts.store, A);
        h.mounts.a = next;
    }
    assert_eq!(
        owner.status(&c, &raw, |_| panic!("source association expired")),
        Err(Denied)
    );
    assert_eq!(old, f.journal());
}
#[test]
fn checkout_lineage_worktree_ledger_removed_corrupt_or_same_inode_new_lineage_cannot_ack() {
    for mode in 0..3 {
        let f = Fixture::new();
        let (owner, c, raw) = f.owner(&f.src, &f.dst, B, true);
        let old = f.journal();
        let reply = owner.status(&c, &raw, |_| {
            let h = owner.facts.lock().unwrap();
            let st = &h.mounts.store.state;
            let file = st.path().join("worktrees.json");
            if mode == 0 {
                fs::rename(&file, f.root.join("removed")).unwrap();
            } else if mode == 1 {
                write(&file, b"{invalid");
            } else {
                let prior = st.read("worktrees.json").unwrap().unwrap();
                let mut rows: Value = serde_json::from_slice(&prior).unwrap();
                // Simulate out-of-band replacement; normal worktrees::update
                // itself prohibits changing the established lineage.
                rows["2".repeat(32)]["commit"] = json!("b".repeat(40));
                st.publish_worktrees(Some(&prior), &serde_json::to_vec(&rows).unwrap())
                    .unwrap();
                let selected = &worktrees::load(st).unwrap()[&"2".repeat(32)];
                assert_eq!(selected["commit"], "b".repeat(40));
            }
            Ok(done(DST))
        });
        assert_eq!(reply, Err(Denied));
        assert_eq!(old, f.journal());
    }
}
