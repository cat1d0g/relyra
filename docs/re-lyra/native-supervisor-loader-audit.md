# Native supervisor loader audit (read-only, no rollout)

The current ordinary release is V19/ABI20. The verified source and actual
production freeze were updated for native POSIX directory skill ingestion.
The ordinary process tree is still Python launcher 9148 (parent launchd),
Python controller 9153, Rust owner state/QMP worker 9154 and QEMU 9268,
with native network helper and existing Go gateway. No worker/guest or
permission behavior changed in this audit.

## Exact existing interpreter

The launcher and controller both run the same canonical installed CPython
3.14.0 executable in Python.framework, versions/3.14/Resources/Python.app.
The local signature metadata reports Developer ID Python Software
Foundation and a universal Mach-O. This is signature metadata, not a
notarization or runtime resource-integrity attestation.

The fixed isolated process probe used only that already-used executable,
a cleared environment with fixed PATH/LANG, and -I -S -B. The result
confirmed isolated/no-site/no-user-site/ignore-environment/dont-write-bytecode.
sys.path was exactly the installed framework's python314.zip, standard
library directory and lib-dynload; no site-packages, user home or
PYTHONPATH entry. The zip candidate is absent today, not an immutable
absence: its parent is group-writable.

## Blocking provenance facts

- Framework version, Resources/Python.app, Contents/MacOS, interpreter,
  libpython, lib, stdlib and lib-dynload are root:admin mode 0775. The
  current user belongs to admin gid80. The inspected interpreter and
  directory ACL listings show conventional group write, no ACL deny
  evidence. The Versions ancestor is also group-writable. Therefore a
  strict non-group-writable executable/dependency trust check cannot pass
  with the present installation.
- Metadata-only stdlib inventory, excluding third-party site-packages:
  348 directories, 6121 regular files (5563 code-extension files), and
  2 symlinks. All counted directories and regular files are group-writable
  to a group the user belongs to. No contents or user packages were read.
- Actual controller had 30 loaded executable/framework code paths; all 30
  are group-writable, none symlinks. These included libpython, extension
  modules and packaged crypto/compression dylibs.
- Inspected ARM64 Mach-O metadata for 82 selected existing installed
  binaries/extensions (all mapped framework code, interpreter/libpython,
  and standard lib-dynload .so files). No read failures, 92 direct system
  dependency entries and 15 framework entries; no other absolute or
  relative target and no LC_RPATH entry observed. System dyld/shared-cache
  integrity and future dynamic loads are not certified by this count.

Existing staged native controller supervisor retains a nofollow
interpreter descriptor and checks canonical path/metadata immediately
before Command::new(path). That checks identity, not integrity across
path-based exec, imported standard-library source/bytecode/zip and dyld
loading. Even a valid executable signature and a previously verified
manifest do not make group-writable directories or imports immutable.
The isolated child probe passed, but the production loader trust gate does
not. No permission/change, quarantine repair, new dependency or test
controller startup was performed.

## Remaining migration boundaries (ordered by architectural value)

1. Native launcher/supervisor and actual owner entrypoint. launch.py
   (452 lines) still packages the ordinary source/release and supervises
   the existing Python controller. Standalone native owner/bundle modes
   and transitional supervisor exist only as explicit disposable fixtures.
   A transitional production deployment would need an explicitly trusted
   existing interpreter/framework/stdlib closure or owner-authorized
   immutable reviewed runtime, fixed import policy and verified path/exec
   lifetime. Do not repair system Python permissions automatically, nor
   copy arbitrary user libraries. If the goal is no Python, hardening an
   interim Python entrypoint indefinitely is not the same as removing it.

2. Native VM resource/content parity. Ordinary qemu_preview.py (836),
   vm_backend.py (331), vm_settings.py (598), filesystem/live_files.py
   (777) still compose already-native disk/console/handle/share/device
   primitives with the original Python management adapters and content
   policy. Explicit synthetic raw/project-path/skill/worktree/SSH/gateway
   modes are native and tested, but not a full production policy
   substitute. The old ordinary projected content and identity-specific
   behavior must not be silently replaced or extended. An explicitly
   chosen legitimate raw/project-path production mode could be reviewed
   independently; not automatically enabled for existing mounts.

3. Agent and permission authority belongs in Paseo. server.py (1799),
   dispatch/paseo_runtime.py (624), host/host_mcp.py (857) and associated
   adapters retain existing authenticated SDK lifecycle/HTTP/approval
   routes. Native receipt/store/validation/bridge primitives are deployed,
   while the native owner observation and mock-operation modes are
   staged. Future legitimate agent functionality should use the existing
   authenticated documented Paseo plugin/SDK boundary, not bypass it.
   Unrestricted host stdio MCP children can escape simple Darwin process
   groups; a native replacement still needs verified containment or an
   explicitly agreed narrower trusted-server/process policy. Do not
   silently weaken the existing behavior or invent a kill-all guarantee.

The source scan counts 13,080 Python lines outside native/, guest/, UI,
and tests, including fallback/lab code and thin adapters; this is not an
active-runtime percentage. Skill package directory streaming is native;
ZIP and frontmatter/metadata parsing (skill_bundles.py 337 lines total)
remain existing Python. A vetted ZIP library and offline cache/review
would be preferable to building another archive parser; do not download
dependencies automatically. Windows fallback and full x86 host/guest
equivalence remain separate platform validation requirements.

This is a deliberate pause at the actual trust and parity boundaries,
not a claim that the ordinary live Runtime is completely Rust or
that a production supervisor was activated. The verified V19/ABI20
release remains live.
