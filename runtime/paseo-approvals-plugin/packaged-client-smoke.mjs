// Bundle from the installed SDK; synthetic renderer exercises the supported
// local sidebar/composer contributions without touching a real user session.
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import {fileURLToPath,pathToFileURL} from "node:url";
const resources=process.argv[2];assert(resources&&process.versions.electron);
const nm=path.join(resources,"app.asar/node_modules");
const load=p=>import(pathToFileURL(path.join(nm,p)).href);
const {compileDirectoryPlugin}=await load("@getpaseo/server/dist/server/server/plugins/compiler-build.js");
const rpc=await load("@getpaseo/plugin/dist/rpc.js"),zod=await load("zod/index.js");
const {clientBundle}=await compileDirectoryPlugin(path.dirname(fileURLToPath(import.meta.url)),"0.22.4");
let sidebar,composer,removed=0;
const states=[],effects=[],scheduled=[];
let i=0,j=0;
function useState(initial){const k=i++;if(!(k in states))states[k]=initial;return[states[k],v=>{states[k]=typeof v==="function"?v(states[k]):v;}];}
function useEffect(fn,deps){const k=j++;const old=effects[k];if(!old||deps.some((d,n)=>d!==old.deps[n])||deps.length!==old.deps.length){scheduled.push(()=>{old?.cleanup?.();effects[k]={deps,cleanup:fn()};});}}
const jsx=(type,props,key)=>({type,props,key});
const modules={react:{default:{},useState,useEffect}, "react/jsx-runtime":{jsx,jsxs:jsx,Fragment:"Fragment"}, "react-native":{Pressable:"Pressable",Text:"Text",View:"View",ScrollView:"ScrollView"},
 "@getpaseo/plugin":rpc,zod,"@getpaseo/plugin/client/ui":{Modal:Object.assign("Modal",{}),SidebarRow:"SidebarRow",TextInput:"TextInput",ComposerPill:"ComposerPill"}};
modules["@getpaseo/plugin/client/ui"].Modal={Content:"Modal.Content"};
const entry=Function("return "+clientBundle)()(name=>{assert(Object.hasOwn(modules,name),name);return modules[name];});
const calls=[],scope={vm:"lyra-qemu-test",generation:41,project:"a".repeat(16)},key="b".repeat(64),id="c".repeat(32),ticket="d".repeat(32);
let current="pending";
const fixture={scope,requests:[{request_id:id,status:"draft-not-executed",spec:{program:"fixture",args:[],inputs:[]}}],active:null,auto_request:null};
const cleanup=(entry.default??entry)({
 addSidebarHeaderItem(c){sidebar=c.Component;return()=>removed++;},
 addComposerPillItem(c){composer=c.Component;return()=>removed++;},
 async rpc(contract,input){calls.push(contract.input.parse(input));switch(input.op){
  case "pair":return {session:key,scope,seconds:1800};
  case "list":return {...fixture,active:current==="review"?{request_id:id,kind:"access"}:current==="command"?{request_id:id,kind:"command"}:null};
  case "prepare":current="review";return {status:"access_needed",ticket,program:"/fixture/tools/bin/fixture",directory:"/fixture/tools/bin",rights:{read:true,write:false,execute:true},directory_tree:true,vm:scope.vm,generation:41,request_id:id};
  case "grant":current="command";return {status:"awaiting_owner",ticket:"e".repeat(32),review:{program:{path:"/fixture/tools/bin/fixture"}},rememberable:input.saved,rule:null};
  case "run":current="pending";fixture.requests=[];return {status:"complete",vm_delivery:"ready"};
  case "reuse":fixture.requests=[];fixture.auto_request=null;return {status:"complete",vm_delivery:"ready"};
  default:throw Error(input.op);
 }}
});
assert(sidebar&&composer);
const props={theme:{colors:{foreground:"#fff",foregroundMuted:"#bbb",surface2:"#333",accent:"#0f0",accentForeground:"#000",statusWarning:"#f00"}},host:{id:"local",label:"Mac"},layout:{platform:"web"}};
let tree;
function expand(v){while(v&&typeof v.type==="function")v=v.type(v.props);return v;}
function render(){i=j=0;tree=expand(sidebar(props));while(scheduled.length)scheduled.shift()();return tree;}
function walk(v){if(!v||typeof v!=="object")return[];if(Array.isArray(v))return v.flatMap(walk);return [v,...walk(v.props?.children)];}
function words(v){if(typeof v==="string")return v;if(Array.isArray(v))return v.map(words).join("");return v?.props?words(v.props.children):"";}
const button=label=>walk(tree).find(n=>n.type==="Pressable"&&words(n)===label);
const next=async()=>{await new Promise(r=>setImmediate(r));render();await new Promise(r=>setImmediate(r));render();};
try{
 render();walk(tree).find(n=>n.type==="SidebarRow").props.onPress();render();
 let input=walk(tree).find(n=>n.type==="TextInput");assert(input);input.props.onChangeText("a".repeat(32));render();
 button("Подключить").props.onPress();await next();
 assert(calls.some(c=>c.op==="pair"));assert(calls.some(c=>c.op==="list"));
 assert(button("Проверить команду"));button("Проверить команду").props.onPress();await next();
 assert(button("Разрешать всегда · Toolchain"));assert(!calls.some(c=>c.op==="grant"));
 button("Разрешать всегда · Toolchain").props.onPress();await next();
 assert(calls.some(c=>c.op==="grant"&&c.saved===true));assert(!calls.some(c=>c.op==="run"));
 assert(button("Разрешить один раз"));button("Разрешить один раз").props.onPress();await next();
 assert(calls.some(c=>c.op==="run"&&c.approval==="once"&&c.delivery==="status"));
 assert.equal(calls.filter(c=>c.op==="run").length,1);
 // The actual component only attempts the candidate explicitly reported by
 // Runtime; no new grant or ordinary execution approval is synthesized.
 fixture.requests=[{request_id:"f".repeat(32),status:"draft-not-executed",spec:{program:"fixture",args:[],inputs:[]}}];
 fixture.auto_request="f".repeat(32);
 await new Promise(r=>setTimeout(r,1600));await next();
 assert.equal(calls.filter(c=>c.op==="reuse").length,1);
 assert.equal(calls.find(c=>c.op==="reuse").request_id,"f".repeat(32));
 assert.equal(calls.filter(c=>c.op==="grant").length,1);assert.equal(calls.filter(c=>c.op==="run").length,1);
 // Local composer contribution uses the exact same paired host; no guest token.
 const c=composer(props);assert(c&&c.props.placement==="composer");
 console.log("PASS actual SDK client bundle: pair, explicit directory grant, distinct execution approval, local composer contribution; simulated rendering only");
}finally{
 for(const e of effects)e?.cleanup?.();cleanup();assert.equal(removed,2);
}
