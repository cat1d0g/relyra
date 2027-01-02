//! Optional pinned local netRo diagnostic. No discovery, scan, provider or
//! network subcommands, and never expose its raw JSON (contains host details).
use super::*;
use crate::release_bundle::netro_pack::{Artifact, Pack, VERSION};
use serde_json::{Value, json};

fn row(
    id: &str,
    category: &str,
    label: &str,
    status: &str,
    value: &str,
    detail: &str,
    source: &str,
) -> Value {
    json!({"id":id,"category":category,"label":label,"status":status,"value":value,"detail":detail,"source":source})
}
fn unavailable(detail: &str, source: &str) -> Vec<Value> {
    vec![
        row(
            "netro_engine",
            "environment",
            "netRo",
            "unknown",
            "Недоступен",
            detail,
            source,
        ),
        row(
            "netro_memory",
            "environment",
            "Память · netRo",
            "unknown",
            "Нет измерения",
            "Локальная диагностика не подтверждена.",
            source,
        ),
    ]
}
fn readings(bytes: &[u8]) -> Option<(u64, u64, u64)> {
    let output: Value = serde_json::from_slice(bytes).ok()?;
    if output["command"] != "system"
        || output["schema_version"] != 1
        || output["netro_version"] != VERSION
        || output["data"]["platform"] != "linux"
    {
        return None;
    }
    let mem = &output["data"]["memory"];
    let total = mem["total_bytes"].as_u64()?;
    let used = mem["used_bytes"].as_u64()?;
    let available = mem["available_bytes"].as_u64()?;
    if total == 0 || total > (16u64 << 40) || used > total || available > total {
        return None;
    }
    Some((total, used, available))
}
fn command(a: Artifact) -> String {
    // Private transient directory owned by the SSH user. Bound both transfer
    // and local execution; hash bytes before execution, and erase on exit.
    format!(
        r#"set -eu
umask 077
export PATH=/usr/bin:/bin LC_ALL=C
test "$(uname -s)" = Linux
test "$(uname -m)" = {arch}
test "$(id -u)" -ne 0
d="$(mktemp -d -- /tmp/relyra-netro.XXXXXXXXXX)"
cleanup() {{ rm -f -- "$d/netro"; rmdir -- "$d"; }}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM
test "$(stat -c %u -- "$d")" = "$(id -u)"
test "$(stat -c %a -- "$d")" = 700
set -C
timeout -k 1s 8s head -c {limit} > "$d/netro"
test "$(stat -c %s -- "$d/netro")" = {size}
printf '%s  %s\n' '{sha}' "$d/netro" | sha256sum -c - >/dev/null
chmod 700 -- "$d/netro"
env -i HOME="$d" XDG_CONFIG_HOME="$d" PATH=/usr/bin:/bin LC_ALL=C timeout -k 1s 5s "$d/netro" system --memory --json
cleanup
trap - EXIT HUP INT TERM
"#,
        arch = a.arch,
        size = a.size,
        limit = a.size + 1,
        sha = a.sha
    )
}
fn run(pin: &CleanSsh, pack: &Pack) -> Result<Vec<u8>> {
    pin.check()?;
    pack.check()?;
    let mut runner = ReadRunner::default();
    let mut cmd = pin.identity.fixed_command(&command(pack.artifact))?;
    let result = runner.run_package_file(&mut cmd, Duration::from_secs(18), pack.file()?);
    if !runner.ready_to_shutdown() {
        std::process::exit(1);
    }
    pin.check()?;
    pack.check()?;
    let reply = result?;
    if !reply.status.success() || reply.host_pin_rejected {
        return Err(Error::Project("netRo guest diagnostic unavailable"));
    }
    Ok(reply.stdout)
}
pub(super) fn collect(pin: &CleanSsh) -> Vec<Value> {
    let pack = match pin
        .identity
        .state_path()
        .ok()
        .and_then(|state| Pack::cached(state).ok())
    {
        Some(p) => p,
        None => {
            return unavailable(
                "Не подготовлен или повреждён проверенный локальный пакет netRo 5.0.1.",
                "runtime",
            );
        }
    };
    let Some((total, used, available)) = run(pin, &pack).ok().and_then(|bytes| readings(&bytes))
    else {
        return unavailable(
            "Не удалось подтвердить выполнение локального netRo в VM.",
            "guest",
        );
    };
    let gib = 1024.0 * 1024.0 * 1024.0;
    let value =
        format!("{:.1} / {:.1} ГБ", used as f64 / gib, total as f64 / gib).replace('.', ",");
    let low = available < 256 * 1024 * 1024 || available.saturating_mul(10) < total;
    let available_gb = format!("{:.1}", available as f64 / gib).replace('.', ",");
    let detail = format!(
        "Доступно {available_gb} ГБ.{}",
        if low {
            " Мало свободной памяти."
        } else {
            ""
        }
    );
    vec![
        row(
            "netro_engine",
            "environment",
            "netRo",
            "pass",
            VERSION,
            "Проверенная версия; локальный тест выполнен.",
            "guest",
        ),
        row(
            "netro_memory",
            "environment",
            "Память · netRo",
            if low { "warn" } else { "pass" },
            &value,
            &detail,
            "guest",
        ),
    ]
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_read_bounded_memory() {
        let mut v = json!({"command":"system","schema_version":1,"netro_version":VERSION,"data":{"platform":"linux","os":{"hostname":"private"},"memory":{"total_bytes":1024,"used_bytes":512,"available_bytes":512}}});
        assert_eq!(
            readings(&serde_json::to_vec(&v).unwrap()),
            Some((1024, 512, 512))
        );
        v["data"]["memory"]["used_bytes"] = json!(1025);
        assert!(readings(&serde_json::to_vec(&v).unwrap()).is_none());
    }
    #[test]
    fn missing_never_passes() {
        assert!(
            unavailable("missing", "runtime")
                .iter()
                .all(|v| v["status"] == "unknown")
        );
    }
}
