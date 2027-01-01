//! Deterministic Unicode 16.0 parity for existing approved filesystem names.
//! No platform locale tables or lossy UTF-8 conversion. Distinct operations:
//! plain casefold (mount-name collisions) and NFC then casefold (file exclusion).
//! Bytes that CPython POSIX fsdecode would represent with surrogateescape are
//! inert normalization boundaries and returned unchanged. No path canonicalizing,
//! filesystem access, identity/policy matches or implicit NFKC are performed.
use std::sync::OnceLock;

pub const UNICODE_VERSION: &str = "16.0.0";

struct Tables {
    fold: Vec<(char, &'static str)>,
    decompose: Vec<(char, Vec<char>)>,
    combining: Vec<(char, u8)>,
    compose: Vec<((char, char), char)>,
}

fn scalar(hex: &str) -> char {
    char::from_u32(u32::from_str_radix(hex, 16).expect("reviewed Unicode scalar"))
        .expect("reviewed Unicode scalar")
}

fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let fold = include_str!("unicode_data/casefold.tsv")
            .lines()
            .map(|line| {
                let (code, value) = line.split_once('\t').expect("reviewed casefold row");
                (scalar(code), value)
            })
            .collect::<Vec<_>>();
        let decompose = include_str!("unicode_data/canonical.tsv")
            .lines()
            .map(|line| {
                let (code, values) = line.split_once('\t').expect("reviewed canonical row");
                (
                    scalar(code),
                    values.split_ascii_whitespace().map(scalar).collect(),
                )
            })
            .collect::<Vec<_>>();
        let combining = include_str!("unicode_data/combining.tsv")
            .lines()
            .map(|line| {
                let (code, value) = line.split_once('\t').expect("reviewed CCC row");
                (
                    scalar(code),
                    value.parse::<u8>().expect("reviewed CCC value"),
                )
            })
            .collect::<Vec<_>>();
        let compose = include_str!("unicode_data/composition.tsv")
            .lines()
            .map(|line| {
                let mut values = line.split('\t');
                let first = scalar(values.next().expect("reviewed first scalar"));
                let second = scalar(values.next().expect("reviewed second scalar"));
                let result = scalar(values.next().expect("reviewed composed scalar"));
                assert!(values.next().is_none());
                ((first, second), result)
            })
            .collect::<Vec<_>>();
        assert_eq!(
            (fold.len(), decompose.len(), combining.len(), compose.len()),
            (1557, 2081, 934, 961)
        );
        assert!(fold.windows(2).all(|w| w[0].0 < w[1].0));
        assert!(decompose.windows(2).all(|w| w[0].0 < w[1].0));
        assert!(combining.windows(2).all(|w| w[0].0 < w[1].0));
        assert!(compose.windows(2).all(|w| w[0].0 < w[1].0));
        Tables {
            fold,
            decompose,
            combining,
            compose,
        }
    })
}

pub fn casefold(text: &str) -> String {
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    let t = tables();
    let mut result = String::with_capacity(text.len());
    for c in text.chars() {
        if let Ok(index) = t.fold.binary_search_by_key(&c, |r| r.0) {
            result.push_str(t.fold[index].1);
        } else {
            result.push(c);
        }
    }
    result
}

const S_BASE: u32 = 0xac00;
const L_BASE: u32 = 0x1100;
const V_BASE: u32 = 0x1161;
const T_BASE: u32 = 0x11a7;
const L_COUNT: u32 = 19;
const V_COUNT: u32 = 21;
const T_COUNT: u32 = 28;
const N_COUNT: u32 = V_COUNT * T_COUNT;
const S_COUNT: u32 = L_COUNT * N_COUNT;

fn canonical_decompose(t: &Tables, c: char, out: &mut Vec<char>) {
    let n = c as u32;
    if (S_BASE..S_BASE + S_COUNT).contains(&n) {
        let index = n - S_BASE;
        out.push(char::from_u32(L_BASE + index / N_COUNT).unwrap());
        out.push(char::from_u32(V_BASE + (index % N_COUNT) / T_COUNT).unwrap());
        let trail = index % T_COUNT;
        if trail != 0 {
            out.push(char::from_u32(T_BASE + trail).unwrap());
        }
    } else if let Ok(index) = t.decompose.binary_search_by_key(&c, |r| r.0) {
        // Canonical decompositions are recursively expanded, including
        // singleton mappings and excluded recompositions.
        for &part in &t.decompose[index].1 {
            canonical_decompose(t, part, out);
        }
    } else {
        out.push(c);
    }
}

fn ccc(t: &Tables, c: char) -> u8 {
    t.combining
        .binary_search_by_key(&c, |r| r.0)
        .map_or(0, |i| t.combining[i].1)
}

fn compose_pair(t: &Tables, a: char, b: char) -> Option<char> {
    let (a_num, b_num) = (a as u32, b as u32);
    if (L_BASE..L_BASE + L_COUNT).contains(&a_num) && (V_BASE..V_BASE + V_COUNT).contains(&b_num) {
        return char::from_u32(S_BASE + (a_num - L_BASE) * N_COUNT + (b_num - V_BASE) * T_COUNT);
    }
    if (S_BASE..S_BASE + S_COUNT).contains(&a_num)
        && (a_num - S_BASE).is_multiple_of(T_COUNT)
        && (T_BASE + 1..T_BASE + T_COUNT).contains(&b_num)
    {
        return char::from_u32(a_num + b_num - T_BASE);
    }
    t.compose
        .binary_search_by_key(&(a, b), |r| r.0)
        .ok()
        .map(|i| t.compose[i].1)
}

/// Canonical NFC, never compatibility normalization. Stable CCC ordering is
/// done independently for each nonstarter run; equal classes never reorder.
pub fn nfc(text: &str) -> String {
    if text.is_ascii() {
        return text.to_owned();
    }
    let t = tables();
    let mut expanded = Vec::with_capacity(text.len());
    for c in text.chars() {
        canonical_decompose(t, c, &mut expanded);
    }
    let mut start = 0;
    for i in 0..expanded.len() {
        if ccc(t, expanded[i]) == 0 {
            if i - start > 1 {
                expanded[start..i].sort_by_key(|&c| ccc(t, c));
            }
            start = i + 1;
        }
    }
    if expanded.len() - start > 1 {
        expanded[start..].sort_by_key(|&c| ccc(t, c));
    }
    let mut composed: Vec<char> = Vec::with_capacity(expanded.len());
    let mut starter: Option<usize> = None;
    let mut last_class = 0;
    for c in expanded {
        let class = ccc(t, c);
        // A nonstarter of equal or higher class blocks composition. An
        // intervening nonstarter also blocks a later class-zero composition.
        if let Some((i, joined)) = starter.and_then(|i| {
            if last_class == 0 || last_class < class {
                compose_pair(t, composed[i], c).map(|joined| (i, joined))
            } else {
                None
            }
        }) {
            composed[i] = joined;
            // Successfully absorbed code points do not change the last
            // *uncomposed* combining class (including algorithmic Hangul).
            continue;
        }
        if class == 0 {
            starter = Some(composed.len());
        }
        composed.push(c);
        last_class = class;
    }
    composed.into_iter().collect()
}

pub fn nfc_casefold(text: &str) -> String {
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    // The existing contract is specifically NFC THEN fold, not fold THEN
    // NFC and not NFC(fold(NFC(text))). Casefold output may be decomposed.
    casefold(&nfc(text))
}

fn transform_bytes(input: &[u8], transform: fn(&str) -> String) -> Vec<u8> {
    let mut result = Vec::with_capacity(input.len());
    let mut rest = input;
    loop {
        match std::str::from_utf8(rest) {
            Ok(text) => {
                result.extend_from_slice(transform(text).as_bytes());
                return result;
            }
            Err(error) => {
                let good = error.valid_up_to();
                if good != 0 {
                    // The standard UTF-8 checker proves this prefix valid.
                    result.extend_from_slice(
                        transform(std::str::from_utf8(&rest[..good]).unwrap()).as_bytes(),
                    );
                }
                let invalid = error.error_len().unwrap_or(rest.len() - good);
                result.extend_from_slice(&rest[good..good + invalid]);
                rest = &rest[good + invalid..];
            }
        }
    }
}

/// Plain fold of POSIX filesystem bytes with exact surrogateescape behavior.
pub fn casefold_bytes(input: &[u8]) -> Vec<u8> {
    if input.is_ascii() {
        return input.to_ascii_lowercase();
    }
    transform_bytes(input, casefold)
}

/// Canonical NFC then fold of POSIX filesystem bytes. Invalid UTF-8 bytes
/// remain byte-for-byte; they break canonical combining sequences just like
/// the corresponding inert U+DC80..U+DCFF surrogateescape values in Python.
pub fn nfc_casefold_bytes(input: &[u8]) -> Vec<u8> {
    if input.is_ascii() {
        return input.to_ascii_lowercase();
    }
    transform_bytes(input, nfc_casefold)
}

/// Transforms raw POSIX filesystem bytes with the pinned Unicode contract.
/// Operation 0: plain fold. Operation 1: NFC then fold. A null output with
/// zero capacity queries the exact required length; insufficient capacity
/// returns that length without writing. Negative means invalid arguments.
/// Input/output memory belongs to the caller and is not retained.
///
/// # Safety
/// Non-null input must point to `len` readable bytes; non-null output must
/// point to `capacity` writable bytes. Both remain valid for this call.
#[no_mangle]
pub unsafe extern "C" fn lyra_unicode_transform(
    input: *const u8,
    len: usize,
    operation: u8,
    output: *mut u8,
    capacity: usize,
) -> isize {
    // Existing project/skill names and paths are much smaller. Bound the
    // FFI allocation itself too; never silently truncate a comparison key.
    if len > 1024 * 1024 || (input.is_null() && len != 0) || (output.is_null() && capacity != 0) {
        return -1;
    }
    let input = if len == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(input, len)
    };
    let transformed = match operation {
        0 => casefold_bytes(input),
        1 => nfc_casefold_bytes(input),
        _ => return -1,
    };
    let required = transformed.len();
    if !output.is_null() && capacity >= required && required != 0 {
        std::ptr::copy_nonoverlapping(transformed.as_ptr(), output, required);
    }
    required as isize
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distinct_operations_and_canonical_exclusions() {
        assert_eq!(UNICODE_VERSION, "16.0.0");
        assert_eq!(casefold("E\u{301}ßﬃ"), "e\u{301}ssffi");
        assert_eq!(nfc_casefold("E\u{301}ßﬃ"), "éssffi");
        assert_eq!(nfc("\u{212b}"), "Å");
        assert_eq!(nfc("\u{344}"), "\u{308}\u{301}");
        assert_eq!(nfc_casefold("İ"), "i\u{307}");
        assert_eq!(nfc("ﬃ"), "ﬃ");
    }
    #[test]
    fn ccc_sort_and_composition_blocking() {
        assert_eq!(nfc("A\u{315}\u{300}"), "À\u{315}");
        assert_eq!(nfc("\u{315}\u{300}"), "\u{300}\u{315}");
        assert_eq!(nfc("A\u{305}\u{301}"), "A\u{305}\u{301}");
        assert_eq!(nfc("\u{301}\u{300}"), "\u{301}\u{300}");
    }
    #[test]
    fn all_hangul_round_trip() {
        let t = tables();
        for cp in S_BASE..S_BASE + S_COUNT {
            let syllable = char::from_u32(cp).unwrap();
            let mut jamo = Vec::new();
            canonical_decompose(t, syllable, &mut jamo);
            let decomposed: String = jamo.into_iter().collect();
            assert_eq!(nfc(&decomposed), syllable.to_string());
            assert_eq!(nfc(&syllable.to_string()), syllable.to_string());
        }
        assert_eq!(nfc("\u{1100}\u{301}\u{1161}"), "\u{1100}\u{301}\u{1161}");
    }
    #[test]
    fn malformed_posix_bytes_are_not_replaced_or_joined() {
        assert_eq!(
            casefold_bytes(b"A\xff\xc3\x9f\xed\xa0\x80"),
            b"a\xffss\xed\xa0\x80"
        );
        assert_eq!(
            nfc_casefold_bytes(b"E\xcc\x81\xffE\xff\xcc\x81"),
            b"\xc3\xa9\xffe\xff\xcc\x81"
        );
        assert_eq!(
            nfc_casefold_bytes(b"A\xe2\x82Z\xf0\x9f"),
            b"a\xe2\x82z\xf0\x9f"
        );
        assert_eq!(nfc_casefold_bytes(b".ENV.\xff"), b".env.\xff");
    }
}

#[path = "project_projection.rs"]
pub mod project_projection;
