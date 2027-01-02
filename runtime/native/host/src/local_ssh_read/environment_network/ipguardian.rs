//! Bounded public threat-list evidence. No proxy classification, general
//! reputation score, account prediction or direct network fallback.
use super::*;

const SECONDS: u64 = 6;
const MAX_BODY: usize = 16 * 1024;
const SOURCE_LIMIT: usize = 10;
const MARKER: &str = "\nLYRA_NET_IPGUARDIAN_V1 ";

fn command(proxy: &Proxy, observed: &Observation) -> Option<String> {
    if !validate_public(observed.ip, Family::V4) {
        return None;
    }
    let body = shell_quote(&json!(observed.ip.to_string()).to_string());
    Some(format!(
        "/usr/bin/env -i PATH=/usr/bin:/bin LC_ALL=C /usr/bin/curl -q --silent --fail --max-time {SECONDS} --connect-timeout 4 --noproxy '' --proxy {} --proto '=https' --max-filesize {MAX_BODY} --request POST --header 'Content-Type: application/json' --data-binary {body} --write-out '\\nLYRA_NET_IPGUARDIAN_V1 %{{http_code}}\\n' 'https://ipguardian.net/api/check'",
        proxy.url()?
    ))
}

#[derive(Debug, PartialEq, Eq)]
struct Threat {
    category: &'static str,
    filename: String,
    maintainer: String,
    prefix: Option<String>,
}
#[derive(Debug, PartialEq, Eq)]
struct Evidence {
    capped: bool,
    threats: Vec<Threat>,
}

// The response is untrusted. Constrain display fields, don't reflect free-form
// descriptions/URLs, and never emit unrelated categories or network metadata.
fn safe_label(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 96
        && s.trim() == s
        && s.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b' ' | b'-' | b'_' | b'.' | b'/' | b'(' | b')' | b'&' | b'+' | b'\''
                )
        })
}
fn timestamp(s: &str) -> bool {
    (20..=40).contains(&s.len())
        && s.ends_with('Z')
        && s.as_bytes().get(4) == Some(&b'-')
        && s.as_bytes().get(7) == Some(&b'-')
        && s.as_bytes().get(10) == Some(&b'T')
        && s.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'-' | b':' | b'.' | b'T' | b'Z'))
}
fn parse(bytes: &[u8], observed: IpAddr) -> Option<Evidence> {
    if bytes.len() > MAX_BODY + 40 || !validate_public(observed, Family::V4) {
        return None;
    }
    let (body, http) = std::str::from_utf8(bytes).ok()?.rsplit_once(MARKER)?;
    if body.len() > MAX_BODY || http.trim() != "200" {
        return None;
    }
    let response = crate::strict_json::parse(body.as_bytes()).ok()?;
    if response["success"] != true
        || response["count"] != 1
        || !timestamp(response["timestamp"].as_str()?)
    {
        return None;
    }
    let result = response["results"].as_object()?;
    if result.get("ip")?.as_str()?.parse::<IpAddr>().ok()? != observed {
        return None;
    }
    let found = result.get("found")?.as_bool()?;
    let records = result.get("sources")?.as_array()?;
    if records.len() > SOURCE_LIMIT || found == records.is_empty() {
        return None;
    }
    let mut threats = Vec::new();
    for r in records {
        let prefix = match r["type"].as_str()? {
            "direct" if r["subnet"].is_null() => None,
            "subnet" => Some(matching_prefix(r["subnet"].as_str()?, observed)?),
            _ => return None,
        };
        let name = r["filename"].as_str()?;
        let maintainer = r["maintainer"].as_str()?;
        if !safe_label(name) || !safe_label(maintainer) {
            return None;
        }
        let category = match r["category"].as_str()? {
            "abuse" => "Сообщения о злоупотреблениях",
            "attacks" => "Сетевые атаки",
            "spam" => "Спам",
            "malware" => "Вредоносное ПО",
            "anonymizers" | "reputation" | "organizations" | "unroutable" => continue,
            _ => return None,
        };
        let hit = Threat {
            category,
            filename: name.into(),
            maintainer: maintainer.into(),
            prefix,
        };
        if !threats.contains(&hit) {
            threats.push(hit);
        }
    }
    Some(Evidence {
        capped: records.len() == SOURCE_LIMIT,
        threats,
    })
}

fn rows(v4: &Attempt, v6: &Attempt, evidence: Option<Evidence>) -> Vec<Value> {
    let mut out = Vec::new();
    let (status, value, detail) = match &evidence {
        Some(e) if e.capped => ("unknown", format!("Частичный ответ · совпадений: {}", e.threats.len()), "IPGuardian возвращает не более 10 записей. Достигнут лимит ответа; полный состав совпадений не подтверждён. Показаны только возвращённые записи об угрозах."),
        Some(e) if !e.threats.is_empty() => ("warn", format!("Совпадений: {}", e.threats.len()), "IPGuardian: совпадения с публичными списками по злоупотреблениям, атакам, спаму или вредоносному ПО. Запись в списке не доказывает текущую вредоносную активность адреса."),
        Some(_) => ("pass", "Нет совпадений в ответе".into(), "В возвращённых записях IPGuardian не найдено совпадений по указанным категориям угроз. Это не доказательство безопасности адреса; охват и актуальность исходных списков ограничены."),
        None if v4.observed().is_none() => ("unknown", "IPv4 не наблюдался".into(), "Проверка IPGuardian не выполнялась без подтверждённого внешнего IPv4."),
        None => ("unknown", "Нет подтверждённого ответа".into(), "IPGuardian не дал проверяемого результата (сервис, сеть, формат ответа или отмена). Это не означает отсутствия совпадений."),
    };
    out.push(row(
        "external_ipguardian_ipv4",
        "external_ip",
        "IPGuardian · угрозы IPv4",
        status,
        value,
        detail,
        "external",
    ));
    if let Some(e) = evidence {
        for (index, hit) in e.threats.into_iter().enumerate() {
            let matched = match hit.prefix {
                Some(prefix) => format!("Совпадение с диапазоном {prefix}"),
                None => "Точное совпадение адреса".into(),
            };
            out.push(row(&format!("external_ipguardian_threat_{}", index + 1), "external_ip", hit.category, "warn", hit.filename, format!("Источник: IPGuardian. Публикует: {}. {matched}. Это запись публичного списка, а не самостоятельное подтверждение угрозы.", hit.maintainer), "external"));
        }
    }
    out.push(row("external_ipguardian_ipv6", "external_ip", "IPGuardian · угрозы IPv6", "na", if v6.observed().is_some() { "Источники не поддерживают IPv6" } else { "IPv6 не проверяется" }, "Исходные списки сервиса в настоящее время охватывают IPv4. Запрос IPv6 не отправляется; отсутствие результата не означает отсутствия угроз.", "external"));
    out
}

pub(super) fn collect(
    pin: &CleanSsh,
    proxy: &Proxy,
    v4: &Attempt,
    v6: &Attempt,
    cancelled: &AtomicBool,
) -> Vec<Value> {
    let evidence = (|| {
        if cancelled.load(Ordering::Acquire) {
            return None;
        }
        let observed = v4.observed()?;
        let cmd = command(proxy, observed)?;
        let result = run(pin, &cmd, Duration::from_secs(SECONDS + 4), cancelled)?;
        if !result.status.success() {
            return None;
        }
        parse(&result.stdout, observed.ip)
    })();
    rows(v4, v6, evidence)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn observed() -> Observation {
        Observation {
            ip: "8.8.8.8".parse().unwrap(),
            total_ms: 10,
            tls_ms: 5,
        }
    }
    fn body(sources: Vec<Value>, found: bool) -> Value {
        json!({"success":true,"timestamp":"2026-08-31T14:00:33.585Z","count":1,"results":{"ip":"8.8.8.8","found":found,"sources":sources}})
    }
    fn wire(v: &Value) -> Vec<u8> {
        format!("{v}{MARKER}200\n").into_bytes()
    }
    fn record(category: &str) -> Value {
        json!({"type":"direct","filename":"example.txt","category":category,"maintainer":"Example Project"})
    }
    #[test]
    fn fixed_proxy_only_and_public_v4() {
        let o = observed();
        let cmd = command(&Proxy::Socks, &o).unwrap();
        assert!(cmd.contains("--noproxy '' --proxy socks5h://127.0.0.1:1080"));
        assert!(cmd.contains("--data-binary '\"8.8.8.8\"'"));
        assert!(cmd.contains("--request POST --header 'Content-Type: application/json'"));
        assert!(cmd.ends_with("'https://ipguardian.net/api/check'"));
        assert!(!cmd.contains("--retry") && !cmd.contains("--location"));
        for proxy in [Proxy::Offline, Proxy::Invalid] {
            assert!(command(&proxy, &o).is_none());
        }
        for addr in ["192.168.1.1", "2001:4860:4860::8888"] {
            assert!(command(
                &Proxy::Http,
                &Observation {
                    ip: addr.parse().unwrap(),
                    ..observed()
                }
            )
            .is_none());
        }
    }
    #[test]
    fn only_threat_records_and_narrow_negative() {
        let o = observed().ip;
        let mut subnet = record("malware");
        subnet["type"] = json!("subnet");
        subnet["subnet"] = json!("8.8.8.0/24");
        let e = parse(
            &wire(&body(
                vec![
                    record("anonymizers"),
                    record("reputation"),
                    record("abuse"),
                    subnet,
                ],
                true,
            )),
            o,
        )
        .unwrap();
        assert_eq!(e.threats.len(), 2);
        let v4 = Attempt::Success(observed());
        let v6 = Attempt::Unknown("not checked");
        let result = rows(&v4, &v6, Some(e));
        assert_eq!(result[0]["status"], "warn");
        assert_eq!(result[1]["value"], "example.txt");
        assert_eq!(result.last().unwrap()["status"], "na");
        assert!(!serde_json::to_string(&result)
            .unwrap()
            .contains("anonymizers"));
        let clean = parse(&wire(&body(vec![], false)), o).unwrap();
        let result = rows(&v4, &v6, Some(clean));
        assert_eq!(result[0]["status"], "pass");
        assert_eq!(result[0]["value"], "Нет совпадений в ответе");
        let capped = parse(&wire(&body(vec![record("reputation"); 10], true)), o).unwrap();
        assert!(capped.capped);
        assert_eq!(rows(&v4, &v6, Some(capped))[0]["status"], "unknown");
        assert_eq!(rows(&v4, &v6, None)[0]["status"], "unknown");
    }
    #[test]
    fn rejects_inconsistent_and_unsafe_replies() {
        let ip = observed().ip;
        for value in [
            body(vec![], true),
            body(vec![record("abuse")], false),
            body(vec![record("spam"); 11], true),
            body(vec![record("unrecognized")], true),
        ] {
            assert!(parse(&wire(&value), ip).is_none());
        }
        let mut v = body(vec![record("abuse")], true);
        v["results"]["ip"] = json!("1.1.1.1");
        assert!(parse(&wire(&v), ip).is_none());
        v["results"]["ip"] = json!("8.8.8.8");
        v["results"]["sources"][0]["maintainer"] = json!("unsafe\ntext");
        assert!(parse(&wire(&v), ip).is_none());
        v["results"]["sources"][0] = json!({"type":"subnet","subnet":"1.0.0.0/8","filename":"x","maintainer":"x","category":"abuse"});
        assert!(parse(&wire(&v), ip).is_none());
        assert!(parse(
            &wire(&body(vec![], false)),
            "2001:4860:4860::8888".parse().unwrap()
        )
        .is_none());
        assert!(parse(&vec![b'x'; MAX_BODY + 41], ip).is_none());
        let bad = format!("{}{}429\n", body(vec![], false), MARKER);
        assert!(parse(bad.as_bytes(), ip).is_none());
    }
}
