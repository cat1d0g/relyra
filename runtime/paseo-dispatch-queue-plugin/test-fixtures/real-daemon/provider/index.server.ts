import type { PluginServerContext } from "@getpaseo/plugin/server";
import type { ProviderRegistration, ProviderConnection } from "@getpaseo/plugin/server/provider";
const model={id:"synthetic",label:"Synthetic test fixture",thinkingOptions:[{id:"medium",label:"Medium"}]};
const catalog={models:[model],modes:[],defaultModel:"synthetic",defaultThinkingOption:"medium",thinkingOptions:[{id:"medium",label:"Medium"}]};
export default function contribute(server:PluginServerContext){
 server.registerProvider({
  id:"lyrafixture",label:"Synthetic test fixture (no AI)",async status(){return {available:true}},async connect(){ 
   const listeners=new Set<any>();const emit=(event:any)=>{for(const f of listeners)f(event)};
   return {version:1,capabilities:["prompt.message"],async send(input:any){
    queueMicrotask(()=>{
     if(input.type==="catalog")emit({type:"catalog",requestId:input.requestId,catalog});
     else if(input.type==="session.open"){emit({type:"session.opened",sessionId:input.sessionId,requestId:input.requestId,cwd:input.config.cwd,capabilities:["prompt.message"],restoration:"core"});emit({type:"session.config",sessionId:input.sessionId,config:{...catalog,model:"synthetic",thinkingOption:"medium"}});emit({type:"session.ready",sessionId:input.sessionId,requestId:input.requestId});}
     else if(input.type==="session.prompt"){emit({type:"session.prompt_result",sessionId:input.sessionId,clientMessageId:input.prompt.clientMessageId,result:{type:"completed"}});}
     else if(input.type==="session.close"){emit({type:"session.closed",sessionId:input.sessionId});emit({type:"request.completed",requestId:input.requestId});}
     else if(input.requestId)emit({type:"request.failed",requestId:input.requestId,error:{code:"fixture-unsupported",message:"Synthetic fixture supports no tools"}});
    });
   },onEvent(fn:any){listeners.add(fn);return ()=>listeners.delete(fn)},async close(){listeners.clear()} } as ProviderConnection;
  }
 } as ProviderRegistration);
 return ()=>{};
}
