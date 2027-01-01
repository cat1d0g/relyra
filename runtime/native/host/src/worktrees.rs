//! Protected worktree inventory and ordinary owner job lifecycle.
use crate::{
    error::{Error, Result},
    projects::{ascii_pretty, hex_lower, identity_shape},
    state::{StateRoot, MAX_STATE},
    strict_json,
    vm_registry::valid_vm_name,
};
use serde_json::{Map, Value};
use std::collections::HashSet;
const PATH: &str = "worktrees.json";
fn invalid() -> Error {
    Error::Project("Invalid worktree registry")
}
fn validate(id: &str, row: &Value) -> Result<()> {
    if !hex_lower(id, 32, 32) {
        return Err(invalid());
    }
    let row = row
        .as_object()
        .filter(|r| r.len() == 6)
        .ok_or_else(invalid)?;
    row.get("project")
        .and_then(Value::as_str)
        .filter(|s| hex_lower(s, 16, 16))
        .ok_or_else(invalid)?;
    row.get("source")
        .and_then(Value::as_str)
        .filter(|s| hex_lower(s, 16, 16))
        .ok_or_else(invalid)?;
    row.get("commit")
        .and_then(Value::as_str)
        .filter(|s| hex_lower(s, 40, 64))
        .ok_or_else(invalid)?;
    row.get("name")
        .and_then(Value::as_str)
        .filter(|s| {
            s.starts_with(&format!("lyra-wt-{id}-")) && s.len() <= 255 && !s.contains(['/', '\\'])
        })
        .ok_or_else(invalid)?;
    if !row.get("identity").is_some_and(identity_shape) {
        return Err(invalid());
    }
    let vms = row
        .get("vms")
        .and_then(Value::as_array)
        .filter(|v| v.len() <= 64)
        .ok_or_else(invalid)?;
    let mut unique = HashSet::new();
    for vm in vms {
        let vm = vm
            .as_str()
            .filter(|v| valid_vm_name(v))
            .ok_or_else(invalid)?;
        if !unique.insert(vm) {
            return Err(invalid());
        }
    }
    Ok(())
}

fn decode(raw: Option<&[u8]>) -> Result<Map<String, Value>> {
    let Some(raw) = raw else {
        return Ok(Map::new());
    };
    let Value::Object(rows) = strict_json::parse_state(raw).ok_or(Error::State(""))? else {
        return Err(invalid());
    };
    if rows.len() > 512 {
        return Err(invalid());
    }
    for (id, row) in &rows {
        validate(id, row)?
    }
    Ok(rows)
}

pub fn load(root: &StateRoot) -> Result<Map<String, Value>> {
    decode(root.read(PATH)?.as_deref())
}

fn check_checkout(root: &StateRoot, row: &Value) -> Result<()> {
    let identity = &row["identity"];
    let physical = [identity[0].as_u64(), identity[1].as_u64()];
    let [Some(device), Some(inode)] = physical else {
        return Err(Error::Project("Worktree replaced"));
    };
    root.check_worktree(row["name"].as_str().ok_or_else(invalid)?, [device, inode])
}

pub fn update(root: &StateRoot, id: &str, vm: &str, data: &[u8], insert: bool) -> Result<Value> {
    if data.len() > MAX_STATE || !valid_vm_name(vm) {
        return Err(Error::Invalid);
    }
    let supplied = strict_json::parse(data).map_err(|_| invalid())?;
    validate(id, &supplied)?;
    let raw = root.read(PATH)?;
    let mut rows = decode(raw.as_deref())?;
    if insert {
        if rows.contains_key(id) {
            return Err(Error::Project("Checkout ID already reserved"));
        }
        if rows.len() >= 512 {
            return Err(Error::Project("Worktree limit reached"));
        }
        if supplied["vms"] != serde_json::json!([vm]) {
            return Err(invalid());
        }
        rows.insert(id.to_owned(), supplied);
    } else {
        let row = rows.get_mut(id).ok_or(Error::Project("Unknown checkout"))?;
        if ["project", "source", "commit", "name", "identity"]
            .iter()
            .any(|f| row[*f] != supplied[*f])
        {
            return Err(Error::Project("Worktree replaced"));
        }
        let vms = row["vms"].as_array_mut().ok_or_else(invalid)?;
        if !vms.iter().any(|v| v == vm) {
            if vms.len() >= 64 {
                return Err(Error::Project("Worktree VM limit reached"));
            }
            vms.push(Value::String(vm.to_owned()));
        } else {
            check_checkout(root, row)?;
            return Ok(row.clone());
        }
    }
    let row = rows.get(id).ok_or_else(invalid)?.clone();
    check_checkout(root, &row)?;
    let encoded = ascii_pretty(&Value::Object(rows))?;
    root.publish_worktrees(raw.as_deref(), &encoded)?;
    Ok(row)
}

#[cfg(unix)]
pub(crate) mod ordinary {
    use super::*;
    use crate::{
        owner::vm_store::Share,
        projects::{
            self,
            controller::{pin, recheck},
            Project,
        },
    };
    use serde_json::json;
    use std::{
        collections::HashMap, fs::File, os::unix::fs::MetadataExt, path::Path, thread::JoinHandle,
    };
    const FAILED: &str =
        "Не удалось создать или подключить worktree; проверь Git, разрешения VM и базовый commit.";
    fn exact(v: &Value, fields: &[&str]) -> bool {
        v.as_object()
            .is_some_and(|o| o.len() == fields.len() && fields.iter().all(|k| o.contains_key(*k)))
    }
    fn text<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
        v[k].as_str().ok_or(Error::Invalid)
    }
    fn failed(id: &str) -> Value {
        json!({"id":id,"state":"failed","error":FAILED})
    }

    // Hold actual open directories through Git, registration and guest ACK.
    // A successful Git exit alone never constitutes mount confirmation.
    struct Grant {
        vm: String,
        handle: u64,
        source: Project,
        pin: File,
        parent: File,
        shares: Vec<u8>,
    }
    impl Grant {
        fn check(&self, state: &StateRoot) -> Result<()> {
            state.verify()?;
            recheck(&self.source, &self.pin)?;
            let index = state.read("projects.json")?.ok_or(Error::Invalid)?;
            let folders = strict_json::parse_state(&index).ok_or(Error::Invalid)?;
            let row = &folders[&self.source.root];
            if row["identity"] != json!(self.source.identity)
                || row.get("shared").is_some_and(|s| !s.is_boolean())
                || state
                    .read(&format!("vms/{}/shares.json", self.vm))?
                    .as_deref()
                    != Some(self.shares.as_slice())
            {
                return Err(Error::Invalid);
            }
            let a = self.parent.metadata()?;
            let b = state.pin_worktree_parent(false)?.metadata()?;
            if (a.dev(), a.ino()) != (b.dev(), b.ino()) {
                return Err(Error::Invalid);
            }
            Ok(())
        }
    }
    struct Checkout {
        project: Project,
        pin: File,
        row: Value,
    }
    impl Checkout {
        fn from_row(
            state: &StateRoot,
            home: &Path,
            id: &str,
            grant: &Grant,
            row: Value,
        ) -> Result<Self> {
            validate(id, &row)?;
            if row["source"] != grant.source.key
                || row["project"] != grant.source.key
                || !row["vms"]
                    .as_array()
                    .is_some_and(|v| v.iter().any(|x| x == &grant.vm))
            {
                return Err(Error::Invalid);
            }
            Self::open(state, home, id, row)
        }
        fn open(state: &StateRoot, home: &Path, id: &str, row: Value) -> Result<Self> {
            let (key, identity, path) =
                crate::owner::mount_plan::registered_checkout(state, id, &row)?;
            let project = projects::project(&path, home)?;
            if Path::new(&project.root) != path
                || project.key != key
                || project.identity != identity
            {
                return Err(Error::Invalid);
            }
            Ok(Self {
                pin: pin(&project)?,
                project,
                row,
            })
        }
        fn verify(&self, state: &StateRoot, id: &str) -> Result<()> {
            recheck(&self.project, &self.pin)?;
            let rows = load(state)?;
            if rows.get(id) != Some(&self.row) {
                return Err(Error::Invalid);
            }
            check_checkout(state, &self.row)
        }
    }
    fn record(state: &StateRoot, home: &Path, id: &str, row: &Value) -> Result<Value> {
        let c = Checkout::open(state, home, id, row.clone())
            .map_err(|_| Error::Project("Worktree replaced"))?;
        recheck(&c.project, &c.pin)?;
        Ok(json!({"id":id,"project":c.project,"row":row}))
    }
    fn inventory(state: &StateRoot, home: &Path, data: &Value, op: &str) -> Result<Value> {
        use sha2::{Digest, Sha256};
        use std::os::unix::ffi::OsStrExt;
        let rows = load(state)?;
        match op {
            "record" if exact(data, &["action", "token"]) => {
                let id = text(data, "token")?;
                record(
                    state,
                    home,
                    id,
                    rows.get(id).ok_or(Error::Project("Unknown checkout"))?,
                )
            }
            "lookup" if exact(data, &["action", "key"]) => {
                for (id, row) in &rows {
                    let path = state.path().join("worktrees").join(text(row, "name")?);
                    if data["key"] == crate::hex(&Sha256::digest(path.as_os_str().as_bytes())[..8])
                    {
                        return record(state, home, id, row);
                    }
                }
                Ok(Value::Null)
            }
            "inventory" if exact(data, &["action", "vm"]) => {
                let mut out = Vec::new();
                for (id, row) in &rows {
                    if row["vms"]
                        .as_array()
                        .is_some_and(|v| v.contains(&data["vm"]))
                    {
                        out.push(record(state, home, id, row)?);
                    }
                }
                Ok(Value::Array(out))
            }
            "plan"
                if exact(
                    data,
                    &["action", "token", "vm", "project", "source", "name"],
                ) =>
            {
                let id = text(data, "token")?;
                if !hex_lower(id, 32, 32)
                    || !valid_vm_name(text(data, "vm")?)
                    || !hex_lower(text(data, "source")?, 16, 16)
                    || !hex_lower(text(data, "project")?, 16, 16)
                {
                    return Err(Error::Invalid);
                }
                if let Some(row) = rows.get(id) {
                    if row["project"] != data["project"]
                        || row["source"] != data["source"]
                        || !row["vms"]
                            .as_array()
                            .is_some_and(|v| v.contains(&data["vm"]))
                    {
                        return Err(Error::Project("Checkout ID already reserved"));
                    }
                    return record(state, home, id, row);
                }
                if rows.len() >= 512 {
                    return Err(Error::Project("Worktree limit reached"));
                }
                let name = format!("lyra-wt-{id}-{}", text(data, "name")?);
                if name.len() > 255 {
                    return Err(Error::Project("Project name is too long for worktree"));
                }
                if name.contains(['/', '\\', '\0']) {
                    return Err(Error::Invalid);
                }
                let _parent = state.pin_worktree_parent(true)?;
                let dest = state.path().join("worktrees").join(&name);
                if dest.try_exists()? || dest.is_symlink() {
                    return Err(Error::Project(
                        "Existing unregistered checkout; inspect it first",
                    ));
                }
                Ok(json!({"name":name}))
            }
            _ => Err(Error::Invalid),
        }
    }

    use crate::owner::{mount_plan::MountReceipt, vm_store::VmStore};
    use std::{
        collections::BTreeSet,
        time::{Duration, Instant},
    };

    // Existing Runtime content and SSH effects still use their reviewed
    // adapters. Only their exact owner-admitted metadata and finite receipt
    // are issued here; no guest path or independent share writer.
    struct MountAuthority {
        store: VmStore,
        receipt: MountReceipt,
        vm: String,
        directory: File,
        saved: Option<Vec<u8>>,
        revision: Option<String>,
        pins: Vec<(Project, File)>,
    }
    impl MountAuthority {
        fn capture(state: &std::sync::Arc<StateRoot>, home: &Path, req: &Value) -> Result<Self> {
            let vm = text(req, "vm")?;
            if !valid_vm_name(vm) {
                return Err(Error::Invalid);
            }
            let directory = state.owner_vm_dir(vm)?;
            let (saved, revision) = state.mount_shares(vm)?;
            let base_value = match saved.as_deref() {
                Some(raw) => strict_json::parse_state(raw).ok_or(Error::Invalid)?,
                None => json!([]),
            };
            if req["base"] != base_value || req["revision"] != json!(revision) {
                return Err(Error::State("Конфигурация папок изменилась"));
            }
            let base = base_value
                .as_array()
                .ok_or(Error::Invalid)?
                .iter()
                .cloned()
                .map(Share::from_saved)
                .collect::<Result<Vec<_>>>()?;
            // Ordinary Runtime's preexisting protected-root checks still
            // gate the real FileServer, and the same StateRoot is protected.
            let store = VmStore::new(state.clone(), home.to_owned(), vec![], true, false)?;
            let receipt = MountReceipt::capture(&store, vm, &base, home)?;
            let pins = receipt
                .catalog()
                .shares()
                .map(|share| {
                    let project = projects::project(&share.path, home)?;
                    if project.key != share.key
                        || project.identity != share.identity
                        || Path::new(&project.root) != share.path
                    {
                        return Err(Error::Invalid);
                    }
                    let held = pin(&project)?;
                    Ok((project, held))
                })
                .collect::<Result<Vec<_>>>()?;
            let out = Self {
                store,
                receipt,
                vm: vm.into(),
                directory,
                saved,
                revision,
                pins,
            };
            out.check()?;
            Ok(out)
        }
        fn check(&self) -> Result<()> {
            let state = &self.store.state;
            let same_dir = |a: &File, b: &File| -> Result<bool> {
                let a = a.metadata()?;
                let b = b.metadata()?;
                Ok((a.dev(), a.ino()) == (b.dev(), b.ino()))
            };
            if !same_dir(&self.directory, &state.owner_vm_dir(&self.vm)?)?
                || state.mount_shares(&self.vm)? != (self.saved.clone(), self.revision.clone())
            {
                return Err(Error::Invalid);
            }
            for (project, held) in &self.pins {
                recheck(project, held)?;
            }
            self.receipt.revalidate(&self.store)?;
            for (project, held) in &self.pins {
                recheck(project, held)?;
            }
            if !same_dir(&self.directory, &state.owner_vm_dir(&self.vm)?)?
                || state.mount_shares(&self.vm)? != (self.saved.clone(), self.revision.clone())
            {
                return Err(Error::Invalid);
            }
            Ok(())
        }
    }
    enum MountPhase {
        Restore { checked: bool },
        Live { handle: u64, target: String },
    }
    struct MountTicket {
        token: String,
        deadline: Instant,
        authority: MountAuthority,
        phase: MountPhase,
    }
    #[derive(Default)]
    struct Mounts(HashMap<String, MountTicket>);
    impl Mounts {
        fn pending(&self) -> bool {
            self.0.values().any(|t| t.deadline > Instant::now())
        }
        fn execute(
            &mut self,
            state: &std::sync::Arc<StateRoot>,
            home: &Path,
            req: &Value,
            mut verify: impl FnMut(&str, u64) -> Result<()>,
        ) -> Result<Value> {
            let op = text(req, "action")?;
            let vm = text(req, "vm")?;
            if !valid_vm_name(vm) {
                return Err(Error::Invalid);
            }
            self.0.retain(|_, t| t.deadline > Instant::now());
            if op == "mount-restore" || op == "mount-live" {
                if self.0.contains_key(vm) || self.0.len() >= 128 {
                    return Err(Error::Invalid);
                }
                if op == "mount-restore" && !exact(req, &["action", "vm", "base", "revision"])
                    || op == "mount-live"
                        && !exact(
                            req,
                            &[
                                "action", "vm", "base", "revision", "handle", "key", "attached",
                                "verified",
                            ],
                        )
                {
                    return Err(Error::Invalid);
                }
                let authority = MountAuthority::capture(state, home, req)?;
                let catalog = authority.receipt.catalog();
                let mut nonce = [0u8; 16];
                getrandom::getrandom(&mut nonce).map_err(|_| Error::Invalid)?;
                let token = crate::hex(&nonce);
                let (phase, reply, seconds) = if op == "mount-restore" {
                    (
                        MountPhase::Restore { checked: false },
                        json!({"ticket":token,"rows":catalog.checkout_rows()}),
                        120,
                    )
                } else {
                    let handle = req["handle"].as_u64().ok_or(Error::Invalid)?;
                    verify(vm, handle)?;
                    let key = text(req, "key")?;
                    let attached = catalog.attached(&req["attached"])?;
                    let verified = req["verified"]
                        .as_array()
                        .filter(|v| v.len() <= 128)
                        .ok_or(Error::Invalid)?
                        .iter()
                        .map(|k| {
                            k.as_str()
                                .ok_or(Error::Invalid)?
                                .as_bytes()
                                .try_into()
                                .map_err(|_| Error::Invalid)
                        })
                        .collect::<Result<BTreeSet<[u8; 16]>>>()?;
                    if !verified.is_subset(&attached.base_keys()?) {
                        return Err(Error::Invalid);
                    }
                    let plan = catalog.prepare_dynamic(&attached, key, &verified, true)?;
                    let selected = plan
                        .resulting
                        .shares()
                        .find(|s| s.key == key)
                        .ok_or(Error::Invalid)?;
                    let checkout = projects::project(&selected.path, home)?;
                    if checkout.key != key
                        || checkout.identity != selected.identity
                        || Path::new(&checkout.root) != selected.path
                    {
                        return Err(Error::Invalid);
                    }
                    let target = checkout.target;
                    let reply = json!({"ticket":token,"share":plan.addition.as_ref().map(Share::saved),"target":target});
                    (MountPhase::Live { handle, target }, reply, 45)
                };
                authority.check()?;
                self.0.insert(
                    vm.into(),
                    MountTicket {
                        token,
                        deadline: Instant::now() + Duration::from_secs(seconds),
                        authority,
                        phase,
                    },
                );
                return Ok(reply);
            }
            if op == "mount-cancel"
                && exact(req, &["action", "vm", "ticket"])
                && !self.0.contains_key(vm)
            {
                // Cancellation after a consumed/expired receipt is a no-op.
                return Ok(Value::Null);
            }
            let t = self.0.get(vm).ok_or(Error::Invalid)?;
            if text(req, "ticket")? != t.token {
                return Err(Error::Invalid);
            }
            let valid = match (&t.phase, op) {
                (MountPhase::Restore { checked: false }, "mount-restore-claim")
                | (MountPhase::Restore { checked: true }, "mount-restore-end")
                | (_, "mount-cancel") => exact(req, &["action", "vm", "ticket"]),
                (MountPhase::Live { .. }, "mount-finish") => {
                    exact(req, &["action", "vm", "ticket", "mounted"])
                }
                _ => false,
            };
            if !valid {
                return Err(Error::Invalid);
            }
            let mut t = self.0.remove(vm).ok_or(Error::Invalid)?;
            if op == "mount-cancel" {
                return Ok(Value::Null);
            }
            t.authority.check()?;
            match &mut t.phase {
                MountPhase::Restore { checked } if op == "mount-restore-claim" => {
                    *checked = true;
                    self.0.insert(vm.into(), t);
                    Ok(Value::Null)
                }
                MountPhase::Restore { .. } => Ok(Value::Null),
                MountPhase::Live { handle, target } => {
                    verify(vm, *handle)?;
                    if !req["mounted"].is_null() && req["mounted"].as_str() != Some(target) {
                        return Err(Error::Invalid);
                    }
                    Ok(Value::Null)
                }
            }
        }
    }

    enum Phase {
        Creating(JoinHandle<Result<Checkout>>),
        Registered(Checkout),
        Mounting(Checkout),
    }
    struct Active {
        lease: String,
        grant: std::sync::Arc<Grant>,
        phase: Phase,
    }
    enum Job {
        Running(Box<Active>),
        Finished(Value),
    }
    impl Job {
        fn view(&self, id: &str) -> Value {
            match self {
                Self::Running(_) => json!({"id":id,"state":"running"}),
                Self::Finished(v) => v.clone(),
            }
        }
    }
    #[derive(Default)]
    pub(crate) struct Jobs {
        jobs: HashMap<String, Job>,
        mounts: Mounts,
    }
    impl Jobs {
        pub(crate) fn pending(&self) -> bool {
            self.mounts.pending() || self.jobs.values().any(|j| matches!(j, Job::Running(_)))
        }
        #[cfg(test)]
        pub(super) fn expire_mount_for_test(&mut self, vm: &str) {
            self.mounts.0.get_mut(vm).unwrap().deadline = Instant::now();
        }
        pub(crate) fn reserved(&self, id: &str) -> bool {
            matches!(self.jobs.get(id), Some(Job::Running(_)))
        }
        fn begin(
            &self,
            state: &std::sync::Arc<StateRoot>,
            home: &Path,
            req: &Value,
            evidence: &Value,
            verify: &mut impl FnMut(&str, u64) -> Result<()>,
        ) -> Result<Active> {
            if !exact(evidence, &["key", "handle"]) {
                return Err(Error::Invalid);
            }
            let id = text(req, "token")?;
            let vm = text(req, "vm")?;
            let handle = evidence["handle"].as_u64().ok_or(Error::Invalid)?;
            if !valid_vm_name(vm)
                || self
                    .jobs
                    .values()
                    .any(|j| matches!(j,Job::Running(a) if a.grant.vm==vm))
            {
                return Err(Error::Invalid);
            }
            verify(vm, handle)?;
            let raw = state
                .read(&format!("vms/{vm}/shares.json"))?
                .ok_or(Error::Invalid)?;
            let shares = strict_json::parse_state(&raw).ok_or(Error::Invalid)?;
            let key = text(evidence, "key")?;
            let mut matching = shares
                .as_array()
                .ok_or(Error::Invalid)?
                .iter()
                .filter(|s| s["key"] == key);
            let share = Share::from_saved(matching.next().ok_or(Error::Invalid)?.clone())?;
            if matching.next().is_some()
                || share.mode != "read-write"
                || crate::state::overlap(&share.path, state.private_path())?
            {
                return Err(Error::Invalid);
            }
            let source = projects::project(&share.path, home)?;
            if source.key != key
                || Path::new(&source.root) != share.path
                || source.identity != share.identity
                || source.target != text(req, "cwd")?
            {
                return Err(Error::Invalid);
            }
            let registry = load(state)?;
            let name = format!("lyra-wt-{id}-{}", source.name);
            if !registry.contains_key(id) && (registry.len() >= 512 || name.len() > 255) {
                return Err(Error::Invalid);
            }
            let grant = std::sync::Arc::new(Grant {
                vm: vm.to_owned(),
                handle,
                pin: pin(&source)?,
                source,
                parent: state.pin_worktree_parent(!registry.contains_key(id))?,
                shares: raw,
            });
            grant.check(state)?;
            let mut nonce = [0u8; 16];
            getrandom::getrandom(&mut nonce).map_err(|_| Error::Invalid)?;
            let lease = crate::hex(&nonce);
            let phase = if let Some(row) = registry.get(id) {
                Phase::Registered(Checkout::from_row(state, home, id, &grant, row.clone())?)
            } else {
                let path = state.path().join("worktrees").join(&name);
                if path.try_exists()? || path.is_symlink() {
                    return Err(Error::Invalid);
                }
                let id = id.to_owned();
                let home = home.to_owned();
                let state = state.clone();
                let authority = grant.clone();
                // Only fixed Git operations run off the RPC thread. Registry
                // publication, mounting and completion stay on the owner.
                let effect = std::thread::Builder::new()
                    .name("owner-worktree".into())
                    .spawn(move || {
                        authority.check(&state)?;
                        let base = &authority.source;
                        let commit = lyra_runtime_core::create_owner_worktree(
                            Path::new(&base.root),
                            base.identity,
                            &path,
                            &id,
                        )
                        .map_err(|_| Error::Invalid)?;
                        authority.check(&state)?;
                        let project = projects::project(&path, &home)?;
                        if Path::new(&project.root) != path {
                            return Err(Error::Invalid);
                        }
                        let pin = pin(&project)?;
                        if pin.metadata()?.uid() != unsafe { libc::geteuid() } {
                            return Err(Error::Invalid);
                        }
                        let row = json!({"name":name, "commit":commit, "identity":project.identity,
                        "vms":[authority.vm], "project":base.key, "source":base.key});
                        validate(&id, &row)?;
                        Ok(Checkout { project, pin, row })
                    })?;
                Phase::Creating(effect)
            };
            Ok(Active {
                grant,
                phase,
                lease,
            })
        }

        pub(crate) fn execute(
            &mut self,
            state: &std::sync::Arc<StateRoot>,
            home: &Path,
            data: &Value,
            mut verify: impl FnMut(&str, u64) -> Result<()>,
        ) -> Result<Value> {
            state.verify()?;
            let op = text(data, "action")?;
            if op.starts_with("mount-") {
                return self.mounts.execute(state, home, data, verify);
            }
            if op == "plan" && self.reserved(text(data, "token")?) {
                return Err(Error::Project("Checkout ID already reserved"));
            }
            if matches!(op, "lookup" | "inventory" | "record" | "plan") {
                return inventory(state, home, data, op);
            }
            if op == "request" && exact(data, &["action", "request", "evidence"]) {
                let req = &data["request"];
                let id = text(req, "token")?;
                match text(req, "op")? {
                    "worktree-status" if exact(req, &["op", "token"]) => {
                        let j = self
                            .jobs
                            .get(id)
                            .ok_or(Error::Project("Worktree operation not found"))?;
                        return Ok(json!({"job":j.view(id)}));
                    }
                    "create-worktree"
                        if exact(req, &["op", "vm", "cwd", "token"]) && hex_lower(id, 32, 32) => {}
                    _ => return Err(Error::Invalid),
                }
                if let Some(job) = self.jobs.get(id) {
                    return Ok(json!({"job":job.view(id)}));
                }
                if self.jobs.len() >= 128 {
                    self.jobs.retain(|_, j| matches!(j, Job::Running(_)))
                }
                if self.jobs.len() >= 128 {
                    return Err(Error::Project("Слишком много операций"));
                }
                let (job, lease) =
                    match self.begin(state, home, req, &data["evidence"], &mut verify) {
                        Ok(a) => {
                            let lease = a.lease.clone();
                            (Job::Running(Box::new(a)), Some(lease))
                        }
                        Err(_) => (Job::Finished(failed(id)), None),
                    };
                let mut reply = json!({"job":job.view(id)});
                if let Some(lease) = lease {
                    reply["lease"] = json!(lease)
                }
                self.jobs.insert(id.to_owned(), job);
                return Ok(reply);
            }
            let id = text(data, "token")?;
            let lease = text(data, "lease")?;
            let Some(Job::Running(a)) = self.jobs.get(id) else {
                return Err(Error::Invalid);
            };
            if lease != a.lease {
                return Err(Error::Invalid);
            }
            match op {
                "collect"
                    if exact(data, &["action", "token", "lease"])
                        && !matches!(a.phase, Phase::Mounting(_)) =>
                {
                    if matches!(&a.phase,Phase::Creating(h) if !h.is_finished()) {
                        return Ok(json!({"pending":true}));
                    }
                }
                "finish"
                    if exact(data, &["action", "token", "lease", "mounted"])
                        && matches!(a.phase, Phase::Mounting(_)) => {}
                _ => return Err(Error::Invalid),
            }
            // Consume exactly once. Every uncertain outcome is terminal.
            let Some(Job::Running(active)) =
                self.jobs.insert(id.to_owned(), Job::Finished(failed(id)))
            else {
                unreachable!()
            };
            let Active {
                grant,
                phase,
                lease,
            } = *active;
            let (checkout, new) = match phase {
                Phase::Creating(h) => (h.join().map_err(|_| Error::Invalid)??, true),
                Phase::Registered(c) | Phase::Mounting(c) => (c, false),
            };
            verify(&grant.vm, grant.handle)?;
            grant.check(state)?;
            recheck(&checkout.project, &checkout.pin)?;
            if new {
                update(
                    state,
                    id,
                    &grant.vm,
                    &serde_json::to_vec(&checkout.row).map_err(|_| Error::Invalid)?,
                    true,
                )?;
            }
            checkout.verify(state, id)?;
            if op == "collect" {
                let result = json!({"project":checkout.project,"row":checkout.row});
                self.jobs.insert(
                    id.to_owned(),
                    Job::Running(Box::new(Active {
                        grant,
                        lease,
                        phase: Phase::Mounting(checkout),
                    })),
                );
                return Ok(result);
            }
            if data["mounted"] == checkout.project.target {
                self.jobs.insert(
                    id.to_owned(),
                    Job::Finished(
                        json!({"id":id,"state":"complete","checkout":checkout.project.target,
                   "project":grant.source.target,"branch":format!("lyra/{id}")}),
                    ),
                );
            }
            Ok(Value::Null)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn registry_field_bounds_and_lineage() {
        let id = "a".repeat(32);
        let row = json!({"project":"a".repeat(16),"source":"b".repeat(16),
            "name":format!("lyra-wt-{id}-проект"),"commit":"c".repeat(40),
            "identity":[1,2],"vms":["lyra-qemu-one"]});
        assert!(validate(&id, &row).is_ok());
        for (field, invalid_value) in [
            ("source", json!("")),
            ("name", json!("../other")),
            ("commit", json!("")),
            ("identity", json!([true, 2])),
            ("vms", json!(["lyra-qemu-one", "lyra-qemu-one"])),
            ("vms", json!(["lyra-qemu-X"])),
        ] {
            let mut bad = row.clone();
            bad[field] = invalid_value;
            assert!(validate(&id, &bad).is_err());
        }
        let mut too_many = Map::new();
        for n in 0..513 {
            too_many.insert(format!("{n:032x}"), row.clone());
        }
        assert!(decode(Some(&serde_json::to_vec(&too_many).unwrap())).is_err());
    }
    #[test]
    fn bad_or_ambiguous_historical_bytes_do_not_become_empty_registry() {
        assert!(decode(None).unwrap().is_empty());
        for value in [
            b"".as_slice(),
            b"null",
            br#"{"a":{},"a":{}}"#,
            &[0xff, 0xfe, 123],
            &[0, 0, 0, 255],
        ] {
            assert!(decode(Some(value)).is_err());
        }
    }
    #[cfg(unix)]
    #[test]
    fn registered_mount_requires_single_use_lease_live_generation_and_unchanged_pins() {
        use std::{
            fs,
            os::unix::fs::{DirBuilderExt, PermissionsExt},
            sync::Arc,
        };
        struct Temporary(std::path::PathBuf);
        impl Drop for Temporary {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let mut nonce = [0u8; 16];
        getrandom::getrandom(&mut nonce).unwrap();
        let base = std::env::temp_dir().join(format!("lyra-wt-test-{}", crate::hex(&nonce)));
        let mkdir = |p: &std::path::Path| fs::DirBuilder::new().mode(0o700).create(p).unwrap();
        mkdir(&base);
        let tmp = Temporary(base.canonicalize().unwrap());
        let home = &tmp.0;
        let root = home.join("state");
        let project = home.join("project");
        mkdir(&root);
        mkdir(&project);
        let vm = "lyra-qemu-test";
        mkdir(&root.join("vms"));
        mkdir(&root.join("vms").join(vm));
        let state = Arc::new(StateRoot::open(&root, &project, home).unwrap());
        let p = crate::projects::project(&project, home).unwrap();
        state
            .commit_projects(
                None,
                &serde_json::to_vec(&json!({(p.root.clone()):{"identity":p.identity}})).unwrap(),
            )
            .unwrap();
        let shares = root.join("vms").join(vm).join("shares.json");
        let set_mode = |mode: &str| {
            let v = json!([{"key":p.key,"device":p.identity[0],"inode":p.identity[1],"mode":mode,"path":project}]);
            fs::write(&shares, serde_json::to_vec(&v).unwrap()).unwrap();
            fs::set_permissions(&shares, fs::Permissions::from_mode(0o600)).unwrap();
        };
        set_mode("read-write");
        let token = "b".repeat(32);
        let name = format!("lyra-wt-{token}-project");
        let dir = root.join("worktrees").join(&name);
        mkdir(&root.join("worktrees"));
        mkdir(&dir);
        fs::write(dir.join("edits"), "preserve").unwrap();
        let c = crate::projects::project(&dir, home).unwrap();
        let row = json!({"name":name,"commit":"a".repeat(40),"identity":c.identity,"vms":[vm],"source":p.key,"project":p.key});
        update(&state, &token, vm, &serde_json::to_vec(&row).unwrap(), true).unwrap();
        let before = state.read(PATH).unwrap();
        let start = json!({"action":"request","request":{"op":"create-worktree","token":token,"vm":vm,"cwd":p.target},
                "evidence":{"handle":7,"key":p.key}});
        let verify = |name: &str, h: u64| {
            if name == vm && h == 7 {
                Ok(())
            } else {
                Err(Error::Invalid)
            }
        };
        let base = serde_json::from_slice::<Value>(&fs::read(&shares).unwrap()).unwrap();
        let mut jobs = ordinary::Jobs::default();
        let restore = json!({"action":"mount-restore","vm":vm,"base":base,"revision":null});
        let plan = jobs.execute(&state, home, &restore, verify).unwrap();
        assert_eq!(plan["rows"].as_array().unwrap().len(), 1);
        assert_eq!(plan["rows"][0]["key"], c.key);
        assert_eq!(plan["rows"][0]["mode"], "read-write");
        let mut claim = json!({"action":"mount-restore-claim","vm":vm,"ticket":"forged"});
        assert!(jobs.execute(&state, home, &claim, verify).is_err());
        claim["ticket"] = plan["ticket"].clone();
        jobs.execute(&state, home, &claim, verify).unwrap();
        assert!(jobs.execute(&state, home, &claim, verify).is_err());
        let mut end = claim.clone();
        end["action"] = json!("mount-restore-end");
        set_mode("read-only");
        assert!(jobs.execute(&state, home, &end, verify).is_err());
        set_mode("read-write");
        assert!(jobs.execute(&state, home, &end, verify).is_err());
        let plan = jobs.execute(&state, home, &restore, verify).unwrap();
        claim["ticket"] = plan["ticket"].clone();
        jobs.execute(&state, home, &claim, verify).unwrap();
        end["ticket"] = plan["ticket"].clone();
        jobs.execute(&state, home, &end, verify).unwrap();
        assert!(jobs.execute(&state, home, &end, verify).is_err());
        let mut begin = json!({"action":"mount-live","vm":vm,"base":base,"revision":null,"handle":7,"key":c.key,"verified":[],"attached":[]});
        assert!(jobs.execute(&state, home, &begin, verify).is_err());
        begin["verified"] = json!([p.key]);
        let live = jobs.execute(&state, home, &begin, verify).unwrap();
        assert_eq!(live["share"], plan["rows"][0]);
        assert_eq!(live["target"], c.target);
        assert!(jobs.execute(&state, home, &begin, verify).is_err());
        let mut finish =
            json!({"action":"mount-finish","vm":vm,"ticket":live["ticket"],"mounted":c.target});
        assert!(jobs
            .execute(&state, home, &finish, |_, _| Err(Error::Invalid))
            .is_err());
        assert!(jobs.execute(&state, home, &finish, verify).is_err());
        begin["attached"] = plan["rows"].clone();
        let mut forged = begin.clone();
        forged["attached"][0]["mode"] = json!("read-only");
        assert!(jobs.execute(&state, home, &forged, verify).is_err());
        let live = jobs.execute(&state, home, &begin, verify).unwrap();
        assert_eq!(live["share"], Value::Null);
        finish["ticket"] = live["ticket"].clone();
        jobs.execute(&state, home, &finish, verify).unwrap();
        assert!(jobs.execute(&state, home, &finish, verify).is_err());
        let live = jobs.execute(&state, home, &begin, verify).unwrap();
        finish["ticket"] = live["ticket"].clone();
        jobs.expire_mount_for_test(vm);
        assert!(!jobs.pending());
        assert!(jobs.execute(&state, home, &finish, verify).is_err());
        // Retry with a fresh owner scope only, never resurrect the old ticket.
        let live = jobs.execute(&state, home, &begin, verify).unwrap();
        assert!(jobs.execute(&state, home, &finish, verify).is_err());
        finish["ticket"] = live["ticket"].clone();
        finish["mounted"] = json!("/wrong");
        assert!(jobs.execute(&state, home, &finish, verify).is_err());
        finish["mounted"] = json!(c.target);
        assert!(jobs.execute(&state, home, &finish, verify).is_err());
        assert_eq!(state.read(PATH).unwrap(), before);
        for problem in ["missing-ack", "revoked", "generation", "replaced", "ok"] {
            let mut jobs = ordinary::Jobs::default();
            let response = jobs.execute(&state, home, &start, verify).unwrap();
            assert!(jobs.pending());
            let lease = response["lease"].clone();
            assert!(lease.is_string());
            assert!(jobs
                .execute(&state, home, &start, verify)
                .unwrap()
                .get("lease")
                .is_none());
            let mut collect = json!({"action":"collect","token":token,"lease":"forged"});
            assert!(jobs.execute(&state, home, &collect, verify).is_err());
            collect["lease"] = lease.clone();
            let checkout = jobs.execute(&state, home, &collect, verify).unwrap();
            assert_eq!(checkout["project"]["target"], c.target);
            assert!(jobs.execute(&state, home, &collect, verify).is_err());
            let mut ack = json!({"action":"finish","token":token,"lease":lease,"mounted":c.target});
            let retained = dir.with_file_name("preserved");
            match problem {
                "revoked" => set_mode("read-only"),
                "missing-ack" => ack["mounted"] = Value::Null,
                "replaced" => {
                    fs::rename(&dir, &retained).unwrap();
                    mkdir(&dir);
                }
                _ => {}
            }
            let result = jobs.execute(&state, home, &ack, |n, h| {
                verify(n, if problem == "generation" { 8 } else { h })
            });
            assert_eq!(result.is_ok(), matches!(problem, "ok" | "missing-ack"));
            assert!(!jobs.pending());
            assert!(jobs.execute(&state, home, &ack, verify).is_err());
            let reply = jobs.execute(&state, home, &start, verify).unwrap();
            assert_eq!(
                reply["job"]["state"],
                if problem == "ok" {
                    "complete"
                } else {
                    "failed"
                }
            );
            assert_eq!(state.read(PATH).unwrap(), before);
            if problem == "replaced" {
                fs::rename(&dir, dir.with_file_name("replacement")).unwrap();
                fs::rename(&retained, &dir).unwrap();
            }
            assert_eq!(fs::read(dir.join("edits")).unwrap(), b"preserve");
            set_mode("read-write");
        }
        set_mode("read-only");
        let denied = ordinary::Jobs::default()
            .execute(&state, home, &start, verify)
            .unwrap();
        assert_eq!(denied["job"]["state"], "failed");
        assert!(denied.get("lease").is_none());
    }
}
