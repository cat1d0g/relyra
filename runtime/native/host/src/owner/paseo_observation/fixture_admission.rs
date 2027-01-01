//! Explicit synthetic owner fixture only. No official SDK/Node/daemon call,
//! no guest route or claim. The actual native process adapter is tested
//! separately against a fixed synthetic installed-Node SDK module.
use super::receipts::{self, ChatStatus, HostStatus, Observation, Query, Role, ScopeKind};
use crate::{
    error::{Error, Result},
    projects::hex_lower,
    qmp_registry::DirectHandle,
};
use serde_json::{json, Value};
pub(crate) const VM: &str = "lyra-qemu-fixture";
pub(crate) const PROJECT: &str = "/home/ubuntu/projects/project";
const PARENT: &str = "fixture-parent";
const SERVER: &str = "fixture-server";
const STALE: Error = Error::Project("Fixture observation scope changed");
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Kind {
    Registration,
    Chat,
    Shell,
    Agent,
}
impl Kind {
    pub(crate) fn operation(op: &str) -> Option<Self> {
        match op {
            "paseo-fixture-registration" => Some(Self::Registration),
            "paseo-fixture-chat-status" => Some(Self::Chat),
            "paseo-fixture-shell-scope" => Some(Self::Shell),
            "paseo-fixture-agent-scope" => Some(Self::Agent),
            _ => None,
        }
    }
    fn query(self, f: &Facts) -> Result<Query> {
        match self {
            Self::Registration => Query::registration(&f.vm, Some(SERVER)),
            Self::Chat | Self::Agent | Self::Shell => Query::scope(
                match self {
                    Self::Chat => ScopeKind::Chat,
                    Self::Shell => ScopeKind::Shell,
                    _ => ScopeKind::Agent,
                },
                &f.vm,
                PARENT,
                &f.project,
                &f.target,
                Some(SERVER),
            ),
        }
    }
}
/// Exact owner-held base mount for this synthetic fixture. No worktree
/// inference or user/guest-supplied path, key, revision or actor evidence.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Facts {
    pub(crate) vm: String,
    pub(crate) project: String,
    pub(crate) target: String,
    pub(crate) boot: String,
    pub(crate) revision: String,
    pub(crate) identity: [u64; 2],
    pub(crate) logical: [u64; 2],
    pub(crate) mode: String,
    pub(crate) directory: (u64, u64),
}
impl Facts {
    fn valid(&self, kind: Kind) -> bool {
        self.vm == VM
            && self.target == PROJECT
            && hex_lower(&self.project, 16, 16)
            && hex_lower(&self.boot, 32, 32)
            && hex_lower(&self.revision, 64, 64)
            && self.identity == self.logical
            && matches!(self.mode.as_str(), "read-only" | "read-write")
            && (kind != Kind::Shell || self.mode == "read-write")
    }
    fn shell_mount(&self) -> Value {
        json!({"vm":self.vm,"projectKey":self.project,"logicalKey":self.project,"projectPath":self.target,"boot":self.boot,"revision":self.revision,"checkout":self.identity,"logical":self.logical})
    }
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Stamp {
    pub(crate) handle: DirectHandle,
    pub(crate) facts: Facts,
}
pub(crate) struct Pending {
    before: Stamp,
    kind: Kind,
    query: Query,
}
pub(crate) struct Completed {
    before: Stamp,
    kind: Kind,
    observation: Observation,
}
impl Pending {
    pub(crate) fn prepare(before: Stamp, kind: Kind) -> Result<Self> {
        if !before.facts.valid(kind) {
            return Err(STALE);
        }
        let query = kind.query(&before.facts)?;
        Ok(Self {
            before,
            kind,
            query,
        })
    }
    /// Fixture peer has only one independently fixed synthetic server/chat
    /// pair. It does NOT fabricate route authority from query fields; real
    /// transport remains unlinked in this fixture owner entrypoint.
    pub(crate) fn observe(self) -> Result<Completed> {
        let observation = fixed_peer(&self.query, self.kind)?;
        Ok(Completed {
            before: self.before,
            kind: self.kind,
            observation,
        })
    }
}
fn fixed_peer(query: &Query, kind: Kind) -> Result<Observation> {
    let op = match kind {
        Kind::Registration => "host-registration",
        Kind::Chat => "chat-status",
        Kind::Shell => "shell-scope",
        Kind::Agent => "agent-scope",
    };
    let request = crate::strict_json::parse(&query.encoded()?).map_err(|_| STALE)?;
    if request["op"] != op || request["sourceVm"] != VM || request["sourceServerId"] != SERVER {
        return Err(STALE);
    }
    if kind != Kind::Registration
        && (request["sourceAgentId"] != PARENT
            || request["projectPath"] != PROJECT
            || !request["projectKey"]
                .as_str()
                .is_some_and(|k| hex_lower(k, 16, 16)))
    {
        return Err(STALE);
    }
    let mut raw = json!({"ok":true,"op":op,"host":{"vm":VM,"registrationId":"fixture-reg","serverId":SERVER,"localServerId":"fixture-local","targetDescription":"ssh://lyra-qemu-fixture (daemon port 6767)","enabled":true,"status":"online","aliasMatches":1,"registrationMatches":1,"serverMatches":1}});
    if kind != Kind::Registration {
        raw["session"] = json!({"routeServerId":SERVER,"routeAgentId":PARENT,"agent":PARENT,"cwd":PROJECT,"rawStatus":"idle","archived":false,"background":false,"permission":false,"activeTurn":kind==Kind::Chat,"nextTurnPending":false,"workerLabel":false,"workerMetadata":false});
        if kind == Kind::Agent {
            raw["session"]["provider"] = json!("codex");
        }
    }
    receipts::parse(query, &serde_json::to_vec(&raw).map_err(|_| STALE)?)
}
fn compare(before: &Facts, after: &Facts, kind: Kind) -> Result<()> {
    if before != after || !before.valid(kind) || !after.valid(kind) {
        Err(STALE)
    } else {
        Ok(())
    }
}
impl Completed {
    pub(crate) fn name(&self) -> &str {
        &self.before.facts.vm
    }
    pub(crate) fn finish(self, after: Stamp) -> Result<Value> {
        if self.before.handle != after.handle {
            return Err(STALE);
        }
        compare(&self.before.facts, &after.facts, self.kind)?;
        // Minimized fixture owner result. Never return raw SDK receipt,
        // route tokens, pending permissions, keys, actor path or histories.
        match (self.kind, self.observation) {
            (Kind::Registration, Observation::Registration(h)) => Ok(
                json!({"registered":true,"enabled":h.enabled,"status":match h.status{HostStatus::Online=>"online",HostStatus::Offline=>"offline",HostStatus::Connecting=>"connecting",HostStatus::Disabled=>"disabled",HostStatus::Error=>"error"},"synthetic":true}),
            ),
            (Kind::Chat, Observation::Chat(c)) => Ok(
                json!({"status":match c.status {ChatStatus::Archived=>"archived",ChatStatus::Permission=>"permission",ChatStatus::Initializing=>"initializing",ChatStatus::Running=>"running",ChatStatus::Idle=>"idle",ChatStatus::Error=>"error",ChatStatus::Closed=>"closed",ChatStatus::Unknown=>"unknown"},"background":c.background,"synthetic":true}),
            ),
            (Kind::Shell, Observation::Shell(s)) => {
                let before = self.before.facts.shell_mount();
                let after = after.facts.shell_mount();
                // Reuse ordinary v16 strict observation validator; no owner
                // authorization token or claim is constructed here.
                let header = json!({"op":"shell-scope","id":1,"schema":1,"parent":PARENT,"cwd":".","before":before,"after":after,"check":{"phase":"prepare"}});
                let body = serde_json::to_vec(&s.legacy_receipt()).map_err(|_| STALE)?;
                crate::shell_scope::validate(&header, &body)?;
                Ok(json!({"scope":"verified","authorizes":false,"synthetic":true}))
            }
            (Kind::Agent, Observation::Agent(a)) => Ok(
                json!({"scope":"verified","role":match a.role{Role::Leader=>"leader",Role::Worker=>"worker"},"authorizes":false,"synthetic":true}),
            ),
            _ => Err(STALE),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn facts() -> Facts {
        Facts {
            vm: VM.into(),
            project: "a".repeat(16),
            target: PROJECT.into(),
            boot: "b".repeat(32),
            revision: "c".repeat(64),
            identity: [1, 2],
            logical: [1, 2],
            mode: "read-write".into(),
            directory: (1, 3),
        }
    }
    #[test]
    fn every_owner_fact_drift_rejects_even_positive_observation() {
        let before = facts();
        assert!(compare(&before, &before, Kind::Shell).is_ok());
        for changed in [
            Facts {
                boot: "d".repeat(32),
                ..before.clone()
            },
            Facts {
                revision: "d".repeat(64),
                ..before.clone()
            },
            Facts {
                project: "d".repeat(16),
                ..before.clone()
            },
            Facts {
                target: "/home/ubuntu/projects/other".into(),
                ..before.clone()
            },
            Facts {
                identity: [1, 3],
                ..before.clone()
            },
            Facts {
                logical: [1, 3],
                ..before.clone()
            },
            Facts {
                directory: (1, 4),
                ..before.clone()
            },
            Facts {
                mode: "read-only".into(),
                ..before.clone()
            },
        ] {
            assert!(compare(&before, &changed, Kind::Shell).is_err());
        }
        let ro = Facts {
            mode: "read-only".into(),
            ..before.clone()
        };
        assert!(Kind::Shell.query(&ro).is_ok());
        assert!(!ro.valid(Kind::Shell));
        assert!(ro.valid(Kind::Chat));
        let obs = fixed_peer(&Kind::Shell.query(&before).unwrap(), Kind::Shell).unwrap();
        assert!(matches!(obs, Observation::Shell(_)));
        let wrong = Facts {
            target: "/home/ubuntu/projects/other".into(),
            ..before
        };
        assert!(fixed_peer(&Kind::Shell.query(&wrong).unwrap(), Kind::Shell).is_err());
    }
}
