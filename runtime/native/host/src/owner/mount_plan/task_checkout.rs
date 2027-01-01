//! Read-only route facts for an already-known job. These are private local
//! observations, not a capability, serialized SDK/guest input or a new mount.
//! All inputs must be observed under the same owner + registry guard before
//! an external status read and again before recording its result.
use super::{key, stale, Checkout, LaunchMountPlan, MountCatalog, MountReceipt, Share, VmStore};
use crate::{
    dispatch_jobs::RecordedSelection,
    error::Result,
    owner::{
        management_view::{BootView, FileChannel},
        vm_pool::{current_raw_ack, OwnerVmStatus},
    },
    state::StateRoot,
};
use std::{
    fs::{self, File, OpenOptions},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    sync::Arc,
};

/// Retained on attaching a local source session. Plan identity is neither
/// a guest identity nor a transferable authorization.
pub(in crate::owner) struct PlanPin(Arc<()>);
impl LaunchMountPlan {
    pub(in crate::owner) fn task_session_plan(&self) -> PlanPin {
        PlanPin(self.task_plan_id.clone())
    }
}
pub(in crate::owner) struct Attached<'a> {
    pub(in crate::owner) plan: &'a LaunchMountPlan,
    pub(in crate::owner) catalog: &'a MountCatalog, // exact resource-owned attached catalog
    pub(in crate::owner) status: &'a OwnerVmStatus,
    pub(in crate::owner) boot: &'a BootView,
    pub(in crate::owner) files: FileChannel,
    pub(in crate::owner) lost: bool,
    pub(in crate::owner) console_open: bool,
}
struct Pinned {
    share: Share,
    fd: File,
}
impl Pinned {
    fn open(share: &Share) -> Result<Self> {
        if share.path.canonicalize()? != share.path {
            return Err(stale());
        }
        let fd = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_CLOEXEC | libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(&share.path)?;
        let p = Self {
            share: share.clone(),
            fd,
        };
        p.check()?;
        Ok(p)
    }
    fn check(&self) -> Result<()> {
        let path = &self.share.path;
        let held = self.fd.metadata()?;
        let named = fs::symlink_metadata(path)?;
        if path.canonicalize()? != *path
            || !held.is_dir()
            || !named.is_dir()
            || self.share.identity != [held.dev(), held.ino()]
            || self.share.identity != [named.dev(), named.ino()]
        {
            return Err(stale());
        }
        Ok(())
    }
    fn same(&self, other: &Self) -> Result<()> {
        self.check()?;
        other.check()?;
        if self.share != other.share {
            return Err(stale());
        }
        Ok(())
    }
}
/// Owns pins only, never raw project contents. Each re-observation derives
/// the selected checkout again, not from metadata embedded in this stamp.
pub(in crate::owner) struct Side {
    plan_id: Arc<()>,
    state: Arc<StateRoot>,
    vm: String,
    vm_dir: (u64, u64),
    revision: String,
    logical: Pinned,
    checkout: Pinned,
    lineage: Option<Checkout>,
    guest_checkout: String,
}
impl Side {
    pub(in crate::owner) fn observe(
        store: &VmStore,
        now: Attached<'_>,
        expected_vm: &str,
        selected_key: &str,
    ) -> Result<Self> {
        let plan = now.plan;
        let record = plan.record();
        if !Arc::ptr_eq(&plan.mounts.root, &store.state)
            || record.name != expected_vm
            || now.catalog.vm != record.name
            || now.catalog.base != plan.catalog().base
            || now.catalog.skills != plan.catalog().skills
        {
            return Err(stale());
        }
        let revision = record.revision.as_ref().ok_or_else(stale)?;
        // Current authorization may include a new worktree not actually
        // attached by this generation. Never select from that larger set.
        // Old launch catalog may conservatively deny a retired mount; don't
        // manufacture an empty catalog when a read or identity check fails.
        store.verify_live_mount_record(record)?;
        let current = MountReceipt::capture(store, &record.name, &record.shares, store.home())?;
        current.catalog().check_attached(plan.catalog())?;
        current.catalog().check_attached(now.catalog)?;
        let checkout = now
            .catalog
            .shares()
            .find(|s| s.key == selected_key)
            .ok_or_else(stale)?;
        let lineage = now
            .catalog
            .worktrees
            .iter()
            .find(|w| w.share.key == selected_key);
        let logical_key = lineage.map_or(selected_key, |w| w.logical.as_str());
        let logical = now
            .catalog
            .base
            .iter()
            .find(|s| s.key == logical_key)
            .ok_or_else(stale)?;
        let verified = |key: &[u8; 16]| {
            current_raw_ack(
                now.status,
                now.boot,
                key,
                now.lost,
                now.console_open,
                now.files == FileChannel::Healthy,
            )
        };
        if !verified(&key(&logical.key)?) || !verified(&key(&checkout.key)?) {
            return Err(stale());
        }
        let out = Self {
            plan_id: plan.task_plan_id.clone(),
            state: store.state.clone(),
            vm: record.name.clone(),
            vm_dir: record.dir,
            revision: revision.clone(),
            logical: Pinned::open(logical)?,
            checkout: Pinned::open(checkout)?,
            lineage: lineage.cloned(),
            guest_checkout: crate::projects::existing_guest_target(
                &checkout.path,
                store.home(),
                &checkout.key,
                checkout.identity,
            )?,
        };
        current.revalidate(store)?;
        store.verify_live_mount_record(record)?;
        Ok(out)
    }

    fn same(&self, other: &Self) -> Result<()> {
        if !Arc::ptr_eq(&self.plan_id, &other.plan_id)
            || !Arc::ptr_eq(&self.state, &other.state)
            || self.guest_checkout != other.guest_checkout
            || self.vm != other.vm
            || self.vm_dir != other.vm_dir
            || self.revision != other.revision
            || self.lineage != other.lineage
        {
            return Err(stale());
        }
        self.logical.same(&other.logical)?;
        self.checkout.same(&other.checkout)
    }
}
pub(in crate::owner) struct Pair {
    source: Side,
    target: Side,
}
impl Pair {
    pub(in crate::owner) fn bind(
        sel: &RecordedSelection<'_>,
        source: Side,
        target: Side,
    ) -> Result<Self> {
        // Read access may differ by VM. The old and new modes and filters
        // must, however, match on each individual VM at confirmation.
        let a = &source.logical.share;
        let b = &target.logical.share;
        if source.vm != sel.source
            || target.vm != sel.target
            || source.checkout.share.key != sel.project
            || target.checkout.share.key != sel.checkout
            || !Arc::ptr_eq(&source.state, &target.state)
            || a.key != b.key
            || a.path != b.path
            || a.identity != b.identity
            || (source.vm == target.vm) != Arc::ptr_eq(&source.plan_id, &target.plan_id)
        {
            return Err(stale());
        }
        Ok(Self { source, target })
    }
    pub(in crate::owner) fn confirm(&self, current: &Self) -> Result<()> {
        self.source.same(&current.source)?;
        self.target.same(&current.target)
    }
    pub(in crate::owner) fn paths(
        &self,
        current: &Arc<StateRoot>,
        source_plan: &PlanPin,
        sel: &RecordedSelection<'_>,
    ) -> Result<(String, String)> {
        if !Arc::ptr_eq(&self.source.state, current)
            || !Arc::ptr_eq(&self.target.state, current)
            || !Arc::ptr_eq(&source_plan.0, &self.source.plan_id)
            || self.source.vm != sel.source
            || self.target.vm != sel.target
            || self.source.checkout.share.key != sel.project
            || self.target.checkout.share.key != sel.checkout
        {
            return Err(stale());
        }
        Ok((
            self.source.guest_checkout.clone(),
            self.target.guest_checkout.clone(),
        ))
    }
}
