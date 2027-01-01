//! Unregistered direct owner composition prerequisite (synthetic only).
//! This module belongs inside vm_store: only that domain may compare all
//! raw/private record fields. It is not a second store, transaction writer,
//! gate, resource owner, launcher or RPC. Existing exclusive live owner
//! admission and retained QMP/SSH/gateway capabilities are mandatory.
//!
//! The only accepted changes are an already-ACKed SSH bootstrap receipt
//! (typed VmStore::reconcile_live_ssh) and an already-ACKed local fixture
//! network CAS. A caller must bind generation to the exact unreaped
//! Registry Child and both resources to the same StateRoot. Existing
//! network Transaction owns disable/re-enable; this helper never enables.
#![allow(dead_code)]

use super::{Hardware, Network, RegisteredVm, VmStore};
use crate::error::{Error, Result};
use lyra_runtime_core::vm_lifecycle::{self, Device};

fn stale() -> Error {
    Error::State("Combined resource receipt changed; stop this generation")
}

/// Include typed derived fields as well as the existing raw admission
/// receipt. An in-memory mutation must not silently bypass a raw CAS check.
pub(crate) fn exact(a: &RegisteredVm, b: &RegisteredVm) -> bool {
    a.same(b)
        && a.hardware == b.hardware
        && a.network == b.network
        && a.shares == b.shares
        && a.manifest == b.manifest
        && a.geometry.as_ref().map(|g| g.allocated) == b.geometry.as_ref().map(|g| g.allocated)
}

fn eligible_network(n: &Network) -> bool {
    if n.kind != super::NetworkKind::Socks5 {
        return false;
    }
    let Some((host, port)) = n.endpoint.as_ref() else {
        return false;
    };
    host == "127.0.0.1"
        && *port != 0
        // Exact credential-free canonical local profile. The integration
        // ALSO checks retained FixtureProfiles::id_for, with its StateRoot
        // identity, before creating these receipts. No arbitrary endpoint.
        && n.raw == serde_json::json!({"socks5":format!("127.0.0.1:{port}")})
}
/// Explicit native raw fixture scopes only. Single retains the previous
/// exact one RW project; Pair requires exactly two independent fixed
/// roots with distinct identity and one RW/one RO. Captured under the
/// disposable owner guard, never a caller-selected content policy.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RawSet {
    Single,
    Pair,
    PairSkills,
}
impl RawSet {
    fn expected(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Single => &[("project", "read-write")],
            Self::Pair | Self::PairSkills => {
                &[("project-rw", "read-write"), ("project-ro", "read-only")]
            }
        }
    }
    fn has_skills(self) -> bool {
        self == Self::PairSkills
    }
    fn check_rows(self, store: &VmStore, shares: &[super::Share]) -> Result<()> {
        use std::{collections::HashSet, os::unix::fs::MetadataExt};
        if store.fixture_skills() != self.has_skills() || shares.len() != self.expected().len() {
            return Err(stale());
        }
        let parent = store.state.path().parent().ok_or_else(stale)?;
        let mut keys = HashSet::new();
        let mut roots = HashSet::new();
        for (leaf, mode) in self.expected() {
            let path = parent.join(leaf);
            let mut rows = shares.iter().filter(|s| s.path == path);
            let share = rows.next().ok_or_else(stale)?;
            let m = std::fs::symlink_metadata(&path)?;
            if rows.next().is_some()
                || share.mode != *mode
                || !keys.insert(&share.key)
                || !roots.insert(share.identity)
                || path.canonicalize()? != path
                || !m.is_dir()
                || m.uid() != unsafe { libc::geteuid() }
                || m.mode() & 0o077 != 0
                || share.identity != [m.dev(), m.ino()]
            {
                return Err(stale());
            }
        }
        Ok(())
    }
}
/// Retain the exact receipt issued by the sole existing skill writer.
/// Only a successful checked transition replaces it, never a reread.
pub(crate) struct CombinedSkillAuthority {
    state: std::sync::Arc<crate::state::StateRoot>,
    stamp: crate::state::FixtureSkillStamp,
    receipt: std::sync::Mutex<crate::state::FixtureSkillReceipt>,
}
impl CombinedSkillAuthority {
    pub(crate) fn new(
        state: std::sync::Arc<crate::state::StateRoot>,
        stamp: crate::state::FixtureSkillStamp,
        receipt: crate::state::FixtureSkillReceipt,
    ) -> Result<std::sync::Arc<Self>> {
        if !receipt.present() {
            return Err(stale());
        }
        state.fixture_skill_revalidate(&stamp, &receipt)?;
        Ok(std::sync::Arc::new(Self {
            state,
            stamp,
            receipt: std::sync::Mutex::new(receipt),
        }))
    }
    pub(in crate::owner) fn check(&self, store: &VmStore) -> Result<()> {
        let expected = self.receipt.lock().map_err(|_| stale())?;
        if !std::sync::Arc::ptr_eq(&self.state, &store.state) || !expected.present() {
            return Err(stale());
        }
        self.state.fixture_skill_revalidate(&self.stamp, &expected)
    }
    pub(crate) fn transition(
        &self,
        state: &std::sync::Arc<crate::state::StateRoot>,
        action: &str,
    ) -> Result<serde_json::Value> {
        if !std::sync::Arc::ptr_eq(&self.state, state) {
            return Err(stale());
        }
        let mut expected = self.receipt.lock().map_err(|_| stale())?;
        self.state
            .fixture_skill_revalidate(&self.stamp, &expected)?;
        let (value, committed) =
            self.state
                .fixture_skill_action_checked(&self.stamp, action, &expected)?;
        *expected = committed;
        Ok(value)
    }
}
/// Both live resources retain the same sealed receipt; complete ordered
/// rows, raw bytes and revision are exact, not a subset of accepted keys.
pub(crate) struct RawFixtureReceipt {
    state: std::sync::Arc<crate::state::StateRoot>,
    name: String,
    dir: (u64, u64),
    set: RawSet,
    shares: Vec<super::Share>,
    raw_shares: Option<Vec<u8>>,
    revision: String,
    skill: Option<std::sync::Arc<CombinedSkillAuthority>>,
}
impl RawFixtureReceipt {
    pub(crate) fn capture(
        guard: &crate::qmp_registry::DirectSupervisor,
        store: &VmStore,
        requested: &RegisteredVm,
    ) -> Result<std::sync::Arc<Self>> {
        Self::capture_set(guard, store, requested, RawSet::Single, None)
    }
    pub(crate) fn capture_pair(
        guard: &crate::qmp_registry::DirectSupervisor,
        store: &VmStore,
        requested: &RegisteredVm,
    ) -> Result<std::sync::Arc<Self>> {
        Self::capture_set(guard, store, requested, RawSet::Pair, None)
    }
    pub(crate) fn check_pair_rows(store: &VmStore, shares: &[super::Share]) -> Result<()> {
        (if store.fixture_skills() {
            RawSet::PairSkills
        } else {
            RawSet::Pair
        })
        .check_rows(store, shares)
    }
    pub(crate) fn capture_pair_skills(
        guard: &crate::qmp_registry::DirectSupervisor,
        store: &VmStore,
        requested: &RegisteredVm,
        skill: std::sync::Arc<CombinedSkillAuthority>,
    ) -> Result<std::sync::Arc<Self>> {
        Self::capture_set(guard, store, requested, RawSet::PairSkills, Some(skill))
    }
    pub(crate) fn has_skills(&self) -> bool {
        self.set.has_skills()
    }
    fn capture_set(
        guard: &crate::qmp_registry::DirectSupervisor,
        store: &VmStore,
        requested: &RegisteredVm,
        set: RawSet,
        skill: Option<std::sync::Arc<CombinedSkillAuthority>>,
    ) -> Result<std::sync::Arc<Self>> {
        guard.verify(&store.state)?;
        if set.has_skills() != skill.is_some() {
            return Err(stale());
        }
        let r = store.verify_record(requested)?;
        set.check_rows(store, &r.shares)?;
        let receipt = std::sync::Arc::new(Self {
            state: store.state.clone(),
            name: r.name.clone(),
            dir: r.dir,
            set,
            shares: r.shares.clone(),
            raw_shares: r.raw_shares.clone(),
            revision: r.revision.clone().ok_or_else(stale)?,
            skill,
        });
        receipt.check(store, &r)?;
        let plan = crate::owner::mount_plan::LaunchMountPlan::capture(store, &r, store.home())?;
        if !plan.catalog().files_required()
            || plan.catalog().has_skills() != set.has_skills()
            || !plan.catalog().optional_keys()?.is_empty()
        {
            return Err(stale());
        }
        Ok(receipt)
    }
    fn matches(&self, r: &RegisteredVm) -> bool {
        r.name == self.name
            && r.dir == self.dir
            && r.shares == self.shares
            && r.raw_shares == self.raw_shares
            && r.revision.as_deref() == Some(self.revision.as_str())
    }
    pub(crate) fn check(&self, store: &VmStore, r: &RegisteredVm) -> Result<()> {
        if !std::sync::Arc::ptr_eq(&self.state, &store.state) || !self.matches(r) {
            return Err(stale());
        }
        self.set.check_rows(store, &r.shares)?;
        if let Some(skill) = &self.skill {
            skill.check(store)?;
        } else if self.has_skills() {
            return Err(stale());
        }
        store.verify_live_mount_record(r)
    }
}
pub(crate) fn eligible(r: &RegisteredVm, raw: Option<&RawFixtureReceipt>) -> bool {
    r.hardware.ssh
        && r.ssh_port.is_some_and(|p| p != 0)
        && !r.hardware.bridge
        && raw.map_or_else(|| r.shares.is_empty(), |scope| scope.matches(r))
        && r.hardware.region == "utc"
        && r.hardware.owner_profile() == Hardware::defaults(true, false).owner_profile()
        && r.hardware.pending.iter().all(|d| *d == Device::Ssh)
        && r.ssh_signature.is_some()
        && eligible_network(&r.network)
}

/// Completion is the legacy bootstrap's *removed* pending marker and
/// current exact forwarding version, not an arbitrary nonempty marker.
pub(crate) fn ssh_complete(r: &RegisteredVm) -> bool {
    r.hardware.pending.is_empty()
        && r.marker.is_none()
        && r.marker_forward.as_deref() == Some(vm_lifecycle::FORWARD_VERSION.as_bytes())
        && r.ssh_signature.is_some()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    SshBootstrap,
    NetworkCas,
}

/// Exact network/SSH delta, produced only from an already acknowledged
/// effect. This is a comparator, NOT proof that the durable effect happened;
/// Effects::acknowledge must supply actual typed store receipt, not reread.
pub(crate) fn validate_delta(
    kind: Kind,
    before: &RegisteredVm,
    after: &RegisteredVm,
    requested: Option<&Network>,
    raw: Option<&RawFixtureReceipt>,
) -> Result<()> {
    if !eligible(before, raw) || !eligible(after, raw) {
        return Err(stale());
    }
    let mut allowed = before.clone();
    match kind {
        Kind::SshBootstrap => {
            if requested.is_some() {
                return Err(stale());
            }
            // Precisely the existing VmStore::reconcile_live_ssh contract:
            // hardware may stay byte-identical or only remove completed
            // pending SSH; no other setting/profile/revision/geometry.
            if allowed.hardware != after.hardware {
                allowed.hardware.pending =
                    vm_lifecycle::remove_completed(&allowed.hardware.pending, &[Device::Ssh]);
                allowed.raw_hardware = Some(allowed.hardware.persisted());
            }
            allowed.marker = after.marker.clone();
            allowed.marker_forward = after.marker_forward.clone();
            allowed.ssh_signature = after.ssh_signature;
        }
        Kind::NetworkCas => {
            let network = requested.ok_or_else(stale)?;
            allowed.network = network.clone();
            allowed.raw_network = Some(network.persisted());
        }
    }
    if exact(&allowed, after) {
        Ok(())
    } else {
        Err(stale())
    }
}

/// Exact persisted receipt verification using only the existing store;
/// no geometry probe/reopen of a running VM, new writer, or refresh.
pub(crate) fn verify_saved(store: &VmStore, r: &RegisteredVm) -> Result<()> {
    store.verify_live_mount_record(r)?;
    let state = &store.state;
    let read = |leaf: &str| state.read(&format!("vms/{}/{leaf}", r.name));
    if read("image.json")?.as_deref() != Some(r.raw_image.as_slice())
        || read("hardware.json")? != r.raw_hardware
        || read("network.json")? != r.raw_network
        || read("host-bridge.json")? != r.raw_bridge
        || state.ssh_load(&r.name)? != r.ssh_port
        || state.owner_vm_ssh_signature(&r.name)? != r.ssh_signature
        || state.marker_read(&r.name, "mount-service")? != r.marker_mount
        || state.marker_read(&r.name, "ssh-bootstrap")? != r.marker
        || state.marker_read(&r.name, "ssh-forwarding-version")? != r.marker_forward
    {
        return Err(stale());
    }
    state.owner_vm_check_files(&r.name)?;
    store.verify_live_mount_record(r)
}

/// Existing Transaction already proved disabled before entering this
/// boundary. Never guess gate state from a cached flag or successful write.
/// On uncertain disable the caller must use the existing supervisor fence.
/// Known-disabled failure also fences this generation; no retry/re-enable.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Phase {
    Ready,
    DisabledFailure,
    Poisoned,
}

/// A partially acknowledged bootstrap may have installed a new pin or
/// marker before returning failure. Its exact reconciled record belongs
/// in the one pool for cleanup, but can never reopen the outbound gate.
pub(crate) enum Acknowledgment {
    Complete(RegisteredVm),
    PartialSsh(RegisteredVm),
}

/// Internal effect seam for one composition while holding the existing
/// owner+Registry admission. G is the opaque current DirectHandle in
/// integration, a synthetic scalar only in tests. No arbitrary commands.
/// None of these methods may release owner guard or re-read-and-accept
/// state. Every method rechecks exact identities needed for its operation.
pub(crate) trait Effects<G> {
    /// Actual current exact child's gate state, not desired state.
    fn disabled(&mut self, generation: &G) -> Result<bool>;
    /// Before durable effect: check exact retained SSH, network and owner
    /// record plus StateRoot, actual scope, current profile capabilities.
    fn admit(
        &mut self,
        generation: &G,
        kind: Kind,
        before: &RegisteredVm,
        requested: Option<&Network>,
    ) -> Result<()>;
    /// Existing sole writer only: SSH bootstrap+typed reconciliation or
    /// acknowledged network.json CAS with exact expected old bytes.
    /// No generic mutation/retry; no success from a fresh arbitrary reload.
    fn acknowledge(
        &mut self,
        generation: &G,
        kind: Kind,
        before: &RegisteredVm,
        requested: Option<&Network>,
    ) -> Result<Acknowledgment>;
    /// Recheck complete actual persisted receipt, including markers/pin,
    /// against the exact ACK. No qemu-img of live disk.
    fn verify_saved(&mut self, generation: &G, after: &RegisteredVm) -> Result<()>;
    /// Apply exact delta to BOTH resource receipts (idempotence not assumed),
    /// retaining known before/after for diagnostics if one fails. Mount
    /// plan must still verify same actual attached catalog. No re-enable.
    fn rebase_ssh(
        &mut self,
        generation: &G,
        before: &RegisteredVm,
        after: &RegisteredVm,
    ) -> Result<()>;
    fn rebase_gateway(
        &mut self,
        generation: &G,
        before: &RegisteredVm,
        after: &RegisteredVm,
    ) -> Result<()>;
    /// Update the one existing live VmPool cached record by exact old CAS,
    /// not a separate registry or writer. Verify all three copies/pin after.
    fn publish(
        &mut self,
        generation: &G,
        before: &RegisteredVm,
        after: &RegisteredVm,
    ) -> Result<()>;
    fn verify_all(&mut self, generation: &G, after: &RegisteredVm) -> Result<()>;
}

/// Tracks only whether this composite generation has an unresolved
/// receipt, not another authoritative VM record. Failed transfers cannot
/// be replayed even if the caller subsequently presents matching bytes.
/// Existing owner keeps current record and exact child/resources until
/// verified QMP reap. Poison is never reset on this generation.
pub(crate) struct RebaseFence<G> {
    generation: G,
    phase: Phase,
    raw: Option<std::sync::Arc<RawFixtureReceipt>>,
}

impl<G: Eq> RebaseFence<G> {
    pub(crate) fn new(generation: G) -> Self {
        Self {
            generation,
            phase: Phase::Ready,
            raw: None,
        }
    }
    pub(crate) fn with_raw(mut self, raw: std::sync::Arc<RawFixtureReceipt>) -> Self {
        self.raw = Some(raw);
        self
    }
    pub(crate) fn phase(&self) -> Phase {
        self.phase
    }

    /// Does not touch the gate; caller only proceeds with existing
    /// Transaction::replace_disabled / re-enable after full success.
    /// Before any acknowledged mutation, stale opaque caller generation
    /// is a simple rejection; actual owner/metadata drift after entry
    /// is sticky. A failed gate observation is immediate poison.
    pub(crate) fn transfer(
        &mut self,
        generation: &G,
        kind: Kind,
        before: &RegisteredVm,
        requested: Option<&Network>,
        io: &mut impl Effects<G>,
    ) -> Result<RegisteredVm> {
        if generation != &self.generation || self.phase != Phase::Ready {
            return Err(stale());
        }
        // Premark poison before the first fallible effect. On unwinding
        // or any early return the fence cannot accidentally stay Ready.
        self.phase = Phase::Poisoned;
        if !matches!(io.disabled(generation), Ok(true)) {
            return Err(stale());
        }
        // Even a refused/unknown ACK is not retried. Check observed gate
        // again below; if no longer provably disabled, keep poison.
        let result = (|| {
            if !eligible(before, self.raw.as_deref())
                || (kind == Kind::SshBootstrap) != requested.is_none()
                || requested.is_some_and(|n| !eligible_network(n))
                || (kind == Kind::NetworkCas && !ssh_complete(before))
            {
                return Err(stale());
            }
            io.admit(generation, kind, before, requested)?;
            let (after, complete) = match io.acknowledge(generation, kind, before, requested)? {
                Acknowledgment::Complete(r) => (r, true),
                Acknowledgment::PartialSsh(r) if kind == Kind::SshBootstrap => (r, false),
                _ => return Err(stale()),
            };
            validate_delta(kind, before, &after, requested, self.raw.as_deref())?;
            // A producer bug must not convert stale/partial marker
            // evidence into an enable grant; rejected before rebase.
            if complete && !ssh_complete(&after) {
                return Err(stale());
            }
            io.verify_saved(generation, &after)?;
            // No peer receipt rebase unless actual durable ACK/saved
            // proof already succeeded.
            io.rebase_ssh(generation, before, &after)?;
            io.rebase_gateway(generation, before, &after)?;
            io.publish(generation, before, &after)?;
            io.verify_all(generation, &after)?;
            if complete {
                Ok(after)
            } else {
                // Precise partial receipt can be retained as cleanup
                // evidence but the caller has no enable grant.
                Err(stale())
            }
        })();
        // Always prove actual gate disabled after any effect, including
        // errors. A failed observation can never become DisabledFailure.
        if !matches!(io.disabled(generation), Ok(true)) {
            return Err(stale());
        }
        self.phase = if result.is_ok() {
            Phase::Ready
        } else {
            Phase::DisabledFailure
        };
        result
    }
}

#[cfg(test)]
#[path = "composed_resources_tests.rs"]
mod tests;
