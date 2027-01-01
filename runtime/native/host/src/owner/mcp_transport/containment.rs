//! Isolated topology witness for **cooperative group-staying synthetic peer**.
//! No production helper/launcher route, no arbitrary MCP or network. Actual
//! unchanged sandbox lets a forked process call setpgid AND setsid; this
//! witness therefore cannot claim kill-all for an arbitrary registered server.
//! The fixture test process stands in for launcher: it directly owns both
//! the native owner and per-session guardian as distinct exact Child leaders.
use super::super::stdio::Group;
use super::{Fixture, Json, McpOwnerFence};
use crate::error::{Error, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    fs::File,
    io::{self, BufRead, BufReader, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd, RawFd},
        unix::{
            fs::{MetadataExt, PermissionsExt},
            net::UnixStream,
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
const OWNER_FD: RawFd = 100;
const LEASE_FD: RawFd = 101;
const ROOT_ENV: &str = "LYRA_SYNTHETIC_CONTAINMENT_ROOT";
const OWNER_TEST: &str = "owner::mcp_transport::tests::containment::owner_entry";
const GUARDIAN_TEST: &str = "owner::mcp_transport::tests::containment::guardian_entry";
fn err() -> Error {
    Error::State("Synthetic guardian fixture invalid or uncertain")
}

/// The launcher stands in as the actual direct parent of each group leader,
/// holding its Child until exact group proof/reap. Even test panic cannot
/// silently drop an unverified child handle; use same sticky fence.
struct Anchored {
    group: Option<Group>,
    fence: Arc<McpOwnerFence>,
}
impl Anchored {
    fn spawn(command: &mut Command, fence: Arc<McpOwnerFence>) -> Result<Self> {
        fence.reserve()?;
        match command.spawn() {
            Ok(child) => Ok(Self {
                group: Some(Group::new(child)),
                fence,
            }),
            Err(e) => {
                fence.complete()?;
                Err(e.into())
            }
        }
    }
    fn pid(&self) -> i32 {
        self.group.as_ref().unwrap().fixture_pid()
    }
    fn kill_leader(&mut self) -> Result<()> {
        self.group.as_mut().ok_or_else(err)?.kill_fixture_leader()
    }
    fn wait_exit(&self) -> Result<bool> {
        self.group
            .as_ref()
            .ok_or_else(err)?
            .wait_exit(Duration::from_secs(3))
    }
    fn close(&mut self) -> Result<()> {
        if let Some(mut group) = self.group.take() {
            match group.cleanup() {
                Ok(()) => self.fence.complete(),
                Err(e) => {
                    self.fence.quarantine_fixture_group(group);
                    Err(e)
                }
            }
        } else {
            Ok(())
        }
    }
}
impl Drop for Anchored {
    fn drop(&mut self) {
        let _ = self.close();
    }
}
fn spawn_role(
    root: &Path,
    role: &str,
    mappings: &[(RawFd, RawFd)],
    fence: Arc<McpOwnerFence>,
) -> Result<Anchored> {
    let mut command = Command::new(std::env::current_exe()?);
    command
        .args(["--ignored", "--exact", role, "--nocapture"])
        .env_clear()
        .env(ROOT_ENV, root)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mapping = mappings.to_vec();
    // SAFETY: only fixed async-signal-safe syscalls. Child is new group and
    // session leader, only known inherited owner/launcher lease endpoints.
    unsafe {
        command.pre_exec(move || {
            if libc::setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            for &(from, to) in &mapping {
                if from == to {
                    let flags = libc::fcntl(to, libc::F_GETFD);
                    if flags < 0 || libc::fcntl(to, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                        return Err(io::Error::last_os_error());
                    }
                } else if libc::dup2(from, to) < 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    Anchored::spawn(&mut command, fence)
}
fn root_guard() -> PathBuf {
    let root =
        PathBuf::from(std::env::var_os(ROOT_ENV).expect("fixed synthetic topology test only"));
    let m = fs::symlink_metadata(&root).unwrap();
    assert!(m.is_dir() && m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o077 == 0);
    assert_eq!(root.canonicalize().unwrap(), root);
    assert_eq!(
        root.parent(),
        Some(std::env::temp_dir().canonicalize().unwrap().as_path())
    );
    assert!(root
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .starts_with("lyra-native-mcp-transport-fixture-"));
    assert_eq!(unsafe { libc::getpid() }, unsafe { libc::getpgrp() });
    assert_eq!(unsafe { libc::getpid() }, unsafe { libc::getsid(0) });
    root
}
fn inherited(fd: RawFd) -> UnixStream {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    assert!(flags >= 0 && unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) } == 0);
    let stream = unsafe { UnixStream::from_raw_fd(fd) };
    stream.set_nonblocking(true).unwrap();
    stream
}
fn nonblocking(fd: RawFd) -> Result<()> {
    let f = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if f < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, f | libc::O_NONBLOCK) } < 0 {
        return Err(err());
    }
    Ok(())
}
fn own_group_emergency() -> ! {
    let pid = unsafe { libc::getpid() };
    assert!(pid > 1 && pid == unsafe { libc::getpgrp() } && pid == unsafe { libc::getsid(0) });
    // Lease EOF: only this still-live guardian's exact isolated group. The
    // actual launcher may be gone. SIGKILL includes guardian itself and every
    // group-staying descendant; no guessed PID or claim for escaped children.
    let rc = unsafe { libc::kill(0, libc::SIGKILL) };
    if rc != 0 {
        std::process::abort();
    }
    loop {
        thread::sleep(Duration::from_millis(100));
    }
}
fn endpoint_closed(stream: &mut UnixStream) -> bool {
    let mut b = [0u8; 1];
    match stream.read(&mut b) {
        Ok(_) => true,
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            ) =>
        {
            false
        }
        Err(_) => true,
    }
}
fn notify(lease: &mut UnixStream, s: &str) {
    let line = format!("{s}\n");
    let deadline = Instant::now() + Duration::from_secs(1);
    let mut bytes = line.as_bytes();
    while !bytes.is_empty() {
        match lease.write(bytes) {
            Ok(0) => own_group_emergency(),
            Ok(n) => bytes = &bytes[n..],
            Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(5))
            }
            Err(_) => own_group_emergency(),
        }
    }
}

#[test]
#[ignore = "fixed inherited synthetic owner endpoint; launched only by supervisor topology test"]
fn owner_entry() {
    let _ = root_guard();
    let mut owner = inherited(OWNER_FD);
    let until = Instant::now() + Duration::from_secs(10);
    while Instant::now() < until && !endpoint_closed(&mut owner) {
        thread::sleep(Duration::from_millis(15));
    }
}

/// Spawn the existing fixed synthetic peer in the guardian's group, never
/// create another session. The trusted supervisor staged the exact old
/// sandbox argv for its registered fixture, and only this fixed test binary
/// is admitted by path/hash/scenario; no owner/peer-supplied executable.
fn spawn_peer(root: &Path, manifest: &Value) -> Result<Child> {
    let argv: Vec<String> = serde_json::from_value(manifest["argv"].clone()).map_err(|_| err())?;
    let exe = root.join("fixture-mcp");
    let scratch = root.join("scratch");
    let outside = root.join("outside.txt");
    let project = root.join("project");
    let mode = manifest["mode"].as_str().ok_or_else(err)?;
    if !matches!(mode, "descendant" | "descendant-hang" | "descendant-lost") {
        return Err(err());
    }
    let m = fs::symlink_metadata(&exe)?;
    if !m.is_file()
        || m.uid() != unsafe { libc::geteuid() }
        || m.nlink() != 1
        || m.mode() & 0o022 != 0
        || m.len() > 1024 * 1024
        || exe.canonicalize()? != exe
    {
        return Err(err());
    }
    if crate::hex(&Sha256::digest(fs::read(&exe)?)) != manifest["sha256"] {
        return Err(err());
    }
    let p = argv.iter().position(|v| v == "-p").ok_or_else(err)?;
    if argv.first().map(String::as_str) != Some("/usr/bin/sandbox-exec")
        || argv.get(p + 2).map(String::as_str) != exe.to_str()
        || argv.get(p + 3).map(String::as_str) != Some(mode)
        || argv.get(p + 4).map(String::as_str) != outside.to_str()
        || argv.len() != p + 5
    {
        return Err(err());
    }
    let mut cmd = Command::new("/usr/bin/sandbox-exec");
    cmd.args(&argv[1..])
        .current_dir(project)
        .env_clear()
        .env(
            "PATH",
            "/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin:/usr/local/bin",
        )
        .env("HOME", &scratch)
        .env("TMPDIR", &scratch)
        .env("XDG_CONFIG_HOME", &scratch)
        .env("XDG_CACHE_HOME", &scratch)
        .env("LC_ALL", "C")
        .env("PYTHONNOUSERSITE", "1")
        .env("UV_OFFLINE", "1")
        .env("npm_config_offline", "true")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    Ok(cmd.spawn()?) // deliberately inherit guardian PGID/SID
}
fn await_init(peer: &mut Child, owner: &mut UnixStream, lease: &mut UnixStream) -> bool {
    let mut line = Vec::new();
    let until = Instant::now() + Duration::from_secs(3);
    let mut buf = [0u8; 1024];
    while Instant::now() < until {
        if endpoint_closed(lease) {
            own_group_emergency();
        }
        if endpoint_closed(owner) {
            notify(lease, "OWNER_EOF");
            return false;
        }
        let output = peer.stdout.as_mut().unwrap();
        match output.read(&mut buf) {
            Ok(0) => return false,
            Ok(n) => {
                line.extend_from_slice(&buf[..n]);
                if line.len() > 4096 {
                    return false;
                }
                if let Some(end) = line.iter().position(|b| *b == b'\n') {
                    return Json::parse(&line[..end])
                        .ok()
                        .is_some_and(|v| v.get("result").is_some());
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            Err(_) => return false,
        };
        thread::sleep(Duration::from_millis(10));
    }
    false
}

#[test]
#[ignore = "fixed inherited synthetic launcher-direct guardian; supervisor topology test only"]
fn guardian_entry() {
    let root = root_guard();
    let mut owner = inherited(OWNER_FD);
    let mut lease = inherited(LEASE_FD);
    let manifest_path = root.join("guardian-plan.json");
    let m = fs::symlink_metadata(&manifest_path).unwrap();
    assert!(
        m.is_file()
            && m.uid() == unsafe { libc::geteuid() }
            && m.nlink() == 1
            && m.mode() & 0o077 == 0
            && m.len() < 65536
            && manifest_path.canonicalize().unwrap() == manifest_path
    );
    let manifest: Value = serde_json::from_slice(&fs::read(manifest_path).unwrap()).unwrap();
    let mode = manifest["mode"].as_str().unwrap();
    let mut peer = spawn_peer(&root, &manifest).unwrap();
    assert_eq!(unsafe { libc::getpgid(peer.id() as i32) }, unsafe {
        libc::getpgrp()
    });
    nonblocking(peer.stdout.as_ref().unwrap().as_raw_fd()).unwrap();
    let mut input = peer.stdin.take().unwrap();
    input
        .write_all(b"{\"id\":1,\"jsonrpc\":\"2.0\",\"method\":\"initialize\",\"params\":{}}\n")
        .unwrap();
    if !await_init(&mut peer, &mut owner, &mut lease) {
        return;
    }
    notify(&mut lease, "READY");
    let call = mode != "descendant";
    if call {
        input.write_all(b"{\"id\":2,\"jsonrpc\":\"2.0\",\"method\":\"tools/call\",\"params\":{\"name\":\"fixture\",\"arguments\":{}}}\n").unwrap();
    }
    let deadline = Instant::now()
        + if call {
            Duration::from_millis(500)
        } else {
            Duration::from_secs(5)
        };
    loop {
        if endpoint_closed(&mut lease) {
            own_group_emergency();
        }
        if endpoint_closed(&mut owner) {
            notify(&mut lease, "OWNER_EOF");
            break;
        }
        // A reaped peer leader may leave its stdout open in a group-staying
        // descendant; guardian session leader remains pinned by launcher.
        if peer.try_wait().unwrap().is_some() {
            notify(&mut lease, "LOST_RESPONSE");
            break;
        }
        if Instant::now() >= deadline {
            notify(&mut lease, "TIMEOUT");
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    drop(input);
    drop(peer.stdout.take());
    // Guardian intentionally exits without relying on process ancestry or
    // a child PID sweep. Launcher still owns its exact WNOWAIT anchor and
    // must certify the entire known guardian group before reporting result.
}
fn response(lease: &mut BufReader<UnixStream>) -> String {
    let mut line = String::new();
    assert!(lease.read_line(&mut line).unwrap() > 0);
    line.trim().into()
}
fn reaped(pid: i32) {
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
}

#[test]
#[ignore = "actual fixed group-staying synthetic owner/guardian/peer topology; separate process test"]
fn supervisor_direct_guardian_group_containment_for_cooperative_peer() {
    for scenario in [
        "owner-kill",
        "helper-kill",
        "timeout",
        "lost-response",
        "launcher-eof",
    ] {
        let mode = match scenario {
            "timeout" => "descendant-hang",
            "lost-response" => "descendant-lost",
            _ => "descendant",
        };
        let f = Fixture::new(mode);
        let scratch = f.root.join("scratch");
        super::private(&scratch);
        let argv = f.plan().render(&scratch).unwrap();
        let manifest_path = f.root.join("guardian-plan.json");
        fs::write(&manifest_path,serde_json::to_vec(&json!({"argv":argv,"mode":mode,"sha256":crate::hex(&Sha256::digest(fs::read(&f.exe).unwrap()))})).unwrap()).unwrap();
        fs::set_permissions(&manifest_path, fs::Permissions::from_mode(0o600)).unwrap();
        let (owner_side, guardian_side) = UnixStream::pair().unwrap();
        let (launcher_side, guardian_lease) = UnixStream::pair().unwrap();
        launcher_side
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut guardian = spawn_role(
            &f.root,
            GUARDIAN_TEST,
            &[
                (guardian_side.as_raw_fd(), OWNER_FD),
                (guardian_lease.as_raw_fd(), LEASE_FD),
            ],
            f.fence.clone(),
        )
        .unwrap();
        let mut owner = spawn_role(
            &f.root,
            OWNER_TEST,
            &[(owner_side.as_raw_fd(), OWNER_FD)],
            f.fence.clone(),
        )
        .unwrap();
        drop(owner_side);
        drop(guardian_side);
        drop(guardian_lease);
        let mut lease = BufReader::new(launcher_side);
        let gp = guardian.pid();
        let op = owner.pid();
        assert_ne!(gp, op);
        assert_eq!(
            response(&mut lease),
            "READY",
            "synthetic guardian {scenario}"
        );
        let lock = File::open(scratch.join("descendant.lock")).unwrap();
        assert_ne!(
            unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
            0,
            "fixed peer descendant must be alive before {scenario}"
        );
        match scenario {
            "owner-kill" => {
                owner.kill_leader().unwrap();
                owner.close().unwrap();
                assert_eq!(response(&mut lease), "OWNER_EOF");
                assert!(guardian.wait_exit().unwrap());
                guardian.close().unwrap();
            }
            "helper-kill" => {
                guardian.kill_leader().unwrap();
                guardian.close().unwrap();
                assert!(owner.wait_exit().unwrap());
                owner.close().unwrap();
            }
            "timeout" | "lost-response" => {
                let expected = if scenario == "timeout" {
                    "TIMEOUT"
                } else {
                    "LOST_RESPONSE"
                };
                assert_eq!(response(&mut lease), expected);
                assert!(guardian.wait_exit().unwrap());
                guardian.close().unwrap();
                assert!(owner.wait_exit().unwrap());
                owner.close().unwrap();
            }
            "launcher-eof" => {
                drop(lease);
                assert!(guardian.wait_exit().unwrap());
                guardian.close().unwrap();
                assert!(owner.wait_exit().unwrap());
                owner.close().unwrap();
            }
            _ => unreachable!(),
        }
        // Only now is the synthetic outcome confirmed. Reap receipts are
        // exact, and the stubborn group-staying descendant no longer holds
        // its lock. No process enumeration outside this exact owned group.
        assert_eq!(
            unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
            0,
            "group-staying descendant leaked after {scenario}"
        );
        reaped(gp);
        reaped(op);
        f.fence.shutdown_ready().unwrap();
    }
}
