//! Guest-side MCP stdio adapter only. Host/Paseo retain all approval authority.
//! No environment-controlled device, project-map path, executable or role override.
use serde_json::{json, Map, Value};
#[cfg(unix)]
use std::os::{fd::AsRawFd, unix::fs::OpenOptionsExt};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufRead, Read, Write},
    path::{Path, PathBuf},
    sync::OnceLock,
    thread,
    time::{Duration, Instant},
};
const DEVICE: &str = "/dev/virtio-ports/org.lyra.host";
const HOME: &str = "/home/ubuntu";
const PROJECT_MAP: &str = "/run/lyra-projects.json";
const MAX_REQUEST: usize = 16384;
const MAX_REPLY: usize = 65536;
const MAX_COMMAND_REPLY: usize = 2 * 1024 * 1024;
const MAX_STDIO: usize = 2 * 1024 * 1024;
type Result<T> = std::result::Result<T, &'static str>;
fn object(v: &Value) -> Result<&Map<String, Value>> {
    v.as_object().ok_or("Invalid tool arguments")
}
fn field<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v.get(k)
        .and_then(Value::as_str)
        .ok_or("Invalid tool arguments")
}
fn fields(v: &Map<String, Value>, names: &[&str]) -> bool {
    v.len() == names.len() && names.iter().all(|n| v.contains_key(*n))
}
fn subset(v: &Map<String, Value>, names: &[&str]) -> bool {
    v.keys().all(|k| names.contains(&k.as_str()))
}
fn hex_id(v: &str, n: usize) -> bool {
    v.len() == n
        && v.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}
fn parent_id(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 128
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}
fn chars(v: &str) -> usize {
    v.chars().count()
}
fn printable(v: &str) -> bool {
    static RANGES: OnceLock<Vec<(u32, u32)>> = OnceLock::new();
    let ranges = RANGES.get_or_init(|| {
        include_str!("dispatch_printable.tsv")
            .lines()
            .filter(|l| !l.starts_with('#'))
            .map(|l| {
                let (a, b) = l.split_once('\t').unwrap();
                (
                    u32::from_str_radix(a, 16).unwrap(),
                    u32::from_str_radix(b, 16).unwrap(),
                )
            })
            .collect()
    });
    v.chars().all(|c| {
        let n = c as u32;
        let i = ranges.partition_point(|(_, b)| *b < n);
        ranges.get(i).is_some_and(|(a, b)| *a <= n && n <= *b)
    })
}
fn py_ascii(v: &Value) -> String {
    match v {
        Value::Array(a) => format!(
            "[{}]",
            a.iter().map(py_ascii).collect::<Vec<_>>().join(", ")
        ),
        Value::Object(m) => format!(
            "{{{}}}",
            m.iter()
                .map(|(k, v)| format!("{}: {}", py_ascii(&Value::String(k.clone())), py_ascii(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::String(_) => {
            use std::fmt::Write as _;
            let mut out = String::new();
            for ch in v.to_string().chars() {
                if ch > '\u{7e}' {
                    let mut buf = [0; 2];
                    for u in ch.encode_utf16(&mut buf) {
                        write!(out, "\\u{u:04x}").unwrap();
                    }
                } else {
                    out.push(ch);
                }
            }
            out
        }
        _ => v.to_string(),
    }
}
struct Scope<'a> {
    home: &'a Path,
    map: &'a Path,
}
impl Scope<'_> {
    fn mounted(&self, path: &Path) -> Result<(String, PathBuf)> {
        let base = self.home.join("projects");
        let relative = path
            .strip_prefix(&base)
            .map_err(|_| "Choose an explicitly mounted project")?;
        let name = relative
            .components()
            .next()
            .and_then(|c| c.as_os_str().to_str())
            .ok_or("Choose an explicitly mounted project")?;
        let mut bytes = Vec::new();
        File::open(self.map)
            .map_err(|_| "Choose an explicitly mounted project")?
            .take((MAX_STDIO + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| "Choose an explicitly mounted project")?;
        if bytes.len() > MAX_STDIO {
            return Err("Choose an explicitly mounted project");
        }
        let mapping: Value =
            serde_json::from_slice(&bytes).map_err(|_| "Choose an explicitly mounted project")?;
        let key = mapping
            .get(name)
            .and_then(Value::as_str)
            .filter(|s| hex_id(s, 16))
            .ok_or("Choose an explicitly mounted project")?;
        Ok((key.to_owned(), base.join(name)))
    }
    fn key(&self, cwd: &str) -> Result<String> {
        let p = fs::canonicalize(cwd).map_err(|_| "Choose an explicitly mounted project")?;
        Ok(self.mounted(&p)?.0)
    }
    fn check(&self, session: &str, directory: &str) -> Result<(String, String, PathBuf)> {
        if chars(directory) > 1024 {
            return Err("Invalid host-check directory");
        }
        if !session.starts_with('/')
            || session[1..]
                .split('/')
                .any(|p| matches!(p, "" | "." | ".."))
        {
            return Err("Noncanonical Paseo working directory");
        }
        let path = Path::new(session);
        let (key, root) = self.mounted(path)?;
        if fs::canonicalize(&root).ok().as_ref() != Some(&root)
            || !fs::canonicalize(path).is_ok_and(|p| p.starts_with(&root))
        {
            return Err("Paseo workspace leaves its approved project");
        }
        if directory != "."
            && (directory.is_empty()
                || directory
                    .chars()
                    .any(|c| c < ' ' || c == '\u{7f}' || c == '\\')
                || directory.split('/').any(|p| matches!(p, "" | "." | "..")))
        {
            return Err("Use a relative directory inside this session project");
        }
        let dest = fs::canonicalize(path.join(directory))
            .map_err(|_| "Directory leaves the approved project")?;
        if !dest.is_dir() || !dest.starts_with(&root) {
            return Err("Directory leaves the approved project");
        }
        let rel = dest
            .strip_prefix(&root)
            .unwrap()
            .to_str()
            .ok_or("Invalid host-check directory")?;
        let rel = if rel.is_empty() { "." } else { rel };
        if chars(rel) > 1024 {
            return Err("Host-check directory too long");
        }
        Ok((key, rel.to_owned(), dest))
    }
}
fn random_id() -> Result<String> {
    let mut b = [0; 16];
    File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut b))
        .map_err(|_| "Host request ID unavailable")?;
    use std::fmt::Write as _;
    let mut s = String::with_capacity(32);
    for n in b {
        write!(s, "{n:02x}").unwrap();
    }
    Ok(s)
}
fn wire(kind: Option<&str>, parent: &str, key: &str, extra: Value, id: &str) -> Result<Vec<u8>> {
    if !parent_id(parent) {
        return Err("Missing Paseo parent session");
    }
    if !hex_id(key, 16) || !hex_id(id, 32) {
        return Err("Choose an explicitly mounted project");
    }
    let mut v = object(&extra)?.clone();
    if v.keys()
        .any(|k| matches!(k.as_str(), "id" | "project" | "kind" | "parent"))
    {
        return Err("Invalid tool arguments");
    }
    v.insert("id".into(), json!(id));
    v.insert("project".into(), json!(key));
    if let Some(k) = kind {
        v.insert("kind".into(), json!(k));
        v.insert("parent".into(), json!(parent));
    }
    let mut payload = py_ascii(&Value::Object(v)).into_bytes();
    payload.push(b'\n');
    if payload.len() > MAX_REQUEST {
        return Err("Request is too large");
    }
    Ok(payload)
}
#[cfg(unix)]
fn poll_for(fd: i32, events: i16, deadline: Instant) -> Result<()> {
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(
                "Host request timed out; check the task in Paseo, do not automatically retry",
            );
        }
        let mut p = libc::pollfd {
            fd,
            events,
            revents: 0,
        };
        let ms = remaining
            .as_millis()
            .saturating_add(1)
            .min(i32::MAX as u128) as i32;
        let n = unsafe { libc::poll(&mut p, 1, ms) };
        if n < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
            continue;
        }
        if n == 0 {
            continue;
        }
        if n < 0 {
            return Err("Host channel unavailable");
        }
        if p.revents & events != 0 {
            return Ok(());
        }
        return Err("Host channel closed");
    }
}
#[cfg(unix)]
fn exchange_fd(
    file: &mut File,
    payload: &[u8],
    id: &str,
    deadline: Instant,
    limit: usize,
) -> Result<Value> {
    let fd = file.as_raw_fd();
    let mut sent = 0;
    while sent < payload.len() {
        poll_for(fd, libc::POLLOUT, deadline)?;
        match file.write(&payload[sent..]) {
            Ok(0) => return Err("Host channel closed"),
            Ok(n) => sent += n,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            Err(_) => return Err("Host channel unavailable"),
        }
    }
    let mut buffer = Vec::new();
    let mut data = [0u8; 4096];
    loop {
        poll_for(fd, libc::POLLIN, deadline)?;
        match file.read(&mut data) {
            Ok(0) => return Err("Host channel closed"),
            Ok(n) => buffer.extend_from_slice(&data[..n]),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                ) =>
            {
                continue
            }
            Err(_) => return Err("Host channel unavailable"),
        }
        if buffer.len() > limit {
            return Err("Host reply too large");
        }
        while let Some(end) = buffer.iter().position(|b| *b == b'\n') {
            let v: Value =
                serde_json::from_slice(&buffer[..end]).map_err(|_| "Invalid host reply")?;
            buffer.drain(..=end);
            if v.get("id").and_then(Value::as_str) == Some(id) {
                return Ok(v);
            }
        }
    }
}
trait Exchange {
    fn call(&mut self, kind: Option<&str>, parent: &str, key: &str, extra: Value) -> Result<Value>;
}
struct Device;
impl Exchange for Device {
    fn call(&mut self, kind: Option<&str>, parent: &str, key: &str, extra: Value) -> Result<Value> {
        let id = random_id()?;
        let payload = wire(kind, parent, key, extra, &id)?;
        #[cfg(unix)]
        {
            let mut f = OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
                .open(DEVICE)
                .map_err(|_| "Host channel unavailable")?;
            if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
                return Err("Host channel busy");
            }
            // Shell offers can include one owner-authenticated chooser (hard
            // approval limit 240s) plus a 305s bounded execution and margin.
            // No timer extension comes from the guest or MCP reply.
            let timeout = match kind {
                Some("shell-command") => 600,
                Some("mcp-call") => 420,
                _ => 120,
            };
            exchange_fd(
                &mut f,
                &payload,
                &id,
                Instant::now() + Duration::from_secs(timeout),
                if kind == Some("shell-command") {
                    MAX_COMMAND_REPLY
                } else {
                    MAX_REPLY
                },
            )
        }
        #[cfg(not(unix))]
        {
            let _ = (payload, id);
            Err("Host channel unavailable")
        }
    }
}
fn response(v: &Value) -> Result<(i64, &str, &str)> {
    Ok((
        v.get("exit")
            .and_then(Value::as_i64)
            .ok_or("Invalid host reply")?,
        field(v, "stdout").map_err(|_| "Invalid host reply")?,
        field(v, "stderr").map_err(|_| "Invalid host reply")?,
    ))
}
fn text(v: &str, error: bool) -> Value {
    json!({"content":[{"type":"text","text":v}],"isError":error})
}
fn text_reply(v: Value) -> Result<Value> {
    let (exit, out, err) = response(&v)?;
    Ok(text(if exit == 0 { out } else { err }, exit != 0))
}
fn permitted(name: &str, worker: bool) -> bool {
    matches!(
        name,
        "command" | "list_tools" | "call_tool" | "forward_port"
    ) || !worker
        && matches!(
            name,
            "list_workers"
                | "delegate_task"
                | "wait_task"
                | "apply_changes"
                | "cancel_task"
                | "list_tasks"
                | "follow_up_task"
                | "archive_task"
        )
}
fn tools(worker: bool) -> Value {
    let v: Value = serde_json::from_str(include_str!("dispatch_tools.json")).unwrap();
    Value::Array(
        v.as_array()
            .unwrap()
            .iter()
            .filter(|t| permitted(t["name"].as_str().unwrap(), worker))
            .cloned()
            .collect(),
    )
}
fn wait_task(
    x: &mut impl Exchange,
    parent: &str,
    key: &str,
    args: Value,
    seconds: Duration,
) -> Result<Value> {
    let end = Instant::now() + seconds;
    loop {
        let r = x.call(Some("dispatch-status"), parent, key, args.clone())?;
        let (exit, out, _) = response(&r)?;
        if exit != 0 {
            return Ok(r);
        }
        let v: Value = serde_json::from_str(out).map_err(|_| "Invalid task reply")?;
        if v["status"].as_str().is_some_and(|s| {
            matches!(
                s,
                "idle"
                    | "completed"
                    | "error"
                    | "closed"
                    | "archived"
                    | "cancelled"
                    | "failed"
                    | "permission"
            )
        }) {
            return Ok(r);
        }
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(r);
        }
        thread::sleep(left.min(Duration::from_secs(4)));
    }
}
fn call(
    x: &mut impl Exchange,
    scope: &Scope,
    parent: &str,
    cwd: &str,
    worker: bool,
    name: &str,
    args: Value,
) -> Result<Value> {
    if !permitted(name, worker) {
        return Err("Tool unavailable for this role");
    }
    let m = object(&args)?;
    match name {
        "command" => {
            if !(fields(m, &["command"])
                || fields(m, &["command", "directory"])
                || fields(m, &["command", "guestBuildReason"])
                || fields(m, &["command", "directory", "guestBuildReason"]))
            {
                return Err(
                    "Invalid host command (expected nonempty text, up to 8192 UTF-8 bytes)",
                );
            }
            let cmd = field(&args, "command")?;
            if cmd.trim().is_empty() || cmd.contains('\0') || cmd.len() > 8192 {
                return Err(
                    "Invalid host command (expected nonempty text, up to 8192 UTF-8 bytes)",
                );
            }
            let dir = if m.contains_key("directory") {
                field(&args, "directory")?
            } else {
                "."
            };
            let reason = if m.contains_key("guestBuildReason") {
                let value = field(&args, "guestBuildReason")?;
                if value.trim().is_empty()
                    || value.len() > 512
                    || value.chars().any(char::is_control)
                {
                    return Err("Invalid guest build reason");
                }
                Some(value)
            } else {
                None
            };
            let (key, rel, _) = scope.check(cwd, dir)?;
            let mut payload = json!({"cwd":rel,"command":cmd});
            if let Some(reason) = reason {
                payload["guestBuildReason"] = json!(reason);
            }
            let r = x.call(Some("shell-command"), parent, &key, payload)?;
            let (exit, out, err) = response(&r)?;
            if reason.is_some() {
                if exit != 0 {
                    return Ok(text("VM workflow selection denied, expired or unavailable; do not retry automatically or switch execution environments.", true));
                }
                if r.get("workflowSelection").and_then(Value::as_str) != Some("guest-build")
                    || !out.is_empty()
                    || !err.is_empty()
                    || r.get("truncated").and_then(Value::as_bool) != Some(false)
                {
                    return Err("Owner VM workflow selection not confirmed; no retry");
                }
                return Ok(
                    json!({"content":[{"type":"text","text":"Owner chose Ubuntu for this one exact offline project build/test. Host did NOT execute anything. This is only an advisory workflow choice; existing restrictions and actual tool permissions still apply. Use only already installed guest tools, no network or installation, and do not retry a denied or uncertain operation."}],"isError":false,"structuredContent":{"workflowSelection":"guest-build","hostExecuted":false,"command":cmd,"directory":dir}}),
                );
            }
            if r.get("workflowSelection").is_some() {
                return Err("Unexpected workflow selection reply");
            }
            let mut s = format!("[Host Shell · macOS host] exit {exit}\n{out}\n{err}");
            if chars(&s) > 8000 || r["truncated"].as_bool() == Some(true) {
                s = s.chars().take(7900).collect();
                s.push_str("\n[host output truncated]")
            }
            Ok(text(&s, exit != 0))
        }
        "forward_port" => {
            match field(&args, "action")? {
                "open"
                    if fields(
                        m,
                        &[
                            "action",
                            "direction",
                            "source_port",
                            "listen_port",
                            "protocol",
                        ],
                    ) =>
                {
                    if !matches!(field(&args, "direction")?, "host_to_vm" | "vm_to_host")
                        || !matches!(field(&args, "protocol")?, "http" | "tcp")
                        || !["source_port", "listen_port"].iter().all(|k| {
                            args[*k].as_u64().is_some_and(|n| {
                                (1024..=65535).contains(&n) && !matches!(n, 6767 | 8765)
                            })
                        })
                    {
                        return Err("Use valid, unreserved TCP ports");
                    }
                }
                "list" if fields(m, &["action"]) => (),
                "close" if fields(m, &["action", "id"]) => {
                    if !field(&args, "id").is_ok_and(|s| hex_id(s, 32)) {
                        return Err("Invalid forward ID");
                    }
                }
                _ => return Err("Invalid port forward fields"),
            }
            text_reply(x.call(
                Some("port-forward"),
                parent,
                &scope.key(cwd)?,
                json!({"forward":args}),
            )?)
        }
        "list_tools" => {
            if !subset(m, &["category", "server", "tool", "skill", "query"])
                || !m
                    .values()
                    .all(|v| v.as_str().is_some_and(|s| chars(s) <= 256))
            {
                return Err("Invalid catalog arguments");
            }
            if m.get("category")
                .is_some_and(|v| !matches!(v.as_str(), Some("mcp" | "skills")))
            {
                return Err("Invalid catalog category");
            }
            text_reply(x.call(Some("mcp-list"), parent, &scope.key(cwd)?, args)?)
        }
        "call_tool" => {
            if !fields(m, &["server", "tool", "arguments"])
                || !["server", "tool"].iter().all(|k| {
                    args[*k]
                        .as_str()
                        .is_some_and(|s| !s.is_empty() && chars(s) <= 128)
                })
                || !args["arguments"].is_object()
            {
                return Err("Invalid MCP tool request");
            }
            let r = x.call(Some("mcp-call"), parent, &scope.key(cwd)?, args)?;
            let (exit, out, err) = response(&r)?;
            if exit != 0 {
                return Ok(text(err, true));
            }
            let v: Value = serde_json::from_str(out).map_err(|_| "Invalid MCP reply")?;
            if !v.is_object() || !v["content"].is_array() {
                return Err("Invalid MCP reply");
            }
            Ok(v)
        }
        "delegate_task" => {
            if !subset(
                m,
                &["modelId", "title", "task", "isolate", "thinkingOptionId"],
            ) || !["modelId", "title", "task"]
                .iter()
                .all(|k| args[*k].is_string())
                || m.get("isolate").is_some_and(|v| !v.is_boolean())
                || m.get("thinkingOptionId").is_some_and(|v| {
                    !v.as_str().is_some_and(|s| {
                        (1..=64).contains(&s.len())
                            && s.bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                    })
                })
            {
                return Err("Invalid delegation arguments");
            }
            let title = field(&args, "title")?;
            if !printable(title)
                || title.trim() != title
                || !(1..=64).contains(&chars(title))
                || title.len() > 256
            {
                return Err("Use a short descriptive title (1–64 printable characters)");
            }
            let (key, rel, dest) = scope.check(cwd, ".")?;
            if dest != Path::new(cwd) {
                return Err("Select the canonical mounted checkout");
            }
            let mut a = m.clone();
            a.insert(
                "isolate".into(),
                json!(args["isolate"].as_bool().unwrap_or(false)),
            );
            a.insert("sourceSubdir".into(), json!(rel));
            text_reply(x.call(Some("delegate-model"), parent, &key, Value::Object(a))?)
        }
        "list_tasks" | "follow_up_task" | "archive_task" => {
            let kind = match name {
                "list_tasks" if m.is_empty() => "dispatch-children",
                "archive_task"
                    if fields(m, &["task"])
                        && field(&args, "task").is_ok_and(|s| hex_id(s, 32)) =>
                {
                    "dispatch-archive"
                }
                "follow_up_task"
                    if fields(m, &["task", "prompt"])
                        && field(&args, "task").is_ok_and(|s| hex_id(s, 32))
                        && field(&args, "prompt").is_ok_and(|s| {
                            !s.trim().is_empty() && s.len() <= 8192 && !s.contains('\0')
                        }) =>
                {
                    "dispatch-followup"
                }
                _ => return Err("Invalid child task request"),
            };
            text_reply(x.call(Some(kind), parent, &scope.key(cwd)?, args)?)
        }
        "list_workers" => {
            if !m.is_empty() {
                return Err("Invalid delegation arguments");
            }
            text_reply(x.call(Some("dispatch-list"), parent, &scope.key(cwd)?, args)?)
        }
        "wait_task" | "apply_changes" | "cancel_task" => {
            if !fields(m, &["task"]) || !args["task"].is_string() {
                return Err("Invalid delegation arguments");
            }
            let key = scope.key(cwd)?;
            if name == "wait_task" {
                text_reply(wait_task(x, parent, &key, args, Duration::from_secs(45))?)
            } else {
                text_reply(x.call(
                    Some(if name == "apply_changes" {
                        "apply-changes"
                    } else {
                        "dispatch-cancel"
                    }),
                    parent,
                    &key,
                    args,
                )?)
            }
        }
        _ => Err("Tool unavailable for this role"),
    }
}
fn request(
    x: &mut impl Exchange,
    scope: &Scope,
    parent: &str,
    cwd: &str,
    worker: bool,
    msg: Value,
) -> Option<Value> {
    let id = msg.get("id")?.clone();
    let params = msg
        .get("params")
        .filter(|p| !p.is_null())
        .cloned()
        .unwrap_or_else(|| json!({}));
    let result = (|| -> Result<Value> {
        match msg["method"].as_str() {
            Some("initialize") => {
                let version = params["protocolVersion"]
                    .as_str()
                    .filter(|v| {
                        matches!(
                            *v,
                            "2024-11-05" | "2025-03-26" | "2025-06-18" | "2025-11-25"
                        )
                    })
                    .unwrap_or("2024-11-05");
                Ok(
                    json!({"protocolVersion":version,"capabilities":{"tools":{}},"serverInfo":{"name":"dispatch","version":"2"}}),
                )
            }
            Some("ping") => Ok(json!({})),
            Some("tools/list") => Ok(json!({"tools":tools(worker)})),
            Some("tools/call") => {
                let name = field(&params, "name")?;
                let args = if name == "command" {
                    params["arguments"].clone()
                } else if matches!(
                    name,
                    "delegate_task"
                        | "list_tasks"
                        | "list_workers"
                        | "wait_task"
                        | "apply_changes"
                        | "cancel_task"
                ) && params["arguments"].is_null()
                {
                    json!({})
                } else {
                    params
                        .get("arguments")
                        .cloned()
                        .unwrap_or_else(|| json!({}))
                };
                call(x, scope, parent, cwd, worker, name, args)
            }
            _ => Err("Unknown MCP method"),
        }
    })();
    Some(match result {
        Ok(v) => json!({"jsonrpc":"2.0","id":id,"result":v}),
        Err(e) => json!({"jsonrpc":"2.0","id":id,"error":{"code":-32603,"message":e}}),
    })
}
fn line(input: &mut impl BufRead, buffer: &mut Vec<u8>) -> io::Result<Option<bool>> {
    buffer.clear();
    let mut overflow = false;
    loop {
        let b = input.fill_buf()?;
        if b.is_empty() {
            return if buffer.is_empty() && !overflow {
                Ok(None)
            } else {
                Ok(Some(!overflow))
            };
        }
        let end = b.iter().position(|v| *v == b'\n');
        let n = end.map_or(b.len(), |i| i + 1);
        if !overflow && buffer.len() + n <= MAX_STDIO {
            buffer.extend_from_slice(&b[..n])
        } else {
            overflow = true;
            buffer.clear()
        }
        input.consume(n);
        if end.is_some() {
            return Ok(Some(!overflow));
        }
    }
}
fn serve(
    x: &mut impl Exchange,
    scope: &Scope,
    parent: &str,
    cwd: &str,
    worker: bool,
    mut input: impl BufRead,
    mut output: impl Write,
) -> io::Result<()> {
    let mut b = Vec::new();
    while let Some(valid) = line(&mut input, &mut b)? {
        if !valid {
            continue;
        }
        if let Ok(v) = serde_json::from_slice(&b) {
            if let Some(reply) = request(x, scope, parent, cwd, worker, v) {
                serde_json::to_writer(&mut output, &reply)?;
                output.write_all(b"\n")?;
                output.flush()?;
            }
        }
    }
    Ok(())
}
fn main() {
    let a: Vec<_> = std::env::args().collect();
    if a.len() != 5 || a[1] != "--mcp" || !matches!(a[4].as_str(), "leader" | "worker") {
        eprintln!("Use --mcp <Paseo agent id> <project cwd> <role>");
        std::process::exit(1)
    }
    let scope = Scope {
        home: Path::new(HOME),
        map: Path::new(PROJECT_MAP),
    };
    if serve(
        &mut Device,
        &scope,
        &a[2],
        &a[3],
        a[4] == "worker",
        io::stdin().lock(),
        io::stdout().lock(),
    )
    .is_err()
    {
        std::process::exit(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Fixture {
        root: PathBuf,
        project: PathBuf,
        session: PathBuf,
        map: PathBuf,
    }
    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!("dispatch-test-{}", random_id().unwrap()));
            fs::create_dir(&root).unwrap();
            let root = fs::canonicalize(root).unwrap();
            let project = root.join("projects/Проект 🙂");
            let session = project.join("src");
            fs::create_dir_all(&session).unwrap();
            let map = root.join("projects.json");
            fs::write(
                &map,
                serde_json::to_vec(&json!({"Проект 🙂":"aaaaaaaaaaaaaaaa"})).unwrap(),
            )
            .unwrap();
            Self {
                root,
                project,
                session,
                map,
            }
        }
        fn scope(&self) -> Scope<'_> {
            Scope {
                home: &self.root,
                map: &self.map,
            }
        }
        fn cwd(&self) -> &str {
            self.session.to_str().unwrap()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
    #[derive(Default)]
    struct Mock {
        calls: Vec<(Option<String>, String, String, Value)>,
        replies: Vec<Value>,
    }
    impl Exchange for Mock {
        fn call(&mut self, k: Option<&str>, p: &str, key: &str, a: Value) -> Result<Value> {
            self.calls
                .push((k.map(str::to_owned), p.to_owned(), key.to_owned(), a));
            if self.replies.is_empty() {
                Ok(json!({"exit":0,"stdout":"ok","stderr":"","truncated":false}))
            } else {
                Ok(self.replies.remove(0))
            }
        }
    }
    #[test]
    fn exact_tool_lists_and_no_worker_delegation() {
        let f = Fixture::new();
        let mut x = Mock::default();
        let scope = f.scope();
        let leader = tools(false);
        let worker = tools(true);
        assert_eq!(leader.as_array().unwrap().len(), 12);
        assert_eq!(
            worker
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t["name"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["command", "list_tools", "call_tool", "forward_port"]
        );
        for name in [
            "list_workers",
            "delegate_task",
            "wait_task",
            "apply_changes",
            "cancel_task",
            "list_tasks",
            "follow_up_task",
            "archive_task",
            "other",
        ] {
            let r = request(
                &mut x,
                &scope,
                "parent",
                f.cwd(),
                true,
                json!({"id":1,"method":"tools/call","params":{"name":name,"arguments":{}}}),
            )
            .unwrap();
            assert_eq!(r["error"]["message"], "Tool unavailable for this role");
        }
        assert!(x.calls.is_empty());
    }
    #[test]
    fn guest_build_choice_is_typed_advisory_only() {
        let f = Fixture::new();
        let scope = f.scope();
        let p = f.cwd();
        let args = json!({"command":"make check", "directory":".", "guestBuildReason":"already installed guest tools"});
        let good = json!({"exit":0,"stdout":"","stderr":"","truncated":false,"workflowSelection":"guest-build"});
        let mut x = Mock {
            calls: vec![],
            replies: vec![good.clone()],
        };
        let result = call(&mut x, &scope, "parent", p, false, "command", args.clone()).unwrap();
        assert_eq!(
            x.calls[0].3,
            json!({"cwd":"src","command":"make check","guestBuildReason":"already installed guest tools"})
        );
        assert_eq!(
            result["structuredContent"],
            json!({"workflowSelection":"guest-build","hostExecuted":false,"command":"make check","directory":"."})
        );
        assert!(result["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Host did NOT execute anything"));
        // A shell's process output cannot masquerade as an owner selection.
        for fake in [
            json!({"exit":0,"stdout":"workflowSelection=guest-build","stderr":"","truncated":false}),
            json!({"exit":0,"stdout":"unexpected","stderr":"","truncated":false,"workflowSelection":"guest-build"}),
            json!({"exit":0,"stdout":"","stderr":"","truncated":true,"workflowSelection":"guest-build"}),
        ] {
            let mut x = Mock {
                calls: vec![],
                replies: vec![fake],
            };
            assert!(call(&mut x, &scope, "parent", p, false, "command", args.clone()).is_err());
            assert_eq!(x.calls.len(), 1);
        }
        let mut x = Mock {
            calls: vec![],
            replies: vec![
                json!({"exit":126,"stdout":"","stderr":"Approval expired","truncated":false}),
            ],
        };
        let result = call(&mut x, &scope, "parent", p, false, "command", args.clone()).unwrap();
        assert_eq!(result["isError"], true);
        assert!(result.get("structuredContent").is_none());
        let mut x = Mock {
            calls: vec![],
            replies: vec![good],
        };
        assert!(call(
            &mut x,
            &scope,
            "parent",
            p,
            false,
            "command",
            json!({"command":"make check"})
        )
        .is_err());
        let mut x = Mock::default();
        for reason in [
            json!(""),
            json!(false),
            json!("\nunsafe"),
            json!("x".repeat(513)),
        ] {
            assert!(call(
                &mut x,
                &scope,
                "parent",
                p,
                false,
                "command",
                json!({"command":"make check","guestBuildReason":reason})
            )
            .is_err());
        }
        assert!(x.calls.is_empty());
    }
    #[test]
    fn command_and_delegation_project_scope() {
        let f = Fixture::new();
        let scope = f.scope();
        let mut x = Mock::default();
        let p = f.cwd();
        assert_eq!(
            call(
                &mut x,
                &scope,
                "parent",
                p,
                false,
                "command",
                json!({"command":"make check"})
            )
            .unwrap()["isError"],
            false
        );
        assert_eq!(
            x.calls[0],
            (
                Some("shell-command".into()),
                "parent".into(),
                "a".repeat(16),
                json!({"cwd":"src","command":"make check"})
            )
        );
        let a = json!({"modelId":"model","title":"Проверка 🙂","task":"Read only","thinkingOptionId":"medium"});
        assert!(call(&mut x, &scope, "parent", p, false, "delegate_task", a).is_ok());
        assert_eq!(x.calls[1].0.as_deref(), Some("delegate-model"));
        assert_eq!(
            x.calls[1].3,
            json!({"modelId":"model","title":"Проверка 🙂","task":"Read only","thinkingOptionId":"medium","isolate":false,"sourceSubdir":"src"})
        );
        let redirected = f.root.join("outside");
        fs::create_dir(&redirected).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&redirected, f.session.join("outside")).unwrap();
        for dir in ["../src", "src/..", "/etc", "outside", ".\u{200B}/.."] {
            assert!(call(
                &mut x,
                &scope,
                "parent",
                p,
                false,
                "command",
                json!({"command":"check","directory":dir})
            )
            .is_err())
        }
        assert!(scope.check(&format!("{}/.", p), ".").is_err());
        assert!(scope.check(&format!("{}/", p), ".").is_err());
        assert!(scope.check(f.project.to_str().unwrap(), ".").is_ok());
        assert_eq!(x.calls.len(), 2);
    }
    #[test]
    fn exact_field_bounds_and_structured_result() {
        let f = Fixture::new();
        let scope = f.scope();
        let mut x = Mock::default();
        let p = f.cwd();
        for bad in [
            json!({"command":""}),
            json!({"command":"\0"}),
            json!({"command":"Ж".repeat(5000)}),
            json!({"command":"x","project":"a".repeat(16)}),
        ] {
            assert!(call(&mut x, &scope, "p", p, false, "command", bad).is_err())
        }
        for bad in [
            json!({"action":"open","direction":"host_to_vm","source_port":8765,"listen_port":1234,"protocol":"http"}),
            json!({"action":"open","direction":"host_to_vm","source_port":true,"listen_port":1234,"protocol":"http"}),
            json!({"action":"close","id":"Q".repeat(32)}),
            json!({"action":"list","id":"a".repeat(32)}),
        ] {
            assert!(call(&mut x, &scope, "p", p, false, "forward_port", bad).is_err())
        }
        assert!(call(
            &mut x,
            &scope,
            "p",
            p,
            false,
            "delegate_task",
            json!({"modelId":"m","title":"bad\n","task":"t"})
        )
        .is_err());
        assert!(call(
            &mut x,
            &scope,
            "p",
            p,
            false,
            "delegate_task",
            json!({"modelId":"m","title":"x","task":"t","isolate":"false"})
        )
        .is_err());
        assert!(call(
            &mut x,
            &scope,
            "p",
            p,
            false,
            "call_tool",
            json!({"server":"m","tool":"t","arguments":[]})
        )
        .is_err());
        assert!(call(
            &mut x,
            &scope,
            "p",
            p,
            false,
            "list_tools",
            json!({"query":"a".repeat(257)})
        )
        .is_err());
        assert!(x.calls.is_empty());
        let structured =
            json!({"content":[{"type":"text","text":"ok"}],"structuredContent":{"ok":true}});
        x.replies
            .push(json!({"exit":0,"stdout":structured.to_string(),"stderr":""}));
        assert_eq!(
            call(
                &mut x,
                &scope,
                "p",
                p,
                false,
                "call_tool",
                json!({"server":"m","tool":"t","arguments":{"nested":{"a":1}}})
            )
            .unwrap(),
            structured
        );
        x.replies
            .push(json!({"exit":0,"stdout":"🙂".repeat(9000),"stderr":""}));
        let out = call(
            &mut x,
            &scope,
            "p",
            p,
            false,
            "command",
            json!({"command":"check"}),
        )
        .unwrap();
        let v = out["content"][0]["text"].as_str().unwrap();
        assert!(v.ends_with("[host output truncated]"));
        assert_eq!(chars(v), 7924);
    }
    #[test]
    fn stdio_bounds_and_jsonrpc() {
        let f = Fixture::new();
        let mut x = Mock::default();
        let mut input = vec![b'x'; MAX_STDIO + 1];
        input.extend_from_slice(b"\nmalformed\n{\"method\":\"notify\"}\n{\"id\":7,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2025-11-25\"}}\n{\"id\":8,\"method\":\"ping\"}\n{\"id\":9,\"method\":\"not-a-method\"}\n");
        let mut output = Vec::new();
        serve(
            &mut x,
            &f.scope(),
            "parent",
            f.cwd(),
            false,
            io::Cursor::new(input),
            &mut output,
        )
        .unwrap();
        let rows: Vec<Value> = std::str::from_utf8(&output)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0]["result"]["protocolVersion"], "2025-11-25");
        assert_eq!(rows[1]["result"], json!({}));
        assert_eq!(rows[2]["error"]["code"], -32603);
        assert!(x.calls.is_empty());
    }
    #[test]
    fn wire_ascii_and_limits() {
        let id = "ab".repeat(16);
        let key = "cd".repeat(8);
        let payload = wire(
            Some("mcp-list"),
            "parent-1",
            &key,
            json!({"query":"Ж🙂"}),
            &id,
        )
        .unwrap();
        assert!(payload.is_ascii());
        assert_eq!(
            serde_json::from_slice::<Value>(&payload).unwrap(),
            json!({"kind":"mcp-list","parent":"parent-1","project":key,"id":id,"query":"Ж🙂"})
        );
        assert!(wire(None, "bad parent", &key, json!({"command":"x"}), &id).is_err());
        assert!(wire(None, "p", &key, json!({"command":"🙂".repeat(5000)}), &id).is_err());
        assert!(wire(None, "p", &key, json!({"id":"fake"}), &id).is_err());
    }
    #[test]
    fn arbitrary_precision_mcp_arguments_are_not_rounded() {
        let values = r#"{"arguments":{"positive":184467440737095516160123,"negative":-922337203685477580812345}}"#;
        let v: Value = serde_json::from_str(values).unwrap();
        let payload = wire(
            Some("mcp-call"),
            "parent",
            &"a".repeat(16),
            v,
            &"b".repeat(32),
        )
        .unwrap();
        let message = std::str::from_utf8(&payload).unwrap();
        assert!(message.contains("184467440737095516160123"));
        assert!(message.contains("-922337203685477580812345"));
    }
    #[cfg(unix)]
    #[test]
    fn mock_virtio_peer_fragmentation_limit_and_unrelated_frames() {
        use std::{io::BufReader, os::fd::OwnedFd, os::unix::net::UnixStream};
        let id = "a".repeat(32);
        let key = "b".repeat(16);
        let data = wire(
            Some("shell-command"),
            "p",
            &key,
            json!({"cwd":".","command":"test"}),
            &id,
        )
        .unwrap();
        let sent: Value = serde_json::from_slice(&data).unwrap();
        assert_eq!(sent["parent"], "p");
        assert_eq!(sent["kind"], "shell-command");
        let (a, b) = UnixStream::pair().unwrap();
        a.set_nonblocking(true).unwrap();
        let mut f = File::from(OwnedFd::from(a));
        let expected = data.clone();
        let wanted = id.clone();
        let join = thread::spawn(move || {
            let mut b = BufReader::new(b);
            let mut line = Vec::new();
            b.read_until(b'\n', &mut line).unwrap();
            assert_eq!(line, expected);
            b.get_mut().write_all(b"{\"id\":\"stale\"}\n").unwrap();
            let mut response =
                serde_json::to_vec(&json!({"id":wanted,"exit":0,"stdout":"ok","stderr":""}))
                    .unwrap();
            response.push(b'\n');
            for part in response.chunks(3) {
                b.get_mut().write_all(part).unwrap()
            }
        });
        let r = exchange_fd(
            &mut f,
            &data,
            &id,
            Instant::now() + Duration::from_secs(2),
            MAX_REPLY,
        )
        .unwrap();
        assert_eq!(r["stdout"], "ok");
        join.join().unwrap();
        let (a, mut b) = UnixStream::pair().unwrap();
        let mut f = File::from(OwnedFd::from(a));
        let join = thread::spawn(move || {
            let mut buf = [0; 512];
            let _ = b.read(&mut buf).unwrap();
            let _ = b.write_all(&[b'x'; 128]);
        });
        assert_eq!(
            exchange_fd(
                &mut f,
                b"{}\n",
                &id,
                Instant::now() + Duration::from_secs(2),
                64
            ),
            Err("Host reply too large")
        );
        join.join().unwrap();
    }
    #[test]
    fn retired_names_and_invalid_scopes_never_exchange() {
        let f = Fixture::new();
        let mut x = Mock::default();
        for name in [
            "lyra_host_command",
            "lyra_task_status",
            "task_status",
            "lyra_wait_task",
            "lyra_delegate_task",
            "lyra_list_workers",
            "lyra_cancel_task",
        ] {
            assert!(call(
                &mut x,
                &f.scope(),
                "parent",
                f.cwd(),
                false,
                name,
                json!({"command":"pwd"})
            )
            .is_err());
        }
        let other = f.root.join("projects/other");
        fs::create_dir(&other).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&other, f.session.join("outside")).unwrap();
        for path in [
            f.session.join("outside"),
            f.root.join("wild"),
            f.session.join(".."),
        ] {
            assert!(call(
                &mut x,
                &f.scope(),
                "parent",
                path.to_str().unwrap(),
                false,
                "command",
                json!({"command":"test"})
            )
            .is_err());
        }
        for args in [
            json!([]),
            json!({"command":[]}),
            json!({"command":"test","directory":other}),
            json!({"command":"test","directory":"src/../other"}),
        ] {
            assert!(call(
                &mut x,
                &f.scope(),
                "parent",
                f.cwd(),
                false,
                "command",
                args
            )
            .is_err());
        }
        assert!(call(
            &mut x,
            &f.scope(),
            "parent",
            f.cwd(),
            false,
            "call_tool",
            json!({"server":"fixture","tool":"read","arguments":{},"always":true})
        )
        .is_err());
        assert!(x.calls.is_empty());
    }

    #[test]
    fn command_denial_and_catalog_preserve_scope_without_retry() {
        let f = Fixture::new();
        fs::create_dir(f.session.join("nested")).unwrap();
        let mut x = Mock::default();
        x.replies
            .push(json!({"exit":126,"stdout":"","stderr":"Denied"}));
        let result = call(
            &mut x,
            &f.scope(),
            "parent",
            f.cwd(),
            false,
            "command",
            json!({"command":"./my-own-test --custom","directory":"nested"}),
        )
        .unwrap();
        assert_eq!(result["isError"], true);
        let message = result["content"][0]["text"].as_str().unwrap();
        assert!(message.contains("macOS host") && message.contains("Denied"));
        assert_eq!(x.calls.len(), 1);
        assert_eq!(
            x.calls[0].3,
            json!({"cwd":"src/nested","command":"./my-own-test --custom"})
        );
        let catalog = json!({"skill":{"id":"dispatch","body":"fixture instructions"}});
        x.replies
            .push(json!({"exit":0,"stdout":catalog.to_string(),"stderr":""}));
        let args = json!({"skill":"dispatch"});
        let result = call(
            &mut x,
            &f.scope(),
            "parent",
            f.cwd(),
            false,
            "list_tools",
            args.clone(),
        )
        .unwrap();
        assert_eq!(result["content"][0]["text"], catalog.to_string());
        assert_eq!(
            x.calls[1],
            (
                Some("mcp-list".into()),
                "parent".into(),
                "a".repeat(16),
                args
            )
        );
    }

    #[test]
    fn wait_releases_channel_between_status_requests() {
        let mut x = Mock::default();
        for state in ["running", "idle"] {
            x.replies
                .push(json!({"exit":0,"stdout":json!({"status":state}).to_string(),"stderr":""}));
        }
        let result = wait_task(
            &mut x,
            "parent",
            &"a".repeat(16),
            json!({"task":"test"}),
            Duration::from_secs(1),
        )
        .unwrap();
        assert_eq!(result["stdout"], json!({"status":"idle"}).to_string());
        assert_eq!(x.calls.len(), 2);
        assert!(x
            .calls
            .iter()
            .all(|c| c.0.as_deref() == Some("dispatch-status")));
    }

    #[test]
    fn wait_status_uses_one_bounded_call_when_complete() {
        let mut x = Mock {
            calls: vec![],
            replies: vec![json!({"exit":0,"stdout":"{\"status\":\"permission\"}","stderr":""})],
        };
        assert!(wait_task(
            &mut x,
            "p",
            &"a".repeat(16),
            json!({"task":"id"}),
            Duration::from_secs(45)
        )
        .is_ok());
        assert_eq!(x.calls.len(), 1);
        assert_eq!(x.calls[0].0.as_deref(), Some("dispatch-status"));
    }
}
