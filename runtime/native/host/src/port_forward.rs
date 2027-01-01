//! Owner-approved temporary localhost SSH forwarding. The controller checks
//! Paseo approval, VM lifecycle, exact scope and shared HTTP-preview policy
//! before invoking this otherwise pathless helper. No registry is persisted.
//! A closed input pipe or any input cancels the lease; the same supervised
//! owner session also reaps SSH on abnormal helper/controller loss.
use crate::error::{Error, Result};
use std::{
    ffi::{CStr, OsString},
    fs::{self, File},
    io::{self, Write},
    net::Ipv4Addr,
    os::{
        fd::{AsRawFd, FromRawFd, RawFd},
        unix::{
            fs::{DirBuilderExt, FileTypeExt, MetadataExt},
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    time::{Duration, Instant},
};

const SSH: &str = "/usr/bin/ssh";
const TARGET: &str = "ubuntu@127.0.0.1";
pub(crate) const TTL: Duration = Duration::from_secs(3600);
const START: Duration = Duration::from_secs(8);
const CHECK: Duration = Duration::from_secs(3);
const FORWARD: Duration = Duration::from_secs(10);

fn unavailable() -> Error {
    Error::Project("SSH tunnel unavailable")
}
fn denied() -> Error {
    Error::Project("Port forwarding failed (port occupied or SSH forwarding unavailable)")
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Direction {
    HostToVm,
    VmToHost,
}
impl std::str::FromStr for Direction {
    type Err = ();
    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        match s {
            "host_to_vm" => Ok(Self::HostToVm),
            "vm_to_host" => Ok(Self::VmToHost),
            _ => Err(()),
        }
    }
}
#[derive(Clone, Copy, Debug)]
struct Route {
    direction: Direction,
    source: u16,
    listen: u16,
}
impl Route {
    fn new(direction: Direction, source: u16, listen: u16, ssh: u16) -> Result<Self> {
        if ssh < 1024
            || [source, listen]
                .into_iter()
                .any(|port| port < 1024 || [6767, 8765, ssh].contains(&port))
        {
            return Err(Error::Project("Reserved or invalid forwarding port"));
        }
        Ok(Self {
            direction,
            source,
            listen,
        })
    }
    fn flag(self) -> &'static str {
        match self.direction {
            Direction::HostToVm => "-R",
            Direction::VmToHost => "-L",
        }
    }
    fn specification(self) -> String {
        let loopback = Ipv4Addr::LOCALHOST;
        format!("{loopback}:{}:{loopback}:{}", self.listen, self.source)
    }
}
fn file_at(dir: &File, name: &CStr) -> Result<File> {
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error().into());
    }
    let file = unsafe { File::from_raw_fd(fd) };
    let st = file.metadata()?;
    if !st.is_file()
        || st.uid() != unsafe { libc::geteuid() }
        || st.nlink() != 1
        || st.mode() & 0o077 != 0
    {
        return Err(Error::UnsafeDirectory);
    }
    Ok(file)
}
fn private_dir(dir: &File) -> Result<()> {
    let st = dir.metadata()?;
    if !st.is_dir() || st.uid() != unsafe { libc::geteuid() } || st.mode() & 0o077 != 0 {
        return Err(Error::UnsafeDirectory);
    }
    Ok(())
}
fn identity(file: &File) -> Result<(u64, u64)> {
    let st = file.metadata()?;
    Ok((st.dev(), st.ino()))
}
fn contents(file: &File) -> Result<Vec<u8>> {
    use std::os::unix::fs::FileExt;
    let size = file.metadata()?.len();
    if size == 0 || size > 4096 {
        return Err(Error::Invalid);
    }
    let mut raw = vec![0; size as usize];
    file.read_exact_at(&mut raw, 0)?;
    if file.metadata()?.len() != size {
        return Err(Error::Invalid);
    }
    Ok(raw)
}
/// The client private key is checked but never read by this module.
/// Relative fixed filenames are interpreted inside the descriptor-pinned
/// directory in each child (fchdir before exec), not via a supplied path.
struct PinnedSsh {
    dir: File,
    port: u16,
    client: File,
    known: File,
    host: File,
    port_file: File,
}
impl PinnedSsh {
    fn open(dir: File, port: u16) -> Result<Self> {
        private_dir(&dir)?;
        let result = Self {
            client: file_at(&dir, c"client")?,
            known: file_at(&dir, c"known_hosts")?,
            host: file_at(&dir, c"guest-host.pub")?,
            port_file: file_at(&dir, c"port.json")?,
            dir,
            port,
        };
        result.check()?;
        Ok(result)
    }
    fn check(&self) -> Result<()> {
        private_dir(&self.dir)?;
        for (name, file) in [
            (c"client", &self.client),
            (c"known_hosts", &self.known),
            (c"guest-host.pub", &self.host),
            (c"port.json", &self.port_file),
        ] {
            if identity(&file_at(&self.dir, name)?)? != identity(file)? {
                return Err(Error::Project("VM SSH identity changed"));
            }
        }
        let port: u16 =
            serde_json::from_slice(&contents(&self.port_file)?).map_err(|_| Error::Invalid)?;
        if port < 1024 || port != self.port {
            return Err(Error::Invalid);
        }
        let raw = contents(&self.host)?;
        let public = std::str::from_utf8(&raw).map_err(|_| Error::Invalid)?;
        let mut words = public.split_whitespace();
        if words.next() != Some("ssh-ed25519") {
            return Err(Error::Invalid);
        }
        let body = words
            .next()
            .filter(|s| {
                !s.is_empty()
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
            })
            .ok_or(Error::Invalid)?;
        let expected = format!("[127.0.0.1]:{port} ssh-ed25519 {body}\n");
        if contents(&self.known)? != expected.as_bytes() {
            return Err(Error::Project("VM SSH host key metadata changed"));
        }
        Ok(())
    }
    fn command(&self, control: &Path) -> Result<Command> {
        self.check()?;
        let mut cmd = Command::new(SSH);
        cmd.env_clear()
            .env("LC_ALL", "C")
            .args([
                "-F",
                "/dev/null",
                "-p",
                &self.port.to_string(),
                "-i",
                "./client",
                "-o",
                "UserKnownHostsFile=./known_hosts",
                "-o",
                "GlobalKnownHostsFile=/dev/null",
                "-o",
                "StrictHostKeyChecking=yes",
                "-o",
                "HostKeyAlgorithms=ssh-ed25519",
                "-o",
                "IdentitiesOnly=yes",
                "-o",
                "IdentityAgent=none",
                "-o",
                "ForwardAgent=no",
                "-o",
                "ForwardX11=no",
                "-o",
                "BatchMode=yes",
                "-o",
                "ConnectTimeout=5",
                "-o",
                "ExitOnForwardFailure=yes",
                "-o",
                "ServerAliveInterval=10",
                "-o",
                "ServerAliveCountMax=2",
                "-o",
                "ControlPersist=no",
                "-o",
                "UpdateHostKeys=no",
                "-o",
                "PermitLocalCommand=no",
                "-o",
                "ProxyCommand=none",
                "-o",
                "ProxyJump=none",
                "-o",
                "PasswordAuthentication=no",
                "-o",
                "KbdInteractiveAuthentication=no",
                "-o",
                "PreferredAuthentications=publickey",
                "-o",
                "RequestTTY=no",
                "-o",
                "EscapeChar=none",
                "-o",
                "GatewayPorts=no",
                "-S",
            ])
            .arg(control)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let fd = self.dir.as_raw_fd();
        // SAFETY: File remains owned by PinnedSsh until spawn completes.
        // fchdir is async-signal-safe and the private directory is pinned.
        unsafe {
            cmd.pre_exec(move || {
                if libc::fchdir(fd) != 0 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(())
                }
            });
        }
        Ok(cmd)
    }
}
struct ControlDir {
    path: PathBuf,
    dir: File,
}
impl ControlDir {
    fn new() -> Result<Self> {
        // Short fixed parent keeps Unix control socket path within platform
        // limits; the random owner-only directory is never reused.
        for _ in 0..8 {
            let mut r = [0; 16];
            getrandom::getrandom(&mut r).map_err(|_| unavailable())?;
            let path = Path::new("/tmp").join(format!("lyra-pf-{:032x}", u128::from_le_bytes(r)));
            match fs::DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => {
                    let dir = File::open(&path)?;
                    private_dir(&dir)?;
                    return Ok(Self { path, dir });
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.into()),
            }
        }
        Err(unavailable())
    }
    fn socket(&self) -> PathBuf {
        self.path.join("ctl")
    }
    fn still_private(&self) -> Result<()> {
        private_dir(&self.dir)?;
        let live = fs::symlink_metadata(&self.path)?;
        if !live.is_dir() || (live.dev(), live.ino()) != identity(&self.dir)? {
            return Err(Error::UnsafeDirectory);
        }
        Ok(())
    }
    fn ready(&self) -> Result<bool> {
        self.still_private()?;
        match fs::symlink_metadata(self.socket()) {
            Ok(st) if st.file_type().is_socket() && st.uid() == unsafe { libc::geteuid() } => {
                Ok(true)
            }
            Ok(_) => Err(unavailable()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e.into()),
        }
    }
}
impl Drop for ControlDir {
    fn drop(&mut self) {
        if self.still_private().is_err() {
            return;
        }
        let _ = fs::remove_file(self.socket());
        // OpenSSH may leave its socket-create temporary name if killed
        // during bind. Remove only owner sockets with the fixed prefix.
        if let Ok(entries) = fs::read_dir(&self.path) {
            for entry in entries.flatten() {
                if entry
                    .file_name()
                    .to_str()
                    .is_some_and(|s| s.starts_with("ctl."))
                    && fs::symlink_metadata(entry.path()).is_ok_and(|st| {
                        st.file_type().is_socket() && st.uid() == unsafe { libc::geteuid() }
                    })
                {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
        let _ = fs::remove_dir(&self.path);
    }
}
/// Handles are never persisted or reconstructed from a PID. Only an owned,
/// unreaped Child can be signaled; its PID cannot be reused until wait.
struct ManagedChild(Child);
impl ManagedChild {
    fn spawn(cmd: &mut Command) -> Result<Self> {
        Ok(Self(cmd.spawn()?))
    }
    fn alive(&mut self) -> Result<bool> {
        Ok(self.0.try_wait()?.is_none())
    }
    fn stop(&mut self) -> Result<()> {
        if self.0.try_wait()?.is_some() {
            return Ok(());
        }
        if unsafe { libc::kill(self.0.id() as i32, libc::SIGTERM) } < 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() != Some(libc::ESRCH) {
                return Err(err.into());
            }
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if self.0.try_wait()?.is_some() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        self.0.kill()?;
        self.0.wait()?;
        Ok(())
    }
}
impl Drop for ManagedChild {
    fn drop(&mut self) {
        if self.stop().is_err() {
            let _ = self.0.kill();
            // The controller treats abnormal helper exit as uncertain and
            // poisons its anchored Runtime session. Never report a normal
            // rejection if reaping an owned SSH child cannot be established.
            if self.0.wait().is_err() {
                std::process::abort();
            }
        }
    }
}
// The helper has no input commands. EOF, bytes, hangup or invalid fd all
// cancel. poll is bounded even during authentication/control waits.
fn cancelled(fd: RawFd, delay: Duration) -> Result<bool> {
    let deadline = Instant::now() + delay;
    loop {
        let remaining = deadline
            .saturating_duration_since(Instant::now())
            .as_millis()
            .min(i32::MAX as u128) as i32;
        let mut p = libc::pollfd {
            fd,
            events: libc::POLLIN | libc::POLLHUP | libc::POLLERR,
            revents: 0,
        };
        let n = unsafe { libc::poll(&mut p, 1, remaining) };
        if n >= 0 {
            return Ok(n > 0);
        }
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e.into());
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
    }
}
fn run_control(cmd: &mut Command, cancel: RawFd, deadline: Instant) -> Result<ExitStatus> {
    if Instant::now() >= deadline || cancelled(cancel, Duration::ZERO)? {
        return Err(unavailable());
    }
    let mut child = ManagedChild::spawn(cmd)?;
    loop {
        if let Some(status) = child.0.try_wait()? {
            return Ok(status);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() || cancelled(cancel, left.min(Duration::from_millis(20)))? {
            return Err(unavailable());
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    Master,
    Check,
    Forward,
}
fn start(
    ssh: &PinnedSsh,
    route: Route,
    control: &ControlDir,
    cancel: RawFd,
    expires: Instant,
) -> Result<ManagedChild> {
    let path = control.socket();
    let master = start_with(control, cancel, expires, |step| {
        let mut cmd = ssh.command(&path)?;
        match step {
            Step::Master => cmd.args(["-M", "-N", TARGET]),
            Step::Check => cmd.args(["-O", "check", TARGET]),
            Step::Forward => cmd.args([
                "-O",
                "forward",
                route.flag(),
                &route.specification(),
                TARGET,
            ]),
        };
        Ok(cmd)
    })?;
    ssh.check()?;
    Ok(master)
}
/// Readiness checks may repeat, the single -O forward request may not.
fn start_with(
    control: &ControlDir,
    cancel: RawFd,
    expires: Instant,
    mut command: impl FnMut(Step) -> Result<Command>,
) -> Result<ManagedChild> {
    if cancelled(cancel, Duration::ZERO)? || Instant::now() >= expires {
        return Err(unavailable());
    }
    let mut master = ManagedChild::spawn(&mut command(Step::Master)?)?;
    let deadline = (Instant::now() + START).min(expires);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() || !master.alive()? || cancelled(cancel, Duration::ZERO)? {
            return Err(unavailable());
        }
        if control.ready()? {
            let check = run_control(
                &mut command(Step::Check)?,
                cancel,
                (Instant::now() + CHECK).min(deadline),
            )?;
            if check.success() {
                break;
            }
        }
        if cancelled(cancel, left.min(Duration::from_millis(50)))? {
            return Err(unavailable());
        }
    }
    if !control.ready()? || !master.alive()? || cancelled(cancel, Duration::ZERO)? {
        return Err(unavailable());
    }
    let status = run_control(
        &mut command(Step::Forward)?,
        cancel,
        (Instant::now() + FORWARD).min(expires),
    )?;
    if !status.success() || !master.alive()? || cancelled(cancel, Duration::ZERO)? {
        return Err(denied());
    }
    Ok(master)
}
fn keep_lease(master: &mut ManagedChild, cancel: RawFd, expires: Instant) -> Result<()> {
    loop {
        let left = expires.saturating_duration_since(Instant::now());
        if left.is_zero()
            || !master.alive()?
            || cancelled(cancel, left.min(Duration::from_millis(100)))?
        {
            break;
        }
    }
    master.stop()
}
pub(crate) fn helper(args: &mut impl Iterator<Item = OsString>) -> Result<()> {
    fn next<T: std::str::FromStr>(args: &mut impl Iterator<Item = OsString>) -> Result<T> {
        args.next()
            .and_then(|v| v.into_string().ok())
            .and_then(|v| v.parse().ok())
            .ok_or(Error::Invalid)
    }
    let fd: i32 = next(args)?;
    let port: u16 = next(args)?;
    let direction: Direction = next(args)?;
    let source: u16 = next(args)?;
    let listen: u16 = next(args)?;
    if args.next().is_some() || fd < 3 || unsafe { libc::fcntl(fd, libc::F_GETFD) } < 0 {
        return Err(Error::Invalid);
    }
    let dir = unsafe { File::from_raw_fd(fd) };
    if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
        return Err(io::Error::last_os_error().into());
    }
    let expires = Instant::now() + TTL;
    let setup = (|| {
        let route = Route::new(direction, source, listen, port)?;
        let ssh = PinnedSsh::open(dir, port)?;
        let control = ControlDir::new()?;
        let master = start(&ssh, route, &control, libc::STDIN_FILENO, expires)?;
        Ok::<_, Error>((ssh, control, master))
    })();
    let mut stdout = io::stdout().lock();
    let (_ssh, _control, mut master) = match setup {
        Ok(resources) => resources,
        Err(_) => {
            // Ordinary startup rejection (including an occupied port) is
            // distinct from panic, signal, malformed protocol or reaping
            // failure. All owned children were reaped before this receipt.
            stdout.write_all(b"failed\n")?;
            stdout.flush()?;
            return Ok(());
        }
    };
    // Publish only after the actual forward was acknowledged by the one
    // pinned master. After readiness, nonzero exit is uncertain to owner.
    stdout.write_all(b"ready\n")?;
    stdout.flush()?;
    drop(stdout);
    keep_lease(&mut master, libc::STDIN_FILENO, expires)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader},
        net::{TcpListener, TcpStream},
        os::unix::{
            fs::{symlink, OpenOptionsExt, PermissionsExt},
            net::UnixStream,
        },
        sync::mpsc,
    };
    struct Fx {
        path: PathBuf,
    }
    impl Fx {
        fn new() -> Self {
            let mut r = [0; 16];
            getrandom::getrandom(&mut r).unwrap();
            let path = std::env::temp_dir()
                .join(format!("lyra-forward-test-{:032x}", u128::from_le_bytes(r)));
            fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
            for (name, data) in [
                ("client", b"disposable mock, not a key".as_slice()),
                ("guest-host.pub", b"ssh-ed25519 YWJj placeholder\n"),
                ("known_hosts", b"[127.0.0.1]:12345 ssh-ed25519 YWJj\n"),
                ("port.json", b"12345"),
            ] {
                let mut f = fs::OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .mode(0o600)
                    .open(path.join(name))
                    .unwrap();
                f.write_all(data).unwrap();
            }
            Self { path }
        }
        fn ssh(&self) -> Result<PinnedSsh> {
            PinnedSsh::open(File::open(&self.path)?, 12345)
        }
    }
    impl Drop for Fx {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
    #[test]
    fn both_loopback_directions_and_reserved_ports() {
        let r = Route::new(Direction::HostToVm, 3000, 4321, 12345).unwrap();
        assert_eq!(r.flag(), "-R");
        assert_eq!(r.specification(), "127.0.0.1:4321:127.0.0.1:3000");
        let r = Route::new(Direction::VmToHost, 3000, 4321, 12345).unwrap();
        assert_eq!(r.flag(), "-L");
        assert_eq!(r.specification(), "127.0.0.1:4321:127.0.0.1:3000");
        for bad in [0, 22, 1023, 6767, 8765, 12345] {
            assert!(Route::new(Direction::HostToVm, bad, 4321, 12345).is_err());
            assert!(Route::new(Direction::VmToHost, 3000, bad, 12345).is_err());
        }
        assert!("other".parse::<Direction>().is_err());
    }
    #[test]
    fn checked_identity_files_and_fixed_command() {
        let fx = Fx::new();
        let ssh = fx.ssh().unwrap();
        let control = ControlDir::new().unwrap();
        let mut cmd = ssh.command(&control.socket()).unwrap();
        let args = cmd
            .get_args()
            .map(|x| x.to_string_lossy().to_string())
            .collect::<Vec<_>>();
        assert_eq!(cmd.get_program(), SSH);
        for fixed in [
            "-F",
            "/dev/null",
            "./client",
            "UserKnownHostsFile=./known_hosts",
            "StrictHostKeyChecking=yes",
            "ProxyCommand=none",
            "ForwardAgent=no",
            "UpdateHostKeys=no",
            "GatewayPorts=no",
        ] {
            assert!(args.contains(&fixed.to_string()));
        }
        // OpenSSH's -G option only prints config and does not connect. This
        // checks the installed binary accepts the exact fixed options.
        cmd.args(["-G", TARGET]).stdout(Stdio::piped());
        let output = cmd.output().unwrap();
        assert!(output.status.success());
        let config = String::from_utf8_lossy(&output.stdout);
        assert!(config.lines().any(|line| line == "identityfile ./client"));
        assert!(config
            .lines()
            .any(|line| line == "userknownhostsfile ./known_hosts"));
        assert!(config.lines().any(|line| line == "hostname 127.0.0.1"));
        assert!(config.lines().any(
            |line| line == "stricthostkeychecking true" || line == "stricthostkeychecking yes"
        ));
        fs::rename(fx.path.join("client"), fx.path.join("old")).unwrap();
        symlink(fx.path.join("old"), fx.path.join("client")).unwrap();
        assert!(ssh.check().is_err());
        assert!(fx.ssh().is_err());
    }
    #[test]
    fn wrong_pin_port_mode_and_replaced_inode_are_rejected() {
        let x = Fx::new();
        let ssh = x.ssh().unwrap();
        fs::write(x.path.join("known_hosts"), b"wrong").unwrap();
        assert!(ssh.check().is_err());
        let x = Fx::new();
        fs::write(x.path.join("port.json"), b"12346").unwrap();
        assert!(x.ssh().is_err());
        let x = Fx::new();
        fs::set_permissions(x.path.join("client"), fs::Permissions::from_mode(0o644)).unwrap();
        assert!(x.ssh().is_err());
        let x = Fx::new();
        fs::hard_link(x.path.join("client"), x.path.join("alias")).unwrap();
        assert!(x.ssh().is_err());
        let x = Fx::new();
        let ssh = x.ssh().unwrap();
        fs::copy(x.path.join("client"), x.path.join("replacement")).unwrap();
        fs::rename(x.path.join("replacement"), x.path.join("client")).unwrap();
        assert!(ssh.check().is_err());
    }
    #[test]
    fn unexpected_control_file_is_rejected_and_cleaned() {
        let c = ControlDir::new().unwrap();
        let d = c.path.clone();
        assert!(!c.ready().unwrap());
        fs::write(c.socket(), b"fake").unwrap();
        assert!(c.ready().is_err());
        drop(c);
        assert!(!d.exists());
    }
    #[test]
    fn one_forward_request_on_success_or_failure() {
        use std::os::unix::net::UnixListener;
        for success in [true, false] {
            let control = ControlDir::new().unwrap();
            let socket = UnixListener::bind(control.socket()).unwrap();
            let (cancel, _keep) = UnixStream::pair().unwrap();
            let mut steps = Vec::new();
            let result = start_with(
                &control,
                cancel.as_raw_fd(),
                Instant::now() + Duration::from_secs(3),
                |step| {
                    steps.push(step);
                    let mut cmd = match step {
                        Step::Master => {
                            let mut cmd = Command::new("/bin/sleep");
                            cmd.arg("30");
                            cmd
                        }
                        Step::Check => Command::new("/usr/bin/true"),
                        Step::Forward => Command::new(if success {
                            "/usr/bin/true"
                        } else {
                            "/usr/bin/false"
                        }),
                    };
                    cmd.stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null());
                    Ok(cmd)
                },
            );
            assert_eq!(steps, [Step::Master, Step::Check, Step::Forward]);
            if success {
                let mut child = result.unwrap();
                assert!(child.alive().unwrap());
                child.stop().unwrap();
            } else {
                assert!(result.is_err());
            }
            drop(socket);
        }
    }
    #[test]
    fn control_timeout_and_cancellation_reap_owned_child() {
        let (reader, writer) = UnixStream::pair().unwrap();
        let mut cmd = Command::new("/bin/sleep");
        cmd.arg("30");
        assert!(run_control(
            &mut cmd,
            reader.as_raw_fd(),
            Instant::now() + Duration::from_millis(30)
        )
        .is_err());
        drop(writer);
        assert!(run_control(
            &mut cmd,
            reader.as_raw_fd(),
            Instant::now() + Duration::from_secs(30)
        )
        .is_err());
        let mut child = ManagedChild::spawn(&mut cmd).unwrap();
        child.stop().unwrap();
        assert!(!child.alive().unwrap());
        child.stop().unwrap();
    }
    /// Disposable mock child for a real local listener, with no SSH/network
    /// auth. No-op in ordinary discovery; activated only by these fixtures.
    #[test]
    fn mock_listener_child() {
        if std::env::var("LYRA_PF_TEST_MOCK").ok().as_deref() != Some("1") {
            return;
        }
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        println!("MOCK_PORT:{}", listener.local_addr().unwrap().port());
        io::stdout().flush().unwrap();
        std::thread::sleep(Duration::from_secs(30));
    }
    fn mock_listener() -> (ManagedChild, u16, std::thread::JoinHandle<()>) {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args([
            "--exact",
            "port_forward::tests::mock_listener_child",
            "--nocapture",
        ])
        .env("LYRA_PF_TEST_MOCK", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
        let mut child = ManagedChild::spawn(&mut cmd).unwrap();
        let out = child.0.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        let reader = std::thread::spawn(move || {
            for line in BufReader::new(out)
                .lines()
                .map_while(std::result::Result::ok)
            {
                if let Some((_, port)) = line.split_once("MOCK_PORT:") {
                    if let Ok(p) = port.trim().parse::<u16>() {
                        let _ = tx.send(p);
                    }
                }
            }
        });
        let port = match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(p) => p,
            Err(e) => {
                drop(child);
                reader.join().unwrap();
                panic!("Mock listener unavailable: {e}");
            }
        };
        (child, port, reader)
    }
    #[test]
    fn lease_expires_and_releases_real_mock_local_listener() {
        let (mut child, port, thread) = mock_listener();
        let (cancel, _keep) = UnixStream::pair().unwrap();
        assert!(TcpStream::connect_timeout(
            &(Ipv4Addr::LOCALHOST, port).into(),
            Duration::from_secs(1)
        )
        .is_ok());
        keep_lease(
            &mut child,
            cancel.as_raw_fd(),
            Instant::now() + Duration::from_millis(50),
        )
        .unwrap();
        assert!(!child.alive().unwrap());
        thread.join().unwrap();
        assert!(TcpStream::connect_timeout(
            &(Ipv4Addr::LOCALHOST, port).into(),
            Duration::from_secs(1)
        )
        .is_err());
    }
    #[test]
    fn controller_eof_and_unexpected_bytes_cancel_immediately() {
        for write_byte in [false, true] {
            let (mut child, port, thread) = mock_listener();
            let (cancel, mut peer) = UnixStream::pair().unwrap();
            if write_byte {
                peer.write_all(b"x").unwrap();
            } else {
                drop(peer);
            }
            let start = Instant::now();
            keep_lease(&mut child, cancel.as_raw_fd(), Instant::now() + TTL).unwrap();
            assert!(start.elapsed() < Duration::from_secs(3));
            assert!(!child.alive().unwrap());
            thread.join().unwrap();
            assert!(TcpStream::connect_timeout(
                &(Ipv4Addr::LOCALHOST, port).into(),
                Duration::from_secs(1)
            )
            .is_err());
        }
    }
}
