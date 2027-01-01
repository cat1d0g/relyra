//! Disposable direct native guest-bridge approval resource. This fixture has no
//! executor, desktop listener, provider call or alternative authorization.
//! General shell/MCP/dispatch/forward requests are denied until the exact
//! surrounding owner scope, filter and execution policy is consolidated.
use crate::{
    desktop_authority::{
        AuthorityMode, DesktopAuthority, DesktopPermit, LocalGate, OwnerPermit, Scope,
    },
    error::{Error, Result},
    owner::vm_store::Share,
    projects::{hex_lower, Index},
    state::StateRoot,
    strict_json,
    vm_registry::valid_vm_name,
};
use lyra_runtime_core::{Bridge, OwnerBridgeRead, OwnerBridgeState, BRIDGE_REQUEST_BYTES};
use serde_json::{json, Value};
use std::{
    ffi::CString,
    fs::{self, File},
    os::unix::{
        fs::{FileTypeExt, MetadataExt},
        net::UnixStream,
    },
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const STALE: Error = Error::Project("Запрос устарел");
const SCOPE: Error = Error::Project("Native bridge fixture scope unavailable");
pub(crate) const MOCK: &str = ": # native-owner approval fixture only";
const DENY: &str = "Host execution unavailable in native owner fixture";
const OWNER_DENY: &str = "Отклонено владельцем";

#[path = "fixed_shell.rs"]
mod fixed_shell;
use fixed_shell::FixedAdmission;
pub(crate) use fixed_shell::FixedBroker;
pub(crate) const FIXED: &str = fixed_shell::COMMAND;

fn prop<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v.get(key).and_then(Value::as_str).ok_or(Error::Invalid)
}
fn exact(v: &Value, fields: &[&str]) -> bool {
    v.as_object()
        .is_some_and(|o| o.len() == fields.len() && fields.iter().all(|k| o.contains_key(*k)))
}
fn id(v: &Value, key: &str, len: usize) -> Result<String> {
    let s = prop(v, key)?;
    if hex_lower(s, len, len) {
        Ok(s.into())
    } else {
        Err(Error::Invalid)
    }
}
fn private(path: &Path) -> Result<fs::Metadata> {
    let m = fs::symlink_metadata(path)?;
    if !m.is_dir()
        || m.uid() != unsafe { libc::geteuid() }
        || m.mode() & 0o077 != 0
        || path.canonicalize()? != path
    {
        return Err(SCOPE);
    }
    Ok(m)
}

fn checked_fixture(state: &StateRoot) -> Result<&Path> {
    state.verify()?;
    let root = state.path();
    let fixture = root.parent().ok_or(SCOPE)?;
    if root.file_name().and_then(|n| n.to_str()) != Some("state")
        || fixture.parent() != Some(std::env::temp_dir().canonicalize()?.as_path())
        || !fixture
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("lyra-native-owner-fixture-"))
    {
        return Err(SCOPE);
    }
    private(fixture)?;
    private(root)?;
    Ok(fixture)
}

/// Only an owner-selected, revision-pinned synthetic project in the same
/// disposable fixture may be attached. Neither guest fields nor an owner
/// decision can select a new project/path or change the mounted permission.
/// The staged owner must also retain its DirectSupervisor on startup.
pub(crate) struct FixtureBridgeScope {
    state: Arc<StateRoot>,
    home: PathBuf,
    vm: String,
    revision: String,
    project: String,
    root: PathBuf,
    identity: [u64; 2],
}
impl FixtureBridgeScope {
    pub(crate) fn from_admitted(
        state: Arc<StateRoot>,
        home: &Path,
        vm: &str,
        revision: &str,
        project: &str,
    ) -> Result<Self> {
        if !valid_vm_name(vm) || !hex_lower(revision, 64, 64) || !hex_lower(project, 16, 16) {
            return Err(SCOPE);
        }
        checked_fixture(&state)?;
        let owner = Index::load(&state, home)?;
        let selected = owner
            .projects
            .iter()
            .find(|p| p.key == project)
            .ok_or(SCOPE)?;
        let scope = Self {
            state,
            home: home.to_owned(),
            vm: vm.into(),
            revision: revision.into(),
            project: project.into(),
            root: PathBuf::from(&selected.root),
            identity: selected.identity,
        };
        scope.verify()?;
        Ok(scope)
    }
    pub(crate) fn matches_launch(
        &self,
        state: &StateRoot,
        vm: &str,
        revision: Option<&str>,
    ) -> Result<()> {
        if self.state.path() != state.path()
            || self.vm != vm
            || revision != Some(self.revision.as_str())
        {
            return Err(SCOPE);
        }
        self.verify()
    }
    fn verify(&self) -> Result<()> {
        let fixture = checked_fixture(&self.state)?;
        let state = self.state.path();
        if self.root.parent() != Some(fixture) {
            return Err(SCOPE);
        }
        let m = private(&self.root)?;
        if [m.dev(), m.ino()] != self.identity || self.root == self.home || self.root == state {
            return Err(SCOPE);
        }
        self.state.vm_check(&self.vm)?;
        let (raw, revision) = self.state.mount_shares(&self.vm)?;
        if revision.as_deref() != Some(&self.revision) {
            return Err(SCOPE);
        }
        let value = strict_json::parse(&raw.ok_or(SCOPE)?).map_err(|_| SCOPE)?;
        let mut found = 0;
        for item in value.as_array().ok_or(SCOPE)? {
            let share = Share::from_saved(item.clone())?;
            if share.key == self.project {
                if share.path != self.root
                    || share.identity != self.identity
                    || share.mode != "read-write"
                {
                    return Err(SCOPE);
                }
                found += 1;
            }
        }
        if found != 1 {
            return Err(SCOPE);
        }
        let index = Index::load(&self.state, &self.home)?;
        if index
            .projects
            .iter()
            .filter(|p| {
                p.key == self.project
                    && Path::new(&p.root) == self.root
                    && p.identity == self.identity
            })
            .count()
            != 1
        {
            return Err(SCOPE);
        }
        Ok(())
    }
}

/// The existing authenticated Paseo desktop owner must implement this by
/// checking its *current* shell-scoped session and holding its authorization
/// lock across the short callback (as desktop_operation does today). None is
/// 403. No session issuance, alternate auth, capability file or listener here.
/// The only linked implementation is the explicit disposable fixture shell
/// session below; the existing production Paseo owner remains unchanged.
pub(crate) trait PaseoShellAuthority {
    fn with_authenticated_shell<T>(
        &self,
        presented: &str,
        operation: impl FnOnce() -> T,
    ) -> Option<T>;
}

/// Existing explicit fixture uses the same native desktop authority, but
/// only shell pairing and no local capability publication or Lyra scope.
pub(crate) struct FixtureDesktopSession {
    authority: DesktopAuthority,
}
pub(crate) struct FixtureShellAuthority<'a> {
    auth: &'a FixtureDesktopSession,
    permit: &'a DesktopPermit,
}
impl FixtureDesktopSession {
    pub(crate) fn new(gate: &LocalGate) -> Result<Self> {
        Ok(Self {
            authority: DesktopAuthority::new(gate, AuthorityMode::ShellFixture)
                .map_err(|_| SCOPE)?,
        })
    }
    pub(crate) fn issue(&self, permit: OwnerPermit) -> Result<Value> {
        let code = self.authority.issue(permit).map_err(|_| SCOPE)?;
        Ok(json!({"code":code.as_str()}))
    }
    pub(crate) fn revoke(&self, permit: OwnerPermit) -> Result<Value> {
        self.authority.revoke(permit).map_err(|_| SCOPE)?;
        Ok(json!({"ok":true}))
    }
    pub(crate) fn pair(&self, permit: &DesktopPermit, code: &str) -> Result<(u16, Value)> {
        match self
            .authority
            .pair(permit, code.as_bytes(), Scope::Shell)
            .map_err(|_| SCOPE)?
        {
            Some(token) => Ok((200, json!({"session":token.as_str()}))),
            None => Ok((403, json!({}))),
        }
    }
    pub(crate) fn authorized<'a>(&'a self, permit: &'a DesktopPermit) -> FixtureShellAuthority<'a> {
        FixtureShellAuthority { auth: self, permit }
    }
}
impl PaseoShellAuthority for FixtureShellAuthority<'_> {
    fn with_authenticated_shell<T>(
        &self,
        presented: &str,
        operation: impl FnOnce() -> T,
    ) -> Option<T> {
        self.auth
            .authority
            .with_exact_scope(self.permit, presented.as_bytes(), Scope::Shell, operation)
            .ok()
            .flatten()
    }
}

struct Shared {
    scope: FixtureBridgeScope,
    bridge: Bridge,
    // Serializes expiry, offer, claim, result and owner poll; native Bridge
    // is still the sole mailbox, with its exact monotonic 75s deadline.
    transition: Mutex<()>,
    fixed: Option<Arc<FixedBroker>>,
}
impl Shared {
    fn command(&self) -> &'static str {
        if self.fixed.is_some() {
            FIXED
        } else {
            MOCK
        }
    }
    fn reply(&self, id: &str, result: std::result::Result<(), &str>) -> Result<()> {
        let (exit, stderr) = match result {
            Ok(()) => (0, ""),
            Err(reason) => (126, reason),
        };
        let mut wire = serde_json::to_vec(
            &json!({"id":id,"stdout":"","stderr":stderr,"exit":exit,"truncated":false}),
        )
        .map_err(|_| Error::Invalid)?;
        wire.push(b'\n');
        self.bridge.owner_write(&wire)?;
        Ok(())
    }
    fn expire(&self) -> Result<()> {
        if let Some(id) = self.bridge.owner_expire() {
            self.reply(
                id.to_str().map_err(|_| Error::Invalid)?,
                Err("Approval expired"),
            )?;
        }
        Ok(())
    }
    fn accept(&self, bytes: &[u8]) -> Result<()> {
        let _lock = self.transition.lock().map_err(|_| SCOPE)?;
        self.expire()?;
        let req = strict_json::parse(bytes).map_err(|_| Error::Invalid)?;
        let id = id(&req, "id", 32)?;
        let project = id_field_project(&req)?;
        // Exact fixed synthetic request only. In particular no prepared,
        // approval, parent, always, kind, path or additional fields can be
        // supplied by the guest. Never invoke shell/dispatch/MCP primitive.
        if project != self.scope.project
            || !exact(&req, &["id", "project", "cwd", "command"])
            || req["cwd"] != "."
            || req["command"] != self.command()
        {
            return self.reply(&id, Err(DENY));
        }
        if self.scope.verify().is_err() || self.fixed.as_ref().is_some_and(|b| b.poisoned()) {
            return self.reply(&id, Err(DENY));
        }
        let mut token = [0u8; 16];
        getrandom::getrandom(&mut token).map_err(|_| Error::Invalid)?;
        let approval = crate::hex(&token);
        let record = json!({"id":id,"project":project,"cwd":".","command":self.command(),"approval":approval});
        let encoded = CString::new(serde_json::to_vec(&record).map_err(|_| Error::Invalid)?)
            .map_err(|_| Error::Invalid)?;
        let id_c = CString::new(id.as_str()).map_err(|_| Error::Invalid)?;
        let token_c = CString::new(approval).map_err(|_| Error::Invalid)?;
        if !self.bridge.owner_offer(&id_c, &token_c, &encoded) {
            self.reply(&id, Err("A host request is already pending"))?;
        }
        Ok(())
    }
    fn pending(&self) -> Result<Option<Value>> {
        let Some(record) = self.bridge.owner_view(None, None) else {
            return Ok(None);
        };
        let v = strict_json::parse(record.as_bytes()).map_err(|_| SCOPE)?;
        if !exact(&v, &["id", "project", "cwd", "command", "approval"])
            || id_field_project(&v)? != self.scope.project
            || v["cwd"] != "."
            || v["command"] != self.command()
        {
            return Err(SCOPE);
        }
        id(&v, "id", 32)?;
        id(&v, "approval", 32)?;
        Ok(Some(v))
    }
    fn operation(&self, data: Value) -> Result<Value> {
        let _lock = self.transition.lock().map_err(|_| SCOPE)?;
        self.expire()?;
        match prop(&data, "op")? {
            "poll" if exact(&data, &["op"]) => {
                let mut pending = Vec::new();
                // The exact old shell scope shape, owner-visible root only.
                // A stale project cannot make an approved receipt executable.
                if let Some(p) = self.pending()? {
                    self.scope.verify()?;
                    pending.push(json!({"vm":self.scope.vm,"root":self.scope.root,"id":p["approval"],"cwd":p["cwd"],"command":p["command"]}));
                }
                Ok(json!({"pending":pending}))
            }
            "answer" if self.fixed.is_none() && exact(&data, &["op", "vm", "id", "choice"]) => {
                if prop(&data, "vm")? != self.scope.vm {
                    return Err(STALE);
                }
                let allow = match prop(&data, "choice")? {
                    "allow" => true,
                    "deny" => false,
                    _ => return Err(Error::Invalid),
                };
                let approval = id(&data, "id", 32)?;
                let pending = self.pending()?.ok_or(STALE)?;
                if pending["approval"] != approval {
                    return Err(STALE);
                }
                let token = CString::new(approval).map_err(|_| Error::Invalid)?;
                // An owner decision may race a changed share or expiry. The
                // fresh native mount/index/inode check never grants a stale
                // project. Claim still uses native deadline and one-shot token.
                let valid = self.scope.verify().is_ok();
                let claimed = self.bridge.owner_view(Some(&token), None).ok_or(STALE)?;
                let request = strict_json::parse(claimed.as_bytes()).map_err(|_| SCOPE)?;
                if request != pending {
                    self.bridge.owner_close();
                    return Err(SCOPE);
                }
                let request_id = id(&request, "id", 32)?;
                // No-op synthetic receipt only. Not a real shell exit and
                // not an authorization to call the real shell primitive.
                let result = if !allow {
                    Err(OWNER_DENY)
                } else if valid {
                    Ok(())
                } else {
                    Err(DENY)
                };
                let id = CString::new(request_id.as_str()).map_err(|_| Error::Invalid)?;
                if !self.bridge.owner_finish(&id) {
                    return Err(STALE);
                }
                self.reply(&request_id, result)?;
                Ok(json!({"accepted":true}))
            }
            _ => Err(Error::Invalid),
        }
    }
    fn read(&self) -> Result<()> {
        let mut bytes = [0u8; BRIDGE_REQUEST_BYTES];
        loop {
            {
                let _lock = self.transition.lock().map_err(|_| SCOPE)?;
                self.expire()?;
            }
            match self.bridge.owner_read(&mut bytes) {
                OwnerBridgeRead::Closed => return Ok(()),
                OwnerBridgeRead::Tick => {}
                OwnerBridgeRead::Record(n) => self.accept(&bytes[..n])?,
            }
        }
    }
}
fn id_field_project(v: &Value) -> Result<String> {
    id(v, "project", 16)
}

/// One bounded reader over the exact owner-acquired stream, no listener.
/// The fixture VM owner connects the fixed private virtio socket while
/// paused and closes this worker after child reap, before transport removal.
pub(crate) struct FixtureBridgeResource {
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
}
impl FixtureBridgeResource {
    /// Connect only the fixed owner-created QEMU host.sock in its already
    /// pinned private transport while paused. Same old bounded five-second
    /// missing/refused retry; no supplied command, endpoint or guest path.
    pub(crate) fn connect_paused(
        scope: FixtureBridgeScope,
        transport: &File,
        directory: &Path,
        fixed: Option<Arc<FixedBroker>>,
    ) -> Result<Self> {
        scope.verify()?;
        let saved = transport.metadata()?;
        if directory.parent() != Some(Path::new("/tmp").canonicalize()?.as_path())
            || !directory
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("lyra-qc-"))
        {
            return Err(SCOPE);
        }
        let verify_directory = || -> Result<()> {
            let m = private(directory)?;
            if (m.dev(), m.ino()) != (saved.dev(), saved.ino()) || !saved.is_dir() {
                return Err(SCOPE);
            }
            Ok(())
        };
        let path = directory.join("host.sock");
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            verify_directory()?;
            match fs::symlink_metadata(&path) {
                Ok(m) => {
                    if !m.file_type().is_socket() || m.uid() != unsafe { libc::geteuid() } {
                        return Err(SCOPE);
                    }
                    match UnixStream::connect(&path) {
                        Ok(stream) => {
                            verify_directory()?;
                            let now = fs::symlink_metadata(&path)?;
                            if !now.file_type().is_socket()
                                || (now.dev(), now.ino()) != (m.dev(), m.ino())
                                || now.uid() != m.uid()
                            {
                                return Err(SCOPE);
                            }
                            return Self::start_stream(scope, stream, fixed);
                        }
                        Err(e)
                            if matches!(
                                e.kind(),
                                std::io::ErrorKind::NotFound
                                    | std::io::ErrorKind::ConnectionRefused
                                    | std::io::ErrorKind::Interrupted
                            ) => {}
                        Err(e) => return Err(e.into()),
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(Error::Project("Guest bridge connection timed out"));
            }
            thread::sleep(left.min(Duration::from_millis(50)));
        }
    }
    #[cfg(test)]
    pub(crate) fn start(scope: FixtureBridgeScope, socket: UnixStream) -> Result<Self> {
        Self::start_stream(scope, socket, None)
    }
    fn start_stream(
        scope: FixtureBridgeScope,
        socket: UnixStream,
        fixed: Option<Arc<FixedBroker>>,
    ) -> Result<Self> {
        scope.verify()?;
        let shared = Arc::new(Shared {
            scope,
            bridge: Bridge::from_owner_stream(socket)?,
            transition: Mutex::new(()),
            fixed,
        });
        let read = shared.clone();
        let worker = thread::Builder::new()
            .name("native-owner-fixture-bridge".into())
            .spawn(move || {
                let _ = read.read();
                read.bridge.owner_close();
            })?;
        Ok(Self {
            shared,
            worker: Some(worker),
        })
    }
    pub(crate) fn closed(&self) -> bool {
        self.shared.bridge.owner_state() == OwnerBridgeState::Closed
    }
    pub(crate) fn desktop_operation<A: PaseoShellAuthority>(
        &self,
        authority: &A,
        presented: &str,
        data: Value,
    ) -> Result<(u16, Value)> {
        match authority.with_authenticated_shell(presented, || self.shared.operation(data)) {
            Some(result) => result.map(|response| (200, response)),
            None => Ok((403, json!({}))),
        }
    }
    pub(crate) fn fixed_desktop(&self) -> Option<FixedDesktopHandle> {
        self.shared.fixed.as_ref()?;
        Some(FixedDesktopHandle(self.shared.clone()))
    }
    pub(crate) fn close(&mut self) -> Result<()> {
        self.shared.bridge.owner_close();
        if let Some(w) = self.worker.take() {
            w.join().map_err(|_| SCOPE)?;
        }
        if let Some(b) = &self.shared.fixed {
            b.wait_idle()?;
        }
        Ok(())
    }
}
/// Extracted under the short fixture owner lock. Only exact fixed answers
/// run after releasing the outer owner lock; auth and bridge claims are
/// still independently revalidated at consumption.
pub(crate) struct FixedDesktopHandle(Arc<Shared>);
impl FixedDesktopHandle {
    pub(crate) fn answer<A: PaseoShellAuthority>(
        &self,
        auth: &A,
        presented: &str,
        data: Value,
    ) -> Result<(u16, Value)> {
        let shared = &self.0;
        if auth.with_authenticated_shell(presented, || ()).is_none() {
            return Ok((403, json!({})));
        }
        if !exact(&data, &["op", "vm", "id", "choice"]) || prop(&data, "op")? != "answer" {
            return Err(Error::Invalid);
        }
        if prop(&data, "vm")? != shared.scope.vm {
            return Err(STALE);
        }
        let choice = match prop(&data, "choice")? {
            "allow" => true,
            "deny" => false,
            _ => return Err(Error::Invalid),
        };
        let approval = id(&data, "id", 32)?;
        let admission = FixedAdmission {
            transition: &shared.transition,
            bridge: &shared.bridge,
            scope: &shared.scope,
            broker: shared.fixed.as_ref().ok_or(SCOPE)?,
        };
        let Some(claim) = admission.claim(auth, presented, &approval, choice) else {
            return Ok((403, json!({})));
        };
        claim?.run()?;
        Ok((200, json!({"accepted":true})))
    }
}
impl Drop for FixtureBridgeResource {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

#[cfg(test)]
#[path = "live_bridge_tests.rs"]
mod tests;
