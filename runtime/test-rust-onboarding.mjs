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
const env={HOME:home,TMPDIR:fixture,PATH:'/usr/bin:/bin:/usr/sbin:/sbin'};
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
  const module=await(await fetch(host+'/app.js')).text();assert(module.includes('Начнём с подготовки среды'));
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
  assert.equal((await api('catalog')).qemu.capabilities.onboarding,true);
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
  await close();success=true;console.log('PASS verified status resumes after restart; no VM or provider created');
}finally{
  await close();if(success)fs.rmSync(fixture,{recursive:true});else console.error('Retained private fixture:',fixture);
}
