//! Stateless read-only verifier for an already authorized host SDK observation.
//! Inherited private state RPC only. Never accepts command text, approval
//! tickets, stdout of a shell, permits, arbitrary Node operations or URLs.
//! Caller owns live VM/mount observations. Equality is a scope check, not
//! proof of guest-process identity, authentication or permission to execute.
use crate::{
    error::{Error, Result},
    projects::hex_lower,
};
use serde::Deserialize;
use serde_json::{json, Value};

const SCOPE: Error = Error::Project("Paseo не подтвердил текущую область Host Shell");
fn actor(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}
fn part(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && !s
            .bytes()
            .any(|c| c < 32 || c == 127 || c == b'/' || c == b'\\')
}
fn target(s: &str) -> bool {
    s.strip_prefix("/home/ubuntu/projects/")
        .is_some_and(|n| n.len() <= 255 && part(n))
}
fn within(p: &str, t: &str, requested: &str) -> bool {
    if requested.chars().count() > 1024
        || requested.starts_with('/')
        || requested.contains('\0')
        || requested.split('/').any(|c| c == "..")
    {
        return false;
    }
    if p == t {
        return true;
    }
    let Some(rel) = p.strip_prefix(t).and_then(|r| r.strip_prefix('/')) else {
        return false;
    };
    if !rel.split('/').all(part) {
        return false;
    }
    let mut path = requested.split('/').filter(|c| !c.is_empty() && *c != ".");
    rel.split('/').all(|c| path.next() == Some(c))
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Mount {
    vm: String,
    project_key: String,
    logical_key: String,
    project_path: String,
    boot: String,
    revision: String,
    checkout: [u64; 2],
    logical: [u64; 2],
}
impl Mount {
    fn valid(&self) -> bool {
        crate::vm_registry::valid_vm_name(&self.vm)
            && hex_lower(&self.project_key, 16, 16)
            && hex_lower(&self.logical_key, 16, 16)
            && target(&self.project_path)
            && hex_lower(&self.boot, 32, 32)
            && hex_lower(&self.revision, 64, 64)
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Origin {
    server_id: String,
    actor_cwd: String,
    mount: Mount,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, tag = "phase", rename_all = "lowercase")]
enum Previous {
    Prepare {},
    Confirm { origin: Box<Origin> },
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Envelope {
    op: String,
    id: u64,
    schema: u8,
    parent: String,
    cwd: String,
    before: Mount,
    after: Mount,
    check: Previous,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Receipt {
    ok: bool,
    server_id: String,
    agent: String,
    cwd: String,
}

/// Root ID has already been resolved by the worker dispatcher. No state read,
/// write, network, subprocess, ticket issue, claim or shell here.
pub(super) fn validate(header: &Value, body: &[u8]) -> Result<(Value, Vec<u8>)> {
    if body.is_empty() || body.len() > 8192 {
        return Err(Error::Invalid);
    }
    let h: Envelope = serde_json::from_value(header.clone()).map_err(|_| Error::Invalid)?;
    if h.op != "shell-scope"
        || h.id == 0
        || h.schema != 1
        || !actor(&h.parent)
        || !h.before.valid()
        || h.before != h.after
    {
        return Err(SCOPE);
    }
    // Strict flat response: typed deserialization rejects both duplicate known
    // keys and unknown keys, and preserves the exact UTF-8 bytes from the SDK.
    let r: Receipt = serde_json::from_slice(body).map_err(|_| SCOPE)?;
    if !r.ok
        || r.agent != h.parent
        || !actor(&r.server_id)
        || !within(&r.cwd, &h.before.project_path, &h.cwd)
    {
        return Err(SCOPE);
    }
    if let Previous::Confirm { origin } = h.check {
        if origin.mount != h.before || origin.server_id != r.server_id || origin.actor_cwd != r.cwd
        {
            return Err(SCOPE);
        }
    }
    Ok((
        json!({"ok":true}),
        serde_json::to_vec(&json!({"schema":1,"serverId":r.server_id,"actorCwd":r.cwd}))
            .map_err(|_| Error::Invalid)?,
    ))
}
#[cfg(test)]
mod tests;
