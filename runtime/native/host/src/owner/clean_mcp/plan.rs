//! Browser-owner review of a concrete invocation proposal. A ticket is only
//! a receipt for reviewing the declared arguments; it is NOT an execution
//! authority, endpoint admission, permission grant or transport key.
use super::{digest, endpoint, hash, id, tool, Catalog, CleanMcp, INVALID, STALE};
use crate::{
    desktop_authority::OwnerPermit,
    error::{Error, Result},
    mcp_json::Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

const MAX_ARGUMENTS: usize = 32 * 1024;
const MAX_PENDING: usize = 8;
const TTL: Duration = Duration::from_secs(180);
const MISSING: Error = Error::Project("План MCP истёк, изменён или уже рассмотрен");
const BLOCKED: Error = Error::Project("Декларация MCP выключена или отозвана");

#[derive(Default)]
pub(super) struct Plans {
    pending: BTreeMap<String, Plan>,
}
struct Binding {
    revision: u64,
    server: String,
    tool: String,
    manifest_sha256: String,
    declaration_sha256: String,
    state_sha256: String,
    schema: Value,
    tools: Value,
}
struct Plan {
    binding: Binding,
    arguments_json: String,
    arguments_sha256: String,
    expires: Instant,
    endpoint: Option<endpoint::Endpoint>,
}
impl Plan {
    fn review(&self, ticket: &str) -> Value {
        let mut view = json!({
            "state":"awaiting-owner-review","execution_supported":self.endpoint.is_some(),
            "ticket":ticket,"expires_in_seconds":TTL.as_secs(),
            "revision":self.binding.revision,"server":self.binding.server,"tool":self.binding.tool,
            "manifest_sha256":self.binding.manifest_sha256,
            "declaration_sha256":self.binding.declaration_sha256,
            "arguments_sha256":self.arguments_sha256,
            "arguments_json":self.arguments_json
        });
        if let Some(endpoint) = &self.endpoint {
            view["endpoint_binding_sha256"] = json!(endpoint.digest());
        }
        view
    }
}
impl Plans {
    fn prune(&mut self, now: Instant) {
        self.pending.retain(|_, p| p.expires > now);
    }
    fn take(&mut self, ticket: &str, now: Instant) -> Result<Plan> {
        self.prune(now);
        if !valid_ticket(ticket) {
            return Err(INVALID);
        }
        self.pending.remove(ticket).ok_or(MISSING)
    }
}
fn valid_ticket(s: &str) -> bool {
    s.len() == 32
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "kebab-case", deny_unknown_fields)]
enum Request {
    McpPlanCatalog {
        name: String,
    },
    McpPlanCall {
        name: String,
        expected_revision: u64,
        server: String,
        tool: String,
        arguments_json: String,
    },
    McpConfirmPlan {
        name: String,
        ticket: String,
    },
    McpRunPlan {
        name: String,
        ticket: String,
    },
    McpCancelPlan {
        name: String,
        ticket: String,
    },
}
pub(in crate::owner) fn accepts(op: &str) -> bool {
    matches!(
        op,
        "mcp-plan-catalog"
            | "mcp-plan-call"
            | "mcp-confirm-plan"
            | "mcp-run-plan"
            | "mcp-cancel-plan"
    )
}
impl Request {
    fn parse(data: Value) -> Result<Self> {
        let v: Self = serde_json::from_value(data).map_err(|_| INVALID)?;
        let name = match &v {
            Self::McpPlanCatalog { name }
            | Self::McpPlanCall { name, .. }
            | Self::McpConfirmPlan { name, .. }
            | Self::McpRunPlan { name, .. }
            | Self::McpCancelPlan { name, .. } => name,
        };
        if !name.is_empty() {
            return Err(INVALID);
        }
        Ok(v)
    }
}
impl CleanMcp {
    fn binding(&self, expected: u64, server: &str, tool_name: &str) -> Result<Binding> {
        if !id(server) || !tool(tool_name) {
            return Err(INVALID);
        }
        self.root.verify()?;
        let raw = self.root.read_clean_mcp()?.ok_or(STALE)?;
        let state = Catalog::decode(Some(&raw))?;
        if expected != state.revision {
            return Err(STALE);
        }
        let row = state.servers.get(server).ok_or(STALE)?;
        if !row.enabled_intent || row.revoked.contains(tool_name) {
            return Err(BLOCKED);
        }
        let declared = row
            .manifest
            .tools
            .iter()
            .find(|t| t.name == tool_name)
            .ok_or(STALE)?;
        declared.validate()?;
        let manifest_sha256 = row.manifest_sha256.clone();
        let declaration_sha256 = declared.fingerprint()?;
        if !digest(&manifest_sha256) || !digest(&declaration_sha256) {
            return Err(INVALID);
        }
        self.root.verify()?;
        if self.root.read_clean_mcp()?.as_deref() != Some(raw.as_slice()) {
            return Err(STALE);
        }
        Ok(Binding {
            revision: expected,
            server: server.to_owned(),
            tool: tool_name.to_owned(),
            manifest_sha256,
            declaration_sha256,
            state_sha256: hash(&raw),
            schema: declared.schema.clone(),
            tools: serde_json::to_value(&row.manifest.tools).map_err(|_| INVALID)?,
        })
    }
    fn prepare_plan(
        &mut self,
        expected: u64,
        server: &str,
        tool: &str,
        raw: &str,
    ) -> Result<Value> {
        let now = Instant::now();
        self.plans.prune(now);
        if self.plans.pending.len() >= MAX_PENDING {
            return Err(Error::Project("Закройте предыдущие планы MCP"));
        }
        if raw.is_empty() || raw.len() > MAX_ARGUMENTS {
            return Err(INVALID);
        }
        let binding = self.binding(expected, server, tool)?;
        let arguments = Json::parse(raw.as_bytes())?;
        if arguments.as_object().is_none() {
            return Err(INVALID);
        }
        let canonical = arguments.bounded(MAX_ARGUMENTS)?;
        crate::mcp_schema::validate_plan(&binding.schema, &arguments)?;
        let mut nonce = [0; 16];
        getrandom::getrandom(&mut nonce).map_err(|_| Error::Invalid)?;
        let ticket = crate::hex(&nonce);
        if self.plans.pending.contains_key(&ticket) {
            return Err(Error::Invalid);
        }
        let plan = Plan {
            binding,
            arguments_sha256: hash(&canonical),
            arguments_json: String::from_utf8(canonical).map_err(|_| INVALID)?,
            expires: Instant::now() + TTL,
            endpoint: self
                .endpoints
                .as_ref()
                .and_then(|e| e.endpoint(server).ok()),
        };
        let reply = plan.review(&ticket);
        self.plans.pending.insert(ticket, plan);
        Ok(reply)
    }
    fn check_plan(&self, plan: &Plan) -> Result<(Binding, Json)> {
        let old = &plan.binding;
        let current = self.binding(old.revision, &old.server, &old.tool)?;
        if old.manifest_sha256 != current.manifest_sha256
            || old.declaration_sha256 != current.declaration_sha256
            || old.state_sha256 != current.state_sha256
            || plan.arguments_sha256 != hash(plan.arguments_json.as_bytes())
            || plan.expires <= Instant::now()
        {
            return Err(MISSING);
        }
        let arguments = Json::parse(plan.arguments_json.as_bytes())?;
        crate::mcp_schema::validate_plan(&current.schema, &arguments)?;
        Ok((current, arguments))
    }
    fn confirm_plan(&mut self, ticket: &str) -> Result<Value> {
        // Review only. Consume even when execution would be supported.
        let plan = self.plans.take(ticket, Instant::now())?;
        self.check_plan(&plan)?;
        let old = &plan.binding;
        Ok(json!({
            "state":"reviewed-not-executed","execution_supported":false,
            "revision":old.revision,"server":old.server,"tool":old.tool,
            "arguments_sha256":plan.arguments_sha256
        }))
    }
    fn run_plan(&mut self, ticket: &str) -> Result<Value> {
        // Only this distinct owner operation can perform a call. No retry.
        let plan = self.plans.take(ticket, Instant::now())?;
        let (current, args) = self.check_plan(&plan)?;
        let endpoint = plan
            .endpoint
            .as_ref()
            .ok_or(Error::Project("Нет проверенного локального MCP endpoint"))?;
        let outcome = endpoint::run(endpoint, &current.tools, &current.tool, &args, || {
            self.check_plan(&plan).map(|_| ())
        })?;
        let mut view = json!({"execution_supported":true,"revision":current.revision,
            "server":current.server,"tool":current.tool,"arguments_sha256":plan.arguments_sha256});
        match outcome {
            endpoint::Outcome::Actual { error, json } => {
                view["state"] = json!(if error { "tool-error" } else { "completed" });
                view["result_json"] = json!(json);
            }
            endpoint::Outcome::Unknown => view["state"] = json!("outcome-unknown"),
        }
        Ok(view)
    }
    fn cancel_plan(&mut self, ticket: &str) -> Result<Value> {
        self.plans.take(ticket, Instant::now())?;
        Ok(json!({"state":"cancelled","execution_supported":false}))
    }
    pub(in crate::owner) fn owner_plan(
        &mut self,
        data: Value,
        _permit: OwnerPermit,
    ) -> Result<Value> {
        match Request::parse(data)? {
            Request::McpPlanCatalog { .. } => self.catalog(),
            Request::McpPlanCall {
                expected_revision,
                server,
                tool,
                arguments_json,
                ..
            } => self.prepare_plan(expected_revision, &server, &tool, &arguments_json),
            Request::McpConfirmPlan { ticket, .. } => self.confirm_plan(&ticket),
            Request::McpRunPlan { ticket, .. } => self.run_plan(&ticket),
            Request::McpCancelPlan { ticket, .. } => self.cancel_plan(&ticket),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{Temp, SAMPLE};
    use super::*;
    #[test]
    fn exact_owner_review_once_revoked_stale_and_expired() {
        let temp = Temp::new();
        let mut mcp = temp.open();
        mcp.register_manifest(0, SAMPLE).unwrap();
        assert!(mcp
            .prepare_plan(1, "local", "read", r#"{"name":"x"}"#)
            .is_err());
        mcp.set_enabled(1, "local", true).unwrap();
        for bad in [
            r#"{"name":1}"#,
            r#"{"name":"a","name":"b"}"#,
            r#"{"name":"a","extra":true}"#,
            "[]",
        ] {
            assert!(mcp.prepare_plan(2, "local", "read", bad).is_err());
        }
        let p = mcp
            .prepare_plan(2, "local", "read", r#" { "name" : "value" } "#)
            .unwrap();
        assert_eq!(p["arguments_json"], r#"{"name":"value"}"#);
        assert_eq!(p["execution_supported"], false);
        let ticket = p["ticket"].as_str().unwrap();
        let done = mcp.confirm_plan(ticket).unwrap();
        assert_eq!(done["state"], "reviewed-not-executed");
        assert_eq!(done["arguments_sha256"], p["arguments_sha256"]);
        assert!(mcp.confirm_plan(ticket).is_err());
        let p = mcp
            .prepare_plan(2, "local", "read", r#"{"name":"v"}"#)
            .unwrap();
        let ticket = p["ticket"].as_str().unwrap();
        mcp.revoke(2, "local", "read").unwrap();
        assert!(mcp.confirm_plan(ticket).is_err());
        assert!(mcp.confirm_plan(ticket).is_err());
        assert!(mcp
            .prepare_plan(3, "local", "read", r#"{"name":"v"}"#)
            .is_err());
        let p = mcp.prepare_plan(3, "local", "search", "{}").unwrap();
        let ticket = p["ticket"].as_str().unwrap();
        assert_eq!(mcp.cancel_plan(ticket).unwrap()["state"], "cancelled");
        assert!(mcp.confirm_plan(ticket).is_err());
        let p = mcp.prepare_plan(3, "local", "search", "{}").unwrap();
        let ticket = p["ticket"].as_str().unwrap();
        mcp.plans.pending.get_mut(ticket).unwrap().expires = Instant::now();
        assert!(mcp.confirm_plan(ticket).is_err());
        assert!(Request::parse(json!({"operation":"mcp-confirm-plan","name":"","ticket":"a".repeat(32),"arguments":json!({})})).is_err());
        assert!(Request::parse(json!({"operation":"mcp-plan-call","name":"","expected_revision":3,"server":"local","tool":"search","arguments_json":"{}","command":"/bin/sh"})).is_err());
        assert_eq!(mcp.catalog().unwrap()["invocation_supported"], false);
    }
}

#[cfg(test)]
mod endpoint_tests {
    use super::super::tests::{Temp, SAMPLE};
    use super::*;
    use std::{
        fs,
        io::{BufRead, BufReader, Read, Write},
        os::unix::{
            fs::{DirBuilderExt, PermissionsExt},
            net::UnixListener,
        },
        thread,
        time::Duration,
    };
    struct Dir(std::path::PathBuf);
    impl Dir {
        fn new() -> Self {
            let mut nonce = [0; 8];
            getrandom::getrandom(&mut nonce).unwrap();
            let p = std::path::Path::new("/tmp")
                .canonicalize()
                .unwrap()
                .join(format!("lmcp-{}", crate::hex(&nonce)));
            fs::DirBuilder::new().mode(0o700).create(&p).unwrap();
            fs::DirBuilder::new()
                .mode(0o700)
                .create(p.join("local"))
                .unwrap();
            Self(p)
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }
    fn fixture(path: &std::path::Path, case: &'static str) -> thread::JoinHandle<Vec<Value>> {
        let socket = path.join("local/mcp.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        fs::set_permissions(&socket, fs::Permissions::from_mode(0o600)).unwrap();
        listener.set_nonblocking(true).unwrap();
        thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(12);
            let mut calls = Vec::new();
            for index in 0..if case == "mismatch" { 3 } else { 4 } {
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            assert!(std::time::Instant::now() < deadline);
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(e) => panic!("{e}"),
                    }
                };
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                stream
                    .set_write_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut reader = BufReader::new(&stream);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                assert_eq!(line, "POST /mcp HTTP/1.1\r\n");
                let mut len = None;
                let mut host = false;
                loop {
                    line.clear();
                    reader.read_line(&mut line).unwrap();
                    if line == "\r\n" {
                        break;
                    }
                    assert!(!line.is_empty());
                    if line == "Host: localhost\r\n" {
                        host = true;
                    }
                    if let Some(raw) = line.strip_prefix("Content-Length: ") {
                        len = Some(raw.trim().parse::<usize>().unwrap());
                    }
                    let lower = line.to_ascii_lowercase();
                    assert!(
                        !lower.starts_with("authorization:")
                            && !lower.starts_with("cookie:")
                            && !lower.starts_with("x-lyra")
                    );
                }
                assert!(host);
                let mut raw = vec![0; len.unwrap()];
                reader.read_exact(&mut raw).unwrap();
                drop(reader);
                let v: Value = serde_json::from_slice(&raw).unwrap();
                assert_eq!(
                    v["method"],
                    [
                        "initialize",
                        "notifications/initialized",
                        "tools/list",
                        "tools/call"
                    ][index]
                );
                if index == 3 {
                    assert_eq!(
                        v["params"],
                        json!({"name":"read","arguments":{"name":"synthetic"}})
                    );
                }
                calls.push(v);
                if index == 1 {
                    stream
                        .write_all(b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\n\r\n")
                        .unwrap();
                    continue;
                }
                if index == 3 && case == "disconnect" {
                    break;
                }
                let mut list = serde_json::from_slice::<Value>(SAMPLE).unwrap()["tools"].clone();
                if case == "mismatch" {
                    list[0]["description"] = json!("changed");
                }
                let result = match index {
                    0 => {
                        json!({"protocolVersion":"2025-03-26","capabilities":{"tools":{}},"serverInfo":{"name":"Synthetic","version":"1"}})
                    }
                    2 => json!({"tools":list}),
                    3 => {
                        json!({"content":[{"type":"text","text":"actual synthetic result"}],"isError":false})
                    }
                    _ => unreachable!(),
                };
                let body=serde_json::to_vec(&json!({"jsonrpc":"2.0","id":if index==0{1}else if index==2{2}else{3},"result":result})).unwrap();
                stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",body.len()).as_bytes()).unwrap();
                stream.write_all(&body).unwrap();
            }
            calls
        })
    }
    #[test]
    fn actual_local_owner_call_once_and_fail_closed() {
        for case in ["success", "mismatch", "disconnect"] {
            let dir = Dir::new();
            let fixture = fixture(&dir.0, case);
            let temp = Temp::new();
            let mut mcp = temp
                .open()
                .with_endpoints(Some(endpoint::Root::open(&dir.0).unwrap()));
            mcp.register_manifest(0, SAMPLE).unwrap();
            mcp.set_enabled(1, "local", true).unwrap();
            let review = mcp
                .prepare_plan(2, "local", "read", r#"{"name":"synthetic"}"#)
                .unwrap();
            assert_eq!(review["execution_supported"], true);
            let ticket = review["ticket"].as_str().unwrap();
            assert_eq!(
                mcp.confirm_plan(ticket).unwrap()["state"],
                "reviewed-not-executed"
            );
            assert!(mcp.run_plan(ticket).is_err());
            let plan = mcp
                .prepare_plan(2, "local", "read", r#"{"name":"synthetic"}"#)
                .unwrap();
            let ticket = plan["ticket"].as_str().unwrap();
            let result = mcp.run_plan(ticket);
            if case == "success" {
                let result = result.unwrap();
                assert_eq!(result["state"], "completed");
                assert!(result["result_json"]
                    .as_str()
                    .unwrap()
                    .contains("actual synthetic result"));
            } else if case == "mismatch" {
                assert!(result.is_err());
            } else {
                assert_eq!(result.unwrap()["state"], "outcome-unknown");
            }
            assert!(mcp.run_plan(ticket).is_err());
            let calls = fixture.join().unwrap();
            assert_eq!(calls.len(), if case == "mismatch" { 3 } else { 4 });
        }
        // Without an opt-in pinned endpoint, a reviewed declaration cannot run.
        let temp = Temp::new();
        let mut mcp = temp.open();
        mcp.register_manifest(0, SAMPLE).unwrap();
        mcp.set_enabled(1, "local", true).unwrap();
        let review = mcp
            .prepare_plan(2, "local", "read", r#"{"name":"synthetic"}"#)
            .unwrap();
        assert_eq!(review["execution_supported"], false);
        assert!(mcp.run_plan(review["ticket"].as_str().unwrap()).is_err());
    }
}
