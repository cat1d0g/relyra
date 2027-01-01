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

Горячие общие папки используют новую guest relay capability; для уже созданной VM нужна отдельная проверенная миграция гостевой службы (рабочая VM не обновлялась). Старый пустой recovery fence требует наблюдаемой следующей загрузки ОС, а не ручного удаления.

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
