# Rust Runtime migration checkpoint

## Current running version

The latest documented installation is [ABI27 / V27 on macOS ARM64](runtime-v27-integration.md#развёртывание-27-декабря-2026-года-macos-arm64). The catalog and state protocol V28 changes below are source changes only.

## Historical ABI23 checkpoint

Last verified live deployment was core ABI23 with owner state-pipe protocol 20 on macOS ARM64 (2026-12-26). See [deployment and console-close verification](#live-abi23--state-protocol20--console-close-correction-2026-12-26). The later unified RuntimeOwner and the [Python cleanup](#python-cleanup-in-the-working-tree) are working-tree changes. The normal launcher still runs a Python controller.

Earlier protocol 6 milestone: Native guest FUSE relay, host FUSE framing/namespace/state, raw I/O and metadata, guarded file reads and atomic commits, shared worktree commit lock, QEMU process/QMP and device plan. Five mounts (including dynamic worktrees), Paseo and dispatch were connected. Real competing handles committed correctly (stale second flush rejected with EBUSY), rename while open and subsequent flush preserved the exact bytes/mode without leaked temporary stages. The guest relay is Rust-only for ARM64 and x86_64; Linux x86_64 executable fixture tests passed, but a real x86_64 FUSE mount is not verified.

The last verified deployment before the QEMU cutover used protocol 4 on macOS ARM64. The normal entry point was `runtime/launch.py` / `runtime/server.py`, with one loopback owner listener and one dedicated inherited-pipe Rust state worker. The SSH identity/bootstrap cutover preserved 19 existing metadata file hashes and five intentionally absent paths. The verified VM had five mounts, 20 idle Paseo chats and enabled guest policy. The protocol 5 deployment is now also verified through the normal owner launcher, as described below. The core C ABI remains 11. Never start the standalone HTTP fixture with real owner state.


## New standalone owner-state slice (isolated)

- `runtime/native/host` has its own locked Cargo workspace so the existing core-only build does not gain dependencies. `lyra-runtime` links the core Rust library directly (no Python/FFI). `probe` and `smoke` use native device/QMP APIs; `smoke` starts only a disposable paused QEMU without storage or network.
- `state.rs` owns checked POSIX private directories and files through pinned directory handles, bounded reads, exclusive owner-state lock, atomic private writes and temp cleanup. `projects.rs` owns persisted project index, identity checks and native project operations. `strict_json.rs` rejects duplicate JSON keys, including nested objects.
- `rpc.rs` exposes a bounded framed protocol through inherited stdin/stdout only. State paths are allowlisted; projects use typed operations. Workers refuse a second native owner, reject changed root identity and release the lock on exit/crash. No fallback writes. At the standalone checkpoint the Python server had not adopted this worker; the POSIX working-copy cutover below supersedes that state.
- `http.rs` is an explicit isolated owner/project endpoint fixture: loopback only, generated browser and owner tokens, origin/host checks, body/time/connection bounds, strict JSON, CSP. All unported VM/desktop API operations are rejected rather than simulated. It is not a production listener and should not be used for real state. Native POSIX ownership checks are implemented; Windows private ACL parity remains outstanding.
- `runtime/native/__init__.py` packages the explicit host source files and separate Cargo lock in source snapshots; optional reviewed prebuilt `lyra-runtime` travels alongside the core library. A POSIX distribution must now also provide the new executable or its checked offline build inputs. No development build cache is copied. The current production core loader remains unchanged.
- `runtime/native/core/src/{vm,qmp,lib}.rs` adds direct Rust APIs for standalone probe/smoke; the existing C exports and ABI are unchanged.
- `runtime/test_native_host.py` tests the real native executable with synthetic owner state, including denied paths, file permissions, symlink/hardlink handling, root replacement, bounded RPC, exclusive ownership, crash/reopen, authenticated HTTP, limits, malformed JSON, protected paths, exact project index bytes, VM reference guards, and direct QMP smoke.

## Reproduction (from the checkout `runtime/` directory)

Use the already available pinned toolchain and local Cargo cache. Do not fetch missing dependencies automatically.

```sh
cargo build --manifest-path native/Cargo.toml --release --locked --offline --target-dir native/target
cargo build --manifest-path native/host/Cargo.toml --release --locked --offline --target-dir native/target
cargo test --manifest-path native/Cargo.toml --locked --offline --target-dir native/target
cargo test --manifest-path native/host/Cargo.toml --locked --offline --target-dir native/target
cargo clippy --manifest-path native/host/Cargo.toml --locked --offline --all-targets --target-dir native/target -- -D warnings
LYRA_RUNTIME_TEST_BIN="$PWD/native/target/release/lyra-runtime" \
LYRA_HOST_SHARE_TEST_LIB="$PWD/native/target/release/liblyra_runtime_core.dylib" \
python3 -B -m unittest discover -v
```

Mac checkpoint: 15/15 core Rust tests, 3/3 standalone Rust tests, standalone Clippy clean, 303 Python tests (293 passed, 10 skipped, including four executable integration tests). Private launcher source snapshot/production ABI11 fixture included in regression. On a non-Mac host the native library extension differs. These results do not imply Windows native owner ACL or real x86_64 mount support.

## POSIX owner-state cutover in the working copy

The supported owner entry point is still `launch.py` / `server.py`. The initial POSIX cutover introduced **one supervised Rust state worker** over inherited pipes (protocol 1; upgraded by later stages); the standalone HTTP fixture is not started. A checked handshake must succeed before opening the owner root. Multiple Runtime objects in the same process share that worker. The worker locks the owner root for its lifetime, pins its identity, and serializes storage operations. Bounds and deadlines apply to IPC. On a lost response, timeout after sending, bad frame, or child death the channel fails closed: no replacement writer, retry or Python fallback. Restart the owner runtime after checking the actual persisted state. Close a running older Python server *before* starting this version on the same data directory; it cannot honor the new lock.

Scope: `projects.json`, `mcp-registry.json`, `worktrees.json`, `disabled-models.json`, `model-guidance.json`, `desktop-lyra-capability.json`, and `vms/<vm>/harnesses.json` use the Rust store. Python still creates the private directory layout. This is not a switch for the whole VM registry, dispatcher journal, skill bundles, or other persistence. The desktop capability is revoked only when the expected bytes still match. Windows continues through the explicit ACL-checked backend, not a POSIX recovery path.

The trusted controller retains the compatible JSON decoder/encoder and project schema checks. This is necessary for existing UTF-16/32 JSON, arbitrary-precision integers, escaped surrogates, unknown keys, and numeric spellings that the strict standalone parser cannot round-trip identically. Nothing is migrated on read. Project commits compare the previously read raw bytes, with a separate “missing” bit, then replace the file atomically. If cached project state has become stale it is rejected rather than silently overwriting another version; reload and submit a new action. Other same-user processes that ignore the lock are not supported as simultaneous writers.

Only a reviewed staged host executable or a locked offline build of the included sources may be used. No network downloads or automatic use of the development target directory. This release's Rust C ABI remains 11; 1 is the separate state-pipe protocol version.

### Cutover verification (isolated macOS ARM64, no live deployment)
- Full Python discovery, including the executable fixtures and real launcher (`LYRA_RUNTIME_LAUNCH_TEST=1`): 322 tests, 312 passed, 10 optional tests skipped. Final focused worker/packaging suite: 6/6. Rust: core 15/15, host 4/4; host Clippy all-targets clean with warnings denied.
- `test_native_state_parity`: 13 differential tests against a frozen Python oracle, including invalid data, byte equality, UTF-16/32, opaque metadata, project identities, tilde expansion, permission errors, stale valid updates and explicit unsafe-file rejection. `test_owner_state_launcher`: launch through the normal private snapshot twice on ephemeral loopback ports; authenticated add/share, catalog after restart, remove, no VM/GUI, exact owner index bytes and lock lifetime. `test_state_worker`: bad version, transport corruption, confirmed errors vs lost replies, crash without replay, multiple handles, and owner-checked prebuilt staging.
- Old and new processes must not run together. Verify the currently running VM/tasks are idle first. Preserve a reviewed previous executable/source snapshot outside all project mounts for rollback. Stop the old launcher and verify its original listener/children are gone. Use the same normal launcher and owner directory, not the standalone HTTP fixture. Confirm one listener, one state worker and catalog readability. Do not copy VM disks, expose owner tokens, delete the lockfile or restore stale JSON automatically.
- Not verified by these fixtures: already-running real agents, live VM replacement, Windows native ACL parity, power-loss durability, or a real x86_64 FUSE mount. The POSIX worker syncs the private temporary file before rename; a killed worker can leave an uncommitted private staging file. RPC root/source/home metadata must be valid Unicode; no substitution for non-UTF-8 owner-root paths. Arbitrary same-user processes that ignore the lock cannot be made safe as concurrent writers by this protocol.

## VM registry/settings cutover (deployed)

- The state worker now checks the private VM directories and enumerates exact registered VM names from the pinned root, including malformed entries for explicit error reporting, not silently dropping them. The protocol is bumped to 2; handshake rejects a stale executable before the root is opened. Bounded VM metadata access uses the same worker, never a new service or Python fallback.
- `vms/<vm>/{hardware,network,host-bridge,image}.json` are now written by Rust through the normal POSIX Runtime paths: creation, hardware/profile/region/SSH config, bootstrap pending state, catalog-driven region completion, network configuration and image metadata on successful resize. The current schema, JSON byte formatting, defaults and start guards remain in the Python controller. The persisted values do not change on read. Legacy owner-readable non-secret image/bridge metadata remains readable; new files are private 0600. The worker rejects unsafe directory and file identities instead of following symlinks or hardlinks; a different same-user writer remains unsupported.
- Windows/lab direct disk access remains explicit, not a fallback. VM directory and disk creation/removal, QEMU process lifecycle, SSH keys/markers and bootstrap remain Python-controlled. The share list, seed ISO, seed share file and mount-revision stay in their existing single multi-file staged publication/rollback protocol until that whole transaction can be migrated. This stage does not weaken network/host access or alter permissions, vCPU limits, mounts or ABI11.

### VM settings verification (isolated macOS ARM64)
- Full Python discovery, including the executable fixtures and extended launcher: 335 tests, 325 passed, 10 optional skipped. After preserving host locale/newline text decoding, focused VM registry, hardware and SOCKS tests: 17 total, 16 passed, 1 optional guest skipped. Native host 5/5, Clippy clean, locked offline release build (core ABI11 unchanged).
- Native registry differential suite: 5/5, including historical optional hardware fields, missing hardware defaults, offline interpretation of old proxy modes, unsafe directory/file refusal, exact settings byte equality, and an actual disposable sparse QCOW2 creation and grow from 3 to 4 GiB without guest boot. Hardware adapter: 7/7 including region pending completion through the native writer and failed write preserving pending.
- Extended normal launcher starts twice with a registered STOPPED synthetic VM, reads legacy values, applies authorized hardware and SOCKS settings, preserves exact bytes/private permissions across restart, never exposes proxy password in the owner catalog, and leaves disk, mount revision, seed and shares bytes unchanged.
- Common VM names and metadata allowlist live in `native/host/src/vm_registry.rs`, shared by state I/O, project reference validation, and RPC. No build dependencies were added. Before real rollout verify private regular owner VM directories and single-link metadata file modes, stop the old launcher, then use the normal launcher with protocol 2. A legacy VM with no hardware file should read defaults without creating a file solely from reading its catalog. Native owner state failure is not grounds to blindly recreate/repair metadata.

## Atomic mount approval transaction (deployed, protocol 3)

- The same native owner worker now reads saved shares, verifies the existing mount revision and publishes `shares.json`, `seed.iso`, `seed-data/lyra-shares.json` and `mount-revision.json` together. The Python controller still validates approved project policy and produces the NoCloud seed ISO in a new private staging directory. Rust operates on pinned VM and stage directory handles, bounded checked files and fixed names; it does not accept arbitrary target paths or copy disk content through its pipes. A single shared native authority verifies the publication and emits the final revision token.
- Existing revision bytes are verified against the complete hash manifest before changing current state. The candidate must match the controller's expected revision token; the revision is replaced last. Ordinary failures roll back moved entries, preserving recovery material on failures. First publication creates a blocking in-progress revision before making the set visible, so interruption cannot masquerade as an old revision-less VM. New staged files are synced before publication; root and destination directories are synced around the publication. A real power-loss guarantee across all filesystems is not claimed.
- The controller retains the last verified revision from registration and compares it and the exact saved shares before starting/restarting a VM. A legitimate fully published newer revision with an old cached approval is rejected. Removed projects cannot be deleted based on a partial/broken approved-share revision. Historically revision-less VMs remain readable but may not be reconfigured until explicitly migrated. Invalid/unsafe links are not interpreted as missing approvals. If an update reply is lost, the worker remains fail-closed and the private stage is retained rather than replaying the transaction or deleting recovery backups.
- Staging accepts only the existing generated flat seed inputs (meta-data, user-data, network-config, lyra-shares.json), with safe owner modes and bounded reads. It neither follows arbitrary links nor imports outside files. The non-share seed inputs are byte-identical on disk after update. The separate Windows/lab backend retains its existing transaction behavior; there is no fallback writer for POSIX production.

### Mount transaction verification (isolated macOS ARM64)
- Full Python discovery, including the actual native executable and both ordinary launcher scenarios: 346 tests, 336 passed, 10 optional skipped. Focused native mount parity: 10/10; normal launcher/hdiutil mount and owner/VM lifecycle scenarios: 2/2 (70 seconds). Rust host: 6/6 and Clippy all-targets clean, locked offline release. No guest boot or real owner-state writes were needed for these fixtures.
- Differential fixtures verify byte equality, modes, unchanged other seed and disk data, temporary QCOW2 creation, legacy missing revision behavior, unsafe staged/saved symlink/hardlink refusal, stale token rejection, preservation of recovery stage, failure to authorize cached old mounts after a complete newer publication, and restart rejection of mixed interrupted state. Native fault injection after each actual rename publication step checks rollback for both first creation and reconfiguration. Reopen tests check both the interrupted first-create marker and interrupted mixed update. A live worker was not force-killed mid-transaction: the persisted interrupted states are synthetic, and the general worker suite independently verifies lost-response no-replay behavior.
- Before deployment verify the real files and modes without exposing seed or credential contents; ensure the current hash manifest matches the payload trio. Bounds: 1 MiB JSON, 64 MiB seed ISO; flat seed inputs, legacy safe owner modes (guest share, meta-data and network-config can be 0644; user-data, host share, ISO and revision private). Stop the existing service and use the same normal launcher with protocol 3; verify exact metadata bytes, one worker, one listener, normal mounts/catalog/guest policy. Do not repair a mismatch by regenerating a hash manifest, discard recovery stages from uncertain transactions, or restore a stale whole owner directory automatically.

## SSH identity and bootstrap state (deployed, protocol 4)

The same POSIX worker becomes the only production owner of the persisted per-VM SSH identity and bootstrap markers. OpenSSH key generation uses the installed fixed `/usr/bin/ssh-keygen` executable, bounded child lifetimes, localhost-only port selection and a new private staged directory. The generated owner client private key never crosses the RPC channel. Only the guest host key is returned for the existing new-VM seed construction; enabling SSH after creation does not require returning this private guest material and removes it before publication. Owner client key and pin/config semantics remain separate from any user SSH identity. Loading verifies the local endpoint port, guest public key, known-host record and exact existing SSH config and private file identities. A fixed pin update publishes the related host public key and known-host record together with rollback on ordinary failure; changed/inconsistent authentication metadata fails closed. Guest-host secret cleanup and the `mount-service`, `ssh-forwarding-version`, and `ssh-bootstrap` markers use fixed native operations rather than arbitrary path writes.

The Python controller retains existing console commands, guest bootstrap order, verification against the local endpoint, pending hardware logic, actual SSH invocation and guest seed construction. No new network permission, remote access capability, credential source or auth-policy change is part of this slice. Windows/lab direct disk access remains explicit, not a POSIX recovery path. QEMU process/serial/transport implementation already uses native Rust core APIs via C ABI11; transferring ownership of running QEMU processes into a separate worker requires a crash-safe supervision design and independently bounded long waits. Do not leave an orphaned QEMU process or run two controllers against one overlay.

### SSH/bootstrap verification (isolated macOS ARM64)
- Full Python discovery, including all three ordinary launcher scenarios: 353 tests, 343 passed, 10 optional skipped. Final focused registry/SSH/hardware suite after the early guest-key cleanup and additional bootstrap fixture: 19/19. Native host 7/7 plus Clippy clean and locked offline release.
- Real installed keygen on disposable state proves exact legacy file layout, 0700/0600, localhost-only endpoint, reserved port exclusion, config/pin integrity, client private key never in native seed responses (including JSON-escaped payload), and no private guest key returned or published for late enable. New-VM seed fixture uses temporary keys and removes the guest's private host key immediately after seed generation, before publishing a complete mount set. Unsafe symlink/hardlink/mode/port/pin refusal and fixed marker allowlist are tested. Native pin fault injection after the first actual file publication restores previous pair; a persisted mixed pair fails closed.
- Actual bootstrap on the native store with mocked guest console and mocked SSH verify proves that failed verification retains hardware pending and the SSH bootstrap marker; successful verification clears them, and forwarding version is written only on an explicit readiness marker. No actual guest script or SSH connection ran in these fixtures. Actual normal launcher SSH scenario generates a disposable late-enabled identity, restarts and reads catalog/SSH info without connecting, then intentionally corrupts the pair and verifies registration refusal without regeneration.
- Deployment preflight uses only modes, type/identity, metadata digests and a boolean legacy local-SSH config check, not credential content or network probing. Existing owner-private client/guest public key metadata must remain byte-identical; guest-host private file normally absent. Do not repair or regenerate a failed identity check automatically. Preserve the existing fixed localhost forwarding and strict host-key policy; protocol4 startup rejects stale state executables before opening owner data.

## QEMU lifecycle: supervised POSIX worker (deployed, protocol 5)

The normal POSIX launcher starts the controller in an isolated session. A private supervisor lock spans the controller, Rust worker and launcher cleanup; the normal POSIX server entry now requires that launcher. Rust must verify the inherited lock for the exact state root before accepting any QEMU spawn. The worker starts QEMU directly through the Rust core, not ctypes. The transitional worker protocol is 5; this is independent of the still-required core ABI11.

A fixed plan selects the installed QEMU, approved firmware, exact VM directory, disk/seed, expected mount revision, private console and existing SSH mapping. Child operations require both the root owner and the issued process handle; neither PID nor an arbitrary command line is an RPC capability. Each QMP command is restricted to the small allowlist. Ready, command and abort return a tagged receipt if not ready immediately. The controller polls that ticket outside the shared state lock instead of replaying commands or blocking other state RPCs on guest I/O. Powerdown waits for an actual exit; a timeout preserves the child and devices rather than starting another copy over its overlay.

The launcher, controller and worker handle failure differently from a graceful guest shutdown. Unexpected worker/server loss requires cleanup of only the owned session before normal readmission; loss of the launcher is watched independently by its server. If crash cleanup cannot be verified, the private `.runtime-cleanup-required` marker blocks new launchers. It contains no process IDs. Do not remove it automatically: verify ownership, absence of the old runtime/QEMU processes, open disk handles and overlay integrity before clearing that exact marker. Emergency cleanup may stop a guest abruptly. Do not rely on it for application data consistency. A SIGKILL to all supervisors simultaneously, kernel hangs and host power failure are not covered. The standalone/lab and Windows paths remain separate; this change does not add a service, new host route or fallback. Python still plans service wiring and guest bootstrap and serves the owner API.

### Acceptance and handoff

- macOS ARM64, Python 3.14: full discovery through the native binary, enabled host-share library and opt-in normal launcher ran 368 tests in 183s: 358 passed, 10 optional skips, no failures. After final supervisor hardening, the focused suite (supervisor, owner watchdog, QMP worker and actual normal-launch QEMU fixture) passed 22/22 in 57s. These overlapping suites are not additive. The checked release binary built offline from the working tree had SHA-256 `f687069e96699ad332d0d38eb92995118a6ace3e6d014a7ceed47e48abd0413d`; an independently staged build can differ by build location.
- Actual disposable process tests include loss of a running worker, loss of a launcher, successful graceful shutdown and duplicate admission. Simulated failures include refusal to signal a live group, failed fence sync, lingering processes after accepted SIGKILL and a stale or untrusted process snapshot. The POSIX launcher needs Python support for `waitid(WNOWAIT)`; there is no unsupported-platform fallback to unsupervised process ownership.
- ARM64: 15 core and 10 host Rust tests; Clippy clean on both. Scenarios cover malformed and stale QMP replies, operation receipts, deadline/abort semantics, ordinary shutdown and ownership checks. The disposable launcher fixtures use private temporary data only.
- Through the normal `launch.py` owner endpoint, a temporary VM with blank sparse QCOW2 disks starts offline with no guest image or SSH. The process tree is launcher → Python controller → Rust worker → QEMU. Duplicate start is rejected; orderly launcher shutdown releases its processes and both locks. This verifies device/control setup, not an Ubuntu boot.
- Before a live upgrade: confirm no active chats, approvals or in-flight users, preserve the current private code snapshot for rollback and record selected metadata hashes/expected absences. Stop the old runtime completely before starting v5: v4 does not honor the new supervisor lock. Do not run two versions on one overlay or reuse old PIDs. Check one listener, the worker-owned QEMU, approved mounts, metadata, Paseo connectivity and guest policy. Never restore an older whole data directory on rollback.

### Verified production deployment (2026-12-25)

- Before stopping the previous runtime, the owner API confirmed no pending approvals or forwards, no active dispatch jobs, and all 23 guest Paseo chats idle or closed. The existing mount revision and pinned SSH policy were valid. A private copy of the previous staged executable code and a metadata fingerprint manifest were retained for rollback, without duplicating VM disks or credentials.
- The VM was stopped through the normal graceful owner API. The old QEMU process, disk handles, state worker, gateway, controller and launcher were verified gone before the normal launcher started the new runtime using offline build inputs. No parallel controller was admitted.
- Running v5: one loopback owner listener and one overlay holder. The process tree is launcher → Python controller → Rust state worker → QEMU. The registered VM is ready, both configured project mounts verified, five actual guest FUSE mounts present. The approved mount revision, 24 existing metadata hashes and five expected absent paths remained unchanged. No cleanup-required marker.
- Pinned SSH succeeded. The existing guest Paseo daemon was installed but stopped following the Ubuntu reboot; the normal `paseo-start` action restored it without downloading or reinstalling anything. The guest policy was verified, all 23 existing chat IDs matched the pre-restart fingerprint (19 idle, 4 closed), the dispatch plugin was running, and the authenticated desktop approval poll returned zero pending requests. No rollback was needed.

## Worktree inventory (deployed, protocol 6)

The inherited, root-locked POSIX worker now owns the worktree schema, typed list/insert/attach operations, immutable lineage and atomic publication. It rejects generic writes to `worktrees.json`, validates the private parent and actual no-follow checkout directory identity, and prevents duplicate VM entries or exceeding 64 VMs/512 checkouts. Separate handles may concurrently attach to the same checkout without replacing each other's VM lists. An existing row cannot be replaced by an insert. Worktree references still prevent unregistering the logical project.

Reads do not migrate the state file. Generated metadata retains the existing JSON keys, ordering, ASCII escapes and two-space indentation; valid legacy UTF-8/16/32 with or without a matching BOM is accepted. An unusable registry is rejected without repair or partial writes. A handwritten identity outside native signed/unsigned 64-bit range is not a real filesystem identity and is rejected, not truncated or silently migrated. No change to projects.json's legacy codec, VM data, Rust core ABI11 or the on-disk Git format. Reads of project membership do not depend on a VM being online. Windows and direct in-memory fixtures retain the separate existing adapter, not a POSIX recovery path.

The Python controller still checks source/project/VM authorization, creates the linked checkout through Git, applies mount policy and checks the physical checkout on use. Registration is **not** a single filesystem transaction with Git: if Git succeeded and registry publication did not, the branch and checkout remain for inspection; never delete, replay or silently adopt them. If a reply is lost after publication, check the registry on an explicit new session and reuse only a matching token/lineage. A failed transport is not restarted as part of a mutation.

Patch generation, approval digest, `git apply --check` and guarded merge have **not** moved into the subprocess. The apply transaction still uses the **same in-process Rust mutex as the FUSE writer**, including final revalidation. A second process-local mutex does not synchronize these actors. Next: move the Git lifecycle/patch codec independently; keep policy and the publication boundary together when moving apply. Real host deployments should first check no chats/jobs/approvals are active, then follow the existing graceful launcher/VM upgrade procedure; do not restore a stale registry or move live VM disks for this update.

Acceptance (macOS ARM64, Python 3.14): on the final tree, 378 Python tests in 198.735 s: 368 passed, 10 optional skips. This includes the normal private launcher, explicit offline native executable, host-share fixture and a disposable QEMU guest-device fixture. Through the normal owner API, a UTF-16 worktree reference survived a launcher restart byte-for-byte, unauthenticated unregister was refused and authorized unregister was blocked by the saved checkout. A separate Runtime + real worker Git fixture exercised acknowledged creation, concurrent VM registration, child-to-parent apply, skipped build outputs, stale/changed lineage and failure on either side of registry publication. Separate transport tests verified a lost response poisons the channel and a stale v5 handshake cannot take ownership. 12 host and 15 core Rust tests passed; both Clippy runs passed with warnings denied. The offline working-tree release executable SHA-256 was `8287b5f14fdb8403310d3a2860e9e633af5bb4b302db259d68b06c86c853128c`. These fixtures do not certify a production deployment, a real cross-VM guest mount on v6, Windows ACLs or x86_64 hardware.

Verified production deployment (2026-12-25): the previous v5 staged code and exact loaded native binaries were saved to a separate private, verified recovery snapshot; no VM disk, credential or state file was duplicated. The owner API and pinned SSH confirmed 23 idle/closed chats, no pending approvals, active dispatch jobs, import or port forwards; two registered worktrees had their expected directory identities. The VM stopped through the graceful owner API and the previous launcher exited. Both locks, the listener and disk handle were released before the normal detached offline v6 launcher started. After restart, one listener and one overlay holder were confirmed; QEMU remained owned by the Rust worker. All 24 metadata fingerprints and five expected absences, both worktree records, five actual FUSE mounts and two approved static mounts were preserved. The already installed Paseo daemon was started through its existing owner action (no install), all 23 chat IDs matched, pinned SSH and guest policy succeeded, dispatch plugin was enabled/running and the approval list was empty. No rollback or data repair was needed.

## Native Git worktree transactions (deployed, ABI12)

The host core loaded in the existing POSIX runtime process now owns all six fixed Git operations: linked checkout creation, tracked and untracked path discovery, temporary-index patch generation, apply check and approved apply. The private state worker remains protocol 6 and owns only the registry/lineage. There is no patch data channel through a separate process or additional server. The controller still owns source/target authorization, LiveShare filtering and path eligibility, patch digest/approval and lifecycle/mount coordination. On Windows the prior explicit implementation remains, not a POSIX recovery path.

The existing native FUSE commit mutex guards the whole preview and apply transaction. Rust Git apply additionally checks the exact active guard on the acquiring OS thread; a missing, stale or foreign guard cannot invoke check/apply. It does not acquire another lock. Revalidation and Git apply run without releasing the existing lock, and neither real Git index is modified. External editors remain outside this lock, as before. A Git operation with uncertain outcome is not automatically replayed or rolled back; an unregistered linked checkout can remain for inspection.

The fixed commands verify the effective Git repo root and directory identity, pin the explicit worktree for content operations, resolve only a committed HEAD, use literal pathspecs, refuse configured executable filters (including included or worktree configuration) before content operations, and disable implicit lazy fetching/protocols. Patch source/destination paths use explicit a/ and b/ prefixes and -p1, independent of user config. The private temporary Git index and private patch input file are removed at return; stdout is bounded to 16 MiB for patch and file lists; each Git process has a 10/60s polling deadline followed by kill and reap on failure, not an absolute guarantee under kernel I/O hangs. No build artifacts or ignored files copied. No Git commit, push, deletion or credential change.

Independent review found and prompted these stricter configuration checks. Disposable Git fixtures compare exact binary/Unicode patch bytes against the previous Python Git sequence, preserve both real index byte streams, reject stale approval/conflict, prove a competing FUSE save blocks behind the original commit mutex and rejects stale data, prevent duplicate Git registration after failure, verify custom prefix path equality and included-filter rejection. The normal launcher snapshots the new native module; its isolated integration test executes create/preview/apply via the staged ABI12 library. No real guest filesystem operation on ABI12 has been attempted.

Acceptance (macOS ARM64, Python 3.14): final full discovery ran 381 Python tests in 195.761 s, 371 passed and 10 optional skips; 13 targeted Git/registry tests and the normal-launch code snapshot Git smoke passed. The host Rust suite passed 12/12 and core suite 17/17; both Clippy runs with warnings denied and both offline locked release builds succeeded. Final working-tree core library SHA-256 `87c8455acb44ad2212be65859e0c3b26d99d9f7f81c79ce399c256d13761a7d8`, Rust host executable SHA-256 `04dded46d3674915a0d418100b58fa4f4dac29ae0a1fb9572087b2d6b61889a2`. Build paths can affect independently staged binary digests. The prior running owner runtime used ABI11/protocol 6 until the verified graceful deployment below.

Verified live ABI12 deployment (2026-12-25): the previous protocol6/ABI11 snapshot and both exact loaded native binaries were independently copied and verified in a new private code-only recovery snapshot. The preflight confirmed 23 idle/closed chats, no pending approvals, active dispatch jobs, skill import or port forwards; two registered worktrees passed physical identity checks. The VM stopped gracefully, launcher/controller/worker and original overlay holder exited, both owner locks and loopback listener were released before the standard detached offline launch. The new controller's exact loaded dylib, discovered through its mapped files, returned ABI12 and exported both native Git entrypoints. One listener, Rust-owned QEMU, both original static mounts and all five FUSE mounts were confirmed; all 24 metadata hashes and five expected absences, both worktree entries and all 23 chat IDs matched the preflight. Pinned SSH, guest policy and the already installed Paseo/dispatch plugin were restored and verified through their normal interfaces, pending approvals=0. No automatic repair, rollback or data duplication. Native Git mutation itself was tested on disposable repositories, not performed on existing production chats or worktrees.

## Next steps toward removing Python and FFI

1. Port the remaining project/owner schema semantics and codec after proving compatibility for historical on-disk input, including unknown metadata, encoding and error ordering. Do not select the strict standalone parser against an existing project index. Port the private directory layout and prove Windows native ACL parity separately.
2. Migrate remaining owner/API handlers by responsibility: VM schema/provisioning/bootstrap/lifecycle, including remaining seed generation, guest console scripts, device/service wiring and private directory/disk operations; remaining worktree authorization/mount coordination and patch approval/visibility; skills and MCP permission/registry; dispatch/Paseo bridges; network/provider adapters. Preserve the existing permission boundary and exact semantics. Keep the temporary state-worker channel strictly control-plane; remove it as soon as the Rust process owns the whole runtime. Do not move filesystem data through a subprocess or broaden network/host access.
3. Move remaining Python filesystem policy/projection into exact Rust equivalents (Unicode NFC/casefold, Git ignore behavior, existing string transformations, permissions and skill revocation). Once all ownership is native, remove Python entrypoints and native C/ctypes surface instead of keeping legacy/parallel implementations. Separate release packaging and actual Windows/x86_64 end-to-end testing remain required.


## Deferred product roadmap (not part of this migration)

Evaluate the actual supported Paseo Mobile plugin APIs and secure remote owner-host control only after the runtime migration checkpoints. Verify platform support, permission/approval boundaries, encrypted authenticated transport and explicit host access before designing the implementation. No mobile plugin capability or remote-control support is assumed yet.

## External MCP registry (deployed, state-pipe protocol 7)

The POSIX state worker now owns typed save, enable/disable, revoke, and individual endpoint grant transactions for `mcp-registry.json`. A private snapshot epoch is shared by handles of the same state root and changes on every published transaction, including a no-op revoke; a stale writer or a restarted worker cannot silently resurrect a revoked grant. The commit also compares the validated current registry against the caller's expected snapshot and publishes conditionally against the original bytes. Generic writes to this fixed path are refused. Prior UTF-8/16/32 data remains readable and newly written valid registry data keeps the existing v1 JSON fields and Python-compatible escaped two-space formatting. No schema migration on read.

Paseo's existing authenticated owner endpoints and explicit user consent still authorize calls. Only the trusted broker sends the typed grant transaction after validating exact server/tool fingerprint, configuration revision, arguments, project scope and executable identity. There is no guest grant endpoint, server-wide automatic consent, permission expansion, transport migration, or modification to request/result filtering. The Windows adapter and in-memory test transports retain the Python broker persistence path. Skill bundle transactions remain a separate future slice. Core ABI remains 12.

Verified on disposable Mac files/projects only: offline locked Rust host release build, host 12/12 and core 17/17 tests, Clippy with warnings denied for both. Focused Python 42 tests (40 passed, 2 opt-in transport skips). Full discovery after the additional unavailable-worker fixture: 387 tests, 371 passed, 16 skips. The normal launcher fixture initially assumed capability publication on a random test port; corrected it to use the standard authenticated owner pairing flow. This was a fixture-only correction after the full discovery, not a production code change; the corrected opt-in normal-launcher test passed (20.652 s), including unauthorized refusal, save, disable revision, endpoint-specific revoke and stop/start persistence. The native worker fixtures cover permission bytes, legacy encodings, corruption preservation, stale grant ABA, disabled/reconfigured server, cross-project standing-grant scope, and loss of worker without transport invocation. No production Runtime or VM was stopped or restarted in this slice.

Review hardening before deployment: the standing-permission transaction is now bound to the exact authenticated Paseo owner decision, before the bridge claims the request. The captured snapshot/epoch and prepared-request digest stay in the local controller, not in the guest request. The broker checks this decision before starting discovery and uses the original epoch for the final grant commit, even if server initialization or schema discovery took time. A revoke (including a revoke of an as-yet absent grant) during initialization invalidates the grant and aborts the pending tool call without resurrecting permission. The Windows/test fallback tracks its own broker generation; a missing standing decision in the owner execution path is denied. The broker lock plus snapshot epoch serialize registry changes, independently of the VM/approval lock. Independent review accepted this correction. Controlled blocked-initialize tests passed against both real native persistence and the in-memory fallback; a stale decision before transport startup is also rejected. Final focused regression: 57 tests, 54 passed/3 opt-in skips. Full post-fix discovery: 389 tests, 373 passed/16 skips. No Rust code changed in this correction, and prior offline Rust build, tests and Clippy evidence remains valid.

The post-fix opt-in normal-launcher MCP fixture passed again (20.151 s).

Verified live protocol7 deployment (2026-12-25): all 23 existing chats idle/closed/archived, no pending approvals, active dispatch jobs, skill import or port forwards; two configured mounts verified, five actual FUSE mounts, two worktree identities and pinned SSH/guest policy matched. The prior exact active ABI12/protocol6 code and mapped native binaries were separately copied and byte-verified in a private code-only recovery snapshot. The additional skill and MCP metadata coverage produced 25 private metadata hashes and six expected absent paths, including the absent MCP registry; firmware SHA-256 matched the prior baseline. No disks, VM state, registry contents or credentials were copied. The VM stopped through the normal owner API; the old QEMU process and overlay holder, Rust worker, Python controller and launcher exited; owner locks and loopback listener were released; metadata stayed unchanged. The new normal detached offline launcher was started once. Read-only verification after guest readiness confirmed the exact mapped Rust executable's state-pipe hello protocol 7 and ABI12 core library, one loopback owner listener and one Rust-owned overlay holder, both configured shares and all five FUSE mounts. The existing installed Paseo daemon was restored using its ordinary start action; pinned SSH, policy, running dispatch plugin and authenticated owner poll were verified. All 23 chat IDs, two worktrees, 25 metadata hashes and six prior absences matched the preflight; MCP registry remained absent. No automatic repair, rollback, registry rewrite or new live MCP calls were required.

## Skill registry and package transaction (deployed, state-pipe protocol 8)

POSIX Runtime now uses a typed native skill snapshot and transaction, never generic registry writes. The snapshot pins the private skills directory identity and exact existing UTF-8 bytes; the worker rejects stale bytes, wrong folder identity, malformed data, changes to other rows or revision gaps. Owner-authored text cannot replace a bundle or implicitly enable edited/new content. Save/enable/import/remove commit under the original exclusive nonblocking directory flock shared with guest readers. The trusted Python ingestion path still performs complete selected-folder/ZIP validation (Unicode normalization, duplicate/private names, private-key-marker screening, package limits) and copies binary assets once into a hidden private stage; only registry metadata, stage name and identity travel through the worker pipe. The native worker traverses the already copied stage with no-follow descriptors, validates bounded file/directory count, file byte totals, regular single-link/private objects, relative main path and identities, then pins the directory through the atomic move and commits the exact compact Python-compatible registry bytes. No bundle bytes transit IPC or get copied again. Removal withdraws a package before publishing the registry, returning only the bounded private trash name and identity for verified local cleanup. On publish failure the move is reversed under the same lock without overwriting an unexpected destination. An abnormal process kill between rename and publication can still leave an unavailable or hidden orphan as in the original implementation; it does not expose a disabled/unregistered package and is not automatically replayed or repaired.

Paseo's existing authenticated owner endpoints authorize mutations; no guest import/enable route or access widening. Existing lazy catalog/provider checks and FUSE hot allowlist keep disabled or removed packages invisible, including already-open handles. The Windows/local fallback remains Python; core ABI12 is unchanged. Independent source review accepted this slice. Native Rust post-rename fault injection verifies both import and removal rollback, unchanged registry bytes and restored inode, and successful same inode publication. Offline locked host release build and Clippy passed (13 Rust host tests green); focused Python 63/63 before the additional FUSE fixture, native skill-specific 23/23 afterward, including exact package bytes/codec, stale-snapshot/folder flock, invalid links/stage identity, Unicode/ZIP policies, binary asset and already-open FUSE revocation. No production state or VM changes yet.

Final protocol8 verification: full offline Python discovery 413 tests (396 passed, 17 opt-in skips), core Rust 17/17 and host Rust 13/13, both Clippy runs with warnings denied, offline host release build succeeded. The two opt-in normal-launcher fixtures ran separately on private temporary state and random loopback ports (2/2 passed in 38.248 s): authenticated Paseo pairing, unauthorized import refusal, async package import, disabled by default, activation/deactivation, restart persistence, removal and unchanged source bytes; protocol7 MCP settings/revoke regression also passed. Production protocol7 remained running throughout these tests.

Verified live protocol8 deployment (2026-12-25): the fresh owner preflight found all 23 actual chat sessions idle/closed/archived, no pending approvals, active dispatch jobs, skill import or port forwards; two configured shares/mount identities, five guest FUSE mounts, two worktree identities and pinned SSH/guest policy matched. The actual skill registry was valid and empty (0 rows, packages, enabled skills or asset files). Its file inode/mode/metadata, package directory metadata and enabled mapping were fingerprinted without reading asset content. Both the 25 prior metadata hashes and six expected absences, including the absent MCP registry, and prior firmware SHA-256 matched the earlier protocol7 baseline. The exact running ABI12/protocol7 binaries and staged code were separately byte-verified in a new private code-only recovery snapshot, not VM data/disks or credentials. The normal owner stop released QEMU/overlay, worker/controller/launcher, listener and both owner locks; all metadata/skills fingerprints were still unchanged before the single normal detached offline start. After readiness, the exact mapped executable's state-pipe hello reported protocol8 and the mapped core library ABI12; one loopback owner listener and one Rust-owned QEMU overlay holder, both configured shares and all five FUSE mounts were confirmed. The existing installed Paseo daemon was restored using its ordinary start action. Pinned SSH, guest policy, dispatch plugin and authenticated owner poll were verified. All 23 chat IDs, two worktrees, 25 metadata hashes, six absences, firmware and skill metadata/enabled mapping matched preflight. No live skill import or MCP tool call, registry rewrite, automatic repair, rollback or duplicate launcher was required.

## Native NoCloud provisioning (deployed, protocol 9)

The supported POSIX owner path now calls a fixed Rust `provision-seed` helper using the exact private runtime executable already selected by the supervised state worker. Its only output is the unpublished `mount-update-*` stage under an owner VM directory. The long-running ISO step is deliberately separate from the 15-second state RPC: this avoids stretching the single-writer transport deadline or changing QEMU supervision. The helper receives metadata on inherited stdin (never argv or a listener); no arbitrary commands, cloud-init fields, destination filenames or access paths are accepted. It uses the installed fixed `hdiutil`/`xorriso` command with a 30-second bounded child lifecycle; command output and private SSH input are not logged. No new dependencies are needed.

The native renderer preserves the former Python JSON encoding (ASCII escapes, spaces and original key order), cloud-init fields, architecture-specific console, optional SSH/bridge configuration and fixed guest mount service. The existing checked static guest relay packaging in `guest/relay_release.py` remains the source of the same-architecture encoded asset; the asset is not fetched, regenerated by the agent, or embedded in agent context. It remains a packaging task to replace the Python relay release builder, not part of this cutover. The existing seed regeneration behavior copies only the three fixed inputs through a pinned private directory descriptor, rejecting extra names, links, non-regular or changed files and oversized inputs. Share metadata is regenerated. No change to network permissions, host bridges, identity filters, project or skill policy. The Rust `mount_commit` transaction remains the only publisher of mount metadata and ISO; its stale-token check, source/target verification and uncertain-publication recovery are unchanged. Old state-less tests/Windows fallback retain their existing Python renderer until native Windows support; production POSIX does not fall back. Core ABI12 is unchanged. The owner worker handshake is bumped to 9, so an old executable is rejected before use.

Verification in disposable macOS ARM64 fixtures: offline release build, Clippy with warnings denied, Rust host 13/13. Focused 20/20 Python tests. Native NoCloud fixture output matches all four prior Python seed files byte-for-byte, with Unicode/astral project names and ARM64/x86_64 getty configurations, optional SSH/bridge and existing proxy-lab configuration (no network used). Real local ISO signatures verified; missing/malformed input and symlink rejection tested. Existing mount transaction tests cover stale CAS, interrupted publication and recovery. A separate production-path creation fixture used a real installed QEMU image tool, existing checked guest relay, real local ISO, and owner worker mount publication; no VM was started. Normal supervised launcher isolated mount update and interruption/restart passed. Full Python regression 417 tests (400 passed, 17 opt-in/host-specific skips), after updating the fake owner-guard handshake fixtures from 8 to 9. Normal launcher mount scenario was also verified separately. Native QCOW2 copy/verify/geometry/growth is a separate staged implementation, not packaged or enabled in this protocol9 seed phase.

Verified protocol9 deployment (2026-12-25): all 23 Paseo chats were idle/closed/archived, with no pending approval, dispatch job, import or port-forward activity. Preflight verified five FUSE mounts, two worktree identities, 25 metadata hashes, six expected absences, original firmware, skill package identities and empty MCP registry. A private code-only v8 rollback snapshot was made and hash-checked, including the exact loaded binaries, not owner credentials, state or VM disks. Graceful shutdown confirmed the original process group, overlay holder, listener and both owner locks were released before the standard detached offline launcher was started once. The replacement loaded Rust worker returned protocol9; the exact mapped core library returned ABI12. One owner listener, Rust-owned QEMU, both original static mounts, five FUSE mounts, pinned SSH, guest policy, existing dispatch plugin and authenticated owner poll verified. Restored the already-installed Paseo daemon via its normal start operation. All 23 chat IDs, 25 metadata hashes, six absences, firmware, skill metadata and both worktrees matched preflight. There was no live seed regeneration, metadata repair, MCP/skill execution, automatic replay or rollback.

## Native QCOW2 disk provisioning (deployed, state-pipe protocol 10)

For the supervised POSIX path, native disk provisioning now owns base-image copy and SHA-256 verification against the compiled architecture-specific distribution pin, standalone QCOW2 validation, read-only base and sparse private overlay construction, direct header geometry, and guarded growth. The owner uses the original VM lifecycle gate and invokes the exact reviewed Rust executable as a dedicated helper. Only inherited private directory descriptors, an integer size, and a bounded geometry token cross this interface; no guest-specified command, executable, pathname or backing resolver is exposed. The installed fixed qemu-img runs through the pinned file descriptor with explicit QCOW2 driver, locking enabled, backing lookup disabled, bounded child lifetimes, and fixed backing filename when creating. On a helper deadline the supported supervised owner fails closed and the original anchored launcher group is reaped; no automatic retry or replay. Directory and disk identities, links, ownership, private modes, free space and capacity are checked, and grow rejects an in-use disk. The state worker handles only small direct header reads and exact previous-byte CAS publication of image.json; its generic writer no longer accepts image.json. Uncertain grow metadata blocks later start/grow until reconciled by the owner; the catalog reports actual header capacity. The Windows/lab path retains the Python disk adapter. Core ABI12 is unchanged.

Verification on macOS ARM64: native host 22/22 (real disposable sparse QCOW2 fixtures, copied base/hash/geometry, invalid features/sizes, stale inode and size, exact stale metadata CAS, symlink/hardlink/private mode, competing real qemu-io writer, timeout child killed and reaped). Offline Clippy with warnings denied and release build passed. Full Python regression 420 tests, 402 passed and 18 skips; separate worker-poisoning test passed. The supervised launcher test used an explicitly authorized disposable copy of the already cached, architecture-pinned Canonical image; actual create 6 GiB and growth to 7 GiB passed, unauthorized/duplicate/shrink requests were rejected, deliberately stale fixture metadata blocked start/grow, and a clean isolated restart still reported 7 GiB Stopped. No VM was booted in this test, no production disk or credential was copied, and the temporary launcher/fixture exited cleanly. The IPC concurrency test used a stalled helper and real state RPC, which completed while the helper was waiting; Python simulated timeout invalidated the owner without replay. The live installation was advanced to protocol10 only after the separately authorized preflight and rollout below.

Verified protocol10 deployment (2026-12-25): all 23 actual Paseo chats were idle/closed/archived, with no pending approval, dispatch job, import or port-forward. The fresh preflight verified unchanged 25 metadata hashes, six expected absences, original firmware, skill directory metadata and two worktree identities. The active v9 Rust binary and mapped ABI12 library were independently identified and a private code-only rollback snapshot was hash-checked. Existing base and overlay are private, owned regular single-link files; their identities, modes and read-only QCOW2 header geometry matched image.json (6 GiB). No live qemu-img call, disk hash/copy/grow, seed regeneration, registry repair or credential copy was used. The existing VM and launcher were stopped normally, listener, overlay holder and both owner locks were confirmed released, and one detached normal offline launch was made. Postflight verified the exact loaded protocol10 worker and ABI12, the same native catalog capacity and pinned file identities, one owner listener, Rust-owned QEMU, both original verified shares, five FUSE mounts, pinned SSH, guest policy, existing installed Paseo daemon restored through its ordinary start operation, enabled running dispatch plugin and authenticated owner poll. All 23 chat IDs, 25 metadata hashes, six absences, original firmware, skill metadata and both worktree identities matched preflight; no automatic replay, rollback, live MCP/skill execution or disk mutation.

## Private guest request transport and one-shot approvals (deployed, ABI13)

The connected local virtio stream, bounded line framing, serialized replies, socket shutdown and single pending/claimed approval now live in the Rust core. The host connector still opens the existing QEMU socket; no listener or guest endpoint was added. Request JSON, 16 KiB host frame limit (before LF), the 75-second monotonic approval deadline and the owner state worker protocol (10) are unchanged. Rust holds a copy of the exact host-prepared request; the guest request ID is not a decision token. Only the authenticated host adapter issues the independent token. A claim consumes it exactly once; close invalidates pending/active state. Python still validates the guest schema, prepares requests, routes the authenticated Paseo decision and runs policy checks through the existing services. Native code does not execute commands or grant permission.

Focused verification: 18 native core tests passed, including fragmented/timed reads and expiry before claim. Python mock-peer, host bridge/shell, Paseo dispatcher, port forwarding and private launcher snapshot suites: 52 collected, 51 passed, one opt-in real-QEMU test skipped. Coverage includes framing at the limit, disconnect and stale claim, duplicate finish, parent mismatch, preparation vs execution, rejection and loader staging. These checks used local temporary sockets/state. This section does not claim a live ABI13 deployment.

### Native guest `dispatch` MCP shim (deployed, ABI13/protocol10 host unchanged)

The Paseo session-open hook now selects the standalone guest Rust `dispatch` executable for its exact managed leader or worker binding. Guest tool names, tool schemas/descriptions and role-specific visible tools are retained from the Python implementation; no additional tool or permission is introduced. The shim uses a fixed local virtio endpoint and mounted-project map, exact verified project-relative scope, the same newline-delimited host protocol, one nonblocking channel flock per exchange, 16 KiB request bound, 64 KiB reply bound (2 MiB for approved host shell output), original 420/120-second transport deadlines, and bounded 45-second status wait releasing the channel between polls. JSON-RPC is streamed with a bounded line reader; oversized/malformed requests fail without submitting work. Structured MCP results, large JSON integers and the existing short context-sized command result are preserved. Role gates are checked before any project/channel access. Approval decisions and scoped standing grants remain in the authenticated Paseo/host authority; the guest cannot grant itself access. The title Unicode printable table is pinned to the same host Python Unicode data used by the existing host validator, with no new package dependency.

The shim is intentionally a separate `runtime/guest/dispatch` Rust crate so source/build metadata changes cannot alter the installed `lyra-mounts` relay version marker. Its reviewed same-architecture ELF is built by the existing offline-only release flow using pinned cached `libc`/`serde_json` with lossless big-number support, or provided as a reviewed static asset. ARM64 and x86_64 release builds were verified byte-identical across a fresh launcher-style source snapshot. Missing targets/assets fail closed before any guest copy; no automatic download, package installation, or Python fallback is selected. The managed Paseo installer independently validates the target architecture, exact SHA-256, ELF/static headers and executable mode, runs the existing exact previous-digest policy, and refuses modified files. Fresh installs only write the native binary and plugin files. An existing Python-era wrapper is not rewritten or deleted: only an exact prior managed binding (three emitted fields `type`, `command`, `args`; explicitly configured extras such as env/cwd/alwaysLoad keep the entry user-owned) is upgraded on the next Paseo agent open, preserving previously open/resumable sessions and rollback; an unknown modified legacy file blocks managed upgrade. Removing the old wrapper/packaging later requires proving no old bindings/processes remain and only removing known managed bytes. A host runtime restart does not itself activate a guest plugin update; the existing explicit managed dispatch install/reload operation is necessary, only after an idle preflight and owner authorization.

Isolated verification: native guest crate 8/8 tests, Clippy warnings denied, offline host release, exact real subprocess stdio metadata/role-denial parity against old Python, both actual static guest ELF builds and reproducible fresh snapshot, controlled installer and previous-managed/modified-file fixtures, missing asset and wrong architecture rejection, 8/8 Node Paseo hook tests including custom env/cwd/alwaysLoad preservation on both current and old names. Mock virtio peer tests exercise fragmented replies, unrelated request IDs, bounds, paths, command truncation, worker nested delegation rejection and exact arbitrary precision integers. No live plugin, VM, runtime owner data or credentials changed by this slice. Combined host bridge and normal launcher regression is running separately.

Real disposable offline ARM64 QEMU/Paseo acceptance (2026-12-25): the opt-in deterministic ACP provider fixture ran in a separate temporary VM using the previously cached verified Ubuntu and Paseo 0.22.3 bundle, with no external network or real harness account. The provider asserted the exact installed native executable path, ELF header and leader binding received in the actual Paseo session, launched the guest executable over stdio, and received correct owner-denied then owner-approved host command exits through the native host bridge. 1/1 passed in 88.508 s. The fixture VM and temporary directory were removed and their processes released; the existing production QEMU remained running. This verifies the actual ARM64 guest and current managed installation behavior, not a Linux x86_64 boot or a production plugin activation. The owner state-pipe stays protocol10; the native bridge changes core ABI to 13, while the guest stdio wire itself is unchanged.

Combined host/guest staged verification (macOS ARM64): rebuilt matching release host and core from locked offline sources, then ran full Python discovery with `LYRA_RUNTIME_TEST_BIN`, `LYRA_HOST_SHARE_TEST_LIB` and `LYRA_GUEST_DISPATCH_TEST_BIN` pointing to the matching compiled fixtures. 429 collected, 411 passed, 18 explicitly opt-in launcher/QEMU/native sandbox tests skipped, 80.936 s. The separate guest agent's disposable real ARM64 QEMU/Paseo mock-ACP host command test passed 1/1; its live-path evidence is recorded with the guest slice. Host core Rust 18/18 and native owner worker 22/22; both Clippy runs passed with warnings denied. This Python run preceded the final TypeScript managed-hook matcher refinement; its independent regression is reported with the guest slice. No production Runtime deployment or restart performed in these tests.


Verified ABI13 host bridge deployment (2026-12-25): the fresh previous-protocol10 preflight found all 23 actual Paseo chats idle/closed/archived, no pending approval, dispatch job, skill import or port-forward; two worktrees and five live FUSE mounts. The exact mapped previous ABI12 library and protocol10 Rust owner binary were pinned and byte-verified in a separate private code-only recovery snapshot; no VM disk, credential store or other state was copied. The 25 metadata hashes, six expected absences, original firmware, skill metadata and owner disk identity (6 GiB QCOW2 geometry and base pin) matched the previous verified state. The revalidated owner stop released QEMU, controller, worker, launcher, listener, overlay and both owner locks; geometry and fingerprints still matched. One normal detached offline start loaded ABI13 with the new bridge symbols and owner protocol10. The existing installed Paseo daemon was restored using its ordinary start action; authenticated owner poll, policy and the existing enabled/running plugin were verified. All 23 chat IDs, five FUSE mounts, two worktree identities, disk geometry, fingerprints and absences matched the preflight. No real model/tool calls, guest plugin installation, data rewrite, force stop, rollback or duplicate launcher occurred in this host rollout.

Verified managed native guest activation (2026-12-25): the running ABI13/protocol10 owner and QEMU were left unchanged. Fresh preflight verified all 23 actual chats idle/closed/archived, zero pending approvals, dispatch jobs, forwards or package imports; pinned SSH, guest policy, prior firmware, five FUSE mounts, two worktrees, 25 metadata hashes, six absences and 6 GiB QCOW2 geometry matched the verified host checkpoint. The three existing guest managed source files matched exact reviewed digests and were independently copied to a private code-only recovery snapshot. The expected static ARM64 dispatch ELF was built offline from the exact active owner source snapshot (442536 bytes, SHA-256 fb8cf46fa51328248da6aae4803f6ffb264d48fe948a82d47b60785b8a4d1). A second idle preflight preceded the single existing authenticated `paseo-dispatch-install` operation. It confirmed the managed plugin reload succeeded. Postflight independently verified the installed ELF digest, owner-only executable mode 0700, exact new hook and manifest bytes, enabled/running plugin, pinned SSH and guest policy. The original host process tree, all 23 chat IDs, 25 metadata hashes/six absences, five FUSE mounts, both worktrees, firmware, skill/MCP and disk geometry remained unchanged. No model request, external dependency install, host restart or production MCP/host command execution was initiated. The supported read-only Paseo listing exposes no saved MCP binding fields for these 23 chats; prior exact managed Python wrapper remains unchanged solely for retained sessions until their open hooks migrate. Do not remove it or claim all stored bindings migrated without independent evidence. Fresh agent opens use the native managed hook; user-customized entries remain untouched.

## Native temporary SSH port-forward leases (deployed, state-pipe protocol 11)

The supervised POSIX controller now opens approved temporary port forwards through the fixed Rust owner executable (same reviewed native binary, inherited private SSH directory descriptor and numeric wire arguments). The helper validates the owner-only directory, single-link private client/key metadata, exact pinned ed25519 known_hosts record and port, then uses fixed installed ssh with no inherited SSH/config/agent/proxy, fixed loopback target and explicit loopback-only -R/-L specifications. Child working directory is pinned with fchdir, so no arbitrary path/command crosses the interface. The random private control socket is checked, the foreground master is authenticated and checked, and exactly one -O forward request must succeed before the helper publishes a ready receipt. No key bytes are copied or read by the lease code. The original owner-only Paseo approval, scoped per-VM registry, maximum eight forwards, reserved infrastructure/all-VM SSH ports, and unchanged HTTP PreviewServer translation/redaction remain in the controller. No permanent grants, forwarding resurrection, new network exposure, registry persistence or guest authority were introduced.

The native helper owns monotonic 3600-second expiry, foreground master/control-child deadlines, cancellation on EOF or unexpected input, verified child handles and TERM/KILL/wait cleanup. The controller publishes only after readiness, closes the existing filtered preview on helper exit or explicit close, and both close paths wait for actual listener closure. Ordinary bind/auth/validation refusal is explicitly acknowledged after child reaping; invalid/missing receipts, nonzero/helper signal or panic, startup/close timeout or unreaped outcome poison the already anchored owner process group instead of pruning an uncertain lease. The standard supervisor reaps that group; no guessed PID, retry or re-open. The Windows/lab path retains the Python tunnel adapter. Core ABI13 and the managed native guest dispatch binary are unchanged; protocol11 prevents a stale prebuilt owner binary from accepting the new mandatory lease path.

Verification on macOS ARM64: native host 31/31 (including direction/fixed loopback/reserved ports, private directory/file identity and host pin checks, installed ssh -G fixed options without connection, control-file rejection, single forward request success/failure, expired child reap, TTL and EOF release of actual disposable local mock listener), Clippy warnings denied and offline release core/host build. Focused Python port suite 12/12: actual disposable loopback HTTP mock transport in both directions through existing filter, scope denial and cleanup, expiry watcher, malformed/timeout receipt, abnormal mock helper death and close timeout poisoning without replay, fixed owner FD argv and real native helper bad-pin rejection without connecting. Full artifact-enabled Python discovery with current host/core/guest fixtures: 436 collected, 418 passed, 18 opt-in skips. A separate normal supervised launcher fixture successfully staged source and handshook with protocol11 on an ephemeral localhost port; no VM or real SSH forwarding was started. Independent static review accepted lifecycle/approval/loopback integration. The live installation was advanced from ABI13/protocol10 to protocol11 by the separately authorized verified rollout below; the already activated native guest dispatch was retained unchanged. No live port forward, credential access, installation, service mutation, commit or push was performed in this phase.

Verified protocol11 deployment (2026-12-25): all 23 actual Paseo chats idle/closed/archived, zero pending approvals, dispatch jobs, package imports or port forwards; five FUSE mounts and two worktrees present. Independent fresh preflight verified the exact protocol10/ABI13 binary/library, unchanged 25 metadata hashes, six absences, original firmware, skill directory metadata and absent MCP registry, pinned SSH, original QCOW2 private file identities/modes and 6 GiB geometry. The already installed native guest dispatch ELF, session-open hook and plugin manifest matched the exact previously activated reviewed digests, including old compatibility source file metadata; enabled plugin running at its original path. A separate private code-only rollback snapshot of protocol10/ABI13 was hash-checked. Graceful shutdown confirmed prior process tree, listener, overlay holder and both owner locks released, then one detached normal offline launch. Postflight verified the actual loaded protocol11 worker and ABI13 library, one listener, Rust-owned QEMU, same 6 GiB native catalog and pinned QCOW file identities, both original verified shares, five FUSE mounts, both worktrees, pinned SSH/guest policy, existing Paseo daemon restored through normal start API, dispatch plugin enabled and running. All 23 chat IDs, 25 metadata hashes, six absences, original firmware, skill metadata, both worktree identities and fixed guest ELF/hook/plugin manifest/compatibility-file metadata matched preflight. No live port forward, real model call, seed/disk mutation, plugin reinstall, credential copy, registry repair, automatic re-open or rollback was performed.

## Native Unicode filesystem-name parity (deployed, core ABI14)

The native share no longer calls Python for non-ASCII names. Rust now owns the exact previously established NFC-then-casefold exclusion operation on raw POSIX filesystem bytes, with the original ASCII fast path. Immutable Unicode 16.0.0 tables are generated explicitly from the reviewed CPython UCD, not fetched or generated at build/runtime: 1557 fold rows (byte-identical to the existing guest relay casefold artifact), 2081 canonical decompositions, 934 nonzero combining classes and 961 permitted non-Hangul composition pairs, with algorithmic Hangul composition/decomposition. The manifest pins exact SHA-256 per data table. Stable combining order, canonical composition blocking/exclusions and malformed POSIX UTF-8 bytes reproduce the original CPython surrogateescape behavior without lossy decoding, additional normalization or locale dependence. The POSIX adapter explicitly requires UTF-8 with surrogateescape; Windows keeps its Python string fallback, with no Windows/native x86 claim.

The existing two comparison policies remain distinct: approved project/mount collision and the host project reserved-name check use plain casefold only (the guest manifest table/ELF is unchanged); file exclusion and skill package collision use NFC then casefold. ABI14 removes the Unicode callback from the C share configuration, changes `lyra_share_excluded` to accept raw filesystem bytes, and exports a caller-owned-buffer Unicode transform for the remaining Python name-check adapters. Production SkillShare dynamic registry/access checks and open-file revocation, project identity guards, Git ignore engine, raw FUSE/namespace/atomic/git behavior and the single native commit mutex remain unchanged. Indexed projected file reads/writes/restore and HostText content policy remain in the existing same-process Python adapter; no new content filtering/identity transformations and no bulk data crosses the owner state pipe. Skill path category checks and NFKD slug generation are unchanged. The native source snapshot explicitly stages the reviewed Unicode artifacts and Python adapter; no oracle or dev tools in the runtime package. ABI14 is deployed only with the separate protocol12 dispatcher transition; the owner state pipe itself is not changed by Unicode.

Verification in isolated macOS ARM64 fixtures: generated artifact checks and equal guest casefold SHA-256 `2d9ad4e7eaf487a6f2444aad365b129efab81cdc6565dbe16eb6c63e0247aefd`; exhaustive standalone Rust-vs-Python oracle **4,060,792 exact transformations, zero mismatches** (3,336,192 all Unicode scalar × plain fold/NFC/NFC+fold; 552,504 canonical sequences incl all Hangul, all combining classes and composition blockers; 172,088 malformed POSIX byte/surrogateescape cases; eight actual filesystem-name transforms). Four standalone Rust unit tests, isolated lint clean; integrated core 22/22, offline release and Clippy warnings denied. Focused Python ABI/share/FUSE/skill/normalization/snapshot tests 89/89, final UTF-8 boundary/FFI/snapshot suite 5/5. Actual disposable offline ARM64 QEMU/Paseo acceptance 1/1 in 89.759s: Mac-host approved project through real FUSE hid existing long-s `.ſsh` spelling, preserved the visible decomposed É filename, exercised the native guest MCP executable and the same owner deny/approve results. Test fixture VM/directory fully removed; existing production QEMU retained. No production modification, external install or model request. Combined protocol12 normal launcher/full regression handled separately before any deployment.

## Native dispatch receipts and monitor state (deployed, protocol 12; core ABI14 combined)

The POSIX controller now uses the typed inherited `dispatch-jobs` operation. It no longer mutates the dispatch journal through Python. The native worker holds the exact v1 `dispatcher/jobs.json` schema, bounded to 128 jobs/192 KiB, and checks the four-active-task limit, overlap conflict, immutable owner/child/project/VM/server routes, terminal pruning and monotonic result/notification flags. It opens the owner-private dispatcher directory by pinned descriptor, takes the existing directory flock, checks owner/mode, exact bytes and directory/file inode, and syncs an atomic replacement. Generic owner-state writes to the receipt path are denied. Corrupt/external replacement, lock collision or uncertain persistence blocks dispatch rather than losing a reservation. Unchanged valid v1 input is left byte-for-byte unchanged. No prompt, report, history or credential is persisted. A narrowly retained Windows fallback remains unverified natively and is not used on POSIX.

Rust reserves before any SDK create, maps a certified not-submitted receipt to failed, preserves ambiguous starting tasks as unknown on restart, merges stale status replies without reviving archived tasks, and owns bounded monotonic monitor tickets. A terminal result reserves a notification durably; the exact unchanged receipt and live monitor deadline then allow a single ephemeral permit. A second grant or stale previous permit is refused. Only a certified deferred/no-send receipt can release the durable reservation; an uncertain lost ACK never replays. An explicit MCP result read or intervening cancel before permit consumption prevents a wake, and a late status after timeout cannot reserve one. The unavoidable race after the local permit has been consumed and before the remote send is still governed by the unchanged authenticated Paseo SDK's idle-parent recheck, safe queue behavior and stable per-task message ID. The host cannot create, grant, notify or inspect an agent outside the existing scope checks. External SDK calls stay outside the native control pipe; provider selection/real quota reporting, approval UI, parent attribution, 3000-character summaries and worktree behavior remain unchanged.

Staged isolated checks: twelve actual state-worker tests cover concurrent eight attempts/four reservations across shared handles, exact existing legacy bytes, identical-content inode replacement, directory lock and symlink refusal, lost create and notification ACK, explicit deferred report read through MCP, route mismatch, compact summary, certified negative create, one-shot permit, late/deadline/cancel races, and corruption fail-closed. The normal launcher on temporary private state also accepted authenticated overview/resume, denied unauthorized access, and preserved inert receipts across restart. The independent mount transaction/interrupted restart normal launcher test passed after updating its obsolete pre-protocol10 synthetic header-only disk fixture and expected read-only base mode (not production disk logic). No production Runtime or VM was stopped or changed.

Final combined ABI14/protocol12 offline verification: 455 Python tests collected, 435 passed, 20 explicitly opt-in skips (82.762 s), with matching core/owner/guest compiled fixture paths. Both release builds, host Rust 38/38, core Rust 22/22 and both Clippy runs with warnings denied passed. Independent review accepted the single-use permit correction. Separate ordinary-launcher dispatcher and mount/restart fixtures passed 1/1 each; independent real disposable ARM64 QEMU/FUSE/Paseo acceptance passed 1/1 with the new Unicode projection. This is staged verification, not a production deployment.


First combined live start (2026-12-25): the previous ABI13/protocol11 owner passed a fresh idle preflight, including 12 terminal dispatch receipts (v1 validated and read without rewrite, monitoring zero), 23 idle/closed/archived chats, pinned guest native code, two worktrees, five FUSE mounts, 6 GiB QCOW2 geometry, 25 metadata hashes, six absences, original firmware and unchanged empty skill metadata. A distinct private code-only recovery snapshot pinned the old mapped artifacts and was byte verified. The authorized graceful stop and one normal offline start succeeded; the actual mapped ABI14 and protocol12 were confirmed. The existing Paseo daemon was restored using its ordinary start action. The strict postflight stopped at exact dispatch overview equality: the original journal bytes, hash, all 12 receipt IDs and every other field were unchanged, but one updated_at float differed by one ULP on parsing. Separate read-only checks confirmed all remaining invariants including the original 23 chat IDs, all five mounts, two worktrees, pinned guest ELF/hooks and plugin enabled/running, policy/SSH, one owner listener and Rust-owned QEMU, metadata and disk. No second VM start, registry repair, state rollback, real tool/model calls or monitor resume occurred. The current native scheduler reported zero monitors; receipts remained terminal.

Precision correction (staged): the pinned existing serde_json dependency now enables its offline float_roundtrip feature. The defect was reproduced using generated-only decimal timestamp samples, then corrected: Rust tests check 2008 decimal spellings against the standard correctly-rounded f64 parser, and the isolated real worker's Python fixture checks original v1 bytes unchanged on load, exact CPython numeric types and binary64 bits including decimal, exponent, negative zero and integer cases; unrelated write and reopen preserve those values. Thirteen focused native worker tests passed; independent review accepted this correction. No actual persisted row was copied into a regression fixture.

Corrected staged verification: 456 Python tests collected, 436 passed, 20 explicitly opt-in skips (82.141 s); native host Rust 39/39, core 22/22, release build and both Clippy runs with warnings denied passed. The ordinary launcher with synthetic f64 receipt rows passed 1/1 in 21.180 s across the restart and preserved the exact bytes. Independent review accepted the numeric parity correction. No corrective production restart was performed as part of these tests.


Corrected combined live verification (2026-12-25): the separately authorized corrective restart first revalidated the same 12 terminal receipts and exact byte/hash baseline with monitoring zero, all 23 actual chats idle/closed/archived, no pending approval/job/import/forward, pinned guest native code, two worktrees, five mounts, 6 GiB disk identity/geometry, original firmware, 25 metadata hashes, six absences and empty skill metadata. A distinct private code-only recovery snapshot byte-verified the immediately previous mapped ABI14/protocol12 executables; the earlier ABI13/protocol11 rollback snapshot remained untouched. The owner performed a graceful verified stop, released QEMU/controller/worker/launcher, listener, overlay and both owner locks, and started one normal detached offline launcher. After readiness, the actual mapped ABI14 and protocol12 were confirmed and the new mapped native worker was distinct from the pre-correction binary; the staged Cargo manifest included the corrected float_roundtrip feature. The existing installed Paseo daemon was restored using its ordinary start action. Strict postflight passed: every original v1 receipt row including integer/float types and exact IEEE754 timestamp bits matched, original journal bytes/hash unchanged, all 12 terminal and monitoring zero. All 23 chat IDs, five FUSE mounts, two worktrees, disk identities and 6 GiB geometry, 25 metadata hashes and six absences, original firmware and unchanged skill metadata, pinned SSH/guest native ELF/managed hook/manifest and plugin enabled/running, policy and authenticated Paseo poll matched. One owner listener and one Rust-owned QEMU were confirmed. No journal rewrite, real model/tool calls, monitor resume, registry repair, state rollback, extra restart or guest plugin change was required.

### Native private VM console and bootstrap transport (core ABI15, staged)

The POSIX private QEMU serial device, bounded reader thread and one-MiB byte log, cursor/capped snapshot, close/shutdown, marker waiting and boot evidence are now owned together by the same-process Rust core `console_session.rs`, using the existing native serial log and fixed VM evidence rules. The owner-side `NativeGuestConsole` delegates these operations through a small typed ctypes adapter — there is no state-worker RPC, and raw console output, SSH pins and trusted bootstrap bodies do not enter the state pipe. The existing external console ID/cursor/base64/lost/exit interface remains unchanged. Windows stays explicitly on the previous unverified socket adapter; no Unix fallback is selected when the native core is unavailable.

The trusted owner continues to render the existing guest bootstrap body, validate/pin SSH, write service-version markers, clear pending state and verify reachability. Native transfer uses the existing fixed receiver shell bytes, 800-byte compressed-base64 chunks in groups of four, 120s overall deadline and 15s maximum ACK waits. Typed prompt, device, forward, region, SSH and nonce-scoped mount ACK scans now wait on the native reader; after a transfer the fresh serial cursor scopes bootstrap markers instead of accepting unrelated older output. No new externally exposed operations, socket paths, command authority, mount policy, permissions, credential handling, dependencies, or owner protocol changes. Core ABI increases 14 to 15; state worker protocol remains 12. Python only retains the previous transfer/wait behavior for Windows and synthetic console fixtures. The existing host-side boot sticky failure and acknowledged-mount behavior remains in effect.

Staged verification: standalone exact receiver shell-quoting oracle, 15/15 Rust socket/marker/transfer tests (ten repeated passes), warnings-denied standalone Clippy, offline native release builds and independent review accepted this slice. The former Python socket-internals send deadline test now uses a real ABI15 Unix socket with a peer that does not read. A fresh read-only production idle check found 23 idle/closed/archived chats, 12 terminal dispatch receipts exact on disk, no pending approval/active job/forward/import, five mounts and two worktrees before the separate offline disposable ARM64 QEMU/Paseo acceptance. That real test explicitly removes only its own temporary VM's mount-service marker, forces the reviewed mount-service ELF bootstrap, waits for typed native transfer and fresh mount ACK, confirms restored mount/SSH-forward markers and pinned SSH, verifies actual guest FUSE Unicode exclusion/projection and managed native dispatch, and runs an inert ACP provider through host denial and approval. It passed 1/1 in 86.914s; the temporary QEMU was cleaned up and only the original production QEMU remained. This is native ARM64 evidence, not Windows/Linux x86 boot verification or production deployment. Full enabled regression and ordinary launcher results follow.

Final offline ABI15/protocol12 staged verification: 456 Python tests collected, 436 passed, 20 explicitly opt-in skips (89.877s) with matching compiled fixture paths. Both explicitly enabled ordinary-launcher fixtures passed (actual native QEMU process lifecycle and interrupted owner/mount transaction, 2/2 in 80.460s). Core Rust 32/32 and native host 39/39; both release builds and Clippy all-targets warnings denied passed. Independent review accepted, and the separate disposable actual ARM64 boot/transfer check above passed. Production runtime remains corrected ABI14/protocol12; no staged test performed a deployment or restart of it.

Verified ABI15/protocol12 deployment (2026-12-25): the current corrected ABI14/protocol12 owner passed a fresh strict idle preflight with all 12 v1 dispatch rows and exact IEEE754 timestamp bits, original journal bytes, no pending approval/active job/forward/import, all 23 actual chats idle/closed/archived, five FUSE mounts and two worktrees. A separate private code-only recovery snapshot byte-verified the immediately previous mapped library and owner binary. The earlier rollback snapshots remained unchanged. The 25 metadata hashes, six expected absences, original firmware, empty skill metadata, pinned guest ELF/hook/manifest and compatibility wrapper, disk identities and 6 GiB geometry matched the previously corrected verified baseline. The revalidated authorized graceful stop released QEMU/controller/worker/launcher, listener, overlay and both owner locks; one normal detached offline start followed. Postflight verified the actual mapped ABI15 library with all 12 console exports, distinct library digest, owner protocol12 and retained float_roundtrip feature, one owner listener and one Rust-owned QEMU. The already installed Paseo daemon was restored using its ordinary start action. Strict journal equality including type and binary64 parity, metadata/geometry/firmware, all 23 chat IDs, five FUSE mounts, two worktrees, pinned SSH/guest code, authenticated policy and plugin enabled/running all matched. No extra restart, live bootstrap reconfiguration, guest plugin change, external model/tool calls, monitor resume or registry/receipt repair was performed.

## Native transparent gateway owner/broker (deployed, state-pipe protocol 13)

For supervised POSIX SOCKS5 VM starts, the owner now launches the fixed reviewed native helper with only inherited private transport and cache/bin directory descriptors and the existing localhost SSH port (or zero). The Go gVisor Ethernet endpoint and its route/localhost SSH behavior are unchanged. The production helper verifies the existing cached lyra-gateway executable's owner/regular-file/permissions/identity and fixed relative socket paths; it does not fetch/build Go dependencies or select an alternate executable. The controller preserves the existing parsed SOCKS profile and hands it to the native broker over a bounded private inherited control pipe, never command-line arguments, logs, a new listener or an additional persistent store. A missing/stale cached executable fails closed instead of triggering a network fetch. Existing standalone laboratory Python adapter remains explicit; any laboratory build is offline-only.

The Rust broker implements the retained exact SOCKS5 method selection, optional auth bytes, CONNECT and UDP ASSOCIATE response validation, resolving/dialing only the configured proxy endpoint. It mirrors the retained Go IPv4 global-unicast/non-private/port guard, connects UDP only to the TCP peer's negotiated relay, filters by the original fixed SOCKS datagram header, and hands exactly one connected TCP descriptor over private SCM_RIGHTS. Existing approved scope and route/permission policy remain unchanged. The generation gate invalidates stale handshakes and shuts down active sockets, including passed duplicates that remain open after control EOF or unexpected bytes. Go death, owner EOF, gate disable and profile replacement revoke active sockets without restoring them. The controller keeps its former disable/replace/restore sequence on the same gateway; clean helper exit 0 only proves a disconnected/reaped gateway (never reopening it), whereas malformed, timed-out, nonzero or uncertain control/child outcomes poison the existing anchored owner session for verified group cleanup. Core ABI15 unchanged; protocol13 prevents a stale owner executable from silently lacking the mandatory helper.

Verification on macOS ARM64: native host 51/51, Clippy warnings denied, offline core/host release successful. The isolated native broker tests included real SCM_RIGHTS duplicate shutdown on disable/control EOF/byte, exact mock auth/target, stale generation during handshake, UDP relay-peer/header filtering, child death revocation, strict private cached executable/socket checks, typed gate replacement and EOF, startup timeout and the existing cached Go executable starting and reaping in an isolated short /tmp transport with SSH=0, no QEMU connection or traffic. Final focused Python 15 collected, 14 passed and one opt-in real-VM test skipped: exact parsed profile bytes, clean Go death and both read/write control races, invalid/uncertain wait outcomes poisoning, no replay, fixed inherited directory capabilities, actual native helper plus copied cached Go executable with no guest/traffic, and previous standalone network policy tests. An old mock HTTP CONNECT test was made deterministic by sending its fixture bytes only after CONNECT completed; no production lab proxy logic changed. Isolated normal supervised launcher snapshot/handshake and cached readiness test passed on an ephemeral port with no VM or gateway started. No live proxy testing, real proxy credentials, working VM modifications, service restart, downloads, commit or push were performed in this phase.

Final combined offline artifact-enabled verification for protocol13: 467 Python tests in 129.169 seconds, 446 passed and 21 explicitly opt-in/platform-dependent skips; the separate normal supervised launcher gateway snapshot/cache-readiness test passed 1/1 without starting any VM or gateway. The final review accepted the control-EOF descriptor shutdown and confirmed only a positively reaped code-0 helper can classify an empty receipt/EPIPE during a pending update as clean Go death; failed wait/timeout/nonzero remains uncertain and poisons the owner. All reviewer regression cases pass. The original verified ABI15/protocol12 installation remained running until the separately authorized deployment below.

Verified protocol13 deployment (2026-12-25): the fresh protocol12/ABI15 owner preflight found all 23 actual chats idle/closed/archived, 12 terminal dispatch v1 rows with exact types/binary64 timestamp parity and unchanged journal bytes, no pending approval/jobs/import/forwards, original 25 metadata hashes and six absences, original firmware/skills/worktree identities, absent MCP registry, five FUSE mounts, original private 6 GiB QCOW2 geometry/file identities, pinned SSH and activated guest native dispatch file metadata/hashes. Exact cached Go executable bytes and owner identity were verified read-only. Network readiness was recorded only as booleans (configured gateway=true, enabled=true, cached ready=true); old Go process was directly owned by the verified controller. A distinct private code-only rollback snapshot of active protocol12/ABI15 was hash-checked. Graceful shutdown confirmed prior QEMU/overlay holder, old Go child, owner listener and both owner locks released, then one detached normal offline launch. Verified the exact mapped protocol13 worker and ABI15 console/core exports, retained float_roundtrip feature, same existing cached Go executable bytes/identity now as foreground child of the exact native helper in the anchored owner group, unchanged network readiness booleans (no probe), one owner listener, Rust-owned QEMU, both original verified shares, five FUSE mounts, two worktrees, pinned SSH/guest policy, native guest ELF/hook/plugin manifest and compatibility metadata unchanged, enabled dispatch plugin running and existing Paseo daemon restored through ordinary start API. All 23 chat IDs, 12 journal receipt rows/timestamp types and bytes, 25 metadata hashes, six absences, original firmware, skill metadata and 6 GiB QCOW2 geometry matched; no pending jobs/import/forwards, no new proxy traffic tests, real model requests, credential copy, plugin reinstall, disk mutation, state repair or automatic retry/re-open.

### Native VM device provisioning lifecycle (core ABI16, staged)

The VM-only domain service `native/core/src/vm_lifecycle.rs` now owns the exact pending hardware/device transitions, completion filtering, region status transition, fixed reviewed guest bootstrap rendering and ordered one-time effects: prompt, transfer, fresh device readiness, region outcome/installation deadline, per-project/worktree/skill mount acknowledgements and version commit, SSH-forward acknowledgement and marker commit, SSH public host-key pin, reachability verification, pending marker removal and completion. Disabled/duplicate historical pending entries, non-ready region behavior and partial success when a later effect fails are preserved. Hardware configure derives the final pending list from the actual observed SSH bootstrap marker after preparing keys. No change to network configuration, guest locale presets, project/agent access policy, SSH pin authority or permission model.

The same-process `vm_lifecycle_ffi.rs`/`native/vm_lifecycle.py` adapter uses nine fixed typed exports; callbacks execute only the existing trusted owner effects, no arbitrary marker or script/path input or owner state-pipe transport. Rust renders exact fixed paths, modes, commands, approved region presets and validated asset/public key data. The existing reviewed relay asset validation, digest calculation and compression, native console fixed receiver and transfer, state-owner writes for markers/settings, SSH verification and publication remain at their prior trusted boundaries. A callback exception stops the native plan at that exact effect and rethrows the original exception; a borrowed plan cannot be removed or re-entered while executing. Windows and synthetic console fixtures retain the existing unverified adapter; POSIX native failures never select it. ABI 15 increases to 16; state pipe remains protocol13. No new dependencies or downloads.

Standalone differential verification compared 5,572 synthetic scenarios against the existing Python functions: exact rendered script bytes across the existing 26 presets (offline and online render only, never executing any package command), hardware/pending duplicate/disabled cases, stale/absent marker combinations, all region outcomes/timeout and precise ordered effect traces. The same oracle compared integrated actual ABI16 ctypes hardware/region/bootstrap effects against the old implementation for all such cases. Three standalone Rust tests and strict Clippy passed, including failure at each effect boundary and malformed fields. Focused Python ABI16 and previous settings/SSH/relay/packaging verification was 33 collected, 32 passed, one explicitly opt-in skip. Independent reviewer accepted the implementation.

Actual disposable offline ARM64 acceptance: a fresh read-only production check found the same 23 idle/closed/archived chats, 12 terminal exact receipt rows, five FUSE mounts/two worktrees, and no pending approval/active job/forward/import. Available resources allowed a separate temp VM, using the previously cached verified Ubuntu and Paseo bundle, with no external network or real harness account. The test removes only its own new mount-service marker, forces the actual native ABI16 fixed rendering/console transfer/nonce-scoped acknowledgements and marker commits, verifies pinned SSH/FUSE projection and actual guest dispatch, and runs an inert ACP provider through host denial and approval. It passed 1/1 in 115.195s. The temporary QEMU was cleaned up; only the original production QEMU remained. This proves ARM64, not Windows/x86_64 guest execution. No production deployment or restart performed in these tests.

Final ABI16/protocol13 staged verification: 471 Python tests collected, 449 passed, 22 explicitly opt-in skips (122.387s), including original callback error preservation at all 16 effect positions, invalid recipes/keys and borrowed plan re-entry/close rejection. Separately enabled ordinary-launcher fixtures for native QEMU process lifecycle and late SSH device enable/metadata pair validation passed 2/2 (119.409s). Core Rust 32/32 and native host 51/51; both offline releases and both all-targets Clippy warnings-denied passed. The staged actual disposable ARM64 check and independent review are recorded above. Production remains ABI15/protocol13 until separately authorized deployment.

Verified ABI16/protocol13 deployment (2026-12-25): the previous ABI15/protocol13 owner passed a fresh strict idle preflight with the exact 12 v1 dispatch rows/IEEE754 timestamp bits and unchanged original journal bytes, no pending approval/active job/forward/import, all 23 actual chats idle/closed/archived, five FUSE mounts and two worktrees. A separate private code-only recovery snapshot byte-verified the immediately previous mapped owner and core library; earlier rollback snapshots remained unchanged. The 25 metadata hashes, six expected absences, original firmware, empty skill metadata, pinned guest ELF/hook/manifest and compatibility wrapper, disk identities and 6 GiB geometry matched the verified baseline. Native gateway process ownership and original cached Go executable identity/bytes, configured/enabled/cached-ready booleans were verified before shutdown. The authorized revalidated graceful stop released QEMU/controller/worker/launcher, gateway children, listener, overlay and both owner locks; one normal detached offline start followed. Strict postflight verified actual mapped ABI16 core with all nine lifecycle exports and all previous console exports (distinct core digest), protocol13 and retained float_roundtrip feature, Rust-owned QEMU and native gateway helper/unchanged cached Go child with the same readiness booleans. The existing Paseo daemon was restored using its ordinary start action. Strict journal equality including type and binary64 parity, metadata/geometry/firmware, all 23 chat IDs, five FUSE mounts, two worktrees, pinned SSH/guest code, authenticated policy and plugin enabled/running all matched. No extra restart, live bootstrap reconfiguration, actual network traffic probe, external model/tool calls, guest plugin change, monitor resume or registry/receipt repair was performed.


## Native per-open descriptor and handle lifecycle (deployed, core ABI17; protocol 13 unchanged)

The POSIX file service now uses Rust-owned per-open descriptors and one mount-local handle table. The existing LiveShare/SkillShare controller checks path scope, visibility and writable access and provides a pinned approved parent directory descriptor plus an exact file version. Rust opens only one leaf using NOFOLLOW, NONBLOCK and CLOEXEC, rejects nonregular/multilink or changed versions, owns the descriptor lifetime, validates clean reads, constructs the existing raw FUSE ReadPlan, and provides the bounded raw snapshot for the existing projected edits. The existing OpenFile pending byte buffer, same-process commit mutex, authorized atomic replacement, HostText content projection/inverse mapping, FUSE wire protocol and dynamic skills policy are unchanged. No new identity transformation, pathname authority or host permission is introduced.

The native table preserves the original 1024 count, insertion order for same-source pending writers, exact component descendant moves/detach, descriptor reset/release, and correct successful rename behavior with ctime-only adoption. A later host edit cannot become the old descriptor's base; projected-save reopen requires the exact committed version and fresh controller authorization. Dynamic skills remain read-only/direct-I/O and are checked both before and after each read, including an already-open descriptor. The Python mount service retains its project/skill policy and projection callback objects, plus Windows/non-POSIX fallback where applicable; POSIX descriptor and table lifetime no longer depend on Python's FD close/path-update loop. Only the single synchronous file worker can mutate the native handles during exchange; socket shutdown joins that worker before reset.

Verification: existing projected/raw FUSE, stale writer, save-by-rename, independent handle-size, dynamic skill and snapshot regressions passed. The native/ctypes fixtures cover authorized single leaf, symlink/hardlink/FIFO/directory refusal, stale version checks under host edits, max 64 MiB snapshot and 1024 handles, ordered exact source lookup, descriptor close while a guarded read runs, ctime-only rename and stale reopen, release/reset and mid-read skill revocation. Independent review accepted native ownership and lifetime boundaries. One separately authorized real disposable offline ARM64 QEMU/FUSE fixture passed in 61.436 s: actual guest wrote, synced, renamed the open file and continued writing the same descriptor, yielding exact host bytes; an already-open read-only skill descriptor was denied after host disable. The fixture VM and temporary directory were removed and one original production QEMU remained. No actual provider/account/model calls occurred.

Final staged verification: 474 Python tests collected, 451 passed, 23 opt-in skips (134.172 s) with matching native core/owner/guest compiled paths. Separate real FUSE/skill revoke and cached gateway no-traffic tests each passed 1/1; core Rust 39/39, host Rust 51/51, both release builds and Clippy runs with warnings denied passed offline. The production Runtime/VM were not modified or restarted by this staged slice.


Verified ABI17/protocol13 deployment (2026-12-25): the previous ABI16 owner passed a fresh strict idle preflight and repeated gate immediately before stop: 12 exact terminal v1 dispatch rows/IEEE754 timestamp bits and unchanged original journal bytes, 23 idle/closed/archived actual chats, no pending approval/job/import/forward, two worktrees, five FUSE mounts, 6 GiB QCOW2 geometry/identity, 25 metadata hashes, six expected absences, original firmware, empty skill metadata, pinned SSH and guest native ELF/hook/plugin. The cached Go artifact, existing gateway readiness booleans and Rust-owned native gateway process tree matched. A distinct private code-only recovery snapshot byte-verified the prior exact mapped ABI16 core and protocol13 owner binary without copying states, credentials or VM disks. Graceful verified stop released the tracked QEMU, native gateway, old owner/launcher/controller, listener, overlay and both locks; all metadata/geometry and cached Go identity still matched. One normal detached offline start loaded actual mapped ABI17 with all new handle exports, retained lifecycle/console/Unicode/bridge symbols and protocol13 owner worker with the corrected round-trip numeric feature. After readiness the single strict postflight passed; original 12 receipt rows/bytes and monitoring zero, same 23 chat IDs, all five mounts, two worktrees, 6 GiB geometry, 25 hashes and six absences, firmware/skills, pinned guest native code/SSH/policy/plugin, cached Go bytes/readiness and native gateway ownership remained unchanged. The existing installed Paseo daemon was restored using its ordinary start action; one owner listener and one Rust-owned QEMU confirmed. No live file writes/renames, skill modifications, real tool/model calls, traffic probe, repair, rollback or extra launch were performed for this migration.

### Direct native owner VM pool (staged single-process fixture, ABI17/protocol13 unchanged)

The existing native host executable now contains a direct `owner/{vm_store,vm_pool,vm_state_io,vm_qmp_io,seed_input}` service. It loads immutable typed VM registration, hardware/pending, network (private stored credentials, credential-free catalog), share grant/filter/identity, revision, QCOW2 geometry and SSH metadata under the same authoritative `Arc<StateRoot>` lock. Stopped-only mutations use the actual native owner's QMP registry admission, persisted raw-byte CAS and pinned directory identities, existing disk/seed/mount/SSH/lifecycle primitives. `mount_commit` remains the sole share/seed publisher; a failed/uncertain publication is not retried. The existing seed helper and native pool share a single fixed seed-document implementation. No arbitrary request paths/commands, new permissions, network behavior, downloads or dependencies. The source-owned reviewed relay bytes are prepared and validated by the existing offline release gate; they are not accepted from guest or HTTP requests. All migration modules are in the normal private source packaging; ABI17 and inherited state protocol13 remain unchanged.

This is deliberately not a replacement of the currently running production owner. The opt-in `--native-owner-fixture` normal launcher mode requires a distinct private temporary fixture parent and explicit matching environment plus an inherited exact supervisor lock, parent PID and isolated process/session identity. Native fixture guard runs before opening StateRoot or binding HTTP. It rejects production-like/overlapping roots and cannot coexist with the existing owner lock. Only the existing single native Hyper owner listener/capability/Origin contract is used, not a second production listener. The fixture runs the typed stopped `/api/project` catalog, project add/shared/remove, VM create/hardware/share/resize/remove/stopped SSH/network operations. Heavy disk and seed work is bounded and dispatched on the existing HTTP blocking execution lane, not the inherited state pipe; owner mutation is serialized under one admission lock. Live QMP start/stop, file service, gateway supervision, console/bridge, Paseo/desktop/provider/harness and external lease activation are explicitly unavailable in the fixture; the existing production path remains unchanged. This establishes real one-native-owner process architecture rather than yet another ctypes or worker RPC layer. Final live ownership needs those resource and agent adapters before changing the default launcher.

Verification before linking: 274 actual legacy Python reader cases matched semantic hardware/default/profile/region/network parsing, six native admission/load tests passed (including real sparse QCOW2, real registry-owned inert child blocking stopped mutation, stale lease/raw bytes, corrupt metadata and failed-create cleanup), and actual disposable pinned cached Ubuntu plus reviewed ARM64 relay create with generated test SSH/bridge/region, mount revision replacement, grow 6 to 7 GiB and remove passed 1/1 in 26.35s. This did not boot a guest or send network traffic. After linking, independent static review accepted the staged fixture and exact admission/permissions scope.

Actual ordinary-launcher native owner fixture passed 1/1 in 30.646s: the only persistent child of the launcher was the native Rust owner (no Python controller/state worker/ctypes or guest processes). Authenticated owner catalog and direct real pinned-cache create, approved-project reference guard, share changes, late hardware/SSH preparation, stopped SSH config response, synthetic offline SOCKS config update with credential-redacted catalog, resize 6 to 7 GiB and VM/project removal all succeeded. Static HTTP remained responsive during heavy native operation. A second state worker could not acquire the owner lock and a duplicate launcher could not acquire the supervisor lock. Desktop and live-start requests were refused; wrong owner capability denied. Clean shutdown released both locks and removed the private source snapshot. Separate guard test verified ordinary launcher and direct native binary reject an invalid synthetic root before creating state files. No user/production root, real account, production network traffic or live VM was modified.

Final integrated staged verification: 475 Python tests collected, 451 passed, 24 explicit opt-in skips (126.789s); separately added negative fixture-root guard passed 1/1. Core Rust 39/39; host Rust 57/58 with only the real cached-image test explicitly ignored in default discovery, then the ignored test was separately run and passed 1/1 in 24.77s along with the actual 274-case legacy Python reader oracle and six focused native owner tests. Both offline releases and strict all-targets Clippy passed without warning exceptions. The existing default ordinary-launcher real pinned-image create/grow/stale-metadata fixture and native QEMU process lifecycle fixture also passed 2/2 (113.022s), confirming the extracted common seed helper and old default process path remain functional. The independent review and single-process fixture results above complete this staged milestone. There was no production restart or default-launcher switchover: existing live ABI17/protocol13 remains unchanged. Next prerequisite for replacing the production controller is direct native FileServer/live resource ownership and its reviewed projection/approval boundaries.


## Direct approved native file mutations and one-shot rename (deployed, core ABI18; protocol 13 unchanged)

The POSIX file service now uses one native mutation coordinator against the actual existing HostShare. The Rust service accepts typed create/mknod/mkdir/unlink/rmdir/chmod and rename operations with validated relative components only, performs the existing mounted-project read/write/visibility/tree checks, opens canonical identity-pinned approved parent directory descriptors and compares exact leaf versions (and directory identity) before mutation under the same process-wide commit mutex. It uses the existing atomic leaf implementation and actual atomic OS no-replace (macOS renameatx_np with RENAME_EXCL, Linux renameat2 with RENAME_NOREPLACE; unsupported systems fail closed, never downgrade to overwriting rename). No new path authority, content projection, identity substitution or permission was added.

A native rename plan is scoped to the exact approved HostShare instance, owns both parent descriptors and initial source/destination versions, validates flags and the existing destination, and consumes itself once. Source handles flush in their original insertion order; a replaced source version is accepted only from the actual existing committed flush receipt. The existing projected inverse save-by-rename callback remains unchanged and runs outside both locks, with its exact before/staged version. Native commit revalidates the parent identities, source and destination and approved tree under the shared lock before the syscall. The existing native namespace and handle registry reconcile moved/detached paths and ctime-only versions afterward. A later host edit cannot be adopted as the old writer's base. Dynamic SkillShare remains read-only and existing before/after descriptor checks and direct I/O remain intact. POSIX production no longer runs the old Python raw mutation/path-opening/version-check loop; Python still owns projected-content and mount/UI callbacks and explicit non-POSIX/oracle paths. As before, external programs ignoring the commit lock can race a final stat/syscall; the existing projected restore may already have updated the staged source if an external edit causes a later rename rejection. No hidden or unrestricted path is added.

Staged checks: seven real NativeShare fixture tests prove raw mutations no longer use the Python raw policy/parent callbacks, same-root different NativeShare plan rejection, one-shot consumption, exact shared-lock conflict, replaced parent fails closed, readonly/filtered/traversal denies, and exact flush/projected receipt transitions. The Rust coordinator's dedicated temporary-tree tests cover stale source/destination, explicit flush receipt, parent replacement and filtered subtree races, and the actual kernel no-replace primitive. The existing focused Python corpus passed 61/61, including previous projected/raw save and stale writer behavior. Independent review accepted these boundaries. A separate real disposable cached offline ARM64 QEMU/FUSE fixture passed in 87.437 s: actual Linux mkdir/create/chmod, renameat2 NOREPLACE existing refused/absent success, unlink/rmdir, open-file rename followed by additional writing with exact host bytes, and already-open skill file read denied after disable. The fixture VM/directory were cleared; one original production QEMU remained. No actual provider/account/model calls, production writes or network traffic probes.

Final staged ABI18/protocol13 verification: 483 Python tests collected, 460 passed, 23 explicitly opt-in skips (133.876 s), with matching native core/owner/guest compiled paths and the explicitly verified cached gateway no-traffic fixture enabled. A separate added concurrency fixture also passed: native rename blocks on the existing Python-held native COMMIT_LOCK guard and rechecks the stale destination immediately after release rather than overwriting the host winner. Core Rust 46/46, host Rust 57 passed and one explicit ignored live-owner fixture; both release builds and Clippy runs with warnings denied passed offline. Independent review accepted, and the separate disposable actual FUSE test passed. The working Runtime/VM were unchanged.


Verified ABI18/protocol13 deployment (2026-12-25): previous ABI17 owner passed fresh idle preflight and revalidated immediately before stop: 12 exact terminal v1 receipt rows/types/IEEE754 bits and original journal bytes, zero monitoring, 23 actual chats idle/closed/archived, no pending approval/job/import/forward, five FUSE mounts/two worktrees, original 6 GiB QCOW2 geometry/identity, 25 metadata hashes, six expected absences, original firmware, empty skill metadata, pinned SSH and guest native ELF/hook/plugin. The cached Go artifact, existing gateway readiness booleans and Rust-owned native gateway process tree matched. A distinct private code-only recovery snapshot byte-verified the previous exact mapped ABI17 core and protocol13 owner executable; no state, credentials or VM disk was copied. Graceful verified stop released the tracked QEMU, native gateway, old owner/launcher/controller, listener, overlay and both locks; metadata/geometry and cached Go identity still matched. One normal detached offline start loaded actual mapped ABI18 with all new mutation and retained handle/console/lifecycle/Unicode/bridge symbols, and the protocol13 owner worker retained the corrected float_roundtrip feature. A read-only readiness GET briefly timed out during startup; waiting on the same launcher resolved it, with no second start. The first strict postflight after readiness passed: original 12 receipt rows/bytes and monitoring zero, same 23 chat IDs/all five mounts/two worktrees, disk identities/6 GiB capacity, 25 metadata hashes/six absences, original firmware/skills/guest native shim and SSH/policy/plugin, cached Go artifact and gateway readiness/ownership matched. Existing Paseo daemon restored using its ordinary start action, one owner listener and one Rust-owned QEMU verified. No live file writes/renames, skill modifications, real tool/model calls, traffic probe, repair, rollback or extra launch were performed for this migration.

### Direct native owner offline live VM (staged, ABI18/protocol13 unchanged)

The existing staged single-process owner can now explicitly opt into `launch.py --native-owner-fixture --offline-live`. The original stopped-only fixture remains available; normal production launch is unchanged. The same private disposable root guard, inherited exact supervisor lock, parent/session check and StateRoot exclusion are required before binding the existing authenticated loopback HTTP owner or launching any QEMU child. `owner/{live_qmp,live_store,vm_live}` adds direct typed live ownership around the existing sole VM pool and QMP Registry, not a second registry/worker/server. Both the inherited worker and direct Rust owner use one checked QEMU launch-argument builder. No new dependencies, ABI or state-pipe version bump.

The opt-in admits only explicit stored offline VMs with no actual project shares, skill projection, host bridge, SSH, gateway, or enabled pending bootstrap operation. Unsupported configured capabilities are rejected before creating a QEMU/transport. QEMU starts paused, native console socket connects, fixed QMP continue resumes, and only then is the live record published. Native owned QMP handles correlate child identity and tickets; no external PID, executable, QMP command, path or guest command is accepted. `qemu-action` supports only start/stop, `qemu-catalog` shows actual QMP Running/Paused/Stopped, and existing owner console open/output exposes bounded base64 snapshots with the exact current session token and cursor; console input remains unavailable. Readiness is still false until the full boot/attachment/service policy is consolidated. The one pool's stopped mutation admission blocks live disk/hardware/config/remove operations. On setup or shutdown failure, exact child abort/reap precedes console/transport cleanup; uncertain cleanup retains owned handle and requires supervisor recovery rather than a duplicate start. Graceful shutdown timeout retains the live owner and disk. Cross-VM lease logic is tested internally, not exposed to HTTP or attached to real agent/host busy policies yet.

Isolated pre-link verification (`runtime/native/host/tools/test_vm_live.py --real-cache`, existing explicit cached image and reviewed ARM64 guest relay only): offline strict Clippy and release, two real diskless paused QEMUs, exact stale cross-VM lease/rollback, actual separate 1 GiB ARM64 cached Ubuntu VM boot, read-only console readiness marker, graceful stop, live mutation refusal, stopped cleanup and both supervisor/owner locks released. The ordinary launcher opt-in regression then passed all 3 tests in 102.720s, including original stopped-only operations, nonfixture root rejection, and actual native single-process offline boot/status/console/stop/remove. This uses temporary fixture state only, no guest shell input, no provider/account requests or network traffic, no real project mount, and no production runtime restart. Independent review accepted the staged admission, lifecycle and resource ownership boundaries; the old production ABI18/protocol13 remains live.

Additional direct native resource groundwork is isolated (not linked or enabled in the staged owner yet): `owner/live_gateway.rs` reuses existing Gate/Broker/CachedBinary/GatewayChild and unchanged cached Go data plane; an actual local-socket synthetic disposable gateway test verified enable/disable, replacement rejection, async gate revocation on exact owned child death and clean teardown without any guest or upstream traffic. `core/src/bridge_owner.rs` extracts safe direct bounded bridge stream/slot methods; local socketpair verification 1/1 passed with fragmented framing, one-shot token claim, expiration and response/close. Neither changes current production permissions, host request preparation/filtering, Paseo policy, guest tool execution or network configuration. Both must be connected and reviewed with the real owner attachment and permission adapters before any production switch. The remaining major gaps are direct live file service/projection, host bridge/Paseo approval integration, attached native gateway/SSH/boot policy and actual harness/agent services. No parallel live owner is enabled.

Final staged combined verification: matching offline locked core and host release builds, Rust core and host tests, and both strict Clippy checks passed. The fully enabled default Python discovery collected 485 tests, 461 passed and 24 explicit opt-in skips (127.311s); the separate actual ordinary launcher opt-in 3/3 above includes the skipped real stopped and live VM fixture scenarios. Final read-only production preflight again verified exact 12 terminal journal rows including binary64 timestamps, 23 chats idle/closed/archived, five FUSE mounts/two worktrees, no pending/active/forwards, MCP registry absent, and one original production QEMU; no production restart or state mutation was made.

## Direct native raw FileServer in staged owner (not production)

Production is still the verified ABI18/state-pipe protocol13 owner. The new
same-process Rust file service is registered only for the explicit disposable
launcher mode `--native-owner-fixture --offline-live-raw-fixture`; no
production restart, ABI change, default switch or additional live owner.
The fixture mode proves the same private temporary root, inherited supervisor
lock and exact parent/session relationship; the native owner binds the single
precreated private canonical `fixture/project` directory and its device/inode.
The indexed share must match that exact identity and approved mode/filters.
Any other project path, dynamic skills, ordinary projected or mapped content,
SSH, bridge, gateway/proxy or pending enabled bootstrap is rejected before
opening a file worker or spawning QEMU. The existing normal offline-live
fixture keeps its previous no-files admission gate.

- `native/core/src/file_service.rs` and dedicated tests own the native raw
  request service: approved HostShare and directory snapshots, bounded private
  FUSE/catalog framing and node IDs, ordered per-open HandleTable and native
  OpenFile state, exact dirty-length visibility, versioned read/flush/reopen,
  existing metadata renderer, typed mutation and single-use rename plan
  using the same cooperative COMMIT mutex/atomic primitives. Reset/EOF drops
  dirty uncommitted buffers, not a save retry. Malformed/unknown mount frames
  fail closed. No Guest/HostText substitution or new identity filtering is
  implemented here; projected and dynamic skill policy stays in production's
  existing controller. The explicit supported raw scope is synthetic only.
- The staged native VM owner attaches its file worker on the private
  `files.sock` before QMP resume, using the existing single QMP/child registry.
  It never silently enables another guest transport. After confirmed child
  reap, the file worker's cloned stream is shut down, joined and closed,
  followed by console and checked transport-directory cleanup. A closed file
  channel while VM is running is reported separately, not asserted mounted.
- Guest acceptance uses one fixed owner-authenticated synthetic probe bound to
  the current console token; no caller-supplied path, shell or arbitrary
  console input. The one-use send reservation precedes actual delivery, so an
  uncertain send cannot be replayed. This probe is unavailable even in the
  ordinary offline-live fixture and is not a production tool.

Verification: core Rust 53/53 (7 new direct service tests: sparse/truncate and
private dirty size, stale writer/closed handle and mode, component-bound rename
and no-replace, filtered symlink/hardlink/private paths, malformed/oversize
requests, synthetic/projected/mapped/skill admission, fragmented socket with
catalog refresh/reset/disconnect and unknown key, worker cancellation). Host
Rust 57 passed + 1 explicit ignored; both offline locked release builds and
Clippy all-targets with denied warnings pass. Fully enabled default Python
discovery: 486 collected, 461 passed and 25 explicit opt-in skips (132.855s).
The new skip is the opt-in actual raw guest fixture.

The actual ordinary launcher with the reviewed cached ARM64 Ubuntu image,
1 GiB RAM, offline restricted network and no SSH/bridge/account/provider
operations passed the new raw-file fixture 1/1 in 75.318s. Real guest FUSE
verified mountpoint and synthetic original bytes, competing writer EBUSY and
exact retained first bytes, rename of an open stage followed by continued
write/flush, native mkdir/create/chmod/unlink/rmdir and Linux
RENAME_NOREPLACE collision and success; .env and outside sentinel unchanged,
no leaked stage files. It confirmed one Rust owner/QEMU child, exact file
transport cleanup and release of both private locks, removed fixture state
and snapshot. Independent static review accepted the admission, no replay,
framing/descriptor/mutation and child-before-worker cleanup boundaries.
Scope limitation: arbitrary same-user external file mutations can still race
cooperative commit, and synchronous host FS/Git operations may block. Windows
native and real x86_64 FUSE remain unverified; this staged raw fixture is not
a replacement for production projected/dynamic skill file service.

The previous ordinary-launcher stopped-only and offline-live (no-file)
fixtures were rerun under the final mode parser and passed 2/2 (107.779s).
All temporary test VMs were reaped; the original production QEMU PID and
its native worker parent were still the only QEMU process. No production
state access, mutation or restart was performed in this staged milestone.

### Direct native owner mock bridge and disabled gateway (staged, ABI18/protocol13 unchanged)

The ordinary launcher now supports the separate explicit `--native-owner-fixture --offline-live-resources-fixture` mode, under the same canonical private temporary fixture parent, inherited owner/supervisor lock and parent/session guard. Stopped, offline live and offline raw-only fixture modes still deny desktop pairing and unsupported resources; the default production launcher and state protocol are unchanged. This resources fixture additionally requires its one pinned synthetic raw read-write project, fixed stored credential-free SOCKS5 profile `127.0.0.1:1`, bridge configured at provisioning, no SSH and no enabled pending bootstrap operation. Any other profile or unsupported resource is rejected, never silently dropped. The direct Rust owner uses `ReviewedGatewayBinary` and the existing owner-root `cache/bin` descriptor, fixed reviewed Go source names/freshness, same `CachedBinary`, Gate, Broker and unchanged cached Go data plane; only its disabled synthetic local gateway is admitted. No enable or upstream replacement route exists. The local Go Ethernet endpoint is ready before the paused QEMU starts; the native bridge and raw file worker connect to its exact private `host.sock`/`files.sock` before QMP continue. Only QEMU and the existing Go data-plane process are native owner's direct children; no state pipe or duplicate listener/owner.

The bridge now uses the same safe direct native transport/slot methods as the existing C adapter (no ABI bump), preserving bounded stream framing, monotonic 75-second expiry and one-shot claim. In this explicit fixture only, the existing owner-authenticated `/api/project` desktop pair/revoke operation issues the same 120-second single-use code and separate current shell session; existing Host/no-Origin and `X-Lyra-Commands` desktop request checks are kept on the existing loopback owner. No Lyra scope, local production capability, real command executor, external MCP/dispatch/provider route or standing approval is available. Appended auth proof is never sent to the guest. The fixture guest peer sends only a fixed synthetic mock no-op and one unsupported MCP frame, with exact native revision/Share+Index/project inode verification before offer/claim. General console input remains unavailable. The fixed test probe is reserved once, no arbitrary command/path or model input, and synthesizes no real host execution. All other command/tool/dispatch requests fail closed. Normal child reap precedes files, bridge, gateway, console and transport cleanup. Uncertain resource cleanup stays sticky, fences the VM name from further mutation/start, retains transport evidence and requires supervisor recovery rather than pretending a repeated close succeeded.

Actual standalone native prerequisite checks: 6 mock bridge tests plus actual unmodified 75s expiry (75.34s); exact fixed native socket identity/wrong FD/symlink rejection, one-shot concurrent claims and current authentication; 315 synthetic exact old Python SOCKS parser/auth oracle cases plus cache freshness/replaced inode denial. Actual local disabled cached Go tests 2/2 include asynchronous gate revocation, sticky cleanup after injected gate lock/monitor join failure, verified child/broker reap, confirmed close idempotence. No real credentials or external traffic.

The ordinary explicit resources fixture passed actual cached offline ARM64 QEMU acceptance in 86.817s: one Rust owner directly parents the QEMU and identical cached Go child, gateway stays disabled, native bridge sees the actual private virtio peer and fixed no-op approval, separate shell session pair/revoke/replay and cross-scope/always/Origin denials; guest receives one allow, one deny and unsupported MCP denial, no real host command executes. Guest stops, both child processes are reaped, fixture state and supervisor lock release are verified. Independent scoped review accepted guard/authorization/lifecycle/wire/ABI behavior. These staged tests do not activate any real provider, network probe, production account, VM or permission change. The production ABI18/protocol13 path remains unchanged. Remaining work includes production projection/dynamic skills, live SSH/boot policy and actual Paseo agent/permission integration with the existing precise host scopes, text filters and native executor, before a genuine production one-owner cutover; no Windows or real x86_64 claim.

Final combined acceptance: original ordinary-launcher guard/stopped/offline-live/raw actual fixture modes 4/4 passed in 185.141s. Repeated strengthened resources actual fixture 1/1 passed in 86.057s, additionally comparing exact cached Go SHA bytes, confirming QEMU's fixed Ethernet socket argument (the unchanged Go listener unlinks after its single accept), live serial/files/host/broker sockets and complete private transport removal after exact child reap. The first strengthened assertion incorrectly expected the old one-shot Ethernet listener to persist; the fixture was cleanly reaped and the assertion corrected, not a runtime failure. Both final locked offline Rust release builds and Clippy runs with warnings denied passed; core 54/54, host 66/66 with four explicit ignored opt-in tests. Linked host real 75.40s expiry and disabled Go cleanup fault injection 2/2 (1.48s) passed separately. Exact 315 synthetic old Python SOCKS parser/auth oracle and cache identity/freshness 2/2 passed on the linked final source. Fully enabled Python discovery collected 487, passed 461, skipped 26 explicitly opt-in scenarios (132.565s). Final read-only production check confirmed the original ABI18/protocol13 owner, 12 exact terminal journal rows including binary64 and no monitoring, 23 idle/closed/archived chats, five FUSE mounts/two worktrees, zero pending/active/forwards, MCP registry absent. Original QEMU and cached Go process tree remained, no extra test VM or gateway process. No production restart/cutover or user-state mutation occurred.

## Direct native dynamic skill resource mount (staged, not production)

Production remains the last verified ABI18/state-pipe protocol13 owner.
The direct native owner supports the additional explicit disposable mode
`--native-owner-fixture --offline-live-skills-fixture`; no change to default,
C ABI, state-pipe protocol, ordinary project projection, network identities
or production approvals. The admitted raw synthetic project remains scoped
to the exact private fixture/project inode. The additional reserved
read-only skill key/name is added to the same immutable FUSE catalog and
single native worker (no second listener, VM or file transport). Ordinary
projected/mapped mounts are not routed through this raw-only fixture.

- `native/core/src/skill_view.rs` and `skill_fuse.rs` bind the exact private
  StateRoot/skills/.lyra-skills directory identities, owner and mode, use
  the existing raw-file name exclusion and directory/descriptor rules,
  native FUSE metadata/namespace and dynamic dirent serialization. The
  native read-only raw asset descriptor must still match its current
  single-link version and enabled registry receipt before and after each
  bounded read (including already-open descriptors); a concurrent receipt
  change discards the reply. FOPEN_DIRECT_IO prevents guest page cache
  bypass; READDIR uses a fresh live directory/registry view. Write-shaped
  operations are denied, stale handles cannot read other resources, no
  registry JSON, body or disabled bundle IDs is exposed.
- `native/host/src/skill_mount_reader.rs` uses the existing native StateRoot
  schema decoder and nonblocking shared flock over the same private
  skills directory used by the exclusive writer. Cache keys include exact
  directory/file identity, raw bytes and full size/mtime/ctime/mode stamp;
  missing registry differs from present. Every cache hit still verifies
  the registry and private roots. Supplemental existing importer main
  path checks use the pinned UCD16 category C table (736 ranges; exhaustive
  1,114,112-code-point check, zero differences). No new identity/network
  substitution. A read does not create missing registry or directories.
- `skill_fixture.rs` and the existing owner-authenticated fixed fixture
  action install precisely one compiled synthetic Markdown+binary package
  through the native import transaction and enable/disable/remove through
  the existing exact registry CAS. Only the exact generated row or empty
  registry and exact generated tree/known file versions are accepted on
  every fixture receipt, including cache hits. Unexpected IDs or files
  fail closed, and native returned trash identity is checked before
  cleaning only the generated leaves. No caller path/content/ID and no
  generic skill import endpoint. The fixture guest probe is fixed and
  one-shot, bound to current console token/boot marker; no general shell.
  Native registry disable is performed by the owner while the guest
  already has a descriptor open, using the same actual native writer.

Verification: core Rust 60/60; host 71 passed + 4 explicitly ignored;
both matching locked offline release builds and strict Clippy clean.
Fully enabled Python discovery 488 collected, 461 passed and 27 explicit
opt-in skips (132.242s). Focused native tests cover before/after mid-read
revocation with actual native writer, stale handles and fresh dynamic
list, DIRECT_IO, raw binary, cache lock contention, root/registry/file
replacement and malformed/private metadata, rejection of extra fixture
IDs/assets even on hot cache, fixed native import/enable/disable/remove
and cleanup. Independent static review accepted the integration.

Actual ordinary launcher staged skills fixture passed 1/1 in 78.382s:
one disposable 1 GiB ARM64 cached Ubuntu guest, offline/no SSH/bridge/
gateway/provider account. Both raw project and reserved managed skill
mount were available; actual guest checked exact raw Markdown and binary
bytes and read-only mutation denial, opened the asset, acknowledged ready,
then native owner committed disable. Fresh root listing hid the disabled ID
and the already-open FD could not return bytes. Native remove committed
revision 4/empty registry and exact generated trash cleanup; original
typed VM mount revision/seed bytes stayed unchanged. Auth and fixed probe
replay/command-input denials, exact QEMU/worker/transport/owner-lock
cleanup and no outside-synthetic sentinel changes verified. Previously
supported staged modes rerun 4/4 in 270.404s (stopped-only, offline
no-files, raw file, mock bridge/disabled Go gateway), all clean. The only
QEMU process left is the unchanged original production child with its
Rust worker parent; no production restart or state mutation.

Staged limits: this is a native read-only resource mount, not a production
skill activation, generic package ingestion endpoint or ordinary projected
project implementation. Revocation is per operation and cannot retract
bytes already returned. Noncooperative same-owner host mutations can
still race normal final check/use boundaries; the fixture stricter exact
generated-tree gate does not broaden real skill policy. Windows native
and actual x86_64 FUSE remain unverified. No real network/host tools,
accounts, credentials, production runtime restart or state mutation in
this milestone.

## Direct native legitimate project-path-only projection (staged, not production)

Production still uses the last verified ABI18/state-pipe protocol13 owner.
The ordinary launcher adds a separate explicit disposable mode
`--native-owner-fixture --offline-live-path-fixture`, mutually exclusive
with raw/resources/skills modes. It admits exactly one approved synthetic
project inode under the same private fixture/supervisor; one native
FUSE catalog/worker, one Rust-owned QMP child, no additional listener or
state authority. Neither projected/mapped ordinary production shares nor
ordinary dynamic skill shares are newly admitted. No production default,
C ABI or state-pipe handshake change.

- `native/core/src/project_projection.rs` is a pure Rust byte transformer
  for the one legitimate explicit absolute host project root to the
  same-name canonical `/home/ubuntu/projects/<basename>` guest mount.
  Bounded sparse longest-first literal matching implements the existing
  path byte-boundary semantics, pinned UCD16 NFC/NFD, streaming 128 KiB
  block indexes and exact partial reads. Binary NUL and invalid UTF-8
  remain raw; canonical-equivalent guest alias collisions are rejected.
  No home/temp/user/hostname/IP/MAC/device or diagnostic identity/network
  transformation or discovery, no arbitrary mapping endpoint.
- `file_projection.rs` and the native FileServer use exact pinned file
  versions for index cache/read receipts, bounded first-write seeding,
  native HostShare replace under the same cooperative COMMIT lock and
  existing one-shot rename coordinator with a verified replacement
  receipt. Inverse only restores original path occurrences with literal
  collision/context guards and exact re-projection; ambiguous edits
  fail rather than guess. New literal guest paths are not globally
  reversed. The exact file version and handle reopen/detach rules remain.
- A fixed one-shot owner-authenticated guest path probe is bound to the
  per-VM token and boot readiness, admits no caller shell/path/alias,
  and tests only the explicit synthetic fixture. Existing full production
  HostText, path visibility, approvals and other policies remain unchanged.

Verification: the repository-only Python oracle used exclusively synthetic
roots and original path-only matcher/index/restore. All 557 forward/index/
partial-read/inverse or rejection cases matched exactly, including mixed
literal references, Unicode, binary and block crossings. Exhaustive NFD
comparison of 1,112,064 Unicode scalars (13,253 nontrivial) and 4,096
canonical combining sequences had zero differences. Core Rust 69/69
including both explicit oracle tests; host 71 passed + 4 explicitly
ignored. Final locked offline release builds and strict Clippy clean.
Fully enabled default Python discovery 489 collected, 461 passed and 28
explicit opt-in skips (131.857s). Independent static review accepted the
isolated transformer and integrated file service, with no blocker; index
cache/handle aggregate resource bounds are a future production gate.

Actual ordinary launcher staged path fixture 1/1 passed in 75.933s on
one disposable cached offline ARM64 Ubuntu guest: real projected metadata
and partial read; append inverse restores host fixture bytes; save-by-
rename followed by continued write on the open staged descriptor; stale/
ambiguous mixed literal reorder denied and both source/target retained;
new literal guest and unmapped references unchanged; exact synthetic
outside sentinel/host bytes, no temporary stage leak. Auth and fixed
probe replay/command-input denials and child/transport/lock cleanup
verified. All five previous supported actual ordinary launcher modes
reran 5/5 in 354.373s (stopped-only, offline no-files, raw file, mock
bridge/disabled Go gateway, dynamic skill revocation). Exactly the same
original production QEMU and Rust worker parent remain the only QEMU.
No production state access/mutation, restart, external traffic or real
agent/account action in this milestone.

Staged limits: this is legitimate project-path-only behavior, not full
ordinary project projection or a partial production cutover. Existing
full HostText behavior stays in the current production controller. Before
ordinary owner admission decide remaining policy compatibility and enforce
aggregate cache/handle bounds; the current cache budget may admit one
oversized but individually bounded index and handle Arcs can retain evicted
indexes. Noncooperative external host filesystem mutations retain normal
final check/use races outside the cooperative lock. Actual x86_64 FUSE
and Windows native owner remain unverified.

## Staged native launcher and lifetime supervisor (not production)

Host ABI18 and owner state-pipe protocol 13 remain the live default. The
explicit disposable `--native-owner-fixture` retains Python only for the
short reviewed source snapshot/build preparation. It holds the existing
exact supervisor flock during preparation, then execs the snapshot's
native executable as `supervise-owner-fixture`. There is no persistent
Python packaging parent, Python state worker, second owner or second
listener in this mode. The same lock description is inherited and
re-validated, not released and reopened. Native admission independently
checks the canonical private fixture/data/snapshot roots, exact source
snapshot executable, lock descriptor inode/mode/owner/link count, and
existing parent/session contract before any state/listener access.

- `native/host/src/launcher_supervisor/` owns one exact direct setsid
  owner Child. The empty 0600 `.runtime-cleanup-required` marker is
  durably armed before spawn, including the launcher-death window; it
  contains no process IDs or credentials. Old normal production launcher
  behavior is not changed. The owner inherits the existing lock and a
  separate private EOF lifetime lease, validated at single-thread entry
  before Tokio or StateRoot. The HTTP accept loop selects lease EOF/error
  as the same normal shutdown path as SIGTERM/Ctrl-C, drains existing
  bounded connection work, and releases owned native VM resources.
- Native supervisor sends graceful TERM only to the exact owner leader.
  On abnormal owner exit it retains WNOWAIT proof and the direct Child's
  PID, signals only its known isolated group TERM/KILL, and verifies that
  no executing member of that group remains. The fixed bounded ps proof
  reads PID/PGID/status only; never process commands or guessed PID, broad
  signaling or signals after reap. Verified normal exit does not
  group-signal. Clean reap is followed by exact pinned private run
  snapshot deletion and parent directory sync before clearing its own
  marker. Uncertain group/marker/snapshot failures are sticky: no
  automatic retry or restart. Launcher SIGKILL leaves marker/snapshot for
  manual verification even when the cooperative owner drains on EOF.
- This is a staged lifecycle boundary, not a proof of containment of
  arbitrary detached descendants. Graceful stop remains dependent on
  owner responsiveness, under the established resource cleanup budget.
  Abrupt owner SIGKILL can skip per-resource transport destructors; the
  acceptance test records one synthetic transport inode before kill and
  removes that exact residue only after group/lock proof. No new
  automatic production transport sweep is introduced. Arbitrary external
  stdio MCP remains disabled in this direct owner: actual macOS sandbox
  permits fork descendants to leave their group/session. See
  [mcp-native-containment.md](mcp-native-containment.md) for verified
  synthetic transport/guardian behavior and explicit containment options.
  The existing production MCP/permission/Paseo behavior stays unchanged.

Verification on macOS ARM64: isolated native launcher tests 8/8 pass
plus one fixed subprocess-only ignored helper; strict offline Clippy
clean. The tests include real direct child graceful TERM, a stubborn
same-group descendant after owner crash, abrupt launcher SIGKILL and
cooperative EOF drain, exact WNOWAIT retention on injected proof error,
no retry, stale/replaced marker/lock and symlink/hardlink/noncanonical
admission denial, spawn failure, and strict group status proof. Integrated
static review accepted, no scoped blocker. Full locked offline release
builds and strict Clippy for core and host passed; core 69/69, host
79 passed + 5 explicitly ignored. Full default Python discovery 491
collected, 460 passed and 31 static opt-in skips (131.398s). The omitted
cached-Go adapter opt-in was run separately with the existing verified
cache and passed (1.043s), restoring the prior 461 enabled baseline
passes. The additional active-TERM test added after discovery is present
in the final 492-case list and was run in the actual fixture suite.
There were no unexplained test failures.

Actual ordinary launcher staged modes passed 9/9 across separate
sequential runs on disposable cached offline ARM64 Ubuntu fixtures:
stopped owner, exact owner SIGKILL with native-supervisor group proof,
launcher SIGKILL with real cooperative owner/VM/transport drain and
manual recovery marker, active VM graceful TERM, previous normal
offline boot/status/stop, raw mount, dynamic skill revocation, project-
path projection, and mock bridge/disabled cached Go gateway. They prove
the native launcher process, one native owner child, owner-exclusive
lock and duplicate launch refusal, native QEMU child, exact cleanup and
no automatic restart after launcher loss. The first three passed in
119.234s; five other modes passed in 350.853s (cached gateway deliberately
skipped without explicit cache variable); cached gateway actual mode
passed separately with the verified cache in an 87.921s invocation.
Independent reviewer accepted the guarded integrated scope. All
temporary owner roots and supervisor test roots are gone; exactly the
same original production QEMU PID and Rust worker parent remain the only
QEMU, and preexisting short transport-directory count is unchanged. No
production restart, state mutation, external traffic, credentials or
real model/tool action. No ABI or state-pipe change.

Next: keep the native supervisor as sole staged entry, complete actual
owner policy/SDK/resource contracts before any whole production owner
switch, then replace reviewed snapshot preparation with native
packaging. Do not silently relax arbitrary MCP containment, ordinary
project projection, authenticated Paseo decisions, or duplicate-writer
guards. No x86/Windows live equivalence has been proven by these tests.

## Native POSIX worker catalog and model preferences (protocol14 staged, not live)

The current source's default POSIX owner path now uses state-pipe protocol14;
ABI18 is unchanged. The last verified production process still runs ABI18 /
protocol13. No production restart/cutover or user-state mutation in this
milestone. Windows retains the existing explicit controller fallback until
a separately verified native Windows migration. The experimental direct
native owner remains restricted to its existing disposable fixture modes.

- `native/host/src/worker_catalog.rs` and `worker_catalog_rpc.rs` own the
  sole POSIX in-memory catalog and ephemeral selection receipts in the same
  inherited private owner pipe, shared by handles of the same state root.
  Exact scope (source VM, project and parent), target provider/model/server
  ID and monotonic five-minute lifetime; new scoped list retires prior IDs,
  preview cannot issue selectable IDs, owner disable revokes exact routes
  after persistence, reenable never resurrects them, worker restart clears
  receipts. 160 selectable candidate rows / first 16 SDK targets / 45,000
  byte expanded legacy entry budget / 4,096 receipt cap. Same picker order
  with pinned Unicode casefold, duplicate model rows and reported provider
  quota windows grouped once; unknown stays unknown. No quota-derived
  automatic routing, model fallback or claim of separate accounts.
- Native preference operations read exact private existing
  `disabled-models.json`, `model-guidance.json` and approved VM harness
  policy metadata, publish only the two fixed owner preference schemas
  via native exact-byte compare-and-publish, preserve existing Python
  JSON bytes/permissions and refuse generic writes to either preference.
  Guidance, stable per-VM/model SHA256 preference key, toggles, and the
  directly authenticated Paseo owner control remain unchanged externally.
- Python controller now passes only authenticated normalized SDK observations
  and current approved source checkout/logical target mount evidence to the
  Rust receipt ledger. No POSIX Python routing dict or generic writer.
  Exact source and logical mount identities checked again after SDK/manual
  I/O; current harness/model policy and target mount checked on resolve and
  before/after fresh exact SDK server/provider observation and any worktree
  setup. Existing authenticated Paseo SDK/owner approval/agent execution
  and native durable dispatch journal remain separate; no new guest endpoint
  or permission. Catalog SDK response capture bounded while reading (4 MiB
  and native normalized 16,384-row cap); existing pinned CLI explicit
  Antigravity report listing/refresh only on eligible targets, bounded
  capture and native exact report/window decoder, no cached fallback or raw
  account fields. Existing already-admitted external SDK create cannot be
  retrospectively canceled by a later racing owner toggle; final policy
  recheck is now closer to submit, not an exactly-once external claim.

Verification: exact old Python catalog synthetic oracle 80 complete catalog
cases plus 1,072 ASCII JSON budget numeric/string scalar comparisons; zero
mismatches. Native host 88/88 default passed (6 explicitly opt-in ignored,
including the separately passed catalog oracle); core 67/67 default passed
(2 previously verified opt-in projection oracles unchanged). Both matching
locked offline release builds and strict Clippy clean. Existing synthetic
Node SDK tests 68/68. Final fully enabled Python discovery 497 collected,
464 passed, 33 explicit opt-in skips (131.769s), including actual private
worker shared receipts, exact preference bytes, manual report fixture,
output overflow/timeout/no replay and mock controller fresh-server change,
owner revoke during SDK observation, target mount removal and exact pin.
Independent static review accepted the integrated protocol14 authority and
wire boundaries without blockers.

Ordinary launcher opt-in acceptance 2/2 passed in 160.310s: actual one
isolated offline cached ARM64 Ubuntu guest with one approved synthetic
read-only project and fixed synthetic SDK script in a disposable source
copy (no production SDK modification). Real guest virtio listing returned
compact quota groups; authenticated desktop preview exact quota and owner
preference key; disable invalidated old token and fresh list excluded it;
reenable/new exact token still required owner approval, deliberately denied
through existing authenticated pending route. The fixed mock saw only
catalog observations, never create/model/real account action; exact zero
jobs/monitoring, absent jobs.json, unchanged synthetic sentinel. Separate
ordinary launcher authenticated preference test verified exact bytes and
persistence across disposable restart, denied unauthenticated toggle, and
native source snapshot included. Initial fixture assertion incorrectly
expected even the normal empty dispatcher lock directory to be absent;
corrected to exact no jobs/monitoring and absent jobs.json, then reran both.
The original production QEMU and native worker remained the only QEMU after
all temporary fixture cleanup. No downloads, real provider/model/account
calls, external traffic or production activation performed.

### Protocol14 / ABI18 supervised production deployment verified

After explicit standing restart authorization, the separate code-only
protocol13/ABI18 rollback snapshot and fresh readiness gate completed before
one graceful stop and one normal detached offline start. New verified
launcher/controller/native state worker/QEMU PIDs 71518/71525/71726/71835.
The original owner tree exited, locks released, one new listener on the
existing local port and exact Rust-owned QEMU restored. ABI18 unchanged;
actual mapped state-worker hello reports protocol14 and the new binary hash
is distinct from the rollback's protocol13 binary. Exact staged native
catalog/adapter source hashes and existing ABI18 handle/mutation/console/
lifecycle exports verified. No experimental native owner activation.

Fresh strict pre/postflight: 23 exact idle/closed/archived chat IDs; 12 exact
terminal journal rows including binary64 and original journal bytes, no
monitoring; zero pending/active/forwards/imports; 25 exact metadata hashes
and six absences including real model preference/guidance fingerprints,
MCP registry still absent; exact preference schemas and authenticated
read-only guidance API matched file bytes/text without printing content.
No models/catalog/usage refresh or selectable tickets were requested in
production; there is no separate existing read-only disabled-model owner
API (its schema and bytes verified directly, native writer/reader exercised
in disposable acceptance). Same five FUSE mounts/two worktrees, empty
managed skill registry and package metadata, original 6GiB disk geometry,
pinned SSH/firmware and guest native dispatch code/hook/manifest hashes.
Existing cached Go executable, native gateway ownership and unchanged
readiness booleans confirmed with no network/traffic probe. Already installed
Paseo restored via existing normal daemon start after VM boot; guest policy
and running dispatch plugin verified. No real model/task/tool/forward/skill
invocations, state repair or additional restart. The staged direct owner
bundle and ordinary projected-content compatibility remain separate work.

## Staged prebuilt native owner release bundle (no Python runtime)

The production default remains ABI18/state-pipe protocol 14, with its
existing controller and Paseo decisions. The new explicit native
`launch-owner-bundle-fixture` command starts the same disposable native
owner modes without running Python or a compiler on the host runtime
path. There is no automatic transition to that command or fallback from
a missing/corrupt bundle to the previous Python-prepared fixture.

- `native/host/src/release_bundle/` builds and verifies the exact
  per-platform release tree. It admits the reviewed current host
  executable, the eight fixed prebuilt UI assets/licenses, matching-guest
  static relay and dispatch ELFs, the generated relay receipt, and
  optionally the fixed cached Go executable plus its three explicitly
  reviewed freshness-source files. No whole source checkout, Python
  server, Cargo source/target tree, credentials, VM image/disk, metadata,
  projects or provider account is copied. Existing installed QEMU and
  the explicitly prepared fixture image cache are still prerequisites.
  The manifest contains only fixed relative paths, modes, sizes, SHA256,
  timestamps, platform and role information. It is written last to a
  new private directory, after descriptor-bound nofollow reads and
  exclusive writes/fsync. Extra files, symlinks, hardlinks, special
  modes, wrong target, missing/stale assets and malformed metadata fail
  closed. The trusted manifest SHA256 comes separately from the verified
  build step; recomputing a pin from an untrusted release is not trust.
  The trusted current native launcher bytes must also match the host
  binary in the package, preventing an old/mismatched release launch.
- Native gzip/base64 receipt uses the installed system zlib ABI. Actual
  ARM64 and x86_64 relay compressed receipt bytes match the existing
  Python 3.14 gzip.compress(level=9,mtime=0) output exactly on this Mac;
  the verifier uses bounded strict base64/header/CRC/size, exact deflate
  input consumption and comparison to the approved raw ELF. Fresh
  offline pinned static relay cross-build hashes match both preserved
  reviewed relay assets, ARM64 dispatch SHA256 matches the already
  reviewed installed shim (fb8cf46f...). Both guest architectures were
  header/static verified; no x86 physical VM or Windows host test.
  No new Cargo dependency or dependency download was introduced; absent
  system zlib/installed offline toolchain/cache fails rather than fetches.
- `build-owner-bundle` / `verify-owner-bundle` are explicit native
  build-time commands. The convenience script
  `native/host/tools/build_owner_bundle.py` prepares only the fixed
  artifact inputs from a supplied current offline-built host and
  installed, pinned guest toolchain/cache. It runs only at build time.
  The native runtime verifies the supplied pin and fixture root before
  creating any state/lock, acquires the exact native supervisor flock,
  materializes the verified bytes into a fresh pinned private run, and
  creates the same three fixed private `vms/cache/dispatcher` subdirs
  previously made by Python preparation. In resource mode only, it
  admits the one manifest-bound cached Go file into the checked
  disposable cache; existing wrong or linked files are never replaced.
  Gateway-free package resource requests reject before any state files.
- Native exec preserves its own PID and exact flock into the verified
  snapshot supervisor, then launches one exact native owner child.
  Supervisor and owner re-check the bundle pin and current executable;
  the owner does so before StateRoot. The existing private lifetime
  lease, exact group/marker proof, owner/Origin/auth/lock policy and
  checked snapshot teardown remain. The test harness itself may be
  Python outside the runtime tree; fixed guest acceptance probes remain
  separate. The host runtime tree contains no Python server/source or
  compiler. An interruption before materialization/exec completes cannot
  start an owner; an incomplete private run is not reused or silently
  swept. Active launcher SIGKILL still intentionally leaves the exact
  recovery marker/snapshot for manual proof.

Build/run usage (explicit disposable owner only, never production root):

```sh
export CARGO_NET_OFFLINE=true RUSTUP_AUTO_INSTALL=0
cargo build --manifest-path native/host/Cargo.toml --release --locked --offline --target-dir native/target
launcher="$PWD/native/target/release/lyra-runtime"
bundle_parent="$(cd "$(mktemp -d "${TMPDIR%/}/lyra-native-owner-bundle-XXXXXX")" && pwd -P)"
pin="$(python3 -B native/host/tools/build_owner_bundle.py --host-bin "$launcher" --output "$bundle_parent/bundle")"
"$launcher" verify-owner-bundle "$bundle_parent/bundle" "$pin"
fixture="$(cd "$(mktemp -d "${TMPDIR%/}/lyra-native-owner-fixture-XXXXXX")" && pwd -P)"
mkdir -m 700 "$fixture/state"
export LYRA_NATIVE_OWNER_FIXTURE_ROOT="$fixture" LYRA_DATA_DIR="$fixture/state"
"$launcher" launch-owner-bundle-fixture "$bundle_parent/bundle" "$pin" "$LYRA_DATA_DIR" 0
```

Use the same trusted host executable that produced the pinned bundle;
an explicit reviewed `--gateway-cache <directory>` build option is
needed for the isolated resources mode. The copied image cache and exact
synthetic project/skills setup required for live fixtures remain the
test harness's explicit prerequisite; the bundle does not supply or
download any images. The fixture launch arguments optionally select one
of the previous five offline modes. This is not a general production
launcher, agent harness install or automatic update command.

Verification on macOS ARM64: final default Rust core 67 passed + 2
explicit ignored oracle cases, both oracle runs separately passed
(557 path-only cases; 1,112,064 Unicode NFD scalars and 4,096 sequences).
Native host 93 passed + 7 explicitly ignored; previous catalog oracle
separately passed. Isolated native bundle five synthetic tests passed
(including cache-no-overwrite and symlink refusal), explicit actual
both-architecture ELF/gzip oracle 1/1 passed. Strict locked offline
release and Clippy core/host and independent static integrated review
passed. Full enabled Python discovery 499 collected, 464 passed, 35
explicit opt-in skips (132.547s), no regressions.

Actual prebuilt bundle ordinary native launch 11/11 passed in 300.706s:
seven tamper/wrong pin/missing/links/interrupted/stale-host variants and
nonfixture guard reject before state/listener, plus all nine prior
disposable owner modes including active TERM, actual launcher and owner
SIGKILL cleanup, offline boot/status/stop, raw, projected path, dynamic
skills, and mock bridge with the disabled exact cached Go resource.
Initial actual native startup caught the missing fixed private state
directory preparation previously done by Python; exact fixed native
replacement was added and the complete 11-case rerun passed. Actual
gateway-free bundle tests 2/2 (3.405s): stopped-owner create/share/resize/
remove works and resources mode without Go is denied before state. The
older explicitly staged Python-prepared stopped-owner route still
passes (1/1, 33.208s); it remains separate, not a native bundle fallback.
All test package/root/scratch directories cleaned. The exact original
production QEMU and Rust worker parent are the only QEMU still running;
no production restart/state mutation, real network/tool/model action,
external dependency download, installation or deployment.

Staged limits: this releases the Python preparation dependency for
these guarded owner fixture modes, not the current whole production
controller. Ordinary project policy, actual authenticated Paseo SDK
operations, real host Shell/external MCP and remaining native owner
parity gates still precede any production owner cutover. No arbitrary
detached MCP process containment promise, no broader permissions, no
provider identity/network behavior change.

## Native desktop pairing/session authority (protocol15 staged, not live)

Current source's ordinary POSIX Runtime uses private state-pipe protocol15;
ABI18 unchanged. Last verified production remains ABI18/protocol14. No
production action, pairing, restart or state mutation in this milestone.
The ordinary Python controller continues to own the existing HTTP listener,
trusted browser/owner admission, approval-specific operation checks and
Paseo execution; no extra listener, scope or guest-facing API. Windows
retains the explicit previous controller behavior until verified natively.

- `native/host/src/desktop_authority.rs` owns exact loopback Host/Origin
  gate, existing browser + owner checks, one-shot 24-hex 120s monotonic
  pairing codes and independent 64-hex shell/Lyra paired sessions. Owner
  pairing rotation/revoke clears paired session/code only, preserving the
  separate runtime-local Lyra capability. Exact pair/pair-lyra and owner
  pair/revoke body shapes, constant-time fixed secret comparison, expiry,
  scope mismatch and entropy/collision fail closed. No durable token body
  or secret Debug/Serialize; secret responses exist only at the existing
  code/session boundary and fixed private local capability publication.
- `desktop_session_rpc.rs` binds a distinct manager per existing Runtime
  root handle to its actual listener port and existing browser/owner
  credentials (desktop state is not shared across other handles of the
  same state root). The Python adapter sends actual HTTP request context
  and current credential for independent native gate/scope/4KiB-versus-
  128KiB body classification, under the existing Runtime lock at short
  approval claims. Malformed impossible public token format/length returns
  original 403/small body without oversized private RPC. No POSIX Python
  session/code/local-key authority or fallback. Existing longer admitted
  operations keep their current authorization semantics without holding
  a native auth lock during SDK/tool execution.
- Native fixed path publication only Darwin:8765 writes exact existing
  private capability file bytes/mode without returning its key to Python
  or allowing generic pipe read/write/revoke. Startup publication and
  receipt mark serialize before serving. Shutdown/handle close/normal EOF
  invalidate in-process credentials then conditionally compare-unlink only
  the same current checked key+port and exact private bytes; a replacement
  manager's key cannot be deleted by the old manager. A force-abort or
  transport failure may leave stale bytes, whose key has no authority in
  a new worker. Unsafe/replaced private file cleanup remains best-effort
  and cannot interrupt remaining verified VM shutdown. Existing descriptor
  pinned private file and owner lock semantics preserved.
- The staged native resources fixture now uses the same manager with its
  actual listener gate and typed owner/desktop permit for the same shell-
  only short claim; still no Lyra grant, local capability publication,
  arbitrary executor, provider account or experimental production-owner
  activation. Existing authenticated Paseo operation and approval scopes
  remain unchanged.

Verification: 7/7 isolated synthetic mock-clock/entropy/session tests
including exact 120s boundary and concurrent pair/claim/revoke; 3 integrated
native RPC authority/publication tests and existing staged shell fixture
pairing test. Full Rust host 103 passed + 7 explicitly ignored; core 67
passed + 2 previously verified opt-in projection oracles unchanged. Both
matching locked offline release builds/strict Clippy clean. Existing
synthetic SDK and plugin tests 76/76; focused Python owner/approval/extension/
catalog/raw-state tests 20/20; actual private worker synthetic session tests
5/5 including shared root distinct handles, fixed publication CAS, exact
normal EOF cleanup, force-abort stale-file invalid in replacement, malformed
and wrong origin/token handling; no real user credential read or pairing.
Full enabled Python discovery 505 collected, 469 passed, 36 explicit opt-in
skips (134.838s). Independent static review accepted the integrated authority
and final cleanup/parity changes without blockers.

Actual ordinary launcher/staged isolated acceptance 4/4 in 305.976s: new
native shell/Lyra owner-only pairing/rotation/revoke/restart at a temporary
listener; previous catalog preference restart; actual offline ARM64 native
catalog fixed mock SDK guest listing and exact owner pending approval denial
(no model/agent action); real staged native shell-only resources guest
bridge approval fixture and disabled Go gateway, using the shared manager.
Final ordinary launcher auth/restart reran 1/1 in 55.010s with explicit
8192-character malformed token HTTP rejection. The synthetic direct worker
Mac:8765 capability test publishes only into its own private temporary
state directory with no actual listener. Exactly the already verified live
production QEMU71835/native worker71726 remain; no extra test VM, production
restart, real pairing, tool/model/account action, external traffic or
state repair. The direct native ordinary-owner management parity and bundle
work remain separate.

### Protocol15/ABI18 production rollout (verified)

One supervised normal restart completed under the owner's standing
authorization after independent review and the full staged regression.
Fresh preflight and repeated immediately-before-stop check both verified
all 23 actual chat IDs idle/closed/archived, exact 12 terminal journal
rows including binary64 and unchanged journal bytes, no pending approvals,
active jobs, forwards or imports. Existing 25 metadata hashes and 6
absences, exact model preference/guidance schema and hashes, 6GiB QCOW2
identity/geometry, firmware, 5 FUSE mounts, 2 worktrees, skills/registry,
pinned SSH, native guest shim/hook/manifest and cached Go executable/native
gateway state matched the previous verified production baseline.

A separate private code-only protocol14/ABI18 rollback snapshot and
verified script were preserved; no credentials, disks or state copied into
that snapshot. The old owner remained alive for authenticated graceful VM
stop, then its launcher exited, all old children/listener/disk holders
released, both supervisor/owner locks were available and the original
fixed desktop capability file was absent. One normal detached offline
launcher was started, with no retry. Exact mapped owner handshake
protocol15 and ABI18 exports were verified from the actual process, as
were the current staged native desktop authority source and native binary.
Fresh launcher/controller/state-worker/QEMU PIDs 83937/83945/84148/84252;
exactly one local listener, Rust-owned QEMU and native gateway/Go child
under the expected process group. Previously installed Paseo daemon was
restored via its existing normal API; guest policy and native dispatch
plugin running.

The new fixed runtime-local desktop capability was checked as private,
regular owner-owned mode 0600, nlink1, bounded exact key/port schema for
Darwin:8765 and changed key fingerprint. Authenticated read-only native
scope poll and existing guidance returned the expected values, without
printing/copying the capability body or raw logs, creating a pairing code,
pairing, or revoking. Exact metadata, disk, journal, chat IDs, readiness,
mounts, worktrees, policies, skills and guest code matched before/after.
No real model/catalog/provider/SDK call, command/tool/skill action, port
forward or external traffic probe. No experimental direct owner switch;
the previous protocol14 rollback remains separately available.

## Staged direct owner mount admission and real management catalog

Production remains the strictly verified protocol15/ABI18 owner. The new
staged modules `owner/mount_plan/` and `owner/management_view/` are now
in the native executable/source package. The default launcher is unchanged;
no live restart or pipe/core interface version bump.

The direct stopped admission now captures the exact full RegisteredVm
CAS, pinned approved project index and assigned worktree registry;
validates all assigned checkout identities before skipping a revoked
logical base; inherits exact original mode/filters, order and reserved
skill entry; rejects aggregate >128 and duplicate/casefold collisions.
The receipt is revalidated before the VM launches and again after the
actual paused QEMU/resources are attached, before resume, using the
original VM directory/share revision (no second live disk open).
Actual eligible worktree attachments and ordinary full content policy
remain explicit unsupported errors in the restricted direct modes;
nothing is silently omitted, mounted raw or substituted with path-only
projection. The separate dynamic planner checks a healthy resource,
verified exact logical base, unchanged existing attached rows, and
proposes only one current approved checkout; no FUSE or SSH effect.

Actual LiveVm generations now retain their receipt and BootTracker.
Real serial boot evidence, required/optional authorized mount ACKs,
file/console/bridge status, distinct reserved skills readiness and
owned numeric process sampling feed the existing catalog/session
shape. Existing Registry holds exclusive exact unreaped Child through
bounded fixed ps sampling; no caller-supplied PID or process discovery.
Fresh saved mount/registry checks are tied to the same actual owner
generation. Observed stale authority clears verified mounts and
skills readiness with a sticky error until new generation; restoring
the metadata cannot re-certify a previous ACK. Independent real boot
readiness is retained. This is observation, not dynamic FUSE revocation.
The previous fixture region/network summary semantics remain restricted
and never imply actual live SSH/bootstrap/proxy readiness.

Verification:
- 6 native mount-plan tests over actual synthetic private project and
  worktree directories (including one-addition dynamic plan, unrelated
  approval, revoked logical base, replaced checkout, exact filters,
  key/name/reserved/cap bounds); 4 native management view tests using
  private Unix serial markers and a known synthetic Child; explicit
  differential old Python mount restore/catalog oracle 1/1.
- Full Rust host 113 passed + 8 ignored (including the separately
  passed old Python mount oracle); core 67 passed + 2 previously
  verified explicit path/Unicode oracle opt-ins. Matching locked
  offline releases and strict host/core Clippy passed. Independent
  static review accepted integration, including held Registry child
  and mount generation checks.
- Full enabled Python discovery 505 collected, 469 passed, 36
  established explicit opt-in skips (137.707s). Actual native prebuilt
  bundle ordinary opt-in acceptance 11/11 applicable (302.683s;
  separate gateway-free-only guard skipped because this bundle included
  reviewed Go). All previous stopped, offline, raw, projected-path,
  reserved-skill, disabled gateway/mock-bridge, TERM/SIGKILL, ownership
  conflict, tamper/missing/link/wrong-pin and cleanup modes passed.
  Actual raw ARM64 guest now validates ready/verified project session,
  positive owned-QEMU RSS and numeric CPU, and deliberately altered
  private disposable saved mount revision suppresses verified/mounted
  with sticky error even after exact restoration. Reserved skill + raw
  project actual two mounts prove separate skills ACK/ready and package
  revocation leaves ordinary mounted state valid; actual offline boot
  ready/usage checked as well. No real user project or credentials.
- No production VM, provider, agent, real tool, traffic or state change.
  Original production QEMU PID84252/worker84148 remains the sole QEMU
  after actual fixture suite and full default regressions. Temporary
  fixture packages and VMs were removed by exact test teardown.

See `native-vm-owner-parity.md` for current route-level parity and the
next local-only SSH/pinned bootstrap readiness boundary. Default
production cutover still needs exact ordinary content policy, live
resource/bootstrap behavior and the established Paseo-facing authority
rather than another Python owner.

## Staged native fixed synthetic shell broker (not production)

Verified production remains ABI18/protocol15, with the original Python
controller and native state worker. This milestone registers only the
explicit disposable native bundle mode `offline-live-fixed-shell-fixture`.
It is intentionally unavailable through the legacy source fixture or
ordinary production launch. No ABI or state-pipe bump, no new guest
mechanism, no new permission or actual general host shell/MCP/dispatch.

- Optional trusted Mac native bundle asset `native/lyra-shell-host`
  is the previously built reviewed sandbox broker. An explicit
  `--shell-fixture` build/verify flag requires the reviewed gateway
  fixture asset and Darwin target. The optional manifest member is
  omitted for old bundles, with exact prior layout when disabled.
  Verified external manifest pin, whole bundle and both actual host and
  broker digests are checked before ownership; fixed broker independently
  pins the exact private runtime asset descriptor, inode/mode/content.
  No fallback binary, install or runtime build. Mode requires the
  guarded private fixture and already approved synthetic `project`.
- One retained `FixedBroker` Arc per native fixture owner; exact
  already approved read-write project key, native StateRoot/index/mount
  revision/inode and current Shell-scoped desktop session are rechecked
  at the short native one-shot Bridge claim. Fixed desktop answer
  extracts only the scoped auth and bridge handle under the existing
  short owner mutex, releases it before bounded broker execution and
  rechecks the current native session at claim. Long execution holds
  neither owner nor approval/session lock. No selectable commands,
  arguments, paths or additional tools; no always-grant.
- Fixed harmless shell builtin prints one constant and creates the
  exact synthetic witness only if absent, mode 0600/no-clobber. Uses
  existing native shell-host version1 framed private Unix socket, exact
  prompt binding and Basic `yes` only; no tools/install grant, arbitrary
  environment, real HOME or account credentials. Broker receives only
  synthetic approved project; scope and pinned binary rechecked before
  spawn and Basic answer, witness exact bytes/mode/identity after. Only
  known constant stdout returned; unexpected output/diagnostics denied
  rather than delivered unfiltered. No identity or network transform or
  ordinary HostText policy changes.
- A singleton active guard serializes broker execution; native Bridge
  one-shot slot is consumed exactly once, stale/revoked/denied requests
  cannot execute and an ambiguous lost receipt is never retried.
  Read/frame/output and execution bounded. On QEMU teardown native
  bridge closes, joins its reader and waits for active broker cleanup.
  A broker success is accepted only after normal successful broker exit
  and verified exact private socket and parent absent. Fresh direct
  Child waitability is necessary before TERM/KILL; unknown wait
  ownership is never a reason to signal/retry. Abnormal or uncertain
  cleanup poisons retained broker, closes the bridge, blocks all further
  claims/VM starts and yields failed owner cleanup.
- The existing supervisor has durable marker armed before owner
  launch. In this fixed mode, any abnormal owner exit (including
  abrupt death after a real fixed dispatch receipt) retains the marker
  and snapshot even after exact owner process-group cleanup, because
  the inherited shell broker owns a separate command process group.
  No guessed detached PID or process-group sweep, marker deletion or
  automatic retry. General broker after-reap/group lifetime limitations
  remain inherited, so this is not a production general shell
  containment claim or permission to expose arbitrary commands.

Verification: full Rust host 116 pass + 11 explicit ignored (included
the new optional bundle pin and durable marker tests); separate fixed
shell frame/actual Basic broker/revoke/lost response/forced broker death
4/4 (includes one already counted normal unit). Core 67 pass + 2
previously verified opt-in projection oracles. Matching locked offline
host/core release and strict Clippy clean; existing Node synthetic
SDK/plugin 76/76. Complete enabled artifact Python discovery was
508 collected, 468 pass/40 skips in 136.239s, with one additional
already-cached Go adapter test requiring its explicit cache env; that
same no-traffic test then passed separately 1/1 in 0.496s (effective
469 verified/39 established opt-in skips across both runs).
Independent static review accepted the integrated explicit mode,
including waitability/cancel/recovery fence, without blockers.

Real prebuilt native bundle on offline ARM64: 4/4 in 123.939s (missing
shell asset/wrong pin/tamper/safe file layout guards, actual guest deny
without witness, stale/revoked approval and exact approved one-time
shell witness, later approved no-clobber denial, normal broker/VM
cleanup, plus actual owner SIGKILL after the guest fixed result and host
witness). Abnormal owner group reaped and locks released; retained exact
marker/snapshot, refused duplicate start and unchanged witness. Actual
previous bundle modes 9/9 in 299.973s: stopped create/resize/remove,
offline guest boot, raw FUSE, path projection, dynamic skill revocation,
disabled gateway/mock bridge and supervisor TERM/owner SIGKILL/launcher
SIGKILL. No real user project, real model/account/SDK/tool, forwarding or
external traffic. Temporary package/fixture tests cleaned only their own
known disposable resources. Strict read-only production postflight
confirmed the original launcher/controller/worker/QEMU
83937/83945/84148/84252, same exact 23 idle/closed/archived chats, 12
terminal journal rows including binary64 and unchanged bytes, 25
metadata fingerprints+6 absences, model preferences, private desktop
capability fingerprint, 6GiB geometry, 5 mounts, 2 worktrees,
skills/pinned SSH/guest dispatch/Paseo and cached gateway readiness.
No production restart, new pairing or default native owner activation.

Remaining native owner gate: ordinary full content policy, live
approved resource/bootstrap behavior (SSH prerequisite remains separate),
general shell/MCP command containment/output parity, and established
Paseo authority/agent effects. No shortcut through fixed witness mode.

## Staged direct native bundle local-only SSH/bootstrap

Production remains the strictly verified protocol15/ABI18 controller and
native state worker. No production cutover/restart or ABI/pipe bump.
New explicit verified prebuilt bundle mode
`offline-live-ssh-fixture` (no legacy source preparation fallback) is
restricted to the private disposable owner, actual offline VM with
existing restricted slirp+saved localhost SSH forwarding, no project
mounts/bridge/gateway/region effects or arbitrary SSH/guest command.

- The exact existing StateRoot SSH/public/config signature, private
  fixed directory and six file descriptors/identities are bound to
  the saved VM record and one sole Registry child. No client private key
  bytes are read/copied by the readiness adapter. Only the fixed
  foreground local OpenSSH process consumes that private key. Literal
  localhost destination, strict host key, no user/global config, agent
  forwarding, proxy, control master, background session or other
  command; success and exact trimmed Linux from fixed uname -s is the
  readiness result. Separate bounded output pipes, 12s timeout, no raw
  stdout/stderr/keys exposed. Owner-authenticated existing
  qemu-ssh-info runs that check only for verify=true while running.
- The same actual private serial socket/inode is attached to one
  generation while QEMU remains paused, with exact mount/identity
  receipt revalidation before resume. Native vm_lifecycle::execute
  fixed SSH-only bootstrap uses existing nonce, zlib+base64 transfer,
  typed ACK/cursor/deadline, observed host-pin publication, native
  forward/SSH marker and pending hardware CAS effects. No generic
  terminal input, shell/bridge, region or mount effect is admitted.
- After bootstrap success or exact partial durable effects, the owner
  reconciles unchanged original saved VM directory, mount/revision,
  raw image/network/bridge, unchanged port, actual expected SSH
  signature and exact forward/SSH/hardware-only completion receipts
  into the one cached VmPool/LiveVm mount record. No live qemu-img
  geometry probe, arbitrary reload-and-accept state or second writer.
  Unaccounted state change performs exact QEMU cleanup then fences
  the owner; never retries or silently restores prior authority.
- Foreground fixed SSH child remains inside existing anchored owner
  group. Uncertain wait/kill ownership immediately retains exact
  Child in sticky process poison/quarantine with no repeat probe or
  signal, blocks replacement before QEMU allocation, exits owner
  nonzero and leaves supervisor marker/snapshot on abnormal SSH
  fixture exit. No guessed PID or process-group sweep.

Verification:
- Isolated native 6 normal tests and one explicit actual ECHILD
  injection in separate synthetic process: exact StateRoot identity,
  fixed args and changed/restored public pin/client identity refusal,
  timeout/flood/reap, Python zlib bytes, failed-kill one wait/one kill,
  own synthetic child externally reaped to induce ECHILD with one
  wait/zero cleanup, sticky quarantine and replacement denial.
  All passed with strict Clippy and offline actual test release.
- Actual isolated ARM64 fixture: deliberate wrong synthetic host pin
  observed exact OpenSSH changed-host rejection; actual fixed console
  bootstrap then established its correct pin, forward/SSH marker and
  pending commits, real uname readiness; other exact QMP handle, repeat
  bootstrap, changed/restored private pin and stale generation denied.
  Temporary VM, exact owned children and owner/supervisor locks cleaned.
- Integrated native host full 122 pass + 12 explicit ignored; one
  additional focused sparse synthetic partial-reconciliation test
  separately passed (123 verified normal total), plus explicit
  ECHILD quarantine proof separately passed. That test verifies
  forward-marker-only failure retains pending, old/new exact pin,
  marker removal before pending CAS, and rejects even matching
  unauthorized changed memory/network bytes. Core 67 pass + 2
  previously verified explicit oracles; matching locked offline
  releases and final strict host/core Clippy passed. Independent static
  review accepted exact integrated scope and cleanup.
- Real trusted native prebuilt bundle new SSH mode 1/1 in 60.037s:
  ordinary create without SSH then stopped enable, actual native
  pending bootstrap and local restricted hostfwd, fixed uname verified,
  forward/SSH/pending commits reconciled, actual catalog/usage,
  unsupported projects/bridge/proxy/console/extra command denied,
  changed/restored disposable pin invalidates old generation, exact
  stop/remove/owner cleanup. Previous modes 14/14 applicable in
  422.775s (one gateway-free-only guard explicitly skipped because
  this verified package included reviewed gateway/shell assets).
  Previous fixed shell normal/death fence, raw/path/skills/resources,
  stopped and supervisor TERM/SIGKILL retained exact behavior.
- Full enabled Python discovery 509 collected, 469 passed, 40
  established opt-in skips (138.121s), with explicit approved cached
  Go test environment. Original production QEMU84252/native worker
  84148 remains sole QEMU after all isolated/full tests. No real user
  key, project, account, model, provider traffic, production action,
  or additional permission broadening.

See native-vm-owner-parity.md for remaining direct ordinary VM mount/
content, combined resources/live gateway/region and established Paseo
authority gates. Native-only staged launcher is not the production
replacement yet.

## Staged direct native dynamic RAW worktree mount (not production)

Verified production remains ABI18/protocol15, the original Python
controller plus native state worker. Explicit
`offline-live-dynamic-worktree-fixture` is trusted native prebuilt
bundle-only. No production-root admission, ABI/state-pipe bump, ordinary
HostText projection replacement, identity change or guest-facing mount
authority. Existing bundle manifest format and old modes remain unchanged.

- The synthetic private `fixture/project` is admitted only after exact
  compiled regular working files and committed Git tree/blob contents
  verify, with pinned private project and .git directory. One shared
  base, five tiny known files (including dedicated shared-file proof),
  no actual user repo or arbitrary checkout/path/commit. Existing
  native Git creation primitive receives the exact expected compiled
  HEAD, checked before worktree creation; its prior fixed local Git,
  no hooks/filters/network and protected destination rules remain.
  The owner reserves a single checkout attempt before Git/registry
  effect; no replay after failure, uncertain unregistered orphan or
  assigned row remains unexposed for manual synthetic fixture recovery.
- `dynamic_mount` retains the exact same StateRoot/VmStore,
  LaunchMountPlan VM identity/saved base/share revision, fixture/root
  and existing owner-pinned private QEMU rule transport directory.
  Current exact Registry-owned live terminal generation and BootTracker
  actual ready/configured base mount ACK required, with owner-authenticated
  fixed probe/attach/revoke operations. No key/path/commit/VM ACK or
  generation chosen by the guest or operation caller; checkout identity
  comes from one existing typed native Git result and assigned registry
  row for the current VM. Native MountReceipt.prepare_dynamic inherits
  precisely original logical base mode/filters and rejects another VM's
  checkout, wrong/unverified base, occupied key/name/identity, missing or
  replaced checkout and cap/reserved collisions. Retained exact registry
  receipt and current vector revalidated before one consume/append;
  short shared fixture registry gate serializes publication versus other
  VM current-authority snapshots, never socket I/O or prolonged Git work.
- `file_service/dynamic_raw` uses existing HostShare/Mount, Namespace,
  HandleTable and same global commit/mutation primitives. Actual
  Registry pre-spawn admission has the prepared scoped raw adapter;
  one retained worker per generation. Add-only guest catalog refresh
  reveals only newly attached authorized checkout, never other saved
  rows; base/node/open handle identities remain intact. Catalog mutex is
  not held across guest wire read/write. Current attached authority
  before/after each packet/catalog operation and management observation;
  stale request or receipt cannot re-plan/replay or remap an existing
  key. Unrelated authorized registry entries remain unattached. This
  conservative per-operation registry check is a staged fixture path,
  not a production performance claim.
- Exact owner-authorized fixed revoke CAS clears only that current
  synthetic checkout's VM assignment; worker becomes sticky closed,
  resets dirty handles without flush and never reopens this generation.
  Current owner manager suppresses old mount ACK even after saved
  bytes are restored. An already-admitted operation can finish around
  concurrent noncooperative revocation; no atomic revocation-at-socket
  guarantee or rollback of already committed external writes.
  **Whole-channel limitation:** revocation currently closes the entire
  VM's private virtio file channel, including that VM's base mount.
  Other VM channels remain healthy. A blocked Linux FUSE syscall may
  hang after virtio transport closure rather than immediately returning
  EIO (observed during actual development). The final synthetic bounded
  guest fsync observer can be denied or blocked, never report successful
  post-revoke flush; the owner worker closure plus unchanged physical
  dirty bytes after exact teardown is the authority proof. Literal
  fixed post-revoke receipt is sent to the already-running synthetic
  probe only after CAS/channel close. Production needs per-mount revoke
  and timely guest error/unmount handling without losing other valid
  mounts/handles; do not activate this whole-channel fixture as general
  worktree/ordinary projection parity.

Verification:
- Core focused dynamic raw wire tests 3/3: additive catalog and existing
  handles, readonly/filtered scope, no projected/mapped/skill substitution,
  stale receipt/collision/limit/duplicate rejection, revoke dirty discard.
  Native host focused actual temporary local Git and two synthetic VM
  records 2/2 (plus existing planning test): same base, different
  assigned worktrees/modes and no cross-VM row exposure, exact commit
  receipt rejection after registry change, actual native write/read
  divergence, revoke/replace fail closed. No guest or real repo/network.
  Final native regression host 126 pass + 12 ignored; core
  70 pass + 2 previously verified opt-in projection oracles. One prior
  parallel synthetic supervisor unit transient failed to immediately
  reacquire a lock (WouldBlock after child stop); clean process/temp
  inventory, exact focused unit and complete native rerun then passed.
  No supervisor code or assertion changed to accommodate that transient.
  Compiled fixed console probe length regression passed 1/1; strict
  locked offline host/core Clippy and matching Release builds passed,
  existing Node synthetic SDK/plugin 76/76. Independent integrated and
  narrow final review accepted without blockers.
- Actual trusted native bundle on two simultaneous disposable 1GiB
  offline ARM64 guests **1/1 in 57.342s**, actual boot ACKs on both
  base mounts, old open base FDs across attachment, separate shared
  physical base-file cross-VM write/read, distinct native Git
  worktrees and exact inherited readonly/filter, wrong/stale terminal
  and duplicate attach denied. A checkout committed bytes AAAA,
  deliberate dirty edit not flushed after exact revoke; owner closed
  worker/base availability suppressed immediately, bounded actual
  revoked guest fsync never succeeded (denied or blocked), B stayed
  verified. A physical committed bytes unchanged immediately, after
  observer, after exact teardown. Deliberately changed private B mount
  revision also closed its channel and sticky old ACK refused even after
  exact restoration. Both QEMU and private resource transports reaped,
  no hidden retry, no late dirty flush and owner clean termination.
  Development attempts first hit unchanged 2048-character native console
  cap (fixed compiled probe compressed using existing native bounded
  zlib/Base64), then unsuitable old-handle assertion across a separate
  external base-file replacement (now distinct synthetic shared file),
  then blocked guest syscall after whole-channel revocation (now explicit
  bounded observer preserving fail-closed assertion/limitation). Each
  attempt's disposable processes and directories checked cleaned before
  retry with new fixture; no production action.
- Previous impacted actual trusted-bundle modes **7/7 PASS in
  323.384s**: stopped create/resize/remove, actual offline boot, raw
  FUSE, projected path-only, dynamic read-only skill revocation,
  disabled gateway/mock bridge and fixed shell synthetic approval.
  Final default Python artifact discovery with release host/core/guest
  artifacts and existing cached gateway assets: 510 collected, 469 pass,
  41 explicit opt-in skips, 137.792s; no failures.
- Strict read-only actual production verification passed with original
  launcher/controller/worker/QEMU 83937/83945/84148/84252; exact 23 idle/
  closed/archived chats, 12 terminal journal rows including binary64 and
  bytes, 25 metadata fingerprints+6 absences/model prefs, runtime-local
  capability fingerprint, 6GiB geometry, 5 FUSE mounts/2 worktrees,
  skills/pinned SSH/native guest dispatch/Paseo and cached Go gateway
  readiness unchanged. No production restart/cutover, real user path,
  real model/account/MCP/tool/agent/network traffic.

## Staged direct local synthetic gateway owner (not production)

- Added explicit trusted native bundle-only `offline-live-network-fixture`
  with independently supplied manifest pin and fixed reviewed cached Go
  executable. Existing production launcher/API path, protocol15/ABI18,
  raw/path/skill/SSH/worktree/disabled gateway fixtures unchanged. No
  general proxy or identity/network-policy change.
- The same native owner, pinned local StateRoot and QMP Registry own
  QEMU + Go/broker before paused resume. Exactly three retained
  credential-free loopback SOCKS mocks consume a fixed reserved TEST-NET
  TCP witness themselves; no upstream connect, DNS, external traffic,
  actual proxy settings, user credentials or arbitrary destination.
  No project/skill mounts, SSH, bridge, desktop authority, arbitrary
  guest input or agent/tool operation. Private bound listeners stay
  reserved even on worker failure through exact Go/QEMU cleanup.
- Actual owner-auth catalog and gate/configure operations bind current
  terminal generation and native receipt, verify actual saved file CAS
  and gate; stale caller denied without altering another generation.
  Revoke old held sockets -> persist exact bytes once -> replace while
  disabled -> revalidate -> restore previous enabled state only on
  success. Actual read-side drift revokes to sticky-disabled failure;
  unknown mutation/cleanup exits nonzero and preserves supervisor fence,
  no automatic retry/reload-and-accept. Native pool updates exact known
  committed record; QEMU reap precedes gateway/broker/peer/transport
  teardown. Gate enabled is not internet connectivity.
- Isolated guest test and native bundle-specific actual offline ARM64
  **1/1 in 58.678s** passed: fixed primary A to B while actual held TCP
  revoked, stale terminal/ticket, unknown endpoint/credentials denied,
  disable B and blocked connection with unchanged peer count, rejecting
  profile blocked without bypass, actual saved drift sticky-disabled
  even after restore, exact Go/QEMU/transport/port teardown. Integrated
  native focused **5/5 + explicit reviewed cached real Go SCM 1/1**,
  strict offline host Clippy and host/core release builds PASS, independent
  static review accepted. Prior fixed-shell actual approval fixture PASS.
- User needed the working VM during queued prior-mode tests. The already
  started next disposable supervisor was given normal TERM; its expected
  connection refusal ended unittest fail-fast. No further actual VM or
  heavy tests started. Prior 7/7 and 510-case artifact regression cited
  above are from the preceding checked stage, not rerun in full here.
  Remaining previous-mode/full default regression deferred; exact final
  sole production QEMU PID84252/parent84148 and gateway84251/parent84250,
  zero disposable roots. No real state change/restart.
- Remaining production parity: actual approved ordinary proxy profiles
  with existing networking/SSH bootstrap combined and exact full
  HostText/content policy, per-mount retirement and actual Paseo-facing
  ownership/permission effects. Synthetic fixture is not a production
  replacement or evidence of arbitrary proxy/network behavior.

### Gateway staged full-regression follow-up

After the user completed their live session and authorized continued Rust
work, fresh production preflight recorded QEMU11303/worker84148 and
Go11302/parent11301 (the working VM had been restarted independently of
this stage). The previously deferred exact current native trusted bundle
suite passed **17/18, 1 gateway-free-only guard skipped, 559.986s**. Full
default artifact discovery **512 collected, 470 passed, 42 opt-in skips,
102.327s**, native core **70 passed +2 ignored**, host **131 passed +13
ignored**, explicitly reviewed real cached Go SCM **1/1** already passed,
strict locked offline host/core Clippy and releases clean.
The wrapper's final sole-QEMU count returned status1 while a distinct
root-authorized shell fixture was alive; all unittest outputs reported
PASS, the exact production PID/parent matched. Fresh independent postflight
after that fixture's confirmed cleanup shows only original QEMU11303 and
Go11302, zero disposable native owner bundle/fixture roots. No hidden
retry, production changes, real tools/model/provider/proxy or downloads.
Shared packaging/test slot handed to the selective-worktree specialist.


## Staged selective optional raw worktree retirement (not production)

- Explicit trusted bundle-only dynamic RAW fixture now uses one native
  stable slot table per live generation. Existing key indices never remap;
  optional retired identities/key/name/root remain tombstones through
  generation exit (128 lifetime cap), handles and dirty pending edits
  discarded without flush, native HostShare/descriptors dropped. Known
  retired keys still decode bounded packets, ordinary requests return
  exact Linux EACCES; FORGET/BATCH_FORGET remain empty and DESTROY a
  no-data teardown ACK. `OPEN`/`CREATE` of optional regular files use
  DIRECT_IO; base flags unchanged. Before/after packet authority checks
  suppress stale payload on observed retirement. No global clawback of an
  already admitted response/write or data delivered earlier.
- Same exact `MountReceipt` + saved VM generation/checkout/root/base
  identity/revision and shared registry gate classify only the exact
  validated, still-attached optional subset. A new approved row cannot
  silently attach, a changed row cannot remap old key. Missing entire
  worktrees.json with previously attached optional rows is a fatal loss
  of authority, not an empty catalog; explicit valid empty CAS may retire.
  Malformed registry, replacement inode or global saved-mount change
  remains fatal to that VM channel; no hidden retry/substitution.
- Staged guest catalog alone emits exact `fixture_revocation:true` marker
  and immutable required-base key list. Ordinary initial/refresh schema
  and additive relay path remain unchanged; old relay rejects the new
  explicit staged marker rather than falsely accepting retirement. Marked
  guest refresh verifies exact previous names/keys, detach once through
  pinned projects directory and exact guest mountinfo ID, close own FUSE
  FD and remove only its map row. Initial catalog can classify previously
  attached optional rows on pure relay restart; host prevents key reuse.
  No identity concealment, new grant, externally accessible endpoint,
  ABI or state-pipe protocol change. Production remains separate.

Verification:
- Private copied source draft: native core dynamic wire 7/7, owner exact
  registry receipt 3/3, real synthetic local Git two-VM wire worker 3/3,
  guest marked manifest 3/3 (incl initial optional classification), fixed
  console probe limit 1/1; strict locked offline host/core and ARM64 Linux
  guest Clippy clean. One initial native test failed when its synthetic
  registry revocation bypassed the shared short owner gate; corrected the
  fixture to use the exact production gate, keeping deliberate out-of-band
  missing file test fatal. Independent static review accepted.
- Fresh independently pinned trusted bundle from private source-only copy,
  two actual disposable 1GiB offline ARM64 native owner guests, **1/1 PASS
  50.827s**: initial base ACK and old base FDs across attachment, separate
  assigned raw checkouts and inherited readonly/filter, A committed AAAA
  then dirty LOST. Exact selective revoke old A regular FD read/write/fsync
  finished with accepted bounded denial errno (no success or blocked);
  guest mount detached, map row absent, old path gone, old base FD still
  readable and another base file actual physical SHARED2 write/fsync
  succeeded. B remained independently mounted/readonly, then own old FD
  read denied promptly and its base remained valid; both checkouts' disk
  bytes exact across teardown. Deliberate B global saved revision change
  still invalidates channel/sticky ACK after restoration. Exact child,
  private transports, owner locks/temp roots reaped; original production
  QEMU11303/worker84148 unchanged, no network/real agents/tools.
- Separate prior actual guest service restart-with-attached-child attempt
  FAILED (61.744s): both mounts and separate readonly scope initially
  verified; the fixed `systemctl restart lyra-mounts` returned success but
  the expected mounts did not reappear within 15s. Exact temporary cleanup
  and production preservation verified before new independent core test.
  Pure marked-catalog initial-with-child tests passed; end-to-end relay
  reconnect/restart remains outstanding, not claimed. Current fixture
  tests selective retirement on the existing connected channel only.
- Private bundle packing first correctly refused copied gateway sources
  with copy-time mtimes newer than cached exact Go binary; no bundle or VM
  created. Preserved original reviewed source bytes/metadata and new
  trusted bundle verified with no validation changes.
- Exact tested staged source/packaging published in checkout after shell
  minimal snapshot segregation. Production not restarted by this stage.
  Final shared default artifact regression (after independent scoped Shell
  deployment, no production action by this suite): Python 512 collected,
  470 passed, 42 opt-in skips (116.769s); native core 74 pass +2 ignored,
  host 135 pass +13 ignored, guest relay 8/8. Matching offline release
  host/core/dispatch and strict host/core/ARM64 guest Clippy passed.
  No actual opt-in guest boot in this default discovery.

### Bounded static analysis of the failed optional relay restart

The 61.744s earlier disposable attempt established only: original base
and child mounted/readonly, fixed `systemctl restart lyra-mounts.service`
returned zero, and expected mount pair did not reappear within 15s. Its
exact temp teardown was verified. The unit is `Type=simple` (see
`runtime/qemu/vm_settings.py`), with no readiness notification; successful
`systemctl restart` is not proof of a functioning FUSE channel. No raw
synthetic diagnostic log or host channel state was captured at failure,
so the precise cause is not certified.

Likely transport boundary: `guest/relay/src/wire.rs` aborts even a partly
written request/read response when SIGTERM sets STOP. There is no explicit
quiescent session-end receipt or generation framing/resynchronization.
The host `native/core/src/file_service/dynamic_raw.rs` worker treats
EOF/short/malformed frame or exchange failure as terminal, resets dirty
handles and shuts its one connected stream. `owner/vm_live.rs` connects
that file worker once at initial paused QEMU start; no authorized runtime
reconnect or new frame epoch exists. An interrupted frame or QEMU guest
port closure may thus leave no usable worker or a partially consumed
response for the newly started relay. Whether this happened in the
observed guest is unverified. A separate possible guest-side cause is
uncertain old-mount cleanup: `Mount::Drop` intentionally does not detach
a changed tracked kernel mount identity and otherwise best-effort
umounts; an old mounted target makes new `Mount::new` reject remount.
The existing `Type=simple` service start can return while that failure
occurs. These are failure paths, not permission to reopen anything.

Next isolated diagnostic should capture only fixed synthetic result
booleans/IDs: exact before/after owner file worker healthy vs finished,
actual service active/failed and guest map present, both approved mount
IDs present/absent and exact post-revoke required list. Exercise a
controlled quiescent service exit vs mid-frame stop separately, with
bounded deadlines and exact cleanup; don't expose actual logs/paths or
repeat production restart. If host stream survives, a scoped marked-only
graceful stop can drain the one already-admitted frame within a bounded
deadline then explicitly check detach/FD/map cleanup before exiting;
a fresh initial catalog already resets handles and preserves tombstones.
If the stream dies, need an explicit native owner-controlled clean relay
epoch handoff/reconnect, revalidating the same exclusive QEMU generation,
pinned private socket and current registry/base revision, retaining
per-generation tombstones and discarding dirty state. No auto reconnect
on EOF, lost/malformed frame, changed authority or uncertain publication:
only a certified quiescent handoff permits it. This is separate transport
lifecycle work, not a bypass or prerequisite to the verified selective
retirement on the surviving channel. Ordinary production relay remains
unchanged until all exact parity and scope checks are verified.


### 2026-12-26 · Live Shell approval route, no native-owner cutover

- Normal owner still uses state protocol 15 and core ABI 18. The live host and core executables were pinned byte-for-byte; only the managed guest dispatch, existing bridge/controller/SDK route and the two approval UIs were refreshed. Optional native-owner changes in the development checkout were not included.
- New typed `dispatch.command`: exact active Paseo host/chat, separate Shell pairing (never implicitly granted), one decision, seconds beside deny. A still-open old stdio process needs reopen/reconnect; its old unaddressed requests are never shown as if sent by the active chat. New owner/browser capability was verified locally without publishing it; no live user model call or host command was requested.
- Checked guest `~/.local/share/lyra-dispatch/dispatch` on arm64: SHA-256 `08d0ea5b0f1c08aa47695be960d11e78438b28f7af8fc67ddf579959cce6b027`, mode 0700. Registered Mac package `preview-chat-plugin` reloaded; source hook/manifest and user records unchanged. Verified same 24 chat IDs including the pre-existing inactive error, 5 FUSE mounts, 2 worktrees, 12 terminal tasks and no pending work. Code-only rollback contains the previous deployed code and matching managed ELF, not state or disks.
- Offline real-guest ACP + desktop SDK test covered deny/approve; Chromium fixture covered routing, countdown and rendering. Separate post-restart check established the single owner and guest outlived installer exit. Native-only arbitrary shell/Paseo execution is not being claimed.

### Targeted isolated relay restart witness (observation, not remount parity)

After the independent scoped Shell production rollout and diagnostic
fixture cleanup, the full selective source regression passed as recorded
above. A separate *private source-only* trusted bundle replaced only the
fixed synthetic diagnostic probe; the shared checkout and live installed
relay were untouched. One actual offline 1GiB ARM64 readonly fixture with
one attached registered synthetic checkout, **1/1 observation/cleanup PASS
63.972s**, produced this bounded status evidence (no raw guest logs):

- Before: exact guest mount IDs 57 (base) and 68 (child), both map entries
  present, service active; host file channel, base verification and child
  verification true, sync problem false.
- `systemctl restart` returned 0 and service PID changed. After the
  bounded remount wait: guest service **failed**, ExecMainStatus=1,
  mount IDs both absent (0,0), map false, no live relay wait channel;
  fixed classified journal result `other` (relay error present, not one
  of the allowlisted diagnostic phrases). Host **file channel remained
  true**, but both base and optional verification false and sync problem
  true. This does not certify remount or restart parity: the live host
  worker did not report EOF/closed on this attempt, and guest startup
  failed. Exact error/phase is still unknown.
- Exact synthetic checkout bytes unchanged, disposable QEMU and private
  transports/owner locks reaped, zero remaining fixture roots, sole
  independent production QEMU24490/worker24380 unchanged. No production
  restart, real network/account/model/agent or policy change by witness.

This narrows the next diagnosis: avoid premature native socket reconnect
changes when the host still reports an open worker. In a separate
private guest build, add fixed **phase-only** startup diagnostics with
safe errno/category at port open, initial framed catalog (length/header/
manifest validation), first and subsequent exact FUSE mount admission,
map publication and loop entry; distinguish interrupted/leftover frame
from an OS-level mount/open failure without printing frame data or raw
logs. Repeat only a fresh approved disposable witness; if a partial
initial frame is demonstrated, implement an explicitly certified bounded
quiescent handoff before any new marked relay epoch. Existing fatal
owner authority checks/tombstones remain unchanged. No blind patch or
reconnect action is justified by this witness alone.

### Typed restart witness: intermittent result, not general restart parity

One additional approved private diagnostic bundle made only best-effort
fixed phase/reason markers in the guest witness relay (synthetic service
PID plus static allowlisted labels, original io::Result propagated;
no error Display, path, frame data, arbitrary text or production change).
Private diagnostic unit 1/1 and strict ARM64 Linux guest Clippy passed;
reviewer-identified potentially panicking stderr print was replaced by
best-effort ignored write before the final trusted bundle was built and
launched. Fixed probe stayed below the unchanged console cap.

Actual one disposable 1GiB offline ARM64 restart witness **1/1 in 49.825s**:
this particular service restart succeeded. Before guest mount IDs 58/57,
map present/service active; host base, checkout and file channel verified.
After fixed systemctl restart rc0, changed service PID, active/status0,
mount IDs 57/63 (new pair, mount IDs are kernel-local and can be reused),
exact map restored, host file channel/base/checkout all verified, no sync
problem and no typed diagnostic faults. Exact guest/transport/owner
cleanup: only independent production QEMU24490/worker24380 remained and
zero disposable fixture roots.

**Aggregate restart evidence: 1 actual success, 2 earlier actual failures**
(the 61.744s two-VM attempt and 63.972s bounded single-VM witness failed
remount). In the latter known failure the host file channel was still
alive while the newly started guest service exited status1, both mounts
and map absent; error phase remains unidentified. In this successful run
there was no typed failure to classify. Timing-dependent interruption of
an old in-flight frame is plausible but not demonstrated; do not treat
one success as reliable restart parity or widen native reconnect policy.
The separately verified 50.827s dual selective retirement remains valid.

#### Deterministic next prerequisite (design only; no further boot or patch)

- Use a private deterministic socket/virtio-like framing peer and the
  exact guest relay Frames/host worker, no arbitrary path/data authority.
  Test-only barriers must distinguish clean idle boundary, after request
  header/partial body, after complete request before response, after
  partial reply length/body, and complete receipt. Simulate stop/restart
  at each barrier without wall-clock race, no real provider or network.
  Observe only fixed phase/reason and expected host worker state; never
  inspect/log packet contents or identity data.
- Clean boundary with complete next initial catalog may open the same
  approved base/optional slots; original old handle state must reset,
  pending dirty discard, tombstone keys never resurrect, same immutable
  required set and current exact generation/registry/base revision.
  Partial frame or uncertain old response must not be interpreted as a
  new authorized packet, remap a slot, flush dirty data or replay writes;
  require bounded failure/close until an explicit, independently verified
  quiescent handoff is designed. Do not silently reconnect an unknown
  epoch or infer proof from a successful `systemctl` command.
- If deterministic tests establish the specific mid-frame error, next
  staged-only repair could certify one bounded complete-frame drain and
  explicit same-owner relay epoch receipt before close, with retained
  tombstones/state and exact new initial catalog. If the socket is still
  live, no re-open needed. If uncertain EOF/global stale authority,
  preserve existing fatal closure; only a separately verified same-QEMU
  clean handoff could reconnect the pinned private socket. No default
  production protocol/identity/policy changes or blind reconnect patch.

Stopped further restart experiments at the owner's migration priority;
shared selective source remains tested, production runtime unaffected.

## Staged direct owner read-only project/VM management (not production)

- Explicit trusted prebuilt bundle-only `offline-live-management-fixture`,
  same native owner-auth Host/Origin/browser/owner permit, private state
  root/inode/supervisor, SSH-only offline one Registry generation. No
  production entrypoint or ABI/protocol bump. Existing mounted-project
  worker scopes, gateway/bridge and provider settings unchanged.
- `preview-share` uses exact approved read-only project and filters, one
  pinned synthetic fixture/project, exact native Index snapshot before and
  after. One nonblocking owner PreviewGate lease; release global mutex
  before scan, hold lease through bounded exact ASCII JSON encoding, final
  deadline and receipt check. Same common native Rules load/list/classify/
  BFS scan_each/update now covers legacy C ABI and preview without a second
  filtering policy; legacy unbounded list-all-then-stat ordering and rule
  semantics retained. New staged preview only: 100k raw entries, 64MiB
  path/name and rule-copy budget each, 90s with conservative reservation of
  existing Git checks, 8MiB response. Full count/first 200 Python Unicode
  order+surrogateescape; return raw ASCII JSON exact, no lone-surrogate loss.
  Exceeding any budget fails without partial output; local blocking OS
  calls/Git capture lifetime inherited, not hard real-time.
- Read-only `harness-status` only fixed stock tools/extras/free disk and
  `paseo-status` fixed known local absence observation with metadata-only
  package readiness+include. Same pinned local SSH exact generation,
  Runner 64KiB each stdout/stderr limit while capturing, bounded fixed
  query timeouts and sticky unknown cleanup; stale other handle/pin denied.
  Actual installed Paseo CLI explicitly refused in this fixture; installed/
  running status parsing verified synthetic only. No account data, provider
  binaries/model/usage requests, arbitrary command, install/start/repair,
  external traffic, ordinary project mount or new identity behavior.
- Independent isolated actual ARM64 diagnostic guest/project PASS; then
  private integrated trusted prebuilt bundle actual owner-auth HTTP **1/1
  56.063s**, exact ASCII preview body, fixed private project only, denied
  mounts and provider calls, pinned actual SSH tools/extras/absence, changed
  and restored synthetic pin refused, exact transport/VM/owner cleanup.
  Full private combined current release artifacts **513 collected, 470
  pass, 43 opt-in skips, 103.337s**; native core **77 pass + 3 ignored**,
  host **141 pass + 13 ignored**, CPython exact oracle **3978 paths/9 cases
  1/1**, strict offline core/host Clippy and release incl guest dispatch.
  Complete actual prior trusted-bundle modes **18/19 PASS, 1 intended
  gateway-free-only guard skip, 611.602s** including new management a
  second time, selective dual worktree, all supervisor/fixed-shell,
  raw/path/skills/resource/network and SSH modes. No real account calls.
- Published exactly 14 reviewed staged source files only after all green
  with exact original and tested hash comparison (staged manifest SHA256
  prefix `2f3340eed61b64fa54d8`; all other copied native/SDK/runtime inputs
  matched), code-only rollback snapshot. Production launcher/controller/
  worker/QEMU **24374/24379/24380/24490** retained; no restart/deploy, zero
  disposable fixture/bundle roots. Separate shell scoped protocol16 work
  remains its own deployment decision. Relay restart-with-live-child
  parity has independent intermittent earlier failures; no claim that
  full fixture suite solves that optional witness.
- Remaining ordinary production gates: composed native resources in one
  actual owner (SSH + approved local gateway + mounts etc.), exact ordinary
  content policy/SDK effects and existing permission authority. Native
  management mode is not full production replacement.

## Staged native owner-only folder chooser (not production)

See `docs/re-lyra/native-picker-prerequisite.md`. Explicit trusted
stopped picker synthetic fixture, exact same owner permit and singleton,
read-only pinned fixture candidate, no actual GUI/project grant/VM. Actual
native owner HTTP fixture 1/1 (3.539s), native synthetic child tests 5/5,
locked offline strict host Clippy/release and ordinary 84-host/41-core
source snapshot byte-exact. Concurrent catalog did not wait for modal;
wrong owner/desktop/extra fields denied, one chooser busy, candidate and
cancel exact, replaced directory denied, shutdown cancels before HTTP
join. No production restart or QEMU boot, sole independently deployed
QEMU42044/worker41918 unchanged, zero disposable roots. Real platform
GUI and full combined Shell-v16 source regression are not claimed here.

## Live protocol 16: chat-bound Host Shell scope

The ordinary macOS launcher now uses worker protocol 16 and core ABI 18.
Before offering a managed Shell command and again after the user's
one-shot decision, the controller makes the same fixed read-only Paseo SDK
query outside its Runtime lock. The Rust worker checks a bounded, complete
receipt against the parent chat and host and the owner-verified writable
mount. A changed chat directory, checkout, mount revision or bridge
generation rejects execution. The generation identifies the host-owned
bridge lifetime, not a cryptographic identity of a guest process. No new
shell permission, network rule, output filter or persistent approval.

The deployed code-only package was built from the previously installed
release. The owner worker changed from 15 to 16, not the SDK, plugin, core
or installed guest executable. Independent postflight preserved 24 chat
IDs, five mounts, two worktrees and the SSH/disk metadata. No user chat
was run; the separate Shell pairing was not enabled automatically.
Rollback is previous code and executable only, never old customer state.
A normal-launcher disposable ARM guest with an injected read-only SDK
response covered explicit deny, scope change, correct allow and replay.
The broader management and picker fixtures remain opt-in in the source;
they were not installed by this rollout.

Combined source regression after merging the opt-in picker and management
work: Rust core 77 passed / 3 ignored, host 151 passed / 13 ignored;
strict host Clippy clean. Default Python discovery: 517 total, 472 passed,
45 opt-in skips (97.645 s). The source snapshot matched all 86 host and
41 core files byte-for-byte. The existing production QEMU process and
its Rust worker remained unchanged. This source-only merge performed
no production restart and does not imply a full Python-free owner.

## Test-only: co-located native approval decision

The native owner test suite exercises the real loopback HTTP handler, the
paired Shell local gate and a real one-shot mailbox in one process. It
compares the current VM, bridge generation, chat, host and ticket; equality
alone cannot execute anything. Only an immediately successful atomic claim
of the very same immutable record is counted. Concurrent HTTP decisions
had one winner out of six; replays, wrong scope, stale origin and revoked
sessions were rejected. A separate race checks ordering with explicit
revocation. The fixture has no command, output, user state or real provider.

All 6 focused tests passed on the merged source, locked offline release
and strict host Clippy passed, and the normal source snapshot matched all
89 host and 41 core files. These modules and hooks compile only in Unix
test builds. There is no flag or new production route, no protocol 17 and
no deployment. In the deployed split controller, desktop authorization
and the native mailbox are in separate processes; the co-located proof is
not a transferable permit or a substitute for the real claim, refreshed
Paseo scope, final mount checks and existing execution policy.

### Staged native owner input admission and trusted stopped-console fixture

The native serial core now has a bounded owner-input primitive that reuses
the existing writer and socket loop, with an absolute deadline covering the
writer mutex acquisition as well. Existing FFI send/bootstrap unchanged.
Native owner input parses only the existing exact name/terminal/text
operation, requires the same authenticated LocalGate owner permit and exact
retained VM/generation/console Arc with busy evidence. Per generation
bounded FIFO (16 admitted/8 seconds), one active writer, explicit timeout
before entry, conservative uncertainty once the actual write loop enters.
Partial/error/panic fences that generation, clears pending, no replay.
Retirement rejects queued input and suppresses late success; already
admitted old-session bytes cannot be recalled.

Private trusted bundle-only stopped-console fixture has one fresh synthetic
socketpair, opaque generated nonce and generation, no VM or process, fixed
synthetic text allowlist, actual echo in native bounded console reader. Exact
existing owner HTTP console open/input/output; no arbitrary commands, guest
or desktop route, project/VM mutation, provider traffic or real user terminal.
Shutdown retires before close+echo join and task drain, releases private
owner/supervisor locks and removes snapshot. Unit tests use actual local
sockets (including UTF-8/control/NUL, mutex timeout with no bytes, FIFO,
cancel/cap/deadline, injected post-prefix uncertainty, retire and panic).
Core 2/2 and host 6/6 PASS, strict offline Clippy/release; independent
review accepted. Actual trusted bundle HTTP test 1/1 PASS twice (0.933/0.934s),
including auth/desktop/stale/schema/oversize/fixed text gates, exact
echo/cursor and no persisted project or child. Exact rebase on merged v16
and Shell HTTP test-only proof also passed Shell actual HTTP 1/1; 15
selected source/test/packaging files published, source snapshot 92 host/43
core exact. No QEMU/live changes or protocol/ABI bump; default split owner
still protocol16/ABI18. Full combined suite not rerun by this isolated stage.

Future actual live owner integration must bind one input gate to exact
retained QMP generation/session; admitted/queued manual input excludes
trusted bootstrap writer and vice versa, not just a busy snapshot. Retire
and close old exact session before replacement. Uncertain fence must block
all further trusted/raw writes on the same serial generation until explicit
recovery/close. Actual live console integration and shared writer admission
not yet implemented/proven; no guarantee of rolling back admitted bytes.

## Staged native read-only Paseo observation and mounted-project scope (not production)

The native owner now has an isolated observation contract and an explicitly
pinned, offline-live synthetic fixture. It is not a switch to an independent
Paseo runtime, nor a new authority to run commands. The ordinary owner and
Paseo approval/service routes remain unchanged.

- `owner/paseo_observation` validates four fixed queries (registration,
  shell scope, agent scope, chat status). Positive receipts bind exact VM,
  current registered server ID, exact agent/ref identity and canonical
  project-contained cwd. Shell observation projects only the legacy
  `{ok,serverId,agent,cwd}` shape into the existing protocol-16 validator.
  Chat status is informational: it does not prove child ownership or grant
  a dispatch job, Shell execution or permission. No message/history, quota,
  provider account, cost/token, credential or mutation query is exposed.
- The tested process adapter accepts only independently supplied executable
  and complete SDK snapshot SHA-256 pins, owner-private/no-link rooted
  assets, exact package/version, fixed script/argv/cwd and cleared environment.
  It checks identities/hash before and after the process, bounds input/output
  and monotonic deadline including post-validation, supervises the exact
  direct child and quarantines uncertain wait/kill without replay. It is
  test-only: no real SDK process admission or real daemon request in the
  native owner. The JS projection uses only supported SDK read/ref methods,
  with mocked SDK positive and negative receipts; it cannot grant access.
- The separately pinned `offline-live-observation-fixture` is owner-only and
  admits only fixed inert synthetic observations. It captures live QEMU
  handle, boot/terminal, mount revision, verified exact base-share index,
  guest root, checkout/logical identities and directory/mode evidence before
  the read and compares again after. Any drift, absent pin, stopped VM, missing
  or ambiguous mount, extra arguments, desktop/guest access denies. It never
  invokes a real SDK process or returns permission to execute. The bundled
  test-only Shell receipt helper reuses the same codec, not a second schema.

Verification: private standalone Node mocked SDK 26/26, native focused 9
passed (3 explicitly gated process/artifact opt-ins); installed Node plus
synthetic SDK and fixed failure helpers each 1/1; reviewed official SDK
artifact admission 1/1 with no process execution; strict Clippy and offline
release clean. The official SDK candidate was compared to retained approved
local source (1431 files/84 directories, 21,672,719 bytes); only the shim and
native validation sources are added to source, not a vendored SDK snapshot.
One early disposable launcher attempt rejected a noncanonical artifact path
before boot; no VM or state left behind. The corrected canonical, independently
pinned actual disposable ARM64 QEMU mounted-project fixture passed 1/1 in
44.940 s, including the complete stop/remove cleanup, unchanged registry and
mount metadata, no SDK process, denied unauthorized/desktop routes and sole
original production QEMU retained. Independent review additionally required
and verified mandatory bundle pin and final posthash deadline rejection.
After common-source rebase, 9 focused native tests passed (3 opt-ins remain
explicit), pin guard passed 1/1, strict all-target Clippy and Node mock tests
26/26 passed; ordinary source launcher snapshot matched all seven added
native/shim sources byte-exact. No production rollout or provider calls.

Remaining real SDK observation boundary: a pinned SDK tree and narrow receipt
alone are not sufficient to authorize executing the current Homebrew Node
loader; its ancestor permissions and absolute loader dependency closure remain
unverified. The signed Paseo application and helper are not permission to
run an arbitrary shim. Official CLI inspection found no equivalent minimized
identity-bound observation (host-list omits self server ID, agent inspect
accepts prefix lookup and includes unnecessary metadata); no CLI/daemon call
was performed for this purpose. Prefer the already supported first-party
server-plugin surface (`PluginServerContext.paseo`, `defineRpc`, `server.handle`,
`client.rpc`) for a future tiny authenticated read-only observation RPC. Before
activation, verify a documented native caller and reviewed dependency/identity
boundary; reuse existing local owner auth and exact before/after route/mount
checks, keep desktop approval separate, and add neither a public port nor
credential access. If that caller is not supported, retain the current
legitimate service adapter rather than executing an arbitrary application
helper or reproducing a private protocol. No real plugin installation, real
SDK daemon traffic, provider request or deployment has been tested here.

#### Real plugin contract against an inert native approval fixture

The opt-in test `LYRA_NATIVE_PLUGIN_ROUNDTRIP_TEST=1 python3 -B -m unittest -v test_paseo_shell_roundtrip` uses the real Lyra plugin server registration, its schemas, the pinned offline Paseo 0.22.3 RPC definition and Zod 4.6.7. A restricted Node 25 process cannot open sockets or spawn children. Its fixed transport reaches only a disposable native fixture via the test driver. No user home, keys, actual daemon, VM, provider, or Host Shell command is used. The existing real guest socketpair and native one-shot claim return a fixed synthetic receipt after allow, deny, or changed scope on the second observation. The SDK observation/owner mount inputs are synthetic; their typed parser and v16 checks are real. No ordinary-endpoint change or installation is required. The focused shared wrapper passed 1/1; Rust HTTP checks passed 6/6 plus one explicit opt-in ignored, strict Clippy and offline release passed. This is not a production plugin UI or deployment test.

### Staged native owner: combined pinned SSH and local synthetic gateway

- Explicit trusted prebuilt bundle-only `offline-live-combined-fixture`
  composes existing local pinned SSH readiness/bootstrap and retained
  synthetic loopback gateway under one native owner, one QMP Registry
  child/token and one private transport. Prepare exact SSH identity,
  port, metadata, mount receipt and reviewed Go asset before opening the
  stopped disk. The Go child binds the exact localhost SSH port; QEMU
  uses the existing stream Ethernet transport, not a second hostfwd.
  No ordinary project/skill/bridge/desktop/provider/tool admission.
  No external or caller-selected destination, proxy credentials, or
  identity/network policy change.
- The outbound gate starts disabled. Fixed native SSH bootstrap performs
  the existing serial/host-pin/readiness/marker order. Success requires
  exact current host key signature, no pending SSH device, removed
  bootstrap marker and exact forwarding version. The native receipt
  fence compares the entire raw plus typed VM record, including immutable
  disk/share/revision/geometry/profile. Only the exact acknowledged SSH
  effects or existing local-profile network CAS may rebase. No second
  state writer, live geometry probe, reload-and-accept, or repeated ACK.
- Existing native network Transaction owns disable/reconfigure/enable.
  While gate is provably disabled, reconcile SSH, gateway and the one
  cached VmPool record under the same owner/Registry admission; verify
  actual saved receipt and both resources before replacement and enable.
  Partial known SSH receipt is cleanup evidence, not an enable grant.
  Unknown or failed effect fences that generation, with uncertain gate
  or child ownership escalating to anchored supervisor recovery. Observed
  saved pin/state drift revokes the existing gate and remains sticky
  after bytes are restored. This is observed authority checking, not
  continuous SSH liveness monitoring. QEMU reap precedes exact owned
  Go/SSH/transport/peer cleanup.
- Verification: native receipt failure/ordering tests 6/6, existing
  SSH 5/5 and network Transaction 4/4; strict host/core Clippy, offline
  release and normal source snapshot 103 host/43 core files byte-exact.
  Independent static review accepted prerequisite, integrated resource
  and exact concurrent-source rebase. Actual ordinary trusted ARM64
  bundle test 1/1 in 62.076 s; exact SDK/console/shell rebased package
  wrong-pin guard + repeated actual composite 2/2 in 62.796 s.
  Both verify local SSH with gate disabled and across profile replacement,
  held synthetic A/B TCP revocation, disable/reject with no upstream,
  stale receipt and pin drift, no new QEMU hostfwd/files/bridge, one
  actual QEMU+Go child, exact cleanup and retained production processes.
  Focused guards and tests only at this stage; full common artifact
  regression to be batched. Twelve exact reviewed source files published,
  with original and unrelated source hashes matched. Production remains
  protocol16/ABI18, no deployment, VM restart or new production route.

### Server-plugin observation prerequisite: mock only, not registered

A separately isolated server-plugin observation candidate now reuses the already
reviewed minimized receipt projection with a borrowed documented Paseo API. It
requires a trusted injected exact owner binding before reads, throughout the
request and after release. This is a mock seam, not a new grant, RPC registration
or native callback protocol. The installed Paseo 0.22.3 SDK source confirms that
`hosts.client` creates a scoped routed API and an exact registered release that
disposes it then closes its own client; the borrowed local API remains intact.
Only `hosts.list/client`, `agents.ref/refresh`, and scoped `dispose` are used; a
second list detects observed registration drift. The existing SDK `ref.refresh`
returns a complete agent snapshot inside Paseo, but the code accesses/returns
only the existing narrow route/status projection, not history, model/usage,
quota, config or credentials. Chat status never establishes dispatch-job or
permission authority.

The fixed private mock admits only bounded known-string queries (no extra/accessor
fields) and exact pre-pinned session server; revoked/stale owner identity, wrong
route/mount or late result fail closed. One retained observer per authority would
remain occupied until the original SDK operation and exact remote release settle,
even after returning generic timeout. Uncertain disposal quarantines it without
reset/replay. No actual SDK cancellation guarantee: bounded response assumes a
progressing JS loop and does not imply a bounded underlying operation. Node
permission-isolated mocked suite **30/30** passed, explicitly verifies denied
network and child permissions, and independent static review accepted. No shared
production source registration, Paseo installation or real daemon request.

Native callback blocker: installed Paseo 0.22.3 server handler is invoked with
`(input,{paseo})`, without an owner-specific caller principal. The root public
PaseoApi/PaseoClient lacks plugin-RPC invocation; the Node SDK's createHostClient
can return a DaemonClient with invokePluginRpc, but is not a verified native Rust
caller or owner binding. This is not sufficient to serve privileged native owner
observations. Leave the existing legitimate Paseo boundary unchanged; no private
protocol emulation, arbitrary application helper, new public port or credential
transport. No production activation is claimed. A smaller independent next
VM-only candidate is the read-only local capability/preflight report (stock
platform/target, executable and device availability), without invoking tools,
installing anything or exposing service/provider data. Larger native owner parity
still depends on composed resources and genuine supported Paseo lifecycle and
authority.

#### Explicit recorded task status (test-only native owner)

The deployable service is unchanged. The test binary exercises a separate owner-only read of an already selected task, never an SDK poll, result acknowledgment or replacement for wait_task. The native job controller must be initialized and its existing private directory, journal identity and contents must match. A noncreating, shared descriptor lock makes cold, stale, busy or cross-scope reads fail without a journal write. Both source and target authorization and exact task/parent/checkout/child route are checked; the only reply fields are taskId and recordedStatus. Two disposable native HTTP owners (cold and with a completed synthetic task) validate the real browser and owner gates, preservation of bytes/metadata and generic denial on revocation. No account, model, live VM, privileged API or actual dispatch is used. Six focused tests and eight existing Job tests passed; all-target Clippy and offline release passed; the package snapshot was byte-exact for 106 host and 43 core source files. A real integration still requires an owner-derived selected task and true current Registry/mount facts; a caller-provided task ID is not authorization.

### Staged plain offline direct-owner restart (explicit trusted fixture)

Native owner now has isolated plain offline restart orchestration through
the explicit trusted bundle-only `offline-live-restart-fixture`; all previous
fixture/default routes unchanged. The staged existing owner qemu-action
restart requires the exact current 32-lowerhex terminal receipt in addition
to name/action; name-only, stopped, mismatched/stale terminal or unauthorized
requests reject. No stale request replay against a replacement generation.
Future ordinary owner UI needs to pass this current receipt before adoption.

One exact LivePool/Registry current QEMU child and terminal, no pending
owner lease or uncertain cleanup, existing attached mount plan verified,
full saved record/geometry/revision/current mount receipt captured before
disrupting VM. Same native launch-argument validator uses a fresh empty
private temp transport dir removed before stop; no new child/socket.
Existing graceful native stop must prove reap and all owned cleanup; failed/
ambiguous stop never yields a start permit. After verified absence of old
owner and Registry slots, revalidate unchanged saved/registry/disk receipt
and then consume one existing start transaction; new exact child AND
terminal must differ. If post-start ownership proof fails with reported or
still-owned new child, retain existing sticky supervisor recovery fence.
No automatic retry. Plain offline only; raw/project/path/skill/SSH/bridge/
gateway/network/agent resources remain excluded pending separate parity.

Five native tests PASS using fixed synthetic sparse QCOW2 fixture metadata:
stopped/inconsistent ownership, changed saved bytes/worktree snapshot/
same-size overlay replacement, unsupported resource/bad geometry before
stop, failed/uncertain stop no start, single claimed start and distinct
child/terminal. Strict offline native host all-targets Clippy and release
clean on exact rebase over SDK, combined and Shell test-only proofs;
independent static review accepted.

Actual trusted disposable ARM64 ordinary native owner HTTP fixture 1/1 PASS
90.315s: one old QEMU boot, auth/name-only/stale receipt denies; externally
changed equivalent raw network bytes rejected before disrupting exact old
child/transport; restore source bytes, exact approved restart reaps old
child and removes old transport, one distinct replacement boot and nonce,
old output/restart denied, selected persisted metadata bytes and base/
overlay device+inode exact, final stop/remove and private owner/supervisor
locks/snapshot cleanup. Sole original production QEMU42044/worker41918
verified before and after; no production action or ABI/protocol bump.
Eight selected common/source/test/packaging files published exact,
normal source snapshot 108 host/43 core byte exact; isolated full combined
suite not rerun by this stage.

## Native POSIX read-only capability preflight (source migrated, no restart)

The established local `python3 runtime/preflight.py` command now delegates
capability discovery to the native host `preflight` subcommand on POSIX. This is
strictly informational and has no daemon/guest/API registration, permission
change or Runtime startup. The existing Rust target selector is reused through
`HostTarget::from_platform`; the small Python compatibility wrapper supplies its
actual CPython system/machine and AF_UNIX field (including Rosetta behavior),
and preserves the exact prior JSON order, indentation, booleans/nulls and POSIX
path bytes via fsdecode/surrogateescape. Windows retains the original fallback.

Rust examines only existing filesystem metadata, real-UID executable access and
canonical QEMU path. PATH unset uses POSIX CS_PATH/defpath; empty PATH and empty
entries retain the previous distinct behavior, and image/ISO paths remain
lexical. Stock SSH/keygen/nc and /dev/kvm are existence/access observations
only; no candidate QEMU/image/ISO/Shell executable runs, no device is opened,
no install/network/VM operation and no capability is treated as authorization.
The existing native executable loader uses the reviewed local runtime binary
or its standard locked offline source build. An incompatible old prebuilt
cannot silently fall back to Python on POSIX; provide a reviewed executable
from matching source or use the existing offline loader. No live binary was
replaced, and the compatibility wrapper is intentionally retained rather than
claiming the old Python command has been deleted.

Independent review accepted. Private and rebased source: native host **5/5**,
focused shared target core **1/1**, strict all-target Clippy and locked offline
release clean; release-to-CPython oracle **2/2** (20 metadata path cases plus
exact current Mac report, unsupported inputs and Windows fallback branch).
Malformed-byte projection verified in Rust on APFS (which rejects malformed
filename creation); actual Unicode path and lexical/symlink/access cases passed.
Fake tool candidates never ran. Ordinary `python3 preflight.py` against the
rebased privately built, reviewed local executable produced byte-exact legacy
JSON, empty stderr and exit 0. No user Runtime/VM restart. Common publication
used seven narrow source files/four exact anchor replacements, ordinary source
snapshot matched five related files byte-exact. The normalized production
snapshot intentionally omits an unrelated existing `owner/vm_pool_tests.rs`
(cfg(test), not release source); added that exact file only to the private test
snapshot to run all-target checks, not to production packaging. Full heavy VM
regression not rerun for this isolated metadata-only slice.

#### Native explicit wait_task read over the existing guest wire (fixture)

The opt-in test compiles a private copy of the exact managed guest crate with
one test-only inherited-FD hook. The unchanged MCP serve/role/wait_task code
uses its real bridge framing over a local socketpair (not virtio). A Rust
owner fixture rechecks synthetic source/target mount stamps and a private
initialized Job ledger, and invokes the original dispatch.mjs child ownership
check against a fixed in-memory SDK. Active polling, permission, wrong actor
or child, scope drift, terminal summary and lost delivery are covered.
A successful explicit terminal read consumes result_read before delivery;
a lost reply does not roll back this flag or retry. No transcript/summary
is stored in the ledger. Eight status tests, eight Job-kernel tests, six
recorded-status tests and the opt-in guest wrapper passed. Strict host
Clippy and offline release passed; the ordinary source snapshot matched all
113 host and 43 core entries, with no opt-in markers in the release binary.
This is not a live SDK, guest virtio or real agent test. The managed guest
and production worker are unchanged; no VM, provider, credentials, catalog,
create/cancel/notify path or new MCP/HTTP endpoint was used.

### Staged native owner: combined raw FUSE, pinned SSH and local gateway

- Explicit trusted bundle-only `offline-live-combined-raw-fixture`
  adds exactly one admitted owner-private synthetic RW base project.
  Existing raw root identity, Index, exact raw shares and mount revision
  pinned in a scoped receipt under the disposable supervisor. No ordinary
  user project, arbitrary alias, HostText transformation, dynamic worktree,
  skills, bridge, desktop, real proxy or agent/provider authority. Existing
  FixtureSpec rules/mode now use one common helper unchanged.
- One reviewed local Go child and one actual QMP generation with native
  immutable file service; attach the actual file worker and SSH console
  to the same paused private transport, verify retained mount receipt,
  resume once, execute the existing fixed SSH bootstrap. Scope-aware
  paired receipt compares complete raw+typed records and same retained
  worker/console before/after each exact SSH or network ACK. No new writer
  or path grant.
- Gate starts disabled. Every grant/regrant requires observed current
  running/ready exact base mount ACK with healthy file worker and open
  console, no sync errors or authority loss, plus actual fixed pinned
  localhost SSH readiness while disabled. Existing network Transaction
  owns disable/CAS/replace/re-enable. Observed failed/closed/missing
  mount ACK or mount/index/pin authority drift revokes an enabled
  generation once, then remains sticky disabled even if bytes return.
  Failed fixed SSH readiness before a grant prevents re-enable; uncertain
  child cleanup is supervisor-fenced, as is uncertain disable/receipt.
  Initial
  boot disabled is not itself a failure. No claim of continuous monitoring
  or automatic active-file revocation on out-of-band metadata edits.
  Existing fixed raw read/write witness owns the shared serial stream until
  its terminal evidence; later fixed local network probes are serialized,
  no arbitrary command accepted.
- Native focused 7 receipt/delta, 5 Transaction (including actual
  observed ACK loss and unknown disable), one exact BootTracker predicate
  regression green. Strict host/core Clippy and offline release; normal
  source snapshot 113 host/43 core exact, all subsequent SDK/console/
  restart/preflight/shell-test packaging preserved. Independent static
  review accepted final revocation correction and concurrent-source
  rebase. Actual ARM64 composite 1/1 in 63.367 s; final rebased ordinary
  trusted bundle actual composite 1/1 in 65.207 s, prior standalone raw
  fixture 1/1 in 46.415 s. Sequential pre/postflight exact original
  production QEMU/gateway remained, no new transports or fixture roots.
  Actual fixed RW/rename/filter sentinel, local pinned SSH under disabled
  and enabled/replaced gateway, held synthetic A/B revocation, actual
  mount revision drift sticky disables and refuses regrant, exact cleanup.
  Eleven exact reviewed source files published (unrelated hashes match).
  No production deploy/VM restart, no ABI/protocol bump. Full common
  artifact regression to be batched. Production protocol16/ABI18 remains
  unchanged.

### Staged optional native guest minimal readiness status fixture

See dedicated `native-paseo-status-prerequisite.md` for the isolated
projection, pinned static asset, typed synthetic seed and existing bounded
pinned SSH transport evidence. Explicit trusted status bundle/fixture only,
ordinary lock/manifest layout and no default seed/dispatch or CLI change.
Actual disposable offline ARM64 SSH status fixture 1/1 PASS 55.910s
(negative pipefail exit1 exact projected receipt separate from three
positive exit0 readiness status/version/marker), no real daemon, provider,
account, project or external traffic, exact stop/remove/private resource
and owner/supervisor locks/snapshot cleanup; sole original production
QEMU42044/worker41918 unchanged.

Final exact source rebase over combined raw retained both modes in owner
SSH fixture union, both test selectors and all current source modules.
Independent review accepted no semantic change. Rebased native
release-bundle tests 7 pass/1 intentional opt-in, status tests 2/2,
existing guest-status parser 4/4; strict offline all-targets Clippy/release.
Both exact rebuilt optional-status and ordinary bundle pins verified,
asset-only layout delta and mismatched/missing mode denied before state;
no repeated QEMU. Twenty selected source/tool/test/packaging files
published, ordinary source snapshot byte exact. No production action,
ABI/protocol bump or real readiness claim. Real installed/running Paseo
service queries and actual ordinary native owner still unported.

## Direct native offline release-artifact assembly (source migrated, no rollout)

The explicit build-time `build_owner_bundle.py` command now keeps only existing
locked/offline guest compile orchestration and invokes the reviewed current host
executable's `build-owner-bundle-sources` entry. It no longer creates a second
prepared artifact directory or copies the host, guest, UI, gateway and optional
fixture artifacts into that intermediate tree. The ordinary Python developer
source snapshot remains separately unchanged: it is needed before a native
executable exists, and the legacy SDK/source glob trees are not replaced with a
second broad native source copier.

Direct assembly reads only the existing fixed `specs_full` asset roles: current
executable, fixed reviewed runtime UI/gateway text and source-relative optional
shell broker, private built guest target and explicitly reviewed local gateway
cache when requested. A status asset is admitted only by explicit
`--status-fixture`, from the existing fixed canonical `status-target` sibling
of `guest-target`; no new caller-selected source root or arbitrary asset list.
It remains incompatible with gateway/shell flags, and an ordinary bundle does
not open or include that sibling. Separate status filter crate/locked dependency
build and optional manifest/schema/default remain unchanged. No credential,
state, disk, provider or arbitrary directory-tree copying.

The direct reader uses the same bounded regular single-link owner file reader
and exact before/after metadata identity as the prepared bundle API; canonical
owner roots and nofollow descriptor-relative directories/file opens, and every
source/root/parent/file witness rechecked before publication. Source directories
must be owner-owned without group/other writes; unsafe aliases, special modes,
malformed/oversized assets and changed witnesses deny. The Python wrapper still
validates canonical owner executable, executable bit, single link, safe mode and
size before build, then rechecks its exact stamp before native invocation.
These are trusted reviewed inputs, not new provenance authority against an
owner altering its own inputs before admission. The pre-existing prepared API
and new direct API converge on one `finish_build` validator, deterministic relay
receipt, exact mode/mtime/hash/manifest codec, manifest-last no-overwrite publisher
and independent verification of the current executable. The generated pin is
returned only after verification; both paths retain the existing trusted-pin
and optional fixture policy.

Independent review accepted the direct source reader, wrapper admission and
status-aware rebase. Private and latest common status/raw rebase: native bundle
**12 passed + 1 pre-existing explicit actual-artifact opt-in**, strict all-target
Clippy and locked offline release clean. Actual release CLI with inert synthetic
sources and previous Python-prepared oracle **4/4**: byte-identical ordinary,
gateway, Mac shell and explicit status manifests/pins/artifacts, modes, mtimes
and SHA-256; regular and status-only mocked-Cargo wrapper retained locked offline
compile flags and issued the direct command with no prepared directory. Missing,
aliased or incompatible status roots/flags, unknown options, unsafe/replaced host
and unallowed extra/FIFO sources deny or remain unaccessed. No real guest or
provider calls; synthetic fixtures use actual native assembly only, mocked
compile subprocesses in wrapper tests. Exact seven reviewed source files were
published (four overwritten source-only backup files), ordinary source launcher
snapshot matches **116 host / 43 core** inputs byte-exact. No production binary
replacement, Runtime/VM restart, ABI or state-pipe change. The full heavier VM
regression remains a separate batch.

#### Native checkout lineage for explicit task reads (test fixture)

The staged Rust owner resolves both sides of an existing task through the actual temporary project index, VM store and worktree registry. It retains the authorized mount plan and open checkout/logical directory identities, then rechecks them before an explicit result read. One- and two-VM route fixtures cover independent checkout modes, generation changes and replacement. The 7 checkout tests passed, along with the prior 8 task-read and 9 mount-plan tests, both opt-in wire tests, Clippy and the release build. The source snapshot contains 119 host and 43 core files at this checkpoint. The projects and stored metadata were real disposable data; current worker/boot and Paseo actor observations were synthetic. No production service, permission, endpoint or guest binary changed.

### Staged native live plain owner console fixed one-shot witness

Explicit trusted bundle-only `offline-live-console-input-fixture`; previous
stopped synthetic console, restart, combined, status and default modes
unchanged. Actual native plain LiveVm serial session moved into an exclusive
retained ConsoleInputGate Arc with exact current authenticated listener
LocalGate and Registry DirectHandle/terminal; old raw writer field remains
None, SSH/bootstrap/mount/bridge/gateway/agent resources excluded. Read-only
console snapshot still observes exact session. Actual owner HTTP input
requires fixed harmless fixture text, current running QMP generation,
valid saved mount receipt and no sticky authority loss, actual shell prompt.
One fixture reservation per generation (before releasing owner mutex), then
existing bounded input writer outside owner lock. Retire/fence and close exact
old Arc before graceful stop/shutdown and after confirmed reap; active
already admitted bytes cannot be recalled, timeout leaves closed generation
(no automatic reopen/retry). Restart fixture remains separate, does not
accept this live resource. No arbitrary user input or new guest/MCP authority.

Focused synthetic native actual socket tests 2/2 plus earlier console gate
6/6 PASS, strict offline native all-targets Clippy and release on exact
direct-assembler/Shell rebase; independent review accepted. Actual trusted
disposable ARM64 HTTP 1/1 PASS 90.697s: two sequential exact generations
of one private overlay. Generation A actual shell prompt, auth/stale/schema/
wrong text and desktop route denied; temporary private mount-revision
invalidity observed in catalog sticky sync_errors, restore exact bytes
then valid fixed probe still denied/no guest marker with same old PID.
Explicit stop/reap/start same overlay with new child and terminal B, old
receipt denied; two concurrent exact fixed probe requests one 200/one
409, actual serial output contains exact guest result marker once (not
present in input echo), replay denied. Final stop/remove, both exact private
transports, owner/supervisor locks and snapshot cleaned. Sole original
production QEMU42044/worker41918 unchanged before and after, no production
activation or ABI/protocol bump. Twelve exact selected private source/test/
packaging files published, ordinary source snapshot 120 host/43 core
byte exact. Full combined suite not repeated by this independent stage.

## Staged transitional native supervisor for the existing Python controller

The ordinary production launcher is deliberately unchanged. New explicit
`launch.py --native-controller-supervisor` is a private **empty disposable
fixture** only: canonical temporary owner fixture root and separate state,
fixed ephemeral `--port 0`, no `--start`, `--open`, extra args, arbitrary
command or real state. Python refuses preexisting state before preparation;
the native supervisor independently validates the pinned private directory
roster (same lock, only current run snapshot, empty optional vms/cache/dispatcher)
immediately before acting. A saved VM, dispatcher job, unexpected registry or
reused run is refused without starting a controller. No ordinary policy/API
changes: the real Python server still has its ordinary authenticated APIs;
the test makes only local readiness connection, no owner/API mutation, VM/SDK
or model calls. This is not a claim that the ordinary server is a new sandbox.

Python packages exactly the existing private snapshot and prepares the reviewed
native executable using the existing offline loader. It execs that native
supervisor with the **same held flock description** and identity, no reacquire
gap or persistent Python launcher/supervisor process. Native validates exact
snapshot/current executable, fixed snapshot server.py and explicit inherited
current CPython descriptor before spawning only that file with `-B --port 0`.
The parent interpreter descriptor is distinct from the lock, canonical same
inode/stat, standard Python basename, owner/root regular single link and
owner execute, no world write/special bits. It is CLOEXEC and handoff env is
removed. Transitional child receives only the existing lock+parent PID,
setsid and Python parent watchdog contract; no native owner's lease socket FD.
The actual controller remains Python and the Rust state worker/core unchanged.

Shared native group supervisor preserves exact direct Child/WNOWAIT ownership,
TERM to leader, verified group cleanup/reap and marker identity; arm marker
before any child, clear only after verified normal completion and exact
snapshot cleanup. After abnormal controller exit even a successfully reaped
known session retains recovery fence and snapshot: this does not prove any
external broker-owned descendants absent and does not broaden process signals.
On abrupt supervisor death the existing Python parent watchdog drains/kills
only its own validated session, while the durable marker remains. No guessed
PID or automatic recovery/cleanup of an uncertain external group.

Interpreter trust caveat: this uses the already-running authorized CPython
interpreter for a disposable fixture, not a new binary trust root. The current
system interpreter is root-owned and group-writable (0775). Descriptor/stat
recheck plus ordinary path spawn is not equivalent to executing the retained
FD, nor a proof of loader/dependency/ancestor closure; a same-owner/admin
replacement race remains outside this fixture proof. Do not make this the
production launcher default until a separately reviewed safe interpreter
trust boundary and ordinary production parity/recovery policy are established.

Independent review accepted the staged scope and fresh-empty root guard.
Private synthetic and current-source rebase native launcher **11 passed + 1
fixed subprocess opt-in ignored**, strict all-target Clippy and locked offline
release clean, existing Python default-supervisor tests **11/11**, new Python
synthetic controller contract **6/6** (actual opt-in skipped). The synthetic
process tests use existing `enable_supervised_owner`, verify exact PID/PGID/SID
and lock inode, normal TERM and crash/launcher-death owner+descendant lock
release with sticky fence; invalid roots/flags, missing/same/wrong interpreter
FD, shell path, server alias, saved job/VM/registry/other-run guards deny.
Separate independently reviewed **actual launcher empty ordinary controller
1/1 in 1.616 s**: native transitional parent, exactly Python controller and
native state-worker descendant, ephemeral local readiness, no desktop key or
VM, TERM/closed listener, exact child/worker gone, snapshot and marker cleared,
global QEMU identities unchanged. No real provider/SDK/VM or user state.
After exact rebase against current source, 17 Python synthetic/default tests
passed and the actual proof remained separately gated (not repeated during
other agents' QEMU checks). Published only eight reviewed source files (six
source-only rollback files), preserved newer live-console fixture modes, and
ordinary source snapshot matched **121 host / 43 core + launch.py** byte-exact.
No production deployment, state-pipe/ABI change or Runtime/VM restart.

#### Production: explicit task status revalidation (state protocol 17, core ABI 18)

The existing POSIX `wait_task` now requires the exact current source bridge and verified project mounts on both ends before and after the scoped Paseo status query. Its native worker compares the actual current task/parent/child, server route, checkout and recorded lifetime. A revoked or replaced route returns no stale summary and does not acknowledge the result. The SDK read stays outside the owner lock; the final owner check and the original journal CAS stay inside it. Report text never goes to the state worker or journal. This is not a new authorization or process-level identity in a full-access guest.

The fixed production snapshot passed 479/524 Python tests (45 opt-ins skipped), 108 Rust host tests (7 ignored) and strict Clippy. A separate real disposable offline guest exercised the managed guest MCP over virtio/FUSE/SSH using the stock dispatch adapter with a fixed, networkless test SDK. A valid read produced one acknowledged result; wrong parent and saved-mount drift during the read produced none. The active v17 snapshot and code-only v16 rollback were verified with the normal launcher. Detached postflight on the Mac: one listener, launcher 69848, controller 69853, Rust worker 69854, QEMU 69963, authenticated owner panel and pinned SSH/Paseo ready. All 24 chat IDs, 5 mounts, 2 worktrees and 12 terminal jobs matched the fresh preflight; no state or user data were restored. The guest binary, core ABI, approval plugins and network policy were unchanged. No real model or host command was requested from a user chat.

The shared source carries the nine source changes as narrow hunks without enabling unrelated staged features. Its exact source snapshot had 121 host and 43 core files; with the additional existing cfg(test) vm_pool_tests.rs supplied only to the separate test tree, the eight native job tests, 22 focused worker/wire/handshake tests, strict Clippy and release build passed. No second restart.

### Combined synthetic project-path mount with pinned SSH and local gateway (staged, V17 rebase)

- Explicit trusted-bundle-only `offline-live-combined-path-fixture` adds the existing narrowly authorized project-root-to-guest mount mapping to the previously verified raw/SSH/local-gateway composition. It reuses the same single private project `RawFixtureReceipt`, one read-write FileServer, exact current mount ACK and sticky gate revocation. No actual user project, identity/device/network transformation, HostText mode, external proxy or provider is admitted. Fixed synthetic path witness checks inverse/ambiguity/literal/unmapped behavior, actual binary and near-boundary bytes without inserting a host root into a guest command.
- First private actual path test failed after correct local file witness because its LF-only marker parser rejected serial CR framing (57.951s); exact cleanup passed. The corrected parser requires both witnessed CR/LF boundaries, exact mode-specific record, no partial first record, prefix/suffix/cross-mode, history loss or substring. Targeted actual pass 63.313s (`CR CR`).
- After V17 deployed, exact 121 host / 43 core source rebase preserves V17 and transitional controller (only five selected fixture files). Strict offline host/core Clippy/release and host3/core2 focused tests passed. Actual exact reviewed native trusted ARM64 bundles: combined path 1/1 63.202s and prior combined raw 1/1 64.193s, both `CR CR`. Each actual verifies current native mount/SSH/gateway scope and held local synthetic witness/revocation, sticky refusal on observed drift, exact reap of private QEMU/broker/peers/transport/snapshot. Sole production QEMU/gateway identity unchanged after each; zero extra private fixture roots or transports. No production deployment or ABI/protocol bump in this stage. Production remains V17/ABI18; ordinary full HostText/provider/permission behavior not claimed in this fixture.

### Bounded ordinary owner project preview (ABI19 staged; V17 state worker unchanged)

- Ordinary `preview-share` previously used native `HostShare` to materialize/export every allowed file to Python, then sorted/count/truncated. ABI19 uses the same native shared Rules traversal with bounded raw entry/path/rule budgets, a first-200 codepoint collector and 8 MiB exact ASCII JSON. Native one-shot read-only preview lease is held through encoding, Python's existing owner+project approval/authoritative index-byte+approved root recheck, and final native root fingerprint/deadline. Busy/oversize/stale results fail closed; no content opens beyond existing ignore rules, no new projection/identity policy, no guest/session/provider authority. Existing 100,000-entry/64 MiB budgets and 90s advisory deadline are not a guarantee against blocking OS calls. Existing unbounded live-share path and explicit Windows behavior are retained;
  the ordinary POSIX preview route exclusively uses bounded scan. State-pipe stays protocol17. Existing staged direct native owner remains separate.
- Common source already held the reviewed bounded scanner, so publication adds only four C ABI preview exports/lease, ABI/version check, thin native adapter and exact ordinary Python route (plus tests). Exact common source stage 121 host/43 core, strict offline host/core Clippy/release and 41 focused tests green, independent rebase review accepted. Eight selected files; unrelated source hashes match.
- Separate *production-scoped* ABI19 candidate uses the exact verified live V17 code-only release (1,632 mode+hash entries), carries only the same shared read-only scanner refactor + module into that older core, and leaves original V17 host executable and state-pipe untouched. Exact eight allowed production changes incl new core .dylib; independent scoped source reviewed. Both old ABI18 and new ABI19 frozen ordinary snapshots verify exact packaging and protocol17 handshake, code-only rollback preserved. Actual normal launcher empty disposable controller 1/1 1.652s: 228 synthetic approved files counted, first200 exact old oracle, auth/removed key denied, exact loaded ABI19 dylib confirmed, ordinary lock/snapshot cleanup. Core70 passed/3 opt-in ignored, explicit Python/codec oracle 3,738 synthetic paths exact, host108 passed/7 ignored, Python scoped default 530 total/484 pass/46 opt-in skips (56.450s), strict Clippy and offline release. Sole pre-existing production QEMU/gateway identity unchanged after every proof; no additional transports or private roots. No real user project/VM/model/traffic invoked. Production remains ABI18/V17 until separately approved supervised rollout (possibly batched with V18); no claim of completed native owner cutover.

### Staged native pinned archive checksum transport (no production deployment)

Explicit trusted bundle-only `offline-live-archive-stream-fixture`, one
owner-authorized fixed synthetic `qemu-fixture-archive-checksum` operation
on exact current VM/terminal, existing offline pinned SSH and retained
Runner. Exact compiled 139-byte local synthetic archive descriptor/digest
before body access, same pinned descriptor through bounded nonblocking
stream/EOF and consumer SHA-256 receipt, source rechecked through ack;
binding failure sticky, one entered attempt per generation; no arbitrary
command, remote destination write, extraction, package install/trust,
real CLI/daemon/provider, or changed production behavior. Actual single
disposable ARM64 bundle fixture 1/1 55.212s; wrong self-described archive,
wrong token/auth/schema, unrelated operations denied, corrected fixed
bytes consumed exactly once, receipt only boolean/size, exact original
production process/transport sets restored. Deterministic sticky and
source-through-ack fault tests separate from actual guest success.

Final reviewed archive-only common rebase 13 files, manifest
`0327b6c44314ebfaca95`, preserving V17/ABI19, combined path/raw, native
transitional supervisor and pre-existing modes. Pinned5/5, archive
selection10/10, strict Clippy/offline release; normal snapshot 124 host/43
core exact bytes. No additional QEMU after rebase and no production
restart/deployment. See `native-archive-stream-prerequisite.md`.


## Live dispatch monitor V18 and bounded preview ABI19


Current verified release: **V18 / ABI19 is live** (one coordinated stop/start from V17 / ABI18). Exact same 24 chat IDs, 5 verified FUSE mounts, 2 worktree entries, 12 terminal dispatch jobs, 25 metadata hashes and 6 expected absent paths. Image and Paseo bundle readiness both stayed true; pinned SSH, guest ELF and installed Paseo plugin verified. Fresh owner authorization succeeded without exposing a token. Detached verification after deployer exit: launcher 84877, controller 84882, native state worker 84889 and sole QEMU 85006 (parent 84889). No real model, host command or notification was issued; no state restore. The frozen prior V17/ABI18 remains the code-only rollback. 

Native monitor now protects the existing dispatch status/notification transaction against lost mount authority during a slow status read; it records status/reserves a possible notification only after a fresh check and a single-use native due receipt. Cache queries are native metadata reads, not downloads, QEMU image content hashing or install permissions. The ABI19 preview lists at most 200 matching paths with the full count and keeps its prior filters; project/generation drift prevents stale listing.

Combined ordinary offline launcher 2/2 (82.957 s): actual disposable guest plus isolated restricted synthetic SDK for current vs revoked monitor, no provider/notify, then a separate actual read-only owner preview. Final combined default Python 492/541 (49 opt-ins skipped); Rust host 112/119 and core 70/73 (7 and 3 opt-ins); strict Clippy green. Initial full run exposed an untyped mock architecture, corrected in test only and rerun. Workspace rustfmt still prefers reordering a pre-existing shell_scope mod directive in the frozen main.rs; unchanged ordering was retained. No claim that all owner fixture modes have become the production controller or that untrusted guests can prove an agent identity.

Shared V18 integration is complete on the post-archive, ABI19 common tree. Publication manifest 88b30201822c4778 covers 22 source/test paths. The actual checkout and the independently reviewed private rebase matched byte for byte; the normal source snapshot contains 126 host and 43 core inputs. The full existing management diagnostics and pinned archive module, combined checkout/raw modes and transitional supervisor were retained. Exact snapshot offline release built, strict host Clippy passed; on the actual checkout 33/33 focused Python tests and native job 8/8 + cache 3/3 tests passed. No second VM restart, commit or push. Next migrations can build against shared state protocol 18 and ABI19.


## V19 / ABI19 live: bounded pinned SSH read diagnostics and MCP schema validation

One jointly reviewed production-scoped V19 freeze moved ordinary POSIX fixed
local SSH readiness/tools/extras reads into the existing native QMP owner.
The authenticated Python route and its existing device/profile/provider
adapters remain. Native admission requires the exact supervised owner,
VM directory, QMP child/generation/current running proof, localhost SSH port,
and pinned SSH receipt; begin/poll/one-shot collect/cancel are bounded and
do not block the state pipe while SSH runs. Observed lock/pin drift invalidates
the exact ticket even if restored; cancellation still drains the owned child,
and cleanup uncertainty fences the existing supervisor. No arbitrary commands,
provider calls, or network/identity policy change.

The same V19 freeze uses Rust for pure MCP argument schema validation while
retaining current transport, discovery, per-tool authorization and fingerprint
checks. Numeric precision and existing validation error semantics were
verified with synthetic differential oracles; the mock broker/state RPC
regression passed 32/32. The production SDK transport remains unchanged;
unrestricted native MCP stdio activation is not claimed.

Exact unified release manifest
`0bea02e8d44ef4c8ad919e908ab69b495569a6182a6f1253e6338f0a9f75b58c`,
1647 entries, old ABI19 dylib unchanged. Actual ordinary isolated stock
ARM64 launcher diagnostic 1/1 (63.203 s): fixed uname/tools/extras, invalid
request and wrong synthetic public pin denied, explicit restored-pin read
worked; exact stop/remove and process cleanup. Full exact unified Python
559 (511 pass, 48 opt-in skips), Rust host122 pass/8 ignored, core70 pass/3
ignored; strict offline Clippy/release. The earlier individual diagnostic
mock failure was corrected only in the stale test to assert the typed
POSIX route, not a production fallback. Independent review green. V19
deployed in one supervised restart; post-deployer fresh owner/worker/guest
verification preserved the 24 chats, 5 mounts, 2 worktrees and existing
runtime metadata. Current sole QEMU PID97838, native worker parent97725.

Narrow common source publication: manifest
`8fca8560935533b63421e738cb47e09271e7273d62d85a314d27ad17d70577b2`,
30 selected paths (18 existing modifications, 12 new), all other 517
baseline entries checked for exact unchanged content, 136 host and 43
core files verified byte-for-byte ordinary source stage. Independent
review accepted exact unified common rebase; startup HELLO19 occurs once;
ABI19, V18 monitor/cache and staged archive, path/raw, and transitional
owner preserved. Native focused diagnostics6/7 (one ignored), retained
SSH/archive12/12, status4/4, MCP schema4/4; focused Python48/49 (one
actual opt-in skipped; 26.458 s), strict host/core Clippy and offline
release green. Common publication did not restart the live runtime.
The complete native owner remains staged, not the production launcher.


## ABI20 / V19 live: native owner-selected directory skill ingestion

Ordinary POSIX directory import now copies the explicitly selected bundle
through native descriptor-pinned source and fresh private-stage FDs. Existing
owner admission, asynchronous job and sole Rust registry transaction are
unchanged; Markdown/binary assets are copied exactly, no ZIP parser or new
dependency, and Windows/ZIP/frontmatter retain their previous behavior.
Native limits: 512 MiB/4096 entries, 32 levels, 1024-byte paths and fixed
128 KiB streaming chunks; exact UCD16 NFC/casefold/category-C policy,
Finder-helper ignore, regular nonlinked entries, stable source/destination
metadata before/after, O_EXCL stage writes and existing secret-name/key-marker
refusal. Only a bounded file-name/size receipt crosses the ABI; no content
is rewritten or new source path/API granted. The previous digit-marker
omission caught by independent review was fixed to match the exact
historical [A-Z0-9 ] rule and verified with PKCS8/123 synthetic markers
including chunk boundaries.

Exact production-scoped V19 freeze: six allowed release changes, 1649 manifest
entries, SHA256 2cf29e31a504a8a7df206b796995a2731fbd7e69f482bd5a57a21e8baeb1d0a7,
unchanged worker 49f5d3a3c8e7ef1dfbf1df2a68b625e77e381d49f74cd3f1aa5c2aa10659faff;
ABI20 dylib f82b0b9ec0dd8a00b4511f029bd5fa91341a315c9725ed110f857b5818cc4177.
Ordinary isolated no-QEMU HTTP launcher actual 1/1 in 2.354s: invalid owner
denied, synthetic digit-marker package failed without registry, staged
files or publication; valid multichunk binary copied byte-exact, native
registry commit, enable/disable, restart and removal, source unchanged.
Focused scoped Python52/52. Full Rust host122 pass/8 ignored, core72 pass/3
ignored, strict Clippy and offline release. Initial Python565 test run had
extra skipped artifact flags; reran corrected guest-dispatch artifact and
the existing two controlled local sandbox and cached Go no-traffic fixtures.
Final exact Python565/517 pass/48 opt-in skips (55.103s); independent source
review accepted. No external traffic or real user files/tools/models tested.

Live supervised one-stop/one-start and post-deployer strict check: launcher
9148 (parent1), controller9153, native state worker9154, sole QEMU9268
(parent9154), native gateway helper9266/9153 and cached Go9267/9266.
Protocol19, ABI20, original 24 chat IDs, 5 FUSE mounts, 2 worktrees,
12 terminal jobs, 25 metadata hashes+6 absences, 6GiB volume/firmware, pinned
SSH/guest ELF/plugin, gateway cache/readiness and authenticated owner
metadata access invariant. MCP registry absent; skills rows/packages/enabled
and assets remained 0. No user state restored and no live skill or model
request sent. Code-only prior ABI19/V19 and exact ABI20 freeze preserved.
Fresh preflight was initially deferred due Mac transport disconnect before
execution; reconnect verification succeeded before the approved single restart.

Common exact publication: nine selected paths, manifest
0460127d5a0cf35e6dd3aa6028cdfb937c69ea10a6134a4a927120dbb6e71480;
486 original source entries verified, all unselected unchanged; 136 host and
44 core normal source snapshot byte-exact, strict host/core Clippy and offline
release, focused native2/2 and Python59 total/58 pass/1 opt-in skip (2.586s).
Independent common rebase reviewed and accepted; all staged V19/ABI19 archive,
path/raw, management/transitional and direct owner modes retained. No second
restart, commit or push.

### Registration admission migration intentionally deferred

Actual synthetic V19 ordinary registration oracle 35/35 and isolated staged
native validator differential 1/1: legacy registration accepts duplicate
keys on distinct mount names, signed/arbitrary-size saved identity ints,
last-wins JSON duplicates, a missing path as visible metadata, and regular
disk file names even when mode/hardlink would fail stricter later native
spawn. Legacy text rejects UTF-8 BOM; staged strict JSON does the opposite
for BOM/duplicates; exact operation/error precedence also differs. Existing
native StateRoot secure metadata/mount receipt and spawn checks remain the
authority. Do not silently route ordinary _register through staged
VmStore.load (extra geometry/marker reads and stricter shape) or weaken
later guards. Replacing only the compatible read-only subset would save
about 15–30 Python lines, not a substantive production boundary. No
registration behavior changed.

Remaining major blockers, by value: (1) production native launcher/supervisor
requires actual installed interpreter/framework/stdlib/dynamic-loader
provenance and fixed import path before a transitional Python controller
can be safely supervised natively; no arbitrary process containment claim.
(2) full production native resource owner needs explicit legitimate
project-content policy parity, not a silent raw/path-only substitute for
ordinary projected mounts. (3) agent/permission ownership belongs in Paseo
with authenticated documented SDK lifecycle; current unrestricted native
MCP stdio descendants have no verified cross-platform crash containment.
Current standalone native owner modes remain staged, not the default.


### Native supervisor loader audit: deliberate production hold

Actual CPython3.14.0 controller/launcher framework code is root:admin
0775 (current user gid80 member); all 30 mapped interpreter/framework
files and all 348 standard-library directories/6121 regular files
examined, excluding site-packages, are group-writable. Fixed cleared-env
-I -S -B probe excludes user-site/environment but retains framework
python314.zip (currently absent, writable parent), stdlib and lib-dynload.
ARM64 Mach-O direct dependencies inspected for 82 installed binaries/
extensions, 92 system/15 framework references, no observed RPATH/other
targets; no future dynamic-load closure claim. Path-before-exec check
cannot certify mutable interpreter/dependency/import paths. No permissions,
installation, new controller, live VM or production supervisor changed.
See native-supervisor-loader-audit.md for exact boundaries and user
decisions. ABI20/V19 remains verified live; staged native owner is
not the ordinary default.


### Native multi-project resource composition (staged, no restart)

Trusted-bundle-only offline-live-combined-multi-raw-fixture generalizes
existing sealed synthetic raw resource receipt to exactly two fixed
distinct RW/RO roots with per-share filters, both actual mount ACKs
required before grant, existing pinned SSH and local gateway unchanged.
Native focused 12 tests, strict Clippy/offline release, isolated actual
ARM64 1/1 62.807s, exact production process/transport sets unchanged.
Replacing only the synthetic RO root sticky revoked both verified mount
ACKs and outbound gateway; restore could not regrant. Exact8 common
source publication 3c200500383f2e188fa2e4, 136 host/44 core source stage;
no user project, identity mapping, external traffic, ordinary default
change, ABI/protocol bump or production restart. See native-vm-owner-parity.md.

## Live V20 / ABI21
Current scoped combined release is live after one authorized and graceful restart from V19/ABI20. Detached postflight after deployer exit verified actual state worker20 and mapped ABI21, exact release/SDK code, pinned SSH, Paseo+guest policy, installed guest ELF/plugin, original disk and fresh authenticated owner capability with no credential output. Same 24 chat IDs (0 inactive errors), 5 FUSE mounts, 2 worktree entries, 12 terminal jobs, 25 metadata hashes and 6 expected absent paths. Sole launcher/controller/native worker/QEMU = 21295/21300/21302/21418. Prior frozen V19/ABI20 is the code-only rollback; no user-state backup or restore. No real model, host command, actual external SDK/MCP request or notification was made.

Standard project registry loading and metadata mutation are owned by Rust using typed per-handle cached projections and exact raw-byte CAS. Removal forgets registry metadata only, does not remove a directory/worktree, rejects saved VM and worktree references; registration and shared updates retain protected-directory and inode checks. Existing Windows branch and explicit read-time historical codec for unsupported *valid* legacy shapes remain; no fallback or retry after an attempted native transaction. The original owner HTTP auth, project mount grants and SDK transport stay unchanged.
ABI21 migrates bounded SDK response validation/projection while leaving the official Paseo TypeScript/JavaScript exchange adapter and actual authorized effects unchanged.
Exact 15-file reviewed scoped delta, combined full Python521/570 (49 opt-ins skipped), native host122/130, core76/79 (8/3 opt-ins); strict Clippy. Combined actual ordinary project owner HTTP2/2 (8.475s) and packaged synthetic SDK4/4 (0.395s), no guest boot or models. Initial synthetic worker mocks expected protocol19; corrected test-only to20 and full rerun passed.

Shared V20 project-index source publication complete: exact 12 paths fingerprint c6d4ef8c7c88e4aa, post-multi-raw staged owner helpers preserved, independent rebase review accepted. Ordinary source package136 host/44 core byte-match, private offline release + actual checkout strict Clippy and34/34 focused tests passed. No second VM restart, commit or push. ABI21 disjoint shared SDK receipt source publication performed in separately coordinated stage.

ABI21 disjoint common source publication complete: 11 exact reviewed paths (5 new, 6 changed), source rebase fingerprint bef1c00f12d0cc63. Ordinary source package 136 host/46 core, 1725 files exact bytes/modes compared to pre-publication snapshot plus only admitted source changes. Private exact normal-source core+host offline releases, strict core Clippy, native focused4/4 and Python59 total (58 passed, 1 opt-in skipped), HELLO20/ABI21 verified. V20 project index and all separately staged multi-raw/skills/path/archive/owner fixture code preserved. No production binary published from common, restart, commit or push.

The native receipt parser is pure and dependency-free, with strict fixed flat JSON for official status/create/cancel/notify shapes, expected route IDs, UTF16 report bounds and effect acknowledgement ambiguity handled by existing durable reservations. Exact create pre-submit negative certifies no submitted child only (workspace may already exist); malformed or lost effect acknowledgements never enable replay or clear uncertainty. Reports are projected only into the originating host caller and existing filter, never the state pipe or journal. Existing SDK subprocess transport is unchanged: the 24 KiB parser cap is after capture, not a new bounded effect transport guarantee. The official Paseo TS plugin and JS SDK remain supported boundaries; direct Rust invocation of a real Node adapter is not admitted until trusted executable, ancestor, loader and transitive module/dependency provenance and daemon principal lifetime are proven. No new public port, broad credential or private RPC.

### Native owner combined two raw projects + dynamic read-only fixture skill (staged, 2026-12-26)

Explicit trusted bundle mode `offline-live-combined-multi-raw-skills-fixture`: existing independent RW/RO raw roots, fixed generated synthetic skill, same one native file worker, pinned SSH and local fixture gateway under a single disposable owner. Requires actual ACK for both raw projects and reserved skill mount; gate initially disabled. Existing sole native skill-registry writer now optionally emits exact registry raw-byte + FileVersion acknowledgement for this fixture, with generated package identity/stamp checked under its exclusive writer lock immediately before publication and after commit; ordinary writer None path unchanged. Only owner-acknowledged enable/disable rebase the combined gateway receipt, removal only stopped; out-of-band exact-looking registry replacement observed sticky-disables grant. Legacy SkillView remains current-registry-authoritative for independently checked per-op FUSE revocation of fixed synthetic content; the combined exact receipt gates owner transition/network authority, not a new FUSE content policy. No real skills/projects/provider traffic/identity transformations. Unsupported projected/dynamic checkout combinations remain rejected.

Actual trusted native ARM64 bundle (pin `7eef0baed930060fdc530ef8b688070e77e40e427250cf4728d21527487211b4`) 1/1 65.261s: both raw modes/filter/bytes, reserved skill ACK and readonly binary asset, old skill FD+directory revoke after authorized disable with network grant healthy, live removal denied, local A/B hold/revoke, exact registry replacement disables gate and restore cannot regrant. Prior 60.891s failure was negative prerequisite HTTP 400 vs 409; corrected status-only. Prior 85.210s failure was strict marker test starting after READY's trailing delimiter; corrected test to retain actual pre-send cursor, exact matcher unchanged, synthetic framing 1/1. All three attempts exact cleanup, sole original production QEMU21418/21302 and gateway21417/21416, all six transport paths restored, no fixture residue. No production deployment. Final V20/ABI21 common rebase only 14 exact files, 538 original/target hashes verified, source snapshot 136 host/46 core exact, review accepted. Focused native 30 passed +1 explicit old oracle ignored (skill8, rollback1, pair8, raw ACK2, marker1, mount6, management4), strict Clippy/offline release, Python synthetic framing1/1, trusted bad pin1/1. Exact common result source manifest d680df8e8ceb5d6a6de5d6a7b83647c32bc25cb318d192d6e87db2268bc2bcda. Production remains V20/ABI21. Next staged prerequisite: one direct dynamic raw checkout + fixed required read-only skill worker; no SSH/gateway during dynamic mount changes until actual generation-bound lease/admission is designed.

### Native owner dynamic raw checkout + fixed read-only skill (staged, 2026-12-26)

Explicit trusted bundle mode `offline-live-dynamic-worktree-skills-fixture`: one native FUSE worker owns immutable required project and reserved read-only skill wire slots, optional exact checkout addition/retirement through existing owner-authorized Git and registry CAS. The marked relay manifest retains required base + skill prefix; appended checkout wire keys and tombstones cannot be reused or remapped, 128 lifetime cap includes reserved key. Raw registry identities exclude only the separate reserved SkillMount; SkillView remains current-registry-authoritative per operation, independent of raw checkout retirement. Checked owner skill mutation receipt only, removal stopped, no ordinary projected/mapped mounts, SSH, gateway, real repo/skill or traffic. Existing raw-only and skills-only staged paths retained. Fixed synthetic command uses pre-command exact witness cursor before attach/revoke, within unchanged 2048-character cap.

Exact trusted native ARM64 bundle without gateway `6f32e9910132535d6cb1063153842a7fdcf89170385c7be901719117fd551bbc`: actual disposable 1/1 50.780s (wrapper 50.927). Required base+skill ACKs, exact actual local synthetic Git checkout mounted and dirty FD retained; acknowledged skill disable revoked its old FD while base+checkout survived, acknowledged re-enable allowed fresh skill FD; exact checkout retirement revoked old FD and discarded dirty data while base stayed writable and fresh skill FD returned exact bytes. Live remove denied, stopped checked remove succeeded. Exact cleanup sole production QEMU21418/21302 and gateway21417/21416, all six original transports unchanged, zero fixture residue. Focused native core dynamic8 + skill2, host dynamic4 + retirement3 + fixed bound1, relay9, all passed. Host/core strict Clippy and Linux ARM64 relay strict Clippy, locked offline release. Non-Linux relay normal-bin Clippy has inherited unused Linux-only code; correct target clean. Final independent static/common exact review accepted all538/13, source-stage136 host/46 core exact, result manifest 0786f6e1e71da46e1d57737b357862fc1753d68b9dda644287e652b7262ee59f. No production rollout; live V20/ABI21 unchanged. Ordinary FileServer projects still require existing HostText semantics; no raw substitution. Next actual migration candidate is reserved ordinary read-only skill packet/descriptor processing only, existing Python registry parser/owner lock and project projection remain.

## Live ABI22 / state protocol20 (2026-12-26)

Ordinary POSIX reserved skill FUSE packets now execute in Rust SkillMount in the existing native stream loop. Exactly one null namespace slot is permitted for the reserved skill key; every normal project namespace is still required and handled as before. The existing Python skill registry validator supplies a bounded exact raw/identity/enabled-ID receipt under the existing private shared directory flock. Native code owns read-only inode/descriptor/packet handling and rechecks the current registry per operation, including already-open FD and directory access; asset bytes never enter the state pipe. No new grants, no static enabled snapshot, no project projection/identity policy change. Windows fallback retained. Native object lifetime is tied to the FileServer thread; normal close joins before drop and atexit finalization is disabled.

Scoped code-only release 1652 ->1654 files, exact10 paths, manifest cdd38d0249e8665f3675c3ca9134b9b1d5e4cbe67a71ad2c605e24176267d9ad; state20 worker SHA unchanged. Actual ordinary isolated stock ARM64 1/1 53.260s (mixed approved synthetic project and skill mounts, raw binary SHA, read-only deny, disable revokes old skill FD+directory, project remains exact bytes/verified, stop/remove and cleanup). First attempt 24.103s failed only test transport naming expectation (ordinary eight-char suffix rather than staged native 32 hex); exact cleanup, narrow test correction, unchanged product pin and independent re-review. Final applicable Python525/575 (50 optional skipped), core77/80, host122/130, offline strict Clippy and release, exact prior shell test binary restored only to private regression to enable same original two restricted synthetic tests. Earlier first host test command used release tree lacking test-only module; paired regression full pass. No real project/skill/provider/network requests. Independent exact guard/source review accepted.

One authorized normal restart, repeated fresh idle/read-only preflight, exact prior code-only ABI21/V20 rollback retained. After deployer exited, exact state20 and mapped ABI22, one detached launcher32480/controller32485/Rust worker32486/QEMU32600, native gateway32598/Go32599. Prior chain gone. Same 24 actual chat IDs/0 inactive errors, 5 FUSE mounts, 2 worktrees, 12 terminal jobs, 25 metadata hashes+6 absences, original 6GiB geometry, pinned SSH, guest/Paseo/dispatch/SDK/plugin and cached configured gateway. Owner auth verified without token output. No live command/model/MCP/notification/state restore.

Common publication selected14 paths only (9 product source +5 tests), all538 original/541 result hashes verified, source fingerprint 5b05369d0fa726ede2db392635dbf570c4c0ef76fcb347c05448951ece4e7b16. Preserved all staged native multi-resource modes and state20/ABI21 prior work. Normal source stage 136 host/47 core exact; private common core/host strict Clippy and offline release, native FFI1/skill2/dynamic8 passed, Python15/16 (one explicit disposable preview optional skip). Independent rebase review accepted. No second restart, commit or push.

## Live ABI23 / state protocol20 + console-close correction (2026-12-26)

Ordinary POSIX skill FUSE receipt reads no longer call Python: the reserved native SkillMount directly opens the already approved private state, skills and bundle directories, reads the current committed registry under the same cooperative nonblocking shared flock, checks owner/regular/single-link/full version/size/path and directory identities before and after the read (also on cache hits), and clears uncertain receipts. Existing native writer and Python owner/UI/Windows parser remain unchanged in authority. Shared Rust strict duplicate-rejecting JSON visitor and registry shape validator reused by writer, ordinary reader and staged reader; writer's old schema/path/error/BOM/encoding/transition behavior preserved. Existing ABI20 importer UCD16 path validator reused. No new writer, guest path or fallback, no asset bytes on state pipe or any project content/identity change. Core uses exact already pinned serde/serde_json features and all15 registry package records from existing host lock, no downloads. Synthetic current Python oracle1050/1057 exact +7 explicitly denied native-writer-ineligible out-of-band signed-zero revision / escaped lone surrogate display encodings; old native staged read and old/new writer Value/error acceptance exact1057/1057, zero native-only grants. Native callback/cache code removed from Python; committed registry flock is now read linearization, not Python thread lock.

Independent correction to an existing intermittent console-close hang (unchanged ABI22 code, initial combined full core test reader blocked in recvfrom while close joined despite old socket timeout/shutdown). Exact synthetic child/serial fixture terminated/reaped and cleaned, direct isolated unchanged ABI22 rerun passed0.24s (intermittent). Fixed native reader bounded poll old100ms tick + per-call MSG_DONTWAIT, closed-state notifications on transient readiness/EINTR/EAGAIN, terminal HUP queued bytes drained; shared socket blocking flags and writer/deadline unchanged. Existing pinned Unix libc made unconditional for no-default native console; no new lock package. Final combined core repeated20x12 console tests /3200 immediate peer-open closes PASS7.832s, full core80/83 (3 optional ignored)0.50s. No skip of previous test. Initial ABI23 actual1/1 54.028s followed by final corrected exact stock offline ordinary ARM64 actual1/1 54.188s (mapped ABI23 core and new state20 worker, both mixed approved synthetic mounts ACK, binary exact/read-only/old skill FD+directory disable revoke and project unaffected, real console, stop/remove and cleanup). Original QEMU/gateway and six transport paths restored exactly each run, no residual fixture. Final full Python526/576 (50 optional skipped) in56.146s, host122/130 (8 ignored) 2.22s; strict offline Clippy/release and no-default check green (three inherited inactive warnings).

Exact prior ABI22 code-only rollback manifest cdd38d0249e8665f3675c3ca9134b9b1d5e4cbe67a71ad2c605e24176267d9ad (1654 entries), final combined scoped release1657 exact20 changed paths manifest36caa41a612a8c221d6177396afed0a999f57ce369b991378003d31a06bfef2f, coreaac65e643b5491e4f7e8841d3e0d995c50f5b72327e1da11002c708eb9789e01, rebuilt workerf625ca27869723dcb44502ea94d69c78988c2d93bbb7c717473206d616f8bad4 HELLO20 unchanged. Independent product/freeze/rollback review accepted. One authorized graceful normal restart; exact fresh idle gate, code-only prior kept, no state copies. After deployer exited independent strict postflight: detached launcher42009/controller42014/worker42015/sole QEMU42127, native gateway42125/Go42126, old chain gone. Same 24 actual chat IDs/0 inactive errors, 5 FUSE mounts, 2 worktrees, 12 terminal jobs, 25 metadata hashes+6 absences, original 6GiB geometry, pinned SSH, guest/Paseo/dispatch/SDK/plugin, owner authenticated read-only and configured gateway status. No live command/model/MCP/notification/state restore.

Common publication selected22 exact paths, all541 original/544 result hashes verified, source fingerprint40b6616303beb77c2e5cd6f80fbf482b6f5b6b54f043233bea00d3827a87b3b8. Preserved all staged multi-resource owner modes and prior host state20. Normal source stage136 host/50 core exact; private common core/host strict Clippy/offline release, no-default common guard exact staged Git export (default preserved), native console12/receipt2/dynamic8/host skill8/strict2 tests and Python16/17 (one explicit disposable preview optional skip) passed. Independent common rebase review accepted. No second restart, commit or push.

### Remaining boundaries and recommended endpoint

The live code-only package still contains about 13,790 nonblank/noncomment Python lines across70 files (includes explicit Windows/test/lab/legacy fallback and adapters, not an active-code percentage). Actual native ownership now covers VM registration/state, project registry and mount transactions, NoCloud seed/QCOW2, QEMU/QMP and console/bootstrap primitives, typed SSH diagnostics, gateway child and port-forward lifecycle, project file descriptor/raw/mutation handles and worktree semantics, full reserved skill FUSE read/registry receipt, directory skill ingestion and transactional registry, MCP registry/schema/bridge approvals and dispatcher job/monitor journal, strict SDK receipt parsing. Go dataplane and supported official Paseo TypeScript/JavaScript plugin/SDK remain their own boundaries.

Remaining ordinary Python responsibilities are primarily controller/HTTP/auth/composition (server.py, launch.py), lifecycle/VM adapters (qemu_preview.py, vm_settings.py, vm_backend.py, owner_state.py, native/state_worker.py), current project projected-content coordination (live_files.py, host_text.py), actual external MCP transport/policy scope and existing official SDK calls/lifecycle (host_mcp.py, paseo_runtime.py, paseo_dispatcher.py), owner skill display/text/ZIP/frontmatter (skill_registry.py, skill_bundles.py), explicit Windows fallback and other external tools. The staged single-process native owner with trusted bundle, raw/path/skills/dynamic worktree/network/SSH resource proofs is not a production replacement: ordinary project semantics still require existing projected content behavior; no silent raw substitute. Native launcher transition to existing Python controller is blocked by interpreter/loader provenance; arbitrary external stdio MCP peer containment across owner/guardian death is not proven. Official JS SDK transport remains approved. ZIP parser migration without a mature audited cached dependency is not justified; x86/Windows real platform parity remains unverified. No further meaningful safe isolated production migration is currently identified without changing these boundaries. Prefer stability and an explicit later architecture decision over more tiny FFI/RPC wrappers or eliminating languages for their own sake.

## Staged typed ordinary workspace owner (2026-12-26)

The existing stopped native owner entrypoint now uses reusable `owner/workspace.rs` typed project/VM commands, rather than translating management into fixture-only branches or state RPC. It uses one StateRoot, V20 Session and owner permit; same exact approved project rows with raw/physical recheck after mount preparation, no blind reload/retry or extra writer. Project catalog/add/remove, VM catalog/create/hardware/network metadata/shares/resize/remove and stopped SSH info are supported. Nondefault projected profiles, host commands and live resources still fail closed. No HostText substitute or identity transformation. Explicit limitation: no cross-file atomic CAS against hostile same-UID mutation between final checks and mount commit; exclusive cooperative owner serializes normal writers.

Actual isolated native-vs-Python ordinary launcher differential 1/1 22.257s; trusted direct native bundle vs Python oracle plus legacy stopped regression 2/2 17.738s (native side no Python process/compiler). Synthetic projects, exact metadata, authorization/stale rejection/no replay, VM disk resize and cleanup; no guest boot or traffic. Full common Python531/613 (82 optional skipped), core91/94; first parallel host run had one unchanged synthetic checkout flock WouldBlock, exact isolated retry passed and full serialized host259/278 (19 ignored) passed15.12s. Strict Clippy/offline native build; source-stage137 host/50 core exact. Independent exact review and common publication all544 originals/545 results, selected9 only, manifest726bc0564d0b944142a39cf41dcbfe59bfdfd77497516557ebf021a919a36187. Original production ABI23/V20, QEMU/gateway and six transports unchanged, zero disposable roots. No production rollout, commit or push. Next: ordinary bounded approved project preview and exact catalog/state shape in same native owner, not additional permanent fixture branches.

## Staged unified RuntimeOwner with ordinary bounded preview (2026-12-26)

One RuntimeOwner now owns the existing LivePool, StateRoot, exact V20 cached Session and Index, reviewed relay and one preview lease; constructor requires the same Arc StateRoot as the pool and inherited exact supervisor. Catalog uses a common ordinary state snapshot separate from synthetic fixture observations, with final owner and Session rechecks, no fake capability availability. Existing native stopped HTTP entry adds ordinary approved read-only project preview for the exact cached key/filters, retaining supervisor/session/root/physical receipt through bounded scan, ASCII JSON and final deadline. No caller path/content, new writer, projection or grant; explicit fixture parent remains required. Drift during unlocked scan denies result and next owner request clears stale cached Session if still drifted. Existing fixture modes and default production remain unchanged.

Actual ordinary native-vs-Python stopped launcher3/3 38.968s and trusted direct native bundle3/3 22.283s (pin20de95e510c48f228c4f0379b1bb7971645cbd45ca407292c5c3ceab7c869caa), same separate synthetic roots, exact ordinary catalog/row fields and stable values (actual allocation/ports excluded, unsupported capability false), bounded first200 names, raw ASCII JSON, changed physical folder/stale index/auth/revocation denial and cleanup. No guest boot or traffic. Host259/278 serial (19 ignored)14.83s, strict Clippy/offline native build, unchanged core ABI23, host SHA045cc1860a5bdaebd2a46dc3b9d93d8638b524e58b45e34422ed70ed38843ce5. Initial Python suite had wrong test artifact ELF vs Mac-native shim; corrected first run one unchanged synthetic port-forward 0.1s scheduling sensitivity, exact prior+candidate paired10/10 passed; final exact corrected full Python531/614 pass (83 optional)90.874s, no test changes/skips to conceal failure. Original production ABI23/V20, QEMU42127/42015 and gateway42126/42125, six original transport paths and zero fixtures unchanged; unrelated Multipass existed earlier and stopped independently during final run, no action by migration. Independent exact review and common publication all545 originals/546 results, selected9 only, manifest02159b3ca37a8f38253da1bdbb7d3bb899dbeb46c600a4143339ed54cdc548c6, source138 host/50 core exact. No production deployment. Next explicit supported native typed VM lifecycle and ordinary offline restart without extra caller terminal, retaining exact internal generation and old fixture compatibility; no silent raw substitution for existing HostText.

## Python cleanup in the working tree

For each Rust cutover, remove the replaced Python implementation, unused adapters, imports and launcher entries in the same change. Test the ordinary packaged call path and retain negative cases. Keep outstanding platform and test dependencies explicit. See [runtime instructions](../../runtime/AGENTS.md).

- Deleted the guest Python MCP dispatcher. The Rust shim now runs the stdio tests. Frozen schema and response checks cover the old contract, and Rust tests cover scope, denial, catalog and polling behavior. The disposable approval fixture keeps only its bounded wire probe. Existing install hashes and plugin migration checks still recognize prior installations.
- Removed the second VM configuration, pending-device, region and bootstrap implementations. The existing Rust ABI provides decisions and renders commands across platforms. The serial transport remains platform-specific. The lifecycle harness compares the Rust FFI with frozen Python result digests and standalone Rust output.
- Removed the duplicate project mutation and descriptor code, Python seed-copy routine, unused forwarding helpers and duplicate SDK effect/status parsing from product code. The differential status reference lives in tests. Projected edits still use HostText.
- The POSIX launcher now stages an explicit root file list. Diagnostic CLI files remain available from the checkout. Windows and standalone test adapters for console, dispatcher journal, network and skill mounts are excluded from POSIX snapshots. No production restart or change to owner state, ABI or state protocol.

The last deployed private copy had 70 Python files and 13,790 nonblank lines excluding comment-only lines. A new macOS source snapshot has 63 files and 11,903 such lines. These are package counts, including adapters. They include differences between the prior deployment and this checkout. Reproduce from the runtime directory with the following command.

```sh
python3 -B - <<'PY'
import launch, tempfile
with tempfile.TemporaryDirectory() as root:
    files = list(launch.snapshot(root).rglob("*.py"))
    print(len(files), sum(1 for path in files for line in path.read_text().splitlines()
                          if line.strip() and not line.lstrip().startswith("#")))
PY
```

Verification on macOS ARM64 used an isolated copy with locked offline release binaries and the normal launcher tests enabled. Python discovery passed 535 of 608 with 73 optional skips, including successful disposable offline QEMU startup, snapshot checks and guest dispatch ELF packaging. Two launcher tests originally assumed source packaging. Both passed separately from source, then the prebuilt path was checked against the exact worker and library bytes. Rust core passed 91 with 3 ignored, host 259 with 19 ignored, guest dispatch 11 with strict Clippy. All 5,572 lifecycle cases matched the pre-deletion baseline. No real user VM boot, Windows execution or production rollout. The next native owner step remains typed lifecycle and offline restart.

## Core ABI24 in the checkout, state protocol 20 (2026-12-26)

The ordinary launcher still runs a Python controller and a Rust state worker. The checkout requires a matching ABI24 core. The existing Mac deployment running the shared development VM stays on ABI23. The writable re-lyra mount exposes the current checkout independently of that deployment.

- The ordinary VM backend calls lyra_vm_transition. Rust sequences observation, shutdown, cleanup, spawn and bootstrap rollback. Python still performs preflight and holds the resource adapters. Failed shutdown retains the child. No Python retry path exists.
- Removed the Python ps invocation and parser. Both catalog paths use core/src/vm_usage.rs. The ordinary Rust console and the Windows serial adapter use the same Rust boot evidence cache. Python still projects the catalog and records file-service errors.
- Removed the Python direct QMP parser, ticket loop, shutdown policy and POSIX probe/smoke implementation. The standalone host and direct transports share core/src/qmp.rs. The Windows and lab binding native/qmp.py remains in source and is omitted from POSIX snapshots. qemu/qmp.py retains the worker channel adapter. The staged POSIX snapshot now has 62 Python files and 11,716 nonblank, noncomment lines.
- A verified offline-live native bundle can restart a plain guest using its current generation under the owner lock. The separate explicit-terminal fixture retains its stale-session rejection. This does not promote the staged owner to the production launcher.

On macOS ARM64, 12 before/after lifecycle traces and the probe/smoke JSON matched. Both pinned-bundle restart tests passed. Python discovery before the final shared boot cache passed 540 tests with 74 skips. After that change, 45 focused tests passed, as did a real start/restart/stop through the normal isolated launcher with a verified read-only project, stale terminal rejection and CPU/RSS checks. Core passed 93 tests with 3 ignored, host 257 with 19 ignored. Both strict Clippy runs and 5,572 synthetic provisioning comparisons passed. Windows was not run.

Next review the duplicated region table and hardware validation in runtime/qemu/vm_settings.py against native/core/src/vm_lifecycle.rs and the native host catalog. Preserve the existing localized errors, ordering and strict input types.

## Checkout requires ABI25, state protocol 20 unchanged (2026-12-26)

Source changes only. No deployment, restart or live guest operations.

- The ordinary create, configure, reload and catalog paths now call the core VM lifecycle module. The single ordered set of 26 presets drives both catalogs, the fixed region script and the console locale export. Removed the Python table, the native owner's separate whitelist and its regions.json file and staging entry. The execution callback now receives the complete export command from Rust.
- CPU, memory, SSH and bridge type checks for hardware settings use the native validator. Python tags non-integers and non-booleans before ctypes conversion to prevent truncation and bool/int coercion. CPU errors precede memory and device errors. Request shape checks, profile validation, historical hardware.json decoding, pending-list validation and durable marker effects remain in Python.
- The controller, SSH aliases, checkout registry, bridge, dispatch journal and native owner share the registered VM identifier predicate. The generic minimal image CLI retains its separate broader image name grammar. The disk size guard used by the CLI and controller is shared with native disk provisioning and owner management.
- Removed the Python host ELF parser from guest/relay_release.py. Core now checks the guest relay and dispatch files during staging and selection on both supported architectures. Release bundles reuse the program-table checks with the stricter executable-type requirement. The guest-side installer still checks the delivered dispatch bytes independently. Offline build orchestration and compression remain in Python. No new Python fallback or platform-specific exclusion.

Mac Host Shell verified the source snapshot byte-for-byte against 52 core and 137 host inputs, compiled all 62 staged Python files (11,692 nonblank, noncomment lines), imported the staged controller and checked the source catalog against the frozen ordered UTF-8 digest. Seven compiler-independent packaging and failure tests passed, including unavailable-core denial before a hardware write. The initial pre-change command expired twice. The snapshot and source checks do not establish native runtime parity.

Native verification is still pending. Host Shell exposed Python 3.14 but no cargo, rustc or rustfmt and no project-local offline registry. Its temporary HOME does not expose the rustup installation used for previous ARM64 builds. With an approved toolchain and cache, run both locked offline Rust suites and strict Clippy, then test_vm_settings, test_vm_hardware_state, test_vm_backend, test_guest_relay, test_native_core, test_bounded_preview, test_worktree_store and test_dispatcher_journal plus native/core/tools/test_vm_lifecycle.py. Verify the isolated launcher with matching ABI25 before any deployment. Windows execution is unverified.

## Checkout requires ABI26, state protocol 20 unchanged (2026-12-26)

Unbuilt source changes. The owner requested a local backup and a deferred combined test run. The project root archive `runtime-before-next-migration-abi25.tar.gz` preserves the previous Runtime tree, including 175 original Python files and earlier uncommitted edits. It excludes build and dependency caches. The [verification checklist](runtime-verification.md) records its digest, exact scope, offline commands and failure cases. Keep this archive outside release packages. No Python source file was removed in this stage. Prior Python implementations are retained in the archive and are never selected by the launcher.

- Core `vm_network.rs` owns the legacy stored-mode decision, SOCKS5 grammar, UTF-8 credential lengths and authentication bytes. The controller's SocksProxy adapter, native VM registry and direct gateway binding share this parser. The broker still checks the private serialized request, and the controller still owns JSON loading, network changes and the existing Python socket transports. No new egress or credential publication.
- Core `vm_image.rs` supplies both pinned Ubuntu Minimal releases, filename and recipe data for the CLI, ordinary controller, cache status and native owner. The old Python PINNED dictionary is now obtained lazily via image_pins(). The standalone and Windows disk readers use the same Rust QCOW2 prefix decoder as the POSIX provisioner. The POSIX provisioner retains all additional descriptor, backing, geometry, feature and transaction checks. Standalone file copying, hashing and qemu-img invocation remain in Python.
- The ordinary file presentation profile and owner metadata reader now share the Rust username, hostname and temporary-directory checks. Python still validates the profile container and IP/MAC maps, and handles projected content. The new comparison tool is test-only. It requires an explicitly selected trusted original tree. The staged snapshot includes the new Rust sources and no archived code.

No new Rust build, test result, isolated guest run or deployment is claimed for ABI26. The earlier ABI25 verification gaps remain open. The running VM, Paseo and serving Runtime were left untouched.

## Checkout requires ABI27, state protocol 20 unchanged (2026-12-26)

Source changes only. The local archive `runtime-before-next-migration-abi26.tar.gz` preserves the previous Runtime tree and all 176 Python files, including uncommitted changes. The ABI25 archive remains intact. No Python source file was deleted. The [deferred verification checklist](runtime-verification.md) records both digests, extraction into separate directories and the combined offline run. Neither archive nor the comparison tools are part of the launcher snapshot.

- The ordinary hardware reader uses core defaults, key-set and pending-device checks shared with the native VM store. Python still decodes owner text and JSON for locale, BOM, repeated-key and error compatibility. Legacy settings keep insertion order and repeated pending entries. The native owner keeps its strict decoder and error order.
- A single Rust hardware update orders the SSH bootstrap marker, key preparation, actual marker observation, pending-device changes and publication. The Python controller supplies synchronous I/O and updates its in-memory record only after success. The direct native pool still compares the admitted bytes and directory identity before writing. There is no retry through the archived code.
- Rust controls lazy region polling, the deadline, clearing pending state and recording the outcome. A failed durable commit yields error. The controller supplies console evidence, the clock and the storage operation. The configure and region_poll callback signatures changed together with the ABI guard.
- Core `vm_seed.rs` contains the NoCloud user-data renderer moved from the POSIX provisioner, mount asset descriptions, network config and the ordered ASCII formatter for VM metadata. The standalone and Windows paths now call it through the core. They retain guest relay packaging, standalone metadata and share files, and ISO invocation. Valid inputs keep the original format. Invalid relay, network or SSH documents now also fail on the standalone path under the worker's existing schema. Only the native host can pass a reviewed status fixture. The controller ABI cannot select it.
- Added Rust and Python cases for error ordering, hardware publication failures, exact locale commands, region status, seed input checks and snapshot loading. The comparison tool exercises archived hardware loading and all four seed files across 24 synthetic combinations. The lifecycle harness retains its frozen digests.

No Rust compilation, automated tests, isolated VM execution or deployment was performed for this checkpoint. The ABI25 and ABI26 verification gaps remain open. The running VM, Paseo and serving Runtime were left untouched.

The same ABI27 source checkpoint also moves local SSH public-key parsing, OpenSSH path quoting, client configuration and loopback known_hosts formatting into `vm_ssh.rs`. Both normal controller and POSIX state owner use it. The controller retains legacy str.split separators and the POSIX reader keeps its existing narrower definition. The controller renderer now enforces the same 1024–65535 port range as the loader and rejects invalid UTF-8 paths. Private file checks, key generation, per-platform publication and SSH process execution stay with the existing owners. No state wire change. The archived SSH comparison uses synthetic public text only and never starts SSH.


## ABI27 build repair and bounded verification (2026-12-27)

The later VM-authored ABI24–27 checkout was retained, not replaced by the earlier isolated lifecycle prototype. On macOS ARM64, fixed the native catalog's unhandled RegionStatus::Other (reject unrepresentable legacy text rather than reporting a false status) and included vm_pool_tests.rs in the source snapshot manifest. Added a narrow regression test for the native status mapping. Only these three files were published after matching their before/after SHA-256 digests; no production deployment, VM restart, commit or push.

- Core and host locked offline release builds and strict Clippy --all-targets passed; source snapshot includes 56 core and 138 host files. Focused Rust tests 25/25, Python tests 30/30 (two Windows-adapter modules copied only to the test tree). 2,704 fixed differential comparisons for hardware (2,560) and region polling (144) matched. These are bounded checks, not the entire regression matrix.
- The ordinary launch.py started with the corrected prebuilt pair: root HTTP 200, unauthorized API 403, authorized empty VM catalog 200, exact ABI27 binaries, clean shutdown. No guest boot was part of this check. Windows and x86_64 are unverified.
- Retain the ABI25/26 archives and continue the deferred verification against the new slice. Separately test a disposable ordinary offline guest through the real launcher when existing cached resources and disk space allow.

ABI27 live ordinary launcher acceptance: passed in 141.9 s using an isolated data root, cached verified ARM64 Ubuntu image, no network/SSH/bridge or project mounts, and ordinary POST /api/project. Create, real serial login + ready, restart with new PID and generation (stale console returned 409), stop, change from 1 to 2 CPUs, boot again on same overlay inode, stop/remove. Test QEMU gone; pre-existing unrelated QEMU identity unchanged. No production deployment. Windows/x86 remain unverified.


## Native stopped-VM removal, ABI27 / state protocol 21 (2026-12-27)

Source-only publication. The existing Rust state worker now admits ordinary stopped VM deletion only under the exact supervised root and launcher lock and after QMP generation release. `vm-check` returns a directory identity held through registration and exclusive creation; `vm-remove` requires that identity and uses the existing checked tombstone operation. Normal deletion and best-effort rollback after failed creation are separate; an uncertain worker/ACK is not retried through Python. Windows/state=None keeps its prior implementation. This is not a full native controller cutover; Python still owns ordinary VM lifecycle admission and metadata orchestration.

Protocol handshake 20→21; core ABI27 unchanged. No new dependency. 14 source/test paths changed, exact before/after hashes verified against candidate manifest be2066dd9e89f9faae89229cd1fe19753763af98c066406178ec3882daa02aec. Source inputs 56 core/138 host. Strict offline release and Clippy, 2 focused Rust and 13 Python tests passed. Supervised diskless QMP checks rejected foreign root and unreleased child removal. Actual ordinary isolated ARM64 HTTP run 51.8 s: failed creation rollback, successful creation/serial login, running removal rejected, stopped replacement directory rejected with both original and replacement preserved, unauthorized denied, original disposable VM restored then removed; no tombstone/QEMU remains; pre-existing unrelated QEMU identity unchanged. No deployment, production VM change, commit or push.

Limitations: existing 15 s IPC deadline and fail-closed recovery semantics; a hung filesystem may leave recovery material. The cooperative local supervisor and directory checks are not a guarantee against a malicious same-UID process racing filesystem operations. Unsupservised POSIX lab state is not allowed destructive operations. Windows/x86 not tested.


## Native disk jobs, ABI27 / state protocol 22 (2026-12-27)

Source-only publication. The existing supervised state worker admits stopped VM disk preparation and growth, reserves the root/name/owner/ticket, and performs the fixed disk operation in a separate Rust thread on pinned descriptors. Only the main worker publishes image metadata after exact directory and geometry checks and raw previous-byte CAS. New-image manifest is generated in Rust; legacy grow JSON decoding/encoding remains in Python to preserve existing unknown fields and number semantics. No ordinary provision-disk-* helper commands or vm-disk-commit RPC remain. Pending jobs reject conflicting named mutations and close; unknown completion/EOF is fail-closed and not blindly replayed. The existing fixed qemu-img and disk geometry checks are retained. Windows/state=None is unmodified.

Core ABI27 unchanged; handshake 21→22. 15 changed and 2 new paths verified against manifest SHA256 99c2958fc5ad9e781b994e79fcd739b514ae8533aa792c03f1046f959ade312a. 308 common source inputs independently compared, exactly the 15 declared differences. Snapshot 56 core/139 host. Strict Clippy, locked offline release, 10 focused Rust and 18 distinct Python tests passed, including other reads while disk work is pending and EOF during work. Actual ordinary isolated ARM64 HTTP 51.7 s: corrupt cached test copy rollback, exact canonical manifest, old BOM rejection, growth 6→8 GiB with same overlay inode and exact legacy Unicode/large unknown fields preserved, real Ubuntu serial login/ready, removal refused while running, final stopped remove. Existing unrelated QEMU unchanged; no test QEMU or tombstone remains. No deployment, external network use, commit or push.

The full ordinary Python controller, complete regression suite and Windows/x86 remain unverified. Keep uncertain disk recovery material and the source rollback; continue native owner consolidation rather than adding unrelated wrappers.


## Persistent Native Local Runtime, ABI27 / V22 / bundle v2 (2026-12-27)

Source-only milestone, explicit opt-in, not the default or a copy of existing Runtime data. A persistent local storage class may only be initialized in an empty private directory under both existing supervisor and owner locks. The marker pins root and both lock inodes and itself; reopen and ongoing owner admission recheck them. Incompatible artifacts and saved records are rejected, as is a surviving recovery fence. The updated ordinary Python launcher and old-mode Rust StateRoot both reject the new marker before modifying state. Previously deployed binaries predate the marker; never point them at a Local root. No automatic import, fallback or conversion.

The same typed RuntimeOwner and LivePool now provide native HTTP catalog/project metadata CRUD, offline VM create/start/stop/restart/resize/hardware/remove and read-only console. The standard UI default profile is accepted; custom profiles, shared projects, mounts, networking, SSH, bridge, console input, external MCP and agent tools are rejected. The UI displays an explicit Local banner; some unsupported controls remain visible but the backend rejects them. Folder picker is not provided.

Bundle format v2 has an exact 11-asset layout without guest dispatch, gateway, shell or status fixture; existing v1 and v2 verifiers reject one another. Only a pinned verified plain bundle is admitted. Explicit launch: build-local-owner-bundle INPUT BUNDLE, then LYRA_DATA_DIR=NEW_PRIVATE_ROOT BUNDLE/native/lyra-runtime launch-local-owner-bundle BUNDLE PIN NEW_PRIVATE_ROOT 8766. The root must already be a new empty canonical private directory, separate from existing Runtime state and bundles. Existing trusted public image cache is prepared explicitly; no download was performed.

ABI27/state protocol22 unchanged; package format v2 distinct. 13 changed and 4 new source paths, manifest ea0bd0a80f8e0c8dbb2d58a7eff654a220df0f0f3b88d0c6218881db76e39674; 307 common source inputs independently compared, exactly 13 declared differences. Snapshot 56 core/142 host. Strict Clippy/offline release, 2 focused Rust and 16 Python tests (3 Local opt-ins, 13 ordinary V22) passed. Real isolated macOS ARM64 bundle acceptance 96.5 s: three native-only launches with no Python process in the supervised tree, project and VM persistent, actual Ubuntu login/ready, restart and stale terminal 409, grow 6→8 GiB and CPU1→2, same disk inode after reopen, incompatible saved records and stale lock/marker rejected, unauthorized/unsupported requests rejected, current Python and previous-mode native owner refused the Local root, fixture cleanup, pre-existing unrelated QEMU unchanged. Local acceptance used only disposable state.

No production deployment, state migration, commit or push. Full Paseo/agent workflow and ordinary Python controller are not yet replaced. Keep the existing installation unchanged until separately verified functionality and cutover exist; Windows/x86 remain untested.


## Native owner directory skill import, ABI27 / V23 (2026-12-27)

Source-only publication. Standard POSIX owner-selected directory skill import now uses a single state-worker transaction: validate the canonical source and pinned directory, bounded background copy to a private stage, parse Markdown metadata and normal skill slug, seal exact stage-entry identities/versions, and publish using the existing registry lock/rename/CAS and current revision. Disabled by default, empty providers, no agent execution or permission change. The existing ZIP parser remains Python and cannot fall back to a directory after a race; Windows retains its explicit prior path. The Python FFI directory-ingest adapter is excluded from the ordinary/source-only launcher snapshot but retained in source as a test oracle. Python still handles HTTP auth/job presentation. No new dependency.

ABI27 unchanged, state protocol23. Manifest 78c83219a2ab27306fbafa947ae31cac3d2baedf55193319461a51ac3f62b898: 14 changed + 6 new paths, 319 common scoped sources independently compared, exactly 14 differences. Snapshot 56 core/146 host. Strict host/core Clippy and locked offline release passed, 3 focused Rust and 46 Python tests (25.6 s, no skips). 23 metadata parity examples and raw registry/tree digests; 2,166-entry Unicode16 NFKD-to-ASCII skill-slug table checked against local CPython16. Same-size file edit, swapped stage, stale ticket, quotas and concurrent registry publication rejected. This is not a guarantee against arbitrary hostile same-UID mutation between checks. Ordinary launch.py authenticated owner HTTP on ephemeral port: directory + ZIP imported disabled, wrong key/origin and symlink/alias denied, source/external synthetic sentinel intact, private file permissions and clean removal/shutdown. No agent, guest or external call; unrelated QEMU unchanged. Two protocol-version expectation-only test modules were updated but not separately rerun; old worker rejection and actual V23 handshake were tested. ZIP remains Python; Windows branch dispatch only tested, not Windows execution. No production deployment, commit/push.


## Typed native skill registry, ABI27 / V24 (2026-12-27)

Source-only publication. Standard POSIX owner skill list/save/enable/remove and ZIP staged-row commit now use a typed Rust transaction with the same retained flock, revision decision, validation and existing CAS/rename. The previous caller whole-registry snapshot/proposal RPC is removed from the production pipe; existing internal test/transaction helpers remain. Normal directory import returns the same native owner view. ZIP decoding remains Python; metadata commit accepts only the pinned private stage and one validated disabled row. Builtin restrictions, disabled-on-change, no-op behavior, provider defaults, caps and revocation preserved. Removed packages become hidden first; exact pinned tombstone cleanup is correlated and native, no Python path deletion after commit. No new access roles, execution or agent launch.

ABI27 unchanged, state protocol24. Manifest SHA256 86c08ce0c10460f10d5ec56c2650013e11b299702db579a9e40bc735e6ba7d19: 15 changed + 2 new paths. 325 common source inputs independently compared, exactly 15 changes. Snapshot 56 core/147 host; production Python net −28 source lines plus elimination of whole-registry interpretation/proposal/revision and tombstone deletion from POSIX owner path. Strict Clippy/offline release, 10 Rust and 53 Python tests (32.4s, no skips) passed, including 64-row cap, max revision/no-op and serialized 512 KiB cap, exact metadata, owner-only authenticated HTTP CRUD + directory/ZIP import, revocation and no guest/agent launch. Stale tombstone replacement denied, malformed cleanup fails closed with existing committed-but-unclean error; no arbitrary same-UID mutation guarantee. Two protocol-version-only expectation tests updated but not separately rerun. Existing unrelated QEMU unchanged; no production deployment, commit/push.

Next substantive boundary: approved mature pinned ZIP decompression dependency absent from offline cache; avoid hand-written archive decoder. Ordinary full Runtime still uses Python HTTP/launcher for unported integrations while Native Local is an explicit tested native-only subset. Before full cutover, define supported native owner scope and test Windows/x86, preserving JS Paseo adapter. Do not accumulate trivial wrappers or implicitly adopt existing state.


## Native ZIP skill import, ABI27 / V25 (2026-12-27)

Source-only publication after explicit owner approval of the ZIP library. POSIX directory and ZIP imports now use a single native package-ingest job and existing registry transaction; the caller-proposed staged-row RPC is removed. Pinned zip 9.10.1 (MIT, MSRV 1.89) with default features off, flate2 1.1.11 with miniz_oxide only, lockfile includes the needed transitive dependencies. Verified official advisories and compatibility as of this checkpoint. No extraction API or handwritten decompressor; bounded classic central-directory/local-header preflight and streamed CRC verification through the library, descriptor-relative stage writing, exact final receipt and reuse of the private stage seal. Discarded entries are also limited to declared size + 1 and must read exact-size EOF to verify CRC. The normal POSIX snapshot no longer ships the legacy Python decoder; the 305-line legacy module remains only for Windows and comparison tests. No silent POSIX fallback.

Supported skill ZIP formats: Stored and DEFLATE, classic single-disk archive. Intentionally unsupported: rarer compression codecs, ZIP64/multidisk, encrypted archives and ambiguous/malformed metadata; explicit error. Explicit UTF-8 language bit, otherwise CP437, with collision/path/link/special-file checks, caps, CRC, overlap and source/stage identity validation. No skill is executed or enabled automatically.

ABI27 unchanged, state protocol25. Manifest SHA256 9353d5323bffe345d6a3dda15a44a9e6770baa0f123c0b65e280b2c810063853: 24 changed plus 3 new source files; 327 common scoped sources independently compared, exactly 24 differences. Strict Clippy and locked offline host/core release, 14 Rust and 60 Python tests passed (28.870s Python, no skips). Ordinary isolated launch.py HTTP authenticated directory/ZIP import, refusal of unsafe input, CRUD/disabled/no-op, source-only snapshot, CRC/forged size bounds and directory zero-length checks succeeded. Windows branch mocked, Windows/x86/Linux execution unverified; no broad unrelated tests, no agent/guest launch or production deployment. Existing working Runtime untouched.

## Candidate ABI27 / V26 — project approval and native Local packaging

On POSIX with a typed project index, ordinary server.py now sends the exact cached index bytes and requested entries to the existing supervised state worker. VM create, share configuration and preview use the same Rust key/mode/filter parser as the direct owner. Up to 128 entries per request. Reject duplicate keys, caller paths, stale session bytes and changed directories. Hold directory descriptors together through response serialization and recheck paths and index. No new mount mechanism or writer. Actual mount rules and preview checks remain in force. A worker error cannot select Python. Windows and historical codecs selected at initial load still require the previous Python logic in server.py. No Python file removed or excluded from the full snapshot at this step.

The existing v2 Native Local owner now supports authenticated folder choice and bounded preview. Selection only returns a candidate path. Local preview uses private scratch inside the verified root. Interrupted cleanup can leave an incompatible entry that blocks reopening. Local remains separate from ordinary full state. The new Rust build-local-distribution INPUT OUTPUT packages the verified prepared v2 tree and trusted Lyra.command and Lyra.sh launchers, without Python. Each checks the executable digest before exec and passes the pinned manifest digest to the existing supervisor. No automatic browser launch. Explicit LYRA_DATA_DIR and optional port, default 8766. No new bundle version or automatic state conversion. The full source launchers still need Python. See [owner compatibility and cutover plan](runtime-owner-compatibility.md).

Source candidate only. No deployment, live state changes, or dependency changes. Full Runtime owner cutover remains pending. Same-user adversarial mutation between checks is outside the assurance of the pin checks.

V26 source publication verified: 20 changed + 4 new paths, all 523 common baseline paths exact and candidate 527 files reconciled against SHA256 manifest d020a9048ec58c6f3af4f6814b066b1e1358d84f7b4ee9ea7ffbd282c0ce73fc. Published only those 24 source/docs/test files. Model-assisted parallel Codex task completed; no production deployment or real VM test.

## ABI27 / V27 — обычный POSIX Runtime, кандидат в исходниках

Статус на 27 декабря 2026 года. Последняя описанная рабочая установка — [V26 + Toolchain](toolchain-design.md). Изменения ниже не собраны и не установлены. ABI core и формат Native Local не менялись. Перенос не требует преобразования данных. Версия 27 относится к приватному протоколу. Не смешивать server.py, state_worker.py и host разных версий.

### HTTP и состояние

Обычный server.py использует NativeHTTP. Единственный worker с StateRoot и QMP открывает 127.0.0.1 только после проверки унаследованной блокировки и сессии. Hyper обслуживает UI из приватной копии и точные POST /api/project и /api/paseo-command. Используются общие CSP, подстановка токена, LocalGate и тот же Controller для определения лимита desktop. Неоднозначные заголовки доступа, запросы POST с query и Transfer-Encoding отклоняются. Лимиты тела 4096 и 131072 байта, очереди и соединения ограничены. Ответ адаптера ограничен 32 МиБ. Заголовок X-Lyra-Controller со значением rust позволяет проверить новый путь.

Для оставшихся операций служит одна унаследованная socketpair. Python получает фактический контекст, номер запроса и исходные байты, проверяет JSON с unique_object и повторно проверяет полномочия desktop при операции. Ответы сопоставляются по номеру. Подтверждённое задание может выполняться после отправки ответа. При остановке http-stop прекращает приём, Python дожидается работ, http-finish завершает поток Rust до отзыва capability и закрытия VM. После неоднозначной ошибки нет повторной отправки. Отдельный сетевой RPC, второй владелец, новый CLI-режим и новые зависимости не добавлялись.

Добавлены http/admission.rs и http/ordinary.rs в manifest. Python HTTP оставлен для Windows и тестов. Подтверждения полноценной замены пока нет, файлы Python не удалялись и не исключались из поставки. Тесты допуска, корреляции, утраты ответа и штатного HTTP добавлены, успешных прогонов V27 пока нет.

### Каталог

[Каталог VM и проектов](runtime-catalog.md) собирают vm-catalog и project-index-catalog того же worker. Python поставляет наблюдения живых ресурсов, политики harness и представление исторических записей. Сессия проверяется до и после формирования ответа, исходные файлы не переписываются. Windows и автономные вызовы без worker сохраняют прежнюю реализацию. Сравнения с Python, неизвестные поля, устаревшие ревизии и потеря связи добавлены в тесты, не запускались.

### Launcher

[POSIX supervisor](runtime-supervision.md) принимает lock через exec, запускает приватный адаптер лидером сессии, передаёт сигналы и проверяет завершение группы до удаления снимка. Python готовит каталог, снимок и исполняемый файл. RuntimeProcess сохранён для Windows и вспомогательных вызовов. Добавлены проверки аргументов, идентичности снимка, конкурирующего запуска и закрытия, не запускались.

Остались Python-обработчики операций, управление ресурсами работающих VM, интеграции HostText, сетей, dispatch, MCP, политик и подготовки поставки. TypeScript-плагин и JavaScript SDK остаются на своих языках. Допуск к установке требует [проверок V27](runtime-verification.md), включая существующие данные, аварийное завершение, возврат к V26 и отдельную платформенную матрицу.


## Проверка и объединение V27 (2026-12-27)

Предыдущий статус «не собран» выше сохранён как исторический checkpoint. Проверенные результаты базового V27 и совмещённого Dispatch описаны в [runtime-v27-integration.md](runtime-v27-integration.md). Рабочая VM, установка и платформенная матрица этим прогоном не подтверждены.

## Каталог после развёртывания V27 (2026-12-27)

Штатный POSIX Runtime использует существующие vm-catalog и project-index-catalog. Rust проверяет публичный адрес SOCKS5 через Network и формирует сетевые поля тем же кодом, что и прямой владелец VM. Адрес с учётными данными и подменённая команда обновления сети отклоняются. Поле migration сохранено для V27. Прежние копии команды удалены из qemu_preview.py и runtime_owner.rs. Общий migrate_network.sh входит в снимок с исходниками и в снимок с готовой парой бинарных файлов. Само обновление через SSH по запросу владельца по-прежнему вызывает Python.

Код сборки обоих каталогов для Windows и автономных тестов перенесён из server.py и qemu_preview.py в qemu/legacy_catalog.py. Он сохранён в исходниках и исключён из штатного POSIX launch.snapshot(). Python пока собирает наблюдения живых ресурсов, обслуживает исторические кодеки, политики и операции контроллера. Интеграции Paseo не менялись. Форматы данных, ABI и версия протокола прежние. Установленный Runtime не обновлялся.

## Политика доступа к CLI после V27 (2026-12-27)

В исходниках POSIX-контроллер запрашивает `harness-policy` у state worker V28. Библиотека core остаётся на ABI27. Собирать и поставлять контроллер и исполняемый файл lyra-runtime нужно вместе. Старый worker V27 отклоняется при hello до открытия каталога данных. Установленный Runtime не обновлялся.

Из server.py удалены проверка сохранённых записей и преобразование в публичные статусы. Из runtime_owner.rs и worker_catalog_rpc.rs удалены отдельные разборы тех же записей. Общий native/host/src/harness_policy.rs читает через StateRoot, проверяет имя VM и строгий JSON с поддержкой старых кодировок. Файл входит в исходный launch.snapshot(). Windows сохраняет прежнюю проверку в providers/windows_policy.py, исключённом из снимка POSIX.

На этапе переноса чтения Python управлял записью pending и подтверждения после SSH. Перенос записи описан ниже. Также остаются launcher и контроллер операций VM, сетевые адаптеры, HostText, MCP, dispatch, установка CLI и подготовка поставки. Интеграции Paseo не менялись.

Для проверки с собранным V28 нужны тесты Rust harness_policy и worker_catalog_rpc, test_catalog_view, test_qemu_primary.QemuPrimary.test_owner_harness_access_is_per_vm_and_fail_closed и test_native_core. Проверка на синтетических данных включает повтор после обрыва SSH, чтение старых кодировок без записи и отказ на повреждённых записях.

Проверка через Host Shell на macOS. В test_state_worker и test_native_core.PrivateSnapshotTests.test_owner_snapshot_inputs прошли 10 тестов, включая отклонение V27, отсутствие повторного запроса при потере worker и состав исходного снимка. Один тест пропущен без LYRA_RUNTIME_TEST_BIN. Тест упаковки готовой пары завершился ошибкой из-за отсутствующего в тестовых данных migrate_network.sh. В тест добавлены сценарий и сравнение байтов. Срок подтверждения повторного запуска и rustfmt истёк. Офлайн Cargo не нашёл bytes в локальном индексе, поэтому компиляция Rust, тесты реального V28 и проверка обрыва SSH остаются неподтверждёнными.

## Изменение доступа к CLI в исходниках V28 (2026-12-27)

Из Runtime.harness_access в server.py удалены правки записей и обе прямые записи harnesses.json. Штатный POSIX-путь использует две операции того же worker V28. Это продолжение ещё не выпущенной версии. Для проверки требуется сборка из текущих исходников. Формат файла и ABI27 сохранены. Реализация для Windows остаётся в providers/windows_policy.py и исключена из снимка POSIX.

1. `harness-begin` для первого pause запрашивает проверку файла в госте без записи на хосте. После неё Rust проверяет inode и режим, сохраняет pending и возвращает точные байты записанной ревизии. Если запись уже существует, используются сохранённые inode и режим. При resume без записи worker возвращает ошибку.
2. Контроллер передаёт эти данные по SSH. При тайм-ауте подтверждения нет. После явного повтора исходный режим берётся из файла, даже если гостевая CLI уже лишена прав.
3. Только после успешного ответа гостя контроллер возвращает ревизию в `harness-finish`. Rust снимает pending при pause или удаляет запись при resume. Проверка ревизии охватывает весь файл. Обе операции используют условную атомарную публикацию StateRoot и проверяют резервирование VM дисковой операцией. Изменение файла во время SSH приводит к отказу при подтверждении. Внешние писатели, игнорирующие блокировку владельца, по-прежнему не поддерживаются.

Python ещё проверяет запрос, резервирует VM в контроллере, выполняет SSH, проверяет ответ гостя и запускает providers/guest_harness.py. Интеграции Paseo и запущенный Runtime не менялись.

На macOS прошли два теста с имитацией worker в test_state_worker.StateWorkerTests, test_harness_ssh_timeout_then_explicit_retry и test_harness_policy_uses_worker_once_on_failure. Добавлены тест Rust harness_policy_retry_after_lost_ssh_and_resume и интеграционный тест test_catalog_view.ControllerCatalogTests.test_harness_transition_preserves_other_entries_and_rejects_stale_ack. Их выполнение остаётся заблокировано отсутствием bytes в локальном индексе Cargo. Реальная VM и Windows не проверялись.

## Гостевое управление доступом к CLI в исходниках V28

Файл providers/guest_harness.py удалён из исходников и списка launcher на всех платформах. Штатный providers.harnesses.access вызывает утилиту Rust из guest/harness для inspect, pause, verify и resume. Формат ответа, коды отказов 20 и 21, исходные inode и режимы в harnesses.json сохранены. Файлы VM и установленные бинарники не обновлялись. Исходники интеграции Paseo не менялись.

В launch.snapshot() входят манифест, lock и исходники утилиты, а при наличии и проверенный lyra-harness для соответствующей архитектуры. Подготовка гостевых ELF объединена в guest/relay_release.py. При отсутствии готового ELF используется только локальная сборка Cargo с --offline --locked для Linux musl. При ошибке нет возврата к Python. Отдельная экспериментальная поставка native owner не реализует эту операцию и её состав не менялся.

Через закреплённый SSH передаются байты в Base64. Команда sudo создаёт временный приватный каталог в /var/tmp, сверяет SHA-256 перед запуском и удаляет файлы при выходе оболочки. Для старых VM не нужен новый образ. Запрет исполнения в /var/tmp, отсутствие sudo или недоступный ELF приводят к отказу. Rust резервирует порт 6767, проверяет владельца, устройство, число ссылок и режим файла, работает с открытым дескриптором и сохраняет остальные флаги при изменении immutable.

Остаются Python-клиент SSH, подготовка гостевых бинарников, провайдеры и providers/provider_install.py, а также ранее перечисленные части контроллера. Для проверки на Linux добавлены тесты Cargo в CI, для проверки в Ubuntu остаётся существующий сценарий с временной VM в test_paseo_runtime.py. Сценарий требует реальной файловой системы с поддержкой immutable.

Проверки Host Shell на macOS дали 10 разных прошедших тестов Python за два запуска, включая test_guest_harness, состав снимка, тайм-аут SSH и test_release_recipes. rustfmt и проверка типов переносимых тестов через rustc --emit=metadata прошли. Проверка sh -n завершилась с кодом 0 и предупреждением об отсутствии доступа к /private/var/select/sh. Линковку тестов Rust заблокировал недоступный macOS SDK, сборку aarch64-unknown-linux-musl остановило отсутствие libc в офлайн-индексе Cargo. Linux-модуль, готовые ELF и фактическое изменение флагов в госте этим прогоном не проверены.


## Согласованная проверка кандидата V29

[Native owner: CLI, toolchain и preview](runtime-v29-owner-authority.md). Исходники V28 сохранены, добавлены typed owner и прямой native preview; ABI27, protocol29. Проверены реальные старые handshake, offline сборка обеих Linux архитектур и отдельная ARM64 fixture. Установка пока не менялась.


## Кандидат V30: прямой owner HTTP

[Direct owner Runtime](runtime-v30-direct-owner.md): уже подтверждённый toolchain catalog/select/remove и presentational share-project выполняются Rust напрямую. Add/remove сохраняют прежние guards, protocol30 для точного индексного наблюдения, ABI27 сохраняется. Проверенная сборка и 86 Python / 17 Rust тестов, без установки на рабочую VM.

## ABI28/V31: штатный prebuilt launcher, каталог монтирований и последовательная консоль (2026-12-27)

Кандидат в отдельной копии на базе опубликованного V30. Установленный Runtime не менялся. Для prebuilt-поставки добавлен штатный `launch-runtime-release`: владелец подтверждает SHA256 внешнего манифеста и локального интерпретатора, Rust проверяет и материализует точный stock-снимок со всеми SDK/guest/host-ресурсами под существующей блокировкой владельца и через exec передаёт управление тому же native supervisor. Без Python-подготовителя, отдельного режима владельца или автоматического fallback. Подробно: [runtime-native-prebuilt-launch.md](runtime-native-prebuilt-launch.md). Сборка поставки и прежний source-build/Windows launcher пока сохраняются.

Нативный каталог монтирований хранит точные ключи/имена/слоты и порядок маршрутизации обычного FUSE; Python удерживает сильные ссылки на уже разрешённые файловые ресурсы, включая динамические worktree/skills, и не создаёт вторую копию каталога. Требуемые FFI-экспорты проверяются при загрузке, ABI28. Нативный владелец QMP теперь также держит один авторизованный последовательный канал и его журнал для конкретного поколения VM. Длинные операции bootstrap используют ограниченный private ticket и свежий ACK; отсутствие подтверждения не вызывает повторную отправку. Старый terminal token отклоняется. Новый private state protocol V31; предыдущие V30/ABI27 артефакты фактически отклонены новой парой. Guest wire и SDK не меняются.

Это не полное удаление Python. В штатной POSIX поставке 60 Python-модулей, 14411 физических строк против 14102 у V30, поскольку сохраняются совместимые адаптеры. При запуске через reviewed prebuilt-путь 517 строк launch.py не выполняются, но файл остаётся для прежнего source-build. В `server.py` и модулях адаптеров по-прежнему значительная работа; интеграции Paseo/JS и Windows не менялись.

Проверка точного совмещённого кандидата на macOS ARM64: offline locked release host/core и strict Clippy all-targets без предупреждений, 26/26 Python focused, 32/32 Rust focused (один subprocess helper штатно ignored). Штатный Rust HTTP через новый release/prior entrypoint, прежний launch.py, сохранение каталога и fencing, полный SDK roster, stale/invalid inputs, FUSE/skills и прежние ошибочные версии проверены. Отдельная консольная правка: 19 Rust + 34 Python, blank QEMU и нормальный реальный offline start/restart/stop прошли; искусственное удаление bootstrap marker не завершало readiness и на исходном V30 (ready=false, mount=true, sync_errors=false после 150 секунд). Не изменять эту семантику в рамках данного переноса и не считать forced-тест пройденным.

Последняя совмещённая actual ARM64 проверка через новый prebuilt entrypoint достигла обеих нормальных загрузок, подтверждённого read-only mount, авторизованного serial input/output и отклонения устаревшего terminal, затем завершилась ошибкой `TimeoutError` при HTTP `qemu-action stop` (103.686 с). Новый тестовый wrapper использовал 15 с timeout вместо 195 с прежнего ordinary witness. Полный сценарий stop/remove не подтверждён; приватный supervisor завершился штатной cleanup, временная VM/state удалены. По просьбе владельца работа остановлена. Следующий шаг в Codex: переиспользовать прежний timeout (`OwnerStateLauncherTests.request`) для opt-in guest wrapper, повторить только этот проверенный изолированный offline тест, затем review/согласованная установка. Рабочие VM, пользовательские файлы и installed release не трогать. Linux/x86/Windows execution не проверены.

## ABI28/V31 и V32, продолжение от 27 декабря

Проверены SHA-256 исходного патча V31 и обоих манифестов. До переноса совпали 538 входов, при повторном применении в копии и после интеграции 32 путей совпали все 545 итоговых входов. Повторный запуск через prebuilt подтвердил обычную остановку и удаление. Принудительный bootstrap с удалённым маркером по-прежнему не подтверждён. На V30 и в предыдущих проверках при подтверждённом mount наблюдалось readiness=false.

В V32 состояние импорта навыков перешло из server.py к SkillImportJobs существующего Rust state worker. Тот же владелец проверяет путь, принимает задание, соотносит публичный id с владельцем, хранит результат и публикует пакет выключенным. Внутренний ticket не выходит через HTTP. Публичный опрос не меняет состояние. Завершение выполняется существующим единственным писателем под защитой от одновременного чтения. Смена блокировки, чужой ticket, повторное завершение и несовместимый hello отклоняются. Путь доступа остался прежним, через авторизованную desktop-сессию Lyra. Изменений разрешений, формата реестра, SDK и сетевой политики нет.

Старый писатель и диспетчер импорта вынесены из POSIX-поставки в модули для Windows и эталонных тестов. При ошибке native worker переключения на них нет. Python всё ещё обслуживает контроллер, авторизацию, адаптер чтения реестра, продвижение private ticket и жизненный цикл ресурсов. Следующая граница переноса — передать завершение копирования в очередь того же Rust-писателя после переноса блокировки читателей. До этого нельзя публиковать из фонового потока или запускать второй контроллер. Prebuilt требует проверенный Python. Paseo остаётся на TS/JS.

В изменённых модулях POSIX суммарно на 110 строк Python меньше. В skill_registry.py убрано 144 строки, в server.py стало на 32 строки меньше, в host/owner_state.py добавлено 66 строк адаптера. Windows-модули в этот подсчёт не входят.

## ABI28/V33, 27 декабря 2026 года. Публикация импорта и чтение навыков

В штатном POSIX Runtime завершение импорта каталогов и ZIP теперь принадлежит существующему циклу state-rpc. Поток копирования готовит только приватный staging. Тот же Rust worker проверяет владельца, ждёт завершения копирования, берёт исключительную блокировку каталога, проверяет состояние пакета и публикует выключенный навык. Если читатель FUSE удерживает блокировку, worker откладывает получение результата до освобождения блокировки. После начала транзакции повтора нет. При неопределённом состоянии worker завершает работу с ошибкой. Необработанный импорт при EOF не считается чистым выходом.

Во время активного HTTP-импорта worker проверяет завершение при поступлении данных и с интервалом 25 мс при ожидании ввода, в том числе внутри неполного кадра. Без такого импорта канал работает в обычном блокирующем режиме. Удалены Python-поток lyra-skill-import на POSIX, выдача wake в частном ответе, вызов skill-import-advance и Python-блокировка вокруг запросов реестра. Старый частный протокол отклоняется при hello. Синхронный API импорта для прямых вызовов и подтверждение удаления через skill-owner-poll по-прежнему используют отдельные коррелированные ответы того же worker.

В том же Rust-владельце выполняются catalog, snapshot, get и подготовка корня пакетов. Идентификатор провайдера передаёт существующий контроллер сессии. Каталог выдаёт только id, имя и описание. Чтение проверяет разрешение для провайдера, enabled, ограничения размера, владельца файлов, компоненты пути и повторно сверяет открытые объекты. Сохраняются существующие пути в госте и поведение длинного Markdown. Новых HTTP-маршрутов, разрешений, форматов данных или изменений Paseo нет.

Фактические launch.snapshot() V32 и V33 содержат соответственно 60 файлов Python / 14 301 строку и 59 файлов / 14 040 строк. Из поставки исключены 42 строки skills/skill_bundles.py, в skills/skill_registry.py стало на 211 строк меньше, в host/owner_state.py на 8. Всего минус 261 физическая строка. Реализация чтения Python сохранена в skill_registry_legacy.py для Windows и эталонных проверок. Этот подсчёт включает launch.py и исключает тесты и внешние исходники. Это размер поставки, а не число выполняемых строк.

В штатном пути остаются server.py (2199 строк), host/owner_state.py (1016), qemu/qemu_preview.py (752), файловые адаптеры и другие части контроллера. Следующий блок оркестрации — begin_owner_worktree и create_owner_worktree. Переносить вместе с проверкой исходного проекта, права записи, эксклюзивной занятости VM, дедупликацией токена, фактической регистрацией share и подтверждением mount для того же поколения. Уже есть native worktree-insert/attach. Одной записи в реестр недостаточно для подтверждения маунта. Текущий Python-контроллер продолжает обслуживать этот путь.

## ABI28 / V34. Создание worktree владельцем на POSIX

Существующий процесс Rust state-rpc ведёт задания create-worktree и worktree-status для авторизованной desktop-сессии Lyra. Он сопоставляет проект с сохранённым разрешением read-write, фиксирует открытые каталоги и поколение готовой VM, проверяет занятость, объединяет повторы токена и запускает Git в фоновом потоке. Новый checkout берётся из зафиксированного HEAD. Единственный писатель обновляет worktrees.json после повторной проверки. Для сохранённого токена проверяются происхождение, VM и каталог. Повторный запрос не сбрасывает ветку и не переписывает запись.

Python сохраняет блокировку контроллера, проверку текущих заданий и share_status, передачу результата из Rust в FileServer.add_share и проверку фактического маунта в госте. Для complete требуется одноразовое внутреннее подтверждение с повторной сверкой реестра, каталогов и поколения VM в Rust. При ошибке подтверждения сохранённое дерево остаётся на диске. После закрытия владельца восстанавливаются зарегистрированные деревья, а задания и полномочия прежней сессии истекают. Протокол worker обновлён до V34, ABI библиотеки остался 28.

В POSIX launch.snapshot() осталось 59 файлов Python и 14 013 физических строк против 59 и 14 040 в V33. Изменения по строкам составили −58 в filesystem/worktree_store.py, +8 в host/owner_state.py, +1 в launch.py и +22 в server.py. Код Windows и эталонная реализация вынесены в filesystem/worktree_legacy.py, исключённый из POSIX-поставки. Остаются Python-контроллер VM, живой FUSE-адаптер и отдельная оркестрация dispatch через native Git и worktree-insert/attach. Следующий связанный этап — перенести координацию dispatch с сохранением блокировки регистрации share и проверки маунта. Paseo TS/JS не менялся.

## ABI29/V35, 27 декабря 2026 года. Единое владение живыми ресурсами VM, worktree и файловыми дескрипторами

Один согласованный исходный этап на базе проверенного V34, без новой VM-службы или experimental runtime. Штатный POSIX state worker резервирует точное поколение зарегистрированной VM и создаёт свой короткий приватный каталог сокетов до подготовки прежних адаптеров. Резерв блокирует повторный запуск и stopped-only мутации диска; Rust сам определяет serial.sock, проверяет inode VM и точные base mount bytes/receipt до spawn и activate. Пауза снимается единожды через native QMP activate после подключения уже разрешённых адаптеров и готовой native serial session. Только ACK публикует живое поколение. Graceful shutdown сам ждёт подтверждённый reap под ограниченным native ticket (не удерживая общий state pipe), истечение срока не убивает живого ребёнка и не освобождает поколение, abort остаётся отдельной прежней операцией. После reap/release резерв остаётся до штатного завершения всех адаптеров. Rust удаляет только известные сокеты своего точного pinned каталога, не рекурсивно и не по присланному пути; неизвестный объект, замена каталога или неопределённое закрытие оставляет fence и материалы восстановления. Старые qmp-handle/receipt недействительны. Прежняя Python-петля graceful shutdown удалена из `qemu/qmp.py` для worker; прежний платформенный/standalone backend и callback совместимость остаются, обычный FileServer/HostBridge и bootstrap ещё используют Python-адаптеры.

В тот же state worker перенесена связанная координация worktree attach/restore. Native read-only plan и одноразовые live/restore receipts связывают разрешённый base mount, зарегистрированный checkout, конкретный VM generation и фактические живые файловые слоты. Проверка повторяется до публикации/активации, не заменяется старым списком из Python; устаревшие, заменённые или отозванные записи не становятся новым разрешением. Прежний SDK, разрешения владельца и содержимое файлов не изменены.

Native core теперь владеет исходными файловыми дескрипторами, pending-write handle и версионной привязкой для обычного FUSE; Python сохраняет необходимые callback/resource refs и прежние правила чтения/записи, но не открывает дублирующий дескриптор для уже native-owned операции. Native закрытие, ожидание in-flight операции, привязка handle к leaf/inode и одноразовый commit сохраняют прежние границы. Из-за новых обязательных FFI экспортов ABI29, из-за paired state operations V35. Проверенные guest wire/SDK, shell broker не требуют новой версии; сборку core/host/adapter поставлять вместе. Предыдущие ABI28/V34 реальные артефакты несовместимы и отвергаются до открытия владельца.

В штатном POSIX stock-снимке остаются 59 Python файлов, 14288 физических строк против 14013 у V34 (+275 связывающего и переходного кода, не полное удаление Python). Удалена Python graceful-polling реализация для обычного QMP owner; часть обработки открытых файлов убрана из filesystem/live_files.py (−39 строк). Пока нужны контроллер server.py, адаптеры FileServer/HostBridge/bootstrap, защищённые политики/разрешения и Paseo TS/JS. Windows execution не проверен, сохранён прежний совместимый путь. Не выдавать перенос владения за полное исчезновение Python.

Проверен точный совмещённый ABI29/V35 кандидат, macOS ARM64, offline locked release host/core и оба strict Clippy all-targets без предупреждений. 43/43 целевых Python регрессий, 6/6 generation adapter + реальный supervised owner без QEMU, 28/28 целевых Rust (1 explicit historical oracle ignored), 1/1 реальный штатный offline ARM64 worktree сценарий (90.262 с): две base mounts, owner-only dynamic checkout и чтение обеих точных папок через локальный SSH, остановка/закрытие владельца, повторное открытие того же временного состояния, remount с сохранёнными child edits, повторная остановка и удаление. Оба старых ABI28/V34 артефакта отказаны, новая пара принята. Native prebuilt release/prior и обычный launch.py HTTP прошли без guest. Все сценарии только в отдельных временных root, один actual offline guest, без внешнего трафика, реальных провайдеров или изменений network/identity/approval политики. Установленный Runtime и рабочие VM не менялись; Linux/x86/Windows live не проверены. Следующий крупный этап — устранение оставшегося Python resource/control-plane адаптера, без дублирования native владельца и без ослабления существующей политики.

## ABI30/V36, 27 декабря 2026 года. Единая транзакция остановленной VM и транспорт host bridge

Штатный POSIX Runtime теперь вызывает typed `vm-manage` и коррелированный `vm-manage-poll` того же state-rpc владельца. Создание обычной offline VM с исходным default profile включает native disk prepare, установку metadata и SSH seed, проверку exact approved mount plan, native seed/mount stage и публикацию; завершение DiskJob и публикация происходят в одном вызове worker, без промежутка для второго писателя или запуска неполной VM. Изменение ресурсов обычной VM, изменение выбранных папок и удаление также выполняются тем же владельцем. Канонический image.json увеличивается в Rust; исторический raw disk codec выбирается явно до начала операции. Неопределённый ответ не разрешает повтор или автоматический rollback. Старые нестандартные network/profile paths остаются в существующем явном adapter без расширения поведения. POSIX stopped share/remove legacy body теперь исключён из stock snapshot; source fixtures и Windows сохраняют его.

Контроллер пока сохраняет авторизацию, host/harness busy gate и Runtime.lock, завершение старого live generation, регистрацию и обновление фактического каталога после подтверждённой транзакции. Для native typed projects владелец сам разрешает key/mode/filters по точному cached receipt. Для исторического проекта по-прежнему выбранный старый reader передаёт уже утверждённые записи; Rust проверяет exact index bytes, совпадение key/mode/filters и pinned physical identity. Не добавлен более слабый direct Hyper mutation. Это не удаление всего Python и не отдельная Native Local реализация.

Core ABI30 переводит транспорт HostBridge на нативное владение Unix connection, ограниченным framing и claim/response coordination. Обычный Python callback сервиса сохранён, его permissions и request/answer policy не меняются; зависший callback не подтверждает закрытие поколения. Старые Windows/standalone ACL, MCP adapter и namespace codec изолированы в отдельных модулях и не копируются в штатный POSIX stock snapshot. Сборка и совместимость Windows сохраняются в исходниках, выполнение Windows/x86 не проверялось.

Штатный POSIX snapshot: 59 Python файлов, 14056 физических строк против 14288 V35 (-232 с учётом нового owner adapter и bridge bindings); существенная координация снята с Python, не только разложена по файлам. Native source и Python loader должны устанавливаться парой ABI30/V36. Следующая граница: перенос авторитетного ordinary busy/live/catalog и callback coordination к существующему Rust owner, затем удаление оставшихся совместимых Python HTTP/VM adapters; не создавать отдельного writer или weakened HTTP handler. Paseo TS/JS остаётся отдельной интеграцией.

## ABI31/V37, 27 декабря 2026 года. Нативная регистрация VM и admission обычного проекта/bridge

В штатном POSIX Runtime default VM регистрируется через typed `vm-registration-load` существующего state-rpc и той же native QMP registry. Rust проверяет image pin, inode выделенного VM-каталога и каждого disk/seed, mount revision и сохранённые shares, обычные hardware/SSH metadata и формирует закрытый owner receipt. Python больше не декодирует и не перепроверяет эти схемы в обычной регистрации: только устанавливает необходимый resource adapter с полученными значениями и по-прежнему использует прежний private network decoder. Сеть не переинтерпретируется, в native записи сохраняется только SHA256 прежних raw network bytes. Profile compatibility, старый JSON codec (например, valid duplicate-last) выбираются явно при чтении до effects; старый reader остаётся для этих случаев, strict direct native parser не ослаблен. Сохранена прежняя ordinary политика чтения legacy 0644 image/bridge; hardware/network по-прежнему private.

Receipt принадлежит exact owner и VM directory identity. Native preflight проверяет неизменность stable record и актуальную pending state; admission в существующий qmp-prepare связывает native boot seal с точным поколением до выдачи сокетов адаптерам. При spawn и activate проверяются метаданные/identity до фактического эффекта; параметры hardware, SSH и сохранённый mount revision должны соответствовать receipt. Stale token, заменённый диск/VM каталог либо altered config блокируют запуск. Прежняя авторизация и Runtime.lock/host/harness busy gate не обходятся; нет второго VM owner или ослабленного direct HTTP. При успешном удалении запись регистрации снимается только для того же owner и inode, другая VM с прежним именем получает новый token. Не выполняется произвольный cleanup или повтор на неопределённом состоянии.

Typed project admission теперь принадлежит существующему writer: dispatch reservation выводит overlap из актуального утверждённого project index, а worktree/mount publication проверяет текущую ссылку на разрешённый проект под тем же порядком блокировок. Старые frozen scope и cross-operation admission сохранены; direct project add/remove пока остаются в текущем controller, без частичного обхода reference/busy проверок. Native HostBridge intake перенёс ограниченный JSON framing/schema/route claim и wire receipt в Rust, Python сохраняет существующие business callbacks и approval policy. Windows compatibility bridge выделен в модуль, который не включается в POSIX stock snapshot. Сетевой режим, identity projection, provider quota и policy не изменялись.

59 Python файлов в штатном POSIX stock snapshot: 14057 физических строк против 14056 V36 (+1 суммарно). Native registration заменяет исполнение Python-валидации обычной VM, но явный исторический compatibility reader ещё требуется; новый receipt adapter компенсирован переносом bridge intake. Следующая связанная граница: native-authoritative ordinary busy/live/catalog и callback coordination, затем прямой authenticated local owner routing для уже нативных операций. Не создавать другой runtime или второй writer. Paseo TS/JS остаётся отдельной интеграцией. Требуется точная пара ABI31/V37; Windows/x86 live выполнение не проверялось.

## ABI32/V38, 27 декабря 2026 года. Единый ordinary lifecycle owner и нативная консоль

Обычный POSIX Runtime теперь использует собственную конечную машину состояний существующего Rust QMP registry для start, stop, restart, reap и закрытия поколений. Typed lifecycle admission, ticket, poll и advance привязаны к точной регистрации, boot seal, action receipt и поколению; native owner управляет реальным QMP запуском, graceful shutdown, активацией и освобождением. Один native registry владеет дочерним процессом и каталогом/usage; старый обычный Python transition, отдельный polling и raw QMP mutation path исключены из POSIX snapshot. Runtime.lock и прежние внешние host/harness busy gates по-прежнему проверяются, не обходятся новым HTTP. Callback не подтверждает освобождение поколения без точного native retirement ACK; неопределённое закрытие оставляет fence, без повторного запуска. Legacy standalone/Windows логика вынесена из штатного снимка, но исходники сохранены.

Python пока исполняет имеющиеся FileServer, bridge, worktree mount и guest bootstrap resource callbacks, передавая только коррелированное завершение шага; исторический codec/profile и неизменённый network adapter сохраняются. Native owner console open/output/input работает прямо в существующем Hyper, через ту же registry и точную опубликованную live terminal generation. Native lifecycle и console input взаимно блокируют обычные конфликтные операции; scope и revoke проверяются прежним owner guard. Native core также формирует и проверяет desktop approval cards, включая deadline и точный project/ticket scope, без переноса или ослабления существующей approval policy.

Штатный POSIX snapshot 60 Python файлов, 14083 физические строки против 59/14057 у V37 (+26). Это перенос авторитетного lifecycle/process/catalog/console управления, не количественное удаление всего Python; callbacks и прикладные authorization/busy решения остаются. Следующий крупный этап: прямой native owner для оставшихся связанных project/Git/launcher операций и постепенная замена bridge/FileServer/bootstrap business callbacks. Не создавать альтернативный Runtime или второго владельца. ABI32 и V38 обязательны парой, guest/SDK не изменены. Windows/x86 live выполнение не проверялось.

## ABI33/V39, 27 декабря 2026 года. Нативные Git-транзакции и изменения каталога проектов

Штатный POSIX worktree preview/changes/check/apply выполняются внутри существующего native core, не отдельным процессом-владельцем. Одна прежняя native COMMIT-блокировка покрывает проверку утверждённых root, подготовку неизменённого ограниченного Git view, точный SHA256 patch, проверку stale digest и применение. Состояние исходного индекса, прежние ограничения размера файлов/patch, проверка текущей inode/пути, разрешения чтения/записи и правила проекции не дополнены новыми возможностями. Python остаётся адаптером конфигурации и авторизованной lineage, а прежняя Python-реализация выделена в явный Windows/reference модуль, не включаемый в POSIX stock. Обязательный `lyra_share_worktree_review` меняет ABI на 33; используется уже точная pinned SHA2-зависимость из host graph, без скачивания новых версий.

Typed project add/remove/share теперь обычные authenticated Hyper операции того же Rust state owner: повторная проверка текущего permit, сохранённый selected project index, exact reference checks, native predecessor receipts для повторной observation Python, без повторного writer или автоматического перехода на более слабый путь. Ранее выбранный historical/legacy codec и специальный owner home selection сохраняются в имеющемся compatibility адаптере. Legacy raw commit не допускается для typed выбранного индекса, публикация mount/worktree reference повторно проверяет selected cache. Один обычный root с активным HTTP listener не получает второй независимый cache. Из-за изменившейся семантики совместной observation/receipt обязателен paired state protocol V39, хотя wire envelope не изменился.

Нативный stock release уже запускает прежний Python controller через Rust launcher/supervisor, поэтому неиспользуемый Python `launch.py` исключён именно из штатного POSIX release snapshot. Редактируемый source launcher, explicit source fixtures и Windows fallback сохранены. Штатный verified manifest roster изменён вместе с копирующим упаковщиком. Это не означает удаление Python из source bootstrap или resident controller. Stock POSIX 59 Python файлов, 13574 физические строки против 60/14083 в V38 (-509), из них 518 удалённого неисполняемого launcher, остальной net +9 строк адаптеров. Actual execution Git/typed project catalog действительно переведено в Rust. Следующий этап: целостные local owner service группы и callback orchestration, не добавлять второй владелец, не ослаблять действующие полномочия; Paseo TS/JS остаётся отдельной интеграцией.

## ABI34/V40, 27 декабря 2026 года. Нативный stdio MCP и HTTP-владелец скиллов

Обычный POSIX MCP stdio exchange переведён в существующий native core: Rust владеет ресурсом ограниченной сессии, дублированными проверенными pipe FD, nonblocking framing/read/write, единым deadline, проверкой совпадения ID, размера/числа сообщений и закрытием сессии. Один уже разрешённый sandboxed child запускается прежним Python adapter, который сохраняет существующую проверку config, executable/entrypoint, permission и cleanup/reap; новый механизм не выдаёт разрешений и не запускает других команд. Существующий bounded exact-number MCP JSON codec переиспользован в native core и host schema, не меняет общий формат реестра. Обязательные FFI экспорты stdio требуют ABI34. HTTPS/external network transport, проекция, provider/account/identity/approval политика не изменены.

В штатном authenticated Hyper маршруте Lyra-scope skill save/enable/remove/import/status работают напрямую через существующего Rust owner. Общий `SkillImportJobs` сохраняет тот же watcher/receipt, копирование и публикация/удаление пакетов используют тот же native writer и прежние pin/CAS проверки. Отзыв session и фактическое принятие действия принадлежат одному revocation barrier. Смешанный `extensions` inventory получает MCP/forwards из прежнего adapter, но skill rows/status нативный owner добавляет сам под той же session; `nativeSkillView` передаётся только в закрытом inherited context, не из body/header. Старый Python skill owner orchestration выделен в source/Windows compatibility модуль, не включаемый в штатный POSIX snapshot; guest skill FUSE и его прежняя revocation semantics не изменены. Требуется paired state protocol V40 для закрытого context contract.

Stock POSIX 59 Python файлов, 13453 физических строки против 59/13574 V39 (-121). Это реальные execution границы stdio reader/writer и owner skill actions, а не новый отдельный сервис. Остаются Python controller и его обычные resource/business callbacks, запуск/cleanup MCP child, HTTPS transport и mixed non-skill inventory; Paseo TS/JS остаётся отдельной интеграцией. Следующий крупный этап: единое нативное VM operation reservation/receipt gate, которое заменяет два авторитетных Python busy-set и позволяет существующему native owner принять обычные stopped QEMU management операции напрямую. Сохранять текущие scope/busy правила и не создавать второй writer/owner.

## ABI34/V41, 27 декабря 2026 года. Нативная синхронизация операций VM и offline bootstrap

В существующем Rust state owner один transient `operation_busy::Table` на exact root заменяет авторитетные Python `host_busy`/`harness_busy` множества обычного POSIX controller. Сохранены прежние намеренно асимметричные lane checks для host-shell и harness operation, существующие combined gate для MCP, port, worktree, Paseo и paired VM operations. Резервирование нескольких VM атомарно, receipt случайный и закрытый, release однократен и принадлежит тому же owner handle; другой root не блокируется, неопределённое состояние не выдаёт повторных прав. Lifecycle lease удерживается до завершения фактического эффекта; существующие authorization, policy and actual resource/business callbacks не меняются. Windows/reference LocalOperationBusy остаётся отдельной compatibility реализацией. Это обязательная основа для последующего direct native ordinary VM HTTP management, а не новый отдельный сервис.

Для уже зарегистрированного обычного offline POSIX VM тот же нативный lifecycle owner теперь выполняет fixed bootstrap как generation-scoped job: проверенный serial session, существующий fixed renderer и reviewed mount assets, bounded transfer, свежие marker proofs, native commit прежних mount/forwarding receipts, late SSH pin/verification и точная pending metadata transaction. Python передаёт только существующий утверждённый mount list/asset и собирает typed completion, не выполняет прежнюю bootstrap последовательность на ordinary offline пути. Existing historical/nonoffline compatibility выбирается до эффекта, отсутствует повтор после native failure. Региональная/identity/network/approval политика и поведение не изменены и не расширены; реальная проверка использует neutral default и только late local SSH enable. Protocol V41 обязателен для новых private operations; core ABI34 и точный reviewed binary сохранены без изменения.

Штатный POSIX snapshot 59 Python файлов, 13567 физических строк против 59/13453 V40 (+114 adapter lines). Несмотря на временный рост glue, авторитетное busy-state и выполнение обычного offline bootstrap перенесены в Rust; полный Python controller пока остаётся. Следующий крупный этап: direct stopped native QEMU HTTP group и direct normal lifecycle под тем же operation gate и точными resource-rebind acknowledgements, без независимого writer/owner или изменения разрешений. Paseo TS/JS остаётся отдельной интеграцией.

## ABI34/V42, 27 декабря 2026 года. Direct native ordinary VM management и lifecycle admission

Штатные typed offline POSIX create/resize/configure hardware/configure shares/remove теперь входят непосредственно в существующий Rust Hyper owner. Он принимает точный owner permit, проверяет утверждённые project rows, confirmed registration/inventory и актуальные root/device identities, использует общий stopped/disk job registry и V41 operation gate; root-exclusive lifecycle lease сохраняет прежнюю сериализацию stopped metadata и SSH port reservation. Неуспешная/неопределённая операция не переводится повторно в Python. Historical metadata, nondefault profile, nonoffline creation и ранее выбранные compatibility paths сохраняются с явной pre-effect selection. После точного native commit существующий Python resource adapter получает единственный correlated rebind receipt и возвращает existing catalog; native pending marker и lease снимаются только после подтверждения того же результата. Нет второго writer/VM owner, raw release direct lease запрещён. 

Обычные authenticated start/stop/restart также принимаются нативным HTTP owner с тем же shared busy table. Rust сохраняет exact VM/action и one-shot Reserved/Claimed/Started receipt, удерживает live reservation через private pending request даже при разрыве клиентского HTTP. Python не принимает raw ordinary lifecycle request; inherited callback восстанавливает только точный claimed action, выполняет прежние resource/FUSE/bridge callbacks и начинает native lifecycle по одному подтверждённому receipt. Неопределённый effect не освобождает generation lease. Это перенос admission/state transitions, а не устранение всех необходимых Python effects; штатные owner authorization, network/identity/provider/approval правила не изменены.

ABI34 core не менялся; paired protocol V42 обязателен для двух новых private admission/rebind групп. Stock POSIX 59 Python файлов, 13669 физических строк против 59/13567 V41 (+102 compatibility/rebind adapter). Реальное typed stopped transaction теперь исполняется напрямую в нативном HTTP owner, active lifecycle получает тот же авторитетный native admission; остаются обязательные Python resource callbacks и assembly catalog. Следующая крупная граница — прямое native local catalog с exact registration/QMP owner facts и минимальными scoped live-resource observations, затем устранение Python orchestration, не размножая owner/writer. Paseo TS/JS остаётся отдельной интеграцией.

## ABI35/V43, 27 декабря 2026 года. Native local catalog и FileServer transport

Обычный typed `catalog` и `qemu-catalog` теперь собираются в существующем Rust Hyper owner из exact project registry, confirmed registration/QMP hardware, disk, share и mount receipts. Python adapter предоставляет лишь существующие scoped live-resource observations (readiness/error и opaque display/availability); direct stopped/active callbacks возвращают минимальное observation, не строят полный typed VM view. Historical explicit codec и прежние network/identity/approval ограничения сохранены; неизвестный или устаревший receipt не получает положительного подтверждения.

На POSIX Rust также владеет реальным FileServer transport: exact private socket/directory identity, verified QEMU peer PID, descriptor adoption, bounded frame loop, native thread, shutdown/join. Python сохраняет прежнюю file-resource/projection callback семантику и существующие dynamic worktree/skill access rules; Windows/reference transport выделен отдельно. Это перенос реального transport lifetime и catalog authority, не новый процесс/второй writer и не полное устранение Python. ABI35 обязательна для новых native transport symbols, paired RPC V43 для scoped native catalog view. Штатный POSIX snapshot 59 Python файлов, 13763 физических строк против 59/13669 V42 (+94 glue). Следующая граница — native boot/readiness evidence и необходимые local resource callbacks, затем native controller cutover; отдельная Paseo TS/JS интеграция остаётся.

## ABI35/V44, 27 декабря 2026 года. Единый native boot/mount evidence; граница полного cutover

Для обычного typed POSIX VM теперь один retained Rust owner определяет readiness, console и подтверждения mount slots сразу из exact registration, актуального QMP generation, сохранённого mount plan, native serial owner и фактически retained file resources. Прежний Python-код выбора acknowledged keys не используется на этом пути: Python передаёт лишь exact actual slot observations; native owner проверяет required/optional набор до и после чтения serial evidence, сохраняет sticky failure в пределах generation и не принимает stale registration/terminal/slot receipts. Direct typed catalog и прежний `_boot` вызываются через одну авторитетную native evidence реализацию; legacy selected codec сохранён, повторного запуска после native failure нет. Core ABI35 и reviewed guest/shell artifacts неизменны, paired protocol V44 обязателен для нового private `console-mount-evidence` и узкого catalog observation.

### Что ещё зависит от Python в обычной поставке

Штатный prebuilt Rust launcher и Hyper owner уже выполняют основную часть local typed admission/state, VM lifecycle/QMP, serial, boot/bootstrap evidence, file transport и native handles, project/worktree/skill/ZIP transactions. Но `supervise-runtime-controller` по-прежнему запускает закреплённый manifest-ом Python interpreter и `server.py::main`, создающий Runtime и inherited NativeHTTP callback. Наличие отдельных Rust HTTP маршрутов, общего owner и Rust FFI не означает Python-free Runtime.

Проверенный exact stock roster `native/host/src/release_bundle/ordinary.rs::STOCK_FIXED` содержит 59 Python файлов / 13800 физических строк (V43 59/13763, +37 glue). Это размер поставляемого source snapshot, не процент выполнения Python в процессе и не доля migration. Группы: `host/` 7 / 2874; `native/` (Python FFI/RPC adapters) 16 / 2819; `server.py` 1 / 2204; `qemu/` 7 / 1694; `dispatch/` 6 / 1232; `network/` 7 / 1146; `filesystem/` 5 / 944; `vm_backend.py` 1 / 232; `providers/` 3 / 188; `minimal_guest.py` 1 / 161; `private_state.py` 1 / 121; `guest/` 2 / 110; `skills/` 2 / 75. Windows/reference и developer-only Python files не включены в этот stock count.

Критические оставшиеся execution interfaces: создание и lifecycle фактических local resources (Python `Runtime`, `QemuBackend`, обычные connect/close callbacks), FUSE file-resource/projection callback поверх native transport/descriptor API, Host Bridge request/service callbacks, Host Shell и external MCP effect/approval handling, Paseo SDK orchestration и совместимость historical formats. Сами Paseo TS/JS plugin и официальный SDK, а также существующий Go gateway, отдельны от задачи удаления Python. Существующие content/access, identity/network/provider и approval policies не менялись.

Следующий этап должен быть одним архитектурным cutover обычного POSIX Runtime: заменить Python controller и inherited effects callback contract на полную reviewed native owner service, retained resource lifecycle и exact compatibility/admission contracts под тем же single-owner supervisor. Сначала составить исчерпывающий inventory обязательных effect interfaces и verify parity на offline synthetic/real fixtures; перейти на новый stock entry только после устранения зависимости от Python interpreter и доказательства целостного workflow в private fixture. Не создавать независимый Runtime/writer или fallback после native failure. Вынос ещё одного небольшого FFI wrapper не достаточен для этого критерия; пока этот cutover не выполнен, нельзя удалять Python из штатного package или выдавать Native Local за замену обычной Paseo-поставки. Политики и внешние интеграции требуют отдельной авторизованной работы, а не неотслеживаемого рефакторинга вместе с этим cutover. V44 завершает данный последовательный локальный migration этап; installed Runtime не изменён.

## ABI36/V45, 27 декабря 2026 года. Ordinary native FileServer effects

Штатный POSIX FileServer теперь передаёт ownership уже утверждённого и закреплённого `HostShare` нативному `OrdinaryMount`. Rust владеет реальным generic FUSE request dispatch, namespace/handle/edit state, open/read/write/metadata/directory operations, rename/flush/CAS commit и reopen. Existing native transport направляет обычные frames только в exact stable native mount slot; все slots связаны до запуска, динамический checkout публикуется с native engine одним атомарным append. Managed skill mount продолжает прежний native service. Неподтверждённая передача/append либо cleanup остаются fail-closed; native failure не повторяется в legacy Python reader. Это прямая ordinary production ветка, не расширение raw fixture, не новый режим и не отдельный owner.

Существующий specialized content policy **не менялся**: узкий синхронный callback сохраняет exact прежний index/read/restore и освобождение opaque index token, с теми же approved descriptors/version и bounded rollback/commit. Python не принимает и не dispatch-ит generic live file request; прежние прямые host fixture/Windows compatibility methods не могут обращаться к уже переданному live share. Python всё ещё нужен для opaque content policy, catalog/lifetime callbacks и ordinary Runtime/Paseo effects; это не полный Python-free Runtime. ABI36 обязательна для новых native mount/slot symbols; private owner protocol44 без изменения, прежний SDK/guest/shell assets сохранены.

Штатный stock roster 59 Python файлов / 14006 физических строк против V44 59/13800 (+206 adapter/compatibility glue). Это действительный перенос generic file/handle/commit execution, но ещё не уменьшение всего shipped source: direct pre-start legacy/reference methods остаются в stock module. Следующая независимая работа может изолировать этот неисполняемый live POSIX legacy code и оставить только узкий content/resource adapter, после точной parity verification; далее полноценный native ordinary Runtime cutover остаётся необходимым. Никаких изменений существующей content/access, identity/network/provider/account/approval политики или installation.

## ABI36/V46, 27 декабря 2026 года. Изоляция старого FileServer reference

После реального V45 native file-effects cutover штатный POSIX `filesystem/live_files.py` больше не содержит старые Python `Handle`, generic `Filesystem.request`, direct parser/metadata/mutation/rename/flush methods или Python handle table. Обычный `Filesystem` содержит только exact approved share reference, opaque existing content index, namespace attachment и native mount lifecycle callbacks. Старая реализация сохранена в `filesystem/legacy_live_files.py` как explicit Windows и source-test reference; `ReferenceFileServer` в source тестах не может начать live POSIX stream. Windows selector/packaging включает этот модуль только на Windows; actual stock POSIX snapshot физически не содержит его. Shared opaque content index не дублирован и ничего в его policy не изменено.

Stock `filesystem/live_files.py` 664→234 физических строки; штатный POSIX source остаётся 59 Python файлов, но уменьшается с 14006 V45 до 13576 строк V46 (−430). Это реальная source isolation старого generic execution engine, который уже не исполнялся live с V45, не новый перенос native file effects и не удаление Windows/reference functionality. Exact host/core ABI36 + state protocol44 без изменения, прежние guest/shell/SDK assets. Обычный Runtime всё ещё persistent Python interpreter и opaque content/resource/Paseo callbacks; полноценный native cutover не завершён. Следующая самостоятельная граница – native owning file session для catalog/reset/observations/cleanup, без второго owner и изменения policy.

## ABI37/V47, 27 декабря 2026 года. Native owning FileServer session и Shell broker I/O

Обычный POSIX FileServer теперь использует один retained native FileSession: ownership exact утверждённых project mounts, native namespaces/handle engines и reserved skill mount передаётся при атомарной публикации. Native session владеет public manifest, private approved-row observation, reset, worker-exit, shutdown/join и native resource drop. Generic Python frame/catalog/exit callback удалён из ordinary adapter; Python держит только exact существующие opaque content callback anchors до подтверждённого native join/drop. Неподтверждённая передача или cleanup не повторяется и не выбирает reference fallback. Старый direct-host/Windows reference модуль остаётся исключённым из POSIX stock.

Ordinary lifecycle создаёт session с exact native generation и закреплённым private files.sock directory из prepare receipt. Native transport повторно проверяет directory/socket identity и exact QEMU peer PID при connect; private observation включает generation/PID, а тот же существующий state owner независимо проверяет их против current live generation/owned QEMU child до boot/mount evidence. Public guest manifest по-прежнему содержит лишь прежние username/key/name/writable fields, без private rows/generation/PID. Mandatory core ABI37, paired private RPC V45 (новые evidence fields), отсутствие нового owner или доступа.

Отдельный existing approved Host Shell теперь переносит actual opened broker FD byte exchange, bounded framing, output collection и deadlines в native core. Python по-прежнему владеет прежними exact approved command/context, owner prompt equality, project identity recheck перед разрешением и spawn/reap integration; сама разрешительная политика, command scope и существующая broker sandbox не расширены. Нет новых provider/account/network/identity/content правил или обходов.

Штатный POSIX roster 59 Python файлов / 13724 физических строки (V46 59/13576, +148 adapter glue). Реальный native ownership file-session resources и Shell I/O перенесён, generic file callback устранён; opaque content callbacks, remaining shell approval/process integration, bridge/external MCP/Paseo business effects и persistent ordinary Python Runtime всё ещё обязательны. Это не Python-free Runtime. Следующая граница – целостное устранение оставшихся authoritatively scoped resource/effect orchestration в существующем owner, а не новый Runtime/дублированная реализация. Separate official Paseo TS/JS SDK remains integration boundary.

## ABI38/V48, 27 декабря 2026 года. Native managed-skill owner и restricted Shell child

Не новый режим. Для обычной POSIX VM без утверждённых базовых project mounts, когда same exact typed BootSeal/registration разрешает существующий managed skill slot, Rust QMP Registry теперь сам создаёт и удерживает actual native FileSession в текущем VM generation. Native owner связывает private files.sock с exact QEMU peer PID до передачи Connect receipt и подтверждённый stop/join/release до Close receipt. Python получает только `nativeFiles` и read-only private observation facade; не создаёт FileServer, не держит файловый сокет, не запускает worker и не пишет mount evidence. Rust независимо формирует boot evidence из actual resource, отвергает подставленный adapter witness; без требуемого native seal или при project mounts остаётся точная прежняя проектная/историческая ветка с opaque callbacks, выбранная до effects. Native failure не вызывает fallback или новый файловый доступ.

Restricted Host Shell сохраняет прежний exact approval и project scope, но native Child теперь владеет фиксированным broker subprocess с момента запуска до reaping, bounded protocol I/O и cleanup. Native launcher использует SHA exact broker bytes из уже проверенного stock manifest; native fixed constructor допускает лишь этот executable из private Runtime snapshot и исходную typed конфигурацию, повторно проверяет pin/identity и владеет отдельной private одноразовой копией. Не создан generic command runner, произвольный argv или новая permission path. Python всё ещё проверяет exact socket/prompt/project identity перед разрешением. Никаких изменений существующей политики доступа/контента/identity/network/provider/account.

Mandatory ABI38 (новые Shell Child FFI symbols), paired private protocol46 (`nativeFiles` prepare receipt и native `vm-file-observe`). Штатный source roster 59 Python файлов / 13798 физических строк (V47 13724, +74 adapter glue). Реальные native resource/child effects перенесены, но ordinary persistent Python controller и opaque project-content callbacks остаются. Следующий крупный cutover описан в `native-file-callback-boundary.md`: actual project session в same Rust owner, под существующими approval/worktree receipts и строго отдельной bounded callback capability для сохранения неизменённого content policy; пока он не принят, project-bearing ordinary Runtime остаётся прежней веткой. Не заявляется полное удаление Python или замена Paseo интеграции.

## Новый Runtime на Rust · дистрибутив v3

Это отдельное дерево на базе архивного V48. Все 593 файла из исходной ведомости и все контрольные суммы трёх наборов delta.tsv проверены до интеграции. Версия V49 и установленный Runtime остались отдельно. Из V49 взяты только отсутствовавшие в архиве лицензии двух библиотек терминала после побайтовой проверки соответствующих JS и CSS. Черновик Shell, посторонние файлы и Python callback в сборку не включены.

В этом дереве удалён 221 файл .py, включая старые тесты. В комплекте 0 файлов Python. Удалены прежний launcher на Python, supervisor контроллера, RPC-вход состояния и старый HTTP listener. Отдельная ABI-совместимость с Python не поддерживается. В Rust ещё есть недоступные из нового CLI модули прежнего прототипа, тестовые реализации и FFI. Их наличие не означает подключения функций. Плагины Paseo TS/JS сохранены.

Два стартовых скрипта проверяют хеш одного Rust-хоста. Он проверяет пакет v3, фиксирует каталог состояния и запускает supervisor с единственным процессом владельца. Состояние принимает только пустой приватный каталог либо тот же корень v3 с проверкой исходных inode. Имя файла метки зарезервировано для взаимного исключения со старыми программами. При неопределённом завершении блокировка восстановления не снимается автоматически. Миграции и запасной реализации нет.

RuntimeOwner использует Workspace, VmStore, LivePool и Registry. Вход ограничен локальным HTTP с проверкой двух токенов до чтения тела. На старте QEMU проверяются состояние, конфигурация offline, сохранённый грант и идентичность каталогов. До продолжения приостановленного процесса привязываются локальные сокеты консоли и файлов к дочернему PID. Монтирование использует обычное содержимое разрешённых файлов без преобразований. Доступ на запись требует явного разрешения, проверка private обязательна. Подтверждение маунта учитывает состояние канала и ответ гостя. Worktree регистрируется только для остановленной VM. Отключение не удаляет файлы.

Копирование скилла и очистка выделенного каталога после удаления выполняются в фоне. Очередь принадлежит одному StateRoot. Сохранение реестра выполняется владельцем под блокировкой. Ожидание очистки не держит блокировку пула VM. Список операций и требования к запуску приведены в runtime/README.md. Следующий этап — проверить полный цикл гостя на отдельном образе и привести веб-панель в соответствие с доступными командами. Рабочие данные и старую установку для этого не использовать.

## Clean Rust v3: соединение нового Runtime с веб-панелью (2026-12-27)

Python-прототип и его совместимость оставлены в архиве V49. В новом дереве нет Python-файлов; весь штатный рабочий процесс текущего локального режима обслуживается Rust. Плагин Paseo остаётся TypeScript/JS. Новый чистый root не использует старые VM-данные. Веб-панель теперь содержит только операции нового владельца для проектов, VM, маунтов, worktree и консоли; управляющие настройки агентов остаются вне Runtime UI. Убраны пустые каталоги Python-прототипа и старая минифицированная панель с неподключёнными функциями; UI поставляется напрямую из читаемого JavaScript. Удалены старые неиспользуемые CLI функции, прежний 1592-строчный dispatch state machine остаётся только в тестовой цели, для штатной сборки вынесены две константы формата. Подробные границы и фактическая проверка указаны в runtime-verification.md. Никаких замен установки, миграций старых данных или пуша.

## Clean Rust v3: локальный интерфейс Skills для Paseo (2026-12-27)

Добавлен отдельный узкий Rust skill bridge, по умолчанию отключённый. В него допускаются только операции владельца над существующим каталогом: список, сохранение текстовой записи, включение/выключение, удаление и получение состояния принятого импорт-задания. Это тот же RuntimeOwner, тот же писатель реестра, отдельное ограниченное полномочие, без браузерного owner token, произвольных путей или сетевых операций. Внешние MCP, запуск агентов и host shell не подключены. Импорт из Paseo пока отключён до отдельного нативного разрешения владельца. Добавлен отдельный TS/JS-плагин Skills; сам Paseo не устанавливался и не перезапускался. Core теперь собирается только как Rust rlib: отдельная Python-ориентированная динамическая библиотека не нужна, прежние неиспользуемые fixture-ветки остаются вне штатной сборки.

## Clean Rust v3: выбор источника скилла из Paseo (2026-12-27)

Добавлен узкий `pick-import` только с видом источника (directory или zip). Rust показывает фиксированный нативный диалог владельца Mac, привязывает выбранный объект к открытому inode и после диалога заново проверяет полномочие. Запрос не принимает путь, исполняемую программу, команду или аргументы; результат не содержит путь на хосте. Существующий native scanner публикует управляемую копию, а UI показывает статус по квитанции. Отмена и таймаут различаются; потеря ответа не вызывает повторную мутацию. Никаких изменений установки.

## Clean Rust v3: декларативный MCP-каталог в Paseo (2026-12-27)

Добавлен реальный долговременный каталог выбранных владельцем локальных JSON-манифестов. Нативный выбор источника не получает путь от RPC; strict parsing проверяет допустимое подмножество схем и ограничивает размер. Нативный владелец сохраняет ревизию, отдельные SHA-256 исходного манифеста и декларации инструмента, disabled intent по умолчанию, отзыв конкретного инструмента и удаление регистрации. Положительная авторизация или invocation не подключены и UI не выдаёт их за готовые. Отдельный явно включаемый MCP trust dir и capability не дают доступа к Skills либо браузерному владельцу; общая инфраструктура Unix socket переиспользуется с разными scope. Внешние серверы не запускаются. TypeScript/JS экран Paseo отдельно; не установлен.

## Clean Rust v3: опциональное локальное SSH (2026-12-28)

Добавлен штатный нативный локальный SSH только при создании новой offline VM. По умолчанию выключен; изменение режима существующей VM не поддерживается без переподготовки гостя. QEMU публикует только loopback-management port, restrict=on, ipv6=off, без внешнего маршрута, DNS, дополнительных форвардов или host bridge. Одноразовые ключи для новой VM создаются нативно, закрепляются с метаданными, текущий запуск и host fingerprint подтверждаются фиксированным SSH read probe. UI показывает только endpoint после успешной проверки текущего запуска. Не выдаёт приватный ключ и не добавляет хост в Paseo автоматически. Агентские сессии, внешние MCP, произвольный Host Shell, подключение внешней сети и горячие worktrees пока не восстановлены. Штатный runtime не использует Python, TS/JS-плагин отдельно.


### Ручное локальное подключение

После подтверждённой готовности SSH веб-панель владельца показывает точную команду ssh -F для закреплённого локального профиля. Профиль проверяется повторно, путь канонический, alias совпадает с VM. Автоматического подключения и изменения ~/.ssh/config нет. Полномочие не предоставляется плагинам/агентам.


### Dispatch, MCP и Host Build/Test (preview)

Нативная очередь Dispatch сохраняет задачи и ревизии для явно привязанного родителя и общего зарегистрированного проекта. Поддержаны создание, статус, список, следующее задание, отмена, архив, reasoning и лимит 4 активных на scope; завершённые и архивные задачи не занимают слот. Локальный адаптер opt-in `LYRA_RUST_DISPATCH_TRUST_DIR` принимает scoped handoff и одноразовую квитанцию; реального запуска агента нет. См. `runtime/dispatch-clean-queue.md`.

MCP: браузер-владелец при отдельном opt-in MCP trust проверяет JSON и схему инструмента, создаёт ограниченный по времени план, подтверждает или отменяет его. Это не execution grant: внешний процесс не запускается. Build/Test: opt-in `LYRA_RUST_BUILD_PLAN=1` на macOS, выбор реального каталога toolchain нативным диалогом, привязка проекта и профиля, одноразовое подтверждение плана. Не запускает команды; не предоставляет доступ к каталогам. Отдельно нужно подтвердить изоляцию и завершение потомков перед исполнением. Старая установка и её состояние не мигрируются.


### Локальные инструменты (следующий preview)

Внешний локальный MCP: отдельный явно включаемый `LYRA_RUST_MCP_ENDPOINTS_DIR`, уже запущенный доверенный владельцу адаптер, приватный Unix-сокет, проверка peer uid и inode, согласование текущего tools/list с манифестом и отдельное одноразовое подтверждение `mcp-run-plan`. При обрыве после отправки результат неизвестен, повторов нет. Поддержка только узкого JSON Streamable HTTP локального адаптера; не произвольный stdio или удалённый сервис. Впервые фактический вызов подтверждён синтетическим сервисом. См. docs/re-lyra/local-mcp-adapter.md.

Dispatch: отдельный `runtime/paseo-dispatch-queue-plugin` на публичной локальной сигнатуре SDK, явный выбор родителя/задачи и подтверждение существующего workspace/model/reasoning. Один claim, создание и отправка один раз, неопределённые исходы без повторов, нативная ручная остановка в Paseo. Mock тесты и TS/TSX syntax подтверждены, реальная установка плагина и запуск модели не выполнялись.

Host Build/Test: добавлена read-only проверка закреплённого выбранного Rust toolchain с хешами rustc и библиотек и ручной командой проверки версии. Автоматический запуск в строгой macOS sandbox завершался SIGABRT даже с синтетическим бинарником, поэтому execution route исключён из опубликованных исходников. Cargo build/test остаются неисполняемыми планами.


### Host toolchain probe: исправление запуска на macOS 26.2

В этом preview предыдущий запрет на выполнение заменён строго ограниченным профилем `probe` на macOS при явном `LYRA_RUST_BUILD_PLAN=1`. Владелец подтверждает закреплённые файлы установленного toolchain, Rust создаёт ограниченный приватный snapshot и запускает только `rustc --version` без аргументов от агента. Разрешены узкие системные dyld read/map, необходимые metadata/existence для системных и snapshot путей и один безопасный запрос hw.pagesize_compat (Rust stack guard). Прочие файлы, запись, сеть, fork, posix_spawn и другой executable остаются запрещены; таймаут завершает и reap-ит единственный процесс. Вывод ограничивается проверенной строкой версии. `validate` сохраняет ручную read-only проверку. `build` и `test` по-прежнему только планы: cargo build/test, произвольный Shell и агентская интеграция не подключены.
