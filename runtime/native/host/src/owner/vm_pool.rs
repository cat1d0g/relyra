//! Direct native VM pool transaction domain. The eventual owner Runtime moves
//! its one QMP registry into this service. No network listener, FFI, temporary
//! second state writer, or guest-supplied path. Each method requires exclusive
//! pool admission (`&mut self`); the owner schedules long disk/ISO operations
//! on a blocking execution lane, not the inherited state-pipe reader.
use super::vm_store::{shares_bytes, Hardware, Network, Profile, RegisteredVm, Share, VmStore};
use crate::{
    disk_provision,
    error::{Error, Result},
    provision,
    qmp_registry::Registry,
    vm_registry::valid_vm_name,
};
use lyra_runtime_core::{vm_lifecycle::HardwareUpdate, HostTarget};
use serde_json::{json, Value};
use std::{collections::HashMap, os::unix::fs::MetadataExt};

const BUSY: Error = Error::Project("Дождитесь завершения операции этой VM");
const STOPPED: Error = Error::Project("Сначала выключите VM");
const UNKNOWN: Error = Error::Project("Unknown preview VM");

/// The caller is the trusted installed runtime's reviewed relay-release gate;
/// never deserialize this object from owner/guest requests. The existing
/// static ELF architecture+digest check and gzip encoding remain outside the
/// pool until that release preparation is consolidated too.
pub(crate) struct ReviewedRelay {
    encoded: String,
    pub(super) version: String,
    pub(super) supports_live_files: bool,
}
impl ReviewedRelay {
    /// Same reviewed local guest ELF and gzip encoding as the ordinary
    /// launcher. The private controller supplies its already staged asset;
    /// the owner independently validates architecture and computes version.
    pub(crate) fn from_asset(raw: &[u8], target: &HostTarget) -> Result<Self> {
        use lyra_runtime_core::elf::{validate, Role};
        use sha2::{Digest, Sha256};
        let machine = match target.guest_arch { "aarch64" => 183, "x86_64" => 62, _ => return Err(Error::Invalid) };
        validate(raw, machine, Role::GuestRelease).map_err(|_| Error::Invalid)?;
        let version = format!("fuse-rust-1-{}", &crate::hex(&Sha256::digest(raw))[..16]);
        let mut reviewed=Self::from_reviewed_release(crate::release_bundle::relay::encoded(raw)?,version)?;
        let marker=b"{\"ordinary_live\":true,";
        reviewed.supports_live_files=raw.windows(marker.len()).any(|part|part==marker);
        Ok(reviewed)
    }
    pub(crate) fn from_reviewed_release(encoded: String, version: String) -> Result<Self> {
        if encoded.is_empty()
            || encoded.len() > 3 * 1024 * 1024
            || !encoded.len().is_multiple_of(4)
            || !encoded
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b))
            || !version
                .strip_prefix("fuse-rust-1-")
                .is_some_and(|s| crate::projects::hex_lower(s, 16, 16))
        {
            return Err(Error::Invalid);
        }
        Ok(Self { encoded, version, supports_live_files: false })
    }
}

pub(crate) struct CreateVm {
    pub name: String,
    pub projects: Value,
    pub network: Network,
    pub hardware: Hardware,
    pub disk_gib: u32,
}
pub(crate) struct HardwareChange {
    pub memory: u32,
    pub cpus: Option<u32>,
    pub region: Option<String>,
    pub ssh: bool,
    pub bridge: bool,
    pub profile: Option<Profile>,
}
/// A lease represents the existing owner-approved host/harness busy gate.
/// No PID supplied by callers; stale handles cannot clear a newer lease.
#[cfg(test)]
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct VmLease {
    name: String,
    id: u64,
}

pub(crate) struct VmPool {
    store: VmStore,
    // The existing one registry, not a second registry for the same owner.
    qmp: Registry,
    records: HashMap<String, RegisteredVm>,
    errors: Vec<(String, &'static str)>,
    leases: HashMap<String, u64>,
    #[cfg(test)]
    next_lease: u64,
}
impl VmPool {
    pub(crate) fn load(store: VmStore, qmp: Registry) -> Result<Self> {
        // A crash during an exchange must be rolled back before this disk can
        // be admitted. Never recover a VM that QEMU still owns.
        for name in store.state.vm_names()? {
            if !qmp.owner_has_vm(&store.state,&name) {
                let _ = disk_provision::shrink::recover(&store.state,&name);
            }
        }
        let loaded = store.catalog()?;
        Ok(Self {
            store,
            qmp,
            records: loaded
                .records
                .into_iter()
                .map(|r| (r.name.clone(), r))
                .collect(),
            errors: loaded.errors,
            leases: HashMap::new(),
            #[cfg(test)]
            next_lease: 0,
        })
    }
    pub(crate) fn record(&self, name: &str) -> Result<&RegisteredVm> {
        self.records.get(name).ok_or(UNKNOWN)
    }
    pub(crate) fn catalog(&self) -> Value {
        let mut names: Vec<_> = self.records.keys().collect();
        names.sort();
        json!({"vms":names.iter().map(|name|self.records[*name].public()).collect::<Vec<_>>(),"errors":self.errors.iter().map(|(name,error)|json!({"name":name,"error":error})).collect::<Vec<_>>()})
    }
    pub(crate) fn snapshot_stopped(&self, name: &str) -> Result<RegisteredVm> {
        if self.qmp.owner_has_vm(&self.store.state, name) {
            return Err(Error::Project(
                "Live VM control is not available in the staged owner",
            ));
        }
        self.store.verify_record(self.record(name)?)
    }
    #[cfg(test)]
    pub(crate) fn reserve_external(&mut self, name: &str) -> Result<VmLease> {
        self.record(name)?;
        if self.leases.contains_key(name) {
            return Err(BUSY);
        }
        self.next_lease = self.next_lease.checked_add(1).ok_or(Error::Invalid)?;
        self.leases.insert(name.into(), self.next_lease);
        Ok(VmLease {
            name: name.into(),
            id: self.next_lease,
        })
    }
    #[cfg(test)]
    pub(crate) fn release_external(&mut self, lease: VmLease) -> Result<()> {
        if self.leases.get(&lease.name) != Some(&lease.id) {
            return Err(BUSY);
        }
        self.leases.remove(&lease.name);
        Ok(())
    }
    fn stopped(&self, name: &str) -> Result<&RegisteredVm> {
        let previous = self.record(name)?;
        if self.leases.contains_key(name) {
            return Err(BUSY);
        }
        if self.qmp.owner_has_vm(&self.store.state, name) {
            return Err(STOPPED);
        }
        Ok(previous)
    }
    pub(super) fn store(&self) -> &VmStore {
        &self.store
    }
    pub(super) fn admitted(&self, name: &str) -> Result<RegisteredVm> {
        self.store.verify_record(self.stopped(name)?)
    }
    fn publish(&mut self, name: &str) -> Result<Value> {
        let fresh = self.store.load(name)?;
        let public = fresh.public();
        self.records.insert(name.into(), fresh);
        self.errors.retain(|(n, _)| n != name);
        Ok(public)
    }
    fn reserved_ports(&self) -> Vec<u16> {
        self.records
            .values()
            .filter(|v| v.hardware.ssh)
            .filter_map(|v| v.ssh_port)
            .collect()
    }

    /// Stopped-only VM provisioning. The asset is not a request argument and
    /// the cache descriptor is obtained under the same authoritative StateRoot.
    /// Existing disk/seed writers are reused; if mount publication was attempted
    /// and failed, preserve recovery evidence rather than deleting uncertain data.
    pub(crate) fn create(&mut self, request: CreateVm, relay: &ReviewedRelay) -> Result<Value> {
        self.create_inner(request, relay, None, None)
    }
    pub(crate) fn create_authorized(
        &mut self,
        request: CreateVm,
        relay: &ReviewedRelay,
        session: &crate::projects::controller::Session,
    ) -> Result<Value> {
        self.create_inner(request, relay, None, Some(session))
    }
    pub(crate) fn create_status_fixture(
        &mut self,
        request: CreateVm,
        relay: &ReviewedRelay,
        asset: &crate::release_bundle::ReviewedStatusFilter,
    ) -> Result<Value> {
        if request.projects != json!([])
            || request.network.persisted() != b"\"offline\""
            || !request.hardware.ssh
            || request.hardware.bridge
            || request.hardware.region != "utc"
        {
            return Err(Error::Project(
                "Only synthetic pinned offline status fixture is admitted",
            ));
        }
        self.create_inner(request, relay, Some(asset), None)
    }
    fn create_inner(
        &mut self,
        request: CreateVm,
        relay: &ReviewedRelay,
        status: Option<&crate::release_bundle::ReviewedStatusFilter>,
        approval: Option<&crate::projects::controller::Session>,
    ) -> Result<Value> {
        let name = &request.name;
        if !valid_vm_name(name)
            || self.records.contains_key(name)
            || self.qmp.owner_has_vm(&self.store.state, name)
            || !lyra_runtime_core::vm_lifecycle::valid_disk_size(u64::from(request.disk_gib))
        {
            return Err(Error::Invalid);
        }
        request.hardware.validate()?;
        if !request.network.valid_request() {
            return Err(Error::Invalid);
        }
        let shares = match approval {
            Some(session) => self
                .store
                .approve_session_shares(session, &request.projects)?,
            None => self.store.approve_shares(&request.projects)?,
        };
        let target = HostTarget::current().map_err(Error::Project)?;
        let state = &self.store.state;
        let dir = state.owner_vm_create_dir(name)?;
        let md = dir.metadata()?;
        let identity = (md.dev(), md.ino());
        let disk = (|| -> Result<()> {
            let geom = disk_provision::prepare(&state.owner_vm_cache()?, &dir, request.disk_gib)?;
            let manifest = recipe(&target, request.disk_gib)?;
            let mut image = serde_json::to_vec_pretty(&manifest).map_err(|_| Error::Invalid)?;
            image.push(b'\n');
            state.disk_commit(name, &geom, None, &image)?;
            Ok(())
        })();
        if let Err(e)=disk { let _=state.owner_vm_remove(name,identity); return Err(e); }
        finish_created(&self.store,name,identity,request.hardware,request.network,&shares,relay,&self.reserved_ports(),status,|| {
            if let Some(session)=approval { self.store.recheck_session_shares(session,&shares)?; }
            Ok(())
        })?;
        self.publish(name)
    }

    pub(crate) fn configure_hardware(
        &mut self,
        name: &str,
        change: HardwareChange,
    ) -> Result<Value> {
        let record = self.admitted(name)?;
        apply_hardware(&self.store.state,name,record.dir,&record.hardware,record.raw_hardware.as_deref(),record.ssh_port,change,&self.reserved_ports())?;
        self.publish(name)
    }
    /// Stopped-only currently. Live SOCKS -> SOCKS replacement must move with
    /// the existing native gateway controller and its exact enable/ready gates,
    /// not be invented as a new persistence-only route.
    pub(crate) fn configure_network(&mut self, name: &str, network: Network) -> Result<Value> {
        if !network.valid_request() {
            return Err(Error::Invalid);
        }
        let record = self.admitted(name)?;
        self.store.state.owner_vm_compare_write(
            name,
            "network.json",
            record.raw_network.as_deref(),
            &network.persisted(),
            record.dir,
        )?;
        self.publish(name)
    }
    pub(crate) fn configure_shares(&mut self, name: &str, requests: &Value) -> Result<Value> {
        self.configure_shares_inner(name, requests, None)
    }
    pub(crate) fn configure_shares_authorized(
        &mut self,
        name: &str,
        requests: &Value,
        session: &crate::projects::controller::Session,
    ) -> Result<Value> {
        self.configure_shares_inner(name, requests, Some(session))
    }
    fn configure_shares_inner(
        &mut self,
        name: &str,
        requests: &Value,
        approval: Option<&crate::projects::controller::Session>,
    ) -> Result<Value> {
        let record = self.admitted(name)?;
        let shares = match approval {
            Some(session) => self.store.approve_session_shares(session, requests)?,
            None => self.store.approve_shares(requests)?,
        };
        apply_shares(&self.store,name,record.dir,record.revision.as_deref(),&shares,|| {
            if let Some(session)=approval { self.store.recheck_session_shares(session,&shares)?; }
            Ok(())
        })?;
        self.publish(name)
    }
    pub(crate) fn shrink_assessment(&self,name:&str)->Result<Value>{
        let record=self.admitted(name)?;
        let geometry=record.geometry.as_ref().ok_or(Error::Invalid)?;
        disk_provision::shrink::assess(&self.store.state,name,geometry)
    }
    pub(crate) fn shrink_disk(&mut self,name:&str,gib:u32)->Result<Value>{
        let record=self.admitted(name)?;
        let old=record.geometry.as_ref().ok_or(Error::Invalid)?;
        if !lyra_runtime_core::vm_lifecycle::valid_disk_size(u64::from(gib))||gib>=old.gib||record.manifest["disk_gib"].as_u64()!=Some(u64::from(old.gib)){return Err(Error::Invalid);}
        let mut manifest=record.manifest;manifest["disk_gib"]=json!(gib);
        let mut bytes=serde_json::to_vec_pretty(&manifest).map_err(|_|Error::Invalid)?;bytes.push(b'\n');
        let result=disk_provision::shrink::apply(&self.store.state,name,old,&record.raw_image,&bytes,gib)?;
        self.publish(name)?;Ok(result)
    }
    pub(crate) fn resize(&mut self, name: &str, gib: u32) -> Result<Value> {
        if !lyra_runtime_core::vm_lifecycle::valid_disk_size(u64::from(gib)) {
            return Err(Error::Invalid);
        }
        let record = self.admitted(name)?;
        let previous = record
            .geometry
            .as_ref()
            .ok_or(Error::State("VM disk geometry unavailable"))?;
        if record.manifest["disk_gib"].as_u64() != Some(u64::from(previous.gib)) {
            return Err(Error::State(
                "Метаданные диска не совпадают с фактическим размером",
            ));
        }
        if gib <= previous.gib {
            return Err(Error::Invalid);
        }
        let state = &self.store.state;
        let new = disk_provision::grow(&state.owner_vm_dir(name)?, previous, gib)?;
        let mut manifest = record.manifest;
        manifest["disk_gib"] = json!(gib);
        let mut bytes = serde_json::to_vec_pretty(&manifest).map_err(|_| Error::Invalid)?;
        bytes.push(b'\n');
        state
            .disk_commit(name, &new, Some(&record.raw_image), &bytes)
            .map_err(|_| Error::State("Диск увеличен, но не удалось обновить image.json"))?;
        self.publish(name)
    }
    pub(crate) fn remove(&mut self, name: &str) -> Result<()> {
        let record = self.admitted(name)?;
        self.store.state.owner_vm_remove(name, record.dir)?;
        self.records.remove(name);
        let _ = super::guest_mac::forget(&self.store.state, name);
        Ok(())
    }
    /// Existing pinned SSH identity is validated by StateRoot.ssh_load. This
    /// returns only the owner-visible alias/port. Active reachability through
    /// the ordinary local SSH client belongs to the actual live VM adapter.
    pub(crate) fn ssh_identity(&self, name: &str) -> Result<(String, u16)> {
        let record = self.store.verify_record(self.record(name)?)?;
        let port = record
            .ssh_port
            .filter(|_| record.hardware.ssh)
            .ok_or(Error::Project("Локальный SSH не включён для этой VM"))?;
        Ok((record.name, port))
    }
}

/// The same stopped-state publication transaction for the direct and ordinary
/// state owner. The caller has already prepared and committed the disk under
/// its exclusive stopped reservation. Never remove uncertain published state.
#[allow(clippy::too_many_arguments)]
pub(crate) fn finish_created(store: &VmStore, name: &str, identity: (u64,u64), mut hardware: Hardware,
    network: Network, shares: &[Share], relay: &ReviewedRelay, ports: &[u16],
    status: Option<&crate::release_bundle::ReviewedStatusFilter>, recheck: impl Fn() -> Result<()>) -> Result<()> {
    let state=&store.state;
    let mut publication_attempted=false;
    let result=(|| -> Result<()> {
        if state.owner_vm_identity(name)?!=identity { return Err(Error::State("VM directory changed during creation")); }
        hardware.validate()?;
        if !network.valid_request() { return Err(Error::Invalid); }
        hardware.pending.clear();
        if hardware.region!="utc" { hardware.pending.push(lyra_runtime_core::vm_lifecycle::Device::Region); }
        store.checked_shares(shares,true)?; recheck()?;
        let target=HostTarget::current().map_err(Error::Project)?;
        state.owner_vm_compare_write(name,"network.json",None,&network.persisted(),identity)?;
        let ssh=if hardware.ssh { state.ssh_prepare(name,ports,true)?.1.ok_or(Error::State("Missing seed SSH identity"))? } else { Value::Null };
        state.owner_vm_compare_write(name,"host-bridge.json",None,if hardware.bridge {b"true"} else {b"false"},identity)?;
        state.owner_vm_compare_write(name,"hardware.json",None,&hardware.persisted(),identity)?;
        let seed=json!({"create":true,"name":name,"shares":shares.iter().map(Share::guest).collect::<Vec<_>>(),"network":network.public()["network"],"ssh":ssh,"bridge":hardware.bridge,"arch":target.guest_arch,"relay":relay.encoded});
        let (stage,fd,path)=state.owner_vm_mount_stage(name,identity)?;
        let built=match status { Some(asset)=>provision::seed_status_fixture(&path,&seed,asset),None=>provision::seed_from_document(&path,&seed) }
            .and_then(|_|state.owner_vm_stage_shares(&fd,&shares_bytes(shares)))
            .and_then(|_| { if hardware.ssh {state.ssh_forget_guest(name)?;} store.checked_shares(shares,true)?; recheck() });
        if let Err(e)=built {let _=state.owner_vm_clean_stage(name,&stage,identity,&fd);return Err(e);}
        publication_attempted=true;
        state.mount_commit(name,&stage,true,None)?;
        let _=state.owner_vm_clean_stage(name,&stage,identity,&fd);
        state.marker_write(name,"mount-service",relay.version.as_bytes())?;
        Ok(())
    })();
    if result.is_err() && !publication_attempted { let _=state.owner_vm_remove(name,identity); }
    result
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_hardware(state:&crate::state::StateRoot,name:&str,identity:(u64,u64),previous:&Hardware,
    raw:Option<&[u8]>,ssh_port:Option<u16>,change:HardwareChange,ports:&[u16]) -> Result<bool> {
    let mut hardware=previous.update(change.memory,change.cpus.unwrap_or(previous.cpus),change.region.unwrap_or_else(||previous.region.clone()),change.ssh,change.bridge,change.profile)?;
    let update=HardwareUpdate {region_changed:hardware.region!=previous.region,ssh:hardware.ssh,has_keys:ssh_port.is_some(),bridge:hardware.bridge,was_bridge:previous.bridge};
    update.apply(&previous.pending,
        ||state.marker_write(name,"ssh-bootstrap",b"pending"),
        ||state.ssh_prepare(name,ports,false).map(|_|()),
        ||Ok(state.marker_read(name,"ssh-bootstrap")?.is_some()),
        |pending| {hardware.pending=pending;state.owner_vm_compare_write(name,"hardware.json",raw,&hardware.persisted(),identity)})
}

pub(crate) fn apply_shares(store:&VmStore,name:&str,identity:(u64,u64),revision:Option<&str>,shares:&[Share],recheck:impl Fn()->Result<()>) -> Result<String> {
    let revision=revision.ok_or(Error::Project("Эта VM не поддерживает безопасную перенастройку папок"))?;
    let state=&store.state;
    store.checked_shares(shares,true)?;recheck()?;
    let (stage,fd,path)=state.owner_vm_mount_stage(name,identity)?;
    let seed=json!({"create":false,"shares":shares.iter().map(Share::guest).collect::<Vec<_>>()});
    let built=provision::seed_from_document(&path,&seed)
        .and_then(|_|state.owner_vm_stage_shares(&fd,&shares_bytes(shares)))
        .and_then(|_|store.checked_shares(shares,true)).and_then(|_|recheck());
    if let Err(e)=built {let _=state.owner_vm_clean_stage(name,&stage,identity,&fd);return Err(e);}
    let committed=state.mount_commit(name,&stage,false,Some(revision))?;
    let _=state.owner_vm_clean_stage(name,&stage,identity,&fd);
    Ok(committed)
}

pub(crate) fn recipe(target: &HostTarget, gib: u32) -> Result<Value> {
    disk_provision::manifest(target, gib)
}

include!("vm_live.rs");

#[path = "clean_vm.rs"]
mod clean_vm;
pub(super) use clean_vm::LiveCommonPrepared;
