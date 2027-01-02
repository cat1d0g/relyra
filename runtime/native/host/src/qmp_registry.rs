//! Exact child ownership across the inherited runtime control pipe.
use crate::{
    error::{Error, Result},
    state::StateRoot,
    vm_registry::valid_vm_name,
};
use lyra_runtime_core::{HostTarget, HostVmPlan, QmpChild};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    ffi::OsString,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[cfg(unix)]
#[path = "ordinary_console.rs"]
pub(crate) mod ordinary_console;
#[cfg(unix)]
#[path = "ordinary_generation.rs"]
mod ordinary_generation;
#[cfg(unix)]
pub(crate) use ordinary_generation::CleanTransport;
#[cfg(unix)]
#[path = "ordinary_lifecycle.rs"]
mod ordinary_lifecycle;
#[cfg(unix)]
#[path = "ordinary_bootstrap.rs"]
mod ordinary_bootstrap;
#[cfg(unix)]
#[path = "ordinary_owner_catalog.rs"]
pub(crate) mod ordinary_owner_catalog;

type Reply = (Value, Vec<u8>);
const RESPONSE_TIME: Duration = Duration::from_secs(10);
const TERM_TIME: Duration = Duration::from_secs(3);
const KILL_TIME: Duration = Duration::from_secs(5);

#[derive(Copy, Clone, PartialEq)]
enum Phase {
    Greeting,
    Capabilities,
    Response,
    Activating,
    ShutdownResponse,
    ShutdownWaiting,
    Terminating,
    Killing,
}
struct Operation {
    ticket: u64,
    phase: Phase,
    deadline: Instant,
    status_query: bool,
    shutdown_limit: Duration,
}
struct Owned {
    child: QmpChild,
    owner: u64,
    handle: u64,
    ready: bool,
    managed: bool,
    active: bool,
    sequence: u64,
    failed: bool,
    pending: Option<Operation>,
    running_proof: Option<(u64, Instant)>,
    #[cfg(unix)]
    serial: Option<ordinary_console::OrdinarySerial>,
    #[cfg(unix)]
    launched_ssh: Option<local_ssh_read::LaunchSsh>,
    #[cfg(unix)]
    diagnostic_sequence: u64,
    #[cfg(unix)]
    diagnostic: Option<local_ssh_read::Job>,
}
impl Drop for Owned {
    fn drop(&mut self) {
        #[cfg(unix)]
        drop(self.serial.take());
        // A read job is exact-generation owned and must close before QEMU
        // cleanup. Its Drop is bounded and exits on uncertain ownership.
        #[cfg(unix)]
        drop(self.diagnostic.take());
        // Never claim a clean worker exit while an owned child may still live.
        if self.child.abort_bounded().is_err() {
            std::process::exit(1);
        }
    }
}
impl Owned {
    fn start(args: Vec<String>, owner: u64, handle: u64) -> Result<Self> {
        let child = QmpChild::start(args.into_iter().map(OsString::from).collect())?;
        Ok(Self {
            child,
            owner,
            handle,
            ready: false,
            managed: false,
            active: false,
            sequence: 0,
            failed: false,
            pending: None,
            running_proof: None,
            #[cfg(unix)]
            serial: None,
            #[cfg(unix)]
            launched_ssh: None,
            #[cfg(unix)]
            diagnostic_sequence: 0,
            #[cfg(unix)]
            diagnostic: None,
        })
    }

    fn send(&mut self, command: &str, ticket: u64) -> Result<()> {
        let mut bytes = serde_json::to_vec(&json!({"execute":command,"id":ticket}))
            .map_err(|_| Error::Invalid)?;
        bytes.push(b'\n');
        self.child.send_control(&bytes).map_err(|_| {
            self.failed = true;
            Error::Project("QMP closed")
        })
    }

    // Only the first call writes a command. Later calls collect the exact
    // ticket; the worker never retries on a lost response or on timeout.
    fn begin(&mut self, op: &str, h: &Value) -> Result<Reply> {
        #[cfg(unix)]
        if self
            .diagnostic
            .as_mut()
            .is_some_and(|j| j.expired() && j.refresh(false, self.sequence))
        {
            drop(self.diagnostic.take());
        }
        #[cfg(unix)]
        if let Some(job) = self.diagnostic.as_mut() {
            // Normal lifecycle cannot race a live read. The existing
            // emergency abort path remains available, but ends the lease.
            if op == "qmp-abort" {
                job.invalidate();
            } else if matches!(op, "qmp-activate" | "qmp-shutdown" | "direct-read-mac") || (op == "qmp-request"
                && h.get("command").and_then(Value::as_str) != Some("query-status"))
            {
                return Err(Error::Project("Local diagnostic pending"));
            }
        }
        if let Some(active) = &self.pending {
            if op != "qmp-abort" || matches!(active.phase, Phase::Terminating | Phase::Killing) {
                return Err(Error::Project("QMP operation pending"));
            }
            // Explicit failed-start cleanup supersedes the old wait without
            // replaying the old request or allowing its ticket to be collected.
            self.pending = None;
        }
        let ticket = self.sequence.checked_add(1).ok_or(Error::Invalid)?;
        let mut status_query = false;
        let mut shutdown_limit = Duration::ZERO;
        let (phase, limit) = match op {
            "qmp-ready" if !self.failed && !self.ready => (Phase::Greeting, RESPONSE_TIME),
            // Internal direct-owner read only. Neither execute_raw nor the
            // public qmp-request command allowlist accepts this operation.
            #[cfg(unix)]
            "direct-read-mac" if self.owner == DIRECT_OWNER && !self.managed && self.ready && !self.failed => {
                self.send("query-rx-filter", ticket)?;
                (Phase::Response, RESPONSE_TIME)
            }
            "qmp-request" if self.ready && !self.failed => {
                let cmd = text(h, "command")?;
                if !matches!(cmd, "cont" | "query-status" | "system_powerdown")
                    || (self.managed && cmd != "query-status") {
                    return Err(Error::Invalid);
                }
                #[cfg(unix)]
                if let Some(serial) = self.serial.as_mut() {
                    if cmd == "cont" && !serial.ready() {
                        return Err(Error::Project("Терминал VM недоступен"));
                    }
                    if cmd == "system_powerdown" && serial.busy() { serial.retire(); }
                }
                status_query = cmd == "query-status";
                if !status_query {
                    self.running_proof = None;
                }
                self.send(cmd, ticket)?;
                (Phase::Response, RESPONSE_TIME)
            }
            #[cfg(unix)]
            "qmp-activate" if self.managed && self.ready && !self.failed && !self.active => {
                if !self.serial.as_ref().is_some_and(|s| s.ready()) {
                    return Err(Error::Project("Терминал VM недоступен"));
                }
                self.running_proof = None;
                self.send("cont", ticket)?;
                (Phase::Activating, RESPONSE_TIME)
            }
            "qmp-shutdown" if self.ready && !self.failed && (!self.managed || self.active) => {
                let timeout = number(h, "timeout")?;
                if !(1..=60).contains(&timeout) { return Err(Error::Invalid); }
                if self.child.poll()?.is_some() { return Ok((json!({"ok":true}), vec![])); }
                #[cfg(unix)]
                if let Some(serial) = self.serial.as_mut().filter(|s| s.busy()) { serial.retire(); }
                self.running_proof = None;
                shutdown_limit = Duration::from_secs(u64::from(timeout));
                self.send("system_powerdown", ticket)?;
                (Phase::ShutdownResponse, RESPONSE_TIME)
            }
            "qmp-abort" => {
                #[cfg(unix)]
                if let Some(serial) = self.serial.as_mut() { serial.retire(); }
                self.running_proof = None;
                self.child.signal(false)?;
                self.failed = true;
                (Phase::Terminating, TERM_TIME)
            }
            _ => return Err(Error::Invalid),
        };
        self.sequence = ticket;
        self.pending = Some(Operation {
            ticket,
            phase,
            deadline: Instant::now() + limit,
            status_query,
            shutdown_limit,
        });
        self.collect(ticket)
    }

    fn collect(&mut self, ticket: u64) -> Result<Reply> {
        if self.pending.as_ref().map(|p| p.ticket) != Some(ticket) {
            return Err(Error::Project("Unknown QMP operation"));
        }
        let mut op = self.pending.take().unwrap();
        let reply = self.advance(&mut op);
        match reply {
            Ok(Some(data)) => Ok((json!({"ok":true}), data)),
            Ok(None) => {
                self.pending = Some(op);
                Ok((json!({"ok":true,"pending":true,"ticket":ticket}), vec![]))
            }
            Err(e) => {
                if op.status_query {
                    self.running_proof = None;
                }
                if !matches!(e, Error::Project("QMP request failed" | "Guest did not shut down; VM remains running")) {
                    self.failed = true;
                }
                Err(e)
            }
        }
    }

    fn advance(&mut self, op: &mut Operation) -> Result<Option<Vec<u8>>> {
        if op.phase == Phase::ShutdownWaiting {
            if self.child.poll()?.is_some() { return Ok(Some(vec![])); }
            if Instant::now() >= op.deadline {
                // Graceful timeout is not permission to signal or release the
                // exact still-running generation. Explicit abort stays separate.
                return Err(Error::Project("Guest did not shut down; VM remains running"));
            }
            return Ok(None);
        }
        if matches!(op.phase, Phase::Terminating | Phase::Killing) {
            if self.child.poll()?.is_some() {
                return Ok(Some(vec![]));
            }
            if Instant::now() >= op.deadline {
                if op.phase == Phase::Killing {
                    return Err(Error::Project("Could not stop owned QEMU"));
                }
                self.child.signal(true)?;
                op.phase = Phase::Killing;
                op.deadline = Instant::now() + KILL_TIME;
            }
            return Ok(None);
        }
        // Never wait on guest I/O, and bound work even while events stream.
        // Consume one line per poll: a corrupt/oversize stream remains bounded
        // by the core reader limits and the fixed operation deadline.
        if Instant::now() >= op.deadline {
            return Err(Error::Project("QMP timeout"));
        }
        let line = match self.child.next(Duration::ZERO) {
            Ok(line) => line,
            Err(e) if e.kind() == std::io::ErrorKind::TimedOut => return Ok(None),
            Err(_) => return Err(Error::Project("QMP closed")),
        };
        let msg = crate::strict_json::parse(&line).map_err(|_| Error::Project("QMP closed"))?;
        if op.phase == Phase::Greeting {
            if !msg.get("QMP").is_some_and(Value::is_object) {
                return Err(Error::Project("QMP greeting missing"));
            }
            self.send("qmp_capabilities", op.ticket)?;
            op.phase = Phase::Capabilities;
            return Ok(None);
        }
        if msg.get("event").and_then(Value::as_str).is_some() {
            return Ok(None);
        }
        if msg.get("id").and_then(Value::as_u64) != Some(op.ticket) {
            return Err(Error::Project("Unexpected QMP response"));
        }
        if msg.get("error").is_some() && msg.get("return").is_none() {
            return Err(Error::Project("QMP request failed"));
        }
        let result = msg
            .get("return")
            .filter(|_| msg.get("error").is_none())
            .ok_or(Error::Project("QMP closed"))?;
        if op.phase == Phase::Capabilities {
            self.ready = true;
            Ok(Some(vec![]))
        } else if op.phase == Phase::Activating {
            if !result.is_object() || self.child.poll()?.is_some() {
                return Err(Error::Project("QMP activation failed"));
            }
            self.active = true;
            Ok(Some(vec![]))
        } else if op.phase == Phase::ShutdownResponse {
            if !result.is_object() { return Err(Error::Project("QMP request failed")); }
            op.phase = Phase::ShutdownWaiting;
            op.deadline = Instant::now() + op.shutdown_limit;
            self.advance(op)
        } else {
            if op.status_query {
                self.running_proof = (result.get("status").and_then(Value::as_str)
                    == Some("running"))
                .then_some((op.ticket, Instant::now()));
            }
            Ok(Some(
                serde_json::to_vec(result).map_err(|_| Error::Invalid)?,
            ))
        }
    }
}

#[cfg(unix)]
fn verify_runtime_guard(f: &std::fs::File, root: &StateRoot) -> Result<()> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::MetadataExt;
    let err = || Error::Project("QEMU requires the supervised runtime launcher");

    let fdmeta = f.metadata()?;
    let saved = std::fs::symlink_metadata(root.path().join(".runtime-supervisor.lock"))?;
    let parent = unsafe { libc::getppid() };
    if parent <= 1
        || unsafe { libc::getpgrp() } != parent
        || unsafe { libc::getsid(0) } != parent
        || !saved.is_file()
        || saved.mode() & 0o077 != 0
        || saved.nlink() != 1
        || saved.uid() != unsafe { libc::getuid() }
        || saved.dev() != fdmeta.dev()
        || saved.ino() != fdmeta.ino()
        || unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0
    {
        return Err(err());
    }
    Ok(())
}

#[cfg(unix)]
impl RuntimeGuard {
    pub(crate) fn verify(&self, root: &StateRoot) -> Result<()> {
        verify_runtime_guard(&self.0, root)
    }
}

/// Read-only clone of the inherited runtime supervisor proof, scoped to
/// this listener. It cannot run QMP commands or admit another owner.
#[cfg(unix)]
pub(crate) struct RuntimeGuard(std::fs::File);

#[derive(Default)]
pub struct Registry {
    #[cfg(unix)]
    guard: Option<std::fs::File>,
    children: HashMap<(PathBuf, String), Owned>,
    #[cfg(unix)]
    generations: HashMap<(PathBuf, String), ordinary_generation::Generation>,
    #[cfg(unix)]
    registrations: HashMap<(PathBuf, String),crate::owner::ordinary_registration::Registration>,
    #[cfg(unix)]
    stopped_inventory: HashMap<(PathBuf,u64),bool>,
    #[cfg(unix)]
    stopped_rebinds: HashMap<(PathBuf,String),Value>,
    #[cfg(unix)]
    actions: HashMap<(PathBuf,String),ordinary_lifecycle::Job>,
    next: u64,
}
fn text<'a>(h: &'a Value, key: &str) -> Result<&'a str> {
    h.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.contains('\0'))
        .ok_or(Error::Invalid)
}
fn number(h: &Value, key: &str) -> Result<u32> {
    h.get(key)
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .ok_or(Error::Invalid)
}
fn port(h: &Value, key: &str) -> Result<u32> {
    if h.get(key).is_some_and(Value::is_null) {
        return Ok(0);
    }
    number(h, key)
}
fn boolean(h: &Value, key: &str) -> Result<bool> {
    h.get(key).and_then(Value::as_bool).ok_or(Error::Invalid)
}
fn safe_file(path: &Path) -> Result<()> {
    let meta = std::fs::symlink_metadata(path)?;
    if !meta.file_type().is_file() || path.canonicalize()? != path {
        return Err(Error::Invalid);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        extern "C" {
            fn getuid() -> u32;
        }
        if meta.uid() != unsafe { getuid() } || meta.mode() & 0o077 != 0 || meta.nlink() != 1 {
            return Err(Error::Invalid);
        }
    }
    Ok(())
}
fn check_console(path: &Path) -> Result<PathBuf> {
    if path.file_name().and_then(|n| n.to_str()) != Some("serial.sock") {
        return Err(Error::Invalid);
    }
    let parent = path.parent().ok_or(Error::Invalid)?;
    let dir = parent.canonicalize()?;
    if dir.parent() != Some(Path::new("/tmp").canonicalize()?.as_path())
        || !dir
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("lyra-qc-"))
    {
        return Err(Error::Invalid);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        extern "C" {
            fn getuid() -> u32;
        }
        let md = std::fs::symlink_metadata(parent)?;
        if !md.is_dir() || md.mode() & 0o077 != 0 || md.uid() != unsafe { getuid() } {
            return Err(Error::Invalid);
        }
    }
    // Preserve the short pathname supplied by the controller on Darwin.
    if std::fs::symlink_metadata(path).is_ok() {
        return Err(Error::Invalid);
    }
    Ok(path.to_owned())
}
// Only installed firmware (or the operator's configured override) is valid;
// an RPC caller cannot point -bios at an arbitrary private host file.
fn firmware(target: &HostTarget, binary: &Path) -> Result<PathBuf> {
    if let Some(configured) = std::env::var_os("LYRA_QEMU_FIRMWARE").filter(|p| !p.is_empty()) {
        return Ok(std::fs::canonicalize(configured)?);
    }
    let dir = binary.parent().ok_or(Error::Invalid)?;
    let parent = dir.parent().ok_or(Error::Invalid)?;
    let name = format!("edk2-{}-code.fd", target.guest_arch);
    let mut roots = vec![
        parent.join("share/qemu").join(&name),
        dir.join("share").join(&name),
        parent.join("share").join(&name),
    ];
    if cfg!(target_os = "linux") {
        roots.extend([
            Path::new("/usr/share/qemu").join(name),
            PathBuf::from(if target.guest_arch == "aarch64" {
                "/usr/share/qemu-efi-aarch64/QEMU_EFI.fd"
            } else {
                "/usr/share/OVMF/OVMF_CODE.fd"
            }),
        ]);
    }
    Ok(roots
        .into_iter()
        .find(|p| p.is_file())
        .ok_or(Error::Project("QEMU firmware not configured for this host"))?
        .canonicalize()?)
}
impl Registry {
    pub fn inherited() -> std::io::Result<Self> {
        #[cfg(unix)]
        {
            use std::os::fd::FromRawFd;
            let Some(value) = std::env::var_os("LYRA_QMP_SUPERVISOR_FD") else {
                return Ok(Self::default());
            };
            let fd = value
                .to_str()
                .and_then(|v| v.parse::<i32>().ok())
                .filter(|v| *v >= 3)
                .ok_or(std::io::ErrorKind::InvalidInput)?;
            // This process starts single-threaded; subsequent execs must not
            // inherit a lock, or stale QEMU/helpers can pin unrelated restarts.
            std::env::remove_var("LYRA_QMP_SUPERVISOR_FD");
            let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
            if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) } < 0
            {
                return Err(std::io::Error::last_os_error());
            }
            let copy = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) };
            if copy < 0 {
                return Err(std::io::Error::last_os_error());
            }
            // copy is a fresh, owned descriptor, not the untrusted input.
            Ok(Self {
                guard: Some(unsafe { std::fs::File::from_raw_fd(copy) }),
                ..Default::default()
            })
        }
        #[cfg(not(unix))]
        {
            Ok(Self::default())
        }
    }
    #[cfg(unix)]
    pub(crate) fn runtime_guard(&self, root: &StateRoot) -> Result<RuntimeGuard> {
        self.check_guard(root)?;
        let guard = RuntimeGuard(self.guard.as_ref().ok_or(Error::Invalid)?.try_clone()?);
        guard.verify(root)?;
        Ok(guard)
    }
    pub(crate) fn check_guard(&self, root: &StateRoot) -> Result<()> {
        #[cfg(unix)]
        {
            verify_runtime_guard(
                self.guard.as_ref().ok_or(Error::Project(
                    "QEMU requires the supervised runtime launcher",
                ))?,
                root,
            )
        }
        #[cfg(not(unix))]
        {
            let _ = root;
            Err(Error::Project(
                "QEMU requires the supervised runtime launcher",
            ))
        }
    }
    // A stopped-VM disk effect must share the exact supervised
    // launcher lock AND this worker's child registry. Even a stopped-but-
    // unreleased QMP generation is not proof of safe disk mutation.
    #[cfg(unix)]
    pub(crate) fn admit_stopped_disk_mutation(&self, root: &StateRoot, name: &str) -> Result<()> {
        if !valid_vm_name(name) {
            return Err(Error::Invalid);
        }
        root.verify()?;
        self.check_guard(root)?;
        let key = (root.path().to_owned(), name.to_owned());
        if self.children.contains_key(&key) || self.generations.contains_key(&key) || self.lifecycle_console_busy(root,name) {
            return Err(Error::Project("Сначала остановите preview VM"));
        }
        Ok(())
    }
    pub fn close_root(&mut self, owner: u64) -> Result<()> {
        #[cfg(unix)]
        for owned in self.children.values_mut().filter(|o| o.owner == owner) {
            if let Some(serial) = owned.serial.as_mut() { serial.retire(); }
            if let Some(job) = owned.diagnostic.as_mut() {
                job.invalidate();
            }
        }
        let children: Vec<_> = self
            .children
            .values()
            .filter(|owned| owned.owner == owner)
            .collect();
        // One shutdown budget for the entire root, not eight seconds per VM.
        for (force, grace) in [(false, TERM_TIME), (true, KILL_TIME)] {
            for owned in &children {
                owned.child.signal(force)?;
            }
            let deadline = Instant::now() + grace;
            loop {
                let mut live = false;
                for owned in &children {
                    live |= owned.child.poll()?.is_none();
                }
                if !live {
                    break;
                }
                if Instant::now() >= deadline {
                    if force {
                        return Err(Error::Project("Could not stop owned QEMU"));
                    }
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        self.children.retain(|_, owned| owned.owner != owner);
        #[cfg(unix)]
        self.registrations.retain(|_, r| r.owner != owner);
        #[cfg(unix)]
        self.stopped_inventory.retain(|(_,id),_|*id!=owner);
        #[cfg(unix)]
        if self.stopped_rebinds.values().any(|r|r["owner"].as_u64()==Some(owner)){return Err(Error::Project("Unconfirmed stopped VM registration"));}
        #[cfg(unix)]
        if self.generations.values().any(|g| g.owner == owner) || self.actions.values().any(|j|j.owner==owner) {
            // Controller-side adapter cleanup was not confirmed. Preserve the
            // private directory and fence rather than claim a clean owner exit.
            return Err(Error::Project("VM resources not retired"));
        }
        Ok(())
    }
    #[cfg(unix)]
    pub(crate) fn verify_worktree_vm(
        &mut self, state: &StateRoot, owner: u64, name: &str, handle: u64,
    ) -> Result<()> {
        state.verify()?;
        self.check_guard(state)?;
        let child = self.children.get_mut(&(state.path().to_owned(), name.to_owned()))
            .filter(|c| c.owner == owner && c.handle == handle && c.ready && !c.failed && c.active)
            .ok_or(Error::Invalid)?;
        if child.child.poll()?.is_some() || child.pending.is_some() {
            return Err(Error::Invalid);
        }
        child.serial.as_ref().filter(|s| s.ready()).ok_or(Error::Invalid)?.verify(state, name)
    }
    #[cfg(unix)]
    pub(crate) fn native_file_observe(&self,state:&StateRoot,owner:u64,h:&Value,body:&[u8])->Result<Reply>{
        if !body.is_empty() || h.as_object().map_or(0,|m|m.len())!=4{return Err(Error::Invalid);}
        state.verify()?;self.check_guard(state)?;
        let name=text(h,"name")?;
        if !valid_vm_name(name){return Err(Error::Invalid);}
        let handle=h["generation"].as_u64().ok_or(Error::Invalid)?;
        let generation=self.generations.get(&(state.path().to_owned(),name.to_owned())).ok_or(Error::Invalid)?;
        generation.verify(state,name,owner,handle)?;
        let observation=generation.native_file_observation()?.ok_or(Error::Invalid)?;
        Ok((json!({"ok":true}),observation))
    }
    #[cfg(unix)]
    pub(crate) fn execute_console(&mut self, state: &StateRoot, owner: u64, h: &Value, op: &str, body: &[u8]) -> Result<Reply> {
        state.verify()?;
        self.check_guard(state)?;
        let name=text(h,"name")?;
        if !valid_vm_name(name) { return Err(Error::Invalid); }
        if op=="console-mount-evidence" {
            if h.as_object().map_or(0,|m|m.len())!=5||body.len()>512*1024{return Err(Error::Invalid);}
            let handle=h["handle"].as_u64().ok_or(Error::Invalid)?;
            let terminal=text(h,"terminal")?;
            let files:ordinary_console::FileObservation=serde_json::from_value(crate::strict_json::parse(body).map_err(|_|Error::Invalid)?).map_err(|_|Error::Invalid)?;
            let view=self.owner_mount_evidence(state,owner,name,Some(handle),Some(terminal),&files)?;
            return Ok((json!({"ok":true}),serde_json::to_vec(&view).map_err(|_|Error::Invalid)?));
        }
        let owned=self.children.get_mut(&(state.path().to_owned(), name.to_owned())).ok_or(Error::Project("Сеанс терминала устарел"))?;
        if owned.owner != owner || h["handle"].as_u64() != Some(owned.handle) { return Err(Error::Project("Сеанс терминала устарел")); }
        let exited=owned.child.poll()?.is_some();
        let serial=owned.serial.as_mut().ok_or(Error::Project("Терминал VM недоступен"))?;
        if op=="console-attach" {
            if h.as_object().map_or(0, |fields| fields.len()) != 4 || !body.is_empty() || exited || owned.failed || !owned.ready || owned.pending.is_some() {
                return Err(Error::Invalid);
            }
            return serial.attach(state,name,owned.child.pid());
        }
        if op=="console-publish" && (!owned.managed || owned.pending.is_some() || exited || owned.failed) {
            return Err(Error::Project("Терминал VM недоступен"));
        }
        if owned.managed && !owned.active && op != "console-close" {
            return Err(Error::Project("VM generation is not active"));
        }
        if exited || owned.failed {
            serial.retire();
        } else if op!="console-close" && serial.attached() {
            if let Err(error)=serial.verify(state,name) {
                serial.retire();
                return Err(error);
            }
        }
        serial.operation(h,op,body)
    }
    #[cfg(unix)]
    pub(crate) fn forget_registration(&mut self,state:&StateRoot,name:&str,owner:u64,identity:(u64,u64)){
        let key=(state.path().to_owned(),name.to_owned());
        if self.registrations.get(&key).is_some_and(|r|r.owner==owner&&r.identity()==identity){self.registrations.remove(&key);}
    }

    #[cfg(unix)]
    pub(crate) fn stopped_inventory_ready(&mut self,state:&StateRoot,owner:u64,skills:bool)->Result<bool>{
        state.verify()?;
        let names=state.vm_names()?.into_iter().filter(|n|valid_vm_name(n)).collect::<std::collections::BTreeSet<_>>();
        let registered=self.registrations.iter().filter(|((root,_),r)|root==state.path()&&r.owner==owner&&r.is_ready()).map(|((_,n),_)|n.clone()).collect::<std::collections::BTreeSet<_>>();
        let key=(state.path().to_owned(),owner);
        if names!=registered {self.stopped_inventory.remove(&key);return Ok(false);}
        self.stopped_inventory.insert(key,skills);Ok(true)
    }
    #[cfg(unix)]
    pub(crate) fn stopped_inventory_skills(&self,state:&StateRoot,owner:u64)->Result<Option<bool>>{
        let Some(&skills)=self.stopped_inventory.get(&(state.path().to_owned(),owner)) else{return Ok(None);};
        let names=state.vm_names()?.into_iter().filter(|n|valid_vm_name(n)).collect::<std::collections::BTreeSet<_>>();
        let registered=self.registrations.iter().filter(|((root,_),r)|root==state.path()&&r.owner==owner&&r.is_ready()).map(|((_,n),_)|n.clone()).collect::<std::collections::BTreeSet<_>>();
        if names!=registered{return Err(Error::Project("VM adapter registration changed"));}
        Ok(Some(skills))
    }
    #[cfg(unix)]
    pub(crate) fn stopped_snapshot(&self,state:&StateRoot,owner:u64,name:&str)->Result<Option<(u64,Value)>>{
        let key=(state.path().to_owned(),name.to_owned());
        if self.stopped_rebinds.contains_key(&key){return Err(Error::Project("VM lifecycle operation pending"));}
        let Some(record)=self.registrations.get(&key) else{return Ok(None);};
        // A reaped-but-not-retired child requires existing explicit adapter cleanup.
        if self.children.contains_key(&key)||self.generations.contains_key(&key)||self.lifecycle_console_busy(state,name){return Ok(None);}
        self.admit_stopped_disk_mutation(state,name)?;
        Ok(record.stopped_expected(state,name,owner)?.map(|v|(record.token,v)))
    }
    #[cfg(unix)]
    pub(crate) fn stopped_ports(&self,state:&StateRoot,owner:u64)->Option<Vec<u16>>{
        let mut ports=std::collections::BTreeSet::new();
        for ((root,_),r) in &self.registrations {if root==state.path()&&r.owner==owner {if let Some(port)=r.stopped_port()? {ports.insert(port);}}}
        Some(ports.into_iter().collect())
    }
    #[cfg(unix)]
    pub(crate) fn stopped_reserve(&mut self,state:&StateRoot,owner:u64,name:&str,lease:&str)->Result<()> {
        if self.stopped_rebind_pending(state){return Err(Error::Project("VM lifecycle operation pending"));}
        self.stopped_rebinds.insert((state.path().to_owned(),name.to_owned()),json!({"owner":owner,"lease":lease,"phase":"effect"}));Ok(())
    }
    #[cfg(unix)]
    pub(crate) fn stopped_clear(&mut self,state:&StateRoot,owner:u64,name:&str,lease:&str)->Result<()> {
        let key=(state.path().to_owned(),name.to_owned());
        if self.stopped_rebinds.get(&key)!=Some(&json!({"owner":owner,"lease":lease,"phase":"effect"})){return Err(Error::Invalid);}
        self.stopped_rebinds.remove(&key);Ok(())
    }
    #[cfg(unix)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn stopped_prepare_rebind(&mut self,state:&std::sync::Arc<StateRoot>,home:&Path,owner:u64,name:&str,prior:Option<u64>,identity:(u64,u64),removed:bool,skills:bool,lease:&str)->Result<Value>{
        let key=(state.path().to_owned(),name.to_owned());
        if self.stopped_rebinds.get(&key)!=Some(&json!({"owner":owner,"lease":lease,"phase":"effect"}))||self.registrations.get(&key).map(|r|r.token)!=prior {return Err(Error::Invalid);}
        let next=if removed {
            if state.vm_names()?.iter().any(|n|n==name){return Err(Error::Invalid);}
            self.forget_registration(state,name,owner,identity);None
        }else{
            self.next=self.next.checked_add(1).ok_or(Error::Invalid)?;
            let record=crate::owner::ordinary_registration::Registration::read(state,home,name,owner,self.next,skills,Some(identity))?;
            if record.reply().0.get("compatibility").is_some(){return Err(Error::Invalid);}
            self.registrations.insert(key.clone(),record);Some(self.next)
        };
        let receipt=json!({"owner":owner,"name":name,"prior":prior,"token":next,"identity":identity,"removed":removed,"lease":lease});
        self.stopped_rebinds.insert(key,receipt.clone());Ok(receipt)
    }
    #[cfg(unix)]
    pub(crate) fn stopped_rebind(&mut self,state:&StateRoot,owner:u64,data:&Value,ack:bool)->Result<Reply>{
        let name=text(data,"name")?;let key=(state.path().to_owned(),name.to_owned());
        if self.stopped_rebinds.get(&key)!=Some(data)||data["owner"].as_u64()!=Some(owner){return Err(Error::Invalid);}
        let token=data["token"].as_u64();
        if data["removed"]==true {
            if !ack||token.is_some()||self.registrations.contains_key(&key)||state.vm_names()?.iter().any(|n|n==name){return Err(Error::Invalid);}
        }else{
            let token=token.ok_or(Error::Invalid)?;
            let record=self.registrations.get(&key).ok_or(Error::Invalid)?;
            record.verify_rebind(state,name,owner,token,ack)?;
            if !ack{return Ok(record.reply());}
        }
        self.stopped_rebinds.remove(&key);Ok((json!({"ok":true}),vec![]))
    }
    #[cfg(unix)]
    pub(crate) fn stopped_rebound(&self,state:&StateRoot,name:&str)->bool {!self.stopped_rebinds.contains_key(&(state.path().to_owned(),name.to_owned()))}
    #[cfg(unix)]
    pub(crate) fn stopped_rebind_pending(&self,state:&StateRoot)->bool {self.stopped_rebinds.keys().any(|(root,_)|root==state.path())}

    #[cfg(unix)]
    pub(crate) fn registration(&mut self,state:&std::sync::Arc<StateRoot>,home:&Path,owner:u64,h:&Value,op:&str)->Result<(Value,Vec<u8>)> {
        let name=text(h,"name")?;
        if !valid_vm_name(name){return Err(Error::Invalid)}
        let key=(state.path().to_owned(),name.to_owned());
        if op=="vm-registration-load" {
            if self.stopped_rebinds.contains_key(&key){return Err(Error::Project("VM lifecycle operation pending"));}
            if h.as_object().map_or(0,|v|v.len())!=5{return Err(Error::Invalid)}
            if self.registrations.get(&key).is_some_and(|r|r.owner!=owner){return Err(Error::Invalid)}
            let skills=boolean(h,"skills")?;
            let expected=if h["identity"].is_null(){None}else{Some(serde_json::from_value(h["identity"].clone()).map_err(|_|Error::Invalid)?)};
            self.next=self.next.checked_add(1).ok_or(Error::Invalid)?;
            let record=crate::owner::ordinary_registration::Registration::read(state,home,name,owner,self.next,skills,expected)?;
            let reply=record.reply();self.registrations.insert(key,record);return Ok(reply)
        }
        let token=h["token"].as_u64().ok_or(Error::Invalid)?;
        if h.as_object().map_or(0,|v|v.len())!=5{return Err(Error::Invalid)}
        let record=self.registrations.get_mut(&key).ok_or(Error::Invalid)?;
        match op {
            "vm-registration-confirm"=>record.confirm_legacy(state,name,owner,token,serde_json::from_value(h["identity"].clone()).map_err(|_|Error::Invalid)?)?,
            "vm-registration-preflight"=> {record.admit(state,name,owner,token,&h["pending"])?;},
            _=>return Err(Error::Invalid),
        }
        Ok((json!({"ok":true}),vec![]))
    }

    pub fn execute(&mut self,state:&StateRoot,owner:u64,h:&Value,op:&str)->Result<Reply>{
        #[cfg(unix)]
        if let Some(job)=self.actions.get(&(state.path().to_owned(),text(h,"name")?.to_owned())) {
            if (matches!(op,"qmp-prepare"|"qmp-spawn"|"qmp-ready"|"qmp-activate"|"qmp-shutdown"|"qmp-abort"|"qmp-release"|"qmp-retire") || op=="qmp-result"&&job.qmp_waiting()
                || op=="qmp-request"&&h["command"]!="query-status") {
            return Err(Error::Project("VM lifecycle operation pending"));
            }
        }
        self.execute_raw(state,owner,h,op)
    }
    fn execute_raw(
        &mut self,
        state: &StateRoot,
        owner: u64,
        h: &Value,
        op: &str,
    ) -> Result<(Value, Vec<u8>)> {
        let name = text(h, "name")?;
        if !valid_vm_name(name) {
            return Err(Error::Invalid);
        }
        let key = (state.path().to_owned(), name.to_owned());
        #[cfg(unix)]
        if op == "qmp-prepare" {
            let boot=match (self.registrations.get(&key),h.get("registration"),h.get("pending")) {
                (Some(record),Some(token),Some(pending)) if h.as_object().map_or(0,|v|v.len())==5=>record.admit(state,name,owner,token.as_u64().ok_or(Error::Invalid)?,pending)?,
                // Existing low-level fixture API cannot bypass an actual registered owner.
                (None,None,None) if h.as_object().map_or(0,|v|v.len())==3=>None,
                _=>return Err(Error::Invalid),
            };
            self.admit_stopped_disk_mutation(state, name)?;
            let count = self.generations.len() + self.children.values().filter(|c| !c.managed).count();
            if count >= 128 { return Err(Error::Project("VM resource limit")); }
            self.next = self.next.checked_add(1).ok_or(Error::Invalid)?;
            let skill_username=if self.registrations.get(&key).is_some_and(|r|r.skills_required()) {
                boot.as_ref().map(|b|b.skill_only_username(state,name)).transpose()?.flatten()
            }else{None};
            let mut generation = ordinary_generation::Generation::prepare(state, name, owner, self.next)?;
            generation.bind_registration(boot);
            let prepared=(||{
                generation.verify_launch(state,name,owner,self.next)?;
                if let Some(username)=&skill_username{generation.prepare_native_skill(state,name,username)?;}
                generation.verify_launch(state,name,owner,self.next)
            })();
            if let Err(error)=prepared{
                generation.retire(state,name,owner,self.next)?;return Err(error)
            }
            let directory = generation.directory().to_str().ok_or(Error::Invalid)?.to_owned();
            self.generations.insert(key, generation);
            return Ok((json!({"ok":true,"generation":self.next,"directory":directory}), vec![]));
        }
        #[cfg(unix)]
        if op == "qmp-retire" {
            if h.as_object().map_or(0, |v| v.len()) != 4 { return Err(Error::Invalid); }
            state.verify()?;
            self.check_guard(state)?;
            if self.children.contains_key(&key) { return Err(Error::Project("VM child not reaped and released")); }
            let generation = self.generations.get(&key).ok_or(Error::Invalid)?;
            let handle = h.get("generation").and_then(Value::as_u64).ok_or(Error::Invalid)?;
            generation.retire(state,name,owner,handle)?;
            self.generations.remove(&key);
            return Ok((json!({"ok":true}), vec![]));
        }
        if matches!(op, "qmp-spawn" | "qmp-smoke") {
            if self.children.contains_key(&key) { return Err(Error::Project("VM already running")); }
            state.verify()?;
            self.check_guard(state)?;
            let managed = op == "qmp-spawn";
            #[cfg(unix)]
            let reserved = if managed {
                if h.as_object().map_or(0, |v| v.len()) != 14 { return Err(Error::Invalid); }
                let handle = h.get("generation").and_then(Value::as_u64).ok_or(Error::Invalid)?;
                let generation = self.generations.get(&key).ok_or(Error::Invalid)?;
                generation.verify_launch(state,name,owner,handle)?;
                generation.check_plan(h)?;
                if generation.started { return Err(Error::Project("VM generation already consumed")); }
                Some((handle,generation.console()))
            } else {
                if self.generations.contains_key(&key) || self.generations.len() + self.children.values().filter(|c| !c.managed).count() >=128 {
                    return Err(Error::Project("VM already running or reserved"));
                }
                None
            };
            #[cfg(not(unix))]
            let reserved: Option<(u64,PathBuf)> = None;
            let target = HostTarget::current().map_err(Error::Project)?;
            let binary = crate::binary(&target)?;
            if Path::new(text(h, "binary")?) != binary { return Err(Error::Invalid); }
            let args = if !managed {
                target.smoke_args(binary.to_str().ok_or(Error::Invalid)?).map_err(|_| Error::Invalid)?
            } else {
                let expected = match h.get("expected_revision") {
                    Some(Value::Null) => None,
                    Some(Value::String(s)) => Some(s.as_str()),
                    _ => return Err(Error::Invalid),
                };
                let network = match text(h, "network")? {
                    "offline" => 1, "proxy-lab" => 2, "socks5" => 3,
                    _ => return Err(Error::Invalid),
                };
                checked_launch_args(state,&target,&binary,CheckedLaunch {
                    name, expected_revision: expected,
                    console: &reserved.as_ref().ok_or(Error::Invalid)?.1,
                    memory: number(h,"memory")?, cpus: number(h,"cpus")?, network,
                    ssh_port: port(h,"ssh_port")?, fixture_port: port(h,"fixture_port")?,
                    files: boolean(h,"files")?, bridge: boolean(h,"bridge")?,
                },Some(Path::new(text(h,"firmware")?)))?
            };
            let handle = match &reserved {
                Some((handle,_)) => *handle,
                None => { self.next = self.next.checked_add(1).ok_or(Error::Invalid)?; self.next }
            };
            #[cfg(unix)]
            let launched_ssh = if managed {
                let requested = port(h,"ssh_port")?;
                if requested == 0 { None } else { Some(local_ssh_read::LaunchSsh::capture(state,name,u16::try_from(requested).map_err(|_| Error::Invalid)?)?) }
            } else { None };
            #[cfg(unix)]
            let serial = if let Some((_,console)) = &reserved {
                Some(ordinary_console::OrdinarySerial::capture(state,name,console)?)
            } else { None };
            #[cfg(unix)]
            if managed {
                let generation=self.generations.get_mut(&key).ok_or(Error::Invalid)?;
                generation.verify_launch(state,name,owner,handle)?;
                generation.started=true; // consume before the child side effect
            }
            let mut owned=Owned::start(args,owner,handle)?;
            owned.managed=managed;
            #[cfg(unix)] { owned.launched_ssh=launched_ssh; owned.serial=serial; }
            let pid=owned.child.pid();
            self.children.insert(key,owned);
            return Ok((json!({"ok":true,"pid":pid,"handle":handle}),vec![]));
        }
        #[cfg(unix)]
        if op == "qmp-activate" || (op == "qmp-result" && self.children.get(&key)
                .and_then(|c| c.pending.as_ref()).is_some_and(|p| p.phase == Phase::Activating)) {
            state.verify()?;
            self.check_guard(state)?;
            let handle=h.get("handle").and_then(Value::as_u64).ok_or(Error::Invalid)?;
            let generation=self.generations.get(&key).ok_or(Error::Invalid)?;
            generation.verify_launch(state,name,owner,handle)?;
            generation.native_files_ready()?;
        }
        let owned = self.children.get_mut(&key).ok_or(Error::Project("Unknown QEMU child"))?;
        if owned.owner != owner || h.get("handle").and_then(Value::as_u64) != Some(owned.handle) {
            return Err(Error::Project("Unknown QEMU child"));
        }
        if (op == "qmp-activate" && h.as_object().map_or(0, |v| v.len()) != 4)
            || (op == "qmp-shutdown" && h.as_object().map_or(0, |v| v.len()) != 5) { return Err(Error::Invalid); }
        match op {
            "qmp-ready" | "qmp-request" | "qmp-activate" | "qmp-shutdown" | "qmp-abort" => owned.begin(op, h),
            "qmp-result" => owned.collect(
                h.get("ticket")
                    .and_then(Value::as_u64)
                    .ok_or(Error::Invalid)?,
            ),
            "qmp-poll" => {
                let code = owned.child.poll()?;
                if code.is_some() {
                    owned.running_proof = None;
                    #[cfg(unix)]
                    if let Some(serial) = owned.serial.as_mut() { serial.retire(); }
                    #[cfg(unix)]
                    if let Some(job) = owned.diagnostic.as_mut() {
                        job.invalidate();
                    }
                }
                Ok((json!({"ok":true,"returncode":code}), vec![]))
            }
            "qmp-release" => {
                if owned.pending.is_some() {
                    return Err(Error::Project("QMP operation pending"));
                }
                if owned.child.poll()?.is_none() {
                    return Err(Error::Project("VM remains running"));
                }
                self.children.remove(&key);
                Ok((json!({"ok":true}), vec![]))
            }
            _ => Err(Error::Invalid),
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    fn fake(script: &str) -> Owned {
        Owned::start(vec!["/bin/sh".into(), "-c".into(), script.into()], 1, 7).unwrap()
    }
    fn finish(child: &mut Owned, mut result: Reply) -> Result<Reply> {
        let until = Instant::now() + Duration::from_secs(2);
        while result.0["pending"] == true {
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(2));
            result = child.collect(result.0["ticket"].as_u64().unwrap())?;
        }
        Ok(result)
    }
    fn begin_and_finish(child: &mut Owned, op: &str, h: Value) -> Result<Reply> {
        let result = child.begin(op, &h)?;
        finish(child, result)
    }
    #[test]
    fn registration_forget_only_exact_deleted_owner_and_inode() {
        use std::{fs,os::unix::fs::PermissionsExt,sync::Arc};
        struct Scratch(PathBuf);
        impl Drop for Scratch{fn drop(&mut self){let _=fs::remove_dir_all(&self.0);}}
        let mut random=[0u8;16];getrandom::getrandom(&mut random).unwrap();
        let temp=Scratch(std::env::temp_dir().canonicalize().unwrap().join(format!("lyra-registration-{}",crate::hex(&random))));
        let private=|p:&Path|{fs::create_dir(p).unwrap();fs::set_permissions(p,fs::Permissions::from_mode(0o700)).unwrap();};
        private(&temp.0);let root=temp.0.join("state");let source=temp.0.join("source");let home=temp.0.join("home");
        for p in [&root,&source,&home]{private(p)}
        private(&root.join("vms"));let state=Arc::new(StateRoot::open(&root,&source,&home).unwrap());
        let name="lyra-qemu-test";let dir=root.join("vms").join(name);
        let create=||{private(&dir);for leaf in ["base.qcow2","overlay.qcow2","seed.iso","image.json"]{
            let path=dir.join(leaf);let content=if leaf=="image.json"{serde_json::to_vec(&json!({"verified_sha256":crate::disk_provision::release().unwrap().1})).unwrap()}else{b"fixture".to_vec()};
            fs::write(&path,content).unwrap();fs::set_permissions(path,fs::Permissions::from_mode(0o600)).unwrap();
        }};
        create();let old=state.owner_vm_identity(name).unwrap();let held=state.owner_vm_dir(name).unwrap();
        let mut registry=Registry::default();let header=json!({"op":"vm-registration-load","id":9,"name":name,"skills":false,"identity":null});
        let token=registry.registration(&state,&home,9,&header,"vm-registration-load").unwrap().0["token"].as_u64().unwrap();
        let key=(root.clone(),name.into());assert!(registry.registrations.contains_key(&key));
        registry.forget_registration(&state,name,10,old);assert!(registry.registrations.contains_key(&key));
        registry.forget_registration(&state,name,9,(old.0,old.1.wrapping_add(1)));assert!(registry.registrations.contains_key(&key));
        state.owner_vm_remove(name,old).unwrap();registry.forget_registration(&state,name,9,old);assert!(!registry.registrations.contains_key(&key));
        create();let current=state.owner_vm_identity(name).unwrap();assert_ne!(current,old);
        let next=registry.registration(&state,&home,9,&header,"vm-registration-load").unwrap().0["token"].as_u64().unwrap();assert_ne!(token,next);
        registry.forget_registration(&state,name,9,old);assert!(registry.registrations.contains_key(&key));
        let stale=json!({"op":"vm-registration-preflight","id":9,"name":name,"token":token,"pending":[]});
        assert!(registry.registration(&state,&home,9,&stale,"vm-registration-preflight").is_err());
        drop(held);
    }
    #[test]
    fn native_graceful_shutdown_waits_for_exact_reap_without_sending_twice() {
        let mut child=fake(r#"printf '%s\n' '{"QMP":{}}'; read -r ready; printf '%s\n' '{"return":{},"id":1}'; read -r shutdown; printf '%s\n' '{"return":{},"id":2}'; sleep .05"#);
        begin_and_finish(&mut child,"qmp-ready",Value::Null).unwrap();
        let receipt=child.begin("qmp-shutdown",&json!({"timeout":1})).unwrap();
        assert_eq!(finish(&mut child,receipt).unwrap().1,b"");
        assert!(child.child.poll().unwrap().is_some());
    }
    #[test]
    fn graceful_deadline_keeps_owned_child_and_never_implicitly_aborts() {
        let mut child=fake(r#"printf '%s\n' '{"QMP":{}}'; read -r ready; printf '%s\n' '{"return":{},"id":1}'; read -r shutdown; printf '%s\n' '{"return":{},"id":2}'; read -r status; printf '%s\n' '{"return":{"status":"running"},"id":3}'; read -r final"#);
        begin_and_finish(&mut child,"qmp-ready",Value::Null).unwrap();
        let receipt=child.begin("qmp-shutdown",&json!({"timeout":1})).unwrap();
        assert!(matches!(finish(&mut child,receipt),Err(Error::Project("Guest did not shut down; VM remains running"))));
        assert!(!child.failed);
        assert!(child.child.poll().unwrap().is_none());
        assert_eq!(begin_and_finish(&mut child,"qmp-request",json!({"command":"query-status"})).unwrap().1,b"{\"status\":\"running\"}");
        begin_and_finish(&mut child,"qmp-abort",Value::Null).unwrap();
        assert!(child.child.poll().unwrap().is_some());
    }
    #[test]
    fn unpublished_ordinary_child_cannot_cont_or_activate_without_serial() {
        let mut child=fake(r#"printf '%s\n' '{"QMP":{}}'; read -r ready; printf '%s\n' '{"return":{},"id":1}'; read -r unexpected"#);
        child.managed=true;
        begin_and_finish(&mut child,"qmp-ready",Value::Null).unwrap();
        assert!(child.begin("qmp-request",&json!({"command":"cont"})).is_err());
        assert!(child.begin("qmp-activate",&Value::Null).is_err());
        assert!(!child.active);
        begin_and_finish(&mut child,"qmp-abort",Value::Null).unwrap();
    }
    #[test]
    fn response_tickets_correlate_events_and_commands() {
        let mut owner = fake(
            r#"printf '%s\n' '{"QMP":{}}'; read -r first
        printf '%s\n' '{"event":"READY"}' '{"return":{},"id":1}'
        read -r second; printf '%s\n' '{"return":{"status":"paused"},"id":2}'; read -r third
        printf '%s\n' '{"error":{"class":"GenericError"},"id":3}'; read -r fourth
        printf '%s\n' '{"return":{"status":"running"},"id":4}'; read -r end"#,
        );
        begin_and_finish(&mut owner, "qmp-ready", Value::Null).unwrap();
        let h = json!({"command":"query-status"});
        assert_eq!(
            begin_and_finish(&mut owner, "qmp-request", h.clone())
                .unwrap()
                .1,
            b"{\"status\":\"paused\"}"
        );
        assert_eq!(
            begin_and_finish(&mut owner, "qmp-request", h.clone())
                .unwrap_err()
                .message(),
            "QMP request failed"
        );
        assert_eq!(
            begin_and_finish(&mut owner, "qmp-request", h).unwrap().1,
            b"{\"status\":\"running\"}"
        );
        assert!(owner.collect(4).is_err());
    }
    #[test]
    fn unresponsive_greeting_does_not_block_control_plane_or_abort() {
        let mut owner = fake("read -r end");
        let (receipt, _) = owner.begin("qmp-ready", &Value::Null).unwrap();
        assert_eq!(receipt["pending"], true);
        assert!(owner.begin("qmp-ready", &Value::Null).is_err());
        let ticket = receipt["ticket"].as_u64().unwrap();
        assert!(owner.collect(ticket + 1).is_err());
        let cancel = owner.begin("qmp-abort", &Value::Null).unwrap();
        assert!(owner.collect(ticket).is_err());
        finish(&mut owner, cancel).unwrap();
        assert!(owner.child.poll().unwrap().is_some());
    }
    #[test]
    fn timed_out_and_malformed_replies_poison_only_that_child() {
        let mut stalled = fake("read -r end");
        let (pending, _) = stalled.begin("qmp-ready", &Value::Null).unwrap();
        stalled.pending.as_mut().unwrap().deadline = Instant::now();
        assert_eq!(
            stalled
                .collect(pending["ticket"].as_u64().unwrap())
                .unwrap_err()
                .message(),
            "QMP timeout"
        );
        assert!(stalled.failed);
        for response in [
            r#"{"id":999,"return":{}}"#,
            r#"{"id":1}"#,
            r#"{"id":1,"id":1,"return":{}}"#,
        ] {
            let mut child=fake(&format!("printf '%s\\n' '{{\"QMP\":{{}}}}'; read -r cmd; printf '%s\\n' '{response}'; read -r end"));
            assert!(begin_and_finish(&mut child, "qmp-ready", Value::Null).is_err());
            assert!(child.failed);
        }
    }
}

#[cfg(unix)]
include!("owner/vm_qmp_io.rs");

include!("owner/live_qmp.rs");

#[cfg(unix)]
#[path = "local_ssh_read/mod.rs"]
pub(crate) mod local_ssh_read;

#[cfg(unix)]
#[path = "owner/ssh_ready/mod.rs"]
pub(crate) mod ssh_ready;

#[cfg(unix)]
#[path = "owner/network_sync/mod.rs"]
pub(crate) mod network_sync;
