//! Isolated, still unregistered guest status projection. Receives only a
//! fixed readiness command's stdout on stdin; no command/path/account/model/
//! provider input, file or network access. Host never receives the broad
//! daemon JSON. This is not permission or daemon process ownership evidence.
use serde::{
    de::{self, MapAccess, SeqAccess, Visitor},
    Deserialize,
};
use std::{
    collections::HashSet,
    fmt,
    io::{self, Read, Write},
};

const VERSION: &str = "0.22.3";
const STATUS_LIMIT: usize = 64 * 1024;
const SHORT_LIMIT: usize = 128;

#[derive(Clone, Copy, Eq, PartialEq)]
enum Mode {
    Version,
    Daemon,
    Marker,
}
impl Mode {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "version" => Some(Self::Version),
            "daemon" => Some(Self::Daemon),
            "marker" => Some(Self::Marker),
            _ => None,
        }
    }
    fn limit(self) -> usize {
        if self == Self::Daemon {
            STATUS_LIMIT
        } else {
            SHORT_LIMIT
        }
    }
}

// No arbitrary field value is retained. The parser consumes even unknown
// nested content, rejecting duplicate decoded keys at every object boundary.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Atom {
    Running,
    Reachable,
    LoopbackListener,
    PositivePid(u64),
    Other,
}
struct AtomVisitor;
impl<'de> Visitor<'de> for AtomVisitor {
    type Value = Atom;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("bounded JSON value")
    }
    fn visit_str<E: de::Error>(self, value: &str) -> Result<Atom, E> {
        Ok(match value {
            "running" => Atom::Running,
            "reachable" => Atom::Reachable,
            "127.0.0.1:6767" => Atom::LoopbackListener,
            _ => Atom::Other,
        })
    }
    fn visit_bool<E: de::Error>(self, _: bool) -> Result<Atom, E> {
        Ok(Atom::Other)
    }
    fn visit_u64<E: de::Error>(self, value: u64) -> Result<Atom, E> {
        Ok(if value > 0 {
            Atom::PositivePid(value)
        } else {
            Atom::Other
        })
    }
    fn visit_i64<E: de::Error>(self, value: i64) -> Result<Atom, E> {
        Ok(u64::try_from(value)
            .ok()
            .filter(|v| *v > 0)
            .map_or(Atom::Other, Atom::PositivePid))
    }
    fn visit_f64<E: de::Error>(self, _: f64) -> Result<Atom, E> {
        Ok(Atom::Other)
    }
    fn visit_unit<E: de::Error>(self) -> Result<Atom, E> {
        Ok(Atom::Other)
    }
    fn visit_none<E: de::Error>(self) -> Result<Atom, E> {
        Ok(Atom::Other)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Atom, A::Error> {
        while seq.next_element::<Atom>()?.is_some() {}
        Ok(Atom::Other)
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Atom, A::Error> {
        let mut keys = HashSet::new();
        while let Some(key) = map.next_key::<String>()? {
            if !keys.insert(key) {
                return Err(de::Error::custom("Duplicate key"));
            }
            let _ = map.next_value::<Atom>()?;
        }
        Ok(Atom::Other)
    }
}
impl<'de> Deserialize<'de> for Atom {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(AtomVisitor)
    }
}
#[derive(Default)]
struct Readiness {
    running: bool,
    reachable: bool,
    listening: bool,
    pid: Option<u64>,
}
struct ReadinessVisitor;
impl<'de> Visitor<'de> for ReadinessVisitor {
    type Value = Readiness;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("daemon readiness JSON object")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Readiness, A::Error> {
        let mut result = Readiness::default();
        let mut keys = HashSet::new();
        while let Some(key) = map.next_key::<String>()? {
            let value = map.next_value::<Atom>()?;
            match key.as_str() {
                "localDaemon" => result.running = value == Atom::Running,
                "connectedDaemon" => result.reachable = value == Atom::Reachable,
                "listen" => result.listening = value == Atom::LoopbackListener,
                "workerPid" => {
                    result.pid = if let Atom::PositivePid(pid) = value {
                        Some(pid)
                    } else {
                        None
                    }
                }
                _ => {}
            }
            if !keys.insert(key) {
                return Err(de::Error::custom("Duplicate key"));
            }
        }
        Ok(result)
    }
}
impl<'de> Deserialize<'de> for Readiness {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_map(ReadinessVisitor)
    }
}
fn canonical_pid(value: &str) -> Option<u64> {
    let pid = value.parse::<u64>().ok()?;
    (pid > 0 && pid.to_string() == value).then_some(pid)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum FilterError {
    Oversize,
    Malformed,
    NotRecognized,
}
fn filter(mode: Mode, raw: &[u8]) -> Result<Vec<u8>, FilterError> {
    if raw.len() > mode.limit() {
        return Err(FilterError::Oversize);
    }
    match mode {
        Mode::Version => {
            let value = std::str::from_utf8(raw).map_err(|_| FilterError::Malformed)?;
            if value.trim() == VERSION {
                Ok(format!("{VERSION}\n").into_bytes())
            } else {
                Err(FilterError::NotRecognized)
            }
        }
        Mode::Daemon => {
            let mut parser = serde_json::Deserializer::from_slice(
                raw.strip_prefix(b"\xef\xbb\xbf").unwrap_or(raw),
            );
            let out = Readiness::deserialize(&mut parser).map_err(|_| FilterError::Malformed)?;
            parser.end().map_err(|_| FilterError::Malformed)?;
            if !out.running || !out.reachable || !out.listening {
                return Ok(b"{}\n".to_vec());
            }
            let mut minimal = String::from(
                r#"{"localDaemon":"running","connectedDaemon":"reachable","listen":"127.0.0.1:6767""#,
            );
            if let Some(pid) = out.pid {
                minimal.push_str(&format!(r#","workerPid":{pid}"#));
            }
            minimal.push_str("}\n");
            Ok(minimal.into_bytes())
        }
        Mode::Marker => {
            let value = std::str::from_utf8(raw)
                .map_err(|_| FilterError::Malformed)?
                .trim_end_matches('\n');
            let (pid, name) = value.split_once(' ').ok_or(FilterError::NotRecognized)?;
            let pid = canonical_pid(pid).ok_or(FilterError::NotRecognized)?;
            let digest = name
                .strip_prefix("lyra-guest-")
                .and_then(|v| v.strip_suffix(".mjs"))
                .ok_or(FilterError::NotRecognized)?;
            if digest.len() != 64
                || !digest
                    .bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
            {
                return Err(FilterError::NotRecognized);
            }
            Ok(format!("{pid} lyra-guest-{digest}.mjs\n").into_bytes())
        }
    }
}
fn main() {
    let mut args = std::env::args_os().skip(1);
    let Some(mode) = args
        .next()
        .as_deref()
        .and_then(|n| n.to_str())
        .and_then(Mode::parse)
    else {
        std::process::exit(2)
    };
    if args.next().is_some() {
        std::process::exit(2);
    }
    let mut raw = Vec::new();
    if io::stdin()
        .lock()
        .take((mode.limit() + 1) as u64)
        .read_to_end(&mut raw)
        .is_err()
    {
        std::process::exit(2);
    }
    match filter(mode, &raw) {
        Ok(bytes) => {
            if io::stdout().lock().write_all(&bytes).is_err() {
                std::process::exit(2);
            }
        }
        Err(FilterError::NotRecognized) => std::process::exit(1),
        Err(_) => std::process::exit(2),
    }
}
#[cfg(test)]
#[path = "tests.rs"]
mod tests;
