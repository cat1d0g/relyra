import { useId, useState, useRef } from "react";
import { Action, Fold, useRuntime } from "./components.jsx";

const ramSizes = [1024, 2048, 4096, 8192];
const gib = (n) => n + " ГиБ";

function ResourceSlider({ label, min, max, format, value, onChange, inputRef }) {
  const id = useId();
  return (
    <div className="slider-row">
      <div className="slider-head">
        <label htmlFor={id}>{label}</label>
        <output htmlFor={id}>{format(value)}</output>
      </div>
      <input
        id={id}
        type="range"
        min={min}
        max={max}
        ref={inputRef}
        value={value}
        aria-valuetext={format(value)}
        onChange={(event) => onChange(Number(event.target.value))}
      />
      <div className="range-labels">
        <span>{format(min)}</span>
        <span>{format(max)}</span>
      </div>
    </div>
  );
}

export function ResourceControls({ vm }) {
  const { apply, ask, notice } = useRuntime();
  const pending = vm.preferences?.resources;
  const base = vm.disk_gib ?? 3;
  const cpu = useRef(null),
    ram = useRef(null),
    exact = useRef(null);
  const [cores, setCores] = useState(pending?.cpus ?? vm.cpus ?? 2);
  const [memory, setMemory] = useState(Math.max(0, ramSizes.indexOf(pending?.memory ?? vm.memory_mib)));
  const [disk, setDisk] = useState(pending?.disk_gib ?? vm.disk_gib ?? 16);
  const [typed, setTyped] = useState(String(disk));
  const valid = (size) => Number.isInteger(size) && size >= base && size <= 1024;
  function editSize(event) {
    const { value, valueAsNumber } = event.target;
    setTyped(value);
    if (valid(valueAsNumber)) setDisk(valueAsNumber);
  }
  async function save() {
    const disk_gib = Number(exact.current.value);
    if (!valid(disk_gib)) throw Error("Размер диска должен быть не меньше текущего.");
    const resources = {
      cpus: Number(cpu.current.value),
      memory: ramSizes[Number(ram.current.value)],
      disk_gib,
    };
    if (
      disk_gib > base &&
      !(await ask("Увеличить виртуальный диск до " + disk_gib + " ГиБ? Уменьшение не поддерживается."))
    )
      return;
    await apply("qemu-resource-save", vm.name, resources);
    notice(
      vm.state === "Running"
        ? "Настройки сохранены. Применятся после перезапуска VM."
        : "Настройки сохранены. Применятся при следующем запуске VM.",
    );
  }
  return (
    <Fold title="Настройки ресурсов">
      <div className="vm-resource-grid">
        <ResourceSlider
          label="Процессоры"
          inputRef={cpu}
          min={1}
          max={8}
          value={cores}
          format={(n) => n + " CPU"}
          onChange={setCores}
        />
        <ResourceSlider
          label="Оперативная память"
          inputRef={ram}
          min={0}
          max={ramSizes.length - 1}
          value={memory}
          format={(n) => gib(ramSizes[n] / 1024)}
          onChange={setMemory}
        />
        <div className="vm-disk-control">
          <ResourceSlider
            label="Виртуальный диск"
            min={base}
            max={1024}
            value={disk}
            format={gib}
            onChange={(n) => {
              setDisk(n);
              setTyped(String(n));
            }}
          />
          <label className="field">
            Точный размер, ГиБ
            <input
              ref={exact}
              type="number"
              min={base}
              max={1024}
              value={typed}
              onChange={editSize}
              required
              aria-invalid={!valid(Number(typed))}
            />
          </label>
        </div>
      </div>
      {pending && (
        <p>
          Сохранены новые ресурсы · вступят в силу после перезапуска. Действующие: {vm.cpus} CPU ·{" "}
          {vm.memory_mib / 1024} ГиБ RAM · {vm.disk_gib} ГиБ диск.
        </p>
      )}
      <p>Диск можно только увеличить.</p>
      <Action run={save} primary disabled={!vm.disk_gib || !["Stopped", "Running"].includes(vm.state)}>
        Применить
      </Action>
    </Fold>
  );
}
