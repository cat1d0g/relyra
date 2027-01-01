import React,{useState} from 'react';
import {useAgent,useSubscription,type PluginClientContext,type PluginComposerPillItemProps} from '@getpaseo/plugin/client';
import {ComposerPill} from '@getpaseo/plugin/client/ui';
import {submissionStatus} from './shared/submission-status';

type State='none'|'submitted'|'unresolved';
function StatusPill({agentId,workspaceId}:{agentId:string;workspaceId:string}){
 const [state,setState]=useState<State>('none');
 const stream=useSubscription(submissionStatus,{agentId,workspaceId},event=>setState(event.state));
 if(stream.status!=='live'||state==='none')return null;
 const uncertain=state==='unresolved';
 return <ComposerPill icon={uncertain?'AlertCircle':'Shield'} disabled onPress={()=>{}}
   label={uncertain?'Host Shell · отправка не подтверждена':'Host Shell · был запрос'}
   title={uncertain?'Отправка черновика не подтверждена. Откройте Runtime → Подтверждения на Mac; не повторяйте запрос.':'Runtime ранее принял черновик. Текущее состояние очереди неизвестно. Проверка и подтверждение: Runtime → Подтверждения на Mac.'}/>;
}
function VisibleAgent({agentId,workspaceId,hostId}:{agentId:string;workspaceId:string;hostId:string}){
 // Read only this tab's cached entity; remount on cwd/identity changes so
 // its former subscription cannot display stale state in another context.
 const agent=useAgent(agentId,a=>({cwd:a.cwd,background:a.background,status:a.status}));
 if(!agent?.cwd||agent.background||!['initializing','running','idle'].includes(agent.status))return null;
 return <StatusPill key={JSON.stringify([hostId,workspaceId,agentId,agent.cwd])} agentId={agentId} workspaceId={workspaceId}/>;
}
function ComposerStatus(props:PluginComposerPillItemProps){
 const id=(s:unknown):s is string=>typeof s==='string'&&/^[A-Za-z0-9_.-]{1,128}$/.test(s);
 if(!id(props.agentId)||!id(props.workspaceId)||!props.host?.id)return null;
 return <VisibleAgent key={JSON.stringify([props.host.id,props.workspaceId,props.agentId])} hostId={props.host.id} workspaceId={props.workspaceId} agentId={props.agentId}/>;
}
export default function contribute(client:PluginClientContext){
 return client.addComposerPillItem?.({id:'host-shell-submission-status',title:'Host Shell request history',Component:ComposerStatus})??(()=>{});
}
