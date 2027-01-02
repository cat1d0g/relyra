import http from "node:http";
import { once } from "node:events";
import { readFile } from "node:fs/promises";
import { createRequire } from "node:module";
import assert from "node:assert/strict";
import { replies } from "./preview-fixture.mjs";
const {chromium}=createRequire(import.meta.url)("playwright");
const owner="b".repeat(64);
let token="a".repeat(64), calls=0;
const root=new URL("../",import.meta.url);
const assets=new Map([["/","index.html"],["/index.html","index.html"],["/app.js","app.js"],["/style.css","style.css"],["/xterm.js","vendor/xterm.js"],["/xterm.css","vendor/xterm.css"],["/addon-fit.js","vendor/addon-fit.js"]]);
const server=http.createServer(async(req,res)=>{
  if(req.method!=="GET"||!assets.has(req.url)){res.writeHead(req.url==="/favicon.ico"?204:404).end();return;}
  const path=assets.get(req.url);
  const bytes=await readFile(new URL(path,root));
  res.writeHead(200,{"content-type":path.endsWith(".js")?"text/javascript":path.endsWith(".css")?"text/css":"text/html","cache-control":"no-store"});
  res.end(path==="index.html"?bytes.toString().replace("__RUNTIME_TOKEN__",token):bytes);
});
server.listen(0,"127.0.0.1");
await once(server,"listening");
const origin="http://127.0.0.1:"+server.address().port;
const browser=await chromium.launch({channel:process.env.CHROME_CHANNEL||"chrome",headless:true,args:["--disable-background-networking","--disable-sync","--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1"]});
try{
  const context=await browser.newContext({serviceWorkers:"block"});
  await context.route("**/*",async route=>{
    const req=route.request(),url=new URL(req.url());
    if(url.origin!==origin)return route.abort();
    if(url.pathname!=="/api/project")return route.continue();
    assert.equal(req.headers()["x-lyra-token"],token);
    assert.equal(req.headers()["x-lyra-owner"],owner);
    const operation=req.postDataJSON().operation;
    assert(Object.hasOwn(replies,operation));
    calls++;
    return route.fulfill({json:replies[operation]});
  });
  const first=await context.newPage();
  await first.goto(origin);
  await first.getByText("Нужна авторизация владельца").waitFor();
  assert.equal(calls,0);
  await first.goto(origin+"/index.html#owner="+owner);
  await first.getByText("Atlas",{exact:true}).waitFor();
  assert.equal(new URL(first.url()).hash,"");
  const persisted=await first.evaluate(()=>localStorage.getItem("relyra-owner-session-v1"));
  assert(persisted&&!persisted.includes(owner)&&!persisted.includes(token));
  await first.close();
  const second=await context.newPage();
  await second.goto(origin);
  await second.getByText("Atlas",{exact:true}).waitFor();
  await second.close();
  token="c".repeat(64);
  const third=await context.newPage();
  const before=calls;
  await third.goto(origin);
  await third.getByText("Нужна авторизация владельца").waitFor();
  assert.equal(calls,before);
  console.log("PASS authenticated browser opens ordinary URL in a new tab; fresh Runtime requires authorization");
}finally{
  await browser.close();
  server.close();
}
