//! Test-only owner read of an explicitly selected task. There is deliberately
//! no public route, journal initialization, SDK query or job-state transition.
use super::{LocalGate, OwnerPermit};
use crate::{
    dispatch_jobs::{Controller, RecordedSelection},
    state::StateRoot,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    fs,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::PathBuf,
    sync::{Arc, Mutex},
};

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Denied;
type Read<T> = Result<T, Denied>;
#[derive(Deserialize)]
enum Op {
    #[serde(rename = "recorded-task-status")]
    Read,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    op: Op,
    #[serde(rename = "taskId")]
    task_id: String,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Access {
    ReadOnly,
    ReadWrite,
    Disabled,
}
// These two records model the owner's active, independently authorized source
// project and target checkout. Neither record is supplied in the request.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Mount {
    pub(crate) vm: String,
    pub(crate) key: String,
    pub(crate) generation: u64,
    pub(crate) revision: u64,
    pub(crate) access: Access,
    pub(crate) path: PathBuf,
}
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Stamp {
    mount: Mount,
    pub(crate) identity: (u64, u64),
}
impl Mount {
    pub(crate) fn stamp(&self, vm: &str, key: &str) -> Read<Stamp> {
        if self.vm != vm
            || self.key != key
            || self.generation == 0
            || self.revision == 0
            || self.access == Access::Disabled
            || !self.path.is_absolute()
        {
            return Err(Denied);
        }
        if fs::canonicalize(&self.path).map_err(|_| Denied)? != self.path {
            return Err(Denied);
        }
        let pinned = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&self.path)
            .map_err(|_| Denied)?;
        let held = pinned.metadata().map_err(|_| Denied)?;
        let named = fs::symlink_metadata(&self.path).map_err(|_| Denied)?;
        if !held.is_dir()
            || !named.is_dir()
            || (held.dev(), held.ino()) != (named.dev(), named.ino())
        {
            return Err(Denied);
        }
        Ok(Stamp {
            mount: self.clone(),
            identity: (held.dev(), held.ino()),
        })
    }
}
struct OwnerMounts(Mutex<[Mount; 2]>);
fn stamps(m: &[Mount; 2], sel: &RecordedSelection<'_>) -> Read<[Stamp; 2]> {
    Ok([
        m[0].stamp(sel.source, sel.project)?,
        m[1].stamp(sel.target, sel.checkout)?,
    ])
}
struct BoundView<'a> {
    gate: LocalGate,
    mounts: Arc<OwnerMounts>,
    selected: RecordedSelection<'a>,
    approved: [Stamp; 2],
}
impl<'a> BoundView<'a> {
    // Owner selection is already determined by a trusted caller with a real
    // OwnerPermit, not distributed as a serializable guest/desktop capability.
    fn admit(
        gate: &LocalGate,
        permit: &OwnerPermit,
        mounts: &Arc<OwnerMounts>,
        selected: RecordedSelection<'a>,
    ) -> Read<Self> {
        if !Arc::ptr_eq(&gate.0, &permit.gate) {
            return Err(Denied);
        }
        let held = mounts.0.lock().map_err(|_| Denied)?;
        Ok(Self {
            gate: gate.clone(),
            mounts: Arc::clone(mounts),
            selected,
            approved: stamps(&held, &selected)?,
        })
    }
    fn get(
        &self,
        permit: Option<OwnerPermit>,
        jobs: &Controller,
        root: &StateRoot,
        raw: &[u8],
    ) -> Read<Value> {
        let permit = permit.ok_or(Denied)?;
        if !Arc::ptr_eq(&self.gate.0, &permit.gate) || raw.len() > 384 {
            return Err(Denied);
        }
        let Request {
            op: Op::Read,
            task_id,
        } = serde_json::from_slice(raw).map_err(|_| Denied)?;
        if task_id.len() != 32
            || !task_id
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            || task_id != self.selected.task
        {
            return Err(Denied);
        }
        // Serialize owner policy changes with the bounded local read. No SDK,
        // external process, poll/restore or action takes place under this lock.
        let current = self.mounts.0.lock().map_err(|_| Denied)?;
        if stamps(&current, &self.selected)? != self.approved {
            return Err(Denied);
        }
        let status = jobs
            .recorded_status(root, &self.selected)
            .map_err(|_| Denied)?;
        if stamps(&current, &self.selected)? != self.approved {
            return Err(Denied);
        }
        Ok(json!({"taskId":task_id,"recordedStatus":status}))
    }
}
#[cfg(test)]
#[path = "recorded_task_tests.rs"]
mod tests;

// Test-only co-location. The caller cannot supply a ledger, VM, route or
// permission through HTTP. The native HTTP fixture constructs the selection
// once, using a local OwnerPermit and a private, already-known task.
pub(crate) struct FixtureEndpoint {
    view: BoundView<'static>,
    jobs: Controller,
}
impl FixtureEndpoint {
    pub(crate) fn read(&self, permit: OwnerPermit, root: &StateRoot, raw: &[u8]) -> Option<Value> {
        self.view.get(Some(permit), &self.jobs, root, raw).ok()
    }
}
