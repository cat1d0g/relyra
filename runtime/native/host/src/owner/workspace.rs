//! Typed ordinary management controller. Parsing and effect admission are
//! distinct: an HTTP owner permit and the one already-owned StateRoot/VM
//! pool are required for every effect. This module has no listener, guest
//! execution, SDK calls, or alternative registry writer. The existing
//! launcher currently admits it only under its stopped private test guard.
use super::{
    vm_pool::{CreateVm, HardwareChange, LivePool, ReviewedRelay},
    vm_store::{Hardware, Network},
};
use crate::{
    desktop_authority::OwnerPermit,
    error::{Error, Result},
    projects::{
        controller::{self, DirectChange, Session},
        Index,
    },
    state::StateRoot,
};
use serde_json::{json, Value};
use std::path::Path;

const UNAVAILABLE: Error =
    Error::Project("Native workspace: operation requires an unported resource or service");
const PROFILE_UNAVAILABLE: Error =
    Error::Project("Native workspace: non-default project projection profile is not supported");
const UNKNOWN: Error = Error::Project("Неизвестная операция Runtime");

pub(crate) enum Request {
    Catalog,
    VmCatalog,
    Preview {
        key: String,
        filters: Value,
    },
    Add(String),
    Remove(String),
    Share {
        key: String,
        shared: bool,
    },
    Create(Box<CreateVm>),
    Hardware {
        name: String,
        change: HardwareChange,
    },
    Network {
        name: String,
        network: Network,
    },
    Shares {
        name: String,
        projects: Value,
    },
    Resize {
        name: String,
        gib: u32,
    },
    RemoveVm(String),
    SshInfo {
        name: String,
        verify: bool,
    },
}
fn shape(v: &Value, req: &[&str], opt: &[&str]) -> Result<()> {
    if v.as_object().is_some_and(|o| {
        req.iter().all(|k| o.contains_key(*k))
            && o.keys()
                .all(|k| req.contains(&k.as_str()) || opt.contains(&k.as_str()))
    }) {
        Ok(())
    } else {
        Err(Error::Invalid)
    }
}
fn text(v: &Value) -> Result<&str> {
    v.as_str().ok_or(Error::Invalid)
}
fn boolean(v: &Value) -> Result<bool> {
    v.as_bool().ok_or(Error::Invalid)
}
fn integer(v: &Value) -> Result<u32> {
    v.as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .ok_or(Error::Invalid)
}
fn disk(v: &Value) -> Result<u32> {
    let n = integer(v)?;
    if lyra_runtime_core::vm_lifecycle::valid_disk_size(u64::from(n)) {
        Ok(n)
    } else {
        Err(Error::Invalid)
    }
}
fn network(v: &Value) -> Result<Network> {
    let mode = v.get("network").map(text).transpose()?.unwrap_or("offline");
    let socks = v.get("socks").filter(|v| !v.is_null());
    // Existing persisted network setting only. No listener or gateway is
    // created here and no external endpoint is contacted.
    match (mode, socks) {
        ("offline", None) => Network::requested(json!("offline")),
        ("socks5", Some(s)) => Network::requested(json!({"socks5":text(s)?})),
        _ => Err(Error::Invalid),
    }
}
fn hardware(v: &Value, create: bool) -> Result<HardwareChange> {
    let memory = v.get("memory").map(integer).transpose()?.unwrap_or(4096);
    let cpus = v.get("cpus").map(integer).transpose()?;
    let region = v.get("region").map(text).transpose()?.map(str::to_owned);
    let ssh = v.get("ssh").map(boolean).transpose()?.unwrap_or(false);
    let bridge = v
        .get(if create { "host_bridge" } else { "bridge" })
        .map(boolean)
        .transpose()?
        .unwrap_or(false);
    // Validate the same legitimate hardware bounds before effects. Do not
    // translate or write any custom projected-identity profile. A missing
    // profile leaves existing metadata as-is; explicit default is no new
    // translation. Existing VMs with nondefault saved profile are not
    // changed by this native candidate.
    let default = Hardware::defaults(ssh, bridge);
    if v.get("profile")
        .is_some_and(|p| p != &default.owner_profile())
    {
        return Err(PROFILE_UNAVAILABLE);
    }
    default.update(
        memory,
        cpus.unwrap_or(2),
        region.clone().unwrap_or_else(|| "utc".into()),
        ssh,
        bridge,
        None,
    )?;
    Ok(HardwareChange {
        memory,
        cpus,
        region,
        ssh,
        bridge,
        profile: None,
    })
}
fn project_list(v: &Value) -> Result<Value> {
    // The existing VmStore approval still pins approved paths against the
    // registry. This preliminary shape check admits no arbitrary path.
    let rows = v.as_array().ok_or(Error::Project("Invalid project list"))?;
    if rows.len() > 128 {
        return Err(Error::Project("Invalid project list"));
    }
    Ok(v.clone())
}
impl Request {
    pub(crate) fn parse(data: Value) -> Result<Self> {
        let op = text(&data["operation"])?;
        let name = || text(&data["name"]).map(str::to_owned);
        let key = || text(&data["project"]).map(str::to_owned);
        match op {
            "catalog" => {
                shape(&data, &["operation"], &["name"])?;
                Ok(Self::Catalog)
            }
            "add" => {
                shape(&data, &["operation", "path"], &["name"])?;
                Ok(Self::Add(text(&data["path"])?.to_owned()))
            }
            "remove" => {
                shape(&data, &["operation", "project"], &["name"])?;
                Ok(Self::Remove(key()?))
            }
            "share-project" => {
                shape(&data, &["operation", "name", "project", "shared"], &[])?;
                Ok(Self::Share {
                    key: key()?,
                    shared: boolean(&data["shared"])?,
                })
            }
            "preview-share" => {
                shape(&data, &["operation", "name", "project", "filters"], &[])?;
                if !text(&data["name"])?.is_empty() {
                    return Err(Error::Invalid);
                }
                let filters = &data["filters"];
                shape(filters, &["gitignore", "lyraignore", "private"], &[])?;
                if !filters.as_object().unwrap().values().all(Value::is_boolean) {
                    return Err(Error::Invalid);
                }
                Ok(Self::Preview {
                    key: key()?,
                    filters: filters.clone(),
                })
            }
            "qemu-catalog" => {
                shape(&data, &["operation", "name"], &[])?;
                Ok(Self::VmCatalog)
            }
            "qemu-create" => {
                shape(
                    &data,
                    &["operation", "name", "projects"],
                    &[
                        "network",
                        "ssh",
                        "host_bridge",
                        "socks",
                        "profile",
                        "disk_gib",
                        "cpus",
                        "memory",
                        "region",
                    ],
                )?;
                let disk_gib = data.get("disk_gib").map(disk).transpose()?.unwrap_or(16);
                let h = hardware(&data, true)?;
                let hardware = Hardware::defaults(h.ssh, h.bridge).update(
                    h.memory,
                    h.cpus.unwrap_or(2),
                    h.region.unwrap_or_else(|| "utc".into()),
                    h.ssh,
                    h.bridge,
                    h.profile,
                )?;
                Ok(Self::Create(Box::new(CreateVm {
                    name: name()?,
                    projects: project_list(&data["projects"])?,
                    network: network(&data)?,
                    hardware,
                    disk_gib,
                })))
            }
            "qemu-configure-hardware" => {
                shape(
                    &data,
                    &["operation", "name", "memory", "ssh", "bridge"],
                    &["profile", "cpus", "region"],
                )?;
                Ok(Self::Hardware {
                    name: name()?,
                    change: hardware(&data, false)?,
                })
            }
            "qemu-configure-network" => {
                shape(&data, &["operation", "name", "network"], &["socks"])?;
                Ok(Self::Network {
                    name: name()?,
                    network: network(&data)?,
                })
            }
            "qemu-configure-shares" => {
                shape(&data, &["operation", "name", "projects"], &[])?;
                Ok(Self::Shares {
                    name: name()?,
                    projects: project_list(&data["projects"])?,
                })
            }
            "qemu-resize-disk" => {
                shape(&data, &["operation", "name", "disk_gib"], &[])?;
                Ok(Self::Resize {
                    name: name()?,
                    gib: disk(&data["disk_gib"])?,
                })
            }
            "qemu-remove" => {
                shape(&data, &["operation", "name"], &[])?;
                Ok(Self::RemoveVm(name()?))
            }
            "qemu-ssh-info" => {
                shape(&data, &["operation", "name", "verify"], &[])?;
                Ok(Self::SshInfo {
                    name: name()?,
                    verify: boolean(&data["verify"])?,
                })
            }
            // Recognized ordinary operations not yet implemented in this
            // candidate. No synthetic positive or legacy fallback.
            "qemu-action"
            | "qemu-console-open"
            | "qemu-console-output"
            | "qemu-console-input"
            | "qemu-sync-network"
            | "qemu-proxy-gate"
            | "choose"
            | "desktop-approvals-install"
            | "desktop-approvals-pair"
            | "desktop-approvals-revoke"
            | "dispatcher-status"
            | "dispatcher-resume"
            | "host-command"
            | "host-bridge-poll"
            | "host-bridge-answer"
            | "harness-status"
            | "harness-install"
            | "harness-access"
            | "paseo-desktop-status"
            | "paseo-desktop-open"
            | "paseo-status"
            | "paseo-install"
            | "paseo-start"
            | "paseo-stop"
            | "paseo-connect"
            | "paseo-dispatch-install"
            | "paseo-repair-codex" => Err(UNAVAILABLE),
            _ => Err(UNKNOWN),
        }
    }
}

pub(crate) enum Reply {
    Projects,
    Vms,
    Json(Value),
}

/// Existing admitted owner resources, borrowed in a single controller
/// operation. The outer HTTP host holds its owner mutex, and supplies a
/// typed permit. Catalog evidence is assembled by the existing owner view
/// (separate from mutation), so no fixture fields are part of this domain.
pub(crate) struct Workspace<'a> {
    pub root: &'a StateRoot,
    pub home: &'a Path,
    pub protected: &'a Path,
    pub index: &'a mut Index,
    pub session: &'a mut Option<Session>,
    pub pool: &'a mut LivePool,
    pub relay: &'a ReviewedRelay,
}
impl Workspace<'_> {
    fn load(&mut self) -> Result<()> {
        if self.session.is_none() {
            let (session, _) = controller::load(self.root, self.home)?;
            let session = session.ok_or(Error::Project(
                "Native workspace: unsupported legacy project index encoding",
            ))?;
            *self.index = session.index().clone();
            *self.session = Some(session);
        }
        Ok(())
    }
    fn change(&mut self, change: DirectChange<'_>) -> Result<Option<String>> {
        self.load()?;
        let session = self.session.as_mut().ok_or(Error::Invalid)?;
        match session.direct_change(self.root, self.home, change) {
            Ok(reply) => {
                *self.index = session.index().clone();
                Ok(reply)
            }
            Err(e) => {
                // Match existing ordinary controller: no automatic retry,
                // next explicit request reloads after state uncertainty.
                if matches!(e, Error::State(_)) {
                    *self.session = None;
                }
                Err(e)
            }
        }
    }
    pub(super) fn check_session(&mut self) -> Result<()> {
        self.load()?;
        let session = self.session.as_ref().ok_or(Error::Invalid)?;
        if let Err(e) = session.verify_current(self.root) {
            if matches!(e, Error::State(_)) {
                *self.session = None;
            }
            return Err(e);
        }
        Ok(())
    }
    fn project_effect(&mut self, result: Result<Value>) -> Result<Reply> {
        match result {
            Ok(_) => Ok(Reply::Vms),
            Err(e) => {
                if matches!(e, Error::State(_)) {
                    *self.session = None;
                }
                Err(e)
            }
        }
    }
    fn ordinary_vm(&mut self, name: &str) -> Result<()> {
        let saved = self.pool.stopped_pool(name)?.record(name)?;
        // Do not change or interpret an existing non-default projected
        // profile, even if a particular request omits a profile field.
        if saved.hardware.owner_profile() != Hardware::defaults(false, false).owner_profile() {
            return Err(PROFILE_UNAVAILABLE);
        }
        Ok(())
    }
    pub(crate) fn execute(&mut self, request: Request, _permit: &OwnerPermit) -> Result<Reply> {
        match request {
            Request::Catalog => {
                self.check_session()?;
                Ok(Reply::Projects)
            }
            Request::VmCatalog => Ok(Reply::Vms),
            Request::Preview { .. } => Err(Error::Invalid),
            Request::Add(path) => {
                let protected = self.protected;
                let key = self
                    .change(DirectChange::Add {
                        path: &path,
                        protected,
                    })?
                    .ok_or(Error::Invalid)?;
                Ok(Reply::Json(json!({"key":key})))
            }
            Request::Remove(key) => {
                self.change(DirectChange::Remove { key: &key })?;
                Ok(Reply::Json(json!({"ok":true})))
            }
            Request::Share { key, shared } => {
                if !shared {
                    super::clean_trees::check_project_release(self.root, &key)?;
                }
                self.change(DirectChange::Shared { key: &key, shared })?;
                Ok(Reply::Json(json!({"ok":true})))
            }
            Request::Create(request) => {
                self.check_session()?;
                let session = self.session.as_ref().ok_or(Error::Invalid)?;
                let result = self
                    .pool
                    .stopped_pool(&request.name)?
                    .create_authorized(*request, self.relay, session);
                self.project_effect(result)
            }
            Request::Hardware { name, change } => {
                self.ordinary_vm(&name)?;
                self.pool
                    .stopped_pool(&name)?
                    .configure_hardware(&name, change)?;
                Ok(Reply::Vms)
            }
            Request::Network { name, network } => {
                self.ordinary_vm(&name)?;
                self.pool
                    .stopped_pool(&name)?
                    .configure_network(&name, network)?;
                Ok(Reply::Vms)
            }
            Request::Shares { name, projects } => {
                self.ordinary_vm(&name)?;
                self.check_session()?;
                let session = self.session.as_ref().ok_or(Error::Invalid)?;
                let result = self
                    .pool
                    .stopped_pool(&name)?
                    .configure_shares_authorized(&name, &projects, session);
                self.project_effect(result)
            }
            Request::Resize { name, gib } => {
                self.ordinary_vm(&name)?;
                self.pool.stopped_pool(&name)?.resize(&name, gib)?;
                Ok(Reply::Vms)
            }
            Request::RemoveVm(name) => {
                self.ordinary_vm(&name)?;
                super::clean_trees::check_vm_release(self.root, &name)?;
                self.pool.stopped_pool(&name)?.remove(&name)?;
                Ok(Reply::Vms)
            }
            Request::SshInfo { name, verify } => {
                self.ordinary_vm(&name)?;
                let (alias, port) = self.pool.stopped_pool(&name)?.ssh_identity(&name)?;
                let (config, include) = self.root.owner_vm_ssh_info(&alias, port)?;
                // Actual stopped VM: no peer is contacted regardless of
                // verify flag, same old owner UI's false evidence.
                let _ = verify;
                Ok(Reply::Json(
                    json!({"alias":alias,"port":port,"config":config,"include":include,"verified":false,"running":false}),
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_typed_stopped_management_admission() {
        let one = json!({"operation":"qemu-create","name":"demo","projects":[]});
        let Request::Create(vm) = Request::parse(one.clone()).unwrap() else {
            panic!()
        };
        assert_eq!(
            (
                vm.disk_gib,
                vm.hardware.memory,
                vm.hardware.cpus,
                vm.hardware.region.as_str()
            ),
            (16, 4096, 2, "utc")
        );
        for k in ["disk_gib", "memory", "cpus", "host_bridge", "ssh"] {
            let mut raw = one.clone();
            raw[k] = json!("bad");
            assert!(Request::parse(raw).is_err());
        }
        let mut raw = one.clone();
        raw["profile"] = json!({"username":"fake","hostname":"fake","tempdir":"/tmp"});
        assert!(Request::parse(raw).is_err());
        assert!(
            Request::parse(json!({"operation":"qemu-action","name":"demo","action":"start"}))
                .is_err()
        );
        assert!(Request::parse(
            json!({"operation":"qemu-configure-shares","name":"demo","projects":"/tmp"})
        )
        .is_err());
        let preview = json!({"operation":"preview-share","name":"","project":"000000000000000f","filters":{"gitignore":true,"lyraignore":false,"private":true}});
        assert!(matches!(
            Request::parse(preview.clone()).unwrap(),
            Request::Preview { .. }
        ));
        let mut bad = preview;
        bad["path"] = json!("/tmp");
        assert!(Request::parse(bad).is_err());
        assert!(Request::parse(json!({"operation":"catalog"})).is_ok());
        assert!(
            Request::parse(json!({"operation":"qemu-ssh-info","name":"demo","verify":true}))
                .is_ok()
        );
        assert!(Request::parse(
            json!({"operation":"qemu-ssh-info","name":"demo","verify":true,"command":"never"})
        )
        .is_err());
        assert!(Request::parse(
            json!({"operation":"host-command","name":"demo","command":"never"})
        )
        .is_err());
    }
}
