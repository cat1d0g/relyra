import {
  Card,
  Field,
  Actions,
  Action,
  Fold,
  Stack,
  present,
  labelled,
  control,
  feedbackText,
  input,
  options,
  number,
} from "./components.jsx";
export function creationFeatures(session) {
  const { api, apply, load, globalProjects, globalMounts, progress } = session;
  function mounts(existing, onChange = () => {}) {
    const candidates = session.catalog.projects.filter((p) => p.shared),
      read = [];
    const blocks = candidates.map((p) => {
      const saved = existing.find((m) => m.key === p.key);
      const mode = options(
        [
          ["", "Не подключать"],
          ["read-only", "Чтение"],
          ["read-write", "Чтение и запись"],
        ],
        saved?.mode || "",
      );
      mode.on("change", onChange);
      const git = control("input", {
        type: "checkbox",
        checked: saved?.filters?.gitignore ?? true,
      });
      const lyra = control("input", {
        type: "checkbox",
        checked: saved?.filters?.lyraignore ?? true,
      });
      read.push(() =>
        mode.value
          ? {
              key: p.key,
              mode: mode.value,
              filters: {
                private: true,
                gitignore: git.checked,
                lyraignore: lyra.checked,
              },
            }
          : null,
      );
      return (
        <div className="project">
          <Field label={p.root} model={mode} />
          <Actions>
            <label>
              {present(git)}
              {" .gitignore"}
            </label>
            <label>
              {present(lyra)}
              {" .lyraignore"}
            </label>
          </Actions>
        </div>
      );
    });
    return {
      get: () => read.map((f) => f()).filter(Boolean),
      view: (
        <Stack>
          {present(blocks)}
          <p>
            {candidates.length
              ? "Приватные файлы всегда скрыты."
              : "Сначала разрешите проект для VM в разделе «Проекты»."}
          </p>
        </Stack>
      ),
    };
  }
  function hw(vm = {}) {
    const cpu = number(1, 8, vm.cpus ?? 2),
      ram = options(
        [1, 2, 4, 8].map((n) => [n * 1024, n + " ГиБ"]),
        vm.memory_mib ?? 4096,
      );
    return {
      view: (
        <Actions>
          <Field label="Процессоры" model={cpu} />
          <Field label="Оперативная память" model={ram} />
        </Actions>
      ),
      get: () => ({
        cpus: cpu.valueAsNumber,
        memory: Number(ram.value),
      }),
    };
  }
  function creationForm() {
    let updatePaseoOpt = () => {};
    const d = session.catalog.qemu.vm_defaults || {
      cpus: 2,
      memory: 4096,
      disk_gib: 16,
      environment: {
        region: "utc",
        language: "utc",
        timezone: "utc",
      },
    };
    const suffix = input("demo"),
      size = number(3, 1024, d.disk_gib),
      h = hw({
        cpus: d.cpus,
        memory_mib: d.memory,
      }),
      m = globalProjects() ? null : mounts([], () => updatePaseoOpt());
    const supported = session.catalog.qemu.capabilities?.local_ssh === true;
    const initialEnvironment =
      session.catalog.qemu.capabilities?.vm_environment === true
        ? session.environmentFields(d.environment)
        : null;
    const management = control("input", {
      type: "checkbox",
      checked: !!initialEnvironment && supported,
      disabled: !supported,
    });
    const paseoFirstSupported = session.catalog.qemu.capabilities?.paseo_first_boot === true;
    const paseoFirst = control("input", {
      type: "checkbox",
      checked: false,
    });
    const paseoFirstHint = feedbackText("");
    const selectedMounts = () => (m ? m.get() : globalMounts());
    const knownPaseoMissing = session.setup !== null && session.setup.paseo !== "ready";
    const canPaseoFirst = () =>
      paseoFirstSupported &&
      supported &&
      management.checked &&
      selectedMounts().length === 0 &&
      !knownPaseoMissing;
    updatePaseoOpt = () => {
      paseoFirst.disabled = !canPaseoFirst();
      if (paseoFirst.disabled) paseoFirst.checked = false;
      paseoFirstHint.content = knownPaseoMissing
        ? "Сначала подготовьте и проверьте кеш Paseo в разделе «Paseo»."
        : !supported || !management.checked
          ? "Включите локальное SSH-управление."
          : selectedMounts().length
            ? "На первый запуск не должны подключаться проекты и общие папки."
            : "Runtime дополнительно проверит отсутствие подключений Skills и других ресурсов.";
    };
    management.on("change", updatePaseoOpt);
    updatePaseoOpt();
    const needsBase = session.catalog.qemu.image_ready !== true;
    const baseSupported = session.catalog.qemu.capabilities?.image_prepare === true;
    const baseSource = options(
      [
        ["official", "Скачать оригинальный образ Ubuntu"],
        ["local", "Локальный официальный образ"],
        ["mirror", "Скачать оригинальный образ с GitHub"],
      ],
      "official",
    );
    const basePath = input("/абсолютный/путь/к/официальному-образу.img");
    const basePathField = labelled("Файл в приватной папке на компьютере", basePath);
    basePathField.hidden = true;
    baseSource.on("change", () => {
      basePathField.hidden = baseSource.value !== "local";
    });
    const create = (
      <Fold title="Создать VM">
        <Field label="Название VM" model={suffix} />
        <div className="default-resources">
          {h.view}
          <Field label="Диск, ГиБ" model={size} />
        </div>
        {present(
          initialEnvironment
            ? [
                <h3>Регион, язык и время</h3>,
                initialEnvironment.view,
                <p>
                  Окружение будет применено автоматически при первом запуске. Для этого необходим локальный
                  канал SSH.
                </p>,
              ]
            : [],
        )}
        <label className="check-option">
          {present(management)}
          {" Локальное SSH-управление"}
        </label>
        <p>
          {supported
            ? "Только при создании VM. Подключение с компьютера к Ubuntu через loopback; выход VM в интернет не включается."
            : "Локальное SSH-управление пока недоступно в Runtime."}
        </p>
        {present(
          paseoFirstSupported
            ? [
                <label className="check-option">
                  {present(paseoFirst)}
                  {" Подготовить пакеты Paseo при первом запуске"}
                </label>,
                <p>
                  {session.catalog.qemu.capabilities?.onboarding === true
                    ? "Проверенный кеш пакетов можно подготовить в разделе «Paseo». Runtime подготовит пакеты только в новой изолированной VM; демон не запустится, аккаунты и провайдеры не настраиваются."
                    : "Проверенный локальный кэш пакетов должен быть предварительно импортирован офлайн-командой CLI. Runtime подготовит пакеты только в новой изолированной VM; демон не запустится, аккаунты и провайдеры не настраиваются."}
                </p>,
                ...(session.catalog.qemu.capabilities?.onboarding === true
                  ? [<Action run={() => load("paseo")}>Открыть настройки Paseo</Action>]
                  : []),
                paseoFirstHint,
              ]
            : [],
        )}
        {present(m ? [m.view] : [<p>Папки подключаются по общим настройкам в разделе «Проекты».</p>])}
        {present(
          needsBase && baseSupported
            ? [
                <h3>Базовый образ Ubuntu</h3>,
                <p>
                  При первом создании Runtime подготовит закреплённый неизменённый образ Ubuntu. Загрузка
                  выполняется на компьютере из закреплённого релиза Ubuntu. Если он недоступен, выберите тот
                  же образ локально. GitHub-источник доступен только после публикации оригинальных образов.
                </p>,
                <Field label="Источник" model={baseSource} />,
                basePathField,
              ]
            : [
                <p>
                  {needsBase
                    ? "Нужен проверенный базовый образ в локальном кеше Runtime."
                    : "Базовый образ в кеше. Runtime проверит контрольную сумму при создании VM."}
                </p>,
              ],
        )}
        <Action
          run={async () => {
            const environment = initialEnvironment?.get();
            if (environment && !management.checked && Object.values(environment).some((v) => v !== "utc"))
              throw Error("Для применения выбранного окружения включите локальное SSH-управление.");
            const requestedPaseo = paseoFirst.checked;
            if (requestedPaseo && !canPaseoFirst())
              throw Error(
                "Подготовка Paseo при первом запуске требует локального SSH и отсутствия подключённых папок.",
              );
            if (needsBase && baseSupported) {
              const source = baseSource.value,
                path = basePath.value.trim();
              if (source === "local" && !path.startsWith("/"))
                throw Error("Укажите абсолютный путь к оригинальному образу Ubuntu.");
              progress.content = "Подготовка и проверка образа Ubuntu…";
              const ready = await api(
                "qemu-base-prepare",
                "",
                source === "local"
                  ? {
                      source,
                      path,
                    }
                  : {
                      source,
                    },
              );
              if (ready.verified !== true || ready.image_ready !== true)
                throw Error("Не удалось подтвердить подготовку образа.");
              progress.content = "Создание VM…";
            }
            if (globalProjects() && !session.catalog.project_groups_active) {
              await api("project-groups-init");
            }
            const configured = !!environment && management.checked;
            if (requestedPaseo && (!paseoFirst.checked || !canPaseoFirst()))
              throw Error("Параметры подготовки Paseo изменились. Проверьте форму и повторите создание.");
            await apply(configured ? "qemu-create-configured" : "qemu-create", "lyra-qemu-" + suffix.value, {
              ...h.get(),
              disk_gib: size.valueAsNumber,
              network: "offline",
              ...(supported
                ? {
                    ssh: management.checked,
                  }
                : {}),
              projects: selectedMounts(),
              ...(configured
                ? {
                    environment,
                  }
                : {}),
              ...(requestedPaseo
                ? {
                    paseo_first_boot: true,
                  }
                : {}),
            });
          }}
          disabled={session.catalog.qemu.available === false}
          primary={true}
        >
          Создать
        </Action>
      </Fold>
    );
    return (
      <section className="stack">
        <div className="vm-intro">
          <h3>Локальные VM</h3>
          <span>Ubuntu · новые VM создаются без сети</span>
        </div>
        {session.catalog.qemu.available === false && (
          <Card>
            <p>Не найдены зависимости для создания VM.</p>
            <Action run={() => load("setup")} primary>
              Открыть настройку
            </Action>
          </Card>
        )}
        {create}
      </section>
    );
  }
  return { mounts, hw, creationForm };
}
