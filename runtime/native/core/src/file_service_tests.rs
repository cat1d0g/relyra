use super::*;
use std::{
    fs,
    os::unix::fs::{symlink, MetadataExt},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};
static NEXT: AtomicU64 = AtomicU64::new(0);
const KEY: [u8; 16] = *b"1234abcdeffedcba";
const KEY2: [u8; 16] = *b"abcd1234fedcba99";
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "lyra-file-service-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        fs::create_dir(path.join("project")).unwrap();
        fs::create_dir(path.join("rules")).unwrap();
        Self(path.canonicalize().unwrap())
    }
    fn root(&self) -> PathBuf {
        self.0.join("project")
    }
    fn spec(&self, writable: bool) -> FixtureSpec {
        let root = self.root();
        let m = fs::metadata(&root).unwrap();
        FixtureSpec {
            key: KEY,
            root,
            identity: (m.dev(), m.ino()),
            home: self.0.clone(),
            rule_temp: self.0.join("rules"),
            git: "/usr/bin/git".into(),
            command_path: "/usr/bin:/bin".into(),
            rules: 4,
            writable,
            policy: ContentPolicy::DisposableRaw,
        }
    }
    fn open(&self, writable: bool) -> FixtureFileServer {
        FixtureFileServer::new(vec![self.spec(writable)]).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
fn packet(op: u32, node: u64, unique: u64, body: &[u8]) -> Vec<u8> {
    let mut p = vec![0; 40 + body.len()];
    let n = p.len() as u32;
    p[..4].copy_from_slice(&n.to_le_bytes());
    p[4..8].copy_from_slice(&op.to_le_bytes());
    p[8..16].copy_from_slice(&unique.to_le_bytes());
    p[16..24].copy_from_slice(&node.to_le_bytes());
    p[24..28].copy_from_slice(&1000u32.to_le_bytes());
    p[28..32].copy_from_slice(&1000u32.to_le_bytes());
    p[40..].copy_from_slice(body);
    p
}
fn call(m: &mut Mount, op: u32, node: u64, body: &[u8]) -> Vec<u8> {
    let p = packet(op, node, 99, body);
    let n = p.len();
    let mut response = vec![0; wire::LIMIT];
    response[..n].copy_from_slice(&p);
    let len = m.request(&mut response, n).unwrap();
    response.truncate(len);
    if len != 0 {
        assert_eq!(word(&response, 0).unwrap() as usize, len);
        assert_eq!(wide(&response, 8).unwrap(), 99);
    }
    response
}
fn ok(p: &[u8]) -> &[u8] {
    assert_eq!(
        word(p, 4).unwrap(),
        0,
        "unexpected error {:?}",
        word(p, 4).unwrap() as i32
    );
    &p[16..]
}
fn error(p: &[u8], code: i32) {
    assert_eq!(p.len(), 16);
    assert_eq!(word(p, 4).unwrap() as i32, -code);
}
fn lookup(m: &mut Mount, parent: u64, name: &[u8]) -> u64 {
    let p = call(m, 1, parent, &[name, b"\0"].concat());
    assert_eq!(p.len(), 144);
    wide(ok(&p), 0).unwrap()
}
fn open(m: &mut Mount, node: u64, flags: u32) -> u64 {
    wide(ok(&call(m, 14, node, &flags.to_le_bytes())), 0).unwrap()
}
fn io_body(fh: u64, offset: u64, size: u32) -> Vec<u8> {
    let mut body = [0; 40];
    body[..8].copy_from_slice(&fh.to_le_bytes());
    body[8..16].copy_from_slice(&offset.to_le_bytes());
    body[16..20].copy_from_slice(&size.to_le_bytes());
    body.to_vec()
}
fn read(m: &mut Mount, fh: u64, offset: u64, size: u32) -> Vec<u8> {
    ok(&call(m, 15, 0, &io_body(fh, offset, size))).to_vec()
}
fn write(m: &mut Mount, fh: u64, offset: u64, bytes: &[u8]) -> Vec<u8> {
    call(
        m,
        16,
        0,
        &[io_body(fh, offset, bytes.len() as u32).as_slice(), bytes].concat(),
    )
}
fn flush(m: &mut Mount, fh: u64) -> Vec<u8> {
    call(m, 25, 0, &fh.to_le_bytes())
}
fn release(m: &mut Mount, fh: u64) -> Vec<u8> {
    call(m, 18, 0, &fh.to_le_bytes())
}
fn attr(m: &mut Mount, node: u64, fh: Option<u64>) -> (u64, u32) {
    let mut body = [0; 16];
    if let Some(fh) = fh {
        body[0] = 1;
        body[8..16].copy_from_slice(&fh.to_le_bytes());
    }
    let p = call(m, 3, node, &body);
    let d = ok(&p);
    (wide(d, 24).unwrap(), word(d, 76).unwrap())
}
fn rename(m: &mut Mount, parent: u64, old: &[u8], new: &[u8], flag: u32) -> Vec<u8> {
    call(
        m,
        45,
        parent,
        &[
            &parent.to_le_bytes()[..],
            &flag.to_le_bytes(),
            &[0; 4],
            old,
            b"\0",
            new,
            b"\0",
        ]
        .concat(),
    )
}
#[test]
fn raw_read_write_sparse_truncate_commit_and_handle_conflict() {
    let f = Fixture::new();
    let path = f.root().join("public");
    fs::write(&path, b"abc").unwrap();
    let mut server = f.open(true);
    let m = &mut server.mounts[0];
    let node = lookup(m, 1, b"public");
    assert_eq!(attr(m, node, None).0, 3);
    let a = open(m, node, 2);
    let b = open(m, node, 2);
    assert_eq!(read(m, a, 0, 9), b"abc");
    assert_eq!(word(ok(&write(m, a, 5, b"z")), 0).unwrap(), 1);
    assert_eq!(read(m, a, 0, 99), b"abc\0\0z");
    assert_eq!(attr(m, node, Some(a)).0, 6);
    assert_eq!(attr(m, node, Some(b)).0, 3);
    assert_eq!(fs::read(&path).unwrap(), b"abc");
    ok(&write(m, b, 0, b"B"));
    ok(&flush(m, a));
    assert_eq!(fs::read(&path).unwrap(), b"abc\0\0z");
    error(&flush(m, b), 16);
    error(&release(m, b), 16);
    assert!(!m.edits.contains_key(&b));
    assert_eq!(m.handles.len(), 1);
    ok(&write(m, a, 0, b"A"));
    ok(&flush(m, a));
    assert_eq!(fs::read(&path).unwrap(), b"Abc\0\0z");
    ok(&release(m, a));
    let c = open(m, node, 2 | 512);
    assert_eq!(read(m, c, 0, 10), b"");
    ok(&write(m, c, 0, b"new"));
    ok(&release(m, c));
    assert_eq!(fs::read(&path).unwrap(), b"new");
    let d = open(m, node, 2);
    error(&write(m, d, crate::open_file::MAX_EDIT, b"x"), 27);
    error(&release(m, d), 27);
    assert_eq!(fs::read(&path).unwrap(), b"new");
}
#[test]
fn directory_mutation_rename_and_filtered_namespace() {
    let f = Fixture::new();
    let root = f.root();
    fs::write(root.join("a"), b"a").unwrap();
    fs::write(root.join("target"), b"target").unwrap();
    fs::write(root.join(".env"), b"secret").unwrap();
    fs::write(root.join("É"), b"x").unwrap();
    symlink(root.join("a"), root.join("link")).unwrap();
    fs::hard_link(root.join("a"), root.join("hard")).unwrap();
    fs::write(root.join("clean"), b"c").unwrap();
    let mut server = f.open(true);
    let m = &mut server.mounts[0];
    for name in [
        b".env".as_slice(),
        b"link",
        b"hard",
        b"a",
        b"../outside",
        b".",
        b"..",
    ] {
        let p = call(m, 1, 1, &[name, b"\0"].concat());
        error(
            &p,
            if name.contains(&b'/') || name == b"." || name == b".." {
                22
            } else {
                2
            },
        );
    }
    let dir = wide(ok(&call(m, 27, 1, &[])), 0).unwrap();
    let p = call(m, 28, 0, &io_body(dir, 0, 4096));
    let mut body = ok(&p);
    let mut names = vec![];
    while !body.is_empty() {
        let n = word(body, 16).unwrap() as usize;
        names.push(body[24..24 + n].to_vec());
        body = &body[(24 + n + 7) & !7..];
    }
    assert_eq!(
        names,
        vec![
            b".".to_vec(),
            b"..".to_vec(),
            b"clean".to_vec(),
            b"target".to_vec(),
            "É".as_bytes().to_vec()
        ]
    );
    ok(&call(m, 29, 0, &dir.to_le_bytes()));
    let sub = wide(
        ok(&call(
            m,
            9,
            1,
            &[&0o755u32.to_le_bytes()[..], &[0; 4], b"sub\0"].concat(),
        )),
        0,
    )
    .unwrap();
    let create = [
        &2u32.to_le_bytes()[..],
        &0o644u32.to_le_bytes(),
        &[0; 8],
        b"new\0",
    ]
    .concat();
    let p = call(m, 35, sub, &create);
    let entry = ok(&p);
    let node = wide(entry, 0).unwrap();
    let fh = wide(entry, 128).unwrap();
    ok(&write(m, fh, 0, b"save"));
    ok(&rename(m, sub, b"new", b"renamed", 1));
    assert_eq!(fs::read(root.join("sub/renamed")).unwrap(), b"save");
    assert_eq!(lookup(m, sub, b"renamed"), node);
    ok(&write(m, fh, 4, b"x"));
    ok(&flush(m, fh));
    assert_eq!(fs::read(root.join("sub/renamed")).unwrap(), b"savex");
    ok(&release(m, fh));
    error(&rename(m, 1, b"clean", b"target", 1), 17);
    assert_eq!(fs::read(root.join("target")).unwrap(), b"target");
    ok(&rename(m, 1, b"clean", b"target", 0));
    assert_eq!(fs::read(root.join("target")).unwrap(), b"c");
    ok(&call(m, 10, sub, b"renamed\0"));
    ok(&call(m, 11, 1, b"sub\0"));
    assert!(!root.join("sub").exists());
    assert_eq!(fs::read(root.join(".env")).unwrap(), b"secret");
}
#[test]
fn gates_and_malformed_requests_fail_closed() {
    let f = Fixture::new();
    let path = f.root().join("public");
    fs::write(&path, b"a").unwrap();
    for policy in [
        ContentPolicy::Projected,
        ContentPolicy::Mapped,
        ContentPolicy::DynamicSkill,
    ] {
        let mut s = f.spec(true);
        s.policy = policy;
        assert_eq!(
            FixtureFileServer::new(vec![s])
                .err()
                .unwrap()
                .raw_os_error(),
            Some(libc::EOPNOTSUPP)
        );
        assert_eq!(fs::read_dir(f.0.join("rules")).unwrap().count(), 0);
    }
    let mut s = f.spec(true);
    s.identity.1 += 1;
    assert!(FixtureFileServer::new(vec![s]).is_err());
    let mut s = f.open(false);
    let m = &mut s.mounts[0];
    let node = lookup(m, 1, b"public");
    error(&call(m, 14, node, &2u32.to_le_bytes()), 30);
    error(&call(m, 10, 1, b"public\0"), 30);
    let h = open(m, node, 0);
    error(&write(m, h, 0, b"B"), 9);
    assert_eq!(read(m, h, 0, 10), b"a");
    let bad = [
        (3, node, vec![]),
        (4, node, vec![]),
        (14, node, vec![]),
        (12, 1, vec![]),
        (45, 1, vec![0; 15]),
        (1, 999, vec![b'a', 0]),
        (16, 0, io_body(h, 0, 1)),
        (15, 0, io_body(h, 0, 131073)),
        (6, 1, vec![]),
    ];
    for (op, node, body) in bad {
        let p = call(m, op, node, &body);
        assert_eq!(p.len(), 16);
        assert_ne!(word(&p, 4).unwrap(), 0);
    }
    ok(&release(m, h));
    assert_eq!(fs::read(&path).unwrap(), b"a");
}
fn send_frame(stream: &mut UnixStream, key: [u8; 16], body: &[u8]) {
    let bytes = [key.as_slice(), &(body.len() as u32).to_le_bytes(), body].concat();
    for part in bytes.chunks(3) {
        stream.write_all(part).unwrap();
    }
}
fn receive(stream: &mut UnixStream) -> Vec<u8> {
    let mut n = [0; 4];
    stream.read_exact(&mut n).unwrap();
    let mut data = vec![0; u32::from_le_bytes(n) as usize];
    stream.read_exact(&mut data).unwrap();
    data
}
fn exchange(stream: &mut UnixStream, key: [u8; 16], op: u32, node: u64, body: &[u8]) -> Vec<u8> {
    send_frame(stream, key, &packet(op, node, 88, body));
    receive(stream)
}
#[test]
fn private_socket_catalog_refresh_reset_disconnect_and_key_scope() {
    let f = Fixture::new();
    let root = f.root();
    let path = root.join("public");
    fs::write(&path, b"original").unwrap();
    let second = Fixture::new(); // separate approved read-only synthetic mount
    let mut spec = second.spec(false);
    let second_root = second.0.join("second");
    fs::rename(second.root(), &second_root).unwrap();
    spec.root = second_root.clone();
    spec.key = KEY2;
    fs::write(second_root.join("public"), b"second").unwrap();
    let server = FixtureFileServer::new(vec![f.spec(true), spec]).unwrap();
    let (a, mut b) = UnixStream::pair().unwrap();
    b.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let mut worker = server.start(a).unwrap();
    send_frame(&mut b, [0; 16], &[]);
    let cat = String::from_utf8(receive(&mut b)).unwrap();
    assert!(cat.contains("\"username\":\"ubuntu\"") && cat.contains("\"writable\":false"));
    let node = wide(ok(&exchange(&mut b, KEY, 1, 1, b"public\0")), 0).unwrap();
    let fh = wide(ok(&exchange(&mut b, KEY, 14, node, &2u32.to_le_bytes())), 0).unwrap();
    ok(&exchange(
        &mut b,
        KEY,
        16,
        0,
        &[io_body(fh, 0, 1).as_slice(), b"X"].concat(),
    ));
    send_frame(&mut b, [0; 16], &[1]);
    assert_eq!(receive(&mut b), cat.as_bytes());
    assert_eq!(
        ok(&exchange(&mut b, KEY, 15, 0, &io_body(fh, 0, 8))),
        b"Xriginal"
    );
    error(&exchange(&mut b, KEY2, 15, 0, &io_body(fh, 0, 8)), 116);
    // Initial catalog reset drops the unsaved edit, never flushes it.
    send_frame(&mut b, [0; 16], &[]);
    assert_eq!(receive(&mut b), cat.as_bytes());
    error(&exchange(&mut b, KEY, 15, 0, &io_body(fh, 0, 8)), 116);
    assert_eq!(fs::read(&path).unwrap(), b"original");
    let node = wide(ok(&exchange(&mut b, KEY, 1, 1, b"public\0")), 0).unwrap();
    let fh = wide(ok(&exchange(&mut b, KEY, 14, node, &2u32.to_le_bytes())), 0).unwrap();
    ok(&exchange(
        &mut b,
        KEY,
        16,
        0,
        &[io_body(fh, 0, 1).as_slice(), b"Y"].concat(),
    ));
    drop(b);
    let deadline = Instant::now() + Duration::from_secs(3);
    while !worker.finished() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    assert!(worker.finished());
    assert_eq!(
        worker.close().unwrap_err().kind(),
        io::ErrorKind::UnexpectedEof
    );
    assert_eq!(fs::read(&path).unwrap(), b"original");
    assert_eq!(fs::read(second_root.join("public")).unwrap(), b"second");
    // Root identity invalidation fails closed; old handles aren't published.
    drop(second);
}
#[test]
fn worker_cancel_and_unknown_frame_before_payload() {
    let f = Fixture::new();
    let (a, mut b) = UnixStream::pair().unwrap();
    let mut worker = f.open(true).start(a).unwrap();
    // A header with a valid-looking but unapproved key closes the stream
    // before waiting for a single body byte.
    b.write_all(b"7777777777777777").unwrap();
    b.write_all(&40u32.to_le_bytes()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while !worker.finished() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    assert!(worker.finished());
    assert_eq!(
        worker.close().unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    let (a, _b) = UnixStream::pair().unwrap();
    let mut worker = f.open(true).start(a).unwrap();
    assert_eq!(
        worker.close().unwrap_err().kind(),
        io::ErrorKind::UnexpectedEof
    );
    assert!(worker.finished());
}

#[test]
fn setattr_versions_modes_and_detached_writers() {
    let f = Fixture::new();
    let p = f.root().join("public");
    let q = f.root().join("other");
    fs::write(&p, b"abcdef").unwrap();
    fs::write(&q, b"123456").unwrap();
    let mut server = f.open(true);
    let m = &mut server.mounts[0];
    let a = lookup(m, 1, b"public");
    let b = lookup(m, 1, b"other");
    let h = open(m, a, 2);
    let mut attr = [0u8; 88];
    attr[..4].copy_from_slice(&((1u32 << 3) | (1u32 << 6)).to_le_bytes());
    attr[8..16].copy_from_slice(&h.to_le_bytes());
    attr[16..24].copy_from_slice(&3u64.to_le_bytes());
    error(&call(m, 4, b, &attr), 116);
    assert_eq!(fs::read(&q).unwrap(), b"123456");
    ok(&call(m, 4, a, &attr));
    assert_eq!(fs::read(&p).unwrap(), b"abc");
    assert_eq!(read(m, h, 0, 8), b"abc");
    // Ordinary external edit makes the old descriptor/version stale.
    fs::write(&p, b"foreign").unwrap();
    error(&call(m, 15, 0, &io_body(h, 0, 8)), 16);
    ok(&release(m, h));
    attr.fill(0);
    attr[..4].copy_from_slice(&1u32.to_le_bytes());
    attr[68..72].copy_from_slice(&0o755u32.to_le_bytes());
    ok(&call(m, 4, a, &attr));
    assert_eq!(fs::metadata(&p).unwrap().mode() & 0o777, 0o755);
    assert_eq!(attr_mode(m, a), 0o100755);
    attr[..4].copy_from_slice(&2u32.to_le_bytes());
    error(&call(m, 4, a, &attr), 1);
    let h = open(m, a, 2);
    ok(&write(m, h, 0, b"pending"));
    ok(&rename(m, 1, b"other", b"public", 0));
    error(&release(m, h), 16);
    assert_eq!(fs::read(&p).unwrap(), b"123456");
}
fn attr_mode(m: &mut Mount, node: u64) -> u32 {
    attr(m, node, None).1
}
#[test]
fn invalid_name_sort_and_fuse_init_header() {
    let mut names = vec![
        b"Z".to_vec(),
        vec![0xff],
        "É".as_bytes().to_vec(),
        "😀".as_bytes().to_vec(),
        b"a".to_vec(),
    ];
    names.sort_by_cached_key(|n| sort_key(n));
    assert_eq!(
        names,
        vec![
            b"Z".to_vec(),
            b"a".to_vec(),
            "É".as_bytes().to_vec(),
            vec![0xff],
            "😀".as_bytes().to_vec()
        ]
    );
    let f = Fixture::new();
    let mut server = f.open(true);
    let m = &mut server.mounts[0];
    let mut init = [0u8; 16];
    init[..4].copy_from_slice(&7u32.to_le_bytes());
    init[4..8].copy_from_slice(&38u32.to_le_bytes());
    init[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
    let p = call(m, 26, 0, &init);
    let body = ok(&p);
    assert_eq!(body.len(), 64);
    assert_eq!(word(body, 4).unwrap(), 31);
    assert_eq!(word(body, 20).unwrap(), 131072);
    assert!(call(m, 2, 1, &[]).is_empty());
    assert!(call(m, 42, 1, &[]).is_empty());
}

#[test]
fn explicit_project_path_fixture_versioned_read_inverse_and_stale_writer() {
    let f = Fixture::new();
    let root = f.root();
    let host = root.to_str().unwrap();
    let raw =
        format!("root={host}/file\nliteral=/home/ubuntu/projects/project/keep\n").into_bytes();
    let shown =
        b"root=/home/ubuntu/projects/project/file\nliteral=/home/ubuntu/projects/project/keep\n";
    fs::write(root.join("projected"), &raw).unwrap();
    fs::write(
        root.join("binary"),
        [b"binary\0".as_slice(), host.as_bytes()].concat(),
    )
    .unwrap();
    let mut spec = f.spec(true);
    spec.policy = ContentPolicy::DisposableProjectPath;
    let mut server = FixtureFileServer::new(vec![spec]).unwrap();
    let m = &mut server.mounts[0];
    let node = lookup(m, 1, b"projected");
    assert_eq!(attr(m, node, None).0, shown.len() as u64);
    let a = open(m, node, 2);
    let b = open(m, node, 2);
    assert_eq!(read(m, a, 0, 500), shown);
    assert_eq!(read(m, a, 6, 9), shown[6..15]);
    ok(&write(m, a, shown.len() as u64, b"extra\n"));
    ok(&write(m, b, shown.len() as u64, b"stale\n"));
    assert_eq!(attr(m, node, Some(a)).0, shown.len() as u64 + 6);
    ok(&flush(m, a));
    assert_eq!(
        fs::read(root.join("projected")).unwrap(),
        [raw.as_slice(), b"extra\n"].concat()
    );
    error(&flush(m, b), 16);
    error(&release(m, b), 16);
    assert_eq!(read(m, a, 0, 500), [shown.as_slice(), b"extra\n"].concat());
    ok(&release(m, a));
    let bin = lookup(m, 1, b"binary");
    let h = open(m, bin, 0);
    assert_eq!(
        read(m, h, 0, 500),
        [b"binary\0".as_slice(), host.as_bytes()].concat()
    );
    ok(&release(m, h));
}
#[test]
fn explicit_project_path_fixture_save_by_rename_and_ambiguity() {
    let f = Fixture::new();
    let root = f.root();
    let host = root.to_str().unwrap();
    fs::write(root.join("save"), format!("config={host}/target\n")).unwrap();
    fs::write(root.join("stage"), b"").unwrap();
    let target = b"config=/home/ubuntu/projects/project/target\nnew\n";
    let ambiguous =
        format!("first={host}/x\nliteral=/home/ubuntu/projects/project/x\n").into_bytes();
    fs::write(root.join("ambiguous"), &ambiguous).unwrap();
    fs::write(
        root.join("bad-stage"),
        b"literal=/home/ubuntu/projects/project/x\nfirst=/home/ubuntu/projects/project/x\n",
    )
    .unwrap();
    fs::write(root.join("new-literal"), b"").unwrap();
    let mut spec = f.spec(true);
    spec.policy = ContentPolicy::DisposableProjectPath;
    let mut server = FixtureFileServer::new(vec![spec]).unwrap();
    let m = &mut server.mounts[0];
    let node = lookup(m, 1, b"stage");
    let h = open(m, node, 2);
    ok(&write(m, h, 0, target));
    ok(&flush(m, h));
    assert_eq!(fs::read(root.join("stage")).unwrap(), target);
    ok(&rename(m, 1, b"stage", b"save", 0));
    assert_eq!(lookup(m, 1, b"save"), node);
    assert_eq!(
        fs::read(root.join("save")).unwrap(),
        format!("config={host}/target\nnew\n").as_bytes()
    );
    ok(&write(m, h, target.len() as u64, b"tail\n"));
    ok(&flush(m, h));
    ok(&release(m, h));
    assert_eq!(
        fs::read(root.join("save")).unwrap(),
        format!("config={host}/target\nnew\ntail\n").as_bytes()
    );
    error(&rename(m, 1, b"bad-stage", b"ambiguous", 0), 22);
    assert_eq!(fs::read(root.join("ambiguous")).unwrap(), ambiguous);
    assert!(root.join("bad-stage").exists());
    let node = lookup(m, 1, b"new-literal");
    let h = open(m, node, 2);
    ok(&write(m, h, 0, b"/home/ubuntu/projects/project/new"));
    ok(&release(m, h));
    assert_eq!(
        fs::read(root.join("new-literal")).unwrap(),
        b"/home/ubuntu/projects/project/new"
    );
    assert!(!fs::read_dir(root).unwrap().any(|e| e
        .unwrap()
        .file_name()
        .to_string_lossy()
        .starts_with(".lyra-tmp-")));
}

#[test]
fn two_raw_mounts_keep_write_scope_and_filters_independent() {
    let a = Fixture::new();
    let b = Fixture::new();
    let mut rw = a.spec(true);
    rw.rules = 6;
    let mut ro = b.spec(false);
    ro.key = KEY2;
    let second = b.0.join("second");
    fs::rename(b.root(), &second).unwrap();
    ro.root = second.clone();
    for (root, public) in [
        (a.root(), b"rw".as_slice()),
        (second.clone(), b"ro".as_slice()),
    ] {
        fs::write(root.join("public"), public).unwrap();
        fs::write(root.join("ignored.txt"), b"fixture").unwrap();
        fs::write(root.join(".lyraignore"), b"ignored.txt\n").unwrap();
        fs::write(root.join(".env"), b"synthetic").unwrap();
    }
    let mut server = FixtureFileServer::new(vec![rw, ro]).unwrap();
    assert_eq!(server.keys, [KEY, KEY2]);
    let (a_mount, b_mount) = server.mounts.split_at_mut(1);
    let rw = &mut a_mount[0];
    let ro = &mut b_mount[0];
    error(&call(rw, 1, 1, b"ignored.txt\0"), 2);
    let ignored = lookup(ro, 1, b"ignored.txt");
    let ignored_handle = open(ro, ignored, 0);
    assert_eq!(read(ro, ignored_handle, 0, 20), b"fixture");
    for mount in [&mut *rw, &mut *ro] {
        error(&call(mount, 1, 1, b".env\0"), 2);
    }
    let left = lookup(rw, 1, b"public");
    let right = lookup(ro, 1, b"public");
    error(&call(ro, 14, right, &2u32.to_le_bytes()), 30);
    let left_handle = open(rw, left, 2);
    let right_handle = open(ro, right, 0);
    assert_eq!(read(ro, right_handle, 0, 10), b"ro");
    ok(&write(rw, left_handle, 0, b"RW"));
    ok(&flush(rw, left_handle));
    assert_eq!(fs::read(a.root().join("public")).unwrap(), b"RW");
    assert_eq!(fs::read(second.join("public")).unwrap(), b"ro");
    assert_eq!(read(ro, right_handle, 0, 10), b"ro");
}
