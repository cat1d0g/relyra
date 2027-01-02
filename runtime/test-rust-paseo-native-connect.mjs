// Real fresh offline VM + owner connection API + installed host client.
// Does not use real providers, modify desktop profiles, or change SSH policy.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import {spawn,execFileSync} from 'node:child_process';
import {once} from 'node:events';
import {createInterface} from 'node:readline';
import {createHash} from 'node:crypto';
import {tmpdir} from 'node:os';
import {join,basename} from 'node:path';
import net from 'node:net';
import {setTimeout as delay} from 'node:timers/promises';
const [dist,image,artifacts,hostApp]=process.argv.slice(2);
assert.equal(process.platform,'darwin');assert.equal(process.arch,'arm64');assert.equal(process.argv.length,6);
assert.equal(basename(image),'ubuntu-24.04-minimal-cloudimg-arm64-20261211.img');
const root=fs.mkdtempSync(join(fs.realpathSync(tmpdir()),'relyra-native-paseo-link-'));
const home=join(root,'home'),installation=join(root,'relyra'),state=join(installation,'state'),name='lyra-qemu-paseolink';
fs.mkdirSync(home,{mode:0o700});
const bundle=fs.realpathSync(join(dist,'bundle'));
const pin=createHash('sha256').update(fs.readFileSync(join(bundle,'bundle.json'))).digest('hex');
const env={HOME:home,RELYRA_SHOW_OWNER_LINK:"1",TMPDIR:root,PATH:'/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin'};
let child,exit,api,success=false;
const waitFor=async(f,ms,label)=>{const end=Date.now()+ms;while(Date.now()<end){try{if(await f())return;}catch{}await delay(500);}throw Error(label);};
const isOpen=port=>new Promise(resolve=>{const s=net.connect(port,'127.0.0.1');s.once('connect',()=>{s.destroy();resolve(true);});s.once('error',()=>resolve(false));s.setTimeout(1500,()=>{s.destroy();resolve(false);});});
async function open(){
 execFileSync(join(bundle,'native/lyra-runtime'),['install-layout',bundle,pin,installation],{env,stdio:'pipe'});
 child=spawn(join(installation,'relyra.command'),['0'],{env,stdio:['ignore','pipe','inherit']});exit=once(child,'exit');
 const line=await Promise.race([once(createInterface({input:child.stdout}),'line').then(v=>v[0]),exit.then(()=>''),delay(30000,'',{ref:false})]);
 const m=/^Lyra Runtime: (http:\/\/127\.0\.0\.1:\d+)#owner=([0-9a-f]{64})$/.exec(line);assert(m,'no owner');
 const [,host,key]=m,token=/name="lyra-token" content="([a-f0-9]{64})"/.exec(await(await fetch(host)).text())[1];
 api=async(operation,extras={},expected=200,owner=key)=>{const r=await fetch(host+'/api/project',{method:'POST',headers:{Origin:host,'X-Lyra-Token':token,'X-Lyra-Owner':owner,'Content-Type':'application/json'},body:JSON.stringify({name:'',operation,...extras}),signal:AbortSignal.timeout(240000)});const out=await r.json();assert.equal(r.status,expected,operation+' '+r.status);return out;};
}
const policy=info=>execFileSync('/usr/bin/ssh',['-F',info.config_path,info.alias,"sudo -n /usr/sbin/sshd -T | grep -E '^(disableforwarding|allowtcpforwarding|allowagentforwarding|x11forwarding) '"],{env,encoding:'utf8',timeout:8000});
const checkPolicy=info=>{const p=policy(info);for(const line of ['disableforwarding yes','allowtcpforwarding no','allowagentforwarding no','x11forwarding no'])assert(p.includes(line),line);};
console.log('fixture',root);
try{
 await open();const selected=await api('paseo-host-select',{path:hostApp});assert.equal(selected.selected.state,'selected');
 const cli=join(selected.selected.path,'Contents/Resources/bin/paseo');
 const localEnv={...env,PASEO_HOME:join(home,'paseo-cli')};
 assert.equal(execFileSync(cli,['--version'],{env:localEnv,encoding:'utf8'}).trim(),'0.22.4');
 assert.equal((await api('catalog')).qemu.capabilities.paseo_connection,true);
 await api('qemu-base-prepare',{source:'local',path:fs.realpathSync(image)});
 await api('paseo-cache-prepare',{source:'local',path:fs.realpathSync(artifacts)});
 await api('qemu-create',{name,projects:[],network:'offline',ssh:true,paseo_first_boot:true,cpus:2,memory:4096,disk_gib:16});
 await api('qemu-action',{name,action:'start'});
 const {terminal}=await api('qemu-console-open',{name});let info;
 await waitFor(async()=>{info=(await api('qemu-ssh-info',{name,verify:true})).local_ssh;return info.state==='ready'},180000,'guest SSH unavailable');
 await waitFor(async()=>{const p=(await api('qemu-catalog')).vms.find(v=>v.name===name).preferences.paseo_first_boot;return p?.state==='staged'},180000,'Paseo stage unavailable');
 checkPolicy(info);assert.deepEqual(await api('qemu-paseo-connection-status',{name,terminal}),{state:'disconnected'});
 await api('qemu-paseo-connect',{name,terminal},403,'0'.repeat(64));
 await api('qemu-paseo-connect',{name,terminal:'wrong'},409);
 await api('qemu-paseo-connect',{name,terminal,port:22},400);
 const connect=()=>api('qemu-paseo-connect',{name,terminal});
 const active=await connect();assert.equal(active.state,'ready');assert.equal(active.host,'127.0.0.1');assert.equal(active.desktop_registered,false);assert.match(active.password,/^[a-f0-9]{48}$/);
 assert.deepEqual(await api('qemu-paseo-connection-status',{name,terminal}),active);
 await api('qemu-paseo-connect',{name,terminal},409);
 checkPolicy(info);assert(await isOpen(active.port));
 const endpoint=`127.0.0.1:${active.port}`;
 const call=(password,args,timeout=20000)=>execFileSync(cli,['--host',endpoint,...args],{env:{...localEnv,...(password?{PASEO_PASSWORD:password}:{})},encoding:'utf8',timeout,stdio:['ignore','pipe','pipe']});
 assert.throws(()=>call('wrong-password',['ls','--json'],8000));
 const list=call(active.password,['ls','--json']);assert.doesNotThrow(()=>JSON.parse(list));
 console.log('PASS real official installed client authenticated to native loopback Paseo link; wrong password denied; generic SSH forwarding still off');
 assert.deepEqual(await api('qemu-paseo-disconnect',{name,terminal}),{state:'disconnected'});
 assert(!(await isOpen(active.port)));checkPolicy(info);
 const second=await connect();assert.equal(second.state,'ready');assert.notEqual(second.password,active.password);
 assert(await isOpen(second.port));await api('qemu-action',{name,action:'stop'});assert(!(await isOpen(second.port)));
 await api('qemu-paseo-connection-status',{name,terminal},409);
 await api('qemu-remove',{name});assert.deepEqual((await api('catalog')).qemu.vms,[]);
 child.kill('SIGTERM');assert.equal((await exit)[0],0);child=null;assert(!fs.existsSync(join(state,'.runtime-cleanup-required')));assert.deepEqual(fs.readdirSync(join(state,'host-runtime')),[]);
 success=true;console.log('PASS explicit revoke, password rotation on reconnect, stop revokes listener, clean VM removal');
}finally{
 if(child){try{await api('qemu-action',{name,action:'stop'});}catch{} if(child.exitCode===null)child.kill('SIGTERM');await exit;}
 if(success)fs.rmSync(root,{recursive:true});else console.error('Retained private fixture:',root);
}
