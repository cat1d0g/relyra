# Отложенная проверка Runtime на Mac

Срез от 26 декабря 2026 года. Исходники требуют core ABI27 и state protocol 20. **Сборка и тесты ABI26 и ABI27 ещё не запускались.** Успешные проверки упаковки и семь тестов на предыдущем этапе относятся к ABI25. Для самого ABI25 полный нативный прогон тоже остался открытым.

## Контрольная копия

В корне общей папки лежит `runtime-before-next-migration-abi25.tar.gz`. В нём дерево `runtime/` **после** переноса регионов, оборудования, имён VM, границ диска и ELF, **до** переноса сети, рецептов, QCOW2 и полей профиля. Архив включает 175 файлов Python. Исключены `target`, `node_modules`, `__pycache__` и `.npm-cache`. Это локальная резервная копия исходников, включая незакоммиченные правки. Не публиковать её с приложением. Не распаковывать поверх рабочего дерева.

SHA-256 архива равен `7cd3aa2b698ea824e7d55bda51e066218bced1843aef66dea9b3a10bb5800703`. Сравнение исполняет четыре доверенных исходных файла из этой копии. При несовпадении суммы остановить сравнение и выяснить причину.

Копия `runtime-before-next-migration-abi26.tar.gz` сохранена перед изменением загрузки аппаратных настроек, порядка подготовки SSH, проверки региона, генерации NoCloud и работы с метаданными SSH. В ней 176 файлов Python. SHA-256 равен `0ce5c1d129895e6b2a73778ba740349b8ee2ab67d3f1cac6b27d99b1013fccc6`. Для сравнения нужны ещё четыре исходника из этой копии. Распаковывать их в отдельную папку, поскольку в обоих архивах есть `qemu/qemu_preview.py`.

## Общий прогон

Запускать в Host Shell через `dispatch.command` на Mac из корня проекта, когда появятся доступ к Rust и локальному кешу зависимостей. Все каталоги данных для проверок должны быть одноразовыми. Не менять файлы установленного Runtime, не использовать состояние рабочей VM, не перезапускать Paseo. Не включать тесты реальных прокси, учётных записей и внешней сети.

### 1. Сборка

Выполнять блоки по отдельности, если запрос Host Shell ограничен по времени. При ошибке записать команду, первый сбой, версию инструмента и платформу. Различать отсутствие доступа к кешу, пропуск теста и регрессию.

```bash
set -e
export CARGO_NET_OFFLINE=true RUSTUP_AUTO_INSTALL=0
rustc --version
cargo --version
python3 --version
cd runtime
for manifest in native/Cargo.toml native/host/Cargo.toml; do
  cargo test --locked --offline --manifest-path "$manifest" -- --test-threads=1
  cargo clippy --locked --offline --manifest-path "$manifest" --all-targets -- -D warnings
  cargo build --release --locked --offline --manifest-path "$manifest"
done
cargo check --locked --offline --manifest-path native/Cargo.toml --no-default-features
```

- [ ] Сверить изменения форматирования с помощью rustfmt на затронутых файлах. Не переписывать посторонние правки.
- [ ] Проверить, что core и worker собраны из одного среза. Вариант без default features нужен для проверки компиляции. Штатный загрузчик использует host-share.
- [ ] Отдельно проверить, что загрузчик отклоняет старую библиотеку, не записывает hardware.json и не повторяет операцию на Python.

### 2. Сравнение с оригиналами и сценариями загрузки

```bash
set -e
export CARGO_NET_OFFLINE=true RUSTUP_AUTO_INSTALL=0
archive=runtime-before-next-migration-abi25.tar.gz
printf '%s  %s\n' 7cd3aa2b698ea824e7d55bda51e066218bced1843aef66dea9b3a10bb5800703 "$archive" | shasum -a 256 -c -
archive26=runtime-before-next-migration-abi26.tar.gz
printf '%s  %s\n' 0ce5c1d129895e6b2a73778ba740349b8ee2ab67d3f1cac6b27d99b1013fccc6 "$archive26" | shasum -a 256 -c -
reference=$(mktemp -d "$PWD/.runtime-reference.XXXXXXXX")
tar -xzf "$archive" -C "$reference" runtime/minimal_guest.py runtime/host/host_text.py runtime/qemu/qemu_preview.py runtime/network/socks_upstream.py
mkdir "$reference/abi26"
tar -xzf "$archive26" -C "$reference/abi26" runtime/qemu/vm_settings.py runtime/qemu/qemu_preview.py runtime/network/local_ssh.py runtime/network/explicit_proxy_lab.py
cd runtime
python3 -B native/core/tools/compare_vm_metadata.py --reference "$reference/runtime" --reference26 "$reference/abi26/runtime"
python3 -B native/host/tools/test_gateway_binding.py --reference "$reference/runtime/network/socks_upstream.py"
python3 -B native/core/tools/test_vm_lifecycle.py
python3 -B native/host/tools/test_owner_vm_pool.py
```

Удалить только созданную временную папку сравнения после проверки. Сохранить оба архива. Для сравнения шлюза важен аргумент `--reference`. Без него контроллер и шлюз уже используют один парсер. Сценарий жизненного цикла отдельно сверяет 5 572 набора данных с зафиксированными до миграции результатами.

### 3. Контроллер и snapshot

```bash
set -e
export CARGO_NET_OFFLINE=true RUSTUP_AUTO_INSTALL=0
cd runtime
export LYRA_RUNTIME_TEST_BIN="$PWD/native/host/target/release/lyra-runtime"
test -x "$LYRA_RUNTIME_TEST_BIN"
python3 -B -m unittest -v test_vm_settings test_vm_hardware_state test_native_lifecycle test_native_ssh_state test_local_ssh test_native_seed test_vm_backend test_vm_registry_native test_cache_status test_native_vm test_native_core test_bounded_preview test_socks_upstream test_catalog_view test_native_transparent_gateway test_guest_relay test_native_guest_dispatch test_filtered_share test_worktree_store test_dispatcher_journal test_mount_transaction_native
python3 -B -m unittest discover
```

- [ ] Сверить реально выполненные тесты, причины пропусков и счётчики ignored. В частности, проверить доступность qemu-img, необходимых целей musl, Git для одноразовых фикстур и возможности локальных сокетов.
- [ ] Проверить обычный launcher и отдельный `launch.snapshot()` из исходников и с готовой парой бинарников. Новые `elf.rs`, `vm_image.rs`, `vm_network.rs`, `vm_seed.rs`, `vm_ssh.rs` должны попасть в исходный snapshot. Удалённый `owner/regions.json`, обе резервные копии и инструменты сравнения не должны попасть в поставку.
- [ ] При наличии изолированного окружения запустить одноразовую offline VM с отдельными каталогами, портами и сокетами. Проверить создание, изменение оборудования, перезапуск, повторную регистрацию, очистку временных ресурсов. Не направлять команды на рабочую VM.
- [ ] На Windows отдельно проверить ctypes, работу путей, ACL, последовательную консоль, обработку ELF и размер дисков. На x86_64 отдельно проверить выбор архитектуры и образа.

## На что обратить внимание

| Участок | Что должно сохраниться |
| --- | --- |
| ABI27 и FFI | Проверить отклонение ABI26 до вызова изменённых configure и region_poll. Проверить пустой список и NULL, повторы и неверное устройство после первых 1024 записей, частичные ошибки callback, возврат исходного исключения и освобождение буферов render, ssh_text и seed_user_data ровно один раз. |
| hardware.json | Пропущенный файл и JSON null различаются. Сравнить байты после загрузки старых ключей и повторного сохранения. У контроллера последнее значение повторного ключа побеждает, строгий декодер владельца отклоняет повтор. Приоритет ошибок у контроллера идёт от структуры к профилю, региону, CPU, памяти, флагам и устройствам. |
| Изменение оборудования | При включении SSH без ключей записать маркер до подготовки, затем прочитать фактический маркер. При выключенном SSH маркер не читать. Проверить порядок и повторы pending, отсутствие повторной записи после потери ответа, неизменность region_status и памяти до успеха, конфликт при изменении исходного файла в нативном владельце. |
| Установка региона | Уже известный исход важнее таймера. READY без подтверждения записи даёт error и сохраняет pending. При failed повторной записи нет. У остановленной VM и при неизвестном статусе не читать консоль и дедлайн. |
| OpenSSH | Сверить с ABI26 текст client.conf, Include, known_hosts, guest-host.pub и аргументы клиента. Пробелы, кавычки, обратные слеши, Unicode, запрет % и управляющих символов. Проверить `ssh -G` с временной конфигурацией. Отдельно проверить разделители 0x1c–0x1f в открытом ключе. Для контроллера они разделяют поля, для POSIX-владельца нет. Проверить порты 1024 и 65535 и отказ при переполнении до приведения к u16. |
| NoCloud | Сверить четыре файла с ABI26 в 24 комбинациях архитектуры, сети, SSH и моста. Проверить подлинный ISO отдельно, права 0600, снимок с vm_seed.rs, порядок ключей, кириллицу и emoji. Для некорректного SSH, relay и режима сети ожидается отказ до сборки ISO. Не выводить user-data или закрытые ключи. Проверить автономные lyra-smoke и lyra-netlab с синтетическими данными. |
| Сеть и профиль ABI26 | Сигнатуры, длины буферов и время жизни указателей совпадают. В ProxyFields поля port и auth_len имеют тип u16, host занимает 254 байта, auth занимает 513 байт. Указатель на массив из трёх Span передаётся при проверке профиля. |
| Регион | 26 пресетов в прежнем порядке, точные подписи, зоны и локали. READY экспортирует выбранную локаль, MISSING и INSTALLING используют C, ERROR не экспортирует локаль. Проверить CR в конце команды, дедлайн и сбой записи pending. |
| Оборудование | Приоритет ошибок CPU, память, флаги. bool, float, отрицательные и слишком большие int не преобразуются в допустимые значения. Проверить старые hardware.json, повторы pending, SSH без ключей и отсутствие частичной записи. |
| Имя и размер | Имя зарегистрированной VM и более широкая грамматика отдельного CLI различаются. Границы 3 и 1024 ГиБ включены. Включить SSH, checkout, bridge и диспетчер задач. |
| ELF | Обе архитектуры, усечённый файл, переполнение смещения, PT_INTERP во второй записи. Проверка типа ELF у release строже, чем в исходном пакете. Отсутствие core должно прервать проверку до остановки VM. |
| SOCKS5 | Сохранить регистр хоста, ведущие нули порта, IPv4, UTF-8 по 255 байт на поле, двоеточие и NUL внутри пароля. Отклонить CR/LF, пустые поля, лишний ключ metadata, недопустимые пробелы логина. Проверить точные байты, локализованные ошибки, отсутствие секретов в каталоге, repr и логах. |
| Режим сети | proxy-dev всегда offline, proxy-lab допустим только при явном allow_lab. Ошибка парсера не должна включать сеть. Проверить отзыв уже выданных соединений на локальных синтетических узлах. |
| Образы | Сравнить оба SHA-256, имена кеша, URL и порядок JSON. В публичной записи нет verified_sha256 и disk_gib. Проверить, что patch.dict(image_pins(), …) не оставляет изменённую контрольную сумму после теста. |
| QCOW2 | Формат big-endian, версии 2 и 3, ровно 32 байта заголовка, ненулевая целая ёмкость в ГиБ. Владелец POSIX дополнительно проверяет backing file, флаги, геометрию, права, замену файлов и отказ при устаревшем состоянии. |
| Профиль | Пределы 32 и 63 байта, root, начальный и конечный дефис, пустые метки, NUL, Unicode, /tmp и /var/tmp. Проверить порядок ошибок и сохранность IP/MAC и обратного преобразования HostText. |

До общего прогона и разбора расхождений не удалять оригиналы. В журнале миграции отдельно зафиксировать проверенный срез, результаты и оставшиеся платформенные пробелы.


## Частичная проверка 27 декабря

ABI27: исправлены ошибка компиляции RegionStatus::Other в native catalog и отсутствие vm_pool_tests.rs в manifest. Проверены release и strict Clippy core/host, 25 Rust и 30 Python тестов, 2 704 сравнения аппаратных настроек и опроса региона, штатный HTTP-запуск с проверкой 200/403/200 и чистой остановкой. Снимок 56 core / 138 host файлов. Это не полный общий прогон; запуск гостевой VM, Windows и x86_64 пока не подтверждены. Production не изменён.

Живая проверка ABI27 пройдена: штатный HTTP-лаунчер, 141,9 с, отдельная offline ARM64 Ubuntu, три загрузки до serial login и ready, перезапуск, 409 старого терминала, остановка, 1→2 CPU, повторный запуск с тем же диском, удаление. Посторонний QEMU сохранился. Windows/x86 и общий регрессионный прогон пока отдельно не подтверждены.


## State protocol 21

Следующий срез остаётся на ABI27, но handshake state worker теперь 21. Удаление остановленной VM и откат неудачного создания используют Rust worker, проверяющий действующий supervisor lock, отсутствие незакрытого QMP и идентичность каталога. Изолированная ARM64 Ubuntu через штатный HTTP прошла проверки за 51,8 с: неудачное создание, восстановление, загрузка, отказ удаления запущенной/подменённой VM, удаление остановленной. Release, Clippy, 2 Rust и 13 Python целевых тестов прошли. Проверено 14 изменённых файлов; deployment не выполнялся. Полная регрессия, Windows/x86 пока не подтверждены.


## State protocol 22

ABI27 без изменения, handshake 22. Rust worker владеет созданием и расширением диска с отдельной фоновой операцией и публикацией метаданных владельцем. 10 Rust, 18 Python, strict Clippy и offline release прошли. Реальная изолированная ARM64 Ubuntu через штатный HTTP: откат ошибки, точный манифест, увеличение 6→8 GiB без смены inode/потери неизвестных полей, загрузка, остановка, удаление за 51,7 с. Рабочая VM/установка не менялись. Полная регрессия Windows/x86 и остальных маршрутов ещё не подтверждена.


## Native Local, отдельный запуск без Python

ABI27/V22, формат пакета v2: локальный нативный владелец, только offline VM и каталог проектов. Строгий Clippy/offline release, 2 Rust и 16 Python тестов; 96,5 с реальный ARM64 сценарий (три запуска одного отдельного состояния, отсутствие Python, boot/restart/resize/hardware/reopen, отказ устаревших lock/marker, старого режима и неподдерживаемых данных, очистка). Это новый opt-in режим, не замена установленному Runtime. Запрещено открывать текущий полный Runtime root через Local или указывать Local root старым бинарникам. Windows/x86 и полный Paseo пока не проверены.


## State protocol 23

ABI27/V23: импорт выбранной владельцем папки скилла через Rust, сканирование и атомарная публикация отключённого навыка; существующий ZIP и Windows codec остаются в Python. 3 Rust, 46 Python, release и Clippy прошли; реальный авторизованный HTTP-импорт папки+ZIP с отказом неверного ключа, ссылок и подмены stage. Никаких агентов не запущено, рабочая VM не менялась. Сборка не развёрнута. Полная регрессия и Windows/x86 ещё не подтверждены.


## State protocol 24

ABI27/V24: типизированные операции реестра скиллов выполняет Rust, включая ревизии, включение/отключение, сохранение, удаление и фиксацию ZIP-импорта. Сам ZIP-декодер пока Python. Реальный HTTP и 10 Rust/53 Python тестов прошли; Clippy/release прошли, сохранены предыдущие правила. Windows/x86 и весь полный Runtime не подтверждены. Production не изменён. Следующая зависимость для согласования: проверенная фиксированная Rust ZIP-библиотека.


## State protocol 25

ABI27/V25: POSIX-импорт папок и ZIP полностью нативный, закреплены zip 9.10.1 и flate2 1.1.11 (miniz). Поддержка классических Stored/DEFLATE; редкие методы, ZIP64 и повреждённые/небезопасные архивы отклоняются. 14 Rust, 60 Python тестов, Clippy, release и реальный авторизованный HTTP прошли. Проверена явная граница фактической распаковки даже для пропускаемых файлов. Python-декодер исключён из POSIX-поставки, сохранён для Windows и тестов. Рабочая VM/установка не менялись. Полная регрессия, Linux/x86/Windows ещё не подтверждены.

## Кандидат ABI27/V26

На macOS ARM64 прошли строгий Clippy host/core, locked offline release, 15 целевых Rust-тестов и 44 Python-теста без пропусков за 12,662 с. Проверены 56 файлов core и 149 host по спискам launch.snapshot(), 61 Python-файл в полном снимке POSIX. Исполняемый host собран из этого снимка. Три базовых сценария согласования проектов также проверены на V25. Проверены отказы при смене каталога, подмене папки, неверном формате, старом протоколе и потере связи без повтора.

Штатный launch.py и оба скрипта из build-local-distribution проверены через HTTP на 127.0.0.1 с временным состоянием. Проверены запрет второго владельца, неверные заголовки, подмена пакета и бинарника, отзыв ключа, фильтры, повторное открытие и очистка. Проверки диалога синтетические. Реальные VM, интерактивный выбор папки, полная регрессия, Linux, Windows и x86 не проверялись. Рабочая установка и данные не изменялись.

V26: исходники перенесены после независимой сверки всех 523 исходных/527 итоговых файлов и SHA256 манифеста; ровно 24 пути. Рабочая установка не переключена.

## ABI27 / V27 — штатные HTTP, каталог и supervisor

На 27 декабря 2026 года **нет подтверждённых сборок или пройденных тестов V27**. Для первого фильтра http::admission владелец выбрал Ubuntu, команда завершилась до сборки с cargo: command not found. Для strict Clippy и release выбор среды вернул отказ, истечение срока или недоступность. На Mac команды не выполнялись. Запуск Python, HTTP, тесты VM, аварийное завершение, Windows и x86 не проверены. Изучены вызовы в исходниках и явный список файлов снимка. Реальный launch.snapshot() не выполнялся. Результаты V26 к этим изменениям не относятся.

План следующей проверки на Mac в runtime/ с подготовленным офлайн-кешем. Использовать отдельные временные HOME, состояние и проверенные бинарники кандидата. Не подменять установленную пару core/host. Для Python-интеграции выполнить из отдельной приватной копии исходников с подготовленными native/lyra-runtime и native/liblyra_runtime_core.dylib той же сборки. Не выбирать рабочий LYRA_DATA_DIR.

```sh
cargo build --manifest-path native/Cargo.toml --release --features host-share --locked --offline --target-dir native/target
cargo build --manifest-path native/host/Cargo.toml --release --locked --offline --target-dir native/target
cargo clippy --manifest-path native/host/Cargo.toml --locked --offline --all-targets --target-dir native/target -- -D warnings
cargo test --manifest-path native/host/Cargo.toml --locked --offline --target-dir native/target http::ordinary
cargo test --manifest-path native/host/Cargo.toml --locked --offline --target-dir native/target http::admission
cargo test --manifest-path native/host/Cargo.toml --locked --offline --target-dir native/target management_view
cargo test --manifest-path native/host/Cargo.toml --locked --offline --target-dir native/target launcher_supervisor
```

В подготовленной временной копии без VM и агентов выполнить следующие проверки. Зафиксировать все пропуски отдельно.

```sh
export LYRA_RUNTIME_TEST_BIN="$PWD/native/lyra-runtime"
export LYRA_HOST_SHARE_TEST_LIB="$PWD/native/liblyra_runtime_core.dylib"
export LYRA_TEST_CONTROLLER_EXECUTABLE="$LYRA_RUNTIME_TEST_BIN"
export LYRA_TEST_CONTROLLER_CORE="$LYRA_HOST_SHARE_TEST_LIB"
export LYRA_TEST_CONTROLLER_REAL=1 LYRA_RUNTIME_LAUNCH_TEST=1
python3 -B -m unittest -v test_state_worker test_native_desktop_session test_catalog_view test_launcher_supervisor test_transitional_controller_supervisor
python3 -B -m unittest -v \
  test_owner_state_launcher.OwnerStateLauncherTests.test_rust_http_on_normal_launcher \
  test_owner_state_launcher.OwnerStateLauncherTests.test_native_desktop_authority_on_normal_launcher \
  test_owner_state_launcher.OwnerStateLauncherTests.test_native_worker_catalog_preferences_on_normal_launcher
```

Для допуска нужны также проверка сценария с исходниками без prebuilt, перезапуск с копией старых метаданных, сравнение байтов и идентичностей, потеря supervisor и отдельное подтверждение совместимости монтирования. Рабочая VM и установленный Runtime в эти проверки не входят.


## Итоговая проверка V27 (2026-12-27)

Предыдущий статус «не собран» выше сохранён как исторический checkpoint. Проверенные результаты базового V27 и совмещённого Dispatch описаны в [runtime-v27-integration.md](runtime-v27-integration.md). Рабочая VM, установка и платформенная матрица этим прогоном не подтверждены.

## Повтор V31 и перенос импорта V32, macOS ARM64

- V31, NativeReleaseGuestTests через launch-runtime-release. В журнале первого прогона TimeoutError возник при ожидании HTTP-ответа stop. На штатное выключение предусмотрено 60 с. Для opt-in guest вернули прежние 195 с, прочие тесты сохранили 15 с. Полный повтор прошёл за 101,056 с, из них stop 31,99 с, remove 0,08 с. Проверены обычные start/restart, ready, read-only mount, ввод/вывод, stale 409, отсутствие VM и runtime-копий, cleanup marker и сохранность контрольного файла. Внешняя проверка подтвердила удаление корня и совпадение PID QEMU до и после. Forced bootstrap не засчитан.
- V32, неизменная библиотека ABI28. Host strict Clippy all-targets и release locked offline прошли. Пять выбранных Rust-тестов прошли. Настоящий старый worker V31 отклонён до открытия. До переноса прошли 18 эталонных тестов реестра.
- Основная серия V32 дала 87 успешных проверок из 88, включая настоящий локальный HTTP через launch.py, desktop pairing, отказы доступа, CRUD, каталог и ZIP, штатный prebuilt, защиту от второго владельца и сохранение проектов. В test_pending_copy_busy_stale_ticket_and_concurrent_registry_mutation проверка места до создания файла получила 3 087 499 264 байт при требовании больше 4 563 402 752. Проверка 128 МиБ остаётся открытой. Порог не изменён.
- Отдельная серия прошла 7/7, включая повтор трёх тестов заданий с расширенной проверкой независимой правки реестра между приёмом и публикацией малого пакета, три теста кэша и числовой oracle схемы. Эти серии пересекаются. Windows ACL, Linux и x86 не запускались. Установленный Runtime не обновлялся.
- На итоговом V32 повторён тот же полный offline ARM64 prebuilt-сценарий. Успешно за 102,578 с, stop 32,06 с, remove 0,19 с. Корень удалён, набор PID QEMU совпадает с исходным.


Дополнение V32 после очистки диска: повторён без изменения порогов точный непройденный тест test_native_skill_directory_import.NativeDirectoryImport.test_pending_copy_busy_stale_ticket_and_concurrent_registry_mutation на штатном V32 host-бинарнике (SHA256 050a364ad272457d024ceb45bdf9e181832b098bf643f2a181470943620f9e63) в отдельном временном HOME. Синтетический файл 128 МиБ, чужой ticket, блокировка повторного импорта и параллельная запись реестра проверены; 1/1 OK, 0,219 с. Все 548 входных хешей checkout и проверочной копии совпадали до запуска. Исходная основная серия 87/88 плюс этот отдельный успешный повтор; полный повтор всей серии не выполнялся. Установленный Runtime не обновлялся.

## ABI28/V33, 27 декабря 2026 года, macOS ARM64

После дополнения к отчёту V32 повторно сверены 548 входов, включая новую редакцию этого файла. Проверки выполнены в изолированной копии с прежней библиотекой ABI28. Host SHA-256 2f9fc978f670f8184884fab3b62822cb0cd8eed42fb373e62ba037e4a332ac7b. Один каталог сборки, Cargo locked offline, strict Clippy all-targets и release прошли. Восемь выбранных Rust-тестов прошли, 300 отфильтрованы.

Финальная серия unittest прошла 106/106 за 63,019 с без пропусков. В неё входят test_native_skill_mount, test_skill_share, test_cache_status, числовой oracle NativeMcpSchema, test_native_skill_import_job, test_native_skill_owner, test_native_skill_registry, test_skill_registry, test_native_skill_directory_import, test_native_skill_zip, test_state_worker, test_native_skill_directory_http, NativeReleaseLaunchTests, test_rust_http_on_normal_launcher и test_owner_snapshot_inputs. Повторена проверка 128 МиБ с неизменённым порогом. В промежуточной серии выявлены и исправлены ссылки эталонных тестов и Windows-реализации на вынесенные Python-поля и константы.

Проверены штатный launch.py и prebuilt, авторизация desktop и отказы, защита от второго владельца, отказ старого hello, публикация без статусных запросов, ожидание читателя, неполный входной кадр, замена owner lock, незавершённое закрытие, запрет старого advance, отсутствие публикации через чужой ticket. Проверены сравнение с эталонным чтением, подмена основного файла ссылкой, доступ по провайдеру, отзыв доступа для открытого файлового дескриптора и FUSE на смешанном канале. Тесты Windows-ветки на Mac не подтверждают Windows ACL или запуск на x86.

Отдельный NativeReleaseGuestTests на этом же V33 прошёл за 100,409 с. Проверенный локальный базовый образ ARM64, одноразовая offline VM, обе загрузки, read-only mount, ввод/вывод консоли, отклонение старого поколения, stop 32,07 с и remove 0,07 с. Временный корень удалён, набор PID QEMU совпадает с исходным, контрольный файл сохранён. Принудительный bootstrap не проверялся повторно, прежняя проблема readiness=false при подтверждённом mount остаётся открытой. Рабочая VM и установленный Runtime не изменялись.

## ABI28 / V34. Проверка worktree владельца

До переноса на V33 прошли 13/13 проверок worktree. Для V34 прошли строгий Clippy host по всем целям, обе release-сборки с --locked --offline и 8 выбранных Rust-тестов (301 отфильтрован). Проверены замена каталога, отзыв доступа, смена поколения, повторное и чужое подтверждение, повреждённый реестр и порядок маунтов. Старый исполняемый файл V33 отклонён при handshake.

Серия unittest прошла 128/128 за 72,878 с без пропусков. Включены обычный launch.py, prebuilt, авторизация, блокировка второго владельца, worktree store и native worktrees, проверки снимка, прежние тесты импорта и доступа к скиллам. Действия дочерних агентов имитировались.

Отдельно test_owner_worktree_offline_guest прошёл за 83,142 с на одноразовой ARM64 VM без внешней сети и host bridge. Через /api/paseo-command проверены отказы 403, 400 и 409, отказ проекту read-only без записи реестра, повтор токена и одна запись. Из гостя прочитаны исходный файл с локальной правкой и новый checkout с версией из HEAD. Неотслеживаемый файл остался только в исходном проекте. После остановки VM, полного закрытия тестового Runtime и нового запуска старая сессия и старое задание отклонены. Из гостя до повтора create-worktree прочитана правка в восстановленном checkout. Сохранились ветка и точные байты реестра. Обе остановки завершились (3,25 и 12,49 с), remove занял 0,06 с. Временный корень удалён, набор PID QEMU совпал с исходным.

Проверки выполнены на macOS ARM64. Запуск на Windows, Linux и x86 не проверялся. Прежняя проблема readiness=false при принудительном bootstrap с подтверждённым mount остаётся открытой, этот сценарий не повторялся. Установленный Runtime и рабочая VM не изменялись.

## ABI30/V36 combined staged ordinary stopped VM, bridge transport and compatibility isolation (2026-12-27)

Exact current V35 baseline 551 paths checked unchanged in both published checkout and verified source stage before integration. Host/core strict Clippy all-targets and release --locked --offline passed. Final host SHA256 71c032d0a7e6a73899cf692f91c7cd9161494e87e9703e6b660f0f58669c6aca; core SHA256 05376618611ee17410938e32e6ebd1336edb2eca9e9287e6ffb122cc1822a5c8. Actual previous ABI29 core and V35 worker rejected by combined loader before opening state; current ABI30 accepted. No change to reviewed guest ELF/SDK package lock or host shell binary.

13/13 targeted Rust ownership and bridge tests; 41 distinct Python tests passed: 27 common tests incl actual ordinary native stopped disk create/grow/stale, seven stock prebuilt launch tests, private snapshot, state and bridge, 12 additional real state-worker/mount transaction tests (including the initially opt-in-skipped actual worker), 1 valid historical UTF16 stopped lifecycle, and 1 complete actual offline ARM64 worktree VM. Valid historical UTF16 create/grow/hardware/share reorder/remove 3.354s, same VM inode before removal and exact original project index bytes preserved. Complete real ordinary offline ARM64 lifecycle 89.581s PASS: rejected unauthorized grow, create->grow 6->7 GiB->hardware 2048 MiB/2 CPU->shares with duplicate rejection and exact committed rows->start, worktree mount/confirmed local SSH, restart/restore and stop/remove. Original first test attempt used unsupported 1536 MiB and correctly got 400; it completed remaining original guest/worktree operations and cleaned up (90.051s); corrected test uses existing supported 2048, no weakened validation. No real provider or external network traffic; no user disk, credentials or production VM touched.

One separate stale historical project-index test fails before qemu-create on share-project retry after out-of-band edit: expected 200, actual 503 'Проверьте формат и права файла настроек' at line 511 in prior source. Exact unchanged V35 reproduces (2.388s) and integrated V36 reproduces; deliberately not counted as passed and not changed in this scope. The valid historical codec is separately tested end-to-end. Windows/x86 live execution not attempted. The previous forced-bootstrap readiness limitation remains outside this focused stage. Independent legacy isolation: 65 targeted Python and 1152 oracle rows, bridge: 18 Python and 3 Rust; integrated results above are the combined candidate evidence, not a sum of overlapping independent suites.

Overall 59 stock POSIX Python files, 14056 physical lines versus 14288 V35. Source-only private candidate; no production installation/restart, commit/push, changes to identity projection, network/proxy policy or provider quota behavior. Owner remains the existing authenticated ordinary Runtime, no alternate mode or duplicate writer.

## ABI31/V37 integrated native VM registration, project admission and HostBridge intake (2026-12-27)

Exact current V36 baseline 558 source inputs matched verified V36 stage and untouched checkout before integration. Host/core strict Clippy all-targets and locked offline release passed. Final native host SHA256 b2646dd8aba60b7e14537254c0d5a554bb16681219292efd4b5383fd549ceedc; core SHA256 b99e54e36f7f572733893fd24e1f5e696d3263fb2b01dacecd51b03acb683df4. Actual previous ABI30 library and V36 worker rejected before state open; active ABI31 confirmed. Cached Cargo feature fingerprint collision resolved by refreshing only private source mtime; cargo tree shows one unchanged pinned serde_json 1.0.151 (raw_value feature), no dependency downloads or source-byte changes from that refresh.

Final exact binary 63/63 focused Python tests in 45.619s: actual worker native default receipt without legacy registration/hardware parser, historical duplicate-last explicit compatibility and corrupt metadata error parity, stale token/hardware/pending/disk inode denial, existing synthetic mount/seed/worktree transactions, private worker protocol, HostBridge intake, seven real standard prebuilt launcher cases, typed project overlap checks and actual ordinary stopped valid historical UTF16 create/grow/hardware/shares/remove/re-create/remove with same name and unchanged exact UTF16 bytes. Existing fake-image-pin disk/seed fixtures explicitly invoke their original fixture/legacy registration, never widen the shipped native image pin; independent normal receipt and real verified-image fixtures exercise the native path. Final 16/16 focused native tests (7 QMP incl exact deleted owner+inode receipt removal/stale token, 3 generations, 1 exact project receipt, 3 bridge transport and 2 exact native intake). Earlier registration trial exposed old ordinary 0644 image/bridge compatibility, corrected only by using the existing vm_file read mode, not weakening strict direct store. Initial prebuilt test stage lacked the unchanged required dispatcher-sdk/.gitignore; exact validator refused it, no launch. Restored byte-identical checkout auxiliary SHA256 913a5e80446aad84df3f5d4efba5f43196845a8a0c2611394f0fbfff8d4bac3d, no source change, all seven and full 63 rerun passed.

One actual isolated offline ARM64 ordinary fixture passed 91.846s with all three combined changes: native default registration, boot seal, create/resize/hardware/shares, start, actual worktree and local SSH, restart/restore, stop/remove. Actual guest host SHA256 e7d4f17249d818360ab4482a2c67d982e4494baa21047895cc54c08a30a14334; identical ABI31 core/guest/SDK. Final host differs only narrow reviewed hygiene after this run: hash rather than retain private raw network bytes and forget exact deleted registration on successful remove. Verified final exact binary by dedicated native exact owner/inode test and actual stopped same-name remove/recreate; no additional expensive guest boot. Real VM fixture fully removed, no production VM or user state changed. No external traffic/provider/model calls; Windows/x86 actual execution untested. Known out-of-band stale historical UTF16 share retry failure from exact V35/V36 remains outside this scope; valid UTF16 stopped lifecycle explicitly passed final.

Independent project admission 11 Rust/80 Python, bridge intake 117 Rust/25 distinct Python; final integrated counts above are actual targeted tests, not sum of overlapping component suites. Stock POSIX 59 Python files, 14056 -> 14057 physical lines, actual normal registration authority and intake transferred, explicit compatibility and resource callbacks remain. Source-only private candidate; no production install/restart, commit/push, no network/identity/proxy/provider quota changes.

## ABI32/V38 integrated ordinary VM lifecycle, direct owner console and desktop cards (2026-12-27)

Exact 564 published V37 inputs matched the verified V37 source and current checkout before integration. Host/core strict Clippy all-targets and locked offline release passed. Final exact host SHA256 c715bc41016a5f8efb4dc2cfc18c63d44b0cbece01185153f8cd0ca5682fbe0a; core SHA256 105615c03c42c57b28f6c73cdf18eeb35beb4bc1c719098b16d433029bdbcc20. Actual previous ABI31 library and V37 state worker rejected before state open; ABI32 and V38 accepted. Existing guest binaries, shell and SDK lock unchanged.

Final exact 97/97 focused Python tests in 49.225s plus 2/2 stopped/historical and direct owner-console no-child Hyper checks in 5.293s and 1/1 actual normal offline ARM64 worktree VM in 88.600s (100 distinct Python tests; independent overlapping suites not summed). 18/18 focused native tests, including lifecycle ticket/uncertain fence, QMP/generation registry, direct console and desktop card scope/deadline. Final Python synthetic tests exercise exact retirement ACK and no blind retry, native catalog without Python status polling, mount/resource adapters, prior HostBridge RPC, desktop owner/approval scopes and all seven standard native release-launch cases. In actual verified-image no-boot legacy UTF16 fixture, stopped remove/create/resize/hardware/shares and unchanged raw project bytes passed. A newly-added assertion originally expected stopped restart to reach lifecycle before historical admission; exact previous V37 independently confirms stop=409 “VM not running”, restart=409 “Invalid project index”. The corrected test preserves that baseline response; a separate exact typed index stopped restart reaches 409 “VM not running” before actual boot.

Actual combined normal offline ARM64 guest on the final host/core: original authorized create/grow/hardware/shares, two verified base mounts, owner-only worktree admission and local SSH reading committed checkout and unchanged original edits, native graceful stop and full owner close/reopen, second native start generation with saved worktree remount/child edits, final stop/remove and empty private VM/host-runtime directories. Guest ran without external networking or real provider calls. This real fixture exercises two starts across owner reopen; it is not a same-owner restart or an actual console-input witness. Direct console route scope/transport and unavailable-generation were tested separately (Rust and authenticated Hyper); the existing optional real restart/console input fixture is retained for the next combined acceptance, not counted here. The earlier stale out-of-band historical index retry and forced-bootstrap readiness limitation remain outside scope. No Windows/x86 live claim.

Normal POSIX snapshot 60 Python files, 14083 physical lines vs V37 59/14057, a net +26 lines of glue with real native lifecycle ownership. Original standalone and Windows paths remain source-only. No production installation/restart or user VM state changes, no identity/proxy/network/approval/quota policy changes, no commit/push.

## ABI33/V39 integrated Git reviews, typed project CRUD and native stock launcher (2026-12-27)

Frozen V38 stage 571 exact input hashes verified before copying. Three reviewed patches independently checked against all their V37 pre/post hashes, merged in private V38 fixture using exact preimages and deterministic three-way merge. The only two explicit conflicts were roster (retained both desktop.rs and worktree_review.rs) and ordinary.rs (retained V38 console branch, V39 typed project add/remove/share routing). No other independently merged policy changes. Strict Clippy all-targets and offline locked release succeeded for native host/core. Final exact host SHA256 8fb0e359dd8a117e243312f6bc0b83cf94da0f369f2ca05011c5d40bef444af9, core SHA256 f76b5b19ec4332f80fe0da8ce733405798d03254d072769eface0feada41717e. Real old ABI32 and V38 worker rejected before state open; exact ABI33/V39 paired artifacts accepted. Guest, shell and SDK inputs unchanged.

91 distinct combined no-boot Python tests: initial suite 62 passed, 29 explicit opt-in skips then enabled using exact private native artifacts and rerun 29/29. Two V38 assertions expected typed add/remove to remain Python, corrected to verify new `project-catalog` handler; historical selected-codec compatibility assertions unchanged. Tests cover binary/Unicode Git patch and exact SHA, stale digest, conflict, readonly/symlink rejection, concurrent native COMMIT lock with FUSE writer, actual typed/legacy owner CRUD and reference gates, actual Hyper bounded-preview races, native state worker scopes, source snapshot/strict stock release roster and old pair refusal. 120/120 core Rust tests (3 ignored historical opt-ins) and 26/26 focused native host project receipt/RPC/release/lifecycle/console tests (1 ignored opt-in) passed; no independent component test counts summed.

One actual final prebuilt native stock owner acceptance PASS 135.260s using existing locally SHA-pinned disposable ARM64 Ubuntu image only: authenticated project catalog add, native VM create/grow/hardware/shares, two verified base mounts, owner-only worktree creation, independent original/checkout reads and child edits, same-owner native restart with retained worktree and replacement terminal, rejection of old-generation read/input and unauthorized input, authorized native console input and verified actual output, stopped owner close/reopen and restored worktree remount, final stop/remove and empty private VM/host-runtime directories. Three actual boots under one isolated fixture, no real provider or external networking. This is native prebuilt release, no copied Python launch.py; editable source launch remains separate. Git apply/check execution exercised in native controlled local/FUSE fixtures rather than real guest mutation. Stock POSIX 59 files 13574 Python physical lines vs V38 60/14083, net -509; primarily removing dead shipped launcher, plus real native Git/project mutation ownership. No live install, real VM restart, commit/push or identity/proxy/network/approval/quota policy changes. Windows/x86 live execution not tested.

## ABI34/V40 integrated MCP stdio and native HTTP skill owner (2026-12-27)

Exact frozen V39 572 inputs verified before copying. Independent MCP stdio 7-path and skill owner 10-path manifests verified against their own old/new hashes; merged only exact source paths. Native roster conflict resolved by retaining all prior worktree/desktop modules and adding mcp_json.rs/mcp_stdio.rs; skill snapshot test clean three-way with ABI assertion. Mandatory ABI34 plus V40 paired owner RPC. Strict Clippy all-targets and locked offline release passed. Final exact host SHA256 818853913e0ac34f6c666feaa5e5721bdde3ea36f61ce8abf4fb8e1959563288; core SHA256 c0fa15b3f07381f4ce7134173c3f1bcc0258628f1282cba373fef12e31cea3ee. Old real ABI33 and V39 worker rejected before state open; exact ABI34/V40 pair accepted. Existing guest, shell and SDK artifacts unchanged.

118/118 distinct no-boot Python tests: 117 in combined affected suite (74.185s), one explicit exact source-only stage roster. Includes actual sandbox-local toy C/Node stdio MCP servers with no external networking or real account, synthetic fragmented UTF8/large integer/ping/unsupported-callback responses, malformed/mismatch/duplicate/size/flood/deadline/close rejection, schema differential, unchanged existing owner MCP authorization/revocation fixtures, actual authenticated skill CRUD and import/status/mixed inventory, ZIP/path validation, skill FUSE packet isolation/revoke, bridge/session, native state worker and prebuilt stock launch. 120 core Rust tests (3 ignored historical opt-ins), 34 distinct focused host skill/MCP schema/RPC/desktop/ordinary HTTP tests; overlapping desktop filter not double-counted. Both independent patch test counts not double-counted.

Actual affected isolated offline ARM64 Ubuntu skill FUSE acceptance PASS 49.898s on exact final host/core. Native owner import and status of inert directory package with binary asset, direct enable, actual independent host/guest skill asset hash and project sentinel, guest readonly denial, held FD and directory access revoked by native authenticated disable, existing project mount remains verified, exact transport inode and QEMU identity retained until graceful stop, package remove preserves original source, VM remove and private owner cleanup, no remaining fixture process. All successful skill operations require `owner-skills` direct handler in the witness. Initial execution reached actual VM start but failed stale V23 test-only assumption that transport directory uses Python TemporaryDirectory eight-character name. Corrected exact assertion to existing native ordinary_generation.rs 12-byte/24-hex nonce, no production changes and no relaxed transport identity/scope checks. Initial fixture cleaned, rerun passed. No external traffic or provider invocation. Stock 59/13453 Python lines vs V39 59/13574 (-121), actual native transport/actions, not full Python elimination. No live install or real VM restart, commit/push; Windows/x86 live execution not tested.

## ABI34/V41 integrated operation busy owner and ordinary offline bootstrap (2026-12-27)

Exact frozen V40 577 source inputs verified before copying. Independent busy 16-path, offline bootstrap 14-path and stale fixtures 4-path manifests verified against their own pre/post source hashes; three-way merge retained all prior V40 behavior. The only explicit conflict was native host source roster, resolved by retaining prior modules plus operation_busy.rs and ordinary_bootstrap.rs; four stale fixture test hunks applied over exact gate edits, not replaced wholesale. Host strict Clippy all-targets and locked offline release passed. Exact host SHA256 363b9fd973f4ba5a7381bd0823a08f105e1dfc88fe396a1a57dc28b9468db0bd; previous unchanged ABI34 core SHA256 c0fa15b3f07381f4ce7134173c3f1bcc0258628f1282cba373fef12e31cea3ee. Actual old V40 state worker rejected before state open; paired V41 and unchanged core accepted. Existing guest, shell, SDK binaries/inputs unchanged. No core source/ABI change, no extra core release build.

168/168 combined no-boot Python tests in 64.124s, two explicit unrelated actual VM opt-ins skipped. All prior stale V39 fixture failures corrected at fixture level (same old authorization/operation expectations, updated approved project/dispatch/skill/VM test adapters), combined new busy gate and all four affected test files passed. Cover same-root cross-handle exact private receipt, independent roots, atomic pair/race, asymmetric host/harness lanes, lifecycle exclusion/release, no replay, actual isolated authenticated Hyper project/console/skill and stopped late SSH metadata, native worker generation/resource adapters, prior MCP and local host shell bound fixtures, worktree registry, prebuilt release. 23/23 distinct focused native host operation-busy/bootstrap/lifecycle/console/owned generation/RPC tests; independent overlapping patch counts not summed. Core unchanged from V40 verification.

One actual final ordinary offline ARM64 pending SSH fixture PASS 93.356s: starts with SSH explicitly disabled at VM creation; while stopped, native hardware update enables SSH, verified exact pending SSH marker and metadata, default neutral UTC unchanged. Real native offline bootstrap applies reviewed mount/forwarding marker, confirms local SSH pin/verification, removes pending marker and clears SSH hardware pending, actual local Linux SSH verified. Two verified base mounts, owner-only worktree admission, independent original/checkout reads and child edits, graceful stop/owner close/reopen, second native start and restored checkout remount, final stop/remove and empty private VM/host-runtime directories. No guest external network/provider, no additional region/identity-related tests or behavior changes. Existing phase coverage of actual direct console and same-owner restart remains V39, not repeated in this focused pending SSH fixture. Stock 59/13567 physical Python lines vs V40 59/13453 (+114 adapter lines), actual gate ownership and ordinary offline bootstrap execution moved. No production install, user's VM changes, commit/push; Windows/x86 live execution not tested.

## ABI34/V42 integrated direct stopped mutations and active lifecycle HTTP (2026-12-27)

Exact frozen V41 580 source inputs verified before copying. Independent stopped 12-path (V40 + gate preimages) and active lifecycle 10-path (exact V41) patch old/new source hashes verified. Integrated shared stopped/disk job registry and V41 native bootstrap mutation guard, single OwnerServices with stopped service plus exact same busy Arc and registry, merged `root_exclusive` and direct action phase fields with native-only RAII release, retained both private receipt flows and strict `Pending` lease. Added cross-group test: one direct active lease blocks stopped root-exclusive metadata operation on another VM and reciprocal exclusion; each original raw release and unrelated host activity tests preserved. Strict host Clippy all-targets and locked offline release passed. Exact host SHA256 615970cd86b248c589f633d53c9ecde49a83235fec0f796697091b482f09e136; unchanged ABI34 core SHA256 c0fa15b3f07381f4ce7134173c3f1bcc0258628f1282cba373fef12e31cea3ee. Old real V41 worker rejected before state open; V42 paired accepted. Native core source/binary, guest, shell and SDK unchanged.

183/183 distinct combined no-boot Python tests in 61.462s, 2 unrelated explicit actual guest opt-ins skipped. Include real authenticated Hyper stopped hardware/share/remove exact rebind and unauthorized denial, direct active start/stop/restart admission without registered child, historical index compatibility, pending SSH metadata, prior project/skill/MCP routes, same-root gate/receipt/atomic pair and generation/retirement, state worker, mount transaction, worktree registry and prebuilt stock launch. 70/70 distinct focused native host tests across operation gate, ordinary HTTP, QMP registry/lifecycle/bootstrap/console, RPC and VM pool, 3 ignored historical opt-ins. Independent stage counts not summed. The direct stopped create/resize no-boot image-copy-only opt-in is covered instead by the single real combined fixture with explicit successful handler assertions for the same operations; no duplicate disk-image copy fixture.

Actual final native prebuilt stock owner offline ARM64 combined acceptance PASS 137.397s: explicit `owner-stopped` handler for create, resize, stopped hardware/configure shares and final remove; explicit `owner-lifecycle` handler for start/stop/restart; initially SSH disabled, stopped enable admitted with pending marker, real offline native bootstrap confirms local SSH/Linux and clears pending, default neutral region unchanged. Two verified base mounts, owner-only worktree admission, independent committed checkout and original edits; same-owner restart retains child edits and creates new terminal generation, rejects stale terminal read/input, authorized direct console input/read actually verified; stopped owner close/reopen and restored registered checkout remount, final graceful stop/remove and empty private VM/host-runtime directories. Three actual boots under one isolated fixture, no real external agents/network; exact host/core pinned in private source, prebuilt native entry no copied Python launch.py. All fixture processes stopped. Stock 59/13669 Python physical lines vs V41 59/13567 (+102 glue), significant actual native control transfer but not full Python elimination. No production installation/restart, user VM changes, commit/push or identity/proxy/account/network/approval changes. Windows/x86 live execution not tested.

## ABI35/V43 integrated typed native catalog and FileServer transport (2026-12-27)

Exact frozen V42 581 input hashes verified before copying. Independent reviewed native catalog (10 paths) and FileServer transport (11 paths) patches checked against every old/new hash; 9 transport files merged exactly, two shared paths merged cleanly preserving both source roster and handler/ABI tests. Mandatory core ABI35 and private owner RPC43. Strict host/core Clippy all-targets and locked offline release passed. Exact host SHA256 b768f177e7bd7e878dfdd47e03d3e50af848eb4960cf8f73447bb0c49d140a82, core SHA256 884d3e846195f0d6fcc8bb6951f5fe43d6ed349cddd87a87e32a5d4d8b3fd6ad. Actual old V42 worker and ABI34 core refused before opening owner (new required core symbol absent), exact paired artifacts accepted. Guest, shell and SDK artifacts unchanged.

181 distinct no-boot Python tests pass (180 on initial combined run plus one corrected stale mock rerun); 1 explicit unrelated guest opt-in skipped. The stale test expected the old omission of the newly explicit `native_catalog=False` private callback argument; no product behavior or admission change to make it pass. 122 core Rust tests (3 ignored historical opt-ins) and 29 focused host Rust tests passed. Covers exact native local catalog and historical VM codec, rejected stale registration, typed project inventory, HTTP owner lifecycle, bounded preview, native file transport peer identity and cleanup, mount/handle/skill/worktree authority, source snapshot and prebuilt stock release.

One final actual offline ARM64 prebuilt normal owner fixture PASS in 90.023s: direct typed native catalog and stopped/active handler assertions, two native FileServer FUSE verified base mounts, owner-only worktree admission, independent checkout/original reads; inert local skill import/enable, exact binary SHA and read-only deny, held FD, owner disable and subsequent guest directory/FD revocation, package removal preserving original source and existing base read; native stop, owner close/reopen, second start retaining checkout/child edits, final stop/remove and cleanup. First attempt encountered 409 on skill disable while newly added guest script immediately polled the shared registry. The original implementation uses nonblocking shared/exclusive flock; revised test explicitly synchronizes idle held FD, owner disable, then guest reads, with no automatic retry or product change. Since the initial assertion omitted response body, the exact original rejection cause was not established; final successful deterministic witness and initial failure retained separately. No real external traffic, providers, account or identity/network/approval changes. Stock POSIX 59 Python files/13763 physical lines vs V42 59/13669 (+94 glue). This transfers actual catalog and transport ownership, not complete Python elimination. No live install, user VM restart or source publication from this fixture; no Windows/x86 live claim.

## ABI35/V44 final local native boot/mount evidence integration (2026-12-27)

Exact frozen V43 585 verified source inputs copied; nine independently reviewed patch paths match every old/new SHA. Paired private protocol44 required; six precise protocol assertions/handshake updates. Core ABI35 unchanged. Strict host Clippy all-targets and locked offline host release passed; exact host SHA256 5ce357f49fc3ae9df2a6b9f8ff7bfdf8ae72f746e24edb4bd634af06f7afa440 and unchanged core SHA256 884d3e846195f0d6fcc8bb6951f5fe43d6ed349cddd87a87e32a5d4d8b3fd6ad. Actual V43 worker refused before opening owner; exact ABI35/V44 accepted. Guest, shell and SDK existing artifacts unchanged. Native console/mount-plan/registration/QMP/catalog tests cover exact required/optional actual resources, sticky failure on current generation, rejected stale/inconsistent slot/serial receipt and historical path unchanged.

One final real offline ARM64 normal launcher/prebuilt native owner fixture PASS in 123.196s: owner-authenticated typed local catalog and stopped/active handler checks, actual VM created with SSH disabled then stopped enable and native pending bootstrap proof, two verified base mounts, owner-only worktree admission, independent checkout/original reads; inert local skill import/enable and binary SHA/read-only/held-FD tests followed by owner disable and guest directory/FD revocation, source preservation; same-owner restart yields replacement terminal and retained checkout, rejects old terminal read/input, authorized actual console input/output verified; owner stop/close/reopen, third boot restores retained worktree and final cleanup removes disposable VM/host-runtime resources. No real external network/provider calls, production installation or user VM state changes. VM test uses normal source launch entry to construct a private snapshot and hand off to exact prebuilt native supervisor; separate stock release tests verify the manifest-pinned prebuilt entry. No Windows/x86 live claim.

The `STOCK_FIXED` POSIX runtime roster still includes 59 Python files / 13800 physical lines (V43 59/13763, +37). This is shipped source count, not execution share. Native owner now controls boot readiness and acknowledged local file/mount evidence; native stock launcher still requires a manifest-pinned Python interpreter running `server.py::main` and its effect/resource callbacks. Full ordinary Runtime is **not Python-free**. Existing local-native opt-in is a separate scope, not full Paseo replacement. The remaining architectural cutover and exact Python module roster groups are documented in runtime-migration.md; no extra micro-port is implied. No change to content/access or identity/network/provider/approval policies, deployment, commit/push.

105 distinct affected Python tests passed: initial suite 102 passed and three stock release cases failed owing to the newly copied private fixture missing unchanged cached SDK dependency link and two vendor LICENSE files that are not in the source-input manifest. Restoring those exact existing frozen V43 assets (no download and no production/source changes) led to 7/7 full stock release module pass in 31.293s, including all three initially failed cases. Initial and intermediate logs preserved; no weakened tests or native product fix. 34 distinct focused Rust host tests passed (1 historical ignored). Independent component counts not summed. Final actual guest witness above passed on first invocation with the revised, unchanged V43 deterministic held-FD test synchronization.

## ABI36/V45 integrated native ordinary project FileServer effects (2026-12-27)

Exact frozen V44 585 source inputs verified before copy. Independent six-path native core patch verified against every old/new SHA and exact one-file malformed-request/known-handle-type/attribute-version parity follow-up applied against its exact intermediate hash. Opaque existing Python content callbacks retained without policy changes. New FFI requires ABI36; private state protocol44 unchanged. Strict host/core Clippy all-targets and locked offline release passed. Exact host SHA256 24fbf964b27a1b5a500e7233a9ef1cb343a87f4ae861da0c8ad1c0137e10a96a, core SHA256 315f40bceb451bc7dc1fb9f2e3b21d93b047dcea13f5291d101873b08f7abadb. Actual old ABI35 core refused before opening owner (new required symbols absent); exact new core and unchanged protocol44 paired host accepted. Existing guest, shell, vendor licenses and all 1428 cached SDK dependency files unchanged.

125 core Rust tests (3 ignored historical opt-ins) and 27 focused native host tests (1 ignored) pass. Mandatory eight ordinary wire parity cases run against baseline V44 independently and exact candidate V45 with `LYRA_RUNTIME_NATIVE_FILE_ENGINE_TEST=1`, replacing `Filesystem.request` with a throwing guard during live frames. Covers ordinary read/write staged flush, exact errors, readonly, rename/open-handle continuity, stale edit and competing writer, malformed frames, pinned parent/symlink, actual linked checkout mount/skill revocation. Generic live Python request callback now refuses any per-file effect; native dispatch must complete it or fail, not replay. Existing opaque content policy callbacks are intentionally not forbidden, modified, or expanded. One initial existing projected-write test exposed adapter type mismatch: existing opaque restore returns a bytearray, so accept the exact existing bytes-like result before native copy. No transformation change and unchanged regression passed. Synthetic ownership faults confirm rejected activation has no fallback and uncertain live append retains exact native ref through confirmed join.

169 distinct affected Python tests passed (167 on aggregate run, 2 previously passing fixtures that directly accessed a live Python handle were adapted to equivalent real native wire operations; both rerun pass), 1 unrelated actual guest opt-in skipped. The corrected transport disconnect fixture checks staged write remains uncommitted, native opaque tokens released, worker joined; dynamic manifest fixture verifies old live native FH survives new checkout slot and `.git` remains inaccessible. Separate prestart direct parser test retained; active direct legacy access rejected, corresponding live native packet still succeeds. Other tests include prior worktree/skill/handle/authorization and stock release validation. Independent counts not summed; initial error diagnostics retained.

One exact final candidate actual offline ARM64 normal launcher/prebuilt native owner fixture PASS in 124.014s, first invocation: actual ordinary writable project editor-style exclusive temp create, file fsync, atomic rename, fresh read, second append+sync and reopen, matching exact host bytes and same guest bytes after stopped owner reopen; unchanged original vs checkout, read-only and skill binary SHA/held descriptor revoked after owner disable, exact package source preserved; fresh native late SSH, native catalog evidence, same-owner restart/new terminal, stale terminal rejected and authorized actual console input/output, restored checkout remount and final owned process/disk/directory cleanup. Existing V44 baseline wire parity demonstrates exact prior save/rename/flush and held-handle behavior; real V45 fixture exercises production authorized project path, not disposable native raw service. Corrected fixture tests are source-only and no real VM retry. No actual provider/external network or production state changes, installation, push or Windows/x86 live claim.

Stock ordinary POSIX roster 59 Python files / 14006 physical lines (+206 vs V44). Actual native generic file request/namespace/handle/commit execution moved; Python retains existing opaque content callbacks, catalog/lifetime coordination and full ordinary Runtime interpreter/other effects. No claim of Python-free runtime or provider/identity/content policy migration. Previous direct-host reference and Windows compatibility still require source isolation before stock line reductions.

## ABI36/V46 ordinary stock reference-engine isolation (2026-12-27)

Exact frozen V45 587 source inputs and all 1428 cached SDK dependency files verified. No native source, ABI or protocol change: inherited host SHA256 24fbf964b27a1b5a500e7233a9ef1cb343a87f4ae861da0c8ad1c0137e10a96a, core SHA256 315f40bceb451bc7dc1fb9f2e3b21d93b047dcea13f5291d101873b08f7abadb; guest/shell/vendor/SDK unchanged. V45 native/actual ARM64 acceptance remains exact prior witness, not counted as new V46 boot. No duplicate native build or additional guest needed for this source-only cleanup.

169 distinct affected Python tests passed (168 aggregate pass plus one stale patch-only guard corrected and rerun, 1 unrelated actual guest opt-in skipped). Exact V45 baseline mandatory eight ordinary wire cases pass; final V46 candidate eight cases pass with the source-only legacy request oracle poisoned and production `Filesystem.request` absent. Focused 12 tests after final guard correction include active native namespace operations, explicit source reference parser with POSIX live-start refusal, and actual stock snapshot smoke. Direct reference oracle still tests legacy exact content/metadata/handle behavior from explicit module; original native packet semantics remain unchanged. Actual prebuilt stock package tests 7/7 pass, included in aggregate: snapshot physically excludes `filesystem/legacy_live_files.py`, isolated staged Python verifies no production request method or importable reference module, real native wire operations succeed, normal owner launch and reopen work. No weakened checks or production fallback. No Windows/x86 live test.

Stock ordinary POSIX shipped source 59 files / 13576 Python physical lines (V45 59/14006, −430), `filesystem/live_files.py` 664→234; exact old host/reference engine isolated to 476-line source/Windows-only compatibility module while shared opaque existing content index stays single implementation. This removes obsolete shipped generic Python file-engine code, not the remaining persistent Runtime interpreter or opaque content/resource/Paseo effects. Native file operations retain exact V45 behavior; no new native mode, change to content/access or identity/network/provider/account/approval policies, deployment, live VM changes, or commit/push.

## ABI37/V47 integrated native owning-file-session and approved Host Shell transport (2026-12-27)

Exact frozen V46 588 input hashes verified. Six native session paths verified against independent old/new hashes; exact one-file pin test and one-file state-owner generation/PID evidence follow-ups applied. Independent six-path approved Shell I/O patch verified; shared native core lib.rs clean three-way merge retains both modules and ABI37. Exact source roster/required symbols and paired private protocol45 updated. Strict core/host Clippy all-targets and locked offline release passed. Final exact host SHA256 84f35a085ce52f69d8b075a6a73fec1d9d699d28b47fbfc05781ab44fd7f8bca, core SHA256 f1bbc23d7d3ec464da49f62201a2257b9af8f0d3718262e254ac0204cbeba9a9. Actual ABI36 core and protocol44 worker rejected before state open; exact ABI37/protocol45 pair accepted. Existing guest, shell broker binary, vendor licenses and 1428 cached SDK dependency files unchanged.

130 core Rust tests (3 ignored historical opt-ins), 28 focused native host tests (1 ignored) pass. Final combined no-boot Python suite 203 run: 202 pass, 1 unrelated actual guest opt-in skipped; one additional exact native session generation/peer/private observation/public manifest test passed, 203 distinct Python passes total. Mandatory eight ordinary wire parity cases guard direct legacy Python dispatch; actual session-owned native manifest/catalog/reset/worker-exit/drop, native ordinary write/rename/flush and dynamic worktree/skill, one-shot transfer/rejected activation and uncertain append/close tests passed. Exact native pin test rejects replacement directory before connecting; owner rejects stale generation/PID/invalid absence evidence. New six inert Shell broker tests exercise fragmented bounded framing, exact approved prompt/deny/mismatch/project replacement, output limits, deadline/error/child cleanup; pre-existing actual fixed local sandbox broker output/scope test passes, outside private fixture path denied. No real provider/network/account calls. Actual stock release module passes as part of aggregate; prior POSIX reference package isolation retained. Independent test counts not summed.

One exact final candidate actual offline ARM64 normal launcher/prebuilt native owner fixture PASS in 124.023s, first invocation: actual generation-pinned native owning session connects exact QEMU peer, native private boot/mount evidence accepted by exact current owner, writable project editor-style temp create/fsync/atomic rename/reopen and second sync, same host byte sequence and same guest bytes after stopped owner reopen; linked checkout/original independence, read-only and skill binary SHA/held FD directory revocation after owner disable, original package source preserved; late local SSH, native restart/new terminal, stale terminal rejected and authorized actual console input/output, restored worktree remount, final owned VM/process/directory cleanup. No production installation/restart or user VM state changes, real outside network/provider, Windows/x86 live test, commit or push.

Stock ordinary POSIX shipped source 59 Python files / 13724 physical lines (+148 V46 glue). Native FileSession now owns actual manifest/reset/worker/resource/close lifetime and native Shell core owns opened-FD I/O; Python still retains exact opaque content token callbacks and ordinary approved Shell prompt/revalidation/spawn/reap and other Runtime/Paseo effect interfaces. Persistent ordinary Python interpreter still mandatory. No change or expansion to current authorization, content/identity/provider/account/network/approval policy, no new mode or fixture promotion.

## ABI38/V48 native managed skill-only session and manifest-pinned restricted Shell child (2026-12-27)

Exact frozen V47 591 source inputs and 1428 cached SDK dependency files verified. Independent ten-path Shell Child and eleven-path skill-owner patches merged with disjoint core lib.rs changes, paired ABI38/protocol46 and strict adapter receipt checks. Native strict host/core Clippy all-targets and locked offline release passed. Exact host SHA256 8ebdd16d4912e9d0a2e60936956877fcf1a337f82525ae8a56bb5e005774d02d, core SHA256 8de16a8dd6072b9f1a50e273ed73aa10abbdffeafb38cba20a510530e4212538. Actual prior ABI37 library and protocol45 worker refused before opening owner; exact new pair accepted. No guest/SDK/shell-broker binary/vendor changes.

130 native core Rust tests (3 ignored historical opt-ins), 23 focused native host tests, 88 focused Python tests (90 executed, 2 explicit unrelated actual guest opt-ins skipped); 10 native/inert Shell transport and fixed Child tests plus actual existing fixed restricted local broker output/scope test included. Verified exact pin rejects mismatched bytes, link and arbitrary executable; native retention/early-close cleanup; exact prompt and project checks, malformed framing and bounded I/O; ordinary file wire parity with old generic Python engine absent; native skill-only prepare receipt validation, stale/malformed generation/PID observations, compatibility refusal to create a competing Python FileServer, no close before native receipt. Seven real stock no-boot release tests passed, including altered fixed broker bytes rejected before owner state. No actual provider/external traffic.

One exact final candidate ordinary launcher/prebuilt native owner real disposable ARM64 skill-only offline guest passed first invocation in 48.475s. Actual native owner QEMU worker process held the connected files.sock peer: local macOS lsof kernel socket address matched the native state worker and did not match the Python controller. No approved project mounts; existing skill-only native manifest and actual mount acknowledged, binary SHA/read-only and held descriptor/cache revoke after owner disable, original package source preserved, authorized console input and denied unauthorized request, exact private file/serial socket identities, complete VM/resource/process/directory cleanup. Existing V47 mixed project/worktree acceptance remains separate historic witness; V48 project-bearing ordinary wire regression passed, not a second actual live boot. No production installation/restart, user state changes, Windows/x86 live test, commit or push.

Stock ordinary POSIX shipped source 59 files / 13798 Python physical lines (+74 V47 adapter glue). Native Registry owns actual existing managed skill-only session end-to-end, and native restricted Shell Child owns the broker from inception. Exact existing project-content callback, other approval/effect/Paseo business interfaces and persistent ordinary Python interpreter remain mandatory. No new mode, access grant, raw fallback, generic runner, identity/network/account/provider or content-policy change.

## Новый Runtime на Rust · дистрибутив v3 · macOS ARM64

Проверены cargo check, cargo check --tests и сборка host и Linux ARM64 relay с --locked --offline. Один CARGO_TARGET_DIR вне исходников. Предупреждения остались, преимущественно из-за невостребованных модулей V48. Финальная сборка host выдала 526 предупреждений. Строгий Clippy не заявляется.

- 6/6 выбранных тестов host прошли. Проверены разрешения проектов и фильтры, защита от замены состояния, изменения скиллов, ZIP, удаление, работа Git с изменёнными файлами, идентичность checkout и снятие назначения.
- 9/9 проверок файловой сессии и операций файловой системы прошли на локальных сокетах, включая RO/RW, отказ для приватных файлов, закрытие, подмену каталога, проверку PID и обмен байтами консоли. Первая попытка создания сокета в ограниченной среде получила EPERM. Повтор с доступом к локальным сокетам прошёл.
- 1/1 clean_diskless_qmp прошёл. Реальный процесс QEMU с 128 МиБ памяти, без дисков и сетевых устройств, запущен на паузе. Проверены QMP и завершение.
- node test-rust-owner.mjs через release/Lyra.sh прошёл. Два запуска с одноразовыми HOME и состоянием, отказ для непустого чужого каталога и второго владельца, проверка Origin и токенов, запрет внешнего маршрута, недопустимых настроек VM, путей и фильтров. Сохранение проекта и разрешения, CRUD и импорт каталога скилла, повторное открытие, очистка обоих снимков.

SHA-256 bundle.json — c0b1b7f04c5c7b77a5a550c15e7b258fe478550d8fc84c0c06fc84ec3a64432c. Хост — ecf88096951c36f79f10aba64c6d462c0c5b73b48ebd66589f46a788f7d031b7. Гостевой relay — 52563afd2934190f1101582b6541880c71cc8f5edf4fed507e809b77119b6b7c.

Не проверены успешное создание диска и ISO, загрузка гостевой ОС, restart и stop через HTTP с диском, ответ гостя о реальном FUSE, консоль и worktree внутри гостя, полное покрытие веб-панели, Windows, Linux-хост и x86. Прежняя проблема forced bootstrap в совместимой ветке здесь не воспроизводилась. Не подключены агентские инструменты, внешнее MCP, исполнение на хосте, сетевые режимы, SSH, горячее подключение worktree и сессии Paseo. Дистрибутив не установлен.

## Clean Rust v3: реальная VM и нативная веб-панель (2026-12-27)

В исходном пакете Codex v3 (host ecf88096951c36f79f10aba64c6d462c0c5b73b48ebd66589f46a788f7d031b7) в новой приватной директории с локальным pinned Ubuntu ARM64 выполнены создание диска и два запуска настоящей Ubuntu offline через HTTP. Через авторизованную консоль подтверждены три FUSE-маунта: RO отказал в записи; RW передал файл на Mac; изменения в отдельном worktree не затронули исходный проект. После restart старая консоль вернула 409, три маунта вновь работали. Stop успешен; remove при зарегистрированном worktree вернул 409. После переоткрытия владельца без запуска VM worktree-detach и remove успешны; host-runtime и vms пусты, cleanup-marker отсутствует. Runtime-исходники для этого сценария менять не потребовалось. Сценарий `runtime/test-rust-offline-vm.mjs` сохранён с точной последовательностью пройденных действий; проверен синтаксис финального скрипта, финальный скрипт повторно целиком не запускался. SHA256 второго serial log: 99b5e37e76c15e941ac0e7e52d404e863c7fc8aae7e1694c30856cf1355f5933.

В итоговом пакете v3 объединены новая читаемая веб-панель без npm-зависимостей, снятие неиспользуемой старой сборочной CLI, исключение старого dispatch state machine из production-компиляции и обновление сборочного скрипта. Проверены быстрые целевые тесты: 3/3 JS, all-targets cargo check --locked --offline в отдельном prune-срезе, итоговый offline release, HTTP smoke с новым владельцем и новым UI-клиентом на синтетическом состоянии. Release содержит 478 предупреждений против 526, преимущественно пока не подключённые модули. Host SHA256 c005a1651f8aedd3840f350dc04a07b1fd2773be813b35c1450aed63581136c9, relay 52563afd2934190f1101582b6541880c71cc8f5edf4fed507e809b77119b6b7c, manifest pin 79367910739d3e853902d7e0f70cbe244aee851a0a84cd3ed7534817d7d4b97e. Реальную VM в этом финальном пакете повторно не загружали; изменения в VM-коде отсутствуют. Browser click-through, x86 и Windows не проверены. Установленная версия не менялась. Сессии Paseo, агентские инструменты, host shell, внешнее MCP, горячее подключение worktree и сетевой доступ не включены.

## Clean Rust v3: проверка узкого Skills bridge (2026-12-27)

Отдельный плагин Skills: два Node-теста на синтетическом Unix-сокете, проверка TS/TSX syntax esbuild без установки SDK. Rust bridge: 3/3 целевых теста, включая scope CRUD, отзыв токена и отказ при подмене файла. Итоговый release собран offline с core только rlib. `test-rust-skills-paseo.mjs` прошёл через фактический штатный launcher и фактический TS transport: по умолчанию выключено, явный доступ, save/toggle/catalog/remove, после перезапуска новый токен и сохранённый skill, старый токен отклонён, токен не предоставляет доступ к HTTP владельца, каталог полномочий нельзя добавить в проекты, запрещённые операции не исполняются, socket и capability удалены после shutdown. `test-rust-owner.mjs` также прошёл. В тесте никаких реальных пользовательских данных, agent launch, установленного Paseo, сети вне loopback или VM. Это проверка транспорта, не утверждение об установленной интеграции SDK/Paseo. Полная VM проверка ранее относится к собранному Codex v3, не повторялась. Native host warnings 478. Пакет сохраняет отключённые возможности и не мигрирует старое состояние.

lyra-runtime: SHA256 b426220ffbb5dbc01e498c4cb4f902c2dda19de7475624b054842e34dabc3bac
lyra-mounts: SHA256 52563afd2934190f1101582b6541880c71cc8f5edf4fed507e809b77119b6b7c
bundle.json: SHA256 b34334aacaf3d9cf29ac2bce6b16270062669f2a58395e029fbba181d575518d

## Clean Rust v3: импорт с нативным выбором (2026-12-27)

6/6 точечных Rust-проверок (5 bridge, 1 picker) прошли, включая точную форму pick-import, отдельное полномочие, общий lease диалогов, фиксацию выбранного inode, native scanner на синтетической папке SKILL.md и отказ при подмене inode. 3/3 Node-теста Paseo transport (synthetic Unix socket), сборка TS/TSX syntax. Actual final offline release, `test-rust-skills-paseo.mjs` прошёл, включая отказ при переданном пути и неверном токене до появления диалога. Реальный системный GUI, выбор ZIP из GUI и установленный Paseo не запускались; только macOS имеет fixed dialog support; не подтверждены на Windows/Linux. Новая сборка содержит 479 предупреждений. Полный runtime ещё не заявлен готовым: нет штатной сессии Paseo/dispatch агентских вызовов, внешних MCP, host shell, сетевых режимов и горячих worktrees. Все проверки на одноразовых данных.

lyra-runtime: SHA256 36800bd6db6414364d6bc64775cdece18b02c6836d508f52a4077ab29982341f
lyra-mounts: SHA256 52563afd2934190f1101582b6541880c71cc8f5edf4fed507e809b77119b6b7c
bundle.json: SHA256 8b0576fd269e25c042b5c96f70ae51af512e81d312a379c6b65e50e1a605f8e9

## Clean Rust v3: декларативный MCP-каталог (2026-12-27)

5/5 Rust тестов: 3 bridge/picker (раздельные opt-in полномочия, фиксированный нативный выбор и pin, запрет invocation/путей/положительных grants) и 2 durable owner (строгая схема и конфигурация, подменённое состояние, регистрация, селективный отзыв, устаревшие ревизии и повторное открытие). 2/2 Node-теста синтетического MCP transport и проверка TS/TSX syntax. Итоговый offline release, `test-rust-mcp-catalog.mjs` и `test-rust-skills-paseo.mjs` прошли через штатный launcher: оба интерфейса выключены по умолчанию, явно включаются отдельно, чужой токен/маршрут, произвольный путь, попытки вызова и выдачи прав отклоняются, токены меняются после restart, endpoints удаляются на shutdown. Реальный системный GUI, SDK/Paseo, вызовы MCP и агентские сессии не запускались. Не является полноценным подключением внешних MCP. 479 предупреждений; реальной VM в финальном новом пакете повторно не загружали. Установленная версия не изменена.

lyra-runtime: SHA256 2ca77bd7f16ad67fa1c39253422ab23019ab7cb0932e4dfe0c172750f6f917ad
lyra-mounts: SHA256 52563afd2934190f1101582b6541880c71cc8f5edf4fed507e809b77119b6b7c
bundle.json: SHA256 002edde06614f58b4a2e273378d07e64edf051f99ef2a6f819d9040619b818f1

## Clean Rust v3: реальный локальный SSH (2026-12-28)

Locked offline cargo check и release успешны в интеграционной SSH-копии, 479 предупреждений. Одна одноразовая ARM64 Ubuntu через штатный launcher: create/stopped без endpoint, seed без внешнего маршрута и DNS, фактические QEMU args restrict=on, ipv6=off, ровно один loopback hostfwd без guestfwd; успешный fixed pinned SSH read и fingerprint совпадает с публичным гостевым ключом, stop/remove, пустые vm/host-runtime, clean owner exit 0, отсутствие marker и собственного QEMU. Не было отдельного внешнего сетевого запроса. Воспроизводимый opt-in `test-rust-local-ssh.mjs` проверен синтаксически; тело уже выполнено на точном host бинарнике, повторный boot финального скрипта не запускался. Штатный UI проверен 5/5, финальный пакет переупакован с ТОЧНЫМ проверенным SSH host и relay (не другой компиляцией), но с новой веб-панелью. Три коротких HTTP smoke (owner, Skills, MCP catalog) прошли с финальной упаковкой. Реальный SDK/Paseo, браузерный click-through, внешние MCP, агентские сессии, внешняя сеть, произвольный Host Shell, Linux/x86/Windows не заявляются. Установка и рабочие VM не менялись.

lyra-runtime: SHA256 9a98937a04fc876895bd10c9c20689bf65f5ada873c7daa3838a7dce54f09203
lyra-mounts: SHA256 52563afd2934190f1101582b6541880c71cc8f5edf4fed507e809b77119b6b7c
bundle.json: SHA256 60e82a108a1aeeefee951daaba90eb294a5847bfbf00c0c53258ad9a7096d8bd


## Clean Rust v3: профиль локального SSH (2026-12-28)

Один целевой Rust-тест подтвердил профиль и отказ при подмене файла; 5/5 тестов веб-панели, три HTTP smoke (owner, Skills, MCP catalog) и offline release прошли. В этом пакете SSH-код дополнен только проверенным ответом владельца; повторный реальный boot Ubuntu не выполнялся. Установленный Runtime не изменён.

lyra-runtime: SHA256 a24a363a5bc59c576d37766f46e1db4b65340647b114c4fc6cb77b250a877a86
lyra-mounts: SHA256 52563afd2934190f1101582b6541880c71cc8f5edf4fed507e809b77119b6b7c
bundle.json: SHA256 4839999109aa10e4702d7daff2c571e48cfff91693af9223da90dcc32471609d


## Clean Rust v3: Dispatch и предварительные планы (2026-12-28)

Итоговая сборка locked/offline успешна; 477 предупреждений. 4/4 целевых Rust-теста: 2 Build/Test, 1 MCP, 1 Dispatch; 6/6 Node UI. Четыре HTTP/Unix smoke прошли на итоговом пакете, включая постоянный журнал, одноразовые квитанции, активный лимит, отклонение неверной авторизации, opt-in и forged approvals, очистку scoped endpoints. Настоящие модели, SDK Paseo, VM, диалоги выбора, host build/command и внешние MCP в этой серии не запускались. Не является полной заменой старой установки.

lyra-runtime: SHA256 6fe44254d62e2dc754611f9ac3b1dd8ae7adfe6ced82ff94669429594032c76e
lyra-mounts: SHA256 52563afd2934190f1101582b6541880c71cc8f5edf4fed507e809b77119b6b7c
bundle.json: SHA256 bf5c97c10403e1c440c4612090b7cb6dd0cda0c8cca3f979c6c681f045ebe607


## Clean Rust v3: локальные инструменты (2026-12-28)

Итоговый locked/offline release успешен (477 предупреждений). 3/3 точечных Rust-теста: 1 реальный локальный synthetic MCP transport (успешный ответ; mismatch tools/list, повтор и обрыв), 2 read-only toolchain validation. Отдельный явный тест настоящего установленного Rust toolchain прошёл в подкопии: файлы и хеши, без запуска rustc. 7/7 owner UI + 3/3 mock SDK, четыре локальных HTTP/Unix smoke на итоговом пакете. Не запускались настоящие модели, VM, установленный плагин, сторонний MCP или произвольные команды. Сбой прототипа sandbox подтверждён; небезопасное автоматическое исполнение не включено.

lyra-runtime: SHA256 014618fa25fc2b1c2b9642986d345bf8e8c09cd19cd471e0f016482770d5f5f3
lyra-mounts: SHA256 52563afd2934190f1101582b6541880c71cc8f5edf4fed507e809b77119b6b7c
bundle.json: SHA256 f9bdddbb07cf156a05c0d17d66d318da0bffcb2464a5820c6495fe3e3ccd2881


## Clean Rust v3: запуск Rust toolchain в изоляции (2026-12-28)

Сбой SIGABRT устранён: ошибки запуска dyld (системный кеш macOS 26.2 и доступ к метаданным библиотек snapshot), затем недоступный размер страницы для Rust stack guard. Новая версия через exact owner approval успешно исполнила установленный rustc --version, с pinned snapshot и строго ограниченным выводом. Положительный синтетический тест и девять независимых отрицательных режимов прошли: outside read/write/access/stat, fork, posix_spawn, другой exec, TCP, timeout/reap. Итоговый release locked/offline успешен (477 warnings), 7/7 owner UI и два локальных HTTP smoke (capability и запрет поддельного разрешения, регрессия базового владельца). Реальный GUI, пользовательские build/test, агент, VM или внешние команды не запускались. Не является полноценным Host Shell.

lyra-runtime: SHA256 8b7e91caa30f8e4d804dd5b8816d3ac2d73f94995dd8fe24e4abf9d33d2de9d4
lyra-mounts: SHA256 52563afd2934190f1101582b6541880c71cc8f5edf4fed507e809b77119b6b7c
bundle.json: SHA256 db39952fadad92da2e7bd371112427797e283453099294e94f49d49d81fece33

## Реестр доступа Toolchain · 2026-12-28

Исходный архив отката проверен по SHA-256 11e08c59b92a041afc5b82ac2cf108e7dd524e44b3ab03d4b504810fe2945fd0. Проверены cargo check --release и build-rust.sh --locked --offline (460 предупреждений host). SHA-256 bundle.json cefcaf2f804461949f6fa186c78590b12e328ee2ea00e01cd6d783354e283b97.

Четыре изолированных запуска тестов через штатный Lyra.sh прошли. test-rust-access.mjs проверяет подтверждение, несовпадение проекта, замену файла, запрет ссылок и служебных путей, одноразовое чтение, проверку записи без модификации, реальный отказ ОС на файле с режимом 000, сохранение, отзыв, запрет дополнительного argv и запуск синтетической проверки версии в песочнице после отдельного согласия. Также прошли test-rust-owner, test-rust-owner-plans и test-rust-dispatch-queue. Панель 10/10 через Node, без ручной проверки браузера. Ограничения sandbox-exec на синтетическом бинарнике 1/1. Новый путь проверки типов с реальным toolchain не запускался. См. access.md.

## Одна подтверждённая команда macOS и очередь Dispatch · 2026-12-28

Сверен SHA-256 исходного access 5538b960ee0c70d68882c9336f691e14b9f6452ec6032c3082c0ad98a2fcf91f. Прошли cargo check и сборка release locked offline с 460 предупреждениями host. SHA-256 нового bundle.json b494b3fdfc417bf629bc9d8f2737d4c4adedbdd90441d7fc61c4405c9a98796b. Логи и сравнение исходников находятся в verification/host-shell.

Через Lyra.sh на Mac ARM64 в новых временных каталогах прошли test-rust-host-command, test-rust-dispatch-queue, test-rust-access и test-rust-owner. Проверены отключённая функция, ключ владельца, фильтр .env, отмена, смена входа, отзыв, запрет повтора, /bin/cat, встроенный printf через bash и zsh, синтетическая программа, отказ с карантином, запрет fork и posix_spawn, чтения постороннего файла и прямой записи, отдельный экспорт без замены, лимит вывода и таймаут. Проверка не доказывает изоляцию всех программ. Вывод дочернего процесса не служит доказательством отказа ОС. Предложения доступа строятся по выбранным владельцем полям. Интерфейс не перехватывает syscall и не выполняет автоматических повторов.

Прошли 11 проверок UI в Node и 6 проверок адаптера и протокола Paseo на заменителях SDK. Реальная очередь и одноразовая квитанция проверены локально через Unix-сокет. Реальный браузер, демон Paseo и агенты не запускались. Не подключены PTY, деревья процессов, произвольная запись, полный build/test, маршрутизация VM и Windows. Следующий шаг для многошаговых команд — проверяемый надзор за всеми потомками при таймауте и выходе владельца, включая отрицательный тест отделившегося процесса. До этого сохраняется запрет fork. Сетевой режим проверять отдельно на изолированном локальном шлюзе с отказом при его недоступности.

## Dispatch через штатный RPC плагина

Восстановленный Lyra.sh из архива shell и отдельный демон Paseo 0.22.4 прошли test-live-daemon.sh с локальным синтетическим провайдером. Первому запуску помешал запрет чтения текущего каталога. Тест теперь переходит в свой временный каталог до старта демона. Ограничения не изменены. Проверены привязка родителя, создание через RPC, отказ повторной записи со старой ревизией, отдельное подтверждение и отказ повтора, дочерний чат в том же workspace с Medium, отчёт, связанная следующая задача, её отмена, ноль активных задач у Rust-владельца и чистое завершение. Node 6/6. Отрисовка панели и реальные провайдеры не проверялись. Следующий шаг — проверить экран Dispatch в одноразовом клиенте Paseo с тем же провайдером, включая потерю ответа и обновление списка. Host Shell без изменений, дерево процессов не поддерживается.

## Dispatch, Host Shell и локальная сеть VM · 28 декабря 2026

База сравнения — re-lyra-rust-shell-2026-12-28.tar.gz, SHA-256 7a9a7ebc0af0e7f1946fca1f816a9bf14c16dba5d0ff9c2326617eaf81d8a9f6. Перед изменениями плагина сверена версия queue 5509db9339cfa0732b65113abdce537c0aca6a62137a33e4c5d6826d6839e285. Отдельная проверенная копия плагина re-lyra-rust-dispatch-screen.tar.gz имеет SHA-256 37ff5aa0d52b8454bde9288f658ee5e5b73ccc0c43584cfaf6ac309f2ebc7935.

Итоговая сборка macOS ARM64 прошла cargo check и release locked offline, 460 предупреждений host. SHA-256 bundle.json b0ed7475c4d12ac83e247c952478ae06d06d00e93f610e8701114458c2521706. Бинарник lyra-runtime 79eadfda8c3cc152aa34faabf48eebd06dd6c58d8e2023222719f825ac3dcb59. Логи и сравнение с shell находятся в verification/dispatch-local. Целевые тесты Rust host 7/7, core 13/13, Node UI 11/11 и адаптер 7/7. Для тестов core применялись копия кода ядра, фактическая таблица skill_path_other.tsv и временный Cargo.lock на основе host. В старом тесте каталог отклонял явное ssh=true, хотя штатная реализация давно принимает локальный SSH. Теперь проверены умолчание false, явное true только offline, отказ для строкового флага, произвольного порта и внешнего режима.

На итоговой сборке через Lyra.sh прошли host-command, owner, owner-plans, access, dispatch-queue. Дополнительно пройден изолированный Paseo 0.22.4 с компиляцией клиентского и серверного плагина, настоящими DaemonClient и локальным provider fixture. Обработчики экрана проверены на программных заменителях визуальных элементов и React-хуков. Проверены создание записи, защита от устаревшей ревизии, запрет архива активной записи, точное подтверждение и отказ повтора, дочерний чат, отображение запрошенного и фактического Medium, запись результата, продолжение, отмена и архив без изменения чата. Внешний вид, работа на реальном провайдере и авторизация в рабочих профилях не проверялись.

Host Shell проверен для передачи байтов предыдущего stdout между отдельными действиями владельца. Проверены запрет перехода в другой проект и использования результата как программы, расход квитанции, отказ старой команды после экспорта и очистка перед выдачей результата. Проверка с системным sort получила запрет sysconf pages. Профиль не расширялся. Прошли printf, tail -r и uniq. Нет поддержки произвольного дерева процессов. До включения компиляторов с дочерними программами необходима доказанная граница завершения всех потомков при смене группы, аварии владельца и таймауте. См. mcp-native-containment.md.

На двух отдельных одноразовых VM использован проверенный Ubuntu ARM64 7796da5675bf13d2a9b7308b51b655433c4d405b5740994c75bab60ecb72b200. SSH отключён и повторно включён через отдельный одноразовый запрос владельца при остановленной VM. Старая квитанция и повтор отклонены. Первый ранний запрос powerdown до приглашения гостя завершился 409. Владелец завершился чисто и временные файлы удалены. Повторный сценарий с наблюдением приглашения прошёл при неизменных таймаутах. Первая загрузка без hostfwd и guestfwd, вторая с одним loopback hostfwd и restrict=on, те же ключи, закреплённый SSH, stop/remove и очистка. Отдельный test-rust-offline-vm прошёл две загрузки, RO/RW FUSE, worktree, запрет устаревшей консоли, остановку, повторное открытие, отсоединение и удаление. Рабочие VM не использовались.

Граница сети — только локальный вход. У поставляемого bundle gateway=false. Старый шлюз требует отдельного Go-процесса и не подключён к чистому Rust-владельцу. Следующая проверка — изолированный Rust-транспорт для одного одобренного тестового прокси с привязкой к поколению VM, запретом прямого выхода, остановкой соединений при отзыве и проверкой отсутствия резервного маршрута при недоступности прокси. Реальные внешние адреса не использовать.

## Сеть через согласованный прокси и границы сборок · 28 декабря 2026

Проверен исходный re-lyra-rust-dispatch-local-2026-12-28.tar.gz с SHA-256 a439bb6a58a095a1fe488da1fe6d1668f163ff82e0afe08306b0cfc7cc5b505e. Перед изменениями исходники runtime совпали с распакованным архивом. Пакеты не скачивались. Работа выполнена в re-lyra-rust. Предыдущий архив сохранён.

### Host Shell

На macOS 26.2 проверены доступные механизмы. Установленная документация launchd.plist(5), пункт AbandonProcessGroup, ограничивает уборку процессами с тем же PGID. В прежнем тесте с разрешённым fork [зафиксирован успешный выход из группы](mcp-native-containment.md) через setpgid и [setsid](https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/setsid.2.html). Тот тест относился к отдельному синтетическому процессу. Действующий Host Shell не разрешает fork. Проверка подписи собственного runtime не обнаружила [права Endpoint Security](https://developer.apple.com/documentation/bundleresources/entitlements/com.apple.developer.endpoint-security.client). Само это право не гарантирует завершения всего дерева. Новая сборка сохранила ограничения. Проверен штатный test-rust-host-command с запретом fork, posix_spawn и повторной отправки. Builder VM не требуется. До допуска многошаговых сборок необходима принудительно наследуемая граница завершения, проверенная на отделившемся потомке при таймауте и выходе владельца. Системные параметры и подпись не менялись.

### Согласованный прокси

[Модель доступа и воспроизведение](approved-proxy.md). На Mac ARM64 сборка и cargo check release locked offline прошли. В сборке 459 предупреждений host. SHA-256 bundle.json 8cd65e57dd8aa62ca165151324b83172c1e632c38127f06c6f5b528112dd4d53, lyra-runtime 7e5a90b053828a5be9efa70d80cb04a6d3b511d3249afa57a040c8feaf00e1b3, статический гостевой lyra-mounts 813cfed52e135463e4f82d7b16cf4c6902dfdcdeb15a2be284a9d56ea35d50c0. Rust host 10/10 с отказами для недопустимых маршрутов, кадров и подмены цели, core 13/13 на отдельной копии ядра, Node 19/19, включая 12 тестов панели и 7 тестов адаптера. Визуальный интерфейс браузера вручную не проверялся.

test-rust-proxy.mjs дважды прошёл с отдельными временными Ubuntu ARM64 на базовом образе 7796da5675bf13d2a9b7308b51b655433c4d405b5740994c75bab60ecb72b200. Во второй сборке добавлено закрытие сокетов в ходе согласования и прекращение ожидания клиентов при отзыве. Итоговый прогон проверил запуск из Lyra.sh, авторизацию, устаревшие и повторные квитанции, отсутствие прямого сетевого адаптера, два запуска одной временной VM с HTTP CONNECT и SOCKS5, нулевой трафик до запроса, отказ другому имени до соединения с прокси, отрицательный ответ сервера, передачу PING/PONG, отключение тестового HTTP-прокси, отзыв при активной передаче и незавершённом согласовании SOCKS5. Отзыв другой генерации отклонён. Остановка, удаление и проверка очистки прошли. Успех синтетического теста не доказывает доступность внешнего назначения. Реальные серверы, данные пользователя и модели не использовались.

На итоговой сборке через Lyra.sh прошли host-command, owner, owner-plans, access и dispatch-queue. Проверка с отдельным демоном Paseo 0.22.4 прошла с синтетическим провайдером и чистым завершением Rust-владельца. test-rust-local-ssh проверил две загрузки, отсутствие внешнего маршрута, отказ повторной и устаревшей квитанциям и локальную связь с закреплённым ключом хоста. test-rust-offline-vm прошёл две загрузки, RO/RW FUSE, worktree, отказ старой консоли, остановку, отсоединение и удаление. Повторная сборка после дополнения тестов дала побайтово одинаковые бинарники Runtime и гостевой службы.

Отдельно прошёл test-rust-proxy.mjs --combined. На одноразовой VM с активным HTTP CONNECT одновременно проверены локальный SSH с закреплённым ключом, чтение смонтированного проекта и отказ записи в RO. Обычный перезапуск закрыл активное соединение, удалил оба порта прокси из параметров QEMU и сбросил согласование. До приглашения второй загрузки новых запросов к стенду не поступило. Проверены stop, удаление VM, пустой каталог процессов и выход владельца с кодом 0. Все четыре финальных интеграционных сценария с VM в сумме выполнили восемь загрузок. Логи и SHA-256 изменённых исходников относительно dispatch-local находятся в verification/approved-proxy.

## Host Shell · проверка закрытия обоих потоков · 28 декабря 2026

База approved-proxy 59a2fc77593198fabd22c0add08d39417702b38b59cc4cac726698e882250e73 сохранена отдельно. Изменён путь одной подтверждённой команды в host_command.rs. После reap обе неблокирующие трубы проверяются до EOF с ограниченным чтением. Удерживаемый писатель, ошибка или превышение бюджета чтения блокируют последующие запуски в процессе владельца. EOF не доказывает завершение потомков, закрывших свои дескрипторы.

На Mac ARM64 прошли cargo check и cargo test с --release --locked --offline по native/host. Первый запуск 15/16 из-за запрета UnixListener::bind для синтетического локального сокета. Повтор с доступом к приватному сокету 16/16, 294 теста вне выборки. Два новых теста проверяют удерживаемый писателем дескриптор и закрытие с остатком данных. Упаковка прошла с каноническим путём, 459 предупреждений host. SHA-256 bundle.json baa80aba54a14f1c5cb91566565a276d2ac526d6745dc1a0a1f10b3c6a95e699.

Через Lyra.sh прошли test-rust-owner и test-rust-host-command. Проверены отмена до запуска, отказ повторной отправки, разрешённая прямая программа, отдельный отказ при одном праве чтения, отказ ОС для fork и posix_spawn, таймаут и превышение лимита с проверкой исчезновения PID, отсутствия квитанции и чистой следующей команды. Сохранённое разрешение работало до отзыва. После отзыва отклонены ранее подготовленный запуск и новый запрос, в том числе после повторного открытия владельца. Отдельно одобрен новый запуск.

Текущий профиль sandbox-exec запрещает создание дочерних процессов. [Статическое наследование App Sandbox](https://developer.apple.com/library/archive/documentation/Miscellaneous/Reference/EntitlementKeyReference/Chapters/EnablingAppSandbox.html) не переносит автоматически динамические разрешения выбора файла. Выбор не заменяет проверку права исполнения. Ограничения не менялись. Проверка cargo относится к сборке самого Runtime. Полные Cargo-сборки из Host Shell, положительный тест разрешённого потомка, отмена выполняющегося дерева и его гарантированная уборка не реализованы. До допуска потомков нужна подтверждённая системная граница завершения независимо от смены группы и аварии владельца. См. mcp-native-containment.md. VM не запускались.

## Host Shell · отмена активной одиночной команды · 28 декабря 2026

База shell-eof 3ac964d906062054e2a23b8d1485aab8875792c9a31b2528d8b347c3d0902579. SHA-256 нового bundle.json dda1b9d2f7955ee52f17311c0d0b9903a08a137500fa86f4e5d4ed0c9aec0383. Изменения и логи в verification/shell-cancel.

Штатный POST /api/project принимает host-command-stop с пустым name, точными project и ticket после обычной проверки владельца, Origin, Host и браузера. Адресовать PID нельзя. После spawn и настройки обоих потоков владелец публикует одноразовый канал. Только поток запуска управляет Child. Завершение по сигналу SIGKILL после запроса остановки, reap, проверка обоих EOF и уборка временного каталога предшествуют подтверждению cancelled. Частичный вывод не получает квитанции. Естественное завершение сохраняет результат. При повторном запросе или отсутствии активного запуска остановка не подтверждается. Для обработки запроса во время выполнения периодическое обслуживание ожидает общую блокировку в отдельной задаче, не более одной одновременно. Пока интерфейс занят, только кнопка остановки обращается к этому каналу.

Mac ARM64. Cargo check, целевые cargo test 16/16 и release build locked offline прошли. Вне выборки 294 теста, при сборке host 459 предупреждений. Node 20/20, включая 13 UI и 7 адаптера. Проверка UI использует программный DOM. Ручной визуальной проверки браузера не было.

Через Lyra.sh прошли test-rust-host-command, test-rust-owner и test-rust-access на приватном временном состоянии. Неверные токены, другой проект, дополнительное поле pid, чужая и использованная квитанции отклонены. Из двух одновременных запросов один подтверждён, второй получил 409. У остановленной команды проверены оба потока, отсутствие PID, квитанции вывода и автоматического повтора. Проверены следующий запуск, таймаут, превышение лимита вывода, отказ fork и posix_spawn, отзыв гранта и перезапуск владельца.

В первом тесте гонки ошибочно ожидалось естественное завершение через 500 мс после HTTP-запроса, хотя подготовка процесса занимает часть времени. Исправлен только тест. Повтор сохранил три гонки с проверкой согласованности результата. Наблюдались 409 с complete и два ответа 200 с cancelled. Отдельно после фактического завершения проверены отказ позднему запросу и разовое чтение stdout следующей программой. Таймауты Runtime не менялись. Поддержка дерева процессов и полноценных Cargo-сборок внутри Host Shell не добавлена. VM и рабочая установка не использовались.

## Независимая регрессия Dot, 28 декабря 2026

База: `shell-cancel.tar.gz`, SHA-256 `ebfdd1bbe67acfc47ff4eab181d66dfe7ea84030bcecf594ae3cb4c6490adbbb`. Все указанные хеши контрольной точки совпали. Пять сценариев штатного Lyra.sh (owner, owner plans, MCP catalog, Skills/Paseo transport, Dispatch queue) прошли с отдельным приватным состоянием. Реальные VM и установленная версия не изменялись.

Полный офлайн-прогон исходной базы: host 288 passed, 1 failed, 21 ignored; core 131 passed, 0 failed, 3 ignored. Единственный отказ: тест локального пакета ожидал старую версию 2, хотя сборка и проверка уже используют версию 3. Исправлена проверка ожидаемого формата и добавлен отрицательный тест старого формата 2 с новым корректным хешем, чтобы проверить именно допуск версии. Целевой тест прошёл. Подтверждённая реализация проверки пакета не изменена. README синхронизирован с проверенным состоянием функциональности; неподтверждённая работа с реальным провайдером и полноценным Host Shell не заявлена.

После объединения исправления отмены до старта, теста формата пакета и клиентского интеграционного сценария MCP: host 291 passed / 21 ignored, core 131 passed / 3 ignored (422 успешных, 0 ошибок). Отдельно 20/20 Node UI/Dispatch тестов и восемь сценариев штатного Lyra.sh (owner, owner plans, MCP catalog, Skills/Paseo, Dispatch queue, MCP invoke, Host Shell, Access) прошли на собранном дистрибутиве. Вызов MCP проверен через интерфейс владельца, локальный Unix-сокет синтетического сервера, отзыв, неизвестный результат, отсутствие автоматических повторов и разделение полномочий. Полноценные деревья процессов по-прежнему не поддерживаются; ограничения не ослаблены.

На объединённом дистрибутиве дополнительно прошёл test-rust-proxy.mjs --combined: отдельная ARM64 VM, синтетический HTTP CONNECT, закреплённый локальный SSH, RO FUSE, обычный перезапуск с закрытием активного туннеля и удалением обоих каналов прокси. Проверены удаление тестовой VM и чистый выход владельца. Внешний интернет не использовался.

Повторена браузерная проверка Host Shell: изолированный Chromium отобразил фактически поставляемые HTML/CSS/JS, проверка выполнялась через тестовый CDP API-мост к одноразовому Lyra.sh. Явное разрешение отдельно от запуска, отказ подтверждения, привязанная к этому запуску отмена, завершение единственного процесса, отсутствие квитанции у отменённой команды, успешный следующий запуск, отсутствие JS-ошибок. Прямая навигация Chromium к localhost в этой среде зависала, поэтому нативный HTTP-транспорт браузера и полный UI Paseo не заявлены как проверенные. Тестовый мост не включён в рабочий Runtime.

## Вторая автономная итерация Dot, 28 декабря 2026 20:32

В отдельной копии объединены три независимых изменения: (1) проверка прокси больше не остаётся действительной после редактирования параметров, отказа, подготовки другой VM, обновления либо истечения двух минут; (2) опциональный Host Shell Request плагин Paseo формирует только неисполняемый черновик и позволяет вручную импортировать его в выбранный проект, не выдавая прав; (3) scoped диагностика локального MCP endpoint не открывает соединений и не предоставляет право вызова. В тесте Paseo SDK 0.22.4 используется комплектный компилятор и синтетический агентский контекст, реальный провайдер и рабочая установка не задействованы.

25/25 Node-тестов объединены и прошли. Полный host 291/291 выполненных тестов, 21 ignored. Первый полный core-прогон завершился аварийным выходом при exact_generation_directory_and_peer_no_substitution без отчёта о panic; изолированный повтор прошёл, повтор полного core: 131/131 выполненных, 3 ignored. Причина единичного прерывания ещё исследуется; core этой итерацией не изменялся. Офлайн-сборка release успешна.

Все девять интеграционных сценариев штатного Lyra.sh прошли на собранном дистрибутиве, включая новый `test-rust-host-shell-proposal.mjs` (нет полномочий в черновике, отдельный точный план, отказ изменённых файлов и повторного запуска) и обновлённый MCP invoke (диагностика закрепления без соединения, исчезновение endpoint, отзыв). Комплектный Paseo 0.22.4 успешно собрал серверную и клиентскую части MCP; `host_shell_request` прошёл компиляцию и синтетический native-hook тест. Рабочий daemon, модели, установленный плагин и inline-композер не запускались.

Дополнительное независимое исследование первого обрыва core: точная копия release test binary прошла 100/100 отдельных повторов проблемного теста и 22/22 полных прогона (из них 12 с параллельной нагрузкой, по 131 passed / 3 ignored). В исходниках есть намеренный fail-closed exit(1) при неопределённой очистке OwnerFileSession; это возможное объяснение отсутствия panic в первоначальном захваченном логе, но причина первого сбоя не доказана. Не изменяли механизм остановки или сроки. Сохранены исходный лог сбоя и результаты повторов. При повторении нужна диагностика `--nocapture`, а не ослабление проверки очистки.

На итоговом дистрибутиве повторён test-rust-proxy.mjs --combined: локальный прокси, SSH и RO-маунт одновременно; перезапуск закрыл туннель и удалил каналы, тестовая VM удалена и owner остановлен чисто. Прямая внешняя сеть и реальный провайдер не использовались.

## Третья автономная итерация Dot, 28 декабря 2026 20:41

Добавлен opt-in локальный submit-only inbox Host Shell с отдельным capability и точной владельческой связкой проекта/agent/workspace/cwd. Очередь не предоставляет чтение или выполнение со стороны адаптера. Отдельно уточнён MCP UI: последний ответ со временем, не текущий статус соединения; кэшированные статусы очищаются после ошибки.

Полный офлайн-прогон: 294 host + 131 core прошли, 24 ignored, без ошибок. 26/26 объединённых Node-тестов, сборка release, 10 интеграционных сценариев штатного Lyra.sh прошли. Новый `test-rust-shell-proposal-inbox.mjs` проверяет default-off, отдельный сокет и capability, owner-only binding/list/dismiss/revoke, точные идентификаторы, запрет повторов, ограничение очереди, unshare/restart и отсутствие исполнения. Реальные VM и внешний трафик в этой итерации не запускались; предыдущая проверенная VM-база сохранена. Автоматический локальный адаптер Paseo и owner UI очереди ещё не интегрированы; ручной черновик остаётся доступен.

После подключения owner UI и локального SDK-адаптера: 31/31 объединённых Node-тестов. Повторены реальный локальный inbox, owner и ручной черновик через новую sealed сборку; настоящий packaged Paseo SDK 0.22.4/evaluator и публичный `createPaseoApi` с синтетическим daemon и реальным изолированным Lyra.sh подтвердили точную owner binding, отказ несоответствующего SDK-контекста, единичную запись, дедупликацию, неизвестный результат без повтора, ручной fallback и отсутствие авторизации исполнения. Два запуска реального Chromium с тестовым CDP owner API binding к одноразовому Runtime проверили видимый bind/list, два реальных local UDS submit, выбор только конкретного черновика без запуска, отдельный отказ/согласие нативной команды, dismiss и revoke, отсутствие submit capability в браузере, чистую остановку. Прямой HTTP браузера не подтверждён. Полный произвольный Host Shell с потомками, remote VM транспорт, автоматическая доставка результата, inline-композер и реальные модели остаются за пределами проверки.

## Четвёртая автономная итерация Dot, 28 декабря 2026 20:57

Добавлен штатный declarative `addComposerPillItem` Host Shell для локального контекста Paseo: только историческая отметка факта отправки или неопределённого результата, без pending/approved claims, содержимого/ID/ключей, кнопок и Runtime polling. При недоступной подписке, изменении host/agent/workspace/cwd или несовпадающей связке скрывается. 32/32 объединённых Node-тестов; actual packaged SDK 0.22.4 server/client compile, синтетическая проверка composer mount, настоящий изолированный Lyra.sh inbox и синтетический SDK вызов прошли. Реального визуального отображения в установленном Paseo и live-provider вызова не было.

Согласована модель VM: trust привязан к поколению VM и выбранному mounted shared проекту; не утверждаем идентичность чата. Отдельная доставка черновиков из VM не даёт права запускать Host Shell, только отдельный owner plan/confirm. См. host-shell-vm-proposal-design.md. Вариант транспортной интеграции ещё не подключён, сначала синтетические проверки.

После объединения A1/A2/A3 и чистого гостевого кодека: постоянный socketpair, строго последовательный обмен с одноразовым transport-only sequence nonce, общий лимит, повторная проверка host witness перед постановкой черновика, запрет повтора/потери/смены поколения. Никаких owner credentials и исполнения. 305 host + 131 core + 17 guest тестов прошли, 24 явных ignored; 33/33 Node, offline release и статический ARM64 guest ELF собраны. Четыре сценария штатного Lyra.sh (owner, inbox, manual proposal, MCP invoke) прошли. Протокол пока не подключён к QEMU virtio-порту или действующему owner API; guest helper пока чистый кодек, не открывает устройства. Следующий этап — отдельный fixed channel и точное owner opt-in на текущую VM.

Дополнительно запущена штатная offline ARM64 VM с новой статической сборкой гостевой службы: два успешных запуска, RO/RW FUSE и отдельный worktree, отказ старой консоли при restart, остановка, detach/remove и чистое завершение. Это регрессия основного функционала, не проверка ещё не подключённого отдельного VM proposal port.
