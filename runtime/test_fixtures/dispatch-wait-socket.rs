// Added only to an ephemeral exact first-party guest source copy, never to the
// managed guest executable. Replace just the /dev/virtio open with private
// inherited socketpair fd 0; production wire, exchange_fd, scope, tool gate,
// wait_task and MCP stdio request/response formatting are unchanged.
use super::*;
use std::os::fd::{FromRawFd,OwnedFd};
use std::os::unix::net::UnixStream;
const TASK:&str="acacacacacacacacacacacacacacacac";
const KEY:&str="aabbccddeeff1234";
struct Fixed(File,usize);
impl Exchange for Fixed{
 fn call(&mut self,kind:Option<&str>,parent:&str,key:&str,extra:Value)->Result<Value>{
    if kind!=Some("dispatch-status")||key!=KEY||extra!=json!({"task":TASK})||self.1>=2{return Err("Unexpected fixture request");}
    self.1+=1;
    let id=random_id()?;
    let request=wire(kind,parent,key,extra,&id)?;
    exchange_fd(&mut self.0,&request,&id,Instant::now()+Duration::from_secs(8),MAX_REPLY)
 }
}
#[test]
#[ignore="host test supplies an inherited disposable socketpair, never a virtio device"]
fn existing_wait_task_fixed_peer(){
 let which=std::env::var("LYRA_SYNTHETIC_GUEST_CASE").expect("fixed fixture case required");
 assert!(["allow","poll","worker","wrong-parent","unowned","drift","permission"].contains(&which.as_str()));
 let home=PathBuf::from(std::env::var_os("HOME").unwrap()).canonicalize().unwrap();
 assert_eq!(fs::read(home.join("synthetic-wait-marker")).unwrap(),b"one inert fixture");
 let map=home.join("project-map.json");let work=home.join("projects/fixture");
 let n=unsafe{libc::dup(0)};assert!(n>=0);let stream=unsafe{UnixStream::from_raw_fd(n)};stream.set_nonblocking(true).unwrap();
 let mut x=Fixed(File::from(OwnedFd::from(stream)),0);
 let mut input=serde_json::to_vec(&json!({"jsonrpc":"2.0","id":27,"method":"tools/call","params":{"name":"wait_task","arguments":{"task":TASK}}})).unwrap();input.push(b'\n');
 let mut out=Vec::new();
 serve(&mut x,&Scope{home:&home,map:&map},if which=="wrong-parent"{"unrelated-parent"}else{"fixture-parent"},work.to_str().unwrap(),which=="worker",std::io::Cursor::new(input),&mut out).unwrap();
 let v:Value=serde_json::from_slice(&out).unwrap();assert_eq!(v["id"],27);assert_eq!(v["jsonrpc"],"2.0");
 if which=="worker"{assert_eq!(x.1,0);assert_eq!(v["error"]["message"],"Tool unavailable for this role");return;}
 assert_eq!(x.1,if which=="poll"{2}else{1});
 if ["wrong-parent","unowned","drift"].contains(&which.as_str()){assert_eq!(v["result"]["isError"],true);assert_eq!(v["result"]["content"][0]["text"],"Task unavailable");return;}
 assert_eq!(v["result"]["isError"],false);
 let payload:Value=serde_json::from_str(v["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
 if which=="permission"{assert_eq!(payload,json!({"taskId":TASK,"status":"permission"}));}
 else{assert_eq!(payload,json!({"taskId":TASK,"status":"idle","summary":"fixture terminal report repeated"}));}
}
