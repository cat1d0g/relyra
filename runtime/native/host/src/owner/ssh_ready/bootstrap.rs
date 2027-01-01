//! The shared native vm_lifecycle state machine retains effect order. Adapter
//! is strictly SSH-only and intentionally denies mount, bridge, region or
//! generic shell effects. No guest-supplied command or arbitrary local path.
use super::*;
use lyra_runtime_core::{
    console_session::{Marker, MarkerResult},
    vm_lifecycle::{BootstrapIo, RegionOutcome, TrustedPayloads},
};
use std::os::raw::{c_int, c_ulong};

#[link(name = "z")]
extern "C" {
    fn compressBound(source_len: c_ulong) -> c_ulong;
    fn compress2(
        dest: *mut u8,
        dest_len: *mut c_ulong,
        src: *const u8,
        src_len: c_ulong,
        level: c_int,
    ) -> c_int;
}
pub(crate) fn encoded(raw: &str) -> Result<String> {
    // Exact zlib default compression, as old zlib.compress(body); tiny fixed
    // trusted fixed fixture/bootstrap payload. Base64 is canonical and never written to logs.
    if raw.is_empty() || raw.len() > 16 * 1024 {
        return Err(Error::Invalid);
    }
    let mut n = unsafe { compressBound(raw.len() as c_ulong) };
    if n > 32 * 1024 {
        return Err(Error::Invalid);
    }
    let mut v = vec![0; n as usize];
    let rc = unsafe {
        compress2(
            v.as_mut_ptr(),
            &mut n,
            raw.as_ptr(),
            raw.len() as c_ulong,
            -1,
        )
    };
    if rc != 0 || n as usize > v.len() {
        return Err(Error::Invalid);
    }
    v.truncate(n as usize);
    const B: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for x in v.chunks(3) {
        let a = x[0];
        let b = x.get(1).copied().unwrap_or(0);
        let c = x.get(2).copied().unwrap_or(0);
        out.push(B[(a >> 2) as usize] as char);
        out.push(B[((a & 3) << 4 | b >> 4) as usize] as char);
        out.push(if x.len() > 1 {
            B[((b & 15) << 2 | c >> 6) as usize] as char
        } else {
            '='
        });
        out.push(if x.len() > 2 {
            B[(c & 63) as usize] as char
        } else {
            '='
        });
    }
    Ok(out)
}
pub(super) fn run(
    resource: &mut SshResource,
    registry: &mut Registry,
    store: &VmStore,
    h: &DirectHandle,
    console: &ConsoleSession,
) -> Result<()> {
    let forward = resource
        .forward_marker
        .as_deref()
        .map(std::str::from_utf8)
        .transpose()
        .map_err(|_| Error::Invalid)?;
    let plan = BootstrapPlan::new(
        &resource.record.hardware.pending,
        true,
        false,
        None,
        None,
        forward,
    );
    if plan.upgrade_mount || plan.pending.iter().any(|d| *d != Device::Ssh) {
        return Err(Error::Invalid);
    }
    let mut io = Effects {
        r: resource,
        registry,
        store,
        h,
        console,
        observed_pin: None,
        pinned: false,
        verified: false,
        removed: false,
    };
    vm_lifecycle::execute(&plan, &[], &mut io)
}
struct Effects<'a> {
    r: &'a mut SshResource,
    registry: &'a mut Registry,
    store: &'a VmStore,
    h: &'a DirectHandle,
    console: &'a ConsoleSession,
    observed_pin: Option<String>,
    pinned: bool,
    verified: bool,
    removed: bool,
}
impl Effects<'_> {
    fn check(&mut self) -> Result<()> {
        self.r.check(self.registry, self.store, self.h, true)?;
        if self.console.is_closed() {
            return Err(stale());
        }
        Ok(())
    }
    fn wait(&mut self, m: Marker<'_>, after: u64, seconds: u32) -> Result<MarkerResult> {
        self.check()?;
        let answer = self.console.wait(
            m,
            after,
            Instant::now() + Duration::from_secs(u64::from(seconds)),
        )?;
        self.check()?;
        Ok(answer)
    }
}
impl BootstrapIo for Effects<'_> {
    type Error = Error;
    fn wait_prompt(&mut self, timeout: u32) -> Result<()> {
        if self.wait(Marker::ShellPrompt, 0, timeout)? == MarkerResult::Found {
            Ok(())
        } else {
            Err(Error::Invalid)
        }
    }
    fn transfer(&mut self, plan: &BootstrapPlan) -> Result<u64> {
        self.check()?;
        let body = vm_lifecycle::render(
            plan,
            &TrustedPayloads {
                mount_token: None,
                relay: None,
                mount_service: None,
                ssh_public: Some(self.r.identity.public()),
                region: None,
                region_online: false,
            },
        )
        .map_err(Error::Project)?;
        let mut token = [0; 8];
        getrandom::getrandom(&mut token).map_err(|_| Error::Invalid)?;
        let start = self.console.transfer_encoded(
            &encoded(&body)?,
            &crate::hex(&token),
            Duration::from_secs(120),
            Duration::from_secs(15),
        )?;
        self.check()?;
        Ok(start)
    }
    fn wait_devices(&mut self, after: u64, timeout: u32) -> Result<()> {
        if self.wait(Marker::DevicesReady, after, timeout)? == MarkerResult::Found {
            Ok(())
        } else {
            Err(Error::Invalid)
        }
    }
    fn wait_region(&mut self, _: u64, _: u32) -> Result<RegionOutcome> {
        Err(Error::Invalid)
    }
    fn record_region(&mut self, _: RegionOutcome, _: Option<u32>) -> Result<()> {
        Err(Error::Invalid)
    }
    fn export_locale(&mut self, _: bool) -> Result<()> {
        Err(Error::Invalid)
    }
    fn wait_mount(&mut self, _: u64, _: &str, _: u32) -> Result<()> {
        Err(Error::Invalid)
    }
    fn commit_mount(&mut self) -> Result<()> {
        Err(Error::Invalid)
    }
    fn wait_forward(&mut self, after: u64, timeout: u32) -> Result<()> {
        if self.wait(Marker::ForwardReady, after, timeout)? == MarkerResult::Found {
            Ok(())
        } else {
            Err(Error::Invalid)
        }
    }
    fn commit_forward(&mut self) -> Result<()> {
        self.check()?;
        let marker = vm_lifecycle::FORWARD_VERSION.as_bytes();
        self.store
            .state
            .marker_write(&self.r.record.name, "ssh-forwarding-version", marker)?;
        self.r.forward_marker = Some(marker.to_vec());
        self.check()
    }
    fn wait_ssh_pin(&mut self, after: u64, timeout: u32) -> Result<String> {
        match self.wait(Marker::SshPin, after, timeout)? {
            MarkerResult::SshPin(key) => {
                self.observed_pin = Some(key.clone());
                Ok(key)
            }
            _ => Err(Error::Invalid),
        }
    }
    fn pin_ssh(&mut self, key: &str) -> Result<()> {
        self.check()?;
        if self.pinned || self.observed_pin.as_deref() != Some(key) {
            return Err(stale());
        }
        self.store
            .state
            .ssh_pin(&self.r.record.name, self.r.identity.port, key)?;
        // Existing exact native pin publication keeps known hosts and host
        // pub consistent, rollback on failure. Do not remake client identity.
        self.r.identity = self.r.identity.after_pin()?;
        self.pinned = true;
        self.check()
    }
    fn verify_ssh(&mut self) -> Result<()> {
        if !self.pinned || self.verified {
            return Err(stale());
        }
        if !self.r.verify(self.registry, self.store, self.h)? {
            return Err(Error::Project("Не удалось подтвердить SSH"));
        }
        self.verified = true;
        Ok(())
    }
    fn remove_ssh_marker(&mut self) -> Result<()> {
        self.check()?;
        if !self.verified || self.removed {
            return Err(stale());
        }
        self.store
            .state
            .marker_remove(&self.r.record.name, "ssh-bootstrap")?;
        self.r.ssh_marker = None;
        self.r.record.marker = None;
        self.removed = true;
        self.check()
    }
    fn clear_pending(&mut self, done: &[Device]) -> Result<()> {
        self.check()?;
        if !self.removed || done.is_empty() || done.iter().any(|d| *d != Device::Ssh) {
            return Err(stale());
        }
        let mut hardware = self.r.record.hardware.clone();
        hardware.pending = vm_lifecycle::remove_completed(&hardware.pending, done);
        let raw = hardware.persisted();
        self.store.state.owner_vm_compare_write(
            &self.r.record.name,
            "hardware.json",
            self.r.record.raw_hardware.as_deref(),
            &raw,
            self.r.record.dir,
        )?;
        self.r.record.raw_hardware = Some(raw);
        self.r.record.hardware = hardware;
        self.check()
    }
}
#[cfg(test)]
pub(super) fn encode_oracle(raw: &str) -> Result<String> {
    encoded(raw)
}
