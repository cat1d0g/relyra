# Installing relyra on macOS

This entry point installs a trusted local sealed distribution into one visible
folder. No sudo, old-state import, automatic VM migration, or network download
is performed by the installer.

## Fresh install

Build a distribution from reviewed sources using `build-rust.sh`, or obtain an
authenticated distribution and its expected manifest SHA-256 pin. A hash
calculated from unauthenticated downloaded bytes is not an authenticity check.
The extracted bundle must retain its private modes and physical paths.

```sh
# DIST is the absolute physical directory containing bundle/ and its launchers.
# PIN is the expected 64-character lowercase manifest SHA-256 from the build
# or independently authenticated release metadata.
"$DIST/bundle/native/lyra-runtime" install-layout "$DIST/bundle" "$PIN" "$HOME/relyra"
"$HOME/relyra/relyra.command"
```

The target must not exist. You may instead choose an explicit absolute
physical path with a pre-existing, owner-controlled parent directory which
is not writable by other users. Symlink aliases, an occupied destination,
and replacement of an existing installation are rejected. The install is
staged privately beside the destination, verified, then published without
replacing an existing object. A bad pin does not produce an installation.

The launcher opens the browser automatically. After initial browser authorization,
use the normal local address (default: http://127.0.0.1:8766/). Authorization
is renewed when Runtime restarts. On an unexpected shutdown, the launcher
asks for y/n in Terminal after checking for open state files; it does not
start a second controller while a disk is in use.

## Directory layout

```text
~/relyra/
  .relyra-layout-v1  Native install-layout marker
  relyra.command     Start the sealed app with this installation's state
  app/               Sealed distribution and its launchers
  state/             Native persistent state and recovery metadata
    vms/             VM data and disks (created on first start)
    cache/images/    Base image cache (created on first start)
    *.json           Configuration and project/VM preferences as saved
    host-runtime/    Supervised private runtime snapshots
  temp/              Temporary directory passed to the runtime
```

Configuration, VMs and image cache still live beneath `state/`. Moving them
into separate top-level folders requires a native state-layout refactor and
migration of inode-bound validation, not symlinks or extra state entries.
The installer does not create unused log or backup folders. Existing state
may not be copied wholesale into a fresh root: its recovery identities are
bound to the actual existing directory and lock inodes. The existing legacy
launcher still accepts an explicitly set `LYRA_RUST_STATE`; this installer
does not change existing installations. The current native owner and bundle
security checks remain in force. The native owner derives the whole
installation envelope from the verified bundle, private directory geometry
and the marker. It rejects project, Toolchain and host-file access selections
inside the entire installation directory as well as the old protected paths.
Do not remove the marker. `temp/` is the process TMPDIR, but system
services and third-party tools may still maintain their own platform caches.

For this entry point the integration smoke test is:

```sh
node test-rust-install-layout.mjs "$DIST"
```

## Updates

The installed `relyra.command` invokes the sealed launcher in auto-update mode
before starting the owner. It performs no update network request before explicit
owner enrollment and opt-in. The launcher checks the installed executable hash
before invoking the updater. Unknown or interrupted update state refuses to start
rather than guessing. Disabling automatic checks does not bypass receipt validation.

After the first successful startup and clean shutdown, the owner can explicitly
enroll a separately authenticated release public key, version and exact installed
bundle pin (the public key must not be fetched from the untrusted release itself):

```sh
root="$HOME/relyra"
host="$root/app/bundle/native/lyra-runtime"
pin="REPLACE_WITH_AUTHENTIC_INSTALLED_BUNDLE_PIN"
"$host" release-update enroll "$root" 0.1.0 "$pin" /absolute/path/to/trusted-release.pub
"$host" release-update auto-enable "$root"
"$host" release-update check "$root"
```

Replace the example `pin` value with the authentic installed bundle pin.
After enrollment, use the owner-only Updates tab to view the installed version and enable or disable prelaunch checks. `auto-disable` is the equivalent CLI operation. `apply` and `rollback`
are explicit stopped-only operations; they never migrate or modify VM disks.
No production signing key or initial trust key is shipped by development tests.

## First Linux image

The native guest pack authorizes and stages the official unmodified Ubuntu image.
See [Guest Pack](guest/PACK.md). Release maintainers may mirror exact verified images
at the fixed `images-20261211` tag; for a disconnected install, import the identical
local file. No modified distro or personal VM image is published. The existing
native cloud-init seed configures fresh individual VMs from the verified base.

The first VM creation in the owner UI now prepares an absent base from the
fixed official release, an exact local image, or the separately published
fixed GitHub mirror. It verifies the compiled SHA-256 before publication;
VM creation re-verifies the base independently. On macOS/APFS, a fresh VM's
private immutable base uses copy-on-write cloning when safe and supported,
otherwise the existing byte-copy path is used. It never clones a booted VM.

Optional official Linux ARM64 Paseo/Node packages can be prepared once in the
owner setup tab or imported through the initialized, stopped state's private
cache. See [Paseo package staging](guest/paseo/README.md).
The VM card then offers an explicit offline stage action after local SSH
verification on a clean, isolated VM. This does not start the daemon,
configure a provider, or enable networking. An optional first-boot checkbox for newly created isolated VM stages the
package once after pinned local SSH readiness. The immutable cache must already
be imported. This never starts a daemon service or sets up accounts. An externally
hosted package mirror is not claimed.

Development state compatibility: older strict preference schemas cannot read
entries containing the new first-boot field. Do not downgrade to an older
pre-feature build after using this opt-in without a compatible state backup.

## First-run setup in the owner panel

A new installation with no registered VMs opens **Настройка** automatically.
This screen is for the base VM environment, not an installed Paseo client. It
checks QEMU and `qemu-img` before VM creation; the panel itself can start before
QEMU is installed. On macOS, if Homebrew is already installed, run
`brew install qemu` yourself and click **Проверить зависимости**. No installer,
sudo, arbitrary command or system package change is triggered by setup.

Use the separate image step to prepare and SHA-256 verify the original pinned
Ubuntu Minimal 24.04 LTS image for the host architecture. A local exact image is
an alternative to downloading. Each new VM gets its own immutable base (a
copy-on-write clone on APFS where supported, otherwise a verified safe copy),
private overlay and fresh per-instance initialization. No existing or running
VM disk, SSH key, personalized state, or VM identity is cloned. The actual
provisioner independently rechecks the base digest; setup never creates or starts
a VM. The UI can return to this page to recheck the original bytes.

**Параметры новых VM** saves the owner's validated CPU count, memory, disk size,
regional format, system language and time zone as a reusable form profile.
These are only initial values in the new VM form; the actual create request is
still explicit and validated. Existing VMs are not updated by changing the
profile, and resetting restores the standard initial values. A custom defaults
entry in `vm-preferences.json` is understood only by this newer schema: before
rolling back to an older strict reader, reset the defaults (or use a compatible
state backup). No custom entry is written unless the owner explicitly saves it.

After the base is ready, choose **Продолжить к настройкам Paseo** or
**Продолжить без Paseo**. The separate optional **Paseo** page distinguishes two
independent tasks: choosing an already installed host app/CLI, and preparing the
verified Linux ARM64 0.22.4 guest archives. Known installations in standard
locations are displayed, or the owner can enter the absolute installation/CLI
path. Recognition checks the local upstream desktop bundle or npm CLI layout and
metadata without running the executable. It is not a publisher signature check
or a connected daemon receipt. Selecting or clearing only saves a private owner
preference; it does not change the installation, provider or account settings.
The current native host selection recognizes macOS desktop/CLI and the Unix npm
layout; only macOS Apple Silicon has been exercised end to end. Windows host
runtime and AMD64 guest package preparation are not implemented/verified here.
Clearing the host selection restores the absence of the optional preference
field; clear it and reset custom VM defaults before downgrading to a strict older
reader. Actual host connection remains a separate explicit Paseo action.
The Linux cache uses only the two compiled OCI blob digests from
`ghcr.io/getpaseo/paseo`, an anonymous public-registry token, and bounded HTTPS;
local exact inputs remain available. No account or provider is configured, and
no guest or daemon starts. Preparation verifies hashes, retains immutable files,
and never overwrites corrupt entries. Restart or return to either tab to resume.

CI can exercise the real fresh launcher, persisted/revalidated VM defaults and
unavailable/corrupt inputs without network or a VM. Exact local fixtures or
official acquisition are opt-in:

```sh
node test-rust-onboarding.mjs /absolute/private/dist
node test-rust-onboarding.mjs /absolute/private/dist /absolute/original.img /absolute/private/paseo-artifacts
node test-rust-onboarding.mjs /absolute/private/dist --official-ubuntu --official-paseo
```
