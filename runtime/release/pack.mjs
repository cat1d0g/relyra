// Maintainer-only local release packaging. No network, publication or implicit signing key.
import fs from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import {createHash} from 'node:crypto';
import {spawnSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';

const MAX_BUNDLE = 96 * 1024 * 1024;
const hex = data => createHash('sha256').update(data).digest('hex');
const fail = message => { throw new Error(message); };
const equalKeys = (o, keys) => o && typeof o === 'object' && !Array.isArray(o) && Object.keys(o).sort().join(',') === [...keys].sort().join(',');
const canonical = file => {
  if (!path.isAbsolute(file) || path.normalize(file) !== file || fs.realpathSync(file) !== file) fail('Expected canonical absolute path');
  return file;
};
function privateDir(dir) {
  const s = fs.lstatSync(canonical(dir));
  if (!s.isDirectory() || s.isSymbolicLink() || s.uid !== process.getuid() || (s.mode & 0o7777) !== 0o700) fail('Expected owner-private directory');
}
function readRegular(root, rel, limit) {
  const f = path.join(root, rel), s = fs.lstatSync(f);
  if (fs.realpathSync(f) !== f || !s.isFile() || s.isSymbolicLink() || s.nlink !== 1 || s.uid !== process.getuid() || (s.mode & 0o7022) !== 0 || s.size > limit) fail(`Unsafe file: ${rel}`);
  const data = fs.readFileSync(f), after = fs.lstatSync(f);
  if (s.ino !== after.ino || s.dev !== after.dev || s.size !== after.size || s.mtimeMs !== after.mtimeMs || s.ctimeMs !== after.ctimeMs) fail(`Changed file: ${rel}`);
  return {data, mode:s.mode & 0o7777};
}
// Release artifacts must not expose the maintainer's home or compiler cache.
// This complements compiler path remapping; it is not a general secret scanner.
export function assertPublicBuild(data) {
  const home=os.homedir();
  const binary=data.toString('latin1');
  if ((home && home!=='/' && data.includes(Buffer.from(home+'/'))) ||
      /\/Users\/[^\x00-\x20/]+\//.test(binary) ||
      /\/home\/[^\x00-\x20/]+\/(?:\.cargo|\.rustup|Code|Documents)\//.test(binary))
    fail('Release artifact contains personal build paths; rebuild with path remapping');
}
function walk(root, rel='') {
  const result=[];
  for (const leaf of fs.readdirSync(path.join(root,rel)).sort()) {
    const child=rel ? `${rel}/${leaf}` : leaf, s=fs.lstatSync(path.join(root,child));
    if (s.isSymbolicLink()) fail(`Symlink in distribution: ${child}`);
    if (s.isDirectory()) { privateDir(path.join(root,child)); result.push(...walk(root,child)); }
    else if (s.isFile()) result.push(child);
    else fail(`Non-regular entry: ${child}`);
  }
  return result;
}
export function inspectDistribution(dir) {
  privateDir(dir);
  const manifest=readRegular(dir,'bundle/bundle.json',1024*1024).data;
  const pin=hex(manifest), b=JSON.parse(manifest);
  if (!equalKeys(b,['version','target','guest_arch','gateway','entries']) || b.version!==3 || b.gateway!==false || !['macos-aarch64','macos-x86_64'].includes(b.target) || b.target!==`macos-${b.guest_arch}` || !Array.isArray(b.entries)) fail('Unsupported sealed distribution');
  const names=[`guest/relay-bin/${b.guest_arch}/lyra-mounts`,'native/lyra-runtime','native/mounts-receipt.json','ui/app.js','ui/index.html','ui/style.css','ui/vendor/addon-fit.js','ui/vendor/addon-fit.LICENSE','ui/vendor/xterm.js','ui/vendor/xterm.css','ui/vendor/xterm.LICENSE'].sort();
  if (b.entries.length!==names.length || !b.entries.every((e,i)=>e.path===names[i])) fail('Unexpected bundle roster');
  let total=0;
  for (const e of b.entries) {
    if(!equalKeys(e,['path','mode','size','sha256','mtime']) || ![0o600,0o700].includes(e.mode) || !Number.isSafeInteger(e.size) || e.size<1 || !/^[a-f0-9]{64}$/.test(e.sha256) || !equalKeys(e.mtime,['sec','nsec']) || !Number.isSafeInteger(e.mtime.sec) || e.mtime.sec<0 || !Number.isInteger(e.mtime.nsec) || e.mtime.nsec<0 || e.mtime.nsec>=1e9) fail('Invalid sealed entry');
    total+=e.size; if(total>MAX_BUNDLE)fail('Bundle exceeds release size limit');
    const f=readRegular(dir,`bundle/${e.path}`,MAX_BUNDLE);
    if(f.mode!==e.mode || f.data.length!==e.size || hex(f.data)!==e.sha256)fail(`Bundle hash mismatch: ${e.path}`);
    assertPublicBuild(f.data);
  }
  const files=['Lyra.command','Lyra.sh','bundle/bundle.json',...names.map(n=>`bundle/${n}`)].sort();
  if (walk(dir).join('\n')!==files.join('\n')) fail('Unexpected distribution file');
  const first=readRegular(dir,'Lyra.sh',4096), second=readRegular(dir,'Lyra.command',4096);
  const h=b.entries.find(e=>e.path==='native/lyra-runtime').sha256;
  if(first.mode!==0o700 || second.mode!==0o700 || !first.data.equals(second.data) || !first.data.includes(Buffer.from(h)) || !first.data.includes(Buffer.from(pin))) fail('Launch scripts do not bind the bundle');
  const digests = Object.fromEntries(b.entries.map(e => [`bundle/${e.path}`,e.sha256]));
  digests['bundle/bundle.json'] = pin;
  digests['Lyra.sh'] = hex(first.data); digests['Lyra.command'] = hex(second.data);
  return {platform:'macos',arch:b.guest_arch,files,digests,bundle_pin:pin};
}
export function pack(version,key,output,distributions) {
  if (!/^(0|[1-9]\d{0,8})\.(0|[1-9]\d{0,8})\.(0|[1-9]\d{0,8})$/.test(version)) fail('Use stable version x.y.z');
  if (!distributions.length || distributions.length>2) fail('Pass one or two macOS distributions');
  const keyStat=fs.lstatSync(canonical(key));
  if(!keyStat.isFile() || keyStat.isSymbolicLink() || keyStat.nlink!==1 || keyStat.uid!==process.getuid() || (keyStat.mode&0o077)!==0)fail('Signing key must be owner-private regular file');
  privateDir(path.dirname(output));
  if (!path.isAbsolute(output) || path.normalize(output)!==output || fs.existsSync(output)) fail('Use a new absolute output directory');
  const input=distributions.map(dir=>({dir,...inspectDistribution(dir)}));
  if(new Set(input.map(x=>x.arch)).size!==input.length)fail('Duplicate architecture');
  fs.mkdirSync(output,{mode:0o700});
  let ok=false;
  try {
    const artifacts=[];
    for (const a of input.sort((x,y)=>x.arch.localeCompare(y.arch))) {
      const filename=`relyra-${a.platform}-${a.arch}.zip`, dst=path.join(output,filename);
      const z=spawnSync('/usr/bin/zip',['-q','-X','-9',dst,...a.files],{cwd:a.dir,env:{PATH:'/usr/bin:/bin',LANG:'C'},stdio:'inherit'});
      if(z.status!==0)fail('ZIP packaging failed');
      // A concurrent edit must not be signed; compare exact reviewed entry roster/digests again.
      const after=inspectDistribution(a.dir);
      if(after.bundle_pin!==a.bundle_pin || after.files.join('\n')!==a.files.join('\n'))fail('Distribution changed while packaging');
      const list=spawnSync('/usr/bin/unzip',['-Z1',dst],{encoding:'utf8',maxBuffer:16384});
      if(list.status!==0 || list.stdout.trimEnd().split('\n').sort().join('\n')!==a.files.join('\n'))fail('ZIP roster mismatch');
      for(const entry of a.files){const got=spawnSync('/usr/bin/unzip',['-p',dst,entry],{maxBuffer:MAX_BUNDLE});if(got.status!==0||hex(got.stdout)!==a.digests[entry])fail(`ZIP bytes mismatch: ${entry}`);}
      const bytes=readRegular(output,filename,MAX_BUNDLE).data;
      artifacts.push({platform:a.platform,arch:a.arch,filename,sha256:hex(bytes),size:bytes.length,bundle_pin:a.bundle_pin});
    }
    const manifestPath=path.join(output,'manifest.json');
    fs.writeFileSync(manifestPath,JSON.stringify({schema:1,repository:'cat1d0g/relyra',version,artifacts})+'\n',{mode:0o600,flag:'wx'});
    const sign=spawnSync('/usr/bin/ssh-keygen',['-Y','sign','-f',key,'-n','relyra-release',manifestPath],{stdio:'inherit',env:{PATH:'/usr/bin:/bin',LANG:'C',HOME:process.env.HOME??''}});
    if(sign.status!==0 || !fs.existsSync(manifestPath+'.sig'))fail('Signing failed');
    ok=true; return artifacts;
  } finally { if(!ok)fs.rmSync(output,{recursive:true,force:true}); }
}
if (process.argv[1] && path.resolve(process.argv[1])===fileURLToPath(import.meta.url)) {
  try { const [version,key,output,...dist]=process.argv.slice(2); if(!version||!key||!output)fail('Usage: node pack.mjs VERSION ABSOLUTE_ED25519_KEY NEW_ABSOLUTE_OUTPUT SEALED_DIST [OTHER_ARCH_DIST]'); console.log(JSON.stringify(pack(version,key,output,dist))); }
  catch(e){ console.error(e.message);process.exitCode=1; }
}
