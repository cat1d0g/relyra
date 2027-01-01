//! Ordinary POSIX VM resource admission, owned by the inherited QMP registry.
//! The Python resource adapters receive only this generation's short socket
//! directory. No caller path, stale receipt or second generation can reopen
//! a disk. Until exact QMP reap AND explicit adapter retirement, the registry
//! keeps the generation fence. Uncertain exits leave the directory intact.
use super::*;
use std::{
    ffi::{CStr, CString},
    fs::{self, File, Metadata, OpenOptions},
    io,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
        },
    },
};

const SOCKETS: &[&str] = &[
    "serial.sock",
    PROPOSAL_SOCKET_LEAF,
    "files.sock",
    "proxy0.sock",
    "proxy1.sock",
    "host.sock",
    "ethernet.sock",
    "broker.sock",
];
fn uncertain() -> Error {
    Error::Project("VM resource generation changed; cleanup not confirmed")
}
fn same(a: &Metadata, b: &Metadata) -> bool {
    (a.dev(), a.ino()) == (b.dev(), b.ino())
}
fn private(m: &Metadata) -> bool {
    m.is_dir() && m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o7777 == 0o700
}
fn rc(code: i32) -> io::Result<i32> {
    if code < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(code)
    }
}
fn dir_at(parent: &File, name: &CStr) -> io::Result<File> {
    Ok(unsafe {
        File::from_raw_fd(rc(libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        ))?)
    })
}
fn stat_at(parent: &File, name: &CStr) -> io::Result<libc::stat> {
    let mut m = unsafe { std::mem::zeroed() };
    rc(unsafe {
        libc::fstatat(
            parent.as_raw_fd(),
            name.as_ptr(),
            &mut m,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    })?;
    Ok(m)
}
#[allow(clippy::unnecessary_cast)]
fn sig(m: &libc::stat) -> (u64, u64) {
    (m.st_dev as u64, m.st_ino as u64)
}
fn private_socket(m: &libc::stat) -> bool {
    m.st_mode & libc::S_IFMT == libc::S_IFSOCK && m.st_uid == unsafe { libc::geteuid() }
}

struct Transport {
    short: PathBuf,
    physical: PathBuf,
    parent_path: PathBuf,
    parent: File,
    dir: File,
    name: CString,
}
impl Transport {
    fn new() -> Result<Self> {
        let parent_path = Path::new("/tmp").canonicalize()?;
        let parent = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&parent_path)?;
        if !same(&parent.metadata()?, &fs::symlink_metadata(&parent_path)?) {
            return Err(uncertain());
        }
        let mut nonce = [0u8; 12];
        getrandom::getrandom(&mut nonce).map_err(|_| Error::Invalid)?;
        let leaf = format!("lyra-qc-{}", crate::hex(&nonce));
        let name = CString::new(leaf.as_bytes()).map_err(|_| Error::Invalid)?;
        rc(unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) })?;
        let dir = dir_at(&parent, &name)?;
        let value = Self {
            short: Path::new("/tmp").join(&leaf),
            physical: parent_path.join(leaf),
            parent_path,
            parent,
            dir,
            name,
        };
        value.verify()?;
        value.parent.sync_all()?;
        Ok(value)
    }
    fn verify(&self) -> Result<()> {
        let parent = self.parent.metadata()?;
        let dir = self.dir.metadata()?;
        if !private(&dir)
            || !same(&parent, &fs::symlink_metadata(&self.parent_path)?)
            || Path::new("/tmp").canonicalize()? != self.parent_path
            || self.short.canonicalize()? != self.physical
            || !same(&dir, &fs::symlink_metadata(&self.physical)?)
            || !same(&dir, &dir_at(&self.parent, &self.name)?.metadata()?)
        {
            return Err(uncertain());
        }
        Ok(())
    }
    fn retire(&self) -> Result<()> {
        self.verify()?;
        // QEMU and the existing adapters only own these immediate sockets.
        // Reject unknown entries before touching any existing socket; never
        // recursively delete, traverse a link, or remove a substituted dir.
        let mut sockets = Vec::new();
        for entry in fs::read_dir(&self.physical)?.take(SOCKETS.len() + 1) {
            let name = entry?.file_name();
            if !name.to_str().is_some_and(|s| SOCKETS.contains(&s)) {
                return Err(uncertain());
            }
            let name = CString::new(name.as_bytes()).map_err(|_| Error::Invalid)?;
            let m = stat_at(&self.dir, &name)?;
            if !private_socket(&m) {
                return Err(uncertain());
            }
            sockets.push((name, sig(&m)));
        }
        self.verify()?;
        for (name, identity) in sockets {
            let m = stat_at(&self.dir, &name)?;
            if !private_socket(&m) || sig(&m) != identity {
                return Err(uncertain());
            }
            rc(unsafe { libc::unlinkat(self.dir.as_raw_fd(), name.as_ptr(), 0) })?;
        }
        self.dir.sync_all()?;
        self.verify()?;
        rc(unsafe {
            libc::unlinkat(
                self.parent.as_raw_fd(),
                self.name.as_ptr(),
                libc::AT_REMOVEDIR,
            )
        })?;
        self.parent.sync_all()?;
        Ok(())
    }
}

/// The clean direct owner uses the very same production transport pin
/// and exact socket-only retirement. A spawned child arms recovery; Drop
/// must not remove its directory before confirmed exact reap and join.
pub(crate) struct CleanTransport {
    inner:Transport,
    armed:bool,
}
impl CleanTransport {
    pub(crate) fn reserve(state:&StateRoot,guard:&DirectSupervisor)->Result<Self>{
        if !guard.is_local_owner(){return Err(Error::Invalid);}
        guard.verify(state)?;
        Ok(Self{inner:Transport::new()?,armed:false})
    }
    pub(crate) fn directory(&self)->&Path {&self.inner.short}
    pub(crate) fn console(&self)->PathBuf{self.directory().join("serial.sock")}
    pub(crate) fn verify(&self)->Result<()>{self.inner.verify()}
    pub(crate) fn arm(&mut self){self.armed=true;}
    pub(crate) fn retire(mut self)->Result<()>{
        self.armed=true;
        self.inner.retire()
    }
}
impl Drop for CleanTransport {
    fn drop(&mut self){
        if !self.armed{let _=self.inner.retire();}
    }
}

pub(super) struct Generation {
    pub(super) owner: u64,
    pub(super) handle: u64,
    pub(super) started: bool,
    vm_identity: (u64, u64),
    mount: (Option<Vec<u8>>, Option<String>),
    transport: Transport,
    boot: Option<crate::owner::ordinary_registration::BootSeal>,
    native_files: Option<lyra_runtime_core::OwnerFileSession>,
}
impl Generation {
    pub(super) fn prepare(state: &StateRoot, name: &str, owner: u64, handle: u64) -> Result<Self> {
        let vm_identity = state.owner_vm_identity(name)?;
        let mount = state.mount_shares(name)?;
        let transport = Transport::new()?;
        let generation = Self {
            owner,
            handle,
            started: false,
            vm_identity,
            mount,
            transport,
            boot: None,
            native_files:None,
        };
        if let Err(error) = generation.verify_launch(state, name, owner, handle) {
            // Nothing has been handed to an adapter yet.
            generation.transport.retire()?;
            return Err(error);
        }
        Ok(generation)
    }
    pub(super) fn bind_registration(&mut self,boot:Option<crate::owner::ordinary_registration::BootSeal>){self.boot=boot;}
    pub(super) fn boot_seal(&self)->Option<crate::owner::ordinary_registration::BootSeal>{self.boot.clone()}
    pub(super) fn check_plan(&self,h:&serde_json::Value)->Result<()> {
        if let Some(boot)=&self.boot{boot.check_plan(h)?;}
        if self.native_files.is_some() && h["files"]!=true{return Err(uncertain());}
        Ok(())
    }
    pub(super) fn prepare_native_skill(&mut self,state:&StateRoot,name:&str,username:&str)->Result<()>{
        if self.started||self.native_files.is_some()||self.boot.as_ref().ok_or(Error::Invalid)?.skill_only_username(state,name)?.as_deref()!=Some(username){
            return Err(uncertain());
        }
        let spec=state.ordinary_skill_spec()?;
        self.native_files=Some(lyra_runtime_core::OwnerFileSession::new(spec,username.to_owned(),self.handle,self.directory())?);
        Ok(())
    }
    pub(super) fn has_native_files(&self)->bool {self.native_files.is_some()}
    pub(super) fn connect_native_files(&self,state:&StateRoot,name:&str,owner:u64,handle:u64,pid:u32)->Result<()>{
        let Some(files)=&self.native_files else{return Ok(());};
        self.verify_launch(state,name,owner,handle)?;
        files.connect(handle,pid)?;
        if !files.ready(){return Err(uncertain());}
        self.verify_launch(state,name,owner,handle)
    }
    pub(super) fn native_files_ready(&self)->Result<()>{
        if self.native_files.as_ref().is_some_and(|files|!files.ready()){return Err(uncertain());}
        Ok(())
    }
    pub(super) fn close_native_files(&self,state:&StateRoot,name:&str,owner:u64,handle:u64)->Result<()>{
        let Some(files)=&self.native_files else{return Ok(());};
        self.verify(state,name,owner,handle)?;
        files.close().map_err(|_|uncertain())?;
        self.verify(state,name,owner,handle)
    }
    pub(super) fn native_file_observation(&self)->Result<Option<Vec<u8>>>{
        self.native_files.as_ref().map(|files|files.observation().map_err(Error::from)).transpose()
    }
    pub(super) fn mark_native_file_problem(&self,value:&str)->Result<()>{
        if self.native_files.as_ref().is_some_and(|files|!files.mark_problem(value)){return Err(uncertain());}
        Ok(())
    }
    pub(super) fn directory(&self) -> &Path {
        &self.transport.short
    }
    pub(super) fn console(&self) -> PathBuf {
        self.directory().join("serial.sock")
    }
    pub(super) fn verify(
        &self,
        state: &StateRoot,
        name: &str,
        owner: u64,
        handle: u64,
    ) -> Result<()> {
        if self.owner != owner
            || self.handle != handle
            || state.owner_vm_identity(name)? != self.vm_identity
        {
            return Err(uncertain());
        }
        self.transport.verify()
    }
    pub(super) fn verify_launch(
        &self,
        state: &StateRoot,
        name: &str,
        owner: u64,
        handle: u64,
    ) -> Result<()> {
        self.verify(state, name, owner, handle)?;
        // Recheck the admitted base mount bytes and exact saved receipt before
        // spawning or resuming; never reopen the live overlay for this check.
        if let Some(boot)=&self.boot{boot.verify(state,name)?;}
        if state.mount_shares(name)? != self.mount {
            return Err(Error::Project("Mount revision changed"));
        }
        self.verify(state, name, owner, handle)
    }
    pub(super) fn retire(
        &self,
        state: &StateRoot,
        name: &str,
        owner: u64,
        handle: u64,
    ) -> Result<()> {
        self.verify(state,name,owner,handle)?;
        self.close_native_files(state,name,owner,handle)?;
        self.transport.retire()
    }
}
// Deliberately no Drop cleanup: the worker cannot attest that controller-side
// file/bridge/gateway adapters closed after an uncertain owner exit. Only an
// exact caller retirement after reap can remove the directory.

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;
    #[test]
    fn exact_private_transport_and_only_owned_socket_retirement() {
        let transport = Transport::new().unwrap();
        let path = transport.short.clone();
        let listener = UnixListener::bind(path.join("serial.sock")).unwrap();
        fs::write(path.join("unexpected"), b"preserve").unwrap();
        assert!(transport.retire().is_err());
        assert!(path.join("serial.sock").exists());
        assert_eq!(fs::read(path.join("unexpected")).unwrap(), b"preserve");
        fs::remove_file(path.join("unexpected")).unwrap();
        drop(listener);
        transport.retire().unwrap();
        assert!(!path.exists());
    }
    #[test]
    fn exact_owner_generation_and_vm_inode() {
        use std::os::unix::fs::DirBuilderExt;
        let mut nonce = [0u8; 12];
        getrandom::getrandom(&mut nonce).unwrap();
        let root = Path::new("/tmp")
            .canonicalize()
            .unwrap()
            .join(format!("lyra-generation-test-{}", crate::hex(&nonce)));
        let state_path = root.join("state");
        let vm = state_path.join("vms/lyra-qemu-test");
        for path in [
            &root,
            &root.join("source"),
            &root.join("home"),
            &state_path,
            &state_path.join("vms"),
            &vm,
        ] {
            fs::DirBuilder::new().mode(0o700).create(path).unwrap();
        }
        let state = StateRoot::open(&state_path, &root.join("source"), &root.join("home")).unwrap();
        let generation = Generation::prepare(&state, "lyra-qemu-test", 3, 7).unwrap();
        assert!(generation.verify(&state, "lyra-qemu-test", 3, 7).is_ok());
        assert!(generation.verify(&state, "lyra-qemu-test", 2, 7).is_err());
        assert!(generation.verify(&state, "lyra-qemu-test", 3, 8).is_err());
        let shares = vm.join("shares.json");
        fs::write(&shares, b"[]").unwrap();
        assert!(generation
            .verify_launch(&state, "lyra-qemu-test", 3, 7)
            .is_err());
        fs::remove_file(shares).unwrap();
        assert!(generation
            .verify_launch(&state, "lyra-qemu-test", 3, 7)
            .is_ok());
        let saved = vm.with_extension("saved");
        fs::rename(&vm, &saved).unwrap();
        fs::DirBuilder::new().mode(0o700).create(&vm).unwrap();
        assert!(generation.retire(&state, "lyra-qemu-test", 3, 7).is_err());
        fs::remove_dir(&vm).unwrap();
        fs::rename(saved, &vm).unwrap();
        generation.retire(&state, "lyra-qemu-test", 3, 7).unwrap();
        drop(state);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn exact_registered_skill_only_native_session_and_peer(){
        use std::{io::{Read,Write},os::unix::fs::PermissionsExt,sync::Arc};
        struct Scratch(PathBuf);
        impl Drop for Scratch{fn drop(&mut self){let _=fs::remove_dir_all(&self.0);}}
        let mut nonce=[0u8;12];getrandom::getrandom(&mut nonce).unwrap();
        let temp=Scratch(std::env::temp_dir().canonicalize().unwrap().join(format!("lyra-owner-skill-{}",crate::hex(&nonce))));
        let private=|p:&Path|{fs::create_dir(p).unwrap();fs::set_permissions(p,fs::Permissions::from_mode(0o700)).unwrap();};
        private(&temp.0);
        let root=temp.0.join("state");let source=temp.0.join("source");let home=temp.0.join("home");
        for p in [&root,&source,&home]{private(p);}
        private(&root.join("vms"));
        let name="lyra-qemu-test";let vm=root.join("vms").join(name);private(&vm);
        for leaf in ["base.qcow2","overlay.qcow2","seed.iso","image.json"]{
            let path=vm.join(leaf);
            let bytes=if leaf=="image.json"{serde_json::to_vec(&json!({"verified_sha256":crate::disk_provision::release().unwrap().1})).unwrap()}else{b"fixture".to_vec()};
            fs::write(&path,bytes).unwrap();fs::set_permissions(path,fs::Permissions::from_mode(0o600)).unwrap();
        }
        let state=Arc::new(StateRoot::open(&root,&source,&home).unwrap());
        let mut registration=crate::owner::ordinary_registration::Registration::read(&state,&home,name,7,9,true,None).unwrap();
        let row:Value=serde_json::from_slice(&registration.reply().1).unwrap();
        registration.confirm_legacy(&state,name,7,9,registration.identity()).unwrap();
        let boot=registration.admit(&state,name,7,9,&row["pending"]).unwrap().unwrap();
        let username=boot.skill_only_username(&state,name).unwrap().unwrap();
        assert_eq!(row["profile"]["username"].as_str(),Some(username.as_str()));
        let mut no_skills=crate::owner::ordinary_registration::Registration::read(&state,&home,name,7,10,false,None).unwrap();
        let row:Value=serde_json::from_slice(&no_skills.reply().1).unwrap();
        no_skills.confirm_legacy(&state,name,7,10,no_skills.identity()).unwrap();
        let without=no_skills.admit(&state,name,7,10,&row["pending"]).unwrap().unwrap();
        assert!(without.skill_only_username(&state,name).unwrap().is_none());
        let mut generation=Generation::prepare(&state,name,7,11).unwrap();
        generation.bind_registration(Some(boot));
        generation.prepare_native_skill(&state,name,&username).unwrap();
        assert!(generation.has_native_files());
        assert!(generation.native_files_ready().is_err());
        let path=generation.directory().join("files.sock");
        let listener=UnixListener::bind(&path).unwrap();
        assert!(generation.connect_native_files(&state,name,7,12,std::process::id()).is_err());
        generation.connect_native_files(&state,name,7,11,std::process::id()).unwrap();
        let (mut peer,_)=listener.accept().unwrap();peer.set_read_timeout(Some(std::time::Duration::from_secs(2))).unwrap();
        peer.write_all(&[0;20]).unwrap();
        let mut n=[0;4];peer.read_exact(&mut n).unwrap();
        let mut reply=vec![0;u32::from_le_bytes(n) as usize];peer.read_exact(&mut reply).unwrap();
        let manifest:Value=serde_json::from_slice(&reply).unwrap();
        assert_eq!(manifest,json!({"username":username,"shares":[{"key":"0000000000000001","name":".lyra-skills","writable":false}]}));
        let snapshot:Value=serde_json::from_slice(&generation.native_file_observation().unwrap().unwrap()).unwrap();
        assert_eq!(snapshot["generation"],11);assert_eq!(snapshot["pid"],std::process::id());assert_eq!(snapshot["skill"],true);
        assert!(generation.native_files_ready().is_ok());
        assert!(generation.close_native_files(&state,name,8,11).is_err());
        generation.close_native_files(&state,name,7,11).unwrap();
        let snapshot:Value=serde_json::from_slice(&generation.native_file_observation().unwrap().unwrap()).unwrap();
        assert_eq!(snapshot["closed"],true);
        assert_eq!(snapshot["pid"],std::process::id());
        drop(listener);generation.retire(&state,name,7,11).unwrap();
        // One normal approved project makes this cutover ineligible, even
        // when the managed skill slot remains enabled.
        let project=temp.0.join("project");private(&project);
        let m=fs::metadata(&project).unwrap();
        fs::write(vm.join("shares.json"),serde_json::to_vec(&json!([{"key":"aaaaaaaaaaaaaaaa","path":project,"device":m.dev(),"inode":m.ino(),"mode":"read-only","filters":{"gitignore":true,"lyraignore":true,"private":true}}])).unwrap()).unwrap();
        fs::set_permissions(vm.join("shares.json"),fs::Permissions::from_mode(0o600)).unwrap();
        let mut registration=crate::owner::ordinary_registration::Registration::read(&state,&home,name,7,12,true,None).unwrap();
        let row:Value=serde_json::from_slice(&registration.reply().1).unwrap();
        registration.confirm_legacy(&state,name,7,12,registration.identity()).unwrap();
        let boot=registration.admit(&state,name,7,12,&row["pending"]).unwrap().unwrap();
        assert!(boot.skill_only_username(&state,name).unwrap().is_none());
    }
    #[test]
    fn replaced_transport_is_never_retired() {
        let transport = Transport::new().unwrap();
        let path = transport.physical.clone();
        let saved = path.with_extension("saved");
        fs::rename(&path, &saved).unwrap();
        fs::create_dir(&path).unwrap();
        fs::write(path.join("witness"), b"new").unwrap();
        assert!(transport.retire().is_err());
        assert_eq!(fs::read(path.join("witness")).unwrap(), b"new");
        fs::remove_file(path.join("witness")).unwrap();
        fs::remove_dir(&path).unwrap();
        fs::rename(&saved, &path).unwrap();
        transport.retire().unwrap();
    }
}
