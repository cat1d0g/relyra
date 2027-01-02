//! An explicit owner action, independent of discovery, VM routes and filtering.
use crate::error::{Error, Result};
use serde_json::{Value, json};
use std::{
    io::Read,
    net::IpAddr,
    process::{Command, Stdio},
    sync::Mutex,
};

static LOOKUP: Mutex<()> = Mutex::new(());
const EU: &str = "https://ip.hetzner.com/";
const RU: &str = "https://myipv4.ru/ip";

pub(super) fn lookup() -> Result<Value> {
    let _lease = LOOKUP
        .try_lock()
        .map_err(|_| Error::Project("Проверка IP уже выполняется"))?;
    Ok(lookup_with(fetch))
}

fn lookup_with(fetch: impl Fn(&'static str, bool) -> Option<IpAddr> + Sync) -> Value {
    // Keep each result independent, including when both routes use the same exit.
    std::thread::scope(|s| {
        let eu6 = s.spawn(|| fetch(EU, true));
        let ru4 = s.spawn(|| fetch(RU, false));
        let ru6 = s.spawn(|| fetch(RU, true));
        json!({
            "EU":{"ipv4":fetch(EU, false),"ipv6":eu6.join().unwrap_or_default()},
            "RU":{"ipv4":ru4.join().unwrap_or_default(),"ipv6":ru6.join().unwrap_or_default()}
        })
    })
}

fn fetch(endpoint: &'static str, v6: bool) -> Option<IpAddr> {
    let family = if v6 { "-6" } else { "-4" };
    // No curlrc, cookies, redirects, owner headers, user-supplied URL or VM data.
    let mut child = Command::new("/usr/bin/curl")
        .env_clear()
        .current_dir("/")
        .args([
            "--disable",
            "--silent",
            "--fail",
            "--proto",
            "=https",
            "--max-filesize",
            "64",
            "--connect-timeout",
            "3",
            "--max-time",
            "5",
            "--write-out",
            "\n%{http_code}",
            family,
            endpoint,
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    let mut bytes = Vec::new();
    if child
        .stdout
        .take()
        .is_none_or(|out| out.take(69).read_to_end(&mut bytes).is_err())
        || bytes.len() > 68
    {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    }
    if !child.wait().ok()?.success() {
        return None;
    }
    parse(&bytes, v6)
}

fn parse(bytes: &[u8], v6: bool) -> Option<IpAddr> {
    let body = std::str::from_utf8(bytes.strip_suffix(b"\n200")?).ok()?;
    let ip = body.trim_end_matches(['\r', '\n']).parse::<IpAddr>().ok()?;
    match ip {
        IpAddr::V4(a)
            if !v6
                && !a.is_private()
                && !a.is_loopback()
                && !a.is_link_local()
                && !a.is_documentation()
                && !matches!(
                    a.octets(),
                    [0 | 224..=255, ..] | [100, 64..=127, ..] | [192, 0, 0, _] | [198, 18 | 19, ..]
                ) =>
        {
            Some(ip)
        }
        IpAddr::V6(a)
            if v6
                && (a.segments()[0] & 0xe000) == 0x2000
                && !matches!(
                    a.segments(),
                    [0x2001, 0xdb8 | 2, ..] | [0x3fff, 0..=0xfff, ..]
                ) =>
        {
            Some(ip)
        }
        _ => None,
    }
}

#[test]
fn regional_queries_keep_family_and_origin_on_partial_failure() {
    let result = lookup_with(|url, v6| match (url, v6) {
        ("https://ip.hetzner.com/", false) => "192.0.2.1".parse().ok(),
        ("https://ip.hetzner.com/", true) => None,
        ("https://myipv4.ru/ip", false) => "192.0.2.2".parse().ok(),
        ("https://myipv4.ru/ip", true) => "2001:db8::2".parse().ok(),
        _ => unreachable!(),
    });
    assert_eq!(
        result,
        json!({
            "EU":{"ipv4":"192.0.2.1","ipv6":null},
            "RU":{"ipv4":"192.0.2.2","ipv6":"2001:db8::2"}
        })
    );
}

#[test]
fn privacy_ip_requires_single_public_literal_and_success() {
    assert!(parse(b"1.1.1.1\n200", false).is_some());
    assert!(parse(b"2606:4700:4700::1111\r\n\n200", true).is_some());
    assert!(parse(b"1.1.1.1\n200", true).is_none());
    assert!(parse(b"1.1.1.1\n302", false).is_none());
    for bad in [
        "127.0.0.1",
        "10.0.0.2",
        "100.64.0.1",
        "192.0.2.1",
        "fe80::1",
        "::1",
        "2001:db8::1",
        "::ffff:1.1.1.1",
        "1.1.1.1\n2.2.2.2",
        "<html>",
        "1.1.1.1:80",
        "",
    ] {
        assert!(parse(format!("{bad}\n200").as_bytes(), bad.contains(':')).is_none());
    }
}
