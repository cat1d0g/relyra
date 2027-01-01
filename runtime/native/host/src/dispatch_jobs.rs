//! Receipt state machine for the owner-only dispatcher.
//! The caller must commit every returned mutation before running a Paseo SDK
//! operation. No prompt, report, model credentials or SDK I/O belong here.
use crate::{
    error::{Error, Result},
    strict_json,
};
use lyra_runtime_core::vm_lifecycle::valid_vm_name as vm;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::time::{Duration, Instant};

pub(crate) use crate::dispatch_layout::{MAX_BYTES, PATH};
pub const MAX_JOBS: usize = 128;
const DEFAULT_ACTIVE: usize = 4;
const ACTIVE_CEILING: usize = 16;
const BASE: &[&str] = &[
    "taskId",
    "sourceVm",
    "targetVm",
    "projectKey",
    "sourceAgentId",
    "mode",
    "status",
];
const ROUTE: &[&str] = &["childId", "sourceServerId", "targetServerId"];
const FLAGS: &[&str] = &["notify_attempted", "notified", "result_read"];
const OPTIONAL: &[&str] = &["targetProjectKey", "originTask", "created_at", "updated_at"];
const ACTIVE: &[&str] = &[
    "starting",
    "running",
    "initializing",
    "permission",
    "timeout",
    "unknown",
];
const TERMINAL: &[&str] = &[
    "idle",
    "completed",
    "error",
    "closed",
    "archived",
    "cancelled",
    "failed",
];
const STOP: &[&str] = &["archived", "cancelled", "closed"];

fn invalid() -> Error {
    Error::State(
        "Журнал задач повреждён или недоступен. Делегирование остановлено; исходный файл сохранён.",
    )
}
fn denied() -> Error {
    Error::Project("Нет доступа к задаче")
}
fn check(ok: bool) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(invalid())
    }
}
fn hex(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn id(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}
fn text<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v.get(k).and_then(Value::as_str).ok_or_else(invalid)
}
fn flag(v: &Value, k: &str) -> bool {
    v.get(k).and_then(Value::as_bool) == Some(true)
}
#[cfg(all(test, unix))]
pub(crate) fn known_job_state(s: &str) -> bool {
    ACTIVE.contains(&s) || TERMINAL.contains(&s)
}
fn status(v: &Value) -> &str {
    v["status"].as_str().expect("validated state")
}
fn clock(v: &Value) -> Option<f64> {
    v.as_f64()
        .filter(|n| n.is_finite() && (0.0..=253402300799.0).contains(n))
}
fn validate(task: &str, v: &Value) -> Result<()> {
    let o = v.as_object().ok_or_else(invalid)?;
    check(
        hex(task, 32)
            && BASE.iter().all(|k| o.contains_key(*k))
            && o.keys().all(|k| {
                [BASE, ROUTE, FLAGS, OPTIONAL]
                    .iter()
                    .any(|fields| fields.contains(&k.as_str()))
            }),
    )?;
    check(
        text(v, "taskId")? == task
            && vm(text(v, "sourceVm")?)
            && vm(text(v, "targetVm")?)
            && hex(text(v, "projectKey")?, 16)
            && id(text(v, "sourceAgentId")?)
            && ["read-write", "read-only"].contains(&text(v, "mode")?),
    )?;
    let state = text(v, "status")?;
    check(ACTIVE.contains(&state) || TERMINAL.contains(&state))?;
    if let Some(key) = o.get("targetProjectKey") {
        check(key.as_str().is_some_and(|s| hex(s, 16)))?;
    }
    if let Some(origin) = o.get("originTask") {
        check(origin.as_str().is_some_and(|s| hex(s, 32) && s != task) && ROUTE.iter().all(|k| o.contains_key(*k)))?;
    }
    let route_present = ROUTE.iter().any(|k| o.contains_key(*k));
    if route_present {
        for k in ROUTE {
            check(id(text(v, k)?))?;
        }
        check(
            (v["sourceServerId"] == v["targetServerId"]) == (v["sourceVm"] == v["targetVm"])
                && v["childId"] != v["sourceAgentId"],
        )?;
    }
    for k in FLAGS {
        check(o.get(*k).is_none_or(Value::is_boolean))?;
    }
    check(!flag(v, "notified") || flag(v, "notify_attempted"))?;
    check(!(flag(v, "notify_attempted") || flag(v, "result_read")) || route_present)?;
    for k in ["created_at", "updated_at"] {
        check(o.get(k).is_none_or(|t| clock(t).is_some()))?;
    }
    if let (Some(a), Some(b)) = (clock(&v["created_at"]), clock(&v["updated_at"])) {
        check(b >= a)?;
    }
    Ok(())
}
fn disposable(v: &Value) -> bool {
    TERMINAL.contains(&status(v))
        && (flag(v, "result_read")
            || flag(v, "notified")
            || STOP.contains(&status(v))
            || (status(v) == "failed" && v.get("childId").is_none()))
}
fn stamp(v: &mut Value, now: f64) -> Result<()> {
    check(now.is_finite() && (0.0..=253402300799.0).contains(&now))?;
    // A wall-clock correction must not invalidate acknowledged receipts.
    let now = clock(&v["created_at"])
        .unwrap_or(0.0)
        .max(clock(&v["updated_at"]).unwrap_or(0.0))
        .max(now);
    v["updated_at"] = json!(now);
    Ok(())
}
fn route_matches(row: &Value, route: &Value) -> bool {
    BASE.iter()
        .filter(|k| **k != "status" && **k != "mode")
        .chain(ROUTE.iter())
        .chain(["targetProjectKey", "originTask"].iter())
        .all(|k| row.get(*k) == route.get(*k))
}

/// Non-serializable server-side selection attached to an already authorized
/// owner view. The public fixture request can supply only its exact task ID.
#[cfg(all(test, unix))]
#[derive(Clone, Copy)]
pub(crate) struct RecordedSelection<'a> {
    pub task: &'a str,
    pub source: &'a str,
    pub parent: &'a str,
    pub project: &'a str,
    pub target: &'a str,
    pub checkout: &'a str,
    pub chat_route: Option<(&'a str, &'a str, &'a str)>,
}
#[derive(Clone, Debug, Default)]
pub struct Jobs {
    rows: Map<String, Value>,
}

pub enum Action<'a> {
    Restore,
    Reserve {
        limit: usize,
        job: &'a Value,
        overlap: &'a [String],
        isolate: bool,
    },
    ContinueReserve { prior: &'a Value, next_task: &'a str, overlap: &'a [String], limit: usize },
    Created {
        task: &'a str,
        receipt: &'a Value,
    },
    Failed {
        task: &'a str,
        definitely_not_submitted: bool,
    },
    Observe {
        task: &'a str,
        route: &'a Value,
        state: &'a str,
        explicit_read: bool,
        has_summary: bool,
        monitor: bool,
    },
    NotifyReceipt {
        task: &'a str,
        route: &'a Value,
        outcome: Notification,
    },
}
#[derive(Clone, Copy)]
pub enum Notification {
    Sent,
    Deferred,
    Unconfirmed,
}

impl Jobs {
    fn active_count(&self) -> usize {
        self.rows
            .values()
            .filter(|j| ACTIVE.contains(&status(j)))
            .count()
    }
    fn check_capacity(&self, limit: usize) -> Result<()> {
        if !(1..=ACTIVE_CEILING).contains(&limit) {
            return Err(Error::Invalid);
        }
        let active = self.active_count();
        if active >= limit {
            return Err(Error::DispatchCapacity { active, limit });
        }
        Ok(())
    }
    pub fn decode(raw: Option<&[u8]>) -> Result<Self> {
        let Some(raw) = raw else {
            return Ok(Self::default());
        };
        check(raw.len() <= MAX_BYTES && !raw.starts_with(b"\xef\xbb\xbf"))?;
        // The v1 journal was UTF-8 only; preserve rejection of other encodings.
        let v = strict_json::parse(raw).map_err(|_| invalid())?;
        let o = v.as_object().ok_or_else(invalid)?;
        check(o.len() == 2 && o.get("version").and_then(Value::as_u64) == Some(1))?;
        let rows = o
            .get("jobs")
            .and_then(Value::as_object)
            .ok_or_else(invalid)?
            .clone();
        let jobs = Self { rows };
        jobs.verify()?;
        Ok(jobs)
    }
    fn verify(&self) -> Result<()> {
        check(self.rows.len() <= MAX_JOBS)?;
        for (k, v) in &self.rows {
            validate(k, v)?;
        }
        Ok(())
    }
    pub fn encode(&self) -> Result<Vec<u8>> {
        self.verify()?;
        let mut raw =
            serde_json::to_vec(&json!({"version":1,"jobs":self.rows})).map_err(|_| invalid())?;
        raw.push(b'\n');
        check(raw.len() <= MAX_BYTES && !raw.starts_with(b"\xef\xbb\xbf"))?;
        Ok(raw)
    }
    pub fn overview(&self) -> Vec<Value> {
        self.rows.values().cloned().collect()
    }
    pub fn get(&self, task: &str, source: &str, parent: &str, project: &str) -> Result<Value> {
        let row = self.rows.get(task).ok_or_else(denied)?;
        if row["sourceVm"] != source
            || row["sourceAgentId"] != parent
            || row["projectKey"] != project
        {
            return Err(denied());
        }
        Ok(row.clone())
    }
    pub fn resume_candidates(&self) -> Vec<Value> {
        self.rows
            .values()
            .filter(|v| {
                v.get("childId").is_some()
                    && !flag(v, "notify_attempted")
                    && !flag(v, "result_read")
                    && !STOP.contains(&status(v))
            })
            .cloned()
            .collect()
    }
    fn prune(&mut self, limit: usize) {
        let mut candidates = self
            .rows
            .iter()
            .filter(|(_, r)| disposable(r))
            .map(|(k, r)| {
                (
                    k.clone(),
                    clock(&r["created_at"])
                        .or_else(|| clock(&r["updated_at"]))
                        .unwrap_or(0.0),
                )
            })
            .collect::<Vec<_>>();
        candidates.sort_by(|a, b| a.1.total_cmp(&b.1));
        for (k, _) in candidates
            .into_iter()
            .take(self.rows.len().saturating_sub(limit))
        {
            self.rows.shift_remove(&k);
        }
    }
    /// Build a complete candidate and small result. Caller must publish candidate
    /// via checked CAS before replacing the current in-memory state or using result.
    pub fn transition(&self, action: Action<'_>, now: f64) -> Result<(Self, Value)> {
        let mut next = self.clone();
        let output = next.apply(action, now)?;
        next.encode()?;
        Ok((next, output))
    }
    fn apply(&mut self, action: Action<'_>, now: f64) -> Result<Value> {
        match action {
            Action::Restore => {
                let mut changed = false;
                for row in self.rows.values_mut() {
                    if status(row) == "starting" && row.get("childId").is_none() {
                        row["status"] = json!("unknown");
                        stamp(row, now)?;
                        changed = true;
                    }
                }
                Ok(json!({"changed":changed}))
            }
            Action::Reserve {
                limit,
                job,
                overlap,
                isolate,
            } => {
                let task = text(job, "taskId")?;
                validate(task, job)?;
                check(
                    status(job) == "starting"
                        && job.get("created_at").is_some()
                        && job.as_object().is_some_and(|o| {
                            o.keys().all(|k| {
                                BASE.contains(&k.as_str())
                                    || ["targetProjectKey", "created_at"].contains(&k.as_str())
                            })
                        }),
                )?;
                if self.rows.contains_key(task) {
                    return Err(Error::Project("Task ID already reserved"));
                }
                if self.rows.len() >= MAX_JOBS {
                    self.prune(MAX_JOBS - 1);
                }
                if self.rows.len() >= MAX_JOBS {
                    return Err(Error::Project(
                        "Журнал заполнен активными или неподтверждёнными задачами; проверь Paseo",
                    ));
                }
                self.check_capacity(limit)?;
                let mut active = self.rows.values().filter(|j| ACTIVE.contains(&status(j)));
                let key = job.get("targetProjectKey").unwrap_or(&job["projectKey"]);
                if job["mode"] == "read-write"
                    && isolate
                    && active.any(|j| {
                        let target = j.get("targetProjectKey").unwrap_or(&j["projectKey"]);
                        j["mode"] == "read-write"
                            && (target == key || overlap.iter().any(|k| target == k.as_str()))
                    })
                {
                    return Err(Error::Project(
                        "Этот проект уже изменяется другим исполнителем",
                    ));
                }
                self.rows.insert(task.to_owned(), job.clone());
                Ok(job.clone())
            }
            Action::ContinueReserve { prior, next_task, overlap, limit } => {
                let task = text(prior, "taskId")?;
                let row = self.rows.get(task).ok_or_else(denied)?;
                // Exact CAS: a status read / cancellation while the card was open
                // invalidates this reservation. Never cross an unresolved notification.
                if row != prior || !hex(next_task, 32) || self.rows.contains_key(next_task)
                    || row.get("childId").is_none() || !["idle","completed"].contains(&status(row))
                    || !(flag(row,"result_read") || flag(row,"notified"))
                    || flag(row,"notify_attempted") && !flag(row,"notified") {
                    return Err(Error::Project("Результат задачи не подтверждён или изменился"));
                }
                self.check_capacity(limit)?;
                let target = row.get("targetProjectKey").unwrap_or(&row["projectKey"]);
                if row["mode"]=="read-write" && row.get("targetProjectKey").is_some()
                    && self.rows.values().any(|j| {
                        let key = j.get("targetProjectKey").unwrap_or(&j["projectKey"]);
                        ACTIVE.contains(&status(j)) && j["mode"]=="read-write"
                            && (key==target || overlap.iter().any(|k|key==k.as_str()))
                    }) {
                    return Err(Error::Project("Этот проект уже изменяется другим исполнителем"));
                }
                let mut next = row.clone();
                next["originTask"]=row.get("originTask").cloned().unwrap_or_else(||json!(task));
                next["taskId"]=json!(next_task);
                next["created_at"]=json!(now);
                next["status"]=json!("starting");
                for key in ["updated_at","result_read","notified","notify_attempted"] {
                    next.as_object_mut().ok_or_else(invalid)?.shift_remove(key);
                }
                self.rows.shift_remove(task);
                self.rows.insert(next_task.to_owned(), next.clone());
                Ok(next)
            }
            Action::Created { task, receipt } => {
                let row = self.rows.get_mut(task).ok_or_else(denied)?;
                check(status(row) == "starting" && row.get("childId").is_none())?;
                for k in ROUTE {
                    row[k] = json!(text(receipt, k)?);
                }
                row["status"] = json!(receipt
                    .get("status")
                    .map(|v| v.as_str().ok_or_else(invalid))
                    .transpose()?
                    .unwrap_or("running"));
                stamp(row, now)?;
                Ok(row.clone())
            }
            Action::Failed {
                task,
                definitely_not_submitted,
            } => {
                let row = self.rows.get_mut(task).ok_or_else(denied)?;
                check(status(row) == "starting" && row.get("childId").is_none())?;
                row["status"] = json!(if definitely_not_submitted {
                    "failed"
                } else {
                    "unknown"
                });
                stamp(row, now)?;
                Ok(row.clone())
            }
            Action::Observe {
                task,
                route,
                state,
                explicit_read,
                has_summary,
                monitor,
            } => {
                check(ACTIVE.contains(&state) || TERMINAL.contains(&state))?;
                let row = self.rows.get_mut(task).ok_or_else(denied)?;
                check(route_matches(row, route) && row.get("childId").is_some())?;
                if STOP.contains(&status(row))
                    || (TERMINAL.contains(&status(row)) && ACTIVE.contains(&state))
                {
                    return Ok(json!({"job":row,"stale":true,"notify":false}));
                }
                if status(row) != state || !monitor {
                    row["status"] = json!(state);
                    stamp(row, now)?;
                }
                if explicit_read && TERMINAL.contains(&state) {
                    row["result_read"] = json!(true);
                }
                let notify = monitor
                    && TERMINAL.contains(&state)
                    && !flag(row, "result_read")
                    && !flag(row, "notify_attempted")
                    && (state != "idle" || has_summary);
                if notify {
                    row["notify_attempted"] = json!(true);
                    stamp(row, now)?;
                }
                Ok(json!({"job":row,"stale":false,"notify":notify}))
            }
            Action::NotifyReceipt {
                task,
                route,
                outcome,
            } => {
                // A concurrent explicit retrieval may already have pruned the
                // acknowledged task. Never recreate it on a late SDK receipt.
                let Some(row) = self.rows.get_mut(task) else {
                    return Ok(json!({"missing":true}));
                };
                check(route_matches(row, route) && flag(row, "notify_attempted"))?;
                match outcome {
                    Notification::Sent => row["notified"] = json!(true),
                    Notification::Deferred => {
                        check(TERMINAL.contains(&status(row)) && !flag(row, "notified"))?;
                        row.as_object_mut()
                            .ok_or_else(invalid)?
                            .shift_remove("notify_attempted");
                    }
                    Notification::Unconfirmed => {
                        if !flag(row, "notified") {
                            row["notified"] = json!(false);
                        }
                    }
                }
                stamp(row, now)?;
                Ok(row.clone())
            }
        }
    }
}

/// In-memory monitor timers, deliberately separate from durable receipts.
/// A restart schedules only resume_candidates; no timer can authorize a call.
#[derive(Default)]
pub struct Monitors {
    entries: HashMap<String, (Instant, Instant)>,
    // Private one-poll serials are scheduling receipts, not permissions.
    claimed: HashMap<String, (u64, bool)>,
    sequence: u64,
    notices: HashMap<String, Notice>,
}
struct Notice {
    row: Value,
    token: String,
    consumed: bool,
}

impl Monitors {
    pub fn start(&mut self, task: &str, now: Instant, interval: Duration, ttl: Duration) -> bool {
        if self.entries.contains_key(task) {
            return false;
        }
        self.entries
            .insert(task.to_owned(), (now + interval, now + ttl));
        true
    }
    pub fn due(&mut self, task: &str, now: Instant) -> bool {
        let Some((due, end)) = self.entries.get(task) else {
            return false;
        };
        if now >= *end {
            return false;
        }
        if now < *due || self.claimed.contains_key(task) {
            return false;
        }
        let Some(next) = self.sequence.checked_add(1) else {
            return false;
        };
        self.sequence = next;
        self.claimed.insert(task.to_owned(), (next, false));
        true
    }
    fn serial(&self, task: &str) -> Option<u64> {
        self.claimed
            .get(task)
            .and_then(|(n, used)| (!*used).then_some(*n))
    }
    fn consume_status(&mut self, task: &str, serial: u64) -> Result<()> {
        let (current, used) = self.claimed.get_mut(task).ok_or_else(denied)?;
        check(*current == serial && !*used)?;
        *used = true;
        Ok(())
    }
    pub fn complete_poll(&mut self, task: &str, now: Instant, interval: Duration) {
        self.claimed.remove(task);
        self.notices.remove(task);
        if let Some((due, _)) = self.entries.get_mut(task) {
            *due = now + interval;
        }
    }
    pub fn finish(&mut self, task: &str) {
        self.claimed.remove(task);
        self.notices.remove(task);
        self.entries.remove(task);
    }
    pub fn live_claim(&self, task: &str, now: Instant) -> bool {
        self.claimed.contains_key(task) && self.entries.get(task).is_some_and(|(_, end)| now < *end)
    }
    pub fn reserve_notice(&mut self, task: &str, row: Value, token: String) {
        self.notices.insert(
            task.to_owned(),
            Notice {
                row,
                token,
                consumed: false,
            },
        );
    }
    pub fn consume_notice(
        &mut self,
        task: &str,
        row: &Value,
        route: &Value,
        now: Instant,
    ) -> Option<String> {
        if !self.live_claim(task, now)
            || !route_matches(row, route)
            || !flag(row, "notify_attempted")
            || flag(row, "result_read")
            || flag(row, "notified")
        {
            return None;
        }
        let notice = self.notices.get_mut(task)?;
        // An intervening cancel/read/status update invalidates the reservation.
        // A terminal archive observed by this very poll can still be reported.
        if notice.consumed || &notice.row != row {
            return None;
        }
        notice.consumed = true;
        Some(notice.token.clone())
    }
    pub fn receipt_matches(&self, task: &str, token: &str) -> bool {
        self.claimed.contains_key(task)
            && self
                .notices
                .get(task)
                .is_some_and(|n| n.consumed && n.token == token)
    }
    pub fn retire_notice(&mut self, task: &str) {
        self.notices.remove(task);
    }
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn reserve(i: u32) -> Value {
        json!({"taskId":format!("{i:032x}"),"sourceVm":"lyra-qemu-a","targetVm":"lyra-qemu-b",
               "projectKey":"aabbccddeeff1234","sourceAgentId":"parent","mode":"read-write","status":"starting","created_at":10})
    }
    fn created() -> (Jobs, Value) {
        let job = reserve(1);
        let (j, _) = Jobs::default()
            .transition(
                Action::Reserve {
                    limit: DEFAULT_ACTIVE,
                    job: &job,
                    overlap: &[],
                    isolate: true,
                },
                10.0,
            )
            .unwrap();
        j.transition(Action::Created{task:text(&job,"taskId").unwrap(),receipt:&json!({"childId":"child","sourceServerId":"source","targetServerId":"target","status":"starting"})},11.0).unwrap()
    }
    #[test]
    fn child_followup_rotates_only_consumed_exact_generation() {
        let (jobs,row)=created(); let task=text(&row,"taskId").unwrap();
        let next="abababababababababababababababab";
        let action=|prior| Action::ContinueReserve { prior,next_task:next,overlap:&[],limit:4 };
        assert!(jobs.transition(action(&row),12.0).is_err());
        let (old,out)=jobs.transition(Action::Observe {task,route:&row,state:"idle",explicit_read:true,has_summary:true,monitor:false},13.0).unwrap();
        let consumed=out["job"].clone();
        assert!(old.transition(action(&row),14.0).is_err());
        let (jobs,new)=old.transition(action(&consumed),15.0).unwrap();
        assert_eq!(new["originTask"],task); assert_eq!(new["childId"],row["childId"]);
        assert_eq!(new["status"],"starting"); assert!(new.get("result_read").is_none());
        assert!(!jobs.rows.contains_key(task)); assert!(jobs.rows.contains_key(next));
        assert!(jobs.transition(action(&consumed),16.0).is_err());
        assert_eq!(Jobs::decode(Some(&jobs.encode().unwrap())).unwrap().overview(),jobs.overview());
    }
    #[test]
    fn v1_roundtrip_strict_and_scope_bound() {
        let (j, row) = created();
        let bytes = j.encode().unwrap();
        let recovered = Jobs::decode(Some(&bytes)).unwrap();
        assert_eq!(j.overview(), recovered.overview());
        let task = text(&row, "taskId").unwrap();
        assert!(recovered
            .get(task, "lyra-qemu-b", "parent", "aabbccddeeff1234")
            .is_err());
        assert!(recovered
            .get(task, "lyra-qemu-a", "child", "aabbccddeeff1234")
            .is_err());
        assert!(recovered
            .get(task, "lyra-qemu-a", "parent", "0000000000000000")
            .is_err());
        assert_eq!(
            recovered
                .get(task, "lyra-qemu-a", "parent", "aabbccddeeff1234")
                .unwrap(),
            row
        );
        for raw in [
            b"".as_slice(),
            b"{\"version\":1,\"jobs\":{},\"jobs\":{}}",
            b"{\"version\":1.0,\"jobs\":{}}",
        ] {
            assert!(Jobs::decode(Some(raw)).is_err());
        }
        for (k, v) in [
            ("prompt", json!("private")),
            ("status", json!([])),
            ("notified", json!(true)),
            ("targetServerId", json!("source")),
        ] {
            let mut bad = row.clone();
            bad[k] = v;
            assert!(Jobs::decode(Some(
                &serde_json::to_vec(&json!({"version":1,"jobs":{task:bad}})).unwrap()
            ))
            .is_err());
        }
    }
    #[test]
    fn durable_reserve_and_unknown_not_pruned() {
        let mut j = Jobs::default();
        for n in 1..=4 {
            let job = reserve(n);
            if n > 1 {
                assert!(j
                    .transition(
                        Action::Reserve {
                            limit: DEFAULT_ACTIVE,
                            job: &job,
                            overlap: &[],
                            isolate: true
                        },
                        10.0
                    )
                    .is_err());
            }
            j = j
                .transition(
                    Action::Reserve {
                        limit: DEFAULT_ACTIVE,
                        job: &job,
                        overlap: &[],
                        isolate: false,
                    },
                    10.0,
                )
                .unwrap()
                .0;
        }
        let fifth = reserve(5);
        assert!(j
            .transition(
                Action::Reserve {
                    limit: DEFAULT_ACTIVE,
                    job: &fifth,
                    overlap: &[],
                    isolate: false
                },
                10.0
            )
            .is_err());
        let recovered = Jobs::decode(Some(&j.encode().unwrap()))
            .unwrap()
            .transition(Action::Restore, 12.0)
            .unwrap()
            .0;
        assert!(recovered.overview().iter().all(|v| status(v) == "unknown"));
        assert!(recovered.resume_candidates().is_empty());
        assert!(recovered
            .transition(
                Action::Reserve {
                    limit: DEFAULT_ACTIVE,
                    job: &fifth,
                    overlap: &[],
                    isolate: false
                },
                13.0
            )
            .is_err());
    }
    #[test]
    fn result_or_notification_once_and_explicit_defer() {
        let (j, row) = created();
        let task = text(&row, "taskId").unwrap();
        let poll = |j: &Jobs, explicit_read, monitor| {
            j.transition(
                Action::Observe {
                    task,
                    route: &row,
                    state: "idle",
                    explicit_read,
                    has_summary: true,
                    monitor,
                },
                12.0,
            )
            .unwrap()
        };
        let (claimed, out) = poll(&j, false, true);
        assert_eq!(out["notify"], true);
        assert_eq!(poll(&claimed, false, true).1["notify"], false);
        let restored = Jobs::decode(Some(&claimed.encode().unwrap())).unwrap();
        assert!(restored.resume_candidates().is_empty());
        let deferred = restored
            .transition(
                Action::NotifyReceipt {
                    task,
                    route: &row,
                    outcome: Notification::Deferred,
                },
                13.0,
            )
            .unwrap()
            .0;
        assert_eq!(deferred.resume_candidates().len(), 1);
        assert_eq!(poll(&deferred, false, true).1["notify"], true);
        let (read, _) = poll(&deferred, true, false);
        assert_eq!(poll(&read, false, true).1["notify"], false);
        let sent = claimed
            .transition(
                Action::NotifyReceipt {
                    task,
                    route: &row,
                    outcome: Notification::Sent,
                },
                13.0,
            )
            .unwrap()
            .0;
        assert!(sent
            .transition(
                Action::NotifyReceipt {
                    task,
                    route: &row,
                    outcome: Notification::Deferred
                },
                14.0
            )
            .is_err());
        let lost = claimed
            .transition(
                Action::NotifyReceipt {
                    task,
                    route: &row,
                    outcome: Notification::Unconfirmed,
                },
                13.0,
            )
            .unwrap()
            .0;
        assert!(Jobs::decode(Some(&lost.encode().unwrap()))
            .unwrap()
            .resume_candidates()
            .is_empty());
    }
    #[test]
    fn stale_running_after_archive_does_not_change_receipt() {
        let (j, row) = created();
        let task = text(&row, "taskId").unwrap();
        let (archived, _) = j
            .transition(
                Action::Observe {
                    task,
                    route: &row,
                    state: "archived",
                    explicit_read: false,
                    has_summary: false,
                    monitor: false,
                },
                12.0,
            )
            .unwrap();
        let (next, result) = archived
            .transition(
                Action::Observe {
                    task,
                    route: &row,
                    state: "running",
                    explicit_read: false,
                    has_summary: true,
                    monitor: true,
                },
                14.0,
            )
            .unwrap();
        assert_eq!(result["stale"], true);
        assert_eq!(next.encode().unwrap(), archived.encode().unwrap());
        assert!(next.resume_candidates().is_empty());
    }
    #[test]
    fn pruning_never_disposes_unknown_or_unacknowledged() {
        let mut rows = Map::new();
        for n in 1..=128 {
            let mut row = reserve(n);
            row["status"] = json!("idle");
            row["created_at"] = json!(n);
            row["childId"] = json!("child");
            row["sourceServerId"] = json!("source");
            row["targetServerId"] = json!("target");
            if n == 1 {
                row["status"] = json!("unknown");
            }
            if n == 3 || n == 5 {
                row["result_read"] = json!(true);
            }
            rows.insert(row["taskId"].as_str().unwrap().to_owned(), row);
        }
        let j = Jobs { rows };
        j.verify().unwrap();
        let mut candidate = reserve(129);
        candidate["projectKey"] = json!("0011223344556677");
        let (next, _) = j
            .transition(
                Action::Reserve {
                    limit: DEFAULT_ACTIVE,
                    job: &candidate,
                    overlap: &[],
                    isolate: true,
                },
                12.0,
            )
            .unwrap();
        assert_eq!(next.rows.len(), 128);
        assert!(next.rows.contains_key(&format!("{:032x}", 1)));
        assert!(next.rows.contains_key(&format!("{:032x}", 2)));
        assert!(!next.rows.contains_key(&format!("{:032x}", 3)));
        assert!(next.rows.contains_key(&format!("{:032x}", 5)));
        assert_eq!(j.rows.len(), 128);
    }
    #[test]
    fn immutable_route_and_certified_negative_create() {
        let pending = reserve(1);
        let (j, _) = Jobs::default()
            .transition(
                Action::Reserve {
                    limit: DEFAULT_ACTIVE,
                    job: &pending,
                    overlap: &[],
                    isolate: false,
                },
                10.0,
            )
            .unwrap();
        let task = text(&pending, "taskId").unwrap();
        let (failed, row) = j
            .transition(
                Action::Failed {
                    task,
                    definitely_not_submitted: true,
                },
                11.0,
            )
            .unwrap();
        assert_eq!(status(&row), "failed");
        assert!(disposable(&row));
        let unknown = j
            .transition(
                Action::Failed {
                    task,
                    definitely_not_submitted: false,
                },
                11.0,
            )
            .unwrap()
            .0;
        assert!(!disposable(&unknown.rows[task]));
        assert!(unknown.transition(Action::Created{task,receipt:&json!({"childId":"child","sourceServerId":"source","targetServerId":"target"})},12.0).is_err());
        let (created, route) = created();
        let mut wrong = route.clone();
        wrong["targetServerId"] = json!("different-host");
        assert!(created
            .transition(
                Action::Observe {
                    task,
                    route: &wrong,
                    state: "completed",
                    explicit_read: false,
                    has_summary: true,
                    monitor: true
                },
                12.0
            )
            .is_err());
        assert!(failed.resume_candidates().is_empty());
    }
    #[test]
    fn legacy_decimal_timestamp_binary64_exact() {
        // Generated-only decimal samples: epoch-sized decimal, near-zero,
        // upper bound, regular integer and exponent spellings. Use std's
        // correctly-rounded decimal conversion as the independent oracle.
        let mut literals = (0..2000)
            .map(|i| format!("1798156800.{:07}", i * 4999))
            .collect::<Vec<_>>();
        literals.extend(
            [
                "0",
                "0.0",
                "-0.0",
                "1e-12",
                "253402300799",
                "253402300798.9999",
                "12345.125",
                "1.7981568001234567e9",
            ]
            .into_iter()
            .map(str::to_owned),
        );
        for literal in literals {
            let expected = literal.parse::<f64>().unwrap();
            let val = strict_json::parse(literal.as_bytes()).unwrap();
            assert_eq!(
                val.as_f64().unwrap().to_bits(),
                expected.to_bits(),
                "decimal {literal}"
            );
            let serialized = serde_json::to_string(&val).unwrap();
            assert_eq!(
                serialized.parse::<f64>().unwrap().to_bits(),
                expected.to_bits(),
                "serialization {literal}"
            );
        }
    }

    #[test]
    fn monitor_due_and_deadline() {
        let mut m = Monitors::default();
        let now = Instant::now();
        let sec = Duration::from_secs;
        assert!(m.start("fixture", now, sec(10), sec(30)));
        assert!(!m.start("fixture", now, sec(10), sec(30)));
        assert!(!m.due("fixture", now + sec(9)));
        assert!(m.due("fixture", now + sec(10)));
        assert!(!m.due("fixture", now + sec(10)));
        m.complete_poll("fixture", now + sec(11), sec(10));
        assert!(m.due("fixture", now + sec(21)));
        assert!(!m.due("fixture", now + sec(30)));
        m.finish("fixture");
        assert!(m.is_empty());
    }
}

#[cfg(unix)]
mod owner {
    use super::*;
    use crate::state::{DispatchSnapshot, StateRoot};
    use std::time::{SystemTime, UNIX_EPOCH};

    #[derive(Default)]
    pub(crate) struct Controller {
        snapshot: Option<DispatchSnapshot>,
        jobs: Jobs,
        monitoring: Monitors,
        blocked: bool,
    }

    fn fields(v: &Value, required: &[&str]) -> Result<()> {
        check(v.as_object().is_some_and(|o| {
            o.len() == required.len() && required.iter().all(|k| o.contains_key(*k))
        }))
    }
    const POLICY_PATH: &str = "dispatch-concurrency.json";
    fn policy_value(v: &Value) -> Result<usize> {
        v.as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .filter(|n| (1..=ACTIVE_CEILING).contains(n))
            .ok_or(Error::Invalid)
    }
    fn load_limit(root: &StateRoot) -> Result<usize> {
        let Some(raw) = root.read(POLICY_PATH)? else {
            return Ok(DEFAULT_ACTIVE);
        };
        let bad = || Error::State("Недопустимый локальный лимит Dispatch");
        let value = strict_json::parse(&raw).map_err(|_| bad())?;
        fields(&value, &["maxActive"]).map_err(|_| bad())?;
        policy_value(&value["maxActive"]).map_err(|_| bad())
    }

    fn bool_field(v: &Value, k: &str) -> Result<bool> {
        v.get(k).and_then(Value::as_bool).ok_or(Error::Invalid)
    }
    /// Metadata-only result of the fixed, scoped explicit SDK read. Raw
    /// command output, summaries and histories are not part of this protocol.
    /// The host revalidates current mounts/bridge under its owner lock; this
    /// worker separately fences the actual current row and performs its CAS.
    fn status_route(jobs: &Jobs, task: &str, route: &Value) -> Result<Value> {
        validate(task, route)?;
        let current = jobs.get(
            task,
            text(route, "sourceVm")?,
            text(route, "sourceAgentId")?,
            text(route, "projectKey")?,
        )?;
        check(
            route_matches(&current, route)
                && current["mode"] == route["mode"]
                && current.get("created_at") == route.get("created_at"),
        )?;
        Ok(current)
    }
    fn poll_serial(req: &Value) -> Result<u64> {
        req.get("poll")
            .and_then(Value::as_u64)
            .filter(|n| *n > 0)
            .ok_or_else(invalid)
    }
    fn checked_status<'a>(
        jobs: &Jobs,
        req: &'a Value,
        monitor: Option<bool>,
    ) -> Result<Action<'a>> {
        if monitor.is_some() {
            fields(req, &["kind", "task", "route", "receipt", "poll"])?;
        } else {
            fields(req, &["kind", "task", "route", "receipt"])?;
        }
        let task = text(req, "task")?;
        let route = &req["route"];
        let current = status_route(jobs, task, route)?;
        let r = &req["receipt"];
        fields(
            r,
            &[
                "ok",
                "sourceServerId",
                "targetServerId",
                "childId",
                "status",
                "hasSummary",
            ],
        )?;
        check(bool_field(r, "ok")?)?;
        for key in ["sourceServerId", "targetServerId", "childId"] {
            check(text(r, key)? == text(&current, key)?)?;
        }
        let state = text(r, "status")?;
        let has_summary = bool_field(r, "hasSummary")?;
        check(
            (ACTIVE.contains(&state) || TERMINAL.contains(&state))
                && (state == "idle") == has_summary,
        )?;
        Ok(Action::Observe {
            task,
            route,
            state,
            explicit_read: monitor.is_none(),
            has_summary,
            monitor: monitor.unwrap_or(false),
        })
    }

    fn duration(v: &Value, k: &str, max: u64) -> Result<Duration> {
        let ms = v
            .get(k)
            .and_then(Value::as_u64)
            .filter(|n| (1..=max).contains(n))
            .ok_or(Error::Invalid)?;
        Ok(Duration::from_millis(ms))
    }
    fn now() -> Result<f64> {
        Ok(SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| invalid())?
            .as_secs_f64())
    }

    impl Controller {
        /// No cold initialization, Restore, journal publication, monitor or
        /// result-read transition. Keep the existing writer's identity fence.
        #[cfg(test)]
        pub(crate) fn recorded_status(
            &self,
            root: &StateRoot,
            selected: &super::RecordedSelection<'_>,
        ) -> Result<&'static str> {
            let row = self.prepared_live_row(root, selected)?;
            // Return only an existing bounded status word, never a cloned
            // routing record, history, flags, timestamps or a synthesized report.
            ACTIVE
                .iter()
                .chain(TERMINAL)
                .copied()
                .find(|&s| s == status(&row))
                .ok_or_else(invalid)
        }

        #[cfg(test)]
        pub(crate) fn prepared_live_row(
            &self,
            root: &StateRoot,
            selected: &super::RecordedSelection<'_>,
        ) -> Result<Value> {
            if self.blocked {
                return Err(invalid());
            }
            let saved = self.snapshot.as_ref().ok_or_else(denied)?;
            let held = root.existing_dispatch_reader().map_err(|_| denied())?;
            if *saved != held.snapshot().map_err(|_| denied())? {
                return Err(denied());
            }
            self.match_selected_row(selected)
        }
        #[cfg(test)]
        fn match_selected_row(&self, selected: &super::RecordedSelection<'_>) -> Result<Value> {
            let row = self.jobs.get(
                selected.task,
                selected.source,
                selected.parent,
                selected.project,
            )?;
            if row["targetVm"] != selected.target
                || row.get("targetProjectKey").unwrap_or(&row["projectKey"]) != selected.checkout
            {
                return Err(denied());
            }
            match (&selected.chat_route, row.get("childId")) {
                (Some((source_server, target_server, child)), Some(found))
                    if row["sourceServerId"] == *source_server
                        && row["targetServerId"] == *target_server
                        && found.as_str() == Some(*child) => {}
                (None, None) => {}
                _ => return Err(denied()),
            }
            Ok(row)
        }
        // Only a completed, scope-confirmed, explicit status read. No report
        // text enters this journal and no notification reservation is possible.
        #[cfg(test)]
        pub(crate) fn apply_live_read(
            &mut self,
            root: &StateRoot,
            selected: &super::RecordedSelection<'_>,
            prepared: &Value,
            state: &str,
            has_final_summary: bool,
        ) -> Result<(String, bool)> {
            if self.blocked {
                return Err(invalid());
            }
            let saved = self.snapshot.as_ref().ok_or_else(denied)?;
            let held = root.existing_dispatch_writer().map_err(|_| denied())?;
            if *saved != held.snapshot().map_err(|_| denied())? {
                return Err(denied());
            }
            let current = self.match_selected_row(selected)?;
            if !route_matches(&current, prepared)
                || current["mode"] != prepared["mode"]
                || current["created_at"] != prepared["created_at"]
            {
                return Err(denied());
            }
            let (next, out) = self.jobs.transition(
                Action::Observe {
                    task: selected.task,
                    route: prepared,
                    state,
                    explicit_read: true,
                    has_summary: has_final_summary,
                    monitor: false,
                },
                now()?,
            )?;
            let next_raw = next.encode()?;
            if next_raw != self.jobs.encode()? {
                self.snapshot = Some(
                    held.publish(saved, &next_raw)
                        .inspect_err(|_| self.blocked = true)?,
                );
            }
            self.jobs = next;
            debug_assert_eq!(out["notify"], false);
            Ok((
                text(&out["job"], "status")?.to_owned(),
                out["stale"] == true,
            ))
        }
        #[cfg(test)]
        pub fn execute(&mut self, root: &StateRoot, body: &[u8]) -> Result<Value> {
            self.execute_scoped(root,body,None)
        }
        pub(crate) fn execute_scoped(&mut self, root: &StateRoot, body: &[u8], scope: Option<(&crate::projects::controller::Session,&std::path::Path)>) -> Result<Value> {
            if self.blocked {
                return Err(invalid());
            }
            if body.len() > MAX_BYTES {
                return Err(Error::Invalid);
            }
            let request = strict_json::parse(body).map_err(|_| Error::Invalid)?;
            if matches!(
                request["kind"].as_str(),
                Some("checked-status-read" | "checked-monitor-status" | "monitor-check-status")
            ) && self.snapshot.is_none()
            {
                // A receipt alone must not initialize a cold journal.
                return Err(denied());
            }
            let lock = root.dispatch_lock().inspect_err(|_| self.blocked = true)?;
            let current = lock.snapshot().inspect_err(|_| self.blocked = true)?;
            let now = now()?;
            if self.snapshot.is_none() {
                let jobs =
                    Jobs::decode(current.raw.as_deref()).inspect_err(|_| self.blocked = true)?;
                let (next, out) = jobs
                    .transition(Action::Restore, now)
                    .inspect_err(|_| self.blocked = true)?;
                self.snapshot = Some(if out["changed"] == true {
                    lock.publish(&current, &next.encode()?)
                        .inspect_err(|_| self.blocked = true)?
                } else {
                    current
                });
                self.jobs = next;
            } else if self.snapshot.as_ref() != Some(&current) {
                self.blocked = true;
                return Err(invalid());
            }
            // All RPC bodies are typed, fixed fields. Guest strings cannot
            // select files, SDK operations, prompt contents or arbitrary maps.
            let task = || text(&request, "task");
            let route = || request.get("route").ok_or(Error::Invalid);
            let action = match text(&request, "kind")? {
                op @ ("scheduler" | "set-scheduler") => {
                    let limit = if op == "set-scheduler" {
                        fields(&request, &["kind", "maxActive"])?;
                        let limit = policy_value(&request["maxActive"])?;
                        root.write(
                            POLICY_PATH,
                            &serde_json::to_vec(&json!({"maxActive":limit}))
                                .map_err(|_| Error::Invalid)?,
                        )?;
                        limit
                    } else {
                        fields(&request, &["kind"])?;
                        load_limit(root)?
                    };
                    return Ok(
                        json!({"maxActive":limit,"activeTasks":self.jobs.active_count(),"ceiling":ACTIVE_CEILING}),
                    );
                }
                "overview" => {
                    fields(&request, &["kind"])?;
                    return Ok(
                        json!({"jobs":self.jobs.overview(),"monitoring":self.monitoring.len()}),
                    );
                }
                "get" => {
                    fields(&request, &["kind", "task", "source", "parent", "project"])?;
                    return self.jobs.get(
                        task()?,
                        text(&request, "source")?,
                        text(&request, "parent")?,
                        text(&request, "project")?,
                    );
                }
                "resume" => {
                    fields(&request, &["kind"])?;
                    return Ok(json!(self.jobs.resume_candidates()));
                }
                "monitor-start" => {
                    fields(&request, &["kind", "task", "intervalMs", "deadlineMs"])?;
                    let task = task()?;
                    let allowed = self
                        .jobs
                        .resume_candidates()
                        .iter()
                        .any(|row| row["taskId"] == task);
                    let started = allowed
                        && self.monitoring.start(
                            task,
                            Instant::now(),
                            duration(&request, "intervalMs", 60000)?,
                            duration(&request, "deadlineMs", 1800000)?,
                        );
                    return Ok(json!({"started":started}));
                }
                "monitor-due" => {
                    fields(&request, &["kind", "task"])?;
                    let task = task()?;
                    let instant = Instant::now();
                    let expired = self
                        .monitoring
                        .entries
                        .get(task)
                        .is_none_or(|(_, end)| instant >= *end);
                    let row = self.jobs.rows.get(task);
                    let done = expired
                        || row.is_none_or(|v| {
                            flag(v, "result_read")
                                || flag(v, "notify_attempted")
                                || STOP.contains(&status(v))
                        });
                    let due = !done && self.monitoring.due(task, instant);
                    return Ok(json!({"done":done,"due":due,"job":row.cloned(),
                        "poll":if due { self.monitoring.serial(task) } else {None}}));
                }
                "monitor-check-status" => {
                    fields(&request, &["kind", "task", "route", "poll"])?;
                    let task = task()?;
                    status_route(&self.jobs, task, &request["route"])?;
                    check(
                        self.monitoring.serial(task) == Some(poll_serial(&request)?)
                            && self.monitoring.live_claim(task, Instant::now()),
                    )?;
                    return Ok(json!({"ok":true}));
                }
                "monitor-complete" => {
                    fields(&request, &["kind", "task", "intervalMs"])?;
                    self.monitoring.complete_poll(
                        task()?,
                        Instant::now(),
                        duration(&request, "intervalMs", 60000)?,
                    );
                    return Ok(json!({}));
                }
                "monitor-finish" => {
                    fields(&request, &["kind", "task"])?;
                    self.monitoring.finish(task()?);
                    return Ok(json!({}));
                }
                "notify-permitted" => {
                    fields(&request, &["kind", "task", "route"])?;
                    let task = task()?;
                    let route = route()?;
                    let row = self.jobs.rows.get(task);
                    let permit = row.and_then(|v| {
                        self.monitoring
                            .consume_notice(task, v, route, Instant::now())
                    });
                    return Ok(json!({"allowed":permit.is_some(),"permit":permit}));
                }
                "reserve" => {
                    fields(&request, &["kind", "job", "overlap", "isolate"])?;
                    let overlap = if request["overlap"].is_null() && scope.is_some() {vec![]} else {request["overlap"]
                        .as_array()
                        .ok_or(Error::Invalid)?
                        .iter()
                        .map(|v| {
                            v.as_str()
                                .filter(|s| hex(s, 16))
                                .map(str::to_owned)
                                .ok_or(Error::Invalid)
                        })
                        .collect::<Result<Vec<_>>>()?};
                    let overlap = match scope {
                        Some((session,home)) => session.reservation_overlap(root,home,&request["job"])?,
                        None => overlap,
                    };
                    let (next, out) = self.jobs.transition(
                        Action::Reserve {
                            limit: load_limit(root)?,
                            job: &request["job"],
                            overlap: &overlap,
                            isolate: bool_field(&request, "isolate")?,
                        },
                        now,
                    )?;
                    let raw = next.encode()?;
                    self.snapshot = Some(
                        lock.publish(self.snapshot.as_ref().ok_or_else(invalid)?, &raw)
                            .inspect_err(|_| self.blocked = true)?,
                    );
                    self.jobs = next;
                    return Ok(out);
                }
                "continue-reserve" => {
                    fields(&request, &["kind","prior","nextTask","overlap"])?;
                    let overlap=if request["overlap"].is_null() && scope.is_some(){vec![]}else{request["overlap"].as_array().ok_or(Error::Invalid)?.iter()
                        .map(|k|k.as_str().filter(|s|hex(s,16)).map(str::to_owned).ok_or(Error::Invalid))
                        .collect::<Result<Vec<_>>>()?};
                    let overlap=match scope {
                        Some((session,home))=>session.reservation_overlap(root,home,&request["prior"])?,
                        None=>overlap,
                    };
                    let (next,out)=self.jobs.transition(Action::ContinueReserve{
                        prior:&request["prior"],next_task:text(&request,"nextTask")?,overlap:&overlap,
                        limit:load_limit(root)?,
                    },now)?;
                    self.snapshot=Some(lock.publish(self.snapshot.as_ref().ok_or_else(invalid)?,&next.encode()?)
                        .inspect_err(|_|self.blocked=true)?);
                    self.jobs=next;
                    return Ok(out);
                }
                "created" => {
                    fields(&request, &["kind", "task", "receipt"])?;
                    fields(
                        &request["receipt"],
                        &["childId", "sourceServerId", "targetServerId", "status"],
                    )?;
                    Action::Created {
                        task: task()?,
                        receipt: &request["receipt"],
                    }
                }
                "failed" => {
                    fields(&request, &["kind", "task", "notSubmitted"])?;
                    Action::Failed {
                        task: task()?,
                        definitely_not_submitted: bool_field(&request, "notSubmitted")?,
                    }
                }
                "reconcile-archived" => {
                    fields(&request, &["kind", "task", "prior"])?;
                    let prior = &request["prior"];
                    let Some(current) = self.jobs.rows.get(task()?) else { return Ok(json!(false)); };
                    if current != prior || !ACTIVE.contains(&status(current)) || current.get("childId").is_none() {
                        return Ok(json!(false));
                    }
                    Action::Observe { task:task()?, route:prior, state:"archived", explicit_read:false, has_summary:false, monitor:false }
                }
                "checked-status-read" => checked_status(&self.jobs, &request, None)?,
                "checked-monitor-status" => {
                    let task = task()?;
                    let serial = poll_serial(&request)?;
                    check(self.monitoring.serial(task) == Some(serial))?;
                    // An overdue existing observation may still record authorized
                    // status, but never reserves a notification (old behavior).
                    let live = self.monitoring.live_claim(task, Instant::now());
                    let action = checked_status(&self.jobs, &request, Some(live))?;
                    self.monitoring.consume_status(task, serial)?;
                    action
                }
                "observe" => {
                    fields(
                        &request,
                        &[
                            "kind",
                            "task",
                            "route",
                            "state",
                            "explicitRead",
                            "hasSummary",
                            "monitor",
                        ],
                    )?;
                    let explicit_read = bool_field(&request, "explicitRead")?;
                    let monitor = bool_field(&request, "monitor")?;
                    if explicit_read || monitor {
                        return Err(Error::Invalid);
                    }
                    Action::Observe {
                        task: task()?,
                        route: route()?,
                        state: text(&request, "state")?,
                        explicit_read,
                        has_summary: bool_field(&request, "hasSummary")?,
                        monitor: false,
                    }
                }
                "notify-receipt" => {
                    fields(&request, &["kind", "task", "route", "outcome", "permit"])?;
                    if !self
                        .monitoring
                        .receipt_matches(task()?, text(&request, "permit")?)
                    {
                        return Err(Error::Invalid);
                    }
                    let outcome = match text(&request, "outcome")? {
                        "sent" => Notification::Sent,
                        "deferred" => Notification::Deferred,
                        "unconfirmed" => Notification::Unconfirmed,
                        _ => return Err(Error::Invalid),
                    };
                    Action::NotifyReceipt {
                        task: task()?,
                        route: route()?,
                        outcome,
                    }
                }
                _ => return Err(Error::Invalid),
            };
            let (next, out) = self.jobs.transition(action, now)?;
            let raw = next.encode()?;
            if raw != self.jobs.encode()? {
                self.snapshot = Some(
                    lock.publish(self.snapshot.as_ref().ok_or_else(invalid)?, &raw)
                        .inspect_err(|_| self.blocked = true)?,
                );
            }
            self.jobs = next;
            if text(&request, "kind")? == "checked-monitor-status" && out["notify"] == true {
                let mut bytes = [0u8; 16];
                getrandom::getrandom(&mut bytes).map_err(|_| invalid())?;
                self.monitoring
                    .reserve_notice(task()?, out["job"].clone(), crate::hex(&bytes));
            }
            if text(&request, "kind")? == "notify-receipt" {
                self.monitoring.retire_notice(task()?);
            }
            Ok(out)
        }
    }
}

#[cfg(unix)]
pub(crate) use owner::Controller;
