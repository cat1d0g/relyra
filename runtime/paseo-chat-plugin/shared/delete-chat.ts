import { defineRpc } from "@getpaseo/plugin";
import { z } from "zod";
const uuid=z.string().regex(/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i);
const hostId=z.string().regex(/^srv_[A-Za-z0-9_-]{1,80}$/);
const vm=z.string().regex(/^lyra-qemu-[a-z0-9][a-z0-9-]{0,28}$/);
const action=z.enum(["archive","delete"]);
const host=z.object({hostId,vm,online:z.boolean()});
export const prepareDeleteChat=defineRpc({
  name:"chat.delete.prepare",
  input:z.object({hostId,agentId:uuid,vm,hosts:z.array(host).min(1).max(64),action}),
  output:z.object({token:z.string(),hostId,agentId:uuid,title:z.string(),cwd:z.string(),vm:z.string(),status:z.string(),archived:z.boolean(),descendants:z.array(z.object({hostId,agentId:uuid,vm,title:z.string(),archived:z.boolean()}))})
});
export const confirmDeleteChat=defineRpc({
  name:"chat.delete.confirm",
  input:z.object({token:uuid}),
  output:z.object({queued:z.literal(true),id:uuid})
});
export const chatOperationsRpc=defineRpc({
  name:"chat.operations.list",input:z.object({}).strict(),
  output:z.object({jobs:z.array(z.object({id:uuid,action,title:z.string(),targets:z.array(z.object({hostId,agentId:uuid,title:z.string()})),state:z.enum(["queued","running","complete","failed"]),affected:z.number().int().nonnegative().optional(),error:z.string().optional()}))})
});
