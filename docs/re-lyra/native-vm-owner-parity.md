# Production VM-only owner parity plan

Current boundary: production uses the Python HTTP/controller with the
native owner state worker, ABI18/protocol15 at the inspected checkpoint.
The direct native owner/prebuilt bundle is verified only for explicitly
guarded disposable modes. The separate desktop authority migration can
change the state-pipe version without changing this production-owner
parity assessment. No production-root admission or restart is proposed
until the resource and permission contracts below are complete.

The target is **one native state writer, QMP registry and VM resource
owner**, not a second VM server behind the old controller. The owner
management app handles virtualization, mounts, network and VM settings.
Paseo remains the agent-facing UI, authorization/approval surface and
SDK integration. Host resource effects still require the existing
authenticated owner decision; they do not become authorized simply by
moving the UI. Preserve the existing supported local plugin endpoint
contract in a scoped native Paseo adapter. Do not copy the old Python
state/permission authority into another long-lived process.

## Required owner management API parity

The existing browser uses exact loopback Host, Origin and separate
browser/owner token protection. Native static assets, request bounds,
owner auth and exclusive state already exist in staged mode. Preserve
them, including response shapes and errors.

| UI route / operation | Existing native work | Remaining production gate |
| --- | --- | --- |
| GET / and fixed UI assets; POST /api/project | Native HTTP, trusted prebuilt bundle and supervisor, exact fixture isolation | Actual persistent root/supervisor admission only after full parity |
| catalog, qemu-catalog | Native stored record/project index and disk geometry; staged actual boot-ready, verified mount/session state, numeric owned-child CPU/RSS and sticky resource errors | Actual ordinary resource/content policy, live region/SSH/proxy readiness; no synthetic flags in production |
| add, remove, share-project | Native Index stores exact canonical paths/inodes, protected overlap, CAS, worktree/VM references | Ordinary user-approved project admission with existing content/mount policy; no second writer |
| choose | Current trusted desktop system picker in Python | Owner-only picker adapter or explicit manual path UI; no guest route/arbitrary command |
| preview-share | Native HostShare ignore/private-rule scan exists through prior binding | Direct read-only wrapper producing exact count and first 200 names, including POSIX byte-name/surrogateescape representation; no content transformation |
| qemu-create, qemu-remove, qemu-resize-disk | Native stopped VmPool, exact disk/seed writers, pinned private files/geometry | Same busy/lease gates when actual Paseo tasks/resource effects exist |
| qemu-configure-hardware, qemu-configure-shares | Native stopped settings/share CAS; native lifecycle marker/bootstrap plan | Real owner activation with pending-device effect orchestration and exact approved project catalog |
| qemu-configure-network | Native stored offline/SOCKS5 settings, stopped mutation; existing native gateway helper | Actual running SOCKS5 profile replacement/revocation sequence and fail-closed routing; no real traffic test until authorized |
| qemu-action start/stop/restart | Native QMP, console, disk/seed and guarded offline actual raw/path/skills/resources/fixed-shell and new native-bundle local SSH bootstrap modes | Actual ordinary full content policy, live dynamic worktrees, combined real gateway/SSH/bridge/region effects and actual owner busy gate; restart parity. Do not disable required resources to get a boot |
| qemu-console-open/output | Native session, stale terminal and bounded cursor | Actual root/session lifetime and existing UI contract |
| qemu-console-input | Native console send primitive; staged route intentionally denies | Exact authenticated owner terminal id/text limit and live lifetime; never guest/agent arbitrary host shell |
| qemu-ssh-info | Native stopped pinned config plus actual fixed local-only uname readiness, exact current generation/pin and real SSH-only bootstrap in explicit native bundle fixture | Combined ordinary resource modes, full live policy and authorized fixed network migration; no inferred SSH success |
| qemu-sync-network | Existing fixed migration routine uses pinned SSH | Exact trusted guest migration and timeout/error parity, not a generic shell or modified network policy |
| qemu-proxy-gate | Native gateway ownership/generation gate already in current worker; staged disabled Go resource | Actual direct native owner enables/revokes only the configured reviewed gateway; local synthetic traffic proof first |

The UI uses these operations concretely: Projects opens the folder
picker and shared toggle; ShareFilters calls preview-share; QemuPanel
stops VM before ordinary settings changes and starts it again (except
live SOCKS5 updates), creates/resizes/removes and toggles proxy; Terminal
Panel polls cursor and sends owner terminal input. Catalog sessions and
verified mount state are not cosmetic: readiness gates connection/setup
and agent scope. The staged catalog now reports actual boot evidence,
verified base shares, project session state, owned QEMU usage and file
errors in the admitted offline fixture modes. Actual running region,
SSH/proxy and ordinary content-policy parity remain required.

## Separate Paseo-facing authority/compatibility gates

Existing PaseoPanel and HarnessPanel call desktop approvals pairing,
dispatcher-status/resume, paseo-desktop-status/open, paseo-status,
paseo-install/start/stop/connect/dispatch-install/repair-codex,
harness-status/install/access and qemu-ssh-info. HostShell and
HostRequests call host-command, host-bridge-poll/answer. These must remain
available under the existing authenticated policy until corresponding
Paseo UI/adapter parity is verified, then leave the VM settings UI as
requested. In particular:

- /api/paseo-command is the established local plugin endpoint. Keep
  Host/Origin separation, distinct Shell/Lyra sessions and exact
  per-operation approval/one-shot deadlines, no second state writer,
  no duplicate auth session, no broad grant. The direct staged owner
  currently exposes only the narrow mock/fixed synthetic shell resources; native
  desktop auth/catalog/dispatch state work does not by itself provide
  real end-to-end agent commands. The separately trusted fixed Mac bundle
  mode exercised the existing Basic sandbox broker for one compiled
  harmless synthetic witness, one-shot approval and durable abnormal
  owner recovery fence. No general shell/output-policy or detached
  command-group containment claim; ordinary host shell remains gated.
- Typed existing native worker catalog, task journal and worktree/
  skill/MCP registry transitions remain authoritative. Supported Paseo
  SDK effects need their exact approved project/VM/session receipt,
  mount verification, route recheck, bounded status and no replay after
  ambiguous delivery. Keep actual SDK effects external to VM lifecycle
  decisions but not as another long-lived Python resource/permission
  authority.
- Actual ordinary HostText file-content projection/inverse remains the
  existing production controller policy. The direct native path-only
  fixture is intentionally not an equivalent substitute. Do not widen,
  redesign or silently remove the existing policy; further work requires
  exact compatible reviewed scope and aggregate cache/handle bounds.
- External unrestricted MCP execution cannot be called fully contained
  on Darwin under the existing group/session sandbox. The verified native
  stdio/guardian prerequisites do not license such a cutover; see
  mcp-native-containment.md. No real external tools or models in this
  migration slice.

## Next safe native boundary: exact mount authorization + management view

The existing Python Runtime.restore_worktrees/worktree_share at VM start
and dynamic mount_worktree decide which registered checkout can inherit
a base project's approved mode and filters. The current native stopped
VmStore validates base shares but direct live fixtures do not restore
ordinary worktrees. A coherent native plan can remove this remaining
authorization glue without implementing a new file-content policy.

New isolated `owner/mount_plan/` provides:

- Capture the one StateRoot/Index and existing worktree registry's exact
  snapshots, check every approved regular share via existing protected
  roots/realpath/inode policy and current project membership. Use only
  registry-assigned worktree identities under the fixed private
  worktrees folder, not generic private paths. Validate all assigned
  checkout identities before skipping a revoked logical base mount just
  as previous for_vm does; inherit mode and filters from the exact
  authorized logical project, never a guest/path request.
- Preserve base order, eligible registry order, then internal read-only
  skill row. Reject duplicate keys, existing casefold name collisions,
  reserved skill key/name and combined 128 limit including dynamic
  checkouts/skills. Expose only key/name/writable guest catalog rows and
  base+skill required versus worktree optional evidence keys.
- Retain exact registry/VM metadata receipts and revalidate same owner,
  raw project/worktree state and pinned identities before any effect.
  LaunchMountPlan additionally verifies the same full RegisteredVm
  before/after mount planning; it is not itself a stopped or lease
  acquisition authorization. Caller still holds the live pool's
  exclusive stopped/lease gate. Dynamic planner proposes one previously
  registered worktree only after healthy file resource and its exact
  already-verified logical base, checks all current attachments remain
  approved, and leaves other saved but unattached checkouts unchanged.
  No dynamic FUSE mutation or SSH findmnt effect has been enabled.

New isolated `owner/management_view/` provides VM runtime observability:

- Existing native ConsoleSession.observe is the only boot marker/evidence
  engine; combine required/optional authorized mount keys, existing
  sticky file-worker failure and exact current catalog. Ready remains
  boot evidence, not proof of mount health. Externally blocked/failed
  file channels cannot certify mounts, new boot resets observation,
  skills_ready requires actual QMP running and its own reserved mount
  evidence. Actual QMP active process labels Running in the old
  management catalog, while skills use actual running, not paused.
- Assemble legacy public view and project sessions using observed
  state/mounted bits, region result from the existing typed lifecycle
  poller, actual console/bridge/gateway status and owner-only preexisting
  profile/pause summaries (not new policy). Numeric process sampling
  parses fixed ps pid/CPU/RSS only for actual direct Registry handles.
  Integration must hold the same exclusive live QMP registry ownership
  guard with unreaped children during sampling; a clone of a handle
  cannot pin a PID.

These are isolated metadata/evidence prerequisites only. They neither
admit ordinary production FUSE content nor authorize SSH/gateway/bridge
start. The following integration can attach them to a guarded staged
owner and verify real offline fixture catalog readiness plus vetted
worktree restore, but must continue rejecting unsupported content
policies. Remaining safe work: direct read-only preview-share, exact
resource prep/event sequencing for ordinary VM boot and SSH/bootstrap,
native dynamic catalog receipts and bounds, then full actual scoped
Paseo adapter/permission parity. Do not launch a second owner against
the live state root to test that transition.

Isolated verification on macOS ARM64: native mount-planning tests 6/6
pass using actual synthetic private StateRoot/index/worktree directories
(no Git execution or live VM): exact lineage/order, revoked/replaced
checkout, stale registry and inode receipts, verified dynamic base
authorization, reserved/key/casefold/128 total bounds and unregistered
ordinary path denial. Management view tests 4/4 pass using actual
private Unix serial channel with fragmented markers, required/optional/
skill evidence, sticky file problem and reboot reset; owner project
session/public row mapping; strict numeric process sample of one known
synthetic Child. Explicit old Python differential oracle 1/1 matches
restore_worktrees/share order, inherited default/custom filters and
qemu_catalog sessions on synthetic project paths and metadata.
Strict locked offline Clippy passed against the temporary source copy.
All synthetic planning/serial/build roots cleaned. No shared module
registration, production changes, live QEMU actions, real tool/model
or identity/network transformation was introduced in this prerequisite.

## Integrated staged native owner (protocol15/ABI18 production unchanged)

The previously isolated mount planning and management modules are now
registered in the native executable and both source/bundle staging. A
stopped start uses the exact exclusive VmPool admission, complete saved
VM record CAS, verified mount transaction and authoritative Index and
worktree registry. The original receipt is checked again after resource
attachment but before paused QEMU resumes (without opening the live
overlay). Existing staged modes still refuse eligible worktree attachments
and all ordinary content policies unsupported by their fixed file server.
No silent omission or raw substitute is permitted.

Each actual LiveVm generation owns its original receipt and BootTracker.
Management observes its own console/file worker and exact children,
freshly checks the same saved VM directory and mount revision and current
approved catalog. A new approved checkout is not automatically attached;
an observed stale/revoked/replaced authority is sticky for this generation,
clears verified keys and reserved skill-mount readiness, and reports an
error while retaining independent real boot evidence. A subsequent
restoration of metadata cannot turn an old ACK into renewed authorization.
This is observability, not dynamic FUSE removal. No live mount mutation
route or actual checkout content adapter is activated. A same-owner
out-of-band state tamper is not a supported management workflow.

Usage sampling is now invoked only from Registry while it owns the exact
unreaped QEMU Child, checks direct handle and polls before/after a bounded
numeric fixed ps invocation. Staged catalog sessions use actual verified
bits and process state, not placeholder Stopped/mounted=false. The
reserved skills fixture reports its own mounted evidence separately from
the configured ordinary project list. Current fixture region/network
summaries retain the prior saved/disabled semantics, not an actual
bootstrap or proxy-readiness claim. No production default/ABI/pipe changes.

### Staged native local-only SSH boundary (completed fixture)

The explicit native prebuilt bundle `offline-live-ssh-fixture` has the
existing restricted localhost hostfwd and exact StateRoot public config
signature/inode-pinned local SSH identity, one actual QMP Registry child
and one serial socket/console. It uses only fixed OpenSSH `uname -s`,
existing native SSH-only bootstrap renderer and ACK/pin/forward/marker/
hardware effect sequence, with bounded output/time/exact child cleanup.
No projects, gateway, bridge, region effects, arbitrary guest command,
real account or provider traffic are admitted in this mode. Native live
reconciliation retains the original geometry and verifies the exact
immutable VM record, authorized marker/host-pin changes and SSH pending
completion; updates the one cached VmPool/LiveVm mount record, including
any precisely accounted partial effects. Uncertainty fences and does not
retry. Unknown Child wait/kill retains handle and poisons owner; abnormal
SSH-mode shutdown leaves supervisor snapshot/recovery marker. New actual
ARM64 test created a VM without SSH then enabled via ordinary stopped
API, bootstrapped and verified actual Linux, checked changed/restored pin
denial and exact cleanup. Separate isolated real wrong-host-pin case
observed the OpenSSH rejection before actual typed bootstrap and readiness.

### Next concrete VM-only parity boundary

Direct native owner still cannot admit the normal running VM:
ordinary HostText policy/dynamic worktree attachment, combined real
resource admission, region bootstrap, live network gate/update and
Paseo-facing effects remain required. Independent next VM-only work can
bind the existing native gateway gate/replacement to the same actual
resource generation and exact saved profile; test only a fixed synthetic
local peer and no outside traffic. Preserve existing fail-closed gate
revocation, replacement and metadata ordering; do not activate any real
network/provider or change identity behavior merely to obtain a boot.
Direct read-only preview-share (exact path counts, first 200 names,
POSIX byte-name behavior) is independently useful. Actual ordinary
HostText and live dynamic worktree FUSE policy are not replaceable with
raw or path-only fixture. Existing Paseo-specific permissions and agent
operations remain their own authority; no second long-lived owner,
Python writer or auth endpoint.


## Dynamic raw worktree fixture milestone

Explicit trusted bundle-only disposable mode now binds an actual live
Registry generation and base BootTracker ACK to one fixed synthetic
checkout operation. Native Git expected compiled HEAD, exact registered
worktree identity/VM membership, original logical base mode/filter and
saved mount revision; same native raw FileServer/HostShare/Namespace/
HandleTable/global commit. Real offline two-VM test preserved old base
handles and distinct checkout/readonly rules with cross-VM shared base
visibility. The current staged marked catalog alone supports selective
optional retirement: stable tombstone wire key, dirty discard, exact
old-key EACCES, direct-I/O regular optional files, exact retained Linux
mount ID detach/FD close and map removal. Actual two guests returned
bounded denials without losing either valid base, with no dirty commit;
other VM remained healthy until its own independent retirement. Missing
whole registry, replaced checkout inode or changed global base/revision
still closes the channel and suppresses stale ACK (may block guest I/O).
A separate actual guest relay service restart while a checkout was still
attached did not remount within its test budget; full transport restart
parity, exact ordinary HostText/content policy and aggregate resource
bounds remain production gates. No global rollback or reclaim of already
admitted/delivered data is claimed. No dynamic raw fixture activation for
production paths or change to the ordinary additive protocol.

## Local synthetic live gateway milestone

Explicit trusted prebuilt bundle-only `offline-live-network-fixture` now
exercises the native active gate and saved-profile CAS in the same actual
owner/Registry generation, with exact terminal and native receipt. Fixed
retained local mock primary/secondary/reject profiles only; fixed TEST-NET
TCP consumed locally, never external upstream. Actual ARM64 passed held
TCP revocation on profile replacement and disable, no-bypass counters,
stale receipt rejection and sticky actual saved-state drift, exact
process/port/transport cleanup. Current production remains unchanged.
Only focused gates/native/bundle tested after this integration; full
previous-mode/default run deferred while production in user use. Existing
real approved network and SSH migration combined with ordinary full
content/projection remain separate production parity blockers.

Follow-up: all previously deferred actual bundle modes passed (17/18,
1 gateway-free-only skip), default artifact 512/470/42 and native
core70/host131 plus intentional ignores. Production unchanged throughout;
postflight after distinct authorized shell fixture confirmed sole original
QEMU and gateway.

## Bounded read-only native management milestone

Explicit trusted native bundle-only `offline-live-management-fixture` adds
owner-auth preview and fixed stock guest diagnostics without a new owner or
production entrypoint. Shared native Rules traversal now supports optional
budget; legacy unbounded behavior preserved. Exact Index/one preview lease,
fixed entry/path/rule/time/response limits and Python surrogateescape
first-200 ASCII JSON. Actual local pinned SSH tools/extras and fixed Paseo
absence-only; installed CLI/provider/agent/usage operations not enabled.
Integrated actual HTTP ARM64 1/1, full previous bundle 18/19 (one intended
opt-in guard), full default 513/470/43, native core77/host141 plus intentional
ignores and exact 3978-path Python oracle. Exact reviewed staged source
published; no production cutover. Production needs composition of existing
authorized resources under one actual Registry generation and ordinary
content/SDK policy parity. Relay service restart-with-live-child parity
remains separate from these successful ordinary fixture checks.

## Combined pinned SSH and local synthetic gateway

Staged trusted-bundle-only `offline-live-combined-fixture`: actual
single native owner, one QEMU Registry generation and one reviewed Go
child. Existing fixed pinned local SSH bootstrap/readiness works while
outbound gate is disabled and remains available across allowed fixed
local synthetic profile replacement/disable. Exact raw+typed SSH and
network acknowledgments rebase both resource receipts and one VmPool
record before any gate enable; stale/partial/unknown effects are sticky,
not reloaded as authority. Only local retained peers and fixed synthetic
witness; no real proxy configuration, external traffic, project mounts,
provider, model, tools or desktop permissions. Actual ARM64 focused tests
passed twice (62.076 s, rebased wrong-pin + actual 62.796 s), exact cleanup
and source snapshot. No production cutover. Next prerequisite is exact
composition of ordinary authorized file resources and mounted-catalog
receipts with this existing pinned local SSH and gateway resource; raw/
path-only fixtures do not substitute for full ordinary content policy.

## Combined raw file mount, pinned SSH and local gateway

Staged explicit trusted-bundle `offline-live-combined-raw-fixture`
adds one approved private synthetic RW base share to the previous
composite. The existing native raw FUSE server and fixed filter grants
share the actual QMP generation/transport with pinned SSH and local
synthetic gateway. Scope pins exact Index, mount revision and raw share
bytes; gate grant requires current actual mount ACK and fixed local
pinned SSH readiness with gate off. Observed mount ACK/authority loss
revokes active gate once and sticks; no continuous monitoring claim.
One fixed raw witness serializes with the network witness. Actual ARM64
composite passed twice, standalone raw branch regression passed once,
with exact cleanup and 113/43 normal native snapshot. No production
cutover, user project, arbitrary alias, identity-transform content,
skills/worktree/agent or external proxy. Separate legitimate path-only,
multi-mount and read-only resource composition remain future work; no
substitution for real full ordinary content policy.

### Combined synthetic project-path mount with pinned SSH and local gateway (staged, V17 rebase)

- Explicit trusted-bundle-only `offline-live-combined-path-fixture` adds the existing narrowly authorized project-root-to-guest mount mapping to the previously verified raw/SSH/local-gateway composition. It reuses the same single private project `RawFixtureReceipt`, one read-write FileServer, exact current mount ACK and sticky gate revocation. No actual user project, identity/device/network transformation, HostText mode, external proxy or provider is admitted. Fixed synthetic path witness checks inverse/ambiguity/literal/unmapped behavior, actual binary and near-boundary bytes without inserting a host root into a guest command.
- First private actual path test failed after correct local file witness because its LF-only marker parser rejected serial CR framing (57.951s); exact cleanup passed. The corrected parser requires both witnessed CR/LF boundaries, exact mode-specific record, no partial first record, prefix/suffix/cross-mode, history loss or substring. Targeted actual pass 63.313s (`CR CR`).
- After V17 deployed, exact 121 host / 43 core source rebase preserves V17 and transitional controller (only five selected fixture files). Strict offline host/core Clippy/release and host3/core2 focused tests passed. Actual exact reviewed native trusted ARM64 bundles: combined path 1/1 63.202s and prior combined raw 1/1 64.193s, both `CR CR`. Each actual verifies current native mount/SSH/gateway scope and held local synthetic witness/revocation, sticky refusal on observed drift, exact reap of private QEMU/broker/peers/transport/snapshot. Sole production QEMU/gateway identity unchanged after each; zero extra private fixture roots or transports. No production deployment or ABI/protocol bump in this stage. Production remains V17/ABI18; ordinary full HostText/provider/permission behavior not claimed in this fixture.

### Bounded ordinary owner project preview (ABI19 staged; V17 state worker unchanged)

- Ordinary `preview-share` previously used native `HostShare` to materialize/export every allowed file to Python, then sorted/count/truncated. ABI19 uses the same native shared Rules traversal with bounded raw entry/path/rule budgets, a first-200 codepoint collector and 8 MiB exact ASCII JSON. Native one-shot read-only preview lease is held through encoding, Python's existing owner+project approval/authoritative index-byte+approved root recheck, and final native root fingerprint/deadline. Busy/oversize/stale results fail closed; no content opens beyond existing ignore rules, no new projection/identity policy, no guest/session/provider authority. Existing 100,000-entry/64 MiB budgets and 90s advisory deadline are not a guarantee against blocking OS calls. Existing unbounded live-share path and explicit Windows behavior are retained;
  the ordinary POSIX preview route exclusively uses bounded scan. State-pipe stays protocol17. Existing staged direct native owner remains separate.
- Common source already held the reviewed bounded scanner, so publication adds only four C ABI preview exports/lease, ABI/version check, thin native adapter and exact ordinary Python route (plus tests). Exact common source stage 121 host/43 core, strict offline host/core Clippy/release and 41 focused tests green, independent rebase review accepted. Eight selected files; unrelated source hashes match.
- Separate *production-scoped* ABI19 candidate uses the exact verified live V17 code-only release (1,632 mode+hash entries), carries only the same shared read-only scanner refactor + module into that older core, and leaves original V17 host executable and state-pipe untouched. Exact eight allowed production changes incl new core .dylib; independent scoped source reviewed. Both old ABI18 and new ABI19 frozen ordinary snapshots verify exact packaging and protocol17 handshake, code-only rollback preserved. Actual normal launcher empty disposable controller 1/1 1.652s: 228 synthetic approved files counted, first200 exact old oracle, auth/removed key denied, exact loaded ABI19 dylib confirmed, ordinary lock/snapshot cleanup. Core70 passed/3 opt-in ignored, explicit Python/codec oracle 3,738 synthetic paths exact, host108 passed/7 ignored, Python scoped default 530 total/484 pass/46 opt-in skips (56.450s), strict Clippy and offline release. Sole pre-existing production QEMU/gateway identity unchanged after every proof; no additional transports or private roots. No real user project/VM/model/traffic invoked. Production remains ABI18/V17 until separately approved supervised rollout (possibly batched with V18); no claim of completed native owner cutover.


### Ordinary fixed SSH reads + pure MCP schema validation (V19 live)

Existing controller routes now use one bounded native local read lease for
fixed uname/tools/extras on the exact owned running QMP generation and pinned
localhost SSH metadata. The native worker retains cleanup and one-shot
receipts; ordinary provider/CLI execution and Python adapters are unchanged.
Pure MCP argument validation is native without changes to the transport or
approval authority. Actual unified scoped release and full tests are recorded
in runtime-migration.md. Common publication has 136 host/43 core exact source
inputs and preserves the separate native bundle, archive, raw and project-path
fixture modes. Production is V19/ABI19, not the full native owner.


### ABI20 live ordinary POSIX skill directory import

Selected directory ingestion now uses a native bounded FD-to-FD stage copy,
exact old names/collision/secret refusal and lazy asset behavior; registry
commit/owner authorization unchanged. ZIP/frontmatter/Windows remain explicit
existing Python paths. Ordinary actual no-QEMU owner and full scoped artifact
regression green; V19/ABI20 production verified. See runtime-migration.md for
exact evidence, common 136/44 source stage and registration compatibility
oracle. Native owner default remains staged; avoid replacing staged stricter
VM registration or ordinary projected content policy without exact parity.


### Two independent raw project mounts + pinned SSH + local gateway (staged)

Explicit trusted bundle-only offline-live-combined-multi-raw-fixture:
two fixed owner-private synthetic roots (project-rw/RW and project-ro/RO),
distinct keys/inodes and exact complete saved ordered mount receipt, current
Index/MountPlan, one immutable native FileServer with per-share filters and
permissions. Existing SSH and Go/local synthetic gateway resource scopes
are retained; no arbitrary proxy endpoint or guest command, host bridge,
dynamic worktree, skills, profile transformation or ordinary projected
content. Stopped create/share admission rejects missing, duplicate,
wrong-mode or unapproved roots. Both exact current mount ACKs, healthy
console/worker and pinned SSH receipt are required for an enable grant;
observed loss sticky-disables this generation. Fixed synthetic serial
witness checks independent reads, RW write/create, RO refusal, different
lyraignore visibility and unchanged private files before network witness.
Native exact current ACK and immutable file-worker gate reused; no new
production policy or listener.

Focused native composition receipt8/8, current ACK2/2 (missing second,
duplicate, stale health), terminal marker1/1 and core actual two-mount
RW/RO/filter1/1; strict host/core Clippy and offline release. Native
prebuilt bundle pin 1b008a11b99818d282377d1d57964779d8d61188d8441d52ce0aaaa859a56c62.
Actual stock disposable ARM64 native owner bundle 1/1 62.807s (wrapper
62.896s): two verified FUSE mounts and distinct project catalog modes,
late pinned SSH bootstrap, exact host binary bytes, local primary/secondary
held socket revoke and profile replacement, replacement of only the RO
root revoked both verified ACKs and disabled the gateway; restoring
the root did not grant the old generation. One native supervisor/owner,
one child QEMU plus cached Go, exact teardown of child, transport and
local peers. Sole original production QEMU9268/9154 and gateway9267/9266
unchanged; no extra fixture roots/transport diff. No user project or
external traffic. Independent static review green.

Common publication exact8 paths, manifest
3c200500383f2e188fa2e447db68ee7b719c519d7e462b13415550e6ddce4ece,
489 original source entries verified, all unselected unchanged,
136 host/44 core ordinary source stage exact. Staged single-raw and
project-path, worktree/skills/archive/status and transitional modes
retained. No ABI/protocol bump, no production deployment or extra VM
restart. Production remains V19/ABI20 at this stage.

### Native owner combined two raw projects + dynamic read-only fixture skill (staged, 2026-12-26)

Explicit trusted bundle mode `offline-live-combined-multi-raw-skills-fixture`: existing independent RW/RO raw roots, fixed generated synthetic skill, same one native file worker, pinned SSH and local fixture gateway under a single disposable owner. Requires actual ACK for both raw projects and reserved skill mount; gate initially disabled. Existing sole native skill-registry writer now optionally emits exact registry raw-byte + FileVersion acknowledgement for this fixture, with generated package identity/stamp checked under its exclusive writer lock immediately before publication and after commit; ordinary writer None path unchanged. Only owner-acknowledged enable/disable rebase the combined gateway receipt, removal only stopped; out-of-band exact-looking registry replacement observed sticky-disables grant. Legacy SkillView remains current-registry-authoritative for independently checked per-op FUSE revocation of fixed synthetic content; the combined exact receipt gates owner transition/network authority, not a new FUSE content policy. No real skills/projects/provider traffic/identity transformations. Unsupported projected/dynamic checkout combinations remain rejected.

Actual trusted native ARM64 bundle (pin `7eef0baed930060fdc530ef8b688070e77e40e427250cf4728d21527487211b4`) 1/1 65.261s: both raw modes/filter/bytes, reserved skill ACK and readonly binary asset, old skill FD+directory revoke after authorized disable with network grant healthy, live removal denied, local A/B hold/revoke, exact registry replacement disables gate and restore cannot regrant. Prior 60.891s failure was negative prerequisite HTTP 400 vs 409; corrected status-only. Prior 85.210s failure was strict marker test starting after READY's trailing delimiter; corrected test to retain actual pre-send cursor, exact matcher unchanged, synthetic framing 1/1. All three attempts exact cleanup, sole original production QEMU21418/21302 and gateway21417/21416, all six transport paths restored, no fixture residue. No production deployment. Final V20/ABI21 common rebase only 14 exact files, 538 original/target hashes verified, source snapshot 136 host/46 core exact, review accepted. Focused native 30 passed +1 explicit old oracle ignored (skill8, rollback1, pair8, raw ACK2, marker1, mount6, management4), strict Clippy/offline release, Python synthetic framing1/1, trusted bad pin1/1. Exact common result source manifest d680df8e8ceb5d6a6de5d6a7b83647c32bc25cb318d192d6e87db2268bc2bcda. Production remains V20/ABI21. Next staged prerequisite: one direct dynamic raw checkout + fixed required read-only skill worker; no SSH/gateway during dynamic mount changes until actual generation-bound lease/admission is designed.

### Native owner dynamic raw checkout + fixed read-only skill (staged, 2026-12-26)

Explicit trusted bundle mode `offline-live-dynamic-worktree-skills-fixture`: one native FUSE worker owns immutable required project and reserved read-only skill wire slots, optional exact checkout addition/retirement through existing owner-authorized Git and registry CAS. The marked relay manifest retains required base + skill prefix; appended checkout wire keys and tombstones cannot be reused or remapped, 128 lifetime cap includes reserved key. Raw registry identities exclude only the separate reserved SkillMount; SkillView remains current-registry-authoritative per operation, independent of raw checkout retirement. Checked owner skill mutation receipt only, removal stopped, no ordinary projected/mapped mounts, SSH, gateway, real repo/skill or traffic. Existing raw-only and skills-only staged paths retained. Fixed synthetic command uses pre-command exact witness cursor before attach/revoke, within unchanged 2048-character cap.

Exact trusted native ARM64 bundle without gateway `6f32e9910132535d6cb1063153842a7fdcf89170385c7be901719117fd551bbc`: actual disposable 1/1 50.780s (wrapper 50.927). Required base+skill ACKs, exact actual local synthetic Git checkout mounted and dirty FD retained; acknowledged skill disable revoked its old FD while base+checkout survived, acknowledged re-enable allowed fresh skill FD; exact checkout retirement revoked old FD and discarded dirty data while base stayed writable and fresh skill FD returned exact bytes. Live remove denied, stopped checked remove succeeded. Exact cleanup sole production QEMU21418/21302 and gateway21417/21416, all six original transports unchanged, zero fixture residue. Focused native core dynamic8 + skill2, host dynamic4 + retirement3 + fixed bound1, relay9, all passed. Host/core strict Clippy and Linux ARM64 relay strict Clippy, locked offline release. Non-Linux relay normal-bin Clippy has inherited unused Linux-only code; correct target clean. Final independent static/common exact review accepted all538/13, source-stage136 host/46 core exact, result manifest 0786f6e1e71da46e1d57737b357862fc1753d68b9dda644287e652b7262ee59f. No production rollout; live V20/ABI21 unchanged. Ordinary FileServer projects still require existing HostText semantics; no raw substitution. Next actual migration candidate is reserved ordinary read-only skill packet/descriptor processing only, existing Python registry parser/owner lock and project projection remain.

### Ordinary reserved skill hot path (live ABI22, state20)

Unlike the guarded synthetic staged modes above, the ordinary POSIX reserved read-only skill route is now active: exact single reserved key, caller-owned native SkillMount, no generic null namespace, same current-registry owner validator/shared lock and per-op descriptor/byte handling. HostText project routes remain unchanged. Actual ordinary isolated stock ARM64 mixed project + skill 1/1 53.260s, old skill FD/directory revoked after owner disable, independent approved project unaffected. Production verified state20/ABI22 after one scoped restart with all live state unchanged; source stage 136 host/47 core exact and staged multi/raw/dynamic owner code retained. Full native production owner cutover remains blocked on exact ordinary project policy and resource/SDK interpreter/transport authority, not on synthetic raw fixture readiness.

### Ordinary reserved native skill receipt reader (live ABI23/20)

The ordinary POSIX reserved skill route is fully native through committed registry read, validation, current per-op descriptor/byte handling and revocation. No Python callback or uncommitted grant; original private state/skills/bundle pins, shared flock, exact file stamps, bounded strict JSON and same writer authority. One shared native schema, existing Python owner/UI/Windows parser and ordinary project behavior retained. Final scoped actual mixed skill/project offline ARM64 1/1 54.188s, full applicable regressions and strict independent review, production deployed once and verified. Separate native console-close regression fixed without changing writer/protocol/authority. Common source stage136 host/50 core. The full direct native owner remains staged with explicit private synthetic capabilities; the live ordinary controller and its actual project/SDK/process boundaries are not silently replaced.

## Staged typed ordinary workspace owner (2026-12-26)

The existing stopped native owner entrypoint now uses reusable `owner/workspace.rs` typed project/VM commands, rather than translating management into fixture-only branches or state RPC. It uses one StateRoot, V20 Session and owner permit; same exact approved project rows with raw/physical recheck after mount preparation, no blind reload/retry or extra writer. Project catalog/add/remove, VM catalog/create/hardware/network metadata/shares/resize/remove and stopped SSH info are supported. Nondefault projected profiles, host commands and live resources still fail closed. No HostText substitute or identity transformation. Explicit limitation: no cross-file atomic CAS against hostile same-UID mutation between final checks and mount commit; exclusive cooperative owner serializes normal writers.

Actual isolated native-vs-Python ordinary launcher differential 1/1 22.257s; trusted direct native bundle vs Python oracle plus legacy stopped regression 2/2 17.738s (native side no Python process/compiler). Synthetic projects, exact metadata, authorization/stale rejection/no replay, VM disk resize and cleanup; no guest boot or traffic. Full common Python531/613 (82 optional skipped), core91/94; first parallel host run had one unchanged synthetic checkout flock WouldBlock, exact isolated retry passed and full serialized host259/278 (19 ignored) passed15.12s. Strict Clippy/offline native build; source-stage137 host/50 core exact. Independent exact review and common publication all544 originals/545 results, selected9 only, manifest726bc0564d0b944142a39cf41dcbfe59bfdfd77497516557ebf021a919a36187. Original production ABI23/V20, QEMU/gateway and six transports unchanged, zero disposable roots. No production rollout, commit or push. Next: ordinary bounded approved project preview and exact catalog/state shape in same native owner, not additional permanent fixture branches.

## Staged unified RuntimeOwner with ordinary bounded preview (2026-12-26)

One RuntimeOwner now owns the existing LivePool, StateRoot, exact V20 cached Session and Index, reviewed relay and one preview lease; constructor requires the same Arc StateRoot as the pool and inherited exact supervisor. Catalog uses a common ordinary state snapshot separate from synthetic fixture observations, with final owner and Session rechecks, no fake capability availability. Existing native stopped HTTP entry adds ordinary approved read-only project preview for the exact cached key/filters, retaining supervisor/session/root/physical receipt through bounded scan, ASCII JSON and final deadline. No caller path/content, new writer, projection or grant; explicit fixture parent remains required. Drift during unlocked scan denies result and next owner request clears stale cached Session if still drifted. Existing fixture modes and default production remain unchanged.

Actual ordinary native-vs-Python stopped launcher3/3 38.968s and trusted direct native bundle3/3 22.283s (pin20de95e510c48f228c4f0379b1bb7971645cbd45ca407292c5c3ceab7c869caa), same separate synthetic roots, exact ordinary catalog/row fields and stable values (actual allocation/ports excluded, unsupported capability false), bounded first200 names, raw ASCII JSON, changed physical folder/stale index/auth/revocation denial and cleanup. No guest boot or traffic. Host259/278 serial (19 ignored)14.83s, strict Clippy/offline native build, unchanged core ABI23, host SHA045cc1860a5bdaebd2a46dc3b9d93d8638b524e58b45e34422ed70ed38843ce5. Initial Python suite had wrong test artifact ELF vs Mac-native shim; corrected first run one unchanged synthetic port-forward 0.1s scheduling sensitivity, exact prior+candidate paired10/10 passed; final exact corrected full Python531/614 pass (83 optional)90.874s, no test changes/skips to conceal failure. Original production ABI23/V20, QEMU42127/42015 and gateway42126/42125, six original transport paths and zero fixtures unchanged; unrelated Multipass existed earlier and stopped independently during final run, no action by migration. Independent exact review and common publication all545 originals/546 results, selected9 only, manifest02159b3ca37a8f38253da1bdbb7d3bb899dbeb46c600a4143339ed54cdc548c6, source138 host/50 core exact. No production deployment. Next explicit supported native typed VM lifecycle and ordinary offline restart without extra caller terminal, retaining exact internal generation and old fixture compatibility; no silent raw substitution for existing HostText.

## Ordinary ABI30/V36 stopped VM storage boundary

The existing supervised owner now provides `vm-manage`/`vm-manage-poll` for ordinary offline/default-profile create, ordinary unchanged-profile hardware, exact approved share reconfiguration, stopped remove, and canonical disk grow. It reuses the same StateRoot, DiskJobs, QMP reservation/generation gate, project writer admission and mount CAS. The controller performs its existing authorized live/host/harness busy checks, captures its exact registered directory identity, and updates the actual registration only after the native correlated receipt. No new direct weaker HTTP owner, no second registry/worker. Historical image JSON codec selection is explicit before a disk effect; no retry on failed/uncertain operations. The previously selected historical project reader retains exact bytes and existing approval logic, and native publication rechecks those bytes and physical project identity. Existing explicit custom network/profile paths remain unchanged in compatibility adapter.

Combined ordinary real offline ARM64 lifecycle passed with native create/resize/hardware/shares/start/worktree/restart/stop/remove, valid UTF16 no-boot transaction passed; see runtime-verification. Native HostBridge transport closes only after the retained callback grace, preserving an uncertain resource generation fence on timeout. Remaining Python authority: authenticated ordinary controller lock/busy/live resource/cache coordination, explicit historical codec, unported service callbacks and platform integration. Move this coupled boundary rather than exposing stopped mutation directly around the still-authoritative controller.

## ABI31/V37 ordinary registration and exact generation receipt

The existing native QMP registry owns stopped default registration using shared VmStore typed Hardware and Share validation, exact pinned directory and VM file identities, current image pin, ordinary legacy permission mode, mount receipt, native SSH metadata, and the previous raw network digest without decoding network semantics. Its private receipt supplies the Python effect adapter's actual resource values; the adapter does not invoke its old registration/hardware parser for native default (verified by blocked-parser test). Explicit historical JSON/profile codec remains read-time compatibility and is confirmed only against the exact captured input, not a fallback after a failed mutation. Native stable preflight and current pending checks bind a new exact boot seal to the existing generation before resource setup, revalidate before spawn/activate, and compare the native registered hardware/SSH/mount plan. Existing host/harness busy and Runtime.lock remain authoritative; no alternative direct HTTP owner, no duplicate state writer. Confirmed remove forgets only exact owner/inode registration, same-name replacement gets fresh token.

Combined real ordinary offline ARM64 worktree lifecycle passed (91.846s); final narrow hash-only private network metadata pin and deleted-registration ledger hygiene independently verified by exact stopped remove/recreate and native stale owner/inode tests. Project reference/overlap publication uses the existing native writer, HostBridge intake natively owns route validation/framing with existing authorized Python callbacks. Remaining ordinary controller lock/busy/live/resource authority and explicit compatibility require a coherent next migration before direct authenticated routing can replace the existing controller. See runtime-verification for exact final and real-guest build witnesses.

## ABI32/V38 ordinary lifecycle owner and direct console

The existing supervised Rust QMP Registry now owns typed ordinary lifecycle admission, a single per-owner/VM action and exact generation, QMP prepare/spawn/ready/activate, graceful stop/restart/reap, close and explicit unpublished-start cleanup. Each effect callback is a correlated step receipt, not authorization for new raw QMP mutations. Native registration must be ready and current before start, stale existing generation can be safely stopped only by exact identity, native catalog samples only owned child PIDs. Normal graceful timeout does not force shutdown. Unknown callback/retirement retains the generation fence; adapter releases its transport only on the exact native retired-generation acknowledgement. Ordinary Python still holds the existing external authorization, host/harness busy gate and effect refs; FileServer, bridge and bootstrap callbacks are unchanged and not duplicated by another registry.

The normal Hyper owner console uses the same synchronized native registry after exact active-generation publication, denies a concurrent lifecycle action and stale terminal, and preserves owner scope and serialized console jobs. Desktop card snapshot/claim/deadline ownership is native core with prior approval endpoint and policy. Old standalone VM/QMP/controller console compatibility is isolated to source/Windows-only modules, not shipped in the POSIX stock snapshot. Final exact ordinary offline worktree fixture with stop/reopen/start generation/remount passed 88.600s, 100 distinct focused Python and 18 Rust tests. Real same-owner restart and actual direct console input were not part of this final combined guest fixture (targeted native/synthetic console regressions passed). See runtime-verification for exact artifacts and limitation. No production rollout or policy change.
