import { useEffect, useRef, useState } from "react";
import { Action, Actions, useRuntime } from "./components.jsx";

export function TerminalPanel({ name, terminal, close }) {
  const { api, notice } = useRuntime();
  const output = useRef(null),
    line = useRef(null);
  const [info, setInfo] = useState(""),
    [ended, setEnded] = useState(false);
  useEffect(() => {
    let active = true,
      timer,
      cursor = 0,
      term,
      observer;
    function failed(e) {
      if (active) {
        close();
        notice("Консоль закрыта: " + e.message, true);
      }
    }
    async function poll() {
      try {
        const r = await api("qemu-console-output", name, { terminal, cursor });
        if (!active) return;
        if (r.lost) setInfo("Часть предыдущего вывода уже недоступна.");
        term.write(Uint8Array.from(atob(r.output), (c) => c.charCodeAt(0)));
        cursor = r.cursor;
        if (r.exit != null) {
          setInfo("Консоль завершена.");
          setEnded(true);
          return;
        }
        timer = setTimeout(poll, 650);
      } catch (e) {
        failed(e);
      }
    }
    try {
      term = new window.Terminal({ disableStdin: true, cols: 90, rows: 18, scrollback: 500 });
      term.open(output.current);
      if (window.FitAddon?.FitAddon) {
        const fit = new window.FitAddon.FitAddon();
        term.loadAddon(fit);
        fit.fit();
        observer = new ResizeObserver(() => {
          if (active) fit.fit();
        });
        observer.observe(output.current);
      }
      poll();
    } catch (e) {
      failed(e);
    }
    return () => {
      active = false;
      clearTimeout(timer);
      observer?.disconnect();
      term?.dispose();
    };
  }, [api, name, terminal, close, notice]);
  async function send() {
    if (ended) return;
    const text = line.current.value;
    await api("qemu-console-input", name, { terminal, text: text + "\r" });
    if (line.current?.value === text) line.current.value = "";
  }
  return (
    <div className="stack">
      <div ref={output} className="terminal" aria-label="Консоль VM" />
      <p role="status">{info}</p>
      <label className="field">
        Ввод в Ubuntu (не Host Shell)
        <input disabled={ended} ref={line} autoComplete="off" spellCheck={false} />
      </label>
      <Actions>
        <Action run={send} disabled={ended} primary>
          Отправить строку
        </Action>
        <Action run={close}>Закрыть</Action>
      </Actions>
    </div>
  );
}
