//! Pure MCP argument-schema validation. No transport, filesystem, path
//! rewriting, permission, fingerprint, quota, provider or invocation logic.
//! Equivalent supported legacy Python vocabulary, with explicit work budget
//! for exponential/recursive pathological schemas in the shared state worker.
use crate::{
    error::{Error, Result},
    mcp_json::{Json, MAX_WIRE},
};
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
};

const MAX_SCHEMA: usize = 24 * 1024;
const MAX_STEPS: usize = 262_144;
const MAX_DEPTH: usize = 40;
const UNSUPPORTED: &str = "Схема MCP содержит неподдерживаемые ограничения";
const BAD_SCHEMA: &str = "Некорректная схема MCP";
const BAD_TYPE: &str = "Некорректный тип схемы MCP";
const BAD_BOUNDS: &str = "Некорректные границы схемы MCP";
const MISMATCH: &str = "Аргументы не соответствуют схеме MCP";
const COMPLEX: &str = "Слишком сложная схема MCP";
fn project(s: &'static str) -> Error {
    Error::Project(s)
}
fn allowed(k: &str) -> bool {
    matches!(
        k,
        "title"
            | "description"
            | "default"
            | "examples"
            | "example"
            | "$schema"
            | "$id"
            | "$comment"
            | "$defs"
            | "definitions"
            | "deprecated"
            | "readOnly"
            | "writeOnly"
            | "format"
            | "type"
            | "properties"
            | "required"
            | "additionalProperties"
            | "items"
            | "enum"
            | "const"
            | "anyOf"
            | "oneOf"
            | "allOf"
            | "not"
            | "$ref"
            | "minLength"
            | "maxLength"
            | "minItems"
            | "maxItems"
            | "uniqueItems"
            | "minimum"
            | "maximum"
            | "exclusiveMinimum"
            | "exclusiveMaximum"
            | "minProperties"
            | "maxProperties"
    )
}
fn digits(i: &str) -> (bool, &str) {
    i.strip_prefix('-').map_or((false, i), |n| (true, n))
}
fn magnitude(a: &str, b: &str) -> Ordering {
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}
fn compare_int(a: &str, b: &str) -> Ordering {
    let (a_neg, a) = digits(a);
    let (b_neg, b) = digits(b);
    if a_neg != b_neg {
        return if a_neg {
            Ordering::Less
        } else {
            Ordering::Greater
        };
    }
    let c = magnitude(a, b);
    if a_neg {
        c.reverse()
    } else {
        c
    }
}
// Finite binary64 integer part is exactly representable. Formatting its
// truncated magnitude at zero fractional digits gives all integer digits,
// including large powers (>u128). Compare arbitrary decimal ints by sign,
// digit count and lexicographic value, NOT by conversion through f64.
fn compare_int_float(i: &str, f: f64) -> Ordering {
    let (negative, i) = digits(i);
    let f_negative = f < 0.0;
    if negative != f_negative {
        return if negative {
            Ordering::Less
        } else {
            Ordering::Greater
        };
    }
    let abs = f.abs();
    let whole = format!("{:.0}", abs.trunc());
    let mut c = magnitude(i, &whole);
    if c == Ordering::Equal && abs.fract() != 0.0 {
        c = Ordering::Less;
    }
    if negative {
        c.reverse()
    } else {
        c
    }
}
fn numeric(a: &Json, b: &Json) -> Result<Ordering> {
    match (a, b) {
        (Json::Int(a), Json::Int(b)) => Ok(compare_int(a, b)),
        (Json::Int(a), Json::Float(b)) => Ok(compare_int_float(a, f64::from_bits(*b))),
        (Json::Float(a), Json::Int(b)) => Ok(compare_int_float(b, f64::from_bits(*a)).reverse()),
        (Json::Float(a), Json::Float(b)) => f64::from_bits(*a)
            .partial_cmp(&f64::from_bits(*b))
            .ok_or_else(|| project(BAD_BOUNDS)),
        _ => Err(project(BAD_BOUNDS)),
    }
}
fn number_kind(j: &Json) -> bool {
    matches!(j, Json::Int(_) | Json::Float(_))
}
fn kind(name: &str, x: &Json) -> Option<bool> {
    Some(match name {
        "object" => matches!(x, Json::Object(_)),
        "array" => matches!(x, Json::Array(_)),
        "string" => matches!(x, Json::String(_)),
        "null" => matches!(x, Json::Null),
        "boolean" => matches!(x, Json::Bool(_)),
        "integer" => match x {
            Json::Int(_) => true,
            Json::Float(v) => f64::from_bits(*v).fract() == 0.0,
            _ => false,
        },
        "number" => number_kind(x),
        _ => return None,
    })
}

struct Validator<'a> {
    root: &'a Json,
    remaining: usize,
    memo: HashMap<(usize, usize, usize), bool>,
}
impl<'a> Validator<'a> {
    fn spend(&mut self, n: usize) -> Result<()> {
        self.remaining = self
            .remaining
            .checked_sub(n)
            .ok_or_else(|| project(COMPLEX))?;
        Ok(())
    }
    fn bytes(&mut self, n: usize) -> Result<()> {
        self.spend(n / 64 + 1)
    }
    // Canonical equality in the legacy policy distinguishes ints from floats,
    // including signed zero. Exact finite IEEE bits and normalized integer
    // strings correspond to unique canonical representations; nested objects
    // are sorted by string key, never evaluated using provider numeric coercion.
    fn same(&mut self, a: &Json, b: &Json) -> Result<bool> {
        self.spend(1)?;
        match (a, b) {
            (Json::Null, Json::Null) => Ok(true),
            (Json::Bool(a), Json::Bool(b)) => Ok(a == b),
            (Json::Float(a), Json::Float(b)) => Ok(a == b),
            (Json::Int(a), Json::Int(b)) | (Json::String(a), Json::String(b)) => {
                self.bytes(a.len().min(b.len()))?;
                Ok(a == b)
            }
            (Json::Array(a), Json::Array(b)) => {
                if a.len() != b.len() {
                    return Ok(false);
                }
                for (a, b) in a.iter().zip(b) {
                    if !self.same(a, b)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            (Json::Object(a), Json::Object(b)) => {
                if a.len() != b.len() {
                    return Ok(false);
                }
                for ((ak, av), (bk, bv)) in a.iter().zip(b) {
                    self.bytes(ak.len().min(bk.len()))?;
                    if ak != bk || !self.same(av, bv)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            _ => Ok(false),
        }
    }
    // Charge recursive canonical work before writing uniqueItems keys.
    fn charge_tree(&mut self, j: &Json) -> Result<()> {
        self.spend(1)?;
        match j {
            Json::String(v) | Json::Int(v) => self.bytes(v.len())?,
            Json::Array(v) => {
                for x in v {
                    self.charge_tree(x)?;
                }
            }
            Json::Object(v) => {
                for (k, x) in v {
                    self.bytes(k.len())?;
                    self.charge_tree(x)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    fn bounds(
        &mut self,
        s: &std::collections::BTreeMap<String, Json>,
        size: usize,
        lo: &str,
        hi: &str,
    ) -> Result<bool> {
        for (k, min) in [(lo, true), (hi, false)] {
            if let Some(j) = s.get(k) {
                let Json::Int(v) = j else {
                    return Err(project(BAD_BOUNDS));
                };
                if v.starts_with('-') {
                    return Err(project(BAD_BOUNDS));
                }
                self.bytes(v.len())?;
                let c = magnitude(&size.to_string(), v);
                if (min && c == Ordering::Less) || (!min && c == Ordering::Greater) {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }
    fn walk(&mut self, s: &'a Json, x: &'a Json, depth: usize) -> Result<bool> {
        self.spend(1)?;
        if depth > MAX_DEPTH {
            return Ok(false);
        }
        let key = (s as *const Json as usize, x as *const Json as usize, depth);
        if let Some(v) = self.memo.get(&key) {
            return Ok(*v);
        }
        let v = self.walk_inner(s, x, depth)?;
        self.memo.insert(key, v);
        Ok(v)
    }
    fn walk_inner(&mut self, s: &'a Json, x: &'a Json, depth: usize) -> Result<bool> {
        if let Json::Bool(v) = s {
            return Ok(*v);
        }
        let map = s.as_object().ok_or_else(|| project(UNSUPPORTED))?;
        self.spend(map.len())?;
        if map.keys().any(|k| !allowed(k)) {
            return Err(project(UNSUPPORTED));
        }
        if let Some(ref_value) = map.get("$ref") {
            let r = ref_value
                .as_str()
                .and_then(|v| v.strip_prefix("#/"))
                .ok_or_else(|| project("Внешние ссылки схемы MCP запрещены"))?;
            self.bytes(r.len())?;
            let mut target = self.root;
            for part in r.split('/') {
                self.spend(1)?;
                let decoded = part.replace("~1", "/").replace("~0", "~");
                target = target
                    .get(&decoded)
                    .ok_or_else(|| project("Некорректная ссылка схемы MCP"))?;
            }
            if !self.walk(target, x, depth + 1)? {
                return Ok(false);
            }
        }
        // Legacy evaluates every branch (including errors after a match).
        for k in ["allOf", "anyOf", "oneOf"] {
            if let Some(v) = map.get(k) {
                let choices = v
                    .as_array()
                    .filter(|a| !a.is_empty() && a.len() <= 32)
                    .ok_or_else(|| project(BAD_SCHEMA))?;
                let mut matches = 0;
                for choice in choices {
                    if self.walk(choice, x, depth + 1)? {
                        matches += 1;
                    }
                }
                if (k == "allOf" && matches != choices.len())
                    || (k == "anyOf" && matches == 0)
                    || (k == "oneOf" && matches != 1)
                {
                    return Ok(false);
                }
            }
        }
        if let Some(v) = map.get("not") {
            if self.walk(v, x, depth + 1)? {
                return Ok(false);
            }
        }
        if let Some(v) = map.get("const") {
            if !self.same(v, x)? {
                return Ok(false);
            }
        }
        if let Some(v) = map.get("enum") {
            let choices = v.as_array().ok_or_else(|| project(BAD_SCHEMA))?;
            let mut matched = false;
            for c in choices {
                if self.same(c, x)? {
                    matched = true;
                    break;
                }
            }
            if !matched {
                return Ok(false);
            }
        }
        if let Some(t) = map.get("type") {
            let choices = t.as_array().unwrap_or_else(|| std::slice::from_ref(t));
            if choices.is_empty() {
                return Err(project(BAD_TYPE));
            }
            let mut matched = false;
            for item in choices {
                self.spend(1)?;
                let a = item
                    .as_str()
                    .and_then(|name| kind(name, x))
                    .ok_or_else(|| project(BAD_TYPE))?;
                matched |= a;
            }
            if !matched {
                return Ok(false);
            }
        }
        match x {
            Json::Object(values) => {
                if !self.bounds(map, values.len(), "minProperties", "maxProperties")? {
                    return Ok(false);
                }
                let required = match map.get("required") {
                    None => &[][..],
                    Some(v) => v.as_array().ok_or_else(|| project(BAD_SCHEMA))?,
                };
                // Validate all types and properties before checking missing keys.
                for r in required {
                    self.spend(1)?;
                    if r.as_str().is_none() {
                        return Err(project(BAD_SCHEMA));
                    }
                }
                let props = map
                    .get("properties")
                    .map(|v| v.as_object().ok_or_else(|| project(BAD_SCHEMA)))
                    .transpose()?;
                if required
                    .iter()
                    .any(|v| !values.contains_key(v.as_str().expect("validated string")))
                {
                    return Ok(false);
                }
                for (k, v) in values {
                    self.bytes(k.len())?;
                    // Default additionalProperties is boolean true, no recursive
                    // validation constraints; preserve legacy depth cutoff.
                    let child = props
                        .and_then(|m| m.get(k))
                        .or_else(|| map.get("additionalProperties"));
                    if let Some(child) = child {
                        if !self.walk(child, v, depth + 1)? {
                            return Ok(false);
                        }
                    } else {
                        self.spend(1)?;
                        if depth + 1 > MAX_DEPTH {
                            return Ok(false);
                        }
                    }
                }
            }
            Json::Array(values) => {
                if !self.bounds(map, values.len(), "minItems", "maxItems")? {
                    return Ok(false);
                }
                if map.get("uniqueItems") == Some(&Json::Bool(true)) {
                    let mut keys = HashSet::with_capacity(values.len());
                    for v in values {
                        self.charge_tree(v)?;
                        let key = v.canonical()?;
                        self.bytes(key.len())?;
                        keys.insert(key);
                    }
                    if keys.len() != values.len() {
                        return Ok(false);
                    }
                }
                if let Some(items) = map.get("items") {
                    for v in values {
                        if !self.walk(items, v, depth + 1)? {
                            return Ok(false);
                        }
                    }
                }
            }
            Json::String(v) => {
                self.bytes(v.len())?;
                if !self.bounds(map, v.chars().count(), "minLength", "maxLength")? {
                    return Ok(false);
                }
            }
            Json::Int(_) | Json::Float(_) => {
                for k in ["minimum", "maximum", "exclusiveMinimum", "exclusiveMaximum"] {
                    if let Some(bound) = map.get(k) {
                        if !number_kind(bound) {
                            return Err(project(BAD_BOUNDS));
                        }
                        for n in [x, bound] {
                            if let Json::Int(v) = n {
                                self.bytes(v.len())?;
                            }
                        }
                        self.spend(5)?;
                        let c = numeric(x, bound)?;
                        if (k == "minimum" && c == Ordering::Less)
                            || (k == "maximum" && c == Ordering::Greater)
                            || (k == "exclusiveMinimum" && c != Ordering::Greater)
                            || (k == "exclusiveMaximum" && c != Ordering::Less)
                        {
                            return Ok(false);
                        }
                    }
                }
            }
            _ => {}
        }
        Ok(true)
    }
}
fn validate(schema: &Json, value: &Json) -> Result<()> {
    let mut validator = Validator {
        root: schema,
        remaining: MAX_STEPS,
        memo: HashMap::new(),
    };
    if validator.walk(schema, value, 0)? {
        Ok(())
    } else {
        Err(project(MISMATCH))
    }
}

/// Validate only the already admitted current declaration and exact parsed
/// arguments. This is planning/verification, never a transport authorization.
pub(crate) fn validate_plan(schema: &serde_json::Value, value: &Json) -> Result<()> {
    let schema = Json::from_value(schema)?;
    schema.bounded(MAX_SCHEMA)?;
    value.bounded(MAX_WIRE)?;
    validate(&schema, value)
}

/// Private inherited-worker operation: two canonical UTF-8 byte segments.
/// No result content is returned, and no data is persisted or echoed.
#[cfg(test)]
pub(crate) fn rpc(header: &serde_json::Value, body: &[u8]) -> Result<(serde_json::Value, Vec<u8>)> {
    let fields = header.as_object().ok_or(Error::Invalid)?;
    if fields.len() != 3
        || !fields.contains_key("id")
        || fields.get("op").and_then(serde_json::Value::as_str) != Some("mcp-validate-schema")
    {
        return Err(Error::Invalid);
    }
    let schema_len = fields
        .get("schema_len")
        .and_then(serde_json::Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
        .ok_or(Error::Invalid)?;
    if schema_len == 0
        || schema_len > MAX_SCHEMA
        || schema_len >= body.len()
        || body.len() - schema_len > MAX_WIRE
    {
        return Err(Error::Invalid);
    }
    let (s, x) = body.split_at(schema_len);
    let schema = Json::parse(s)?;
    let value = Json::parse(x)?;
    if schema.bounded(MAX_SCHEMA)? != s || value.bounded(MAX_WIRE)? != x {
        return Err(Error::Invalid);
    }
    validate(&schema, &value)?;
    Ok((serde_json::json!({"ok":true}), Vec::new()))
}
#[cfg(test)]
#[path = "mcp_schema_tests.rs"]
mod tests;
