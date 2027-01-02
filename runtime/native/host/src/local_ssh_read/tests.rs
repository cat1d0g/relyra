//! Fixed local synthetic QMP and read child witnesses only, no guest or SSH invocation.
use super::*;
use crate::qmp_registry::{Owned, Registry};
use serde_json::{json, Value};
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};
const NAME: &str = "lyra-qemu-test";
struct Temp {
    root: PathBuf,
    state: Arc<StateRoot>,
    vm: (u64, u64),
    port: u16,
}
impl Temp {
    fn new() -> Self {
        let mut r = [0; 16];
        getrandom::getrandom(&mut r).unwrap();
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("lyra-local-read-test-{}", crate::hex(&r)));
        let private = |p: &Path| fs::DirBuilder::new().mode(0o700).create(p).unwrap();
        private(&root);
        for p in [root.join("state"), root.join("source"), root.join("home")] {
            private(&p);
        }
        let state = Arc::new(
            StateRoot::open(
                &root.join("state"),
                &root.join("source"),
                &root.join("home"),
            )
            .unwrap(),
        );
        private(&state.path().join("vms"));
        let fd = state.owner_vm_create_dir(NAME).unwrap();
        let m = fd.metadata().unwrap();
        let vm = (m.dev(), m.ino());
        let (port, _) = state.ssh_prepare(NAME, &[], false).unwrap();
        Self {
            root,
            state,
            vm,
            port,
        }
    }
    fn identity(&self) -> Identity {
        Identity::capture(self.state.clone(), NAME, self.vm, self.port).unwrap()
    }
    fn leaf(&self, name: &str) -> PathBuf {
        self.state
            .path()
            .join("vms")
            .join(NAME)
            .join("ssh")
            .join(name)
    }
    fn registry(&self, last_status: &str) -> Registry {
        // Fixed mock QMP sequence, no VM process. First status is running.
        assert!(matches!(last_status, "running" | "paused"));
        let script = format!(
            r#"printf '%s\n' '{{"QMP":{{}}}}'; read -r line; printf '%s\n' '{{"return":{{}},"id":1}}'; read -r line; printf '%s\n' '{{"return":{{"status":"running"}},"id":2}}'; read -r line; printf '%s\n' '{{"return":{{"status":"{last_status}"}},"id":3}}'; read -r line; printf '%s\n' '{{"return":{{"status":"running"}},"id":4}}'; read -r end"#
        );
        let mut owned = Owned::start(vec!["/bin/sh".into(), "-c".into(), script], 71, 17).unwrap();
        finish(&mut owned, "qmp-ready", Value::Null);
        finish(&mut owned, "qmp-request", json!({"command":"query-status"}));
        owned.launched_ssh = Some(LaunchSsh::capture(&self.state, NAME, self.port).unwrap());
        let mut registry = Registry::default();
        registry
            .children
            .insert((self.state.path().to_owned(), NAME.into()), owned);
        registry
    }
    fn owned<'a>(&self, r: &'a mut Registry) -> &'a mut Owned {
        r.children
            .get_mut(&(self.state.path().to_owned(), NAME.into()))
            .unwrap()
    }
    fn request(&self, r: &mut Registry, op: &str, ticket: u64) -> Result<(Value, Vec<u8>)> {
        r.diagnostic_test_guard(
            &self.state,
            71,
            &json!({"op":op,"id":71,"name":NAME,"handle":17,"ticket":ticket}),
            op,
            true,
        )
    }
    fn wait(&self, r: &mut Registry, ticket: u64, terminal: &str) {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let (h, b) = self.request(r, "qmp-diagnostic-poll", ticket).unwrap();
            assert!(b.is_empty());
            if h["state"] == terminal {
                break;
            }
            assert_eq!(h["state"], "pending");
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
fn finish(o: &mut Owned, op: &str, h: Value) {
    let mut r = o.begin(op, &h).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while r.0["pending"] == true {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(2));
        r = o.collect(r.0["ticket"].as_u64().unwrap()).unwrap();
    }
}
fn fake_read(_id: &Identity, cancel: &AtomicBool) -> Result<Value> {
    let mut runner = ReadRunner::default();
    let mut cmd = Command::new("/usr/bin/printf");
    cmd.arg("Linux\n");
    let reply = runner.run_cancelled(&mut cmd, Duration::from_secs(2), cancel)?;
    assert!(runner.ready_to_shutdown());
    Query::Uname.result(reply)
}
#[test]
fn exact_generation_single_use_fresh_post_status_and_no_unsupervised_spawn() {
    let t = Temp::new();
    let mut r = t.registry("running");
    // Real entrypoint must reject an unanchored worker, arbitrary query,
    // unknown owner/handle or extra caller-supplied path before SSH start.
    let begin =
        json!({"op":"qmp-diagnostic-begin","id":71,"name":NAME,"handle":17,"query":"uname"});
    assert!(r
        .execute_diagnostic(&t.state, 71, &begin, "qmp-diagnostic-begin")
        .is_err());
    let mut bad = begin.clone();
    bad["query"] = json!("codex");
    assert!(r
        .execute_diagnostic(&t.state, 71, &bad, "qmp-diagnostic-begin")
        .is_err());
    let mut extra = begin.clone();
    extra["port"] = json!(1);
    assert!(r
        .execute_diagnostic(&t.state, 71, &extra, "qmp-diagnostic-begin")
        .is_err());
    assert!(t.owned(&mut r).diagnostic.is_none());
    t.owned(&mut r).diagnostic = Some(Job::synthetic(t.identity(), 1, fake_read).unwrap());
    assert!(t.request(&mut r, "qmp-diagnostic-poll", 9).is_err());
    let wrong = json!({"op":"qmp-diagnostic-poll","id":71,"name":NAME,"handle":18,"ticket":1});
    assert!(r
        .execute_diagnostic(&t.state, 71, &wrong, "qmp-diagnostic-poll")
        .is_err());
    assert!(r
        .execute_diagnostic(
            &t.state,
            72,
            &json!({"op":"qmp-diagnostic-poll","id":72,"name":NAME,"handle":17,"ticket":1}),
            "qmp-diagnostic-poll"
        )
        .is_err());
    assert!(t
        .owned(&mut r)
        .begin("qmp-request", &json!({"command":"system_powerdown"}))
        .is_err());
    t.wait(&mut r, 1, "ready");
    assert!(t.request(&mut r, "qmp-diagnostic-collect", 1).is_err());
    assert!(t.owned(&mut r).diagnostic.is_none());
    t.owned(&mut r).diagnostic = Some(Job::synthetic(t.identity(), 2, fake_read).unwrap());
    t.wait(&mut r, 2, "ready");
    finish(
        t.owned(&mut r),
        "qmp-request",
        json!({"command":"query-status"}),
    );
    let (h, b) = t.request(&mut r, "qmp-diagnostic-collect", 2).unwrap();
    assert_eq!(h, json!({"ok":true,"ticket":2}));
    assert_eq!(b, b"true");
    assert!(t.request(&mut r, "qmp-diagnostic-collect", 2).is_err());
}
#[test]
fn observed_pin_drift_cancel_sticky_and_owner_cancellation_reaps() {
    let t = Temp::new();
    let mut r = t.registry("running");
    let reached = Arc::new(AtomicBool::new(false));
    let witness = reached.clone();
    t.owned(&mut r).diagnostic = Some(
        Job::synthetic(t.identity(), 1, move |_, cancel| {
            let mut runner = ReadRunner::default();
            let mut cmd = Command::new("/bin/sleep");
            cmd.arg("30");
            witness.store(true, Ordering::Release);
            let res = runner.run_cancelled(&mut cmd, Duration::from_secs(12), cancel);
            assert!(res.is_err() && runner.ready_to_shutdown());
            Err(Error::Project("Local diagnostic cancelled"))
        })
        .unwrap(),
    );
    let end = Instant::now() + Duration::from_secs(2);
    while !reached.load(Ordering::Acquire) {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(Duration::from_millis(35));
    let known = t.leaf("known_hosts");
    let prior = fs::read(&known).unwrap();
    fs::write(&known, b"invalid pin\n").unwrap();
    let (h, b) = t.request(&mut r, "qmp-diagnostic-poll", 1).unwrap();
    assert!(b.is_empty());
    assert!(matches!(h["state"].as_str(), Some("pending" | "cancelled")));
    fs::write(&known, prior).unwrap();
    if h["state"] == "pending" {
        t.wait(&mut r, 1, "cancelled");
    }
    assert!(t.request(&mut r, "qmp-diagnostic-collect", 1).is_err());
    t.owned(&mut r).diagnostic = Some(Job::synthetic(t.identity(), 2, fake_read).unwrap());
    let (h, b) = t.request(&mut r, "qmp-diagnostic-cancel", 2).unwrap();
    assert!(b.is_empty());
    if h["state"] == "pending" {
        t.wait(&mut r, 2, "cancelled");
    }
    assert!(t.owned(&mut r).diagnostic.is_none());
}
#[test]
fn paused_post_status_and_missing_fresh_launch_proof_denied() {
    let t = Temp::new();
    let mut r = t.registry("paused");
    t.owned(&mut r).diagnostic = Some(Job::synthetic(t.identity(), 1, fake_read).unwrap());
    t.wait(&mut r, 1, "ready");
    finish(
        t.owned(&mut r),
        "qmp-request",
        json!({"command":"query-status"}),
    );
    assert!(t.request(&mut r, "qmp-diagnostic-collect", 1).is_err());
    assert!(t.owned(&mut r).diagnostic.is_none());
    // Even an internally invoked begin fails before spawning if live proof is gone.
    assert!(t
        .owned(&mut r)
        .begin_diagnostic(t.state.clone(), NAME, Query::Uname)
        .is_err());
    finish(
        t.owned(&mut r),
        "qmp-request",
        json!({"command":"query-status"}),
    );
    t.owned(&mut r).running_proof = Some((4, Instant::now() - Duration::from_secs(6)));
    assert!(t
        .owned(&mut r)
        .begin_diagnostic(t.state.clone(), NAME, Query::Uname)
        .is_err());
}

#[test]
fn lost_supervisor_guard_cancels_even_ready_and_restore_cannot_grant() {
    let t = Temp::new();
    let mut r = t.registry("running");
    t.owned(&mut r).diagnostic = Some(Job::synthetic(t.identity(), 1, fake_read).unwrap());
    t.wait(&mut r, 1, "ready");
    let poll = json!({"op":"qmp-diagnostic-poll","id":71,"name":NAME,"handle":17,"ticket":1});
    // Actual registry has no inherited supervisor proof; even an otherwise
    // ready exact result must be cancelled, not returned.
    let (h, b) = r
        .execute_diagnostic(&t.state, 71, &poll, "qmp-diagnostic-poll")
        .unwrap();
    assert_eq!(h["state"], "cancelled");
    assert!(b.is_empty());
    assert!(t.request(&mut r, "qmp-diagnostic-collect", 1).is_err());
    t.owned(&mut r).diagnostic = Some(Job::synthetic(t.identity(), 2, fake_read).unwrap());
    let (h, _) = r
        .diagnostic_test_guard(
            &t.state,
            71,
            &json!({"op":"qmp-diagnostic-poll","id":71,"name":NAME,"handle":17,"ticket":2}),
            "qmp-diagnostic-poll",
            false,
        )
        .unwrap();
    if h["state"] == "pending" {
        t.wait(&mut r, 2, "cancelled");
    } else {
        assert_eq!(h["state"], "cancelled");
    }
    // The test-only restored proof cannot resurrect an invalidated ticket.
    assert!(t.request(&mut r, "qmp-diagnostic-collect", 2).is_err());
}

#[test]
fn owner_profile_path_must_match_retained_ssh_configuration() {
    let temp = Temp::new();
    let identity = temp.identity();
    let (path, alias) = identity.owner_profile().unwrap();
    assert_eq!(alias, NAME);
    assert_eq!(Path::new(&path), temp.leaf("client.conf"));
    assert_eq!(
        Path::new(&path).canonicalize().unwrap(),
        temp.leaf("client.conf")
    );
    // A changed profile must not be handed to the browser. The fixture
    // uses no actual QEMU, SSH client connection or installed config.
    fs::write(temp.leaf("client.conf"), b"Host invalid\n").unwrap();
    assert!(identity.owner_profile().is_err());
}

#[test]
fn interactive_terminal_command_is_pinned_loopback_and_has_no_local_escape() {
    let t = Temp::new();
    let identity = t.identity();
    let command = identity.interactive_command().unwrap();
    assert_eq!(command.get_program(), "/usr/bin/ssh");
    let args: Vec<_> = command.get_args().map(|arg| arg.to_str().unwrap()).collect();
    for flag in ["-tt", "EscapeChar=none", "ClearAllForwardings=yes",
        "StrictHostKeyChecking=yes", "PermitLocalCommand=no", "IdentityAgent=none",
        "ForwardAgent=no", "ForwardX11=no", "BatchMode=yes", "ProxyCommand=none",
        "ProxyJump=none", "ControlMaster=no", "ControlPersist=no",
        "UserKnownHostsFile=./known_hosts", "GlobalKnownHostsFile=/dev/null"] {
        assert!(args.contains(&flag), "{flag}");
    }
    assert_eq!(args.last().copied(), Some("ubuntu@127.0.0.1"));
    assert!(args.windows(2).any(|p| p == ["-F", "/dev/null"]));
    assert!(args.windows(2).any(|p| p == ["-i", "./client"]));
    assert!(args.windows(2).any(|p| p == ["-p", &t.port.to_string()]));
}

#[test]
fn hostname_migration_is_only_validated_default_to_short_genuine_name() {
    let cmd = default_hostname_migration("lyra-qemu-demo--").unwrap();
    assert!(cmd.contains(r#"hostname)" = 'lyra-qemu-demo--'"#));
    assert!(cmd.contains(r#"hostnamectl --static)" = 'lyra-qemu-demo--'"#));
    assert!(cmd.contains("hostnamectl set-hostname 'demo'"));
    assert!(default_hostname_migration("lyra-qemu-demo;ls").is_none());
    assert!(default_hostname_migration("lyra-qemu--").is_none());
    assert!(default_hostname_migration("demo").is_none());
}
