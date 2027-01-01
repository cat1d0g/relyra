/* Development-only workbench: project UI files + the installed local Runtime.
 * No owner key is generated, copied, stored, or logged by this server.
 * The browser must use the real owner's link and the installed Runtime still
 * validates both tokens and every operation. This is not a general proxy.
 */
import http from "node:http";
import { readFile } from "node:fs/promises";
const host="127.0.0.1", port=8767, backendPort=8766;
const origin="http://"+host+":"+port, backend="http://"+host+":"+backendPort;
const root=new URL("../",import.meta.url);
const assets=new Map([["/","index.html"],["/index.html","index.html"],["/app.js","app.js"],["/style.css","style.css"],["/xterm.js","vendor/xterm.js"],["/addon-fit.js","vendor/addon-fit.js"],["/xterm.css","vendor/xterm.css"]]);
const mime={html:"text/html; charset=utf-8",js:"text/javascript; charset=utf-8",css:"text/css; charset=utf-8"};
const validToken=s=>typeof s==="string"&&/^[a-f0-9]{64}$/.test(s);
const onceHeader=(r,k)=>r.headersDistinct[k]?.length===1;
function upstream(path,method,headers={},body){
 return new Promise((resolve,reject)=>{
  const req=http.request({hostname:host,port:backendPort,path,method,headers,agent:false},res=>resolve(res));
  req.on("error",reject);req.setTimeout(method==="GET"?5000:1_300_000,()=>req.destroy(new Error("Backend timeout")));req.end(body);
 });
}
async function browserToken(){
 const res=await upstream("/","GET");
 let html="";for await(const c of res){html+=c;if(html.length>65536)throw Error("Unexpected backend document")}
 const token=/<meta name="lyra-token" content="([a-f0-9]{64})"/.exec(html)?.[1];
 if(res.statusCode!==200||!validToken(token))throw Error("Backend unavailable");
 return token;
}
const server=http.createServer(async(req,res)=>{
 res.setHeader("Cache-Control","no-store");
 res.setHeader("X-Content-Type-Options","nosniff");
 res.setHeader("Content-Security-Policy","default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'");
 const json=(status,error)=>{if(!res.headersSent)res.writeHead(status,{"Content-Type":"application/json"});res.end(JSON.stringify({error}))};
 if(!onceHeader(req,"host")||req.headers.host!==host+":"+port){json(403,"Неверный адрес локального UI");return}
 try{
  if(req.method==="GET"&&assets.has(req.url)){
   const file=assets.get(req.url);
   let data=await readFile(new URL(file,root));
   if(file==="index.html"){
    const token=await browserToken();
    data=data.toString().replace("__RUNTIME_TOKEN__",token).replace("релира. · Runtime","релира. · UI Dev (реальные данные)");
   }
   res.writeHead(200,{"Content-Type":mime[file.split(".").at(-1)]});res.end(data);return;
  }
  if(req.method==="GET"&&req.url==="/favicon.ico"){res.writeHead(204).end();return}
  if(req.method!=="POST"||req.url!=="/api/project"){json(404,"Не найдено");return}
  const keys=["origin","x-lyra-token","x-lyra-owner","content-type","content-length"];
  if(!keys.every(k=>onceHeader(req,k))||req.headers.origin!==origin||
     (req.headers["sec-fetch-site"]&&req.headers["sec-fetch-site"]!=="same-origin")||
     req.headers["content-type"]!=="application/json"||req.headers["transfer-encoding"]!==undefined||
     !validToken(req.headers["x-lyra-token"])||!validToken(req.headers["x-lyra-owner"])){
    json(403,"Требуется исходная ссылка владельца Runtime");return
  }
  const size=Number(req.headers["content-length"]);
  if(!Number.isInteger(size)||size<=0||size>131072){json(400,"Некорректный размер запроса");return}
  const chunks=[];let total=0;for await(const chunk of req){total+=chunk.length;if(total>size){json(400,"Некорректный размер запроса");return}chunks.push(chunk)}
  if(total!==size){json(400,"Некорректный размер запроса");return}
  // The original owner/browser tokens and exact request bytes are forwarded.
  // Translate only the already verified development origin to the fixed
  // backend origin. Native permission checks and confirmation tickets remain.
  const reply=await upstream("/api/project","POST",{
   "Origin":backend,"Content-Type":"application/json","Content-Length":size,
   "X-Lyra-Token":req.headers["x-lyra-token"],"X-Lyra-Owner":req.headers["x-lyra-owner"]
  },Buffer.concat(chunks));
  res.writeHead(reply.statusCode,{"Content-Type":"application/json"});
  reply.pipe(res);
 }catch{json(502,"Локальный Runtime недоступен. Запустите relyra и обновите страницу.")}
});
server.listen(port,host,()=>console.log("Live UI ready: "+origin+" (backend "+backend+")"));
