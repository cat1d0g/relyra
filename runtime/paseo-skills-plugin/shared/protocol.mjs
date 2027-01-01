const hex=(n)=>new RegExp("^[a-f0-9]{"+n+"}$");
const reserved=new Set(["dispatch","dispatch-leader","dispatch-worker"]);
export const skillId=v=>typeof v==="string"&&/^[a-z][a-z0-9-]{0,47}$/.test(v)&&!reserved.has(v);
export const jobId=v=>typeof v==="string"&&hex(32).test(v);
export const keys=(v,required,optional=[])=>v!==null&&typeof v==="object"&&!Array.isArray(v)&&required.every(k=>Object.hasOwn(v,k))&&Object.keys(v).every(k=>required.includes(k)||optional.includes(k));
const line=(v,max)=>typeof v==="string"&&!!v&&[...v].length<=max&&v.trim()===v&&!/[\x00-\x1f\x7f]/.test(v);
const body=v=>typeof v==="string"&&!!v.trim()&&new TextEncoder().encode(v).length<=16384&&!/[\x00-\x08\x0b\x0c\x0e-\x1f\x7f]/.test(v);
const providers=v=>Array.isArray(v)&&v.length<=16&&v.every(s=>typeof s==="string"&&/^[a-z][a-z0-9._-]{0,47}$/.test(s))&&new Set(v).size===v.length;
export function definition(v){return keys(v,["id","name","description","body"],["providers"])&&skillId(v.id)&&line(v.name,80)&&line(v.description,300)&&body(v.body)&&(!Object.hasOwn(v,"providers")||providers(v.providers));}
export function inputAllowed(v){
 if(!v||typeof v!=="object")return false;
 switch(v.op){
  case "skills-catalog":return keys(v,["op"]);
  case "save-skill":return keys(v,["op","skill"])&&definition(v.skill);
  case "set-skill-enabled":return keys(v,["op","id","enabled"])&&skillId(v.id)&&typeof v.enabled==="boolean";
  case "remove-skill":return keys(v,["op","id"])&&skillId(v.id);
  case "import-skill-status":return keys(v,["op","id"])&&jobId(v.id);
  case "pick-import-skill":return keys(v,["op","kind"])&&["directory","zip"].includes(v.kind);
  default:return false;
 }
}
export const capability=v=>keys(v,["version","token"])&&v.version===1&&typeof v.token==="string"&&hex(64).test(v.token);
const bundle=v=>keys(v,["main","files","bytes"])&&typeof v.main==="string"&&v.main.length<=1024&&/\.md$/i.test(v.main)&&!/[\x00-\x1f\x7f\\]/.test(v.main)&&v.main.split("/").every(p=>p&&p!=="."&&p!=="..")&&Number.isInteger(v.files)&&v.files>0&&v.files<=4096&&Number.isSafeInteger(v.bytes)&&v.bytes>=0&&v.bytes<=512*1024*1024;
const row=v=>v?.builtin===true?
 keys(v,["id","name","description","enabled","builtin","providers"])&&v.id==="dispatch"&&line(v.name,80)&&line(v.description,300)&&v.enabled===true&&Array.isArray(v.providers)&&v.providers.length===0:
 keys(v,["id","name","description","enabled","builtin","providers"],["body","bundle"])&&skillId(v.id)&&v.builtin===false&&line(v.name,80)&&line(v.description,300)&&typeof v.enabled==="boolean"&&providers(v.providers)&&
 (Object.hasOwn(v,"bundle")?!Object.hasOwn(v,"body")&&v.providers.length===0&&bundle(v.bundle):body(v.body));
const receipt=v=>keys(v,["id","state"],["error"])&&jobId(v.id)&&
 (v.state==="failed"?typeof v.error==="string"&&v.error.length<=600:!Object.hasOwn(v,"error")&&["running","complete"].includes(v.state));
export function resultAllowed(input,v){
 switch(input.op){
  case "skills-catalog":return keys(v,["revision","skills"],["importJob"])&&Number.isSafeInteger(v.revision)&&v.revision>=0&&Array.isArray(v.skills)&&v.skills.length<=65&&v.skills.every(row)&&new Set(v.skills.map(s=>s.id)).size===v.skills.length&&(!Object.hasOwn(v,"importJob")||receipt(v.importJob));
  case "pick-import-skill":return keys(v,["importJob"])&&receipt(v.importJob);
  case "import-skill-status":return keys(v,["importJob"])&&receipt(v.importJob)&&v.importJob.id===input.id;
  case "save-skill":case "set-skill-enabled":case "remove-skill":return keys(v,["accepted"])&&v.accepted===true;
  default:return false;
 }
}
