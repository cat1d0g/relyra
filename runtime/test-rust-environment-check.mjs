import { spawn, execFileSync } from "node:child_process";
import fs from "node:fs";
import { once } from "node:events";
import { createInterface } from "node:readline";
import assert from "node:assert/strict";
import { setTimeout as delay } from "node:timers/promises";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { createServer, connect } from "node:net";
import { createServer as tlsServer } from "node:tls";

// Opt-in integration test of a sealed distribution and official pinned ARM64
// base. No installed owner state, proxy credentials, provider accounts,
// mounts or live production networking. The optional proxy is synthetic and
// loopback-only. The cached image is only read/cloned.
const [dist, image, ...options] = process.argv.slice(2);
const proxyProof = options[0] === "--proxy";
if (proxyProof) options.shift();
const netroProof = options[0] === "--netro";
const [, importer, archive] = options;
assert(process.platform === "darwin" && process.arch === "arm64", "ARM64 macOS fixture required");
assert(dist && image && (options.length === 0 || (netroProof && options.length === 3 && importer && archive)), "usage: node test-rust-environment-check.mjs <sealed dist> <pinned base image> [--proxy] [--netro <importer-binary> <official-arm64-archive>]");
const leaf = "ubuntu-24.04-minimal-cloudimg-arm64-20261211.img";
assert(basename(image) === leaf && fs.lstatSync(image).isFile());
const base = fs.mkdtempSync(join(fs.realpathSync(tmpdir()), "relyra-environment-check-proof-"));
const home = join(base, "home"), state = join(base, "state"), name = "lyra-qemu-environmentproof";
for (const path of [home, state]) fs.mkdirSync(path, { mode: 0o700 });
let child, done, api;
let success = false;
async function launch() {
  child = spawn(fs.realpathSync(dist) + "/Lyra.sh", ["0"], {
    env: { HOME: home, LYRA_RUST_STATE: state, TMPDIR: base, PATH: "/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin" },
    stdio: ["ignore", "pipe", "inherit"],
  });
  done = once(child, "exit");
  const lines = createInterface({ input: child.stdout });
  const line = await Promise.race([once(lines, "line").then(x => x[0]), done.then(() => ""), delay(20000, "", { ref: false })]);
  const match = /^Lyra Runtime: (http:\/\/127\.0\.0\.1:\d+)#owner=([0-9a-f]{64})$/.exec(line);
  assert(match, "private fixture owner ready");
  const [, origin, owner] = match;
  const token = /name="lyra-token" content="([a-f0-9]{64})"/.exec(await (await fetch(origin)).text())?.[1];
  assert(token);
  api = async (operation, extra = {}, status = 200, headers = {}) => {
    const response = await fetch(origin + "/api/project", {
      method: "POST",
      headers: { Origin: origin, "Content-Type": "application/json", "X-Lyra-Token": token, "X-Lyra-Owner": owner, ...headers },
      body: JSON.stringify({ name: "", operation, ...extra }),
      signal: AbortSignal.timeout(180000),
    });
    const data = await response.json();
    if (Array.isArray(status)) assert(status.includes(response.status), operation + " " + response.status + " " + (data.error ?? ""));
    else assert.equal(response.status, status, operation + " " + response.status + " " + (data.error ?? ""));
    return data;
  };
  return { owner, token };
}
async function stopOwner() {
  if (!child) return;
  if (child.exitCode === null) child.kill("SIGTERM");
  const [code] = await done;
  assert.equal(code, 0, "private owner exit");
  assert(!fs.existsSync(state + "/.runtime-cleanup-required"));
  assert.deepEqual(fs.readdirSync(state + "/host-runtime"), []);
}
const resultStatuses = new Set(["pass", "warn", "fail", "unknown", "na"]);
const determinateStatuses = new Set(["pass", "warn", "fail"]);
const categories = ["proxy", "external_ip", "network", "isolation", "environment"];
const sources = new Set(["guest", "runtime", "external"]);

function validateReport(report, mode = "offline") {
  assert.deepEqual(Object.keys(report).sort(), ["version", "mode", "checks", "score", "coverage", "categories", "ipv6", "ipnet"].sort());
  assert.equal(report.version, 1);
  assert.equal(report.mode, mode);
  assert(["observed", "not_observed", "not_checked"].includes(report.ipv6));
  assert.deepEqual(Object.keys(report.ipnet).sort(), ["score", "family", "checks"].sort());
  assert(report.ipnet.score === null || (Number.isInteger(report.ipnet.score) && report.ipnet.score >= 0 && report.ipnet.score <= 100));
  assert([null, "IPv4", "IPv6"].includes(report.ipnet.family));
  assert((report.ipnet.score === null) === (report.ipnet.family === null), "source score absent iff no score family");
  assert(Array.isArray(report.ipnet.checks));
  const ipnetIds = new Set();
  for (const row of report.ipnet.checks) {
    assert.deepEqual(Object.keys(row).sort(), ["id", "category", "label", "status", "value", "detail", "source"].sort());
    assert.equal(row.category, "external_ip");
    assert.equal(row.source, "external");
    assert(["pass", "warn", "unknown", "na"].includes(row.status));
    assert(!ipnetIds.has(row.id)); ipnetIds.add(row.id);
    assert(!JSON.stringify(row).includes("SYNTHETIC_PROHIBITED_FIELD"), "unsupported provider verdict never returned");
    assert(!JSON.stringify(row).includes("SYNTHETIC_UNRELATED_METADATA"), "mismatched provider metadata never returned");
    if (mode === "offline") assert.equal(row.status,"na");
  }
  if (mode === "offline") {
    assert.equal(report.ipv6, "not_checked");
    assert.equal(report.ipnet.score, null);
    assert.equal(report.ipnet.family, null);
  }
  assert(Array.isArray(report.checks) && report.checks.length > 0, "offline report has measured checks");
  assert(Array.isArray(report.categories));
  const ids = new Set();
  for (const row of report.checks) {
    const fields = ["id", "category", "label", "status", "value", "detail", "source"];
    assert.deepEqual(Object.keys(row).sort(), fields.sort(), "only intended report row fields");
    for (const key of fields)
      assert.equal(typeof row[key], "string", "string row field " + key);
    assert(row.id.length > 0 && !ids.has(row.id), "unique check id");
    assert(!row.id.startsWith("ipnet_") && !row.id.startsWith("external_ipguardian_"), "source rows never counted in technical aggregate");
    ids.add(row.id);
    assert(categories.includes(row.category), "known category " + row.category);
    assert(resultStatuses.has(row.status), "known check status");
    assert(sources.has(row.source), "known evidence source");
    assert(row.label.length > 0, "check label");
    assert(row.value.length < 4096 && row.detail.length < 4096, "bounded output");
    if (mode === "offline" && (row.source === "external" || row.category === "external_ip")) {
      assert(["na", "unknown"].includes(row.status), "offline report must not claim external probes were performed");
    }
    assert(!row.value.includes(base) && !row.detail.includes(base), "host fixture path exposed");
  }
  assert(report.checks.some(r => r.category === "environment" && r.source === "guest" && determinateStatuses.has(r.status)),
    "real guest environment evidence present");
  assert(report.checks.some(r => r.category === "isolation"), "isolation result visible");
  assert.equal(report.checks.find(r=>r.id==="guest_isolation_probe")?.status,"pass","restricted disposable guest cannot reach one-shot host TCP listener");
  if (mode === "offline") {
    for (const id of ["external_country", "external_reputation"]) {
      const row = report.checks.find(r => r.id === id);
      assert.equal(row?.status, "na", `${id} must be inapplicable offline`);
      assert.equal(row?.source, "external");
    }
  }
  function scoreAndCoverage(obj, rows) {
    const checked = rows.filter(r => determinateStatuses.has(r.status)).length;
    const total = rows.filter(r => r.status !== "na").length;
    assert.equal(obj.checked, checked, "determinate row count");
    assert.equal(obj.total, total, "applicable row count; unknown remains in denominator");
    if (checked === 0) assert.equal(obj.score, null, "no score without measured checks");
    else {
      assert.equal(typeof obj.score, "number");
      const points = rows.reduce((sum, row) => sum + (row.status === "pass" ? 100 : row.status === "warn" ? 50 : 0), 0);
      assert.equal(obj.score, Math.round(points / checked), "technical score uses only determinate rows");
      if (rows.some(r => r.status === "fail")) assert(obj.score < 100, "failed check cannot yield perfect score");
    }
  }
  assert(report.coverage && typeof report.coverage === "object");
  assert.deepEqual(Object.keys(report.coverage).sort(), ["checked", "total"]);
  assert.deepEqual(report.categories.map(item => item.id), categories, "fixed five category summaries");
  scoreAndCoverage({ ...report.coverage, score: report.score }, report.checks);
  const seenCategories = new Set();
  for (const category of report.categories) {
    assert.deepEqual(Object.keys(category).sort(), ["id", "score", "checked", "total"].sort());
    assert(categories.includes(category.id) && !seenCategories.has(category.id), "known unique category summary");
    seenCategories.add(category.id);
    scoreAndCoverage(category, report.checks.filter(row => row.category === category.id));
  }
  for (const row of report.checks) assert(seenCategories.has(row.category), "every measured category summarized");
}

function validateOptionalReport(report, mode = "proxy") {
  assert.deepEqual(Object.keys(report).sort(), ["version", "mode", "checks"].sort(), "optional sources have no score, coverage or provider verdict fields");
  assert.equal(report.version, 1);
  assert.equal(report.mode, mode);
  assert(Array.isArray(report.checks));
  const ids = new Set();
  for (const row of report.checks) {
    assert.deepEqual(Object.keys(row).sort(), ["id", "category", "label", "status", "value", "detail", "source"].sort());
    assert.equal(row.category, "external_ip");
    assert.equal(row.source, "external");
    assert(["pass", "warn", "unknown", "na"].includes(row.status));
    assert(!ids.has(row.id)); ids.add(row.id);
    if (mode === "offline") assert.equal(row.status, "na");
    assert(!JSON.stringify(row).includes("SYNTHETIC_PROHIBITED_FIELD"), "unsupported provider verdict never returned");
    assert(!JSON.stringify(row).includes("SYNTHETIC_UNRELATED_METADATA"), "mismatched provider metadata never returned");
    assert(!JSON.stringify(row).includes(base), "host fixture path never returned");
  }
  if (mode === "offline") assert.deepEqual(report.checks, []);
}

async function waitFor(fn, timeout = 20000, message = "fixture deadline") {
  const end = Date.now() + timeout;
  do {
    const value = await fn();
    if (value) return value;
    await delay(500);
  } while (Date.now() < end);
  throw Error(message);
}
async function sshReady() {
  await waitFor(async () => (await api("qemu-ssh-info", { name, verify: true })).local_ssh?.state === "ready", 180000, "fixture SSH not ready");
}
async function installTestCa(certFile) {
  // The trust root is created locally solely for this private fixture,
  // installed on its disposable guest image, never on a real VM or Mac.
  const opened = await api("qemu-ssh-terminal-open", { name });
  const terminal = opened.terminal;
  let cursor = 0, output = "";
  const read = async () => {
    const reply = await api("qemu-console-output", { name, terminal, cursor });
    cursor = reply.cursor;
    output = (output + Buffer.from(reply.output, "base64").toString()).slice(-8192);
  };
  try {
    await waitFor(async () => { await read(); return /ubuntu@[^\r\n]*[$#]/.test(output); }, 20000, "fixture guest shell unavailable");
    const ca = fs.readFileSync(certFile).toString("base64");
    const command = "printf '%s' '" + ca + "' | base64 -d | sudo tee /usr/local/share/ca-certificates/relyra-environment-fixture.crt >/dev/null; sudo update-ca-certificates >/dev/null 2>&1 && printf '\\nENV_FIXTURE_CA_%s\\n' OK";
    // Existing console gate limits one request to 2048 characters. Send
    // bounded chunks while preserving one guest terminal input line.
    assert(command.length < 3500, "fixture CA command fits one guest shell line");
    for (let i = 0; i < command.length; i += 900)
      await api("qemu-console-input", { name, terminal, text: command.slice(i, i + 900) });
    await api("qemu-console-input", { name, terminal, text: "\r" });
    await waitFor(async () => { await read(); return output.includes("ENV_FIXTURE_CA_OK"); }, 90000, "fixture CA installation was not confirmed");
  } finally { await api("qemu-ssh-terminal-close", { name, terminal }); }
}
async function verifyProxyFixture() {
  // No request from the fixture goes to real ipify, RIPEstat, ipwho.is, ipnet.coffee or IPGuardian. The fake
  // CONNECT server always forwards to a local TLS listener, never to the
  // requested destination. Public-address-shaped strings are synthetic
  // response values only; no connection to those addresses is performed.
  const addresses = { "api.ipify.org": "8.8.8.8", "api6.ipify.org": "2606:4700:4700::1111" };
  const names = new Set([...Object.keys(addresses), "stat.ripe.net", "ipwho.is", "ipnet.coffee", "ipguardian.net"]);
  const openssl = join(base, "environment-fixture-openssl.cnf");
  const cert = join(base, "environment-fixture-cert.pem"), key = join(base, "environment-fixture-key.pem");
  fs.writeFileSync(openssl, "[req]\nprompt=no\ndistinguished_name=dn\nx509_extensions=ext\n[dn]\nCN=api.ipify.org\n[ext]\nsubjectAltName=DNS:api.ipify.org,DNS:api6.ipify.org,DNS:stat.ripe.net,DNS:ipwho.is,DNS:ipnet.coffee,DNS:ipguardian.net\nbasicConstraints=critical,CA:TRUE\nkeyUsage=critical,digitalSignature,keyEncipherment,keyCertSign\nextendedKeyUsage=serverAuth\n");
  execFileSync("/usr/bin/openssl", ["req", "-new", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1", "-config", openssl, "-keyout", key, "-out", cert], { stdio: "ignore" });
  const sockets = new Set(), targets = [], requests = [], rejectedTargets = [];
  let badV6 = false, badV4 = false, geoMode = "valid", reputationMode = "listed", optionalMode = "valid", ipnetMode = "valid";
  function track(socket) {
    sockets.add(socket);
    socket.on("close", () => sockets.delete(socket));
    socket.on("error", () => {});
  }
  const https = tlsServer({ key: fs.readFileSync(key), cert: fs.readFileSync(cert) }, socket => {
    track(socket);
    let text = "", done = false;
    socket.on("data", data => {
      if (done) return;
      text += data.toString();
      if (text.length > 8192) { socket.destroy(); return; }
      const headerEnd = text.indexOf("\r\n\r\n");
      if (headerEnd < 0) return;
      const header = text.slice(0, headerEnd);
      const length = Number(/\r\nContent-Length: (\d+)\r?$/im.exec(header)?.[1] || 0);
      if (!Number.isSafeInteger(length) || length < 0 || length > 1024) { socket.destroy(); return; }
      const body = text.slice(headerEnd + 4);
      if (Buffer.byteLength(body) < length) return;
      done = true;
      const match = /^(GET|POST) ([^ ]+) HTTP\/1\.[01]\r\n/.exec(text);
      const host = socket.servername;
      if (!match || !names.has(host) || (host === "ipguardian.net" ? match[1] !== "POST" : match[1] !== "GET")) { socket.destroy(); return; }
      const [, method, path] = match;
      let payload, status = "200 OK";
      if (Object.hasOwn(addresses, host) && path === "/") {
        payload = ((badV6 && host === "api6.ipify.org") || (badV4 && host === "api.ipify.org")) ? "not-an-address" : addresses[host];
      } else if (host === "stat.ripe.net") {
        const url = new URL(path, "https://stat.ripe.net");
        const address = url.searchParams.get("resource");
        if (url.pathname === "/data/network-info/data.json" && Object.values(addresses).includes(address)) {
          payload = JSON.stringify({ status: "ok", status_code: 200, data: { asns: [address.includes(":") ? "13335" : "15169"], prefix: address.includes(":") ? "2606:4700:4700::/48" : "8.8.8.0/24" } });
        } else if (url.pathname === "/data/dns-blocklists/data.json" && Object.values(addresses).includes(address) && [...url.searchParams].length === 1) {
          const resource = reputationMode === "malformed" ? (address.includes(":") ? addresses["api.ipify.org"] : addresses["api6.ipify.org"]) : address;
          const listStatus = reputationMode === "negative" || (reputationMode === "listed" && address.includes(":")) ? "notlisted" : "listed";
          if (reputationMode === "unavailable") {
            status = "503 Service Unavailable";
            payload = JSON.stringify({ status: "error", status_code: 503 });
          } else {
            payload = JSON.stringify({ status: "ok", status_code: 200, data: {
              parameters: { resource }, pending_results: reputationMode === "partial",
              blocklists: { sbl: { name: "SBL", operator: "SPAMHAUS", url: "https://www.spamhaus.org" } },
              data: reputationMode === "partial" ? {} : { sbl: { status: listStatus, query_time: "2027-01-02T08:30:00Z" } },
            } });
          }
        }
      }
      if (host === "ipwho.is") {
        const url = new URL(path, "https://ipwho.is");
        const address = decodeURIComponent(url.pathname.slice(1));
        if (Object.values(addresses).includes(address) && url.searchParams.get("fields") === "ip,success,country,country_code" && url.searchParams.get("lang") === "ru" && [...url.searchParams].length === 2) {
          switch (geoMode) {
            case "valid":
              payload = JSON.stringify({ ip: address, success: true, country: "США", country_code: "US" });
              break;
            case "partial":
              payload = JSON.stringify(address.includes(":") ? { ip: address, success: false } : { ip: address, success: true, country: "США", country_code: "US" });
              break;
            case "negative":
              payload = JSON.stringify({ ip: address, success: false });
              break;
            case "malformed":
              payload = JSON.stringify({ ip: address.includes(":") ? addresses["api.ipify.org"] : addresses["api6.ipify.org"], success: true, country: "SYNTHETIC_UNRELATED", country_code: "ZZ" });
              break;
            case "unavailable":
              status = "503 Service Unavailable";
              payload = JSON.stringify({ success: false });
              break;
          }
        }
      }
      if (host === "ipnet.coffee") {
        const url = new URL(path, "https://ipnet.coffee");
        const address = decodeURIComponent(url.pathname.slice("/api/v1/ip/".length));
        if (url.pathname.startsWith("/api/v1/ip/") && Object.values(addresses).includes(address) && !url.search) {
          const asn = address.includes(":") ? "AS13335" : "AS15169";
          const good = { ip: address, location: { country: "United States", country_code: "US" },
            network: { asn, isp: "Fixture ISP" }, registry: { country: "US", holder: "Fixture Holder", net_name: "FIXTURE", operator: { asn, name: "Fixture Operator", country: "US" } },
            sources: 2, data_complete: true, missing: [], data_as_of: null, checked_at: new Date().toISOString(), score: address.includes(":") ? 73 : 42, risk: "SYNTHETIC_PROHIBITED_FIELD" };
          if (ipnetMode === "unavailable") { status = "503 Service Unavailable"; payload = "{}"; }
          else if (ipnetMode === "wrong_ip" || (ipnetMode === "partial" && !address.includes(":"))) payload = JSON.stringify({ ...good, ip: address.includes(":") ? addresses["api.ipify.org"] : addresses["api6.ipify.org"], network: { asn, isp: "SYNTHETIC_UNRELATED_METADATA" } });
          else if (ipnetMode === "malformed") payload = "{invalid-json";
          else if (ipnetMode === "incomplete") payload = JSON.stringify({ ...good, degraded: true, data_complete: false, missing: ["network"] });
          else payload = JSON.stringify(good);
        }
      }
      if (host === "ipguardian.net" && path === "/api/check" && /\r\nContent-Type:\s*application\/json(?:;[^\r\n]*)?$/im.test(header) && body === JSON.stringify(addresses["api.ipify.org"])) {
        const good = { success: true, timestamp: new Date().toISOString(), count: 1, results: { ip: addresses["api.ipify.org"], found: true, sources: [{ type: "direct", filename: "fixture.txt", category: "abuse", maintainer: "Fixture Maintainer" }] }, risk: "SYNTHETIC_PROHIBITED_FIELD" };
        if (optionalMode === "unavailable") { status = "503 Service Unavailable"; payload = "{}"; }
        else if (optionalMode === "wrong_ip") payload = JSON.stringify({ ...good, results: { ...good.results, ip: "8.8.4.4" } });
        else if (optionalMode === "malformed") payload = "{invalid-json";
        else if (["negative", "incomplete"].includes(optionalMode)) payload = JSON.stringify({ ...good, results: { ...good.results, found: false, sources: [] } });
        else payload = JSON.stringify(good);
      }
      if (typeof payload !== "string") {
        socket.end("HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return;
      }
      requests.push({ host, path, method, body });
      const type = ["stat.ripe.net", "ipwho.is", "ipnet.coffee", "ipguardian.net"].includes(host) ? "application/json" : "text/plain";
      socket.end("HTTP/1.1 " + status + "\r\nContent-Type: " + type + "\r\nContent-Length: " + Buffer.byteLength(payload) + "\r\nConnection: close\r\n\r\n" + payload);
    });
  });
  https.on("tlsClientError", () => {});
  https.listen(0, "127.0.0.1");
  await once(https, "listening");
  const proxy = createServer(socket => {
    track(socket);
    let head = Buffer.alloc(0);
    const read = data => {
      head = Buffer.concat([head, data]);
      if (head.length > 8192) { socket.destroy(); return; }
      const end = head.indexOf("\r\n\r\n");
      if (end < 0) return;
      socket.off("data", read);
      const match = /^CONNECT ([A-Za-z0-9.-]+):443 HTTP\/1\.[01]\r\n/.exec(head.toString());
      if (!match || !names.has(match[1])) {
        rejectedTargets.push(match?.[1] ?? "invalid CONNECT");
        socket.end("HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return;
      }
      targets.push(match[1]);
      const upstream = connect(https.address().port, "127.0.0.1", () => {
        socket.write("HTTP/1.1 200 Connection established\r\n\r\n");
        if (head.length > end + 4) upstream.write(head.subarray(end + 4));
        socket.pipe(upstream); upstream.pipe(socket);
      });
      track(upstream);
      socket.on("close", () => upstream.destroy());
    };
    socket.on("data", read);
  });
  proxy.listen(0, "127.0.0.1");
  await once(proxy, "listening");
  try {
    await api("qemu-network-save", { name, route: { protocol: "http", proxy_host: "127.0.0.1", proxy_port: proxy.address().port, policy: "upstream" } });
    await api("qemu-action", { name, action: "start" });
    await sshReady();
    await installTestCa(cert);
    const status = async () => (await api("qemu-catalog")).vms.find(vm => vm.name === name);
    await waitFor(async () => (await status()).approved_proxy?.status === "listening", 30000, "fixture proxy not listening");
    const proxyReport = await api("qemu-environment-check", { name });
    validateReport(proxyReport, "proxy");
    const v4 = proxyReport.checks.find(r => r.id === "external_ipv4");
    const v6 = proxyReport.checks.find(r => r.id === "external_ipv6");
    assert.equal(v4?.status, "pass");
    assert.equal(v4?.value, addresses["api.ipify.org"]);
    assert.equal(v6?.status, "pass");
    assert.equal(v6?.value, addresses["api6.ipify.org"]);
    assert.equal(proxyReport.ipv6,"observed");
    assert.equal(proxyReport.ipnet.score,42,"IPv4 source score chosen without averaging");
    assert.equal(proxyReport.ipnet.family,"IPv4");
    for (const id of ["ipnet_ipv4","ipnet_ipv6"]) {
      const row = proxyReport.ipnet.checks.find(r=>r.id===id);
      assert.equal(row?.status,"pass");
      assert(row?.value.includes("Fixture ISP"));
    }
    assert.deepEqual(requests.filter(r=>r.host==="ipnet.coffee").map(({method,path,body})=>({method,path,body})).sort((a,b)=>a.path.localeCompare(b.path)), Object.values(addresses).map(ip=>({method:"GET",path:"/api/v1/ip/"+ip,body:""})).sort((a,b)=>a.path.localeCompare(b.path)), "normal check fetches only exact observed addresses, no scenario params");
    assert(!targets.includes("ipguardian.net"),"normal check never calls manual IPGuardian");
    assert.equal(proxyReport.checks.find(r => r.id === "proxy_https")?.status, "pass");
    assert(targets.includes("api.ipify.org") && targets.includes("api6.ipify.org"), "both approved CONNECT targets observed locally");
    assert(requests.some(r => r.host === "api.ipify.org") && requests.some(r => r.host === "api6.ipify.org"), "both synthetic TLS replies used");
    const asn = proxyReport.checks.find(r => r.id === "external_asn");
    assert.equal(asn?.status, "pass", "ASN metadata obtained through proxied synthetic fixture");
    assert(requests.some(r => r.host === "stat.ripe.net"), "ASN request used the same local-only CONNECT proxy");
    const geo = proxyReport.checks.find(r => r.id === "external_country");
    assert.equal(geo?.status, "pass", "geo metadata obtained through proxied synthetic fixture");
    assert.equal(geo?.source, "external");
    assert(geo?.value.includes("США"));
    assert(requests.some(r => r.host === "ipwho.is" && r.path.startsWith("/8.8.8.8?")) && requests.some(r => r.host === "ipwho.is" && r.path.startsWith("/2606:4700:4700::1111?")), "geo queried both observed families");
    const rep = proxyReport.checks.find(r => r.id === "external_reputation");
    assert.equal(rep?.status, "warn", "confirmed public list hit must be factual warning");
    assert.equal(rep?.source, "external");
    assert([rep.value, rep.detail].join(" ").toUpperCase().includes("SBL"), "warning identifies the specific responding list");
    assert(rep.detail.includes("политике почтовых серверов"), "mail policy listing scope is explicit");
    assert(rep.detail.includes("не доказывает вредоносность"), "list hit is not proof of malware");
    assert(requests.some(r => r.host === "stat.ripe.net" && r.path.startsWith("/data/dns-blocklists/data.json?resource=8.8.8.8")), "public-list query follows observed IPv4");
    assert.deepEqual(rejectedTargets, [], "no unexpected external targets attempted");
    const stability = proxyReport.checks.find(r => r.id === "proxy_stability");
    assert.equal(stability?.status, "pass", "two successful short fixture requests observed");
    assert(requests.filter(r => r.host === "api.ipify.org").length >= 2);
    console.log("PASS synthetic proxy: both IP families, ASN, geo, repeated HTTPS, specific DNSBL listing warning");
    // A malformed IPv6 response must not be interpreted as measured success
    // or prove absence of real IPv6. No ASN lookup should follow an invalid IP.
    badV6 = true;
    const beforeInvalid = requests.length;
    const invalidReport = await api("qemu-environment-check", { name });
    validateReport(invalidReport, "proxy");
    assert.equal(invalidReport.checks.find(r => r.id === "external_ipv4")?.status, "pass");
    assert.equal(invalidReport.checks.find(r => r.id === "external_ipv6")?.status, "na");
    assert.equal(invalidReport.ipv6,"not_observed");
    assert.equal(invalidReport.ipnet.family,"IPv4");
    assert.equal(invalidReport.ipnet.score,42);
    assert.equal(invalidReport.ipnet.checks.find(r=>r.id==="ipnet_ipv6")?.status,"na");
    const freshRequests = requests.slice(beforeInvalid);
    assert(freshRequests.some(r => r.host === "api6.ipify.org"));
    assert(!freshRequests.some(r => r.host === "stat.ripe.net" && new URL(r.path, "https://stat.ripe.net").searchParams.get("resource") === addresses["api6.ipify.org"]), "no ASN lookup for invalid IPv6 observation");
    assert(!freshRequests.some(r => r.host === "ipwho.is" && r.path.startsWith("/2606:4700:4700::1111?")), "no geo lookup for invalid IPv6 observation");
    assert(!freshRequests.some(r => r.host === "ipnet.coffee" && decodeURIComponent(r.path).endsWith(addresses["api6.ipify.org"])), "no ipnet lookup for invalid IPv6 observation");
    assert.equal(invalidReport.checks.find(r => r.id === "external_country")?.status, "pass", "remaining validated IPv4 geo still passes");
    assert.deepEqual(rejectedTargets, [], "no unexpected external targets attempted during malformed response");
    console.log("PASS malformed IPv6: no downstream geo, routing or DNSBL lookup for unverified address");
    badV6 = false;
    for (const mode of ["negative", "malformed", "unavailable", "partial"]) {
      geoMode = mode;
      reputationMode = mode;
      const beforeGeo = requests.length;
      const failedGeo = await api("qemu-environment-check", { name });
      validateReport(failedGeo, "proxy");
      assert.equal(failedGeo.checks.find(r => r.id === "external_ipv4")?.status, "pass");
      assert.equal(failedGeo.checks.find(r => r.id === "external_ipv6")?.status, "pass");
      assert.equal(failedGeo.checks.find(r => r.id === "external_asn")?.status, "pass");
      assert.equal(failedGeo.checks.find(r => r.id === "external_country")?.status, "unknown", "geo must remain unknown for " + mode);
      assert(!JSON.stringify(failedGeo).includes("SYNTHETIC_UNRELATED"), "unrelated geo response must never appear as accepted evidence");
      const unknownRep = failedGeo.checks.find(r => r.id === "external_reputation");
      if (mode === "negative") {
        assert.equal(unknownRep?.status, "pass", "all observed families returned completed, factual notlisted results");
        assert.equal(unknownRep?.value, "Нет совпадений в 2 завершённых проверках");
        assert(unknownRep?.detail.includes("отсутствие совпадений не доказывает безопасность IP"), "completed no-match result never claims a clean or safe IP");
      } else {
        assert.equal(unknownRep?.status, "unknown", "malformed, pending or unavailable list evidence stays unknown: " + mode);
      }
      assert(requests.slice(beforeGeo).filter(r => r.host === "ipwho.is").length >= 2, "controlled geo response exercised: " + mode);
      const listRequests = requests.slice(beforeGeo).filter(r => r.host === "stat.ripe.net" && r.path.startsWith("/data/dns-blocklists/data.json?"));
      assert(listRequests.length >= 2 && listRequests.length <= (mode === "partial" ? 4 : 2), "each observed family queried once, pending may get one bounded retry: " + mode);
      for (const address of Object.values(addresses)) {
        assert(listRequests.filter(r => new URL(r.path, "https://stat.ripe.net").searchParams.get("resource") === address).length <= (mode === "partial" ? 2 : 1));
      }
      assert.deepEqual(rejectedTargets, [], "no unexpected external targets during failed geo");
      console.log("PASS synthetic geo and public list response:", mode);
    }
    // Main ipnet score is strictly a separate source projection. Errors do
    // not modify technical score/coverage and never trigger IPGuardian.
    geoMode="valid"; reputationMode="listed";
    for(const mode of ["wrong_ip","malformed","unavailable","incomplete"]) {
      ipnetMode=mode;
      const start=requests.length;
      const failed=await api("qemu-environment-check",{name});
      validateReport(failed,"proxy");
      assert.equal(failed.ipnet.score,null,"unverified vendor score stays null: "+mode);
      assert.equal(failed.ipnet.family,null);
      for(const id of ["ipnet_ipv4","ipnet_ipv6"]) assert.equal(failed.ipnet.checks.find(r=>r.id===id)?.status,"unknown");
      assert.equal(requests.slice(start).filter(r=>r.host==="ipnet.coffee").length,2,"only one request per observed family");
      assert(!requests.slice(start).some(r=>r.host==="ipguardian.net"));
      console.log("PASS ordinary ipnet source: "+mode);
    }
    ipnetMode="partial";
    const partialSource=await api("qemu-environment-check",{name});
    validateReport(partialSource,"proxy");
    assert.equal(partialSource.ipnet.score,73,"valid IPv6 source score used if IPv4 vendor data is unverified");
    assert.equal(partialSource.ipnet.family,"IPv6");
    assert.equal(partialSource.ipnet.checks.find(r=>r.id==="ipnet_ipv4")?.status,"unknown");
    ipnetMode="valid";
    badV4=true; badV6=false;
    const v6Start=requests.length;
    const v6Only=await api("qemu-environment-check",{name});
    validateReport(v6Only,"proxy");
    assert.equal(v6Only.ipv6,"observed");
    assert.equal(v6Only.ipnet.score,73);
    assert.equal(v6Only.ipnet.family,"IPv6");
    assert.equal(requests.slice(v6Start).filter(r=>r.host==="ipnet.coffee").length,1);
    assert(requests.slice(v6Start).some(r=>r.host==="ipnet.coffee"&&decodeURIComponent(r.path).endsWith(addresses["api6.ipify.org"])));
    badV6=true;
    const neitherStart=requests.length;
    const neither=await api("qemu-environment-check",{name});
    validateReport(neither,"proxy");
    assert.equal(neither.checks.find(r=>r.id==="external_ipv4")?.status,"unknown");
    assert.equal(neither.checks.find(r=>r.id==="external_ipv6")?.status,"unknown");
    assert.equal(neither.ipv6,"not_checked");
    assert.equal(neither.ipnet.score,null);
    assert.equal(neither.ipnet.family,null);
    assert(!requests.slice(neitherStart).some(r=>r.host==="ipnet.coffee"||r.host==="ipguardian.net"));
    badV4=false;badV6=false;
    console.log("PASS ipnet source family selection, neutral unobserved IPv6 and unknown when neither IP observed");

    // Only the owner action explicitly requests IPGuardian; ipnet is not
    // repeated by this optional action and no scores are returned.
    assert(!targets.includes("ipguardian.net"), "ordinary report never contacts IPGuardian");
    for (const arbitrary of [{ ip: "8.8.4.4" }, { url: "https://example.invalid/" }, { provider: "arbitrary" }]) {
      const count = targets.length;
      await api("qemu-ip-intelligence-check", { name, ...arbitrary }, 400);
      assert.equal(targets.length, count, "invalid optional input makes no connection");
    }
    const optional = async () => {
      const start = requests.length;
      const result = await api("qemu-ip-intelligence-check", { name });
      validateOptionalReport(result);
      const fresh = requests.slice(start);
      const sourceRequests = fresh.filter(r => r.host === "ipguardian.net");
      assert(fresh.every(r => r.host === "ipguardian.net" || Object.hasOwn(addresses, r.host)), "explicit IPGuardian check uses only fresh observation and the fixed IPGuardian source");
      assert(result.checks.every(r=>r.id.startsWith("external_ipguardian_")),"manual response has only IPGuardian records");
      return { result, sourceRequests, fresh };
    };
    const check = (result, id) => result.checks.find(r => r.id === id);
    const hitRows = result => result.checks.filter(r => r.id.startsWith("external_ipguardian_threat_"));
    let evidence = await optional();
    assert.equal(check(evidence.result,"external_ipguardian_ipv4")?.status, "warn");
    assert.equal(check(evidence.result,"external_ipguardian_ipv6")?.status, "na");
    assert(hitRows(evidence.result).some(r => r.status === "warn" && r.value === "fixture.txt" && r.detail.includes("Fixture Maintainer")), "specific factual list record returned");
    assert.deepEqual(evidence.sourceRequests.map(({method,path,body})=>({method,path,body})), [{ method: "POST", path: "/api/check", body: JSON.stringify(addresses["api.ipify.org"]) }], "IPGuardian gets exactly one observed IPv4, no arbitrary URL/scenario");
    console.log("PASS separate optional source check: fixed observed-address IPGuardian POST without score");
    for (const mode of ["negative", "wrong_ip", "malformed", "unavailable", "incomplete"]) {
      optionalMode = mode;
      evidence = await optional();
      assert.equal(check(evidence.result,"external_ipguardian_ipv4")?.status, ["negative", "incomplete"].includes(mode) ? "pass" : "unknown");
      assert.equal(check(evidence.result,"external_ipguardian_ipv6")?.status, "na");
      assert.deepEqual(hitRows(evidence.result), [], "no list hit rows on negative/invalid/unavailable input: " + mode);
      assert.equal(evidence.sourceRequests.length, 1, "optional IPGuardian queried exactly once: " + mode);
      console.log("PASS optional IPGuardian response:", mode);
    }
    optionalMode = "valid";
    badV4 = true; badV6 = false;
    evidence = await optional();
    assert.equal(check(evidence.result,"external_ipguardian_ipv4")?.status, "unknown");
    assert.equal(evidence.sourceRequests.length, 0, "unverified v4 triggers no IPGuardian even when IPv6 observed");
    badV6 = true;
    evidence = await optional();
    assert.equal(check(evidence.result,"external_ipguardian_ipv4")?.status, "unknown");
    assert.equal(evidence.sourceRequests.length, 0, "both invalid observations trigger no optional source traffic");
    badV4 = false; badV6 = false;
    assert.deepEqual(rejectedTargets, [], "no unexpected optional CONNECT targets attempted");
    console.log("PASS optional source identity gate: missing/malformed observations prevent downstream queries");
    // Disabling/revoking proxy while running must change mode and produce no
    // further connections; no fallback to direct requests.
    await api("qemu-network-save", { name, route: null });
    const exactCount = requests.length, exactTargets = targets.length;
    validateReport(await api("qemu-environment-check", { name }));
    validateOptionalReport(await api("qemu-ip-intelligence-check", { name }), "offline");
    assert.equal(requests.length, exactCount, "offline check sent no TLS requests after proxy revoke");
    assert.equal(targets.length, exactTargets, "offline check sent no CONNECT requests after proxy revoke");
    await api("qemu-action", { name, action: "stop" });
    console.log("PASS proxy fixture: real guest SSH, synthetic local TLS/CONNECT IPv4/IPv6, geo and public list positive/negative/wrong-IP/unavailable evidence, revoked route produces no additional requests");
  } finally {
    for (const socket of sockets) socket.destroy();
    proxy.close(); https.close();
  }
}

console.log("fixture", base);
try {
  const { owner, token } = await launch();
  fs.mkdirSync(state + "/cache/images", { mode: 0o700, recursive: true });
  execFileSync("/bin/cp", ["-c", fs.realpathSync(image), state + "/cache/images/" + leaf]);
  fs.chmodSync(state + "/cache/images/" + leaf, 0o600);
  const initialCatalog = await api("qemu-catalog");
  assert.deepEqual(initialCatalog.vms, []);
  assert.equal(initialCatalog.capabilities.vm_environment_check, true);
  assert.equal(initialCatalog.capabilities.vm_ip_intelligence_check, true);
  await api("qemu-ip-intelligence-check", { name }, 403, { "X-Lyra-Owner": "0".repeat(64) });
  await api("qemu-ip-intelligence-check", { name }, 403, { Origin: "null" });
  for (const arbitrary of [{ ip: "8.8.4.4" }, { url: "https://example.invalid/" }, { key: "fixture-only" }, { scenario: "provider" }])
    await api("qemu-ip-intelligence-check", { name, ...arbitrary }, 400);
  await api("qemu-ip-intelligence-check", { name: "../outside" }, [400, 409]);
  await api("qemu-ip-intelligence-check", { name }, [400, 404, 409]);
  await api("qemu-environment-check", { name }, 403, { "X-Lyra-Owner": "0".repeat(64) });
  await api("qemu-environment-check", { name }, 403, { Origin: "null" });
  await api("qemu-environment-check", { name, url: "https://example.invalid/" }, 400);
  await api("qemu-environment-check", { name: "../outside" }, [400, 409]);
  await api("qemu-environment-check", { name }, [400, 404, 409]);
  await api("qemu-create", { name, projects: [], network: "offline", ssh: true });
  await api("qemu-environment-check", { name }, [400, 404, 409]);
  await api("qemu-ip-intelligence-check", { name }, [400, 404, 409]);
  await api("qemu-action", { name, action: "start" });
  await sshReady();
  const before = (await api("qemu-catalog")).vms.find(vm => vm.name === name);
  assert.equal(before.state, "Running");
  assert.equal(before.network, "offline");
  await api("qemu-resource-usage",{name},403,{"X-Lyra-Owner":"0".repeat(64)});
  const resources=await api("qemu-resource-usage",{name});
  assert.equal(resources.memory_mib,before.memory_mib);
  assert(Number.isSafeInteger(resources.memory_resident_bytes)&&resources.memory_resident_bytes>0,"resident memory measured from current owned QEMU");
  assert(resources.disk_allocated_bytes>0);


  validateOptionalReport(await api("qemu-ip-intelligence-check", { name }), "offline");
  const first = await api("qemu-environment-check", { name });
  validateReport(first);
  const second = await api("qemu-environment-check", { name });
  validateReport(second);
  assert.deepEqual(second.checks.map(row => row.id).sort(), first.checks.map(row => row.id).sort(), "same checks on repeat");
  const after = (await api("qemu-catalog")).vms.find(vm => vm.name === name);
  assert.equal(after.state, "Running", "read-only check did not stop VM");
  assert.equal(after.network, "offline", "check did not enable networking");
  assert.deepEqual(after.mounts, before.mounts, "check did not change mounts");
  assert.deepEqual(after.preferences, before.preferences, "check did not change saved preferences");
  assert(!JSON.stringify(second).includes(owner) && !JSON.stringify(second).includes(token), "owner credentials never in report");
  console.log("offline report verified twice: auth, shape, measured results, honest coverage, no external probes claimed");

  await api("qemu-action", { name, action: "stop" });
  await api("qemu-environment-check", { name }, [400, 404, 409]);
  await api("qemu-ip-intelligence-check", { name }, [400, 404, 409]);
  if (netroProof) {
    assert.equal(first.checks.find(r => r.id === "netro_engine")?.status, "unknown", "cache absent must not claim netRo passed");
    assert.equal(first.checks.find(r => r.id === "netro_memory")?.status, "unknown", "cache absent must not claim netRo measurement");
    await stopOwner();
    execFileSync(fs.realpathSync(importer), ["netro-cache-prepare", fs.realpathSync(archive), fs.realpathSync(state + "/cache")], {
      env: { HOME: home, LYRA_RUST_STATE: state, TMPDIR: base, PATH: "/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin" },
      stdio: "inherit",
    });
    await launch();
    const cached = await api("netro-cache-prepare", { name: "" });
    assert.deepEqual(cached, { state: "verified-cache", component: "netro", version: "5.0.1", arch: "aarch64", installed: false });
    console.log("PASS idempotent explicit owner netRo preparation from verified cache");
    await api("qemu-action", { name, action: "start" });
    await sshReady();
    const withNetro = await api("qemu-environment-check", { name });
    validateReport(withNetro);
    const engine = withNetro.checks.find(r => r.id === "netro_engine");
    const memory = withNetro.checks.find(r => r.id === "netro_memory");
    assert.equal(engine?.status, "pass", "pinned netRo ran inside guest");
    assert.equal(engine?.value, "5.0.1");
    assert.equal(engine?.source, "guest");
    assert.equal(engine?.category, "environment");
    assert(["pass", "warn"].includes(memory?.status));
    assert.equal(memory?.source, "guest");
    assert.equal(memory?.category, "environment");
    const values = /^(\d+,\d) \/ (\d+,\d) ГБ$/.exec(memory.value);
    assert(values, "valid bounded netRo memory measurement");
    const [used, total] = values.slice(1).map(v => Number(v.replace(",", ".")));
    assert(total > 0 && used >= 0 && used <= total);
    await api("qemu-action", { name, action: "stop" });
    console.log("PASS pinned ARM64 netRo cache imported only into private stopped Runtime and executed in offline VM; real memory measured");
  }
  if (proxyProof) await verifyProxyFixture();
  await api("qemu-remove", { name });
  assert.deepEqual((await api("qemu-catalog")).vms, []);
  success = true;
} finally {
  if (!success && api && child && child.exitCode === null) {
    try {
      const current = (await api("qemu-catalog")).vms.find(vm => vm.name === name);
      if (current?.state === "Running") await api("qemu-action", { name, action: "stop" });
    } catch { /* owner shutdown below is authoritative */ }
  }
  await stopOwner();
  if (success) {
    fs.rmSync(base, { recursive: true });
    console.log("PASS isolated ARM64 environment check; fixture removed after clean owner exit");
  } else console.log("retained private test fixture", base);
}
