# Linux guest FUSE relay

The relay owns the entire VM-side file transport, mount lifecycle and dynamic
catalog. It uses the existing virtio character device, the same 20-byte request
header and bounded 256 KiB response, and the same Linux FUSE packets. The
native relay is used for both ARM64 and x86_64. The x86_64 Linux protocol and descriptor fixtures pass; a real x86_64 kernel FUSE mount has not yet been verified.

No new guest interpreter, library, socket listener or network service is needed
for the native relay: the musl ELF is statically linked. The guest still has
Python for existing host provisioning and unrelated services.

## Build and tests

The pinned `Cargo.lock` uses serde_json, serde and libc. Use an existing Rust host
toolchain with the requested Linux musl target and cached crates:

    RUSTFLAGS='-C linker=rust-lld -C linker-flavor=ld.lld' cargo build --manifest-path runtime/guest/relay/Cargo.toml --release --locked --offline --target aarch64-unknown-linux-musl --target x86_64-unknown-linux-musl
    cargo test --manifest-path runtime/guest/relay/Cargo.toml --offline --locked
    RUSTFLAGS='-C linker=rust-lld -C linker-flavor=ld.lld' cargo test --manifest-path runtime/guest/relay/Cargo.toml --release --offline --locked --target x86_64-unknown-linux-musl --no-run

The last command prints the Linux fixture test executable; run it on an x86_64
Linux host. It does not need /dev/fuse, root privileges or the network. A real FUSE
mount still requires a Linux guest and host file transport integration test.

For distributing without Cargo/cache, package the reviewed ELF at
`runtime/guest/relay-bin/aarch64/lyra-mounts` and/or
`runtime/guest/relay-bin/x86_64/lyra-mounts`. The launcher stages only explicit
source files/lock and these reviewed ELFs (never a writable Cargo target). ELF
headers must match the guest architecture and have no dynamic interpreter.
Without a packaged ELF the private snapshot builds once using installed local
Cargo in offline mode; a missing target/cache fails with an explicit error. No
interpreter fallback or dependency download is performed.

The native service keeps the established guest executable path
`/usr/local/sbin/lyra-mounts`. Cloud-init writes compressed binary content on new
disks. Existing disks receive the verified complete payload over the private
serial line, with bounded flow control and a 120-second overall input deadline.
The executable is atomically replaced only after checksum verification. The
mount-service revision includes the native binary hash and is committed only
after fresh mount acknowledgements.

## Unicode validation

`src/casefold.tsv` is a generated Unicode case-fold table from Python
`str.casefold()` for the same case-insensitive name collision check as the
existing relay. To regenerate deliberately from the chosen Python Unicode
database:

    python3 -c 'from pathlib import Path; Path("runtime/guest/relay/src/casefold.tsv").write_text("".join(f"{n:x}\t{chr(n).casefold()}\n" for n in range(0x110000) if not 0xd800<=n<=0xdfff and chr(n).casefold()!=chr(n)))'

Do not remove the collision check or allow unvalidated mount path components.

## Inactive VM Host Shell proposal codec

`lyra_mounts::vm_shell_proposal` is a pure, submit-only library module for
a future explicitly owner-bound VM transport. It is not called by `main`,
cloud-init, the file/FUSE relay, or the proxy. No device discovery or open,
network listener, process launch, command execution, result, approval or
credential is implemented. The future caller must provide an already admitted stream with strict
read/write deadlines. The inner one-shot `Session` is for the A1 codec
fixture: it requires the peer to close its response half after the sole
receipt. The persistent A3 transport instead uses `SequencedSession` below.

The outgoing frame uses a big-endian four-byte length and bounded UTF-8 JSON
(up to 32,000 bytes), exactly `{version:1,op:"submit",request_id,spec:{program,args,inputs}}`.
The 32-character lowercase hexadecimal request ID is a caller-created opaque
unique ID, not an authorization token. Program/argument/relative input-name
validation mirrors the owner proposal codec. There is no VM, project, chat or
credential field; no files are read. Only an exact `queued-not-executed` receipt
with the same ID and `execution_supported:false` is success. Unknown/duplicate
fields, stale IDs, malformed/partial frames and any response tail are rejected.

`Session` remembers up to 16 attempted IDs for one endpoint lifetime and
records an ID before its first write. Keep the instance across new one-shot
connections. Any I/O or invalid reply after the first write is `OutcomeUnknown`,
not a failure confirmation; never resend it. Local duplicate rejection is not
a security boundary; the Rust owner still revalidates the actual VM/project
attachment, enforces its own pending/seen limits and gives no execution rights.
The pure codec can be tested without QEMU or Linux device access:

    cargo test --manifest-path runtime/guest/relay/Cargo.toml --offline --locked --lib

The synthetic Unix socketpair tests cover exact outgoing keys, fragmented
receipt, stale/partial/malformed/extra data and one-shot duplicate rejection.
Linux-musl compilation is separate from verifying an actual VM channel.

The persistent A3 wrapper uses the same big-endian length and inner schemas:

    {"sequence":null,"request":{"version":1,"op":"submit","request_id":"<32 lower hex>","spec":{"program":"/bin/cat","args":["input0"],"inputs":["data.txt"]}}}
    {"sequence":"<fresh 32 lower hex>","receipt":{"status":"queued-not-executed","request_id":"<same ID>","execution_supported":false}}

On subsequent requests, `SequencedSession` copies the last successful
response's fresh `sequence` into the next wrapper. It never uses EOF to delimit
a frame, never sends a second one before reading the matching receipt, and
rejects repeated response nonces. The sequence is strictly ordering data, not
a grant or authentication credential. With a malformed, partial, missing,
stale, or repeated receipt or a write/read failure the session drops the
stream and cannot be reused or reconnected; local duplicate ID also retires
it without transmitting. At this library layer, the caller
must construct the pinned transport and enforce actual deadlines. Socketpair
tests verify two successful wrapper exchanges, rejection of duplicate
requests/response nonces, and malformed, stale, partial and write-failure
retirement.

### Explicit foreground guest adapter (default-off)

Once an owner explicitly attaches the dedicated `org.lyra.shell-proposal`
virtio-serial port in the selected VM generation, the guest may start one
foreground process:

    lyra-mounts --shell-proposal-session

This mode accepts **no other arguments**, does not start from cloud-init or
boot services and does not change permissions. Keep the process and its stdin /
stdout pipes open for the entire ordered session; do not launch one process per
request. End of stdin between complete lines closes the session. A malformed
line, duplicate, session limit or uncertain exchange terminates it without
reconnect. If a valid request may have been delivered, do not resend it even
with a new process or ID; the owner must inspect the queue first.

Each input is exactly one LF-terminated JSON object. Start with a submit request.

```json
{"version":1,"op":"submit","request_id":"0123456789abcdef0123456789abcdef","spec":{"program":"/bin/cat","args":["input0"],"inputs":["data.txt"]}}
```

Use a new caller-created opaque 32-character lowercase hexadecimal request ID
for each new logical proposal. No project, VM, chat, source path, token or
sequence is accepted on stdin. The adapter bounds input before parsing and
validates its spec locally, then adds the A3 sequence internally. Its stdout
only contains one JSON line per accepted / rejected input: a confirmed
`queued-not-executed` receipt with its ID and `execution_supported:false`, or
an explicit `invalid-request`, `channel-unavailable`, `duplicate-request`,
`session-exhausted` or `outcome-unknown` status. The same foreground session can explicitly request an owner report
using {"version":1,"op":"result","request_id":"0123456789abcdef0123456789abcdef"}
after a matching submission. The response is awaiting-owner, unavailable, or
owner-result with one outcome (succeeded, failed, declined, cancelled).
Reports are one-time, generation- and mount-bound, manually selected by the
owner and unrelated to any command receipt. An optional, explicitly confirmed owner_text
contains 1–128 UTF-8 bytes of printable ASCII or Russian letters and cannot
be blank. The channel never attaches process output automatically. The ordered session admits at most 144 frames,
including at most 16 submissions. An unavailable channel is not a request to weaken OS
permissions.

The Linux factory lazily opens only
`/dev/virtio-ports/org.lyra.shell-proposal`, after the first valid line. It
requires a direct canonical root-owned `/dev/vportNpM` character node, checks
its exact kernel sysfs `name` and major/minor `dev` attributes, and pins the
node identity before and after the nonblocking/no-follow open and during I/O.
No alternate device, path argument, fallback, chmod, sudo, socket listener or
network is used. Each exchange uses one six-second absolute poll deadline;
there is no readiness preamble. The owner-side transport independently limits
its frame and validates the real VM/project attachment. The guest checks are
not a security boundary against a compromised guest root or proof of chat
identity.

Synthetic stdin/stdout and Unix socketpair tests verify that two input lines
reuse one ordered stream, malformed or oversized first lines never open a
stream, partial responses and duplicate IDs cannot trigger a second request,
and errors cannot fabricate execution results. ARM64 Linux musl release builds;
actual named device access, sysfs and poll behaviour on a real VM remain to be
verified separately. The normal FUSE relay and proxy boot paths are unchanged.
