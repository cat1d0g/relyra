//! Fixed ordinary offline bootstrap, owned by the exact published lifecycle
//! and its sole serial resource. No caller path, script, command or network
//! setting. The same native plan/renderer and reviewed guest relay are used.
use super::*;
use crate::{
    owner::{ordinary_registration::BootSeal, vm_store::Hardware},
    release_bundle::relay,
};
use flate2::{write::ZlibEncoder, Compression};
use lyra_runtime_core::{
    console_session::{ConsoleSession, Marker, MarkerResult},
    vm_lifecycle::{
        self, BootstrapIo, BootstrapPlan, Device, MountAsset, RegionOutcome, TrustedPayloads,
    },
};
use sha2::{Digest, Sha256};
use std::{
    io::Write,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, TryRecvError},
        Arc,
    },
    thread::{self, JoinHandle},
};
const STALE: Error = Error::Project("VM bootstrap generation changed");
const MARKER: Error =
    Error::Project("Ubuntu не подтвердила настройку устройств. Повторите запуск VM.");
const SKILL: &str = "0000000000000001";

struct Assets {
    version: String,
    relay: String,
    relay_hash: String,
    service: String,
    service_hash: String,
}
impl Assets {
    fn new(raw: &[u8]) -> Result<Self> {
        let target = HostTarget::current().map_err(Error::Project)?;
        let machine = match target.guest_arch {
            "aarch64" => 183,
            "x86_64" => 62,
            _ => return Err(Error::Invalid),
        };
        lyra_runtime_core::elf::validate(raw, machine, lyra_runtime_core::elf::Role::GuestRelease)
            .map_err(|_| Error::Invalid)?;
        let relay = relay::encoded(raw)?;
        let relay_hash = crate::hex(&Sha256::digest(raw));
        let files = lyra_runtime_core::vm_seed::mount_files(&relay);
        let service = files[1]["content"]
            .as_str()
            .ok_or(Error::Invalid)?
            .as_bytes();
        Ok(Self {
            version: format!("fuse-rust-1-{}", &relay_hash[..16]),
            relay,
            relay_hash,
            service: relay::encode(service),
            service_hash: crate::hex(&Sha256::digest(service)),
        })
    }
}
pub(super) struct Input {
    state: Arc<StateRoot>,
    name: String,
    seal: BootSeal,
    hardware: Hardware,
    port: Option<u16>,
    keys: Vec<String>,
    assets: Option<Assets>,
    mount: Option<Vec<u8>>,
    forward: Option<Vec<u8>>,
    ssh_marker: Option<Vec<u8>>,
}
fn keys_checked(base: &[String], requested: &[String], skills: bool) -> bool {
    requested.len() <= 128
        && requested.starts_with(base)
        && requested
            .iter()
            .all(|k| crate::projects::hex_lower(k, 16, 16))
        && requested
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            == requested.len()
        && if skills {
            requested.last().is_some_and(|k| k == SKILL)
        } else {
            !requested.iter().any(|k| k == SKILL)
        }
}
impl Input {
    fn capture(
        state: &Arc<StateRoot>,
        name: &str,
        seal: BootSeal,
        skills: bool,
        keys: Vec<String>,
        raw: &[u8],
    ) -> Result<Self> {
        let (hardware, port, base) = seal.bootstrap_offline(state, name)?;
        if !keys_checked(&base, &keys, skills) || (base.is_empty() && !skills && !keys.is_empty()) {
            return Err(Error::Invalid);
        }
        let assets = if !base.is_empty() || skills {
            Some(Assets::new(raw)?)
        } else {
            if !raw.is_empty() {
                return Err(Error::Invalid);
            }
            None
        };
        let mount = if assets.is_some() {
            state.marker_read(name, "mount-service")?
        } else {
            None
        };
        let forward = if port.is_some() {
            state.marker_read(name, "ssh-forwarding-version")?
        } else {
            None
        };
        let ssh_marker = if hardware.pending.contains(&Device::Ssh) && port.is_some() {
            state.marker_read(name, "ssh-bootstrap")?
        } else {
            None
        };
        for raw in [&mount, &forward].into_iter().flatten() {
            std::str::from_utf8(raw).map_err(|_| Error::Invalid)?;
        }
        seal.verify(state, name)?;
        Ok(Self {
            state: state.clone(),
            name: name.into(),
            seal,
            hardware,
            port,
            keys,
            assets,
            mount,
            forward,
            ssh_marker,
        })
    }
    fn plan(&self) -> BootstrapPlan {
        BootstrapPlan::new(
            &self.hardware.pending,
            self.port.is_some(),
            self.hardware.bridge,
            self.assets.as_ref().map(|a| a.version.as_str()),
            self.mount
                .as_deref()
                .and_then(|v| std::str::from_utf8(v).ok()),
            self.forward
                .as_deref()
                .and_then(|v| std::str::from_utf8(v).ok()),
        )
    }
}
fn nonce() -> Result<String> {
    let mut raw = [0; 8];
    getrandom::getrandom(&mut raw).map_err(|_| Error::Invalid)?;
    Ok(crate::hex(&raw))
}
fn payload(script: &str) -> Result<String> {
    if script.is_empty() || script.len() > 4 * 1024 * 1024 {
        return Err(Error::Invalid);
    }
    let mut z = ZlibEncoder::new(Vec::new(), Compression::default());
    z.write_all(script.as_bytes())?;
    Ok(relay::encode(&z.finish()?))
}
struct Effects {
    input: Input,
    serial: Arc<ConsoleSession>,
    ssh: Option<local_ssh_read::Identity>,
    mount_token: Option<String>,
    region: Option<(&'static str, Option<Instant>)>,
    cancel: Arc<AtomicBool>,
}
impl Effects {
    fn check(&self) -> Result<()> {
        self.input
            .seal
            .verify(&self.input.state, &self.input.name)?;
        if self.serial.is_closed() || self.cancel.load(Ordering::Acquire) {
            return Err(STALE);
        }
        Ok(())
    }
    fn wait(&self, marker: Marker<'_>, after: u64, seconds: u32) -> Result<MarkerResult> {
        self.check()?;
        let result = self
            .serial
            .wait(
                marker,
                after,
                Instant::now() + Duration::from_secs(u64::from(seconds)),
            )
            .map_err(|_| MARKER)?;
        self.check()?;
        Ok(result)
    }
    fn found(&self, marker: Marker<'_>, after: u64, t: u32) -> Result<()> {
        if self.wait(marker, after, t)? == MarkerResult::Found {
            Ok(())
        } else {
            Err(MARKER)
        }
    }
    fn marker(&self, name: &str, expected: Option<&[u8]>, next: &[u8]) -> Result<()> {
        self.check()?;
        if self
            .input
            .state
            .marker_read(&self.input.name, name)?
            .as_deref()
            != expected
        {
            return Err(STALE);
        }
        self.input
            .state
            .marker_write(&self.input.name, name, next)?;
        self.check()
    }
    fn run(mut self) -> Value {
        let plan = self.input.plan();
        let keys = self.input.keys.clone();
        let result = vm_lifecycle::execute(
            &plan,
            &keys.iter().map(String::as_str).collect::<Vec<_>>(),
            &mut self,
        );
        let (region, deadline) = self.region.map_or((None, None), |(status, end)| {
            (
                Some(status),
                end.map(|e| e.saturating_duration_since(Instant::now()).as_secs_f64()),
            )
        });
        let pending = self
            .input
            .hardware
            .pending
            .iter()
            .map(|d| d.name())
            .collect::<Vec<_>>();
        let mut reply =
            json!({"ok":true,"state":"done","pending":pending,"region":region,"seconds":deadline});
        if let Err(e) = result {
            reply["state"] = json!("failed");
            reply["error"] = json!(e.message());
        }
        reply
    }
}
impl BootstrapIo for Effects {
    type Error = Error;
    fn wait_prompt(&mut self, t: u32) -> Result<()> {
        self.found(Marker::ShellPrompt, 0, t)
    }
    fn transfer(&mut self, plan: &BootstrapPlan) -> Result<u64> {
        self.check()?;
        if plan.pending.contains(&Device::Ssh) {
            let port = self.input.port.ok_or(Error::Invalid)?;
            self.ssh = Some(local_ssh_read::Identity::capture(
                self.input.state.clone(),
                &self.input.name,
                self.input.state.owner_vm_identity(&self.input.name)?,
                port,
            )?);
        }
        if plan.upgrade_mount {
            self.mount_token = Some(nonce()?);
        }
        let assets = self.input.assets.as_ref().filter(|_| plan.upgrade_mount);
        let script = vm_lifecycle::render(
            plan,
            &TrustedPayloads {
                mount_token: self.mount_token.as_deref(),
                relay: assets.map(|a| MountAsset {
                    encoded: &a.relay,
                    sha256: &a.relay_hash,
                }),
                mount_service: assets.map(|a| MountAsset {
                    encoded: &a.service,
                    sha256: &a.service_hash,
                }),
                ssh_public: self.ssh.as_ref().map(|i| i.public()),
                region: Some(&self.input.hardware.region),
                region_online: false,
            },
        )
        .map_err(Error::Project)?;
        let data = payload(&script)?;
        let start = self.serial.transfer_encoded(
            &data,
            &nonce()?,
            Duration::from_secs(120),
            Duration::from_secs(15),
        )?;
        self.check()?;
        Ok(start)
    }
    fn wait_devices(&mut self, a: u64, t: u32) -> Result<()> {
        self.found(Marker::DevicesReady, a, t)
    }
    fn wait_region(&mut self, a: u64, t: u32) -> Result<RegionOutcome> {
        match self.wait(Marker::RegionStatus, a, t)? {
            MarkerResult::Region("READY") => Ok(RegionOutcome::Ready),
            MarkerResult::Region("MISSING") => Ok(RegionOutcome::Missing),
            MarkerResult::Region("INSTALLING") => Ok(RegionOutcome::Installing),
            MarkerResult::Region("ERROR") => Ok(RegionOutcome::Error),
            _ => Err(MARKER),
        }
    }
    fn record_region(&mut self, r: RegionOutcome, t: Option<u32>) -> Result<()> {
        self.region = Some((
            match r {
                RegionOutcome::Ready => "ready",
                RegionOutcome::Missing => "missing",
                RegionOutcome::Installing => "installing",
                RegionOutcome::Error => "error",
            },
            t.map(|s| Instant::now() + Duration::from_secs(u64::from(s))),
        ));
        Ok(())
    }
    fn export_locale(&mut self, selected: bool) -> Result<()> {
        self.check()?;
        let locale = if selected {
            vm_lifecycle::region_preset(&self.input.hardware.region)
                .ok_or(Error::Invalid)?
                .1
        } else {
            "C"
        };
        use lyra_runtime_core::console_session::input_writer::InputWriteOutcome;
        if self.serial.send_owner_bounded(
            &format!("export LANG={locale}.UTF-8 LC_MESSAGES=C.UTF-8\r"),
            Instant::now() + Duration::from_secs(15),
        ) != InputWriteOutcome::Sent
        {
            return Err(Error::Project("Console input not confirmed; do not retry"));
        }
        self.check()
    }
    fn wait_mount(&mut self, a: u64, k: &str, t: u32) -> Result<()> {
        self.found(
            Marker::MountAcknowledgement {
                token: self.mount_token.as_deref().ok_or(Error::Invalid)?,
                key: k,
            },
            a,
            t,
        )
    }
    fn commit_mount(&mut self) -> Result<()> {
        let version = self
            .input
            .assets
            .as_ref()
            .ok_or(Error::Invalid)?
            .version
            .as_bytes();
        self.marker("mount-service", self.input.mount.as_deref(), version)
    }
    fn wait_forward(&mut self, a: u64, t: u32) -> Result<()> {
        self.found(Marker::ForwardReady, a, t)
    }
    fn commit_forward(&mut self) -> Result<()> {
        self.marker(
            "ssh-forwarding-version",
            self.input.forward.as_deref(),
            vm_lifecycle::FORWARD_VERSION.as_bytes(),
        )
    }
    fn wait_ssh_pin(&mut self, a: u64, t: u32) -> Result<String> {
        match self.wait(Marker::SshPin, a, t)? {
            MarkerResult::SshPin(key) => Ok(key),
            _ => Err(MARKER),
        }
    }
    fn pin_ssh(&mut self, key: &str) -> Result<()> {
        self.check()?;
        let identity = self.ssh.as_ref().ok_or(Error::Invalid)?;
        identity.check()?;
        self.input
            .state
            .ssh_pin(&self.input.name, identity.port, key)?;
        self.ssh = Some(identity.after_pin()?);
        self.check()
    }
    fn verify_ssh(&mut self) -> Result<()> {
        self.check()?;
        let mut runner = local_ssh_read::ReadRunner::default();
        let identity = self.ssh.as_ref().ok_or(Error::Invalid)?;
        let mut command = identity.command()?;
        let result = runner.run_cancelled(&mut command, Duration::from_secs(12), &self.cancel);
        // Same fatal uncertainty rule as existing exact-owner read jobs.
        if !runner.ready_to_shutdown() {
            std::process::exit(1)
        }
        if !result?.linux() {
            return Err(Error::Project("Не удалось подтвердить SSH"));
        }
        identity.check()?;
        self.check()
    }
    fn remove_ssh_marker(&mut self) -> Result<()> {
        self.check()?;
        if self
            .input
            .state
            .marker_read(&self.input.name, "ssh-bootstrap")?
            != self.input.ssh_marker
        {
            return Err(STALE);
        }
        self.input
            .state
            .marker_remove(&self.input.name, "ssh-bootstrap")?;
        self.check()
    }
    fn clear_pending(&mut self, done: &[Device]) -> Result<()> {
        self.check()?;
        self.input
            .seal
            .finish_pending(&self.input.state, &self.input.name, done)?;
        self.input.hardware.pending =
            vm_lifecycle::remove_completed(&self.input.hardware.pending, done);
        self.check()
    }
}
pub(super) struct Job {
    thread: JoinHandle<()>,
    result: mpsc::Receiver<Value>,
    cancel: Arc<AtomicBool>,
}
impl Job {
    pub(super) fn start(serial: Arc<ConsoleSession>, input: Input) -> Result<Self> {
        let (send, result) = mpsc::sync_channel(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let thread = thread::Builder::new()
            .name("ordinary-offline-bootstrap".into())
            .spawn(move || {
                let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    Effects {
                        input,
                        serial,
                        ssh: None,
                        mount_token: None,
                        region: None,
                        cancel: flag,
                    }
                    .run()
                }));
                let _ = send.send(match run {
                    Ok(value) => value,
                    Err(_) => std::process::exit(1),
                });
            })?;
        Ok(Self {
            thread,
            result,
            cancel,
        })
    }
    pub(super) fn poll(&self) -> Result<Option<Value>> {
        match self.result.try_recv() {
            Ok(v) => Ok(Some(v)),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => Err(STALE),
        }
    }
    pub(super) fn join(self) {
        self.cancel.store(true, Ordering::Release);
        let end = Instant::now() + Duration::from_secs(20);
        while !self.thread.is_finished() {
            if Instant::now() >= end {
                std::process::exit(1)
            }
            thread::sleep(Duration::from_millis(5));
        }
        if self.thread.join().is_err() {
            std::process::exit(1)
        }
    }
}
impl Registry {
    pub(crate) fn bootstrap_busy(&self, state: &StateRoot, name: &str) -> bool {
        self.children
            .get(&(state.path().to_owned(), name.to_owned()))
            .and_then(|c| c.serial.as_ref())
            .is_some_and(|s| s.bootstrap_busy())
    }
    pub(crate) fn ordinary_bootstrap(
        &mut self,
        state: &Arc<StateRoot>,
        owner: u64,
        h: &Value,
        op: &str,
        body: &[u8],
    ) -> Result<Reply> {
        state.verify()?;
        self.check_guard(state)?;
        let name = text(h, "name")?;
        let ticket = h["ticket"].as_u64().ok_or(Error::Invalid)?;
        let generation = h["generation"].as_u64().ok_or(Error::Invalid)?;
        if !valid_vm_name(name) || !self.bootstrap_admitted(state, name, owner, ticket, generation)
        {
            return Err(STALE);
        }
        let k = (state.path().to_owned(), name.to_owned());
        let child = self
            .children
            .get_mut(&k)
            .filter(|c| {
                c.owner == owner
                    && c.handle == generation
                    && c.active
                    && c.managed
                    && c.ready
                    && !c.failed
                    && c.pending.is_none()
            })
            .ok_or(STALE)?;
        if child.child.poll()?.is_some() {
            return Err(STALE);
        }
        let serial = child.serial.as_mut().ok_or(STALE)?;
        serial.verify(state, name)?;
        if op == "vm-bootstrap-poll" {
            if h.as_object().map_or(0, |v| v.len()) != 5 || !body.is_empty() {
                return Err(Error::Invalid);
            }
            return serial.poll_bootstrap();
        }
        if op != "vm-bootstrap-begin" || h.as_object().map_or(0, |v| v.len()) != 6 {
            return Err(Error::Invalid);
        }
        let keys: Vec<String> =
            serde_json::from_value(h["keys"].clone()).map_err(|_| Error::Invalid)?;
        let generation_ref = self
            .generations
            .get(&k)
            .filter(|g| g.owner == owner && g.handle == generation)
            .ok_or(STALE)?;
        generation_ref.verify_launch(state, name, owner, generation)?;
        let seal = generation_ref.boot_seal().ok_or(STALE)?;
        let registration = self
            .registrations
            .get(&k)
            .filter(|r| r.owner == owner && r.is_ready())
            .ok_or(STALE)?;
        let input = Input::capture(
            state,
            name,
            seal,
            registration.skills_required(),
            keys,
            body,
        )?;
        serial.begin_bootstrap(input)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_order_and_reserved_skill() {
        let base = vec!["a".repeat(16), "b".repeat(16)];
        assert!(keys_checked(&base, &base, false));
        let mut valid = base.clone();
        valid.push("c".repeat(16));
        valid.push(SKILL.into());
        assert!(keys_checked(&base, &valid, true));
        assert!(!keys_checked(&base, &valid, false));
        valid.swap(0, 1);
        assert!(!keys_checked(&base, &valid, true));
        valid.swap(0, 1);
        valid.insert(2, base[0].clone());
        assert!(!keys_checked(&base, &valid, true));
        assert!(!keys_checked(&base, &base, true));
    }
}
