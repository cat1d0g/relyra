import type {PluginServerContext} from '@getpaseo/plugin/server';
import {handoffRpc} from './shared/handoff';
import {makeTransport} from './server/transport.mjs';
import {makeAdapter} from './server/adapter.mjs';
export default function contribute(server:PluginServerContext){
 const perform=makeAdapter({call:makeTransport({trustDir:process.env.LYRA_RUST_DISPATCH_TRUST_DIR})});
 server.handle(handoffRpc,async (input,{paseo})=>{
  try{return handoffRpc.output.parse(await perform(paseo,input));}
  catch{return {kind:'error' as const,error:'unavailable' as const};}
 });
 return ()=>{};
}
