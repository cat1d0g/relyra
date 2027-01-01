import test from 'node:test';
import assert from 'node:assert/strict';
import {checkProposal,checkReceipt} from './shared/check-request.mjs';
import {checkProposal as browser} from '../ui/app.js';
test('Paseo and Runtime handoff parsers agree; no arbitrary commands, paths or grants',()=>{
 const proposal={version:1,type:'rust-check-proposal',project:'a'.repeat(16),root:'/a/b',workspace:'wks_a',entry:'src/lib.rs',kind:'lib',files:['src/z.rs','src/lib.rs']};
 assert.deepEqual(checkProposal(proposal),browser(proposal));
 assert.deepEqual(checkProposal(proposal).files,['src/lib.rs','src/z.rs']);
 for(const v of [{...proposal,files:['src/lib.rs','src/LIB.rs']},{...proposal,files:['src/lib.rs','src/../z.rs']},{...proposal,files:['src/lib.rs','/tmp/z.rs']},{...proposal,files:['src/lib.rs','src/.hidden.rs']},{...proposal,root:'/a/../b'},{...proposal,project:'wrong'},{...proposal,command:'cargo test'},{...proposal,files:[]},{...proposal,entry:'src/not-listed.rs'},null,[]]){
  assert.equal(checkProposal(v),null);assert.equal(browser(v),null);
 }
 const p=checkProposal(proposal),sha='a'.repeat(64);
 const receipt={version:1,type:'rust-check-owner-receipt',proposal:p,passed:true,source_sha256:sha,toolchain_sha256:sha,files:p.files.map(path=>({path,sha256:sha}))};
 assert.deepEqual(checkReceipt(JSON.stringify(receipt),p),receipt);
 for(const v of [{...receipt,proposal:{...p,workspace:'other'}},{...receipt,files:[]},{...receipt,source_sha256:'x'},{...receipt,owner:'secret'}])assert.equal(checkReceipt(JSON.stringify(v),p),null);
});
