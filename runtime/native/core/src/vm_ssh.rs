//! OpenSSH metadata for local VM aliases. Only public key text and file
//! names are accepted here. No reads, key generation or process launches.

pub fn public_key(text: &str, legacy_whitespace: bool) -> Option<String> {
    // Python str.split also treats ASCII file/group/record/unit separators
    // as whitespace. Keep the POSIX owner's narrower Unicode definition.
    let mut parts = text
        .split(|c: char| c.is_whitespace() || legacy_whitespace && matches!(c, '\x1c'..='\x1f'))
        .filter(|s| !s.is_empty());
    if parts.next()? != "ssh-ed25519" {
        return None;
    }
    let body = parts.next()?;
    if !body
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
    {
        return None;
    }
    Some(format!("ssh-ed25519 {body}"))
}

pub fn quote(val: &str) -> Option<String> {
    if val.bytes().any(|b| b < 32 || b == b'%') {
        return None;
    }
    Some(format!(
        "\"{}\"",
        val.replace('\\', "\\\\").replace('"', "\\\"")
    ))
}

/// Name and port have already passed the respective owner's admission checks.
pub fn client_config(name: &str, port: u16, identity: &str, known_hosts: &str) -> Option<String> {
    Some(format!("Host {name}\n    HostName 127.0.0.1\n    User ubuntu\n    Port {port}\n    IdentityFile {}\n    UserKnownHostsFile {}\n    GlobalKnownHostsFile /dev/null\n    StrictHostKeyChecking yes\n    HostKeyAlgorithms ssh-ed25519\n    IdentitiesOnly yes\n    IdentityAgent none\n    ForwardAgent no\n    ForwardX11 no\n    PermitLocalCommand no\n    ProxyCommand none\n    ProxyJump none\n    ClearAllForwardings yes\n    UpdateHostKeys no\n    ControlMaster no\n    ControlPersist no\n    BatchMode yes\n    ConnectTimeout 5\n",
        quote(identity)?, quote(known_hosts)?))
}

pub fn known_hosts(port: u16, key: &str) -> String {
    format!("[127.0.0.1]:{port} {key}\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_key_has_exactly_the_first_two_fields() {
        let key = "ssh-ed25519 QUJDRA==";
        for legacy in [true, false] {
            assert_eq!(public_key(&format!(" \t{key} fixture\n"), legacy).as_deref(), Some(key));
            assert!(public_key("ssh-ed25519", legacy).is_none());
            assert!(public_key("ssh-ed25519 key!", legacy).is_none());
        }
        let old = "ssh-ed25519\x1cQUJDRA==";
        assert_eq!(public_key(old, true).as_deref(), Some(key));
        assert!(public_key(old, false).is_none());
    }

    #[test]
    fn exact_path_escaping_and_loopback() {
        assert_eq!(quote(r#"a "b"\c"#).unwrap(), r#""a \"b\"\\c""#);
        for bad in ["a%h", "a\nb", "a\0b"] {
            assert!(client_config("lyra-qemu-test", 1024, bad, "known").is_none());
        }
        assert_eq!(known_hosts(65535, "fixture"), "[127.0.0.1]:65535 fixture\n");
    }
}
