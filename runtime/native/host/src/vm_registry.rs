//! Shared VM registry names and persistence policy. Only these metadata
//! files may be routed to the owner-state worker; share/seed transactions
//! and the disk lifecycle stay separate.
/// Exact owner VM identifier. Do not treat arbitrary state paths as VM metadata.
pub use lyra_runtime_core::vm_lifecycle::valid_vm_name;

pub fn vm_file(path: &str) -> Option<bool> {
    let mut parts = path.split('/');
    if parts.next()? != "vms" || !valid_vm_name(parts.next()?) {
        return None;
    }
    let private = match parts.next()? {
        "hardware.json" | "network.json" => true,
        "image.json" | "host-bridge.json" => false,
        _ => return None,
    };
    if parts.next().is_some() {
        return None;
    }
    Some(private)
}

/// Internal paths whose writes must have the full private VM metadata checks.
/// This is deliberately separate from the public generic RPC allowlist.
pub fn vm_private_metadata(path: &str) -> Option<bool> {
    if let Some(mode) = vm_file(path) {
        return Some(mode);
    }
    let parts: Vec<_> = path.split('/').collect();
    match parts.as_slice() {
        ["vms", vm, "ssh-bootstrap" | "mount-service" | "ssh-forwarding-version"]
            if valid_vm_name(vm) =>
        {
            Some(true)
        }
        ["vms", vm, "ssh", "guest-host.pub" | "known_hosts"] if valid_vm_name(vm) => Some(true),
        _ => None,
    }
}
