//! Exact existing guest wire schema; these are route hints, never authorization.
use super::json::Object;
use std::sync::OnceLock;

pub(super) fn hex(value: &str, n: usize) -> bool {
    value.len() == n
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}
pub(super) fn parent(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}
fn clean(value: &str, limit: usize, forbid_nul: bool) -> bool {
    !trim(value).is_empty() && value.len() <= limit && (!forbid_nul || !value.contains('\0'))
}
fn trim(value: &str) -> &str {
    value.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}'))
}
fn printable(value: &str) -> bool {
    static RANGES: OnceLock<Vec<(u32, u32)>> = OnceLock::new();
    let ranges = RANGES.get_or_init(|| {
        include_str!("printable.tsv")
            .lines()
            .filter(|l| !l.starts_with('#'))
            .map(|line| {
                let (a, b) = line.split_once('\t').expect("pinned Unicode range");
                (
                    u32::from_str_radix(a, 16).expect("range"),
                    u32::from_str_radix(b, 16).expect("range"),
                )
            })
            .collect()
    });
    value.chars().all(|c| {
        let n = c as u32;
        let i = ranges.partition_point(|(_, b)| *b < n);
        ranges.get(i).is_some_and(|(a, b)| *a <= n && n <= *b)
    })
}
fn ascii(value: &str, n: usize, extra: &[u8]) -> bool {
    !value.is_empty()
        && value.len() <= n
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || extra.contains(&b))
}
fn provider(value: &str) -> bool {
    value
        .split_once('/')
        .is_some_and(|(a, b)| ascii(a, 64, b"._-") && ascii(b, 128, b"._:/-"))
}
fn source(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 1024
        && (value == "."
            || (!value.bytes().any(|b| b < 32 || b == 127 || b == b'\\')
                && value.split('/').all(|c| !matches!(c, "" | "." | ".."))))
}
fn shell(request: &Object) -> bool {
    request
        .string("command")
        .is_some_and(|s| clean(&s, 8192, true))
        && request.string("cwd").is_some_and(|s| {
            s.chars().count() <= 1024
                && !s.contains('\0')
                && !s.starts_with('/')
                && !s.split('/').any(|p| p == "..")
        })
}
fn title(request: &Object) -> bool {
    request.string("title").is_some_and(|s| {
        !s.is_empty() && s.chars().count() <= 64 && s.len() <= 256 && trim(&s) == s && printable(&s)
    })
}
fn fields(request: &Object, required: &[&str], optional: &[&str]) -> bool {
    let mut keys = vec!["id", "project", "kind", "parent"];
    keys.extend_from_slice(required);
    request.fields(&keys, optional)
}
fn forward(request: &Object) -> bool {
    let Some(f) = request.object("forward") else {
        return false;
    };
    match f.string("action").as_deref() {
        Some("list") => f.fields(&["action"], &[]),
        Some("close") => {
            f.fields(&["action", "id"], &[]) && f.string("id").is_some_and(|s| hex(&s, 32))
        }
        Some("open") => {
            f.fields(
                &[
                    "action",
                    "direction",
                    "source_port",
                    "listen_port",
                    "protocol",
                ],
                &[],
            ) && matches!(
                f.string("direction").as_deref(),
                Some("host_to_vm" | "vm_to_host")
            ) && matches!(f.string("protocol").as_deref(), Some("http" | "tcp"))
                && ["source_port", "listen_port"].iter().all(|k| {
                    f.int(k)
                        .is_some_and(|n| (1024..=65535).contains(&n) && ![6767, 8765].contains(&n))
                })
        }
        _ => false,
    }
}
pub(super) fn validate(request: &Object) -> Option<String> {
    if !request.string("id").is_some_and(|s| hex(&s, 32))
        || !request.string("project").is_some_and(|s| hex(&s, 16))
    {
        return None;
    }
    if request.get("kind").is_none() {
        return (request.fields(&["id", "project", "cwd", "command"], &[]) && shell(request))
            .then(String::new);
    }
    let kind = request.string("kind")?;
    if !request.string("parent").is_some_and(|s| parent(&s)) {
        return None;
    }
    let task = || {
        request
            .string("task")
            .is_some_and(|s| clean(&s, 8192, false))
    };
    let task_id = || request.string("task").is_some_and(|s| hex(&s, 32));
    let source_dir = || request.string("sourceSubdir").is_some_and(|s| source(&s));
    let valid = match kind.as_str() {
        "shell-command" => {
            fields(request, &["cwd", "command"], &["guestBuildReason"])
                && shell(request)
                && (request.get("guestBuildReason").is_none()
                    || request
                        .string("guestBuildReason")
                        .is_some_and(|s| clean(&s, 512, false) && printable(&s)))
        }
        "delegate" => {
            fields(
                request,
                &["target", "provider", "title", "task", "sourceSubdir"],
                &[],
            ) && request
                .string("target")
                .is_some_and(|s| crate::vm_lifecycle::valid_vm_name(&s))
                && request.string("provider").is_some_and(|s| provider(&s))
                && title(request)
                && task()
                && source_dir()
        }
        "delegate-model" => {
            fields(
                request,
                &["modelId", "title", "task", "sourceSubdir"],
                &["isolate", "thinkingOptionId"],
            ) && request.string("modelId").is_some_and(|s| hex(&s, 32))
                && title(request)
                && task()
                && source_dir()
                && (request.get("isolate").is_none() || request.bool("isolate").is_some())
                && (request.get("thinkingOptionId").is_none()
                    || request
                        .string("thinkingOptionId")
                        .is_some_and(|s| ascii(&s, 64, b"._-")))
        }
        "mcp-list" => {
            fields(
                request,
                &[],
                &["category", "server", "tool", "skill", "query"],
            ) && request
                .keys()
                .filter(|k| !["id", "project", "kind", "parent"].contains(k))
                .all(|k| request.string(k).is_some_and(|s| s.chars().count() <= 256))
                && (request.get("category").is_none()
                    || matches!(
                        request.string("category").as_deref(),
                        Some("mcp" | "skills")
                    ))
        }
        "mcp-call" => {
            fields(request, &["server", "tool", "arguments"], &[])
                && request.string("server").is_some_and(|s| {
                    !s.is_empty()
                        && s.len() <= 64
                        && s.as_bytes()[0].is_ascii_lowercase()
                        && s.bytes().all(|b| {
                            b.is_ascii_lowercase() || b.is_ascii_digit() || b"_-".contains(&b)
                        })
                })
                && request
                    .string("tool")
                    .is_some_and(|s| !s.is_empty() && s.chars().count() <= 128 && printable(&s))
                && request.object("arguments").is_some()
        }
        "port-forward" => fields(request, &["forward"], &[]) && forward(request),
        "dispatch-followup" => {
            fields(request, &["task", "prompt"], &[])
                && task_id()
                && request
                    .string("prompt")
                    .is_some_and(|s| clean(&s, 8192, true))
        }
        "dispatch-list" | "dispatch-children" => fields(request, &[], &[]),
        "dispatch-status" | "dispatch-cancel" | "apply-changes" | "dispatch-archive" => {
            fields(request, &["task"], &[]) && task_id()
        }
        _ => false,
    };
    valid.then_some(kind)
}
