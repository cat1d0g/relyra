import {defineRpc} from '@getpaseo/plugin';
import {z} from 'zod';
import {skillId,definition,inputAllowed} from './protocol.mjs';
const id=z.string().refine(skillId),jobId=z.string().regex(/^[a-f0-9]{32}$/);
const skill=z.object({id,name:z.string(),description:z.string(),body:z.string(),providers:z.array(z.string()).optional()}).strict().refine(definition);
const input=z.discriminatedUnion('op',[
 z.object({op:z.literal('skills-catalog')}).strict(),
 z.object({op:z.literal('save-skill'),skill}).strict(),
 z.object({op:z.literal('set-skill-enabled'),id,enabled:z.boolean()}).strict(),
 z.object({op:z.literal('remove-skill'),id}).strict(),
 z.object({op:z.literal('import-skill-status'),id:jobId}).strict(),
 z.object({op:z.literal('pick-import-skill'),kind:z.enum(['directory','zip'])}).strict()
]).refine(inputAllowed);
const base=z.object({id:z.string(),name:z.string(),description:z.string(),enabled:z.boolean(),builtin:z.boolean(),providers:z.array(z.string())});
const bundle=z.object({main:z.string(),files:z.number(),bytes:z.number()}).strict();
const row=z.union([base.extend({body:z.string()}).strict(),base.extend({bundle}).strict(),base.extend({builtin:z.literal(true)}).strict()]);
const job=z.object({id:jobId,state:z.enum(['running','complete','failed']),error:z.string().optional()}).strict();
export type Skill=z.infer<typeof row>;
export type ImportJob=z.infer<typeof job>;
export type SkillInput=z.infer<typeof input>;
const output=z.union([
 z.object({revision:z.number().int().nonnegative(),skills:z.array(row),importJob:job.optional()}).strict(),
 z.object({accepted:z.literal(true)}).strict(),
 z.object({importJob:job}).strict(),
 z.object({error:z.enum(['unavailable','denied','stale','cancelled','timeout'])}).strict()
]);
export type SkillResult=z.infer<typeof output>;
export const skillsRpc=defineRpc({name:'lyra-rust.skills-owner',input,output});
