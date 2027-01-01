//! Single project-index format shared by the standalone owner endpoints and
//! the transitional state worker. Guest input never reaches this registry.
use crate::{
    error::{Error, Result},
    state::{overlap, StateRoot, MAX_STATE},
    strict_json,
    vm_registry::valid_vm_name,
};
use lyra_runtime_core::unicode::casefold;
use serde::Serialize;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
#[cfg(unix)]
use std::os::unix::{ffi::OsStrExt, fs::MetadataExt};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    pub key: String,
    pub root: String,
    pub name: String,
    pub target: String,
    pub identity: [u64; 2],
    pub shared: bool,
}

fn project_error(message: &'static str) -> Error {
    Error::Project(message)
}
fn state_error(message: &'static str) -> Error {
    Error::State(message)
}
pub(crate) fn hex_lower(s: &str, lo: usize, hi: usize) -> bool {
    (lo..=hi).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn number(value: &Value) -> bool {
    value.is_i64() || value.is_u64()
}
pub(crate) fn identity_shape(value: &Value) -> bool {
    value
        .as_array()
        .is_some_and(|a| a.len() == 2 && a.iter().all(number))
}
fn identity_value(value: &Value) -> Option<[u64; 2]> {
    let a = value.as_array()?;
    Some([a.first()?.as_u64()?, a.get(1)?.as_u64()?])
}

/// Test-only observer for an owner-selected existing checkout. Reuse the
/// same project target and key calculation as ordinary registered projects;
/// no guest/SDK path is accepted and no project is added to the index.
#[cfg(all(test, unix))]
pub(crate) fn existing_guest_target(
    path: &Path,
    home: &Path,
    key: &str,
    identity: [u64; 2],
) -> Result<String> {
    let p = project(path, home)?;
    if p.key != key || Path::new(&p.root) != path || p.identity != identity {
        return Err(Error::Invalid);
    }
    Ok(p.target)
}
#[cfg(unix)]
pub(crate) fn project(path: &Path, home: &Path) -> Result<Project> {
    let path =
        fs::canonicalize(path).map_err(|_| project_error("Не удалось открыть папку на Mac"))?;
    let st = fs::metadata(&path).map_err(|_| project_error("Не удалось открыть папку на Mac"))?;
    if !st.is_dir() || path.parent().is_none() || path == home {
        return Err(project_error("Выберите отдельную папку проекта"));
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| project_error("Недопустимое имя папки проекта"))?;
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.len() > 255
        || name
            .chars()
            .any(|c| (c as u32) < 32 || c as u32 == 127 || c == '/' || c == '\\')
    {
        return Err(project_error("Недопустимое имя папки проекта"));
    }
    let root = path
        .to_str()
        .ok_or_else(|| project_error("Недопустимый путь проекта"))?
        .to_owned();
    let key = crate::hex(&Sha256::digest(path.as_os_str().as_bytes())[..8]);
    Ok(Project {
        key,
        root,
        name: name.to_owned(),
        target: format!("/home/ubuntu/projects/{name}"),
        identity: [st.dev(), st.ino()],
        shared: false,
    })
}
#[cfg(not(unix))]
fn project(_: &Path, _: &Path) -> Result<Project> {
    Err(Error::Invalid)
}

#[derive(Clone)]
pub struct Index {
    pub folders: Map<String, Value>,
    pub projects: Vec<Project>,
}

fn read_index(root: &StateRoot) -> Result<Value> {
    match root.read("projects.json")? {
        None => Ok(json!({})),
        Some(raw) => strict_json::parse(&raw).map_err(|_| state_error("Invalid project index")),
    }
}

impl Index {
    pub fn load(root: &StateRoot, home: &Path) -> Result<Self> {
        let value = read_index(root)?;
        let folders = value
            .as_object()
            .ok_or_else(|| state_error("Invalid project index"))?
            .clone();
        let projects = restore(&folders, home)?;
        Ok(Self { folders, projects })
    }

    pub fn add(
        &mut self,
        root: &StateRoot,
        home: &Path,
        protected: &Path,
        path: &str,
    ) -> Result<String> {
        let expanded = expand_home(path, home)?;
        if !expanded.is_absolute() {
            return Err(project_error("Введите полный путь к папке на Mac"));
        }
        let record = project(&expanded, home)?;
        let path = Path::new(&record.root);
        if overlap(path, root.private_path())? || overlap(path, protected)? {
            return Err(project_error(
                "Папка пересекается с приватными данными Lyra",
            ));
        }
        if casefold(&record.name).starts_with("lyra-wt-") {
            return Err(project_error("Имя зарезервировано для worktree"));
        }
        if self
            .projects
            .iter()
            .any(|p| p.key == record.key || p.identity == record.identity)
        {
            return Err(project_error("Эта папка уже добавлена"));
        }
        self.folders = remember(root, &self.folders, &record, false, None)?;
        let key = record.key.clone();
        self.projects.push(record);
        Ok(key)
    }

    pub fn shared(&mut self, root: &StateRoot, key: &str, value: bool) -> Result<()> {
        let record = self
            .projects
            .iter_mut()
            .find(|p| p.key == key)
            .ok_or(Error::Invalid)?;
        self.folders = remember(root, &self.folders, record, false, Some(value))?;
        record.shared = value;
        Ok(())
    }

    pub fn remove(&mut self, root: &StateRoot, key: &str) -> Result<()> {
        let index = self
            .projects
            .iter()
            .position(|p| p.key == key)
            .ok_or(Error::Invalid)?;
        if worktree_reference(root, key)? {
            return Err(project_error("У проекта есть сохранённые worktree"));
        }
        if vm_reference(root, key)? {
            return Err(project_error(
                "Сначала удалите VM, которой разрешена эта папка",
            ));
        }
        self.folders = remember(root, &self.folders, &self.projects[index], true, None)?;
        self.projects.remove(index);
        Ok(())
    }

    pub fn json(&self) -> Value {
        json!({"folders":self.folders,"projects":self.projects})
    }

    pub fn catalog(&self) -> Value {
        // This is the standalone owner slice, not a fictional VM catalog.
        let projects:Vec<_>=self.projects.iter().map(|p|json!({"key":p.key,"root":p.root,"target":p.target,"sessions":{},"shared":p.shared})).collect();
        json!({"backend":"qemu","projects":projects,"qemu":{"available":false,"error":"Native owner slice: VM operations are not migrated yet","vms":[]},"running":[]})
    }
}

pub(crate) fn expand_home(path: &str, home: &Path) -> Result<PathBuf> {
    if path == "~" {
        return Ok(home.to_owned());
    }
    if let Some(tail) = path.strip_prefix("~/") {
        return Ok(home.join(tail));
    }
    if path.starts_with('~') {
        // Legacy adapter expands named-user paths before this call. The
        // standalone slice must not guess another user's home directory.
        return Err(project_error("Проверьте путь к папке"));
    }
    Ok(PathBuf::from(path))
}

fn validate_folders(folders: &Map<String, Value>) -> Result<()> {
    for (folder, entry) in folders {
        let entry = entry
            .as_object()
            .ok_or_else(|| state_error("Invalid project entry"))?;
        if !Path::new(folder).is_absolute()
            || folder.contains('\0')
            || !entry.get("identity").is_some_and(identity_shape)
            || entry.get("shared").is_some_and(|v| !v.is_boolean())
        {
            return Err(state_error("Invalid project identity"));
        }
    }
    Ok(())
}

#[cfg(unix)]
fn restore(folders: &Map<String, Value>, home: &Path) -> Result<Vec<Project>> {
    validate_folders(folders)?;
    let mut records = Vec::new();
    for (folder, entry) in folders {
        let path = Path::new(folder);
        let Some(identity) = identity_value(&entry["identity"]) else {
            continue;
        };
        let Ok(st) = fs::symlink_metadata(path) else {
            continue;
        };
        if !st.is_dir() || st.file_type().is_symlink() || [st.dev(), st.ino()] != identity {
            continue;
        }
        let Ok(mut record) = project(path, home) else {
            continue;
        };
        if record.root != *folder || record.identity != identity {
            continue;
        }
        record.shared = entry
            .get("shared")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        // Keep the Python dict's last-value semantics on a SHA key collision.
        if let Some(slot) = records
            .iter_mut()
            .find(|p: &&mut Project| p.key == record.key)
        {
            *slot = record;
        } else {
            records.push(record);
        }
    }
    Ok(records)
}
#[cfg(not(unix))]
fn restore(_: &Map<String, Value>, _: &Path) -> Result<Vec<Project>> {
    Err(Error::Invalid)
}

// Python json.dumps(indent=2) ensures ASCII. Apply the same escaping to
// serde's pretty JSON for exact size accounting of non-ASCII project names.
pub(crate) fn ascii_pretty(value: &Value) -> Result<Vec<u8>> {
    use std::fmt::Write as _;
    let pretty =
        serde_json::to_string_pretty(value).map_err(|_| state_error("Invalid project index"))?;
    let mut out = String::new();
    for ch in pretty.chars() {
        if ch as u32 > 126 {
            let mut units = [0; 2];
            for unit in ch.encode_utf16(&mut units) {
                write!(out, "\\u{unit:04x}").unwrap();
            }
        } else {
            out.push(ch);
        }
    }
    let out = out.into_bytes();
    if out.len() > MAX_STATE {
        return Err(state_error("Settings too large"));
    }
    Ok(out)
}

pub fn remember(
    root: &StateRoot,
    folders: &Map<String, Value>,
    record: &Project,
    remove: bool,
    shared: Option<bool>,
) -> Result<Map<String, Value>> {
    validate_folders(folders)?;
    // Existing Runtime verifies the current saved file is well-formed before
    // publishing its in-memory index. Never overwrite malformed state.
    read_index(root)?;
    let mut folders = folders.clone();
    if remove {
        folders.shift_remove(&record.root);
    } else {
        folders.insert(
            record.root.clone(),
            json!({"identity":record.identity,"shared":shared.unwrap_or(record.shared)}),
        );
    }
    let bytes = ascii_pretty(&Value::Object(folders.clone()))?;
    root.write("projects.json", &bytes)?;
    Ok(folders)
}

/// Transitional trusted state-worker payload (never an HTTP request). The
/// Python controller already owns the checked Project and reference gates.
pub fn remember_record(
    root: &StateRoot,
    folders: Value,
    path: String,
    identity: [u64; 2],
    shared: bool,
    remove: bool,
) -> Result<Value> {
    let folders = folders
        .as_object()
        .ok_or_else(|| state_error("Invalid project index"))?;
    if !Path::new(&path).is_absolute() || path.contains('\0') {
        return Err(state_error("Invalid project identity"));
    }
    let record = Project {
        key: String::new(),
        root: path,
        name: String::new(),
        target: String::new(),
        identity,
        shared,
    };
    Ok(Value::Object(remember(
        root, folders, &record, remove, None,
    )?))
}

fn worktree_reference(root: &StateRoot, key: &str) -> Result<bool> {
    Ok(crate::worktrees::load(root)?
        .values()
        .any(|row| row["project"] == key))
}

pub(crate) fn vm_reference(root: &StateRoot, key: &str) -> Result<bool> {
    for name in root.vm_names()?.into_iter().filter(|s| valid_vm_name(s)) {
        let (Some(raw), _) = root.mount_shares(&name)? else {
            continue;
        };
        let data = strict_json::parse_state(&raw)
            .ok_or_else(|| state_error("Invalid VM share references"))?;
        let rows = data
            .as_array()
            .ok_or_else(|| state_error("Invalid VM share references"))?;
        for entry in rows {
            let row = entry
                .as_object()
                .ok_or_else(|| state_error("Invalid VM share references"))?;
            if row.get("key").and_then(Value::as_str) == Some(key) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Ordinary POSIX controller only: retain one exact cached index per inherited
/// owner handle. Legacy standalone Index methods above remain separate.
#[cfg(unix)]
pub(crate) mod controller {
    use super::*;
    use std::{fs::OpenOptions, os::unix::fs::OpenOptionsExt};

    #[derive(Clone)]
    pub(crate) struct Session {
        index: Index,
        raw: Option<Vec<u8>>,
    }

    /// One authoritative ordinary owner cache, shared by the state worker
    /// and its Hyper listener. Legacy is selected by load, never by a
    /// failed operation. A fresh request may load only an unloaded cache.
    #[derive(Default)]
    pub(crate) enum Cache {
        #[default]
        Unloaded,
        Legacy(Vec<u8>),
        Typed(Session),
    }
    impl Cache {
        pub(crate) fn select(&mut self, session: Option<Session>, reply: &Reply) -> Result<()> {
            *self = match session {
                Some(session) => Self::Typed(session),
                // No typed session exists. Keep the exact historical receipt
                // from the read-time decision, not a second unpinned read.
                None if reply.0["missing"] == false => Self::Legacy(reply.1.clone()),
                None => return Err(Error::Invalid),
            };
            Ok(())
        }
        pub(crate) fn current(&self) -> Option<&Session> {
            if let Self::Typed(session) = self {
                Some(session)
            } else {
                None
            }
        }
        pub(crate) fn current_mut(&mut self) -> Option<&mut Session> {
            if let Self::Typed(session) = self {
                Some(session)
            } else {
                None
            }
        }
    }

    /// One ordinary owner's typed cache and unacknowledged native
    /// metadata receipt. No new persisted index, generation file or writer.
    #[derive(Default)]
    pub(crate) struct OwnerCache {
        state: Cache,
        pending_index: Option<Option<String>>,
    }
    impl OwnerCache {
        pub(crate) fn state(&self) -> &Cache {
            &self.state
        }
        pub(crate) fn select(&mut self, session: Option<Session>, reply: &Reply) -> Result<()> {
            self.state.select(session, reply)?;
            self.pending_index = None;
            Ok(())
        }
        /// Publication on the ordinary listener cannot fall through to a
        /// legacy writer merely because a concurrent stale edit invalidated
        /// the native cache. An explicitly selected legacy codec is allowed
        /// only for its same exact persisted bytes.
        pub(crate) fn verify_selected(&self, state: &StateRoot) -> Result<()> {
            match &self.state {
                Cache::Typed(session) => session.verify_current(state),
                Cache::Legacy(raw) if state.read("projects.json")?.as_deref() == Some(raw) => {
                    Ok(())
                }
                _ => Err(Error::State("Project index changed")),
            }
        }
        pub(crate) fn current(&self) -> Option<&Session> {
            self.state.current()
        }
        pub(crate) fn current_mut(&mut self) -> Option<&mut Session> {
            self.state.current_mut()
        }
        pub(crate) fn invalidate(&mut self) {
            *self = Self::default();
        }
        pub(crate) fn acknowledge(&mut self) {
            self.pending_index = None;
        }
        /// The preselected old codec remains selected after its own exact
        /// authorized commit; this is not a new codec classification.
        pub(crate) fn legacy_commit(&mut self, expected: Option<&[u8]>, raw: &[u8]) {
            if let Cache::Legacy(prior) = &mut self.state {
                if expected == Some(prior.as_slice()) {
                    *prior = raw.to_vec();
                }
            }
        }
        /// One exact typed transaction for all ordinary project metadata.
        /// The shared project writer gate serializes reference publication.
        pub(crate) fn change_direct(
            &mut self,
            state: &StateRoot,
            home: &Path,
            change: DirectChange<'_>,
        ) -> Result<Option<String>> {
            let session = self.state.current_mut().ok_or(Error::Invalid)?;
            let old = session.raw.clone();
            let key = session.direct_change(state, home, change)?;
            if session.raw != old && self.pending_index.is_none() {
                // None (missing index) is an exact predecessor too.
                self.pending_index = Some(old.as_deref().map(|b| crate::hex(&Sha256::digest(b))));
            }
            Ok(key)
        }
        /// A controller may reobserve only an exact native predecessor.
        /// Multiple mutations coalesce under one session; external edits
        /// never silently become authorized cached rows.
        pub(crate) fn observe(
            &mut self,
            state: &StateRoot,
            expected: Option<&str>,
        ) -> Result<Reply> {
            let unchanged = || Ok((json!({"ok":true,"unchanged":true}), vec![]));
            const CHANGED: Error = Error::State("Project index changed");
            let digest = |raw: &[u8]| crate::hex(&Sha256::digest(raw));
            if let Cache::Legacy(raw) = &self.state {
                if state.read("projects.json")?.as_deref() != Some(raw)
                    || expected != Some(digest(raw).as_str())
                {
                    return Err(CHANGED);
                }
                return unchanged();
            }
            let session = self.state.current().ok_or(CHANGED)?;
            session.verify_current(state)?;
            let current = session.raw.as_deref().map(digest);
            if expected == current.as_deref() {
                self.pending_index = None;
                return unchanged();
            }
            if self.pending_index.as_ref().map(|p| p.as_deref()) != Some(expected) {
                return Err(CHANGED);
            }
            let packet = snapshot(session.raw.as_deref(), Some(&session.index))?;
            self.pending_index = None;
            Ok(packet)
        }
    }

    /// Exact saved project directory identity over the entire preview.
    pub(crate) struct PreviewProject {
        pub(crate) record: Project,
        file: std::fs::File,
    }
    impl PreviewProject {
        pub(crate) fn verify(&self) -> Result<()> {
            recheck(&self.record, &self.file)
        }
    }

    fn typed(raw: Option<&[u8]>) -> Option<Map<String, Value>> {
        let v = match raw {
            None => json!({}),
            Some(b) => strict_json::parse_state(b)?,
        };
        let o = v.as_object()?;
        // Never narrow a historical unknown field, oversized integer or
        // unsupported legacy Python value. Select the old codec at read time.
        for (_, row) in o {
            let item = row.as_object()?;
            if !item.keys().all(|k| k == "identity" || k == "shared")
                || !item.get("identity").is_some_and(identity_shape)
                || item.get("shared").is_some_and(|v| !v.is_boolean())
            {
                return None;
            }
        }
        validate_folders(o).ok()?;
        Some(o.clone())
    }

    type Reply = (Value, Vec<u8>);
    pub(crate) fn catalog_reply(value: Value) -> Result<Reply> {
        let bytes = serde_json::to_vec(&value).map_err(|_| Error::Invalid)?;
        if bytes.len() > 4 * MAX_STATE {
            return Err(state_error("Catalog too large"));
        }
        Ok((json!({"ok":true}), bytes))
    }

    pub(crate) fn catalog(
        state: &StateRoot,
        session: Option<&Session>,
        expected: Option<&[u8]>,
        request: &[u8],
    ) -> Result<Reply> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Request {
            qemu: Value,
            legacy: Option<Vec<Project>>,
        }
        let check = || {
            if let Some(s) = session {
                if s.raw.as_deref() != expected {
                    return Err(state_error("Project index changed"));
                }
                s.verify_current(state)
            } else if state.read("projects.json")?.as_deref() != expected {
                Err(state_error("Project index changed"))
            } else {
                Ok(())
            }
        };
        check()?;
        let value = strict_json::parse(request).map_err(|_| Error::Invalid)?;
        let input: Request = serde_json::from_value(value).map_err(|_| Error::Invalid)?;
        let rows = match (session, input.legacy.as_deref()) {
            (Some(s), None) => &s.index().projects[..],
            // Historical Python codec supplies display records only. Never
            // install them in a Session or use them for an approval.
            (None, Some(rows)) if expected.is_some() => rows,
            _ => return Err(Error::Invalid),
        };
        let reply = catalog_reply(crate::owner::management_view::project_catalog(
            rows, input.qemu,
        )?)?;
        check()?;
        Ok(reply)
    }

    fn snapshot(raw: Option<&[u8]>, index: Option<&Index>) -> Result<Reply> {
        let mut b = raw.unwrap_or_default().to_vec();
        let size = b.len();
        if let Some(i) = index {
            let projection = serde_json::to_vec(&i.projects).map_err(|_| Error::Invalid)?;
            if size
                .checked_add(projection.len())
                .is_none_or(|v| v > 4 * MAX_STATE)
            {
                return Err(state_error("Settings too large"));
            }
            b.extend(projection);
        }
        Ok((
            json!({"ok":true,"native":index.is_some(),"missing":raw.is_none(),"rawLen":size}),
            b,
        ))
    }

    pub(crate) fn load(state: &StateRoot, home: &Path) -> Result<(Option<Session>, Reply)> {
        let raw = state.read("projects.json")?;
        let Some(folders) = typed(raw.as_deref()) else {
            // The caller must parse and validate using its existing compatible
            // codec. No Rust mutation session exists in this branch.
            return Ok((None, snapshot(raw.as_deref(), None)?));
        };
        let index = Index {
            projects: restore(&folders, home)?,
            folders,
        };
        let reply = match snapshot(raw.as_deref(), Some(&index)) {
            Ok(reply) => reply,
            Err(Error::State("Settings too large")) => {
                return Ok((None, snapshot(raw.as_deref(), None)?))
            }
            Err(e) => return Err(e),
        };
        if state.read("projects.json")? != raw {
            return Err(state_error("Project index changed"));
        }
        Ok((Some(Session { index, raw }), reply))
    }

    fn exact(h: &Value, extra: &[&str]) -> Result<()> {
        let fields = h.as_object().ok_or(Error::Invalid)?;
        if fields.len() != 4 + extra.len()
            || !["op", "id", "kind", "missing"]
                .iter()
                .chain(extra)
                .all(|k| fields.contains_key(*k))
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
    fn text<'a>(h: &'a Value, k: &str) -> Result<&'a str> {
        h.get(k)
            .and_then(Value::as_str)
            .filter(|s| !s.contains('\0'))
            .ok_or(Error::Invalid)
    }
    pub(crate) fn pin(record: &Project) -> Result<std::fs::File> {
        let path = Path::new(&record.root);
        let f = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(path)
            .map_err(|_| project_error("Папка проекта заменена"))?;
        recheck(record, &f)?;
        Ok(f)
    }
    pub(crate) fn recheck(record: &Project, f: &std::fs::File) -> Result<()> {
        let path = Path::new(&record.root);
        let check = || -> std::io::Result<bool> {
            let st = f.metadata()?;
            let visible = fs::symlink_metadata(path)?;
            Ok(st.is_dir()
                && visible.is_dir()
                && [st.dev(), st.ino()] == record.identity
                && [visible.dev(), visible.ino()] == record.identity
                && fs::canonicalize(path)? == path)
        };
        if check().unwrap_or(false) {
            Ok(())
        } else {
            Err(project_error("Папка проекта заменена"))
        }
    }

    /// Same committed project-index transaction, called in process by the
    /// direct HTTP owner. No state pipe, secondary writer or fallback.
    pub(crate) enum DirectChange<'a> {
        Add { path: &'a str, protected: &'a Path },
        Shared { key: &'a str, shared: bool },
        Remove { key: &'a str },
    }
    impl Session {
        pub(crate) fn index(&self) -> &Index {
            &self.index
        }
        pub(crate) fn raw_snapshot(&self)->Option<&[u8]> {self.raw.as_deref()}
        pub(crate) fn verify_current(&self, state: &StateRoot) -> Result<()> {
            if state.read("projects.json")? != self.raw {
                return Err(state_error("Project index changed"));
            }
            Ok(())
        }
        /// Typed ordinary worktree publication may not race removal of its
        /// logical project or use a substituted registered source checkout.
        pub(crate) fn check_worktree_lineage(
            &self,
            state: &StateRoot,
            home: &Path,
            row: &Value,
        ) -> Result<()> {
            self.verify_current(state)?;
            let logical = row["project"].as_str().ok_or(Error::Invalid)?;
            let source = row["source"].as_str().ok_or(Error::Invalid)?;
            let base = self
                .index
                .projects
                .iter()
                .find(|p| p.key == logical)
                .ok_or(project_error("Исходный проект не зарегистрирован"))?;
            let base_pin = pin(base)?;
            if source != logical {
                let mut found = false;
                for (id, record) in crate::worktrees::load(state)? {
                    if record["project"] != logical {
                        continue;
                    }
                    let path = state
                        .path()
                        .join("worktrees")
                        .join(record["name"].as_str().ok_or(Error::Invalid)?);
                    if crate::hex(&Sha256::digest(path.as_os_str().as_bytes())[..8]) != source {
                        continue;
                    }
                    let (key, identity, path) =
                        crate::owner::mount_plan::registered_checkout(state, &id, &record)?;
                    if key == source {
                        let source = project(&path, home)?;
                        if source.identity != identity
                            || source.key != key
                            || Path::new(&source.root) != path
                        {
                            return Err(Error::Invalid);
                        }
                        let fd = pin(&source)?;
                        recheck(&source, &fd)?;
                        found = true;
                        break;
                    }
                }
                if !found {
                    return Err(project_error("Исходный проект не зарегистрирован"));
                }
            }
            recheck(base, &base_pin)?;
            self.verify_current(state)
        }
        /// Existing legacy-profile mount publication still uses the staged
        /// seed transaction. Require its exact host-pinned rows to remain
        /// in this typed approval index before and after the effect.
        pub(crate) fn check_mount_rows(&self, state: &StateRoot, raw: &[u8]) -> Result<()> {
            self.verify_current(state)?;
            let rows = strict_json::parse_state(raw).ok_or(Error::Invalid)?;
            for row in rows.as_array().ok_or(Error::Invalid)? {
                let share = crate::owner::vm_store::Share::from_saved(row.clone())?;
                let p = self
                    .index
                    .projects
                    .iter()
                    .find(|p| {
                        p.key == share.key
                            && Path::new(&p.root) == share.path
                            && p.identity == share.identity
                    })
                    .ok_or(project_error("Папка исключена из пула проектов"))?;
                let fd = pin(p)?;
                recheck(p, &fd)?;
            }
            self.verify_current(state)
        }
        /// Derive the same registered-directory/inode overlap graph used by
        /// the previous Python reservation. Computing it in the journal
        /// admission critical section means a concurrent add cannot leave
        /// a stale caller-provided overlap set. No model/scheduling effect.
        pub(crate) fn reservation_overlap(
            &self,
            state: &StateRoot,
            home: &Path,
            job: &Value,
        ) -> Result<Vec<String>> {
            self.verify_current(state)?;
            if job["mode"] != "read-write" {
                return Ok(vec![]);
            }
            let target = job["targetVm"]
                .as_str()
                .filter(|v| valid_vm_name(v))
                .ok_or(Error::Invalid)?;
            let key = job
                .get("targetProjectKey")
                .unwrap_or(&job["projectKey"])
                .as_str()
                .ok_or(Error::Invalid)?;
            let raw = state.read("worktrees.json")?;
            let mut candidates = self.index.projects.clone();
            for (id, row) in crate::worktrees::load(state)? {
                if !row["vms"]
                    .as_array()
                    .is_some_and(|v| v.iter().any(|x| x == target))
                {
                    continue;
                }
                let (registered, identity, path) =
                    crate::owner::mount_plan::registered_checkout(state, &id, &row)?;
                let p = project(&path, home)?;
                if p.key != registered || p.identity != identity || Path::new(&p.root) != path {
                    return Err(Error::Invalid);
                }
                candidates.push(p);
            }
            let selected = candidates
                .iter()
                .find(|p| p.key == key)
                .ok_or(project_error("Проект не зарегистрирован в Lyra"))?;
            let selected_pin = pin(selected)?;
            let ancestors = |p: &Project| -> Result<Vec<[u64; 2]>> {
                let fd = pin(p)?;
                let records = Path::new(&p.root)
                    .ancestors()
                    .map(|path| {
                        let meta = fs::metadata(path).map_err(|_| {
                            project_error("Не удалось проверить пересечение папок проектов")
                        })?;
                        Ok([meta.dev(), meta.ino()])
                    })
                    .collect::<Result<Vec<_>>>()?;
                recheck(p, &fd)?;
                Ok(records)
            };
            let ours = ancestors(selected)?;
            let mut out = Vec::new();
            for p in &candidates {
                if (ours.contains(&p.identity) || ancestors(p)?.contains(&selected.identity))
                    && !out.contains(&p.key)
                {
                    out.push(p.key.clone());
                }
            }
            recheck(selected, &selected_pin)?;
            if state.read("worktrees.json")? != raw {
                return Err(state_error("Worktree registry changed"));
            }
            self.verify_current(state)?;
            Ok(out)
        }
        pub(crate) fn approve_preview(
            &self,
            state: &StateRoot,
            key: &str,
            filters: &Value,
        ) -> Result<PreviewProject> {
            self.verify_current(state)?;
            let request = json!([{"key":key,"mode":"read-only","filters":filters}]);
            let rows = crate::owner::vm_store::requested_rows(&self.index, &request)?;
            let [(record, _)] = rows.as_slice() else {
                return Err(Error::Invalid);
            };
            if overlap(Path::new(&record.root), state.private_path())? {
                return Err(project_error(
                    "Папка пересекается с приватными данными Lyra",
                ));
            }
            let file = pin(record)?;
            self.verify_current(state)?;
            Ok(PreviewProject {
                record: (*record).clone(),
                file,
            })
        }
        /// Resolve and pin every requested directory before returning any row.
        /// This is not a mount grant. Mount and preview retain their own checks.
        pub(crate) fn approve_projects(
            &self,
            state: &StateRoot,
            expected: Option<&[u8]>,
            requests: &Value,
        ) -> Result<Reply> {
            if self.raw.as_deref() != expected {
                return Err(project_error("Project index changed"));
            }
            let current = || {
                self.verify_current(state).map_err(|e| match e {
                    Error::State("Project index changed") => project_error("Project index changed"),
                    other => other,
                })
            };
            current()?;
            let rows = crate::owner::vm_store::requested_rows(&self.index, requests)?;
            let mut pins = Vec::with_capacity(rows.len());
            let mut result = Vec::with_capacity(rows.len());
            for (record, row) in rows {
                pins.push((record, pin(record)?));
                result.push(row);
            }
            let bytes = serde_json::to_vec(&result).map_err(|_| Error::Invalid)?;
            if bytes.len() > 4 * MAX_STATE {
                return Err(Error::Invalid);
            }
            for (record, file) in &pins {
                recheck(record, file)?;
            }
            current()?;
            Ok((json!({"ok":true}), bytes))
        }
        pub(crate) fn direct_change(
            &mut self,
            state: &StateRoot,
            home: &Path,
            change: DirectChange<'_>,
        ) -> Result<Option<String>> {
            let expected = self.raw.clone();
            let missing = expected.is_none();
            let is_add = matches!(change, DirectChange::Add { .. });
            let prev: Vec<_> = self.index.projects.iter().map(|p| p.key.clone()).collect();
            // The body and fixed header are in-memory views of this same
            // Session and caller-owned typed change. Reuse the exact existing
            // CAS/pins/error path, not an rpc execution or external IO.
            let h = match change {
                DirectChange::Add { path, protected } => {
                    let path = expand_home(path, home)?;
                    json!({"op":"project-index-change","id":0,"kind":"add","missing":missing,"path":path.to_str().ok_or(Error::Invalid)?,"protected":protected.to_str().ok_or(Error::Invalid)?})
                }
                DirectChange::Shared { key, shared } => {
                    json!({"op":"project-index-change","id":0,"kind":"shared","missing":missing,"key":key,"shared":shared})
                }
                DirectChange::Remove { key } => {
                    json!({"op":"project-index-change","id":0,"kind":"remove","missing":missing,"key":key})
                }
            };
            self.change(state, home, &h, expected.as_deref().unwrap_or_default())?;
            if !is_add {
                return Ok(None);
            }
            let mut added = self
                .index
                .projects
                .iter()
                .filter(|p| !prev.contains(&p.key));
            let key = added
                .next()
                .ok_or_else(|| state_error("Invalid project index response"))?
                .key
                .clone();
            if added.next().is_some() {
                return Err(state_error("Invalid project index response"));
            }
            Ok(Some(key))
        }
    }

    impl Session {
        pub(crate) fn change(
            &mut self,
            state: &StateRoot,
            home: &Path,
            h: &Value,
            body: &[u8],
        ) -> Result<Reply> {
            let missing = h
                .get("missing")
                .and_then(Value::as_bool)
                .ok_or(Error::Invalid)?;
            if body.len() > MAX_STATE || (missing && !body.is_empty()) {
                return Err(Error::Invalid);
            }
            let expected = (!missing).then_some(body);
            if self.raw.as_deref() != expected
                || state.read("projects.json")?.as_deref() != expected
            {
                return Err(state_error("Project index changed"));
            }
            let mut next = self.index.clone();
            let kind = text(h, "kind")?;
            let mut pinned = None;
            match kind {
                "add" => {
                    exact(h, &["path", "protected"])?;
                    let path = Path::new(text(h, "path")?);
                    if !path.is_absolute() {
                        return Err(project_error("Введите полный путь к папке на Mac"));
                    }
                    let record = project(path, home)?;
                    let protected = Path::new(text(h, "protected")?);
                    if !protected.is_absolute() {
                        return Err(Error::Invalid);
                    }
                    if overlap(Path::new(&record.root), state.private_path())?
                        || overlap(Path::new(&record.root), protected)?
                    {
                        return Err(project_error(
                            "Папка пересекается с приватными данными Lyra",
                        ));
                    }
                    if casefold(&record.name).starts_with("lyra-wt-") {
                        return Err(project_error("Имя зарезервировано для worktree"));
                    }
                    if next
                        .projects
                        .iter()
                        .any(|p| p.key == record.key || p.identity == record.identity)
                    {
                        return Err(project_error("Эта папка уже добавлена"));
                    }
                    pinned = Some((record.clone(), pin(&record)?));
                    next.folders.insert(
                        record.root.clone(),
                        json!({"identity":record.identity,"shared":record.shared}),
                    );
                    next.projects.push(record);
                }
                "shared" | "remove" => {
                    if kind == "shared" {
                        exact(h, &["key", "shared"])?;
                    } else {
                        exact(h, &["key"])?;
                    }
                    let key = text(h, "key")?;
                    let idx = next
                        .projects
                        .iter()
                        .position(|p| p.key == key)
                        .ok_or(Error::Invalid)?;
                    let record = &mut next.projects[idx];
                    if kind == "shared" {
                        let shared = h
                            .get("shared")
                            .and_then(Value::as_bool)
                            .ok_or(Error::Invalid)?;
                        // No changed directory can be newly marked shared.
                        pinned = Some((record.clone(), pin(record)?));
                        record.shared = shared;
                        next.folders.insert(
                            record.root.clone(),
                            json!({"identity":record.identity,"shared":shared}),
                        );
                    } else {
                        // Remove an index record only; retain capability
                        // checks against all saved worktrees and VM approvals.
                        if worktree_reference(state, key)? {
                            return Err(project_error("У проекта есть сохранённые worktree"));
                        }
                        if vm_reference(state, key)? {
                            return Err(project_error(
                                "Сначала удалите VM, которой разрешена эта папка",
                            ));
                        }
                        next.folders.shift_remove(&record.root);
                        next.projects.remove(idx);
                    }
                }
                _ => return Err(Error::Invalid),
            }
            let raw = ascii_pretty(&Value::Object(next.folders.clone()))?;
            // Construct a complete bounded receipt before any mutation.
            let reply = snapshot(Some(&raw), Some(&next))?;
            if let Some((r, f)) = pinned.as_ref() {
                recheck(r, f)?;
            }
            // State worker serializes all ordinary owner writes, including
            // mount/worktree mutations; existing exact-byte CAS remains the
            // final publication fence and no fallback occurs after an error.
            state.commit_projects(expected, &raw)?;
            self.index = next;
            self.raw = Some(raw);
            Ok(reply)
        }
    }
    #[cfg(test)]
    #[test]
    fn direct_share_receipt_reobserves_only_its_exact_native_predecessor() {
        use std::os::unix::fs::DirBuilderExt;
        let mut nonce = [0u8; 16];
        getrandom::getrandom(&mut nonce).unwrap();
        let base = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("lyra-share-cache-{}", crate::hex(&nonce)));
        fs::DirBuilder::new().mode(0o700).create(&base).unwrap();
        struct Fixture(PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                fs::remove_dir_all(&self.0).unwrap();
            }
        }
        let _fixture = Fixture(base.clone());
        let state_path = base.join("state");
        let home = base.join("home");
        let source = base.join("source");
        let project_path = base.join("project");
        for path in [&state_path, &home, &source, &project_path] {
            fs::DirBuilder::new().mode(0o700).create(path).unwrap();
        }
        let state = StateRoot::open(&state_path, &source, &home).unwrap();
        let (session, packet) = load(&state, &home).unwrap();
        let mut cache = OwnerCache::default();
        cache.select(session, &packet).unwrap();
        let key = cache
            .change_direct(
                &state,
                &home,
                DirectChange::Add {
                    path: project_path.to_str().unwrap(),
                    protected: &state_path,
                },
            )
            .unwrap()
            .unwrap();
        let old = state.read("projects.json").unwrap().unwrap();
        let prior = crate::hex(&Sha256::digest(&old));
        let unchanged = json!({"ok":true,"unchanged":true});
        let (header, bytes) = cache.observe(&state, None).unwrap();
        assert_eq!(
            header,
            json!({"ok":true,"native":true,"missing":false,"rawLen":old.len()})
        );
        assert_eq!(&bytes[..old.len()], &old);
        assert_eq!(cache.observe(&state, Some(&prior)).unwrap().0, unchanged);
        cache
            .change_direct(
                &state,
                &home,
                DirectChange::Shared {
                    key: &key,
                    shared: true,
                },
            )
            .unwrap();
        cache
            .change_direct(
                &state,
                &home,
                DirectChange::Shared {
                    key: &key,
                    shared: false,
                },
            )
            .unwrap();
        cache
            .change_direct(
                &state,
                &home,
                DirectChange::Shared {
                    key: &key,
                    shared: true,
                },
            )
            .unwrap();
        let current = state.read("projects.json").unwrap().unwrap();
        assert_ne!(old, current);
        assert!(cache.observe(&state, Some(&"9".repeat(64))).is_err());
        let mut edited = current.clone();
        edited.push(b' ');
        state.commit_projects(Some(&current), &edited).unwrap();
        assert!(cache.observe(&state, Some(&prior)).is_err());
        assert_eq!(state.read("projects.json").unwrap().unwrap(), edited);
        state.commit_projects(Some(&edited), &current).unwrap();
        let (header, bytes) = cache.observe(&state, Some(&prior)).unwrap();
        assert_eq!(
            header,
            json!({"ok":true,"native":true,"missing":false,"rawLen":current.len()})
        );
        assert_eq!(&bytes[..current.len()], &current);
        let rows: Value = serde_json::from_slice(&bytes[current.len()..]).unwrap();
        assert_eq!(rows[0]["shared"], true);
        assert!(cache.observe(&state, Some(&prior)).is_err());
        let session = cache.current_mut().unwrap();
        let identity = fs::metadata(&project_path).unwrap();
        let share = json!([{ "key":key,"path":project_path,"device":identity.dev(),"inode":identity.ino(),"mode":"read-only" }]);
        let shares = serde_json::to_vec(&share).unwrap();
        session.check_mount_rows(&state, &shares).unwrap();
        let mut wrong = share.clone();
        wrong[0]["key"] = json!("ffffffffffffffff");
        assert!(session
            .check_mount_rows(&state, &serde_json::to_vec(&wrong).unwrap())
            .is_err());
        session
            .check_worktree_lineage(&state, &home, &json!({"project":key,"source":key}))
            .unwrap();
        assert!(session
            .check_worktree_lineage(
                &state,
                &home,
                &json!({"project":key,"source":"ffffffffffffffff"})
            )
            .is_err());
        // Historical UTF-16 approvals must still block removal, without
        // migrating or rewriting any of the old saved mount bytes.
        let vm_parent = state_path.join("vms");
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&vm_parent)
            .unwrap();
        let vm = vm_parent.join("lyra-qemu-test");
        fs::DirBuilder::new().mode(0o700).create(&vm).unwrap();
        let mut utf16 = vec![0xff, 0xfe];
        for unit in std::str::from_utf8(&shares).unwrap().encode_utf16() {
            utf16.extend(unit.to_le_bytes());
        }
        let file = vm.join("shares.json");
        fs::write(&file, &utf16).unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(matches!(
            session.direct_change(&state, &home, DirectChange::Remove { key: &key }),
            Err(Error::Project(
                "Сначала удалите VM, которой разрешена эта папка"
            ))
        ));
        assert_eq!(fs::read(file).unwrap(), utf16);
        assert_eq!(state.read("projects.json").unwrap().unwrap(), current);
    }
}
