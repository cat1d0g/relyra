import { spawn, execFileSync } from "node:child_process";
import { once } from "node:events";
import { createInterface } from "node:readline";
import { mkdtempSync, realpathSync, mkdirSync, chmodSync, existsSync, readdirSync, writeFileSync, symlinkSync, rmSync } from "node:fs";
import { basename, join } from "node:path";
import { tmpdir } from "node:os";
import { setTimeout as delay } from "node:timers/promises";
import assert from "node:assert/strict";

// No network or production state. The supplied file must be the unchanged
// pinned official image for the host's architecture.
const [distribution, sourceImage] = process.argv.slice(2);
assert(distribution && sourceImage && process.argv.length === 4);
const dist = realpathSync(distribution);
const fixture = mkdtempSync(join(realpathSync(tmpdir()), "relyra-first-base-proof-"));
const home = join(fixture, "home"), state = join(fixture, "state"), source = join(fixture, "source");
for (const path of [home,state,source]) mkdirSync(path,{mode:0o700});
const leaf = basename(sourceImage), image = join(source,leaf), bad = join(source,"bad.img"), linked = join(source,"linked.img");
execFileSync("/bin/cp",["-c",realpathSync(sourceImage),image]);
chmodSync(image,0o400);writeFileSync(bad,"not the official image",{mode:0o600});symlinkSync(image,linked);
const cache = join(state,"cache","images"), name = "lyra-qemu-first-base-test";
let child, done, success = false;
console.log("fixture",fixture);
try {
  // Initial state has to be entirely empty; launcher owns initialization.
  assert.deepEqual(readdirSync(state),[]);
  child = spawn(join(dist,"Lyra.sh"),["0"],{env:{HOME:home,LYRA_RUST_STATE:state,TMPDIR:fixture,PATH:"/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin"},stdio:["ignore","pipe","inherit"]});
  done = once(child,"exit");
  const line = await Promise.race([once(createInterface({input:child.stdout}),"line").then(x=>x[0]),done.then(()=>""),delay(10000, "",{ref:false})]);
  const ready = /^Lyra Runtime: (http:\/\/127\.0\.0\.1:\d+)#owner=([0-9a-f]{64})$/.exec(line);assert(ready, "Owner unavailable");
  const [,host,key] = ready;
  const token = /name="lyra-token" content="([a-f0-9]{64})"/.exec(await (await fetch(host)).text())[1];
  const api = async (operation,fields={},expected=200,owner=key) => {
    const response=await fetch(host+"/api/project",{method:"POST",headers:{Origin:host,"Content-Type":"application/json","X-Lyra-Token":token,"X-Lyra-Owner":owner},body:JSON.stringify({name:"",operation,...fields})});
    const body=await response.json();if(expected!==null)assert.equal(response.status,expected,JSON.stringify(body));return [response.status,body];
  };
  const [,catalog]=await api("catalog");assert.equal(catalog.qemu.image_ready,false);assert.equal(catalog.qemu.capabilities.image_prepare,true);
  assert.deepEqual(readdirSync(cache),[]);
  await api("qemu-base-prepare",{source:"local",path:image},403,"0".repeat(64));
  await api("qemu-base-prepare",{source:"https://invalid.invalid/"},400);
  await api("qemu-base-prepare",{source:"official",url:"https://invalid.invalid/"},400);
  await api("qemu-base-prepare",{source:"local",path:bad},409);
  await api("qemu-base-prepare",{source:"local",path:linked},409);
  assert.deepEqual(readdirSync(cache),[]);
  const results=await Promise.all([api("qemu-base-prepare",{source:"local",path:image},null),api("qemu-base-prepare",{source:"local",path:image},null)]);
  assert(results.some(([status,body])=>status===200 && body.verified===true));
  assert(results.every(([status])=>status===200||status===409));
  assert.deepEqual(readdirSync(cache),[leaf]);
  const [,verified]=await api("qemu-base-prepare",{source:"local",path:join(source,"no-file.img")});
  assert.deepEqual(verified,{image_ready:true,verified:true});
  // Existing verified cache must not trigger a network transfer.
  await api("qemu-base-prepare",{source:"official"});
  execFileSync("/usr/bin/cmp",[join(cache,leaf),image]);
  await api("qemu-create",{name,cpus:2,memory:1024,disk_gib:6,network:"offline",ssh:false,projects:[]});
  const vm=join(state,"vms",name);assert(existsSync(join(vm,"base.qcow2")));assert(existsSync(join(vm,"overlay.qcow2")));execFileSync("/usr/bin/cmp",[join(vm,"base.qcow2"),image]);
  await api("qemu-remove",{name});assert(!existsSync(vm));
  console.log("owner authentication, fixed sources, bad image/link refusal, concurrent and idempotent prepare, exact native VM base, cleanup verified");success=true;
}finally {
  if(child && child.exitCode===null){child.kill("SIGTERM"); const [code]=await done; assert.equal(code,0);}
  if(success){rmSync(fixture,{recursive:true});assert(!existsSync(fixture));}else console.error("Retained private fixture:",fixture);
}
