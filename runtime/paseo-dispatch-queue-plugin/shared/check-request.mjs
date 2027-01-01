// Portable JSON handoff only. Never transport credentials, grants, or file contents.
const exact=(v,ks)=>v&&typeof v==="object"&&!Array.isArray(v)&&Object.keys(v).length===ks.length&&ks.every(k=>Object.hasOwn(v,k));
const pathOk=p=>typeof p==="string"&&p.length<=200&&p.startsWith("src/")&&p.endsWith(".rs")&&p.split("/").length<=10&&p.split("/").every(x=>/^[A-Za-z0-9_-][A-Za-z0-9_.-]*$/.test(x));
const rootOk=p=>typeof p==="string"&&p.length<=4096&&p.startsWith("/")&&!/[\x00-\x1f\x7f]/.test(p)&&p.slice(1).split("/").every(x=>x&&x!=="."&&x!=="..");
const keyOk=p=>typeof p==="string"&&/^[a-f0-9]{16}$/.test(p);
const workspaceOk=p=>typeof p==="string"&&/^[A-Za-z0-9_.-]{1,128}$/.test(p);
const hashOk=h=>typeof h==="string"&&/^[a-f0-9]{64}$/.test(h);
export function checkProposal(value){
 if(!exact(value,["version","type","project","root","workspace","entry","kind","files"])||value.version!==1||value.type!=="rust-check-proposal"||
   !keyOk(value.project)||!rootOk(value.root)||!workspaceOk(value.workspace)||!["lib","bin"].includes(value.kind)||!pathOk(value.entry)||
   !Array.isArray(value.files)||value.files.length===0||value.files.length>32||
   !value.files.every(pathOk)||!value.files.includes(value.entry)||new Set(value.files.map(x=>x.toLowerCase())).size!==value.files.length)return null;
 return {version:1,type:"rust-check-proposal",project:value.project,root:value.root,workspace:value.workspace,entry:value.entry,kind:value.kind,files:[...value.files].sort()};
}
export function checkReceipt(raw,proposal){
 if(typeof raw!=="string"||raw.length>32000||!proposal)return null;
 let v;try{v=JSON.parse(raw)}catch{return null;}
 const p=checkProposal(v?.proposal);
 if(!exact(v,["version","type","proposal","passed","source_sha256","toolchain_sha256","files"])||v.version!==1||v.type!=="rust-check-owner-receipt"||
   JSON.stringify(p)!==JSON.stringify(proposal)||typeof v.passed!=="boolean"||!hashOk(v.source_sha256)||!hashOk(v.toolchain_sha256)||
   !Array.isArray(v.files)||v.files.length!==p.files.length||!v.files.every((f,i)=>exact(f,["path","sha256"])&&f.path===p.files[i]&&hashOk(f.sha256)))return null;
 return v;
}
