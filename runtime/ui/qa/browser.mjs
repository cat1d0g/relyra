import http from "node:http";
import { createRequire } from "node:module";
import { readFile, mkdir } from "node:fs/promises";
import { existsSync } from "node:fs";
import assert from "node:assert/strict";
import { once } from "node:events";
import { resolve } from "node:path";
const { chromium } = createRequire(import.meta.url)("playwright");
const token = "a".repeat(64),
  owner = "b".repeat(64);
const root = new URL("../", import.meta.url);
const localPreview = [
  "onboarding-preview.html",
  "onboarding-preview.bundle.js",
  "onboarding-preview.css",
  "relyra-design-system.css",
  "paseo-preview-icon.png",
  "codex-preview-icon.png",
  "gemini-preview-icon.svg",
];
const preview = localPreview.every(file => existsSync(new URL(file, root))) ? localPreview : [];
const shipped = ["index.html", "style.css", "app.js", "xterm.css", "xterm.js", "addon-fit.js"];
const errors = [],
  requests = [];
const server = http.createServer(async (req, res) => {
  const file = req.url === "/" ? "index.html" : req.url.slice(1);
  if (file === "favicon.ico") {
    res.writeHead(204);
    return res.end();
  }
  if (req.method !== "GET" || ![...shipped, ...preview].includes(file)) {
    errors.push("unexpected request " + file);
    res.writeHead(403);
    return res.end();
  }
  const ext = file.split(".").at(-1);
  const type = {
    html: "text/html",
    js: "text/javascript",
    css: "text/css",
    svg: "image/svg+xml",
    png: "image/png",
  }[ext];
  const bytes = await readFile(new URL((shipped.indexOf(file) >= 3 ? "vendor/" : "") + file, root));
  res.writeHead(200, { "content-type": type });
  res.end(file === "index.html" ? bytes.toString().replace("__RUNTIME_TOKEN__", token) : bytes);
});
server.listen(0, "127.0.0.1");
await once(server, "listening");
const origin = "http://127.0.0.1:" + server.address().port;
const key = "c".repeat(16);
const catalog = {
  projects: [{ key, root: "/work/atlas", shared: true, sessions: {} }],
  project_groups_active: true,
  common_folders: [{ key: "f".repeat(16), root: "/work/shared", mode: "read-only", available: true }],
  project_groups: [
    {
      name: "Atlas",
      id: "e".repeat(32),
      enabled: true,
      folders: [{ key, mode: "read-write", root: "/work/atlas", available: true, main: true }],
      git_state: { git: true, repository_writable: true },
    },
  ],
  qemu: {
    available: true,
    image_ready: false,
    errors: [],
    capabilities: {
      vm_defaults: true,
      onboarding: true,
      project_groups: true,
      local_ssh: true,
      persistent_vm_preferences: true,
      vm_environment: true,
      lyra_filter: true,
      host_command: true,
      image_prepare: true,
      paseo_host_selection: true,
      paseo_package_stage: true,
      paseo_connection: true,
    },
    regions: {
      utc: { locale: "C", city: "UTC", zone: "Etc/UTC" },
      local: { locale: "de_DE", country: "Germany", city: "Berlin", zone: "Europe/Berlin" },
    },
    vms: [
      {
        name: "lyra-qemu-atlas",
        state: "Running",
        console: true,
        network: "offline",
        cpus: 4,
        memory_mib: 4096,
        disk_gib: 24,
        mounts: [],
        preferences: {},
        local_ssh: null,
      },
    ],
  },
};
const setup = { qemu: true, image_tool: true, ssh: true, curl: true, ubuntu: "missing", paseo: "missing" };
const replies = {
  catalog: catalog,
  "onboarding-status": setup,
  "paseo-host-status": {
    platform: "macos",
    selection_supported: true,
    selected: null,
    candidates: [],
    connection: "not-checked",
  },
  "release-update-status": { state: "enrolled", automatic: false, current: "1.2.0", highest: "1.2.0" },
  "qemu-console-open": { terminal: "1".repeat(32) },
  "qemu-console-output": { output: "T0s=", cursor: 2, exit: null },
  "qemu-console-input": {},
  "qemu-base-prepare": { image_ready: true, verified: false },
  "qemu-resource-save": {},
  "project-group-rename": {},
  "release-auto-configure": {},
  "host-command-prepare": { ticket: "demo", review: { program: "/bin/cat", args: ["input0"], inputs: [] } },
  "host-command-cancel": { status: "cancelled" },
};
let browser;
try {
  browser = await chromium.launch({
    channel: process.env.CHROME_CHANNEL || "chrome",
    headless: true,
    args: [
      "--disable-background-networking",
      "--disable-sync",
      "--no-first-run",
      "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1",
    ],
  });
  const page = await browser.newPage({
    viewport: { width: 1280, height: 880 },
    colorScheme: "light",
    serviceWorkers: "block",
  });
  page.setDefaultTimeout(4000);
  page.on("pageerror", (e) => {
    errors.push(e.message);
    console.error(e.message);
  });
  page.on("console", (m) => {
    if (m.type() === "error" || m.type() === "warning") {
      errors.push(m.text());
      console.error(m.text());
    }
  });
  await page.route("**/*", async (route) => {
    const req = route.request(),
      url = new URL(req.url());
    if (url.origin !== origin) {
      errors.push("egress");
      return route.abort();
    }
    if (url.pathname !== "/api/project") return route.continue();
    const data = req.postDataJSON();
    if (
      req.method() !== "POST" ||
      req.headers()["x-lyra-owner"] !== owner ||
      req.headers()["x-lyra-token"] !== token ||
      !Object.hasOwn(replies, data.operation)
    ) {
      errors.push("unexpected API " + data.operation);
      return route.abort();
    }
    requests.push(data);
    if (data.operation === "qemu-base-prepare") await new Promise((resolve) => setTimeout(resolve, 450));
    return route.fulfill({ json: replies[data.operation] });
  });
  const button = (name) => page.getByRole("button", { name, exact: true });
  const click = (name) => button(name).click();
  const nav = async (name) => {
    await page.locator("nav").getByRole("button", { name, exact: true }).click();
    await page.locator('nav [aria-current="page"]').filter({ hasText: name }).waitFor();
    await page.waitForTimeout(330);
  };
  const snap = async (name) => {
    await page.waitForTimeout(240);
    const missing = await page
      .locator("main input, main select, main textarea")
      .evaluateAll((controls) =>
        controls
          .filter(
            (n) => !n.labels?.length && !n.hasAttribute("aria-label") && !n.hasAttribute("aria-labelledby"),
          )
          .map((n) => n.placeholder || n.type),
      );
    assert.deepEqual(missing, [], name + " unlabelled " + JSON.stringify(missing));
    const overflow = await page.evaluate(() =>
      [...document.querySelectorAll("main,.card,details[open],.stack,.workspace,.vm-filter-rules,body")]
        .filter((el) => el.clientWidth && el.scrollWidth > el.clientWidth + 2)
        .map((el) => [el.className, el.scrollWidth - el.clientWidth]),
    );
    assert.deepEqual(overflow, [], name + " overflows " + JSON.stringify(overflow));
    if(await page.locator(".workspace").count()) {
      const layout=await page.locator(".workspace").evaluate(n=>{
        const r=n.getBoundingClientRect(), style=getComputedStyle(n);
        return {x:r.x,width:r.width,viewport:document.documentElement.clientWidth,shadow:style.boxShadow,radius:style.borderRadius,backdrops:document.querySelectorAll(".brand-backdrop").length};
      });
      assert.equal(layout.x,0,name+" workspace x");
      assert(Math.abs(layout.width-layout.viewport)<2,name+" workspace width");
      assert.equal(layout.shadow,"none");
      assert.equal(layout.radius,"0px");
      assert.equal(layout.backdrops,0);
    } else {
      const pattern=page.locator(".brand-pattern-surface");
      if(await pattern.count()) assert.match(await pattern.evaluate(n=>getComputedStyle(n).filter), /blur\(1.5px\)/);
    }
    if (process.env.SHOTS) {
      await mkdir(process.env.SHOTS, { recursive: true });
      await page.screenshot({ path: resolve(process.env.SHOTS, name + ".png") });
    }
  };
  if (preview.length) {
    await page.goto(origin + "/onboarding-preview.html");
    await page.getByText("Начать", { exact: true }).click();
    await page.waitForTimeout(550);
    await snap("prototype");
    await page.emulateMedia({ colorScheme: "dark", reducedMotion: "reduce" });
    await snap("prototype-dark");
    await page.emulateMedia({ colorScheme: "light", reducedMotion: "no-preference" });
  }
  await page.goto(origin);
  await page.getByText("Нужна ссылка владельца").waitFor();
  assert.equal(requests.length, 0);
  await page.goto(origin + "/index.html#owner=" + owner);
  await page.getByText("Atlas", { exact: true }).waitFor();
  assert.equal(new URL(page.url()).hash, "");
  await snap("projects");
  await click("Переименовать Atlas");
  await page.getByPlaceholder("Название проекта").filter({ visible: true }).fill("Orion");
  await click("Сохранить");
  await page.getByRole("dialog").waitFor();
  await snap("dialog");
  assert.equal(await page.evaluate(() => document.activeElement.textContent), "Отмена");
  await page.keyboard.press("Escape");
  assert(!requests.some((r) => r.operation === "project-group-rename"));
  await click("Сохранить");
  await click("Подтвердить");
  await page.getByRole("dialog").waitFor({ state: "detached" });
  assert.equal(requests.find((r) => r.operation === "project-group-rename").title, "Orion");
  await nav("Виртуальные машины");
  await page.getByText("Настройки ресурсов", { exact: true }).click();
  await page.locator('input[type="range"]').first().press("ArrowRight");
  await snap("machines");
  await page.getByLabel("Точный размер, ГиБ").fill("32");
  assert.equal(await page.getByRole("slider", { name: "Виртуальный диск" }).inputValue(), "32");
  await click("Применить");
  await page.getByRole("dialog").getByText("Отмена").click();
  assert(!requests.some((r) => r.operation === "qemu-resource-save"));
  await page.getByLabel("Точный размер, ГиБ").fill("24");
  await click("Применить");
  await page.getByText("Настройки сохранены.", { exact: false }).waitFor();
  assert.equal(requests.find((r) => r.operation === "qemu-resource-save").cpus, 5);
  await click("Открыть консоль VM");
  await page.locator(".xterm").waitFor();
  await page.getByLabel("Ввод в Ubuntu").fill("demo");
  await click("Отправить строку");
  await click("Закрыть");
  assert.equal(requests.find((r) => r.operation === "qemu-console-input").text, "demo\r");
  const outputs = requests.filter((r) => r.operation === "qemu-console-output").length;
  await nav("Host Shell");
  await page
    .locator("summary")
    .filter({ hasText: /^Host Shell$/ })
    .click();
  await click("Добавить шаг");
  await page.getByPlaceholder("Программа шага 2").fill("cat");
  await click("Добавить шаг");
  assert.equal(await page.getByPlaceholder("Программа шага 2").inputValue(), "cat");
  await snap("host");
  assert.equal(requests.filter((r) => r.operation === "qemu-console-output").length, outputs);
  await click("Убрать последний шаг");
  await click("Убрать последний шаг");
  await click("Подготовить команду");
  await button("Подтвердить один запуск").waitFor();
  const before = requests.length;
  await page.locator("nav").getByText("Проекты", { exact: true }).click();
  await page.getByText(/Сначала отмените/).waitFor();
  assert.equal(requests.length, before);
  await click("Отменить");
  assert.equal(requests.at(-1).operation, "host-command-cancel");
  await nav("Подтверждения");
  await snap("approvals");
  await nav("Paseo");
  await snap("paseo");
  await nav("Обновления");
  await click("Включить автообновление");
  await page.getByRole("dialog").getByText("Отмена").click();
  await snap("updates");
  assert(!requests.some((r) => r.operation === "release-auto-configure"));
  await page.emulateMedia({ colorScheme: "dark" });
  await nav("Проекты");
  await snap("projects-dark");
  for (const name of ["Виртуальные машины", "Host Shell", "Подтверждения", "Paseo", "Обновления"]) {
    await nav(name);
    await snap("dark-" + name);
  }
  await nav("Виртуальные машины");
  await page.getByText("Изоляция и окружение", { exact: true }).click();
  await click("Добавить правило");
  await page.getByRole("table").waitFor();
  await snap("privacy");
  await page.setViewportSize({ width: 360, height: 720 });
  await snap("privacy-mobile");
  await click("Удалить правило 1");
  await page.getByText("Правил пока нет.").waitFor();
  await page.setViewportSize({ width: 1280, height: 880 });
  catalog.qemu.vms = [];
  await page.reload();
  await page.getByText("Подготовка виртуальных машин").waitFor();
  await snap("setup-dark");
  await page.locator('[data-value="local"]').click();
  await click("Подготовить образ Ubuntu");
  await page.getByText("Укажите абсолютный путь.").waitFor();
  assert(!requests.some((r) => r.operation === "qemu-base-prepare"));
  await page.locator('[data-value="official"]').click();
  await click("Подготовить образ Ubuntu");
  await click("Подтвердить");
  await page.getByText("Подготовка и проверка образа Ubuntu…").waitFor();
  assert.equal(await page.locator("[aria-valuenow]").count(), 0);
  await page.getByText("Подготовка не подтверждена.").waitFor();
  assert(await button("Продолжить без Paseo").isDisabled());
  setup.ubuntu = "ready";
  catalog.qemu.image_ready = true;
  await click("Проверить зависимости");
  await page.getByText("Параметры новых VM", { exact: true }).click();
  await snap("defaults");
  await page.setViewportSize({ width: 375, height: 812 });
  await page.emulateMedia({ colorScheme: "light", reducedMotion: "reduce" });
  await snap("setup-mobile");
  await nav("Проекты");
  const access = page.getByLabel("Доступ к /work/shared", { exact: true });
  await access.selectOption("read-write");
  await page.getByRole("dialog").getByText("Отмена").click();
  assert.equal(await access.inputValue(), "read-only");
  assert(!requests.some((r) => r.operation === "project-common-mode"));
  await nav("Настройка");
  await click("Продолжить без Paseo");
  await page.getByText("Создать VM", { exact: true }).click();
  await snap("create-mobile");
  for (const name of ["Проекты", "Paseo", "Обновления", "Host Shell", "Подтверждения", "Настройка"]) {
    await nav(name);
    await snap("mobile-" + name);
  }
  setup.ubuntu = "invalid";
  await click("Проверить зависимости");
  await page.getByText(/Существующий кеш не прошёл проверку/).waitFor();
  assert(await button("Продолжить к настройкам Paseo").isDisabled());
  replies["onboarding-status"] = { ...setup, ubuntu: "ready", installed: true };
  await click("Проверить зависимости");
  await page.getByText("Не удалось подтвердить состояние подготовки.").waitFor();
  assert.equal(await button("Продолжить без Paseo").count(), 0);
  assert.deepEqual(errors, []);
  console.log("Browser smoke passed, API calls intercepted:", requests.length);
} finally {
  await browser?.close();
  server.close();
}
