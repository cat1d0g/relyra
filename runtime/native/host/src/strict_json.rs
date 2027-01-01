//! Owner compatibility wrappers around the shared duplicate-rejecting JSON visitor.
use serde_json::Value;
pub fn parse(raw: &[u8]) -> Result<Value, serde_json::Error> {
    lyra_runtime_core::strict_json::parse_utf8(raw.strip_prefix(b"\xef\xbb\xbf").unwrap_or(raw))
}

/// Python's legacy byte-oriented state reader autodetects UTF-8/16/32.
pub fn parse_state(raw: &[u8]) -> Option<Value> {
    let (width, big, skip) = if raw.starts_with(&[0, 0, 0xfe, 0xff]) {
        (4, true, 4)
    } else if raw.starts_with(&[0xff, 0xfe, 0, 0]) {
        (4, false, 4)
    } else if raw.starts_with(&[0xfe, 0xff]) {
        (2, true, 2)
    } else if raw.starts_with(&[0xff, 0xfe]) {
        (2, false, 2)
    } else if raw.len() >= 4 && raw[0] == 0 && raw[1] == 0 {
        (4, true, 0)
    } else if raw.len() >= 4 && raw[1] == 0 && raw[2] == 0 && raw[3] == 0 {
        (4, false, 0)
    } else if raw.len() >= 2 && raw[0] == 0 {
        (2, true, 0)
    } else if raw.len() >= 2 && raw[1] == 0 {
        (2, false, 0)
    } else {
        return parse(raw).ok();
    };
    let raw = &raw[skip..];
    let chunks = raw.chunks_exact(width);
    if !chunks.remainder().is_empty() {
        return None;
    }
    let decoded = if width == 2 {
        let units = chunks.map(|p| {
            let unit = [p[0], p[1]];
            if big {
                u16::from_be_bytes(unit)
            } else {
                u16::from_le_bytes(unit)
            }
        });
        char::decode_utf16(units)
            .collect::<std::result::Result<String, _>>()
            .ok()?
    } else {
        chunks
            .map(|p| {
                let unit = [p[0], p[1], p[2], p[3]];
                char::from_u32(if big {
                    u32::from_be_bytes(unit)
                } else {
                    u32::from_le_bytes(unit)
                })
            })
            .collect::<Option<String>>()?
    };
    lyra_runtime_core::strict_json::parse_utf8(decoded.as_bytes()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn duplicate_nested_and_order() {
        assert!(parse(br#"{"a":{"x":1,"x":2}}"#).is_err());
        assert!(parse(br#"{"a":1,"a":2}"#).is_err());
        let value = parse(br#"{"z":1,"a":2}"#).unwrap();
        assert_eq!(
            value.as_object().unwrap().keys().collect::<Vec<_>>(),
            ["z", "a"]
        );
    }
}
