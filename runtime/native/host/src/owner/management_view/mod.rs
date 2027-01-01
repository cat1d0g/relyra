//! Native VM management observation, not an authority or a new projection.
//! Reuses boot-scoped native ConsoleSession evidence and exact owner resource
//! lifetimes. No agent decisions, guest execution, arbitrary process search,
//! or new identity/network transformation.
#![allow(dead_code)]
use super::{mount_plan::MountCatalog, vm_pool::OwnerVmStatus};
use crate::{
    error::{Error, Result},
    projects::Project,
    qmp_registry::DirectHandle,
};
use lyra_runtime_core::vm_usage::sample_pids;
pub(crate) use lyra_runtime_core::vm_usage::Usage;
use lyra_runtime_core::{console_session::ConsoleSession, vm_lifecycle::RegionStatus};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
const SKILL_KEY: [u8; 16] = *b"0000000000000001";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FileChannel {
    Absent,
    Healthy,
    Closed,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum FileProblem {
    MountFailed,
    ChannelClosed,
}
impl FileProblem {
    fn message(self) -> &'static str {
        match self {
            Self::MountFailed => "Не удалось подключить папки VM",
            Self::ChannelClosed => "Канал файлов VM закрылся",
        }
    }
}
#[derive(Default)]
pub(crate) struct BootTracker {
    problem: Option<FileProblem>,
}
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct BootView {
    pub ready: bool,
    pub share_keys: BTreeSet<[u8; 16]>,
    pub skills_mounted: bool,
    pub sync_errors: Vec<&'static str>,
}
impl BootTracker {
    /// One tracker per live resource set, reset on teardown/new session.
    /// The console owns sticky ready/ack evidence; externally blocked or
    /// failed file channels cannot certify any current mount.
    pub(crate) fn observe(
        &mut self,
        catalog: &MountCatalog,
        status: &OwnerVmStatus,
        console: Option<&ConsoleSession>,
        files: FileChannel,
    ) -> Result<BootView> {
        let active = matches!(status, OwnerVmStatus::Active(_));
        if !active {
            self.problem = None;
            return Ok(BootView::default());
        }
        let monitor = files != FileChannel::Absent;
        if files == FileChannel::Closed || (!monitor && catalog.files_required()) {
            self.problem = Some(FileProblem::ChannelClosed);
        }
        let errors = |problem: Option<FileProblem>| {
            problem
                .map(FileProblem::message)
                .into_iter()
                .collect::<Vec<_>>()
        };
        let Some(console) = console.filter(|c| !c.is_closed()) else {
            return Ok(BootView {
                sync_errors: errors(self.problem),
                ..BootView::default()
            });
        };
        let evidence = console.observe(
            &catalog.required_keys()?,
            &catalog.optional_keys()?,
            monitor,
            self.problem.is_some(),
        )?;
        if monitor && evidence.failed {
            self.problem = Some(FileProblem::MountFailed);
        }
        if self.problem.is_some() {
            return Ok(BootView {
                ready: evidence.ready,
                sync_errors: errors(self.problem),
                ..BootView::default()
            });
        }
        let acknowledged = evidence.acknowledged.into_iter().collect::<BTreeSet<_>>();
        let approved = catalog.share_keys()?;
        let running =
            matches!(status,OwnerVmStatus::Active(s) if s.eq_ignore_ascii_case("running"));
        Ok(BootView {
            ready: evidence.ready,
            share_keys: acknowledged.intersection(&approved).copied().collect(),
            skills_mounted: running
                && files == FileChannel::Healthy
                && catalog.has_skills()
                && acknowledged.contains(&SKILL_KEY),
            sync_errors: Vec::new(),
        })
    }
}
/// Only actual direct Registry-owned handles. Integration must hold the
/// exclusive LivePool/Registry guard and unreaped Child throughout sampling;
/// a detached/cloned handle by itself is not a PID pin.
/// No arbitrary user PID, no process command/env read, no signal to any VM.
pub(crate) fn sample_owned(handles: &[&DirectHandle]) -> BTreeMap<u32, Usage> {
    let pids = handles.iter().map(|h| h.pid()).collect::<BTreeSet<_>>();
    sample_pids(&pids)
}
pub(crate) struct ManagementObservation<'a> {
    pub status: &'a OwnerVmStatus,
    pub boot: &'a BootView,
    pub region: RegionStatus,
    pub console_open: bool,
    pub bridge_open: bool,
    pub gateway_enabled: bool,
    pub usage: Option<Usage>,
    /// Already established fixed migration hint, supplied by existing
    /// lifecycle policy. This function never runs a guest command.
    pub migration_hint: Option<&'a str>,
    /// Supplied by separate authorized Paseo policy, not decided here.
    pub paused_harnesses: Value,
    /// Existing owner-visible saved profile, not interpreted here.
    pub profile: Value,
}
fn region(r: RegionStatus) -> Result<&'static str> {
    Ok(match r {
        RegionStatus::Pending => "pending",
        RegionStatus::Ready => "ready",
        RegionStatus::Missing => "missing",
        RegionStatus::Installing => "installing",
        RegionStatus::Failed => "failed",
        RegionStatus::Error => "error",
        // Only the Python adapter retains the original text for this legacy tag.
        RegionStatus::Other => return Err(Error::Invalid),
    })
}
/// Caller provides the existing credential-free RegisteredVm::public()
/// metadata, not request JSON or raw network/profile records. Keep dynamic
/// evidence distinct from installed/configured values.
pub(crate) fn vm_view(public: Value, observation: ManagementObservation<'_>) -> Result<Value> {
    let label = json!(region(observation.region)?);
    render_vm(public, observation, label)
}

fn render_vm(mut public: Value, observation: ManagementObservation<'_>, label: Value) -> Result<Value> {
    let active = matches!(observation.status, OwnerVmStatus::Active(_));
    let mounts = public["mounts"].as_array_mut().ok_or(Error::Invalid)?;
    for m in mounts {
        let k: [u8; 16] = m["key"]
            .as_str()
            .ok_or(Error::Invalid)?
            .as_bytes()
            .try_into()
            .map_err(|_| Error::Invalid)?;
        m["verified"] = json!(
            active
                && observation.boot.sync_errors.is_empty()
                && observation.boot.share_keys.contains(&k)
        );
    }
    let memory = public["memory_mib"].as_u64().ok_or(Error::Invalid)?;
    let fields = json!({
        // Legacy VM list labels any existing QEMU process as Running;
        // true QMP running is still separately used for skills readiness.
        "state":if active{"Running"}else{"Stopped"},
        "image":"Ubuntu Minimal (QEMU)",
        "ipv4":[],
        "ready":active&&observation.boot.ready,
        "region_status":label,
        "memory":memory,
        "migration_command":observation.migration_hint,
        "proxy_enabled":active&&observation.gateway_enabled,
        "host_bridge":active&&observation.bridge_open,
        "console":active&&observation.console_open,
        "write_helper":true,
        "sync_errors":if active{observation.boot.sync_errors.clone()}else{vec![]},
        "paused_harnesses":observation.paused_harnesses,
        "profile":observation.profile,
    });
    let row = public.as_object_mut().ok_or(Error::Invalid)?;
    row.extend(fields.as_object().unwrap().clone());
    if let Some(usage) = observation.usage.filter(|_| active) {
        row.insert("usage".into(), json!(usage));
    } else {
        row.remove("usage");
    }
    Ok(public)
}
/// Exact existing Runtime.qemu_catalog wrapper, preserving project and VM
/// order and current session evidence. Never fabricate mounted/stopped rows.
pub(crate) fn project_catalog(projects: &[Project], qemu: Value) -> Result<Value> {
    let mut running = Vec::new();
    let mut sessions: BTreeMap<&str, Map<String, Value>> = BTreeMap::new();
    for vm in qemu["vms"].as_array().ok_or(Error::Invalid)? {
        let name = vm["name"].as_str().ok_or(Error::Invalid)?;
        let state = vm["state"].as_str().ok_or(Error::Invalid)?;
        match state {
            "Running" => running.push(name.to_owned()),
            "Stopped" => {}
            _ => return Err(Error::Invalid),
        }
        for mount in vm["mounts"].as_array().ok_or(Error::Invalid)? {
            let key = mount["key"].as_str().ok_or(Error::Invalid)?;
            let mounted = mount["verified"].as_bool().ok_or(Error::Invalid)?;
            let mode = mount["mode"].as_str().ok_or(Error::Invalid)?;
            if !matches!(mode, "read-only" | "read-write") || (mounted && state != "Running") {
                return Err(Error::Invalid);
            }
            sessions.entry(key).or_default().insert(
                name.into(),
                json!({"configured":true,"mounted":mounted,"state":state,"mode":mode}),
            );
        }
    }
    let mut rows = Vec::new();
    for p in projects {
        let current = sessions.remove(p.key.as_str()).unwrap_or_default();
        rows.push(json!({"key":p.key,"root":p.root,"target":p.target,"sessions":current,"shared":p.shared}));
    }
    Ok(json!({"backend":"qemu","projects":rows,"qemu":qemu,"running":running}))
}

pub(crate) fn migration_command() -> &'static str {
    include_str!("../migrate_network.sh").trim_end()
}

// The transitional controller owns the process and console. Only observations
// cross this boundary, never process handles, proxy secrets or mount paths.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ControllerCatalog {
    proxy_lab: bool,
    transparent: bool,
    ssh: bool,
    migration: String,
    machines: Vec<Machine>,
    errors: Vec<RegistrationError>,
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct RegistrationError {
    name: String,
    error: String,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Machine {
    name: String,
    running: bool,
    usage: Option<Sample>,
    ready: bool,
    verified: BTreeSet<String>,
    profile: Map<String, Value>,
    region: String,
    region_status: Value,
    network: String,
    memory: u32,
    cpus: u32,
    bridge: bool,
    gateway: bool,
    endpoint: Option<String>,
    port: Option<u16>,
    connected: bool,
    revision: bool,
    console: bool,
    problem: Option<String>,
    shares: Vec<Share>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Sample {
    cpu_percent: f64,
    rss_bytes: u64,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Share {
    key: String,
    #[serde(default = "read_only")]
    mode: String,
    #[serde(default = "defaults")]
    filters: BTreeMap<String, bool>,
}

fn read_only() -> String {
    "read-only".into()
}

fn defaults() -> BTreeMap<String, bool> {
    ["gitignore", "lyraignore", "private"]
        .map(|k| (k.to_owned(), true))
        .into()
}

impl Machine {
    fn view(self, state: &crate::state::StateRoot) -> Result<Value> {
        // Keep the installed HostText profile intact. This is a read of
        // registered hardware, not a second import of persisted settings.
        let mut hardware = super::vm_store::Hardware::defaults(self.port.is_some(), self.bridge);
        hardware.memory = self.memory;
        hardware.cpus = self.cpus;
        hardware.region = self.region;
        hardware.validate()?;
        let status = if self.running {
            OwnerVmStatus::Active("running".into())
        } else {
            OwnerVmStatus::Stopped
        };
        let mut boot = BootView {
            ready: self.ready,
            ..BootView::default()
        };
        let mut mounts = Vec::new();
        for share in self.shares {
            if !crate::projects::hex_lower(&share.key, 16, 16)
                || !matches!(share.mode.as_str(), "read-only" | "read-write")
                || !share.filters.keys().eq(defaults().keys())
            {
                return Err(Error::Invalid);
            }
            if self.problem.is_none() && self.verified.contains(&share.key) {
                boot.share_keys.insert(share.key.as_bytes().try_into().map_err(|_| Error::Invalid)?);
            }
            mounts.push(json!({"key":share.key,"mode":share.mode,"filters":share.filters}));
        }
        // Geometry failure has always meant unknown capacity in the list.
        let disk = state.disk_geometry(&self.name).ok();
        let mut public = hardware.public();
        let network = super::vm_store::Network::observed(&self.network, self.endpoint)?;
        let fields = json!({
            "name":self.name, "mounts":mounts,
            "disk_gib":disk.as_ref().map(|g| g.gib),
            "disk_allocated_bytes":disk.map(|g| g.allocated),
            "ssh_port":self.port, "can_reconfigure":self.revision,
        });
        public.as_object_mut().ok_or(Error::Invalid)?
            .extend(fields.as_object().ok_or(Error::Invalid)?.clone());
        public.as_object_mut().ok_or(Error::Invalid)?
            .extend(network.as_object().ok_or(Error::Invalid)?.clone());
        let observation = ManagementObservation {
            status: &status,
            boot: &boot,
            region: RegionStatus::Other,
            console_open: self.console,
            bridge_open: self.connected,
            gateway_enabled: self.gateway,
            usage: self.usage.map(|s| Usage { cpu_percent: s.cpu_percent, rss_bytes: s.rss_bytes }),
            migration_hint: self.port.is_none().then_some(migration_command()),
            paused_harnesses: Value::Null,
            profile: Value::Object(self.profile),
        };
        let mut row = render_vm(public, observation, self.region_status)?;
        // Harness policy is added only by Runtime.with_host_status.
        row.as_object_mut().ok_or(Error::Invalid)?.remove("paused_harnesses");
        row["sync_errors"] = json!(self.problem.into_iter().collect::<Vec<_>>());
        Ok(row)
    }
}

pub(crate) fn controller_catalog(state: &crate::state::StateRoot, body: &[u8]) -> Result<Value> {
    let value = crate::strict_json::parse(body).map_err(|_| Error::Invalid)?;
    let input: ControllerCatalog = serde_json::from_value(value).map_err(|_| Error::Invalid)?;
    // V27 carries the script for compatibility. Never publish caller-supplied commands.
    if input.migration != migration_command()
        || input.migration.len().saturating_mul(input.machines.len()) > 4 * crate::state::MAX_STATE
    {
        return Err(Error::Invalid);
    }
    let mut names = BTreeSet::new();
    let mut rows = Vec::new();
    for machine in input.machines {
        if !crate::vm_registry::valid_vm_name(&machine.name) || !names.insert(machine.name.clone()) {
            return Err(Error::Invalid);
        }
        rows.push(machine.view(state)?);
    }
    let target = lyra_runtime_core::HostTarget::current().map_err(Error::Project)?;
    let (ready, image) = crate::cache_status::qemu(state, &target)?;
    Ok(json!({
        "available":true, "proxy_lab_ready":input.proxy_lab,
        "transparent_ready":input.transparent, "ssh_ready":input.ssh,
        "image_ready":ready, "image":image,
        "regions":lyra_runtime_core::vm_lifecycle::region_catalog(),
        "write_ready":true, "vms":rows, "errors":input.errors,
    }))
}

#[cfg(test)]
mod tests;
