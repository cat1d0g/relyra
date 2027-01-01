# V29: проверенный native owner для CLI, toolchain и предпросмотра

## Границы этапа

Сохранены все более свежие исходники V28, подготовленные VM: 534 входных файла (32 различия относительно ранее установленного V27), включая native harness-policy и отдельную гостевую Rust-утилиту. Это не переустановка. Текущий Runtime остаётся на ранее проверенном V27; ни рабочая VM, ни её данные не менялись.

- POSIX harness-policy теперь читается и изменяется через единый Rust worker. Исторические байты и кодировки читаются без переписывания; неподтверждённое SSH-изменение оставляет pending. Явный повтор берёт сохранённый inode/режим, stale ACK отклоняется. Общая raw-write операция запрещена для harnesses.json; fixtures исторических записей используют только собственную временную папку. Windows fallback сохраняется.
- Гостевая утилита lyra-harness заменяет удалённый providers/guest_harness.py. Только закреплённый существующий SSH transport и точный фиксированный owner action. Передача проверенного ELF, SHA-256, приватный временный каталог, pinned inode/uid, проверка работающих процессов, неизменность существующих прав и точное восстановление. Не добавлены провайдеры, новые области доступа или разрешения. Готовые ARM64 и x86_64 Linux ELF из локальной locked/offline сборки входят в штатный snapshot; x86_64 фактический запуск не проверялся.
- Реестр toolchain POSIX теперь принадлежит одному типизированному Rust owner: чтение, active/resolve, save/select/remove, точный pin и CAS; raw read/write больше недоступны. Лимит 16, порядок, no-op bytes, legacy decode и точный выбор сохранены. Метаданные не разрешают запуск команды: существующий broker перепроверяет физический pin и обычное подтверждение.
- Штатный owner preview-share для native project index выполняется через Rust HTTP (X-Lyra-Handler: project-preview), тот же ограниченный scanner и точный индекс/identity до и после. Историческая запись, которую существующий typed codec не представляет, обрабатывается прежним Python путём только при точном private receipt. Ошибка native пути не становится fallback. Owner admission и ограничения размера/дедлайна сохранены.
- ABI core остаётся 27. Протокол state worker один раз повышен до 29: новые обязательные typed операции должны присутствовать до открытия данных. Нельзя смешивать V27/V28 native host с этим Python controller. Пара launcher/controller/host и библиотека проверены как единый stock snapshot.

## Воспроизведённые проверки

macOS ARM64, существующий локальный Rust stable, locked/offline. Strict Clippy обеих host/core целей и обеих Linux архитектур, release build без загрузок. 11 host Rust и 3 core Rust целевых теста; 3 переносимых guest Rust теста и 4 фактических Linux ARM64 Rust теста. 71 целевой Python тест без пропусков, включая реальные supervised Hyper owner/catalog/preview, typed registry и повторные проверки Host Shell, legacy и stale receipt. Вызов старой пары V27/V28 реальных native executable отказан на hello до open; ABI27+protocol29 принят. Реальный fresh review истёк за 75.15 с, stale allow отказан.

Отдельная ARM64 Linux VM, только cached image с прежним SHA и временный sparse overlay, строго без NIC/SSH/общих папок: пройдены pinned file/symlink/hardlink unit-тесты и фактический временный sudo wrapper на синтетических файлах. Inspect, pause с mode 000 и immutable, verify, повтор pause, resume с сохранением inode/исходного режима/байтов, повтор resume, отказ работающего синтетического процесса, stale inode, неверный digest до выполнения и уборка временных каталогов. Тестовая VM завершилась через 169.8 с и удалена; рабочие QEMU/Runtime process identities и исходный cache image неизменны. Реальные CLI, аккаунты, provider calls, сеть и действительные credentials не использовались.

Source-only snapshot содержит harness_policy.rs, toolchain_registry.rs, native preview и остальные требуемые исходники. Проверен stock prebuilt snapshot из 1542 файлов, 1428 точных SDK файлов прежнего reviewed пакета; exact wrapper inspect. Гостевой Dispatch/mount relay, shell broker и Mac preview plugin имеют прежние SHA: для этого этапа не требуется переустановка гостевого Dispatch или обновление UI.

## Что остаётся

Это существенный шаг к одному native runtime, не удаление всего Python. Остаются обычный Python adapter и координация долгих операций VM, транспорт SSH/подготовка поставки, провайдеры и часть Windows совместимости. Paseo TypeScript/JavaScript SDK не переписывается. Рабочая установка и пользовательский checkout на момент проверки ещё не менялись; для установки нужен отдельный согласованный rollout.
