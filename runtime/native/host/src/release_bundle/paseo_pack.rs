//! Offline cache for the two exact published official Linux ARM64 layers.
//! No VM access, provider data or mutable descriptor trust. The owner UI may
//! explicitly fetch the two fixed public registry blobs; CLI remains offline.
use super::*;
use crate::error::{Error, Result};
use std::{ffi::OsString, io::{Seek, SeekFrom}};

pub(crate) const CACHE: &str = "paseo-0.22.4-arm64";
pub(crate) const VERSION: &str = "0.22.4";
pub(crate) const LAYERS: [Layer; 2] = [
    Layer { file:"paseo-arm64.tar.gz", size:45491483, sha:"2f92cb82e8c97724f654f9ae065b3e92ad7ed9a1902abc552809a424a22f267e" },
    Layer { file:"node-layer-arm64.tar.gz", size:50078470, sha:"042c2244eb12952989fd54fc98cf6e825a5c90ca290a0b2bc18288496fd8e684" },
];
#[derive(Clone, Copy)]
pub(crate) struct Layer {
    pub(crate) file: &'static str,
    pub(crate) size: u64,
    pub(crate) sha: &'static str,
}
fn bad()->io::Error { io::Error::other("Official Paseo 0.22.4 ARM64 cache missing or invalid") }

pub(crate) struct Pack { tree:Tree, files:Vec<(File,Metadata)> }
fn open_layer(tree:&Tree, layer:Layer, immutable:bool)->io::Result<(File,Metadata)> {
    let mut f=openat(&tree.fd,OsStr::new(layer.file),libc::O_RDONLY|libc::O_NONBLOCK)?;
    let before=f.metadata()?;
    if !regular(&before) || before.len()!=layer.size || immutable && before.mode()&0o777!=0o400 {return Err(bad());}
    let mut hash=Sha256::new();
    let mut bytes=0u64;
    let mut buf=vec![0u8;256*1024];
    loop {
        let n=f.read(&mut buf)?;
        if n==0{break;}
        bytes+=n as u64;
        if bytes>layer.size{return Err(bad());}
        hash.update(&buf[..n]);
    }
    if bytes!=layer.size || crate::hex(&hash.finalize())!=layer.sha || !exact(&before,&f.metadata()?) ||
       !exact(&before,&openat(&tree.fd,OsStr::new(layer.file),libc::O_RDONLY|libc::O_NONBLOCK)?.metadata()?) ||
       !same(&tree.fd.metadata()?,&root_file(&tree.path)?.metadata()?) {return Err(bad());}
    f.seek(SeekFrom::Start(0))?;
    Ok((f,before))
}
impl Pack {
    fn open(path:&Path, immutable:bool)->io::Result<Self>{
        let tree=Tree::open(path)?;
        let files=LAYERS.iter().map(|l|open_layer(&tree,*l,immutable)).collect::<io::Result<_>>()?;
        Ok(Self{tree,files})
    }
    pub(crate) fn cached(state:&crate::state::StateRoot)->Result<Self>{
        state.verify()?;
        let root=state.path().join("cache").join(CACHE);
        let pack=Self::open(&root,true).map_err(|_|Error::Project("Prepare the verified local Paseo 0.22.4 ARM64 cache first"))?;
        state.verify()?;
        Ok(pack)
    }
    pub(crate) fn check(&self)->io::Result<()> {
        if !same(&self.tree.fd.metadata()?,&root_file(&self.tree.path)?.metadata()?){return Err(bad());}
        for ((file,stamp),layer) in self.files.iter().zip(LAYERS) {
            if !exact(stamp,&file.metadata()?) || !exact(stamp,&openat(&self.tree.fd,OsStr::new(layer.file),libc::O_RDONLY|libc::O_NONBLOCK)?.metadata()?) {return Err(bad());}
        }
        Ok(())
    }
    pub(crate) fn file(&self,i:usize)->io::Result<File>{
        self.check()?;
        let mut f=self.files.get(i).ok_or_else(bad)?.0.try_clone()?;
        f.seek(SeekFrom::Start(0))?;
        Ok(f)
    }
}
fn publish_layer(dest:&Tree, source:&Pack, i:usize)->io::Result<()> {
    let layer=LAYERS[i];
    match open_layer(dest,layer,true) {
        Ok(_)=>return Ok(()),
        Err(e) if e.kind()==io::ErrorKind::NotFound=>{},
        Err(e)=>return Err(e),
    }
    let mut nonce=[0u8;16];getrandom::getrandom(&mut nonce).map_err(|_|bad())?;
    let temp=format!(".paseo-layer-{}",crate::hex(&nonce));
    let leaf=OsStr::new(&temp);
    let mut dst=openat(&dest.fd,leaf,libc::O_WRONLY|libc::O_CREAT|libc::O_EXCL)?;
    let result=(||->io::Result<()>{
        let mut source_file=source.file(i)?;
        // Never publish more than the exact pinned amount. Validate actual
        // bytes copied, including concurrent in-place modifications.
        let mut hash=Sha256::new();let mut buf=vec![0u8;256*1024];let mut bytes=0u64;
        loop {
            let n=source_file.read(&mut buf)?;if n==0{break;}
            bytes+=n as u64;if bytes>layer.size{return Err(bad());}
            hash.update(&buf[..n]);dst.write_all(&buf[..n])?;
        }
        if bytes!=layer.size||crate::hex(&hash.finalize())!=layer.sha{return Err(bad());}
        source.check()?;
        dst.set_permissions(fs::Permissions::from_mode(0o400))?;
        dst.sync_all()?;
        if !exact(&dst.metadata()?,&openat(&dest.fd,leaf,libc::O_RDONLY|libc::O_NONBLOCK)?.metadata()?)
          || !same(&dest.fd.metadata()?,&root_file(&dest.path)?.metadata()?){return Err(bad());}
        distribution::publish_once(&dest.fd,leaf,OsStr::new(layer.file))
    })();
    if result.is_err(){
        let n=CString::new(temp).map_err(|_|bad())?;
        unsafe { libc::unlinkat(dest.fd.as_raw_fd(),n.as_ptr(),0); }
    }
    result?;
    dest.fd.sync_all()?;
    open_layer(dest,layer,true).map(|_|())
}
fn prepare(source:&Path, cache:&Path)->io::Result<()>{
    let parent=Tree::open(cache)?;
    let path=cache.join(CACHE);
    if Pack::open(&path,true).is_ok(){return Ok(());}
    let source=Pack::open(source,false)?;
    match mkdirat(&parent.fd,OsStr::new(CACHE)){Ok(())=>{},Err(e) if e.kind()==io::ErrorKind::AlreadyExists=>{},Err(e)=>return Err(e)}
    let dest=Tree::open(&path)?;
    if !same(&dest.fd.metadata()?,&openat(&parent.fd,OsStr::new(CACHE),libc::O_RDONLY|libc::O_DIRECTORY)?.metadata()?) {return Err(bad());}
    for i in 0..LAYERS.len(){publish_layer(&dest,&source,i)?;}
    Pack::open(&path,true)?.check()?;
    parent.fd.sync_all()
}

/// All owner setup operations share the existing exclusive setup lease. The
/// active Runtime owns this cache; the stopped-only CLI stays separately locked.
fn owner_cache(root: &crate::state::StateRoot) -> Result<Tree> {
    root.verify()?;
    let cache = Tree::open(&root.path().join("cache"))?;
    if !same(&cache.fd.metadata()?, &root.owner_setup_cache()?.metadata()?) {
        return Err(Error::UnsafeDirectory);
    }
    Ok(cache)
}
fn verify_cache(root: &crate::state::StateRoot, cache: &Tree) -> io::Result<()> {
    root.verify().map_err(|_| bad())?;
    if !same(&cache.fd.metadata()?, &root.owner_setup_cache().map_err(|_| bad())?.metadata()?) ||
        !same(&cache.fd.metadata()?, &root_file(&cache.path)?.metadata()?) { return Err(bad()); }
    Ok(())
}
fn dest_tree(cache: &Tree) -> io::Result<Tree> {
    let held = openat(&cache.fd, OsStr::new(CACHE), libc::O_RDONLY | libc::O_DIRECTORY)?;
    let dest = Tree::open(&cache.path.join(CACHE))?;
    if !same(&dest.fd.metadata()?, &held.metadata()?) { return Err(bad()); }
    Ok(dest)
}
fn missing_layers(dest: &Tree) -> io::Result<Vec<usize>> {
    let mut missing = Vec::new();
    for (i, layer) in LAYERS.iter().enumerate() {
        match open_layer(dest, *layer, true) {
            Ok(_) => {},
            Err(e) if e.kind() == io::ErrorKind::NotFound => missing.push(i),
            Err(e) => return Err(e),
        }
    }
    Ok(missing)
}
pub(crate) fn setup_status(root: &crate::state::StateRoot) -> Result<&'static str> {
    if !cfg!(target_arch = "aarch64") { return Ok("unsupported"); }
    let cache = owner_cache(root)?;
    let state = match dest_tree(&cache) {
        Ok(dest) => match missing_layers(&dest) {
            Ok(missing) if missing.is_empty() => "ready",
            Ok(_) => "missing",
            Err(_) => "invalid",
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => "missing",
        Err(_) => "invalid",
    };
    verify_cache(root, &cache)?;
    Ok(state)
}

enum Source { Official, Local(PathBuf) }
pub(crate) struct OwnerPaseoPlan {
    root: std::sync::Arc<crate::state::StateRoot>,
    cache: Tree,
    source: Source,
}
impl OwnerPaseoPlan {
    pub(crate) fn new(root: std::sync::Arc<crate::state::StateRoot>, data: serde_json::Value,
        _permit: crate::desktop_authority::OwnerPermit) -> Result<Self> {
        if !cfg!(target_arch = "aarch64") { return Err(Error::Project("Official Paseo cache currently supports ARM64 only")); }
        let fields = data.as_object().ok_or(Error::Invalid)?;
        if data["operation"] != "paseo-cache-prepare" || data["name"] != "" { return Err(Error::Invalid); }
        let source = match data["source"].as_str() {
            Some("official") if fields.len() == 3 => Source::Official,
            Some("local") if fields.len() == 4 => {
                let path = PathBuf::from(data["path"].as_str().filter(|v| !v.is_empty() && v.len() <= 4096).ok_or(Error::Invalid)?);
                if !path.is_absolute() { return Err(Error::Invalid); }
                Source::Local(path)
            },
            _ => return Err(Error::Invalid),
        };
        let cache = owner_cache(&root)?;
        Ok(Self { root, cache, source })
    }
    pub(crate) fn run(self, cancel: &std::sync::atomic::AtomicBool) -> Result<serde_json::Value> {
        let result = (|| -> io::Result<()> {
            self.check(cancel)?;
            // No directory is created before an explicit owner click. Refuse
            // corrupt existing layers; completed verified layers survive retry.
            match mkdirat(&self.cache.fd, OsStr::new(CACHE)) {
                Ok(()) => {}, Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}, Err(e) => return Err(e),
            }
            let dest = dest_tree(&self.cache)?;
            let missing = missing_layers(&dest)?;
            if missing.is_empty() { return self.check(cancel); }
            let source = match &self.source {
                Source::Local(path) => Some(Pack::open(path, false)?), Source::Official => None,
            };
            for i in missing {
                self.check(cancel)?;
                let layer = LAYERS[i];
                super::guest_pack::publish_checked(&dest, OsStr::new(layer.file), 0o400, |file| {
                    if let Some(pack) = &source {
                        copy_layer(pack.file(i)?, file, layer, cancel)?;
                        pack.check()?;
                    } else {
                        // Fresh anonymous token per missing blob: a slow
                        // first layer must not expire the next request's token.
                        registry_layer(&registry_token(cancel)?, layer, file, cancel)?;
                    }
                    Ok(())
                }, || {
                    self.check(cancel)?;
                    if !same(&dest.fd.metadata()?, &dest_tree(&self.cache)?.fd.metadata()?) { return Err(bad()); }
                    Ok(())
                })?;
                open_layer(&dest, layer, true)?;
            }
            self.check(cancel)?;
            Pack::open(&dest.path, true)?.check()?;
            self.cache.fd.sync_all()
        })();
        result.map_err(|_| Error::Project("Official Paseo packages unavailable or invalid; provide the two pinned archives locally. Existing files not overwritten"))?;
        Ok(serde_json::json!({"state":"verified-cache","component":"relyra-guest-paseo","version":VERSION,"arch":"arm64","installed":false}))
    }
    fn check(&self, cancel: &std::sync::atomic::AtomicBool) -> io::Result<()> {
        active(cancel)?;
        verify_cache(&self.root, &self.cache)
    }
}
fn active(cancel: &std::sync::atomic::AtomicBool) -> io::Result<()> {
    if cancel.load(std::sync::atomic::Ordering::Acquire) { return Err(io::Error::other("Paseo preparation stopped")); }
    Ok(())
}
fn copy_layer(mut input: impl Read, mut out: impl Write, layer: Layer, cancel: &std::sync::atomic::AtomicBool) -> io::Result<()> {
    let mut hash = Sha256::new(); let mut total = 0u64; let mut buf = vec![0u8; 256 * 1024];
    loop {
        active(cancel)?;
        let n = input.read(&mut buf)?;
        if n == 0 { break; }
        total += n as u64;
        if total > layer.size { return Err(bad()); }
        hash.update(&buf[..n]); out.write_all(&buf[..n])?;
    }
    active(cancel)?;
    if total != layer.size || crate::hex(&hash.finalize()) != layer.sha { return Err(bad()); }
    Ok(())
}
// Pull only the two exact published official blobs by compiled digest from
// the public OCI registry. No user account, arbitrary URL, tag resolution,
// credential storage, curl config, or host environment is involved.
const TOKEN_URL: &str = "https://ghcr.io/token?service=ghcr.io&scope=repository%3Agetpaseo%2Fpaseo%3Apull";
// A slow CDN is legitimate for 50 MB layers. Allow ten minutes per blob,
// but don't hold Runtime shutdown waiting for a stalled network read.
struct RegistryReader<'a> {
    out: std::process::ChildStdout,
    cancel: &'a std::sync::atomic::AtomicBool,
}
impl Read for RegistryReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() { return Ok(0); }
        loop {
            active(self.cancel)?;
            let mut fd = libc::pollfd{fd:self.out.as_raw_fd(),events:libc::POLLIN,revents:0};
            // SAFETY: fd holds the owned child's stdout pipe; one valid
            // pollfd is live for this call and no other reader owns it.
            let n=unsafe{libc::poll(&mut fd,1,250)};
            if n<0 {
                let err=io::Error::last_os_error();if err.kind()==io::ErrorKind::Interrupted{continue;}return Err(err);
            }
            if n==0{continue;}
            if fd.revents&(libc::POLLIN|libc::POLLHUP)!=0 {return self.out.read(buf);}
            return Err(bad());
        }
    }
}
fn registry_curl(limit: u64, seconds: u32) -> std::process::Command {
    use std::process::{Command, Stdio};
    let mut curl = Command::new("/usr/bin/curl");
    curl.env_clear().args(["--disable", "--fail", "--silent", "--proto", "=https", "--proto-redir", "=https", "--noproxy", "*", "--connect-timeout", "15", "--speed-time", "30", "--speed-limit", "1024", "--max-time", &seconds.to_string(), "--max-filesize", &limit.to_string(), "--output", "-"])
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    curl
}
fn token_value(bytes: &[u8]) -> io::Result<String> {
    if bytes.len() > 16384 { return Err(bad()); }
    let value: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| bad())?;
    value["token"].as_str().filter(|s| s.len() >= 8 && s.len() <= 8192 && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'+' | b'/' | b'=')))
        .map(str::to_owned).ok_or_else(bad)
}
fn registry_token(cancel: &std::sync::atomic::AtomicBool) -> io::Result<String> {
    active(cancel)?;
    let mut child = registry_curl(16384, 30).args(["--", TOKEN_URL]).spawn()?;
    let result = (|| -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        RegistryReader{out:child.stdout.take().ok_or_else(bad)?,cancel}.take(16385).read_to_end(&mut bytes)?;
        if bytes.len() > 16384 { return Err(bad()); }
        Ok(bytes)
    })();
    if result.is_err() { let _ = child.kill(); }
    let status = child.wait()?;
    if !status.success() { return Err(bad()); }
    active(cancel)?;
    token_value(&result?)
}
fn registry_layer(token: &str, layer: Layer, out: impl Write, cancel: &std::sync::atomic::AtomicBool) -> io::Result<()> {
    use std::process::Stdio;
    active(cancel)?;
    let url = format!("https://ghcr.io/v2/getpaseo/paseo/blobs/sha256:{}", layer.sha);
    // Curl discards Authorization on redirects to other origins (no
    // --location-trusted). The anonymous token stays in the pipe, not argv.
    let mut child = registry_curl(layer.size, 600).args(["--location", "--max-redirs", "5", "--config", "-", "--", &url])
        .stdin(Stdio::piped()).spawn()?;
    let result = (|| {
        let mut input = child.stdin.take().ok_or_else(bad)?;
        writeln!(input, "header = \"Authorization: Bearer {token}\"")?;
        drop(input);
        copy_layer(RegistryReader{out:child.stdout.take().ok_or_else(bad)?,cancel}, out, layer, cancel)
    })();
    if result.is_err() { let _ = child.kill(); }
    let status = child.wait()?;
    result?;
    if !status.success() { return Err(bad()); }
    Ok(())
}

pub(crate) fn cli(args:Vec<OsString>)->Result<()> {
    if args.len()!=2 {return Err(Error::Invalid);}
    let cache=Path::new(&args[1]);
    if cache.file_name()!=Some(OsStr::new("cache")){return Err(Error::Invalid);}
    let root=cache.parent().ok_or(Error::Invalid)?;
    let scope=crate::owner::local_scope::LocalScope::load(root)?;
    let tree=Tree::open(root)?;
    // Match supervisor->owner lock order. Never initialize or import legacy
    // state, and never write while the active native Runtime owns the root.
    let mut locks=Vec::new();
    for name in [".runtime-supervisor.lock",".owner-state.lock"] {
        let f=openat(&tree.fd,OsStr::new(name),libc::O_RDWR|libc::O_NONBLOCK)?;
        if !regular(&f.metadata()?) || f.metadata()?.mode()&0o077!=0 ||
            unsafe{libc::flock(f.as_raw_fd(),libc::LOCK_EX|libc::LOCK_NB)}!=0 {
            return Err(Error::Project("Stop Runtime before preparing its local Paseo cache"));
        }
        locks.push((name,f));
    }
    for (name,f) in &locks{
        if !same(&f.metadata()?,&openat(&tree.fd,OsStr::new(name),libc::O_RDONLY|libc::O_NONBLOCK)?.metadata()?){return Err(Error::Invalid);}
    }
    scope.verify(root)?;
    prepare(Path::new(&args[0]),cache)?;
    scope.verify(root)?;
    println!("{}",serde_json::json!({"state":"verified-cache","component":"relyra-guest-paseo","version":VERSION,"arch":"arm64","installed":false}));
    Ok(())
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test] fn immutable_layer_rejects_bad_size_hash_and_file_identity(){
        use std::os::unix::fs::{DirBuilderExt,symlink};
        let mut nonce=[0u8;16];getrandom::getrandom(&mut nonce).unwrap();
        let root=std::env::temp_dir().canonicalize().unwrap().join(format!("relyra-paseo-pin-{}",crate::hex(&nonce)));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        struct Clean(PathBuf);
        impl Drop for Clean{fn drop(&mut self){let _=fs::remove_dir_all(&self.0);}}
        let _clean=Clean(root.clone());
        let f=root.join("layer");
        let layer=Layer{file:"layer",size:3,sha:"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"};
        let tree=Tree::open(&root).unwrap();
        assert!(open_layer(&tree,layer,true).is_err());
        fs::write(&f,b"abc").unwrap();
        fs::set_permissions(&f,fs::Permissions::from_mode(0o400)).unwrap();
        assert!(open_layer(&tree,layer,true).is_ok());
        fs::hard_link(&f,root.join("other")).unwrap();
        assert!(open_layer(&tree,layer,true).is_err());
        fs::remove_file(root.join("other")).unwrap();
        fs::remove_file(&f).unwrap();
        fs::write(root.join("source"),b"abc").unwrap();
        symlink(root.join("source"),&f).unwrap();
        assert!(open_layer(&tree,layer,true).is_err());
        fs::remove_file(&f).unwrap();
        fs::write(&f,b"bad").unwrap();
        fs::set_permissions(&f,fs::Permissions::from_mode(0o400)).unwrap();
        assert!(open_layer(&tree,layer,true).is_err());
        fs::remove_file(&f).unwrap();
        fs::write(&f,b"abcd").unwrap();
        fs::set_permissions(&f,fs::Permissions::from_mode(0o400)).unwrap();
        assert!(open_layer(&tree,layer,true).is_err());
    }
    #[test] fn public_registry_token_only_accepts_bounded_header_data() {
        assert_eq!(token_value(br#"{"token":"test_token.abc-123=="}"#).unwrap(), "test_token.abc-123==");
        for value in [br#"{"token":"a\nheader = dangerous"}"#.as_slice(), br#"{"token":"bad\"quote"}"#, br#"{"token":""}"#, br#"{"token":42}"#, br#"{"access_token":"unused"}"#] {
            assert!(token_value(value).is_err());
        }
        assert!(token_value(&vec![b'a'; 16385]).is_err());
    }
    #[test] fn transfer_rejects_bad_hash_size_and_cancellation() {
        let layer=Layer{file:"layer",size:3,sha:"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"};
        let cancel=std::sync::atomic::AtomicBool::new(false);
        let mut bytes=Vec::new();
        assert!(copy_layer(&b"abc"[..], &mut bytes, layer, &cancel).is_ok());
        assert_eq!(bytes,b"abc");
        for input in [&b"ab"[..], &b"abcd"[..], &b"bad"[..]]{assert!(copy_layer(input, io::sink(), layer, &cancel).is_err());}
        cancel.store(true,std::sync::atomic::Ordering::Release);
        assert!(copy_layer(&b"abc"[..],io::sink(),layer,&cancel).is_err());
    }
    #[test] fn registry_reader_cancels_stalled_pipe_without_waiting_for_child() {
        use std::{process::{Command,Stdio},sync::atomic::{AtomicBool,Ordering},time::{Duration,Instant}};
        let mut child=Command::new("/bin/sleep").arg("30").stdout(Stdio::piped()).spawn().unwrap();
        let cancel=AtomicBool::new(false);
        let mut reader=RegistryReader{out:child.stdout.take().unwrap(),cancel:&cancel};
        let start=Instant::now();
        std::thread::scope(|scope|{
            scope.spawn(||{std::thread::sleep(Duration::from_millis(50));cancel.store(true,Ordering::Release);});
            assert!(reader.read(&mut [0u8;1]).is_err());
        });
        let _=child.kill();let _=child.wait();
        assert!(start.elapsed()<Duration::from_secs(3));
    }
    #[test] fn exact_release_pins(){
        assert_eq!(LAYERS.iter().map(|l|l.size).sum::<u64>(),95_569_953);
        for l in LAYERS{assert_eq!(l.sha.len(),64);}
    }
}
