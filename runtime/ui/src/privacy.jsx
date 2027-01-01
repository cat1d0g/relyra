import {
  Field,
  Action,
  DataTable,
  present,
  labelled,
  action,
  control,
  feedbackText,
  slot,
  input,
  options,
  area,
  projectIcon,
} from "./components.jsx";
export function privacyFeatures(session) {
  const { api, apply } = session;
  function lyraFilterSettings(vm) {
    if (session.catalog.qemu.capabilities?.lyra_filter !== true) return null;
    const isNew = vm.preferences?.filter_configured === false || !vm.preferences?.filter;
    const saved = isNew
      ? {
          mode: "synthetic",
          scope: "listed",
          ip: true,
          mac: true,
          host: true,
          paths: true,
          literals: [],
          rules: [],
          templates: {},
        }
      : vm.preferences.filter;
    const mode = options(
      [
        ["hide", "Скрывать"],
        ["aliases", "Заменять метками"],
        ["synthetic", "Заменять тестовыми данными"],
      ],
      saved.mode,
    );
    const scope = options(
      [
        ["all", "Все данные выбранных категорий"],
        ["listed", "Только следующие значения"],
      ],
      saved.scope || "all",
    );
    const checks = [
      {
        key: "ip",
        label: "IP-адреса",
        types: [["IP", "IP"]],
      },
      {
        key: "mac",
        label: "MAC-адреса",
        types: [["MAC", "MAC"]],
      },
      {
        key: "host",
        label: "Имя пользователя и компьютера",
        types: [
          ["USER", "Имя пользователя"],
          ["HOST", "Имя компьютера"],
        ],
      },
      {
        key: "paths",
        label: "Домашний каталог",
        types: [["PATH", "Путь"]],
      },
    ].map(({ key, label, types }) => ({
      key,
      label,
      control: control("input", {
        type: "checkbox",
        checked: saved[key] === true,
      }),
      labels: types.map(([kind, title]) => {
        const control = input(kind, saved.templates?.[kind] || "");
        return {
          kind,
          title,
          control,
          field: labelled(title + " · ваша метка", control),
        };
      }),
    }));
    const table = slot("div", {
      className: "vm-filter-rules",
    });
    const rows = [],
      detectedSources = new Set();
    function fillTestExamples() {
      if (mode.value !== "synthetic") return 0;
      const home = [...detectedSources].find((x) => x.startsWith("/"));
      const username = home?.split("/").filter(Boolean).at(-1);
      const oldGeneratedName = /^example-value-\d+$/;
      const oldGeneratedPath = /^\/example\/home\/user-\d+$/;
      const candidates = rows.filter((r) => {
        const source = r.source.value.trim(),
          target = r.synthetic.value.trim();
        return (
          detectedSources.has(source) &&
          (!target ||
            (source.startsWith("/") && oldGeneratedPath.test(target)) ||
            (!source.startsWith("/") && oldGeneratedName.test(target)))
        );
      });
      const used = new Set(
        rows
          .filter((r) => !candidates.includes(r))
          .map((r) => r.synthetic.value.trim())
          .filter(Boolean),
      );
      let filled = 0;
      const counters = {
        mac: 0,
        ip4: 0,
        ip6: 0,
        host: 0,
        other: 0,
      };
      for (const row of candidates) {
        const source = row.source.value.trim();
        let example, kind;
        if (source === home) example = "/example/home/example-user";
        else if (source === username) example = "example-user";
        else if (
          /^(?:[0-9a-f]{2}:){5}[0-9a-f]{2}$/i.test(source) ||
          /^(?:[0-9a-f]{2}-){5}[0-9a-f]{2}$/i.test(source)
        )
          kind = "mac";
        else if (/^\d{1,3}(?:\.\d{1,3}){3}$/.test(source) && source.split(".").every((x) => Number(x) <= 255))
          kind = "ip4";
        else if (source.includes(":") && /^[0-9a-f:.]+(?:%[0-9a-z_.-]+)?$/i.test(source)) kind = "ip6";
        else if (!source.startsWith("/") && !source.includes(":")) kind = "host";
        else kind = "other";
        if (kind) {
          do {
            const n = ++counters[kind];
            if (kind === "mac") example = "02:00:00:00:00:" + n.toString(16).padStart(2, "0");
            else if (kind === "ip4") example = "192.0.2." + n;
            else if (kind === "ip6") example = "2001:db8::" + n.toString(16);
            else if (kind === "host") example = "example-host" + (n === 1 ? "" : "-" + n) + ".invalid";
            else example = "example-value-" + n;
          } while (used.has(example));
        }
        if (row.synthetic.value !== example) {
          row.synthetic.value = example;
          filled++;
        }
        used.add(example);
      }
      return filled;
    }
    const previewInput = area({
      placeholder: "Оставьте пустым для примера с вашими настройками",
      value: "",
      maxLength: 4096,
    });
    const before = slot(
        "pre",
        {
          className: "vm-filter-preview-text",
        },
        "",
      ),
      after = slot(
        "pre",
        {
          className: "vm-filter-preview-text",
        },
        "",
      );
    const previewStatus = feedbackText("Нажмите «Предпросмотр», чтобы увидеть результат.");
    const modeHint = feedbackText(""),
      scopeHint = feedbackText("");
    const discoverStatus = feedbackText("");
    let discovering = false;
    const discoverButton = action("Обнаружить мои данные", async () => {
      if (discovering) return;
      discovering = true;
      discoverButton.disabled = true;
      discoverStatus.set("Собираю локальные значения…");
      try {
        const result = await api("qemu-filter-discover", vm.name);
        if (revision !== session.renderRevision) return;
        if (
          !Array.isArray(result.values) ||
          result.values.length > 32 ||
          result.values.some(
            (v) =>
              typeof v !== "string" ||
              v.length < 3 ||
              v.length > 256 ||
              v.trim() !== v ||
              /[\u0000-\u001f\u007f]/.test(v),
          )
        )
          throw Error("Некорректный ответ.");
        let added = 0,
          skipped = 0;
        for (const value of new Set(result.values)) {
          detectedSources.add(value);
          if (rows.some((r) => r.source.value.trim() === value)) continue;
          const empty = rows.find(
            (r) => !r.source.value.trim() && !r.alias.value.trim() && !r.synthetic.value.trim(),
          );
          if (empty) {
            empty.source.value = value;
            added++;
            continue;
          }
          if (rows.length >= 32) {
            skipped++;
            continue;
          }
          addRow(value);
          added++;
        }
        const examples = fillTestExamples();
        renderRows();
        changed();
        discoverStatus.set(
          "Добавлено: " +
            added +
            (examples ? ". Тестовых замен: " + examples : "") +
            (skipped ? ". Не поместилось: " + skipped : "") +
            ". Проверьте список и сохраните фильтр.",
        );
      } catch (e) {
        if (revision === session.renderRevision) discoverStatus.set(e.message);
      } finally {
        discovering = false;
        discoverButton.disabled = false;
      }
    });
    const discovery = slot(
      "div",
      {
        className: "vm-filter-discovery",
      },
      discoverButton,
      <p>
        Только локальные данные Mac: адреса активных интерфейсов, имя пользователя и компьютера, домашний
        каталог. Внешние сервисы не вызываются.
      </p>,
      discoverStatus,
    );
    let previewActive = false,
      previewSeq = 0,
      timer = 0;
    const revision = session.renderRevision;
    const config = () => ({
      mode: mode.value,
      scope: scope.value,
      ...Object.fromEntries(checks.map(({ key, control }) => [key, control.checked])),
      literals: [],
      templates: Object.fromEntries(
        checks
          .flatMap((c) => c.labels)
          .filter((x) => x.control.value.trim())
          .map((x) => [x.kind, x.control.value.trim()]),
      ),
      rules: rows
        .filter((r) => r.source.value.trim())
        .map((r) => ({
          source: r.source.value.trim(),
          alias: r.alias.value.trim(),
          synthetic: r.synthetic.value.trim(),
        })),
    });
    async function preview() {
      if (revision !== session.renderRevision) return;
      previewActive = true;
      clearTimeout(timer);
      const seq = ++previewSeq;
      previewStatus.set("Обрабатываю…");
      try {
        const r = await api("qemu-filter-preview", vm.name, {
          filter: config(),
          text: previewInput.value,
        });
        if (seq !== previewSeq || revision !== session.renderRevision) return;
        if (typeof r.before !== "string" || typeof r.after !== "string")
          throw Error("Некорректный ответ фильтра.");
        before.set(r.before);
        after.set(r.after);
        previewStatus.set("Такой текст будет доступен агенту.");
      } catch (e) {
        if (seq === previewSeq && revision === session.renderRevision) {
          before.set();
          after.set();
          previewStatus.set(e.message);
        }
      }
    }
    function changed() {
      if (previewActive) {
        previewSeq++;
        clearTimeout(timer);
        timer = setTimeout(preview, 220);
      }
    }
    const renderRows = () => {
      if (!rows.length) {
        table.set(<p className="vm-filter-empty">Правил пока нет.</p>);
        return;
      }
      const targetTitle =
        mode.value === "aliases" ? "Метка" : mode.value === "synthetic" ? "Тестовое значение" : null;
      const header = (
        <thead>
          <tr>
            <th scope="col">Исходное значение</th>
            {targetTitle && <th scope="col">{targetTitle}</th>}
            <th scope="col" className="vm-filter-delete-col">
              <span className="sr">Удаление</span>
            </th>
          </tr>
        </thead>
      );
      const body = (
        <tbody>
          {rows.map((r, i) => {
            const target =
              mode.value === "aliases" ? r.alias : mode.value === "synthetic" ? r.synthetic : null;
            return (
              <tr key={r.source.id}>
                <td>{present(r.source)}</td>
                {target && <td>{present(target)}</td>}
                <td className="vm-filter-delete-col">
                  {projectIcon(
                    "trash",
                    "Удалить правило " + (i + 1),
                    () => {
                      rows.splice(i, 1);
                      renderRows();
                      changed();
                    },
                    false,
                    "danger",
                  )}
                </td>
              </tr>
            );
          })}
        </tbody>
      );
      table.set(
        <DataTable className="vm-filter-table">
          {header}
          {body}
        </DataTable>,
      );
    };
    const categories = slot(
      "div",
      {
        className: "vm-filter-grid",
      },
      ...checks.map(({ label, control, labels }) => (
        <div className="vm-filter-category">
          <label className="vm-filter-option">
            {present(control)}
            {present(label)}
          </label>
          {present(labels.map((x) => x.field))}
        </div>
      )),
    );
    function syncMode() {
      const labels = mode.value === "aliases" && scope.value === "all";
      categories.hidden = scope.value === "listed";
      discovery.hidden = scope.value !== "listed";
      for (const row of checks) {
        for (const x of row.labels) {
          x.field.hidden = !labels;
          x.control.disabled = !labels || !row.control.checked;
        }
      }
      modeHint.set(
        mode.value === "synthetic"
          ? "Используются тестовые данные: IP из документационных диапазонов, примерные имена и пути. Можно задать конкретное тестовое значение для отдельного правила."
          : mode.value === "aliases"
            ? "Метки в квадратных скобках. Для одинакового значения используется одинаковая метка в пределах ответа."
            : "Выбранные данные заменяются на ***.",
      );
      scopeHint.set(
        scope.value === "listed"
          ? "Меняются только точные перечисленные ниже значения. Остальные IP, MAC, имена и пути остаются как есть."
          : "Включённые категории определяются автоматически. Отдельные правила можно добавить ниже.",
      );
      fillTestExamples();
      renderRows();
      changed();
    }
    function addRow(source = "", alias = "", synthetic = "") {
      if (rows.length >= 32) return;
      const r = {
        source: input("Исходное значение", source),
        alias: input("Метка", alias),
        synthetic: input("Тестовое значение (или автоматически)", synthetic),
      };
      r.source["aria-label"] = "Исходное значение";
      r.alias["aria-label"] = "Метка замены";
      r.synthetic["aria-label"] = "Тестовое значение";
      for (const node of Object.values(r)) node.on("input", changed);
      rows.push(r);
      renderRows();
      changed();
    }
    for (const r of saved.rules || []) addRow(r.source, r.alias, r.synthetic || "");
    for (const source of saved.literals || [])
      if (!rows.some((r) => r.source.value === source)) addRow(source, "", "");
    mode.on("change", syncMode);
    scope.on("change", syncMode);
    for (const row of checks) {
      row.control.on("change", syncMode);
      for (const x of row.labels) x.control.on("input", changed);
    }
    previewInput.on("input", changed);
    const examples = (
      <div className="vm-filter-preview">
        <div>
          <small>До фильтра</small>
          {present(before)}
        </div>
        <div>
          <small>После фильтра</small>
          {present(after)}
        </div>
      </div>
    );
    syncMode();
    return (
      <div className="vm-isolation-section">
        <h3>relyra Filter</h3>
        <Field label="Обработка данных" model={mode} />
        <Field label="Что обрабатывать" model={scope} />
        {present(modeHint)}
        {present(scopeHint)}
        {present(
          isNew
            ? [<p>Начальные настройки. До сохранения действует стандартное скрытие приватных данных.</p>]
            : [],
        )}
        {present(categories)}
        <div className="project-row">
          <h3>Свои правила</h3>
          <span className="project-spacer" />
          {projectIcon("+", "Добавить правило", () => addRow())}
        </div>
        {present(discovery)}
        {present(table)}
        <Field label="Текст для проверки (необязательно)" model={previewInput} />
        <Action run={preview}>Предпросмотр</Action>
        {present(previewStatus)}
        {examples}
        <p>
          Работает на тексте результатов Host Shell. Пути подтверждённых маунтов отображаются в гостевом
          представлении; явные правила скрытия имеют приоритет. Предпросмотр остановленной VM использует
          сохранённый план. Права файлов, системные имена и адреса не меняются.
        </p>
        <Action
          run={() =>
            apply("qemu-filter-save", vm.name, {
              filter: config(),
            })
          }
          primary={true}
        >
          Сохранить фильтр
        </Action>
      </div>
    );
  }
  return { lyraFilterSettings };
}
