//! Isolated owner console admission prerequisite. The future owner must
//! instantiate one gate per exact live generation and retire before
//! replacement/teardown. This module has no guest/MCP endpoint, no process
//! launch, no console discovery and no ability to change target.
use super::{LocalGate, OwnerPermit};
use crate::{
    error::{Error, Result},
    vm_registry::valid_vm_name,
};
use lyra_runtime_core::console_session::{
    input_writer::{InputNotStarted, InputWriteOutcome},
    ConsoleSession,
};
use serde_json::Value;
use std::{
    collections::VecDeque,
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

/// Actual live fixture accepts one fixed harmless guest printf only. The
/// output marker itself is NOT contained in the echoed input text.
pub(crate) const LIVE_FIXTURE_PROBE: &str = "printf 'LYRA_CONSOLE_FIXTURE_%s\\n' OK\n";
const MAX_PENDING: usize = 16;
const DEADLINE: Duration = Duration::from_secs(8);
const STALE: Error = Error::Project("Консоль недоступна или заменилась");
const BUSY: Error = Error::Project("Консоль занята");
const TIMEOUT: Error = Error::Project("Время ввода в консоль истекло");
const UNCERTAIN: Error = Error::State("Console input delivery uncertain");
const DISABLED: Error = Error::Project("Ввод в консоль недоступен");

pub(crate) struct InputRequest {
    name: String,
    terminal: String,
    text: String,
}
fn valid_terminal(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}
impl InputRequest {
    pub(crate) fn vm_name(&self) -> &str {
        &self.name
    }
    pub(crate) fn terminal(&self) -> &str {
        &self.terminal
    }
    pub(crate) fn is_live_fixture_probe(&self) -> bool {
        self.text == LIVE_FIXTURE_PROBE
    }
    pub(crate) fn parse(value: &Value) -> Result<Self> {
        let fields = value.as_object().ok_or(Error::Invalid)?;
        if fields.len() != 4
            || fields.get("operation").and_then(Value::as_str) != Some("qemu-console-input")
        {
            return Err(Error::Invalid);
        }
        let name = fields
            .get("name")
            .and_then(Value::as_str)
            .filter(|v| valid_vm_name(v))
            .ok_or(Error::Invalid)?;
        let terminal = fields
            .get("terminal")
            .and_then(Value::as_str)
            .filter(|v| valid_terminal(v))
            .ok_or(Error::Invalid)?;
        let text = fields
            .get("text")
            .and_then(Value::as_str)
            .filter(|v| v.chars().count() <= 2048)
            .ok_or(Error::Invalid)?;
        Ok(Self {
            name: name.into(),
            terminal: terminal.into(),
            text: text.into(),
        })
    }
}

/// Current evidence must come from the retained owner's VM registry under
/// its lock, not the HTTP body. G is its opaque live generation handle.
pub(crate) struct CurrentConsole<'a, G> {
    pub name: &'a str,
    pub terminal: &'a str,
    pub generation: &'a G,
    pub session: &'a Arc<ConsoleSession>,
    pub busy: bool,
}

struct Binding<G> {
    name: String,
    terminal: String,
    generation: G,
    session: Arc<ConsoleSession>,
}
#[derive(Default)]
struct Queue {
    sequence: u64,
    pending: VecDeque<u64>,
    active: Option<u64>,
    retired: bool,
    uncertain: bool,
}
impl Queue {
    fn fence(&mut self, uncertain: bool) {
        self.retired = true;
        self.uncertain |= uncertain;
        self.pending.clear();
    }
    fn error(&self) -> Error {
        if self.uncertain {
            UNCERTAIN
        } else {
            STALE
        }
    }
}
struct Inner<G> {
    binding: Binding<G>,
    queue: Mutex<Queue>,
    wake: Condvar,
}
pub(crate) struct ConsoleInputGate<G> {
    owner: LocalGate,
    enabled: bool,
    inner: Arc<Inner<G>>,
}
pub(crate) struct InputTicket<G> {
    inner: Arc<Inner<G>>,
    id: u64,
    deadline: Instant,
    text: String,
    completed: bool,
}
impl<G: Eq> ConsoleInputGate<G> {
    /// enabled is a trusted owner-mode decision, never request-controlled.
    pub(crate) fn new(
        owner: LocalGate,
        enabled: bool,
        name: String,
        terminal: String,
        generation: G,
        session: Arc<ConsoleSession>,
    ) -> Result<Self> {
        if !valid_vm_name(&name) || !valid_terminal(&terminal) {
            return Err(Error::Invalid);
        }
        Ok(Self {
            owner,
            enabled,
            inner: Arc::new(Inner {
                binding: Binding {
                    name,
                    terminal,
                    generation,
                    session,
                },
                queue: Mutex::new(Queue::default()),
                wake: Condvar::new(),
            }),
        })
    }
    /// Reserve under the existing owner lock, immediately release it, then
    /// consume the ticket outside that lock. Never block on serial I/O here.
    pub(crate) fn prepare(
        &self,
        request: InputRequest,
        permit: &OwnerPermit,
        current: CurrentConsole<'_, G>,
    ) -> Result<InputTicket<G>> {
        self.prepare_until(request, permit, current, Instant::now() + DEADLINE)
    }
    fn prepare_until(
        &self,
        request: InputRequest,
        permit: &OwnerPermit,
        current: CurrentConsole<'_, G>,
        deadline: Instant,
    ) -> Result<InputTicket<G>> {
        if !Arc::ptr_eq(&self.owner.0, &permit.gate) || !self.enabled {
            return Err(DISABLED);
        }
        let binding = &self.inner.binding;
        if request.name != binding.name
            || request.terminal != binding.terminal
            || current.name != binding.name
            || current.terminal != binding.terminal
            || current.generation != &binding.generation
            || !Arc::ptr_eq(current.session, &binding.session)
            || binding.session.is_closed()
        {
            return Err(STALE);
        }
        if current.busy {
            return Err(BUSY);
        }
        let mut q = self.inner.queue.lock().map_err(|_| UNCERTAIN)?;
        if q.retired {
            return Err(q.error());
        }
        if Instant::now() >= deadline {
            return Err(TIMEOUT);
        }
        if q.pending.len() + usize::from(q.active.is_some()) >= MAX_PENDING {
            return Err(BUSY);
        }
        let id = q.sequence.checked_add(1).ok_or(UNCERTAIN)?;
        q.sequence = id;
        q.pending.push_back(id);
        Ok(InputTicket {
            inner: self.inner.clone(),
            id,
            deadline,
            text: request.text,
            completed: false,
        })
    }
}
impl<G> ConsoleInputGate<G> {
    /// Must precede console replacement or resource close. In-flight admitted
    /// bytes may already have reached the exact old session; never assert
    /// rollback. Existing close() shuts the socket and wakes its writer.
    pub(crate) fn retire(&self) {
        if let Ok(mut q) = self.inner.queue.lock() {
            q.fence(false);
        }
        self.inner.wake.notify_all();
    }
}
impl<G> Drop for ConsoleInputGate<G> {
    fn drop(&mut self) {
        self.retire();
    }
}
impl<G> InputTicket<G> {
    pub(crate) fn send(self) -> Result<()> {
        self.send_with(|session, text, deadline| session.send_owner_bounded(text, deadline))
    }
    fn send_with(
        mut self,
        send: impl FnOnce(&ConsoleSession, &str, Instant) -> InputWriteOutcome,
    ) -> Result<()> {
        let mut q = self.inner.queue.lock().map_err(|_| UNCERTAIN)?;
        loop {
            if q.retired {
                return Err(q.error());
            }
            let left = self.deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(TIMEOUT);
            }
            if q.active.is_none() && q.pending.front() == Some(&self.id) {
                q.pending.pop_front();
                q.active = Some(self.id);
                break;
            }
            q = self
                .inner
                .wake
                .wait_timeout(q, left)
                .map_err(|_| UNCERTAIN)?
                .0;
        }
        drop(q);
        let receipt = send(&self.inner.binding.session, &self.text, self.deadline);
        let mut q = self.inner.queue.lock().map_err(|_| UNCERTAIN)?;
        q.active = None;
        self.completed = true;
        let result = match receipt {
            InputWriteOutcome::Sent if !q.retired => Ok(()),
            InputWriteOutcome::Sent => Err(q.error()),
            InputWriteOutcome::NotStarted(InputNotStarted::TimedOut) if !q.retired => Err(TIMEOUT),
            InputWriteOutcome::NotStarted(InputNotStarted::TimedOut) => Err(q.error()),
            InputWriteOutcome::NotStarted(_) => {
                q.fence(false);
                Err(q.error())
            }
            InputWriteOutcome::Uncertain => {
                q.fence(true);
                Err(UNCERTAIN)
            }
        };
        self.inner.wake.notify_all();
        result
    }
}
impl<G> Drop for InputTicket<G> {
    fn drop(&mut self) {
        if self.completed {
            return;
        }
        if let Ok(mut q) = self.inner.queue.lock() {
            if q.active == Some(self.id) {
                q.active = None;
                q.fence(true);
            } else {
                q.pending.retain(|id| *id != self.id);
            }
        }
        self.inner.wake.notify_all();
    }
}
#[cfg(test)]
#[path = "console_input_tests.rs"]
mod tests;

#[path = "console_input_fixture.rs"]
pub(crate) mod fixture;
