//! Single native management resource owner. Shared by Native Local and isolated tests.
//! This domain owns no listener, alternate writer, or
//! reference to the fixture mode. Unsupported services remain unavailable.
use super::{
    management_diagnostics::project_preview::{PreparedPreview, PreviewGate},
    management_view::{self, BootView, ManagementObservation},
    vm_pool::{LivePool, OwnerVmStatus, ReviewedRelay},
    workspace::{self, Reply},
};
use crate::{
    desktop_authority::OwnerPermit,
    error::{Error, Result},
    projects::{
        Index,
        controller::{self, Session},
    },
    state::StateRoot,
};
use lyra_runtime_core::{HostTarget, vm_lifecycle::RegionStatus};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

pub(super) struct ObservedVm {
    pub name: String,
    pub files: Option<bool>,
    pub bridge: Option<bool>,
    pub gateway: Option<bool>,
    pub boot: BootView,
}
pub(super) struct CatalogSnapshot {
    pub qemu: Value,
    pub evidence: Vec<ObservedVm>,
}
pub(crate) struct RuntimeOwner {
    pub(super) pool: LivePool,
    pub(super) preview_gate: PreviewGate,
    pub(super) index: Index,
    ordinary_index: Option<Session>,
    pub(super) root: Arc<StateRoot>,
    pub(super) home: PathBuf,
    pub(super) protected: PathBuf,
    pub(super) relay: ReviewedRelay,
    pub(super) target: HostTarget,
}
impl RuntimeOwner {
    pub(super) fn lifecycle(
        &mut self,
        name: &str,
        action: lyra_runtime_core::VmAction,
        _permit: OwnerPermit,
    ) -> Result<()> {
        use lyra_runtime_core::VmAction;
        if !crate::vm_registry::valid_vm_name(name) {
            return Err(Error::Invalid);
        }
        self.pool.verify_state(&self.root)?;
        match action {
            VmAction::Start => self.pool.start_offline(name),
            VmAction::Stop => self.pool.stop(name),
            VmAction::Restart => {
                // Capture the current generation under this same exclusive owner.
                let terminal = self.pool.terminal(name)?;
                self.pool.restart_plain(name, &terminal)
            }
        }
    }

    pub(super) fn new(
        root: Arc<StateRoot>,
        home: PathBuf,
        protected: PathBuf,
        mut pool: LivePool,
        relay: ReviewedRelay,
        target: HostTarget,
        ordinary: bool,
    ) -> Result<Self> {
        pool.verify_state(&root)?;
        if ordinary && relay.supports_live_files {pool.bind_live_file_relay(&relay)?;}
        let (index, ordinary_index) = if ordinary {
            let (session, _) = controller::load(&root, &home)?;
            let session = session.ok_or(Error::Project(
                "Native workspace: unsupported legacy project index encoding",
            ))?;
            (session.index().clone(), Some(session))
        } else {
            (Index::load(&root, &home)?, None)
        };
        Ok(Self {
            pool,
            preview_gate: PreviewGate::default(),
            index,
            ordinary_index,
            root,
            home,
            protected,
            relay,
            target,
        })
    }
    fn workspace(&mut self) -> workspace::Workspace<'_> {
        workspace::Workspace {
            root: &self.root,
            home: &self.home,
            protected: &self.protected,
            index: &mut self.index,
            session: &mut self.ordinary_index,
            pool: &mut self.pool,
            relay: &self.relay,
        }
    }
    pub(super) fn execute(&mut self, data: Value, permit: OwnerPermit) -> Result<Reply> {
        self.execute_request(workspace::Request::parse(data)?, permit)
    }
    pub(super) fn execute_request(
        &mut self,
        request: workspace::Request,
        permit: OwnerPermit,
    ) -> Result<Reply> {
        self.pool.verify_owner()?;
        self.workspace().execute(request, &permit)
    }
    pub(super) fn group_request(&mut self, request: workspace::Request, permit: &OwnerPermit) -> Result<Reply> {
        self.pool.verify_owner()?;
        self.workspace().execute(request, permit)
    }
    pub(super) fn prepare_live_common(&mut self,name:&str,desired:&Value,key:&str,removed:bool)->Result<super::vm_pool::LiveCommonPrepared>{
        self.verify_pinned_projects()?;
        self.pool.prepare_live_common(name,desired,key,removed,self.ordinary_index.as_ref().ok_or(Error::Invalid)?)
    }
    pub(super) fn commit_live_common(&mut self,prepared:&super::vm_pool::LiveCommonPrepared)->Result<()> {
        self.verify_pinned_projects()?;
        self.pool.commit_live_common(prepared,self.ordinary_index.as_ref().ok_or(Error::Invalid)?)
    }
    /// Never reload a replaced or invalidated session to authorize a
    /// read. A new approved snapshot needs a separate owner operation.
    pub(super) fn verify_pinned_projects(&self) -> Result<()> {
        self.pool.verify_owner()?;
        let session = self
            .ordinary_index
            .as_ref()
            .ok_or(Error::State("Project index unavailable"))?;
        match session.verify_current(&self.root) {
            Err(Error::State("Project index changed")) => {
                Err(Error::Project("Разрешение на доступ к проекту изменилось"))
            }
            result => result,
        }
    }
    pub(super) fn prepare_preview(
        &mut self,
        data: Value,
        _permit: OwnerPermit,
    ) -> Result<PreparedPreview> {
        self.prepare_preview_inner(data)
    }
    // Called only by the already-authorized native Host Shell planner.
    // The project and all privacy filters are fixed by the caller, not an RPC.
    pub(super) fn prepare_command_preview(&mut self, project: &str) -> Result<PreparedPreview> {
        self.prepare_preview_inner(json!({"operation":"preview-share","name":"","project":project,"filters":{"gitignore":true,"lyraignore":true,"private":true}}))
    }
    fn prepare_preview_inner(&mut self, data: Value) -> Result<PreparedPreview> {
        let workspace::Request::Preview { key, filters } = workspace::Request::parse(data)? else {
            return Err(Error::Invalid);
        };
        self.pool.verify_owner()?;
        match self.workspace().check_session() {
            Err(Error::State("Project index changed")) => {
                return Err(Error::Project("Разрешение на предпросмотр изменилось"));
            }
            other => other?,
        };
        let session = self.ordinary_index.as_ref().ok_or(Error::Invalid)?;
        self.pool
            .prepare_ordinary_preview(session, &key, &filters, &self.preview_gate)
    }
    pub(super) fn project_catalog(&mut self, qemu: Value) -> Result<Value> {
        self.pool.verify_owner()?;
        if let Some(session) = &self.ordinary_index {
            if let Err(e) = session.verify_current(&self.root) {
                self.ordinary_index = None;
                return Err(e);
            }
        }
        management_view::project_catalog(&self.index.projects, qemu)
    }
    pub(super) fn catalog_snapshot(&mut self) -> Result<CatalogSnapshot> {
        self.pool.verify_owner()?;
        let raw = self.pool.pool().catalog();
        let mut errors = raw["errors"].as_array().cloned().unwrap_or_default();
        let mut vms = vec![];
        let mut evidence = vec![];
        for vm in raw["vms"].as_array().ok_or(Error::Invalid)? {
            let name = vm["name"].as_str().ok_or(Error::Invalid)?;
            let (status, boot, console_open, usage) = self.pool.management_status(name)?;
            let stopped;
            let record = if let OwnerVmStatus::Stopped = status {
                stopped = match self.pool.pool().snapshot_stopped(name) {
                    Ok(v) => v,
                    Err(e) => {
                        errors.push(json!({"name":name,"error":e.message()}));
                        continue;
                    }
                };
                &stopped
            } else {
                self.pool.pool().record(name)?
            };
            let files = self.pool.file_worker_state(name);
            let (bridge, gateway) = self.pool.fixture_resource_state(name);
            let default_marker = record
                .hardware
                .pending
                .contains(&lyra_runtime_core::vm_lifecycle::Device::Region);
            let ssh = record.ssh_port.filter(|_| record.hardware.ssh);
            let mut public = record.public();
            // Live allocation changes while a QEMU process runs. Sample the
            // pinned image files, never run a guest command or reuse stale bytes.
            if !matches!(&status, OwnerVmStatus::Stopped) {
                let allocation = self.root.disk_geometry(name).ok().filter(|g|record.geometry.as_ref().is_some_and(|expected|expected.same(g))).map(|g|g.allocated);
                public["disk_allocated_bytes"] = json!(allocation);
            }
            let view = management_view::vm_view(
                public,
                ManagementObservation {
                    status: &status,
                    boot: &boot,
                    // Actual region bootstrap is not supported in these modes.
                    // Keep the existing saved pending/ready convention.
                    region: if default_marker {
                        RegionStatus::Pending
                    } else {
                        RegionStatus::Ready
                    },
                    console_open,
                    bridge_open: bridge == Some(true),
                    gateway_enabled: self.pool.network_fixture_enabled(name), // actual checked synthetic gate only
                    usage,
                    migration_hint: if ssh.is_none() {
                        Some(management_view::migration_command())
                    } else {
                        None
                    },
                    paused_harnesses: crate::harness_policy::Policy::read(&self.root, name)?
                        .status(),
                    profile: record.hardware.owner_profile(),
                },
            )?;
            evidence.push(ObservedVm {
                name: name.to_owned(),
                files,
                bridge,
                gateway,
                boot,
            });
            vms.push(view);
        }
        let (image_ready, image) = crate::cache_status::qemu(&self.root, &self.target)?;
        let regions = lyra_runtime_core::vm_lifecycle::region_catalog();
        // Unsupported capabilities are not advertised on the direct owner.
        // Metadata and current owned resource observations are distinct.
        let qemu = json!({"available":true,"proxy_lab_ready":false,"transparent_ready":false,"ssh_ready":Path::new("/usr/bin/ssh").is_file()&&Path::new("/usr/bin/ssh-keygen").is_file(),"image_ready":image_ready,"image":image,"regions":regions,"write_ready":true,"vms":vms,"errors":errors,"host_shell_ready":false,"desktop_paired":false});
        self.pool.verify_owner()?;
        Ok(CatalogSnapshot { qemu, evidence })
    }
}
