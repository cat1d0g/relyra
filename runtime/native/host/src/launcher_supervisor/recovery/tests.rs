use super::*;
use std::os::unix::fs::{symlink, DirBuilderExt, OpenOptionsExt, PermissionsExt};

struct Fixture(std::path::PathBuf);
impl Fixture {
    fn new() -> Self {
        let mut nonce = [0u8; 16];
        getrandom::getrandom(&mut nonce).unwrap();
        let path = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("lyra-recovery-fixture-{}", crate::hex(&nonce)));
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        let f = Self(path);
        f.file(".owner-state.lock", b"");
        f.dir("host-runtime");
        f.dir("vms");
        f.file("vms/preserved.qcow2", b"synthetic disk data");
        f
    }
    fn file(&self, name: &str, bytes: &[u8]) {
        let mut f = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(self.0.join(name))
            .unwrap();
        f.write_all(bytes).unwrap();
    }
    fn dir(&self, name: &str) {
        fs::DirBuilder::new()
            .mode(0o700)
            .create(self.0.join(name))
            .unwrap();
    }
    fn guard(&self) -> SupervisorLock {
        SupervisorLock::lock(&self.0).unwrap()
    }
    fn mark(&self, g: &SupervisorLock, b: Option<&Boot>) {
        self.file(".runtime-cleanup-required", b"");
        if let Some(b) = b {
            let m = openat(&g.dir, MARKER, libc::O_RDWR).unwrap();
            write(g, &m, b).unwrap();
        }
    }
    fn snapshot(&self) -> String {
        let p = format!("host-runtime/run-{}", "1".repeat(32));
        self.dir(&p);
        self.dir(&format!("{p}/runtime"));
        self.file(&format!("{p}/runtime/owner"), b"synthetic snapshot");
        p
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
fn boot(a: char) -> Boot {
    Boot::parse(&format!("{a}1111111-1111-1111-1111-111111111111")).unwrap()
}

#[test]
fn current_os_boot_identity_is_well_formed() {
    if cfg!(any(target_os = "linux", target_os = "macos")) {
        assert!(Boot::current().is_some());
    }
    assert!(Boot::parse("00000000-0000-0000-0000-000000000000").is_none());
    assert!(Boot::parse("not-a-boot").is_none());
}
#[test]
fn same_boot_never_clears_and_new_boot_retires_only_snapshot() {
    let f = Fixture::new();
    let snap = f.snapshot();
    let mut g = f.guard();
    let previous = boot('a');
    f.mark(&g, Some(&previous));
    assert!(recover(&mut g, Some(&previous)).is_err());
    assert!(f.0.join(&snap).exists());
    assert!(f.0.join(".runtime-cleanup-required").exists());
    assert!(recover(&mut g, None).is_err());
    recover(&mut g, Some(&boot('b'))).unwrap();
    assert!(!f.0.join(&snap).exists());
    assert!(!f.0.join(".runtime-cleanup-required").exists());
    assert_eq!(
        fs::read(f.0.join("vms/preserved.qcow2")).unwrap(),
        b"synthetic disk data"
    );
}
#[test]
fn legacy_marker_needs_one_observed_reboot() {
    let f = Fixture::new();
    let snap = f.snapshot();
    let mut g = f.guard();
    let current = boot('a');
    f.mark(&g, None);
    assert!(recover(&mut g, Some(&current)).is_err());
    let marker = openat(&g.dir, MARKER, libc::O_RDONLY).unwrap();
    assert_eq!(read(&g, &marker).unwrap(), Some(current.clone()));
    assert!(recover(&mut g, Some(&current)).is_err());
    assert!(f.0.join(&snap).exists());
    recover(&mut g, Some(&boot('b'))).unwrap();
    assert!(!f.0.join(&snap).exists());
}
#[test]
fn locked_owner_and_invalid_record_fail_closed() {
    let f = Fixture::new();
    let mut g = f.guard();
    let old = boot('a');
    f.mark(&g, Some(&old));
    let owner = owner_lock(&g).unwrap();
    assert!(recover(&mut g, Some(&boot('b'))).is_err());
    drop(owner);
    fs::write(f.0.join(".runtime-cleanup-required"), b"invalid").unwrap();
    assert!(recover(&mut g, Some(&boot('b'))).is_err());
    assert_eq!(
        fs::read(f.0.join(".runtime-cleanup-required")).unwrap(),
        b"invalid"
    );
}
#[test]
fn foreign_snapshot_or_link_prevents_any_deletion() {
    let f = Fixture::new();
    let s = f.snapshot();
    let mut g = f.guard();
    f.mark(&g, Some(&boot('a')));
    f.dir("host-runtime/other");
    assert!(recover(&mut g, Some(&boot('b'))).is_err());
    assert!(f.0.join(&s).exists());
    fs::remove_dir(f.0.join("host-runtime/other")).unwrap();
    symlink(f.0.join("vms"), f.0.join(&s).join("outside")).unwrap();
    assert!(recover(&mut g, Some(&boot('b'))).is_err());
    assert!(f.0.join(&s).exists());
    fs::remove_file(f.0.join(&s).join("outside")).unwrap();
    fs::set_permissions(
        f.0.join(&s).join("runtime/owner"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    assert!(recover(&mut g, Some(&boot('b'))).is_err());
    assert!(f.0.join(&s).exists());
}
#[test]
fn copied_record_and_replaced_marker_are_rejected() {
    let f = Fixture::new();
    let mut g = f.guard();
    f.mark(&g, Some(&boot('a')));
    let marker = f.0.join(".runtime-cleanup-required");
    let old = fs::read(&marker).unwrap();
    fs::rename(&marker, f.0.join("old-fence")).unwrap();
    f.file(".runtime-cleanup-required", &old);
    assert!(recover(&mut g, Some(&boot('b'))).is_err());
    assert!(marker.exists());
}
