//! Owner-only persistent VM settings; the runtime applies resource changes
//! only against the pinned stopped VM, never mutating a running QEMU process.
use super::LocalOwner;
use crate::owner::approved_proxy::Route;
use crate::owner::lyra_filter::{Filter, PrivacyContext, PrivacyPolicy};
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
fn valid_display_name(name: &str) -> bool {
    !name.is_empty() && name == name.trim() && name.len() <= 192 && name.chars().count() <= 80
        && !name.chars().any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
}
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
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all="snake_case")]
enum PaseoPhase { Pending, Arming, Waiting, Attempting, Staged, Failed, Ambiguous }
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PaseoIntent { phase: PaseoPhase, boot: Option<String>, deadline: Option<u64> }
impl PaseoIntent {
    fn new()->Self{Self{phase:PaseoPhase::Pending,boot:None,deadline:None}}
    fn valid(&self)->bool {
        let boot_valid=self.boot.as_ref().is_some_and(|s|s.len()==32&&s.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f')));
        match self.phase{
            PaseoPhase::Pending|PaseoPhase::Arming=>self.boot.is_none()&&self.deadline.is_none(),
            PaseoPhase::Waiting|PaseoPhase::Attempting|PaseoPhase::Staged=>boot_valid&&self.deadline.is_some(),
            PaseoPhase::Failed|PaseoPhase::Ambiguous=>self.boot.is_none()||boot_valid,
        }
    }
    fn interrupted(&mut self)->bool {
        if matches!(self.phase,PaseoPhase::Arming|PaseoPhase::Attempting){self.phase=PaseoPhase::Ambiguous;true}else{false}
    }
    fn public(&self)->Value{
        json!({"state":match self.phase{
            PaseoPhase::Pending|PaseoPhase::Arming|PaseoPhase::Waiting|PaseoPhase::Attempting=>"pending",
            PaseoPhase::Staged=>"staged",PaseoPhase::Failed=>"failed",PaseoPhase::Ambiguous=>"ambiguous",
        }})
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Entry {
    identity: (u64, u64),
    #[serde(default, skip_serializing_if = "Option::is_none")]
    display_name: Option<String>,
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
    #[serde(default,skip_serializing_if="Option::is_none")]
    paseo_first_boot: Option<PaseoIntent>,
}
/// Defaults are a reusable owner form profile, not a VM image or snapshot.
/// They never alter existing VMs or trigger creation, cloning or boot.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct VmDefaults {
    pub cpus: u32,
    pub memory: u32,
    pub disk_gib: u32,
    pub environment: Environment,
}
impl Default for VmDefaults {
    fn default() -> Self {
        Self { cpus: 2, memory: 4096, disk_gib: 16,
            environment: Environment { region: "utc".into(), language: "utc".into(), timezone: "utc".into() } }
    }
}
impl VmDefaults {
    fn validate(&self) -> Result<()> {
        Resources { cpus: self.cpus, memory: self.memory, disk_gib: self.disk_gib }.validate()?;
        self.environment.validate()
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::owner) struct Preferences {
    version: u32,
    entries: BTreeMap<String, Entry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    defaults: Option<VmDefaults>,
    // Local owner selection only; no connection attributes or credentials.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    host_paseo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    global_filter: Option<PrivacyPolicy>,
}
impl Preferences {
    pub fn load(root: &StateRoot) -> Result<Self> {
        let Some(raw) = root.read(PATH)? else {
            return Ok(Self {
                version: 1,
                entries: BTreeMap::new(),
                defaults: None,
                host_paseo: None,
                global_filter: None,
            });
        };
        let p: Self =
            serde_json::from_value(crate::strict_json::parse(&raw).map_err(|_| Error::Invalid)?)
                .map_err(|_| Error::Invalid)?;
        if p.version != 1 || p.entries.len() > 128 {
            return Err(Error::Invalid);
        }
        if let Some(defaults) = &p.defaults { defaults.validate()?; }
        if let Some(filter) = &p.global_filter { filter.validate()?; }
        if p.host_paseo.as_deref().is_some_and(|s|!crate::owner::paseo_host::path_text(s)){return Err(Error::Invalid);}
        for (name, e) in &p.entries {
            if !crate::vm_registry::valid_vm_name(name) {
                return Err(Error::Invalid);
            }
            if e.display_name.as_deref().is_some_and(|name| !valid_display_name(name)) { return Err(Error::Invalid); }
            if e.paseo_first_boot.as_ref().is_some_and(|i|!i.valid()){return Err(Error::Invalid);}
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
        let raw=serde_json::to_vec(self).map_err(|_|Error::Invalid)?;
        root.write(PATH,&raw)?;
        root.sync_owner_preferences(&raw)
    }
    pub(super) fn host_paseo(&self) -> Option<&str> { self.host_paseo.as_deref() }
    pub(super) fn set_host_paseo(&mut self, root: &StateRoot, selection: Option<String>) -> Result<()> {
        if selection.as_deref().is_some_and(|s|!crate::owner::paseo_host::path_text(s)){return Err(Error::Invalid);}
        self.host_paseo=selection;self.save(root)
    }
    pub(in crate::owner) fn global_filter(&self) -> Option<&PrivacyPolicy> { self.global_filter.as_ref() }
    pub(super) fn set_global_filter(&mut self, root: &StateRoot, value: &Value) -> Result<Value> {
        let filter: PrivacyPolicy = serde_json::from_value(value.clone()).map_err(|_| Error::Invalid)?;
        filter.validate()?;
        self.global_filter = Some(filter);
        self.save(root)?;
        Ok(json!({"global_filter":self.global_filter}))
    }
    pub(super) fn defaults(&self) -> VmDefaults { self.defaults.clone().unwrap_or_default() }
    pub(super) fn set_defaults(&mut self, root: &StateRoot, value: &Value) -> Result<Value> {
        let defaults: Option<VmDefaults> = serde_json::from_value(value.clone()).map_err(|_| Error::Invalid)?;
        if let Some(defaults) = &defaults { defaults.validate()?; }
        self.defaults = defaults;
        self.save(root)?;
        Ok(json!({"vm_defaults":self.defaults()}))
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
                display_name: None,
                resources: None,
                proxy: None,
                filter: None,
                environment: None,
                pending_environment: None,
                environment_error: None,
                environment_armed: false,
                paseo_first_boot: None,
            });
        if e.identity != vm.dir {
            *e = Entry {
                identity: vm.dir,
                display_name: None,
                resources: None,
                proxy: None,
                filter: None,
                environment: None,
                pending_environment: None,
                environment_error: None,
                environment_armed: false,
                paseo_first_boot: None,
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
            json!({"display_name":e.and_then(|e|e.display_name.as_ref()),"resources":e.and_then(|e|e.resources.as_ref()),"proxy":route.map(|r|r.review()["route"].clone()),"filter":e.and_then(|e|e.filter.clone()).unwrap_or_default(),"filter_configured":e.is_some_and(|e|e.filter.is_some()),"environment":e.and_then(|e|e.environment.as_ref()),"environment_pending":e.and_then(|e|e.pending_environment.as_ref()),"environment_error":e.and_then(|e|e.environment_error.as_ref()),"environment_armed":e.is_some_and(|e|e.environment_armed),"paseo_first_boot":e.and_then(|e|e.paseo_first_boot.as_ref()).map(PaseoIntent::public)}),
        )
    }
    pub(in crate::owner) fn filter_text(&self, vm:&RegisteredVm,text:&str,home:&std::path::Path,hostname:&str,context:&PrivacyContext)->String {
        if let Some(policy)=&self.global_filter {
            policy.apply_in(text,home,hostname,context)
        } else {
            self.entry(vm).and_then(|e|e.filter.clone()).unwrap_or_default().apply_with_mounts(text,home,hostname,&context.mounts)
        }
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
        if data["operation"] == "qemu-filter-save" && prefs.global_filter.is_some() {
            return Err(Error::Project("Настройки приватности общие для всех VM"));
        }
        let e = prefs.entry_mut(&vm);
        match data["operation"].as_str() {
            Some("qemu-name-save") => {
                if !data.as_object().is_some_and(|o| o.len() == 3 && ["operation", "name", "display_name"].iter().all(|k| o.contains_key(*k))) { return Err(Error::Invalid); }
                let title = data["display_name"].as_str().ok_or(Error::Invalid)?;
                if !valid_display_name(title) { return Err(Error::Invalid); }
                e.display_name = Some(title.to_owned());
            }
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
                    return Err(Error::Project("Сначала подтвердите и выполните уменьшение диска отдельно"));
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

fn paseo_now()->Result<u64>{Ok(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|_|Error::Invalid)?.as_secs())}
impl LocalOwner {
    /// Called only by explicitly opted-in new creation, before its first start.
    pub(super) fn check_initial_paseo(&self,data:&Value)->Result<()> {
        if data["ssh"]!=true || data["network"]!="offline" || data["projects"].as_array().is_none_or(|a|!a.is_empty()) {
            return Err(Error::Project("Paseo first boot requires isolated offline VM and local SSH"));
        }
        let skills=self.runtime.root.read("skills/registry.json")?;
        if !lyra_runtime_core::skill_registry_schema::enabled_ids(skills.as_deref())?.is_empty(){
            return Err(Error::Project("Disable enabled skills before isolated Paseo first boot"));
        }
        crate::release_bundle::paseo_pack::Pack::cached(&self.runtime.root)?;
        Ok(())
    }
    pub(super) fn stage_initial_paseo(&mut self,name:&str)->Result<()> {
        let record=self.runtime.pool.pool().admitted(name)?;
        let mut prefs=Preferences::load(&self.runtime.root)?;
        let entry=prefs.entry_mut(&record);
        if entry.paseo_first_boot.is_some(){return Err(Error::Invalid);}
        entry.paseo_first_boot=Some(PaseoIntent::new());
        prefs.save(&self.runtime.root)
    }
    /// Durable pre-launch claim. Alternative network/proposal/restart paths
    /// consume the once-only intent without touching the guest.
    pub(super) fn begin_paseo_boot(&mut self,name:&str,eligible:bool)->Result<bool>{
        let record=self.runtime.pool.pool().record(name)?;
        let mut prefs=Preferences::load(&self.runtime.root)?;
        let Some(old)=prefs.entry(record).and_then(|e|e.paseo_first_boot.as_ref()) else{return Ok(false)};
        if old.phase!=PaseoPhase::Pending {return Ok(false);}
        let intent=prefs.entry_mut(record).paseo_first_boot.as_mut().unwrap();
        intent.phase=if eligible {PaseoPhase::Arming}else{PaseoPhase::Failed};
        prefs.save(&self.runtime.root)?;Ok(eligible)
    }
    pub(super) fn finish_paseo_boot(&mut self,name:&str,armed:bool)->Result<()>{
        if !armed{return Ok(());}
        let terminal=self.runtime.pool.terminal(name).ok();
        let record=self.runtime.pool.pool().record(name)?;
        let mut prefs=Preferences::load(&self.runtime.root)?;
        let intent=prefs.entry_mut(record).paseo_first_boot.as_mut().ok_or(Error::Invalid)?;
        if intent.phase!=PaseoPhase::Arming{return Err(Error::Invalid);}
        intent.boot=terminal;
        if intent.boot.is_some(){intent.deadline=Some(paseo_now()?.checked_add(180).ok_or(Error::Invalid)?); }
        intent.phase=if intent.boot.is_some(){PaseoPhase::Waiting}else{PaseoPhase::Ambiguous};
        prefs.save(&self.runtime.root)
    }
    pub(super) fn cancel_waiting_paseo(&mut self,name:&str)->Result<()>{
        let record=self.runtime.pool.pool().record(name)?;
        let mut prefs=Preferences::load(&self.runtime.root)?;
        if prefs.entry(record).and_then(|e|e.paseo_first_boot.as_ref()).is_some_and(|i|i.phase==PaseoPhase::Waiting){
            prefs.entry_mut(record).paseo_first_boot.as_mut().unwrap().phase=PaseoPhase::Failed;
            prefs.save(&self.runtime.root)?;
        }
        Ok(())
    }
    pub(super) fn paseo_manual_allowed(&self,name:&str)->Result<bool>{
        let record=self.runtime.pool.pool().record(name)?;
        let prefs=Preferences::load(&self.runtime.root)?;
        Ok(!prefs.entry(record).and_then(|e|e.paseo_first_boot.as_ref()).is_some_and(|i|matches!(i.phase,PaseoPhase::Arming|PaseoPhase::Waiting|PaseoPhase::Attempting)))
    }
    pub(super) fn process_pending_paseo(&mut self)->Result<()> {
        let mut prefs=Preferences::load(&self.runtime.root)?;
        let candidates=prefs.entries.iter().filter_map(|(name,e)|
            e.paseo_first_boot.as_ref().filter(|i|matches!(i.phase,PaseoPhase::Arming|PaseoPhase::Waiting|PaseoPhase::Attempting))
                .map(|i|(name.clone(),e.identity,i.clone()))).collect::<Vec<_>>();
        for (name,identity,intent) in candidates {
            let Ok(record)=self.runtime.pool.pool().record(&name) else{continue};
            if record.dir!=identity{continue;}
            if matches!(intent.phase,PaseoPhase::Arming|PaseoPhase::Attempting) {
                // A previous launch/attempt may have crossed a crash or
                // publication boundary. Never guess its outcome or retry.
                prefs.entry_mut(record).paseo_first_boot.as_mut().unwrap().interrupted();
                prefs.save(&self.runtime.root)?;continue;
            }
            let terminal=self.runtime.pool.terminal(&name).ok();
            let record=self.runtime.pool.pool().record(&name)?;
            let now=paseo_now()?;
            if terminal!=intent.boot || intent.deadline.is_none_or(|d|now>=d||d.saturating_sub(now)>180) {
                prefs.entry_mut(record).paseo_first_boot.as_mut().unwrap().phase=PaseoPhase::Failed;
                prefs.save(&self.runtime.root)?;continue;
            }
            if self.runtime.pool.clean_ssh_info(&name).ok().and_then(|v|v["local_ssh"]["state"].as_str().map(str::to_owned)).as_deref()!=Some("ready") {continue;}
            if self.runtime.pool.clean_paseo_scope(&name,terminal.as_deref().ok_or(Error::Invalid)?).is_err(){
                let record=self.runtime.pool.pool().record(&name)?;
                prefs.entry_mut(record).paseo_first_boot.as_mut().unwrap().phase=PaseoPhase::Failed;
                prefs.save(&self.runtime.root)?;continue;
            }
            let record=self.runtime.pool.pool().record(&name)?;
            // Reserve attempt durably BEFORE the fixed adapter reads/cache
            // transfers anything. Failure thereafter may have staged files.
            prefs.entry_mut(record).paseo_first_boot.as_mut().unwrap().phase=PaseoPhase::Attempting;
            prefs.save(&self.runtime.root)?;
            let result=self.runtime.pool.clean_stage_paseo(&name,terminal.as_deref().ok_or(Error::Invalid)?);
            let record=self.runtime.pool.pool().record(&name)?;
            prefs.entry_mut(record).paseo_first_boot.as_mut().unwrap().phase=if result.is_ok(){PaseoPhase::Staged}else{PaseoPhase::Ambiguous};
            prefs.save(&self.runtime.root)?;
            break; // At most one bounded package stage per owner tick.
        }
        Ok(())
    }
}
#[cfg(test)]
mod paseo_first_boot_tests {
    use super::*;
    #[test] fn exact_phases_and_private_generation(){
        let mut i=PaseoIntent::new();assert!(i.valid());assert_eq!(i.public(),json!({"state":"pending"}));
        i.phase=PaseoPhase::Waiting;assert!(!i.valid());
        i.boot=Some("ab".repeat(16));i.deadline=Some(100);assert!(i.valid());assert_eq!(i.public(),json!({"state":"pending"}));
        i.phase=PaseoPhase::Attempting;assert!(i.valid());
        let raw=serde_json::to_vec(&i).unwrap();let mut restored:PaseoIntent=serde_json::from_slice(&raw).unwrap();
        assert!(restored.interrupted());assert_eq!(restored.public(),json!({"state":"ambiguous"}));assert!(!restored.interrupted());
        i.phase=PaseoPhase::Arming;i.boot=None;i.deadline=None;assert!(i.valid());assert!(i.interrupted());
        i.boot=Some("ab".repeat(16));i.deadline=Some(100);
        i.phase=PaseoPhase::Staged;assert_eq!(i.public(),json!({"state":"staged"}));
    }
}
