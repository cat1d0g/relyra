import React from 'react';
import {SidebarRow} from '@getpaseo/plugin/client/ui';
import type {PluginClientContext} from '@getpaseo/plugin/client';
import {skillsRpc} from './shared/skills';
import {SkillsCatalog} from './client/skills';
export default function contribute(client:PluginClientContext){
 const removeScreen=client.addScreen({id:'skills',title:'Skills',Component:props=><SkillsCatalog {...props} call={input=>client.rpc(skillsRpc,input)}/>});
 const removeItem=client.addSidebarHeaderItem({id:'skills',title:'Skills',Component:()=>(
   <SidebarRow icon="BookOpen" label="Skills" onPress={()=>void client.openScreen({screenId:'skills'})}/>
 )});
 return()=>{removeItem();removeScreen();};
}
