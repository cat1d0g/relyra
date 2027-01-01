use super::*;
use std::os::unix::fs::DirBuilderExt;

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
            .join(format!("lyra-native-ssh-ready-test-{}", crate::hex(&r)));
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
    fn capture(&self) -> Identity {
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
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
const NAME: &str = "lyra-qemu-test";
#[test]
fn exact_state_signature_fixed_arguments_and_changed_known_hosts_fail_closed() {
    let t = Temp::new();
    let i = t.capture();
    assert_eq!(
        i.signature(),
        t.state.owner_vm_ssh_signature(NAME).unwrap().unwrap()
    );
    assert_eq!(i.public(), t.state.ssh_public(NAME).unwrap());
    let command = i.command().unwrap();
    assert_eq!(command.get_program(), "/usr/bin/ssh");
    let args = command
        .get_args()
        .map(|s| s.to_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        &args[..6],
        &[
            "-F",
            "/dev/null",
            "-p",
            &t.port.to_string(),
            "-i",
            "./client"
        ]
    );
    assert_eq!(&args[args.len() - 2..], &["ubuntu@127.0.0.1", "uname -s"]);
    for required in [
        "StrictHostKeyChecking=yes",
        "IdentityAgent=none",
        "ProxyCommand=none",
        "GlobalKnownHostsFile=/dev/null",
        "UpdateHostKeys=no",
        "ControlPersist=no",
        "UserKnownHostsFile=./known_hosts",
    ] {
        assert!(args.contains(&required));
    }
    let known = t.leaf("known_hosts");
    let original = fs::read(&known).unwrap();
    fs::write(&known, b"wrong").unwrap();
    assert!(i.command().is_err());
    fs::write(&known, original).unwrap();
    // Public material restored does not prove same inode timestamps as the
    // old receipt; a fresh stopped receipt is needed.
    assert!(i.check().is_err());
    assert!(t.capture().check().is_ok());
}
#[test]
fn typed_pin_publication_refreshes_only_allowed_pair() {
    let t = Temp::new();
    let i = t.capture();
    let next = t.state.ssh_public(NAME).unwrap(); // synthetic valid key
    t.state.ssh_pin(NAME, t.port, &next).unwrap();
    assert!(i.check().is_err());
    let revised = i.after_pin().unwrap();
    assert!(revised.check().is_ok());
    // Swap actual client inode with a synthetic empty file (no private key
    // bytes read/copied). Existing public signature cannot revive it.
    let key = t.leaf("client");
    fs::rename(&key, t.leaf("old-client")).unwrap();
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&key)
        .unwrap();
    assert!(revised.check().is_err());
    assert!(revised.after_pin().is_err());
}
#[test]
fn noncanonical_config_or_wrong_port_or_dir_denied() {
    let t = Temp::new();
    assert!(Identity::capture(t.state.clone(), NAME, (0, 0), t.port).is_err());
    assert!(Identity::capture(t.state.clone(), NAME, t.vm, 1).is_err());
    let conf = t.leaf("client.conf");
    fs::write(conf, b"Host arbitrary\n").unwrap();
    assert!(Identity::capture(t.state.clone(), NAME, t.vm, t.port).is_err());
}
#[test]
fn fixed_subprocess_exact_output_timeout_flood_and_cleanup() {
    let mut runner = Runner::default();
    let mut ok = Command::new("/usr/bin/printf");
    ok.arg(" Linux\n");
    assert!(runner.run(&mut ok, Duration::from_secs(2)).unwrap().linux());
    let mut wrong = Command::new("/usr/bin/printf");
    wrong.arg("Linux-other\n");
    assert!(!runner
        .run(&mut wrong, Duration::from_secs(2))
        .unwrap()
        .linux());
    let mut sleep = Command::new("/bin/sleep");
    sleep.arg("30");
    let start = Instant::now();
    assert!(runner.run(&mut sleep, Duration::from_millis(50)).is_err());
    assert!(start.elapsed() < Duration::from_secs(3));
    assert!(runner.ready_to_shutdown());
    let mut flood = Command::new("/usr/bin/yes");
    flood.arg("synthetic");
    assert!(runner.run(&mut flood, Duration::from_secs(3)).is_err());
    assert!(runner.ready_to_shutdown());
}
#[test]
fn native_bootstrap_compression_exact_python_default() {
    let body = "set -e\necho LYRA_DEVICES_READY";
    assert_eq!(
        bootstrap::encode_oracle(body).unwrap(),
        "eJwrTi1R0E3lSk3OyFfwiQxyjHdxDfN0dg2OD3J1dIkEAJGTCTY="
    );
}
