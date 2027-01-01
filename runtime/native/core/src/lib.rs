//! Native runtime core: private VM device plans, stream framing, QMP and file I/O.
//! Owner policy, key generation and filesystem publication remain with the owner.
pub mod access;
mod atomic;
mod bridge;
mod console;
#[cfg(unix)]
#[allow(clippy::missing_safety_doc)]
pub mod console_session;
pub mod elf;
#[cfg(all(unix, feature = "host-share"))]
pub mod file_service_mutation;
#[cfg(all(unix, feature = "host-share"))]
mod file_transport;
#[cfg(all(unix, feature = "host-share"))]
pub use file_transport::file_session::OwnerFileSession;
mod fuse;
#[cfg(all(unix, feature = "host-share"))]
mod git;
#[cfg(all(unix, feature = "host-share"))]
pub use git::{create_owner_worktree, create_registered_worktree, verify_fixture_commit, discover_owner_git_root, initialize_owner_git, owner_worktree_base_supported, owner_git_status};
#[cfg(all(unix, feature = "host-share"))]
mod handle_lifecycle;
#[cfg(all(unix, feature = "host-share"))]
mod handle_lifecycle_ffi;
#[cfg(feature = "host-share")]
pub mod mcp_json;
#[cfg(all(unix, feature = "host-share"))]
mod mcp_stdio;
#[cfg(all(unix, feature = "host-share"))]
mod shell_io;
#[cfg(all(unix, feature = "host-share"))]
mod shell_child;
mod metadata;
#[cfg(all(unix, feature = "host-share"))]
mod mount_catalog;
mod namespace;
mod open_file;
mod probe;
mod qmp;
mod sdk_receipt;
#[cfg(all(unix, feature = "host-share"))]
mod share;
#[cfg(all(unix, feature = "host-share"))]
mod skill_ingest;
#[cfg(all(unix, feature = "host-share"))]
pub use skill_ingest::{
    other_category, owner_directory_copy, owner_main_path, owner_package_path, ArchiveStage,
    DirectoryImport,
};
#[cfg(all(unix, feature = "host-share"))]
pub mod skill_registry_schema;
#[cfg(feature = "host-share")]
pub mod strict_json;
pub mod unicode;
mod vm;
pub mod vm_image;
pub mod vm_lifecycle;
mod vm_lifecycle_ffi;
pub mod vm_network;
#[cfg(feature = "host-share")]
pub mod vm_seed;
pub mod vm_ssh;
pub mod vm_usage;
mod wire;

pub use bridge::{Bridge, OwnerBridgeRead, OwnerBridgeState, BRIDGE_REQUEST_BYTES};
pub use qmp::QmpChild;
pub use vm::{HostTarget, HostVmPlan, VmAction};

use std::mem::ManuallyDrop;
use std::slice;
#[cfg(windows)]
use std::{net::TcpStream as Stream, os::windows::io::FromRawSocket};
#[cfg(unix)]
use std::{os::fd::FromRawFd, os::unix::net::UnixStream as Stream};

#[no_mangle]
pub extern "C" fn lyra_runtime_abi() -> u32 {
    38
}

/// Flush the previous response, serve native-only operations, then return the
/// next request which requires the host authorization/projection adapter.
/// Result: 0 = reset, 1 = catalog poll, 40..=LIMIT = packet size, -1 = closed/error.
///
/// # Safety
/// Caller owns a blocking connected stream socket for this entire call. Key
/// and packet point to disjoint writable buffers of 16 and cap bytes. Reply,
/// when non-null, points to len readable bytes disjoint from those buffers.
/// Allowed points to allowed_len immutable readable bytes (16 per approved key).
/// Namespaces is a same-order array of allowed_len/16 live, exclusively
/// worker-owned namespace pointers, kept alive by the caller for this call.
/// A routed path/target in Decoded is borrowed until the next namespace change.
#[no_mangle]
pub unsafe extern "C" fn lyra_files_next(
    fd: usize,
    reply: *const u8,
    len: usize,
    key: *mut [u8; 16],
    packet: *mut u8,
    cap: usize,
    allowed: *const u8,
    allowed_len: usize,
    namespaces: *const *mut namespace::Namespace,
    decoded: &mut fuse::Decoded,
    raw_read: *const fuse::ReadPlan,
    meta: *const metadata::MetaPlan,
) -> i32 {
    files_next(
        fd,
        reply,
        len,
        key,
        packet,
        cap,
        allowed,
        allowed_len,
        namespaces,
        decoded,
        raw_read,
        meta,
        |_, _, _| None,
    )
}

/// Reserved read-only skill route; no general null-namespace bypass. The
/// skill slot is exactly the one reserved key, caller-owned for this
/// entire call. Every other slot still uses the old native Namespace.
/// # Safety
/// Same stream, buffer and pointer lifetimes as lyra_files_next. The
/// unique SkillMount may not be reset or dropped during this call.
#[cfg(all(unix, feature = "host-share"))]
#[no_mangle]
pub unsafe extern "C" fn lyra_files_next_skill(
    fd: usize,
    reply: *const u8,
    len: usize,
    key: *mut [u8; 16],
    packet: *mut u8,
    cap: usize,
    allowed: *const u8,
    allowed_len: usize,
    namespaces: *const *mut namespace::Namespace,
    decoded: &mut fuse::Decoded,
    raw_read: *const fuse::ReadPlan,
    meta: *const metadata::MetaPlan,
    skill: *mut skill_fuse::SkillMount,
) -> i32 {
    if skill.is_null()
        || allowed.is_null()
        || namespaces.is_null()
        || allowed_len == 0
        || allowed_len > 128 * 16
        || allowed_len & 15 != 0
    {
        return -1;
    }
    let keys = slice::from_raw_parts(allowed.cast::<[u8; 16]>(), allowed_len / 16);
    let table = slice::from_raw_parts(namespaces, allowed_len / 16);
    let mut count = 0;
    for (key, ns) in keys.iter().zip(table) {
        if key == &skill_view::SKILL_KEY {
            count += 1;
            if !ns.is_null() {
                return -1;
            }
        } else if ns.is_null() {
            return -1;
        }
    }
    if count != 1 {
        return -1;
    }
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        files_next(
            fd,
            reply,
            len,
            key,
            packet,
            cap,
            allowed,
            allowed_len,
            namespaces,
            decoded,
            raw_read,
            meta,
            |key, packet, size| {
                if key == &skill_view::SKILL_KEY {
                    Some((*skill).request(packet, size))
                } else {
                    None
                }
            },
        )
    }))
    .unwrap_or(-1)
}

/// Ordinary POSIX catalog-owned exchange. The owner adapter retains the exact
/// project and skill resource objects, and this one worker exclusively borrows
/// their namespace pointers. A dynamic append cannot invalidate a snapshot.
/// # Safety
/// Same stream/buffer lifetimes as `lyra_files_next`; live catalog and skill
/// objects until the worker returns. No catalog drop or Namespace/SkillMount
/// reset on another thread while the exchange is in progress.
#[cfg(all(unix, feature = "host-share"))]
#[no_mangle]
pub unsafe extern "C" fn lyra_files_next_catalog(
    fd: usize, reply: *const u8, len: usize, key: *mut [u8; 16],
    packet: *mut u8, cap: usize, catalog: *const mount_catalog::MountCatalog,
    decoded: &mut fuse::Decoded, raw_read: *const fuse::ReadPlan,
    meta: *const metadata::MetaPlan, skill: *mut skill_fuse::SkillMount,
) -> i32 {
    let Some(catalog)=catalog.as_ref() else {return -1};
    let Some(route)=catalog.route() else {return -1};
    let namespaces:Vec<_>=route.namespaces.iter().map(|&address|address as *mut namespace::Namespace).collect();
    if route.keys.is_empty() || route.keys.len()!=namespaces.len() {return -1}
    let allowed=route.keys.as_ptr().cast::<u8>();
    let allowed_len=route.keys.len()*16;
    if skill.is_null() {
        if namespaces.iter().any(|ns|ns.is_null()) {return -1}
        lyra_files_next(fd,reply,len,key,packet,cap,allowed,allowed_len,namespaces.as_ptr(),decoded,raw_read,meta)
    } else {
        lyra_files_next_skill(fd,reply,len,key,packet,cap,allowed,allowed_len,namespaces.as_ptr(),decoded,raw_read,meta,skill)
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn files_next(
    fd: usize,
    reply: *const u8,
    len: usize,
    key: *mut [u8; 16],
    packet: *mut u8,
    cap: usize,
    allowed: *const u8,
    allowed_len: usize,
    namespaces: *const *mut namespace::Namespace,
    decoded: &mut fuse::Decoded,
    raw_read: *const fuse::ReadPlan,
    meta: *const metadata::MetaPlan,
    mut direct: impl FnMut(&[u8; 16], &mut [u8], usize) -> Option<std::io::Result<usize>>,
) -> i32 {
    if cap != wire::LIMIT
        || len > wire::LIMIT
        || key.is_null()
        || packet.is_null()
        || allowed.is_null()
        || namespaces.is_null()
        || allowed_len == 0
        || allowed_len > 128 * 16
        || allowed_len & 15 != 0
        || (reply.is_null() && len != 0)
    {
        return -1;
    }
    #[cfg(unix)]
    let stream = {
        let Ok(raw) = i32::try_from(fd) else {
            return -1;
        };
        ManuallyDrop::new(Stream::from_raw_fd(raw))
    };
    #[cfg(windows)]
    let stream = ManuallyDrop::new(Stream::from_raw_socket(fd as _));
    // The Rust handle only borrows a socket kept open by Python.
    let mut io = &*stream;
    let packet = slice::from_raw_parts_mut(packet, cap);
    if !raw_read.is_null() {
        let n = fuse::render_read(&*raw_read, packet);
        if wire::send(&mut io, &packet[..n]).is_err() {
            return -1;
        }
    } else if !meta.is_null() {
        let n = metadata::render_wire(&*meta, packet);
        if wire::send(&mut io, &packet[..n]).is_err() {
            return -1;
        }
    } else if !reply.is_null() && wire::send(&mut io, slice::from_raw_parts(reply, len)).is_err() {
        return -1;
    }
    let allowed = slice::from_raw_parts(allowed.cast::<[u8; 16]>(), allowed_len / 16);
    let namespaces = slice::from_raw_parts(namespaces, allowed_len / 16);
    loop {
        let (size, index) = match wire::read(&mut io, &mut *key, packet, allowed) {
            Ok(wire::Request::Catalog(refresh)) => return i32::from(refresh),
            Ok(wire::Request::Packet { size, mount }) => (size, mount),
            Err(_) => return -1,
        };
        if let Some(result) = direct(&*key, packet, size) {
            let Ok(n) = result else {
                return -1;
            };
            if n > packet.len() || wire::send(&mut io, &packet[..n]).is_err() {
                return -1;
            }
            continue;
        }
        let Some(ns) = namespaces[index].as_mut() else {
            return -1;
        };
        *decoded = fuse::decode(&packet[..size]);
        if let Some(n) = ns.fast_reply(decoded, packet, size) {
            if wire::send(&mut io, &packet[..n]).is_err() {
                return -1;
            }
            continue;
        }
        ns.route(decoded, &packet[..size]);
        if decoded.error != 0 {
            let n = ns.fast_reply(decoded, packet, size).unwrap();
            if wire::send(&mut io, &packet[..n]).is_err() {
                return -1;
            }
            continue;
        }
        return size as i32;
    }
}

#[cfg(all(unix, feature = "host-share"))]
pub use share::file_service;

#[cfg(all(unix, feature = "host-share"))]
pub use share::{project_preview, skill_fuse, skill_view};
#[cfg(all(unix, feature = "host-share"))]
mod skill_mount_ffi;

pub use unicode::project_projection;
