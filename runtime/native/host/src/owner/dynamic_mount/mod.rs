//! Staged dynamic RAW checkout mount ownership, never ordinary projection.
//! The caller is the same direct native VM owner with an already admitted
//! LaunchMountPlan, exact VM generation and observed base mount evidence.
//! The underlying core service receives only a typed one-addition receipt.
use super::{
    mount_plan::{revocation::RetainedMountReceipt, LaunchMountPlan, MountCatalog, MountReceipt},
    vm_store::{Share, VmStore},
};
use crate::{
    error::{Error, Result},
    projects::ascii_pretty,
    state::StateRoot,
    worktrees,
};
use lyra_runtime_core::file_service::{
    dynamic_raw::{
        DynamicRawServer, RawAddition, RawAttachRequest, RawAuthority, RawIdentity, RawRetirement,
    },
    ContentPolicy, FixtureSpec,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io,
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    sync::{Arc, RwLock},
};
const STALE: Error = Error::State("Dynamic fixture mount authority changed");
const UNSUPPORTED: Error = Error::Project("Dynamic raw fixture scope unavailable");
fn io_error(_: Error) -> io::Error {
    io::Error::from_raw_os_error(libc::ESTALE)
}
fn invalid() -> io::Error {
    io::Error::from_raw_os_error(libc::EINVAL)
}
fn stale() -> io::Error {
    io::Error::from_raw_os_error(libc::ESTALE)
}
fn identity(path: &Path) -> Result<(u64, u64)> {
    if path.canonicalize()? != path {
        return Err(UNSUPPORTED);
    }
    let m = fs::symlink_metadata(path)?;
    if !m.is_dir() || m.uid() != unsafe { libc::geteuid() } || m.mode() & 0o077 != 0 {
        return Err(UNSUPPORTED);
    }
    Ok((m.dev(), m.ino()))
}
struct PinnedDir {
    path: PathBuf,
    file: File,
    id: (u64, u64),
}
impl PinnedDir {
    fn open(path: &Path) -> Result<Self> {
        let id = identity(path)?;
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY | libc::O_CLOEXEC)
            .open(path)?;
        let out = Self {
            path: path.to_owned(),
            file,
            id,
        };
        out.verify()?;
        Ok(out)
    }
    fn verify(&self) -> Result<()> {
        let meta = self.file.metadata()?;
        if (meta.dev(), meta.ino()) != self.id || identity(&self.path)? != self.id {
            return Err(STALE);
        }
        Ok(())
    }
}
fn raw_identity(share: &Share) -> Result<RawIdentity> {
    let f = &share.public()["filters"];
    let mark = |k: &str| f[k].as_bool().map(u8::from).ok_or(UNSUPPORTED);
    Ok(RawIdentity {
        key: share.key.as_bytes().try_into().map_err(|_| UNSUPPORTED)?,
        name: share.name.clone(),
        root: share.path.clone(),
        identity: (share.identity[0], share.identity[1]),
        rules: mark("gitignore")? | mark("lyraignore")? << 1 | mark("private")? << 2,
        writable: share.mode == "read-write",
    })
}
fn identities(catalog: &MountCatalog) -> Result<Vec<RawIdentity>> {
    // Only raw rows participate in optional checkout additions and
    // retirements. The separately admitted reserved skill slot is fixed.
    catalog.shares().map(raw_identity).collect()
}
/// Exact owner-retained typed mount authority. No guest id/path or generic
/// state write; this owns the same StateRoot handle as the VM's VmStore.
/// No ordinary production or private arbitrary share: only exact temp
/// fixture/project base and registry-assigned checkouts in state/worktrees.
pub(crate) struct DynamicMountAuthority {
    store: Arc<VmStore>,
    launch: LaunchMountPlan,
    attached: MountCatalog,
    generation: [u8; 16],
    fixture: PinnedDir,
    base: PinnedDir,
    rule_temp: PinnedDir,
    registry_gate: Arc<RwLock<()>>,
    skills: bool,
}
pub(crate) struct CheckoutPermit {
    receipt: MountReceipt,
    resulting: MountCatalog,
    previous: Vec<RawIdentity>,
    added: RawIdentity,
    generation: [u8; 16],
}
pub(crate) struct RetirementPermit {
    receipt: RetainedMountReceipt,
    generation: [u8; 16],
}

impl DynamicMountAuthority {
    #[cfg(test)]
    pub(crate) fn new(
        store: Arc<VmStore>,
        launch: LaunchMountPlan,
        generation: [u8; 16],
        rule_temp: &Path,
        registry_gate: Arc<RwLock<()>>,
    ) -> Result<Self> {
        Self::open(
            store,
            launch,
            generation,
            rule_temp,
            None,
            registry_gate,
            false,
        )
    }
    /// Exact pre-acquired private QEMU transport descriptor from the
    /// existing owner guard. Rules stay within that known disposable root.
    pub(crate) fn from_transport(
        store: Arc<VmStore>,
        launch: LaunchMountPlan,
        generation: [u8; 16],
        path: &Path,
        transport: &File,
        registry_gate: Arc<RwLock<()>>,
    ) -> Result<Self> {
        Self::open(
            store,
            launch,
            generation,
            path,
            Some(transport),
            registry_gate,
            false,
        )
    }
    pub(crate) fn from_transport_with_skill(
        store: Arc<VmStore>,
        launch: LaunchMountPlan,
        generation: [u8; 16],
        path: &Path,
        transport: &File,
        registry_gate: Arc<RwLock<()>>,
    ) -> Result<Self> {
        Self::open(
            store,
            launch,
            generation,
            path,
            Some(transport),
            registry_gate,
            true,
        )
    }
    fn open(
        store: Arc<VmStore>,
        launch: LaunchMountPlan,
        generation: [u8; 16],
        rule_temp: &Path,
        transport: Option<&File>,
        registry_gate: Arc<RwLock<()>>,
        skills: bool,
    ) -> Result<Self> {
        if generation == [0; 16] {
            return Err(UNSUPPORTED);
        }
        let state = store.state.path();
        let fixture = state.parent().ok_or(UNSUPPORTED)?;
        if state.file_name().and_then(|n| n.to_str()) != Some("state")
            || fixture.parent() != Some(std::env::temp_dir().canonicalize()?.as_path())
            || !fixture
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("lyra-native-owner-fixture-"))
        {
            return Err(UNSUPPORTED);
        }
        let fixture = PinnedDir::open(fixture)?;
        let base = PinnedDir::open(&fixture.path.join("project"))?;
        let rule_temp = PinnedDir::open(rule_temp)?;
        if let Some(fd) = transport {
            let m = fd.metadata()?;
            if !m.is_dir()
                || (m.dev(), m.ino()) != rule_temp.id
                || rule_temp.path.parent() != Some(Path::new("/tmp").canonicalize()?.as_path())
                || !rule_temp
                    .path
                    .file_name()
                    .and_then(|x| x.to_str())
                    .is_some_and(|n| n.starts_with("lyra-qc-"))
            {
                return Err(UNSUPPORTED);
            }
        } else if rule_temp.path.parent() != Some(fixture.path.as_path())
            || !rule_temp
                .path
                .file_name()
                .and_then(|x| x.to_str())
                .is_some_and(|n| n.starts_with("rule-temp-"))
        {
            return Err(UNSUPPORTED);
        }
        launch.revalidate_paused(&store)?;
        let attached = launch.catalog().clone();
        if attached.has_skills() != skills
            || store.fixture_skills() != skills
            || !attached.optional_keys()?.is_empty()
            || attached.base_keys()?.len() != 1
            || launch.record().revision.is_none()
        {
            return Err(UNSUPPORTED);
        }
        let original = launch.record().shares.first().ok_or(UNSUPPORTED)?;
        if original.path != base.path || (original.identity[0], original.identity[1]) != base.id {
            return Err(UNSUPPORTED);
        }
        let auth = Self {
            store,
            launch,
            attached,
            generation,
            fixture,
            base,
            rule_temp,
            registry_gate,
            skills,
        };
        {
            let _gate = auth.registry_gate.read().map_err(|_| STALE)?;
            auth.verify_live(&identities(&auth.attached)?)?;
        }
        Ok(auth)
    }
    pub(crate) fn matches_launch(
        &self,
        state: &StateRoot,
        vm: &str,
        revision: Option<&str>,
    ) -> Result<()> {
        if !std::ptr::eq(self.store.state.as_ref(), state)
            || self.launch.record().name != vm
            || self.launch.record().revision.as_deref() != revision
        {
            return Err(UNSUPPORTED);
        }
        let _gate = self.registry_gate.read().map_err(|_| STALE)?;
        self.verify_live(&identities(&self.attached)?)?;
        Ok(())
    }
    pub(crate) fn catalog(&self) -> &MountCatalog {
        &self.attached
    }
    fn check_fixture(&self) -> Result<()> {
        self.store.state.verify()?;
        self.fixture.verify()?;
        self.base.verify()?;
        self.rule_temp.verify()?;
        self.store.verify_live_mount_record(self.launch.record())
    }
    fn verify_live(&self, current: &[RawIdentity]) -> Result<MountReceipt> {
        self.check_fixture()?;
        if identities(&self.attached)?.as_slice() != current {
            return Err(STALE);
        }
        let record = self.launch.record();
        let receipt =
            MountReceipt::capture(&self.store, &record.name, &record.shares, self.store.home())?;
        receipt.catalog().check_attached(&self.attached)?;
        // New registered rows remain unattached until one owner-approved
        // dynamic receipt. They cannot silently be exposed in a refresh.
        receipt.revalidate(&self.store)?;
        self.check_fixture()?;
        Ok(receipt)
    }
    fn spec(&self, share: &Share, checkout: bool) -> Result<FixtureSpec> {
        if checkout {
            if share.path.parent() != Some(self.store.state.path().join("worktrees").as_path()) {
                return Err(UNSUPPORTED);
            }
        } else if share.path != self.base.path {
            return Err(UNSUPPORTED);
        }
        let r = raw_identity(share)?;
        Ok(FixtureSpec {
            key: r.key,
            root: r.root,
            identity: r.identity,
            home: self.fixture.path.clone(),
            rule_temp: self.rule_temp.path.clone(),
            git: "/usr/bin/git".into(),
            command_path: "/usr/bin:/bin".into(),
            rules: r.rules,
            writable: r.writable,
            policy: ContentPolicy::DisposableRaw,
        })
    }
    pub(crate) fn into_server(self) -> Result<DynamicRawServer<Self>> {
        self.into_server_with_skill(None)
    }
    pub(crate) fn into_server_with_skill(
        self,
        skill: Option<lyra_runtime_core::skill_view::SkillView>,
    ) -> Result<DynamicRawServer<Self>> {
        if self.skills != skill.is_some() {
            return Err(UNSUPPORTED);
        }
        let specs = self
            .attached
            .shares()
            .map(|s| self.spec(s, false))
            .collect::<Result<Vec<_>>>()?;
        DynamicRawServer::new_with_skill(specs, self, skill).map_err(Error::from)
    }
}
impl RawAuthority for DynamicMountAuthority {
    type Permit = CheckoutPermit;
    type RetirementPermit = RetirementPermit;
    fn prepare_retirement(
        &self,
        current: &[RawIdentity],
    ) -> io::Result<Option<RawRetirement<Self::RetirementPermit>>> {
        let _gate = self.registry_gate.read().map_err(|_| stale())?;
        self.check_fixture().map_err(io_error)?;
        if identities(&self.attached).map_err(io_error)? != current {
            return Err(stale());
        }
        let record = self.launch.record();
        // Missing/malformed registry, replaced checkout inode, changed
        // base or revision is a global fatal error, never a valid subset.
        let receipt =
            MountReceipt::capture(&self.store, &record.name, &record.shares, self.store.home())
                .map_err(io_error)?;
        let receipt = if self.skills {
            receipt.prepare_retirement_checked(&self.store, &self.attached, true)
        } else {
            receipt.prepare_retirement(&self.store, &self.attached)
        }
        .map_err(io_error)?;
        self.check_fixture().map_err(io_error)?;
        if receipt.retired().is_empty() {
            return Ok(None);
        }
        let rows = identities(receipt.catalog()).map_err(io_error)?;
        Ok(Some(RawRetirement {
            rows,
            permit: RetirementPermit {
                receipt,
                generation: self.generation,
            },
        }))
    }
    fn commit_retirement(
        &mut self,
        current: &[RawIdentity],
        next: &[RawIdentity],
        permit: Self::RetirementPermit,
    ) -> io::Result<()> {
        let _gate = self.registry_gate.read().map_err(|_| stale())?;
        if permit.generation != self.generation
            || identities(&self.attached).map_err(io_error)? != current
        {
            return Err(stale());
        }
        self.check_fixture().map_err(io_error)?;
        let resulting = permit
            .receipt
            .consume(&self.store, &self.attached)
            .map_err(io_error)?;
        if identities(&resulting).map_err(io_error)? != next {
            return Err(stale());
        }
        self.check_fixture().map_err(io_error)?;
        self.attached = resulting;
        Ok(())
    }
    fn verify(&self, current: &[RawIdentity]) -> io::Result<()> {
        let _gate = self.registry_gate.read().map_err(|_| stale())?;
        self.verify_live(current).map(|_| ()).map_err(io_error)
    }
    fn prepare(
        &self,
        current: &[RawIdentity],
        request: &RawAttachRequest,
    ) -> io::Result<Option<RawAddition<Self::Permit>>> {
        let _gate = self.registry_gate.read().map_err(|_| stale())?;
        if request.generation != self.generation {
            return Err(stale());
        }
        // Only already observed configured base keys from this live owner
        // generation may be supplied. Extra/unrelated worktree evidence
        // cannot authorize a checkout.
        let base = self.attached.base_keys().map_err(io_error)?;
        if !request.verified_base.is_subset(&base) {
            return Err(invalid());
        }
        let current_receipt = self.verify_live(current).map_err(io_error)?;
        let requested = std::str::from_utf8(&request.key).map_err(|_| invalid())?;
        let plan = current_receipt
            .catalog()
            .prepare_dynamic(&self.attached, requested, &request.verified_base, true)
            .map_err(io_error)?;
        let Some(share) = plan.addition else {
            return Ok(None);
        };
        let spec = self.spec(&share, true).map_err(io_error)?;
        let added = raw_identity(&share).map_err(io_error)?;
        let permit = CheckoutPermit {
            receipt: current_receipt,
            resulting: plan.resulting,
            previous: current.to_vec(),
            added,
            generation: self.generation,
        };
        Ok(Some(RawAddition { spec, permit }))
    }
    fn commit(
        &mut self,
        current: &[RawIdentity],
        next: &RawIdentity,
        permit: Self::Permit,
    ) -> io::Result<()> {
        let _gate = self.registry_gate.read().map_err(|_| stale())?;
        if permit.generation != self.generation
            || permit.previous != current
            || &permit.added != next
        {
            return Err(stale());
        }
        self.check_fixture().map_err(io_error)?;
        // No authority substitution after opening the native HostShare:
        // must be this very captured registry snapshot and exact checkout
        // lineage, original mounted-project scope and live revision.
        permit.receipt.revalidate(&self.store).map_err(io_error)?;
        permit
            .receipt
            .catalog()
            .check_attached(&self.attached)
            .map_err(io_error)?;
        let mut expected = current.to_vec();
        expected.push(next.clone());
        if identities(&permit.resulting).map_err(io_error)? != expected {
            return Err(stale());
        }
        self.check_fixture().map_err(io_error)?;
        permit.receipt.revalidate(&self.store).map_err(io_error)?;
        // Sole infallible authority publication; core already prepared all
        // actual mount/capacity/catalog data. No replay or re-plan.
        self.attached = permit.resulting;
        Ok(())
    }
}
/// One precise compiled disposable Git fixture. The trusted test harness
/// initializes this tree locally; the owner refuses any other committed
/// tree, extra file, symlink or actual checkout. Only this root can create
/// exact native registered synthetic worktrees in this mode.
pub(crate) const FIXTURE_CONTENTS: &[(&str, &[u8])] = &[
    ("public", b"base"),
    ("shared.txt", b"shared"),
    (".lyraignore", b"hidden.txt\n"),
    ("hidden.txt", b"synthetic ignored"),
    (".env", b"synthetic excluded"),
];
pub(crate) struct FixtureRepo {
    base: PinnedDir,
    git: PinnedDir,
    commit: String,
    registry_gate: Arc<RwLock<()>>,
}
pub(crate) struct FixtureCheckout {
    id: String,
    row: Value,
    pub(crate) key: [u8; 16],
    pub(crate) name: String,
    registry_gate: Arc<RwLock<()>>,
}
impl FixtureRepo {
    pub(crate) fn admit(path: &Path) -> Result<Self> {
        let base = PinnedDir::open(path)?;
        let git = PinnedDir::open(&path.join(".git"))?;
        let mut names = std::collections::BTreeSet::new();
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            let name = entry.file_name().into_string().map_err(|_| UNSUPPORTED)?;
            if name == ".git" {
                names.insert(name);
                continue;
            }
            let Some((_, data)) = FIXTURE_CONTENTS
                .iter()
                .find(|(expected, _)| *expected == name)
            else {
                return Err(UNSUPPORTED);
            };
            let m = entry.metadata()?;
            if !m.is_file()
                || m.uid() != unsafe { libc::geteuid() }
                || m.nlink() != 1
                || m.len() != data.len() as u64
            {
                return Err(UNSUPPORTED);
            }
            let f = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
                .open(entry.path())?;
            let actual = f.metadata()?;
            if (actual.dev(), actual.ino()) != (m.dev(), m.ino()) {
                return Err(UNSUPPORTED);
            }
            use std::io::Read;
            let mut got = Vec::new();
            f.take((data.len() + 1) as u64).read_to_end(&mut got)?;
            if got != *data {
                return Err(UNSUPPORTED);
            }
            names.insert(name);
        }
        if names.len() != FIXTURE_CONTENTS.len() + 1 {
            return Err(UNSUPPORTED);
        }
        let commit = lyra_runtime_core::verify_fixture_commit(path, base.id, FIXTURE_CONTENTS)
            .map_err(|_| UNSUPPORTED)?;
        let repo = Self {
            base,
            git,
            commit,
            registry_gate: Arc::new(RwLock::new(())),
        };
        repo.verify()?;
        Ok(repo)
    }
    pub(crate) fn registry_gate(&self) -> Arc<RwLock<()>> {
        self.registry_gate.clone()
    }
    fn verify(&self) -> Result<()> {
        self.base.verify()?;
        self.git.verify()?;
        if lyra_runtime_core::verify_fixture_commit(&self.base.path, self.base.id, FIXTURE_CONTENTS)
            .map_err(|_| UNSUPPORTED)?
            != self.commit
        {
            return Err(STALE);
        }
        Ok(())
    }
    /// Owner only: no caller key/path/commit. Actual native worktree create
    /// checks approved base root and exact pinned compiled HEAD before the
    /// existing local Git transaction; register the single VM lineage.
    pub(crate) fn create(
        &self,
        state: &StateRoot,
        vm: &str,
        base: &Share,
    ) -> Result<FixtureCheckout> {
        self.verify()?;
        if !crate::vm_registry::valid_vm_name(vm)
            || base.path != self.base.path
            || (base.identity[0], base.identity[1]) != self.base.id
        {
            return Err(UNSUPPORTED);
        }
        state.verify()?;
        let parent = state.path().join("worktrees");
        if !parent.exists() {
            fs::DirBuilder::new().mode(0o700).create(&parent)?;
        }
        let pinned = PinnedDir::open(&parent)?;
        let mut nonce = [0u8; 16];
        getrandom::getrandom(&mut nonce).map_err(|_| UNSUPPORTED)?;
        let id = crate::hex(&nonce);
        let name = format!("lyra-wt-{id}-project");
        let path = parent.join(&name);
        if path.exists() || path.is_symlink() || worktrees::load(state)?.contains_key(&id) {
            return Err(STALE);
        }
        let commit = lyra_runtime_core::create_registered_worktree(
            &self.base.path,
            self.base.id,
            &path,
            &id,
            &self.commit,
        )
        .map_err(|_| UNSUPPORTED)?;
        if commit != self.commit {
            return Err(STALE);
        }
        pinned.verify()?;
        self.verify()?;
        let meta = fs::symlink_metadata(&path)?;
        if !meta.is_dir()
            || meta.uid() != unsafe { libc::geteuid() }
            || path.canonicalize()? != path
        {
            return Err(STALE);
        }
        let row = json!({"project":base.key,"source":base.key,"name":name,"commit":commit,"identity":[meta.dev(),meta.ino()],"vms":[vm]});
        // Serialize the short registry publication versus other VM
        // authority snapshots, never local Git I/O or worker.attach.
        let _gate = self.registry_gate.write().map_err(|_| STALE)?;
        pinned.verify()?;
        let registered = worktrees::update(
            state,
            &id,
            vm,
            &serde_json::to_vec(&row).map_err(|_| UNSUPPORTED)?,
            true,
        )?;
        if registered != row {
            return Err(STALE);
        }
        let key = crate::hex(&Sha256::digest(path.as_os_str().as_bytes())[..8])
            .as_bytes()
            .try_into()
            .map_err(|_| UNSUPPORTED)?;
        Ok(FixtureCheckout {
            id,
            row,
            key,
            name,
            registry_gate: self.registry_gate.clone(),
        })
    }
}
impl FixtureCheckout {
    /// Narrow synthetic fixture revocation only. Exact immutable current
    /// lineage with the single original VM assignment, no file deletion
    /// or generic registry writer. Existing CAS publisher.
    pub(crate) fn revoke(&self, state: &StateRoot, vm: &str) -> Result<()> {
        let _gate = self.registry_gate.write().map_err(|_| STALE)?;
        let raw = state.read("worktrees.json")?.ok_or(STALE)?;
        let mut rows = worktrees::load(state)?;
        let current = rows.get_mut(&self.id).ok_or(STALE)?;
        if *current != self.row || current["vms"] != json!([vm]) {
            return Err(STALE);
        }
        let ident = [
            current["identity"][0].as_u64().ok_or(STALE)?,
            current["identity"][1].as_u64().ok_or(STALE)?,
        ];
        state.check_worktree(&self.name, ident)?;
        current["vms"] = json!([]);
        state.publish_worktrees(Some(&raw), &ascii_pretty(&Value::Object(rows))?)
    }
}

#[cfg(test)]
mod tests;
