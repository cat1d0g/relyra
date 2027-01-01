//! Offline cache for the two exact published official Linux ARM64 layers.
//! No VM access, provider data, network or mutable descriptor trust.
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
    #[test] fn exact_release_pins(){
        assert_eq!(LAYERS.iter().map(|l|l.size).sum::<u64>(),95_569_953);
        for l in LAYERS{assert_eq!(l.sha.len(),64);}
    }
}
