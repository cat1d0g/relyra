import { constants, lstatSync, openSync, fstatSync, readSync, closeSync, realpathSync } from 'node:fs';
import { homedir } from 'node:os';
import { join, isAbsolute, normalize } from 'node:path';

const MAX_BYTES = 256 * 1024;
const REASONS = new Set(['none','no-git','root-outside','read-only','alias-unsupported','runtime-unavailable','unavailable']);
const unavailable = () => ({worktree:false,reason:'unavailable'});
const guestPath = path => typeof path === 'string' && path.length <= 2048 &&
  /^\/home\/ubuntu\/(projects|common)\//.test(path) && !/[\x00-\x1f\x7f\\]/.test(path) &&
  path.split('/').slice(1).every(part => part && part !== '.' && part !== '..');
const sameIdentity=(a,b)=>a.dev===b.dev&&a.ino===b.ino;
const privateDir=(s,uid)=>s.isDirectory()&&s.uid===uid&&(s.mode&0o077)===0;
const privateFile=(s,uid)=>s.isFile()&&s.uid===uid&&(s.mode&0o077)===0&&s.nlink===1&&s.size>0&&s.size<=MAX_BYTES;

export function parseProjectCatalog(data) {
  if (!data||data.version!==1||!Array.isArray(data.projects)||data.projects.length>2048) return null;
  const ids=new Set(),projects=[];
  for(const p of data.projects) {
    if(!p||typeof p.id!=='string'||!/^[a-f0-9]{32}$/.test(p.id)||ids.has(p.id)||
       typeof p.name!=='string'||p.name.length>512||!p.name.trim()||/[\x00-\x1f\x7f]/.test(p.name)||
       !guestPath(p.cwd)||typeof p.active!=='boolean'||typeof p.git!=='boolean'||
       typeof p.worktree!=='boolean'||!REASONS.has(p.reason)||(p.worktree&&(!p.git||!p.active||p.reason!=='none'))||
       (!p.worktree&&p.reason==='none'))return null;
    ids.add(p.id);
    const {id,name,cwd,active,git,worktree,reason}=p;
    projects.push({id,name,cwd,active,git,worktree,reason});
  }
  return projects;
}
export function parseCapability(data,cwd) {
  const matches=guestPath(cwd)?parseProjectCatalog(data)?.filter(p=>p.cwd===cwd):null;
  if(matches?.length!==1)return unavailable();
  const {active,worktree,reason}=matches[0];
  return active?{worktree,reason}:unavailable();
}
const stateDirectory=()=>process.env.LYRA_RUST_STATE||join(homedir(),'Library','Application Support','LyraRuntimeRust-18','state');
function readState(dir=stateDirectory()) {
  let fd;
  try {
    const uid=process.getuid?.();
    if(uid===undefined||!isAbsolute(dir)||normalize(dir)!==dir||realpathSync(dir)!==dir)return null;
    const root=lstatSync(dir);
    if(!privateDir(root,uid))return null;
    const file=join(dir,'project-capabilities.json'),before=lstatSync(file);
    if(!privateFile(before,uid))return null;
    fd=openSync(file,constants.O_RDONLY|constants.O_NOFOLLOW|constants.O_NONBLOCK);
    const st=fstatSync(fd);
    if(!privateFile(st,uid)||!sameIdentity(before,st))return null;
    const bytes=Buffer.alloc(st.size+1);
    let count=0;
    while(count<bytes.length){
      const n=readSync(fd,bytes,count,bytes.length-count,count);
      if(!n)break;
      count+=n;
    }
    const after=fstatSync(fd),current=lstatSync(file),parent=lstatSync(dir);
    if(count!==st.size||!privateFile(after,uid)||!privateFile(current,uid)||
       !sameIdentity(st,current)||!sameIdentity(root,parent)||!privateDir(parent,uid)||
       st.mtimeMs!==after.mtimeMs||st.size!==after.size||current.mtimeMs!==after.mtimeMs)return null;
    return JSON.parse(new TextDecoder('utf-8',{fatal:true}).decode(bytes.subarray(0,count)));
  }catch{return null;}
  finally{if(fd!==undefined)closeSync(fd);}
}

export function readProjectCatalog(dir=stateDirectory()){return parseProjectCatalog(readState(dir));}
export function readWorktreeCapability(cwd,dir=stateDirectory()){return guestPath(cwd)?parseCapability(readState(dir),cwd):unavailable();}
