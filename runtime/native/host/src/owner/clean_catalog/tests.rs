use super::*;
use crate::{
    desktop_authority::{BrowserHeaders, LocalGate},
    owner::vm_store::VmStore,
    projects::controller::{self, DirectChange},
};
use std::{
    fs,
    io::Write,
    os::unix::fs::{symlink, DirBuilderExt},
};

struct Temp(PathBuf);
fn directory(path: &Path) {
    fs::DirBuilder::new().mode(0o700).create(path).unwrap();
}
impl Temp {
    fn new() -> Self {
        let mut nonce = [0; 16];
        getrandom::getrandom(&mut nonce).unwrap();
        let base = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("lyra-clean-catalog-{}", crate::hex(&nonce)));
        directory(&base);
        let temp = Self(base);
        for name in ["home", "state", "protected", "project"] {
            directory(&temp.0.join(name));
        }
        temp
    }
    fn open(&self) -> Result<StateRoot> {
        StateRoot::open(
            &self.0.join("state"),
            &self.0.join("protected"),
            &self.0.join("home"),
        )
    }
    fn skills(&self) -> CleanSkills {
        CleanSkills::new(
            Arc::new(self.open().unwrap()),
            self.0.join("home"),
            self.0.join("protected"),
        )
        .unwrap()
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn permit() -> OwnerPermit {
    let gate = LocalGate::new(8765).unwrap();
    let mut headers = BrowserHeaders {
        host: Some(b"127.0.0.1:8765"),
        origin: Some(b"http://127.0.0.1:8765"),
        browser: Some(b"browser"),
        owner: None,
    };
    assert!(gate
        .owner("/api/project", &headers, b"browser", b"owner")
        .is_none());
    headers.owner = Some(b"owner");
    gate.owner("/api/project", &headers, b"browser", b"owner")
        .unwrap()
}
fn run(skills: &CleanSkills, mut request: Value) -> Result<Value> {
    request["name"] = json!("");
    skills.operation(request, permit())?.finish()
}
fn complete(skills: &CleanSkills) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while skills.pending().unwrap() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
        skills.progress().unwrap();
    }
}

#[test]
fn offline_admission_refuses_extra_capabilities_before_effects() {
    let create = json!({"operation":"qemu-create","name":"lyra-qemu-test","projects":[]});
    let Ok(Request::Create(defaults)) = parse(create.clone()) else { panic!("ordinary VM rejected") };
    assert!(!defaults.hardware.ssh);
    let mut local = create.clone();
    local["ssh"] = json!(true);
    let Ok(Request::Create(managed)) = parse(local.clone()) else { panic!("explicit local management rejected") };
    assert!(managed.hardware.ssh);
    assert_eq!(managed.network.persisted(), b"\"offline\"");
    local["network"]=json!("external");
    assert!(parse(local).is_err());
    for (field, value) in [
        ("ssh", json!("true")),
        ("ssh_port", json!(2222)),
        ("host_bridge", json!(true)),
        ("network", json!("external")),
        ("socks", Value::Null),
        ("name", json!("../state")),
        ("disk_gib", json!(0)),
        ("extra", json!(true)),
    ] {
        let mut bad = create.clone();
        bad[field] = value;
        assert!(parse(bad).is_err(), "unexpected accepted field {field}");
    }
    assert!(parse(json!({"operation":"qemu-configure-hardware","name":"lyra-qemu-test","memory":4096,"ssh":false,"bridge":true})).is_err());
    assert!(parse(
        json!({"operation":"qemu-configure-network","name":"lyra-qemu-test","network":"offline"})
    )
    .is_err());
}

#[test]
fn project_approval_requires_pinned_shared_key_and_private_filter() {
    let t = Temp::new();
    let root = Arc::new(t.open().unwrap());
    let home = t.0.join("home");
    let protected = t.0.join("protected");
    let path = t.0.join("project");
    let store = VmStore::new(
        root.clone(),
        home.clone(),
        vec![protected.clone()],
        true,
        false,
    )
    .unwrap();
    let mut session = controller::load(&root, &home).unwrap().0.unwrap();
    let key = session
        .direct_change(
            &root,
            &home,
            DirectChange::Add {
                path: path.to_str().unwrap(),
                protected: &protected,
            },
        )
        .unwrap()
        .unwrap();
    let rw = json!([{"key":key,"mode":"read-write"}]);
    assert!(grants(session.index(), &rw).is_err());
    session
        .direct_change(
            &root,
            &home,
            DirectChange::Shared {
                key: &key,
                shared: true,
            },
        )
        .unwrap();
    for invalid in [
        json!([{"key":key,"mode":"read-write","filters":{"gitignore":true,"lyraignore":true,"private":false}}]),
        json!([{"key":key,"mode":"read-only","path":path}]),
        json!([{"key":key,"mode":"unsafe"}]),
        json!([key, key]),
        json!(["unregistered"]),
    ] {
        assert!(grants(session.index(), &invalid).is_err());
    }
    for mode in ["read-only", "read-write"] {
        let rows = json!([{"key":key,"mode":mode}]);
        grants(session.index(), &rows).unwrap();
        let shares = store.approve_session_shares(&session, &rows).unwrap();
        assert_eq!(shares[0].mode, mode);
        assert_eq!(shares[0].path, path);
    }
    fs::rename(&path, t.0.join("original")).unwrap();
    directory(&path);
    assert!(store.approve_session_shares(&session, &rw).is_err());
    let raw = root.read("projects.json").unwrap().unwrap();
    let mut modified = raw.clone();
    modified.push(b' ');
    root.commit_projects(Some(&raw), &modified).unwrap();
    assert!(session.verify_current(&root).is_err());
    assert!(store.approve_session_shares(&session, &json!([])).is_err());
}

#[test]
fn skill_mutations_persist_and_owner_replacement_fences_writes() {
    let t = Temp::new();
    let skills = t.skills();
    assert!(t.open().is_err());
    let catalog = json!({"operation":"skills-catalog"});
    let mut save = json!({"operation":"save-skill","skill":{"id":"example","name":"Example","description":"Example skill","body":"First"}});
    for bad in [
        json!({"operation":"remove-skill","id":"dispatch"}),
        json!({"operation":"skills-catalog","extra":true}),
        json!({"operation":"save-skill","skill":{"id":"example","name":"Example","description":"Example skill","body":"First","enabled":true}}),
    ] {
        assert!(run(&skills, bad).is_err());
    }
    assert_eq!(run(&skills, catalog.clone()).unwrap()["revision"], 0);
    run(&skills, save.clone()).unwrap();
    run(
        &skills,
        json!({"operation":"set-skill-enabled","id":"example","enabled":true}),
    )
    .unwrap();
    assert_eq!(
        run(&skills, catalog.clone()).unwrap()["skills"][1]["enabled"],
        true
    );
    save["skill"]["body"] = json!("Second");
    run(&skills, save).unwrap();
    drop(skills);
    let skills = t.skills();
    let stored = run(&skills, catalog.clone()).unwrap();
    assert_eq!(stored["revision"], 3);
    assert_eq!(stored["skills"][1]["enabled"], false);
    assert_eq!(stored["skills"][1]["body"], "Second");
    run(&skills, json!({"operation":"remove-skill","id":"example"})).unwrap();
    assert_eq!(run(&skills, catalog.clone()).unwrap()["revision"], 4);
    fs::rename(t.0.join("state/.owner-state.lock"), t.0.join("held")).unwrap();
    assert!(run(&skills, catalog).is_err());
    assert!(skills.progress().is_err());
}

#[test]
fn owner_zip_import_publishes_once_and_purges_only_private_copy() {
    let t = Temp::new();
    let skills = t.skills();
    let archive = t.0.join("sample.zip");
    let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    zip.start_file("SKILL.md", opts).unwrap();
    zip.write_all(b"# Example").unwrap();
    zip.finish().unwrap();
    let alias = t.0.join("alias.zip");
    symlink(&archive, &alias).unwrap();
    for path in [
        alias,
        t.0.join("state"),
        t.0.join("protected"),
        t.0.join("home"),
        t.0.join("project/../sample.zip"),
    ] {
        assert!(run(&skills, json!({"operation":"import-skill","path":path})).is_err());
    }
    let import = json!({"operation":"import-skill","path":archive});
    let started = run(&skills, import.clone()).unwrap();
    assert_eq!(started["importJob"]["state"], "running");
    assert!(!started.to_string().contains("sample.zip"));
    let status = json!({"operation":"import-skill-status","id":started["importJob"]["id"]});
    complete(&skills);
    assert_eq!(
        run(&skills, status.clone()).unwrap()["importJob"]["state"],
        "complete"
    );
    let package = t.0.join("state/skills/.lyra-skills/sample");
    assert_eq!(fs::read(package.join("SKILL.md")).unwrap(), b"# Example");
    let catalog = json!({"operation":"skills-catalog"});
    let view = run(&skills, catalog.clone()).unwrap();
    assert_eq!(view["revision"], 1);
    assert_eq!(view["skills"][1]["enabled"], false);
    run(&skills, import).unwrap();
    complete(&skills);
    assert!(run(&skills, status).is_err());
    let view = run(&skills, catalog.clone()).unwrap();
    assert_eq!(view["importJob"]["state"], "failed");
    assert_eq!(view["revision"], 1);
    run(
        &skills,
        json!({"operation":"set-skill-enabled","id":"sample","enabled":true}),
    )
    .unwrap();
    run(&skills, json!({"operation":"remove-skill","id":"sample"})).unwrap();
    assert!(!package.exists());
    assert!(archive.is_file());
    assert!(!skills.pending().unwrap());
    assert_eq!(run(&skills, catalog).unwrap()["revision"], 3);
}
