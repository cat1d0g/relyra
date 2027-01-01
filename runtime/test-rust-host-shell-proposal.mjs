// Disposable local owner and synthetic non-executing Paseo proposal.
// No provider, agent, VM, external network, installed configuration or real data.
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {createInterface} from 'node:readline';
import {mkdtempSync,mkdirSync,realpathSync,writeFileSync,rmSync,existsSync} from 'node:fs';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {hostShellProposal} from './paseo-host-shell-request-plugin/shared/proposal.mjs';
import {parseHostShellProposal} from './ui/app.js';

const launcher=join(realpathSync(process.argv[2]),'Lyra.sh');
const root=mkdtempSync(join(realpathSync('/tmp'),'lyra-shell-proposal-'));
const [home,state,project]=['home','state','project'].map(n=>join(root,n));
for(const d of [home,state,project])mkdirSync(d,{mode:0o700});
const input=join(project,'data.txt');writeFileSync(input,'initial synthetic\n');
const owner=spawn(launcher,['0'],{env:{HOME:home,LYRA_RUST_STATE:state,LYRA_RUST_HOST_SHELL:'1',TMPDIR:root,
 PATH:'/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin'},stdio:['ignore','pipe','inherit']});
const exited=once(owner,'exit');
try{
 const line=await Promise.race([once(createInterface({input:owner.stdout}),'line').then(v=>v[0]),exited.then(()=>''),delay(20000,'',{ref:false})]);
 const m=/^Lyra Runtime: (http:\/\/127\.0\.0\.1:\d+)#owner=([a-f0-9]{64})$/.exec(line);assert(m,'isolated owner did not start');
 const [,url,key]=m;
 const token=/name="lyra-token" content="([a-f0-9]{64})"/.exec(await(await fetch(url)).text())?.[1];assert(token);
 const source=await(await fetch(url+'/app.js')).text();assert(source.includes('host-shell-proposal'));
 const api=async(op,extra,ok=true,headers={})=>{
  const response=await fetch(url+'/api/project',{method:'POST',headers:{Origin:url,'X-Lyra-Token':token,'X-Lyra-Owner':key,
   'Content-Type':'application/json',...headers},body:JSON.stringify({name:'',operation:op,...extra}),signal:AbortSignal.timeout(10000)});
  assert.equal(response.ok,ok,op+' '+response.status);return response.json();
 };
 const p=(await api('add',{path:project})).key;
 const raw=hostShellProposal({version:1,type:'host-shell-proposal',status:'draft-not-executed',
  source:{agent:'synthetic-agent',workspace:'synthetic-workspace',cwd:'/home/ubuntu/projects/fixture'},
  spec:{program:'/bin/cat',args:['input0'],inputs:['data.txt']}});
 const draft=parseHostShellProposal(JSON.stringify(raw));assert.deepEqual(raw,draft);
 // A draft is not a native ticket or credential. There is no agent execution
 // endpoint. A caller without the authenticated owner cannot prepare.
 const scope={project:p,spec:draft.spec};
 await api('host-command-prepare',scope,false,{'X-Lyra-Owner':'no-owner'});
 await api('host-command-prepare',{...scope,draft},false);
 await api('host-command-run',{project:p,ticket:'draft-not-executed'},false);
 // Only a separate owner action can create the normal exact, fresh plan.
 let prepared=await api('host-command-prepare',scope);
 assert.equal(prepared.status,'awaiting_owner');assert.equal(prepared.review.project,project);
 assert.deepEqual(prepared.review.args,['input0']);assert.equal(prepared.review.inputs[0].alias,'input0');
 assert(!Object.hasOwn(prepared,'stdout'));
 writeFileSync(input,'changed synthetic\n');
 await api('host-command-run',{project:p,ticket:prepared.ticket},false);
 prepared=await api('host-command-prepare',scope);
 assert.equal(prepared.status,'awaiting_owner');assert(!Object.hasOwn(prepared,'stdout'));
 // Synthetic owner's second explicit action through native route.
 const result=await api('host-command-run',{project:p,ticket:prepared.ticket});
 assert.equal(result.status,'complete');assert.equal(result.stdout,'changed synthetic\n');
 await api('host-command-run',{project:p,ticket:prepared.ticket},false);
 console.log('PASS: new owner UI served, draft codec, no owner authority, no draft execution; native plan separately prepared and confirmed, changed input and replay rejected.');
}finally{
 if(owner.exitCode===null&&owner.signalCode===null)owner.kill('SIGTERM');
 const [code]=await exited;assert.equal(code,0);assert(!existsSync(join(state,'.runtime-cleanup-required')));
 rmSync(root,{recursive:true});
}
