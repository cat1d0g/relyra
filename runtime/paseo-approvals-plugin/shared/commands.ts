import {defineRpc} from "@getpaseo/plugin";
import {z} from "zod";
const hex32=z.string().regex(/^[a-f0-9]{32}$/),hex64=z.string().regex(/^[a-f0-9]{64}$/);
const scope=z.object({vm:z.string().max(128),generation:z.number().int().positive(),project:z.string().regex(/^[a-f0-9]{16}$/)}).strict();
const step=z.object({program:z.string().max(144),args:z.array(z.string().max(2048)).max(64),inputs:z.array(z.string().max(500)).max(12)}).strict();
const spec=z.union([step,z.object({steps:z.array(step).min(2).max(6)}).strict()]);
const entry=z.object({request_id:hex32,status:z.literal("draft-not-executed"),spec}).strict();
const commandReview=z.object({status:z.literal("awaiting_owner"),ticket:hex32,review:z.record(z.string(),z.unknown()),rememberable:z.boolean(),
 rule:z.union([z.null(),z.object({id:hex32,delivery:z.enum(["status","text"])}).strict()])}).strict();
const accessReview=z.object({status:z.literal("access_needed"),ticket:hex32,program:z.string().max(4096),directory:z.string().max(4096),
 rights:z.object({read:z.literal(true),write:z.literal(false),execute:z.literal(true)}).strict(),directory_tree:z.literal(true),vm:scope.shape.vm,generation:scope.shape.generation,request_id:hex32}).strict();
export type Review=z.infer<typeof commandReview>|z.infer<typeof accessReview>;
export type Entry=z.infer<typeof entry>;
export type Scope=z.infer<typeof scope>;
export const commands=defineRpc({
 name:"commands",
 input:z.discriminatedUnion("op",[
 z.object({op:z.literal("pair"),key:hex32}).strict(),
 z.object({op:z.literal("list"),key:hex64}).strict(),
 z.object({op:z.literal("reuse"),key:hex64,request_id:hex32}).strict(),
 z.object({op:z.literal("prepare"),key:hex64,request_id:hex32}).strict(),
 z.object({op:z.literal("grant"),key:hex64,ticket:hex32,saved:z.boolean()}).strict(),
 z.object({op:z.literal("run"),key:hex64,ticket:hex32,approval:z.enum(["once","always"]),delivery:z.enum(["status","text"])}).strict(),
 z.object({op:z.literal("cancel"),key:hex64,ticket:hex32}).strict(),
 z.object({op:z.literal("decline"),key:hex64,request_id:hex32}).strict()
 ]),
 output:z.union([
 z.object({session:hex64,scope,seconds:z.literal(1800)}).strict(),
 z.object({scope,requests:z.array(entry).max(4),auto_request:hex32.nullable(),active:z.union([z.null(),z.object({request_id:hex32,kind:z.enum(["access","command"])}).strict()])}).strict(),
 commandReview,accessReview,
 z.object({status:z.enum(["complete","failed","cancelled","timeout","output_limit"]),vm_delivery:z.string().max(64).nullable()}).strict(),
 z.object({status:z.enum(["cancelled","declined","needs_review"])}).strict(),
 z.object({error:z.enum(["expired","stale","unavailable"]),message:z.string().max(512).optional()}).strict()
 ])
});
