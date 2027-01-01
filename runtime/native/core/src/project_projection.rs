//! Legitimate approved project-mount path mapping only. No host discovery,
//! hostname/home/temp/username/IP/MAC/device transformations, diagnostic
//! escaping, arbitrary path aliases, network or filesystem authority.
//! The caller supplies already-admitted project roots and same-name
//! canonical guest mount paths. Ordinary full HostText compatibility is
//! intentionally NOT claimed. This module is a pure byte transformer over
//! a caller-owned version-checked read source; never opens a path/descriptor.
use super::{canonical_decompose, ccc, nfc, tables};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fmt, io,
    sync::Arc,
};

pub const BLOCK: usize = 128 * 1024;
pub const MAX_EDIT: usize = 64 * 1024 * 1024;
const MAX_ROOTS: usize = 128;
const MAX_ROOT_BYTES: usize = 4096;
const MAX_VARIANT_BYTES: usize = 16384;
const MAX_ALIAS_BYTES: usize = 1024 * 1024;
const MAX_INDEX_OFFSETS: usize = 262144;
const GUEST_ROOT: &str = "/home/ubuntu/projects/";
const NONE: u16 = u16::MAX;

#[derive(Debug)]
pub enum ProjectionError {
    InvalidAlias,
    ForeignIndex,
    Changed,
    Ambiguous,
    TooLarge,
    Io(io::Error),
}
impl fmt::Display for ProjectionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidAlias => "Invalid approved project mount alias",
            Self::ForeignIndex => "Projection index does not belong to this mount map",
            Self::Changed => "File changed during projection",
            Self::Ambiguous => "Ambiguous project path substitution",
            Self::TooLarge => "Projected edit exceeds safe bound",
            Self::Io(_) => "Approved project read failed",
        })
    }
}
impl std::error::Error for ProjectionError {}
type Result<T> = std::result::Result<T, ProjectionError>;

/// These are authoritative mount names, not an arbitrary replacement API.
/// The native owner must already have admitted these exact project roots
/// and pinned filesystem identity. The transformer validates lexical scope
/// and never resolves or opens one of these strings.
pub struct ApprovedMountPath {
    pub host: String,
    pub guest: String,
}
fn approved(m: &ApprovedMountPath) -> Result<()> {
    let host = &m.host;
    let Some(name) = host.rsplit('/').next() else {
        return Err(ProjectionError::InvalidAlias);
    };
    if !host.starts_with('/')
        || host.len() > MAX_ROOT_BYTES
        || host == "/"
        || host[1..]
            .split('/')
            .any(|p| p.is_empty() || matches!(p, "." | ".."))
        || host.contains('\0')
        || name.is_empty()
        || name.len() > 255
        || name.chars().any(|c| c < ' ' || c == '\u{7f}' || c == '\\')
        || m.guest != format!("{GUEST_ROOT}{name}")
    {
        return Err(ProjectionError::InvalidAlias);
    }
    Ok(())
}
/// Exact NFD ordering from the already pinned UCD16 canonical tables. No
/// new normalization data or compatibility/identity folding.
fn nfd(text: &str) -> String {
    if text.is_ascii() {
        return text.to_owned();
    }
    let t = tables();
    let mut expanded = Vec::with_capacity(text.len());
    for c in text.chars() {
        canonical_decompose(t, c, &mut expanded);
    }
    let mut at = 0;
    for i in 0..expanded.len() {
        if ccc(t, expanded[i]) == 0 {
            if i - at > 1 {
                expanded[at..i].sort_by_key(|&c| ccc(t, c));
            }
            at = i + 1;
        }
    }
    if expanded.len() - at > 1 {
        expanded[at..].sort_by_key(|&c| ccc(t, c));
    }
    expanded.into_iter().collect()
}
struct Alias {
    source: Vec<u8>,
    target: Vec<u8>,
}
#[derive(Default)]
struct TrieNode {
    // At most 256 sparse children, compact compared to allocating a
    // B-tree node (or a full 256-way array) per byte of an approved path.
    edges: Vec<(u8, u32)>,
    fail: u32,
    terminal: Option<u16>,
    suffix: Option<u32>,
}
impl TrieNode {
    fn child(&self, b: u8) -> Option<usize> {
        self.edges
            .binary_search_by_key(&b, |e| e.0)
            .ok()
            .map(|i| self.edges[i].1 as usize)
    }
}
/// Existing byte regex right boundary for absolute project path patterns:
/// (?![\w.\x80-\xff-]), ASCII bytes-regex \w. A '/' is a valid boundary
/// (the mapped project root remains the root of a descendant path).
fn obstruct(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-') || b >= 128
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Match {
    start: usize,
    end: usize,
    alias: u16,
}

/// Source is an already authorized, version-pinned descriptor or synthetic
/// bytes. The caller retains exact descriptor/version checks before/after
/// each read/index and write commit; no guest path can choose a reader.
pub trait ApprovedReadAt {
    fn read_at(&self, offset: u64, out: &mut [u8]) -> io::Result<usize>;
}
#[cfg(unix)]
impl ApprovedReadAt for std::fs::File {
    fn read_at(&self, offset: u64, out: &mut [u8]) -> io::Result<usize> {
        std::os::unix::fs::FileExt::read_at(self, out, offset)
    }
}
fn read_exact(source: &impl ApprovedReadAt, offset: u64, size: usize) -> Result<Vec<u8>> {
    let mut out = vec![0; size];
    let mut n = 0usize;
    while n < size {
        let at = offset
            .checked_add(n as u64)
            .ok_or(ProjectionError::TooLarge)?;
        match source.read_at(at, &mut out[n..]) {
            Ok(0) => return Err(ProjectionError::Changed),
            Ok(k) if k <= size - n => n += k,
            Ok(_) => return Err(ProjectionError::Changed),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
            Err(e) => return Err(ProjectionError::Io(e)),
        }
    }
    Ok(out)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockOffset {
    pub guest: u64,
    pub host: u64,
    pub projected: bool,
}
pub struct ProjectionIndex {
    owner: Arc<()>,
    source_length: u64,
    length: u64,
    offsets: Vec<BlockOffset>,
}
impl ProjectionIndex {
    pub fn length(&self) -> u64 {
        self.length
    }
    pub fn projected(&self) -> bool {
        !self.offsets.is_empty()
    }
    pub fn offsets(&self) -> &[BlockOffset] {
        &self.offsets
    }
}
struct BlockResult {
    raw: Vec<u8>,
    shown: Option<Vec<u8>>,
    binary: bool,
}
impl BlockResult {
    fn changed(&self) -> bool {
        self.shown.is_some()
    }
    fn shown(&self) -> &[u8] {
        self.shown.as_deref().unwrap_or(&self.raw)
    }
}
/// Incremental UTF-8 validation across raw block boundaries. An incomplete
/// terminal scalar is retained until the next block (at most three bytes).
#[derive(Default)]
struct Utf8Carry {
    tail: Vec<u8>,
}
impl Utf8Carry {
    fn feed(&mut self, bytes: &[u8], last: bool) -> bool {
        let mut joined = Vec::new();
        let data = if self.tail.is_empty() {
            bytes
        } else {
            joined.extend_from_slice(&self.tail);
            joined.extend_from_slice(bytes);
            &joined
        };
        match std::str::from_utf8(data) {
            Ok(_) => {
                self.tail.clear();
                true
            }
            Err(e) if e.error_len().is_none() && !last => {
                let suffix = &data[e.valid_up_to()..];
                if suffix.len() > 3 {
                    return false;
                }
                self.tail = suffix.to_vec();
                true
            }
            Err(_) => false,
        }
    }
}

pub struct ProjectPathMap {
    owner: Arc<()>,
    aliases: Vec<Alias>,
    trie: Vec<TrieNode>,
    overlap: usize,
}
impl ProjectPathMap {
    pub fn new(mounts: Vec<ApprovedMountPath>) -> Result<Self> {
        if mounts.len() > MAX_ROOTS {
            return Err(ProjectionError::InvalidAlias);
        }
        let mut ids = BTreeSet::new();
        let mut sources = BTreeMap::new();
        for m in mounts {
            approved(&m)?;
            // Reject ambiguous canonical host or guest name collisions.
            // NFC/NFD variants within a single admitted root may deduplicate
            // but never acquire a different destination.
            if !ids.insert(super::nfc_casefold(&m.guest)) {
                return Err(ProjectionError::InvalidAlias);
            }
            for source in [nfc(&m.host), nfd(&m.host)] {
                if source.len() > MAX_VARIANT_BYTES {
                    return Err(ProjectionError::InvalidAlias);
                }
                if source == m.guest {
                    continue;
                } // existing identity alias is a no-op
                match sources.entry(source.into_bytes()) {
                    std::collections::btree_map::Entry::Vacant(p) => {
                        p.insert(m.guest.as_bytes().to_vec());
                    }
                    std::collections::btree_map::Entry::Occupied(p)
                        if p.get() == m.guest.as_bytes() => {}
                    _ => return Err(ProjectionError::InvalidAlias),
                }
            }
        }
        if sources
            .keys()
            .try_fold(0usize, |sum, key| sum.checked_add(key.len()))
            .is_none_or(|n| n > MAX_ALIAS_BYTES)
        {
            return Err(ProjectionError::InvalidAlias);
        }
        let aliases: Vec<_> = sources
            .into_iter()
            .map(|(source, target)| Alias { source, target })
            .collect();
        let overlap = aliases.iter().map(|p| p.source.len()).max().unwrap_or(0) + 2;
        let mut trie = vec![TrieNode::default()];
        for (i, alias) in aliases.iter().enumerate() {
            let mut at = 0;
            for &b in &alias.source {
                at = match trie[at].edges.binary_search_by_key(&b, |e| e.0) {
                    Ok(i) => trie[at].edges[i].1 as usize,
                    Err(i) => {
                        let n = trie.len();
                        trie.push(TrieNode::default());
                        trie[at].edges.insert(i, (b, n as u32));
                        n
                    }
                };
            }
            trie[at].terminal = Some(i as u16);
        }
        // Sparse Aho-Corasick failure links. No regex dependency, no
        // repeated all-alias prefix scan per byte on large synthetic files.
        let mut queue = VecDeque::from_iter(trie[0].edges.iter().map(|&(_, n)| n as usize));
        while let Some(at) = queue.pop_front() {
            let edges = trie[at].edges.clone();
            for (b, next) in edges {
                let next = next as usize;
                let mut fail = trie[at].fail as usize;
                while fail != 0 && trie[fail].child(b).is_none() {
                    fail = trie[fail].fail as usize;
                }
                let target = trie[fail].child(b).unwrap_or(0);
                trie[next].fail = target as u32;
                trie[next].suffix = if trie[target].terminal.is_some() {
                    Some(target as u32)
                } else {
                    trie[target].suffix
                };
                queue.push_back(next);
            }
        }
        Ok(Self {
            owner: Arc::new(()),
            aliases,
            trie,
            overlap,
        })
    }
    fn matches(&self, data: &[u8], start: usize, limit: usize) -> Vec<Match> {
        if self.aliases.is_empty() || start >= limit || !data[start..limit].contains(&b'/') {
            return Vec::new();
        }
        // One compact alias ID per potential start within the current block.
        // Match lookahead spans at most a full longest approved path token.
        let mut best = vec![NONE; limit - start];
        let mut at = 0;
        for (pos, &b) in data.iter().enumerate().skip(start) {
            while at != 0 && self.trie[at].child(b).is_none() {
                at = self.trie[at].fail as usize;
            }
            at = self.trie[at].child(b).unwrap_or(0);
            let end = pos + 1;
            if data.get(end).is_some_and(|&b| obstruct(b)) {
                continue;
            }
            let mut terminal = Some(at);
            while let Some(i) = terminal {
                if let Some(alias) = self.trie[i].terminal {
                    let length = self.aliases[alias as usize].source.len();
                    let begin = end - length;
                    if begin >= start && begin < limit {
                        let slot = &mut best[begin - start];
                        if *slot == NONE || self.aliases[*slot as usize].source.len() < length {
                            *slot = alias;
                        }
                    }
                }
                terminal = self.trie[i].suffix.map(|n| n as usize);
            }
        }
        // Regex alternatives are longest-first at the earliest start;
        // selected ranges are non-overlapping. A cross-block match is
        // consumed completely; the next block starts at its end.
        let mut result = Vec::new();
        let mut pos = start;
        while pos < limit {
            let alias = best[pos - start];
            if alias == NONE {
                pos += 1;
                continue;
            }
            let end = pos + self.aliases[alias as usize].source.len();
            result.push(Match {
                start: pos,
                end,
                alias,
            });
            pos = end;
        }
        result
    }
    fn block(&self, source: &impl ApprovedReadAt, length: u64, start: u64) -> Result<BlockResult> {
        let left = usize::from(start > 0);
        let count = ((BLOCK + self.overlap) as u64).min(length.saturating_sub(start)) as usize;
        let mut data = read_exact(source, start - left as u64, count + left)?;
        let limit = (BLOCK + left).min(data.len());
        let binary = data[left..limit].contains(&0);
        let matches = if binary {
            Vec::new()
        } else {
            self.matches(&data, left, limit)
        };
        let stop = matches.last().map_or(limit, |m| m.end.max(limit));
        let shown = if matches.is_empty() {
            None
        } else {
            let mut out = Vec::new();
            let mut cursor = left;
            for m in matches {
                out.extend_from_slice(&data[cursor..m.start]);
                out.extend_from_slice(&self.aliases[m.alias as usize].target);
                cursor = m.end;
            }
            out.extend_from_slice(&data[cursor..stop]);
            if out == data[left..stop] {
                None
            } else {
                Some(out)
            }
        };
        // Reuse the read buffer. Raw/unchanged blocks never allocate a
        // second copy of their bytes or an all-alias match candidate table
        // when there isn't even a slash within the match start region.
        if left != 0 {
            data.copy_within(left..stop, 0);
        }
        data.truncate(stop - left);
        Ok(BlockResult {
            raw: data,
            shown,
            binary,
        })
    }
    fn raw_index(&self, length: u64) -> ProjectionIndex {
        ProjectionIndex {
            owner: Arc::clone(&self.owner),
            source_length: length,
            length,
            offsets: Vec::new(),
        }
    }
    pub fn index(&self, source: &impl ApprovedReadAt, length: u64) -> Result<ProjectionIndex> {
        if self.aliases.is_empty() {
            return Ok(self.raw_index(length));
        }
        let mut utf8 = Utf8Carry::default();
        let mut offsets: Vec<BlockOffset> = Vec::new();
        let (mut host, mut guest) = (0u64, 0u64);
        let mut changed = false;
        while host < length {
            let block = self.block(source, length, host)?;
            let next = host
                .checked_add(block.raw.len() as u64)
                .ok_or(ProjectionError::TooLarge)?;
            if block.binary || !utf8.feed(&block.raw, next == length) {
                return Ok(self.raw_index(length));
            }
            if block.changed() || offsets.last().is_none_or(|p| p.projected) {
                if offsets.len() >= MAX_INDEX_OFFSETS {
                    return Err(ProjectionError::TooLarge);
                }
                offsets.push(BlockOffset {
                    guest,
                    host,
                    projected: block.changed(),
                });
            }
            host = next;
            guest = guest
                .checked_add(block.shown().len() as u64)
                .ok_or(ProjectionError::TooLarge)?;
            changed |= block.changed();
        }
        if !changed {
            return Ok(self.raw_index(length));
        }
        Ok(ProjectionIndex {
            owner: Arc::clone(&self.owner),
            source_length: length,
            length: guest,
            offsets,
        })
    }
    fn check(&self, index: &ProjectionIndex, length: u64) -> Result<()> {
        if !Arc::ptr_eq(&self.owner, &index.owner) || index.source_length != length {
            return Err(ProjectionError::ForeignIndex);
        }
        Ok(())
    }
    pub fn read(
        &self,
        source: &impl ApprovedReadAt,
        length: u64,
        index: &ProjectionIndex,
        start: u64,
        size: usize,
    ) -> Result<Vec<u8>> {
        self.check(index, length)?;
        if size > BLOCK {
            return Err(ProjectionError::TooLarge);
        }
        if start >= index.length || size == 0 {
            return Ok(Vec::new());
        }
        let end = start.saturating_add(size as u64).min(index.length);
        if index.offsets.is_empty() {
            return read_exact(source, start, (end - start) as usize);
        }
        let first = index.offsets.partition_point(|p| p.guest <= start) - 1;
        let mut result = Vec::with_capacity((end - start) as usize);
        for i in first..index.offsets.len() {
            let current = index.offsets[i];
            let limit = index.offsets.get(i + 1).map_or(index.length, |p| p.guest);
            let left = (start.saturating_sub(current.guest)) as usize;
            let right = (end.min(limit) - current.guest) as usize;
            if current.projected {
                let block = self.block(source, length, current.host)?;
                if block.binary
                    || !block.changed()
                    || block.shown().len() as u64 != limit - current.guest
                    || right > block.shown().len()
                {
                    return Err(ProjectionError::Changed);
                }
                result.extend_from_slice(&block.shown()[left..right]);
            } else {
                result.extend(read_exact(
                    source,
                    current
                        .host
                        .checked_add(left as u64)
                        .ok_or(ProjectionError::TooLarge)?,
                    right - left,
                )?);
            }
            if limit >= end {
                break;
            }
        }
        if result.len() != (end - start) as usize {
            return Err(ProjectionError::Changed);
        }
        Ok(result)
    }
    // Whole-document substitution for checked inverse edits, still bounded
    // and using the streaming block matcher. Map only actual original path
    // occurrences; guest-authored literal aliases are never globally reversed.
    fn render(&self, raw: &[u8], origins: bool) -> Result<(Vec<u8>, Origins)> {
        let mut shown = Vec::new();
        let mut positions = Origins::new();
        let mut at = 0usize;
        while at < raw.len() {
            let limit = (at + BLOCK).min(raw.len());
            let end = (limit + self.overlap).min(raw.len());
            let matches = self.matches(&raw[..end], at, limit);
            let stop = matches.last().map_or(limit, |m| limit.max(m.end));
            let mut cursor = at;
            for m in matches {
                extend(&mut shown, &raw[cursor..m.start])?;
                let alias = &self.aliases[m.alias as usize];
                if origins {
                    if let Some(rows) = positions.get_mut(alias.target.as_slice()) {
                        rows.push((shown.len(), m.alias));
                    } else {
                        positions.insert(alias.target.clone(), vec![(shown.len(), m.alias)]);
                    }
                }
                extend(&mut shown, &alias.target)?;
                cursor = m.end;
            }
            extend(&mut shown, &raw[cursor..stop])?;
            at = stop;
        }
        Ok((shown, positions))
    }
    pub fn restore(&self, raw: &[u8], edited: &[u8], index: &ProjectionIndex) -> Result<Vec<u8>> {
        self.check(index, raw.len() as u64)?;
        if raw.len() > MAX_EDIT || edited.len() > MAX_EDIT {
            return Err(ProjectionError::TooLarge);
        }
        if !index.projected() || edited.is_empty() {
            return Ok(edited.to_vec());
        }
        if raw.contains(&0) || std::str::from_utf8(raw).is_err() {
            return Err(ProjectionError::Changed);
        }
        // Never allocate an unbounded whole projected edit. If the original
        // projected representation exceeds the existing edit cap, fail
        // closed instead of guessing an inverse or publishing partial data.
        let (shown, positions) = self.render(raw, true)?;
        if shown.len() as u64 != index.length {
            return Err(ProjectionError::Changed);
        }
        if shown == edited {
            return Ok(raw.to_vec());
        }
        if positions.is_empty() {
            return Err(ProjectionError::Changed);
        }
        let mut changes: Vec<(usize, usize, u16)> = Vec::new();
        for (target, entries) in &positions {
            let new = occurrences(edited, target);
            if new.is_empty() {
                continue;
            }
            let old = occurrences(&shown, target);
            if old.len() != new.len() {
                return Err(ProjectionError::Ambiguous);
            }
            let covered = positions.iter().try_fold(0usize, |sum, (alias, rows)| {
                let count = occurrences(alias, target)
                    .len()
                    .checked_mul(rows.len())
                    .ok_or(ProjectionError::TooLarge)?;
                sum.checked_add(count).ok_or(ProjectionError::TooLarge)
            })?;
            let variants: BTreeSet<_> = entries.iter().map(|(_, source)| *source).collect();
            let mixed = old.len() != covered || variants.len() > 1;
            for (&before, &after) in old.iter().zip(new.iter()) {
                let Ok(pos) = entries.binary_search_by_key(&before, |row| row.0) else {
                    continue;
                };
                let source = entries[pos].1;
                if mixed
                    && context(&shown, before, before + target.len())
                        != context(edited, after, after + target.len())
                {
                    return Err(ProjectionError::Ambiguous);
                }
                changes.push((after, after + target.len(), source));
            }
        }
        if changes.is_empty() {
            return Ok(edited.to_vec());
        }
        if edited.contains(&0) || std::str::from_utf8(edited).is_err() {
            return Err(ProjectionError::Ambiguous);
        }
        changes.sort_unstable();
        let mut result = Vec::new();
        let mut cursor = 0;
        for (start, end, source) in changes {
            if start < cursor {
                return Err(ProjectionError::Ambiguous);
            }
            extend(&mut result, &edited[cursor..start])?;
            extend(&mut result, &self.aliases[source as usize].source)?;
            cursor = end;
        }
        extend(&mut result, &edited[cursor..])?;
        if self.render(&result, false)?.0 != edited {
            return Err(ProjectionError::Ambiguous);
        }
        Ok(result)
    }
}
type Origins = BTreeMap<Vec<u8>, Vec<(usize, u16)>>;
fn extend(out: &mut Vec<u8>, bytes: &[u8]) -> Result<()> {
    if out
        .len()
        .checked_add(bytes.len())
        .is_none_or(|n| n > MAX_EDIT)
    {
        return Err(ProjectionError::TooLarge);
    }
    out.extend_from_slice(bytes);
    Ok(())
}
// Exact non-overlapping byte occurrence order (equivalent Python
// bytes.count and literal regex.finditer). KMP without an extra dependency.
fn occurrences(data: &[u8], target: &[u8]) -> Vec<usize> {
    if target.is_empty() {
        return Vec::new();
    }
    let mut prefix = vec![0; target.len()];
    let mut k = 0;
    for i in 1..target.len() {
        while k != 0 && target[k] != target[i] {
            k = prefix[k - 1];
        }
        if target[k] == target[i] {
            k += 1;
        }
        prefix[i] = k;
    }
    let mut result = Vec::new();
    k = 0;
    for (i, &b) in data.iter().enumerate() {
        while k != 0 && target[k] != b {
            k = prefix[k - 1];
        }
        if target[k] == b {
            k += 1;
        }
        if k == target.len() {
            result.push(i + 1 - k);
            k = 0;
        }
    }
    result
}
fn context(data: &[u8], start: usize, end: usize) -> (&[u8], &[u8]) {
    let left = &data[start.saturating_sub(64)..start];
    let left = &left[left.iter().rposition(|&b| b == b'\n').map_or(0, |p| p + 1)..];
    let right = &data[end..end.saturating_add(64).min(data.len())];
    let right = &right[..right
        .iter()
        .position(|&b| b == b'\n')
        .unwrap_or(right.len())];
    (left, right)
}
#[cfg(test)]
#[path = "project_projection_tests.rs"]
mod tests;
