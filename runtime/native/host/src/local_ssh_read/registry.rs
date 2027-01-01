//! Ordinary inherited-control-pipe admission; the sole existing QMP
//! Registry owns both the exact live child and its read lease. No PID lookup.
use super::*;
use crate::qmp_registry::{Owned, Registry, Reply as QmpReply};
use serde_json::{json, Value};
use std::os::unix::fs::MetadataExt;
const RUNNING_FRESH: Duration = Duration::from_secs(5);
const MAX_JOBS: usize = 8;

pub(in crate::qmp_registry) struct LaunchSsh {
    vm: (u64, u64),
    port: u16,
}
impl LaunchSsh {
    pub(in crate::qmp_registry) fn capture(
        state: &StateRoot,
        name: &str,
        port: u16,
    ) -> Result<Self> {
        state.verify()?;
        if state.ssh_load(name)? != Some(port) {
            return Err(stale());
        }
        let vm = state.owner_vm_dir(name)?;
        let md = vm.metadata()?;
        Ok(Self {
            vm: (md.dev(), md.ino()),
            port,
        })
    }
    fn identity(&self, state: Arc<StateRoot>, name: &str) -> Result<Identity> {
        Identity::capture(state, name, self.vm, self.port)
    }
}
fn number(h: &Value, k: &str) -> Result<u64> {
    h.get(k)
        .and_then(Value::as_u64)
        .filter(|n| *n > 0)
        .ok_or(Error::Invalid)
}
fn text<'a>(h: &'a Value, k: &str) -> Result<&'a str> {
    h.get(k).and_then(Value::as_str).ok_or(Error::Invalid)
}
fn receipt(ticket: u64, state: &str) -> QmpReply {
    (json!({"ok":true,"ticket":ticket,"state":state}), vec![])
}
impl Owned {
    fn diagnostic_running(&self) -> Result<bool> {
        Ok(self.ready
            && !self.failed
            && self.running_proof.is_some()
            && self.child.poll()?.is_none())
    }
    fn diagnostic_fresh(&self) -> Result<u64> {
        if !self.diagnostic_running()? || self.pending.is_some() {
            return Err(stale());
        }
        self.running_proof
            .filter(|(_, when)| when.elapsed() <= RUNNING_FRESH)
            .map(|(seq, _)| seq)
            .ok_or_else(stale)
    }
    pub(super) fn begin_diagnostic(
        &mut self,
        state: Arc<StateRoot>,
        name: &str,
        query: Query,
    ) -> Result<QmpReply> {
        self.diagnostic_fresh()?;
        if self.diagnostic.is_some() {
            return Err(Error::Project("Local diagnostic pending"));
        }
        let identity = self
            .launched_ssh
            .as_ref()
            .ok_or_else(stale)?
            .identity(state, name)?;
        self.diagnostic_fresh()?;
        let ticket = self
            .diagnostic_sequence
            .checked_add(1)
            .ok_or(Error::Invalid)?;
        let job = Job::start(identity, query, ticket)?;
        self.diagnostic_sequence = ticket;
        self.diagnostic = Some(job);
        Ok(receipt(ticket, "pending"))
    }
    fn diagnostic_operation(&mut self, op: &str, ticket: u64, guard_ok: bool) -> Result<QmpReply> {
        if self.diagnostic.as_ref().map(|j| j.ticket) != Some(ticket) {
            return Err(Error::Project("Unknown local diagnostic"));
        }
        let scope_ok = match if guard_ok {
            self.diagnostic_running()
        } else {
            Ok(false)
        } {
            Ok(v) => v,
            Err(e) => {
                self.diagnostic.as_mut().expect("exact ticket").invalidate();
                return Err(e);
            }
        };
        let job = self.diagnostic.as_mut().expect("exact ticket");
        if op == "qmp-diagnostic-cancel" {
            job.invalidate();
        }
        let done = job.refresh(scope_ok, self.sequence);
        if !done {
            if op == "qmp-diagnostic-collect" {
                return Err(Error::Project("Local diagnostic pending"));
            }
            return Ok(receipt(ticket, "pending"));
        }
        if job.cancelled() {
            drop(self.diagnostic.take());
            return if op == "qmp-diagnostic-collect" {
                Err(stale())
            } else {
                Ok(receipt(ticket, "cancelled"))
            };
        }
        if op == "qmp-diagnostic-poll" {
            return Ok(receipt(ticket, "ready"));
        }
        if op != "qmp-diagnostic-collect" {
            return Err(Error::Invalid);
        }
        // A completed response must be collected exactly once and only after
        // a *new* running-status receipt strictly after the ready poll.
        let job = self.diagnostic.take().ok_or(Error::Invalid)?;
        let sequence = self.diagnostic_fresh()?;
        let value = job.collect(sequence)?;
        Ok((
            json!({"ok":true,"ticket":ticket}),
            serde_json::to_vec(&value).map_err(|_| Error::Invalid)?,
        ))
    }
}
impl Registry {
    pub(crate) fn execute_diagnostic(
        &mut self,
        state: &Arc<StateRoot>,
        owner: u64,
        h: &Value,
        op: &str,
    ) -> Result<QmpReply> {
        self.execute_diagnostic_checked(state, owner, h, op, Self::check_guard)
    }
    fn execute_diagnostic_checked(
        &mut self,
        state: &Arc<StateRoot>,
        owner: u64,
        h: &Value,
        op: &str,
        guard: impl FnOnce(&Self, &StateRoot) -> Result<()>,
    ) -> Result<QmpReply> {
        let name = text(h, "name")?;
        if !crate::vm_registry::valid_vm_name(name) || h.as_object().map_or(0, |m| m.len()) != 5 {
            return Err(Error::Invalid);
        }
        let handle = number(h, "handle")?;
        let key = (state.path().to_owned(), name.to_owned());
        if op == "qmp-diagnostic-begin" {
            let query = Query::parse(text(h, "query")?)?;
            self.children
                .get(&key)
                .filter(|o| o.owner == owner && o.handle == handle)
                .ok_or(Error::Project("Unknown QEMU child"))?;
            guard(self, state)?;
            state.verify()?;
            // Expired uncollected receipts may be discarded, never replayed;
            // the independent job deadline already bounded their actual child.
            for owned in self.children.values_mut() {
                let expired = owned
                    .diagnostic
                    .as_mut()
                    .is_some_and(|j| j.expired() && j.refresh(false, owned.sequence));
                if expired {
                    drop(owned.diagnostic.take());
                }
            }
            if self
                .children
                .values()
                .filter(|o| o.diagnostic.is_some())
                .count()
                >= MAX_JOBS
            {
                return Err(Error::Project("Local diagnostic limit reached"));
            }
            let owned = self
                .children
                .get_mut(&key)
                .filter(|o| o.owner == owner && o.handle == handle)
                .ok_or(Error::Project("Unknown QEMU child"))?;
            return owned.begin_diagnostic(state.clone(), name, query);
        }
        if !matches!(
            op,
            "qmp-diagnostic-poll" | "qmp-diagnostic-collect" | "qmp-diagnostic-cancel"
        ) {
            return Err(Error::Invalid);
        }
        let ticket = number(h, "ticket")?;
        // Cancellation must remain possible if a previously verified
        // supervisor lock/parent identity is now missing or replaced.
        // Never collect/return a positive receipt under a lost guard.
        let guard_ok = op != "qmp-diagnostic-cancel" && guard(self, state).is_ok();
        let owned = self
            .children
            .get_mut(&key)
            .filter(|o| o.owner == owner && o.handle == handle)
            .ok_or(Error::Project("Unknown QEMU child"))?;
        owned.diagnostic_operation(op, ticket, guard_ok)
    }
    #[cfg(test)]
    pub(super) fn diagnostic_test_guard(
        &mut self,
        state: &Arc<StateRoot>,
        owner: u64,
        h: &Value,
        op: &str,
        guard_ok: bool,
    ) -> Result<QmpReply> {
        self.execute_diagnostic_checked(state, owner, h, op, |_, _| {
            if guard_ok {
                Ok(())
            } else {
                Err(stale())
            }
        })
    }
}
