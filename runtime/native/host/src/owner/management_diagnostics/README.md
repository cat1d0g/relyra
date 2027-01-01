# Staged direct read-only management fixture

Registered only in explicit trusted native prebuilt bundle mode
`offline-live-management-fixture`, not a production route. The
self-contained driver `native/host/tools/test_management_diagnostics.py`
uses a disposable source copy. No changes to the existing user project,
VM, permissions, identity or network policy.

## Project preview

- Exact current native Index and approved read-only share identity/filters,
  explicit synthetic fixture root/project only, protected paths and
  owner-supervisor lock checked. One nonblocking owner PreviewGate lease;
  capture under owner admission, then scan without holding global owner
  mutex. Exact index receipt and private root/project identity checked
  before/after scan and final JSON encoding; consumed lease retained until
  the result is encoded and deadline/scope verified.
- Same native read-only rule-file checks, descriptor nofollow entry stat,
  exclusions and breadth-first frontier order as current Rules.scan, using
  the existing Rules.update/Git check engine. One shared optional-budget
  scan_each/load/entry classification now serves the prior C ABI live-share
  scanner and the bounded staged preview. Legacy unbounded list-all-before-
  stat order and rule behavior remain the same; only the new staged preview
  takes bounded admission.
- Fixed staging budgets: 100,000 raw entries (including filtered), 64 MiB
  cumulative path/name bytes and 64 MiB rule file copies, 90 seconds with
  conservative reserve of old 30-second per active Git layer budget, 8 MiB
  serialized ASCII response. Exceeded budget fails with no partial result.
  These cap admission/work, not exact heap memory or hard real-time OS I/O:
  local blocking filesystem calls and existing Git capture/join semantics
  still inherited. No unbounded parallel preview queue or automatic retry.
- Count all visible files, bounded first-200 heap ordered exactly as
  CPython `os.fsdecode`/surrogateescape Unicode codepoints (not raw UTF-8
  bytes), exact ASCII JSON including isolated surrogates, control and astral
  escapes. Return encoded bytes directly via the existing owner-auth
  response, not serde roundtrip changing unpaired surrogates. No content
  opens beyond existing ignore rules, no host content projection.

## Fixed local VM diagnostics

- Complete typed fixed read-only tools/extras version/presence and free
  disk space query set; existing Paseo version/loopback daemon/worker marker
  observation parser. No account data, provider CLI/model/usage refresh,
  installation, login, config mutation, daemon start/stop or arbitrary shell
  input. Marker is a status observation only, never attestation or grant.
  Independently reviewed module digest is required for a positive marker.
- Bound transport reuses existing SshResource exact offline/no mounts/no
  bridge/no skills generation and exclusive Registry unreaped Child, same
  pinned Identity command with no user SSH config/agent/forwarding/proxy,
  actual child Runner 64 KiB stdout/stderr per stream during capture and
  fixed 12–30s query deadlines, no raw stderr or replay. Every effect
  checks the same saved VM, generation and SSH receipt before and after.
  Unknown child cleanup retains existing global Runner poison; integration
  must exit nonzero and keep supervisor recovery marker as before.
- Bundle readiness accepts only exact fixed private cache archive/metadata
  names for same arch/version/size. Descriptor-relative nofollow, private
  regular single-link same inode/status checks before/after, archive body
  never read or extracted. Readiness is not installation authorization.
- Actual fixture harness `--check-guest` (no VM) compiles offline release
  and strict Clippy. `--actual-guest` requires separately authorized current
  guest slot and existing explicit stock cached ARM64 image. Fixed temp
  synthetic project/filters/index, exact native owner offline pinned SSH
  bootstrap, tools/extras (system version/space only), Paseo ABSENCE
  observation checks fixed path and never invokes an actual CLI (installed
  or running status tested with synthetic replies). Stale other Registry
  child and changed/restored synthetic pin rejected. Exact known private
  transport receipt used after owner/supervisor lock/marker proof; never
  arbitrary sweep. No actual boot until coordinated.

Verified core 3/3 including exact previous Rules.scan parity for all eight
flag combinations, limits and final encoding. Explicit CPython UTF-8 /
surrogateescape oracle 1/1 over thousands of synthetic byte/Unicode paths
and bounded counts. Host 6/6 incl local cache metadata, exact diagnostic
request/response parser, absence-only fixture proof and preview lease/index
replacement checks. Both strict offline Clippy, actual fixture compile-only
release, and independent static reviews passed. Actual isolated offline ARM64 SSH/project fixture then passed: fixed
stock tools/extras/free disk observation and Paseo absence (no real CLI),
exact preview/lease/index stale check, other exact Registry child and
changed/restored synthetic pin denied. VM/transport reaped, owner/supervisor
locks and private state released, exact current production QEMU24490 and
worker24380 unchanged. No production action or ordinary route yet.

Explicit staged owner-auth HTTP routes now exercise the same private fixture:
`preview-share` exact ASCII JSON bytes (not serde roundtrip), `harness-status`
only tools/extras and `paseo-status` fixed absence-only observation with
local package readiness/include receipt. No arbitrary project, guest
mount, provider, daemon start/install, bridge, external network or console
input. Installed/running Paseo parser remains synthetic-only; real installed
CLI is refused in this fixture.

Actual prebuilt bundle HTTP 1/1 in 56.063s, then complete private combined
actual bundle **18/19 PASS (1 gateway-free-only guard skip), 611.602s**.
Full explicit release artifact Python **513/470/43**, native core **77 + 3
ignored**, host **141 + 13 ignored**, CPython exact oracle 3978 paths/9 cases
1/1, strict offline host/core Clippy and releases. Exact 14 staged source
files compared against original hashes and published only after both full
regressions; staged manifest SHA256 prefix `2f3340eed61b64fa54d8`. No
production restart/deploy; sole original QEMU24490/worker24380 and zero
disposable fixture/bundle roots verified. Independent scoped review green.
Ordinary HostText, actual real resource/SDK composition and relay service
restart-with-child parity remain separate blockers; no expansion of authority.
