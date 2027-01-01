//! One native serial reader/writer/log per ordinary supervised QEMU child.
//! Private owner operations are bound to the exact registered generation;
//! no caller-provided serial path, executable, alternate connection or guest
//! authority. Longer existing bootstrap operations use one consumed ticket.
use super::*;
use lyra_runtime_core::console_session::{
    input_writer::{InputNotStarted, InputWriteOutcome},
    ConsoleSession, LocaleResult, Marker, MarkerResult,
};
use std::{
    fs, io,
    os::{
        fd::AsRawFd,
        unix::{
            fs::{FileTypeExt, MetadataExt},
            net::UnixStream,
        },
    },
    sync::{
        mpsc::{self, TryRecvError},
        Arc,
    },
    thread::{self, JoinHandle},
};

pub(crate) const MAX_TRANSFER: usize = 16 * 1024 * 1024;
const UNAVAILABLE: Error = Error::Project("Терминал VM недоступен");
const STALE: Error = Error::Project("Сеанс терминала устарел");
const BUSY: Error = Error::Project("Операция терминала уже выполняется");

fn signature(md: &fs::Metadata) -> (u64, u64) {
    (md.dev(), md.ino())
}
fn valid_token(s: &str) -> bool {
    crate::projects::hex_lower(s, 16, 16)
}
fn exact(h: &Value, extra: &[&str]) -> Result<()> {
    let fields = h.as_object().ok_or(Error::Invalid)?;
    if fields.len() != 5 + extra.len()
        || !["op", "id", "name", "handle", "terminal"]
            .iter()
            .chain(extra)
            .all(|key| fields.contains_key(*key))
    {
        return Err(Error::Invalid);
    }
    Ok(())
}
pub(crate) fn peer(socket: &UnixStream, expected: u32) -> io::Result<()> {
    let denied = || io::Error::other("Serial peer identity changed");
    #[cfg(target_os = "macos")]
    {
        let mut pid: libc::pid_t = 0;
        let mut len = std::mem::size_of::<libc::pid_t>() as libc::socklen_t;
        let (mut uid, mut gid) = (0, 0);
        if unsafe {
            libc::getsockopt(
                socket.as_raw_fd(),
                libc::SOL_LOCAL,
                libc::LOCAL_PEERPID,
                (&mut pid as *mut libc::pid_t).cast(),
                &mut len,
            )
        } != 0
            || len as usize != std::mem::size_of::<libc::pid_t>()
            || unsafe { libc::getpeereid(socket.as_raw_fd(), &mut uid, &mut gid) } != 0
            || u32::try_from(pid).ok() != Some(expected)
            || uid != unsafe { libc::geteuid() }
        {
            return Err(denied());
        }
        Ok(())
    }
    #[cfg(target_os = "linux")]
    {
        let mut creds = std::mem::MaybeUninit::<libc::ucred>::uninit();
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        if unsafe {
            libc::getsockopt(
                socket.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                creds.as_mut_ptr().cast(),
                &mut len,
            )
        } != 0
            || len as usize != std::mem::size_of::<libc::ucred>()
        {
            return Err(denied());
        }
        let creds = unsafe { creds.assume_init() };
        if u32::try_from(creds.pid).ok() != Some(expected)
            || creds.uid != unsafe { libc::geteuid() }
        {
            return Err(denied());
        }
        Ok(())
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (socket, expected);
        Err(denied())
    }
}

pub(super) struct OrdinarySerial {
    path: PathBuf,
    parent: PathBuf,
    parent_id: (u64, u64),
    vm_id: (u64, u64),
    socket_id: Option<(u64, u64)>,
    session: Option<Arc<ConsoleSession>>,
    terminal: Option<String>,
    retired: bool,
    owner_visible: bool,
    next: u64,
    job: Option<Job>,
    bootstrap: Option<super::ordinary_bootstrap::Job>,
    bootstrap_attempted: bool,
    mount_failed: bool,
}
impl OrdinarySerial {
    pub(super) fn capture(state: &StateRoot, name: &str, path: &Path) -> Result<Self> {
        let path = check_console(path)?;
        let parent = path.parent().ok_or(Error::Invalid)?.canonicalize()?;
        let md = fs::symlink_metadata(&parent)?;
        if !md.is_dir() || md.uid() != unsafe { libc::geteuid() } || md.mode() & 0o077 != 0 {
            return Err(Error::UnsafeDirectory);
        }
        Ok(Self {
            path,
            parent,
            parent_id: signature(&md),
            vm_id: state.owner_vm_identity(name)?,
            socket_id: None,
            session: None,
            terminal: None,
            retired: false,
            owner_visible: false,
            next: 0,
            job: None,
            bootstrap: None,
            bootstrap_attempted: false,
            mount_failed: false,
        })
    }
    fn parent_current(&self) -> Result<()> {
        let visible = self.path.parent().ok_or(STALE)?;
        let md = fs::symlink_metadata(visible)?;
        if !md.is_dir()
            || signature(&md) != self.parent_id
            || visible.canonicalize()? != self.parent
            || md.uid() != unsafe { libc::geteuid() }
            || md.mode() & 0o077 != 0
        {
            return Err(STALE);
        }
        Ok(())
    }
    fn socket_current(&self) -> Result<(u64, u64)> {
        self.parent_current()?;
        let md = fs::symlink_metadata(&self.path)?;
        if !md.file_type().is_socket() || md.uid() != unsafe { libc::geteuid() } {
            return Err(STALE);
        }
        Ok(signature(&md))
    }
    pub(super) fn verify(&self, state: &StateRoot, name: &str) -> Result<()> {
        if state.owner_vm_identity(name)? != self.vm_id {
            return Err(STALE);
        }
        self.parent_current()?;
        if let Some(id) = self.socket_id {
            if self.socket_current()? != id {
                return Err(STALE);
            }
        }
        Ok(())
    }
    pub(super) fn attach(&mut self, state: &StateRoot, name: &str, pid: u32) -> Result<Reply> {
        if self.retired || self.session.is_some() {
            return Err(STALE);
        }
        // Failed/uncertain attachment cannot become a second reader.
        self.retired = true;
        self.verify(state, name)?;
        let deadline = Instant::now() + Duration::from_secs(5);
        let id = loop {
            match self.socket_current() {
                Ok(id) => break id,
                Err(Error::Io(e))
                    if e.kind() == io::ErrorKind::NotFound && Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(20))
                }
                Err(e) => return Err(e),
            }
        };
        let console = ConsoleSession::connect_checked(
            &self.path,
            deadline.saturating_duration_since(Instant::now()),
            |socket| peer(socket, pid),
        )?;
        if self.socket_current().ok() != Some(id) || self.verify(state, name).is_err() {
            console.close();
            return Err(STALE);
        }
        let mut nonce = [0; 16];
        getrandom::getrandom(&mut nonce).map_err(|_| Error::Invalid)?;
        let terminal = crate::hex(&nonce);
        self.socket_id = Some(id);
        self.terminal = Some(terminal.clone());
        self.session = Some(Arc::new(console));
        self.retired = false;
        Ok((json!({"ok":true,"terminal":terminal}), vec![]))
    }
    pub(super) fn ready(&self) -> bool {
        !self.retired && self.session.as_ref().is_some_and(|s| !s.is_closed())
    }
    pub(super) fn attached(&self) -> bool {
        !self.retired && self.session.is_some()
    }
    pub(super) fn busy(&self) -> bool {
        self.job.is_some() || self.bootstrap.is_some()
    }
    pub(super) fn bootstrap_busy(&self)->bool {self.bootstrap.is_some()}
    pub(super) fn begin_bootstrap(&mut self, input:super::ordinary_bootstrap::Input)->Result<Reply>{
        if self.bootstrap_attempted||self.busy()||!self.ready(){return Err(BUSY);}
        let session=self.session.clone().ok_or(UNAVAILABLE)?;
        self.bootstrap_attempted=true;
        self.bootstrap=Some(super::ordinary_bootstrap::Job::start(session,input)?);
        Ok((json!({"ok":true,"state":"pending"}),vec![]))
    }
    pub(super) fn poll_bootstrap(&mut self)->Result<Reply>{
        let Some(job)=self.bootstrap.as_ref() else{return Err(STALE)};
        match job.poll()?{
            None=>Ok((json!({"ok":true,"state":"pending"}),vec![])),
            Some(result)=> {self.bootstrap.take().expect("exact bootstrap").join();Ok((result,vec![]))}
        }
    }
    pub(super) fn observe_owner_mounts(
        &mut self,
        catalog: &crate::owner::mount_plan::MountCatalog,
        files: &FileObservation,
    ) -> Result<MountEvidence> {
        let Some(session) = self.session.as_ref().filter(|_| self.ready()) else {
            return Ok(MountEvidence::unavailable(files));
        };
        let monitor = files.present;
        let blocked = files.blocked() || self.mount_failed;
        let e = session
            .observe(
                &catalog.required_keys()?,
                &catalog.optional_keys()?,
                monitor,
                blocked,
            )
            .map_err(map_io)?;
        if monitor && e.failed {
            self.mount_failed = true;
        }
        let problem = if self.mount_failed {
            Some("Не удалось подключить папки VM".to_owned())
        } else {
            files.problem.clone()
        };
        let acknowledged = if blocked || e.failed {
            vec![]
        } else {
            e.acknowledged
                .into_iter()
                .map(|k| String::from_utf8(k.to_vec()).expect("validated ascii key"))
                .collect()
        };
        Ok(MountEvidence {
            ready: e.ready,
            console: true,
            acknowledged,
            problem,
            failed: self.mount_failed,
        })
    }
    fn checked_session(&self, h: &Value) -> Result<Arc<ConsoleSession>> {
        if h.get("terminal").and_then(Value::as_str) != self.terminal.as_deref()
            || self.terminal.is_none()
        {
            return Err(STALE);
        }
        self.session.clone().ok_or(UNAVAILABLE)
    }
    pub(super) fn retire(&mut self) {
        self.retired = true;
        self.owner_visible = false;
        if let Some(s) = &self.session {
            s.close();
        }
        if let Some(job) = self.job.take() {
            job.join();
        }
        if let Some(job)=self.bootstrap.take(){job.join();}
    }
    pub(super) fn operation(&mut self, h: &Value, op: &str, body: &[u8]) -> Result<Reply> {
        let session = self.checked_session(h)?;
        if self.retired && !matches!(op, "console-state" | "console-close") {
            return Err(STALE);
        }
        match op {
            "console-publish" => {
                exact(h, &[])?;
                if !body.is_empty() || !self.ready() || self.busy() {
                    return Err(UNAVAILABLE);
                }
                // The trusted ordinary lifecycle adapter has finished its
                // existing bootstrap effect. Activation alone is not public.
                self.owner_visible = true;
                Ok((json!({"ok":true}), vec![]))
            }
            "console-state" => {
                exact(h, &[])?;
                if !body.is_empty() {
                    return Err(Error::Invalid);
                }
                let locale = session.locale()?.map(|value| match value {
                    LocaleResult::Ready => "ready",
                    LocaleResult::Failed => "failed",
                });
                Ok((
                    json!({"ok":true,"closed":session.is_closed(),"locale":locale}),
                    vec![],
                ))
            }
            "console-close" => {
                exact(h, &[])?;
                if !body.is_empty() {
                    return Err(Error::Invalid);
                }
                self.retire();
                Ok((json!({"ok":true}), vec![]))
            }
            "console-snapshot" => {
                exact(h, &["cursor"])?;
                if !body.is_empty() {
                    return Err(Error::Invalid);
                }
                let offset = h["cursor"].as_u64().ok_or(Error::Invalid)?;
                let s = session.snapshot(offset).map_err(map_io)?;
                Ok((
                    json!({"ok":true,"cursor":s.cursor,"lost":s.lost,"exit":s.exit}),
                    s.output,
                ))
            }
            "console-tail" => {
                exact(h, &[])?;
                if !body.is_empty() {
                    return Err(Error::Invalid);
                }
                Ok((json!({"ok":true}), session.tail().map_err(map_io)?))
            }
            "console-evidence" => {
                exact(h, &["required", "optional", "monitor", "blocked"])?;
                if !body.is_empty() {
                    return Err(Error::Invalid);
                }
                let keys = |value: &Value| -> Result<Vec<[u8; 16]>> {
                    let array = value.as_array().ok_or(Error::Invalid)?;
                    if array.len() > 128 {
                        return Err(Error::Invalid);
                    }
                    array
                        .iter()
                        .map(|value| {
                            let key = value
                                .as_str()
                                .filter(|s| valid_token(s))
                                .ok_or(Error::Invalid)?;
                            key.as_bytes().try_into().map_err(|_| Error::Invalid)
                        })
                        .collect()
                };
                let required = keys(&h["required"])?;
                let optional = keys(&h["optional"])?;
                let e = session
                    .observe(
                        &required,
                        &optional,
                        boolean(h, "monitor")?,
                        boolean(h, "blocked")?,
                    )
                    .map_err(map_io)?;
                // Match the existing FFI projection: only requested keys.
                let mut acknowledged = Vec::new();
                for key in required.iter().chain(&optional) {
                    if e.acknowledged.contains(key) && !acknowledged.contains(key) {
                        acknowledged.push(*key);
                    }
                }
                let acknowledged: Vec<_> = acknowledged
                    .into_iter()
                    .map(|key| String::from_utf8(key.to_vec()).expect("validated ascii key"))
                    .collect();
                Ok((
                    json!({"ok":true,"ready":e.ready,"failed":e.failed,"acknowledged":acknowledged}),
                    vec![],
                ))
            }
            "console-job-begin" => {
                if self.retired || session.is_closed() {
                    return Err(UNAVAILABLE);
                }
                if self.busy() {
                    return Err(BUSY);
                }
                let action = Action::parse(h, body)?;
                self.next = self.next.checked_add(1).ok_or(Error::Invalid)?;
                let ticket = self.next;
                self.job = Some(Job::start(ticket, session, action)?);
                Ok((json!({"ok":true,"ticket":ticket,"state":"pending"}), vec![]))
            }
            "console-job-result" => {
                exact(h, &["ticket"])?;
                if !body.is_empty() {
                    return Err(Error::Invalid);
                }
                let ticket = h["ticket"].as_u64().ok_or(Error::Invalid)?;
                if self.job.as_ref().map(|job| job.ticket) != Some(ticket) {
                    return Err(STALE);
                }
                let result = match self.job.as_ref().expect("exact job").result.try_recv() {
                    Ok(result) => result,
                    Err(TryRecvError::Empty) => {
                        return Ok((json!({"ok":true,"ticket":ticket,"state":"pending"}), vec![]))
                    }
                    Err(TryRecvError::Disconnected) => return Err(UNAVAILABLE),
                };
                self.job.take().expect("exact job").join();
                match result {
                    Ok((value, bytes)) => Ok((
                        json!({"ok":true,"ticket":ticket,"state":"done","result":value}),
                        bytes,
                    )),
                    Err(e) => Ok((
                        json!({"ok":true,"ticket":ticket,"state":"failed","error":e.kind,"message":e.message}),
                        vec![],
                    )),
                }
            }
            _ => Err(Error::Invalid),
        }
    }
}
impl Drop for OrdinarySerial {
    fn drop(&mut self) {
        self.retire();
    }
}

/// Actual existing adapter-side resources, no caller-selected acknowledged keys.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct FileObservation {
    // Exact receipt from the original native file session; absent resources
    // have no generation/peer. The state owner independently checks both.
    #[serde(default)]
    generation: Option<u64>,
    #[serde(default)]
    pid: Option<u32>,
    pub(super) present: bool,
    pub(super) closed: bool,
    pub(super) problem: Option<String>,
    pub(super) skill: bool,
    pub(super) rows: Vec<Value>,
}
impl FileObservation {
    pub(super) fn blocked(&self) -> bool {
        self.closed || self.problem.is_some()
    }
    pub(super) fn validate(&self) -> Result<()> {
        if self.rows.len() > 128
            || (self.present && (self.generation.is_none_or(|g|g==0) || self.pid.is_none_or(|p|p==0)))
            || (!self.present
                && (self.generation.is_some() || self.pid.is_some() || self.closed || self.problem.is_some() || self.skill || !self.rows.is_empty()))
            || (self.blocked() && !self.rows.is_empty())
            || self
                .problem
                .as_ref()
                .is_some_and(|s| s.is_empty() || s.len() > 1024)
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
    fn verify_generation(&self,handle:u64,pid:u32)->Result<()> {
        if self.present && (self.generation!=Some(handle) || self.pid!=Some(pid)){return Err(STALE);}
        Ok(())
    }
}
#[derive(serde::Serialize)]
pub(super) struct MountEvidence {
    pub(super) ready: bool,
    pub(super) console: bool,
    pub(super) acknowledged: Vec<String>,
    pub(super) problem: Option<String>,
    pub(super) failed: bool,
}
impl MountEvidence {
    pub(super) fn unavailable(files: &FileObservation) -> Self {
        Self {
            ready: false,
            console: false,
            acknowledged: vec![],
            problem: files.problem.clone(),
            failed: false,
        }
    }
}
impl Registry {
    pub(super) fn owner_mount_evidence(
        &mut self,
        state: &StateRoot,
        owner: u64,
        name: &str,
        handle: Option<u64>,
        terminal: Option<&str>,
        files: &FileObservation,
    ) -> Result<MountEvidence> {
        state.verify()?;
        self.check_guard(state)?;
        files.validate()?;
        let k = (state.path().to_owned(), name.to_owned());
        let record = self.registrations.get(&k).ok_or(STALE)?;
        let Some(handle) = handle else {
            if files.present
                || terminal.is_some()
                || self.generations.contains_key(&k)
                || self.children.contains_key(&k)
            {
                return Err(STALE);
            }
            return Ok(MountEvidence::unavailable(files));
        };
        let generation=self.generations.get(&k).ok_or(STALE)?;
        generation.verify(state,name,owner,handle)?;
        // Native skill-only sessions are owned by this exact Registry.
        // The adapter must supply the absent sentinel, never a competing
        // claimed file-resource observation.
        let native_files:Option<FileObservation>=generation.native_file_observation()?
            .map(|raw|{
                if files.present{return Err(STALE);}
                let actual:FileObservation=serde_json::from_slice(&raw).map_err(|_|Error::Invalid)?;
                actual.validate()?;
                Ok(actual)
            }).transpose()?;
        let files=native_files.as_ref().unwrap_or(files);
        let catalog = record.mount_evidence_catalog(
            state,
            name,
            owner,
            (files.present && !files.blocked()).then_some(files.rows.as_slice()),
            files.skill,
        )?;
        let owned = self.children.get_mut(&k).ok_or(STALE)?;
        if owned.owner != owner
            || owned.handle != handle
            || !owned.active
            || owned.failed
            || owned.child.poll()?.is_some()
        {
            return Err(STALE);
        }
        files.verify_generation(handle,owned.child.pid())?;
        let Some(serial) = owned.serial.as_mut() else {
            return Ok(MountEvidence::unavailable(files));
        };
        if terminal.is_some() && terminal != serial.terminal.as_deref() {
            return Err(STALE);
        }
        if serial.attached() {
            serial.verify(state, name)?;
        }
        // The channel is required by the existing root plan. Never let a
        // disappeared adapter witness certify stale acknowledged mounts.
        if catalog.files_required() && !files.present {
            return Ok(MountEvidence::unavailable(files));
        }
        let view = serial.observe_owner_mounts(&catalog, files)?;
        self.generations
            .get(&k)
            .ok_or(STALE)?
            .verify(state, name, owner, handle)?;
        let current=record.mount_evidence_catalog(state,name,owner,(files.present&&!files.blocked()).then_some(files.rows.as_slice()),files.skill)?;
        if current!=catalog{return Err(STALE);}
        if native_files.is_some() && view.failed{
            if let Some(problem)=&view.problem{self.generations.get(&k).ok_or(STALE)?.mark_native_file_problem(problem)?;}
        }
        Ok(view)
    }
}

/// Direct ordinary owner console routes. The same QMP Registry remains the
/// sole generation owner; no second map, reader, writer or guest endpoint.
/// The blocking worker drops the registry mutex between bounded input polls.
pub(crate) struct HttpConsole {
    root: Arc<StateRoot>,
    owner: u64,
    registry: Arc<std::sync::Mutex<Registry>>,
}
impl HttpConsole {
    pub(crate) fn new(
        root: Arc<StateRoot>,
        owner: u64,
        registry: Arc<std::sync::Mutex<Registry>>,
    ) -> Self {
        Self {
            root,
            owner,
            registry,
        }
    }
    pub(crate) fn execute(
        &self,
        data: Value,
        _permit: crate::desktop_authority::OwnerPermit,
    ) -> Result<Value> {
        let fields = data.as_object().ok_or(Error::Invalid)?;
        let op = text(&data, "operation")?;
        let wanted: &[&str] = match op {
            "qemu-console-open" => &["operation", "name"],
            "qemu-console-output" => &["operation", "name", "terminal", "cursor"],
            "qemu-console-input" => &["operation", "name", "terminal", "text"],
            _ => return Err(Error::Invalid),
        };
        if fields.len() != wanted.len() || !wanted.iter().all(|k| fields.contains_key(*k)) {
            return Err(Error::Invalid);
        }
        let name = data["name"].as_str().ok_or(Error::Invalid)?;
        if !valid_vm_name(name) {
            return Err(UNAVAILABLE);
        }
        let (handle, terminal, ticket) = {
            let mut registry = self
                .registry
                .lock()
                .map_err(|_| Error::State("Console owner unavailable"))?;
            let (handle, serial) = registry.http_serial(&self.root, self.owner, name)?;
            let terminal = serial.terminal.as_deref().ok_or(UNAVAILABLE)?.to_owned();
            if op == "qemu-console-open" {
                return Ok(json!({"terminal":terminal}));
            }
            if data["terminal"].as_str() != Some(terminal.as_str()) {
                return Err(STALE);
            }
            let make = |op: &str| json!({"op":op,"id":self.owner,"name":name,"handle":handle,"terminal":terminal});
            if op == "qemu-console-output" {
                let mut h = make("console-snapshot");
                h["cursor"] = json!(data["cursor"]
                    .as_u64()
                    .ok_or(Error::Project("Invalid console cursor"))?);
                let (meta, bytes) = serial.operation(&h, "console-snapshot", b"").map_err(|e| {
                    if matches!(e, Error::Invalid) {
                        Error::Project("Invalid console request")
                    } else {
                        e
                    }
                })?;
                return Ok(
                    json!({"output":crate::owner::fixture::encode_base64(&bytes),"cursor":meta["cursor"],"lost":meta["lost"],"exit":meta["exit"]}),
                );
            }
            let input = data["text"]
                .as_str()
                .filter(|s| s.chars().count() <= 2048)
                .ok_or(Error::Project("Invalid console input"))?;
            let mut h = make("console-job-begin");
            h["kind"] = json!("send");
            h["timeout_ms"] = json!(15000);
            let (meta, bytes) = serial.operation(&h, "console-job-begin", input.as_bytes())?;
            let ticket = meta["ticket"].as_u64().ok_or(Error::Invalid)?;
            if !bytes.is_empty() || meta["state"] != "pending" {
                return Err(Error::State("Invalid console operation receipt"));
            }
            (handle, terminal, ticket)
        };
        // Same 15s send plus 5s collection window as the prior facade.
        // A dropped HTTP response does not cancel the spawned native job or
        // license replay. A stale/retired generation can never be retargeted.
        let end = Instant::now() + Duration::from_secs(20);
        let mut delay = Duration::from_millis(5);
        loop {
            let mut registry = self
                .registry
                .lock()
                .map_err(|_| Error::State("Console owner unavailable"))?;
            let (current, serial) = match registry.http_serial(&self.root, self.owner, name) {
                Ok(current) => current,
                Err(problem) => {
                    // A lost guard may leave an older started write in
                    // flight. Retire only that exact job and generation.
                    registry
                        .retire_http_job(&self.root, self.owner, name, handle, &terminal, ticket);
                    return Err(problem);
                }
            };
            if current != handle || serial.terminal.as_deref() != Some(&terminal) {
                return Err(STALE);
            }
            let h = json!({"op":"console-job-result","id":self.owner,"name":name,"handle":handle,"terminal":terminal,"ticket":ticket});
            if Instant::now() >= end {
                if serial.job.as_ref().is_some_and(|job| job.ticket == ticket) {
                    serial.retire();
                }
                return Err(Error::Project(
                    "Console operation not confirmed; do not retry",
                ));
            }
            let (meta, bytes) = serial.operation(&h, "console-job-result", b"")?;
            if meta["state"] == "pending" {
                if !bytes.is_empty() {
                    return Err(Error::State("Invalid console operation receipt"));
                }
                drop(registry);
                thread::sleep(delay);
                delay = (delay * 2).min(Duration::from_millis(50));
                continue;
            }
            if meta["state"] == "done" && meta["result"].is_null() && bytes.is_empty() {
                return Ok(json!({"ok":true}));
            }
            return Err(Error::Project(match meta["error"].as_str() {
                Some("invalid") => "Invalid console request",
                Some("timeout") => "Console transfer deadline exceeded",
                Some("closed") => "Console closed",
                _ => "Console input not confirmed; do not retry",
            }));
        }
    }
}
impl Registry {
    fn retire_http_job(
        &mut self,
        state: &StateRoot,
        owner: u64,
        name: &str,
        handle: u64,
        terminal: &str,
        ticket: u64,
    ) {
        if let Some(serial) = self
            .children
            .get_mut(&(state.path().to_owned(), name.to_owned()))
            .filter(|owned| owned.owner == owner && owned.handle == handle)
            .and_then(|owned| owned.serial.as_mut())
        {
            if serial.terminal.as_deref() == Some(terminal)
                && serial.job.as_ref().is_some_and(|job| job.ticket == ticket)
            {
                serial.retire();
            }
        }
    }
    fn http_serial(
        &mut self,
        state: &StateRoot,
        owner: u64,
        name: &str,
    ) -> Result<(u64, &mut OrdinarySerial)> {
        state.verify()?;
        self.check_guard(state)?;
        self.http_serial_after_guard(state, owner, name)
    }
    // Called only under the existing registry lock and live Runtime guard.
    fn http_serial_after_guard(
        &mut self,
        state: &StateRoot,
        owner: u64,
        name: &str,
    ) -> Result<(u64, &mut OrdinarySerial)> {
        if self.lifecycle_console_busy(state,name){return Err(UNAVAILABLE)}
        let owned = self
            .children
            .get_mut(&(state.path().to_owned(), name.to_owned()))
            .ok_or(UNAVAILABLE)?;
        if owned.owner != owner
            || !owned.managed
            || !owned.active
            || !owned.ready
            || owned.failed
            || owned.pending.as_ref().is_some_and(|p| !p.status_query)
        {
            return Err(UNAVAILABLE);
        }
        let serial = owned.serial.as_mut().ok_or(UNAVAILABLE)?;
        if owned.child.poll()?.is_some() {
            serial.retire();
            return Err(UNAVAILABLE);
        }
        if serial.verify(state, name).is_err() {
            serial.retire();
            return Err(UNAVAILABLE);
        }
        if !serial.owner_visible || !serial.ready() {
            return Err(UNAVAILABLE);
        }
        Ok((owned.handle, serial))
    }
}

fn map_io(e: io::Error) -> Error {
    if e.kind() == io::ErrorKind::InvalidInput {
        Error::Invalid
    } else {
        e.into()
    }
}
fn ms(h: &Value, maximum: u64) -> Result<Duration> {
    let value = h["timeout_ms"]
        .as_u64()
        .filter(|n| *n > 0 && *n <= maximum)
        .ok_or(Error::Invalid)?;
    Ok(Duration::from_millis(value))
}
struct Failure {
    kind: &'static str,
    message: String,
}
impl Failure {
    fn from_io(e: io::Error) -> Self {
        let kind = match e.kind() {
            io::ErrorKind::InvalidInput => "invalid",
            io::ErrorKind::TimedOut => "timeout",
            io::ErrorKind::BrokenPipe => "closed",
            _ => "unavailable",
        };
        Self {
            kind,
            message: e.to_string(),
        }
    }
    fn input(out: InputWriteOutcome) -> std::result::Result<(Value, Vec<u8>), Self> {
        let (kind, message) = match out {
            InputWriteOutcome::Sent => return Ok((Value::Null, vec![])),
            InputWriteOutcome::NotStarted(InputNotStarted::Invalid) => {
                ("invalid", "Invalid console request")
            }
            InputWriteOutcome::NotStarted(InputNotStarted::Closed) => ("closed", "Console closed"),
            InputWriteOutcome::NotStarted(InputNotStarted::TimedOut) => {
                ("timeout", "Console transfer deadline exceeded")
            }
            InputWriteOutcome::NotStarted(InputNotStarted::Unavailable) => {
                ("unavailable", "Console unavailable")
            }
            InputWriteOutcome::Uncertain => {
                ("unavailable", "Console input not confirmed; do not retry")
            }
        };
        Err(Self {
            kind,
            message: message.into(),
        })
    }
}
type Outcome = std::result::Result<(Value, Vec<u8>), Failure>;
enum Action {
    Send(String, Duration),
    Transfer(String, String),
    Wait(String, u64, Duration, Option<(String, String)>),
    WaitClosed(Duration),
}
impl Action {
    fn parse(h: &Value, body: &[u8]) -> Result<Self> {
        match text(h, "kind")? {
            "send" => {
                exact(h, &["kind", "timeout_ms"])?;
                if body.len() > 8192 {
                    return Err(Error::Invalid);
                }
                let input = std::str::from_utf8(body).map_err(|_| Error::Invalid)?;
                if input.chars().count() > 2048 {
                    return Err(Error::Invalid);
                }
                Ok(Self::Send(input.into(), ms(h, 3_600_000)?))
            }
            "transfer" => {
                exact(h, &["kind", "nonce"])?;
                if body.is_empty() || body.len() > MAX_TRANSFER {
                    return Err(Error::Invalid);
                }
                let nonce = text(h, "nonce")?;
                if !valid_token(nonce) {
                    return Err(Error::Invalid);
                }
                let payload = std::str::from_utf8(body).map_err(|_| Error::Invalid)?;
                Ok(Self::Transfer(payload.into(), nonce.into()))
            }
            "wait" => {
                if !body.is_empty() {
                    return Err(Error::Invalid);
                }
                let marker = text(h, "marker")?;
                let mount = if marker == "mount-ack" {
                    exact(
                        h,
                        &["kind", "marker", "after", "timeout_ms", "nonce", "key"],
                    )?;
                    let (nonce, key) = (text(h, "nonce")?, text(h, "key")?);
                    if !valid_token(nonce) || !valid_token(key) {
                        return Err(Error::Invalid);
                    }
                    Some((nonce.into(), key.into()))
                } else {
                    exact(h, &["kind", "marker", "after", "timeout_ms"])?;
                    if !matches!(
                        marker,
                        "shell-prompt"
                            | "devices-ready"
                            | "forward-ready"
                            | "region-status"
                            | "ssh-pin"
                    ) {
                        return Err(Error::Invalid);
                    }
                    None
                };
                Ok(Self::Wait(
                    marker.into(),
                    h["after"].as_u64().ok_or(Error::Invalid)?,
                    ms(h, 180_000)?,
                    mount,
                ))
            }
            "wait-closed" => {
                exact(h, &["kind", "timeout_ms"])?;
                if !body.is_empty() {
                    return Err(Error::Invalid);
                }
                Ok(Self::WaitClosed(ms(h, 180_000)?))
            }
            _ => Err(Error::Invalid),
        }
    }
    fn run(self, session: &ConsoleSession) -> Outcome {
        match self {
            Self::Send(text, wait) => {
                Failure::input(session.send_owner_bounded(&text, Instant::now() + wait))
            }
            Self::Transfer(payload, nonce) => session
                .transfer_encoded(
                    &payload,
                    &nonce,
                    Duration::from_secs(120),
                    Duration::from_secs(15),
                )
                .map(|cursor| (json!(cursor), vec![]))
                .map_err(Failure::from_io),
            Self::Wait(kind, after, wait, mount) => {
                let marker = match kind.as_str() {
                    "shell-prompt" => Marker::ShellPrompt,
                    "devices-ready" => Marker::DevicesReady,
                    "forward-ready" => Marker::ForwardReady,
                    "region-status" => Marker::RegionStatus,
                    "ssh-pin" => Marker::SshPin,
                    _ => {
                        let (nonce, key) = mount.as_ref().expect("validated marker");
                        Marker::MountAcknowledgement { token: nonce, key }
                    }
                };
                session
                    .wait(marker, after, Instant::now() + wait)
                    .map(|result| {
                        (
                            Value::Null,
                            match result {
                                MarkerResult::Found => vec![],
                                MarkerResult::Region(s) => s.as_bytes().to_vec(),
                                MarkerResult::SshPin(s) => s.into_bytes(),
                            },
                        )
                    })
                    .map_err(Failure::from_io)
            }
            Self::WaitClosed(wait) => session
                .wait_closed(wait)
                .map(|closed| (json!(closed), vec![]))
                .map_err(Failure::from_io),
        }
    }
}
struct Job {
    ticket: u64,
    result: mpsc::Receiver<Outcome>,
    thread: JoinHandle<()>,
}
impl Job {
    fn start(ticket: u64, session: Arc<ConsoleSession>, action: Action) -> Result<Self> {
        let (send, result) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("lyra-console-operation".into())
            .spawn(move || {
                let _ = send.send(action.run(&session));
            })?;
        Ok(Self {
            ticket,
            result,
            thread,
        })
    }
    fn join(self) {
        if self.thread.join().is_err() {
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        os::unix::{fs::DirBuilderExt, net::UnixListener},
    };
    struct Fixture(PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }
    fn fixture() -> (Fixture, StateRoot, PathBuf) {
        let mut nonce = [0u8; 16];
        getrandom::getrandom(&mut nonce).unwrap();
        let base = Path::new("/tmp")
            .canonicalize()
            .unwrap()
            .join(format!("lyra-qc-{}", crate::hex(&nonce)));
        fs::DirBuilder::new().mode(0o700).create(&base).unwrap();
        let state_path = base.join("state");
        let home = base.join("home");
        let source = base.join("source");
        for path in [
            &state_path,
            &home,
            &source,
            &state_path.join("vms"),
            &state_path.join("vms/lyra-qemu-test"),
        ] {
            fs::DirBuilder::new().mode(0o700).create(path).unwrap();
        }
        let state = StateRoot::open(&state_path, &source, &home).unwrap();
        let path = base.join("serial.sock");
        (Fixture(base), state, path)
    }
    fn header(op: &str, terminal: &str, extra: Value) -> Value {
        let mut h = json!({"op":op,"id":1,"name":"lyra-qemu-test","handle":1,"terminal":terminal});
        for (k, v) in extra.as_object().unwrap() {
            h[k] = v.clone();
        }
        h
    }
    fn job(serial: &mut OrdinarySerial, terminal: &str, ticket: u64) -> Reply {
        let h = header("console-job-result", terminal, json!({"ticket":ticket}));
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let result = serial.operation(&h, "console-job-result", b"").unwrap();
            if result.0["state"] != "pending" {
                return result;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
    }
    #[test]
    fn exact_file_observation_generation_peer_and_absence(){
        let parse=|value:Value|serde_json::from_value::<FileObservation>(value).unwrap();
        let base=json!({"present":true,"closed":false,"problem":null,"skill":true,"rows":[]});
        assert!(parse(base.clone()).validate().is_err());
        let mut actual=base.clone();actual["generation"]=json!(11);actual["pid"]=json!(22);
        let observation=parse(actual);
        assert!(observation.validate().is_ok());
        assert!(observation.verify_generation(11,22).is_ok());
        assert!(observation.verify_generation(12,22).is_err());
        assert!(observation.verify_generation(11,23).is_err());
        let absent=parse(json!({"present":false,"closed":false,"problem":null,"skill":false,"rows":[]}));
        assert!(absent.validate().is_ok());
        assert!(absent.verify_generation(11,22).is_ok());
        let null=parse(json!({"generation":null,"pid":null,"present":false,"closed":false,"problem":null,"skill":false,"rows":[]}));
        assert!(null.validate().is_ok());
        let fabricated=parse(json!({"generation":11,"pid":22,"present":false,"closed":false,"problem":null,"skill":false,"rows":[]}));
        assert!(fabricated.validate().is_err());
    }
    #[test]
    fn ordinary_mount_observation_uses_existing_serial_and_sticky_failure() {
        let (_fixture, state, path) = fixture();
        let mut serial = OrdinarySerial::capture(&state, "lyra-qemu-test", &path).unwrap();
        let listener = UnixListener::bind(&path).unwrap();
        serial
            .attach(&state, "lyra-qemu-test", std::process::id())
            .unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        let catalog = crate::owner::mount_plan::observation_test_catalog();
        let files = FileObservation {
            generation:Some(1),
            pid:Some(std::process::id()),
            present: true,
            closed: false,
            problem: None,
            skill: true,
            rows: vec![],
        };
        files.validate().unwrap();
        peer.write_all(b"ubuntu@fixture:~$ LYRA_SHARE_OK_aaaaaaaaaaaaaaaa\nLYRA_SHARE_OK_bbbbbbbbbbbbbbbb\nLYRA_SHARE_OK_0000000000000001\nLYRA_SHARE_OK_cccccccccccccccc\nLYRA_SHARE_OK_dddddddddddddddd\n").unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let view = serial.observe_owner_mounts(&catalog, &files).unwrap();
            if view.acknowledged.len() == 4 {
                assert!(view.console);
                assert!(!view.failed);
                assert!(!view.acknowledged.contains(&"dddddddddddddddd".to_owned()));
                break;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
        peer.write_all(b"LYRA_SHARE_FAILED\n").unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let view = serial.observe_owner_mounts(&catalog, &files).unwrap();
            if view.failed {
                assert!(view.acknowledged.is_empty());
                assert_eq!(
                    view.problem.as_deref(),
                    Some("Не удалось подключить папки VM")
                );
                break;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
        assert!(serial
            .observe_owner_mounts(&catalog, &files)
            .unwrap()
            .acknowledged
            .is_empty());
        serial.retire();
        assert!(
            !serial
                .observe_owner_mounts(&catalog, &files)
                .unwrap()
                .console
        );
        let invalid = FileObservation {
            generation:None,
            pid:None,
            present: false,
            closed: false,
            problem: None,
            skill: true,
            rows: vec![],
        };
        assert!(invalid.validate().is_err());
    }
    #[test]
    fn exact_serial_peer_one_reader_ticket_evidence_and_retirement() {
        let (_fixture, state, path) = fixture();
        let mut serial = OrdinarySerial::capture(&state, "lyra-qemu-test", &path).unwrap();
        let listener = UnixListener::bind(&path).unwrap();
        let (reply, _) = serial
            .attach(&state, "lyra-qemu-test", std::process::id())
            .unwrap();
        let terminal = reply["terminal"].as_str().unwrap().to_owned();
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        assert!(serial
            .attach(&state, "lyra-qemu-test", std::process::id())
            .is_err());
        assert!(serial
            .operation(
                &header("console-state", &"a".repeat(32), json!({})),
                "console-state",
                b""
            )
            .is_err());
        let wait = header(
            "console-job-begin",
            &terminal,
            json!({"kind":"wait","marker":"shell-prompt","after":0,"timeout_ms":1000}),
        );
        let (begin, _) = serial.operation(&wait, "console-job-begin", b"").unwrap();
        let ticket = begin["ticket"].as_u64().unwrap();
        assert!(serial.operation(&wait, "console-job-begin", b"").is_err());
        peer.write_all(b"ubuntu@fixture:~$ LYRA_LOCALES_READY\nLYRA_SHARE_OK_0000000000000001\n")
            .unwrap();
        assert_eq!(job(&mut serial, &terminal, ticket).0["state"], "done");
        assert!(serial
            .operation(
                &header("console-job-result", &terminal, json!({"ticket":ticket})),
                "console-job-result",
                b""
            )
            .is_err());
        let (snapshot, bytes) = serial
            .operation(
                &header("console-snapshot", &terminal, json!({"cursor":0})),
                "console-snapshot",
                b"",
            )
            .unwrap();
        assert_eq!(snapshot["cursor"].as_u64(), Some(bytes.len() as u64));
        assert!(!bytes.is_empty());
        let (evidence, _) = serial.operation(&header("console-evidence", &terminal, json!({"required":["0000000000000001"],"optional":[],"monitor":true,"blocked":false})), "console-evidence", b"").unwrap();
        assert_eq!(evidence["acknowledged"], json!(["0000000000000001"]));
        let timeout = header(
            "console-job-begin",
            &terminal,
            json!({"kind":"wait","marker":"forward-ready","after":0,"timeout_ms":30}),
        );
        let (begin, _) = serial
            .operation(&timeout, "console-job-begin", b"")
            .unwrap();
        let failed = job(&mut serial, &terminal, begin["ticket"].as_u64().unwrap());
        assert_eq!(failed.0["state"], "failed");
        assert_eq!(failed.0["error"], "timeout");
        let send = header(
            "console-job-begin",
            &terminal,
            json!({"kind":"send","timeout_ms":1000}),
        );
        let (begin, _) = serial
            .operation(&send, "console-job-begin", b"synthetic\r")
            .unwrap();
        assert_eq!(
            job(&mut serial, &terminal, begin["ticket"].as_u64().unwrap()).0["state"],
            "done"
        );
        let mut text = [0u8; 10];
        peer.read_exact(&mut text).unwrap();
        assert_eq!(&text, b"synthetic\r");
        let wait = header(
            "console-job-begin",
            &terminal,
            json!({"kind":"wait","marker":"forward-ready","after":0,"timeout_ms":5000}),
        );
        let (begin, _) = serial.operation(&wait, "console-job-begin", b"").unwrap();
        serial.retire();
        assert!(serial
            .operation(
                &header(
                    "console-job-result",
                    &terminal,
                    json!({"ticket":begin["ticket"]})
                ),
                "console-job-result",
                b""
            )
            .is_err());
        assert!(serial
            .operation(
                &header("console-snapshot", &terminal, json!({"cursor":0})),
                "console-snapshot",
                b""
            )
            .is_err());
        assert_eq!(
            serial
                .operation(
                    &header("console-state", &terminal, json!({})),
                    "console-state",
                    b""
                )
                .unwrap()
                .0["closed"],
            true
        );
        assert_eq!(peer.read(&mut text).unwrap(), 0);
    }
    #[test]
    fn owner_generation_requires_explicit_publication_and_exact_child() {
        let (_fixture, state, path) = fixture();
        let name = "lyra-qemu-test";
        let mut serial = OrdinarySerial::capture(&state, name, &path).unwrap();
        let listener = UnixListener::bind(&path).unwrap();
        let (reply, _) = serial.attach(&state, name, std::process::id()).unwrap();
        let terminal = reply["terminal"].as_str().unwrap().to_owned();
        let (mut peer, _) = listener.accept().unwrap();
        // Synthetic owned child, never a guest/provider or a production
        // registry registration. Attach peer verification is tested above.
        let mut owned = Owned::start(vec!["/bin/sleep".into(), "60".into()], 1, 1).unwrap();
        owned.managed = true;
        owned.ready = true;
        owned.serial = Some(serial);
        let key = (state.path().to_owned(), name.to_owned());
        let mut registry = Registry::default();
        registry.children.insert(key.clone(), owned);
        assert!(registry.http_serial_after_guard(&state, 1, name).is_err());
        registry.children.get_mut(&key).unwrap().active = true;
        assert!(registry.http_serial_after_guard(&state, 1, name).is_err());
        let serial = registry
            .children
            .get_mut(&key)
            .unwrap()
            .serial
            .as_mut()
            .unwrap();
        assert!(!serial.owner_visible);
        assert!(serial
            .operation(
                &header("console-publish", &"a".repeat(32), json!({})),
                "console-publish",
                b""
            )
            .is_err());
        serial
            .operation(
                &header("console-publish", &terminal, json!({})),
                "console-publish",
                b"",
            )
            .unwrap();
        assert!(registry.http_serial_after_guard(&state, 2, name).is_err());
        assert!(registry
            .http_serial_after_guard(&state, 1, "lyra-qemu-other")
            .is_err());
        let (handle, serial) = registry.http_serial_after_guard(&state, 1, name).unwrap();
        assert_eq!(handle, 1);
        assert_eq!(serial.terminal.as_deref(), Some(terminal.as_str()));
        let send = header(
            "console-job-begin",
            &terminal,
            json!({"kind":"send","timeout_ms":1000}),
        );
        let (begin, _) = serial
            .operation(&send, "console-job-begin", b"fixture")
            .unwrap();
        let ticket = begin["ticket"].as_u64().unwrap();
        assert!(serial
            .operation(&send, "console-job-begin", b"duplicate")
            .is_err());
        assert_eq!(job(serial, &terminal, ticket).0["state"], "done");
        let mut got = [0; 7];
        peer.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"fixture");
        let child = registry.children.get_mut(&key).unwrap();
        child.pending = Some(Operation {
            ticket: 7,
            phase: Phase::ShutdownWaiting,
            deadline: Instant::now() + Duration::from_secs(2),
            status_query: false,
            shutdown_limit: Duration::ZERO,
        });
        assert!(registry.http_serial_after_guard(&state, 1, name).is_err());
        registry.children.get_mut(&key).unwrap().pending = None;
        let (_, serial) = registry.http_serial_after_guard(&state, 1, name).unwrap();
        assert!(serial.owner_visible);
        serial.retire();
        assert!(!serial.owner_visible);
        assert!(registry.http_serial_after_guard(&state, 1, name).is_err());
        drop(registry); // exact synthetic child reaped by the existing Drop.
    }
    #[test]
    fn wrong_peer_refuses_before_reader() {
        let (_fixture, state, path) = fixture();
        let mut serial = OrdinarySerial::capture(&state, "lyra-qemu-test", &path).unwrap();
        let listener = UnixListener::bind(&path).unwrap();
        assert!(serial
            .attach(&state, "lyra-qemu-test", std::process::id().wrapping_add(1))
            .is_err());
        assert!(serial
            .attach(&state, "lyra-qemu-test", std::process::id())
            .is_err());
        // A refusing peer never starts a reader and the failed generation
        // cannot be retried. Darwin may accept an already-disconnected fd.
        assert!(serial.session.is_none());
        assert!(serial.retired);
        let (_peer, _) = listener.accept().unwrap();
    }
    #[test]
    fn private_transfer_job_uses_same_serial_and_fresh_ack_cursor() {
        use std::io::{BufRead, BufReader};
        let (_fixture, state, path) = fixture();
        let mut serial = OrdinarySerial::capture(&state, "lyra-qemu-test", &path).unwrap();
        let listener = UnixListener::bind(&path).unwrap();
        let (reply, _) = serial
            .attach(&state, "lyra-qemu-test", std::process::id())
            .unwrap();
        let terminal = reply["terminal"].as_str().unwrap().to_owned();
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        const NONCE: &str = "0011223344556677";
        let stale = format!("LYRA_INPUT_{NONCE}_0\r\nLYRA_INPUT_{NONCE}_4\r\n");
        peer.write_all(stale.as_bytes()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let (snap, _) = serial
                .operation(
                    &header("console-snapshot", &terminal, json!({"cursor":0})),
                    "console-snapshot",
                    b"",
                )
                .unwrap();
            if snap["cursor"].as_u64().unwrap() >= stale.len() as u64 {
                break;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
        let payload = "A".repeat(3204);
        let mut reader = BufReader::new(peer);
        let transfer = header(
            "console-job-begin",
            &terminal,
            json!({"kind":"transfer","nonce":NONCE}),
        );
        let (begin, _) = serial
            .operation(&transfer, "console-job-begin", payload.as_bytes())
            .unwrap();
        let ticket = begin["ticket"].as_u64().unwrap();
        let mut command = Vec::new();
        reader.read_until(b'\r', &mut command).unwrap();
        assert!(command.ends_with(format!(" 5 {NONCE} | sh\r").as_bytes()));
        // A nonce marker in the prior cursor is not an acknowledgement.
        reader
            .get_mut()
            .set_read_timeout(Some(Duration::from_millis(50)))
            .unwrap();
        let mut first = Vec::new();
        assert!(reader.read_until(b'\r', &mut first).is_err());
        assert!(first.is_empty());
        reader
            .get_mut()
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        reader
            .get_mut()
            .write_all(format!("LYRA_INPUT_{NONCE}_0\r\n").as_bytes())
            .unwrap();
        for _ in 0..4 {
            let mut chunk = Vec::new();
            reader.read_until(b'\r', &mut chunk).unwrap();
            assert_eq!(chunk.len(), 801);
            assert!(chunk[..800].iter().all(|b| *b == b'A'));
        }
        reader
            .get_mut()
            .write_all(format!("LYRA_INPUT_{NONCE}_4\r\n").as_bytes())
            .unwrap();
        let mut chunk = Vec::new();
        reader.read_until(b'\r', &mut chunk).unwrap();
        assert_eq!(chunk, b"AAAA\r");
        reader
            .get_mut()
            .write_all(format!("LYRA_INPUT_{NONCE}_5\r\n").as_bytes())
            .unwrap();
        let receipt = job(&mut serial, &terminal, ticket);
        assert_eq!(receipt.0["state"], "done");
        assert_eq!(receipt.0["result"], stale.len() as u64);
        assert!(serial
            .operation(
                &header("console-job-result", &terminal, json!({"ticket":ticket})),
                "console-job-result",
                b""
            )
            .is_err());
        serial.retire();
    }
}
