use crate::projects::{controller::pin, Project};
use crate::toolchain_registry::Rights;
use std::path::PathBuf;
#[derive(serde::Deserialize)]
#[serde(tag = "operation", rename_all = "kebab-case", deny_unknown_fields)]
enum AccessCommand {
    ToolchainList {},
    ToolchainResolve {
        program: String,
    },
    ToolchainRequest {
        path: PathBuf,
        rights: Rights,
        saved: bool,
        #[serde(default)]
        reuse: bool,
        #[serde(default)]
        directory_members: bool,
        #[serde(default)]
        directory_tree: bool,
    },
    ToolchainApprove {
        id: String,
    },
    ToolchainRevoke {
        id: String,
    },
    ToolchainWriteCheck {
        id: String,
    },
    ToolchainDigest {
        id: String,
    },
    HostShellPlan {
        id: String,
        profile: super::build_plan::Profile,
        check: Option<Value>,
    },
}
// Inspect only the first executable on the owner's absolute PATH. Do not
// search cwd, spawn a shell, consult aliases or skip a disallowed shadow.
fn path_candidate(program: &str, path: &std::ffi::OsStr) -> Result<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    if program.is_empty()
        || program.len() > 255
        || program.starts_with('.')
        || program.contains(['/', '\\'])
        || program
            .chars()
            .any(crate::toolchain_registry::unsafe_display_char)
    {
        return Err(Error::Project(
            "Введите имя программы без каталогов или полный путь",
        ));
    }
    for dir in std::env::split_paths(path)
        .filter(|p| p.is_absolute())
        .take(256)
    {
        let candidate = dir.join(program);
        let Ok(m) = candidate.metadata() else {
            continue;
        };
        if m.is_file() && m.mode() & 0o111 != 0 {
            return Ok(candidate.canonicalize()?);
        }
    }
    Err(Error::Project(
        "Программа не найдена в PATH Runtime. Укажите полный путь",
    ))
}

impl LocalOwner {
    fn access_project(&self, key: &str) -> Result<Project> {
        self.runtime.pool.verify_owner()?;
        self.verify_project_access()?;
        let p = self
            .runtime
            .index
            .projects
            .iter()
            .find(|p| p.key == key)
            .ok_or(Error::Invalid)?;

        Ok(p.clone())
    }
    fn access_operation(&mut self, mut data: Value, _permit: OwnerPermit) -> Result<Value> {
        let o = data.as_object_mut().ok_or(Error::Invalid)?;
        if o.remove("name") != Some(json!("")) {
            return Err(Error::Invalid);
        }
        let p = self.access_project(
            o.remove("project")
                .as_ref()
                .and_then(Value::as_str)
                .ok_or(Error::Invalid)?,
        )?;
        let root = &self.runtime.root;
        use AccessCommand::*;
        let command: AccessCommand = serde_json::from_value(data).map_err(|_| Error::Invalid)?;
        let _scope = if matches!(command, ToolchainList {} | ToolchainRevoke { .. }) {
            None
        } else {
            Some(pin(&p)?)
        };
        match command {
            ToolchainList {} => Ok(json!({"grants":self.access.list(root,&p)?})),
            ToolchainResolve { program } => {
                use std::os::unix::fs::MetadataExt;
                let path = path_candidate(&program, &std::env::var_os("PATH").unwrap_or_default())?;
                if shell::system_program(&path).is_err() {
                    let denied = Error::Project("Первый исполняемый файл из PATH недоступен для этого проекта или не прошёл проверку Toolchain");
                    if self.access_path(&path).is_err()
                        || !crate::toolchain_registry::Grant::inspect(&path)
                            .is_ok_and(|m| m.is_file() && m.mode() & 0o100 != 0)
                    {
                        return Err(denied);
                    }
                }
                Ok(json!({"status":"suggested","program":program,"path":path}))
            }
            ToolchainRequest {
                path,
                rights,
                saved,
                reuse,
                directory_members,
                directory_tree,
            } => {
                self.access_path(&path).map_err(|_| {
                    Error::Project("Путь пересекается с проектом или защищённой областью Runtime")
                })?;
                if directory_members && !rights.read {
                    return Err(Error::Project(
                        "Для выбора файлов Host Shell разрешите чтение каталога",
                    ));
                }
                if directory_tree && (!rights.read || rights.write) {
                    return Err(Error::Invalid);
                }
                if reuse && (rights.read || rights.write || rights.execute) {
                    if let Some(g) = self.access.list(root, &p)?.into_iter().find(|g| {
                        g.path.as_os_str() == path.as_os_str()
                            && (!saved || g.saved)
                            && (!directory_members || (g.directory && g.directory_members))
                            && (!directory_tree || (g.directory && g.directory_tree && !g.rights.write))
                            && (!rights.read || g.rights.read)
                            && (!rights.write || g.rights.write)
                            && (!rights.execute || g.rights.execute)
                            && g.check(&p).is_ok()
                    }) {
                        return Ok(json!({"status":"already_granted","grant":g}));
                    }
                }
                self.access
                    .request(&p, path, rights, saved, directory_members, directory_tree)
            }
            ToolchainApprove { id } => {
                self.access_path(&self.access.pending(&p, &id)?.path)?;
                self.access.approve(root, &p, &id)
            }
            ToolchainRevoke { id } => {
                let result = self.access.revoke(root, &p, &id)?;
                if self.access_plan.as_ref().is_some_and(|(key, _)| key == &id) {
                    self.access_plan = None;
                    self.build_plans = Default::default();
                }
                Ok(result)
            }
            ToolchainDigest { ref id } | ToolchainWriteCheck { ref id } => {
                let write = matches!(command, ToolchainWriteCheck { .. });
                let grant = self.access.get(root, &p, id)?;
                self.access_path(&grant.path)?;
                if grant.directory {
                    return Err(Error::Invalid);
                }
                if if write {
                    grant.rights.write
                } else {
                    grant.rights.read
                } {
                    self.access.consume(id);
                }
                grant.file_operation(write)
            }
            HostShellPlan { id, profile, check } => {
                use super::build_plan::{Prepared, Profile, Request};
                let project = self.build_project(&p.key)?.clone();
                let grant = self.access.get(root, &project, &id)?;
                self.access_path(&grant.path)?;
                if !grant.directory
                    || !grant.rights.read
                    || (!grant.rights.execute && profile != Profile::Validate)
                {
                    return Err(Error::Project("Проверьте разрешения каталога Rust"));
                }
                let action = match profile {
                    Profile::Validate => "validate",
                    Profile::Probe => "probe",
                    Profile::Check => "check",
                    _ => return Err(Error::Invalid),
                };
                let mut plan =
                    json!({"operation":"build-plan","name":"","profile":action,"project":p.key});
                if let Some(check) = check {
                    if profile != Profile::Check {
                        return Err(Error::Invalid);
                    }
                    plan["check"] = check;
                }
                let req = Request::parse(plan)?;
                let prepared = Prepared::new(req, &project)?;
                let view =
                    self.build_plans
                        .prepare(prepared, &project, &grant.path, grant.identity()?)?;
                self.access_plan = Some((id, view["draft"].as_str().ok_or(Error::Invalid)?.into()));
                Ok(view)
            }
        }
    }
}

#[cfg(test)]
mod toolchain_resolution_tests {
    use super::*;
    #[test]
    fn path_resolution_ignores_relative_entries_and_rejects_path_syntax() {
        let path = std::ffi::OsStr::new("rel::/usr/bin:/bin");
        assert_eq!(
            path_candidate("cat", path).unwrap(),
            Path::new("/usr/bin/cat")
                .canonicalize()
                .or_else(|_| Path::new("/bin/cat").canonicalize())
                .unwrap()
        );
        for name in [
            "",
            ".",
            "../cat",
            "dir/cat",
            "/bin/cat",
            "ca\u{202e}t",
            "cat\n",
            "a\\b",
        ] {
            assert!(path_candidate(name, path).is_err());
        }
        assert!(path_candidate("cat", std::ffi::OsStr::new("rel::bin")).is_err());
    }
}
