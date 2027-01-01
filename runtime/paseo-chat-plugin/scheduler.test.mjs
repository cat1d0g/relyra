// Actual settings component with local fixture RPC. No user profile or model calls.
import test from 'node:test';
import assert from 'node:assert/strict';
import {execFile} from 'node:child_process';
import {promisify} from 'node:util';
import {mkdtemp,rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {createServer} from 'node:http';

const browser=process.env.LYRA_APPROVAL_BROWSER;
test('owner can change the local scheduler limit from Paseo settings',{skip:!browser,timeout:40000},async()=>{
 const {build}=await import('../ui/node_modules/esbuild/lib/main.js');
 const root=fileURLToPath(new URL('.',import.meta.url));
 const modules=fileURLToPath(new URL('../ui/node_modules',import.meta.url));
 const source=`
 import React from 'react';import {createRoot} from 'react-dom/client';
 import {ModelCatalog} from './client/delegation-ui.tsx';
 let limit=4, saves=0;
 const rpc=async q=>{
  if(q.op==='guidance')return {guidance:''};
  if(q.op==='dispatch-scheduler')return {maxActive:limit,activeTasks:2,ceiling:16};
  if(q.op==='set-dispatch-scheduler'&&q.maxActive===8){limit=q.maxActive;saves++;return {maxActive:limit,activeTasks:2,ceiling:16};}
  throw Error('unexpected RPC '+q.op);
 };
 function Screen(){return ModelCatalog({theme:{colors:{}},params:{}},{call:rpc});}
 createRoot(document.querySelector('main')).render(<Screen/>);
 window.saved=()=>saves;`;
 const rn=`import React from 'react';export const Platform={OS:'web'},View='div',Text='span',ScrollView='div',ActivityIndicator='i';export const Pressable=({onPress,disabled,children})=>React.createElement('button',{onClick:onPress,disabled},children);`;
 const ui=`import React from 'react';export const Icon=() => null,TextInput=({value,onChangeText,accessibilityLabel})=>React.createElement('input',{value,onInput:e=>onChangeText(e.target.value),'aria-label':accessibilityLabel});`;
 const result=await build({stdin:{contents:source,sourcefile:'fixture.tsx',resolveDir:root,loader:'tsx'},bundle:true,format:'iife',write:false,nodePaths:[modules],define:{'process.env.NODE_ENV':'"production"'},
  plugins:[{name:'fixture-native',setup(b){b.onResolve({filter:/^(?:react-native|@getpaseo\/plugin\/client\/ui)$/},a=>({path:a.path,namespace:'mock'}));b.onLoad({filter:/.*/,namespace:'mock'},a=>({contents:a.path==='react-native'?rn:ui,resolveDir:root}));}}]});
 async function check(){
  const wait=async f=>{for(let i=0;i<60;i++){if(f())return;await new Promise(r=>setTimeout(r,10));}throw Error('timed out')};
  const b=()=>Array.from(document.querySelectorAll('button')).find(el=>el.textContent==='Сохранить');
  await wait(()=>document.body.textContent.includes('Текущий лимит: 4.'));
  const input=document.querySelector('[aria-label="Лимит параллельных задач Dispatch"]');
  const change=value=>{input.value=value;input.dispatchEvent(new Event('input',{bubbles:true}));};
  change('17');await wait(()=>b().disabled);change('8');await wait(()=>!b().disabled);
  b().click();await wait(()=>document.body.textContent.includes('Текущий лимит: 8.'));
  if(window.saved()!==1)throw Error('unexpected save count');
 }
 const page='<meta charset=utf-8><main></main><output id="result">START</output><script src="/fixture.js"></script><script>('+check.toString()+')().then(()=>result.textContent="PASSED",e=>result.textContent=e.message)</script>';
 const server=createServer((req,res)=>{res.setHeader('content-type',req.url==='/fixture.js'?'text/javascript':'text/html;charset=utf-8');res.end(req.url==='/fixture.js'?result.outputFiles[0].contents:page);});
 const profile=await mkdtemp(join(tmpdir(),'scheduler-ui-'));
 try{
  await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));
  const {stdout}=await promisify(execFile)(browser,['--headless','--disable-gpu','--disable-background-networking','--disable-component-update','--disable-sync','--no-default-browser-check','--no-first-run','--disable-extensions','--password-store=basic','--use-mock-keychain','--no-proxy-server','--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1','--user-data-dir='+profile,'--virtual-time-budget=3000','--dump-dom','http://127.0.0.1:'+server.address().port],{env:{...process.env,HOME:profile},timeout:30000,maxBuffer:2*1024*1024});
  assert.equal(stdout.match(/<output id="result">([^<]+)<\/output>/)?.[1],'PASSED');
 }finally{server.closeAllConnections();await new Promise(r=>server.close(r));await rm(profile,{recursive:true,force:true});}
});
