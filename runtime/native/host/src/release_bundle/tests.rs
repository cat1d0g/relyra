use super::*;
use std::os::unix::fs::{symlink, DirBuilderExt};
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let mut r = [0u8; 16];
        getrandom::getrandom(&mut r).unwrap();
        let p = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("lyra-native-bundle-tests-{}", crate::hex(&r)));
        fs::DirBuilder::new().mode(0o700).create(&p).unwrap();
        Self(p)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
const STAMP: Time = Time {
    sec: 1771234567,
    nsec: 0,
};
fn guest(arch: Arch, interpreter: bool) -> Vec<u8> {
    let mut b = vec![0u8; 120];
    b[..6].copy_from_slice(b"\x7fELF\x02\x01");
    b[16..18].copy_from_slice(&2u16.to_le_bytes());
    b[18..20].copy_from_slice(&arch.machine().to_le_bytes());
    b[32..40].copy_from_slice(&64u64.to_le_bytes());
    b[54..56].copy_from_slice(&56u16.to_le_bytes());
    b[56..58].copy_from_slice(&1u16.to_le_bytes());
    b[64..68].copy_from_slice(&(if interpreter { 3u32 } else { 1u32 }).to_le_bytes());
    b
}
fn host_fixture(t: Target) -> Vec<u8> {
    if t.platform == Platform::Linux {
        return guest(t.arch, true);
    }
    let mut b = vec![0; 40];
    b[..4].copy_from_slice(&0xfeedfacfu32.to_le_bytes());
    b[4..8].copy_from_slice(
        &(if t.arch == Arch::Arm64 {
            0x0100000cu32
        } else {
            0x01000007u32
        })
        .to_le_bytes(),
    );
    b[12..16].copy_from_slice(&2u32.to_le_bytes());
    b[16..20].copy_from_slice(&1u32.to_le_bytes());
    b[20..24].copy_from_slice(&8u32.to_le_bytes());
    b[36..40].copy_from_slice(&8u32.to_le_bytes());
    b
}
fn private_dirs(root: &Path, rel: &Path) {
    let mut p = root.to_owned();
    for c in rel.components() {
        p.push(c);
        if !p.exists() {
            fs::DirBuilder::new().mode(0o700).create(&p).unwrap();
        }
    }
}
fn file(path: &Path, data: &[u8], mode: u32, t: Time) {
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(path)
        .unwrap();
    f.set_permissions(fs::Permissions::from_mode(mode)).unwrap();
    f.write_all(data).unwrap();
    t.apply(&f).unwrap();
}
fn inputs(path: &Path, t: Target, gateway: bool) {
    fs::DirBuilder::new().mode(0o700).create(path).unwrap();
    for s in specs(t, gateway, false) {
        let rel = Path::new(&s.path);
        private_dirs(path, rel.parent().unwrap());
        let data = match s.kind {
            Kind::Host => host_fixture(t),
            Kind::Guest => guest(t.arch, false),
            _ => format!("only synthetic content for {}", s.path).into_bytes(),
        };
        file(&path.join(rel), &data, s.mode, STAMP);
    }
}
#[test]
fn exact_bundle_pin_copy_and_platform() {
    for target in [
        Target {
            platform: Platform::Darwin,
            arch: Arch::Arm64,
        },
        Target {
            platform: Platform::Linux,
            arch: Arch::X64,
        },
    ] {
        let tmp = Temp::new();
        let input = tmp.0.join("input");
        let out = tmp.0.join("bundle");
        let copy = tmp.0.join("copy");
        inputs(&input, target, true);
        let pin = build(&input, &out, target, true).unwrap();
        let v = VerifiedBundle::verify(&out, &pin, target, true).unwrap();
        assert_eq!(v.pin(), pin);
        assert!(v.has_gateway());
        v.materialize(&copy).unwrap();
        assert_eq!(
            fs::read(out.join(MANIFEST)).unwrap(),
            fs::read(copy.join(MANIFEST)).unwrap()
        );
        let v2 = VerifiedBundle::verify(&copy, &pin, target, true).unwrap();
        for e in v2.manifest.entries {
            assert_eq!(
                fs::read(out.join(&e.path)).unwrap(),
                fs::read(copy.join(&e.path)).unwrap()
            );
        }
        assert!(build(&input, &out, target, true).is_err());
        assert!(VerifiedBundle::verify(&out, &"0".repeat(64), target, true).is_err());
        let wrong = Target {
            platform: target.platform,
            arch: if target.arch == Arch::Arm64 {
                Arch::X64
            } else {
                Arch::Arm64
            },
        };
        assert!(VerifiedBundle::verify(&out, &pin, wrong, true).is_err());
    }
}
#[test]
fn missing_stale_wrong_arch_and_unknown_inputs() {
    let t = Target::current().unwrap();
    for case in [
        "missing",
        "stale",
        "guest-arch",
        "guest-dynamic",
        "host-arch",
        "extra",
        "dirlink",
        "filelink",
        "hardlink",
        "mode",
    ] {
        let tmp = Temp::new();
        let src = tmp.0.join("source");
        let out = tmp.0.join("bundle");
        inputs(&src, t, true);
        let relay = src.join(t.relay());
        match case {
            "missing" => fs::remove_file(src.join(t.dispatch())).unwrap(),
            "stale" => {
                let f = File::open(src.join("gateway/main.go")).unwrap();
                Time {
                    sec: STAMP.sec + 1,
                    nsec: 0,
                }
                .apply(&f)
                .unwrap();
            }
            "guest-arch" | "guest-dynamic" => {
                fs::remove_file(&relay).unwrap();
                file(
                    &relay,
                    &guest(
                        if case == "guest-arch" {
                            if t.arch == Arch::Arm64 {
                                Arch::X64
                            } else {
                                Arch::Arm64
                            }
                        } else {
                            t.arch
                        },
                        case == "guest-dynamic",
                    ),
                    0o700,
                    STAMP,
                );
            }
            "host-arch" => {
                let p = src.join("native/lyra-runtime");
                fs::remove_file(&p).unwrap();
                file(
                    &p,
                    &host_fixture(Target {
                        platform: t.platform,
                        arch: if t.arch == Arch::Arm64 {
                            Arch::X64
                        } else {
                            Arch::Arm64
                        },
                    }),
                    0o700,
                    STAMP,
                );
            }
            "extra" => fs::write(src.join("secret.txt"), b"synthetic extra").unwrap(),
            "dirlink" => {
                let p = src.join("ui/vendor");
                let dest = tmp.0.join("outside");
                fs::rename(&p, &dest).unwrap();
                symlink(&dest, &p).unwrap();
            }
            "filelink" => {
                fs::remove_file(&relay).unwrap();
                symlink(src.join(t.dispatch()), &relay).unwrap();
            }
            "hardlink" => {
                fs::remove_file(&relay).unwrap();
                fs::hard_link(src.join(t.dispatch()), &relay).unwrap();
            }
            "mode" => fs::set_permissions(&relay, fs::Permissions::from_mode(0o755)).unwrap(),
            _ => unreachable!(),
        }
        assert!(build(&src, &out, t, true).is_err(), "{case}");
        assert!(!out.exists());
    }
}
#[test]
fn verifier_rejects_tamper_missing_unknown_links_special_modes() {
    let t = Target::current().unwrap();
    for case in [
        "tamper",
        "missing",
        "extra",
        "link",
        "hardlink",
        "special",
        "mtime",
        "manifest",
        "duplicate",
        "traversal",
        "dir-mode",
    ] {
        let tmp = Temp::new();
        let input = tmp.0.join("input");
        let out = tmp.0.join("bundle");
        inputs(&input, t, false);
        let mut pin = build(&input, &out, t, false).unwrap();
        assert!(VerifiedBundle::verify(&out, &pin, t, true).is_err());
        let p = out.join("ui/app.js");
        match case {
            "tamper" => {
                let mut b = fs::read(&p).unwrap();
                b[0] ^= 1;
                fs::write(&p, b).unwrap();
                Time {
                    sec: STAMP.sec,
                    nsec: 0,
                }
                .apply(&File::open(&p).unwrap())
                .unwrap();
            }
            "missing" => fs::remove_file(&p).unwrap(),
            "extra" => fs::write(out.join("other"), b"extra").unwrap(),
            "link" => {
                fs::remove_file(&p).unwrap();
                symlink(out.join("ui/style.css"), &p).unwrap();
            }
            "hardlink" => {
                fs::remove_file(&p).unwrap();
                fs::hard_link(out.join("ui/style.css"), &p).unwrap();
            }
            "special" => fs::set_permissions(&p, fs::Permissions::from_mode(0o4600)).unwrap(),
            "mtime" => Time {
                sec: STAMP.sec + 1,
                nsec: 0,
            }
            .apply(&File::open(&p).unwrap())
            .unwrap(),
            "manifest" => fs::write(out.join(MANIFEST), b"{}").unwrap(),
            "duplicate" => {
                let p = out.join(MANIFEST);
                let text = fs::read_to_string(&p).unwrap();
                let b = format!("{{\"version\":1,{}", &text[1..]).into_bytes();
                fs::write(p, &b).unwrap();
                pin = digest(&b);
            }
            "traversal" => {
                let p = out.join(MANIFEST);
                let mut v: serde_json::Value =
                    serde_json::from_slice(&fs::read(&p).unwrap()).unwrap();
                v["entries"][0]["path"] = serde_json::json!("../state/private");
                let b = serde_json::to_vec(&v).unwrap();
                fs::write(p, &b).unwrap();
                pin = digest(&b);
            }
            "dir-mode" => {
                fs::set_permissions(out.join("ui"), fs::Permissions::from_mode(0o755)).unwrap()
            }
            _ => unreachable!(),
        }
        assert!(
            VerifiedBundle::verify(&out, &pin, t, false).is_err(),
            "{case}"
        );
    }
}
#[test]
fn gzip_receipt_crosschecks_raw_and_exact_previous_header() {
    let raw = b"original\x00\xff mount binary bytes";
    let receipt = relay::receipt(raw).unwrap();
    relay::verify(raw, &receipt).unwrap();
    assert!(relay::verify(b"different", &receipt).is_err());
    let mut v: serde_json::Value = serde_json::from_slice(&receipt).unwrap();
    let mut b = v["encoded"].as_str().unwrap().as_bytes().to_vec();
    b[20] = if b[20] == b'A' { b'B' } else { b'A' };
    v["encoded"] = serde_json::json!(String::from_utf8(b).unwrap());
    assert!(relay::verify(raw, &serde_json::to_vec(&v).unwrap()).is_err());
}
#[test]
#[ignore = "explicit actual prebuilt artifact and Python oracle fixture"]
fn actual_offline_release_artifacts_and_python_gzip_oracle() {
    let root = std::env::var_os("LYRA_BUNDLE_ACTUAL_INPUT").expect("explicit actual fixture");
    let root = PathBuf::from(root);
    let t = Target::current().unwrap();
    let tmp = Temp::new();
    let out = tmp.0.join("bundle");
    let pin = build(&root, &out, t, true).unwrap();
    let v = VerifiedBundle::verify(&out, &pin, t, true).unwrap();
    let oracle = std::env::var_os("LYRA_BUNDLE_ORACLE").unwrap();
    assert_eq!(
        fs::read(out.join(RELAY_RECEIPT)).unwrap(),
        fs::read(oracle).unwrap()
    );
    v.materialize(&tmp.0.join("staged")).unwrap();
    // Both actual guest static architectures independently checked:
    let other = if t.arch == Arch::Arm64 {
        Arch::X64
    } else {
        Arch::Arm64
    };
    for k in ["LYRA_BUNDLE_OTHER_RELAY", "LYRA_BUNDLE_OTHER_DISPATCH"] {
        let data = fs::read(std::env::var_os(k).unwrap()).unwrap();
        elf(&data, other, true).unwrap();
        assert!(elf(&data, t.arch, true).is_err());
    }
    let raw = fs::read(std::env::var_os("LYRA_BUNDLE_OTHER_RELAY").unwrap()).unwrap();
    assert_eq!(
        relay::receipt(&raw).unwrap(),
        fs::read(std::env::var_os("LYRA_BUNDLE_OTHER_ORACLE").unwrap()).unwrap()
    );
}

#[test]
fn gateway_cache_never_overwrites_wrong_or_linked_file() {
    let t = Target::current().unwrap();
    let tmp = Temp::new();
    let input = tmp.0.join("input");
    let out = tmp.0.join("bundle");
    inputs(&input, t, true);
    let pin = build(&input, &out, t, true).unwrap();
    let bundle = VerifiedBundle::verify(&out, &pin, t, true).unwrap();
    let cache = tmp.0.join("cache");
    fs::DirBuilder::new().mode(0o700).create(&cache).unwrap();
    let fd = root_file(&cache).unwrap();
    bundle.place_gateway(&fd).unwrap();
    bundle.place_gateway(&fd).unwrap();
    let leaf = cache.join("lyra-gateway");
    assert_eq!(
        fs::read(&leaf).unwrap(),
        fs::read(out.join("gateway/lyra-gateway")).unwrap()
    );
    fs::write(&leaf, b"wrong synthetic cache").unwrap();
    assert!(bundle.place_gateway(&fd).is_err());
    assert_eq!(fs::read(&leaf).unwrap(), b"wrong synthetic cache");
    fs::remove_file(&leaf).unwrap();
    let outside = tmp.0.join("outside");
    file(&outside, b"untouched external synthetic file", 0o700, STAMP);
    symlink(&outside, &leaf).unwrap();
    assert!(bundle.place_gateway(&fd).is_err());
    assert_eq!(
        fs::read(&outside).unwrap(),
        b"untouched external synthetic file"
    );
}

#[test]
fn optional_exact_shell_fixture_asset_and_manifest_pin() {
    let temp = Temp::new();
    let target = Target {
        platform: Platform::Darwin,
        arch: Arch::Arm64,
    };
    let root = temp.0.join("input");
    inputs(&root, target, true);
    let out = temp.0.join("no-shell");
    let old = build(&root, &out, target, true).unwrap();
    let verified = VerifiedBundle::verify(&out, &old, target, true).unwrap();
    assert!(!verified.has_shell());
    assert!(verified.shell_digest().is_none());
    file(
        &root.join("native/lyra-shell-host"),
        &host_fixture(target),
        0o700,
        STAMP,
    );
    let out = temp.0.join("shell");
    let pin = build_full(&root, &out, target, true, true, false).unwrap();
    let b = VerifiedBundle::verify(&out, &pin, target, true).unwrap();
    assert!(b.has_shell());
    assert_eq!(
        b.shell_digest().unwrap(),
        <[u8; 32]>::from(Sha256::digest(host_fixture(target)))
    );
    let copy = temp.0.join("copy");
    b.materialize(&copy).unwrap();
    assert!(VerifiedBundle::verify(&copy, &pin, target, true)
        .unwrap()
        .has_shell());
    fs::remove_file(copy.join("native/lyra-shell-host")).unwrap();
    assert!(VerifiedBundle::verify(&copy, &pin, target, true).is_err());
    assert!(build_full(&root, &temp.0.join("invalid"), target, false, true, false).is_err());
}

#[test]
fn separate_pinned_status_filter_asset_and_typed_seed_only() {
    let temp = Temp::new();
    let target = Target {
        platform: Platform::Darwin,
        arch: Arch::Arm64,
    };
    let root = temp.0.join("input");
    inputs(&root, target, false);
    let ordinary = temp.0.join("ordinary");
    let ordinary_pin = build(&root, &ordinary, target, false).unwrap();
    let ordinary_verified =
        VerifiedBundle::verify(&ordinary, &ordinary_pin, target, false).unwrap();
    assert!(ordinary_verified.status_filter_asset().unwrap().is_none());
    assert!(!fs::read_to_string(ordinary.join(MANIFEST))
        .unwrap()
        .contains("status_fixture"));
    let raw = guest(target.arch, false);
    file(&root.join(target.status_filter()), &raw, 0o700, STAMP);
    // No implicit asset allowed in an ordinary package.
    assert!(build(&root, &temp.0.join("unexpected"), target, false).is_err());
    let out = temp.0.join("status");
    let pin = build_full(&root, &out, target, false, false, true).unwrap();
    let bundle = VerifiedBundle::verify(&out, &pin, target, false).unwrap();
    assert!(bundle.has_status_filter());
    let asset = bundle.status_filter_asset().unwrap().unwrap();
    assert_eq!(asset.digest(), <[u8; 32]>::from(Sha256::digest(&raw)));
    let write = asset.seed_write();
    assert_eq!(write["content"], relay::encoded(&raw).unwrap());
    assert_eq!(write["path"], "/usr/local/sbin/lyra-status-filter-fixture");
    let mut input = serde_json::json!({"create":true,"name":"lyra-qemu-test","shares":[],"network":"offline","ssh":{"ssh_deletekeys":true,"ssh_genkeytypes":[],"ssh_authorized_keys":["synthetic"],"ssh_keys":{"ed25519_private":"synthetic","ed25519_public":"synthetic"}},"bridge":false,"arch":"aarch64","relay":"YWJj","status_fixture":"untrusted ignored"});
    let ordinary = crate::provision::fixture_render_for_test(&input, None).unwrap();
    assert!(!ordinary.contains("lyra-status-filter-fixture"));
    let seeded = crate::provision::fixture_render_for_test(&input, Some(&asset)).unwrap();
    assert_eq!(
        seeded
            .matches("/usr/local/sbin/lyra-status-filter-fixture")
            .count(),
        1
    );
    assert!(seeded.contains(write["content"].as_str().unwrap()));
    input["network"] = serde_json::json!("socks5");
    assert!(crate::provision::fixture_render_for_test(&input, Some(&asset)).is_err());
    input["network"] = serde_json::json!("offline");
    input["arch"] = serde_json::json!("x86_64");
    assert!(crate::provision::fixture_render_for_test(&input, Some(&asset)).is_err());
    let copy = temp.0.join("copy");
    bundle.materialize(&copy).unwrap();
    let copied = VerifiedBundle::verify(&copy, &pin, target, false).unwrap();
    assert_eq!(
        copied.status_filter_asset().unwrap().unwrap().digest(),
        asset.digest()
    );
    fs::remove_file(copy.join(target.status_filter())).unwrap();
    assert!(VerifiedBundle::verify(&copy, &pin, target, false).is_err());
    let file_path = root.join(target.status_filter());
    fs::remove_file(&file_path).unwrap();
    file(&file_path, &guest(Arch::X64, false), 0o700, STAMP);
    assert!(build_full(
        &root,
        &temp.0.join("wrong-arch"),
        target,
        false,
        false,
        true
    )
    .is_err());
    assert!(build_full(
        &root,
        &temp.0.join("invalid-mix"),
        target,
        true,
        false,
        true
    )
    .is_err());
}
#[test]
fn local_bundle_v3_excludes_agent_assets_and_rejects_v1_v2() {
    let target = Target {
        platform: Platform::Darwin,
        arch: Arch::Arm64,
    };
    let tmp = Temp::new();
    let input = tmp.0.join("local-input");
    let output = tmp.0.join("local-bundle");
    let copy = tmp.0.join("local-copy");
    fs::DirBuilder::new().mode(0o700).create(&input).unwrap();
    for s in role_specs(target, false, false, false, false, true) {
        let rel = Path::new(&s.path);
        private_dirs(&input, rel.parent().unwrap());
        let data = match s.kind {
            Kind::Host => host_fixture(target),
            Kind::Guest => guest(target.arch, false),
            _ => b"local synthetic UI".to_vec(),
        };
        file(&input.join(rel), &data, s.mode, STAMP);
    }
    let pin = build_kind(&input, &output, target, false, false, false, true).unwrap();
    let package = VerifiedBundle::verify_local(&output, &pin, target).unwrap();
    assert_eq!(package.manifest.version, 3);
    assert!(!output.join(target.dispatch()).exists());
    assert!(!package.has_gateway() && !package.has_shell() && !package.has_status_filter());
    assert!(VerifiedBundle::verify(&output, &pin, target, false).is_err());
    package.materialize(&copy).unwrap();
    assert!(VerifiedBundle::verify_local(&copy, &pin, target).is_ok());
    // Even a freshly pinned v2 manifest must not be admitted as a v3 bundle.
    let v2 = tmp.0.join("local-v2");
    package.materialize(&v2).unwrap();
    let mut old_manifest: Manifest = serde_json::from_slice(&package.bytes).unwrap();
    old_manifest.version = 2;
    let old_raw = serde_json::to_vec(&old_manifest).unwrap();
    fs::remove_file(v2.join(MANIFEST)).unwrap();
    file(&v2.join(MANIFEST), &old_raw, 0o600, STAMP);
    assert!(VerifiedBundle::verify_local(&v2, &digest(&old_raw), target).is_err());
    file(
        &copy.join(target.dispatch()),
        b"extra synthetic asset",
        0o700,
        STAMP,
    );
    assert!(VerifiedBundle::verify_local(&copy, &pin, target).is_err());
    let input_v1 = tmp.0.join("v1-input");
    let v1 = tmp.0.join("v1-bundle");
    inputs(&input_v1, target, false);
    let pin1 = build(&input_v1, &v1, target, false).unwrap();
    assert!(VerifiedBundle::verify(&v1, &pin1, target, false).is_ok());
    assert!(VerifiedBundle::verify_local(&v1, &pin1, target).is_err());
}
