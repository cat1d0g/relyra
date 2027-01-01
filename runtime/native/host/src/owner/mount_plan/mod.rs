//! Native owner-only attachment metadata plan. No FUSE content interpretation,
//! no transport activation, no worktree creation, no guest or agent approval.
//! Requires the original approved project mount before admitting its registered
//! checkout. The internal worktree directory is never a generic project root.
#![allow(dead_code)]
use super::vm_store::{RegisteredVm, Share, VmStore};
use crate::{
    error::{Error, Result},
    projects::Index,
    state::StateRoot,
    vm_registry::valid_vm_name,
    worktrees,
};
use lyra_runtime_core::unicode::casefold;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeSet, HashSet},
    fs,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    sync::Arc,
};

const SKILL_KEY: &str = "0000000000000001";
const SKILL_NAME: &str = ".lyra-skills";
const MAX_MOUNTS: usize = 128;
fn invalid() -> Error {
    Error::Invalid
}
fn stale() -> Error {
    Error::State("Mount authorization changed; reload before attaching")
}
fn limit() -> Error {
    Error::Project("Лимит маунтов VM")
}
fn replaced() -> Error {
    Error::Project("Worktree replaced")
}
fn text(v: &Value) -> Result<&str> {
    v.as_str().ok_or_else(invalid)
}
fn key(s: &str) -> Result<[u8; 16]> {
    s.as_bytes().try_into().map_err(|_| invalid())
}

#[derive(Clone, PartialEq, Eq)]
struct Checkout {
    /// Immutable lineage from the authoritative existing worktree registry;
    /// never synthesized from a guest path or supplied by the UI.
    id: String,
    logical: String,
    source: String,
    commit: String,
    share: Share,
}
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct MountCatalog {
    vm: String,
    base: Vec<Share>,
    worktrees: Vec<Checkout>,
    skills: bool,
}
impl MountCatalog {
    /// Order is the same as the existing FileServer: base shares in saved
    /// order, eligible worktree rows in the registry's order, then skills.
    pub(crate) fn shares(&self) -> impl Iterator<Item = &Share> {
        self.base
            .iter()
            .chain(self.worktrees.iter().map(|w| &w.share))
    }
    pub(crate) fn files_required(&self) -> bool {
        self.skills || !self.base.is_empty() || !self.worktrees.is_empty()
    }
    pub(crate) fn has_skills(&self) -> bool {
        self.skills
    }
    pub(crate) fn required_keys(&self) -> Result<Vec<[u8; 16]>> {
        let mut keys = self
            .base
            .iter()
            .map(|s| key(&s.key))
            .collect::<Result<Vec<_>>>()?;
        if self.skills {
            keys.push(key(SKILL_KEY)?);
        }
        Ok(keys)
    }
    pub(crate) fn optional_keys(&self) -> Result<Vec<[u8; 16]>> {
        self.worktrees.iter().map(|w| key(&w.share.key)).collect()
    }
    /// Exact public catalog rows only. No host paths, inode identity, relay
    /// username/profile, or worktree commit details are sent to a guest here.
    pub(crate) fn catalog_rows(&self) -> Vec<Value> {
        let mut rows = self
            .shares()
            .map(|s| {let mut row=json!({"key":s.key,"name":s.name,"writable":s.mode=="read-write"});if s.common(){row["common"]=json!(true);}row})
            .collect::<Vec<_>>();
        if self.skills {
            rows.push(json!({"key":SKILL_KEY,"name":SKILL_NAME,"writable":false}));
        }
        rows
    }
    pub(crate) fn base_keys(&self) -> Result<BTreeSet<[u8; 16]>> {
        self.base.iter().map(|s| key(&s.key)).collect()
    }
    pub(crate) fn share_keys(&self) -> Result<BTreeSet<[u8; 16]>> {
        self.shares().map(|s| key(&s.key)).collect()
    }
    fn validate(&self) -> Result<()> {
        if self.base.len() + self.worktrees.len() + usize::from(self.skills) > MAX_MOUNTS {
            return Err(limit());
        }
        let mut keys = HashSet::new();
        let mut names = HashSet::new();
        if self.skills {
            keys.insert(SKILL_KEY);
            names.insert(casefold(SKILL_NAME));
        }
        for share in self.shares() {
            if !keys.insert(share.key.as_str()) || !names.insert(casefold(&share.name)) {
                return Err(Error::Project(
                    "Duplicate project key or name in mount catalog",
                ));
            }
        }
        Ok(())
    }
    /// Reconstruct the existing ordinary file-channel's exact attached
    /// order, using only rows already authorized by this registry receipt.
    pub(crate) fn attached(&self, rows: &Value) -> Result<Self> {
        let rows = rows.as_array().ok_or_else(invalid)?;
        let mut attached = Self {
            vm: self.vm.clone(),
            base: self.base.clone(),
            worktrees: Vec::new(),
            skills: self.skills,
        };
        for row in rows {
            let chosen = self
                .worktrees
                .iter()
                .find(|w| w.share.saved() == row)
                .ok_or_else(stale)?;
            attached.worktrees.push(chosen.clone());
        }
        attached.validate()?;
        Ok(attached)
    }
    pub(crate) fn checkout_rows(&self) -> Vec<Value> {
        self.worktrees
            .iter()
            .map(|w| w.share.saved().clone())
            .collect()
    }
    /// Newly authorized registry entries are not yet attached. Existing
    /// attached rows must still match exactly; no silent projection or
    /// substitution of a revoked checkout/base.
    pub(crate) fn check_attached(&self, attached: &MountCatalog) -> Result<()> {
        if self.vm != attached.vm || self.skills != attached.skills || self.base != attached.base {
            return Err(stale());
        }
        for old in &attached.worktrees {
            if !self.worktrees.iter().any(|w| w == old) {
                return Err(stale());
            }
        }
        Ok(())
    }
    /// Narrow dynamic planning only, not a catalog mutation. The actual
    /// attached catalog comes from the resource owner; current authoritative
    /// capture may include other registered (but not attached) checkouts.
    /// Require the logical base's already verified mount, healthy file
    /// worker, exact previous authorization and no change of existing rows.
    pub(crate) fn prepare_dynamic(
        &self,
        attached: &MountCatalog,
        requested: &str,
        verified: &BTreeSet<[u8; 16]>,
        files_healthy: bool,
    ) -> Result<DynamicMountPlan> {
        if !files_healthy {
            return Err(Error::Project("Файловый канал недоступен"));
        }
        self.check_attached(attached)?;
        let chosen = self
            .worktrees
            .iter()
            .find(|w| w.share.key == requested)
            .ok_or(Error::Project("Unknown or unauthorized worktree"))?;
        if !verified.contains(&key(&chosen.logical)?) {
            return Err(Error::Project("Исходный проект не смонтирован"));
        }
        let mut resulting = attached.clone();
        let addition = if attached.worktrees.iter().any(|w| w == chosen) {
            None
        } else {
            resulting.worktrees.push(chosen.clone());
            resulting.validate()?;
            Some(chosen.share.clone())
        };
        Ok(DynamicMountPlan {
            resulting,
            addition,
        })
    }
}
/// Carries only an already-approved worktree addition and the resulting
/// metadata. Integration must revalidate the MountReceipt and exact resource
/// ownership at claim/attach, not execute a path received from this view.
pub(crate) struct DynamicMountPlan {
    pub(crate) resulting: MountCatalog,
    pub(crate) addition: Option<Share>,
}

struct Snapshot {
    projects: Option<Vec<u8>>,
    worktrees: Option<Vec<u8>>,
}
impl Snapshot {
    fn read(state: &StateRoot) -> Result<Self> {
        state.verify()?;
        Ok(Self {
            projects: state.read("projects.json")?,
            worktrees: state.read("worktrees.json")?,
        })
    }
    fn check(&self, state: &StateRoot) -> Result<()> {
        let now = Self::read(state)?;
        if now.projects != self.projects || now.worktrees != self.worktrees {
            return Err(stale());
        }
        Ok(())
    }
}

/// One authority and exact project/worktree registry receipt. Retained
/// private settings bytes are not Debug/Serialize or sent over the guest wire.
pub(crate) struct MountReceipt {
    root: Arc<StateRoot>,
    home: PathBuf,
    snapshot: Snapshot,
    catalog: MountCatalog,
}
impl MountReceipt {
    pub(crate) fn capture(store: &VmStore, vm: &str, base: &[Share], home: &Path) -> Result<Self> {
        if !valid_vm_name(vm) || home.canonicalize()? != home {
            return Err(invalid());
        }
        let state = &store.state;
        let snapshot = Snapshot::read(state)?;
        store.checked_shares(base, true)?;
        let index = Index::load(state, home)?;
        let rows = worktrees::load(state)?;
        let catalog = derive(state, vm, base, &index, &rows, store.fixture_skills())?;
        snapshot.check(state)?;
        Ok(Self {
            root: state.clone(),
            home: home.to_owned(),
            snapshot,
            catalog,
        })
    }
    pub(crate) fn catalog(&self) -> &MountCatalog {
        &self.catalog
    }
    /// Re-open from the same authoritative StateRoot and re-check every
    /// pinned project and registered checkout before effectful attachment.
    /// No automatic retry or updated authority substitution.
    pub(crate) fn revalidate(&self, store: &VmStore) -> Result<()> {
        if !Arc::ptr_eq(&self.root, &store.state) || self.catalog.skills != store.fixture_skills() {
            return Err(stale());
        }
        self.snapshot.check(&store.state)?;
        store.checked_shares(&self.catalog.base, true)?;
        let index = Index::load(&store.state, &self.home)?;
        let rows = worktrees::load(&store.state)?;
        let actual = derive(
            &store.state,
            &self.catalog.vm,
            &self.catalog.base,
            &index,
            &rows,
            self.catalog.skills,
        )?;
        self.snapshot.check(&store.state)?;
        if actual != self.catalog {
            return Err(stale());
        }
        Ok(())
    }
}

/// Stopped launch admission with complete VM record CAS plus the exact
/// mount receipt. No QEMU argument choice or content-policy substitute.
pub(crate) struct LaunchMountPlan {
    record: RegisteredVm,
    mounts: MountReceipt,
    #[cfg(test)]
    task_plan_id: Arc<()>,
}
impl LaunchMountPlan {
    pub(crate) fn capture(store: &VmStore, record: &RegisteredVm, home: &Path) -> Result<Self> {
        let record = store.verify_record(record)?;
        let mounts = MountReceipt::capture(store, &record.name, &record.shares, home)?;
        store.verify_record(&record)?;
        Ok(Self {
            record,
            mounts,
            #[cfg(test)]
            task_plan_id: Arc::new(()),
        })
    }
    /// Exact post-CAS mount receipt for a running owner generation. The
    /// caller has already reconciled the changed saved rows and checked
    /// unchanged QEMU-owned disk and unrelated metadata.
    pub(crate) fn capture_running(store:&VmStore,record:RegisteredVm)->Result<Self>{
        store.verify_live_mount_record(&record)?;
        let mounts=MountReceipt::capture(store,&record.name,&record.shares,store.home())?;
        store.verify_live_mount_record(&record)?;
        Ok(Self{record,mounts,#[cfg(test)]task_plan_id:Arc::new(())})
    }
    pub(crate) fn record(&self) -> &RegisteredVm {
        &self.record
    }
    pub(crate) fn catalog(&self) -> &MountCatalog {
        self.mounts.catalog()
    }
    pub(crate) fn revalidate(&self, store: &VmStore) -> Result<()> {
        store.verify_record(&self.record)?;
        self.mounts.revalidate(store)?;
        store.verify_record(&self.record)?;
        Ok(())
    }
    /// Before resuming a freshly spawned paused QEMU, verify the original
    /// exact receipt without re-opening its locked disk.
    pub(crate) fn revalidate_paused(&self, store: &VmStore) -> Result<()> {
        store.verify_live_mount_record(&self.record)?;
        self.mounts.revalidate(store)?;
        store.verify_live_mount_record(&self.record)
    }
    /// Update the cached record only after the VmStore's exact live SSH
    /// effect reconciliation, preserving the original mount authorization.
    pub(crate) fn accept_live_metadata(
        &mut self,
        store: &VmStore,
        next: &RegisteredVm,
    ) -> Result<()> {
        if next.name != self.record.name
            || next.dir != self.record.dir
            || next.shares != self.record.shares
            || next.revision != self.record.revision
        {
            return Err(stale());
        }
        self.verify_attached(store)?;
        store.verify_live_mount_record(next)?;
        self.record = next.clone();
        Ok(())
    }
    /// For an existing live generation, unrelated registry additions do not
    /// acquire attachments. Re-check the saved VM mount record and current
    /// approved catalog, retaining only the original attached authority.
    /// Must be called under the exact LivePool + Registry owner guard.
    pub(crate) fn verify_attached(&self, store: &VmStore) -> Result<()> {
        store.verify_live_mount_record(&self.record)?;
        let current =
            MountReceipt::capture(store, &self.record.name, &self.record.shares, store.home())?;
        current.catalog().check_attached(self.catalog())?;
        store.verify_live_mount_record(&self.record)
    }
}
pub(crate) fn registered_checkout(
    state: &StateRoot,
    id: &str,
    row: &Value,
) -> Result<(String, [u64; 2], PathBuf)> {
    // worktrees::load validated exact row shape, name prefix, bounded registry,
    // immutable lineage, VM list and identity type before this function.
    let name = text(&row["name"])?;
    if !name.starts_with(&format!("lyra-wt-{id}-")) || name.contains(['/', '\\']) {
        return Err(replaced());
    }
    let identity = [
        row["identity"][0].as_u64().ok_or_else(replaced)?,
        row["identity"][1].as_u64().ok_or_else(replaced)?,
    ];
    state.check_worktree(name, identity)?;
    let path = state.path().join("worktrees").join(name);
    let st = fs::symlink_metadata(&path)?;
    if !st.is_dir()
        || st.file_type().is_symlink()
        || [st.dev(), st.ino()] != identity
        || path.canonicalize()? != path
    {
        return Err(replaced());
    }
    let key = crate::hex(&Sha256::digest(path.as_os_str().as_bytes())[..8]);
    // Reject invalid basename/UTF8 even for a revoked logical checkout, as
    // old for_vm() resolved every assigned Project before filtering bases.
    Share::from_saved(
        json!({"key":key,"path":path.to_str().ok_or_else(invalid)?,"device":identity[0],"inode":identity[1]}),
    )?;
    Ok((key, identity, path))
}
fn derive(
    state: &StateRoot,
    vm: &str,
    base: &[Share],
    index: &Index,
    rows: &Map<String, Value>,
    skills: bool,
) -> Result<MountCatalog> {
    // Every ordinary approved base also remains in the current authoritative
    // project index with exact path and inode. No ordinary private-root
    // admission; VmStore checked_shares is the existing protected-root gate.
    for share in base {
        if !index.projects.iter().any(|p| {
            p.key == share.key && Path::new(&p.root) == share.path && p.identity == share.identity
        }) {
            return Err(Error::Project("Папка исключена из пула проектов"));
        }
    }
    let mut checkouts = Vec::new();
    for (id, row) in rows {
        if !row["vms"]
            .as_array()
            .ok_or_else(invalid)?
            .iter()
            .any(|v| v.as_str() == Some(vm))
        {
            continue;
        }
        let (checkout_key, identity, path) = registered_checkout(state, id, row)?;
        let logical = text(&row["project"])?;
        // Revocation of the logical project's mount disallows its checkout.
        // Match the exact registered base path and inode, not only a key.
        let Some(original) = index.projects.iter().find(|p| p.key == logical) else {
            continue;
        };
        let Some(base) = base.iter().find(|s| {
            s.key == logical
                && s.path == Path::new(&original.root)
                && s.identity == original.identity
        }) else {
            continue;
        };
        let share = Share::from_saved(
            json!({"key":checkout_key,"path":path.to_str().ok_or_else(invalid)?,"device":identity[0],"inode":identity[1],
            "mode":base.mode,"filters":base.public()["filters"]}),
        )?;
        checkouts.push(Checkout {
            id: id.clone(),
            logical: logical.into(),
            source: text(&row["source"])?.into(),
            commit: text(&row["commit"])?.into(),
            share,
        });
    }
    let catalog = MountCatalog {
        vm: vm.into(),
        base: base.to_vec(),
        worktrees: checkouts,
        skills,
    };
    catalog.validate()?;
    Ok(catalog)
}
/// Match actual retained ordinary FileServer rows to the saved VM base and
/// exact registered checkout lineage. This is observation only, never a new
/// mount admission; existing attachment transactions remain unchanged.
pub(crate) fn observed_attached(
    state: &StateRoot,
    vm: &str,
    base: &[Share],
    skills: bool,
    rows: &[Value],
) -> Result<MountCatalog> {
    if rows.len() < base.len() || rows.len() + usize::from(skills) > MAX_MOUNTS {
        return Err(stale());
    }
    for (row, share) in rows.iter().zip(base) {
        if row != share.saved() {
            return Err(stale());
        }
    }
    let mut catalog = MountCatalog {
        vm: vm.into(),
        base: base.to_vec(),
        worktrees: vec![],
        skills,
    };
    if rows.len() > base.len() {
        let before = state.read("worktrees.json")?;
        let registered = worktrees::load(state)?;
        for actual in &rows[base.len()..] {
            let observed = Share::from_saved(actual.clone())?;
            let mut candidates = registered.iter().filter(|(_, r)| {
                r["name"].as_str() == Some(observed.name.as_str())
                    && r["vms"]
                        .as_array()
                        .is_some_and(|v| v.iter().any(|n| n.as_str() == Some(vm)))
            });
            let (id, row) = candidates.next().ok_or_else(stale)?;
            if candidates.next().is_some() {
                return Err(stale());
            }
            let (key, identity, path) = registered_checkout(state, id, row)?;
            let logical = text(&row["project"])?;
            let origin = base.iter().find(|s| s.key == logical).ok_or_else(stale)?;
            let share = Share::from_saved(
                json!({"key":key,"path":path.to_str().ok_or_else(invalid)?,"device":identity[0],"inode":identity[1],"mode":origin.mode,"filters":origin.public()["filters"]}),
            )?;
            if share.saved() != actual {
                return Err(stale());
            }
            catalog.worktrees.push(Checkout {
                id: id.clone(),
                logical: logical.into(),
                source: text(&row["source"])?.into(),
                commit: text(&row["commit"])?.into(),
                share,
            });
        }
        if state.read("worktrees.json")? != before {
            return Err(stale());
        }
    }
    catalog.validate()?;
    Ok(catalog)
}

#[cfg(test)]
pub(crate) fn observation_test_catalog() -> MountCatalog {
    let share = |key: &str, path: &str| {
        Share::from_saved(json!({"key":key,"path":path,"device":1,"inode":2})).unwrap()
    };
    let catalog = MountCatalog {
        vm: "lyra-qemu-test".into(),
        base: vec![
            share("aaaaaaaaaaaaaaaa", "/synthetic/a"),
            share("bbbbbbbbbbbbbbbb", "/synthetic/b"),
        ],
        worktrees: vec![Checkout {
            id: "1".repeat(32),
            logical: "aaaaaaaaaaaaaaaa".into(),
            source: "aaaaaaaaaaaaaaaa".into(),
            commit: "2".repeat(40),
            share: share("cccccccccccccccc", "/synthetic/checkout"),
        }],
        skills: true,
    };
    catalog.validate().unwrap();
    catalog
}
pub(crate) mod revocation;
#[cfg(all(test, unix))]
pub(crate) mod task_checkout;

#[cfg(test)]
mod tests;
