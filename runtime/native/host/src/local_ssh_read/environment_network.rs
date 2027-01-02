//! Owner-clicked diagnostic of the *actual* guest's selected network path.
//! No VM/host changes, direct public egress probes, arbitrary endpoints, credential
//! collection, third-party account scores, or fallback to another route.
use super::{CleanSsh, ReadRunner, Reply};
mod ipguardian;
mod ipnet;
use serde_json::{json, Value};
use std::{
    io::ErrorKind,
    net::{IpAddr, Ipv4Addr, TcpListener},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

const LOCAL_SCRIPT: &str = r#"
set -f
ip=
if [ -x /usr/sbin/ip ]; then ip=/usr/sbin/ip
elif [ -x /sbin/ip ]; then ip=/sbin/ip
elif [ -x /usr/bin/ip ]; then ip=/usr/bin/ip
fi
default_route() {
  if [ -z "$ip" ]; then printf unknown; return; fi
  if data=$("$ip" "$1" route show table all default 2>/dev/null); then
    if [ -n "$data" ]; then printf present; else printf absent; fi
  else printf unknown
  fi
}
echo LYRA_NET_LOCAL_V1
printf 'route4=%s\n' "$(default_route -4)"
printf 'route6=%s\n' "$(default_route -6)"
if [ -r /etc/resolv.conf ]; then
  total=0; stub=0; qemu=0; other=0
  while read -r kind address REST || [ -n "$kind" ]; do
    if [ "$kind" != nameserver ]; then continue; fi
    total=$((total + 1))
    if [ "$total" -gt 64 ]; then echo dns=unknown; exit 0; fi
    case "$address" in
      127.*|::1) stub=$((stub + 1));;
      192.0.2.3) qemu=$((qemu + 1));;
      *) other=$((other + 1));;
    esac
  done < /etc/resolv.conf
  printf 'dns=%s/%s/%s/%s\n' "$total" "$stub" "$qemu" "$other"
else echo dns=unknown
fi
"#;

const HTTP_PROXY: &str = "http://127.0.0.1:3128";
const SOCKS_PROXY: &str = "socks5h://127.0.0.1:1080";
const PROBE_SECONDS: u64 = 8;
const SLOW_MILLIS: u64 = 2_000;

fn bounded_text(text: String, max: usize) -> String {
    if text.chars().count() <= max {
        return text;
    }
    let mut clipped = text.chars().take(max - 1).collect::<String>();
    clipped.push('…');
    clipped
}

fn row(
    id: &str,
    category: &str,
    label: &str,
    status: &str,
    value: impl Into<String>,
    detail: impl Into<String>,
    source: &str,
) -> Value {
    json!({
        "id":id, "category":category, "label":label, "status":status,
        "value":bounded_text(value.into(), 240), "detail":bounded_text(detail.into(), 640), "source":source
    })
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\"'\"'"))
}

fn local_command() -> String {
    format!(
        "/usr/bin/timeout 4 /usr/bin/env -i PATH=/usr/sbin:/usr/bin:/sbin:/bin LC_ALL=C /bin/sh -c {}",
        shell_quote(LOCAL_SCRIPT)
    )
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RouteEvidence {
    Present,
    Absent,
    Unknown,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct DnsEvidence {
    count: u8,
    stub: u8,
    qemu: u8,
    other: u8,
}
#[derive(Clone, Copy, Debug)]
struct LocalEvidence {
    v4: RouteEvidence,
    v6: RouteEvidence,
    dns: Option<DnsEvidence>,
}
impl Default for LocalEvidence {
    fn default() -> Self {
        Self {
            v4: RouteEvidence::Unknown,
            v6: RouteEvidence::Unknown,
            dns: None,
        }
    }
}

fn route_value(text: &str) -> Option<RouteEvidence> {
    match text {
        "present" => Some(RouteEvidence::Present),
        "absent" => Some(RouteEvidence::Absent),
        "unknown" => Some(RouteEvidence::Unknown),
        _ => None,
    }
}

fn parse_local(bytes: &[u8]) -> Option<LocalEvidence> {
    if bytes.len() > 256 {
        return None;
    }
    let text = std::str::from_utf8(bytes).ok()?;
    let mut lines = text.lines();
    if lines.next()? != "LYRA_NET_LOCAL_V1" {
        return None;
    }
    let v4 = route_value(lines.next()?.strip_prefix("route4=")?)?;
    let v6 = route_value(lines.next()?.strip_prefix("route6=")?)?;
    let dns_raw = lines.next()?.strip_prefix("dns=")?;
    let dns = if dns_raw == "unknown" {
        None
    } else {
        let nums = dns_raw
            .split('/')
            .map(|s| s.parse::<u8>())
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        let [count, stub, qemu, other]: [u8; 4] = nums.try_into().ok()?;
        if count > 64 || u16::from(stub) + u16::from(qemu) + u16::from(other) != u16::from(count) {
            return None;
        }
        Some(DnsEvidence {
            count,
            stub,
            qemu,
            other,
        })
    };
    if lines.next().is_some() {
        return None;
    }
    Some(LocalEvidence { v4, v6, dns })
}
fn route_row(id: &str, label: &str, result: RouteEvidence) -> Value {
    let (status, value, detail) = match result {
        RouteEvidence::Present => (
            "unknown",
            "Настроен",
            "Обнаружена запись default в таблице маршрутов гостя. Она не доказывает прямой выход в Интернет: сетевой фильтр Runtime может его блокировать. Внешний запрос в обход прокси не выполнялся.",
        ),
        RouteEvidence::Absent => (
            "pass",
            "Нет default",
            "В таблицах маршрутов гостя не обнаружен default; специальные маршруты и фактическую блокировку трафика эта проверка не доказывает.",
        ),
        RouteEvidence::Unknown => (
            "unknown",
            "Не проверено",
            "Не удалось получить подтверждённое состояние default-маршрута в госте.",
        ),
    };
    row(id, "isolation", label, status, value, detail, "guest")
}

fn dns_config_row(dns: Option<DnsEvidence>) -> Value {
    let (status, value, detail): (&str, String, String) = match dns {
        Some(e) if e.other > 0 => (
            "warn",
            format!("{} · вне локального списка: {}", e.count, e.other),
            "Обнаружены записи резолвера за пределами loopback и штатного локального адреса QEMU. Утечка трафика не доказана: внешние DNS-запросы напрямую не отправлялись.".into(),
        ),
        Some(e) if e.stub > 0 => (
            "unknown",
            format!("{} · локальный stub: {}", e.count, e.stub),
            "В resolv.conf указан локальный stub-резолвер. Его фактические upstream DNS-серверы и сетевой путь не подтверждены.".into(),
        ),
        Some(e) if e.qemu > 0 => (
            "pass",
            format!("{} · локальная сеть QEMU", e.qemu),
            "В resolv.conf указан штатный локальный DNS-адрес QEMU. Это проверка конфигурации, не доказательство отсутствия DNS-утечки.".into(),
        ),
        Some(_) => (
            "unknown",
            "Нет записей nameserver".into(),
            "Не удалось установить фактический DNS-механизм гостевой ОС.".into(),
        ),
        None => (
            "unknown",
            "Не проверено".into(),
            "Не удалось прочитать подтверждённую конфигурацию resolv.conf внутри гостя.".into(),
        ),
    };
    row(
        "guest_dns_config",
        "network",
        "Конфигурация DNS гостя",
        status,
        value,
        detail,
        "guest",
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Family {
    V4,
    V6,
}
impl Family {
    fn url(self) -> &'static str {
        match self {
            Self::V4 => "https://api.ipify.org",
            Self::V6 => "https://api6.ipify.org",
        }
    }
    fn id(self) -> &'static str {
        match self {
            Self::V4 => "external_ipv4",
            Self::V6 => "external_ipv6",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::V4 => "Внешний IPv4",
            Self::V6 => "Внешний IPv6",
        }
    }
}
enum Proxy {
    Offline,
    Http,
    Socks,
    Invalid,
}
impl Proxy {
    fn from_url(proxy: Option<&str>) -> Self {
        match proxy {
            None => Self::Offline,
            Some(HTTP_PROXY) => Self::Http,
            Some(SOCKS_PROXY) => Self::Socks,
            _ => Self::Invalid,
        }
    }
    fn url(&self) -> Option<&'static str> {
        match self {
            Self::Http => Some(HTTP_PROXY),
            Self::Socks => Some(SOCKS_PROXY),
            _ => None,
        }
    }
}
fn probe_command(proxy: &Proxy, family: Family) -> Option<String> {
    // All interpolated pieces are selected from fixed values above. In
    // particular never accept proxy credentials, destination addresses, or
    // proxy environment variables from the owner/guest.
    Some(format!(
        "/usr/bin/env -i PATH=/usr/bin:/bin LC_ALL=C /usr/bin/curl -q --silent --fail --max-time {PROBE_SECONDS} --connect-timeout 4 --noproxy '' --proxy {} --proto '=https' --max-filesize 64 --write-out '\\nLYRA_NET_HTTPS_V1 %{{http_code}} %{{time_total}} %{{time_appconnect}}\\n' {}",
        proxy.url()?,
        family.url()
    ))
}

#[derive(Debug, PartialEq, Eq)]
struct Observation {
    ip: IpAddr,
    total_ms: u64,
    tls_ms: u64,
}
enum Attempt {
    Success(Observation),
    Failed(&'static str),
    Unknown(&'static str),
}
impl Attempt {
    fn observed(&self) -> Option<&Observation> {
        match self {
            Self::Success(o) => Some(o),
            _ => None,
        }
    }
}

fn validate_public(ip: IpAddr, family: Family) -> bool {
    if !matches!(
        (ip, family),
        (IpAddr::V4(_), Family::V4) | (IpAddr::V6(_), Family::V6)
    ) {
        return false;
    }
    match ip {
        IpAddr::V4(v) => {
            let [a, b, _, _] = v.octets();
            !(v.is_private()
                || v.is_loopback()
                || v.is_link_local()
                || v.is_unspecified()
                || v.is_broadcast()
                || v.is_multicast()
                || v.is_documentation()
                || a == 0
                || a >= 224
                || a == 100 && (64..=127).contains(&b)
                || a == 198 && (18..=19).contains(&b))
        }
        IpAddr::V6(v) => {
            // Only ordinary global-unicast addresses; no mapped IPv4, scoped
            // addresses, ULA, documentation addresses or link-local values.
            let parts = v.segments();
            parts[0] & 0xe000 == 0x2000 && !(parts[0] == 0x2001 && parts[1] == 0x0db8)
        }
    }
}
fn milliseconds(s: &str) -> Option<u64> {
    if s.len() > 16 || s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return None;
    }
    let n: f64 = s.parse().ok()?;
    if !n.is_finite() || !(0.0..=12.0).contains(&n) {
        return None;
    }
    Some((n * 1000.0).round() as u64)
}
fn parse_probe(bytes: &[u8], family: Family) -> Option<Observation> {
    if bytes.len() > 160 {
        return None;
    }
    let raw = std::str::from_utf8(bytes).ok()?;
    let (body, stats) = raw.rsplit_once("\nLYRA_NET_HTTPS_V1 ")?;
    if body.trim().contains(char::is_whitespace) || !body.trim().is_ascii() {
        return None;
    }
    let ip = body.trim().parse::<IpAddr>().ok()?;
    if !validate_public(ip, family) {
        return None;
    }
    let [code, total, tls]: [&str; 3] = stats
        .trim()
        .split_ascii_whitespace()
        .collect::<Vec<_>>()
        .try_into()
        .ok()?;
    if code != "200" {
        return None;
    }
    let total_ms = milliseconds(total)?;
    let tls_ms = milliseconds(tls)?;
    if tls_ms > total_ms {
        return None;
    }
    Some(Observation {
        ip,
        total_ms,
        tls_ms,
    })
}

// RIPEstat network-info is public BGP routing data, not a location or
// reputation service. Resource is derived only from a successfully observed
// public IP (validated by family), never accepted from an arbitrary input.
const RIPE_SECONDS: u64 = 6;
fn ripe_command(proxy: &Proxy, observed: &Observation) -> Option<String> {
    let family = if observed.ip.is_ipv4() {
        Family::V4
    } else {
        Family::V6
    };
    if !validate_public(observed.ip, family) {
        return None;
    }
    Some(format!(
        "/usr/bin/env -i PATH=/usr/bin:/bin LC_ALL=C /usr/bin/curl -q --silent --fail --max-time {RIPE_SECONDS} --connect-timeout 4 --noproxy '' --proxy {} --proto '=https' --max-filesize 4096 --write-out '\\nLYRA_NET_RIPE_V1 %{{http_code}}\\n' 'https://stat.ripe.net/data/network-info/data.json?resource={}'",
        proxy.url()?, observed.ip
    ))
}

#[derive(Debug, PartialEq, Eq)]
struct RoutingData {
    asns: Vec<u32>,
    prefix: String,
}
fn matching_prefix(text: &str, observed: IpAddr) -> Option<String> {
    if text.len() > 49 || text.contains(char::is_whitespace) {
        return None;
    }
    let (address, bits) = text.split_once('/')?;
    if bits.is_empty() || !bits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let bits = bits.parse::<u32>().ok()?;
    let network = address.parse::<IpAddr>().ok()?;
    match (network, observed) {
        (IpAddr::V4(n), IpAddr::V4(ip)) if (1..=32).contains(&bits) => {
            let mask = u32::MAX << (32 - bits);
            let n = u32::from(n);
            if n & mask != n || u32::from(ip) & mask != n {
                return None;
            }
        }
        (IpAddr::V6(n), IpAddr::V6(ip)) if (1..=128).contains(&bits) => {
            let mask = u128::MAX << (128 - bits);
            let n = u128::from(n);
            if n & mask != n || u128::from(ip) & mask != n {
                return None;
            }
        }
        _ => return None,
    };
    Some(format!("{network}/{bits}"))
}
fn parse_ripe(bytes: &[u8], observed: IpAddr) -> Option<RoutingData> {
    if bytes.len() > 4140 {
        return None;
    }
    let text = std::str::from_utf8(bytes).ok()?;
    let (body, http) = text.rsplit_once("\nLYRA_NET_RIPE_V1 ")?;
    if body.len() > 4096 || http.trim() != "200" {
        return None;
    }
    let value = crate::strict_json::parse(body.as_bytes()).ok()?;
    if value["status"] != "ok" || value["status_code"] != 200 {
        return None;
    }
    let prefix = matching_prefix(value["data"]["prefix"].as_str()?, observed)?;
    let raw = value["data"]["asns"].as_array()?;
    if raw.is_empty() || raw.len() > 16 {
        return None;
    }
    let mut asns = Vec::with_capacity(raw.len());
    for v in raw {
        let n = if let Some(s) = v.as_str() {
            if s.is_empty() || s.len() > 10 || !s.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            s.parse::<u32>().ok()?
        } else {
            u32::try_from(v.as_u64()?).ok()?
        };
        if n == 0 {
            return None;
        }
        asns.push(n);
    }
    asns.sort_unstable();
    asns.dedup();
    Some(RoutingData { asns, prefix })
}
fn lookup_routing(
    pin: &CleanSsh,
    proxy: &Proxy,
    attempt: &Attempt,
    cancelled: &AtomicBool,
) -> Option<RoutingData> {
    let o = attempt.observed()?;
    let command = ripe_command(proxy, o)?;
    let reply = run(
        pin,
        &command,
        Duration::from_secs(RIPE_SECONDS + 4),
        cancelled,
    )?;
    if !reply.status.success() {
        return None;
    }
    parse_ripe(&reply.stdout, o.ip)
}
fn routing_row(
    v4: &Attempt,
    v6: &Attempt,
    r4: Option<&RoutingData>,
    r6: Option<&RoutingData>,
) -> Value {
    let expected = [v4, v6].iter().filter(|a| a.observed().is_some()).count();
    let data = [("IPv4", r4), ("IPv6", r6)]
        .iter()
        .filter_map(|(family, r)| {
            r.map(|r| {
                format!(
                    "{family}: {} · {}",
                    r.asns
                        .iter()
                        .map(|n| format!("AS{n}"))
                        .collect::<Vec<_>>()
                        .join(", "),
                    r.prefix
                )
            })
        })
        .collect::<Vec<_>>();
    let status = if expected > 0 && data.len() == expected {
        "pass"
    } else {
        "unknown"
    };
    let value = if data.is_empty() {
        "Не определено".into()
    } else {
        data.join(" · ")
    };
    row("external_asn", "external_ip", "ASN и маршрутизируемый префикс", status, value,
        format!("RIPEstat Network Info (публичные данные BGP/RIS, не геолокация и не репутация): подтверждено {} из {expected} наблюдённых IP. Запрос выполняется только через штатный прокси для успешно наблюдённого IP.", data.len()), "external")
}

// ipwho.is Free: HTTPS, keyless, up to 1000 queries/day per IP.
// https://ipwhois.io/documentation . One owner-clicked query per observed family;
// request country fields only, never security/identity classification or retries.
fn geo_command(proxy: &Proxy, observed: &Observation) -> Option<String> {
    let family = if observed.ip.is_ipv4() {
        Family::V4
    } else {
        Family::V6
    };
    if !validate_public(observed.ip, family) {
        return None;
    }
    Some(format!(
        "/usr/bin/env -i PATH=/usr/bin:/bin LC_ALL=C /usr/bin/curl -q --silent --fail --max-time {RIPE_SECONDS} --connect-timeout 4 --noproxy '' --proxy {} --proto '=https' --max-filesize 2048 --write-out '\\nLYRA_NET_GEO_V1 %{{http_code}}\\n' 'https://ipwho.is/{}?fields=ip,success,country,country_code&lang=ru'",
        proxy.url()?, observed.ip
    ))
}
#[derive(Debug, PartialEq, Eq)]
struct GeoData {
    country: String,
    code: String,
}
fn parse_geo(bytes: &[u8], observed: IpAddr) -> Option<GeoData> {
    if bytes.len() > 2090 {
        return None;
    }
    let text = std::str::from_utf8(bytes).ok()?;
    let (body, http) = text.rsplit_once("\nLYRA_NET_GEO_V1 ")?;
    if body.len() > 2048 || http.trim() != "200" {
        return None;
    }
    let v = crate::strict_json::parse(body.as_bytes()).ok()?;
    if v["success"].as_bool()? != true || v["ip"].as_str()?.parse::<IpAddr>().ok()? != observed {
        return None;
    }
    let code = v["country_code"].as_str()?;
    if code.len() != 2 || !code.bytes().all(|b| b.is_ascii_uppercase()) {
        return None;
    }
    let country = v["country"].as_str()?;
    if country.trim() != country
        || country.is_empty()
        || country.len() > 180
        || country.chars().count() > 80
        || !country.chars().any(char::is_alphabetic)
        || !country.chars().all(|c| {
            c.is_alphabetic()
                || matches!(
                    c,
                    ' ' | '-' | '\'' | '’' | '(' | ')' | '.' | ',' | '‐' | '–'
                )
        })
    {
        return None;
    }
    Some(GeoData {
        country: country.to_owned(),
        code: code.to_owned(),
    })
}
fn lookup_geo(
    pin: &CleanSsh,
    proxy: &Proxy,
    attempt: &Attempt,
    cancelled: &AtomicBool,
) -> Option<GeoData> {
    let o = attempt.observed()?;
    let command = geo_command(proxy, o)?;
    let reply = run(
        pin,
        &command,
        Duration::from_secs(RIPE_SECONDS + 4),
        cancelled,
    )?;
    if !reply.status.success() {
        return None;
    }
    parse_geo(&reply.stdout, o.ip)
}
fn geo_row(v4: &Attempt, v6: &Attempt, g4: Option<&GeoData>, g6: Option<&GeoData>) -> Value {
    let expected = [v4, v6].iter().filter(|a| a.observed().is_some()).count();
    let data = [("IPv4", g4), ("IPv6", g6)]
        .iter()
        .filter_map(|(family, g)| g.map(|g| format!("{family}: {} ({})", g.country, g.code)))
        .collect::<Vec<_>>();
    let status = if expected > 0 && data.len() == expected {
        "pass"
    } else {
        "unknown"
    };
    let value = if data.is_empty() {
        "Не определена".into()
    } else {
        data.join(" · ")
    };
    row("external_country", "external_ip", "Страна внешнего IP", status, value,
        format!("ipwho.is, открытый сервис геолокации: определено {} из {expected} наблюдённых IP. Это приблизительное местоположение IP, не физическое местоположение VM. Запрос выполняется через штатный прокси; при недоступности или лимите сервиса запасных запросов нет.", data.len()), "external")
}

// RIPEstat DNS Blocklists reports individual DNSBL results, chiefly for
// email policy and known spam/abuse sources, not an all-purpose threat or
// platform-trust score. See https://stat.ripe.net/docs/data-api/api-endpoints/dns-blocklists.
const DNSBL_SECONDS: u64 = 4;
fn blocklist_command(proxy: &Proxy, observed: &Observation) -> Option<String> {
    let family = if observed.ip.is_ipv4() {
        Family::V4
    } else {
        Family::V6
    };
    if !validate_public(observed.ip, family) {
        return None;
    }
    Some(format!("/usr/bin/env -i PATH=/usr/bin:/bin LC_ALL=C /usr/bin/curl -q --silent --fail --max-time {DNSBL_SECONDS} --connect-timeout 3 --noproxy '' --proxy {} --proto '=https' --max-filesize 32768 --write-out '\\nLYRA_NET_DNSBL_V1 %{{http_code}}\\n' 'https://stat.ripe.net/data/dns-blocklists/data.json?resource={}'",proxy.url()?,observed.ip))
}
#[derive(Debug, PartialEq, Eq)]
struct BlocklistHit {
    name: String,
    operator: String,
    time: String,
}
#[derive(Debug, PartialEq, Eq)]
struct BlocklistData {
    pending: bool,
    completed: usize,
    unavailable: usize,
    hits: Vec<BlocklistHit>,
}
fn safe_list_label(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 96
        && s.trim() == s
        && s.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(b, b' ' | b'-' | b'_' | b'.' | b'/' | b'(' | b')' | b'&')
        })
}
fn safe_list_time(s: &str) -> bool {
    (19..=40).contains(&s.len())
        && s.as_bytes().get(4) == Some(&b'-')
        && s.as_bytes().get(7) == Some(&b'-')
        && matches!(s.as_bytes().get(10), Some(b'T' | b' '))
        && s.bytes().all(|b| {
            b.is_ascii_digit() || matches!(b, b'-' | b'+' | b':' | b'.' | b'T' | b'Z' | b' ')
        })
}
fn parse_blocklists(bytes: &[u8], observed: IpAddr) -> Option<BlocklistData> {
    if bytes.len() > 32810 {
        return None;
    }
    let text = std::str::from_utf8(bytes).ok()?;
    let (body, http) = text.rsplit_once("\nLYRA_NET_DNSBL_V1 ")?;
    if body.len() > 32768 || http.trim() != "200" {
        return None;
    }
    let v = crate::strict_json::parse(body.as_bytes()).ok()?;
    if v["status"] != "ok" || v["status_code"] != 200 {
        return None;
    }
    let data = &v["data"];
    if data["parameters"]["resource"]
        .as_str()?
        .parse::<IpAddr>()
        .ok()?
        != observed
    {
        return None;
    }
    let pending = data["pending_results"].as_bool()?;
    let lists = data["blocklists"].as_object()?;
    if lists.len() > 64 {
        return None;
    }
    let lookup = data["data"].as_object()?;
    if lookup.len() > 64 {
        return None;
    }
    let mut result = BlocklistData {
        pending,
        completed: 0,
        unavailable: 0,
        hits: Vec::new(),
    };
    for (id, rec) in lookup {
        match rec["status"].as_str()? {
            "listed" => {
                // An explicit successful result and corresponding metadata from
                // the same response are both required. Do not infer a hit from
                // a list name, a policy code, or a request failure alone.
                let m = lists.get(id)?;
                let name = m["name"].as_str()?;
                let operator = m["operator"].as_str()?;
                let time = rec["query_time"].as_str()?;
                if !safe_list_label(name) || !safe_list_label(operator) || !safe_list_time(time) {
                    return None;
                }
                result.completed += 1;
                result.hits.push(BlocklistHit {
                    name: name.to_owned(),
                    operator: operator.to_owned(),
                    time: time.to_owned(),
                });
            }
            "notlisted" => {
                let time = rec["query_time"].as_str()?;
                if !safe_list_time(time) {
                    return None;
                }
                result.completed += 1;
            }
            "failed" | "unsupported" | "toomanyrequesttoday" => result.unavailable += 1,
            _ => return None,
        }
    }
    Some(result)
}
fn lookup_blocklists(
    pin: &CleanSsh,
    proxy: &Proxy,
    attempt: &Attempt,
    cancelled: &AtomicBool,
) -> Option<BlocklistData> {
    let o = attempt.observed()?;
    let cmd = blocklist_command(proxy, o)?;
    let fetch = || {
        let reply = run(pin, &cmd, Duration::from_secs(DNSBL_SECONDS + 4), cancelled)?;
        if !reply.status.success() {
            return None;
        }
        parse_blocklists(&reply.stdout, o.ip)
    };
    let first = fetch()?;
    // RIPEstat may return cached partial results while lookups run. At most
    // one bounded follow-up, and never retry rate-limited/failed HTTP requests.
    if first.pending && first.unavailable == 0 && !cancelled.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(400));
        if let Some(second) = fetch() {
            return Some(second);
        }
    }
    Some(first)
}
fn blocklist_row(
    v4: &Attempt,
    v6: &Attempt,
    b4: Option<&BlocklistData>,
    b6: Option<&BlocklistData>,
) -> Value {
    let expected = [v4, v6].iter().filter(|a| a.observed().is_some()).count();
    let results = [("IPv4", b4), ("IPv6", b6)];
    let mut complete = 0usize;
    let mut unavailable = 0usize;
    let mut families_complete = 0usize;
    let mut hits = Vec::new();
    for (family, result) in results {
        if let Some(r) = result {
            complete += r.completed;
            unavailable += r.unavailable;
            if !r.pending && r.unavailable == 0 && r.completed > 0 {
                families_complete += 1;
            }
            for h in &r.hits {
                hits.push(format!("{family}: {} ({}, {})", h.name, h.operator, h.time));
            }
        }
    }
    let status = if !hits.is_empty() {
        "warn"
    } else if expected > 0 && families_complete == expected {
        "pass"
    } else {
        "unknown"
    };
    let value = if !hits.is_empty() {
        format!(
            "{} совпадений: {}",
            hits.len(),
            hits.iter().take(6).cloned().collect::<Vec<_>>().join(" · ")
        )
    } else if complete > 0 {
        format!("Нет совпадений в {complete} завершённых проверках")
    } else {
        "Нет подтверждённых результатов".into()
    };
    row("external_reputation","external_ip","Публичные DNS-списки (DNSBL)",status,value,
        format!("RIPEstat DNS Blocklists: завершено {complete} проверок отдельных списков, недоступно {unavailable}, полные результаты для {families_complete} из {expected} наблюдённых IP. Показаны совпадения с конкретными списками по данным их операторов и времени запроса; некоторые списки относятся к политике почтовых серверов. Даже отсутствие совпадений не доказывает безопасность IP; совпадение не доказывает вредоносность VM. Это не оценка доверия или доступности сторонних сервисов."),"external")
}

fn stability_row(v4: &Attempt, v6: &Attempt, repeated: Option<&Attempt>) -> Value {
    let family = if v4.observed().is_some() {
        Some("IPv4")
    } else if v6.observed().is_some() {
        Some("IPv6")
    } else {
        None
    };
    let (status, value) = match (family, repeated) {
        (Some(_), Some(Attempt::Success(_))) => ("pass", "2 из 2"),
        (Some(_), Some(Attempt::Failed(_))) => ("warn", "1 из 2"),
        _ => ("unknown", "Не измерено"),
    };
    row("proxy_stability", "proxy", "Повторяемость HTTPS-запроса", status, value,
        format!("Один дополнительный короткий запрос к уже успешному endpoint {}. Сравнивается только наличие корректного ответа, не изменение IP. Два запроса не доказывают долговременную стабильность.", family.unwrap_or("не определён")), "guest")
}

fn run(pin: &CleanSsh, command: &str, deadline: Duration, cancelled: &AtomicBool) -> Option<Reply> {
    if cancelled.load(Ordering::Acquire) || pin.check().is_err() {
        return None;
    }
    let mut cmd = pin.identity.fixed_command(command).ok()?;
    let mut runner = ReadRunner::default();
    let reply = runner.run_cancelled(&mut cmd, deadline, cancelled);
    if !runner.ready_to_shutdown() {
        // Match native owner SSH runner lifecycle policy: avoid claiming
        // safe recovery after uncertain exact-child cleanup.
        std::process::exit(1);
    }
    if pin.check().is_err() || cancelled.load(Ordering::Acquire) {
        return None;
    }
    reply.ok().filter(|r| !r.host_pin_rejected)
}

fn failed_curl(code: Option<i32>) -> Attempt {
    match code {
        Some(5 | 6) => Attempt::Failed("Не удалось разрешить имя назначения по выбранному пути."),
        Some(7) => Attempt::Failed("Не удалось установить TCP-соединение."),
        Some(22) => Attempt::Failed("Сервис проверки ответил ошибкой HTTP."),
        Some(28) => Attempt::Failed("Истекло ограничение времени запроса."),
        Some(35 | 51 | 60) => Attempt::Failed("Не подтверждено TLS-соединение или сертификат."),
        Some(56) => Attempt::Failed("Соединение прервано при получении ответа."),
        Some(63) => Attempt::Failed("Ответ превысил допустимый размер."),
        Some(126 | 127 | 255) | None => Attempt::Unknown("SSH или curl в госте недоступны."),
        Some(_) => Attempt::Failed("HTTPS-запрос завершился без успешного ответа."),
    }
}

fn probe(pin: &CleanSsh, proxy: &Proxy, family: Family, cancelled: &AtomicBool) -> Attempt {
    let Some(command) = probe_command(proxy, family) else {
        return Attempt::Unknown("Штатный локальный прокси не настроен.");
    };
    let Some(reply) = run(
        pin,
        &command,
        Duration::from_secs(PROBE_SECONDS + 4),
        cancelled,
    ) else {
        return Attempt::Unknown("Не удалось безопасно завершить ограниченную SSH-проверку.");
    };
    if !reply.status.success() {
        return failed_curl(reply.status.code());
    }
    parse_probe(&reply.stdout, family)
        .map(Attempt::Success)
        .unwrap_or(Attempt::Unknown(
            "Ответ не подтвердил публичный адрес ожидаемого семейства.",
        ))
}

fn ip_row(family: Family, attempt: &Attempt) -> Value {
    let (status, value, detail) = match attempt {
        Attempt::Success(o) => (
            "pass",
            o.ip.to_string(),
            format!("Адрес, наблюдаемый сервисом {} для HTTPS-запроса из VM через выбранный прокси; не адрес интерфейса гостя. TLS: {} мс.", family.url(), o.tls_ms),
        ),
        Attempt::Failed(reason) | Attempt::Unknown(reason) => (
            "unknown",
            "Не определён".into(),
            format!("{reason} Наличие или отсутствие этой семьи адресов не доказано."),
        ),
    };
    row(
        family.id(),
        "external_ip",
        family.label(),
        status,
        value,
        detail,
        "external",
    )
}

fn proxy_rows(
    proxy: &Proxy,
    v4: Option<&Attempt>,
    v6: Option<&Attempt>,
    r4: Option<&RoutingData>,
    r6: Option<&RoutingData>,
    g4: Option<&GeoData>,
    g6: Option<&GeoData>,
    b4: Option<&BlocklistData>,
    b6: Option<&BlocklistData>,
    repeated: Option<&Attempt>,
) -> Vec<Value> {
    let (Some(v4), Some(v6)) = (v4, v6) else {
        let (status, detail) = match proxy {
            Proxy::Offline => (
                "na",
                "VM в режиме без Интернета; внешние запросы не выполнялись.",
            ),
            _ => (
                "unknown",
                "Адрес локального прокси не совпал со штатным; запросы не выполнялись.",
            ),
        };
        return vec![
            row(
                "proxy_https",
                "proxy",
                "HTTPS через прокси",
                status,
                "Не проверялось",
                detail,
                "guest",
            ),
            row(
                "proxy_latency",
                "proxy",
                "Время HTTPS-запроса",
                status,
                "Не проверялось",
                detail,
                "guest",
            ),
            row(
                "proxy_dns",
                "network",
                "Разрешение имени через прокси",
                status,
                "Не проверялось",
                detail,
                "guest",
            ),
            row(
                Family::V4.id(),
                "external_ip",
                Family::V4.label(),
                status,
                "Не проверялось",
                detail,
                "external",
            ),
            row(
                Family::V6.id(),
                "external_ip",
                Family::V6.label(),
                status,
                "Не проверялось",
                detail,
                "external",
            ),
            row(
                "external_asn",
                "external_ip",
                "ASN и маршрутизируемый префикс",
                status,
                "Не проверялось",
                detail,
                "external",
            ),
            row(
                "external_country",
                "external_ip",
                "Страна внешнего IP",
                status,
                "Не проверялось",
                detail,
                "external",
            ),
            row(
                "external_reputation",
                "external_ip",
                "Публичные DNS-списки (DNSBL)",
                status,
                "Не проверялось",
                detail,
                "external",
            ),
            row(
                "proxy_stability",
                "proxy",
                "Повторяемость HTTPS-запроса",
                status,
                "Не проверялось",
                detail,
                "guest",
            ),
            row(
                "proxy_throughput",
                "proxy",
                "Пропускная способность",
                status,
                "Не измерялась",
                "Нагрузочный тест не выполнялся.",
                "guest",
            ),
        ];
    };

    let successful = [v4, v6]
        .iter()
        .filter_map(|a| a.observed())
        .collect::<Vec<_>>();
    let (https_status, https_value, https_detail, dns_status, dns_value) = if successful.is_empty()
    {
        let known_failure = matches!(v4, Attempt::Failed(_)) || matches!(v6, Attempt::Failed(_));
        (
            if known_failure { "fail" } else { "unknown" },
            "Нет подтверждённого ответа",
            "Ни один из двух ограниченных HTTPS-запросов не подтвердил успешный ответ. Это проверка только фиксированных адресов ipify, а не всего Интернета.",
            "unknown",
            "Не подтверждено",
        )
    } else {
        (
            "pass",
            if successful.len() == 2 { "2 из 2" } else { "1 из 2" },
            "Получен корректный HTTP 200 по TLS через штатный локальный прокси; адреса назначения — api.ipify.org и api6.ipify.org.",
            "pass",
            "Подтверждён запрос по имени",
        )
    };
    let (latency_status, latency_value) = if successful.is_empty() {
        ("unknown", "Не измерено".into())
    } else {
        let s = [
            v4.observed().map(|o| format!("IPv4: {} мс", o.total_ms)),
            v6.observed().map(|o| format!("IPv6: {} мс", o.total_ms)),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        (
            if successful.iter().any(|o| o.total_ms > SLOW_MILLIS) {
                "warn"
            } else {
                "pass"
            },
            s,
        )
    };
    vec![
        row("proxy_https", "proxy", "HTTPS через прокси", https_status, https_value, https_detail, "guest"),
        row("proxy_latency", "proxy", "Время HTTPS-запроса", latency_status, latency_value,
            "Полное время одного запроса на каждый доступный endpoint; предупреждение при времени более 2000 мс. Это не скорость канала и не проверка стабильности.", "guest"),
        row("proxy_dns", "network", "Разрешение имени через прокси", dns_status, dns_value,
            "HTTPS-запрос использовал доменное имя через HTTP CONNECT или SOCKS5h. Это не независимая проверка DNS-утечек; запросы без прокси не выполнялись.", "guest"),
        ip_row(Family::V4, v4),
        if v4.observed().is_some() && v6.observed().is_none() {
            row(Family::V6.id(),"external_ip",Family::V6.label(),"na","Не наблюдался","Публичный IPv4 подтверждён, публичный IPv6 не наблюдался. Это не утверждение об отсутствии поддержки IPv6.","external")
        } else { ip_row(Family::V6, v6) },
        routing_row(v4, v6, r4, r6),
        geo_row(v4, v6, g4, g6),
        blocklist_row(v4, v6, b4, b6),
        stability_row(v4, v6, repeated),
        row("proxy_throughput", "proxy", "Пропускная способность", "unknown", "Не измерялась",
            "Нагрузочный тест не выполнялся; время малого HTTPS-запроса не является измерением пропускной способности.", "guest"),
    ]
}

#[allow(dead_code)]
pub(super) fn collect(pin: &CleanSsh, proxy: Option<&str>) -> Vec<Value> {
    collect_cancelled(pin, proxy, &AtomicBool::new(false))
}

#[allow(dead_code)]
pub(super) fn collect_cancelled(
    pin: &CleanSsh,
    proxy: Option<&str>,
    cancelled: &AtomicBool,
) -> Vec<Value> {
    collect_internal(pin, proxy, cancelled, false).0
}

pub(super) fn collect_with_ipnet(
    pin: &CleanSsh,
    proxy: Option<&str>,
) -> (Vec<Value>, Value, &'static str) {
    collect_internal(pin, proxy, &AtomicBool::new(false), true)
}

fn ipv6_state(v4: &Attempt, v6: &Attempt) -> &'static str {
    if v6.observed().is_some() {
        "observed"
    } else if v4.observed().is_some() {
        "not_observed"
    } else {
        "not_checked"
    }
}

// A transient listener on host loopback is the only destination of this
// active check. The guest uses the fixed private slirp host alias, not a
// public IP, DNS, a user-supplied target or the configured external proxy.
// The TCP handshake sends no application data. This tests that one direct
// host path, not whether all possible public/UDP/DNS routes are leak-free.
fn isolation_probe_row(status: &str, value: &str, detail: &str) -> Value {
    row("guest_isolation_probe", "isolation", "Активная локальная проверка изоляции",
        status, value, detail, "guest")
}

fn isolation_probe_evidence(code: Option<i32>, output: &[u8], accepted: Option<bool>) -> Value {
    let unknown = || isolation_probe_row("unknown", "Не проверено",
        "Не удалось подтвердить попытку TCP-соединения с локальным тестовым адресом хоста.");
    // Refuse ambiguous, unexpected or missing outputs. Timeout is counted
    // only when the pinned shell acknowledged the start of this exact probe.
    let connected = code == Some(0) && output == b"LYRA_LOCAL_ISOLATION_V1\nconnected\n";
    let blocked = (code == Some(0) && output == b"LYRA_LOCAL_ISOLATION_V1\nblocked\n")
        || (code == Some(124) && output == b"LYRA_LOCAL_ISOLATION_V1\n");
    if !connected && !blocked { return unknown(); }
    if connected || accepted == Some(true) {
        return isolation_probe_row("fail", "TCP-соединение установлено",
            "VM смогла установить прямое TCP-соединение с тестовым адресом хоста. Проверьте конфигурацию изоляции.");
    }
    if accepted == Some(false) && blocked {
        return isolation_probe_row("pass", "Прямое соединение не прошло",
            "Попытка TCP-соединения с одноразовым локальным тестовым адресом хоста через фиксированный QEMU-шлюз не прошла. Публичный интернет и DNS этим тестом не проверяются.");
    }
    unknown()
}

fn isolation_probe(pin: &CleanSsh, cancelled: &AtomicBool) -> Value {
    let unknown = || isolation_probe_evidence(None, b"", None);
    if cancelled.load(Ordering::Acquire) || pin.check().is_err() { return unknown(); }
    let Ok(listener) = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)) else { return unknown(); };
    let Ok(addr) = listener.local_addr() else { return unknown(); };
    if listener.set_nonblocking(true).is_err() { return unknown(); }
    // Port is acquired exclusively from the bound socket, not from caller input.
    // The guest opens and immediately closes a TCP connection without payload.
    let guest_script = format!("printf 'LYRA_LOCAL_ISOLATION_V1\\n'; if ( : <>/dev/tcp/192.0.2.1/{} ) 2>/dev/null; then printf 'connected\\n'; else printf 'blocked\\n'; fi", addr.port());
    let command = format!("/usr/bin/timeout 3 /usr/bin/env -i PATH=/usr/bin:/bin LC_ALL=C /bin/bash -c {}", shell_quote(&guest_script));
    let Some(reply) = run(pin, &command, Duration::from_secs(8), cancelled) else { return unknown(); };
    let accepted = match listener.accept() {
        Ok((stream, _)) => { drop(stream); Some(true) },
        Err(e) if e.kind() == ErrorKind::WouldBlock => Some(false),
        Err(_) => None,
    };
    isolation_probe_evidence(reply.status.code(), &reply.stdout, accepted)
}

fn collect_internal(
    pin: &CleanSsh,
    proxy: Option<&str>,
    cancelled: &AtomicBool,
    include_ipnet: bool,
) -> (Vec<Value>, Value, &'static str) {
    let local = run(pin, &local_command(), Duration::from_secs(8), cancelled)
        .filter(|reply| reply.status.success())
        .and_then(|reply| parse_local(&reply.stdout))
        .unwrap_or_default();
    let mut rows = vec![
        route_row("guest_default_route_v4", "Default-маршрут IPv4", local.v4),
        route_row("guest_default_route_v6", "Default-маршрут IPv6", local.v6),
        dns_config_row(local.dns),
        isolation_probe(pin, cancelled),
    ];
    let proxy = Proxy::from_url(proxy);
    let mut ipnet_report = ipnet::unavailable(&proxy);
    let mut state = "not_checked";
    if proxy.url().is_some() {
        // Fixed family-specific endpoints only, no direct/bypass fallback.
        // Families run independently and concurrently. The bounded second
        // phase looks up only successfully observed IPs and repeats one
        // already-successful HTTPS endpoint; no load or fallback tests.
        let fallback = || Attempt::Unknown("Проверка была прервана.");
        let (v4, v6) = std::thread::scope(|scope| {
            let v4 = scope.spawn(|| probe(pin, &proxy, Family::V4, cancelled));
            let v6 = scope.spawn(|| probe(pin, &proxy, Family::V6, cancelled));
            (
                v4.join().unwrap_or_else(|_| fallback()),
                v6.join().unwrap_or_else(|_| fallback()),
            )
        });
        state = ipv6_state(&v4, &v6);
        let (r4, r6, g4, g6, b4, b6, repeated, net) = std::thread::scope(|scope| {
            let r4 = scope.spawn(|| lookup_routing(pin, &proxy, &v4, cancelled));
            let r6 = scope.spawn(|| lookup_routing(pin, &proxy, &v6, cancelled));
            let g4 = scope.spawn(|| lookup_geo(pin, &proxy, &v4, cancelled));
            let g6 = scope.spawn(|| lookup_geo(pin, &proxy, &v6, cancelled));
            let b4 = scope.spawn(|| lookup_blocklists(pin, &proxy, &v4, cancelled));
            let b6 = scope.spawn(|| lookup_blocklists(pin, &proxy, &v6, cancelled));
            let net = scope.spawn(|| {
                if include_ipnet {
                    ipnet::collect_report(pin, &proxy, &v4, &v6, cancelled)
                } else {
                    ipnet::unavailable(&proxy)
                }
            });
            let repeated = scope.spawn(|| {
                let family = if v4.observed().is_some() {
                    Family::V4
                } else if v6.observed().is_some() {
                    Family::V6
                } else {
                    return None;
                };
                Some(probe(pin, &proxy, family, cancelled))
            });
            (
                r4.join().unwrap_or(None),
                r6.join().unwrap_or(None),
                g4.join().unwrap_or(None),
                g6.join().unwrap_or(None),
                b4.join().unwrap_or(None),
                b6.join().unwrap_or(None),
                repeated.join().unwrap_or(None),
                net.join().unwrap_or_else(|_| ipnet::unavailable(&proxy)),
            )
        });
        ipnet_report = net;
        rows.extend(proxy_rows(
            &proxy,
            Some(&v4),
            Some(&v6),
            r4.as_ref(),
            r6.as_ref(),
            g4.as_ref(),
            g6.as_ref(),
            b4.as_ref(),
            b6.as_ref(),
            repeated.as_ref(),
        ));
    } else {
        rows.extend(proxy_rows(
            &proxy, None, None, None, None, None, None, None, None, None,
        ));
    }
    (rows, ipnet_report, state)
}

/// Additional explicitly requested, keyless IP evidence. Results are not
/// incorporated into the Environment Check score. Only actual public exit
/// addresses discovered in this pinned guest via the current proxy are used.
pub(super) fn collect_ip_intelligence(pin: &CleanSsh, proxy_url: &str) -> Vec<Value> {
    let proxy = Proxy::from_url(Some(proxy_url));
    let cancelled = AtomicBool::new(false);
    let fallback = || Attempt::Unknown("Проверка была прервана.");
    let (v4, v6) = std::thread::scope(|scope| {
        let v4 = scope.spawn(|| probe(pin, &proxy, Family::V4, &cancelled));
        let v6 = scope.spawn(|| probe(pin, &proxy, Family::V6, &cancelled));
        (
            v4.join().unwrap_or_else(|_| fallback()),
            v6.join().unwrap_or_else(|_| fallback()),
        )
    });
    ipguardian::collect(pin, &proxy, &v4, &v6, &cancelled)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_isolation_requires_confirmed_attempt_and_host_observation() {
        let start = b"LYRA_LOCAL_ISOLATION_V1\n";
        let denied = b"LYRA_LOCAL_ISOLATION_V1\nblocked\n";
        let connected = b"LYRA_LOCAL_ISOLATION_V1\nconnected\n";
        assert_eq!(isolation_probe_evidence(Some(0), denied, Some(false))["status"], "pass");
        assert_eq!(isolation_probe_evidence(Some(124), start, Some(false))["status"], "pass");
        assert_eq!(isolation_probe_evidence(Some(0), connected, Some(false))["status"], "fail");
        assert_eq!(isolation_probe_evidence(Some(0), denied, Some(true))["status"], "fail");
        assert_eq!(isolation_probe_evidence(Some(0), denied, None)["status"], "unknown");
        assert_eq!(isolation_probe_evidence(Some(124), b"", Some(false))["status"], "unknown");
        assert_eq!(isolation_probe_evidence(Some(127), start, Some(false))["status"], "unknown");
        assert_eq!(isolation_probe_evidence(Some(0), b"unexpected", Some(false))["status"], "unknown");
    }
    #[test]
    fn local_output_is_bounded_and_exact() {
        let data = b"LYRA_NET_LOCAL_V1\nroute4=present\nroute6=absent\ndns=2/1/1/0\n";
        let e = parse_local(data).unwrap();
        assert_eq!(e.v4, RouteEvidence::Present);
        assert_eq!(e.v6, RouteEvidence::Absent);
        assert_eq!(
            e.dns,
            Some(DnsEvidence {
                count: 2,
                stub: 1,
                qemu: 1,
                other: 0
            })
        );
        for bad in [
            b"LYRA_NET_LOCAL_V1\nroute4=present\nroute6=absent\ndns=2/1/1/1\n".as_slice(),
            b"LYRA_NET_LOCAL_V1\nroute4=present\nroute6=absent\ndns=255/255/0/0\n",
            b"LYRA_NET_LOCAL_V1\nroute4=192.168.1.1\nroute6=absent\ndns=unknown\n",
            b"LYRA_NET_LOCAL_V1\nroute4=unknown\nroute6=unknown\ndns=unknown\nextra",
        ] {
            assert!(parse_local(bad).is_none());
        }
    }
    #[test]
    fn only_fixed_proxy_and_ipify_endpoints_are_generated() {
        for p in [Proxy::Http, Proxy::Socks] {
            for family in [Family::V4, Family::V6] {
                let cmd = probe_command(&p, family).unwrap();
                assert!(cmd.contains(p.url().unwrap()));
                assert!(cmd.ends_with(family.url()));
                assert!(cmd.contains("--noproxy ''"));
                assert!(cmd.contains("--proto '=https'"));
                assert!(!cmd.contains("--insecure"));
                assert!(!cmd.contains("--location"));
            }
        }
        assert!(probe_command(&Proxy::Offline, Family::V4).is_none());
        let invalid = Proxy::from_url(Some("http://1.2.3.4:80;pwd"));
        assert!(probe_command(&invalid, Family::V4).is_none());
    }
    #[test]
    fn ip_reply_requires_family_public_address_and_valid_timing() {
        let v4 = parse_probe(
            b"8.8.8.8\nLYRA_NET_HTTPS_V1 200 0.125100 0.100001\n",
            Family::V4,
        )
        .unwrap();
        assert_eq!(v4.total_ms, 125);
        assert_eq!(v4.tls_ms, 100);
        assert_eq!(
            parse_probe(
                b"2606:4700:4700::1111\nLYRA_NET_HTTPS_V1 200 0.200000 0.123000\n",
                Family::V6
            )
            .unwrap()
            .total_ms,
            200
        );
        for bad in [
            b"127.0.0.1\nLYRA_NET_HTTPS_V1 200 0.125 0.100\n".as_slice(),
            b"192.168.1.1\nLYRA_NET_HTTPS_V1 200 0.125 0.100\n",
            b"100.64.1.1\nLYRA_NET_HTTPS_V1 200 0.125 0.100\n",
            b"203.0.113.1\nLYRA_NET_HTTPS_V1 200 0.125 0.100\n",
            b"2606:4700:4700::1111\nLYRA_NET_HTTPS_V1 200 0.125 0.100\n",
            b"8.8.8.8\nLYRA_NET_HTTPS_V1 302 0.125 0.100\n",
            b"8.8.8.8\nLYRA_NET_HTTPS_V1 200 NaN 0.100\n",
            b"8.8.8.8\nLYRA_NET_HTTPS_V1 200 0.125 0.200\n",
            b"8.8.8.8\nLYRA_NET_HTTPS_V1 200 0.125 0.100\nextra",
            b"8.8.8.8\nLYRA_NET_HTTPS_V1 200 0.125 0.100\nLYRA_NET_HTTPS_V1 200 0.125 0.100\n",
        ] {
            assert!(parse_probe(bad, Family::V4).is_none(), "{bad:?}");
        }
        assert!(parse_probe(
            b"::ffff:8.8.8.8\nLYRA_NET_HTTPS_V1 200 0.125 0.100\n",
            Family::V6
        )
        .is_none());
    }
    #[test]
    fn ripe_requires_valid_http_and_matching_bgp_prefix() {
        let observed = "8.8.8.8".parse().unwrap();
        let good = br#"{"status":"ok","status_code":200,"data":{"asns":["15169",13335,"15169"],"prefix":"8.8.8.0/24"}}"#;
        let envelope = |body: &[u8], code: &str| {
            [body, b"\nLYRA_NET_RIPE_V1 ", code.as_bytes(), b"\n"].concat()
        };
        assert_eq!(
            parse_ripe(&envelope(good, "200"), observed),
            Some(RoutingData {
                asns: vec![13335, 15169],
                prefix: "8.8.8.0/24".into()
            })
        );
        assert!(parse_ripe(&envelope(good, "302"), observed).is_none());
        for malformed in [
            br#"{"status":"error","status_code":200,"data":{"asns":[15169],"prefix":"8.8.8.0/24"}}"#.as_slice(),
            br#"{"status":"ok","status_code":200,"data":{"asns":["AS15169"],"prefix":"8.8.8.0/24"}}"#,
            br#"{"status":"ok","status_code":200,"data":{"asns":[0],"prefix":"8.8.8.0/24"}}"#,
            br#"{"status":"ok","status_code":200,"data":{"asns":[15169],"prefix":"8.8.8.1/24"}}"#,
            br#"{"status":"ok","status_code":200,"data":{"asns":[15169],"prefix":"1.1.1.0/24"}}"#,
            br#"{"status":"ok","status_code":200,"data":{"asns":[15169],"prefix":"::/64"}}"#,
            br#"{"status":"ok","status_code":200,"data":{"asns":[],"prefix":"8.8.8.0/24"}}"#,
        ] { assert!(parse_ripe(&envelope(malformed,"200"),observed).is_none()); }
        let v6 = "2606:4700:4700::1111".parse().unwrap();
        let body = br#"{"status":"ok","status_code":200,"data":{"asns":[13335],"prefix":"2606:4700:4700::/48"}}"#;
        assert_eq!(
            parse_ripe(&envelope(body, "200"), v6).unwrap().prefix,
            "2606:4700:4700::/48"
        );
        assert!(parse_ripe(&envelope(body, "200"), observed).is_none());
    }
    #[test]
    fn ripe_uses_only_validated_observed_ip() {
        let o = Observation {
            ip: "8.8.8.8".parse().unwrap(),
            total_ms: 100,
            tls_ms: 80,
        };
        let cmd = ripe_command(&Proxy::Socks, &o).unwrap();
        assert!(
            cmd.ends_with("'https://stat.ripe.net/data/network-info/data.json?resource=8.8.8.8'")
        );
        assert!(cmd.contains("--noproxy ''"));
        assert!(cmd.contains("--proxy socks5h://127.0.0.1:1080"));
        assert!(!cmd.contains("--location"));
        assert!(ripe_command(&Proxy::Offline, &o).is_none());
        let private = Observation {
            ip: "192.168.0.1".parse().unwrap(),
            ..o
        };
        assert!(ripe_command(&Proxy::Http, &private).is_none());
    }
    #[test]
    fn repeat_measures_only_response_success() {
        let first = Attempt::Success(Observation {
            ip: "8.8.8.8".parse().unwrap(),
            total_ms: 100,
            tls_ms: 80,
        });
        let second = Attempt::Success(Observation {
            ip: "1.1.1.1".parse().unwrap(),
            total_ms: 180,
            tls_ms: 120,
        });
        let unknown = Attempt::Unknown("not checked");
        let failed = Attempt::Failed("timeout");
        assert_eq!(
            stability_row(&first, &unknown, Some(&second))["value"],
            "2 из 2"
        );
        assert_eq!(
            stability_row(&first, &unknown, Some(&failed))["status"],
            "warn"
        );
        assert_eq!(
            stability_row(&first, &unknown, Some(&unknown))["status"],
            "unknown"
        );
        assert_eq!(stability_row(&unknown, &unknown, None)["status"], "unknown");
    }
    #[test]
    fn geo_validates_observed_family_and_country_fields() {
        let observed = "8.8.8.8".parse().unwrap();
        let body = r#"{"ip":"8.8.8.8","success":true,"country":"США","country_code":"US"}"#;
        let envelop = |body: &str, code: &str| format!("{body}\nLYRA_NET_GEO_V1 {code}\n");
        assert_eq!(
            parse_geo(envelop(body, "200").as_bytes(), observed),
            Some(GeoData {
                country: "США".into(),
                code: "US".into()
            })
        );
        for bad in [
            body.replace("8.8.8.8", "1.1.1.1"),
            body.replace("true", "false"),
            body.replace("US", "USA"),
            body.replace("США", "<script>"),
            body.replace("США", ""),
            body.replace("country_code", "other"),
        ] {
            assert!(parse_geo(envelop(&bad, "200").as_bytes(), observed).is_none());
        }
        assert!(parse_geo(envelop(body, "429").as_bytes(), observed).is_none());
        assert!(parse_geo(
            envelop(body, "200").as_bytes(),
            "2606:4700:4700::1111".parse().unwrap()
        )
        .is_none());
        let o = Observation {
            ip: observed,
            total_ms: 100,
            tls_ms: 80,
        };
        let cmd = geo_command(&Proxy::Socks, &o).unwrap();
        assert!(cmd.ends_with(
            "'https://ipwho.is/8.8.8.8?fields=ip,success,country,country_code&lang=ru'"
        ));
        assert!(cmd.contains("--noproxy ''"));
        assert!(geo_command(&Proxy::Offline, &o).is_none());
        let ok = Attempt::Success(o);
        let unknown = Attempt::Unknown("not checked");
        let g = parse_geo(envelop(body, "200").as_bytes(), observed).unwrap();
        assert_eq!(geo_row(&ok, &unknown, Some(&g), None)["status"], "pass");
        assert_eq!(geo_row(&ok, &unknown, None, None)["status"], "unknown");
    }
    #[test]
    fn dnsbl_requires_matching_resource_and_explicit_complete_results() {
        let observed = "8.8.8.8".parse().unwrap();
        let body = r#"{"status":"ok","status_code":200,"data":{"parameters":{"resource":"8.8.8.8"},"pending_results":false,"blocklists":{"sbl":{"name":"SBL","operator":"SPAMHAUS","url":"https://www.spamhaus.org"}},"data":{"sbl":{"status":"listed","query_time":"2027-01-02T08:30:00Z"}}}}"#;
        let envelop = |body: &str, code: &str| format!("{body}\nLYRA_NET_DNSBL_V1 {code}\n");
        let hit = parse_blocklists(envelop(body, "200").as_bytes(), observed).unwrap();
        assert_eq!(hit.hits.len(), 1);
        assert_eq!(hit.completed, 1);
        let ok = Attempt::Success(Observation {
            ip: observed,
            total_ms: 100,
            tls_ms: 80,
        });
        let unknown = Attempt::Unknown("not checked");
        assert_eq!(
            blocklist_row(&ok, &unknown, Some(&hit), None)["status"],
            "warn"
        );
        assert!(blocklist_row(&ok, &unknown, Some(&hit), None)["value"]
            .as_str()
            .unwrap()
            .contains("SPAMHAUS"));
        let negative = body.replace("\"listed\"", "\"notlisted\"");
        let r = parse_blocklists(envelop(&negative, "200").as_bytes(), observed).unwrap();
        assert_eq!(
            blocklist_row(&ok, &unknown, Some(&r), None)["status"],
            "pass"
        );
        for status in ["failed", "unsupported", "toomanyrequesttoday"] {
            let failed = body.replace("listed", status);
            let r = parse_blocklists(envelop(&failed, "200").as_bytes(), observed).unwrap();
            assert_eq!(
                blocklist_row(&ok, &unknown, Some(&r), None)["status"],
                "unknown"
            );
        }
        let pending = negative.replace("false", "true");
        let r = parse_blocklists(envelop(&pending, "200").as_bytes(), observed).unwrap();
        assert_eq!(
            blocklist_row(&ok, &unknown, Some(&r), None)["status"],
            "unknown"
        );
        for bad in [
            body.replace("8.8.8.8", "1.1.1.1"),
            body.replace("2027-01-02T08:30:00Z", "not-a-date"),
            body.replace("SPAMHAUS", "<script>"),
            body.replace("\"listed\"", "\"maybe\""),
            body.replace("\"ok\"", "\"error\""),
        ] {
            assert!(parse_blocklists(envelop(&bad, "200").as_bytes(), observed).is_none());
        }
        assert!(parse_blocklists(envelop(body, "429").as_bytes(), observed).is_none());
        let cmd = blocklist_command(&Proxy::Http, ok.observed().unwrap()).unwrap();
        assert!(
            cmd.ends_with("'https://stat.ripe.net/data/dns-blocklists/data.json?resource=8.8.8.8'")
        );
        assert!(cmd.contains("--noproxy ''"));
        assert!(!cmd.contains("--location"));
        assert!(blocklist_command(&Proxy::Offline, ok.observed().unwrap()).is_none());
    }
    #[test]
    fn report_composite_fields_are_character_bounded() {
        assert_eq!(bounded_text("é".repeat(500), 240).chars().count(), 240);
        assert!(bounded_text("é".repeat(500), 240).ends_with('…'));
        let r = row(
            "id",
            "external_ip",
            "label",
            "unknown",
            "A".repeat(500),
            "B".repeat(1000),
            "external",
        );
        assert_eq!(r["value"].as_str().unwrap().chars().count(), 240);
        assert_eq!(r["detail"].as_str().unwrap().chars().count(), 640);
    }
    #[test]
    fn ipv6_state_is_based_on_observations_not_inferred_support() {
        let v4 = Attempt::Success(Observation {
            ip: "8.8.8.8".parse().unwrap(),
            total_ms: 100,
            tls_ms: 80,
        });
        let v6 = Attempt::Success(Observation {
            ip: "2606:4700:4700::1111".parse().unwrap(),
            total_ms: 100,
            tls_ms: 80,
        });
        let none = Attempt::Failed("timeout");
        assert_eq!(ipv6_state(&v4, &v6), "observed");
        assert_eq!(ipv6_state(&none, &v6), "observed");
        assert_eq!(ipv6_state(&v4, &none), "not_observed");
        assert_eq!(ipv6_state(&none, &none), "not_checked");
    }
    #[test]
    fn all_rows_are_fixed_and_unknown_is_not_success() {
        let offline = proxy_rows(
            &Proxy::Offline,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        );
        assert_eq!(offline.len(), 10);
        assert!(offline
            .iter()
            .all(|r| r["status"] == "na" && r.as_object().unwrap().len() == 7));
        let out = proxy_rows(
            &Proxy::Http,
            Some(&Attempt::Unknown("SSH unavailable")),
            Some(&Attempt::Unknown("SSH unavailable")),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        );
        assert!(out.iter().all(|r| r["status"] == "unknown"));
        let observation = Observation {
            ip: "8.8.8.8".parse().unwrap(),
            total_ms: 2_100,
            tls_ms: 100,
        };
        let success = proxy_rows(
            &Proxy::Socks,
            Some(&Attempt::Success(observation)),
            Some(&Attempt::Failed("timeout")),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        );
        assert_eq!(success[0]["status"], "pass");
        assert_eq!(success[1]["status"], "warn");
        assert_eq!(success[3]["value"], "8.8.8.8");
        assert_eq!(success[4]["status"], "na");
        assert_eq!(
            route_row("id", "label", RouteEvidence::Present)["status"],
            "unknown"
        );
    }
}
