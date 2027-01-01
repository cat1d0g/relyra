//! Owner-only, metadata-only installed Paseo selection. Nothing discovered by
//! this module is executed or treated as a connected daemon, grant or proof of
//! publisher signature. Only known upstream desktop/npm layouts are admitted.
use crate::error::{Error, Result};
use serde::Serialize;
use serde_json::{Value, json};
use std::{fs::{self, File, Metadata, OpenOptions}, io::Read, os::unix::fs::{MetadataExt, OpenOptionsExt}, path::{Path, PathBuf}};

const BAD: Error = Error::Project("Paseo installation layout unavailable or unrecognized");
const MAX_METADATA: u64 = 128 * 1024;
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Installation {
    path: String,
    kind: &'static str,
    version: String,
}
pub(crate) fn path_text(s: &str) -> bool {
    !s.is_empty() && s.len() <= 4096 && !s.chars().any(|c| c.is_control()) && Path::new(s).is_absolute()
        && !Path::new(s).components().any(|c| matches!(c, std::path::Component::ParentDir | std::path::Component::CurDir))
}
fn version(s: Option<&str>) -> Result<String> {
    s.filter(|v| !v.is_empty() && v.len() <= 80 && v.as_bytes()[0].is_ascii_digit()
        && v.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c,b'.'|b'-'|b'+'))).map(str::to_owned).ok_or(BAD)
}
fn safe(m: &Metadata, dir: bool, exec: bool) -> bool {
    !m.file_type().is_symlink() && (m.uid() == 0 || m.uid() == unsafe { libc::geteuid() })
        && m.mode() & 0o022 == 0 && (if dir { m.is_dir() } else { m.is_file() && m.len() > 0 && (!exec || m.mode() & 0o111 != 0) })
}
fn stamp(m: &Metadata) -> (u64,u64,u64,u32,u32,i64,i64,i64,i64) {
    (m.dev(),m.ino(),m.len(),m.mode(),m.uid(),m.mtime(),m.mtime_nsec(),m.ctime(),m.ctime_nsec())
}
fn checked(root: &Path, relative: &str, directory: bool, executable: bool) -> Result<PathBuf> {
    if root.canonicalize().map_err(|_| BAD)? != root || !safe(&fs::symlink_metadata(root).map_err(|_| BAD)?,true,false) { return Err(BAD); }
    let mut path = root.to_path_buf();
    let parts=Path::new(relative).components().collect::<Vec<_>>();
    for (i,p) in parts.iter().enumerate() {
        let std::path::Component::Normal(name)=p else { return Err(BAD); };
        path.push(name);
        let last=i+1==parts.len();
        if !safe(&fs::symlink_metadata(&path).map_err(|_| BAD)?,!last||directory,last&&executable) {return Err(BAD);}
    }
    if path.canonicalize().map_err(|_| BAD)? != path { return Err(BAD); }
    Ok(path)
}
fn read_metadata(root: &Path, relative: &str) -> Result<Vec<u8>> {
    let path=checked(root,relative,false,false)?;
    let before=fs::symlink_metadata(&path).map_err(|_| BAD)?;
    if before.len()>MAX_METADATA {return Err(BAD);}
    let file:File=OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW|libc::O_NONBLOCK|libc::O_CLOEXEC).open(&path).map_err(|_| BAD)?;
    if stamp(&file.metadata().map_err(|_| BAD)?)!=stamp(&before) {return Err(BAD);}
    let mut bytes=Vec::new();
    (&file).take(MAX_METADATA+1).read_to_end(&mut bytes).map_err(|_| BAD)?;
    if bytes.len() as u64!=before.len() || stamp(&file.metadata().map_err(|_| BAD)?)!=stamp(&before)
       || stamp(&fs::symlink_metadata(checked(root,relative,false,false)?).map_err(|_| BAD)?)!=stamp(&before) {return Err(BAD);}
    Ok(bytes)
}
#[cfg(target_os="macos")]
fn plist(raw:&[u8])->Result<Value> {
    use std::{io::Write,process::{Command,Stdio}};
    // Feed the bounded descriptor's bytes, not a user-selected command/path,
    // to the stock system plist converter. Only relevant metadata is returned.
    let mut child=Command::new("/usr/bin/plutil").env_clear().args(["-convert","json","-o","-","-"])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|_| BAD)?;
    let result=(||->Result<Value>{
        child.stdin.take().ok_or(BAD)?.write_all(raw).map_err(|_| BAD)?;
        let mut output=Vec::new();child.stdout.take().ok_or(BAD)?.take(MAX_METADATA*2+1).read_to_end(&mut output).map_err(|_| BAD)?;
        if output.len() as u64>MAX_METADATA*2 {return Err(BAD);}
        serde_json::from_slice(&output).map_err(|_| BAD)
    })();
    if result.is_err(){let _=child.kill();}
    if !child.wait().map_err(|_| BAD)?.success(){return Err(BAD);}
    result
}
#[cfg(target_os="macos")]
fn mac_app(root:&Path)->Result<Installation>{
    if root.extension().and_then(|x|x.to_str())!=Some("app"){return Err(BAD);}
    let meta=plist(&read_metadata(root,"Contents/Info.plist")?)?;
    if meta["CFBundleIdentifier"]!="sh.paseo.desktop" || meta["CFBundleExecutable"]!="Paseo" || meta["CFBundlePackageType"]!="APPL" {return Err(BAD);}
    // Recognize the upstream Electron desktop layout, including its supported
    // CLI wrapper/runner and Plugin Helper. A different app variant is not
    // claimed compatible merely because it has a similar name.
    for (file,exec) in [
        ("Contents/MacOS/Paseo",true),
        ("Contents/Resources/bin/paseo",true),
        ("Contents/Resources/app.asar",false),
        ("Contents/Resources/app.asar.unpacked/dist/daemon/node-entrypoint-runner.js",false),
        ("Contents/Frameworks/Paseo Helper (Plugin).app/Contents/MacOS/Paseo Helper (Plugin)",true),
    ] {checked(root,file,false,exec)?;}
    Ok(Installation{path:root.to_str().filter(|s|path_text(s)).ok_or(BAD)?.to_owned(),kind:"desktop-app",version:version(meta["CFBundleShortVersionString"].as_str())?})
}
fn npm_package(root:&Path)->Result<Installation>{
    if root.file_name().and_then(|x|x.to_str())!=Some("cli") || root.parent().and_then(Path::file_name).and_then(|x|x.to_str())!=Some("@getpaseo") || root.parent().and_then(Path::parent).and_then(Path::file_name).and_then(|x|x.to_str())!=Some("node_modules") {return Err(BAD);}
    let meta=crate::strict_json::parse(&read_metadata(root,"package.json")?).map_err(|_| BAD)?;
    if meta["name"]!="@getpaseo/cli" || meta["bin"]["paseo"]!="bin/paseo" || !matches!(meta["repository"]["url"].as_str(),Some("git+https://github.com/getpaseo/paseo.git"|"https://github.com/getpaseo/paseo.git")){return Err(BAD);}
    let executable=checked(root,"bin/paseo",false,true)?;
    checked(root,"dist/index.js",false,false)?;
    Ok(Installation{path:executable.to_str().filter(|s|path_text(s)).ok_or(BAD)?.to_owned(),kind:"npm-cli",version:version(meta["version"].as_str())?})
}
pub(crate) fn inspect(input:&str)->Result<Installation>{
    if !path_text(input){return Err(Error::Invalid);}
    let physical=Path::new(input).canonicalize().map_err(|_| BAD)?;
    // Explicit executable symlinks are accepted only when they resolve to an
    // exact wrapper within a recognized physical layout. Arbitrary executable
    // paths do not become selected, and the canonical target is persisted.
    #[cfg(target_os="macos")]
    {
        if physical.extension().and_then(|s|s.to_str())==Some("app"){return mac_app(&physical);}
        if physical.ends_with("Contents/Resources/bin/paseo"){
            let root=physical.ancestors().nth(4).ok_or(BAD)?;return mac_app(root);
        }
        if physical.ends_with("Contents/MacOS/Paseo"){
            let root=physical.ancestors().nth(3).ok_or(BAD)?;return mac_app(root);
        }
    }
    if cfg!(any(target_os="macos",target_os="linux")) {
        if physical.ends_with("@getpaseo/cli/bin/paseo") { return npm_package(physical.ancestors().nth(2).ok_or(BAD)?); }
        if physical.ends_with("@getpaseo/cli") { return npm_package(&physical); }
    }
    Err(BAD)
}
fn platform()->&'static str {
    if cfg!(target_os="macos"){"macos"}else if cfg!(target_os="linux"){"linux"}else if cfg!(target_os="windows"){"windows"}else{"unsupported"}
}
pub(crate) fn status(home:&Path, selected:Option<&str>)->Value {
    let mut paths:Vec<PathBuf>=Vec::new();
    if cfg!(target_os="macos") { paths.extend([home.join("Applications/Paseo.app"),PathBuf::from("/Applications/Paseo.app"),PathBuf::from("/opt/homebrew/bin/paseo")]); }
    if cfg!(any(target_os="macos",target_os="linux")) {paths.extend([home.join(".local/bin/paseo"),home.join(".npm-global/bin/paseo"),PathBuf::from("/usr/local/bin/paseo"),PathBuf::from("/usr/bin/paseo")]);}
    let mut candidates=Vec::<Installation>::new();
    for path in paths {if let Some(raw)=path.to_str(){if let Ok(candidate)=inspect(raw){if !candidates.iter().any(|c|c.path==candidate.path){candidates.push(candidate);}}}}
    let selected=selected.map(|path|match inspect(path){
        Ok(candidate) if candidate.path==path=>json!({"state":"selected","path":candidate.path,"kind":candidate.kind,"version":candidate.version}),
        _=>json!({"state":"invalid","path":path}),
    });
    json!({"platform":platform(),"selection_supported":cfg!(any(target_os="macos",target_os="linux")),"selected":selected,"candidates":candidates,"connection":"not-checked"})
}
pub(crate) fn canonical_selection(input:&str)->Result<String>{Ok(inspect(input)?.path)}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt,symlink,DirBuilderExt};
    fn root()->PathBuf {let mut r=[0u8;16];getrandom::getrandom(&mut r).unwrap();let p=std::env::temp_dir().canonicalize().unwrap().join(format!("relyra-paseo-host-{}",crate::hex(&r)));fs::DirBuilder::new().mode(0o700).create(&p).unwrap();p}
    fn put(path:&Path,bytes:&[u8],mode:u32){fs::create_dir_all(path.parent().unwrap()).unwrap();fs::write(path,bytes).unwrap();fs::set_permissions(path,fs::Permissions::from_mode(mode)).unwrap();}
    #[test] fn npm_layout_and_symlink_are_checked_without_execution(){
        let base=root();let package=base.join("node_modules/@getpaseo/cli");let bin=package.join("bin/paseo");
        put(&bin,b"#!/bin/sh\nexit 99\n",0o700);put(&package.join("dist/index.js"),b"fixture",0o600);
        let metadata=package.join("package.json");put(&metadata,br#"{"name":"@getpaseo/cli","version":"0.22.4","bin":{"paseo":"bin/paseo"},"repository":{"url":"git+https://github.com/getpaseo/paseo.git"}}"#,0o600);
        let alias=base.join("paseo");symlink(&bin,&alias).unwrap();
        assert_eq!(inspect(alias.to_str().unwrap()).unwrap().path,bin.to_str().unwrap());
        assert_eq!(inspect(package.to_str().unwrap()).unwrap().version,"0.22.4");
        assert!(inspect("relative/paseo").is_err());
        put(&metadata,b"{}",0o600);assert!(inspect(alias.to_str().unwrap()).is_err());
        assert_eq!(status(&base,Some(bin.to_str().unwrap()))["selected"]["state"],"invalid");
        fs::remove_dir_all(base).unwrap();
    }
    #[cfg(target_os="macos")]
    #[test] fn mac_bundle_and_invalid_metadata_checked(){
        let base=root();let app=base.join("Applications/Paseo.app");
        let meta=app.join("Contents/Info.plist");
        put(&meta,br#"<?xml version='1.0' encoding='UTF-8'?><plist version='1.0'><dict><key>CFBundleIdentifier</key><string>sh.paseo.desktop</string><key>CFBundleExecutable</key><string>Paseo</string><key>CFBundlePackageType</key><string>APPL</string><key>CFBundleShortVersionString</key><string>0.22.4</string></dict></plist>"#,0o600);
        for file in ["Contents/MacOS/Paseo","Contents/Resources/bin/paseo","Contents/Resources/app.asar","Contents/Resources/app.asar.unpacked/dist/daemon/node-entrypoint-runner.js","Contents/Frameworks/Paseo Helper (Plugin).app/Contents/MacOS/Paseo Helper (Plugin)"] {put(&app.join(file),b"fixture",0o700);}
        let candidate=inspect(app.to_str().unwrap()).unwrap();assert_eq!(candidate.kind,"desktop-app");
        let link=base.join("paseo");symlink(app.join("Contents/Resources/bin/paseo"),&link).unwrap();assert_eq!(inspect(link.to_str().unwrap()).unwrap().path,candidate.path);
        let view=status(&base,Some(&candidate.path));assert_eq!(view["connection"],"not-checked");assert_eq!(view["selected"]["state"],"selected");
        fs::set_permissions(&meta,fs::Permissions::from_mode(0o666)).unwrap();assert!(inspect(app.to_str().unwrap()).is_err());fs::set_permissions(&meta,fs::Permissions::from_mode(0o600)).unwrap();
        fs::remove_file(&meta).unwrap();symlink(app.join("Contents/Resources/app.asar"),&meta).unwrap();assert!(inspect(app.to_str().unwrap()).is_err());
        fs::remove_dir_all(base).unwrap();
    }
}
