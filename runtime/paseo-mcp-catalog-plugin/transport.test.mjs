import test from 'node:test';
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {mkdirSync,mkdtempSync,writeFileSync,chmodSync,unlinkSync,symlinkSync,rmSync,realpathSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {once} from 'node:events';
import {join} from 'node:path';
import {makeTransport} from './server/transport.mjs';
import {inputAllowed,resultAllowed} from './shared/protocol.mjs';
import {endpointStatusLabel} from './client/endpoint-status.mjs';
const token='f'.repeat(64),hash='a'.repeat(64);
const tool={name:'test_tool',description:'Declared only',inputSchema:{type:'object',properties:{title:{type:'string'}}},declaration_sha256:hash,permission:'unverified'};
const row={id:'fixture',name:'Fixture',description:'Offline metadata',source:'owner-manifest',manifest_sha256:hash,enabled_intent:false,invocation_supported:false,tools:[tool]};
const catalog={revision:0,invocation_supported:false,servers:[row]};
const inspect={op:'endpoint-status',server:row.id,expected_revision:0};
const endpointView={revision:0,server:row.id,endpoint_status:'pinned',invocation_supported:false};
const pick={op:'pick-register',expected_revision:0},toggle={op:'set-enabled',server:row.id,enabled:true,expected_revision:1},revoke={op:'revoke-tool',server:row.id,tool:tool.name,expected_revision:2},remove={op:'remove',server:row.id,expected_revision:3};
test('strict declared catalog schema, closed actions and revisions',()=>{
 for(const v of [{op:'catalog'},inspect,pick,toggle,revoke,remove])assert(inputAllowed(v));
 for(const v of [{op:'pick-register',expected_revision:0,path:'/tmp/private.json'},{op:'pick-register',expected_revision:0,command:'test'},{op:'catalog',path:'/tmp'},{op:'call-tool',server:'fixture',tool:'test_tool'},{op:'allow',id:'fixture',tool:'test_tool'},{op:'set-enabled',server:'fixture',enabled:true},{...toggle,expected_revision:2**53},{...toggle,expected_revision:-1},{...toggle,id:'fixture'},{...revoke,tool:'../x'},{...revoke,tool:'x y'}])assert(!inputAllowed(v));
 for(const v of [catalog,{...catalog,revision:1}])assert(resultAllowed({op:'catalog'},v));
 for(const v of [{...catalog,invocation_supported:true},{...catalog,servers:[{...row,invocation_supported:true}]},{...catalog,servers:[{...row,url:'https://example.test/'}]},{...catalog,servers:[{...row,tools:[{...tool,permission:'allowed'}]}]},{...catalog,servers:[{...row,tools:[{...tool,inputSchema:{type:'object',description:'x'.repeat(25000)}}]}]},{...catalog,servers:[row,row]}])assert(!resultAllowed({op:'catalog'},v));
 assert(!resultAllowed(toggle,catalog));
 assert(!inputAllowed({...inspect,path:'/tmp/private'}));
 assert(!inputAllowed({...inspect,server:'../fixture'}));
 for(const endpoint_status of ['pinned','not-configured','unavailable'])assert(resultAllowed(inspect,{...endpointView,endpoint_status}));
 for(const v of [{...endpointView,server:'other'},{...endpointView,revision:1},{...endpointView,endpoint_status:'connected'},{...endpointView,invocation_supported:true},{...endpointView,path:'/tmp/private'},{...endpointView,token},catalog])assert(!resultAllowed(inspect,v));
 assert(!resultAllowed({op:'catalog'},endpointView));
});
test('endpoint UI labels are snapshots, not live status or permission',()=>{
 const receivedAt='20:35:10';
 for(const status of ['pinned','not-configured','unavailable']){
  const label=endpointStatusLabel({status,receivedAt});
  assert(label.includes('Последний ответ ('+receivedAt+')'));
  assert(label.includes('Это не текущий статус соединения.'));
 }
 assert.equal(endpointStatusLabel(), 'Состояние локального socket не проверено.');
 assert.equal(endpointStatusLabel({status:'connected',receivedAt}), 'Состояние локального socket не проверено.');
});
test('synthetic Unix MCP owner bridge only: exact wire, cancellation, stale, and separate scope',async()=>{
 const base=mkdtempSync(join(realpathSync(tmpdir()),'lmcp-')),dir=join(base,'trust'),socket=join(dir,'mcp.sock'),file=join(dir,'mcp-capability.json');
 mkdirSync(dir,{mode:0o700});let calls=[],status=200,response=catalog;
 const server=createServer((req,res)=>{
  assert.equal(req.method,'POST');assert.equal(req.url,'/api/mcp-catalog');assert.equal(req.headers.host,'localhost');assert.equal(req.headers['x-lyra-mcp'],token);assert.equal(req.headers.origin,undefined);assert.equal(req.headers['x-lyra-skills'],undefined);assert.equal(req.headers['x-lyra-owner'],undefined);
  let raw='';req.on('data',x=>raw+=x);req.on('end',()=>{calls.push(JSON.parse(raw));res.writeHead(status);res.end(JSON.stringify(response));});
 });
 try{
  server.listen(socket);await once(server,'listening');chmodSync(socket,0o600);writeFileSync(file,JSON.stringify({version:1,token}),{mode:0o600});
  const call=makeTransport({trustDir:dir});assert.deepEqual(await makeTransport()({op:'catalog'}),{error:'unavailable'});
  assert.deepEqual(await call({op:'catalog'}),catalog);
  response=endpointView;assert.deepEqual(await call(inspect),endpointView);assert.deepEqual(calls.at(-1),inspect);
  response={...endpointView,server:'other'};assert.deepEqual(await call(inspect),{error:'unavailable'});
  response={...endpointView,invocation_supported:true};assert.deepEqual(await call(inspect),{error:'unavailable'});
  status=409;response={error:'MCP catalog operation unavailable'};assert.deepEqual(await call(inspect),{error:'stale'});
  status=403;assert.deepEqual(await call(inspect),{error:'denied'});status=200;
  for(const [request,view] of [[pick,{...catalog,revision:1}],[toggle,{...catalog,revision:2,servers:[{...row,enabled_intent:true}]}],[revoke,{...catalog,revision:3,servers:[{...row,tools:[{...tool,permission:'revoked'}]}]}],[remove,{...catalog,revision:4,servers:[]}]]){response=view;assert.deepEqual(await call(request),view);assert.deepEqual(calls.at(-1),request);}
  status=409;response={error:'cancelled'};assert.deepEqual(await call(pick),response);
  status=408;response={error:'timeout'};assert.deepEqual(await call(pick),response);
  status=409;response={error:'conflict'};assert.deepEqual(await call(toggle),{error:'stale'});
  status=403;assert.deepEqual(await call({op:'catalog'}),{error:'denied'});
  status=200;response={...catalog,token};assert.deepEqual(await call({op:'catalog'}),{error:'unavailable'});
  response={...catalog,servers:[{...row,description:'x'.repeat(1050000)}]};assert.deepEqual(await call({op:'catalog'}),{error:'unavailable'});
  const count=calls.length;
  assert.deepEqual(await call({op:'pick-register',expected_revision:4,path:'/private/mcp.json'}),{error:'denied'});
  assert.deepEqual(await call({op:'call-tool'}),{error:'denied'});
  chmodSync(file,0o644);assert.deepEqual(await call({op:'catalog'}),{error:'unavailable'});chmodSync(file,0o600);
  chmodSync(socket,0o660);assert.deepEqual(await call({op:'catalog'}),{error:'unavailable'});chmodSync(socket,0o600);
  chmodSync(dir,0o755);assert.deepEqual(await call({op:'catalog'}),{error:'unavailable'});chmodSync(dir,0o700);
  unlinkSync(file);const other=join(dir,'skills-capability.json');writeFileSync(other,JSON.stringify({version:1,token}),{mode:0o600});
  assert.deepEqual(await call({op:'catalog'}),{error:'unavailable'});
  symlinkSync(other,file);assert.deepEqual(await call({op:'catalog'}),{error:'unavailable'});
  assert.equal(calls.length,count);
 }finally{await new Promise(r=>server.close(r));rmSync(base,{recursive:true});}
});
