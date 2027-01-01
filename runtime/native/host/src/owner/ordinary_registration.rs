//! Ordinary owner registration and boot seal. The one QMP registry owns
//! these receipts; there is no second persistent writer or runtime mode.
//! Existing network/profile compatibility is selected read-only, before any
//! mutation. Network bytes never enter the receipt returned to Python.
use super::vm_store::{Hardware, Share, VmStore};
use crate::{
    disk_provision,
    error::{Error, Result},
    state::StateRoot,
};
use lyra_runtime_core::vm_lifecycle::default_profile;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{path::Path, sync::Arc};

const STALE: Error = Error::Project("Конфигурация VM изменилась; перезапустите Runtime");
const INVALID_SHARES: Error = Error::Project("Invalid approved folder list");

#[derive(Clone, PartialEq, Eq)]
struct Input {
    identity: (u64, u64),
    files: [(u64, u64); 3],
    image: Vec<u8>,
    hardware: Option<Vec<u8>>,
    shares: Option<Vec<u8>>,
    revision: Option<String>,
    bridge: Option<Vec<u8>>,
    network: Option<[u8; 32]>,
    ssh: Option<u16>,
}
impl Input {
    fn read(state: &StateRoot, name: &str) -> Result<Self> {
        let identity = state.owner_vm_identity(name)?;
        let read = |leaf: &str| {
            let path = format!("vms/{name}/{leaf}");
            // Exactly the previous ordinary read RPC policy: historical
            // image/bridge metadata may be owner-readable 0644, never writable
            // by another identity. Hardware/network retain private 0600.
            match crate::vm_registry::vm_file(&path) {
                Some(false) => state.read_reference(&path),
                Some(true) => state.read(&path),
                None => Err(Error::Invalid),
            }
        };
        let files = state
            .owner_vm_file_ids(name)
            .map_err(|_| Error::Project("Incomplete preview disk"))?;
        let image =
            read("image.json")?.ok_or(Error::Project("Unexpected preview image metadata"))?;
        let (shares, revision) = state.mount_shares(name)?;
        let input = Self {
            identity,
            files,
            image,
            hardware: read("hardware.json")?,
            shares,
            revision,
            bridge: read("host-bridge.json")?,
            network: read("network.json")?.map(|raw| Sha256::digest(raw).into()),
            ssh: state.ssh_load(name)?,
        };
        if state.owner_vm_identity(name)? != identity || state.owner_vm_file_ids(name)? != files {
            return Err(STALE);
        }
        Ok(input)
    }
    fn stable_eq(&self, v: &Self) -> bool {
        self.identity == v.identity
            && self.files == v.files
            && self.image == v.image
            && self.shares == v.shares
            && self.revision == v.revision
            && self.bridge == v.bridge
            && self.network == v.network
            && self.ssh == v.ssh
    }
}

/// The ordinary compatibility reader historically used Python JSON. A
/// strict parse failure selects that exact read-time codec (including old
/// duplicate-last documents); it is not a retry of a native failed effect.
/// Nondefault profile remains entirely in the existing adapter.
fn decoded(raw: Option<&[u8]>) -> Result<Option<Value>> {
    raw.map(crate::strict_json::parse)
        .transpose()
        .map_err(|_| Error::Invalid)
}
fn hardware(input: &Input) -> Result<Hardware> {
    let bridge = decoded(input.bridge.as_deref())?
        .map(|v| {
            v.as_bool()
                .ok_or(Error::Project("Invalid host bridge settings"))
        })
        .transpose()?
        .unwrap_or(false);
    match decoded(input.hardware.as_deref())? {
        None => Ok(Hardware::defaults(input.ssh.is_some(), bridge)),
        Some(v) => Hardware::parse_ordinary(v, input.ssh, bridge),
    }
}
fn shares(input: &Input) -> Result<Vec<Share>> {
    let Some(value) = decoded(input.shares.as_deref())? else {
        return Ok(vec![]);
    };
    value
        .as_array()
        .ok_or(INVALID_SHARES)?
        .iter()
        .cloned()
        .map(|row| Share::from_saved(row).map_err(|_| INVALID_SHARES))
        .collect()
}

enum Mode {
    Native {
        hardware: Hardware,
        shares: Vec<Share>,
        gib: Option<u32>,
    },
    Legacy(&'static str),
}
pub(crate) struct Registration {
    pub(crate) owner: u64,
    pub(crate) token: u64,
    input: Input,
    mode: Mode,
    ready: bool,
    skills: bool,
    home: std::path::PathBuf,
}
impl Registration {
    pub(crate) fn is_ready(&self)->bool { self.ready }
    pub(crate) fn skills_required(&self)->bool { self.skills }
    pub(crate) fn identity(&self) -> (u64, u64) {
        self.input.identity
    }
    pub(crate) fn read(
        state: &Arc<StateRoot>,
        home: &Path,
        name: &str,
        owner: u64,
        token: u64,
        skills: bool,
        expected: Option<(u64, u64)>,
    ) -> Result<Self> {
        let input = Input::read(state, name)?;
        if expected.is_some_and(|id| id != input.identity) {
            return Err(STALE);
        }
        let parsed_image = decoded(Some(&input.image));
        let parsed_hardware = decoded(input.hardware.as_deref());
        let parsed_shares = decoded(input.shares.as_deref());
        let parsed_bridge = decoded(input.bridge.as_deref());
        let mode = if parsed_image.is_err()
            || parsed_hardware.is_err()
            || parsed_shares.is_err()
            || parsed_bridge.is_err()
        {
            Mode::Legacy("historical-json")
        } else if parsed_hardware
            .as_ref()
            .ok()
            .and_then(Option::as_ref)
            .and_then(|v| v.get("profile"))
            .is_some_and(|v| *v != default_profile())
        {
            Mode::Legacy("profile")
        } else {
            let manifest =
                parsed_image?.ok_or(Error::Project("Unexpected preview image metadata"))?;
            if manifest["verified_sha256"].as_str() != Some(disk_provision::release()?.1) {
                return Err(Error::Project("Unexpected preview image metadata"));
            }
            // Legacy files may have no capacity. Other unusual historical
            // values stay in their former reader; actual boot still checks it.
            let raw_gib = manifest.get("disk_gib");
            let gib = raw_gib
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok());
            if raw_gib.is_some() && gib.is_none() {
                Mode::Legacy("historical-json")
            } else {
                let hw = hardware(&input)?;
                let rows = shares(&input)?;
                let store = VmStore::new(state.clone(), home.to_owned(), vec![], skills, false)?;
                store.checked_shares(&rows, false)?;
                Mode::Native {
                    hardware: hw,
                    shares: rows,
                    gib,
                }
            }
        };
        if Input::read(state, name)? != input {
            return Err(STALE);
        }
        let ready = false; // adapter confirms existing private network/legacy validation before publication
        Ok(Self {
            owner,
            token,
            input,
            mode,
            ready,
            skills,
            home: home.to_owned(),
        })
    }
    /// Stopped metadata admission from the same confirmed adapter record.
    /// A named historical codec is selected before effects; drift is an error.
    pub(crate) fn stopped_expected(&self,state:&StateRoot,name:&str,owner:u64)->Result<Option<Value>> {
        if self.owner!=owner || !self.ready {return Err(STALE);}
        let current=Input::read(state,name)?;
        if !self.input.stable_eq(&current) {return Err(STALE);}
        let Mode::Native {hardware:old,..}=&self.mode else{return Ok(None);};
        let hardware=hardware(&current)?;
        if !old.stable_eq(&hardware) {return Err(STALE);}
        Ok(Some(json!({"identity":current.identity,"revision":current.revision,"hardware":crate::strict_json::parse(&hardware.persisted()).map_err(|_|Error::Invalid)?})))
    }
    pub(crate) fn stopped_port(&self)->Option<Option<u16>> {
        match &self.mode {Mode::Native{hardware,..}=>Some(self.input.ssh.filter(|_|hardware.ssh)),_=>None}
    }
    pub(crate) fn verify_rebind(&self,state:&StateRoot,name:&str,owner:u64,token:u64,ready:bool)->Result<()> {
        if self.owner!=owner || self.token!=token || self.ready!=ready || Input::read(state,name)?!=self.input {return Err(STALE);}
        Ok(())
    }
    pub(crate) fn mount_evidence_catalog(&self,state:&StateRoot,name:&str,owner:u64,rows:Option<&[Value]>,skill:bool)->Result<super::mount_plan::MountCatalog>{
        if self.owner!=owner||!self.ready||state.owner_vm_identity(name)?!=self.input.identity{return Err(STALE);}
        let Mode::Native{shares,..}=&self.mode else{return Err(Error::Invalid);};
        let (raw,rev)=state.mount_shares(name)?;
        if raw!=self.input.shares||rev!=self.input.revision{return Err(STALE);}
        // Missing/blocked file resources cannot prove attached mounts. Their
        // base set still comes from the approved registration, not a caller.
        if rows.is_some() && self.skills!=skill{return Err(STALE);}
        let base=shares.iter().map(|s|s.saved().clone()).collect::<Vec<_>>();
        let catalog=super::mount_plan::observed_attached(state,name,shares,self.skills,rows.unwrap_or(&base))?;
        if state.owner_vm_identity(name)?!=self.input.identity||state.mount_shares(name)?!=(raw,rev){return Err(STALE);}
        Ok(catalog)
    }
    pub(crate) fn catalog_is_legacy(&self)->bool {matches!(self.mode,Mode::Legacy(_))}
    pub(crate) fn catalog_seal(&self,state:&StateRoot,name:&str,owner:u64,token:u64,identity:(u64,u64))->Result<CatalogSeal>{
        if self.owner!=owner||!self.ready||self.token!=token||self.input.identity!=identity{return Err(STALE);}
        let current=Input::read(state,name)?;
        if !self.input.stable_eq(&current){return Err(STALE);}
        let Mode::Native{hardware:old,shares,..}=&self.mode else{return Err(Error::Invalid);};
        let actual=hardware(&current)?;
        if !old.stable_eq(&actual){return Err(STALE);}
        // Metadata and share modes come exclusively from the same authoritative
        // confirmed registration, never from a Python resource observation.
        let fields=json!({"memory":actual.memory,"cpus":actual.cpus,"region":actual.region,"profile":actual.owner_profile(),
            "bridge":actual.bridge,"port":current.ssh.filter(|_|actual.ssh),"revision":current.revision.is_some(),
            "shares":shares.iter().map(Share::public).collect::<Vec<_>>()});
        Ok(CatalogSeal{input:current,fields})
    }
    pub(crate) fn catalog_legacy_check(&self,state:&StateRoot,name:&str,owner:u64)->Result<()> {
        if self.owner!=owner||!self.ready||!self.catalog_is_legacy()||!self.input.stable_eq(&Input::read(state,name)?){return Err(STALE);}
        Ok(())
    }
    pub(crate) fn reply(&self) -> (Value, Vec<u8>) {
        match &self.mode {
            Mode::Legacy(reason) => (
                json!({"ok":true,"token":self.token,"compatibility":reason,"identity":self.input.identity}),
                vec![],
            ),
            Mode::Native {
                hardware, shares, ..
            } => {
                let fields = json!({"identity":self.input.identity,"revision":self.input.revision,
                    "memory":hardware.memory,"cpus":hardware.cpus,"region":hardware.region,
                    "ssh_port":self.input.ssh.filter(|_|hardware.ssh),"bridge":hardware.bridge,
                    "pending":hardware.pending.iter().copied().map(|d|d.name()).collect::<Vec<_>>(),
                    "profile":hardware.owner_profile(),"shares":shares.iter().map(Share::saved).collect::<Vec<_>>()});
                (
                    json!({"ok":true,"token":self.token}),
                    serde_json::to_vec(&fields).expect("bounded registration JSON"),
                )
            }
        }
    }
    pub(crate) fn confirm_legacy(
        &mut self,
        state: &StateRoot,
        name: &str,
        owner: u64,
        token: u64,
        identity: (u64, u64),
    ) -> Result<()> {
        if self.owner != owner
            || self.token != token
            || self.ready
            || identity != self.input.identity
            || Input::read(state, name)? != self.input
        {
            return Err(STALE);
        }
        self.ready = true;
        Ok(())
    }
    pub(crate) fn admit(
        &self,
        state: &StateRoot,
        name: &str,
        owner: u64,
        token: u64,
        pending: &Value,
    ) -> Result<Option<BootSeal>> {
        if self.owner != owner || self.token != token || !self.ready {
            return Err(STALE);
        }
        let current = Input::read(state, name)?;
        if self.input.shares != current.shares || self.input.revision != current.revision {
            return Err(Error::Project(
                "Конфигурация папок изменена; перезапустите Runtime",
            ));
        }
        if !self.input.stable_eq(&current) {
            return Err(STALE);
        }
        let Mode::Native {
            hardware: old,
            shares: rows,
            gib,
        } = &self.mode
        else {
            return Ok(None);
        };
        let actual = hardware(&current)?;
        if !old.stable_eq(&actual)
            || *pending
                != json!(actual
                    .pending
                    .iter()
                    .copied()
                    .map(|d| d.name())
                    .collect::<Vec<_>>())
        {
            return Err(STALE);
        }

        // Missing paths may still appear in the registration, but cannot
        // be admitted to the real guest mount transaction.
        VmStore::check_ordinary_shares(state, &self.home, self.skills, rows, true)?;
        if let Some(g) = gib {
            if state.disk_geometry(name)?.gib != *g {
                return Err(Error::Project(
                    "Метаданные диска не совпадают с фактическим размером",
                ));
            }
        }
        if Input::read(state, name)? != current {
            return Err(STALE);
        }
        Ok(Some(BootSeal {
            input: current,
            hardware: actual,
            skills:self.skills,
        }))
    }
}

pub(crate) struct CatalogSeal {
    input:Input,
    pub(crate) fields:Value,
}
impl CatalogSeal {
    pub(crate) fn verify(&self,state:&StateRoot,name:&str)->Result<()> {
        if Input::read(state,name)?!=self.input{return Err(STALE);}
        Ok(())
    }
}

#[derive(Clone)]
pub(crate) struct BootSeal {
    input: Input,
    hardware: Hardware,
    skills:bool,
}
impl BootSeal {
    /// Eligibility only under the existing native registration, with no
    /// base project from which an optional checkout could be authorized.
    pub(crate) fn skill_only_username(&self,state:&StateRoot,name:&str)->Result<Option<String>>{
        self.verify(state,name)?;
        if !self.skills || !shares(&self.input)?.is_empty(){return Ok(None);}
        let profile=self.hardware.owner_profile();
        Ok(Some(profile["username"].as_str().ok_or(Error::Invalid)?.to_owned()))
    }
    pub(crate) fn bootstrap_offline(&self, state:&StateRoot, name:&str)
        -> Result<(Hardware, Option<u16>, Vec<String>)> {
        self.verify(state,name)?;
        let raw=state.read(&format!("vms/{name}/network.json"))?;
        if raw.as_ref().map(|r|Sha256::digest(r).into())!=self.input.network
            || raw.as_deref().map(crate::strict_json::parse).transpose().map_err(|_|Error::Invalid)?
                .is_some_and(|v|v!=json!("offline")) {
            return Err(Error::Project("Only an ordinary offline VM uses native bootstrap"));
        }
        let keys=shares(&self.input)?.into_iter().map(|s|s.key).collect();
        Ok((self.hardware.clone(),self.input.ssh.filter(|_|self.hardware.ssh),keys))
    }
    pub(crate) fn finish_pending(&mut self,state:&StateRoot,name:&str,done:&[lyra_runtime_core::vm_lifecycle::Device])->Result<()> {
        self.verify(state,name)?;
        // Legacy Python loader preserved saved field ordering and appended
        // absent optional defaults in this exact order. No schema widening.
        let mut document=decoded(self.input.hardware.as_deref())?
            .ok_or(Error::Invalid)?;
        let fields=document.as_object_mut().ok_or(Error::Invalid)?;
        for (k,v) in [("profile",self.hardware.owner_profile()),("cpus",json!(self.hardware.cpus)),("region",json!(self.hardware.region))] {
            fields.entry(k).or_insert(v);
        }
        let pending=lyra_runtime_core::vm_lifecycle::remove_completed(&self.hardware.pending,done);
        fields.insert("pending".into(),json!(pending.iter().map(|d|d.name()).collect::<Vec<_>>()));
        let raw=lyra_runtime_core::vm_seed::py_json(&document).into_bytes();
        state.owner_vm_compare_write(name,"hardware.json",self.input.hardware.as_deref(),&raw,self.input.identity)?;
        self.input.hardware=Some(raw);
        self.hardware.pending=pending;
        self.verify(state,name)
    }
    pub(crate) fn verify(&self, state: &StateRoot, name: &str) -> Result<()> {
        if Input::read(state, name)? != self.input {
            return Err(STALE);
        }
        Ok(())
    }
    pub(crate) fn check_plan(&self, h: &Value) -> Result<()> {
        if h["memory"] != self.hardware.memory
            || h["cpus"] != self.hardware.cpus
            || h["bridge"] != self.hardware.bridge
            || h["ssh_port"] != json!(self.input.ssh.filter(|_| self.hardware.ssh))
            || h["expected_revision"] != json!(self.input.revision)
        {
            return Err(STALE);
        }
        Ok(())
    }
}
