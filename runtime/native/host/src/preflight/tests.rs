use super::*;
use std::{
    os::unix::{
        ffi::OsStringExt,
        fs::{symlink, PermissionsExt},
    },
    sync::atomic::{AtomicU64, Ordering},
};
static NEXT: AtomicU64 = AtomicU64::new(0);
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let p = std::env::temp_dir().join(format!(
            "lyra-native-preflight-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&p).unwrap();
        Self(p)
    }
    fn file(&self, name: impl AsRef<Path>, mode: u32) -> PathBuf {
        let p = self.0.join(name);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        // If ever executed, this would make the marker. Discovery must not.
        fs::write(&p, b"#!/bin/sh\ntouch PRELIGHT_TOOL_WAS_EXECUTED\n").unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(mode)).unwrap();
        p
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn run<'a>(
    f: &Fixture,
    system: &'a str,
    machine: &str,
    path: &OsStr,
    serial: bool,
) -> Result<Report<'a>> {
    probe(
        system,
        machine,
        &f.0,
        path,
        serial,
        Fixed {
            bin: &f.0.join("stock"),
            kvm: &f.0.join("kvm"),
        },
    )
}
#[test]
fn exact_fields_and_missing_tools_success() {
    let f = Fixture::new();
    let r = run(&f, "Darwin", "arm64", OsStr::new(""), true).unwrap();
    assert_eq!(r.system, "Darwin");
    assert_eq!(r.arch, "arm64");
    assert_eq!(r.acceleration, "hvf");
    assert!(r.qemu.is_none() && r.image_tool.is_none() && r.kvm_device.is_none());
    assert_eq!(r.iso_builder, Some(b"hdiutil".to_vec()));
    assert!(r.serial_socket && !r.host_shell && !r.local_ssh && !r.proxy);
    let r = run(&f, "Linux", "amd64", OsStr::new(""), false).unwrap();
    assert_eq!(r.arch, "amd64");
    assert_eq!(r.acceleration, "kvm");
    assert_eq!(r.kvm_device, Some(false));
    assert!(!r.serial_socket && r.iso_builder.is_none());
}
#[test]
fn actual_metadata_and_symlink_paths_without_execution() {
    let f = Fixture::new();
    let skip = f.file("first/qemu-system-aarch64", 0o600);
    let image = f.file("first/qemu-img", 0o700);
    let target = f.file("actual-qemu", 0o700);
    let second = f.0.join("second");
    fs::create_dir(&second).unwrap();
    symlink(&target, second.join("qemu-system-aarch64")).unwrap();
    f.file("shell/target/debug/lyra-shell-host", 0o700);
    f.file("stock/ssh", 0o600);
    f.file("stock/ssh-keygen", 0o600);
    f.file("stock/nc", 0o700);
    f.file("kvm", 0o600);
    let dirs = std::env::join_paths([skip.parent().unwrap(), &second]).unwrap();
    let r = run(&f, "Darwin", "aarch64", &dirs, true).unwrap();
    assert_eq!(r.qemu, Some(bytes(fs::canonicalize(target).unwrap())));
    assert_eq!(r.image_tool, Some(bytes(image)));
    assert!(r.host_shell && r.local_ssh && r.proxy);
    let r = run(&f, "Linux", "x86_64", &dirs, true).unwrap();
    assert!(!r.host_shell);
    assert_eq!(r.kvm_device, Some(true));
    assert!(r.qemu.is_none());
}
#[test]
fn byte_path_transport_and_non_executable_candidates() {
    let f = Fixture::new();
    let mut path = OsString::from("bad-");
    path.push(OsString::from_vec(vec![0xff]));
    let invalid = f.0.join(path);
    assert_eq!(bytes(invalid.clone()).last(), Some(&0xff));
    // APFS rejects malformed UTF-8 filenames; Linux may admit them. Byte
    // projection is verified above on both, plus actual filesystem below.
    let dir = match fs::create_dir(&invalid) {
        Ok(()) => invalid,
        Err(_) => {
            let valid = f.0.join("valid-目录");
            fs::create_dir(&valid).unwrap();
            valid
        }
    };
    let image = f.file(dir.join("qemu-img"), 0o700);
    fs::create_dir(dir.join("qemu-system-x86_64")).unwrap();
    f.file(dir.join("xorriso"), 0o600);
    let r = run(&f, "Linux", "AMD64", dir.as_os_str(), true).unwrap();
    assert_eq!(r.image_tool, Some(bytes(image)));
    assert!(r.qemu.is_none() && r.iso_builder.is_none());
}
#[test]
fn unsupported_target_errors_are_distinct() {
    let f = Fixture::new();
    assert!(matches!(
        run(&f, "Plan9", "arm64", OsStr::new(""), false),
        Err(Error::Project("Unsupported host platform"))
    ));
    assert!(matches!(
        run(&f, "Linux", "riscv64", OsStr::new(""), false),
        Err(Error::Project("Unsupported host CPU"))
    ));
}

#[test]
fn shared_target_matrix_preserves_all_existing_host_pairs() {
    for (system, accel) in [("Darwin", "hvf"), ("Windows", "whpx"), ("Linux", "kvm")] {
        for (arch, guest, cloud, machine) in [
            ("arm64", "aarch64", "arm64", "virt"),
            ("aarch64", "aarch64", "arm64", "virt"),
            ("AMD64", "x86_64", "amd64", "q35"),
            ("x86_64", "x86_64", "amd64", "q35"),
        ] {
            let t = HostTarget::from_platform(system, arch).unwrap();
            assert_eq!(
                (t.guest_arch, t.cloud_arch, t.accelerator, t.machine),
                (guest, cloud, accel, machine)
            );
        }
    }
}
