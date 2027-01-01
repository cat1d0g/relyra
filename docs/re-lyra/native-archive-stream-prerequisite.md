# Isolated native pinned offline archive stream prerequisite

No production registration, provider/daemon/CLI invocation, download,
actual package access or installation, guest boot or new endpoint.

New unregistered `owner/management_diagnostics/pinned_archive.rs` and
`owner/ssh_ready/archive_pump.rs` reuse the existing private cache readiness
helpers and native exact child transport. Fixed cache/paseo version and
architecture leaves only, exact pinned StateRoot/root/cache/descriptor/
archive identity and private modes, canonical SHA256/size metadata; <=1 GiB
prehash complete bytes before any process effect. Then same open descriptor
in bounded 64 KiB chunks, root/path/stamp and digest recheck, no read via
replacement path, exact EOF and second full digest. One consuming archive
stream, no arbitrary path/seek/copy/replay. Existing metadata-only readiness
unchanged.

Private Runner candidate factors the existing stdout/stderr bounded drain,
exact direct child wait/cleanup and sticky unknown-child quarantine into
one common loop, with optional nonblocking stdin pump. Source drift while
a partial chunk is pending stops before more bytes; absolute deadline
includes input/output and final checksum acceptance, explicit EOF only
after entire exact source delivered, early exit even zero is failure. One
archive admission per retained Runner generation, failure/partial no
automatic retry; proven child cleanup still permits existing read-only
diagnostics. Positive transport receipt additionally requires exit0 and
exact canonical fixed SHA256 consumer acknowledgment (not just OS pipe
acceptance), and returns only typed size/digest receipt, no arbitrary
stdout/path/payload. Not an install result.

Private focused tests: pinned synthetic bytes 4/4 (scope/metadata/digest/
hardlink/symlink, same-size replacement/in-place mutation and restored
descriptor, partial/EOF/deadline), actual fixed local checksum/true/sleep/
cat children 4/4 (exact receipt, zero/early exit denial, timeout/output
limit cleanup, pre-start stale source/no attempt, replay rejection),
deterministic partial-pump and exact ack 2/2; existing original Runner
failed-kill 1/1 and isolated deliberately lost-wait 1/1 re-run. Strict
offline all-targets Clippy PASS. Independent review accepted scoped
synthetic checksum receipt; final deadline tightened through ack acceptance.
No QEMU/SSH guest or actual cache package accessed. Private Runner refactor
remains unmerged; the only shared additions are unregistered new modules.

Limits before any real package install: private local descriptor SHA
matches exact delivered bytes, not independent package provenance; require
reviewed trusted package source. Current source receipt is dropped after
local verified EOF, before remote ack wait; keep pinned source witness and
revalidate after ack before treating any later install admission as
current. Already delivered bytes cannot be recalled. No extraction, path/
link validation inside tar, executable/version/guest policy or installation
proof; require separate typed atomic guest install procedure. Deadlines
cannot preempt an OS regular-file I/O stall. Existing 5ms child poll cadence
preserved; assess large-file throughput before actual package delivery.

Proposed next explicit synthetic transport fixture only: private fixture
cache contains one compiled tiny synthetic archive with exact constant
length+digest checked before body read, actual current pinned SSH generation
and owner receipt invokes fixed checksum consumer only, no guest file
creation/extraction/CLI. Return synthetic verified byte count/boolean,
no general install/query authority or default change. Await v17 and
other fixture queue; no test boot yet.

## Explicit disposable checksum fixture evidence (private staged candidate)

The follow-up retains the original source witness in `CompletedArchive`
through the fixed consumer acknowledgement and both deadline checks. The
private explicit `offline-live-archive-stream-fixture` adds the exact
owner-authorized name/current-terminal route only, on the pre-existing
trusted native bundle/offline pinned localhost SSH lifecycle. The cache
file and descriptor must be the fixed compiled 139-byte synthetic archive
and exact SHA-256/size before reading its body; no real user package is
opened or sent. The remote action is only `/usr/bin/sha256sum` reading
stdin to EOF. It does not create a destination file, extract an archive,
install/start/run Paseo, or invoke a real provider. A retained Runner
attempt is consumed once, even after an uncertain result. Binding, pin,
mount or exact matched-generation supervisor failure is sticky; a wrong
synthetic cache descriptor before any effect is separately correctable.

Private Rust focused pinned archive 5/5, partial pump 2/2 (including
source change after EOF), fixed local consumer 4/4, deterministic sticky
binding failure then restored-receipt denial, unpinned native admission
1/1, strict all-targets Clippy and offline release green. Explicit wrong
bundle pin before touching state 1/1. Independent static review accepted.
The ordinary trusted bundle actual owner HTTP test on one disposable
ARM64 guest passed 1/1 in **55.212s**: unauthorized, stale terminal,
extra path field, unrelated host/Paseo operations and a valid but different
self-described synthetic cache object denied; the corrected exact cache
object produced only `synthetic_fixture`, `verified` and `bytes: 139`;
repeat denied; exact child/transport/owner-supervisor lock and temporary
fixture cleanup. Pre/post original QEMU PID69963/PPID69854 and existing
gateway/process/temp path set remained identical. No live production
changes, no real provider/CLI/account, no extraction or real installation.

This scope certifies the exact synthetic bytes acknowledged while the
source receipt remained valid; source checks are per observation and
cannot claw back bytes already sent. It does not independently certify a
real third-party archive or its contents; real package trust, traversal,
link, atomic extraction and guest-executable policy still require separate
implementation and review. Deterministic sticky binding tests are not a
second actual guest generation test. The complete candidate remains
private pending a coordinated selective source rebase/publish after the
other ABI19/V18 work; ordinary runtime and installed guest assets are
unchanged.

## Shared source handoff

After the independent ABI19 preview publication, the archive-specific
13 source/test files were selectively rebased and independently reviewed
against the exact current V17/ABI19, combined path/raw and transitional
supervisor sources. All before/after hashes checked; published manifest
`0327b6c44314ebfaca95`. Offline rebase focused pinned 5/5, archive
selection 10/10 (includes sticky binding, unpinned mode, partial and
checksum/cleanup, plus one existing journal and metadata check), strict
Clippy and release green. Normal source staging 124 host/43 core
allowlisted files, every byte exact; core ABI19 sources and protocol17
unchanged by archive. The already verified actual guest result above is
for the behavior-identical archive-specific source, not a second QEMU
run after the rebase. No deployment, no additional QEMU, and no generic
archive or package install route activated.
