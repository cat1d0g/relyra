//! Ordinary bridge intake and pending-record construction. The only external
//! effect is the existing controller's authenticated service callback. This
//! module never executes commands, validates a desktop session, authorizes a
//! project, or changes any existing permission or filtering policy.
mod desktop;
mod json;
mod schema;

use super::{Bridge, OwnerBridgeState, MAX_REQUEST};
use json::Object;
use serde_json::value::RawValue;
use std::{ffi::CString, fmt::Write, ptr, slice};

const MAX_RECEIPT: usize = 2 * 1024 * 1024;
const BUSY: &str = "A host request is already pending";
const UNAVAILABLE: &str = "Task dispatcher unavailable";
const REJECTED: &str = "Task dispatcher rejected request";

#[repr(u8)]
#[derive(Clone, Copy)]
enum Route {
    Service = 0,
    Direct = 1,
    DirectOrigin = 2,
    Origin = 3,
}
#[repr(C)]
pub struct EffectBytes {
    data: *const u8,
    len: usize,
}
type Callback = unsafe extern "C" fn(u8, *const u8, usize, *mut EffectBytes) -> u8;
enum Reply {
    Missing,
    Error,
    Result(Vec<u8>, Object),
}
impl Reply {
    fn success(&self) -> Option<&Object> {
        match self {
            Self::Result(_, obj) if obj.int("exit") == Some(0) => Some(obj),
            _ => None,
        }
    }
}
type IntakeResult = Result<(), ()>;

fn ascii_string(value: &str) -> String {
    let normal = serde_json::to_string(value).expect("JSON string");
    let mut out = String::new();
    for c in normal.chars() {
        if c > '\u{7e}' {
            for u in c.encode_utf16(&mut [0; 2]) {
                write!(&mut out, "\\u{u:04x}").expect("String")
            }
        } else {
            out.push(c)
        }
    }
    out
}
fn token() -> Option<String> {
    let mut bytes = [0u8; 16];
    // OS CSPRNG, exactly the existing host-only 128-bit approval token.
    if unsafe { libc::getentropy(bytes.as_mut_ptr().cast(), bytes.len()) } != 0 {
        return None;
    }
    let mut out = String::with_capacity(32);
    for b in bytes {
        write!(&mut out, "{b:02x}").ok()?;
    }
    Some(out)
}
fn cloned(v: &RawValue) -> Box<RawValue> {
    v.to_owned()
}

impl Bridge {
    fn reject_intake(&self, id: &str, reason: &str) -> IntakeResult {
        let mut wire = format!(
            r#"{{"id": {}, "stdout": "", "stderr": {}, "exit": 126, "truncated": false}}"#,
            ascii_string(id),
            ascii_string(reason)
        )
        .into_bytes();
        wire.push(b'\n');
        let _ = self.owner_write(&wire);
        Ok(())
    }
    fn reply_intake(&self, id: &str, raw: &[u8], obj: &Object) -> IntakeResult {
        // Existing Python service serializes its result with json.dumps.
        // Add only the validated request ID; preserve its exact result wire
        // bytes, including all opaque JSON numeric/string representations.
        if obj.get("id").is_some() || raw.first() != Some(&b'{') || raw.last() != Some(&b'}') {
            return Err(());
        }
        let mut wire = format!(r#"{{"id": {}"#, ascii_string(id)).into_bytes();
        if obj.empty() {
            wire.push(b'}')
        } else {
            wire.extend_from_slice(b", ");
            wire.extend_from_slice(&raw[1..])
        }
        wire.push(b'\n');
        let _ = self.owner_write(&wire);
        Ok(())
    }
    fn invoke_intake(&self, route: Route, req: &Object, callback: Callback) -> Result<Reply, ()> {
        if self.owner_state() == OwnerBridgeState::Closed {
            return Err(());
        }
        let body = req.json();
        if body.len() > MAX_RECEIPT {
            return Err(());
        }
        let mut out = EffectBytes {
            data: ptr::null(),
            len: 0,
        };
        let status = unsafe { callback(route as u8, body.as_ptr(), body.len(), &mut out) };
        if self.owner_state() == OwnerBridgeState::Closed {
            return Err(());
        }
        match status {
            0 => Ok(Reply::Missing),
            2 => Ok(Reply::Error),
            1 if !out.data.is_null() && out.len <= MAX_RECEIPT => {
                // Callback retains this buffer until the next invocation or
                // synchronous run return. Copy before any subsequent effect.
                let raw = unsafe { slice::from_raw_parts(out.data, out.len) }.to_vec();
                let parsed = Object::parse(&raw).ok_or(())?;
                Ok(Reply::Result(raw, parsed))
            }
            _ => Err(()),
        }
    }

    fn ordinary_intake(&self, line: &[u8], callback: Callback) -> IntakeResult {
        // Direct host fixtures and the ordinary wire use this same admission
        // function. No guest can name an internal preparation/effect route.
        let _intake = self.intake.lock().map_err(|_| ())?;
        if self.owner_state() == OwnerBridgeState::Closed || line.len() > MAX_REQUEST {
            return Err(());
        }
        let mut req = Object::parse(line).ok_or(())?;
        let kind = schema::validate(&req).ok_or(())?;
        let id = req.string("id").ok_or(())?;
        let direct = matches!(
            kind.as_str(),
            "dispatch-list"
                | "dispatch-status"
                | "dispatch-cancel"
                | "mcp-list"
                | "dispatch-children"
        );
        if direct {
            let route = if matches!(kind.as_str(), "dispatch-status" | "dispatch-children") {
                Route::DirectOrigin
            } else {
                Route::Direct
            };
            return match self.invoke_intake(route, &req, callback)? {
                Reply::Result(raw, obj) => self.reply_intake(&id, &raw, &obj),
                Reply::Missing => self.reject_intake(&id, UNAVAILABLE),
                Reply::Error => self.reject_intake(&id, REJECTED),
            };
        }

        // Every prepare call is an existing fixed controller route, and the
        // immutable source/project/parent/id fields remain from the wire.
        match kind.as_str() {
            "shell-command" => {
                let mut prepare = req.clone();
                prepare.set_str("kind", "shell-prepare");
                let r = self.invoke_intake(Route::Service, &prepare, callback)?;
                let response = r
                    .success()
                    .and_then(|o| o.string("stdout"))
                    .and_then(|s| Object::parse(s.as_bytes()));
                let Some(response) = response.filter(|o| o.fields(&["serverId", "scopeV1"], &[]))
                else {
                    return self.reject_intake(
                        &id,
                        "Host Shell unavailable: Paseo chat or project scope not confirmed",
                    );
                };
                let host = response.string("serverId").filter(|s| schema::parent(s));
                let scope = response.object("scopeV1");
                if let (Some(host), Some(scope)) = (host, scope) {
                    if scope.fields(&["serverId", "actorCwd", "mount"], &[])
                        && scope.string("serverId").as_deref() == Some(&host)
                    {
                        req.set("scopeV1", cloned(response.get("scopeV1").expect("scope")));
                        req.set_str("serverId", &host);
                    } else {
                        return self.reject_intake(
                            &id,
                            "Host Shell unavailable: Paseo chat or project scope not confirmed",
                        );
                    }
                } else {
                    return self.reject_intake(
                        &id,
                        "Host Shell unavailable: Paseo chat or project scope not confirmed",
                    );
                }
            }
            "dispatch-followup" | "dispatch-archive" => {
                let mut prepare = req.clone();
                prepare.set_str("kind", "child-prepare");
                prepare.set_str("action", &kind);
                let r = self.invoke_intake(Route::Origin, &prepare, callback)?;
                if let Some(ok) = r.success() {
                    if let Some(value) = ok.string("stdout").and_then(|s| json::value(&s)) {
                        req.set("prepared", value)
                    } else {
                        return self.reject_intake(&id, "Состояние субагента не подтверждено");
                    }
                } else {
                    return match r {
                        Reply::Missing => self.reject_intake(&id, "Субагент недоступен"),
                        Reply::Result(raw, obj) if !obj.empty() && obj.get("exit").is_some() => {
                            self.reply_intake(&id, &raw, &obj)
                        }
                        Reply::Result(_, obj) if obj.empty() => {
                            self.reject_intake(&id, "Субагент недоступен")
                        }
                        _ => self.reject_intake(&id, "Состояние субагента не подтверждено"),
                    };
                }
            }
            "apply-changes" => {
                let mut prepare = req.clone();
                prepare.set_str("kind", "apply-prepare");
                let r = self.invoke_intake(Route::Service, &prepare, callback)?;
                let Some(ok) = r.success() else {
                    return self.reject_intake(
                        &id,
                        if matches!(r, Reply::Error)
                            || matches!(&r,Reply::Result(_,obj) if obj.get("exit").is_none())
                        {
                            "Cannot prepare changes"
                        } else {
                            "Changes unavailable or conflict; review the child checkout"
                        },
                    );
                };
                let preview = ok
                    .string("stdout")
                    .and_then(|s| Object::parse(s.as_bytes()).map(|obj| (s, obj)));
                if let Some((raw, _)) = preview
                    .filter(|(_, obj)| obj.string("digest").is_some_and(|s| schema::hex(&s, 64)))
                {
                    req.set("prepared", json::value(&raw).ok_or(())?);
                } else {
                    return self.reject_intake(&id, "Cannot prepare changes");
                }
            }
            "port-forward" => {
                let mut prepare = req.clone();
                prepare.set_str("kind", "port-prepare");
                let r = self.invoke_intake(Route::Service, &prepare, callback)?;
                if r.success().is_none() {
                    return self.reject_intake(
                        &id,
                        if matches!(r, Reply::Error)
                            || matches!(&r,Reply::Result(_,obj) if obj.get("exit").is_none())
                        {
                            "Port forward unavailable"
                        } else {
                            "Port forward unavailable or scope rejected"
                        },
                    );
                }
                if req
                    .object("forward")
                    .and_then(|f| f.string("action"))
                    .as_deref()
                    != Some("open")
                {
                    if let Reply::Result(raw, obj) = r {
                        return self.reply_intake(&id, &raw, &obj);
                    }
                    return Err(());
                }
            }
            "mcp-call" => {
                self.ordinary_expire();
                if self.owner_state() != OwnerBridgeState::Idle {
                    return self.reject_intake(&id, BUSY);
                }
                let mut prepare = req.clone();
                prepare.set_str("kind", "mcp-prepare");
                let r = self.invoke_intake(Route::Service, &prepare, callback)?;
                let Some(ok) = r.success() else {
                    return self.reject_intake(
                        &id,
                        if matches!(r, Reply::Error)
                            || matches!(&r,Reply::Result(_,obj) if obj.get("exit").is_none())
                        {
                            "MCP tool unavailable or approval no longer valid"
                        } else {
                            "MCP tool unavailable or scope rejected"
                        },
                    );
                };
                let response = ok
                    .string("stdout")
                    .and_then(|s| Object::parse(s.as_bytes()));
                let Some(response) = response
                    .filter(|o| o.object("prepared").is_some() && o.bool("always").is_some())
                else {
                    return self
                        .reject_intake(&id, "MCP tool unavailable or approval no longer valid");
                };
                req.set(
                    "prepared",
                    cloned(response.get("prepared").expect("prepared")),
                );
                if response.bool("always") == Some(true) {
                    // Standing grant is only the existing host preparation
                    // receipt; existing execute-auto handler revalidates it.
                    req.set_str("kind", "mcp-execute-auto");
                    return match self.invoke_intake(Route::Service, &req, callback)? {
                        Reply::Result(raw, obj) => self.reply_intake(&id, &raw, &obj),
                        _ => self
                            .reject_intake(&id, "MCP tool unavailable or approval no longer valid"),
                    };
                }
            }
            "delegate-model" => {
                let mut prepare = req.clone();
                prepare.set_str("kind", "dispatch-resolve");
                let r = self.invoke_intake(Route::Service, &prepare, callback)?;
                let route = r
                    .success()
                    .and_then(|o| o.string("stdout"))
                    .and_then(|s| Object::parse(s.as_bytes()));
                let Some(route) = route.filter(|o| {
                    o.string("modelId") == req.string("modelId")
                        && o.get("target").is_some()
                        && o.get("provider").is_some()
                }) else {
                    return self.reject_intake(
                        &id,
                        "Model selection expired or unavailable; list models again",
                    );
                };
                req.set_str("kind", "delegate");
                req.set("target", cloned(route.get("target").expect("target")));
                req.set("provider", cloned(route.get("provider").expect("provider")));
            }
            _ => (),
        }
        self.ordinary_expire();
        let token = token().ok_or(())?;
        req.set_str("approval", &token);
        let id_c = CString::new(id.as_str()).map_err(|_| ())?;
        let token_c = CString::new(token).map_err(|_| ())?;
        let record = CString::new(req.json()).map_err(|_| ())?;
        if !self.owner_offer(&id_c, &token_c, &record) {
            return self.reject_intake(&id, BUSY);
        }
        Ok(())
    }
}

/// The callback is the existing controller service, with exact same origin
/// object supplied by its caller. It must remain valid during this synchronous
/// loop, and return a buffer valid through copy or the next invocation.
/// No guest pointer or route can select a callback.
#[no_mangle]
pub unsafe extern "C" fn lyra_bridge_run_intake(b: &Bridge, callback: Option<Callback>) -> bool {
    let Some(callback) = callback else {
        return false;
    };
    b.ordinary_run(|line| b.ordinary_intake(line, callback).is_ok())
}

/// Same native intake used by direct host fixtures; the real wire loop
/// closes on malformed requests. No separate compatibility admission path.
#[no_mangle]
pub unsafe extern "C" fn lyra_bridge_ingest(
    b: &Bridge,
    data: *const u8,
    len: usize,
    callback: Option<Callback>,
) -> bool {
    let Some(callback) = callback else {
        return false;
    };
    if data.is_null() || len > MAX_REQUEST {
        return false;
    }
    b.ordinary_intake(slice::from_raw_parts(data, len), callback)
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_schema_canonical_and_duplicate_rejection() {
        let prefix = r#""id":"0123456789abcdef0123456789abcdef","project":"0123456789abcdef","parent":"fixture""#;
        for (fields, valid) in [
            (
                r#""kind":"shell-command","command":"make","cwd":"." "#,
                true,
            ),
            (
                r#""kind":"shell-command","command":"make","cwd":"a/../b""#,
                false,
            ),
            (
                r#""kind":"shell-command","command":"make","cwd":"","guestBuildReason":"local test""#,
                true,
            ),
            (
                r#""kind":"shell-command","command":"make","cwd":".","guestBuildReason":"  ""#,
                false,
            ),
            (
                r#""kind":"delegate","target":"lyra-qemu-a","provider":"codex/default","title":"Проверка 🙂","task":"review","sourceSubdir":"src""#,
                true,
            ),
            (
                r#""kind":"delegate","target":"lyra-qemu-a","provider":"codex/default","title":"a","task":"review","sourceSubdir":"../src""#,
                false,
            ),
            (
                r#""kind":"delegate-model","modelId":"0123456789abcdef0123456789abcdef","title":"Review","task":"review","sourceSubdir":".","thinkingOptionId":"high","isolate":true"#,
                true,
            ),
            (
                r#""kind":"delegate-model","modelId":"0123456789abcdef0123456789abcdef","title":"Review","task":"review","sourceSubdir":".","isolate":1"#,
                false,
            ),
            (
                r#""kind":"mcp-call","server":"fixture","tool":"read","arguments":{"opaque":1}"#,
                true,
            ),
            (
                r#""kind":"mcp-call","server":"fixture","tool":"read","arguments":{"opaque":{"x":1,"x":2}}"#,
                false,
            ),
            (r#""kind":"mcp-list","category":"skills","query":"q""#, true),
            (r#""kind":"mcp-list","category":null"#, false),
            (
                r#""kind":"port-forward","forward":{"action":"open","direction":"host_to_vm","source_port":1024,"listen_port":65535,"protocol":"tcp"}"#,
                true,
            ),
            (
                r#""kind":"port-forward","forward":{"action":"open","direction":"host_to_vm","source_port":6767,"listen_port":65535,"protocol":"tcp"}"#,
                false,
            ),
            (r#""kind":"dispatch-list""#, true),
            (r#""kind":"dispatch-children""#, true),
            (
                r#""kind":"dispatch-status","task":"0123456789abcdef0123456789abcdef""#,
                true,
            ),
            (
                r#""kind":"dispatch-cancel","task":"0123456789abcdef0123456789abcdef""#,
                true,
            ),
            (
                r#""kind":"dispatch-followup","task":"0123456789abcdef0123456789abcdef","prompt":"review""#,
                true,
            ),
            (
                r#""kind":"dispatch-archive","task":"0123456789abcdef0123456789abcdef""#,
                true,
            ),
            (
                r#""kind":"apply-changes","task":"0123456789abcdef0123456789abcdef""#,
                true,
            ),
            (r#""kind":"mcp-execute-auto""#, false),
            (r#""kind":"shell-prepare""#, false),
            (
                r#""kind":"dispatch-list","kind":"dispatch-children""#,
                false,
            ),
        ] {
            let raw = format!("{{{prefix},{fields}}}");
            assert_eq!(
                Object::parse(raw.as_bytes())
                    .and_then(|o| schema::validate(&o))
                    .is_some(),
                valid,
                "{fields}"
            );
        }
    }

    #[test]
    fn opaque_numbers_and_strings_never_roundtrip_through_float() {
        let giant = "9".repeat(400);
        let raw = format!(
            r#"{{"arguments":{{"big":{giant},"float":1.234567890123456789,"unicode":"\uD83D\uDE00"}}}}"#
        );
        let object = Object::parse(raw.as_bytes()).unwrap();
        assert_eq!(object.json(), raw);
        assert!(Object::parse(br#"{"arguments":[{"x":1,"x":2}]}"#).is_none());
        assert!(Object::parse(br#"{"arguments":{"x":NaN}}"#).is_none());
        assert!(Object::parse(br#"{"arguments":{"x":"\uD800"}}"#).is_none());
    }
}
