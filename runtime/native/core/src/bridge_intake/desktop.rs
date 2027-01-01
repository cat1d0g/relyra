//! Scope-specific owner desktop projection and atomic claim of the existing
//! pending bridge slot. The ordinary controller authenticates the desktop
//! session and resolves the approved project before using these methods.
//! No session issuance, permission decisions, new executor or second slot.
use super::{json::Object, schema};
use crate::bridge::{Bridge, Pending, Slot};
use serde_json::value::RawValue;
use std::{
    ffi::{c_char, CString},
    ptr, slice,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy)]
enum Scope {
    Lyra,
    Chat,
    Legacy,
}
impl Scope {
    fn from_wire(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Lyra),
            1 => Some(Self::Chat),
            2 => Some(Self::Legacy),
            _ => None,
        }
    }
    fn visible(self, kind: &str) -> bool {
        match self {
            Self::Lyra => matches!(
                kind,
                "delegate"
                    | "shell-command"
                    | "dispatch-followup"
                    | "dispatch-archive"
                    | "apply-changes"
                    | "port-forward"
                    | "mcp-call"
            ),
            Self::Chat => kind == "shell-command",
            Self::Legacy => kind.is_empty(),
        }
    }
    fn claimable(self, kind: &str) -> bool {
        self.visible(kind) && !(matches!(self, Self::Lyra) && kind == "shell-command")
    }
}
fn kind(record: &Object) -> Option<String> {
    if record.get("kind").is_none() {
        Some(String::new())
    } else {
        record.string("kind")
    }
}
fn record(p: &Pending) -> Option<Object> {
    let value = Object::parse(p.record.as_bytes())?;
    if value.string("approval")?.as_bytes() != p.token.as_bytes()
        || value.string("id")?.as_bytes() != p.id.as_bytes()
        || !value
            .string("approval")
            .is_some_and(|s| schema::hex(&s, 32))
        || !value.string("project").is_some_and(|s| schema::hex(&s, 16))
    {
        return None;
    }
    Some(value)
}
fn remaining(p: &Pending) -> Option<u64> {
    let left = p.deadline.checked_duration_since(Instant::now())?;
    (!left.is_zero()).then_some(left.as_millis() as u64)
}
fn ms_now() -> Option<u64> {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_millis(),
    )
    .ok()
}
fn out() -> Object {
    Object::parse(b"{}").expect("empty object")
}
fn copy(row: &mut Object, source: &Object, field: &str, target: &str) -> Option<()> {
    row.set(target, source.get(field)?.to_owned());
    Some(())
}
fn number(row: &mut Object, key: &str, value: u64) {
    row.set(
        key,
        RawValue::from_string(value.to_string()).expect("integer"),
    )
}
fn boolean(row: &mut Object, key: &str, value: bool) {
    row.set(
        key,
        RawValue::from_string(value.to_string()).expect("boolean"),
    )
}

fn card(
    scope: Scope,
    request: &Object,
    vm: &str,
    display: &RawValue,
    expires: u64,
) -> Option<Object> {
    let kind = kind(request)?;
    if !scope.visible(&kind) {
        return None;
    }
    let mut row = out();
    match scope {
        Scope::Legacy => {
            row.set_str("vm", vm);
            row.set("root", display.to_owned());
            copy(&mut row, request, "approval", "id")?;
            copy(&mut row, request, "cwd", "cwd")?;
            copy(&mut row, request, "command", "command")?;
        }
        Scope::Chat => {
            row.set_str("kind", "shell");
            row.set_str("vm", vm);
            copy(&mut row, request, "parent", "parent")?;
            copy(&mut row, request, "serverId", "hostId")?;
            copy(&mut row, request, "approval", "id")?;
            copy(&mut row, request, "id", "requestId")?;
            row.set("project", display.to_owned());
            copy(&mut row, request, "cwd", "cwd")?;
            copy(&mut row, request, "command", "command")?;
            row.set_str("title", "Команда на Mac");
            row.set_str("task", "");
            number(&mut row, "expiresAt", expires);
            if request.get("guestBuildReason").is_some() {
                row.set_str("title", "[ИСКЛЮЧЕНИЕ ИЗ ТРЕБОВАНИЙ ОКРУЖЕНИЯ]");
                copy(&mut row, request, "guestBuildReason", "guestBuildReason")?;
            }
        }
        Scope::Lyra => {
            if kind != "delegate" {
                row.set_str(
                    "kind",
                    match kind.as_str() {
                        "shell-command" => "shell-link",
                        "dispatch-followup" | "dispatch-archive" => "child",
                        "apply-changes" => "apply",
                        "port-forward" => "port",
                        "mcp-call" => "mcp",
                        _ => return None,
                    },
                )
            }
            row.set_str("vm", vm);
            copy(&mut row, request, "parent", "parent")?;
            if kind == "shell-command" {
                // A navigation hint only. No shell command, approval token,
                // cwd or other private shell data crosses the Lyra scope.
                copy(&mut row, request, "serverId", "hostId")?;
                copy(&mut row, request, "id", "id")?;
            } else {
                copy(&mut row, request, "approval", "id")?
            }
            row.set("project", display.to_owned());
            match kind.as_str() {
                "delegate" => {
                    copy(&mut row, request, "target", "target")?;
                    copy(&mut row, request, "provider", "provider")?;
                    if request.get("thinkingOptionId").is_some() {
                        copy(&mut row, request, "thinkingOptionId", "thinkingOptionId")?
                    }
                    copy(&mut row, request, "title", "title")?;
                    copy(&mut row, request, "task", "task")?;
                    boolean(
                        &mut row,
                        "isolate",
                        request.bool("isolate").unwrap_or(false),
                    );
                }
                "shell-command" => {
                    row.set_str("title", "Подключить подтверждения Shell");
                    row.set_str("task", "");
                }
                "dispatch-followup" | "dispatch-archive" => {
                    let prepared = request.object("prepared")?;
                    let follow = kind == "dispatch-followup";
                    row.set_str(
                        "title",
                        if follow {
                            "Продолжить работу субагента"
                        } else {
                            "Архивировать чат субагента"
                        },
                    );
                    copy(&mut row, &prepared, "target", "target")?;
                    copy(&mut row, &prepared, "provider", "provider")?;
                    let detail = if follow {
                        request.string("prompt")?
                    } else {
                        "Рабочая копия сохранится. Если параллельно запустить чат вручную, архивирование может прервать его работу.".into()
                    };
                    row.set_str(
                        "task",
                        &format!("Задача {}\n{detail}", request.string("task")?),
                    );
                }
                "apply-changes" => {
                    let prepared = request.object("prepared")?;
                    let files: Vec<String> =
                        serde_json::from_str(prepared.get("files")?.get()).ok()?;
                    let preview = if prepared.get("preview").is_some() {
                        prepared.string("preview")?
                    } else {
                        String::new()
                    };
                    row.set_str("title", "Применить изменения субагента");
                    row.set_str(
                        "task",
                        &format!("Файлы: {}\n{}\n\n{preview}", files.len(), files.join("\n")),
                    );
                }
                "port-forward" => {
                    let args = request.object("forward")?;
                    let (source, destination) =
                        if args.string("direction")?.as_str() == "host_to_vm" {
                            ("Хост", "VM")
                        } else {
                            ("VM", "Хост")
                        };
                    let protocol = if args.string("protocol")?.as_str() == "http" {
                        "HTTP (фильтр текста, только GET/HEAD)"
                    } else {
                        "TCP (сырые данные, без фильтрации)"
                    };
                    row.set_str("title", "Проброс порта");
                    row.set_str("task",&format!("{source} 127.0.0.1:{} → {destination} 127.0.0.1:{} · {protocol} · 1 час",args.int("source_port")?,args.int("listen_port")?));
                }
                "mcp-call" => {
                    let preview = request.object("prepared")?.object("preview")?;
                    copy(&mut row, &preview, "server", "server")?;
                    copy(&mut row, &preview, "tool", "tool")?;
                    // Only the already-prepared owner preview is included.
                    // Python keeps its existing exact JSON indent formatting.
                    copy(&mut row, &preview, "arguments", "arguments")?;
                    copy(&mut row, &preview, "tool", "title")?;
                    if preview.get("scopeNotice").is_some() {
                        copy(&mut row, &preview, "scopeNotice", "task")?
                    } else {
                        row.set_str("task", "Вызов инструмента на хосте")
                    }
                }
                _ => return None,
            }
            number(&mut row, "expiresAt", expires);
        }
    }
    Some(row)
}
fn c_json(value: Object) -> Option<CString> {
    CString::new(value.json()).ok()
}

impl Bridge {
    fn desktop_hint(&self, scope: Scope) -> Option<CString> {
        self.ordinary_expire();
        let slot = self.slot.lock().ok()?;
        let Slot::Waiting(p) = &*slot else {
            return None;
        };
        remaining(p)?;
        let request = record(p)?;
        if !scope.visible(&kind(&request)?) {
            return None;
        }
        // Trusted controller only; the rendered scope never receives this
        // internal ticket for a Lyra shell navigation hint.
        let mut hint = out();
        copy(&mut hint, &request, "project", "project")?;
        copy(&mut hint, &request, "approval", "approval")?;
        c_json(hint)
    }
    fn desktop_card(&self, scope: Scope, payload: &Object) -> Option<CString> {
        if !payload.fields(&["approval", "project", "vm", "displayPath"], &[]) {
            return None;
        }
        self.ordinary_expire();
        let slot = self.slot.lock().ok()?;
        let Slot::Waiting(p) = &*slot else {
            return None;
        };
        let expires = ms_now()?.saturating_add(remaining(p)?);
        let request = record(p)?;
        // Project lookup may have taken time. Revalidate exact pending
        // approval AND project against the still-live native slot.
        if payload.string("approval")? != request.string("approval")?
            || payload.string("project")? != request.string("project")?
        {
            return None;
        }
        c_json(card(
            scope,
            &request,
            &payload.string("vm")?,
            payload
                .get("displayPath")
                .filter(|raw| raw.get().starts_with('"'))?,
            expires,
        )?)
    }
    fn desktop_match(
        &self,
        scope: Scope,
        query: &Object,
        claim: bool,
        status: &mut u8,
    ) -> Option<CString> {
        *status = 0;
        // The authenticated controller supplies only decision selectors;
        // toolchain/MCP standing-approval state remains its existing policy.
        let fields = match scope {
            Scope::Lyra => query.fields(&["id", "parent", "choice"], &[]),
            Scope::Chat => query.fields(&["id", "parent", "hostId"], &["choice"]),
            Scope::Legacy => query.fields(&["id", "choice"], &[]),
        };
        if !fields {
            *status = 2;
            return None;
        }
        let token = query.string("id")?;
        if !schema::hex(&token, 32) {
            return None;
        }
        self.ordinary_expire();
        let mut slot = self.slot.lock().ok()?;
        let Slot::Waiting(p) = &*slot else {
            return None;
        };
        remaining(p)?;
        if p.token.as_bytes() != token.as_bytes() {
            return None;
        }
        let request = record(p)?;
        let kind = kind(&request)?;
        if !scope.claimable(&kind) {
            return None;
        }
        if matches!(scope, Scope::Lyra | Scope::Chat)
            && query.string("parent")? != request.string("parent")?
        {
            return None;
        }
        if matches!(scope, Scope::Chat) && query.string("hostId")? != request.string("serverId")? {
            return None;
        }
        let choice = query.string("choice");
        if query.get("choice").is_some() && choice.is_none() {
            *status = 2;
            return None;
        }
        match scope {
            Scope::Lyra => {
                if !matches!(choice.as_deref(), Some("allow" | "deny" | "always")) {
                    *status = 2;
                    return None;
                }
                if choice.as_deref() == Some("always") && kind != "mcp-call" {
                    *status = 3;
                    return None;
                }
            }
            Scope::Chat => {
                if let Some(choice) = choice.as_deref() {
                    if !matches!(
                        choice,
                        "allow" | "deny" | "guest-build" | "toolchain-once" | "toolchain-save"
                    ) || (request.get("guestBuildReason").is_some()
                        && !matches!(choice, "guest-build" | "deny"))
                        || (request.get("guestBuildReason").is_none() && choice == "guest-build")
                    {
                        *status = 2;
                        return None;
                    }
                } else if claim {
                    *status = 2;
                    return None;
                }
            }
            Scope::Legacy => {
                if !matches!(choice.as_deref(), Some("allow" | "deny")) {
                    *status = 2;
                    return None;
                }
            }
        }
        // Scope, parent, serverId, ticket, kind and choice were matched
        // against the same immutable Waiting slot. Deadline wins even when
        // parsing a large prepared preview takes time. Claim atomically once.
        remaining(p)?;
        if claim {
            if let Slot::Waiting(p) = std::mem::replace(&mut *slot, Slot::Idle) {
                *slot = Slot::Active(p.id);
                *status = 1;
                return Some(p.record);
            }
            return None;
        }
        *status = 1;
        Some(p.record.clone())
    }
}
fn raw(value: Option<CString>) -> *mut c_char {
    value.map_or(ptr::null_mut(), CString::into_raw)
}
unsafe fn payload(data: *const u8, len: usize) -> Option<Object> {
    if data.is_null() || len > 16 * 1024 {
        return None;
    }
    Object::parse(slice::from_raw_parts(data, len))
}
#[no_mangle]
pub extern "C" fn lyra_bridge_desktop_hint(b: &Bridge, scope: u8) -> *mut c_char {
    raw(Scope::from_wire(scope).and_then(|s| b.desktop_hint(s)))
}
#[no_mangle]
pub unsafe extern "C" fn lyra_bridge_desktop_card(
    b: &Bridge,
    scope: u8,
    data: *const u8,
    len: usize,
) -> *mut c_char {
    raw(Scope::from_wire(scope).and_then(|s| {
        if data.is_null() || len > 16 * 1024 {
            return None;
        }
        // Trusted owner display metadata may have a POSIX surrogateescape
        // parent directory. Retain the exact selected JSON string bytes;
        // every other selector is parsed/validated as an ordinary string.
        let p: Object = serde_json::from_slice(slice::from_raw_parts(data, len)).ok()?;
        b.desktop_card(s, &p)
    }))
}
#[no_mangle]
pub unsafe extern "C" fn lyra_bridge_desktop_match(
    b: &Bridge,
    scope: u8,
    data: *const u8,
    len: usize,
    claim: u8,
    status: &mut u8,
) -> *mut c_char {
    *status = 2;
    if claim > 1 {
        return ptr::null_mut();
    }
    raw(Scope::from_wire(scope)
        .and_then(|s| payload(data, len).and_then(|p| b.desktop_match(s, &p, claim != 0, status))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{ffi::CStr, os::unix::net::UnixStream};
    const ID: &CStr = c"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const TOKEN: &CStr = c"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const SHELL:&CStr=c"{\"id\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"approval\":\"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\",\"project\":\"cccccccccccccccc\",\"kind\":\"shell-command\",\"parent\":\"parent\",\"serverId\":\"server\",\"command\":\"private command\",\"cwd\":\"private cwd\"}";
    fn bridge() -> (Bridge, UnixStream) {
        let (a, b) = UnixStream::pair().unwrap();
        (Bridge::from_owner_stream(a).unwrap(), b)
    }
    fn query(raw: &str) -> Object {
        Object::parse(raw.as_bytes()).unwrap()
    }
    fn parse(value: CString) -> serde_json::Value {
        serde_json::from_slice(value.as_bytes()).unwrap()
    }

    #[test]
    fn exact_card_scope_and_project_ticket_revalidation() {
        let (bridge, _peer) = bridge();
        assert!(bridge.owner_offer(ID, TOKEN, SHELL));
        assert!(bridge.desktop_hint(Scope::Legacy).is_none());
        let hint = parse(bridge.desktop_hint(Scope::Lyra).unwrap());
        assert_eq!(
            hint,
            serde_json::json!({"project":"cccccccccccccccc","approval":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"})
        );
        let payload = query(
            r#"{"project":"cccccccccccccccc","approval":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","vm":"lyra-qemu-fixture","displayPath":"/fixture"}"#,
        );
        let lyra = parse(bridge.desktop_card(Scope::Lyra, &payload).unwrap());
        assert_eq!(lyra["kind"], "shell-link");
        assert_eq!(lyra["id"], "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
        assert!(lyra.get("command").is_none());
        assert!(lyra.get("cwd").is_none());
        assert!(!lyra
            .to_string()
            .contains("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"));
        let shell = parse(bridge.desktop_card(Scope::Chat, &payload).unwrap());
        assert_eq!(shell["id"], "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb");
        assert_eq!(shell["command"], "private command");
        let mut stale = payload.clone();
        stale.set_str("project", "dddddddddddddddd");
        assert!(bridge.desktop_card(Scope::Chat, &stale).is_none());
        stale = payload.clone();
        stale.set_str("approval", "dddddddddddddddddddddddddddddddd");
        assert!(bridge.desktop_card(Scope::Lyra, &stale).is_none());
        // Owner filesystem display paths may retain surrogateescape bytes.
        let raw=br#"{"project":"cccccccccccccccc","approval":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","vm":"lyra-qemu-fixture","displayPath":"/fixture/\udcff"}"#;
        let row = unsafe { lyra_bridge_desktop_card(&bridge, 1, raw.as_ptr(), raw.len()) };
        assert!(!row.is_null());
        let row = unsafe { CString::from_raw(row) };
        assert!(row.to_str().unwrap().contains(r#"/fixture/\udcff"#));
    }

    #[test]
    fn stale_deadline_never_claims_or_projects() {
        let (bridge, _peer) = bridge();
        assert!(bridge.owner_offer(ID, TOKEN, SHELL));
        if let Slot::Waiting(ref mut p) = *bridge.slot.lock().unwrap() {
            p.deadline = Instant::now()
        }
        let mut status = 9;
        let correct = query(
            r#"{"id":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","parent":"parent","hostId":"server","choice":"allow"}"#,
        );
        assert!(bridge
            .desktop_match(Scope::Chat, &correct, true, &mut status)
            .is_none());
        assert_eq!(status, 0);
        assert!(bridge.desktop_hint(Scope::Chat).is_none());
        assert_eq!(bridge.owner_state(), crate::bridge::OwnerBridgeState::Idle);
    }

    #[test]
    fn scoped_match_is_atomic_and_never_uses_link_id_as_ticket() {
        let (bridge, _peer) = bridge();
        assert!(bridge.owner_offer(ID, TOKEN, SHELL));
        let mut status = 9;
        let lyra = query(
            r#"{"id":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","parent":"parent","choice":"allow"}"#,
        );
        assert!(bridge
            .desktop_match(Scope::Lyra, &lyra, true, &mut status)
            .is_none());
        assert_eq!(status, 0);
        let correct = query(
            r#"{"id":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","parent":"parent","hostId":"server","choice":"allow"}"#,
        );
        for (field, wrong) in [
            ("id", "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
            ("parent", "other"),
            ("hostId", "other"),
        ] {
            let mut q = correct.clone();
            q.set_str(field, wrong);
            assert!(bridge
                .desktop_match(Scope::Chat, &q, true, &mut status)
                .is_none());
            assert_eq!(status, 0);
        }
        let mut invalid = correct.clone();
        invalid.set_str("choice", "guest-build");
        assert!(bridge
            .desktop_match(Scope::Chat, &invalid, true, &mut status)
            .is_none());
        assert_eq!(status, 2);
        assert!(bridge
            .desktop_match(Scope::Chat, &correct, false, &mut status)
            .is_some());
        assert_eq!(status, 1);
        assert!(bridge
            .desktop_match(Scope::Chat, &correct, true, &mut status)
            .is_some());
        assert_eq!(status, 1);
        assert!(bridge
            .desktop_match(Scope::Chat, &correct, true, &mut status)
            .is_none());
        assert_eq!(status, 0);
        assert!(bridge.desktop_hint(Scope::Chat).is_none());
    }
}
