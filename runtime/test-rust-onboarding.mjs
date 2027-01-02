// A real fresh macOS installation and owner HTTP entrypoint. With only DIST,
// no QEMU VM or external downloads are needed (CI). Optional exact local
// fixtures or explicit --official flags exercise actual cache acquisition.
import assert from 'node:assert/strict';
import { spawn, execFileSync } from 'node:child_process';
import { once } from 'node:events';
import { createInterface } from 'node:readline';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import { tmpdir } from 'node:os';
import { join, basename } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
assert.equal(process.platform, 'darwin');
const [dist, image, artifacts] = process.argv.slice(2);
assert(dist && process.argv.length <= 5);
const bundle=fs.realpathSync(join(dist,'bundle'));
const pin=createHash('sha256').update(fs.readFileSync(join(bundle,'bundle.json'))).digest('hex');
const fixture=fs.mkdtempSync(join(fs.realpathSync(tmpdir()),'relyra-setup-proof-'));
const home=join(fixture,'home'), root=join(fixture,'relyra'), state=join(root,'state');
const env={HOME:home,RELYRA_SHOW_OWNER_LINK:"1",TMPDIR:fixture,PATH:'/usr/bin:/bin:/usr/sbin:/sbin'};
const leaf=`ubuntu-24.04-minimal-cloudimg-${process.arch==='arm64'?'arm64':'amd64'}-20261211.img`;
const cache=join(state,'cache'), images=join(cache,'images'), packs=join(cache,'paseo-0.22.4-arm64');
const files=['paseo-arm64.tar.gz','node-layer-arm64.tar.gz'];
const bad=join(fixture,'bad.img'), empty=join(fixture,'empty');
fs.mkdirSync(home,{mode:0o700});fs.mkdirSync(empty,{mode:0o700});fs.writeFileSync(bad,'bad',{mode:0o600});
let child,exit,success=false;
console.log('fixture',fixture);
async function open(){
  child=spawn(join(root,'relyra.command'),['0'],{env,stdio:['ignore','pipe','inherit']});
  exit=once(child,'exit');const lines=createInterface({input:child.stdout});
  const line=await Promise.race([once(lines,'line').then(v=>v[0]),exit.then(()=>null),delay(30000,null,{ref:false})]);
  const m=/^Lyra Runtime: (http:\/\/127\.0\.0\.1:\d+)#owner=([0-9a-f]{64})$/.exec(line);assert(m,'no owner ready');
  const [,host,key]=m;
  const token=/name="lyra-token" content="([a-f0-9]{64})"/.exec(await(await fetch(host)).text())[1];
  const module=await(await fetch(host+'/app.js')).text();assert(module.includes('Подготовка виртуальных машин'));
  return async(operation,extra={},expected=200,owner=key)=>{
    const response=await fetch(host+'/api/project',{method:'POST',headers:{Origin:host,'X-Lyra-Token':token,'X-Lyra-Owner':owner,'Content-Type':'application/json'},body:JSON.stringify({name:'',operation,...extra}),signal:AbortSignal.timeout(1_300_000)});
    const value=await response.json();if(expected!==null)assert.equal(response.status,expected,operation+' '+JSON.stringify(value));
    return expected===null?[response.status,value]:value;
  };
}
async function close(){
  if(!child)return;
  if(child.exitCode===null)child.kill('SIGTERM');
  const [code]=await exit;child=null;assert.equal(code,0);
  assert(!fs.existsSync(join(state,'.runtime-cleanup-required')));
  assert.deepEqual(fs.readdirSync(join(state,'host-runtime')),[]);
}
try{
  execFileSync(join(bundle,'native/lyra-runtime'),['install-layout',bundle,pin,root],{env,stdio:'pipe'});
  let api=await open();
  const firstCatalog=(await api('catalog')).qemu;
  assert.equal(firstCatalog.capabilities.onboarding,true);
  if(firstCatalog.capabilities.project_folder_open){
    await api("project-folder-open",{key:"a".repeat(16)},400);
    await api("project-folder-open",{path:"/example"},400);
    await api("project-folder-open",{key:"a".repeat(16)},403,"0".repeat(64));
  }
  const standard={cpus:2,memory:4096,disk_gib:16,environment:{region:'utc',language:'utc',timezone:'utc'}};
  assert.deepEqual(firstCatalog.vm_defaults,standard);
  const defaults={...standard,cpus:4,memory:6144,disk_gib:20,environment:{region:'berlin',language:'london',timezone:'moscow'}};
  await api('vm-defaults-save',{defaults},403,'0'.repeat(64));
  await api('vm-defaults-save',{defaults:{...defaults,cpus:99}},400);
  await api('vm-defaults-save',{defaults:{...defaults,memory:1536}},400);
  await api('vm-defaults-save',{defaults:{...defaults,memory:9216}},400);
  await api('vm-defaults-save',{defaults:{...defaults,environment:{...defaults.environment,timezone:'INVALID'}}},400);
  await api('vm-defaults-save',{defaults:{...defaults,extra:true}},400);
  assert.deepEqual((await api('vm-defaults-save',{defaults})).vm_defaults,defaults);
  const pref=join(state,'vm-preferences.json');assert.equal(fs.statSync(pref).mode&0o777,0o600);
  assert.deepEqual((await api('catalog')).qemu.vm_defaults,defaults);
  // Recognize an installed upstream layout without ever executing its wrapper.
  const pkg=join(home,'node_modules/@getpaseo/cli'),bin=join(pkg,'bin/paseo'),marker=join(home,'wrapper-executed');
  fs.mkdirSync(join(pkg,'bin'),{recursive:true,mode:0o700});
  fs.mkdirSync(join(pkg,'dist'),{recursive:true,mode:0o700});
  fs.writeFileSync(bin,`#!/bin/sh\ntouch '${marker}'\n`,{mode:0o700});
  fs.writeFileSync(join(pkg,'dist/index.js'),'fixture',{mode:0o600});
  fs.writeFileSync(join(pkg,'package.json'),JSON.stringify({name:'@getpaseo/cli',version:'0.22.4',bin:{paseo:'bin/paseo'},repository:{url:'git+https://github.com/getpaseo/paseo.git'}}),{mode:0o600});
  const cli=join(home,'.local/bin/paseo');fs.mkdirSync(join(home,'.local/bin'),{recursive:true,mode:0o700});fs.symlinkSync(bin,cli);
  assert.equal(firstCatalog.capabilities.paseo_host_selection,true);
  const hostStatus=await api('paseo-host-status');
  assert.equal(hostStatus.platform,'macos');assert.equal(hostStatus.connection,'not-checked');assert.equal(hostStatus.selected,null);
  assert(hostStatus.candidates.some(c=>c.path===bin&&c.kind==='npm-cli'&&c.version==='0.22.4'));
  await api('paseo-host-select',{path:cli},403,'0'.repeat(64));
  await api('paseo-host-select',{path:'/bin/sh'},409);
  await api('paseo-host-select',{path:cli,extra:true},400);
  assert.equal((await api('paseo-host-status')).selected,null);
  const selected=await api('paseo-host-select',{path:cli});assert.deepEqual(selected.selected,{state:'selected',path:bin,kind:'npm-cli',version:'0.22.4'});
  assert.equal(selected.connection,'not-checked');assert(!fs.existsSync(marker));
  assert.deepEqual(JSON.parse(fs.readFileSync(pref,'utf8')).host_paseo,bin);
  const before=await api('onboarding-status');
  for(const key of ['qemu','image_tool','ssh','curl'])assert.equal(typeof before[key],'boolean');
  assert.equal(before.ubuntu,'missing');assert.equal(before.paseo,process.arch==='arm64'?'missing':'unsupported');
  assert.deepEqual(fs.readdirSync(images),[]);assert(!fs.existsSync(packs));
  await api('onboarding-status',{},403,'0'.repeat(64));
  await api('onboarding-status',{url:'https://invalid.invalid/'},400);
  await api('qemu-base-prepare',{source:'local',path:bad},409);
  assert.deepEqual(fs.readdirSync(images),[]);
  // A corrupt cache entry is not "ready" merely because it exists.
  const imageFile=join(images,leaf);fs.writeFileSync(imageFile,'bad',{mode:0o400});
  assert.equal((await api('onboarding-status')).ubuntu,'invalid');
  await api('qemu-base-prepare',{source:'local',path:bad},409);assert.equal(fs.readFileSync(imageFile,'utf8'),'bad');fs.unlinkSync(imageFile);
  if(process.arch==='arm64'){
    await api('paseo-cache-prepare',{source:'official'},403,'0'.repeat(64));
    await api('paseo-cache-prepare',{source:'official',url:'https://invalid.invalid/'},400);
    await api('paseo-cache-prepare',{source:'unknown'},400);
    await api('paseo-cache-prepare',{source:'local',path:empty},409);
    assert.deepEqual(fs.readdirSync(packs),[]);
    fs.writeFileSync(join(packs,files[0]),'bad',{mode:0o400});
    assert.equal((await api('onboarding-status')).paseo,'invalid');
    await api('paseo-cache-prepare',{source:'local',path:empty},409);
    assert.equal(fs.readFileSync(join(packs,files[0]),'utf8'),'bad');fs.unlinkSync(join(packs,files[0]));
    assert.equal((await api('onboarding-status')).paseo,'missing');
  }
  console.log('PASS fresh launch, actual missing/corrupt states, authenticated exact operations, invalid input and no overwrite');
  if(image){
    const source=image==='--official-ubuntu'?{source:'official'}:{source:'local',path:fs.realpathSync(image)};
    if(source.path)assert.equal(basename(source.path),leaf);
    assert.deepEqual(await api('qemu-base-prepare',source),{image_ready:true,verified:true});
    assert.equal((await api('onboarding-status')).ubuntu,'ready');
    const inode=fs.statSync(imageFile).ino;await api('qemu-base-prepare',{source:'official'});assert.equal(fs.statSync(imageFile).ino,inode);
    console.log('PASS Ubuntu verified and idempotent '+source.source+' preparation');
  }
  if(artifacts){
    assert.equal(process.arch,'arm64');
    const source=artifacts==='--official-paseo'?{source:'official'}:{source:'local',path:fs.realpathSync(artifacts)};
    const both=await Promise.all([api('paseo-cache-prepare',source,null),api('paseo-cache-prepare',source,null)]);
    assert(both.some(([status,v])=>status===200&&v.state==='verified-cache'&&v.installed===false),JSON.stringify(both));
    assert(both.every(([status])=>status===200||status===409));
    assert.equal((await api('onboarding-status')).paseo,'ready');
    assert.deepEqual(fs.readdirSync(packs).sort(),[...files].sort());
    const stats=files.map(f=>fs.statSync(join(packs,f)));assert(stats.every(s=>(s.mode&0o777)===0o400&&s.nlink===1));
    await api('paseo-cache-prepare',{source:'official'});assert.deepEqual(files.map(f=>fs.statSync(join(packs,f)).ino),stats.map(s=>s.ino));
    console.log('PASS Paseo verified, concurrent/idempotent '+source.source+' preparation; no guest stage');
  }
  assert.deepEqual(fs.readdirSync(join(state,'vms')),[]);assert.deepEqual((await api('catalog')).qemu.vms,[]);
  await close();api=await open();const resumed=await api('onboarding-status');
  assert.equal(resumed.ubuntu,image?'ready':'missing');assert.equal(resumed.paseo,artifacts?'ready':before.paseo);
  assert.deepEqual((await api('catalog')).qemu.vm_defaults,defaults);
  assert.deepEqual((await api('paseo-host-status')).selected,{state:'selected',path:bin,kind:'npm-cli',version:'0.22.4'});
  fs.writeFileSync(join(pkg,'package.json'),'{}',{mode:0o600});
  assert.deepEqual((await api('paseo-host-status')).selected,{state:'invalid',path:bin});
  assert.equal((await api('paseo-host-clear')).selected,null);assert(!fs.existsSync(marker));
  assert(!Object.hasOwn(JSON.parse(fs.readFileSync(pref,'utf8')),'host_paseo'));
  // Explicit local maintainer check of real installed app; no account or launch.
  if(process.env.RELYRA_TEST_HOST_PASEO){
    const actual=await api('paseo-host-select',{path:process.env.RELYRA_TEST_HOST_PASEO});
    assert.equal(actual.selected.state,'selected');assert.equal(actual.connection,'not-checked');
    assert.equal((await api('paseo-host-clear')).selected,null);
    console.log('PASS real installed host Paseo metadata, selection and clear without execution');
  }
  console.log('PASS existing Paseo recognized, persisted, rechecked and cleared without executing wrapper');
  assert.deepEqual((await api('vm-defaults-save',{defaults:null})).vm_defaults,standard);
  assert(!Object.hasOwn(JSON.parse(fs.readFileSync(pref,'utf8')),'defaults'));
  console.log('PASS owner-validated private VM defaults preserved across restart and reset; no VM created');
  await close();success=true;console.log('PASS verified status resumes after restart; no VM or provider created');
}finally{
  await close();if(success)fs.rmSync(fixture,{recursive:true});else console.error('Retained private fixture:',fixture);
}
