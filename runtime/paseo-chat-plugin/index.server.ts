import type { PluginServerContext } from "@getpaseo/plugin/server";
import {registerChatActions} from "./server/chat-actions";
import { registerDeleteChat } from "./server/delete-chat";
import {registerDelegationUi} from "./server/delegation-ui";
import {registerVmUsage} from "./server/vm-usage";
export default function contribute(server:PluginServerContext) {
  if(process.platform!=="darwin")return ()=>{};
  const stopDelete=registerDeleteChat(server);
  registerChatActions(server);
  registerVmUsage(server);
  registerDelegationUi(server);
  return stopDelete;
}
