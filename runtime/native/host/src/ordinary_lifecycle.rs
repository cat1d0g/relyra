//! The ordinary supervised VM lifecycle. One Registry owns process, action,
//! and generation. The controller performs only bounded existing local
//! resource callbacks and acknowledges their exact generation. No QMP ticket
//! or unauthenticated process identity is delegated to the adapter.
use super::*;
use std::collections::BTreeSet;

const BUSY: Error = Error::Project("VM lifecycle operation pending");
const STALE: Error = Error::Project("VM lifecycle generation changed");
const CLEANUP: Error = Error::Project("VM adapter cleanup not confirmed; generation retained");

#[derive(Clone, Copy)]
enum Wait {
    Shutdown,
    Abort,
    Ready(u32),
    Activate(u32),
}
enum Step {
    Initial,
    Waiting {
        handle: u64,
        ticket: u64,
        kind: Wait,
    },
    Close {
        generation: u64,
        code: Option<i32>,
    },
    Prepare {
        generation: u64,
        directory: String,
        native_files: bool,
    },
    Connect {
        generation: u64,
        pid: u32,
    },
    Bootstrap {
        generation: u64,
        pid: u32,
    },
    Terminal,
    Uncertain,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Start,
    Stop,
    Restart,
    Reap,
    Close,
    CloseAbort,
}
impl Action {
    fn parse(value: &str) -> Result<Self> {
        match value {
            "start" => Ok(Self::Start),
            "stop" => Ok(Self::Stop),
            "restart" => Ok(Self::Restart),
            "reap" => Ok(Self::Reap),
            "close" => Ok(Self::Close),
            "close-abort" => Ok(Self::CloseAbort),
            _ => Err(Error::Invalid),
        }
    }
    fn boot(self) -> bool {
        matches!(self, Self::Start | Self::Restart)
    }
}
pub(super) struct Job {
    pub(super) owner: u64,
    token: u64,
    registration: u64,
    pending: Value,
    action: Action,
    step: Step,
    error: Option<&'static str>,
    start: bool,
    retired: Option<u64>,
}
impl Job {
    pub(super) fn qmp_waiting(&self) -> bool {
        matches!(self.step, Step::Waiting { .. })
    }
    fn reply(&self) -> Reply {
        let mut value = match &self.step {
            Step::Waiting { .. } => json!({"ok":true,"ticket":self.token,"step":"waiting"}),
            Step::Close { generation, code } => {
                json!({"ok":true,"ticket":self.token,"step":"close","generation":generation,"code":code})
            }
            Step::Prepare {
                generation,
                directory,
                native_files,
            } => {
                json!({"ok":true,"ticket":self.token,"step":"prepare","generation":generation,"directory":directory,"nativeFiles":native_files})
            }
            Step::Connect { generation, pid } => {
                json!({"ok":true,"ticket":self.token,"step":"connect","generation":generation,"pid":pid})
            }
            Step::Bootstrap { generation, pid } => {
                json!({"ok":true,"ticket":self.token,"step":"bootstrap","generation":generation,"pid":pid})
            }
            Step::Terminal => match self.error {
                Some(error) => json!({"ok":true,"ticket":self.token,"step":"failed","error":error}),
                None => json!({"ok":true,"ticket":self.token,"step":"done"}),
            },
            Step::Uncertain | Step::Initial => {
                json!({"ok":true,"ticket":self.token,"step":"failed","error":"VM lifecycle recovery required"})
            }
        };
        if let Some(generation) = self.retired {
            value["retired"] = json!(generation);
        }
        (value, vec![])
    }
}
fn key(state: &StateRoot, name: &str) -> (PathBuf, String) {
    (state.path().to_owned(), name.to_owned())
}
fn raw_header(owner: u64, name: &str, op: &str, handle: u64) -> Value {
    json!({"op":op,"id":owner,"name":name,"handle":handle})
}
impl Registry {
    pub(super) fn bootstrap_admitted(&self,state:&StateRoot,name:&str,owner:u64,ticket:u64,generation:u64)->bool {
        self.actions.get(&key(state,name)).is_some_and(|job|
            job.owner==owner&&job.token==ticket&&matches!(job.step,Step::Bootstrap{generation:g,..} if g==generation))
    }
    pub(crate) fn lifecycle_console_busy(&self, state: &StateRoot, name: &str) -> bool {
        self.actions.contains_key(&key(state, name))
    }
    fn lifecycle_child(&self, state: &StateRoot, name: &str, owner: u64) -> Result<Option<u64>> {
        self.children
            .get(&key(state, name))
            .map(|child| {
                if child.owner == owner && child.managed {
                    Ok(child.handle)
                } else {
                    Err(STALE)
                }
            })
            .transpose()
    }
    fn lifecycle_generation(
        &self,
        state: &StateRoot,
        name: &str,
        owner: u64,
    ) -> Result<Option<u64>> {
        self.generations
            .get(&key(state, name))
            .map(|g| {
                if g.owner == owner {
                    Ok(g.handle)
                } else {
                    Err(STALE)
                }
            })
            .transpose()
    }
    fn lifecycle_poll_child(
        &mut self,
        state: &StateRoot,
        name: &str,
        owner: u64,
        handle: u64,
    ) -> Result<Option<i32>> {
        let h = raw_header(owner, name, "qmp-poll", handle);
        let (reply, body) = self.execute_raw(state, owner, &h, "qmp-poll")?;
        if !body.is_empty() {
            return Err(Error::Invalid);
        }
        if reply["returncode"].is_null() {
            Ok(None)
        } else {
            Ok(Some(
                serde_json::from_value(reply["returncode"].clone()).map_err(|_| Error::Invalid)?,
            ))
        }
    }
    fn lifecycle_close_step(
        &mut self,
        state: &StateRoot,
        name: &str,
        job: &mut Job,
        generation: u64,
    ) -> Result<()> {
        if self.lifecycle_generation(state, name, job.owner)? != Some(generation) {
            return Err(STALE);
        }
        let code = if let Some(handle) = self.lifecycle_child(state, name, job.owner)? {
            if handle != generation {
                return Err(STALE);
            }
            let code = self
                .lifecycle_poll_child(state, name, job.owner, handle)?
                .ok_or(Error::Project("VM remains running"))?;
            self.execute_raw(
                state,
                job.owner,
                &raw_header(job.owner, name, "qmp-release", handle),
                "qmp-release",
            )?;
            Some(code)
        } else {
            None
        };
        if self.generations.get(&key(state,name)).ok_or(STALE)?
            .close_native_files(state,name,job.owner,generation).is_err(){
            job.step=Step::Uncertain;job.error=Some(CLEANUP.message());return Ok(());
        }
        job.step = Step::Close { generation, code };
        Ok(())
    }
    fn lifecycle_prepare(&mut self, state: &StateRoot, name: &str, job: &mut Job) -> Result<()> {
        let h = json!({"op":"qmp-prepare","id":job.owner,"name":name,"registration":job.registration,"pending":job.pending});
        let (reply, body) = self.execute_raw(state, job.owner, &h, "qmp-prepare")?;
        if !body.is_empty() {
            return Err(Error::Invalid);
        }
        let generation = reply["generation"].as_u64().ok_or(Error::Invalid)?;
        job.step = Step::Prepare {
            generation,
            directory: text(&reply, "directory")?.to_owned(),
            native_files:self.generations.get(&key(state,name)).ok_or(STALE)?.has_native_files(),
        };
        Ok(())
    }
    fn lifecycle_qmp_reply(
        &mut self,
        state: &StateRoot,
        name: &str,
        job: &mut Job,
        handle: u64,
        kind: Wait,
        reply: Reply,
    ) -> Result<()> {
        let (header, body) = reply;
        if !body.is_empty() {
            return Err(Error::Invalid);
        }
        if header["pending"] == true {
            job.step = Step::Waiting {
                handle,
                ticket: header["ticket"].as_u64().ok_or(Error::Invalid)?,
                kind,
            };
            return Ok(());
        }
        if header != json!({"ok":true}) {
            return Err(Error::Invalid);
        }
        match kind {
            Wait::Shutdown | Wait::Abort => self.lifecycle_close_step(state, name, job, handle),
            Wait::Ready(pid) => {
                let k=key(state,name);
                let generation=self.generations.get(&k).ok_or(STALE)?;
                if generation.has_native_files(){
                    let child=self.children.get(&k).ok_or(STALE)?;
                    if child.owner!=job.owner || child.handle!=handle || child.child.pid()!=pid || !child.ready{return Err(STALE);}
                    generation.connect_native_files(state,name,job.owner,handle,pid)?;
                }
                job.step = Step::Connect {
                    generation: handle,
                    pid,
                };
                Ok(())
            }
            Wait::Activate(pid) => {
                job.step = Step::Bootstrap {
                    generation: handle,
                    pid,
                };
                Ok(())
            }
        }
    }
    fn lifecycle_command(
        &mut self,
        state: &StateRoot,
        name: &str,
        job: &mut Job,
        handle: u64,
        kind: Wait,
    ) -> Result<()> {
        let op = match kind {
            Wait::Shutdown => "qmp-shutdown",
            Wait::Abort => "qmp-abort",
            Wait::Ready(_) => "qmp-ready",
            Wait::Activate(_) => "qmp-activate",
        };
        let mut h = raw_header(job.owner, name, op, handle);
        if matches!(kind, Wait::Shutdown) {
            h["timeout"] = json!(if job.action == Action::Close { 15 } else { 60 });
        }
        let reply = self.execute_raw(state, job.owner, &h, op)?;
        self.lifecycle_qmp_reply(state, name, job, handle, kind, reply)
    }
    /// A failed unpublished start may abort only the owned child already
    /// captured by the same generation. Never force a normal stop/restart.
    fn lifecycle_failed_start(
        &mut self,
        state: &StateRoot,
        name: &str,
        job: &mut Job,
        error: &'static str,
    ) -> Result<()> {
        job.error = Some(error);
        job.start = false;
        if let Some(generation) = self.lifecycle_generation(state, name, job.owner)? {
            if let Some(handle) = self.lifecycle_child(state, name, job.owner)? {
                if handle != generation {
                    return Err(STALE);
                }
                // A failed ready/activation ACK may leave a pending ticket.
                // The existing explicit unpublished abort supersedes it.
                self.lifecycle_command(state, name, job, handle, Wait::Abort)
            } else {
                self.lifecycle_close_step(state, name, job, generation)
            }
        } else {
            job.step = Step::Terminal;
            Ok(())
        }
    }
    fn lifecycle_bootstrap_failed(
        &mut self,
        state: &StateRoot,
        name: &str,
        job: &mut Job,
        generation: u64,
        rollback: bool,
    ) -> Result<()> {
        job.error = Some("VM bootstrap failed");
        job.start = false;
        if !rollback {
            job.step = Step::Terminal;
            return Ok(());
        }
        if self.lifecycle_child(state, name, job.owner)? != Some(generation) {
            return Err(STALE);
        }
        if self
            .lifecycle_poll_child(state, name, job.owner, generation)?
            .is_some()
        {
            self.lifecycle_close_step(state, name, job, generation)
        } else {
            self.lifecycle_command(state, name, job, generation, Wait::Shutdown)
        }
    }
    fn lifecycle_error(
        &mut self,
        state: &StateRoot,
        name: &str,
        job: &mut Job,
        error: Error,
        starting: bool,
    ) -> Result<()> {
        let message = error.message();
        if starting {
            if self
                .lifecycle_failed_start(state, name, job, message)
                .is_err()
            {
                job.step = Step::Uncertain;
                job.error = Some("VM start cleanup uncertain");
            }
        } else {
            // A graceful timeout and a rejected shutdown never authorize
            // force, release or reopening the still-owned overlay.
            job.error = Some(message);
            job.start = false;
            job.step = Step::Terminal;
        }
        Ok(())
    }
    fn lifecycle_begin(&mut self, state: &StateRoot, owner: u64, h: &Value) -> Result<Reply> {
        if h.as_object().map_or(0, |v| v.len()) != 7 {
            return Err(Error::Invalid);
        }
        let name = text(h, "name")?;
        let action = Action::parse(text(h, "action")?)?;
        let registration = h["registration"].as_u64().ok_or(Error::Invalid)?;
        let pending = h["pending"].as_array().ok_or(Error::Invalid)?;
        let _ = pending;
        let k = key(state, name);
        if self.actions.contains_key(&k) {
            return Err(BUSY);
        }
        state.verify()?;
        self.check_guard(state)?;
        let generation = self.lifecycle_generation(state, name, owner)?;
        let requested_generation: Option<u64> =
            serde_json::from_value(h["generation"].clone()).map_err(|_| Error::Invalid)?;
        if requested_generation != generation {
            return Err(STALE);
        }
        let child = self.lifecycle_child(state, name, owner)?;
        if child.is_some() && child != generation {
            return Err(STALE);
        }
        if action.boot() || generation.is_none() {
            let record = self
                .registrations
                .get(&k)
                .filter(|r| r.owner == owner && r.token == registration && r.is_ready())
                .ok_or(STALE)?;
            if action.boot() {
                record.admit(state, name, owner, registration, &h["pending"])?;
            }
        }
        if action != Action::CloseAbort
            && self
                .children
                .get(&k)
                .and_then(|c| c.serial.as_ref())
                .is_some_and(|s| s.busy())
        {
            return Err(Error::Project("VM console operation pending"));
        }
        let running = if let Some(handle) = child {
            self.lifecycle_poll_child(state, name, owner, handle)?
                .is_none()
        } else {
            false
        };
        if running && matches!(action, Action::Start | Action::Reap) {
            return Err(Error::Project("VM already running"));
        }
        self.next = self.next.checked_add(1).ok_or(Error::Invalid)?;
        let mut job = Job {
            owner,
            token: self.next,
            registration,
            pending: h["pending"].clone(),
            action,
            step: Step::Initial,
            error: None,
            start: action.boot(),
            retired: None,
        };
        if !running && matches!(action, Action::Stop | Action::Restart) {
            job.error = Some("VM not running");
            job.start = false;
        }
        let result = if running {
            let handle = child.ok_or(STALE)?;
            self.lifecycle_command(
                state,
                name,
                &mut job,
                handle,
                if action == Action::CloseAbort {
                    Wait::Abort
                } else {
                    Wait::Shutdown
                },
            )
        } else if let Some(g) = generation {
            self.lifecycle_close_step(state, name, &mut job, g)
        } else if job.start {
            self.lifecycle_prepare(state, name, &mut job)
        } else {
            job.step = Step::Terminal;
            Ok(())
        };
        if let Err(e) = result {
            if running {
                self.lifecycle_error(state, name, &mut job, e, false)?;
            } else if matches!(job.step, Step::Initial) {
                return Err(e);
            } else {
                self.lifecycle_error(state, name, &mut job, e, true)?;
            }
        }
        let reply = job.reply();
        if !matches!(job.step, Step::Terminal) {
            self.actions.insert(k, job);
        }
        Ok(reply)
    }
    fn lifecycle_advance(
        &mut self,
        state: &StateRoot,
        name: &str,
        job: &mut Job,
        h: &Value,
    ) -> Result<()> {
        let event = text(h, "event")?;
        let g = h["generation"].as_u64().ok_or(Error::Invalid)?;
        let fields = h.as_object().map_or(0, |v| v.len());
        match &job.step {
            Step::Close { generation, .. }
                if *generation == g && event == "closed" && fields == 6 =>
            {
                let request = json!({"op":"qmp-retire","id":job.owner,"name":name,"generation":g});
                if self
                    .execute_raw(state, job.owner, &request, "qmp-retire")
                    .is_err()
                {
                    job.step = Step::Uncertain;
                    job.error = Some("VM generation retirement uncertain");
                    return Ok(());
                }
                // One-shot proof from the same exact native retirement.
                job.retired = Some(g);
                if job.start && job.error.is_none() {
                    job.step = Step::Initial;
                    if let Err(e) = self.lifecycle_prepare(state, name, job) {
                        if self.lifecycle_generation(state, name, job.owner)?.is_some() {
                            self.lifecycle_error(state, name, job, e, true)?;
                        } else {
                            job.error = Some(e.message());
                            job.step = Step::Terminal;
                        }
                    }
                } else {
                    job.step = Step::Terminal;
                }
            }
            Step::Close { generation, .. }
                if *generation == g && event == "failed" && fields == 6 =>
            {
                job.step = Step::Uncertain;
                job.error = Some(CLEANUP.message());
            }
            Step::Prepare { generation, .. }
                if *generation == g && event == "spawn" && fields == 7 =>
            {
                let plan = h["plan"].as_object().ok_or(Error::Invalid)?;
                let required = [
                    "binary",
                    "firmware",
                    "memory",
                    "cpus",
                    "network",
                    "ssh_port",
                    "fixture_port",
                    "files",
                    "bridge",
                    "expected_revision",
                ];
                if plan.len() != required.len() || !required.iter().all(|k| plan.contains_key(*k)) {
                    return Err(Error::Invalid);
                }
                let mut raw = plan.clone();
                for (k, v) in [
                    ("op", json!("qmp-spawn")),
                    ("name", json!(name)),
                    ("id", json!(job.owner)),
                    ("generation", json!(g)),
                ] {
                    raw.insert(k.into(), v);
                }
                match self.execute_raw(state, job.owner, &Value::Object(raw), "qmp-spawn") {
                    Ok((reply, body)) => {
                        if !body.is_empty() || reply["handle"].as_u64() != Some(g) {
                            return Err(Error::Invalid);
                        }
                        let pid = number(&reply, "pid")?;
                        if let Err(e) =
                            self.lifecycle_command(state, name, job, g, Wait::Ready(pid))
                        {
                            self.lifecycle_error(state, name, job, e, true)?;
                        }
                    }
                    Err(e) => self.lifecycle_error(state, name, job, e, true)?,
                }
            }
            Step::Prepare { generation, .. } | Step::Connect { generation, .. }
                if *generation == g && event == "failed" && fields == 6 =>
            {
                if let Err(e) =
                    self.lifecycle_failed_start(state, name, job, "VM resource setup failed")
                {
                    job.step = Step::Uncertain;
                    job.error = Some(e.message());
                }
            }
            Step::Connect { generation, pid }
                if *generation == g && event == "connected" && fields == 6 =>
            {
                if let Err(e) = self.lifecycle_command(state, name, job, g, Wait::Activate(*pid)) {
                    self.lifecycle_error(state, name, job, e, true)?;
                }
            }
            Step::Bootstrap { generation, .. }
                if *generation == g && event == "bootstrapped" && fields == 6 =>
            {
                if self.lifecycle_child(state, name, job.owner)? != Some(g)
                    || self.children.get(&key(state,name)).and_then(|c|c.serial.as_ref()).is_some_and(|s|s.bootstrap_busy()) {
                    return Err(STALE);
                }
                if self
                    .lifecycle_poll_child(state, name, job.owner, g)?
                    .is_some()
                {
                    job.error = Some("VM exited during bootstrap");
                    job.start = false;
                    self.lifecycle_close_step(state, name, job, g)?;
                } else {
                    job.step = Step::Terminal;
                }
            }
            Step::Bootstrap { generation, .. }
                if *generation == g && event == "failed" && fields == 7 =>
            {
                let rollback = boolean(h, "rollback")?;
                if let Some(serial)=self.children.get_mut(&key(state,name)).and_then(|c|c.serial.as_mut()) {
                    if serial.bootstrap_busy(){serial.retire();}
                }
                if let Err(e) = self.lifecycle_bootstrap_failed(state, name, job, g, rollback) {
                    self.lifecycle_error(state, name, job, e, false)?;
                }
            }
            _ => return Err(Error::Invalid),
        }
        Ok(())
    }
    pub(crate) fn lifecycle(
        &mut self,
        state: &StateRoot,
        owner: u64,
        h: &Value,
        op: &str,
    ) -> Result<Reply> {
        let name = text(h, "name")?;
        if !valid_vm_name(name) {
            return Err(Error::Invalid);
        }
        if op == "vm-lifecycle-begin" {
            return self.lifecycle_begin(state, owner, h);
        }
        let token = h["ticket"].as_u64().ok_or(Error::Invalid)?;
        let k = key(state, name);
        if !self
            .actions
            .get(&k)
            .is_some_and(|j| j.owner == owner && j.token == token)
        {
            return Err(STALE);
        }
        let mut job = self.actions.remove(&k).ok_or(STALE)?;
        let result = match op {
            "vm-lifecycle-poll" if h.as_object().map_or(0, |v| v.len()) == 4 => {
                if let Step::Waiting {
                    handle,
                    ticket,
                    kind,
                } = job.step
                {
                    let mut raw = raw_header(owner, name, "qmp-result", handle);
                    raw["ticket"] = json!(ticket);
                    match self
                        .execute_raw(state, owner, &raw, "qmp-result")
                        .and_then(|r| {
                            self.lifecycle_qmp_reply(state, name, &mut job, handle, kind, r)
                        }) {
                        Ok(()) => Ok(()),
                        Err(e) => {
                            if matches!(kind, Wait::Abort) {
                                job.step = Step::Uncertain;
                                job.error = Some(e.message());
                                Ok(())
                            } else {
                                self.lifecycle_error(
                                    state,
                                    name,
                                    &mut job,
                                    e,
                                    matches!(kind, Wait::Ready(_) | Wait::Activate(_)),
                                )
                            }
                        }
                    }
                } else {
                    Err(Error::Invalid)
                }
            }
            "vm-lifecycle-advance" => self.lifecycle_advance(state, name, &mut job, h),
            _ => Err(Error::Invalid),
        };
        let reply = job.reply();
        job.retired = None;
        if !matches!(job.step, Step::Terminal) {
            self.actions.insert(k, job);
        }
        result?;
        Ok(reply)
    }
    pub(crate) fn ordinary_catalog(&mut self, state: &StateRoot, owner: u64) -> Result<Reply> {
        state.verify()?;
        if self.stopped_rebind_pending(state){return Err(Error::Project("VM lifecycle operation pending"));}
        let mut names = self
            .registrations
            .iter()
            .filter(|((root, _), record)| {
                root == state.path() && record.owner == owner && record.is_ready()
            })
            .map(|((_, name), _)| name.clone())
            .collect::<BTreeSet<_>>();
        names.extend(
            self.generations
                .iter()
                .filter(|((root, _), g)| root == state.path() && g.owner == owner)
                .map(|((_, name), _)| name.clone()),
        );
        let mut rows = vec![];
        let mut pids = BTreeSet::new();
        for name in names {
            let k = key(state, &name);
            let generation = self.lifecycle_generation(state, &name, owner)?;
            let child = self.lifecycle_child(state, &name, owner)?;
            let (running, pid) = if let Some(handle) = child {
                let code = self.lifecycle_poll_child(state, &name, owner, handle)?;
                let owned = self.children.get(&k).ok_or(STALE)?;
                if code.is_none() && owned.active {
                    let pid = owned.child.pid();
                    pids.insert(pid);
                    (true, Some(pid))
                } else {
                    (false, None)
                }
            } else {
                (false, None)
            };
            rows.push(json!({"name":name,"state":if running{"Running"}else{"Stopped"},"pid":pid,"generation":generation,"busy":self.actions.contains_key(&k)}));
        }
        // Sample only the actual owned live processes, pinned by Registry.
        let usage = lyra_runtime_core::vm_usage::sample_pids(&pids);
        for row in &mut rows {
            if let Some(sample) = row["pid"]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .and_then(|pid| usage.get(&pid))
            {
                row["usage"] = json!(sample);
            }
        }
        Ok((
            json!({"ok":true}),
            serde_json::to_vec(&rows).map_err(|_| Error::Invalid)?,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};
    #[test]
    fn stale_receipt_and_failed_resource_cleanup_never_replay() {
        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let mut random = [0u8; 16];
        getrandom::getrandom(&mut random).unwrap();
        let temp = Scratch(
            std::env::temp_dir()
                .canonicalize()
                .unwrap()
                .join(format!("lyra-lifecycle-receipt-{}", crate::hex(&random))),
        );
        let private = |p: &Path| {
            fs::create_dir(p).unwrap();
            fs::set_permissions(p, fs::Permissions::from_mode(0o700)).unwrap();
        };
        private(&temp.0);
        let root = temp.0.join("state");
        let source = temp.0.join("source");
        let home = temp.0.join("home");
        for p in [&root, &source, &home] {
            private(p)
        }
        let state = StateRoot::open(&root, &source, &home).unwrap();
        let name = "lyra-qemu-test";
        let k = key(&state, name);
        let mut registry = Registry::default();
        registry.actions.insert(
            k.clone(),
            Job {
                owner: 5,
                token: 7,
                registration: 1,
                pending: json!([]),
                action: Action::Stop,
                step: Step::Close {
                    generation: 9,
                    code: Some(0),
                },
                error: None,
                start: false,
                retired: None,
            },
        );
        let request = |owner, ticket, generation, event| json!({"op":"vm-lifecycle-advance","id":owner,"name":name,"ticket":ticket,"generation":generation,"event":event});
        for (owner, ticket, generation) in [(6, 7, 9), (5, 8, 9), (5, 7, 10)] {
            assert!(registry
                .lifecycle(
                    &state,
                    owner,
                    &request(owner, ticket, generation, "closed"),
                    "vm-lifecycle-advance"
                )
                .is_err());
            assert!(registry.lifecycle_console_busy(&state, name));
            assert!(matches!(registry.actions[&k].step, Step::Close { .. }));
        }
        let failed = registry
            .lifecycle(
                &state,
                5,
                &request(5, 7, 9, "failed"),
                "vm-lifecycle-advance",
            )
            .unwrap()
            .0;
        assert_eq!(failed["step"], "failed");
        assert!(matches!(registry.actions[&k].step, Step::Uncertain));
        assert!(registry
            .lifecycle(
                &state,
                5,
                &request(5, 7, 9, "closed"),
                "vm-lifecycle-advance"
            )
            .is_err());
        assert!(registry.lifecycle_console_busy(&state, name));
    }
}
