//! VM network metadata only. No DNS, sockets, gate changes or persistence.
//! Keep credentials borrowed and out of diagnostics and catalog projections.
use std::{ffi::c_char, slice, str};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetworkKind {
    Offline,
    Socks5,
    Lab,
}

pub fn stored_mode(value: &str, allow_lab: bool) -> Option<NetworkKind> {
    match value {
        "proxy-lab" if allow_lab => Some(NetworkKind::Lab),
        "offline" | "proxy-dev" | "proxy-lab" => Some(NetworkKind::Offline),
        _ => None,
    }
}

pub fn valid_host(host: &str) -> bool {
    (1..=253).contains(&host.len())
        && host.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

#[derive(Debug, PartialEq, Eq)]
pub enum ParseError {
    Syntax,
    Length,
}

pub struct Socks<'a> {
    pub host: &'a str,
    pub port: u16,
    credentials: Option<(&'a str, &'a str)>,
}

impl<'a> Socks<'a> {
    pub fn parse(input: &'a str) -> Result<Self, ParseError> {
        use ParseError::{Length, Syntax};
        let spec = input.strip_prefix("socks5://").unwrap_or(input);
        // Only the first three colons delimit fields. Passwords may contain colons.
        let mut fields = spec.splitn(4, ':');
        let host = fields.next().ok_or(Syntax)?;
        let port = fields.next().ok_or(Syntax)?;
        if !valid_host(host) || port.len() > 5 || !port.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Syntax);
        }
        let port = port.parse::<u16>().ok().filter(|n| *n != 0).ok_or(Syntax)?;
        let credentials = match (fields.next(), fields.next()) {
            (None, None) => None,
            (Some(user), Some(password)) => {
                // Python Unicode \s also includes the four information separators.
                if user.is_empty()
                    || user.chars().any(|c| c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}'))
                    || password.is_empty()
                    || password.contains(['\r', '\n'])
                {
                    return Err(Syntax);
                }
                if user.len() > 255 || password.len() > 255 {
                    return Err(Length);
                }
                Some((user, password))
            }
            _ => return Err(Syntax),
        };
        Ok(Self { host, port, credentials })
    }

    pub fn auth(&self) -> Vec<u8> {
        let Some((user, password)) = self.credentials else {
            return Vec::new();
        };
        let mut bytes = Vec::with_capacity(user.len() + password.len() + 3);
        bytes.extend_from_slice(&[1, user.len() as u8]);
        bytes.extend_from_slice(user.as_bytes());
        bytes.push(password.len() as u8);
        bytes.extend_from_slice(password.as_bytes());
        bytes
    }
}

#[repr(C)]
pub struct ProxyFields {
    port: u16,
    auth_len: u16,
    host: [u8; 254],
    auth: [u8; 513],
}

/// # Safety
/// Input spans len bytes. The separate aligned output belongs to the caller
/// and may be read only on success. A non-null error has static lifetime.
#[no_mangle]
pub unsafe extern "C" fn lyra_socks_parse(
    input: *const u8,
    len: usize,
    out: *mut ProxyFields,
) -> *const c_char {
    let syntax = c"SOCKS5 — укажите хост:порт или хост:порт:логин:пароль";
    if input.is_null() || out.is_null() || len > isize::MAX as usize {
        return syntax.as_ptr();
    }
    let Ok(value) = str::from_utf8(slice::from_raw_parts(input, len)) else {
        return syntax.as_ptr();
    };
    let proxy = match Socks::parse(value) {
        Ok(proxy) => proxy,
        Err(ParseError::Syntax) => return syntax.as_ptr(),
        Err(ParseError::Length) => return c"Invalid SOCKS5 field length".as_ptr(),
    };
    let auth = proxy.auth();
    let mut result = ProxyFields {
        port: proxy.port,
        auth_len: auth.len() as u16,
        host: [0; 254],
        auth: [0; 513],
    };
    result.host[..proxy.host.len()].copy_from_slice(proxy.host.as_bytes());
    result.auth[..auth.len()].copy_from_slice(&auth);
    out.write(result);
    std::ptr::null()
}

/// # Safety
/// Input spans len bytes for this call. No stored string enables SOCKS.
#[no_mangle]
pub unsafe extern "C" fn lyra_stored_network(input: *const u8, len: usize, lab: bool) -> i32 {
    if input.is_null() || len > 9 {
        return -1;
    }
    match str::from_utf8(slice::from_raw_parts(input, len)).ok().and_then(|s| stored_mode(s, lab)) {
        Some(NetworkKind::Offline) => 0,
        Some(NetworkKind::Lab) => 1,
        _ => -1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_credentials_and_byte_limits() {
        let p = Socks::parse("socks5://Host_1:00001:é:x: y").unwrap();
        assert_eq!((p.host, p.port), ("Host_1", 1));
        assert_eq!(p.auth(), b"\x01\x02\xc3\xa9\x04x: y");
        assert!(Socks::parse("a:65535").unwrap().auth().is_empty());
        let field = "é".repeat(127) + "a";
        assert_eq!(Socks::parse(&format!("a:1:{field}:{field}")).unwrap().auth().len(), 513);
        assert!(matches!(Socks::parse(&format!("a:1:{field}b:x")), Err(ParseError::Length)));
        for spec in ["x:0", "x:000001", "x:+1", "x:1:u", "x:1:u:", "x:1:u\n:v",
                     "x:1:u\u{1c}:p", "x:1:u\u{a0}:p", "x:1:u:p\r", "[::1]:1"] {
            assert!(matches!(Socks::parse(spec), Err(ParseError::Syntax)));
        }
    }

    #[test]
    fn legacy_modes_never_imply_a_proxy() {
        for lab in [false, true] {
            assert!(stored_mode("socks5", lab).is_none());
            assert_eq!(stored_mode("proxy-dev", lab), Some(NetworkKind::Offline));
            assert_eq!(stored_mode("offline", lab), Some(NetworkKind::Offline));
            let expected = if lab { NetworkKind::Lab } else { NetworkKind::Offline };
            assert_eq!(stored_mode("proxy-lab", lab), Some(expected));
        }
    }
}
