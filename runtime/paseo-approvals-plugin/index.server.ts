import {request} from "node:http";
import type {PluginServerContext} from "@getpaseo/plugin/server";
import {commands} from "./shared/commands";

// The installation sets a real local port; neither agent, client RPC, payload,
// DNS nor HTTP redirects can choose a remote URL. Not installed inside VM.
export default function contribute(server:PluginServerContext){
 if(process.platform!=="darwin")throw Error("Host Shell approvals require the local Mac daemon");
 const value=process.env.LYRA_PASEO_APPROVAL_PORT??"8766";
 if(!/^\d{1,5}$/.test(value)||Number(value)<1||Number(value)>65535)throw Error("Invalid local Runtime port");
 const port=Number(value);
 server.handle(commands,({key,...data})=>new Promise(resolve=>{
  const body=JSON.stringify(data);
  const failed=()=>resolve({error:"unavailable",message:"Связь или выполнение не подтверждены. Проверьте Runtime, не повторяйте автоматически."});
  const req=request({hostname:"127.0.0.1",port,path:"/api/paseo-approval",method:"POST",agent:false,
    headers:{"X-Lyra-Paseo":key,"Content-Type":"application/json","Content-Length":Buffer.byteLength(body)},
    signal:AbortSignal.timeout((data.op==="run"||data.op==="reuse")?90000:10000)},res=>{
      let raw="";res.setEncoding("utf8");
      res.on("data",chunk=>{raw+=chunk;if(Buffer.byteLength(raw)>524288)res.destroy(Error("Oversized approval response"));});
      res.on("error",failed);
      res.on("end",()=>{
       try{
        const reply=JSON.parse(raw);
        if(res.statusCode===200)return resolve(commands.output.parse(reply));
        return resolve({error:res.statusCode===403?"expired":"stale",message:typeof reply.error==="string"?reply.error.slice(0,512):"Runtime отклонил запрос."});
       }catch{return failed();}
      });
    });
  req.on("error",failed);req.end(body);
 }));
 return ()=>{};
}
