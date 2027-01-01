//! Ordinary owner-approved mount catalog. This carries only mount metadata
//! and stable namespace slots, not roots, file content, access rules, or
//! credentials. Existing LiveShare/SkillMount and worker retain authority.
use crate::{
    namespace::Namespace,
    share::ordinary_file::OrdinaryMount,
    skill_view::{SKILL_KEY, SKILL_NAME},
    unicode::casefold,
};
use serde_json::json;
use std::{
    collections::{HashMap, HashSet},
    io,
    path::Path,
    slice,
    sync::{Arc, Mutex},
};

const MAX: usize = 128;
const BAD_KEY: i32 = -1;
const BAD_NAME: i32 = -2;
const DUP_KEY: i32 = -3;
const DUP_NAME: i32 = -4;
const RESERVED: i32 = -5;
const FULL: i32 = -6;
const BAD_RESOURCE: i32 = -7;

#[derive(Clone)]
struct Row {
    key: [u8; 16],
    name: String,
    folded: String,
    writable: bool,
    namespace: usize,
    ordinary: usize,
    approved: Option<serde_json::Value>,
}

/// Legacy additive route table only. Appending never changes a published
/// slot. The owning worker does not use this raw-pointer snapshot; it takes
/// the state lock after receiving a complete frame and supports retirement.
#[derive(Default)]
pub(crate) struct Route {
    pub(crate) keys: Vec<[u8; 16]>,
    pub(crate) namespaces: Vec<usize>,
}
struct State {
    entries: Vec<Row>,
    // Never reuse a retired wire key within this VM generation.
    retired: HashSet<[u8; 16]>,
    route: Arc<Route>,
    active: bool,
}
pub struct MountCatalog {
    reserve_skill: bool,
    owned_only: bool,
    state: Mutex<State>,
}
impl MountCatalog {
    fn new(reserve_skill: bool) -> Self {
        Self {
            reserve_skill,
            owned_only: false,
            state: Mutex::new(State {
                entries: Vec::new(),
                retired: HashSet::new(),
                route: Arc::default(),
                active: false,
            }),
        }
    }
    pub(crate) fn requires_skill(&self) -> bool {
        self.reserve_skill
    }
    pub(crate) fn new_owned(reserve_skill: bool) -> Self {
        Self {
            owned_only: true,
            ..Self::new(reserve_skill)
        }
    }
    fn validate(
        &self,
        state: &State,
        key: &[u8; 16],
        name: &str,
        skill: bool,
    ) -> Result<String, i32> {
        if !key
            .iter()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
        {
            return Err(BAD_KEY);
        }
        if name.is_empty()
            || name.len() > 255
            || matches!(name, "." | "..")
            || name
                .chars()
                .any(|c| c < ' ' || c == '\u{7f}' || matches!(c, '/' | '\\'))
        {
            return Err(BAD_NAME);
        }
        let folded = casefold(name);
        if state.retired.contains(key) || state.entries.iter().any(|row| row.key == *key) {
            return Err(DUP_KEY);
        }
        if state.entries.iter().any(|row| row.folded == folded) {
            return Err(DUP_NAME);
        }
        if skill {
            if !self.reserve_skill || *key != SKILL_KEY || name != SKILL_NAME {
                return Err(RESERVED);
            }
        } else if self.reserve_skill && (*key == SKILL_KEY || folded == SKILL_NAME) {
            return Err(RESERVED);
        }
        if state.entries.len() + state.retired.len() >= MAX
            || (self.reserve_skill
                && !skill
                && !state.entries.iter().any(|r| r.key == SKILL_KEY)
                && state.entries.len() >= MAX - 1)
        {
            return Err(FULL);
        }
        Ok(folded)
    }
    fn check(&self, key: &[u8; 16], name: &str, skill: bool) -> Result<(), i32> {
        let state = self.state.lock().map_err(|_| BAD_RESOURCE)?;
        self.validate(&state, key, name, skill).map(|_| ())
    }
    fn append(
        &self,
        key: [u8; 16],
        name: &str,
        writable: bool,
        skill: bool,
        ns: *mut Namespace,
    ) -> Result<i32, i32> {
        if self.owned_only {
            return Err(BAD_RESOURCE);
        }
        self.append_resource(key, name, writable, skill, ns, 0, None)
    }
    #[allow(clippy::too_many_arguments)]
    fn append_resource(
        &self,
        key: [u8; 16],
        name: &str,
        writable: bool,
        skill: bool,
        ns: *mut Namespace,
        ordinary: usize,
        approved: Option<serde_json::Value>,
    ) -> Result<i32, i32> {
        let mut state = self.state.lock().map_err(|_| BAD_RESOURCE)?;
        let folded = self.validate(&state, &key, name, skill)?;
        if self.owned_only && !skill && approved.is_none() {
            return Err(BAD_RESOURCE);
        }
        if (skill && (writable || !ns.is_null() || ordinary != 0 || state.active))
            || (!skill
                && (ns.is_null()
                    || (state.active && ordinary == 0)
                    || state.entries.iter().any(|r| {
                        r.namespace == ns as usize || (ordinary != 0 && r.ordinary == ordinary)
                    })))
        {
            return Err(BAD_RESOURCE);
        }
        let slot = state.entries.len() as i32;
        state.entries.push(Row {
            key,
            name: name.into(),
            folded,
            writable,
            namespace: ns as usize,
            ordinary,
            approved,
        });
        Self::publish(&mut state);
        Ok(slot)
    }
    fn publish(state: &mut State) {
        state.route = Arc::new(Route {
            keys: state.entries.iter().map(|r| r.key).collect(),
            namespaces: state.entries.iter().map(|r| r.namespace).collect(),
        });
    }
    fn bind(
        &self,
        key: &[u8; 16],
        ns: *mut Namespace,
        writable: bool,
        ordinary: usize,
    ) -> Result<i32, i32> {
        let mut state = self.state.lock().map_err(|_| BAD_RESOURCE)?;
        if self.owned_only
            || state.active
            || ordinary == 0
            || ns.is_null()
            || state.entries.iter().any(|r| r.ordinary == ordinary)
        {
            return Err(BAD_RESOURCE);
        }
        let slot = state
            .entries
            .iter()
            .position(|r| &r.key == key)
            .ok_or(BAD_KEY)?;
        let row = &mut state.entries[slot];
        if row.namespace != ns as usize || row.writable != writable || row.ordinary != 0 {
            return Err(BAD_RESOURCE);
        }
        row.ordinary = ordinary;
        Self::publish(&mut state);
        Ok(slot as i32)
    }
    /// No legacy ordinary per-frame callback may be reachable after start.
    pub(crate) fn activate(&self, has_skill: bool) -> bool {
        self.activate_inner(has_skill, false)
    }
    pub(crate) fn activate_live(&self, has_skill: bool) -> bool {
        self.owned_only && self.activate_inner(has_skill, true)
    }
    fn activate_inner(&self, has_skill: bool, allow_empty: bool) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        if state.active
            || (!allow_empty && state.entries.is_empty())
            || state.entries.iter().any(|r| {
                if r.namespace == 0 {
                    r.ordinary != 0 || !has_skill
                } else {
                    r.ordinary == 0
                }
            })
            || has_skill != state.entries.iter().any(|r| r.namespace == 0)
        {
            return false;
        }
        state.active = true;
        true
    }
    pub(crate) fn ordinary(&self, key: &[u8; 16]) -> Option<*mut OrdinaryMount> {
        let state = self.state.lock().ok()?;
        state
            .entries
            .iter()
            .find(|r| &r.key == key)
            .and_then(|r| (r.ordinary != 0).then_some(r.ordinary as *mut OrdinaryMount))
    }
    fn slot(&self, key: &[u8; 16]) -> i32 {
        self.state
            .lock()
            .ok()
            .and_then(|state| state.entries.iter().position(|r| &r.key == key))
            .map_or(BAD_KEY, |slot| slot as i32)
    }
    fn rows(&self) -> Option<Vec<u8>> {
        let state = self.state.lock().ok()?;
        let values:Vec<_>=state.entries.iter().map(|r|{let mut v=json!({"key":std::str::from_utf8(&r.key).expect("validated ASCII key"),"name":r.name,"writable":r.writable});if r.approved.as_ref().is_some_and(|a|a["common"]==true){v["common"]=json!(true);}v}).collect();
        serde_json::to_vec(&values).ok()
    }
    pub(crate) unsafe fn append_owned(
        &self,
        key: [u8; 16],
        name: &str,
        raw: &[u8],
        engine: *mut OrdinaryMount,
    ) -> i32 {
        if !self.owned_only {
            return BAD_RESOURCE;
        }
        let Some(mount) = engine.as_ref() else {
            return BAD_RESOURCE;
        };
        let Ok(key_text) = std::str::from_utf8(&key) else {
            return BAD_KEY;
        };
        let Some(row) = mount.approved_row(key_text, name, raw) else {
            return BAD_RESOURCE;
        };
        self.append_resource(
            key,
            name,
            mount.writable(),
            false,
            mount.namespace_ptr(),
            engine as usize,
            Some(row),
        )
        .unwrap_or_else(|e| e)
    }
    pub(crate) fn append_owned_skill(&self) -> i32 {
        if !self.owned_only {
            return BAD_RESOURCE;
        }
        self.append_resource(
            SKILL_KEY,
            SKILL_NAME,
            false,
            true,
            std::ptr::null_mut(),
            0,
            None,
        )
        .unwrap_or_else(|e| e)
    }
    pub(crate) fn owned_rows(&self) -> Option<Vec<serde_json::Value>> {
        let state = self.state.lock().ok()?;
        if !self.owned_only {
            return None;
        }
        state
            .entries
            .iter()
            .filter(|r| r.namespace != 0)
            .map(|r| r.approved.clone())
            .collect()
    }
    pub(crate) fn manifest(&self, username: &str) -> Option<Vec<u8>> {
        let state = self.state.lock().ok()?;
        // Preserve the established public JSON field order, spacing and UTF-8.
        // Never serialize the private approved evidence into this wire message.
        let mut out = format!(
            "{{\"username\": {}, \"shares\": [",
            serde_json::to_string(username).ok()?
        );
        for (i, row) in state.entries.iter().enumerate() {
            if i != 0 {
                out.push_str(", ");
            }
            use std::fmt::Write as _;
            write!(
                out,
                "{{\"key\": {}, \"name\": {}, \"writable\": {}",
                serde_json::to_string(std::str::from_utf8(&row.key).ok()?).ok()?,
                serde_json::to_string(&row.name).ok()?,
                row.writable
            )
            .ok()?;
            if row.approved.as_ref().is_some_and(|v| v["common"] == true) {
                out.push_str(", \"common\": true");
            }
            out.push('}');
        }
        out.push_str("]}");
        (out.len() <= crate::wire::LIMIT).then(|| out.into_bytes())
    }
    /// One owned frame runs while holding this same lock. No owner can
    /// drop a namespace or a handle while a frame is executing, and no
    /// worker holds a raw pointer while waiting for bytes from the guest.
    pub(crate) fn owned_slot(&self, key: &[u8; 16]) -> Option<usize> {
        let state = self.state.lock().ok()?;
        if !self.owned_only || !state.active {
            return None;
        }
        if state.retired.contains(key) {
            return Some(MAX);
        }
        state.entries.iter().position(|row| &row.key == key)
    }
    pub(crate) unsafe fn owned_request(
        &self,
        key: &[u8; 16],
        packet: &mut [u8],
        size: usize,
        skill: *mut crate::skill_fuse::SkillMount,
        live_catalog: bool,
        respond: impl FnOnce(&[u8]) -> io::Result<()>,
    ) -> io::Result<()> {
        let denied = || io::Error::from_raw_os_error(libc::ESTALE);
        let state = self.state.lock().map_err(|_| denied())?;
        if !self.owned_only
            || !state.active
            || packet.len() != crate::wire::LIMIT
            || !(40..=packet.len()).contains(&size)
        {
            return Err(denied());
        }
        let mut d = crate::fuse::decode(&packet[..size]);
        let n = if state.retired.contains(key) {
            // Forget packets never have a FUSE reply; every other request
            // on a previously admitted key returns ESTALE without a handle.
            if matches!(d.op, 2 | 42) {
                0
            } else {
                packet[..4].copy_from_slice(&16u32.to_le_bytes());
                packet[4..8].copy_from_slice(&(-116i32).to_le_bytes());
                packet[8..16].copy_from_slice(&d.unique.to_le_bytes());
                16
            }
        } else {
            let row = state
                .entries
                .iter()
                .find(|row| &row.key == key)
                .ok_or_else(denied)?;
            if row.namespace == 0 {
                skill.as_mut().ok_or_else(denied)?.request(packet, size)?
            } else {
                let ns = (row.namespace as *mut Namespace)
                    .as_mut()
                    .ok_or_else(denied)?;
                if let Some(n) = ns.fast_reply(&d, packet, size) {
                    n
                } else {
                    ns.route(&mut d, &packet[..size]);
                    if d.error != 0 {
                        ns.fast_reply(&d, packet, size).ok_or_else(denied)?
                    } else {
                        (row.ordinary as *mut OrdinaryMount)
                            .as_mut()
                            .ok_or_else(denied)?
                            .request_routed(&d, packet, size)?
                    }
                }
            }
        };
        if live_catalog
            && n >= 16
            && packet[4..8] == [0; 4]
            && matches!(d.op, 14 | 35)
            && key != &SKILL_KEY
        {
            // All live ordinary mounts use FOPEN_DIRECT_IO from the first
            // open/create. Guest page-cache/mmap cannot bypass revocation.
            if n < 32 || n > packet.len() {
                return Err(denied());
            }
            packet[n - 8..n - 4].copy_from_slice(&1u32.to_le_bytes());
        }
        let reply = packet.get(..n).ok_or_else(denied)?;
        // Existing legacy owning sessions remain additive; only the
        // opt-in live path needs the lock across bounded reply delivery.
        if live_catalog {
            respond(reply)
        } else {
            drop(state);
            respond(reply)
        }
    }

    /// Prepare a full ordinary catalog replacement from *owner-approved*
    /// saved rows. Existing wire key meanings are immutable; mode changes,
    /// moves and reuse require a fresh generation (or future fresh wire-key
    /// mapping). Failure while preparing has no effect on the live catalog.
    /// This primitive is not a grant source: the caller must pin the actual
    /// registry, VM generation and approved roots before invoking it.
    pub(crate) unsafe fn replace_owned(
        &self,
        home: &Path,
        expected: &[serde_json::Value],
        desired: &[serde_json::Value],
        apply: bool,
    ) -> io::Result<()> {
        let denied = || io::Error::from_raw_os_error(libc::ESTALE);
        let invalid = || io::Error::from_raw_os_error(libc::EINVAL);
        if !self.owned_only || desired.len() + usize::from(self.reserve_skill) > MAX {
            return Err(invalid());
        }
        let mut old_by_key = HashMap::new();
        for row in expected {
            let key: [u8; 16] = row["key"]
                .as_str()
                .ok_or_else(invalid)?
                .as_bytes()
                .try_into()
                .map_err(|_| invalid())?;
            if old_by_key.insert(key, row).is_some() {
                return Err(invalid());
            }
        }
        let mut fresh = HashMap::new();
        let mut wanted = HashSet::new();
        let mut roots = Vec::new();
        for row in desired {
            let key: [u8; 16] = row["key"]
                .as_str()
                .ok_or_else(invalid)?
                .as_bytes()
                .try_into()
                .map_err(|_| invalid())?;
            if key == SKILL_KEY || !wanted.insert(key) {
                return Err(invalid());
            }
            let root = Path::new(row["path"].as_str().ok_or_else(invalid)?);
            if !root.is_absolute()
                || root.canonicalize()? != root
                || roots
                    .iter()
                    .any(|other: &&Path| other.starts_with(root) || root.starts_with(other))
            {
                return Err(invalid());
            }
            roots.push(root);
            if let Some(old) = old_by_key.get(&key) {
                if *old != row {
                    return Err(denied());
                }
            } else {
                fresh.insert(key, crate::share::owner_plain_mount(row, home)?);
            }
        }
        // The owner never publishes a partial permission update just because
        // a native operation or the guest reply socket is stalled.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        let mut state = loop {
            match self.state.try_lock() {
                Ok(state) => break state,
                Err(std::sync::TryLockError::WouldBlock)
                    if std::time::Instant::now() < deadline =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(5))
                }
                Err(_) => return Err(denied()),
            }
        };
        if !state.active
            || state
                .entries
                .iter()
                .filter_map(|row| row.approved.as_ref())
                .ne(expected.iter())
        {
            return Err(denied());
        }
        // Bound both current slots and permanent tombstones. No stale key
        // can ever reach a later root, policy or resurrected file handle.
        if state.entries.len() + state.retired.len() + fresh.len() > MAX
            || wanted.iter().any(|k| state.retired.contains(k))
        {
            return Err(denied());
        }
        let mut next = State {
            entries: vec![],
            retired: state.retired.clone(),
            route: Arc::default(),
            active: true,
        };
        if let Some(skill) = state.entries.iter().find(|row| row.namespace == 0) {
            next.entries.push(skill.clone());
        }
        for value in desired {
            let key: [u8; 16] = value["key"]
                .as_str()
                .unwrap()
                .as_bytes()
                .try_into()
                .unwrap();
            if let Some(retained) = state.entries.iter().find(|row| row.key == key) {
                self.validate(&next, &key, &retained.name, false)
                    .map_err(|_| denied())?;
                next.entries.push(retained.clone());
            } else {
                let m = fresh.get_mut(&key).ok_or_else(denied)?;
                let name = Path::new(value["path"].as_str().unwrap())
                    .file_name()
                    .and_then(|n| n.to_str())
                    .ok_or_else(invalid)?;
                let folded = self
                    .validate(&next, &key, name, false)
                    .map_err(|_| denied())?;
                let raw = serde_json::to_vec(value).map_err(|_| invalid())?;
                let approved = m
                    .approved_row(value["key"].as_str().unwrap(), name, &raw)
                    .ok_or_else(denied)?;
                next.entries.push(Row {
                    key,
                    name: name.into(),
                    folded,
                    writable: m.writable(),
                    namespace: m.namespace_ptr() as usize,
                    ordinary: &mut **m as *mut OrdinaryMount as usize,
                    approved: Some(approved),
                });
            }
        }
        if !apply {return Ok(());}
        // Deny removed keys, close their handles and discard buffered edits
        // before publication. Validation and allocation completed above.
        let mut failed = false;
        state.entries.retain(|row| {
            if row.namespace == 0 || wanted.contains(&row.key) {
                return true;
            }
            next.retired.insert(row.key);
            let mut engine = Box::from_raw(row.ordinary as *mut OrdinaryMount);
            if engine.reset().is_err() {
                failed = true;
            }
            false
        });
        if failed {
            state.retired = next.retired;
            Self::publish(&mut state);
            return Err(denied()); // never publish fresh grants on partial cleanup
        }
        for (_, engine) in fresh {
            let _ = Box::into_raw(engine);
        }
        Self::publish(&mut next);
        *state = next;
        Ok(())
    }
    /// Exclusive frame worker at a catalog reset/exit, or original owner
    /// after join. Hold the lock across native resource reset; no callback.
    pub(crate) unsafe fn reset_owned(&self) -> bool {
        let Ok(state) = self.state.lock() else {
            return false;
        };
        if !self.owned_only {
            return false;
        }
        let mut ok = true;
        for row in state.entries.iter().filter(|r| r.namespace != 0) {
            ok &= (row.ordinary as *mut OrdinaryMount)
                .as_mut()
                .is_some_and(|m| m.reset().is_ok());
        }
        ok
    }
    /// Called only after confirmed worker join and exact successful reset.
    pub(crate) unsafe fn drop_owned(&self) -> bool {
        let mounts = {
            let Ok(mut state) = self.state.lock() else {
                return false;
            };
            if !self.owned_only {
                return false;
            }
            let rows = std::mem::take(&mut state.entries);
            Self::publish(&mut state);
            rows.into_iter()
                .filter(|r| r.namespace != 0)
                .map(|r| r.ordinary)
                .collect::<Vec<_>>()
        };
        for engine in mounts {
            drop(Box::from_raw(engine as *mut OrdinaryMount));
        }
        true
    }
    pub(crate) fn route(&self) -> Option<Arc<Route>> {
        if self.owned_only {
            return None;
        }
        self.state.lock().ok().map(|s| s.route.clone())
    }
}

unsafe fn parts<'a>(
    key: *const u8,
    key_len: usize,
    name: *const u8,
    name_len: usize,
) -> Result<(&'a [u8; 16], &'a str), i32> {
    if key.is_null() || key_len != 16 {
        return Err(BAD_KEY);
    }
    if name.is_null() || name_len > 255 {
        return Err(BAD_NAME);
    }
    let key = &*key.cast::<[u8; 16]>();
    let name = std::str::from_utf8(slice::from_raw_parts(name, name_len)).map_err(|_| BAD_NAME)?;
    Ok((key, name))
}

#[no_mangle]
pub extern "C" fn lyra_mount_catalog_new(skill: u8) -> *mut MountCatalog {
    if skill > 1 {
        return std::ptr::null_mut();
    }
    Box::into_raw(Box::new(MountCatalog::new(skill != 0)))
}
/// # Safety
/// The owner has joined its only frame worker and no operation borrows this
/// catalog. All namespace/resource pointers were host-owned, never freed here.
#[no_mangle]
pub unsafe extern "C" fn lyra_mount_catalog_drop(ptr: *mut MountCatalog) {
    if ptr.as_ref().is_some_and(|c| !c.owned_only) {
        drop(Box::from_raw(ptr));
    }
}
/// # Safety
/// Live catalog and bounded readable key/name buffers for this call.
#[no_mangle]
pub unsafe extern "C" fn lyra_mount_catalog_check(
    ptr: *const MountCatalog,
    key: *const u8,
    key_len: usize,
    name: *const u8,
    name_len: usize,
    skill: u8,
) -> i32 {
    let Some(catalog) = ptr.as_ref() else {
        return BAD_RESOURCE;
    };
    if skill > 1 {
        return BAD_RESOURCE;
    }
    let (key, name) = match parts(key, key_len, name, name_len) {
        Ok(v) => v,
        Err(e) => return e,
    };
    catalog
        .check(key, name, skill != 0)
        .map_or_else(|e| e, |()| 0)
}
/// # Safety
/// Same buffers as check; namespace stays live until worker join. The
/// adapter publishes its strong resource reference before this append.
#[no_mangle]
pub unsafe extern "C" fn lyra_mount_catalog_append(
    ptr: *const MountCatalog,
    key: *const u8,
    key_len: usize,
    name: *const u8,
    name_len: usize,
    writable: u8,
    skill: u8,
    namespace: *mut Namespace,
) -> i32 {
    let Some(catalog) = ptr.as_ref() else {
        return BAD_RESOURCE;
    };
    if writable > 1 || skill > 1 {
        return BAD_RESOURCE;
    }
    let (key, name) = match parts(key, key_len, name, name_len) {
        Ok(v) => v,
        Err(e) => return e,
    };
    catalog
        .append(*key, name, writable != 0, skill != 0, namespace)
        .unwrap_or_else(|e| e)
}
/// # Safety
/// Exact private owner resource, still unstarted; same namespace and
/// writable policy as its already registered row.
#[no_mangle]
pub unsafe extern "C" fn lyra_mount_catalog_bind_ordinary(
    ptr: *const MountCatalog,
    key: *const u8,
    key_len: usize,
    ordinary: *mut OrdinaryMount,
) -> i32 {
    let (Some(catalog), Some(engine)) = (ptr.as_ref(), ordinary.as_ref()) else {
        return BAD_RESOURCE;
    };
    if key.is_null() || key_len != 16 {
        return BAD_KEY;
    }
    catalog
        .bind(
            &*key.cast::<[u8; 16]>(),
            engine.namespace_ptr(),
            engine.writable(),
            ordinary as usize,
        )
        .unwrap_or_else(|e| e)
}
/// # Safety
/// Exact private owner resource retained before this atomically publishes
/// its new stable namespace and engine slot. No legacy callback window.
#[no_mangle]
pub unsafe extern "C" fn lyra_mount_catalog_append_ordinary(
    ptr: *const MountCatalog,
    key: *const u8,
    key_len: usize,
    name: *const u8,
    name_len: usize,
    writable: u8,
    ordinary: *mut OrdinaryMount,
) -> i32 {
    let (Some(catalog), Some(engine)) = (ptr.as_ref(), ordinary.as_ref()) else {
        return BAD_RESOURCE;
    };
    if writable > 1 || (writable != 0) != engine.writable() {
        return BAD_RESOURCE;
    }
    let (key, name) = match parts(key, key_len, name, name_len) {
        Ok(v) => v,
        Err(e) => return e,
    };
    catalog
        .append_resource(
            *key,
            name,
            writable != 0,
            false,
            engine.namespace_ptr(),
            ordinary as usize,
            None,
        )
        .unwrap_or_else(|e| e)
}
/// # Safety
/// Live catalog and readable key buffer, no namespace access.
#[no_mangle]
pub unsafe extern "C" fn lyra_mount_catalog_slot(
    ptr: *const MountCatalog,
    key: *const u8,
    key_len: usize,
) -> i32 {
    let Some(catalog) = ptr.as_ref() else {
        return BAD_RESOURCE;
    };
    if key.is_null() || key_len != 16 {
        return BAD_KEY;
    }
    catalog.slot(&*key.cast::<[u8; 16]>())
}
/// # Safety
/// Live catalog, bounded writable output buffer. This serializes only mount
/// metadata, never a path, username, identity, or content transformation.
#[no_mangle]
pub unsafe extern "C" fn lyra_mount_catalog_rows(
    ptr: *const MountCatalog,
    out: *mut u8,
    cap: usize,
) -> i32 {
    let Some(catalog) = ptr.as_ref() else {
        return BAD_RESOURCE;
    };
    let Some(rows) = catalog.rows() else {
        return BAD_RESOURCE;
    };
    if out.is_null() || rows.len() > cap || rows.len() > crate::wire::LIMIT {
        return BAD_RESOURCE;
    }
    std::ptr::copy_nonoverlapping(rows.as_ptr(), out, rows.len());
    rows.len() as i32
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_order_unicode_collision_reserved_and_immutable_append() {
        let cat = MountCatalog::new(true);
        let mut first = Namespace::new();
        let mut second = Namespace::new();
        assert_eq!(
            cat.append(*b"0123456789abcdef", "Straße", true, false, &mut first),
            Ok(0)
        );
        let old = cat.route().unwrap();
        assert_eq!(
            cat.append(*b"bbbbbbbbbbbbbbbb", "different", true, false, &mut first),
            Err(BAD_RESOURCE)
        );
        assert_eq!(
            cat.check(b"aaaaaaaaaaaaaaaa", "STRASSE", false),
            Err(DUP_NAME)
        );
        assert_eq!(cat.check(b"0123456789abcdef", "other", false), Err(DUP_KEY));
        assert_eq!(cat.check(&SKILL_KEY, "other", false), Err(RESERVED));
        assert_eq!(
            cat.check(b"aaaaaaaaaaaaaaaa", ".LYRA-SKILLS", false),
            Err(RESERVED)
        );
        assert_eq!(
            cat.append(SKILL_KEY, SKILL_NAME, true, true, std::ptr::null_mut()),
            Err(BAD_RESOURCE)
        );
        assert_eq!(
            cat.append(SKILL_KEY, SKILL_NAME, false, true, std::ptr::null_mut()),
            Ok(1)
        );
        assert_eq!(
            cat.append(*b"aaaaaaaaaaaaaaaa", "second", false, false, &mut second),
            Ok(2)
        );
        assert_eq!(old.keys, [*b"0123456789abcdef"]);
        assert_eq!(
            cat.route().unwrap().keys,
            [*b"0123456789abcdef", SKILL_KEY, *b"aaaaaaaaaaaaaaaa"]
        );
        assert_eq!(cat.slot(b"aaaaaaaaaaaaaaaa"), 2);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&cat.rows().unwrap()).unwrap()[1],
            json!({"key":"0000000000000001","name":SKILL_NAME,"writable":false})
        );
    }
    #[test]
    fn capacity_and_invalid_entries_never_publish() {
        let cat = MountCatalog::new(false);
        let mut ns = Namespace::new();
        assert_eq!(cat.check(b"0123456789ABCDEf", "ok", false), Err(BAD_KEY));
        for name in ["", "..", "a\n", "a/b", "a\\b"] {
            assert_eq!(cat.check(b"0123456789abcdef", name, false), Err(BAD_NAME));
        }
        assert_eq!(
            cat.append(*b"0000000000000001", "ordinary", true, false, &mut ns),
            Ok(0)
        );
        let mut others: Vec<_> = (2..=128).map(|_| Box::new(Namespace::new())).collect();
        for (i, ns) in (2..=128).zip(others.iter_mut()) {
            let key = format!("{i:016x}").as_bytes().try_into().unwrap();
            assert_eq!(
                cat.append(key, &format!("mount{i}"), false, false, &mut **ns),
                Ok(i - 1)
            );
        }
        assert_eq!(cat.check(b"aaaaaaaaaaaaaaaa", "overflow", false), Err(FULL));
        assert_eq!(cat.route().unwrap().keys.len(), 128);
    }
}
