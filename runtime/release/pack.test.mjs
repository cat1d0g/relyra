// Run against an already-built, known clean sealed distribution. No network.
import fs from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {assertPublicBuild,inspectDistribution,pack} from './pack.mjs';
const dist=fs.realpathSync(process.argv[2]??'');
assert(process.argv.length===3,'pass one sealed distribution');
process.umask(0o077);
assert.throws(()=>assertPublicBuild(Buffer.from('/Users/fixture/.cargo/registry/src/lib.rs')),/personal build paths/);
assert.throws(()=>assertPublicBuild(Buffer.from('/home/fixture/.rustup/toolchain/lib.rs')),/personal build paths/);
assert.doesNotThrow(()=>assertPublicBuild(Buffer.from('/relyra-build/cargo/registry/src/lib.rs')));
const root=fs.mkdtempSync(path.join(fs.realpathSync(os.tmpdir()),'relyra-release-test-'));
try {
 const key=path.join(root,'fixture-key');
 assert.equal(spawnSync('/usr/bin/ssh-keygen',['-q','-t','ed25519','-N','','-f',key]).status,0);
 const source=inspectDistribution(dist), out=path.join(root,'release');
 const artifacts=pack('0.1.1',key,out,[dist]);
 assert.equal(artifacts.length,1); assert.equal(artifacts[0].bundle_pin,source.bundle_pin);
 const allowed=path.join(root,'allowed');
 fs.writeFileSync(allowed,'relyra-release '+fs.readFileSync(key+'.pub','utf8'),{mode:0o600});
 const manifest=path.join(out,'manifest.json');
 const verify=data=>spawnSync('/usr/bin/ssh-keygen',['-Y','verify','-f',allowed,'-I','relyra-release','-n','relyra-release','-s',manifest+'.sig'],{input:data}).status;
 const raw=fs.readFileSync(manifest); assert.equal(verify(raw),0); assert.notEqual(verify(Buffer.concat([raw,Buffer.from('x')])),0);
 const untrusted=path.join(root,'unexpected'); fs.cpSync(dist,untrusted,{recursive:true,preserveTimestamps:true});
 fs.writeFileSync(path.join(untrusted,'extra.txt'),'synthetic',{mode:0o600});
 assert.throws(()=>inspectDistribution(untrusted),/Unexpected distribution file/);
 fs.unlinkSync(path.join(untrusted,'extra.txt')); fs.appendFileSync(path.join(untrusted,'bundle','ui','index.html'),'!');
 assert.throws(()=>inspectDistribution(untrusted),/Bundle hash mismatch/);
 const reject=path.join(root,'reject'); assert.throws(()=>pack('0.1.1-rc.1',key,reject,[dist])); assert(!fs.existsSync(reject));
 assert.throws(()=>pack('0.1.1',key,reject,[dist,dist])); assert(!fs.existsSync(reject));
 console.log('PASS release pack, signature and tamper/extra/duplicate/prerelease rejection');
} finally {fs.rmSync(root,{recursive:true,force:true});}
