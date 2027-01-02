# Автоматические проверки · 01.01.2027

Проверки проводились в отдельных временных каталогах, без доступа к рабочему состоянию.

| Набор | Прошли | Ошибок | Пропущены |
| --- | ---: | ---: | ---: |
| Rust core | 136 | 0 | 3 |
| Rust host | 341 | 0 | 21 |
| Guest dispatch | 12 | 0 | 0 |
| Guest harness | 3 | 0 | 0 |
| Guest relay | 27 | 0 | 0 |
| JS | 160 | 0 | 3 |
| SDK receipts | 9 | 0 | 0 |

Два дополнительных JS-файла не запускались: нет установленных `@getpaseo/client@0.22.3` и `zod` из lockfile. Локальный npm-кеш неполный, сетевых загрузок не выполнялось. Все пять Cargo check, release build, полный owner smoke и синтетический сценарий аварийного восстановления прошли. Исправлен тестовый subprocess с временным TMPDIR; сохранена точная валидация worktree-запросов до проверки VM.

В запечатанной финальной сборке прошли реальные отдельные offline ARM64 VM: горячее добавление/удаление самостоятельных общих папок (одна VM запущена, другая остановлена), отзыв открытого дескриптора, сохранение после рестарта, запрет устаревших запросов; ограниченный Git status через разовое подтверждение и фильтрованный агентский результат без изменения индекса. Временные VM удалены. Реальный отдельный Paseo 0.22.4 Skills/MCP каталог прошёл; на предыдущих совместимых сборках также прошли два запуска offline Ubuntu с worktree, локальный Host Shell inbox и Dispatch Queue. Настоящая перезагрузка Mac, одновременно работающие несколько VM, live worktree в Paseo и горячее изменение основных папок проектов не проверялись и не заявлены.

Горячие общие папки используют новую guest relay capability; для уже созданной VM нужна отдельная проверенная миграция гостевой службы (рабочая VM не обновлялась). После аварийного завершения Runtime восстановление в той же загрузке ОС требует подтверждения y/n в Terminal и проверки открытых файлов до и после подтверждения. Без подтверждения, при открытых дисках или неопределённом результате проверок защитная отметка сохраняется. При новой загрузке ОС восстановление автоматическое.

Повторить базовый автоматический прогон: `sh regression.sh`. Опционально `LYRA_TEST_TARGET_DIR` может указывать на абсолютный локальный кеш сборки. Запуск тестов не должен использовать состояние рабочей VM.

## relyra: installation and release integration

After the baseline suite above, the combined sealed build passed fresh-root installation and restart, private-envelope selection rejection, real owner HTTP update status/opt-in, owner authorization and crash recovery. The final targeted update suite passed 2/2 (signed apply/rollback, interrupted receipt refusal, replay, traversal and invalid version rejection); the final owner and guest artifact JS tests passed 45/45. The release packaging test passed with a disposable signing key. Guest pack verification and exact local official Ubuntu image import passed. No production key, release publication or live installation was used.

The guest pack passed two isolated offline ARM64 boots. Official pinned Linux ARM64 Paseo 0.22.4 inputs were recovered from the public registry and tested in a separate offline VM with a synthetic agent, never with a production provider account. Local staging is explicit; automatic provisioning of a reusable Paseo template is not yet implemented. Windows/AMD64 runtime and live production migration remain unverified.

The later release build also passed all four launch-entry pending-transaction rejection checks, fresh-install and owner smoke. The staged Linux ARM64 Paseo integration completed restart, owner revoke and disposable cleanup. Public build path remapping removed previous local home aliases from the sealed files; release signing now rejects personal-looking absolute build paths.

## First-create base and reusable package checkpoint

The combined host suite passed 347 Rust tests (21 ignored by design). The
final targeted native Paseo cache tests passed 2/2; the APFS suite passed
12/12 including actual copy-on-write isolation and non-overwrite. The full
owner UI passed 48/48, plus 2/2 guest artifact JS tests. Combined fresh
install, owner authorization/update, exact local-first-create and release
packaging passed. Official remote image download and GitHub mirror were
not exercised. No production state was installed or migrated.

The native standalone guest stage smoke exited 0 on a disposable actual
offline ARM64 VM. Owner-authenticated immutable cache reuse, strict local
SSH, independent guest package version 0.22.4, no synthetic test agent,
wrong-owner/stale-generation/arbitrary-command/replay rejection and complete
stop/remove cleanup were verified. The final combined sealed binary built
with the same stage implementation; combined first-base and owner checks
passed. Automatic first-boot staging and daemon service management remain
separate future work.

## Optional Paseo first boot

The combined sealed build passed 53 targeted owner/guest JS tests, fresh
install, owner authorization/update and signed release package. Actual new
offline ARM64 VM: immutable cache import lock rejection; persisted opt-in
survived a clean Runtime reopen before first start; independent pinned SSH
confirmed official 0.22.4 package without the test client; restart preserved
its staged receipt and did not retry. The native pure recovery test verifies
serialized Arming/Attempting become terminal ambiguous. A real host crash
during package transfer was not induced. The opt-in changes the development
preference schema, so downgrade to a pre-feature build with this preference
entry is not guaranteed. No production guest or public release was used.

Final combined host suite: 349 passed, 21 ignored by design. Final combined
first-boot VM smoke exited cleanly including stop/remove and fixture deletion.

### 2027-01-01: installed host Paseo to fresh VM (isolated acceptance)

`test-rust-paseo-connected-host.mjs` verifies an actual fresh offline ARM64 VM
from the pinned Ubuntu image and verified Linux Paseo 0.22.4 cache. The existing
Mac Paseo 0.22.4 CLI and an isolated Mac daemon profile connected to the guest.
A same-version synthetic agent completed a prompt and returned its exact text
via the CLI timeline; the isolated host daemon registered the guest as connected.
No live provider accounts, credentials, production chats, or old VM were used.

The default guest SSH policy rejects forwarding. Within this **disposable test
VM only**, the owner explicitly changed the guest sshd policy to allow local
forwarding only to `127.0.0.1:6767`, with agent/X11, remote, tunnel, stream-local
and other destination forwarding denied. The other guest port rejection was
verified, the original SSH policy was restored, the guest and temporary host
daemon were stopped, and the fixture was removed. This is proof of the proposed
narrow connection boundary, not an already wired production UI connection.

### Native owner Paseo connection

The owner connection API and VM card now explicitly start the official guest
daemon, create a fixed-service localhost bridge via pinned SSH exec, require
a fresh random daemon password and revoke on disconnect/VM stop. Real Mac
Paseo 0.22.4 CLI authenticated with the correct password; wrong password was
refused. Guest sshd still denied generic forwarding. The native test verified
reconnect/rotation, stop cleanup and deletion of the disposable fixture. The
existing desktop profile is not automatically registered; the owner adds the
provided direct endpoint and password using the normal Desktop connection UI.

### Подстановка данных VM, 02.01.2027

Прошли `cargo check` для Rust host, 20 целевых тестов фильтра, QMP и прокси, 63 теста панели и браузерная проверка в Chrome с локальными ответами API. Для 30 строк проверены высота 33 px на широком экране и закреплённый заголовок. В мобильной раскладке проверены переключатель VM и сообщение об отсутствии замены.

В отдельной сборке `test-rust-vm-filter-preview.mjs` проверяет общий набор правил для двух остановленных VM с разными прокси, смену и удаление адреса, отсутствие записи результатов в общие правила и совпадение таблицы с предпросмотром. В `test-rust-vm-filter-receipt.mjs` одноразовая Ubuntu ARM64 сравнивает MAC из QEMU с адресом интерфейса в госте и получает ответ Host Shell с именем VM, гостевыми путями, MAC и скрытым IP при отсутствии прокси.

В итоговой сборке оба сценария прошли. Дополнительно на временной VM с локальным SOCKS5 проверены адрес активного прокси, сохранение прежнего адреса до перезапуска при отложенной смене и немедленный отзыв при отключении. В первом прогоне выключение во время загрузки превысило таймаут. После ожидания готовности Ubuntu сценарий прошёл со штатной остановкой и удалением VM. Внешний IP выхода и рабочие VM не проверялись.

### MAC выключенной VM и внешний IP компьютера, 02.01.2027

В сборке 0.1.17 прошли `cargo check`, 22 целевых теста Rust, 63 теста панели и браузерный сценарий с локальными ответами API. Проверены отмена и подтверждение для обеих кнопок, отдельные результаты VM, порядок IPv4 перед IPv6, частичный ответ без IPv6 и повторная проверка без дубликатов с сохранением ручной замены.

На отдельном состоянии `test-rust-vm-filter-preview.mjs` проверил отказ без подтверждения, разделение кеша двух VM, состояние Stopped после проверки и повторное чтение MAC после перезапуска Runtime. В `test-rust-vm-filter-receipt.mjs` адрес адаптера из изолированной проверки совпал с адресом в одноразовой Ubuntu ARM64, результатом QMP и сохранённым после остановки значением. Запрос при работающей VM отклонён. Реального обращения к ipify не было. Проверены разбор ответов и отказ при недопустимых запросах. Наличие IPv6 и выход через конкретный VPN не проверялись.

### Автоподстановка и обновление внешнего адреса, 02.01.2027

Для 0.1.18 прошли `cargo check`, 10 тестов модуля lyra_filter и 64 теста панели. Проверены запись IPv4 прокси в формате IPv6 с префиксом `::ffff:`, порт рядом с IPv6 в скобках, сохранение признака внешнего IP, замена адреса по семейству, сохранение действия и отказ от привязки совпавшей строки. Старые правила без признака внешнего IP загружаются без изменений.

В промежуточной сборке проверены выбор ручного и автоматического режима, запрет пустой ручной замены и положение кнопки MAC в изолированном браузере. Финальный сценарий панели и проверка установленной версии вручную оставлены пользователю по его просьбе. Запрос к ipify и запуск VM для этой версии не выполнялись.

### Проверка внешнего IP по направлениям EU и RU, 0.1.19

Прошли `cargo check`, 13 тестов Rust для фильтра и внешнего IP и 66 тестов панели. С локальными ответами проверены четыре направления и формата, раздельные ошибки, преобразование правил из 0.1.18, совпадение, смена местами и разделение адресов, конфликт действий, сохранение локальных правил, уникальность каждой пары и приём 36 строк. Внешние запросы к сервисам определения IP, ручная проверка в браузере и запуск VM не проводились.

### Автоподстановка для локальных IP

В отдельной сборке прошли `cargo check`, 17 тестов `lyra_filter`, 66 тестов панели и сценарий Chrome с локальными ответами API. Проверены выбор автоподстановки в диалоге и строке, повторный поиск с сохранённым правилом, смена VM и метки вне таблицы при выборе пресета.

`test-rust-vm-filter-preview.mjs` на двух временных остановленных VM проверил подстановку IPv4 и IPv6 в таблице и тексте, смену адреса прокси и возврат к метке при удалении маршрута. Гостевую ОС не запускали.

Повторное обновление без новых IP позволяет сменить «Скрыть» на «Автоподстановка» для существующей строки. Прошли 66 тестов панели и Chrome с тестовыми ответами API.

Внешние IP — npm test (66/66) и qa/privacy-presentation.mjs в Chrome на тестовых данных прошли. Новая строка IPv4-EU получила автоподстановку, сохранённая IPv4-RU осталась с меткой.
