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
const macByVm=new Map();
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
    if(data.operation==="global-filter-probe-mac"&&data.confirm)macByVm.set(data.name,replies[data.operation].mac);
    if (data.operation === "project-common-remove") catalog.common_folders=catalog.common_folders.filter(f=>f.key!==data.key);
    if(data.operation==="global-filter-results"){
      const vm=catalog.qemu.vms.find(vm=>vm.name===data.name);
      const values={HOST:vm?.name,USER:"ubuntu",PATH:"/home/ubuntu",IP:vm?.preferences?.proxy?.proxy_host,MAC:macByVm.get(data.name)};
      const mac_status=data.filter.rules.some(r=>r.tag==="MAC"&&r.action==="replace"&&!r.replacement)?(values.MAC?"estimated":"missing"):undefined;
      const auto=r=>r.source==="192.168.10.2"&&!values.IP?"[LOCALIP4-1]":r.tag==="IP"&&r.source.includes(":")&&values.IP?"::ffff:"+values.IP:values[r.tag];
      return route.fulfill({json:{mac_status,local_ip_sources:data.filter.rules.filter(r=>r.source==="192.168.10.2").map(r=>r.source),results:data.filter.rules.map(r=>({source:r.source,result:r.action==="hide"?"***":r.action==="label"?"["+r.tag+"-1]":r.action==="keep"?r.source:r.replacement||auto(r)||r.source}))}});
    }
    if (data.operation === "global-filter-save") {
      catalog.qemu.global_filter=data.filter;
      return route.fulfill({json:{global_filter:data.filter}});
    }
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
  await page.getByText("Нужна авторизация владельца").waitFor();
  assert.equal(requests.length, 0);
  await page.goto(origin + "/index.html#owner=" + owner);
  await page.getByText("Atlas", { exact: true }).waitFor();
  assert.equal(await page.locator(".brand-version").textContent(),"v1.2.0");
  assert.equal(new URL(page.url()).hash, "");
  await snap("projects");
  // Empty collections use all available panel height, without creating a VM.
  const savedEmptyFixture={groups:catalog.project_groups,common:catalog.common_folders,vms:catalog.qemu.vms,image:catalog.qemu.image_ready,proxy:catalog.qemu.capabilities.approved_proxy};
  catalog.project_groups=[];catalog.common_folders=[];catalog.qemu.vms=[];catalog.qemu.image_ready=true;catalog.qemu.capabilities.approved_proxy=true;
  await page.setViewportSize({width:1600,height:850});await nav("Проекты");
  const fills=await page.evaluate(()=>{
    const area=document.querySelector(".projects-list-scroll"), common=document.querySelector(".common-folders-card"), p=document.querySelector(".project-empty"), c=document.querySelector(".common-folders-empty");
    return {project:area.clientHeight-p.offsetHeight,common:common.clientHeight-c.offsetHeight};
  });
  assert(fills.project<24&&fills.common<24,JSON.stringify(fills));
  await nav("Виртуальные машины");
  const vm=page.locator(".vm-empty:not([hidden])");await vm.waitFor();
  assert(await vm.evaluate(n=>n.getBoundingClientRect().height>400));
  await vm.getByRole("button",{name:"Создать VM",exact:true}).click();
  await page.locator(".vm-create-editor:not([hidden])").waitFor();
  const create=page.locator(".vm-create-editor:not([hidden])");
  await page.setViewportSize({width:1600,height:760});
  const layout=await create.evaluate(card=>{const form=card.querySelector('.vm-create-body'),footer=card.querySelector('.vm-create-footer'),rows=[...card.querySelectorAll('.vm-create-resources .slider-row')].map(n=>n.getBoundingClientRect().top);return {scroll:form.scrollHeight-form.clientHeight,bottom:footer.getBoundingClientRect().bottom,viewport:innerHeight,rows};});
  assert(layout.bottom<=layout.viewport&&layout.scroll<4,JSON.stringify(layout));assert(Math.max(...layout.rows)-Math.min(...layout.rows)<2,JSON.stringify(layout));
  const nameInput=create.getByLabel("Название VM");await nameInput.focus();
  const ring=await nameInput.evaluate(input=>{const r=input.getBoundingClientRect(),scroll=input.closest('.vm-create-body').getBoundingClientRect(),style=getComputedStyle(input);const extent=parseFloat(style.outlineWidth)+parseFloat(style.outlineOffset);return {left:r.left-scroll.left,right:scroll.right-r.right,extent};});
  assert(ring.left>=ring.extent&&ring.right>=ring.extent,JSON.stringify(ring));
  await page.setViewportSize({width:1600,height:670});
  await create.getByRole("radio",{name:"Прокси",exact:true}).check();
  const ipInput=create.getByLabel("IP",{exact:true});
  await ipInput.evaluate(input=>{const data=new DataTransfer();data.setData("text/plain","127.0.0.1:3128:fixture-user:fixture:secret");input.dispatchEvent(new ClipboardEvent("paste",{clipboardData:data,bubbles:true,cancelable:true}));});
  assert.equal(await ipInput.inputValue(),"127.0.0.1");assert.equal(await create.getByLabel("Порт",{exact:true}).inputValue(),"3128");assert.equal(await create.getByLabel("Логин",{exact:true}).inputValue(),"fixture-user");assert.equal(await create.getByLabel("Пароль",{exact:true}).inputValue(),"fixture:secret");assert.equal(await create.getByLabel("Пароль",{exact:true}).getAttribute("autocomplete"),"off");assert.equal(await create.getByLabel("Пароль",{exact:true}).evaluate(n=>getComputedStyle(n).webkitTextSecurity),"disc");
  assert(!requests.some(r=>r.operation==="qemu-network-save"));
  const short=await create.evaluate(card=>({bottom:card.querySelector('.vm-create-footer').getBoundingClientRect().bottom,viewport:innerHeight,maxScroll:card.querySelector('.vm-create-body').scrollHeight-card.querySelector('.vm-create-body').clientHeight}));
  assert(short.bottom<=short.viewport,JSON.stringify(short));
  await create.getByRole("radio",{name:"Без интернета",exact:true}).check();
  await page.setViewportSize({width:1600,height:850});
  const coreSlider=create.getByRole("slider",{name:"Процессоры"});
  await coreSlider.press("ArrowRight");assert.equal(await coreSlider.inputValue(),"3");
  const diskSlider=create.getByRole("slider",{name:"Виртуальный диск"});assert.equal(await diskSlider.getAttribute("max"),"20");
  const exactDisk=create.getByLabel("Точный размер, ГБ");await diskSlider.press("ArrowRight");assert.equal(await exactDisk.inputValue(),"17");
  const ramSlider=create.getByRole("slider",{name:"Оперативная память"});await ramSlider.press("ArrowRight");assert.equal(await ramSlider.getAttribute("aria-valuetext"),"5 ГБ");
  await exactDisk.fill("37");assert.equal(await diskSlider.getAttribute("aria-valuetext"),"37 ГБ");assert.equal(await diskSlider.getAttribute("max"),"37");
  await page.locator(".vm-create-editor").getByRole("button",{name:"Отмена",exact:true}).click();
  await vm.waitFor();assert(!requests.some(r=>r.operation.startsWith("qemu-create")));
  catalog.project_groups=savedEmptyFixture.groups;catalog.common_folders=savedEmptyFixture.common;catalog.qemu.vms=savedEmptyFixture.vms;catalog.qemu.image_ready=savedEmptyFixture.image;if(savedEmptyFixture.proxy===undefined)delete catalog.qemu.capabilities.approved_proxy;else catalog.qemu.capabilities.approved_proxy=savedEmptyFixture.proxy;
  await page.setViewportSize({width:1280,height:880});await nav("Проекты");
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
  const plus=page.locator("main > .page-heading").getByRole("button",{name:"Добавить VM",exact:true});
  assert.equal(await page.getByText("Локальные VM",{exact:true}).count(),0);
  assert.equal(await plus.getAttribute("aria-expanded"),"false");
  assert.equal(await page.locator(".vm-create-editor:not([hidden])").count(),0);
  await plus.click();const editor=page.locator('.vm-create-editor[data-motion-key="create-vm"]:not([hidden])');
  await editor.getByLabel("Название VM").fill("draft");
  await editor.getByRole("button",{name:"Отмена",exact:true}).click();
  assert.equal(await plus.getAttribute("aria-expanded"),"false");await plus.click();
  assert.equal(await editor.getByLabel("Название VM").inputValue(),"");
  await editor.getByRole("button",{name:"Отмена",exact:true}).click();
  assert(!requests.some(r=>r.operation==="qemu-create"||r.operation==="qemu-create-configured"));
  const gear=page.getByRole("button",{name:"Настройки ресурсов",exact:true});
  assert.equal(await gear.getAttribute("aria-disabled"),"true");await gear.hover();
  assert.equal(await gear.getAttribute("title"),"Выключите VM, чтобы изменить ресурсы");
  await gear.evaluate(n=>n.click());assert.equal(await gear.getAttribute("aria-expanded"),"false");
  assert.equal(await page.locator('.machine-resource-editor[data-motion-key="resource-settings"]').isVisible(),false);
  catalog.qemu.vms[0].state="Stopped";
  await nav("Проекты");await nav("Виртуальные машины");
  assert.equal(await gear.getAttribute("aria-disabled"),"false");
  assert.equal(await gear.getAttribute("aria-expanded"),"false");await gear.click();assert.equal(await gear.getAttribute("aria-expanded"),"true");
  const cpuSlider=page.getByRole("slider",{name:"Процессоры"});
  const diskExact=page.getByRole("spinbutton",{name:"Точный размер, ГБ"});
  const originalCpu=await cpuSlider.inputValue(), originalDisk=await diskExact.inputValue();
  await cpuSlider.press("ArrowRight");await diskExact.fill("32");
  await page.locator(".resource-editor-actions").getByRole("button",{name:"Отмена"}).click();
  assert.equal(await gear.getAttribute("aria-expanded"),"false");
  assert(!requests.some(r=>r.operation==="qemu-resource-save"));
  await gear.click();
  assert.equal(await cpuSlider.inputValue(),originalCpu);assert.equal(await diskExact.inputValue(),originalDisk);
  await cpuSlider.press("ArrowRight");
  await snap("machines");
  await page.getByRole("spinbutton",{name:"Точный размер, ГБ"}).fill("32");
  assert.equal(await page.getByRole("slider", { name: "Виртуальный диск" }).inputValue(), "32");
  await click("Применить");
  await page.getByRole("dialog").getByText("Отмена").click();
  assert(!requests.some((r) => r.operation === "qemu-resource-save"));
  await page.getByRole("spinbutton",{name:"Точный размер, ГБ"}).fill("24");
  await click("Применить");
  await page.getByText("Настройки сохранены.", { exact: false }).waitFor();
  assert.equal(requests.find((r) => r.operation === "qemu-resource-save").cpus, 5);
  catalog.qemu.vms[0].state="Running";
  await nav("Проекты");await nav("Виртуальные машины");
  assert.equal(await gear.getAttribute("aria-disabled"),"true");
  assert.equal(await gear.getAttribute("aria-expanded"),"false");
  assert.equal(await page.locator("summary").filter({hasText:"Локальное SSH-управление"}).count(),0);
  assert.equal(await page.locator(".vm-card-heading").getByRole("button",{name:"Открыть консоль VM"}).count(),1);
  await click("Открыть консоль VM");
  await page.locator(".xterm").waitFor();
  await page.locator(".xterm").click();
  await page.keyboard.type("demo");
  await page.keyboard.press("Enter");
  await page.waitForTimeout(100);
  await click("Закрыть консоль VM");
  assert.equal(requests.filter(r=>r.operation==="qemu-console-input").map(r=>r.text).join(""), "demo\r");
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
  const networkGear=page.getByRole("button",{name:"Настройки прокси",exact:true});
  const envGear=page.getByRole("button",{name:"Настройки окружения",exact:true});
  if(catalog.qemu.vms[0].state==="Running"){
    assert.equal(await networkGear.getAttribute("aria-disabled"),"true");
    assert.equal(await envGear.getAttribute("aria-disabled"),"true");
    catalog.qemu.vms[0].state="Stopped";
    await nav("Проекты");await nav("Виртуальные машины");
  }
  await networkGear.click();
  assert(await page.locator('[data-motion-key="network-settings"]').isVisible());
  assert(!await page.locator('[data-motion-key="environment-settings"]').isVisible());
  await envGear.click();
  assert(await page.locator('[data-motion-key="environment-settings"]').isVisible());
  assert(!await page.locator('[data-motion-key="network-settings"]').isVisible());
  await page.locator('[data-motion-key="environment-settings"]').getByRole("button",{name:"Отмена"}).click();
  await page.getByText("Phantom", { exact: true }).click();
  await click("Добавить правило");
  await page.getByRole("table").waitFor();
  await snap("privacy");
  await page.setViewportSize({ width: 360, height: 720 });
  await snap("privacy-mobile");
  await click("Удалить правило 1");
  await page.getByText("Правил пока нет.").waitFor();
  await page.setViewportSize({ width: 1280, height: 880 });
  catalog.qemu.capabilities.global_privacy=true;
  catalog.qemu.capabilities.global_privacy_auto_hide=true;
  catalog.qemu.capabilities.global_privacy_auto_actions=true;
  catalog.qemu.capabilities.global_privacy_auto_off=true;
  catalog.qemu.capabilities.global_privacy_local_ip=true;
  catalog.qemu.capabilities.global_privacy_keep=true;
  catalog.qemu.capabilities.global_privacy_local_discovery=true;
  catalog.qemu.capabilities.global_privacy_tags=true;
  catalog.qemu.capabilities.global_privacy_vm_values=true;
  catalog.qemu.capabilities.global_privacy_vm_preview=true;
  catalog.qemu.capabilities.privacy_mac_probe=true;
  catalog.qemu.capabilities.privacy_public_ip=true;
  replies["global-filter-probe-mac"]={mac:"52:54:00:12:34:56"};
  replies["global-filter-public-ip"]={EU:{ipv4:"203.0.113.43",ipv6:"2001:db8::33"},RU:{ipv4:"203.0.113.45",ipv6:"2001:db8::34"}};
  catalog.qemu.vms[0].preferences.proxy={proxy_host:"198.51.100.10"};
  catalog.qemu.vms.push({...catalog.qemu.vms[0],name:"lyra-qemu-offline",preferences:{display_name:"Offline"}});
  catalog.qemu.global_filter=null;
  replies["global-filter-discover"]={values:["private-fixture","192.168.10.2"],items:[{source:"private-fixture",tag:"HOST",local_ip:false},{source:"192.168.10.2",tag:"IP",local_ip:true}]};
  replies["global-filter-preview"]={before:"private-fixture 192.0.2.42",after:"*** ***"};
  replies["global-filter-save"]={};
  replies["global-filter-results"]={};
  await nav("Проекты");
  await nav("Phantom");
  const autoHide=page.getByRole("switch",{name:"Автоматическое скрытие"});
  assert.equal(await autoHide.getAttribute("aria-checked"),"false");
  assert(await page.locator("main .page > .privacy-preview-card").count()===1);
  assert(await page.getByRole("button",{name:"Предпросмотр",exact:true}).isVisible());
  await autoHide.click();
  assert.equal(await autoHide.getAttribute("aria-checked"),"true");
  const autoIpv4=page.getByRole("combobox",{name:"Автоскрытие: IPv4",exact:true});
  assert.equal(await autoIpv4.inputValue(),"hide");
  await autoIpv4.selectOption("label");
  await autoHide.click();
  assert.equal(await autoIpv4.count(),0);
  await autoHide.click();
  assert.equal(await autoIpv4.inputValue(),"label");
  await page.locator("main > header").getByRole("button",{name:"Отмена"}).click();
  assert.equal(await autoHide.getAttribute("aria-checked"),"false");
  await autoHide.click();
  assert.equal(await autoIpv4.inputValue(),"hide");
  await page.locator("main > header").getByRole("button",{name:"Отмена"}).click();
  assert(await page.locator("main > header").getByRole("button",{name:"Сохранить"}).isVisible());
  assert(await page.locator("main > header").getByRole("button",{name:"Отмена"}).isDisabled());
  await page.getByRole("button",{name:"Быстрая настройка",exact:true}).click();
  await page.getByRole("dialog").getByRole("button",{name:"Отмена"}).click();
  assert.equal(await autoHide.getAttribute("aria-checked"),"false");
  await page.getByRole("button",{name:"Быстрая настройка",exact:true}).click();
  await page.getByRole("combobox",{name:"Действие для локальных IP"}).selectOption("label");
  await click("Подтвердить");
  await page.getByRole("combobox",{name:"Автоскрытие: IPv4",exact:true}).waitFor();
  assert.equal(await autoIpv4.inputValue(),"off");
  assert.equal(await page.getByRole("combobox",{name:"Автоскрытие: IPv6",exact:true}).inputValue(),"off");
  assert.equal(await page.getByRole("combobox",{name:"Автоскрытие: Локальный IP",exact:true}).inputValue(),"label");
  assert.equal(await page.getByRole("combobox",{name:"Автоскрытие: MAC",exact:true}).inputValue(),"label");
  assert.equal(await page.getByRole("combobox",{name:"Автоскрытие: Пользователь",exact:true}).inputValue(),"label");
  assert.equal(await page.getByRole("combobox",{name:"Автоскрытие: Компьютер",exact:true}).inputValue(),"label");
  assert.equal(await page.getByRole("combobox",{name:"Автоскрытие: Домашний путь",exact:true}).inputValue(),"off");
  assert.equal(await page.getByRole("combobox",{name:"Действие 1"}).inputValue(),"label");
  assert.equal(await page.getByRole("combobox",{name:"Действие 2"}).inputValue(),"label");
  await snap("privacy-default-preset");
  await page.locator("main > header").getByRole("button",{name:"Отмена"}).click();
  assert.equal(await autoHide.getAttribute("aria-checked"),"false");
  assert.equal(await page.getByPlaceholder("Исходное значение").count(),0);
  await click("Добавить значение");
  await page.getByPlaceholder("Исходное значение").fill("cancelled-fixture");
  await page.locator("main > header").getByRole("button",{name:"Отмена"}).click();
  assert.equal(await page.getByPlaceholder("Исходное значение").count(),0);
  assert(!requests.some(r=>r.operation==="global-filter-save"));
  const autoResult=text=>page.locator(".privacy-auto-value .privacy-auto-text").and(page.getByText(text,{exact:true}));
  await click("Найти мои данные");
  const discoveryAction=page.getByRole("combobox",{name:"Действие для локальных IP"});
  await discoveryAction.waitFor();
  assert.equal(await discoveryAction.inputValue(),"keep");
  assert.equal(await page.getByPlaceholder("Исходное значение").count(),0);
  await page.getByRole("dialog").getByRole("button",{name:"Отмена"}).click();
  assert.equal(await page.getByPlaceholder("Исходное значение").count(),0);
  await click("Найти мои данные");
  await discoveryAction.waitFor();
  await discoveryAction.selectOption("keep");
  await click("Подтвердить");
  await page.getByPlaceholder("Исходное значение").first().waitFor();
  assert.deepEqual(await page.locator(".privacy-tag").allTextContents(),["Компьютер","IPv4"]);
  assert.equal(await page.getByRole("combobox",{name:"Действие 1"}).inputValue(),"label");
  assert.equal(await page.getByRole("combobox",{name:"Действие 2"}).inputValue(),"keep");
  const localRule=page.getByRole("combobox",{name:"Действие 2"});
  const localAuto="Автоподстановка (не рекомендуется)";
  await localRule.selectOption({label:localAuto});
  await autoResult("198.51.100.10").waitFor();
  await page.locator("main > header").getByRole("button",{name:"Отмена"}).click();
  await click("Найти мои данные");
  await discoveryAction.selectOption({label:localAuto});
  assert((await discoveryAction.boundingBox()).height>=38);
  await snap("privacy-local-popconfirm");
  await click("Подтвердить");
  await autoResult("198.51.100.10").waitFor();
  assert.equal(await localRule.inputValue(),"auto");
  await page.getByRole("combobox",{name:"VM для предпросмотра"}).selectOption("lyra-qemu-offline");
  await autoResult("[LOCALIP4-1]").waitFor();
  // Reapply automatic substitution to an existing address without new discoveries.
  catalog.qemu.global_filter={auto_hide_other:false,rules:[
    {source:"private-fixture",tag:"HOST",action:"label",replacement:""},
    {source:"192.168.10.2",tag:"IP",action:"replace",replacement:""}
  ]};
  await nav("Проекты");
  await nav("Phantom");
  await autoResult("198.51.100.10").waitFor();
  assert.equal(await localRule.inputValue(),"auto");
  await localRule.selectOption("hide");
  await click("Обновить мои данные");
  await discoveryAction.selectOption({label:localAuto});
  await click("Подтвердить");
  await discoveryAction.waitFor({state:"hidden"});
  assert.equal(await page.getByText("Новых значений: 0",{exact:true}).count(),0);
  assert.equal(await discoveryAction.count(),0);
  assert.equal(await localRule.inputValue(),"auto");
  await click("Быстрая настройка");
  await discoveryAction.selectOption("auto");
  await click("Подтвердить");
  await autoResult("198.51.100.10").waitFor();
  assert.equal(await page.getByRole("combobox",{name:"Автоскрытие: Локальный IP",exact:true}).inputValue(),"label");
  assert.equal(await page.getByRole("combobox",{name:"Действие 1"}).inputValue(),"label");
  await page.getByRole("button",{name:"Быстрая настройка",exact:true}).click();
  await discoveryAction.selectOption("hide");
  await click("Подтвердить");
  await page.getByRole("combobox",{name:"Автоскрытие: Локальный IP",exact:true}).waitFor();
  assert.equal(await page.getByRole("combobox",{name:"Автоскрытие: Локальный IP",exact:true}).inputValue(),"hide");
  assert.equal(await page.getByRole("combobox",{name:"Действие 2"}).inputValue(),"hide");
  assert.equal(await page.getByRole("combobox",{name:"Действие 1"}).inputValue(),"label");
  catalog.qemu.global_filter=null;
  replies["global-filter-discover"]={values:["private-fixture","192.0.2.42"],items:[{source:"private-fixture",tag:"HOST",local_ip:false},{source:"192.0.2.42",tag:"IP",local_ip:false}]};
  await nav("Проекты");
  await nav("Phantom");
  await click("Найти мои данные");
  await page.getByPlaceholder("Исходное значение").first().waitFor();
  assert.equal(await discoveryAction.count(),0);
  await page.getByRole("combobox",{name:"Действие 1"}).selectOption("auto");
  await page.getByRole("combobox",{name:"Действие 2"}).selectOption("auto");
  await autoResult("198.51.100.10").waitFor();
  const context=page.getByRole("combobox",{name:"VM для предпросмотра"});
  const vmName=catalog.qemu.vms[0].name;
  assert.equal(await context.inputValue(),vmName);
  await autoResult(vmName).waitFor();
  await snap("privacy-vm-values");
  assert((await page.locator(".privacy-inventory-row").first().boundingBox()).height<=36);
  assert(requests.some(r=>r.operation==="global-filter-results"&&r.name==="lyra-qemu-offline"));
  await context.selectOption("lyra-qemu-offline");
  await autoResult("Нет данных, без замены").waitFor();
  await autoResult("lyra-qemu-offline").waitFor();
  await page.setViewportSize({width:390,height:844});
  await snap("privacy-vm-mobile");
  await page.setViewportSize({width:1280,height:880});
  await context.selectOption(vmName);
  await page.getByRole("combobox",{name:"Действие 2"}).selectOption("hide");
  await page.getByRole("combobox",{name:"Действие 2"}).selectOption("auto");
  await autoResult("198.51.100.10").waitFor();
  await click("Добавить значение");
  await page.getByPlaceholder("Исходное значение").last().fill("manual-fixture");
  await page.getByRole("combobox",{name:"Действие 2"}).selectOption("label");
  await page.getByRole("combobox",{name:"Действие 1"}).selectOption("replace");
  await click("Сохранить");
  await page.getByText("Введите ручную замену или выберите «Автоподстановка».",{exact:true}).waitFor();
  assert(!requests.some(r=>r.operation==="global-filter-save"));
  assert.equal(await page.getByRole("combobox",{name:"Действие 1"}).inputValue(),"replace");
  await page.getByRole("textbox",{name:"Ручная замена 1"}).fill("example-host");
  await click("Обновить мои данные");
  await discoveryAction.waitFor({state:"hidden"});
  assert.equal(await page.getByText("Новых значений: 0",{exact:true}).count(),0);
  assert.equal(await discoveryAction.count(),0);
  assert.equal(await page.getByPlaceholder("Исходное значение").count(),3);
  assert.equal(await page.getByRole("combobox",{name:"Действие 1"}).inputValue(),"replace");
  assert(await page.getByRole("heading",{name:"Проверка текста",exact:true}).isVisible());
  await autoHide.click();
  await autoIpv4.selectOption("label");
  await click("Предпросмотр");
  await page.getByText("*** ***",{exact:true}).waitFor();
  assert(requests.some(r=>r.operation==="global-filter-preview"&&r.filter.auto_actions?.ipv4==="label"));
  assert(requests.some(r=>r.operation==="global-filter-preview"&&r.name===vmName));
  replies["global-filter-preview"]={before:"192.0.2.42ip",after:"192.0.2.42ip",mount_checks:[{before:"/private/project",after:"/home/ubuntu/projects/sample",status:"mapped"}]};
  await click("Предпросмотр");
  await page.locator(".privacy-unchanged-line").waitFor();
  await page.getByText("Возможно, IP слит с другими символами.",{exact:false}).waitFor();
  await page.getByText("/home/ubuntu/projects/sample",{exact:true}).waitFor();
  await snap("global-privacy");
  await click("Сохранить");
  await click("Подтвердить");
  await page.waitForTimeout(330);
  assert(catalog.qemu.global_filter.rules.some(r=>r.source==="manual-fixture"));
  assert.deepEqual(catalog.qemu.global_filter.rules.map(r=>r.action),["replace","hide","label"]);
  assert.deepEqual(catalog.qemu.global_filter.rules.map(r=>r.tag),["HOST","DATA","IP"]);
  assert.equal(catalog.qemu.global_filter.auto_hide_other,true);
  assert.equal(catalog.qemu.global_filter.auto_actions.ipv4,"label");
  assert.equal(catalog.qemu.global_filter.auto_actions.ipv6,"hide");
  assert.equal(catalog.qemu.global_filter.rules[0].replacement,"example-host");
  assert(!JSON.stringify(catalog.qemu.global_filter).includes("198.51.100.10"));
  assert.equal(requests.filter(r=>r.operation==="global-filter-save").length,1);
  const inventory=[
    ["devuser","USER"],["laptop.local","HOST"],["/Users/devuser","PATH"],
    ["192.168.42.123","IP"],["fe80::a3:1%en0","IP"],["02:00:00:00:00:77","MAC"],
    ...Array.from({length:24},(_,i)=>["fe80::a3:"+i+"%utun"+i,"IP"]),
  ];
  catalog.qemu.global_filter={auto_hide_other:false,rules:inventory.map(([source,tag])=>({source,tag,action:"replace",replacement:""}))};
  await nav("Проекты");
  await nav("Phantom");
  await autoResult("198.51.100.10").first().waitFor();
  assert.equal(await autoResult("::ffff:198.51.100.10").count(),25);
  assert.equal(await page.locator(".privacy-inventory-row").count(),30);
  assert.equal(await page.getByRole("textbox",{name:/^Ручная замена/}).count(),0);
  await page.locator(".privacy-result-heading").getByRole("button",{name:"Получить MAC"}).waitFor();
  await page.getByText(/MAC ещё не сохранён/).waitFor();
  await snap("privacy-inventory");
  await page.setViewportSize({width:390,height:844});
  await snap("privacy-mac-mobile");
  await page.setViewportSize({width:1280,height:880});
  await page.locator(".privacy-inventory-row").last().scrollIntoViewIfNeeded();
  const heading=await page.locator(".privacy-inventory-columns").boundingBox();
  const panel=await page.locator("main > .page").boundingBox();
  assert(heading.y>=panel.y-1&&heading.y<panel.y+2);
  await snap("privacy-scrolled");
  for(const label of ["Получить MAC","Проверить внешний IP"]){
    await click(label);
    await page.getByRole("dialog").getByText("Отмена").click();
  }
  assert(!requests.some(r=>["global-filter-probe-mac","global-filter-public-ip"].includes(r.operation)));
  await click("Получить MAC");
  await click("Подтвердить");
  await autoResult("52:54:00:12:34:56").waitFor();
  assert(requests.some(r=>r.operation==="global-filter-probe-mac"&&r.name===vmName&&r.confirm));
  await context.selectOption("lyra-qemu-offline");
  await button("Получить MAC").waitFor();
  assert.equal(await autoResult("52:54:00:12:34:56").count(),0);
  await context.selectOption(vmName);
  await page.getByRole("combobox",{name:"Действие 2",exact:true}).selectOption("replace");
  await page.getByRole("textbox",{name:"Ручная замена 2",exact:true}).fill("example-host");
  await click("Проверить внешний IP");
  await click("Подтвердить");
  await page.waitForFunction(()=>document.querySelectorAll(".privacy-inventory-row").length===34);
  assert(requests.some(r=>r.operation==="global-filter-public-ip"&&r.name===""&&r.confirm));
  assert.deepEqual((await page.locator(".privacy-tag").allTextContents()).filter(t=>/IPv[46]-(EU|RU)/.test(t)),["IPv4-EU","IPv4-RU","IPv6-EU","IPv6-RU"]);
  assert.equal(await page.locator(".privacy-inventory-row").count(),34);
  await autoResult("52:54:00:12:34:56").waitFor();
  await snap("privacy-public");
  replies["global-filter-public-ip"].EU.ipv6=null;
  await click("Проверить внешний IP");
  await click("Подтвердить");
  await page.getByRole("button",{name:"Проверить внешний IP",exact:true}).waitFor();
  assert.equal(await page.locator(".privacy-inventory-row").count(),34);
  assert.equal(await page.getByRole("textbox",{name:"Ручная замена 2",exact:true}).inputValue(),"example-host");
  assert.equal(requests.filter(r=>r.operation==="global-filter-save").length,1);
  await click("Сохранить");
  await click("Подтвердить");
  await page.getByText("Есть несохранённые изменения.").waitFor({state:"detached"});
  assert.equal(catalog.qemu.global_filter.rules.filter(r=>r.external).length,4);
  replies["global-filter-public-ip"].EU.ipv4="203.0.113.44";
  await click("Проверить внешний IP");
  await click("Подтвердить");
  await page.waitForFunction(()=>[...document.querySelectorAll('input[placeholder="Исходное значение"]')].some(el=>el.value==="203.0.113.44"));
  const sources=await page.getByPlaceholder("Исходное значение").evaluateAll(rows=>rows.map(r=>r.value));
  assert.equal(sources.length,34);
  assert(sources.includes("203.0.113.44")&&!sources.includes("203.0.113.43"));
  assert(sources.includes("2001:db8::33")&&sources.includes("192.168.42.123"));
  await nav("Виртуальные машины");
  assert.equal(await page.locator("main summary").filter({hasText:"Phantom"}).count(),0);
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
  await page.getByText("Создать VM", { exact: true }).filter({visible:true}).click();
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
