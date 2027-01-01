//! Explicit owner-controlled service link, not an arbitrary SSH tunnel.
//! No SSH config changes: each local TCP stream maps to one fixed guest
//! loopback service using the already authenticated, descriptor-pinned exec
//! channel. No provider credentials or account setup; daemon requires a fresh
//! random password, and the per-generation owner owns all child lifetimes.
use super::*;
use std::{io::Write,net::{Ipv4Addr,TcpListener},os::fd::OwnedFd,process::{Child,Stdio},sync::atomic::{AtomicBool,Ordering},thread::JoinHandle};
use serde_json::{json,Value};
const FAIL:Error=Error::Project("Local Paseo connection unavailable; check the staged package and VM SSH");
const LIMIT:usize=8;
// The only admitted remote destination. Input bytes go to the socket, not to
// the shell. The default SSH configuration continues to forbid forwarding.
const STREAM:&str=r#"exec env -i HOME="$HOME" PATH=/usr/bin:/bin "$HOME/.local/share/relyra/paseo-0.22.4/usr/local/bin/node" -e 'const t=require("net").createConnection({host:"127.0.0.1",port:6767});process.stdin.pipe(t);t.pipe(process.stdout);t.on("error",()=>process.exit(1));t.on("close",()=>process.exit(0));process.stdin.on("error",()=>{t.destroy();process.exit(1)})'"#;
// Start the official foreground CLI daemon in a guest-private profile. Pass
// the random daemon password only on stdin (not shell code, argv or logs).
// When the owner closes the SSH input or sends stop, reap the exact child.
const DAEMON:&str=r#"set -eu
umask 077
export PATH=/usr/bin:/bin LC_ALL=C
root="$HOME/.local/share/relyra"
p="$root/paseo-0.22.4"
profile="$root/paseo-home"
node="$p/usr/local/bin/node"
cli="$p/opt/paseo/packages/cli/dist/index.js"
for d in "$HOME" "$HOME/.local" "$HOME/.local/share" "$root" "$p"; do
 test -d "$d" && test ! -L "$d" && test "$(stat -c %u -- "$d")" = "$(id -u)"
 mode=$(stat -c %a -- "$d"); test "$((0$mode & 0022))" -eq 0
done
test -x "$node" && test -f "$cli" && test ! -L "$cli"
test "$("$node" -p 'require(process.argv[1]).version' "$p/opt/paseo/packages/server/package.json")" = 0.22.4
if test ! -e "$profile" && test ! -L "$profile"; then mkdir -m 700 -- "$profile"; fi
test -d "$profile" && test ! -L "$profile" && test "$(stat -c %u -- "$profile")" = "$(id -u)" && test "$(stat -c %a -- "$profile")" = 700
# Refuse an already running or unrelated listener before spawning any daemon.
"$node" -e 'const s=require("net").createServer();s.on("error",()=>process.exit(1));s.listen(6767,"127.0.0.1",()=>s.close())'
exec env -i HOME="$HOME" PATH="$p/usr/local/bin:/usr/bin:/bin" LC_ALL=C PASEO_HOME="$profile" PASEO_LISTEN=127.0.0.1:6767 PASEO_RELAY_ENABLED=false /bin/sh -c '
 set -eu
 IFS= read -r PASEO_PASSWORD
 test "${#PASEO_PASSWORD}" = 48
 case "$PASEO_PASSWORD" in *[!0-9a-f]*) exit 1;; esac
 export PASEO_PASSWORD
 node="$1"; cli="$2"
 "$node" "$cli" daemon run --home "$PASEO_HOME" </dev/null >/dev/null 2>&1 &
 pid=$!
 finish() { trap - EXIT HUP INT TERM; if kill -0 "$pid" 2>/dev/null; then kill "$pid" 2>/dev/null || :; fi; wait "$pid" 2>/dev/null || :; }
 trap finish EXIT
 trap "exit 1" HUP INT TERM
 n=0
 while test "$n" -lt 24; do
   kill -0 "$pid" 2>/dev/null || exit 1
   if timeout 2 "$node" "$cli" --host 127.0.0.1:6767 status --json >/dev/null 2>&1; then
     printf "RELYRA_PASEO_READY\n"; IFS= read -r _ || :; exit 0
   fi
   n=$((n+1)); sleep 1
 done
 exit 1
' relyra-paseo "$node" "$cli"
"#;
struct Managed(Option<Child>);
impl Managed {
    fn new(child:Child)->Self{Self(Some(child))}
    fn child(&mut self)->&mut Child{self.0.as_mut().expect("owned child")}
    fn finished(&mut self)->Result<bool>{match self.child().try_wait(){Ok(Some(_))=>{self.0.take();Ok(true)},Ok(None)=>Ok(false),Err(_)=>std::process::exit(1)}}
    fn close(&mut self){if let Some(mut child)=self.0.take(){if cleanup(&mut child).is_err(){std::process::exit(1);}}}
}
impl Drop for Managed {fn drop(&mut self){self.close();}}
fn launch_daemon(identity:&Identity,password:&str)->Result<Managed>{
    let mut command=identity.fixed_command(DAEMON)?;
    let mut daemon=Managed::new(command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?);
    let stdin=daemon.child().stdin.as_mut().ok_or(FAIL)?;writeln!(stdin,"{password}")?;stdin.flush()?;
    let mut out=daemon.child().stdout.take().ok_or(FAIL)?;nonblocking(out.as_raw_fd())?;
    let until=Instant::now()+Duration::from_secs(40);let mut bytes=Vec::new();
    loop{
        let eof=drain(&mut out,&mut bytes)?;
        if bytes==b"RELYRA_PASEO_READY\n"{identity.check()?;daemon.child().stdout=Some(out);return Ok(daemon);}
        if eof||daemon.finished()?||Instant::now()>=until||!b"RELYRA_PASEO_READY\n".starts_with(&bytes){return Err(FAIL);}
        std::thread::sleep(Duration::from_millis(75));
    }
}
fn worker(identity:Identity,listener:TcpListener,mut daemon:Managed,cancel:Arc<AtomicBool>,alive:Arc<AtomicBool>){
    let mut children=Vec::<Managed>::new();let mut check=Instant::now();
    while !cancel.load(Ordering::Acquire){
        if daemon.finished().unwrap_or(true){break;}
        if Instant::now()>=check{if identity.check().is_err(){break;}check=Instant::now()+Duration::from_secs(1);}
        let mut i=0;while i<children.len(){if children[i].finished().unwrap_or(true){children.swap_remove(i);}else{i+=1;}}
        match listener.accept(){
            Ok((socket,peer)) if peer.ip().is_loopback()&&children.len()<LIMIT=>{
                if identity.check().is_err(){break;}
                if let Ok(other)=socket.try_clone(){
                    let input:OwnedFd=socket.into();let output:OwnedFd=other.into();
                    if let Ok(mut command)=identity.fixed_command(STREAM){
                        if let Ok(child)=command.stdin(Stdio::from(input)).stdout(Stdio::from(output)).stderr(Stdio::null()).spawn(){children.push(Managed::new(child));}
                    }
                }
            }
            Ok((_socket,_))=>{},
            Err(e) if matches!(e.kind(),io::ErrorKind::WouldBlock|io::ErrorKind::Interrupted)=>{},
            Err(_)=>break,
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    drop(listener);alive.store(false,Ordering::Release);drop(children);
    if let Some(child)=daemon.0.as_mut(){
        if let Some(mut input)=child.stdin.take(){let _=input.write_all(b"stop\n");}
        let deadline=Instant::now()+Duration::from_secs(8);
        while !daemon.finished().unwrap_or(true)&&Instant::now()<deadline{std::thread::sleep(Duration::from_millis(50));}
    }
    drop(daemon);
}
pub(crate) struct Link{port:u16,password:String,cancel:Arc<AtomicBool>,alive:Arc<AtomicBool>,thread:Option<JoinHandle<()>>}
impl Link{
    pub(super) fn start(identity:Identity)->Result<Self>{
        identity.check()?;
        let listener=TcpListener::bind((Ipv4Addr::LOCALHOST,0))?;listener.set_nonblocking(true)?;let port=listener.local_addr()?.port();
        let mut secret=[0u8;24];getrandom::getrandom(&mut secret).map_err(|_|Error::Invalid)?;let password=crate::hex(&secret);
        let daemon=launch_daemon(&identity,&password)?;
        let cancel=Arc::new(AtomicBool::new(false));let alive=Arc::new(AtomicBool::new(true));let (c,a)=(cancel.clone(),alive.clone());
        let thread=std::thread::spawn(move||worker(identity,listener,daemon,c,a));
        Ok(Self{port,password,cancel,alive,thread:Some(thread)})
    }
    pub(crate) fn ready(&self)->bool{self.alive.load(Ordering::Acquire)}
    pub(crate) fn owner_view(&self)->Value{if !self.ready(){return json!({"state":"disconnected"});}json!({"state":"ready","host":"127.0.0.1","port":self.port,"password":self.password,"version":"0.22.4","desktop_registered":false})}
    pub(crate) fn close(&mut self){self.cancel.store(true,Ordering::Release);if let Some(worker)=self.thread.take(){if worker.join().is_err(){std::process::exit(1);}}self.alive.store(false,Ordering::Release);}
}
impl Drop for Link{fn drop(&mut self){self.close();}}
#[cfg(test)] mod tests{use super::*;#[test] fn fixed_channel_does_not_authorize_general_forwarding(){assert!(STREAM.contains("host:\"127.0.0.1\",port:6767"));assert!(!STREAM.contains("sudo"));assert!(DAEMON.contains("PASEO_LISTEN=127.0.0.1:6767"));assert!(DAEMON.contains("PASEO_RELAY_ENABLED=false"));assert!(DAEMON.contains("read -r PASEO_PASSWORD"));assert_eq!(LIMIT,8);}}
