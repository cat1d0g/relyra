import {spawn} from 'node:child_process';
import {homedir} from 'node:os';
import {join} from 'node:path';
import type {PluginServerContext} from '@getpaseo/plugin/server';
import {vmUsageRpc} from '../shared/vm-usage';
// Only the fixed, documented usage command on a pinned Lyra guest. Never return account labels,
// report IDs, raw errors, credentials, or arbitrary CLI output to the client.
const program=String.raw`
import base64,json,math,os,re,subprocess,sys
from pathlib import Path
q=json.loads(base64.b64decode(sys.argv[1]))
root=Path.home()/'.local/share/lyra-paseo'
base=[str(root/'0.22.3/app/node_modules/.bin/paseo'),'--home',str(root/'state')]
env=dict(os.environ);env.pop('PASEO_HOST',None);env.pop('PASEO_HOME',None)
env['PATH']=str(root/'0.22.3/node/bin')+':'+str(Path.home()/'.local/bin')+':'+env.get('PATH','')
def run(*args,timeout=18):
 p=subprocess.run(base+list(args)+['--json'],env=env,capture_output=True,text=True,timeout=timeout)
 if p.returncode:raise RuntimeError('Paseo usage unavailable')
 return json.loads(p.stdout)
status=run('status')
if status.get('serverId')!=q['hostId'] or status.get('listen')!='127.0.0.1:6767':raise RuntimeError('VM identity changed')
# A poll uses cached/manual reports as supplied by Paseo. An explicit refresh is the equivalent
# of the native refresh control, including manual Antigravity sources.
reports=run('usage','ls',*(['--refresh'] if q['refresh'] else []),timeout=40)
if not isinstance(reports,list):raise RuntimeError('Unexpected usage shape')
rows=[]
for row in reports[:32]:
 if not isinstance(row,dict):continue
 pid=row.get('sourceId','')
 if not isinstance(pid,str) or not re.fullmatch(r'[A-Za-z0-9._:-]{1,80}',pid):continue
 r=row.get('report') or {};windows=[]
 for w in (r.get('windows') or [])[:12]:
  if not isinstance(w,dict):continue
  seconds=w.get('durationSeconds')
  label='5h' if seconds==18000 else 'wk' if seconds==604800 else str(w.get('shortLabel') or w.get('label') or 'лимит')[:40]
  used=w.get('usedPct');remain=w.get('remainingPct')
  if type(used) not in (int,float) or not math.isfinite(used):used=100-remain if type(remain) in (int,float) and math.isfinite(remain) else None
  windows.append(dict(label=label,used=max(0,min(100,used)) if used is not None else None))
 rows.append(dict(provider=pid,label=str(row.get('sourceLabel') or pid)[:80],manual=row.get('refresh')=='manual',status=str(r.get('status') or 'unknown')[:40],windows=windows))
print(json.dumps(dict(rows=rows),ensure_ascii=True))
`;
export function registerVmUsage(server:PluginServerContext){
  server.handle(vmUsageRpc,async request=>new Promise((resolve,reject)=>{
    const config=join(homedir(),'Library/Application Support/LyraRuntime/vms',request.vm,'ssh/client.conf');
    const payload=Buffer.from(JSON.stringify(request)).toString('base64');
    const code=Buffer.from(program).toString('base64');
    const command=`python3 -c "import base64;exec(base64.b64decode('${code}'))" '${payload}'`;
    const proc=spawn('/usr/bin/ssh',['-F',config,'-o','BatchMode=yes','-o','StrictHostKeyChecking=yes','-o','ForwardAgent=no','-o','ForwardX11=no','-o','ConnectTimeout=5',request.vm,command],{stdio:['ignore','pipe','ignore']});
    let out='',done=false;
    const finish=(error?:Error,value?:any)=>{if(done)return;done=true;clearTimeout(timer);error?reject(error):resolve(value);};
    const timer=setTimeout(()=>{proc.kill();finish(Error('Лимиты не получены.'));},65000);
    proc.stdout.on('data',b=>{out+=b.toString();if(out.length>65536){proc.kill();finish(Error('Ответ слишком большой.'));}});
    proc.on('error',()=>finish(Error('VM недоступна.')));
    proc.on('close',code=>{if(code!==0)return finish(Error('Лимиты недоступны.'));try{finish(undefined,JSON.parse(out));}catch{finish(Error('Некорректный ответ квот.'));}});
  }));
}
