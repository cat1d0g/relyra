# Host Shell: запрос из VM и граница доверия

Исследование по проверенной интегрированной round3-копии, без изменения
исполняемого кода, установки или запуска VM. Цель: передать черновик
из VM в очередь владельца, сохраняя изоляцию и отдельно подтверждаемый
native Host Shell plan. Сейчас автоматически передаются только запросы
из явно связанного *локального* доверенного Paseo daemon через
отдельный submit-only Unix socket. Для VM остаётся ручной черновик.

## Что реально гарантирует текущий транспорт

| Участок | Проверенная граница в исходниках | Чего не доказывает |
|---|---|---|
| `native/host/src/ordinary_generation.rs`: Transport/CleanTransport | отдельный приватный 0700 каталог поколения, проверка физической identity, удаление только ожидаемых сокетов после подтверждённого reap/join | идентичность процесса или чата внутри guest |
| `owner/live_qmp.rs`: DirectHandle, direct_spawn_clean | host-owned имя, PID и монотонный handle поколения; проверенная запись VM, shared mount plan, фиксированные virtio-serial endpoints. Для штатного clean boot `spec.bridge=false` обязательно | старый guest dispatch не подключён к clean Runtime |
| `owner/clean_vm.rs`: Resources, check_grants, clean_tick, clean_lifecycle | проверка актуальной identity проекта, режима/filters и pinned mount plan; attach в paused состоянии, fence/stop/restart и cleanup | наличие действительной привязки запроса к конкретному agent/workspace |
| `ordinary_console.rs`: peer; `owner/approved_proxy.rs`: Link::attach | проверка host IPC peer PID и uid (LOCAL_PEERPID/getpeereid на Mac, SO_PEERCRED на Linux) перед использованием строго заданного QEMU transport | PID здесь принадлежит QEMU, а не guest agent |
| `guest/relay/src/daemon.rs` | FUSE на фиксированном `org.lyra.files`, host-owned разрешённые ключи; root-owned mapping `/run/lyra-projects.json` для локального использования | mapping читается внутри VM и не является секретом или доказательством actor identity |
| `guest/dispatch/src/main.rs` и `native/core/src/vm_seed.rs` | старый MCP adapter работает с `org.lyra.host`, принимает session metadata и сверяет путь/ключ с guest mapping. Исторический device разрешён группе ubuntu | metadata и group membership не удостоверяют конкретный chat. Старый host bridge/fixture не следует включать обратно |
| `dispatcher-sdk/observation.mjs`, `owner/paseo_observation/` | заготовка read-only observation через Mac Paseo SDK выбирает зарегистрированный remote server и читает snapshot конкретного агента. Native owner transport/fixtures не подключены к штатному clean flow | совпадение snapshot не связывает полученный virtio кадр с фактическим tool invocation; guest daemon также находится в guest trust domain |
| `owner/shell_proposal.rs`, `paseo-host-shell-request-plugin/server/` | отдельный local submit credential, точная owner binding, shared project identity и SDK context, одна отправка/нет replay | host credential не предназначен для guest/remote daemon. Локальный физический cwd scope неприменим к VM пути |

У QEMU есть уже проверяемая граница поколения. Нет границы
аутентификации **конкретного агентского вызова из guest**. При полном
доступе агента внутри VM другой процесс того же пользователя, а тем
более guest root, может изменить guest metadata, среду, service state
или отправить произвольный кадр от имени другого локального actor.
Проверка локального Paseo context внутри guest и сравнение заявленного
agent/workspace с выбранными владельцем строками не превращают
их в доказательство для host. Секрет, помещённый внутрь VM при таком
доступе, также не создаёт независимую границу. Пин SSH-host key или
удостоверение QEMU transport подтверждают машину/поколение, не
отдельный tool invocation. Нельзя считать текущий guest путь
аутентифицированным только потому, что его ID совпал.

## Возможный следующий вариант A: запрос от поколения VM, источник не подтверждён

Подходит только если владелец явно принимает, что любой процесс
в разрешённой VM может предложить черновик. Это не разрешение на
Host Shell и не утверждение, что запрос сделал конкретный чат.

1. Владелец отдельно выбирает проект и VM, разрешает входящий
   submit-only канал текущего запуска. Host держит exact
   DirectHandle generation/PID, identity и revision сохранённого
   mounted shared проекта, его guest target, expected agent/workspace
   как метки для сопоставления. Не принимать guest-supplied project
   key, host path, VM name/PID/generation, bootstrap parameters,
   scope или owner capability для выбора полномочия.
2. Новый **отдельный фиксированный** virtio-serial endpoint,
   не существующий files/proxy/console/legacy host канал, создаётся
   только по явной заявке запуска; его socket подключается в paused
   фазе из проверенного private generation transport к точному QEMU
   peer. Он не монтируется в guest как host UDS; у guest только
   ограниченный framing endpoint. Нет TCP, внешнего proxy,
   иных host destinations, owner/browser/dispatch tokens, исполнения,
   доступа/списка файлов, выдачи Toolchain и никакой автоматической
   установки/обновления в текущие VM. Новый endpoint должен быть
   предусмотрен в проверенном варианте guest и host release bundle.
3. Из VM поступает только ограниченный строгий proposal frame с
   request ID и точными program/argv/relative inputs, и отдельно
   **заявленные, не подтверждённые** agent/workspace/cwd. Host
   проверяет формат, ограничения объёма/времени, совпадение меток
   с owner-selected scope (несовпадение отклоняется), текущую
   mount identity/revision и поколение до постановки в очередь.
   Совпадение не доказывает actor. Host выбирает единственный
   уже связанный проект; новый worktree/alias/другой mount не
   наследует grant.
4. Ответ в VM только подтверждает принятие или отказ для exact
   request ID и всегда явно означает NOT EXECUTED. Нет list/read/
   approve/run/result/cancel process, command ticket, file contents
   или host secrets. Повторный request ID отклоняется даже после
   dismiss; лимит pending и общий лимит на поколение без silent
   eviction. Неопределённый ответ — никакого автоматического
   повтора или переключения метода.
5. Owner inbox показывает отдельно:
   - **проверенная VM + поколение + выбранный host проект**;
   - **неподтверждённый источник из VM** (заявленный agent/workspace
     и guest path, не аутентифицированный чат);
   - точный непривилегированный draft. Владелец сверяет собственный
     чат и проект, импортирует поля, затем отдельно подготавливает
     и подтверждает обычный native Host Shell plan.
   Не показывать такую заявку в UI как authentic request from agent.
   Состояние очереди не является подтверждением исполнения.
6. Revoke/unshare/mount revision invalidation, stop/restart/reap,
   loss of owner lease/transport или неожиданный writer fence
   закрывают именно этот endpoint и удаляют его незавершённые
   предложения. Никакого переподключения нового поколения или
   автоматического переноса старой scope. Cleanup входит в
   CleanTransport известный набор socket leaves и точный join
   владельца, а не recursive удаление или произвольные сигналы.
   Runtime-песочница и запрет потомков остаются прежними.

Это обеспечивает owner-approved **VM-generation/project scope** и
ограниченную доставку недоверенного черновика. Не обеспечивает
аутентификацию chat/agent/workspace. Владелец 28 декабря в 20:56 подтвердил модель A: достаточно знать,
что запрос пришёл от VM; аутентификация конкретного чата не нужна.
Заявленные agent/workspace можно не передавать вовсе, либо показывать
только как непроверенные метки. Разрешение на выполнение команд по-прежнему
выдаётся отдельно. Начинаем со строгого синтетического submit-only
протокола и lifecycle-тестов; production VM-связь ещё не подключена.

## Вариант B: действительно аутентифицированный agent/workspace

Чтобы утверждать, что запрос сделал конкретный actor, нужен доверенный
источник фактического tool-call события вне среды произвольного
guest-кода: например, host-side Paseo/tool broker, который сам
получает вызов от контролируемой снаружи provider/session, либо
изолированный от всех недоверенных guest процессов компонент с
отдельно доказанной защищённостью. Полный guest root в обычной VM
не позволяет считать такой компонент доверенным только из-за
отдельного user, файла, локального сокета, переменной или SDK.

Доверенный источник должен выдавать однократное подтверждение,
которое связывает **фактический** вызов с owner-selected VM
generation, project identity/revision, agent/workspace и exact
digest черновика, а не просто подписывает guest-supplied строки.
Подтверждение проверяется host до queue insert, не даёт прав
исполнения и не содержит owner credentials для guest. Если источник
сможет выдавать свидетельства произвольному guest процессу, он не
решает задачу. Если требуется per-agent sandbox, она должна быть
принудительно изолирована вне guest root или иметь независимую
системную гарантию. Даже выделенная VM на один чат подтверждает
только назначенную VM, не факт происхождения конкретного tool call.

Имеющийся observation SDK shim полезен для дополнительной owner
сверки зарегистрированного remote host и актуального snapshot;
он read-only, не аутентифицирует происхождение кадра. Подключать
его к обычному owner flow следует отдельно, по проверенным
registration/identity rules, не выдавая snapshot за подтверждение
вызова. На текущей архитектуре варианта B ещё нет. Поэтому в этом
этапе нет нового production endpoint, synthetic acceptance,
изменения guest policy или credentials.

## Минимальные проверки перед любым подключением варианта A

После согласованного изменения модели доверия сначала испытать
только изолированный socketpair и host-owned synthetic generation:

- чужой peer/поколение, stale transport, изменённые mount revision,
  alias/worktree, revoked/unshared project отклоняются до queue insert;
- несовпадающий заявленный agent/workspace отклоняется; совпадающий
  остаётся явно unverified, отдельный owner plan/confirm обязателен;
- строгий frame size/schema; лишние поля/операции, credentials,
  абсолютные пути, неоднозначное JSON, изменение spec, duplicate ID,
  исчерпание capacity, disconnect/partial frame/timeout: fail closed;
- конкурентная revoke/submit, stop/restart/owner lease loss исключают
  late insert и повторное открытие; подтверждённый exact worker join;
- никакого host execution/list/approve/results, сетевого fallback,
  автоматического ре-attach, переноса scope между поколениями или
  расширения существующих files/proxy endpoints;
- только затем отдельная одноразовая offline VM с явно выбранной
  сборкой guest/host; рабочая версия и реальные VM не затрагиваются.

Пока сохранены проверенный local adapter и ручной transfer из VM.
Открывать существующий bridge или перенаправлять host UDS в VM
для ускорения разработки не следует.

## Stage A1: bounded inbox and socketpair codec (implemented)

The owner chose VM-level attribution, not chat attribution. This first
checkpoint implements only a pure Rust owner-side domain in
`runtime/native/host/src/owner/vm_shell_proposal.rs`. **No production listener,
guest tool, QEMU argument, owner UI or VM route is enabled.** The current local
daemon inbox and manual proposal paths continue unchanged.

The future owner adapter must capture `Attached` only from fresh,
owner-verified live QMP identity, mount-sharing revision, currently shared
project and exact attached base share, including mount policy and physical
identity. A path from a guest cannot construct this witness. The endpoint
lifetime ID is internal to the owner; a single selected project per VM
endpoint prevents the guest picking a different mounted project. Its draft
receipt contains no host ID, project/path, approval token, or execution state.
The guest sends only a bounded length-prefixed UTF-8 JSON submit packet, with
exact version, operation, opaque request ID and a restricted proposal spec.
Agent/workspace names and source claims are not accepted. Owner views label
all requests `unverified-vm-workload`, not an authenticated chat.

The domain bounds 16 scopes, 4 pending proposals per scope, and 16 distinct
accepted IDs per scope. Dismissal retains the ID; overload/replay is rejected.
Revocation/retirement drops the scope; stale or missing current witnesses
permanently retire the binding before another submission can be accepted.
An explicit new binding has a new endpoint lifetime, never a recovered old
binding. A lost receipt remains uncertain; do not retry automatically.
Submission never generates execution plans or performs file access.

The Unix socketpair tests exercise the actual frame codec and receipt grammar,
cross-generation and cross-VM denial, stale witness after frame read,
unsharing/replacement, capacity, replay, revocation, strict JSON and unknown
field rejection, invalid input paths, oversized/truncated frames and forbidden
operations. The socketpair is synthetic: these tests do not establish a
real QEMU peer or its lifecycle. The next integration must add a dedicated
pinned transport, enforce a hard framing deadline and connection limit,
one frame per connection, recheck the fresh witness under owner guard **after**
reading and before enqueueing, close/fence on stop/restart/unshare/loss,
and join the transport before exact generation retirement. Owner review/import
must be separate, and prepare/confirm remains explicit. Do not mount host
sockets or reuse the legacy bridge.

## Stage A2: live witness and bounded reader (implemented, disconnected)

`LivePool::vm_proposal_attachment` now captures a typed witness only from
the single local owner: exact registered running clean VM generation,
current QMP-owned unreaped child, current boot/mount observation, selected
shared base project, mount revision, actual attached share identity and
policy. The owner revalidates the native mount/transport pins and live child
before returning. `vm_proposal_peer_attachment` additionally checks the
actual socket peer PID and owner UID before and after the observation with
the existing macOS/Linux peer credential check. A boot acknowledgement
does not authenticate an individual workload. The caller must provide only
the authenticated **owner** selection and a socket opened by the future
dedicated pinned transport. The inactive owner bind API requires the existing
typed OwnerPermit. No new HTTP route or capability is added.

`vm_shell_proposal/worker.rs` adds a submit-only reader with a single
absolute three-second deadline (not renewed by partial reads), nonblocking
I/O, a 32,000-byte frame cap, one active reader per endpoint, and at most
16 readers globally. It never owns the Inbox or calls the LivePool. The
owner polls and joins a completed reader, then obtains the fresh witness
under its generation guard, checks connected peer again, and only then
commits. A single small nonblocking receipt is attempted, with no automatic
retry. Buffered trailing bytes are rejected; any bytes racing after the
peek are discarded when the connection closes. Stale witness, invalid
frame, peer change, disconnect or failed receipt fences that scope.
Cancellation revokes before joining the reader; Drop also joins with no
detached blocking read. A fresh explicit owner binding is required after
retirement. The scope remains submit-only, with no execution/list/results.

Test coverage adds actual synthetic Unix socketpair worker roundtrip,
single-reader guard, stale-witness recheck, absolute timeout with partial
length, explicit cancellation/join, wrong peer PID, extra buffered frame,
global worker bound and transport loss. Real live-witness code is compiled,
not exercised against actual QEMU. No VM is launched, no guest device,
listener, host socket mount, host execution or network port is enabled.

Next integration must first decide a real dedicated generation-bound
QEMU transport compatible with a one-frame logical connection: QEMU
virtio-serial backing sockets can persist across guest open/close, so
the guest framing contract cannot simply assume TCP-like per-open EOF or
half-close. Use existing pinned resource ownership and verify exact QEMU
peer; if it cannot establish the single-frame semantics, fail closed.
Then store one Inbox/Workers pair in the single trusted owner, route an
explicit owner permit to bind/list/dismiss/revoke, and wire stop/restart,
unshare, lost mount/transport/owner to retire before generation cleanup.
Poll after owner admission and revalidate the exact witness after each
frame read. Use only separately reviewed proposal import and existing
explicit Host Shell prepare/confirm; do not make a VM draft executable.

## Stage A3: persistent sequential stream (implemented, disconnected)

This supersedes A2's one-frame physical connection assumption. The
[QEMU invocation documentation](https://www.qemu.org/docs/master/system/invocation.html)
defines a chardev socket as a two-way byte stream; the
[QEMU virtio-console implementation](https://gitlab.com/qemu-project/qemu/-/blob/master/hw/char/virtio-console.c)
handles guest port open/close separately from backend connection events.
The [VIRTIO console specification](https://docs.oasis-open.org/virtio/virtio/v1.2/virtio-v1.2.html)
likewise represents port opening as a control-queue event. These are not a
guarantee that guest close terminates the underlying host Unix socket.
Do not use guest open/close, EOF or half-close as a proposal frame delimiter.

A3 keeps one pinned connected socket per explicit scope. The owner tick
peeks once; if idle, no reader thread or read timer exists. As soon as bytes
are observed, a single nonblocking reader starts a three-second absolute
deadline. Its wait uses bounded OS poll slices to check retirement; the
worker is always joined. The owner then validates the exact current peer
and live generation/shared project, and commits one data-only draft.
A successful receipt returns the **same** socket to idle. No reconnect,
automatic retry, second frame reader or new scope is created. EOF/loss,
malformed or extra buffered bytes, partial-message timeout, invalid
sequencing, replay, stale/revoked scope or uncertain receipt delivery
retires the whole stream. The owner lifecycle remains responsible for
immediate idle revocation on VM stop/unshare/restart.

Wire format: a four-byte unsigned big-endian size (1..32000), followed by
one strict UTF-8 JSON object. First request:

```json
{"sequence":null,"request":{"version":1,"op":"submit","request_id":"0123456789abcdef0123456789abcdef","spec":{"program":"/bin/cat","args":["input0"],"inputs":["a.txt"]}}}
```

Successful receipt:

```json
{"sequence":"fedcba9876543210fedcba9876543210","receipt":{"status":"queued-not-executed","request_id":"0123456789abcdef0123456789abcdef","execution_supported":false}}
```

The next request replaces null with the preceding receipt's sequence.
Sequence values are random, unique within this bounded stream (maximum
16), discarded on retirement, and are **non-authorizing transport ordering
values only**. They neither identify a workload nor grant permissions or
execution. The guest cannot validly form the next sequential frame before
receiving its preceding receipt; this also handles delayed pipelined bytes
that are not present in the socket during the host's immediate peek.
The inner A1 request/receipt schema is unchanged. The owner inbox retains
the existing 4 pending and 16 distinct accepted ID bounds.

Synthetic persistent socketpair tests pass two sequential frames with no
guest shutdown or reconnect, idle without read deadline, one active reader,
stale witness on a later frame, timeout/retirement while reading, wrong
peer, buffered extra frames, old sequence even when arriving after receipt,
ID replay despite fresh sequence, strict envelope, idle revoke and global
16-stream bound. Actual QEMU and owner route remain inactive.

The core currently derives Unix-only port leaves in `core/src/vm.rs` via
`socket_device` / `add_port`; an explicit new shaped, default-off proposal
port must be separate from `files` and the old `host` bridge (which remains
off in the clean launch path). Its fixed socket leaf belongs exclusively
to the existing pinned generation directory and exact retirement list.
It needs typed clean launch admission, guest endpoint provisioning,
bounded owner ticks and explicit owner binding, plus a disposable VM
end-to-end transport test before enabling production. A3 deliberately
does not add QEMU arguments, guest node rules, a listening route, or modify
the existing multi-caller launch ABI before those tests can be run.

## Stage A4: explicitly opted-in real VM proposal transport

The experimental switch `LYRA_RUST_VM_SHELL_PROPOSALS=1` enables the new
owner-only routes and capability flag. Default launch and ordinary restart
do not create the device. Owner-only `qemu-shell-proposal-start` accepts
exactly VM name and selected currently shared **base mount** project key.
It uses the native clean launch path with a separate fixed port
`org.lyra.shell-proposal`, fixed generation-directory leaf
`shell-proposal.sock`, and the existing QEMU-owned virtio-serial bus.
There is no host UDS mount, network port, credential or legacy execution
bridge. Current implementation supports this explicit offline start only;
a combined approved proxy + proposal start is not yet exposed.

The owner checks its authenticated permit, current registry, share
identity, mount policy, reviewed relay and VM revision before spawning.
While the child is paused, the dedicated socket's type, owner and inode
are checked under the pinned generation directory before and after the
actual QEMU peer PID check. The proposal binding is created only for that
paused owned child and exact prepared project. On every submitted frame,
the owner tick rechecks the running generation, live mount observation,
share policy, project identity/revision and actual peer, as defined in A2/A3.
Any malformed/replayed frame or stale witness retires the proposal scope;
no automatic reconnect. Stop, ordinary restart, supervisor loss, invalid
mount authority and cleanup fence proposal workers before retirement.
A global bound of 16 live generation bindings applies. Drafts are ephemeral.

The fixed guest udev rule only grants mode 0660/group ubuntu to
`org.lyra.shell-proposal` when that exact device exists. The rule is inert
on default-off boots, with a precise name-filtered trigger; it does not
grant access to any other virtio port or host path. The actual untrusted
Ubuntu process may submit only data, not execute anything on the host.

Owner API (authenticated existing `/api/project` route, exact shape):
- `{operation:"qemu-shell-proposal-start",name,project}` returns VM catalog.
- `{operation:"qemu-shell-proposal-view",name,generation}` returns the
  bound VM/project and pending drafts; current mount witness must be ready.
- `{operation:"qemu-shell-proposal-dismiss",name,generation,request_id}`
  dismisses one queued draft, retaining its replay fence.
- `{operation:"qemu-shell-proposal-revoke",name,generation}` retires the
  exact generation's proposal scope, no new binding until explicit start.
- Catalog capability `vm_shell_proposals`; each VM row `shell_proposal`
  null or `bound-not-executable`, VM workload source, generation, project.
  No API here creates Host Shell execution tickets. Review/import remains
  separate and explicit.

### Verified disposable offline VM (Mac ARM64)

`runtime/test-rust-vm-shell-proposals.mjs` uses a separate fresh owner state,
temporary projects and an APFS-cloned pinned Ubuntu ARM64 image
(SHA256 7796da5675bf13d2a9b7308b51b655433c4d405b5740994c75bab60ecb72b200).
The independently developed guest CLI patch is a prerequisite for this
acceptance harness. The fixture passed: disabled-by-default capability;
non-owner and unmounted-project start denied; explicit owner start;
non-root Ubuntu access to the precise port; actual static ARM64
`lyra-mounts --shell-proposal-session` sent two sequential proposals over
one persistent device and received exact non-execution receipts; owner
listed two exact drafts with unverified-VM source and no host execution;
wrong generation denied; dismiss/revoke; ordinary restart absent device and
old binding; stop/remove; clean owner shutdown with no recovery marker or
remaining host-runtime entries. The source image and installed VM were
untouched. No host command was run from a proposal. Official project unshare
already refuses a still-mounted project; stale/out-of-band mount witness
retirement is synthetic-tested, not an actual out-of-band edit.

Focused host Rust tests: 12/12 `vm_proposal` including fixed port argv shape;
core `vm_seed` 2/2. Full integration build from the host changes and
independent guest CLI patch sealed successfully. Experimental switch remains
default off. This proof is not a full agent/Paseo approval integration or
an unrestricted Host Shell implementation.

## Stage A5: combined local proxy + VM proposal review (checkpoint, not fully verified)

One explicit owner review can select the existing restricted local proxy
route and the exact currently shared base mount project together, for a
single stopped VM launch. The regular proxy and proposal-only starts are
unchanged. The combined prepare captures the exact registered stopped VM
record/revision, reviewed project/share identity and existing proxy route.
Combined start consumes the one pending review and revalidates the stopped
record plus exact selected project/share. Ordinary proxy tickets and
combined tickets cannot be interchanged; a new review replaces the old
ticket and failure consumes the attempted ticket. Normal restart does not
carry either scope. No guest-side credentials or execution authority.

Experimental capability `proxy_vm_shell_proposals` uses the existing
`LYRA_RUST_VM_SHELL_PROPOSALS=1` opt-in. Prepare:
`{operation:"qemu-proxy-shell-proposal-prepare",name,route,project}`
returns `{name,ticket,review:{proxy,proposal}}`, where proxy is the existing
review and proposal includes project, target, unverified workload source,
single_boot and execution_supported=false. Start:
`{operation:"qemu-proxy-shell-proposal-start",name,ticket}`.
Existing separate revoke routes remain unchanged.

Checkpoint status at user stop: host focused `vm_proposal` tests 12/12
passed against these changes. The new disposable acceptance script
`runtime/test-rust-proxy-proposal.mjs` passed Node syntax checking only.
The isolated release build was interrupted (exit 130) at user stop.
No combined VM was launched, so ticket cross-mode/changed-record rejection
through HTTP and independent resource revoke/restart with an actual
synthetic local-loopback proxy are NOT yet proven. Neither production VM,
installed Runtime, external network/provider nor Host Shell execution
was touched. Resume with fresh isolated build, then run that acceptance
script using the pinned offline image and verify cleanup.

## Round 6 verification update

Owner UI imports a fresh exact VM draft into the matching physical project
without preparing, granting or executing. An outstanding Host Shell review
cannot silently be replaced by another project/browser. The combined review UI
selects a currently shared mounted base project and the restricted local
connection route, revalidates exact catalog before and after confirmation, and
submits only the matching one-use ticket. Default launch still opts into neither.
UI synthetic tests passed (21). The real disposable combined VM test passed two
generations, fake loopback-only PING/PONG upstream, separate revoke of both
channels, ordinary restart with both devices absent, and exact cleanup.
No external destination, actual provider request, or Host Shell execution
occurred in the combined proof.

The separate Linux Paseo adapter is source-ready and passes synthetic transport
and packaged SDK checks; the actual Linux Paseo process has not been tested or
installed. It transmits only a spec through the fixed guest helper, not chat
identity or credentials. All execution still requires separate owner review.

Additional verification: Linux ARM64 Node 22.14.0 in a disposable offline
guest, from a checksum-pinned temporary official archive, exercised the new
actual guest transport module and the real Rust helper. Two exact owner
drafts/receipts were observed, identical spec deduplicated, no host execution.
The remaining unverified scope is running a live Paseo daemon/provider with
the plugin and actual in-app composer; installed components remain unchanged.
