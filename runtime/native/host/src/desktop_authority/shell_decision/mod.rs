//! Private comparison for a desktop answer to a prepared, chat-bound Shell
//! offer. No RPC, command, stdout, grant, stored authorization or executor.
use super::{AuthorityMode, DesktopAuthority, DesktopPermit, LocalGate, Result, Scope, SMALL_BODY};
use serde::Deserialize;
use std::{marker::PhantomData, sync::Arc, time::Instant};

#[derive(Deserialize)]
enum AnswerOp {
    #[serde(rename = "answer-chat-shell")]
    ChatShell,
}
#[derive(Deserialize, Eq, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Choice {
    Allow,
    Deny,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Answer {
    #[serde(rename = "op")]
    _op: AnswerOp,
    vm: String,
    host_id: String,
    parent: String,
    id: String,
    choice: Choice,
}

// These are projections of the actual owner objects: they are never parsed
// from the public answer. The current binding comes from the same owner of
// the bridge, the offer from that bridge's immutable pending slot and v16
// origin; no command or output from the record is needed for comparison.
pub(crate) struct OwnerBridge<'a> {
    pub gate: &'a LocalGate,
    pub vm: &'a str,
    pub generation: &'a str,
}
pub(crate) struct Pending<'a> {
    pub kind: &'a str,
    pub origin_vm: &'a str,
    pub origin_generation: &'a str,
    pub host_id: &'a str,
    pub origin_host_id: &'a str,
    pub parent: &'a str,
    pub approval: &'a str,
    // Derived from the real mailbox remaining time using its snapshot start,
    // not the renderer's wall clock or a timeout supplied by the request.
    pub expires: Instant,
}
fn actor(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}
fn lower_hex32(s: &str) -> bool {
    s.len() == 32
        && s.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}
#[derive(Eq, PartialEq, Debug)]
pub(crate) enum Outcome<T> {
    Forbidden,
    Invalid,
    Stale,
    Matched(T),
}
/// A borrowed comparison result, not a credential. It contains neither an
/// approval id nor a command and cannot be serialized or used to execute.
pub(crate) struct Compared<'s> {
    choice: &'s Choice,
    _scope: PhantomData<&'s mut &'s ()>,
}
impl Compared<'_> {
    pub(crate) fn choice(&self) -> &Choice {
        self.choice
    }
}
impl DesktopAuthority {
    /// Intended callback: only the synchronous, short existing mailbox claim
    /// on the already locked exact owner instance; never run shell/SDK or I/O
    /// under this guard. A caller that just observes a match consumes no
    /// pending slot. Native claim remains authoritative for expiry and replay.
    pub(crate) fn with_chat_shell_match<T>(
        &self,
        permit: &DesktopPermit,
        key: &[u8],
        owner: &OwnerBridge<'_>,
        pending: Option<&Pending<'_>>,
        raw_answer: &[u8],
        on_match: impl for<'s> FnOnce(Compared<'s>) -> T,
    ) -> Result<Outcome<T>> {
        if self.mode != AuthorityMode::FullOwner || !Arc::ptr_eq(&self.gate.0, &owner.gate.0) {
            return Ok(Outcome::Forbidden);
        }
        let result = self.with_exact_scope(permit, key, Scope::Shell, || {
            if raw_answer.len() > SMALL_BODY {
                return Outcome::Invalid;
            }
            // Typed slice rejects duplicated fields as well as unknown keys.
            let Ok(a) = serde_json::from_slice::<Answer>(raw_answer) else {
                return Outcome::Invalid;
            };
            if !crate::vm_registry::valid_vm_name(&a.vm)
                || !actor(&a.host_id)
                || !actor(&a.parent)
                || !lower_hex32(&a.id)
            {
                return Outcome::Invalid;
            }
            let Some(p) = pending else {
                return Outcome::Stale;
            };
            if p.kind != "shell-command"
                || a.vm != owner.vm
                || p.origin_vm != owner.vm
                || !lower_hex32(owner.generation)
                || p.origin_generation != owner.generation
                || p.host_id != a.host_id
                || p.origin_host_id != a.host_id
                || p.parent != a.parent
                || p.approval != a.id
                || self.clock.now() >= p.expires
            {
                return Outcome::Stale;
            }
            Outcome::Matched(on_match(Compared {
                choice: &a.choice,
                _scope: PhantomData,
            }))
        })?;
        Ok(result.unwrap_or(Outcome::Forbidden))
    }
}
#[cfg(test)]
mod tests;
