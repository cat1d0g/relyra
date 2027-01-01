//! Ephemeral submit-only Host Shell inbox. No execution, grants, file access,
//! command tickets or owner credentials. Only the authenticated owner binds
//! the exact local workspace and can inspect/dismiss/revoke its drafts.
use crate::{
    error::{Error, Result},
    projects::Project,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

const SCOPES: usize = 16;
const PENDING: usize = 4;
const SEEN: usize = 16;
const DENIED: Error = Error::Project("Host Shell proposal scope unavailable");

fn hex(s: &str, len: usize) -> bool {
    crate::projects::hex_lower(s, len, len)
}
fn ascii(s: &str, limit: usize) -> bool {
    s.len() <= limit && s.bytes().all(|b| (32..=126).contains(&b))
}
fn id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}
fn path(s: &str) -> bool {
    ascii(s, 4096)
        && s.strip_prefix('/')
            .is_some_and(|p| p.split('/').all(|c| !c.is_empty() && c != "." && c != ".."))
}
fn leaf(s: &str, spaces: bool) -> bool {
    s.bytes()
        .next()
        .is_some_and(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-. ".contains(&b) && (spaces || b != b' '))
}
fn program(s: &str) -> bool {
    // A bare program name is only a request to resolve the owner's PATH.
    // No implicit executable grant or execution follows from this selector.
    let p = s
        .strip_prefix("/bin/")
        .or_else(|| s.strip_prefix("/usr/bin/"))
        .unwrap_or(s);
    p.len() <= 128 && leaf(p, false)
}
fn file(s: &str) -> bool {
    s.len() <= 500 && s.split('/').count() <= 12 && s.split('/').all(|p| leaf(p, true))
}
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Source {
    agent: String,
    workspace: String,
    cwd: String,
}
impl Source {
    fn valid(&self) -> bool {
        id(&self.agent) && id(&self.workspace) && path(&self.cwd)
    }
}
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Step {
    program: String,
    args: Vec<String>,
    inputs: Vec<String>,
}
fn input(s: &str, index: usize) -> bool {
    if let Some(raw) = s.strip_prefix("step:") {
        return raw
            .parse::<usize>()
            .is_ok_and(|n| n > 0 && n <= index && n.to_string() == raw);
    }
    file(s)
}
impl Step {
    fn valid(&self, index: usize) -> bool {
        program(&self.program)
            && self.args.len() <= 64
            && self.args.iter().all(|x| ascii(x, 2048))
            && self.args.iter().map(|x| x.len()).sum::<usize>() <= 12000
            && self.inputs.len() <= 12
            && self.inputs.iter().all(|x| input(x, index))
            && self.inputs.iter().collect::<BTreeSet<_>>().len() == self.inputs.len()
    }
}
#[derive(Debug, Deserialize, Serialize)]
#[serde(untagged, deny_unknown_fields)]
pub(super) enum Spec {
    Single(Step),
    Sequence { steps: Vec<Step> },
}
impl Spec {
    // Serde also accepts positional structs. On the wire only exact object
    // shapes are allowed, including every individual step.
    pub(super) fn object_shape(v: &Value) -> bool {
        v.is_object()
            && match v.get("steps") {
                Some(steps) => steps
                    .as_array()
                    .is_some_and(|s| s.iter().all(Value::is_object)),
                None => true,
            }
    }
    pub(super) fn valid(&self) -> bool {
        match self {
            Self::Single(s) => s.valid(0),
            Self::Sequence { steps } => {
                (2..=6).contains(&steps.len()) && steps.iter().enumerate().all(|(i, s)| s.valid(i))
            }
        }
    }
}
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Proposal {
    version: u8,
    #[serde(rename = "type")]
    kind: String,
    status: String,
    source: Source,
    spec: Spec,
}
impl Proposal {
    fn valid(&self) -> bool {
        self.version == 1
            && self.kind == "host-shell-proposal"
            && self.status == "draft-not-executed"
            && self.source.valid()
            && self.spec.valid()
            && serde_json::to_vec(self).is_ok_and(|v| v.len() <= 32000)
    }
}
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) enum OwnerOperation {
    Bind {
        project: String,
        source: Source,
    },
    List {
        project: String,
    },
    Revoke {
        project: String,
        scope: String,
    },
    Dismiss {
        project: String,
        scope: String,
        request_id: String,
    },
}
impl OwnerOperation {
    pub(crate) fn parse(v: Value) -> Result<Self> {
        serde_json::from_value(v).map_err(|_| Error::Invalid)
    }
    pub(crate) fn project(&self) -> &str {
        match self {
            Self::Bind { project, .. }
            | Self::List { project }
            | Self::Revoke { project, .. }
            | Self::Dismiss { project, .. } => project,
        }
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Submit {
    op: String,
    pub(crate) project: String,
    scope: String,
    request_id: String,
    proposal: Proposal,
}
impl Submit {
    pub(crate) fn parse(v: Value) -> Result<Self> {
        if !Spec::object_shape(&v["proposal"]["spec"]) {
            return Err(Error::Invalid);
        }
        let s: Self = serde_json::from_value(v).map_err(|_| Error::Invalid)?;
        if s.op != "submit"
            || !hex(&s.project, 16)
            || !hex(&s.scope, 32)
            || !hex(&s.request_id, 32)
            || !s.proposal.valid()
        {
            return Err(Error::Invalid);
        }
        Ok(s)
    }
}
struct Scope {
    project: String,
    identity: [u64; 2],
    source: Source,
    pending: BTreeMap<String, Proposal>,
    // Retain dismissed IDs until revoke/restart. Never silently evict a
    // request ID and permit an uncertain client to resubmit it.
    seen: BTreeSet<String>,
}
impl Scope {
    fn belongs(&self, p: &Project) -> bool {
        p.shared
            && self.project == p.key
            && self.identity == p.identity
            && self.source.cwd == p.root
    }
    fn view(&self, id: &str) -> Value {
        json!({"scope":id,"project":self.project,"source":self.source,
            "requests":self.pending.iter().map(|(id,p)|json!({"request_id":id,"proposal":p})).collect::<Vec<_>>(),
            "remaining":SEEN-self.seen.len()})
    }
}
#[derive(Default)]
pub(crate) struct Inbox(BTreeMap<String, Scope>);
impl Inbox {
    pub(crate) fn retain_projects(&mut self, projects: &[Project]) {
        self.0.retain(|_, s| projects.iter().any(|p| s.belongs(p)));
    }
    pub(crate) fn owner(&mut self, op: OwnerOperation, p: &Project) -> Result<Value> {
        if !p.shared || op.project() != p.key || !hex(&p.key, 16) {
            return Err(DENIED);
        }
        match op {
            OwnerOperation::Bind { source, .. } => {
                if !source.valid()
                    || source.cwd != p.root
                    || self.0.len() >= SCOPES
                    || self.0.values().any(|s| s.belongs(p) && s.source == source)
                {
                    return Err(DENIED);
                }
                let scope = crate::toolchain_registry::nonce()?;
                if self.0.contains_key(&scope) {
                    return Err(DENIED);
                }
                self.0.insert(
                    scope.clone(),
                    Scope {
                        project: p.key.clone(),
                        identity: p.identity,
                        source,
                        pending: Default::default(),
                        seen: Default::default(),
                    },
                );
                Ok(
                    json!({"status":"bound-not-executable","scope":scope,"execution_supported":false}),
                )
            }
            OwnerOperation::List { .. } => Ok(json!({"execution_supported":false,
                "scopes":self.0.iter().filter(|(_,s)|s.belongs(p)).map(|(id,s)|s.view(id)).collect::<Vec<_>>()})),
            OwnerOperation::Revoke { scope, .. } => {
                if self.0.get(&scope).is_none_or(|s| !s.belongs(p)) {
                    return Err(DENIED);
                }
                self.0.remove(&scope);
                Ok(json!({"status":"revoked","execution_supported":false}))
            }
            OwnerOperation::Dismiss {
                scope, request_id, ..
            } => {
                let s = self
                    .0
                    .get_mut(&scope)
                    .filter(|s| s.belongs(p))
                    .ok_or(DENIED)?;
                if s.pending.remove(&request_id).is_none() {
                    return Err(DENIED);
                }
                Ok(json!({"status":"dismissed-not-executed","execution_supported":false}))
            }
        }
    }
    pub(crate) fn submit(&mut self, r: Submit, p: &Project) -> Result<Value> {
        let s = self
            .0
            .get_mut(&r.scope)
            .filter(|s| s.belongs(p))
            .ok_or(DENIED)?;
        if p.key != r.project
            || r.proposal.source != s.source
            || !r.proposal.valid()
            || s.pending.len() >= PENDING
            || s.seen.len() >= SEEN
            || s.seen.contains(&r.request_id)
        {
            return Err(DENIED);
        }
        s.seen.insert(r.request_id.clone());
        s.pending.insert(r.request_id.clone(), r.proposal);
        // No listing, review, command ticket, result, input bytes or authority
        // returned to the adapter. Receipt is just the submitted request ID.
        Ok(
            json!({"status":"queued-not-executed","request_id":r.request_id,"execution_supported":false}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn project() -> Project {
        Project {
            key: "a".repeat(16),
            root: "/Users/local/fixture".into(),
            name: "fixture".into(),
            target: "/home/ubuntu/projects/fixture".into(),
            identity: [1, 2],
            shared: true,
        }
    }
    fn source() -> Value {
        json!({"agent":"agent","workspace":"workspace","cwd":"/Users/local/fixture"})
    }
    fn binding(p: &Project) -> OwnerOperation {
        OwnerOperation::parse(json!({"op":"bind","project":p.key,"source":source()})).unwrap()
    }
    fn request(p: &Project, scope: &str, id: &str) -> Value {
        json!({"op":"submit","project":p.key,"scope":scope,"request_id":id,
            "proposal":{"version":1,"type":"host-shell-proposal","status":"draft-not-executed",
                "source":source(),"spec":{"program":"/bin/cat","args":["input0"],"inputs":["a.txt"]}}})
    }
    #[test]
    fn shell_proposal_sequence_is_bounded_and_backward_only() {
        let p = project();
        let mut inbox = Inbox::default();
        let bound = inbox.owner(binding(&p), &p).unwrap();
        let scope = bound["scope"].as_str().unwrap();
        let mut data = request(&p, scope, &"a".repeat(32));
        let first = data["proposal"]["spec"].clone();
        let second = json!({"program":"uniq","args":["input0"],"inputs":["step:1"]});
        let sequence = json!({"steps":[first,second]});
        for bad in [
            json!({"steps":[]}),
            json!({"steps":[first]}),
            json!({"steps":vec![first.clone();7]}),
            json!({"program":"cat","args":[],"inputs":[],"steps":[first,second]}),
            json!({"steps":[first,["uniq",["input0"],["step:1"]]]}),
            json!({"steps":[second,first]}),
            json!({"steps":[first,{"program":"uniq","args":[],"inputs":["step:2"]}]}),
            json!({"steps":[first,{"program":"uniq","args":[],"inputs":["step:01"]}]}),
            json!({"steps":[first,{"program":"uniq","args":[],"inputs":["step:1","step:1"]}]}),
            json!({"steps":[first,{"program":"grant:bad","args":[],"inputs":[]}]}),
            json!({"steps":[first,{"program":"uniq","args":[],"inputs":["/private/file"]}]}),
            json!({"steps":[first,{"program":"uniq","args":[],"inputs":["stdout:bad"]}]}),
        ] {
            data["proposal"]["spec"] = bad;
            assert!(Submit::parse(data.clone()).is_err());
        }
        data["proposal"]["spec"] = sequence;
        assert_eq!(
            inbox
                .submit(Submit::parse(data.clone()).unwrap(), &p)
                .unwrap()["status"],
            "queued-not-executed"
        );
        let view = inbox
            .owner(
                OwnerOperation::List {
                    project: p.key.clone(),
                },
                &p,
            )
            .unwrap();
        assert_eq!(
            view["scopes"][0]["requests"][0]["proposal"]["spec"],
            data["proposal"]["spec"]
        );
    }
    #[test]
    fn shell_proposal_binding_and_replay_are_exact() {
        let mut inbox = Inbox::default();
        let p = project();
        let bound = inbox.owner(binding(&p), &p).unwrap();
        let scope = bound["scope"].as_str().unwrap();
        assert!(inbox.owner(binding(&p), &p).is_err());
        let id = "b".repeat(32);
        let data = request(&p, scope, &id);
        let mut wrong = data.clone();
        wrong["proposal"]["source"]["agent"] = json!("other");
        assert!(inbox.submit(Submit::parse(wrong).unwrap(), &p).is_err());
        let mut changed = p.clone();
        changed.identity = [1, 3];
        assert!(inbox
            .submit(Submit::parse(data.clone()).unwrap(), &changed)
            .is_err());
        assert_eq!(
            inbox
                .submit(Submit::parse(data.clone()).unwrap(), &p)
                .unwrap()["status"],
            "queued-not-executed"
        );
        assert!(inbox
            .submit(Submit::parse(data.clone()).unwrap(), &p)
            .is_err());
        let dismiss = OwnerOperation::Dismiss {
            project: p.key.clone(),
            scope: scope.into(),
            request_id: id,
        };
        inbox.owner(dismiss, &p).unwrap();
        assert!(inbox
            .submit(Submit::parse(data.clone()).unwrap(), &p)
            .is_err());
        let mut unshared = p.clone();
        unshared.shared = false;
        inbox.retain_projects(&[unshared]);
        assert!(inbox.submit(Submit::parse(data).unwrap(), &p).is_err());
    }
    #[test]
    fn bare_program_selector_is_data_only_and_rejects_authority_or_paths() {
        for name in ["tool-name", "node", "cat", "/bin/cat", "/usr/bin/uniq"] {
            assert!(program(name), "{name}");
        }
        for name in [
            "",
            ".",
            "..",
            ".hidden",
            "../tool",
            "dir/tool",
            "/opt/tool",
            "grant:id",
            "tool x",
            "cat;whoami",
            "cat\n",
        ] {
            assert!(!program(name), "{name}");
        }
        let p = project();
        let mut inbox = Inbox::default();
        let bound = inbox.owner(binding(&p), &p).unwrap();
        let scope = bound["scope"].as_str().unwrap();
        let mut data = request(&p, scope, &"a".repeat(32));
        data["proposal"]["spec"]["program"] = json!("fixture-tool");
        let saved = inbox.submit(Submit::parse(data).unwrap(), &p).unwrap();
        assert_eq!(saved["status"], "queued-not-executed");
        assert_eq!(saved["execution_supported"], false);
    }
    #[test]
    fn shell_proposal_shape_and_capacity() {
        let mut inbox = Inbox::default();
        let p = project();
        let bound = inbox.owner(binding(&p), &p).unwrap();
        let scope = bound["scope"].as_str().unwrap();
        for i in 0..PENDING {
            inbox
                .submit(
                    Submit::parse(request(&p, scope, &format!("{i:032x}"))).unwrap(),
                    &p,
                )
                .unwrap();
        }
        assert!(inbox
            .submit(
                Submit::parse(request(&p, scope, &"d".repeat(32))).unwrap(),
                &p
            )
            .is_err());
        let mut bad = request(&p, scope, &"d".repeat(32));
        bad["proposal"]["spec"]["inputs"] = json!(["../x"]);
        assert!(Submit::parse(bad).is_err());
        let mut bad = request(&p, scope, &"d".repeat(32));
        bad["op"] = json!("approve");
        assert!(Submit::parse(bad).is_err());
        let mut bad = request(&p, scope, &"d".repeat(32));
        bad["proposal"]["ticket"] = json!("forged");
        assert!(Submit::parse(bad).is_err());
    }
}
