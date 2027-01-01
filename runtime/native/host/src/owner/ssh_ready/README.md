# Isolated direct owner local SSH prerequisite

The direct module is registered in the native executable/package but
only explicit trusted release-bundle mode `offline-live-ssh-fixture`
can activate it, in the existing isolated owner. The default production
launcher and other fixture modes remain unchanged; the distinct test
entrypoint exists only in a disposable source copy. There is no other
owner, state writer, arbitrary guest command runner or network profile.

- Launch requires existing DirectSupervisor fixture admission, caller-held
  exclusive stopped VM lease, exact VmStore record, verified mount plan
  (no admitted attachments here), matching checked disk geometry and
  private per-generation transport. Reuses existing Registry and the
  network mode 1 restricted slirp plan with only the saved SSH port
  forwarded from localhost. Bridge/gateway, shares, skills, region
  bootstrap and other pending devices are explicitly denied.
- SSH identity uses existing StateRoot ssh_load, exact public config
  signature and client public key, six fixed owner-only files with pinned
  descriptor/inode/metadata, no reading or copying client private bytes.
  Only the fixed OpenSSH child reads its own client key, under pinned
  directory fchdir. Literal localhost, verified host key, no configs,
  agent, proxy, forwarding, control master, background or other command.
  Readiness means success and exact trimmed Linux from fixed uname -s.
  Output is bounded; no raw stdout/stderr/keys are logged or returned.
- One actual direct QMP handle and exact serial socket/transport, bound
  while paused. SSH-only bootstrap uses the already reviewed
  vm_lifecycle::execute and trusted renderer; native zlib default+b64
  transfer, same deadlines/cursors/markers. Existing StateRoot pin
  publication, forward marker, SSH marker removal and hardware CAS follow
  exactly the native state machine. No invented commands/privileges.
  Typed pin capture may refresh only the two published host-pub and known
  hosts files, preserving client and config/port identities.
- Foreground fixed SSH child stays in anchored Runtime group. Bounded
  separate output pipes, 12s readiness timeout, exact owned Child cleanup.
  A lost wait result or failed kill is permanent uncertainty: no retry or
  guessed signal, retain exact handle and global poison even after Drop.
  Poison blocks new launch before QEMU allocation. Actual direct owner
  integration must exit nonzero and retain supervisor cleanup fence on
  poison rather than returning an ordinary recoverable HTTP error.
- LiveVm now owns the exact SshResource and its single console, closed
  only after confirmed Registry child reap. The resource uses the same
  authoritative VmPool admission and mount plan. Native live reconciliation
  checks original unchanged VM mount/dir/image/network/bridge, raw
  hardware-only SSH completion and exact observed pin/marker receipts,
  updates the pool record and mount plan without live disk geometry
  probing or another writer. Exact partial durable effects are reconciled
  as well; uncertainty reaps/fences, never reloads-and-accepts or retries.
  Poison exits nonzero and the SSH-mode supervisor preserves its recovery
  marker/snapshot on abnormal exit. The existing owner-authenticated
  qemu-ssh-info uses fixed readiness only when verify=true and running;
  other modes still return the previous stopped-only behavior.
- This is not a full native ordinary VM cutover. Actual ordinary content
  policies and dynamic mounts, gateway enable/update and region/bootstrap,
  and existing Paseo-specific authorities remain independent gates.

Offline unit/fault tests:
`CARGO_NET_OFFLINE=true RUSTUP_AUTO_INSTALL=0 python3 -B native/host/tools/test_ssh_ready.py`.
Explicit isolated fixture compile without boot:
`python3 -B native/host/tools/test_ssh_ready.py --check-actual`.
Real offline ARM64 test requires an explicitly authorized existing
`LYRA_OWNER_VM_TEST_CACHE` and `--actual`, under existing supervisor
with disposable fixture root and synthetic new per-VM keys. Never use
the actual production state/images/disks or assigned live SSH identity.


Actual acceptance: isolated synthetic ARM64 seeded wrong host pin
produced the exact OpenSSH changed-host diagnostic; fixed native
bootstrap then committed the actual console pin/forward/SSH/pending
sequence and fixed uname succeeded. Wrong Registry handle and changed/
restored pin denied. The integrated native bundle additionally creates
without SSH, enables it through the ordinary stopped configuration
route and starts with real pending bootstrap. Actual readiness,
catalog/usage, exact recorded commits and stop/remove verified in
60.037s. No real user key, project, provider traffic or production VM.
