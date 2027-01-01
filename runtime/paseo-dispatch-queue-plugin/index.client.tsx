import React from 'react';
import {SidebarRow} from '@getpaseo/plugin/client/ui';
import type {PluginClientContext} from '@getpaseo/plugin/client';
import {handoffRpc} from './shared/handoff';
import {DispatchQueue} from './client/queue';
import {RustCheck} from './client/rust-check';
export default function contribute(client:PluginClientContext){
 const removeScreen=client.addScreen({id:'dispatch-handoff',title:'Dispatch',Component:props=><DispatchQueue {...props} call={input=>client.rpc(handoffRpc,input)}/>});
 const removeItem=client.addSidebarHeaderItem({id:'dispatch-handoff',title:'Dispatch',Component:()=>(
   <SidebarRow icon="ListTodo" label="Dispatch" onPress={()=>void client.openScreen({screenId:'dispatch-handoff'})}/>
 )});
 const removeCheck=client.addWorkspacePanel({id:'rust-check',title:'Rust Check',icon:'ListTodo',Component:RustCheck});
 return()=>{removeCheck();removeItem();removeScreen();};
}
