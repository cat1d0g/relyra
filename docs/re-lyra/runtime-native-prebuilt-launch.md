# Standard prebuilt Runtime launch in Rust

The existing stock POSIX release (ordinary controller, Python compatibility
adapter, Paseo SDK, UI, native core/host, broker and guest assets) can now be
admitted and materialized entirely by the native launcher. This is the same
ordinary Runtime and persistent owner root, not Native Local or a fixture mode.
The current installed Runtime is not changed by this source migration.

## Invocation and trust

From the already verified `release/runtime/native/lyra-runtime` executable:

```sh
/absolute/trusted/release/runtime/native/lyra-runtime launch-runtime-release \
  /absolute/trusted/release REVIEWED_RELEASE_MANIFEST_SHA256 \
  /absolute/editable/source /absolute/private/runtime-data \
  /absolute/installed/python3 REVIEWED_PYTHON_EXECUTABLE_SHA256 --port 8765
```

The manifest is the existing flat SHA256 roster in adjacent
`release-manifest.json`; recovery's `prior` / `prior-manifest.json` spelling is
also accepted. Both hashes must come from independently reviewed provisioning
or recovery records, not be recomputed from mutable package contents at launch.
The entry point must be the exact verified stock host executable. Canonical,
owner-approved paths are mandatory; a new private data root can be created as a
direct child of an already-existing owner-controlled parent. The existing
Python interpreter remains a trusted installed dependency (its executable is
pinned, its local standard-library/shared-library installation is not separately
packaged). The ordinary launcher argument shape is unchanged: `--port N`,
optional `--start=...` and `--open`.

The Rust entry point verifies exact package roster and SHA256 bytes, bounded
regular files and physical directories, host/guest architecture, installed SDK
package-lock closure and required client entrypoints. Unlisted, missing,
substituted, symlink/hardlink or altered files are refused; no installs,
network fetching or implicit source-build fallback. The fixed stock roster
must be updated intentionally with future release-layout changes. Strict caps
are 4096 files, 1 MiB manifest, 32 MiB per asset and 96 MiB aggregate. The exact
verified bytes are copied into a descriptor-pinned private run directory, modes
and mtime preserved, then the materialized roster is rechecked. Only the exact
inherited supervisor lock and reviewed interpreter FD survive the exec.

The same `SupervisorLock` and cleanup fence remain authoritative. Native Local
marker, stale fence, unsafe roots and duplicate launch are refused. The existing
native supervisor is exec'ed (same PID) and launches the unchanged ordinary
controller adapter. The editable source and persistent data roots are carried
explicitly and must not overlap. The existing owner ability to register its
editable checkout as a project is preserved; owner-private data is excluded.
Graceful shutdown retains the same native process-group proof and exact run
cleanup. No new agent permission or task/VM behavior is introduced.

## Remaining compatibility

This replaces the *runtime execution* of the 517-line `runtime/launch.py`
preparer for prebuilt stock releases, including its Python snapshot, lock and
handoff. It does not remove that source file: source-build/offline bootstrap
and Windows continue to use the previous entry point. Release construction
itself can still use the existing packaging procedure; the explicit reviewed
manifest and interpreter hashes are deployment inputs. The ordinary Python
`server.py` adapter, its remaining control operations, and Paseo JavaScript
are still real dependencies. No ABI or state protocol change is required by
this launch entry point alone; the executable and its stock release must be
paired with the corresponding current core/worker and SDK versions.

## Verification

Mac ARM64, no provider calls, no production data, no actual VM boot. The new
actual entry point is exercised in `runtime/test_native_release_launch.py`
with `LYRA_RUNTIME_RELEASE_LAUNCH_TEST=1` and existing reviewed prebuilt assets.
Tests cover native exec, actual ordinary Hyper response, exact full dependency
roster, real source/data separation, owner denial, held locks, second-start
refusal, persistence across graceful stop/reopen, stale fence and incompatible
root refusal, wrong pins and mutated/missing/linked/unlisted assets, and the
unchanged source-only snapshot roster. Legacy `launch.py` ordinary HTTP and
project-index tests are also retained. Actual Linux/x86/Windows execution and
live installation are not claimed.

## Совмещённый ABI28/V31 checkpoint

Package, editable source and persistent data must be mutually disjoint. The
standalone launcher checks above passed. The integrated snapshot adds catalog
and console ownership (ABI28/V31), and the additional opt-in guest wrapper
`NativeReleaseGuestTests.test_native_prebuilt_offline_restart_and_console`.
Both actual offline ARM64 boots/restart, ready/read-only mount and authorized
serial witness succeeded up to the final stop action; the wrapper received
`TimeoutError` on stop after its 15-second HTTP timeout, unlike the existing
ordinary test's 195-second timeout. The full stop/remove acceptance is not
passed. Disposable supervisor cleanup completed and its state was removed.
No further run was started after the user's stop request. See migration notes
for the precise handoff and independent V30 forced-readiness comparison.

### Follow-up on the integrated ABI28/V31 build

The opt-in guest wrapper now uses the ordinary lifecycle deadline of 195 s.
The other HTTP tests still use 15 s. No production deadline changed. The
disposable offline ARM64 run passed in 101.056 s, including a 31.99 s stop
and 0.08 s remove. Both private VM and run directories were empty, the
cleanup marker was absent, the fixture sentinel was intact, the temporary
root disappeared and the QEMU PID set matched its initial value. This closes
the ordinary stop/remove gap only. Forced bootstrap readiness remains open.
