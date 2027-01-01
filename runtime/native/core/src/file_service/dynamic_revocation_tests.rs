use super::*;
use crate::file_service::ContentPolicy;
use std::{
    fs,
    io::{Cursor, Read},
    os::unix::fs::MetadataExt,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};
static NEXT: AtomicU64 = AtomicU64::new(0);
const BASE: [u8; 16] = *b"aaaaaaaaaaaaaaaa";
const CHILD: [u8; 16] = *b"bbbbbbbbbbbbbbbb";
const SECOND: [u8; 16] = *b"cccccccccccccccc";
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "lyra-revocable-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        for (name, data) in [
            ("base", &b"base"[..]),
            ("child", &b"child"[..]),
            ("other", &b"other"[..]),
        ] {
            let p = root.join(name);
            fs::create_dir(&p).unwrap();
            fs::write(p.join("file"), data).unwrap();
        }
        fs::create_dir(root.join("rules")).unwrap();
        Self(root)
    }
    fn spec(&self, key: [u8; 16], name: &str) -> FixtureSpec {
        let root = self.0.join(name);
        let st = fs::metadata(&root).unwrap();
        FixtureSpec {
            key,
            root,
            identity: (st.dev(), st.ino()),
            home: self.0.clone(),
            rule_temp: self.0.join("rules"),
            git: PathBuf::from("/usr/bin/git"),
            command_path: "/usr/bin:/bin".into(),
            rules: 4,
            writable: true,
            policy: ContentPolicy::DisposableRaw,
        }
    }
    fn table(&self) -> RevocableSlots {
        RevocableSlots::new(vec![self.spec(BASE, "base")]).unwrap()
    }
    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name).join("file")
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
fn append(t: &mut RevocableSlots, spec: FixtureSpec) {
    let next = t.prepare_append(spec).unwrap();
    assert_eq!(next.row().key, next.next.last().unwrap().key);
    t.publish_append(next).unwrap();
}
fn packet(op: u32, node: u64, body: &[u8]) -> Vec<u8> {
    let mut p = vec![0; 40 + body.len()];
    let n = p.len() as u32;
    p[..4].copy_from_slice(&n.to_le_bytes());
    p[4..8].copy_from_slice(&op.to_le_bytes());
    p[8..16].copy_from_slice(&123u64.to_le_bytes());
    p[16..24].copy_from_slice(&node.to_le_bytes());
    p[24..28].copy_from_slice(&1000u32.to_le_bytes());
    p[28..32].copy_from_slice(&1000u32.to_le_bytes());
    p[40..].copy_from_slice(body);
    p
}
fn io_packet(t: &mut RevocableSlots, key: [u8; 16], op: u32, node: u64, body: &[u8]) -> Vec<u8> {
    let p = packet(op, node, body);
    let mut input = Cursor::new([&key[..], &(p.len() as u32).to_le_bytes(), &p].concat());
    let mut scratch = vec![0; wire::LIMIT];
    let mut wire_key = [0; 16];
    let wire::Request::Packet { size, mount } =
        wire::read(&mut input, &mut wire_key, &mut scratch, t.keys()).unwrap()
    else {
        panic!("wrong frame")
    };
    let reply = t.request(mount, &wire_key, &mut scratch, size).unwrap();
    let n = t.finish(reply, &mut scratch).unwrap();
    let mut framed = vec![];
    wire::send(&mut framed, &scratch[..n]).unwrap();
    let mut stream = Cursor::new(framed);
    let mut len = [0; 4];
    stream.read_exact(&mut len).unwrap();
    assert_eq!(u32::from_le_bytes(len) as usize, n);
    let mut out = vec![0; n];
    stream.read_exact(&mut out).unwrap();
    out
}
fn errno(p: &[u8]) -> i32 {
    i32::from_le_bytes(p[4..8].try_into().unwrap())
}
fn okay(p: &[u8]) -> &[u8] {
    assert_eq!(errno(p), 0);
    assert_eq!(&p[8..16], &123u64.to_le_bytes());
    &p[16..]
}
fn u64val(p: &[u8]) -> u64 {
    u64::from_le_bytes(okay(p)[..8].try_into().unwrap())
}
fn body(fh: u64, n: u32) -> Vec<u8> {
    let mut b = vec![0; 40];
    b[..8].copy_from_slice(&fh.to_le_bytes());
    b[16..20].copy_from_slice(&n.to_le_bytes());
    b
}
fn open(t: &mut RevocableSlots, key: [u8; 16], flags: u32) -> (u64, u32) {
    let node = u64val(&io_packet(t, key, 1, 1, b"file\0"));
    let resp = io_packet(t, key, 14, node, &flags.to_le_bytes());
    let bytes = okay(&resp);
    (
        u64::from_le_bytes(bytes[..8].try_into().unwrap()),
        u32::from_le_bytes(bytes[8..12].try_into().unwrap()),
    )
}
#[test]
fn old_fd_denied_dirty_discard_base_and_other_handles_survive_exact_wire() {
    let f = Fixture::new();
    let mut t = f.table();
    let (base, flags) = open(&mut t, BASE, 2);
    assert_eq!(flags, 0);
    append(&mut t, f.spec(CHILD, "child"));
    append(&mut t, f.spec(SECOND, "other"));
    let (old, flags) = open(&mut t, CHILD, 2);
    assert_eq!(flags, 1);
    let (other, flags) = open(&mut t, SECOND, 2);
    assert_eq!(flags, 1);
    let mut dirty = body(old, 1);
    dirty.extend(b"X");
    okay(&io_packet(&mut t, CHILD, 16, 0, &dirty));
    assert_eq!(fs::read(f.file("child")).unwrap(), b"child");
    let keep = [t.active()[0].clone(), t.active()[2].clone()];
    let retire = t.prepare_retirement(&keep).unwrap().unwrap();
    assert!(retire.rows() == keep);
    t.publish_retirement(retire).unwrap();
    assert_eq!(t.keys(), &[BASE, CHILD, SECOND]);
    let cat = t.catalog().unwrap();
    assert!(!cat.windows(16).any(|s| s == CHILD));
    assert!(cat.windows(16).any(|s| s == BASE));
    assert!(cat.windows(16).any(|s| s == SECOND));
    for (op, b) in [
        (15, body(old, 99)),
        (16, dirty),
        (25, old.to_le_bytes().to_vec()),
        (18, old.to_le_bytes().to_vec()),
        (1, b"file\0".to_vec()),
    ] {
        let p = io_packet(&mut t, CHILD, op, 1, &b);
        assert_eq!((p.len(), errno(&p)), (16, -13));
    }
    assert!(io_packet(&mut t, CHILD, 2, 1, &[]).is_empty());
    assert!(io_packet(&mut t, CHILD, 42, 1, &[]).is_empty());
    assert_eq!(okay(&io_packet(&mut t, CHILD, 38, 1, &[])), b"");
    assert_eq!(
        okay(&io_packet(&mut t, BASE, 15, 0, &body(base, 99))),
        b"base"
    );
    assert_eq!(
        okay(&io_packet(&mut t, SECOND, 15, 0, &body(other, 99))),
        b"other"
    );
    let mut write = body(base, 1);
    write.extend(b"B");
    okay(&io_packet(&mut t, BASE, 16, 0, &write));
    okay(&io_packet(&mut t, BASE, 25, 0, &base.to_le_bytes()));
    assert_eq!(fs::read(f.file("base")).unwrap(), b"Base");
    assert!(t.prepare_append(f.spec(CHILD, "child")).is_err());
    assert!(t
        .prepare_append(f.spec(*b"dddddddddddddddd", "child"))
        .is_err());
    t.reset().unwrap();
    assert_eq!(fs::read(f.file("child")).unwrap(), b"child");
}
#[test]
fn postcheck_overwrites_old_positive_reply_and_changed_scope_never_maps() {
    let f = Fixture::new();
    let mut t = f.table();
    append(&mut t, f.spec(CHILD, "child"));
    let (h, _) = open(&mut t, CHILD, 0);
    let current = t.active().to_vec();
    let mut altered = current.clone();
    altered[1].writable = false;
    assert!(t.prepare_retirement(&altered).is_err());
    assert!(t.prepare_retirement(&current[1..]).is_err());
    assert!(t
        .prepare_retirement(&[current[1].clone(), current[0].clone()])
        .is_err());
    let p = packet(15, 0, &body(h, 99));
    let mut b = vec![0; wire::LIMIT];
    b[..p.len()].copy_from_slice(&p);
    let reply = t.request(1, &CHILD, &mut b, p.len()).unwrap();
    assert_eq!(&b[16..21], b"child");
    // Same-owner exact in-mutex after-read revocation before send.
    let retire = t.prepare_retirement(&current[..1]).unwrap().unwrap();
    t.publish_retirement(retire).unwrap();
    let n = t.finish(reply, &mut b).unwrap();
    assert_eq!(n, 16);
    assert_eq!(errno(&b), -13);
    assert!(t.prepare_retirement(&current).is_err());
    let mut input = Cursor::new([&b"dddddddddddddddd"[..], &40u32.to_le_bytes()].concat());
    let mut key = [0; 16];
    assert!(wire::read(&mut input, &mut key, &mut b, t.keys()).is_err());
    assert_eq!(input.position(), 20);
}
#[test]
fn stale_or_cross_generation_prepared_receipt_poison_and_no_replay() {
    let f = Fixture::new();
    let mut a = f.table();
    let mut b = f.table();
    let wrong = a.prepare_append(f.spec(CHILD, "child")).unwrap();
    assert!(b.publish_append(wrong).is_err());
    assert!(b.catalog().is_err());
    let one = a.prepare_append(f.spec(CHILD, "child")).unwrap();
    let duplicate = a.prepare_append(f.spec(CHILD, "child")).unwrap();
    a.publish_append(one).unwrap();
    assert!(a.publish_append(duplicate).is_err());
    assert!(a.catalog().is_err());
    let mut a = f.table();
    append(&mut a, f.spec(CHILD, "child"));
    let before = a.active()[..1].to_vec();
    let old = a.prepare_retirement(&before).unwrap().unwrap();
    let dup = a.prepare_retirement(&before).unwrap().unwrap();
    a.publish_retirement(old).unwrap();
    assert!(a.publish_retirement(dup).is_err());
    assert!(a.catalog().is_err());
}
#[test]
fn optional_create_is_direct_io_and_base_metadata_remains_unchanged() {
    let f = Fixture::new();
    let mut t = f.table();
    append(&mut t, f.spec(CHILD, "child"));
    let create = [
        &2u32.to_le_bytes()[..],
        &0o644u32.to_le_bytes(),
        &[0; 8],
        b"new\0",
    ]
    .concat();
    for (key, expected) in [(BASE, 0), (CHILD, 1)] {
        let response = io_packet(&mut t, key, 35, 1, &create);
        let body = okay(&response);
        assert_eq!(
            u32::from_le_bytes(body[136..140].try_into().unwrap()),
            expected
        );
        let fh = u64::from_le_bytes(body[128..136].try_into().unwrap());
        okay(&io_packet(&mut t, key, 18, 0, &fh.to_le_bytes()));
    }
}

#[test]
fn required_skill_slot_stays_exact_across_optional_attach_retire_and_disable() {
    use crate::{
        file_service_mutation::FileVersion,
        skill_view::{RegistrySnapshot, SkillMountSpec, SkillRegistrySource},
    };
    use std::{os::unix::fs::DirBuilderExt, sync::Mutex};
    struct Source(Arc<Mutex<Arc<RegistrySnapshot>>>);
    impl SkillRegistrySource for Source {
        fn snapshot(&mut self) -> io::Result<Arc<RegistrySnapshot>> {
            Ok(self.0.lock().unwrap().clone())
        }
    }
    let f = Fixture::new();
    let state = f.0.join("state");
    for leaf in [
        "state",
        "state/skills",
        "state/skills/.lyra-skills",
        "state/skills/.lyra-skills/visible",
    ] {
        fs::DirBuilder::new()
            .mode(0o700)
            .create(f.0.join(leaf))
            .unwrap();
    }
    fs::write(
        state.join("skills/.lyra-skills/visible/asset.bin"),
        b"raw\0\xff",
    )
    .unwrap();
    let id = |p: &std::path::Path| {
        let m = fs::metadata(p).unwrap();
        (m.dev(), m.ino())
    };
    let spec = SkillMountSpec {
        state_root: state.clone(),
        state_identity: id(&state),
        skills_identity: id(&state.join("skills")),
        bundle_identity: id(&state.join("skills/.lyra-skills")),
    };
    let directory = spec.skills_identity;
    let receipt = |rev: u64, enabled: bool| {
        Arc::new(
            RegistrySnapshot::from_validated(
                directory,
                Some(FileVersion {
                    dev: 1,
                    ino: rev + 1,
                    length: 8,
                    mode: 0o600,
                    ..FileVersion::default()
                }),
                Some(rev.to_le_bytes().to_vec()),
                if enabled {
                    ["visible".to_owned()].into_iter().collect()
                } else {
                    Default::default()
                },
            )
            .unwrap(),
        )
    };
    let source = Arc::new(Mutex::new(receipt(0, true)));
    let view = SkillView::new(spec, Box::new(Source(source.clone()))).unwrap();
    let mut t = RevocableSlots::new_with_skill(vec![f.spec(BASE, "base")], Some(view)).unwrap();
    assert_eq!(t.keys(), &[BASE, SKILL_KEY]);
    let (base, _) = open(&mut t, BASE, 2);
    let skill_node = |t: &mut RevocableSlots| {
        let dir = u64val(&io_packet(t, SKILL_KEY, 1, 1, b"visible\0"));
        u64val(&io_packet(t, SKILL_KEY, 1, dir, b"asset.bin\0"))
    };
    let node = skill_node(&mut t);
    assert_eq!(
        errno(&io_packet(&mut t, SKILL_KEY, 14, node, &2u32.to_le_bytes())),
        -30
    );
    let fh = u64val(&io_packet(&mut t, SKILL_KEY, 14, node, &0u32.to_le_bytes()));
    assert_eq!(
        okay(&io_packet(&mut t, SKILL_KEY, 15, 0, &body(fh, 99))),
        b"raw\0\xff"
    );
    append(&mut t, f.spec(CHILD, "child"));
    assert_eq!(t.keys(), &[BASE, SKILL_KEY, CHILD]);
    assert!(t.catalog().unwrap().starts_with(b"{\"fixture_revocation\":true,\"fixture_required\":[\"aaaaaaaaaaaaaaaa\",\"0000000000000001\"]"));
    let (child, flags) = open(&mut t, CHILD, 2);
    assert_eq!(flags, 1);
    assert_eq!(
        okay(&io_packet(&mut t, CHILD, 15, 0, &body(child, 99))),
        b"child"
    );
    *source.lock().unwrap() = receipt(1, false);
    assert_eq!(
        errno(&io_packet(&mut t, SKILL_KEY, 15, 0, &body(fh, 99))),
        -2
    );
    assert_eq!(
        okay(&io_packet(&mut t, BASE, 15, 0, &body(base, 99))),
        b"base"
    );
    assert_eq!(
        okay(&io_packet(&mut t, CHILD, 15, 0, &body(child, 99))),
        b"child"
    );
    *source.lock().unwrap() = receipt(2, true);
    let node = skill_node(&mut t);
    let new_fh = u64val(&io_packet(&mut t, SKILL_KEY, 14, node, &0u32.to_le_bytes()));
    let keep = [t.active()[0].clone()];
    let retire = t.prepare_retirement(&keep).unwrap().unwrap();
    t.publish_retirement(retire).unwrap();
    assert_eq!(t.keys(), &[BASE, SKILL_KEY, CHILD]); // stable tombstone
    assert_eq!(
        errno(&io_packet(&mut t, CHILD, 15, 0, &body(child, 99))),
        -13
    );
    assert_eq!(
        okay(&io_packet(&mut t, SKILL_KEY, 15, 0, &body(new_fh, 99))),
        b"raw\0\xff"
    );
    assert_eq!(
        okay(&io_packet(&mut t, BASE, 15, 0, &body(base, 99))),
        b"base"
    );
    assert!(t.prepare_append(f.spec(CHILD, "child")).is_err());
    assert!(t.prepare_append(f.spec(SKILL_KEY, "other")).is_err());
    t.reset().unwrap();
}
