# Native owner project folder chooser prerequisite

The existing Projects UI sends the exact owner request
`{ "operation": "choose", "name": "" }` to `/api/project`. On a
nonempty response `{ "path": ... }` it sends a separate existing `add`
request; the picker itself never adds a project or grants a VM mount.
The Python chooser runs the fixed macOS system folder dialog (180s),
Windows Forms dialog or `zenity`; cancellation/nonzero exit returns an
empty candidate. The existing native direct owner does not yet expose
that operation.

## Isolated prerequisite verified (not integrated)

- `runtime/native/host/src/desktop_authority/folder_picker.rs` and
  `folder_picker_tests.rs` only: no module registration, ABI, state-pipe,
  native bundle packaging or current HTTP route change. Exact same
  `LocalGate` Arc and consumable `OwnerPermit`, not merely the same port;
  desktop/guest and disabled fixture admission denied. Exact request
  shape, no caller pathname, program, shell, args, environment or grant.
- Fixed `/usr/bin/osascript` and existing AppleScript dialog text; fixed
  system `/usr/bin/zenity` if installed, no arbitrary PATH search. One
  retained modal per owner lifetime; release owner/index lock before
  waiting. 180s deadline, 16KiB stdout and 64KiB discarded stderr,
  UTF-8 lexical absolute candidate with exact trailing CR/LF trimming,
  no canonicalization/real filesystem admission inside picker. Nonzero
  exit/cancel empty; existing separate Index::add remains sole protected
  directory, inode and path policy gate. No raw stderr or path log.
- Shutdown closes admission, cancels and waits bounded for only the
  exact direct child. Fresh confirmed-running Child before kill, never
  signal after unknown wait or reaped status; any uncertain child retained
  and owner fenced. Integration must carry that failure to durable native
  supervisor recovery; no claim to kill arbitrary/detached OS GUI helpers.
- Isolated minimal copied exact existing LocalGate/Error Rust crate,
  **5/5 fixed synthetic tests passed**: duplicate/cross-gate/disabled
  admission, exact candidate and cancel, timeout/oversize cleanup then
  fresh admitted dialog, actual confirmed-running direct-child cancellation
  and no admission after close, simulated ECHILD no retry/kill. Strict
  Clippy passed after the reduced test harness type-checked the existing
  RPC-only test helper otherwise unused in that minimal crate; no shared
  source lint suppression. Independent static review accepted.
- Actual macOS dialog/dismissal and Linux graphical session behavior not
  verified; no real user dialog opened. Windows remains existing explicit
  fallback. One owned child is verified, not disappearance of every OS
  modal after timeout.

## Next private staging integration

An explicit trusted-bundle-only stopped synthetic picker fixture may
exercise the actual owner HTTP route, exact singleton request admission,
concurrent ordinary catalog while chooser works, cancellation/empty
response, and exact supervisor cleanup. Fixed private candidate under the
existing disposable fixture root, no real dialog, no VM boot or project
mutation. Ordinary production/default/guest paths remain disabled until
separate authorized integration; no daemon restart needed for this slice.

## Staged actual HTTP synthetic picker verified (not production)

- Private three-way rebase on published management changes retained all
  existing diagnostic/preview flags, routes and package sources. Explicit
  **trusted-bundle-only `stopped-picker-fixture`**, not ordinary owner
  default or external guest/desktop endpoint. Same actual LocalGate
  OwnerPermit, one retained synthetic Picker outside Index/VM/owner lock;
  fixed disposable private `fixture/project` directory inode/descriptor
  and owner/mode revalidated before/after. One fixed harmless printf child
  returns only exact candidate, subsequent fixed false maps to empty cancel;
  bounded synthetic modal delays allow concurrency proof. No real GUI,
  mount, project write, arbitrary path or other fixture mutation. Read-only
  catalog remains available. Shutdown closes admission/cancels exact child
  before task drain, uncertainty retains native supervisor recovery marker.
- Private full host compile with management merged: picker focused **5/5**,
  strict locked offline host Clippy/release clean, independently reviewed.
  Actual trusted stopped native owner HTTP fixture **1/1 in 3.539s**:
  wrong owner/desktop/extra request denied, simultaneous requests one
  200 exact fixed candidate and one 409 busy, independent catalog completed
  while modal active; no project registry created, explicit add denied;
  second chooser empty cancel, replacement candidate inode rejected,
  shutdown during active chooser canceled and owner/supervisor/temp locks
  and snapshot cleaned. No cached image or QEMU/GUI opened; sole current
  independent production QEMU42044/worker41918 unchanged and zero fixture
  roots. Ordinary source stage packaging copied 84 host + 41 core inputs
  byte-exact incl picker and published management modules.
- Exact private tested staged files published only after original shared
  bytes matched captured published management sources. No production
  artifact/restart by this slice. Ordinary actual macOS dialog/dismissal
  and Linux zenity remain unverified; Windows existing fallback unchanged.
  Future InteractiveOwner integration must be explicit, not this synthetic
  fixture mode. Full combined suite after the separately scoped Shell
  protocol16 source merge remains pending; focused/actual fixture verified.
