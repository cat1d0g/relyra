import { ownerForBrowser } from "./transport.js";
import { mountOwner } from "./root.jsx";
import "../relyra-design-system.css";
import "./runtime.css";

export { client, ownerFromLink, ownerForBrowser } from "./transport.js";
export {
  verifiedLocalSsh,
  checkProposal,
  checkDiagnostics,
  hostShellProposal,
  parseHostShellProposal,
  hostShellInboxView,
  vmShellProposalView,
  vmProposalProjects,
  vmProposalContext,
  validOwnerText,
  ownerOutputExcerpt,
  checkedSetup,
  checkedHostPaseo,
} from "./contracts.js";

if (typeof document !== "undefined") {
  const token = document.querySelector('meta[name="lyra-token"]').content;
  let storage, persistent, owner;
  try { storage = sessionStorage; } catch {}
  try { persistent = localStorage; } catch {}
  try { owner = await ownerForBrowser(token, location, history, storage, persistent); }
  catch { owner = null; }
  mountOwner(document.querySelector("#root"), token, owner);
}
