//! Read-only direct preview for an already-approved pinned share. Reuses
//! the existing native rule engine and exact BFS/exclusion semantics with
//! bounded traversal, no content opens beyond existing ignore files.
//! No path rewriting, identity transforms, or new exclusion rules.
use super::{invalid, mutation_io, RootGuard, Rules};
use std::{
    collections::BinaryHeap,
    ffi::OsStr,
    fmt::Write,
    io,
    path::Path,
    time::{Duration, Instant},
};

const FIRST: usize = 200;
const MAX_JSON_BYTES: usize = 8 * 1024 * 1024;

pub struct PreviewConfig<'a> {
    pub root: &'a Path,
    pub identity: (u64, u64),
    pub home: &'a Path,
    pub rule_temp: &'a Path,
    // Trusted owner configuration, not request-supplied executable/path.
    pub git: &'a OsStr,
    pub command_path: &'a OsStr,
    pub flags: u8,
}

/// The exact historical Python preview shape; paths are POSIX fsdecode
/// codepoints including surrogateescape. serde_json String cannot represent
/// a lone surrogate, so emit exact ASCII JSON from this bounded value.
pub struct Preview {
    count: usize,
    files: Vec<Vec<u32>>,
    deadline: Option<Instant>,
}

fn decode(mut bytes: &[u8]) -> Vec<u32> {
    let mut result = Vec::with_capacity(bytes.len());
    loop {
        match std::str::from_utf8(bytes) {
            Ok(s) => {
                result.extend(s.chars().map(u32::from));
                return result;
            }
            Err(e) => {
                let n = e.valid_up_to();
                // from_utf8 verifies this exact valid prefix.
                let valid = std::str::from_utf8(&bytes[..n]).expect("validated UTF-8 prefix");
                result.extend(valid.chars().map(u32::from));
                let invalid = e.error_len().unwrap_or(bytes.len() - n);
                result.extend(bytes[n..n + invalid].iter().map(|b| 0xdc00 + u32::from(*b)));
                bytes = &bytes[n + invalid..];
            }
        }
    }
}
struct Collector {
    count: usize,
    selected: BinaryHeap<Vec<u32>>,
}
impl Collector {
    fn new() -> Self {
        Self {
            count: 0,
            selected: BinaryHeap::with_capacity(FIRST),
        }
    }
    fn push(&mut self, path: &[u8]) -> io::Result<()> {
        self.count = self
            .count
            .checked_add(1)
            .ok_or_else(|| io::Error::other("Preview count overflow"))?;
        let name = decode(path);
        if self.selected.len() < FIRST {
            self.selected.push(name);
        } else if self.selected.peek().is_some_and(|last| &name < last) {
            *self.selected.peek_mut().expect("full heap") = name;
        }
        Ok(())
    }
    fn finish(self) -> Preview {
        Preview {
            count: self.count,
            files: self.selected.into_sorted_vec(),
            deadline: None,
        }
    }
}
#[cfg(test)]
fn collect(files: impl IntoIterator<Item = Vec<u8>>) -> io::Result<Preview> {
    let mut selected = Collector::new();
    for path in files {
        selected.push(&path)?;
    }
    Ok(selected.finish())
}
// Caps are fixed by the staging policy, not a request option. A limit
// violation returns no partial count/list: an exact successful preview or
// a clear error. Limit checks share the old Rules semantics and BFS order.
#[derive(Clone, Copy)]
pub(super) struct Limits {
    entries: usize,
    path_bytes: usize,
    rule_bytes: u64,
    deadline: Instant,
}
impl Limits {
    fn standard() -> Self {
        Self {
            entries: 100_000,
            path_bytes: 64 * 1024 * 1024,
            rule_bytes: 64 * 1024 * 1024,
            deadline: Instant::now() + Duration::from_secs(90),
        }
    }
    pub(super) fn time(&self) -> super::Result<()> {
        if Instant::now() >= self.deadline {
            Err(invalid("Project preview time limit exceeded"))
        } else {
            Ok(())
        }
    }
    pub(super) fn entry(&mut self, rel: &[u8], name: &[u8]) -> super::Result<()> {
        self.time()?;
        self.entries = self
            .entries
            .checked_sub(1)
            .ok_or_else(|| invalid("Project preview entry limit exceeded"))?;
        // Charge both path and name retained by the existing batch, and
        // separator/terminator, before allocating the entry.
        let bytes = rel
            .len()
            .checked_add(name.len())
            .and_then(|n| n.checked_add(name.len() + 2))
            .ok_or_else(|| invalid("Project preview path limit exceeded"))?;
        self.path_bytes = self
            .path_bytes
            .checked_sub(bytes)
            .ok_or_else(|| invalid("Project preview path limit exceeded"))?;
        Ok(())
    }
    pub(super) fn rule(&mut self, size: u64) -> super::Result<()> {
        self.time()?;
        self.rule_bytes = self
            .rule_bytes
            .checked_sub(size)
            .ok_or_else(|| invalid("Project preview rule limit exceeded"))?;
        Ok(())
    }
    pub(super) fn before_git(&self, layers: usize) -> super::Result<()> {
        self.time()?;
        // Existing fixed Git checker has its own 30-second budget per
        // active rule layer. Reserve that worst-case before starting it.
        // Local filesystem syscalls themselves cannot be preempted safely.
        if self.deadline.saturating_duration_since(Instant::now())
            < Duration::from_secs(30 * layers as u64)
        {
            return Err(invalid("Project preview time limit exceeded"));
        }
        Ok(())
    }
}
// The same shared Rules.scan_each implementation serves legacy live views
// and the bounded native preview. No parallel filter/traversal policy.
fn scan_rules(rules: &mut Rules, root: &RootGuard, mut budget: Limits) -> super::Result<Preview> {
    let mut selected = Collector::new();
    rules.scan_each(root, Some(&mut budget), |path| {
        selected.push(&path)?;
        Ok(())
    })?;
    budget.time()?;
    let mut preview = selected.finish();
    preview.deadline = Some(budget.deadline);
    Ok(preview)
}
fn quoted(s: &mut String, points: &[u32]) {
    s.push('"');
    for &p in points {
        match p {
            0x22 => s.push_str("\\\""),
            0x5c => s.push_str("\\\\"),
            8 => s.push_str("\\b"),
            9 => s.push_str("\\t"),
            10 => s.push_str("\\n"),
            12 => s.push_str("\\f"),
            13 => s.push_str("\\r"),
            0x20..=0x7e => s.push(char::from_u32(p).expect("ASCII")),
            0..=0xffff => write!(s, "\\u{p:04x}").expect("String write"),
            _ => {
                let offset = p - 0x10000;
                write!(
                    s,
                    "\\u{:04x}\\u{:04x}",
                    0xd800 + (offset >> 10),
                    0xdc00 + (offset & 0x3ff)
                )
                .expect("String write");
            }
        }
    }
    s.push('"');
}
impl Preview {
    pub fn count(&self) -> usize {
        self.count
    }
    pub fn check_deadline(&self) -> io::Result<()> {
        if self.deadline.is_some_and(|d| Instant::now() >= d) {
            return Err(io::Error::other("Project preview time limit exceeded"));
        }
        Ok(())
    }
    pub fn json(&self) -> io::Result<Vec<u8>> {
        // Match http.server's historical json.dumps default ensure_ascii
        // and separators. This is safe even for names with invalid bytes.
        self.check_deadline()?;
        let prefix = format!("{{\"count\": {}, \"files\": [", self.count);
        let mut size = prefix.len() + 2;
        for (i, p) in self.files.iter().enumerate() {
            self.check_deadline()?;
            size = size
                .checked_add(2 + if i > 0 { 2 } else { 0 })
                .ok_or_else(|| io::Error::other("Project preview response limit exceeded"))?;
            for point in p {
                let len = match point {
                    0x22 | 0x5c | 8 | 9 | 10 | 12 | 13 => 2,
                    0x20..=0x7e => 1,
                    0..=0xffff => 6,
                    _ => 12,
                };
                size = size
                    .checked_add(len)
                    .filter(|n| *n <= MAX_JSON_BYTES)
                    .ok_or_else(|| io::Error::other("Project preview response limit exceeded"))?;
            }
        }
        self.check_deadline()?;
        let mut s = String::with_capacity(size);
        s.push_str(&prefix);
        for (i, p) in self.files.iter().enumerate() {
            self.check_deadline()?;
            if i > 0 {
                s.push_str(", ");
            }
            quoted(&mut s, p);
        }
        s.push_str("]}");
        self.check_deadline()?;
        debug_assert_eq!(s.len(), size);
        Ok(s.into_bytes())
    }
}
/// Caller already owns the approved root identity and the private rule temp
/// admission. Scan uses exactly the existing read-only filter engine.
pub fn scan(config: PreviewConfig<'_>) -> io::Result<Preview> {
    scan_with_limits(config, Limits::standard())
}
fn scan_with_limits(config: PreviewConfig<'_>, limits: Limits) -> io::Result<Preview> {
    if !config.root.is_absolute()
        || config.root == config.home
        || config.root.parent().is_none()
        || config.flags & !7 != 0
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid project directory or access mode",
        ));
    }
    let root = RootGuard {
        root: config.root.to_owned(),
        identity: config.identity,
    };
    root.open().map_err(mutation_io)?;
    let mut rules = Rules::new(
        config.rule_temp,
        config.flags,
        config.git.to_owned(),
        config.command_path.to_owned(),
    )
    .map_err(mutation_io)?;
    let preview = scan_rules(&mut rules, &root, limits).map_err(mutation_io)?;
    // Do not return stale path metadata after a replacement during scan.
    root.open().map_err(mutation_io)?;
    preview.check_deadline()?;
    Ok(preview)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::share::TempRoot;
    use std::{
        fs,
        os::unix::{
            ffi::OsStrExt,
            fs::{symlink, MetadataExt},
        },
    };
    #[test]
    fn python_order_and_json_escape() {
        let names = vec![
            b"z".to_vec(),
            vec![0xff],
            "🦀".as_bytes().to_vec(),
            b"a\n\t\x7f\x01\"\\".to_vec(),
            "я".as_bytes().to_vec(),
            vec![0xed, 0xa0, 0x80],
            vec![0xf0, 0x9f],
        ];
        let got = collect(names).unwrap();
        assert_eq!(got.count(), 7);
        assert_eq!(
            String::from_utf8(got.json().unwrap()).unwrap(),
            r#"{"count": 7, "files": ["a\n\t\u007f\u0001\"\\", "z", "\u044f", "\udced\udca0\udc80", "\udcf0\udc9f", "\udcff", "\ud83e\udd80"]}"#
        );
    }
    #[test]
    fn scan_same_filter_order_and_pinned_root() {
        let base = TempRoot::new(&std::env::temp_dir()).unwrap();
        let root = base.0.join("project");
        fs::create_dir(&root).unwrap();
        let rules = base.0.join("rules");
        fs::create_dir(&rules).unwrap();
        for p in ["sub", "generated", "sub/build"] {
            fs::create_dir(root.join(p)).unwrap();
        }
        fs::write(
            root.join(".gitignore"),
            b"*.log\n!ok.log\n/generated/\n!.env\n",
        )
        .unwrap();
        fs::write(root.join("sub/.gitignore"), b"/build/\n!yes.log\n").unwrap();
        fs::write(
            root.join("sub/.lyraignore"),
            b"*.txt\n!safe.txt\n!bad.log\n!.env\n",
        )
        .unwrap();
        for file in [
            "sub/yes.log",
            "sub/file.txt",
            "sub/safe.txt",
            "sub/bad.log",
            "generated/a",
            "sub/build/a",
            "ok.log",
            "sub/.DS_Store",
            ".env",
        ] {
            fs::write(root.join(file), b"synthetic").unwrap();
        }
        symlink(root.join("ok.log"), root.join("link")).unwrap();
        fs::hard_link(root.join("sub/safe.txt"), root.join("hard")).unwrap();
        let root = root.canonicalize().unwrap();
        let m = fs::metadata(&root).unwrap();
        let id = (m.dev(), m.ino());
        let git = Path::new("/Library/Developer/CommandLineTools/usr/bin/git");
        let git = if git.is_file() {
            git
        } else {
            Path::new("/usr/bin/git")
        };
        let config = |identity, flags| PreviewConfig {
            root: &root,
            identity,
            home: &base.0,
            rule_temp: &rules,
            git: git.as_os_str(),
            command_path: OsStr::new("/usr/bin:/bin"),
            flags,
        };
        let got = scan(config(id, 7)).unwrap();
        assert_eq!(got.count(), 4);
        assert_eq!(
            String::from_utf8(got.json().unwrap()).unwrap(),
            r#"{"count": 4, "files": [".gitignore", "ok.log", "sub/.gitignore", "sub/yes.log"]}"#
        );
        assert!(scan(config((id.0, id.1 + 1), 7)).is_err());
        assert!(scan(config(id, 8)).is_err());
        assert!(fs::read_dir(&rules).unwrap().next().is_none());
        assert_eq!(fs::read(root.join(".env")).unwrap(), b"synthetic");
        for flags in 0..=7 {
            let old_root = RootGuard {
                root: root.clone(),
                identity: id,
            };
            let mut old = Rules::new(
                &rules,
                flags,
                git.as_os_str().to_owned(),
                OsStr::new("/usr/bin:/bin").to_owned(),
            )
            .unwrap();
            let old = collect(old.scan(&old_root, true).unwrap()).unwrap();
            let new = scan(config(id, flags)).unwrap();
            assert_eq!(new.json().unwrap(), old.json().unwrap());
        }
        let mut limits = Limits::standard();
        limits.entries = 2;
        assert!(scan_with_limits(config(id, 7), limits).is_err());
        let mut limits = Limits::standard();
        limits.path_bytes = 1;
        assert!(scan_with_limits(config(id, 7), limits).is_err());
        let mut limits = Limits::standard();
        limits.rule_bytes = 1;
        assert!(scan_with_limits(config(id, 7), limits).is_err());
        let mut limits = Limits::standard();
        limits.deadline = Instant::now();
        assert!(scan_with_limits(config(id, 7), limits).is_err());
        assert!(fs::read_dir(&rules).unwrap().next().is_none());
        // On filesystems permitting raw invalid byte names, preserve them;
        // Mac APFS may reject this byte sequence, so codec oracle still
        // exercises the exact raw case on all platforms.
        let bad = OsStr::from_bytes(b"byte-\xff");
        if fs::write(root.join(bad), b"x").is_ok() {
            assert!(
                String::from_utf8(scan(config(id, 0)).unwrap().json().unwrap())
                    .unwrap()
                    .contains("byte-\\udcff")
            );
        }
    }
    #[test]
    fn final_encoding_deadline_and_response_limits_are_fail_closed() {
        let mut expired = collect([b"x".to_vec()]).unwrap();
        expired.deadline = Some(Instant::now());
        assert!(expired.json().is_err());
        let oversized = Preview {
            count: 1,
            files: vec![vec![0x1f600; MAX_JSON_BYTES / 12 + 1]],
            deadline: None,
        };
        assert!(oversized.json().is_err());
    }
    #[test]
    #[ignore = "explicit Python surrogateescape oracle corpus"]
    fn python_oracle_fixture() {
        let path = std::env::var_os("LYRA_PREVIEW_ORACLE").expect("explicit test fixture");
        let text = fs::read_to_string(path).unwrap();
        for line in text.lines() {
            let (names, want) = line.split_once('\t').unwrap();
            let paths = names.split(',').filter(|s| !s.is_empty()).map(|s| {
                s.as_bytes()
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|p| u8::from_str_radix(std::str::from_utf8(p).unwrap(), 16).unwrap())
                    .collect::<Vec<_>>()
            });
            assert_eq!(collect(paths).unwrap().json().unwrap(), want.as_bytes());
        }
    }
}
