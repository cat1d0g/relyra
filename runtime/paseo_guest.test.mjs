import test from "node:test";
import assert from "node:assert/strict";
import { guestCatalog, installClaudeCatalog, installHarnessPolicy, installSessionPolicy, visible } from "./paseo_guest.mjs";

test("owner pause survives provider and plugin reloads, including derived profiles", () => {
  class Manager {
    buildRegistry() {
      return {opencode:{enabled:true}, codex:{enabled:true}, custom:{derivedFromProviderId:"opencode"}};
    }
  }
  class Locked extends Manager {}
  installHarnessPolicy(Locked, ["opencode"]);
  const vm = new Locked();
  for (let i=0; i<2; i++) assert.deepEqual(Object.keys(vm.buildRegistry()), ["codex"]);
  assert.equal(new Manager().buildRegistry().opencode.enabled, true);
});

test("workspace catalog only includes available models advertised in this guest", () => {
  const a = { id:"available", label:"Available", thinkingOptions:[{id:"high"}] };
  const b = { id:"other" };
  const excluded = [{id:"hidden", hidden:true}, {id:"blocked", isSelectable:false},
                    {id:"offline", available:false}, {id:" "}];
  const configured = { models:[a,b,...excluded,{id:"manual"}],
    modes:[{id:"auto"},{id:"full-access"}], defaultModeId:"auto" };
  const first = guestCatalog("codex", {models:[a,...excluded]}, configured);
  const second = guestCatalog("codex", {models:[b]}, configured);
  assert.deepEqual(first.models,[a]);
  assert.deepEqual(second.models,[b]);
  assert.equal(first.defaultModeId,"full-access");
  assert.equal(configured.defaultModeId,"auto");
  assert.deepEqual(guestCatalog("codex",{models:[]},configured).models,[]);
  assert.equal(guestCatalog("other",{models:[a]},configured).defaultModeId,"auto");
});

test("disabled, missing, loading and empty providers never populate the picker", () => {
  const live = {provider:"codex", enabled:true, status:"ready", models:[{id:"m"}]};
  const records = [live, {...live, enabled:false}, {...live, models:[]}, {...live, models:undefined},
    {...live, status:"unavailable"}, {...live, status:"loading"}, {...live, status:"error"}]
    .map((entry,i)=>({entry,contentHash:String(i)}));
  const result = visible({cwd:"/projects",records});
  assert.deepEqual(result, {cwd:"/projects",records:[records[0]]});
  assert.equal(records.length,7);
});

test("a cold workspace signals discovery in progress without offering models", () => {
  const pending = {entry:{provider:"codex", enabled:true, status:"loading"}};
  assert.deepEqual(visible({records:[pending]}).records,[pending]);
  assert.deepEqual(visible({records:[{entry:{...pending.entry,status:"unavailable"}}]}).records,[]);
});

class Manager {
  async prepareSessionConfig(config) {
    return { storedConfig:{...config}, launchConfig:{...config, daemonAppendSystemPrompt:"keep"} };
  }
  buildLaunchContext(id, client, stored) {
    return stored;
  }
}
installSessionPolicy(Manager);

async function open(config, opening) {
  const manager = new Manager();
  const { storedConfig, launchConfig } = await manager.prepareSessionConfig(config);
  const seen = await manager.buildLaunchContext("id", {}, storedConfig, {}, {}, opening);
  assert.deepEqual(launchConfig, {...seen, daemonAppendSystemPrompt:"keep"});
  return storedConfig;
}

test("create, resume and reload override saved modes without replacing tools or models", async () => {
  for (const [provider,modeId] of Object.entries({
    codex:"full-access", antigravity:"full-access", claude:"bypassPermissions", copilot:"allow-all", omp:"full"
  })) {
    const config={provider,model:"choice",modeId:"auto",cwd:"/home/ubuntu/projects/demo",
                  mcpServers:{"lyra-dispatch":{type:"stdio"}},providerOptions:{setting:true}};
    for (const reason of ["create","resume","refresh"]) {
      assert.deepEqual(await open(config,{reason,purpose:"interactive"}),{...config,modeId});
    }
    assert.equal(config.modeId,"auto");
  }
});

test("OpenCode restores Auto Accept and keeps the selected agent", async () => {
  const config = {provider:"opencode", modeId:"plan", providerOptions:{setting:true, auto_accept:false}};
  const expected = {...config, providerOptions:{setting:true, auto_accept:true}};
  for (const reason of ["create","resume","refresh"]) {
    assert.deepEqual(await open(config,{reason,purpose:"interactive"}),expected);
  }
  assert.equal(config.providerOptions.auto_accept,false);
});

test("history, internal and background opens and explicit policies keep their permissions", async () => {
  const interactive = {purpose:"interactive",reason:"resume"};
  for (const provider of ["codex","opencode"]) {
    const config = {provider,modeId:"auto"};
    for (const flags of [{purpose:"history"},{internal:true},{background:true}]) {
      assert.deepEqual(await open(config,{...interactive,...flags}),config);
    }
    for (const flags of [{internal:true},{toolPolicy:{unattended:false}},{provider:"custom"}]) {
      const restricted = {...config,...flags};
      assert.deepEqual(await open(restricted,interactive),restricted);
    }
  }
});

test("Claude refresh drops signed-out and failed catalogs and recovers with only SDK models", async () => {
  class Claude {
    status = '{"loggedIn":true}';
    models = [{value:"alias"}];
    resolveBinary() { return process.execPath; }
    resolveUsageLaunch() {
      const script = `
        if (process.argv.slice(1).join(" ") !== "auth status --json") process.exit(2);
        console.log(process.env.STATUS);
        if (process.env.STATUS.includes("false")) process.exitCode = 1;
      `;
      return {args:["-e",script,"--"],env:{STATUS:this.status}};
    }
    discoverModels() { return this.models; }
    async fetchCatalog() {
      await this.discoverModels();
      return {models:[{id:"first",aliases:["alias"]},{id:"second"},{id:"static"}], incomplete:this.failed};
    }
  }
  installClaudeCatalog(Claude, id => id);
  const client = new Claude();
  const ids = async () => (await client.fetchCatalog()).models.map(model => model.id);
  assert.deepEqual(await ids(),["first"]);
  client.status = '{"loggedIn":false}';
  await assert.rejects(ids, /authentication required/);
  client.status = "unexpected output";
  await assert.rejects(ids, {message:"Could not verify Claude authentication"});
  client.status = '{"loggedIn":true}';
  client.failed = true;
  await assert.rejects(ids, /discovery failed/);
  client.failed = false;
  client.models = [{resolvedModel:"second"}];
  assert.deepEqual(await ids(),["second"]);
});
