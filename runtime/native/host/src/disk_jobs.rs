//! Transitional disk transaction owner. The inherited state worker reserves
//! a named stopped VM; the background thread only performs the fixed disk
//! effect on pinned descriptors. Only the state worker publishes metadata.
use crate::{
    disk_provision::{self, Geometry},
    error::{Error, Result},
    qmp_registry::Registry,
    state::{StateRoot, MAX_STATE},
    vm_registry::valid_vm_name,
};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    thread::{self, JoinHandle},
};

type Reply = (Value, Vec<u8>);
const BUSY: Error = Error::Project("VM disk operation in progress");
const FAILED: Error = Error::State("Не удалось подтвердить операцию с диском VM");
struct Job {
    owner: u64,
    name: String,
    ticket: u64,
    identity: (u64, u64),
    previous: Option<Vec<u8>>,
    next: Vec<u8>,
    gib: u32,
    effect: JoinHandle<Result<Geometry>>,
}
#[derive(Default)]
pub(crate) struct DiskJobs {
    active: HashMap<PathBuf, Job>,
    next: u64,
}
impl DiskJobs {
    pub(crate) fn pending(&self) -> bool {
        !self.active.is_empty()
    }
    pub(crate) fn owned(&self, owner: u64) -> bool {
        self.active.values().any(|j| j.owner == owner)
    }
    pub(crate) fn reserved(&self, state: &StateRoot, name: &str) -> bool {
        self.active
            .get(state.path())
            .is_some_and(|j| j.name == name)
    }
    fn admit(&mut self, state: &StateRoot, qmp: &Registry, name: &str, gib: u32) -> Result<u64> {
        if !valid_vm_name(name) || !lyra_runtime_core::vm_lifecycle::valid_disk_size(u64::from(gib))
        {
            return Err(Error::Invalid);
        }
        if self.active.len() >= 8 || self.active.contains_key(state.path()) {
            return Err(BUSY);
        }
        qmp.admit_stopped_disk_mutation(state, name)?;
        self.next = self.next.checked_add(1).ok_or(Error::Invalid)?;
        Ok(self.next)
    }
    fn identity(file: &std::fs::File) -> Result<(u64, u64)> {
        let md = file.metadata()?;
        Ok((md.dev(), md.ino()))
    }
    fn pending_reply(ticket: u64) -> Reply {
        (json!({"ok":true,"pending":true,"ticket":ticket}), vec![])
    }
    fn final_error(ticket: u64, message: &'static str) -> Reply {
        (
            json!({"ok":true,"pending":false,"ticket":ticket,"error":message}),
            vec![],
        )
    }
    fn record(&mut self, root: &Path, job: Job) -> Reply {
        let ticket = job.ticket;
        assert!(self.active.insert(root.to_owned(), job).is_none());
        Self::pending_reply(ticket)
    }
    pub(crate) fn prepare(
        &mut self,
        state: &StateRoot,
        qmp: &Registry,
        owner: u64,
        name: &str,
        gib: u32,
    ) -> Result<Reply> {
        let ticket = self.admit(state, qmp, name, gib)?;
        let target = lyra_runtime_core::HostTarget::current().map_err(Error::Project)?;
        let mut next = serde_json::to_vec_pretty(&disk_provision::manifest(&target, gib)?)
            .map_err(|_| Error::Invalid)?;
        next.push(b'\n');
        let cache = state.owner_vm_cache()?;
        let dir = state.owner_vm_create_dir(name)?;
        let identity = Self::identity(&dir)?;
        if state.owner_vm_identity(name)? != identity {
            return Err(Error::State("VM directory changed during creation"));
        }
        let effect = match thread::Builder::new()
            .name("owner-disk-prepare".into())
            .spawn(move || disk_provision::prepare(&cache, &dir, gib))
        {
            Ok(j) => j,
            Err(e) => {
                let _ = state.owner_vm_remove(name, identity);
                return Err(e.into());
            }
        };
        Ok(self.record(
            state.path(),
            Job {
                owner,
                name: name.to_owned(),
                ticket,
                identity,
                previous: None,
                next,
                gib,
                effect,
            },
        ))
    }
    /// Legacy JSON is decoded/re-encoded by the existing Python adapter (BOM,
    /// number semantics, unknown fields). Raw previous bytes remain the CAS;
    /// new bytes must satisfy the exact native manifest publication checks.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn grow(
        &mut self,
        state: &StateRoot,
        qmp: &Registry,
        owner: u64,
        name: &str,
        gib: u32,
        old_gib: u32,
        previous: &[u8],
        next: &[u8],
    ) -> Result<Reply> {
        let ticket = self.admit(state, qmp, name, gib)?;
        if previous.is_empty()
            || previous.len() > MAX_STATE
            || next.len() > MAX_STATE
            || next.is_empty()
        {
            return Err(Error::Invalid);
        }
        let path = format!("vms/{name}/image.json");
        if state.read(&path)?.as_deref() != Some(previous) {
            return Err(Error::State("Метаданные диска изменились"));
        }
        let dir = state.owner_vm_dir(name)?;
        let geometry = disk_provision::geometry(&dir)?;
        if old_gib != geometry.gib {
            return Err(Error::State(
                "Метаданные диска не совпадают с фактическим размером",
            ));
        }
        if gib <= geometry.gib {
            return Err(Error::Project("Новый размер должен быть больше текущего"));
        }
        let updated = crate::strict_json::parse(next).map_err(|_| Error::Invalid)?;
        if updated["verified_sha256"].as_str() != Some(disk_provision::release()?.1)
            || updated["disk_gib"].as_u64() != Some(u64::from(gib))
        {
            return Err(Error::Invalid);
        }
        let identity = geometry.dir;
        if state.owner_vm_identity(name)? != identity {
            return Err(Error::State("VM directory changed before disk operation"));
        }
        let effect = thread::Builder::new()
            .name("owner-disk-grow".into())
            .spawn(move || disk_provision::grow(&dir, &geometry, gib))?;
        Ok(self.record(
            state.path(),
            Job {
                owner,
                name: name.to_owned(),
                ticket,
                identity,
                previous: Some(previous.to_vec()),
                next: next.to_vec(),
                gib,
                effect,
            },
        ))
    }
    pub(crate) fn poll(
        &mut self,
        state: &StateRoot,
        qmp: &Registry,
        owner: u64,
        name: &str,
        ticket: u64,
    ) -> Result<Reply> {
        let job = self
            .active
            .get(state.path())
            .ok_or(Error::Project("Unknown disk operation"))?;
        if job.ticket != ticket || job.owner != owner || job.name != name {
            return Err(Error::Project("Unknown disk operation"));
        }
        // Revalidate the exact root/session before consuming even a completed
        // receipt. If ownership is lost leave the material untouched.
        qmp.admit_stopped_disk_mutation(state, name)?;
        if !job.effect.is_finished() {
            return Ok(Self::pending_reply(ticket));
        }
        let job = self.active.remove(state.path()).unwrap();
        let geometry = match job.effect.join() {
            Ok(Ok(g)) => g,
            Ok(Err(_)) => {
                if job.previous.is_none() {
                    let _ = state.owner_vm_remove(name, job.identity);
                }
                return Ok(Self::final_error(ticket, FAILED.message()));
            }
            // A panic does not prove which effect completed: preserve disk.
            Err(_) => return Err(Error::State("Disk operation outcome uncertain")),
        };
        if geometry.dir != job.identity
            || geometry.gib != job.gib
            || state.owner_vm_identity(name)? != job.identity
        {
            return Err(Error::State("VM disk changed before metadata publication"));
        }
        let result = state.disk_commit(name, &geometry, job.previous.as_deref(), &job.next);
        if result.is_err() {
            if job.previous.is_none() {
                // Publication was attempted; retain the directory on any
                // error so an owner can inspect uncertain durable state.
                return Ok(Self::final_error(
                    ticket,
                    "Disk prepared but metadata publication uncertain",
                ));
            }
            return Ok(Self::final_error(
                ticket,
                "Диск увеличен, но не удалось обновить image.json",
            ));
        }
        Ok((
            json!({"ok":true,"pending":false,"ticket":ticket,"identity":job.identity}),
            vec![],
        ))
    }
}
