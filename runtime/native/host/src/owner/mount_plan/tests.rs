use super::*;
use std::os::unix::fs::{symlink, DirBuilderExt};

const VM: &str = "lyra-qemu-test";
const OTHER: &str = "lyra-qemu-other";
struct Fixture {
    temp: PathBuf,
    home: PathBuf,
    root: Arc<StateRoot>,
    store: VmStore,
    index: Index,
}
impl Fixture {
    fn new(skills: bool) -> Self {
        let mut r = [0u8; 16];
        getrandom::getrandom(&mut r).unwrap();
        let temp = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("lyra-native-mount-plan-{}", crate::hex(&r)));
        let private = |p: &Path| fs::DirBuilder::new().mode(0o700).create(p).unwrap();
        private(&temp);
        let state = temp.join("state");
        let source = temp.join("source");
        let home = temp.join("home");
        for p in [&state, &source, &home, &state.join("worktrees")] {
            private(p);
        }
        let root = Arc::new(StateRoot::open(&state, &source, &home).unwrap());
        let index = Index::load(&root, &home).unwrap();
        let store = VmStore::new(root.clone(), home.clone(), vec![source], skills, false).unwrap();
        Self {
            temp,
            home,
            root,
            store,
            index,
        }
    }
    fn project(&mut self, name: &str) -> String {
        let path = self.temp.join(name);
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        self.index
            .add(
                &self.root,
                &self.home,
                self.root.path(),
                path.to_str().unwrap(),
            )
            .unwrap()
    }
    fn checkout(&self, logical: &str, id: &str, vm: &str) -> (String, PathBuf) {
        let project = self
            .index
            .projects
            .iter()
            .find(|p| p.key == logical)
            .unwrap();
        let name = format!("lyra-wt-{id}-{}", project.name);
        let path = self.root.path().join("worktrees").join(&name);
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        let st = fs::metadata(&path).unwrap();
        let row = json!({"project":logical,"source":logical,"name":name,"commit":"a".repeat(40),
            "identity":[st.dev(),st.ino()],"vms":[vm]});
        worktrees::update(&self.root, id, vm, &serde_json::to_vec(&row).unwrap(), true).unwrap();
        (
            crate::hex(&Sha256::digest(path.as_os_str().as_bytes())[..8]),
            path,
        )
    }
    fn reads(&self, key: &str) -> Vec<Share> {
        self.store.approve_shares(&json!([{"key":key,"mode":"read-write","filters":{"gitignore":false,"lyraignore":true,"private":true}}])).unwrap()
    }
    fn capture(&self, base: &[Share]) -> Result<MountReceipt> {
        MountReceipt::capture(&self.store, VM, base, &self.home)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.temp);
    }
}

#[test]
fn exact_worktree_lineage_mount_order_filters_and_skill_reservation() {
    let mut f = Fixture::new(true);
    let alpha = f.project("Alpha");
    let revoked = f.project("Revoked");
    let (a1, _) = f.checkout(&alpha, &"1".repeat(32), VM);
    let (b1, _) = f.checkout(&revoked, &"2".repeat(32), VM);
    let (a2, _) = f.checkout(&alpha, &"3".repeat(32), VM);
    f.checkout(&alpha, &"4".repeat(32), OTHER);
    let base = f.reads(&alpha);
    let plan = f.capture(&base).unwrap();
    plan.revalidate(&f.store).unwrap();
    let catalog = plan.catalog();
    assert!(catalog.files_required());
    assert!(catalog.has_skills());
    assert_eq!(
        catalog.required_keys().unwrap(),
        vec![key(&alpha).unwrap(), key(SKILL_KEY).unwrap()]
    );
    assert_eq!(
        catalog.optional_keys().unwrap(),
        vec![key(&a1).unwrap(), key(&a2).unwrap()]
    );
    assert!(!catalog.share_keys().unwrap().contains(&key(&b1).unwrap()));
    for share in catalog.shares() {
        assert_eq!(share.mode, "read-write");
        assert_eq!(share.public()["filters"], base[0].public()["filters"]);
    }
    assert_eq!(
        catalog.catalog_rows(),
        vec![
            json!({"key":alpha,"name":"Alpha","writable":true}),
            json!({"key":a1,"name":format!("lyra-wt-{}-Alpha","1".repeat(32)),"writable":true}),
            json!({"key":a2,"name":format!("lyra-wt-{}-Alpha","3".repeat(32)),"writable":true}),
            json!({"key":SKILL_KEY,"name":SKILL_NAME,"writable":false})
        ]
    );
}
#[test]
fn replaced_checkout_denied_even_when_logical_mount_revoked() {
    let mut f = Fixture::new(true);
    let alpha = f.project("Alpha");
    let revoked = f.project("Revoked");
    let (_, path) = f.checkout(&revoked, &"5".repeat(32), VM);
    let outside = f.temp.join("outside");
    fs::DirBuilder::new().mode(0o700).create(&outside).unwrap();
    fs::rename(&path, f.temp.join("old-checkout")).unwrap();
    symlink(outside, &path).unwrap();
    // Old for_vm resolves every assigned checkout before it skips a revoked
    // logical mount. Never hide a replaced checkout behind revocation.
    assert!(f.capture(&f.reads(&alpha)).is_err());
}
#[test]
fn stale_receipt_does_not_refresh_after_policy_or_inode_change() {
    let mut f = Fixture::new(true);
    let alpha = f.project("Alpha");
    let base = f.reads(&alpha);
    let plan = f.capture(&base).unwrap();
    f.index.shared(&f.root, &alpha, true).unwrap();
    assert!(plan.revalidate(&f.store).is_err());
    let plan = f.capture(&base).unwrap();
    let (_, checkout) = f.checkout(&alpha, &"6".repeat(32), VM);
    assert!(plan.revalidate(&f.store).is_err());
    let plan = f.capture(&base).unwrap();
    fs::rename(&checkout, f.temp.join("old")).unwrap();
    fs::DirBuilder::new().mode(0o700).create(&checkout).unwrap();
    assert!(plan.revalidate(&f.store).is_err());
    let path = f.temp.join("Alpha");
    fs::rename(&path, f.temp.join("old-project")).unwrap();
    fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
    assert!(f.capture(&base).is_err());
}
#[test]
fn dynamic_mount_uses_exact_existing_authorized_base_and_healthy_evidence() {
    let mut f = Fixture::new(true);
    let alpha = f.project("Alpha");
    let base = f.reads(&alpha);
    let attached = f.capture(&base).unwrap();
    let (a1, _) = f.checkout(&alpha, &"7".repeat(32), VM);
    let (a2, _) = f.checkout(&alpha, &"8".repeat(32), VM);
    let (other, _) = f.checkout(&alpha, &"9".repeat(32), OTHER);
    let current = f.capture(&base).unwrap();
    let verified = BTreeSet::from([key(&alpha).unwrap()]);
    let empty = BTreeSet::new();
    assert!(current
        .catalog()
        .prepare_dynamic(attached.catalog(), &a1, &empty, true)
        .is_err());
    assert!(current
        .catalog()
        .prepare_dynamic(attached.catalog(), &a1, &verified, false)
        .is_err());
    assert!(current
        .catalog()
        .prepare_dynamic(attached.catalog(), &other, &verified, true)
        .is_err());
    // Existing attached catalog is still authorized after two new approvals,
    // but neither becomes mounted until separately claimed.
    current
        .catalog()
        .check_attached(attached.catalog())
        .unwrap();
    let first = current
        .catalog()
        .prepare_dynamic(attached.catalog(), &a1, &verified, true)
        .unwrap();
    assert_eq!(first.addition.as_ref().unwrap().key, a1);
    assert_eq!(
        first.resulting.optional_keys().unwrap(),
        vec![key(&a1).unwrap()]
    );
    assert!(current
        .catalog()
        .prepare_dynamic(&first.resulting, &a1, &verified, true)
        .unwrap()
        .addition
        .is_none());
    let second = current
        .catalog()
        .prepare_dynamic(&first.resulting, &a2, &verified, true)
        .unwrap();
    assert_eq!(
        second.resulting.optional_keys().unwrap(),
        vec![key(&a1).unwrap(), key(&a2).unwrap()]
    );
    // Removing the original logical base excludes both checkouts. A
    // previously attached checkout cannot inherit approval from stale bytes.
    let revoked = f.capture(&[]).unwrap();
    assert!(revoked.catalog().optional_keys().unwrap().is_empty());
    assert!(revoked.catalog().check_attached(&first.resulting).is_err());
    assert!(revoked
        .catalog()
        .prepare_dynamic(&first.resulting, &a2, &verified, true)
        .is_err());
    let mut stale_catalog = second.resulting;
    stale_catalog.worktrees[0].commit = "f".repeat(40);
    assert!(current
        .catalog()
        .prepare_dynamic(&stale_catalog, &a2, &verified, true)
        .is_err());
}
fn synthetic_share(n: usize, name: &str) -> Share {
    Share::from_saved(
        json!({"key":format!("{:016x}",n+2),"path":format!("/synthetic/{n}/{name}"),
        "device":1,"inode":n+2,"mode":"read-only"}),
    )
    .unwrap()
}
#[test]
fn aggregate_count_casefold_duplicate_keys_and_reserved_name() {
    let mut catalog = MountCatalog {
        vm: VM.into(),
        base: (0..127)
            .map(|i| synthetic_share(i, &format!("project-{i}")))
            .collect(),
        worktrees: vec![],
        skills: true,
    };
    assert!(catalog.validate().is_ok());
    catalog.base.push(synthetic_share(128, "one-more"));
    assert!(catalog.validate().is_err());
    catalog.skills = false;
    assert!(catalog.validate().is_ok());
    catalog.base = vec![synthetic_share(1, "Straße"), synthetic_share(2, "STRASSE")];
    assert!(catalog.validate().is_err());
    catalog.base = vec![synthetic_share(3, "a"), synthetic_share(3, "b")];
    assert!(catalog.validate().is_err());
    catalog.base = vec![synthetic_share(4, ".LYRA-SKILLS")];
    catalog.skills = true;
    assert!(catalog.validate().is_err());
    catalog.skills = false;
    assert!(catalog.validate().is_ok());
}
#[test]
fn rejects_unregistered_regular_share_and_allows_no_mounts() {
    let mut f = Fixture::new(false);
    let path = f.temp.join("not-registered");
    fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
    let st = fs::metadata(&path).unwrap();
    let share=Share::from_saved(json!({"key":"aaaaaaaaaaaaaaaa","path":path.to_str().unwrap(),"device":st.dev(),"inode":st.ino()})).unwrap();
    assert!(f.capture(&[share]).is_err());
    let empty = f.capture(&[]).unwrap();
    assert!(!empty.catalog().files_required());
    let a = f.project("A");
    let base = f.reads(&a);
    let plan = f.capture(&base).unwrap();
    assert!(plan.catalog().files_required());
    assert!(!plan.catalog().has_skills());
}

#[test]
#[ignore = "explicit synthetic old Python mount/catalog oracle"]
fn old_python_mount_and_catalog_oracle() {
    let path = std::env::var_os("LYRA_MOUNT_PLAN_ORACLE").expect("explicit oracle file");
    let v: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let root = PathBuf::from(v["state"].as_str().unwrap());
    let source = PathBuf::from(v["source"].as_str().unwrap());
    let home = PathBuf::from(v["home"].as_str().unwrap());
    let state = Arc::new(StateRoot::open(&root, &source, &home).unwrap());
    let store = VmStore::new(state.clone(), home.clone(), vec![source], true, false).unwrap();
    let base = v["base"]
        .as_array()
        .unwrap()
        .iter()
        .cloned()
        .map(Share::from_saved)
        .collect::<Result<Vec<_>>>()
        .unwrap();
    let receipt = MountReceipt::capture(&store, v["vm"].as_str().unwrap(), &base, &home).unwrap();
    let actual = receipt.catalog().shares().cloned().collect::<Vec<_>>();
    let actual: Value =
        serde_json::from_slice(&crate::owner::vm_store::shares_bytes(&actual)).unwrap();
    assert_eq!(actual, v["expected_mounts"]);
    let index = Index::load(&state, &home).unwrap();
    assert_eq!(
        super::super::management_view::project_catalog(&index.projects, v["qemu"].clone()).unwrap(),
        v["expected_catalog"]
    );
    receipt.revalidate(&store).unwrap();
}

#[test]
fn ordinary_observation_keeps_only_exact_attached_checkout_slots() {
    let mut f = Fixture::new(true);
    let alpha = f.project("Alpha");
    let other = f.project("Other");
    let (a1, path) = f.checkout(&alpha, &"1".repeat(32), VM);
    f.checkout(&alpha, &"2".repeat(32), VM);
    f.checkout(&other, &"3".repeat(32), VM);
    f.checkout(&alpha, &"4".repeat(32), OTHER);
    let base = f.reads(&alpha);
    let approved = f.capture(&base).unwrap();
    let mut attached = vec![
        base[0].saved().clone(),
        approved.catalog().checkout_rows()[0].clone(),
    ];
    let actual = observed_attached(&f.root, VM, &base, true, &attached).unwrap();
    assert_eq!(
        actual.required_keys().unwrap(),
        vec![key(&alpha).unwrap(), key(SKILL_KEY).unwrap()]
    );
    assert_eq!(actual.optional_keys().unwrap(), vec![key(&a1).unwrap()]);
    let exact = attached.clone();
    attached[1]["mode"] = json!("read-only");
    assert!(observed_attached(&f.root, VM, &base, true, &attached).is_err());
    attached = exact.clone();
    attached.push(exact[1].clone());
    assert!(observed_attached(&f.root, VM, &base, true, &attached).is_err());
    attached = exact.clone();
    attached[0]["inode"] = json!(0);
    assert!(observed_attached(&f.root, VM, &base, true, &attached).is_err());
    fs::rename(&path, f.temp.join("old")).unwrap();
    fs::create_dir(&path).unwrap();
    assert!(observed_attached(&f.root, VM, &base, true, &exact).is_err());
}
