# relyra: offline guest Paseo inputs

This is a release-preparation input gate, not a VM provisioner. The ordinary
Paseo daemon remains a separate external component. A release must not claim
Paseo is installed or bundled just because the relay guest pack is available.

The existing `runtime/test-rust-vm-linux-paseo.mjs` integration test used Linux
ARM64 official Paseo 0.22.4 and Node layers from the published OCI image
`ghcr.io/getpaseo/paseo:0.22.4`, ARM64 manifest
`sha256:0f8cb4d4f94d2dfde06a02a574ffd3286bfda06239448813a2b76b9d7e19e576`,
with the following archive names:

- `paseo-arm64.tar.gz`, extracted at `opt/paseo` (45,491,483 bytes).
- `node-layer-arm64.tar.gz`, containing `usr/local/bin/node` (50,078,470 bytes).

Place the exact approved official artifacts (not a user VM or host app copy)
in a clean release staging directory. From this directory run:

```sh
node runtime/guest/paseo/verify-pack.mjs /path/to/offline-artifacts
```

The verifier performs streaming SHA256 validation against the existing
regression pins and returns `verified-inputs-only`. It never makes a network
request, extracts archives, executes binaries, reads provider profiles, or
writes to VM storage. Missing or changed inputs fail closed.

The earlier Linux test used the host-shell request plugin in a disposable
offline ARM64 VM. Its `official-fake-agent-client.js` fixture is for tests
only and is not a release dependency. The approval, skills, MCP catalog,
and dispatch owner-queue plugins belong on the trusted owner side; do not
copy them into a guest indiscriminately. The older 0.22.3 npm lock and
preload module do not establish compatibility with the current 0.22.4 daemon.

A narrow non-root local staging script is provided for Linux ARM64:

```sh
sh runtime/guest/paseo/stage-pack.sh /path/to/offline-artifacts /absolute/new-directory
```

The destination must not exist. The script rechecks the exact copies to
be extracted, stages only the two previously tested subtrees and verifies
Node architecture and server version. The script does not start the daemon
or install a system service. The source artifacts have been recovered from
the public registry and matched both prior regression digest pins. They are
not part of this source tree or redistributed by it. Before automatic
provisioning, confirm publisher/license metadata, include required notices,
and integrate the staged package into the authenticated guest provisioning
flow. Never include copied provider profiles, credentials, harness binaries,
test-only agents, or user VM disks. Linux AMD64 requires its own compatible
pinned artifacts and verification; this gate does not imply AMD64 support.

Tests: `node --test runtime/guest/paseo/verify-pack.test.mjs`.

## Reusable host cache and explicit native VM stage

Linux ARM64 only, via an ordinary owner-authenticated local Runtime API. The
stopped CLI import and VM stage are offline. The owner setup tab can also
explicitly acquire these exact official layers from the published GHCR image
(layer SHA256 and byte lengths are pinned above and in the native cache implementation). Do not redistribute
the proprietary harnesses, provider profiles or the test-only agent fixture.

1. Initialize the selected native Runtime data root once, then stop Runtime
   completely. The private `cache` directory must exist. Import the verified
   archives from an owner-controlled private source directory:

   ```sh
   /absolute/release/bundle/native/lyra-runtime guest-paseo-prepare \
     /absolute/private/offline-artifacts /absolute/private/runtime-data/cache
   ```

   The offline command requires the initialized native scope and exclusive
   supervisor and owner locks. It copies only the two compiled release pins to
   `cache/paseo-0.22.4-arm64` as read-only 0400, single-link files. Repeating a
   valid import reuses those files. Existing corrupt files are not overwritten.
   Interrupted imports can leave only already verified layers and do not stage
   anything into a VM. The old 0.22.3 metadata cache is unrelated.
2. Start a newly created isolated offline VM with local SSH enabled and **no**
   project, common or worktree mount and no enabled skills. The native empty
   built-in skills projection is allowed. In the authenticated owner lane,
   open its current terminal handle (`qemu-console-open`) and explicitly request:

   ```json
   {"operation":"qemu-paseo-stage","name":"lyra-qemu-example","terminal":"<current terminal handle>"}
   ```

   The stage validates the current live generation, exact pinned local SSH key,
   no effective project mounts, enabled skills, proxy or bridge, and both local layer digests before sending
   anything. The guest receives only the verified layers over local SSH stdin,
   checks their SHA256 again, and runs the fixed local stage script into a new
   private `~/.local/share/relyra/paseo-0.22.4` directory. Existing destination
   is refused, not upgraded. No SSH forwarding or host shell operation is added.
3. A receipt with `state: "staged"` confirms the package tree and executable
   version check, **not** a running daemon. No service is installed, provider
   is invoked, credentials copied, or test client installed. No automatic
   background staging/first-boot retry is enabled. A failed stage may require
   inspecting its exact private guest nonce directory; never delete existing
   application state or retry an uncertain successful publication automatically.

Opt-in native integration proof (uses only a separate synthetic offline VM
and the already verified archives, no test-agent fixture):
```sh
node runtime/test-rust-paseo-stage.mjs /absolute/clean/release \
  /absolute/pinned/ubuntu-24.04-minimal-cloudimg-arm64-20261211.img \
  /absolute/private/offline-artifacts
```

### Optional one-time first-boot intent (development preference schema)

On creation only, set `paseo_first_boot: true` in the authenticated
`qemu-create` or `qemu-create-configured` request, when the
`paseo_first_boot` capability is available. The native owner refuses missing
verified cache, missing SSH, non-offline mode, any project/common folders or
enabled skills before VM creation. It rechecks the exact live mount/project,
worktree, SSH and network authority immediately before a single staging
attempt. There is no effect on existing VMs or default creations.

The existing VM preference entry is tied to the newly admitted VM directory
identity. A launch reservation is written before launch, then a current
terminal generation and a 180-second readiness deadline are retained. The
owner persists and fsyncs the attempt before guest writes. Crash/interruption
at launch or a claimed staging attempt becomes ambiguous, not retryable.
Stop/restart before staging cancels the bound pending intent; alternate
proxy/proposal starts cannot stage. A manual stage request during a bound
first-boot intent is refused. Public preference is null or one of
pending/staged/failed/ambiguous; generation and deadline are not exposed.

The existing fixed native stage runs under the serialized owner lane, so a
bounded transfer can briefly delay lifecycle/UI requests; no background
daemon is started. Staged is a package receipt only. Automatic retry,
provider setup and service start are not supported. An older binary with
strict preference decoding cannot read a preference entry containing the new
opt-in field: this development checkpoint does not claim downgrade schema
compatibility. Non-opt-in entries omit the new field.

### Owner setup tab

The stopped-only offline import remains available. In the separate optional
Paseo settings tab of the authenticated owner panel, **Paseo → Подготовить кеш Paseo** also admits explicit acquisition or
local import into the active Runtime's private cache. The official download is
limited to the two compiled layer SHA-256 digests and sizes from the public
`getpaseo/paseo` OCI registry; the anonymous pull token is never retained. Hashes
are verified before exclusive read-only publication and on later setup checks.
No external account or service is required. The same setup lease serializes
Ubuntu and Paseo preparation, and a stopped Runtime cancels transfers at the
next bounded check. Preparation does not stage a VM or start a daemon. The
optional first-boot checkbox and manual VM package stage remain separate actions.

### Existing Paseo on the computer

The optional Paseo settings page can recognize and remember a compatible local
macOS desktop app or Unix npm CLI installation. Select a detected installation
or enter its absolute path; clear or recheck at any time. It reads bounded
installation metadata only, never runs the selected executable or changes its
configuration. Selected is not connected. Host selection is independent of the
Linux ARM64 guest archive cache; it does not copy installed host binaries or
credentials into a VM. Windows host support and AMD64 guest package staging are
not established by this workflow.

### Connected host acceptance (test only)

The actual installed macOS Paseo 0.22.4 and a fresh ARM64 guest daemon have
exchanged a synthetic chat and registered the connected guest using an isolated
host daemon profile. The opt-in `test-rust-paseo-connected-host.mjs` proof uses
the official package layers and a pinned same-version synthetic test client;
it never calls a real provider or edits the working desktop profile.

The existing production guest SSH profile still denies all SSH forwarding.
The disposable proof had a deliberately scoped, temporary local forwarding rule
for the sole guest Paseo loopback port and verified that another destination was
rejected. It restored the original policy and deleted its own fixture. The acceptance script is not an installer. The native connection described below is now the normal owner operation.

### Native owner connection

After staging the guest package, open the VM card and expand **Подключение
Paseo**. An explicit confirmation starts the official foreground daemon in the
guest-private `paseo-home`, bound to `127.0.0.1:6767`, relay off, with a fresh
random daemon password. No account or provider is configured. The host listens
only on an ephemeral localhost port; each admitted client stream uses the
current descriptor-pinned SSH identity and a fixed guest loopback socket. It
does not enable generic SSH forwarding, change sshd policy, or allow arbitrary
remote destinations. The connected client count is bounded.

The card displays the direct connection endpoint and password. In the installed
Paseo desktop client use Settings → Add host → Direct connection. Runtime does
not silently alter the existing desktop profile or claim a registered host.
The daemon password is shown only in an explicit authenticated owner response.
Disconnect or stop the VM to revoke the endpoint and stop the daemon; a new
connection gets a different password. Current implementation is ARM64, ordinary
offline VM with local SSH and the verified guest package; proxy mode and other
architectures are not asserted supported.

`test-rust-paseo-native-connect.mjs` verifies the actual installed Mac CLI,
correct/incorrect password, default guest SSH policy unchanged, revocation,
reconnect, password rotation and VM stop in an isolated fresh VM. No provider
accounts are used.
