import http from "node:http";
import { once } from "node:events";
import { readFile } from "node:fs/promises";
import { createRequire } from "node:module";
import assert from "node:assert/strict";
import { catalog as sample, replies } from "./preview-fixture.mjs";

const { chromium } = createRequire(import.meta.url)("playwright");
const token="a".repeat(64), owner="b".repeat(64), terminal="c".repeat(32);
const catalog=structuredClone(sample), vm=catalog.qemu.vms[0];
catalog.qemu.vms=[vm];
Object.assign(vm,{state:"Stopped",console:false,local_ssh:{state:"stopped"}});
catalog.qemu.capabilities.local_ssh=true;
catalog.qemu.capabilities.ssh_terminal=true;
const files={ "/":"index.html","/app.js":"app.js","/style.css":"style.css","/xterm.js":"vendor/xterm.js","/xterm.css":"vendor/xterm.css","/addon-fit.js":"vendor/addon-fit.js" };
const server=http.createServer(async(req,res)=>{
  let file=files[req.url];
  if(!file){res.writeHead(req.url==="/favicon.ico"?204:404).end();return;}
  const bytes=await readFile(new URL("../"+file,import.meta.url));
  res.writeHead(200,{"content-type":file.endsWith(".js")?"text/javascript":file.endsWith(".css")?"text/css":"text/html"});
  res.end(file==="index.html"?bytes.toString().replace("__RUNTIME_TOKEN__",token):bytes);
});
server.listen(0,"127.0.0.1");await once(server,"listening");
const origin="http://127.0.0.1:"+server.address().port;
const calls=[], errors=[];
let browser;
try{
  browser=await chromium.launch({channel:process.env.CHROME_CHANNEL||"chrome",headless:true,args:["--disable-background-networking","--disable-sync","--no-first-run","--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1"]});
  const page=await browser.newPage({viewport:{width:1080,height:800},colorScheme:"dark",serviceWorkers:"block"});
  page.on("pageerror",error=>errors.push(error.message));
  await page.route("**/*",async route=>{
    const url=new URL(route.request().url());
    if(url.origin!==origin)return route.abort();
    if(url.pathname!=="/api/project")return route.continue();
    const req=route.request().postDataJSON();calls.push(req);
    if(req.operation==="qemu-action"&&req.action==="restart") await new Promise(resolve=>setTimeout(resolve,240));
    if(req.operation==="qemu-action"&&req.action==="stop"){
      await new Promise(resolve=>setTimeout(resolve,240));
      Object.assign(vm,{state:"Stopped",ready:false,console:false,local_ssh:{state:"stopped"}});
    }
    const data=req.operation==="catalog"?catalog:req.operation==="qemu-ssh-terminal-open"?{terminal}:
      req.operation==="qemu-console-output"?{output:req.cursor===0?Buffer.from(("fixture output\r\n").repeat(80)).toString("base64"):"",cursor:1280,exit:null}:
      req.operation==="qemu-ssh-info"?{local_ssh:{state:"ready",host:"127.0.0.1",port:2222,user:"ubuntu",fingerprint:"SHA256:"+"a".repeat(43),alias:vm.name,config_path:"/private/state/vms/"+vm.name+"/ssh/client.conf"}}:replies[req.operation]||{};
    return route.fulfill({json:data});
  });
  const button=(name)=>page.getByRole("button",{name,exact:true});
  await page.goto(origin+"/#owner="+owner);
  await button("Виртуальные машины").click();
  const icon=page.locator(".vm-card-heading").getByRole("button",{name:"Открыть консоль VM"});
  await page.locator(".machine").waitFor();
  assert.equal(await icon.count(),0);
  assert.equal(await page.locator("summary").filter({hasText:"Локальное SSH-управление"}).count(),0);
  Object.assign(vm,{state:"Running",ready:false,console:true,local_ssh:{state:"pending"}});
  await button("Проекты").click();await button("Виртуальные машины").click();
  await page.getByText("Загружается",{exact:true}).waitFor();
  Object.assign(vm,{ready:true,local_ssh:{state:"ready"}});
  await page.getByText("Работает",{exact:true}).waitFor({timeout:5000});
  await icon.waitFor();assert(await icon.isEnabled());
  assert.equal(await page.locator(".vm-card-footer").getByRole("button",{name:"Открыть консоль VM"}).count(),0);
  await icon.click();await page.locator(".xterm").waitFor();
  const consoleFrame=page.locator(".vm-console-motion");
  await consoleFrame.waitFor();
  assert.equal(await consoleFrame.getAttribute("data-open"),"true");
  assert(await consoleFrame.evaluate(el=>parseFloat(el.style.height)>0),"natural terminal height measured");

  await button("Команда SSH").click();
  await page.getByText("ubuntu@127.0.0.1:2222",{exact:true}).waitFor();
  assert.equal(calls.filter(r=>r.operation==="qemu-ssh-terminal-open").length,1);
  assert.equal(calls.filter(r=>r.operation==="qemu-console-open").length,0);
  assert.deepEqual(calls.find(r=>r.operation==="qemu-ssh-info"),{operation:"qemu-ssh-info",name:vm.name,verify:true});
  assert.equal(await page.getByRole("textbox",{name:"Ввод в Ubuntu (не Host Shell)"}).count(),0);
  assert.equal(await page.locator(".vm-terminal-panel").getByRole("button",{name:"Закрыть",exact:true}).count(),0);
  await page.locator(".xterm").click();
  await page.keyboard.type("echo fixture");
  await page.keyboard.press("Enter");
  await page.keyboard.press("ArrowUp");
  await page.keyboard.press("Control+c");
  await page.waitForTimeout(250);
  const bytes=calls.filter(r=>r.operation==="qemu-console-input").map(r=>r.text).join("");
  assert.equal(bytes,"echo fixture\r\x1b[A\x03");
  const box=await page.getByLabel("Консоль VM",{exact:true}).boundingBox();
  assert(box);await page.mouse.move(box.x+box.width/2,box.y+box.height/2);
  const before=await page.evaluate(()=>window.scrollY);
  await page.mouse.wheel(0,1200);await page.waitForTimeout(80);
  assert.equal(await page.evaluate(()=>window.scrollY),before);
  const power=page.getByRole("switch",{name:"Остановить VM"});
  await power.click();
  const confirm=page.getByRole("dialog",{name:"Подтвердите действие"});
  await confirm.getByText("Выключить VM «"+vm.name.replace(/^lyra-qemu-/,"")+"»?",{exact:true}).waitFor();
  await confirm.getByRole("button",{name:"Отмена"}).click();
  assert.equal(calls.filter(r=>r.operation==="qemu-action").length,0);
  assert.equal(await page.locator(".xterm").count(),1);
  assert.equal(await power.getAttribute("aria-checked"),"true");
  const restart=button("Перезапустить VM");
  await restart.click();
  await confirm.getByText("Перезапустить VM «"+vm.name.replace(/^lyra-qemu-/,"")+"»?",{exact:true}).waitFor();
  await confirm.getByRole("button",{name:"Отмена"}).click();
  assert.equal(calls.filter(r=>r.operation==="qemu-action").length,0);
  assert.equal(await page.locator(".xterm").count(),1);
  await button("Закрыть консоль VM").click();
  assert(calls.some(r=>r.operation==="qemu-ssh-terminal-close"&&r.terminal===terminal));
  assert.equal(await consoleFrame.getAttribute("data-open"),"false");
  assert.equal(await consoleFrame.getAttribute("aria-hidden"),"true");
  assert.equal(await consoleFrame.evaluate(el=>el.inert),true,"closing terminal becomes inert immediately");
  assert.equal(await consoleFrame.evaluate(el=>el.style.height),"0px","closing starts height transition");

  await page.locator(".xterm").waitFor({state:"detached"});
  assert.equal(await page.getByText("ubuntu@127.0.0.1:2222",{exact:true}).count(),0);
  await restart.click();
  await confirm.getByRole("button",{name:"Подтвердить"}).click();
  await page.getByText("Перезапускается",{exact:true}).waitFor();
  await page.getByText("Работает",{exact:true}).waitFor();
  await power.click();
  await confirm.getByRole("button",{name:"Подтвердить"}).click();
  await page.getByText("Останавливается",{exact:true}).waitFor();
  await page.getByText("Остановлена",{exact:true}).waitFor();
  assert.deepEqual(calls.filter(r=>r.operation==="qemu-action"),[{operation:"qemu-action",name:vm.name,action:"restart"},{operation:"qemu-action",name:vm.name,action:"stop"}]);
  assert.deepEqual(errors,[]);
  console.log("PASS stopped icon hidden; running header icon opens console, verifies manual SSH, sends input and closes cleanly");
}finally{await browser?.close();server.close();}
