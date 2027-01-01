//! Shared native skill registry shape validation. Ordinary and staged readers
//! reuse the reviewed importer path policy; the state writer passes its existing
//! path checker and error constructor unchanged. No registry I/O or writer here.
use std::{collections::BTreeSet, io};
pub const SKILL_REVISION: u64 = (1_u64 << 53) - 1;
const ENTRIES: usize = 4096;
const BYTES: u64 = 512 * 1024 * 1024;
pub fn skill_keys(v: &serde_json::Value, fields: &[&str]) -> bool {
    v.as_object()
        .is_some_and(|o| o.len() == fields.len() && fields.iter().all(|f| o.contains_key(*f)))
}
pub fn skill_id(s: &str) -> bool {
    (1..=48).contains(&s.len())
        && s.as_bytes()[0].is_ascii_lowercase()
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !matches!(s, "dispatch" | "dispatch-leader" | "dispatch-worker")
}
fn skill_line(s: &str, max: usize) -> bool {
    !s.is_empty()
        && s.chars().count() <= max
        && s.trim() == s
        && !s.chars().any(|c| (c as u32) < 32 || c == '\u{7f}')
}
fn row<E>(
    key: &str,
    row: &serde_json::Value,
    invalid: &impl Fn() -> E,
    path: &impl Fn(&str) -> Result<(), E>,
) -> Result<(), E> {
    if !skill_id(key)
        || row["id"].as_str() != Some(key)
        || !row["enabled"].is_boolean()
        || !row["name"].as_str().is_some_and(|s| skill_line(s, 80))
        || !row["description"]
            .as_str()
            .is_some_and(|s| skill_line(s, 300))
    {
        return Err(invalid());
    }
    let providers = row["providers"].as_array().ok_or_else(invalid)?;
    let mut seen = std::collections::HashSet::new();
    if providers.len() > 16
        || providers.iter().any(|v| {
            !v.as_str().is_some_and(|s| {
                (1..=48).contains(&s.len())
                    && s.as_bytes()[0].is_ascii_lowercase()
                    && s.bytes().all(|b| {
                        b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b)
                    })
                    && seen.insert(s)
            })
        })
    {
        return Err(invalid());
    }
    if skill_keys(
        row,
        &["id", "name", "description", "providers", "enabled", "body"],
    ) {
        let body = row["body"].as_str().ok_or_else(invalid)?;
        if body.trim().is_empty()
            || body.len() > 16 * 1024
            || body
                .chars()
                .any(|c| (c as u32) < 32 && !matches!(c, '\t' | '\r' | '\n') || c == '\u{7f}')
        {
            return Err(invalid());
        }
    } else if skill_keys(
        row,
        &[
            "id",
            "name",
            "description",
            "providers",
            "enabled",
            "bundle",
        ],
    ) {
        let b = &row["bundle"];
        if !providers.is_empty()
            || !skill_keys(b, &["main", "files", "bytes"])
            || !b["files"]
                .as_u64()
                .is_some_and(|n| (1..=ENTRIES as u64).contains(&n))
            || !b["bytes"]
                .as_u64()
                .is_some_and(|n| (1..=BYTES).contains(&n))
        {
            return Err(invalid());
        }
        let main = b["main"].as_str().ok_or_else(invalid)?;
        path(main)?;
    } else {
        return Err(invalid());
    }
    Ok(())
}
pub fn validate<E>(
    v: &serde_json::Value,
    invalid: impl Fn() -> E,
    path: impl Fn(&str) -> Result<(), E>,
) -> Result<(), E> {
    if !skill_keys(v, &["version", "revision", "skills"])
        || v["version"].as_u64() != Some(1)
        || !v["revision"].as_u64().is_some_and(|r| r <= SKILL_REVISION)
    {
        return Err(invalid());
    }
    let rows = v["skills"].as_object().ok_or_else(&invalid)?;
    if rows.len() > 64 {
        return Err(invalid());
    }
    for (key, record) in rows {
        row(key, record, &invalid, &path)?;
    }
    Ok(())
}

/// Native read-only acceptance: exact existing schema, bounded strict UTF-8;
/// manually-written signed-zero revision and invalid scalar display strings
/// were never accepted by the native writer and fail closed (no fallback).
pub fn enabled_ids(raw: Option<&[u8]>) -> io::Result<BTreeSet<String>> {
    let invalid = || io::Error::from_raw_os_error(libc::EIO);
    let v = match raw {
        None => return Ok(BTreeSet::new()),
        Some(raw)
            if raw.len() <= crate::skill_view::MAX_REGISTRY
                && !raw.starts_with(b"\xef\xbb\xbf") =>
        {
            crate::strict_json::parse_utf8(raw).map_err(|_| invalid())?
        }
        _ => return Err(invalid()),
    };
    validate(&v, invalid, |main| {
        crate::skill_ingest::bundle_main(main).map_err(|_| invalid())
    })?;
    let rows = v["skills"].as_object().ok_or_else(invalid)?;
    Ok(rows
        .iter()
        .filter(|(_, row)| row.get("bundle").is_some() && row["enabled"] == true)
        .map(|(id, _)| id.clone())
        .collect())
}
