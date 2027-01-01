//! Clean native owner management. The same RuntimeOwner and StateRoot own
//! project admission and stopped VM share effects; this module exposes only
//! typed owner operations. Neither historical controller codecs nor guest
//! paths, agent capabilities, or external execution are part of this view.
use super::{
    runtime_owner::RuntimeOwner,
    vm_store::{requested_rows, Hardware, Network},
    workspace::{Reply, Request},
};
use crate::{
    desktop_authority::OwnerPermit,
    error::{Error, Result},
    skill_import_jobs::{PurgeProgress, SkillChange, SkillImportJobs},
    state::{StateRoot, SKILL_CLEANUP_FAILED},
};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, MutexGuard,
    },
    thread,
    time::{Duration, Instant},
};

const UNAVAILABLE: Error =
    Error::Project("This operation is unavailable in the clean native Runtime");
const UNCERTAIN: Error = Error::State("Native skill owner state uncertain");

pub(crate) fn accepts(op: &str) -> bool {
    matches!(
        op,
        "catalog"
            | "qemu-catalog"
            | "add"
            | "remove"
            | "share-project"
            | "qemu-create"
            | "qemu-configure-shares"
            | "qemu-configure-hardware"
            | "qemu-resize-disk"
            | "qemu-remove"
    )
}

pub(super) fn offline(network: &Network, hardware: &Hardware) -> Result<()> {
    if network != &Network::requested(json!("offline"))?
        || hardware.bridge
        || hardware.region != "utc"
        || !hardware.pending.is_empty()
        || hardware.owner_profile() != Hardware::defaults(false, false).owner_profile()
    {
        return Err(UNAVAILABLE);
    }
    Ok(())
}

fn parse(data: Value) -> Result<Request> {
    let op = data["operation"].as_str().ok_or(Error::Invalid)?;
    if !accepts(op) {
        return Err(UNAVAILABLE);
    }
    if op.starts_with("qemu-") && op != "qemu-catalog" {
        if !data["name"]
            .as_str()
            .is_some_and(crate::vm_registry::valid_vm_name)
        {
            return Err(Error::Invalid);
        }
    } else if data.get("name").is_some_and(|v| v != "") {
        return Err(Error::Invalid);
    }
    if data.get("socks").is_some() || data.get("network").is_some_and(|v| v != "offline") {
        return Err(UNAVAILABLE);
    }
    let request = Request::parse(data)?;
    match &request {
        Request::Catalog
        | Request::VmCatalog
        | Request::Add(_)
        | Request::Remove(_)
        | Request::Share { .. }
        | Request::Shares { .. }
        | Request::Resize { .. }
        | Request::RemoveVm(_) => {}
        Request::Create(vm) => offline(&vm.network, &vm.hardware)?,
        Request::Hardware { change, .. }
            if !change.bridge
                && change.region.as_deref().is_none_or(|r| r == "utc")
                && change.profile.is_none() => {}
        _ => return Err(UNAVAILABLE),
    }
    Ok(request)
}

// Reject aliases and traversal before an owner-selected path can become an
// approval. The state and import transactions still pin and recheck the actual
// opened objects, including the protected-root and project identity checks.
pub(super) fn selected(path: &Path, home: &Path, protected: &Path, root: &StateRoot) -> Result<()> {
    if !path.is_absolute()
        || path.as_os_str().len() > 4096
        || path.parent().is_none()
        || home.starts_with(path)
        || path.canonicalize()?.as_os_str() != path.as_os_str()
        || crate::state::overlap(path, root.private_path())?
        || crate::state::overlap(path, protected)?
    {
        return Err(Error::Project(
            "Выберите отдельный путь вне приватного состояния Runtime",
        ));
    }
    Ok(())
}

fn grants(index: &crate::projects::Index, projects: &Value) -> Result<()> {
    // requested_rows validates the exact grant schema and denies duplicate
    // keys or caller-supplied paths. VmStore pins each row at publication.
    for (project, row) in requested_rows(index, projects)? {
        if !project.shared {
            return Err(Error::Project("Сначала разрешите общий доступ к проекту"));
        }
        if row["filters"]["private"] != true {
            return Err(Error::Project("Фильтр приватных файлов обязателен"));
        }
    }
    Ok(())
}

pub(crate) fn execute(
    runtime: &mut RuntimeOwner,
    data: Value,
    permit: OwnerPermit,
) -> Result<Reply> {
    let request = parse(data)?;
    runtime.verify_pinned_projects()?;
    match &request {
        Request::Add(path) => selected(
            Path::new(path),
            &runtime.home,
            &runtime.protected,
            &runtime.root,
        )?,
        Request::Share { key, shared: false } | Request::Remove(key) => {
            // Check both the retained records (a live grant survives an
            // out-of-band edit) and the durable directory, including VMs
            // whose disk or metadata could not be loaded at startup.
            let pool = runtime.pool.pool();
            let catalog = pool.catalog();
            for row in catalog["vms"].as_array().ok_or(Error::Invalid)? {
                let name = row["name"].as_str().ok_or(Error::Invalid)?;
                if pool.record(name)?.shares.iter().any(|s| &s.key == key) {
                    return Err(Error::Project("Сначала отключите проект от VM"));
                }
            }
            if crate::projects::vm_reference(&runtime.root, key)? {
                return Err(Error::Project("Сначала отключите проект от VM"));
            }
        }
        Request::Create(vm) => grants(&runtime.index, &vm.projects)?,
        Request::Shares { name, .. }
        | Request::Hardware { name, .. }
        | Request::Resize { name, .. }
        | Request::RemoveVm(name) => {
            let vm = runtime.pool.pool().record(name)?;
            offline(&vm.network, &vm.hardware)?;
            if !vm.clean_ssh_valid() || vm.marker.is_some() {
                return Err(UNAVAILABLE);
            }
            if let Request::Hardware { change, .. } = &request {
                if change.ssh != vm.hardware.ssh {
                    return Err(Error::Project("Use the separate owner approval for local SSH"));
                }
            }
            if let Request::Shares { projects, .. } = &request {
                grants(&runtime.index, projects)?;
            }
        }
        _ => {}
    }
    runtime.execute_request(request, permit)
}

/// One clean owner and the existing native skill job table. Clones retain
/// exactly this state. Import completion and owner mutations share one
/// registry lock. The HTTP host must hold the owner lease for all of them.
#[derive(Clone)]
pub(crate) struct CleanSkills(Arc<Skills>);
struct Skills {
    root: Arc<StateRoot>,
    home: PathBuf,
    protected: PathBuf,
    jobs: Mutex<SkillImportJobs>,
    poisoned: AtomicBool,
}
pub(crate) enum SkillReply {
    Ready(Value),
    Purging(CleanSkills, u64),
}
impl CleanSkills {
    pub(crate) fn new(root: Arc<StateRoot>, home: PathBuf, protected: PathBuf) -> Result<Self> {
        root.verify()?;
        // Create/validate only the existing private native registry structure
        // for this fresh root. No compatibility import or skill execution.
        root.skill_owner(json!({"operation":"list"}))?;
        Ok(Self(Arc::new(Skills {
            root: root.clone(),
            home,
            protected,
            jobs: Mutex::new(SkillImportJobs::new(root)),
            poisoned: AtomicBool::new(false),
        })))
    }
    pub(crate) fn accepts(op: &str) -> bool {
        matches!(
            op,
            "skills-catalog"
                | "save-skill"
                | "set-skill-enabled"
                | "remove-skill"
                | "import-skill"
                | "import-skill-status"
        )
    }
    fn verify(&self) -> Result<()> {
        if self.0.poisoned.load(Ordering::Acquire) {
            return Err(UNCERTAIN);
        }
        self.0.root.verify()
    }
    fn fail(&self) -> Error {
        self.0.poisoned.store(true, Ordering::Release);
        UNCERTAIN
    }
    fn jobs(&self) -> Result<MutexGuard<'_, SkillImportJobs>> {
        let jobs = self.0.jobs.lock().map_err(|_| self.fail())?;
        self.verify()?;
        Ok(jobs)
    }
    fn progress_locked(&self, jobs: &mut SkillImportJobs) -> Result<()> {
        jobs.progress().map_err(|_| self.fail())
    }
    pub(crate) fn progress(&self) -> Result<()> {
        let mut jobs = self.jobs()?;
        self.progress_locked(&mut jobs)
    }
    /// A clean shutdown cannot silently discard a pending import or purge.
    /// The caller keeps its existing supervisor cleanup fence on uncertainty.
    pub(crate) fn pending(&self) -> Result<bool> {
        let mut jobs = self.jobs()?;
        self.progress_locked(&mut jobs)?;
        Ok(jobs.pending())
    }
    pub(crate) fn operation(&self, mut data: Value, _permit: OwnerPermit) -> Result<SkillReply> {
        if data.as_object_mut().and_then(|o| o.remove("name")) != Some(json!("")) {
            return Err(Error::Invalid);
        }
        let request: SkillRequest = serde_json::from_value(data).map_err(|_| Error::Invalid)?;
        self.execute_request(request)
    }
    pub(crate) fn bridge_operation(
        &self,
        request: crate::skills_bridge::SkillOperation,
        _permit: crate::skills_bridge::SkillsPermit,
    ) -> Result<SkillReply> {
        use crate::skills_bridge::SkillOperation::*;
        self.execute_request(match request {
            Catalog {} => SkillRequest::SkillsCatalog {},
            Save { skill } => SkillRequest::SaveSkill { skill },
            SetEnabled { id, enabled } => SkillRequest::SetSkillEnabled { id, enabled },
            Remove { id } => SkillRequest::RemoveSkill { id },
            ImportStatus { id } => SkillRequest::ImportSkillStatus { id },
            PickImport { .. } => return Err(Error::Invalid),
        })
    }
    pub(crate) fn bridge_import(
        &self,
        selection: crate::desktop_authority::folder_picker::SkillSelection,
        _permit: crate::skills_bridge::SkillsPermit,
    ) -> Result<SkillReply> {
        let path = selection.path();
        selected(path, &self.0.home, &self.0.protected, &self.0.root)?;
        let mut jobs = self.jobs()?;
        self.progress_locked(&mut jobs)?;
        jobs.import_selected_pinned(&self.0.home, path, None, Some(selection.identity()?))?;
        let job = jobs.receipt(None)?.ok_or_else(|| self.fail())?;
        Ok(SkillReply::Ready(json!({"importJob":job})))
    }
    fn execute_request(&self, request: SkillRequest) -> Result<SkillReply> {
        let mut jobs = self.jobs()?;
        self.progress_locked(&mut jobs)?;
        let change = match request {
            SkillRequest::SkillsCatalog {} => {
                let mut view = self.0.root.skill_owner(json!({"operation":"list"}))?.view;
                if let Some(job) = jobs.receipt(None)? {
                    view["importJob"] = job;
                }
                return Ok(SkillReply::Ready(view));
            }
            SkillRequest::ImportSkill { path, main } => {
                selected(&path, &self.0.home, &self.0.protected, &self.0.root)?;
                jobs.import_selected(&self.0.home, &path, main)?;
                let job = jobs.receipt(None)?.ok_or_else(|| self.fail())?;
                return Ok(SkillReply::Ready(json!({"importJob":job})));
            }
            SkillRequest::ImportSkillStatus { id } => {
                let job = jobs.receipt(Some(&id))?.ok_or_else(|| self.fail())?;
                return Ok(SkillReply::Ready(json!({"importJob":job})));
            }
            SkillRequest::SaveSkill { skill } => json!({"operation":"save","definition":skill}),
            SkillRequest::SetSkillEnabled { id, enabled } => {
                json!({"operation":"enable","id":id,"enabled":enabled})
            }
            SkillRequest::RemoveSkill { id } => json!({"operation":"remove","id":id}),
        };
        let outcome = jobs.change(change)?;
        drop(jobs);
        self.verify()?;
        Ok(match outcome {
            SkillChange::Committed => SkillReply::Ready(json!({"accepted":true})),
            SkillChange::Purging(ticket) => SkillReply::Purging(self.clone(), ticket),
        })
    }
}
impl SkillReply {
    // The owner made the only registry change. Waiting for the exact
    // private tombstone does not require exclusive access to the VM pool.
    pub(crate) fn finish(self) -> Result<Value> {
        let (skills, ticket) = match self {
            Self::Ready(result) => return Ok(result),
            Self::Purging(skills, ticket) => (skills, ticket),
        };
        {
            let deadline = Instant::now() + Duration::from_secs(600);
            loop {
                if Instant::now() >= deadline {
                    return Err(skills.fail());
                }
                let progress = skills
                    .jobs()?
                    .collect_purge(ticket)
                    .map_err(|_| skills.fail())?;
                match progress {
                    PurgeProgress::Pending => thread::sleep(Duration::from_millis(25)),
                    PurgeProgress::Complete => break,
                    PurgeProgress::Failed => return Err(SKILL_CLEANUP_FAILED),
                }
            }
        }
        skills.verify()?;
        Ok(json!({"accepted":true}))
    }
}

#[derive(serde::Deserialize)]
#[serde(tag = "operation", rename_all = "kebab-case", deny_unknown_fields)]
enum SkillRequest {
    SkillsCatalog {},
    SaveSkill { skill: Value },
    SetSkillEnabled { id: String, enabled: bool },
    RemoveSkill { id: String },
    ImportSkill { path: PathBuf, main: Option<String> },
    ImportSkillStatus { id: String },
}

#[cfg(test)]
mod tests;
