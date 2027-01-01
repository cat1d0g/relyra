use super::*;
use std::io::Read;

const ROOTS: &[&str] = &[
    "/fixture/work/repo",
    "/fixture/work/repo/child",
    "/fixture/other/repo2",
    "/fixture/work/café",
    "/fixture/work/한글",
    "/fixture/work/a+b [x]",
    "/fixture/work/reorder̀̕",
    "/fixture/work/Ångström",
];
fn mount(root: &str) -> ApprovedMountPath {
    ApprovedMountPath {
        host: root.into(),
        guest: format!("{GUEST_ROOT}{}", root.rsplit('/').next().unwrap()),
    }
}
fn map() -> ProjectPathMap {
    ProjectPathMap::new(ROOTS.iter().map(|s| mount(s)).collect()).unwrap()
}
struct Slice<'a>(&'a [u8]);
impl ApprovedReadAt for Slice<'_> {
    fn read_at(&self, offset: u64, out: &mut [u8]) -> io::Result<usize> {
        let start = (offset.min(self.0.len() as u64)) as usize;
        let n = out.len().min(self.0.len() - start);
        out[..n].copy_from_slice(&self.0[start..start + n]);
        Ok(n)
    }
}
fn project(map: &ProjectPathMap, raw: &[u8]) -> (ProjectionIndex, Vec<u8>) {
    let source = Slice(raw);
    let index = map.index(&source, raw.len() as u64).unwrap();
    let mut shown = Vec::new();
    let mut at = 0;
    while at < index.length() {
        let bytes = map
            .read(&source, raw.len() as u64, &index, at, 77777)
            .unwrap();
        assert!(!bytes.is_empty());
        at += bytes.len() as u64;
        shown.extend(bytes);
    }
    (index, shown)
}
#[test]
fn exact_absolute_project_boundary_longest_and_no_identity_alias() {
    let m = map();
    let raw=b"x/fixture/work/repo/a /fixture/work/repo/child/x /fixture/work/repo2 /fixture/work/repo. /fixture/work/repo- /fixture/work/repo_ /fixture/work/repo\xc3\xa9 /fixture/work/repo: /fixture/work/a+b [x]/q /fixture/work/repo/childish /fixture/unrelated/private";
    let (_, shown) = project(&m, raw);
    assert_eq!(shown,b"x/home/ubuntu/projects/repo/a /home/ubuntu/projects/child/x /fixture/work/repo2 /fixture/work/repo. /fixture/work/repo- /fixture/work/repo_ /fixture/work/repo\xc3\xa9 /home/ubuntu/projects/repo: /home/ubuntu/projects/a+b [x]/q /home/ubuntu/projects/repo/childish /fixture/unrelated/private");
    // Literal alias equal to canonical guest mount is a no-op, not
    // profile/username/device rewriting.
    let m = ProjectPathMap::new(vec![mount("/home/ubuntu/projects/repo")]).unwrap();
    let (i, s) = project(&m, b"/home/ubuntu/projects/repo");
    assert!(!i.projected());
    assert_eq!(s, b"/home/ubuntu/projects/repo");
}
#[test]
fn unicode_nfc_nfd_variants_and_collision_guard() {
    let m = map();
    let raw="/fixture/work/café/file\n/fixture/work/cafe\u{301}/other\n/fixture/work/한글/x\n/fixture/work/한글/y\n".as_bytes();
    let (i, s) = project(&m, raw);
    assert_eq!(s,"/home/ubuntu/projects/café/file\n/home/ubuntu/projects/café/other\n/home/ubuntu/projects/한글/x\n/home/ubuntu/projects/한글/y\n".as_bytes());
    assert_eq!(m.restore(raw, &s, &i).unwrap(), raw);
    let mut edit = s.clone();
    edit.extend(b"extra\n");
    assert_eq!(
        m.restore(raw, &edit, &i).unwrap(),
        [raw, b"extra\n"].concat()
    );
    let swapped="/home/ubuntu/projects/café/other\n/home/ubuntu/projects/café/file\n/home/ubuntu/projects/한글/x\n/home/ubuntu/projects/한글/y\n".as_bytes();
    assert!(matches!(
        m.restore(raw, swapped, &i),
        Err(ProjectionError::Ambiguous)
    ));
    assert!(ProjectPathMap::new(vec![
        mount("/fixture/work/café"),
        mount("/fixture/work/cafe\u{301}")
    ])
    .is_err());
    assert!(ProjectPathMap::new(vec![mount("/fixture/a/repo"), mount("/fixture/b/REPO")]).is_err());
    assert!(ProjectPathMap::new(vec![
        mount("/fixture/a/café"),
        mount("/fixture/b/cafe\u{301}")
    ])
    .is_err());
}
#[test]
fn streaming_block_crossing_binary_and_utf8_carry() {
    let m = map();
    let token = b"/fixture/work/repo/child";
    let mut raw = vec![b'a'; BLOCK - 3];
    raw.extend(token);
    raw.extend(b"/x");
    raw.extend(std::iter::repeat_n(b'z', BLOCK - 30));
    raw.extend("😀".as_bytes());
    raw.extend(b" /fixture/work/repo/file");
    let (idx, shown) = project(&m, &raw);
    assert!(idx.projected());
    assert!(shown
        .windows(b"/home/ubuntu/projects/child/x".len())
        .any(|s| s == b"/home/ubuntu/projects/child/x"));
    for at in [0, BLOCK - 4, BLOCK - 1, BLOCK + 4, shown.len() - 10] {
        let n = 37.min(shown.len() - at);
        assert_eq!(
            m.read(&Slice(&raw), raw.len() as u64, &idx, at as u64, n)
                .unwrap(),
            shown[at..at + n]
        );
    }
    for last in [b"\0".as_slice(), b"\xff", b"\xf0\x9f"] {
        let mut bad = raw.clone();
        bad.extend(last);
        let (i, data) = project(&m, &bad);
        assert!(!i.projected());
        assert_eq!(data, bad);
    }
    let mut split = vec![b' '; BLOCK - 1];
    split.extend("😀".as_bytes());
    split.extend(b" /fixture/work/repo/file");
    assert!(project(&m, &split).0.projected());
}
#[test]
fn inverse_original_occurrences_only_exact_context_verified() {
    let m = map();
    let raw = b"original=/fixture/work/repo/file\nliteral=/home/ubuntu/projects/repo/file\n";
    let (i, s) = project(&m, raw);
    let edited = [s.as_slice(), b"new line\n"].concat();
    assert_eq!(
        m.restore(raw, &edited, &i).unwrap(),
        [raw.as_slice(), b"new line\n"].concat()
    );
    let swap =
        b"literal=/home/ubuntu/projects/repo/file\noriginal=/home/ubuntu/projects/repo/file\n";
    assert!(matches!(
        m.restore(raw, swap, &i),
        Err(ProjectionError::Ambiguous)
    ));
    assert!(matches!(
        m.restore(raw, b"/home/ubuntu/projects/repo/file\n", &i),
        Err(ProjectionError::Ambiguous)
    ));
    assert_eq!(
        m.restore(raw, b"replacement only\0", &i).unwrap(),
        b"replacement only\0"
    );
    assert!(matches!(
        m.restore(raw, &[s.as_slice(), b"\0"].concat(), &i),
        Err(ProjectionError::Ambiguous)
    ));
    let (i, s) = project(&m, b"binary\0/fixture/work/repo");
    assert!(!i.projected());
    assert_eq!(
        m.restore(&s, b"/home/ubuntu/projects/repo", &i).unwrap(),
        b"/home/ubuntu/projects/repo"
    );
}
#[test]
fn scope_bounds_and_truncation_guard() {
    let m = map();
    let raw = b"/fixture/work/repo";
    let (i, s) = project(&m, raw);
    assert!(matches!(
        map().restore(raw, &s, &i),
        Err(ProjectionError::ForeignIndex)
    ));
    assert!(matches!(
        m.read(&Slice(raw), 0, &i, 0, 1),
        Err(ProjectionError::ForeignIndex)
    ));
    assert!(matches!(
        m.read(&Slice(raw), raw.len() as u64, &i, 0, BLOCK + 1),
        Err(ProjectionError::TooLarge)
    ));
    assert!(matches!(
        m.index(&Slice(raw), raw.len() as u64 + 1),
        Err(ProjectionError::Changed)
    ));
    for root in [
        "/",
        "relative",
        "/fixture/../repo",
        "/fixture//repo",
        "/fixture/repo/",
        "/fixture/invalid\\name",
    ] {
        assert!(ProjectPathMap::new(vec![mount(root)]).is_err());
    }
    assert!(ProjectPathMap::new(vec![ApprovedMountPath {
        host: "/fixture/project".into(),
        guest: "/other/path".into()
    }])
    .is_err());
}
fn unhex(s: &str) -> Vec<u8> {
    assert_eq!(s.len() % 2, 0);
    (0..s.len())
        .step_by(2)
        .map(|p| u8::from_str_radix(&s[p..p + 2], 16).unwrap())
        .collect()
}
#[test]
#[ignore = "explicit generated synthetic Python HostText(paths_only=True) oracle"]
fn python_path_only_differential() {
    let path = std::env::var("LYRA_PROJECT_PATH_ORACLE").expect("explicit oracle file");
    let file = std::fs::File::open(path).unwrap();
    let m = map();
    use std::io::BufRead;
    let mut count = 0;
    for line in std::io::BufReader::new(file).lines() {
        let line = line.unwrap();
        let fields: Vec<_> = line.split('\t').collect();
        assert_eq!(fields.len(), 5);
        let raw = unhex(fields[0]);
        let edited = unhex(fields[1]);
        let want = unhex(fields[2]);
        let offsets = fields[3];
        let (index, shown) = project(&m, &raw);
        assert_eq!(shown, want, "forward case {count}");
        let got = index
            .offsets()
            .iter()
            .map(|o| format!("{},{},{}", o.guest, o.host, u8::from(o.projected)))
            .collect::<Vec<_>>()
            .join(";");
        assert_eq!(got, offsets, "offset case {count}");
        let restored = m.restore(&raw, &edited, &index);
        if fields[4] == "ERR" {
            assert!(restored.is_err(), "inverse case {count} should reject");
        } else {
            assert_eq!(restored.unwrap(), unhex(fields[4]), "inverse case {count}");
        }
        count += 1;
    }
    assert!(count >= 200);
    println!("Exact synthetic HostText path-only differential: {count} cases");
}
#[test]
#[ignore = "explicit generated UCD16 NFD oracle"]
fn unicode_nfd_all_scalars() {
    let path = std::env::var("LYRA_PROJECT_NFD_ORACLE").expect("explicit NFD oracle file");
    let mut raw = String::new();
    std::fs::File::open(path)
        .unwrap()
        .read_to_string(&mut raw)
        .unwrap();
    let expected: BTreeMap<u32, String> = raw
        .lines()
        .map(|s| {
            let (cp, hex) = s.split_once('\t').unwrap();
            (
                u32::from_str_radix(cp, 16).unwrap(),
                String::from_utf8(unhex(hex)).unwrap(),
            )
        })
        .collect();
    let mut count = 0;
    for cp in 0..=0x10ffff {
        let Some(c) = char::from_u32(cp) else {
            continue;
        };
        let text = c.to_string();
        assert_eq!(
            nfd(&text),
            expected.get(&cp).unwrap_or(&text).as_str(),
            "NFD U+{cp:04X}"
        );
        count += 1;
    }
    println!(
        "Exact UCD16 NFD all {count} scalars, {} nontrivial",
        expected.len()
    );
    let sequence =
        std::env::var("LYRA_PROJECT_NFD_SEQUENCE_ORACLE").expect("explicit NFD sequence oracle");
    use std::io::BufRead;
    let mut cases = 0;
    for line in std::io::BufReader::new(std::fs::File::open(sequence).unwrap()).lines() {
        let line = line.unwrap();
        let (input, expected) = line.split_once('\t').unwrap();
        let input = String::from_utf8(unhex(input)).unwrap();
        let expected = String::from_utf8(unhex(expected)).unwrap();
        assert_eq!(nfd(&input), expected);
        cases += 1;
    }
    assert!(cases >= 1000);
    println!("Exact UCD16 NFD {cases} canonical combining sequences");
}
