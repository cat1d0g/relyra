# Local task handoff queue

The clean Runtime keeps a durable, owner-approved handoff journal. It does
not start agents, call a model, select a provider, manage accounts, or
connect to Paseo instances. A finished handoff only means a trusted local
adapter reported a receipt; it is not evidence that a real agent ran.

## Owner and adapter

The authenticated owner uses the existing browser API `POST /api/project`
with `{"operation":"dispatch-queue","name":"","request":{...}}`.
A request contains a fixed operation below. The project is an existing
approved shared project key. The owner binds a logical parent identifier
(not a verified live chat) to that project. The queue retains the exact
project directory identity; another project at the same path does not
inherit an old parent scope.

For a separate same-user local integration, explicitly set
`LYRA_RUST_DISPATCH_TRUST_DIR` to an empty canonical private directory
(mode 0700, short enough for a Unix-domain socket). The native owner
creates `dispatch.sock` and `dispatch-capability.json` in it; both are
retired when the owner stops. It is not a guest mount or model-facing
credential. Keep it separate from project/state/bundle and other bridge
trust directories. Only the trusted local integration, with its own
capability and the particular owner-approved parent scope, sends JSON to
`POST /api/dispatch-queue` on that socket with `Host: localhost`,
`Content-Type: application/json`, exact content length and
`X-Lyra-Dispatch`. The bridge does not accept browser, Skills, MCP or
Shell credentials. It is disabled without the explicit trust directory.

All operations contain `project`. Owner-only `scopes` lists scopes for
that project; `bind-parent` additionally takes `parent`
(opaque logical identifier) and `expected_revision`. The result includes
`parent_scope.scope`, an opaque identifier to share only with the
approved local adapter. Other operations contain the exact `scope`.

- `list`: records for that scope.
- `status`: exact `task` in that scope.
- `create`: `title`, `prompt`, `reasoning` (low, medium, high or max)
  and `expected_revision`. Records a pending handoff.
- `new-task`: same request plus terminal `previous` task in the scope;
  creates a new handoff, does not claim that a prior agent is reused.
- `archive` and `cancel`: exact `task` and `expected_revision`;
  withdraw a pending/claimed handoff, invalidating a claimed receipt.
  Archive may also retain completed/cancelled history. They do not stop
  any external process.
- Trusted adapter only: `claim` with exact `task` and
  `expected_revision` reserves a single pending handoff and returns a
  random one-use `receipt` (only its hash persists). `report` with
  `task`, `expected_revision`, `receipt`, `summary` records a
  completion-reported handoff. No automatic replay if a claim is lost.
  A stale, incorrect or duplicate receipt cannot mutate the journal.

Replies have `revision`, `execution_supported:false` and
`handoff_only:true` plus the requested scope/task/list. Revisions are
required on all changes. The default limit is four active handoffs per
parent/project: pending and claimed only. Archived, cancelled and
completion-reported tasks do not consume active slots. History is
separately bounded (256 tasks, 32 parent scopes and 512 KiB durable state);
it is never silently evicted. The adapter may not bind or list all
parents. A missing or no longer shared project denies access.

## Verification

Run the private opt-in synthetic test:

`node runtime/test-rust-dispatch-queue.mjs /path/to/clean/dist`

It uses a fresh owner and project, the local scoped socket, synthetic
prompts and receipt, then reopens the same private state. No VM, actual
Paseo SDK integration, agent, provider or external network call occurs.
