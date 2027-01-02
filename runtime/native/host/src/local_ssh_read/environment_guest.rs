//! Objective local guest observations. One fixed, bounded read over the
//! already pinned loopback SSH path; no downloads, sudo, credentials, provider
//! queries, network scans or guest state changes. Never forward raw stdout.
use super::{CleanSsh, ReadRunner};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

// Read os-release and locale configuration as text (never source them). Only
// fixed standard paths/commands are used. Missing individual tools are rows,
// rather than a failure of the complete probe. UTC is sampled before the
// slower local checks, and bracketed by host times to bound the clock offset.
const PROBE: &str = r#"set -u
export PATH=/usr/bin:/bin LC_ALL=C
printf 'RELYRA_ENVIRONMENT_GUEST_V1\n'
emit() { printf '%s\t%s\n' "$1" "$2"; }
field() {
  /usr/bin/awk -v k="$1" 'index($0,k "=")==1 {v=substr($0,length(k)+2); sub(/^\"/,"",v); sub(/\"$/,"",v); print v; exit}' "$2" 2>/dev/null || :
}
locale_exists() {
  if test -z "$1"; then printf unknown; return; fi
  list=$(/usr/bin/locale -a 2>/dev/null) || { printf unknown; return; }
  normalized=$(printf '%s' "$1" | /usr/bin/tr '[:upper:]' '[:lower:]' | /usr/bin/tr -d '-');
  if printf '%s\n' "$list" | /usr/bin/tr '[:upper:]' '[:lower:]' | /usr/bin/tr -d '-' | /usr/bin/grep -Fqx -- "$normalized"; then printf yes; else printf no; fi
}
emit utc "$(/usr/bin/date +%s 2>/dev/null || :)"
emit os "$(field ID /etc/os-release)"
emit os_version "$(field VERSION_ID /etc/os-release)"
emit kernel "$(/usr/bin/uname -r 2>/dev/null || :)"
emit arch "$(/usr/bin/uname -m 2>/dev/null || :)"
zone=''; zone_source='unknown'
if test -x /usr/bin/timedatectl && test -x /usr/bin/timeout; then
  zone=$(/usr/bin/timeout 2 /usr/bin/timedatectl show -p Timezone --value 2>/dev/null) || zone=''
  if test -n "$zone"; then zone_source=timedatectl; fi
fi
if test -z "$zone"; then
  target=$(/usr/bin/readlink -f /etc/localtime 2>/dev/null) || target=''
  case "$target" in /usr/share/zoneinfo/*) zone=${target#/usr/share/zoneinfo/}; zone_source=localtime;; esac
fi
emit timezone "$zone"
emit timezone_source "$zone_source"
emit utc_offset "$(/usr/bin/date +%z 2>/dev/null || :)"
lang=$(field LANG /etc/default/locale)
messages=$(field LC_MESSAGES /etc/default/locale)
if test -z "$lang"; then lang=$(field LANG /etc/locale.conf); messages=$(field LC_MESSAGES /etc/locale.conf); fi
if test -z "$messages"; then messages=$lang; fi
emit lang "$lang"
emit messages "$messages"
emit lang_available "$(locale_exists "$lang")"
emit messages_available "$(locale_exists "$messages")"
ca=missing
if test -f /etc/ssl/certs/ca-certificates.crt && test -r /etc/ssl/certs/ca-certificates.crt && test -s /etc/ssl/certs/ca-certificates.crt; then
  ca=present
  if test -x /usr/bin/openssl && test -x /usr/bin/timeout; then
    if /usr/bin/timeout 2 /usr/bin/openssl crl2pkcs7 -nocrl -certfile /etc/ssl/certs/ca-certificates.crt -out /dev/null 2>/dev/null; then ca=parsed; else ca=unconfirmed; fi
  fi
fi
emit ca "$ca"
emit memory_kib "$(/usr/bin/awk '$1=="MemAvailable:" && $2 ~ /^[0-9]+$/ {print $2; exit}' /proc/meminfo 2>/dev/null || :)"
emit memory_total_kib "$(/usr/bin/awk '$1=="MemTotal:" && $2 ~ /^[0-9]+$/ {print $2; exit}' /proc/meminfo 2>/dev/null || :)"
emit root_free_kib "$(/usr/bin/df -Pk / 2>/dev/null | /usr/bin/awk 'END {if (NF==6 && $4 ~ /^[0-9]+$/) print $4}')"
printf 'RELYRA_ENVIRONMENT_GUEST_END\n'
"#;

const FIELDS: &[&str] = &[
    "utc",
    "os",
    "os_version",
    "kernel",
    "arch",
    "timezone",
    "timezone_source",
    "utc_offset",
    "lang",
    "messages",
    "lang_available",
    "messages_available",
    "ca",
    "memory_kib",
    "memory_total_kib",
    "root_free_kib",
];

#[derive(Default)]
struct Probe<'a> {
    values: BTreeMap<&'a str, &'a str>,
}

impl<'a> Probe<'a> {
    fn parse(raw: &'a [u8]) -> Option<Self> {
        // Reject malformed frames, duplicate keys and arbitrary additional
        // output. Individual empty values represent an unavailable observation.
        if raw.len() > 8192 {
            return None;
        }
        let raw = std::str::from_utf8(raw).ok()?;
        let mut lines = raw.lines();
        if lines.next()? != "RELYRA_ENVIRONMENT_GUEST_V1" {
            return None;
        }
        let mut values = BTreeMap::new();
        let mut ended = false;
        for line in lines {
            if ended {
                return None;
            }
            if line == "RELYRA_ENVIRONMENT_GUEST_END" {
                ended = true;
                continue;
            }
            let (key, value) = line.split_once('\t')?;
            if !FIELDS.contains(&key)
                || value.len() > 96
                || !value.is_ascii()
                || value.bytes().any(|c| c < b' ' || c == 127)
                || values.insert(key, value).is_some()
            {
                return None;
            }
        }
        (ended && values.len() == FIELDS.len()).then_some(Self { values })
    }
    fn get(&self, key: &str) -> Option<&'a str> {
        self.values.get(key).copied().filter(|v| !v.is_empty())
    }
    fn num(&self, key: &str) -> Option<u64> {
        let v = self.get(key)?;
        (v.len() <= 16 && v.bytes().all(|c| c.is_ascii_digit()))
            .then(|| v.parse().ok())
            .flatten()
    }
    fn token(&self, key: &str) -> Option<&'a str> {
        self.get(key).filter(|v| token(v))
    }
    fn version(&self, key: &str) -> Option<&'a str> {
        self.get(key).filter(|v| version(v))
    }
    fn locale(&self, key: &str) -> Option<&'a str> {
        self.get(key).filter(|v| locale(v))
    }
    fn zone(&self) -> Option<&'a str> {
        self.get("timezone").filter(|v| timezone(v))
    }
}

fn token(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 64
        && v.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._+-".contains(&c))
}
fn version(v: &str) -> bool {
    v.len() <= 64
        && v.starts_with(|c: char| c.is_ascii_digit())
        && v.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._+~:-".contains(&c))
}
fn locale(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 64
        && v.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._@+-".contains(&c))
}
fn timezone(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 64
        && !v.starts_with('/')
        && !v.ends_with('/')
        && !v.split('/').any(|p| p.is_empty() || p == "." || p == "..")
        && v.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_+-/".contains(&c))
}
fn offset(v: &str) -> bool {
    let b = v.as_bytes();
    b.len() == 5
        && matches!(b[0], b'+' | b'-')
        && b[1..].iter().all(u8::is_ascii_digit)
        && (b[1] - b'0') * 10 + b[2] - b'0' <= 23
        && (b[3] - b'0') * 10 + b[4] - b'0' <= 59
}

fn row(id: &str, category: &str, label: &str, status: &str, value: &str, detail: &str) -> Value {
    json!({"id":id,"category":category,"label":label,"status":status,"value":value,"detail":detail,"source":"guest"})
}
fn env(id: &str, label: &str, status: &str, value: &str, detail: &str) -> Value {
    row(id, "environment", label, status, value, detail)
}
const UNOBSERVED: &str = "Не удалось получить подтверждённое значение из VM.";

fn epoch() -> Option<i64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_secs()
        .try_into()
        .ok()
}
struct ClockWindow {
    before: i64,
    after: i64,
    elapsed: Duration,
}
fn clock_row(guest: Option<u64>, window: Option<ClockWindow>) -> Value {
    let unknown = || {
        env(
            "guest-clock",
            "Системное время",
            "unknown",
            "Не проверено",
            UNOBSERVED,
        )
    };
    let (Some(guest), Some(w)) = (guest.and_then(|v| i64::try_from(v).ok()), window) else {
        return unknown();
    };
    if !(946_684_800..=7_258_118_400).contains(&guest)
        || w.before > w.after
        || w.before < 946_684_800
        || w.after > 7_258_118_400
        || ((w.after - w.before) as f64 - w.elapsed.as_secs_f64()).abs() > 2.0
    {
        return unknown();
    }
    // date +%s has one second resolution. The host timestamps include the
    // complete SSH request; the actual observation lies inside this bracket.
    let min = guest - w.after - 1;
    let max = guest - w.before + 1;
    let lower = if min <= 0 && max >= 0 {
        0
    } else {
        min.abs().min(max.abs())
    };
    let upper = min.abs().max(max.abs());
    let status = if upper <= 5 {
        "pass"
    } else if lower > 120 {
        "fail"
    } else if lower > 5 {
        "warn"
    } else {
        "unknown"
    };
    let approx = (min + max) / 2;
    let value = format!("≈ {approx:+} с");
    let detail = format!(
        "Разница UTC между VM и хостом; возможный диапазон {min:+}…{max:+} с. Часы не изменялись."
    );
    env("guest-clock", "Системное время", status, &value, &detail)
}
fn gb(kib: u64) -> String {
    format!("{:.1} ГБ", kib as f64 / 1024.0 / 1024.0).replace('.', ",")
}

fn rows(p: &Probe<'_>, window: Option<ClockWindow>) -> Vec<Value> {
    let os = match (p.token("os"), p.version("os_version")) {
        (Some(id), Some(ver)) => env("guest-os", "Операционная система", if id == "ubuntu" && ver == "24.04" { "pass" } else { "warn" },
            &format!("{} {}", if id == "ubuntu" { "Ubuntu" } else { id }, ver), "Проверены поля ID и VERSION_ID из /etc/os-release; окружение relyra рассчитано на Ubuntu 24.04."),
        _ => env("guest-os", "Операционная система", "unknown", "Не проверено", UNOBSERVED),
    };
    let arch = match (p.token("arch"), p.version("kernel")) {
        (Some(v), Some(k)) => env(
            "guest-arch",
            "Архитектура и ядро",
            if matches!(v, "aarch64" | "x86_64") {
                "pass"
            } else {
                "warn"
            },
            &format!("{v} · Linux {k}"),
            "Архитектура и релиз Linux получены командой uname внутри гостевой системы.",
        ),
        (Some(v), None) => env(
            "guest-arch",
            "Архитектура и ядро",
            "unknown",
            v,
            "Архитектура получена, но релиз ядра проверить не удалось.",
        ),
        _ => env(
            "guest-arch",
            "Архитектура и ядро",
            "unknown",
            "Не проверено",
            UNOBSERVED,
        ),
    };
    let timezone = match p.zone() {
        Some(v) if matches!(p.get("timezone_source"), Some("timedatectl" | "localtime")) => env(
            "guest-timezone",
            "Часовой пояс",
            "pass",
            &format!(
                "{}{}",
                v,
                p.get("utc_offset")
                    .filter(|x| offset(x))
                    .map(|x| format!(" · UTC{x}"))
                    .unwrap_or_default()
            ),
            "Фактическая настройка IANA внутри VM; географические выводы не делаются.",
        ),
        _ => env(
            "guest-timezone",
            "Часовой пояс",
            "unknown",
            "Не проверено",
            UNOBSERVED,
        ),
    };
    let loc = match (p.locale("lang"), p.locale("messages")) {
        (Some(lang), Some(messages)) => {
            let status = match (p.get("lang_available"), p.get("messages_available")) {
                (Some("yes"), Some("yes")) => "pass",
                (Some("no"), _) | (_, Some("no")) => "warn",
                _ => "unknown",
            };
            let detail = if status == "warn" {
                "Системная локаль указана, но одна из локалей отсутствует в списке locale -a."
            } else {
                "Системные LANG и LC_MESSAGES из локальной конфигурации и поддержка locale -a; параметры не изменялись."
            };
            env(
                "guest-locale",
                "Язык интерфейса и локаль",
                status,
                &format!(
                    "{}{}",
                    lang,
                    if messages == lang {
                        String::new()
                    } else {
                        format!(" · сообщения {messages}")
                    }
                ),
                detail,
            )
        }
        _ => env(
            "guest-locale",
            "Язык интерфейса и локаль",
            "unknown",
            "Не проверено",
            UNOBSERVED,
        ),
    };
    let ca = match p.get("ca") {
        Some("parsed") => env("guest-ca", "Корневые сертификаты", "pass", "Набор CA доступен", "Локальный набор читается и успешно разобран OpenSSL; доверие к конкретному HTTPS-соединению проверяется отдельно."),
        Some("present") => env("guest-ca", "Корневые сертификаты", "warn", "Набор CA читается", "Файл существует и не пуст, но отдельная проверка разбора недоступна."),
        Some("unconfirmed") => env("guest-ca", "Корневые сертификаты", "warn", "Разбор не подтверждён", "Не удалось подтвердить разбор локального набора CA (ошибка или таймаут)."),
        Some("missing") => env("guest-ca", "Корневые сертификаты", "fail", "Набор CA недоступен", "Обычный системный набор ca-certificates.crt отсутствует, пуст или не читается."),
        _ => env("guest-ca", "Корневые сертификаты", "unknown", "Не проверено", UNOBSERVED),
    };
    let memory = match (p.num("memory_kib"), p.num("memory_total_kib")) {
        (Some(a), Some(t)) if t > 0 && a <= t && t <= 1u64 << 42 => env("guest-memory", "Доступная память", if a < 256*1024 { "fail" } else if a < 1024*1024 { "warn" } else { "pass" }, &format!("{} / {}", gb(a), gb(t)), "MemAvailable / MemTotal из /proc/meminfo; ниже 1 ГБ запас мал, ниже 256 МБ критически мал."),
        _ => env("guest-memory", "Доступная память", "unknown", "Не проверено", UNOBSERVED),
    };
    let disk = match p.num("root_free_kib") {
        Some(f) if f <= 1u64 << 42 => env("guest-root-free", "Свободное место в VM", if f < 512*1024 { "fail" } else if f < 3*1024*1024 { "warn" } else { "pass" }, &gb(f), "Свободное место корневой файловой системы VM по df, не размер файла диска на хосте; рекомендовано не менее 3 ГБ."),
        _ => env("guest-root-free", "Свободное место в VM", "unknown", "Не проверено", UNOBSERVED),
    };
    vec![
        os,
        arch,
        clock_row(p.num("utc"), window),
        timezone,
        loc,
        ca,
        memory,
        disk,
    ]
}

/// Only a real confirmed guest response becomes evidence. Identity changes,
/// authentication failures, timeout, malformed data all yield unknown rows.
pub(super) fn collect(pin: &CleanSsh) -> Vec<Value> {
    let unknown = || rows(&Probe::default(), None);
    if pin.check().is_err() {
        return unknown();
    }
    let Ok(mut command) = pin.identity.fixed_command(PROBE) else {
        return unknown();
    };
    let before = epoch();
    let start = Instant::now();
    let mut runner = ReadRunner::default();
    let reply = runner.run(&mut command, Duration::from_secs(12));
    let after = epoch();
    let elapsed = start.elapsed();
    // Match the existing owner discipline: uncertain child reaping fences the
    // runtime, not a best-effort attempt to continue with a possibly live SSH.
    if !runner.ready_to_shutdown() {
        std::process::exit(1);
    }
    if pin.check().is_err() {
        return unknown();
    }
    let Ok(reply) = reply else {
        return unknown();
    };
    if !reply.status.success() || reply.host_pin_rejected {
        return unknown();
    }
    let Some(probe) = Probe::parse(&reply.stdout) else {
        return unknown();
    };
    let window = before.zip(after).map(|(before, after)| ClockWindow {
        before,
        after,
        elapsed,
    });
    rows(&probe, window)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proof() -> String {
        let mut wire = String::from("RELYRA_ENVIRONMENT_GUEST_V1\n");
        for key in FIELDS {
            let val = match *key {
                "utc" => "1700000000",
                "os" => "ubuntu",
                "os_version" => "24.04",
                "kernel" => "6.8.0-31-generic",
                "arch" => "aarch64",
                "timezone" => "Europe/Berlin",
                "timezone_source" => "timedatectl",
                "utc_offset" => "+0100",
                "lang" | "messages" => "de_DE.UTF-8",
                "lang_available" | "messages_available" => "yes",
                "ca" => "parsed",
                "memory_kib" => "2097152",
                "memory_total_kib" => "4194304",
                "root_free_kib" => "8388608",
                _ => "",
            };
            wire.push_str(&format!("{key}\t{val}\n"));
        }
        wire.push_str("RELYRA_ENVIRONMENT_GUEST_END\n");
        wire
    }
    #[test]
    fn parses_only_complete_bounded_frame_and_factual_rows() {
        let wire = proof();
        let p = Probe::parse(wire.as_bytes()).unwrap();
        let rows = rows(
            &p,
            Some(ClockWindow {
                before: 1700000000,
                after: 1700000001,
                elapsed: Duration::from_secs(1),
            }),
        );
        assert_eq!(rows.len(), 8);
        assert!(rows.iter().all(|r| r["category"] == "environment"));
        assert!(rows
            .iter()
            .all(|r| r.as_object().unwrap().len() == 7 && r["status"] == "pass"));
        assert_eq!(rows[0]["value"], "Ubuntu 24.04");
        assert!(rows.iter().all(|r| {
            let value = r["value"].as_str().unwrap();
            let detail = r["detail"].as_str().unwrap();
            value.chars().count() <= 240
                && detail.chars().count() <= 640
                && !value.chars().any(char::is_control)
                && !detail.chars().any(char::is_control)
        }));
        assert!(rows[4]["value"].as_str().unwrap().contains("de_DE"));
        assert!(Probe::parse(
            wire.replace("utc\t1700000000\n", "utc\t1700000000\nutc\t1\n")
                .as_bytes()
        )
        .is_none());
        assert!(Probe::parse(
            wire.replace("arch\taarch64\n", "hostname\tprivate\n")
                .as_bytes()
        )
        .is_none());
        assert!(Probe::parse(
            wire.replace("RELYRA_ENVIRONMENT_GUEST_END\n", "")
                .as_bytes()
        )
        .is_none());
        assert!(Probe::parse(format!("{wire}unexpected").as_bytes()).is_none());
        assert!(Probe::parse(&vec![b'x'; 8193]).is_none());
    }
    #[test]
    fn unknown_and_unavailable_never_score_as_pass() {
        let result = rows(&Probe::default(), None);
        assert!(result.iter().all(|r| r["status"] == "unknown"));
        let wire = proof()
            .replace("kernel\t6.8.0-31-generic", "kernel\t")
            .replace("ca\tparsed", "ca\tmissing")
            .replace("lang_available\tyes", "lang_available\tno");
        let result = rows(&Probe::parse(wire.as_bytes()).unwrap(), None);
        let status = |id: &str| {
            result.iter().find(|r| r["id"] == id).unwrap()["status"]
                .as_str()
                .unwrap()
        };
        assert_eq!(status("guest-ca"), "fail");
        assert_eq!(status("guest-locale"), "warn");
        assert_eq!(status("guest-clock"), "unknown");
        assert_eq!(status("guest-arch"), "unknown");
    }
    #[test]
    fn clock_bracket_and_value_sanitizers() {
        let w = || ClockWindow {
            before: 1700000000,
            after: 1700000001,
            elapsed: Duration::from_secs(1),
        };
        assert_eq!(clock_row(Some(1700000001), Some(w()))["status"], "pass");
        assert_eq!(clock_row(Some(1700000030), Some(w()))["status"], "warn");
        assert_eq!(clock_row(Some(1699999700), Some(w()))["status"], "fail");
        assert_eq!(
            clock_row(
                Some(1700000000),
                Some(ClockWindow {
                    before: 1700000000,
                    after: 1700000030,
                    elapsed: Duration::from_secs(1)
                })
            )["status"],
            "unknown"
        );
        assert!(timezone("America/Argentina/Buenos_Aires"));
        assert!(!timezone("../../private"));
        assert!(!timezone("/private"));
        assert!(locale("de_DE.UTF-8"));
        assert!(!locale("some/value"));
        assert!(offset("+0530"));
        assert!(!offset("+9999"));
        assert!(!version("private/path"));
    }
}
