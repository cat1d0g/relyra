import { useState, useRef } from "react";
import { Choice } from "../relyra-design-system.jsx";
import { Action, useRuntime } from "./components.jsx";

export function Preparation({ ubuntu = false }) {
  const { api, setup, load, ask, progress } = useRuntime();
  const state = ubuntu ? setup.ubuntu : setup.paseo;
  const returnTab = ubuntu ? "setup" : "paseo";
  const [selected, select] = useState(setup.curl ? "official" : "local");
  const path = useRef(null);
  const recheck = <Action run={() => load(returnTab)}>Проверить ещё раз</Action>;
  if (state === "ready")
    return (
      <>
        <p className="verified">
          {ubuntu
            ? "Контрольная сумма образа подтверждена."
            : "Оба официальных архива проверены. Можно подготовить их в новой изолированной VM."}
        </p>
        {recheck}
      </>
    );
  if (state === "unsupported")
    return <p>Этот пакет Paseo пока доступен только для ARM64. Шаг можно пропустить.</p>;
  if (state !== "missing")
    return (
      <>
        <p>
          Существующий кеш не прошёл проверку. relyra не перезаписывает такие файлы. Проверьте кеш вручную
          перед повторной подготовкой.
        </p>
        {recheck}
      </>
    );
  async function prepare() {
    const localPath = path.current.value.trim();
    if (selected === "local" && !localPath.startsWith("/")) throw Error("Укажите абсолютный путь.");
    if (selected === "official" && !setup.curl)
      throw Error("Системный curl не найден. Выберите локальный источник.");
    const message = ubuntu
      ? "Скачать неизменённый образ Ubuntu из закреплённого релиза и проверить SHA-256?"
      : "Скачать два официальных архива Paseo 0.22.4 и Node (около 96 МБ) из GHCR и проверить SHA-256?";
    if (selected === "official" && !(await ask(message))) return;
    progress.content = ubuntu
      ? "Подготовка и проверка образа Ubuntu…"
      : "Подготовка и проверка официальных пакетов Paseo…";
    const ready = await api(
      ubuntu ? "qemu-base-prepare" : "paseo-cache-prepare",
      "",
      selected === "local"
        ? {
            source: selected,
            path: localPath,
          }
        : {
            source: selected,
          },
    );
    if (
      ubuntu
        ? ready.image_ready !== true || ready.verified !== true
        : ready.state !== "verified-cache" ||
          ready.component !== "relyra-guest-paseo" ||
          ready.version !== "0.22.4" ||
          ready.arch !== "arm64" ||
          ready.installed !== false
    )
      throw Error("Подготовка не подтверждена.");
    await load(returnTab);
  }
  return (
    <>
      {ubuntu ? (
        <div role="group" aria-label="Источник образа" className="sources">
          <Choice
            value="official"
            title="Оригинальный релиз Ubuntu"
            description="Скачать и проверить"
            selected={selected === "official"}
            disabled={!setup.curl}
            onSelect={() => select("official")}
          />
          <Choice
            value="local"
            title="Локальный образ"
            description="Указать путь к файлу"
            selected={selected === "local"}
            onSelect={() => select("local")}
          />
        </div>
      ) : (
        <label className="field">
          Источник
          <select value={selected} onChange={(event) => select(event.target.value)}>
            <option value="official" disabled={!setup.curl}>
              Официальные пакеты Paseo (GHCR)
            </option>
            <option value="local">Локальная папка с архивами</option>
          </select>
        </label>
      )}
      {!setup.curl && <p>Системный curl не найден. Доступен локальный источник.</p>}
      <label className="field" hidden={selected !== "local"}>
        {ubuntu ? "Файл в приватной папке" : "Приватная папка с двумя архивами"}
        <input
          ref={path}
          autoComplete="off"
          placeholder={ubuntu ? "/абсолютный/путь/к/образу.img" : "/абсолютный/путь/к/архивам"}
        />
      </label>
      <Action run={prepare} primary>
        {ubuntu ? "Подготовить образ Ubuntu" : "Подготовить кеш Paseo"}
      </Action>
    </>
  );
}
