//! Per-project grants. Metadata admissions never execute a command.
use crate::{
    error::{Error, Result},
    projects::Project,
    state::StateRoot,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs::{self, Metadata, OpenOptions},
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
pub(crate) const PATH: &str = "toolchain-access.json";
const STALE: Error = Error::Project("Доступ отсутствует, истёк или объект изменился");
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rights {
    pub read: bool,
    pub write: bool,
    pub execute: bool,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    pub id: String,
    project: String,
    scope: [u64; 2],
    pub path: PathBuf,
    pub rights: Rights,
    pub directory: bool,
    // Existing directory grants authorized other, narrower operations only.
    #[serde(default)]
    pub directory_members: bool,
    // Opt-in recursive read/exec scope; never upgrade legacy grants.
    #[serde(default, skip_serializing_if = "is_false")]
    pub directory_tree: bool,
    pub saved: bool,
    stamp: String,
}
fn is_false(v: &bool) -> bool {
    !*v
}
fn stamp(m: &Metadata) -> String {
    format!(
        "{}:{}:{}:{}:{}:{}:{}",
        m.dev(),
        m.ino(),
        m.mode(),
        m.uid(),
        m.ctime(),
        m.ctime_nsec(),
        m.len()
    )
}
pub(crate) fn nonce() -> Result<String> {
    let mut b = [0; 16];
    getrandom::getrandom(&mut b).map_err(|_| STALE)?;
    Ok(crate::hex(&b))
}
pub(crate) fn unsafe_display_char(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}
impl Grant {
    pub(crate) fn inspect(path: &Path) -> Result<Metadata> {
        if !path.is_absolute()
            || path.parent().is_none()
            || path.as_os_str().len() > 4096
            || path
                .to_str()
                .is_none_or(|s| s.chars().any(unsafe_display_char))
            || path.canonicalize()?.as_os_str() != path.as_os_str()
            || path.components().any(|c| {
                c.as_os_str().to_str().is_some_and(|s| {
                    let lower = s.to_ascii_lowercase();
                    matches!(
                        lower.as_str(),
                        ".ssh"
                            | ".aws"
                            | ".gnupg"
                            | ".git"
                            | ".env"
                            | "keychains"
                            | ".codex"
                            | ".kube"
                            | ".netrc"
                            | ".npmrc"
                            | ".config"
                            | "id_rsa"
                            | "id_ed25519"
                    ) || lower.starts_with(".env.")
                        || [".pem", ".key", ".p12", ".pfx"]
                            .iter()
                            .any(|suffix| lower.ends_with(suffix))
                })
            })
        {
            return Err(STALE);
        }
        let m = fs::symlink_metadata(path)?;
        if (!m.is_dir() && (!m.is_file() || m.nlink() != 1))
            || m.mode() & 0o6022 != 0
            || m.uid() != unsafe { libc::geteuid() }
        {
            return Err(STALE);
        }
        Ok(m)
    }
    pub fn identity(&self) -> Result<(u64, u64)> {
        let m = Self::inspect(&self.path)?;
        if stamp(&m) != self.stamp || m.is_dir() != self.directory {
            return Err(STALE);
        }
        Ok((m.dev(), m.ino()))
    }
    pub(crate) fn check(&self, p: &Project) -> Result<()> {
        if self.project != p.key || self.scope != p.identity {
            return Err(STALE);
        }
        self.identity()?;
        Ok(())
    }
    fn digest(&self, mut f: fs::File) -> Result<Value> {
        use sha2::{Digest, Sha256};
        if self.directory || !self.rights.read {
            return Err(STALE);
        }
        let m = f.metadata()?;
        if stamp(&m) != self.stamp || m.len() > 16 * 1024 * 1024 {
            return Err(STALE);
        }
        let mut h = Sha256::new();
        if std::io::copy(&mut (&mut f).take(m.len()), &mut h)? != m.len()
            || stamp(&f.metadata()?) != self.stamp
        {
            return Err(STALE);
        }
        self.identity()?;
        Ok(json!({"sha256":crate::hex(&h.finalize()),"bytes":m.len()}))
    }
}
#[derive(Default)]
pub struct Registry {
    once: Vec<Grant>,
    pending: Option<(Instant, Grant)>,
}
impl Registry {
    fn rows(root: &StateRoot) -> Result<(Option<Vec<u8>>, Vec<Grant>)> {
        let raw = root.read(PATH)?;
        let rows: Vec<Grant> = match &raw {
            None => vec![],
            Some(bytes) => serde_json::from_slice(bytes).map_err(|_| STALE)?,
        };
        if rows.len() > 128
            || rows.iter().enumerate().any(|(i, g)| {
                !g.saved
                    || !crate::projects::hex_lower(&g.id, 32, 32)
                    || rows[..i].iter().any(|r| r.id == g.id)
            })
        {
            return Err(STALE);
        }
        Ok((raw, rows))
    }
    fn store(root: &StateRoot, old: Option<&[u8]>, rows: &[Grant]) -> Result<()> {
        let raw = serde_json::to_vec(rows).map_err(|_| STALE)?;
        if raw.len() > crate::state::MAX_STATE {
            return Err(STALE);
        }
        root.publish_toolchain_registry(old, &raw)
    }
    pub fn list(&self, root: &StateRoot, p: &Project) -> Result<Vec<Grant>> {
        let mut rows = Self::rows(root)?.1;
        rows.extend(self.once.clone());
        rows.retain(|g| g.project == p.key);
        Ok(rows)
    }
    pub fn request(
        &mut self,
        p: &Project,
        path: PathBuf,
        rights: Rights,
        saved: bool,
        directory_members: bool,
        directory_tree: bool,
    ) -> Result<Value> {
        let grant = Self::new_grant(p, path, rights, saved, directory_members, directory_tree)?;
        let view = json!({"status":"awaiting_owner","request":grant});
        self.pending = Some((Instant::now(), grant));
        Ok(view)
    }
    pub(crate) fn scoped_tree(p: &Project, path: PathBuf) -> Result<Grant> {
        Self::new_grant(
            p,
            path,
            Rights {
                read: true,
                write: false,
                execute: true,
            },
            false,
            false,
            true,
        )
    }
    fn new_grant(
        p: &Project,
        path: PathBuf,
        rights: Rights,
        saved: bool,
        directory_members: bool,
        directory_tree: bool,
    ) -> Result<Grant> {
        if !(rights.read || rights.write || rights.execute) {
            return Err(Error::Invalid);
        }
        let m = Grant::inspect(&path).map_err(|_| Error::Project(
            "Нужен существующий канонический путь владельца без ссылок, приватных имён и записи для группы или других пользователей"
        ))?;
        if directory_members && (!m.is_dir() || !rights.read) {
            return Err(Error::Project(
                "Для выбора файлов Host Shell нужен каталог с чтением",
            ));
        }
        if directory_tree && (!m.is_dir() || !rights.read || rights.write) {
            return Err(Error::Project(
                "Для целого каталога Toolchain разрешены чтение и выполнение; запись только во временный каталог",
            ));
        }
        if rights.execute && m.mode() & 0o100 == 0 {
            return Err(Error::Project(
                "ОС не разрешает владельцу исполнение или вход в каталог",
            ));
        }
        Ok(Grant {
            id: nonce()?,
            project: p.key.clone(),
            scope: p.identity,
            path,
            rights,
            saved,
            directory: m.is_dir(),
            directory_members,
            directory_tree,
            stamp: stamp(&m),
        })
    }
    pub fn pending(&self, p: &Project, id: &str) -> Result<Grant> {
        let (start, g) = self.pending.as_ref().ok_or(STALE)?;
        if g.project != p.key || g.id != id || start.elapsed() > Duration::from_secs(120) {
            return Err(STALE);
        }
        Ok(g.clone())
    }
    pub fn approve(&mut self, root: &StateRoot, p: &Project, id: &str) -> Result<Value> {
        let g = self.pending(p, id)?;
        self.pending = None;
        g.check(p)?;
        let _lock = root.toolchain_registry_guard()?;
        let (raw, mut rows) = Self::rows(root)?;
        if rows.len() + self.once.len() >= 128 {
            return Err(STALE);
        }
        if g.saved {
            rows.push(g);
            Self::store(root, raw.as_deref(), &rows)?
        } else {
            self.once.push(g)
        }
        Ok(json!({"granted":id}))
    }
    pub fn get(&self, root: &StateRoot, p: &Project, id: &str) -> Result<Grant> {
        let g = self
            .list(root, p)?
            .into_iter()
            .find(|g| g.id == id)
            .ok_or(STALE)?;
        g.check(p)?;
        Ok(g)
    }
    pub fn consume(&mut self, id: &str) {
        self.once.retain(|g| g.id != id)
    }
    pub fn revoke(&mut self, root: &StateRoot, p: &Project, id: &str) -> Result<Value> {
        let _lock = root.toolchain_registry_guard()?;
        let (raw, mut rows) = Self::rows(root)?;
        if let Some(i) = rows.iter().position(|g| g.id == id && g.project == p.key) {
            rows.remove(i);
            Self::store(root, raw.as_deref(), &rows)?
        } else if self.once.iter().any(|g| g.id == id && g.project == p.key) {
            self.consume(id)
        } else {
            return Err(STALE);
        }
        Ok(json!({"revoked":id}))
    }
    pub fn before_remove(&mut self, root: &StateRoot, p: &Project) -> Result<()> {
        if !self.list(root, p)?.is_empty() {
            return Err(Error::Project("Сначала отзовите доступ Toolchain"));
        }
        self.pending = None;
        Ok(())
    }
}

use lyra_runtime_core::access::{Admission, Broker, Intent};
impl Broker for Grant {
    fn admit(&self, intent: Intent) -> std::io::Result<Admission> {
        let write = intent == Intent::Write;
        if self.directory {
            return Ok(Admission::Unsupported);
        }
        if !(if write {
            self.rights.write
        } else {
            self.rights.read
        }) {
            return Ok(Admission::NeedsApproval);
        }
        let opened = OpenOptions::new()
            .read(!write)
            .write(write)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(&self.path);
        match opened {
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                Ok(Admission::DeniedByOs(e.raw_os_error().ok_or(e)?))
            }
            Err(e) => Err(e),
            Ok(f) => {
                let m = f.metadata()?;
                if !m.is_file()
                    || m.nlink() != 1
                    || stamp(&m) != self.stamp
                    || self.identity().is_err()
                {
                    return Ok(Admission::Unsupported);
                }
                Ok(Admission::Opened(f))
            }
        }
    }
}
impl Grant {
    pub fn file_operation(&self, write_check: bool) -> Result<Value> {
        let intent = if write_check {
            Intent::Write
        } else {
            Intent::Read
        };
        let op = if write_check { "write" } else { "read" };
        match self.admit(intent)? {
            Admission::Opened(_) if write_check => {
                Ok(json!({"status":"writable","modified":false}))
            }
            Admission::Opened(f) => self.digest(f),
            Admission::DeniedByOs(code) => Ok(
                json!({"status":"os_denied","code":code,"path":self.path,"intent":op,"retry":false}),
            ),
            Admission::NeedsApproval => Ok(
                json!({"status":"needs_permission","project":self.project,"path":self.path,"intent":op,"retry":false}),
            ),
            Admission::Unsupported => Err(STALE),
        }
    }
}
