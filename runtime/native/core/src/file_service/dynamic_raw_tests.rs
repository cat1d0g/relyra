use super::*;
use std::{
    fs,
    io::{Read, Write},
    os::unix::fs::MetadataExt,
    path::Path,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};
static NEXT: AtomicU64 = AtomicU64::new(0);
const BASE: [u8; 16] = *b"aaaaaaaaaaaaaaaa";
const CHECK: [u8; 16] = *b"bbbbbbbbbbbbbbbb";
const GEN: [u8; 16] = [9; 16];
struct Fixture {
    root: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "lyra-dynamic-raw-core-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        for n in ["base", "checkout", "rules"] {
            fs::create_dir(root.join(n)).unwrap()
        }
        let root = root.canonicalize().unwrap();
        fs::write(root.join("base/public"), b"base").unwrap();
        fs::write(root.join("checkout/public"), b"checkout").unwrap();
        fs::write(root.join("checkout/.env"), b"synthetic excluded").unwrap();
        Self { root }
    }
    fn spec(&self, key: [u8; 16], name: &str, writable: bool) -> FixtureSpec {
        spec(&self.root, key, name, writable)
    }
    fn start(
        &self,
    ) -> (
        DynamicRawWorker<Auth>,
        UnixStream,
        Arc<AtomicBool>,
        Arc<AtomicBool>,
    ) {
        let base = self.spec(BASE, "base", true);
        let revoked = Arc::new(AtomicBool::new(false));
        let fail_commit = Arc::new(AtomicBool::new(false));
        let auth = Auth {
            root: self.root.clone(),
            attached: vec![RawIdentity::from_spec(&base).unwrap()],
            revoked: revoked.clone(),
            fail_commit: fail_commit.clone(),
        };
        let server = DynamicRawServer::new(vec![base], auth).unwrap();
        let (host, peer) = UnixStream::pair().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        (server.start(host).unwrap(), peer, revoked, fail_commit)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap()
    }
}
fn spec(home: &Path, key: [u8; 16], name: &str, writable: bool) -> FixtureSpec {
    let root = home.join(name);
    let meta = fs::metadata(&root).unwrap();
    FixtureSpec {
        key,
        root,
        identity: (meta.dev(), meta.ino()),
        home: home.to_owned(),
        rule_temp: home.join("rules"),
        git: "/usr/bin/git".into(),
        command_path: "/usr/bin:/bin".into(),
        rules: 4,
        writable,
        policy: ContentPolicy::DisposableRaw,
    }
}
struct Auth {
    root: PathBuf,
    attached: Vec<RawIdentity>,
    revoked: Arc<AtomicBool>,
    fail_commit: Arc<AtomicBool>,
}
impl RawAuthority for Auth {
    type Permit = Vec<RawIdentity>;
    type RetirementPermit = ();
    fn verify(&self, current: &[RawIdentity]) -> io::Result<()> {
        if self.revoked.load(Ordering::Acquire) || current != self.attached {
            return Err(stale());
        }
        Ok(())
    }
    fn prepare(
        &self,
        current: &[RawIdentity],
        request: &RawAttachRequest,
    ) -> io::Result<Option<RawAddition<Self::Permit>>> {
        self.verify(current)?;
        if request.generation != GEN
            || request.key != CHECK
            || !request.verified_base.contains(&BASE)
        {
            return Err(invalid());
        }
        if current.iter().any(|r| r.key == CHECK) {
            return Ok(None);
        }
        Ok(Some(RawAddition {
            spec: spec(&self.root, CHECK, "checkout", false),
            permit: current.to_vec(),
        }))
    }
    fn commit(
        &mut self,
        current: &[RawIdentity],
        next: &RawIdentity,
        p: Self::Permit,
    ) -> io::Result<()> {
        self.verify(current)?;
        if self.fail_commit.load(Ordering::Acquire) || p != current {
            return Err(stale());
        }
        self.attached.push(next.clone());
        Ok(())
    }
}
fn request() -> RawAttachRequest {
    RawAttachRequest {
        generation: GEN,
        key: CHECK,
        verified_base: [BASE].into_iter().collect(),
    }
}
fn exchange(peer: &mut UnixStream, key: [u8; 16], body: &[u8]) -> io::Result<Vec<u8>> {
    peer.write_all(&key)?;
    peer.write_all(&(body.len() as u32).to_le_bytes())?;
    peer.write_all(body)?;
    let mut h = [0; 4];
    peer.read_exact(&mut h)?;
    let n = u32::from_le_bytes(h) as usize;
    assert!(n <= wire::LIMIT);
    let mut b = vec![0; n];
    peer.read_exact(&mut b)?;
    Ok(b)
}
fn packet(op: u32, node: u64, body: &[u8]) -> Vec<u8> {
    let mut p = vec![0; 40 + body.len()];
    let n = p.len() as u32;
    p[..4].copy_from_slice(&n.to_le_bytes());
    p[4..8].copy_from_slice(&op.to_le_bytes());
    p[8..16].copy_from_slice(&99u64.to_le_bytes());
    p[16..24].copy_from_slice(&node.to_le_bytes());
    p[24..28].copy_from_slice(&1000u32.to_le_bytes());
    p[28..32].copy_from_slice(&1000u32.to_le_bytes());
    p[40..].copy_from_slice(body);
    p
}
fn action(peer: &mut UnixStream, key: [u8; 16], op: u32, node: u64, body: &[u8]) -> Vec<u8> {
    exchange(peer, key, &packet(op, node, body)).unwrap()
}
fn okay(r: &[u8]) -> &[u8] {
    assert_eq!(i32::from_le_bytes(r[4..8].try_into().unwrap()), 0);
    &r[16..]
}
fn value(r: &[u8]) -> u64 {
    u64::from_le_bytes(okay(r)[..8].try_into().unwrap())
}
fn body(fh: u64, n: u32) -> Vec<u8> {
    let mut b = vec![0; 40];
    b[..8].copy_from_slice(&fh.to_le_bytes());
    b[16..20].copy_from_slice(&n.to_le_bytes());
    b
}
#[test]
fn additive_refresh_preserves_base_handles_and_exact_readonly_checkout() {
    let f = Fixture::new();
    let (mut worker, mut peer, _, _) = f.start();
    let before = exchange(&mut peer, [0; 16], &[]).unwrap();
    assert!(!before.windows(16).any(|s| s == CHECK));
    let node = value(&action(&mut peer, BASE, 1, 1, b"public\0"));
    let fh = value(&action(&mut peer, BASE, 14, node, &2u32.to_le_bytes()));
    let mut req = request();
    req.generation = [8; 16];
    assert!(worker.attach(&req).is_err());
    // Worker is blocked on the next header, not holding its catalog lock.
    assert_eq!(worker.attach(&request()).unwrap(), Attachment::Added);
    let after = exchange(&mut peer, [0; 16], &[1]).unwrap();
    assert!(after.windows(16).any(|s| s == BASE));
    assert!(after.windows(16).any(|s| s == CHECK));
    assert_eq!(
        worker.attach(&request()).unwrap(),
        Attachment::AlreadyAttached
    );
    assert_eq!(exchange(&mut peer, [0; 16], &[1]).unwrap(), after);
    let data = action(&mut peer, BASE, 15, 0, &body(fh, 9));
    assert_eq!(okay(&data), b"base");
    let mut w = body(fh, 1);
    w.extend(b"B");
    okay(&action(&mut peer, BASE, 16, 0, &w));
    okay(&action(&mut peer, BASE, 25, 0, &fh.to_le_bytes()));
    assert_eq!(fs::read(f.root.join("base/public")).unwrap(), b"Base");
    let node = value(&action(&mut peer, CHECK, 1, 1, b"public\0"));
    let error = action(&mut peer, CHECK, 14, node, &2u32.to_le_bytes());
    assert_eq!(i32::from_le_bytes(error[4..8].try_into().unwrap()), -30);
    let h = value(&action(&mut peer, CHECK, 14, node, &0u32.to_le_bytes()));
    assert_eq!(
        okay(&action(&mut peer, CHECK, 15, 0, &body(h, 99))),
        b"checkout"
    );
    let hidden = action(&mut peer, CHECK, 1, 1, b".env\0");
    assert_eq!(i32::from_le_bytes(hidden[4..8].try_into().unwrap()), -2);
    drop(peer);
    let _ = worker.close();
}
#[test]
fn stale_attach_no_catalog_change_then_revocation_discards_unflushed_edits() {
    let f = Fixture::new();
    let (mut worker, mut peer, revoked, fail) = f.start();
    let initial = exchange(&mut peer, [0; 16], &[]).unwrap();
    fail.store(true, Ordering::Release);
    assert!(worker.attach(&request()).is_err());
    assert_eq!(exchange(&mut peer, [0; 16], &[1]).unwrap(), initial);
    fail.store(false, Ordering::Release);
    assert_eq!(worker.attach(&request()).unwrap(), Attachment::Added);
    assert!(exchange(&mut peer, [0; 16], &[1]).is_ok());
    let node = value(&action(&mut peer, BASE, 1, 1, b"public\0"));
    let fh = value(&action(&mut peer, BASE, 14, node, &2u32.to_le_bytes()));
    let mut w = body(fh, 1);
    w.extend(b"X");
    okay(&action(&mut peer, BASE, 16, 0, &w));
    assert_eq!(fs::read(f.root.join("base/public")).unwrap(), b"base");
    revoked.store(true, Ordering::Release);
    assert!(worker.verify_now().is_err());
    assert!(worker.attach(&request()).is_err());
    assert!(exchange(&mut peer, BASE, &packet(25, 0, &fh.to_le_bytes())).is_err());
    let _ = worker.close();
    assert_eq!(fs::read(f.root.join("base/public")).unwrap(), b"base");
}
#[test]
fn catalog_collision_limits_and_no_projected_admission() {
    let f = Fixture::new();
    let base = RawIdentity::from_spec(&f.spec(BASE, "base", true)).unwrap();
    let mut second = RawIdentity::from_spec(&f.spec(CHECK, "checkout", false)).unwrap();
    second.name = "BASE".into();
    assert!(catalog(&[base.clone(), second.clone()]).is_err());
    second.name = "checkout".into();
    second.identity = base.identity;
    assert!(catalog(&[base.clone(), second]).is_err());
    let mut rows = Vec::new();
    for i in 0..=128 {
        let mut r = base.clone();
        r.key = format!("{i:016x}").as_bytes().try_into().unwrap();
        r.name = format!("p{i}");
        r.identity = (0, i as u64);
        rows.push(r)
    }
    assert!(catalog(&rows).is_err());
    let mut projected = f.spec(BASE, "base", true);
    projected.policy = ContentPolicy::DisposableProjectPath;
    assert!(RawIdentity::from_spec(&projected).is_err());
}
