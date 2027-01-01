//! Private live operation coordination on a single owner root. No permission,
//! execution, project or provider policy is granted by a busy receipt.
use crate::error::{Error, Result};
use crate::vm_registry::valid_vm_name;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lane {
    Host,
    Harness,
    Lifecycle,
}
#[derive(Clone, Copy)]
struct Rule {
    lane: Lane,
    both: bool,
    max: usize,
}
fn rule(op: &str) -> Option<Rule> {
    let (lane, both, max) = match op {
        // Preserve the deliberately asymmetric former sets.
        "host-shell" => (Lane::Host, false, 1),
        "harness-operation" => (Lane::Harness, false, 1),
        "mcp" | "port" => (Lane::Host, true, 1),
        "apply-changes" => (Lane::Host, true, 2),
        "harness-access" | "paseo" | "worktree" => (Lane::Harness, true, 1),
        "dispatch" | "child-action" => (Lane::Harness, true, 2),
        "vm-lifecycle" => (Lane::Lifecycle, true, 1),
        _ => return None,
    };
    Some(Rule { lane, both, max })
}
#[derive(Debug, PartialEq, Eq)]
enum HttpPhase {
    Reserved,
    Claimed,
    Started,
}
#[derive(Debug)]
struct HttpAction {
    action: String,
    phase: HttpPhase,
}
#[derive(Debug)]
struct Lease {
    owner: u64,
    lane: Lane,
    names: BTreeSet<String>,
    root_exclusive: bool,
    direct: Option<HttpAction>,
}
impl std::fmt::Debug for Lane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Host => "host",
            Self::Harness => "harness",
            Self::Lifecycle => "lifecycle",
        })
    }
}
#[derive(Default)]
pub(crate) struct Table {
    leases: BTreeMap<String, Lease>,
}
impl Table {
    fn available(&self, rule: Rule, names: &BTreeSet<String>) -> bool {
        if rule.lane == Lane::Lifecycle && self.leases.values().any(|l| l.root_exclusive) {
            return false;
        }
        self.leases.values().all(|l| {
            (!rule.both && l.lane != rule.lane && l.lane != Lane::Lifecycle)
                || l.names.is_disjoint(names)
        })
    }
    pub(crate) fn held(&self, owner: u64) -> bool {
        self.leases.values().any(|l| l.owner == owner)
    }
    pub(crate) fn execute(&mut self, owner: u64, request: &Value) -> Result<Value> {
        let row = request.as_object().ok_or(Error::Invalid)?;
        let action = request["action"].as_str().ok_or(Error::Invalid)?;
        if action == "release" {
            if row.len() != 2 {
                return Err(Error::Invalid);
            }
            let receipt = request["receipt"]
                .as_str()
                .filter(|s| {
                    s.len() == 32
                        && s.bytes()
                            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                })
                .ok_or(Error::Invalid)?;
            if self
                .leases
                .get(receipt)
                .is_none_or(|l| l.owner != owner || l.root_exclusive || l.direct.is_some())
            {
                return Err(Error::Invalid);
            }
            self.leases.remove(receipt);
            return Ok(json!({"released":true}));
        }
        if !matches!(action, "check" | "acquire") || row.len() != 3 {
            return Err(Error::Invalid);
        }
        let operation = request["operation"].as_str().ok_or(Error::Invalid)?;
        let rule = rule(operation).ok_or(Error::Invalid)?;
        let values = request["names"]
            .as_array()
            .filter(|v| !v.is_empty() && v.len() <= rule.max)
            .ok_or(Error::Invalid)?;
        let names = values
            .iter()
            .map(|v| {
                v.as_str()
                    .filter(|s| valid_vm_name(s))
                    .map(str::to_owned)
                    .ok_or(Error::Invalid)
            })
            .collect::<Result<BTreeSet<_>>>()?;
        let available = self.available(rule, &names);
        if action == "check" {
            return Ok(json!({"available":available}));
        }
        if !available || self.leases.len() >= 1024 {
            return Err(Error::Project("Дождитесь завершения операции этой VM"));
        }
        let mut bytes = [0u8; 16];
        getrandom::getrandom(&mut bytes)
            .map_err(|_| Error::State("VM operation receipt unavailable"))?;
        let receipt = crate::hex(&bytes);
        if self.leases.contains_key(&receipt) {
            return Err(Error::Invalid);
        }
        self.leases.insert(
            receipt.clone(),
            Lease {
                owner,
                lane: rule.lane,
                names,
                root_exclusive: false,
                direct: None,
            },
        );
        Ok(json!({"receipt":receipt}))
    }
}

// Direct native owner operations share exactly the same table as callbacks.
pub(crate) struct LifecycleLease {
    table: Arc<Mutex<Table>>,
    owner: u64,
    receipt: String,
    release_on_drop: bool,
}
impl LifecycleLease {
    #[allow(dead_code)] // consumed by the separately integrated direct owner route
    pub(crate) fn ticket(&self) -> &str {
        &self.receipt
    }
    pub(crate) fn retain(mut self) {
        self.release_on_drop = false;
    }
}
impl Drop for LifecycleLease {
    fn drop(&mut self) {
        if !self.release_on_drop {
            return;
        }
        if let Ok(mut t) = self.table.lock() {
            // Native RAII owns both direct action and stopped reservations.
            if t.leases
                .get(&self.receipt)
                .is_some_and(|l| l.owner == self.owner && l.lane == Lane::Lifecycle)
            {
                t.leases.remove(&self.receipt);
            }
        }
    }
}
impl Table {
    #[allow(dead_code)] // private exact post-commit rebind validation
    pub(crate) fn verify_lifecycle(&self, owner: u64, name: &str, ticket: &str) -> bool {
        self.leases.get(ticket).is_some_and(|l| {
            l.owner == owner
                && l.lane == Lane::Lifecycle
                && l.names.len() == 1
                && l.names.contains(name)
                && l.direct.is_none()
        })
    }
    /// Stopped catalog mutations used to hold the Python Runtime lock across
    /// all VM metadata operations, including SSH port reservation. Retain
    /// that root-wide lifecycle serialization for the direct owner effect.
    /// Independent host/harness activity on other VMs is unaffected.
    pub(crate) fn begin_stopped_lifecycle(
        shared: &Arc<Mutex<Self>>,
        owner: u64,
        name: &str,
    ) -> Result<LifecycleLease> {
        let mut table = shared
            .lock()
            .map_err(|_| Error::State("VM operation gate unavailable"))?;
        if table.leases.values().any(|l| l.lane == Lane::Lifecycle) {
            return Err(Error::Project("Дождитесь завершения операции этой VM"));
        }
        let row = table.execute(
            owner,
            &json!({"action":"acquire","operation":"vm-lifecycle","names":[name]}),
        )?;
        let receipt = row["receipt"].as_str().ok_or(Error::Invalid)?.to_owned();
        table
            .leases
            .get_mut(&receipt)
            .ok_or(Error::Invalid)?
            .root_exclusive = true;
        Ok(LifecycleLease {
            table: shared.clone(),
            owner,
            receipt,
            release_on_drop: true,
        })
    }
    #[allow(dead_code)] // consumed by the separately integrated direct owner route
    pub(crate) fn begin_lifecycle(
        shared: &Arc<Mutex<Self>>,
        owner: u64,
        name: &str,
    ) -> Result<LifecycleLease> {
        let row = shared
            .lock()
            .map_err(|_| Error::State("VM operation gate unavailable"))?
            .execute(
                owner,
                &json!({"action":"acquire","operation":"vm-lifecycle","names":[name]}),
            )?;
        let receipt = row["receipt"].as_str().ok_or(Error::Invalid)?.to_owned();
        Ok(LifecycleLease {
            table: shared.clone(),
            owner,
            receipt,
            release_on_drop: true,
        })
    }
}
impl Table {
    pub(crate) fn begin_http_lifecycle(
        shared: &Arc<Mutex<Self>>,
        owner: u64,
        name: &str,
        action: &str,
    ) -> Result<LifecycleLease> {
        if !matches!(action, "start" | "stop" | "restart") {
            return Err(Error::Project("Unknown preview VM or action"));
        }
        let mut table = shared
            .lock()
            .map_err(|_| Error::State("VM operation gate unavailable"))?;
        let row = table.execute(
            owner,
            &json!({"action":"acquire","operation":"vm-lifecycle","names":[name]}),
        )?;
        let receipt = row["receipt"].as_str().ok_or(Error::Invalid)?.to_owned();
        table.leases.get_mut(&receipt).ok_or(Error::Invalid)?.direct = Some(HttpAction {
            action: action.into(),
            phase: HttpPhase::Reserved,
        });
        Ok(LifecycleLease {
            table: shared.clone(),
            owner,
            receipt,
            release_on_drop: true,
        })
    }
    pub(crate) fn claim_http_lifecycle(&mut self, owner: u64, receipt: &str) -> Result<Value> {
        let l = self
            .leases
            .get_mut(receipt)
            .filter(|l| l.owner == owner && l.lane == Lane::Lifecycle && l.names.len() == 1)
            .ok_or(Error::Invalid)?;
        let name = l.names.first().ok_or(Error::Invalid)?;
        let direct = l
            .direct
            .as_mut()
            .filter(|d| d.phase == HttpPhase::Reserved)
            .ok_or(Error::Invalid)?;
        direct.phase = HttpPhase::Claimed;
        Ok(json!({"ok":true,"name":name,"action":direct.action}))
    }
    pub(crate) fn consume_http_lifecycle(
        &mut self,
        owner: u64,
        name: &str,
        receipt: &str,
    ) -> Result<String> {
        let l = self
            .leases
            .get_mut(receipt)
            .filter(|l| {
                l.owner == owner
                    && l.lane == Lane::Lifecycle
                    && l.names.len() == 1
                    && l.names.contains(name)
            })
            .ok_or(Error::Invalid)?;
        let direct = l
            .direct
            .as_mut()
            .filter(|d| d.phase == HttpPhase::Claimed)
            .ok_or(Error::Invalid)?;
        direct.phase = HttpPhase::Started;
        Ok(direct.action.clone())
    }
    pub(crate) fn http_lifecycle_pending(&self, name: &str) -> bool {
        self.leases
            .values()
            .any(|l| l.direct.is_some() && l.names.contains(name))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn q(action: &str, operation: &str, names: &[&str]) -> Value {
        json!({"action":action,"operation":operation,"names":names})
    }
    #[test]
    fn stopped_lifecycle_serializes_other_vm_metadata_but_not_unrelated_host_work() {
        let t = Arc::new(Mutex::new(Table::default()));
        let a = "lyra-qemu-a";
        let b = "lyra-qemu-b";
        let existing = Table::begin_lifecycle(&t, 7, b).unwrap();
        assert!(Table::begin_stopped_lifecycle(&t, 7, a).is_err());
        drop(existing);
        let stopped = Table::begin_stopped_lifecycle(&t, 7, a).unwrap();
        assert!(Table::begin_lifecycle(&t, 7, b).is_err());
        assert!(t
            .lock()
            .unwrap()
            .execute(7, &json!({"action":"release","receipt":stopped.ticket()}))
            .is_err());
        assert!(t
            .lock()
            .unwrap()
            .execute(7, &q("acquire", "host-shell", &[b]))
            .is_ok());
        assert!(t.lock().unwrap().verify_lifecycle(7, a, stopped.ticket()));
        drop(stopped);
        assert!(Table::begin_lifecycle(&t, 7, a).is_ok());
    }
    #[test]
    fn authenticated_http_action_is_one_shot_and_bound_to_owner_and_vm() {
        let t = Arc::new(Mutex::new(Table::default()));
        let a = "lyra-qemu-a";
        let b = "lyra-qemu-b";
        let lease = Table::begin_http_lifecycle(&t, 7, a, "restart").unwrap();
        let ticket = lease.ticket().to_owned();
        {
            let mut gate = t.lock().unwrap();
            assert!(gate.http_lifecycle_pending(a));
            assert!(!gate.http_lifecycle_pending(b));
            assert!(!gate.verify_lifecycle(7, a, &ticket));
            assert!(gate.consume_http_lifecycle(7, a, &ticket).is_err());
            assert!(gate.claim_http_lifecycle(8, &ticket).is_err());
            assert_eq!(
                gate.claim_http_lifecycle(7, &ticket).unwrap(),
                json!({"ok":true,"name":a,"action":"restart"})
            );
            assert!(gate.claim_http_lifecycle(7, &ticket).is_err());
            assert!(gate
                .execute(7, &json!({"action":"release","receipt":ticket}))
                .is_err());
            assert!(gate.consume_http_lifecycle(7, b, &ticket).is_err());
            assert_eq!(
                gate.consume_http_lifecycle(7, a, &ticket).unwrap(),
                "restart"
            );
            assert!(gate.consume_http_lifecycle(7, a, &ticket).is_err());
            assert!(gate.execute(8, &q("acquire", "host-shell", &[a])).is_err());
        }
        drop(lease);
        assert!(!t.lock().unwrap().http_lifecycle_pending(a));
    }
    #[test]
    fn direct_http_and_root_stopped_leases_share_the_same_exclusion() {
        let t = Arc::new(Mutex::new(Table::default()));
        let a = "lyra-qemu-a";
        let b = "lyra-qemu-b";
        let active = Table::begin_http_lifecycle(&t, 7, a, "start").unwrap();
        assert!(Table::begin_stopped_lifecycle(&t, 7, b).is_err());
        drop(active);
        let stopped = Table::begin_stopped_lifecycle(&t, 7, b).unwrap();
        assert!(Table::begin_http_lifecycle(&t, 7, a, "restart").is_err());
        assert!(t.lock().unwrap().verify_lifecycle(7, b, stopped.ticket()));
        drop(stopped);
        assert!(Table::begin_http_lifecycle(&t, 7, a, "start").is_ok());
    }
    #[test]
    fn native_lifecycle_raii_uses_same_table() {
        let t = Arc::new(Mutex::new(Table::default()));
        let a = "lyra-qemu-a";
        let b = "lyra-qemu-b";
        let lease = Table::begin_lifecycle(&t, 7, a).unwrap();
        let ticket = lease.ticket().to_owned();
        {
            let mut gate = t.lock().unwrap();
            assert!(gate.verify_lifecycle(7, a, &ticket));
            assert!(!gate.verify_lifecycle(8, a, &ticket));
            assert!(!gate.verify_lifecycle(7, b, &ticket));
            assert!(gate
                .execute(8, &q("acquire", "harness-operation", &[a]))
                .is_err());
        }
        drop(lease);
        assert!(!t.lock().unwrap().verify_lifecycle(7, a, &ticket));
        assert!(Table::begin_lifecycle(&t, 8, a).is_ok());
    }
    #[test]
    fn exact_asymmetry_atomic_multi_vm_and_receipt() {
        let mut t = Table::default();
        let a = "lyra-qemu-a";
        let b = "lyra-qemu-b";
        let shell = t.execute(1, &q("acquire", "host-shell", &[a])).unwrap();
        let harness = t
            .execute(2, &q("acquire", "harness-operation", &[a]))
            .unwrap();
        assert_eq!(
            t.execute(3, &q("check", "vm-lifecycle", &[a])).unwrap()["available"],
            false
        );
        for op in [
            "dispatch",
            "apply-changes",
            "worktree",
            "paseo",
            "harness-access",
            "mcp",
            "port",
            "child-action",
        ] {
            assert!(t.execute(3, &q("acquire", op, &[a])).is_err());
        }
        assert!(t.execute(3, &q("acquire", "dispatch", &[a, b])).is_err());
        assert_eq!(
            t.execute(3, &q("check", "vm-lifecycle", &[b])).unwrap()["available"],
            true
        );
        let release = json!({"action":"release","receipt":shell["receipt"]});
        assert!(t.execute(2, &release).is_err());
        assert!(t.held(1));
        t.execute(1, &release).unwrap();
        assert!(t.execute(1, &release).is_err());
        assert_eq!(
            t.execute(1, &q("check", "vm-lifecycle", &[a])).unwrap()["available"],
            false
        );
        t.execute(2, &json!({"action":"release","receipt":harness["receipt"]}))
            .unwrap();
        let both = t.execute(1, &q("acquire", "dispatch", &[a, b])).unwrap();
        for n in [a, b] {
            assert_eq!(
                t.execute(2, &q("check", "vm-lifecycle", &[n])).unwrap()["available"],
                false
            );
        }
        t.execute(1, &json!({"action":"release","receipt":both["receipt"]}))
            .unwrap();
        let same = t
            .execute(1, &q("acquire", "child-action", &[a, a]))
            .unwrap();
        t.execute(1, &json!({"action":"release","receipt":same["receipt"]}))
            .unwrap();
        assert!(!t.held(1));
        let exclusive = t.execute(1, &q("acquire", "vm-lifecycle", &[a])).unwrap();
        for op in ["host-shell", "harness-operation", "worktree"] {
            assert!(t.execute(2, &q("acquire", op, &[a])).is_err());
        }
        t.execute(
            1,
            &json!({"action":"release","receipt":exclusive["receipt"]}),
        )
        .unwrap();
        assert!(t
            .execute(1, &q("acquire", "dispatch", &["../private"]))
            .is_err());
    }
}
