//! Owner-selected local MCP declaration catalog. No transport, executable,
//! credentials, schema discovery, or invocation authorization. The private
//! owner entrypoint supplies the admitted selection and serializes mutations.
use crate::{
    error::{Error, Result},
    mcp_json::Json,
    state::StateRoot,
    strict_json,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

pub(super) mod plan;
pub(super) mod endpoint;

pub(crate) const PATH: &str = "clean-mcp-metadata.json";
pub(crate) const MAX_MANIFEST: usize = 128 * 1024;
pub(crate) const MAX_STATE: usize = 512 * 1024;
const MAX_VIEW: usize = 768 * 1024;
const MAX_SCHEMA: usize = 24 * 1024;
const MAX_REVISION: u64 = (1 << 53) - 1;
const MAX_SERVERS: usize = 32;
const MAX_TOOLS: usize = 64;
const STALE: Error = Error::Project("Каталог MCP изменился");
const INVALID: Error = Error::Project("Некорректный манифест MCP");

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Tool {
    name: String,
    description: String,
    #[serde(rename = "inputSchema")]
    schema: Value,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u8,
    id: String,
    name: String,
    description: String,
    tools: Vec<Tool>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Server {
    manifest: Manifest,
    manifest_sha256: String,
    enabled_intent: bool,
    revoked: BTreeSet<String>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    version: u8,
    revision: u64,
    servers: BTreeMap<String, Server>,
}
impl Default for Catalog {
    fn default() -> Self {
        Self {
            version: 1,
            revision: 0,
            servers: BTreeMap::new(),
        }
    }
}

fn id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.as_bytes()[0].is_ascii_lowercase()
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_-".contains(&b))
}
fn tool(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}
fn text(s: &str, max: usize, empty_allowed: bool) -> bool {
    (empty_allowed || !s.trim().is_empty())
        && s.len() <= max
        && !s.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}
fn digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn hash(data: &[u8]) -> String {
    crate::hex(&Sha256::digest(data))
}

// Strict, intentionally small local JSON Schema subset. Unsupported keywords
// or combinators fail closed. No URL resolution, references, defaults or code.
// Registration is not semantic argument validation or authority to call tools.
fn validate_schema(value: &Value, depth: usize, budget: &mut usize) -> Result<()> {
    *budget = budget.checked_sub(1).ok_or(INVALID)?;
    if depth > 16 {
        return Err(INVALID);
    }
    let obj = value.as_object().ok_or(INVALID)?;
    let kind = obj.get("type").and_then(Value::as_str).ok_or(INVALID)?;
    if !matches!(
        kind,
        "object" | "array" | "string" | "boolean" | "integer" | "number" | "null"
    ) {
        return Err(INVALID);
    }
    for (key, val) in obj {
        match key.as_str() {
            "type" => {}
            "title" | "description" if val.as_str().is_some_and(|s| text(s, 512, true)) => {}
            "properties" if kind == "object" => {
                let properties = val.as_object().filter(|o| o.len() <= 64).ok_or(INVALID)?;
                for (name, schema) in properties {
                    if !text(name, 128, false) {
                        return Err(INVALID);
                    }
                    validate_schema(schema, depth + 1, budget)?;
                }
            }
            "required" if kind == "object" => {
                let required = val.as_array().filter(|a| a.len() <= 64).ok_or(INVALID)?;
                let properties = obj.get("properties").and_then(Value::as_object);
                let mut names = BTreeSet::new();
                for name in required {
                    let name = name.as_str().ok_or(INVALID)?;
                    if !names.insert(name) || !properties.is_some_and(|p| p.contains_key(name)) {
                        return Err(INVALID);
                    }
                }
            }
            "additionalProperties" if kind == "object" && val.is_boolean() => {}
            "items" if kind == "array" => validate_schema(val, depth + 1, budget)?,
            "minLength" | "maxLength"
                if kind == "string" && val.as_u64().is_some_and(|n| n <= 1_000_000) => {}
            "minItems" | "maxItems"
                if kind == "array" && val.as_u64().is_some_and(|n| n <= 1_000_000) => {}
            // Scalar enums support only losslessly canonical values. Reject
            // object/array enums and floating values in this catalog version.
            "enum" if matches!(kind, "string" | "integer" | "number" | "boolean" | "null") => {
                let values = val
                    .as_array()
                    .filter(|a| !a.is_empty() && a.len() <= 64)
                    .ok_or(INVALID)?;
                let mut seen = BTreeSet::new();
                for entry in values {
                    let matches_kind = match kind {
                        "string" => entry.as_str().is_some_and(|s| text(s, 512, true)),
                        "boolean" => entry.is_boolean(),
                        "null" => entry.is_null(),
                        "integer" | "number" => entry
                            .as_i64()
                            .is_some_and(|n| n.unsigned_abs() <= MAX_REVISION),
                        _ => false,
                    };
                    if !matches_kind || !seen.insert(Json::from_value(entry)?.bounded(4096)?) {
                        return Err(INVALID);
                    }
                }
            }
            _ => return Err(INVALID),
        }
    }
    if kind == "array" && !obj.contains_key("items") {
        return Err(INVALID);
    }
    for (min, max) in [("minLength", "maxLength"), ("minItems", "maxItems")] {
        if let (Some(a), Some(b)) = (obj.get(min), obj.get(max)) {
            if a.as_u64().ok_or(INVALID)? > b.as_u64().ok_or(INVALID)? {
                return Err(INVALID);
            }
        }
    }
    Ok(())
}
impl Tool {
    fn validate(&self) -> Result<()> {
        if !tool(&self.name)
            || !text(&self.description, 512, true)
            || self.schema["type"] != "object"
        {
            return Err(INVALID);
        }
        Json::from_value(&self.schema)?.bounded(MAX_SCHEMA)?;
        validate_schema(&self.schema, 0, &mut 1024)
    }
    fn fingerprint(&self) -> Result<String> {
        let v = serde_json::to_value(self).map_err(|_| INVALID)?;
        let canonical = Json::from_value(&v)?.bounded(MAX_SCHEMA + 4096)?;
        let mut h = Sha256::new();
        h.update(b"lyra:mcp-tool-declaration:v1\0");
        h.update(canonical);
        Ok(crate::hex(&h.finalize()))
    }
}
impl Manifest {
    fn parse(raw: &[u8]) -> Result<Self> {
        if raw.is_empty() || raw.len() > MAX_MANIFEST {
            return Err(INVALID);
        }
        let v = strict_json::parse(raw).map_err(|_| INVALID)?;
        let m: Self = serde_json::from_value(v).map_err(|_| INVALID)?;
        m.validate()?;
        Ok(m)
    }
    fn validate(&self) -> Result<()> {
        if self.version != 1
            || !id(&self.id)
            || !text(&self.name, 128, false)
            || !text(&self.description, 512, true)
            || self.tools.len() > MAX_TOOLS
        {
            return Err(INVALID);
        }
        let mut names = BTreeSet::new();
        for t in &self.tools {
            t.validate()?;
            if !names.insert(&t.name) {
                return Err(INVALID);
            }
        }
        Ok(())
    }
}
impl Catalog {
    fn decode(raw: Option<&[u8]>) -> Result<Self> {
        let Some(raw) = raw else {
            return Ok(Self::default());
        };
        if raw.len() > MAX_STATE {
            return Err(INVALID);
        }
        let v = strict_json::parse(raw).map_err(|_| INVALID)?;
        let state: Self = serde_json::from_value(v).map_err(|_| INVALID)?;
        if state.encode()?.as_slice() != raw {
            return Err(INVALID);
        }
        Ok(state)
    }
    fn encode(&self) -> Result<Vec<u8>> {
        if self.version != 1 || self.revision > MAX_REVISION || self.servers.len() > MAX_SERVERS {
            return Err(INVALID);
        }
        for (key, row) in &self.servers {
            row.manifest.validate()?;
            if key != &row.manifest.id
                || !digest(&row.manifest_sha256)
                || row
                    .revoked
                    .iter()
                    .any(|n| !row.manifest.tools.iter().any(|t| &t.name == n))
            {
                return Err(INVALID);
            }
        }
        let bytes = serde_json::to_vec(self).map_err(|_| INVALID)?;
        if bytes.len() > MAX_STATE {
            return Err(INVALID);
        }
        Ok(bytes)
    }
    fn view(&self) -> Result<Value> {
        let mut servers = Vec::new();
        for row in self.servers.values() {
            let m = &row.manifest;
            let tools = m.tools.iter().map(|t| Ok(json!({
                "name":t.name,"description":t.description,"inputSchema":t.schema,
                "declaration_sha256":t.fingerprint()?,
                "permission":if row.revoked.contains(&t.name) {"revoked"} else {"unverified"},
            }))).collect::<Result<Vec<_>>>()?;
            servers.push(json!({
                "id":m.id,"name":m.name,"description":m.description,"source":"owner-manifest",
                "manifest_sha256":row.manifest_sha256,"enabled_intent":row.enabled_intent,
                "invocation_supported":false,"tools":tools,
            }));
        }
        let view = json!({"revision":self.revision,"invocation_supported":false,"servers":servers});
        if serde_json::to_vec(&view).map_err(|_| INVALID)?.len() > MAX_VIEW {
            return Err(INVALID);
        }
        Ok(view)
    }
}

pub(super) struct CleanMcp {
    root: Arc<StateRoot>,
    plans: plan::Plans,
    endpoints: Option<endpoint::Root>,
}
impl CleanMcp {
    pub(super) fn new(root: Arc<StateRoot>) -> Self {
        Self { root, plans:plan::Plans::default(), endpoints:None }
    }

    pub(super) fn with_endpoints(mut self, endpoints: Option<endpoint::Root>) -> Self {
        self.endpoints = endpoints;
        self
    }
    pub(super) fn catalog(&self) -> Result<Value> {
        self.root.verify()?;
        let raw = self.root.read_clean_mcp()?;
        let view = Catalog::decode(raw.as_deref())?.view()?;
        self.root.verify()?;
        Ok(view)
    }
    /// Read-only diagnostic of a registered endpoint's pinned filesystem
    /// entry. Does not connect, discover live tools, or issue authority.
    pub(super) fn endpoint_status(&self, expected: u64, server: &str) -> Result<Value> {
        if !id(server) {
            return Err(INVALID);
        }
        self.root.verify()?;
        let raw = self.root.read_clean_mcp()?;
        let state = Catalog::decode(raw.as_deref())?;
        if expected != state.revision || !state.servers.contains_key(server) {
            return Err(STALE);
        }
        let status = match &self.endpoints {
            None => "not-configured",
            Some(root) if root.endpoint(server).is_ok() => "pinned",
            Some(_) => "unavailable",
        };
        self.root.verify()?;
        if self.root.read_clean_mcp()? != raw {
            return Err(STALE);
        }
        Ok(json!({"revision":expected,"server":server,"endpoint_status":status,"invocation_supported":false}))
    }
    // Called only under the existing serialized LocalOwner mutation lane
    // after fresh owner admission. Exact byte CAS rejects stale state.
    fn change(
        &self,
        expected: u64,
        apply: impl FnOnce(&mut Catalog) -> Result<bool>,
    ) -> Result<Value> {
        self.root.verify()?;
        let raw = self.root.read_clean_mcp()?;
        let mut state = Catalog::decode(raw.as_deref())?;
        if expected != state.revision {
            return Err(STALE);
        }
        if !apply(&mut state)? {
            return state.view();
        }
        state.revision = state
            .revision
            .checked_add(1)
            .filter(|n| *n <= MAX_REVISION)
            .ok_or(STALE)?;
        let bytes = state.encode()?;
        let reply = state.view()?;
        self.root.verify()?;
        self.root.publish_clean_mcp(raw.as_deref(), &bytes)?;
        self.root.verify()?;
        Ok(reply)
    }
    // The LocalOwner accepts bytes only from its nonserializable native
    // picker selection, not HTTP path or manifest content.
    pub(super) fn register_manifest(&self, expected: u64, raw: &[u8]) -> Result<Value> {
        let m = Manifest::parse(raw)?;
        self.change(expected, |state| {
            let previous = state.servers.get(&m.id);
            if previous.is_none() && state.servers.len() >= MAX_SERVERS {
                return Err(INVALID);
            }
            // Replacement withdraws all previous declarations; new names
            // remain unverified. Registration is always disabled.
            let revoked = previous.map_or_else(BTreeSet::new, |p| {
                m.tools
                    .iter()
                    .filter(|t| p.manifest.tools.iter().any(|old| t.name == old.name))
                    .map(|t| t.name.clone())
                    .collect()
            });
            state.servers.insert(
                m.id.clone(),
                Server {
                    manifest: m,
                    manifest_sha256: hash(raw),
                    enabled_intent: false,
                    revoked,
                },
            );
            Ok(true)
        })
    }
    pub(super) fn set_enabled(&self, expected: u64, id_: &str, enabled: bool) -> Result<Value> {
        if !id(id_) {
            return Err(INVALID);
        }
        self.change(expected, |state| {
            let row = state.servers.get_mut(id_).ok_or(STALE)?;
            let changed = row.enabled_intent != enabled;
            row.enabled_intent = enabled;
            if !enabled {
                let before = row.revoked.len();
                row.revoked
                    .extend(row.manifest.tools.iter().map(|t| t.name.clone()));
                Ok(changed || row.revoked.len() != before)
            } else {
                Ok(changed)
            }
        })
    }
    pub(super) fn remove(&self, expected: u64, id_: &str) -> Result<Value> {
        if !id(id_) {
            return Err(INVALID);
        }
        self.change(expected, |state| {
            state.servers.remove(id_).ok_or(STALE)?;
            Ok(true)
        })
    }
    pub(super) fn revoke(&self, expected: u64, id_: &str, tool_: &str) -> Result<Value> {
        if !id(id_) || !tool(tool_) {
            return Err(INVALID);
        }
        self.change(expected, |state| {
            let row = state.servers.get_mut(id_).ok_or(STALE)?;
            if !row.manifest.tools.iter().any(|t| t.name == tool_) {
                return Err(STALE);
            }
            Ok(row.revoked.insert(tool_.into()))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::DirBuilderExt, path::PathBuf};
    pub(super) struct Temp(PathBuf);
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    impl Temp {
        pub(super) fn new() -> Self {
            let mut nonce = [0u8; 16];
            getrandom::getrandom(&mut nonce).unwrap();
            let base = std::env::temp_dir()
                .canonicalize()
                .unwrap()
                .join(format!("lyra-mcp-metadata-{}", crate::hex(&nonce)));
            fs::DirBuilder::new().mode(0o700).create(&base).unwrap();
            let result = Self(base);
            for leaf in ["state", "home", "protected"] {
                fs::DirBuilder::new()
                    .mode(0o700)
                    .create(result.0.join(leaf))
                    .unwrap();
            }
            result
        }
        pub(super) fn open(&self) -> CleanMcp {
            CleanMcp::new(Arc::new(
                StateRoot::open(
                    &self.0.join("state"),
                    &self.0.join("protected"),
                    &self.0.join("home"),
                )
                .unwrap(),
            ))
        }
    }
    pub(super) const SAMPLE: &[u8]=br#"{"version":1,"id":"local","name":"Documents","description":"Local declarations","tools":[{"name":"read","description":"Read","inputSchema":{"type":"object","properties":{"name":{"type":"string"}},"required":["name"],"additionalProperties":false}},{"name":"search","description":"Search","inputSchema":{"type":"object"}}]}"#;
    #[test]
    fn manifest_state_durable_and_selective_revocation() {
        let temp = Temp::new();
        let owner = temp.open();
        let v = owner.register_manifest(0, SAMPLE).unwrap();
        assert_eq!(v["revision"], 1);
        assert_eq!(v["servers"][0]["manifest_sha256"], hash(SAMPLE));
        let fingerprint = v["servers"][0]["tools"][0]["declaration_sha256"].clone();
        assert_eq!(v["servers"][0]["enabled_intent"], false);
        assert!(owner.register_manifest(0, SAMPLE).is_err());
        owner.set_enabled(1, "local", true).unwrap();
        let v = owner.revoke(2, "local", "read").unwrap();
        assert_eq!(v["servers"][0]["tools"][0]["permission"], "revoked");
        assert_eq!(v["servers"][0]["tools"][1]["permission"], "unverified");
        drop(owner);
        let owner = temp.open();
        assert_eq!(owner.catalog().unwrap(), v);
        owner.set_enabled(3, "local", false).unwrap();
        let v = owner.set_enabled(4, "local", true).unwrap();
        assert_eq!(v["servers"][0]["tools"][1]["permission"], "revoked");
        assert_eq!(
            v["servers"][0]["tools"][0]["declaration_sha256"],
            fingerprint
        );
        assert_eq!(v["servers"][0]["invocation_supported"], false);
        let v = owner.register_manifest(5, SAMPLE).unwrap();
        assert_eq!(v["servers"][0]["enabled_intent"], false);
        assert_eq!(owner.remove(6, "local").unwrap()["servers"], json!([]));
    }
    #[test]
    fn reject_unknown_schema_configuration_and_tampered_state() {
        let m = Manifest::parse(SAMPLE).unwrap();
        let mut doc = serde_json::to_value(m).unwrap();
        doc["command"] = json!("not a declaration");
        assert!(Manifest::parse(&serde_json::to_vec(&doc).unwrap()).is_err());
        let mut doc = strict_json::parse(SAMPLE).unwrap();
        doc["tools"][0]["inputSchema"]["$ref"] = json!("not allowed");
        assert!(Manifest::parse(&serde_json::to_vec(&doc).unwrap()).is_err());
        let mut doc = strict_json::parse(SAMPLE).unwrap();
        doc["tools"][0]["inputSchema"]["required"] = json!(["absent"]);
        assert!(Manifest::parse(&serde_json::to_vec(&doc).unwrap()).is_err());
        let temp = Temp::new();
        let owner = temp.open();
        assert!(owner.register_manifest(0, b"{}").is_err());
        assert_eq!(owner.catalog().unwrap()["revision"], 0);
        owner.register_manifest(0, SAMPLE).unwrap();
        let raw = owner.root.read_clean_mcp().unwrap().unwrap();
        let mut data = strict_json::parse(&raw).unwrap();
        data["servers"]["local"]["grants"] = json!({"read":true});
        assert!(Catalog::decode(Some(&serde_json::to_vec(&data).unwrap())).is_err());
        assert_eq!(owner.catalog().unwrap()["revision"], 1);
    }
}
