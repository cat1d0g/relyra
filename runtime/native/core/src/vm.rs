//! Typed QEMU device plan and boot lifecycle decisions. Callers resolve and
//! authorize private paths, never supply arbitrary device or network options.
use std::ffi::{c_char, CStr};
use std::fmt::Write;
use std::path::Path;
use std::slice;

#[derive(Clone, Copy)]
enum Arch {
    Arm,
    X86,
}
#[derive(Clone, Copy)]
enum Accelerator {
    Hvf,
    Whpx,
    Kvm,
}

impl Arch {
    fn machine(self) -> &'static str {
        match self {
            Self::Arm => "virt",
            Self::X86 => "q35",
        }
    }
}
impl Accelerator {
    fn name(self) -> &'static str {
        match self {
            Self::Hvf => "hvf",
            Self::Whpx => "whpx",
            Self::Kvm => "kvm",
        }
    }
}
#[derive(Clone, Copy)]
struct Target {
    arch: Arch,
    accel: Accelerator,
}
impl Target {
    fn from_id(id: u32) -> Option<Self> {
        Some(Self {
            arch: match id % 2 {
                1 => Arch::Arm,
                _ => Arch::X86,
            },
            accel: match id {
                1 | 2 => Accelerator::Hvf,
                3 | 4 => Accelerator::Whpx,
                5 | 6 => Accelerator::Kvm,
                _ => return None,
            },
        })
    }
}

/// Native host target selector. Negative values distinguish unsupported system/CPU.
#[no_mangle]
pub unsafe extern "C" fn lyra_vm_target(system: *const c_char, machine: *const c_char) -> i32 {
    let Some(system) = arg(system) else { return -1 };
    let Some(machine) = arg(machine) else {
        return -2;
    };
    target_id(system, machine)
}

fn target_id(system: &str, machine: &str) -> i32 {
    let base = match system {
        "Darwin" => 0,
        "Windows" => 2,
        "Linux" => 4,
        _ => return -1,
    };
    base + match machine.to_ascii_lowercase().as_str() {
        "arm64" | "aarch64" => 1,
        "amd64" | "x86_64" => 2,
        _ => return -2,
    }
}

unsafe fn arg<'a>(ptr: *const c_char) -> Option<&'a str> {
    if ptr.is_null() {
        None
    } else {
        CStr::from_ptr(ptr).to_str().ok()
    }
}

#[repr(C)]
pub struct PlanInput {
    target: u32,
    memory: u32,
    cpus: u32,
    network: u32,
    ssh_port: u32,
    fixture_port: u32,
    files: u32,
    bridge: u32,
    binary: *const c_char,
    disk: *const c_char,
    firmware: *const c_char,
    seed: *const c_char,
    serial_log: *const c_char,
    console: *const c_char,
}

struct Plan<'a> {
    target: Target,
    memory: u32,
    cpus: u32,
    network: u32,
    ssh_port: u32,
    fixture_port: u32,
    files: bool,
    bridge: bool,
    binary: &'a str,
    disk: Option<&'a str>,
    firmware: Option<&'a str>,
    seed: Option<&'a str>,
    serial_log: Option<&'a str>,
    console: Option<&'a str>,
}

/// Typed direct host VM plan, shared with the existing C ABI.
pub struct HostVmPlan<'a> {
    pub binary: &'a str,
    pub disk: &'a str,
    pub firmware: &'a str,
    pub seed: &'a str,
    pub console: &'a str,
    pub memory: u32,
    pub cpus: u32,
    pub network: u32,
    pub ssh_port: u32,
    pub fixture_port: u32,
    pub files: bool,
    pub bridge: bool,
}

/// Native executable callers use the same validated host target/device plan
/// as the temporary Python adapter, without calling the C ABI.
pub struct HostTarget {
    pub guest_arch: &'static str,
    pub cloud_arch: &'static str,
    pub accelerator: &'static str,
    pub machine: &'static str,
    id: u32,
}

impl HostTarget {
    pub fn current() -> Result<Self, &'static str> {
        let system = match std::env::consts::OS {
            "macos" => "Darwin",
            "windows" => "Windows",
            "linux" => "Linux",
            _ => return Err("Unsupported host platform"),
        };
        Self::from_platform(system, std::env::consts::ARCH)
    }
    /// Existing platform selector reused by metadata-only launch capability reporting.
    pub fn from_platform(system: &str, machine: &str) -> Result<Self, &'static str> {
        let id = target_id(system, machine);
        if id == -1 {
            return Err("Unsupported host platform");
        }
        let target = Target::from_id(id as u32).ok_or("Unsupported host CPU")?;
        let (guest_arch, cloud_arch) = match target.arch {
            Arch::Arm => ("aarch64", "arm64"),
            Arch::X86 => ("x86_64", "amd64"),
        };
        Ok(Self {
            guest_arch,
            cloud_arch,
            accelerator: target.accel.name(),
            machine: target.arch.machine(),
            id: id as u32,
        })
    }
    pub fn launch_args(&self, input: HostVmPlan<'_>) -> Result<Vec<String>, i32> {
        Plan {
            target: Target::from_id(self.id).ok_or(-1)?,
            binary: input.binary,
            disk: Some(input.disk),
            firmware: Some(input.firmware),
            seed: Some(input.seed),
            console: Some(input.console),
            serial_log: None,
            memory: input.memory,
            cpus: input.cpus,
            network: input.network,
            ssh_port: input.ssh_port,
            fixture_port: input.fixture_port,
            files: input.files,
            bridge: input.bridge,
        }
        .args()
    }
    pub fn smoke_args(&self, binary: &str) -> Result<Vec<String>, i32> {
        Plan {
            target: Target::from_id(self.id).ok_or(-1)?,
            memory: 128,
            cpus: 1,
            network: 0,
            ssh_port: 0,
            fixture_port: 0,
            files: false,
            bridge: false,
            binary,
            disk: None,
            firmware: None,
            seed: None,
            serial_log: None,
            console: None,
        }
        .args()
    }

    /// Create only the first isolated adapter, with the CPU paused. Reuse
    /// the device definition of a clean boot, without any guest storage.
    pub fn nic_probe_args(&self, binary: &str) -> Result<Vec<String>, i32> {
        let mut args = self.smoke_args(binary)?;
        args.extend(network_args(1, 0, 0, true, None).ok_or(-4)?);
        Ok(args)
    }
}

// JSON string quoting is deliberately limited to strings. Block driver, node
// names and booleans are fixed constants, not parsed from arbitrary metadata.
fn json_string(value: &str) -> String {
    let mut result = String::from("\"");
    for ch in value.chars() {
        match ch {
            '"' => result.push_str("\\\""),
            '\\' => result.push_str("\\\\"),
            c if c <= '\u{001f}' || !c.is_ascii() => {
                let mut units = [0; 2];
                for unit in c.encode_utf16(&mut units) {
                    write!(&mut result, "\\u{unit:04x}").unwrap();
                }
            }
            c => result.push(c),
        }
    }
    result.push('"');
    result
}

fn pair(args: &mut Vec<String>, option: &str, value: impl Into<String>) {
    args.push(option.into());
    args.push(value.into());
}
fn socket_device(args: &mut Vec<String>, id: &str, path: &str) {
    // QEMU's key=value parser treats a doubled comma as one literal comma.
    pair(
        args,
        "-chardev",
        format!(
            "socket,id={id},path={},server=on,wait=off",
            path.replace(',', ",,")
        ),
    );
}
fn network_args(
    mode: u32,
    ssh: u32,
    fixture: u32,
    seeded: bool,
    gateway: Option<&str>,
) -> Option<Vec<String>> {
    if !(ssh == 0 || (1024..=65535).contains(&ssh)) || fixture > 65535 {
        return None;
    }
    let restricted =
        "user,id=isolated,restrict=on,ipv6=off,net=192.0.2.0/24,host=192.0.2.1,dns=192.0.2.3";
    let mut net = match mode {
        // Bare plan for smoke and the separate disposable network lab.
        0 if ssh == 0 && fixture == 0 => return Some(vec![]),
        1 if fixture == 0 => {
            if ssh != 0 {
                restricted.into()
            } else if seeded {
                "hubport,id=isolated,hubid=0".into()
            } else {
                return Some(vec![]);
            }
        }
        2 if fixture != 0 => format!(
            "{restricted},guestfwd=tcp:192.0.2.100:3128-cmd:/usr/bin/nc -w 8 127.0.0.1 {fixture}"
        ),
        3 if fixture == 0 => format!(
            "stream,id=isolated,server=off,addr.type=unix,addr.path={}",
            gateway?.replace(',', ",,")
        ),
        _ => return None,
    };
    if ssh != 0 && mode != 3 {
        write!(&mut net, ",hostfwd=tcp:127.0.0.1:{ssh}-192.0.2.2:22").ok()?;
    }
    Some(vec![
        "-netdev".into(),
        net,
        "-device".into(),
        "virtio-net-pci,netdev=isolated".into(),
    ])
}

impl Plan<'_> {
    fn args(&self) -> Result<Vec<String>, i32> {
        if !(128..=8192).contains(&self.memory) || !(1..=8).contains(&self.cpus) {
            return Err(-2);
        }
        if self.binary.is_empty() || self.console.is_some() && self.serial_log.is_some() {
            return Err(-3);
        }
        if (self.files || self.bridge || self.network == 3) && self.console.is_none() {
            return Err(-3);
        }
        let siblings = self.console.map(Path::new).and_then(Path::parent);
        let mut args = vec![self.binary.into()];
        pair(&mut args, "-machine", self.target.arch.machine());
        pair(&mut args, "-accel", self.target.accel.name());
        if !matches!(self.target.accel, Accelerator::Whpx) {
            pair(&mut args, "-cpu", "host");
        }
        pair(&mut args, "-m", self.memory.to_string());
        pair(&mut args, "-smp", self.cpus.to_string());
        args.extend(["-display", "none", "-monitor", "none"].map(String::from));
        let serial = if self.console.is_some() {
            "chardev:lyraconsole".into()
        } else if let Some(log) = self.serial_log {
            format!("file:{log}")
        } else {
            "none".into()
        };
        pair(&mut args, "-serial", serial);
        args.extend(["-nodefaults", "-nic", "none", "-qmp", "stdio", "-S"].map(String::from));
        if let Some(console) = self.console {
            socket_device(&mut args, "lyraconsole", console);
        }
        if let Some(firmware) = self.firmware {
            pair(&mut args, "-bios", firmware);
        }
        if let Some(disk) = self.disk {
            pair(
                &mut args,
                "-blockdev",
                format!(
                    r#"{{"driver":"qcow2","node-name":"rootdisk","discard":"unmap","file":{{"driver":"file","filename":{}}}}}"#,
                    json_string(disk)
                ),
            );
            pair(&mut args, "-device", "virtio-blk-pci,drive=rootdisk");
        }
        if let Some(seed) = self.seed {
            pair(
                &mut args,
                "-blockdev",
                format!(
                    r#"{{"driver":"raw","node-name":"seed","read-only":true,"file":{{"driver":"file","filename":{}}}}}"#,
                    json_string(seed)
                ),
            );
            pair(&mut args, "-device", "virtio-scsi-pci,id=seedscsi");
            pair(&mut args, "-device", "scsi-cd,bus=seedscsi.0,drive=seed");
        }
        if self.files || self.bridge {
            pair(&mut args, "-device", "virtio-serial-pci,id=lyra");
        }
        let sibling = |name| -> Result<String, i32> {
            siblings
                .ok_or(-3)?
                .join(name)
                .into_os_string()
                .into_string()
                .map_err(|_| -3)
        };
        let add_port = |args: &mut Vec<String>, name| -> Result<(), i32> {
            let path = sibling(format!("{name}.sock"))?;
            socket_device(args, &format!("lyra{name}"), &path);
            pair(
                args,
                "-device",
                format!("virtserialport,bus=lyra.0,chardev=lyra{name},name=org.lyra.{name}"),
            );
            Ok(())
        };
        if self.files {
            add_port(&mut args, "files")?;
        }
        let gateway = if self.network == 3 {
            Some(sibling("ethernet.sock".to_owned())?)
        } else {
            None
        };
        args.extend(
            network_args(
                self.network,
                self.ssh_port,
                self.fixture_port,
                self.seed.is_some(),
                gateway.as_deref(),
            )
            .ok_or(-4)?,
        );
        if self.bridge {
            add_port(&mut args, "host")?;
        }
        Ok(args)
    }
}

/// One bounded, NUL-delimited argv. A negative result is an invalid plan or
/// insufficient capacity; no output is written on failure.
#[no_mangle]
pub unsafe extern "C" fn lyra_vm_plan(input: &PlanInput, out: *mut u8, cap: usize) -> i32 {
    let Some(target) = Target::from_id(input.target) else {
        return -1;
    };
    let Some(binary) = arg(input.binary) else {
        return -3;
    };
    // Optional invalid UTF-8 is not an absent path.
    let optional = |p: *const c_char| {
        if p.is_null() {
            Ok(None)
        } else {
            arg(p).map(Some).ok_or(-3)
        }
    };
    let build = || -> Result<Vec<String>, i32> {
        if input.files > 1 || input.bridge > 1 {
            return Err(-3);
        }
        Plan {
            target,
            binary,
            memory: input.memory,
            cpus: input.cpus,
            network: input.network,
            ssh_port: input.ssh_port,
            fixture_port: input.fixture_port,
            files: input.files == 1,
            bridge: input.bridge == 1,
            disk: optional(input.disk)?,
            firmware: optional(input.firmware)?,
            seed: optional(input.seed)?,
            serial_log: optional(input.serial_log)?,
            console: optional(input.console)?,
        }
        .args()
    };
    match build() {
        Ok(args) => pack(args, out, cap),
        Err(error) => error,
    }
}

unsafe fn pack(args: Vec<String>, out: *mut u8, cap: usize) -> i32 {
    let total: usize = args.iter().map(|arg| arg.len() + 1).sum();
    if out.is_null() || total > cap || total > 128 * 1024 {
        return -5;
    }
    let mut out = slice::from_raw_parts_mut(out, total);
    for arg in args {
        let n = arg.len();
        out[..n].copy_from_slice(arg.as_bytes());
        out[n] = 0;
        out = &mut out[n + 1..];
    }
    total as i32
}

#[no_mangle]
pub unsafe extern "C" fn lyra_vm_fixture_network(port: u32, out: *mut u8, cap: usize) -> i32 {
    match network_args(2, 0, port, false, None) {
        Some(args) => pack(args, out, cap),
        None => -4,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VmAction {
    Start,
    Stop,
    Restart,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
enum Effect {
    Observe,
    Shutdown,
    Clear,
    Spawn,
    Bootstrap,
}

impl VmAction {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "start" => Some(Self::Start),
            "stop" => Some(Self::Stop),
            "restart" => Some(Self::Restart),
            _ => None,
        }
    }

    fn run(self, call: &mut impl FnMut(Effect, u32) -> i32) -> Result<(), i32> {
        use Effect::*;
        let running = match call(Observe, 0) {
            0 => false,
            1 => true,
            _ => return Err(-4),
        };
        if self == Self::Start {
            if running {
                return Err(-1);
            }
        } else {
            // A timeout keeps the child and devices owned. Never open its overlay twice.
            if running && call(Shutdown, 60) != 0 {
                return Err(-4);
            }
            if call(Clear, 0) != 0 {
                return Err(-4);
            }
            if !running {
                return Err(-2);
            }
            if self == Self::Stop {
                return Ok(());
            }
        }
        if call(Spawn, 0) != 0 {
            return Err(-4);
        }
        match call(Bootstrap, 0) {
            0 => Ok(()),
            -1 => {
                // Reobserve the newly spawned generation before rolling back.
                Self::Stop.run(call)?;
                Err(-4)
            }
            _ => Err(-4),
        }
    }
}

/// # Safety
/// Name is a terminated C string. The synchronous callback remains valid
/// throughout this invocation and must contain all foreign exceptions.
#[no_mangle]
pub unsafe extern "C" fn lyra_vm_transition(
    name: *const c_char,
    effect: Option<extern "C" fn(u8, u32) -> i32>,
) -> i32 {
    let (Some(action), Some(effect)) = (unsafe { arg(name) }.and_then(VmAction::parse), effect)
    else {
        return -3;
    };
    action
        .run(&mut |op, timeout| effect(op as u8, timeout))
        .err()
        .unwrap_or(0)
}

/// Inspect the bounded serial tail in one pass. Keys required to supersede a
/// failed mount attempt precede optional dynamic worktree keys. The output is
/// the exact keys acknowledged since the last failure (or in the whole tail).
/// Bit 0: guest-ready marker; bit 1: failure without all fresh required ACKs.
#[no_mangle]
pub unsafe extern "C" fn lyra_vm_evidence(
    tail: *const u8,
    len: usize,
    keys: *const u8,
    count: usize,
    required: usize,
    monitor_failures: u8,
    out: *mut u8,
) -> i32 {
    if len > 1024 * 1024
        || count > 128
        || required > count
        || tail.is_null()
        || keys.is_null()
        || out.is_null()
    {
        return -1;
    }
    evidence(
        slice::from_raw_parts(tail, len),
        slice::from_raw_parts(keys.cast::<[u8; 16]>(), count),
        required,
        monitor_failures != 0,
        slice::from_raw_parts_mut(out, count),
    )
}

// Distinctive anchor bytes make sparse boot markers cheap to find. A tail
// full of those bytes falls back to the bounded whole-substring search.
fn login_ready(tail: &[u8]) -> bool {
    const LOGIN: &[u8] = b"login:";
    let mut cursor = LOGIN.len() - 1;
    let mut attempts = 0;
    while cursor < tail.len() {
        let Some(offset) = crate::probe::find_byte(&tail[cursor..], b':') else {
            return false;
        };
        let end = cursor + offset + 1;
        if &tail[end - LOGIN.len()..end] == LOGIN {
            return true;
        }
        cursor = end;
        attempts += 1;
        if attempts == 64 {
            return crate::probe::contains_whole(
                &tail[cursor.saturating_sub(LOGIN.len() - 1)..],
                LOGIN,
            );
        }
    }
    false
}

fn evidence(
    tail: &[u8],
    keys: &[[u8; 16]],
    required: usize,
    monitor_failures: bool,
    out: &mut [u8],
) -> i32 {
    const ACK: &[u8] = b"LYRA_SHARE_OK_";
    const FAILED: &[u8] = b"LYRA_SHARE_FAILED";
    const READY: &[u8] = b"LYRA_PREVIEW_READY";
    let mut ready = login_ready(tail);
    let mut failed = false;
    let mut cursor = 0;
    out.fill(0);
    let mut misses = 0;
    loop {
        let suffix = &tail[cursor..];
        let offset = if misses >= 64 {
            crate::probe::find_subslice(suffix, b"LYRA_")
        } else {
            crate::probe::find_byte(suffix, b'L')
        };
        let Some(offset) = offset else {
            break;
        };
        cursor += offset;
        let remaining = &tail[cursor..];
        if !remaining.starts_with(b"LYRA_") {
            misses += 1;
            cursor += 1;
            continue;
        }
        if remaining.starts_with(READY) {
            ready = true;
        }
        if monitor_failures && remaining.starts_with(FAILED) {
            failed = true;
            out.fill(0);
        } else if remaining.starts_with(ACK) {
            if let Some(key) = remaining.get(ACK.len()..ACK.len() + 16) {
                for (i, candidate) in keys.iter().enumerate() {
                    if key == candidate {
                        out[i] = 1;
                    }
                }
            }
        }
        cursor += 1;
    }
    i32::from(ready) | (i32::from(failed && out[..required].contains(&0)) << 1)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn target_matrix_and_resources() {
        for id in 1..=6 {
            assert!(Target::from_id(id).is_some());
        }
        for id in [0, 7, u32::MAX] {
            assert!(Target::from_id(id).is_none());
        }
        assert_eq!(json_string("a\"b\\\n😀"), r#""a\"b\\\u000a\ud83d\ude00""#);
        assert!(network_args(1, 1, 0, false, None).is_none());
        assert!(network_args(3, 0, 0, false, None).is_none());
        assert_eq!(
            network_args(0, 0, 0, true, None).unwrap(),
            Vec::<String>::new()
        );
        use Effect::*;
        assert_eq!(VmAction::Start.run(&mut |_, _| 1), Err(-1));
        let mut steps = Vec::new();
        let result = VmAction::Restart.run(&mut |op, timeout| {
            steps.push((op, timeout));
            match op {
                Observe => 1,
                Bootstrap => -1,
                _ => 0,
            }
        });
        assert_eq!(result, Err(-4));
        assert_eq!(
            steps,
            [
                (Observe, 0),
                (Shutdown, 60),
                (Clear, 0),
                (Spawn, 0),
                (Bootstrap, 0),
                (Observe, 0),
                (Shutdown, 60),
                (Clear, 0)
            ]
        );
    }
    #[test]
    fn boot_evidence_requires_fresh_required_mounts() {
        let keys = [*b"aaaaaaaaaaaaaaaa", *b"bbbbbbbbbbbbbbbb"];
        let mut out = [0; 2];
        let tail = b"login: LYRA_SHARE_OK_aaaaaaaaaaaaaaaa LYRA_SHARE_FAILED LYRA_SHARE_OK_bbbbbbbbbbbbbbbb";
        assert_eq!(evidence(tail, &keys, 1, true, &mut out), 3);
        assert_eq!(out, [0, 1]);
        let tail = [tail.as_slice(), b" LYRA_SHARE_OK_aaaaaaaaaaaaaaaa"].concat();
        assert_eq!(evidence(&tail, &keys, 1, true, &mut out), 1);
        assert_eq!(out, [1, 1]);
        assert_eq!(evidence(b"LYRA_SHARE_OK_aaaa", &keys, 0, true, &mut out), 0);
        assert_eq!(out, [0, 0]);
    }
}
