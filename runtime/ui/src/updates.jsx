import { StatusRow } from "../relyra-design-system.jsx";
import { Action, Card, useRuntime } from "./components.jsx";
export function Updates() {
  const { releaseUpdate: u, apply } = useRuntime();
  if (u?.state === "unenrolled")
    return (
      <Card>
        <h3>Обновления relyra</h3>
        <p>
          Ключ релизов ещё не настроен. Подключение доверенного публичного ключа выполняется один раз
          владельцем в терминале после чистой остановки Runtime.
        </p>
        <p>Автоматические загрузки выключены.</p>
      </Card>
    );
  if (
    u?.state !== "enrolled" ||
    typeof u.automatic !== "boolean" ||
    ![u.current, u.highest].every((v) => typeof v === "string" && /^\d+\.\d+\.\d+$/.test(v))
  )
    return (
      <Card>
        <h3>Обновления relyra</h3>
        <p>Проверенные настройки обновления недоступны для этой установки.</p>
      </Card>
    );
  return (
    <>
      <div className="rows">
        <StatusRow
          icon="disk"
          title="Обновления relyra"
          description={"Установленная версия: " + u.current}
          status={u.automatic ? "Автообновление включено" : "Автообновление выключено"}
          ok={u.automatic}
        />
      </div>
      {u.current !== u.highest && <p>Последняя установленная версия до отката: {u.highest}</p>}
      <p>
        Проверка подписанного релиза GitHub и установка выполняются только перед следующим запуском Runtime,
        когда все VM остановлены. Текущая сессия и данные VM не изменяются.
      </p>
      <Action
        primary={!u.automatic}
        run={() =>
          apply(
            "release-auto-configure",
            "",
            { enabled: !u.automatic },
            u.automatic
              ? null
              : "Разрешить автоматически проверять подписанные релизы GitHub и устанавливать обновления relyra перед запуском Runtime?",
          )
        }
      >
        {u.automatic ? "Выключить автообновление" : "Включить автообновление"}
      </Action>
    </>
  );
}
