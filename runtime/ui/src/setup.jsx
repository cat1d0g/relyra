import { Preparation } from "./preparation.jsx";
import { useState } from "react";
import { StatusRow, InfoNote } from "../relyra-design-system.jsx";
import { Action, Actions, Card, Field, Fold, number, useRuntime } from "./components.jsx";

function Defaults() {
  const session = useRuntime();
  const { qemu } = session.catalog;
  const [form] = useState(() => {
    const defaults = qemu.vm_defaults || {
      cpus: 2,
      memory: 4096,
      disk_gib: 16,
      environment: { region: "utc", language: "utc", timezone: "utc" },
    };
    const hardware = session.hw({ cpus: defaults.cpus, memory_mib: defaults.memory });
    const size = number(3, 1024, defaults.disk_gib);
    const environment = session.environmentFields(defaults.environment);
    return { hardware, size, environment };
  });
  const { hardware, size, environment } = form;
  if (!environment || qemu.capabilities?.vm_defaults !== true)
    return <p>Параметры можно выбрать в карточке создания VM.</p>;
  async function save(defaults) {
    await session.api("vm-defaults-save", "", { defaults });
    await session.load("setup");
    session.notice(defaults ? "Параметры новых VM сохранены." : "Параметры сброшены.");
  }
  function submit() {
    const d = { ...hardware.get(), disk_gib: size.valueAsNumber, environment: environment.get() };
    if (
      !Number.isInteger(d.cpus) ||
      d.cpus < 1 ||
      d.cpus > 8 ||
      (d.memory < 1024 || d.memory > 8192 || d.memory % 1024 !== 0) ||
      !Number.isInteger(d.disk_gib) ||
      d.disk_gib < 3 ||
      d.disk_gib > 1024
    )
      throw Error("Проверьте параметры ресурсов VM.");
    return save(d);
  }
  return (
    <Fold title="Параметры новых VM">
      <p>Эти значения заполнят форму создания. Существующие машины сохранят свои настройки.</p>
      <div className="default-resources">
        {hardware.view}
        <Field label="Диск, ГБ" model={size} />
      </div>
      {environment.view}
      <Actions>
        <Action run={submit} primary>
          Сохранить параметры новых VM
        </Action>
        <Action run={() => save(null)}>Сбросить параметры</Action>
      </Actions>
    </Fold>
  );
}

export function Setup() {
  const { catalog, setup, load } = useRuntime();

  if (catalog.qemu.capabilities?.onboarding !== true)
    return (
      <Card>
        <p>Пошаговая настройка недоступна для этой версии Runtime.</p>
        <Action run={() => load("projects")}>В проекты</Action>
      </Card>
    );
  if (!setup)
    return (
      <Card>
        <p>Не удалось подтвердить состояние подготовки.</p>
        <Actions>
          <Action run={() => load("setup")} primary>
            Проверить ещё раз
          </Action>
          <Action run={() => load("projects")}>Настрою позже</Action>
        </Actions>
      </Card>
    );
  const deps = setup.qemu && setup.image_tool,
    ready = deps && setup.ubuntu === "ready";
  return (
    <>
      <p>
        Проверьте инструменты и подготовьте базовый образ. Загрузка и создание VM начинаются только по вашей
        команде.
      </p>
      <div className="rows checks">
        {[
          ["cpu", "QEMU", "Запуск виртуальных машин", setup.qemu],
          ["disk", "qemu-img", "Работа с дисками", setup.image_tool],
          ["terminal", "Локальный SSH", "Для Paseo", setup.ssh],
          ["arrow", "curl", "Для скачивания", setup.curl],
        ].map(([icon, title, description, ok]) => (
          <StatusRow key={title} {...{ icon, title, description, ok }} status={ok ? "Найден" : "Не найден"} />
        ))}
      </div>
      {!deps && (
        <InfoNote className="note">
          На macOS с Homebrew выполните в терминале команду <code>brew install qemu</code> и повторите
          проверку.
        </InfoNote>
      )}
      <Action run={() => load("setup")}>Проверить зависимости</Action>
      <Card>
        <h3>Ubuntu Minimal 24.04 LTS</h3>
        <p>Образ проверяется по SHA-256. У каждой VM будет отдельный диск.</p>
        <Preparation ubuntu />
      </Card>
      <Defaults />
      <div className="setup-end">
        <p>
          {ready
            ? "Необходимые компоненты проверены. Можно переходить к созданию VM."
            : "Для создания VM необходимы QEMU, qemu-img и проверенный образ Ubuntu."}
        </p>
        <Actions>
          <Action run={() => load("paseo")} disabled={!ready} primary>
            Продолжить к настройкам Paseo
          </Action>
          <Action run={() => load("vms")} disabled={!ready}>
            Продолжить без Paseo
          </Action>
          <Action variant="textbtn" run={() => load("projects")}>
            Настрою позже
          </Action>
        </Actions>
      </div>
    </>
  );
}
