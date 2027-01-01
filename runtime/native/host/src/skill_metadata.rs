//! Owner-selected directory package metadata, independent of archive decoding.
//! Read the copied Markdown by pinned FD, validate all UTF-8/control bytes, and
//! retain at most 32,768 characters of frontmatter. No actions in the text run.
use crate::error::{Error, Result};
use lyra_runtime_core::{other_category, owner_package_path, unicode::casefold, DirectoryImport};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs::File, io::Read, sync::OnceLock};

const HEADER: usize = 32768;
const READ: usize = 128 * 1024;
const INVALID: Error = Error::Project("Не удалось прочитать пакет навыка; импорт отменён.");
const CONTROL: Error = Error::Project("Основной Markdown содержит управляющие символы.");
const EMPTY: Error = Error::Project("Основной Markdown пуст.");

fn py_space(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}')
}
fn py_trim(s: &str) -> &str {
    s.trim_matches(py_space)
}
fn line(s: Option<&str>, fallback: &str, max: usize) -> String {
    let cleaned: String = s
        .unwrap_or_default()
        .chars()
        .map(|c| if other_category(c) { ' ' } else { c })
        .collect();
    let joined = cleaned
        .split(py_space)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let truncated: String = joined.chars().take(max).collect();
    let trimmed = py_trim(&truncated);
    if trimmed.is_empty() {
        fallback.to_owned()
    } else {
        trimmed.to_owned()
    }
}
fn py_lines(s: &str) -> Vec<&str> {
    let mut result = Vec::new();
    let mut start = 0;
    let mut chars = s.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if matches!(
            c,
            '\r' | '\n' | '\u{b}' | '\u{c}' | '\u{1c}'
                ..='\u{1e}' | '\u{85}' | '\u{2028}' | '\u{2029}'
        ) {
            result.push(&s[start..i]);
            start = i + c.len_utf8();
            if c == '\r' && chars.peek().is_some_and(|(_, n)| *n == '\n') {
                chars.next();
                start += 1;
            }
        }
    }
    if start < s.len() {
        result.push(&s[start..]);
    }
    result
}
fn code_unit(b: &[u8]) -> Option<u16> {
    if b.len() < 6 || b[0..2] != *b"\\u" {
        return None;
    }
    u16::from_str_radix(std::str::from_utf8(&b[2..6]).ok()?, 16).ok()
}
// json.loads accepts unpaired escaped surrogates. The old display cleaner
// replaces their Unicode category C with spaces. Normalize only these
// valid unpaired escapes before the strict JSON-string decoder, leaving
// malformed syntax, paired scalars and escaped backslashes to serde.
fn quoted(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 1;
    out.push(b'"');
    while i < b.len() {
        if b[i] == b'"' {
            out.extend_from_slice(&b[i..]);
            break;
        }
        if b[i] == b'\\' {
            if let Some(unit) = code_unit(&b[i..]) {
                if (0xd800..=0xdbff).contains(&unit) {
                    if code_unit(&b[i + 6..]).is_some_and(|n| (0xdc00..=0xdfff).contains(&n)) {
                        out.extend_from_slice(&b[i..i + 12]);
                        i += 12;
                        continue;
                    }
                    out.push(b' ');
                    i += 6;
                    continue;
                }
                if (0xdc00..=0xdfff).contains(&unit) {
                    out.push(b' ');
                    i += 6;
                    continue;
                }
            }
            if i + 1 < b.len() {
                out.extend_from_slice(&b[i..i + 2]);
                i += 2;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    serde_json::from_slice::<String>(&out).unwrap_or_default()
}
fn scalar(s: &str) -> String {
    let s = py_trim(s);
    if s.starts_with('"') {
        return quoted(s);
    }
    if s.starts_with('\'') {
        return if s.len() > 1 && s.ends_with('\'') {
            s[1..s.len() - 1].replace("''", "'")
        } else {
            String::new()
        };
    }
    if s.starts_with(['[', '{', '!', '&', '*', '|', '>']) {
        return String::new();
    }
    py_trim(s.split_once(" #").map_or(s, |(head, _)| head)).to_owned()
}
fn frontmatter(s: &str) -> (Option<String>, Option<String>) {
    let lines = py_lines(s);
    if !lines.first().is_some_and(|s| py_trim(s) == "---") {
        return (None, None);
    }
    let Some(end) = lines
        .iter()
        .skip(1)
        .position(|s| py_trim(s) == "---")
        .map(|n| n + 1)
    else {
        return (None, None);
    };
    let (mut name, mut description) = (None, None);
    let mut i = 1;
    while i < end {
        let entry = lines[i];
        i += 1;
        let (target, value) = if let Some(v) = entry.strip_prefix("name:") {
            (&mut name, v)
        } else if let Some(v) = entry.strip_prefix("description:") {
            (&mut description, v)
        } else {
            continue;
        };
        if target.is_some() {
            return (None, None);
        }
        let v = py_trim(value);
        let value = if matches!(v, "|" | "|-" | "|+" | ">" | ">-" | ">+") {
            let start = i;
            while i < end && (lines[i].is_empty() || lines[i].chars().next().is_some_and(py_space))
            {
                i += 1;
            }
            lines[start..i]
                .iter()
                .map(|s| py_trim(s))
                .collect::<Vec<_>>()
                .join(" ")
        } else {
            scalar(value)
        };
        *target = Some(value);
    }
    (name, description)
}
fn ascii_table() -> &'static [(char, Vec<u8>)] {
    static TABLE: OnceLock<Vec<(char, Vec<u8>)>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let rows: Vec<_> = include_str!("skill_nfkd_ascii.tsv")
            .lines()
            .filter(|s| !s.starts_with('#'))
            .map(|s| {
                let (c, b) = s.split_once('\t').expect("pinned Unicode projection");
                let c = char::from_u32(u32::from_str_radix(c, 16).expect("Unicode scalar"))
                    .expect("Unicode scalar");
                let bytes = (0..b.len())
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&b[i..i + 2], 16).expect("ASCII byte"))
                    .collect::<Vec<_>>();
                assert!(bytes.iter().all(u8::is_ascii));
                (c, bytes)
            })
            .collect();
        assert_eq!(rows.len(), 2166);
        assert!(rows.windows(2).all(|w| w[0].0 < w[1].0));
        rows
    })
}
fn slug(name: &str) -> String {
    let mut ascii = Vec::new();
    let table = ascii_table();
    for c in name.chars() {
        if c.is_ascii() {
            ascii.push(c as u8);
        } else if let Ok(i) = table.binary_search_by_key(&c, |r| r.0) {
            ascii.extend_from_slice(&table[i].1);
        }
    }
    let mut result = String::new();
    let mut separator = false;
    for b in ascii {
        if b.is_ascii_alphanumeric() {
            if separator && !result.is_empty() {
                result.push('-');
            }
            result.push(b.to_ascii_lowercase() as char);
            separator = false;
        } else {
            separator = true;
        }
    }
    if !result
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphabetic)
    {
        result = format!(
            "skill-{}",
            &crate::hex(&Sha256::digest(name.as_bytes()))[..12]
        );
    }
    result.truncate(result.len().min(48));
    result.trim_end_matches('-').to_owned()
}

pub(crate) fn selected<'a>(
    receipt: &'a DirectoryImport,
    main: Option<&str>,
) -> Result<(&'a str, u64)> {
    if receipt.files.is_empty() {
        return Err(Error::Project("Пакет навыка пуст."));
    }
    let md = |p: &str| casefold(p.rsplit('/').next().unwrap_or_default()).ends_with(".md");
    if let Some(main) = main {
        owner_package_path(main).map_err(Error::Project)?;
        return receipt
            .files
            .iter()
            .find(|(p, _)| p == main && md(p))
            .map(|(p, n)| (p.as_str(), *n))
            .ok_or(Error::Project(
                "Выбранный Markdown-файл не найден в пакете навыка.",
            ));
    }
    if let Some((p, n)) = receipt.files.iter().find(|(p, _)| p == "SKILL.md") {
        return Ok((p, *n));
    }
    let mut candidates = receipt
        .files
        .iter()
        .filter(|(p, _)| casefold(p.rsplit('/').next().unwrap_or_default()) == "skill.md");
    let (p, n) = candidates.next().ok_or(Error::Project(
        "Выберите основной Markdown-файл навыка (SKILL.md).",
    ))?;
    if candidates.next().is_some() {
        return Err(Error::Project(
            "Выберите основной Markdown-файл навыка (SKILL.md).",
        ));
    }
    Ok((p, *n))
}

fn append_decoded(header: &mut String, count: &mut usize, first: &mut bool, s: &str) -> Result<()> {
    for c in s.chars() {
        if *first {
            *first = false;
            if c == '\u{feff}' {
                continue;
            }
        }
        if (c as u32) < 32 && !matches!(c, '\t' | '\r' | '\n') || c == '\u{7f}' {
            return Err(CONTROL);
        }
        if *count < HEADER {
            header.push(c);
            *count += 1;
        }
    }
    Ok(())
}
pub(crate) fn read_header(mut file: &File, size: u64) -> Result<String> {
    let mut header = String::new();
    let mut count = 0;
    let mut first = true;
    let mut buf = vec![0; READ + 3];
    let mut tail = 0;
    let mut seen = 0_u64;
    loop {
        let n = match file.read(&mut buf[tail..tail + READ]) {
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(INVALID),
            Ok(n) => n,
        };
        if n == 0 {
            break;
        }
        seen = seen.checked_add(n as u64).ok_or(INVALID)?;
        if seen > size {
            return Err(INVALID);
        }
        let end = tail + n;
        let valid = match std::str::from_utf8(&buf[..end]) {
            Ok(_) => end,
            Err(e) if e.error_len().is_none() => e.valid_up_to(),
            Err(_) => return Err(INVALID),
        };
        append_decoded(
            &mut header,
            &mut count,
            &mut first,
            std::str::from_utf8(&buf[..valid]).map_err(|_| INVALID)?,
        )?;
        tail = end - valid;
        if tail > 3 {
            return Err(INVALID);
        }
        buf.copy_within(valid..end, 0);
    }
    if seen != size || tail != 0 {
        return Err(INVALID);
    }
    if py_trim(&header).is_empty() {
        return Err(EMPTY);
    }
    Ok(header)
}
pub(crate) fn row(header: &str, fallback: &str, main: &str, receipt: &DirectoryImport) -> Value {
    let (name, description) = frontmatter(header);
    let name = line(name.as_deref(), &line(Some(fallback), "Навык", 80), 80);
    let desc = line(description.as_deref(), "Импортированный пакет навыка.", 300);
    json!({"id":slug(&name),"name":name,"description":desc,"providers":[],"enabled":false,
           "bundle":{"main":main,"files":receipt.files.len(),"bytes":receipt.bytes}})
}
