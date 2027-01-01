//! MCP JSON-RPC session semantics only. Discovery has no client callbacks;
//! notifications and server ping are handled by StdioTransport. No real
//! tools/call proof constructor until the existing owner decision, scope,
//! schema, grant fingerprint/epoch and filter service is consolidated.
use super::{
    exact_json::{Json, MAX_WIRE},
    stdio::StdioTransport,
};
use crate::error::{Error, Result};
use std::collections::HashSet;
const MAX_TOOLS: usize = 1024;
const MAX_SCHEMA: usize = 24 * 1024;
const MAX_ARGS: usize = 12000;
const PROTOCOLS: [&str; 4] = ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"];
fn invalid() -> Error {
    Error::Project("MCP отклонил запрос или вернул некорректный ответ")
}
fn field<'a>(v: &'a Json, key: &str) -> Result<&'a Json> {
    v.get(key).ok_or_else(invalid)
}
fn tool_name(name: &str) -> bool {
    (1..=128).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

/// One reserved call receipt, tied to the exact initialized session. The
/// only available constructor in this isolated implementation is cfg(test)
/// and admits precisely the fixed synthetic tool. A future real owner must
/// create this only after the actual fresh scoped approval/fingerprint/CAS.
pub(crate) struct ReservedCall {
    session: [u8; 16],
    name: String,
    arguments: Json,
}
pub(crate) struct Session {
    transport: StdioTransport,
    seq: i64,
    info: Json,
    session: [u8; 16],
    called: bool,
}
impl Session {
    pub(crate) fn initialize(mut transport: StdioTransport) -> Result<Self> {
        let mut nonce = [0u8; 16];
        if getrandom::getrandom(&mut nonce).is_err() {
            transport.close()?;
            return Err(Error::Invalid);
        }
        let mut session = Self {
            transport,
            seq: 0,
            info: Json::Null,
            session: nonce,
            called: false,
        };
        if let Err(original) = session.initialize_inner() {
            session.close()?;
            return Err(original);
        }
        Ok(session)
    }
    fn initialize_inner(&mut self) -> Result<()> {
        let result = self.rpc(
            "initialize",
            Json::object([
                ("protocolVersion", Json::string("2024-11-05")),
                ("capabilities", Json::empty()),
                (
                    "clientInfo",
                    Json::object([
                        ("name", Json::string("dispatch")),
                        ("version", Json::string("1")),
                    ]),
                ),
            ]),
        )?;
        let protocol = field(&result, "protocolVersion")?
            .as_str()
            .filter(|v| PROTOCOLS.contains(v))
            .ok_or_else(invalid)?;
        let info = field(&result, "serverInfo")?;
        if info.as_object().is_none() || info.canonical()?.len() > 4096 {
            return Err(Error::Project("MCP не подтвердил протокол"));
        }
        let name = field(info, "name")?.as_str().ok_or_else(invalid)?;
        let version = field(info, "version")?.as_str().ok_or_else(invalid)?;
        self.info = Json::object([
            ("name", Json::string(name)),
            ("version", Json::string(version)),
            ("protocolVersion", Json::string(protocol)),
        ]);
        self.transport.request(&Json::object([
            ("jsonrpc", Json::string("2.0")),
            ("method", Json::string("notifications/initialized")),
        ]))?;
        Ok(())
    }
    pub(crate) fn info(&self) -> &Json {
        &self.info
    }
    fn rpc_inner(&mut self, method: &str, params: Json) -> Result<Json> {
        self.seq = self.seq.checked_add(1).ok_or_else(invalid)?;
        let id = Json::integer(self.seq);
        let request = Json::object([
            ("jsonrpc", Json::string("2.0")),
            ("id", id.clone()),
            ("method", Json::string(method)),
            ("params", params),
        ]);
        let response = self.transport.request(&request)?.ok_or_else(invalid)?;
        if response.as_object().is_none()
            || response.get("jsonrpc").and_then(Json::as_str) != Some("2.0")
            || response.get("id") != Some(&id)
            || response.has("error")
        {
            return Err(invalid());
        }
        let result = field(&response, "result")?;
        if result.as_object().is_none() {
            return Err(invalid());
        }
        result.bounded(MAX_WIRE)?;
        Ok(result.clone())
    }
    fn rpc(&mut self, method: &str, params: Json) -> Result<Json> {
        let r = self.rpc_inner(method, params);
        if r.is_err() {
            self.transport.poison();
        }
        r
    }
    fn discover_inner(&mut self) -> Result<Vec<Json>> {
        let mut tools = Vec::new();
        let mut names = HashSet::new();
        let mut cursor: Option<String> = None;
        let mut seen = HashSet::new();
        for _ in 0..8 {
            let params = cursor
                .as_ref()
                .map_or_else(Json::empty, |c| Json::object([("cursor", Json::string(c))]));
            let response = self.rpc("tools/list", params)?;
            let rows = field(&response, "tools")?
                .as_array()
                .ok_or(Error::Project("Некорректный каталог MCP"))?;
            for row in rows {
                if row.as_object().is_none() {
                    return Err(invalid());
                }
                let name = field(row, "name")?
                    .as_str()
                    .filter(|s| tool_name(s))
                    .ok_or_else(invalid)?;
                if !names.insert(name.to_owned()) || tools.len() >= MAX_TOOLS {
                    return Err(Error::Project(
                        "Некорректное или неоднозначное имя инструмента MCP",
                    ));
                }
                let schema = field(row, "inputSchema")?;
                if schema.as_object().is_none()
                    || schema.get("type").and_then(Json::as_str) != Some("object")
                    || schema.canonical()?.len() > MAX_SCHEMA
                {
                    return Err(Error::Project("Неподдерживаемая схема MCP"));
                }
                if row.get("description").is_some_and(|v| v.as_str().is_none()) {
                    return Err(Error::Project("Некорректное описание MCP"));
                }
                row.bounded(MAX_SCHEMA + 8192)?;
                tools.push(row.clone());
            }
            match response.get("nextCursor") {
                None | Some(Json::Null) => return Ok(tools),
                Some(v) => {
                    let c = v
                        .as_str()
                        .filter(|c| !c.is_empty() && c.chars().count() <= 1024)
                        .ok_or(Error::Project("Некорректная пагинация MCP"))?;
                    if !seen.insert(c.to_owned()) {
                        return Err(Error::Project("Некорректная пагинация MCP"));
                    }
                    cursor = Some(c.to_owned());
                }
            }
        }
        Err(Error::Project("Каталог MCP слишком большой"))
    }
    pub(crate) fn discover(&mut self) -> Result<Vec<Json>> {
        let r = self.discover_inner();
        if let Err(original) = r {
            self.transport.poison();
            self.close()?;
            return Err(original);
        }
        r
    }
    #[cfg(test)]
    pub(super) fn reserve_fixture_call(&self, name: &str, arguments: Json) -> Result<ReservedCall> {
        if name != "fixture" || arguments.as_object().is_none() {
            return Err(Error::Invalid);
        }
        arguments.bounded(MAX_ARGS)?;
        Ok(ReservedCall {
            session: self.session,
            name: name.into(),
            arguments,
        })
    }
    pub(crate) fn invoke_reserved(&mut self, receipt: ReservedCall) -> Result<Json> {
        if self.called
            || receipt.session != self.session
            || !tool_name(&receipt.name)
            || receipt.arguments.as_object().is_none()
        {
            return Err(Error::Project("Запрос MCP устарел или уже использован"));
        }
        receipt.arguments.bounded(MAX_ARGS)?;
        // Reserve before bytes are sent. Lost response/timeout/cancel never
        // retries this session or reconstructs a new call receipt.
        self.called = true;
        let result = self.rpc(
            "tools/call",
            Json::object([
                ("name", Json::string(receipt.name)),
                ("arguments", receipt.arguments),
            ]),
        );
        if let Err(original) = result {
            self.close()?;
            return Err(original);
        }
        result
    }
    pub(crate) fn close(&mut self) -> Result<()> {
        self.transport.close()
    }
}
