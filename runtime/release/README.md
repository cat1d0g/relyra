# relyra release preparation

Publish binary release assets instead of pulling code into an installed runtime.
The local maintainer packager does not log in, publish releases, download files,
or create a production signing key.

## Build and sign

Build separately for each supported macOS architecture on a trusted build machine:

```sh
cd runtime
./build-rust.sh /absolute/private/output/dist
node release/pack.mjs 0.1.34 /absolute/private/release-ed25519-key /absolute/private/new-release /absolute/private/output/dist
```

A second sealed distribution (for the other architecture) may be supplied as an
additional argument to `pack.mjs`. The output contains `manifest.json`,
`manifest.json.sig` and one `relyra-macos-<arch>.zip` per target. The manifest
binds the stable version, repository name, architecture, exact compressed
archive hash, byte size and native bundle pin. The packager verifies the sealed
file roster, archive bytes and signing-key file permissions before signing.

The signing key belongs to the release maintainer, stays outside the repository
and must never be embedded in the application or published. Share only its public
key by an independently authenticated channel. Do not enroll a new key fetched
from the same untrusted release metadata.

The initial release verification key is `release-signing.pub`. Its ED25519
fingerprint is `SHA256:Xa+52RlCDKotWPNGZVnxKRp/z3cIXNFg8sGjwPLc2sY`.
First-time users should authenticate the fingerprint independently before trusting
it. A key and signature downloaded from the same compromised account are not
independent proof. The private key is not part of this source tree.

After an authorized review, publish the signed output files together with the
third-party license notices on
`cat1d0g/relyra` as a stable release tagged `v0.1.34`. Prefer immutable releases.
The uploader must be logged into the intended publishing account. Do not publish
an unsigned archive or private key. Existing VM disks and state are never release
assets. An update may be applied only with the native runtime stopped and its
cleanup/ownership checks satisfied.

Run the local packaging regression with a disposable signing key:

```sh
node release/pack.test.mjs /absolute/private/output/dist
```

The test uses no GitHub credentials or network. Official unmodified Linux base
images and the independently verified guest pack are separate release assets;
modified Ubuntu images and personal VM snapshots are not distributed.

Public release builds remap local home, compiler cache and source paths in both Rust binaries. The release packager also rejects personal-looking absolute build paths before signing; this is a targeted guard, not a substitute for reviewing the entire release and source for credentials or personal data.

## Verify a downloaded release (macOS)

In a private download directory, place `manifest.json`, `manifest.json.sig`,
`relyra-macos-aarch64.zip` and the independently authenticated public key
`release-signing.pub`. Use the intended target architecture when more are shipped.

```sh
umask 077
awk '{print "relyra-release " $1 " " $2}' release-signing.pub > allowed_signers
ssh-keygen -Y verify -f allowed_signers -I relyra-release -n relyra-release \
  -s manifest.json.sig < manifest.json
shasum -a 256 relyra-macos-aarch64.zip
```

A successful signature is necessary but not sufficient: compare the archive
hash with the appropriate entry's `sha256` in the authenticated manifest before
extracting. Extract the archive into a new private directory using `unzip` and
`umask 077`; pass that directory and the entry's `bundle_pin` to the fresh
[installation procedure](../INSTALL.md). Retain the accompanying third-party
notices when redistributing the binary package.

### Offline VM disk reduction (macOS)

Disk reduction is available only with owner-local `e2fsprogs` and `gptfdisk` installed (Homebrew: `brew install e2fsprogs gptfdisk`). The actual virtual disk limit is distinct from allocated host bytes. Runtime assesses a private offline copy, supports the pinned Ubuntu GPT layout with the final ext4 root partition, and requires at least 512 MiB of available root filesystem space after resizing. The minimum cannot be smaller than the pinned base image and is rounded to an integer GiB. Unsupported layouts and uncertain validation are rejected. The UI warns below 3 GiB of estimated free space. Applying a decrease requires a stopped VM, explicit owner confirmation, revalidation, filesystem checks, and an atomic overlay exchange. The original overlay and its manifest remain in a private backup within the VM directory; an interrupted exchange is rolled back before the machine is admitted. No guest or user disk is automatically started, shrunk, or removed by assessment.
