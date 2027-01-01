import test from "node:test";
import assert from "node:assert/strict";
import {makeInventory,groupProjects,projectPath,selectableModels,collectPages,createChat,isLyraHost} from "./client/catalog.mjs";
const host={serverId:"srv_a",label:"lyra-qemu-a"};
const path="/home/ubuntu/projects/re-lyra";
const ws={id:"w1",name:"re-lyra",title:"re-lyra",workspaceDirectory:path,workspaceKind:"directory"};
const chat={id:"a1",cwd:path+"/runtime",status:"closed",title:"Test",updatedAt:"2026-12-24"};
const snapshot={entries:[{provider:"codex",status:"ready",enabled:true,models:[{id:"gpt-model",label:"Model",thinkingOptions:[{id:"high",label:"High"}]},{id:"bad",isSelectable:false}]},{provider:"disabled",status:"ready",enabled:false,models:[{id:"no"}]}]};
test("registered roots only and closed nonarchived history",()=>{const p=makeInventory(host,[ws,{...ws,id:"w2",title:"different",name:"different"}],[chat,{...chat,id:"a2",archivedAt:"now"},{id:"a3",cwd:"/tmp"}]);assert.equal(p.length,1);assert.equal(p[0].workspaceId,"w1");assert.equal(p[0].chats[0].id,"a1");assert.equal(p[0].chats.length,1);assert.equal(projectPath(path+"/../bad"),null);assert.equal(isLyraHost(host),true);assert.equal(isLyraHost({label:"host"}),false)});
test("ambiguous roots cannot create; group hosts without merging identities",()=>{const p=makeInventory(host,[ws,{...ws,id:"w2"}],[]);assert.equal(p[0].workspaceId,null);const g=groupProjects([...p,...makeInventory({...host,serverId:"srv_b"},[ws],[])]);assert.equal(g.length,1);assert.deepEqual(g[0].targets.map(x=>x.hostId),["srv_a","srv_b"])});
test("pagination",async()=>{const rows=await collectPages(async({page})=>page.cursor?{entries:[2],pageInfo:{hasMore:false}}:{entries:[1],pageInfo:{hasMore:true,nextCursor:"p2"}});assert.deepEqual(rows,[1,2])});
test("select only ready models and preserve native model identifier",()=>{assert.equal(selectableModels(snapshot).length,1);assert.equal(selectableModels(snapshot)[0].key,"codex/gpt-model")});
test("creation uses a fresh registered root and creates one dedicated workspace without prompt or permission overrides",async()=>{
 const id="66b56d4e-ebf4-455d-bd2a-0cf58990132f";let calls=0;
 const api={workspaces:{ref:wid=>({refresh:async()=>({...ws,id:wid,projectId:"p1"})}),
 create:async opts=>{
  calls++;assert.deepEqual(opts,{source:{kind:"directory",path,projectId:"p1"},title:"New",metadata:{"lyra.chat-workspace":true,"lyra.root-agent":id},idempotencyKey:"key",background:false,agent:{agentId:id,cwd:path,config:{provider:"codex/gpt-model",thinkingOptionId:"high"},title:"New",metadata:{"lyra.mode-history":"tracking"}}});
  return {current:()=>({id:"dedicated",workspaceDirectory:path,metadata:{"lyra.root-agent":id}})};
 }},agents:{ref:()=>({id,refresh:async()=>({agent:{id,workspaceId:"dedicated",cwd:path}})})},providers:{snapshot:async()=>snapshot}};
 const model=selectableModels(snapshot)[0];
 assert.equal((await createChat(api,{workspaceId:"w1",path},model,"high","New","key",id)).id,id);
 await assert.rejects(createChat(api,{workspaceId:"w1",path:"/home/ubuntu/projects/else"},model,"high","","key2",id));assert.equal(calls,1);
 const roots=makeInventory(host,[ws,{...ws,id:"dedicated",metadata:{"lyra.chat-workspace":true}}],[]);
 assert.equal(roots[0].workspaceId,"w1");
});
test("root workspace title awaits first message; manual agent title is retained",async()=>{
 const id="66b56d4e-ebf4-455d-bd2a-0cf58990132f", opts=[];
 const api={workspaces:{ref:wid=>({refresh:async()=>({...ws,id:wid,projectId:"p1"})}),create:async o=>{opts.push(o);return {current:()=>({id:"dedicated",workspaceDirectory:path,metadata:{"lyra.root-agent":id}})};}},agents:{ref:()=>({id,refresh:async()=>({agent:{id,workspaceId:"dedicated",cwd:path}})})},providers:{snapshot:async()=>snapshot}};
 const model=selectableModels(snapshot)[0];await createChat(api,{workspaceId:"w1",path},model,"high","","a",id);
 assert.equal(Object.hasOwn(opts[0],"title"),false);assert.equal(opts[0].agent.title,undefined);assert.equal(opts[0].agent.metadata["lyra.workspace-first-title"],true);
 await createChat(api,{workspaceId:"w1",path},model,"high","Manual","b",id);assert.equal(opts[1].title,"Manual");assert.equal(opts[1].agent.title,"Manual");assert.equal(opts[1].agent.metadata["lyra.workspace-first-title"],undefined);
});
import {ModeHistory,isFullMode} from "./client/mode-history.mjs";
test("mode indicator hides only for observed full chat; never after a nonfull mode",()=>{
 const h=new ModeHistory(), full={id:"a1",provider:"codex",currentModeId:"full-access"};
 h.online("vm");assert.equal(h.hidden("vm",full),false);h.begin("vm",full);assert.equal(h.hidden("vm",full),true);
 assert.equal(h.observe("vm",{...full,currentModeId:"read-only"}),true);
 assert.equal(h.hidden("vm",full),false);h.observe("vm",full);assert.equal(h.hidden("vm",full),false);
});
test("missing history, disconnection, or unconfirmed mode never hide selector",()=>{
 const h=new ModeHistory(), full={id:"a2",provider:"codex",currentModeId:"full-access"};
 h.online("vm");h.begin("vm",{...full,currentModeId:null});assert.equal(h.hidden("vm",full),false);
 h.observe("vm",full);assert.equal(h.hidden("vm",full),true);h.disconnect("vm");h.online("vm");h.observe("vm",full);assert.equal(h.hidden("vm",full),false);
 assert.equal(isFullMode("other","full-access"),false);
});

test("metadata keeps observed exception across reload",()=>{const h=new ModeHistory(), a={id:"a",provider:"codex",currentModeId:"full-access",metadata:{"lyra.mode-history":"tracking"}};h.online("vm");h.restore("vm",a);assert.equal(h.hidden("vm",a),true);h.restore("vm",{...a,currentModeId:"read-only"});assert.equal(h.needsPersist("vm",a),true);const other=new ModeHistory();other.online("vm");other.restore("vm",{...a,metadata:{"lyra.mode-history":"varied"}});assert.equal(other.hidden("vm",a),false)});

import {groupModels} from "./client/catalog.mjs";
test("models grouped by provider without duplicate labels; search across vendors",()=>{
 const rows=[{provider:"codex",providerLabel:"Codex",id:"a",label:"Astra",key:"codex/a"},{provider:"claude",providerLabel:"Claude",id:"s",label:"Sonnet",key:"claude/s"},{provider:"codex",providerLabel:"Codex",id:"b",label:"Sol",key:"codex/b"}];
 const groups=groupModels(rows);assert.deepEqual(groups.map(g=>[g.label,g.models.length]),[["Codex",2],["Claude",1]]);assert.deepEqual(groupModels(rows,"codex sol")[0].models.map(m=>m.key),["codex/b"]);assert.equal(groupModels(rows,"missing").length,0);
});

import {isNativeWorkspaceRoute} from "./client/native-mode.mjs";
test("native mode presentation is confined to the active host and workspace",()=>{
 assert.equal(isNativeWorkspaceRoute("/h/srv-a/workspace/wks-a","srv-a","wks-a"),true);
 assert.equal(isNativeWorkspaceRoute("/h/srv-b/workspace/wks-a","srv-a","wks-a"),false);
 assert.equal(isNativeWorkspaceRoute("/h/srv-a/workspace/wks-b","srv-a","wks-a"),false);
 assert.equal(isNativeWorkspaceRoute("/h/srv-a/plugin/lyra-chat-preview/surface/chat","srv-a","wks-a"),false);
});

test("archive inventory separates archived chats by project and host without restoring them",()=>{
 const archived={...chat,id:"arch",archivedAt:"2026-12-24T00:00:00Z"};
 const normal=makeInventory(host,[ws],[chat,archived]);assert.equal(normal[0].archivedChats.length,0);
 const rows=makeInventory(host,[ws],[chat,archived,{...archived,id:"background",background:true}],{includeArchived:true});
 assert.deepEqual(rows[0].chats.map(a=>a.id),["a1"]);
 assert.deepEqual(rows[0].archivedChats.map(a=>a.id),["arch"]);
 const group=groupProjects([...rows,...makeInventory({...host,serverId:"srv_b"},[ws],[archived],{includeArchived:true})])[0];
 assert.equal(group.chats.length,1);assert.deepEqual(group.archivedChats.map(a=>a.hostId),["srv_a","srv_b"]);
});

import {validateDeleteRoute,validateDeleteTarget,sameDeletionTarget} from "./shared/delete-target.mjs";
test("delete target is exact, remote and project-scoped; changed targets fail confirmation",()=>{
 const id="66b56d4e-ebf4-455d-bd2a-0cf58990132f";
 const route=validateDeleteRoute("srv_demo",id,"lyra-qemu-demo");
 const agent={...route,cwd:path,title:"Example",status:"closed",archivedAt:"2026-12-24T00:00:00Z",background:false,workspaceId:"wks_test"};
 const a=validateDeleteTarget(route,agent);assert.equal(a.agentId,id);assert.equal(a.vm,"lyra-qemu-demo");
 assert.equal(sameDeletionTarget(a,{...a,status:"running"}),false);
 assert.equal(sameDeletionTarget(a,{...a,archivedAt:null}),false);
 assert.throws(()=>validateDeleteTarget(route,{...agent,hostId:"srv_other"}));
 assert.throws(()=>validateDeleteTarget(route,{...agent,background:true}));
 assert.throws(()=>validateDeleteRoute("srv_demo","--all","lyra-qemu-demo"));
 assert.throws(()=>validateDeleteRoute("srv_demo",id,"localhost"));
});


import {projectTree,visibleRootChats,chatKey,clickAction,chatCaption,sidebarCaption,nativeRows,matchesTree} from "./client/agent-tree.mjs";
test("cross-VM children nest under exact parent; missing parent remains visible",()=>{
 const root={id:'a',hostId:'srv_a',title:'Root'},child={id:'b',hostId:'srv_b',title:'Child',labels:{'paseo.parent-agent-id':'a','paseo.parent-server-id':'srv_a'}},archived={...child,id:'c',archivedAt:'now'},orphan={...child,id:'d',labels:{'paseo.parent-agent-id':'a','paseo.parent-server-id':'srv_missing'}};
 const tree=projectTree({chats:[root,child,orphan],archivedChats:[archived]});assert.deepEqual(tree.roots.map(a=>a.id),['a','d']);assert.deepEqual(tree.children.get(chatKey(root)).map(a=>a.id),['b','c']);assert.equal(tree.archivedRoots.length,0);assert(matchesTree(root,tree.children,new Map(),'child'));
});
test("malformed cyclic parent links never cause recursive tree or disappear",()=>{
 const a={id:'a',hostId:'srv_a',labels:{'paseo.parent-agent-id':'b'}},b={id:'b',hostId:'srv_a',labels:{'paseo.parent-agent-id':'a'}};const tree=projectTree({chats:[a,b],archivedChats:[]});assert.equal(tree.roots.length,1);assert.equal(tree.children.get(chatKey(tree.roots[0])).length,1);
});
test("repeat click only toggles selected chat with children; hidden tab reopens",()=>{
 assert.equal(clickAction(false,true),'open');assert.equal(clickAction(true,true),'toggle');assert.equal(clickAction(true,false),'open');assert.equal(clickAction(true,true,true),'open');
});
test("caption displays VM, model and reported reasoning without placeholders",()=>{
 assert.equal(chatCaption({hostLabel:'lyra-qemu-demo',model:'GPT-6.3-Astra',effectiveThinkingOptionId:'high'}),'demo • GPT-6.3-Astra • High');
 assert.equal(chatCaption({hostLabel:'lyra-qemu-demo',provider:'codex'}),'demo • codex');
});
test("native calls do not fabricate separate chat or finished status",()=>{
 const parent={hostLabel:'lyra-qemu-demo',provider:'codex',model:'gpt'};const rows=nativeRows([{item:{type:'tool_call',callId:'1',detail:{type:'sub_agent',description:'Review'},status:'completed'}},{item:{type:'tool_call',callId:'2',detail:{type:'plain_text'},status:'running'}}],parent);assert.equal(rows.length,1);assert.equal(rows[0].status,'observed');assert.equal(rows[0].title,'Review');assert(!('model' in rows[0]));
 assert.equal(nativeRows([{item:{type:'tool_call',callId:'3',name:'invoke_subagent',detail:{type:'plain_text'},status:'running'}}],{...parent,provider:'antigravity'}).length,1);
});

test("root captions only show machine; real child captions retain model and reasoning",()=>{
 const a={hostLabel:'lyra-qemu-demo',model:'GPT-6.3-Astra',effectiveThinkingOptionId:'high'};
 assert.equal(sidebarCaption(a),'demo');assert.equal(sidebarCaption(a,true),'demo • GPT-6.3-Astra • High');
 assert.equal(sidebarCaption({...a,labels:{'paseo.parent-agent-id':'parent'}}),'demo • GPT-6.3-Astra • High');
});

import { archivedAgentUrl } from "./shared/delete-target.mjs";
test("archived chat link is scoped to exact VM and agent; no live chat or arbitrary URL",()=>{
 const chat={archivedAt:"now",id:"66b56d4e-ebf4-455d-bd2a-0cf58990132f",hostId:"srv_a",hostLabel:"lyra-qemu-a",cwd:path};
 assert.equal(archivedAgentUrl(chat),"paseo://h/srv_a/agent/66b56d4e-ebf4-455d-bd2a-0cf58990132f");
 for(const extra of [{archivedAt:null},{hostLabel:"other"},{hostId:"https://example.com"},{id:"../bad"},{cwd:"/etc"}])assert.throws(()=>archivedAgentUrl({...chat,...extra}));
});

import {mergeLiveAgent} from "./client/catalog.mjs";
test("live updates add new children, update statuses, and retain host boundaries",()=>{
 const other={...host,serverId:"srv_b"};let rows=[...makeInventory(host,[ws],[chat]),...makeInventory(other,[ws],[chat])];
 rows=mergeLiveAgent(rows,host,{...chat,id:"child",title:"Read README",status:"running",labels:{"paseo.parent-agent-id":chat.id}});
 assert.equal(rows[0].chats[1].title,"Read README");assert.equal(rows[1].chats.length,1);
 rows=mergeLiveAgent(rows,host,{...chat,id:"child",title:"Read README",status:"idle",archivedAt:"2026-12-25"});
 assert.equal(rows[0].chats.length,1);assert.equal(rows[0].archivedChats[0].id,"child");assert.equal(rows[1].chats[0].id,chat.id);
});

import {lastLeaderPreference,preferredSelection} from "./client/catalog.mjs";
test("new chat defaults to latest owner-used leader across projects and VM, never worker or empty chat",()=>{
 const root={...chat,provider:'codex',model:'gpt-model',thinkingOptionId:'low',effectiveThinkingOptionId:'high',lastUserMessageAt:'2026-12-25T00:00:00Z'};
 const rows=[...makeInventory(host,[ws],[root,{...root,id:'child',model:'cheap',lastUserMessageAt:'2026-12-25T00:06:00Z',labels:{'paseo.parent-agent-id':root.id}},{...root,id:'detached',model:'cheap',lastUserMessageAt:'2026-12-25T00:07:00Z',labels:{'lyra.task-id':'task'}},{...root,id:'draft',model:'new',lastUserMessageAt:null,updatedAt:'2026-12-25T00:09:00Z'}]),...makeInventory({...host,serverId:'srv_b'},[ws],[{...root,id:'old',model:'older',lastUserMessageAt:'2026-12-24T00:00:00Z'}])];
 const prev=lastLeaderPreference(rows);assert.deepEqual(prev,{key:'codex/gpt-model',thinking:'high'});
 assert.deepEqual(preferredSelection(selectableModels(snapshot),prev),prev);assert.equal(preferredSelection([],prev),null);
 assert.deepEqual(preferredSelection([{key:prev.key,thinking:[{id:'low',isDefault:true}]}],prev),{key:prev.key,thinking:'low'});
 assert.equal(lastLeaderPreference([]),null);
});

import {renameWorkspaceForChat} from "./client/catalog.mjs";
test('manual rename synchronizes dedicated workspace only, and prefixes a linked child',async()=>{
 const a={id:'a',workspaceId:'w',cwd:path,title:'User title',metadata:{'lyra.workspace-first-title':true},labels:{}};
 const w={id:'w',workspaceDirectory:path,title:'Old',metadata:{'lyra.chat-workspace':true,'lyra.root-agent':'a'}};
 const calls=[];let extra=[];const api={agents:{ref:()=>({refresh:async()=>({agent:a}),setMetadata:async p=>Object.assign(a.metadata,p)}),list:async()=>({entries:[{agent:a},...extra],pageInfo:{hasMore:false}})},workspaces:{ref:()=>({refresh:async()=>w,setTitle:async title=>{w.title=title;calls.push(title);}})}};
 const route={agentId:'a',workspaceId:'w',cwd:path};assert(await renameWorkspaceForChat(api,route,a.title));assert.equal(w.title,a.title);assert.equal(a.metadata['lyra.workspace-first-title'],false);
 a.labels={'paseo.parent-agent-id':'p'};assert(await renameWorkspaceForChat(api,route,a.title));assert.equal(w.title,'Subagent: User title');
 extra=[{agent:{id:'b',workspaceId:'w'}}];assert.equal(await renameWorkspaceForChat(api,route,a.title),false);assert.equal(calls.length,2);
});

    test("collapsed project or archive keeps only its exact active root",()=>{
      const a={id:'a',hostId:'srv_a'},other={id:'a',hostId:'srv_b'},archived={id:'archived',hostId:'srv_a',archivedAt:'now'},child={id:'child',hostId:'srv_a',labels:{'paseo.parent-agent-id':'a'}};
      const roots=[a,other,archived,child];
      assert.deepEqual(visibleRootChats(roots,false,a),roots);
      assert.deepEqual(visibleRootChats(roots,true,a),[a]);
      assert.deepEqual(visibleRootChats(roots,true,archived),[archived]);
      assert.deepEqual(visibleRootChats(roots,true,child),[]);
      assert.deepEqual(visibleRootChats(roots,true,null),[]);
      assert.deepEqual(visibleRootChats([archived],true,a),[]);
    });


test("isolated checkout appears under original project",()=>{const isolated="/home/ubuntu/projects/lyra-wt-"+"a".repeat(32)+"-"+path.split("/").at(-1);const rows=makeInventory(host,[ws],[{...chat,cwd:isolated}],{includeArchived:true});assert.equal(rows.length,1);assert.equal(rows[0].path,path);assert.equal(rows[0].chats[0].cwd,isolated);});

test('only explicit catalog logical directories are eligible; ordinary common mounts are not projects',()=>{
 const cwd='/home/ubuntu/common/shared/course-15',parent='/home/ubuntu/common/shared',id='a'.repeat(32);
 const generic={...ws,id:'generic',name:'shared',title:'shared',workspaceDirectory:parent};
 const alias={id,cwd,name:'Course project',active:true};
 assert.equal(makeInventory(host,[generic],[]).length,0);
 const rows=makeInventory(host,[generic],[],{catalog:[alias]});
 assert.equal(rows.length,1);assert.equal(rows[0].name,alias.name);assert.equal(rows[0].path,cwd);assert.equal(rows[0].direct,true);
 const disabled=makeInventory(host,[generic],[],{catalog:[{...alias,active:false}]});
 assert.equal(disabled[0].direct,false);
 const duplicate=makeInventory(host,[generic],[],{catalog:[alias,{...alias,id:'b'.repeat(32)}]});
 assert.equal(duplicate.length,0);
 const historical={...chat,cwd,metadata:{'lyra.logical-project':cwd}};
 assert.equal(makeInventory(host,[],[historical])[0].path,cwd);
 assert.equal(makeInventory(host,[],[{...chat,cwd:parent}]).length,0);
});

test('direct creation starts the dedicated workspace and agent at exact approved common cwd and checks revocation',async()=>{
 const cwd='/home/ubuntu/common/shared/course-15',projectId='a'.repeat(32),agentId='66b56d4e-ebf4-455d-bd2a-0cf58990132f';
 const target=makeInventory(host,[],[],{catalog:[{id:projectId,name:'Course project',cwd,active:true}]})[0];
 const model=selectableModels(snapshot)[0];let creates=0,checks=0;
 const api={workspaces:{ref:()=>{throw Error('direct must not borrow a registered root');}, create:async options=>{
   creates++;assert.equal(options.source.path,cwd);assert.equal(options.agent.cwd,cwd);assert.equal(options.source.projectId,undefined);
   assert.equal(options.agent.metadata['lyra.logical-project'],cwd);
   return {current:()=>({id:'dedicated',workspaceDirectory:cwd,metadata:{'lyra.root-agent':agentId}})};
 }},agents:{ref:()=>({id:agentId,refresh:async()=>({agent:{id:agentId,workspaceId:'dedicated',cwd}})})},providers:{snapshot:async options=>{assert.equal(options.cwd,cwd);return snapshot;}}};
 const authorize=async(id,p)=>{checks++;return id===projectId&&p===cwd;};
 await assert.rejects(createChat(api,target,model,'high','','fail',agentId,null,async()=>false),/отключён/);
 await assert.rejects(createChat(api,target,model,'high','','fail',agentId,null),/зарегистрированный/);
 assert.equal(creates,0);
 assert.equal((await createChat(api,target,model,'high','','ok',agentId,null,authorize)).id,agentId);
 assert.equal(creates,1);assert.equal(checks,1);
});
