use super::*;
use crate::{
    owner::vm_store::{shares_bytes, Share},
    projects::Index,
    state::StateRoot,
};
use serde_json::Value;
use std::io::{BufRead, BufReader};

use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
const VM: &str = "lyra-qemu-fixture-fixed-shell";
const REQ: &str = "11111111111111111111111111111111";
const TOKEN: &str = "22222222222222222222222222222222";

const SESSION: &str = "synthetic-fixed-shell-auth";
struct Auth(Mutex<bool>);
impl PaseoShellAuthority for Auth {
    fn with_authenticated_shell<T>(&self, presented: &str, f: impl FnOnce() -> T) -> Option<T> {
        let active = self.0.lock().unwrap();
        if *active && presented == SESSION {
            Some(f())
        } else {
            None
        }
    }
}
fn authorize<'a>(
    lock: &'a Mutex<()>,
    bridge: &'a Bridge,
    scope: &'a FixtureBridgeScope,
    broker: &'a FixedBroker,
    approval: &str,
    allow: bool,
) -> Result<FixedClaim<'a>> {
    FixedAdmission {
        transition: lock,
        bridge,
        scope,
        broker,
    }
    .claim(&Auth(Mutex::new(true)), SESSION, approval, allow)
    .unwrap()
}
struct Fixture {
    dir: PathBuf,
    scope: FixtureBridgeScope,
}
fn mkdir(path: &Path) {
    fs::create_dir(path).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap()
}
fn write(path: &Path, data: &[u8]) {
    fs::write(path, data).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap()
}
impl Fixture {
    fn new() -> Self {
        let mut nonce = [0u8; 16];
        getrandom::getrandom(&mut nonce).unwrap();
        let dir = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "lyra-native-owner-fixture-fixed-shell-{}",
            crate::hex(&nonce)
        ));
        mkdir(&dir);
        let home = dir.join("home");
        let source = dir.join("source");
        let state_dir = dir.join("state");
        let project = dir.join("project");
        for p in [&home, &source, &state_dir, &project] {
            mkdir(p)
        }
        let state = Arc::new(StateRoot::open(&state_dir, &source, &home).unwrap());
        mkdir(&state_dir.join("vms"));
        let vm = state_dir.join("vms").join(VM);
        mkdir(&vm);
        let mut index = Index::load(&state, &home).unwrap();
        let key = index
            .add(&state, &home, &state_dir, project.to_str().unwrap())
            .unwrap();
        let p = index.projects.iter().find(|p| p.key == key).unwrap();
        let share=Share::from_saved(json!({"key":key,"path":project,"device":p.identity[0],"inode":p.identity[1],"mode":"read-write","filters":{"gitignore":false,"lyraignore":false,"private":true}})).unwrap();
        let stage = vm.join("mount-update-fixture");
        mkdir(&stage);
        let seed = stage.join("seed-data");
        mkdir(&seed);
        write(
            &stage.join("shares.json"),
            &shares_bytes(std::slice::from_ref(&share)),
        );
        write(&stage.join("seed.iso"), b"synthetic fixture only");
        for name in ["meta-data", "user-data", "network-config"] {
            write(&seed.join(name), b"fixture")
        }
        write(
            &seed.join("lyra-shares.json"),
            &serde_json::to_vec(&json!([share.guest()])).unwrap(),
        );
        let revision = state
            .mount_commit(VM, "mount-update-fixture", true, None)
            .unwrap();
        let scope = FixtureBridgeScope::from_admitted(state, &home, VM, &revision, &key).unwrap();
        Self { dir, scope }
    }
    fn pending(&self, command: &str) -> (Bridge, UnixStream) {
        let (host, peer) = UnixStream::pair().unwrap();
        let b = Bridge::from_owner_stream(host).unwrap();
        let v = json!({"id":REQ,"project":self.scope.project,"cwd":".","command":command,"approval":TOKEN});
        assert!(b.owner_offer(
            &CString::new(REQ).unwrap(),
            &CString::new(TOKEN).unwrap(),
            &CString::new(serde_json::to_vec(&v).unwrap()).unwrap()
        ));
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        (b, peer)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}
fn broker() -> FixedBroker {
    let binary = std::env::var("LYRA_FIXED_SHELL_TEST_RUNTIME")
        .expect("synthetic broker fixture requires existing built shell host path");
    FixedBroker::from_runtime_assets(&PathBuf::from(binary)).unwrap()
}
fn response(peer: UnixStream) -> Value {
    let mut line = String::new();
    assert!(BufReader::new(peer).read_line(&mut line).unwrap() > 0);
    serde_json::from_str(&line).unwrap()
}
#[test]
fn frame_bounds_exact_output_cancel_timeout_and_prompt() {
    fn frame(tag: u8, data: &[u8]) -> Vec<u8> {
        let mut r = vec![tag];
        r.extend((data.len() as u32).to_be_bytes());
        r.extend(data);
        r
    }
    for (wire, ok) in [
        (
            [
                frame(1, &OUTPUT[..9]),
                frame(1, &OUTPUT[9..]),
                frame(3, &[0]),
            ]
            .concat(),
            true,
        ),
        ([frame(1, OUTPUT), frame(3, &[124])].concat(), false),
        ([frame(2, b"unexpected"), frame(3, &[0])].concat(), false),
        ([frame(1, b"unexpected"), frame(3, &[0])].concat(), false),
        (vec![1, 0, 1, 0, 1], false),
        (frame(3, &[0, 0]), false),
    ] {
        let (mut a, mut b) = UnixStream::pair().unwrap();
        for byte in wire {
            b.write_all(&[byte]).unwrap();
        }
        drop(b);
        assert_eq!(
            result(&mut a, Instant::now() + Duration::from_secs(1), &|| false).is_ok(),
            ok
        );
    }
    let (mut a, _b) = UnixStream::pair().unwrap();
    assert!(
        result(&mut a, Instant::now() + Duration::from_millis(30), &|| {
            false
        })
        .is_err()
    );
    assert!(result(&mut a, Instant::now() + Duration::from_secs(1), &|| true).is_err());
    let p = json!({"id":1,"workspace":"abc","cwd":"/workspace","command":COMMAND});
    assert_eq!(
        prompt_id(&serde_json::to_vec(&p).unwrap(), "abc").unwrap(),
        1
    );
    assert!(prompt_id(&serde_json::to_vec(&p).unwrap(), "bad").is_err());
}
#[test]
#[ignore = "actual existing Mac sandboxed shell broker, synthetic temp root only"]
fn real_basic_broker_deny_once_stale_lost_and_exact_witness() {
    let broker = broker();
    let f = Fixture::new();
    let lock = Mutex::new(());
    let (b, p) = f.pending(COMMAND);
    assert!(authorize(&lock, &b, &f.scope, &broker, "invalid", true).is_err());
    let claim = authorize(&lock, &b, &f.scope, &broker, TOKEN, false).unwrap();
    assert!(authorize(&lock, &b, &f.scope, &broker, TOKEN, true).is_err());
    claim.run().unwrap();
    assert_eq!(response(p)["exit"], 126);
    absent(&f.scope).unwrap();
    let (b, p) = f.pending("echo arbitrary");
    assert!(authorize(&lock, &b, &f.scope, &broker, TOKEN, true).is_err());
    drop(p);
    b.owner_close();
    let (b, p) = f.pending(COMMAND);
    let claim = authorize(&lock, &b, &f.scope, &broker, TOKEN, true).unwrap();
    assert!(authorize(&lock, &b, &f.scope, &broker, TOKEN, true).is_err());
    claim.run().unwrap();
    let r = response(p);
    assert_eq!(r["exit"], 0);
    assert_eq!(r["stdout"], std::str::from_utf8(OUTPUT).unwrap());
    checked_witness(&f.scope).unwrap();
    let original = stamp(&fs::symlink_metadata(witness_path(&f.scope).unwrap()).unwrap());
    let (b, p) = f.pending(COMMAND);
    authorize(&lock, &b, &f.scope, &broker, TOKEN, true)
        .unwrap()
        .run()
        .unwrap();
    assert_eq!(response(p)["exit"], 126);
    assert_eq!(
        stamp(&fs::symlink_metadata(witness_path(&f.scope).unwrap()).unwrap()),
        original
    );
    // Closed native transport cancels before any broker call. No retry.
    let g = Fixture::new();
    let (b, p) = g.pending(COMMAND);
    let claim = authorize(&lock, &b, &g.scope, &broker, TOKEN, true).unwrap();
    drop(p);
    b.owner_close();
    assert!(claim.run().is_err());
    absent(&g.scope).unwrap();
    // A changed project root after claim never passes fresh scope check.
    let h = Fixture::new();
    let (b, p) = h.pending(COMMAND);
    let claim = authorize(&lock, &b, &h.scope, &broker, TOKEN, true).unwrap();
    fs::rename(&h.scope.root, h.dir.join("old-project")).unwrap();
    mkdir(&h.scope.root);
    claim.run().unwrap();
    assert_eq!(response(p)["exit"], 126);
    assert!(!h.scope.root.join(WITNESS).exists());
    assert!(!h.dir.join("old-project").join(WITNESS).exists());
    // Unfinished ticket cannot restore/replay stale pending state.
    let j = Fixture::new();
    let (b, _p) = j.pending(COMMAND);
    let claim = authorize(&lock, &b, &j.scope, &broker, TOKEN, true).unwrap();
    drop(claim);
    assert_eq!(b.owner_state(), OwnerBridgeState::Closed);
    absent(&j.scope).unwrap();
}

#[test]
#[ignore = "actual existing Mac sandboxed shell broker, synthetic auth and lost response"]
fn revoked_current_session_and_lost_reply_do_not_replay() {
    use super::super::FixtureDesktopSession;
    use crate::desktop_authority::{BrowserHeaders, LocalGate};
    let broker = broker();
    let active = broker.begin().unwrap();
    assert!(broker.begin().is_err());
    drop(active);
    let f = Fixture::new();
    let lock = Mutex::new(());
    let (b, p) = f.pending(COMMAND);
    let gate = LocalGate::new(8765).unwrap();
    let desktop = gate
        .desktop("/api/paseo-command", Some(b"127.0.0.1:8765"), None)
        .unwrap();
    let auth = FixtureDesktopSession::new(&gate).unwrap();
    let permitted = || {
        gate.owner(
            "/api/project",
            &BrowserHeaders {
                host: Some(b"127.0.0.1:8765"),
                origin: Some(b"http://127.0.0.1:8765"),
                browser: Some(b"synthetic-browser"),
                owner: Some(b"synthetic-owner"),
            },
            b"synthetic-browser",
            b"synthetic-owner",
        )
        .unwrap()
    };
    let shell = auth.authorized(&desktop);
    let session = || {
        let issued = auth.issue(permitted()).unwrap();
        let (_, paired) = auth
            .pair(&desktop, issued["code"].as_str().unwrap())
            .unwrap();
        paired["session"].as_str().unwrap().to_owned()
    };
    let token = session();
    let a = FixedAdmission {
        transition: &lock,
        bridge: &b,
        scope: &f.scope,
        broker: &broker,
    };
    assert!(a.claim(&shell, "wrong", TOKEN, true).is_none());
    auth.revoke(permitted()).unwrap();
    assert!(a.claim(&shell, &token, TOKEN, true).is_none());
    absent(&f.scope).unwrap();
    let token = session();
    let c = a.claim(&shell, &token, TOKEN, true).unwrap().unwrap();
    // Revocation after short admitted claim cannot retroactively revoke a
    // previously admitted fixed operation (existing semantics).
    auth.revoke(permitted()).unwrap();
    drop(p);
    assert!(c.run().is_err());
    checked_witness(&f.scope).unwrap();
    assert_eq!(b.owner_state(), OwnerBridgeState::Closed);
    assert!(a.claim(&shell, &token, TOKEN, true).is_none());
}

#[test]
#[ignore = "forced death of a disposable existing Mac broker before any command authorization"]
fn abnormal_broker_death_poison_is_sticky_and_never_accepted() {
    let broker = broker();
    let f = Fixture::new();
    let spec = serde_json::to_string(&json!({f.scope.project.as_str():f.scope.root})).unwrap();
    let mut child = BrokerChild {
        child: Command::new(&broker.path)
            .args(["--roots-json", &spec, "/bin/bash", "8"])
            .env_clear()
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .env("HOME", &f.scope.home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
        broker: &broker,
        transport: None,
        finished: false,
    };
    let mut out = child.child.stdout.take().unwrap();
    let (path, dir_stat, socket_stat) =
        socket_path(&line(&mut out, Instant::now() + Duration::from_secs(3), &|| false).unwrap())
            .unwrap();
    child.transport = Some(path.clone());
    // No command or Basic authorization has been sent; this fault cannot
    // cause a sandboxed command group to exist.
    child.child.kill().unwrap();
    drop(out);
    assert!(child.finish().is_err());
    assert!(broker.poisoned());
    assert!(broker.verify().is_err());
    assert!(child.child.try_wait().unwrap().is_some());
    let (b, p) = f.pending(COMMAND);
    let lock = Mutex::new(());
    assert!(authorize(&lock, &b, &f.scope, &broker, TOKEN, true).is_err());
    assert_eq!(b.owner_state(), OwnerBridgeState::Closed);
    drop(p);
    absent(&f.scope).unwrap();
    // Fault harness cleanup only; pin exact independent disposable socket
    // and directory identities, never claim shell group cleanup or sweep.
    let parent = path.parent().unwrap();
    if let Ok(meta) = fs::symlink_metadata(&path) {
        assert_eq!(stamp(&meta), socket_stat);
        assert_eq!(stamp(&fs::symlink_metadata(parent).unwrap()), dir_stat);
        fs::remove_file(&path).unwrap();
        fs::remove_dir(parent).unwrap();
    }
}
