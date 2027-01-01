/* Local UI-only workbench. No connection to the real Runtime or host commands. */
import http from "node:http";
import { readFile } from "node:fs/promises";
import { catalog, replies } from "./preview-fixture.mjs";
const port=8767, host="127.0.0.1", origin="http://"+host+":"+port;
const token="a".repeat(64), owner="b".repeat(64);
const root=new URL("../",import.meta.url);
const assets=new Map([
 ["/","index.html"],["/index.html","index.html"],["/app.js","app.js"],["/style.css","style.css"],
 ["/xterm.css","vendor/xterm.css"],["/xterm.js","vendor/xterm.js"],["/addon-fit.js","vendor/addon-fit.js"]
]);
const mime={html:"text/html; charset=utf-8",js:"text/javascript; charset=utf-8",css:"text/css; charset=utf-8"};
const server=http.createServer(async(req,res)=>{
 res.setHeader("Cache-Control","no-store");
 res.setHeader("X-Content-Type-Options","nosniff");
 res.setHeader("Content-Security-Policy","default-src 'self'; connect-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; object-src 'none'; frame-ancestors 'none'");
 if(req.headers.host!==host+":"+port){res.writeHead(403).end();return}
 const json=(status,value)=>{res.writeHead(status,{"Content-Type":"application/json"});res.end(JSON.stringify(value))};
 try{
  if(req.method==="GET"&&assets.has(req.url)){
   const file=assets.get(req.url);
   let data=await readFile(new URL(file,root));
   if(file==="index.html") data=data.toString().replace("__RUNTIME_TOKEN__",token).replace("релира. · Runtime","релира. · Макет");
   res.writeHead(200,{"Content-Type":mime[file.split(".").at(-1)]});res.end(data);return;
  }
  if(req.method==="GET"&&req.url==="/favicon.ico"){res.writeHead(204).end();return}
  if(req.method==="POST"&&req.url==="/api/project"&&req.headers.origin===origin&&req.headers["x-lyra-token"]===token&&req.headers["x-lyra-owner"]===owner){
   let body="";for await(const chunk of req){body+=chunk;if(body.length>65536){json(413,{error:"Слишком большой запрос"});return}}
   const {operation}=JSON.parse(body);
   // All data comes from generated fixtures; no real actions are executed.
   if(Object.hasOwn(replies,operation)){json(200,structuredClone(replies[operation]));return}
   json(400,{error:"Это UI-макет: операция не выполняется."});return;
  }
  json(404,{error:"Не найдено"});
 }catch{json(400,{error:"Некорректный запрос к макету"})}
});
server.listen(port,host,()=>console.log("UI preview ready: "+origin+"/#owner="+owner));
