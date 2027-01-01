import { ownerFromLink } from "./transport.js";
import { mountOwner } from "./root.jsx";
import "../relyra-design-system.css";
import "./runtime.css";

export { client, ownerFromLink } from "./transport.js";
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
  let storage, owner;
  try {
    storage = sessionStorage;
  } catch {}
  try {
    owner = ownerFromLink(token, location, history, storage);
  } catch {
    owner = null;
  }
  mountOwner(document.querySelector("#root"), token, owner);
}
