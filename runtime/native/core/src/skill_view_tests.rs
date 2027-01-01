use super::*;
use std::{
    fs,
    os::unix::fs::{symlink, DirBuilderExt, PermissionsExt},
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
};
static NEXT: AtomicU64 = AtomicU64::new(0);
struct Fixture {
    base: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let base = std::env::temp_dir().join(format!(
            "lyra-skill-view-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::DirBuilder::new().mode(0o700).create(&base).unwrap();
        let base = base.canonicalize().unwrap();
        for p in [
            "state",
            "state/skills",
            "state/skills/.lyra-skills",
            "state/skills/.lyra-skills/visible",
            "state/skills/.lyra-skills/disabled",
            "state/skills/.lyra-skills/orphan",
            "state/skills/.lyra-skills/visible/sub",
        ] {
            fs::DirBuilder::new()
                .mode(0o700)
                .create(base.join(p))
                .unwrap();
        }
        for p in ["visible", "disabled", "orphan"] {
            fs::write(
                base.join("state/skills/.lyra-skills")
                    .join(p)
                    .join("asset.bin"),
                b"raw\0\xffsample",
            )
            .unwrap();
        }
        fs::write(
            base.join("state/skills/.lyra-skills/visible/sub/é.txt"),
            "é",
        )
        .unwrap();
        Self { base }
    }
    fn root(&self) -> PathBuf {
        self.base.join("state/skills/.lyra-skills")
    }
    fn spec(&self) -> SkillMountSpec {
        let ident = |p: PathBuf| {
            let m = fs::metadata(p).unwrap();
            (m.dev(), m.ino())
        };
        let state = self.base.join("state");
        SkillMountSpec {
            state_root: state.clone(),
            state_identity: ident(state.clone()),
            skills_identity: ident(state.join("skills")),
            bundle_identity: ident(self.root()),
        }
    }
    fn receipt(&self, revision: u64, ids: &[&str]) -> Arc<RegistrySnapshot> {
        let raw = revision.to_le_bytes().to_vec();
        let version = FileVersion {
            dev: 1,
            ino: revision + 1,
            length: raw.len() as u64,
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
    fn view(&self) -> (SkillView, Arc<Mutex<SourceState>>) {
        let s = Arc::new(Mutex::new(SourceState {
            current: self.receipt(1, &["visible"]),
            next: None,
            calls: 0,
            fail: false,
        }));
        let v = SkillView::new(self.spec(), Box::new(Source(Arc::clone(&s)))).unwrap();
        (v, s)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}
struct SourceState {
    current: Arc<RegistrySnapshot>,
    next: Option<(u64, Arc<RegistrySnapshot>)>,
    calls: u64,
    fail: bool,
}
struct Source(Arc<Mutex<SourceState>>);
impl SkillRegistrySource for Source {
    fn snapshot(&mut self) -> io::Result<Arc<RegistrySnapshot>> {
        let mut s = self.0.lock().unwrap();
        s.calls += 1;
        if s.fail {
            return Err(unavailable());
        }
        if s.next.as_ref().is_some_and(|(at, _)| *at == s.calls) {
            s.current = s.next.take().unwrap().1;
        }
        Ok(s.current.clone())
    }
}
fn names(rows: Vec<(Vec<u8>, bool)>) -> BTreeSet<Vec<u8>> {
    rows.into_iter().map(|(n, _)| n).collect()
}
fn code<T>(result: io::Result<T>, expected: i32) {
    assert_eq!(result.err().unwrap().raw_os_error(), Some(expected));
}
#[test]
fn raw_read_and_dynamic_directory_permissions() {
    let f = Fixture::new();
    let root = f.root();
    fs::write(root.join("visible/.env"), b"secret").unwrap();
    fs::write(root.join("visible/.ſsh"), b"secret").unwrap();
    fs::write(root.join("visible/key.pem"), b"secret").unwrap();
    fs::write(root.join("visible/back\\slash"), b"secret").unwrap();
    fs::write(root.join("root-file"), b"secret").unwrap();
    symlink(f.base.join("state"), root.join("visible/link")).unwrap();
    fs::write(root.join("visible/hard"), b"hard").unwrap();
    fs::hard_link(root.join("visible/hard"), root.join("visible/other")).unwrap();
    let (mut v, s) = f.view();
    let dir = v.open_directory("").unwrap();
    assert_eq!(
        names(v.directory_names(&dir).unwrap()),
        BTreeSet::from([b"visible".to_vec()])
    );
    assert_eq!(
        names(v.names("visible").unwrap()),
        BTreeSet::from([b"asset.bin".to_vec(), b"sub".to_vec()])
    );
    for p in [
        "disabled/asset.bin",
        "orphan/asset.bin",
        "root-file",
        "visible/.env",
        "visible/.ſsh",
        "visible/key.pem",
        "visible/link",
        "visible/hard",
        "visible/other",
        "visible/back\\slash",
        "visible/../disabled/asset.bin",
        "visible//asset.bin",
        "/visible/asset.bin",
    ] {
        code(v.stat(p), libc::ENOENT);
    }
    for flags in [1, 2, 512] {
        code(v.open_file("visible/asset.bin", flags), libc::EROFS);
    }
    code(v.allow_write(), libc::EROFS);
    let h = v.open_file("visible/asset.bin", 0).unwrap();
    assert_eq!(h.open_flags(), DIRECT_IO);
    assert_eq!(v.read(&h, 0, 131072).unwrap(), b"raw\0\xffsample");
    assert_eq!(v.read(&h, 3, 2).unwrap(), b"\0\xff");
    assert!(v.read(&h, u64::MAX, 5).unwrap().is_empty());
    code(v.read(&h, 0, 131073), libc::EINVAL);
    let sub = v.open_directory("visible/sub").unwrap();
    assert_eq!(
        names(v.directory_names(&sub).unwrap()),
        BTreeSet::from(["é.txt".as_bytes().to_vec()])
    );
    s.lock().unwrap().current = f.receipt(2, &["disabled"]);
    assert_eq!(
        names(v.directory_names(&dir).unwrap()),
        BTreeSet::from([b"disabled".to_vec()])
    );
    code(v.directory_names(&sub), libc::ENOENT);
    code(v.read(&h, 0, 4), libc::ENOENT);
}
#[test]
fn revoke_during_read_even_cached_open_and_unchanged_id_receipt() {
    let f = Fixture::new();
    let (mut v, s) = f.view();
    let h = v.open_file("visible/asset.bin", 0).unwrap();
    {
        let mut source = s.lock().unwrap();
        let at = source.calls + 2;
        source.next = Some((at, f.receipt(2, &[])));
    }
    code(v.read(&h, 0, 8), libc::ESTALE);
    code(v.read(&h, 0, 8), libc::ENOENT);
    s.lock().unwrap().current = f.receipt(3, &["visible"]);
    assert_eq!(v.read(&h, 0, 3).unwrap(), b"raw");
    {
        let mut source = s.lock().unwrap();
        let at = source.calls + 2;
        source.next = Some((at, f.receipt(4, &["visible"])));
    }
    code(v.read(&h, 0, 8), libc::ESTALE);
    assert_eq!(v.read(&h, 0, 3).unwrap(), b"raw");
    s.lock().unwrap().fail = true;
    code(v.read(&h, 0, 8), libc::EIO);
    code(v.names(""), libc::EIO);
    assert!(v.stat("").unwrap().folder);
}
#[test]
fn exact_asset_replacement_link_and_scope_checks() {
    let f = Fixture::new();
    let (mut v, _) = f.view();
    let h = v.open_file("visible/asset.bin", 0).unwrap();
    let dir = v.open_directory("visible").unwrap();
    let path = f.root().join("visible/asset.bin");
    fs::write(&path, b"foreign").unwrap();
    code(v.read(&h, 0, 4), libc::ESTALE);
    let h = v.open_file("visible/asset.bin", 0).unwrap();
    fs::hard_link(&path, f.root().join("visible/new-link")).unwrap();
    code(v.read(&h, 0, 4), libc::ENOENT);
    let (mut other, _) = f.view();
    code(other.read(&h, 0, 1), libc::ESTALE);
    code(other.directory_names(&dir), libc::ESTALE);
    let root = f.root();
    fs::rename(&root, root.with_file_name("previous")).unwrap();
    fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    code(v.names(""), libc::EIO);
}
#[test]
fn invalid_receipts_and_unprivate_roots() {
    let f = Fixture::new();
    let id = f.spec().skills_identity;
    code(
        RegistrySnapshot::from_validated(id, None, None, BTreeSet::from(["visible".into()])),
        libc::EIO,
    );
    code(
        RegistrySnapshot::from_validated(
            id,
            Some(FileVersion::default()),
            Some(vec![0]),
            BTreeSet::new(),
        ),
        libc::EIO,
    );
    let raw = f.receipt(2, &["visible"]);
    let mut invalid = f.spec();
    invalid.skills_identity.1 += 1;
    let s = Arc::new(Mutex::new(SourceState {
        current: raw,
        next: None,
        calls: 0,
        fail: false,
    }));
    code(
        SkillView::new(invalid, Box::new(Source(s.clone()))),
        libc::EIO,
    );
    fs::set_permissions(f.root(), fs::Permissions::from_mode(0o755)).unwrap();
    code(SkillView::new(f.spec(), Box::new(Source(s))), libc::EIO);
}
