// Explicit disposable VM proof: verified new guest package, narrowly scoped
// SSH forward to Paseo only, official bundled Mac client, synthetic chat.
// This does not register with the user's working Paseo or use provider accounts.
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
const [dist,image,artifacts,testClient,hostApp]=process.argv.slice(2);
assert.equal(process.platform,'darwin');assert.equal(process.arch,'arm64');
assert.equal(process.argv.length,7);assert.equal(basename(image),'ubuntu-24.04-minimal-cloudimg-arm64-20261211.img');
assert.equal(createHash('sha256').update(fs.readFileSync(testClient)).digest('hex'),'59914e717163870baa9651a388f70637cf72850e0ad5213249ccd808da360e59');
const root=fs.mkdtempSync(join(fs.realpathSync(tmpdir()),'relyra-paseo-connected-proof-'));
const home=join(root,'home'),installation=join(root,'relyra'),state=join(installation,'state'),name='lyra-qemu-paseolink';
fs.mkdirSync(home,{mode:0o700});
const bundle=fs.realpathSync(join(dist,'bundle'));
const pin=createHash('sha256').update(fs.readFileSync(join(bundle,'bundle.json'))).digest('hex');
const env={HOME:home,RELYRA_SHOW_OWNER_LINK:"1",TMPDIR:root,PATH:'/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin'};
const guestRoot='/home/ubuntu/relyra-paseo-connection-test';
const guestP='/home/ubuntu/.local/share/relyra/paseo-0.22.4';
const guestFake=guestP+'/opt/paseo/packages/server/dist/server/server/test-utils/fake-agent-client.js';
let runtime, runtimeExit, guest, tunnel, localDaemon, success=false,api,info;
const kill=async p=>{if(!p||p.exitCode!==null||p.signalCode!==null)return;const done=once(p,'exit');p.kill('SIGTERM');await Promise.race([done,delay(5000)]);if(p.exitCode===null&&p.signalCode===null){p.kill('SIGKILL');await done;}};
async function open(){
  execFileSync(join(bundle,'native/lyra-runtime'),['install-layout',bundle,pin,installation],{env,stdio:'pipe'});
  runtime=spawn(join(installation,'relyra.command'),['0'],{env,stdio:['ignore','pipe','inherit']});runtimeExit=once(runtime,'exit');
  const line=await Promise.race([once(createInterface({input:runtime.stdout}),'line').then(v=>v[0]),runtimeExit.then(()=>''),delay(30000,'',{ref:false})]);
  const m=/^Lyra Runtime: (http:\/\/127\.0\.0\.1:\d+)#owner=([0-9a-f]{64})$/.exec(line);assert(m,'no owner');
  const [,host,key]=m,token=/name="lyra-token" content="([a-f0-9]{64})"/.exec(await(await fetch(host)).text())[1];
  api=async(operation,extras={},expected=200)=>{const r=await fetch(host+'/api/project',{method:'POST',headers:{Origin:host,'X-Lyra-Token':token,'X-Lyra-Owner':key,'Content-Type':'application/json'},body:JSON.stringify({name:'',operation,...extras}),signal:AbortSignal.timeout(240000)});const out=await r.json();assert.equal(r.status,expected,operation+' '+JSON.stringify(out));return out;};
}
const sshArgs=(...args)=>['-F',info.config_path,info.alias,...args];
const ssh=(command,input)=>execFileSync('/usr/bin/ssh',sshArgs(command),{input,encoding:'utf8',timeout:30000,env,stdio:['pipe','pipe','pipe']});
const getPort=async()=>{const server=net.createServer();await new Promise((ok,fail)=>{server.once('error',fail);server.listen(0,'127.0.0.1',ok);});const port=server.address().port;await new Promise(ok=>server.close(ok));return port;};
const waitFor=async(f,ms,label)=>{const end=Date.now()+ms;while(Date.now()<end){try{if(await f())return;}catch{}await delay(500);}throw Error(label);};
const guestScript=String.raw`import fs from 'node:fs';import path from 'node:path';import {pathToFileURL} from 'node:url';import {once} from 'node:events';
const [base,paseoHome]=process.argv.slice(2);const load=p=>import(pathToFileURL(path.join(base,p)).href);
const {createPaseoDaemon}=await load('@getpaseo/server/dist/server/server/bootstrap.js');const {BuiltinPluginLoader}=await load('@getpaseo/server/dist/server/server/plugins/builtin/index.js');const {createTestAgentClients}=await load('@getpaseo/server/dist/server/server/test-utils/fake-agent-client.js');const {default:pino}=await load('pino/pino.js');
fs.mkdirSync(paseoHome,{mode:0o700});const config={listen:'127.0.0.1:6767',paseoHome,daemonVersion:'0.22.4',corsAllowedOrigins:[],hostnames:[],mcpEnabled:false,mcpDebug:false,agentClients:createTestAgentClients({supportsMcpServers:false}),agentStoragePath:path.join(paseoHome,'agents'),relayEnabled:false,relayEndpoint:'relay.paseo.sh:443',appBaseUrl:'https://app.paseo.sh',voiceLlmProvider:null,voiceLlmProviderExplicit:false,voiceLlmModel:null,pluginsEnabled:false,plugins:{}};
const daemon=await createPaseoDaemon(config,pino({level:'warn'}),{builtinPlugins:new BuiltinPluginLoader(undefined,[]),lazyTerminalWorker:true,startOwnerListener:async()=>null});
try{await daemon.start();console.log('RELYRA_DAEMON_READY');await once(process.stdin,'data');}finally{process.stdin.pause();await daemon.stop();await daemon.agentManager.flush();console.log('RELYRA_DAEMON_STOPPED');}`;
const originalConfig='PasswordAuthentication no\nKbdInteractiveAuthentication no\nPermitRootLogin no\nAuthenticationMethods publickey\nAllowUsers ubuntu\nDisableForwarding yes\nAllowAgentForwarding no\nX11Forwarding no\nAllowTcpForwarding no\nGatewayPorts no\nPermitTunnel no\nPermitUserEnvironment no\n';
const limitedConfig=originalConfig.replace('DisableForwarding yes','DisableForwarding no').replace('AllowTcpForwarding no','AllowTcpForwarding local\nPermitOpen 127.0.0.1:6767\nAllowStreamLocalForwarding no\nPermitListen none');
console.log('fixture',root);
try{
 await open();const selected=await api('paseo-host-select',{path:hostApp});assert.equal(selected.selected.state,'selected');assert.equal(selected.selected.kind,'desktop-app');assert.equal(selected.connection,'not-checked');
 const cli=join(selected.selected.path,'Contents/Resources/bin/paseo');
 const hostHome=join(home,'paseo-local');fs.mkdirSync(hostHome,{mode:0o700});
 const localEnv={...env,PASEO_HOME:hostHome,PASEO_RELAY_ENABLED:'false'};
 const call=(args,t=30000)=>execFileSync(cli,args,{env:localEnv,encoding:'utf8',timeout:t,stdio:['ignore','pipe','pipe']});
 assert.equal(call(['--version']).trim(),'0.22.4');
 await api('qemu-base-prepare',{source:'local',path:fs.realpathSync(image)});
 await api('paseo-cache-prepare',{source:'local',path:fs.realpathSync(artifacts)});
 await api('qemu-create',{name,projects:[],network:'offline',ssh:true,paseo_first_boot:true,cpus:2,memory:4096,disk_gib:16});
 await api('qemu-action',{name,action:'start'});
 await waitFor(async()=>{info=(await api('qemu-ssh-info',{name,verify:true})).local_ssh;return info.state==='ready'},180000,'guest SSH not ready');
 await waitFor(async()=>{const p=(await api('qemu-catalog')).vms.find(v=>v.name===name).preferences.paseo_first_boot;return p?.state==='staged'},180000,'guest stage not ready');
 assert.equal(ssh(`test -x ${guestP}/usr/local/bin/node && test ! -f ${guestFake} && ${guestP}/usr/local/bin/node -p 'require(process.argv[1]).version' ${guestP}/opt/paseo/packages/server/package.json`).trim(),'0.22.4');
 console.log('PASS new offline VM and first-boot verified Linux Paseo');
 ssh(`umask 077; mkdir -m 700 ${guestRoot} && mkdir -p ${guestP}/opt/paseo/packages/server/dist/server/server/test-utils && cat > ${guestFake} && test $(sha256sum ${guestFake} | cut -d' ' -f1) = 59914e717163870baa9651a388f70637cf72850e0ad5213249ccd808da360e59`,fs.readFileSync(testClient));
 ssh(`umask 077; cat > ${guestRoot}/daemon.mjs`,Buffer.from(guestScript));
 guest=spawn('/usr/bin/ssh',sshArgs(`env -i HOME=/home/ubuntu TMPDIR=${guestRoot} PATH=${guestP}/usr/local/bin:/usr/bin:/bin ${guestP}/usr/local/bin/node ${guestRoot}/daemon.mjs ${guestP}/opt/paseo/node_modules ${guestRoot}/paseo-home`),{env,stdio:['pipe','pipe','pipe']});
 let guestLog='';guest.stdout.on('data',d=>{guestLog+=d;});guest.stderr.on('data',d=>{fs.appendFileSync(join(root,'guest-daemon.log'),d,{mode:0o600});});
 await waitFor(()=>guestLog.includes('RELYRA_DAEMON_READY'),30000,'guest Paseo daemon not ready');
 assert.equal(ssh('sudo -n cat /etc/ssh/sshd_config.d/01-lyra-local.conf'),originalConfig);
 const originalPort=await getPort();
 const sshForward=(from,to)=>spawn('/usr/bin/ssh',['-F',info.config_path,'-o','ClearAllForwardings=no','-o','ExitOnForwardFailure=yes','-N','-L',`127.0.0.1:${from}:127.0.0.1:${to}`,info.alias],{env,stdio:['ignore','ignore','pipe']});
 const blocked=sshForward(originalPort,6767);blocked.stderr.on('data',()=>{});
 try{await delay(750);assert.throws(()=>call(['--host',`127.0.0.1:${originalPort}`,'ls','--json'],8000));}finally{await kill(blocked);}
 console.log('PASS default SSH forwarding denied');
 // This is an explicit test-only owner change inside the disposable Linux VM.
 // Do not widen default SSH policy or alter the installed product/old VMs.
 ssh(`umask 077; cat > ${guestRoot}/sshd.conf; sudo -n install -m 600 ${guestRoot}/sshd.conf /etc/ssh/sshd_config.d/01-lyra-local.conf && sudo -n /usr/sbin/sshd -t && sudo -n systemctl reload ssh`,Buffer.from(limitedConfig));
 const effective=ssh("sudo -n /usr/sbin/sshd -T | grep -E '^(allowtcpforwarding|permitopen|allowagentforwarding|x11forwarding|allowstreamlocalforwarding|permitlisten) '");
 for(const row of ['allowtcpforwarding local','permitopen 127.0.0.1:6767','allowagentforwarding no','x11forwarding no','allowstreamlocalforwarding no','permitlisten none'])assert(effective.includes(row));
 const port=await getPort();tunnel=sshForward(port,6767);tunnel.stderr.on('data',d=>fs.appendFileSync(join(root,'tunnel.log'),d,{mode:0o600}));
 const endpoint=`127.0.0.1:${port}`;
 await waitFor(()=>{try{call(['--host',endpoint,'ls','--json'],5000);return true;}catch{return false;}},30000,'host CLI cannot connect');
 console.log('PASS official installed Mac CLI connects to guest over pinned SSH fixed endpoint');
 const rejectedPort=await getPort();const badForward=sshForward(rejectedPort,22);let denial='';badForward.stderr.on('data',d=>{denial+=d;});
 try{await delay(500);await new Promise(resolve=>{const c=net.connect(rejectedPort,'127.0.0.1');c.on('error',resolve);c.on('close',resolve);c.setTimeout(3000,()=>{c.destroy();resolve();});c.on('connect',()=>c.write('probe'));});await waitFor(()=>denial.includes('administratively prohibited'),5000,'other guest port not explicitly rejected');}finally{await kill(badForward);}
 console.log('PASS other guest port remains denied');
 const reply=call(['--host',endpoint,'run','--provider','codex/gpt-5.4-mini','--mode','default','--cwd',guestRoot,'--title','Synthetic first chat','--wait-timeout','30s','--json','respond with exactly: RELYRA_LINK_OK'],60000);
 fs.writeFileSync(join(root,'chat-result.json'),reply,{mode:0o600});const result=JSON.parse(reply);assert.equal(result.status,'completed');assert.equal(typeof result.agentId,'string');
 const timeline=call(['--host',endpoint,'logs',result.agentId,'--filter','text','--json'],20000);fs.writeFileSync(join(root,'timeline.json'),timeline,{mode:0o600});
 const rows=JSON.parse(timeline);const containsExact=x=>typeof x==='string'?x.trim()==='RELYRA_LINK_OK':x&&typeof x==='object'&&Object.values(x).some(containsExact);
 assert(containsExact(rows),'exact synthetic reply absent from timeline');
 console.log('PASS first synthetic chat sent from installed Mac CLI and reply returned');
 // Save the registration only in separate temporary daemon on host.
 const hostPort=await getPort();const hostEndpoint=`127.0.0.1:${hostPort}`;
 const hostDaemonEnv={...localEnv,PASEO_LISTEN:hostEndpoint,PASEO_RELAY_ENABLED:'false'};
 localDaemon=spawn(cli,['daemon','run','--home',hostHome],{env:hostDaemonEnv,stdio:['ignore','pipe','pipe']});
 localDaemon.stdout.on('data',d=>fs.appendFileSync(join(root,'host-daemon.log'),d,{mode:0o600}));localDaemon.stderr.on('data',d=>fs.appendFileSync(join(root,'host-daemon.log'),d,{mode:0o600}));
 await waitFor(()=>{try{call(['--host',hostEndpoint,'host','ls','--json'],5000);return true;}catch{return false;}},30000,'local fixture Paseo daemon not ready');
 const registered=JSON.parse(call(['--host',hostEndpoint,'host','add',endpoint,'--label','relyra-test','--json']));
 const regId=registered.registrationId??registered.id;assert.equal(typeof regId,'string');
 await waitFor(()=>{try{const list=call(['--host',hostEndpoint,'host','ls','--json']);return list.includes(regId)&&list.includes('connected');}catch{return false;}},30000,'host registration not connected');
 console.log('PASS installed Mac daemon registered connected guest in isolated profile');
 call(['--host',hostEndpoint,'host','rm',regId,'--json']);await kill(localDaemon);localDaemon=null;
 await kill(tunnel);tunnel=null;guest.stdin.write('stop\n');await waitFor(()=>guestLog.includes('RELYRA_DAEMON_STOPPED'),10000,'guest daemon failed to stop');await kill(guest);guest=null;
 ssh(`printf '%s' '${Buffer.from(originalConfig).toString('base64')}' | base64 -d > ${guestRoot}/sshd.conf && sudo -n install -m 600 ${guestRoot}/sshd.conf /etc/ssh/sshd_config.d/01-lyra-local.conf && sudo -n /usr/sbin/sshd -t && sudo -n systemctl reload ssh`);
 await api('qemu-action',{name,action:'stop'});await api('qemu-remove',{name});assert.deepEqual((await api('catalog')).qemu.vms,[]);
 runtime.kill('SIGTERM');assert.equal((await runtimeExit)[0],0);runtime=null;assert(!fs.existsSync(join(state,'.runtime-cleanup-required')));success=true;console.log('PASS clean removal, original SSH policy restored, no working accounts touched');
}finally{
 await kill(localDaemon);await kill(tunnel);await kill(guest);if(runtime){try{await api('qemu-action',{name,action:'stop'});}catch{} await kill(runtime);}if(success)fs.rmSync(root,{recursive:true});else console.error('Retained private fixture:',root);
}
