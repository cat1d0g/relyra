import React from 'react';
import {SidebarRow} from '@getpaseo/plugin/client/ui';
import type {PluginClientContext} from '@getpaseo/plugin/client';
import {catalogRpc} from './shared/catalog';
import {McpCatalog} from './client/catalog';
export default function contribute(client:PluginClientContext){
 const removeScreen=client.addScreen({id:'mcp-catalog',title:'MCP',Component:props=><McpCatalog {...props} call={input=>client.rpc(catalogRpc,input)}/>});
 const removeItem=client.addSidebarHeaderItem({id:'mcp-catalog',title:'MCP',Component:()=>(
   <SidebarRow icon="BookOpen" label="MCP" onPress={()=>void client.openScreen({screenId:'mcp-catalog'})}/>
 )});
 return()=>{removeItem();removeScreen();};
}
