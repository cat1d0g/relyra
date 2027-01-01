//! Shared bounded exact JSON for MCP values; independent of any transport. The host registry's existing
//! serde_json Value remains unchanged; do not activate arbitrary_precision
//! globally (its number visitor changes existing strict registry semantics).
//! Integer lexemes are never routed through f64, floats retain binary64 bits.
#[derive(Debug)]
pub struct JsonError(pub &'static str);
type Result<T> = std::result::Result<T, JsonError>;
use std::collections::BTreeMap;

pub const MAX_WIRE: usize = 512 * 1024;
const MAX_NODES: usize = 16000;
const MAX_DEPTH: usize = 30;
const PARSE_DEPTH: usize = 128;
// Envelope overhead must not consume the old result/argument node quota.
const PARSE_NODES: usize = MAX_NODES * 2;
const MAX_INT_DIGITS: usize = 4300; // existing Python 3.14 JSON integer conversion limit
fn invalid() -> JsonError {
    JsonError("Некорректный JSON MCP")
}

#[derive(Clone, PartialEq, Eq)]
pub enum Json {
    Null,
    Bool(bool),
    Int(String),
    Float(u64),
    String(String),
    Array(Vec<Json>),
    Object(BTreeMap<String, Json>),
}
impl Json {
    pub fn parse(raw: &[u8]) -> Result<Self> {
        if raw.len() > MAX_WIRE {
            return Err(JsonError("Ответ MCP слишком большой"));
        }
        let raw = raw.strip_prefix(b"\xef\xbb\xbf").unwrap_or(raw);
        let mut p = Parser {
            raw,
            at: 0,
            nodes: 0,
        };
        let v = p.value(0)?;
        p.white();
        if p.at != raw.len() {
            return Err(invalid());
        }
        Ok(v)
    }
    #[allow(dead_code)] // constructors reserved for the still-unlinked transport
    pub fn from_value(v: &serde_json::Value) -> Result<Self> {
        Self::parse(&serde_json::to_vec(v).map_err(|_| invalid())?)
    }
    #[allow(dead_code)] // constructors reserved for the still-unlinked transport
    pub fn string(v: impl Into<String>) -> Self {
        Self::String(v.into())
    }
    #[allow(dead_code)] // constructors reserved for the still-unlinked transport
    pub fn integer(v: i64) -> Self {
        Self::Int(v.to_string())
    }
    #[allow(dead_code)] // constructors reserved for the still-unlinked transport
    pub fn object<const N: usize>(pairs: [(&str, Self); N]) -> Self {
        Self::Object(pairs.into_iter().map(|(k, v)| (k.into(), v)).collect())
    }
    #[allow(dead_code)] // constructors reserved for the still-unlinked transport
    pub fn empty() -> Self {
        Self::Object(BTreeMap::new())
    }
    pub fn as_object(&self) -> Option<&BTreeMap<String, Json>> {
        if let Self::Object(v) = self {
            Some(v)
        } else {
            None
        }
    }
    pub fn as_array(&self) -> Option<&[Json]> {
        if let Self::Array(v) = self {
            Some(v)
        } else {
            None
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        if let Self::String(v) = self {
            Some(v)
        } else {
            None
        }
    }
    pub fn get(&self, k: &str) -> Option<&Json> {
        self.as_object()?.get(k)
    }
    #[allow(dead_code)] // reserved for the still-unlinked transport
    pub fn has(&self, k: &str) -> bool {
        self.get(k).is_some()
    }
    pub fn bounded(&self, limit: usize) -> Result<Vec<u8>> {
        self.check(0, &mut 0)?;
        let mut wire = Vec::new();
        self.write(&mut wire)?;
        if wire.len() > limit {
            return Err(JsonError("Ответ или запрос MCP слишком большой"));
        }
        Ok(wire)
    }
    /// Equivalent sorted-key compact JSON for the existing Python policy. The
    /// transport never uses this to grant a fingerprint; that remains owner
    /// policy. Float canonical parity is tested against an actual Python oracle.
    pub fn canonical(&self) -> Result<Vec<u8>> {
        let mut wire = Vec::new();
        self.write(&mut wire)?;
        Ok(wire)
    }
    fn check(&self, depth: usize, nodes: &mut usize) -> Result<()> {
        *nodes += 1;
        if depth > MAX_DEPTH || *nodes > MAX_NODES {
            return Err(JsonError("Слишком сложный JSON MCP"));
        }
        match self {
            Self::String(v) if v.contains('\0') => return Err(invalid()),
            Self::Float(bits) if !f64::from_bits(*bits).is_finite() => return Err(invalid()),
            Self::Array(a) => {
                for v in a {
                    v.check(depth + 1, nodes)?
                }
            }
            Self::Object(o) => {
                for (k, v) in o {
                    if k.contains('\0') {
                        return Err(invalid());
                    }
                    v.check(depth + 1, nodes)?
                }
            }
            _ => {}
        }
        Ok(())
    }
    fn write(&self, out: &mut Vec<u8>) -> Result<()> {
        match self {
            Self::Null => out.extend_from_slice(b"null"),
            Self::Bool(true) => out.extend_from_slice(b"true"),
            Self::Bool(false) => out.extend_from_slice(b"false"),
            Self::Int(v) => out.extend_from_slice(v.as_bytes()),
            Self::Float(bits) => {
                out.extend_from_slice(float_text(f64::from_bits(*bits))?.as_bytes())
            }
            Self::String(v) => {
                out.extend_from_slice(serde_json::to_string(v).map_err(|_| invalid())?.as_bytes())
            }
            Self::Array(a) => {
                out.push(b'[');
                for (i, v) in a.iter().enumerate() {
                    if i != 0 {
                        out.push(b',');
                    }
                    v.write(out)?;
                }
                out.push(b']');
            }
            Self::Object(o) => {
                out.push(b'{');
                for (i, (k, v)) in o.iter().enumerate() {
                    if i != 0 {
                        out.push(b',');
                    }
                    out.extend_from_slice(
                        serde_json::to_string(k).map_err(|_| invalid())?.as_bytes(),
                    );
                    out.push(b':');
                    v.write(out)?;
                }
                out.push(b'}');
            }
        }
        Ok(())
    }
}
// CPython and Rust shortest-roundtrip agree except exact ties (Rust may
// choose the away-from-zero decimal, Python the even last digit). Compare
// the binary64's exact odd mantissa/exponent with the midpoint using powers
// of 2 and 5; no rounding or arbitrary precision dependency required.
fn is_midpoint(n: f64, odd_decimal: u128, decimal_power: i32) -> bool {
    let bits = n.to_bits();
    let encoded_exp = ((bits >> 52) & 0x7ff) as i32;
    let fraction = bits & ((1u64 << 52) - 1);
    let (mantissa, exponent) = if encoded_exp == 0 {
        (fraction, -1074)
    } else {
        (fraction | (1u64 << 52), encoded_exp - 1023 - 52)
    };
    if mantissa == 0 {
        return false;
    }
    let shift = mantissa.trailing_zeros();
    let odd = u128::from(mantissa >> shift);
    let exp = exponent + shift as i32;
    if decimal_power >= 0 {
        let Some(five) = 5u128.checked_pow(decimal_power as u32) else {
            return false;
        };
        odd_decimal.checked_mul(five) == Some(odd) && exp == decimal_power - 1
    } else {
        let Some(five) = 5u128.checked_pow(decimal_power.unsigned_abs()) else {
            return false;
        };
        odd_decimal.is_multiple_of(five) && odd_decimal / five == odd && exp == decimal_power - 1
    }
}
fn float_text(n: f64) -> Result<String> {
    if !n.is_finite() {
        return Err(invalid());
    }
    if n == 0.0 {
        return Ok(if n.is_sign_negative() {
            "-0.0".into()
        } else {
            "0.0".into()
        });
    }
    let raw = format!("{:?}", n.abs());
    let (mantissa, exp) = match raw.split_once('e') {
        Some((m, e)) => (m, e.parse::<i32>().map_err(|_| invalid())?),
        None => (raw.as_str(), 0),
    };
    let fractional = mantissa.split_once('.').map_or(0, |(_, f)| f.len()) as i32;
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let mut d = digits.parse::<u128>().map_err(|_| invalid())?;
    let mut k = exp - fractional;
    while d.is_multiple_of(10) {
        d /= 10;
        k += 1;
    }
    if !d.is_multiple_of(2) {
        // Both candidate neighbours have the same spacing and the opposite
        // parity. Exactly one midpoint can equal this nonzero f64.
        if is_midpoint(n.abs(), 2 * d - 1, k) {
            d -= 1;
        } else if is_midpoint(n.abs(), 2 * d + 1, k) {
            d += 1;
        }
    }
    if d == 0 {
        return Err(invalid());
    }
    while d.is_multiple_of(10) {
        d /= 10;
        k += 1;
    }
    let digits = d.to_string();
    let sci = k + digits.len() as i32 - 1;
    let mut out = String::new();
    if n.is_sign_negative() {
        out.push('-');
    }
    if !(-4..16).contains(&sci) {
        out.push(digits.as_bytes()[0] as char);
        if digits.len() > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        out.push('e');
        out.push(if sci < 0 { '-' } else { '+' });
        out.push_str(&format!("{:02}", sci.unsigned_abs()));
    } else {
        let position = digits.len() as i32 + k;
        if position <= 0 {
            out.push_str("0.");
            out.push_str(&"0".repeat((-position) as usize));
            out.push_str(&digits);
        } else if position >= digits.len() as i32 {
            out.push_str(&digits);
            out.push_str(&"0".repeat((position - digits.len() as i32) as usize));
            out.push_str(".0");
        } else {
            let p = position as usize;
            out.push_str(&digits[..p]);
            out.push('.');
            out.push_str(&digits[p..]);
        }
    }
    Ok(out)
}
struct Parser<'a> {
    raw: &'a [u8],
    at: usize,
    nodes: usize,
}
impl Parser<'_> {
    fn white(&mut self) {
        while self
            .peek()
            .is_some_and(|b| matches!(b, b' ' | b'\t' | b'\n' | b'\r'))
        {
            self.at += 1;
        }
    }
    fn peek(&self) -> Option<u8> {
        self.raw.get(self.at).copied()
    }
    fn eat(&mut self, b: u8) -> bool {
        if self.peek() == Some(b) {
            self.at += 1;
            true
        } else {
            false
        }
    }
    fn literal(&mut self, v: &[u8], j: Json) -> Result<Json> {
        if self.raw[self.at..].starts_with(v) {
            self.at += v.len();
            Ok(j)
        } else {
            Err(invalid())
        }
    }
    fn string(&mut self) -> Result<String> {
        let start = self.at;
        if !self.eat(b'"') {
            return Err(invalid());
        }
        while let Some(b) = self.peek() {
            self.at += 1;
            if b == b'"' {
                return serde_json::from_slice(&self.raw[start..self.at]).map_err(|_| invalid());
            }
            if b == b'\\' {
                if self.peek().is_none() {
                    return Err(invalid());
                }
                self.at += 1;
            } else if b < 32 {
                return Err(invalid());
            }
        }
        Err(invalid())
    }
    fn digits(&mut self) -> usize {
        let start = self.at;
        while self.peek().is_some_and(|b| b.is_ascii_digit()) {
            self.at += 1;
        }
        self.at - start
    }
    fn number(&mut self) -> Result<Json> {
        let start = self.at;
        let negative = self.eat(b'-');
        let integer_start = self.at;
        if self.eat(b'0') {
            if self.peek().is_some_and(|b| b.is_ascii_digit()) {
                return Err(invalid());
            }
        } else if self.peek().is_some_and(|b| matches!(b, b'1'..=b'9')) {
            self.digits();
        } else {
            return Err(invalid());
        }
        let digits = self.at - integer_start;
        let mut float = false;
        if self.eat(b'.') {
            float = true;
            if self.digits() == 0 {
                return Err(invalid());
            }
        }
        if self.eat(b'e') || self.eat(b'E') {
            float = true;
            let _ = self.eat(b'+') || self.eat(b'-');
            if self.digits() == 0 {
                return Err(invalid());
            }
        }
        let raw = std::str::from_utf8(&self.raw[start..self.at]).map_err(|_| invalid())?;
        if float {
            let n = raw.parse::<f64>().map_err(|_| invalid())?;
            if !n.is_finite() {
                return Err(invalid());
            }
            Ok(Json::Float(n.to_bits()))
        } else {
            if digits > MAX_INT_DIGITS {
                return Err(invalid());
            }
            Ok(Json::Int(if negative && raw == "-0" {
                "0".into()
            } else {
                raw.into()
            }))
        }
    }
    fn value(&mut self, depth: usize) -> Result<Json> {
        self.white();
        self.nodes += 1;
        if depth > PARSE_DEPTH || self.nodes > PARSE_NODES {
            return Err(invalid());
        }
        match self.peek() {
            Some(b'n') => self.literal(b"null", Json::Null),
            Some(b't') => self.literal(b"true", Json::Bool(true)),
            Some(b'f') => self.literal(b"false", Json::Bool(false)),
            Some(b'"') => Ok(Json::String(self.string()?)),
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(b'[') => {
                self.at += 1;
                self.white();
                let mut a = Vec::new();
                if self.eat(b']') {
                    return Ok(Json::Array(a));
                }
                loop {
                    a.push(self.value(depth + 1)?);
                    self.white();
                    if self.eat(b']') {
                        break;
                    }
                    if !self.eat(b',') {
                        return Err(invalid());
                    }
                }
                Ok(Json::Array(a))
            }
            Some(b'{') => {
                self.at += 1;
                self.white();
                let mut o = BTreeMap::new();
                if self.eat(b'}') {
                    return Ok(Json::Object(o));
                }
                loop {
                    self.white();
                    let k = self.string()?;
                    self.white();
                    if !self.eat(b':') {
                        return Err(invalid());
                    }
                    let v = self.value(depth + 1)?;
                    if o.insert(k, v).is_some() {
                        return Err(invalid());
                    }
                    self.white();
                    if self.eat(b'}') {
                        break;
                    }
                    if !self.eat(b',') {
                        return Err(invalid());
                    }
                }
                Ok(Json::Object(o))
            }
            _ => Err(invalid()),
        }
    }
}
