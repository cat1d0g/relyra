// Smoke-test the actual Rust owner and its local Paseo transport, not installed Paseo.
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {createInterface} from 'node:readline';
import {request} from 'node:http';
import {mkdtempSync,mkdirSync,realpathSync,lstatSync,readFileSync,existsSync,rmSync,readdirSync} from 'node:fs';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {makeTransport} from './paseo-skills-plugin/server/transport.mjs';

assert.equal(process.argv.length,3,'pass the clean distribution directory');
const launcher=join(realpathSync(process.argv[2]),'Lyra.sh');
const root=mkdtempSync(join(realpathSync('/tmp'),'lyra-skills-'));
const home=join(root,'home'),state=join(root,'state'),parent=join(home,'local-project'),trust=join(parent,'trust');
for(const p of [home,state,parent,trust])mkdirSync(p,{mode:0o700});
const tokenPath=join(trust,'skills-capability.json'),socketPath=join(trust,'skills.sock');
const call=makeTransport({trustDir:trust});
const env={HOME:home,LYRA_RUST_STATE:state,PATH:'/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin',TMPDIR:root};
let child,exit,passed=false,ownerUrl,ownerKey,browserKey;
async function start(withSkills){
 child=spawn(launcher,['0'],{env:{...env,...(withSkills?{LYRA_RUST_SKILLS_TRUST_DIR:trust}:{})},stdio:['ignore','pipe','inherit']});
 exit=once(child,'exit');
 const line=await Promise.race([once(createInterface({input:child.stdout}),'line').then(v=>v[0]),exit.then(()=>''),delay(20000,'',{ref:false})]);
 const match=/^Lyra Runtime: (http:\/\/127\.0\.0\.1:\d+)#owner=([a-f0-9]{64})$/.exec(line);assert(match);
 [,ownerUrl,ownerKey]=match;browserKey=/name="lyra-token" content="([a-f0-9]{64})"/.exec(await(await fetch(ownerUrl)).text())[1];
}
async function stop(){
 if(child.exitCode===null)child.kill('SIGTERM');
 const [code]=await exit;child=null;assert.equal(code,0);
 assert(!existsSync(tokenPath)&&!existsSync(socketPath),'stale skill endpoint');
 assert(!existsSync(join(state,'.runtime-cleanup-required')));
}
const raw=(op,token)=>new Promise((resolve,reject)=>{
 const body=JSON.stringify(op);
 const req=request({socketPath,path:'/api/skills',method:'POST',agent:false,
  headers:{Host:'localhost','Content-Type':'application/json','Content-Length':Buffer.byteLength(body),...(token?{'X-Lyra-Skills':token}:{})},signal:AbortSignal.timeout(10000)},res=>{res.resume();res.on('end',()=>resolve(res.statusCode));res.on('error',reject);});req.on('error',reject);req.end(body);
});
function getToken(){
 const st=lstatSync(tokenPath),sock=lstatSync(socketPath);
 assert(st.isFile()&&sock.isSocket()&&(st.mode&0o777)===0o600&&(sock.mode&0o777)===0o600);
 const value=JSON.parse(readFileSync(tokenPath,'utf8'));assert.equal(value.version,1);assert.match(value.token,/^[a-f0-9]{64}$/);return value.token;
}
try{
 await start(false);assert(!existsSync(tokenPath)&&!existsSync(socketPath));assert.deepEqual(await call({op:'skills-catalog'}),{error:'unavailable'});await stop();
 await start(true);const prior=getToken();
 const blocked=await fetch(ownerUrl+'/api/project',{method:'POST',headers:{Origin:ownerUrl,'Content-Type':'application/json','X-Lyra-Token':browserKey,'X-Lyra-Owner':ownerKey},body:JSON.stringify({name:'',operation:'add',path:parent})});assert(blocked.status>=400);await blocked.text();
 const wrongSurface=await fetch(ownerUrl+'/api/project',{method:'POST',headers:{Origin:ownerUrl,'Content-Type':'application/json','X-Lyra-Skills':prior},body:JSON.stringify({name:'',operation:'catalog'})});assert.equal(wrongSurface.status,403);await wrongSurface.text();
 assert((await raw({op:'catalog'},null))>=400);assert((await raw({op:'catalog'},'0'.repeat(64)))>=400);
 assert((await raw({op:'import',path:join(home,'not-imported')},prior))>=400);
 assert((await raw({op:'pick-import',kind:'directory',path:join(home,'not-imported')},prior))>=400);
 assert((await raw({op:'pick-import',kind:'zip'},'0'.repeat(64)))>=400);
 assert((await raw({op:'qemu-action',name:'test',action:'start'},prior))>=400);
 const empty=await call({op:'skills-catalog'});assert(Array.isArray(empty.skills)&&empty.skills.some(s=>s.id==='dispatch'));
 const skill={id:'proof',name:'Proof',description:'Synthetic local skill',body:'# Test'};
 assert.deepEqual(await call({op:'save-skill',skill}),{accepted:true});
 assert.deepEqual(await call({op:'set-skill-enabled',id:'proof',enabled:true}),{accepted:true});
 assert((await call({op:'skills-catalog'})).skills.some(s=>s.id==='proof'&&s.enabled));
 await stop();await start(true);const current=getToken();assert.notEqual(prior,current);assert((await raw({op:'catalog'},prior))>=400);
 assert((await call({op:'skills-catalog'})).skills.some(s=>s.id==='proof'&&s.enabled));
 assert.deepEqual(await call({op:'remove-skill',id:'proof'}),{accepted:true});
 assert(!(await call({op:'skills-catalog'})).skills.some(s=>s.id==='proof'));await stop();passed=true;
 console.log('OK: disabled default, explicit trust, real Paseo transport CRUD, denied operations, fresh capability and cleanup');
}finally{
 if(child)await stop();
 if(passed||(!existsSync(tokenPath)&&!existsSync(socketPath)&&!existsSync(join(state,'.runtime-cleanup-required'))))rmSync(root,{recursive:true});
 else console.error('Retained private synthetic fixture',root);
}
