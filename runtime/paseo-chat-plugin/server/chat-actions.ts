import { spawn } from "node:child_process";
import { homedir } from "node:os";
import { join } from "node:path";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import { renameChatRpc,unlinkChatRpc } from "../shared/chat-actions";
import { validateDeleteRoute } from "../shared/delete-target.mjs";
import { projectPath } from "../shared/routing.mjs";

// Only the two native guest CLI operations below can mutate agent metadata.
// A UUID is never passed to the CLI until its host, project, workspace and row
// have been checked. The detach operation also verifies the exact current parent.
const script=String.raw`
import base64, json, os, re, subprocess, sys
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
    if p.returncode!=0: raise RuntimeError("Paseo rejected operation")
    return json.loads(p.stdout)
def valid_project(cwd):
    return isinstance(cwd,str) and not re.search(r"[\x00-\x1f\x7f\\]",cwd) and (cwd=="/home/ubuntu" or (cwd.startswith("/home/ubuntu/projects/") and all(p not in ("",".","..") for p in cwd[len("/home/ubuntu/projects/"):].split("/"))))
def inspect_target():
    status=run("status")
    if status.get("serverId")!=expected["hostId"] or status.get("listen")!="127.0.0.1:6767":
        raise RuntimeError("VM daemon identity changed")
    detail=run("agent","inspect",expected["agentId"])
    rows=run("agent","ls","--all","--global")
    if not isinstance(rows,list): raise RuntimeError("Invalid agent list")
    found=[row for row in rows if isinstance(row,dict) and row.get("id")==expected["agentId"]]
    if len(found)!=1: raise RuntimeError("Agent unavailable")
    row=found[0]
    if detail.get("Id")!=expected["agentId"] or row.get("background") is not False or row.get("workspaceId")!=expected["workspaceId"] or not valid_project(detail.get("Cwd")) or detail.get("Cwd")!=expected["cwd"]:
        raise RuntimeError("Agent changed")
    labels=row.get("labels")
    if not isinstance(labels,dict): raise RuntimeError("Invalid agent labels")
    return detail,labels
before,labels=inspect_target()
if expected["action"]=="rename":
    title=expected["title"]
    if not isinstance(title,str) or not 1<=len(title)<=120 or title.strip()!=title or re.search(r"[\x00-\x1f\x7f]",title):
        raise RuntimeError("Invalid title")
    run("agent","update",expected["agentId"],"--name="+title)
    detail,_=inspect_target()
    if detail.get("Name")!=title: raise RuntimeError("Rename not verified")
    print(json.dumps({"title":title}))
elif expected["action"]=="unlink":
    parent=labels.get("paseo.parent-agent-id")
    parent_host=labels.get("paseo.parent-server-id",expected["hostId"])
    if parent!=expected["parentAgentId"] or parent_host!=expected["parentHostId"] or (parent==expected["agentId"] and parent_host==expected["hostId"]):
        raise RuntimeError("Agent parent changed")
    run("agent","detach",expected["agentId"])
    detail,labels=inspect_target()
    if labels.get("paseo.parent-agent-id") or labels.get("paseo.parent-server-id") or detail.get("ParentAgentId") not in (None,"","-"):
        raise RuntimeError("Detach not verified")
    print(json.dumps({"unlinked":True}))
else: raise RuntimeError("Invalid operation")
`;

type ActionRoute={hostId:string,agentId:string,vm:string,cwd:string,workspaceId:string};
type Rename=ActionRoute&{action:"rename",title:string};
type Unlink=ActionRoute&{action:"unlink",parentHostId:string,parentAgentId:string};
function guestAction(target:Rename|Unlink):Promise<any>{
  validateDeleteRoute(target.hostId,target.agentId,target.vm);
  if(!projectPath(target.cwd))throw Error("Некорректный проект чата.");
  if(target.action==="unlink"){
    validateDeleteRoute(target.parentHostId,target.parentAgentId,target.vm);
    if(target.parentAgentId===target.agentId&&target.parentHostId===target.hostId)throw Error("Чат не является субагентом.");
  }
  return new Promise((resolve,reject)=>{
    const config=join(homedir(),"Library/Application Support/LyraRuntime/vms",target.vm,"ssh/client.conf");
    const payload=Buffer.from(JSON.stringify(target)).toString("base64");
    const program=Buffer.from(script).toString("base64");
    const command="python3 -c \"import base64;exec(base64.b64decode('"+program+"'))\" '"+payload+"'";
    const child=spawn("/usr/bin/ssh",["-F",config,"-o","BatchMode=yes","-o","StrictHostKeyChecking=yes","-o","ForwardAgent=no","-o","ForwardX11=no","-o","ConnectTimeout=5",target.vm,command],{stdio:["ignore","pipe","pipe"]});
    const failure=target.action==="rename"?"Переименование":"Отвязка";
    let stdout="",stderr="",settled=false;
    const finish=(error?:Error,result?:unknown)=>{if(settled)return;settled=true;clearTimeout(timer);error?reject(error):resolve(result);};
    const timer=setTimeout(()=>{child.kill();finish(Error(failure+" не подтверждена. Проверь список чатов перед повтором."));},60000);
    child.stdout.on("data",b=>{stdout+=b.toString();if(stdout.length>65536){child.kill();finish(Error("Ответ слишком большой."));}});
    child.stderr.on("data",b=>{stderr+=b.toString();if(stderr.length>65536){child.kill();finish(Error("Ответ слишком большой."));}});
    child.on("error",()=>finish(Error("Не удалось подключиться к VM.")));
    child.on("close",code=>{
      if(code!==0)return finish(Error(failure+" не подтверждена. Чат или связь могли измениться; обнови список."));
      try{const result=JSON.parse(stdout);if(target.action==="rename"?result.title!==target.title:result.unlinked!==true)throw Error();finish(undefined,result);}
      catch{finish(Error(failure+" не подтверждена. Проверь список чатов."));}
    });
  });
}
export function registerChatActions(server:PluginServerContext){
  server.handle(renameChatRpc,async target=>{
    const result=await guestAction({...target,action:"rename"});
    return {title:result.title};
  });
  server.handle(unlinkChatRpc,async target=>{
    await guestAction({...target,action:"unlink"});
    return {unlinked:true as const};
  });
}
