use super::*;
use std::{
    io::{Read, Write},
    net::TcpStream,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::{
            fs::{DirBuilderExt, PermissionsExt},
            net::UnixStream,
        },
    },
    path::PathBuf,
    time::{Duration, Instant},
};

struct Tree(PathBuf);
impl Drop for Tree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn temp(parent: &Path, prefix: &str) -> Tree {
    let mut r = [0; 16];
    getrandom::getrandom(&mut r).unwrap();
    let path = parent
        .canonicalize()
        .unwrap()
        .join(format!("{prefix}{}", crate::hex(&r)));
    fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
    Tree(path)
}
struct StateFixture {
    state: Arc<StateRoot>,
    vm: (u64, u64),
    _tree: Tree,
}
const VM: &str = "lyra-qemu-network-test";
impl StateFixture {
    fn new() -> Self {
        let tree = temp(&std::env::temp_dir(), "lyra-native-network-sync-");
        for name in ["state", "source", "home"] {
            fs::DirBuilder::new()
                .mode(0o700)
                .create(tree.0.join(name))
                .unwrap();
        }
        let state = Arc::new(
            StateRoot::open(
                &tree.0.join("state"),
                &tree.0.join("source"),
                &tree.0.join("home"),
            )
            .unwrap(),
        );
        fs::DirBuilder::new()
            .mode(0o700)
            .create(state.path().join("vms"))
            .unwrap();
        let m = state.owner_vm_create_dir(VM).unwrap().metadata().unwrap();
        Self {
            state,
            vm: (m.dev(), m.ino()),
            _tree: tree,
        }
    }
}
#[test]
fn profiles_are_retained_exact_loopback_and_never_auth_or_arbitrary_targets() {
    let f = StateFixture::new();
    let peers = FixtureProfiles::synthetic(f.state.clone()).unwrap();
    let a = peers.network(ProfileId::Primary).unwrap();
    let b = peers.network(ProfileId::Secondary).unwrap();
    assert!(a != b);
    assert_eq!(peers.id_for(&a).unwrap(), ProfileId::Primary);
    let next = peers.network(ProfileId::Reject).unwrap();
    assert_eq!(peers.id_for(&next).unwrap(), ProfileId::Reject);
    for raw in [
        json!("offline"),
        json!({"socks5":"127.0.0.1:1"}),
        json!({"socks5":"fixture.invalid:1234"}),
        json!({"socks5":"127.0.0.1:1234:synthetic:fake"}),
    ] {
        assert!(peers.id_for(&Network::requested(raw).unwrap()).is_err());
    }
    // Actual peer worker exit must not free a retained capability port
    // while a gateway might still carry that previously approved address.
    let port = peers.stop_worker_for_test(ProfileId::Primary);
    wait(|| peers.worker_stopped_for_test(ProfileId::Primary));
    assert!(peers.network(ProfileId::Primary).is_err());
    assert!(std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).is_err());
    peers.close().unwrap();
    peers.close().unwrap();
    assert!(peers.network(ProfileId::Primary).is_err());
    assert!(std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).is_err());
    drop(peers);
    // No accepted connections on this test port, so after the final
    // capability is gone the exact listener reservation is released.
    std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).unwrap();
}
struct Actual<'a> {
    f: &'a StateFixture,
    profiles: &'a FixtureProfiles,
    gate: &'a DirectGatewayResource,
    raw: Vec<u8>,
}
impl Effects for Actual<'_> {
    fn check(&mut self, profile: ProfileId, enabled: bool) -> Result<()> {
        self.f.state.verify()?;
        let vm = self.f.state.owner_vm_dir(VM)?.metadata()?;
        if (vm.dev(), vm.ino()) != self.f.vm
            || self
                .f
                .state
                .read(&format!("vms/{VM}/network.json"))?
                .as_deref()
                != Some(&self.raw)
            || self.raw != self.profiles.network(profile)?.persisted()
            || !self.gate.ready()?
            || self.gate.enabled()? != enabled
        {
            return Err(stale());
        }
        Ok(())
    }
    fn disable(&mut self) -> Result<()> {
        self.gate.set_enabled(false)
    }
    fn persist(&mut self, old: ProfileId, new: ProfileId) -> Result<()> {
        if self.gate.enabled()? || self.raw != self.profiles.network(old)?.persisted() {
            return Err(stale());
        }
        let next = self.profiles.network(new)?.persisted();
        self.f.state.owner_vm_compare_write(
            VM,
            "network.json",
            Some(&self.raw),
            &next,
            self.f.vm,
        )?;
        self.raw = next;
        Ok(())
    }
    fn replace_disabled(&mut self, new: ProfileId) -> Result<()> {
        self.gate
            .replace_disabled(DirectProxyConfig::from_owner_network(
                &self.profiles.network(new)?,
            )?)
    }
    fn enable(&mut self) -> Result<()> {
        self.gate.set_enabled(true)
    }
}
fn wait(mut yes: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(3);
    while !yes() {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(10));
    }
}
fn request(transport: &Path, target: [u8; 6]) -> UnixStream {
    let mut conn = UnixStream::connect(transport.join("broker.sock")).unwrap();
    conn.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut raw = [0; 7];
    raw[0] = b'T';
    raw[1..].copy_from_slice(&target);
    // Disabled gate may close before reading. Receive must still return no
    // FD; never use a real TCP endpoint as an alternate route.
    let _ = conn.write_all(&raw);
    conn
}
fn receive_fd(unix: &UnixStream) -> Option<TcpStream> {
    let mut tag = [0u8; 1];
    let mut vec = libc::iovec {
        iov_base: tag.as_mut_ptr().cast(),
        iov_len: 1,
    };
    let size = unsafe { libc::CMSG_SPACE(std::mem::size_of::<libc::c_int>() as _) } as usize;
    let mut rights = vec![0usize; size.div_ceil(std::mem::size_of::<usize>())];
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &mut vec;
    msg.msg_iovlen = 1;
    msg.msg_control = rights.as_mut_ptr().cast();
    msg.msg_controllen = size as _;
    let count = unsafe { libc::recvmsg(unix.as_raw_fd(), &mut msg, 0) };
    if count == 0 {
        return None;
    }
    if count < 0 {
        let e = std::io::Error::last_os_error();
        if matches!(
            e.kind(),
            std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::BrokenPipe
        ) {
            return None;
        }
        panic!("private broker receive failed");
    }
    let c = unsafe { libc::CMSG_FIRSTHDR(&msg) };
    assert!(!c.is_null());
    let fd = unsafe {
        assert_eq!((*c).cmsg_level, libc::SOL_SOCKET);
        assert_eq!((*c).cmsg_type, libc::SCM_RIGHTS);
        assert_eq!(
            (*c).cmsg_len as usize,
            libc::CMSG_LEN(std::mem::size_of::<libc::c_int>() as _) as usize
        );
        std::ptr::read_unaligned(libc::CMSG_DATA(c).cast::<libc::c_int>())
    };
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    assert_eq!(count, 1);
    assert_eq!(tag, [b'1']);
    assert_eq!(msg.msg_flags & libc::MSG_CTRUNC, 0);
    assert!(unsafe { libc::CMSG_NXTHDR(&msg, c) }.is_null());
    assert_eq!(
        unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) },
        0
    );
    let stream = TcpStream::from(fd);
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    Some(stream)
}
fn witness(stream: &mut TcpStream, expected: u8) {
    let mut buf = [0; 1];
    stream.read_exact(&mut buf).unwrap();
    assert_eq!(buf, [expected]);
}
fn revoked(stream: &mut TcpStream) {
    match stream.read(&mut [0u8; 1]) {
        Ok(0) => {}
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::BrokenPipe
            ) => {}
        _ => panic!("old retained SCM socket was not revoked"),
    }
}

#[test]
#[ignore = "explicit reviewed cached Go only; synthetic loopback SOCKS, no actual guest or external traffic"]
fn real_local_broker_profile_replacement_revocation_stale_handshake_and_failed_peer() {
    let f = StateFixture::new();
    let transport = temp(Path::new("/tmp"), "lyra-qc-");
    let cache = f._tree.0.join("cache-bin");
    let source = f._tree.0.join("gateway-source");
    for p in [&cache, &source] {
        fs::DirBuilder::new().mode(0o700).create(p).unwrap();
    }
    let reviewed =
        std::env::var_os("LYRA_DIRECT_GATEWAY_SOURCE").expect("explicit reviewed source directory");
    fn copy_reviewed(source: &Path, dest: &Path) {
        let stamp = source.metadata().unwrap().modified().unwrap();
        fs::copy(source, dest).unwrap();
        File::open(dest)
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(stamp))
            .unwrap();
    }
    for name in ["main.go", "go.mod", "go.sum"] {
        copy_reviewed(&Path::new(&reviewed).join(name), &source.join(name));
    }
    let provided = std::env::var_os("LYRA_DIRECT_GATEWAY_CACHE_BIN")
        .expect("explicit reviewed cached Go executable");
    copy_reviewed(Path::new(&provided), &cache.join("lyra-gateway"));
    fs::set_permissions(
        cache.join("lyra-gateway"),
        fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    let reviewed =
        ReviewedGatewayBinary::from_owner_cache(File::open(&cache).unwrap(), &source).unwrap();
    let profiles = FixtureProfiles::synthetic(f.state.clone()).unwrap();
    let primary = profiles.network(ProfileId::Primary).unwrap();
    let raw = primary.persisted();
    f.state
        .owner_vm_compare_write(VM, "network.json", None, &raw, f.vm)
        .unwrap();
    let mut gateway = DirectGatewayResource::start_reviewed(
        File::open(&transport.0).unwrap(),
        reviewed,
        0,
        &primary,
        false,
    )
    .unwrap();
    assert!(gateway.ready().unwrap());
    assert!(!gateway.enabled().unwrap());
    {
        let mut io = Actual {
            f: &f,
            profiles: &profiles,
            gate: &gateway,
            raw,
        };
        let mut tx = Transaction::new(1, ProfileId::Primary).unwrap();
        let disabled = request(&transport.0, peers::TARGET);
        assert!(receive_fd(&disabled).is_none());
        assert_eq!(profiles.stats(ProfileId::Primary).0, 0);
        let ticket = tx.set_enabled(tx.ticket(), true, &mut io).unwrap();
        let control = request(&transport.0, peers::TARGET);
        let mut fd = receive_fd(&control).unwrap();
        witness(&mut fd, b'A');
        fd.write_all(b"x").unwrap();
        witness(&mut fd, b'A');
        let previous = profiles.stats(ProfileId::Primary).0;
        // Hold one real old-generation SOCKS handshake after the private
        // broker captured its generation, but before SCM registration.
        profiles.hold(ProfileId::Primary, true);
        let in_flight = request(&transport.0, peers::TARGET);
        wait(|| profiles.stats(ProfileId::Primary).0 == previous + 1);
        let replaced = tx.replace(ticket, ProfileId::Secondary, &mut io).unwrap();
        profiles.hold(ProfileId::Primary, false);
        revoked(&mut fd);
        assert!(receive_fd(&in_flight).is_none()); // old generation cannot pass new SCM FD
        wait(|| profiles.stats(ProfileId::Primary).1 >= 1);
        assert!(tx.enabled());
        assert_eq!(
            io.raw,
            profiles.network(ProfileId::Secondary).unwrap().persisted()
        );
        assert!(tx.set_enabled(ticket, true, &mut io).is_err()); // stale epoch, no effect
        let control_b = request(&transport.0, peers::TARGET);
        let mut fd_b = receive_fd(&control_b).unwrap();
        witness(&mut fd_b, b'B');
        assert_eq!(profiles.stats(ProfileId::Primary).0, previous + 1);
        let denied = tx.replace(replaced, ProfileId::Reject, &mut io).unwrap();
        revoked(&mut fd_b);
        let rejected = request(&transport.0, peers::TARGET);
        assert!(receive_fd(&rejected).is_none());
        assert_eq!(profiles.stats(ProfileId::Reject).0, 1); // only local mock saw the request
                                                            // No direct connection fallback, and out-of-policy destination is
                                                            // rejected by existing broker before contacting the proxy.
                                                            // A different otherwise valid TEST-NET destination is also
                                                            // explicitly rejected by the mock, with no upstream forwarding.
        let other = request(&transport.0, [198, 51, 100, 43, 0x10, 0x92]);
        assert!(receive_fd(&other).is_none());
        let bad = request(&transport.0, [127, 0, 0, 1, 0x10, 0x92]);
        assert!(receive_fd(&bad).is_none());
        assert_eq!(profiles.stats(ProfileId::Reject).0, 1);
        tx.set_enabled(denied, false, &mut io).unwrap();
        let closed = request(&transport.0, peers::TARGET);
        assert!(receive_fd(&closed).is_none());
        assert_eq!(profiles.stats(ProfileId::Reject).0, 1);
        // Same-owner synthetic persisted raw drift while disabled; transaction
        // never substitutes it or re-enables from a stale receipt.
        let stale_raw = io.raw.clone();
        let changed = profiles.network(ProfileId::Primary).unwrap().persisted();
        f.state
            .owner_vm_compare_write(VM, "network.json", Some(&stale_raw), &changed, f.vm)
            .unwrap();
        assert!(tx.set_enabled(tx.ticket(), true, &mut io).is_err());
        assert_eq!(tx.phase(), Phase::DisabledFailure);
        assert!(!gateway.enabled().unwrap());
    }
    gateway.close().unwrap();
    gateway.close().unwrap();
    assert!(!transport.0.join("broker.sock").exists());
    profiles.close().unwrap();
    profiles.close().unwrap();
}
