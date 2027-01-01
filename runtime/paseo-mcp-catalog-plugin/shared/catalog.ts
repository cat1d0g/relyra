import {defineRpc} from '@getpaseo/plugin';
import {z} from 'zod';
import {inputAllowed,resultAllowed,endpointStatusAllowed,serverId,toolName,revision} from './protocol.mjs';
const rev=z.number().refine(revision),server=z.string().refine(serverId),name=z.string().refine(toolName);
const input=z.discriminatedUnion('op',[
 z.object({op:z.literal('catalog')}).strict(),
 z.object({op:z.literal('endpoint-status'),server,expected_revision:rev}).strict(),
 z.object({op:z.literal('pick-register'),expected_revision:rev}).strict(),
 z.object({op:z.literal('set-enabled'),server,enabled:z.boolean(),expected_revision:rev}).strict(),
 z.object({op:z.literal('remove'),server,expected_revision:rev}).strict(),
 z.object({op:z.literal('revoke-tool'),server,tool:name,expected_revision:rev}).strict()
]).refine(inputAllowed);
const tool=z.object({name,description:z.string(),inputSchema:z.record(z.string(),z.unknown()),declaration_sha256:z.string(),permission:z.enum(['unverified','revoked'])}).strict();
const row=z.object({id:server,name:z.string(),description:z.string(),source:z.literal('owner-manifest'),manifest_sha256:z.string(),enabled_intent:z.boolean(),invocation_supported:z.literal(false),tools:z.array(tool)}).strict();
const catalog=z.object({revision:rev,invocation_supported:z.literal(false),servers:z.array(row)}).strict().refine(v=>resultAllowed({op:'catalog'},v));
const endpointStatus=z.object({revision:rev,server,endpoint_status:z.enum(['not-configured','unavailable','pinned']),invocation_supported:z.literal(false)}).strict().refine(endpointStatusAllowed);
const output=z.union([catalog,endpointStatus,z.object({error:z.enum(['unavailable','denied','stale','cancelled','timeout'])}).strict()]);
export type Catalog=z.infer<typeof catalog>;
export type EndpointStatus=z.infer<typeof endpointStatus>;
export type CatalogInput=z.infer<typeof input>;
export type CatalogResult=z.infer<typeof output>;
export const catalogRpc=defineRpc({name:'lyra-rust.mcp-catalog-owner',input,output});
