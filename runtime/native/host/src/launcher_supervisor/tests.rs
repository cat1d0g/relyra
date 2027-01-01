use super::*;
use std::os::unix::{
    fs::{DirBuilderExt, PermissionsExt},
    process::ExitStatusExt,
};
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let mut nonce = [0u8; 16];
        getrandom::getrandom(&mut nonce).unwrap();
        let p = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "lyra-native-supervisor-fixture-{}",
            crate::hex(&nonce)
        ));
        fs::DirBuilder::new().mode(0o700).create(&p).unwrap();
        Self(p)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
const TEST_ROOT: &str = "LYRA_NATIVE_SUPERVISOR_TEST_ROOT";
const ROLE: &str = "LYRA_NATIVE_SUPERVISOR_TEST_ROLE";
fn fixture_command(root: &Path, role: &str) -> Command {
    let mut c = Command::new(std::env::current_exe().unwrap());
    c.arg("launcher_supervisor::tests::fixture_entry")
        .args(["--exact", "--ignored", "--nocapture", "--test-threads=1"])
        .env_clear()
        // Child validates that the fixture is under its own temp directory.
        .env("TMPDIR", root.parent().expect("fixture parent"))
        .env(TEST_ROOT, root)
        .env(ROLE, role)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    c
}
fn wait_path(path: &Path) {
    let end = Instant::now() + Duration::from_secs(8);
    while !path.exists() {
        assert!(
            Instant::now() < end,
            "fixture ready timeout: {:?}",
            path.file_name()
        );
        thread::sleep(TICK);
    }
}
fn dropped_lock(path: &Path) -> bool {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .unwrap();
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(TICK);
    }
}
fn valid_fixture() -> PathBuf {
    let root = PathBuf::from(std::env::var_os(TEST_ROOT).unwrap());
    assert_eq!(root.canonicalize().unwrap(), root);
    assert_eq!(
        root.parent(),
        Some(std::env::temp_dir().canonicalize().unwrap().as_path())
    );
    assert!(root
        .file_name()
        .unwrap()
        .to_string_lossy()
        .starts_with("lyra-native-supervisor-fixture-"));
    assert!(private_dir(&fs::symlink_metadata(&root).unwrap()));
    root
}
fn check_inherited_lock(root: &Path) -> File {
    let fd = std::env::var(LOCK_ENV).unwrap().parse::<i32>().unwrap();
    let f = unsafe { File::from_raw_fd(fd) };
    assert!(same(
        &f.metadata().unwrap(),
        &fs::symlink_metadata(root.join(".runtime-supervisor.lock")).unwrap()
    ));
    assert_eq!(unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) }, 0);
    rc(unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) }).unwrap();
    f
}
#[test]
#[ignore = "fixed subprocess only"]
fn fixture_entry() {
    let root = valid_fixture();
    let role = std::env::var(ROLE).unwrap();
    match role.as_str() {
        "launcher" => {
            let cancel = install_stop_handlers().unwrap();
            let mut supervisor = Supervisor::start(
                SupervisorLock::acquire(&root).unwrap(),
                fixture_command(&root, "lease-owner"),
            )
            .unwrap();
            let status = supervisor.wait(cancel, Duration::from_millis(100)).unwrap();
            std::process::exit(status.code().unwrap_or(1));
        }
        "descendant" => {
            let lock = fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(root.join("desc.lock"))
                .unwrap();
            rc(unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) }).unwrap();
            // The test requires actual TERM ignored, not a task's policy.
            unsafe { libc::signal(libc::SIGTERM, libc::SIG_IGN) };
            fs::write(root.join("desc.ready"), b"1").unwrap();
            // bounded fallback if fixture fails under adversarial test cleanup
            thread::sleep(Duration::from_secs(20));
        }
        "controller-clean" | "controller-crash" | "controller-stop" => {
            assert!(std::env::var_os(LEASE_ENV).is_none());
            assert_eq!(
                std::env::var(PID_ENV).unwrap().parse::<i32>().unwrap(),
                unsafe { libc::getppid() }
            );
            assert_eq!(unsafe { libc::getsid(0) }, std::process::id() as i32);
            let _lock = check_inherited_lock(&root);
            assert!(root.join(".runtime-cleanup-required").exists());
            if role == "controller-clean" {
                return;
            }
            if role == "controller-crash" {
                let _descendant = fixture_command(&root, "descendant").spawn().unwrap();
                wait_path(&root.join("desc.ready"));
                std::process::exit(17);
            }
            let cancel = install_stop_handlers().unwrap();
            fs::write(root.join("owner.ready"), b"1").unwrap();
            let end = Instant::now() + Duration::from_secs(15);
            while !cancel.load(Ordering::Acquire) {
                assert!(Instant::now() < end);
                thread::sleep(TICK);
            }
            fs::write(root.join("owner.drained"), b"1").unwrap();
        }
        "clean" | "crash" | "stop" | "lease-owner" => {
            let mut lease = OwnerLease::inherited().unwrap();
            let _lock = check_inherited_lock(&root);
            assert!(!lease.lost().unwrap());
            if role == "clean" {
                return;
            }
            let mut descendant = (role == "crash" || role == "lease-owner")
                .then(|| fixture_command(&root, "descendant").spawn().unwrap());
            if descendant.is_some() {
                wait_path(&root.join("desc.ready"));
            }
            if role == "crash" {
                std::process::exit(17);
            }
            let cancel = install_stop_handlers().unwrap();
            fs::write(root.join("owner.ready"), b"1").unwrap();
            let end = Instant::now() + Duration::from_secs(15);
            loop {
                if cancel.load(Ordering::Acquire) || lease.lost().unwrap() {
                    break;
                }
                assert!(Instant::now() < end);
                thread::sleep(TICK);
            }
            if let Some(child) = descendant.as_mut() {
                child.kill().unwrap();
                child.wait().unwrap();
            }
            fs::write(root.join("owner.drained"), b"1").unwrap();
        }
        _ => panic!("only fixed roles"),
    }
}
#[test]
fn lock_and_marker_admission() {
    let tmp = Temp::new();
    let root = &tmp.0;
    let mut lock = SupervisorLock::acquire(root).unwrap();
    assert!(SupervisorLock::acquire(root).is_err());
    lock.arm().unwrap();
    let meta = fs::symlink_metadata(root.join(".runtime-cleanup-required")).unwrap();
    assert_eq!(meta.mode() & 0o777, 0o600);
    assert_eq!(
        recovery::read(&lock, lock.marker.as_ref().unwrap()).unwrap(),
        recovery::Boot::current()
    );
    drop(lock);
    assert!(SupervisorLock::acquire(root).is_err());
    fs::remove_file(root.join(".runtime-cleanup-required")).unwrap();
    lock = SupervisorLock::acquire(root).unwrap();
    lock.arm().unwrap();
    fs::rename(
        root.join(".runtime-cleanup-required"),
        root.join("old-marker"),
    )
    .unwrap();
    fs::write(root.join(".runtime-cleanup-required"), b"replacement").unwrap();
    assert!(lock.clear().is_err());
    assert_eq!(
        fs::read(root.join(".runtime-cleanup-required")).unwrap(),
        b"replacement"
    );
    drop(lock);
    fs::remove_file(root.join(".runtime-cleanup-required")).unwrap();
    fs::set_permissions(
        root.join(".runtime-supervisor.lock"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    assert!(SupervisorLock::acquire(root).is_err());
}
#[test]
fn proof_requires_exact_leader_and_no_executing_members() {
    for (rows, ok) in [
        ("123 123 Z\n124 123 Z+\n125 125 R\n", true),
        ("123 123 Z\n124 123 D\n", false),
        ("124 123 Z\n", false),
        ("", false),
        ("malformed\n", false),
        ("123 123 Z\n124 125 Z extra\n", false),
    ] {
        assert_eq!(prove_zombies(rows.as_bytes(), 123), ok);
    }
}
#[test]
fn fixed_children_clean_crash_and_graceful_stop() {
    for role in ["clean", "crash", "stop"] {
        let tmp = Temp::new();
        let root = &tmp.0;
        let mut s = Supervisor::start(
            SupervisorLock::acquire(root).unwrap(),
            fixture_command(root, role),
        )
        .unwrap();
        let pid = s.group.as_ref().unwrap().pid;
        assert!(root.join(".runtime-cleanup-required").exists());
        assert!(SupervisorLock::acquire(root).is_err());
        if role == "stop" {
            wait_path(&root.join("owner.ready"));
            s.stop().unwrap();
        }
        let status = s
            .wait(&AtomicBool::new(false), Duration::from_millis(100))
            .unwrap();
        assert_eq!(status.code(), Some(if role == "crash" { 17 } else { 0 }));
        assert!(!root.join(".runtime-cleanup-required").exists());
        if role == "crash" {
            assert!(dropped_lock(&root.join("desc.lock")));
        }
        if role == "stop" {
            assert!(root.join("owner.drained").exists());
        }
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe {
                libc::waitid(
                    libc::P_PID,
                    pid as _,
                    &mut info,
                    libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
                )
            },
            -1
        );
        assert_eq!(
            io::Error::last_os_error().raw_os_error(),
            Some(libc::ECHILD)
        );
        drop(s);
        SupervisorLock::acquire(root).unwrap();
    }
}
#[test]
fn spawn_failure_clears_own_marker() {
    let tmp = Temp::new();
    let root = &tmp.0;
    let command = Command::new(root.join("absent-executable"));
    assert!(Supervisor::start(SupervisorLock::acquire(root).unwrap(), command).is_err());
    assert!(!root.join(".runtime-cleanup-required").exists());
    SupervisorLock::acquire(root).unwrap();
}
#[test]
fn killed_launcher_owner_drains_on_eof_but_admission_stays_fenced() {
    let tmp = Temp::new();
    let root = &tmp.0;
    let mut launcher = fixture_command(root, "launcher").spawn().unwrap();
    wait_path(&root.join("owner.ready"));
    assert!(root.join(".runtime-cleanup-required").exists());
    assert!(SupervisorLock::acquire(root).is_err());
    launcher.kill().unwrap();
    assert_eq!(launcher.wait().unwrap().signal(), Some(libc::SIGKILL));
    wait_path(&root.join("owner.drained"));
    assert!(dropped_lock(&root.join("desc.lock")));
    assert!(dropped_lock(&root.join(".runtime-supervisor.lock")));
    assert!(SupervisorLock::acquire(root).is_err());
    let fenced = SupervisorLock::lock(root).unwrap();
    let marker = openat(&fenced.dir, MARKER, libc::O_RDONLY | libc::O_NONBLOCK).unwrap();
    assert_eq!(
        recovery::read(&fenced, &marker).unwrap(),
        recovery::Boot::current()
    );
    drop(fenced);
    // Manual recovery of this *synthetic* fixture after actual lock proof.
    fs::remove_file(root.join(".runtime-cleanup-required")).unwrap();
    SupervisorLock::acquire(root).unwrap();
}

#[test]
fn launcher_term_drains_owner_without_killing_live_group() {
    let tmp = Temp::new();
    let root = &tmp.0;
    let mut launcher = fixture_command(root, "launcher").spawn().unwrap();
    wait_path(&root.join("owner.ready"));
    rc(unsafe { libc::kill(launcher.id() as _, libc::SIGTERM) }).unwrap();
    assert!(launcher.wait().unwrap().success());
    assert!(root.join("owner.drained").exists());
    assert!(dropped_lock(&root.join("desc.lock")));
    assert!(!root.join(".runtime-cleanup-required").exists());
    SupervisorLock::acquire(root).unwrap();
}

#[test]
fn failed_proof_preserves_exact_unreaped_child_and_refuses_retry() {
    let tmp = Temp::new();
    let root = &tmp.0;
    let mut supervisor = Supervisor::start(
        SupervisorLock::acquire(root).unwrap(),
        fixture_command(root, "clean"),
    )
    .unwrap();
    supervisor.group.as_mut().unwrap().deny_group_proof = true;
    assert!(supervisor
        .wait(&AtomicBool::new(false), Duration::ZERO)
        .is_err());
    let group = supervisor.group.as_ref().unwrap();
    assert_eq!(group.exit_record().unwrap(), Some((libc::CLD_EXITED, 0)));
    assert!(root.join(".runtime-cleanup-required").exists());
    assert!(supervisor.stop().is_err());
    supervisor.group.as_mut().unwrap().deny_group_proof = false;
    assert!(supervisor
        .wait(&AtomicBool::new(false), Duration::ZERO)
        .is_err());
    // Test only: verify the known synthetic exited group and reap its exact
    // leader; the production API never retries/clears on uncertainty.
    let mut group = supervisor.group.take().unwrap();
    group.verify_group().unwrap();
    group.child.wait().unwrap();
    drop(supervisor);
    assert!(SupervisorLock::acquire(root).is_err());
}

#[test]
fn replaced_lock_and_noncanonical_root_fail_closed() {
    use std::os::unix::fs::symlink;
    let tmp = Temp::new();
    let root = &tmp.0;
    let lock = SupervisorLock::acquire(root).unwrap();
    fs::rename(root.join(".runtime-supervisor.lock"), root.join("old-lock")).unwrap();
    let mut lock = lock;
    assert!(lock.arm().is_err());
    drop(lock);
    symlink(root.join("old-lock"), root.join(".runtime-supervisor.lock")).unwrap();
    assert!(SupervisorLock::acquire(root).is_err());
    fs::remove_file(root.join(".runtime-supervisor.lock")).unwrap();
    fs::hard_link(root.join("old-lock"), root.join(".runtime-supervisor.lock")).unwrap();
    assert!(SupervisorLock::acquire(root).is_err());
    let alias = root.join("alias");
    symlink(root, &alias).unwrap();
    assert!(SupervisorLock::acquire(&alias).is_err());
}

#[test]
fn shell_mode_abnormal_owner_retains_durable_marker_after_exact_group_reap() {
    let tmp = Temp::new();
    let root = &tmp.0;
    let mut supervisor = Supervisor::start(
        SupervisorLock::acquire(root).unwrap(),
        fixture_command(root, "crash"),
    )
    .unwrap();
    let called = AtomicBool::new(false);
    assert!(supervisor
        .wait_with(
            &AtomicBool::new(false),
            Duration::from_millis(100),
            true,
            || {
                called.store(true, Ordering::Release);
                Ok(())
            }
        )
        .is_err());
    assert!(!called.load(Ordering::Acquire));
    assert!(dropped_lock(&root.join("desc.lock")));
    assert!(supervisor.group.is_none());
    assert_eq!(
        recovery::read(&supervisor.guard, supervisor.guard.marker.as_ref().unwrap()).unwrap(),
        recovery::Boot::current()
    );
    drop(supervisor);
    assert!(SupervisorLock::acquire(root).is_err());
}

#[test]
fn transitional_controller_lock_only_normal_and_conservative_abnormal_cleanup() {
    for role in ["controller-clean", "controller-stop", "controller-crash"] {
        let tmp = Temp::new();
        let root = &tmp.0;
        let mut s = Supervisor::start_controller(
            SupervisorLock::acquire(root).unwrap(),
            fixture_command(root, role),
        )
        .unwrap();
        assert!(s.lease.is_none());
        assert!(SupervisorLock::acquire(root).is_err());
        if role == "controller-stop" {
            wait_path(&root.join("owner.ready"));
            s.stop().unwrap();
        }
        let mut after = false;
        let r = s.wait_with(
            &AtomicBool::new(false),
            Duration::from_millis(100),
            true,
            || {
                after = true;
                Ok(())
            },
        );
        assert!(s.group.is_none());
        if role == "controller-crash" {
            assert!(r.is_err() && !after && root.join(".runtime-cleanup-required").exists());
            assert!(dropped_lock(&root.join("desc.lock")));
            drop(s);
            assert!(SupervisorLock::acquire(root).is_err());
        } else {
            assert!(
                r.unwrap().success() && after && !root.join(".runtime-cleanup-required").exists()
            );
            if role == "controller-stop" {
                assert!(root.join("owner.drained").exists());
            }
        }
    }
}
