import type {PluginServerContext} from '@getpaseo/plugin/server';
import {skillsRpc} from './shared/skills';
import {makeTransport} from './server/transport.mjs';
export default function contribute(server:PluginServerContext){
 const call=makeTransport({trustDir:process.env.LYRA_RUST_SKILLS_TRUST_DIR});
 server.handle(skillsRpc,async input=>{
  try{return skillsRpc.output.parse(await call(input));}catch{return {error:'unavailable' as const};}
 });
 // Paseo 0.22.4 requires a contribution cleanup callback. RPC handlers
 // belong to the plugin generation and are released by the server runtime.
 return ()=>{};
}
