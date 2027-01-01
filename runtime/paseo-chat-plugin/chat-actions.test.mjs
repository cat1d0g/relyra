import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { spawnSync } from "node:child_process";

// Exercise the exact guest program with a fixture CLI only. Never invoke SSH.
const source=readFileSync(new URL("./server/chat-actions.ts",import.meta.url),"utf8");
const script=source.split("const script=String.raw`")[1].split("`;")[0];
const route={hostId:"srv_host",agentId:"00000000-0000-0000-0000-000000000001",vm:"lyra-qemu-test",cwd:"/home/ubuntu/projects/sample",workspaceId:"wks_test"};
const parent={parentHostId:"srv_other",parentAgentId:"00000000-0000-0000-0000-000000000002"};
const fixture=String.raw`#!/usr/bin/env python3
import json,os,sys
from pathlib import Path
home=Path(os.environ["HOME"])
f=home/"fixture.json"
s=json.loads(f.read_text())
a=sys.argv[3:-1]
assert sys.argv[1]=="--home" and sys.argv[-1]=="--json"
if a==["status"]: output={"serverId":s["hostId"],"listen":"127.0.0.1:6767"}
elif a[:2]==["agent","inspect"]: output={"Id":s["id"],"Cwd":s["cwd"],"Name":s["name"],"ParentAgentId":s["labels"].get("paseo.parent-agent-id")}
elif a==["agent","ls","--all","--global"]: output=[{"id":s["id"],"workspaceId":s["workspaceId"],"background":False,"labels":s["labels"]}]
elif a[:2]==["agent","update"]:
    assert a[2]==s["id"] and a[3].startswith("--name=") and len(a)==4
    s["name"]=a[3][7:];s["mutations"].append("rename");f.write_text(json.dumps(s));output={}
elif a[:2]==["agent","detach"]:
    assert a[2]==s["id"] and len(a)==3
    s["labels"].pop("paseo.parent-agent-id",None);s["labels"].pop("paseo.parent-server-id",None);s["mutations"].append("unlink");f.write_text(json.dumps(s));output={}
else: raise RuntimeError(a)
print(json.dumps(output))
`;
function run(t,request,changed={}){
 const home=mkdtempSync(join(tmpdir(),"lyra-actions-"));t.after(()=>rmSync(home,{recursive:true,force:true}));
 const bin=join(home,".local/share/lyra-paseo/0.22.3/app/node_modules/.bin");mkdirSync(bin,{recursive:true});
 writeFileSync(join(bin,"paseo"),fixture,{mode:0o700});
 const state={hostId:route.hostId,id:route.agentId,cwd:route.cwd,workspaceId:route.workspaceId,name:"Before",labels:{"paseo.parent-server-id":parent.parentHostId,"paseo.parent-agent-id":parent.parentAgentId,"lyra.task-id":"kept"},mutations:[],...changed};
 const file=join(home,"fixture.json");writeFileSync(file,JSON.stringify(state));
 const result=spawnSync("python3",["-c",script,Buffer.from(JSON.stringify({...route,...request})).toString("base64")],{env:{...process.env,HOME:home},encoding:"utf8",timeout:15000});
 return {result,state:JSON.parse(readFileSync(file,"utf8"))};
}
test("rename uses exact title as a single native CLI argument",t=>{
 const title="- Чат ' \" $HOME ; $(echo noop)";
 const {result,state}=run(t,{action:"rename",title});
 assert.equal(result.status,0,result.stderr);assert.deepEqual(JSON.parse(result.stdout),{title});assert.deepEqual(state.mutations,["rename"]);assert.equal(state.name,title);
});
test("unlink removes exact cross-host relationship without changing project or name",t=>{
 const {result,state}=run(t,{action:"unlink",...parent});
 assert.equal(result.status,0,result.stderr);assert.deepEqual(JSON.parse(result.stdout),{unlinked:true});assert.deepEqual(state.mutations,["unlink"]);assert.deepEqual(state.labels,{"lyra.task-id":"kept"});assert.equal(state.cwd,route.cwd);assert.equal(state.name,"Before");
});
test("stale parent, wrong host/workspace and illegal titles cause no mutation",t=>{
 for(const [request,changed] of [
  [{action:"unlink",...parent,parentHostId:"srv_stale"},{}],
  [{action:"unlink",...parent,parentAgentId:"00000000-0000-0000-0000-000000000003"},{}],
  [{action:"rename",title:"Valid"},{hostId:"srv_wrong"}],
  [{action:"rename",title:"Valid"},{workspaceId:"wks_other"}],
  [{action:"rename",title:"Valid"},{cwd:"/home/ubuntu/projects/sample/.."}],
  [{action:"rename",title:"Invalid\nTitle"},{}],
 ]){const {result,state}=run(t,request,changed);assert.notEqual(result.status,0);assert.deepEqual(state.mutations,[]);}
});
