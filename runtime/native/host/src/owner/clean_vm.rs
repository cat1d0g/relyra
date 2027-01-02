//! Native supervised offline VM lifecycle. All entrypoints borrow the
//! original LivePool exclusively; a restart consumes a single launch plan.
use super::*;
use crate::owner::approved_proxy::{Link, Route};
use crate::owner::guest_mac;
use crate::owner::vm_shell_proposal::binding::{Binding, Selection, MAX_BINDINGS};
use crate::{
    desktop_authority::{
        console_input::{ConsoleInputGate, CurrentConsole, InputRequest, InputTicket},
        LocalGate, OwnerPermit,
    },
    projects::Index,
    qmp_registry::{
        local_ssh_read::{CleanSsh, Readiness},
        CleanTransport,
    },
};
use lyra_runtime_core::{OwnerFileSession, VmAction};

const STALE: Error = Error::Project("VM resource generation changed");
const DENIED: Error = Error::Project("Project mount authorization changed");
const UNSUPPORTED: Error = Error::Project("Unsupported offline VM configuration");

struct SshTerminal {
    ticket: String,
    gate: ConsoleInputGate<DirectHandle>,
    transport: crate::qmp_registry::local_ssh_read::terminal::Terminal,
}
impl Drop for SshTerminal {
    fn drop(&mut self) {
        self.gate.retire();
    }
}

struct Serial {
    session: Arc<ConsoleSession>,
    gate: ConsoleInputGate<DirectHandle>,
}
pub(super) struct Resources {
    transport: CleanTransport,
    proxy: Option<Link>,
    serial: Option<Serial>,
    local_ssh: Option<CleanSsh>,
    ssh_terminal: Option<SshTerminal>,
    paseo_link: Option<crate::qmp_registry::local_ssh_read::paseo_link::Link>,
    proposal: Option<Binding>,
}
impl Resources {
    pub(super) fn session(&self) -> Option<&ConsoleSession> {
        self.serial.as_ref().map(|s| s.session.as_ref())
    }
    pub(super) fn fence_input(&mut self) {
        self.proposal.take(); // revoke and join before closing VM/transport
        self.paseo_link.take(); // close the local listener and exact SSH children before VM shutdown
        self.ssh_terminal.take();
        if let Some(link) = &self.proxy {
            link.cancel()
        }
        if let Some(serial) = &self.serial {
            serial.gate.retire();
        }
    }
    pub(super) fn retire_console(&mut self) {
        self.fence_input();
        if let Some(session) = self.session() {
            session.close();
        }
    }
    pub(super) fn after_reap(mut self) -> Result<()> {
        self.proposal.take();
        self.paseo_link.take();
        self.ssh_terminal.take();
        if let Some(mut link) = self.proxy.take() {
            link.close()?;
        }
        self.transport.retire()
    }
}

// MountReceipt separately validates the project and checkout identities,
// saved transaction revision and exact inheritance of modes and filters.
// A matching physical directory alone cannot grant a non-shared project.
fn check_grants(store: &VmStore, plan: &LaunchMountPlan) -> Result<()> {
    let index = Index::load(&store.state, store.home())?;
    for share in &plan.record().shares {
        if share.public()["filters"]["private"] != true
            || !index.projects.iter().any(|project| {
                project.shared
                    && project.key == share.key
                    && project.identity == share.identity
                    && Path::new(&project.root) == share.path
            })
        {
            return Err(DENIED);
        }
    }
    Ok(())
}

fn check_record(record: &RegisteredVm) -> Result<()> {
    crate::owner::clean_catalog::offline(&record.network, &record.hardware)?;
    if record.raw_network.as_deref() != Some(b"\"offline\"")
        || !record.clean_ssh_valid()
        || record.marker.is_some()
        || record.revision.is_none()
        || record
            .geometry
            .as_ref()
            .is_none_or(|g| record.manifest["disk_gib"] != g.gib)
    {
        return Err(UNSUPPORTED);
    }
    Ok(())
}

/// Exact owner-retained common-only update receipt. Not a generic command
/// or mutation permit, and cannot be constructed from guest request bytes.
pub(crate) struct LiveCommonPrepared {
    name:String,
    handle:DirectHandle,
    before:RegisteredVm,
    next:Vec<Share>,
    expected_rows:Vec<Value>,
    desired_rows:Vec<Value>,
    disk_ids:[(u64,u64);3],
    key:String,
    removed:bool,
    cursor:u64,
}
impl LiveCommonPrepared {pub(crate) fn name(&self)->&str{&self.name}}
fn standalone_common_delta(before:&[Share],next:&[Share],key:&str,removed:bool)->bool{
    let (long,short)=if removed{(before,next)}else{(next,before)};
    long.len()==short.len()+1 && long.iter().filter(|s|s.key==key&&s.common()).count()==1
        && long.iter().filter(|s|s.key!=key).eq(short.iter()) && !short.iter().any(|s|s.key==key)
}
impl LivePool {
    pub(in crate::owner) fn bind_live_file_relay(&mut self,relay:&ReviewedRelay)->Result<()> {
        self.verify_owner()?;
        if !self.supervisor.is_local_owner()||!self.live.is_empty()||self.live_file_relay.is_some()||!relay.supports_live_files{return Err(STALE);}
        self.live_file_relay=Some(relay.version.clone());Ok(())
    }
    pub(crate) fn live_common_available(&mut self,name:&str)->Result<()> {
        self.verify_owner()?;
        let (status,boot,console,_) = self.management_status(name)?;
        let vm=self.live.get(name).ok_or(STALE)?;
        let plan=vm.mount_plan.as_ref().ok_or(STALE)?;
        let files=match vm.files.as_ref(){Some(LiveFiles::Native(f)) if f.live_mounts_enabled()=>f,_=>return Err(Error::Project("Горячие папки требуют актуального гостевого сервиса и перезапуска VM"))};
        if vm.mount_authority_lost||vm.uncertain||vm.clean.is_none()||self.pool.leases.contains_key(name)||!matches!(status,OwnerVmStatus::Active(s) if s.eq_ignore_ascii_case("running"))||!boot.ready||!boot.sync_errors.is_empty()||!console||!files.ready()||!plan.catalog().optional_keys()?.is_empty()||!plan.catalog().share_keys()?.is_subset(&boot.share_keys){return Err(STALE);}
        vm.validate_native(&self.pool.store)?;
        Ok(())
    }
    pub(crate) fn prepare_live_common(&mut self,name:&str,desired:&Value,key:&str,removed:bool,session:&crate::projects::controller::Session)->Result<LiveCommonPrepared>{
        self.live_common_available(name)?;
        let vm=self.live.get(name).ok_or(STALE)?;
        let plan=vm.mount_plan.as_ref().ok_or(STALE)?;
        let before=plan.record().clone();
        let next=self.pool.store.approve_session_shares(session,desired)?;
        if !standalone_common_delta(&before.shares,&next,key,removed){return Err(DENIED);}
        let expected_rows=plan.catalog().shares().map(|s|s.saved().clone()).collect::<Vec<_>>();
        let desired_rows=next.iter().map(|s|s.saved().clone()).collect::<Vec<_>>();
        let files=match vm.files.as_ref(){Some(LiveFiles::Native(f))=>f,_=>return Err(STALE)};
        files.preflight_plain_mounts(vm.handle.generation(),self.pool.store.home(),&expected_rows,&desired_rows)
            .map_err(|e|if e.kind()==std::io::ErrorKind::PermissionDenied || e.raw_os_error()==Some(libc::ESTALE) {Error::Project("Горячее изменение недоступно для этой VM; остановите VM и повторите")}else{e.into()})?;
        self.pool.store.recheck_session_shares(session,&next)?;
        let cursor=vm.clean.as_ref().and_then(Resources::session).ok_or(STALE)?.cursor()?;
        Ok(LiveCommonPrepared{name:name.into(),handle:vm.handle.clone(),before,next,expected_rows,desired_rows,disk_ids:self.pool.store.state.owner_vm_file_ids(name)?,key:key.into(),removed,cursor})
    }
    pub(crate) fn invalidate_common_proposals(&mut self,prepared:&[LiveCommonPrepared])->Result<()> {
        self.verify_owner()?;
        // Preflight every exact generation before dropping any proposal. The
        // retained old selection cannot survive a live project-list change.
        for p in prepared {if self.live.get(&p.name).is_none_or(|v|v.handle!=p.handle||v.clean.is_none()||v.mount_authority_lost){return Err(STALE);}}
        for p in prepared {self.live.get_mut(&p.name).ok_or(STALE)?.clean.as_mut().ok_or(STALE)?.proposal.take();}
        Ok(())
    }
    pub(crate) fn apply_live_common_files(&mut self,p:&LiveCommonPrepared)->Result<()> {
        self.verify_owner()?;
        let vm=self.live.get(&p.name).ok_or(STALE)?;
        if vm.handle!=p.handle||vm.uncertain||vm.mount_authority_lost{return Err(STALE);}
        let plan=vm.mount_plan.as_ref().ok_or(STALE)?;
        let expected=if p.removed{&p.before.shares}else{&p.next};
        if &plan.record().shares!=expected||!self.pool.record(&p.name)?.same(plan.record()){return Err(STALE);}
        vm.validate_native(&self.pool.store)?;
        if vm.clean.as_ref().ok_or(STALE)?.proposal.is_some(){return Err(STALE);}
        let files=match vm.files.as_ref(){Some(LiveFiles::Native(f))=>f,_=>return Err(STALE)};
        files.replace_plain_mounts(p.handle.generation(),self.pool.store.home(),&p.expected_rows,&p.desired_rows)?;
        Ok(())
    }
    pub(crate) fn commit_live_common(&mut self,p:&LiveCommonPrepared,session:&crate::projects::controller::Session)->Result<()> {
        self.verify_owner()?;
        let state=self.state();
        let vm=self.live.get_mut(&p.name).ok_or(STALE)?;
        if vm.handle!=p.handle||vm.uncertain||vm.mount_authority_lost||!self.pool.record(&p.name)?.same(&p.before)||!vm.mount_plan.as_ref().ok_or(STALE)?.record().same(&p.before)||!self.pool.qmp.direct_status(&state,&p.handle)?.eq_ignore_ascii_case("running"){return Err(STALE);}
        let res=vm.clean.as_ref().ok_or(STALE)?;res.transport.verify()?;
        if res.proposal.is_some(){return Err(STALE);}
        self.pool.store.verify_live_mount_record(&p.before)?;
        self.pool.store.recheck_session_shares(session,&p.next)?;
        if state.owner_vm_file_ids(&p.name)?!=p.disk_ids{return Err(STALE);}
        let files=match vm.files.as_ref(){Some(LiveFiles::Native(f)) if f.live_mounts_enabled()=>f,_=>return Err(STALE)};
        let observation:Value=serde_json::from_slice(&files.observation()?).map_err(|_|Error::Invalid)?;
        let expected=if p.removed{&p.desired_rows}else{&p.expected_rows};
        if observation["generation"]!=json!(p.handle.generation())||observation["pid"]!=json!(p.handle.pid())||observation["rows"]!=json!(expected){return Err(STALE);}
        let token=apply_shares(&self.pool.store,&p.name,p.before.dir,p.before.revision.as_deref(),&p.next,||self.pool.store.recheck_session_shares(session,&p.next))?;
        let record=self.pool.store.reconcile_live_shares(&p.before,&p.next,&token,p.disk_ids)?;
        let plan=LaunchMountPlan::capture_running(&self.pool.store,record.clone())?;
        check_grants(&self.pool.store,&plan)?;
        if !plan.catalog().optional_keys()?.is_empty()||!self.pool.qmp.direct_status(&state,&p.handle)?.eq_ignore_ascii_case("running"){return Err(STALE);}
        self.pool.records.insert(p.name.clone(),record);vm.mount_plan=Some(plan);Ok(())
    }
    pub(crate) fn verify_live_common(&mut self,p:&LiveCommonPrepared,deadline:std::time::Instant)->Result<()> {
        self.verify_owner()?;
        let state=self.state();let vm=self.live.get(&p.name).ok_or(STALE)?;
        if vm.handle!=p.handle||vm.mount_authority_lost{return Err(STALE);}
        let res=vm.clean.as_ref().ok_or(STALE)?;
        res.session().ok_or(STALE)?.wait(lyra_runtime_core::console_session::Marker::LiveShareAcknowledgement{key:&p.key,removed:p.removed},p.cursor,deadline)?;
        vm.validate_native(&self.pool.store)?;
        let files=match vm.files.as_ref(){Some(LiveFiles::Native(f)) if f.live_mounts_enabled()=>f,_=>return Err(STALE)};
        let observation:Value=serde_json::from_slice(&files.observation()?).map_err(|_|Error::Invalid)?;
        if observation["rows"]!=json!(p.desired_rows)||!self.pool.qmp.direct_status(&state,&p.handle)?.eq_ignore_ascii_case("running"){return Err(STALE);}
        Ok(())
    }
    /// A partial multi-VM effect must not leave channels serving different
    /// policies. Revoke every exact native generation, even if another
    /// revoke reports uncertain cleanup. Never retry by regranting a key.
    pub(crate) fn fence_live_common(&mut self,prepared:&[LiveCommonPrepared])->Result<()> {
        let mut failure=false;
        for p in prepared {if let Some(vm)=self.live.get_mut(&p.name){if vm.handle==p.handle&&vm.clean.is_some(){if vm.revoke_native().is_err(){failure=true;}}else{failure=true;}}}
        if failure{Err(STALE)}else{Ok(())}
    }
    pub(crate) fn bind_clean_console(&mut self, gate: LocalGate) -> Result<()> {
        self.verify_owner()?;
        if !self.supervisor.is_local_owner()
            || !self.live.is_empty()
            || self.live_console_owner.is_some()
            || self.clean_console_owner.is_some()
            || !self.pool.qmp.direct_empty()
        {
            return Err(STALE);
        }
        self.clean_console_owner = Some(gate);
        Ok(())
    }

    pub(crate) fn proxy_view(&self, name: &str) -> Value {
        let Some(vm) = self.live.get(name) else {
            return Value::Null;
        };
        let Some(link) = vm.clean.as_ref().and_then(|r| r.proxy.as_ref()) else {
            return Value::Null;
        };
        let mut v = link.view();
        v["generation"] = json!(vm.handle.generation());
        v
    }
    pub(crate) fn revoke_proxy(&mut self, name: &str, generation: u64) -> Result<()> {
        self.verify_owner()?;
        let vm = self.live.get_mut(name).ok_or(STALE)?;
        if vm.handle.generation() != generation {
            return Err(STALE);
        }
        let resource = vm.clean.as_mut().ok_or(STALE)?;
        resource.proxy.as_mut().ok_or(STALE)?.close()?;
        resource.proxy = None;
        Ok(())
    }
    pub(crate) fn clean_lifecycle(
        &mut self,
        name: &str,
        action: VmAction,
        route: Option<Route>,
    ) -> Result<()> {
        self.clean_lifecycle_inner(name,action,route,None)
    }
    pub(in crate::owner) fn clean_proposal_start(&mut self, name:&str, selection:Selection)->Result<()> {
        self.clean_lifecycle_inner(name,VmAction::Start,None,Some(selection))
    }
    pub(in crate::owner) fn clean_proxy_proposal_start(&mut self,name:&str,route:Route,selection:Selection)->Result<()> {
        self.clean_lifecycle_inner(name,VmAction::Start,Some(route),Some(selection))
    }
    fn clean_lifecycle_inner(&mut self,name:&str,action:VmAction,mut route:Option<Route>,
        proposal:Option<Selection>)->Result<()>{
        if proposal.is_some() && (!matches!(action,VmAction::Start)
            || self.live.values().filter(|v|v.clean.as_ref().is_some_and(|r|r.proposal.is_some())).count()>=MAX_BINDINGS) {
            return Err(DENIED);
        }
        if route.is_some() && matches!(action, VmAction::Stop) {
            return Err(STALE);
        }
        self.verify_owner()?;
        if !self.supervisor.is_local_owner() || !valid_vm_name(name) {
            return Err(Error::Invalid);
        }
        self.reap(name)?;
        if self.pool.leases.contains_key(name) {
            return Err(BUSY);
        }
        // A revoked grant must not prevent the owner from stopping the child.
        if matches!(action, VmAction::Stop) {
            return self.stop(name);
        }
        let owner = self.clean_console_owner.clone().ok_or(STALE)?;
        let state = self.state();
        let restarting = matches!(action, VmAction::Restart);
        if restarting {
            let vm = self
                .live
                .get(name)
                .ok_or(Error::Project("VM not running"))?;
            vm.clean.as_ref().ok_or(STALE)?.transport.verify()?;
            if !self.pool.qmp.owner_has_vm(&state, name) {
                return Err(STALE);
            }
        } else if self.live.contains_key(name) || self.pool.qmp.owner_has_vm(&state, name) {
            return Err(STOPPED);
        }
        let store = &self.pool.store;
        let record = self.pool.record(name)?;
        check_record(record)?;
        let plan = LaunchMountPlan::capture(store, record, store.home())?;
        check_grants(store, &plan)?;
        let proposal=proposal.map(|selection|selection.prepare(&plan,store)).transpose()?;
        let local_ssh = match record.clean_forwarded_port() {
            Some(port) => Some(CleanSsh::capture(
                state.clone(),
                name,
                record.dir,
                port,
                record.clean_ssh_signature().ok_or(STALE)?,
            )?),
            None => None,
        };
        let mut transport = CleanTransport::reserve(&state, &self.supervisor)?;
        let socket = transport.console();
        let wants_files = plan.catalog().files_required();
        let live_files=wants_files && self.live_file_relay.as_ref().is_some_and(|version|state.marker_read(name,"mount-service").ok().flatten().as_deref()==Some(version.as_bytes()));
        let mut nonce = [0; 16];
        getrandom::getrandom(&mut nonce).map_err(|_| Error::Invalid)?;
        let terminal = crate::hex(&nonce);
        let spec = CheckedLaunch {
            name,
            expected_revision: plan.record().revision.as_deref(),
            console: &socket,
            memory: record.hardware.memory,
            cpus: record.hardware.cpus,
            network: 1,
            ssh_port: u32::from(record.clean_forwarded_port().unwrap_or(0)),
            fixture_port: 0,
            files: wants_files,
            bridge: false,
        };
        // Before disrupting an active generation, reject missing binary,
        // firmware or invalid disk/seed paths. Repeat at actual spawn.
        if restarting {
            if self.live.get(name).is_none_or(|vm| vm.terminal == terminal) {
                return Err(STALE);
            }
            let target = HostTarget::current().map_err(Error::Project)?;
            crate::qmp_registry::checked_launch_args(
                &state,
                &target,
                &crate::binary(&target)?,
                spec,
                None,
            )?;
            plan.revalidate(store)?;
            self.stop(name)?;
        }
        if self.live.contains_key(name)
            || self.pool.qmp.owner_has_vm(&state, name)
            || self.failed_cleanup.contains(name)
            || !self.pool.stopped(name)?.same(plan.record())
        {
            return Err(STALE);
        }
        plan.revalidate(&self.pool.store)?;
        check_grants(&self.pool.store, &plan)?;
        transport.verify()?;
        let handle = self.pool.qmp.direct_spawn_clean(
            &state,
            &self.supervisor,
            spec,
            &plan,
            route.is_some(),
            proposal.is_some(),
        )?;
        transport.arm();
        let mut vm = LiveVm {
            clean: Some(Resources {
                transport,
                proxy: None,
                serial: None,
                local_ssh,
                ssh_terminal: None,
                paseo_link: None,
                proposal: None,
            }),
            handle,
            kind: LiveKind::Disk,
            console: None,
            input_console: None,
            ssh: None,
            mount_plan: Some(plan),
            boot: BootTracker::default(),
            mount_authority_lost: false,
            files: None,
            dynamic_generation: None,
            dynamic_skill_cursor: None,
            dynamic_attempted: false,
            dynamic_checkout: None,
            bridge: None,
            gateway: None,
            network: None,
            network_probe: None,
            mount_probe: None,
            skill_probe: None,
            probe_sent: false,
            bridge_probe_sent: false,
            skill_probe_sent: false,
            path_probe_sent: false,
            transport: None,
            terminal,
            uncertain: false,
        };
        // From here every failure must go through finish_start: exact reap,
        // join, socket retirement or a sticky cleanup fence. No second spawn.
        let result = (|| -> Result<()> {
            self.pool.qmp.direct_ready(&state, &vm.handle)?;
            let res = vm.clean.as_mut().ok_or(STALE)?;
            let plan = vm.mount_plan.as_ref().ok_or(STALE)?;
            res.transport.verify()?;
            let dir = res.transport.directory();
            let pid = vm.handle.pid();
            if let Some(approved) = route.take() {
                res.proxy = Some(Link::attach(dir, pid, approved)?);
            }
            let session = Arc::new(OwnerFileSession::console(dir, pid)?);
            let gate = ConsoleInputGate::new(
                owner,
                true,
                name.to_owned(),
                vm.terminal.clone(),
                vm.handle.clone(),
                session.clone(),
            )?;
            res.serial = Some(Serial { session, gate });
            if wants_files {
                let rows = plan
                    .catalog()
                    .shares()
                    .map(|s| s.saved().clone())
                    .collect::<Vec<_>>();
                let skill = plan
                    .catalog()
                    .has_skills()
                    .then(|| state.ordinary_skill_spec())
                    .transpose()?;
                let generation = vm.handle.generation();
                let files = if live_files {OwnerFileSession::new_live_plain(generation,dir,self.pool.store.home(),&rows,skill)?}
                    else {OwnerFileSession::new_plain(generation,dir,self.pool.store.home(),&rows,skill)?};
                files.connect(generation, pid)?;
                vm.files = Some(LiveFiles::Native(files));
            }
            if let Some(prepared)=proposal {
                res.proposal=Some(prepared.attach(&res.transport,plan,&self.pool.store,&vm.handle)?);
            }
            self.verify_owner()?;
            res.transport.verify()?;
            check_grants(&self.pool.store, plan)?;
            plan.revalidate_paused(&self.pool.store)?;
            if let Some(ssh) = res.local_ssh.as_ref() {
                ssh.check()?;
            }
            if res.session().is_none_or(ConsoleSession::is_closed)
                || vm.files.as_ref().is_some_and(LiveFiles::finished)
            {
                return Err(STALE);
            }
            // Before the CPU runs, this is QEMU's initial adapter address.
            // Failure to persist optional preview data must not prevent boot.
            let address = self.pool.qmp.direct_guest_mac(&state, &vm.handle)?;
            self.pool.qmp.direct_continue(&state, &vm.handle)?;
            if let Some(address) = address {
                let _ = guest_mac::remember(&state, plan.record(), address, false);
            }
            Ok(())
        })();
        self.finish_start(name, vm, result)
    }

    /// One-way revoke: never reopen the file socket of this generation.
    /// On supervisor loss fence every guest before propagating the error.
    pub(crate) fn clean_tick(&mut self) -> Result<()> {
        if let Err(e) = self.verify_owner() {
            // Fence every proposal first, even if a different native resource
            // reports an uncertain cleanup when subsequently retiring.
            for vm in self.live.values_mut() {
                if let Some(resource)=vm.clean.as_mut(){resource.proposal.take();}
            }
            for vm in self.live.values_mut() {
                vm.revoke_native()?;
            }
            return Err(e);
        }
        let names = self.live.keys().cloned().collect::<Vec<_>>();
        for name in names {
            if self.reap(&name)? {
                continue;
            }
            let vm = self.live.get_mut(&name).ok_or(STALE)?;
            if vm.mount_authority_lost || vm.validate_native(&self.pool.store).is_err() {
                let close_ssh = vm.clean.as_ref().is_some_and(|r| r.local_ssh.is_some());
                if close_ssh {
                    self.stop(&name)?;
                } else {
                    vm.revoke_native()?;
                }
            } else {
                if let Some(ssh) = vm.clean.as_mut().and_then(|r| r.ssh_terminal.as_mut()) {
                    if ssh.transport.reap_if_exited().is_err() {
                        std::process::exit(1);
                    }
                }
                self.tick_proposal(&name)?;
            }
        }
        Ok(())
    }

    pub(crate) fn clean_network_check(&mut self,name:&str)->Result<Value>{
        self.verify_owner()?;
        if self.reap(name)?{return Err(STALE);}
        let state=self.state();
        let vm=self.live.get(name).ok_or(Error::Project("Запустите VM"))?;
        vm.validate_native(&self.pool.store)?;
        if !self.pool.qmp.direct_status(&state,&vm.handle)?.eq_ignore_ascii_case("running"){return Err(STALE);}
        let Some(link)=vm.clean.as_ref().and_then(|resources|resources.proxy.as_ref()) else{
            return Ok(json!({"status":"offline","ip":null}));
        };
        let view=link.view();
        if view["status"]!="listening"{return Ok(json!({"status":"unavailable","ip":null}));}
        let pin=vm.clean.as_ref().and_then(|r|r.local_ssh.as_ref()).ok_or(Error::Project("Для проверки сети включите локальное SSH-управление VM"))?;
        let ip=pin.external_ip(view["guest"].as_str().ok_or(Error::Invalid)?)?;
        vm.validate_native(&self.pool.store)?;
        if !self.pool.qmp.direct_status(&state,&vm.handle)?.eq_ignore_ascii_case("running"){return Err(STALE);}
        Ok(json!({"status":if ip.is_some(){"online"}else{"unavailable"},"ip":ip.map(|i|i.to_string())}))
    }
    /// One explicitly requested diagnostic of the current native generation.
    /// No state edits, provider credentials or caller-selected external targets.
    pub(crate) fn clean_memory_usage(&mut self,name:&str)->Result<(u32,Option<u64>)>{
        self.verify_owner()?;
        self.reap(name)?;
        let memory=self.pool.record(name)?.hardware.memory;
        let Some(vm)=self.live.get(name) else { return Ok((memory,Some(0))); };
        vm.validate_native(&self.pool.store)?;
        let state=self.state();
        let usage=self.pool.qmp.direct_usage(&state,&vm.handle)?;
        self.verify_owner()?;
        Ok((memory,usage.map(|sample|sample.rss_bytes)))
    }
    pub(crate) fn clean_environment_check(&mut self,name:&str)->Result<Value>{
        use crate::owner::environment_report::{full_report,row,no_ssh_rows};
        self.verify_owner()?;
        if self.reap(name)? || self.pool.leases.contains_key(name){return Err(STALE);}
        let state=self.state();
        let vm=self.live.get(name).ok_or(Error::Project("Запустите VM для проверки окружения"))?;
        if vm.mount_authority_lost || vm.uncertain {return Err(DENIED);}
        vm.validate_native(&self.pool.store)?;
        if !self.pool.qmp.direct_status(&state,&vm.handle)?.eq_ignore_ascii_case("running"){return Err(STALE);}
        let resources=vm.clean.as_ref().ok_or(STALE)?;
        let record=self.pool.record(name)?;
        check_record(record)?;
        let proxy=resources.proxy.as_ref();
        let mode=if proxy.is_some(){"proxy"}else{"offline"};
        let proxy_url=proxy.map(|link| link.view()["guest"].as_str().map(str::to_owned).ok_or(Error::Invalid)).transpose()?;
        if proxy_url.as_deref().is_some_and(|v| !matches!(v,"http://127.0.0.1:3128"|"socks5h://127.0.0.1:1080")){
            return Err(Error::Invalid);
        }
        let mut checks=vec![
            row("runtime_isolation","isolation","Режим изоляции Runtime","pass",
                "QEMU: restrict=on, IPv6 выключен, bridge выключен",
                "Проверена конфигурация текущего запуска. Это не доказательство отсутствия всех утечек трафика.","runtime"),
        ];
        let mut ipnet=json!({"score":null,"family":null,"checks":[]});
        let mut ipv6="not_checked";
        match resources.local_ssh.as_ref() {
            None=>{
                checks.extend(no_ssh_rows(proxy.is_some(),"Локальный SSH не настроен."));
            }
            Some(pin)=>match pin.verify_ready()?{
                Readiness::Ready=>{
                    let (measured,source,ipv6_state)=pin.environment_checks(proxy_url.as_deref())?;
                    checks.extend(measured); ipnet=source; ipv6=ipv6_state;
                }
                Readiness::Unavailable=>{
                    checks.extend(no_ssh_rows(proxy.is_some(),"SSH пока не подтверждён."));
                }
                Readiness::HostPinRejected=>return Err(STALE),
            }
        }
        vm.validate_native(&self.pool.store)?;
        if !self.pool.qmp.direct_status(&state,&vm.handle)?.eq_ignore_ascii_case("running"){return Err(STALE);}
        let (status,value,detail)=match proxy.map(|p|p.view()["status"].as_str().unwrap_or("").to_owned()).as_deref(){
            Some("listening")=>("pass","Локальный канал слушает","Статус гостевого канала; доступность внешнего назначения проверяется отдельно."),
            Some("waiting")=>("warn","Канал ещё не готов","Гостевой сервис прокси пока не подтвердил готовность."),
            Some("closed")=>("fail","Канал закрыт","Прямой доступ не включается вместо закрытого канала."),
            Some(_)=>("unknown","Не удалось подтвердить","Неизвестный статус прокси."),
            None=>("na","Без интернета","У текущего запуска нет канала прокси."),
        };
        checks.insert(1,row("proxy_channel","proxy","Канал прокси",status,value,detail,"runtime"));
        full_report(mode,checks,ipnet,ipv6)
    }
    /// Explicit optional lookup for personal technical diagnostics; does not
    /// send arbitrary user-entered IPs or return a score or provider verdict.
    pub(crate) fn clean_ip_intelligence_check(&mut self,name:&str)->Result<Value>{
        self.verify_owner()?;
        if self.reap(name)? || self.pool.leases.contains_key(name){return Err(STALE);}
        let state=self.state();
        let vm=self.live.get(name).ok_or(Error::Project("Запустите VM для проверки IP"))?;
        if vm.mount_authority_lost || vm.uncertain {return Err(DENIED);}
        vm.validate_native(&self.pool.store)?;
        if !self.pool.qmp.direct_status(&state,&vm.handle)?.eq_ignore_ascii_case("running"){return Err(STALE);}
        check_record(self.pool.record(name)?)?;
        let resources=vm.clean.as_ref().ok_or(STALE)?;
        let Some(link)=resources.proxy.as_ref() else{
            return Ok(json!({"version":1,"mode":"offline","checks":[]}));
        };
        let view=link.view();
        if view["status"]!="listening" {return Err(Error::Project("Канал прокси не готов"));}
        let proxy=view["guest"].as_str().filter(|v|matches!(*v,"http://127.0.0.1:3128"|"socks5h://127.0.0.1:1080")).ok_or(Error::Invalid)?;
        let pin=resources.local_ssh.as_ref().ok_or(Error::Project("Локальный SSH не настроен"))?;
        match pin.verify_ready()? {
            Readiness::Ready=>{},
            Readiness::Unavailable=>return Err(Error::Project("SSH пока не готов")),
            Readiness::HostPinRejected=>return Err(STALE),
        }
        let checks=pin.ip_intelligence_check(proxy)?;
        vm.validate_native(&self.pool.store)?;
        if link.view()["status"]!="listening" || !self.pool.qmp.direct_status(&state,&vm.handle)?.eq_ignore_ascii_case("running"){return Err(STALE);}
        if checks.iter().any(|r| r["category"]!="external_ip" || r["source"]!="external") {return Err(Error::Invalid);}
        // Reuse strict row validation, discard the scoring projection entirely.
        let checked=crate::owner::environment_report::report("proxy",checks)?;
        Ok(json!({"version":1,"mode":"proxy","checks":checked["checks"]}))
    }
    pub(crate) fn clean_paseo_scope(&mut self,name:&str,generation:&str)->Result<()> {
        self.verify_owner()?;
        if self.reap(name)?{return Err(STALE);}
        let state=self.state();
        let vm=self.live.get(name).ok_or(Error::Project("Start the VM to stage Paseo"))?;
        if vm.terminal!=generation||vm.mount_authority_lost||vm.uncertain{return Err(STALE);}
        let record=self.pool.record(name)?;
        let plan=vm.mount_plan.as_ref().ok_or(STALE)?;
        // Native Runtime always exposes an empty skills projection. Allow it
        // only if the pinned owner registry has zero enabled skill IDs.
        let skills=state.read("skills/registry.json")?;
        let enabled_skills=lyra_runtime_core::skill_registry_schema::enabled_ids(skills.as_deref())?;
        if !record.shares.is_empty() || plan.catalog().shares().next().is_some() || !enabled_skills.is_empty() || record.hardware.bridge || record.raw_network.as_deref()!=Some(b"\"offline\"") ||
            vm.clean.as_ref().and_then(|r|r.proxy.as_ref()).is_some() {
            return Err(Error::Project("Stage Paseo only on an isolated offline VM without project mounts"));
        }
        vm.validate_native(&self.pool.store)?;
        if !self.pool.qmp.direct_status(&state,&vm.handle)?.eq_ignore_ascii_case("running"){return Err(STALE);}
        let pin=vm.clean.as_ref().and_then(|r|r.local_ssh.as_ref()).ok_or(Error::Project("Enable local SSH management before staging Paseo"))?;
        if pin.verify_ready()?!=Readiness::Ready{return Err(Error::Project("VM local SSH is not ready"));}
        Ok(())
    }
    pub(crate) fn clean_stage_paseo(&mut self,name:&str,generation:&str)->Result<Value>{
        self.clean_paseo_scope(name,generation)?;
        let state=self.state();
        let vm=self.live.get(name).ok_or(STALE)?;
        let pin=vm.clean.as_ref().and_then(|r|r.local_ssh.as_ref()).ok_or(STALE)?;
        pin.stage_paseo(&state)?;
        vm.validate_native(&self.pool.store)?;
        if !self.pool.qmp.direct_status(&state,&vm.handle)?.eq_ignore_ascii_case("running"){return Err(STALE);}
        Ok(json!({"state":"staged","version":"0.22.4","arch":"arm64","daemon_started":false,"provider_configured":false}))
    }
    // Explicit owner action for current ordinary VM generation, with the
    // existing pin. Unlike package staging, may use owner-approved mounted
    // projects; never starts an account or changes mount/network policy.
    pub(crate) fn clean_paseo_link(&mut self,name:&str,generation:&str,action:&str)->Result<Value>{
        self.verify_owner()?;
        if self.reap(name)?{return Err(STALE);}
        let state=self.state();
        let vm=self.live.get_mut(name).ok_or(Error::Project("Start the VM before connecting Paseo"))?;
        if vm.terminal!=generation||vm.uncertain{return Err(STALE);}
        // Revocation only needs the exact generation; it must still work if
        // subsequent pin/network verification fails.
        if action=="stop"{let clean=vm.clean.as_mut().ok_or(STALE)?;clean.paseo_link.take();return Ok(json!({"state":"disconnected"}));}
        if vm.mount_authority_lost{return Err(STALE);}
        let record=self.pool.record(name)?;check_record(record)?;
        vm.validate_native(&self.pool.store)?;
        if !self.pool.qmp.direct_status(&state,&vm.handle)?.eq_ignore_ascii_case("running"){return Err(STALE);}
        let clean=vm.clean.as_mut().ok_or(STALE)?;
        if clean.paseo_link.as_ref().is_some_and(|l|!l.ready()){clean.paseo_link.take();}
        if action=="status"{return Ok(clean.paseo_link.as_ref().map(|l|l.owner_view()).unwrap_or_else(||json!({"state":"disconnected"})));}
        if action!="start"{return Err(Error::Invalid);}
        if clean.proxy.is_some()||clean.proposal.is_some(){return Err(Error::Project("Paseo connection currently requires ordinary offline VM mode"));}
        if clean.paseo_link.is_some(){return Err(Error::Project("Paseo connection already active; check connection status"));}
        let pin=clean.local_ssh.as_ref().ok_or(Error::Project("Enable local SSH management before connecting Paseo"))?;
        if pin.verify_ready()?!=Readiness::Ready{return Err(Error::Project("VM local SSH is not ready"));}
        let link=pin.connect_paseo()?;
        // Return the local endpoint only after a second current-generation check.
        vm.validate_native(&self.pool.store)?;
        if !self.pool.qmp.direct_status(&state,&vm.handle)?.eq_ignore_ascii_case("running"){return Err(STALE);}
        let view=link.owner_view();vm.clean.as_mut().ok_or(STALE)?.paseo_link=Some(link);Ok(view)
    }
    pub(crate) fn clean_apply_environment(&mut self,name:&str,env:&crate::owner::local::vm_preferences::Environment)->Result<()>{
        self.verify_owner()?;env.validate()?;
        if self.reap(name)?{return Err(STALE);}
        let state=self.state();
        let vm=self.live.get(name).ok_or(Error::Project("Запустите VM для изменения настроек Ubuntu"))?;
        vm.validate_native(&self.pool.store)?;
        if !self.pool.qmp.direct_status(&state,&vm.handle)?.eq_ignore_ascii_case("running"){return Err(STALE);}
        let pin=vm.clean.as_ref().and_then(|r|r.local_ssh.as_ref()).ok_or(Error::Project("Для изменения окружения включите локальное SSH-управление VM"))?;
        pin.apply_environment(&env.region,&env.language,&env.timezone)?;
        vm.validate_native(&self.pool.store)?;
        if !self.pool.qmp.direct_status(&state,&vm.handle)?.eq_ignore_ascii_case("running"){return Err(STALE);}
        Ok(())
    }
    pub(crate) fn clean_ssh_status(&self, name: &str) -> Result<Value> {
        let record = self.pool.record(name)?;
        check_record(record)?;
        if !record.hardware.ssh {
            return Ok(Value::Null);
        }
        Ok(json!({"state":if self.live.contains_key(name) {"pending"} else {"stopped"}}))
    }

    pub(crate) fn clean_ssh_info(&mut self, name: &str) -> Result<Value> {
        self.verify_owner()?;
        if !self.pool.record(name)?.hardware.ssh {
            return Ok(json!({"local_ssh":Value::Null}));
        }
        if self.reap(name)? || !self.live.contains_key(name) {
            return Ok(json!({"local_ssh":self.clean_ssh_status(name)?}));
        }
        let state = self.state();
        let view = (|| -> Result<Value> {
            let vm = self.live.get(name).ok_or(STALE)?;
            if vm.mount_authority_lost {
                return Err(STALE);
            }
            vm.validate_native(&self.pool.store)?;
            let Some(pin) = vm.clean.as_ref().and_then(|r| r.local_ssh.as_ref()) else {
                return Ok(Value::Null);
            };
            if !self
                .pool
                .qmp
                .direct_status(&state, &vm.handle)?
                .eq_ignore_ascii_case("running")
            {
                return Err(STALE);
            }
            let probe = pin.verify_ready()?;
            vm.validate_native(&self.pool.store)?;
            if !self
                .pool
                .qmp
                .direct_status(&state, &vm.handle)?
                .eq_ignore_ascii_case("running")
            {
                return Err(STALE);
            }
            match probe {
                Readiness::Ready => {
                    let (config_path, alias) = pin.owner_profile()?;
                    if alias != name
                        || !self
                            .pool
                            .qmp
                            .direct_status(&state, &vm.handle)?
                            .eq_ignore_ascii_case("running")
                    {
                        return Err(STALE);
                    }
                    Ok(
                        json!({"state":"ready","host":"127.0.0.1","port":pin.port(),"user":"ubuntu","fingerprint":pin.fingerprint(),"config_path":config_path,"alias":alias}),
                    )
                }
                Readiness::Unavailable => Ok(json!({"state":"pending"})),
                Readiness::HostPinRejected => Err(STALE),
            }
        })();
        match view {
            Ok(v) => Ok(json!({"local_ssh":v})),
            Err(e) => {
                self.stop(name)?;
                Err(e)
            }
        }
    }

    pub(crate) fn clean_ssh_terminal_open(&mut self, name: &str) -> Result<String> {
        self.verify_owner()?;
        if self.reap(name)? || self.pool.leases.contains_key(name) {
            return Err(STALE);
        }
        let state = self.state();
        let owner = self.clean_console_owner.clone().ok_or(STALE)?;
        let vm = self.live.get_mut(name).ok_or(STALE)?;
        if vm.mount_authority_lost || vm.uncertain {
            return Err(DENIED);
        }
        vm.validate_native(&self.pool.store)?;
        if !self.pool.qmp.direct_status(&state, &vm.handle)?.eq_ignore_ascii_case("running") {
            return Err(STALE);
        }
        let pin = vm.clean.as_ref().and_then(|res| res.local_ssh.as_ref()).ok_or(Error::Project("Локальный SSH не включён"))?;
        match pin.verify_ready()? {
            Readiness::Ready => {},
            Readiness::Unavailable => return Err(Error::Project("SSH ещё не готов. Дождитесь загрузки VM.")),
            Readiness::HostPinRejected => return Err(STALE),
        }
        pin.shorten_default_hostname(name)?;
        let ticket = crate::toolchain_registry::nonce()?;
        let transport = pin.open_terminal()?;
        if !self.pool.qmp.direct_status(&state, &vm.handle)?.eq_ignore_ascii_case("running") {
            return Err(STALE);
        }
        vm.validate_native(&self.pool.store)?;
        let gate = ConsoleInputGate::new(owner, true, name.to_owned(), ticket.clone(),
            vm.handle.clone(), transport.session().clone())?;
        let res = vm.clean.as_mut().ok_or(STALE)?;
        // Only one SSH terminal per VM; replacing retires the exact stale child/ticket.
        res.ssh_terminal = Some(SshTerminal { ticket: ticket.clone(), gate, transport });
        Ok(ticket)
    }
    pub(crate) fn clean_ssh_terminal_close(&mut self, name: &str, ticket: &str) -> Result<()> {
        self.verify_owner()?;
        if self.reap(name)? { return Err(STALE); }
        let vm = self.live.get_mut(name).ok_or(STALE)?;
        let res = vm.clean.as_mut().ok_or(STALE)?;
        if res.ssh_terminal.as_ref().is_none_or(|s| s.ticket != ticket) {
            return Err(STALE);
        }
        res.ssh_terminal.take();
        Ok(())
    }
    pub(crate) fn clean_terminal_snapshot(&mut self, name: &str, ticket: &str, cursor: u64) -> Result<Snapshot> {
        self.verify_owner()?;
        if self.reap(name)? { return Err(STALE); }
        let vm = self.live.get(name).ok_or(STALE)?;
        if ticket == vm.terminal {
            return self.console_snapshot(name, ticket, cursor);
        }
        vm.validate_native(&self.pool.store)?;
        if vm.mount_authority_lost || vm.uncertain ||
            !self.pool.qmp.direct_status(&self.pool.store.state, &vm.handle)?.eq_ignore_ascii_case("running")
        {
            return Err(STALE);
        }
        let ssh = vm.clean.as_ref().and_then(|r| r.ssh_terminal.as_ref())
            .filter(|s| s.ticket == ticket).ok_or(STALE)?;
        Ok(ssh.transport.session().snapshot(cursor)?)
    }

    pub(crate) fn prepare_clean_input(
        &mut self,
        request: InputRequest,
        permit: &OwnerPermit,
    ) -> Result<InputTicket<DirectHandle>> {
        let name = request.vm_name().to_owned();
        self.verify_owner()?;
        self.reap(&name)?;
        let vm = self.live.get_mut(&name).ok_or(STALE)?;
        if vm.mount_authority_lost || vm.validate_native(&self.pool.store).is_err() {
            vm.revoke_native()?;
            return Err(DENIED);
        }
        if !self
            .pool
            .qmp
            .direct_status(&self.pool.store.state, &vm.handle)?
            .eq_ignore_ascii_case("running")
        {
            return Err(STALE);
        }
        let resources = vm.clean.as_ref().ok_or(STALE)?;
        if let Some(ssh) = resources.ssh_terminal.as_ref().filter(|s| s.ticket == request.terminal()) {
            return ssh.gate.prepare(request, permit, CurrentConsole {
                name: &name, terminal: &ssh.ticket, generation: &vm.handle,
                session: ssh.transport.session(), busy: self.pool.leases.contains_key(&name),
            });
        }
        let serial = resources.serial.as_ref().ok_or(STALE)?;
        serial.gate.prepare(
            request,
            permit,
            CurrentConsole {
                name: &name,
                terminal: &vm.terminal,
                generation: &vm.handle,
                session: &serial.session,
                busy: self.pool.leases.contains_key(&name),
            },
        )
    }
}
impl LiveVm {
    fn validate_native(&self, store: &VmStore) -> Result<()> {
        let plan = self.mount_plan.as_ref().ok_or(STALE)?;
        let resource = self.clean.as_ref().ok_or(STALE)?;
        resource.transport.verify()?;
        if let Some(ssh) = resource.local_ssh.as_ref() {
            ssh.check()?;
        }
        if resource.local_ssh.is_some() || resource.proxy.is_some() {
            let record = plan.record();
            if store
                .state
                .read(&format!("vms/{}/hardware.json", record.name))?
                != record.raw_hardware
                || store
                    .state
                    .read(&format!("vms/{}/network.json", record.name))?
                    != record.raw_network
            {
                return Err(STALE);
            }
        }
        plan.verify_attached(store)?;
        check_grants(store, plan)
    }
    pub(super) fn revoke_native(&mut self) -> Result<()> {
        self.mount_authority_lost = true;
        self.clean.as_mut().ok_or(STALE)?.retire_console();
        if let Some(files) = self.files.as_mut() {
            files.close()?;
        }
        Ok(())
    }
}

impl LivePool {
    /// Fresh host-only witness for one explicitly selected shared base
    /// project on a running clean generation. This does not bind or expose
    /// a transport. The future owner route must supply its authenticated
    /// exact VM generation and project selection, never guest bytes.
    #[allow(dead_code)]
    pub(in crate::owner) fn vm_proposal_attachment(
        &mut self,
        name: &str,
        generation: u64,
        project_key: &str,
    ) -> Result<crate::owner::vm_shell_proposal::Attached> {
        use crate::owner::vm_shell_proposal::Attached;
        self.verify_owner()?;
        if !self.supervisor.is_local_owner() || self.reap(name)? {
            return Err(STALE);
        }
        let vm = self.live.get(name).ok_or(STALE)?;
        if vm.clean.is_none() || vm.uncertain || vm.mount_authority_lost
            || vm.handle.generation() != generation
        { return Err(STALE); }
        vm.validate_native(&self.pool.store)?;
        // Use the ordinary live status/boot observation, not guest-provided
        // routing labels. ACK proves the expected mount was reported; it
        // does NOT authenticate any workload inside the VM.
        let (status, boot, console_open, _) = self.management_status(name)?;
        let vm = self.live.get(name).ok_or(STALE)?;
        if vm.handle.generation() != generation
            || !current_raw_ack(&status, &boot, &project_key.as_bytes().try_into().map_err(|_|Error::Invalid)?,
                vm.mount_authority_lost, console_open, vm.files.as_ref().is_some_and(|f| !f.finished()))
        { return Err(STALE); }
        let plan = vm.mount_plan.as_ref().ok_or(STALE)?;
        let record = plan.record();
        let mut shares=record.shares.iter().filter(|s|s.key==project_key);
        let share=shares.next().ok_or(DENIED)?;
        if shares.next().is_some() {return Err(DENIED);}
        let index=Index::load(&self.pool.store.state,self.pool.store.home())?;
        let mut roots=index.projects.iter().filter(|p| p.key==project_key && p.shared);
        let project=roots.next().ok_or(DENIED)?;
        if roots.next().is_some() {return Err(DENIED);}
        let witness=Attached::capture(name,generation,vm.handle.pid(),record.dir,
            record.revision.as_deref().ok_or(STALE)?,project,share)?;
        vm.validate_native(&self.pool.store)?;
        // Reconfirm the registry still owns the unreaped exact child, not
        // a recycled PID. The owner guard remains held through enqueue.
        if self.pool.qmp.direct_poll(&self.pool.store.state,&vm.handle)?.is_some() {
            return Err(STALE);
        }
        self.verify_owner()?;
        Ok(witness)
    }

    /// The separate future proposal chardev must already be opened by the
    /// pinned CleanTransport adapter. Check the actual QEMU peer before
    /// and after the authoritative mount/generation observation.
    #[allow(dead_code)]
    pub(in crate::owner) fn vm_proposal_peer_attachment(
        &mut self, name:&str, generation:u64, project_key:&str, socket:&UnixStream,
    ) -> Result<crate::owner::vm_shell_proposal::Attached> {
        self.verify_owner()?;
        let handle=self.live.get(name).filter(|vm|vm.handle.generation()==generation)
            .ok_or(STALE)?.handle.clone();
        crate::qmp_registry::ordinary_console::peer(socket,handle.pid())?;
        let witness=self.vm_proposal_attachment(name,generation,project_key)?;
        crate::qmp_registry::ordinary_console::peer(socket,handle.pid())?;
        Ok(witness)
    }
}


impl LivePool{
    fn tick_proposal(&mut self,name:&str)->Result<()> {
        let binding=self.live.get_mut(name).and_then(|v|v.clean.as_mut()).and_then(|r|r.proposal.take());
        let Some(mut binding)=binding else{return Ok(());};
        let generation=binding.generation();
        let project=binding.project().to_owned();
        if binding.poll(|socket|self.vm_proposal_peer_attachment(name,generation,&project,socket)).is_err(){
            // Guest-side malformed/timeout/lost-peer failure affects only
            // this proposal scope, not the VM console/files or supervisor.
            return Ok(());
        }
        let vm=self.live.get_mut(name).filter(|v|v.handle.generation()==generation && !v.mount_authority_lost)
            .ok_or(STALE)?;
        vm.clean.as_mut().ok_or(STALE)?.proposal=Some(binding);
        Ok(())
    }
    fn proposal_binding(&mut self,name:&str,generation:u64)->Result<&mut Binding>{
        self.verify_owner()?;
        self.live.get_mut(name).filter(|v|v.handle.generation()==generation && !v.mount_authority_lost)
            .and_then(|v|v.clean.as_mut()).and_then(|r|r.proposal.as_mut()).ok_or(STALE)
    }
    pub(in crate::owner) fn vm_proposal_view(&mut self,name:&str,generation:u64)->Result<Value>{
        let project=self.proposal_binding(name,generation)?.project().to_owned();
        let current=self.vm_proposal_attachment(name,generation,&project)?;
        self.proposal_binding(name,generation)?.view(&current)
    }
    /// Exact path aliases from the active generation's acknowledged mounts.
    /// Stopped previews use only the verified saved plan.
    pub(in crate::owner) fn filter_mount_paths(&mut self,name:&str,generation:Option<u64>)->Result<Vec<crate::owner::lyra_filter::MountPath>>{
        use crate::owner::lyra_filter::MountPath;
        self.verify_owner()?;
        let (status,boot,console_open,_)=self.management_status(name)?;
        if let Some(vm)=self.live.get(name) {
            if generation.is_some_and(|g|g!=vm.handle.generation()) || vm.clean.is_none() || vm.uncertain || vm.mount_authority_lost {
                return Err(STALE);
            }
            vm.validate_native(&self.pool.store)?;
            let plan=vm.mount_plan.as_ref().ok_or(STALE)?;
            let alive=vm.files.as_ref().is_some_and(|f|!f.finished());
            let mut mappings=Vec::new();
            for share in &plan.record().shares {
                if current_raw_ack(&status,&boot,&share.key.as_bytes().try_into().map_err(|_|Error::Invalid)?,vm.mount_authority_lost,console_open,alive) {
                    if let Some(m)=MountPath::from_share(share){mappings.push(m);}
                }
            }
            self.verify_owner()?;
            Ok(mappings)
        }else if generation.is_none() && status==OwnerVmStatus::Stopped {
            let record=self.pool.record(name)?;
            if record.shares.is_empty(){return Ok(vec![]);}
            let plan=LaunchMountPlan::capture(&self.pool.store,record,self.pool.store.home())?;
            check_grants(&self.pool.store,&plan)?;
            Ok(plan.record().shares.iter().filter_map(MountPath::from_share).collect())
        }else{Err(STALE)}
    }
    pub(in crate::owner) fn probe_privacy_mac(&mut self, name: &str) -> Result<Value> {
        self.verify_owner()?;
        if self.live.contains_key(name) || self.failed_cleanup.contains(name) {
            return Err(STOPPED);
        }
        let record = self.pool.admitted(name)?;
        let state = self.state();
        if let Some((address, _)) = guest_mac::cached(&state, &record) {
            return Ok(json!({"mac":address}));
        }
        let address = self.pool.qmp.probe_stopped_mac(&state, &self.supervisor, name)?;
        self.verify_owner()?;
        if !self.pool.admitted(name)?.same(&record) { return Err(STALE); }
        guest_mac::remember(&state, &record, address.clone(), true)?;
        Ok(json!({"mac":address}))
    }

    pub(in crate::owner) fn privacy_context(
        &mut self,
        name: &str,
        generation: Option<u64>,
        settings: &crate::owner::local::vm_preferences::Preferences,
        policy: Option<&crate::owner::lyra_filter::PrivacyPolicy>,
    ) -> Result<crate::owner::lyra_filter::PrivacyContext> {
        let mounts = self.filter_mount_paths(name, generation)?;
        let mut mac_status = None;
        let guest_mac = if !policy.is_some_and(|p| p.needs_guest_mac()) {
            None
        } else if let Some(vm) = self.live.get(name) {
            let state = self.state();
            mac_status = Some("live");
            self.pool.qmp.direct_guest_mac(&state, &vm.handle)?
        } else {
            let cached = guest_mac::cached(&self.state(), self.pool.record(name)?);
            mac_status = Some(match &cached {
                Some((_, true)) => "estimated",
                Some((_, false)) => "observed",
                None => "missing",
            });
            cached.map(|(address, _)| address)
        };
        let record = self.pool.record(name)?;
        // A live VM may have a one-boot proxy, a pending route change, or a
        // revoked link. Never report a future route for the current boot.
        let proxy_ip = match self.live.get(name) {
            Some(vm) => vm.clean.as_ref().and_then(|r| r.proxy.as_ref()).and_then(Link::active_address),
            None => settings.route(record)?.map(|route| route.address()),
        };
        Ok(crate::owner::lyra_filter::PrivacyContext {
            vm_name: Some(record.name.clone()),
            guest_mac,
            mac_status,
            proxy_ip,
            mounts,
        })
    }
    pub(in crate::owner) fn vm_proposal_report(&mut self,name:&str,generation:u64,project:&str,id:&str,outcome:&str,owner_text:Option<&str>)->Result<Value>{
        if self.proposal_binding(name,generation)?.project()!=project{return Err(STALE);}
        let current=self.vm_proposal_attachment(name,generation,project)?;
        let safe_text=if let Some(text)=owner_text{
            if !crate::owner::vm_shell_proposal::valid_owner_text(text){return Err(DENIED);}
            let settings=crate::owner::local::vm_preferences::Preferences::load(&self.pool.store.state)?;
            let context = self.privacy_context(name, Some(generation), &settings, settings.global_filter())?;
            let record = self.pool.record(name)?;
            Some(settings.filter_text(record,text,self.pool.store.home(),&crate::owner::lyra_filter::local_hostname(),&context))
        }else{None};
        self.proposal_binding(name,generation)?.report(&current,id,outcome,safe_text.as_deref())?;
        Ok(json!({"status":"owner-result-ready","execution_supported":false}))
    }
    pub(in crate::owner) fn vm_proposal_dismiss(&mut self,name:&str,generation:u64,id:&str)->Result<Value>{
        let project=self.proposal_binding(name,generation)?.project().to_owned();
        let current=self.vm_proposal_attachment(name,generation,&project)?;
        self.proposal_binding(name,generation)?.dismiss(&current,id)?;
        Ok(json!({"status":"dismissed-not-executed","execution_supported":false}))
    }
    pub(in crate::owner) fn vm_proposal_revoke(&mut self,name:&str,generation:u64)->Result<Value>{
        self.verify_owner()?;
        let vm=self.live.get_mut(name).filter(|v|v.handle.generation()==generation).ok_or(STALE)?;
        vm.clean.as_mut().ok_or(STALE)?.proposal.take().ok_or(STALE)?;
        Ok(json!({"status":"revoked","execution_supported":false}))
    }
    pub(in crate::owner) fn vm_proposal_presence(&self,name:&str)->Value{
        let Some(binding)=self.live.get(name).and_then(|v|v.clean.as_ref()).and_then(|r|r.proposal.as_ref()) else{return Value::Null;};
        json!({"status":"bound-not-executable","source":"unverified-vm-workload",
            "generation":binding.generation(),"project":binding.project(),"execution_supported":false})
    }
}
