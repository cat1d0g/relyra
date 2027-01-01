//! Same-process typed VM lifecycle effects. No state pipe, shell command
//! entrypoint, or externally supplied paths. Owner callbacks are synchronous;
//! pointers are borrowed exclusively for their documented call duration.
use crate::vm_lifecycle::*;
use std::{ffi::c_char, slice, str};

const MAX_PENDING: usize = 1024 * 1024;
const MAX_INPUT: usize = 16 * 1024 * 1024;
const INVALID: i32 = -1;

// Returned messages and the catalog are immutable library-owned C strings.
#[cfg(feature = "host-share")]
#[no_mangle]
pub extern "C" fn lyra_lifecycle_regions() -> *const c_char {
    use std::{ffi::CString, sync::LazyLock};
    static JSON: LazyLock<CString> =
        LazyLock::new(|| CString::new(region_catalog().to_string()).unwrap());
    JSON.as_ptr()
}

/// Legacy hardware.json and fresh settings use different insertion orders.
/// Return only defaults. The decoded object stays with the controller and
/// profile validation still precedes resource and pending-device checks.
///
/// # Safety
/// Caller supplies count readable name spans and keeps all bytes alive.
/// Missing files use flags bit 0, SSH key presence bit 1, bridge bit 2.
/// The returned JSON string is library-owned. Null means invalid shape.
#[cfg(feature = "host-share")]
#[no_mangle]
pub unsafe extern "C" fn lyra_lifecycle_settings_defaults(
    names: *const Span,
    count: usize,
    flags: u8,
) -> *const c_char {
    use serde_json::json;
    use std::{ffi::CString, sync::LazyLock};
    static DEFAULTS: LazyLock<[CString; 5]> = LazyLock::new(|| {
        std::array::from_fn(|i| {
            let defaults = if i == 4 {
                json!({"profile": default_profile(), "cpus": DEFAULT_CPUS, "region": DEFAULT_REGION})
            } else {
                json!({
                    "memory": DEFAULT_MEMORY, "cpus": DEFAULT_CPUS, "region": DEFAULT_REGION,
                    "ssh": i & 1 != 0, "bridge": i & 2 != 0, "pending": [],
                    "profile": default_profile()
                })
            };
            CString::new(defaults.to_string()).unwrap()
        })
    });
    if flags & !7 != 0 {
        return std::ptr::null();
    }
    if flag(flags, 0) && count == 0 {
        return DEFAULTS[usize::from(flags >> 1)].as_ptr();
    }
    if flag(flags, 0) || names.is_null() || !(4..=7).contains(&count) {
        return std::ptr::null();
    }
    let keys = slice::from_raw_parts(names, count).iter().map(|field| {
        bytes(field.ptr, field.len, 7)
            .and_then(|b| str::from_utf8(b).ok())
            .unwrap_or_default()
    });
    if hardware_keys(keys) {
        DEFAULTS[4].as_ptr()
    } else {
        std::ptr::null()
    }
}

/// # Safety
/// Caller supplies count readable name spans. Null denotes a non-list.
/// Empty or non-string elements are invalid. No device is removed or reordered.
#[no_mangle]
pub unsafe extern "C" fn lyra_lifecycle_stored_devices(
    names: *const Span,
    count: usize,
    ssh: bool,
    has_keys: bool,
) -> *const c_char {
    let invalid = c"Invalid VM devices".as_ptr();
    if needs_ssh_keys(ssh, has_keys)
        || names.is_null()
        || count > isize::MAX as usize / std::mem::size_of::<Span>()
    {
        return invalid;
    }
    let devices = slice::from_raw_parts(names, count).iter().map(|field| {
        bytes(field.ptr, field.len, 6)
            .and_then(|b| str::from_utf8(b).ok())
            .unwrap_or_default()
    });
    if stored_devices(devices).is_some() {
        std::ptr::null()
    } else {
        invalid
    }
}

/// # Safety
/// The owner supplies n readable bytes. Non-UTF8 and embedded NULs never match.
#[no_mangle]
pub unsafe extern "C" fn lyra_lifecycle_validate_region(p: *const u8, n: usize) -> *const c_char {
    if bytes(p, n, 64)
        .and_then(|b| str::from_utf8(b).ok())
        .and_then(region_preset)
        .is_some()
    {
        std::ptr::null()
    } else {
        c"Неизвестный регион VM".as_ptr()
    }
}

/// # Safety
/// The owner supplies n readable bytes.
#[no_mangle]
pub unsafe extern "C" fn lyra_lifecycle_valid_name(p: *const u8, n: usize) -> bool {
    bytes(p, n, 64)
        .and_then(|b| str::from_utf8(b).ok())
        .is_some_and(valid_vm_name)
}

#[no_mangle]
pub extern "C" fn lyra_lifecycle_validate_disk(gib: u32) -> *const c_char {
    if valid_disk_size(gib.into()) {
        std::ptr::null()
    } else {
        c"Размер диска должен быть целым числом от 3 до 1024 ГиБ".as_ptr()
    }
}

// Invalid Python integers use zero (never allowed). Device values are
// bool tags 0/1 or an invalid tag. Check resources before device types.
#[no_mangle]
pub extern "C" fn lyra_lifecycle_validate_hardware(
    memory: u32,
    cpus: u32,
    ssh: u8,
    bridge: u8,
) -> *const c_char {
    if let Err(message) = validate_resources(memory, cpus) {
        message.as_ptr()
    } else if ssh > 1 || bridge > 1 {
        c"Недопустимые параметры VM".as_ptr()
    } else {
        std::ptr::null()
    }
}

fn decode_pending(raw: &[u8]) -> Option<Vec<Device>> {
    raw.iter()
        .map(|b| match b {
            b's' => Some(Device::Ssh),
            b'b' => Some(Device::Bridge),
            b'r' => Some(Device::Region),
            _ => None,
        })
        .collect()
}
fn encode_pending(values: &[Device]) -> Vec<u8> {
    values
        .iter()
        .map(|v| match v {
            Device::Ssh => b's',
            Device::Bridge => b'b',
            Device::Region => b'r',
        })
        .collect()
}
unsafe fn bytes<'a>(p: *const u8, n: usize, max: usize) -> Option<&'a [u8]> {
    if n > max || n > 0 && p.is_null() {
        return None;
    }
    Some(if n == 0 {
        &[]
    } else {
        slice::from_raw_parts(p, n)
    })
}
unsafe fn write_bytes(out: *mut u8, cap: usize, data: &[u8]) -> Option<i32> {
    if cap < data.len() || !data.is_empty() && out.is_null() {
        return None;
    }
    if !data.is_empty() {
        std::ptr::copy_nonoverlapping(data.as_ptr(), out, data.len());
    }
    i32::try_from(data.len()).ok()
}
fn flag(f: u8, n: u8) -> bool {
    f & (1 << n) != 0
}

/// # Safety
/// Input is readable for n bytes. The synchronous callback must follow
/// Effect's contract. Ops 0..3 mark, prepare, read the marker and publish.
/// Returns whether to reset region status only after successful publication.
#[no_mangle]
pub unsafe extern "C" fn lyra_lifecycle_configure(
    p: *const u8,
    n: usize,
    flags: u8,
    callback: Option<Effect>,
) -> i32 {
    if flags & !31 != 0 {
        return INVALID;
    }
    let Some(call) = callback else {
        return INVALID;
    };
    let Some(previous) = bytes(p, n, MAX_PENDING).and_then(decode_pending) else {
        return INVALID;
    };
    let update = HardwareUpdate {
        region_changed: flag(flags, 0),
        ssh: flag(flags, 1),
        has_keys: flag(flags, 2),
        bridge: flag(flags, 3),
        was_bridge: flag(flags, 4),
    };
    let io = OwnerEffects { call, locale: "C" };
    let result = update.apply(
        &previous,
        || io.unit(0, 0, 0, &[]),
        || io.unit(1, 0, 0, &[]),
        || io.boolean(2),
        |pending| io.unit(3, 0, 0, &encode_pending(&pending)),
    );
    result.map(i32::from).unwrap_or(-2)
}
/// # Safety
/// Borrowed input/output buffers must be valid and disjoint.
#[no_mangle]
pub unsafe extern "C" fn lyra_lifecycle_clear(
    p: *const u8,
    n: usize,
    done: *const u8,
    dn: usize,
    out: *mut u8,
    cap: usize,
) -> i32 {
    let Some(p) = bytes(p, n, MAX_PENDING).and_then(decode_pending) else {
        return INVALID;
    };
    let Some(done) = bytes(done, dn, MAX_PENDING).and_then(decode_pending) else {
        return INVALID;
    };
    write_bytes(out, cap, &encode_pending(&remove_completed(&p, &done))).unwrap_or(INVALID)
}
/// # Safety
/// Caller provides a synchronous callback valid until return. Ops 0..3
/// read evidence, check the deadline, clear pending and record the status.
/// A failed commit returns false. Unexpected exceptions abort the call.
#[no_mangle]
pub unsafe extern "C" fn lyra_lifecycle_region_poll(
    flags: u8,
    status: u8,
    callback: Option<Effect>,
) -> i32 {
    if flags & !3 != 0 {
        return INVALID;
    }
    let Some(call) = callback else {
        return INVALID;
    };
    let Some(&status) = [
        RegionStatus::Pending,
        RegionStatus::Ready,
        RegionStatus::Missing,
        RegionStatus::Installing,
        RegionStatus::Failed,
        RegionStatus::Error,
        RegionStatus::Other,
    ]
    .get(status as usize) else {
        return INVALID;
    };
    let io = OwnerEffects { call, locale: "C" };
    let result = region_poll(
        flag(flags, 0),
        flag(flags, 1),
        status,
        || match io.effect(0, 0, 0, &[], &mut [])? {
            0 => Ok(LocaleEvidence::None),
            1 => Ok(LocaleEvidence::Ready),
            2 => Ok(LocaleEvidence::Failed),
            _ => Err(()),
        },
        || io.boolean(1),
        || io.boolean(2),
        |value| io.unit(3, 0, value as u32, &[]),
    );
    result.map(|value| value as i32).unwrap_or(-2)
}
/// # Safety
/// Pending bytes are valid for this call. Returned handle belongs exclusively
/// to the caller, which must drop it exactly once (after execute/render).
#[no_mangle]
pub unsafe extern "C" fn lyra_lifecycle_plan_new(
    p: *const u8,
    n: usize,
    flags: u8,
) -> *mut BootstrapPlan {
    if flags & !31 != 0 {
        return std::ptr::null_mut();
    }
    let Some(p) = bytes(p, n, MAX_PENDING).and_then(decode_pending) else {
        return std::ptr::null_mut();
    };
    Box::into_raw(Box::new(BootstrapPlan::new(
        &p,
        flag(flags, 0),
        flag(flags, 1),
        flag(flags, 2).then_some("expected"),
        flag(flags, 3).then_some("expected"),
        flag(flags, 4).then_some(FORWARD_VERSION),
    )))
}
/// # Safety
/// Handle was returned by plan_new and is not borrowed by any active call.
#[no_mangle]
pub unsafe extern "C" fn lyra_lifecycle_plan_drop(p: *mut BootstrapPlan) {
    if !p.is_null() {
        drop(Box::from_raw(p));
    }
}
/// # Safety
/// Handle references an existing plan for the duration of this call.
#[no_mangle]
pub unsafe extern "C" fn lyra_lifecycle_plan_flags(p: *const BootstrapPlan) -> i32 {
    let Some(p) = p.as_ref() else {
        return INVALID;
    };
    i32::from(p.needed())
        | (i32::from(p.upgrade_mount) << 1)
        | (i32::from(p.upgrade_forward) << 2)
        | (i32::from(p.pending.contains(&Device::Ssh)) << 3)
        | (i32::from(p.pending.contains(&Device::Bridge)) << 4)
        | (i32::from(p.pending.contains(&Device::Region)) << 5)
}

#[repr(C)]
pub struct Span {
    ptr: *const u8,
    len: usize,
}

/// # Safety
/// Caller provides three spans (username, hostname and temporary directory)
/// whose bytes remain readable for the call. Only fixed ASCII forms are valid.
#[no_mangle]
pub unsafe extern "C" fn lyra_lifecycle_validate_identity(
    fields: *const [Span; 3],
) -> *const c_char {
    let Some(fields) = fields.as_ref() else {
        return c"Некорректные переменные файлов VM".as_ptr();
    };
    let [user, host, temp] = fields.each_ref().map(|field| {
        bytes(field.ptr, field.len, 64)
            .and_then(|b| str::from_utf8(b).ok())
            .unwrap_or_default()
    });
    match validate_identity(user, host, temp) {
        Ok(()) => std::ptr::null(),
        Err(error) => error.as_ptr(),
    }
}

/// # Safety
/// `plan` is a live shared immutable plan. `inputs` is exactly seven spans
/// (token, relay base64/hash, service base64/hash, public key, fixed region).
/// All spans are valid throughout this call, including data pointed to. The
/// result pointer and length are valid, disjoint writable outputs; if non-null
/// the returned buffer is owned by the caller until render_drop.
#[no_mangle]
pub unsafe extern "C" fn lyra_lifecycle_render(
    plan: *const BootstrapPlan,
    inputs: *const Span,
    count: usize,
    online: u8,
    output: *mut *mut u8,
    len: *mut usize,
) -> i32 {
    let Some(plan) = plan.as_ref() else {
        return INVALID;
    };
    if count != 7 || inputs.is_null() || online > 1 || output.is_null() || len.is_null() {
        return INVALID;
    }
    *output = std::ptr::null_mut();
    *len = 0;
    let limits = [16, MAX_INPUT, 64, MAX_INPUT, 64, 4096, 64];
    let mut v = Vec::with_capacity(7);
    for (s, m) in slice::from_raw_parts(inputs, count).iter().zip(limits) {
        let Some(value) = bytes(s.ptr, s.len, m).and_then(|b| str::from_utf8(b).ok()) else {
            return INVALID;
        };
        v.push(value);
    }
    let some = |n: usize| (!v[n].is_empty()).then_some(v[n]);
    let values = TrustedPayloads {
        mount_token: some(0),
        relay: some(1)
            .zip(some(2))
            .map(|(encoded, sha256)| MountAsset { encoded, sha256 }),
        mount_service: some(3)
            .zip(some(4))
            .map(|(encoded, sha256)| MountAsset { encoded, sha256 }),
        ssh_public: some(5),
        region: some(6),
        region_online: online == 1,
    };
    let Ok(data) = render(plan, &values) else {
        return INVALID;
    };
    render_output(data, output, len)
}

/// # Safety
/// Caller supplies count readable spans and separate writable result pointers.
/// Ops 0..3 parse public text, quote a path, render the alias or known_hosts.
/// Return a borrowed error or null on success. Free successful output using
/// render_drop. No private key bytes are required by any of these operations.
#[no_mangle]
pub unsafe extern "C" fn lyra_lifecycle_ssh_text(
    op: u8,
    fields: *const Span,
    count: usize,
    port: u32,
    output: *mut *mut u8,
    len: *mut usize,
) -> *const c_char {
    use crate::vm_ssh;
    let invalid = c"Invalid local SSH request".as_ptr();
    if output.is_null() || len.is_null() {
        return invalid;
    }
    *output = std::ptr::null_mut();
    *len = 0;
    let expected = if op == 2 { 3 } else { 1 };
    if fields.is_null() || count != expected {
        return invalid;
    }
    let fields = slice::from_raw_parts(fields, count);
    let read = |i: usize| {
        let field = &fields[i];
        bytes(field.ptr, field.len, MAX_INPUT).and_then(|b| str::from_utf8(b).ok())
    };
    let valid_port = (1024..=65535).contains(&port);
    let bad_path = c"Unsafe SSH configuration path".as_ptr();
    let data = match op {
        0 => {
            let Some(key) = read(0).and_then(|text| vm_ssh::public_key(text, true)) else {
                return c"Invalid VM SSH public key".as_ptr();
            };
            key
        }
        1 => {
            let Some(path) = read(0).and_then(vm_ssh::quote) else {
                return bad_path;
            };
            path
        }
        2 => {
            let Some(name) = read(0).filter(|s| valid_vm_name(s)) else {
                return c"Invalid SSH alias".as_ptr();
            };
            if !valid_port {
                return c"Invalid local SSH port".as_ptr();
            }
            let Some(config) = read(1).zip(read(2)).and_then(|(identity, known)| {
                vm_ssh::client_config(name, port as u16, identity, known)
            }) else {
                return bad_path;
            };
            config
        }
        3 => {
            if !valid_port {
                return c"Invalid local SSH port".as_ptr();
            }
            let Some(key) = read(0) else {
                return c"Invalid VM SSH public key".as_ptr();
            };
            vm_ssh::known_hosts(port as u16, key)
        }
        _ => return invalid,
    };
    render_output(data, output, len);
    std::ptr::null()
}

/// Fixed metadata only. Never cache serialized key material or relay binaries.
#[cfg(feature = "host-share")]
#[no_mangle]
pub extern "C" fn lyra_lifecycle_seed_assets() -> *const c_char {
    use crate::vm_seed::{mount_files, NETWORK};
    use std::{ffi::CString, sync::LazyLock};
    static ASSETS: LazyLock<CString> = LazyLock::new(|| {
        let data = serde_json::json!({"mounts": mount_files(""), "network": NETWORK});
        CString::new(data.to_string()).unwrap()
    });
    ASSETS.as_ptr()
}

/// # Safety
/// Caller supplies n readable bytes and separate writable result pointers.
/// Free the returned private user-data buffer exactly once via render_drop.
#[cfg(feature = "host-share")]
#[no_mangle]
pub unsafe extern "C" fn lyra_lifecycle_seed_user_data(
    p: *const u8,
    n: usize,
    output: *mut *mut u8,
    len: *mut usize,
) -> i32 {
    if output.is_null() || len.is_null() {
        return INVALID;
    }
    *output = std::ptr::null_mut();
    *len = 0;
    let Some(data) = bytes(p, n, MAX_INPUT)
        .and_then(|b| crate::strict_json::parse_utf8(b).ok())
        .and_then(|input| crate::vm_seed::user_data(&input, None))
    else {
        return INVALID;
    };
    render_output(data, output, len)
}

unsafe fn render_output(data: String, output: *mut *mut u8, len: *mut usize) -> i32 {
    let boxed = data.into_bytes().into_boxed_slice();
    *len = boxed.len();
    *output = Box::into_raw(boxed) as *mut u8;
    0
}
/// # Safety
/// Pointer and length are exactly the owned buffer from a successful text renderer; never reused.
#[no_mangle]
pub unsafe extern "C" fn lyra_lifecycle_render_drop(p: *mut u8, len: usize) {
    if !p.is_null() {
        drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(p, len)));
    }
}

/// Fixed effect numbers. The callback may only run synchronously on the
/// originating owner thread, must not delete the plan, and returns -1 on any
/// exception. For prompt/devices/mount/forward/pin `argument` is seconds;
/// for record-region it is a typed discriminant. Export-locale supplies bytes. `result`
/// is the transfer cursor, region outcome or number of SSH key bytes.
type Effect = unsafe extern "C" fn(u8, u64, u32, *const u8, usize, *mut u8, usize, *mut u64) -> i32;
struct OwnerEffects {
    call: Effect,
    locale: &'static str,
}
impl OwnerEffects {
    fn effect(
        &self,
        op: u8,
        after: u64,
        arg: u32,
        input: &[u8],
        out: &mut [u8],
    ) -> Result<u64, ()> {
        let mut result = 0;
        let code = unsafe {
            (self.call)(
                op,
                after,
                arg,
                input.as_ptr(),
                input.len(),
                out.as_mut_ptr(),
                out.len(),
                &mut result,
            )
        };
        if code != 0 {
            Err(())
        } else {
            Ok(result)
        }
    }
    fn boolean(&self, op: u8) -> Result<bool, ()> {
        match self.effect(op, 0, 0, &[], &mut [])? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(()),
        }
    }
    fn unit(&self, op: u8, after: u64, arg: u32, input: &[u8]) -> Result<(), ()> {
        self.effect(op, after, arg, input, &mut []).map(|_| ())
    }
}
impl BootstrapIo for OwnerEffects {
    type Error = ();
    fn wait_prompt(&mut self, t: u32) -> Result<(), ()> {
        self.unit(0, 0, t, &[])
    }
    fn transfer(&mut self, _: &BootstrapPlan) -> Result<u64, ()> {
        self.effect(1, 0, 0, &[], &mut [])
    }
    fn wait_devices(&mut self, a: u64, t: u32) -> Result<(), ()> {
        self.unit(2, a, t, &[])
    }
    fn wait_region(&mut self, a: u64, t: u32) -> Result<RegionOutcome, ()> {
        [
            RegionOutcome::Ready,
            RegionOutcome::Missing,
            RegionOutcome::Installing,
            RegionOutcome::Error,
        ]
        .get(self.effect(3, a, t, &[], &mut [])? as usize)
        .copied()
        .ok_or(())
    }
    fn record_region(&mut self, r: RegionOutcome, t: Option<u32>) -> Result<(), ()> {
        let which = match r {
            RegionOutcome::Ready => 0,
            RegionOutcome::Missing => 1,
            RegionOutcome::Installing => 2,
            RegionOutcome::Error => 3,
        };
        self.unit(4, 0, which, &t.unwrap_or(0).to_le_bytes())
    }
    fn export_locale(&mut self, selected: bool) -> Result<(), ()> {
        let locale = if selected { self.locale } else { "C" };
        let command = format!("export LANG={locale}.UTF-8 LC_MESSAGES=C.UTF-8\r");
        self.unit(5, 0, 0, command.as_bytes())
    }
    fn wait_mount(&mut self, a: u64, k: &str, t: u32) -> Result<(), ()> {
        self.unit(6, a, t, k.as_bytes())
    }
    fn commit_mount(&mut self) -> Result<(), ()> {
        self.unit(7, 0, 0, &[])
    }
    fn wait_forward(&mut self, a: u64, t: u32) -> Result<(), ()> {
        self.unit(8, a, t, &[])
    }
    fn commit_forward(&mut self) -> Result<(), ()> {
        self.unit(9, 0, 0, &[])
    }
    fn wait_ssh_pin(&mut self, a: u64, t: u32) -> Result<String, ()> {
        let mut out = [0u8; 512];
        let n = usize::try_from(self.effect(10, a, t, &[], &mut out)?).map_err(|_| ())?;
        str::from_utf8(out.get(..n).ok_or(())?)
            .map(str::to_owned)
            .map_err(|_| ())
    }
    fn pin_ssh(&mut self, k: &str) -> Result<(), ()> {
        self.unit(11, 0, 0, k.as_bytes())
    }
    fn verify_ssh(&mut self) -> Result<(), ()> {
        self.unit(12, 0, 0, &[])
    }
    fn remove_ssh_marker(&mut self) -> Result<(), ()> {
        self.unit(13, 0, 0, &[])
    }
    fn clear_pending(&mut self, d: &[Device]) -> Result<(), ()> {
        self.unit(14, 0, 0, &encode_pending(d))
    }
}
/// # Safety
/// Plan is an immutable live handle. Keys is a flat disjoint 16-byte-per-key
/// buffer. Region is a readable byte span for this call. Valid callback is kept alive throughout this call. It may read the
/// plan synchronously (render), but never drop it or hold borrowed buffers.
#[no_mangle]
pub unsafe extern "C" fn lyra_lifecycle_execute(
    plan: *const BootstrapPlan,
    keys: *const u8,
    n: usize,
    region: *const u8,
    region_len: usize,
    callback: Option<Effect>,
) -> i32 {
    let (Some(plan), Some(call)) = (plan.as_ref(), callback) else {
        return INVALID;
    };
    let Some(keys) = bytes(keys, n, 128 * 16) else {
        return INVALID;
    };
    if !keys.len().is_multiple_of(16) {
        return INVALID;
    }
    let mut names = Vec::new();
    for key in keys.as_chunks::<16>().0 {
        if !key
            .iter()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
        {
            return INVALID;
        }
        names.push(str::from_utf8(key).unwrap());
    }
    let locale = if plan.pending.contains(&Device::Region) {
        let Some((_, locale)) = bytes(region, region_len, 64)
            .and_then(|b| str::from_utf8(b).ok())
            .and_then(region_preset)
        else {
            return INVALID;
        };
        locale
    } else {
        "C"
    };
    match execute(plan, &names, &mut OwnerEffects { call, locale }) {
        Ok(()) => 0,
        Err(()) => -2,
    }
}
