use super::*;
use std::{
    os::unix::fs::{symlink, DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
};
struct Fixture {
    temp: PathBuf,
    state: StateRoot,
}
fn dir(path: &Path) {
    fs::DirBuilder::new().mode(0o700).create(path).unwrap();
}
fn write(path: &Path, raw: &[u8], mode: u32) {
    fs::write(path, raw).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}
impl Fixture {
    fn new() -> Self {
        let mut nonce = [0u8; 16];
        getrandom::getrandom(&mut nonce).unwrap();
        let temp = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("lyra-cache-status-{}", crate::hex(&nonce)));
        dir(&temp);
        for p in [
            "root",
            "source",
            "home",
            "root/cache",
            "root/cache/images",
            "root/cache/paseo",
        ] {
            dir(&temp.join(p));
        }
        let state =
            StateRoot::open(&temp.join("root"), &temp.join("source"), &temp.join("home")).unwrap();
        Self { temp, state }
    }
    fn image(&self, arch: &str) -> PathBuf {
        self.state
            .path()
            .join("cache/images")
            .join(disk_provision::release_for(arch).unwrap().0)
    }
    fn bundle(&self, arch: &str) -> (PathBuf, PathBuf) {
        let p = self
            .state
            .path()
            .join("cache/paseo")
            .join(format!("paseo-0.22.3-{arch}.tar.gz"));
        let desc = p.with_extension("json");
        (p, desc)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.temp).unwrap();
    }
}
#[test]
fn exact_fixed_arch_image_catalog_is_presence_only_and_rejects_bad_leaves() {
    let f = Fixture::new();
    for (arch, name) in [
        (Architecture::Arm64, "arm64"),
        (Architecture::Amd64, "amd64"),
    ] {
        let p = f.image(name);
        assert!(!image_present(&f.state, arch));
        // Empty regular files still count as present (not valid image content).
        write(&p, b"", 0o644);
        assert!(image_present(&f.state, arch));
        File::options()
            .write(true)
            .open(&p)
            .unwrap()
            .set_len(1 << 30)
            .unwrap();
        assert!(image_present(&f.state, arch));
        fs::set_permissions(&p, fs::Permissions::from_mode(0o666)).unwrap();
        assert!(!image_present(&f.state, arch));
        fs::set_permissions(&p, fs::Permissions::from_mode(0o400)).unwrap();
        let other = f.temp.join("other");
        fs::hard_link(&p, &other).unwrap();
        assert!(!image_present(&f.state, arch));
        fs::remove_file(other).unwrap();
        let old = f.temp.join("old");
        fs::rename(&p, &old).unwrap();
        symlink(&old, &p).unwrap();
        assert!(!image_present(&f.state, arch));
        fs::remove_file(&p).unwrap();
        fs::rename(old, &p).unwrap();
        assert!(image_observation(&f.state, arch, || {
            let old = f.temp.join("raced");
            fs::rename(&p, &old).unwrap();
            write(&p, b"same nominal leaf", 0o400);
        })
        .is_err());
        fs::remove_file(f.temp.join("raced")).unwrap();
    }
    let target = HostTarget::current().unwrap();
    let (_, recipe) = qemu(&f.state, &target).unwrap();
    assert_eq!(recipe["architecture"], target.cloud_arch);
    assert!(recipe.get("verified_sha256").is_none());
    assert!(recipe.get("disk_gib").is_none());
    let old = f.state.path().join("cache/old-images");
    let images = f.state.path().join("cache/images");
    fs::rename(&images, &old).unwrap();
    symlink(&old, &images).unwrap();
    assert!(!qemu(&f.state, &target).unwrap().0);
}
#[test]
fn exact_paseo_metadata_only_uses_fixed_leaves_both_arches() {
    let f = Fixture::new();
    for (arch, name) in [
        (Architecture::Arm64, "arm64"),
        (Architecture::Amd64, "amd64"),
    ] {
        let (p, d) = f.bundle(name);
        assert!(!paseo(&f.state, arch).unwrap());
        write(&p, b"", 0o600);
        let image = File::options().write(true).open(&p).unwrap();
        image.set_len((1 << 30) - 1).unwrap();
        let raw=serde_json::to_vec(&json!({"version":"0.22.3","arch":name,"size":(1u64<<30)-1,"sha256":"not-verified-by-status"})).unwrap();
        write(&d, &raw, 0o600);
        assert!(paseo(&f.state, arch).unwrap());
        image.set_len(1 << 30).unwrap();
        assert!(!paseo(&f.state, arch).unwrap());
        image.set_len((1 << 30) - 1).unwrap();
        write(&d, b"{}", 0o600);
        assert!(!paseo(&f.state, arch).unwrap());
        write(&d, &raw, 0o600);
        assert!(paseo(&f.state, arch).unwrap());
        fs::set_permissions(&d, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!paseo(&f.state, arch).unwrap());
        fs::set_permissions(&d, fs::Permissions::from_mode(0o600)).unwrap();
        let other = f.temp.join("other");
        fs::hard_link(&d, &other).unwrap();
        assert!(!paseo(&f.state, arch).unwrap());
        fs::remove_file(other).unwrap();
        let raw = fs::read(&d).unwrap();
        let old = f.temp.join("old");
        fs::rename(&d, &old).unwrap();
        symlink(&old, &d).unwrap();
        assert!(!paseo(&f.state, arch).unwrap());
        fs::remove_file(&d).unwrap();
        write(&d, &raw, 0o600);
        fs::remove_file(old).unwrap();
    }
}
#[test]
fn rpc_exact_metadata_only_schema_and_no_arbitrary_paths() {
    let f = Fixture::new();
    let h = json!({"op":"cache-status","id":1,"kind":"qemu"});
    assert!(rpc(&f.state, &h, b"").is_ok());
    assert!(rpc(&f.state, &h, b"x").is_err());
    for bad in [
        json!({"op":"cache-status","id":1,"kind":"qemu","arch":"arm64"}),
        json!({"op":"cache-status","id":1,"kind":"paseo","arch":"../../escaped"}),
        json!({"op":"cache-status","id":1,"kind":"paseo","path":"/tmp"}),
        json!({"op":"cache-status","id":1,"kind":"qemu","path":"/tmp"}),
    ] {
        assert!(rpc(&f.state, &bad, b"").is_err());
    }
    let (_, raw) = rpc(
        &f.state,
        &json!({"op":"cache-status","id":1,"kind":"paseo","arch":"arm64"}),
        b"",
    )
    .unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&raw).unwrap(),
        json!({"bundle_ready":false})
    );
}
