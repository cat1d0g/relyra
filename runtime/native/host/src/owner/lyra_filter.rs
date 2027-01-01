//! User-controlled text privacy for agent-visible Host Shell receipts.
//! Does not change network identity, filesystem bytes, or authorization.
use crate::error::{Error, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    net::IpAddr,
    path::Path,
};
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Rule {
    pub source: String,
    pub alias: String,
    #[serde(default)]
    pub synthetic: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Filter {
    pub mode: String,
    #[serde(default = "all_scope")]
    pub scope: String,
    pub ip: bool,
    pub mac: bool,
    pub host: bool,
    pub paths: bool,
    pub literals: Vec<String>,
    #[serde(default)]
    pub templates: BTreeMap<String, String>,
    #[serde(default)]
    pub rules: Vec<Rule>,
}
impl Default for Filter {
    fn default() -> Self {
        Self {
            mode: "hide".into(),
            scope: "all".into(),
            ip: true,
            mac: true,
            host: true,
            paths: true,
            literals: vec![],
            templates: BTreeMap::new(),
            rules: vec![],
        }
    }
}
fn all_scope() -> String {
    "all".into()
}
fn token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | ':' | '_' | '-' | '%')
}
fn exact_at(text: &str, at: usize, source: &str) -> bool {
    let rest = &text[at..];
    if !rest.starts_with(source) {
        return false;
    }
    let before = text[..at].chars().next_back();
    let after = &rest[source.len()..];
    if source.starts_with('/') {
        // A selected path covers its descendants, not similarly named paths.
        return before
            .is_none_or(|c| !c.is_ascii_alphanumeric() && !matches!(c, '/' | '_' | '-' | '.'))
            && after
                .chars()
                .next()
                .is_none_or(|c| c == '/' || !token_char(c));
    }
    if source.chars().all(token_char) {
        if before.is_some_and(|c| token_char(c) && c != ':') {
            return false;
        }
        // A log label such as IP: or MAC: is a delimiter, but a
        // colon inside a longer IPv6/MAC value must not match its suffix.
        if before == Some(':') && (mac(source) || source.parse::<std::net::Ipv6Addr>().is_ok()) {
            let prefix = &text[..at - 1];
            let previous = prefix.rsplit(|c| !token_char(c)).next().unwrap_or("");
            if previous.is_empty()
                || previous.contains(':')
                || previous.bytes().all(|b| b.is_ascii_hexdigit())
            {
                return false;
            }
        }
        if after.chars().next().is_none_or(|c| !token_char(c)) {
            return true;
        }
        if !ip(source) && !mac(source) && after.starts_with(':') {
            return true;
        }
        if source.parse::<std::net::Ipv4Addr>().is_ok() {
            if let Some(port) = after.strip_prefix(':') {
                let len = port.bytes().take_while(|b| b.is_ascii_digit()).count();
                return len > 0
                    && port[..len].parse::<u16>().is_ok()
                    && port[len..].chars().next().is_none_or(|c| !token_char(c));
            }
        }
        return false;
    }
    true
}
fn documentation_address(value: &str, source: &str) -> bool {
    let source = source.split('%').next().unwrap_or(source).parse::<IpAddr>();
    match (source, value.parse::<IpAddr>()) {
        (Ok(IpAddr::V4(_)), Ok(IpAddr::V4(v))) => matches!(
            &v.octets()[..3],
            [192, 0, 2] | [198, 51, 100] | [203, 0, 113]
        ),
        (Ok(IpAddr::V6(_)), Ok(IpAddr::V6(v))) => {
            v.segments()[0] == 0x2001 && v.segments()[1] == 0x0db8
        }
        _ => false,
    }
}
fn synthetic_valid(value: &str, source: &str) -> bool {
    if value.is_empty() {
        return true;
    }
    if value.len() > 96 || value.trim() != value {
        return false;
    }
    if mac(source) {
        return mac(value)
            && value.to_ascii_lowercase().starts_with("02:00:00:00:")
            && value.contains(':');
    }
    if ip(source) {
        return documentation_address(value, source);
    }
    // Explicit, non-identifying dummy text only: no public endpoint,
    // fabricated real device identity or actual host/guest path.
    (value.starts_with("example-") || value.starts_with("/example/"))
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'))
        && !value.split('/').any(|piece| piece == ".." || piece == ".")
}
fn synthetic_kind(source: &str, home: &Path, hostname: &str) -> &'static str {
    if mac(source) {
        "MAC"
    } else if ip(source) {
        "IP"
    } else if source.starts_with('/') {
        "PATH"
    } else if home
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|u| source.eq_ignore_ascii_case(u))
    {
        "USER"
    } else if source.eq_ignore_ascii_case(hostname) {
        "HOST"
    } else {
        "DATA"
    }
}
fn synthetic_value(kind: &str, value: &str, n: usize) -> String {
    match kind {
        "IP" => {
            if value
                .split('%')
                .next()
                .unwrap_or(value)
                .parse::<std::net::Ipv6Addr>()
                .is_ok()
            {
                format!("2001:db8::{n:x}")
            } else {
                let [a, b, c] = [[192, 0, 2], [198, 51, 100], [203, 0, 113]][((n - 1) / 254) % 3];
                format!("{a}.{b}.{c}.{}", (n - 1) % 254 + 1)
            }
        }
        "MAC" => format!("02:00:00:00:{:02x}:{:02x}", (n >> 8) & 255, n & 255),
        "USER" => format!("example-user-{n}"),
        "HOST" => format!("example-host-{n}.invalid"),
        "PATH" => format!("/example/home/user-{n}"),
        _ => format!("example-value-{n}"),
    }
}
fn source_valid(s: &str) -> bool {
    s.len() >= 3 && s.len() <= 256 && s.trim() == s && !s.chars().any(|c| c.is_control())
}
fn alias_valid(s: &str) -> bool {
    s.is_empty()
        || (s.len() <= 64
            && s.trim() == s
            && s.chars().all(|c| {
                c.is_ascii_alphanumeric() || matches!(c, 'А'..='я' | 'ё' | 'Ё' | ' ' | '_' | '-')
            }))
}
fn limit(mut s: String) -> String {
    if s.len() > 4096 {
        let mut n = 4096;
        while !s.is_char_boundary(n) {
            n -= 1;
        }
        s.truncate(n);
    }
    s
}
fn mac(s: &str) -> bool {
    [':', '-'].into_iter().any(|separator| {
        let chunks = s.split(separator).collect::<Vec<_>>();
        chunks.len() == 6
            && chunks
                .iter()
                .all(|c| c.len() == 2 && c.bytes().all(|b| b.is_ascii_hexdigit()))
    })
}
fn ip(s: &str) -> bool {
    s.parse::<IpAddr>().is_ok()
        || s.split_once('%')
            .is_some_and(|(addr, _)| addr.parse::<std::net::Ipv6Addr>().is_ok())
}
/// Display alias for an existing, owner-approved mount. Never an arbitrary
/// identity substitution; it does not authorize or modify file access.
pub(crate) struct MountPath {
    host: String,
    guest: String,
}
impl MountPath {
    pub(crate) fn from_share(share: &crate::owner::vm_store::Share) -> Option<Self> {
        let host = share.path.to_str()?;
        let root = if share.common() { "common" } else { "projects" };
        if !host.starts_with('/')
            || host == "/"
            || host[1..]
                .split('/')
                .any(|p| p.is_empty() || matches!(p, "." | ".."))
            || host.chars().any(|c| c.is_control())
        {
            return None;
        }
        Some(Self {
            host: host.into(),
            guest: format!("/home/ubuntu/{root}/{}", share.name),
        })
    }
    fn matches(&self, text: &str, at: usize) -> bool {
        let Some(after) = text[at..].strip_prefix(&self.host) else {
            return false;
        };
        if text[..at]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric() || matches!(c, '/' | '_' | '-' | '.' | '\\'))
        {
            return false;
        }
        // An unquoted space immediately after a root can be part of a
        // different directory name: do not advertise the wrong mount.
        if !after.is_empty()
            && !after.starts_with('/')
            && !after.starts_with(['\n', '\t', '"', '\'', ')', ']', ':', ',', ';'])
        {
            return false;
        }
        let suffix = after
            .split(|c: char| {
                c.is_whitespace() || matches!(c, '"' | '\'' | ')' | ']' | ':' | ',' | ';')
            })
            .next()
            .unwrap_or("");
        // Do not turn traversal or explicitly private descendants into
        // apparently usable guest paths. The actual FUSE policy remains
        // independent and may hide other descendants as well.
        !suffix
            .split('/')
            .any(|part| matches!(part, "." | ".." | ".git" | ".ssh" | ".env" | ".lyra"))
    }
}
impl Filter {
    pub fn validate(&self) -> Result<()> {
        let mut sources = BTreeSet::new();
        if !matches!(self.mode.as_str(), "hide" | "aliases" | "synthetic")
            || !matches!(self.scope.as_str(), "all" | "listed")
            || self.literals.len() + self.rules.len() > 32
            || self.literals.iter().any(|s| !source_valid(s))
            || self.rules.iter().any(|r| {
                !source_valid(&r.source)
                    || !alias_valid(&r.alias)
                    || !synthetic_valid(&r.synthetic, &r.source)
                    || !sources.insert(&r.source)
            })
            || self.templates.len() > 5
            || self.templates.iter().any(|(k, v)| {
                !matches!(k.as_str(), "IP" | "MAC" | "USER" | "HOST" | "PATH") || !alias_valid(v)
            })
        {
            return Err(Error::Project("Проверьте исходные строки и метки. Для тестовых IP допустимы только документационные диапазоны, для других значений – явные примеры."));
        }
        Ok(())
    }
    pub fn preview_sample(&self, home: &Path, hostname: &str) -> String {
        let user = home.file_name().and_then(|n| n.to_str()).unwrap_or("user");
        let mut text=format!("IP: 203.0.113.42:443\nIPv6: 2001:db8::1\nMAC: 02:00:00:00:00:01\nПользователь: {user}\nКомпьютер: {hostname}\nПуть: {}/project\n",home.display());
        for source in self
            .rules
            .iter()
            .map(|r| r.source.as_str())
            .chain(self.literals.iter().map(String::as_str))
        {
            text.push_str(source);
            text.push('\n');
        }
        limit(text)
    }
    pub fn apply(&self, text: &str, home: &Path, hostname: &str) -> String {
        self.apply_with_mounts(text, home, hostname, &[])
    }
    pub(crate) fn preview_with_mounts(
        &self,
        home: &Path,
        hostname: &str,
        mounts: &[MountPath],
    ) -> String {
        let mut text = self.preview_sample(home, hostname);
        for mount in mounts {
            text.push_str("\nПуть маунта: ");
            text.push_str(&mount.host);
            text.push('\n');
        }
        limit(text)
    }
    pub(crate) fn apply_with_mounts(
        &self,
        text: &str,
        home: &Path,
        hostname: &str,
        mounts: &[MountPath],
    ) -> String {
        let mut mounts = mounts.iter().collect::<Vec<_>>();
        mounts.sort_by_key(|m| std::cmp::Reverse(m.host.len()));
        let mut aliases: BTreeMap<(String, String), String> = BTreeMap::new();
        let mut label =
            |kind: &str, value: &str, explicit: Option<&str>, synthetic: Option<&str>| {
                if self.mode == "hide" {
                    return "***".to_owned();
                }
                if self.mode == "aliases" {
                    if let Some(s) = explicit.filter(|x| !x.is_empty()) {
                        return format!("[{s}]");
                    }
                } else if let Some(s) = synthetic.filter(|x| !x.is_empty()) {
                    return s.to_owned();
                }
                let key = (kind.to_owned(), value.to_owned());
                let next = aliases.keys().filter(|(k, _)| k == kind).count() + 1;
                let name = self
                    .templates
                    .get(kind)
                    .filter(|x| !x.is_empty())
                    .map(String::as_str)
                    .unwrap_or(kind);
                aliases
                    .entry(key)
                    .or_insert_with(|| {
                        if self.mode == "synthetic" {
                            synthetic_value(kind, value, next)
                        } else {
                            format!("[{name}_{next}]")
                        }
                    })
                    .clone()
            };
        let all = self.scope == "all";
        let mut rules = self
            .rules
            .iter()
            .map(|r| {
                (
                    synthetic_kind(&r.source, home, hostname),
                    r.source.as_str(),
                    Some(r.alias.as_str()),
                    Some(r.synthetic.as_str()),
                )
            })
            .collect::<Vec<_>>();
        rules.extend(
            self.literals
                .iter()
                .map(|s| (synthetic_kind(s, home, hostname), s.as_str(), None, None)),
        );
        if all && self.paths {
            if let Some(h) = home.to_str().filter(|s| s.len() > 2) {
                rules.push(("PATH", h, None, None));
            }
        }
        rules.sort_by_key(|(_, s, _, _)| std::cmp::Reverse(s.len()));
        let username = home.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let mut out = String::new();
        // Tokenize nonliteral chunks only; emit tokens and literal markers
        // in order so the numbering is stable within a single receipt.
        let mut emit_token = |token: &str,
                              out: &mut String,
                              label: &mut dyn FnMut(
            &str,
            &str,
            Option<&str>,
            Option<&str>,
        ) -> String| {
            if token.is_empty() {
                return;
            }
            let raw = token.trim_end_matches('.');
            let suffix = &token[raw.len()..];
            if all && self.mac && mac(raw) {
                out.push_str(&label("MAC", raw, None, None));
                out.push_str(suffix);
            } else if all && self.ip && ip(raw) {
                out.push_str(&label("IP", raw, None, None));
                out.push_str(suffix);
            } else if all
                && self.ip
                && raw.rsplit_once(':').is_some_and(|(addr, port)| {
                    addr.parse::<std::net::Ipv4Addr>().is_ok() && port.parse::<u16>().is_ok()
                })
            {
                let (addr, port) = raw.rsplit_once(':').unwrap();
                out.push_str(&label("IP", addr, None, None));
                out.push(':');
                out.push_str(port);
                out.push_str(suffix);
            } else if all && self.host && !username.is_empty() && raw.eq_ignore_ascii_case(username)
            {
                out.push_str(&label("USER", raw, None, None));
                out.push_str(suffix);
            } else if all && self.host && !hostname.is_empty() && raw.eq_ignore_ascii_case(hostname)
            {
                out.push_str(&label("HOST", raw, None, None));
                out.push_str(suffix);
            } else {
                out.push_str(token);
            }
        };
        let mut token = String::new();
        let mut at = 0;
        while at < text.len() {
            let rest = &text[at..];
            // Actual mount paths take precedence over a generic home prefix,
            // but an explicitly requested specific redaction still wins.
            if let Some(mount) = mounts.iter().find(|m| m.matches(text, at)) {
                if !rules.iter().any(|(_, source, _, _)| {
                    source.len() >= mount.host.len() && exact_at(text, at, source)
                }) {
                    emit_token(&token, &mut out, &mut label);
                    token.clear();
                    out.push_str(&mount.guest);
                    at += mount.host.len();
                    continue;
                }
            }
            if let Some((kind, source, custom, synthetic)) =
                rules.iter().find(|(_, s, _, _)| exact_at(text, at, s))
            {
                emit_token(&token, &mut out, &mut label);
                token.clear();
                out.push_str(&label(kind, source, *custom, *synthetic));
                at += source.len();
                continue;
            }
            let c = rest.chars().next().unwrap();
            if c.is_ascii_alphanumeric() || matches!(c, '.' | ':' | '_' | '-' | '%') {
                token.push(c);
            } else {
                emit_token(&token, &mut out, &mut label);
                token.clear();
                out.push(c);
            }
            at += c.len_utf8();
        }
        emit_token(&token, &mut out, &mut label);
        limit(out)
    }
}
pub(crate) fn local_hostname() -> String {
    let mut buffer = [0u8; 256];
    if unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len()) } != 0 {
        return String::new();
    }
    let end = buffer.iter().position(|b| *b == 0).unwrap_or(buffer.len());
    std::str::from_utf8(&buffer[..end]).unwrap_or("").to_owned()
}
/// Explicit owner-only suggestions for redacting local diagnostic text.
/// No network requests, hardware serials, credential stores or system changes.
pub(crate) fn local_privacy_suggestions(home: &Path) -> Vec<String> {
    let mut values = Vec::new();
    let mut push = |value: String| {
        if values.len() < 32 && source_valid(&value) && !values.contains(&value) {
            values.push(value);
        }
    };
    if let Some(home) = home.to_str() {
        push(home.to_owned());
    }
    if let Some(user) = home.file_name().and_then(|n| n.to_str()) {
        push(user.to_owned());
    }
    push(local_hostname());
    // Enumerate only addresses of active local interfaces via the OS,
    // never peers, routers, external addresses or remote services.
    let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut list) } != 0 {
        return values;
    }
    struct IfAddrs(*mut libc::ifaddrs);
    impl Drop for IfAddrs {
        fn drop(&mut self) {
            unsafe { libc::freeifaddrs(self.0) };
        }
    }
    let guard = IfAddrs(list);
    let mut cursor = guard.0;
    while !cursor.is_null() {
        let interface = unsafe { &*cursor };
        cursor = interface.ifa_next;
        let addr = interface.ifa_addr;
        if addr.is_null()
            || interface.ifa_flags & libc::IFF_UP as u32 == 0
            || interface.ifa_flags & libc::IFF_LOOPBACK as u32 != 0
        {
            continue;
        }
        let family = unsafe { (*addr).sa_family as i32 };
        match family {
            libc::AF_INET => {
                #[cfg(target_os = "macos")]
                if (unsafe { (*addr).sa_len } as usize) < std::mem::size_of::<libc::sockaddr_in>() {
                    continue;
                }
                let addr = unsafe { &*addr.cast::<libc::sockaddr_in>() };
                let ip = std::net::Ipv4Addr::from(addr.sin_addr.s_addr.to_ne_bytes());
                if !ip.is_unspecified() && !ip.is_loopback() && !ip.is_multicast() {
                    push(ip.to_string());
                }
            }
            libc::AF_INET6 => {
                #[cfg(target_os = "macos")]
                if (unsafe { (*addr).sa_len } as usize) < std::mem::size_of::<libc::sockaddr_in6>()
                {
                    continue;
                }
                let addr = unsafe { &*addr.cast::<libc::sockaddr_in6>() };
                let ip = std::net::Ipv6Addr::from(addr.sin6_addr.s6_addr);
                if !ip.is_unspecified() && !ip.is_loopback() && !ip.is_multicast() {
                    push(ip.to_string());
                    if addr.sin6_scope_id != 0 && !interface.ifa_name.is_null() {
                        if let Ok(name) =
                            unsafe { std::ffi::CStr::from_ptr(interface.ifa_name) }.to_str()
                        {
                            push(format!("{ip}%{name}"));
                        }
                    }
                }
            }
            #[cfg(target_os = "macos")]
            libc::AF_LINK => {
                // Darwin link-layer sockaddr has a variable length name/address.
                let len = unsafe { (*addr).sa_len as usize };
                let data_offset = std::mem::offset_of!(libc::sockaddr_dl, sdl_data);
                if len < data_offset {
                    continue;
                }
                let raw = addr.cast::<libc::sockaddr_dl>();
                let name_len = unsafe { (*raw).sdl_nlen as usize };
                let mac_len = unsafe { (*raw).sdl_alen as usize };
                let start = data_offset + name_len;
                if mac_len == 6 && start + mac_len <= len {
                    let bytes =
                        unsafe { std::slice::from_raw_parts(addr.cast::<u8>().add(start), 6) };
                    if bytes.iter().any(|b| *b != 0) && bytes[0] & 1 == 0 {
                        push(
                            bytes
                                .iter()
                                .map(|b| format!("{b:02x}"))
                                .collect::<Vec<_>>()
                                .join(":"),
                        );
                    }
                }
            }
            #[cfg(target_os = "linux")]
            libc::AF_PACKET => {
                let addr = unsafe { &*addr.cast::<libc::sockaddr_ll>() };
                let bytes = &addr.sll_addr[..6];
                if addr.sll_halen == 6 && bytes.iter().any(|b| *b != 0) && bytes[0] & 1 == 0 {
                    push(
                        bytes
                            .iter()
                            .map(|b| format!("{b:02x}"))
                            .collect::<Vec<_>>()
                            .join(":"),
                    );
                }
            }
            _ => {}
        }
    }
    values
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn actual_mount_prefixes_are_independent_of_identity_redaction() {
        let mounts = vec![
            MountPath {
                host: "/Users/alex/project dir".into(),
                guest: "/home/ubuntu/projects/project dir".into(),
            },
            MountPath {
                host: "/Users/alex/shared".into(),
                guest: "/home/ubuntu/common/shared".into(),
            },
        ];
        let home = Path::new("/Users/alex");
        let text="/Users/alex/project dir/src/a.rs:7\n'/Users/alex/shared'\n/Users/alex/shared-extra/a\n/Users/alex/shared/../private\n/Users/alex/shared/.git/config\n/Users/alex/private";
        let f = Filter::default();
        assert_eq!(f.apply_with_mounts(text,home,"host",&mounts),"/home/ubuntu/projects/project dir/src/a.rs:7\n'/home/ubuntu/common/shared'\n***/shared-extra/a\n***/shared/../private\n***/shared/.git/config\n***/private");
        let mut f = Filter {
            scope: "listed".into(),
            mode: "synthetic".into(),
            ..Filter::default()
        };
        f.rules.push(Rule {
            source: "/Users/alex".into(),
            alias: String::new(),
            synthetic: "/example/home/user".into(),
        });
        assert_eq!(
            f.apply_with_mounts("/Users/alex/shared/file", home, "host", &mounts),
            "/home/ubuntu/common/shared/file"
        );
        f.rules.push(Rule {
            source: "/Users/alex/shared".into(),
            alias: String::new(),
            synthetic: "/example/shared".into(),
        });
        assert_eq!(
            f.apply_with_mounts("/Users/alex/shared/file", home, "host", &mounts),
            "/example/shared/file"
        );
    }
    #[test]
    fn detected_values_are_bounded_unique_and_valid_rules() {
        let home = Path::new("/Users/example-test");
        let values = local_privacy_suggestions(home);
        assert!(values.contains(&"/Users/example-test".into()));
        assert!(values.contains(&"example-test".into()));
        assert!(values.len() <= 32);
        assert_eq!(values.iter().collect::<BTreeSet<_>>().len(), values.len());
        let filter = Filter {
            scope: "listed".into(),
            rules: values
                .into_iter()
                .map(|source| Rule {
                    source,
                    alias: String::new(),
                    synthetic: String::new(),
                })
                .collect(),
            ..Filter::default()
        };
        assert!(filter.validate().is_ok());
        assert_eq!(
            filter.apply("example-test /Users/example-test/log unrelated", home, ""),
            "*** ***/log unrelated"
        );
    }
    #[test]
    fn privacy_receipt_redaction_and_labels() {
        let mut f = Filter::default();
        f.literals.push("secret-token".into());
        let text="user alex Alex-Mac.local /Users/alex/project 203.0.113.42:443 [2001:db8::1] aa:bb:cc:dd:ee:ff secret-token 203.0.113.42";
        let home = Path::new("/Users/alex");
        let hide = f.apply(text, home, "Alex-Mac.local");
        for s in [
            "alex",
            "Alex-Mac.local",
            "/Users/alex",
            "203.0.113.42",
            "2001:db8::1",
            "aa:bb:cc:dd:ee:ff",
            "secret-token",
        ] {
            assert!(!hide.contains(s), "{s}")
        }
        f.mode = "aliases".into();
        let alias = f.apply(text, home, "Alex-Mac.local");
        assert_eq!(alias.matches("[IP_1]").count(), 2);
        assert!(alias.contains("[IP_2]"));
        assert!(alias.contains("[MAC_1]"));
        assert!(alias.contains("[DATA_1]"));
    }
    #[test]
    fn custom_rules_and_templates_are_nonrecursive() {
        let mut f = Filter::default();
        f.mode = "aliases".into();
        f.templates.insert("IP".into(), "Адрес".into());
        f.rules = vec![
            Rule {
                source: "abc-secret".into(),
                alias: "CODE".into(),
                synthetic: String::new(),
            },
            Rule {
                source: "CODE".into(),
                alias: "OTHER".into(),
                synthetic: String::new(),
            },
            Rule {
                source: "abc".into(),
                alias: "SHORT".into(),
                synthetic: String::new(),
            },
        ];
        f.validate().unwrap();
        let out = f.apply(
            "abc-secret CODE 203.0.113.42 203.0.113.42 abc",
            Path::new("/Users/alex"),
            "Host",
        );
        assert_eq!(out, "[CODE] [OTHER] [Адрес_1] [Адрес_1] [SHORT]");
        f.rules[0].alias = "203.0.113.42".into();
        assert!(f.validate().is_err());
    }
    #[test]
    fn older_filter_json_and_preview() {
        let f:Filter=serde_json::from_str(r#"{"mode":"hide","ip":true,"mac":true,"host":true,"paths":true,"literals":["old-secret"]}"#).unwrap();
        let home = Path::new("/Users/alex");
        let sample = f.preview_sample(home, "mac.local");
        assert!(sample.contains("old-secret"));
        assert!(!f.apply(&sample, home, "mac.local").contains("old-secret"));
    }
    #[test]
    fn selected_addresses_exact_and_synthetic_are_distinct_modes() {
        let mut f = Filter::default();
        f.scope = "listed".into();
        f.mode = "synthetic".into();
        f.rules = vec![Rule {
            source: "10.1.2.3".into(),
            alias: "PRIVATE_IP".into(),
            synthetic: "192.0.2.42".into(),
        }];
        f.validate().unwrap();
        let text = "10.1.2.3 10.1.2.30 10.1.2.4 IP:10.1.2.3:443";
        let home = Path::new("/Users/test");
        assert_eq!(
            f.apply(text, home, "host.invalid"),
            "192.0.2.42 10.1.2.30 10.1.2.4 IP:192.0.2.42:443"
        );
        f.mode = "aliases".into();
        assert_eq!(
            f.apply(text, home, "host.invalid"),
            "[PRIVATE_IP] 10.1.2.30 10.1.2.4 IP:[PRIVATE_IP]:443"
        );
        f.mode = "hide".into();
        assert_eq!(
            f.apply(text, home, "host.invalid"),
            "*** 10.1.2.30 10.1.2.4 IP:***:443"
        );
        f.rules[0].synthetic = "8.8.8.8".into();
        assert!(f.validate().is_err());
    }
    #[test]
    fn all_synthetic_values_are_examples_without_labels() {
        let mut f = Filter::default();
        f.mode = "synthetic".into();
        let source =
            "10.1.2.3 10.1.2.3 [fd00::1] aa:bb:cc:dd:ee:ff test machine.local /Users/test/repo";
        let out = f.apply(source, Path::new("/Users/test"), "machine.local");
        assert_eq!(out,"192.0.2.1 192.0.2.1 [2001:db8::2] 02:00:00:00:00:01 example-user-1 example-host-1.invalid /example/home/user-1/repo");
    }
}
