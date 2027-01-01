import http from "node:http";
import { createRequire } from "node:module";
import { readFile, mkdir } from "node:fs/promises";
import { existsSync } from "node:fs";
import assert from "node:assert/strict";
import { once } from "node:events";
import { resolve } from "node:path";
import { catalog, replies, setup } from "./preview-fixture.mjs";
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
    if (data.operation === "project-common-remove") catalog.common_folders=catalog.common_folders.filter(f=>f.key!==data.key);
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
        const r=n.getBoundingClientRect(), left=n.querySelector("aside"), right=n.querySelector("main");
        return {x:r.x,width:r.width,viewport:document.documentElement.clientWidth,shadow:getComputedStyle(n).boxShadow,leftRadius:getComputedStyle(left).borderRadius,rightRadius:getComputedStyle(right).borderRadius,backdrops:document.querySelectorAll(".brand-backdrop").length};
      });
      assert(layout.x>=0 && layout.width<=1601 && layout.width<=layout.viewport,name+" workspace width");
      assert.equal(layout.shadow,"none");
      assert.notEqual(layout.leftRadius,"0px");
      assert.notEqual(layout.rightRadius,"0px");
      assert.equal(layout.backdrops,1);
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
  assert.equal(await page.locator(".brand-version").textContent(),"v1.2.0");
  assert.equal(new URL(page.url()).hash, "");
  await snap("projects");
  // The folder draft remains open while its anchored confirmation is dismissed.
  catalog.qemu.vms[0].state="Stopped";
  replies["project-folder-inspect"]={path:"/work/new-common",git_root:null,overlap:null,registered:false};
  await nav("Проекты");
  await page.getByTitle("Добавить общую папку",{exact:true}).click();
  const draft=page.getByRole("dialog",{name:"Добавить общую папку",exact:true});
  await draft.waitFor();
  const submit=draft.getByRole("button",{name:"Добавить общую папку",exact:true});
  assert(await submit.isDisabled(),"empty path must disable submission");
  await draft.getByLabel("Папка на компьютере").fill("/work/new-common");
  await draft.getByRole("radio",{name:"Чтение и запись",exact:true}).check();
  await submit.click();
  const popup=page.getByRole("dialog",{name:"Подтвердите действие",exact:true});
  await popup.waitFor();
  assert.equal(await popup.evaluate(n=>n.className),"popconfirm");
  assert(await draft.isVisible());
  await page.keyboard.press("Escape");
  await popup.waitFor({state:"detached"});
  assert(await draft.isVisible());
  assert(!requests.some(r=>r.operation==="project-common-add"));
  await draft.getByRole("button",{name:"Отмена",exact:true}).click();
  await draft.waitFor({state:"hidden"});
  // Check real overflow detection and keyed list motion with disposable data.
  const originalCommon=catalog.common_folders.slice();
  const longKey="2".repeat(16);
  catalog.common_folders=[{key:longKey,mode:"read-only",root:"/work/"+"long-directory/".repeat(12)+"sample",target:"/home/ubuntu/common/sample",available:true},...originalCommon];
  replies["project-common-remove"]={};
  await nav("Проекты");
  const longRow=page.locator('.motion-list > [data-motion-key="'+longKey+'"]');
  await longRow.getByRole("button",{name:"sample"}).waitFor();
  const disclosure=longRow.locator("button.folder-path-hitarea");
  await disclosure.click();
  assert.equal(await disclosure.getAttribute("aria-expanded"),"true");
  await longRow.getByTitle("Свернуть пути").click();
  const shortRow=page.locator('.motion-list > [data-motion-key="'+originalCommon[0].key+'"]');
  assert.equal(await shortRow.getByTitle("Показать полные пути").count(),0);
  await longRow.getByTitle("Убрать общую папку").click();
  await click("Подтвердить");
  await longRow.waitFor({state:"detached"});
  await page.waitForFunction(()=>[...document.querySelectorAll(".motion-ghosts")].every(n=>!n.children.length));
  assert.equal(await page.locator(".shared-folders-panel .motion-list > [data-motion-key]").count(),1);
  catalog.common_folders=originalCommon;
  // New project cards appear without remounting an existing project. Opening
  // the first-folder editor replaces the placeholder at the same layout key.
  const originalGroups=catalog.project_groups.slice();
  const projectId="9".repeat(32);
  await page.locator('.group-project-card').first().evaluate(n=>n.dataset.qaOriginal="1");
  catalog.project_groups=[{id:projectId,name:"Motion sample",enabled:false,folders:[]},...originalGroups];
  await nav("Проекты");
  const added=page.locator(`[data-motion-key="${projectId}"]`);
  await added.waitFor();
  assert.equal(await page.locator('.group-project-card[data-qa-original="1"]').count(),1);
  await added.getByTitle("Добавить папку в Motion sample").click();
  await added.locator('[data-motion-key="folder-editor"]').waitFor();
  assert.equal(await added.locator('[data-motion-key="first-folder"]').count(),0);
  await added.getByRole("button",{name:"Отмена",exact:true}).click();
  await added.locator('[data-motion-key="first-folder"]').waitFor();
  catalog.project_groups=originalGroups;
  await nav("Проекты");
  await added.waitFor({state:"detached"});
  await page.waitForFunction(()=>[...document.querySelectorAll(".motion-ghosts")].every(n=>!n.children.length));
  assert.equal(await page.locator('.group-project-card[data-qa-original="1"]').count(),1);
  // Long lists scroll independently; the three panels and headings stay put.
  catalog.project_groups=[...originalGroups,...Array.from({length:9},(_,i)=>({id:String(i+1).repeat(32),name:"Long project "+"a".repeat(120)+i,enabled:false,folders:[]}))];
  catalog.common_folders=[...originalCommon,...Array.from({length:18},(_,i)=>({key:(i+1).toString(16).padStart(16,"0"),root:"/work/shared-"+i,target:"/home/ubuntu/common/shared-"+i,mode:"read-only",available:true}))];
  await page.setViewportSize({width:1600,height:850});
  await nav("Проекты");
  await page.waitForTimeout(300);
  const scrollLayout=await page.evaluate(()=>{
    const main=document.querySelector("main"), list=document.querySelector(".projects-list-scroll"), common=document.querySelector(".common-folders-card"), title=document.querySelector(".projects-list-heading"), side=document.querySelector(".shared-folders-panel");
    const top=title.getBoundingClientRect().top, sideTop=side.getBoundingClientRect().top;
    list.scrollTop=500;common.scrollTop=500;
    return {mainScroll:main.scrollTop,bodyOverflow:document.scrollingElement.scrollHeight-document.scrollingElement.clientHeight,listScroll:list.scrollTop,commonScroll:common.scrollTop,titleStable:top===title.getBoundingClientRect().top,sideStable:sideTop===side.getBoundingClientRect().top,panelsEqual:Math.abs(main.getBoundingClientRect().bottom-side.getBoundingClientRect().bottom)<2};
  });
  assert(scrollLayout.listScroll>0&&scrollLayout.commonScroll>0&&scrollLayout.mainScroll===0&&scrollLayout.bodyOverflow<=2&&scrollLayout.titleStable&&scrollLayout.sideStable&&scrollLayout.panelsEqual,JSON.stringify(scrollLayout));
  catalog.project_groups=originalGroups;catalog.common_folders=originalCommon;
  // The actual browser must interpolate a stable set of grid tracks, including
  // the sidebar's centered x position and the main panel width.
  const beforeWidth=await page.locator("main").evaluate(n=>n.getBoundingClientRect().width);
  await page.locator("nav").getByRole("button",{name:"Виртуальные машины",exact:true}).click();
  await page.waitForFunction(()=>{
    const live=document.querySelector("main > .page"), old=document.querySelector(".content-crossfade-snapshot");
    return document.querySelector("main > header h1")?.textContent==="Виртуальные машины"&&old?.querySelector("h1")?.textContent==="Проекты"&&old.inert&&old.getAnimations().length>0&&live?.getAnimations().length>0;
  });
  await page.waitForFunction(()=>document.querySelector(".workspace")?.getAnimations().some(a=>a.transitionProperty==="grid-template-columns"));
  await page.waitForTimeout(360);
  assert(await page.locator("main").evaluate(n=>n.getBoundingClientRect().width)>beforeWidth);
  assert.equal(await page.locator(".workspace-exit-layer > *").count(),0);
  await nav("Проекты");
  await page.setViewportSize({width:1280,height:880});
  catalog.qemu.vms[0].state="Running";
  await nav("Проекты");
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
