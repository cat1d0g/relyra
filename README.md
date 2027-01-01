# relyra

A local virtual-machine runtime and developer-tooling layer written in Rust, with a web management interface and Paseo plugins.

- Isolated Linux virtual machines and shared project folders.
- Owner-approved host commands, toolchain permissions and local integrations.
- Local Git worktree support and read-only Git inspection.

The runtime and its build instructions are in [runtime/](runtime/README.md). See [automated verification](runtime/REGRESSION.md) for tested capabilities and current limitations.

## Compatibility names

The product name is **relyra**. Existing tools still use the launchers `Lyra.sh` and `Lyra.command`, the startup prefix `Lyra Runtime:`, and `lyra-*` binaries and plugin IDs. Keep these names in scripts and integrations.

Existing installations retain their state paths, `lyra-qemu-*` VM names, `.lyraignore` files and `LYRA_*` settings. The UI still uses `lyra-token`, `X-Lyra-*` headers, `lyra-owner-*` storage keys and JSON fields such as `lyraignore`. The `docs/re-lyra/` directory and historical verification records retain their original names.

See `runtime/release/README.md` for local signed release packaging.

See [installation and storage](runtime/INSTALL.md) and [guest pack](runtime/guest/PACK.md).
