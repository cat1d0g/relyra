use super::*;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
static NEXT: AtomicU64 = AtomicU64::new(0);
struct Fixture {
    base: PathBuf,
    state: Arc<StateRoot>,
}
impl Fixture {
    fn new() -> Self {
        let base = std::env::temp_dir().join(format!(
            "lyra-native-skill-source-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        mkdir(&base);
        let base = base.canonicalize().unwrap();
        for p in ["state", "source", "home"] {
            mkdir(&base.join(p));
        }
        let state = Arc::new(
            StateRoot::open(
                &base.join("state"),
                &base.join("source"),
                &base.join("home"),
            )
            .unwrap(),
        );
        Self { base, state }
    }
    fn bundles(&self) {
        for p in [
            "skills",
            "skills/.lyra-skills",
            "skills/.lyra-skills/visible",
            "skills/.lyra-skills/disabled",
            "skills/.lyra-skills/orphan",
        ] {
            mkdir(&self.state.path().join(p));
        }
        for id in ["visible", "disabled", "orphan"] {
            let dir = self.state.path().join("skills/.lyra-skills").join(id);
            private_write(&dir.join("SKILL.md"), b"# test\n");
            private_write(&dir.join("asset.bin"), b"raw\0\xff");
        }
    }
    fn registry(&self) -> PathBuf {
        self.state.path().join("skills/registry.json")
    }
    fn publish(&self, bytes: &[u8]) {
        let next = self.registry().with_file_name(".test-next");
        private_write(&next, bytes);
        fs::rename(next, self.registry()).unwrap();
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}
fn mkdir(p: &Path) {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(0o700).create(p).unwrap();
}
fn private_write(p: &Path, bytes: &[u8]) {
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(p)
        .unwrap();
    f.write_all(bytes).unwrap();
    f.sync_all().unwrap();
}
fn row(id: &str, enabled: bool, main: &str) -> Value {
    json!({"id":id,"name":"Fixture","description":"Synthetic fixture","providers":[],"enabled":enabled,
        "bundle":{"main":main,"bytes":12,"files":2}})
}
fn registry() -> Value {
    json!({"version":1,"revision":0,"skills":{"visible":row("visible",true,"SKILL.md"),
        "disabled":row("disabled",false,"SKILL.md"),
        "inline":{"id":"inline","name":"Inline","description":"Inline skill","providers":[],"enabled":true,"body":"synthetic"} }})
}
fn encoded(v: &Value) -> Vec<u8> {
    serde_json::to_vec(v).unwrap()
}
fn names(v: &mut SkillView) -> Vec<Vec<u8>> {
    let mut names: Vec<_> = v.names("").unwrap().into_iter().map(|(n, _)| n).collect();
    names.sort();
    names
}
fn code<T>(result: io::Result<T>, expected: i32) {
    assert_eq!(result.err().unwrap().raw_os_error(), Some(expected));
}
#[test]
fn existing_writer_disable_revokes_live_descriptor_and_directory() {
    let f = Fixture::new();
    assert!(f.state.native_skill_view().is_err());
    assert!(
        !f.state.path().join("skills").exists(),
        "read path must never create registry or directories"
    );
    f.bundles();
    let mut view = f.state.native_skill_view().unwrap();
    assert!(names(&mut view).is_empty());
    assert!(!f.registry().exists());
    f.publish(&encoded(&registry()));
    assert_eq!(names(&mut view), vec![b"visible".to_vec()]);
    let dir = view.open_directory("").unwrap();
    let file = view.open_file("visible/asset.bin", 0).unwrap();
    assert_eq!(view.read(&file, 0, 20).unwrap(), b"raw\0\xff");
    assert_eq!(view.read(&file, 0, 20).unwrap(), b"raw\0\xff"); // hot cache
    let (old, id) = f.state.skill_snapshot().unwrap();
    let mut next = registry();
    next["revision"] = json!(1);
    next["skills"]["visible"]["enabled"] = json!(false);
    f.state
        .skill_update(
            &json!({"folderDevice":id[0],"folderInode":id[1],"kind":"enable","skill":"visible"}),
            old.as_deref(),
            &encoded(&next),
        )
        .unwrap();
    assert!(view.directory_names(&dir).unwrap().is_empty());
    code(view.read(&file, 0, 8), libc::ENOENT);
    let (old, id) = f.state.skill_snapshot().unwrap();
    next["revision"] = json!(2);
    next["skills"]["disabled"]["enabled"] = json!(true);
    f.state
        .skill_update(
            &json!({"folderDevice":id[0],"folderInode":id[1],"kind":"enable","skill":"disabled"}),
            old.as_deref(),
            &encoded(&next),
        )
        .unwrap();
    assert_eq!(names(&mut view), vec![b"disabled".to_vec()]);
    code(view.read(&file, 0, 8), libc::ENOENT);
    assert_eq!(
        fs::read(f.state.path().join("skills/.lyra-skills/visible/asset.bin")).unwrap(),
        b"raw\0\xff"
    );
}
#[test]
fn cached_receipts_cannot_bypass_flock_corruption_permissions_or_replacement() {
    let f = Fixture::new();
    f.bundles();
    let raw = encoded(&registry());
    f.publish(&raw);
    let mut view = f.state.native_skill_view().unwrap();
    let h = view.open_file("visible/asset.bin", 0).unwrap();
    assert_eq!(view.read(&h, 0, 3).unwrap(), b"raw");
    // Cooperative writer's exact directory lock excludes even hot reads.
    let root = f.state.root().unwrap();
    let dir = skill_dir(&root, c"skills", false).unwrap();
    assert_eq!(
        unsafe { libc::flock(dir.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
        0
    );
    code(view.read(&h, 0, 3), libc::EIO);
    unsafe { libc::flock(dir.as_raw_fd(), libc::LOCK_UN) };
    assert_eq!(view.read(&h, 0, 3).unwrap(), b"raw");
    f.publish(br#"{"version":1,"version":1,"revision":0,"skills":{}}"#);
    code(view.read(&h, 0, 3), libc::EIO);
    f.publish(&raw);
    assert_eq!(view.read(&h, 0, 3).unwrap(), b"raw");
    fs::set_permissions(f.registry(), fs::Permissions::from_mode(0o644)).unwrap();
    code(view.read(&h, 0, 3), libc::EIO);
    fs::set_permissions(f.registry(), fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(view.read(&h, 0, 3).unwrap(), b"raw");
    let other = f.registry().with_file_name("link");
    fs::hard_link(f.registry(), &other).unwrap();
    code(view.read(&h, 0, 3), libc::EIO);
    fs::remove_file(other).unwrap();
    assert_eq!(view.read(&h, 0, 3).unwrap(), b"raw");
    fs::remove_file(f.registry()).unwrap();
    code(view.read(&h, 0, 3), libc::ENOENT);
    f.publish(&raw);
    assert_eq!(view.read(&h, 0, 3).unwrap(), b"raw");
    let dir = f.state.path().join("skills");
    fs::rename(&dir, dir.with_file_name("old-skills")).unwrap();
    f.bundles();
    f.publish(&raw);
    code(view.read(&h, 0, 3), libc::EIO);
}
#[test]
fn exact_registry_main_path_validation_and_unicode_other_category() {
    for p in [
        "SKILL.md",
        "resources/É.md",
        "ресурсы/说明.md",
        "😀/SKILL.MD",
    ] {
        let mut v = registry();
        v["skills"]["visible"]["bundle"]["main"] = json!(p);
        assert!(skill_mount_ids(Some(&encoded(&v))).is_ok(), "{p}");
    }
    for p in [
        "secret/SKILL.md",
        "credentials.json/SKILL.md",
        "COM1.md",
        "CON/SKILL.md",
        ".hidden/SKILL.md",
        "x.pem/SKILL.md",
        "foo\u{200d}/SKILL.md",
        "\u{0378}/SKILL.md",
        "\u{e000}/SKILL.md",
        "foo\u{7f}/SKILL.md",
        "../SKILL.md",
        "a\\SKILL.md",
        "a./SKILL.md",
        "a /SKILL.md",
    ] {
        let mut v = registry();
        v["skills"]["visible"]["bundle"]["main"] = json!(p);
        assert!(skill_mount_ids(Some(&encoded(&v))).is_err(), "{p}");
    }
    assert_eq!(
        skill_mount_ids(Some(&encoded(&registry()))).unwrap(),
        std::collections::BTreeSet::from(["visible".to_string()])
    );
}

#[test]
fn actual_native_writer_revokes_between_pre_and_post_read_receipts() {
    struct RevokingSource {
        inner: NativeSkillMountSource,
        calls: u64,
        revoke_at: u64,
    }
    impl SkillRegistrySource for RevokingSource {
        fn snapshot(&mut self) -> io::Result<Arc<RegistrySnapshot>> {
            self.calls += 1;
            if self.calls == self.revoke_at {
                let state = &self.inner.state;
                let (old, id) = state.skill_snapshot().unwrap();
                let mut next = registry();
                next["revision"] = json!(1);
                next["skills"]["visible"]["enabled"] = json!(false);
                state.skill_update(&json!({"folderDevice":id[0],"folderInode":id[1],"kind":"enable","skill":"visible"}),old.as_deref(),&encoded(&next)).unwrap();
            }
            self.inner.snapshot()
        }
    }
    let f = Fixture::new();
    f.bundles();
    f.publish(&encoded(&registry()));
    let root = f.state.root().unwrap();
    let dir = skill_dir(&root, c"skills", false).unwrap();
    let bundle = skill_dir(&dir, c".lyra-skills", false).unwrap();
    let directory = checked_dir(&dir, true).unwrap();
    let bundle_id = checked_dir(&bundle, true).unwrap();
    let inner = NativeSkillMountSource {
        state: Arc::clone(&f.state),
        directory,
        bundle: bundle_id,
        cache: None,
        fixture: None,
        fixture_present: None,
    };
    // Initial receipt (1), open pre/post (2,3), read pre/post (4,5).
    // Only the actual native writer toggles visibility at the last snapshot.
    let mut view = SkillView::new(
        SkillMountSpec {
            state_root: f.state.path().to_owned(),
            state_identity: f.state.identity,
            skills_identity: directory,
            bundle_identity: bundle_id,
        },
        Box::new(RevokingSource {
            inner,
            calls: 0,
            revoke_at: 5,
        }),
    )
    .unwrap();
    let h = view.open_file("visible/asset.bin", 0).unwrap();
    code(view.read(&h, 0, 5), libc::ESTALE);
    code(view.read(&h, 0, 5), libc::ENOENT);
    assert!(names(&mut view).is_empty());
}

#[test]
fn fixed_fixture_skill_import_exact_scope_enable_disable_remove() {
    let f = Fixture::new();
    let stamp = f.state.fixture_skill_install().unwrap();
    assert!(f.state.fixture_skill_install().is_err());
    let mut view = f.state.native_fixture_skill_view(stamp).unwrap();
    assert!(names(&mut view).is_empty());
    assert_eq!(
        f.state.fixture_skill_action(&stamp, "enable").unwrap(),
        json!({"installed":true,"enabled":true})
    );
    let name = "native-skill-fixture";
    assert_eq!(names(&mut view), vec![name.as_bytes().to_vec()]);
    let asset = format!("{name}/asset.bin");
    let h = view.open_file(&asset, 0).unwrap();
    assert_eq!(view.read(&h, 0, 100).unwrap(), b"fixture\0\xffbinary");
    let pkg = f.state.path().join("skills/.lyra-skills").join(name);
    // An extra file or package cannot become fixture authority, even
    // when the underlying exact registry snapshot was cached.
    private_write(&pkg.join("extra"), b"synthetic extra");
    code(view.read(&h, 0, 100), libc::EIO);
    fs::remove_file(pkg.join("extra")).unwrap();
    assert_eq!(view.read(&h, 0, 100).unwrap(), b"fixture\0\xffbinary");
    let (old, _) = f.state.skill_snapshot().unwrap();
    let old = old.unwrap();
    let mut wrong = skill_decode(Some(&old)).unwrap();
    wrong["skills"]["other"] = row("other", true, "SKILL.md");
    f.publish(&encoded(&wrong));
    code(view.read(&h, 0, 100), libc::EIO);
    f.publish(&old);
    assert_eq!(
        f.state.fixture_skill_action(&stamp, "disable").unwrap(),
        json!({"installed":true,"enabled":false})
    );
    code(view.read(&h, 0, 100), libc::ENOENT);
    assert!(names(&mut view).is_empty());
    assert_eq!(
        f.state.fixture_skill_action(&stamp, "remove").unwrap(),
        json!({"installed":false,"enabled":false})
    );
    assert!(!pkg.exists());
    assert!(names(&mut view).is_empty());
    assert!(!fs::read_dir(f.state.path().join("skills"))
        .unwrap()
        .any(|e| e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".removed-")));
    assert!(f.state.fixture_skill_action(&stamp, "enable").is_err());
}

#[test]
fn combined_fixture_skill_exact_writer_receipt_and_independent_fd_revoke() {
    let f = Fixture::new();
    let (stamp, installed) = f.state.fixture_skill_install_checked().unwrap();
    f.state
        .fixture_skill_revalidate(&stamp, &installed)
        .unwrap();
    let mut view = f.state.native_fixture_skill_view(stamp).unwrap();
    let (_, enabled) = f
        .state
        .fixture_skill_action_checked(&stamp, "enable", &installed)
        .unwrap();
    assert!(f
        .state
        .fixture_skill_revalidate(&stamp, &installed)
        .is_err());
    let h = view.open_file("native-skill-fixture/asset.bin", 0).unwrap();
    assert_eq!(view.read(&h, 0, 100).unwrap(), b"fixture\0\xffbinary");
    let (_, disabled) = f
        .state
        .fixture_skill_action_checked(&stamp, "disable", &enabled)
        .unwrap();
    assert!(f.state.fixture_skill_revalidate(&stamp, &enabled).is_err());
    f.state.fixture_skill_revalidate(&stamp, &disabled).unwrap();
    code(view.read(&h, 0, 100), libc::ENOENT);
    let (_, removed) = f
        .state
        .fixture_skill_action_checked(&stamp, "remove", &disabled)
        .unwrap();
    assert!(!removed.present());
    f.state.fixture_skill_revalidate(&stamp, &removed).unwrap();
    assert!(f
        .state
        .fixture_skill_action_checked(&stamp, "enable", &removed)
        .is_err());
}
#[test]
fn combined_fixture_skill_exact_looking_registry_replacement_cannot_rebase() {
    let f = Fixture::new();
    let (stamp, installed) = f.state.fixture_skill_install_checked().unwrap();
    let (raw, _) = f.state.skill_snapshot().unwrap();
    let raw = raw.unwrap();
    let path = f.state.path().join("skills/registry.json");
    let old = path.with_extension("original");
    fs::rename(&path, &old).unwrap();
    private_write(&path, &raw);
    assert!(f
        .state
        .fixture_skill_revalidate(&stamp, &installed)
        .is_err());
    assert!(f
        .state
        .fixture_skill_action_checked(&stamp, "enable", &installed)
        .is_err());
    assert_eq!(fs::read(&path).unwrap(), raw);
    // Restoring byte identity without the original file version cannot
    // grant a new writer receipt.
    fs::remove_file(&path).unwrap();
    private_write(&path, &raw);
    assert!(f
        .state
        .fixture_skill_revalidate(&stamp, &installed)
        .is_err());
    assert!(f
        .state
        .fixture_skill_action_checked(&stamp, "remove", &installed)
        .is_err());
    assert_eq!(fs::read(&path).unwrap(), raw);
}

#[test]
fn combined_fixture_skill_stamp_drift_before_registry_publication_refuses() {
    let f = Fixture::new();
    let (stamp, installed) = f.state.fixture_skill_install_checked().unwrap();
    let raw = installed.raw.clone();
    let mut next = skill_decode(Some(&raw)).unwrap();
    next["revision"] = json!(2);
    next["skills"][FIXTURE_SKILL]["enabled"] = json!(true);
    let next = encoded(&next);
    let header = json!({"folderDevice":stamp.directory.0,"folderInode":stamp.directory.1,
        "kind":"enable","skill":FIXTURE_SKILL});
    let extra = f
        .state
        .path()
        .join("skills/.lyra-skills")
        .join(FIXTURE_SKILL)
        .join("extra");
    assert!(f
        .state
        .skill_update_inner_versioned(
            &header,
            Some(&raw),
            &next,
            Some((Some(installed.version), &stamp)),
            || {
                private_write(&extra, b"synthetic extra");
                Ok(())
            }
        )
        .is_err());
    assert_eq!(fs::read(f.registry()).unwrap(), raw);
    assert!(f
        .state
        .fixture_skill_revalidate(&stamp, &installed)
        .is_err());
    fs::remove_file(extra).unwrap();
    f.state
        .fixture_skill_revalidate(&stamp, &installed)
        .unwrap();
}
