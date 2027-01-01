//! Complete stopped-VM storage transaction in the ordinary inherited owner.
//! All effects use this worker's StateRoot, DiskJobs and QMP generation gate;
//! no second pool/writer. The controller still owns the live-resource busy
//! lock and re-registers the exact stopped adapter after the committed receipt.
use super::{
    vm_pool::{apply_hardware, apply_shares, finish_created, CreateVm, ReviewedRelay},
    vm_store::{Hardware, Share, VmStore},
    workspace::Request,
};
use crate::{
    disk_jobs::DiskJobs,
    disk_provision,
    error::{Error, Result},
    projects::controller::{Cache, OwnerCache, Session},
    qmp_registry::Registry,
    state::{StateRoot, MAX_STATE},
};
use lyra_runtime_core::HostTarget;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

type Reply = (Value, Vec<u8>);
const STALE: Error = Error::State("VM metadata changed; reload before continuing");
const BUSY: Error = Error::Project("VM disk operation in progress");
fn exact(value: &Value, fields: &[&str]) -> Result<()> {
    if value
        .as_object()
        .is_some_and(|o| o.len() == fields.len() && fields.iter().all(|k| o.contains_key(*k)))
    {
        Ok(())
    } else {
        Err(Error::Invalid)
    }
}
fn read_json(raw: &[u8]) -> Result<Value> {
    crate::strict_json::parse(raw).map_err(|_| Error::Invalid)
}
fn receipt(identity: (u64, u64), removed: bool) -> Reply {
    (
        json!({"ok":true,"pending":false,"identity":identity,"removed":removed}),
        vec![],
    )
}
fn number(h: &Value, k: &str) -> Result<u64> {
    h.get(k).and_then(Value::as_u64).ok_or(Error::Invalid)
}
fn name(h: &Value) -> Result<&str> {
    h.get("name")
        .and_then(Value::as_str)
        .filter(|n| crate::vm_registry::valid_vm_name(n))
        .ok_or(Error::Invalid)
}
fn read_file(state: &StateRoot, name: &str, leaf: &str) -> Result<Option<Vec<u8>>> {
    state.read(&format!("vms/{name}/{leaf}"))
}

struct Expected {
    identity: (u64, u64),
    revision: Option<String>,
    hardware: Value,
}
impl Expected {
    fn parse(value: &Value) -> Result<Self> {
        exact(value, &["identity", "revision", "hardware"])?;
        let identity =
            serde_json::from_value(value["identity"].clone()).map_err(|_| Error::Invalid)?;
        let revision = if value["revision"].is_null() {
            None
        } else {
            Some(value["revision"].as_str().ok_or(Error::Invalid)?.to_owned())
        };
        if revision
            .as_ref()
            .is_some_and(|s| !crate::projects::hex_lower(s, 64, 64))
        {
            return Err(Error::Invalid);
        }
        Ok(Self {
            identity,
            revision,
            hardware: value["hardware"].clone(),
        })
    }
    fn check(&self, state: &StateRoot, qmp: &Registry, name: &str) -> Result<()> {
        qmp.admit_stopped_disk_mutation(state, name)?;
        if state.owner_vm_identity(name)? != self.identity {
            return Err(STALE);
        }
        Ok(())
    }
}

/// The historical index is explicitly selected by the existing cache, never
/// on an operation failure. The old controller can supply its approved rows
/// only for that selected codec, still bound to exact bytes and path identities.
enum Approval {
    Native(Session),
    Legacy(Vec<u8>),
}
struct Approved {
    rows: Vec<Share>,
    approval: Approval,
}
impl Approved {
    fn capture(
        store: &VmStore,
        cache: &OwnerCache,
        expected: Option<&[u8]>,
        projects: &Value,
        legacy: &Value,
    ) -> Result<Self> {
        let rows = match cache.state() {
            Cache::Typed(session) if legacy.is_null() => {
                let (_, bytes) = session.approve_projects(&store.state, expected, projects)?;
                let rows = read_json(&bytes)?
                    .as_array()
                    .ok_or(Error::Invalid)?
                    .iter()
                    .cloned()
                    .map(Share::from_saved)
                    .collect::<Result<Vec<_>>>()?;
                Self {
                    rows,
                    approval: Approval::Native(session.clone()),
                }
            }
            Cache::Legacy(raw) if expected == Some(raw.as_slice()) => {
                if store.state.read("projects.json")?.as_deref() != expected {
                    return Err(STALE);
                }
                let entries = projects.as_array().ok_or(Error::Invalid)?;
                let rows = legacy
                    .as_array()
                    .ok_or(Error::Invalid)?
                    .iter()
                    .cloned()
                    .map(Share::from_saved)
                    .collect::<Result<Vec<_>>>()?;
                if entries.len() != rows.len() {
                    return Err(Error::Invalid);
                }
                let defaults = json!({"gitignore":true,"lyraignore":true,"private":true});
                for (entry, row) in entries.iter().zip(&rows) {
                    let (key, mode, filters) = if let Some(key) = entry.as_str() {
                        (key, "read-only", &defaults)
                    } else {
                        let fields = if entry.get("filters").is_some() {
                            &["key", "mode", "filters"][..]
                        } else {
                            &["key", "mode"][..]
                        };
                        exact(entry, fields)?;
                        (
                            entry["key"].as_str().ok_or(Error::Invalid)?,
                            entry["mode"].as_str().ok_or(Error::Invalid)?,
                            entry.get("filters").unwrap_or(&defaults),
                        )
                    };
                    if row.key != key || row.mode != mode || row.public()["filters"] != *filters {
                        return Err(Error::Invalid);
                    }
                }
                Self {
                    rows,
                    approval: Approval::Legacy(raw.clone()),
                }
            }
            _ => return Err(STALE),
        };
        rows.recheck(store)?;
        Ok(rows)
    }
    fn recheck(&self, store: &VmStore) -> Result<()> {
        match &self.approval {
            Approval::Native(session) => store.recheck_session_shares(session, &self.rows),
            Approval::Legacy(raw) => {
                if store.state.read("projects.json")?.as_deref() != Some(raw) {
                    return Err(STALE);
                }
                store.checked_shares(&self.rows, true)?;
                if store.state.read("projects.json")?.as_deref() != Some(raw) {
                    return Err(STALE);
                }
                Ok(())
            }
        }
    }
}

struct Creation {
    request: CreateVm,
    shares: Approved,
    relay: ReviewedRelay,
    ports: Vec<u16>,
}
enum Kind {
    Create(Box<Creation>),
    Resize,
}
struct Pending {
    owner: u64,
    name: String,
    ticket: u64,
    kind: Kind,
}
#[derive(Default)]
pub(crate) struct Jobs {
    active: HashMap<PathBuf, Pending>,
}
impl Jobs {
    pub(crate) fn reserved(&self, state: &StateRoot, name: &str) -> bool {
        self.active
            .get(state.path())
            .is_some_and(|j| j.name == name)
    }
    pub(crate) fn owned(&self, owner: u64) -> bool {
        self.active.values().any(|j| j.owner == owner)
    }
    pub(crate) fn pending(&self) -> bool {
        !self.active.is_empty()
    }
    fn record(
        &mut self,
        state: &StateRoot,
        owner: u64,
        name: &str,
        kind: Kind,
        reply: Reply,
    ) -> Result<Reply> {
        let ticket = number(&reply.0, "ticket")?;
        if self.active.contains_key(state.path()) {
            return Err(BUSY);
        }
        self.active.insert(
            state.path().to_owned(),
            Pending {
                owner,
                name: name.into(),
                ticket,
                kind,
            },
        );
        Ok(reply)
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn begin(
        &mut self,
        state: &Arc<StateRoot>,
        home: &Path,
        index: &Mutex<OwnerCache>,
        writer: &Mutex<()>,
        qmp: &Registry,
        disk: &mut DiskJobs,
        owner: u64,
        h: &Value,
        body: &[u8],
    ) -> Result<Reply> {
        exact(
            h,
            &[
                "op",
                "id",
                "name",
                "document_len",
                "index_len",
                "index_missing",
            ],
        )?;
        let name = name(h)?;
        if self.reserved(state, name) || disk.reserved(state, name) {
            return Err(BUSY);
        }
        let d = usize::try_from(number(h, "document_len")?).map_err(|_| Error::Invalid)?;
        let n = usize::try_from(number(h, "index_len")?).map_err(|_| Error::Invalid)?;
        let end = d.checked_add(n).ok_or(Error::Invalid)?;
        let missing = h["index_missing"].as_bool().ok_or(Error::Invalid)?;
        if d == 0 || d > MAX_STATE || n > MAX_STATE || end > body.len() || missing && n != 0 {
            return Err(Error::Invalid);
        }
        let doc = read_json(&body[..d])?;
        exact(&doc, &["request", "expected", "ports", "legacy_shares"])?;
        let expected_index = (!missing).then_some(&body[d..end]);
        let relay = &body[end..];
        let request = Request::parse(doc["request"].clone())?;
        let ports: Vec<u16> =
            serde_json::from_value(doc["ports"].clone()).map_err(|_| Error::Invalid)?;
        if ports.len() > 128 || ports.contains(&0) {
            return Err(Error::Invalid);
        }
        if !matches!(&request, Request::Create(_)) && !relay.is_empty() {
            return Err(Error::Invalid);
        }
        let store = VmStore::new(state.clone(), home.to_owned(), vec![], true, false)?;
        if let Request::Create(request) = request {
            if request.name != name
                || doc["request"].get("profile").is_some()
                || !doc["expected"].is_null()
                || request.network.public()["network"] != "offline"
                || relay.is_empty()
            {
                return Err(Error::Invalid);
            }
            qmp.admit_stopped_disk_mutation(state, name)?;
            if self.active.contains_key(state.path()) {
                return Err(BUSY);
            }
            let target = HostTarget::current().map_err(Error::Project)?;
            let relay = ReviewedRelay::from_asset(relay, &target)?;
            let _gate = writer.lock().map_err(|_| Error::Invalid)?;
            let cache = index.lock().map_err(|_| Error::Invalid)?;
            let shares = Approved::capture(
                &store,
                &cache,
                expected_index,
                &request.projects,
                &doc["legacy_shares"],
            )?;
            drop(cache);
            let reply = disk.prepare(state, qmp, owner, name, request.disk_gib)?;
            return self.record(
                state,
                owner,
                name,
                Kind::Create(Box::new(Creation {
                    request: *request,
                    shares,
                    relay,
                    ports,
                })),
                reply,
            );
        }
        let expected = Expected::parse(&doc["expected"])?;
        expected.check(state, qmp, name)?;
        match request {
            Request::Hardware { name: vm, change } if vm == name => {
                if expected_index.is_some()
                    || !doc["legacy_shares"].is_null()
                    || change.profile.is_some()
                {
                    return Err(Error::Invalid);
                }
                let raw = read_file(state, name, "hardware.json")?;
                let bridge = read_file(state, name, "host-bridge.json")?
                    .as_deref()
                    .map(read_json)
                    .transpose()?
                    .map(|v| v.as_bool().ok_or(Error::Invalid))
                    .transpose()?
                    .unwrap_or(false);
                let port = state.ssh_load(name)?;
                let previous = match &raw {
                    Some(raw) => Hardware::parse(read_json(raw)?, port, bridge)?,
                    None => Hardware::defaults(port.is_some(), bridge),
                };
                if read_json(&previous.persisted())? != expected.hardware {
                    return Err(STALE);
                }
                apply_hardware(
                    state,
                    name,
                    expected.identity,
                    &previous,
                    raw.as_deref(),
                    port,
                    change,
                    &ports,
                )?;
                Ok(receipt(expected.identity, false))
            }
            Request::Shares { name: vm, projects } if vm == name => {
                if !ports.is_empty() {
                    return Err(Error::Invalid);
                }
                let revision = state.mount_check(name, true)?;
                if revision != expected.revision {
                    return Err(Error::Project(
                        "Конфигурация папок изменена; перезапустите Runtime",
                    ));
                }
                let _gate = writer.lock().map_err(|_| Error::Invalid)?;
                let cache = index.lock().map_err(|_| Error::Invalid)?;
                let shares = Approved::capture(
                    &store,
                    &cache,
                    expected_index,
                    &projects,
                    &doc["legacy_shares"],
                )?;
                drop(cache);
                apply_shares(
                    &store,
                    name,
                    expected.identity,
                    revision.as_deref(),
                    &shares.rows,
                    || shares.recheck(&store),
                )?;
                Ok(receipt(expected.identity, false))
            }
            Request::RemoveVm(vm) if vm == name => {
                if expected_index.is_some() || !ports.is_empty() || !doc["legacy_shares"].is_null()
                {
                    return Err(Error::Invalid);
                }
                state.owner_vm_remove(name, expected.identity)?;
                Ok(receipt(expected.identity, true))
            }
            Request::Resize { name: vm, gib } if vm == name => {
                if expected_index.is_some() || !ports.is_empty() || !doc["legacy_shares"].is_null()
                {
                    return Err(Error::Invalid);
                }
                if self.active.contains_key(state.path()) {
                    return Err(BUSY);
                }
                let previous = read_file(state, name, "image.json")?
                    .ok_or(Error::State("Повреждены сведения о диске VM"))?;
                let target = HostTarget::current().map_err(Error::Project)?;
                // The native-generated manifest has a fixed exact codec. A
                // different old image document is selected BEFORE any effect
                // for the previous byte/large-number Python codec, not retried.
                let old = read_json(&previous)
                    .ok()
                    .and_then(|v| v["disk_gib"].as_u64())
                    .and_then(|n| u32::try_from(n).ok());
                let Some(old) =
                    old.filter(|g| lyra_runtime_core::vm_lifecycle::valid_disk_size(u64::from(*g)))
                else {
                    return Ok((
                        json!({"ok":true,"compatibility":"legacy-disk-codec"}),
                        vec![],
                    ));
                };
                let mut canonical =
                    serde_json::to_vec_pretty(&disk_provision::manifest(&target, old)?)
                        .map_err(|_| Error::Invalid)?;
                canonical.push(b'\n');
                if previous != canonical {
                    return Ok((
                        json!({"ok":true,"compatibility":"legacy-disk-codec"}),
                        vec![],
                    ));
                }
                let mut next = serde_json::to_vec_pretty(&disk_provision::manifest(&target, gib)?)
                    .map_err(|_| Error::Invalid)?;
                next.push(b'\n');
                let reply = disk.grow(state, qmp, owner, name, gib, old, &previous, &next)?;
                self.record(state, owner, name, Kind::Resize, reply)
            }
            _ => Err(Error::Invalid),
        }
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn poll(
        &mut self,
        state: &Arc<StateRoot>,
        home: &Path,
        writer: &Mutex<()>,
        qmp: &Registry,
        disk: &mut DiskJobs,
        owner: u64,
        h: &Value,
    ) -> Result<Reply> {
        exact(h, &["op", "id", "name", "ticket"])?;
        let name = name(h)?;
        let ticket = number(h, "ticket")?;
        let pending = self
            .active
            .get(state.path())
            .ok_or(Error::Project("Unknown VM operation"))?;
        if pending.owner != owner || pending.name != name || pending.ticket != ticket {
            return Err(Error::Project("Unknown VM operation"));
        }
        let reply = disk.poll(state, qmp, owner, name, ticket)?;
        if reply.0["pending"] == true {
            return Ok(reply);
        }
        let pending = self.active.remove(state.path()).ok_or(Error::Invalid)?;
        if reply.0.get("error").is_some() {
            return Ok(reply);
        }
        if let Kind::Create(create) = pending.kind {
            let identity =
                serde_json::from_value(reply.0["identity"].clone()).map_err(|_| Error::Invalid)?;
            let store = VmStore::new(state.clone(), home.to_owned(), vec![], true, false)?;
            let _gate = writer.lock().map_err(|_| Error::Invalid)?;
            let Creation {
                request,
                shares,
                relay,
                ports,
            } = *create;
            // Same native writer, same finished DiskJob receipt: no gap where
            // another RPC can launch a half-published VM or consume its ticket.
            if let Err(error) = finish_created(
                &store,
                name,
                identity,
                request.hardware,
                request.network,
                &shares.rows,
                &relay,
                &ports,
                None,
                || shares.recheck(&store),
            ) {
                return Ok((
                    json!({"ok":true,"pending":false,"ticket":ticket,"error":error.message()}),
                    vec![],
                ));
            }
        }
        Ok(reply)
    }
}

/// One ordinary owner job table is shared by the inherited worker and direct
/// HTTP effects. Long disk IO retains the same native ticket and worker.
#[derive(Default)]
pub(crate) struct SharedJobs {
    pub(crate) disk: DiskJobs,
    pub(crate) vm: Jobs,
}
impl SharedJobs {
    pub(crate) fn reserved(&self, state: &StateRoot, name: &str) -> bool {
        self.disk.reserved(state, name) || self.vm.reserved(state, name)
    }
    pub(crate) fn owned(&self, owner: u64) -> bool {
        self.disk.owned(owner) || self.vm.owned(owner)
    }
    pub(crate) fn pending(&self) -> bool {
        self.disk.pending() || self.vm.pending()
    }
}
use crate::operation_busy::{LifecycleLease, Table};
pub(crate) enum HttpAdmission {
    Compatibility,
    Failed(String),
    Committed {
        lease: LifecycleLease,
        receipt: Value,
    },
}
pub(crate) struct HttpStopped {
    root: Arc<StateRoot>,
    home: PathBuf,
    owner: u64,
    qmp: Arc<Mutex<Registry>>,
    index: Arc<Mutex<OwnerCache>>,
    writer: Arc<Mutex<()>>,
    jobs: Arc<Mutex<SharedJobs>>,
    busy: Arc<Mutex<Table>>,
    guard: crate::qmp_registry::RuntimeGuard,
    assets: PathBuf,
}
impl HttpStopped {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        root: Arc<StateRoot>,
        home: PathBuf,
        owner: u64,
        qmp: Arc<Mutex<Registry>>,
        index: Arc<Mutex<OwnerCache>>,
        writer: Arc<Mutex<()>>,
        jobs: Arc<Mutex<SharedJobs>>,
        busy: Arc<Mutex<Table>>,
        guard: crate::qmp_registry::RuntimeGuard,
    ) -> Result<Self> {
        guard.verify(&root)?;
        let assets = std::env::current_dir()?.canonicalize()?;
        Ok(Self {
            root,
            home,
            owner,
            qmp,
            index,
            writer,
            jobs,
            busy,
            guard,
            assets,
        })
    }
    fn verify(&self) -> Result<()> {
        self.root.verify()?;
        self.guard.verify(&self.root)
    }
    fn relay(&self) -> Result<Option<Vec<u8>>> {
        use std::{
            fs::OpenOptions,
            io::Read,
            os::unix::fs::{MetadataExt, OpenOptionsExt},
        };
        let target = HostTarget::current().map_err(Error::Project)?;
        let path = self
            .assets
            .join("guest/relay-bin")
            .join(target.guest_arch)
            .join("lyra-mounts");
        let file = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&path)
        {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let a = file.metadata()?;
        if !a.is_file()
            || a.nlink() != 1
            || a.len() > 2 * 1024 * 1024
            || a.mode() & 0o022 != 0
            || a.uid() != unsafe { libc::getuid() }
            || path.canonicalize()? != path
        {
            return Err(Error::Invalid);
        }
        let mut bytes = Vec::new();
        (&file).take(2 * 1024 * 1024 + 1).read_to_end(&mut bytes)?;
        let b = file.metadata()?;
        let visible = std::fs::symlink_metadata(&path)?;
        let same = |m: &std::fs::Metadata| {
            m.dev() == a.dev()
                && m.ino() == a.ino()
                && m.len() == a.len()
                && m.mtime() == a.mtime()
                && m.mtime_nsec() == a.mtime_nsec()
        };
        if !same(&b) || !same(&visible) || bytes.len() != a.len() as usize {
            return Err(Error::Invalid);
        }
        Ok(Some(bytes))
    }
    pub(crate) fn execute(
        &self,
        mut data: Value,
        _permit: crate::desktop_authority::OwnerPermit,
    ) -> Result<HttpAdmission> {
        self.verify()?;
        let op = data["operation"].as_str().ok_or(Error::Invalid)?.to_owned();
        let name = data["name"]
            .as_str()
            .filter(|n| crate::vm_registry::valid_vm_name(n))
            .ok_or(Error::Invalid)?
            .to_owned();
        let create = op == "qemu-create";
        let resize = op == "qemu-resize-disk";
        let hardware = op == "qemu-configure-hardware";
        let shares = op == "qemu-configure-shares";
        let remove = op == "qemu-remove";
        if !(create || resize || hardware || shares || remove) {
            return Err(Error::Invalid);
        }
        // Preselect exact legacy branches before acquiring an effect ticket.
        if (create || hardware)
            && data
                .get("profile")
                .is_some_and(|p| *p != lyra_runtime_core::vm_lifecycle::default_profile())
        {
            return Ok(HttpAdmission::Compatibility);
        }
        if create
            && (data.get("network").is_some_and(|n| n != "offline")
                || data.get("socks").is_some_and(|s| !s.is_null()))
        {
            return Ok(HttpAdmission::Compatibility);
        }
        if create || hardware {
            data.as_object_mut()
                .ok_or(Error::Invalid)?
                .remove("profile");
        }
        if create {
            data.as_object_mut().ok_or(Error::Invalid)?.remove("socks");
        }
        Request::parse(data.clone())?;
        let lease = Table::begin_stopped_lifecycle(&self.busy, self.owner, &name)?;
        let relay = if create {
            let Some(bytes) = self.relay()? else {
                return Ok(HttpAdmission::Compatibility);
            };
            bytes
        } else {
            vec![]
        };
        let (prior, expected, skills, start) = {
            // Single lock order: shared stopped/disk jobs -> QMP -> project gate/index.
            let mut active = self.jobs.lock().map_err(|_| Error::Invalid)?;
            if active.reserved(&self.root, &name) || active.owned(self.owner) {
                return Err(BUSY);
            }
            let mut qmp = self.qmp.lock().map_err(|_| Error::Invalid)?;
            if qmp.stopped_rebind_pending(&self.root) {
                return Err(Error::Project("VM lifecycle operation pending"));
            }
            let Some(skills) = qmp.stopped_inventory_skills(&self.root, self.owner)? else {
                return Ok(HttpAdmission::Compatibility);
            };
            let (prior, expected) = if create {
                if self.root.vm_names()?.iter().any(|n| n == &name) {
                    return Err(Error::Project("VM already exists"));
                }
                (None, Value::Null)
            } else {
                let Some((token, value)) = qmp.stopped_snapshot(&self.root, self.owner, &name)?
                else {
                    return Ok(HttpAdmission::Compatibility);
                };
                (Some(token), value)
            };
            let ports = if create || hardware {
                let Some(ports) = qmp.stopped_ports(&self.root, self.owner) else {
                    return Ok(HttpAdmission::Compatibility);
                };
                ports
            } else {
                vec![]
            };
            let raw = if create || shares {
                // Only exact selected typed rows can use this native route.
                let _gate = self.writer.lock().map_err(|_| Error::Invalid)?;
                let mut cache = self.index.lock().map_err(|_| Error::Invalid)?;
                if matches!(cache.state(), Cache::Unloaded) {
                    let (session, reply) =
                        crate::projects::controller::load(&self.root, &self.home)?;
                    cache.select(session, &reply)?;
                }
                cache.verify_selected(&self.root)?;
                let Some(session) = cache.current() else {
                    return Ok(HttpAdmission::Compatibility);
                };
                session.raw_snapshot().map(|b| b.to_vec())
            } else {
                None
            };
            let document = serde_json::to_vec(
                &json!({"request":data,"expected":expected,"ports":ports,"legacy_shares":null}),
            )
            .map_err(|_| Error::Invalid)?;
            let mut body = document.clone();
            body.extend(raw.as_deref().unwrap_or_default());
            body.extend(&relay);
            let h = json!({"op":"vm-manage","id":self.owner,"name":name,"document_len":document.len(),"index_len":raw.as_ref().map_or(0,Vec::len),"index_missing":raw.is_none()});
            let SharedJobs { disk, vm } = &mut *active;
            qmp.stopped_reserve(&self.root, self.owner, &name, lease.ticket())?;
            let start = match vm.begin(
                &self.root,
                &self.home,
                &self.index,
                &self.writer,
                &qmp,
                disk,
                self.owner,
                &h,
                &body,
            ) {
                Ok(r) => r,
                Err(e) => {
                    qmp.stopped_clear(&self.root, self.owner, &name, lease.ticket())?;
                    return Err(Error::Project(e.message()));
                }
            };
            (prior, expected, skills, start)
        };
        let (header, bytes) = start;
        if resize
            && bytes.is_empty()
            && header == json!({"ok":true,"compatibility":"legacy-disk-codec"})
        {
            self.qmp.lock().map_err(|_| Error::Invalid)?.stopped_clear(
                &self.root,
                self.owner,
                &name,
                lease.ticket(),
            )?;
            return Ok(HttpAdmission::Compatibility);
        }
        let identity = if header["pending"] == true && (create || resize) {
            let Some(ticket) = header["ticket"].as_u64().filter(|v| *v > 0) else {
                std::process::exit(1)
            };
            if !bytes.is_empty() || header != json!({"ok":true,"pending":true,"ticket":ticket}) {
                std::process::exit(1);
            }
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(600);
            loop {
                if std::time::Instant::now() >= deadline || self.verify().is_err() {
                    std::process::exit(1);
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
                let reply = (|| -> Result<Reply> {
                    let mut active = self.jobs.lock().map_err(|_| Error::Invalid)?;
                    let qmp = self.qmp.lock().map_err(|_| Error::Invalid)?;
                    let SharedJobs { disk, vm } = &mut *active;
                    vm.poll(
                        &self.root,
                        &self.home,
                        &self.writer,
                        &qmp,
                        disk,
                        self.owner,
                        &json!({"op":"vm-manage-poll","id":self.owner,"name":name,"ticket":ticket}),
                    )
                })();
                let (h, raw) = match reply {
                    Ok(r) => r,
                    Err(_) => std::process::exit(1),
                };
                if !raw.is_empty() || h["ok"] != true || h["ticket"].as_u64() != Some(ticket) {
                    std::process::exit(1);
                }
                if h == json!({"ok":true,"pending":true,"ticket":ticket}) {
                    continue;
                }
                if h["pending"] == false && h.get("error").is_some() {
                    // A final correlated disk error must not trigger fallback.
                    // Error strings originate from fixed native transaction messages.
                    if self
                        .qmp
                        .lock()
                        .map_err(|_| Error::Invalid)
                        .and_then(|mut qmp| {
                            qmp.stopped_clear(&self.root, self.owner, &name, lease.ticket())
                        })
                        .is_err()
                    {
                        std::process::exit(1);
                    }
                    return Ok(HttpAdmission::Failed(
                        h["error"]
                            .as_str()
                            .unwrap_or("Не удалось подтвердить операцию с диском VM")
                            .to_owned(),
                    ));
                }
                if !h.as_object().is_some_and(|o| o.len() == 4) || h["pending"] != false {
                    std::process::exit(1);
                }
                break serde_json::from_value::<(u64, u64)>(h["identity"].clone())
                    .unwrap_or_else(|_| std::process::exit(1));
            }
        } else {
            if !bytes.is_empty()
                || !header.as_object().is_some_and(|o| o.len() == 4)
                || header["ok"] != true
                || header["pending"] != false
                || header["removed"] != remove
            {
                std::process::exit(1);
            }
            serde_json::from_value::<(u64, u64)>(header["identity"].clone())
                .unwrap_or_else(|_| std::process::exit(1))
        };
        if !create && expected["identity"] != json!(identity) {
            std::process::exit(1);
        }
        // The native effect is now committed. Keep the exact lifecycle lease
        // until the adapter has consumed and acknowledged this one receipt.
        let receipt = match self
            .qmp
            .lock()
            .map_err(|_| Error::Invalid)
            .and_then(|mut qmp| {
                qmp.stopped_prepare_rebind(
                    &self.root,
                    &self.home,
                    self.owner,
                    &name,
                    prior,
                    identity,
                    remove,
                    skills,
                    lease.ticket(),
                )
            }) {
            Ok(r) => r,
            Err(_) => std::process::exit(1),
        };
        Ok(HttpAdmission::Committed { lease, receipt })
    }
    pub(crate) fn rebound(&self, name: &str) -> bool {
        self.qmp
            .lock()
            .is_ok_and(|qmp| qmp.stopped_rebound(&self.root, name))
    }
}
