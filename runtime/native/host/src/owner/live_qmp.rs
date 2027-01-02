// Included in the existing qmp_registry.rs after shared-file handoff. Direct
// native owner control borrows the same Registry and Owned state machine; no
// second QMP registry, process lookup, arbitrary executable or QMP command.
#[cfg(unix)]
pub(crate) struct DirectSupervisor {
    root: PathBuf,
    lock: std::fs::File,
    launcher_pid: i32,
    local: Option<crate::owner::local_scope::LocalScope>,
}
#[cfg(unix)]
impl DirectSupervisor {
    pub(crate) fn is_local_owner(&self) -> bool {
        self.local.is_some()
    }
    pub(crate) fn from_fixture(state: &StateRoot, lock: std::fs::File) -> Result<Self> {
        Self::from_scope(state, lock, None)
    }
    pub(crate) fn from_clean(
        state: &StateRoot,
        lock: std::fs::File,
        scope: crate::owner::local_scope::LocalScope,
    ) -> Result<Self> {
        Self::from_scope(state, lock, Some(scope))
    }
    fn from_scope(
        state: &StateRoot,
        lock: std::fs::File,
        local: Option<crate::owner::local_scope::LocalScope>,
    ) -> Result<Self> {
        let launcher_pid = std::env::var("LYRA_RUNTIME_SUPERVISOR_PID")
            .ok()
            .and_then(|v| v.parse().ok())
            .ok_or(Error::Invalid)?;
        let result = Self {
            root: state.path().to_owned(),
            lock,
            launcher_pid,
            local,
        };
        result.verify(state)?;
        Ok(result)
    }
    pub(crate) fn verify(&self, state: &StateRoot) -> Result<()> {
        use std::{os::fd::AsRawFd, os::unix::fs::MetadataExt};
        let error = || Error::Project("QEMU requires its isolated supervised owner");
        state.verify()?;
        let root = state.path();
        if root != self.root {
            return Err(error());
        }
        if let Some(scope) = &self.local {
            scope.verify(root)?;
        } else {
            let fixture = root.parent().ok_or_else(error)?;
            if root.file_name().and_then(|v| v.to_str()) != Some("state")
                || fixture.parent() != Some(std::env::temp_dir().canonicalize()?.as_path())
                || !fixture
                    .file_name()
                    .and_then(|v| v.to_str())
                    .is_some_and(|s| s.starts_with("lyra-native-owner-fixture-"))
                || std::env::var_os("LYRA_NATIVE_OWNER_FIXTURE_ROOT")
                    .as_deref()
                    .map(Path::new)
                    != Some(fixture)
            {
                return Err(error());
            }
        }
        let saved = std::fs::symlink_metadata(root.join(".runtime-supervisor.lock"))?;
        let fd = self.lock.metadata()?;
        if self.launcher_pid <= 1
            || unsafe { libc::getppid() } != self.launcher_pid
            || unsafe { libc::getpgrp() } != unsafe { libc::getpid() }
            || unsafe { libc::getsid(0) } != unsafe { libc::getpid() }
            || !saved.is_file()
            || saved.mode() & 0o077 != 0
            || saved.nlink() != 1
            || saved.uid() != unsafe { libc::geteuid() }
            || (saved.dev(), saved.ino()) != (fd.dev(), fd.ino())
            || unsafe { libc::flock(self.lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0
        {
            return Err(error());
        }
        Ok(())
    }
}

/// The verified launch-argument contract is shared at integration with the
/// inherited worker's existing `qmp-spawn` branch. Only owner-derived values
/// enter this structure; binary/firmware and disk files are pinned below.
#[derive(Clone, Copy)]
pub(crate) struct CheckedLaunch<'a> {
    pub name: &'a str,
    pub expected_revision: Option<&'a str>,
    pub console: &'a Path,
    pub memory: u32,
    pub cpus: u32,
    pub network: u32,
    pub ssh_port: u32,
    pub fixture_port: u32,
    pub files: bool,
    pub bridge: bool,
}
pub(crate) fn checked_launch_args(
    state: &StateRoot,
    target: &HostTarget,
    binary: &Path,
    spec: CheckedLaunch<'_>,
    requested_firmware: Option<&Path>,
) -> Result<Vec<String>> {
    if !valid_vm_name(spec.name) {
        return Err(Error::Invalid);
    }
    state.vm_check(spec.name)?;
    if state.mount_check(spec.name, false)?.as_deref() != spec.expected_revision {
        return Err(Error::Project("Mount revision changed"));
    }
    let dir = state.path().join("vms").join(spec.name);
    let disk = dir.join("overlay.qcow2");
    let seed = dir.join("seed.iso");
    safe_file(&disk)?;
    safe_file(&dir.join("base.qcow2"))?;
    safe_file(&seed)?;
    let firmware = self::firmware(target, binary)?;
    if !firmware.is_file() || requested_firmware.is_some_and(|p| p != firmware) {
        return Err(Error::Invalid);
    }
    let console = check_console(spec.console)?;
    if spec.ssh_port > 65535
        || spec.ssh_port != 0 && state.ssh_load(spec.name)? != Some(spec.ssh_port as u16)
    {
        return Err(Error::Invalid);
    }
    target
        .launch_args(HostVmPlan {
            binary: binary.to_str().ok_or(Error::Invalid)?,
            disk: disk.to_str().ok_or(Error::Invalid)?,
            seed: seed.to_str().ok_or(Error::Invalid)?,
            firmware: firmware.to_str().ok_or(Error::Invalid)?,
            console: console.to_str().ok_or(Error::Invalid)?,
            memory: spec.memory,
            cpus: spec.cpus,
            network: spec.network,
            ssh_port: spec.ssh_port,
            fixture_port: spec.fixture_port,
            files: spec.files,
            bridge: spec.bridge,
        })
        .map_err(|_| Error::Invalid)
}

#[cfg(unix)]
pub(crate) const PROPOSAL_SOCKET_LEAF: &str = "shell-proposal.sock";

// Host-only fixed typed port shape. Never inferred from guest/tool data.
#[cfg(unix)]
fn append_proposal_port(args:&mut Vec<String>, console:&Path)->Result<()>{
    let dir=console.parent().ok_or(Error::Invalid)?;
    let path=dir.join(PROPOSAL_SOCKET_LEAF);
    let path=path.to_str().ok_or(Error::Invalid)?;
    if path.contains(',') || !path.starts_with('/') {return Err(Error::Invalid);}
    args.extend(["-chardev".into(),format!("socket,id=lyrashellproposal,path={path},server=on,wait=off"),
        "-device".into(),"virtserialport,bus=lyra.0,chardev=lyrashellproposal,name=org.lyra.shell-proposal".into()]);
    Ok(())
}

#[cfg(all(test,unix))]
#[test]
fn vm_proposal_fixed_port_shape(){
    let mut args=vec!["qemu".into(),"-device".into(),"virtio-serial-pci,id=lyra".into()];
    assert!(args.iter().all(|a:&String|!a.contains("shell-proposal")));
    append_proposal_port(&mut args,Path::new("/tmp/lyra-qc-test/serial.sock")).unwrap();
    assert_eq!(&args[3..],["-chardev","socket,id=lyrashellproposal,path=/tmp/lyra-qc-test/shell-proposal.sock,server=on,wait=off",
        "-device","virtserialport,bus=lyra.0,chardev=lyrashellproposal,name=org.lyra.shell-proposal"]);
    let mut invalid=Vec::new();
    assert!(append_proposal_port(&mut invalid,Path::new("/tmp/lyra,qc/serial.sock")).is_err());
    assert!(invalid.is_empty());
}
#[cfg(unix)]
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct DirectHandle {
    name: String,
    handle: u64,
    pid: u32,
}
#[cfg(unix)]
impl DirectHandle {
    #[allow(dead_code)] // internal direct-owner fixture and future resource bindings
    pub(crate) fn pid(&self) -> u32 {
        self.pid
    }
    pub(crate) fn generation(&self) -> u64 {
        self.handle
    }
}
#[cfg(unix)]
const DIRECT_OWNER: u64 = 1;
#[cfg(unix)]
impl Registry {
    pub(crate) fn direct_empty(&self) -> bool {
        self.children.is_empty()
    }
    /// Both direct entrypoints are scoped to a verified disposable Native
    /// owner. Old inherited worker spawn still uses its own guard and shares
    /// the exact same launch plan and Owned child registry.
    pub(crate) fn direct_spawn(
        &mut self,
        state: &StateRoot,
        guard: &DirectSupervisor,
        spec: CheckedLaunch<'_>,
        raw_files: Option<&crate::owner::vm_pool::PreparedFiles>,
        fixture_resources: Option<(
            &crate::owner::live_bridge::FixtureBridgeScope,
            &crate::transparent_gateway::DirectGatewayResource,
        )>,
    ) -> Result<DirectHandle> {
        guard.verify(state)?;
        if guard.is_local_owner() {
            return Err(Error::Invalid);
        }
        // First fixture slice permits only a VM whose actual additional
        // devices are absent. Do not silently drop any configured transport.
        let resource_devices = fixture_resources.is_some();
        if spec.network != if resource_devices { 3 } else { 1 }
            || spec.ssh_port != 0
            || spec.fixture_port != 0
            || spec.files != raw_files.is_some()
            || spec.bridge != resource_devices
            || resource_devices && raw_files.is_none()
        {
            return Err(Error::Project(
                "Live attachment not available in native fixture",
            ));
        }
        if let Some(files) = raw_files {
            files.matches_launch(state, spec.name, spec.expected_revision, resource_devices)?;
        }
        if let Some((bridge, gateway)) = fixture_resources {
            bridge.matches_launch(state, spec.name, spec.expected_revision)?;
            if !gateway.ready()? || gateway.enabled()? {
                return Err(Error::Project("Fixture gateway must remain disabled"));
            }
        }
        let target = HostTarget::current().map_err(Error::Project)?;
        let binary = crate::binary(&target)?;
        let name = spec.name.to_owned();
        let args = checked_launch_args(state, &target, &binary, spec, None)?;
        self.direct_insert(state, &name, args)
    }
    /// One clean, explicitly offline owner. Ordinary project files are
    /// admitted by the same typed LaunchMountPlan, never a fixture server.
    pub(crate) fn direct_spawn_clean(
        &mut self,
        state: &StateRoot,
        guard: &DirectSupervisor,
        spec: CheckedLaunch<'_>,
        plan: &crate::owner::mount_plan::LaunchMountPlan,
        proxy: bool,
        proposal: bool,
    ) -> Result<DirectHandle> {
        guard.verify(state)?;
        let record = plan.record();
        if !guard.is_local_owner()
            || spec.name != record.name
            || state.owner_vm_identity(spec.name)? != record.dir
            || spec.expected_revision != record.revision.as_deref()
            || spec.memory != record.hardware.memory
            || spec.cpus != record.hardware.cpus
            || spec.network != 1
            || spec.ssh_port != u32::from(record.clean_forwarded_port().unwrap_or(0))
            || !record.clean_ssh_valid()
            || state.ssh_load(spec.name)? != record.ssh_port
            || state.owner_vm_ssh_signature(spec.name)? != record.clean_ssh_signature()
            || spec.fixture_port != 0
            || spec.bridge
            || spec.files != plan.catalog().files_required()
        {
            return Err(Error::Invalid);
        }
        let target = HostTarget::current().map_err(Error::Project)?;
        let binary = crate::binary(&target)?;
        let name = spec.name.to_owned();
        let mut args = checked_launch_args(state, &target, &binary, spec, None)?;
        if proxy {
            // Fixed private virtio ports only. No user networking, host
            // command, arbitrary chardev string or additional network card.
            let dir = spec.console.parent().ok_or(Error::Invalid)?;
            if !spec.files {
                args.extend(["-device".into(),"virtio-serial-pci,id=lyra".into()]);
            }
            for i in 0..2 {
                let path=dir.join(format!("proxy{i}.sock"));
                let path=path.to_str().ok_or(Error::Invalid)?;
                if path.contains(',') {return Err(Error::Invalid)}
                args.extend(["-chardev".into(),format!("socket,id=lyraproxy{i},path={path},server=on,wait=off"),
                    "-device".into(),format!("virtserialport,bus=lyra.0,chardev=lyraproxy{i},name=org.lyra.proxy{i}")]);
            }
        }
        if proposal {
            // Fixed new port, separate from the legacy host execution bridge.
            if !spec.files { return Err(Error::Invalid); }
            append_proposal_port(&mut args,spec.console)?;
        }
        self.direct_insert(state, &name, args)
    }

    pub(crate) fn probe_stopped_mac(
        &mut self,
        state: &StateRoot,
        guard: &DirectSupervisor,
        name: &str,
    ) -> Result<String> {
        guard.verify(state)?;
        if !guard.is_local_owner() || !valid_vm_name(name) || self.owner_has_vm(state, name) {
            return Err(Error::Invalid);
        }
        let target = HostTarget::current().map_err(Error::Project)?;
        let binary = crate::binary(&target)?;
        let args = target.nic_probe_args(binary.to_str().ok_or(Error::Invalid)?)
            .map_err(|_| Error::Invalid)?;
        let handle = self.direct_insert(state, name, args)?;
        // Never issue "cont". Reap this exact child before returning any result.
        let result = self.direct_ready(state, &handle)
            .and_then(|_| self.direct_guest_mac(state, &handle));
        self.direct_abort(state, &handle)?;
        guard.verify(state)?;
        result?.ok_or(Error::Project("QEMU не сообщил MAC-адрес адаптера"))
    }

    #[allow(dead_code)] // isolated diskless fixture; not exposed through HTTP
    pub(crate) fn direct_smoke(
        &mut self,
        state: &StateRoot,
        guard: &DirectSupervisor,
        name: &str,
    ) -> Result<DirectHandle> {
        guard.verify(state)?;
        if guard.is_local_owner() {
            return Err(Error::Invalid);
        }
        if !valid_vm_name(name) {
            return Err(Error::Invalid);
        }
        let target = HostTarget::current().map_err(Error::Project)?;
        let binary = crate::binary(&target)?;
        let args = target
            .smoke_args(binary.to_str().ok_or(Error::Invalid)?)
            .map_err(|_| Error::Invalid)?;
        self.direct_insert(state, name, args)
    }
    fn direct_insert(
        &mut self,
        state: &StateRoot,
        name: &str,
        args: Vec<String>,
    ) -> Result<DirectHandle> {
        let key = (state.path().to_owned(), name.to_owned());
        if self.children.len() >= 128 || self.children.contains_key(&key) {
            return Err(Error::Project("VM already running"));
        }
        self.next = self.next.checked_add(1).ok_or(Error::Invalid)?;
        let handle = self.next;
        let owned = Owned::start(args, DIRECT_OWNER, handle)?;
        let pid = owned.child.pid();
        self.children.insert(key, owned);
        Ok(DirectHandle {
            name: name.into(),
            handle,
            pid,
        })
    }
    fn direct_owned(&mut self, state: &StateRoot, handle: &DirectHandle) -> Result<&mut Owned> {
        let owned = self
            .children
            .get_mut(&(state.path().to_owned(), handle.name.clone()))
            .ok_or(Error::Project("Unknown QEMU child"))?;
        if owned.owner != DIRECT_OWNER
            || owned.handle != handle.handle
            || owned.child.pid() != handle.pid
        {
            return Err(Error::Project("Unknown QEMU child"));
        }
        Ok(owned)
    }
    fn direct_call(
        &mut self,
        state: &StateRoot,
        handle: &DirectHandle,
        request: DirectRequest,
    ) -> Result<Vec<u8>> {
        let owned = self.direct_owned(state, handle)?;
        let (op, header) = match request {
            DirectRequest::Ready => ("qmp-ready", json!({})),
            DirectRequest::Continue => ("qmp-request", json!({"command":"cont"})),
            DirectRequest::Status => ("qmp-request", json!({"command":"query-status"})),
            DirectRequest::GuestMac => ("direct-read-mac", json!({})),
            DirectRequest::Powerdown => ("qmp-request", json!({"command":"system_powerdown"})),
            DirectRequest::Abort => ("qmp-abort", json!({})),
        };
        let (mut value, mut data) = owned.begin(op, &header)?;
        while value.get("pending").and_then(Value::as_bool) == Some(true) {
            let ticket = value["ticket"].as_u64().ok_or(Error::Invalid)?;
            std::thread::sleep(Duration::from_millis(10));
            (value, data) = owned.collect(ticket)?;
        }
        if value.get("ok").and_then(Value::as_bool) != Some(true) {
            return Err(Error::Project("QMP request failed"));
        }
        Ok(data)
    }
    pub(crate) fn direct_ready(&mut self, state: &StateRoot, h: &DirectHandle) -> Result<()> {
        self.direct_call(state, h, DirectRequest::Ready).map(|_| ())
    }
    pub(crate) fn direct_continue(&mut self, state: &StateRoot, h: &DirectHandle) -> Result<()> {
        self.direct_call(state, h, DirectRequest::Continue)
            .map(|_| ())
    }
    pub(crate) fn direct_status(&mut self, state: &StateRoot, h: &DirectHandle) -> Result<String> {
        let data = self.direct_call(state, h, DirectRequest::Status)?;
        let v =
            crate::strict_json::parse(&data).map_err(|_| Error::Project("QMP status missing"))?;
        v["status"]
            .as_str()
            .map(str::to_owned)
            .ok_or(Error::Project("QMP status missing"))
    }
    pub(crate) fn direct_guest_mac(&mut self, state: &StateRoot, h: &DirectHandle) -> Result<Option<String>> {
        let data = match self.direct_call(state, h, DirectRequest::GuestMac) {
            Ok(data) => data,
            Err(Error::Project("QMP request failed")) => return Ok(None),
            Err(error) => return Err(error),
        };
        let filters = crate::strict_json::parse(&data).map_err(|_| Error::Invalid)?;
        // The clean launch has one virtio NIC. Never guess which of several
        // devices to use, or forward any other fields from the filter table.
        let Some([nic]) = filters.as_array().map(Vec::as_slice) else { return Ok(None) };
        Ok(nic["main-mac"].as_str().filter(|s| {
            s.len() == 17 && s.split(':').all(|part|
                part.len() == 2 && part.bytes().all(|b| b.is_ascii_hexdigit()))
        }).map(str::to_ascii_lowercase))
    }
    pub(crate) fn direct_poll(
        &mut self,
        state: &StateRoot,
        h: &DirectHandle,
    ) -> Result<Option<i64>> {
        Ok(self.direct_owned(state, h)?.child.poll()?)
    }
    /// Usage sampling holds the exact registry-owned unreaped child under
    /// exclusive access throughout the bounded fixed ps invocation; a cloned
    /// token alone never authorizes observing a potentially recycled PID.
    pub(crate) fn direct_usage(
        &mut self,
        state: &StateRoot,
        h: &DirectHandle,
    ) -> Result<Option<crate::owner::management_view::Usage>> {
        let owned = self.direct_owned(state, h)?;
        if owned.child.poll()?.is_some() {
            return Ok(None);
        }
        let usage = crate::owner::management_view::sample_owned(&[h]).remove(&h.pid);
        // Keep the exclusive owned reference until after the sample; no
        // competing direct wait/poll can reap this child in the interval.
        if owned.child.poll()?.is_some() {
            return Ok(None);
        }
        Ok(usage)
    }
    pub(crate) fn direct_release(&mut self, state: &StateRoot, h: &DirectHandle) -> Result<()> {
        let owned = self.direct_owned(state, h)?;
        if owned.pending.is_some() || owned.child.poll()?.is_none() {
            return Err(Error::Project("VM remains running"));
        }
        self.children
            .remove(&(state.path().to_owned(), h.name.clone()));
        Ok(())
    }
    pub(crate) fn direct_abort(&mut self, state: &StateRoot, h: &DirectHandle) -> Result<()> {
        self.direct_call(state, h, DirectRequest::Abort)?;
        self.direct_release(state, h)
    }
    pub(crate) fn direct_shutdown(
        &mut self,
        state: &StateRoot,
        h: &DirectHandle,
        timeout: Duration,
    ) -> Result<()> {
        if self.direct_poll(state, h)?.is_some() {
            return self.direct_release(state, h);
        }
        self.direct_call(state, h, DirectRequest::Powerdown)?;
        let deadline = Instant::now() + timeout;
        loop {
            if self.direct_poll(state, h)?.is_some() {
                return self.direct_release(state, h);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(Error::Project(
                    "Guest did not shut down; VM remains running",
                ));
            }
            std::thread::sleep(remaining.min(Duration::from_millis(100)));
        }
    }
}
#[cfg(unix)]
enum DirectRequest {
    Ready,
    Continue,
    Status,
    GuestMac,
    Powerdown,
    Abort,
}
