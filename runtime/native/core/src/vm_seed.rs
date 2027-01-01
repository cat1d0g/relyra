//! Fixed NoCloud configuration shared by the standalone controller and owner.
//! No filesystem access. Only the trusted host can supply a reviewed fixture.
use serde_json::{json, Value};

pub const NETWORK: &str = "version: 2\nethernets:\n  offline:\n    match:\n      name: 'en*'\n    dhcp4: false\n    dhcp6: false\n    addresses: [192.0.2.2/24]\n    routes: [{to: default, via: 192.0.2.1}]\n    nameservers: {addresses: [192.0.2.1]}\n    optional: true\n    link-local: []\n";
pub const LOCAL_SSH_NETWORK: &str = "version: 2\nethernets:\n  offline:\n    match:\n      name: 'en*'\n    dhcp4: false\n    dhcp6: false\n    addresses: [192.0.2.2/24]\n    optional: true\n    link-local: []\n";
const SERVICE: &str = "[Unit]\nDescription=Mount approved Lyra projects\nAfter=local-fs.target\n[Service]\nType=simple\nExecStart=/usr/local/sbin/lyra-mounts\n[Install]\nWantedBy=multi-user.target\n";
const SSH_CONFIG: &str = "PasswordAuthentication no\nKbdInteractiveAuthentication no\nPermitRootLogin no\nAuthenticationMethods publickey\nAllowUsers ubuntu\nDisableForwarding yes\nAllowAgentForwarding no\nX11Forwarding no\nAllowTcpForwarding no\nGatewayPorts no\nPermitTunnel no\nPermitUserEnvironment no\n";

// Match json.dumps for ordered VM metadata, including UTF-16 surrogate pairs.
pub fn py_json(value: &Value) -> String {
    match value {
        Value::Array(values) => format!(
            "[{}]",
            values.iter().map(py_json).collect::<Vec<_>>().join(", ")
        ),
        Value::Object(values) => format!(
            "{{{}}}",
            values
                .iter()
                .map(|(k, v)| format!("{}: {}", py_json(&Value::String(k.clone())), py_json(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::String(_) => {
            use std::fmt::Write as _;
            let mut out = String::new();
            for ch in value.to_string().chars() {
                if ch > '\u{7e}' {
                    let mut buf = [0; 2];
                    for unit in ch.encode_utf16(&mut buf) {
                        write!(out, "\\u{unit:04x}").unwrap();
                    }
                } else {
                    out.push(ch);
                }
            }
            out
        }
        _ => value.to_string(),
    }
}
fn item(path: &str, mode: &str, content: &str) -> Value {
    json!({"path":path,"permissions":mode,"content":content})
}

pub fn mount_files(relay: &str) -> [Value; 2] {
    [
        json!({"path":"/usr/local/sbin/lyra-mounts","permissions":"0755","encoding":"gzip+b64","content":relay}),
        item("/etc/systemd/system/lyra-mounts.service", "0644", SERVICE),
    ]
}

/// The status write comes only from the host's ReviewedStatusFilter. Never
/// look it up in the input document or expose it through the controller ABI.
pub fn user_data(input: &Value, reviewed_status_write: Option<Value>) -> Option<String> {
    let serial = match input["arch"].as_str() {
        Some("aarch64") => "ttyAMA0",
        Some("x86_64") => "ttyS0",
        _ => return None,
    };
    let relay = input["relay"].as_str()?;
    if relay.is_empty()
        || relay.len() > 3 * 1024 * 1024
        || !relay.len().is_multiple_of(4)
        || !relay
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
    {
        return None;
    }
    let mut writes = vec![item(
        &format!("/etc/systemd/system/serial-getty@{serial}.service.d/lyra-console.conf"),
        "0644",
        "[Service]\nExecStart=\nExecStart=-/sbin/agetty --autologin ubuntu --noclear %I $TERM\n",
    )];
    match input["network"].as_str() {
        Some("offline" | "socks5") => (),
        Some("proxy-lab") => writes.push(item(
            "/etc/profile.d/lyra-proxy-lab.sh",
            "0644",
            "export http_proxy=http://192.0.2.100:3128\n",
        )),
        _ => return None,
    }
    // Inert on default-off VMs: only explicit owner-approved proposal
    // startup creates this exact virtio port. No host credentials or command
    // execution authority are attached to the guest device.
    writes.push(item("/etc/udev/rules.d/99-lyra-shell-proposal.rules", "0644",
        "SUBSYSTEM==\"virtio-ports\", ATTR{name}==\"org.lyra.shell-proposal\", GROUP=\"ubuntu\", MODE=\"0660\"\n"));
    let mut commands = vec![
        json!(["udevadm","control","--reload"]),
        json!(["udevadm","trigger","--subsystem-match=virtio-ports","--attr-match=name=org.lyra.shell-proposal"]),
    ];
    if input["bridge"].as_bool()? {
        writes.push(item("/etc/udev/rules.d/99-lyra-host.rules", "0644", "SUBSYSTEM==\"virtio-ports\", ATTR{name}==\"org.lyra.host\", GROUP=\"ubuntu\", MODE=\"0660\"\n"));
        commands.extend([
            json!(["udevadm", "control", "--reload"]),
            json!(["udevadm", "trigger", "--subsystem-match=virtio-ports"]),
        ]);
    }
    let ssh = &input["ssh"];
    if !ssh.is_null() {
        // Caller's private state returns the fixed SSH schema. Never permit
        // arbitrary cloud-init fields or commands from a supplied dictionary.
        let map = ssh.as_object()?;
        if map.len() != 4
            || ssh["ssh_deletekeys"] != json!(true)
            || ssh["ssh_genkeytypes"] != json!([])
            || !ssh["ssh_authorized_keys"]
                .as_array()
                .is_some_and(|a| a.len() == 1 && a[0].is_string())
            || ssh["ssh_keys"].as_object().map_or(0, |m| m.len()) != 2
            || !ssh["ssh_keys"]["ed25519_private"].is_string()
            || !ssh["ssh_keys"]["ed25519_public"].is_string()
        {
            return None;
        }
        writes.push(item(
            "/etc/ssh/sshd_config.d/01-lyra-local.conf",
            "0600",
            SSH_CONFIG,
        ));
        commands.extend([
            json!(["systemctl", "enable", "--now", "ssh.service"]),
            json!(["systemctl", "restart", "ssh.service"]),
        ]);
    }
    let [binary, service] = mount_files(relay);
    writes.push(binary);
    if let Some(asset) = reviewed_status_write {
        writes.push(asset);
    }
    writes.push(service);
    // No listener unless the VM has both owner-created virtio ports.
    writes.push(item("/etc/systemd/system/lyra-proxy.service","0644",concat!(
        "[Unit]\nDescription=Lyra approved proxy\nAfter=systemd-udev-trigger.service\n",
        "ConditionPathExists=/dev/virtio-ports/org.lyra.proxy0\n",
        "ConditionPathExists=/dev/virtio-ports/org.lyra.proxy1\n",
        "[Service]\nType=simple\nExecStart=/usr/local/sbin/lyra-mounts --approved-proxy\n",
        "NoNewPrivileges=yes\nProtectHome=yes\nProtectSystem=strict\nPrivateTmp=yes\n",
        "RestrictAddressFamilies=AF_INET AF_UNIX\nIPAddressDeny=any\nIPAddressAllow=localhost\n",
        "[Install]\nWantedBy=multi-user.target\n")));
    commands.push(json!(["systemctl","daemon-reload"]));
    commands.push(json!(["systemctl","enable","--now","lyra-proxy.service"]));
    commands.extend([
        json!(["systemctl", "enable", "--now", "lyra-mounts.service"]),
        json!([
            "systemctl",
            "restart",
            format!("serial-getty@{serial}.service")
        ]),
    ]);
    let mut user = "#cloud-config\nssh_pwauth: false\ndisable_root: true\npackage_update: false\npackage_upgrade: false\ngrowpart: {mode: auto, devices: [\"/\"]}\nresize_rootfs: true\nfinal_message: \"LYRA_PREVIEW_READY\"\nwrite_files: ".to_owned();
    user.push_str(&py_json(&Value::Array(writes)));
    user.push_str("\nruncmd: ");
    user.push_str(&py_json(&Value::Array(commands)));
    user.push('\n');
    if let Some(fields) = ssh.as_object() {
        for (k, v) in fields {
            user.push_str(k);
            user.push_str(": ");
            user.push_str(&py_json(v));
            user.push('\n');
        }
    }
    Some(user)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_ascii_order() {
        let value = json!({"z": ["я🙂", "\u{7f}"], "a": false});
        assert_eq!(py_json(&value), r#"{"z": ["\u044f\ud83d\ude42", "\u007f"], "a": false}"#);
    }

    #[test]
    fn seed_uses_only_fixed_writes_and_commands() {
        let mut input = json!({
            "arch": "aarch64", "network": "offline", "bridge": false, "relay": "AAAA",
            "ssh": null, "status": {"content": "untrusted fixture"},
            "write_files": ["untrusted file"], "runcmd": ["untrusted command"]
        });
        let data = user_data(&input, None).unwrap();
        assert!(data.contains("serial-getty@ttyAMA0.service"));
        assert!(!data.contains("untrusted"));
        assert!(!data.contains("http_proxy"));
        assert!(!data.contains("ssh.service"));
        assert!(data.contains("99-lyra-shell-proposal.rules"));
        assert!(data.contains("org.lyra.shell-proposal"));
        assert!(data.contains("--attr-match=name=org.lyra.shell-proposal"));
        assert!(!data.contains("99-lyra-host.rules"));
        input["arch"] = json!("x86_64");
        input["network"] = json!("proxy-lab");
        input["bridge"] = json!(true);
        let lab = user_data(&input, None).unwrap();
        assert!(lab.contains("serial-getty@ttyS0.service"));
        assert!(lab.contains("export http_proxy=http://192.0.2.100:3128"));
        assert!(lab.contains("99-lyra-host.rules"));
        for (key, invalid) in [
            ("arch", json!("unknown")),
            ("network", json!("bad")),
            ("bridge", json!(1)),
            ("relay", json!("AAAA\n")),
            ("ssh", json!({"runcmd": []})),
        ] {
            let mut bad = input.clone();
            bad[key] = invalid;
            assert!(user_data(&bad, None).is_none());
        }
    }
}
