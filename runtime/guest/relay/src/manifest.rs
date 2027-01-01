//! Strict host manifest validation. The Unicode case-folding table is
//! generated from Python's str.casefold (see README for regeneration).
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    io,
    sync::OnceLock,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Share {
    pub name: String,
    pub key: [u8; 16],
    pub writable: bool,
    pub common: bool,
}
#[derive(Debug)]
pub struct Manifest {
    pub username: String,
    pub shares: Vec<Share>,
}
fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Invalid share manifest")
}

fn casefold(name: &str) -> String {
    static TABLE: OnceLock<HashMap<char, &'static str>> = OnceLock::new();
    let table = TABLE.get_or_init(|| {
        include_str!("casefold.tsv")
            .lines()
            .map(|line| {
                let (key, value) = line.split_once('\t').unwrap();
                (
                    char::from_u32(u32::from_str_radix(key, 16).unwrap()).unwrap(),
                    value,
                )
            })
            .collect()
    });
    let mut result = String::new();
    for c in name.chars() {
        if let Some(value) = table.get(&c) {
            result.push_str(value)
        } else {
            result.push(c)
        }
    }
    result
}

pub fn parse(data: &[u8]) -> io::Result<Manifest> {
    let value: Value = serde_json::from_slice(data).map_err(|_| invalid())?;
    parse_value(value, false)
}
fn parse_value(value: Value, allow_empty: bool) -> io::Result<Manifest> {
    let object = value.as_object().ok_or_else(invalid)?;
    if object.keys().any(|k| k != "username" && k != "shares") {
        return Err(invalid());
    }
    let username = match object.get("username") {
        None => "ubuntu",
        Some(v) => v.as_str().ok_or_else(invalid)?,
    };
    let bytes = username.as_bytes();
    if bytes.is_empty()
        || bytes.len() > 32
        || username == "root"
        || !bytes[0].is_ascii_lowercase()
        || !bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_' || *b == b'-')
    {
        return Err(invalid());
    }
    let rows = object
        .get("shares")
        .and_then(Value::as_array)
        .ok_or_else(invalid)?;
    if (!allow_empty && rows.is_empty()) || rows.len() > 128 {
        return Err(invalid());
    }
    let mut names = HashSet::new();
    let mut keys = HashSet::new();
    let mut shares = Vec::with_capacity(rows.len());
    for row in rows {
        let o = row.as_object().ok_or_else(invalid)?;
        if o.len() != 3 + usize::from(o.contains_key("common"))
            || o.get("common").is_some_and(|v| v != true)
        {
            return Err(invalid());
        }
        let name = o.get("name").and_then(Value::as_str).ok_or_else(invalid)?;
        let key = o.get("key").and_then(Value::as_str).ok_or_else(invalid)?;
        let writable = o
            .get("writable")
            .and_then(Value::as_bool)
            .ok_or_else(invalid)?;
        if name.is_empty()
            || name == "."
            || name == ".."
            || name.len() > 255
            || name
                .chars()
                .any(|c| c < ' ' || c == '\u{7f}' || c == '/' || c == '\\')
            || !names.insert(casefold(name))
            || key.len() != 16
            || !key
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(invalid());
        }
        let key: [u8; 16] = key.as_bytes().try_into().unwrap();
        if !keys.insert(key) {
            return Err(invalid());
        }
        shares.push(Share {
            name: name.to_owned(),
            key,
            writable,
            common: o.get("common").is_some(),
        });
    }
    Ok(Manifest {
        username: username.to_owned(),
        shares,
    })
}

/// Catalog updates are additive. Already-open handles keep their original
/// mount identity; a refresh never changes the meaning of an existing key.
pub fn additions(known: &[&Share], current: Manifest, username: &str) -> io::Result<Vec<Share>> {
    if current.username != username {
        return Err(invalid());
    }
    let mut result = Vec::new();
    let mut names: HashSet<_> = known.iter().map(|s| casefold(&s.name)).collect();
    for share in current.shares {
        if let Some(previous) = known.iter().find(|s| s.key == share.key) {
            if **previous != share {
                return Err(invalid());
            }
        } else {
            if !names.insert(casefold(&share.name)) || known.len() + result.len() >= 128 {
                return Err(invalid());
            }
            result.push(share);
        }
    }
    Ok(result)
}

#[path = "manifest_live.rs"]
pub(crate) mod live;

#[path = "manifest_revocation.rs"]
pub(crate) mod revocation;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn validates_human_names_and_rejects_casefold_collisions() {
        let s = |name: &str, key: &str| json!({"name":name,"key":key,"writable":true});
        let a = s("Проект 🚀", "1234567890abcdef");
        let p = parse(&serde_json::to_vec(&json!({"shares":[a]})).unwrap()).unwrap();
        assert_eq!(p.username, "ubuntu");
        assert_eq!(p.shares[0].name, "Проект 🚀");
        for (one, two) in [
            ("Straße", "STRASSE"),
            ("Σ", "ς"),
            ("İ", "i\u{307}"),
            ("ﬀ", "ff"),
        ] {
            assert!(parse(
                &serde_json::to_vec(
                    &json!({"shares":[s(one,"1234567890abcdef"),s(two,"1234567890abcdee")]})
                )
                .unwrap()
            )
            .is_err());
        }
        for name in ["", "..", "x/y", "x\\y", "bad\nname", "\0"] {
            assert!(parse(
                &serde_json::to_vec(&json!({"shares":[s(name,"1234567890abcdef")]})).unwrap()
            )
            .is_err());
        }
    }
    #[test]
    fn refresh_is_additive_and_existing_keys_are_immutable() {
        let a = Share {
            name: "First".into(),
            key: *b"1234567890abcdef",
            writable: true,
            common: false,
        };
        let b = Share {
            name: "Second".into(),
            key: *b"1234567890abcdee",
            writable: false,
            common: false,
        };
        let make = |shares| Manifest {
            username: "ubuntu".into(),
            shares,
        };
        assert_eq!(
            additions(&[&a], make(vec![a.clone(), b.clone()]), "ubuntu").unwrap(),
            vec![b.clone()]
        );
        assert!(additions(
            &[&a],
            make(vec![Share {
                writable: false,
                ..a.clone()
            }]),
            "ubuntu"
        )
        .is_err());
        assert!(additions(
            &[&a],
            make(vec![Share {
                name: "FIRST".into(),
                ..b.clone()
            }]),
            "ubuntu"
        )
        .is_err());
        assert!(additions(&[&a], make(vec![a.clone()]), "other").is_err());
    }
    #[test]
    fn common_namespace_is_fixed_and_optional() {
        let manifest=parse(br#"{"shares":[{"name":"Downloads","key":"1234567890abcdef","writable":false,"common":true},{"name":"Project","key":"1234567890abcdee","writable":true}]}"#).unwrap();
        assert!(manifest.shares[0].common);
        assert!(!manifest.shares[1].common);
        assert!(parse(br#"{"shares":[{"name":"Downloads","key":"1234567890abcdef","writable":false,"common":"/etc"}]}"#).is_err());
        assert!(parse(br#"{"shares":[{"name":"Downloads","key":"1234567890abcdef","writable":false,"common":false}]}"#).is_err());
    }
    #[test]
    fn strict_schema() {
        let share = json!({"name":"p","key":"1234567890abcdef","writable":false});
        for name in [
            json!("../bad"),
            json!(""),
            json!("a/b"),
            json!(null),
            json!("a".repeat(33)),
        ] {
            assert!(parse(
                &serde_json::to_vec(&json!({"shares":[share.clone()],"username":name})).unwrap()
            )
            .is_err());
        }
        assert!(parse(br#"{"shares":[{"name":"p","key":"bad","writable":false}]}"#).is_err());
        assert!(parse(br#"{"shares":[{"name":"p","key":"1234567890abcdef","writable":false,"path":"/private"}]}"#).is_err());
        for data in [
            r#"{"shares":[]}"#,
            r#"{"shares":[{"name":"a","key":"1234567890abcdef","writable":1}]}"#,
            r#"{"username":"root","shares":[{"name":"a","key":"1234567890abcdef","writable":true}]}"#,
            r#"{"shares":[{"name":"a","key":"1234567890abcdef","writable":true}],"extra":1}"#,
            r#"{"shares":[{"name":"a","key":"1234567890abcdef","writable":true},{"name":"b","key":"1234567890abcdef","writable":false}]}"#,
        ] {
            assert!(parse(data.as_bytes()).is_err(), "{data}")
        }
    }
}
