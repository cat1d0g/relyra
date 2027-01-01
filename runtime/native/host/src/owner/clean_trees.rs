//! Owner worktrees. Only a stopped, unleased VM can acquire or drop a
//! checkout. A registration is planning metadata, never a guest mount ACK.
//! Hold the owner's exclusive borrow throughout the fixed local Git operation.
use super::{
    mount_plan::{registered_checkout, MountReceipt},
    runtime_owner::RuntimeOwner,
    vm_store::{RegisteredVm, Share},
};
use crate::{
    desktop_authority::OwnerPermit,
    error::{Error, Result},
    projects::{
        self,
        controller::{pin, recheck},
        hex_lower, Project,
    },
    state::StateRoot,
    vm_registry::valid_vm_name,
    worktrees,
};
use lyra_runtime_core::unicode::casefold;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::Path,
};

const STALE: Error = Error::Project("Разрешение на worktree изменилось");
const DENIED: Error = Error::Project("Нет разрешения на работу с этим worktree");
const INDEX: &str = "worktrees.json";

#[derive(Debug, PartialEq)]
enum Action<'a> {
    List,
    Create {
        key: &'a str,
        token: Option<&'a str>,
    },
    Detach(&'a str),
}
fn parse(data: &Value) -> Result<(&str, Action<'_>)> {
    let fields = data.as_object().ok_or(Error::Invalid)?;
    let vm = data["name"]
        .as_str()
        .filter(|v| valid_vm_name(v))
        .ok_or(Error::Invalid)?;
    let token = fields
        .get("token")
        .map(|v| {
            v.as_str()
                .filter(|t| hex_lower(t, 32, 32))
                .ok_or(Error::Invalid)
        })
        .transpose()?;
    let action = match data["operation"].as_str() {
        Some("worktree-list") if fields.len() == 2 => Action::List,
        Some("worktree-detach") if fields.len() == 3 => {
            Action::Detach(token.ok_or(Error::Invalid)?)
        }
        Some("worktree-create") if fields.len() == 3 + usize::from(token.is_some()) => {
            let key = data["project"]
                .as_str()
                .filter(|v| hex_lower(v, 16, 16))
                .ok_or(Error::Invalid)?;
            Action::Create { key, token }
        }
        _ => return Err(Error::Invalid),
    };
    Ok((vm, action))
}

// The routing layer may perform policy checks only after exact request shape
// and field validation. Keep malformed requests independent of VM state.
pub(super) fn validate_request(data: &Value) -> Result<()> {
    parse(data).map(|_| ())
}

fn assigned(row: &Value, vm: &str) -> bool {
    row["vms"]
        .as_array()
        .is_some_and(|v| v.iter().any(|name| name == vm))
}
fn withdrawal(mut rows: serde_json::Map<String, Value>, id: &str, vm: &str) -> Result<Vec<u8>> {
    let row = rows.get_mut(id).filter(|r| assigned(r, vm)).ok_or(DENIED)?;
    let vms = row["vms"].as_array_mut().ok_or(STALE)?;
    vms.retain(|v| v != vm);
    if vms.is_empty() {
        rows.remove(id);
    }
    projects::ascii_pretty(&Value::Object(rows))
}

// A VM name must not transfer a grant to a replacement VM. Removing the
// underlying project is already guarded by the project registry.
pub(super) fn check_vm_release(state: &StateRoot, vm: &str) -> Result<()> {
    if worktrees::load(state)?
        .values()
        .any(|row| assigned(row, vm))
    {
        return Err(Error::Project("Сначала отключите worktree этой VM"));
    }
    Ok(())
}
pub(super) fn check_project_release(state: &StateRoot, key: &str) -> Result<()> {
    if worktrees::load(state)?
        .values()
        .any(|row| row["project"] == key)
    {
        return Err(Error::Project("Сначала отключите worktree этого проекта"));
    }
    Ok(())
}

fn source<'a>(
    index: &'a projects::Index,
    shares: &[Share],
    key: &str,
    write: bool,
) -> Result<&'a Project> {
    let base = shares.iter().find(|s| s.key == key).ok_or(DENIED)?;
    if base.common() || base.public()["filters"]["private"] != true {
        return Err(DENIED);
    }
    if write && base.mode != "read-write" {
        return Err(Error::Project(
            "Для создания worktree нужен доступ на запись",
        ));
    }
    index
        .projects
        .iter()
        .find(|p| {
            p.shared
                && p.key == key
                && p.identity == base.identity
                && Path::new(&p.root) == base.path
        })
        .ok_or(DENIED)
}

fn check_parent(root: &StateRoot, pinned: &File) -> Result<()> {
    let held = pinned.metadata()?;
    let now = root.pin_worktree_parent(false)?.metadata()?;
    if (held.dev(), held.ino()) != (now.dev(), now.ino()) {
        return Err(STALE);
    }
    Ok(())
}

struct Checkout {
    project: Project,
    fd: File,
}
impl Checkout {
    fn open(root: &StateRoot, home: &Path, path: &Path) -> Result<Self> {
        let project = projects::project(path, home)?;
        if Path::new(&project.root) != path {
            return Err(STALE);
        }
        let fd = pin(&project)?;
        if fd.metadata()?.uid() != unsafe { libc::geteuid() } {
            return Err(STALE);
        }
        root.check_worktree(&project.name, project.identity)?;
        Ok(Self { project, fd })
    }

    fn view(&self, receipt: &MountReceipt, id: &str, row: &Value) -> Result<Value> {
        let project = &self.project;
        let share = receipt
            .catalog()
            .shares()
            .find(|s| {
                s.key == project.key
                    && s.path == Path::new(&project.root)
                    && s.identity == project.identity
            })
            .ok_or(DENIED)?;
        recheck(project, &self.fd)?;
        Ok(
            json!({"token":id,"project":row["project"],"key":project.key,"checkout":project.target,
            "base_commit":row["commit"],"mode":share.mode,"state":"registered"}),
        )
    }
}

impl RuntimeOwner {
    fn tree_receipt(&self, vm: &RegisteredVm) -> Result<MountReceipt> {
        self.verify_pinned_projects()?;
        let store = self.pool.pool().store();
        store.verify_live_mount_record(vm)?;
        let receipt = MountReceipt::capture(store, &vm.name, &vm.shares, &self.home)?;
        self.verify_pinned_projects()?;
        Ok(receipt)
    }
    fn check_trees(&self, vm: &RegisteredVm, receipt: &MountReceipt) -> Result<()> {
        self.pool.verify_state(&self.root)?;
        let store = self.pool.pool().store();
        receipt.revalidate(store)?;
        store.verify_live_mount_record(vm)?;
        self.verify_pinned_projects()
    }

    fn registered_tree(
        &self,
        vm: &RegisteredVm,
        receipt: &MountReceipt,
        id: &str,
        row: &Value,
    ) -> Result<Value> {
        let logical = row["project"].as_str().ok_or(STALE)?;
        if row["source"] != logical || !assigned(row, &vm.name) {
            return Err(DENIED);
        }
        let base = source(&self.index, &vm.shares, logical, false)?;
        let base_fd = pin(base)?;
        let (key, identity, path) = registered_checkout(&self.root, id, row)?;
        let checkout = Checkout::open(&self.root, &self.home, &path)?;
        if checkout.project.key != key || checkout.project.identity != identity {
            return Err(STALE);
        }
        let view = checkout.view(receipt, id, row)?;
        recheck(base, &base_fd)?;
        Ok(view)
    }

    pub(super) fn worktrees(&mut self, data: &Value, _permit: OwnerPermit) -> Result<Value> {
        let (name, action) = parse(data)?;
        self.pool.verify_state(&self.root)?;
        let vm = if action == Action::List {
            self.pool.pool().record(name)?.clone()
        } else {
            self.pool.stopped_pool(name)?.admitted(name)?
        };
        super::clean_catalog::offline(&vm.network, &vm.hardware)?;
        if !vm.clean_ssh_valid() || vm.marker.is_some() {
            return Err(DENIED);
        }
        let expected = self.root.read(INDEX)?;
        let mut rows = worktrees::load(&self.root)?;
        if self.root.read(INDEX)? != expected {
            return Err(STALE);
        }
        // Withdrawal must remain possible after the base becomes unavailable.
        // Never follow a checkout path, invoke Git or delete data for this action.
        if let Action::Detach(id) = action {
            let encoded = withdrawal(rows, id, name)?;
            self.pool.verify_state(&self.root)?;
            self.pool.pool().store().verify_live_mount_record(&vm)?;
            self.root.publish_worktrees(expected.as_deref(), &encoded)?;
            return Ok(json!({"token":id,"state":"detached","files_retained":true}));
        }
        let receipt = self.tree_receipt(&vm)?;
        if self.root.read(INDEX)? != expected {
            return Err(STALE);
        }
        let Action::Create { key, token } = action else {
            let mut list = Vec::new();
            for (id, row) in &rows {
                if !assigned(row, name) {
                    continue;
                }
                if !vm.shares.iter().any(|s| row["project"] == s.key) {
                    // Revoked base. Supply only the handle needed for withdrawal.
                    list.push(json!({"token":id,"state":"unavailable"}));
                    continue;
                }
                list.push(self.registered_tree(&vm, &receipt, id, row)?);
            }
            self.check_trees(&vm, &receipt)?;
            return Ok(json!({"worktrees":list}));
        };
        let base = source(&self.index, &vm.shares, key, true)?;
        if !lyra_runtime_core::owner_worktree_base_supported(Path::new(&base.root)) {
            return Err(Error::Project(
                "Требуется подключённый корень обычного Git-репозитория",
            ));
        }
        let base_fd = pin(base)?;
        let id = match token {
            Some(id) => id.to_owned(),
            None => {
                let mut bytes = [0u8; 16];
                getrandom::getrandom(&mut bytes).map_err(|_| Error::Invalid)?;
                crate::hex(&bytes)
            }
        };
        if let Some(row) = rows.get(&id) {
            if row["project"] != base.key || token.is_none() {
                return Err(DENIED);
            }
            let mut result = self.registered_tree(&vm, &receipt, &id, row)?;
            self.check_trees(&vm, &receipt)?;
            result["reused"] = json!(true);
            return Ok(result);
        }
        let planned = receipt.catalog().catalog_rows();
        if rows.len() >= 512 || planned.len() >= 128 {
            return Err(Error::Project(
                "Достигнут лимит worktree или подключений VM",
            ));
        }
        let folder = format!("lyra-wt-{id}-{}", base.name);
        if folder.len() > 255 {
            return Err(Error::Project("Слишком длинное имя worktree"));
        }
        let path = self.root.path().join("worktrees").join(&folder);
        let target_key = crate::hex(&Sha256::digest(path.as_os_str().as_bytes())[..8]);
        if planned.iter().any(|r| {
            r["key"] == target_key
                || r["name"]
                    .as_str()
                    .is_some_and(|s| casefold(s) == casefold(&folder))
        }) {
            return Err(DENIED);
        }
        let parent = self.root.pin_worktree_parent(true)?;
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            _ => return Err(Error::Project("Каталог worktree уже занят или недоступен")),
        }
        let check = || -> Result<()> {
            self.check_trees(&vm, &receipt)?;
            check_parent(&self.root, &parent)?;
            recheck(base, &base_fd)
        };
        check()?;
        let commit = lyra_runtime_core::create_owner_worktree(
            Path::new(&base.root),
            base.identity,
            &path,
            &id,
        )
        .map_err(|_| Error::Project("Git не создал worktree из HEAD"))?;
        // Never reset or remove anything on failure. In particular a Git
        // directory without a matching registration cannot become a mount.
        check()?;
        let checkout = Checkout::open(&self.root, &self.home, &path)?;
        if checkout.project.key != target_key {
            return Err(STALE);
        }
        let row = json!({"name":folder,"project":key,"source":key,"commit":commit,
            "identity":checkout.project.identity,"vms":[name]});
        rows.insert(id.clone(), row.clone());
        let encoded = projects::ascii_pretty(&Value::Object(rows))?;
        check()?;
        recheck(&checkout.project, &checkout.fd)?;
        self.root.publish_worktrees(expected.as_deref(), &encoded)?;
        let published = self.tree_receipt(&vm)?;
        if self.root.read(INDEX)?.as_deref() != Some(encoded.as_slice()) {
            return Err(STALE);
        }
        let mut result = checkout.view(&published, &id, &row)?;
        self.check_trees(&vm, &published)?;
        check_parent(&self.root, &parent)?;
        recheck(base, &base_fd)?;
        result["reused"] = json!(false);
        Ok(result)
    }
}

#[cfg(test)]
mod tests;
