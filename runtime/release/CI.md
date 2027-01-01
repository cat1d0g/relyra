# CI and release candidates

The [relyra CI workflow](../../.github/workflows/relyra-ci.yml) runs after a
push to `main`, on pull requests into `main`, and when started manually from the
GitHub Actions tab. It uses the GitHub-hosted Apple Silicon `macos-26` runner,
Rust 1.98.1 with the static `aarch64-unknown-linux-musl` guest relay target and
Node.js 24. Dependencies are fetched using checked-in lockfiles; Rust checks,
tests and the sealed distribution build then run offline.

## What the workflow checks

- All five Rust manifests, UI, plugin, SDK and guest package JavaScript tests.
- The synthetic SDK receipt contract.
- A sealed macOS ARM64 distribution from `build-rust.sh`, owner HTTP
  authorization, local recovery, update settings and fresh onboarding (without
  external downloads) with disposable state.
- Archive extraction followed by the real `install-layout` entry point, launch,
  restart, cleanup and release pack validation using a temporary test key.
  The PAX archive preserves the sealed file modes and modification times.

It deliberately does not boot QEMU guests on a hosted Mac, download Ubuntu
images, create external accounts, use provider services or update an existing
installation. Full offline VM and Paseo guest integration remain separate
opt-in tests on a real supported Mac; see [REGRESSION.md](../REGRESSION.md).
Some test cases may remain explicitly skipped by their own conditions.

## Produce a candidate

1. In GitHub Actions, choose **relyra CI (Apple Silicon)**, **Run workflow**,
   branch `main`, and wait for the full check to pass.
2. Download `relyra-unsigned-macos-aarch64-<commit>` from that run. It contains a
   PAX tar.gz with the sealed `dist/` directory, its SHA-256 checksum, the seal
   manifest pin, commit ID and toolchain versions. Automatic checks on pushes
   and PRs also build and verify the archive, but do not retain artifacts.
3. On a trusted maintainer machine, verify the run, exact commit and archive
   checksum. Extract in a new private directory (`umask 077`, `tar -xpf ...`),
   and review/verify the distribution before producing the signed release.
4. Use the existing [offline signing and publishing procedure](README.md) with
   the private production key kept outside GitHub. Include the current
   third-party license notices. The CI checksum and seal pin are integrity
   checks, not a production signature or an independently authenticated trust
   anchor.

The workflow has read-only repository permissions, does not persist checkout
credentials, and does not have a production signing key or create GitHub
Releases. The manual artifact is a **candidate**, never an automatically trusted
update. Only reviewed main runs are retained, and the artifact expires after
seven days.

Runner label reference: [GitHub-hosted runner specifications](https://docs.github.com/en/actions/reference/runners/github-hosted-runners).
