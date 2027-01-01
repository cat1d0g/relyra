use super::*;
use crate::{
    file_service_mutation::FileVersion,
    share::skill_view::{RegistrySnapshot, SkillMountSpec, SkillRegistrySource, DIRECT_IO},
};
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
};
static NEXT: AtomicU64 = AtomicU64::new(0);
struct Fixture {
    base: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let base = std::env::temp_dir().join(format!(
            "lyra-skill-fuse-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        mkdir(&base);
        let base = base.canonicalize().unwrap();
        for p in [
            "state",
            "state/skills",
            "state/skills/.lyra-skills",
            "state/skills/.lyra-skills/visible",
            "state/skills/.lyra-skills/other",
            "state/skills/.lyra-skills/visible/sub",
        ] {
            mkdir(&base.join(p));
        }
        fs::write(
            base.join("state/skills/.lyra-skills/visible/asset.bin"),
            b"raw\0\xff",
        )
        .unwrap();
        fs::write(
            base.join("state/skills/.lyra-skills/visible/sub/É.txt"),
            b"text",
        )
        .unwrap();
        fs::write(
            base.join("state/skills/.lyra-skills/visible/.env"),
            b"hidden",
        )
        .unwrap();
        fs::write(
            base.join("state/skills/.lyra-skills/other/asset.bin"),
            b"other",
        )
        .unwrap();
        Self { base }
    }
    fn spec(&self) -> SkillMountSpec {
        let state = self.base.join("state");
        let skills = state.join("skills");
        let id = |p: &std::path::Path| {
            let m = fs::metadata(p).unwrap();
            (m.dev(), m.ino())
        };
        SkillMountSpec {
            state_root: state.clone(),
            state_identity: id(&state),
            skills_identity: id(&skills),
            bundle_identity: id(&skills.join(".lyra-skills")),
        }
    }
    fn receipt(&self, revision: u64, ids: &[&str]) -> Arc<RegistrySnapshot> {
        let raw = revision.to_le_bytes().to_vec();
        let version = FileVersion {
            dev: 1,
            ino: revision + 1,
            length: 8,
            mode: 0o600,
            ..FileVersion::default()
        };
        Arc::new(
            RegistrySnapshot::from_validated(
                self.spec().skills_identity,
                Some(version),
                Some(raw),
                ids.iter().map(|s| s.to_string()).collect(),
            )
            .unwrap(),
        )
    }
    fn mount(&self) -> (SkillMount, Arc<Mutex<SourceState>>) {
        let s = Arc::new(Mutex::new(SourceState {
            current: self.receipt(0, &["visible"]),
            next: None,
            calls: 0,
        }));
        let view = SkillView::new(self.spec(), Box::new(Source(Arc::clone(&s)))).unwrap();
        (SkillMount::new(view), s)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}
fn mkdir(p: &std::path::Path) {
    fs::DirBuilder::new().mode(0o700).create(p).unwrap();
}
struct SourceState {
    current: Arc<RegistrySnapshot>,
    next: Option<(u64, Arc<RegistrySnapshot>)>,
    calls: u64,
}
struct Source(Arc<Mutex<SourceState>>);
impl SkillRegistrySource for Source {
    fn snapshot(&mut self) -> io::Result<Arc<RegistrySnapshot>> {
        let mut s = self.0.lock().unwrap();
        s.calls += 1;
        if s.next.as_ref().is_some_and(|(at, _)| *at == s.calls) {
            s.current = s.next.take().unwrap().1;
        }
        Ok(s.current.clone())
    }
}
fn request(m: &mut SkillMount, op: u32, node: u64, body: &[u8]) -> Vec<u8> {
    let n = 40 + body.len();
    let mut packet = vec![0; wire::LIMIT];
    packet[..4].copy_from_slice(&(n as u32).to_le_bytes());
    packet[4..8].copy_from_slice(&op.to_le_bytes());
    packet[8..16].copy_from_slice(&42u64.to_le_bytes());
    packet[16..24].copy_from_slice(&node.to_le_bytes());
    packet[40..n].copy_from_slice(body);
    let len = m.request(&mut packet, n).unwrap();
    packet.truncate(len);
    if len != 0 {
        assert_eq!(word(&packet, 0).unwrap() as usize, len);
        assert_eq!(wide(&packet, 8).unwrap(), 42);
    }
    packet
}
fn ok(p: &[u8]) -> &[u8] {
    assert_eq!(
        word(p, 4).unwrap(),
        0,
        "unexpected errno {}",
        word(p, 4).unwrap() as i32
    );
    &p[16..]
}
fn error(p: &[u8], code: i32) {
    assert_eq!(p.len(), 16);
    assert_eq!(word(p, 4).unwrap() as i32, -code);
}
fn lookup(m: &mut SkillMount, node: u64, name: &[u8]) -> u64 {
    let p = request(m, 1, node, &[name, b"\0"].concat());
    assert_eq!(p.len(), 144);
    wide(ok(&p), 0).unwrap()
}
fn opendir(m: &mut SkillMount, node: u64) -> u64 {
    wide(ok(&request(m, 27, node, &[])), 0).unwrap()
}
fn open(m: &mut SkillMount, node: u64) -> u64 {
    let p = request(m, 14, node, &0u32.to_le_bytes());
    let b = ok(&p);
    assert_eq!(word(b, 8).unwrap(), DIRECT_IO);
    wide(b, 0).unwrap()
}
fn body(fh: u64, offset: u64, size: u32) -> Vec<u8> {
    let mut b = [0; 40];
    b[..8].copy_from_slice(&fh.to_le_bytes());
    b[8..16].copy_from_slice(&offset.to_le_bytes());
    b[16..20].copy_from_slice(&size.to_le_bytes());
    b.to_vec()
}
fn read(m: &mut SkillMount, fh: u64, offset: u64, size: u32) -> Vec<u8> {
    request(m, 15, 0, &body(fh, offset, size))
}
fn dirs(p: &[u8]) -> Vec<Vec<u8>> {
    let mut rows = Vec::new();
    let mut p = ok(p);
    while !p.is_empty() {
        let n = word(p, 16).unwrap() as usize;
        rows.push(p[24..24 + n].to_vec());
        p = &p[(24 + n + 7) & !7..];
    }
    rows
}
#[test]
fn dynamic_dir_and_direct_io_old_handles_revoke_before_and_after_read() {
    let f = Fixture::new();
    let (mut m, s) = f.mount();
    let root = opendir(&mut m, 1);
    let before = dirs(&request(&mut m, 28, 0, &body(root, 0, 4096)));
    assert_eq!(
        before,
        vec![b".".to_vec(), b"..".to_vec(), b"visible".to_vec()]
    );
    let visible = lookup(&mut m, 1, b"visible");
    error(&request(&mut m, 1, 1, b"other\0"), 2);
    error(&request(&mut m, 1, visible, b".env\0"), 2);
    let dir = opendir(&mut m, visible);
    let node = lookup(&mut m, visible, b"asset.bin");
    let fh = open(&mut m, node);
    assert_eq!(ok(&read(&mut m, fh, 0, 99)), b"raw\0\xff");
    assert_eq!(ok(&read(&mut m, fh, 3, 2)), b"\0\xff");
    assert_eq!(
        dirs(&request(&mut m, 28, 0, &body(dir, 0, 4096))),
        vec![
            b".".to_vec(),
            b"..".to_vec(),
            b"asset.bin".to_vec(),
            b"sub".to_vec()
        ]
    );
    {
        let mut s = s.lock().unwrap();
        let at = s.calls + 2;
        s.next = Some((at, f.receipt(1, &["other"])));
    }
    error(&read(&mut m, fh, 0, 99), 116); // no bytes after post-read revocation
    error(&read(&mut m, fh, 0, 99), 2);
    error(&request(&mut m, 28, 0, &body(dir, 0, 4096)), 2);
    error(&request(&mut m, 3, node, &[0; 16]), 2);
    let rows = dirs(&request(&mut m, 28, 0, &body(root, 0, 4096)));
    assert_eq!(rows, vec![b".".to_vec(), b"..".to_vec(), b"other".to_vec()]);
    let other = lookup(&mut m, 1, b"other");
    let n = lookup(&mut m, other, b"asset.bin");
    let other_fh = open(&mut m, n);
    assert_eq!(ok(&read(&mut m, other_fh, 0, 8)), b"other");
    ok(&request(&mut m, 18, 0, &fh.to_le_bytes()));
    error(&read(&mut m, fh, 0, 8), 116);
    ok(&request(&mut m, 29, 0, &dir.to_le_bytes()));
    error(&request(&mut m, 28, 0, &body(dir, 0, 4096)), 116);
    m.reset();
    error(&read(&mut m, other_fh, 0, 8), 116);
    assert!(m.handles.is_empty());
}
#[test]
fn readonly_attr_mutations_bounds_and_wrong_kind() {
    let f = Fixture::new();
    let (mut m, _) = f.mount();
    let visible = lookup(&mut m, 1, b"visible");
    let node = lookup(&mut m, visible, b"asset.bin");
    let p = request(&mut m, 3, node, &[0; 16]);
    let b = ok(&p);
    assert_eq!(wide(b, 24).unwrap(), 5);
    assert_eq!(word(b, 76).unwrap() & 0o222, 0);
    for flags in [1u32, 2, 512] {
        error(&request(&mut m, 14, node, &flags.to_le_bytes()), 30);
    }
    error(&request(&mut m, 4, node, &[0; 88]), 30);
    error(&request(&mut m, 10, visible, b"asset.bin\0"), 30);
    let create = [
        &2u32.to_le_bytes()[..],
        &0o644u32.to_le_bytes(),
        &[0; 8],
        b"new\0",
    ]
    .concat();
    error(&request(&mut m, 35, visible, &create), 30);
    let rename = [
        &visible.to_le_bytes()[..],
        &0u32.to_le_bytes(),
        &[0; 4],
        b"asset.bin\0new\0",
    ]
    .concat();
    error(&request(&mut m, 45, visible, &rename), 30);
    let fh = open(&mut m, node);
    error(
        &request(&mut m, 16, 0, &[body(fh, 0, 1).as_slice(), b"x"].concat()),
        9,
    );
    error(&read(&mut m, fh, 0, 131073), 22);
    error(&request(&mut m, 16, 0, &body(fh, 0, 1)), 22);
    error(&request(&mut m, 28, 0, &body(fh, 0, 4096)), 116);
    error(&request(&mut m, 29, 0, &fh.to_le_bytes()), 9);
    let dir = opendir(&mut m, visible);
    error(&read(&mut m, dir, 0, 1), 116);
    error(&request(&mut m, 18, 0, &dir.to_le_bytes()), 9);
    ok(&request(&mut m, 25, 0, &fh.to_le_bytes()));
    ok(&request(&mut m, 18, 0, &fh.to_le_bytes()));
    assert_eq!(
        fs::read(f.base.join("state/skills/.lyra-skills/visible/asset.bin")).unwrap(),
        b"raw\0\xff"
    );
}
