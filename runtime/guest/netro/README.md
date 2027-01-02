# Optional netRo diagnostics

netRo 5.0.1 by ALSRKAL is MIT-licensed (see LICENSE). The reviewed official
release is https://github.com/ALSRKAL/netRo/releases/tag/v5.0.1.

The owner may explicitly fetch the matching reviewed archive using the netRo
setup action. The Runtime contacts only the fixed GitHub release URL over HTTPS,
accepts the exact pinned bytes, and never starts a download during a report.
The owner may also import the matching original Linux archive with the
stopped Runtime's `netro-cache-prepare <archive> <canonical state/cache>`
command. The Runtime validates pinned archive and executable SHA-256 values
and does not download the binary on demand. No binary is installed on the host.
Only the pinned local guest memory diagnostic is invoked. Raw netRo output
(including hostname) is discarded; no provider service or account is contacted.

The private cache is `state/cache/netro-5.0.1`; its validated files are
non-executable on the host. A valid existing file is kept unchanged.
For rollback to a Runtime without this cache roster entry, stop Runtime
and move only that cache directory outside state first. If import is
interrupted or the cache is corrupt, a stopped Runtime can retry after
moving the affected cache directory aside. Never modify VM storage.
