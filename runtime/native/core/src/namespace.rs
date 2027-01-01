//! Per-approved-mount FUSE namespace. Only the host adapter can register
//! nodes or snapshots after visibility checks. No filesystem policy here.
use crate::fuse::Decoded;
use std::{
    collections::HashMap,
    ffi::{c_char, CStr},
    slice,
};

pub struct Namespace {
    paths: HashMap<u64, String>,
    ids: HashMap<String, u64>,
    dirs: HashMap<u64, Vec<Dirent>>,
    next: u64,
    scratch: String,
    target: String,
}

struct Dirent {
    name: Vec<u8>,
    folder: bool,
}

impl Namespace {
    pub(crate) fn new() -> Self {
        Self {
            paths: HashMap::from([(1, String::new())]),
            ids: HashMap::from([(String::new(), 1)]),
            dirs: HashMap::new(),
            next: 2,
            scratch: String::new(),
            target: String::new(),
        }
    }

    pub(crate) fn allocate(&mut self) -> Option<u64> {
        let id = self.next;
        self.next = id.checked_add(1)?;
        Some(id)
    }

    pub(crate) fn entry(&mut self, path: &str) -> Option<u64> {
        if let Some(id) = self.ids.get(path) {
            return Some(*id);
        }
        let id = self.allocate()?;
        self.paths.insert(id, path.into());
        self.ids.insert(path.into(), id);
        Some(id)
    }

    pub(crate) fn moved(&mut self, old: &str, new: Option<&str>) {
        // Remove the destination subtree separately before calling this for
        // a rename. Prefix boundaries are components, never lexical matches.
        let matches: Vec<_> = self
            .ids
            .keys()
            .filter(|path| {
                *path == old || path.strip_prefix(old).is_some_and(|s| s.starts_with('/'))
            })
            .cloned()
            .collect();
        for path in matches {
            let id = self.ids.remove(&path).unwrap();
            self.paths.remove(&id);
            if let Some(new) = new {
                let renamed = format!("{new}{}", &path[old.len()..]);
                // A caller which forgot to invalidate a replaced node must
                // not leave two node ids pointing to the same path.
                if let Some(replaced) = self.ids.insert(renamed.clone(), id) {
                    self.paths.remove(&replaced);
                }
                self.paths.insert(id, renamed);
            }
        }
    }

    pub(crate) fn open_dir(&mut self, raw: &[u8]) -> Option<u64> {
        if self.dirs.len() >= 1024 {
            return None;
        }
        let dir = parse_dir(raw)?;
        let id = self.allocate()?;
        self.dirs.insert(id, dir);
        Some(id)
    }
    pub(crate) fn release_dir(&mut self, id: u64) {
        self.dirs.remove(&id);
    }

    pub fn route(&mut self, decoded: &mut Decoded, packet: &[u8]) {
        if decoded.error != 0
            || matches!(
                decoded.op,
                2 | 42 | 15 | 16 | 28 | 18 | 20 | 25 | 29 | 30 | 17 | 26 | 38
            )
        {
            return;
        }
        let Some(path) = self.paths.get(&decoded.node) else {
            decoded.error = 116;
            return;
        };
        let body = &packet[40..];
        let path = match decoded.op {
            1 | 8 | 9 | 10 | 11 | 35 => {
                let skip = match decoded.op {
                    8 | 35 => 16,
                    9 => 8,
                    _ => 0,
                };
                let Some(name) = body.get(skip..).and_then(component) else {
                    decoded.error = 22;
                    return;
                };
                if matches!(decoded.op, 8 | 9 | 35) {
                    decoded.mode = get32(body, if decoded.op == 35 { 4 } else { 0 });
                    if decoded.op == 35 {
                        decoded.flags = get32(body, 0);
                    }
                }
                join(&mut self.scratch, path, name);
                self.scratch.as_str()
            }
            12 | 45 => {
                let skip = if decoded.op == 45 { 16 } else { 8 };
                let Some(names) = body.get(skip..) else {
                    decoded.error = 22;
                    return;
                };
                let target = u64::from_le_bytes(body[..8].try_into().unwrap());
                let Some(target) = self.paths.get(&target) else {
                    decoded.error = 116;
                    return;
                };
                let Some(split) = names.iter().position(|&b| b == 0) else {
                    decoded.error = 22;
                    return;
                };
                let (Some(src), Some(dst)) =
                    (component(&names[..split]), component(&names[split + 1..]))
                else {
                    decoded.error = 22;
                    return;
                };
                if decoded.op == 45 {
                    decoded.flags = get32(body, 8);
                }
                join(&mut self.scratch, path, src);
                join(&mut self.target, target, dst);
                decoded.target = self.target.as_ptr();
                decoded.target_len = self.target.len();
                self.scratch.as_str()
            }
            _ => path.as_str(),
        };
        decoded.path = path.as_ptr();
        decoded.path_len = path.len();
    }

    pub fn fast_reply(&self, decoded: &Decoded, packet: &mut [u8], n: usize) -> Option<usize> {
        if matches!(decoded.op, 2 | 42) {
            return Some(0);
        }
        if decoded.error != 0 {
            return Some(header(packet, decoded.unique, -decoded.error, 0));
        }
        let body = match decoded.op {
            26 => {
                if n < 56 {
                    return Some(header(packet, decoded.unique, -22, 0));
                }
                let major = get32(packet, 40);
                let minor = get32(packet, 44);
                let flags = get32(packet, 52);
                if major != 7 || minor < 31 {
                    return Some(header(packet, decoded.unique, -22, 0));
                }
                let body = &mut packet[16..80];
                body.fill(0);
                body[0..4].copy_from_slice(&7u32.to_le_bytes());
                body[4..8].copy_from_slice(&31u32.to_le_bytes());
                body[12..16].copy_from_slice(&(flags & (8 | 32 | 4096)).to_le_bytes());
                body[16..18].copy_from_slice(&8u16.to_le_bytes());
                body[18..20].copy_from_slice(&6u16.to_le_bytes());
                body[20..24].copy_from_slice(&131072u32.to_le_bytes());
                body[24..28].copy_from_slice(&1u32.to_le_bytes());
                64
            }
            38 => 0,
            17 => {
                packet[16..96].fill(0);
                for (offset, value) in [(56, 4096u32), (60, 255), (64, 4096)] {
                    packet[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
                }
                80
            }
            28 => {
                let dir = self.dirs.get(&decoded.fh)?;
                dirents(
                    dir,
                    decoded.offset,
                    &mut packet[16..16 + decoded.size as usize],
                )
            }
            _ => return None,
        };
        Some(header(packet, decoded.unique, 0, body))
    }
}

fn component(raw: &[u8]) -> Option<&str> {
    let raw = raw.strip_suffix(&[0]).unwrap_or(raw);
    let name = std::str::from_utf8(raw).ok()?;
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\0']) {
        None
    } else {
        Some(name)
    }
}

fn join(out: &mut String, parent: &str, name: &str) {
    out.clear();
    out.push_str(parent);
    if !parent.is_empty() {
        out.push('/');
    }
    out.push_str(name);
}

fn get32(packet: &[u8], start: usize) -> u32 {
    u32::from_le_bytes(packet[start..start + 4].try_into().unwrap())
}

fn header(packet: &mut [u8], unique: u64, error: i32, body: usize) -> usize {
    let n = 16 + body;
    packet[..4].copy_from_slice(&(n as u32).to_le_bytes());
    packet[4..8].copy_from_slice(&error.to_le_bytes());
    packet[8..16].copy_from_slice(&unique.to_le_bytes());
    n
}

/// The trusted adapter publishes names and directory kinds, not FUSE bytes.
/// The fixed binary encoding includes arbitrary filesystem name bytes.
fn parse_dir(mut raw: &[u8]) -> Option<Vec<Dirent>> {
    let mut entries = Vec::new();
    while !raw.is_empty() {
        let n = u32::from_le_bytes(raw.get(..4)?.try_into().ok()?) as usize;
        let folder = *raw.get(4)?;
        raw = raw.get(5..)?;
        if n == 0 || folder > 1 {
            return None;
        }
        let name = raw.get(..n)?;
        if name.contains(&0) || name.contains(&b'/') {
            return None;
        }
        entries.push(Dirent {
            name: name.to_vec(),
            folder: folder == 1,
        });
        raw = &raw[n..];
    }
    Some(entries)
}

fn dirents(dir: &[Dirent], offset: u64, out: &mut [u8]) -> usize {
    let Ok(start) = usize::try_from(offset) else {
        return 0;
    };
    let Some(entries) = dir.get(start..) else {
        return 0;
    };
    let mut cursor = 0;
    for (i, entry) in entries.iter().enumerate() {
        let len = (24 + entry.name.len() + 7) & !7;
        if len > out.len() - cursor {
            break;
        }
        let row = &mut out[cursor..cursor + len];
        row.fill(0);
        row[8..16].copy_from_slice(&(offset + i as u64 + 1).to_le_bytes());
        row[16..20].copy_from_slice(&(entry.name.len() as u32).to_le_bytes());
        row[20..24].copy_from_slice(&(if entry.folder { 4u32 } else { 8 }).to_le_bytes());
        row[24..24 + entry.name.len()].copy_from_slice(&entry.name);
        cursor += len;
    }
    cursor
}

#[no_mangle]
pub extern "C" fn lyra_namespace_new() -> *mut Namespace {
    Box::into_raw(Box::new(Namespace::new()))
}
#[no_mangle]
pub unsafe extern "C" fn lyra_namespace_drop(ns: *mut Namespace) {
    drop(Box::from_raw(ns));
}
#[no_mangle]
pub extern "C" fn lyra_namespace_reset(ns: &mut Namespace) {
    *ns = Namespace::new();
}
unsafe fn text<'a>(p: *const c_char) -> Option<&'a str> {
    if p.is_null() {
        None
    } else {
        CStr::from_ptr(p).to_str().ok()
    }
}
#[no_mangle]
pub unsafe extern "C" fn lyra_namespace_entry(ns: &mut Namespace, path: *const c_char) -> u64 {
    text(path).and_then(|path| ns.entry(path)).unwrap_or(0)
}
#[no_mangle]
pub extern "C" fn lyra_namespace_alloc(ns: &mut Namespace) -> u64 {
    ns.allocate().unwrap_or(0)
}
#[no_mangle]
pub extern "C" fn lyra_namespace_path(ns: &Namespace, node: u64, out: &mut *const u8) -> i64 {
    match ns.paths.get(&node) {
        Some(path) => {
            *out = path.as_ptr();
            path.len() as i64
        }
        None => -1,
    }
}
#[no_mangle]
pub unsafe extern "C" fn lyra_namespace_move(
    ns: &mut Namespace,
    old: *const c_char,
    new: *const c_char,
) -> i32 {
    let Some(old) = text(old) else {
        return -1;
    };
    if old.is_empty() {
        return -1;
    }
    let new = if new.is_null() {
        None
    } else {
        let Some(new) = text(new) else {
            return -1;
        };
        if new.is_empty() {
            return -1;
        }
        Some(new)
    };
    ns.moved(old, new);
    0
}
#[no_mangle]
pub unsafe extern "C" fn lyra_namespace_dir_open(
    ns: &mut Namespace,
    bytes: *const u8,
    len: usize,
) -> u64 {
    if bytes.is_null() {
        return 0;
    }
    ns.open_dir(slice::from_raw_parts(bytes, len)).unwrap_or(0)
}
#[no_mangle]
pub extern "C" fn lyra_namespace_dir_release(ns: &mut Namespace, id: u64) {
    ns.release_dir(id);
}
#[no_mangle]
pub unsafe extern "C" fn lyra_namespace_dir_read(
    ns: &Namespace,
    id: u64,
    offset: u64,
    out: *mut u8,
    cap: usize,
) -> i32 {
    if out.is_null() || cap > 131072 {
        return -1;
    }
    ns.dirs.get(&id).map_or(-1, |dir| {
        dirents(dir, offset, slice::from_raw_parts_mut(out, cap)) as i32
    })
}
#[no_mangle]
pub unsafe extern "C" fn lyra_namespace_dynamic_dir(
    bytes: *const u8,
    len: usize,
    offset: u64,
    out: *mut u8,
    cap: usize,
) -> i32 {
    if bytes.is_null() || out.is_null() || cap > 131072 {
        return -1;
    }
    parse_dir(slice::from_raw_parts(bytes, len)).map_or(-1, |dir| {
        dirents(&dir, offset, slice::from_raw_parts_mut(out, cap)) as i32
    })
}
#[no_mangle]
pub unsafe extern "C" fn lyra_namespace_route(
    ns: &mut Namespace,
    packet: *const u8,
    len: usize,
    decoded: &mut Decoded,
) {
    if packet.is_null() || !(40..=crate::wire::LIMIT).contains(&len) {
        decoded.error = 22;
        return;
    }
    ns.route(decoded, slice::from_raw_parts(packet, len));
}
#[no_mangle]
pub unsafe extern "C" fn lyra_namespace_reply(
    ns: &Namespace,
    packet: *mut u8,
    len: usize,
    cap: usize,
    decoded: &Decoded,
) -> i32 {
    if packet.is_null() || !(40..=crate::wire::LIMIT).contains(&len) || cap != crate::wire::LIMIT {
        return -1;
    }
    ns.fast_reply(decoded, slice::from_raw_parts_mut(packet, cap), len)
        .map_or(-1, |n| n as i32)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn moves_nodes_by_component_and_invalidates_replaced_destination() {
        let mut ns = Namespace::new();
        let a = ns.entry("dir/a").unwrap();
        let neighbor = ns.entry("directory/a").unwrap();
        let replaced = ns.entry("target/a").unwrap();
        ns.moved("target", None);
        ns.moved("dir", Some("target"));
        assert_eq!(ns.paths[&a], "target/a");
        assert_eq!(ns.paths[&neighbor], "directory/a");
        assert!(!ns.paths.contains_key(&replaced));
        assert_eq!(ns.entry("target/a"), Some(a));
        ns.moved("target", None);
        assert!(ns.entry("target/a").unwrap() > replaced);
    }
    #[test]
    fn directory_records_are_exact_and_offset_bounded() {
        let entries = [
            Dirent {
                name: b".".to_vec(),
                folder: true,
            },
            Dirent {
                name: b"filename".to_vec(),
                folder: false,
            },
        ];
        let mut out = [0u8; 64];
        assert_eq!(dirents(&entries, 0, &mut out), 64);
        assert_eq!(&out[8..16], &1u64.to_le_bytes());
        assert_eq!(&out[20..24], &4u32.to_le_bytes());
        assert_eq!(&out[56..64], b"filename");
        assert_eq!(dirents(&entries, 1, &mut out[..31]), 0);
        assert_eq!(dirents(&entries, u64::MAX, &mut out), 0);
    }
}
