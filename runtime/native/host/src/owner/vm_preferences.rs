//! Owner-only persistent VM settings; the runtime applies resource changes
//! only against the pinned stopped VM, never mutating a running QEMU process.
use super::LocalOwner;
use crate::owner::approved_proxy::Route;
use crate::owner::lyra_filter::Filter;
use crate::owner::vm_store::RegisteredVm;
use crate::{
    desktop_authority::OwnerPermit,
    error::{Error, Result},
    state::StateRoot,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
const PATH: &str = "vm-preferences.json";
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Resources {
    pub cpus: u32,
    pub memory: u32,
    pub disk_gib: u32,
}
impl Resources {
    fn validate(&self) -> Result<()> {
        if lyra_runtime_core::vm_lifecycle::validate_resources(self.memory, self.cpus).is_err()
            || !lyra_runtime_core::vm_lifecycle::valid_disk_size(self.disk_gib.into())
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Environment {
    pub region: String,
    pub language: String,
    pub timezone: String,
}
impl Environment {
    pub fn validate(&self) -> Result<()> {
        for key in [&self.region, &self.language, &self.timezone] {
            if lyra_runtime_core::vm_lifecycle::region_preset(key).is_none() {
                return Err(Error::Invalid);
            }
        }
        Ok(())
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Entry {
    identity: (u64, u64),
    resources: Option<Resources>,
    // Exact Route input, private 0600 owner state. Never returned verbatim.
    proxy: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    filter: Option<Filter>,
    #[serde(default)]
    environment: Option<Environment>,
    #[serde(default)]
    pending_environment: Option<Environment>,
    #[serde(default)]
    environment_error: Option<String>,
    #[serde(default)]
    environment_armed: bool,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::owner) struct Preferences {
    version: u32,
    entries: BTreeMap<String, Entry>,
}
impl Preferences {
    pub fn load(root: &StateRoot) -> Result<Self> {
        let Some(raw) = root.read(PATH)? else {
            return Ok(Self {
                version: 1,
                entries: BTreeMap::new(),
            });
        };
        let p: Self =
            serde_json::from_value(crate::strict_json::parse(&raw).map_err(|_| Error::Invalid)?)
                .map_err(|_| Error::Invalid)?;
        if p.version != 1 || p.entries.len() > 128 {
            return Err(Error::Invalid);
        }
        for (name, e) in &p.entries {
            if !crate::vm_registry::valid_vm_name(name) {
                return Err(Error::Invalid);
            }
            if let Some(filter) = &e.filter {
                filter.validate()?;
            }
            if let Some(settings) = &e.environment {
                settings.validate()?;
            }
            if let Some(settings) = &e.pending_environment {
                settings.validate()?;
            }
            if e.environment_error
                .as_ref()
                .is_some_and(|s| s.len() > 240 || s.chars().any(|c| c.is_control()))
            {
                return Err(Error::Invalid);
            }
            if let Some(r) = &e.resources {
                r.validate()?;
            }
            if let Some(route) = &e.proxy {
                Route::parse(route.clone())?;
            }
        }
        Ok(p)
    }
    fn save(&self, root: &StateRoot) -> Result<()> {
        if self.entries.len() > 128 {
            return Err(Error::Invalid);
        }
        root.write(PATH, &serde_json::to_vec(self).map_err(|_| Error::Invalid)?)
    }
    pub(super) fn prune_missing(&mut self, root: &StateRoot) -> Result<()> {
        let names = root.vm_names()?;
        let count = self.entries.len();
        self.entries.retain(|n, _| names.contains(n));
        if self.entries.len() != count {
            self.save(root)?;
        }
        Ok(())
    }
    fn entry_mut(&mut self, vm: &RegisteredVm) -> &mut Entry {
        let e = self
            .entries
            .entry(vm.name.clone())
            .or_insert_with(|| Entry {
                identity: vm.dir,
                resources: None,
                proxy: None,
                filter: None,
                environment: None,
                pending_environment: None,
                environment_error: None,
                environment_armed: false,
            });
        if e.identity != vm.dir {
            *e = Entry {
                identity: vm.dir,
                resources: None,
                proxy: None,
                filter: None,
                environment: None,
                pending_environment: None,
                environment_error: None,
                environment_armed: false,
            };
        }
        e
    }
    pub fn entry(&self, vm: &RegisteredVm) -> Option<&Entry> {
        self.entries.get(&vm.name).filter(|e| e.identity == vm.dir)
    }
    pub fn public(&self, vm: &RegisteredVm) -> Result<Value> {
        let e = self.entry(vm);
        let route = e
            .and_then(|e| e.proxy.as_ref())
            .map(|r| Route::parse(r.clone()))
            .transpose()?;
        Ok(
            json!({"resources":e.and_then(|e|e.resources.as_ref()),"proxy":route.map(|r|r.review()["route"].clone()),"filter":e.and_then(|e|e.filter.clone()).unwrap_or_default(),"filter_configured":e.is_some_and(|e|e.filter.is_some()),"environment":e.and_then(|e|e.environment.as_ref()),"environment_pending":e.and_then(|e|e.pending_environment.as_ref()),"environment_error":e.and_then(|e|e.environment_error.as_ref()),"environment_armed":e.is_some_and(|e|e.environment_armed)}),
        )
    }
    pub(in crate::owner) fn filter_for(&self, vm: &RegisteredVm) -> Filter {
        self.entry(vm)
            .and_then(|e| e.filter.clone())
            .unwrap_or_default()
    }
    pub fn route(&self, vm: &RegisteredVm) -> Result<Option<Route>> {
        self.entry(vm)
            .and_then(|e| e.proxy.as_ref())
            .map(|v| Route::parse(v.clone()))
            .transpose()
    }
    pub fn pending(&self, vm: &RegisteredVm) -> Option<&Resources> {
        self.entry(vm).and_then(|e| e.resources.as_ref())
    }
}
impl LocalOwner {
    pub(super) fn save_preferences(
        &mut self,
        name: &str,
        data: Value,
        permit: &OwnerPermit,
    ) -> Result<Value> {
        self.check_vm(name)?;
        self.runtime.verify_pinned_projects()?;
        let vm = self.runtime.pool.pool().record(name)?.clone();
        let mut prefs = Preferences::load(&self.runtime.root)?;
        let names = self.runtime.root.vm_names()?;
        // Never reuse settings for a VM that is deleted and recreated.
        prefs.entries.retain(|n, _| names.contains(n));
        let e = prefs.entry_mut(&vm);
        match data["operation"].as_str() {
            Some("qemu-resource-save") => {
                if !data.as_object().is_some_and(|o| {
                    o.len() == 5
                        && ["operation", "name", "cpus", "memory", "disk_gib"]
                            .iter()
                            .all(|k| o.contains_key(*k))
                }) {
                    return Err(Error::Invalid);
                }
                let r:Resources=serde_json::from_value(json!({"cpus":data["cpus"],"memory":data["memory"],"disk_gib":data["disk_gib"]})).map_err(|_|Error::Invalid)?;
                r.validate()?;
                if r.disk_gib < vm.geometry.as_ref().ok_or(Error::Invalid)?.gib {
                    return Err(Error::Project("Уменьшение диска не поддерживается"));
                }
                e.resources = Some(r);
            }
            Some("qemu-network-save") => {
                if !data.as_object().is_some_and(|o| {
                    o.len() == 3
                        && ["operation", "name", "route"]
                            .iter()
                            .all(|k| o.contains_key(*k))
                }) {
                    return Err(Error::Invalid);
                }
                if data["route"].is_null() {
                    e.proxy = None;
                } else {
                    self.check_proxy_support(name)?;
                    let route = data["route"].clone();
                    Route::parse(route.clone())?;
                    e.proxy = Some(route);
                }
            }
            Some("qemu-filter-save") => {
                if !data.as_object().is_some_and(|o| {
                    o.len() == 3
                        && ["operation", "name", "filter"]
                            .iter()
                            .all(|k| o.contains_key(*k))
                }) {
                    return Err(Error::Invalid);
                }
                let filter: Filter =
                    serde_json::from_value(data["filter"].clone()).map_err(|_| Error::Invalid)?;
                filter.validate()?;
                e.filter = Some(filter);
            }
            Some("qemu-environment-save") => {
                if !data.as_object().is_some_and(|o| {
                    o.len() == 3
                        && ["operation", "name", "environment"]
                            .iter()
                            .all(|k| o.contains_key(*k))
                }) {
                    return Err(Error::Invalid);
                }
                let env: Environment = serde_json::from_value(data["environment"].clone())
                    .map_err(|_| Error::Invalid)?;
                env.validate()?;
                e.pending_environment = Some(env);
                e.environment_error = None;
                e.environment_armed = false;
            }
            _ => return Err(Error::Invalid),
        }
        prefs.save(&self.runtime.root)?;
        self.proxy_request = None;
        // Switching off network closes any active approved tunnel immediately,
        // never merely schedules an offline mode while permitting old traffic.
        if data["operation"] == "qemu-network-save" && data["route"].is_null() {
            if let Some(generation) = self.runtime.pool.proxy_view(name)["generation"].as_u64() {
                self.runtime.pool.revoke_proxy(name, generation)?;
            }
        }
        // Already stopped => commit immediately; while running => stage until
        // next start/restart. Never resize or change the live QEMU record.
        if data["operation"] == "qemu-resource-save"
            && self.runtime.pool.pool().admitted(name).is_ok()
        {
            self.apply_pending_resources(name, permit)?;
        }
        self.catalog(false)
    }
    pub(super) fn stage_initial_environment(&mut self, name: &str, env: Environment) -> Result<()> {
        env.validate()?;
        let vm = self.runtime.pool.pool().admitted(name)?;
        let mut prefs = Preferences::load(&self.runtime.root)?;
        let entry = prefs.entry_mut(&vm);
        entry.pending_environment = Some(env);
        entry.environment_error = None;
        entry.environment_armed = false;
        prefs.save(&self.runtime.root)
    }
    /// Only a successfully spawned new VM generation may arm a saved
    /// environment. Saving while running can never mutate that generation.
    pub(super) fn arm_pending_environment(&mut self, name: &str) -> Result<()> {
        let record = self.runtime.pool.pool().record(name)?;
        let mut prefs = Preferences::load(&self.runtime.root)?;
        if prefs
            .entry(record)
            .is_some_and(|e| e.pending_environment.is_some())
        {
            let e = prefs.entry_mut(record);
            e.environment_armed = true;
            e.environment_error = None;
            prefs.save(&self.runtime.root)?;
        }
        Ok(())
    }
    pub(super) fn process_pending_environment(&mut self) -> Result<()> {
        let mut prefs = Preferences::load(&self.runtime.root)?;
        let candidates = prefs
            .entries
            .iter()
            .filter_map(|(name, e)| {
                if e.environment_armed && e.environment_error.is_none() {
                    e.pending_environment
                        .as_ref()
                        .map(|settings| (name.clone(), e.identity, settings.clone()))
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        if candidates.is_empty() {
            return Ok(());
        }
        let qemu = self.runtime.catalog_snapshot()?.qemu;
        let running = qemu["vms"].as_array().ok_or(Error::Invalid)?;
        for (name, identity, settings) in candidates {
            let Some(vm) = running
                .iter()
                .find(|row| row["name"] == name && row["state"] == "Running")
            else {
                continue;
            };
            let record = self.runtime.pool.pool().record(&name)?;
            if record.dir != identity {
                continue;
            }
            // Readiness is independently pinned to the current guest. A
            // pending VM/SSH never causes an uncontrolled retry or network.
            if !record.hardware.ssh {
                prefs.entries.get_mut(&name).unwrap().environment_error =
                    Some("Включите локальное SSH-управление VM и повторите сохранение.".into());
                prefs.save(&self.runtime.root)?;
                continue;
            }
            if vm["ready"] != true {
                continue;
            }
            if self
                .runtime
                .pool
                .clean_ssh_info(&name)
                .ok()
                .and_then(|v| v["local_ssh"]["state"].as_str().map(str::to_owned))
                .as_deref()
                != Some("ready")
            {
                continue;
            }
            let e = prefs.entries.get_mut(&name).unwrap();
            match self.runtime.pool.clean_apply_environment(&name, &settings) {
                Ok(()) => {
                    e.environment = Some(settings);
                    e.pending_environment = None;
                    e.environment_error = None;
                    e.environment_armed = false;
                }
                Err(Error::Project(reason)) => {
                    e.environment_error = Some(reason.chars().take(180).collect())
                }
                Err(_) => {
                    e.environment_error = Some(
                        "Ubuntu не подтвердила изменение настроек. Повторите сохранение.".into(),
                    )
                }
            }
            prefs.save(&self.runtime.root)?;
            // One bounded SSH operation per tick.
            break;
        }
        Ok(())
    }
    pub(super) fn check_proxy_support(&self, name: &str) -> Result<()> {
        if self
            .runtime
            .root
            .marker_read(name, "mount-service")?
            .as_deref()
            != Some(self.runtime.relay.version.as_bytes())
        {
            return Err(Error::Project(
                "Для этого образа нет подтверждённого гостевого канала прокси",
            ));
        }
        Ok(())
    }
    pub(super) fn saved_route(&self, name: &str) -> Result<Option<Route>> {
        let record = self.runtime.pool.pool().record(name)?;
        let route = Preferences::load(&self.runtime.root)?.route(record)?;
        if route.is_some() {
            self.check_proxy_support(name)?;
        }
        Ok(route)
    }
    pub(super) fn has_pending_resources(&self, name: &str) -> Result<bool> {
        let record = self.runtime.pool.pool().record(name)?;
        Ok(Preferences::load(&self.runtime.root)?
            .pending(record)
            .is_some())
    }
    pub(super) fn apply_pending_resources(
        &mut self,
        name: &str,
        permit: &OwnerPermit,
    ) -> Result<()> {
        let mut prefs = Preferences::load(&self.runtime.root)?;
        let vm = self.runtime.pool.pool().admitted(name)?;
        let Some(r) = prefs.pending(&vm).cloned() else {
            return Ok(());
        };
        r.validate()?;
        let disk = vm.geometry.as_ref().ok_or(Error::Invalid)?.gib;
        if r.disk_gib < disk {
            return Err(Error::Project(
                "Диск был изменён; откройте настройки ресурсов",
            ));
        }
        if r.cpus != vm.hardware.cpus || r.memory != vm.hardware.memory {
            let req = super::super::workspace::Request::parse(
                json!({"operation":"qemu-configure-hardware","name":name,"cpus":r.cpus,"memory":r.memory,"ssh":vm.hardware.ssh,"bridge":false}),
            )?;
            self.runtime.group_request(req, permit)?;
        }
        if r.disk_gib > disk {
            let req = super::super::workspace::Request::parse(
                json!({"operation":"qemu-resize-disk","name":name,"disk_gib":r.disk_gib}),
            )?;
            self.runtime.group_request(req, permit)?;
        }
        prefs.entry_mut(&vm).resources = None;
        prefs.save(&self.runtime.root)
    }
}
