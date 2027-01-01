//! All directories, Git commits, QCOW2 metadata and socket streams here are
//! synthetic disposable fixtures. No QEMU boot, real accounts or network.
use super::*;
use crate::{
    disk_provision, owner::vm_store::shares_bytes, projects::Index, state::StateRoot, worktrees,
};
use lyra_runtime_core::file_service::dynamic_raw::{Attachment, DynamicRawWorker};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    os::unix::{ffi::OsStrExt, fs::PermissionsExt, net::UnixStream},
    process::Command,
    time::Duration,
};
const A: &str = "lyra-qemu-fixture-dynamic-a";
const B: &str = "lyra-qemu-fixture-dynamic-b";
const GEN_A: [u8; 16] = [1; 16];
const GEN_B: [u8; 16] = [2; 16];
fn mkdir(path: &Path) {
    fs::create_dir(path).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap()
}
fn write(path: &Path, data: &[u8]) {
    fs::write(path, data).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap()
}
struct Fixture {
    root: PathBuf,
    home: PathBuf,
    project: PathBuf,
    state: Arc<StateRoot>,
    store: Arc<VmStore>,
    key: String,
    registry_gate: Arc<RwLock<()>>,
}
impl Fixture {
    fn new() -> Self {
        Self::new_with_skills(false)
    }
    fn new_with_skills(skills: bool) -> Self {
        let mut nonce = [0u8; 16];
        getrandom::getrandom(&mut nonce).unwrap();
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "lyra-native-owner-fixture-dynamic-{}",
            crate::hex(&nonce)
        ));
        mkdir(&root);
        let source = root.join("source");
        let home = root.join("home");
        let project = root.join("project");
        let state_dir = root.join("state");
        for p in [&source, &home, &project, &state_dir] {
            mkdir(p)
        }
        for p in ["vms", "worktrees", "cache"] {
            mkdir(&state_dir.join(p))
        }
        for p in ["rule-temp-a", "rule-temp-b"] {
            mkdir(&root.join(p))
        }
        let state = Arc::new(StateRoot::open(&state_dir, &source, &home).unwrap());
        let mut index = Index::load(&state, &home).unwrap();
        let key = index
            .add(&state, &home, &state_dir, project.to_str().unwrap())
            .unwrap();
        index.shared(&state, &key, true).unwrap();
        let store = Arc::new(
            VmStore::new(
                state.clone(),
                home.clone(),
                vec![source.clone()],
                skills,
                false,
            )
            .unwrap(),
        );
        let f = Self {
            root,
            home,
            project,
            state,
            store,
            key,
            registry_gate: Arc::new(RwLock::new(())),
        };
        f.git(&["init", "--quiet", "--template="]);
        write(&f.project.join("public"), b"base");
        write(&f.project.join(".lyraignore"), b"hidden.txt\n");
        write(&f.project.join("hidden.txt"), b"synthetic ignored");
        write(&f.project.join(".env"), b"synthetic excluded");
        f.git(&["add", "--", "."]);
        f.git(&[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "-m",
            "synthetic fixture only",
        ]);
        f.vm(A, "read-write");
        f.vm(B, "read-only");
        f
    }
    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("/usr/bin/git")
            .current_dir(&self.project)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &self.home)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_TERMINAL_PROMPT", "0")
            .args([
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "protocol.file.allow=never",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "synthetic local Git failed");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }
    fn vm(&self, name: &str, mode: &str) {
        let dir = self.state.path().join("vms").join(name);
        mkdir(&dir);
        // Synthetic geometry files only, no guest process, no image download.
        for (leaf, backing) in [("base.qcow2", false), ("overlay.qcow2", true)] {
            let mut cmd = Command::new("qemu-img");
            cmd.current_dir(&dir).args(["create", "-q", "-f", "qcow2"]);
            if backing {
                cmd.args(["-F", "qcow2", "-b", "base.qcow2"]);
            }
            assert!(cmd.args([leaf, "6G"]).status().unwrap().success());
            fs::set_permissions(
                dir.join(leaf),
                fs::Permissions::from_mode(if backing { 0o600 } else { 0o400 }),
            )
            .unwrap();
        }
        write(
            &dir.join("image.json"),
            &serde_json::to_vec(
                &json!({"verified_sha256":disk_provision::release().unwrap().1,"disk_gib":6}),
            )
            .unwrap(),
        );
        let shares=self.store.approve_shares(&json!([{"key":self.key,"mode":mode,"filters":{"gitignore":false,"lyraignore":true,"private":true}}])).unwrap();
        let stage = dir.join("mount-update-fixture");
        mkdir(&stage);
        let seed = stage.join("seed-data");
        mkdir(&seed);
        write(&stage.join("shares.json"), &shares_bytes(&shares));
        write(&stage.join("seed.iso"), b"synthetic seed");
        for n in ["meta-data", "user-data", "network-config"] {
            write(&seed.join(n), b"synthetic")
        }
        write(
            &seed.join("lyra-shares.json"),
            &serde_json::to_vec(&json!([shares[0].guest()])).unwrap(),
        );
        self.state
            .mount_commit(name, "mount-update-fixture", true, None)
            .unwrap();
    }
    fn authority(&self, name: &str, gen: [u8; 16], temp: &str) -> DynamicMountAuthority {
        let record = self.store.load(name).unwrap();
        let launch = LaunchMountPlan::capture(&self.store, &record, &self.home).unwrap();
        DynamicMountAuthority::new(
            self.store.clone(),
            launch,
            gen,
            &self.root.join(temp),
            self.registry_gate.clone(),
        )
        .unwrap()
    }
    fn start(
        &self,
        name: &str,
        gen: [u8; 16],
        temp: &str,
    ) -> (DynamicRawWorker<DynamicMountAuthority>, UnixStream) {
        let server = self.authority(name, gen, temp).into_server().unwrap();
        let (host, peer) = UnixStream::pair().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        (server.start(host).unwrap(), peer)
    }
    fn checkout(&self, id: &str, vm: &str) -> ([u8; 16], PathBuf) {
        let name = format!("lyra-wt-{id}-project");
        let path = self.state.path().join("worktrees").join(&name);
        let commit = self.git(&["rev-parse", "HEAD"]);
        self.git(&[
            "worktree",
            "add",
            "--detach",
            "--quiet",
            path.to_str().unwrap(),
            &commit,
        ]);
        let m = fs::symlink_metadata(&path).unwrap();
        let row = json!({"project":self.key,"source":self.key,"name":name,"commit":commit,"identity":[m.dev(),m.ino()],"vms":[vm]});
        let _gate = self.registry_gate.write().unwrap();
        worktrees::update(
            &self.state,
            id,
            vm,
            &serde_json::to_vec(&row).unwrap(),
            true,
        )
        .unwrap();
        (
            crate::hex(&Sha256::digest(path.as_os_str().as_bytes())[..8])
                .as_bytes()
                .try_into()
                .unwrap(),
            path,
        )
    }
    fn revoke(&self, id: &str) {
        // Same short owner gate as the live synthetic FixtureCheckout.
        // Tests injecting an out-of-band lost registry deliberately bypass
        // this gate and must fail closed instead of certifying retirement.
        let _gate = self.registry_gate.write().unwrap();
        let raw = self.state.read("worktrees.json").unwrap().unwrap();
        let mut rows = worktrees::load(&self.state).unwrap();
        rows.get_mut(id).unwrap()["vms"] = json!([]);
        self.state
            .publish_worktrees(
                Some(&raw),
                &crate::projects::ascii_pretty(&Value::Object(rows)).unwrap(),
            )
            .unwrap();
    }
    fn req(&self, generation: [u8; 16], key: [u8; 16]) -> RawAttachRequest {
        RawAttachRequest {
            generation,
            key,
            verified_base: [self.key.as_bytes().try_into().unwrap()]
                .into_iter()
                .collect(),
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
fn exchange(peer: &mut UnixStream, key: [u8; 16], body: &[u8]) -> io::Result<Vec<u8>> {
    peer.write_all(&key)?;
    peer.write_all(&(body.len() as u32).to_le_bytes())?;
    peer.write_all(body)?;
    let mut h = [0; 4];
    peer.read_exact(&mut h)?;
    let n = u32::from_le_bytes(h) as usize;
    assert!(n <= 256 * 1024);
    let mut b = vec![0; n];
    peer.read_exact(&mut b)?;
    Ok(b)
}
fn catalog(peer: &mut UnixStream, refresh: bool) -> Value {
    serde_json::from_slice(&exchange(peer, [0; 16], if refresh { &[1] } else { &[] }).unwrap())
        .unwrap()
}
fn packet(op: u32, node: u64, body: &[u8]) -> Vec<u8> {
    let mut p = vec![0; 40 + body.len()];
    let n = p.len() as u32;
    p[..4].copy_from_slice(&n.to_le_bytes());
    p[4..8].copy_from_slice(&op.to_le_bytes());
    p[8..16].copy_from_slice(&99u64.to_le_bytes());
    p[16..24].copy_from_slice(&node.to_le_bytes());
    p[24..28].copy_from_slice(&1000u32.to_le_bytes());
    p[28..32].copy_from_slice(&1000u32.to_le_bytes());
    p[40..].copy_from_slice(body);
    p
}
fn action(peer: &mut UnixStream, key: [u8; 16], op: u32, node: u64, body: &[u8]) -> Vec<u8> {
    exchange(peer, key, &packet(op, node, body)).unwrap()
}
fn okay(r: &[u8]) -> &[u8] {
    assert_eq!(i32::from_le_bytes(r[4..8].try_into().unwrap()), 0);
    &r[16..]
}
fn value(r: &[u8]) -> u64 {
    u64::from_le_bytes(okay(r)[..8].try_into().unwrap())
}
fn body(fh: u64, n: u32) -> Vec<u8> {
    let mut b = vec![0; 40];
    b[..8].copy_from_slice(&fh.to_le_bytes());
    b[16..20].copy_from_slice(&n.to_le_bytes());
    b
}
fn read_file(peer: &mut UnixStream, key: [u8; 16]) -> Vec<u8> {
    let node = value(&action(peer, key, 1, 1, b"public\0"));
    let fh = value(&action(peer, key, 14, node, &0u32.to_le_bytes()));
    let result = okay(&action(peer, key, 15, 0, &body(fh, 99))).to_vec();
    okay(&action(peer, key, 18, 0, &fh.to_le_bytes()));
    result
}
fn readwrite(peer: &mut UnixStream, key: [u8; 16]) -> u64 {
    let node = value(&action(peer, key, 1, 1, b"public\0"));
    value(&action(peer, key, 14, node, &2u32.to_le_bytes()))
}
fn put(peer: &mut UnixStream, key: [u8; 16], fh: u64, bytes: &[u8]) {
    let mut w = body(fh, bytes.len() as u32);
    w.extend(bytes);
    okay(&action(peer, key, 16, 0, &w));
}
#[test]
fn actual_git_two_vm_dynamic_attach_exact_mode_and_revocation() {
    let f = Fixture::new();
    let (mut a, mut pa) = f.start(A, GEN_A, "rule-temp-a");
    let (mut b, mut pb) = f.start(B, GEN_B, "rule-temp-b");
    let base: [u8; 16] = f.key.as_bytes().try_into().unwrap();
    for p in [&mut pa, &mut pb] {
        assert_eq!(catalog(p, false)["shares"].as_array().unwrap().len(), 1)
    }
    let existing = readwrite(&mut pa, base);
    let id_a = "a".repeat(32);
    let id_b = "b".repeat(32);
    let (ka, path_a) = f.checkout(&id_a, A);
    let (kb, path_b) = f.checkout(&id_b, B);
    assert_ne!(ka, kb);
    assert_eq!(
        catalog(&mut pa, true)["shares"].as_array().unwrap().len(),
        1
    );
    assert!(a.attach(&f.req(GEN_A, kb)).is_err());
    assert!(b.attach(&f.req(GEN_B, ka)).is_err());
    assert!(a.attach(&f.req(GEN_B, ka)).is_err());
    let mut no = f.req(GEN_A, ka);
    no.verified_base.clear();
    assert!(a.attach(&no).is_err());
    assert_eq!(a.attach(&f.req(GEN_A, ka)).unwrap(), Attachment::Added);
    assert_eq!(b.attach(&f.req(GEN_B, kb)).unwrap(), Attachment::Added);
    assert_eq!(
        a.attach(&f.req(GEN_A, ka)).unwrap(),
        Attachment::AlreadyAttached
    );
    for (p, key, writable) in [(&mut pa, ka, true), (&mut pb, kb, false)] {
        let v = catalog(p, true);
        let rows = v["shares"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1]["key"], std::str::from_utf8(&key).unwrap());
        assert_eq!(rows[1]["writable"], writable);
        for name in [b".git\0".as_slice(), b".env\0", b"hidden.txt\0"] {
            let r = action(p, key, 1, 1, name);
            assert_eq!(i32::from_le_bytes(r[4..8].try_into().unwrap()), -2);
        }
    }
    // Same physical base, independent per-VM FUSE namespaces. Old handle
    // remains live across attach; base write is visible to the other VM.
    assert_eq!(
        okay(&action(&mut pa, base, 15, 0, &body(existing, 99))),
        b"base"
    );
    put(&mut pa, base, existing, b"BASE");
    okay(&action(&mut pa, base, 25, 0, &existing.to_le_bytes()));
    assert_eq!(read_file(&mut pb, base), b"BASE");
    assert_eq!(read_file(&mut pa, ka), b"base");
    assert_eq!(read_file(&mut pb, kb), b"base");
    let w = readwrite(&mut pa, ka);
    put(&mut pa, ka, w, b"AAAA");
    okay(&action(&mut pa, ka, 25, 0, &w.to_le_bytes()));
    assert_eq!(fs::read(path_a.join("public")).unwrap(), b"AAAA");
    assert_eq!(fs::read(path_b.join("public")).unwrap(), b"base");
    assert_eq!(fs::read(f.project.join("public")).unwrap(), b"BASE");
    let node = value(&action(&mut pb, kb, 1, 1, b"public\0"));
    let e = action(&mut pb, kb, 14, node, &2u32.to_le_bytes());
    assert_eq!(i32::from_le_bytes(e[4..8].try_into().unwrap()), -30);
    // Certified registry revoke tombstones only that checkout; all old
    // keys deny with a complete ordinary FUSE response, not transport loss.
    put(&mut pa, ka, w, b"LOST");
    f.revoke(&id_a);
    a.verify_now().unwrap();
    assert_eq!(
        catalog(&mut pa, true)["shares"].as_array().unwrap().len(),
        1
    );
    let response = action(&mut pa, ka, 25, 0, &w.to_le_bytes());
    assert_eq!(i32::from_le_bytes(response[4..8].try_into().unwrap()), -13);
    assert_eq!(
        okay(&action(&mut pa, base, 15, 0, &body(existing, 99))),
        b"BASE"
    );
    assert!(a.attach(&f.req(GEN_A, ka)).is_err());
    assert_eq!(read_file(&mut pa, base), b"BASE");
    assert_eq!(fs::read(path_a.join("public")).unwrap(), b"AAAA");
    let _ = a.close();
    assert!(b.verify_now().is_ok());
    assert_eq!(read_file(&mut pb, kb), b"base");
    // Replacement with another directory never adopts the new inode.
    fs::rename(&path_b, f.root.join("old-b")).unwrap();
    mkdir(&path_b);
    write(&path_b.join("public"), b"bad");
    assert!(b.verify_now().is_err());
    assert!(exchange(&mut pb, kb, &packet(1, 1, b"public\0")).is_err());
    let _ = b.close();
    assert_eq!(fs::read(path_b.join("public")).unwrap(), b"bad");
}
#[test]
fn stale_prepared_receipt_cannot_publish_after_registry_addition() {
    let f = Fixture::new();
    let mut authority = f.authority(A, GEN_A, "rule-temp-a");
    let previous = identities(&authority.attached).unwrap();
    let (ka, _) = f.checkout(&"c".repeat(32), A);
    let prepared = authority
        .prepare(&previous, &f.req(GEN_A, ka))
        .unwrap()
        .unwrap();
    let added = prepared.permit.added.clone();
    let (_kb, _) = f.checkout(&"d".repeat(32), B);
    assert!(authority
        .commit(&previous, &added, prepared.permit)
        .is_err());
    assert!(authority.verify(&previous).is_ok());
    // Unrelated registry addition didn't authorize any attachment or
    // stale receipt replay; a completely fresh owner plan is required.
    let new = authority
        .prepare(&previous, &f.req(GEN_A, ka))
        .unwrap()
        .unwrap();
    authority.commit(&previous, &added, new.permit).unwrap();
    let mut current = previous;
    current.push(added);
    authority.verify(&current).unwrap();
}

#[test]
fn whole_registry_disappearance_remains_fatal_after_attachment() {
    let f = Fixture::new();
    let (mut worker, mut peer) = f.start(A, GEN_A, "rule-temp-a");
    assert_eq!(catalog(&mut peer, false)["fixture_revocation"], true);
    let (key, _) = f.checkout(&"a".repeat(32), A);
    worker.attach(&f.req(GEN_A, key)).unwrap();
    assert_eq!(
        catalog(&mut peer, true)["shares"].as_array().unwrap().len(),
        2
    );
    let raw = f.state.read("worktrees.json").unwrap().unwrap();
    fs::remove_file(f.state.path().join("worktrees.json")).unwrap();
    assert!(worker.verify_now().is_err());
    assert!(exchange(&mut peer, key, &packet(1, 1, b"public\0")).is_err());
    f.state.publish_worktrees(None, &raw).unwrap();
    assert!(worker.verify_now().is_err());
    let _ = worker.close();
}

#[test]
fn actual_skill_registry_and_dynamic_checkout_share_exact_worker_without_cross_retirement() {
    use lyra_runtime_core::skill_view::SKILL_KEY;
    let f = Fixture::new_with_skills(true);
    let (stamp, installed) = f.state.fixture_skill_install_checked().unwrap();
    let (_, enabled) = f
        .state
        .fixture_skill_action_checked(&stamp, "enable", &installed)
        .unwrap();
    let record = f.store.load(A).unwrap();
    let launch = || LaunchMountPlan::capture(&f.store, &record, &f.home).unwrap();
    assert!(DynamicMountAuthority::new(
        f.store.clone(),
        launch(),
        GEN_A,
        &f.root.join("rule-temp-a"),
        f.registry_gate.clone()
    )
    .is_err());
    let auth = || {
        DynamicMountAuthority::open(
            f.store.clone(),
            launch(),
            GEN_A,
            &f.root.join("rule-temp-a"),
            None,
            f.registry_gate.clone(),
            true,
        )
        .unwrap()
    };
    assert!(auth().into_server().is_err());
    let view = f.state.native_fixture_skill_view(stamp).unwrap();
    let server = auth().into_server_with_skill(Some(view)).unwrap();
    let (host, mut peer) = UnixStream::pair().unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let mut worker = server.start(host).unwrap();
    let base: [u8; 16] = f.key.as_bytes().try_into().unwrap();
    let initial = catalog(&mut peer, false);
    assert_eq!(
        initial["fixture_required"],
        json!([f.key, "0000000000000001"])
    );
    assert_eq!(initial["shares"].as_array().unwrap().len(), 2);
    let bh = readwrite(&mut peer, base);
    let skill_fd = |p: &mut UnixStream| {
        let dir = value(&action(p, SKILL_KEY, 1, 1, b"native-skill-fixture\0"));
        let leaf = value(&action(p, SKILL_KEY, 1, dir, b"asset.bin\0"));
        value(&action(p, SKILL_KEY, 14, leaf, &0u32.to_le_bytes()))
    };
    let sh = skill_fd(&mut peer);
    assert_eq!(
        okay(&action(&mut peer, SKILL_KEY, 15, 0, &body(sh, 99))),
        b"fixture\0\xffbinary"
    );
    let id = "e".repeat(32);
    let (key, path) = f.checkout(&id, A);
    assert_eq!(
        worker.attach(&f.req(GEN_A, key)).unwrap(),
        Attachment::Added
    );
    let rows = catalog(&mut peer, true);
    assert_eq!(rows["fixture_required"], initial["fixture_required"]);
    assert_eq!(rows["shares"][1]["key"], "0000000000000001");
    assert_eq!(rows["shares"][2]["key"], std::str::from_utf8(&key).unwrap());
    let ch = readwrite(&mut peer, key);
    put(&mut peer, key, ch, b"LOST");
    let (_, disabled) = f
        .state
        .fixture_skill_action_checked(&stamp, "disable", &enabled)
        .unwrap();
    let response = action(&mut peer, SKILL_KEY, 15, 0, &body(sh, 99));
    assert_eq!(i32::from_le_bytes(response[4..8].try_into().unwrap()), -2);
    assert_eq!(
        okay(&action(&mut peer, base, 15, 0, &body(bh, 99))),
        b"base"
    );
    assert_eq!(okay(&action(&mut peer, key, 15, 0, &body(ch, 99))), b"LOST");
    let (_, enabled) = f
        .state
        .fixture_skill_action_checked(&stamp, "enable", &disabled)
        .unwrap();
    let new_sh = skill_fd(&mut peer);
    f.revoke(&id);
    worker.verify_now().unwrap();
    let rows = catalog(&mut peer, true);
    assert_eq!(rows, initial);
    let response = action(&mut peer, key, 25, 0, &ch.to_le_bytes());
    assert_eq!(i32::from_le_bytes(response[4..8].try_into().unwrap()), -13);
    assert_eq!(fs::read(path.join("public")).unwrap(), b"base");
    assert_eq!(
        okay(&action(&mut peer, SKILL_KEY, 15, 0, &body(new_sh, 99))),
        b"fixture\0\xffbinary"
    );
    assert_eq!(
        okay(&action(&mut peer, base, 15, 0, &body(bh, 99))),
        b"base"
    );
    assert!(worker.attach(&f.req(GEN_A, key)).is_err());
    let _ = worker.close();
    let (_, disabled) = f
        .state
        .fixture_skill_action_checked(&stamp, "disable", &enabled)
        .unwrap();
    let (_, removed) = f
        .state
        .fixture_skill_action_checked(&stamp, "remove", &disabled)
        .unwrap();
    assert!(!removed.present());
}
