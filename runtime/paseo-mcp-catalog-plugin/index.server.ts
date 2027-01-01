import type {PluginServerContext} from '@getpaseo/plugin/server';
import {catalogRpc} from './shared/catalog';
import {makeTransport} from './server/transport.mjs';
export default function contribute(server:PluginServerContext){
 const call=makeTransport({trustDir:process.env.LYRA_RUST_MCP_TRUST_DIR});
 server.handle(catalogRpc,async input=>{
  try{return catalogRpc.output.parse(await call(input));}catch{return {error:'unavailable' as const};}
 });
 // Paseo 0.22.4 requires a contribution cleanup callback. RPC handlers
 // belong to the plugin generation and are released by the server runtime.
 return ()=>{};
}
