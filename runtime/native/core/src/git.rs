//! Fixed Git transactions over already authorized host checkouts. No arbitrary
//! commands, network operation, or permission policy in this interface.
use std::{
    env,
    ffi::{CStr, OsStr},
    fs::{self, File},
    io::{self, Read, Write},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::MetadataExt,
        io::AsRawFd,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    ptr, slice, thread,
    time::{Duration, Instant},
};
const PATCH: usize = 16 * 1024 * 1024;
type Result<T> = std::result::Result<T, i32>;
const ERR: i32 = 1;
const REPLACED: i32 = 2;
const ROOT: i32 = 3;
const BASE: i32 = 4;
const DIRTY: i32 = 5;
const EXISTS: i32 = 6;
const FILTER: i32 = 7;
const BIG: i32 = 8;
const CONFLICT: i32 = 9;
pub(crate) struct Repo<'a> {
    pub(crate) path: &'a Path,
    pub(crate) dev: u64,
    pub(crate) ino: u64,
}
impl Repo<'_> {
    fn verify(&self) -> Result<()> {
        let st = fs::metadata(self.path).map_err(|_| REPLACED)?;
        if !self.path.is_absolute() || !st.is_dir() || (st.dev(), st.ino()) != (self.dev, self.ino)
        {
            return Err(REPLACED);
        }
        Ok(())
    }
    fn run(
        &self,
        args: &[&OsStr],
        index: Option<&Path>,
        input: Option<File>,
        max: usize,
        seconds: u64,
    ) -> Result<(i32, Vec<u8>)> {
        self.verify()?;
        // This is the Runtime's fixed local Git service, not a resolved
        // Host Shell program. Never inherit a caller toolchain, loader,
        // credential helper, Git directory or config from the environment.
        let mut cmd = Command::new("/usr/bin/git");
        cmd.env_clear()
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .env("HOME", self.path)
            .env("XDG_CONFIG_HOME", self.path)
            .env("TMPDIR", env::temp_dir())
            .env("GIT_ATTR_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_LFS_SKIP_SMUDGE", "1")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_ALLOW_PROTOCOL", "")
            .args([
                "--literal-pathspecs",
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "submodule.recurse=false",
                "-C",
            ])
            .arg(self.path);
        // Fixed content operations cannot redirect the approved worktree via
        // mutable repository configuration.
        if args.first().and_then(|a| a.to_str()).is_some_and(|a| {
            matches!(
                a,
                "diff" | "ls-files" | "status" | "read-tree" | "add" | "apply"
            )
        }) {
            cmd.arg("--work-tree").arg(self.path);
        }
        if args.first().and_then(|a| a.to_str()) == Some("status") {
            cmd.args([
                "-c",
                "core.excludesFile=/dev/null",
                "-c",
                "core.attributesFile=/dev/null",
            ]);
        }
        cmd.args(args)
            .stdin(input.map_or_else(Stdio::null, Stdio::from))
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if let Some(index) = index {
            cmd.env("GIT_INDEX_FILE", index);
        }
        let mut child = cmd.spawn().map_err(|_| ERR)?;
        let mut pipe = child.stdout.take().unwrap();
        let fd = pipe.as_raw_fd();
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        let deadline = Instant::now() + Duration::from_secs(seconds);
        let work = (|| {
            if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0
            {
                return Err(ERR);
            }
            let mut out = Vec::new();
            let mut buf = [0; 65536];
            let mut eof = false;
            loop {
                if Instant::now() >= deadline {
                    return Err(ERR);
                }
                if !eof {
                    match pipe.read(&mut buf) {
                        Ok(0) => eof = true,
                        Ok(n) => {
                            if out.len() + n > max {
                                return Err(BIG);
                            }
                            out.extend_from_slice(&buf[..n]);
                        }
                        Err(e)
                            if matches!(
                                e.kind(),
                                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                            ) => {}
                        Err(_) => return Err(ERR),
                    }
                }
                if eof {
                    if let Some(status) = child.try_wait().map_err(|_| ERR)? {
                        return Ok((status.code().unwrap_or(-1), out));
                    }
                }
                if eof {
                    thread::sleep(Duration::from_millis(5));
                } else {
                    let mut p = libc::pollfd {
                        fd,
                        events: libc::POLLIN,
                        revents: 0,
                    };
                    unsafe {
                        libc::poll(&mut p, 1, 5);
                    }
                }
            }
        })();
        if work.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        work
    }
    fn git(&self, args: &[&str], max: usize) -> Result<Vec<u8>> {
        self.fixed(
            &args.iter().map(OsStr::new).collect::<Vec<_>>(),
            None,
            None,
            max,
        )
    }
    fn fixed(
        &self,
        args: &[&OsStr],
        index: Option<&Path>,
        input: Option<File>,
        max: usize,
    ) -> Result<Vec<u8>> {
        let (code, out) = self.run(args, index, input, max, 60)?;
        if code != 0 {
            return Err(ERR);
        }
        Ok(out)
    }
    fn check_root(&self) -> Result<()> {
        let root = self.git(&["rev-parse", "--show-toplevel"], 8192)?;
        let root = std::str::from_utf8(&root).map_err(|_| ROOT)?.trim();
        if fs::canonicalize(root).map_err(|_| ROOT)? != self.path {
            return Err(ROOT);
        }
        Ok(())
    }
    fn filters(&self) -> Result<()> {
        let args = [
            "config",
            "--includes",
            "--get-regexp",
            r"^filter\..*\.(smudge|process|clean)$",
        ];
        let (code, out) = self.run(
            &args.iter().map(OsStr::new).collect::<Vec<_>>(),
            None,
            None,
            1024 * 1024,
            10,
        )?;
        if !matches!(code, 0 | 1) || out.iter().any(|b| !b.is_ascii_whitespace()) {
            return Err(FILTER);
        }
        Ok(())
    }
}
/// Owner selected directory only. Git discovery is bounded and does not run
/// hooks, fetch remotes or return repository configuration.
pub fn discover_owner_git_root(path: &Path, identity: [u64; 2]) -> Result<Option<PathBuf>> {
    let repo = Repo {
        path,
        dev: identity[0],
        ino: identity[1],
    };
    repo.verify()?;
    // Detect ordinary repos, worktrees, and submodules by their .git marker.
    // Do not invoke git at all for a plain directory without an ancestor marker.
    let mut marker = false;
    for ancestor in path.ancestors() {
        match fs::symlink_metadata(ancestor.join(".git")) {
            Ok(m) if m.is_file() || m.is_dir() => {
                marker = true;
                break;
            }
            Ok(_) => return Err(ROOT),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return Err(ERR),
        }
    }
    if !marker {
        return Ok(None);
    }
    let (code, out) = repo.run(
        &[OsStr::new("rev-parse"), OsStr::new("--show-toplevel")],
        None,
        None,
        8192,
        5,
    )?;
    if code != 0 {
        return Err(ROOT);
    }
    let path_text = std::str::from_utf8(&out)
        .map_err(|_| ROOT)?
        .trim_end_matches(['\r', '\n']);
    let root = fs::canonicalize(path_text).map_err(|_| ROOT)?;
    if !path.starts_with(&root) || !root.is_absolute() {
        return Err(ROOT);
    }
    repo.verify()?;
    Ok(Some(root))
}
/// Explicit owner operation for a repository-free, write-approved directory.
/// Refuse nested repos and bounded traversal uncertainty instead of creating
/// an outer repo on top of existing project repositories.
pub fn initialize_owner_git(path: &Path, identity: [u64; 2]) -> Result<()> {
    let repo = Repo {
        path,
        dev: identity[0],
        ino: identity[1],
    };
    repo.verify()?;
    if discover_owner_git_root(path, identity)?.is_some() {
        return Err(EXISTS);
    }
    let mut pending = vec![path.to_owned()];
    let mut visited = 0usize;
    let mut entries = 0usize;
    while let Some(dir) = pending.pop() {
        visited += 1;
        if visited > 8192 {
            return Err(BIG);
        }
        for entry in fs::read_dir(dir).map_err(|_| ERR)? {
            let entry = entry.map_err(|_| ERR)?;
            entries += 1;
            if entries > 131072 {
                return Err(BIG);
            }
            let name = entry.file_name();
            if name.to_string_lossy().eq_ignore_ascii_case(".git") {
                return Err(EXISTS);
            }
            let kind = entry.file_type().map_err(|_| ERR)?;
            if kind.is_dir() {
                pending.push(entry.path());
            }
        }
    }
    repo.verify()?;
    if discover_owner_git_root(path, identity)?.is_some() {
        return Err(EXISTS);
    }
    let (code, _) = repo.run(
        &[
            OsStr::new("init"),
            OsStr::new("--template="),
            OsStr::new("--initial-branch=main"),
        ],
        None,
        None,
        8192,
        10,
    )?;
    if code != 0 {
        return Err(ERR);
    }
    repo.check_root()?;
    Ok(())
}

fn valid_hex(value: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
pub(crate) fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 1024
        && !s.chars().any(|c| c < ' ' || c == '\u{7f}' || c == '\\')
        && s.split('/').all(|c| !matches!(c, "" | "." | ".."))
}
struct Temp(PathBuf);
impl Temp {
    fn new() -> Result<Self> {
        let mut bytes = env::temp_dir()
            .join("lyra-git-XXXXXX")
            .as_os_str()
            .as_bytes()
            .to_vec();
        bytes.push(0);
        let p = unsafe { libc::mkdtemp(bytes.as_mut_ptr().cast()) };
        if p.is_null() {
            return Err(ERR);
        }
        bytes.pop();
        Ok(Self(PathBuf::from(std::ffi::OsString::from_vec(bytes))))
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn create(
    repo: &Repo<'_>,
    dest: &Path,
    token: &str,
    clean: bool,
    expected_commit: Option<&str>,
) -> Result<Vec<u8>> {
    if !valid_hex(token, 32, 32) || !dest.is_absolute() {
        return Err(ERR);
    }
    let name = dest.file_name().and_then(OsStr::to_str).ok_or(ERR)?;
    if !name.starts_with(&format!("lyra-wt-{token}-")) || name.len() > 255 || !valid_name(name) {
        return Err(ERR);
    }
    let parent = dest.parent().ok_or(ERR)?;
    let st = fs::symlink_metadata(parent).map_err(|_| ERR)?;
    if !st.is_dir()
        || st.uid() != unsafe { libc::geteuid() }
        || st.mode() & 0o077 != 0
        || fs::canonicalize(parent).map_err(|_| ERR)? != parent
    {
        return Err(ERR);
    }
    if fs::symlink_metadata(dest).is_ok() {
        return Err(EXISTS);
    }
    repo.check_root()?;
    repo.filters()?;
    let commit = repo.git(&["rev-parse", "--verify", "HEAD^{commit}"], 128)?;
    let commit = std::str::from_utf8(&commit).map_err(|_| BASE)?.trim();
    if !valid_hex(commit, 40, 64) || expected_commit.is_some_and(|expected| expected != commit) {
        return Err(BASE);
    }
    if clean
        && !repo
            .git(
                &["status", "--porcelain", "--untracked-files=normal"],
                PATCH,
            )?
            .is_empty()
    {
        return Err(DIRTY);
    }
    repo.filters()?;
    let branch = format!("lyra/{token}");
    repo.fixed(
        &[
            OsStr::new("worktree"),
            OsStr::new("add"),
            OsStr::new("-b"),
            OsStr::new(&branch),
            dest.as_os_str(),
            OsStr::new(commit),
        ],
        None,
        None,
        PATCH,
    )?;
    Ok(commit.as_bytes().to_vec())
}
pub(crate) fn changed_paths(repo: &Repo<'_>, base: &str, tracked: bool) -> Result<Vec<u8>> {
    if !valid_hex(base, 40, 64) {
        return Err(ERR);
    }
    repo.check_root()?;
    repo.filters()?;
    if tracked {
        repo.git(
            &[
                "diff",
                "--name-only",
                "-z",
                "--no-renames",
                "--no-ext-diff",
                "--no-textconv",
                "--no-relative",
                base,
                "--",
            ],
            PATCH,
        )
    } else {
        repo.git(&["ls-files", "--others", "--exclude-standard", "-z"], PATCH)
    }
}
pub(crate) fn make_patch(repo: &Repo<'_>, base: &str, raw: &[u8]) -> Result<Vec<u8>> {
    if !valid_hex(base, 40, 64) || raw.is_empty() || raw.len() > 8320 {
        return Err(ERR);
    }
    let text = std::str::from_utf8(raw).map_err(|_| ERR)?;
    let names: Vec<_> = text.split('\0').collect();
    if names.len() > 128
        || names.iter().map(|n| n.len()).sum::<usize>() > 8192
        || names.iter().any(|n| !valid_name(n))
        || names.windows(2).any(|p| p[0] >= p[1])
    {
        return Err(ERR);
    }
    repo.check_root()?;
    repo.filters()?;
    let tmp = Temp::new()?;
    let index = tmp.0.join("index");
    let run = |args: &[&str], max| {
        repo.fixed(
            &args.iter().map(OsStr::new).collect::<Vec<_>>(),
            Some(&index),
            None,
            max,
        )
    };
    run(&["read-tree", base], PATCH)?;
    for chunk in names.chunks(64) {
        let mut args = vec!["add", "-A", "--"];
        args.extend(chunk);
        run(&args, PATCH)?;
    }
    let mut args = vec![
        "diff",
        "--cached",
        "--binary",
        "--no-ext-diff",
        "--no-textconv",
        "--no-renames",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "--no-relative",
        base,
        "--",
    ];
    args.extend(names);
    run(&args, PATCH)
}
pub(crate) fn apply(repo: &Repo<'_>, raw: &[u8], write: bool) -> Result<Vec<u8>> {
    if raw.is_empty() || raw.len() > PATCH {
        return Err(ERR);
    }
    repo.check_root()?;
    repo.filters()?;
    let tmp = Temp::new()?;
    let path = tmp.0.join("patch");
    File::create(&path)
        .and_then(|mut f| f.write_all(raw))
        .map_err(|_| ERR)?;
    let run = |check| {
        let mut args = vec![
            OsStr::new("apply"),
            OsStr::new("--whitespace=nowarn"),
            OsStr::new("-p1"),
        ];
        if check {
            args.push(OsStr::new("--check"))
        }
        args.push(OsStr::new("-"));
        repo.fixed(
            &args,
            None,
            Some(File::open(&path).map_err(|_| ERR)?),
            PATCH,
        )
    };
    run(true).map_err(|e| if e == REPLACED { e } else { CONFLICT })?;
    if write {
        run(false)?;
    }
    Ok(Vec::new())
}
// Owner-side synchronous FFI. op=1 create, 2 patch, 3/4 check/apply, 5/6 paths.
// Pointer arguments are borrowed only during this call. Returned buffer is
// caller-owned until lyra_git_drop. Apply requires the caller's existing
// in-process commit mutex; the same-thread guard does not acquire a second lock.
/// Existing authorized Git primitive for the direct owner; exact expected
/// commit checked before worktree creation (no FFI/ABI change).
pub fn create_registered_worktree(
    root: &Path,
    identity: (u64, u64),
    dest: &Path,
    token: &str,
    expected_commit: &str,
) -> Result<String> {
    let repo = Repo {
        path: root,
        dev: identity.0,
        ino: identity.1,
    };
    let raw = create(&repo, dest, token, false, Some(expected_commit))?;
    String::from_utf8(raw).map_err(|_| BASE)
}
/// A newly created owner worktree must be based on the directly approved
/// repository directory, not an external gitdir, submodule link or common
/// directory. This is a cheap catalog hint; creation verifies the full
/// metadata layout immediately before the fixed Git operation.
pub fn owner_worktree_base_supported(root: &Path) -> bool {
    root.is_absolute()
        && root.canonicalize().is_ok_and(|p| p == root)
        && fs::symlink_metadata(root.join(".git")).is_ok_and(|m| m.is_dir())
        && [
            "commondir",
            "objects/info/alternates",
            "objects/info/http-alternates",
        ]
        .iter()
        .all(|p| {
            fs::symlink_metadata(root.join(".git").join(p))
                .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
        })
}

/// The ordinary checkout's Git metadata must not redirect to unrelated files.
/// The trusted local owner is the only writer of .git; it is hidden from the VM.
/// Reject traversal uncertainty and linked objects rather than bypassing an
/// existing grant, and never run an external Git filter or hook.
fn direct_owner_base(repo: &Repo<'_>) -> Result<()> {
    repo.verify()?;
    if !owner_worktree_base_supported(repo.path) {
        return Err(ROOT);
    }
    let git = repo.path.join(".git");
    let mut pending = vec![git.clone()];
    let mut entries = 0usize;
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir).map_err(|_| ROOT)? {
            let entry = entry.map_err(|_| ROOT)?;
            entries += 1;
            if entries > 131072 {
                return Err(BIG);
            }
            let kind = entry.file_type().map_err(|_| ROOT)?;
            if kind.is_dir() {
                pending.push(entry.path());
            } else if !kind.is_file() {
                return Err(ROOT);
            }
        }
    }
    // Ordinary worktrees may share metadata when launched from the generated
    // checkout, but never when choosing it as a new base. Reject local config
    // includes at this point, before following any such include in create().
    let config = git.join("config");
    let (code, out) = repo.run(
        &[
            OsStr::new("config"),
            OsStr::new("--file"),
            config.as_os_str(),
            OsStr::new("--no-includes"),
            OsStr::new("--name-only"),
            OsStr::new("--get-regexp"),
            OsStr::new(r"^include(if)?\."),
        ],
        None,
        None,
        1024,
        5,
    )?;
    if code != 1 || !out.is_empty() {
        return Err(ROOT);
    }
    repo.check_root()?;
    repo.verify()
}

/// Ordinary owner: select HEAD once inside the fixed Git transaction.
/// This never resets an existing branch or copies local modifications.
pub fn create_owner_worktree(
    root: &Path,
    identity: [u64; 2],
    dest: &Path,
    token: &str,
) -> Result<String> {
    let repo = Repo {
        path: root,
        dev: identity[0],
        ino: identity[1],
    };
    direct_owner_base(&repo)?;
    let raw = create(&repo, dest, token, false, None)?;
    String::from_utf8(raw).map_err(|_| BASE)
}
/// Bounded, read-only status for a directly authorized ordinary repository.
/// No raw output or caller arguments. Paths are candidates only; the owner
/// must intersect them with an independently authorized native preview before
/// any delivery to the guest. No Git metadata, branch names or diff content.
pub fn owner_git_status(root: &Path, identity: [u64; 2]) -> Result<Vec<(String, String)>> {
    let repo = Repo {
        path: root,
        dev: identity[0],
        ino: identity[1],
    };
    direct_owner_base(&repo)?;
    repo.filters()?;
    let (code, raw) = repo.run(
        &[
            OsStr::new("status"),
            OsStr::new("--porcelain=v1"),
            OsStr::new("-z"),
            OsStr::new("--untracked-files=all"),
            OsStr::new("--no-renames"),
            OsStr::new("--ignore-submodules=all"),
        ],
        None,
        None,
        512 * 1024,
        10,
    )?;
    if code != 0 {
        return Err(ERR);
    }
    let rows = status_rows(&raw)?;
    repo.check_root()?;
    repo.verify()?;
    Ok(rows)
}
fn status_rows(raw: &[u8]) -> Result<Vec<(String, String)>> {
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    if !raw.ends_with(&[0]) {
        return Err(ERR);
    }
    let mut out = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for (i, entry) in raw[..raw.len() - 1].split(|b| *b == 0).enumerate() {
        if i >= 8192 {
            return Err(BIG);
        }
        if entry.len() < 4 || entry[2] != b' ' || !entry[..2].iter().all(|b| b" MATDU?".contains(b))
        {
            // --no-renames excludes the two-path status records.
            return Err(ERR);
        }
        let Ok(path) = std::str::from_utf8(&entry[3..]) else {
            continue;
        };
        if !valid_name(path)
            || path
                .chars()
                .any(|c| matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        {
            continue;
        }
        if !seen.insert(path.to_owned()) {
            return Err(ERR);
        }
        out.push((
            std::str::from_utf8(&entry[..2])
                .map_err(|_| ERR)?
                .to_owned(),
            path.to_owned(),
        ));
    }
    Ok(out)
}

/// Check an explicit synthetic fixture's exact regular-file Git tree and
/// blob contents using the same fixed local Git/config gates. No worktree
/// mutation, arbitrary command or network; caller supplies compiled data.
pub fn verify_fixture_commit(
    root: &Path,
    identity: (u64, u64),
    expected: &[(&str, &[u8])],
) -> Result<String> {
    let repo = Repo {
        path: root,
        dev: identity.0,
        ino: identity.1,
    };
    repo.check_root()?;
    repo.filters()?;
    let raw = repo.git(&["rev-parse", "--verify", "HEAD^{commit}"], 128)?;
    let commit = std::str::from_utf8(&raw).map_err(|_| BASE)?.trim();
    if !valid_hex(commit, 40, 64) || expected.is_empty() || expected.len() > 32 {
        return Err(BASE);
    }
    let tree = repo.git(&["ls-tree", "-r", "-z", commit], 16 * 1024)?;
    let mut seen = std::collections::HashSet::new();
    for entry in tree.split(|b| *b == 0).filter(|e| !e.is_empty()) {
        let text = std::str::from_utf8(entry).map_err(|_| BASE)?;
        let (meta, name) = text.split_once('\t').ok_or(BASE)?;
        let mut words = meta.split(' ');
        if words.next() != Some("100644") || words.next() != Some("blob") {
            return Err(BASE);
        }
        let oid = words.next().filter(|s| valid_hex(s, 40, 64)).ok_or(BASE)?;
        if words.next().is_some() || !seen.insert(name) {
            return Err(BASE);
        }
        let data = expected
            .iter()
            .find(|(path, _)| *path == name)
            .map(|(_, data)| *data)
            .ok_or(BASE)?;
        if data.len() > 4096 || repo.git(&["cat-file", "blob", oid], 4096)? != data {
            return Err(BASE);
        }
    }
    if seen.len() != expected.len() {
        return Err(BASE);
    }
    repo.verify()?;
    repo.filters()?;
    Ok(commit.to_owned())
}
#[no_mangle]
pub unsafe extern "C" fn lyra_git(
    op: u32,
    root: *const std::ffi::c_char,
    dev: u64,
    ino: u64,
    arg: *const std::ffi::c_char,
    data: *const u8,
    len: usize,
    flag: u8,
    guard: *const std::ffi::c_void,
    out: *mut *mut u8,
    size: *mut usize,
) -> i32 {
    if root.is_null()
        || arg.is_null()
        || out.is_null()
        || size.is_null()
        || data.is_null()
        || len > PATCH
        || flag > 1
    {
        return ERR;
    }
    *out = ptr::null_mut();
    *size = 0;
    let repo = Repo {
        path: Path::new(OsStr::from_bytes(CStr::from_ptr(root).to_bytes())),
        dev,
        ino,
    };
    let argument = CStr::from_ptr(arg);
    let bytes = slice::from_raw_parts(data, len);
    let result = match op {
        1 => std::str::from_utf8(bytes)
            .map_err(|_| ERR)
            .and_then(|token| {
                create(
                    &repo,
                    Path::new(OsStr::from_bytes(argument.to_bytes())),
                    token,
                    flag == 1,
                    None,
                )
            }),
        2 => argument
            .to_str()
            .map_err(|_| ERR)
            .and_then(|base| make_patch(&repo, base, bytes)),
        3 | 4 if crate::share::held_commit(guard) => apply(&repo, bytes, op == 4),
        5 | 6 if len == 0 => argument
            .to_str()
            .map_err(|_| ERR)
            .and_then(|base| changed_paths(&repo, base, op == 5)),
        _ => Err(ERR),
    };
    match result {
        Ok(v) => {
            let b = v.into_boxed_slice();
            *size = b.len();
            *out = Box::into_raw(b).cast();
            0
        }
        Err(e) => e,
    }
}
#[no_mangle]
pub unsafe extern "C" fn lyra_git_drop(data: *mut u8, size: usize) {
    if !data.is_null() {
        drop(Box::from_raw(ptr::slice_from_raw_parts_mut(data, size)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn path_and_base_bounds() {
        for p in [
            "",
            "../separate",
            "/root",
            "a//b",
            "a\\b",
            "a/.",
            "a/..",
            "a\n",
        ] {
            assert!(!valid_name(p));
        }
        for p in ["-dash", "a/b", "résumé", "日本語"] {
            assert!(valid_name(p));
        }
        assert!(!valid_hex("HEAD", 40, 64));
    }
    #[test]
    fn fixed_status_is_bounded_and_never_treats_second_paths_as_records() {
        assert_eq!(
            status_rows(b" M visible.txt\0?? other.txt\0").unwrap(),
            vec![
                (" M".into(), "visible.txt".into()),
                ("??".into(), "other.txt".into())
            ]
        );
        assert!(status_rows(b"R  destination\0source\0").is_err());
        assert!(status_rows(b" M missing-separator").is_err());
        assert_eq!(
            status_rows(b" M bad/../outside\0?? valid.txt\0")
                .unwrap()
                .len(),
            1
        );
    }
    #[test]
    fn fixed_status_reads_local_repository_without_index_write_or_filter_execution() {
        let tmp = Temp::new().unwrap();
        let root = tmp.0.canonicalize().unwrap();
        let m = fs::metadata(&root).unwrap();
        let identity = [m.dev(), m.ino()];
        let git = |args: &[&str]| {
            assert!(Command::new("/usr/bin/git")
                .current_dir(&root)
                .env_clear()
                .env("HOME", &root)
                .env("PATH", "/usr/bin:/bin")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .args(args)
                .status()
                .unwrap()
                .success());
        };
        git(&["init", "-q", "--template="]);
        fs::write(root.join("visible.txt"), b"old").unwrap();
        fs::write(root.join(".env"), b"synthetic-private").unwrap();
        git(&["add", "--", "visible.txt", ".env"]);
        git(&[
            "-c",
            "user.name=Local",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "fixture",
        ]);
        fs::write(root.join("visible.txt"), b"new").unwrap();
        fs::write(root.join(".env"), b"synthetic-private-change").unwrap();
        let index = root.join(".git/index");
        let before = fs::read(&index).unwrap();
        let stamp = fs::metadata(&index).unwrap();
        let rows = owner_git_status(&root, identity).unwrap();
        assert!(rows.contains(&(" M".into(), "visible.txt".into())));
        assert!(rows.contains(&(" M".into(), ".env".into())));
        assert_eq!(before, fs::read(&index).unwrap());
        let after = fs::metadata(&index).unwrap();
        assert_eq!(
            (stamp.ino(), stamp.mtime(), stamp.mtime_nsec()),
            (after.ino(), after.mtime(), after.mtime_nsec())
        );
        git(&["config", "--local", "filter.test.clean", "false"]);
        assert!(owner_git_status(&root, identity).is_err());
    }
    #[test]
    fn guard_is_bound_to_the_exact_current_thread() {
        let guard = crate::share::lyra_commit_acquire();
        assert!(!guard.is_null());
        let addr = guard as usize;
        assert!(crate::share::held_commit(guard.cast()));
        assert!(
            !thread::spawn(move || crate::share::held_commit(addr as *const _))
                .join()
                .unwrap()
        );
        unsafe {
            crate::share::lyra_commit_release(guard);
        }
        assert!(!crate::share::held_commit(guard.cast()));
    }
}
