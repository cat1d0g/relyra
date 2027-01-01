// Portable data only. There are no grants, tickets, process IDs, owner tokens,
// endpoints or claims of execution in a proposal. Runtime revalidates the plan.
const exact=(v,ks)=>!!v&&typeof v==="object"&&!Array.isArray(v)&&Object.keys(v).length===ks.length&&ks.every(k=>Object.hasOwn(v,k));
const plain=s=>typeof s==="string"&&!/[\p{Cc}\p{Cf}\p{Cs}]/u.test(s);
const identity=s=>typeof s==="string"&&/^[A-Za-z0-9_.-]{1,128}$/.test(s);
const root=s=>plain(s)&&s.length<=4096&&s.startsWith("/")&&s.slice(1).split("/").every(x=>x&&x!=="."&&x!=="..");
const program=s=>typeof s==="string"&&/^(?:\/(?:usr\/)?bin\/)?[A-Za-z0-9_-][A-Za-z0-9_.-]{0,127}$/.test(s);
const file=s=>typeof s==="string"&&s.length<=500&&s.split("/").length<=12&&s.split("/").every(x=>/^[A-Za-z0-9_-][A-Za-z0-9_. -]*$/.test(x));
const input=(s,i)=>file(s)||typeof s==="string"&&/^step:[1-5]$/.test(s)&&Number(s.slice(5))<=i;
export const proposalSteps=spec=>Object.hasOwn(spec,"steps")?spec.steps:[spec];
export function proposalSpec(v,validArg=plain){
 const step=(p,i)=>{
  if(!exact(p,["program","args","inputs"])||!program(p.program)||!Array.isArray(p.args)||p.args.length>64||
    ![...p.args].every(x=>validArg(x)&&x.length<=2048)||p.args.reduce((n,x)=>n+x.length,0)>12000||
    !Array.isArray(p.inputs)||p.inputs.length>12||![...p.inputs].every(x=>input(x,i))||new Set(p.inputs).size!==p.inputs.length)return null;
  return {program:p.program,args:[...p.args],inputs:[...p.inputs]};
 };
 if(exact(v,["steps"])){
  if(!Array.isArray(v.steps)||v.steps.length<2||v.steps.length>6)return null;
  const steps=[...v.steps].map(step);
  return steps.every(Boolean)?{steps}:null;
 }
 return step(v,0);
}
export function hostShellProposal(v){
 if(!exact(v,["version","type","status","source","spec"])||v.version!==1||v.type!=="host-shell-proposal"||v.status!=="draft-not-executed")return null;
 const s=v.source;
 if(!exact(s,["agent","workspace","cwd"])||!identity(s.agent)||!identity(s.workspace)||!root(s.cwd))return null;
 const spec=proposalSpec(v.spec);if(!spec)return null;
 const canonical={version:1,type:"host-shell-proposal",status:"draft-not-executed",source:{agent:s.agent,workspace:s.workspace,cwd:s.cwd},spec};
 return new TextEncoder().encode(JSON.stringify(canonical)).length<=32000?canonical:null;
}
