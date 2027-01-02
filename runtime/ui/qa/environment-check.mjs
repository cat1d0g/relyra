import http from "node:http";
import { once } from "node:events";
import { readFile } from "node:fs/promises";
import { createRequire } from "node:module";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { basename, join } from "node:path";
import { catalog as sample, replies } from "./preview-fixture.mjs";

const { chromium } = createRequire(import.meta.url)("playwright");
const token = "a".repeat(64), owner = "b".repeat(64);
const catalog = structuredClone(sample), vm = catalog.qemu.vms[0];
catalog.qemu.vms = [vm];
catalog.qemu.capabilities.vm_environment_check = true;
catalog.qemu.capabilities.vm_network_check = true;
catalog.qemu.capabilities.vm_netro_prepare = true;
catalog.qemu.capabilities.vm_ip_intelligence_check = true;
Object.assign(vm, { state: "Running", ready: true, network: "offline", local_ssh: { state: "ready" } });
const cats = ["proxy", "external_ip", "network", "isolation", "environment"];
function row(id, category, label, status, value, detail, source = "guest") {
  return { id, category, label, status, value, detail, source };
}
const rows = [
  row("proxy_https", "proxy", "Прокси в тесте", "na", "Без интернета", "Прокси не настроен.", "runtime"),
  row("external_ipv4", "external_ip", "IPv4 из теста", "na", "—", "На выключенной сети внешний запрос не выполнялся.", "external"),
  row("proxy_dns", "network", "DNS теста", "pass", "Маршрут ограничен", "Измерено внутри VM."),
  row("runtime_isolation", "isolation", "Изоляция теста", "fail", "Нарушение", "Проблема изоляции в синтетическом примере."),
  row("guest-ca", "environment", "Сертификаты тестовой VM", "pass", "Набор CA доступен", "Фактические данные гостя."),
  row("guest-clock", "environment", "Часы тестовой VM", "warn", "Расхождение 2 с", "Предупреждение тестовых часов."),
  row("netro_engine", "environment", "Инструмент теста", "unknown", "—", "Тест недоступен, не считаем успешным."),
];
function summarize(list) {
  const valid = list.filter(e => ["pass", "warn", "fail"].includes(e.status));
  const points = valid.reduce((sum, e) => sum + (e.status === "pass" ? 100 : e.status === "warn" ? 50 : 0), 0);
  return { score: valid.length ? Math.round(points / valid.length) : null, checked: valid.length, total: list.filter(e => e.status !== "na").length };
}
function report(checks, mode = "offline", ipv6 = "not_checked", ipnet = {score:null,family:null,checks:[]}) {
  const { score, checked, total } = summarize(checks);
  return { version: 1, mode, ipv6, ipnet, checks, score, coverage: { checked, total }, categories: cats.map(id => ({ id, ...summarize(checks.filter(e => e.category === id)) })) };
}
const sampleReport = report(rows);
assert.equal(sampleReport.score, 63);
assert.deepEqual(sampleReport.coverage, { checked: 4, total: 5 });

const files = {
  "/": "index.html", "/app.js": "app.js", "/style.css": "style.css",
  "/xterm.js": "vendor/xterm.js", "/xterm.css": "vendor/xterm.css", "/addon-fit.js": "vendor/addon-fit.js",
};
// Source-only mode permits QA while another worker owns generated app.js/style.css.
const sourceAssets = new Map();
if (process.env.RELYRA_QA_FROM_SOURCE === "1") {
  const { build } = await import("esbuild");
  const { outputFiles } = await build({
    absWorkingDir: fileURLToPath(new URL("../", import.meta.url)),
    entryPoints: ["src/main.jsx"], bundle: true, format: "esm", jsx: "automatic",
    charset: "utf8", target: "es2022", minify: true, legalComments: "inline",
    outfile: "app.js", write: false,
    define: { "process.env.NODE_ENV": '"production"' },
  });
  for (const file of outputFiles) {
    sourceAssets.set(basename(file.path) === "app.css" ? "style.css" : basename(file.path), file.contents);
  }
  assert(sourceAssets.has("app.js") && sourceAssets.has("style.css"), "source QA artifacts");
}
const server = http.createServer(async (req, res) => {
  const file = files[req.url];
  if (!file) { res.writeHead(req.url === "/favicon.ico" ? 204 : 404).end(); return; }
  const bytes = sourceAssets.get(file) || await readFile(new URL("../" + file, import.meta.url));
  res.writeHead(200, { "content-type": file.endsWith(".js") ? "text/javascript" : file.endsWith(".css") ? "text/css" : "text/html" });
  res.end(file === "index.html" ? bytes.toString().replace("__RUNTIME_TOKEN__", token) : bytes);
});
server.listen(0, "127.0.0.1");
await once(server, "listening");
const origin = "http://127.0.0.1:" + server.address().port;
const calls = [], errors = [], outbound = [];
const ipnetSample={score:100,family:"IPv4",checks:[
  row("ipnet_ipv4", "external_ip", "ipnet.coffee IPv4", "pass", "Fixture Country · AS64500 · Fixture ISP", "Синтетические данные сети.", "external"),
  row("ipnet_ipv6", "external_ip", "ipnet.coffee IPv6", "na", "Не наблюдался", "IPv6 не наблюдался.", "external"),
]};
const ipIntelSample = { version: 1, mode: "proxy", checks: [
  row("external_ipguardian_ipv4", "external_ip", "IPGuardian IPv4", "warn", "Fixture list", "Синтетическое совпадение конкретного списка, а не доказательство вредоносности.", "external"),
  row("external_ipguardian_ipv6", "external_ip", "IPGuardian IPv6", "na", "Не применимо", "Сервис не поддерживает IPv6.", "external"),
], score: 100, trust: "UNSAFE_UNSUPPORTED_FIELD" };
let browser, fixtureResponse = sampleReport, ipIntelResponse = ipIntelSample;
try {
  browser = await chromium.launch({
    channel: process.env.CHROME_CHANNEL || "chrome", headless: true,
    args: ["--disable-background-networking", "--disable-sync", "--no-first-run", "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1"],
  });
  const page = await browser.newPage({ viewport: process.env.RELYRA_QA_SCREENSHOT_DIR ? { width: 1440, height: 1700 } : { width: 1080, height: 800 }, colorScheme: "dark", reducedMotion: process.env.RELYRA_QA_MOTION==="1"?"no-preference":"reduce", serviceWorkers: "block" });
  page.on("pageerror", error => errors.push(error.message));
  await page.route("**/*", async route => {
    const url = new URL(route.request().url());
    if (url.origin !== origin) {
      outbound.push(url.origin);
      return route.abort();
    }
    if (url.pathname !== "/api/project") return route.continue();
    const req = route.request().postDataJSON();
    calls.push(req);
    if (req.operation === "qemu-environment-check") {
      const fixture = fixtureResponse;
      await new Promise(resolve => setTimeout(resolve, 350));
      if (fixture === "error") return route.fulfill({ status: 409, json: { error: "Синтетическая ошибка диагностики" } });
      return route.fulfill({ json: fixture });
    }
    if (req.operation === "qemu-ip-intelligence-check") {
      if (ipIntelResponse === "error") return route.fulfill({ status: 409, json: { error: "Синтетическая ошибка IP" } });
      return route.fulfill({ json: ipIntelResponse });
    }
    if (req.operation === "qemu-network-check") return route.fulfill({ json: { status: "offline" } });
    if (req.operation === "netro-cache-prepare") return route.fulfill({ json: { state: "verified-cache", component: "netro", version: "5.0.1", arch: "aarch64", installed: false } });
    return route.fulfill({ json: req.operation === "catalog" ? catalog : replies[req.operation] || {} });
  });
  const button = name => page.getByRole("button", { name, exact: true });
  const checks = () => calls.filter(req => req.operation === "qemu-environment-check");
  const ipIntelCalls = () => calls.filter(req => req.operation === "qemu-ip-intelligence-check");
  const checkButton = button("Проверить сеть");
  const panel = page.getByRole("region", { name: "Диагностика окружения" });
  const technicalRing=panel.locator(".environment-ring-button").first();
  const externalRing=panel.locator(".environment-ipnet-button");
  const technicalDetails=panel.locator('[data-motion-key="technical"]');
  const externalDetails=panel.locator('[data-motion-key="ipnet"]');
  const openDetails=async()=>{
    await technicalRing.waitFor();
    if (!(await technicalDetails.isVisible())) await technicalRing.click();
    assert.equal(await externalDetails.isVisible(),false,"technical expansion excludes external details");
    assert.equal(await panel.locator('[data-motion-key="summary"]').isVisible(),false,"technical details replace summary");
  };
  const openExternalDetails=async()=>{
    await externalRing.waitFor();
    if (!(await externalDetails.isVisible())) await externalRing.click();
    assert.equal(await technicalDetails.isVisible(),false,"external expansion excludes technical details");
    assert.equal(await panel.locator('[data-motion-key="summary"]').isVisible(),false,"external details replace summary");
    for(const category of await externalDetails.locator("details.environment-evidence-category").all()){
      if(!(await category.evaluate(el=>el.open)))await category.locator("summary").click();
    }
  };

  await page.goto(origin + "/#owner=" + owner);
  await button("Виртуальные машины").click();
  await checkButton.waitFor();
  assert.equal(await page.locator(".vm-card-heading .vm-diagnostic-button").count(),1,"diagnosis icon sits in VM header");
  assert.equal(await page.locator(".vm-card-heading .vm-diagnostic-button").innerText(),"","header control is icon-only");
  assert.equal(checks().length, 0, "diagnostics require explicit click");
  assert.equal(await panel.count(), 0, "no invented score before first check");
  await checkButton.click();
  const confirmation=page.getByText("Запустить диагностику?",{exact:false});
  await confirmation.waitFor();
  assert.equal(checks().length,0,"no network diagnostic before confirmation");
  await button("Отмена").click();
  assert.equal(checks().length,0,"cancelled first diagnostic sends no request");
  await checkButton.click();
  await confirmation.waitFor();
  await button("Подтвердить").click();
  await panel.waitFor();
  const rerun=async()=>{
    await button("Повторить проверку").click();
    await confirmation.waitFor();
    await button("Подтвердить").click();
  };
  await panel.getByText("Environment Check", { exact: true }).waitFor();
  const diagnosticFrame=page.locator(".vm-environment-motion");
  assert.equal(await diagnosticFrame.getAttribute("data-open"),"true");
  const loadingHeight=await diagnosticFrame.evaluate(el=>parseFloat(el.style.height));
  assert(loadingHeight>0,"diagnostic height has an explicit target");

  assert.equal(await panel.locator("footer").count(),0,"no report footer");
  assert.equal(await panel.locator(".environment-report-header .environment-header-action").count(),2,"header controls only");
  assert.equal(await button("Повторить проверку").innerText(),"","refresh is icon-only");
  assert.equal(await button("Скрыть отчёт").innerText(),"","hide is icon-only");
  await panel.locator(".environment-score").filter({ hasText: /^63$/ }).waitFor();
  await panel.getByText("Проверено 4 из 5", { exact: false }).first().waitFor();
  await panel.locator(".environment-ipnet-score").filter({hasText:/^—$/}).waitFor();
  assert.equal(await panel.locator(".environment-score-rings .environment-ring-button").count(),2,"two independent rings");
  assert.equal(await panel.locator(".environment-ring-track").count(),2);
  assert.equal(await panel.locator(".environment-ring-track").first().getAttribute("d"),"M 15.84 68.16 A 37 37 0 1 1 68.16 68.16","open-bottom arc");
  assert.equal(await technicalDetails.isVisible(),false,"technical details initially collapsed");
  assert.equal(await externalDetails.isVisible(),false,"external details initially collapsed");
  assert.equal(await panel.getByText("Оценка отражает только выполненные технические проверки", {exact:false}).count(),0,"removed summary note");
  await externalRing.click();
  await externalDetails.getByText("В режиме без интернета внешний запрос не выполнялся.").waitFor();
  await externalRing.click();
  assert.equal(await externalDetails.isVisible(),false,"repeat click collapses external details");
  await panel.getByRole("alert").filter({ hasText: "Ошибка сетевой изоляции" }).first().waitFor();
  const summary=panel.locator('[data-motion-key="summary"] .environment-summary-list');
  assert.equal(await summary.getByText("Корневые сертификаты читаются и разбираются",{exact:true}).count(),0,"certificate details stay in technical report");
  assert.equal(await summary.getByText("Прямой выход ограничен конфигурацией QEMU",{exact:true}).count(),0,"failed isolation cannot appear as confirmed");
  assert.equal(await summary.getByText("Прокси работает",{exact:true}).count(),0,"non-applicable proxy cannot display a tick");
  await summary.getByText("Часы тестовой VM",{exact:true}).waitFor();

  assert.deepEqual(checks(), [{ operation: "qemu-environment-check", name: vm.name }], "name-only owner diagnostic request");
  assert.equal(await button("Проверить IP").count(), 0, "offline report has no optional IP panel");
  assert.equal(ipIntelCalls().length, 0, "offline report never requested optional IP sources");

  if (process.env.RELYRA_QA_SCREENSHOT_DIR) {
    await panel.screenshot({ path: join(process.env.RELYRA_QA_SCREENSHOT_DIR, "report-summary-dark.png"), animations: "disabled" });
  }

  // Missing and failed results remain visible: no false positive isolation,
  // no invented score for categories whose checks were not performed.
  await openDetails();
  for (const title of ["Качество прокси", "Внешний IP", "Сеть", "Сетевая изоляция", "Окружение VM"])
    await panel.getByText(title, { exact: true }).first().waitFor();
  assert.equal(await panel.locator(".environment-categories details").count(), 5, "only supported diagnostic categories");
  assert.equal(await panel.getByText("Харнессы и зависимости", { exact: true }).count(), 0);
  for (const detail of await panel.locator(".environment-categories details").all()) {
    if (!(await detail.evaluate(el => el.open))) await detail.locator("summary").click();
  }
  await technicalDetails.getByText("Проблема изоляции в синтетическом примере.", { exact: false }).first().waitFor();
  await technicalDetails.getByText("Тест недоступен, не считаем успешным.", { exact: false }).first().waitFor();
  await technicalDetails.getByText("Не проверено", { exact: false }).first().waitFor();
  await technicalDetails.getByText("Не применимо", { exact: false }).first().waitFor();

  if (process.env.RELYRA_QA_SCREENSHOT_DIR) {
    await panel.screenshot({ path: join(process.env.RELYRA_QA_SCREENSHOT_DIR, "report-details-dark.png"), animations: "disabled" });
  }

  // Preparing an optional diagnostic tool is separately explicit; dismissing
  // the disclosure cannot trigger a request, and success never rechecks VM.
  const prepareCalls = () => calls.filter(req => req.operation === "netro-cache-prepare");
  const prepare = button("Подготовить netRo");
  await prepare.waitFor();
  assert.equal(prepareCalls().length, 0, "no automatic netRo preparation");
  await prepare.click();
  await page.getByText("Подготовить netRo? Runtime скачает", { exact: false }).waitFor();
  await button("Отмена").click();
  assert.equal(prepareCalls().length, 0, "cancelled popconfirm requests nothing");
  await prepare.click();
  await button("Подтвердить").click();
  await panel.getByText("netRo подготовлен. Повторите проверку.", { exact: true }).waitFor();
  assert.deepEqual(prepareCalls(), [{ operation: "netro-cache-prepare", name: "" }]);
  assert.equal(checks().length, 1, "netRo preparation does not trigger a new diagnostic");

  await button("Скрыть отчёт").click();
  await panel.waitFor({ state: "hidden" });
  assert.equal(await diagnosticFrame.getAttribute("data-open"),"false");
  assert.equal(await diagnosticFrame.evaluate(el=>el.inert),true);
  assert.equal(await diagnosticFrame.evaluate(el=>el.style.height),"0px");

  await button("Показать отчёт").click();
  await panel.waitFor();
  assert.equal(checks().length, 1, "showing cached report does not redo checks");

  // A read with all unknown rows has no technical score. Score/coverage
  // are not fabricated from previous results.
  fixtureResponse = report(rows.map(r => ({ ...r, status: r.status === "na" ? "na" : "unknown" })));
  await button("Повторить проверку").click();
  await confirmation.waitFor();
  await button("Отмена").click();
  assert.equal(checks().length,1,"cancelled repeat sends no diagnostic");
  await rerun();
  await panel.locator(".environment-score").filter({ hasText: /^—$/ }).waitFor();
  await panel.getByText("Проверено 0 из 5", { exact: false }).first().waitFor();
  assert.equal(checks().length, 2);

  const proxyRows = rows.map(r => ["proxy_https", "external_ipv4"].includes(r.id) ? { ...r, status: "pass", value: r.id==="external_ipv4"?"203.0.113.42":"Подтверждённый синтетический ответ" } : r);
  proxyRows.push(row("external_ipv6","external_ip","Внешний IPv6","na","Не наблюдался","IPv6 не наблюдался.","external"));
  fixtureResponse = report(proxyRows, "proxy","not_observed",ipnetSample);
  await rerun();
  await panel.locator(".environment-score").filter({ hasText: /^75$/ }).waitFor();
  await panel.locator(".environment-ipnet-score").filter({hasText:/^100$/}).waitFor();
  assert.equal(await panel.locator(".environment-ipnet-button .environment-ring-progress").getAttribute("stroke-dasharray"),"100 100","full arc still has bottom gap");
  await panel.getByText("Общий балл · IPv4",{exact:true}).waitFor();
  await summary.getByText("Прокси работает",{exact:true}).waitFor();
  const facts=panel.getByRole("region",{name:"Фактические данные окружения"});
  await facts.getByText("Внешний IPv4",{exact:true}).waitFor();
  await facts.getByText("203.0.113.42",{exact:true}).waitFor();
  assert.equal(await summary.getByText("Внешний IPv6 подтверждён",{exact:true}).count(),0,"absent IPv6 cannot display a tick");

  await summary.getByText("IPv6 не обнаружен; внешние проверки IPv6 не учитываются.",{exact:true}).waitFor();
  assert.equal(await panel.getByText("Не применимо: 1",{exact:true}).count(),0,"unobserved IPv6 is neutral not a skipped warning");
  assert.equal(await technicalDetails.isVisible(),false,"proxy technical details initially collapsed");
  assert.equal(await externalDetails.isVisible(),false,"proxy external details initially collapsed");
  if(process.env.RELYRA_QA_SCREENSHOT_DIR) await panel.screenshot({path:join(process.env.RELYRA_QA_SCREENSHOT_DIR,"report-two-rings-dark.png"),animations:"disabled"});
  await openDetails();
  await openExternalDetails();
  const ipnetPanel=externalDetails.locator('[aria-label="Сведения ipnet.coffee"]');
  await ipnetPanel.getByText("Fixture Country · AS64500 · Fixture ISP",{exact:true}).waitFor();
  assert.equal(await ipnetPanel.getByText("ipnet.coffee IPv6",{exact:true}).count(),0,"unobserved family omitted in vendor details");
  const ipIntelPanel = externalDetails.locator('[aria-label="Дополнительная проверка IPGuardian"]');
  await ipIntelPanel.getByText("Fixture list", { exact: true }).waitFor();
  assert.equal(await ipIntelPanel.getByText("Fixture Country · AS64500 · Fixture ISP", { exact: true }).count(),0,"IPGuardian does not repeat ipnet metadata");
  await ipIntelPanel.getByText("Не применимо", { exact: true }).first().waitFor();
  assert.equal(await page.getByText("UNSAFE_UNSUPPORTED_FIELD", { exact: true }).count(), 0, "extra provider fields are not rendered");
  assert.deepEqual(ipIntelCalls(), [{ operation: "qemu-ip-intelligence-check", name: vm.name }],"IPGuardian starts automatically without another question");
  await panel.locator(".environment-score").filter({ hasText: /^75$/ }).waitFor();
  if (process.env.RELYRA_QA_SCREENSHOT_DIR) {
    await panel.screenshot({ path: join(process.env.RELYRA_QA_SCREENSHOT_DIR, "report-ip-sources-dark.png"), animations: "disabled" });
  }
  assert.equal(await button("Повторить проверку IP").count(),0,"single diagnostic refresh action");
  ipIntelResponse = "error";
  await rerun();
  await panel.locator(".environment-ipnet-score").filter({hasText:/^100$/}).waitFor();
  await openExternalDetails();
  await ipIntelPanel.getByRole("alert").filter({ hasText: "Проверка IP не удалась" }).waitFor();
  assert.equal(ipIntelCalls().length, 2);
  await panel.locator(".environment-ipnet-score").filter({hasText:/^100$/}).waitFor();
  assert.equal(await ipIntelPanel.getByText("Fixture list", { exact: true }).count(), 0, "failed retry clears previous metadata");
  await panel.locator(".environment-score").filter({ hasText: /^75$/ }).waitFor();
  ipIntelResponse=ipIntelSample;
  await rerun();
  await panel.locator(".environment-ipnet-score").filter({hasText:/^100$/}).waitFor();
  await openExternalDetails();
  await ipIntelPanel.getByText("Fixture list",{exact:true}).waitFor();
  assert.equal(ipIntelCalls().length, 3, "new diagnostic automatically runs IPGuardian again");
  assert.equal(await ipIntelPanel.getByRole("alert").count(), 0);
  await button("Скрыть отчёт").click();
  await button("Показать отчёт").click();
  await openExternalDetails();
  await ipIntelPanel.getByText("Fixture list",{exact:true}).waitFor();
  assert.equal(ipIntelCalls().length,3,"cached report reopens without another external lookup");

  fixtureResponse = "error";
  await rerun();
  await page.getByRole("alert").filter({ hasText: "Проверка не удалась" }).first().waitFor();
  assert.equal(checks().length, 6);

  Object.assign(vm, { state: "Stopped", ready: false });
  await button("Проекты").click();
  await button("Виртуальные машины").click();
  assert.equal(await checkButton.count(), 0, "stopped VM cannot start diagnostic");
  assert.equal(checks().length, 6);

  // The installed older runtime may not advertise this capability; preserve
  // its legacy connectivity check rather than invoking an unknown mutation.
  Object.assign(vm, { state: "Running", ready: true });
  delete catalog.qemu.capabilities.vm_environment_check;
  await button("Проекты").click();
  await button("Виртуальные машины").click();
  await checkButton.click();
  await page.getByText("Без интернета", { exact: true }).first().waitFor();
  assert.equal(calls.filter(req => req.operation === "qemu-network-check").length, 1);
  assert.equal(checks().length, 6);

  assert.deepEqual(errors, [], "no client errors");
  assert.deepEqual(outbound, [], "browser never performs third-party probes");
  console.log("PASS environment report: explicit check, technical score and coverage, missing/failing results, hide/show, confirmed optional netRo prepare, two rings, neutral IPv6, collapsed details, first-use confirmation and automatic IPGuardian, refresh/error and old fallback");
} finally {
  await browser?.close();
  server.close();
}
