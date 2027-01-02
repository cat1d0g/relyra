//! Loopback-only Rust owner. No desktop, worker or guest operation dispatch.
#[path = "dispatch_http.rs"]
mod dispatch_http;
#[path = "privacy_ip.rs"]
mod privacy_ip;
#[path = "shell_proposal_http.rs"]
mod shell_proposal_http;
use crate::desktop_authority::{
    BrowserHeaders, LocalGate, OwnerPermit,
    console_input::InputRequest,
    folder_picker::{ChoiceRequest, FolderPicker, PickerMode},
};
use crate::{
    error::{Error, Result},
    owner::local::LocalOwner,
    strict_json,
};
use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    Request, Response,
    body::Incoming,
    header::{self, HeaderValue},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use serde_json::{Value, json};
use std::{
    convert::Infallible,
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{net::TcpListener, sync::Semaphore, time::timeout};

type Reply = Response<Full<Bytes>>;
const CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'";
const ORIGIN_ERROR: &str = "Invalid request origin";

struct Owner {
    stops: crate::owner::local::Stops,
    runtime: Mutex<LocalOwner>,
    gate: LocalGate,
    assets: PathBuf,
    owner: String,
    browser: String,
    picker: FolderPicker,
    base_preparation: Mutex<()>,
    base_cancel: std::sync::atomic::AtomicBool,
}
impl Owner {
    fn lock(&self) -> Result<std::sync::MutexGuard<'_, LocalOwner>> {
        self.runtime
            .lock()
            .map_err(|_| Error::State("Owner unavailable"))
    }
    fn execute(&self, data: Value, permit: OwnerPermit) -> Result<Reply> {
        let reply = match data["operation"].as_str().ok_or(Error::Invalid)? {
            "host-command-stop" => self.stops.request(data, permit)?,
            "global-filter-public-ip" => {
                if data["name"] != "" || data["confirm"] != true
                    || data["regions"] != json!(["EU","RU"])
                    || data.as_object().is_none_or(|o| o.len() != 4) {
                    return Err(Error::Invalid);
                }
                self.lock()?.setup_root()?;
                let addresses = privacy_ip::lookup()?;
                self.lock()?.setup_root()?;
                addresses
            }
            "onboarding-status" => {
                if data["name"] != "" || data.as_object().is_none_or(|o| o.len() != 2) { return Err(Error::Invalid); }
                let _lease = self.base_preparation.try_lock().map_err(|_| Error::Project("Setup preparation already running"))?;
                let root = self.lock()?.setup_root()?;
                let target = lyra_runtime_core::HostTarget::current().map_err(Error::Project)?;
                let qemu = crate::binary(&target).is_ok();
                let image_tool = crate::disk_provision::tool().is_ok();
                let ssh = Path::new("/usr/bin/ssh").is_file() && Path::new("/usr/bin/ssh-keygen").is_file();
                json!({"qemu":qemu,"image_tool":image_tool,"ssh":ssh,
                    "curl":Path::new("/usr/bin/curl").is_file(),
                    "ubuntu":crate::release_bundle::guest_pack::setup_status(&root)?,
                    "paseo":crate::release_bundle::paseo_pack::setup_status(&root)?})
            }
            "paseo-cache-prepare" => {
                let _lease = self.base_preparation.try_lock().map_err(|_| Error::Project("Setup preparation already running"))?;
                let plan = self.lock()?.prepare_paseo(data, permit)?;
                plan.run(&self.base_cancel)?
            }
            "qemu-base-prepare" => {
                let _lease = self.base_preparation.try_lock().map_err(|_| Error::Project("Ubuntu image preparation already running"))?;
                let plan = self.lock()?.prepare_guest_base(data, permit)?;
                plan.run(&self.base_cancel)?
            }
            "choose" => {
                let request = ChoiceRequest::parse(&data)?;
                self.lock()?.verify_project_access()?;
                let choice = self.picker.choose(request, permit)?;
                self.lock()?.verify_project_access()?;
                choice.into_json()
            }
            "build-plan" => {
                let request = crate::owner::build_plan::Request::parse(data)?;
                let prepared = self.lock()?.prepare_build(request, &permit)?;
                let selected = self.picker.choose_build_toolchain(&permit)?;
                self.lock()?.finish_build_plan(prepared, selected, permit)?
            }
            "preview-share" => {
                let preview = self.lock()?.prepare_preview(data, permit)?;
                return Ok(response(200, preview.scan()?, "application/json"));
            }
            "qemu-console-input" => {
                let request = InputRequest::parse(&data)?;
                let ticket = self.lock()?.input(request, &permit)?;
                ticket.send()?;
                json!({"ok":true})
            }
            op if crate::owner::clean_catalog::CleanSkills::accepts(op) => {
                let pending = self.lock()?.skill_operation(data, permit)?;
                pending.finish()?
            }
            _ => self.lock()?.operation(data, permit)?,
        };
        Ok(json_reply(200, reply))
    }
}
fn response(code: u16, body: impl Into<Bytes>, kind: &str) -> Reply {
    let body = body.into();
    Response::builder()
        .status(code)
        .header(header::CONTENT_TYPE, kind)
        .header(header::CONTENT_LENGTH, body.len().to_string())
        .header(header::CACHE_CONTROL, "no-store")
        .header("X-Content-Type-Options", "nosniff")
        .header("Content-Security-Policy", CSP)
        .body(Full::new(body))
        .unwrap()
}
fn json_reply(code: u16, value: Value) -> Reply {
    response(
        code,
        serde_json::to_vec(&value).expect("JSON response"),
        "application/json",
    )
}
fn error(code: u16, message: &str) -> Reply {
    json_reply(code, json!({"error":message}))
}
fn asset(path: &str) -> Option<(&'static str, &'static str)> {
    Some(match path {
        "/" => ("index.html", "text/html; charset=utf-8"),
        "/xterm.js" => ("vendor/xterm.js", "text/javascript; charset=utf-8"),
        "/addon-fit.js" => ("vendor/addon-fit.js", "text/javascript; charset=utf-8"),
        "/xterm.css" => ("vendor/xterm.css", "text/css; charset=utf-8"),
        "/app.js" => ("app.js", "text/javascript; charset=utf-8"),
        "/style.css" => ("style.css", "text/css; charset=utf-8"),
        _ => return None,
    })
}
fn inject(bytes: &[u8], token: &str) -> Vec<u8> {
    let needle = b"__RUNTIME_TOKEN__";
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(offset) = bytes[at..].windows(needle.len()).position(|v| v == needle) {
        out.extend_from_slice(&bytes[at..at + offset]);
        out.extend_from_slice(token.as_bytes());
        at += offset + needle.len();
    }
    out.extend_from_slice(&bytes[at..]);
    out
}
#[cfg(unix)]
fn unambiguous_project_request(uri: &hyper::Uri, headers: &hyper::HeaderMap) -> bool {
    uri.scheme().is_none()
        && uri.authority().is_none()
        && uri
            .path_and_query()
            .is_some_and(|target| target.as_str() == "/api/project")
        && ["host", "origin", "x-lyra-token", "x-lyra-owner"]
            .iter()
            .all(|&name| headers.get_all(name).iter().count() == 1)
}

// Dedicated narrow paired endpoint; unlike browser Owner API this accepts no
// owner/browser header, no Origin, and only the exact path on loopback.
async fn paseo_approval_handler(owner: Arc<Owner>, req: Request<Incoming>) -> Reply {
    let h = req.headers();
    let get = |name: &str| h.get(name).map(HeaderValue::as_bytes);
    if !cfg!(target_os = "macos")
        || req.method() != hyper::Method::POST
        || req.uri().scheme().is_some()
        || req.uri().authority().is_some()
        || !req
            .uri()
            .path_and_query()
            .is_some_and(|p| p.as_str() == "/api/paseo-approval")
        || !["host", "content-type", "content-length", "x-lyra-paseo"]
            .iter()
            .all(|&k| h.get_all(k).iter().count() == 1)
        || !owner.gate.trusted_host(get("host"))
        || get("content-type") != Some(b"application/json".as_slice())
        || h.contains_key("origin")
        || h.contains_key("x-lyra-owner")
        || h.contains_key("x-lyra-token")
        || h.contains_key(header::TRANSFER_ENCODING)
    {
        return error(403, "Paseo approval denied");
    }
    let Some(key) = h
        .get("x-lyra-paseo")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
    else {
        return error(403, "Paseo approval denied");
    };
    if ![32, 64].contains(&key.len()) || !crate::projects::hex_lower(&key, key.len(), key.len()) {
        return error(403, "Paseo approval denied");
    }
    let size = h
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok());
    if !size.is_some_and(|n| n > 0 && n <= 4096) {
        return error(400, "Invalid body length");
    }
    let bytes = match timeout(
        Duration::from_secs(10),
        Limited::new(req.into_body(), 4096).collect(),
    )
    .await
    {
        Ok(Ok(value)) => value.to_bytes(),
        _ => return error(400, "Invalid approval body"),
    };
    if Some(bytes.len()) != size {
        return error(400, "Invalid approval body");
    }
    let data = match strict_json::parse(&bytes) {
        Ok(v) if v.is_object() => v,
        _ => return error(400, "Invalid approval body"),
    };
    match tokio::task::spawn_blocking(move || owner.lock()?.paseo_approval_rpc(&key, data)).await {
        Ok(Ok(v)) => json_reply(200, v),
        Ok(Err(e)) => error(
            e.http_status(),
            if matches!(e, Error::State(_)) {
                "Owner state unavailable"
            } else {
                e.message()
            },
        ),
        Err(_) => error(503, "Approval unavailable"),
    }
}
async fn handler(owner: Arc<Owner>, req: Request<Incoming>) -> Reply {
    let h = req.headers();
    let get = |name: &str| h.get(name).map(HeaderValue::as_bytes);
    if h.get_all("host").iter().count() != 1 || !owner.gate.trusted_host(get("host")) {
        return error(403, ORIGIN_ERROR);
    }
    if req.method() == hyper::Method::GET {
        let path = req.uri().path();
        let Some((file, mime)) = asset(path) else {
            return error(404, "Not found");
        };
        return match fs::read(owner.assets.join(file)) {
            Ok(raw) => response(
                200,
                if path == "/" {
                    inject(&raw, &owner.browser)
                } else {
                    raw
                },
                mime,
            ),
            Err(_) => error(404, "Not found"),
        };
    }
    if req.uri().path() == "/api/paseo-approval" {
        return paseo_approval_handler(owner, req).await;
    }
    if req.method() != hyper::Method::POST || !unambiguous_project_request(req.uri(), h) {
        return error(403, ORIGIN_ERROR);
    }
    let Some(permit) = owner.gate.owner(
        req.uri().path(),
        &BrowserHeaders {
            host: get("host"),
            origin: get("origin"),
            browser: get("x-lyra-token"),
            owner: get("x-lyra-owner"),
        },
        owner.browser.as_bytes(),
        owner.owner.as_bytes(),
    ) else {
        return error(403, ORIGIN_ERROR);
    };
    let limit = owner.gate.browser_body_limit(req.uri().path());
    let size = h
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok());
    if !size.is_some_and(|n| n > 0 && n <= limit) || h.contains_key(header::TRANSFER_ENCODING) {
        return error(400, "Invalid body length");
    }
    let bytes = match timeout(
        Duration::from_secs(15),
        Limited::new(req.into_body(), limit).collect(),
    )
    .await
    {
        Ok(Ok(value)) => value.to_bytes(),
        _ => return error(400, "Проверьте параметры операции"),
    };
    if Some(bytes.len()) != size {
        return error(400, "Проверьте параметры операции");
    }
    let data = match strict_json::parse(&bytes) {
        Ok(value) if value.is_object() => value,
        _ => return error(400, "Проверьте параметры операции"),
    };

    match tokio::task::spawn_blocking(move || owner.execute(data, permit)).await {
        Ok(Ok(reply)) => reply,
        Ok(Err(e)) => error(
            e.http_status(),
            if matches!(e, Error::State(_)) {
                "Owner state unavailable"
            } else {
                e.message()
            },
        ),
        Err(_) => error(503, "Operation unavailable"),
    }
}
fn token() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes).map_err(|_| Error::State("Owner token unavailable"))?;
    Ok(crate::hex(&bytes))
}
async fn shutdown() {
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("SIGTERM");
        tokio::select! {_ = tokio::signal::ctrl_c()=>{},_ = term.recv()=>{}}
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
#[cfg(unix)]
async fn skills_handler(
    owner: Arc<Owner>,
    bridge: Arc<crate::skills_bridge::Bridge>,
    peer: u32,
    req: Request<Incoming>,
) -> Reply {
    use crate::skills_bridge::{self, BODY_LIMIT};
    let h = req.headers();
    let exact = |name| h.get_all(name).iter().count() == 1;
    let get = |name| h.get(name).map(HeaderValue::as_bytes);
    if req.method() != hyper::Method::POST
        || req.uri().scheme().is_some()
        || req.uri().authority().is_some()
        || !req
            .uri()
            .path_and_query()
            .is_some_and(|p| p.as_str() == "/api/skills")
        || !["host", "content-type", "content-length", "x-lyra-skills"]
            .iter()
            .all(|&k| exact(k))
        || get("host") != Some(b"localhost".as_slice())
        || get("content-type") != Some(b"application/json".as_slice())
        || h.contains_key("origin")
        || h.contains_key("x-lyra-mcp")
        || h.contains_key("x-lyra-owner")
        || h.contains_key("x-lyra-token")
        || h.contains_key("x-lyra-dispatch")
        || h.contains_key("x-lyra-shell-proposal")
        || h.contains_key("x-lyra-shell")
        || h.contains_key(header::TRANSFER_ENCODING)
    {
        return error(403, "Skills request denied");
    }
    let supplied = get("x-lyra-skills").unwrap_or_default().to_vec();
    if bridge.authorize(&supplied, peer).is_err() {
        return error(403, "Skills request denied");
    }
    let size = h
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok());
    if !size.is_some_and(|n| n > 0 && n <= BODY_LIMIT) {
        return error(400, "Invalid body length");
    }
    let bytes = match timeout(
        Duration::from_secs(15),
        Limited::new(req.into_body(), BODY_LIMIT).collect(),
    )
    .await
    {
        Ok(Ok(value)) => value.to_bytes(),
        _ => return error(400, "Invalid body length"),
    };
    if Some(bytes.len()) != size {
        return error(400, "Invalid body length");
    }
    let data = match skills_bridge::parse(&bytes) {
        Ok(data) => data,
        Err(_) => return error(400, "Invalid skills operation"),
    };
    match tokio::task::spawn_blocking(move || {
        let pending = match data {
            skills_bridge::SkillOperation::PickImport { kind } => {
                let permit = bridge.authorize(&supplied, peer)?;
                // Never hold the owner lock across the GUI wait.
                let selected = owner.picker.choose_skill(kind, permit)?;
                let mut local = owner.lock()?;
                let permit = bridge.authorize(&supplied, peer)?;
                local.bridge_skill_import(selected, permit)?
            }
            data => {
                let mut local = owner.lock()?;
                let permit = bridge.authorize(&supplied, peer)?;
                local.bridge_skill_operation(data, permit)?
            }
        };
        pending.finish()
    })
    .await
    {
        Ok(Ok(value)) => {
            if serde_json::to_vec(&value).is_ok_and(|raw| raw.len() <= 1024 * 1024) {
                json_reply(200, value)
            } else {
                error(503, "Skills response unavailable")
            }
        }
        Ok(Err(e)) => {
            if let Some((code, message)) =
                crate::desktop_authority::folder_picker::skill_picker_error(&e)
            {
                error(code, message)
            } else {
                error(e.http_status(), "Skills operation unavailable")
            }
        }
        Err(_) => error(503, "Skills operation unavailable"),
    }
}

#[cfg(unix)]
async fn mcp_handler(
    owner: Arc<Owner>,
    bridge: Arc<crate::skills_bridge::Bridge>,
    peer: u32,
    req: Request<Incoming>,
) -> Reply {
    use crate::skills_bridge::{self, BODY_LIMIT};
    let h = req.headers();
    let exact = |name| h.get_all(name).iter().count() == 1;
    let get = |name| h.get(name).map(HeaderValue::as_bytes);
    if req.method() != hyper::Method::POST
        || req.uri().scheme().is_some()
        || req.uri().authority().is_some()
        || !req
            .uri()
            .path_and_query()
            .is_some_and(|p| p.as_str() == "/api/mcp-catalog")
        || !["host", "content-type", "content-length", "x-lyra-mcp"]
            .iter()
            .all(|&k| exact(k))
        || get("host") != Some(b"localhost".as_slice())
        || get("content-type") != Some(b"application/json".as_slice())
        || h.contains_key("origin")
        || h.contains_key("x-lyra-skills")
        || h.contains_key("x-lyra-owner")
        || h.contains_key("x-lyra-token")
        || h.contains_key("x-lyra-dispatch")
        || h.contains_key("x-lyra-shell-proposal")
        || h.contains_key("x-lyra-shell")
        || h.contains_key(header::TRANSFER_ENCODING)
    {
        return error(403, "MCP catalog request denied");
    }
    let supplied = get("x-lyra-mcp").unwrap_or_default().to_vec();
    if bridge.authorize_mcp(&supplied, peer).is_err() {
        return error(403, "MCP catalog request denied");
    }
    let size = h
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok());
    if !size.is_some_and(|n| n > 0 && n <= BODY_LIMIT) {
        return error(400, "Invalid body length");
    }
    let bytes = match timeout(
        Duration::from_secs(15),
        Limited::new(req.into_body(), BODY_LIMIT).collect(),
    )
    .await
    {
        Ok(Ok(value)) => value.to_bytes(),
        _ => return error(400, "Invalid body length"),
    };
    if Some(bytes.len()) != size {
        return error(400, "Invalid body length");
    }
    let data = match skills_bridge::parse_mcp(&bytes) {
        Ok(data) => data,
        Err(_) => return error(400, "Invalid MCP catalog operation"),
    };
    match tokio::task::spawn_blocking(move || match data {
        skills_bridge::McpOperation::PickRegister { expected_revision } => {
            let permit = bridge.authorize_mcp(&supplied, peer)?;
            let selected = owner.picker.choose_mcp_manifest(permit)?;
            let mut local = owner.lock()?;
            let permit = bridge.authorize_mcp(&supplied, peer)?;
            local.mcp_register(expected_revision, selected, permit)
        }
        data => {
            let mut local = owner.lock()?;
            let permit = bridge.authorize_mcp(&supplied, peer)?;
            local.mcp_operation(data, permit)
        }
    })
    .await
    {
        Ok(Ok(value)) => {
            if serde_json::to_vec(&value).is_ok_and(|raw| raw.len() <= 1024 * 1024) {
                json_reply(200, value)
            } else {
                error(503, "MCP catalog response unavailable")
            }
        }
        Ok(Err(e)) => {
            if let Some((code, message)) =
                crate::desktop_authority::folder_picker::skill_picker_error(&e)
            {
                error(code, message)
            } else {
                error(e.http_status(), "MCP catalog operation unavailable")
            }
        }
        Err(_) => error(503, "MCP catalog operation unavailable"),
    }
}

pub async fn serve_local(
    root: &Path,
    source: &Path,
    home: &Path,
    protected: &Path,
    assets: PathBuf,
    port: u16,
    mut lease: crate::launcher_supervisor::OwnerLease,
) -> Result<()> {
    let (scope, package) = crate::launcher_supervisor::local::validate_current(
        root, source, home, protected, &assets,
    )?;
    if lease.lost()? {
        return Err(Error::State("Supervisor unavailable"));
    }
    let trust = crate::skills_bridge::TrustDirectory::from_env(root, source, home, protected)?;
    let mcp_trust =
        crate::skills_bridge::TrustDirectory::mcp_from_env(root, source, home, protected)?;
    if let (Some(skills), Some(mcp)) = (&trust, &mcp_trust) {
        if crate::state::overlap(skills.path(), mcp.path())? {
            return Err(Error::UnsafeDirectory);
        }
    }
    let dispatch_trust =
        crate::skills_bridge::TrustDirectory::dispatch_from_env(root, source, home, protected)?;
    if let Some(dispatch) = &dispatch_trust {
        for other in [&trust, &mcp_trust].into_iter().flatten() {
            if crate::state::overlap(dispatch.path(), other.path())? {
                return Err(Error::UnsafeDirectory);
            }
        }
    }
    let shell_proposal_trust = crate::skills_bridge::TrustDirectory::shell_proposal_from_env(
        root, source, home, protected,
    )?;
    if let Some(proposal) = &shell_proposal_trust {
        for other in [&trust, &mcp_trust, &dispatch_trust].into_iter().flatten() {
            if crate::state::overlap(proposal.path(), other.path())? {
                return Err(Error::UnsafeDirectory);
            }
        }
    }
    let (_, mut runtime) = LocalOwner::open(
        root,
        source,
        home,
        protected,
        &assets,
        scope,
        package.reviewed_mounts()?,
        trust.as_ref().map(|dir| dir.path()),
        mcp_trust.as_ref().map(|dir| dir.path()),
        dispatch_trust.as_ref().map(|dir| dir.path()),
        shell_proposal_trust.as_ref().map(|dir| dir.path()),
    )?;
    drop(package);
    let listener = TcpListener::bind(("127.0.0.1", port)).await?;
    let port = listener.local_addr()?.port();
    let origin = format!("http://127.0.0.1:{port}");
    let gate = LocalGate::new(port).map_err(|_| Error::Invalid)?;
    runtime.bind_console(gate.clone())?;
    let owner = Arc::new(Owner {
        stops: runtime.command_stops(),
        base_preparation: Mutex::new(()),
        base_cancel: std::sync::atomic::AtomicBool::new(false),
        runtime: Mutex::new(runtime),
        assets,
        owner: token()?,
        browser: token()?,
        picker: FolderPicker::new(gate.clone(), PickerMode::InteractiveOwner),
        gate,
    });
    let (skill_bridge, skills_listener) = match trust {
        Some(dir) => {
            let (bridge, listener) = crate::skills_bridge::Bridge::bind(dir)?;
            (Some(bridge), Some(listener))
        }
        None => (None, None),
    };
    let (mcp_bridge, mcp_listener) = match mcp_trust {
        Some(dir) => {
            let (bridge, listener) = crate::skills_bridge::Bridge::bind(dir)?;
            (Some(bridge), Some(listener))
        }
        None => (None, None),
    };
    let (dispatch_bridge, dispatch_listener) = match dispatch_trust {
        Some(dir) => {
            let (bridge, listener) = crate::skills_bridge::Bridge::bind(dir)?;
            (Some(bridge), Some(listener))
        }
        None => (None, None),
    };
    let (shell_proposal_bridge, shell_proposal_listener) = match shell_proposal_trust {
        Some(dir) => {
            let (bridge, listener) = crate::skills_bridge::Bridge::bind(dir)?;
            (Some(bridge), Some(listener))
        }
        None => (None, None),
    };
    // Exactly the existing owner terminal handoff, never argv/env/logs.
    use std::io::Write;
    let mut output = io::stdout().lock();
    writeln!(output, "Lyra Runtime: {origin}#owner={}", owner.owner)?;
    output.flush()?;
    drop(output);
    let connections = Arc::new(Semaphore::new(64));
    let mut tasks = tokio::task::JoinSet::new();

    let shutdown = shutdown();
    tokio::pin!(shutdown);
    let mut timer = tokio::time::interval(Duration::from_millis(250));
    let mut maintenance = tokio::task::JoinSet::new();
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _=&mut shutdown=>break,
            _=lease.wait_loss()=>break,
            // A long owner operation must not stall accept() while a tick
            // waits for the owner lock. Queue at most one maintenance task.
            _=timer.tick(), if maintenance.is_empty()=>{
                let shared=owner.clone();
                maintenance.spawn_blocking(move||shared.lock()?.tick());
            }
            Some(result)=maintenance.join_next(), if !maintenance.is_empty()=>{
                result.map_err(|_|Error::State("Maintenance failed"))??;
            }
            result=listener.accept()=>{
                let (stream,_)=result?;
                let Ok(permit)=connections.clone().try_acquire_owned() else {drop(stream);continue;};
                let owner=owner.clone();
                tasks.spawn(async move{
                    let _permit=permit;
                    let service=service_fn(move|request|{
                        let owner=owner.clone();
                        async move{Ok::<Reply,Infallible>(handler(owner,request).await)}
                    });
                    let _=http1::Builder::new().keep_alive(false).header_read_timeout(Duration::from_secs(15))
                        .timer(TokioTimer::new()).serve_connection(TokioIo::new(stream),service).await;
                });
            }
            result=async { skills_listener.as_ref().expect("skills listener").accept().await }, if skills_listener.is_some()=>{
                let (stream,_)=result?;
                let Ok(peer)=stream.peer_cred() else {continue;};
                if peer.uid() != unsafe {libc::geteuid()} {continue;}
                let Ok(permit)=connections.clone().try_acquire_owned() else {continue;};
                let owner=owner.clone();
                let bridge=skill_bridge.as_ref().expect("skills bridge").clone();
                tasks.spawn(async move {
                    let _permit=permit;
                    let service=service_fn(move|request| {
                        let owner=owner.clone(); let bridge=bridge.clone();
                        async move {Ok::<Reply,Infallible>(skills_handler(owner,bridge,peer.uid(),request).await)}
                    });
                    let _=http1::Builder::new().keep_alive(false).header_read_timeout(Duration::from_secs(15))
                        .timer(TokioTimer::new()).serve_connection(TokioIo::new(stream),service).await;
                });
            }
            result=async { mcp_listener.as_ref().expect("mcp listener").accept().await }, if mcp_listener.is_some()=>{
                let (stream,_)=result?;
                let Ok(peer)=stream.peer_cred() else {continue;};
                if peer.uid() != unsafe {libc::geteuid()} {continue;}
                let Ok(permit)=connections.clone().try_acquire_owned() else {continue;};
                let owner=owner.clone();
                let bridge=mcp_bridge.as_ref().expect("mcp bridge").clone();
                tasks.spawn(async move {
                    let _permit=permit;
                    let service=service_fn(move|request| {
                        let owner=owner.clone(); let bridge=bridge.clone();
                        async move {Ok::<Reply,Infallible>(mcp_handler(owner,bridge,peer.uid(),request).await)}
                    });
                    let _=http1::Builder::new().keep_alive(false).header_read_timeout(Duration::from_secs(15))
                        .timer(TokioTimer::new()).serve_connection(TokioIo::new(stream),service).await;
                });
            }
            result=async { dispatch_listener.as_ref().expect("dispatch listener").accept().await }, if dispatch_listener.is_some()=>{
                let (stream,_)=result?;
                let Ok(peer)=stream.peer_cred() else {continue;};
                if peer.uid()!=unsafe{libc::geteuid()}{continue;}
                let Ok(permit)=connections.clone().try_acquire_owned() else {continue;};
                let owner=owner.clone();let bridge=dispatch_bridge.as_ref().expect("dispatch bridge").clone();
                tasks.spawn(async move {
                    let _permit=permit;
                    let service=service_fn(move|request|{
                        let owner=owner.clone();let bridge=bridge.clone();
                        async move {Ok::<Reply,Infallible>(dispatch_http::handler(owner,bridge,peer.uid(),request).await)}
                    });
                    let _=http1::Builder::new().keep_alive(false).header_read_timeout(Duration::from_secs(15))
                        .timer(TokioTimer::new()).serve_connection(TokioIo::new(stream),service).await;
                });
            }
            result=async { shell_proposal_listener.as_ref().expect("shell proposal listener").accept().await }, if shell_proposal_listener.is_some()=>{
                let (stream,_)=result?;
                let Ok(peer)=stream.peer_cred() else {continue;};
                if peer.uid()!=unsafe{libc::geteuid()}{continue;}
                let Ok(permit)=connections.clone().try_acquire_owned() else {continue;};
                let owner=owner.clone();let bridge=shell_proposal_bridge.as_ref().expect("shell proposal bridge").clone();
                tasks.spawn(async move {
                    let _permit=permit;
                    let service=service_fn(move|request|{
                        let owner=owner.clone();let bridge=bridge.clone();
                        async move {Ok::<Reply,Infallible>(shell_proposal_http::handler(owner,bridge,peer.uid(),request).await)}
                    });
                    let _=http1::Builder::new().keep_alive(false).header_read_timeout(Duration::from_secs(15))
                        .timer(TokioTimer::new()).serve_connection(TokioIo::new(stream),service).await;
                });
            }
            _=tasks.join_next(),if !tasks.is_empty()=>{}
        }
    }
    // Wait for bounded in-flight owner operations; no new requests accepted.
    drop(listener);
    owner.base_cancel.store(true, std::sync::atomic::Ordering::Release);
    if let Some(bridge) = &skill_bridge {
        bridge.retire();
    }
    drop(skills_listener);
    if let Some(bridge) = &mcp_bridge {
        bridge.retire();
    }
    drop(mcp_listener);
    if let Some(bridge) = &dispatch_bridge {
        bridge.retire();
    }
    drop(dispatch_listener);
    if let Some(bridge) = &shell_proposal_bridge {
        bridge.retire();
    }
    drop(shell_proposal_listener);

    owner.picker.shutdown()?;
    if let Some(result) = maintenance.join_next().await {
        result.map_err(|_| Error::State("Maintenance failed"))??;
    }
    while tasks.join_next().await.is_some() {}
    drop(skill_bridge);
    drop(mcp_bridge);
    drop(dispatch_bridge);
    drop(shell_proposal_bridge);
    tokio::task::spawn_blocking(move || {
        let _base = owner.base_preparation.lock().map_err(|_| Error::State("Image preparation unavailable"))?;
        owner.lock()?.drain()
    })
        .await
        .map_err(|_| Error::State("Owner shutdown failed"))?
}
