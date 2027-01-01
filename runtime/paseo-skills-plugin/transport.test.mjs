import test from 'node:test';
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {mkdirSync,mkdtempSync,writeFileSync,chmodSync,unlinkSync,symlinkSync,rmSync,realpathSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {once} from 'node:events';
import {join} from 'node:path';
import {makeTransport} from './server/transport.mjs';
import {inputAllowed,resultAllowed} from './shared/protocol.mjs';
const token='f'.repeat(64),id='a'.repeat(32);
const definition={id:'fixture',name:'Fixture',description:'Synthetic',body:'Offline only'};
const skill={...definition,builtin:false,enabled:false,providers:[]},catalog={revision:0,skills:[skill]};
test('closed request schema and per-operation response schema',()=>{
 assert(inputAllowed({op:'save-skill',skill:definition}));
 assert(inputAllowed({op:'skills-catalog'}));
 assert(inputAllowed({op:'import-skill-status',id}));
 for(const v of [{op:'catalog'},{op:'import-skill',path:'/private/file'},{op:'save-skill',skill:{...definition,builtin:true}},{op:'save-skill',skill:{...definition,id:'dispatch'}},{op:'save-skill',skill:{...definition,body:'😀'.repeat(5000)}},{op:'remove-skill',id:'fixture',path:'/tmp'}])
  assert(!inputAllowed(v));
 assert(resultAllowed({op:'skills-catalog'},catalog));
 assert(!resultAllowed({op:'skills-catalog'},{...catalog,token}));
 assert(!resultAllowed({op:'skills-catalog'},{revision:0,skills:[{...skill,body:undefined}]}));
 assert(!resultAllowed({op:'import-skill-status',id},{importJob:{id:'b'.repeat(32),state:'complete'}}));
 assert(!resultAllowed({op:'save-skill',skill:definition},catalog));
});
test('explicit Unix fixture only, no default, malformed links, insecure modes or scope escalation',async()=>{
 const base=mkdtempSync(join(realpathSync(tmpdir()),'ls-test-')),dir=join(base,'trust'),socket=join(dir,'skills.sock'),file=join(dir,'skills-capability.json');
 mkdirSync(dir,{mode:0o700});
 let calls=[],response=catalog,status=200;
 const server=createServer((req,res)=>{
  assert.equal(req.method,'POST');assert.equal(req.url,'/api/skills');assert.equal(req.headers.host,'localhost');assert.equal(req.headers['x-lyra-skills'],token);assert.equal(req.headers.origin,undefined);
  let raw='';req.on('data',c=>{raw+=c});req.on('end',()=>{calls.push(JSON.parse(raw));res.writeHead(status,{'Content-Type':'application/json'});res.end(JSON.stringify(response));});
 });
 try{
  server.listen(socket);await once(server,'listening');chmodSync(socket,0o600);writeFileSync(file,JSON.stringify({version:1,token}),{mode:0o600});
  const call=makeTransport({trustDir:dir});
  assert.deepEqual(await makeTransport()({op:'skills-catalog'}),{error:'unavailable'});
  assert.deepEqual(await call({op:'skills-catalog'}),catalog);assert.deepEqual(calls.at(-1),{op:'catalog'});
  response={accepted:true};assert.deepEqual(await call({op:'save-skill',skill:definition}),response);assert.deepEqual(calls.at(-1),{op:'save',skill:definition});
  assert.deepEqual(await call({op:'set-skill-enabled',id:'fixture',enabled:true}),response);assert.deepEqual(calls.at(-1),{op:'set-enabled',id:'fixture',enabled:true});
  assert.deepEqual(await call({op:'remove-skill',id:'fixture'}),response);assert.deepEqual(calls.at(-1),{op:'remove',id:'fixture'});
  response={importJob:{id,state:'complete'}};assert.deepEqual(await call({op:'import-skill-status',id}),response);assert.deepEqual(calls.at(-1),{op:'import-status',id});
  status=403;assert.deepEqual(await call({op:'skills-catalog'}),{error:'denied'});status=409;assert.deepEqual(await call({op:'skills-catalog'}),{error:'stale'});status=200;
  response={revision:0,skills:[skill],token};assert.deepEqual(await call({op:'skills-catalog'}),{error:'unavailable'});
  response={revision:0,skills:[{...skill,body:'x'.repeat(1050000)}]};assert.deepEqual(await call({op:'skills-catalog'}),{error:'unavailable'});
  const count=calls.length;
  assert.deepEqual(await call({op:'import-skill',path:'/secret'}),{error:'denied'});
  chmodSync(file,0o644);assert.deepEqual(await call({op:'skills-catalog'}),{error:'unavailable'});chmodSync(file,0o600);
  chmodSync(socket,0o660);assert.deepEqual(await call({op:'skills-catalog'}),{error:'unavailable'});chmodSync(socket,0o600);
  chmodSync(dir,0o755);assert.deepEqual(await call({op:'skills-catalog'}),{error:'unavailable'});chmodSync(dir,0o700);
  unlinkSync(file);const other=join(base,'elsewhere');writeFileSync(other,JSON.stringify({version:1,token}),{mode:0o600});symlinkSync(other,file);
  assert.deepEqual(await call({op:'skills-catalog'}),{error:'unavailable'});
  assert.equal(calls.length,count);
 }finally{await new Promise(r=>server.close(r));rmSync(base,{recursive:true});}
});
test('picker only accepts kind, receives job receipt or exact cancellation/timeout',async()=>{
 const base=mkdtempSync(join(realpathSync(tmpdir()),'ls-picker-')),dir=join(base,'trust'),socket=join(dir,'skills.sock'),file=join(dir,'skills-capability.json');
 mkdirSync(dir,{mode:0o700});
 let calls=[],status=200,response={importJob:{id,state:'running'}};
 const server=createServer((req,res)=>{
  assert.equal(req.method,'POST');assert.equal(req.url,'/api/skills');assert.equal(req.headers.host,'localhost');assert.equal(req.headers['x-lyra-skills'],token);
  let raw='';req.on('data',x=>raw+=x);req.on('end',()=>{calls.push(JSON.parse(raw));res.writeHead(status);res.end(JSON.stringify(response));});
 });
 try{
  server.listen(socket);await once(server,'listening');chmodSync(socket,0o600);writeFileSync(file,JSON.stringify({version:1,token}),{mode:0o600});
  const call=makeTransport({trustDir:dir}),pick=kind=>call({op:'pick-import-skill',kind});
  for(const kind of ['directory','zip']){
   assert.deepEqual(await pick(kind),response);assert.deepEqual(calls.at(-1),{op:'pick-import',kind});
  }
  for(const input of [{op:'pick-import-skill',kind:'zip',path:'/private/file.zip'},{op:'pick-import-skill',kind:'directory',main:'secret.md'},{op:'pick-import-skill',kind:'file'},{op:'pick-import',kind:'zip'},{op:'import-skill',path:'/private/file.zip'}]){
   assert.deepEqual(await call(input),{error:'denied'});
  }
  assert.equal(calls.length,2);
  status=409;response={error:'cancelled'};assert.deepEqual(await pick('zip'),response);
  status=408;response={error:'timeout'};assert.deepEqual(await pick('directory'),response);
  status=409;response={error:'other'};assert.deepEqual(await pick('zip'),{error:'stale'});
  status=200;response={importJob:{id,state:'running'},path:'/private/file.zip'};assert.deepEqual(await pick('directory'),{error:'unavailable'});
  response={importJob:{id,state:'failed',error:'Invalid package'}};assert.deepEqual(await pick('zip'),response);
  assert.equal(calls.length,7);
 }finally{await new Promise(r=>server.close(r));rmSync(base,{recursive:true});}
});
