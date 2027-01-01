//! Isolated staged dynamic RAW mount authority prerequisite. Reuse an
//! existing complete validated MountReceipt; a failed/ambiguous capture or
//! changed base/VM/skill scope is fatal, never interpreted as an empty
//! registry. No action authorization or new project path is created.
use super::{key, stale, MountCatalog, MountReceipt, VmStore};
use crate::error::Result;

pub(crate) struct RetainedMountReceipt {
    current: MountReceipt,
    previous: MountCatalog,
    resulting: MountCatalog,
    retired: Vec<[u8; 16]>,
}
impl MountReceipt {
    /// Call only after checking the exact owned live VM generation, saved
    /// mount record/revision and pinned private fixture descriptors. The
    /// shared registry gate must protect the subsequent native core plan
    /// and publication. Existing raw-only mode; skills/mixed content remain
    /// unsupported. An unrelated newly authorized row is never attached.
    pub(crate) fn prepare_retirement(
        self,
        store: &VmStore,
        attached: &MountCatalog,
    ) -> Result<RetainedMountReceipt> {
        self.prepare_retirement_checked(store, attached, false)
    }
    /// Explicit paired fixture may retain the reserved skill mount as
    /// immutable required scope; it is never an optional retirement row.
    pub(crate) fn prepare_retirement_checked(
        self,
        store: &VmStore,
        attached: &MountCatalog,
        skills: bool,
    ) -> Result<RetainedMountReceipt> {
        self.revalidate(store)?;
        let active = self.catalog();
        if (!attached.worktrees.is_empty() && self.snapshot.worktrees.is_none())
            || active.vm != attached.vm
            || active.base != attached.base
            || active.base.is_empty()
            || active.skills != skills
            || attached.skills != skills
        {
            return Err(stale());
        }
        let mut resulting = attached.clone();
        let mut retired = Vec::new();
        resulting.worktrees.retain(|old| {
            let retain = active.worktrees.iter().any(|now| now == old);
            if !retain {
                // The old key itself is validated by MountCatalog and is
                // never remapped even if a different authoritative row now
                // uses that key. Core PreparedRetirement checks exact rows.
                retired.push(old.share.key.clone());
            }
            retain
        });
        let retired = retired
            .iter()
            .map(|name| key(name))
            .collect::<Result<_>>()?;
        resulting.validate()?;
        active.check_attached(&resulting)?;
        self.revalidate(store)?;
        Ok(RetainedMountReceipt {
            current: self,
            previous: attached.clone(),
            resulting,
            retired,
        })
    }
}
impl RetainedMountReceipt {
    pub(crate) fn catalog(&self) -> &MountCatalog {
        &self.resulting
    }
    pub(crate) fn retired(&self) -> &[[u8; 16]] {
        &self.retired
    }
    /// Consume the exact receipt once, after preparing the core table
    /// retirement. Caller again verifies the exact live record/generation
    /// and private fixture, uses this resulting attached catalog, then
    /// publishes the already prepared native slot tombstones. Any failure
    /// closes the affected channel, never replays with another snapshot.
    pub(crate) fn consume(self, store: &VmStore, attached: &MountCatalog) -> Result<MountCatalog> {
        if attached != &self.previous {
            return Err(stale());
        }
        self.current.revalidate(store)?;
        self.current.catalog().check_attached(&self.resulting)?;
        Ok(self.resulting)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        projects::{ascii_pretty, Index},
        state::StateRoot,
        worktrees,
    };
    use serde_json::{json, Value};
    use sha2::{Digest, Sha256};
    use std::{
        fs,
        os::unix::{
            ffi::OsStrExt,
            fs::{DirBuilderExt, MetadataExt},
        },
        path::{Path, PathBuf},
        sync::Arc,
    };
    const VM: &str = "lyra-qemu-test";
    const OTHER: &str = "lyra-qemu-other";
    struct Fixture {
        temp: PathBuf,
        home: PathBuf,
        state: Arc<StateRoot>,
        store: VmStore,
        index: Index,
        logical: String,
    }
    impl Fixture {
        fn new() -> Self {
            let mut r = [0u8; 16];
            getrandom::getrandom(&mut r).unwrap();
            let temp = std::env::temp_dir()
                .canonicalize()
                .unwrap()
                .join(format!("lyra-mount-retire-{}", crate::hex(&r)));
            let private = |p: &Path| fs::DirBuilder::new().mode(0o700).create(p).unwrap();
            private(&temp);
            let state = temp.join("state");
            let home = temp.join("home");
            let source = temp.join("source");
            let base = temp.join("project");
            for p in [&state, &home, &source, &base, &state.join("worktrees")] {
                private(p);
            }
            let state = Arc::new(StateRoot::open(&state, &source, &home).unwrap());
            let mut index = Index::load(&state, &home).unwrap();
            let logical = index
                .add(&state, &home, state.path(), base.to_str().unwrap())
                .unwrap();
            let store =
                VmStore::new(state.clone(), home.clone(), vec![source], false, false).unwrap();
            Self {
                temp,
                home,
                state,
                store,
                index,
                logical,
            }
        }
        fn base(&self) -> Vec<super::super::Share> {
            self.store.approve_shares(&json!([{"key":self.logical,"mode":"read-write","filters":{"gitignore":false,"lyraignore":true,"private":true}}])).unwrap()
        }
        fn capture(&self, vm: &str) -> Result<MountReceipt> {
            MountReceipt::capture(&self.store, vm, &self.base(), &self.home)
        }
        fn add(&self, id: &str, vm: &str) -> String {
            let project = self
                .index
                .projects
                .iter()
                .find(|p| p.key == self.logical)
                .unwrap();
            let name = format!("lyra-wt-{id}-{}", project.name);
            let path = self.state.path().join("worktrees").join(&name);
            fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
            let st = fs::metadata(&path).unwrap();
            let row = json!({"project":self.logical,"source":self.logical,"name":name,"commit":"a".repeat(40),"identity":[st.dev(),st.ino()],"vms":[vm]});
            worktrees::update(
                &self.state,
                id,
                vm,
                &serde_json::to_vec(&row).unwrap(),
                true,
            )
            .unwrap();
            crate::hex(&Sha256::digest(path.as_os_str().as_bytes())[..8])
        }
        fn remove_assignment(&self, id: &str) {
            let raw = self.state.read("worktrees.json").unwrap().unwrap();
            let mut rows = worktrees::load(&self.state).unwrap();
            rows.get_mut(id).unwrap()["vms"] = json!([]);
            self.state
                .publish_worktrees(Some(&raw), &ascii_pretty(&Value::Object(rows)).unwrap())
                .unwrap();
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.temp);
        }
    }
    #[test]
    fn current_exact_receipt_removes_only_revoked_attached_checkout_not_other_vm_or_new() {
        let f = Fixture::new();
        let base = f.capture(VM).unwrap();
        let a = f.add(&"1".repeat(32), VM);
        let b = f.add(&"2".repeat(32), VM);
        let c = f.add(&"3".repeat(32), OTHER);
        let all = f.capture(VM).unwrap();
        let verified = base.catalog().base_keys().unwrap();
        let one = all
            .catalog()
            .prepare_dynamic(base.catalog(), &a, &verified, true)
            .unwrap();
        let two = all
            .catalog()
            .prepare_dynamic(&one.resulting, &b, &verified, true)
            .unwrap();
        let other = f.capture(OTHER).unwrap();
        assert_eq!(
            other.catalog().optional_keys().unwrap(),
            vec![key(&c).unwrap()]
        );
        let d = f.add(&"4".repeat(32), VM);
        f.remove_assignment(&"1".repeat(32));
        let plan = f
            .capture(VM)
            .unwrap()
            .prepare_retirement(&f.store, &two.resulting)
            .unwrap();
        assert_eq!(plan.retired(), &[key(&a).unwrap()]);
        assert_eq!(
            plan.catalog().optional_keys().unwrap(),
            vec![key(&b).unwrap()]
        );
        assert!(!plan
            .catalog()
            .share_keys()
            .unwrap()
            .contains(&key(&d).unwrap()));
        assert!(f
            .capture(OTHER)
            .unwrap()
            .prepare_retirement(&f.store, &two.resulting)
            .is_err());
        let keep = plan.consume(&f.store, &two.resulting).unwrap();
        assert_eq!(keep.optional_keys().unwrap(), vec![key(&b).unwrap()]);
        assert!(other.revalidate(&f.store).is_err());
        assert_eq!(
            f.capture(OTHER).unwrap().catalog().optional_keys().unwrap(),
            vec![key(&c).unwrap()]
        );
    }
    #[test]
    fn stale_snapshot_or_base_scope_is_not_per_mount_grant() {
        let f = Fixture::new();
        let a = f.add(&"1".repeat(32), VM);
        let attached = f.capture(VM).unwrap();
        f.remove_assignment(&"1".repeat(32));
        let plan = f
            .capture(VM)
            .unwrap()
            .prepare_retirement(&f.store, attached.catalog())
            .unwrap();
        assert_eq!(plan.retired(), &[key(&a).unwrap()]);
        f.add(&"2".repeat(32), VM);
        assert!(plan.consume(&f.store, attached.catalog()).is_err());
        let empty = MountReceipt::capture(&f.store, VM, &[], &f.home).unwrap();
        assert!(empty
            .prepare_retirement(&f.store, attached.catalog())
            .is_err());
    }
    #[test]
    fn lost_whole_registry_is_fatal_but_valid_empty_snapshot_can_retire() {
        let f = Fixture::new();
        let a = f.add(&"1".repeat(32), VM);
        let attached = f.capture(VM).unwrap();
        let raw = f.state.read("worktrees.json").unwrap().unwrap();
        fs::remove_file(f.state.path().join("worktrees.json")).unwrap();
        assert!(f
            .capture(VM)
            .unwrap()
            .prepare_retirement(&f.store, attached.catalog())
            .is_err());
        // An explicitly published valid empty registry is authoritative,
        // unlike disappearance of persisted state after an attached mount.
        f.state.publish_worktrees(None, &raw).unwrap();
        f.state.publish_worktrees(Some(&raw), b"{}").unwrap();
        let plan = f
            .capture(VM)
            .unwrap()
            .prepare_retirement(&f.store, attached.catalog())
            .unwrap();
        assert_eq!(plan.retired(), &[key(&a).unwrap()]);
        let kept = plan.consume(&f.store, attached.catalog()).unwrap();
        assert!(kept.optional_keys().unwrap().is_empty());
    }
}
