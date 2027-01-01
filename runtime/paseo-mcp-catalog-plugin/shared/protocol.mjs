export const keys=(v,required,optional=[])=>v!==null&&typeof v==="object"&&!Array.isArray(v)&&required.every(k=>Object.hasOwn(v,k))&&Object.keys(v).every(k=>required.includes(k)||optional.includes(k));
export const revision=v=>Number.isSafeInteger(v)&&v>=0;
export const serverId=v=>typeof v==="string"&&/^[a-z][a-z0-9_-]{0,63}$/.test(v);
export const toolName=v=>typeof v==="string"&&/^[A-Za-z0-9_.-]{1,128}$/.test(v);
const hash=v=>typeof v==="string"&&/^[a-f0-9]{64}$/.test(v);
const bytes=v=>new TextEncoder().encode(v).length;
const label=(v,max)=>typeof v==="string"&&bytes(v)<=max;
const schema=v=>v!==null&&typeof v==="object"&&!Array.isArray(v)&&v.type==="object"&&bytes(JSON.stringify(v))<=24*1024;
export const capability=v=>keys(v,["version","token"])&&v.version===1&&hash(v.token);
export function inputAllowed(v){
 if(!v||typeof v!=="object")return false;
 switch(v.op){
  case "catalog":return keys(v,["op"]);
  case "endpoint-status":return keys(v,["op","expected_revision","server"])&&revision(v.expected_revision)&&serverId(v.server);
  case "pick-register":return keys(v,["op","expected_revision"])&&revision(v.expected_revision);
  case "set-enabled":return keys(v,["op","expected_revision","server","enabled"])&&revision(v.expected_revision)&&serverId(v.server)&&typeof v.enabled==="boolean";
  case "remove":return keys(v,["op","expected_revision","server"])&&revision(v.expected_revision)&&serverId(v.server);
  case "revoke-tool":return keys(v,["op","expected_revision","server","tool"])&&revision(v.expected_revision)&&serverId(v.server)&&toolName(v.tool);
  default:return false;
 }
}
const tool=t=>keys(t,["name","description","inputSchema","declaration_sha256","permission"])&&toolName(t.name)&&label(t.description,512)&&schema(t.inputSchema)&&hash(t.declaration_sha256)&&["unverified","revoked"].includes(t.permission);
const server=s=>keys(s,["id","name","description","source","manifest_sha256","enabled_intent","invocation_supported","tools"])&&serverId(s.id)&&label(s.name,128)&&label(s.description,512)&&s.source==="owner-manifest"&&hash(s.manifest_sha256)&&typeof s.enabled_intent==="boolean"&&s.invocation_supported===false&&Array.isArray(s.tools)&&s.tools.length<=64&&s.tools.every(tool)&&new Set(s.tools.map(t=>t.name)).size===s.tools.length;
export const endpointStatusAllowed=v=>keys(v,["revision","server","endpoint_status","invocation_supported"])&&revision(v.revision)&&serverId(v.server)&&["not-configured","unavailable","pinned"].includes(v.endpoint_status)&&v.invocation_supported===false;
export function resultAllowed(input,v){
 if(!inputAllowed(input))return false;
 if(input.op==="endpoint-status")return endpointStatusAllowed(v)&&v.revision===input.expected_revision&&v.server===input.server;
 return keys(v,["revision","invocation_supported","servers"])&&revision(v.revision)&&v.invocation_supported===false&&Array.isArray(v.servers)&&v.servers.length<=32&&v.servers.every(server)&&new Set(v.servers.map(s=>s.id)).size===v.servers.length&&(input.op==="catalog"||v.revision>=input.expected_revision);
}
