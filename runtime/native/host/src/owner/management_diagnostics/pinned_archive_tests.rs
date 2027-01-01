use super::*;
use std::{
    os::unix::fs::{symlink, DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
    time::Duration,
};

pub(crate) struct Fixture {
    temp: PathBuf,
    pub state: Arc<StateRoot>,
    pub archive: PathBuf,
    pub descriptor: PathBuf,
}
fn private_dir(path: &Path) {
    fs::DirBuilder::new().mode(0o700).create(path).unwrap();
}
fn write(path: &Path, data: &[u8]) {
    fs::write(path, data).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}
pub(crate) fn at() -> Instant {
    Instant::now() + Duration::from_secs(3)
}
impl Fixture {
    pub(crate) fn new(data: &[u8]) -> Self {
        let mut nonce = [0u8; 16];
        getrandom::getrandom(&mut nonce).unwrap();
        let temp = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("lyra-pinned-archive-{}", crate::hex(&nonce)));
        private_dir(&temp);
        let root = temp.join("state");
        let source = temp.join("source");
        let home = temp.join("home");
        for p in [
            &root,
            &source,
            &home,
            &root.join("cache"),
            &root.join("cache/paseo"),
        ] {
            private_dir(p);
        }
        let state = Arc::new(StateRoot::open(&root, &source, &home).unwrap());
        let archive = root.join("cache/paseo/paseo-0.22.3-arm64.tar.gz");
        let descriptor = root.join("cache/paseo/paseo-0.22.3-arm64.tar.json");
        write(&archive, data);
        write(&descriptor,serde_json::to_string(&serde_json::json!({"version":"0.22.3","arch":"arm64","size":data.len(),"sha256":crate::hex(&Sha256::digest(data))})).unwrap().as_bytes());
        Self {
            temp,
            state,
            archive,
            descriptor,
        }
    }
    pub(crate) fn capture(&self) -> PinnedArchive {
        PinnedArchive::capture(self.state.clone(), Architecture::Arm64, at()).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.temp).unwrap();
    }
}
#[test]
fn exact_pinned_bytes_preverified_chunked_digest_and_eof() {
    let data = b"synthetic archive bytes, no real package";
    let f = Fixture::new(data);
    let mut stream = f.capture().stream(at()).unwrap();
    let mut result = Vec::new();
    let mut chunk = [0; 7];
    loop {
        let n = stream.read_chunk(&mut chunk, at()).unwrap();
        if n == 0 {
            break;
        }
        result.extend_from_slice(&chunk[..n]);
    }
    assert_eq!(result, data);
    assert_eq!(
        stream.finish(at()).unwrap(),
        ArchiveBytes {
            size: data.len() as u64,
            digest: Sha256::digest(data).into()
        }
    );
}
#[test]
fn wrong_digest_metadata_link_and_deadline_reject_before_stream() {
    let f = Fixture::new(b"original");
    assert!(PinnedArchive::capture(f.state.clone(), Architecture::Amd64, at()).is_err());
    assert!(PinnedArchive::capture(f.state.clone(), Architecture::Arm64, Instant::now()).is_err());
    write(&f.archive, b"modified");
    assert!(PinnedArchive::capture(f.state.clone(), Architecture::Arm64, at()).is_err());
    write(&f.archive, b"original");
    let other = f.temp.join("linked");
    fs::hard_link(&f.archive, &other).unwrap();
    assert!(PinnedArchive::capture(f.state.clone(), Architecture::Arm64, at()).is_err());
    fs::remove_file(other).unwrap();
    let raw = fs::read(&f.descriptor).unwrap();
    let outside = f.temp.join("outside");
    write(&outside, &raw);
    fs::remove_file(&f.descriptor).unwrap();
    symlink(outside, &f.descriptor).unwrap();
    assert!(PinnedArchive::capture(f.state.clone(), Architecture::Arm64, at()).is_err());
}
#[test]
fn same_size_replacement_or_in_place_drift_after_preflight_fails_closed() {
    let f = Fixture::new(b"1234567890");
    let pin = f.capture();
    let old = f.temp.join("old");
    fs::rename(&f.archive, &old).unwrap();
    write(&f.archive, b"1234567890");
    assert!(pin.stream(at()).is_err());
    let mut stream = f.capture().stream(at()).unwrap();
    let mut chunk = [0; 5];
    assert_eq!(stream.read_chunk(&mut chunk, at()).unwrap(), 5);
    write(&f.archive, b"12345other");
    assert!(stream.read_chunk(&mut chunk, at()).is_err());
    assert!(stream.finish(at()).is_err());
}
#[test]
fn early_finish_descriptor_revision_and_deadline_no_positive_receipt() {
    let f = Fixture::new(b"1234567890");
    assert!(f.capture().stream(at()).unwrap().finish(at()).is_err());
    let stream = f.capture().stream(at()).unwrap();
    let bytes = fs::read(&f.descriptor).unwrap();
    let mut changed = bytes.clone();
    changed.push(b' ');
    write(&f.descriptor, &changed);
    write(&f.descriptor, &bytes);
    assert!(stream.verify(at()).is_err());
    let mut stream = f.capture().stream(at()).unwrap();
    assert!(stream.read_chunk(&mut [0; 5], Instant::now()).is_err());
}

#[test]
fn fixture_admission_rejects_other_valid_descriptors_and_size() {
    let raw = b"synthetic bytes";
    let f = Fixture::new(raw);
    let expected = ArchiveBytes {
        size: raw.len() as u64,
        digest: Sha256::digest(raw).into(),
    };
    assert!(
        PinnedArchive::capture_fixture(f.state.clone(), Architecture::Arm64, at(), expected)
            .is_ok()
    );
    assert!(PinnedArchive::capture_fixture(
        f.state.clone(),
        Architecture::Arm64,
        at(),
        ArchiveBytes {
            size: expected.size + 1,
            ..expected
        }
    )
    .is_err());
    assert!(PinnedArchive::capture_fixture(
        f.state.clone(),
        Architecture::Arm64,
        at(),
        ArchiveBytes {
            digest: [0; 32],
            ..expected
        }
    )
    .is_err());
}
