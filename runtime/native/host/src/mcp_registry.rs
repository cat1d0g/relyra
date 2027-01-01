//! Owner-only persistence for registered external MCP endpoints. The controller
//! verifies executable identity, tool schemas, project scope and user consent;
//! this worker never runs the transport or approves a guest request.
use crate::{
    error::{Error, Result},
    projects::ascii_pretty,
    state::StateRoot,
    strict_json,
};
use serde_json::{json, Map, Value};

const PATH: &str = "mcp-registry.json";
const LIMIT: usize = 512 * 1024;
const MAX_CONFIGS: usize = 32;
const MAX_GRANTS: usize = 128;
fn invalid() -> Error {
    Error::Project("Некорректный реестр MCP")
}
fn changed() -> Error {
    Error::Project("Конфигурация или разрешения MCP изменились")
}
fn id(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.as_bytes()[0].is_ascii_lowercase()
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_-".contains(&b))
}
fn tool(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}
fn hex(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn keys(v: &Value, fields: &[&str]) -> bool {
    v.as_object()
        .is_some_and(|o| o.len() == fields.len() && fields.iter().all(|f| o.contains_key(*f)))
}
fn map(v: &Value) -> Result<&Map<String, Value>> {
    v.as_object().ok_or_else(invalid)
}
fn strv(v: &Value) -> Result<&str> {
    v.as_str().ok_or_else(invalid)
}
fn plain(v: &Value, depth: u32, count: &mut usize) -> Result<()> {
    *count += 1;
    if depth > 30 || *count > 16000 {
        return Err(invalid());
    }
    match v {
        Value::String(s) if s.contains('\0') => return Err(invalid()),
        Value::Array(a) => {
            for v in a {
                plain(v, depth + 1, count)?;
            }
        }
        Value::Object(o) => {
            for (k, v) in o {
                if k.contains('\0') {
                    return Err(invalid());
                }
                plain(v, depth + 1, count)?;
            }
        }
        _ => (),
    }
    Ok(())
}
fn config(sid: &str, c: &Value) -> Result<()> {
    if !id(sid)
        || c["id"].as_str() != Some(sid)
        || !c["enabled"].is_boolean()
        || !c["name"].is_string()
        || !c["revision"].is_string()
    {
        return Err(invalid());
    }
    match c["transport"].as_str() {
        Some("stdio")
            if keys(
                c,
                &[
                    "id",
                    "name",
                    "enabled",
                    "transport",
                    "revision",
                    "command",
                    "args",
                    "network",
                    "executable",
                    "identity",
                    "entrypoint",
                    "entryIdentity",
                ],
            ) && c["command"].is_string()
                && c["args"].is_array()
                && c["executable"].is_string()
                && c["network"].is_boolean()
                && c["identity"].is_array() =>
        {
            Ok(())
        }
        Some("http")
            if keys(
                c,
                &["id", "name", "enabled", "transport", "revision", "url"],
            ) =>
        {
            Ok(())
        }
        _ => Err(invalid()),
    }
}
fn validate(v: &Value) -> Result<()> {
    plain(v, 0, &mut 0)?;
    if !keys(v, &["version", "servers", "grants"])
        || v["version"].as_i64() != Some(1)
        || serde_json::to_vec(v).map_err(|_| invalid())?.len() > LIMIT
    {
        return Err(invalid());
    }
    let servers = map(&v["servers"])?;
    if servers.len() > MAX_CONFIGS {
        return Err(invalid());
    }
    for (sid, c) in servers {
        config(sid, c)?;
    }
    for (sid, g) in map(&v["grants"])? {
        let g = map(g)?;
        if !servers.contains_key(sid)
            || g.len() > MAX_GRANTS
            || g.iter()
                .any(|(t, f)| !tool(t) || !f.as_str().is_some_and(|s| hex(s, 64)))
        {
            return Err(invalid());
        }
    }
    Ok(())
}
fn normalized(v: Value) -> Value {
    match v {
        Value::Object(o) => {
            let mut rows: Vec<_> = o.into_iter().collect();
            rows.sort_by(|(a, _), (b, _)| a.cmp(b));
            Value::Object(rows.into_iter().map(|(k, v)| (k, normalized(v))).collect())
        }
        Value::Array(a) => Value::Array(a.into_iter().map(normalized).collect()),
        _ => v,
    }
}
fn decode(raw: Option<&[u8]>) -> Result<Value> {
    let v = match raw {
        None => json!({"version":1,"servers":{},"grants":{}}),
        Some(raw) => strict_json::parse_state(raw).ok_or_else(invalid)?,
    };
    let v = if v.as_object().is_some_and(|o| o.is_empty()) || v.is_null() {
        json!({"version":1,"servers":{},"grants":{}})
    } else {
        v
    };
    validate(&v)?;
    Ok(normalized(v))
}
fn update_state(state: &mut Value, change: &Value) -> Result<()> {
    let op = strv(&change["op"])?;
    let sid = strv(&change["server"])?;
    if !id(sid) {
        return Err(invalid());
    }
    if op == "save" {
        if !keys(change, &["op", "server", "config"]) {
            return Err(invalid());
        }
        let c = &change["config"];
        config(sid, c)?;
        if !hex(strv(&c["revision"])?, 32)
            || state["servers"]
                .get(sid)
                .is_some_and(|prev| prev["revision"] == c["revision"])
        {
            return Err(invalid());
        }
        let servers = state["servers"].as_object_mut().ok_or_else(invalid)?;
        if !servers.contains_key(sid) && servers.len() >= MAX_CONFIGS {
            return Err(invalid());
        }
        servers.insert(sid.to_owned(), c.clone());
        state["grants"]
            .as_object_mut()
            .ok_or_else(invalid)?
            .shift_remove(sid);
        return validate(state);
    }
    let current = state["servers"].get(sid).ok_or_else(changed)?;
    match op {
        "enable" => {
            if !keys(change, &["op", "server", "enabled", "revision"]) {
                return Err(invalid());
            }
            let enabled = change["enabled"].as_bool().ok_or_else(invalid)?;
            if !hex(strv(&change["revision"])?, 32) {
                return Err(invalid());
            }
            if current["enabled"].as_bool() != Some(enabled) {
                if current["revision"] == change["revision"] {
                    return Err(invalid());
                }
                state["servers"][sid]["enabled"] = Value::Bool(enabled);
                state["servers"][sid]["revision"] = change["revision"].clone();
            }
            if !enabled {
                state["grants"]
                    .as_object_mut()
                    .ok_or_else(invalid)?
                    .shift_remove(sid);
            }
        }
        "revoke" => {
            if !keys(change, &["op", "server", "tool"]) {
                return Err(invalid());
            }
            let grants = state["grants"].as_object_mut().ok_or_else(invalid)?;
            if change["tool"].is_null() {
                grants.shift_remove(sid);
            } else {
                let t = strv(&change["tool"])?;
                if !tool(t) {
                    return Err(invalid());
                }
                if let Some(g) = grants.get_mut(sid) {
                    g.as_object_mut().ok_or_else(invalid)?.shift_remove(t);
                }
            }
        }
        "grant" => {
            if !keys(change, &["op", "server", "tool", "revision", "fingerprint"]) {
                return Err(invalid());
            }
            let t = strv(&change["tool"])?;
            let f = strv(&change["fingerprint"])?;
            if !tool(t) || !hex(f, 64) {
                return Err(invalid());
            }
            if current["enabled"] != true || current["revision"] != change["revision"] {
                return Err(changed());
            }
            let g = state["grants"]
                .as_object_mut()
                .ok_or_else(invalid)?
                .entry(sid.to_owned())
                .or_insert_with(|| json!({}))
                .as_object_mut()
                .ok_or_else(invalid)?;
            if !g.contains_key(t) && g.len() >= MAX_GRANTS {
                return Err(invalid());
            }
            g.insert(t.to_owned(), Value::String(f.to_owned()));
        }
        _ => return Err(invalid()),
    }
    validate(state)
}
pub fn update(root: &StateRoot, data: &[u8]) -> Result<Value> {
    let request = strict_json::parse(data).map_err(|_| invalid())?;
    if !keys(&request, &["expected", "change"]) {
        return Err(invalid());
    }
    validate(&request["expected"])?;
    let raw = root.read(PATH)?;
    let mut state = decode(raw.as_deref())?;
    if normalized(request["expected"].clone()) != state {
        return Err(changed());
    }
    update_state(&mut state, &request["change"])?;
    root.publish_mcp_registry(raw.as_deref(), &ascii_pretty(&state)?)?;
    Ok(state)
}
