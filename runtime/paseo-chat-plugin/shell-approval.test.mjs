import {test} from 'node:test';
import assert from 'node:assert/strict';
import {inChat,shellRows,shellLiteral,shellPreflightState,ordinaryShellApprovalAvailable} from './client/shell-approval.mjs';
const hint={kind:'shell-link',hostId:'s1',vm:'vm1',parent:'p',project:'/guest/p',id:'wire'};
const detail={...hint,kind:'shell',id:'approval',requestId:'wire',command:'echo yes'};
test('pairing hint cannot borrow a command or decision from another request, host or chat',()=>{
  assert.deepEqual(shellRows([hint],[detail]),[detail]);
  for(const field of ['requestId','hostId','vm','parent','project'])assert.deepEqual(shellRows([hint],[{...detail,[field]:'other'}]),[hint]);
  const agent={id:'p',hostId:'s1'},hosts=[{status:'online',serverId:'s1',label:'vm1'}];
  assert(inChat(detail,agent,hosts));
  assert(!inChat(detail,{...agent,id:'other'},hosts));assert(!inChat(detail,{...agent,hostId:'s2'},hosts));
  assert(!inChat(detail,agent,[{...hosts[0],label:'vm2'}]));assert(!inChat(detail,agent,[{...hosts[0],status:'offline'}]));
});
test('static preflight blocks ordinary approval only while checking or when a named tool is definitely missing',()=>{
  assert.equal(shellPreflightState(detail),'unknown');assert(ordinaryShellApprovalAvailable(detail));
  for(const [state,allowed] of [['checking',false],['missing',false],['available',true],['unknown',true]]){
    const request={...detail,toolchainPreflight:{state,executable:'cargo'}};
    assert.equal(shellPreflightState(request),state);assert.equal(ordinaryShellApprovalAvailable(request),allowed);
  }
  assert(ordinaryShellApprovalAvailable({...detail,toolchainPreflight:{state:'missing'}}));
  assert(ordinaryShellApprovalAvailable({...detail,toolchainPreflight:{state:'missing',executable:'../bad'}}));
  assert(ordinaryShellApprovalAvailable({...detail,guestBuildReason:'guest choice',toolchainPreflight:{state:'missing',executable:'cargo'}}));
});
test('shell preview distinguishes multiline, control, bidi and quote characters',()=>{
  const raw='a\nb"\u202ed\u0007';const shown=shellLiteral(raw);assert.equal(JSON.parse(shown),raw);
  assert(!/[\n\u0007\u202e]/.test(shown));assert(shown.includes('\\u202e'));
});
