//! Pure fixed-shape SDK receipt validation and projection. No transport,
//! filesystem, credentials, journal, authorization or process operations.
//! Existing official JS adapter supplies only flat string/bool JSON objects.
use std::{collections::BTreeMap, slice, str};

const LIMIT: usize = 24 * 1024;
const MAX_ROUTE: usize = 4 * (2 + 128);
const DENY: i32 = -1;
const ERROR_MESSAGE: &str = "Paseo did not confirm the requested operation.";
#[derive(Clone, Debug, Eq, PartialEq)]
enum Atom {
    Text(String),
    Bool(bool),
}
type Row = BTreeMap<String, Atom>;
type Check<T> = Result<T, ()>;

struct Parser<'a> {
    raw: &'a [u8],
    at: usize,
}
impl<'a> Parser<'a> {
    fn white(&mut self) {
        while self
            .raw
            .get(self.at)
            .is_some_and(|b| matches!(b, b' ' | b'\t' | b'\n' | b'\r'))
        {
            self.at += 1;
        }
    }
    fn take(&mut self, b: u8) -> Check<()> {
        self.white();
        if self.raw.get(self.at) != Some(&b) {
            return Err(());
        }
        self.at += 1;
        Ok(())
    }
    fn byte(&mut self) -> Check<u8> {
        let b = *self.raw.get(self.at).ok_or(())?;
        self.at += 1;
        Ok(b)
    }
    fn unit(&mut self) -> Check<u16> {
        let mut v = 0u16;
        for _ in 0..4 {
            let b = self.byte()?;
            let d = match b {
                b'0'..=b'9' => b - b'0',
                b'a'..=b'f' => b - b'a' + 10,
                b'A'..=b'F' => b - b'A' + 10,
                _ => return Err(()),
            };
            v = (v << 4) | u16::from(d);
        }
        Ok(v)
    }
    fn string(&mut self) -> Check<String> {
        self.take(b'"')?;
        let mut out = Vec::new();
        loop {
            match self.byte()? {
                b'"' => return String::from_utf8(out).map_err(|_| ()),
                b'\\' => match self.byte()? {
                    b'"' => out.push(b'"'),
                    b'\\' => out.push(b'\\'),
                    b'/' => out.push(b'/'),
                    b'b' => out.push(8),
                    b'f' => out.push(12),
                    b'n' => out.push(b'\n'),
                    b'r' => out.push(b'\r'),
                    b't' => out.push(b'\t'),
                    b'u' => {
                        let u = self.unit()?;
                        let cp = if (0xd800..=0xdbff).contains(&u) {
                            if self.byte()? != b'\\' || self.byte()? != b'u' {
                                return Err(());
                            }
                            let v = self.unit()?;
                            if !(0xdc00..=0xdfff).contains(&v) {
                                return Err(());
                            }
                            0x10000 + ((u as u32 - 0xd800) << 10) + (v as u32 - 0xdc00)
                        } else {
                            u as u32
                        };
                        let ch = char::from_u32(cp).ok_or(())?;
                        let mut buf = [0; 4];
                        out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                    }
                    _ => return Err(()),
                },
                0..=31 => return Err(()),
                b => out.push(b),
            }
        }
    }
    fn atom(&mut self) -> Check<Atom> {
        self.white();
        match self.raw.get(self.at) {
            Some(b'"') => Ok(Atom::Text(self.string()?)),
            Some(b't') if self.raw[self.at..].starts_with(b"true") => {
                self.at += 4;
                Ok(Atom::Bool(true))
            }
            Some(b'f') if self.raw[self.at..].starts_with(b"false") => {
                self.at += 5;
                Ok(Atom::Bool(false))
            }
            _ => Err(()),
        }
    }
    fn row(mut self) -> Check<Row> {
        self.take(b'{')?;
        let mut row = Row::new();
        self.white();
        if self.raw.get(self.at) == Some(&b'}') {
            self.at += 1;
        } else {
            loop {
                if row.len() >= 8 {
                    return Err(());
                }
                let key = self.string()?;
                self.take(b':')?;
                let val = self.atom()?;
                if row.insert(key, val).is_some() {
                    return Err(());
                }
                self.white();
                match self.byte()? {
                    b'}' => break,
                    b',' => {}
                    _ => return Err(()),
                }
            }
        }
        self.white();
        if self.at != self.raw.len() {
            return Err(());
        }
        Ok(row)
    }
}
fn parse(raw: &[u8]) -> Check<Row> {
    if raw.is_empty() || raw.len() > LIMIT {
        return Err(());
    }
    str::from_utf8(raw).map_err(|_| ())?;
    Parser { raw, at: 0 }.row()
}
fn exact(row: &Row, keys: &[&str]) -> bool {
    row.len() == keys.len() && keys.iter().all(|k| row.contains_key(*k))
}
fn text<'a>(row: &'a Row, key: &str) -> Check<&'a str> {
    match row.get(key) {
        Some(Atom::Text(s)) => Ok(s),
        _ => Err(()),
    }
}
fn flag(row: &Row, key: &str, value: bool) -> bool {
    row.get(key) == Some(&Atom::Bool(value))
}
fn id(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}
fn known(s: &str) -> bool {
    matches!(
        s,
        "starting"
            | "running"
            | "initializing"
            | "permission"
            | "timeout"
            | "unknown"
            | "idle"
            | "completed"
            | "error"
            | "closed"
            | "archived"
            | "cancelled"
            | "failed"
    )
}
fn summary(s: &str) -> bool {
    !s.trim().is_empty()
        && s.encode_utf16().count() <= 3000
        && s.chars()
            .all(|c| c == '\t' || c == '\n' || !(c < ' ' || c == '\u{7f}'))
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Kind {
    Status,
    Create,
    Cancel,
    Notify,
}
impl Kind {
    fn new(k: u32) -> Check<Self> {
        match k {
            1 => Ok(Self::Status),
            2 => Ok(Self::Create),
            3 => Ok(Self::Cancel),
            4 => Ok(Self::Notify),
            _ => Err(()),
        }
    }
}
const BASE: &[&str] = &[
    "ok",
    "sourceServerId",
    "targetServerId",
    "childId",
    "status",
];
const WITH_SUMMARY: &[&str] = &[
    "ok",
    "sourceServerId",
    "targetServerId",
    "childId",
    "status",
    "summary",
];
const SENT: &[&str] = &[
    "ok",
    "sourceServerId",
    "targetServerId",
    "childId",
    "status",
    "notified",
];
const DEFERRED: &[&str] = &[
    "ok",
    "sourceServerId",
    "targetServerId",
    "childId",
    "status",
    "notified",
    "deferred",
];
const DEFERRED_REPORT: &[&str] = &[
    "ok",
    "sourceServerId",
    "targetServerId",
    "childId",
    "status",
    "notified",
    "deferred",
    "summary",
];
#[derive(Debug, Eq, PartialEq)]
enum Receipt {
    NotSubmitted,
    Positive(Vec<u8>),
}
fn read_route(raw: &[u8]) -> Check<[&str; 4]> {
    if raw.len() > MAX_ROUTE {
        return Err(());
    }
    let mut remain = raw;
    let mut fields = [""; 4];
    for field in &mut fields {
        let b = remain.get(..2).ok_or(())?;
        let len = u16::from_le_bytes([b[0], b[1]]) as usize;
        remain = &remain[2..];
        if len > 128 || remain.len() < len {
            return Err(());
        }
        *field = str::from_utf8(&remain[..len]).map_err(|_| ())?;
        remain = &remain[len..];
        if !field.is_empty() && !id(field) {
            return Err(());
        }
    }
    if !remain.is_empty() {
        return Err(());
    }
    Ok(fields)
}
fn pack(out: &mut Vec<u8>, s: &str) -> Check<()> {
    let n = u16::try_from(s.len()).map_err(|_| ())?;
    out.extend_from_slice(&n.to_le_bytes());
    out.extend_from_slice(s.as_bytes());
    Ok(())
}
fn project(kind: Kind, exit: i32, raw: &[u8], expected: [&str; 4]) -> Check<Receipt> {
    let r = parse(raw)?;
    if exit == 1
        && kind == Kind::Create
        && flag(&r, "ok", false)
        && text(&r, "disposition") == Ok("not_submitted")
    {
        // Previous exact minimal receipt is accepted; official JS adds its
        // fixed error and ASCII fault code. No unknown or partial fields.
        if exact(&r, &["ok", "disposition"])
            || (exact(&r, &["ok", "disposition", "code", "error"])
                && id(text(&r, "code")?)
                && text(&r, "error")? == ERROR_MESSAGE)
        {
            return Ok(Receipt::NotSubmitted);
        }
        return Err(());
    }
    if exit != 0 || !flag(&r, "ok", true) {
        return Err(());
    }
    let [parent, src, dst, child] = expected;
    let (a, b, c, state) = (
        text(&r, "sourceServerId")?,
        text(&r, "targetServerId")?,
        text(&r, "childId")?,
        text(&r, "status")?,
    );
    if !id(parent)
        || !id(a)
        || !id(b)
        || !id(c)
        || c == parent
        || (!src.is_empty() && a != src)
        || (!dst.is_empty() && b != dst)
        || (!child.is_empty() && c != child)
    {
        return Err(());
    }
    if kind != Kind::Create && (src.is_empty() || dst.is_empty() || child.is_empty()) {
        return Err(());
    }
    let report = r.get("summary").map(|_| text(&r, "summary")).transpose()?;
    let mut flags = 0u8;
    match kind {
        Kind::Create => {
            if !child.is_empty() || !exact(&r, BASE) || state != "starting" {
                return Err(());
            }
        }
        Kind::Status => {
            if !known(state)
                || !(exact(&r, BASE) || exact(&r, WITH_SUMMARY))
                || (state == "idle") != report.is_some()
            {
                return Err(());
            }
        }
        Kind::Cancel => {
            if !matches!(state, "closed" | "archived" | "error") || !exact(&r, BASE) {
                return Err(());
            }
        }
        Kind::Notify => {
            if !matches!(state, "idle" | "closed" | "error" | "archived") {
                return Err(());
            }
            if exact(&r, SENT) && flag(&r, "notified", true) {
                flags |= 2;
            } else if (exact(&r, DEFERRED) || exact(&r, DEFERRED_REPORT))
                && flag(&r, "notified", false)
                && flag(&r, "deferred", true)
                && (state == "idle") == report.is_some()
            {
                flags |= 4;
            } else {
                return Err(());
            }
        }
    }
    if let Some(s) = report {
        if !summary(s) || state != "idle" {
            return Err(());
        }
        flags |= 1;
    }
    let mut out = vec![flags];
    for s in [a, b, c, state, report.unwrap_or("")] {
        pack(&mut out, s)?;
    }
    Ok(Receipt::Positive(out))
}
/// In-process fixed receipt data only. Positive length is a binary projection;
/// zero is witnessed pre-submit create failure; negative is uncertain/invalid.
/// No result is published to the state worker by this function.
/// # Safety
/// The two input buffers and output are valid for their sizes during this call;
/// output is disjoint from both immutable inputs. All pointers belong to caller.
#[no_mangle]
pub unsafe extern "C" fn lyra_sdk_receipt(
    kind: u32,
    exit: i32,
    raw: *const u8,
    len: usize,
    route: *const u8,
    route_len: usize,
    out: *mut u8,
    cap: usize,
) -> i32 {
    if raw.is_null()
        || route.is_null()
        || out.is_null()
        || len == 0
        || len > LIMIT
        || route_len > MAX_ROUTE
        || !(1..=LIMIT).contains(&cap)
    {
        return DENY;
    }
    let result = Kind::new(kind).and_then(|k| {
        read_route(slice::from_raw_parts(route, route_len))
            .and_then(|r| project(k, exit, slice::from_raw_parts(raw, len), r))
    });
    match result {
        Ok(Receipt::NotSubmitted) => 0,
        Ok(Receipt::Positive(b)) if b.len() <= cap => {
            std::ptr::copy_nonoverlapping(b.as_ptr(), out, b.len());
            b.len() as i32
        }
        _ => DENY,
    }
}
#[cfg(test)]
mod tests;
