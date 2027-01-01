// Opt-in presentation regression. Fresh offline browser profile; never attaches
// to Desktop or opens a user chat. Exercises the shipped DOM integration.
import {test} from 'node:test';
import assert from 'node:assert/strict';
import {promisify} from 'node:util';
import {execFile} from 'node:child_process';
import {mkdtemp,rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {createServer} from 'node:http';
const browser=process.env.LYRA_APPROVAL_BROWSER;
async function exercise(){
 const pause=()=>new Promise(r=>setTimeout(r,10)), log=[],ok=(v,label)=>{if(!v)throw Error(label);};
 const card=()=>document.querySelector('[data-lyra-delegation-card]');
 const button=name=>[...card().querySelectorAll('button')].find(x=>x.textContent===name);
 const route={hostId:'s1',workspaceId:'w1',agentId:'parent',theme:{border:'#ddd',surface1:'#222',surface2:'#333',foreground:'#fff',accent:'#080'},
              busy:false,onMounted:()=>{},onPair:code=>log.push('pair:'+code.length),onDecision:choice=>log.push(choice)};
 const base={vm:'lyra-qemu-test',parent:'parent',hostId:'s1',id:'wire',project:'/guest/project',expiresAt:Date.now()+70000};
 let clear=window.Approvals.bindDelegationCard({...route,request:{...base,kind:'shell-link',title:'Подключить подтверждения Shell'}});
 ok(card()&&card().nextElementSibling.id==='composer','above composer');
 ok(!button('Разрешить')&&!button('Отклонить'),'unpaired cannot decide');
 const input=card().querySelector('input');ok(input.type==='password','pair input');
 input.value='b'.repeat(24);input.dispatchEvent(new Event('input'));button('Подключить').click();
 ok(log.join()==='pair:24'&&input.value==='','pair is not an approval');clear();
 const req={...base,id:'approval',kind:'shell',cwd:'src',title:'Команда на Mac',command:'echo ok'};
 clear=window.Approvals.bindDelegationCard({...route,request:req});
 ok(card()&&card().textContent.includes('"echo ok"'),'literal command');
 ok(!button('Разрешать всегда')&&button('Отклонить').previousElementSibling.textContent.endsWith(' с'),'one shot & seconds by deny');
 ok(!button('Разрешить').disabled,'short command visible');button('Разрешить').click();
 // Change the visible chat synchronously before the observer can reconcile.
 document.querySelector('[aria-selected]').setAttribute('data-testid','workspace-tab-agent_other');button('Отклонить').click();
 ok(log.join()==='pair:24,allow','no click after navigation');window.dispatchEvent(new Event('resize'));ok(!card(),'detached');clear();
 document.querySelector('[aria-selected]').setAttribute('data-testid','workspace-tab-agent_parent');
 clear=window.Approvals.bindDelegationCard({...route,request:{...req,command:'long '.repeat(500)+'\u202e'}});
 ok(button('Разрешить').disabled&&!button('Раскрыть').hidden,'must inspect clipped text');
 const allow=button('Разрешить'),more=button('Раскрыть'),hint=more.previousElementSibling;
 ok(!hint.hidden&&hint.textContent.includes('раскройте команду')&&allow.style.cursor==='not-allowed','visible reason');
 allow.click();ok(log.join()==='pair:24,allow','no approval while clipped');
 more.click();ok(hint.hidden&&allow.style.cursor==='pointer','expansion unlocks button');
 button('Свернуть').click();ok(allow.disabled&&!hint.hidden,'collapse restores guard');
 button('Раскрыть').click();ok(!button('Разрешить').disabled&&card().textContent.includes('\\u202e'),'full escaped literal');
 button('Отклонить').click();ok(log.join()==='pair:24,allow,deny','deny');clear();
 clear=window.Approvals.bindDelegationCard({...route,request:{...req,expiresAt:Date.now()-1}});
 ok(button('Разрешить').disabled&&button('Отклонить').disabled,'expired');clear();
 const workflow={...req,id:'workflow',title:'[ИСКЛЮЧЕНИЕ ИЗ ТРЕБОВАНИЙ ОКРУЖЕНИЯ]',guestBuildReason:'installed tools',command:'make check'};
 clear=window.Approvals.bindDelegationCard({...route,request:workflow});
 ok(card().textContent.includes('ИСКЛЮЧЕНИЕ')&&card().textContent.includes('installed tools'),'workflow card and reason');
 ok(!button('Разрешить')&&!button('Разрешать всегда')&&button('Выбрать VM для этой сборки'),'only dedicated manual choice');
 if(!button('Раскрыть').hidden)button('Раскрыть').click();
 ok(!button('Выбрать VM для этой сборки').disabled,'workflow choice enabled after reading');
 button('Выбрать VM для этой сборки').click();
 ok(log.join()==='pair:24,allow,deny','script click cannot make workflow choice');
 clear();
 const choice={...route,onPickToolchain:()=>log.push('pick'),onCancelToolchain:()=>log.push('cancel')};
 clear=window.Approvals.bindDelegationCard({...choice,request:req});
 ok(button('Выбрать каталог toolchain'),'picker offered on ordinary shell request');
 button('Выбрать каталог toolchain').click();
 ok(!log.includes('pick'),'script click cannot open chooser');
 clear();
 clear=window.Approvals.bindDelegationCard({...choice,request:{...req,toolchainPick:{state:'ready',token:'a'.repeat(32),path:'/synthetic/sdk'}}});
 ok(card().textContent.includes('/synthetic/sdk'),'exact selected directory visible');
 ok(!button('Разрешить').hidden&&button('Разрешить с каталогом один раз')&&button('Добавить каталог и разрешить'),'normal allow remains alongside explicit one-time or saved choice');
 if(!button('Раскрыть').hidden)button('Раскрыть').click();
 ok(!button('Разрешить').disabled&&!button('Разрешить с каталогом один раз').disabled&&!button('Добавить каталог и разрешить').disabled,'after inspection');
 button('Разрешить с каталогом один раз').click();button('Добавить каталог и разрешить').click();
 ok(!log.includes('toolchain-once')&&!log.includes('toolchain-save'),'script cannot authorize new toolchain');
 button('Разрешить').click();ok(log.at(-1)==='allow','ordinary allow does not select candidate');clear();
 clear=window.Approvals.bindDelegationCard({...choice,request:{...req,toolchainPick:{state:'ready',token:'a'.repeat(32),path:'/synthetic/sdk',executable:'fixture-compiler'}}});
 ok(card().textContent.includes('Предложен каталог для')&&card().textContent.includes('fixture-compiler')&&button('Выбрать каталог toolchain'),'suggested, not selected; optional manual chooser remains');
 if(!button('Раскрыть').hidden)button('Раскрыть').click();
 ok(!button('Разрешить').disabled&&!button('Разрешить с каталогом один раз').disabled&&!button('Добавить каталог и разрешить').disabled,'ordinary and explicit suggested choices remain separate');
 button('Разрешить').click();ok(log.at(-1)==='allow','ordinary allow does not select automatic suggestion');clear();
 clear=window.Approvals.bindDelegationCard({...choice,request:{...req,expiresAt:Date.now()+89000,toolchainPick:{state:'picking',token:'a'.repeat(32)}}});
 ok(card().textContent.includes('Выбор ·')&&button('Отменить выбор'),'bounded separate chooser countdown and cancellation');
 if(!button('Раскрыть').hidden)button('Раскрыть').click();
 ok(!button('Разрешить').disabled&&!button('Отменить выбор').disabled,'ordinary allow or cancellation while picker open');
 button('Отменить выбор').click();ok(!log.includes('cancel'),'script cannot cancel picker gesture');
 button('Разрешить').click();ok(log.at(-1)==='allow','ordinary allow while choosing');clear();
 clear=window.Approvals.bindDelegationCard({...choice,request:{...req,toolchainPick:{state:'cancelled',token:'a'.repeat(32)}}});
 ok(!button('Выбрать каталог toolchain')&&!button('Разрешить').hidden,'one completed manual picker, ordinary approval remains');clear();
 const preflight=state=>({state,executable:'fixture-compiler'});
 for(const state of ['available','unknown','checking','missing']){
  clear=window.Approvals.bindDelegationCard({...choice,request:{...req,toolchainPreflight:preflight(state)}});
  const advisory=card().querySelector('[data-toolchain-preflight]');
  ok(advisory?.dataset.toolchainPreflight===state,'explicit advisory '+state);
  if(!button('Раскрыть').hidden)button('Раскрыть').click();
  ok(button('Разрешить').disabled===(state==='missing'||state==='checking'),'ordinary allow availability '+state);
  ok(!button('Отклонить').disabled&&button('Выбрать каталог toolchain'),'deny and manual picker retained '+state);
  if(state==='missing')ok(advisory.textContent.includes('Нужен toolchain'),'missing explains next action');
  if(state==='available')ok(advisory.textContent.includes('Успешный запуск не гарантирован'),'metadata found is not success guarantee');
  if(state==='unknown')ok(advisory.textContent.includes('не определена'),'unknown stays advisory');
  clear();
 }
 for(const automatic of [true,false]){
  const candidate={state:'ready',token:'a'.repeat(32),path:'/synthetic/sdk',...(automatic?{executable:'fixture-compiler'}:{})};
  clear=window.Approvals.bindDelegationCard({...choice,request:{...req,toolchainPreflight:preflight('missing'),toolchainPick:candidate}});
  if(!button('Раскрыть').hidden)button('Раскрыть').click();
  ok(button('Разрешить').disabled&&!button('Разрешить с каталогом один раз').disabled&&!button('Добавить каталог и разрешить').disabled,'missing requires explicit candidate approval');
  ok(!button('Отклонить').disabled,'candidate can be declined');
  if(automatic)ok(button('Выбрать каталог toolchain'),'suggested candidate retains manual picker');
  clear();
 }
 const cargo='cargo test --manifest-path native/host/Cargo.toml --locked --offline && cargo build --manifest-path native/core/Cargo.toml --locked --offline && cargo build --manifest-path native/host/Cargo.toml --locked --offline';
 clear=window.Approvals.bindDelegationCard({...choice,request:{...req,command:cargo,toolchainPreflight:{state:'missing',executable:'cargo'},toolchainPick:{state:'ready',token:'a'.repeat(32),path:'/synthetic/sdk',executable:'cargo'}}});
 ok(card().textContent.includes(cargo)&&card().textContent.includes('Нужен toolchain')&&card().textContent.includes('Предложен каталог'),'reported cargo chain remains literal and provides a candidate');
 if(!button('Раскрыть').hidden)button('Раскрыть').click();
 ok(button('Разрешить').disabled&&!button('Разрешить с каталогом один раз').disabled&&!button('Добавить каталог и разрешить').disabled,'cargo chain requires explicit candidate approval');
 const beforeCargo=log.length;button('Разрешить').click();button('Разрешить с каталогом один раз').click();ok(log.length===beforeCargo,'disabled ordinary and synthetic candidate clicks do not authorize');clear();
 clear=window.Approvals.bindDelegationCard({...choice,request:{...req,expiresAt:Date.now()+89000,toolchainPreflight:preflight('missing'),toolchainPick:{state:'picking',token:'a'.repeat(32)}}});
 if(!button('Раскрыть').hidden)button('Раскрыть').click();
 ok(button('Разрешить').disabled&&!button('Отменить выбор').disabled&&!button('Отклонить').disabled,'missing does not block picker cancellation or deny');clear();
 clear=window.Approvals.bindDelegationCard({...choice,request:{...workflow,toolchainPreflight:preflight('missing')}});
 ok(!button('Выбрать каталог toolchain')&&!card().querySelector('[data-toolchain-preflight]'),'workflow choice cannot add host toolchain');
 clear();
 let paired=false;
 const menu=window.Approvals.bindShellPermissions({...route,vm:req.vm,project:req.project,paired:()=>paired,pair:async()=>{}});
 const toggle=document.querySelector('[data-lyra-shell-permissions] button');
 ok(toggle&&toggle.textContent.includes('Ручное')&&!menu.take(req),'manual default');
 toggle.click();
 const auto=Array.from(document.querySelectorAll('button')).find(b=>b.textContent.includes('Авто ·'));
 ok(auto.disabled,'pair first');paired=true;toggle.click();toggle.click();
 ok(!auto.disabled,'paired menu');auto.click();ok(!menu.take(req),'script click cannot arm');
 menu.dispose();ok(!toggle.isConnected&&!auto.isConnected,'clean unmount');
 // No guessing when two selected agent tabs are visible.
 const chip=document.querySelector('[aria-selected]');chip.after(chip.cloneNode(true));
 clear=window.Approvals.bindDelegationCard({...route,request:req});await pause();ok(!card(),'ambiguous composer');clear();
}
test('paired Host Shell, manual pairing and stale navigation in the actual composer card',{skip:!browser,timeout:45000},async()=>{
 const {build}=await import('../ui/node_modules/esbuild/lib/main.js');
 const src=fileURLToPath(new URL('./client/web.ts',import.meta.url));
 const asset=await build({entryPoints:[src],bundle:true,format:'iife',globalName:'Approvals',write:false,
  plugins:[{name:'desktop-web-fixture',setup(b){b.onResolve({filter:/^react-native$/},()=>({path:'platform',namespace:'fixture'}));
   b.onLoad({filter:/.*/,namespace:'fixture'},()=>({contents:'export const Platform={OS:"web"}'}));}}]});
 const page='<meta charset=utf-8><style>body{width:650px;font:14px sans-serif}button,textarea{min-width:40px}</style><div id="lyra-native-sidebar"></div><button data-testid="workspace-tab-agent_parent" aria-selected="true">parent</button><main><div id="composer"><textarea></textarea><div data-testid="agent-controls-toolbar">tools</div></div></main><output id="result">START</output><script src="/fixture.js"></script><script>('+exercise.toString()+')().then(()=>result.textContent="PASSED",e=>result.textContent="FAILED: "+e.message)</script>';
 const hits=[];
 const server=createServer((req,res)=>{hits.push(req.url);if(req.url==='/fixture.js'){res.writeHead(200,{'Content-Type':'text/javascript'});res.end(asset.outputFiles[0].contents);}
  else{res.writeHead(200,{'Content-Type':'text/html;charset=utf-8'});res.end(page);}});
 const profile=await mkdtemp(join(tmpdir(),'paseo-composer-test-'));
 try{
  await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));
  const {stdout,stderr}=await promisify(execFile)(browser,['--headless','--disable-gpu','--disable-background-networking','--disable-component-update','--disable-sync','--no-default-browser-check','--no-first-run','--disable-extensions','--password-store=basic','--use-mock-keychain','--no-proxy-server','--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1','--user-data-dir='+profile,'--virtual-time-budget=2000','--dump-dom','http://127.0.0.1:'+server.address().port+'/h/s1/workspace/w1'],{timeout:30000,maxBuffer:2*1024*1024,env:{...process.env,HOME:profile}});
  const state=stdout.match(/<output id="result">([^<]+)<\/output>/)?.[1];
  assert.equal(state,'PASSED',JSON.stringify({state,hits,html:stdout.length,diagnostic:stderr.slice(-400)}));
 }finally{server.closeAllConnections();await new Promise(done=>server.close(done));await rm(profile,{recursive:true,force:true});}
});

// Actual shared Zod contract must preserve the metadata-only proposal across
// the server/client RPC parse, not strip it as an unknown field.
test('automatic candidate metadata survives the shared RPC contract',{skip:!browser},async()=>{
 const {build}=await import('../ui/node_modules/esbuild/lib/main.js');
 const src=fileURLToPath(new URL('./shared/delegation-ui.ts',import.meta.url));
 const nodeModules=fileURLToPath(new URL('../dispatcher-sdk/node_modules',import.meta.url));
 const result=await build({entryPoints:[src],bundle:true,format:'esm',write:false,nodePaths:[nodeModules],
  plugins:[{name:'fixture-rpc-contract',setup(b){b.onResolve({filter:/^@getpaseo\/plugin$/},()=>({path:'defineRpc',namespace:'fixture'}));
   b.onLoad({filter:/.*/,namespace:'fixture'},()=>({contents:'export const defineRpc=value=>value'}));}}]});
 const {delegationUi}=await import('data:text/javascript;base64,'+Buffer.from(result.outputFiles[0].contents).toString('base64'));
 const row={kind:'shell',vm:'lyra-qemu-test',parent:'parent',hostId:'server-a',id:'a'.repeat(32),requestId:'b'.repeat(32),
  project:'/synthetic/project',title:'Host Shell',task:'',cwd:'.',command:'fixture-compiler test',expiresAt:Date.now()+75000,
  toolchainPick:{state:'ready',token:'c'.repeat(32),path:'/synthetic/sdk',executable:'fixture-compiler'}};
 assert.equal(delegationUi.output.parse({pending:[row]}).pending[0].toolchainPick.executable,'fixture-compiler');
 assert.equal(delegationUi.output.safeParse({pending:[{...row,toolchainPick:{...row.toolchainPick,executable:'../bad'}}]}).success,false);
 assert.equal(delegationUi.output.safeParse({pending:[{...row,toolchainPick:{...row.toolchainPick,state:'picking'}}]}).success,false);
 for(const state of ['checking','available','missing','unknown']){
  const preflight={state,executable:'fixture-compiler'};
  assert.deepEqual(delegationUi.output.parse({pending:[{...row,toolchainPreflight:preflight}]}).pending[0].toolchainPreflight,preflight);
 }
 for(const toolchainPreflight of [{state:'missing'},{state:'available'},{state:'missing',executable:'../bad'},{state:'failed'},{state:'missing',executable:'cargo',path:'/private/secret'}]){
  assert.equal(delegationUi.output.safeParse({pending:[{...row,toolchainPreflight}]}).success,false);
 }
});
