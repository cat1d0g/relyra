// Disposable real launcher and sandboxed synthetic version probe.
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {createInterface} from 'node:readline';
import {mkdtempSync,mkdirSync,realpathSync,existsSync,readdirSync,rmSync} from 'node:fs';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
const launcher=join(realpathSync(process.argv[2]),'Lyra.sh');
const base=mkdtempSync(join(realpathSync('/tmp'),'lyra-owner-plans-'));
const home=join(base,'home'),state=join(base,'state'),mcp=join(base,'mcp'),project=join(home,'project');
for(const p of [home,state,mcp,project])mkdirSync(p,{mode:0o700});
let child,exit,passed=false;
async function start(enabled){
 child=spawn(launcher,['0'],{env:{HOME:home,LYRA_RUST_STATE:state,TMPDIR:base,PATH:'/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin',...(enabled?{LYRA_RUST_HOST_SHELL:'1',LYRA_RUST_MCP_TRUST_DIR:mcp}:{})},stdio:['ignore','pipe','inherit']});
 exit=once(child,'exit');const line=await Promise.race([once(createInterface({input:child.stdout}),'line').then(v=>v[0]),exit.then(()=>''),delay(20000,'',{ref:false})]);
 const m=/^Lyra Runtime: (http:\/\/127\.0\.0\.1:\d+)#owner=([a-f0-9]{64})$/.exec(line);assert(m);
 const [,url,key]=m,token=/name="lyra-token" content="([a-f0-9]{64})"/.exec(await(await fetch(url)).text())?.[1];assert(token);
 return async(operation,extra={},ok=true,headers={})=>{const response=await fetch(url+'/api/project',{method:'POST',headers:{Origin:url,'X-Lyra-Token':token,'X-Lyra-Owner':key,'Content-Type':'application/json',...headers},body:JSON.stringify({name:'',operation,...extra}),signal:AbortSignal.timeout(10000)});const body=await response.json();
 if(ok==='race'){
   assert([200,409].includes(response.status),operation+' '+response.status);
   return {code:response.status,body};
 }
 assert.equal(response.ok,ok,operation+' '+response.status+' '+(body.error??''));return body;};
}
async function stop(){if(child.exitCode===null)child.kill('SIGTERM');const [code]=await exit;child=null;assert.equal(code,0);assert(!existsSync(join(state,'.runtime-cleanup-required')));assert.deepEqual(readdirSync(mcp),[]);}
import {writeFileSync,symlinkSync,renameSync,copyFileSync,chmodSync} from "node:fs";
import {createHash} from "node:crypto";
import {execFileSync} from "node:child_process";
import {readFileSync} from "node:fs";
try{
 let api=await start(false);
 const p=(await api('add',{path:project})).key;
 const call=(op,data,ok=true,h)=>api('host-command-'+op,{project:p,...data},ok,h);
 const prepare=(program,args=[],inputs=[],ok=true)=>call('prepare',{spec:{program,args,inputs}},ok);
 const run=async(...spec)=>{const {ticket}=await prepare(...spec);assert(ticket);const r=await call("run",{ticket});await call("run",{ticket},false);assert.equal(r.retry,false);return r};
 const grant=async(path,read,write=false,execute=false,saved=false)=>{
  const {request:{id}}=await api("toolchain-request",{project:p,path,saved,rights:{read,write,execute}});
  await api("toolchain-approve",{project:p,id});return id;
 };
 const cat='/bin/cat',f=join(project,'public.txt'),extra=join(home,'extra'),dir=join(home,'reports');
 mkdirSync(dir,{mode:0o700});
 writeFileSync(f,'abc');writeFileSync(join(project,'.env'),'private');writeFileSync(extra,'external',{mode:0o600});
 await prepare(cat,[],[],false);await stop();api=await start(true);
 await call('prepare',{spec:{program:cat,args:[],inputs:[]}},false,{'X-Lyra-Owner':'wrong'});
 await prepare(cat,[],['.env'],false);
 const spec=[cat,['input0'],['public.txt']];
 let {ticket}=await prepare(...spec);
 // A second owner tab/project cannot replace an outstanding review.
 const secondProject=join(home,"second-review");mkdirSync(secondProject,{mode:0o700});
 const other=(await api("add",{path:secondProject})).key;
 await prepare(cat,[],[],false);
 await call("prepare",{project:other,spec:{program:cat,args:[],inputs:[]}},false);
 assert.equal((await call("cancel",{ticket})).status,"cancelled");
 await call("run",{ticket},false);
 console.log("OK pending Host Shell review cannot be silently replaced across projects/tabs");
 ({ticket}=await prepare(...spec));writeFileSync(f,'changed');await call('run',{ticket},false);
 const r=await run(...spec);assert.equal(r.stdout,'changed',JSON.stringify(r));
 const input="stdout:"+r.receipt;
 const second=join(home,"second");mkdirSync(second,{mode:0o700});
 const q=(await api('add',{path:second})).key;
 await call('prepare',{project:q,spec:{program:cat,args:["input0"],inputs:[input]}},false);
 await prepare(input,[],[],false);
 const next=await prepare(cat,["input0"],[input]);
 assert.equal(next.review.inputs[0].sha256,r.sha256);
 const save={receipt:r.receipt,grant:await grant(dir,false,true),file:'report-test.txt'};
 await call("save",{...save,file:'../bad'},false);await call('save',save);await call('save',save,false);
 await call("run",{ticket:next.ticket},false);
 const lines=await run('/bin/bash',['-c','printf "z\\na\\na\\n"']);
 const ordered=await run('/usr/bin/tail',['-r','input0'],['stdout:'+lines.receipt]);
 assert.equal(ordered.stdout,'a\na\nz\n',JSON.stringify(ordered));
 await prepare(cat,[],['stdout:'+lines.receipt],false);
 const unique=await run('/usr/bin/uniq',['input0'],['stdout:'+ordered.receipt]);
 assert.equal(unique.stdout,'a\nz\n',JSON.stringify(unique));
 assert.equal(readFileSync(join(dir,save.file),'utf8'),'changed');
 const id=await grant(extra,true);
 const g=await run(cat,['input0'],['grant:'+id]);assert.equal(g.stdout,'external');
 await prepare(cat,[],['grant:'+id],false);
 await call("save",{...save,receipt:g.receipt,grant:await grant(dir,false,true)},false);
 assert.equal(readFileSync(join(dir,save.file),'utf8'),'changed');
 assert.equal((await run(cat,[extra])).status,'failed');
 const pipeline=await run('/bin/bash',['-c','/bin/cat input0 | /usr/bin/uniq'],['public.txt']);
 assert.equal(pipeline.stdout,'changed',JSON.stringify(pipeline));
 const scratch=await run('/bin/bash',['-c','printf scratch > "$TMPDIR/out" && /bin/cat "$TMPDIR/out"']);
 assert.equal(scratch.stdout,'scratch',JSON.stringify(scratch));
 assert.equal((await run('/bin/bash',['-c','/bin/cat "$1"','fixture',extra])).status,'failed');
 assert.equal((await run('/bin/bash',['-c',`/bin/sh -c 'printf tamper > "$1"' fixture "$1"`,'fixture',f])).status,'failed');
 assert.equal(readFileSync(f,'utf8'),'changed');
 console.log('OK nested commands inherit filesystem restrictions; approved input and private scratch work');
 // The child must be unable to connect even to an actually listening
 // synthetic loopback socket. No external traffic or real server is used.
 const net=await import("node:net");
 let connected=false;
 const listener=net.createServer(socket=>{connected=true;socket.destroy();});
 await new Promise((resolve,reject)=>{listener.once("error",reject);listener.listen(0,"127.0.0.1",resolve);});
 try{
  const probe=join(home,"net-probe");
  execFileSync("/usr/bin/cc",["-x","c","-","-o",probe],{input:`
  #include <unistd.h>
  #include <sys/socket.h>
  #include <netinet/in.h>
  #include <arpa/inet.h>
  #include <sys/wait.h>
  #include <stdlib.h>
  #include <errno.h>
  #include <stdio.h>
  int main(int argc,char **argv){
   if(argc!=2)return 4;
   pid_t child=fork();
   if(child==0){
    int fd=socket(AF_INET,SOCK_STREAM,0);
    if(fd<0)_exit((errno==EPERM||errno==EACCES)?0:5);
    struct sockaddr_in a={0};
    a.sin_family=AF_INET;a.sin_port=htons(atoi(argv[1]));a.sin_addr.s_addr=htonl(INADDR_LOOPBACK);
    int rc=connect(fd,(struct sockaddr*)&a,sizeof(a));
    _exit(rc<0&&(errno==EPERM||errno==EACCES)?0:6);
   }
   int s=0;if(child<0||waitpid(child,&s,0)<0||!WIFEXITED(s)||WEXITSTATUS(s))return 7;
   puts("child network denied");return 0;
  }`});
  chmodSync(probe,0o700);
  const nr=await run("grant:"+await grant(probe,true,false,true),[String(listener.address().port)]);
  assert.equal(nr.stdout,"child network denied\n",JSON.stringify(nr));assert(!connected);
 }finally{await new Promise(resolve=>listener.close(resolve));}
 console.log("OK child network blocked against real disposable loopback listener");
 const tool=join(home,'program');
 const denial=join(home,"denial");
 execFileSync('/usr/bin/cc',['-x','c','-','-o',denial],{input:`
 #include <spawn.h>
 #include <unistd.h>
 #include <stdio.h>
 #include <sys/wait.h>
 #include <errno.h>
 #include <string.h>
 #include <stdlib.h>
 #include <signal.h>
 int main(int argc,char **argv){
   if(argc>1 && !strcmp(argv[1],"child"))return 0;
   int status=0;
   pid_t child=fork();
   if(child==0)_exit(0);
   if(child<0||waitpid(child,&status,0)<0||!WIFEXITED(status)||WEXITSTATUS(status))return 4;
   char *args[]={argv[0],"child",NULL};char *env[]={NULL};
   int rc=posix_spawn(&child,argv[0],NULL,NULL,args,env);
   if(rc||waitpid(child,&status,0)<0||!WIFEXITED(status)||WEXITSTATUS(status))return 5;
   if(argc>1){
     pid_t worker=fork();
     if(worker==0){sleep(15);_exit(0);}
     if(worker<0)return 9;
     printf("parent pid=%d worker=%d\\n",getpid(),worker);fflush(stdout);
     fputs("stderr open\\n",stderr);fflush(stderr);
     if(!strcmp(argv[1],"race")){usleep(350000);kill(worker,SIGTERM);waitpid(worker,&status,0);return 0;}
     if(!strcmp(argv[1],"timeout")){sleep(15);return 6;}
     for(int i=0;i<100000;i++)fputs("overflow\\n",stdout);
     return 7;
   }
   puts("children supported");
 }`});
 chmodSync(denial,0o700);
 const check=await run("grant:"+await grant(denial,true,false,true));assert.equal(check.stdout,"children supported\n",JSON.stringify(check));
 const interruptible="grant:"+await grant(denial,true,false,true,true);
 const startRun=async mode=>{
  const {ticket}=await prepare(interruptible,[mode]);
  const result=call('run',{ticket});
  return {ticket,result};
 };
 const gone=async r=>{
  const m=/^parent pid=(\d+) worker=(\d+)\n/.exec(r.stdout);assert(m,JSON.stringify(r));
  for(const pid of m.slice(1).map(Number)){
   assert(pid>1);
   const until=Date.now()+1500;
   while(true){try{process.kill(pid,0);}catch(e){assert.equal(e.code,'ESRCH');break;}
    assert(Date.now()<until,'owned worker still alive');await delay(30);}
  }
 };
 const live=await startRun('timeout');
 // Wait past multiple maintenance ticks. The owner must still accept stop.
 await delay(700);
 const exact={ticket:live.ticket};
 await call('stop',exact,false,{'X-Lyra-Owner':'wrong'});
 await call('stop',exact,false,{'X-Lyra-Token':'wrong'});
 await call('stop',{...exact,project:q},false);
 await call('stop',{...exact,pid:1},false);
 await call('stop',{ticket:'wrong'},false);
 const competing=await Promise.all([call('stop',exact,'race'),call('stop',exact,'race')]);
 assert.deepEqual(competing.map(v=>v.code).sort(),[200,409]);
 assert.deepEqual(competing.find(v=>v.code===200).body,{status:'cancelled',retry:false});
 const cancelled=await live.result;
 assert.equal(cancelled.status,'cancelled');assert.equal(cancelled.exit,null);
 assert.equal(cancelled.stderr,'stderr open\n');assert(!cancelled.retry);
 assert.equal(cancelled.receipt,undefined);await gone(cancelled);
 await call('stop',exact,false);await call('run',exact,false);
 console.log('OK owner + ticket + project, concurrent stop once, cancelled, PID gone, no receipt');
 for(const ms of [100,350,500]){
  const trial=await startRun('race');
  await delay(ms);
  await call('stop',exact,false);
  const stop=await call('stop',{ticket:trial.ticket},'race');
  const r=await trial.result;
  assert.equal(r.status,stop.code===200?'cancelled':'complete');
  if(stop.code===200){
   assert.equal(stop.body.status,'cancelled');assert.equal(r.receipt,undefined);
  }else assert(r.receipt);
  // SIGKILL can precede main. The long-running case above requires both markers.
  if(r.status==='complete'||r.stdout)await gone(r);
  await call('stop',{ticket:trial.ticket},false);
  console.log('OK completion/stop',ms,stop.code,r.status);
 }
 // HTTP admission and sandbox setup precede the fixture's 350 ms sleep.
 // Synchronize on the actual run response to guarantee the completion winner.
 const finished=await startRun('race');
 await delay(300);
 await call('stop',exact,false);
 const completed=await finished.result;
 assert.equal(completed.status,'complete');assert(completed.receipt);await gone(completed);
 await call('stop',{ticket:finished.ticket},false);
 assert.equal((await run(cat,['input0'],['stdout:'+completed.receipt])).stdout,completed.stdout);
 console.log('OK late stop refused, completed output remains usable once');
 assert.equal((await run('/bin/bash',['-c','printf next'])).stdout,'next');
 await api("toolchain-revoke",{project:p,id:interruptible.slice(6)});
 for(const status of ['timeout','output_limit']){
  const result=await run("grant:"+await grant(denial,true,false,true),[status]);
  assert.equal(result.status,status);
  assert.equal(result.receipt,undefined);
  if(status==='timeout')assert.equal(result.stderr,'stderr open\n');
  await gone(result);
  assert.equal((await run('/bin/bash',['-c','printf clean'])).stdout,'clean');
  console.log('OK',status,'fork and spawn allowed, owned processes gone, no receipt, clean next launch');
 }
 execFileSync('/usr/bin/cc',['-x','c','-','-o',tool],{input:'#include <stdio.h>\nint main(){puts("synthetic");}'});
 chmodSync(tool,0o700);
 await prepare("grant:"+await grant(tool,true),[],[],false);
 const revoked=await grant(tool,true,false,true,true);
 assert.equal((await run('grant:'+revoked)).stdout,'synthetic\n');
 ({ticket}=await prepare('grant:'+revoked));await api("toolchain-revoke",{project:p,id:revoked});await call("run",{ticket},false);
 await prepare('grant:'+revoked,[],[],false);
 await stop();api=await start(true);
 await prepare('grant:'+revoked,[],[],false);
 console.log('OK saved grant usable before revoke, denied after revoke and owner restart');
 const custom=await run("grant:"+await grant(tool,true,false,true));assert.equal(custom.stdout,"synthetic\n",JSON.stringify(custom));
 execFileSync("/usr/bin/xattr",["-w","com.apple.quarantine","0081;00000000;Synthetic;",tool]);
 await prepare("grant:"+await grant(tool,true,false,true),[],[],false);
 for(const sh of ['/bin/bash','/bin/zsh']){
 const res=await run(sh,['-c','printf hello']);assert.equal(res.stdout,'hello');
 assert.equal((await run(sh,['-c','printf bad > '+join(dir,'no')])).status,'failed'); assert(!existsSync(join(dir,'no')));
 }
 assert.equal((await run('/usr/bin/yes')).status,'output_limit');
 assert.equal((await run('/bin/sleep',['12'])).status,'timeout');
 await stop();passed=true;console.log("OK owner, review, changed input, cancellation, replay, grants, save, isolation, output, timeout");
}finally{if(child)await stop();if(passed||!existsSync(join(state,'.runtime-cleanup-required')))rmSync(base,{recursive:true});}
