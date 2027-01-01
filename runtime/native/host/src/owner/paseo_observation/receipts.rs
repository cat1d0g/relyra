//! Minimal internal SDK observations, never a permission or command claim.
use crate::error::{Error, Result};
use lyra_runtime_core::vm_lifecycle::valid_vm_name as vm;
use serde::Deserialize;
use serde_json::{json, Value};

pub(super) const MAX_INPUT: usize = 65536;
pub(super) const MAX_OUTPUT: usize = 8192;
const ROOT: &str = "/home/ubuntu/projects/";
const DENY: Error = Error::Project("Paseo did not confirm the requested observation");

fn identifier(s: &str, max: usize, allow_dot: bool) -> bool {
    (1..=max).contains(&s.len())
        && s.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-') || allow_dot && b == b'.'
        })
}
fn part(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && s.len() <= 255
        && !s
            .bytes()
            .any(|b| b < 32 || b == 127 || matches!(b, b'/' | b'\\'))
}
fn project(s: &str) -> bool {
    s.strip_prefix(ROOT).is_some_and(part)
}
fn within(path: &str, root: &str) -> bool {
    path == root
        || path.len() <= 4096
            && path
                .strip_prefix(root)
                .and_then(|r| r.strip_prefix('/'))
                .is_some_and(|r| r.split('/').all(part))
}
fn hex16(s: &str) -> bool {
    s.len() == 16
        && s.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}
fn exact(v: &Value, keys: &[&str]) -> bool {
    v.as_object()
        .is_some_and(|o| o.len() == keys.len() && keys.iter().all(|k| o.contains_key(*k)))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ScopeKind {
    Shell,
    Agent,
    Chat,
}
impl ScopeKind {
    fn op(self) -> &'static str {
        match self {
            Self::Shell => "shell-scope",
            Self::Agent => "agent-scope",
            Self::Chat => "chat-status",
        }
    }
}
#[derive(Clone)]
struct Route {
    vm: String,
    pin: Option<String>,
}
#[derive(Clone)]
struct SessionRoute {
    agent: String,
    key: String,
    project: String,
    kind: ScopeKind,
}
/// Constructed only from the actual owner registry/lease. No user-provided
/// executable, endpoint, provider options, raw JSON or arbitrary method.
#[derive(Clone)]
pub(crate) struct Query {
    route: Route,
    session: Option<SessionRoute>,
}
impl Query {
    pub(crate) fn registration(vm_name: &str, pin: Option<&str>) -> Result<Self> {
        if !vm(vm_name) || pin.is_some_and(|v| !identifier(v, 128, false)) {
            return Err(DENY);
        }
        Ok(Self {
            route: Route {
                vm: vm_name.into(),
                pin: pin.map(str::to_owned),
            },
            session: None,
        })
    }
    pub(crate) fn scope(
        kind: ScopeKind,
        vm: &str,
        agent: &str,
        key: &str,
        path: &str,
        pin: Option<&str>,
    ) -> Result<Self> {
        let mut q = Self::registration(vm, pin)?;
        if !identifier(agent, 128, false) || !hex16(key) || !project(path) {
            return Err(DENY);
        }
        q.session = Some(SessionRoute {
            agent: agent.into(),
            key: key.into(),
            project: path.into(),
            kind,
        });
        Ok(q)
    }
    fn op(&self) -> &'static str {
        self.session
            .as_ref()
            .map_or("host-registration", |s| s.kind.op())
    }
    pub(super) fn encoded(&self) -> Result<Vec<u8>> {
        let mut v = json!({"op":self.op(),"sourceVm":self.route.vm});
        if let Some(s) = self.session.as_ref() {
            v["sourceAgentId"] = json!(s.agent);
            v["projectKey"] = json!(s.key);
            v["projectPath"] = json!(s.project);
        }
        if let Some(p) = self.route.pin.as_ref() {
            v["sourceServerId"] = json!(p);
        }
        let bytes = serde_json::to_vec(&v).map_err(|_| DENY)?;
        if bytes.len() > MAX_INPUT {
            return Err(DENY);
        }
        Ok(bytes)
    }
}
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum HostStatus {
    Online,
    Offline,
    Connecting,
    Disabled,
    Error,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct HostWire {
    vm: String,
    registration_id: String,
    server_id: Option<String>,
    local_server_id: String,
    target_description: String,
    enabled: bool,
    status: HostStatus,
    alias_matches: u16,
    registration_matches: u16,
    server_matches: u16,
}
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
enum RawStatus {
    Initializing,
    Running,
    Idle,
    Error,
    Closed,
    Unknown,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ChatStatus {
    Archived,
    Permission,
    Initializing,
    Running,
    Idle,
    Error,
    Closed,
    Unknown,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Role {
    Leader,
    Worker,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SessionWire {
    route_server_id: String,
    route_agent_id: String,
    agent: String,
    cwd: String,
    raw_status: RawStatus,
    archived: bool,
    background: bool,
    permission: bool,
    active_turn: bool,
    next_turn_pending: bool,
    worker_label: bool,
    worker_metadata: bool,
    provider: Option<String>,
}
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct HostRegistration {
    pub(crate) vm: String,
    pub(crate) registration_id: String,
    pub(crate) server_id: Option<String>,
    pub(crate) enabled: bool,
    pub(crate) status: HostStatus,
}
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct ShellObservation {
    server_id: String,
    agent: String,
    cwd: String,
}
impl ShellObservation {
    // Exact legacy SDK shape for later reuse by scope-only v16 validator.
    // This is observation data, not a native owner approval ticket.
    pub(crate) fn legacy_receipt(&self) -> Value {
        json!({"ok":true,"serverId":self.server_id,"agent":self.agent,"cwd":self.cwd})
    }
}
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct AgentObservation {
    pub(crate) role: Role,
    pub(crate) provider: String,
    pub(crate) server_id: String,
    pub(crate) agent: String,
    pub(crate) cwd: String,
}
impl AgentObservation {
    #[cfg(test)]
    pub(crate) fn legacy_receipt(&self) -> Value {
        json!({"ok":true,"role":match self.role{Role::Leader=>"leader",Role::Worker=>"worker"},"provider":self.provider})
    }
}
/// A chat observation can describe inactive status; its type has no route
/// approval conversion to either `ShellObservation` or `AgentObservation`.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct ChatObservation {
    pub(crate) server_id: String,
    pub(crate) agent: String,
    pub(crate) status: ChatStatus,
    pub(crate) background: bool,
}
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Observation {
    Registration(HostRegistration),
    Shell(ShellObservation),
    Agent(AgentObservation),
    Chat(ChatObservation),
}

fn host(q: &Query, v: &Value) -> Result<HostWire> {
    if !exact(
        v,
        &[
            "vm",
            "registrationId",
            "serverId",
            "localServerId",
            "targetDescription",
            "enabled",
            "status",
            "aliasMatches",
            "registrationMatches",
            "serverMatches",
        ],
    ) {
        return Err(DENY);
    }
    let h: HostWire = serde_json::from_value(v.clone()).map_err(|_| DENY)?;
    if h.vm != q.route.vm
        || !identifier(&h.registration_id, 128, false)
        || !identifier(&h.local_server_id, 128, false)
        || h.target_description != format!("ssh://{} (daemon port 6767)", q.route.vm)
        || h.alias_matches != 1
        || h.registration_matches != 1
    {
        return Err(DENY);
    }
    if let Some(s) = h.server_id.as_ref() {
        if !identifier(s, 128, false) || s == &h.local_server_id || h.server_matches != 1 {
            return Err(DENY);
        }
    } else if h.server_matches != 0 || h.status == HostStatus::Online {
        return Err(DENY);
    }
    if let Some(p) = q.route.pin.as_ref() {
        if h.server_id.as_ref() != Some(p) {
            return Err(DENY);
        }
    }
    Ok(h)
}
fn status(s: &SessionWire) -> ChatStatus {
    if s.archived {
        return ChatStatus::Archived;
    }
    if s.permission {
        return ChatStatus::Permission;
    }
    if s.raw_status == RawStatus::Idle && (s.active_turn || s.next_turn_pending) {
        return ChatStatus::Running;
    }
    match s.raw_status {
        RawStatus::Initializing => ChatStatus::Initializing,
        RawStatus::Running => ChatStatus::Running,
        RawStatus::Idle => ChatStatus::Idle,
        RawStatus::Error => ChatStatus::Error,
        RawStatus::Closed => ChatStatus::Closed,
        RawStatus::Unknown => ChatStatus::Unknown,
    }
}
pub(super) fn parse(q: &Query, raw: &[u8]) -> Result<Observation> {
    if raw.is_empty() || raw.len() > MAX_OUTPUT || raw.starts_with(b"\xef\xbb\xbf") {
        return Err(DENY);
    }
    let v = crate::strict_json::parse(raw).map_err(|_| DENY)?;
    let expected: &[&str] = if q.session.is_some() {
        &["ok", "op", "host", "session"]
    } else {
        &["ok", "op", "host"]
    };
    if !exact(&v, expected) || v["ok"] != true || v["op"] != q.op() {
        return Err(DENY);
    }
    let h = host(q, &v["host"])?;
    let Some(route) = q.session.as_ref() else {
        return Ok(Observation::Registration(HostRegistration {
            vm: h.vm,
            registration_id: h.registration_id,
            server_id: h.server_id,
            enabled: h.enabled,
            status: h.status,
        }));
    };
    if !h.enabled || h.status != HostStatus::Online {
        return Err(DENY);
    }
    let server = h.server_id.ok_or(DENY)?;
    let mut keys = vec![
        "routeServerId",
        "routeAgentId",
        "agent",
        "cwd",
        "rawStatus",
        "archived",
        "background",
        "permission",
        "activeTurn",
        "nextTurnPending",
        "workerLabel",
        "workerMetadata",
    ];
    if route.kind == ScopeKind::Agent {
        keys.push("provider");
    }
    if !exact(&v["session"], &keys) {
        return Err(DENY);
    }
    let s: SessionWire = serde_json::from_value(v["session"].clone()).map_err(|_| DENY)?;
    if s.route_server_id != server
        || s.route_agent_id != route.agent
        || s.agent != route.agent
        || !within(&s.cwd, &route.project)
    {
        return Err(DENY);
    }
    if route.kind == ScopeKind::Chat {
        return Ok(Observation::Chat(ChatObservation {
            status: status(&s),
            server_id: server,
            agent: s.agent,
            background: s.background,
        }));
    }
    if s.archived
        || s.background
        || !matches!(
            s.raw_status,
            RawStatus::Initializing | RawStatus::Running | RawStatus::Idle
        )
    {
        return Err(DENY);
    }
    if route.kind == ScopeKind::Shell {
        return Ok(Observation::Shell(ShellObservation {
            server_id: server,
            agent: s.agent,
            cwd: s.cwd,
        }));
    }
    let provider = s.provider.filter(|p| identifier(p, 64, true)).ok_or(DENY)?;
    let role = if s.worker_label || s.worker_metadata {
        Role::Worker
    } else {
        Role::Leader
    };
    Ok(Observation::Agent(AgentObservation {
        role,
        provider,
        server_id: server,
        agent: s.agent,
        cwd: s.cwd,
    }))
}
