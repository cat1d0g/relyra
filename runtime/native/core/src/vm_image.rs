//! Ubuntu Minimal release metadata and common QCOW2 prefix decoding.
//! Reading a prefix is not authorization to provision or grow an image.
use std::ffi::c_char;

pub const GIB: u64 = 1 << 30;

pub fn release(arch: &str) -> Option<(&'static str, &'static str)> {
    match arch {
        "arm64" => Some((
            "ubuntu-24.04-minimal-cloudimg-arm64-20261211.img",
            "7796da5675bf13d2a9b7308b51b655433c4d405b5740994c75bab60ecb72b200",
        )),
        "amd64" => Some((
            "ubuntu-24.04-minimal-cloudimg-amd64-20261211.img",
            "998917f30f02a11770923b651ee0b8526b54096b375981b4b3d1fbf232e59b60",
        )),
        _ => None,
    }
}

#[cfg(feature = "host-share")]
pub fn recipe(arch: &str) -> Option<serde_json::Value> {
    release(arch)?;
    let prefix = "https://cloud-images.ubuntu.com/minimal/releases/noble/release-20261211/";
    Some(serde_json::json!({
        "distribution": "Ubuntu Minimal 24.04 LTS",
        "architecture": arch,
        "image": format!("{prefix}ubuntu-24.04-minimal-cloudimg-{arch}.img"),
        "checksums": format!("{prefix}SHA256SUMS"),
        "signature": format!("{prefix}SHA256SUMS.gpg"),
        "recommended_ram_mib": 1024,
        "recommended_disk_gib": 6,
        "guest_runtime": [
            "bash", "ca-certificates", "python3", "openssh-server",
            "git (if harness requires it)", "runtime required by the chosen harness"
        ],
        "host_only": [
            "compilers", "SDKs", "build caches",
            "project dependencies when compatible with the host executor"
        ]
    }))
}

#[cfg(feature = "host-share")]
#[no_mangle]
pub extern "C" fn lyra_vm_images() -> *const c_char {
    use std::{ffi::CString, sync::LazyLock};
    static CATALOG: LazyLock<CString> = LazyLock::new(|| {
        let mut images = serde_json::Map::new();
        for arch in ["amd64", "arm64"] {
            let (file, pin) = release(arch).unwrap();
            images.insert(arch.to_owned(), serde_json::json!({
                "file": file, "sha256": pin, "recipe": recipe(arch).unwrap()
            }));
        }
        CString::new(serde_json::Value::Object(images).to_string()).unwrap()
    });
    CATALOG.as_ptr()
}

pub struct Prefix {
    pub version: u32,
    pub backing_offset: u64,
    pub backing_length: u32,
    pub cluster_bits: u32,
    pub capacity: u64,
}

impl Prefix {
    pub fn decode(header: &[u8; 32]) -> Option<Self> {
        let word = |i: usize| u32::from_be_bytes(header[i..i + 4].try_into().unwrap());
        let long = |i: usize| u64::from_be_bytes(header[i..i + 8].try_into().unwrap());
        let version = word(4);
        if &header[..4] != b"QFI\xfb" || !matches!(version, 2 | 3) {
            return None;
        }
        Some(Self {
            version,
            backing_offset: long(8),
            backing_length: word(16),
            cluster_bits: word(20),
            capacity: long(24),
        })
    }
}

/// Historical Windows and standalone stats only. The POSIX worker additionally
/// verifies the complete backing contract, pinned files, features and bounds.
/// # Safety
/// Caller provides len readable bytes and a separate writable u64.
#[no_mangle]
pub unsafe extern "C" fn lyra_vm_disk_gib(
    header: *const u8,
    len: usize,
    out: *mut u64,
) -> *const c_char {
    let bad = c"Повреждён заголовок QCOW2";
    if header.is_null() || out.is_null() || len != 32 {
        return bad.as_ptr();
    }
    let Some(prefix) = Prefix::decode(&*header.cast::<[u8; 32]>()) else {
        return bad.as_ptr();
    };
    if prefix.capacity == 0 || !prefix.capacity.is_multiple_of(GIB) {
        return c"Неизвестный размер диска".as_ptr();
    }
    out.write(prefix.capacity / GIB);
    std::ptr::null()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "host-share")]
    #[test]
    fn catalog_excludes_manifest_fields() {
        for arch in ["arm64", "amd64"] {
            let (leaf, pin) = release(arch).unwrap();
            assert!(leaf.ends_with(&format!("-{arch}-20261211.img")));
            assert_eq!(pin.len(), 64);
            let public = recipe(arch).unwrap();
            assert!(public["image"].as_str().unwrap().ends_with(&format!("-{arch}.img")));
            assert!(public.get("verified_sha256").is_none());
            assert!(public.get("disk_gib").is_none());
        }
        assert!(recipe("../arm64").is_none());
    }

    #[test]
    fn capacity_is_big_endian_and_integral() {
        let mut data = [0; 32];
        data[..4].copy_from_slice(b"QFI\xfb");
        for version in [1, 2, 3, 4] {
            data[7] = version;
            for size in [0, GIB - 1, GIB, 16 * GIB, 16 * GIB + 1] {
                data[24..].copy_from_slice(&size.to_be_bytes());
                let mut out = 99;
                let error = unsafe { lyra_vm_disk_gib(data.as_ptr(), data.len(), &mut out) };
                let valid = matches!(version, 2 | 3) && [GIB, 16 * GIB].contains(&size);
                assert_eq!(error.is_null(), valid);
                assert_eq!(out, if valid { size / GIB } else { 99 });
            }
        }
    }
}
