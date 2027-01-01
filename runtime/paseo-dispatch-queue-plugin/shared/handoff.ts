import {defineRpc} from '@getpaseo/plugin';
import {z} from 'zod';
const hex=(n:number)=>z.string().regex(new RegExp('^[a-f0-9]{'+n+'}$'));
const base={project:hex(16),scope:hex(32)};
const taskBase={...base,task:hex(32)};
const reasoning=z.enum(['low','medium','high','max']);
const task=z.object({id:hex(32),scope:hex(32),title:z.string(),prompt:z.string(),reasoning,
 state:z.enum(['pending-handoff','handoff-claimed','completion-reported','cancelled','archived']),
 created_revision:z.number().int().nonnegative(),previous:hex(32).nullable(),reported_summary:z.string().nullable()}).strict();
const parent=z.object({scope:hex(32),project:hex(16),parent:z.string(),active_count:z.number().int().nonnegative(),active_limit:z.literal(4)}).strict();
const route=z.object({serverId:z.string(),parentId:z.string(),workspaceId:z.string(),directory:z.string(),provider:z.string(),model:z.string(),reasoning}).strict();
const input=z.discriminatedUnion('op',[
 z.object({op:z.literal('enqueue'),...base,revision:z.number().int().nonnegative(),previous:hex(32).nullable(),title:z.string().min(1).max(128),prompt:z.string().min(1).max(8192),reasoning}).strict(),
 z.object({op:z.literal('list'),...base}).strict(),
 z.object({op:z.literal('prepare'),...taskBase}).strict(),
 z.object({op:z.literal('confirm'),...taskBase,confirmation:z.string().uuid()}).strict(),
 z.object({op:z.literal('observe'),...taskBase}).strict(),
 z.object({op:z.literal('report'),...taskBase,summary:z.string().max(8192)}).strict(),
 z.object({op:z.literal('withdraw'),...taskBase}).strict(),
 z.object({op:z.literal('archive'),...taskBase,revision:z.number().int().nonnegative()}).strict(),
 z.object({op:z.literal('cancel-pending'),...taskBase}).strict(),
]);
const output=z.discriminatedUnion('kind',[
 z.object({kind:z.literal('error'),error:z.enum(['denied','stale','unsupported-reasoning','unavailable','manual-stop','unresolved'])}).strict(),
 z.object({kind:z.literal('queued'),task}).strict(),
 z.object({kind:z.literal('queue'),revision:z.number().int().nonnegative(),parent_scope:parent,tasks:z.array(task).max(256)}).strict(),
 z.object({kind:z.literal('review'),confirmation:z.string().uuid(),project:hex(16),scope:hex(32),task,route}).strict(),
 z.object({kind:z.literal('handoff'),requested:reasoning,effective:z.string().max(128).nullable(),task:hex(32),childId:z.string().uuid(),phase:z.enum(['creation-unresolved','not-submitted','submission-unresolved','submitted']),status:z.enum(['initializing','running','idle','error','closed']).nullable(),active:z.boolean(),manualStop:z.literal(true),canReport:z.boolean(),canWithdraw:z.boolean()}).strict(),
 z.object({kind:z.literal('done'),state:z.enum(['cancelled','completion-reported','archived'])}).strict(),
]);
export type HandoffInput=z.infer<typeof input>;
export type HandoffResult=z.infer<typeof output>;
export const handoffRpc=defineRpc({name:'lyra-rust.dispatch-owner-handoff',input,output});
