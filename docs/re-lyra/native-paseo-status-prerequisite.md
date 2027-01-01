# Isolated native guest Paseo readiness projection
No production registration, ABI/protocol bump, CLI invocation or VM change.
Existing native owner `management_diagnostics::guest_status::paseo_status`
already parses the expected version/localDaemon/connectedDaemon/listen,
optional positive worker PID and reviewed guest module marker. The actual
management fixture checks only that Paseo is absent and does not execute
an installed CLI. This prerequisite avoids moving a broad status response
across the guest boundary when extending that fixture.

`runtime/guest/dispatch/src/status_filter/{main.rs,tests.rs}` is an
unregistered Rust stdin/stdout filter, limited to exact version (128 bytes),
daemon JSON (64 KiB), or marker (128 bytes). JSON parser consumes all values
without retaining unknown values, rejects duplicate decoded keys at every
nested object, malformed/deep/trailing/oversize input. Output only fixed
readiness literals plus optional positive u64 PID, canonical marker
`PID lyra-guest-<64 lowercase hex>.mjs` or empty/nonzero failure. Nonrunning
returns empty JSON object. No raw stdout/stderr, paths, provider/account/
quota/model data, credentials, command/file/network authority. Marker is
correlation evidence only, not process ownership or current policy grant.

Actual isolated host release subprocess 8/8 fixed synthetic cases, filter
unit 5/5, strict offline Clippy, both cached static ARM64 and x86_64 musl
ELFs built successfully (not executed in Linux). Existing native owner
parser actual local filter process witness 2/2 positive and absent/
malformed/wrong listener/invalid PID/digest/no marker; host strict Clippy
clean. Independent static review accepted. Source and reproducible offline
driver only; no real user daemon, provider, model, guest, external network.
Run from project checkout:
`python3 -B runtime/guest/dispatch/tools/test_status_filter.py --cross`
without --cross for host-only. Registration and locked direct cached Serde
dependency exist only in the temporary test copy.

Next agreed staging: exact trusted disposable owner fixture with reviewed
pinned filter asset and fixed synthetic producer over existing pinned SSH
generation (never an actual installed CLI or daemon query). Integrate after
shared SDK/shell/combined ownership handoff and batch actual guest test.
Require successful upstream producer exit, bounded raw producer+EOF and
absolute deadline, no unbounded pipe wait or raw stderr crossing boundary.
Recheck exact current owner VM generation, pin, marker digest before/after;
uncertain child cleanup retains existing supervisor fence. Real production
status route and installed/running guest parity remain unverified and
disabled pending separate work; do not silently use older raw status.

## Private full explicit fixture proof (awaiting common rebase)

Independent review accepted an optional status_fixture manifest indicator
(absent by default), one separately built/validated/pinned static guest ELF
role, exact mode+asset correspondence before StateRoot, no gateway/shell
combination. Typed verified asset only in create-only pinned offline SSH
fixture seed (one fixed root-owned executable; ordinary seed and dispatch
unchanged). Separate status fixture allowlist only catalog/create/action/
remove/paseo-status; no actual CLI/daemon/project/config/console/agent/tool.
Fixed synthetic producer over existing pinned SSH generation and bounded
Runner, exact asset digest/root mode/nlink, suppressed stderr and pipefail.
A separate fault-injection producer must return exact exit1 and exact
projected data; it is not readiness. The three positive queries require
successful exit0 and existing native parser exact version/running/marker;
output explicitly synthetic_fixture=true.

Private native bundle tests 7/7 plus one intentional ignore, status tests
2/2, strict offline native host Clippy/release. Actual ordinary and optional
status bundles verified; wrong/missing asset mode rejected before state,
ordinary layout exact without status flag. Actual trusted disposable
ARM64 SSH fixture PASS 1/1 in 55.910s: filter seed bytes match manifest pin,
actual guest executes only synthetic fixed producer/filter and negative/
positive receipt; forbidden owner operations rejected, no actual installed
CLI, daemon, provider, account or external traffic. VM, pinned SSH resource,
private transport and owner/supervisor locks/snapshot exact cleanup. Sole
original production QEMU42044/worker41918 unchanged before/after. No live
production action, no ABI/protocol bump. Private tested candidate retained
for exact shared rebase after combined raw publication; not published yet.

Final combined-raw rebase accepted independently, both new optional and
combined modes preserved. Rebased bundle tests 7/1 ignored, status2/2,
existing guest-status4/4, strict offline native host release/Clippy;
ordinary and optional status bundle actual pins/asset layout and mode
guards PASS again. Twenty exact selected source/tool/test/packaging files
published. No repeat QEMU needed because reviewed status behavior unchanged.
