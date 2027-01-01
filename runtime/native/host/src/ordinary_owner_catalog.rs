//! Ordinary owner catalog: the existing registration and QMP registry own
//! VM identity, hardware, disk geometry and approved mount projection. The
//! private adapter supplies only its live resource witnesses and opaque
//! existing display/availability fields; no guest path or permission changes.
use super::{Registry, RuntimeGuard};
use crate::{
    desktop_authority::OwnerPermit,
    error::{Error, Result},
    owner::management_view::{controller_catalog, migration_command, project_catalog},
    projects::controller::{self, Cache, OwnerCache, Session},
    state::StateRoot,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::{Arc, Mutex},
};

const STALE: Error = Error::Project("Конфигурация VM изменилась; перезапустите Runtime");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Resource {
    name: String,
    registration: u64,
    identity: (u64, u64),
    generation: Option<u64>,
    running: bool,
    files: super::ordinary_console::FileObservation,
    region_status: Value,
    network: String,
    gateway: bool,
    endpoint: Option<String>,
    connected: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RegistrationError {
    name: String,
    error: String,
}
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
enum Observation {
    Native {
        resources: Vec<Resource>,
        errors: Vec<RegistrationError>,
        proxy_lab: bool,
        transparent: bool,
        ssh: bool,
        host_shell_ready: bool,
        desktop_paired: bool,
    },
    // The historical codec selection is checked against the actual owner
    // registry. It is not a recovery path after a stale typed projection.
    Legacy {
        qemu: Value,
    },
    Unavailable {
        error: String,
        host_shell_ready: bool,
        desktop_paired: bool,
    },
}

pub(crate) enum CatalogPlan {
    Vm,
    Projects(Session),
    LegacyIndex,
}
pub(crate) struct HttpCatalog {
    state: Arc<StateRoot>,
    home: PathBuf,
    owner: u64,
    registry: Arc<Mutex<Registry>>,
    index: Arc<Mutex<OwnerCache>>,
    guard: RuntimeGuard,
}
impl HttpCatalog {
    pub(crate) fn new(
        state: Arc<StateRoot>,
        home: PathBuf,
        owner: u64,
        registry: Arc<Mutex<Registry>>,
        index: Arc<Mutex<OwnerCache>>,
        guard: RuntimeGuard,
    ) -> Result<Self> {
        guard.verify(&state)?;
        Ok(Self {
            state,
            home,
            owner,
            registry,
            index,
            guard,
        })
    }
    fn verify(&self) -> Result<()> {
        self.state.verify()?;
        self.guard.verify(&self.state)
    }
    pub(crate) fn prepare(&self, project: bool, _permit: OwnerPermit) -> Result<CatalogPlan> {
        self.verify()?;
        if !project {
            return Ok(CatalogPlan::Vm);
        }
        let mut cache = self.index.lock().map_err(|_| Error::Invalid)?;
        if matches!(cache.state(), Cache::Unloaded) {
            let (session, reply) = controller::load(&self.state, &self.home)?;
            cache.select(session, &reply)?;
        }
        if let Err(e) = cache.verify_selected(&self.state) {
            cache.invalidate();
            return Err(e);
        }
        Ok(match cache.current() {
            Some(session) => CatalogPlan::Projects(session.clone()),
            None => CatalogPlan::LegacyIndex,
        })
    }
    pub(crate) fn render(&self, plan: CatalogPlan, body: &[u8]) -> Result<Value> {
        self.verify()?;
        if matches!(plan, CatalogPlan::LegacyIndex) {
            return Err(Error::Invalid);
        }
        if let CatalogPlan::Projects(session) = &plan {
            session.verify_current(&self.state)?;
        }
        let input: Observation =
            serde_json::from_value(crate::strict_json::parse(body).map_err(|_| Error::Invalid)?)
                .map_err(|_| Error::Invalid)?;
        let project = matches!(plan, CatalogPlan::Projects(_));
        let qemu = match input {
            Observation::Unavailable {
                error,
                host_shell_ready,
                desktop_paired,
            } => {
                let mut value = json!({"available":false,"error":error,"vms":[]});
                // The old project wrapper adds host flags even if the VM
                // adapter is unavailable; the VM-only endpoint does not.
                if project {
                    value["host_shell_ready"] = json!(host_shell_ready);
                    value["desktop_paired"] = json!(desktop_paired);
                }
                value
            }
            other => self
                .registry
                .lock()
                .map_err(|_| Error::Invalid)?
                .render_owner_catalog(&self.state, self.owner, other)?,
        };
        self.verify()?;
        match plan {
            CatalogPlan::Vm => Ok(qemu),
            CatalogPlan::Projects(session) => {
                session.verify_current(&self.state)?;
                let value = project_catalog(&session.index().projects, qemu)?;
                session.verify_current(&self.state)?;
                Ok(value)
            }
            CatalogPlan::LegacyIndex => Err(Error::Invalid),
        }
    }
}

fn owner_rows(registry: &Registry, state: &StateRoot, owner: u64) -> BTreeSet<String> {
    registry
        .registrations
        .iter()
        .filter(|((root, _), r)| root == state.path() && r.owner == owner && r.is_ready())
        .map(|((_, name), _)| name.clone())
        .collect()
}
fn inventory(
    state: &StateRoot,
    ready: &BTreeSet<String>,
    errors: impl Iterator<Item = String>,
) -> Result<()> {
    let mut names = ready.clone();
    for name in errors {
        if !crate::vm_registry::valid_vm_name(&name) || !names.insert(name) {
            return Err(STALE);
        }
    }
    let actual = state
        .vm_names()?
        .into_iter()
        .filter(|n| crate::vm_registry::valid_vm_name(n))
        .collect::<BTreeSet<_>>();
    if names != actual {
        return Err(STALE);
    }
    Ok(())
}

impl Registry {
    fn render_owner_catalog(
        &mut self,
        state: &StateRoot,
        owner: u64,
        input: Observation,
    ) -> Result<Value> {
        state.verify()?;
        // Sample real owned QMP processes, refusing incomplete generation or
        // pending rebind rather than building a stale local projection.
        let (_, body) = self.ordinary_catalog(state, owner)?;
        let rows: Vec<Value> = serde_json::from_slice(&body).map_err(|_| Error::Invalid)?;
        let ready = owner_rows(self, state, owner);
        let actual_names = rows
            .iter()
            .map(|r| r["name"].as_str().map(str::to_owned).ok_or(Error::Invalid))
            .collect::<Result<BTreeSet<_>>>()?;
        if actual_names != ready || rows.iter().any(|r| r["busy"] == true) {
            return Err(STALE);
        }
        let has_legacy = self.registrations.iter().any(|((root, name), r)| {
            root == state.path()
                && ready.contains(name)
                && r.owner == owner
                && r.catalog_is_legacy()
        });
        match input {
            Observation::Legacy { qemu } => {
                if !has_legacy {
                    return Err(Error::Invalid);
                }
                let vms = qemu["vms"].as_array().ok_or(Error::Invalid)?;
                let names = vms
                    .iter()
                    .map(|r| r["name"].as_str().map(str::to_owned).ok_or(Error::Invalid))
                    .collect::<Result<BTreeSet<_>>>()?;
                if names != ready || vms.len() != names.len() || qemu["available"] != true {
                    return Err(STALE);
                }
                let errors = qemu["errors"]
                    .as_array()
                    .ok_or(Error::Invalid)?
                    .iter()
                    .map(|r| r["name"].as_str().map(str::to_owned).ok_or(Error::Invalid))
                    .collect::<Result<Vec<_>>>()?;
                inventory(state, &ready, errors.into_iter())?;
                for name in &ready {
                    let record = self
                        .registrations
                        .get(&(state.path().to_owned(), name.clone()))
                        .ok_or(STALE)?;
                    if record.catalog_is_legacy() {
                        record.catalog_legacy_check(state, name, owner)?;
                    } else {
                        record.catalog_seal(state, name, owner, record.token, record.identity())?;
                    }
                    let actual = rows.iter().find(|r| r["name"] == *name).ok_or(STALE)?;
                    let view = vms.iter().find(|r| r["name"] == *name).ok_or(STALE)?;
                    if view["state"] != actual["state"] {
                        return Err(STALE);
                    }
                }
                Ok(qemu)
            }
            Observation::Native {
                resources,
                errors,
                proxy_lab,
                transparent,
                ssh,
                host_shell_ready,
                desktop_paired,
            } => {
                if has_legacy {
                    return Err(Error::Invalid);
                }
                inventory(state, &ready, errors.iter().map(|r| r.name.clone()))?;
                let mut observed = BTreeMap::new();
                for resource in resources {
                    let name = resource.name.clone();
                    if !ready.contains(&name) || observed.insert(name, resource).is_some() {
                        return Err(STALE);
                    }
                }
                if observed.len() != ready.len() {
                    return Err(STALE);
                }
                let mut seals = Vec::new();
                let mut machines = Vec::new();
                for row in rows {
                    let name = row["name"].as_str().ok_or(Error::Invalid)?;
                    let r = observed.remove(name).ok_or(STALE)?;
                    let running = row["state"] == "Running";
                    if r.running != running || r.generation != row["generation"].as_u64() {
                        return Err(STALE);
                    }
                    let record = self
                        .registrations
                        .get(&(state.path().to_owned(), name.to_owned()))
                        .ok_or(STALE)?;
                    let seal =
                        record.catalog_seal(state, name, owner, r.registration, r.identity)?;
                    let evidence = self.owner_mount_evidence(
                        state,
                        owner,
                        name,
                        r.generation,
                        None,
                        &r.files,
                    )?;
                    let verified = evidence
                        .acknowledged
                        .into_iter()
                        .filter(|k| k != "0000000000000001")
                        .collect::<BTreeSet<_>>();
                    let mut machine = seal.fields.clone();
                    let dynamic = json!({"name":name,"running":running,"usage":row.get("usage").cloned().unwrap_or(Value::Null),"ready":evidence.ready,"verified":verified,
                        "region_status":r.region_status,"network":r.network,"gateway":r.gateway,"endpoint":r.endpoint,"connected":r.connected,"console":evidence.console,"problem":evidence.problem});
                    machine
                        .as_object_mut()
                        .ok_or(Error::Invalid)?
                        .extend(dynamic.as_object().ok_or(Error::Invalid)?.clone());
                    seals.push((name.to_owned(), seal));
                    machines.push(machine);
                }
                let errors = errors
                    .into_iter()
                    .map(|r| json!({"name":r.name,"error":r.error}))
                    .collect::<Vec<_>>();
                let doc = json!({"proxy_lab":proxy_lab,"transparent":transparent,"ssh":ssh,"migration":migration_command(),"machines":machines,"errors":errors});
                let raw = serde_json::to_vec(&doc).map_err(|_| Error::Invalid)?;
                let mut view = controller_catalog(state, &raw)?;
                for vm in view["vms"].as_array_mut().ok_or(Error::Invalid)? {
                    let name = vm["name"].as_str().ok_or(Error::Invalid)?;
                    vm["paused_harnesses"] =
                        crate::harness_policy::Policy::read(state, name)?.status();
                }
                for (name, seal) in seals {
                    seal.verify(state, &name)?;
                }
                view["host_shell_ready"] = json!(host_shell_ready);
                view["desktop_paired"] = json!(desktop_paired);
                state.verify()?;
                Ok(view)
            }
            Observation::Unavailable { .. } => Err(Error::Invalid),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn facts() -> Value {
        json!({"kind":"native","resources":[{"name":"lyra-qemu-test","registration":1,"identity":[1,2],"generation":null,"running":false,"files":{"present":false,"closed":false,"problem":null,"skill":false,"rows":[]},"region_status":"pending","network":"offline","gateway":false,"endpoint":null,"connected":false}],"errors":[],"proxy_lab":false,"transparent":true,"ssh":true,"host_shell_ready":true,"desktop_paired":false})
    }
    #[test]
    fn receipt_cannot_supply_local_metadata_or_forge_full_view() {
        assert!(serde_json::from_value::<Observation>(facts()).is_ok());
        for name in [
            "memory", "cpus", "disk_gib", "profile", "shares", "port", "revision", "root", "ready",
            "verified", "console",
        ] {
            let mut bad = facts();
            bad["resources"][0][name] = json!(1);
            assert!(serde_json::from_value::<Observation>(bad).is_err());
        }
        let mut bad = facts();
        bad["qemu"] = json!({"available":true,"vms":[]});
        assert!(serde_json::from_value::<Observation>(bad).is_err());
    }
    #[test]
    fn exact_inventory_errors_cannot_hide_or_duplicate_ready_vm() {
        use std::{fs, os::unix::fs::DirBuilderExt};
        let mut nonce = [0u8; 16];
        getrandom::getrandom(&mut nonce).unwrap();
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("lyra-catalog-inventory-{}", crate::hex(&nonce)));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Scratch(root.clone());
        let state = root.join("state");
        let home = root.join("home");
        let source = root.join("source");
        for p in [&state, &home, &source] {
            fs::DirBuilder::new().mode(0o700).create(p).unwrap();
        }
        fs::DirBuilder::new()
            .mode(0o700)
            .create(state.join("vms"))
            .unwrap();
        fs::DirBuilder::new()
            .mode(0o700)
            .create(state.join("vms/lyra-qemu-a"))
            .unwrap();
        fs::DirBuilder::new()
            .mode(0o700)
            .create(state.join("vms/lyra-qemu-b"))
            .unwrap();
        let state = StateRoot::open(&state, &source, &home).unwrap();
        let ready = BTreeSet::from(["lyra-qemu-a".to_owned()]);
        assert!(inventory(&state, &ready, ["lyra-qemu-b".to_owned()].into_iter()).is_ok());
        assert!(inventory(&state, &ready, std::iter::empty()).is_err());
        assert!(inventory(
            &state,
            &ready,
            ["lyra-qemu-b".to_owned(), "lyra-qemu-a".to_owned()].into_iter()
        )
        .is_err());
        assert!(inventory(&state, &ready, ["lyra-qemu-c".to_owned()].into_iter()).is_err());
    }
}
