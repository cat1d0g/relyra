//! Direct native VM metadata domain. No listener, RPC framing, FFI, or second
//! owner state lock. All persistent records are read from the one StateRoot.
//! Raw bytes are retained for optimistic admission/CAS, never published in an
//! owner catalog (network metadata may contain credentials).
use crate::{
    disk_provision::{self, Geometry},
    error::{Error, Result},
    projects::{self, Index},
    state::{overlap, StateRoot},
    strict_json,
    vm_registry::valid_vm_name,
};
use lyra_runtime_core::{
    unicode::casefold,
    vm_lifecycle::{
        default_profile, hardware_keys, needs_ssh_keys, region_preset, stored_devices,
        validate_identity, validate_resources, Device, DEFAULT_CPUS, DEFAULT_MEMORY,
        DEFAULT_REGION,
    },
    vm_network::{stored_mode, NetworkKind, Socks},
    vm_seed::py_json,
};
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    fs,
    net::IpAddr,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::Arc,
};

const VM_ERROR: Error = Error::Project("Invalid VM metadata");
const STALE: Error = Error::State("VM metadata changed; reload before continuing");
const RESERVED_KEY: &str = "0000000000000001";
const RESERVED_NAME: &str = ".lyra-skills";

fn shape(v: &Value, required: &[&str], optional: &[&str]) -> bool {
    v.as_object().is_some_and(|o| {
        required.iter().all(|k| o.contains_key(*k))
            && o.keys()
                .all(|k| required.contains(&k.as_str()) || optional.contains(&k.as_str()))
    })
}
fn boolean(v: &Value) -> Result<bool> {
    v.as_bool().ok_or(Error::Invalid)
}
fn text(v: &Value) -> Result<&str> {
    v.as_str().ok_or(Error::Invalid)
}
fn uint(v: &Value) -> Result<u32> {
    v.as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .ok_or(Error::Invalid)
}
fn parse(raw: &[u8]) -> Result<Value> {
    strict_json::parse(raw).map_err(|_| VM_ERROR)
}
/// Private network config, preserving existing stored raw string bytes. Only
/// its credential-free summary is a public view. Never derive Debug/Serialize.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Network {
    raw: Value,
    kind: NetworkKind,
    endpoint: Option<(String, u16)>,
}
impl Network {
    /// V27 observations contain only the public host:port, never a proxy URL or auth.
    pub(super) fn observed(mode: &str, endpoint: Option<String>) -> Result<Value> {
        match (mode, endpoint) {
            ("socks5", Some(address)) => {
                let network = Self::parse(json!({"socks5": address}), false)?;
                let view = network.public();
                if view["proxy_address"] != address {
                    return Err(Error::Invalid);
                }
                Ok(view)
            }
            ("socks5", None) => Ok(json!({"network":mode,"proxy_address":null})),
            ("offline" | "proxy-lab", _) => Ok(Self::parse(json!(mode), true)?.public()),
            _ => Err(Error::Invalid),
        }
    }

    pub(crate) fn parse(raw: Value, allow_lab: bool) -> Result<Self> {
        let (kind, endpoint) = match &raw {
            Value::String(s) => (stored_mode(s, allow_lab).ok_or(VM_ERROR)?, None),
            Value::Object(_) if shape(&raw, &["socks5"], &[]) => {
                let proxy = Socks::parse(text(&raw["socks5"])?).map_err(|_| VM_ERROR)?;
                (NetworkKind::Socks5, Some((proxy.host.into(), proxy.port)))
            }
            _ => return Err(VM_ERROR),
        };
        Ok(Self {
            raw,
            kind,
            endpoint,
        })
    }
    pub(crate) fn requested(raw: Value) -> Result<Self> {
        let n = Self::parse(raw, false)?;
        if n.kind == NetworkKind::Offline && n.raw != "offline" {
            return Err(Error::Invalid);
        }
        Ok(n)
    }
    pub(crate) fn valid_request(&self) -> bool {
        self.kind == NetworkKind::Socks5 || self.raw == "offline"
    }
    pub(crate) fn persisted(&self) -> Vec<u8> {
        py_json(&self.raw).into_bytes()
    }
    pub(crate) fn public(&self) -> Value {
        json!({"network":match self.kind{NetworkKind::Offline=>"offline",NetworkKind::Socks5=>"socks5",NetworkKind::Lab=>"proxy-lab"},"proxy_address":self.endpoint.as_ref().map(|(h,p)|format!("{h}:{p}"))})
    }
}

/// Existing projection profile is opaque outside this validator. It is not a
/// new transformation or provider/network behavior; preserve historical bytes.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Profile(Value);
impl Default for Profile {
    fn default() -> Self {
        Self(default_profile())
    }
}
fn ip(v: &Value) -> Option<IpAddr> {
    let s = v.as_str()?;
    if s.is_empty() || s.len() > 45 || s.contains('%') {
        return None;
    }
    s.parse().ok()
}
fn mac(v: &Value) -> Option<String> {
    let s = v.as_str()?;
    let parts: Vec<&str> = if s.contains(':') {
        s.split(':').collect()
    } else if s.contains('-') {
        s.split('-').collect()
    } else if s.contains('.') {
        s.split('.').collect()
    } else {
        vec![s]
    };
    let valid = match parts.len() {
        1 => parts[0].len() == 12,
        3 => s.contains('.') && parts.iter().all(|p| p.len() == 4),
        6 => !s.contains('.') && parts.iter().all(|p| p.len() == 2),
        _ => false,
    };
    if !valid
        || parts
            .iter()
            .any(|p| !p.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return None;
    }
    Some(parts.concat().to_ascii_lowercase())
}
impl Profile {
    pub(crate) fn parse(v: Value) -> Result<Self> {
        if !shape(
            &v,
            &["username", "hostname", "tempdir"],
            &["ips", "macs", "proxy_ip"],
        ) {
            return Err(VM_ERROR);
        }
        let user = text(&v["username"])?;
        let host = text(&v["hostname"])?;
        validate_identity(user, host, v["tempdir"].as_str().ok_or(VM_ERROR)?)
            .map_err(|_| VM_ERROR)?;
        if v.get("ips").is_some() {
            let rows = v["ips"].as_array().ok_or(VM_ERROR)?;
            if rows.len() > 32 || (!rows.is_empty()) != v.get("proxy_ip").is_some() {
                return Err(VM_ERROR);
            }
            if !rows.is_empty() {
                let target = ip(&v["proxy_ip"]).ok_or(VM_ERROR)?;
                let mut seen = HashSet::new();
                for item in rows {
                    let source = ip(item).ok_or(VM_ERROR)?;
                    if source == target || !seen.insert(source) {
                        return Err(VM_ERROR);
                    }
                }
            }
        } else if v.get("proxy_ip").is_some() {
            return Err(VM_ERROR);
        }
        if let Some(rows) = v.get("macs") {
            let rows = rows.as_array().ok_or(VM_ERROR)?;
            if rows.len() > 32 {
                return Err(VM_ERROR);
            }
            let (mut sources, mut targets) = (HashSet::new(), HashSet::new());
            for item in rows {
                if !shape(item, &["source", "target"], &[]) {
                    return Err(VM_ERROR);
                }
                let source = mac(&item["source"]).ok_or(VM_ERROR)?;
                let target = mac(&item["target"]).ok_or(VM_ERROR)?;
                if !sources.insert(source) {
                    return Err(VM_ERROR);
                }
                targets.insert(target);
            }
            if !sources.is_disjoint(&targets) {
                return Err(VM_ERROR);
            }
        }
        Ok(Self(v))
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Hardware {
    pub memory: u32,
    pub cpus: u32,
    pub region: String,
    pub ssh: bool,
    pub bridge: bool,
    pub pending: Vec<Device>,
    profile: Profile,
}
impl Hardware {
    pub(crate) fn defaults(ssh: bool, bridge: bool) -> Self {
        Self {
            memory: DEFAULT_MEMORY,
            cpus: DEFAULT_CPUS,
            region: DEFAULT_REGION.into(),
            ssh,
            bridge,
            pending: vec![],
            profile: Profile::default(),
        }
    }
    pub(crate) fn parse(v: Value, ssh_port: Option<u16>, bridge: bool) -> Result<Self> {
        if !v
            .as_object()
            .is_some_and(|o| hardware_keys(o.keys().map(String::as_str)))
        {
            return Err(VM_ERROR);
        }
        let mut h = Self::defaults(ssh_port.is_some(), bridge);
        h.memory = uint(&v["memory"])?;
        h.cpus = v.get("cpus").map(uint).transpose()?.unwrap_or(DEFAULT_CPUS);
        h.region = v
            .get("region")
            .map(text)
            .transpose()?
            .unwrap_or(DEFAULT_REGION)
            .into();
        h.ssh = boolean(&v["ssh"])?;
        h.bridge = boolean(&v["bridge"])?;
        let pending = v["pending"].as_array().ok_or(VM_ERROR)?;
        h.pending = stored_devices(pending.iter().map(|v| v.as_str().unwrap_or_default()))
            .ok_or(VM_ERROR)?;
        if let Some(profile) = v.get("profile") {
            h.profile = Profile::parse(profile.clone())?;
        }
        h.validate()?;
        if needs_ssh_keys(h.ssh, ssh_port.is_some()) {
            return Err(VM_ERROR);
        }
        Ok(h)
    }
    pub(crate) fn parse_ordinary(v: Value, ssh_port: Option<u16>, bridge: bool) -> Result<Self> {
        // Both readers use the exact same typed domain. Retain the ordinary
        // previous user-facing failure messages without changing strict mode.
        match Self::parse(v.clone(),ssh_port,bridge) {
            Ok(value)=>Ok(value),
            Err(error)=>{
                if !v.as_object().is_some_and(|o|hardware_keys(o.keys().map(String::as_str))){return Err(Error::Project("Invalid VM settings"))}
                let m=uint(&v["memory"]).unwrap_or(0);
                let c=v.get("cpus").map(|v|uint(v).unwrap_or(0)).unwrap_or(DEFAULT_CPUS);
                if let Err(message)=validate_resources(m,c){return Err(Error::Project(message.to_str().unwrap_or("Invalid VM settings")))}
                let region=v.get("region").map(text).transpose().ok().flatten().unwrap_or(DEFAULT_REGION);
                if region_preset(region).is_none(){return Err(Error::Project("Invalid VM region"))}
                if !v["ssh"].is_boolean()||!v["bridge"].is_boolean(){return Err(Error::Project("Invalid VM settings"))}
                if v["pending"].as_array().and_then(|p|stored_devices(p.iter().map(|v|v.as_str().unwrap_or_default()))).is_none()
                    || needs_ssh_keys(v["ssh"].as_bool().unwrap_or(false),ssh_port.is_some()) {return Err(Error::Project("Invalid VM devices"))}
                Err(error)
            }
        }
    }
    pub(crate) fn stable_eq(&self,other:&Self)->bool {
        self.memory==other.memory&&self.cpus==other.cpus&&self.region==other.region&&self.ssh==other.ssh&&self.bridge==other.bridge&&self.profile==other.profile
    }
    pub(crate) fn validate(&self) -> Result<()> {
        if validate_resources(self.memory, self.cpus).is_err()
            || region_preset(&self.region).is_none()
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
    pub(crate) fn update(
        &self,
        memory: u32,
        cpus: u32,
        region: String,
        ssh: bool,
        bridge: bool,
        profile: Option<Profile>,
    ) -> Result<Self> {
        let new = Self {
            memory,
            cpus,
            region,
            ssh,
            bridge,
            pending: self.pending.clone(),
            profile: profile.unwrap_or_else(|| self.profile.clone()),
        };
        new.validate()?;
        Ok(new)
    }
    pub(crate) fn persisted(&self) -> Vec<u8> {
        py_json(&json!({"memory":self.memory,"cpus":self.cpus,"region":self.region,"ssh":self.ssh,"bridge":self.bridge,"pending":self.pending.iter().copied().map(Device::name).collect::<Vec<_>>(),"profile":self.profile.0})).into_bytes()
    }
    pub(crate) fn owner_profile(&self) -> Value {
        self.profile.0.clone()
    }
    pub(crate) fn public(&self) -> Value {
        json!({"memory_mib":self.memory,"cpus":self.cpus,"region":self.region,"bridge_enabled":self.bridge})
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Share {
    raw: Value,
    pub key: String,
    pub path: PathBuf,
    pub identity: [u64; 2],
    pub mode: String,
    pub name: String,
}
impl Share {
    pub(crate) fn from_saved(v: Value) -> Result<Self> {
        if !shape(
            &v,
            &["key", "path", "device", "inode"],
            &["mode", "filters", "common"],
        ) || v.get("common").is_some_and(|x|x!=true) || v.get("filters").is_some() && v.get("mode").is_none()
        {
            return Err(VM_ERROR);
        }
        let key = text(&v["key"])?;
        if !projects::hex_lower(key, 16, 16) {
            return Err(VM_ERROR);
        }
        let path = PathBuf::from(text(&v["path"])?);
        if !path.is_absolute() {
            return Err(VM_ERROR);
        }
        let identity = [
            v["device"].as_u64().ok_or(VM_ERROR)?,
            v["inode"].as_u64().ok_or(VM_ERROR)?,
        ];
        let mode = v.get("mode").map(text).transpose()?.unwrap_or("read-only");
        if !matches!(mode, "read-only" | "read-write") {
            return Err(VM_ERROR);
        }
        if let Some(f) = v.get("filters") {
            validate_filters(f)?;
        }
        let name = project_name(&path)?;
        Ok(Self {
            key: key.into(),
            path,
            identity,
            mode: mode.into(),
            name,
            raw: v,
        })
    }
    pub(crate) fn saved(&self) -> &Value {
        &self.raw
    }
    pub(crate) fn common(&self)->bool { self.raw["common"]==true }
    pub(crate) fn guest(&self) -> Value {
        let mut v=json!({"key":self.key,"name":self.name,"mode":self.mode});if self.common(){v["common"]=json!(true);}v
    }
    pub(crate) fn public(&self) -> Value {
        let mut v=json!({"key":self.key,"mode":self.mode,"filters":self.raw.get("filters").cloned().unwrap_or_else(default_filters)});if self.common(){v["common"]=json!(true);}v
    }
}
/// Resolve keys only against the owner's cached index. No caller path,
/// identity or additional fields. Both owners apply their own final pins.
pub(crate) fn requested_rows<'a>(
    idx: &'a Index,
    requests: &Value,
) -> Result<Vec<(&'a projects::Project, Value)>> {
    let mut shares = vec![];
    let mut seen = HashSet::new();
    let entries = requests.as_array().ok_or(Error::Invalid)?;
    if entries.len() > 128 {
        return Err(Error::Invalid);
    }
    for v in entries {
        let (key, mode, filters) = if let Some(k) = v.as_str() {
            (k, "read-only", default_filters())
        } else {
            if !shape(v, &["key", "mode"], &["filters","common"]) || v.get("common").is_some_and(|x|x!=true) {
                return Err(Error::Invalid);
            }
            let f = v.get("filters").cloned().unwrap_or_else(default_filters);
            validate_filters(&f).map_err(|_| Error::Invalid)?;
            (text(&v["key"])?, text(&v["mode"])?, f)
        };
        if !seen.insert(key) || !matches!(mode, "read-only" | "read-write") {
            return Err(Error::Invalid);
        }
        let p = idx
            .projects
            .iter()
            .find(|p| p.key == key)
            .ok_or(Error::Invalid)?;
        let mut row=json!({"key":p.key,"path":p.root,"device":p.identity[0],"inode":p.identity[1],"mode":mode,"filters":filters});if v.get("common").is_some_and(|x|x==true){row["common"]=json!(true);}shares.push((p,row));
    }
    Ok(shares)
}
fn default_filters() -> Value {
    json!({"gitignore":true,"lyraignore":true,"private":true})
}
fn validate_filters(v: &Value) -> Result<()> {
    if !shape(v, &["gitignore", "lyraignore", "private"], &[])
        || v.as_object().unwrap().values().any(|v| !v.is_boolean())
    {
        return Err(VM_ERROR);
    }
    Ok(())
}
fn stored_path(path: &Path) -> Result<PathBuf> {
    // Python's legacy resolve() was non-strict when merely registering saved
    // shares. Missing project paths remain visible but never become writable.
    let mut at = path;
    let mut suffix = vec![];
    loop {
        match fs::canonicalize(at) {
            Ok(mut parent) => {
                for name in suffix.iter().rev() {
                    parent.push(name);
                }
                return Ok(parent);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let name = at.file_name().ok_or(VM_ERROR)?;
                suffix.push(name.to_owned());
                at = at.parent().ok_or(VM_ERROR)?;
            }
            Err(e) => return Err(e.into()),
        }
    }
}
fn project_name(path: &Path) -> Result<String> {
    let n = path.file_name().and_then(|s| s.to_str()).ok_or(VM_ERROR)?;
    if n.is_empty()
        || n.len() > 255
        || matches!(n, "." | "..")
        || n.chars()
            .any(|c| c < ' ' || c == '\u{7f}' || matches!(c, '/' | '\\'))
    {
        return Err(VM_ERROR);
    }
    Ok(n.into())
}
pub(crate) fn shares_bytes(shares: &[Share]) -> Vec<u8> {
    py_json(&Value::Array(
        shares.iter().map(|s| s.raw.clone()).collect(),
    ))
    .into_bytes()
}

/// Immutable loaded record; raw private inputs retained only for admission
/// comparisons, not Debug, serialization, logs or HTTP responses.
#[derive(Clone)]
pub(crate) struct RegisteredVm {
    pub name: String,
    pub hardware: Hardware,
    pub network: Network,
    pub ssh_port: Option<u16>,
    pub shares: Vec<Share>,
    pub revision: Option<String>,
    pub geometry: Option<Geometry>,
    pub manifest: Value,
    pub dir: (u64, u64),
    pub marker: Option<Vec<u8>>,
    marker_mount: Option<Vec<u8>>,
    marker_forward: Option<Vec<u8>>,
    ssh_signature: Option<[u8; 32]>,
    pub(crate) raw_image: Vec<u8>,
    pub(crate) raw_hardware: Option<Vec<u8>>,
    pub(crate) raw_network: Option<Vec<u8>>,
    raw_bridge: Option<Vec<u8>>,
    raw_shares: Option<Vec<u8>>,
}
impl RegisteredVm {
    /// Provisioned keys may be retained while the owner disables forwarding.
    /// Missing device metadata must never re-enable a disabled port by default.
    pub(crate) fn clean_ssh_valid(&self) -> bool {
        self.ssh_port.is_some() == self.ssh_signature.is_some()
            && (!self.hardware.ssh || self.ssh_port.is_some())
            && (self.ssh_port.is_none() || self.raw_hardware.is_some())
    }
    pub(crate) fn clean_forwarded_port(&self) -> Option<u16> {
        self.ssh_port.filter(|_| self.hardware.ssh)
    }
    pub(crate) fn clean_ssh_signature(&self) -> Option<[u8;32]> { self.ssh_signature }
    pub(crate) fn same(&self, v: &Self) -> bool {
        self.name == v.name
            && self.dir == v.dir
            && self.raw_image == v.raw_image
            && self.raw_hardware == v.raw_hardware
            && self.raw_network == v.raw_network
            && self.raw_bridge == v.raw_bridge
            && self.raw_shares == v.raw_shares
            && self.revision == v.revision
            && self.ssh_port == v.ssh_port
            && self.marker == v.marker
            && self.marker_mount == v.marker_mount
            && self.marker_forward == v.marker_forward
            && self.ssh_signature == v.ssh_signature
            && match (&self.geometry, &v.geometry) {
                (Some(a), Some(b)) => a.same(b),
                (None, None) => true,
                _ => false,
            }
    }
    pub(crate) fn public(&self) -> Value {
        let mut v = self.hardware.public();
        v.as_object_mut()
            .unwrap()
            .extend(self.network.public().as_object().unwrap().clone());
        v.as_object_mut().unwrap().extend(json!({"name":self.name,"disk_gib":self.geometry.as_ref().map(|g|g.gib),"disk_allocated_bytes":self.geometry.as_ref().map(|g|g.allocated),"ssh_port":self.ssh_port.filter(|_|self.hardware.ssh),"can_reconfigure":self.revision.is_some(),"mounts":self.shares.iter().map(Share::public).collect::<Vec<_>>()}).as_object().unwrap().clone());
        v
    }
}

pub(crate) struct LoadedCatalog {
    pub records: Vec<RegisteredVm>,
    pub errors: Vec<(String, &'static str)>,
}

#[derive(Clone)]
pub(crate) struct VmStore {
    pub(crate) state: Arc<StateRoot>,
    home: PathBuf,
    protected: Vec<PathBuf>,
    skills: bool,
    allow_lab: bool,
}
impl VmStore {
    pub(crate) fn new(
        state: Arc<StateRoot>,
        home: PathBuf,
        mut protected: Vec<PathBuf>,
        skills: bool,
        allow_lab: bool,
    ) -> Result<Self> {
        state.verify()?;
        protected.push(state.private_path().to_owned());
        Ok(Self {
            state,
            home,
            protected,
            skills,
            allow_lab,
        })
    }
    pub(crate) fn home(&self) -> &Path {
        &self.home
    }
    /// A running QEMU holds the overlay; qemu-img geometry is not a live
    /// authorization oracle. Check the exact admitted VM directory and
    /// persisted mount transaction without attempting a second disk open.
    pub(crate) fn verify_live_mount_record(&self, record: &RegisteredVm) -> Result<()> {
        let dir = self.state.owner_vm_dir(&record.name)?;
        let identity = dir.metadata()?;
        let (raw, revision) = self.state.mount_shares(&record.name)?;
        let again = self.state.owner_vm_dir(&record.name)?.metadata()?;
        if (identity.dev(), identity.ino()) != record.dir
            || (again.dev(), again.ino()) != record.dir
            || raw != record.raw_shares
            || revision != record.revision
        {
            return Err(STALE);
        }
        Ok(())
    }
    /// Reconcile only the exact committed SSH-only bootstrap effects while
    /// QEMU owns its overlay. No geometry probe, reread-and-accept arbitrary
    /// settings, second metadata writer, or refresh of the disk identity.
    pub(crate) fn reconcile_live_ssh(
        &self,
        before: &RegisteredVm,
        expected: &RegisteredVm,
        forward: Option<&[u8]>,
        signature: [u8; 32],
    ) -> Result<RegisteredVm> {
        self.verify_live_mount_record(before)?;
        let name = &before.name;
        if expected.name != *name
            || expected.dir != before.dir
            || expected.shares != before.shares
            || expected.revision != before.revision
            || expected.ssh_port != before.ssh_port
            || !expected.hardware.ssh
            || expected.hardware.bridge
        {
            return Err(STALE);
        }
        // An SSH-only bootstrap may remove completed SSH pending entries,
        // never modify any other hardware setting/profile.
        let mut allowed = before.hardware.clone();
        if allowed != expected.hardware {
            allowed.pending =
                lyra_runtime_core::vm_lifecycle::remove_completed(&allowed.pending, &[Device::Ssh]);
            if allowed != expected.hardware
                || expected.raw_hardware.as_deref()
                    != Some(expected.hardware.persisted().as_slice())
            {
                return Err(STALE);
            }
        } else if before.raw_hardware != expected.raw_hardware {
            return Err(STALE);
        }
        let read = |leaf: &str| self.state.read(&format!("vms/{name}/{leaf}"));
        if read("image.json")?.as_deref() != Some(before.raw_image.as_slice())
            || read("hardware.json")? != expected.raw_hardware
            || read("network.json")? != before.raw_network
            || read("host-bridge.json")? != before.raw_bridge
            || self.state.ssh_load(name)? != before.ssh_port
            || self.state.owner_vm_ssh_signature(name)? != Some(signature)
            || self.state.marker_read(name, "ssh-bootstrap")? != expected.marker
            || self.state.marker_read(name, "mount-service")? != before.marker_mount
            || self
                .state
                .marker_read(name, "ssh-forwarding-version")?
                .as_deref()
                != forward
        {
            return Err(STALE);
        }
        self.state.owner_vm_check_files(name)?;
        self.verify_live_mount_record(before)?;
        let mut result = before.clone();
        result.hardware = expected.hardware.clone();
        result.raw_hardware = expected.raw_hardware.clone();
        result.marker = expected.marker.clone();
        result.marker_forward = forward.map(<[u8]>::to_vec);
        result.ssh_signature = Some(signature);
        Ok(result)
    }
    /// Reconcile only the mount transaction we just committed while QEMU
    /// owns its overlay. No geometry probe or reread-and-accept of other
    /// settings. The old seed FD remains in the running process; the new
    /// complete seed transaction is for the next launch.
    pub(crate) fn reconcile_live_shares(&self,before:&RegisteredVm,shares:&[Share],token:&str,disk_ids:[(u64,u64);3])->Result<RegisteredVm>{
        let name=&before.name;
        if !crate::projects::hex_lower(token,64,64)||before.revision.as_deref()==Some(token)||self.state.owner_vm_identity(name)?!=before.dir{return Err(STALE);}
        let read=|leaf:&str|self.state.read(&format!("vms/{name}/{leaf}"));
        if read("image.json")?.as_deref()!=Some(before.raw_image.as_slice())||read("hardware.json")?!=before.raw_hardware||read("network.json")?!=before.raw_network||read("host-bridge.json")?!=before.raw_bridge||self.state.ssh_load(name)?!=before.ssh_port||self.state.owner_vm_ssh_signature(name)?!=before.ssh_signature||self.state.marker_read(name,"ssh-bootstrap")?!=before.marker||self.state.marker_read(name,"mount-service")?!=before.marker_mount||self.state.marker_read(name,"ssh-forwarding-version")?!=before.marker_forward{return Err(STALE);}
        let ids=self.state.owner_vm_file_ids(name)?;
        if ids[..2]!=disk_ids[..2]||ids[2]==disk_ids[2]{return Err(STALE);}
        let (raw,revision)=self.state.mount_shares(name)?;
        if raw.as_deref()!=Some(shares_bytes(shares).as_slice())||revision.as_deref()!=Some(token){return Err(STALE);}
        self.checked_shares(shares,true)?;
        let mut next=before.clone();next.shares=shares.to_vec();next.raw_shares=raw;next.revision=revision;
        self.verify_live_mount_record(&next)?;
        Ok(next)
    }
    pub(crate) fn checked_shares(&self, shares: &[Share], verify_identity: bool) -> Result<()> {
        Self::check_share_rows(shares, verify_identity, &self.home, &self.protected, self.skills)
    }
    pub(crate) fn check_ordinary_shares(state: &StateRoot, home: &Path, skills: bool, shares: &[Share], verify_identity: bool) -> Result<()> {
        Self::check_share_rows(shares, verify_identity, home, &[state.path().to_owned()], skills)
    }
    fn check_share_rows(shares: &[Share], verify_identity: bool, home:&Path, protected:&[PathBuf], skills:bool)->Result<()> {
        if shares.len() > if skills { 127 } else { 128 } {
            return Err(VM_ERROR);
        }
        let mut names = HashSet::new();
        let mut keys = HashSet::new();
        for s in shares {
            let path = if verify_identity {
                fs::canonicalize(&s.path)?
            } else {
                stored_path(&s.path)?
            };
            let name = casefold(&project_name(&path)?);
            if !names.insert(name.clone())
                || !keys.insert(s.key.clone())
                || skills && (name == casefold(RESERVED_NAME) || s.key == RESERVED_KEY)
            {
                return Err(VM_ERROR);
            }
            for root in protected {
                if overlap(&path, root)? {
                    return Err(Error::Project(
                        "Эта папка пересекается с приватными файлами Runtime или VM",
                    ));
                }
            }
            if verify_identity {
                let m = fs::metadata(&path)?;
                if path != s.path
                    || !m.is_dir()
                    || path == home
                    || [m.dev(), m.ino()] != s.identity
                {
                    return Err(Error::Project("Папка проекта заменена"));
                }
            }
        }
        Ok(())
    }
    /// From the authoritative project index, never caller supplied paths.
    pub(crate) fn approve_shares(&self, requests: &Value) -> Result<Vec<Share>> {
        let idx = Index::load(&self.state, &self.home)?;
        self.approve_shares_from_index(&idx, requests)
    }
    /// For the ordinary controller, derive mount rows only from its exact
    /// cached V20 approval session identity and bytes, never a new index.
    pub(crate) fn approve_session_shares(
        &self,
        session: &projects::controller::Session,
        requests: &Value,
    ) -> Result<Vec<Share>> {
        session.verify_current(&self.state)?;
        let rows = self.approve_shares_from_index(session.index(), requests)?;
        session.verify_current(&self.state)?;
        Ok(rows)
    }
    pub(crate) fn recheck_session_shares(
        &self,
        session: &projects::controller::Session,
        rows: &[Share],
    ) -> Result<()> {
        session.verify_current(&self.state)?;
        self.checked_shares(rows, true)?;
        session.verify_current(&self.state)
    }
    fn approve_shares_from_index(&self, idx: &Index, requests: &Value) -> Result<Vec<Share>> {
        let shares = requested_rows(idx, requests)?
            .into_iter()
            .map(|(_, row)| Share::from_saved(row))
            .collect::<Result<Vec<_>>>()?;
        self.checked_shares(&shares, true)?;
        Ok(shares)
    }
    pub(crate) fn load(&self, name: &str) -> Result<RegisteredVm> {
        if !valid_vm_name(name) {
            return Err(Error::Invalid);
        }
        let dir = self.state.owner_vm_dir(name)?;
        if disk_provision::shrink::has_pending(&dir)? { return Err(Error::State("Незавершённое уменьшение диска; требуется безопасное восстановление")); }
        let identity = dir.metadata()?;
        let directory = (identity.dev(), identity.ino());
        let read = |leaf: &str| self.state.read(&format!("vms/{name}/{leaf}"));
        let raw_image = read("image.json")?.ok_or(VM_ERROR)?;
        let manifest = parse(&raw_image)?;
        if manifest["verified_sha256"].as_str() != Some(disk_provision::release()?.1) {
            return Err(VM_ERROR);
        }
        self.state.owner_vm_check_files(name)?;
        let (raw_shares, revision) = self.state.mount_shares(name)?;
        let shares = match &raw_shares {
            None => vec![],
            Some(raw) => parse(raw)?
                .as_array()
                .ok_or(VM_ERROR)?
                .iter()
                .cloned()
                .map(Share::from_saved)
                .collect::<Result<_>>()?,
        };
        self.checked_shares(&shares, false)?;
        let raw_network = read("network.json")?;
        let network = Network::parse(
            raw_network
                .as_deref()
                .map(parse)
                .transpose()?
                .unwrap_or(json!("offline")),
            self.allow_lab,
        )?;
        let ssh_port = self.state.ssh_load(name)?;
        let raw_bridge = read("host-bridge.json")?;
        let bridge = raw_bridge
            .as_deref()
            .map(parse)
            .transpose()?
            .map(|v| boolean(&v))
            .transpose()?
            .unwrap_or(false);
        let raw_hardware = read("hardware.json")?;
        let hardware = match &raw_hardware {
            Some(raw) => Hardware::parse(parse(raw)?, ssh_port, bridge)?,
            None => Hardware::defaults(ssh_port.is_some(), bridge),
        };
        let marker = self.state.marker_read(name, "ssh-bootstrap")?;
        let marker_mount = self.state.marker_read(name, "mount-service")?;
        let marker_forward = self.state.marker_read(name, "ssh-forwarding-version")?;
        let ssh_signature = self.state.owner_vm_ssh_signature(name)?;
        let geometry = self.state.disk_geometry(name).ok();
        if self
            .state
            .owner_vm_dir(name)?
            .metadata()
            .map(|m| (m.dev(), m.ino()))?
            != directory
        {
            return Err(STALE);
        }
        Ok(RegisteredVm {
            name: name.into(),
            hardware,
            network,
            ssh_port,
            shares,
            revision,
            geometry,
            manifest,
            dir: directory,
            marker,
            marker_mount,
            marker_forward,
            ssh_signature,
            raw_image,
            raw_hardware,
            raw_network,
            raw_bridge,
            raw_shares,
        })
    }
    pub(crate) fn catalog(&self) -> Result<LoadedCatalog> {
        let mut good = vec![];
        let mut errors = vec![];
        for name in self.state.vm_names()? {
            match self.load(&name) {
                Ok(v) => good.push(v),
                Err(e) => errors.push((name, e.message())),
            }
        }
        Ok(LoadedCatalog {
            records: good,
            errors,
        })
    }
    pub(crate) fn verify_record(&self, previous: &RegisteredVm) -> Result<RegisteredVm> {
        let live = self.load(&previous.name)?;
        if !previous.same(&live) {
            return Err(STALE);
        }
        Ok(live)
    }
}

include!("live_store.rs");

#[path = "composed_resources.rs"]
pub(crate) mod composed_resources;
