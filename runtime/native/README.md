# Rust Runtime: native host and core

The current clean distribution is built by [build-rust.sh](../build-rust.sh).
The host is a Rust executable, built with the core as a Rust library (rlib).
The bundle contains the host executable, the matching static Linux relay, the
web panel and their verified manifests. No Python controller, adapter, fallback
or dynamic core library is required by the clean launcher.

## Components and trust boundary

- `host/src/main.rs`, `launcher_supervisor/`, `http.rs`: launch the native
  supervisor and owner service. The distribution and fresh private state are
  validated before serving authenticated requests on loopback.
- `host/src/owner/local.rs`, `clean_catalog.rs`, `vm_store.rs`: the owner
  manages project grants, offline VM configuration and registered resources.
  `disk_provision.rs` and `provision.rs` pin the supplied Ubuntu image,
  prepare the private overlay and publish the NoCloud seed. No image download
  is performed by the clean launcher.
- `host/src/owner/clean_vm.rs`, `vm_pool.rs`, `qmp_registry.rs`: supervised
  QEMU start, stop and restart, generation-scoped private transports, and
  authenticated console input/output. A stale console cannot become authority
  for the replacement process.
- `host/src/owner/clean_trees.rs` and `mount_plan.rs`: register Git worktrees
  from HEAD, validate the authorised checkout at launch, and withdraw grants
  without removing the retained checkout. File access is read-only or
  read-write, subject to owner grants and the required private filter.
- `core/src/`: native file framing and FUSE operations, stateful file handles,
  atomic publication, Git, QMP, console sessions, image pins and seed generation.
  `guest/relay` in the enclosing Runtime provides the Linux mount process.
- `host/src/skill_import_jobs.rs`, `skill_zip.rs` and core skill modules:
  owner-selected skill imports and registry operations, including ZIP extraction.
  Imported skills are not automatically enabled or executed.

The Rust owner is authoritative. A checked path, a retained checkout, or a
stale transport alone cannot grant access. The current clean VM lifecycle is
offline; executable features and their limits are listed in the [Runtime
README](../README.md). The guest Ubuntu base still uses its own cloud-init
system component; it is not the former Python-based host Runtime.

## Verification

Run the build and smoke checks from the [Runtime README](../README.md).
The separate opt-in real VM test exercises two boots, RO/RW FUSE mounts,
worktree isolation, stale-console rejection and shutdown using a fresh
private state and the pinned local image. It does not use a deployed VM
or change an installed Runtime.

Old migration snapshots remain historical evidence in
[the migration log](../../docs/re-lyra/runtime-migration.md) and
[verification log](../../docs/re-lyra/runtime-verification.md).
Retained source-only compatibility and fixture helpers are not advertised
as supported operations of the clean HTTP launcher. No external consumer
of the former dynamic-library ABI is part of this distribution.
