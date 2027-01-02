//! Exclusive native Runtime HTTP operation boundary.
#[path = "project_groups.rs"]
mod project_groups;
#[path = "vm_preferences.rs"]
pub(in crate::owner) mod vm_preferences;
use super::{
    clean_catalog::{self, CleanSkills},
    local_scope::LocalScope,
    management_diagnostics::project_preview::PreparedPreview,
    runtime_owner::RuntimeOwner,
    vm_pool::ReviewedRelay,
    vm_pool::{LivePool, VmPool},
    vm_store::{RegisteredVm, VmStore},
    workspace::Reply,
};
use crate::{
    desktop_authority::OwnerPermit,
    error::{Error, Result},
    qmp_registry::{DirectSupervisor, Registry},
    state::StateRoot,
};
use lyra_runtime_core::{HostTarget, VmAction};
use serde_json::{json, Value};
use std::{path::Path, sync::Arc};
const UNSUPPORTED: Error = Error::Project("This operation is unavailable in Rust Runtime");
fn vm_shell_proposals_enabled() -> bool {
    cfg!(any(target_os="macos",target_os="linux"))
        && std::env::var_os("LYRA_RUST_VM_SHELL_PROPOSALS").is_some_and(|v|v=="1")
}
const INCOMPATIBLE: Error = Error::Project("Incompatible VM in Rust Runtime data directory");
fn capabilities() -> Value {
    let picker = if cfg!(target_os = "macos") {
        Path::new("/usr/bin/osascript")
    } else {
        Path::new("/usr/bin/zenity")
    };
    let mut value=json!({
        "onboarding": true, "vm_defaults": true, "paseo_host_selection": true, "offline_vm": true, "image_prepare": true, "project_catalog": true, "project_groups": true,
        "privacy_mac_probe": true, "privacy_public_ip": Path::new("/usr/bin/curl").is_file(),
        "folder_picker": picker.is_file(), "project_preview": true, "project_first_folder_enable": true,
        "project_folder_open": cfg!(target_os="macos") && Path::new("/usr/bin/open").is_file(),
        "console_read": true, "console_input": true, "project_mounts": true, "skills": true, "stopped_worktrees": true,
        "approved_proxy": true, "persistent_vm_preferences": true, "vm_display_name": true, "vm_disk_usage": true, "vm_disk_shrink": crate::disk_provision::shrink::available(), "vm_network_check": true, "vm_environment": true, "lyra_filter": true, "global_privacy": true, "global_privacy_auto_hide": true, "global_privacy_auto_actions": true, "global_privacy_auto_off": true, "global_privacy_tags": true, "global_privacy_vm_values": true, "global_privacy_vm_preview": true, "network": false, "agent_tools": false, "dispatch_queue": true,
        "local_ssh": Path::new("/usr/bin/ssh").is_file() && Path::new("/usr/bin/ssh-keygen").is_file(),
        "paseo_first_boot": cfg!(target_arch="aarch64") && Path::new("/usr/bin/ssh").is_file() && Path::new("/usr/bin/ssh-keygen").is_file(),
        "paseo_first_boot_auto": cfg!(target_arch="aarch64") && Path::new("/usr/bin/ssh").is_file() && Path::new("/usr/bin/ssh-keygen").is_file(),
        "paseo_connection": cfg!(target_arch="aarch64") && Path::new("/usr/bin/ssh").is_file() && Path::new("/usr/bin/ssh-keygen").is_file(),
        "paseo_package_stage": cfg!(target_arch="aarch64") && Path::new("/usr/bin/ssh").is_file() && Path::new("/usr/bin/ssh-keygen").is_file()
    });
    value["vm_resource_usage"]=json!(true);
    value["ssh_terminal"] = value["local_ssh"].clone();
    value["vm_environment_check"] = json!(true);
    value["vm_ip_intelligence_check"] = value["local_ssh"].clone();
    value["vm_netro_prepare"] = json!(matches!(std::env::consts::ARCH,"aarch64"|"x86_64") && Path::new("/usr/bin/curl").is_file());
    value["global_privacy_local_ip"]=json!(true);
    value["global_privacy_keep"]=json!(true);
    value["global_privacy_local_discovery"]=json!(true);
    value
}
struct ProxyRequest {
    ticket: String,
    route: super::approved_proxy::Route,
    record: RegisteredVm,
    time: std::time::Instant,
    // None is ordinary proxy review. Some is one explicitly reviewed
    // combined selection; neither start operation accepts the other kind.
    proposal: Option<super::vm_shell_proposal::binding::ReviewedSelection>,
}
pub(crate) struct LocalOwner {
    proxy_request: Option<ProxyRequest>,
    next_environment_poll:std::time::Instant,
    runtime: RuntimeOwner,
    skills: CleanSkills,
    commands: shell::Session,
    ssh_changes: std::collections::HashMap<String, (String, bool, (u64, u64), std::time::Instant)>,
    access: crate::toolchain_registry::Registry,
    access_plan: Option<(String, String)>,
    build_plans: super::build_plan::Plans,
    build_plan_enabled: bool,
    skills_trust: Option<std::path::PathBuf>,
    mcp_trust: Option<std::path::PathBuf>,
    mcp_endpoints: Option<std::path::PathBuf>,
    dispatch_trust: Option<std::path::PathBuf>,
    shell_proposal_trust: Option<std::path::PathBuf>,
    shell_proposals: super::shell_proposal::Inbox,
    dispatch: super::clean_dispatch::CleanDispatch,
    mcp: Option<super::clean_mcp::CleanMcp>,
    skills_bundle: std::path::PathBuf,
}
impl LocalOwner {
    pub(crate) fn open(
        root: &Path,
        source: &Path,
        home: &Path,
        protected: &Path,
        assets: &Path,
        scope: LocalScope,
        relay: ReviewedRelay,
        skills_trust: Option<&Path>,
        mcp_trust: Option<&Path>,
        dispatch_trust: Option<&Path>,
        shell_proposal_trust: Option<&Path>,
    ) -> Result<(Arc<StateRoot>, Self)> {
        scope.check_roster(false)?;
        let guard = inherited_guard(root)?;
        let state = Arc::new(StateRoot::open_local(root, source, home, &scope)?);
        let skills = CleanSkills::new(state.clone(), home.to_owned(), protected.to_owned())?;
        let target = HostTarget::current().map_err(Error::Project)?;
        // The owner UI is available before QEMU is installed. Actual VM
        // creation/start still verifies the required executables.
        let endpoints = match std::env::var_os("LYRA_RUST_MCP_ENDPOINTS_DIR") {
            None => None,
            Some(raw) => {
                if mcp_trust.is_none() {
                    return Err(Error::UnsafeDirectory);
                }
                let requested = std::path::PathBuf::from(raw);
                let pinned = super::clean_mcp::endpoint::Root::open(&requested)?;
                let path = pinned.path();
                if home.starts_with(path) {
                    return Err(Error::UnsafeDirectory);
                }
                for other in [
                    state.private_path(),
                    source,
                    protected,
                    assets.parent().ok_or(Error::Invalid)?,
                ]
                .into_iter()
                .chain(
                    [skills_trust, mcp_trust, dispatch_trust, shell_proposal_trust]
                        .into_iter()
                        .flatten(),
                ) {
                    if crate::state::overlap(path, other)? {
                        return Err(Error::UnsafeDirectory);
                    }
                }
                Some(pinned)
            }
        };
        let mcp_endpoints = endpoints.as_ref().map(|p| p.path().to_owned());
        let mut protected_dirs = vec![
            protected.to_owned(),
            assets.parent().ok_or(Error::Invalid)?.to_owned(),
        ];
        for trust in [
            skills_trust,
            mcp_trust,
            dispatch_trust,
            shell_proposal_trust,
            mcp_endpoints.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            if crate::state::overlap(trust, state.private_path())? { return Err(Error::UnsafeDirectory); }
            for project in crate::projects::Index::load(&state, home)?.projects {
                if crate::state::overlap(Path::new(&project.root), trust)? {
                    return Err(Error::UnsafeDirectory);
                }
            }
            protected_dirs.push(trust.to_owned());
        }
        let store = VmStore::new(state.clone(), home.to_owned(), protected_dirs, true, false)?;
        let pool = LivePool::from_stopped_pool(
            VmPool::load(store, Registry::default())?,
            DirectSupervisor::from_clean(&state, guard, scope)?,
        )?;
        let owner = Self {
            skills,
            proxy_request: None,
            next_environment_poll:std::time::Instant::now(),
            commands: Default::default(),
            ssh_changes: Default::default(),
            access: Default::default(),
            access_plan: None,
            build_plans: super::build_plan::Plans::default(),
            build_plan_enabled: cfg!(target_os = "macos")
                && std::env::var_os("LYRA_RUST_BUILD_PLAN").is_some_and(|v| v == "1"),
            skills_trust: skills_trust.map(Path::to_owned),
            mcp_trust: mcp_trust.map(Path::to_owned),
            mcp_endpoints,
            dispatch_trust: dispatch_trust.map(Path::to_owned),
            shell_proposal_trust: shell_proposal_trust.map(Path::to_owned),
            shell_proposals: Default::default(),
            dispatch: super::clean_dispatch::CleanDispatch::new(state.clone()),
            mcp: mcp_trust
                .map(|_| super::clean_mcp::CleanMcp::new(state.clone()).with_endpoints(endpoints)),
            skills_bundle: source.to_owned(),
            runtime: RuntimeOwner::new(
                state.clone(),
                home.to_owned(),
                protected.to_owned(),
                pool,
                relay,
                target,
                true,
            )?,
        };
        let catalog = owner.runtime.pool.pool().catalog();
        if catalog["errors"].as_array().is_none_or(|v| !v.is_empty()) {
            return Err(INCOMPATIBLE);
        }
        for vm in catalog["vms"].as_array().ok_or(INCOMPATIBLE)? {
            owner.check_vm(vm["name"].as_str().ok_or(INCOMPATIBLE)?)?;
        }
        Ok((state, owner))
    }
    /// A selected folder is only a candidate, never a project grant.
    /// Live admission must still belong to this same supervisor and catalog.
    pub(crate) fn verify_project_access(&self) -> Result<()> {
        self.runtime.verify_pinned_projects()
    }
    pub(crate) fn prepare_guest_base(&self, data: Value, permit: OwnerPermit) -> Result<crate::release_bundle::guest_pack::OwnerBasePlan> {
        self.runtime.pool.verify_owner()?;
        self.runtime.verify_pinned_projects()?;
        crate::release_bundle::guest_pack::OwnerBasePlan::new(self.runtime.root.clone(), data, permit)
    }
    pub(crate) fn setup_root(&self) -> Result<Arc<StateRoot>> {
        self.runtime.pool.verify_owner()?;
        self.runtime.verify_pinned_projects()?;
        Ok(self.runtime.root.clone())
    }
    pub(crate) fn prepare_paseo(&self, data: Value, permit: OwnerPermit) -> Result<crate::release_bundle::paseo_pack::OwnerPaseoPlan> {
        crate::release_bundle::paseo_pack::OwnerPaseoPlan::new(self.setup_root()?, data, permit)
    }
    pub(crate) fn bind_console(&mut self, gate: crate::desktop_authority::LocalGate) -> Result<()> {
        self.runtime.pool.bind_clean_console(gate)
    }
    pub(crate) fn input(
        &mut self,
        request: crate::desktop_authority::console_input::InputRequest,
        permit: &OwnerPermit,
    ) -> Result<
        crate::desktop_authority::console_input::InputTicket<crate::qmp_registry::DirectHandle>,
    > {
        self.runtime.pool.prepare_clean_input(request, permit)
    }
    pub(crate) fn tick(&mut self) -> Result<()> {
        self.runtime.pool.clean_tick()?;
        self.skills.progress()?;
        if std::time::Instant::now()>=self.next_environment_poll{
            self.next_environment_poll=std::time::Instant::now()+std::time::Duration::from_secs(8);
            self.process_pending_environment()?;
            self.process_pending_paseo()?;
        }
        Ok(())
    }
    pub(crate) fn drain(&mut self) -> Result<()> {
        self.runtime.pool.shutdown_all()?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        loop {
            self.runtime.pool.verify_owner()?;
            if !self.skills.pending()? {
                return Ok(());
            }
            if std::time::Instant::now() >= deadline {
                return Err(Error::State("Skill import unfinished"));
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
    }
    pub(crate) fn prepare_preview(
        &mut self,
        data: Value,
        permit: OwnerPermit,
    ) -> Result<PreparedPreview> {
        self.verify_project_access()?;
        self.runtime.prepare_preview(data, permit)
    }
    fn record_allowed(r: &RegisteredVm) -> bool {
        clean_catalog::offline(&r.network, &r.hardware).is_ok()
            && r.raw_network.as_deref() == Some(b"\"offline\"")
            && r.network.persisted() == b"\"offline\""
            && r.clean_ssh_valid()
            && r.revision.is_some()
            && r.geometry.is_some()
            && r.marker.is_none()
    }
    fn check_vm(&self, name: &str) -> Result<()> {
        if !crate::vm_registry::valid_vm_name(name) {
            return Err(Error::Invalid);
        }
        if !Self::record_allowed(self.runtime.pool.pool().record(name)?) {
            return Err(INCOMPATIBLE);
        }
        Ok(())
    }
    fn catalog(&mut self, projects: bool) -> Result<Value> {
        let mut qemu = self.runtime.catalog_snapshot()?.qemu;
        // Never advertise or provide the old migration command or unsupported
        // devices/tools in the local-only owner.
        self.ssh_changes.clear();
        let mut preferences=vm_preferences::Preferences::load(&self.runtime.root)?;
        preferences.prune_missing(&self.runtime.root)?;
        for vm in qemu["vms"].as_array_mut().ok_or(Error::Invalid)? {
            vm["migration_command"] = Value::Null;
            vm["paused_harnesses"] = json!({});
            vm["write_helper"] = json!(false);
            vm["ssh_port"] = Value::Null;
            let name = vm["name"].as_str().ok_or(Error::Invalid)?;
            let name=name.to_owned();
            let name=name.as_str();
            let local = self.runtime.pool.clean_ssh_status(name)?;
            let r = self.runtime.pool.pool().record(name)?;
            let proxy = self.runtime.pool.proxy_view(name);
            vm["preferences"]=preferences.public(r)?;
            if vm["preferences"]["environment_armed"]==true && !vm["preferences"]["environment_pending"].is_null() && vm["preferences"]["environment_error"].is_null(){vm["ready"]=json!(false);}
            let proposal = self.runtime.pool.vm_proposal_presence(name);
            let capable = vm["state"] == "Stopped"
                && self
                    .runtime
                    .root
                    .marker_read(name, "mount-service")?
                    .as_deref()
                    == Some(self.runtime.relay.version.as_bytes());
            if vm["state"] == "Stopped" && r.ssh_port.is_some() && Self::record_allowed(r) {
                let ticket = crate::toolchain_registry::nonce()?;
                self.ssh_changes.insert(
                    name.to_owned(),
                    (
                        ticket.clone(),
                        r.hardware.ssh,
                        r.dir,
                        std::time::Instant::now(),
                    ),
                );
                vm["ssh_change"] = json!({"ticket":ticket,"enabled":r.hardware.ssh});
            }
            vm["proxy_supported"] = json!(capable);
            vm["approved_proxy"] = proxy;
            vm["shell_proposal"] = proposal;
            vm["local_ssh"] = local;
        }
        qemu["regions"] = lyra_runtime_core::vm_lifecycle::region_catalog();
        qemu["ssh_ready"] = json!(false);
        qemu["write_ready"] = json!(true);
        qemu["native_rust"] = json!(true);
        qemu["capabilities"] = capabilities();
        qemu["vm_defaults"] = json!(preferences.defaults());
        qemu["global_filter"] = json!(preferences.global_filter());
        qemu["available"] = json!(crate::binary(&self.runtime.target).is_ok() && crate::disk_provision::tool().is_ok());
        qemu["capabilities"]["build_plan"] = json!(self.build_plan_enabled);
        qemu["capabilities"]["host_command"] = json!(
            cfg!(target_os = "macos")
                && std::env::var_os("LYRA_RUST_HOST_SHELL").is_some_and(|v| v == "1")
        );
        qemu["capabilities"]["host_shell_vm_quick"]=json!(qemu["capabilities"]["host_command"]==true&&vm_shell_proposals_enabled());
        qemu["capabilities"]["host_shell_vm_access"]=qemu["capabilities"]["host_shell_vm_quick"].clone();
        qemu["capabilities"]["paseo_vm_approval"]=qemu["capabilities"]["host_shell_vm_quick"].clone();
        qemu["capabilities"]["host_build"] = json!(false);
        qemu["capabilities"]["toolchain_validation"] = json!(self.build_plan_enabled);
        qemu["capabilities"]["toolchain_probe"] = json!(self.build_plan_enabled);
        qemu["capabilities"]["rust_file_check"] =
            json!(self.build_plan_enabled && cfg!(target_os = "macos"));
        qemu["capabilities"]["mcp_owner_plan"] = json!(self.mcp.is_some());
        qemu["capabilities"]["host_shell_proposal_inbox"] = json!(self.shell_proposal_enabled());
        qemu["capabilities"]["vm_shell_proposals"] = json!(vm_shell_proposals_enabled());
        qemu["capabilities"]["proxy_vm_shell_proposals"] = json!(vm_shell_proposals_enabled());
        if projects {
            let mut value=self.runtime.project_catalog(qemu)?;
            self.project_group_view(&mut value)?;
            Ok(value)
        } else {
            Ok(qemu)
        }
    }
    pub(crate) fn skill_operation(
        &mut self,
        data: Value,
        permit: OwnerPermit,
    ) -> Result<clean_catalog::SkillReply> {
        self.tick()?;
        if data["operation"] == "import-skill" {
            for trust in [
                &self.skills_trust,
                &self.mcp_trust,
                &self.dispatch_trust,
                &self.shell_proposal_trust,
                &self.mcp_endpoints,
            ]
            .into_iter()
            .flatten()
            {
                if crate::state::overlap(
                    Path::new(data["path"].as_str().ok_or(Error::Invalid)?),
                    trust,
                )? {
                    return Err(Error::Invalid);
                }
            }
        }
        self.skills.operation(data, permit)
    }
    pub(crate) fn bridge_skill_import(
        &mut self,
        selection: crate::desktop_authority::folder_picker::SkillSelection,
        permit: crate::skills_bridge::SkillsPermit,
    ) -> Result<clean_catalog::SkillReply> {
        self.runtime.pool.verify_owner()?;
        self.runtime.verify_pinned_projects()?;
        let path = selection.path();
        if crate::state::overlap(path, self.runtime.root.private_path())?
            || crate::state::overlap(path, &self.skills_bundle)?
            || self
                .skills_trust
                .as_ref()
                .is_none_or(|trust| crate::state::overlap(path, trust).unwrap_or(true))
        {
            return Err(Error::Invalid);
        }
        if [&self.mcp_trust, &self.dispatch_trust, &self.shell_proposal_trust, &self.mcp_endpoints]
            .into_iter()
            .flatten()
            .any(|trust| crate::state::overlap(path, trust).unwrap_or(true))
        {
            return Err(Error::Invalid);
        }
        self.skills.bridge_import(selection, permit)
    }
    fn dispatch_operation(
        &mut self,
        data: super::clean_dispatch::Operation,
        access: super::clean_dispatch::Access,
    ) -> Result<Value> {
        self.runtime.pool.verify_owner()?;
        self.runtime.verify_pinned_projects()?;
        let identity = self
            .runtime
            .index
            .projects
            .iter()
            .find(|p| p.key == data.project() && p.shared)
            .map(|p| p.identity)
            .ok_or(Error::Project("Dispatch project unavailable"))?;
        self.dispatch.execute(data, access, identity)
    }
    fn shell_proposal_enabled(&self)->bool {
        self.shell_proposal_trust.is_some() && cfg!(target_os="macos") &&
            std::env::var_os("LYRA_RUST_HOST_SHELL").is_some_and(|v|v=="1")
    }
    fn shell_proposal_project(&self,key:&str)->Result<crate::projects::Project>{
        if !self.shell_proposal_enabled(){return Err(UNSUPPORTED);}
        self.runtime.pool.verify_owner()?;
        self.runtime.verify_pinned_projects()?;
        self.runtime.index.projects.iter().find(|p|p.key==key && p.shared).cloned().ok_or(Error::Invalid)
    }
    pub(crate) fn shell_proposal_submit(&mut self, data:super::shell_proposal::Submit,
        _permit:crate::skills_bridge::ShellProposalPermit)->Result<Value>{
        let project=self.shell_proposal_project(&data.project)?;
        self.shell_proposals.submit(data,&project)
    }
    pub(crate) fn dispatch_handoff(
        &mut self,
        data: super::clean_dispatch::Operation,
        _permit: crate::skills_bridge::DispatchPermit,
    ) -> Result<Value> {
        if self.dispatch_trust.is_none() {
            return Err(Error::Invalid);
        }
        self.dispatch_operation(data, super::clean_dispatch::Access::TrustedHandoff)
    }
    pub(crate) fn mcp_operation(
        &mut self,
        data: crate::skills_bridge::McpOperation,
        _permit: crate::skills_bridge::McpPermit,
    ) -> Result<Value> {
        use crate::skills_bridge::McpOperation::*;
        self.runtime.pool.verify_owner()?;
        let mcp = self.mcp.as_ref().ok_or(Error::Invalid)?;
        match data {
            Catalog {} => mcp.catalog(),
            EndpointStatus { expected_revision, server } => mcp.endpoint_status(expected_revision, &server),
            SetEnabled {
                expected_revision,
                server,
                enabled,
            } => mcp.set_enabled(expected_revision, &server, enabled),
            Remove {
                expected_revision,
                server,
            } => mcp.remove(expected_revision, &server),
            RevokeTool {
                expected_revision,
                server,
                tool,
            } => mcp.revoke(expected_revision, &server, &tool),
            PickRegister { .. } => Err(Error::Invalid),
        }
    }
    pub(crate) fn mcp_register(
        &mut self,
        expected_revision: u64,
        selected: crate::desktop_authority::folder_picker::McpManifestSelection,
        _permit: crate::skills_bridge::McpPermit,
    ) -> Result<Value> {
        self.runtime.pool.verify_owner()?;
        self.runtime.verify_pinned_projects()?;
        let mcp = self.mcp.as_ref().ok_or(Error::Invalid)?;
        let path = selected.path();
        if self.mcp_trust.is_none()
            || [&self.runtime.protected, &self.skills_bundle]
                .into_iter()
                .map(Path::new)
                .chain(std::iter::once(self.runtime.root.private_path()))
                .chain(
                    [
                        &self.skills_trust,
                        &self.mcp_trust,
                        &self.dispatch_trust,
                        &self.shell_proposal_trust,
                        &self.mcp_endpoints,
                    ]
                    .into_iter()
                    .flatten()
                    .map(|p| p.as_path()),
                )
                .any(|private| crate::state::overlap(private, path).unwrap_or(true))
        {
            return Err(Error::Invalid);
        }
        let bytes = selected.read()?;
        mcp.register_manifest(expected_revision, &bytes)
    }
    pub(crate) fn bridge_skill_operation(
        &mut self,
        request: crate::skills_bridge::SkillOperation,
        permit: crate::skills_bridge::SkillsPermit,
    ) -> Result<clean_catalog::SkillReply> {
        self.runtime.pool.verify_owner()?;
        self.skills.bridge_operation(request, permit)
    }
    fn build_project(&self, key: &str) -> Result<&crate::projects::Project> {
        if !self.build_plan_enabled {
            return Err(UNSUPPORTED);
        }
        self.runtime.verify_pinned_projects()?;
        self.runtime
            .index
            .projects
            .iter()
            .find(|p| p.key == key)
            .ok_or(Error::Invalid)
    }
    pub(crate) fn prepare_build(
        &self,
        request: super::build_plan::Request,
        _permit: &OwnerPermit,
    ) -> Result<super::build_plan::Prepared> {
        let project = self.build_project(&request.project)?;
        super::build_plan::Prepared::new(request, project)
    }
    pub(crate) fn finish_build_plan(
        &mut self,
        prepared: super::build_plan::Prepared,
        toolchain: crate::desktop_authority::folder_picker::BuildToolchainCandidate,
        _permit: OwnerPermit,
    ) -> Result<Value> {
        let project = self.build_project(prepared.key())?.clone();
        let identity = toolchain.identity()?;
        let path = toolchain.path();
        self.access_path(path)?;
        let view = self
            .build_plans
            .prepare(prepared, &project, path, identity)?;
        self.access_plan = None;
        Ok(view)
    }
    fn access_path(&self, path: &Path) -> Result<()> {
        if self.runtime.home.starts_with(path)
            || [&self.runtime.protected, &self.skills_bundle]
                .into_iter()
                .map(Path::new)
                .chain(std::iter::once(self.runtime.root.private_path()))
                .chain(
                    [
                        &self.skills_trust,
                        &self.mcp_trust,
                        &self.dispatch_trust,
                        &self.shell_proposal_trust,
                        &self.mcp_endpoints,
                    ]
                    .into_iter()
                    .flatten()
                    .map(|p| p.as_path()),
                )
                .chain(
                    self.runtime
                        .index
                        .projects
                        .iter()
                        .map(|p| Path::new(&p.root)),
                )
                .any(|private| crate::state::overlap(private, path).unwrap_or(true))
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
    pub(crate) fn paseo_approval_rpc(&mut self,key:&str,data:Value)->Result<Value>{self.paseo_rpc(key,data)}
    pub(crate) fn operation(&mut self, mut data: Value, permit: OwnerPermit) -> Result<Value> {
        self.tick()?;
        let operation=data["operation"].as_str().ok_or(Error::Invalid)?.to_owned(); let op=operation.as_str();
        // Explicit authenticated owner lane only. No live update execution or key access.
        if op=="release-update-status" || op=="release-auto-configure" {
            let setting=op=="release-auto-configure";
            if data["name"]!="" || data.as_object().is_none_or(|o|o.len()!=if setting{3}else{2}) ||
                (setting && !data["enabled"].is_boolean()) {return Err(Error::Invalid);}
            self.runtime.pool.verify_owner()?;
            #[cfg(target_os="macos")]
            {
                let layout=self.runtime.root.update_layout()?;
                if let Some(layout)=layout {
                    return if setting {
                        crate::release_bundle::update::owner_configure(layout,data["enabled"].as_bool().ok_or(Error::Invalid)?)
                    } else {
                        Ok(crate::release_bundle::update::owner_status(layout).unwrap_or_else(|_|json!({"state":"unavailable"})))
                    };
                }
            }
            if setting {return Err(UNSUPPORTED);}
            return Ok(json!({"state":"unsupported"}));
        }
        if matches!(op,"paseo-host-status"|"paseo-host-select"|"paseo-host-clear") {
            let select=op=="paseo-host-select";
            if data["name"]!="" || data.as_object().is_none_or(|o| o.len()!=if select {3}else{2}) {return Err(Error::Invalid);}
            self.runtime.pool.verify_owner()?;
            self.runtime.verify_pinned_projects()?;
            let mut preferences=vm_preferences::Preferences::load(&self.runtime.root)?;
            if select {
                let selected=super::paseo_host::canonical_selection(data["path"].as_str().ok_or(Error::Invalid)?)?;
                preferences.set_host_paseo(&self.runtime.root,Some(selected))?;
            }else if op=="paseo-host-clear" {preferences.set_host_paseo(&self.runtime.root,None)?;}
            return Ok(super::paseo_host::status(&self.runtime.home,preferences.host_paseo()));
        }
        if op == "global-filter-probe-mac" {
            let name = data["name"].as_str().ok_or(Error::Invalid)?;
            if data.as_object().is_none_or(|o| o.len() != 3) || data["confirm"] != true {
                return Err(Error::Invalid);
            }
            self.check_vm(name)?;
            self.runtime.verify_pinned_projects()?;
            return self.runtime.pool.probe_privacy_mac(name);
        }
        if matches!(op, "global-filter-save" | "global-filter-discover" | "global-filter-preview" | "global-filter-results") {
            let keys: &[&str] = match op {
                "global-filter-save" | "global-filter-results" => &["operation","name","filter"],
                "global-filter-preview" => &["operation","name","filter","text"],
                _ => &["operation","name"],
            };
            let name=data["name"].as_str().ok_or(Error::Invalid)?;
            if (matches!(op,"global-filter-save"|"global-filter-discover")&&!name.is_empty()) || !data.as_object().is_some_and(|o| o.len() == keys.len() && keys.iter().all(|k| o.contains_key(*k))) {
                return Err(Error::Invalid);
            }
            self.runtime.pool.verify_owner()?;
            if op == "global-filter-discover" {
                return Ok(super::lyra_filter::tagged_privacy_suggestions(&self.runtime.home));
            }
            self.runtime.verify_pinned_projects()?;
            if op == "global-filter-save" {
                return vm_preferences::Preferences::load(&self.runtime.root)?.set_global_filter(&self.runtime.root, &data["filter"]);
            }
            let filter:super::lyra_filter::PrivacyPolicy=serde_json::from_value(data["filter"].clone()).map_err(|_|Error::Invalid)?;
            filter.validate()?;
            let context = if name.is_empty() {
                super::lyra_filter::PrivacyContext::default()
            } else {
                self.check_vm(name)?;
                self.group_check_start(name)?;
                let settings = vm_preferences::Preferences::load(&self.runtime.root)?;
                self.runtime.pool.privacy_context(name, None, &settings, Some(&filter))?
            };
            let hostname=super::lyra_filter::local_hostname();
            if op=="global-filter-results" {
                let results=filter.rules.iter().map(|r|json!({
                    "source":r.source,"result":filter.apply_in(&r.source,&self.runtime.home,&hostname,&context)
                })).collect::<Vec<_>>();
                let mut reply = json!({"results":results});
                let local_sources=filter.rules.iter().filter(|r|super::lyra_filter::nonpublic_ip(&r.source)).map(|r|&r.source).collect::<Vec<_>>();
                if !local_sources.is_empty(){reply["local_ip_sources"]=json!(local_sources);}
                if let Some(status) = context.mac_status { reply["mac_status"] = json!(status); }
                return Ok(reply);
            }
            let input=data["text"].as_str().ok_or(Error::Invalid)?;
            if input.len()>4096 { return Err(Error::Project("Предпросмотр ограничен 4096 байтами")); }
            let before=if input.is_empty(){filter.preview_sample(&self.runtime.home,&hostname)}else{input.to_owned()};
            let after=filter.apply_in(&before,&self.runtime.home,&hostname,&context);
            let mut reply=json!({"before":before,"after":after});
            if input.is_empty() && !name.is_empty() {
                reply["mount_checks"]=json!(filter.mount_checks(&self.runtime.home,&hostname,&context));
            }
            return Ok(reply);
        }
        if op == "vm-defaults-save" {
            if data["name"] != "" || data.as_object().is_none_or(|o| o.len() != 3 || !o.contains_key("defaults")) { return Err(Error::Invalid); }
            self.runtime.pool.verify_owner()?;
            self.runtime.verify_pinned_projects()?;
            return vm_preferences::Preferences::load(&self.runtime.root)?.set_defaults(&self.runtime.root, &data["defaults"]);
        }
        if matches!(op,"qemu-name-save"|"qemu-resource-save"|"qemu-network-save"|"qemu-filter-save"|"qemu-environment-save"){let name=data["name"].as_str().ok_or(Error::Invalid)?.to_owned();return self.save_preferences(&name,data,&permit);}
        if op.starts_with("project-group")||op.starts_with("project-folder-")||op.starts_with("project-common-")||op.starts_with("project-working-")||op.starts_with("project-git-"){return self.group_operation(data,permit);}
        if matches!(op,"add"|"remove"|"share-project"|"qemu-configure-shares") && self.group_active()?{return Err(Error::Project("Управление общим доступом перенесено в Проекты"));}
        if matches!(op,"qemu-create"|"qemu-create-configured") {
            crate::binary(&self.runtime.target)?;
            crate::disk_provision::tool()?;
        }
        // The UI can request automatic preparation without making VM creation
        // depend on cache availability or the isolated staging preconditions.
        // Explicit true retains the strict legacy contract.
        let (paseo_requested,paseo_auto)=if matches!(op,"qemu-create"|"qemu-create-configured") {
            match data.as_object_mut().ok_or(Error::Invalid)?.remove("paseo_first_boot"){
                None|Some(Value::Bool(false))=>(false,false),
                Some(Value::Bool(true)) if capabilities()["paseo_first_boot"]==true=>(true,false),
                Some(Value::String(mode)) if mode=="auto" && capabilities()["paseo_first_boot_auto"]==true=>(true,true),
                _=>return Err(Error::Invalid),
            }
        }else{(false,false)};
        if op=="qemu-create-configured"{
            let env:vm_preferences::Environment=serde_json::from_value(data.as_object_mut().ok_or(Error::Invalid)?.remove("environment").ok_or(Error::Invalid)?).map_err(|_|Error::Invalid)?;
            env.validate()?;
            if data["ssh"]!=true{return Err(Error::Project("Для настройки окружения при первом запуске необходимо локальное SSH-управление"))}
            let name=data["name"].as_str().ok_or(Error::Invalid)?.to_owned();
            data["operation"]=json!("qemu-create");
            self.group_create_vm(&mut data)?;
            let paseo_first_boot=if paseo_requested { if paseo_auto { self.check_initial_paseo(&data).is_ok() } else { self.check_initial_paseo(&data)?; true } } else { false };
            match clean_catalog::execute(&mut self.runtime,data,permit)?{
                Reply::Vms=>{},
                _=>return Err(Error::Invalid),
            }
            self.stage_initial_environment(&name,env).map_err(|_|Error::State("VM создана, но не удалось сохранить окружение. Откройте настройки VM."))?;
            if paseo_first_boot{self.stage_initial_paseo(&name).map_err(|_|Error::State("VM created, but Paseo first-boot intent was not saved"))?;}
            return self.catalog(false);
        }
        if op=="qemu-create"{
            self.group_create_vm(&mut data)?;
            let paseo_first_boot=if paseo_requested { if paseo_auto { self.check_initial_paseo(&data).is_ok() } else { self.check_initial_paseo(&data)?; true } } else { false };
            if paseo_first_boot {
                let name=data["name"].as_str().ok_or(Error::Invalid)?.to_owned();
                match clean_catalog::execute(&mut self.runtime,data,permit)?{Reply::Vms=>{},_=>return Err(Error::Invalid)}
                self.stage_initial_paseo(&name).map_err(|_|Error::State("VM created, but Paseo first-boot intent was not saved"))?;
                return self.catalog(false);
            }
        }
        if matches!(op,"paseo-approval-issue"|"paseo-approval-revoke"){return self.paseo_pair_owner(data,permit);}
        if op.starts_with("host-command-") {
            return self.command_operation(data, permit);
        }
        if op.starts_with("toolchain-") || op == "host-shell-plan" {
            return self.access_operation(data, permit);
        }
        if op == "remove"
            && data.as_object().is_some_and(|o| {
                o.keys()
                    .all(|k| matches!(k.as_str(), "operation" | "name" | "project"))
            })
        {
            let p = self.access_project(data["project"].as_str().ok_or(Error::Invalid)?)?;
            self.access.before_remove(&self.runtime.root, &p)?;
            self.commands = Default::default();
            self.build_plans = Default::default();
            self.access_plan = None;
        }
        if op == "build-plan-approve" {
            let approval = super::build_plan::Approval::parse(data)?;
            let project = self.build_project(&approval.project)?.clone();
            if let Some((id, draft)) = &self.access_plan {
                if draft != &approval.draft || !self.build_plans.matches(&approval) {
                    return Err(Error::Invalid);
                }
                let grant = self.access.get(&self.runtime.root, &project, id)?;
                self.access_path(&grant.path)?;
                if !grant.rights.read
                    || !grant.directory
                    || (self.build_plans.needs_execute() && !grant.rights.execute)
                {
                    return Err(Error::Invalid);
                }
                self.access.consume(id);
                self.access_plan = None;
            }
            return self.build_plans.approve(approval, &project);
        }
        if op == "build-plan-status" {
            if !self.build_plan_enabled
                || data
                    .as_object()
                    .is_none_or(|o| o.len() != 2 || data["name"] != "")
            {
                return Err(Error::Invalid);
            }
            return Ok(self.build_plans.status());
        }

        // Planning exists only in the authenticated browser owner lane.
        // MCP bridge/guest callers cannot manufacture OwnerPermit or reach this.
        if super::clean_mcp::plan::accepts(op) {
            self.runtime.pool.verify_owner()?;
            self.runtime.verify_pinned_projects()?;
            return self
                .mcp
                .as_mut()
                .ok_or(Error::Invalid)?
                .owner_plan(data, permit);
        }
        if op == "add" {
            for trust in [
                &self.skills_trust,
                &self.mcp_trust,
                &self.dispatch_trust,
                &self.shell_proposal_trust,
                &self.mcp_endpoints,
            ]
            .into_iter()
            .flatten()
            {
                let raw = data["path"].as_str().ok_or(Error::Invalid)?;
                let path = crate::projects::expand_home(raw, &self.runtime.home)?;
                if crate::state::overlap(&path, trust)? {
                    return Err(Error::Invalid);
                }
            }
        }
        let shape = |keys: &[&str]| {
            data.as_object()
                .is_some_and(|o| o.len() == keys.len() && keys.iter().all(|k| o.contains_key(*k)))
        };
        if op=="qemu-filter-discover"{
            if !shape(&["operation","name"]){return Err(Error::Invalid)}
            let name=data["name"].as_str().ok_or(Error::Invalid)?;
            self.check_vm(name)?;
            return Ok(json!({"values":super::lyra_filter::local_privacy_suggestions(&self.runtime.home)}));
        }
        if op=="qemu-filter-preview"{
            if !shape(&["operation","name","filter","text"]){return Err(Error::Invalid)}
            let name=data["name"].as_str().ok_or(Error::Invalid)?;
            self.check_vm(name)?;
            let filter:super::lyra_filter::Filter=serde_json::from_value(data["filter"].clone()).map_err(|_|Error::Invalid)?;
            filter.validate()?;
            let input=data["text"].as_str().ok_or(Error::Invalid)?;
            if input.len()>4096{return Err(Error::Project("Предпросмотр ограничен 4096 байтами"))}
            let hostname=super::lyra_filter::local_hostname();
            // On a stopped VM, the preview depicts the currently configured
            // plan only. On a running VM, use acknowledged live mounts.
            let mounts=if self.runtime.verify_pinned_projects().is_ok() && self.group_check_start(name).is_ok(){
                self.runtime.pool.filter_mount_paths(name,None).unwrap_or_default()
            }else{vec![]};
            let before=if input.is_empty(){filter.preview_with_mounts(&self.runtime.home,&hostname,&mounts)}else{input.to_owned()};
            let after=filter.apply_with_mounts(&before,&self.runtime.home,&hostname,&mounts);
            return Ok(json!({"before":before,"after":after}));
        }
        if matches!(op,"qemu-paseo-connect"|"qemu-paseo-disconnect"|"qemu-paseo-connection-status") {
            if capabilities()["paseo_connection"]!=true{return Err(UNSUPPORTED);}
            if !shape(&["operation","name","terminal"]){return Err(Error::Invalid);}
            let name=data["name"].as_str().ok_or(Error::Invalid)?;
            let terminal=data["terminal"].as_str().ok_or(Error::Invalid)?;
            let action=match op{"qemu-paseo-connect"=>"start","qemu-paseo-disconnect"=>"stop",_=>"status"};
            if action=="start"{self.check_vm(name)?;self.runtime.verify_pinned_projects()?;if !self.paseo_manual_allowed(name)?{return Err(Error::Project("Paseo first-boot preparation is still bound to this VM"));}}
            return self.runtime.pool.clean_paseo_link(name,terminal,action);
        }
        if op=="qemu-paseo-stage" {
            if capabilities()["paseo_package_stage"]!=true{return Err(UNSUPPORTED);}
            if !shape(&["operation","name","terminal"]){return Err(Error::Invalid)}
            let name=data["name"].as_str().ok_or(Error::Invalid)?;
            let terminal=data["terminal"].as_str().ok_or(Error::Invalid)?;
            self.check_vm(name)?;
            if !self.paseo_manual_allowed(name)?{return Err(Error::Project("Paseo first-boot intent is already bound to this VM"));}
            return self.runtime.pool.clean_stage_paseo(name,terminal);
        }
        if matches!(op,"qemu-disk-shrink-assess"|"qemu-disk-shrink") {
            if capabilities()["vm_disk_shrink"]!=true {return Err(UNSUPPORTED);}
            let apply=op=="qemu-disk-shrink";
            if !(if apply{shape(&["operation","name","disk_gib","confirm"])}else{shape(&["operation","name"])}){return Err(Error::Invalid);}
            let name=data["name"].as_str().ok_or(Error::Invalid)?;
            self.check_vm(name)?;self.runtime.verify_pinned_projects()?;
            if apply {
                if data["confirm"]!=true{return Err(Error::Invalid);}
                let gib=data["disk_gib"].as_u64().and_then(|n|u32::try_from(n).ok()).ok_or(Error::Invalid)?;
                return self.runtime.pool.stopped_pool(name)?.shrink_disk(name,gib);
            }
            return self.runtime.pool.stopped_pool(name)?.shrink_assessment(name);
        }
        if matches!(op,"qemu-disk-usage"|"qemu-resource-usage"){
            if !shape(&["operation","name"]){return Err(Error::Invalid)}
            let name=data["name"].as_str().ok_or(Error::Invalid)?;
            self.check_vm(name)?;
            self.runtime.pool.verify_owner()?;
            let trusted=self.runtime.pool.pool().record(name)?.geometry.as_ref().ok_or(Error::Invalid)?;
            let observed=self.runtime.root.disk_geometry(name)?;
            if !trusted.same(&observed){return Err(INCOMPATIBLE);}
            self.runtime.pool.verify_owner()?;
            if op=="qemu-resource-usage" {
                let (memory_mib,resident)=self.runtime.pool.clean_memory_usage(name)?;
                return Ok(json!({"disk_gib":observed.gib,"disk_allocated_bytes":observed.allocated,"memory_mib":memory_mib,"memory_resident_bytes":resident}));
            }
            return Ok(json!({"disk_gib":observed.gib,"disk_allocated_bytes":observed.allocated}));
        }
        if op=="netro-cache-prepare" {
            if !shape(&["operation","name"]) || data["name"]!="" {return Err(Error::Invalid);}
            if capabilities()["vm_netro_prepare"]!=true {return Err(UNSUPPORTED);}
            self.runtime.pool.verify_owner()?;
            self.runtime.verify_pinned_projects()?;
            return crate::release_bundle::netro_pack::prepare_for_owner(&self.runtime.root);
        }
        if op=="qemu-environment-check" {
            if !shape(&["operation","name"]){return Err(Error::Invalid)}
            let name=data["name"].as_str().ok_or(Error::Invalid)?;
            self.check_vm(name)?;
            return self.runtime.pool.clean_environment_check(name);
        }
        if op=="qemu-ip-intelligence-check" {
            if !shape(&["operation","name"]) {return Err(Error::Invalid);}
            if capabilities()["vm_ip_intelligence_check"]!=true {return Err(UNSUPPORTED);}
            let name=data["name"].as_str().ok_or(Error::Invalid)?;
            self.check_vm(name)?;
            return self.runtime.pool.clean_ip_intelligence_check(name);
        }
        if op=="qemu-network-check"{
            if !shape(&["operation","name"]){return Err(Error::Invalid)}
            let name=data["name"].as_str().ok_or(Error::Invalid)?;
            self.check_vm(name)?;
            return self.runtime.pool.clean_network_check(name);
        }
        if matches!(op,"qemu-shell-proposal-start"|"qemu-shell-proposal-view"|"qemu-shell-proposal-result"|"qemu-shell-proposal-dismiss"|"qemu-shell-proposal-revoke") {
            if !vm_shell_proposals_enabled(){return Err(UNSUPPORTED);}
            let name=data["name"].as_str().ok_or(Error::Invalid)?;
            if !crate::vm_registry::valid_vm_name(name){return Err(Error::Invalid);}
            match op {
                "qemu-shell-proposal-start"=>{
                    self.proxy_request=None;
                    self.check_vm(name)?;
                    if !shape(&["operation","name","project"]){return Err(Error::Invalid);}
                    self.runtime.verify_pinned_projects()?;
                    self.group_check_start(name)?;
                    // A current reviewed relay must be present in this VM
                    // before we offer its dedicated proposal device.
                    if self.runtime.root.marker_read(name,"mount-service")?.as_deref()
                        !=Some(self.runtime.relay.version.as_bytes()){
                        return Err(Error::Project("Для этого образа нет подтверждённого гостевого канала запросов"));
                    }
                    let project=data["project"].as_str().ok_or(Error::Invalid)?;
                    let route=self.saved_route(name)?;
                    self.apply_pending_resources(name,&permit)?;
                    let selection=super::vm_shell_proposal::binding::Selection::new(project,permit)?;
                    self.begin_paseo_boot(name,false)?;
                    if let Some(route)=route{self.runtime.pool.clean_proxy_proposal_start(name,route,selection)?;}else{self.runtime.pool.clean_proposal_start(name,selection)?;}
                    self.arm_pending_environment(name)?;
                    return self.catalog(false);
                }
                "qemu-shell-proposal-view"=>{
                    if !shape(&["operation","name","generation"]){return Err(Error::Invalid);}
                    return self.runtime.pool.vm_proposal_view(name,data["generation"].as_u64().ok_or(Error::Invalid)?);
                }
                "qemu-shell-proposal-result"=>{
                    let owner_text = if shape(&["operation","name","generation","project","request_id","outcome"]) {
                        None
                    } else if shape(&["operation","name","generation","project","request_id","outcome","owner_text","confirm_owner_text"]) {
                        let text = data["owner_text"].as_str().ok_or(Error::Invalid)?;
                        if data["confirm_owner_text"].as_str() != Some(text) { return Err(Error::Invalid); }
                        Some(text)
                    } else { return Err(Error::Invalid); };
                    return self.runtime.pool.vm_proposal_report(name,data["generation"].as_u64().ok_or(Error::Invalid)?,
                        data["project"].as_str().ok_or(Error::Invalid)?,data["request_id"].as_str().ok_or(Error::Invalid)?,
                        data["outcome"].as_str().ok_or(Error::Invalid)?,owner_text);
                }
                "qemu-shell-proposal-dismiss"=>{
                    if !shape(&["operation","name","generation","request_id"]){return Err(Error::Invalid);}
                    return self.runtime.pool.vm_proposal_dismiss(name,data["generation"].as_u64().ok_or(Error::Invalid)?,
                        data["request_id"].as_str().ok_or(Error::Invalid)?);
                }
                "qemu-shell-proposal-revoke"=>{
                    if !shape(&["operation","name","generation"]){return Err(Error::Invalid);}
                    return self.runtime.pool.vm_proposal_revoke(name,data["generation"].as_u64().ok_or(Error::Invalid)?);
                }
                _=>unreachable!(),
            }
        }
        if op == "shell-proposal-inbox" {
            if !shape(&["operation","name","request"]) || data["name"]!="" {return Err(Error::Invalid);}
            let request=super::shell_proposal::OwnerOperation::parse(data["request"].clone())?;
            let project=self.shell_proposal_project(request.project())?;
            return self.shell_proposals.owner(request,&project);
        }
        if op == "dispatch-queue" {
            if !(shape(&["operation", "request"])
                || (shape(&["operation", "name", "request"]) && data["name"] == ""))
            {
                return Err(Error::Invalid);
            }
            let request = super::clean_dispatch::Operation::parse(data["request"].clone())?;
            return self.dispatch_operation(request, super::clean_dispatch::Access::Owner);
        }
        if op == "qemu-proxy-revoke" {
            if !shape(&["operation", "name", "generation"]) {
                return Err(Error::Invalid);
            }
            let name = data["name"].as_str().ok_or(Error::Invalid)?;
            self.runtime
                .pool
                .revoke_proxy(name, data["generation"].as_u64().ok_or(Error::Invalid)?)?;
            return self.catalog(false);
        }
        if matches!(op, "qemu-proxy-prepare" | "qemu-proxy-start"
            | "qemu-proxy-shell-proposal-prepare" | "qemu-proxy-shell-proposal-start") {
            use super::vm_shell_proposal::binding::{ReviewedSelection,Selection};
            let combined=matches!(op,"qemu-proxy-shell-proposal-prepare"|"qemu-proxy-shell-proposal-start");
            let prepare=matches!(op,"qemu-proxy-prepare"|"qemu-proxy-shell-proposal-prepare");
            // A new review replaces any existing ordinary or combined
            // ticket. A start consumes exactly one ticket even on denial.
            let previous=self.proxy_request.take();
            if combined && !vm_shell_proposals_enabled(){return Err(UNSUPPORTED);}
            let name=data["name"].as_str().ok_or(Error::Invalid)?;
            self.check_vm(name)?;
            self.runtime.verify_pinned_projects()?;
            self.group_check_start(name)?;
            if prepare { self.apply_pending_resources(name,&permit)?; }
            let record=self.runtime.pool.pool().admitted(name)?;
            if self.runtime.root.marker_read(name,"mount-service")?.as_deref()
                !=Some(self.runtime.relay.version.as_bytes()){
                return Err(Error::Project("Для этого образа нет подтверждённого гостевого канала прокси"));
            }
            if prepare {
                let proposal=if combined{
                    if !shape(&["operation","name","route","project"]){return Err(Error::Invalid);}
                    let project=data["project"].as_str().ok_or(Error::Invalid)?;
                    Some(ReviewedSelection::capture(project,&record,self.runtime.pool.pool().store())?)
                }else{
                    if !shape(&["operation","name","route"]){return Err(Error::Invalid);}
                    None
                };
                let route=super::approved_proxy::Route::parse(data["route"].clone())?;
                let ticket=crate::toolchain_registry::nonce()?;
                let review=proposal.as_ref().map_or_else(||route.review(),|p|json!({
                    "proxy":route.review(),"proposal":p.review()
                }));
                let view=json!({"name":name,"ticket":ticket,"review":review});
                self.proxy_request=Some(ProxyRequest{ticket,record,route,time:std::time::Instant::now(),proposal});
                return Ok(view);
            }
            if !shape(&["operation","name","ticket"]){return Err(Error::Invalid);}
            let req=previous.ok_or(INCOMPATIBLE)?;
            if data["ticket"]!=req.ticket || req.time.elapsed().as_secs()>=120
                || !req.record.same(&record) || req.proposal.is_some()!=combined {
                return Err(INCOMPATIBLE);
            }
            self.begin_paseo_boot(name,false)?;
            if let Some(reviewed)=req.proposal {
                let selection=Selection::from_review(reviewed,permit);
                self.runtime.pool.clean_proxy_proposal_start(name,req.route,selection)?;
            }else{
                self.runtime.pool.clean_lifecycle(name,VmAction::Start,Some(req.route))?;
            }
            self.arm_pending_environment(name)?;
            return self.catalog(false);
        }
        if op == "qemu-action" {
            self.proxy_request = None;
            if !shape(&["operation", "name", "action"]) {
                return Err(Error::Invalid);
            }
            let name = data["name"].as_str().ok_or(Error::Invalid)?;
            self.check_vm(name)?;
            let action = match data["action"].as_str() {
                Some("start") => VmAction::Start,
                Some("stop") => VmAction::Stop,
                Some("restart") => VmAction::Restart,
                _ => return Err(Error::Invalid),
            };
            if action != VmAction::Stop {
                self.runtime.verify_pinned_projects()?;
                self.group_check_start(name)?;
            }
            let mut paseo_armed=false;
            if action==VmAction::Stop{
                self.cancel_waiting_paseo(name)?;
                self.runtime.pool.clean_lifecycle(name,action,None)?;
            }else{
                let route=self.saved_route(name)?;
                if action==VmAction::Restart{self.cancel_waiting_paseo(name)?;}
                paseo_armed=self.begin_paseo_boot(name,action==VmAction::Start && route.is_none())?;
                if action==VmAction::Restart && self.has_pending_resources(name)?{
                    // Graceful stop must succeed; no second QEMU on uncertainty.
                    self.runtime.pool.clean_lifecycle(name,VmAction::Stop,None)?;
                    self.apply_pending_resources(name,&permit)?;
                    self.runtime.pool.clean_lifecycle(name,VmAction::Start,route)?;
                }else if action==VmAction::Start{
                    self.apply_pending_resources(name,&permit)?;
                    self.runtime.pool.clean_lifecycle(name,action,route)?;
                }else{
                    self.runtime.pool.clean_lifecycle(name,action,route)?;
                }
            }
            if action!=VmAction::Stop{self.finish_paseo_boot(name,paseo_armed)?;self.arm_pending_environment(name)?;}
            return self.catalog(false);
        }
        if op == "qemu-local-ssh" {
            if !shape(&["operation", "name", "ticket", "enabled"]) {
                return Err(Error::Invalid);
            }
            let name = data["name"].as_str().ok_or(Error::Invalid)?;
            let enable = data["enabled"].as_bool().ok_or(Error::Invalid)?;
            self.check_vm(name)?;
            self.runtime.verify_pinned_projects()?;
            let (ticket, previous, dir, time) =
                self.ssh_changes.remove(name).ok_or(INCOMPATIBLE)?;
            let r = self.runtime.pool.pool().admitted(name)?;
            if data["ticket"] != ticket
                || time.elapsed().as_secs() >= 120
                || dir != r.dir
                || previous != r.hardware.ssh
                || previous == enable
                || r.ssh_port.is_none()
                || !r.clean_ssh_valid()
                || (enable && capabilities()["local_ssh"] != true)
            {
                return Err(INCOMPATIBLE);
            }
            let change = super::vm_pool::HardwareChange {
                memory: r.hardware.memory,
                cpus: Some(r.hardware.cpus),
                region: None,
                ssh: enable,
                bridge: false,
                profile: None,
            };
            self.runtime.execute_request(
                super::workspace::Request::Hardware {
                    name: name.to_owned(),
                    change,
                },
                permit,
            )?;
            return self.catalog(false);
        }
        if op == "qemu-ssh-info" {
            if !shape(&["operation", "name", "verify"]) || data["verify"] != true {
                return Err(Error::Invalid);
            }
            let name = data["name"].as_str().ok_or(Error::Invalid)?;
            self.check_vm(name)?;
            return self.runtime.pool.clean_ssh_info(name);
        }
        if op == "qemu-ssh-terminal-open" {
            if !shape(&["operation", "name"]) { return Err(Error::Invalid); }
            let name = data["name"].as_str().ok_or(Error::Invalid)?;
            self.check_vm(name)?;
            return Ok(json!({"terminal":self.runtime.pool.clean_ssh_terminal_open(name)?}));
        }
        if op == "qemu-ssh-terminal-close" {
            if !shape(&["operation", "name", "terminal"]) { return Err(Error::Invalid); }
            let name = data["name"].as_str().ok_or(Error::Invalid)?;
            self.check_vm(name)?;
            let terminal = data["terminal"].as_str().ok_or(Error::Invalid)?;
            self.runtime.pool.clean_ssh_terminal_close(name, terminal)?;
            return Ok(json!({"closed":true}));
        }
        if op == "qemu-console-open" {
            if !shape(&["operation", "name"]) {
                return Err(Error::Invalid);
            }
            let name = data["name"].as_str().ok_or(Error::Invalid)?;
            self.check_vm(name)?;
            return Ok(json!({"terminal":self.runtime.pool.terminal(name)?}));
        }
        if op == "qemu-console-output" {
            if !shape(&["operation", "name", "terminal", "cursor"]) {
                return Err(Error::Invalid);
            }
            let name = data["name"].as_str().ok_or(Error::Invalid)?;
            self.check_vm(name)?;
            let terminal = data["terminal"].as_str().ok_or(Error::Invalid)?;
            let cursor = data["cursor"].as_u64().ok_or(Error::Invalid)?;
            let s = self.runtime.pool.clean_terminal_snapshot(name, terminal, cursor)?;
            return Ok(
                json!({"output":encode_base64(&s.output),"cursor":s.cursor,"lost":s.lost,"exit":s.exit}),
            );
        }
        if matches!(op, "worktree-create" | "worktree-list" | "worktree-detach") {
            super::clean_trees::validate_request(&data)?;
            // Creating a fresh Git checkout must respect the current named
            // project policy, even if a previous share update was interrupted.
            // Withdrawal remains possible when that policy is unavailable.
            if op == "worktree-create" {
                let name = data["name"].as_str().ok_or(Error::Invalid)?;
                self.check_vm(name)?;
                self.group_check_start(name)?;
            }
            return self.runtime.worktrees(&data, permit);
        }
        if !clean_catalog::accepts(op) {
            return Err(UNSUPPORTED);
        }
        let reply=clean_catalog::execute(&mut self.runtime, data, permit)?;
        self.shell_proposals.retain_projects(&self.runtime.index.projects);
        match reply {
            Reply::Json(v) => Ok(v),
            Reply::Projects => self.catalog(true),
            Reply::Vms => self.catalog(false),
        }
    }
}
use std::{
    fs::{self, File},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::MetadataExt,
    },
};
pub(super) fn inherited_guard(root: &Path) -> Result<File> {
    let fd = std::env::var("LYRA_RUNTIME_SUPERVISOR_FD")
        .ok()
        .and_then(|s| s.parse::<i32>().ok())
        .filter(|n| *n >= 3)
        .ok_or(Error::State("Invalid inherited owner lock"))?;
    let parent = std::env::var("LYRA_RUNTIME_SUPERVISOR_PID")
        .ok()
        .and_then(|s| s.parse::<i32>().ok())
        .ok_or(Error::State("Invalid inherited owner lock"))?;
    if parent <= 1
        || unsafe { libc::getppid() } != parent
        || unsafe { libc::getpid() } != unsafe { libc::getpgrp() }
        || unsafe { libc::getpid() } != unsafe { libc::getsid(0) }
    {
        return Err(Error::State("Invalid inherited owner lock"));
    }
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) } < 0 {
        return Err(Error::State("Invalid inherited owner lock"));
    }
    let duplicate = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) };
    if duplicate < 0 {
        return Err(Error::State("Invalid inherited owner lock"));
    }
    let file = unsafe { File::from_raw_fd(duplicate) };
    let before = file.metadata()?;
    let on_disk = fs::symlink_metadata(root.join(".runtime-supervisor.lock"))?;
    if !on_disk.is_file()
        || on_disk.nlink() != 1
        || on_disk.mode() & 0o077 != 0
        || on_disk.uid() != unsafe { libc::getuid() }
        || (before.dev(), before.ino()) != (on_disk.dev(), on_disk.ino())
        || unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0
    {
        return Err(Error::State("Invalid inherited owner lock"));
    }
    // The independently held duplicate now pins the exact lock; do not leak
    // the original inheritable descriptor to later fixed helpers.
    unsafe { libc::close(fd) };
    Ok(file)
}
// Existing console snapshot contract, binary output encoded without a new dependency.
pub(crate) fn encode_base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        out.push(DIGITS[((n >> 18) & 63) as usize] as char);
        out.push(DIGITS[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            DIGITS[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            DIGITS[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

#[test]
fn privacy_mac_probe_is_paused_and_isolated() {
    let target = HostTarget::from_platform("Darwin", "aarch64").unwrap();
    let args = target.nic_probe_args("/usr/bin/qemu-system-aarch64").unwrap();
    assert!(args.iter().any(|a| a == "-S"));
    assert!(args.windows(2).any(|a| a == ["-nic", "none"]));
    assert!(args.windows(2).any(|a| a == ["-netdev", "hubport,id=isolated,hubid=0"]));
    assert!(args.windows(2).any(|a| a == ["-device", "virtio-net-pci,netdev=isolated"]));
    assert!(!args.iter().any(|a| matches!(a.as_str(), "-drive"|"-blockdev"|"-bios"|"-chardev")
        || a.contains("hostfwd") || a.contains("guestfwd") || a.contains("virtserialport")));
}

#[test]
#[ignore = "requires installed local QEMU and virtualization"]
fn clean_diskless_qmp() {
    let target = HostTarget::current().unwrap();
    let binary = crate::binary(&target).unwrap();
    let args = target.smoke_args(binary.to_str().unwrap()).unwrap();
    assert!(args.windows(2).any(|a| a == ["-nic", "none"]));
    assert!(!args
        .iter()
        .any(|a| matches!(a.as_str(), "-netdev" | "-drive" | "-blockdev" | "-bios")));
    let child =
        lyra_runtime_core::QmpChild::start(args.into_iter().map(Into::into).collect()).unwrap();
    let status = child.smoke_status();
    child.abort().unwrap();
    assert!(matches!(status.unwrap().as_str(), "prelaunch" | "paused"));
}

include!("access.rs");
#[path = "host_session.rs"]
mod shell;
pub(crate) use shell::Stops;
