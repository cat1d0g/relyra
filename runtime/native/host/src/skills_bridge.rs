//! Optional same-user skill management surface. No browser/owner capability.
//! The operator must supply an empty private directory outside all projects.
use crate::error::{Error, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{Read, Write},
    os::unix::{
        fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
        net::UnixListener as StdListener,
    },
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};
use subtle::ConstantTimeEq;
use tokio::net::UnixListener;

const SOCKET: &str = "skills.sock";
const CAPABILITY: &str = "skills-capability.json";
pub(crate) const BODY_LIMIT: usize = 131_072;
const DENIED: Error = Error::UnsafeDirectory;
pub(crate) struct SkillsPermit(());
pub(crate) struct McpPermit(());
pub(crate) struct DispatchPermit(());
pub(crate) struct ShellProposalPermit(());

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Skills,
    Mcp,
    Dispatch,
    ShellProposal,
}
impl Scope {
    fn env(self) -> &'static str {
        match self {
            Self::Skills => "LYRA_RUST_SKILLS_TRUST_DIR",
            Self::Mcp => "LYRA_RUST_MCP_TRUST_DIR",
            Self::Dispatch => "LYRA_RUST_DISPATCH_TRUST_DIR",
            Self::ShellProposal => "LYRA_RUST_SHELL_PROPOSAL_TRUST_DIR",
        }
    }
    fn socket(self) -> &'static str {
        match self {
            Self::Skills => SOCKET,
            Self::Mcp => "mcp.sock",
            Self::Dispatch => "dispatch.sock",
            Self::ShellProposal => "shell-proposal.sock",
        }
    }
    fn capability(self) -> &'static str {
        match self {
            Self::Skills => CAPABILITY,
            Self::Mcp => "mcp-capability.json",
            Self::Dispatch => "dispatch-capability.json",
            Self::ShellProposal => "shell-proposal-capability.json",
        }
    }
}
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) enum McpOperation {
    Catalog {},
    EndpointStatus {
        expected_revision: u64,
        server: String,
    },
    PickRegister {
        expected_revision: u64,
    },
    SetEnabled {
        expected_revision: u64,
        server: String,
        enabled: bool,
    },
    Remove {
        expected_revision: u64,
        server: String,
    },
    RevokeTool {
        expected_revision: u64,
        server: String,
        tool: String,
    },
}
pub(crate) fn parse_mcp(raw: &[u8]) -> Result<McpOperation> {
    serde_json::from_value(crate::strict_json::parse(raw).map_err(|_| Error::Invalid)?)
        .map_err(|_| Error::Invalid)
}
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum SkillSourceKind {
    Directory,
    Zip,
}
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) enum SkillOperation {
    Catalog {},
    Save { skill: Value },
    SetEnabled { id: String, enabled: bool },
    Remove { id: String },
    ImportStatus { id: String },
    PickImport { kind: SkillSourceKind },
}

fn id(m: &Metadata) -> (u64, u64) {
    (m.dev(), m.ino())
}
fn own(m: &Metadata, mode: u32) -> bool {
    m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o7777 == mode
}
fn directory(m: &Metadata) -> bool {
    m.is_dir() && own(m, 0o700)
}
fn capability(m: &Metadata) -> bool {
    m.is_file() && own(m, 0o600) && m.nlink() == 1
}
fn socket(m: &Metadata) -> bool {
    m.file_type().is_socket() && own(m, 0o600) && m.nlink() == 1
}

pub(crate) struct TrustDirectory {
    path: PathBuf,
    pin: File,
    scope: Scope,
}
impl TrustDirectory {
    pub(crate) fn from_env(
        root: &Path,
        source: &Path,
        home: &Path,
        protected: &Path,
    ) -> Result<Option<Self>> {
        Self::from_env_scope(Scope::Skills, root, source, home, protected)
    }
    pub(crate) fn mcp_from_env(
        root: &Path,
        source: &Path,
        home: &Path,
        protected: &Path,
    ) -> Result<Option<Self>> {
        Self::from_env_scope(Scope::Mcp, root, source, home, protected)
    }
    pub(crate) fn dispatch_from_env(root:&Path,source:&Path,home:&Path,protected:&Path)->Result<Option<Self>> {
        Self::from_env_scope(Scope::Dispatch,root,source,home,protected)
    }
    pub(crate) fn shell_proposal_from_env(root:&Path,source:&Path,home:&Path,protected:&Path)->Result<Option<Self>> {
        Self::from_env_scope(Scope::ShellProposal,root,source,home,protected)
    }
    fn from_env_scope(
        scope: Scope,
        root: &Path,
        source: &Path,
        home: &Path,
        protected: &Path,
    ) -> Result<Option<Self>> {
        Self::from_optional_path(
            scope,
            std::env::var_os(scope.env()).map(PathBuf::from),
            root,
            source,
            home,
            protected,
        )
    }
    fn from_optional_path(
        scope: Scope,
        path: Option<PathBuf>,
        root: &Path,
        source: &Path,
        home: &Path,
        protected: &Path,
    ) -> Result<Option<Self>> {
        let Some(path) = path else {
            return Ok(None);
        };
        #[cfg(target_os = "macos")]
        let layout = crate::release_bundle::distribution::layout::LayoutScope::detect(root, source)?;
        #[cfg(target_os = "macos")]
        if layout.as_ref().is_some_and(|scope| crate::state::overlap(&path, scope.path()).unwrap_or(true)) { return Err(DENIED); }
        if home.starts_with(&path)
            || [root, source, protected]
                .iter()
                .any(|p| crate::state::overlap(&path, p).unwrap_or(true))
        {
            return Err(DENIED);
        }
        Self::open_scoped(path, scope).map(Some)
    }
    #[cfg(test)]
    fn open(path: PathBuf) -> Result<Self> {
        Self::open_scoped(path, Scope::Skills)
    }
    fn open_scoped(path: PathBuf, scope: Scope) -> Result<Self> {
        if !path.is_absolute() || path.canonicalize()?.as_os_str() != path.as_os_str() {
            return Err(DENIED);
        }
        let pin = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY | libc::O_CLOEXEC)
            .open(&path)?;
        let result = Self { path, pin, scope };
        result.verify()?;
        if fs::read_dir(&result.path)?.next().is_some() {
            return Err(DENIED);
        }
        result.verify()?;
        Ok(result)
    }
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
    fn verify(&self) -> Result<()> {
        let held = self.pin.metadata()?;
        let now = fs::symlink_metadata(&self.path)?;
        if !directory(&held)
            || !directory(&now)
            || id(&held) != id(&now)
            || self.path.canonicalize()?.as_os_str() != self.path.as_os_str()
        {
            return Err(DENIED);
        }
        Ok(())
    }
}
pub(crate) struct Bridge {
    dir: TrustDirectory,
    token: String,
    raw: Vec<u8>,
    socket_id: Option<(u64, u64)>,
    cap_id: Option<(u64, u64)>,
    retired: AtomicBool,
}
impl Bridge {
    pub(crate) fn bind(dir: TrustDirectory) -> Result<(Arc<Self>, UnixListener)> {
        let mut random = [0; 32];
        getrandom::getrandom(&mut random)
            .map_err(|_| Error::State("Skills capability unavailable"))?;
        let token = crate::hex(&random);
        let raw =
            serde_json::to_vec(&json!({"version":1,"token":token})).map_err(|_| Error::Invalid)?;
        let mut bridge = Self {
            dir,
            token,
            raw,
            socket_id: None,
            cap_id: None,
            retired: AtomicBool::new(false),
        };
        bridge.dir.verify()?;
        let path = bridge.dir.path.join(bridge.dir.scope.socket());
        let listener = StdListener::bind(&path)?;
        let m = fs::symlink_metadata(&path)?;
        if !m.file_type().is_socket() || m.uid() != unsafe { libc::geteuid() } {
            return Err(DENIED);
        }
        bridge.socket_id = Some(id(&m));
        bridge.dir.verify()?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        let path = bridge.dir.path.join(bridge.dir.scope.capability());
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&path)?;
        let m = file.metadata()?;
        bridge.cap_id = Some(id(&m));
        if !capability(&m) {
            return Err(DENIED);
        }
        file.write_all(&bridge.raw)?;
        file.sync_all()?;
        bridge.dir.pin.sync_all()?;
        bridge.verify()?;
        listener.set_nonblocking(true)?;
        Ok((Arc::new(bridge), UnixListener::from_std(listener)?))
    }
    fn verify(&self) -> Result<()> {
        if self.retired.load(Ordering::Acquire) {
            return Err(DENIED);
        }
        self.dir.verify()?;
        let m = fs::symlink_metadata(self.dir.path.join(self.dir.scope.socket()))?;
        if !socket(&m) || Some(id(&m)) != self.socket_id {
            return Err(DENIED);
        }
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(self.dir.path.join(self.dir.scope.capability()))?;
        let before = file.metadata()?;
        if !capability(&before) || Some(id(&before)) != self.cap_id {
            return Err(DENIED);
        }
        let mut raw = Vec::new();
        (&file).take(257).read_to_end(&mut raw)?;
        let after = fs::symlink_metadata(self.dir.path.join(self.dir.scope.capability()))?;
        if !capability(&after) || Some(id(&after)) != self.cap_id || raw != self.raw {
            return Err(DENIED);
        }
        self.dir.verify()?;
        Ok(())
    }
    pub(crate) fn authorize(&self, supplied: &[u8], peer_uid: u32) -> Result<SkillsPermit> {
        if self.dir.scope != Scope::Skills {
            return Err(DENIED);
        }
        self.authenticate(supplied, peer_uid)?;
        Ok(SkillsPermit(()))
    }
    pub(crate) fn authorize_mcp(&self, supplied: &[u8], peer_uid: u32) -> Result<McpPermit> {
        if self.dir.scope != Scope::Mcp {
            return Err(DENIED);
        }
        self.authenticate(supplied, peer_uid)?;
        Ok(McpPermit(()))
    }
    pub(crate) fn authorize_dispatch(&self,supplied:&[u8],peer_uid:u32)->Result<DispatchPermit> {
        if self.dir.scope!=Scope::Dispatch { return Err(DENIED); }
        self.authenticate(supplied,peer_uid)?;Ok(DispatchPermit(()))
    }
    pub(crate) fn authorize_shell_proposal(&self,supplied:&[u8],peer_uid:u32)->Result<ShellProposalPermit> {
        if self.dir.scope!=Scope::ShellProposal { return Err(DENIED); }
        self.authenticate(supplied,peer_uid)?;Ok(ShellProposalPermit(()))
    }
    fn authenticate(&self, supplied: &[u8], peer_uid: u32) -> Result<()> {
        if peer_uid != unsafe { libc::geteuid() }
            || supplied.len() != 64
            || !bool::from(self.token.as_bytes().ct_eq(supplied))
        {
            return Err(DENIED);
        }
        self.verify()?;
        Ok(())
    }
    // Existing requests may complete but retirement immediately denies new permits.
    pub(crate) fn retire(&self) {
        self.retired.store(true, Ordering::Release);
    }
}
impl Drop for Bridge {
    fn drop(&mut self) {
        self.retire();
        if self.dir.verify().is_err() {
            return;
        }
        for (leaf, expected) in [
            (self.dir.scope.capability(), self.cap_id),
            (self.dir.scope.socket(), self.socket_id),
        ] {
            if let Some(expected) = expected {
                let p = self.dir.path.join(leaf);
                if self.dir.verify().is_ok()
                    && fs::symlink_metadata(&p).is_ok_and(|m| id(&m) == expected)
                {
                    let _ = fs::remove_file(p);
                }
            }
        }
        let _ = self.dir.pin.sync_all();
    }
}

pub(crate) fn parse(raw: &[u8]) -> Result<SkillOperation> {
    serde_json::from_value(crate::strict_json::parse(raw).map_err(|_| Error::Invalid)?)
        .map_err(|_| Error::Invalid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{owner::clean_catalog::CleanSkills, state::StateRoot};
    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            let mut n = [0; 16];
            getrandom::getrandom(&mut n).unwrap();
            let temp = Path::new("/tmp")
                .canonicalize()
                .unwrap()
                .join(format!("lyra-skills-bridge-test-{}", crate::hex(&n)));
            let mkdir = |p: &Path| {
                use std::os::unix::fs::DirBuilderExt;
                fs::DirBuilder::new().mode(0o700).create(p).unwrap();
            };
            mkdir(&temp);
            for leaf in ["trust", "state", "home", "protected"] {
                mkdir(&temp.join(leaf));
            }
            Self(temp)
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }
    fn permit(bridge: &Bridge) -> SkillsPermit {
        bridge
            .authorize(bridge.token.as_bytes(), unsafe { libc::geteuid() })
            .unwrap()
    }
    #[tokio::test]
    async fn shell_proposal_permit_is_separate_and_retired() {
        let t=Temp::new();
        let path=t.0.join("trust");
        let (bridge,listener)=Bridge::bind(TrustDirectory::open_scoped(path.clone(),Scope::ShellProposal).unwrap()).unwrap();
        let uid=unsafe{libc::geteuid()};
        assert!(bridge.authorize_shell_proposal(bridge.token.as_bytes(),uid).is_ok());
        assert!(bridge.authorize_shell_proposal(bridge.token.as_bytes(),uid.wrapping_add(1)).is_err());
        assert!(bridge.authorize_shell_proposal(b"wrong",uid).is_err());
        assert!(bridge.authorize_dispatch(bridge.token.as_bytes(),uid).is_err());
        assert!(bridge.authorize_mcp(bridge.token.as_bytes(),uid).is_err());
        assert!(bridge.authorize(bridge.token.as_bytes(),uid).is_err());
        bridge.retire();
        assert!(bridge.authorize_shell_proposal(bridge.token.as_bytes(),uid).is_err());
        drop(bridge);drop(listener);
        assert!(fs::read_dir(path).unwrap().next().is_none());
    }
    #[tokio::test]
    async fn bridge_skills_permissions_and_retirement() {
        let t = Temp::new();
        let path = t.0.join("trust");
        let (bridge, listener) = Bridge::bind(TrustDirectory::open(path.clone()).unwrap()).unwrap();
        assert_eq!(
            fs::symlink_metadata(path.join(SOCKET)).unwrap().mode() & 0o7777,
            0o600
        );
        assert!(capability(
            &fs::symlink_metadata(path.join(CAPABILITY)).unwrap()
        ));
        let stream = tokio::net::UnixStream::connect(path.join(SOCKET))
            .await
            .unwrap();
        let (peer, _) = listener.accept().await.unwrap();
        let uid = peer.peer_cred().unwrap().uid();
        assert!(bridge.authorize(bridge.token.as_bytes(), uid).is_ok());
        assert!(bridge.authorize(b"wrong", uid).is_err());
        assert!(bridge
            .authorize(bridge.token.as_bytes(), uid.wrapping_add(1))
            .is_err());
        assert!(TrustDirectory::open(path.clone()).is_err());
        bridge.retire();
        assert!(bridge.authorize(bridge.token.as_bytes(), uid).is_err());
        let old = bridge.token.clone();
        drop(bridge);
        drop(listener);
        drop(peer);
        drop(stream);
        assert!(fs::read_dir(&path).unwrap().next().is_none());
        let (second, _) = Bridge::bind(TrustDirectory::open(path).unwrap()).unwrap();
        assert_ne!(second.token, old);
        assert!(second.authorize(old.as_bytes(), uid).is_err());
    }
    #[tokio::test]
    async fn bridge_skills_strict_crud() {
        let t = Temp::new();
        let path = t.0.join("trust");
        let (bridge, _) = Bridge::bind(TrustDirectory::open(path).unwrap()).unwrap();
        let root = Arc::new(
            StateRoot::open(
                &t.0.join("state"),
                &t.0.join("protected"),
                &t.0.join("home"),
            )
            .unwrap(),
        );
        let skills = CleanSkills::new(root, t.0.join("home"), t.0.join("protected")).unwrap();
        let run = |request: Value| {
            skills
                .bridge_operation(
                    parse(&serde_json::to_vec(&request).unwrap()).unwrap(),
                    permit(&bridge),
                )
                .unwrap()
                .finish()
                .unwrap()
        };
        let name = "example";
        run(
            json!({"op":"save","skill":{"id":name,"name":"Example","description":"Example skill","body":"First"}}),
        );
        assert!(run(json!({"op":"catalog"})).to_string().contains(name));
        run(json!({"op":"set-enabled","id":name,"enabled":true}));
        run(json!({"op":"remove","id":name}));
        assert!(!run(json!({"op":"catalog"})).to_string().contains(name));
        for raw in [
            r#"{"op":"import","path":"/tmp"}"#,
            r#"{"op":"catalog","extra":true}"#,
            r#"{"op":"catalog","op":"remove"}"#,
            r#"{"op":"shell"}"#,
        ] {
            assert!(parse(raw.as_bytes()).is_err());
        }
    }
    #[tokio::test]
    async fn bridge_skills_rejects_replaced_leaf_without_deleting_it() {
        let t = Temp::new();
        let path = t.0.join("trust");
        let (bridge, _) = Bridge::bind(TrustDirectory::open(path.clone()).unwrap()).unwrap();
        let credential = path.join(CAPABILITY);
        fs::rename(&credential, path.join("old")).unwrap();
        fs::write(&credential, &bridge.raw).unwrap();
        fs::set_permissions(&credential, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(bridge
            .authorize(bridge.token.as_bytes(), unsafe { libc::geteuid() })
            .is_err());
        drop(bridge);
        assert!(credential.exists());
    }
    #[tokio::test]
    async fn bridge_skills_fake_picker_import_and_receipt() {
        use crate::desktop_authority::folder_picker::SkillSelection;
        let t = Temp::new();
        let (bridge, _) = Bridge::bind(TrustDirectory::open(t.0.join("trust")).unwrap()).unwrap();
        let root = Arc::new(
            StateRoot::open(
                &t.0.join("state"),
                &t.0.join("protected"),
                &t.0.join("home"),
            )
            .unwrap(),
        );
        let skills = CleanSkills::new(root, t.0.join("home"), t.0.join("protected")).unwrap();
        let package = t.0.join("example");
        fs::create_dir(&package).unwrap();
        fs::write(package.join("SKILL.md"), b"# Example").unwrap();
        let make = || {
            SkillSelection::synthetic_reply(
                format!("{}/!", package.display()),
                SkillSourceKind::Directory,
            )
            .unwrap()
        };
        let receipt = skills
            .bridge_import(make(), permit(&bridge))
            .unwrap()
            .finish()
            .unwrap();
        assert_eq!(receipt.as_object().unwrap().len(), 1);
        assert!(receipt["importJob"]["id"].as_str().is_some());
        assert!(!receipt.to_string().contains(package.to_str().unwrap()));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while skills.pending().unwrap() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let status = skills
            .bridge_operation(
                SkillOperation::ImportStatus {
                    id: receipt["importJob"]["id"].as_str().unwrap().to_owned(),
                },
                permit(&bridge),
            )
            .unwrap()
            .finish()
            .unwrap();
        assert_eq!(status["importJob"]["state"], "complete");
        assert!(!status.to_string().contains(package.to_str().unwrap()));
        let candidate = make();
        fs::rename(&package, t.0.join("old-example")).unwrap();
        fs::create_dir(&package).unwrap();
        assert!(skills.bridge_import(candidate, permit(&bridge)).is_err());
    }
    #[test]
    fn bridge_skills_pick_request_is_exact() {
        for raw in [
            r#"{"op":"pick-import","kind":"directory"}"#,
            r#"{"op":"pick-import","kind":"zip"}"#,
        ] {
            assert!(matches!(
                parse(raw.as_bytes()),
                Ok(SkillOperation::PickImport { .. })
            ));
        }
        for raw in [
            r#"{"op":"pick-import","kind":"folder"}"#,
            r#"{"op":"pick-import","kind":"directory","path":"/tmp"}"#,
            r#"{"op":"pick-import","kind":"zip","main":"SKILL.md"}"#,
            r#"{"op":"pick-import","kind":"zip","kind":"directory"}"#,
        ] {
            assert!(parse(raw.as_bytes()).is_err());
        }
    }
    #[tokio::test]
    async fn mcp_catalog_bridge_scope_is_opt_in_and_separate() {
        let t = Temp::new();
        assert!(TrustDirectory::from_optional_path(
            Scope::Mcp,
            None,
            &t.0.join("state"),
            &t.0.join("home"),
            &t.0.join("home"),
            &t.0.join("protected")
        )
        .unwrap()
        .is_none());
        let m = t.0.join("mcp");
        {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new().mode(0o700).create(&m).unwrap();
        }
        let (skills, _) = Bridge::bind(TrustDirectory::open(t.0.join("trust")).unwrap()).unwrap();
        let (mcp, listener) =
            Bridge::bind(TrustDirectory::open_scoped(m.clone(), Scope::Mcp).unwrap()).unwrap();
        assert!(
            m.join("mcp.sock").is_file()
                || socket(&fs::symlink_metadata(m.join("mcp.sock")).unwrap())
        );
        assert!(capability(
            &fs::symlink_metadata(m.join("mcp-capability.json")).unwrap()
        ));
        assert!(!m.join("skills.sock").exists());
        let stream = tokio::net::UnixStream::connect(m.join("mcp.sock"))
            .await
            .unwrap();
        let (peer, _) = listener.accept().await.unwrap();
        let uid = peer.peer_cred().unwrap().uid();
        assert!(mcp.authorize_mcp(mcp.token.as_bytes(), uid).is_ok());
        assert!(mcp.authorize(mcp.token.as_bytes(), uid).is_err());
        assert!(skills.authorize_mcp(skills.token.as_bytes(), uid).is_err());
        assert!(mcp.authorize_mcp(skills.token.as_bytes(), uid).is_err());
        mcp.retire();
        assert!(mcp.authorize_mcp(mcp.token.as_bytes(), uid).is_err());
        drop(stream);
        drop(peer);
        drop(listener);
        drop(mcp);
        assert!(fs::read_dir(m).unwrap().next().is_none());
    }
    #[test]
    fn mcp_catalog_bridge_wire_denies_invocation_paths_and_grants() {
        for raw in [
            r#"{"op":"catalog"}"#,
            r#"{"op":"pick-register","expected_revision":0}"#,
            r#"{"op":"set-enabled","expected_revision":1,"server":"a","enabled":true}"#,
            r#"{"op":"remove","expected_revision":2,"server":"a"}"#,
            r#"{"op":"revoke-tool","expected_revision":3,"server":"a","tool":"b"}"#,
        ] {
            assert!(parse_mcp(raw.as_bytes()).is_ok());
        }
        for raw in [
            r#"{"op":"invoke","server":"a","tool":"b"}"#,
            r#"{"op":"register","path":"/tmp/a.json"}"#,
            r#"{"op":"pick-register","expected_revision":0,"path":"/tmp/a.json"}"#,
            r#"{"op":"pick-register"}"#,
            r#"{"op":"grant-tool","expected_revision":1,"server":"a","tool":"b"}"#,
            r#"{"op":"catalog","server":"a"}"#,
            r#"{"op":"set-enabled","expected_revision":1,"expected_revision":0,"server":"a","enabled":true}"#,
        ] {
            assert!(parse_mcp(raw.as_bytes()).is_err());
        }
    }
}
