// Actual released compiler/client bundle; simulate only the host render hooks.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import {fileURLToPath,pathToFileURL} from 'node:url';
const resources=process.argv[2];assert(resources&&process.versions.electron);
const nm=path.join(resources,'app.asar/node_modules');
const pkg=n=>JSON.parse(fs.readFileSync(path.join(nm,'@getpaseo',n,'package.json'),'utf8'));
const version=pkg('server').version;assert.equal(version,'0.22.4');assert.equal(pkg('plugin').version,version);
const load=p=>import(pathToFileURL(path.join(nm,p)).href);
const {compileDirectoryPlugin}=await load('@getpaseo/server/dist/server/server/plugins/compiler-build.js');
const rpc=await load('@getpaseo/plugin/dist/rpc.js'),zod=await load('zod/index.js');
const {clientBundle,serverBundle,manifest}=await compileDirectoryPlugin(path.dirname(fileURLToPath(import.meta.url)),version);
assert.equal(manifest.id,'lyra-rust-host-shell-request');assert(clientBundle.length&&serverBundle.length);
let currentKey,component,context,stream='live',agent={cwd:'/fixture/project',status:'running',background:false},removed=0;
const states=new Map(),reads=[];
const jsx=(type,props,key)=>({type,props,key});
const modules={'react':{useState(initial){const key=currentKey;if(!states.has(key))states.set(key,initial);return[states.get(key),v=>states.set(key,v)];}},'react/jsx-runtime':{jsx,jsxs:jsx},
 '@getpaseo/plugin':rpc,zod,'@getpaseo/plugin/client/ui':{ComposerPill:'ComposerPill'},
 '@getpaseo/plugin/client':{useAgent(id,select){reads.push(id);return agent?select(agent):null;},useSubscription(contract,input,onEvent){context={contract,input,onEvent};return {status:stream};}}};
const entry=Function('return '+clientBundle)()(name=>{assert(Object.hasOwn(modules,name),name);return modules[name];});
const cleanup=(entry.default??entry)({addComposerPillItem(c){component=c.Component;assert.equal(c.id,'host-shell-submission-status');return()=>removed++;}});
assert.equal(typeof component,'function');
const props={agentId:'fixture-agent',workspaceId:'fixture-workspace',host:{id:'local-host'}};
function render(p=props){context=null;let v=component(p);while(v&&typeof v.type==='function'){currentKey=v.key;v=v.type(v.props);}return v;}
assert.equal(render({...props,workspaceId:undefined}),null);assert.equal(context,null);assert.equal(reads.length,0);
assert.equal(render(),null);assert.deepEqual(context.input,{agentId:props.agentId,workspaceId:props.workspaceId});assert.deepEqual(reads,[props.agentId]);
const first=context;assert.equal(first.contract.event.safeParse({state:'submitted',scope:'secret'}).success,false);assert.equal(first.contract.event.safeParse({state:'pending'}).success,false);
first.onEvent(first.contract.event.parse({state:'submitted'}));let pill=render();assert.equal(pill.type,'ComposerPill');assert.equal(pill.props.disabled,true);assert.match(pill.props.label,/был запрос/);assert.match(pill.props.title,/неизвестно/);assert.equal(pill.props.onPress(),undefined);
stream='error';assert.equal(render(),null);stream='live';context.onEvent({state:'unresolved'});pill=render();assert.match(pill.props.label,/не подтверждена/);assert.equal(pill.props.disabled,true);
// Keys differ on another tab, host, or changed cwd. No previous event state
// is displayed in a different context before its own exact subscription.
assert.equal(render({...props,agentId:'other'}),null);assert.deepEqual(context.input,{agentId:'other',workspaceId:props.workspaceId});
assert.equal(render({...props,host:{id:'different'}}),null);
agent={...agent,cwd:'/fixture/changed'};assert.equal(render(),null);assert.deepEqual(context.input,{agentId:props.agentId,workspaceId:props.workspaceId});
agent={...agent,background:true};assert.equal(render(),null);assert.equal(context,null);
agent=null;assert.equal(render(),null);assert.equal(context,null);cleanup();assert.equal(removed,1);
console.log('PASS: packaged 0.22.4 client compiler, declarative composer pill registration, read-only historical state, hidden on unavailable/disconnected or different context, no action/data/authority. Synthetic hook scheduler, not actual app rendering.');
