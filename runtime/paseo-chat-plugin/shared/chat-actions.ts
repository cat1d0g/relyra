import { defineRpc } from "@getpaseo/plugin";
import { z } from "zod";

const uuid=z.string().regex(/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i);
const hostId=z.string().regex(/^srv_[A-Za-z0-9_-]{1,80}$/);
const route=z.object({hostId,agentId:uuid,vm:z.string().regex(/^lyra-qemu-[a-z0-9][a-z0-9-]{0,28}$/),cwd:z.string().min(1).max(2048),workspaceId:z.string().min(1).max(128)});
const title=z.string().trim().min(1).max(120).regex(/^[^\x00-\x1f\x7f]+$/u);
export const renameChatRpc=defineRpc({
  name:"chat.rename",
  input:route.extend({title}).strict(),
  output:z.object({title})
});
export const unlinkChatRpc=defineRpc({
  name:"chat.unlink",
  input:route.extend({parentHostId:hostId,parentAgentId:uuid}).strict(),
  output:z.object({unlinked:z.literal(true)})
});
