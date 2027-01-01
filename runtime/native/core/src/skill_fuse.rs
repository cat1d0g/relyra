//! Native FUSE dispatch for the reserved, dynamic read-only skill resource
//! mount. The enclosing authorized file-server catalog/transport supplies
//! the already-admitted SkillView; no new listener or path admission here.
//! Unlike ordinary directory snapshots, every READDIR and every READ goes
//! through the live registry checks. Never route this mount through the
//! ordinary raw/projected file mutation service.
use super::skill_view::{SkillAttr, SkillDirectory, SkillFile, SkillView};
use crate::{
    fuse,
    handle_lifecycle::MAX_HANDLES,
    metadata::{self, MetaPlan},
    namespace::{self, Namespace},
    wire,
};
use std::{collections::HashMap, io};

fn err(code: i32) -> io::Error {
    io::Error::from_raw_os_error(code)
}
fn stale() -> io::Error {
    err(libc::ESTALE)
}
fn invalid() -> io::Error {
    err(libc::EINVAL)
}
fn wire_errno(e: io::Error) -> i32 {
    const CODES: &[(i32, i32)] = &[
        (libc::EPERM, 1),
        (libc::ENOENT, 2),
        (libc::EIO, 5),
        (libc::EBADF, 9),
        (libc::EAGAIN, 11),
        (libc::ENOMEM, 12),
        (libc::EACCES, 13),
        (libc::EBUSY, 16),
        (libc::EEXIST, 17),
        (libc::ENOTDIR, 20),
        (libc::EISDIR, 21),
        (libc::EINVAL, 22),
        (libc::EFBIG, 27),
        (libc::ENOSPC, 28),
        (libc::EROFS, 30),
        (libc::ENAMETOOLONG, 36),
        (libc::ENOSYS, 38),
        (libc::ENOTEMPTY, 39),
        (libc::ELOOP, 40),
        (libc::ENOTSUP, 95),
        (libc::EOPNOTSUPP, 95),
        (libc::ESTALE, 116),
    ];
    e.raw_os_error()
        .and_then(|code| CODES.iter().find(|p| p.0 == code).map(|p| p.1))
        .unwrap_or(if e.kind() == io::ErrorKind::InvalidInput {
            22
        } else {
            5
        })
}
fn word(data: &[u8], offset: usize) -> io::Result<u32> {
    Ok(u32::from_le_bytes(
        data.get(offset..offset + 4)
            .ok_or_else(invalid)?
            .try_into()
            .unwrap(),
    ))
}
fn wide(data: &[u8], offset: usize) -> io::Result<u64> {
    Ok(u64::from_le_bytes(
        data.get(offset..offset + 8)
            .ok_or_else(invalid)?
            .try_into()
            .unwrap(),
    ))
}
fn header(out: &mut [u8], unique: u64, code: i32, body: usize) -> usize {
    let n = 16 + body;
    out[..4].copy_from_slice(&(n as u32).to_le_bytes());
    out[4..8].copy_from_slice(&(-code).to_le_bytes());
    out[8..16].copy_from_slice(&unique.to_le_bytes());
    n
}
// Same Python os.fsdecode+surrogateescape ordering as the ordinary native
// service. Retain raw bytes; do not make a lossy spelling a guest path.
fn sort_key(mut bytes: &[u8]) -> Vec<u32> {
    let mut out = Vec::new();
    while !bytes.is_empty() {
        match std::str::from_utf8(bytes) {
            Ok(s) => {
                out.extend(s.chars().map(u32::from));
                break;
            }
            Err(e) => {
                let n = e.valid_up_to();
                out.extend(
                    std::str::from_utf8(&bytes[..n])
                        .unwrap()
                        .chars()
                        .map(u32::from),
                );
                let bad = e.error_len().unwrap_or(bytes.len() - n);
                out.extend(bytes[n..n + bad].iter().map(|b| 0xdc00 + u32::from(*b)));
                bytes = &bytes[n + bad..];
            }
        }
    }
    out
}
enum Handle {
    File(SkillFile),
    Directory(SkillDirectory),
}
pub struct SkillMount {
    view: SkillView,
    namespace: Namespace,
    handles: HashMap<u64, Handle>,
}
impl SkillMount {
    pub fn new(view: SkillView) -> Self {
        Self {
            view,
            namespace: Namespace::new(),
            handles: HashMap::new(),
        }
    }
    pub fn reset(&mut self) {
        // No writes/flush/commit for skill handles. Dropping closes each
        // owned descriptor; a new initial catalog discards old node IDs.
        self.handles.clear();
        self.namespace = Namespace::new();
    }
    fn meta(a: SkillAttr, node: u64, unique: u64, kind: u8, out: &mut [u8]) -> usize {
        let (seconds, nanos) = if a.seconds < 0 {
            (0, 0)
        } else {
            (a.seconds as u64, a.nanos as u32)
        };
        metadata::render_wire(
            &MetaPlan {
                unique,
                node,
                size: a.length,
                seconds,
                nanos,
                host_mode: a.host_mode,
                folder: u8::from(a.folder),
                writable: 0,
                kind,
            },
            out,
        )
    }
    fn opened(&mut self, path: &str, flags: Option<u32>, out: &mut [u8]) -> io::Result<()> {
        if self.handles.len() >= MAX_HANDLES {
            return Err(err(libc::ENOMEM));
        }
        let (h, flags) = if let Some(flags) = flags {
            let file = self.view.open_file(path, flags)?;
            let direct = file.open_flags();
            (Handle::File(file), direct)
        } else {
            (Handle::Directory(self.view.open_directory(path)?), 0)
        };
        let id = self.namespace.allocate().ok_or_else(|| err(libc::ENOMEM))?;
        self.handles.insert(id, h);
        out[..8].copy_from_slice(&id.to_le_bytes());
        out[8..12].copy_from_slice(&flags.to_le_bytes());
        out[12..16].fill(0);
        Ok(())
    }
    fn dirents(&mut self, fh: u64, offset: u64, out: &mut [u8]) -> io::Result<usize> {
        let Some(Handle::Directory(h)) = self.handles.get(&fh) else {
            return Err(stale());
        };
        let mut rows = self.view.directory_names(h)?;
        rows.sort_by_cached_key(|(name, folder)| (sort_key(name), *folder));
        // Reuse the native namespace's existing checked dirent encoding.
        // Never call its static directory registration for this mount.
        let mut encoded = Vec::new();
        for (name, folder) in [(b".".to_vec(), true), (b"..".to_vec(), true)]
            .into_iter()
            .chain(rows)
        {
            encoded.extend_from_slice(&(name.len() as u32).to_le_bytes());
            encoded.push(u8::from(folder));
            encoded.extend_from_slice(&name);
        }
        let n = unsafe {
            namespace::lyra_namespace_dynamic_dir(
                encoded.as_ptr(),
                encoded.len(),
                offset,
                out.as_mut_ptr(),
                out.len(),
            )
        };
        if n < 0 {
            return Err(invalid());
        }
        Ok(n as usize)
    }
    fn dispatch(
        &mut self,
        d: &fuse::Decoded,
        path: &str,
        packet: &mut [u8],
        n: usize,
    ) -> io::Result<usize> {
        let body = match d.op {
            1 => {
                let a = self.view.stat(path)?;
                let node = self
                    .namespace
                    .entry(path)
                    .ok_or_else(|| err(libc::ENOMEM))?;
                return Ok(Self::meta(a, node, d.unique, 2, packet));
            }
            3 => {
                // GETATTR flags/fh layout still checked, but clean
                // read-only attributes are always the current authorized
                // path, never a cached asset or edit-buffer length.
                let _ = word(&packet[40..n], 0)?;
                let _ = wide(&packet[40..n], 8)?;
                let a = self.view.stat(path)?;
                return Ok(Self::meta(a, d.node, d.unique, 1, packet));
            }
            4 | 8 | 9 | 10 | 11 | 12 | 35 | 45 => {
                self.view.allow_write()?;
                unreachable!("read-only skill view")
            }
            14 | 27 => {
                let flags = if d.op == 14 {
                    Some(word(&packet[40..n], 0)?)
                } else {
                    None
                };
                self.opened(path, flags, &mut packet[16..32])?;
                16
            }
            15 => {
                let Some(Handle::File(file)) = self.handles.get(&d.fh) else {
                    return Err(stale());
                };
                let data = self.view.read(file, d.offset, d.size as usize)?;
                packet[16..16 + data.len()].copy_from_slice(&data);
                data.len()
            }
            16 => {
                // The existing file handle is read-only, hence EBADF;
                // stale handle IDs remain stale, not a way to mutate.
                self.handles.get(&d.fh).ok_or_else(stale)?;
                return Err(err(libc::EBADF));
            }
            28 => self.dirents(d.fh, d.offset, &mut packet[16..16 + d.size as usize])?,
            18 | 29 => {
                let fh = wide(&packet[40..n], 0)?;
                let handle = self.handles.get(&fh).ok_or_else(stale)?;
                if !matches!(
                    (d.op, handle),
                    (18, Handle::File(_)) | (29, Handle::Directory(_))
                ) {
                    return Err(err(libc::EBADF));
                }
                self.handles.remove(&fh);
                0
            }
            20 | 25 | 30 => {
                let fh = wide(&packet[40..n], 0)?;
                // Read-only fsync/flush has no hidden state mutation.
                self.handles.get(&fh).ok_or_else(stale)?;
                0
            }
            _ => return Err(err(libc::ENOSYS)),
        };
        Ok(header(packet, d.unique, 0, body))
    }
    pub fn request(&mut self, packet: &mut [u8], size: usize) -> io::Result<usize> {
        if packet.len() != wire::LIMIT || !(40..=wire::LIMIT).contains(&size) {
            return Err(invalid());
        }
        let mut d = fuse::decode(&packet[..size]);
        if let Some(len) = self.namespace.fast_reply(&d, packet, size) {
            return Ok(len);
        }
        self.namespace.route(&mut d, &packet[..size]);
        if let Some(len) = self.namespace.fast_reply(&d, packet, size) {
            return Ok(len);
        }
        // Routed path is namespace-owned UTF-8. Copy before any namespace
        // changes, same lifetime as the existing ordinary mount parser.
        let path = if d.path.is_null() {
            String::new()
        } else {
            std::str::from_utf8(unsafe { std::slice::from_raw_parts(d.path, d.path_len) })
                .expect("namespace UTF-8")
                .to_owned()
        };
        let result = self.dispatch(&d, &path, packet, size);
        Ok(result.unwrap_or_else(|e| header(packet, d.unique, wire_errno(e), 0)))
    }
}
#[cfg(test)]
#[path = "skill_fuse_tests.rs"]
mod tests;
