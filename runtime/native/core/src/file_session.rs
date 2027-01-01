//! Owning ordinary local file channel in the existing native catalog/worker.
//! The VM owner pins the exact generation, catalog and admission before
//! resuming QEMU. The worker runs without any controller callbacks.
use super::*;
use crate::share::ordinary_file::OrdinaryMount;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

const BAD_RESOURCE: i32 = -7;
const BROKEN: &str = "Канал файлов VM закрылся";
struct Pin {
    short: PathBuf,
    physical: PathBuf,
    identity: (u64, u64),
}
impl Pin {
    fn new(raw: &Path) -> io::Result<Self> {
        let leaf = raw
            .file_name()
            .and_then(OsStr::to_str)
            .ok_or_else(invalid)?;
        let suffix = leaf.strip_prefix("lyra-qc-").ok_or_else(invalid)?;
        if raw.parent() != Some(Path::new("/tmp"))
            || suffix.len() != 24
            || !suffix
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(invalid());
        }
        let physical = Path::new("/tmp").canonicalize()?.join(leaf);
        let identity = private_dir(&physical)?;
        let pin = Self {
            short: raw.to_owned(),
            physical,
            identity,
        };
        pin.verify()?;
        Ok(pin)
    }
    fn verify(&self) -> io::Result<()> {
        if self.short.canonicalize()? != self.physical
            || private_dir(&self.physical)? != self.identity
            || fs::symlink_metadata(&self.physical)?.mode() & 0o7777 != 0o700
        {
            return Err(denied());
        }
        Ok(())
    }
    fn check(&self, path: &Path) -> io::Result<()> {
        self.verify()?;
        if path != self.short.join("files.sock") {
            return Err(denied());
        }
        Ok(())
    }
}
struct Lifetime {
    worker: Option<FileWorker>,
    skill: Option<Box<SkillMount>>,
    attempted: bool,
    uncertain: bool,
    released: bool,
}
pub struct FileSession {
    catalog: MountCatalog,
    username: String,
    generation: u64,
    pin: Option<Pin>,
    pid: AtomicU32,
    lifetime: Mutex<Lifetime>,
    problem: Mutex<Option<String>>,
    closed: AtomicBool,
    skill_present: AtomicBool,
    live_catalog: bool,
}
impl FileSession {
    fn new(username: String, reserve_skill: bool, generation: u64, pin: Option<Pin>) -> Self {
        Self {
            catalog: MountCatalog::new_owned(reserve_skill),
            username,
            generation,
            pin,
            pid: AtomicU32::new(0),
            lifetime: Mutex::new(Lifetime {
                worker: None,
                skill: None,
                attempted: false,
                uncertain: false,
                released: false,
            }),
            problem: Mutex::new(None),
            closed: AtomicBool::new(false),
            skill_present: AtomicBool::new(false),
            live_catalog: false,
        }
    }
    fn set_problem(&self, value: &str) -> bool {
        if value.is_empty() || value.len() > 1024 {
            return false;
        }
        self.problem.lock().is_ok_and(|mut p| {
            if p.is_none() {
                *p = Some(value.to_owned());
            }
            true
        })
    }
    pub(super) unsafe fn catalog_packet(
        &self,
        reset: bool,
        skill: *mut SkillMount,
    ) -> Option<Vec<u8>> {
        if reset && !self.reset_resources(skill) {
            let _ = self.set_problem(BROKEN);
            return None;
        }
        let plain = self.catalog.manifest(&self.username)?;
        if !self.live_catalog {
            return Some(plain);
        }
        let mut marked = b"{\"ordinary_live\":true,".to_vec();
        marked.extend_from_slice(plain.strip_prefix(b"{")?);
        (marked.len() <= wire::LIMIT).then_some(marked)
    }
    pub(super) fn live_catalog(&self) -> bool {
        self.live_catalog
    }
    pub(super) unsafe fn exited(&self, skill: *mut SkillMount) {
        let _ = self.set_problem(BROKEN);
        let _ = self.reset_resources(skill);
    }
    unsafe fn reset_resources(&self, skill: *mut SkillMount) -> bool {
        let ok = self.catalog.reset_owned();
        if let Some(skill) = skill.as_mut() {
            skill.reset();
        }
        ok
    }
    fn scope(&self, life: &mut Lifetime) -> Scope {
        Scope {
            catalog: &self.catalog as *const MountCatalog as usize,
            skill: life
                .skill
                .as_deref_mut()
                .map_or(0, |s| s as *mut SkillMount as usize),
            callback: None,
            session: self as *const Self as usize,
        }
    }
    fn start(
        &self,
        path: Option<&Path>,
        fd: Option<i32>,
        pid: u32,
        generation: u64,
    ) -> io::Result<()> {
        if generation != self.generation
            || (generation == 0 && pid != 0)
            || (generation != 0 && (pid == 0 || path.is_none() || fd.is_some()))
        {
            return Err(denied());
        }
        let mut life = self.lifetime.lock().map_err(|_| denied())?;
        if life.attempted || life.released || life.uncertain || self.closed.load(Ordering::Acquire)
        {
            return Err(denied());
        }
        // Consume once before any effect. A failed start never silently
        // selects the old callback transport or opens another generation.
        life.attempted = true;
        if self.catalog.requires_skill() != life.skill.is_some() {
            return Err(denied());
        }
        let stream = match (path, fd) {
            (Some(path), None) => {
                if let Some(pin) = &self.pin {
                    pin.check(path)?;
                }
                let stream = connect(path, pid)?;
                if let Some(pin) = &self.pin {
                    pin.check(path)?;
                }
                stream
            }
            (None, Some(fd)) if generation == 0 && pid == 0 => adopt(fd)?,
            _ => return Err(invalid()),
        };
        let scope = self.scope(&mut life);
        let worker = FileWorker::start(stream, scope)?;
        self.pid.store(pid, Ordering::Release);
        life.worker = Some(worker);
        Ok(())
    }
    unsafe fn append(
        &self,
        key: [u8; 16],
        name: &str,
        raw: &[u8],
        mount: *mut OrdinaryMount,
    ) -> i32 {
        let Ok(life) = self.lifetime.lock() else {
            return BAD_RESOURCE;
        };
        if life.released
            || life.uncertain
            || self.closed.load(Ordering::Acquire)
            || (life.attempted && !life.worker.as_ref().is_some_and(FileWorker::alive))
            || self.problem.lock().map_or(true, |p| p.is_some())
        {
            return BAD_RESOURCE;
        }
        self.catalog.append_owned(key, name, raw, mount)
    }
    unsafe fn append_skill(&self, skill: *mut SkillMount) -> i32 {
        let Ok(mut life) = self.lifetime.lock() else {
            return BAD_RESOURCE;
        };
        if skill.is_null()
            || life.skill.is_some()
            || life.attempted
            || life.released
            || life.uncertain
            || self.closed.load(Ordering::Acquire)
        {
            return BAD_RESOURCE;
        }
        let slot = self.catalog.append_owned_skill();
        if slot >= 0 {
            life.skill = Some(Box::from_raw(skill));
            self.skill_present.store(true, Ordering::Release);
        }
        slot
    }
    fn alive(&self) -> bool {
        self.lifetime.lock().map_or(true, |life| {
            life.worker.as_ref().is_some_and(FileWorker::alive)
        })
    }
    fn observe(&self) -> Option<Vec<u8>> {
        let closed = self.closed.load(Ordering::Acquire);
        let problem = self.problem.lock().ok()?.clone();
        let rows = if closed || problem.is_some() {
            vec![]
        } else {
            self.catalog.owned_rows()?
        };
        serde_json::to_vec(&serde_json::json!({"generation":self.generation,"pid":self.pid.load(Ordering::Acquire),
            "present":true,"closed":closed,"problem":problem,"skill":self.skill_present.load(Ordering::Acquire),
            "rows":rows})).ok()
    }
    unsafe fn close(&self, ms: u64) -> i32 {
        let Ok(mut life) = self.lifetime.lock() else {
            return -1;
        };
        if life.uncertain {
            return -1;
        }
        if life.released {
            return 1;
        }
        self.closed.store(true, Ordering::Release);
        if let Some(worker) = life.worker.as_ref() {
            worker.stop();
            let result = worker.wait(ms);
            if result != 1 {
                life.uncertain = true;
                return result;
            }
        }
        // Only a confirmed join can reset/drop native resources. Never
        // hold the catalog mutex across an opaque RELEASE callback.
        let skill = life
            .skill
            .as_deref_mut()
            .map_or(ptr::null_mut(), |s| s as *mut SkillMount);
        if !self.reset_resources(skill) || !self.catalog.drop_owned() {
            life.uncertain = true;
            return -1;
        }
        life.worker = None;
        life.skill = None;
        life.released = true;
        1
    }
}
/// A single, generation-pinned ordinary transport for the native owner.
pub struct OwnerFileSession {
    session: Box<FileSession>,
}
impl OwnerFileSession {
    /// Validate the same uid and exact unreaped QEMU peer for both sockets.
    /// The caller retains its private directory descriptor through teardown.
    pub fn console(
        directory: &Path,
        pid: u32,
    ) -> io::Result<crate::console_session::ConsoleSession> {
        let pin = Pin::new(directory)?;
        let path = directory.join("serial.sock");
        let identity = socket_id(&path)?;
        let console = crate::console_session::ConsoleSession::connect_checked(
            &path,
            Duration::from_secs(5),
            |socket| exact_peer(socket, pid),
        )?;
        pin.verify()?;
        if socket_id(&path)? != identity {
            return Err(denied());
        }
        Ok(console)
    }
    pub fn new(
        spec: crate::skill_view::SkillMountSpec,
        username: String,
        generation: u64,
        directory: &Path,
    ) -> io::Result<Self> {
        use crate::skill_view::{NativeRegistrySource, SkillView};
        if generation == 0 || username.is_empty() || username.len() > 256 || username.contains('\0')
        {
            return Err(invalid());
        }
        let pin = Pin::new(directory)?;
        // Exactly the same native ordinary skill source as the existing
        // lyra_skill_mount_new adapter, not the fixture skill source.
        let source = NativeRegistrySource::new(&spec)?;
        let mount = Box::new(SkillMount::new(SkillView::for_ordinary_mount(
            spec,
            Box::new(source),
        )?));
        let session = Box::new(FileSession::new(username, true, generation, Some(pin)));
        let mount = Box::into_raw(mount);
        if unsafe { session.append_skill(mount) } < 0 {
            unsafe {
                drop(Box::from_raw(mount));
            }
            return Err(invalid());
        }
        Ok(Self { session })
    }
    /// Clean ordinary project/skill resource. No compatibility callback
    /// address, policy selector or path translation is received. Existing
    /// native share guards, handles, mutations, file worker and manifest
    /// remain the same production implementation.
    pub fn new_plain(
        generation: u64,
        directory: &Path,
        home: &Path,
        rows: &[serde_json::Value],
        skill: Option<crate::skill_view::SkillMountSpec>,
    ) -> io::Result<Self> {
        Self::new_plain_inner(generation, directory, home, rows, skill, false)
    }
    /// Explicit protocol opt-in, not used by the normal owner yet. An old
    /// relay rejects this marker. The caller must independently verify a
    /// compatible guest build before selecting this constructor.
    pub fn new_live_plain(
        generation: u64,
        directory: &Path,
        home: &Path,
        rows: &[serde_json::Value],
        skill: Option<crate::skill_view::SkillMountSpec>,
    ) -> io::Result<Self> {
        Self::new_plain_inner(generation, directory, home, rows, skill, true)
    }
    fn new_plain_inner(
        generation: u64,
        directory: &Path,
        home: &Path,
        rows: &[serde_json::Value],
        skill: Option<crate::skill_view::SkillMountSpec>,
        live_catalog: bool,
    ) -> io::Result<Self> {
        if generation == 0
            || (!live_catalog && rows.len() + usize::from(skill.is_some()) == 0)
            || rows.len() + usize::from(skill.is_some()) > 128
        {
            return Err(invalid());
        }
        if live_catalog {
            let mut roots = Vec::new();
            for row in rows {
                let root = Path::new(row["path"].as_str().ok_or_else(invalid)?);
                if !root.is_absolute()
                    || root.canonicalize()? != root
                    || roots
                        .iter()
                        .any(|other: &&Path| other.starts_with(root) || root.starts_with(other))
                {
                    return Err(invalid());
                }
                roots.push(root);
            }
        }
        let mut session = FileSession::new(
            "ubuntu".into(),
            skill.is_some(),
            generation,
            Some(Pin::new(directory)?),
        );
        session.live_catalog = live_catalog;
        let result = Self {
            session: Box::new(session),
        };
        for row in rows {
            let key = row["key"].as_str().ok_or_else(invalid)?;
            let name = Path::new(row["path"].as_str().ok_or_else(invalid)?)
                .file_name()
                .and_then(OsStr::to_str)
                .ok_or_else(invalid)?;
            let key = key.as_bytes().try_into().map_err(|_| invalid())?;
            if live_catalog && key == *b"0000000000000001" {
                return Err(invalid());
            }
            let raw = serde_json::to_vec(row).map_err(|_| invalid())?;
            let mount = Box::into_raw(crate::share::owner_plain_mount(row, home)?);
            if unsafe { result.session.append(key, name, &raw, mount) } < 0 {
                unsafe {
                    drop(Box::from_raw(mount));
                }
                return Err(denied());
            }
        }
        if let Some(spec) = skill {
            use crate::skill_view::{NativeRegistrySource, SkillView};
            let source = NativeRegistrySource::new(&spec)?;
            let mount = Box::into_raw(Box::new(SkillMount::new(SkillView::for_ordinary_mount(
                spec,
                Box::new(source),
            )?)));
            if unsafe { result.session.append_skill(mount) } < 0 {
                unsafe {
                    drop(Box::from_raw(mount));
                }
                return Err(denied());
            }
        }
        Ok(result)
    }
    pub fn connect(&self, generation: u64, pid: u32) -> io::Result<()> {
        let path = self
            .session
            .pin
            .as_ref()
            .ok_or_else(denied)?
            .short
            .join("files.sock");
        self.session.start(Some(&path), None, pid, generation)
    }
    /// Staged host integration primitive: mutates the active file grant.
    /// The authenticated owner must validate the live grant/index and
    /// persist the exact policy as part of its enclosing transaction.
    /// No guest packet invokes this. Existing mappings cannot be rebound
    /// in this generation; retired keys are permanent tombstones.
    pub fn replace_plain_mounts(
        &self,
        generation: u64,
        home: &Path,
        expected: &[serde_json::Value],
        desired: &[serde_json::Value],
    ) -> io::Result<()> {
        self.change_plain_mounts(generation,home,expected,desired,true)
    }
    pub fn live_mounts_enabled(&self)->bool { self.session.live_catalog && self.ready() }
    /// Validate a proposed replacement with the same checks, without changing
    /// file authority or publishing a guest catalog. The caller must repeat
    /// checks on commit; this does not reserve a grant.
    pub fn preflight_plain_mounts(&self,generation:u64,home:&Path,expected:&[serde_json::Value],desired:&[serde_json::Value])->io::Result<()> {
        self.change_plain_mounts(generation,home,expected,desired,false)
    }
    fn change_plain_mounts(&self,generation:u64,home:&Path,expected:&[serde_json::Value],desired:&[serde_json::Value],apply:bool)->io::Result<()> {
        if generation == 0 || generation != self.session.generation || !self.session.live_catalog {
            return Err(denied());
        }
        let life = self.session.lifetime.lock().map_err(|_| denied())?;
        if !life.attempted
            || life.released
            || life.uncertain
            || self.session.closed.load(Ordering::Acquire)
            || !life.worker.as_ref().is_some_and(FileWorker::alive)
            || self.session.problem.lock().map_or(true, |p| p.is_some())
        {
            return Err(denied());
        }
        self.session.pin.as_ref().ok_or_else(denied)?.verify()?;
        unsafe { self.session.catalog.replace_owned(home, expected, desired,apply) }
    }
    pub fn observation(&self) -> io::Result<Vec<u8>> {
        self.session.observe().ok_or_else(denied)
    }
    pub fn mark_problem(&self, value: &str) -> bool {
        self.session.set_problem(value)
    }
    pub fn ready(&self) -> bool {
        self.session.pid.load(Ordering::Acquire) != 0
            && !self.session.closed.load(Ordering::Acquire)
            && self
                .session
                .problem
                .lock()
                .is_ok_and(|problem| problem.is_none())
            && self.session.alive()
    }
    pub fn closed(&self) -> bool {
        self.session
            .lifetime
            .lock()
            .is_ok_and(|life| life.released && !life.uncertain)
    }
    /// The Registry's synchronous private RPC has a 15s ceiling. The
    /// skill-only worker has no Python callback/reentrancy and a bounded
    /// native read path, so stop/join at most 10s; uncertainty retains fence.
    pub fn close(&self) -> io::Result<()> {
        if unsafe { self.session.close(10_000) } == 1 {
            Ok(())
        } else {
            Err(denied())
        }
    }
}
impl Drop for OwnerFileSession {
    fn drop(&mut self) {
        if !self.closed() && self.close().is_err() {
            // Never drop a live worker's borrowed session. Supervisor owns
            // exact process group recovery on uncertain native exit.
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::share::ordinary_file::lyra_ordinary_mount_drop;
    use crate::share::ordinary_file::tests::scratch_mount_named;
    use std::{
        io::{Read, Write},
        os::unix::{fs::PermissionsExt, net::UnixListener},
        sync::atomic::AtomicBool,
    };
    fn row(path: &Path, key: &str, writable: bool) -> serde_json::Value {
        let m = fs::metadata(path).unwrap();
        serde_json::json!({"key":key,"path":path.to_str().unwrap(),"device":m.dev(),"inode":m.ino(),
            "mode":if writable{"read-write"}else{"read-only"},"filters":{"gitignore":false,"lyraignore":false,"private":true}})
    }
    fn exchange(peer: &mut UnixStream, key: &[u8; 16], body: &[u8]) -> Vec<u8> {
        peer.write_all(key).unwrap();
        peer.write_all(&(body.len() as u32).to_le_bytes()).unwrap();
        peer.write_all(body).unwrap();
        let mut len = [0u8; 4];
        peer.read_exact(&mut len).unwrap();
        let mut response = vec![0; u32::from_le_bytes(len) as usize];
        peer.read_exact(&mut response).unwrap();
        response
    }
    fn request(op: u32, node: u64, body: &[u8]) -> Vec<u8> {
        let mut p = vec![0u8; 40 + body.len()];
        let n = p.len() as u32;
        p[..4].copy_from_slice(&n.to_le_bytes());
        p[4..8].copy_from_slice(&op.to_le_bytes());
        p[8..16].copy_from_slice(&13u64.to_le_bytes());
        p[16..24].copy_from_slice(&node.to_le_bytes());
        p[40..].copy_from_slice(body);
        p
    }
    #[test]
    fn native_session_append_manifest_observe_and_join() {
        unsafe {
            let (scratch, engine) = scratch_mount_named(ptr::null_mut(), true, "project");
            let (other, second) = scratch_mount_named(ptr::null_mut(), false, "second");
            let key = *b"aaaaaaaaaaaaaaaa";
            let k2 = *b"bbbbbbbbbbbbbbbb";
            let a = row(&scratch.0.join("project"), "aaaaaaaaaaaaaaaa", true);
            let b = row(&other.0.join("second"), "bbbbbbbbbbbbbbbb", false);
            let s = OwnerFileSession {
                session: Box::new(FileSession::new("dev".into(), false, 0, None)),
            };
            let sref = &s.session;
            let mut forged = a.clone();
            forged["inode"] = serde_json::json!(0);
            assert!(
                sref.append(
                    key,
                    "project",
                    &serde_json::to_vec(&forged).unwrap(),
                    engine
                ) < 0
            );
            assert_eq!(
                sref.append(key, "project", &serde_json::to_vec(&a).unwrap(), engine),
                0
            );
            let (host, mut peer) = UnixStream::pair().unwrap();
            peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            s.session.start(None, Some(host.as_raw_fd()), 0, 0).unwrap();
            drop(host);
            assert_eq!(exchange(&mut peer,&[0;16],b""),b"{\"username\": \"dev\", \"shares\": [{\"key\": \"aaaaaaaaaaaaaaaa\", \"name\": \"project\", \"writable\": true}]}");
            let r = exchange(&mut peer, &key, &request(1, 1, b"file\0"));
            assert_eq!(i32::from_le_bytes(r[4..8].try_into().unwrap()), 0);
            assert_eq!(
                sref.append(k2, "second", &serde_json::to_vec(&b).unwrap(), second),
                1
            );
            let refresh = exchange(&mut peer, &[0; 16], b"\x01");
            let m: serde_json::Value = serde_json::from_slice(&refresh).unwrap();
            assert_eq!(m["shares"].as_array().unwrap().len(), 2);
            let snapshot: serde_json::Value =
                serde_json::from_slice(&sref.observe().unwrap()).unwrap();
            assert_eq!(snapshot["rows"], serde_json::json!([a, b]));
            assert_eq!(snapshot["generation"], 0);
            assert!(!s.closed());
            assert_eq!(sref.close(2000), 1);
            let snapshot: serde_json::Value =
                serde_json::from_slice(&sref.observe().unwrap()).unwrap();
            assert_eq!(snapshot["closed"], true);
            assert_eq!(snapshot["rows"], serde_json::json!([]));
            assert!(s.closed());
        }
    }
    struct PrivateDir(PathBuf);
    impl Drop for PrivateDir {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }
    fn private_generation() -> PrivateDir {
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let leaf = format!(
            "lyra-qc-{:024x}",
            (n ^ u128::from(std::process::id())) & ((1u128 << 96) - 1)
        );
        let path = Path::new("/tmp").join(leaf);
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        PrivateDir(path)
    }
    #[test]
    fn clean_owner_pinned_projects_and_serial() {
        let transport = private_generation();
        let home = private_generation();
        let root = home.0.canonicalize().unwrap();
        let (rw, ro) = (root.join("rw"), root.join("ro"));
        for path in [&rw, &ro] {
            fs::create_dir(path).unwrap();
            fs::write(path.join("file"), b"plain").unwrap();
            fs::write(path.join(".env"), b"private").unwrap();
            fs::create_dir(path.join("nested")).unwrap();
            fs::write(path.join("nested/.git"), b"gitdir: /private/metadata").unwrap();
            fs::create_dir(path.join(".git")).unwrap();
        }
        let mut rows = [
            row(&rw, "aaaaaaaaaaaaaaaa", true),
            row(&ro, "bbbbbbbbbbbbbbbb", false),
        ];
        rows[1]["common"] = serde_json::json!(true);
        let make = |rows: &[serde_json::Value]| {
            OwnerFileSession::new_plain(7, &transport.0, &root, rows, None)
        };
        let mut forged = rows.clone();
        forged[0]["inode"] = serde_json::json!(0);
        assert!(make(&forged).is_err());
        forged = rows.clone();
        forged[1]["filters"]["private"] = serde_json::json!(false);
        assert!(make(&forged).is_err());
        let pid = std::process::id();
        let serial = UnixListener::bind(transport.0.join("serial.sock")).unwrap();
        assert!(OwnerFileSession::console(&transport.0, pid.wrapping_add(1)).is_err());
        drop(serial.accept().unwrap());
        let console = OwnerFileSession::console(&transport.0, pid).unwrap();
        let (mut stream, _) = serial.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        console
            .send("input", Some(Instant::now() + Duration::from_secs(2)))
            .unwrap();
        let mut buf = [0; 5];
        stream.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"input");
        console.close();

        let listener = UnixListener::bind(transport.0.join("files.sock")).unwrap();
        let files = make(&rows).unwrap();
        assert!(files.connect(8, pid).is_err());
        files.connect(7, pid).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let manifest: serde_json::Value =
            serde_json::from_slice(&exchange(&mut peer, &[0; 16], b"")).unwrap();
        assert_eq!(
            manifest,
            serde_json::json!({"username":"ubuntu","shares":[
                {"key":"aaaaaaaaaaaaaaaa","name":"rw","writable":true},
                {"key":"bbbbbbbbbbbbbbbb","name":"ro","writable":false,"common":true}
            ]})
        );
        let code = |r: &[u8]| i32::from_le_bytes(r[4..8].try_into().unwrap());
        let id = |r: &[u8]| u64::from_le_bytes(r[16..24].try_into().unwrap());
        for (key, writable) in [(b"aaaaaaaaaaaaaaaa", true), (b"bbbbbbbbbbbbbbbb", false)] {
            let mut call =
                |op, node, body: &[u8]| exchange(&mut peer, key, &request(op, node, body));
            assert_ne!(code(&call(1, 1, b".env\0")), 0);
            assert_ne!(code(&call(1, 1, b".git\0")), 0);
            let nested = id(&call(1, 1, b"nested\0"));
            assert_ne!(code(&call(1, nested, b".git\0")), 0);
            let node = id(&call(1, 1, b"file\0"));
            let read = call(14, node, &[0; 8]);
            assert_eq!(code(&read), 0);
            let mut input = [0; 40];
            input[..8].copy_from_slice(&id(&read).to_le_bytes());
            input[16] = 5;
            assert_eq!(&call(15, node, &input)[16..], b"plain");
            let open = call(14, node, &[2, 0, 0, 0, 0, 0, 0, 0]);
            if !writable {
                assert_ne!(code(&open), 0);
                fs::rename(&ro, root.join("previous")).unwrap();
                fs::create_dir(&ro).unwrap();
                fs::write(ro.join("file"), b"replacement").unwrap();
                assert_ne!(code(&call(15, node, &input)), 0);
                continue;
            }
            assert_eq!(code(&open), 0);
            let fh = id(&open);
            let mut body = [0; 41];
            body[..8].copy_from_slice(&fh.to_le_bytes());
            body[8] = 5;
            body[16] = 1;
            body[40] = b'!';
            assert_eq!(code(&call(16, node, &body)), 0);
            assert_eq!(fs::read(rw.join("file")).unwrap(), b"plain");
            assert_eq!(code(&call(25, node, &fh.to_le_bytes())), 0);
            assert_eq!(fs::read(rw.join("file")).unwrap(), b"plain!");
        }
        assert_eq!(fs::read(root.join("previous/file")).unwrap(), b"plain");
        files.close().unwrap();
        assert!(files.closed());
    }

    #[test]
    fn ordinary_replace_retires_handles_before_publish_and_keeps_other_mounts() {
        let t = private_generation();
        let home = private_generation();
        let root = home.0.canonicalize().unwrap();
        let a = root.join("first");
        let b = root.join("second");
        let c = root.join("common");
        for path in [&a, &b, &c] {
            fs::create_dir(path).unwrap();
            fs::write(path.join("file"), b"plain").unwrap();
        }
        fs::create_dir(a.join("nested")).unwrap();
        let arow = row(&a, "aaaaaaaaaaaaaaaa", true);
        let brow = row(&b, "bbbbbbbbbbbbbbbb", false);
        let mut crow = row(&c, "cccccccccccccccc", true);
        crow["common"] = serde_json::json!(true);
        let old = vec![arow.clone(), brow.clone()];
        let next = vec![brow.clone(), crow.clone()];
        let listener = UnixListener::bind(t.0.join("files.sock")).unwrap();
        let files = OwnerFileSession::new_live_plain(7, &t.0, &root, &old, None).unwrap();
        files.connect(7, std::process::id()).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let info = |r: &[u8]| i32::from_le_bytes(r[4..8].try_into().unwrap());
        let id = |r: &[u8]| u64::from_le_bytes(r[16..24].try_into().unwrap());
        let manifest: serde_json::Value =
            serde_json::from_slice(&exchange(&mut peer, &[0; 16], b"")).unwrap();
        assert_eq!(manifest["shares"].as_array().unwrap().len(), 2);
        assert_eq!(manifest["ordinary_live"], true);
        let anode = id(&exchange(
            &mut peer,
            b"aaaaaaaaaaaaaaaa",
            &request(1, 1, b"file\0"),
        ));
        let bnode = id(&exchange(
            &mut peer,
            b"bbbbbbbbbbbbbbbb",
            &request(1, 1, b"file\0"),
        ));
        let opened = exchange(
            &mut peer,
            b"aaaaaaaaaaaaaaaa",
            &request(14, anode, &[2, 0, 0, 0, 0, 0, 0, 0]),
        );
        assert_eq!(u32::from_le_bytes(opened[24..28].try_into().unwrap()), 1); // FOPEN_DIRECT_IO
        let afile = id(&opened);
        let bfile = id(&exchange(
            &mut peer,
            b"bbbbbbbbbbbbbbbb",
            &request(14, bnode, &[0; 8]),
        ));
        let mut edit = [0; 41];
        edit[..8].copy_from_slice(&afile.to_le_bytes());
        edit[8] = 5;
        edit[16] = 1;
        edit[40] = b'!';
        assert_eq!(
            info(&exchange(
                &mut peer,
                b"aaaaaaaaaaaaaaaa",
                &request(16, anode, &edit)
            )),
            0
        );
        assert_eq!(fs::read(a.join("file")).unwrap(), b"plain"); // dirty pending edit
        assert!(files.replace_plain_mounts(8, &root, &old, &next).is_err());
        assert!(files.replace_plain_mounts(7, &root, &next, &old).is_err());
        let mut changed = arow.clone();
        changed["mode"] = serde_json::json!("read-only");
        assert!(files
            .replace_plain_mounts(7, &root, &old, &[changed, brow.clone()])
            .is_err());
        let mut forged = crow.clone();
        forged["inode"] = serde_json::json!(0);
        assert!(files
            .replace_plain_mounts(7, &root, &old, &[brow.clone(), forged])
            .is_err());
        let nested = row(&a.join("nested"), "dddddddddddddddd", false);
        assert!(files
            .replace_plain_mounts(7, &root, &old, &[arow.clone(), nested])
            .is_err());
        let before: serde_json::Value =
            serde_json::from_slice(&files.observation().unwrap()).unwrap();
        assert_eq!(before["rows"], serde_json::json!(old));
        // A request header may already have reached the worker, but an
        // incomplete body cannot hold the owner lock or preserve authority.
        let flush = request(25, anode, &afile.to_le_bytes());
        peer.write_all(b"aaaaaaaaaaaaaaaa").unwrap();
        peer.write_all(&(flush.len() as u32).to_le_bytes()).unwrap();
        thread::sleep(Duration::from_millis(20));
        files.replace_plain_mounts(7, &root, &old, &next).unwrap();
        peer.write_all(&flush).unwrap();
        let mut size = [0; 4];
        peer.read_exact(&mut size).unwrap();
        let mut reply = vec![0; u32::from_le_bytes(size) as usize];
        peer.read_exact(&mut reply).unwrap();
        assert_eq!(info(&reply), -116);
        assert_eq!(fs::read(a.join("file")).unwrap(), b"plain"); // revoke discarded write
        assert_eq!(
            info(&exchange(
                &mut peer,
                b"aaaaaaaaaaaaaaaa",
                &request(1, 1, b"file\0")
            )),
            -116
        );
        let mut read = [0; 40];
        read[..8].copy_from_slice(&bfile.to_le_bytes());
        read[16] = 5;
        let res = exchange(&mut peer, b"bbbbbbbbbbbbbbbb", &request(15, bnode, &read));
        assert_eq!(info(&res), 0);
        assert_eq!(&res[16..], b"plain"); // retained open handle
                                          // Fresh key accepted immediately, even before a manifest refresh.
        assert_eq!(
            info(&exchange(
                &mut peer,
                b"cccccccccccccccc",
                &request(1, 1, b"file\0")
            )),
            0
        );
        let manifest: serde_json::Value =
            serde_json::from_slice(&exchange(&mut peer, &[0; 16], b"\x01")).unwrap();
        assert_eq!(
            manifest["shares"],
            serde_json::json!([{"key":"bbbbbbbbbbbbbbbb","name":"second","writable":false},{"key":"cccccccccccccccc","name":"common","writable":true,"common":true}])
        );
        assert!(files.replace_plain_mounts(7, &root, &next, &old).is_err()); // old key never resurrected
        assert!(files.ready());
        files.close().unwrap();
    }

    #[test]
    fn live_catalog_can_start_empty_and_revoke_last_mount_only_in_explicit_mode() {
        let t = private_generation();
        let home = private_generation();
        let root = home.0.canonicalize().unwrap();
        let a = root.join("first");
        fs::create_dir(&a).unwrap();
        fs::create_dir(a.join("nested")).unwrap();
        let first = row(&a, "aaaaaaaaaaaaaaaa", true);
        let nested = row(&a.join("nested"), "bbbbbbbbbbbbbbbb", false);
        assert!(OwnerFileSession::new_plain(7, &t.0, &root, &[], None).is_err());
        assert!(
            OwnerFileSession::new_live_plain(7, &t.0, &root, &[first.clone(), nested], None)
                .is_err()
        );
        let listener = UnixListener::bind(t.0.join("files.sock")).unwrap();
        let f = OwnerFileSession::new_live_plain(7, &t.0, &root, &[], None).unwrap();
        f.connect(7, std::process::id()).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let manifest: serde_json::Value =
            serde_json::from_slice(&exchange(&mut peer, &[0; 16], b"")).unwrap();
        assert_eq!(manifest["ordinary_live"], true);
        assert_eq!(manifest["shares"], serde_json::json!([]));
        f.replace_plain_mounts(7, &root, &[], &[first.clone()])
            .unwrap();
        let manifest: serde_json::Value =
            serde_json::from_slice(&exchange(&mut peer, &[0; 16], b"\x01")).unwrap();
        assert_eq!(manifest["shares"].as_array().unwrap().len(), 1);
        f.replace_plain_mounts(7, &root, &[first.clone()], &[])
            .unwrap();
        let manifest: serde_json::Value =
            serde_json::from_slice(&exchange(&mut peer, &[0; 16], b"\x01")).unwrap();
        assert_eq!(manifest["shares"], serde_json::json!([]));
        assert!(f.replace_plain_mounts(7, &root, &[], &[first]).is_err());
        assert!(f.ready());
        f.close().unwrap();
    }

    #[test]
    fn exact_generation_directory_and_peer_no_substitution() {
        unsafe {
            let dir = private_generation();
            let (_scratch, engine) = scratch_mount_named(ptr::null_mut(), false, "project");
            let data = row(&_scratch.0.join("project"), "aaaaaaaaaaaaaaaa", false);
            let s = OwnerFileSession {
                session: Box::new(FileSession::new(
                    "dev".into(),
                    false,
                    11,
                    Some(Pin::new(&dir.0).unwrap()),
                )),
            };
            assert_eq!(
                s.session.append(
                    *b"aaaaaaaaaaaaaaaa",
                    "project",
                    &serde_json::to_vec(&data).unwrap(),
                    engine
                ),
                0
            );
            let path = dir.0.join("files.sock");
            let listener = UnixListener::bind(&path).unwrap();
            assert!(s.connect(12, std::process::id()).is_err());
            assert!(s.connect(11, std::process::id()).is_ok());
            let (_peer, _) = listener.accept().unwrap();
            let observation: serde_json::Value =
                serde_json::from_slice(&s.session.observe().unwrap()).unwrap();
            assert_eq!(observation["generation"], 11);
            assert_eq!(observation["pid"], std::process::id());
            assert_eq!(s.session.close(2000), 1);
            assert!(s.closed());
        }
    }
    #[test]
    fn prepared_generation_directory_replacement_is_not_connected() {
        unsafe {
            let dir = private_generation();
            let s = OwnerFileSession {
                session: Box::new(FileSession::new(
                    "dev".into(),
                    false,
                    9,
                    Some(Pin::new(&dir.0).unwrap()),
                )),
            };
            // Only this test's exact private directory is moved. Its substitute
            // has the right spelling and mode but not the original identity.
            let old = PrivateDir(dir.0.with_extension("old"));
            fs::rename(&dir.0, &old.0).unwrap();
            fs::create_dir(&dir.0).unwrap();
            fs::set_permissions(&dir.0, fs::Permissions::from_mode(0o700)).unwrap();
            let path = dir.0.join("files.sock");
            let listener = UnixListener::bind(&path).unwrap();
            listener.set_nonblocking(true).unwrap();
            assert!(s.connect(9, std::process::id()).is_err());
            assert_eq!(
                listener.accept().unwrap_err().kind(),
                io::ErrorKind::WouldBlock
            );
            assert_eq!(s.session.close(2000), 1);
            assert!(s.closed());
        }
    }
    static ENTER: AtomicBool = AtomicBool::new(false);
    static RELEASE: AtomicBool = AtomicBool::new(false);
    fn block_worker() {
        ENTER.store(true, Ordering::Release);
        while !RELEASE.load(Ordering::Acquire) {
            thread::sleep(Duration::from_millis(1));
        }
    }
    #[test]
    fn uncertain_worker_retains_native_session_no_blind_retry() {
        unsafe {
            let (scratch, engine) = scratch_mount_named(ptr::null_mut(), false, "project");
            (*engine).on_request = Some(block_worker);
            let data = row(&scratch.0.join("project"), "aaaaaaaaaaaaaaaa", false);
            let s = OwnerFileSession {
                session: Box::new(FileSession::new("dev".into(), false, 0, None)),
            };
            assert_eq!(
                s.session.append(
                    *b"aaaaaaaaaaaaaaaa",
                    "project",
                    &serde_json::to_vec(&data).unwrap(),
                    engine
                ),
                0
            );
            let (host, mut peer) = UnixStream::pair().unwrap();
            s.session.start(None, Some(host.as_raw_fd()), 0, 0).unwrap();
            drop(host);
            let p = request(1, 1, b"file\0");
            peer.write_all(b"aaaaaaaaaaaaaaaa").unwrap();
            peer.write_all(&(p.len() as u32).to_le_bytes()).unwrap();
            peer.write_all(&p).unwrap();
            let deadline = Instant::now() + Duration::from_secs(2);
            while !ENTER.load(Ordering::Acquire) && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(1));
            }
            assert!(ENTER.load(Ordering::Acquire));
            assert_eq!(s.session.close(0), 0);
            assert_eq!(s.session.close(2000), -1);
            assert!(!s.closed());
            // Test-only recovery of this exact synthetic blocked worker:
            // production API still refuses retries and retains the fence.
            RELEASE.store(true, Ordering::Release);
            {
                let mut life = s.session.lifetime.lock().unwrap();
                assert_eq!(life.worker.as_ref().unwrap().wait(2000), 1);
                life.uncertain = false;
            }
            assert_eq!(s.session.close(2000), 1);
            assert!(s.closed());
        }
    }
    #[test]
    fn mismatched_or_unowned_mount_not_admitted() {
        unsafe {
            let mut ns = Box::new(crate::namespace::Namespace::new());
            let (scratch, engine) = scratch_mount_named(&mut *ns, false, "project");
            let data = row(&scratch.0.join("project"), "aaaaaaaaaaaaaaaa", false);
            let s = OwnerFileSession {
                session: Box::new(FileSession::new("dev".into(), false, 0, None)),
            };
            assert!(
                s.session.append(
                    *b"aaaaaaaaaaaaaaaa",
                    "project",
                    &serde_json::to_vec(&data).unwrap(),
                    engine
                ) < 0
            );
            assert_eq!(s.session.close(2000), 1);
            assert!(s.closed());
            lyra_ordinary_mount_drop(engine);
        }
    }
}
