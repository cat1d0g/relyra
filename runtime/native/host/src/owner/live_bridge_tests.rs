//! All test state and socket endpoints are disposable; no executable, VM,
//! provider, actual owner session, external network or guest command invoked.
use super::*;
use crate::owner::vm_store::shares_bytes;
use std::{
    io::{BufRead, BufReader, Write},
    os::unix::fs::PermissionsExt,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;

const VM: &str = "lyra-qemu-fixture-approval";
const REQUEST: &str = "11111111111111111111111111111111";
const OTHER: &str = "22222222222222222222222222222222";
const SESSION: &str = "synthetic-shell-owner-session";

fn mkdir(path: &Path) {
    fs::create_dir(path).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}
fn write(path: &Path, contents: &[u8]) {
    fs::write(path, contents).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}
struct TestRoot {
    root: PathBuf,
    home: PathBuf,
    project: PathBuf,
    state: Arc<StateRoot>,
    key: String,
    revision: String,
}
impl TestRoot {
    fn new() -> Self {
        let mut nonce = [0u8; 16];
        getrandom::getrandom(&mut nonce).unwrap();
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "lyra-native-owner-fixture-approval-{}",
            crate::hex(&nonce)
        ));
        mkdir(&root);
        let home = root.join("home");
        let source = root.join("source");
        let state_dir = root.join("state");
        let project = root.join("approved-project");
        for p in [&home, &source, &state_dir, &project] {
            mkdir(p);
        }
        mkdir(&state_dir.join("vms"));
        let vm = state_dir.join("vms").join(VM);
        mkdir(&vm);
        let state = Arc::new(StateRoot::open(&state_dir, &source, &home).unwrap());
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
        // Existing checked Rust publisher creates the actual revision; these
        // are intentionally synthetic metadata bytes, never booted as a VM.
        write(
            &stage.join("shares.json"),
            &shares_bytes(std::slice::from_ref(&share)),
        );
        write(&stage.join("seed.iso"), b"synthetic metadata fixture only");
        write(&seed.join("meta-data"), b"fixture");
        write(&seed.join("user-data"), b"fixture");
        write(&seed.join("network-config"), b"fixture");
        write(
            &seed.join("lyra-shares.json"),
            &serde_json::to_vec(&json!([share.guest()])).unwrap(),
        );
        let revision = state
            .mount_commit(VM, "mount-update-fixture", true, None)
            .unwrap();
        Self {
            root,
            home,
            project,
            state,
            key,
            revision,
        }
    }
    fn scope(&self) -> FixtureBridgeScope {
        FixtureBridgeScope::from_admitted(
            self.state.clone(),
            &self.home,
            VM,
            &self.revision,
            &self.key,
        )
        .unwrap()
    }
    fn start(&self) -> (FixtureBridgeResource, Peer) {
        let (host, peer) = UnixStream::pair().unwrap();
        (
            FixtureBridgeResource::start(self.scope(), host).unwrap(),
            Peer::new(peer),
        )
    }
    fn request(&self, which: &str) -> Value {
        json!({"id":which,"project":self.key,"cwd":".","command":MOCK})
    }
}
impl Drop for TestRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
struct Peer {
    tx: UnixStream,
    rx: BufReader<UnixStream>,
}
impl Peer {
    fn new(tx: UnixStream) -> Self {
        tx.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let rx = BufReader::new(tx.try_clone().unwrap());
        Self { tx, rx }
    }
    fn send(&mut self, v: Value) {
        let mut raw = serde_json::to_vec(&v).unwrap();
        raw.push(b'\n');
        self.tx.write_all(&raw).unwrap();
    }
    fn receive(&mut self) -> Value {
        let mut line = String::new();
        assert!(self.rx.read_line(&mut line).unwrap() > 0);
        serde_json::from_str(&line).unwrap()
    }
}
// Synthetic current session only: validates scope and holds its revocation
// lock across the callback, like the existing authenticated Paseo owner.
// This type is never linked into the native owner or packaged for deployment.
struct Auth(Mutex<Option<(&'static str, &'static str)>>);
impl Auth {
    fn shell() -> Self {
        Self(Mutex::new(Some((SESSION, "shell"))))
    }
    fn revoke(&self) {
        *self.0.lock().unwrap() = None;
    }
}
impl PaseoShellAuthority for Auth {
    fn with_authenticated_shell<T>(&self, presented: &str, f: impl FnOnce() -> T) -> Option<T> {
        let state = self.0.lock().unwrap();
        let (token, scope) = state.as_ref()?;
        if *scope == "shell"
            && presented.is_ascii()
            && bool::from(token.as_bytes().ct_eq(presented.as_bytes()))
        {
            Some(f())
        } else {
            None
        }
    }
}
fn pending(resource: &FixtureBridgeResource, auth: &Auth) -> Value {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let (status, v) = resource
            .desktop_operation(auth, SESSION, json!({"op":"poll"}))
            .unwrap();
        assert_eq!(status, 200);
        if let Some(p) = v["pending"].as_array().unwrap().first() {
            return p.clone();
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
}
fn answer(p: &Value, choice: &str) -> Value {
    json!({"op":"answer","vm":VM,"id":p["id"],"choice":choice})
}
fn assert_closed(resource: &FixtureBridgeResource) {
    let until = Instant::now() + Duration::from_secs(3);
    while !resource.closed() {
        assert!(Instant::now() < until);
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn exact_scope_auth_and_one_shot_allow_deny() {
    let f = TestRoot::new();
    let (mut r, mut peer) = f.start();
    let auth = Auth::shell();
    // Fragmented genuine guest framing. No token supplied by guest.
    let raw = serde_json::to_vec(&f.request(REQUEST)).unwrap();
    let middle = raw.len() / 2;
    peer.tx.write_all(&raw[..middle]).unwrap();
    thread::sleep(Duration::from_millis(25));
    peer.tx.write_all(&raw[middle..]).unwrap();
    peer.tx.write_all(b"\n").unwrap();
    assert_eq!(
        r.desktop_operation(&auth, "bad", json!({"op":"poll"}))
            .unwrap()
            .0,
        403
    );
    let lyra = Auth(Mutex::new(Some((SESSION, "lyra"))));
    assert_eq!(
        r.desktop_operation(&lyra, SESSION, json!({"op":"poll"}))
            .unwrap()
            .0,
        403
    );
    let p = pending(&r, &auth);
    assert_eq!(p["command"], MOCK);
    assert_eq!(p["root"], f.project.to_str().unwrap());
    assert_ne!(p["id"], REQUEST);
    assert!(r
        .desktop_operation(&auth, SESSION, answer(&p, "always"))
        .is_err());
    let mut wrong = answer(&p, "allow");
    wrong["vm"] = json!("lyra-qemu-other");
    assert!(r.desktop_operation(&auth, SESSION, wrong).is_err());
    assert_eq!(
        r.desktop_operation(&auth, "bad", answer(&p, "allow"))
            .unwrap()
            .0,
        403
    );
    peer.send(f.request(OTHER));
    let busy = peer.receive();
    assert_eq!(busy["id"], OTHER);
    assert_eq!(busy["exit"], 126);
    assert_eq!(
        r.desktop_operation(&auth, SESSION, answer(&p, "allow"))
            .unwrap(),
        (200, json!({"accepted":true}))
    );
    assert_eq!(
        peer.receive(),
        json!({"id":REQUEST,"stdout":"","stderr":"","exit":0,"truncated":false})
    );
    assert!(r
        .desktop_operation(&auth, SESSION, answer(&p, "allow"))
        .is_err());
    peer.send(f.request(OTHER));
    let second = pending(&r, &auth);
    assert_ne!(p["id"], second["id"]);
    assert!(r
        .desktop_operation(&auth, SESSION, answer(&p, "allow"))
        .is_err());
    auth.revoke();
    assert_eq!(
        r.desktop_operation(&auth, SESSION, answer(&second, "allow"))
            .unwrap()
            .0,
        403
    );
    // Synthetic authorized replacement session may deny, but not a revoked one.
    let auth = Auth::shell();
    r.desktop_operation(&auth, SESSION, answer(&second, "deny"))
        .unwrap();
    let denied = peer.receive();
    assert_eq!(denied["id"], OTHER);
    assert_eq!(denied["exit"], 126);
    assert_eq!(denied["stderr"], OWNER_DENY);
    r.close().unwrap();
    assert!(r.closed());
}

#[test]
fn real_tool_classes_and_guest_authority_fields_never_enter_mailbox() {
    let f = TestRoot::new();
    let (mut r, mut peer) = f.start();
    let auth = Auth::shell();
    for kind in [
        "mcp-call",
        "delegate",
        "delegate-model",
        "dispatch-list",
        "dispatch-status",
        "dispatch-cancel",
        "port-forward",
        "apply-changes",
    ] {
        let mut v = f.request(REQUEST);
        v["kind"] = json!(kind);
        peer.send(v);
        let reply = peer.receive();
        assert_eq!(reply["exit"], 126);
        assert_eq!(reply["stderr"], DENY);
    }
    for (field, val) in [
        ("command", json!("echo should-never-run")),
        ("cwd", json!("..")),
        ("project", json!("aaaaaaaaaaaaaaaa")),
        ("approval", json!(REQUEST)),
        ("prepared", json!({})),
        ("always", json!(true)),
    ] {
        let mut v = f.request(REQUEST);
        v[field] = val;
        peer.send(v);
        assert_eq!(peer.receive()["exit"], 126);
    }
    assert_eq!(
        r.desktop_operation(&auth, SESSION, json!({"op":"poll"}))
            .unwrap()
            .1,
        json!({"pending":[]})
    );
    r.close().unwrap();
}

#[test]
fn native_mount_and_project_identity_rechecked_before_claim() {
    let f = TestRoot::new();
    let (mut r, mut peer) = f.start();
    let auth = Auth::shell();
    peer.send(f.request(REQUEST));
    let p = pending(&r, &auth);
    fs::rename(&f.project, f.root.join("replaced-project")).unwrap();
    mkdir(&f.project);
    assert!(r
        .desktop_operation(&auth, SESSION, json!({"op":"poll"}))
        .is_err());
    r.desktop_operation(&auth, SESSION, answer(&p, "allow"))
        .unwrap();
    assert_eq!(peer.receive()["exit"], 126);
    assert!(
        FixtureBridgeScope::from_admitted(f.state.clone(), &f.home, VM, &f.revision, &f.key)
            .is_err()
    );
    r.close().unwrap();
}

#[test]
fn disconnect_oversize_malformed_and_close_join_fail_closed() {
    let f = TestRoot::new();
    let auth = Auth::shell();
    let (mut r, mut peer) = f.start();
    peer.send(f.request(REQUEST));
    let p = pending(&r, &auth);
    peer.tx.shutdown(std::net::Shutdown::Both).unwrap();
    assert_closed(&r);
    assert!(r
        .desktop_operation(&auth, SESSION, answer(&p, "allow"))
        .is_err());
    r.close().unwrap();
    let (mut r, mut peer) = f.start();
    let _ = peer.tx.write_all(&vec![b'x'; BRIDGE_REQUEST_BYTES + 1]);
    assert_closed(&r);
    r.close().unwrap();
    let (mut r, mut peer) = f.start();
    peer.tx
        .write_all(b"{\"id\":\"one\",\"id\":\"two\"}\n")
        .unwrap();
    assert_closed(&r);
    r.close().unwrap();
    let (mut r, _peer) = f.start();
    let start = Instant::now();
    r.close().unwrap();
    assert!(start.elapsed() < Duration::from_secs(2));
}

#[test]
fn two_concurrent_authenticated_answers_only_one_claims() {
    let f = TestRoot::new();
    let (r, mut peer) = f.start();
    let r = Arc::new(r);
    let auth = Arc::new(Auth::shell());
    peer.send(f.request(REQUEST));
    let p = pending(&r, &auth);
    let results = thread::scope(|s| {
        let a = s.spawn(|| r.desktop_operation(&*auth, SESSION, answer(&p, "allow")));
        let b = s.spawn(|| r.desktop_operation(&*auth, SESSION, answer(&p, "deny")));
        [a.join().unwrap(), b.join().unwrap()]
    });
    assert_eq!(results.iter().filter(|v| v.is_ok()).count(), 1);
    let receipt = peer.receive();
    assert_eq!(receipt["id"], REQUEST);
    assert!(matches!(receipt["exit"].as_i64(), Some(0 | 126)));
    let mut r = Arc::try_unwrap(r).ok().unwrap();
    r.close().unwrap();
}

#[test]
fn fixed_owner_transport_connect_rejects_replaced_or_symlink_socket() {
    let f = TestRoot::new();
    let auth = Auth::shell();
    let mut nonce = [0u8; 16];
    getrandom::getrandom(&mut nonce).unwrap();
    let directory = Path::new("/tmp")
        .canonicalize()
        .unwrap()
        .join(format!("lyra-qc-{}", crate::hex(&nonce)));
    mkdir(&directory);
    struct Clean(PathBuf);
    impl Drop for Clean {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _clean = Clean(directory.clone());
    let fd = File::open(&directory).unwrap();
    let wrong = File::open(&f.project).unwrap();
    assert!(FixtureBridgeResource::connect_paused(f.scope(), &wrong, &directory, None).is_err());
    let actual = directory.join("other.sock");
    let listener = std::os::unix::net::UnixListener::bind(&actual).unwrap();
    std::os::unix::fs::symlink(&actual, directory.join("host.sock")).unwrap();
    assert!(FixtureBridgeResource::connect_paused(f.scope(), &fd, &directory, None).is_err());
    fs::remove_file(directory.join("host.sock")).unwrap();
    drop(listener);
    let listener = std::os::unix::net::UnixListener::bind(directory.join("host.sock")).unwrap();
    let mut r = FixtureBridgeResource::connect_paused(f.scope(), &fd, &directory, None).unwrap();
    let (peer, _) = listener.accept().unwrap();
    let mut peer = Peer::new(peer);
    peer.send(f.request(REQUEST));
    let p = pending(&r, &auth);
    r.desktop_operation(&auth, SESSION, answer(&p, "deny"))
        .unwrap();
    assert_eq!(peer.receive()["exit"], 126);
    r.close().unwrap();
}

#[test]
fn fixture_pairing_exact_one_shot_expiry_and_revoke() {
    use crate::desktop_authority::{BrowserHeaders, LocalGate};
    let gate = LocalGate::new(8765).unwrap();
    let authority = FixtureDesktopSession::new(&gate).unwrap();
    let b = b"synthetic-browser";
    let o = b"synthetic-owner";
    let permit = || {
        gate.owner(
            "/api/project",
            &BrowserHeaders {
                host: Some(b"127.0.0.1:8765"),
                origin: Some(b"http://127.0.0.1:8765"),
                browser: Some(b),
                owner: Some(o),
            },
            b,
            o,
        )
        .unwrap()
    };
    let desktop = gate
        .desktop("/api/paseo-command", Some(b"127.0.0.1:8765"), None)
        .unwrap();
    let shell = authority.authorized(&desktop);
    let first = authority.issue(permit()).unwrap()["code"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(shell.with_authenticated_shell(&first, || ()).is_none());
    assert_eq!(authority.pair(&desktop, "invalid").unwrap().0, 403);
    // Exact 120s monotonic pairing deadline, tested without waiting or
    // changing the production/native bridge's real approval deadline.
    authority.authority.expire_pairing_for_test();
    assert_eq!(authority.pair(&desktop, &first).unwrap().0, 403);
    let next = authority.issue(permit()).unwrap()["code"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(first, next);
    assert_eq!(authority.pair(&desktop, &first).unwrap().0, 403);
    let (ok, paired) = authority.pair(&desktop, &next).unwrap();
    assert_eq!(ok, 200);
    let session = paired["session"].as_str().unwrap();
    assert_eq!(authority.pair(&desktop, &next).unwrap().0, 403);
    assert_eq!(shell.with_authenticated_shell(session, || 42), Some(42));
    authority.revoke(permit()).unwrap();
    assert!(shell.with_authenticated_shell(session, || ()).is_none());
    let replacement = authority.issue(permit()).unwrap();
    assert!(shell.with_authenticated_shell(session, || ()).is_none());
    assert_ne!(replacement["code"], next);
}

#[test]
#[ignore = "real native 75s approval deadline, no guest or VM"]
fn real_deadline_expires_without_owner_poll_and_cannot_replay() {
    let f = TestRoot::new();
    let (mut r, mut peer) = f.start();
    let auth = Auth::shell();
    peer.send(f.request(REQUEST));
    let p = pending(&r, &auth);
    peer.tx
        .set_read_timeout(Some(Duration::from_secs(80)))
        .unwrap();
    let start = Instant::now();
    let expired = peer.receive();
    assert_eq!(expired["id"], REQUEST);
    assert_eq!(expired["stderr"], "Approval expired");
    assert_eq!(expired["exit"], 126);
    assert!(start.elapsed() >= Duration::from_secs(74));
    assert!(start.elapsed() < Duration::from_secs(80));
    assert!(r
        .desktop_operation(&auth, SESSION, answer(&p, "allow"))
        .is_err());
    peer.send(f.request(OTHER));
    let next = pending(&r, &auth);
    assert_ne!(next["id"], p["id"]);
    r.desktop_operation(&auth, SESSION, answer(&next, "deny"))
        .unwrap();
    assert_eq!(peer.receive()["id"], OTHER);
    r.close().unwrap();
}
