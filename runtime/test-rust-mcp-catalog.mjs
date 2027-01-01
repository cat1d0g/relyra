// Actual clean Runtime + owner-catalog and skills transports. No MCP invocation or GUI.
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {createInterface} from 'node:readline';
import {request} from 'node:http';
import {mkdtempSync,mkdirSync,realpathSync,lstatSync,readFileSync,existsSync,rmSync} from 'node:fs';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {makeTransport as mcpTransport} from './paseo-mcp-catalog-plugin/server/transport.mjs';
import {makeTransport as skillsTransport} from './paseo-skills-plugin/server/transport.mjs';
assert.equal(process.argv.length,3,'pass the clean distribution directory');
const launcher=join(realpathSync(process.argv[2]),'Lyra.sh');
const root=mkdtempSync(join(realpathSync('/tmp'),'lyra-mcp-'));
const home=join(root,'home'),state=join(root,'state'),skills=join(root,'skills'),mcp=join(root,'mcp');
for(const p of [home,state,skills,mcp])mkdirSync(p,{mode:0o700});
const env={HOME:home,LYRA_RUST_STATE:state,PATH:'/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin',TMPDIR:root};
const skillCall=skillsTransport({trustDir:skills}),mcpCall=mcpTransport({trustDir:mcp});
const spec={skills:{socketPath:join(skills,'skills.sock'),capability:join(skills,'skills-capability.json'),route:'/api/skills',header:'X-Lyra-Skills'},mcp:{socketPath:join(mcp,'mcp.sock'),capability:join(mcp,'mcp-capability.json'),route:'/api/mcp-catalog',header:'X-Lyra-Mcp'}};
let child,exit,passed=false;
async function start(enabled){
 child=spawn(launcher,['0'],{env:{...env,...(enabled?{LYRA_RUST_SKILLS_TRUST_DIR:skills,LYRA_RUST_MCP_TRUST_DIR:mcp}:{})},stdio:['ignore','pipe','inherit']});
 exit=once(child,'exit');const line=await Promise.race([once(createInterface({input:child.stdout}),'line').then(v=>v[0]),exit.then(()=>''),delay(20000,'',{ref:false})]);
 assert.match(line,/^Lyra Runtime: http:\/\/127\.0\.0\.1:\d+#owner=[a-f0-9]{64}$/);
}
function noEndpoints(){for(const s of Object.values(spec))assert(!existsSync(s.socketPath)&&!existsSync(s.capability));}
async function stop(){if(child.exitCode===null)child.kill('SIGTERM');const [code]=await exit;child=null;assert.equal(code,0);noEndpoints();assert(!existsSync(join(state,'.runtime-cleanup-required')));}
function token(s){const file=lstatSync(s.capability),sock=lstatSync(s.socketPath);assert(file.isFile()&&sock.isSocket()&&(file.mode&0o777)===0o600&&(sock.mode&0o777)===0o600);const data=JSON.parse(readFileSync(s.capability,'utf8'));assert.match(data.token,/^[a-f0-9]{64}$/);return data.token;}
const raw=(s,data,key,header=s.header,route=s.route)=>new Promise((resolve,reject)=>{
 const body=JSON.stringify(data);let req=request({socketPath:s.socketPath,path:route,method:'POST',agent:false,headers:{Host:'localhost','Content-Type':'application/json','Content-Length':Buffer.byteLength(body),...(key?{[header]:key}:{})},signal:AbortSignal.timeout(10000)},res=>{res.resume();res.on('end',()=>resolve(res.statusCode));res.on('error',reject);});req.on('error',reject);req.end(body);
});
try{
 await start(false);noEndpoints();assert.deepEqual(await mcpCall({op:'catalog'}),{error:'unavailable'});await stop();
 await start(true);const skillToken=token(spec.skills),mcpToken=token(spec.mcp);assert.notEqual(skillToken,mcpToken);
 assert.equal(await raw(spec.mcp,{op:'catalog'},skillToken),403);assert.equal(await raw(spec.skills,{op:'catalog'},mcpToken),403);
 assert.equal(await raw(spec.mcp,{op:'catalog'},mcpToken,'X-Lyra-Skills'),403);
 assert((await raw(spec.mcp,{op:'catalog'},mcpToken,'X-Lyra-Mcp','/api/skills'))>=400);
 assert((await raw(spec.mcp,{op:'pick-register',expected_revision:0,path:home},mcpToken))>=400);
 assert((await raw(spec.mcp,{op:'invoke',server:'x',tool:'run'},mcpToken))>=400);
 assert((await raw(spec.mcp,{op:'allow',server:'x',tool:'run'},mcpToken))>=400);
 const empty=await mcpCall({op:'catalog'});assert.deepEqual(empty,{revision:0,invocation_supported:false,servers:[]});
 assert(Array.isArray((await skillCall({op:'skills-catalog'})).skills));
 await stop();await start(true);const fresh=token(spec.mcp);assert.notEqual(fresh,mcpToken);assert.equal(await raw(spec.mcp,{op:'catalog'},mcpToken),403);assert.deepEqual(await mcpCall({op:'catalog'}),empty);await stop();passed=true;
 console.log('OK: real MCP catalog metadata, both scopes default-off and explicitly enabled, cross-token/route/manifest path/invocation denied, rotation and cleanup');
}finally{if(child)await stop();if(passed||(!Object.values(spec).some(s=>existsSync(s.socketPath)||existsSync(s.capability))&&!existsSync(join(state,'.runtime-cleanup-required'))))rmSync(root,{recursive:true});else console.error('Retained private synthetic fixture',root);}
