import test from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync,writeFileSync,chmodSync,symlinkSync,linkSync,rmSync,mkdirSync,realpathSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {parseCapability,readWorktreeCapability,parseProjectCatalog,readProjectCatalog} from './server/project-capabilities.mjs';
import {capabilityFromRpc,capabilityMessage} from './shared/worktree-capability.mjs';
const cwd='/home/ubuntu/projects/a b';
const row={id:'a'.repeat(32),name:'project',cwd,active:true,git:true,worktree:true,reason:'none'};
const data=(...projects)=>({version:1,projects});
const missing={worktree:false,reason:'unavailable'};
test('only exact guest project paths, no duplicate project mapping',()=>{
 assert.deepEqual(parseCapability(data(row),cwd),{worktree:true,reason:'none'});
 for(const path of [cwd+'/child','/Users/me/a','/home/ubuntu/projects/a b/../x','/home/ubuntu/common/a b'])
   assert.deepEqual(parseCapability(data(row),path),missing);
 assert.deepEqual(parseCapability(data(row,{...row,id:'b'.repeat(32)}),cwd),missing);
 assert.deepEqual(parseCapability(data(row,row),cwd),missing);
 for(const reason of ['no-git','root-outside','read-only','alias-unsupported','runtime-unavailable','unavailable']){
   const denied={...row,worktree:false,reason};
   assert.deepEqual(parseCapability(data(denied),cwd),{worktree:false,reason});
   assert.ok(capabilityMessage(denied).length>0);
 }
 assert.deepEqual(parseCapability(data({...row,git:false}),cwd),missing);
 assert.deepEqual(parseCapability(data({...row,reason:'no-git'}),cwd),missing);
});
test('private capability file re-read every call; invalid paths/modes/links/size fail closed',()=>{
 const root=mkdtempSync(join(realpathSync(tmpdir()),'lyra-cap-test-'));
 try{
   const state=join(root,'state');mkdirSync(state,{mode:0o700});
   const file=join(state,'project-capabilities.json');
   function save(value){writeFileSync(file,JSON.stringify(value),{mode:0o600});}
   assert.deepEqual(readWorktreeCapability(cwd,state),missing);
   save(data(row));assert.deepEqual(readWorktreeCapability(cwd,state),{worktree:true,reason:'none'});
   save(data({...row,worktree:false,reason:'read-only'}));assert.deepEqual(readWorktreeCapability(cwd,state),{worktree:false,reason:'read-only'});
   chmodSync(file,0o644);assert.deepEqual(readWorktreeCapability(cwd,state),missing);chmodSync(file,0o600);
   chmodSync(state,0o755);assert.deepEqual(readWorktreeCapability(cwd,state),missing);chmodSync(state,0o700);
   const other=join(root,'other');linkSync(file,other);assert.deepEqual(readWorktreeCapability(cwd,state),missing);rmSync(other);
   rmSync(file);writeFileSync(other,JSON.stringify(data(row)),{mode:0o600});symlinkSync(other,file);
   assert.deepEqual(readWorktreeCapability(cwd,state),missing);
   rmSync(file);save(data(row));
   const alias=join(root,'alias');symlinkSync(state,alias);
   assert.deepEqual(readWorktreeCapability(cwd,alias),missing);
   writeFileSync(file,' '.repeat(256*1024+1));assert.deepEqual(readWorktreeCapability(cwd,state),missing);
 }finally{rmSync(root,{recursive:true,force:true});}
});
test('renderer accepts only positive matching RPC result; malformed response cannot authorize worktree',()=>{
 assert.deepEqual(capabilityFromRpc({worktreeCapability:{worktree:true,reason:'none'}}),{worktree:true,reason:'none'});
 for(const reply of [null,{}, {error:'unavailable'},{worktreeCapability:{worktree:true,reason:'read-only'}},{worktreeCapability:{worktree:false,reason:'unknown'}}])
   assert.equal(capabilityFromRpc(reply).worktree,false);
});

test('project catalog exposes explicit metadata without host details and respects disabled state',()=>{
 const explicit={...row,cwd:'/home/ubuntu/common/shared/course-15',hostPath:'/Users/person/secret'};
 assert.deepEqual(parseProjectCatalog(data(explicit)),[{...row,cwd:explicit.cwd}]);
 assert.equal(parseProjectCatalog(data({...row,active:false,worktree:true})),null);
 const inactive={...explicit,active:false,worktree:false,reason:'runtime-unavailable'};
 assert.deepEqual(parseCapability(data(inactive),inactive.cwd),missing);
 assert.equal(parseProjectCatalog(data({...explicit,active:undefined})),null);
});
