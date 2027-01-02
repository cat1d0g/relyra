import { useEffect, useRef, useState } from "react";
import { useRuntime } from "./components.jsx";

const alwaysLive=()=>true;
export function TerminalPanel({ name, terminal, close, ssh, isLive=alwaysLive }) {
  const { api, notice } = useRuntime();
  const output = useRef(null);
  const [info, setInfo] = useState("");
  useEffect(() => {
    let active=true, ended=false, timer, sendTimer, cursor=0, term, observer, input;
    let queue="", sending=false;
    const element=output.current;
    function failed(e) {
      if (!active||!isLive()) return;
      ended=true; queue=""; clearTimeout(sendTimer);
      if(term)term.options.disableStdin=true;
      close();
      notice("Терминал закрыт: " + e.message, true);
    }
    function flushSoon() {
      if(!active||!isLive()||ended||sending||sendTimer||!queue)return;
      sendTimer=setTimeout(()=>{sendTimer=null;void flush();},18);
    }
    async function flush() {
      if(!active||!isLive()||ended||sending||!queue)return;
      sending=true;
      // Preserve exact VT bytes and Unicode boundaries. The native owner
      // admits at most 2048 characters per request and never replays input.
      const chunk=Array.from(queue).slice(0,2048).join("");
      queue=queue.slice(chunk.length);
      try {
        await api("qemu-console-input",name,{terminal,text:chunk});
      } catch(e) {failed(e);}
      finally {sending=false;flushSoon();}
    }
    function enqueue(data) {
      if(!active||!isLive()||ended||!data)return;
      if(queue.length+data.length>32768){
        failed(Error("Слишком большой объём ввода; ввод остановлен."));
        return;
      }
      queue+=data;
      flushSoon();
    }
    async function poll() {
      if(!active||!isLive()||ended)return;
      try {
        const r=await api("qemu-console-output",name,{terminal,cursor});
        if(!active||!isLive())return;
        if(r.lost)setInfo("Часть предыдущего вывода уже недоступна.");
        term.write(Uint8Array.from(atob(r.output),c=>c.charCodeAt(0)));
        cursor=r.cursor;
        if(r.exit!=null){
          ended=true; queue=""; clearTimeout(sendTimer);
          term.options.disableStdin=true;
          setInfo("Сеанс завершён.");
          return;
        }
        timer=setTimeout(poll,150);
      }catch(e){failed(e);}
    }
    // Xterm owns the scroll gesture. At its scrollback boundary, never let
    // a wheel gesture over the terminal scroll the containing VM page.
    const isolateWheel=e=>{if(e.cancelable)e.preventDefault();};
    const pageClosing=()=>{if(isLive())close();};
    try {
      term=new window.Terminal({cols:90,rows:18,scrollback:1000,cursorBlink:true,convertEol:false});
      term.open(element);
      element.addEventListener("wheel",isolateWheel,{passive:false});
      window.addEventListener("pagehide",pageClosing);
      input=term.onData(enqueue);
      if(window.FitAddon?.FitAddon){
        const fit=new window.FitAddon.FitAddon();
        term.loadAddon(fit);fit.fit();
        observer=new ResizeObserver(()=>{if(active&&isLive())fit.fit();});
        observer.observe(element);
      }
      term.focus();
      poll();
    }catch(e){failed(e);}
    return ()=>{
      active=false;ended=true;queue="";
      clearTimeout(timer);clearTimeout(sendTimer);
      element?.removeEventListener("wheel",isolateWheel);
      window.removeEventListener("pagehide",pageClosing);
      input?.dispose();observer?.disconnect();term?.dispose();
    };
  },[api,name,terminal,close,notice,isLive]);
  return <div className="stack vm-terminal-panel">
    <div ref={output} className="terminal" aria-label="Консоль VM"/>
    {info&&<p role="status">{info}</p>}
    {ssh?.button}
    {ssh?.details}
  </div>;
}
