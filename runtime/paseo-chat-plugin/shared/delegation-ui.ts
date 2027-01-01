import {defineRpc} from '@getpaseo/plugin';
import {z} from 'zod';
import {isPublicHttps,isSkillImportPath,isSkillMainPath} from './extensions-config.mjs';
const vm=z.string().regex(/^lyra-qemu-[a-z0-9][a-z0-9-]{0,28}$/),id=z.string().regex(/^[a-f0-9]{32}$/),agent=z.string().regex(/^[A-Za-z0-9_-]{1,128}$/);
const basePending=z.object({vm,parent:agent,id,project:z.string(),title:z.string(),task:z.string(),expiresAt:z.number().int().positive()});
const delegationPending=basePending.extend({kind:z.literal('delegation').optional(),target:vm,provider:z.string(),thinkingOptionId:z.string().regex(/^[A-Za-z0-9._-]{1,64}$/).optional(),isolate:z.boolean().optional()});
const mcpPending=basePending.extend({kind:z.literal('mcp'),server:z.string(),tool:z.string(),argumentsJson:z.string()});
const childPending=basePending.extend({kind:z.literal("child"),target:vm,provider:z.string()});
const portPending=basePending.extend({kind:z.literal('port')});
const applyPending=basePending.extend({kind:z.literal('apply')});
const shellKey=z.string().regex(/^[a-f0-9]{64}$/);
const shellLink=basePending.extend({kind:z.literal('shell-link'),hostId:agent});
const toolchainRow=z.object({id,path:z.string().max(4096)});
const toolchainPick=z.object({state:z.enum(['picking','ready','failed','cancelled']),token:id,path:z.string().max(4096).optional(),executable:z.string().regex(/^[A-Za-z0-9][A-Za-z0-9._+-]{0,127}$/).optional()}).refine(v=>v.executable===undefined||(v.state==='ready'&&!!v.path));
const toolchainPreflight=z.object({state:z.enum(['checking','available','missing','unknown']),executable:z.string().regex(/^[A-Za-z0-9][A-Za-z0-9._+-]{0,127}$/).optional()}).strict().refine(v=>!['available','missing'].includes(v.state)||!!v.executable);
const shellPending=basePending.extend({kind:z.literal('shell'),hostId:agent,requestId:id,cwd:z.string().max(1024),command:z.string().min(1).max(8192),guestBuildReason:z.string().min(1).max(512).optional(),activeToolchain:toolchainRow.optional(),toolchainPick:toolchainPick.optional(),toolchainPreflight:toolchainPreflight.optional()});
const pending=z.union([shellLink,shellPending,mcpPending,portPending,applyPending,childPending,delegationPending]);
const forward=z.object({id,vm,direction:z.enum(['host_to_vm','vm_to_host']),protocol:z.enum(['http','tcp']),source_port:z.number().int().min(1024).max(65535),listen_port:z.number().int().min(1024).max(65535),expiresAt:z.number().int().positive()});
export type PortForward=z.infer<typeof forward>;
const limit=z.object({seconds:z.number().nullable(),remaining:z.number().min(0).max(100).nullable(),resetsAt:z.string().nullable(),label:z.string().optional()});
const policyKey=z.string().regex(/^[a-f0-9]{64}$/);
const model=z.object({id,policyKey,enabled:z.boolean(),model:z.string(),vendor:z.string(),access:z.string(),limits:z.array(limit).nullable(),quotaGroup:z.string().nullable(),quotaRefresh:z.string()});
const extensionId=z.string().regex(/^[a-z][a-z0-9_-]{0,63}$/),extensionName=z.string().trim().min(1).max(160).refine(v=>new TextEncoder().encode(v).length<=160&&!/[\x00-\x1f\x7f]/.test(v));
const args=z.array(z.string().max(4096).refine(v=>!v.includes('\0')&&new TextEncoder().encode(v).length<=4096)).max(64).refine(v=>new TextEncoder().encode(JSON.stringify(v)).length<=16384);
const absoluteCommand=z.string().min(2).max(2048).regex(/^\/[^\x00-\x1f\x7f]+$/).refine(v=>new TextEncoder().encode(v).length<=2048);
const serverBase=z.object({id:extensionId,name:extensionName,enabled:z.boolean()});
const mcpConfig=z.discriminatedUnion('transport',[serverBase.extend({transport:z.literal('stdio'),command:absoluteCommand,args,network:z.boolean().optional()}).strict(),serverBase.extend({transport:z.literal('http'),url:z.string().refine(isPublicHttps)}).strict()]);
// Public list is deliberately a projection. Never include environment or headers.
const extensionServer=serverBase.extend({transport:z.enum(['stdio','http']),command:z.string().optional(),url:z.string().refine(isPublicHttps).optional(),network:z.boolean().optional(),argc:z.number().int().nonnegative().optional(),envKeys:z.array(z.string()).optional(),always:z.array(z.string()).optional()});
const skillId=z.string().regex(/^[a-z][a-z0-9-]{0,47}$/);
const skillInput=z.object({id:skillId,name:z.string().trim().min(1).max(80).regex(/^[^\x00-\x1f\x7f]+$/),description:z.string().trim().min(1).max(300).regex(/^[^\x00-\x1f\x7f]+$/),body:z.string().min(1).max(16384).refine(v=>!!v.trim()&&new TextEncoder().encode(v).length<=16384&&!/[\x00-\x08\x0b\x0c\x0e-\x1f\x7f]/.test(v)),providers:z.array(z.string().regex(/^[a-z][a-z0-9._-]{0,47}$/)).max(16).optional()}).strict();
const skillRow=z.object({id:skillId,name:z.string(),description:z.string(),enabled:z.boolean(),builtin:z.boolean().optional(),providers:z.array(z.string()).optional()});
const skillBundle=z.object({main:z.string().refine(isSkillMainPath),files:z.number().int().positive(),bytes:z.number().int().nonnegative().max(512*1024*1024)});
const worktreeCapability=z.object({worktree:z.boolean(),reason:z.enum(['none','no-git','root-outside','read-only','alias-unsupported','runtime-unavailable','unavailable'])}).strict().refine(v=>v.worktree===(v.reason==='none'));
const catalogProject=z.object({id,name:z.string().min(1).max(512),cwd:z.string().max(2048),active:z.boolean(),git:z.boolean(),worktree:z.boolean(),reason:z.enum(['none','no-git','root-outside','read-only','alias-unsupported','runtime-unavailable','unavailable'])}).strict().refine(v=>v.worktree===(v.reason==='none')&&(!v.worktree||(v.active&&v.git)));
const worktreeJob=z.object({id,state:z.enum(["queued","running","complete","failed"]),checkout:z.string().optional(),project:z.string().optional(),branch:z.string().optional(),error:z.string().optional()});
const importJob=z.object({id,state:z.enum(['queued','running','complete','failed']),error:z.string().optional()});
const extensionSkill=z.union([skillRow.extend({bundle:skillBundle}),skillRow.extend({bundle:z.never().optional(),body:z.string().max(16384).optional()})]);
export type DelegationRequest=z.infer<typeof pending>;
export type McpConfig=z.infer<typeof mcpConfig>;
export type ExtensionServer=z.infer<typeof extensionServer>;
export type ExtensionSkill=z.infer<typeof extensionSkill>;
export type SkillImportJob=z.infer<typeof importJob>;
const maxActive=z.number().int().min(1).max(16);
const output=z.union([z.object({maxActive,activeTasks:z.number().int().min(0).max(128),ceiling:z.literal(16)}),z.object({toolchains:z.array(toolchainRow).max(16),active:id.nullable()}),z.object({pending:z.array(pending)}),z.object({accepted:z.literal(true)}),z.object({guidance:z.string()}),z.object({policyKey,enabled:z.boolean()}),z.object({models:z.array(model),ownerGuidance:z.string(),note:z.string()}),z.object({servers:z.array(extensionServer),skills:z.array(extensionSkill),importJob:importJob.nullable().optional(),forwards:z.array(forward).optional()}),z.object({importJob}),z.object({worktreeJob}),z.object({worktreeCapability}).strict(),z.object({projectCatalog:z.array(catalogProject).max(2048)}).strict(),z.object({error:z.enum(['expired','stale','unavailable'])})]);
export const delegationUi=defineRpc({name:'lyra.delegation-ui',input:z.discriminatedUnion('op',[
 z.object({op:z.literal('pair-shell'),key:z.string().regex(/^[a-f0-9]{24}$/)}).strict(),
 z.object({op:z.literal('poll-shell'),key:shellKey}).strict(),
 z.object({op:z.literal('answer-shell'),key:shellKey,vm,parent:agent,hostId:agent,id,choice:z.enum(['allow','deny','toolchain-once','toolchain-save','guest-build']),toolchainToken:id.optional(),toolchainActiveId:id.optional()}).strict(),
 z.object({op:z.literal('pick-shell-toolchain'),key:shellKey,vm,parent:agent,hostId:agent,id}).strict(),
 z.object({op:z.literal('cancel-shell-toolchain'),key:shellKey,vm,parent:agent,hostId:agent,id,toolchainToken:id}).strict(),
 z.object({op:z.literal('toolchain-catalog'),key:shellKey}).strict(),
 z.object({op:z.literal('toolchain-select'),key:shellKey,id:id.nullable()}).strict(),
 z.object({op:z.literal('toolchain-remove'),key:shellKey,id}).strict(),
 z.object({op:z.literal('poll')}).strict(),
 z.object({op:z.literal('answer'),vm,parent:agent,id,choice:z.enum(['allow','deny','always'])}).strict(),
 z.object({op:z.literal('models'),vm,parent:agent,cwd:z.string().max(2048)}).strict(),
 z.object({op:z.literal('set-model-enabled'),policyKey,enabled:z.boolean()}).strict(),
 z.object({op:z.literal('dispatch-scheduler')}).strict(),z.object({op:z.literal('set-dispatch-scheduler'),maxActive}).strict(),
 z.object({op:z.literal('guidance')}).strict(),z.object({op:z.literal('save-guidance'),guidance:z.string().max(2000)}).strict(),
 z.object({op:z.literal('extensions')}).strict(),
 z.object({op:z.literal('close-forward'),vm,id}).strict(),
 z.object({op:z.literal('project-catalog')}).strict(),
 z.object({op:z.literal('worktree-capability'),cwd:z.string().max(2048)}).strict(),
 z.object({op:z.literal('create-worktree'),vm,cwd:z.string().max(2048),token:id}).strict(),
 z.object({op:z.literal('worktree-status'),token:id}).strict(),
 z.object({op:z.literal('save-mcp'),config:mcpConfig}).strict(),
 z.object({op:z.literal('set-mcp-enabled'),id:extensionId,enabled:z.boolean()}).strict(),
 z.object({op:z.literal('revoke-mcp'),id:extensionId,tool:z.string().min(1).max(256).optional()}).strict(),
 z.object({op:z.literal('set-skill-enabled'),id:skillId,enabled:z.boolean()}).strict(),
 z.object({op:z.literal('save-skill'),skill:skillInput}).strict(),
 z.object({op:z.literal('remove-skill'),id:skillId}).strict(),
 z.object({op:z.literal('import-skill'),path:z.string().refine(isSkillImportPath),main:z.string().refine(isSkillMainPath).optional()}).strict(),
 z.object({op:z.literal('import-skill-status'),id}).strict(),
]),output:z.union([output,z.object({session:shellKey}).strict()])});
