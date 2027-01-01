//! Ordinary local VM file-stream resource. Rust owns the connection, worker,
//! wire exchange and shutdown/join. Existing host callbacks still own the
//! exact authorization/projection and stable namespace/skill resources.
//! No new file operation, visibility rule, endpoint or guest authority.
use crate::{
    fuse::{Decoded, ReadPlan},
    metadata::MetaPlan,
    mount_catalog::MountCatalog,
    skill_fuse::SkillMount,
    wire,
};
#[path = "file_session.rs"]
pub(crate) mod file_session;
use std::{
    ffi::OsStr,
    fs, io,
    net::Shutdown,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{FileTypeExt, MetadataExt},
            net::UnixStream,
        },
    },
    path::Path,
    ptr, slice,
    sync::Mutex,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
fn invalid() -> io::Error {
    io::ErrorKind::InvalidInput.into()
}
fn denied() -> io::Error {
    io::Error::other("File transport peer changed")
}
fn id(md: &fs::Metadata) -> (u64, u64) {
    (md.dev(), md.ino())
}
fn private_dir(path: &Path) -> io::Result<(u64, u64)> {
    let md = fs::symlink_metadata(path)?;
    if !md.is_dir() || md.uid() != unsafe { libc::geteuid() } || md.mode() & 0o077 != 0 {
        return Err(denied());
    }
    Ok(id(&md))
}
fn socket_id(path: &Path) -> io::Result<(u64, u64)> {
    let md = fs::symlink_metadata(path)?;
    if !md.file_type().is_socket() || md.uid() != unsafe { libc::geteuid() } {
        return Err(denied());
    }
    Ok(id(&md))
}
fn exact_peer(sock: &UnixStream, pid: u32) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        let mut actual: libc::pid_t = 0;
        let mut len = std::mem::size_of::<libc::pid_t>() as libc::socklen_t;
        let (mut uid, mut gid) = (0, 0);
        if unsafe {
            libc::getsockopt(
                sock.as_raw_fd(),
                libc::SOL_LOCAL,
                libc::LOCAL_PEERPID,
                (&mut actual as *mut libc::pid_t).cast(),
                &mut len,
            )
        } != 0
            || len as usize != std::mem::size_of::<libc::pid_t>()
            || unsafe { libc::getpeereid(sock.as_raw_fd(), &mut uid, &mut gid) } != 0
            || u32::try_from(actual).ok() != Some(pid)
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
                sock.as_raw_fd(),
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
        if u32::try_from(creds.pid).ok() != Some(pid) || creds.uid != unsafe { libc::geteuid() } {
            return Err(denied());
        }
        Ok(())
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (sock, pid);
        Err(denied())
    }
}
fn connect(path: &Path, pid: u32) -> io::Result<UnixStream> {
    let pinned = if pid != 0 {
        // Only the already reserved ordinary generation's fixed local leaf.
        let parent = path.parent().ok_or_else(denied)?;
        let leaf = parent
            .file_name()
            .and_then(OsStr::to_str)
            .and_then(|s| s.strip_prefix("lyra-qc-"))
            .ok_or_else(denied)?;
        if path.file_name() != Some(OsStr::new("files.sock"))
            || parent.parent() != Some(Path::new("/tmp"))
            || leaf.len() != 24
            || !leaf
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
        {
            return Err(denied());
        }
        let physical = Path::new("/tmp")
            .canonicalize()?
            .join(parent.file_name().ok_or_else(denied)?);
        if parent.canonicalize()? != physical {
            return Err(denied());
        }
        Some((parent, physical, private_dir(parent)?))
    } else {
        None
    }; // existing explicitly local source/standalone fixture transport
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        let expected = if let Some((parent, physical, identity)) = &pinned {
            if private_dir(parent)? != *identity || parent.canonicalize()? != *physical {
                return Err(denied());
            }
            match socket_id(path) {
                Ok(id) => Some(id),
                Err(e) if e.kind() == io::ErrorKind::NotFound && Instant::now() < end => {
                    thread::sleep(Duration::from_millis(50));
                    continue;
                }
                Err(e) => return Err(e),
            }
        } else {
            None
        };
        match UnixStream::connect(path) {
            Ok(sock) => {
                if let Some((parent, physical, identity)) = &pinned {
                    exact_peer(&sock, pid)?;
                    if private_dir(parent)? != *identity
                        || parent.canonicalize()? != *physical
                        || Some(socket_id(path)?) != expected
                    {
                        return Err(denied());
                    }
                }
                return Ok(sock);
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound
                        | io::ErrorKind::ConnectionRefused
                        | io::ErrorKind::Interrupted
                ) && Instant::now() < end =>
            {
                thread::sleep(Duration::from_millis(50))
            }
            Err(e) => return Err(e),
        }
    }
}
fn adopt(fd: i32) -> io::Result<UnixStream> {
    let copy = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) };
    if copy < 0 {
        return Err(io::Error::last_os_error());
    }
    let socket = unsafe { UnixStream::from_raw_fd(copy) };
    let mut address = std::mem::MaybeUninit::<libc::sockaddr_storage>::zeroed();
    let mut len = std::mem::size_of::<libc::sockaddr_storage>() as libc::socklen_t;
    let mut kind = 0i32;
    let mut kind_len = std::mem::size_of::<i32>() as libc::socklen_t;
    if unsafe { libc::getsockname(copy, address.as_mut_ptr().cast(), &mut len) } != 0
        || unsafe { address.assume_init() }.ss_family as i32 != libc::AF_UNIX
        || unsafe {
            libc::getsockopt(
                copy,
                libc::SOL_SOCKET,
                libc::SO_TYPE,
                (&mut kind as *mut i32).cast(),
                &mut kind_len,
            )
        } != 0
        || kind != libc::SOCK_STREAM
    {
        return Err(invalid());
    }
    socket.peer_addr()?;
    Ok(socket)
}
#[repr(C)]
#[derive(Default)]
pub struct CallbackReply {
    pub bytes: *const u8,
    pub len: usize,
    pub raw: *const ReadPlan,
    pub meta: *const MetaPlan,
}
impl CallbackReply {
    fn valid(&self) -> bool {
        (u8::from(!self.bytes.is_null())
            + u8::from(!self.raw.is_null())
            + u8::from(!self.meta.is_null()))
            == 1
            && self.len <= wire::LIMIT
            && (!self.bytes.is_null() || self.len == 0)
    }
}
type Callback =
    unsafe extern "C" fn(i32, *const u8, *mut u8, usize, *const Decoded, *mut CallbackReply) -> i32;

// Every pointer is the existing worker-exclusive native resource. The
// callback's reply pointers are retained by its caller until the NEXT
// callback, which cannot occur before the prior exchange consumed them.
#[derive(Clone, Copy)]
struct Scope {
    catalog: usize,
    skill: usize,
    callback: Option<Callback>,
    session: usize,
}
impl Scope {
    unsafe fn run(self, stream: &UnixStream) {
        if self.session != 0 {
            // The owned path takes the catalog lock only while acting on an
            // already received frame. Never protect a stale raw pointer
            // across a guest-controlled blocking read.
            let session = &*(self.session as *const file_session::FileSession);
            let catalog = &*(self.catalog as *const MountCatalog);
            let skill = self.skill as *mut SkillMount;
            let mut socket = stream;
            // In live mode the frame reply is sent under the same catalog
            // lock as revocation. Bound a stalled guest's socket write.
            if session.live_catalog()
                && stream
                    .set_write_timeout(Some(Duration::from_secs(2)))
                    .is_err()
            {
                session.exited(skill);
                return;
            }
            let mut key = [0; 16];
            let mut packet = vec![0; wire::LIMIT];
            loop {
                let request = wire::read_checked(&mut socket, &mut key, &mut packet, |key| {
                    catalog.owned_slot(key)
                });
                let result = match request {
                    Ok(wire::Request::Catalog(refresh)) => session
                        .catalog_packet(!refresh, skill)
                        .ok_or_else(denied)
                        .and_then(|bytes| wire::send(&mut socket, &bytes)),
                    Ok(wire::Request::Packet { size, .. }) => catalog.owned_request(
                        &key,
                        &mut packet,
                        size,
                        skill,
                        session.live_catalog(),
                        |reply| wire::send(&mut socket, reply),
                    ),
                    Err(error) => Err(error),
                };
                if result.is_err() {
                    break;
                }
            }
            let _ = stream.shutdown(Shutdown::Both);
            session.exited(skill);
            return;
        }
        let mut key = [0; 16];
        let mut packet = vec![0; wire::LIMIT];
        let mut decoded = Decoded::default();
        let mut previous = CallbackReply::default();
        let mut native_reply = vec![0u8; wire::LIMIT];
        loop {
            let size = crate::lyra_files_next_catalog(
                stream.as_raw_fd() as usize,
                previous.bytes,
                previous.len,
                &mut key,
                packet.as_mut_ptr(),
                packet.len(),
                self.catalog as *const MountCatalog,
                &mut decoded,
                previous.raw,
                previous.meta,
                self.skill as *mut SkillMount,
            );
            if size < 0 {
                break;
            }
            previous = CallbackReply::default();
            if size >= 2 {
                let Some(engine) = (*(self.catalog as *const MountCatalog)).ordinary(&key) else {
                    break;
                };
                let Ok(n) = (&mut *engine).request_routed(&decoded, &mut packet, size as usize)
                else {
                    break;
                };
                if n > native_reply.len() {
                    break;
                }
                native_reply[..n].copy_from_slice(&packet[..n]);
                previous.bytes = native_reply.as_ptr();
                previous.len = n;
                continue;
            }
            if self.session != 0 {
                let Some(data) = (*(self.session as *const file_session::FileSession))
                    .catalog_packet(size == 0, self.skill as *mut SkillMount)
                else {
                    break;
                };
                if data.len() > native_reply.len() {
                    break;
                }
                native_reply[..data.len()].copy_from_slice(&data);
                previous.bytes = native_reply.as_ptr();
                previous.len = data.len();
            } else {
                let Some(callback) = self.callback else {
                    break;
                };
                if callback(
                    size,
                    key.as_ptr(),
                    packet.as_mut_ptr(),
                    0,
                    &decoded,
                    &mut previous,
                ) != 1
                    || !previous.valid()
                {
                    break;
                }
            }
        }
        let _ = stream.shutdown(Shutdown::Both);
        // No response pointers or namespace are borrowed after exit.
        if self.session != 0 {
            (*(self.session as *const file_session::FileSession))
                .exited(self.skill as *mut SkillMount);
        } else if let Some(callback) = self.callback {
            let _ = callback(
                -1,
                ptr::null(),
                ptr::null_mut(),
                0,
                ptr::null(),
                ptr::null_mut(),
            );
        }
    }
}
pub struct FileWorker {
    shutdown: UnixStream,
    worker: Mutex<Option<JoinHandle<()>>>,
}
impl FileWorker {
    fn start(stream: UnixStream, scope: Scope) -> io::Result<Self> {
        if scope.catalog == 0 {
            return Err(invalid());
        }
        // All ordinary rows must be bound before start. New owner appends
        // publish their engine and namespace in one transaction.
        let catalog = unsafe { &*(scope.catalog as *const MountCatalog) };
        let live = scope.session != 0
            && unsafe { &*(scope.session as *const file_session::FileSession) }.live_catalog();
        if !(if live {
            catalog.activate_live(scope.skill != 0)
        } else {
            catalog.activate(scope.skill != 0)
        }) {
            return Err(invalid());
        }
        stream.set_nonblocking(false)?;
        let shutdown = stream.try_clone()?;
        let worker = thread::Builder::new()
            .name("lyra-native-file-stream".into())
            .spawn(move || unsafe { scope.run(&stream) })?;
        Ok(Self {
            shutdown,
            worker: Mutex::new(Some(worker)),
        })
    }
    fn stop(&self) {
        let _ = self.shutdown.shutdown(Shutdown::Both);
    }
    fn alive(&self) -> bool {
        self.worker
            .lock()
            .map_or(true, |w| w.as_ref().is_some_and(|j| !j.is_finished()))
    }
    fn wait(&self, ms: u64) -> i32 {
        let Some(end) = Instant::now().checked_add(Duration::from_millis(ms.min(30_000))) else {
            return -1;
        };
        loop {
            let Ok(mut guard) = self.worker.lock() else {
                return -1;
            };
            match guard.as_ref() {
                None => return 1,
                Some(j) if j.is_finished() => {
                    return if guard.take().expect("finished").join().is_ok() {
                        1
                    } else {
                        -1
                    }
                }
                _ => (),
            }
            drop(guard);
            let remaining = end.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return 0;
            }
            thread::sleep(remaining.min(Duration::from_millis(5)));
        }
    }
}
fn boxed(result: io::Result<FileWorker>) -> *mut FileWorker {
    result.map_or(ptr::null_mut(), |w| Box::into_raw(Box::new(w)))
}
/// # Safety
/// Caller retains callback, catalog, namespaces and optional skill object
/// through successful shutdown/wait/drop. Only the exact existing approved
/// catalog worker uses them; no concurrent reset/drop. Input path is an
/// existing local Unix socket; nonzero PID pins reserved ordinary generation.
#[no_mangle]
pub unsafe extern "C" fn lyra_file_worker_connect(
    path: *const u8,
    len: usize,
    pid: u32,
    catalog: *const MountCatalog,
    skill: *mut SkillMount,
    callback: Option<Callback>,
) -> *mut FileWorker {
    let Some(callback) = callback else {
        return ptr::null_mut();
    };
    if path.is_null() || len == 0 || len > 1024 {
        return ptr::null_mut();
    }
    let raw = slice::from_raw_parts(path, len);
    if raw.contains(&0) {
        return ptr::null_mut();
    }
    let scope = Scope {
        catalog: catalog as usize,
        skill: skill as usize,
        callback: Some(callback),
        session: 0,
    };
    boxed(
        connect(Path::new(OsStr::from_bytes(raw)), pid)
            .and_then(|stream| FileWorker::start(stream, scope)),
    )
}
/// # Safety
/// Same retained callback/resource ownership. Explicit existing socketpair or
/// standalone source fixture FD is duplicated once; caller retains original.
#[no_mangle]
pub unsafe extern "C" fn lyra_file_worker_adopt(
    fd: i32,
    catalog: *const MountCatalog,
    skill: *mut SkillMount,
    callback: Option<Callback>,
) -> *mut FileWorker {
    let Some(callback) = callback else {
        return ptr::null_mut();
    };
    let scope = Scope {
        catalog: catalog as usize,
        skill: skill as usize,
        callback: Some(callback),
        session: 0,
    };
    boxed(adopt(fd).and_then(|stream| FileWorker::start(stream, scope)))
}
#[no_mangle]
pub extern "C" fn lyra_file_worker_alive(worker: &FileWorker) -> i32 {
    i32::from(worker.alive())
}
#[no_mangle]
pub extern "C" fn lyra_file_worker_stop(worker: &FileWorker) {
    worker.stop();
}
#[no_mangle]
pub extern "C" fn lyra_file_worker_wait(worker: &FileWorker, timeout_ms: u64) -> i32 {
    worker.wait(timeout_ms)
}
/// # Safety
/// Exclusive original pointer; no concurrent FFI calls. Frees only after
/// the exact worker joined. A lost/blocked worker retains its resources.
#[no_mangle]
pub unsafe extern "C" fn lyra_file_worker_drop(worker: *mut FileWorker) -> i32 {
    let Some(w) = worker.as_ref() else { return -1 };
    if w.wait(0) != 1 {
        return 0;
    }
    drop(Box::from_raw(worker));
    1
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        sync::atomic::{AtomicUsize, Ordering},
    };
    static CATALOG: AtomicUsize = AtomicUsize::new(0);
    static END: AtomicUsize = AtomicUsize::new(0);
    unsafe extern "C" fn reply(
        kind: i32,
        _key: *const u8,
        _data: *mut u8,
        _len: usize,
        _decoded: *const Decoded,
        out: *mut CallbackReply,
    ) -> i32 {
        if kind == -1 {
            END.fetch_add(1, Ordering::SeqCst);
            return 1;
        }
        if kind != 0 && kind != 1 {
            return 0;
        }
        CATALOG.fetch_add(1, Ordering::SeqCst);
        (*out).bytes = b"{}".as_ptr();
        (*out).len = 2;
        1
    }
    #[test]
    fn ordinary_local_socket_requires_exact_owned_peer() {
        use std::{
            os::unix::{fs::PermissionsExt, net::UnixListener},
            path::PathBuf,
        };
        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let name = format!(
            "{:024x}",
            (stamp ^ u128::from(std::process::id())) & ((1u128 << 96) - 1)
        );
        let dir = Scratch(Path::new("/tmp").join(format!("lyra-qc-{name}")));
        fs::create_dir(&dir.0).unwrap();
        fs::set_permissions(&dir.0, fs::Permissions::from_mode(0o700)).unwrap();
        let path = dir.0.join("files.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let pid = std::process::id();
        let exact = connect(&path, pid).unwrap();
        let (peer, _) = listener.accept().unwrap();
        drop(exact);
        drop(peer);
        assert!(connect(&path, pid.wrapping_add(1)).is_err());
        let (peer, _) = listener.accept().unwrap();
        drop(peer);
        assert!(connect(&dir.0.join("other.sock"), pid).is_err());
    }
    #[test]
    fn native_socket_owner_catalog_and_join_before_drop() {
        unsafe {
            let catalog = crate::mount_catalog::lyra_mount_catalog_new(0);
            let ns = crate::namespace::lyra_namespace_new();
            let (_scratch, engine) = crate::share::ordinary_file::tests::scratch_mount(ns, false);
            let key = b"aaaaaaaaaaaaaaaa";
            let name = b"fixture";
            assert_eq!(
                crate::mount_catalog::lyra_mount_catalog_append_ordinary(
                    catalog,
                    key.as_ptr(),
                    16,
                    name.as_ptr(),
                    name.len(),
                    0,
                    engine
                ),
                0
            );
            let (host, mut guest) = UnixStream::pair().unwrap();
            guest
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let worker =
                lyra_file_worker_adopt(host.as_raw_fd(), catalog, ptr::null_mut(), Some(reply));
            assert!(!worker.is_null());
            drop(host);
            guest.write_all(&[0; 20]).unwrap();
            let mut answer = [0; 6];
            guest.read_exact(&mut answer).unwrap();
            assert_eq!(answer, *b"\x02\0\0\0{}");
            assert_eq!(CATALOG.load(Ordering::SeqCst), 1);
            assert_eq!(lyra_file_worker_drop(worker), 0); // live callback scope not freed
            lyra_file_worker_stop(&*worker);
            assert_eq!(lyra_file_worker_wait(&*worker, 2000), 1);
            assert_eq!(lyra_file_worker_alive(&*worker), 0);
            assert_eq!(END.load(Ordering::SeqCst), 1);
            let mut out = [0u8];
            assert_eq!(guest.read(&mut out).unwrap(), 0);
            assert_eq!(lyra_file_worker_drop(worker), 1);
            crate::mount_catalog::lyra_mount_catalog_drop(catalog);
            crate::share::ordinary_file::lyra_ordinary_mount_drop(engine);
            crate::namespace::lyra_namespace_drop(ns);
        }
    }
}
