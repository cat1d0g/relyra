import { spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import { homedir } from "node:os";
import { join } from "node:path";
import { existsSync,readdirSync } from "node:fs";
import {ChatOperationQueue} from "./chat-operation-queue.mjs";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import { prepareDeleteChat,confirmDeleteChat,chatOperationsRpc } from "../shared/delete-chat";
import { validateDeleteRoute,validateCascadeHosts,validateDeleteTarget,cascadeTargets,sameDeletionTarget,verifyCascadeProgress,cascadeKey } from "../shared/delete-target.mjs";

// Fixed guest-only program; each destructive target is re-inspected on its own
// pinned VM immediately before mutation. The inventory includes archived agents.
const script=String.raw`
import base64, json, os, subprocess, sys
from pathlib import Path
expected=json.loads(base64.b64decode(sys.argv[1]))
root=Path.home()/".local/share/lyra-paseo"
paseo=root/"0.22.3/app/node_modules/.bin/paseo"
env=dict(os.environ)
env.pop("PASEO_HOST",None);env.pop("PASEO_HOME",None)
env["PATH"]=str(root/"0.22.3/node/bin")+":"+str(Path.home()/".local/bin")+":"+env.get("PATH","")
base=[str(paseo),"--home",str(root/"state")]
def run(*args):
    p=subprocess.run(base+list(args)+["--json"],env=env,capture_output=True,text=True,timeout=18)
    if p.returncode!=0: raise RuntimeError("Paseo rejected "+args[0])
    return json.loads(p.stdout)
def title(value):
    return value if isinstance(value,str) and value not in ("","-") else "Новая сессия"
def row_target(row):
    labels=row.get("labels") or {}
    if not isinstance(labels,dict): raise RuntimeError("Invalid agent labels")
    cwd=row.get("cwd")
    if cwd=="~": cwd="/home/ubuntu"
    elif isinstance(cwd,str) and cwd.startswith("~/"): cwd="/home/ubuntu/"+cwd[2:]
    return {"hostId":expected["hostId"],"vm":expected["vm"],"agentId":row.get("id"),"cwd":cwd,
            "title":title(row.get("name")),"status":row.get("status"),"archivedAt":row.get("archivedAt") or None,
            "workspaceId":row.get("workspaceId"),"background":row.get("background"),
            "parentAgentId":labels.get("paseo.parent-agent-id"),"parentHostId":labels.get("paseo.parent-server-id")}
def rows():
    result=run("ls","--all","--global")
    if not isinstance(result,list) or len(result)>4000 or any(not isinstance(r,dict) or not isinstance(r.get("id"),str) for r in result):
        raise RuntimeError("Invalid agent list")
    return result
status=run("status")
if status.get("serverId")!=expected["hostId"] or status.get("listen")!="127.0.0.1:6767":
    raise RuntimeError("VM daemon identity changed")
all_rows=rows()
if expected["action"]=="inventory":
    print(json.dumps({"rows":[row_target(r) for r in all_rows]}));sys.exit(0)
row=next((x for x in all_rows if x["id"]==expected["agentId"]),None)
if row is None: raise RuntimeError("Agent is unavailable")
inspect=run("inspect",expected["agentId"])
target=row_target(row)
cwd=inspect.get("Cwd")
if not isinstance(cwd,str) or not (cwd=="/home/ubuntu" or (cwd.startswith("/home/ubuntu/projects/") and all(p not in ("",".","..") for p in cwd[len("/home/ubuntu/projects/"):].split("/")))):
    raise RuntimeError("Invalid project")
if inspect.get("Id")!=expected["agentId"] or target["background"] is not False:
    raise RuntimeError("Agent is unavailable")
if target["cwd"]!=cwd or target["title"]!=title(inspect.get("Name")) or target["status"]!=inspect.get("Status") or target["archivedAt"]!=(inspect.get("ArchivedAt") or None):
    raise RuntimeError("Agent changed during inspection")
for key in ("hostId","agentId","vm","cwd","title","status","archivedAt","workspaceId","parentAgentId","parentHostId"):
    if target[key]!=expected[key]: raise RuntimeError("Agent changed; confirm again")
if expected["action"]=="stop":
    if target["archivedAt"]: raise RuntimeError("Archived agent cannot be stopped")
    run("stop",target["agentId"])
    stopped=run("inspect",target["agentId"])
    if stopped.get("Id")!=target["agentId"] or stopped.get("Status") in ("running","initializing"):
        raise RuntimeError("Stop not verified")
    print(json.dumps({"stopped":True}));sys.exit(0)
if expected["action"]=="archive":
    if target["archivedAt"]: raise RuntimeError("Agent already archived")
    run("archive",target["agentId"],"--force")
    archived=run("inspect",target["agentId"])
    if archived.get("Id")!=target["agentId"] or not archived.get("ArchivedAt"): raise RuntimeError("Archive not verified")
    print(json.dumps({"archivedAt":archived["ArchivedAt"]}));sys.exit(0)
if expected["action"]!="delete": raise RuntimeError("Invalid action")
run("delete",target["agentId"])
if any(row["id"]==target["agentId"] for row in rows()): raise RuntimeError("Deletion not verified")
print(json.dumps({"deleted":True}))
`;
type Route=ReturnType<typeof validateDeleteRoute>;
type Target=ReturnType<typeof validateDeleteTarget>;
type Host={hostId:string,vm:string,online:boolean};
type Action="archive"|"delete";
const vms=()=>join(homedir(),"Library/Application Support/LyraRuntime/vms");
function guestAction(target:Route|Target,action:"inventory"|"stop"|Action):Promise<any>{
  return new Promise((resolve,reject)=>{
    const config=join(vms(),target.vm,"ssh/client.conf");
    const request={...target,action};
    const payload=Buffer.from(JSON.stringify(request)).toString("base64");
    const program=Buffer.from(script).toString("base64");
    const command="python3 -c \"import base64;exec(base64.b64decode('"+program+"'))\" '"+payload+"'";
    const child=spawn("/usr/bin/ssh",["-F",config,"-o","BatchMode=yes","-o","StrictHostKeyChecking=yes","-o","ForwardAgent=no","-o","ForwardX11=no","-o","ConnectTimeout=5",target.vm,command],{stdio:["ignore","pipe","pipe"]});
    let stdout="",stderr="",settled=false;
    const finish=(error?:Error,result?:unknown)=>{if(settled)return;settled=true;clearTimeout(timer);error?reject(error):resolve(result);};
    const timer=setTimeout(()=>{child.kill();finish(Error("Нет подтверждения операции. Проверь список чатов перед повтором."));},60000);
    child.stdout.on("data",b=>{stdout+=b.toString();if(stdout.length>2*1024*1024){child.kill();finish(Error("Ответ слишком большой."));}});
    child.stderr.on("data",b=>{stderr+=b.toString();if(stderr.length>65536){child.kill();finish(Error("Ответ слишком большой."));}});
    child.on("error",()=>finish(Error("Не удалось подключиться к VM.")));
    child.on("close",code=>{
      if(code!==0)return finish(Error("Не удалось подтвердить операцию на "+target.vm+". Проверь список или состояние VM."));
      try{const result=JSON.parse(stdout);if(action==="inventory"&&!Array.isArray(result.rows))throw Error();if(action==="stop"&&result.stopped!==true)throw Error();if(action==="delete"&&result.deleted!==true)throw Error();if(action==="archive"&&typeof result.archivedAt!=="string")throw Error();finish(undefined,result);}
      catch{finish(Error("Операция не подтверждена. Проверь список."));}
    });
  });
}
// Do not accept an incomplete frontend inventory. A configured pinned VM may
// contain a descendant even if it is currently disconnected in Paseo.
function checkedHosts(route:Route,hosts:Host[]){
  const checked=validateCascadeHosts(route,hosts) as Host[];
  const configured=readdirSync(vms(),{withFileTypes:true}).filter(e=>e.isDirectory()&&/^lyra-qemu-[a-z0-9][a-z0-9-]{0,28}$/.test(e.name)&&existsSync(join(vms(),e.name,"ssh/client.conf"))).map(e=>e.name);
  if(configured.some(vm=>!checked.some(h=>h.vm===vm)))throw Error("Не все настроенные VM доступны. Подключи их для проверки связанных чатов.");
  return checked;
}
async function inventory(route:Route,hosts:Host[]){
  const checked=checkedHosts(route,hosts);
  const results=await Promise.all(checked.map(h=>guestAction(validateDeleteRoute(h.hostId,route.agentId,h.vm),"inventory")));
  return results.flatMap((result,i)=>result.rows.map((row:any)=>{
    if(!row||row.hostId!==checked[i].hostId||row.vm!==checked[i].vm)throw Error("VM не подтвердила принадлежность чатов.");return row;
  }));
}
function verifyQuiesce(before:Target[],after:Target[]){
  if(before.length!==after.length||!before.every((a,i)=>sameDeletionTarget({...a,status:after[i].status},after[i])))throw Error("Дерево связанных чатов изменилось. Подтверди заново.");
}
function verifyFinalDelete(targets:Target[],rows:any[]){
  const removed=new Set(targets.map(cascadeKey));
  if(rows.some(r=>removed.has(cascadeKey(r))||r.parentAgentId&&removed.has(`${r.parentHostId??r.hostId}:${r.parentAgentId}`)))throw Error("В дереве остался связанный чат. Проверь список; новые чаты не удалены.");
}
export function registerDeleteChat(server:PluginServerContext){
  const pending=new Map<string,{route:Route,targets:Target[],hosts:Host[],action:Action,expires:number}>();
  const queue=new ChatOperationQueue(execute);
  server.handle(prepareDeleteChat,async ({hostId,agentId,vm,hosts,action})=>{
    const route=validateDeleteRoute(hostId,agentId,vm);
    const checked=checkedHosts(route,hosts);
    const targets=cascadeTargets(route,await inventory(route,checked)) as Target[];
    if(queue.conflicts(targets))throw Error("Чат уже находится в очереди.");
    const target=targets.at(-1)!;
    if(action==="archive"&&target.archivedAt)throw Error("Чат уже архивирован.");
    for(const [token,p] of pending)if(p.expires<=Date.now())pending.delete(token);
    if(pending.size>=30)throw Error("Слишком много подтверждений. Повтори позже.");
    const token=randomUUID();
    pending.set(token,{route,targets,hosts:checked,action,expires:Date.now()+90000});
    return {token,hostId:target.hostId,agentId:target.agentId,title:target.title,cwd:target.cwd,vm:target.vm,status:target.status,archived:!!target.archivedAt,
      descendants:targets.slice(0,-1).map(a=>({hostId:a.hostId,agentId:a.agentId,vm:a.vm,title:a.title,archived:!!a.archivedAt}))};
  });
  server.handle(confirmDeleteChat,async ({token})=>{
    const request=pending.get(token);pending.delete(token);
    if(!request||request.expires<=Date.now())throw Error("Подтверждение истекло. Открой меню снова.");
    return queue.enqueue(token,request);
  });
  server.handle(chatOperationsRpc,()=>({jobs:queue.snapshot()}));
  async function execute(request:{route:Route,targets:Target[],hosts:Host[],action:Action,expires:number}){
    let affected=0,stopped=0,mutationAttempted=false;
    try{
      const {route,hosts,action}=request;
      let targets=cascadeTargets(route,await inventory(route,hosts)) as Target[];
      verifyQuiesce(request.targets,targets);
      // Stop running parents first so they cannot normally spawn more children.
      // Re-read topology before/after each stop; only status changes are allowed.
      for(const original of [...targets].reverse()){
        const candidate=targets.find(a=>cascadeKey(a)===cascadeKey(original))!;
        if(candidate.archivedAt||candidate.status!=="running"&&candidate.status!=="initializing")continue;
        mutationAttempted=true;await guestAction(candidate,"stop");stopped++;
        const fresh=cascadeTargets(route,await inventory(route,hosts)) as Target[];
        verifyQuiesce(targets,fresh);targets=fresh;
      }
      if(targets.some(t=>t.status==="running"||t.status==="initializing"))throw Error("Связанный агент снова работает. Повтори после остановки.");
      const completed=new Set<string>();
      for(const target of targets){
        const current=cascadeTargets(route,await inventory(route,hosts)) as Target[];
        verifyCascadeProgress(targets,current,completed,action);
        if(action==="archive"&&target.archivedAt){completed.add(cascadeKey(target));continue;}
        mutationAttempted=true;await guestAction(target,action);affected++;completed.add(cascadeKey(target));
      }
      const finalRows=await inventory(route,hosts);
      if(action==="delete")verifyFinalDelete(targets,finalRows);
      else verifyCascadeProgress(targets,cascadeTargets(route,finalRows),completed,action);
      return {completed:true as const,action,affected};
    }catch(error){
      const message=error instanceof Error?error.message:"Не удалось подтвердить операцию.";
      if(mutationAttempted)throw Error(`Операция прервана: подтверждено изменений ${affected}, остановок ${stopped}. Возможны другие изменения; проверь список. ${message}`);
      throw Error(message);
    }
  }
  return ()=>{pending.clear();queue.close();};
}
