# Round 18 – Host Shell approvals inside local Paseo

User corrected the destination at 07:31 MSK: confirmations belong in Paseo, not Runtime.
New trusted Mac-only paseo-approvals-plugin with supported SDK registrations:
global sidebar item opens a modal, plus local-host composer pill. Pairing is entered
only for the local Mac host; the existing guest remote composer stays read-only.
No owner or browser credential, generic command API or untrusted chat identity
is introduced.

Runtime owner's existing authenticated VM view issues a random single-use pairing
code (2 minutes, 128 bits), bound to project, VM generation and VM source. It can
revoke or rotate it. Mac-only /api/paseo-approval loopback endpoint accepts only
exact origin-less JSON, explicit session header, bounded shapes and bodies.
Pairing stores token hashes in native process memory and the local client stores
a separate 30-minute session token in memory per host. The server connects only
to 127.0.0.1 and the fixed configured port (defaults to the native launcher 8766).
No generic OwnerPermit is handed out: private fixed native Host Shell preview
uses the already validated project and all privacy filters. Narrow typed actions
list, prepare, grant, run, cancel, decline and reuse. Pending exact ticket belongs
to the paired session. Revocation/rotation clears that exact pending review.
The command rules and saved Toolchain catalog remain independently revocable.

Paseo UI displays executable/catalog, separate one-time/saved Toolchain decision,
then native plan and separate once/always execution options. Status only default;
explicit checkbox for a bounded output excerpt sent solely to exact VM result slot.
Secondary Paseo RPC returns confirmation status, not stdout. A stored exact VM
rule may cause automatic reuse while a paired Paseo UI is observing: native list
proposes exact raw candidate; native rechecks executable identity, paths, roots,
generation, saved delivery and rule before execution; changed args or no rule
blocked; no automatic retry after uncertain results. No headless runner claimed.

One VM at a time; user selects a trusted local Mac daemon. Actual installed
graphical Paseo remote-composer UX not verified; local composer contribution
compiled and simulated. No direct privileged approval from guest composer.
No stop button in this first Paseo integration; natively bounded execution.
No production installation, real account, provider, or working VM changed.
