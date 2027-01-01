import test from 'node:test';
import assert from 'node:assert/strict';
import {isPublicHttps,isSkillImportPath,isSkillMainPath} from './shared/extensions-config.mjs';
import {readFileSync} from 'node:fs';
import {pathToFileURL} from 'node:url';
// Exercise the actual host RPC validator, replacing only Paseo's registration
// helper with identity. Zod is already available through dispatcher-sdk.
const source=readFileSync(new URL('./shared/delegation-ui.ts',import.meta.url),'utf8')
 .replace("import {defineRpc} from '@getpaseo/plugin';",'const defineRpc = value => value;')
 .replace("import {z} from 'zod';",`import {z} from ${JSON.stringify(process.env.LYRA_TEST_ZOD?pathToFileURL(process.env.LYRA_TEST_ZOD).href:new URL('../dispatcher-sdk/node_modules/zod/index.js',import.meta.url).href)};`)
 .replace("import {isPublicHttps,isSkillImportPath,isSkillMainPath} from './extensions-config.mjs';",`import {isPublicHttps,isSkillImportPath,isSkillMainPath} from ${JSON.stringify(new URL('./shared/extensions-config.mjs',import.meta.url).href)};`)
 .replace(/^export type .*$/gm,'');
const {delegationUi}=await import('data:text/javascript;base64,'+Buffer.from(source).toString('base64'));
const config={id:'fixture',name:'Fixture',enabled:false,transport:'stdio',command:'/usr/bin/python3',args:['-m','fixture'],network:false};
const base={vm:'lyra-qemu-test',parent:'parent_1',id:'a'.repeat(32),project:'fixture-project',title:'Preview',task:'Nonsecret preview',expiresAt:Date.now()+75000};
test('owner MCP config validation accepts only explicit valid stdio arguments',()=>{
 const input={op:'save-mcp',config};assert.deepEqual(delegationUi.input.parse(input),input);
 for(const mod of [{command:'python3'},{command:'/usr/bin/python3\n'},{env:{SECRET:'secret'}},{headers:{}},{args:'-m fixture'},{id:'../secret'},{transport:'http'}])assert(!delegationUi.input.safeParse({op:'save-mcp',config:{...config,...mod}}).success);
});
test('extension public output omits argv, env, and headers even if backend returns them',()=>{
 const row={...config,argc:2,envKeys:['TOKEN'],always:['find'],env:{TOKEN:'secret'},headers:{Authorization:'secret'}};
 const {servers}=delegationUi.output.parse({servers:[row],skills:[]});
 assert.deepEqual(servers,[{id:row.id,name:row.name,enabled:false,transport:'stdio',command:row.command,network:false,argc:2,envKeys:['TOKEN'],always:['find']}]);
 assert(!JSON.stringify(servers).includes('secret'));
});
test('mixed pending list keeps old delegation shape and distinguishes MCP',()=>{
 const delegation={...base,target:base.vm,provider:'codex'};
 const mcp={...base,kind:'mcp',server:'fixture',tool:'find',argumentsJson:'{"query":"test"}'};
 assert.deepEqual(delegationUi.output.parse({pending:[delegation,mcp]}),{pending:[delegation,mcp]});
 assert(!delegationUi.output.safeParse({pending:[{...base,kind:'mcp',server:'fixture',tool:'find'}]}).success);
 for(const choice of ['allow','deny','always']) assert(delegationUi.input.safeParse({op:'answer',vm:base.vm,parent:base.parent,id:base.id,choice}).success);
});
test('skills and per-tool revoke have strict owner input',()=>{
 const skill={id:'fixture',name:'Fixture',description:'Description',body:'Instructions',providers:['codex']};
 assert(delegationUi.input.safeParse({op:'save-skill',skill}).success);
 assert(!delegationUi.input.safeParse({op:'save-skill',skill:{...skill,builtin:true}}).success);
 assert(delegationUi.input.safeParse({op:'revoke-mcp',id:'fixture',tool:'find'}).success);
 assert(delegationUi.input.safeParse({op:'revoke-mcp',id:'fixture'}).success);
 assert(!delegationUi.input.safeParse({op:'revoke-mcp',id:'fixture',tool:''}).success);
});

test('HTTPS config rejects local endpoints and URL credentials, and does not accept stdio fields',()=>{
 const remote={id:'remote',name:'Remote',enabled:false,transport:'http',url:'https://example.com/mcp'};
 assert(delegationUi.input.safeParse({op:'save-mcp',config:remote}).success);
 for(const mod of [{url:'http://example.com/mcp'},{url:'https://localhost/mcp'},{url:'https://127.0.0.1/mcp'},{url:'https://192.168.1.1/mcp'},{url:'https://secret@example.org/'},{url:'https://example.org/?token=secret'},{url:'https://example.org:8443'},{command:'/usr/bin/python3'},{network:true}])assert(!delegationUi.input.safeParse({op:'save-mcp',config:{...remote,...mod}}).success);
 assert(!isPublicHttps('https://[::1]/mcp'));
 assert(delegationUi.output.safeParse({servers:[{...remote,always:[]}],skills:[]}).success);
});

test('skill import accepts only a local absolute path plus optional safe relative markdown',()=>{
 const path='/Users/example/Example skill.zip';
 for(const row of [{op:'import-skill',path},{op:'import-skill',path,main:'nested/SKILL.md'}])assert.deepEqual(delegationUi.input.parse(row),row);
 for(const p of ['https://example.com/skill.zip','~/skill','../skill','/Users/example/../skill','/','/Users/example/skill\n'])assert(!delegationUi.input.safeParse({op:'import-skill',path:p}).success);
 for(const main of ['../SKILL.md','/SKILL.md','folder//SKILL.md','folder/../SKILL.md','folder/SKILL.txt','folder\\SKILL.md'])assert(!delegationUi.input.safeParse({op:'import-skill',path,main}).success);
 assert(!delegationUi.input.safeParse({op:'import-skill',path,enable:true}).success);
 assert(isSkillImportPath('/Users/example/folder/'));assert(isSkillMainPath('instruction.MD'));
});
test('imported skill list returns package metadata, never asset bodies or source path',()=>{
 const row={id:'fixture',name:'Fixture',description:'Imported',enabled:false,builtin:false,bundle:{main:'SKILL.md',files:3,bytes:1024,root:'/private/secret'},body:'should-not-be-sent',sourcePath:'/Users/example/secret'};
 const output=delegationUi.output.parse({servers:[],skills:[row]});
 assert.deepEqual(output.skills,[{id:row.id,name:row.name,description:row.description,enabled:false,builtin:false,bundle:{main:'SKILL.md',files:3,bytes:1024}}]);
 assert(!delegationUi.output.safeParse({servers:[],skills:[{...row,bundle:{main:'../SKILL.md',files:3,bytes:1024}}]}).success);
 assert(delegationUi.output.safeParse({servers:[],skills:[{...row,bundle:undefined,body:'Normal text skill'}]}).success);
});

test('async import jobs preserve status metadata and reject invalid IDs or states',()=>{
 const job={id:'a'.repeat(32),state:'queued'};
 assert.deepEqual(delegationUi.output.parse({importJob:job}),{importJob:job});
 assert.deepEqual(delegationUi.input.parse({op:'import-skill-status',id:job.id}),{op:'import-skill-status',id:job.id});
 assert(!delegationUi.input.safeParse({op:'import-skill-status',id:'invalid'}).success);
 const complete={...job,state:'complete'};
 assert.deepEqual(delegationUi.output.parse({servers:[],skills:[],importJob:complete}),{servers:[],skills:[],importJob:complete});
 assert(!delegationUi.output.safeParse({importJob:{...job,state:'lost'}}).success);
 assert(!delegationUi.output.safeParse({servers:[],skills:[{id:'sample',name:'Sample',description:'D',enabled:false,bundle:{main:'SKILL.md',files:1,bytes:512*1024*1024+1}}]}).success);
});

test('removing a managed skill is an explicit strict owner operation',()=>{
 assert.deepEqual(delegationUi.input.parse({op:'remove-skill',id:'fixture'}),{op:'remove-skill',id:'fixture'});
 for(const row of [{op:'remove-skill',id:'../secret'},{op:'remove-skill',id:'fixture',path:'/Users/example/source'},{op:'remove-skill',id:'fixture',deleteOriginal:true}])assert(!delegationUi.input.safeParse(row).success);
});


test('port approval and owner forward management preserve the exact scope',()=>{
 const base={vm:'lyra-qemu-test',parent:'fixture',id:'a'.repeat(32),project:'/home/ubuntu/projects/test',title:'Проброс порта',task:'VM 3000 → Host 4000',expiresAt:12345};
 const row={...base,kind:'port'};
 assert.deepEqual(delegationUi.output.parse({pending:[row]}),{pending:[row]});
 assert.deepEqual(delegationUi.input.parse({op:'close-forward',vm:base.vm,id:base.id}),{op:'close-forward',vm:base.vm,id:base.id});
 const forward={id:base.id,vm:base.vm,direction:'vm_to_host',protocol:'http',source_port:3000,listen_port:4000,expiresAt:12345};
 assert.deepEqual(delegationUi.output.parse({servers:[],skills:[],forwards:[forward]}),{servers:[],skills:[],forwards:[forward]});
 assert(!delegationUi.input.safeParse({op:'close-forward',vm:base.vm,id:base.id,port:4000}).success);
});

test('worktree capability RPC is strict and rejects contradictory results',()=>{
 const request={op:'worktree-capability',cwd:'/home/ubuntu/projects/example'};
 assert.deepEqual(delegationUi.input.parse(request),request);
 assert(!delegationUi.input.safeParse({...request,hostPath:'/tmp/path'}).success);
 const capability={worktreeCapability:{worktree:false,reason:'runtime-unavailable'}};
 assert.deepEqual(delegationUi.output.parse(capability),capability);
 assert(!delegationUi.output.safeParse({worktreeCapability:{worktree:true,reason:'read-only'}}).success);
 assert(!delegationUi.output.safeParse({worktreeCapability:{worktree:false,reason:'none'}}).success);
});

test('project catalog RPC accepts no user-chosen state path and exposes only bounded projection',()=>{
 assert.deepEqual(delegationUi.input.parse({op:'project-catalog'}),{op:'project-catalog'});
 assert(!delegationUi.input.safeParse({op:'project-catalog',path:'/Users/person/secret'}).success);
 const row={id:'a'.repeat(32),name:'Explicit project',cwd:'/home/ubuntu/common/folder/course',active:true,git:true,worktree:false,reason:'runtime-unavailable'};
 assert.deepEqual(delegationUi.output.parse({projectCatalog:[row]}),{projectCatalog:[row]});
 assert(!delegationUi.output.safeParse({projectCatalog:[{...row,hostPath:'/Users/person/secret'}]}).success);
});
