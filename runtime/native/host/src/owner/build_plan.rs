//! Owner-approved deferred Build/Test, read-only validation and fixed Rust version probe.
//! No project code, shell command, runnable build ticket or task worker.
//! The existing owner gate and physical toolchain chooser are required.
use crate::{
    error::{Error, Result},
    projects::Project,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    fs::{self, File, Metadata, OpenOptions},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
#[path = "toolchain_probe.rs"]
pub(crate) mod toolchain_probe;
const DENIED: Error = Error::Project("Проект или выбранный toolchain изменился");
const DEFERRED: &str =
    "Выполнение недоступно: изоляция и завершение дочерних процессов ещё не подтверждены.";
const TTL: Duration = Duration::from_secs(600);

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Profile {
    Build,
    Test,
    Probe,
    Validate,
    Check,
}
impl Profile {
    fn label(self) -> &'static str {
        match self {
            Self::Build => "build",
            Self::Test => "test",
            Self::Probe => "probe",
            Self::Validate => "validate",
            Self::Check => "check",
        }
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Request {
    operation: String,
    name: String,
    pub(crate) project: String,
    pub(crate) profile: Profile,
    check: Option<toolchain_probe::Spec>,
}
impl Request {
    pub(crate) fn parse(data: Value) -> Result<Self> {
        let v: Self = serde_json::from_value(data).map_err(|_| Error::Invalid)?;
        if v.operation != "build-plan"
            || !v.name.is_empty()
            || !crate::projects::hex_lower(&v.project, 16, 16)
        {
            return Err(Error::Invalid);
        }
        if let Some(check) = &v.check {
            if v.profile != Profile::Check {
                return Err(Error::Invalid);
            }
            check.verify()?;
        }
        Ok(v)
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Approval {
    operation: String,
    name: String,
    pub(crate) draft: String,
    pub(crate) project: String,
    profile: Profile,
}
impl Approval {
    pub(crate) fn parse(data: Value) -> Result<Self> {
        let v: Self = serde_json::from_value(data).map_err(|_| Error::Invalid)?;
        if v.operation != "build-plan-approve"
            || !v.name.is_empty()
            || !crate::projects::hex_lower(&v.project, 16, 16)
            || !crate::projects::hex_lower(&v.draft, 32, 32)
        {
            return Err(Error::Invalid);
        }
        Ok(v)
    }
}

type Stamp = (u64, u64, u64, u32, u32, u64, i64, i64, i64, i64);
fn stamp(m: &Metadata) -> Stamp {
    (
        m.dev(),
        m.ino(),
        m.len(),
        m.mode(),
        m.uid(),
        m.nlink(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec(),
    )
}
struct Pin {
    path: PathBuf,
    fd: File,
    stamp: Stamp,
    directory: bool,
}
impl Pin {
    fn open(path: &Path, directory: bool, toolchain: bool) -> Result<Self> {
        Self::open_checked(path, directory, toolchain, !directory)
    }
    fn open_checked(
        path: &Path,
        directory: bool,
        toolchain: bool,
        executable: bool,
    ) -> Result<Self> {
        if !path.is_absolute()
            || path.parent().is_none()
            || path.canonicalize()?.as_os_str() != path.as_os_str()
        {
            return Err(DENIED);
        }
        let before = fs::symlink_metadata(path)?;
        if directory != before.is_dir()
            || !directory
                && (!before.is_file()
                    || before.nlink() != 1
                    || executable && before.mode() & 0o100 == 0)
            || toolchain
                && (before.uid() != unsafe { libc::geteuid() } || before.mode() & 0o7022 != 0)
        {
            return Err(DENIED);
        }
        let fd = OpenOptions::new()
            .read(true)
            .custom_flags(
                libc::O_NOFOLLOW
                    | libc::O_NONBLOCK
                    | libc::O_CLOEXEC
                    | if directory { libc::O_DIRECTORY } else { 0 },
            )
            .open(path)?;
        let p = Self {
            path: path.to_owned(),
            fd,
            stamp: stamp(&before),
            directory,
        };
        p.verify()?;
        Ok(p)
    }
    fn verify(&self) -> Result<()> {
        let held = self.fd.metadata()?;
        let current = fs::symlink_metadata(&self.path)?;
        // Directories may contain active user edits. Require exact identity,
        // owner and mode, not unchanged child timestamps; files require stamp.
        let same = |m: &Metadata| {
            if self.directory {
                m.is_dir()
                    && (m.dev(), m.ino(), m.mode(), m.uid())
                        == (self.stamp.0, self.stamp.1, self.stamp.3, self.stamp.4)
            } else {
                stamp(m) == self.stamp
            }
        };
        if !same(&held)
            || !same(&current)
            || self.path.canonicalize()?.as_os_str() != self.path.as_os_str()
        {
            return Err(DENIED);
        }
        Ok(())
    }
}
pub(crate) struct Prepared {
    req: Request,
    project: Pin,
}
impl Prepared {
    pub(crate) fn new(req: Request, current: &Project) -> Result<Self> {
        let project = Pin::open(Path::new(&current.root), true, false)?;
        if req.project != current.key || current.identity != [project.stamp.0, project.stamp.1] {
            return Err(DENIED);
        }
        Ok(Self { req, project })
    }
    pub(crate) fn key(&self) -> &str {
        &self.req.project
    }
    fn verify(&self, current: &Project) -> Result<()> {
        self.project.verify()?;
        if self.req.project != current.key
            || Path::new(&current.root) != self.project.path
            || current.identity != [self.project.stamp.0, self.project.stamp.1]
        {
            return Err(DENIED);
        }
        Ok(())
    }
}
struct Toolchain {
    root: Pin,
    bin: Pin,
    cargo: Pin,
    rustc: Pin,
}
impl Toolchain {
    fn new(root: &Path) -> Result<Self> {
        let root = Pin::open(root, true, true)?;
        let bin = Pin::open(&root.path.join("bin"), true, true)?;
        let cargo = Pin::open(&bin.path.join("cargo"), false, true)?;
        let rustc = Pin::open(&bin.path.join("rustc"), false, true)?;
        let result = Self {
            root,
            bin,
            cargo,
            rustc,
        };
        result.verify()?;
        Ok(result)
    }
    fn verify(&self) -> Result<()> {
        for p in [&self.root, &self.bin, &self.cargo, &self.rustc] {
            p.verify()?;
        }
        Ok(())
    }
}
struct Draft {
    id: String,
    prepared: Prepared,
    tools: Toolchain,
    expires: Instant,
    probe: Option<toolchain_probe::Validation>,
    check: Option<toolchain_probe::Check>,
}
impl Draft {
    fn view(&self) -> Value {
        let mut view = json!({"status":"awaiting_owner","draft":self.id,"project":self.prepared.req.project,
            "profile":self.prepared.req.profile.label(),"toolchain":self.tools.root.path,
            "execution_supported":false,"executed":false,"reason":DEFERRED});
        if let Some(probe) = &self.probe {
            view["probe_command"] = json!("rustc --version");
            view["probe_sha256"] = json!(probe.digest());
            view["reason"] = json!(if self.prepared.req.profile == Profile::Probe {
                "Только изолированная проверка версии закреплённого Rust, без запуска сборки или тестов."
            } else {
                "Проверка закреплённых файлов Rust. После подтверждения доступна ручная команда версии; Runtime ничего не запустит."
            });
        }
        if let Some(check) = &self.check {
            view["check"] = check.manifest();
            view["reason"] = json!("Проверить только перечисленные Rust-файлы в изолированной копии. Без Cargo, запуска программы и изменений в проекте.");
        }
        view
    }
}
#[derive(Default)]
pub(crate) struct Plans {
    draft: Option<Draft>,
    last: Option<Value>,
}
impl Plans {
    pub(super) fn needs_execute(&self) -> bool {
        self.draft
            .as_ref()
            .is_none_or(|d| d.prepared.req.profile != Profile::Validate)
    }
    pub(super) fn matches(&self, a: &Approval) -> bool {
        self.draft.as_ref().is_some_and(|d| {
            d.id == a.draft
                && d.prepared.req.project == a.project
                && d.prepared.req.profile == a.profile
                && Instant::now() < d.expires
        })
    }
    pub(crate) fn prepare(
        &mut self,
        mut prepared: Prepared,
        current: &Project,
        toolchain: &Path,
        expected_toolchain: (u64, u64),
    ) -> Result<Value> {
        prepared.verify(current)?;
        let tools = Toolchain::new(toolchain)?;
        if (tools.root.stamp.0, tools.root.stamp.1) != expected_toolchain {
            return Err(DENIED);
        }
        let probe = if matches!(prepared.req.profile, Profile::Probe | Profile::Validate) {
            Some(toolchain_probe::Validation::new(&tools)?)
        } else {
            None
        };
        let check = if prepared.req.profile == Profile::Check {
            Some(toolchain_probe::Check::new(
                &prepared.project,
                &tools,
                prepared.req.check.take().unwrap_or_default(),
            )?)
        } else {
            None
        };
        let mut nonce = [0u8; 16];
        getrandom::getrandom(&mut nonce).map_err(|_| Error::State("Сборка недоступна"))?;
        let draft = Draft {
            id: crate::hex(&nonce),
            prepared,
            tools,
            expires: Instant::now() + TTL,
            probe,
            check,
        };
        let view = draft.view();
        self.draft = Some(draft);
        self.last = None;
        Ok(view)
    }
    pub(crate) fn approve(&mut self, approval: Approval, current: &Project) -> Result<Value> {
        let draft = self.draft.as_ref().ok_or(Error::Invalid)?;
        if draft.id != approval.draft
            || draft.prepared.req.project != approval.project
            || draft.prepared.req.profile != approval.profile
        {
            return Err(Error::Invalid);
        }
        let draft = self.draft.take().ok_or(Error::Invalid)?;
        if Instant::now() >= draft.expires {
            return Err(DENIED);
        }
        draft.prepared.verify(current)?;
        draft.tools.verify()?;
        if let Some(check) = draft.check {
            let manifest = check.manifest();
            let result = check.run()?;
            let passed = result.passed;
            let mut value = json!({"status":"check_complete","project":approval.project,"profile":"check",
                "check":manifest,
                "execution_supported":false,"executed":false,"compiler_executed":true,"passed":passed,
                "reason":if passed {"Исходники прошли проверку типов. Cargo и программа не запускались."}
                    else {"Компилятор не смог проверить выбранные файлы. Поддерживаются только перечисленные Rust-модули и стандартная библиотека."}});
            // Diagnostics are for this authenticated owner's immediate
            // approval only, not a retained status or reusable receipt.
            self.last = Some(value.clone());
            value["diagnostics"] = json!(result.diagnostics);
            value["diagnostics_truncated"] = json!(result.diagnostics_truncated);
            return Ok(value);
        }
        if let Some(probe) = draft.probe {
            let digest = probe.digest();
            if approval.profile == Profile::Probe {
                let version = probe.run()?;
                let value = json!({"status":"probe_complete","project":approval.project,"profile":"probe","toolchain":draft.tools.root.path,
                    "execution_supported":false,"executed":false,"probe_executed":true,"probe_version":version,"probe_sha256":digest,
                    "reason":"Проверена только версия Rust; сборка и тесты не запускались."});
                self.last = Some(value.clone());
                return Ok(value);
            }
            let command = probe.validate()?;
            let value = json!({"status":"toolchain_validated","project":approval.project,"profile":"validate","toolchain":draft.tools.root.path,
                "execution_supported":false,"executed":false,"probe_executed":false,"manual_command":command,"probe_sha256":digest,
                "reason":"Файлы Rust проверены. Изолированный запуск не подтверждён: версию можно проверить вручную. Runtime ничего не запускал."});
            self.last = Some(value.clone());
            return Ok(value);
        }
        // Never return the draft id as a runnable token or retain a launch
        // capability. Only an in-memory receipt of explicit owner intent.
        let value = json!({"status":"approved_intent","project":approval.project,"profile":approval.profile.label(),
            "toolchain":draft.tools.root.path,"execution_supported":false,"executed":false,"reason":DEFERRED});
        self.last = Some(value.clone());
        Ok(value)
    }
    pub(crate) fn status(&self) -> Value {
        if let Some(draft) = &self.draft {
            if Instant::now() < draft.expires {
                return draft.view();
            }
        }
        self.last.clone().unwrap_or_else(||json!({"status":"idle","execution_supported":false,"executed":false,"reason":DEFERRED}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    struct Temp(PathBuf);
    impl Temp {
        fn open() -> Self {
            let mut n = [0; 16];
            getrandom::getrandom(&mut n).unwrap();
            let root = Path::new("/tmp")
                .canonicalize()
                .unwrap()
                .join(format!("lyra-build-plan-{}", crate::hex(&n)));
            fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
            for name in ["project", "tools", "tools/bin"] {
                fs::DirBuilder::new()
                    .mode(0o700)
                    .create(root.join(name))
                    .unwrap();
            }
            // Inert synthetic bytes, deliberately not executable code. No
            // invocation is performed by either the test or Plans.
            for name in ["cargo", "rustc"] {
                let path = root.join("tools/bin").join(name);
                fs::write(&path, b"not a program").unwrap();
                fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
            }
            Self(root)
        }
        fn project(&self) -> Project {
            let path = self.0.join("project");
            let m = fs::metadata(&path).unwrap();
            Project {
                key: "0123456789abcdef".into(),
                root: path.to_str().unwrap().into(),
                name: "project".into(),
                target: "/home/ubuntu/projects/project".into(),
                identity: [m.dev(), m.ino()],
                shared: false,
            }
        }
        fn plan(&self, plans: &mut Plans, project: &Project) -> Value {
            let request = Request::parse(
                json!({"operation":"build-plan","name":"","project":project.key,"profile":"build"}),
            )
            .unwrap();
            let prepared = Prepared::new(request, project).unwrap();
            let path = self.0.join("tools");
            let m = fs::metadata(&path).unwrap();
            plans
                .prepare(prepared, project, &path, (m.dev(), m.ino()))
                .unwrap()
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    #[test]
    fn typed_deferred_build_plan_requires_exact_single_owner_intent() {
        let t = Temp::open();
        let project = t.project();
        let mut plans = Plans::default();
        for bad in [
            json!({"operation":"build-plan","name":"","project":project.key,"profile":"shell"}),
            json!({"operation":"build-plan","name":"","project":project.key,"profile":"build","argv":["anything"]}),
            json!({"operation":"build-plan","name":"","project":project.key,"profile":"build","toolchain":"/tmp"}),
        ] {
            assert!(Request::parse(bad).is_err());
        }
        let draft = t.plan(&mut plans, &project);
        assert_eq!(draft["execution_supported"], false);
        assert_eq!(draft["status"], "awaiting_owner");
        let answer = |profile: &str| {
            Approval::parse(json!({"operation":"build-plan-approve","name":"","draft":draft["draft"],"project":project.key,"profile":profile})).unwrap()
        };
        assert!(plans.approve(answer("test"), &project).is_err());
        let approved = plans.approve(answer("build"), &project).unwrap();
        assert_eq!(approved["status"], "approved_intent");
        assert_eq!(approved["executed"], false);
        assert_eq!(approved["execution_supported"], false);
        assert!(!approved.as_object().unwrap().contains_key("draft"));
        assert!(plans.approve(answer("build"), &project).is_err());
        assert_eq!(plans.status(), approved);
    }
    #[test]
    fn typed_deferred_build_plan_refuses_replaced_tool_and_project() {
        let t = Temp::open();
        let project = t.project();
        let mut plans = Plans::default();
        let draft = t.plan(&mut plans, &project);
        let cargo = t.0.join("tools/bin/cargo");
        fs::rename(&cargo, t.0.join("old-cargo")).unwrap();
        fs::write(&cargo, b"replacement").unwrap();
        fs::set_permissions(&cargo, fs::Permissions::from_mode(0o700)).unwrap();
        let answer = |draft: &Value| {
            Approval::parse(json!({"operation":"build-plan-approve","name":"","draft":draft["draft"],"project":project.key,"profile":"build"})).unwrap()
        };
        assert!(plans.approve(answer(&draft), &project).is_err());
        let draft = t.plan(&mut plans, &project);
        fs::rename(t.0.join("project"), t.0.join("old-project")).unwrap();
        fs::create_dir(t.0.join("project")).unwrap();
        assert!(plans.approve(answer(&draft), &project).is_err());
    }
}
