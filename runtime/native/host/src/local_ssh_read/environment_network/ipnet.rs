//! Explicit owner-requested, individual personal/non-commercial IP lookup.
//! Documentation: https://ipnet.coffee/en/api/docs
//! Terms: https://ipnet.coffee/en/api/terms . Only factual address and network
//! metadata and the bounded source-reported general score are displayed. No
//! scenarios, target market, provider-specific verdicts or scoring logic.
use super::{
    row, run, safe_list_time, validate_public, Attempt, CleanSsh, Family, Observation, Proxy,
};
use serde_json::{json, Value};
use std::{net::IpAddr, sync::atomic::AtomicBool, time::Duration};

const MAX_BODY: usize = 8192;
const CURL_SECONDS: u64 = 6;
fn command(proxy: &Proxy, observed: &Observation) -> Option<String> {
    let family = if observed.ip.is_ipv4() {
        Family::V4
    } else {
        Family::V6
    };
    if !validate_public(observed.ip, family) {
        return None;
    }
    let proxy = proxy.url()?;
    Some(format!("/usr/bin/env -i PATH=/usr/bin:/bin LC_ALL=C /usr/bin/curl -q --silent --fail --max-time {CURL_SECONDS} --connect-timeout 4 --noproxy '' --proxy {proxy} --proto '=https' --max-filesize {MAX_BODY} --write-out '\\nLYRA_IPNET_V1 %{{http_code}}\\n' 'https://ipnet.coffee/api/v1/ip/{}'", observed.ip))
}

#[derive(Debug, PartialEq, Eq)]
struct RegistryInfo {
    country: Option<String>,
    holder: Option<String>,
    net_name: Option<String>,
    operator_asn: Option<String>,
    operator_name: Option<String>,
    operator_country: Option<String>,
}
#[derive(Debug, PartialEq, Eq)]
struct Info {
    country: String,
    code: String,
    asn: String,
    isp: String,
    registry: Option<RegistryInfo>,
    checked_at: String,
    source_score: Option<u8>,
}
fn field_text(value: &Value, max: usize) -> Option<String> {
    let s = value.as_str()?;
    if s.trim() != s
        || s.is_empty()
        || s.chars().count() > max
        || s.len() > max * 4
        || !s.chars().any(char::is_alphanumeric)
        || !s.chars().all(|c| {
            c.is_alphanumeric()
                || matches!(
                    c,
                    ' ' | '-'
                        | '_'
                        | '\''
                        | '’'
                        | '"'
                        | '('
                        | ')'
                        | '.'
                        | ','
                        | '&'
                        | '/'
                        | '+'
                        | '‐'
                        | '–'
                )
        })
    {
        return None;
    }
    Some(s.to_owned())
}
fn field_code(value: &Value) -> Option<String> {
    let s = value.as_str()?;
    if s.len() == 2 && s.bytes().all(|b| b.is_ascii_uppercase()) {
        Some(s.to_owned())
    } else {
        None
    }
}
fn field_asn(value: &Value) -> Option<String> {
    let s = value.as_str()?.strip_prefix("AS")?;
    if s.is_empty() || s.len() > 10 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n = s.parse::<u32>().ok()?;
    if n == 0 {
        return None;
    }
    Some(format!("AS{n}"))
}
fn optional(
    value: &Value,
    parser: impl FnOnce(&Value) -> Option<String>,
) -> Option<Option<String>> {
    if value.is_null() {
        Some(None)
    } else {
        Some(Some(parser(value)?))
    }
}
fn parse_registry(value: &Value) -> Option<Option<RegistryInfo>> {
    if value.is_null() {
        return Some(None);
    }
    if !value.is_object() {
        return None;
    }
    let operator = &value["operator"];
    if !operator.is_null() && !operator.is_object() {
        return None;
    }
    Some(Some(RegistryInfo {
        country: optional(&value["country"], field_code)?,
        holder: optional(&value["holder"], |v| field_text(v, 80))?,
        net_name: optional(&value["net_name"], |v| field_text(v, 80))?,
        operator_asn: optional(&operator["asn"], field_asn)?,
        operator_name: optional(&operator["name"], |v| field_text(v, 80))?,
        operator_country: optional(&operator["country"], field_code)?,
    }))
}
fn parse(bytes: &[u8], observed: IpAddr) -> Option<Info> {
    if bytes.len() > MAX_BODY + 40 {
        return None;
    }
    let s = std::str::from_utf8(bytes).ok()?;
    let (body, http) = s.rsplit_once("\nLYRA_IPNET_V1 ")?;
    if body.len() > MAX_BODY || http.trim() != "200" {
        return None;
    }
    let v = crate::strict_json::parse(body.as_bytes()).ok()?;
    // Completeness and freshness are documented signals, not guessed from a
    // generic HTTP success. Do not silently substitute stale/degraded data.
    if v["ip"].as_str()?.parse::<IpAddr>().ok()? != observed
        || v["data_complete"].as_bool() != Some(true)
        || !v["missing"].as_array()?.is_empty()
        || !v.get("data_as_of")?.is_null()
        || !matches!(v.get("degraded"), None | Some(Value::Bool(false)))
        || v["sources"]
            .as_u64()
            .filter(|n| *n > 0 && *n <= 64)
            .is_none()
    {
        return None;
    }
    let time = v["checked_at"].as_str()?;
    if !safe_list_time(time) {
        return None;
    }
    Some(Info {
        country: field_text(&v["location"]["country"], 80)?,
        code: field_code(&v["location"]["country_code"])?,
        asn: field_asn(&v["network"]["asn"])?,
        isp: field_text(&v["network"]["isp"], 80)?,
        registry: parse_registry(&v["registry"])?,
        checked_at: time.to_owned(),
        source_score: v
            .get("score")
            .and_then(Value::as_u64)
            .filter(|n| *n <= 100)
            .map(|n| n as u8),
    })
}
fn lookup(
    pin: &CleanSsh,
    proxy: &Proxy,
    attempt: &Attempt,
    cancelled: &AtomicBool,
) -> Option<Info> {
    let observed = attempt.observed()?;
    let cmd = command(proxy, observed)?;
    let reply = run(pin, &cmd, Duration::from_secs(CURL_SECONDS + 4), cancelled)?;
    if !reply.status.success() {
        return None;
    }
    parse(&reply.stdout, observed.ip)
}
fn result(proxy: &Proxy, family: Family, attempt: &Attempt, info: Option<&Info>) -> Value {
    let (id, label) = match family {
        Family::V4 => ("ipnet_ipv4", "ipnet.coffee · IPv4"),
        Family::V6 => ("ipnet_ipv6", "ipnet.coffee · IPv6"),
    };
    if matches!(proxy, Proxy::Offline) {
        return row(
            id,
            "external_ip",
            label,
            "na",
            "Не проверялось",
            "VM без Интернета; внешний запрос не выполнялся.",
            "external",
        );
    }
    let Some(info) = info else {
        return row(
            id,
            "external_ip",
            label,
            "unknown",
            "Не определено",
            if attempt.observed().is_none() {
                "Публичный IP этого семейства не подтверждён; внешний запрос не выполнялся."
            } else {
                "Не получены полные актуальные сведения ipnet.coffee о подтверждённом IP. Причиной может быть недоступность, лимит, неполный или устаревший ответ. Запрос выполняется только через штатный прокси."
            },
            "external",
        );
    };
    let mut detail=format!("ipnet.coffee, данные на {}. Геолокация приблизительна; ASN и оператор отражают сведения источника о сети.",info.checked_at);
    if let Some(reg) = &info.registry {
        for (label, val) in [
            ("Страна регистрации", &reg.country),
            ("Владелец диапазона", &reg.holder),
            ("Имя диапазона", &reg.net_name),
            ("ASN оператора", &reg.operator_asn),
            ("Оператор", &reg.operator_name),
            ("Страна оператора", &reg.operator_country),
        ] {
            if let Some(val) = val {
                detail.push_str(&format!(" {label}: {val}."));
            }
        }
    }
    row(
        id,
        "external_ip",
        label,
        "pass",
        format!(
            "{} ({}) · {} · {}",
            info.country, info.code, info.asn, info.isp
        ),
        detail,
        "external",
    )
}

fn report(
    proxy: &Proxy,
    v4: &Attempt,
    v6: &Attempt,
    r4: Option<&Info>,
    r6: Option<&Info>,
) -> Value {
    let (score, family) = if let Some(score) = r4.and_then(|r| r.source_score) {
        (Some(score), Some("IPv4"))
    } else if let Some(score) = r6.and_then(|r| r.source_score) {
        (Some(score), Some("IPv6"))
    } else {
        (None, None)
    };
    let v6row = if v4.observed().is_some() && v6.observed().is_none() {
        row("ipnet_ipv6","external_ip","ipnet.coffee · IPv6","na","Не наблюдался","Публичный IPv4 подтверждён, публичный IPv6 не наблюдался; запрос в ipnet.coffee для IPv6 не выполнялся. Это не утверждение об отсутствии поддержки IPv6.","external")
    } else {
        result(proxy, Family::V6, v6, r6)
    };
    json!({"score":score,"family":family,"checks":[result(proxy,Family::V4,v4,r4),v6row]})
}

pub(super) fn unavailable(proxy: &Proxy) -> Value {
    let absent = Attempt::Unknown("не проверялось");
    report(proxy, &absent, &absent, None, None)
}

pub(super) fn collect_report(
    pin: &CleanSsh,
    proxy: &Proxy,
    v4: &Attempt,
    v6: &Attempt,
    cancelled: &AtomicBool,
) -> Value {
    let (r4, r6) = std::thread::scope(|scope| {
        let a = scope.spawn(|| lookup(pin, proxy, v4, cancelled));
        let b = scope.spawn(|| lookup(pin, proxy, v6, cancelled));
        (a.join().unwrap_or(None), b.join().unwrap_or(None))
    });
    report(proxy, v4, v6, r4.as_ref(), r6.as_ref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn observed() -> Observation {
        Observation {
            ip: "8.8.8.8".parse().unwrap(),
            total_ms: 100,
            tls_ms: 80,
        }
    }
    fn fixture() -> Value {
        json!({"ip":"8.8.8.8","location":{"country":"United States","country_code":"US"},"network":{"asn":"AS15169","isp":"Google LLC"},"registry":{"country":"US","holder":"Google LLC","net_name":"GOOGLE","operator":{"asn":"AS15169","name":"Google LLC","country":"US"}},"sources":2,"data_complete":true,"missing":[],"data_as_of":null,"checked_at":"2027-01-02T08:30:00.000Z","score":20,"scenarios":{"claude":{"verdict":"TEST-VENDOR-INJECTION"}},"blacklist":{"listed":9,"checked":10}})
    }
    fn envelope(v: &Value, http: &str) -> Vec<u8> {
        format!("{v}\nLYRA_IPNET_V1 {http}\n").into_bytes()
    }
    #[test]
    fn fixed_only_no_scenarios_or_direct_route() {
        let o = observed();
        let cmd = command(&Proxy::Socks, &o).unwrap();
        assert!(cmd.ends_with("'https://ipnet.coffee/api/v1/ip/8.8.8.8'"));
        assert!(cmd.contains("--noproxy ''"));
        assert!(cmd.contains("--proto '=https'"));
        assert!(!cmd.contains("scenario"));
        assert!(!cmd.contains("--location"));
        assert!(!cmd.contains("--insecure"));
        assert!(command(&Proxy::Offline, &o).is_none());
        assert!(command(
            &Proxy::Http,
            &Observation {
                ip: "192.168.1.1".parse().unwrap(),
                ..o
            }
        )
        .is_none());
    }
    #[test]
    fn strict_fresh_matching_metadata_only() {
        let o = observed();
        let f = fixture();
        let info = parse(&envelope(&f, "200"), o.ip).unwrap();
        let row = result(&Proxy::Http, Family::V4, &Attempt::Success(o), Some(&info));
        assert_eq!(row["status"], "pass");
        assert_eq!(row["value"], "United States (US) · AS15169 · Google LLC");
        let text = row.to_string();
        assert!(!text.contains("TEST-VENDOR-INJECTION"));
        assert!(!text.contains("blacklist"));
        assert!(!text.contains("20/100"));
        assert!(!text.contains("\"score\""));
        assert!(text.contains("Владелец диапазона"));
        for (key, bad) in [
            ("ip", json!("1.1.1.1")),
            ("data_complete", json!(false)),
            ("missing", json!(["source"])),
            ("data_as_of", json!("2026-01-01")),
            ("degraded", json!(true)),
            ("checked_at", json!("not-time")),
            ("sources", json!(0)),
        ] {
            let mut altered = f.clone();
            altered[key] = bad;
            assert!(
                parse(&envelope(&altered, "200"), "8.8.8.8".parse().unwrap()).is_none(),
                "{key}"
            );
        }
        assert!(parse(&envelope(&f, "429"), "8.8.8.8".parse().unwrap()).is_none());
        let mut f6 = f.clone();
        f6["ip"] = json!("2606:4700:4700::1111");
        assert!(parse(
            &envelope(&f6, "200"),
            "2606:4700:4700::1111".parse().unwrap()
        )
        .is_some());
        assert!(parse(&envelope(&f6, "200"), "8.8.8.8".parse().unwrap()).is_none());
    }
    #[test]
    fn optional_vendor_score_is_bounded_and_not_a_report_field() {
        let o = observed();
        for (raw, expected) in [
            (json!(0), Some(0)),
            (json!(100), Some(100)),
            (json!(-1), None),
            (json!(101), None),
            (json!("99"), None),
            (json!(1.5), None),
            (Value::Null, None),
        ] {
            let mut f = fixture();
            f["score"] = raw;
            let parsed = parse(&envelope(&f, "200"), o.ip).unwrap();
            assert_eq!(parsed.source_score, expected);
        }
        let mut f = fixture();
        f.as_object_mut().unwrap().remove("score");
        assert!(parse(&envelope(&f, "200"), o.ip)
            .unwrap()
            .source_score
            .is_none());
    }
    #[test]
    fn report_score_preference_and_neutral_ipv6() {
        let v4 = Attempt::Success(observed());
        let v6 = Attempt::Success(Observation {
            ip: "2606:4700:4700::1111".parse().unwrap(),
            total_ms: 100,
            tls_ms: 80,
        });
        let none = Attempt::Failed("timeout");
        let f = fixture();
        let r4 = parse(&envelope(&f, "200"), v4.observed().unwrap().ip).unwrap();
        let mut f6 = f.clone();
        f6["ip"] = json!("2606:4700:4700::1111");
        f6["score"] = json!(90);
        let r6 = parse(&envelope(&f6, "200"), v6.observed().unwrap().ip).unwrap();
        let both = report(&Proxy::Http, &v4, &v6, Some(&r4), Some(&r6));
        assert_eq!(both["score"], 20);
        assert_eq!(both["family"], "IPv4");
        let fallback = report(&Proxy::Http, &v4, &v6, None, Some(&r6));
        assert_eq!(fallback["score"], 90);
        assert_eq!(fallback["family"], "IPv6");
        let only4 = report(&Proxy::Http, &v4, &none, Some(&r4), None);
        assert_eq!(only4["checks"][1]["status"], "na");
        assert_eq!(only4["checks"][1]["value"], "Не наблюдался");
        let bothfail = report(&Proxy::Http, &none, &none, None, None);
        assert!(bothfail["score"].is_null());
        assert!(bothfail["family"].is_null());
        assert_eq!(bothfail["checks"][1]["status"], "unknown");
        let offline = unavailable(&Proxy::Offline);
        assert!(offline["score"].is_null());
        assert_eq!(offline["checks"][1]["status"], "na");
    }
    #[test]
    fn unavailable_and_malformed_fields_are_unknown() {
        let attempt = Attempt::Unknown("not checked");
        assert_eq!(
            result(&Proxy::Offline, Family::V4, &attempt, None)["status"],
            "na"
        );
        assert_eq!(
            result(&Proxy::Http, Family::V4, &attempt, None)["status"],
            "unknown"
        );
        let f = fixture();
        for bad in ["AS0", "AS4294967296", "15169", "AS15169;bad"] {
            let mut v = f.clone();
            v["network"]["asn"] = json!(bad);
            assert!(parse(&envelope(&v, "200"), "8.8.8.8".parse().unwrap()).is_none());
        }
        let mut f = f;
        f["network"]["isp"] = json!("<script>");
        assert!(parse(&envelope(&f, "200"), "8.8.8.8".parse().unwrap()).is_none());
    }
}
