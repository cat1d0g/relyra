# relyra Dispatch owner handoff

Separate opt-in Paseo plugin for the clean Rust dispatch queue. It has no
agent-open hook, model-call tool, automatic host discovery, credential
sharing, or installation side effect.

1. In Runtime's authenticated owner API, bind the exact shared project
   and the chosen existing local parent agent ID. Obtain its opaque scope.
   Create a pending task in that queue. See ../dispatch-clean-queue.md for
   the supported owner operations.
2. On the daemon that actually owns that parent, explicitly provide the
   existing private LYRA_RUST_DISPATCH_TRUST_DIR. This plugin uses only its
   local Unix socket; without that bridge the screen is unavailable.
3. Open Dispatch, enter the project key and owner-approved scope, select
   a pending task. The plugin refreshes the exact existing parent and
   workspace on that daemon and lists thinking options only for the
   parent's exact current provider/model. It never picks another host,
   account, provider, model, or quota. Unsupported exact reasoning IDs
   require a manual handoff; no silent effort downgrade.
4. Review the displayed scope, exact task prompt, local daemon, parent,
   workspace directory and provider/model/effort. Confirm once within two
   minutes. This is the owner's explicit mapping of the queue scope to
   the shown workspace; the plugin does not infer a project/path mapping.

A durable queue claim precedes SDK creation. The adapter creates one
ordinary non-background child using the selected existing workspace's
agent API. It does not create/hide a workspace, copy login/provider
options or change permissions. Creation initially has no task prompt;
the adapter verifies the returned child, workspace, parent labels, model
and both configured and effective thinking options. It checks the original target again and sends once
with queued behavior only if the child is still an unused idle/initializing draft. If the returned draft has a different/unknown effective effort or changes state before the send, it remains a draft and receives no prompt. No automatic replay after a lost response. An
uncertain create/send is explicitly unresolved and requires native Paseo
inspection. The queue and SDK do not share an atomic transaction.

Status is a refresh of that exact child, not proof of completion.
The owner checks its native conversation and may explicitly record a
summary after the SDK reports idle with no active, queued, or awaited work. No chat transcript is read
or sent to the queue. Active-turn cancellation is not available in the
public SDK: use the native Paseo Stop action, then explicitly withdraw
the journal entry after a verified non-running snapshot. Archive/detach
are not used to pretend an agent was stopped.

The in-process adapter retains the one-use receipt only while it is
running. A restart loses this in-memory association, not the durable
queue claim; inspect the native chat and resolve the claim manually,
never re-launch it automatically. No provider/agent is started by opening,
refreshing, or preparing the screen.

Verification: both entries compiled with the installed Paseo desktop 0.22.4
plugin compiler. The evaluated server bundle and real 0.22.4 SDK handled
a synthetic handoff through a disposable Rust owner and its Unix bridge.
Only the daemon behind the SDK was mocked: no plugin installation, UI host,
actual child conversation, provider call or model usage. A successful send
in this smoke means acceptance by the stub, not a live model response.

Run the portable unit tests with `node --test adapter.test.mjs`. For the
optional macOS integration test, from this plugin directory:

```sh
app="$HOME/Applications/Paseo.app/Contents"
helper="$app/Frameworks/Paseo Helper (Plugin).app/Contents/MacOS/Paseo Helper (Plugin)"
ELECTRON_RUN_AS_NODE=1 "$helper" ./packaged-sdk-smoke.mjs /absolute/path/to/clean/dist "$app/Resources"
```

### Real daemon smoke on macOS (Paseo desktop 0.22.4)

From this directory run `sh ./test-live-daemon.sh /absolute/path/to/clean/dist`.
The test creates a fresh private directory and profiles, disables relay,
dictation, voice and built-in providers, starts the actual installed daemon and
loads the two plugins with the actual worker lifecycle. Its separate synthetic
provider implements only a minimal in-memory prompt lifecycle (no commands,
models, network or accounts). Paseo runs inside a macOS test sandbox allowing
only local communication. The clean Rust owner starts separately in native
offline mode: the outside test sandbox denies system setuid `/bin/ps`, required
for the supervisor's normal zero-live-process cleanup proof. The test validates
real workspace/parent/child identity, requested and effective medium,
one-shot confirmation, the owner-reviewed completion receipt and the Rust
supervisor's graceful shutdown. No working daemon settings or projects change.
The isolated profile is retained for troubleshooting. A real production
provider, installed user's Paseo profile and client-screen rendering were
not tested.


### Rust Check · manual owner handoff

The **Rust Check** workspace panel prepares a plain JSON proposal. It is
deliberately not a shell tool, RPC execution route or permission. Copy the
project key from the authenticated Runtime project panel, enter the selected
root file and list (up to 32 explicit .rs files under src/), and copy the
proposal. The workspace path comes from Paseo's current workspace ref; aliases
and different project roots do not match.

In Runtime, paste it into the exact project's Rust Check request input and
click **Загрузить запрос Rust Check**. This only populates the existing project
form, rejects a different project key/root, and makes no HTTP call. Selecting
the toolchain and confirming the native plan (exact selected source files and
SHA-256 digests) remain separate owner actions. No browser owner token,
draft ID or toolchain authority crosses into Paseo, and there is no automatic
network or subprocess request from the workspace panel.

Once native check returns a matching receipt, the owner can copy its bounded
status and digest JSON back to the workspace panel. The panel checks equality
with its current normalized proposal. This manually transported receipt is
informational, not authenticated evidence or authorization. The normal native
Rust Check restrictions remain unchanged: no Cargo, dependencies, linking,
test execution or arbitrary commands. Check-request parser contract tests,
owner UI import/approval tests, and packaged Paseo 0.22.4 compilation verified;
client GUI/render and a new native compiler invocation through this screen
were not performed.

## Queue authoring from Dispatch

With the existing owner-bound project key and scope, refresh Dispatch and choose
«Новая дочерняя задача». Set title, prompt and reasoning, then «Добавить без запуска».
For a completion-reported task, «Следующая задача» links a fresh task by ID.
No chat history or previous prompt is copied. Both actions use the displayed
Rust revision. After any uncertain response refresh the queue before acting.
Creating an entry never calls the model. Review the exact parent and workspace
and confirm separately to submit. Binding and sharing remain owner-only.

The isolated test now creates tasks through the production plugin RPC instead
of writing to the socket directly. It also checks stale replay, a follow-up,
cancellation and the final Rust owner view. The SDK daemon test uses a static
provider, no real model and no installed plugin changes. UI not manually tested.

## Проверка экрана Dispatch

Для завершённой или отменённой записи доступен архив очереди. Нативный чат не меняется. При наблюдении запрошенный режим показан отдельно от effectiveThinkingOptionId дочерней задачи. Отсутствие значения не заменяется запрошенным режимом. Для завершения владелец сверяет ответ в чате и вводит итог вручную. История чата не импортируется.

test-live-daemon.sh запускает собранный index.client.tsx и обработчики экрана через test-fixtures/real-daemon/screen.mjs, настоящий DaemonClient, серверный плагин, временный Rust owner и статический провайдер. В тесте заменены визуальные компоненты и планировщик хуков React. Внешний вид и нативная навигация требуют отдельной проверки. Сценарий проверяет также несовпадение ревизии, запрет архива активной задачи и очистку.
