//! Durable local task handoff journal. No agent/provider/VM dispatch, process
//! launch, network access or model invocation. A separately authenticated
//! local integration may claim a handoff and report one opaque result; this
//! does not establish that a real agent ran. Only the owner binds parents.
use crate::{
    error::{Error, Result},
    state::StateRoot,
    strict_json,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
use subtle::ConstantTimeEq;

pub(crate) const PATH: &str = "clean-dispatch.json";
pub(crate) const MAX_STATE: usize = 512 * 1024;
const MAX_REVISION: u64 = (1 << 53) - 1;
const MAX_SCOPES: usize = 32;
const MAX_TASKS: usize = 256;
const ACTIVE_LIMIT: usize = 4;
const STALE: Error = Error::Project("Dispatch journal changed");
const DENIED: Error = Error::Project("Dispatch scope unavailable");

fn hex(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn parent(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}
fn text(s: &str, limit: usize) -> bool {
    !s.trim().is_empty()
        && s.len() <= limit
        && !s.chars().any(|c| {
            (c.is_control() && c != '\n' && c != '\t')
                || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
}
fn nonce(bytes: usize) -> Result<String> {
    let mut random = vec![0u8; bytes];
    getrandom::getrandom(&mut random).map_err(|_| Error::Invalid)?;
    Ok(crate::hex(&random))
}
fn digest(receipt: &str) -> String {
    crate::hex(&Sha256::digest(receipt.as_bytes()))
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Stage {
    PendingHandoff,
    HandoffClaimed,
    CompletionReported,
    Cancelled,
    Archived,
}
impl Stage {
    fn active(self) -> bool {
        matches!(self, Self::PendingHandoff | Self::HandoffClaimed)
    }
}
#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Reasoning {
    Low,
    Medium,
    High,
    Max,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Scope {
    project: String,
    project_identity: [u64; 2],
    parent: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Task {
    scope: String,
    title: String,
    prompt: String,
    reasoning: Reasoning,
    stage: Stage,
    created_revision: u64,
    previous: Option<String>,
    receipt_hash: Option<String>,
    reported_summary: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    version: u8,
    revision: u64,
    scopes: BTreeMap<String, Scope>,
    tasks: BTreeMap<String, Task>,
}
impl Default for Journal {
    fn default() -> Self {
        Self {
            version: 1,
            revision: 0,
            scopes: BTreeMap::new(),
            tasks: BTreeMap::new(),
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) enum Operation {
    Scopes {
        project: String,
    },
    BindParent {
        project: String,
        parent: String,
        expected_revision: u64,
    },
    List {
        project: String,
        scope: String,
    },
    Status {
        project: String,
        scope: String,
        task: String,
    },
    Create {
        project: String,
        scope: String,
        expected_revision: u64,
        title: String,
        prompt: String,
        reasoning: Reasoning,
    },
    NewTask {
        project: String,
        scope: String,
        expected_revision: u64,
        previous: String,
        title: String,
        prompt: String,
        reasoning: Reasoning,
    },
    Archive {
        project: String,
        scope: String,
        expected_revision: u64,
        task: String,
    },
    Cancel {
        project: String,
        scope: String,
        expected_revision: u64,
        task: String,
    },
    Claim {
        project: String,
        scope: String,
        expected_revision: u64,
        task: String,
    },
    Report {
        project: String,
        scope: String,
        expected_revision: u64,
        task: String,
        receipt: String,
        summary: String,
    },
}
impl Operation {
    pub(crate) fn project(&self) -> &str {
        match self {
            Self::Scopes { project }
            | Self::BindParent { project, .. }
            | Self::List { project, .. }
            | Self::Status { project, .. }
            | Self::Create { project, .. }
            | Self::NewTask { project, .. }
            | Self::Archive { project, .. }
            | Self::Cancel { project, .. }
            | Self::Claim { project, .. }
            | Self::Report { project, .. } => project,
        }
    }
    pub(crate) fn parse(value: Value) -> Result<Self> {
        serde_json::from_value(value).map_err(|_| Error::Invalid)
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Access {
    Owner,
    TrustedHandoff,
}

impl Journal {
    fn decode(raw: Option<&[u8]>) -> Result<Self> {
        let Some(raw) = raw else {
            return Ok(Self::default());
        };
        if raw.len() > MAX_STATE {
            return Err(Error::Invalid);
        }
        let v = strict_json::parse(raw).map_err(|_| Error::Invalid)?;
        let state: Self = serde_json::from_value(v).map_err(|_| Error::Invalid)?;
        if state.encode()?.as_slice() != raw {
            return Err(Error::Invalid);
        }
        Ok(state)
    }
    fn encode(&self) -> Result<Vec<u8>> {
        if self.version != 1
            || self.revision > MAX_REVISION
            || self.scopes.len() > MAX_SCOPES
            || self.tasks.len() > MAX_TASKS
        {
            return Err(Error::Invalid);
        }
        let mut parents = BTreeSet::new();
        for (id, s) in &self.scopes {
            if !hex(id, 32)
                || !hex(&s.project, 16)
                || !parent(&s.parent)
                || !parents.insert((&s.project, s.project_identity, &s.parent))
                || self.active(id) > ACTIVE_LIMIT
            {
                return Err(Error::Invalid);
            }
        }
        let mut revisions = BTreeSet::new();
        for (id, t) in &self.tasks {
            if !hex(id, 32)
                || !self.scopes.contains_key(&t.scope)
                || !text(&t.title, 128)
                || !text(&t.prompt, 8192)
                || t.created_revision == 0
                || t.created_revision > self.revision
                || !revisions.insert(t.created_revision)
                || t.receipt_hash.as_ref().is_some_and(|r| !hex(r, 64))
                || (t.stage == Stage::HandoffClaimed) != t.receipt_hash.is_some()
                || t.reported_summary.as_ref().is_some_and(|s| !text(s, 8192))
                || (t.stage == Stage::CompletionReported && t.reported_summary.is_none())
                || (t.stage.active() && t.reported_summary.is_some())
                || t.previous.as_ref().is_some_and(|p| {
                    self.tasks.get(p).is_none_or(|old| {
                        old.scope != t.scope
                            || old.created_revision >= t.created_revision
                            || old.stage.active()
                    })
                })
            {
                return Err(Error::Invalid);
            }
        }
        let raw = serde_json::to_vec(self).map_err(|_| Error::Invalid)?;
        if raw.len() > MAX_STATE {
            return Err(Error::Project("Dispatch history capacity reached"));
        }
        Ok(raw)
    }
    fn active(&self, scope: &str) -> usize {
        self.tasks
            .values()
            .filter(|t| t.scope == scope && t.stage.active())
            .count()
    }
    fn scope(&self, project: &str, scope: &str, project_identity: [u64; 2]) -> Result<&Scope> {
        if !hex(project, 16) || !hex(scope, 32) {
            return Err(DENIED);
        }
        self.scopes
            .get(scope)
            .filter(|s| s.project == project && s.project_identity == project_identity)
            .ok_or(DENIED)
    }
    fn task(&self, scope: &str, task: &str) -> Result<&Task> {
        if !hex(task, 32) {
            return Err(DENIED);
        }
        self.tasks
            .get(task)
            .filter(|t| t.scope == scope)
            .ok_or(DENIED)
    }
    fn scope_view(&self, id: &str, s: &Scope) -> Value {
        json!({"scope":id,"project":s.project,"parent":s.parent,"active_count":self.active(id),"active_limit":ACTIVE_LIMIT})
    }
    fn task_view(&self, id: &str, t: &Task) -> Value {
        json!({"id":id,"scope":t.scope,"title":t.title,"prompt":t.prompt,"reasoning":t.reasoning,
            "state":t.stage,"created_revision":t.created_revision,"previous":t.previous,"reported_summary":t.reported_summary})
    }
    fn base(&self, scope: Option<&str>) -> Value {
        let mut v =
            json!({"revision":self.revision,"execution_supported":false,"handoff_only":true});
        if let Some(id) = scope {
            if let Some(s) = self.scopes.get(id) {
                v["parent_scope"] = self.scope_view(id, s);
            }
        }
        v
    }
    fn task_reply(&self, scope: &str, task: &str) -> Result<Value> {
        let mut v = self.base(Some(scope));
        v["task"] = self.task_view(task, self.task(scope, task)?);
        Ok(v)
    }
    fn expected(&self, expected: u64) -> Result<()> {
        if self.revision != expected {
            return Err(STALE);
        }
        Ok(())
    }
    fn bump(&mut self) -> Result<()> {
        self.revision = self
            .revision
            .checked_add(1)
            .filter(|n| *n <= MAX_REVISION)
            .ok_or(STALE)?;
        Ok(())
    }
    fn fresh_id(map_has: impl Fn(&str) -> bool) -> Result<String> {
        for _ in 0..8 {
            let n = nonce(16)?;
            if !map_has(&n) {
                return Ok(n);
            }
        }
        Err(Error::Invalid)
    }
    #[allow(clippy::too_many_arguments)]
    fn create(
        &mut self,
        project: &str,
        scope: &str,
        project_identity: [u64; 2],
        expected: u64,
        title: String,
        prompt: String,
        reasoning: Reasoning,
        previous: Option<String>,
    ) -> Result<Value> {
        self.scope(project, scope, project_identity)?;
        self.expected(expected)?;
        if !text(&title, 128) || !text(&prompt, 8192) {
            return Err(Error::Invalid);
        }
        if let Some(id) = &previous {
            if self.task(scope, id)?.stage.active() {
                return Err(Error::Project(
                    "Finish or withdraw the previous handoff first",
                ));
            }
        }
        if self.active(scope) >= ACTIVE_LIMIT {
            return Err(Error::DispatchCapacity {
                active: self.active(scope),
                limit: ACTIVE_LIMIT,
            });
        }
        if self.tasks.len() >= MAX_TASKS {
            return Err(Error::Project("Dispatch history capacity reached"));
        }
        let id = Self::fresh_id(|id| self.tasks.contains_key(id))?;
        self.bump()?;
        self.tasks.insert(
            id.clone(),
            Task {
                scope: scope.into(),
                title,
                prompt,
                reasoning,
                stage: Stage::PendingHandoff,
                created_revision: self.revision,
                previous,
                receipt_hash: None,
                reported_summary: None,
            },
        );
        self.task_reply(scope, &id)
    }
    fn apply(
        &mut self,
        op: Operation,
        access: Access,
        project_identity: [u64; 2],
    ) -> Result<Value> {
        use Operation::*;
        match op {
            Scopes { project } => {
                if access != Access::Owner || !hex(&project, 16) {
                    return Err(DENIED);
                }
                let mut v = self.base(None);
                v["scopes"] = json!(self
                    .scopes
                    .iter()
                    .filter(|(_, s)| s.project == project && s.project_identity == project_identity)
                    .map(|(id, s)| self.scope_view(id, s))
                    .collect::<Vec<_>>());
                Ok(v)
            }
            BindParent {
                project,
                parent: p,
                expected_revision,
            } => {
                if access != Access::Owner || !hex(&project, 16) || !parent(&p) {
                    return Err(DENIED);
                }
                self.expected(expected_revision)?;
                if let Some((id, _)) = self.scopes.iter().find(|(_, s)| {
                    s.project == project && s.parent == p && s.project_identity == project_identity
                }) {
                    return Ok(self.base(Some(id)));
                }
                if self.scopes.len() >= MAX_SCOPES {
                    return Err(Error::Project("Dispatch parent capacity reached"));
                }
                let id = Self::fresh_id(|id| self.scopes.contains_key(id))?;
                self.bump()?;
                self.scopes.insert(
                    id.clone(),
                    Scope {
                        project,
                        parent: p,
                        project_identity,
                    },
                );
                Ok(self.base(Some(&id)))
            }
            List { project, scope } => {
                self.scope(&project, &scope, project_identity)?;
                let mut rows = self
                    .tasks
                    .iter()
                    .filter(|(_, t)| t.scope == scope)
                    .collect::<Vec<_>>();
                rows.sort_by_key(|(_, t)| t.created_revision);
                let mut v = self.base(Some(&scope));
                v["tasks"] = json!(rows
                    .into_iter()
                    .map(|(id, t)| self.task_view(id, t))
                    .collect::<Vec<_>>());
                Ok(v)
            }
            Status {
                project,
                scope,
                task,
            } => {
                self.scope(&project, &scope, project_identity)?;
                self.task_reply(&scope, &task)
            }
            Create {
                project,
                scope,
                expected_revision,
                title,
                prompt,
                reasoning,
            } => self.create(
                &project,
                &scope,
                project_identity,
                expected_revision,
                title,
                prompt,
                reasoning,
                None,
            ),
            NewTask {
                project,
                scope,
                expected_revision,
                previous,
                title,
                prompt,
                reasoning,
            } => self.create(
                &project,
                &scope,
                project_identity,
                expected_revision,
                title,
                prompt,
                reasoning,
                Some(previous),
            ),
            Archive {
                project,
                scope,
                expected_revision,
                task,
            } => {
                self.scope(&project, &scope, project_identity)?;
                self.expected(expected_revision)?;
                if self.task(&scope, &task)?.stage != Stage::Archived {
                    let t = self.tasks.get_mut(&task).ok_or(DENIED)?;
                    t.stage = Stage::Archived;
                    t.receipt_hash = None;
                    self.bump()?;
                }
                self.task_reply(&scope, &task)
            }
            Cancel {
                project,
                scope,
                expected_revision,
                task,
            } => {
                self.scope(&project, &scope, project_identity)?;
                self.expected(expected_revision)?;
                let stage = self.task(&scope, &task)?.stage;
                if stage == Stage::Cancelled {
                    return self.task_reply(&scope, &task);
                }
                if !stage.active() {
                    return Err(STALE);
                }
                let t = self.tasks.get_mut(&task).ok_or(DENIED)?;
                t.stage = Stage::Cancelled;
                t.receipt_hash = None;
                self.bump()?;
                self.task_reply(&scope, &task)
            }
            Claim {
                project,
                scope,
                expected_revision,
                task,
            } => {
                if access != Access::TrustedHandoff {
                    return Err(DENIED);
                }
                self.scope(&project, &scope, project_identity)?;
                self.expected(expected_revision)?;
                if self.task(&scope, &task)?.stage != Stage::PendingHandoff {
                    return Err(STALE);
                }
                let receipt = nonce(32)?;
                let t = self.tasks.get_mut(&task).ok_or(DENIED)?;
                t.stage = Stage::HandoffClaimed;
                t.receipt_hash = Some(digest(&receipt));
                self.bump()?;
                let mut v = self.task_reply(&scope, &task)?;
                v["receipt"] = json!(receipt);
                Ok(v)
            }
            Report {
                project,
                scope,
                expected_revision,
                task,
                receipt,
                summary,
            } => {
                if access != Access::TrustedHandoff || !hex(&receipt, 64) || !text(&summary, 8192) {
                    return Err(DENIED);
                }
                self.scope(&project, &scope, project_identity)?;
                self.expected(expected_revision)?;
                let row = self.task(&scope, &task)?;
                if row.stage != Stage::HandoffClaimed
                    || !row.receipt_hash.as_ref().is_some_and(|h| {
                        bool::from(h.as_bytes().ct_eq(digest(&receipt).as_bytes()))
                    })
                {
                    return Err(STALE);
                }
                let t = self.tasks.get_mut(&task).ok_or(DENIED)?;
                t.stage = Stage::CompletionReported;
                t.receipt_hash = None;
                t.reported_summary = Some(summary);
                self.bump()?;
                self.task_reply(&scope, &task)
            }
        }
    }
}

/// Single LocalOwner mutation lane, using StateRoot exact private CAS.
pub(super) struct CleanDispatch {
    root: Arc<StateRoot>,
}
impl CleanDispatch {
    pub(super) fn new(root: Arc<StateRoot>) -> Self {
        Self { root }
    }
    pub(super) fn execute(
        &self,
        op: Operation,
        access: Access,
        project_identity: [u64; 2],
    ) -> Result<Value> {
        self.root.verify()?;
        let raw = self.root.read_clean_dispatch()?;
        let mut journal = Journal::decode(raw.as_deref())?;
        let before = journal.revision;
        let reply = journal.apply(op, access, project_identity)?;
        if serde_json::to_vec(&reply)
            .map_err(|_| Error::Invalid)?
            .len()
            > 768 * 1024
        {
            return Err(Error::Invalid);
        }
        if journal.revision != before {
            let bytes = journal.encode()?;
            self.root.verify()?;
            self.root.publish_clean_dispatch(raw.as_deref(), &bytes)?;
        }
        self.root.verify()?;
        Ok(reply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const PROJECT: &str = "0123456789abcdef";
    fn op(j: &mut Journal, v: Value, a: Access) -> Result<Value> {
        j.apply(Operation::parse(v)?, a, [1, 2])
    }
    #[test]
    fn scoped_handoff_active_limit_and_one_shot_receipt() {
        let mut j = Journal::default();
        let bind =
            json!({"op":"bind-parent","project":PROJECT,"parent":"leader","expected_revision":0});
        assert!(op(&mut j, bind.clone(), Access::TrustedHandoff).is_err());
        let s = op(&mut j, bind, Access::Owner).unwrap()["parent_scope"]["scope"]
            .as_str()
            .unwrap()
            .to_owned();
        let create = |revision| json!({"op":"create","project":PROJECT,"scope":s,"expected_revision":revision,"title":"Review","prompt":"Review synthetic code","reasoning":"medium"});
        let mut ids = Vec::new();
        for r in 1..=4 {
            ids.push(
                op(&mut j, create(r), Access::TrustedHandoff).unwrap()["task"]["id"]
                    .as_str()
                    .unwrap()
                    .to_owned(),
            );
        }
        assert!(matches!(
            op(&mut j, create(5), Access::Owner),
            Err(Error::DispatchCapacity {
                active: 4,
                limit: 4
            })
        ));
        let a =
            json!({"op":"archive","project":PROJECT,"scope":s,"task":ids[0],"expected_revision":5});
        op(&mut j, a, Access::Owner).unwrap();
        assert_eq!(j.active(&s), 3);
        op(&mut j, create(6), Access::TrustedHandoff).unwrap();
        assert_eq!(j.active(&s), 4);
        let claim =
            json!({"op":"claim","project":PROJECT,"scope":s,"task":ids[1],"expected_revision":7});
        assert!(op(&mut j, claim.clone(), Access::Owner).is_err());
        let token = op(&mut j, claim, Access::TrustedHandoff).unwrap()["receipt"]
            .as_str()
            .unwrap()
            .to_owned();
        let raw = j.encode().unwrap();
        assert!(!String::from_utf8_lossy(&raw).contains(&token));
        let mut j = Journal::decode(Some(&raw)).unwrap();
        let report = json!({"op":"report","project":PROJECT,"scope":s,"task":ids[1],"expected_revision":8,"receipt":token,"summary":"Synthetic handoff result"});
        let v = op(&mut j, report.clone(), Access::TrustedHandoff).unwrap();
        assert_eq!(v["execution_supported"], false);
        assert_eq!(v["task"]["state"], "completion-reported");
        assert_eq!(j.active(&s), 3);
        assert!(op(&mut j, report, Access::TrustedHandoff).is_err());
        assert!(op(
            &mut j,
            json!({"op":"status","project":"fedcba9876543210","scope":s,"task":ids[1]}),
            Access::TrustedHandoff
        )
        .is_err());
        let new = json!({"op":"new-task","project":PROJECT,"scope":s,"expected_revision":9,"previous":ids[1],"title":"Next","prompt":"Next handoff","reasoning":"high"});
        let v = op(&mut j, new, Access::TrustedHandoff).unwrap();
        assert_eq!(v["task"]["previous"], ids[1]);
        assert_eq!(v["task"]["reasoning"], "high");
    }
}
