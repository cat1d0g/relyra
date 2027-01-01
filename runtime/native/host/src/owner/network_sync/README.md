# Direct gateway transaction: staged synthetic owner fixture

Registered only for explicit trusted native bundle mode
`offline-live-network-fixture`; no production route, real proxy or network
identity behavior changes. The isolated test driver still uses a disposable
source copy.

- The only synthetic profile authority is three internally retained
  loopback TCP listeners (primary, secondary, rejecting). No auth,
  arbitrary host/port, DNS or upstream connect. Peers consume exactly
  the fixed TEST-NET-2 TCP witness destination locally and decline all
  other targets/requests. Each retains the actual bound listener FD
  even if its worker exits, preventing local port takeover. Quarantined
  gateways retain the peer capability too. Owner must close mock peers
  only after all corresponding exact gateway/VM resources are reaped.
- Direct resource launch is under the existing verified disposable
  supervisor and exclusive stopped VmPool admission; exact loaded
  VM/share/revision/geometry/immutable metadata, no SSH, bridge,
  project/skill mounts, pending device or region effects. It owns
  one reviewed cached Go gateway and its existing broker; one exact
  QMP Registry child is launched with the existing stream plan.
  Gateway starts disabled; owner attaches its one private serial
  session and revalidates the same paused generation before resume.
- For a live profile change, first validate the exact generation,
  saved expected bytes and current observed gate. Reject a stale
  caller ticket without disturbing a different healthy generation.
  Actual saved drift revokes the old gate. The same owner disables and
  drains existing SCM leases, performs the single exact StateRoot CAS,
  installs the typed local profile while disabled, revalidates current
  saved receipt and resource, and restores previously enabled only
  after success. No retry through failure or alternate network route.
  A failure after confirmed disable remains sticky disabled; failed
  disable or uncertain re-enable cleanup poisons the owner. Actual
  previous in-flight broker handshake may finish to its original
  previously configured loopback peer, but cannot register/send a new
  SCM socket once generation changed. Existing broker worker lifetime
  behavior is not a new unrestricted containment guarantee.
- The resource retains exact known committed network bytes and updates
  its mount plan. Actual shared integration must reconcile that exact
  record into the same VmPool under one owner admission guard even for
  precisely known partial effects; an unknown CAS/state mismatch
  must not reload-and-accept arbitrary bytes or re-enable. No live
  qemu-img geometry read, second writer or dual owner.
- Confirmed Registry reap precedes Go/broker close and private transport
  teardown. Failed/unknown cleanup retains resource and reserved profile
  capabilities in sticky process poison; future explicit fixture owner
  must exit nonzero and keep its existing anchored supervisor recovery
  fence. No guessed PID or arbitrary cleanup sweep.
- No ordinary real network profile activation, existing SSH-based guest
  network migration, dynamic nonfixture content or Paseo authority yet.
  Gate enabled is not inferred connectivity.

Verified isolated native normal tests 4/4 (fault every effect order,
old enabled/disabled, stale ticket, failed enable cleanup, exact
profile/port takeover refusal); actual already cached reviewed Go/broker
SCM 1/1 against only local synthetic peers (old held duplicate revoked,
old delayed handshake cannot pass new descriptor, primary to secondary
CAS/witness, rejecting/no route, disabled and stale raw bytes fail
closed); final strict offline Clippy clean. Independent static reviewer
accepted retained port and quarantine correction.

Actual isolated offline ARM64 guest fixture also passed. The fixed
TEST-NET witness was blocked while disabled, received primary A, held
a real guest TCP connection through the local mock while replacing the
profile with B, and observed revocation of the old held connection.
The other independently owned diskless QMP generation and previous
ticket were rejected. Disable revoked B and blocked a further request
without increasing its local mock count; re-enable produced B, and
the rejecting proxy blocked the connection without bypass. Exact saved
profile drift was detected, and restoring test bytes did not allow
re-enable in that generation. Strict offline release and Clippy passed.
The exact native Go/broker/local peers and QEMU were reaped, private
transport removed, owner and supervisor locks reacquired, and temporary
VM state released. The original production QEMU remained unchanged.
No actual proxy, external connection, credentials or production action.

`native/host/tools/test_network_sync.py --actual-go` requires explicit
`LYRA_DIRECT_GATEWAY_CACHE_BIN` authorized existing reviewed Go binary.
`--check-guest` compiles the isolated fixed actual guest harness with
strict Clippy and offline release, without a VM. `--actual-guest` also
requires explicit authorized existing `LYRA_OWNER_VM_TEST_CACHE`,
the sole scheduled disposable guest slot, and only its new temporary
fixture data. It uses one bounded fixed Python witness to the reserved
TEST-NET address, not any user-supplied shell or endpoint.

Integrated fixture operations preserve the current private owner capability,
exclusive Registry handle, terminal generation and native transaction
receipt. Actual catalog observation confirms current state/gate before
reporting enabled, and revokes actual drift into sticky disabled failure.
Only the three exact retained synthetic profile endpoints are admissible,
no arbitrary command, destination, credentials, bridge, mount or SSH.
The full native bundle fixture passed **1/1 in 58.678s**, including the
actual held guest TCP revocation and no-bypass counters, terminal/ticket
rejection, state drift and restored stale receipt, exact native children
and transport teardown and released local listeners. Integrated 5/5
normal unit tests plus explicit real Go/SCM 1/1, strict offline Clippy
and host/core release, and independent static review passed. Previous
fixed-shell actual approval fixture passed. The remaining previous-mode
and full default regressions were deliberately deferred once the user
needed the working VM. The already-started next disposable supervisor was
graciously stopped; expected fail-fast HTTP connection refusal ended the
suite. Zero disposable fixture/bundle roots remain, sole original
production QEMU and gateway unchanged. No production switch or ABI bump.

Follow-up after user finished working with the VM: full actual bundle
17/18 pass (1 gateway-free-only skip), default artifacts 512/470/42,
core70+2 and host131+13 ignored, strict Clippy and offline releases green.
Concurrent independently authorized shell fixture invalidated the wrapper
sole-QEMU count only; fresh postflight after its cleanup confirmed the
unchanged production QEMU11303/worker84148 and gateway11302/parent11301,
zero native fixture/bundle roots. All suite results passed; no production
cutover.
