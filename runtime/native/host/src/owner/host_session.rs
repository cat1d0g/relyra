use super::*;
use crate::{
    owner::build_plan::toolchain_probe::command,
    projects::{
        controller::{pin, recheck},
        Project,
    },
    toolchain_registry::{nonce, Grant},
};
use lyra_runtime_core::access::{Admission, Broker, Intent};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    sync::{mpsc, Mutex},
    time::{Duration, Instant},
};
const DENIED: Error = Error::Project("Команда или доступ изменились. Подготовьте новый запрос.");
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Spec {
    program: String,
    args: Vec<String>,
    inputs: Vec<String>,
}
#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Commands {
    Single(Spec),
    Sequence { steps: Vec<Spec> },
}
// A single fixed request can use the separate owner Git service. It never
// turns unknown flags, input paths, sequences or resolved executables into
// privileged Git arguments. Ordinary Host Shell retains its scratch sandbox.
fn git_status_spec(spec: &Commands) -> bool {
    matches!(spec, Commands::Single(s)
        if matches!(s.program.as_str(), "git" | "/usr/bin/git")
        && s.inputs.is_empty()
        && (s.args == ["status"] || s.args == ["status", "--short"]))
}
fn git_status_summary(rows: Vec<(String, String)>, preview: &Value) -> Result<String> {
    let visible = preview["files"].as_array().ok_or(DENIED)?;
    // Native preview intentionally limits its sample to 200 current files.
    // Omit unavailable, filtered, deleted and unsampled paths; don't leak
    // their names or counts. This is not a complete repository-wide status.
    let mut out = String::from("Git status (partial): only changes to visible sampled files. Deleted, filtered, unsampled paths and submodule changes are omitted.\n");
    let mut added = false;
    for (status, path) in rows {
        if status.contains('D') || !visible.iter().any(|v| v == &path) {
            continue;
        }
        if out.len() + status.len() + path.len() + 2 > 3500 {
            out.push_str("[Visible results truncated]\n");
            break;
        }
        out.push_str(&format!("{status} {path}\n"));
        added = true;
    }
    if !added {
        out.push_str("No sampled visible changes; repository cleanliness is not established.\n");
    }
    Ok(out)
}
#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "kebab-case", deny_unknown_fields)]
enum Request {
    HostCommandPrepare {
        spec: Commands,
    },
    HostCommandRun {
        ticket: String,
    },
    HostCommandPrepareVm {
        vm: String,
        generation: u64,
        request_id: String,
    },
    HostCommandRunVm {
        ticket: String,
        approval: VmApproval,
        delivery: Delivery,
    },
    HostCommandAccessVm {
        vm: String,
        generation: u64,
        request_id: String,
    },
    HostCommandGrantVm {
        ticket: String,
        saved: bool,
    },
    HostCommandRulesList {},
    HostCommandRuleRevoke {
        id: String,
    },
    HostCommandCancel {
        ticket: String,
    },
    HostCommandSave {
        receipt: String,
        grant: String,
        file: String,
    },
}
#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum VmApproval {
    Once,
    Always,
    Reuse,
}
#[derive(Clone, Copy, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum Delivery {
    Status,
    Text,
}
#[derive(Clone, PartialEq, Eq)]
struct VmOrigin {
    vm: String,
    generation: u64,
    request_id: String,
    raw: Value,
}
// Only the owner can issue a grant ticket; it binds the exact pending VM
// proposal, native PATH resolution and pinned filesystem identities.
#[derive(Clone, PartialEq, Eq)]
struct MissingTree {
    program: PathBuf,
    directory: PathBuf,
    file: (u64, u64, i64, i64, u32, u64),
    dir: (u64, u64, i64, i64, u32, u64),
}
struct AccessTicket {
    id: String,
    project: String,
    project_identity: [u64; 2],
    origin: VmOrigin,
    tree: MissingTree,
    time: Instant,
}
struct ScopedTree {
    project: String,
    origin: VmOrigin,
    grant: Grant,
    tree: MissingTree,
    time: Instant,
}
fn metadata_stamp(m: &fs::Metadata) -> (u64, u64, i64, i64, u32, u64) {
    (
        m.dev(),
        m.ino(),
        m.ctime(),
        m.ctime_nsec(),
        m.mode(),
        m.len(),
    )
}
struct Rule {
    id: String,
    project: String,
    origin: VmOrigin,
    signature: Value,
    delivery: Delivery,
}
// Remember the exact command and permissions, not the snapshot bytes of a
// previously approved project input. Changed input paths, executable identity,
// arguments, mounted generation or Toolchain roots invalidate the rule.
fn signature(review: &Value) -> Value {
    let mut v = review.clone();
    fn strip(step: &mut Value) {
        if let Some(inputs) = step.get_mut("inputs").and_then(Value::as_array_mut) {
            for input in inputs {
                if let Some(fields) = input.as_object_mut() {
                    fields.remove("sha256");
                    fields.remove("size");
                }
            }
        }
    }
    if let Some(steps) = v.get_mut("steps").and_then(Value::as_array_mut) {
        for step in steps {
            strip(step);
        }
    } else {
        strip(&mut v);
    }
    v
}
fn matches_rule(rule: &Rule, project: &str, origin: &VmOrigin, review: &Value) -> bool {
    rule.project == project
        && rule.origin.vm == origin.vm
        && rule.origin.generation == origin.generation
        && rule.origin.raw == origin.raw
        && rule.signature == signature(review)
}
fn result_message(view: &Value) -> Option<String> {
    // Deliberately bounded owner-authorized excerpt. Not a complete secret
    // filter. No automatic transfer unless owner selected Delivery::Text.
    let mut out = String::new();
    for (label, key) in [("stdout", "stdout"), ("stderr", "stderr")] {
        let text = view[key].as_str()?;
        if text.is_empty() {
            continue;
        }
        let header = format!("{label}:\n");
        if out.len() + header.len() > 4096 {
            break;
        }
        out.push_str(&header);
        for c in text.chars() {
            let c = if matches!(c,' '..='~'|'А'..='я'|'ё'|'Ё'|'\n'|'\t') {
                c
            } else {
                '?'
            };
            if out.len() + c.len_utf8() > 4096 {
                return Some(out);
            }
            out.push(c);
        }
        if out.len() < 4096 {
            out.push('\n');
        }
    }
    (!out.trim().is_empty()).then_some(out)
}
struct Ticket {
    id: String,
    time: Instant,
    project: String,
    spec: Commands,
    view: Value,
    origin: Option<VmOrigin>,
}
struct Output {
    id: String,
    time: Instant,
    project: String,
    identity: [u64; 2],
    bytes: Vec<u8>,
}
#[derive(Default)]
pub(super) struct Session {
    ticket: Option<Ticket>,
    out: Option<Output>,
    stops: Stops,
    rules: Vec<Rule>,
    access_ticket: Option<AccessTicket>,
    scoped_trees: Vec<ScopedTree>,
    paseo: PairingState,
    attempted: BTreeSet<(String, u64, String)>,
}

// Only the running owner thread touches Child, its pipes and the output receipt.
// The HTTP stop path can signal one exact run without taking the runtime lock.
#[derive(Default, Clone)]
pub(crate) struct Stops(Arc<Mutex<Option<Active>>>);
struct Active {
    project: String,
    ticket: String,
    stop: mpsc::SyncSender<mpsc::SyncSender<()>>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StopRequest {
    operation: String,
    name: String,
    project: String,
    ticket: String,
}
impl Stops {
    pub(crate) fn request(&self, data: Value, _permit: OwnerPermit) -> Result<Value> {
        let req: StopRequest = serde_json::from_value(data).map_err(|_| Error::Invalid)?;
        if req.operation != "host-command-stop" || !req.name.is_empty() {
            return Err(Error::Invalid);
        }
        let (ack, done) = mpsc::sync_channel(1);
        {
            let mut slot = self.0.lock().map_err(|_| DENIED)?;
            let active = slot.as_ref().ok_or(DENIED)?;
            if active.project != req.project || active.ticket != req.ticket {
                return Err(DENIED);
            }
            active.stop.try_send(ack).map_err(|_| DENIED)?;
            *slot = None;
        }
        done.recv_timeout(Duration::from_secs(10)).map_err(|_| {
            Error::Project("Остановка не подтверждена. Проверьте результат запуска.")
        })?;
        Ok(json!({"status":"cancelled","retry":false}))
    }
}
struct Plan {
    args: Vec<String>,
    view: Value,
    system: Option<PathBuf>,
    files: Vec<(String, Vec<u8>)>,
    ids: Vec<String>,
    links: Vec<(String, usize)>,
    roots: Vec<Grant>,
    path: String,
}
fn valid(s: &str) -> bool {
    s.len() <= 4096
        && !s
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}
fn hash(data: &[u8]) -> String {
    crate::hex(&Sha256::digest(data))
}
fn read(f: File, limit: u64) -> Result<Vec<u8>> {
    let m = f.metadata()?;
    if !m.is_file() || m.nlink() != 1 || m.len() > limit {
        return Err(DENIED);
    }
    let mut buf = vec![];
    (&f).take(limit + 1).read_to_end(&mut buf)?;
    let n = f.metadata()?;
    if buf.len() as u64 != m.len()
        || (m.ctime(), m.ctime_nsec(), m.len()) != (n.ctime(), n.ctime_nsec(), n.len())
    {
        return Err(DENIED);
    }
    Ok(buf)
}

pub(super) fn system_program(path: &Path) -> Result<fs::Metadata> {
    if !matches!(
        path.parent().and_then(Path::to_str),
        Some("/bin" | "/usr/bin")
    ) || path.canonicalize()?.as_os_str() != path.as_os_str()
    {
        return Err(DENIED);
    }
    let m = fs::symlink_metadata(path)?;
    if !m.is_file() || m.uid() != 0 || m.mode() & 0o6022 != 0 || m.mode() & 0o111 == 0 {
        return Err(DENIED);
    }

    Ok(m)
}

// A directory grant is not passed to the child. Pin it, open one named
// regular file relative to its descriptor and copy only reviewed content.
fn member(g: &Grant, name: &str, execute: bool) -> Result<(PathBuf, File)> {
    if !g.directory
        || !g.directory_members
        || !g.rights.read
        || (execute && !g.rights.execute)
        || name.is_empty()
        || name.len() > 255
        || name.starts_with('.')
        || name.contains(['/', '\\'])
        || !valid(name)
    {
        return Err(Error::Project(
            "Выберите обычный файл прямо в разрешённом каталоге",
        ));
    }
    let dir = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW)
        .open(&g.path)?;
    let parent = dir.metadata()?;
    if g.identity()? != (parent.dev(), parent.ino()) {
        return Err(DENIED);
    }
    let path = g.path.join(name);
    let initial = Grant::inspect(&path)?;
    if !initial.is_file()
        || initial.dev() != parent.dev()
        || (execute && initial.mode() & 0o100 == 0)
    {
        return Err(Error::Project(
            "Проверьте тип файла и право выполнения в ОС",
        ));
    }
    let name = std::ffi::CString::new(name).map_err(|_| DENIED)?;
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(Error::Project(
            "ОС отказала в чтении файла из разрешённого каталога",
        ));
    }
    let file = unsafe { File::from_raw_fd(fd) };
    let held = file.metadata()?;
    let stamp = |m: &fs::Metadata| {
        (
            m.dev(),
            m.ino(),
            m.ctime(),
            m.ctime_nsec(),
            m.mode(),
            m.len(),
        )
    };
    if stamp(&initial) != stamp(&held) || stamp(&held) != stamp(&Grant::inspect(&path)?) {
        return Err(DENIED);
    }
    g.identity()?;
    Ok((path, file))
}
impl LocalOwner {
    pub(crate) fn command_stops(&self) -> Stops {
        self.commands.stops.clone()
    }
    fn git_status_review(&self, p: &Project) -> Result<Value> {
        self.runtime.pool.verify_owner()?;
        self.verify_project_access()?;
        let path = Path::new(&p.root);
        if !p.shared || !lyra_runtime_core::owner_worktree_base_supported(path) {
            return Err(Error::Project(
                "Git status требует подключённый корень обычного репозитория",
            ));
        }
        let held = pin(p)?;
        let metadata = fs::symlink_metadata(path.join(".git"))?;
        let exe = system_program(Path::new("/usr/bin/git"))?;
        recheck(p, &held)?;
        self.verify_project_access()?;
        Ok(
            json!({"project":p.root,"identity":p.identity,"git_metadata":[metadata.dev(),metadata.ino()],
            "program":{"path":"/usr/bin/git","identity":metadata_stamp(&exe)},
            "args":["status","--porcelain=v1","-z","--untracked-files=all","--no-renames","--ignore-submodules=all"],"inputs":[],
            "operation":"Fixed read-only host Git status; only sampled visible paths are returned",
            "sandbox":{"network":false,"project_write":false,"git_write":false,"arbitrary_commands":false,"hooks":false,"external_filters":false,"status_only":true}}),
        )
    }
    fn git_status_run(
        &mut self,
        p: &Project,
        t: Ticket,
        approval: Option<(VmApproval, Delivery)>,
    ) -> Result<Value> {
        // Unlike general commands, this dedicated bounded read-only service
        // cannot be saved as an always-run rule or provide a raw output file.
        if t.view != self.git_status_review(p)? {
            return Err(DENIED);
        }
        if let Some(origin) = &t.origin {
            let Some((VmApproval::Once, _)) = approval else {
                return Err(DENIED);
            };
            let live = self.vm_origin(p, &origin.vm, origin.generation, &origin.request_id)?;
            if live != *origin || self.commands.attempted.len() >= 256 {
                return Err(DENIED);
            }
            self.group_check_start(&origin.vm)?;
            if !self.commands.attempted.insert((
                origin.vm.clone(),
                origin.generation,
                origin.request_id.clone(),
            )) {
                return Err(DENIED);
            }
        }
        self.commands.out = None;
        let result = (|| -> Result<String> {
            let held = pin(p)?;
            let rows = lyra_runtime_core::owner_git_status(Path::new(&p.root), p.identity)
                .map_err(|_| Error::Project("Безопасный Git status недоступен"))?;
            let raw = self.runtime.prepare_command_preview(&p.key)?.scan()?;
            let preview = serde_json::from_slice::<Value>(&raw).map_err(|_| DENIED)?;
            recheck(p, &held)?;
            if t.view != self.git_status_review(p)? {
                return Err(DENIED);
            }
            git_status_summary(rows, &preview)
        })();
        let mut view = match result {
            Ok(text) => {
                json!({"status":"complete","exit":0,"stdout":text,"stderr":"","partial":true})
            }
            Err(_) => {
                json!({"status":"failed","exit":1,"stdout":"","stderr":"Безопасный Git status недоступен","partial":true})
            }
        };
        if let (Some(origin), Some((_, delivery))) = (t.origin, approval) {
            let outcome = if view["status"] == "complete" {
                "succeeded"
            } else {
                "failed"
            };
            let text = (delivery == Delivery::Text)
                .then(|| result_message(&view))
                .flatten();
            let delivered = self
                .runtime
                .pool
                .vm_proposal_report(
                    &origin.vm,
                    origin.generation,
                    &p.key,
                    &origin.request_id,
                    outcome,
                    text.as_deref(),
                )
                .is_ok();
            view["vm_delivery"] = json!(if delivered { "ready" } else { "unconfirmed" });
        }
        Ok(view)
    }
    // Freeze every external input before the first spawn. An edit or revoked
    // grant affecting even the last step invalidates the entire review.
    fn command_plans(
        &mut self,
        spec: &Commands,
        p: &Project,
        origin: Option<&VmOrigin>,
    ) -> Result<(Value, Vec<Plan>)> {
        let steps = match spec {
            Commands::Single(s) => std::slice::from_ref(s),
            Commands::Sequence { steps } if (2..=6).contains(&steps.len()) => steps.as_slice(),
            _ => return Err(Error::Project("В плане должно быть от 2 до 6 шагов")),
        };
        let sequence = steps.len() > 1;
        let mut previous = false;
        for s in steps {
            if s.inputs.len() > 12 || s.args.len() > 64 {
                return Err(Error::Invalid);
            }
            for key in &s.inputs {
                if sequence && key.starts_with("stdout:") && std::mem::replace(&mut previous, true)
                {
                    return Err(Error::Project(
                        "Квитанцию предыдущего запуска можно использовать только один раз",
                    ));
                }
            }
        }
        let preview = if steps.iter().flat_map(|s| &s.inputs).any(|n| {
            !(n.starts_with("grant:")
                || n.starts_with("stdout:")
                || sequence && n.starts_with("step:"))
        }) {
            self.verify_project_access()?;
            let raw = self.runtime.prepare_command_preview(&p.key)?.scan()?;
            serde_json::from_slice::<Value>(&raw).map_err(|_| DENIED)?
        } else {
            Value::Null
        };
        let mut plans = Vec::new();
        let mut once = std::collections::HashSet::new();
        let mut size = 0usize;
        for (index, s) in steps.iter().enumerate() {
            let plan = self.command_plan(s, p, &preview, sequence.then_some(index), origin)?;
            size += plan.files.iter().map(|(_, data)| data.len()).sum::<usize>();
            if size > 64 << 20 {
                return Err(Error::Project("Входы и программы плана превышают 64 МиБ"));
            }
            if sequence {
                for id in &plan.ids {
                    let grant = self.access.get(&self.runtime.root, p, id)?;
                    if !grant.saved && !once.insert(id.clone()) {
                        return Err(Error::Project(
                            "Разовое разрешение действует для одного шага. Выберите отдельное разрешение или сохранённый доступ",
                        ));
                    }
                }
            }
            plans.push(plan);
        }
        let view = if sequence {
            let steps: Vec<_> = plans.iter().map(|s| &s.view).collect();
            json!({"steps":steps,"limits":{"seconds_per_step":command::SECONDS,"bytes_per_step":command::LIMIT}})
        } else {
            plans[0].view.clone()
        };
        Ok((view, plans))
    }
    fn scoped_tree_current(p: &Project, scoped: &ScopedTree) -> bool {
        if scoped.grant.check(p).is_err() {
            return false;
        }
        let Ok(resolved) = Self::vm_spec(&scoped.origin) else {
            return false;
        };
        let steps = match &resolved {
            Commands::Single(s) => std::slice::from_ref(s),
            Commands::Sequence { steps } => steps.as_slice(),
        };
        steps
            .iter()
            .any(|s| Path::new(&s.program) == scoped.tree.program)
            && Grant::inspect(&scoped.tree.program)
                .is_ok_and(|m| metadata_stamp(&m) == scoped.tree.file)
            && Grant::inspect(&scoped.tree.directory)
                .is_ok_and(|m| metadata_stamp(&m) == scoped.tree.dir)
    }
    fn approved_roots(&self, p: &Project, origin: Option<&VmOrigin>) -> Result<Vec<Grant>> {
        for scoped in self.commands.scoped_trees.iter().filter(|x| {
            x.project == p.key
                && origin == Some(&x.origin)
                && x.time.elapsed() < Duration::from_secs(600)
        }) {
            if !Self::scoped_tree_current(p, scoped) {
                return Err(DENIED);
            }
        }
        let mut roots = Vec::new();
        for g in self
            .access
            .list(&self.runtime.root, p)?
            .into_iter()
            .filter(|g| g.directory_tree)
            .chain(
                self.commands
                    .scoped_trees
                    .iter()
                    .filter(|x| {
                        x.project == p.key
                            && origin == Some(&x.origin)
                            && x.time.elapsed() < Duration::from_secs(600)
                    })
                    .map(|x| x.grant.clone()),
            )
        {
            if !g.directory || !g.rights.read || g.rights.write || roots.len() >= 16 {
                return Err(DENIED);
            }
            self.access_path(&g.path)?;
            g.check(p)?;
            roots.push(g);
        }
        roots.sort_by(|a, b| a.path.cmp(&b.path).then(a.id.cmp(&b.id)));
        Ok(roots)
    }
    fn command_plan(
        &mut self,
        s: &Spec,
        p: &Project,
        preview: &Value,
        index: Option<usize>,
        origin: Option<&VmOrigin>,
    ) -> Result<Plan> {
        if s.args.len() > 64
            || s.inputs.len() > 12
            || !s.args.iter().all(|a| valid(a))
            || !valid(&s.program)
        {
            return Err(Error::Invalid);
        }
        let project = pin(p)?;
        let roots = self.approved_roots(p, origin)?;
        let path = command::approved_path(&roots)?;
        let mut files = vec![];
        let mut args = s.args.clone();
        let mut ids = vec![];
        let mut visible = vec![];
        let mut system = None;
        let mut executable = Value::Null;
        if !s.program.starts_with("grant:") {
            let path = Path::new(&s.program);
            let m = match system_program(path) {
                Ok(m) => m,
                Err(_)
                    if roots
                        .iter()
                        .any(|g| g.rights.execute && path.starts_with(&g.path)) =>
                {
                    self.access_path(path)?;
                    let m = Grant::inspect(path)?;
                    if !m.is_file() || m.mode() & 0o100 == 0 {
                        return Err(DENIED);
                    }
                    m
                }
                Err(e) => return Err(e),
            };
            system = Some(path.to_owned());
            executable = json!({"path":path,"identity":[m.dev(),m.ino(),m.ctime(),m.ctime_nsec()]});
        }
        let mut links = vec![];
        for (i, key) in std::iter::once(&s.program).chain(&s.inputs).enumerate() {
            if i == 0 && system.is_some() {
                continue;
            }
            if !valid(key) {
                return Err(DENIED);
            }
            let label = if i == 0 {
                "tool".into()
            } else {
                format!("input{}", i - 1)
            };
            if let (Some(index), Some(raw)) = (index, key.strip_prefix("step:")) {
                let step = raw.parse::<usize>().map_err(|_| Error::Invalid)?;
                if i == 0 || step == 0 || step > index || step.to_string() != raw {
                    return Err(Error::Project(
                        "Укажите номер предыдущего шага, начиная с 1",
                    ));
                }
                visible.push(json!({"source":"step stdout","step":step,"alias":label}));
                links.push((label, step - 1));
                continue;
            }
            if let Some(id) = key.strip_prefix("stdout:") {
                let out = self.commands.out.as_ref().ok_or(DENIED)?;
                if i == 0
                    || out.id != id
                    || out.project != p.key
                    || out.identity != p.identity
                    || out.time.elapsed() >= Duration::from_secs(120)
                {
                    return Err(DENIED);
                }
                visible.push(json!({"source":"previous stdout","alias":label,"sha256":hash(&out.bytes),"size":out.bytes.len()}));
                files.push((label, out.bytes.clone()));
                continue;
            }
            let mut member_stamp = None;
            let (path, bytes) = if let Some(id) = key.strip_prefix("grant:") {
                let (id, child) = id
                    .split_once('/')
                    .map_or((id, None), |(id, name)| (id, Some(name)));
                let g = self.access.get(&self.runtime.root, p, id)?;
                self.access_path(&g.path)?;
                if g.directory != child.is_some()
                    || (!g.directory && ids.contains(&g.id))
                    || !g.rights.read
                    || (i == 0 && !g.rights.execute)
                {
                    return Err(Error::Project(
                        "Укажите файл с чтением, для программы нужно и выполнение. Для каталога добавьте /имя-файла",
                    ));
                }
                let (source, file) = if let Some(name) = child {
                    let (path, file) = member(&g, name, i == 0)?;
                    self.access_path(&path)?;
                    let m = file.metadata()?;
                    member_stamp = Some(json!([m.dev(), m.ino(), m.ctime(), m.ctime_nsec()]));
                    (path, file)
                } else {
                    let file = match g.admit(Intent::Read)? {
                        Admission::Opened(f) => f,
                        Admission::DeniedByOs(_) => {
                            return Err(Error::Project("ОС отказала в чтении выбранного файла"));
                        }
                        _ => return Err(DENIED),
                    };
                    (g.path.clone(), file)
                };
                // macOS assigns provenance even to newly compiled local programs.
                // Reject quarantine, unknown attributes and noexec volumes.
                #[cfg(target_os = "macos")]
                if i == 0 {
                    let mut attrs = [0u8; 256];
                    let mut volume = std::mem::MaybeUninit::<libc::statfs>::uninit();
                    let fd = file.as_raw_fd();
                    let n =
                        unsafe { libc::flistxattr(fd, attrs.as_mut_ptr().cast(), attrs.len(), 0) };
                    if n < 0
                        || (n > 0 && &attrs[..n as usize] != b"com.apple.provenance\0")
                        || unsafe {
                            libc::fstatfs(fd, volume.as_mut_ptr()) != 0
                                || volume.assume_init().f_flags & libc::MNT_NOEXEC as u32 != 0
                        }
                    {
                        return Err(Error::Project(
                            "Программа с ограничениями ОС или непроверенными атрибутами недоступна",
                        ));
                    }
                }
                let bytes = read(file, if i == 0 { 32 << 20 } else { 1 << 20 })?;
                if i == 0
                    && (!bytes.starts_with(&[0xcf, 0xfa, 0xed, 0xfe])
                        || bytes.get(12..16) != Some(&[2, 0, 0, 0]))
                {
                    return Err(DENIED);
                }
                g.identity()?;
                if !ids.contains(&g.id) {
                    ids.push(g.id);
                }
                (source, bytes)
            } else {
                if !preview["files"]
                    .as_array()
                    .is_some_and(|v| v.iter().any(|x| x == key))
                {
                    return Err(Error::Project(
                        "Файл вне отфильтрованного предпросмотра проекта",
                    ));
                }
                let path = Path::new(&p.root).join(key);
                if path.canonicalize()?.as_os_str() != path.as_os_str() {
                    return Err(DENIED);
                }
                let file = OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_CLOEXEC)
                    .open(&path)?;
                let held = file.metadata()?;
                let bytes = read(file, 1 << 20)?;
                let named = fs::symlink_metadata(&path)?;
                if (held.dev(), held.ino()) != (named.dev(), named.ino())
                    || path.canonicalize()?.as_os_str() != path.as_os_str()
                {
                    return Err(DENIED);
                }
                (path, bytes)
            };
            let mut row =
                json!({"path":path,"alias":label,"sha256":hash(&bytes),"size":bytes.len()});
            if let Some(id) = member_stamp {
                row["identity"] = id;
            }
            if i == 0 {
                executable = row
            } else {
                // Rewrite whole, explicitly selected absolute path arguments only.
                // No tokenization or substitutions in command text or flags.
                for arg in &mut args {
                    if arg.as_str() == path.to_str().ok_or(DENIED)? {
                        arg.clone_from(&label);
                    }
                }
                visible.push(row)
            }
            files.push((label, bytes));
        }
        recheck(p, &project)?;
        self.verify_project_access()?;
        ids.retain(|id| !roots.iter().any(|g| &g.id == id));
        let root_view=roots.iter().map(|g|Ok(json!({"grant":g.id,"path":g.path,"read":true,"execute":g.rights.execute,"write":false,"identity":g.identity()?,"saved":g.saved}))).collect::<Result<Vec<_>>>()?;
        let mut view = json!({"project":p.root,"identity":p.identity,"program":executable,"args":args,"inputs":visible,"sandbox":{"child_processes":"inherit","network":false,"project_write":false,"scratch_write":true,"cleanup":"owned-process-group-best-effort"}});
        if !roots.is_empty() {
            view["sandbox"]["toolchain_roots"] = json!(root_view);
            view["sandbox"]["path"] = json!(path);
        }
        Ok(Plan {
            view,
            args,
            system,
            files,
            ids,
            links,
            roots,
            path,
        })
    }
    fn vm_origin(
        &mut self,
        p: &Project,
        vm: &str,
        generation: u64,
        request_id: &str,
    ) -> Result<VmOrigin> {
        if !crate::vm_registry::valid_vm_name(vm)
            || !crate::projects::hex_lower(request_id, 32, 32)
            || self
                .commands
                .attempted
                .contains(&(vm.to_owned(), generation, request_id.to_owned()))
        {
            return Err(DENIED);
        }
        let view = self.runtime.pool.vm_proposal_view(vm, generation)?;
        if view["project"] != p.key || view["generation"] != generation || view["vm"] != vm {
            return Err(DENIED);
        }
        let row = view["requests"]
            .as_array()
            .and_then(|rows| {
                rows.iter()
                    .find(|r| r["request_id"] == request_id && r["status"] == "draft-not-executed")
            })
            .ok_or(DENIED)?;
        Ok(VmOrigin {
            vm: vm.to_owned(),
            generation,
            request_id: request_id.to_owned(),
            raw: row["spec"].clone(),
        })
    }
    fn vm_spec(origin: &VmOrigin) -> Result<Commands> {
        let mut spec: Commands = serde_json::from_value(origin.raw.clone()).map_err(|_| DENIED)?;
        let steps = match &mut spec {
            Commands::Single(s) => std::slice::from_mut(s),
            Commands::Sequence { steps } => steps.as_mut_slice(),
        };
        for step in steps {
            if !step.program.starts_with('/') {
                step.program = super::path_candidate(
                    &step.program,
                    &std::env::var_os("PATH").unwrap_or_default(),
                )?
                .to_str()
                .ok_or(DENIED)?
                .to_owned();
            }
        }
        Ok(spec)
    }
    fn missing_vm_tree(&self, p: &Project, origin: &VmOrigin) -> Result<Option<MissingTree>> {
        let raw: Commands = serde_json::from_value(origin.raw.clone()).map_err(|_| DENIED)?;
        if git_status_spec(&raw) {
            return Ok(None);
        }
        let spec = Self::vm_spec(origin)?;
        let roots = self.approved_roots(p, Some(origin))?;
        let steps = match &spec {
            Commands::Single(s) => std::slice::from_ref(s),
            Commands::Sequence { steps } => steps.as_slice(),
        };
        for step in steps {
            let program = PathBuf::from(&step.program);
            if system_program(&program).is_ok() {
                continue;
            }
            if roots
                .iter()
                .any(|g| g.rights.execute && program.starts_with(&g.path))
            {
                // Already allowed, but do not treat a broken executable as a request for wider rights.
                self.access_path(&program)?;
                let m = Grant::inspect(&program)?;
                if !m.is_file() || m.mode() & 0o100 == 0 {
                    return Err(DENIED);
                }
                continue;
            }
            self.access_path(&program)?;
            let m = Grant::inspect(&program)?;
            if !m.is_file() || m.mode() & 0o100 == 0 {
                return Err(DENIED);
            }
            let directory = program.parent().ok_or(DENIED)?.to_owned();
            // The immediate canonical parent is the narrowest suggested recursive scope.
            // Never suggest top-level system/home roots, or broaden to an ancestor.
            if directory.components().count() < 4 {
                return Err(Error::Project(
                    "Выберите отдельный каталог инструмента вручную: родительский каталог слишком широкий",
                ));
            }
            self.access_path(&directory)?;
            let dm = Grant::inspect(&directory)?;
            if !dm.is_dir() || dm.mode() & 0o100 == 0 {
                return Err(DENIED);
            }
            return Ok(Some(MissingTree {
                program,
                directory,
                file: metadata_stamp(&m),
                dir: metadata_stamp(&dm),
            }));
        }
        Ok(None)
    }
    fn may_remember(plans: &[Plan]) -> bool {
        plans
            .iter()
            .all(|p| p.ids.is_empty() && p.roots.iter().all(|g| g.saved))
    }
    pub(super) fn command_operation(&mut self, data: Value, _permit: OwnerPermit) -> Result<Value> {
        self.command_operation_checked(data)
    }
    fn command_operation_checked(&mut self, mut data: Value) -> Result<Value> {
        if !cfg!(target_os = "macos")
            || std::env::var_os("LYRA_RUST_HOST_SHELL").is_none_or(|v| v != "1")
        {
            return Err(UNSUPPORTED);
        }
        let fields = data.as_object_mut().ok_or(Error::Invalid)?;
        if fields.remove("name") != Some(json!("")) {
            return Err(Error::Invalid);
        }
        let p = self.access_project(
            fields
                .remove("project")
                .as_ref()
                .and_then(Value::as_str)
                .ok_or(Error::Invalid)?,
        )?;
        if self
            .commands
            .out
            .as_ref()
            .is_some_and(|r| r.time.elapsed() >= Duration::from_secs(120))
        {
            self.commands.out = None;
        }
        let cancel = data["operation"] == "host-command-cancel";
        let req: Request = serde_json::from_value(data).map_err(|_| Error::Invalid)?;
        match req {
            Request::HostCommandPrepare { spec } => {
                // A second tab must not silently replace an admitted owner review.
                if self
                    .commands
                    .ticket
                    .as_ref()
                    .is_some_and(|t| t.time.elapsed() < Duration::from_secs(120))
                {
                    return Err(Error::Project(
                        "Другой план Host Shell ещё ожидает подтверждения. Завершите или отмените его; срок действия 120 секунд.",
                    ));
                }
                self.commands.ticket = None;
                let view = if git_status_spec(&spec) {
                    self.git_status_review(&p)?
                } else {
                    self.command_plans(&spec, &p, None)?.0
                };
                let id = nonce()?;
                let response = json!({"status":"awaiting_owner","ticket":id,"review":view});
                self.commands.ticket = Some(Ticket {
                    id,
                    time: Instant::now(),
                    project: p.key,
                    spec,
                    view,
                    origin: None,
                });
                Ok(response)
            }
            Request::HostCommandAccessVm {
                vm,
                generation,
                request_id,
            } => {
                self.commands.access_ticket = None;
                if self
                    .commands
                    .ticket
                    .as_ref()
                    .is_some_and(|t| t.time.elapsed() < Duration::from_secs(120))
                {
                    return Err(DENIED);
                }
                let origin = self.vm_origin(&p, &vm, generation, &request_id)?;
                // A fresh explicit request may discard an expired/changed one-time
                // scope, but may never silently replace it with a new permission.
                self.commands.scoped_trees.retain(|x| {
                    x.time.elapsed() < Duration::from_secs(600)
                        && (x.project != p.key
                            || x.origin != origin
                            || Self::scoped_tree_current(&p, x))
                });

                let Some(tree) = self.missing_vm_tree(&p, &origin)? else {
                    return Ok(json!({"status":"no_missing_toolchain"}));
                };
                let id = nonce()?;
                let view = json!({"status":"access_needed","ticket":id,"program":tree.program,"directory":tree.directory,
                    "rights":{"read":true,"write":false,"execute":true},"directory_tree":true,
                    "vm":vm,"generation":generation,"request_id":request_id});
                self.commands.access_ticket = Some(AccessTicket {
                    id,
                    project: p.key.clone(),
                    project_identity: p.identity,
                    origin,
                    tree,
                    time: Instant::now(),
                });
                Ok(view)
            }
            Request::HostCommandGrantVm { ticket, saved } => {
                if self
                    .commands
                    .ticket
                    .as_ref()
                    .is_some_and(|t| t.time.elapsed() < Duration::from_secs(120))
                {
                    return Err(DENIED);
                }
                let a = self.commands.access_ticket.take().ok_or(DENIED)?;
                if a.id != ticket
                    || a.project != p.key
                    || a.project_identity != p.identity
                    || a.time.elapsed() > Duration::from_secs(600)
                {
                    return Err(DENIED);
                }
                let origin =
                    self.vm_origin(&p, &a.origin.vm, a.origin.generation, &a.origin.request_id)?;
                if origin != a.origin
                    || self.missing_vm_tree(&p, &origin)?.as_ref() != Some(&a.tree)
                {
                    return Err(DENIED);
                }
                // Recheck identity after constructing the grant; no running command.
                if saved {
                    let draft = self.access.request(
                        &p,
                        a.tree.directory.clone(),
                        crate::toolchain_registry::Rights {
                            read: true,
                            write: false,
                            execute: true,
                        },
                        true,
                        false,
                        true,
                    )?;
                    let id = draft["request"]["id"].as_str().ok_or(DENIED)?.to_owned();
                    let grant = self.access.pending(&p, &id)?;
                    grant.check(&p)?;
                    if self.missing_vm_tree(&p, &origin)?.as_ref() != Some(&a.tree) {
                        return Err(DENIED);
                    }
                    self.access.approve(&self.runtime.root, &p, &id)?;
                    Ok(
                        json!({"status":"access_granted","saved":true,"directory":a.tree.directory,"grant":id}),
                    )
                } else {
                    self.commands
                        .scoped_trees
                        .retain(|x| x.time.elapsed() < Duration::from_secs(600));
                    if self.commands.scoped_trees.len() >= 16 {
                        return Err(DENIED);
                    }
                    let grant = crate::toolchain_registry::Registry::scoped_tree(
                        &p,
                        a.tree.directory.clone(),
                    )?;
                    grant.check(&p)?;
                    if self.missing_vm_tree(&p, &origin)?.as_ref() != Some(&a.tree) {
                        return Err(DENIED);
                    }
                    let id = grant.id.clone();
                    self.commands.scoped_trees.push(ScopedTree {
                        project: p.key.clone(),
                        origin,
                        grant,
                        tree: a.tree.clone(),
                        time: Instant::now(),
                    });
                    Ok(
                        json!({"status":"access_granted","saved":false,"directory":a.tree.directory,"grant":id}),
                    )
                }
            }
            Request::HostCommandRulesList {} => Ok(
                json!({"rules":self.commands.rules.iter().filter(|r|r.project==p.key).map(|r|json!({
                    "id":r.id,"vm":r.origin.vm,"generation":r.origin.generation,"spec":r.origin.raw,"delivery":r.delivery
                })).collect::<Vec<_>>()}),
            ),
            Request::HostCommandRuleRevoke { id } => {
                let before = self.commands.rules.len();
                self.commands
                    .rules
                    .retain(|r| r.project != p.key || r.id != id);
                if before == self.commands.rules.len() {
                    return Err(DENIED);
                }
                Ok(json!({"status":"revoked"}))
            }
            Request::HostCommandPrepareVm {
                vm,
                generation,
                request_id,
            } => {
                if self
                    .commands
                    .ticket
                    .as_ref()
                    .is_some_and(|t| t.time.elapsed() < Duration::from_secs(120))
                {
                    return Err(DENIED);
                }
                self.commands.ticket = None;
                let origin = self.vm_origin(&p, &vm, generation, &request_id)?;
                let raw: Commands =
                    serde_json::from_value(origin.raw.clone()).map_err(|_| DENIED)?;
                let (spec, view, eligible) = if git_status_spec(&raw) {
                    self.group_check_start(&vm)?;
                    (raw, self.git_status_review(&p)?, false)
                } else {
                    let spec = Self::vm_spec(&origin)?;
                    let (view, plans) = self.command_plans(&spec, &p, Some(&origin))?;
                    (spec, view, Self::may_remember(&plans))
                };
                let rule = self
                    .commands
                    .rules
                    .iter()
                    .find(|r| eligible && matches_rule(r, &p.key, &origin, &view))
                    .map(|r| json!({"id":r.id,"delivery":r.delivery}));
                let id = nonce()?;
                let response = json!({"status":"awaiting_owner","ticket":id,"review":view,"rememberable":eligible,"rule":rule});
                self.commands.ticket = Some(Ticket {
                    id,
                    time: Instant::now(),
                    project: p.key,
                    spec,
                    view,
                    origin: Some(origin),
                });
                Ok(response)
            }
            Request::HostCommandRun { ref ticket }
            | Request::HostCommandCancel { ref ticket }
            | Request::HostCommandRunVm { ref ticket, .. } => {
                let t = self.commands.ticket.as_ref().ok_or(DENIED)?;
                if t.id != *ticket || t.project != p.key {
                    return Err(DENIED);
                }
                let t = self.commands.ticket.take().ok_or(DENIED)?;
                if cancel {
                    return Ok(json!({"status":"cancelled"}));
                }
                if t.time.elapsed() >= Duration::from_secs(120) {
                    return Err(DENIED);
                }
                let vm_approval = match req {
                    Request::HostCommandRunVm {
                        approval, delivery, ..
                    } => Some((approval, delivery)),
                    _ => None,
                };
                if t.origin.is_some() != vm_approval.is_some() {
                    return Err(DENIED);
                }
                if let Some(origin) = &t.origin {
                    let live =
                        self.vm_origin(&p, &origin.vm, origin.generation, &origin.request_id)?;
                    if live.raw != origin.raw {
                        return Err(DENIED);
                    }
                }
                if git_status_spec(&t.spec) && t.view["sandbox"]["status_only"] == true {
                    return self.git_status_run(&p, t, vm_approval);
                }
                // Mark this exact admitted run active before rechecking inputs.
                // The independent stop endpoint may now cancel during staging.
                let (stop, requests) = mpsc::sync_channel(1);
                let stops = self.commands.stops.0.clone();
                *stops.lock().map_err(|_| DENIED)? = Some(Active {
                    project: p.key.clone(),
                    ticket: t.id,
                    stop,
                });
                let result = (|| {
                    let (review, plans) = self.command_plans(&t.spec, &p, t.origin.as_ref())?;
                    if review != t.view {
                        return Err(DENIED);
                    }
                    if let (Some(origin), Some((approval, delivery))) = (&t.origin, vm_approval) {
                        let live =
                            self.vm_origin(&p, &origin.vm, origin.generation, &origin.request_id)?;
                        if live.raw != origin.raw || self.commands.attempted.len() >= 256 {
                            return Err(DENIED);
                        }
                        match approval {
                            VmApproval::Once => {}
                            VmApproval::Always => {
                                if !Self::may_remember(&plans) || self.commands.rules.len() >= 32 {
                                    return Err(DENIED);
                                }
                                self.commands
                                    .rules
                                    .retain(|r| !matches_rule(r, &p.key, origin, &review));
                                self.commands.rules.push(Rule {
                                    id: nonce()?,
                                    project: p.key.clone(),
                                    origin: origin.clone(),
                                    signature: signature(&review),
                                    delivery,
                                });
                            }
                            VmApproval::Reuse => {
                                if !Self::may_remember(&plans)
                                    || !self.commands.rules.iter().any(|r| {
                                        r.delivery == delivery
                                            && matches_rule(r, &p.key, origin, &review)
                                    })
                                {
                                    return Err(DENIED);
                                }
                            }
                        }
                        if !self.commands.attempted.insert((
                            origin.vm.clone(),
                            origin.generation,
                            origin.request_id.clone(),
                        )) {
                            return Err(DENIED);
                        }
                    }
                    self.runtime.pool.verify_owner()?;
                    self.commands.out = None;
                    let count = plans.len();
                    if let Some(first) = plans.first() {
                        for g in &first.roots {
                            if let Some(scoped) = self
                                .commands
                                .scoped_trees
                                .iter()
                                .find(|x| x.grant.id == g.id)
                            {
                                if scoped.project != p.key
                                    || t.origin.as_ref() != Some(&scoped.origin)
                                    || scoped.time.elapsed() >= Duration::from_secs(600)
                                {
                                    return Err(DENIED);
                                }
                                scoped.grant.check(&p)?;
                            } else {
                                self.access.get(&self.runtime.root, &p, &g.id)?;
                            }
                            self.access_path(&g.path)?;
                        }
                        for g in &first.roots {
                            self.access.consume(&g.id);
                            self.commands.scoped_trees.retain(|x| x.grant.id != g.id);
                        }
                    }
                    let mut history = Vec::new();
                    let mut outputs: Vec<Vec<u8>> = Vec::new();
                    for (index, mut plan) in plans.into_iter().enumerate() {
                        self.runtime.pool.verify_owner()?;
                        self.verify_project_access()?;
                        pin(&p)?;
                        for g in &plan.roots {
                            g.check(&p)?;
                            self.access_path(&g.path)?;
                        }
                        for id in &plan.ids {
                            self.access.get(&self.runtime.root, &p, id)?;
                        }
                        for (label, source) in plan.links {
                            plan.files
                                .push((label, outputs.get(source).ok_or(DENIED)?.clone()));
                        }
                        for id in plan.ids {
                            self.access.consume(&id)
                        }
                        let last = index + 1 == count;
                        let (mut view, out) = command::run(
                            plan.system.as_deref(),
                            &plan.args,
                            &plan.files,
                            &requests,
                            !last,
                            &plan.roots,
                            &plan.path,
                        )?;
                        if count > 1 {
                            history.push(
                                json!({"step":index+1,"status":view["status"],"exit":view["exit"]}),
                            );
                        }
                        if last || view["status"] != "complete" {
                            if count > 1 {
                                view["steps"] = Value::Array(history);
                                view["total_steps"] = json!(count);
                            }
                            return Ok((view, out.filter(|b| !b.is_empty())));
                        }
                        // A successful empty stdout is a valid zero-byte input.
                        outputs.push(out.ok_or(DENIED)?);
                    }
                    Err(DENIED)
                })();
                *stops.lock().map_err(|_| DENIED)? = None;
                let (mut view, out) = result?;
                if let Some(bytes) = out {
                    let id = nonce()?;
                    view["receipt"] = json!(id);
                    view["sha256"] = json!(hash(&bytes));
                    self.commands.out = Some(Output {
                        id,
                        time: Instant::now(),
                        project: p.key.clone(),
                        identity: p.identity,
                        bytes,
                    });
                }
                if let (Some(origin), Some((_, delivery))) = (t.origin, vm_approval) {
                    let outcome = match view["status"].as_str() {
                        Some("complete") => "succeeded",
                        Some("cancelled") => "cancelled",
                        _ => "failed",
                    };
                    let text = (delivery == Delivery::Text)
                        .then(|| result_message(&view))
                        .flatten();
                    let delivered = self
                        .runtime
                        .pool
                        .vm_proposal_report(
                            &origin.vm,
                            origin.generation,
                            &p.key,
                            &origin.request_id,
                            outcome,
                            text.as_deref(),
                        )
                        .is_ok();
                    view["vm_delivery"] = json!(if delivered { "ready" } else { "unconfirmed" });
                }
                Ok(view)
            }
            Request::HostCommandSave {
                receipt,
                grant,
                file,
            } => {
                let out = self.commands.out.as_ref().ok_or(DENIED)?;
                if out.id != receipt
                    || out.project != p.key
                    || out.identity != p.identity
                    || out.time.elapsed() > Duration::from_secs(120)
                    || file.len() > 110
                    || !file.starts_with("report-")
                    || !file.ends_with(".txt")
                    || !file
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                {
                    return Err(DENIED);
                }
                pin(&p)?;
                let g = self.access.get(&self.runtime.root, &p, &grant)?;
                self.access_path(&g.path)?;
                if !g.directory || !g.rights.write {
                    return Err(Error::Project("Нужен каталог с разрешением на запись"));
                }
                let dir = OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW)
                    .open(&g.path)?;
                let m = dir.metadata()?;
                if g.identity()? != (m.dev(), m.ino()) {
                    return Err(DENIED);
                }
                let name = std::ffi::CString::new(file).map_err(|_| DENIED)?;
                let out = self.commands.out.take().ok_or(DENIED)?;
                self.access.consume(&grant);
                let fd = unsafe {
                    libc::openat(
                        dir.as_raw_fd(),
                        name.as_ptr(),
                        libc::O_CREAT
                            | libc::O_EXCL
                            | libc::O_NOFOLLOW
                            | libc::O_WRONLY
                            | libc::O_CLOEXEC,
                        0o600,
                    )
                };
                if fd < 0 {
                    return Err(Error::Project(
                        "Не удалось создать отчёт. Замена файлов запрещена.",
                    ));
                }
                let mut file = unsafe { File::from_raw_fd(fd) };
                file.write_all(&out.bytes)
                    .and_then(|_| file.sync_all())
                    .and_then(|_| dir.sync_all())
                    .map_err(|_| {
                        Error::Project("Проверьте файл вручную. Запись могла выполниться частично.")
                    })?;
                Ok(json!({"status":"saved","sha256":hash(&out.bytes)}))
            }
        }
    }
}

#[cfg(test)]
mod vm_approval_tests {
    use super::*;
    #[test]
    fn rule_matches_exact_vm_command_and_rights_but_not_project_input_content() {
        let origin = VmOrigin {
            vm: "lyra-qemu-test".into(),
            generation: 1,
            request_id: "a".repeat(32),
            raw: json!({"program":"cat","args":["input0"],"inputs":["a.txt"]}),
        };
        let review = json!({"project":"/fixture","identity":[1,2],"program":{"path":"/bin/cat","identity":[2,3]},"args":["input0"],"inputs":[{"path":"/fixture/a.txt","sha256":"old","size":1}],"sandbox":{"toolchain_roots":[{"grant":"a","path":"/tools","read":true,"saved":true}]}});
        let rule = Rule {
            id: "r".into(),
            project: "p".into(),
            origin: origin.clone(),
            signature: signature(&review),
            delivery: Delivery::Status,
        };
        let mut changed = review.clone();
        changed["inputs"][0]["sha256"] = json!("new");
        changed["inputs"][0]["size"] = json!(7);
        assert!(matches_rule(&rule, "p", &origin, &changed));
        changed["inputs"][0]["path"] = json!("/fixture/other.txt");
        assert!(!matches_rule(&rule, "p", &origin, &changed));
        let mut changed = review.clone();
        changed["sandbox"]["toolchain_roots"][0]["grant"] = json!("b");
        assert!(!matches_rule(&rule, "p", &origin, &changed));
        let mut next = origin.clone();
        next.request_id = "b".repeat(32);
        assert!(matches_rule(&rule, "p", &next, &review));
        next.generation += 1;
        assert!(!matches_rule(&rule, "p", &next, &review));
        assert!(!matches_rule(&rule, "another", &origin, &review));
        let mut next = origin;
        next.raw["args"] = json!(["other"]);
        assert!(!matches_rule(&rule, "p", &next, &review));
    }
    #[test]
    fn fixed_git_status_never_admits_flags_inputs_or_sequences() {
        for (program, args, inputs, wanted) in [
            ("git", vec!["status"], vec![], true),
            ("/usr/bin/git", vec!["status", "--short"], vec![], true),
            ("git", vec!["status", "--ignored"], vec![], false),
            ("git", vec!["-C", "/outside", "status"], vec![], false),
            ("git", vec!["status"], vec!["file"], false),
            ("/opt/homebrew/bin/git", vec!["status"], vec![], false),
        ] {
            let spec: Commands =
                serde_json::from_value(json!({"program":program,"args":args,"inputs":inputs}))
                    .unwrap();
            assert_eq!(git_status_spec(&spec), wanted);
        }
        let seq:Commands=serde_json::from_value(json!({"steps":[{"program":"git","args":["status"],"inputs":[]},{"program":"git","args":["status"],"inputs":[]}]})).unwrap();
        assert!(!git_status_spec(&seq));
    }
    #[test]
    fn git_status_only_returns_visible_sampled_current_names() {
        let rows = vec![
            (" M".into(), "visible.txt".into()),
            (" M".into(), ".env".into()),
            (" D".into(), "deleted.txt".into()),
            ("??".into(), "unsampled.txt".into()),
        ];
        let text =
            git_status_summary(rows, &json!({"files":["visible.txt","deleted.txt"]})).unwrap();
        assert!(text.contains(" M visible.txt"));
        for path in [".env", "deleted.txt", "unsampled.txt"] {
            assert!(!text.contains(path));
        }
        assert!(text.contains("partial"));
        assert!(git_status_summary(vec![], &json!({"files":[]}))
            .unwrap()
            .contains("cleanliness is not established"));
    }
    #[test]
    fn auto_owner_text_is_bounded_and_control_safe() {
        let text =
            result_message(&json!({"stdout":"я".repeat(3000),"stderr":"\u{001b}[0m"})).unwrap();
        assert!(text.len() <= 4096);
        assert!(text.starts_with("stdout:\n"));
        assert!(!text.contains('\u{001b}'));
        assert!(result_message(&json!({"stdout":"","stderr":""})).is_none());
    }
}

include!("paseo_approval.rs");
