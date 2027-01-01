//! Existing registered stdio endpoint pin + exact Mac sandbox command plan.
//! No execution decision or new grant. The only constructor of an admitted
//! spawn in this isolated prerequisite is the fixed synthetic test fixture;
//! future real transport integration must bind existing native owner scope
//! and fresh per-tool approval before any write-mode session/call.
use super::exact_json::Json;
use crate::{
    error::{Error, Result},
    mcp_registry,
    projects::Project,
    state::StateRoot,
};
use lyra_runtime_core::unicode::casefold;
use serde_json::Value;
use std::{
    collections::HashSet,
    ffi::CString,
    fs,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Component, Path, PathBuf},
    sync::Arc,
};
const PROFILE: &str = include_str!("stdio.sb");
const INSTALLERS: &[&str] = &[
    "npx",
    "npm",
    "pnpm",
    "pnpx",
    "yarn",
    "bunx",
    "uvx",
    "uv",
    "pip",
    "pip3",
    "pipx",
    "brew",
    "curl",
    "wget",
    "bash",
    "sh",
    "zsh",
    "fish",
    "dash",
    "ksh",
    "osascript",
];
fn invalid() -> Error {
    Error::Project("Некорректная конфигурация MCP stdio")
}
fn changed() -> Error {
    Error::Project("Исполняемый файл или конфигурация MCP изменились")
}
fn string<'a>(c: &'a Value, k: &str) -> Result<&'a str> {
    c.get(k).and_then(Value::as_str).ok_or_else(invalid)
}
fn executable_access(path: &Path) -> Result<()> {
    let p = CString::new(path.as_os_str().as_bytes()).map_err(|_| invalid())?;
    if unsafe { libc::access(p.as_ptr(), libc::X_OK) } != 0 {
        return Err(changed());
    }
    Ok(())
}
fn identity(path: &Path) -> Result<[i128; 5]> {
    let m = fs::metadata(path)?;
    if !m.is_file() {
        return Err(changed());
    }
    Ok([
        i128::from(m.dev()),
        i128::from(m.ino()),
        i128::from(m.len()),
        i128::from(m.mtime()) * 1000000000 + i128::from(m.mtime_nsec()),
        i128::from(m.ctime()) * 1000000000 + i128::from(m.ctime_nsec()),
    ])
}
fn identity_matches(path: &Path, pinned: &Value) -> Result<()> {
    let expected = pinned
        .as_array()
        .filter(|v| v.len() == 5)
        .ok_or_else(invalid)?;
    let actual = identity(path)?;
    if !actual.into_iter().zip(expected).all(|(a, v)| {
        v.as_i64()
            .map(i128::from)
            .or_else(|| v.as_u64().map(i128::from))
            == Some(a)
    }) {
        return Err(changed());
    }
    Ok(())
}
fn base(path: &Path) -> Result<String> {
    path.file_name()
        .and_then(|n| n.to_str())
        .map(casefold)
        .ok_or_else(invalid)
}
fn interpreter(name: &str) -> bool {
    name == "node"
        || ["python", "ruby", "perl"].iter().any(|stem| {
            name.strip_prefix(stem)
                .is_some_and(|s| s.bytes().all(|b| b.is_ascii_digit() || b == b'.'))
        })
}
fn path_non_strict(path: &Path) -> Result<PathBuf> {
    if !path.is_absolute() {
        return Err(invalid());
    }
    let mut resolved = PathBuf::new();
    for component in path.components() {
        match component {
            Component::RootDir => resolved.push("/"),
            Component::CurDir => {}
            Component::ParentDir => {
                resolved.pop();
                if resolved.as_os_str().is_empty() {
                    resolved.push("/");
                }
            }
            Component::Normal(n) => {
                resolved.push(n);
                match resolved.canonicalize() {
                    Ok(p) => resolved = p,
                    Err(e)
                        if matches!(
                            e.kind(),
                            std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                        ) => {}
                    Err(e) => return Err(e.into()),
                }
            }
            _ => return Err(invalid()),
        }
    }
    Ok(resolved)
}

/// The exact enabled registered revision loaded through the existing native
/// persistence decoder; no alternative writer/policy. Values and pins remain
/// private, never guest-visible or logged.
pub(crate) struct RegisteredStdio {
    root: Arc<StateRoot>,
    server: String,
    revision: String,
    config: Value,
    command: PathBuf,
    executable: PathBuf,
    args: Vec<String>,
    entry: Option<PathBuf>,
    network: bool,
}
impl RegisteredStdio {
    pub(crate) fn load(root: Arc<StateRoot>, server: &str, revision: &str) -> Result<Self> {
        let c = mcp_registry::registered_stdio_snapshot(&root, server, revision)?;
        let command = PathBuf::from(string(&c, "command")?);
        let executable = PathBuf::from(string(&c, "executable")?);
        if !command.is_absolute()
            || !executable.is_absolute()
            || string(&c, "command")?.len() > 2048
            || INSTALLERS.contains(&base(&command)?.as_str())
            || INSTALLERS.contains(&base(&executable)?.as_str())
        {
            return Err(invalid());
        }
        let args = c["args"]
            .as_array()
            .filter(|v| v.len() <= 64)
            .ok_or_else(invalid)?;
        if Json::from_value(&c["args"])?.bounded(16 * 1024).is_err() {
            return Err(invalid());
        }
        let args: Vec<String> = args
            .iter()
            .map(|a| {
                let a = a.as_str().ok_or_else(invalid)?;
                if a.len() > 4096
                    || a.contains('\0')
                    || matches!(a, "-c" | "-e" | "--eval" | "--exec" | "--install")
                    || a.starts_with("--eval=")
                    || a.starts_with("--exec=")
                {
                    return Err(invalid());
                }
                Ok(a.to_owned())
            })
            .collect::<Result<_>>()?;
        let entry = if interpreter(&base(&command)?) {
            let first = args
                .iter()
                .find(|a| !a.starts_with('-'))
                .ok_or_else(invalid)?;
            if !first.starts_with('/')
                || args.iter().any(|a| {
                    matches!(
                        a.as_str(),
                        "-m" | "-r" | "--require" | "--import" | "--loader"
                    ) || a.starts_with("--require=")
                        || a.starts_with("--import=")
                        || a.starts_with("--loader=")
                })
            {
                return Err(invalid());
            }
            let entry = PathBuf::from(string(&c, "entrypoint")?);
            if !entry.is_absolute() || Path::new(first).canonicalize()? != entry {
                return Err(changed());
            }
            Some(entry)
        } else {
            if !c["entrypoint"].is_null() || !c["entryIdentity"].is_null() {
                return Err(invalid());
            }
            None
        };
        let network = c["network"].as_bool().ok_or_else(invalid)?;
        let result = Self {
            root,
            server: server.into(),
            revision: revision.into(),
            config: c,
            command,
            executable,
            args,
            entry,
            network,
        };
        result.verify()?;
        Ok(result)
    }
    fn verify(&self) -> Result<()> {
        if mcp_registry::registered_stdio_snapshot(&self.root, &self.server, &self.revision)?
            != self.config
        {
            return Err(changed());
        }
        if self.command.canonicalize()? != self.executable {
            return Err(changed());
        }
        identity_matches(&self.executable, &self.config["identity"])?;
        executable_access(&self.executable)?;
        if let Some(entry) = &self.entry {
            let first = self
                .args
                .iter()
                .find(|a| !a.starts_with('-'))
                .ok_or_else(invalid)?;
            if Path::new(first).canonicalize()? != *entry {
                return Err(changed());
            }
            identity_matches(entry, &self.config["entryIdentity"])?;
        }
        Ok(())
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    ReadOnly,
    ReadWrite,
}
struct PinnedPlan {
    endpoint: RegisteredStdio,
    project: Project,
    mode: Mode,
}
impl PinnedPlan {
    fn verify(&self) -> Result<()> {
        self.endpoint.verify()?;
        let project = Path::new(&self.project.root);
        let m = fs::metadata(project)?;
        if project.canonicalize()? != project
            || !m.is_dir()
            || [m.dev(), m.ino()] != self.project.identity
        {
            return Err(Error::Project("Папка проекта заменена"));
        }
        if self.endpoint.executable.starts_with(project)
            || self
                .endpoint
                .entry
                .as_ref()
                .is_some_and(|e| e.starts_with(project))
        {
            return Err(invalid());
        }
        for arg in &self.endpoint.args {
            if arg.starts_with('/') && path_non_strict(Path::new(arg))?.starts_with(project) {
                return Err(invalid());
            }
        }
        Ok(())
    }
    fn render(&self, scratch: &Path) -> Result<Vec<String>> {
        self.verify()?;
        if scratch.canonicalize()? != scratch {
            return Err(invalid());
        }
        let project = Path::new(&self.project.root);
        let executable = &self.endpoint.executable;
        let mut profile = PROFILE.to_owned();
        let mut argv = vec!["/usr/bin/sandbox-exec".to_owned()];
        fn define(argv: &mut Vec<String>, name: &str, path: &Path) -> Result<()> {
            argv.extend([
                "-D".into(),
                format!("{name}={}", path.to_str().ok_or_else(invalid)?),
            ]);
            Ok(())
        }
        for (name, path) in [
            ("PROJECT", project),
            ("SCRATCH", scratch),
            ("EXEC", executable.as_path()),
        ] {
            define(&mut argv, name, path)?;
        }
        if let Some(entry) = &self.endpoint.entry {
            define(&mut argv, "ENTRY", entry)?;
            profile
                .push_str("\n(allow file-read* file-map-executable (literal (param \"ENTRY\")))");
        }
        let mut seen = HashSet::new();
        let mut i = 0;
        for p in [
            Some(project),
            Some(executable.as_path()),
            Some(scratch),
            self.endpoint.entry.as_deref(),
        ]
        .into_iter()
        .flatten()
        .flat_map(|p| p.ancestors().skip(1))
        {
            if seen.insert(p.to_owned()) {
                let name = format!("PARENT{i}");
                i += 1;
                define(&mut argv, &name, p)?;
                profile.push_str(&format!(
                    "\n(allow file-read-metadata (literal (param \"{name}\")))"
                ));
            }
        }
        if self.mode == Mode::ReadWrite {
            profile.push_str("\n(allow file-write* (subpath (param \"PROJECT\")))\n(deny file-write-unlink (literal (param \"PROJECT\")))\n");
        }
        profile.push_str(
            &PROFILE[PROFILE
                .find("(deny file-read* file-write* file-map-executable")
                .ok_or_else(invalid)?..],
        );
        if self.endpoint.network {
            profile.push_str("\n(allow network-outbound)");
        }
        argv.extend([
            "-p".into(),
            profile,
            executable.to_str().ok_or_else(invalid)?.into(),
        ]);
        argv.extend(self.endpoint.args.iter().cloned());
        Ok(argv)
    }
}

/// Sealed admission proof. No public real-call constructor exists in this
/// isolated slice. Even fixture tests must load the actual registered revision,
/// verify a pinned synthetic executable, and use the exact same old sandbox.
pub(crate) struct AdmittedStdio(PinnedPlan);
impl AdmittedStdio {
    #[cfg(test)]
    pub(super) fn synthetic(
        endpoint: RegisteredStdio,
        project: Project,
        mode: Mode,
    ) -> Result<Self> {
        let root = endpoint.root.path();
        let fixture = root.parent().ok_or_else(invalid)?;
        if root.file_name().and_then(|n| n.to_str()) != Some("state")
            || fixture.parent() != Some(std::env::temp_dir().canonicalize()?.as_path())
            || !fixture
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("lyra-native-mcp-transport-fixture-"))
            || Path::new(&project.root) != fixture.join("project")
            || endpoint.executable != fixture.join("fixture-mcp")
            || endpoint.network
            || endpoint.entry.is_some()
        {
            return Err(invalid());
        }
        let plan = PinnedPlan {
            endpoint,
            project,
            mode,
        };
        plan.verify()?;
        Ok(Self(plan))
    }
    pub(super) fn render(&self, scratch: &Path) -> Result<Vec<String>> {
        self.0.render(scratch)
    }
    pub(super) fn cwd(&self) -> &Path {
        Path::new(&self.0.project.root)
    }
    pub(super) fn verify(&self) -> Result<()> {
        self.0.verify()
    }
}
