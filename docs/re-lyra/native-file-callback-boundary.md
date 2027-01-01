# Native ordinary file owner and compatibility callback boundary

The normal project file engine already owns the approved HostShare, pinned
namespace/handles, atomic mutation, exact version checks and local stream in
Rust. Its existing opaque content-policy callbacks currently execute in the
adapter process. A ctypes address cannot be transferred to the state worker.
There is no raw-policy fallback: project-bearing and historical sessions keep
the existing compatibility boundary until the whole operation is verified.

The reserved, already managed skill-only session has no content callback.
When the exact native registration permits skills and has no approved base
project (therefore no eligible attached checkout), the existing QMP Registry
owns the actual same native FileSession within its generation. The old owner
adapter receives only a private receipt/observation. It does not own file
sockets/namespace or implement a second registry. Preparation, connect,
activation and confirmed native close share the existing QEMU generation
fence; a failed selected native effect cannot retry through the adapter.

## Required project-session cutover

- Factor the current opaque synchronous content interface into a per-mount
  native capability. Keep its exact operation vocabulary: index, read,
  restore, release. Do not change the existing content policy itself.
- In the existing supervised launcher, create a private inherited Unix
  socketpair separate from the serialized state RPC and HTTP adapter bridge.
  Set close-on-exec immediately; only the trusted controller and state worker
  retain endpoints. No listener or guest endpoint. A fixed callback service
  must not call owner RPC, HTTP, provider or shell during a callback.
- For index/read, send one exact existing read-only pinned file descriptor by
  SCM_RIGHTS with the immutable FileVersion. Verify CLOEXEC/access mode and
  fstat before and after the callback, release the transferred descriptor
  immediately. Never accept a path, root, command or descriptor from a guest
  or from a callback reply. Restore accepts only the existing bounded
  original/edited bytes; release accepts only the exact opaque token.
- Bind every callback to the already admitted current root, owner, generation,
  mount slot, exact version, monotonic request number and one outstanding
  reply. Index returns bounded length/raw eligibility/token under the existing
  policy, not a new grant. Retain the current raw proof check and no fallback
  on timeout, mismatch, malformed framing, unexpected descriptor or EOF.
  Use explicit deadlines and bounded response buffers; do not silently retry
  an uncertain callback. A content token belongs only to its exact mount and
  generation, with exact release on reset/close.
- Construct actual native HostShare and FileSession only from the same
  authoritative registration + exact worktree admission. Dynamic attachment
  must consume the existing exact worktree ticket before publishing its new
  stable slot. Observe actual native rows, never a caller-selected mount.
  Keep profile/authorization and all specialized content behavior unchanged.
- Start/close the native local resource off the Registry lock where a
  compatibility callback may wait. Retain the generation fence until exact
  QEMU reap, file worker join, and compatibility token cleanup are confirmed.
  Preserve current revoked/stale handle denial, mutation commit ordering,
  historic codecs, and failure recovery. A broken or delayed compatibility
  service fails closed rather than reopening the previous file owner.

Only after normal project-bearing readonly/read-write, linked checkout,
held-handle revocation, poisoned edit, stale version/rename/close, exact
current peer and ordinary offline VM restart tests pass can the Python
FileSession owner be removed from the production project path. Until then,
the existing compatibility adapter is required.
