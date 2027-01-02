import test from "node:test";
import assert from "node:assert/strict";
import {ownerFromLink,client} from "./app.js";

const token="a".repeat(64), owner="b".repeat(64);
test("owner fragment is removed and scoped to this token and tab",()=>{
  const values=new Map(),storage={getItem:k=>values.get(k),setItem:(k,v)=>values.set(k,v),removeItem:k=>values.delete(k)};
  const calls=[],history={replaceState:(...a)=>calls.push(a)};
  const read=(hash,b=token)=>ownerFromLink(b,{hash,pathname:"/"},history,storage);
  assert.equal(read("#owner="+owner),owner);assert.deepEqual(calls,[[null,"","/"]]);
  assert.equal(read(""),owner);assert.equal(read("","d".repeat(64)),null);
  assert.equal(read("#owner=bad"),null);assert.equal(read(""),null);
});
test("transport only accepts real owner routes and preserves HTTP errors",async()=>{
  let sends=0;
  const api=client(token,owner,async(path,req)=>{
    sends++;assert.equal(path,"/api/project");assert.equal(req.method,"POST");assert.equal(req.redirect,"error");
    assert.equal(req.headers["X-Lyra-Token"],token);assert.equal(req.headers["X-Lyra-Owner"],owner);
    assert.deepEqual(JSON.parse(req.body),{operation:"qemu-configure-hardware",name:"lyra-qemu-test",cpus:2,memory:4096,ssh:false,bridge:false});
    return Response.json({error:"Остановите VM"},{status:409});
  });
  await assert.rejects(api("qemu-configure-hardware","lyra-qemu-test",{cpus:2,memory:4096,ssh:false,bridge:false}),/Остановите VM.*409/);
  for(const [op,extra] of [["paseo-command",{}],["skills-catalog",{}],["catalog",{operation:"unsafe"}],["add",{name:"unsafe"}]])
    await assert.rejects(api(op,"",extra));
  await assert.rejects(client(token,null,()=>{throw Error("sent");})("catalog"),/Нет доступа/);assert.equal(sends,1);
});
import {Element,mountFixture} from "./qa/host.mjs";
test("owner panel traverses projects, stopped VM, registry and Paseo without leaking grants",async()=>{
  const root=new Element("div"),name="lyra-qemu-test",key="a".repeat(16);
  const project={root:"/home/user/<project>",key,shared:true,sessions:{}};
  const vm={name,state:"Stopped",cpus:2,memory_mib:4096,disk_gib:16,mounts:[{key,mode:"read-write",filters:{gitignore:false,lyraignore:true,private:true}}]};
  const all={projects:[project],qemu:{vms:[vm],errors:[]}},calls=[];
  globalThis.document={createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}};
  globalThis.window={confirm:()=>true};globalThis.confirm=window.confirm;
  globalThis.location={hash:"#owner="+owner,pathname:"/"};globalThis.history={replaceState(){}};
  globalThis.fetch=async(path,r)=>{const v=JSON.parse(r.body);calls.push(v);
    if(v.operation==="preview-share")return Response.json({count:1,files:["public.txt"]});
    if(v.operation==="worktree-list")return Response.json({worktrees:[]});
    if(v.operation==="worktree-create")return Response.json({state:"registered"});
    return Response.json(all);};
  try{
    await mountFixture();
    assert(!root.words.includes("relyra Runtime /"));
    assert([...root.all()].some(n=>n.tag==="h1"&&n.words==="Проекты"));
    assert([...root.all()].some(n=>n.children.includes("relyra")));
    const find=label=>[...root.all()].find(n=>n.tag==="button"&&n.words===label);
    const click=async label=>{const b=find(label);assert(b,label);assert(!b.disabled);await b.handlers.click();};
    assert(root.words.includes(project.root));
    await click("Предпросмотр файлов");assert(root.words.includes("public.txt"));
    assert.deepEqual(calls.at(-1),{operation:"preview-share",name:"",project:key,filters:{private:true,gitignore:true,lyraignore:true}});
    await click("Виртуальные машины");assert(![...root.all()].some(n=>n.attrs?.["aria-label"]==="Открыть консоль VM"));assert.equal([...root.all()].find(n=>n.attrs?.role==="switch").attrs["aria-checked"],"false");
    await click("Сохранить подключения");assert.deepEqual(calls.at(-2),{operation:"qemu-configure-shares",name,projects:vm.mounts});
    await click("Сохранить ресурсы");assert.deepEqual(calls.at(-2),{operation:"qemu-configure-hardware",name,cpus:2,memory:4096,ssh:false,bridge:false});
    await click("Создать worktree");assert.deepEqual(calls.at(-2),{operation:"worktree-create",name,project:key});
    assert(root.words.includes("Зарегистрированных worktree нет"));
    await click("Paseo");assert(root.words.includes("пока не подключена"));assert(![...root.all()].some(n=>n.words==="Создать скилл"));
  }finally{for(const k of ["document","window","confirm","location","history","fetch"])delete globalThis[k];}
});
test("local management details require a verified running loopback generation",async()=>{
  const {verifiedLocalSsh}=await import("./app.js");
  const name="lyra-qemu-test",path="/private/user's state/vms/"+name+"/ssh/client.conf";
  const x={state:"ready",host:"127.0.0.1",user:"ubuntu",port:2222,fingerprint:"SHA256:"+"a".repeat(43),alias:name,config_path:path};
  assert.deepEqual(verifiedLocalSsh({local_ssh:x},true,true,name),{host:x.host,user:x.user,port:x.port,fingerprint:x.fingerprint,alias:name,configPath:path,command:"ssh -F '/private/user'\"'\"'s state/vms/"+name+"/ssh/client.conf' "+name});
  for(const [reply,running,cap] of [
    [{local_ssh:x},false,true],
    [{local_ssh:x},true,false],
    [{local_ssh:{state:"pending"}},true,true],
    [{local_ssh:{...x,host:"0.0.0.0"}},true,true],
    [{local_ssh:{...x,port:"2222"}},true,true],
    [{local_ssh:{...x,user:"root"}},true,true],
    [{local_ssh:{...x,fingerprint:"unverified"}},true,true],
    [{local_ssh:{...x,private_key:"not-allowed"}},true,true],
    [{local_ssh:{...x,alias:"-oProxyCommand=unsafe"}},true,true],
    [{local_ssh:{...x,alias:"lyra-qemu-different"}},true,true],
    [{local_ssh:{...x,config_path:"/tmp/../vms/"+name+"/ssh/client.conf"}},true,true],
    [{local_ssh:{...x,config_path:"/private/vms/"+name+"/ssh/key"}},true,true],
    [{local_ssh:{...x,config_path:"/private/\n/vms/"+name+"/ssh/client.conf"}},true,true],
    [{local_ssh:x,private_key:"not-allowed"},true,true],[null,true,true]
  ])assert.equal(verifiedLocalSsh(reply,running,cap,name),null);
});
test("local SSH is always requested on creation, legacy enable requires a stopped VM ticket, and previous details are cleared",async()=>{
  const root=new Element("div"),name="lyra-qemu-test",ready={state:"ready",host:"127.0.0.1",port:2222,user:"ubuntu",fingerprint:"SHA256:"+"a".repeat(43),alias:name,config_path:"/private/state/vms/"+name+"/ssh/client.conf"};
  const vm={name,state:"Stopped",cpus:2,memory_mib:4096,disk_gib:16,mounts:[],local_ssh:{state:"stopped"}};
  const all={projects:[],qemu:{capabilities:{local_ssh:true},vms:[vm],errors:[]}},calls=[];
  globalThis.document={createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}};
  globalThis.window={confirm:()=>true};globalThis.confirm=window.confirm;
  globalThis.location={hash:"#owner="+owner,pathname:"/"};globalThis.history={replaceState(){}};
  let verification={local_ssh:ready};
  globalThis.fetch=async(path,r)=>{const v=JSON.parse(r.body);calls.push(v);return Response.json(v.operation==="qemu-ssh-info"?verification:all);};
  try{
    await mountFixture();
    const find=label=>[...root.all()].find(n=>n.tag==="button"&&(n.words===label||n.attrs?.["aria-label"]===label));
    const click=async label=>{const b=find(label);assert(b,label);assert(!b.disabled);await b.handlers.click();};
    const checkbox=()=>[...root.all()].find(n=>n.tag==="label"&&n.words.includes("Локальное SSH-управление")&&n.children.some(c=>c.type==="checkbox"));
    await click("Виртуальные машины");
    assert.equal(checkbox(),undefined);
    await click("Сохранить ресурсы");assert.deepEqual(calls.at(-2),{operation:"qemu-configure-hardware",name,cpus:2,memory:4096,ssh:true,bridge:false});
    await click("Создать");assert.equal(calls.at(-2).ssh,true);assert.equal(calls.at(-2).network,"offline");
    assert(!find("Открыть консоль VM"));assert(!root.words.includes("Локальное SSH-управление"));assert(!root.words.includes("ubuntu@127.0.0.1"));
    assert(!find("Отключить локальный SSH"));
    const ticket="f".repeat(32);vm.ssh_change={ticket,enabled:true};await click([...root.all()].find(n=>n.attrs?.["aria-current"]==="page").words);
    assert(!find("Отключить локальный SSH"));assert(!calls.some(c=>c.operation==="qemu-local-ssh"&&c.enabled===false));
    vm.ssh_change.enabled=false;vm.local_ssh=null;await click([...root.all()].find(n=>n.attrs?.["aria-current"]==="page").words);await click("Включить локальный SSH");
    assert.deepEqual(calls.at(-2),{name,operation:"qemu-local-ssh",ticket,enabled:true});
    vm.state="Running";vm.local_ssh={state:"ready"};await click([...root.all()].find(n=>n.attrs?.["aria-current"]==="page").words);assert(!root.words.includes("ubuntu@127.0.0.1"));
    assert(!find("Включить локальный SSH"));assert(find("Сохранить ресурсы").disabled);await click("Открыть консоль VM");await click("Команда SSH");
    assert.deepEqual(calls.at(-1),{operation:"qemu-ssh-info",name,verify:true});
    assert(root.words.includes("ubuntu@127.0.0.1:2222"));assert(root.words.includes("ssh -F '"+ready.config_path+"' "+name));
    let copied=null;const beforeCopy=calls.length;
    Object.defineProperty(globalThis.navigator,"clipboard",{value:{writeText:async value=>{copied=value;}},configurable:true});
    try{await click("Скопировать команду SSH");assert.equal(copied,"ssh -F '"+ready.config_path+"' "+name);assert.equal(calls.length,beforeCopy);}
    finally{delete globalThis.navigator.clipboard;}

    verification={local_ssh:{state:"pending"}};await click("Команда SSH");
    assert(!root.words.includes("ubuntu@127.0.0.1"));assert(!root.words.includes(ready.config_path));
    all.qemu.capabilities.local_ssh=false;await click([...root.all()].find(n=>n.attrs?.["aria-current"]==="page").words);assert.equal(checkbox(),undefined);
    assert(find("Открыть консоль VM").disabled);assert(!find("Команда SSH"));
  }finally{for(const k of ["document","window","confirm","location","history","fetch"])delete globalThis[k];}
});
test("owner MCP plan is explicit review only, preserving exact input and one ticket",async()=>{
  const root=new Element("div"),calls=[],hash="a".repeat(64),ticket="b".repeat(32);
  const all={projects:[],qemu:{capabilities:{mcp_owner_plan:true},vms:[],errors:[]}};
  const declaration={revision:2,invocation_supported:false,servers:[{id:"fixture",name:"Fixture",enabled_intent:true,invocation_supported:false,tools:[{name:"read",permission:"unverified",inputSchema:{type:"object"}}]}]};
  globalThis.document={createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}};
  globalThis.window={confirm:()=>true};globalThis.confirm=window.confirm;
  globalThis.location={hash:"#owner="+owner,pathname:"/"};globalThis.history={replaceState(){}};
  globalThis.fetch=async(path,r)=>{const v=JSON.parse(r.body);calls.push(v);
    if(v.operation==="mcp-plan-catalog")return Response.json(declaration);
    if(v.operation==="mcp-plan-call")return Response.json({state:"awaiting-owner-review",execution_supported:false,ticket,expires_in_seconds:180,revision:2,server:"fixture",tool:"read",manifest_sha256:hash,declaration_sha256:hash,arguments_sha256:hash,arguments_json:"{\"x\":9007199254740993}"});
    if(v.operation==="mcp-confirm-plan")return Response.json({state:"reviewed-not-executed",execution_supported:false,revision:2,server:"fixture",tool:"read",arguments_sha256:hash});
    return Response.json(all);};
  try{
    await mountFixture();
    const find=label=>[...root.all()].find(n=>n.tag==="button"&&n.words===label);
    const click=async label=>{const b=find(label);assert(b,label);assert(!b.disabled);await b.handlers.click();};
    await click("Paseo");assert(!calls.some(c=>c.operation==="mcp-plan-call"));
    await click("Открыть проверку плана");
    const argumentsField=[...root.all()].find(n=>n.tag==="textarea");argumentsField.value=' { "x" : 9007199254740993 } ';
    await click("Проверить аргументы");
    assert.deepEqual(calls.at(-1),{operation:"mcp-plan-call",name:"",expected_revision:2,server:"fixture",tool:"read",arguments_json:argumentsField.value});
    assert(root.words.includes('{"x":9007199254740993}'));assert(find("Проверить аргументы").disabled);
    await click("Подтвердить просмотр без запуска");
    assert.deepEqual(calls.at(-1),{operation:"mcp-confirm-plan",name:"",ticket});
    assert(root.words.includes("Вызов не выполнялся."));
    assert(!calls.some(c=>c.operation.includes("execute")||c.operation.includes("invoke")));
    assert(!find("Подтвердить просмотр без запуска"));
  }finally{for(const k of ["document","window","confirm","location","history","fetch"])delete globalThis[k];}
});
test("local MCP actual call requires separate click and reports uncertain result without retry",async()=>{
  const root=new Element("div"),calls=[],hash="a".repeat(64),ticket="b".repeat(32);
  const all={projects:[],qemu:{capabilities:{mcp_owner_plan:true},vms:[],errors:[]}};
  const declaration={revision:2,invocation_supported:false,servers:[{id:"fixture",name:"Fixture",enabled_intent:true,invocation_supported:false,tools:[{name:"read",permission:"unverified",inputSchema:{type:"object"}}]}]};
  let outcome="completed",confirmed=false;
  globalThis.document={createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}};
  globalThis.window={confirm:()=>confirmed};globalThis.confirm=window.confirm;
  globalThis.location={hash:"#owner="+owner,pathname:"/"};globalThis.history={replaceState(){}};
  globalThis.fetch=async(path,r)=>{const v=JSON.parse(r.body);calls.push(v);
    if(v.operation==="mcp-plan-catalog")return Response.json(declaration);
    if(v.operation==="mcp-plan-call")return Response.json({state:"awaiting-owner-review",execution_supported:true,endpoint_binding_sha256:hash,ticket,expires_in_seconds:180,revision:2,server:"fixture",tool:"read",manifest_sha256:hash,declaration_sha256:hash,arguments_sha256:hash,arguments_json:"{}"});
    if(v.operation==="mcp-run-plan")return Response.json({state:outcome,execution_supported:true,revision:2,server:"fixture",tool:"read",arguments_sha256:hash,...(outcome==="completed"?{result_json:'{"content":[{"type":"text","text":"actual"}]}'}:{})});
    return Response.json(all);};
  try{
    await mountFixture();
    const find=label=>[...root.all()].find(n=>n.tag==="button"&&n.words===label);
    const click=async label=>{const b=find(label);assert(b,label);assert(!b.disabled);await b.handlers.click();};
    await click("Paseo");await click("Открыть проверку плана");await click("Проверить аргументы");
    assert(!calls.some(c=>c.operation==="mcp-run-plan"));await click("Выполнить один раз");
    assert(!calls.some(c=>c.operation==="mcp-run-plan"));confirmed=true;
    await click("Выполнить один раз");assert.deepEqual(calls.at(-1),{operation:"mcp-run-plan",name:"",ticket});
    assert(root.words.includes("Ответ локального MCP"));assert(root.words.includes("actual"));
    outcome="outcome-unknown";await click("Проверить аргументы");await click("Выполнить один раз");
    assert(root.words.includes("Результат неизвестен."));assert.equal(calls.filter(c=>c.operation==="mcp-run-plan").length,2);
    assert(!find("Выполнить один раз"));
  }finally{for(const k of ["document","window","confirm","location","history","fetch"])delete globalThis[k];}
});
test("multi-file Rust check requires an owner review and accepts only its matching receipt",async()=>{
  const root=new Element("div"),calls=[],key="a".repeat(16),source="1".repeat(64),tool="2".repeat(64),draft="3".repeat(32);
  const project={root:"/home/user/demo",key,shared:false,sessions:{}};
  const all={projects:[project],qemu:{capabilities:{build_plan:true,rust_file_check:true},vms:[],errors:[]}};
  const plan={status:"awaiting_owner",execution_supported:false,executed:false,project:key,profile:"check",draft,toolchain:"/tools",check:{entry:"src/lib.rs",kind:"lib",files:[{path:"src/lib.rs",sha256:source},{path:"src/math.rs",sha256:tool}],source_sha256:source,toolchain_sha256:tool},reason:"Только один файл."};
  let consent=false,match=true,validDiagnostic=true,passed=true;
  const diagnostic={level:"error",code:"E0308",message:"mismatched types",location:{path:"src/lib.rs",line:1,column:10}};
  globalThis.document={createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}};
  globalThis.window={confirm:()=>consent};globalThis.confirm=window.confirm;
  globalThis.location={hash:"#owner="+owner,pathname:"/"};globalThis.history={replaceState(){}};
  globalThis.fetch=async(path,r)=>{const v=JSON.parse(r.body);calls.push(v);
    if(v.operation==="build-plan")return Response.json(plan);
    if(v.operation==="build-plan-approve")return Response.json({...plan,status:"check_complete",compiler_executed:true,passed,
      diagnostics:passed?[]:[validDiagnostic?diagnostic:{...diagnostic,location:{path:"/private/secret.rs",line:1,column:2}}],
      diagnostics_truncated:!passed,check:{...plan.check,source_sha256:match?source:tool}});
    return Response.json(all);};
  try{
    await mountFixture();
    const find=label=>[...root.all()].find(n=>n.tag==="button"&&n.words===label);
    const click=async label=>{const b=find(label);assert(b,label);await b.handlers.click();};
    [...root.all()].find(n=>n.tag==="select").value="check";
    [...root.all()].find(n=>n.tag==="textarea").value="src/math.rs\nsrc/lib.rs";
    await click("Выбрать toolchain и подготовить план");
    assert.deepEqual(calls.at(-1),{operation:"build-plan",name:"",project:key,profile:"check",check:{entry:"src/lib.rs",kind:"lib",files:["src/lib.rs","src/math.rs"]}});assert(root.words.includes(source));
    await click("Разрешить проверку исходников");assert.equal(calls.at(-1).operation,"build-plan");
    consent=true;match=false;await click("Разрешить проверку исходников");assert(!root.words.includes("Исходники: проверка пройдена."));
    match=true;await click("Выбрать toolchain и подготовить план");await click("Разрешить проверку исходников");
    assert.deepEqual(calls.at(-1),{operation:"build-plan-approve",name:"",draft,project:key,profile:"check"});
    assert(root.words.includes("Исходники: проверка пройдена."));
    passed=false;validDiagnostic=false;
    await click("Выбрать toolchain и подготовить план");await click("Разрешить проверку исходников");
    assert(root.words.includes("Некорректная диагностика Rust."));assert(!root.words.includes("/private/secret.rs"));
    validDiagnostic=true;
    await click("Выбрать toolchain и подготовить план");await click("Разрешить проверку исходников");
    assert(root.words.includes("Исходники: проверить не удалось."));
    assert(root.words.includes("E0308 · src/lib.rs:1:10 · mismatched types"));
    assert(root.words.includes("Часть диагностики не показана"));
  }finally{for(const k of ["document","window","confirm","location","history","fetch"])delete globalThis[k];}
});

test("Paseo request import is exact project scope, fills form only, and owner receipt requires matching approval",async()=>{
 const root=new Element("div"),calls=[],key="a".repeat(16),source="1".repeat(64),tool="2".repeat(64),draft="3".repeat(32);
 const project={root:"/home/user/demo",key,shared:true,sessions:{}}, all={projects:[project],qemu:{capabilities:{build_plan:true,rust_file_check:true},vms:[],errors:[]}};
 const proposal={version:1,type:"rust-check-proposal",project:key,root:project.root,workspace:"ws-a",entry:"src/lib.rs",kind:"lib",files:["src/lib.rs","src/math.rs"]};
 const plan={status:"awaiting_owner",execution_supported:false,executed:false,project:key,profile:"check",draft,toolchain:"/tools",check:{entry:proposal.entry,kind:proposal.kind,files:proposal.files.map(path=>({path,sha256:source})),source_sha256:source,toolchain_sha256:tool},reason:"Только выбранные файлы"};
 let consent=false;
 globalThis.document={createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}};
 globalThis.window={confirm:()=>consent};globalThis.confirm=window.confirm;
 globalThis.location={hash:"#owner="+owner,pathname:"/"};globalThis.history={replaceState(){}};
 globalThis.fetch=async(path,r)=>{const v=JSON.parse(r.body);calls.push(v);if(v.operation==="build-plan")return Response.json(plan);
 if(v.operation==="build-plan-approve")return Response.json({...plan,status:"check_complete",compiler_executed:true,passed:true,
 diagnostics:[{level:"warning",code:null,message:"local diagnostic only",location:null}],diagnostics_truncated:false});return Response.json(all);};
 try{
  const {checkProposal}=await mountFixture();
  const find=s=>[...root.all()].find(n=>n.tag==="button"&&n.words===s), click=async s=>{const b=find(s);assert(b,s);await b.handlers.click();};
  const form=[...root.all()].find(n=>n.tag==="input"&&n.placeholder==="JSON запроса Rust Check из Paseo");assert(form);
  const initial=calls.length;
  for(const delta of [{root:"/home/user/other"},{project:"b".repeat(16)},{files:["src/lib.rs","../secret.rs"]},{owner:"secret"}]){
   form.value=JSON.stringify({...proposal,...delta});await click("Загрузить запрос Rust Check");assert.equal(calls.length,initial);
   assert(root.words.includes("Запрос не соответствует"));
  }
  form.value=JSON.stringify({...proposal,files:[...proposal.files].reverse()});await click("Загрузить запрос Rust Check");assert.equal(calls.length,initial);
  await click("Выбрать toolchain и подготовить план");assert.deepEqual(calls.at(-1),{operation:"build-plan",name:"",project:key,profile:"check",check:{entry:proposal.entry,kind:proposal.kind,files:proposal.files}});
  await click("Разрешить проверку исходников");assert.equal(calls.at(-1).operation,"build-plan");consent=true;
  await click("Разрешить проверку исходников");assert.equal(calls.at(-1).operation,"build-plan-approve");
  const result=[...root.all()].find(n=>n.tag==="textarea"&&n.readOnly===true);assert(result);
  const receipt=JSON.parse(result.value);assert.deepEqual(receipt.proposal,checkProposal(proposal));assert(receipt.passed);assert.equal(receipt.files.length,2);
  assert(!result.value.includes(owner));assert(!result.value.includes(draft));
  assert(root.words.includes("local diagnostic only"));assert(!result.value.includes("local diagnostic only"));assert(!Object.hasOwn(receipt,"diagnostics"));
 }finally{for(const k of ["document","window","confirm","location","history","fetch"])delete globalThis[k];}
});
test("Host Shell PATH suggestion is inert, and exact file and direct directory grants are reused",async()=>{
 const root=new Element("div"), key="c".repeat(16), calls=[], questions=[];
 const project={key,root:"/home/demo/project",sessions:{}};
 const grants=[
   {id:"tools",path:"/home/demo/bin",directory:true,directory_members:true,saved:true,rights:{read:true,write:false,execute:true}},
   {id:"input",path:"/home/demo/bin/in put",directory:false,saved:false,rights:{read:true,write:false,execute:false}},
   {id:"old",path:"/home/demo/old",directory:true,saved:true,rights:{read:true,write:false,execute:true}},
   {id:"tree",path:"/home/demo/tree",directory:true,directory_tree:true,saved:true,rights:{read:true,write:false,execute:true}},
   {id:"noexec",path:"/home/demo/docs",directory:true,directory_members:true,saved:true,rights:{read:true,write:true,execute:false}}
 ];
 let allow=false;
 Object.assign(globalThis,{document:{createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}},
   location:{hash:"#owner="+owner,pathname:"/"},history:{replaceState(){}},window:{confirm:q=>{questions.push(q);return allow;}},
   fetch:async(_,r)=>{
    const data=JSON.parse(r.body);calls.push(data);
    switch(data.operation){
      case "catalog":return Response.json({projects:[project],qemu:{capabilities:{host_command:true},vms:[],errors:[]}});
      case "toolchain-resolve":return Response.json({status:"suggested",program:data.program,path:"/home/demo/bin/find me"});
      case "toolchain-list":return Response.json({grants});
      case "toolchain-request":return Response.json({request:{...data,id:"new"}});
      case "toolchain-approve":return Response.json({granted:data.id});
      case "host-command-prepare":return Response.json({ticket:"once",review:data.spec});
      case "host-command-cancel":return Response.json({status:"cancelled"});
      default:throw Error("unexpected operation");
    }
   }});
 try{
   await mountFixture();
   const nodes=()=>[...root.all()];
   const click=label=>nodes().find(n=>n.tag==="button"&&n.words===label).handlers.click();
   const program=nodes().find(n=>n.placeholder==="/bin/cat");
   const inputs=nodes().find(n=>n.tag==="label"&&n.words.startsWith("Входы по одному")).children.at(-1);
   program.value="find me";inputs.value="/home/demo/bin/in put\n/home/demo/bin/file";
   await click("Подготовить команду");
   assert.equal(calls.filter(c=>c.operation==="toolchain-resolve").length,1);
   assert.equal(program.value,"find me");
   assert(root.words.includes("find me → /home/demo/bin/find me"));
   assert(!nodes().some(n=>n.tag==="button"&&n.words==="Подставить полный путь"));
   assert.deepEqual(calls.at(-1).spec,{program:"grant:tools/find me",args:["input0"],inputs:["grant:input","grant:tools/file"]});
   assert.equal(questions.length,0);await click("Отменить");
   program.value="/home/demo/tree/bin/compiler";inputs.value="";
   await click("Подготовить команду");
   assert.deepEqual(calls.at(-1).spec,{program:"/home/demo/tree/bin/compiler",args:["input0"],inputs:[]});
   assert.equal(questions.length,0);await click("Отменить");
   for(const path of ["/home/demo/bin/sub/item","/home/demo/bin2/item","/home/demo/old/item","/home/demo/docs/item"]){
     program.value=path;await click("Подготовить команду");
     assert.equal(calls.at(-1).operation,"toolchain-list");
     await click("Запросить до отзыва");
     assert.equal(calls.at(-1).operation,"toolchain-request");
     assert.equal(calls.at(-1).saved,true);assert.equal(calls.at(-1).path,path);
     assert(questions.at(-1).includes(path)&&questions.at(-1).includes(project.root));
   }
   allow=true;await click("Запросить до отзыва");assert.equal(calls.at(-1).operation,"toolchain-approve");
   assert(!calls.some(c=>c.operation==="host-command-run"));
 }finally{for(const k of ["document","location","history","window","fetch"])delete globalThis[k];}
});
test("toolchain access asks separately, retains exact project and revokes",async()=>{
 const root=new Element("div"), key="c".repeat(16), calls=[];
 const project={key,root:"/home/demo/project",sessions:{}};
 let accept=false,grant=null;
 Object.assign(globalThis,{document:{createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}},
   location:{hash:"#owner="+owner,pathname:"/"},history:{replaceState(){}},window:{confirm:()=>accept},
   fetch:async(_,r)=>{
    const data=JSON.parse(r.body);calls.push(data);
    switch(data.operation){
      case "catalog":return Response.json({projects:[project],qemu:{capabilities:{},vms:[],errors:[]}});
      case "toolchain-request":return Response.json({request:{...data,id:"b".repeat(32)}});
      case "toolchain-approve":grant={...calls.at(-2),id:data.id};break;
      case "toolchain-list":return Response.json({grants:grant?[grant]:[]});
      case "toolchain-revoke":grant=null;break;
      default:throw Error("unexpected operation");
    }
    return Response.json({});
   }});
 try{
   await mountFixture();
   const nodes=()=>[...root.all()];
   const click=label=>nodes().find(n=>n.tag==="button"&&n.words===label).handlers.click();
   nodes().find(n=>n.placeholder==="/полный/путь").value="/home/demo/file";
   nodes().filter(n=>n.type==="checkbox").forEach((n,i)=>n.checked=i===0);
   await click("Запросить доступ");
   assert.equal(calls.at(-1).operation,"toolchain-request");assert.equal(grant,null);
   accept=true;await click("Запросить доступ");assert.equal(grant.project,key);
   assert.deepEqual(grant.rights,{read:true,write:false,execute:false});
   await click("Отозвать");assert.equal(grant,null);
   const box=label=>nodes().find(n=>n.tag==="label"&&n.children[0]===label).children.at(-1);
   nodes().find(n=>n.placeholder==="/полный/путь").value="/home/demo/tools";
   box("Добавить весь каталог и вложенные каталоги в песочницу Host Shell (чтение / выполнение)").checked=true;
   box("Выполнение").checked=true;
   accept=false;await click("Запросить доступ");assert.equal(calls.at(-1).directory_tree,true);assert.equal(grant,null);
   accept=true;await click("Запросить доступ");assert.equal(grant.directory_tree,true);assert.deepEqual(grant.rights,{read:true,write:false,execute:true});
   const before=calls.length;box("Запись").checked=true;await click("Запросить доступ");assert.equal(calls.length,before);
   await click("Отозвать");assert.equal(grant,null);

 }finally{for(const k of ["document","location","history","window","fetch"])delete globalThis[k];}
});
test("Host Shell requires fresh review after failure and Dispatch uses the displayed revision",async()=>{
 const root=new Element("div"), key="c".repeat(16), calls=[];
 const project={key,root:"/home/demo/project",sessions:{},shared:true};
 let accept=false;
 Object.assign(globalThis,{document:{createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}},
   location:{hash:"#owner="+owner,pathname:"/"},history:{replaceState(){}},window:{confirm:()=>accept},
   fetch:async(_,r)=>{
    const data=JSON.parse(r.body);calls.push(data);
    switch(data.operation){
      case "catalog":return Response.json({projects:[project],qemu:{capabilities:{host_command:true,dispatch_queue:true},vms:[],errors:[]}});
      case "toolchain-list":return Response.json({grants:[]});
      case "toolchain-request":return Response.json({request:{...data,id:"new"}});
      case "toolchain-approve":return Response.json({});
      case "host-command-prepare":return Response.json({ticket:"once",review:data.spec});
      case "host-command-cancel":return Response.json({status:"cancelled"});
      case "host-command-run":return Response.json({status:"failed",stderr:"<untrusted>",stdout:""});
      case "dispatch-queue":{
        const scopes=[{scope:"scope",parent:"leader",active_count:0,active_limit:4}];
        return Response.json({revision:17,scopes,tasks:[]});
      }
      default:throw Error("unexpected operation");
    }
   }});
 try{
   await mountFixture();
   const nodes=()=>[...root.all()];
   const click=label=>nodes().find(n=>n.tag==="button"&&n.words===label).handlers.click();
   await click("Подготовить команду");await click("Подтвердить один запуск");
   assert.equal(calls.at(-1).operation,"host-command-prepare");
   accept=true;await click("Подтвердить один запуск");
   assert.equal(calls.at(-1).ticket,"once");
   await click("Подготовить новый запрос");assert.equal(calls.filter(c=>c.operation==="host-command-run").length,1);
   await click("Отменить");
   const program=nodes().find(n=>n.placeholder==="/bin/cat");
   program.value="/home/demo/tool";
   await click("Подготовить команду");await click("Запросить на один запуск");
   assert.deepEqual(calls.at(-2).rights,{read:true,write:false,execute:true});
   assert.equal(calls.at(-1).operation,"toolchain-approve");
   assert.equal(program.value,"grant:new");assert.equal(calls.filter(c=>c.operation==="host-command-run").length,1);
   await click("Paseo");await click("Обновить очередь");await click("leader · 0/4");
   nodes().find(n=>n.placeholder==="Название задачи").value="Test";
   nodes().find(n=>n.tag==="textarea").value="Offline";
   await click("Добавить в очередь");
   assert.deepEqual(calls.find(c=>c.request?.op==="create").request,{project:key,op:"create",scope:"scope",expected_revision:17,title:"Test",prompt:"Offline",reasoning:"medium"});
 }finally{for(const k of ["document","location","history","window","fetch"])delete globalThis[k];}
});
test("approved proxy has separate review, one boot, generation-specific revocation",async()=>{
 const root=new Element("div"),name="lyra-qemu-test",calls=[];
 const vm={name,state:"Stopped",cpus:2,memory_mib:4096,disk_gib:16,mounts:[],proxy_supported:true};
 const all={projects:[],qemu:{capabilities:{approved_proxy:true},vms:[vm],errors:[]}};
 let allow=false,route;
 Object.assign(globalThis,{document:{createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}},
   location:{hash:"#owner="+owner,pathname:"/"},history:{replaceState(){}},window:{confirm:()=>allow},
   fetch:async(_,r)=>{
    const data=JSON.parse(r.body);calls.push(data);
    if(data.operation==="qemu-proxy-prepare"){
      route=data.route;
      return Response.json({name,ticket:"f".repeat(32),review:{route,guest:"http://127.0.0.1:3128",upstream:"127.0.0.1",single_boot:true}});
    }
    if(data.operation==="qemu-proxy-start"){
     vm.state="Running";vm.approved_proxy={generation:9,route,guest:"http://127.0.0.1:3128",status:"listening",connected:1,active:0,failed:1,denied:1};
    }
    if(data.operation==="qemu-proxy-revoke")vm.approved_proxy=null;
    return Response.json(all);
   }});
 try{
  await mountFixture();
  const nodes=()=>[...root.all()];
  const click=label=>nodes().find(n=>n.tag==="button"&&n.words===label).handlers.click();
  await click("Виртуальные машины");
  nodes().find(n=>n.placeholder==="service.example").value="Service.Example";
  await click("Проверить параметры");
  assert.deepEqual(route,{protocol:"http",proxy_port:3128,destination:"service.example",port:443});
  await click("Подтвердить и запустить VM");
  assert.equal(calls.at(-1).operation,"qemu-proxy-prepare");
  assert(!nodes().some(n=>n.tag==="button"&&n.words==="Подтвердить и запустить VM"));
  assert(root.words.includes("Запуск не разрешён"));
  allow=true;await click("Проверить параметры");await click("Подтвердить и запустить VM");
  assert.deepEqual(calls.at(-2),{operation:"qemu-proxy-start",name,ticket:"f".repeat(32)});
  assert(root.words.includes("Служба слушает в VM"));
  await click("Закрыть канал и отозвать доступ");
  assert.deepEqual(calls.at(-2),{operation:"qemu-proxy-revoke",name,generation:9});
  assert(root.words.includes("Прокси отключён"));
 }finally{for(const k of ["document","location","history","window","fetch"])delete globalThis[k];}
});

test("authenticated proxy review hides credentials and binds multiple destinations",async()=>{
 const root=new Element("div"),name="lyra-qemu-test",calls=[];
 const vm={name,state:"Stopped",cpus:2,memory_mib:4096,disk_gib:16,mounts:[],proxy_supported:true};
 const all={projects:[],qemu:{capabilities:{approved_proxy:true},vms:[vm],errors:[]}};
 let allow=false,route,publicRoute;
 Object.assign(globalThis,{document:{createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}},
   location:{hash:"#owner="+owner,pathname:"/"},history:{replaceState(){}},window:{confirm:()=>allow},
   fetch:async(_,r)=>{
    const data=JSON.parse(r.body);calls.push(data);
    if(data.operation==="qemu-proxy-prepare"){
      route=data.route;const {credentials,...safe}=route;publicRoute={...safe,authenticated:true};
      return Response.json({name,ticket:"f".repeat(32),review:{route:publicRoute,guest:"socks5h://127.0.0.1:1080",upstream:"203.0.113.42",single_boot:true}});
    }
    if(data.operation==="qemu-proxy-start"){
     vm.state="Running";vm.approved_proxy={generation:9,route:publicRoute,guest:"socks5h://127.0.0.1:1080",status:"listening",connected:1,active:0,failed:1,denied:1};
    }
    if(data.operation==="qemu-proxy-revoke")vm.approved_proxy=null;
    return Response.json(all);
   }});
 try{
  await mountFixture();
  const nodes=()=>[...root.all()];
  const click=label=>nodes().find(n=>n.tag==="button"&&n.words===label).handlers.click();
  await click("Виртуальные машины");
  nodes().find(n=>n.placeholder==="service.example").value="Service.Example";
  nodes().find(n=>n.tag==="select"&&n.words.includes("SOCKS5")).value="socks5";
  nodes().find(n=>n.placeholder==="127.0.0.1").value="203.0.113.42";
  nodes().find(n=>n.placeholder==="other.example:443, assets.example:443").value="assets.example:8443";
  nodes().find(n=>n.tag==="label"&&n.words.includes("Логин SOCKS5")).children.find(n=>n.tag==="input").value="user";
  nodes().find(n=>n.type==="password").value="dummy-private";
  await click("Проверить параметры");
  assert.deepEqual(route,{protocol:"socks5",proxy_port:3128,destination:"service.example",port:443,proxy_host:"203.0.113.42",additional:[{destination:"assets.example",port:8443}],credentials:{username:"user",password:"dummy-private"}});
  assert(!root.words.includes("dummy-private"));assert(root.words.includes("assets.example:8443"));
  await click("Подтвердить и запустить VM");
  assert.equal(calls.at(-1).operation,"qemu-proxy-prepare");
  assert(!nodes().some(n=>n.tag==="button"&&n.words==="Подтвердить и запустить VM"));
  assert(root.words.includes("Запуск не разрешён"));
  allow=true;await click("Проверить параметры");await click("Подтвердить и запустить VM");
  assert.deepEqual(calls.at(-2),{operation:"qemu-proxy-start",name,ticket:"f".repeat(32)});
  assert(root.words.includes("Служба слушает в VM"));
  await click("Закрыть канал и отозвать доступ");
  assert.deepEqual(calls.at(-2),{operation:"qemu-proxy-revoke",name,generation:9});
  assert(root.words.includes("Прокси отключён"));
 }finally{for(const k of ["document","location","history","window","fetch"])delete globalThis[k];}
});

test("Host Shell stop stays usable while busy and a late stop cannot overwrite completion",async()=>{
 const root=new Element("div"),key="c".repeat(16),calls=[];
 let finish,answer,seq=0;
 Object.assign(globalThis,{document:{createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}},
  location:{hash:"#owner="+owner,pathname:"/"},history:{replaceState(){}},window:{confirm:()=>true},
  fetch:async(_,r)=>{
   const data=JSON.parse(r.body);calls.push(data);
   switch(data.operation){
    case "catalog":return Response.json({projects:[{key,root:"/home/demo/project",sessions:{},shared:true}],qemu:{capabilities:{host_command:true},vms:[],errors:[]}});
    case "host-command-prepare":return Response.json({ticket:"run"+(++seq),review:data.spec});
    case "host-command-run":return new Promise(resolve=>{finish=status=>resolve(Response.json({status,stdout:"partial",stderr:""}));});
    case "host-command-stop":return new Promise(resolve=>{answer=ok=>resolve(ok?Response.json({status:"cancelled"}):Response.json({error:"late"},{status:409}));});
    default:throw Error(data.operation);
   }
  }});
 try{
  await mountFixture();
  const find=s=>[...root.all()].find(n=>n.tag==="button"&&n.words===s);
  const click=s=>find(s).handlers.click();
  for(const cancelled of [true,false]){
   await click("Подготовить команду");
   const run=click("Подтвердить один запуск");
   await new Promise(resolve=>setImmediate(resolve)); // Wait for the confirmation promise, not for the pending run.
   const stop=click("Остановить команду");
   assert.deepEqual(calls.at(-1),{operation:"host-command-stop",name:"",project:key,ticket:"run"+seq});
   assert(find("Остановить команду").disabled);
   await click("Подготовить команду");assert.equal(calls.at(-1).operation,"host-command-stop");
   if(cancelled){
    answer(true);await stop;finish("cancelled");await run;
    assert(root.words.includes("Команда остановлена владельцем"));assert(root.words.includes("partial"));
    assert(!find("Использовать stdout как первый вход"));
   }else{
    finish("complete");await run;answer(false);await stop;
    assert(root.words.includes("Завершение · complete"));assert(!root.words.includes("Остановка не подтверждена"));
   }
   assert(!find("Остановить команду"));
  }
  assert.equal(calls.filter(c=>c.operation==="host-command-run").length,2);
 }finally{for(const k of ["document","location","history","window","fetch"])delete globalThis[k];}
});


test("proxy approval fails closed after edits, newer VM review, invalid echo or expiry", async()=>{
 const root=new Element("div"), names=["lyra-qemu-test","lyra-qemu-other"],calls=[],realNow=Date.now;
 const all={projects:[],qemu:{capabilities:{approved_proxy:true},vms:names.map(name=>({name,state:"Stopped",cpus:2,memory_mib:4096,disk_gib:16,mounts:[],proxy_supported:true})),errors:[]}};
 let expireWhileConfirming=false,wrong=false,hold=null,now=1000000,dialogCount=0,denyStart=false;
 Date.now=()=>now;
 Object.assign(globalThis,{document:{createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}},
   location:{hash:"#owner="+owner,pathname:"/"},history:{replaceState(){}},window:{confirm:()=>{dialogCount++;if(expireWhileConfirming)now+=120000;return true;}},
   fetch:async(_,r)=>{
     const data=JSON.parse(r.body);calls.push(data);
     if(data.operation==="qemu-proxy-prepare"){
       const answer=Response.json({name:data.name,ticket:"f".repeat(32),review:{route:{...data.route,...(wrong?{port:1}:{})},guest:"http://127.0.0.1:3128",upstream:"127.0.0.1",single_boot:true}});
       if(hold)await hold.promise;
       return answer;
     }
     if(data.operation==="qemu-proxy-start"&&denyStart)return Response.json({error:"Проверка устарела"},{status:409});
     return Response.json(all);
   }});
 try{
   await mountFixture();
   const nodes=()=>[...root.all()],buttons=label=>nodes().filter(n=>n.tag==="button"&&n.words===label);
   const click=(label,i=0)=>{const b=buttons(label)[i];assert(b,label);return b.handlers.click();};
   const destination=i=>nodes().filter(n=>n.placeholder==="service.example")[i];
   const starts=()=>calls.filter(c=>c.operation==="qemu-proxy-start").length;
   await click("Виртуальные машины");destination(0).value="service.example";destination(1).value="other.example";
   const prepare=async(i=0)=>click("Проверить параметры",i);
   const confirm=()=>buttons("Подтвердить и запустить VM")[0];
   await prepare();const old=confirm();destination(0).value="changed.example";destination(0).handlers.input?.();
   assert(!confirm());await old.handlers.click();assert.equal(starts(),0);assert.equal(dialogCount,0);
   await prepare();const obsolete=confirm();await prepare(1);assert.equal(buttons("Подтвердить и запустить VM").length,1);await obsolete.handlers.click();assert.equal(starts(),0);
   await prepare();now+=120000;await click("Подтвердить и запустить VM");assert(!confirm());assert.equal(starts(),0);assert.equal(dialogCount,0);
   await prepare();expireWhileConfirming=true;await click("Подтвердить и запустить VM");assert(!confirm());assert.equal(starts(),0);assert.equal(dialogCount,1);expireWhileConfirming=false;
   wrong=true;await prepare();assert(!confirm());assert(root.words.includes("Некорректная проверка прокси"));wrong=false;
   let release;hold={promise:new Promise(resolve=>release=resolve)};
   const pending=prepare();destination(0).value="after.example";destination(0).handlers.input?.();release();await pending;hold=null;assert(!confirm());assert.equal(starts(),0);
   await prepare();denyStart=true;await click("Подтвердить и запустить VM");assert(!confirm());assert.equal(starts(),1);assert(root.words.includes("409"));
   assert.equal(calls.at(-1).operation,"qemu-proxy-start");
 }finally{Date.now=realNow;for(const k of ["document","location","history","window","fetch"])delete globalThis[k];}
});

test("Paseo data-only Host Shell proposal codec is identical to Runtime import",async()=>{
 const {hostShellProposal,parseHostShellProposal}=await import("./app.js");
 const {hostShellProposal:plugin}=await import("../paseo-host-shell-request-plugin/shared/proposal.mjs");
 const base={version:1,type:"host-shell-proposal",status:"draft-not-executed",
  source:{agent:"fixture-agent",workspace:"fixture-workspace",cwd:"/home/ubuntu/projects/demo"},
  spec:{program:"/bin/cat",args:["input0","a b"],inputs:["src/data file.txt"]}};
 assert.deepEqual(plugin(base),base);assert.deepEqual(hostShellProposal(base),base);
 assert.deepEqual(parseHostShellProposal(JSON.stringify(base)),base);
 for(const program of ["fixture-tool","cargo","python3","cat"]){
  const v={...base,spec:{...base.spec,program}};
  assert.deepEqual(plugin(v),v);assert.deepEqual(hostShellProposal(v),v);assert.deepEqual(parseHostShellProposal(JSON.stringify(v)),v);
 }
 for(const wrong of [
  {...base,status:"approved"},{...base,ticket:"fake"},{...base,source:{...base.source,owner:"fake"}},
  {...base,source:{...base.source,cwd:"/a/../project"}},{...base,source:{...base.source,workspace:null}},
  {...base,spec:{...base.spec,program:"grant:opaque"}},{...base,spec:{...base.spec,program:"../tool"}},{...base,spec:{...base.spec,program:"/opt/tool"}},{...base,spec:{...base.spec,program:"tool;whoami"}},{...base,spec:{...base.spec,program:"/usr/bin/../evil"}},
  {...base,spec:{...base.spec,inputs:["/home/private"]}},{...base,spec:{...base.spec,inputs:["../other"]}},
  {...base,spec:{...base.spec,inputs:[".git/config"]}},{...base,spec:{...base.spec,inputs:["a","a"]}},
  {...base,spec:{...base.spec,args:["abc\u202e"]}},{...base,spec:{...base.spec,args:["\n"]}},
  {...base,spec:{...base.spec,args:Array(65).fill("a")}}, {...base,spec:{...base.spec,command:"printf bypass"}},
 ]){assert.equal(plugin(wrong),null);assert.equal(hostShellProposal(wrong),null);assert.equal(parseHostShellProposal(JSON.stringify(wrong)),null);}
 assert.equal(parseHostShellProposal("not JSON"),null);assert.equal(parseHostShellProposal(" ".repeat(32001)),null);
});

test("sequence proposals preserve every step and reject invalid references or authority",async()=>{
 const {hostShellProposal,vmShellProposalView}=await import("./app.js");
 const {hostShellProposal:plugin}=await import("../paseo-host-shell-request-plugin/shared/proposal.mjs");
 const {queueProposal}=await import("../paseo-host-shell-request-plugin/server/binding.mjs");
 const a={program:"cat",args:["input0"],inputs:["first.txt"]},b={program:"uniq",args:["input0"],inputs:["step:1"]};
 const base={version:1,type:"host-shell-proposal",status:"draft-not-executed",source:{agent:"agent",workspace:"workspace",cwd:"/home/ubuntu/projects/project"}};
 const expected={vm:"lyra-qemu-test",generation:1,project:"a".repeat(16),target:base.source.cwd};
 const view=spec=>vmShellProposalView({source:"unverified-vm-workload",source_chat_verified:false,execution_supported:false,...expected,requests:[{request_id:"b".repeat(32),status:"draft-not-executed",spec}],remaining:15},expected);
 const spec={steps:[a,b]};
 for(const f of [plugin,hostShellProposal,queueProposal])assert.deepEqual(f({...base,spec}),{...base,spec});
 assert.deepEqual(view(spec).requests[0].spec,spec);
 for(const bad of [{steps:[a]},{steps:[b,a]},{steps:Array(7).fill(a)},{...a,steps:[a,b]},
    {steps:[a,{...b,inputs:["step:0"]}]},{steps:[a,{...b,inputs:["step:2"]}]},{steps:[a,{...b,inputs:["step:01"]}]},
    {steps:[a,{...b,inputs:["step:1","step:1"]}]},{steps:[a,{...b,inputs:["stdout:bad"]}]},
    {steps:[a,{...b,program:"grant:bad"}]},{steps:[a,{...b,inputs:["/private/file"]}]},
    {steps:[a,{...b,ticket:"fake"}]},{steps:[a,["uniq",[],["step:1"]]]},{steps:[a,{...b,args:Array(65).fill("a")}]}]){
   for(const f of [plugin,hostShellProposal,queueProposal])assert.equal(f({...base,spec:bad}),null);
   assert.equal(view(bad),null);
 }
});

test("Paseo Host Shell import has no authority; owner must choose mapping, prepare and confirm",async()=>{
 const root=new Element("div"),calls=[],key="a".repeat(16);
 const project={root:"/Users/local/fixture",key,shared:true,sessions:{}};
 const all={projects:[project],qemu:{capabilities:{host_command:true},vms:[],errors:[]}};
 globalThis.document={createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}};
 let decision=false,questions=[];
 globalThis.window={confirm:text=>(questions.push(text),decision)};globalThis.confirm=window.confirm;
 globalThis.location={hash:"#owner="+owner,pathname:"/"};globalThis.history={replaceState(){}};
 globalThis.fetch=async(path,r)=>{const v=JSON.parse(r.body);calls.push(v);
  switch(v.operation){
   case "host-command-prepare":return Response.json({ticket:"confirmed-once",review:v.spec});
   case "host-command-run":return Response.json({status:"complete",exit:0,stdout:"synthetic",stderr:""});
   case "host-command-cancel":return Response.json({status:"cancelled"});
   default:return Response.json(all);
  }
 };
 try{
  await mountFixture();
  const find=label=>[...root.all()].find(n=>n.tag==="button"&&n.words===label);
  const click=async label=>{const b=find(label);assert(b,label);await b.handlers.click();};
  const getField=text=>{
   const n=[...root.all()].find(n=>n.tag==="label"&&n.children[0]===text);assert(n,text);return n.children[1];
  };
  const draft=getField("JSON запроса Host Shell"),program=getField("Программа или путь");
  const proposal={version:1,type:"host-shell-proposal",status:"draft-not-executed",
    source:{agent:"fixture-agent",workspace:"fixture-workspace",cwd:"/home/ubuntu/projects/demo"},
    spec:{program:"/usr/bin/tail",args:["-r","input0"],inputs:["data.txt"]}};
  const initial=calls.length;
  draft.value=JSON.stringify({...proposal,owner:"forged"});
  await click("Загрузить запрос Host Shell");assert.equal(calls.length,initial);assert.equal(program.value,"/bin/cat");
  draft.value=JSON.stringify(proposal);
  await click("Загрузить запрос Host Shell");assert.equal(program.value,"/bin/cat");assert.equal(calls.length,initial);
  assert(questions.at(-1).includes(proposal.source.cwd));assert(questions.at(-1).includes(project.root));
  decision=true;await click("Загрузить запрос Host Shell");assert.equal(program.value,proposal.spec.program);
  assert.equal(getField("Аргументы JSON").value,JSON.stringify(proposal.spec.args));
  assert.equal(getField("Входы по одному на строку. Путь из предпросмотра проекта, полный путь для запроса или grant:ID").value,"data.txt");
  assert.equal(calls.length,initial);assert(!find("Подтвердить один запуск"));
  await click("Подготовить команду");assert.deepEqual(calls.at(-1),{name:"",operation:"host-command-prepare",project:key,spec:proposal.spec});
  const afterPrepare=calls.length;
  draft.value=JSON.stringify({...proposal,spec:{program:"/bin/cat",args:[],inputs:[]}});
  await click("Загрузить запрос Host Shell");assert.equal(calls.length,afterPrepare);assert.equal(program.value,proposal.spec.program);
  decision=false;await click("Подтвердить один запуск");assert.equal(calls.length,afterPrepare);
  decision=true;await click("Подтвердить один запуск");
  assert.deepEqual(calls.at(-1),{name:"",operation:"host-command-run",project:key,ticket:"confirmed-once"});
  assert.equal(calls.filter(v=>v.operation==="host-command-run").length,1);
  assert(root.words.includes("synthetic"));
  const sequence={steps:[proposal.spec,{program:"/usr/bin/uniq",args:["input0"],inputs:["step:1"]}]};
  const beforeSequence=calls.length;
  draft.value=JSON.stringify({...proposal,spec:sequence});
  await click("Загрузить запрос Host Shell");
  assert.equal(calls.length,beforeSequence);
  const fields=[...root.all()].filter(n=>n.tag==="label"&&n.children[0]==="Программа или путь");
  assert.deepEqual(fields.map(n=>n.children[1].value),["/usr/bin/tail","/usr/bin/uniq"]);
  await click("Подготовить команду");assert.deepEqual(calls.at(-1),{name:"",operation:"host-command-prepare",project:key,spec:sequence});
  assert(find("Подтвердить весь план"));assert.equal(calls.filter(v=>v.operation==="host-command-run").length,1);
  await click("Отменить");assert.equal(calls.at(-1).operation,"host-command-cancel");

 }finally{for(const k of ["document","window","confirm","location","history","fetch"])delete globalThis[k];}
});

test("owner inbox list rejects forged scopes, source, authority and non-ASCII input",async()=>{
 const {hostShellInboxView}=await import("./app.js"),key="a".repeat(16),source={agent:"fixture",workspace:"work",cwd:"/Users/local/fixture"},project={key,root:source.cwd,shared:true};
 const proposal={version:1,type:"host-shell-proposal",status:"draft-not-executed",source,spec:{program:"/bin/cat",args:["input0"],inputs:["data.txt"]}};
 const entry={request_id:"f".repeat(32),proposal},row={scope:"b".repeat(32),project:key,source,requests:[entry],remaining:15};
 const reply={execution_supported:false,scopes:[row]};assert.deepEqual(hostShellInboxView(reply,project),reply.scopes);
 for(const malformed of [
  {...reply,execution_supported:true},{...reply,token:"fake"},{...reply,scopes:[row,row]},
  {...reply,scopes:[{...row,project:"c".repeat(16)}]},{...reply,scopes:[{...row,scope:"wrong"}]},
  {...reply,scopes:[{...row,source:{...source,cwd:"/home/ubuntu/projects/fixture"}}]},
  {...reply,scopes:[{...row,remaining:16}]},{...reply,scopes:[{...row,requests:[entry,entry]}]},
  {...reply,scopes:[{...row,requests:[{...entry,proposal:{...proposal,source:{...source,agent:"other"}}}]}]},
  {...reply,scopes:[{...row,requests:[{...entry,proposal:{...proposal,spec:{...proposal.spec,args:["привет"]}}}]}]},
  {...reply,scopes:[{...row,requests:[{...entry,proposal:{...proposal,ticket:"fake"}}]}]},
 ])assert.equal(hostShellInboxView(malformed,project),null);
 assert.equal(hostShellInboxView(reply,{...project,shared:false}),null);
 assert.equal(hostShellInboxView(reply,{...project,root:"/Users/local/other"}),null);
});

test("local Host Shell inbox is explicit, project-scoped and copies only a fresh selected draft",async()=>{
 const root=new Element("div"),calls=[],questions=[],key="a".repeat(16),scope="b".repeat(32);
 const project={root:"/Users/local/fixture",key,shared:true,sessions:{}},other={root:"/Users/local/other",key:"d".repeat(16),shared:false,sessions:{}};
 const all={projects:[project,other],qemu:{capabilities:{host_command:true,host_shell_proposal_inbox:true},vms:[],errors:[]}};
 const source={agent:"fixture-agent",workspace:"fixture-workspace",cwd:project.root};
 const proposal=spec=>({version:1,type:"host-shell-proposal",status:"draft-not-executed",source,spec});
 const first={request_id:"1".repeat(32),proposal:proposal({program:"/bin/cat",args:["input0"],inputs:["first.txt"]})};
 const second={request_id:"2".repeat(32),proposal:proposal({program:"/usr/bin/tail",args:["-r","input0"],inputs:["second.txt"]})};
 let allow=false,bound=false,pending=[],badList=false,changeWhileConfirming=false;
 Object.assign(globalThis,{document:{createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}},
  location:{hash:"#owner="+owner,pathname:"/"},history:{replaceState(){}},window:{confirm:text=>{questions.push(text);if(changeWhileConfirming)pending=[second];return allow;}},
  fetch:async(_,r)=>{const v=JSON.parse(r.body);calls.push(v);
    if(v.operation==="shell-proposal-inbox"){
      const x=v.request;assert.equal(v.name,"");assert.equal(x.project,key);
      if(x.op==="bind"){assert.deepEqual(x.source,source);bound=true;return Response.json({status:"bound-not-executable",scope,execution_supported:false});}
      if(x.op==="list"){return Response.json({execution_supported:badList,scopes:bound?[{scope,project:key,source,requests:pending,remaining:14}]:[]});}
      if(x.op==="dismiss"){assert.equal(x.scope,scope);pending=pending.filter(p=>p.request_id!==x.request_id);return Response.json({status:"dismissed-not-executed",execution_supported:false});}
      if(x.op==="revoke"){assert.equal(x.scope,scope);bound=false;pending=[];return Response.json({status:"revoked",execution_supported:false});}
      throw Error("unexpected inbox operation");
    }
    if(v.operation==="host-command-prepare")return Response.json({ticket:"fixture-plan",review:v.spec});
    if(v.operation==="host-command-cancel")return Response.json({status:"cancelled"});
    if(v.operation==="host-command-run")return Response.json({status:"complete",exit:0,stdout:"done",stderr:""});
    assert.equal(v.operation,"catalog");return Response.json(all);
  }});
 try{
  await mountFixture();
  const nodes=()=>[...root.all()],buttons=label=>nodes().filter(n=>n.tag==="button"&&n.words===label);
  const click=(label,i=0)=>{const b=buttons(label)[i];assert(b,label);return b.handlers.click();};
  const field=label=>nodes().find(n=>n.tag==="label"&&n.children[0]===label)?.children[1];
  const requests=()=>calls.filter(v=>v.operation==="shell-proposal-inbox").map(v=>v.request);
  const host=()=>calls.filter(v=>v.operation.startsWith("host-command-")||v.operation.startsWith("toolchain-"));
  const program=field("Программа или путь");
  assert.equal(buttons("Связать локальный источник").length,1);assert.equal(field("Физический корень проекта (cwd)").value,project.root);assert.equal(field("Физический корень проекта (cwd)").readOnly,true);
  field("Локальный Agent ID").value=source.agent;field("Локальный Workspace ID").value=source.workspace;
  await click("Связать локальный источник");assert.equal(requests().length,0);assert(questions.at(-1).includes(project.root));assert(questions.at(-1).includes(source.workspace));
  allow=true;await click("Связать локальный источник");assert.deepEqual(requests(),[{op:"bind",project:key,source},{op:"list",project:key}]);assert(root.words.includes(scope));assert.equal(host().length,0);
  pending=[first,second];await click("Обновить локальные запросы");assert.equal(buttons("Загрузить запрос в Host Shell").length,2);
  allow=false;await click("Загрузить запрос в Host Shell",1);assert.equal(program.value,"/bin/cat");assert.equal(host().length,0);assert(questions.at(-1).includes(second.request_id));
  allow=true;await click("Загрузить запрос в Host Shell",1);assert.equal(program.value,second.proposal.spec.program);assert.equal(field("Аргументы JSON").value,JSON.stringify(second.proposal.spec.args));assert.equal(field("Входы по одному на строку. Путь из предпросмотра проекта, полный путь для запроса или grant:ID").value,"second.txt");assert.equal(host().length,0);assert.equal(pending.length,2);
  assert(!buttons("Подтвердить один запуск").length);await click("Подготовить команду");assert.deepEqual(calls.at(-1),{name:"",operation:"host-command-prepare",project:key,spec:second.proposal.spec});
  const attempted=requests().length;await click("Загрузить запрос в Host Shell",0);assert.equal(requests().length,attempted);assert.equal(program.value,second.proposal.spec.program);
  await click("Отменить");
  // Another owner session removed the displayed request; stale button cannot import it.
  pending=[second];const stale=buttons("Загрузить запрос в Host Shell")[0];await stale.handlers.click();assert.equal(program.value,second.proposal.spec.program);assert(root.words.includes("больше не доступен"));
  // Another tab can dismiss during the owner confirmation dialog itself.
  pending=[first,second];await click("Обновить локальные запросы");changeWhileConfirming=true;await click("Загрузить запрос в Host Shell",0);changeWhileConfirming=false;assert(root.words.includes("больше не доступен"));assert.equal(program.value,second.proposal.spec.program);
  badList=true;await click("Обновить локальные запросы");assert(!buttons("Загрузить запрос в Host Shell").length);assert(root.words.includes("Некорректный список"));badList=false;
  pending=[first,second];await click("Обновить локальные запросы");allow=false;const before=requests().length;await click("Убрать запрос",0);assert.equal(requests().length,before);allow=true;await click("Убрать запрос",0);
  assert.deepEqual(requests().at(-2),{op:"dismiss",project:key,scope,request_id:first.request_id});assert.equal(pending.length,1);
  allow=false;const beforeRevoke=requests().length;await click("Отозвать связку");assert.equal(requests().length,beforeRevoke);allow=true;await click("Отозвать связку");assert.deepEqual(requests().at(-2),{op:"revoke",project:key,scope});assert(!bound);assert(root.words.includes("Связок нет"));
  assert.deepEqual(host().map(v=>v.operation),["host-command-prepare","host-command-cancel"]);
  // Revoke/dismiss do not execute or cancel the owner's copied draft; only the
  // usual explicit Prepare/Confirm path runs it and never grants rights.
  await click("Подготовить команду");allow=false;await click("Подтвердить один запуск");assert.equal(host().filter(v=>v.operation==="host-command-run").length,0);
  allow=true;await click("Подтвердить один запуск");assert.equal(host().filter(v=>v.operation==="host-command-run").length,1);assert.equal(host().filter(v=>v.operation.startsWith("toolchain-")).length,0);
  all.qemu.capabilities.host_shell_proposal_inbox=false;await click([...root.all()].find(n=>n.attrs?.["aria-current"]==="page").words);assert(!buttons("Связать локальный источник").length);assert(!buttons("Обновить локальные запросы").length);
 }finally{for(const k of ["document","location","history","window","fetch"])delete globalThis[k];}
});

test('VM Host Shell draft view requires exact owner context and no chat attribution',async()=>{
 const {vmShellProposalView}=await import('./app.js');
 const expected={vm:'lyra-qemu-demo',generation:42,project:'a'.repeat(16),target:'/home/ubuntu/projects/project'};
 const spec={program:'/usr/bin/tail',args:['-r','input0'],inputs:['file with spaces.txt']};
 const row={request_id:'b'.repeat(32),status:'draft-not-executed',spec};
 const reply={source:'unverified-vm-workload',source_chat_verified:false,execution_supported:false,...expected,requests:[row],remaining:15};
 const view=vmShellProposalView(reply,expected);assert(view);
 assert.equal(view.executionSupported,false);assert.equal(view.requests[0].status,'draft-not-executed');assert.deepEqual(view.requests[0].spec,spec);
 assert.notEqual(view.requests[0].spec,spec);assert.notEqual(view.requests[0].spec.args,spec.args);
 const named={...spec,program:"fixture-tool"};
 assert.deepEqual(vmShellProposalView({...reply,requests:[{...row,spec:named}]},expected).requests[0].spec,named);
 assert.match(view.title,/lyra-qemu-demo/);assert.match(view.contextLabel,/Поколение 42/);assert(view.contextLabel.includes(expected.project));assert(view.contextLabel.includes(expected.target));
 assert.match(view.sourceLabel,/Непроверенный процесс VM/);assert.match(view.sourceLabel,/Чат или агент не установлен/);assert.match(view.notice,/не запускает команды/);
 assert.equal(vmShellProposalView(reply),null);
 for(const changed of [{vm:'lyra-qemu-other'},{generation:43},{project:'c'.repeat(16)},{target:'/home/ubuntu/projects/other'}]){
  assert.equal(vmShellProposalView(reply,{...expected,...changed}),null);assert.equal(vmShellProposalView({...reply,...changed},expected),null);
 }
 for(const invalid of [{vm:'lyra-qemu-INVALID'},{generation:0},{generation:2**53},{generation:42.5},{generation:'42'},{project:'A'.repeat(16)},{target:'/home/ubuntu/projects/../escape'},{target:'/home/ubuntu/projects/a/b'},{target:'/home/ubuntu/projects/\u202eabc'}]){
  assert.equal(vmShellProposalView({...reply,...invalid},{...expected,...invalid}),null);
 }
 for(const forged of [{source:'verified-agent'},{source_chat_verified:true},{execution_supported:true},{agent:'fake'},{chat_id:'fake'},{scope:'fake'},{pid:123},{token:'fake'},{credentials:'fake'},{remaining:16},{requests:[row,row]},{requests:Array(5).fill(row)},{requests:[{...row,status:'approved'}]},{requests:[{...row,ticket:'fake'}]},{requests:[{...row,request_id:'bad'}]}]){
  assert.equal(vmShellProposalView({...reply,...forged},expected),null);
 }
 for(const bad of [{program:'grant:secret'},{program:'/bin/../sh'},{program:'../tool'},{program:'/opt/tool'},{program:'tool;whoami'},{args:['\n']},{args:['русский']},{args:Array(65).fill('a')},{args:Array(1)},{args:['a'.repeat(2049)]},{inputs:['/private/file']},{inputs:['../file']},{inputs:['.env']},{inputs:['file','file']},{inputs:Array(1)},{inputs:['a\\b']},{approved:true}]){
  assert.equal(vmShellProposalView({...reply,requests:[{...row,spec:{...spec,...bad}}]},expected),null);
 }
 const unicodeTarget='/home/ubuntu/projects/Проект';assert(vmShellProposalView({...reply,target:unicodeTarget},{...expected,target:unicodeTarget}));
 assert(vmShellProposalView({...reply,requests:[],remaining:16},expected));
 // No generic unscoped proposal endpoint exists.
 const send=()=>{throw Error('must not send');};await assert.rejects(client(token,owner,send)('vm-shell-proposal-inbox','',{}),/Нет доступа/);
});

test("owner VM draft UI only admits explicit generation-scoped proposal operations",async()=>{
 const {vmProposalProjects,vmProposalContext}=await import("./app.js");
 const name="lyra-qemu-test",key="a".repeat(16),other="b".repeat(16),target="/home/ubuntu/projects/project";
 const project={key,root:"/Users/local/project",target,shared:true};
 const vm={name,state:"Stopped",cpus:2,memory_mib:4096,disk_gib:16,mounts:[{key,mode:"read-only",filters:{private:true}},{key:other,mode:"read-write",filters:{private:true}}],shell_proposal:null};
 const all={projects:[{key:other,root:"/Users/local/private",target:"/home/ubuntu/projects/private",shared:false},project],qemu:{capabilities:{vm_shell_proposals:false,host_command:true},vms:[vm],errors:[]}};
 const binding={status:"bound-not-executable",source:"unverified-vm-workload",generation:41,project:key,execution_supported:false};
 assert.deepEqual(vmProposalProjects(all,vm),[]);all.qemu.capabilities.vm_shell_proposals=true;
 assert.deepEqual(vmProposalProjects(all,vm),[{key,root:project.root,target,mode:"read-only"}]);
 assert.equal(vmProposalContext(all,vm),null);
 for(const invalid of [{...binding,generation:0},{...binding,generation:2**53},{...binding,execution_supported:true},{...binding,chat_id:"fake"},{...binding,project:other}])
   assert.equal(vmProposalContext(all,{...vm,state:"Running",shell_proposal:invalid}),null);
 assert.deepEqual(vmProposalContext(all,{...vm,state:"Running",shell_proposal:binding}),{vm:name,generation:41,project:key,target,root:project.root,mode:"read-only"});
 assert.deepEqual(vmProposalProjects(all,{...vm,mounts:[vm.mounts[0],vm.mounts[0]]}),[]);
 assert.deepEqual(vmProposalProjects(all,{...vm,mounts:[{...vm.mounts[0],filters:{private:false}}]}),[]);
 const first={request_id:"1".repeat(32),status:"draft-not-executed",spec:{program:"/bin/cat",args:["input0"],inputs:["first.txt"]}};
 const second={request_id:"2".repeat(32),status:"draft-not-executed",spec:{program:"/usr/bin/tail",args:["-r","input0"],inputs:["second.txt"]}};
 let pending=[first,second],allow=false,changeDuringConfirm=false,viewError=false,malformed=false,failCancel=false,otherTabPlan=false;
 const root=new Element("div"),calls=[],confirmations=[];
 all.qemu.capabilities.vm_shell_proposals=false;
 globalThis.document={createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}};
 globalThis.window={confirm:text=>{confirmations.push(text);if(changeDuringConfirm)vm.shell_proposal={...binding,generation:42};return allow;}};
 globalThis.location={hash:"#owner="+owner,pathname:"/"};globalThis.history={replaceState(){}};
 globalThis.fetch=async(path,r)=>{
  const v=JSON.parse(r.body);calls.push(v);
  if(v.operation==="qemu-shell-proposal-start"){vm.state="Running";vm.shell_proposal=binding;return Response.json(all);}
  if(v.operation==="qemu-shell-proposal-view"){
   if(viewError)return Response.json({error:"Mount witness unavailable"},{status:409});
   return Response.json({source:"unverified-vm-workload",source_chat_verified:false,execution_supported:false,vm:name,generation:malformed?42:41,project:key,target,requests:pending,remaining:14});
  }
  if(v.operation==="qemu-shell-proposal-result"){pending=pending.filter(p=>p.request_id!==v.request_id);return Response.json({status:"owner-result-ready",execution_supported:false});}
  if(v.operation==="qemu-shell-proposal-dismiss"){pending=pending.filter(p=>p.request_id!==v.request_id);return Response.json({status:"dismissed-not-executed",execution_supported:false});}
  if(v.operation==="qemu-shell-proposal-revoke"){vm.shell_proposal=null;return Response.json({status:"revoked",execution_supported:false});}
  if(v.operation==="host-command-prepare")return otherTabPlan?Response.json({error:"Другой план ожидает подтверждения"},{status:409}):Response.json({status:"awaiting_owner",ticket:"plan",review:v.spec});
  if(v.operation==="host-command-cancel")return failCancel?Response.json({error:"Отмена не подтверждена"},{status:409}):Response.json({status:"cancelled"});
  if(v.operation==="host-command-run")return Response.json({status:"complete",exit:0,stdout:"synthetic",stderr:""});
  return Response.json(all);
 };
 const buttons=l=>[...root.all()].filter(n=>n.tag==="button"&&n.words===l);
 const click=async(l,i=0)=>{const b=buttons(l)[i];assert(b,l);assert(!b.disabled);await b.handlers.click();};
 const fields=l=>[...root.all()].filter(n=>n.tag==="label"&&n.children[0]===l).map(n=>n.children[1]);
 const field=l=>fields(l)[0];
 const mutations=()=>calls.filter(v=>["qemu-shell-proposal-start","qemu-shell-proposal-dismiss","qemu-shell-proposal-revoke"].includes(v.operation));
 try{
  await mountFixture();
  await click("Виртуальные машины");
  assert(!buttons("Запустить VM с каналом запросов").length);assert(!buttons("Обновить запросы VM").length);
  all.qemu.capabilities.vm_shell_proposals=true;await click([...root.all()].find(n=>n.attrs?.["aria-current"]==="page").words);
  const select=field("Подключённый общий проект");assert(select);assert(!select.children.some(c=>c.value===other));
  select.value=key;await click("Запустить VM с каналом запросов");assert.equal(mutations().length,0);
  assert(confirmations.at(-1).includes(project.root));assert(confirmations.at(-1).includes(name.replace(/^lyra-qemu-/,"")));
  allow=true;await click("Запустить VM с каналом запросов");
  assert.deepEqual(mutations(),[{operation:"qemu-shell-proposal-start",name,project:key}]);
  assert(root.words.includes("поколение 41"));assert(root.words.includes("непроверенный процесс VM"));
  assert.equal(calls.filter(v=>v.operation==="qemu-shell-proposal-view").length,0);
  viewError=true;await click("Обновить запросы VM");assert(root.words.includes("Mount witness unavailable"));assert(!buttons("Загрузить в Host Shell выбранного проекта").length);
  viewError=false;malformed=true;await click("Обновить запросы VM");assert(root.words.includes("Некорректный список"));malformed=false;
  await click("Обновить запросы VM");assert.equal(buttons("Загрузить в Host Shell выбранного проекта").length,2);
  allow=false;await click("Загрузить в Host Shell выбранного проекта",1);assert(!field("Программа"));assert.equal(mutations().length,1);
  allow=true;await click("Обновить запросы VM");changeDuringConfirm=true;
  await click("Загрузить в Host Shell выбранного проекта",1);assert(!field("Программа"));assert(root.words.includes("Связка изменилась"));
  vm.shell_proposal=binding;changeDuringConfirm=false;await click("Обновить запросы VM");
  const staleButton=buttons("Загрузить в Host Shell выбранного проекта")[1];
  await click("Загрузить в Host Shell выбранного проекта",1);
  assert.deepEqual(fields("Программа или путь").map(e=>e.value),["/bin/cat",second.spec.program]);
  assert.deepEqual(fields("Аргументы JSON").map(e=>e.value),['["input0"]',JSON.stringify(second.spec.args)]);
  const inputLabel="Входы по одному на строку. Путь из предпросмотра проекта, полный путь для запроса или grant:ID";
  assert.deepEqual(fields(inputLabel).map(e=>e.value),["","second.txt"]);
  assert(root.words.includes("Источник на момент копирования"));assert(root.words.includes("Это не текущий статус очереди"));
  const importedPanel=[...root.all()].find(n=>n.id==="vm-shell-import-"+key);assert(importedPanel?.open);
  assert.equal(mutations().length,1);assert.equal(pending.length,2);
  assert(!calls.some(v=>v.operation.startsWith("host-command-")||v.operation.startsWith("toolchain-")));
  otherTabPlan=true;await click("Подготовить команду",1);assert(root.words.includes("Другой план ожидает подтверждения"));assert(!buttons("Подтвердить один запуск").length);
  otherTabPlan=false;await click("Подготовить команду",1);
  assert.deepEqual(calls.at(-1),{operation:"host-command-prepare",name:"",project:key,spec:second.spec});
  // No nav, refresh, reprepare, or stale VM import may silently discard a plan.
  const beforeBlocked=calls.length;
  await click("Виртуальные машины");await click([...root.all()].find(n=>n.attrs?.["aria-current"]==="page").words);await click("Подготовить команду",0);await staleButton.handlers.click();
  assert.equal(calls.length,beforeBlocked);assert(buttons("Подтвердить один запуск").length);assert(root.words.includes("отмените или завершите"));
  failCancel=true;await click("Отменить");assert(buttons("Подтвердить один запуск").length);assert(root.words.includes("Отмена не подтверждена"));
  failCancel=false;await click("Отменить");assert(!buttons("Подтвердить один запуск").length);
  // A confirmed run with the exact imported spec yields a manual, narrowly scoped report.
  await click("Подготовить команду",1);await click("Подтвердить один запуск");
  const countAfterRun=calls.length;
  assert.equal(buttons("Подготовить результат для передачи агенту").length,1);
  allow=false;await click("Подготовить результат для передачи агенту");
  assert(![...root.all()].some(n=>n.tag==="textarea"&&n.readOnly&&n.value.includes("host-shell-owner-result")));
  allow=true;await click("Подготовить результат для передачи агенту");
  assert.equal(calls.length,countAfterRun);
  const report=[...root.all()].find(n=>n.tag==="textarea"&&n.readOnly&&n.value.includes("host-shell-owner-result"));
  assert.deepEqual(JSON.parse(report.value),{version:1,type:"host-shell-owner-result",request_id:second.request_id,vm:name,generation:41,status:"complete",exit:0,stdout:"synthetic",stderr:""});
  const directButton=buttons("Подготовить ответ для VM")[0];assert(directButton);
  await click("Подготовить ответ для VM");
  assert.equal(field("Текст ответа для VM (до 4096 байт)").value,"");
  await click("Вставить начало stdout");assert.equal(field("Текст ответа для VM (до 4096 байт)").value,"synthetic");
  field("Текст ответа для VM (до 4096 байт)").value="edited\nanswer";
  const oldEditor=buttons("Подтвердить передачу текста в VM")[0];
  await click("Подготовить ответ для VM");
  await oldEditor.handlers.click();
  assert.equal(calls.filter(v=>v.operation==="qemu-shell-proposal-result").length,0);
  assert.equal(field("Текст ответа для VM (до 4096 байт)").value,"");
  field("Текст ответа для VM (до 4096 байт)").value="edited\nanswer";
  const directCalls=()=>calls.filter(v=>v.operation==="qemu-shell-proposal-result");
  allow=false;await click("Подтвердить передачу текста в VM");assert.equal(directCalls().length,0);
  assert(confirmations.at(-1).includes(JSON.stringify("edited\nanswer")));
  allow=true;changeDuringConfirm=true;await click("Подтвердить передачу текста в VM");assert.equal(directCalls().length,0);
  changeDuringConfirm=false;vm.shell_proposal=binding;
  // Modified commands never receive the original request's provenance.
  fields("Аргументы JSON")[1].value='["changed"]';
  await click("Подготовить команду",1);await click("Подтвердить один запуск");
  assert.equal(buttons("Подготовить результат для передачи агенту").length,0);
  // A refresh discards the copied form only, not a plan; no hidden import state.
  await click([...root.all()].find(n=>n.attrs?.["aria-current"]==="page").words);assert.deepEqual(fields("Программа или путь").map(e=>e.value),["/bin/cat","/bin/cat"]);
  await staleButton.handlers.click();assert(root.words.includes("Карточка VM устарела"));
  await click("Виртуальные машины");await click("Обновить запросы VM");
  allow=false;await click("Убрать запрос VM",0);assert.equal(mutations().length,1);
  allow=true;await click("Обновить запросы VM");await click("Убрать запрос VM",0);
  assert.deepEqual(mutations().at(-1),{operation:"qemu-shell-proposal-dismiss",name,generation:41,request_id:first.request_id});assert.equal(pending.length,1);
  const answers=()=>calls.filter(v=>v.operation==="qemu-shell-proposal-result");
  assert.equal(answers().length,0);
  const respond=async()=>{await click("Обновить запросы VM");field("Ваш ответ на запрос Host Shell").value="declined";await click("Передать статус в VM");};
  allow=false;await respond();assert.equal(answers().length,0);
  allow=true;changeDuringConfirm=true;await respond();assert.equal(answers().length,0);
  changeDuringConfirm=false;vm.shell_proposal=binding;
  const noteLabel="Сообщение владельца для VM",owner_text='Ответ "да" \\ OK';
  const sendNote=async value=>{
   await click("Обновить запросы VM");assert.equal(field(noteLabel).value,"");
   field("Ваш ответ на запрос Host Shell").value="declined";
   field(noteLabel).value=value;await click("Передать статус и сообщение в VM");
  };
  const n=confirmations.length;
  for(const invalid of ["","   ","я".repeat(2049),"test\u202e"])await sendNote(invalid);
  assert.equal(confirmations.length,n);assert.equal(answers().length,0);
  allow=false;await sendNote(owner_text);assert.equal(answers().length,0);
  for(const expected of [name,"поколение 41",key,target,project.root,second.request_id,"declined",JSON.stringify(owner_text),"Чат не подтверждён"])
    assert(confirmations.at(-1).includes(expected));
  assert(!confirmations.at(-1).includes("synthetic"));
  allow=true;changeDuringConfirm=true;await sendNote(owner_text);assert.equal(answers().length,0);
  changeDuringConfirm=false;vm.shell_proposal=binding;await sendNote(owner_text);
  assert.deepEqual(answers(),[{operation:"qemu-shell-proposal-result",name,generation:41,project:key,request_id:second.request_id,outcome:"declined",owner_text,confirm_owner_text:owner_text}]);
  pending=[{...first,request_id:"3".repeat(32)}];await click("Обновить запросы VM");
  field("Ваш ответ на запрос Host Shell").value="failed";field(noteLabel).value="private";
  await click("Передать статус в VM");
  assert(!confirmations.at(-1).includes("private"));
  assert.deepEqual(answers()[1],{operation:"qemu-shell-proposal-result",name,generation:41,project:key,request_id:"3".repeat(32),outcome:"failed"});
  assert(root.words.includes("Получение не подтверждено"));
  const third={...first,request_id:"4".repeat(32)};
  pending=[third];await click("Обновить запросы VM");await click("Загрузить в Host Shell выбранного проекта");
  await click("Подготовить команду",1);await click("Подтвердить один запуск");
  const staleDirect=buttons("Подготовить ответ для VM")[0];
  await click("Подготовить ответ для VM");await click("Вставить начало stdout");
  field("Текст ответа для VM (до 4096 байт)").value="redacted\n";
  const send=buttons("Подтвердить передачу текста в VM")[0];await click("Подтвердить передачу текста в VM");
  assert.deepEqual(answers()[2],{operation:"qemu-shell-proposal-result",name,generation:41,project:key,request_id:third.request_id,outcome:"succeeded",owner_text:"redacted\n",confirm_owner_text:"redacted\n"});
  await send.handlers.click();assert.equal(answers().length,3);assert.equal(pending.length,0);
  await click("Виртуальные машины");
  await staleDirect.handlers.click();assert.equal(answers().length,3);
  allow=false;await click("Отозвать канал запросов VM");assert.equal(mutations().length,2);
  allow=true;changeDuringConfirm=true;await click("Отозвать канал запросов VM");assert.equal(mutations().length,2);
  changeDuringConfirm=false;vm.shell_proposal=binding;await click("Отозвать канал запросов VM");
  assert.deepEqual(mutations().at(-1),{operation:"qemu-shell-proposal-revoke",name,generation:41});assert(!buttons("Обновить запросы VM").length);
  assert.deepEqual(calls.filter(v=>v.operation.startsWith("host-command-")).map(v=>v.operation),["host-command-prepare","host-command-prepare","host-command-cancel","host-command-cancel","host-command-prepare","host-command-run","host-command-prepare","host-command-run","host-command-prepare","host-command-run"]);
  assert(!calls.some(v=>v.operation.startsWith("toolchain-")));
 }finally{for(const k of ["document","location","history","window","fetch"])delete globalThis[k];}
});

test("combined owner review requires exact project and route, rejects stale or forged review, submits ticket only",async()=>{
 const root=new Element("div"),name="lyra-qemu-test",key="a".repeat(16),calls=[];
 const project={key,root:"/home/demo/project",target:"/home/ubuntu/projects/project",shared:true,sessions:{}};
 const vm={name,state:"Stopped",cpus:2,memory_mib:4096,disk_gib:16,mounts:[{key,mode:"read-only",filters:{private:true}}],proxy_supported:true,shell_proposal:null};
 const all={projects:[project],qemu:{capabilities:{approved_proxy:true,vm_shell_proposals:true,proxy_vm_shell_proposals:true},vms:[vm],errors:[]}};
 let forged=false,changeWhileConfirming=false,allow=true;
 Object.assign(globalThis,{document:{createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}},
   location:{hash:"#owner="+owner,pathname:"/"},history:{replaceState(){}},window:{confirm:()=>{if(changeWhileConfirming)project.shared=false;return allow;}},
   fetch:async(_,r)=>{
    const data=JSON.parse(r.body);calls.push(data);
    if(data.operation==="qemu-proxy-shell-proposal-prepare")return Response.json({name,ticket:"f".repeat(32),review:{
     proxy:{route:data.route,guest:"http://127.0.0.1:3128",upstream:"127.0.0.1",single_boot:true},
     proposal:{project:data.project,target:project.target,source:"unverified-vm-workload",execution_supported:forged,single_boot:true}}});
    if(data.operation==="qemu-proxy-shell-proposal-start"){
     vm.state="Running";vm.approved_proxy={generation:9,route:{protocol:"http",proxy_port:3128,destination:"service.example",port:443},guest:"http://127.0.0.1:3128",status:"listening",connected:0,active:0,failed:0,denied:0};
     vm.shell_proposal={generation:9,project:key,source:"unverified-vm-workload",execution_supported:false,status:"bound-not-executable"};
    }
    return Response.json(all);
   }});
 try{
  await mountFixture();
  const nodes=()=>[...root.all()],button=label=>nodes().find(n=>n.tag==="button"&&n.words===label);
  const click=label=>{const b=button(label);assert(b,label);return b.handlers.click();};
  const starts=()=>calls.filter(c=>c.operation==="qemu-proxy-shell-proposal-start");
  await click("Виртуальные машины");
  const combined=nodes().find(n=>n.tag==="select"&&n.words.includes("Только прокси"));assert(combined);
  assert.equal(combined.value,"");
  combined.value=key;combined.handlers.change?.();
  const destination=nodes().find(n=>n.placeholder==="service.example");destination.value="service.example";
  forged=true;await click("Проверить параметры");assert(!button("Подтвердить и запустить VM"));assert(root.words.includes("Некорректная проверка канала"));forged=false;
  await click("Проверить параметры");
  assert.deepEqual(calls.findLast(x=>x.operation==="qemu-proxy-shell-proposal-prepare"),{name,operation:"qemu-proxy-shell-proposal-prepare",route:{protocol:"http",proxy_port:3128,destination:"service.example",port:443},project:key});
  allow=false;await click("Подтвердить и запустить VM");assert.equal(starts().length,0);allow=true;
  await click("Проверить параметры");changeWhileConfirming=true;await click("Подтвердить и запустить VM");assert.equal(starts().length,0);changeWhileConfirming=false;project.shared=true;
  await click("Проверить параметры");const old=button("Подтвердить и запустить VM");combined.value="";combined.handlers.change?.();await old.handlers.click();assert.equal(starts().length,0);
  combined.value=key;combined.handlers.change?.();await click("Проверить параметры");await click("Подтвердить и запустить VM");
  assert.deepEqual(starts(),[{name,operation:"qemu-proxy-shell-proposal-start",ticket:"f".repeat(32)}]);
  assert(!calls.some(x=>x.operation.startsWith("host-command-")));assert(root.words.includes("Непроверенный процесс VM")||root.words.includes("непроверенный процесс VM"));
 }finally{for(const k of ["document","location","history","window","fetch"])delete globalThis[k];}
});

test("owner reviews one exact sequence and selects intermediate stdout explicitly",async()=>{
 const root=new Element("div"),calls=[],key="a".repeat(16);
 Object.assign(globalThis,{document:{createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}},
   location:{hash:"#owner="+owner,pathname:"/"},history:{replaceState(){}},window:{confirm:()=>true},
   fetch:async(_,r)=>{
    const data=JSON.parse(r.body);calls.push(data);
    switch(data.operation){
      case "catalog":return Response.json({projects:[{key,root:"/home/demo/project",sessions:{},shared:true}],qemu:{capabilities:{host_command:true},vms:[],errors:[]}});
      case "host-command-prepare":return Response.json({ticket:"sequence",review:data.spec});
      case "host-command-cancel":return Response.json({status:"cancelled"});
      case "host-command-run":return Response.json({status:"failed",stderr:"bad",stdout:"",exit:1,steps:[{step:1,status:"complete",exit:0},{step:2,status:"failed",exit:1}]});
      default:throw Error(data.operation);
    }
   }});
 try{
  await mountFixture();
  const nodes=()=>[...root.all()];
  const find=s=>nodes().find(n=>n.tag==="button"&&n.words===s);
  const click=label=>find(label).handlers.click();
  const field=s=>nodes().find(n=>n.tag==="label"&&n.children[0]===s).children[1];
  field("Входы по одному на строку. Путь из предпросмотра проекта, полный путь для запроса или grant:ID").value="example.txt";
  await click("Добавить шаг");
  const second=nodes().find(n=>n.placeholder==="Программа шага 2");
  second.value="/usr/bin/uniq";
  const args=nodes().filter(n=>n.tag==="label"&&n.children[0]==="Аргументы JSON")[1].children[1];
  args.value='["input0"]';
  assert.equal(field("Входы по одному на строку").value,"");
  await click("Взять stdout шага 1");await click("Взять stdout шага 1");
  await click("Подготовить команду");
  assert.deepEqual(calls.at(-1).spec,{steps:[{program:"/bin/cat",args:["input0"],inputs:["example.txt"]},{program:"/usr/bin/uniq",args:["input0"],inputs:["step:1"]}]});
  args.value="[]";await click("Подтвердить весь план");
  assert.equal(calls.at(-1).operation,"host-command-prepare");
  await click("Отменить");args.value='["input0"]';
  await click("Добавить шаг");nodes().find(n=>n.placeholder==="Программа шага 3").value="/bin/cat";
  await click("Подготовить команду");await click("Подтвердить весь план");
  assert.deepEqual(calls.at(-1),{operation:"host-command-run",name:"",project:key,ticket:"sequence"});
  assert(root.words.includes("Выполнено шагов: 2 из 3"));assert(root.words.includes("Шаг 2 · failed"));
  assert(!find("Использовать stdout как первый вход"));
  assert.equal(calls.filter(v=>v.operation==="host-command-run").length,1);
  await click("Убрать последний шаг");assert(!nodes().some(n=>n.placeholder==="Программа шага 3"));
 }finally{for(const k of ["document","location","history","window","fetch"])delete globalThis[k];}
});

 test("owner result excerpt is bounded, explicit and escapes unsupported controls",async()=>{
 const {ownerOutputExcerpt,validOwnerText}=await import("./app.js");
 for(const bad of ["","   ","\r","test\u202e","я".repeat(2049)])assert.equal(validOwnerText(bad),false);
 assert(validOwnerText("line\n\tОтвет"));
 assert.deepEqual(ownerOutputExcerpt("abc\r\n\u001b[0m"),{value:"abc\n\\u{1b}[0m",truncated:false,escaped:true});
 const long=ownerOutputExcerpt("я".repeat(3000));assert.equal(long.value.length,2048);assert.equal(long.truncated,true);assert(validOwnerText(long.value));
 });

 test("quick VM card approves once or always, reuses only exact matching rule and revokes",async()=>{
 const root=new Element("div"),name="lyra-qemu-test",key="a".repeat(16),target="/home/ubuntu/projects/project";
 const project={key,root:"/home/demo/project",target,shared:true,sessions:{}};
 const binding={status:"bound-not-executable",source:"unverified-vm-workload",generation:41,project:key,execution_supported:false};
 const vm={name,state:"Running",cpus:2,memory_mib:4096,disk_gib:16,mounts:[{key,mode:"read-only",filters:{private:true}}],shell_proposal:binding};
 const catalog={projects:[project],qemu:{capabilities:{vm_shell_proposals:true,host_command:true,host_shell_vm_quick:true},vms:[vm],errors:[]}};
 const spec={program:"cat",args:["input0"],inputs:["first.txt"]},id=n=>String(n).repeat(32),make=(n,spec)=>({request_id:id(n),status:"draft-not-executed",spec});
 let requests=[make(1,spec)],rules=[],ticket=null,accept=false,confirmations=[],calls=[];
 Object.assign(globalThis,{document:{createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}},
   location:{hash:"#owner="+owner,pathname:"/"},history:{replaceState(){}},window:{confirm:text=>{confirmations.push(text);return accept;}},
   fetch:async(_,r)=>{
    const data=JSON.parse(r.body);calls.push(data);
    switch(data.operation){
    case "catalog":return Response.json(catalog);
    case "qemu-shell-proposal-view":return Response.json({source:"unverified-vm-workload",source_chat_verified:false,execution_supported:false,vm:name,generation:41,project:key,target,requests,remaining:12});
    case "host-command-rules-list":return Response.json({rules});
    case "host-command-prepare-vm":{
     const e=requests.find(x=>x.request_id===data.request_id);assert(e);ticket=e;
     const rule=rules.find(r=>JSON.stringify(r.spec)===JSON.stringify(e.spec));
     return Response.json({status:"awaiting_owner",ticket:id(8),review:{program:"/bin/cat",args:e.spec.args},rememberable:true,rule:rule?{id:rule.id,delivery:rule.delivery}:null});
    }
    case "host-command-run-vm":{
     assert(ticket);assert.equal(data.ticket,id(8));
     if(data.approval==="always")rules=[{id:id(9),vm:name,generation:41,spec:ticket.spec,delivery:data.delivery}];
     if(data.approval==="reuse")assert(rules.some(x=>x.delivery===data.delivery&&JSON.stringify(x.spec)===JSON.stringify(ticket.spec)));
     requests=requests.filter(r=>r.request_id!==ticket.request_id);ticket=null;
     return Response.json({status:"complete",stdout:"safe output",stderr:"",vm_delivery:"ready"});
    }
    case "host-command-cancel":ticket=null;return Response.json({status:"cancelled"});
    case "host-command-rule-revoke":rules=rules.filter(r=>r.id!==data.id);return Response.json({status:"revoked"});
    default:throw Error(data.operation);
    }
   }});
 try{
  await mountFixture();
  const nodes=()=>[...root.all()],button=label=>nodes().find(n=>n.tag==="button"&&n.words===label);
  const click=label=>{const b=button(label);assert(b,label);return b.handlers.click();};
  const runs=()=>calls.filter(x=>x.operation==="host-command-run-vm");
  await click("Виртуальные машины");await click("Обновить запросы VM");await click("Проверить и разрешить команду");
  assert(runs().length===0);await click("Разрешать всегда (этот запуск VM)");assert.equal(runs().length,0);
  accept=true;const box=nodes().find(n=>n.tag==="label"&&n.children[0]==="Автоматически передавать ограниченный текст вывода в VM").children.at(-1);box.checked=true;
  await click("Разрешать всегда (этот запуск VM)");assert.equal(rules.length,1);assert.equal(runs()[0].delivery,"text");assert.equal(runs()[0].approval,"always");
  const n=confirmations.length;
  requests=[make(2,spec)];await click("Обновить запросы VM");assert.equal(runs().length,2);assert.equal(runs()[1].approval,"reuse");assert.equal(confirmations.length,n);
  requests=[make(3,{...spec,args:["changed"]})];await click("Обновить запросы VM");assert.equal(runs().length,2);
  await click("Отозвать разрешение Host Shell");assert.equal(rules.length,0);
  await click("Проверить и разрешить команду");await click("Разрешить один раз");assert.equal(runs().length,3);assert.equal(runs()[2].delivery,"status");
  assert.equal(rules.length,0);await click("Проекты");
 }finally{for(const k of ["document","location","history","window","fetch"])delete globalThis[k];}
 });

test("owner confirmations inbox discovers VM requests without a saved rule and declines explicitly",async()=>{
 const root=new Element("div"),name="lyra-qemu-test",key="a".repeat(16),target="/home/ubuntu/projects/project",id="b".repeat(32);
 const project={key,root:"/home/demo/project",target,shared:true,sessions:{}};
 const binding={status:"bound-not-executable",source:"unverified-vm-workload",generation:41,project:key,execution_supported:false};
 const vm={name,state:"Running",cpus:2,memory_mib:4096,disk_gib:16,mounts:[{key,mode:"read-only",filters:{private:true}}],shell_proposal:binding};
 const catalog={projects:[project],qemu:{capabilities:{vm_shell_proposals:true,host_command:true,host_shell_vm_quick:true},vms:[vm],errors:[]}};
 let requests=[],calls=[],approved=false;
 Object.assign(globalThis,{document:{createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}},
   location:{hash:"#owner="+owner,pathname:"/"},history:{replaceState(){}},window:{confirm:()=>approved},
   fetch:async(_,r)=>{
    const data=JSON.parse(r.body);calls.push(data);
    switch(data.operation){
    case "catalog":return Response.json(catalog);
    case "qemu-shell-proposal-view":return Response.json({source:"unverified-vm-workload",source_chat_verified:false,execution_supported:false,vm:name,generation:41,project:key,target,requests,remaining:12});
    case "host-command-rules-list":return Response.json({rules:[]});
    case "qemu-shell-proposal-result":assert.deepEqual(data,{name,operation:"qemu-shell-proposal-result",generation:41,project:key,request_id:id,outcome:"declined"});requests=[];return Response.json({status:"owner-result-ready",execution_supported:false});
    default:throw Error(data.operation);
    }
   }});
 try{
  await mountFixture();
  const button=label=>[...root.all()].find(n=>n.tag==="button"&&n.words===label);
  const click=label=>{const b=button(label);assert(b,label);return b.handlers.click();};
  const wait=async fn=>{for(let i=0;i<220&&!fn();i++)await new Promise(r=>setTimeout(r,10));assert(fn());};
  await click("Подтверждения");await wait(()=>root.words.includes("Запросов пока нет."));
  requests=[{request_id:id,status:"draft-not-executed",spec:{program:"cat",args:[],inputs:[]}}];
  await wait(()=>!!button("Отклонить"));assert(!calls.some(x=>x.operation==="host-command-prepare-vm"||x.operation==="host-command-run-vm"));
  await click("Отклонить");assert(!calls.some(x=>x.operation==="qemu-shell-proposal-result"));
  approved=true;await click("Отклонить");assert.equal(calls.filter(x=>x.operation==="qemu-shell-proposal-result").length,1);assert(root.words.includes("Запрос отклонён."));
  await click("Проекты");const before=calls.length;await new Promise(r=>setTimeout(r,1600));assert.equal(calls.length,before);
 }finally{for(const k of ["document","location","history","window","fetch"])delete globalThis[k];}
});

test("VM Toolchain request shows canonical parent, grants only after explicit consent, and independently reviews execution",async()=>{
 const root=new Element("div"),name="lyra-qemu-test",key="a".repeat(16),target="/home/ubuntu/projects/project";
 const project={key,root:"/home/demo/project",target,shared:true,sessions:{}};
 const binding={status:"bound-not-executable",source:"unverified-vm-workload",generation:41,project:key,execution_supported:false};
 const vm={name,state:"Running",cpus:2,memory_mib:4096,disk_gib:16,mounts:[{key,mode:"read-only",filters:{private:true}}],shell_proposal:binding};
 const catalog={projects:[project],qemu:{capabilities:{vm_shell_proposals:true,host_command:true,host_shell_vm_quick:true,host_shell_vm_access:true},vms:[vm],errors:[]}};
 const id=n=>String(n).repeat(32),spec={program:"fixture",args:["input0"],inputs:["proof.txt"]},make=n=>({request_id:id(n),status:"draft-not-executed",spec});
 let requests=[make(1)],access=false,saved=false,calls=[],accept=false,confirmations=[],ticket=null;
 const directory="/home/demo/toolkit/bin",program=directory+"/fixture";
 Object.assign(globalThis,{document:{createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}},
   location:{hash:"#owner="+owner,pathname:"/"},history:{replaceState(){}},window:{confirm:text=>{confirmations.push(text);return accept;}},
   fetch:async(_,r)=>{
    const data=JSON.parse(r.body);calls.push(data);
    switch(data.operation){
    case "catalog":return Response.json(catalog);
    case "qemu-shell-proposal-view":return Response.json({source:"unverified-vm-workload",source_chat_verified:false,execution_supported:false,vm:name,generation:41,project:key,target,requests,remaining:12});
    case "host-command-rules-list":return Response.json({rules:[]});
    case "host-command-prepare-vm":
      assert(requests.some(r=>r.request_id===data.request_id));
      if(!access)return Response.json({error:"Недоступная программа"},{status:409});
      ticket=data.request_id;
      return Response.json({status:"awaiting_owner",ticket:id(8),review:{program:{path:program}},rememberable:saved,rule:null});
    case "host-command-access-vm":
      assert(requests.some(r=>r.request_id===data.request_id));assert.equal(data.vm,name);assert.equal(data.generation,41);
      return Response.json({status:"access_needed",ticket:id(7),program,directory,rights:{read:true,write:false,execute:true},directory_tree:true,vm:name,generation:41,request_id:data.request_id});
    case "host-command-grant-vm":
      assert.equal(data.ticket,id(7));assert.equal(Object.keys(data).length,5);
      access=true;saved=data.saved;return Response.json({status:"access_granted",saved,directory,grant:id(6)});
    case "host-command-run-vm":
      assert(ticket);requests=[];access=false;ticket=null;return Response.json({status:"complete",stdout:"safe output",stderr:"",vm_delivery:"ready"});
    case "host-command-cancel":return Response.json({status:"cancelled"});
    default:throw Error(data.operation);
    }
   }});
 try{
  await mountFixture();
  const button=label=>[...root.all()].find(n=>n.tag==="button"&&n.words===label);
  const click=label=>{const b=button(label);assert(b,label);return b.handlers.click();};
  const grants=()=>calls.filter(x=>x.operation==="host-command-grant-vm");
  const runs=()=>calls.filter(x=>x.operation==="host-command-run-vm");
  await click("Виртуальные машины");await click("Обновить запросы VM");await click("Проверить и разрешить команду");
  assert(root.words.includes(directory));assert(root.words.includes("Это не разрешение на запуск."));
  await click("Разрешить доступ один раз");assert.equal(grants().length,0);
  // A stale request cannot grant even when user presses a formerly visible button.
  const stale=button("Разрешить доступ один раз");requests=[make(2)];accept=true;await stale.handlers.click();
  assert.equal(grants().length,0);
  await click("Обновить запросы VM");await click("Проверить и разрешить команду");await click("Разрешить доступ один раз");
  assert.equal(grants().length,1);assert.equal(grants()[0].saved,false);assert.equal(runs().length,0);
  assert(button("Разрешить один раз"));assert(!button("Разрешать всегда (этот запуск VM)"));
  await click("Разрешить один раз");assert.equal(runs().length,1);
  requests=[make(3)];await click("Обновить запросы VM");await click("Проверить и разрешить команду");
  await click("Разрешать всегда · добавить в Toolchain");assert.equal(grants().length,2);assert.equal(grants()[1].saved,true);
  assert.equal(runs().length,1);assert(button("Разрешать всегда (этот запуск VM)"));
  await click("Отменить проверку");await click("Проекты");
 }finally{for(const k of ["document","location","history","window","fetch"])delete globalThis[k];}
});

test("owner explicitly issues and revokes Paseo pairing for one VM generation",async()=>{
 const root=new Element("div"),name="lyra-qemu-test",key="a".repeat(16),target="/home/ubuntu/projects/project";
 const project={key,root:"/home/demo/project",target,shared:true,sessions:{}};
 const binding={status:"bound-not-executable",source:"unverified-vm-workload",generation:41,project:key,execution_supported:false};
 const vm={name,state:"Running",cpus:2,memory_mib:4096,disk_gib:16,mounts:[{key,mode:"read-only",filters:{private:true}}],shell_proposal:binding};
 const catalog={projects:[project],qemu:{capabilities:{vm_shell_proposals:true,host_command:true,host_shell_vm_quick:true,paseo_vm_approval:true},vms:[vm],errors:[]}};
 let calls=[],accept=false;const code="d".repeat(32);
 Object.assign(globalThis,{document:{createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}},
   location:{hash:"#owner="+owner,pathname:"/"},history:{replaceState(){}},window:{confirm:()=>accept},
   fetch:async(_,r)=>{
    const data=JSON.parse(r.body);calls.push(data);
    switch(data.operation){
    case "catalog":return Response.json(catalog);
    case "paseo-approval-issue":assert.deepEqual(data,{name:"",operation:"paseo-approval-issue",vm:name,generation:41,project:key});return Response.json({status:"pairing_code",code,seconds:120});
    case "paseo-approval-revoke":assert.deepEqual(data,{name:"",operation:"paseo-approval-revoke",vm:name,generation:41,project:key});return Response.json({status:"revoked"});
    default:throw Error(data.operation);
    }
   }});
 try{
  await mountFixture();
  const button=label=>[...root.all()].find(n=>n.tag==="button"&&n.words===label);
  const click=label=>{const b=button(label);assert(b,label);return b.handlers.click();};
  await click("Виртуальные машины");await click("Подключить Paseo");assert(!calls.some(x=>x.operation==="paseo-approval-issue"));
  accept=true;await click("Подключить Paseo");
  assert([...root.all()].some(n=>n.tag==="input"&&n.value===code&&n.readOnly));
  await click("Отозвать сопряжение Paseo");assert(![...root.all()].some(n=>n.value===code));
  assert.equal(calls.filter(x=>x.operation==="paseo-approval-issue").length,1);
  assert(!calls.some(x=>x.operation.startsWith("host-command-")));
 }finally{for(const k of ["document","location","history","window","fetch"])delete globalThis[k];}
});

test("named projects UI opens add menus only on plus, confirms edits and hides VM exceptions",async()=>{
 const root=new Element("div"),id="d".repeat(32),key="a".repeat(16),second="b".repeat(16),calls=[];
 const p={id,name:"Alpha",enabled:true,folders:[{key,mode:"read-only",main:true,root:"/home/demo/main",target:"/home/ubuntu/projects/main",available:true},{key:second,mode:"read-write",main:false,root:"/home/demo/extra",target:"/home/ubuntu/projects/extra",available:true}]};
 const all={projects:[],project_groups_active:true,project_groups:[p],qemu:{capabilities:{project_groups:true},vms:[{name:"lyra-qemu-test",state:"Stopped",cpus:2,memory_mib:4096,disk_gib:16,mounts:[]}],errors:[]}};
 let allow=false;let prompts=0;
 Object.assign(globalThis,{document:{createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}},location:{hash:"#owner="+owner,pathname:"/"},history:{replaceState(){}},window:{confirm:()=>{prompts++;return allow;}},fetch:async(_,r)=>{calls.push(JSON.parse(r.body));return Response.json(all);}});
 try{
  await mountFixture();const nodes=()=>[...root.all()];const byTitle=t=>nodes().find(n=>n.title===t);const click=label=>nodes().find(n=>n.tag==="button"&&n.words===label).handlers.click();
  const create=()=>nodes().find(n=>n.className==="project-inline"&&n.children.some(n=>n.words.includes("Создать")));
  assert(create().hidden);assert(root.words.includes("Основная папка"));assert(!root.words.includes("Предпросмотр файлов"));assert(!root.words.includes("Локальная сборка"));
  await byTitle("Создать проект").handlers.click();assert.equal(create().hidden,false);
  await click("Виртуальные машины");assert(!root.words.includes("Сохранить подключения"));await click("Проекты");assert(create().hidden);
  const folder=()=>nodes().find(n=>n.className==="project-inline"&&n.words.includes("Папка на компьютере"));assert(folder().hidden);await byTitle("Добавить папку в Alpha").handlers.click();assert(!folder().hidden);
  await click("Виртуальные машины");await click("Проекты");assert(folder().hidden);
  await byTitle("Переименовать Alpha").handlers.click();nodes().filter(n=>n.placeholder==="Название проекта").at(-1).value="Beta";
  await click("Сохранить");assert(!calls.some(x=>x.operation==="project-group-rename"));allow=true;await click("Сохранить");assert(calls.some(x=>x.operation==="project-group-rename"&&x.title==="Beta"));
  allow=false;await byTitle("Удалить Alpha").handlers.click();assert(!calls.some(x=>x.operation==="project-group-remove"));
  allow=true;await byTitle("Отключить проект для всех VM").handlers.click();assert(calls.some(x=>x.operation==="project-group-toggle"&&x.enabled===false));assert(prompts>=4);
 }finally{for(const k of ["document","location","history","window","fetch"])delete globalThis[k];}
});

test("common folders top block permits direct add, access change and confirmed removal",async()=>{
 const root=new Element("div"),key="a".repeat(16),calls=[];let allow=false;
 const all={projects:[],project_groups_active:true,project_groups:[],common_folders:[{key,mode:"read-only",root:"/home/demo/shared",target:"/home/ubuntu/common/shared",available:true}],qemu:{capabilities:{project_groups:true},vms:[],errors:[]}};
 Object.assign(globalThis,{document:{createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}},location:{hash:"#owner="+owner,pathname:"/"},history:{replaceState(){}},window:{confirm:()=>allow},fetch:async(_,r)=>{const req=JSON.parse(r.body);calls.push(req);return Response.json(req.operation==="project-folder-inspect"?{path:req.path.replace(/\/+$/,""),git_root:null,overlap:null}:all);}});
 try{
  await mountFixture();const nodes=()=>[...root.all()];const byTitle=t=>nodes().find(n=>n.title===t);const click=l=>nodes().find(n=>n.tag==="button"&&n.words===l).handlers.click();
  const form=()=>nodes().find(n=>n.className==="project-inline common-folder-editor");assert(form().hidden);assert(root.words.indexOf("Общие папки")<root.words.indexOf("/home/demo/shared"));
  await byTitle("Добавить общую папку").handlers.click();assert(!form().hidden);const read=()=>[...form().all()].find(n=>n.type==="radio"&&n.value==="read-only");const write=()=>[...form().all()].find(n=>n.type==="radio"&&n.value==="read-write");assert(read().checked);await write().handlers.change();assert(write().checked);assert(!calls.some(x=>x.operation==="project-common-add"));await read().handlers.change();assert(read().checked);const commonSubmit=()=>[...form().all()].find(n=>n.tag==="button"&&n.words==="Добавить общую папку");assert(commonSubmit().disabled);const commonInput=nodes().find(n=>n.placeholder==="/путь/к/папке");commonInput.value="/home/demo/downloads/";await commonInput.handlers.change();assert(!commonSubmit().disabled);
  await click("Добавить общую папку");assert(!calls.some(x=>x.operation==="project-common-add"));allow=true;await click("Добавить общую папку");assert.deepEqual(calls.find(x=>x.operation==="project-common-add"),{operation:"project-common-add",name:"",path:"/home/demo/downloads",mode:"read-only"});assert(form().hidden);
  allow=false;await byTitle("Убрать общую папку").handlers.click();assert(!calls.some(x=>x.operation==="project-common-remove"));allow=true;await byTitle("Убрать общую папку").handlers.click();assert(calls.some(x=>x.operation==="project-common-remove"&&x.key===key));
 }finally{for(const k of ["document","location","history","window","fetch"])delete globalThis[k];}
});

test("hot common controls require explicit owner readiness; only standalone additions and removals are enabled",async()=>{
 const root=new Element("div"),key="a".repeat(16),alias="b".repeat(16),id="d".repeat(32),calls=[];
 const all={projects:[],project_groups_active:true,project_groups:[{id,name:"Alpha",enabled:true,folders:[]}],common_folders:[{key,mode:"read-only",root:"/home/demo/shared",available:true,live_removable:true},{key:alias,mode:"read-write",root:"/home/demo/alias",available:true,live_removable:false}],qemu:{capabilities:{project_groups:true},vms:[{name:"lyra-qemu-test",state:"Running"}],errors:[]},live_common_folders:{ready:false,reason:"guest-update"}};
 let registered=false;
 Object.assign(globalThis,{document:{createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}},location:{hash:"#owner="+owner,pathname:"/"},history:{replaceState(){}},window:{confirm:()=>true},fetch:async(_,r)=>{const req=JSON.parse(r.body);calls.push(req);return Response.json(req.operation==="project-folder-inspect"?{path:req.path,git_root:null,overlap:null,registered}:all);}});
 try{
   await mountFixture();const nodes=()=>[...root.all()];const byTitle=t=>nodes().find(n=>n.title===t);const click=l=>nodes().find(n=>n.tag==="button"&&n.words===l).handlers.click();
   assert(byTitle("Добавить общую папку").disabled);assert(byTitle("Убрать общую папку").disabled);assert(root.words.includes("обновите гостевую службу"));
   all.live_common_folders={ready:true,reason:"ready"};await click("Виртуальные машины");await click("Проекты");
   assert(!byTitle("Добавить общую папку").disabled);const remove=nodes().filter(n=>n.title==="Убрать общую папку");assert(!remove[0].disabled);assert(remove[1].disabled);assert(byTitle("Добавить папку в Alpha").disabled);assert(byTitle("Отключить проект для всех VM").disabled);
   assert(nodes().filter(n=>n.tag==="select"&&n.value==="read-only").some(n=>n.disabled));
   await byTitle("Добавить общую папку").handlers.click();const common=nodes().find(n=>n.className==="project-inline common-folder-editor");const path=[...common.all()].find(n=>n.placeholder==="/путь/к/папке");path.value="/home/demo/new";
   const add=()=>nodes().find(n=>n.tag==="button"&&n.words==="Добавить общую папку");registered=true;await path.handlers.change();assert(add().disabled);registered=false;await path.handlers.change();assert(!add().disabled);await add().handlers.click();assert(calls.some(r=>r.operation==="project-common-add"&&r.path===path.value));
   await byTitle("Убрать общую папку").handlers.click();assert(calls.some(r=>r.operation==="project-common-remove"&&r.key===key));
 }finally{for(const k of ["document","location","history","window","fetch"])delete globalThis[k];}
});

test("folder preflight presents explicit Git root choices and logical alias without adding another mount",async()=>{
 const root=new Element('div'),id='d'.repeat(32),calls=[];let selected={path:'/home/demo/repo/sub',git_root:'/home/demo/repo',overlap:null};
 const all={projects:[],project_groups_active:true,project_groups:[{id,name:'Alpha',enabled:false,folders:[],git_state:{git:false,reason:'no-git',can_init:false}}],common_folders:[],qemu:{capabilities:{project_groups:true},vms:[],errors:[]}};
 Object.assign(globalThis,{document:{createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}},location:{hash:'#owner='+owner,pathname:'/'},history:{replaceState(){}},window:{confirm:()=>true},fetch:async(_,r)=>{const req=JSON.parse(r.body);calls.push(req);return Response.json(req.operation==='project-folder-inspect'?selected:all);}});
 try{
  await mountFixture();const nodes=()=>[...root.all()];const byTitle=t=>nodes().find(n=>n.title===t);const click=t=>nodes().find(n=>n.tag==='button'&&n.words===t).handlers.click();
  assert(root.words.includes('Первая папка станет основной папкой проекта.'));assert(!root.words.includes('Нет Git-репозитория'));assert(!root.words.includes('Git недоступен'));
  await byTitle('Добавить папку в Alpha').handlers.click();assert(!root.words.includes('Первая папка станет основной папкой проекта.'));const projectForm=()=>nodes().find(n=>n.className==='project-inline'&&n.words.includes('Папка на компьютере'));const projectPath=()=>[...projectForm().all()].find(n=>n.placeholder==='/путь/к/папке');projectPath().value=selected.path;await click('Добавить');assert(!calls.some(x=>x.operation==='project-folder-add'));assert(root.words.includes('Корень Git: /home/demo/repo'));
  await click('Весь репозиторий');assert.deepEqual(calls.find(x=>x.operation==='project-folder-add'),{operation:'project-folder-add',name:'',id,path:'/home/demo/repo',working_path:'/home/demo/repo/sub',mode:'read-only'});
  selected={path:'/home/demo/common/sub',git_root:null,overlap:{kind:'parent',root:'/home/demo/common',key:'a'.repeat(16),mode:'read-write'}};
  assert(!byTitle('Выбрать рабочий каталог Alpha'));await byTitle('Добавить папку в Alpha').handlers.click();
  const path=projectPath();path.value=selected.path;await path.handlers.change();
  assert(root.words.includes('Подпапка уже подключённого каталога: /home/demo/common'));assert(root.words.includes('Наследуется: Чтение и запись'));
  const form=nodes().find(n=>n.className==='project-inline'&&n.words.includes('Папка на компьютере'));
  assert([...form.all()].find(n=>n.tag==='fieldset'&&n.words.startsWith('Доступ')).hidden);
  assert(nodes().find(n=>n.tag==='button'&&n.words==='Добавить').disabled);
  assert(!calls.some(x=>x.operation==='project-working-dir'));await click('Сделать основной папкой');assert.deepEqual(calls.find(x=>x.operation==='project-working-dir'),{operation:'project-working-dir',name:'',id,path:selected.path});
  await click('Host Shell');assert(root.words.includes('Host Shell и Toolchain'));
 }finally{for(const k of ['document','location','history','window','fetch'])delete globalThis[k];}
});

test("legacy overlapping folder shows inherited mode and no independent access selector",async()=>{
 const root=new Element('div'),id='d'.repeat(32),calls=[];
 const all={projects:[],project_groups_active:true,project_groups_overlap:true,project_groups:[{id,name:'Alpha',enabled:true,folders:[{key:'a'.repeat(16),mode:'read-only',main:false,root:'/home/demo/common/sub',available:true,overlapping_parent:'/home/demo/common',overlapping_parent_mode:'read-write'}]}],common_folders:[],qemu:{capabilities:{project_groups:true},vms:[],errors:[]}};
 Object.assign(globalThis,{document:{createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}},location:{hash:'#owner='+owner,pathname:'/'},history:{replaceState(){}},window:{confirm:()=>true},fetch:async(_,r)=>{calls.push(JSON.parse(r.body));return Response.json(all);}});
 try {
  await mountFixture();const row=[...root.all()].find(n=>n.className==='project-folder-row project-mounted-row');
  assert(row.words.includes('Подпапка: /home/demo/common'));assert(row.words.includes('Наследуется: Чтение и запись'));
  assert(![...row.all()].some(n=>n.tag==='select'||n.title==='Сделать основной'));assert([...row.all()].some(n=>n.title==='Сделать основной папкой без отдельного маунта'));
 } finally {for(const k of ['document','location','history','window','fetch'])delete globalThis[k];}
});

test("persistent VM controls: short display name, sliders, two confirmations, persistent proxy without destination form",async()=>{
 const root=new Element('div'),name='lyra-qemu-demo',calls=[];
 let confirms=[],allowed=true;
 const vm={name,state:'Running',cpus:2,memory_mib:4096,disk_gib:16,disk_allocated_bytes:3*1024**3,usage:{cpu_percent:2,rss_bytes:2*1024**3},mounts:[],preferences:{resources:null,proxy:null},approved_proxy:null,local_ssh:null};
 const all={projects:[],project_groups:[],project_groups_active:true,qemu:{capabilities:{project_groups:true,persistent_vm_preferences:true,approved_proxy:true,vm_display_name:true},vms:[vm],errors:[]}};
 Object.assign(globalThis,{document:{createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}},location:{hash:'#owner='+owner,pathname:'/'},history:{replaceState(){}},window:{confirm:m=>{confirms.push(m);return allowed;}},fetch:async(_,r)=>{
  const req=JSON.parse(r.body);calls.push(req);
  if(req.operation==='qemu-name-save')vm.preferences.display_name=req.display_name;
  if(req.operation==='qemu-resource-save')vm.preferences.resources={cpus:req.cpus,memory:req.memory,disk_gib:req.disk_gib};
  if(req.operation==='qemu-network-save')vm.preferences.proxy=req.route?{protocol:req.route.protocol,proxy_port:req.route.proxy_port,proxy_host:req.route.proxy_host,policy:req.route.policy}:null;
  if(req.operation==='qemu-action'&&req.action==='stop')vm.state='Stopped';
  return Response.json(all);
 }});
 try{
  await mountFixture();const nodes=()=>[...root.all()];const byLabel=t=>nodes().find(n=>n.tag==='button'&&n.words===t);const click=t=>byLabel(t).handlers.click();
  await click('Виртуальные машины');const heading=nodes().find(n=>n.className==='vm-card-heading');assert.equal(heading.children[0].words,'demo');assert.equal(heading.children[1].title,'Переименовать VM');assert(heading.children[2].words.includes('Запущена'));assert.match(root.words,/3 \/ 16\s+ГБ/);assert.match(root.words,/2 \/ 4\s+ГБ/);assert(!root.words.includes("Диск · на компьютере"));assert(!heading.words.includes('Вкл'));assert(![...heading.all()].some(n=>n.title==='Удалить VM'));assert([...heading.all()].some(n=>n.title==='Перезапустить VM'));await nodes().find(n=>n.title==='Переименовать VM').handlers.click();nodes().find(n=>n.tag==='label'&&n.words==='Новое название').children.find(n=>n.tag==='input').value='Новая VM';await click('Сохранить имя');assert.deepEqual(calls.find(c=>c.operation==='qemu-name-save'),{operation:'qemu-name-save',name,display_name:'Новая VM'});assert.equal(nodes().find(n=>n.className==='vm-card-heading').children[0].words,'Новая VM');
  assert.equal(nodes().find(n=>n.attrs?.role==='switch').attrs['aria-checked'],'true');assert(!nodes().find(n=>n.title==='Удалить VM'&&!n.disabled));
  const gear=()=>nodes().find(n=>n.attrs['aria-label']==='Настройки ресурсов');
  assert.equal(gear().title,'Выключите VM, чтобы изменить ресурсы');
  assert.equal(gear().attrs['aria-disabled'],'true');
  await gear().handlers.click();assert.equal(gear().attrs['aria-expanded'],'false');assert(!calls.some(c=>c.operation==='qemu-resource-save'));
  await nodes().find(n=>n.attrs?.role==='switch').handlers.click();assert.equal(vm.state,'Stopped');assert.equal(gear().attrs['aria-disabled'],'false');
  await gear().handlers.click();assert.equal(gear().attrs['aria-expanded'],'true');
  const sliders=nodes().find(n=>n.className==='vm-resource-grid').all();const ranges=[...sliders].filter(n=>n.tag==='input'&&n.type==='range');assert.equal(ranges.length,3);ranges[0].value='4';
  await click('Применить');assert.deepEqual(calls.find(c=>c.operation==='qemu-resource-save'),{operation:'qemu-resource-save',name,cpus:4,memory:4096,disk_gib:16});assert(root.words.includes('при следующем запуске VM'));
  await nodes().find(n=>n.title==='Настройки прокси').handlers.click();
  const mode=nodes().find(n=>n.tag==='select'&&n.children.some(o=>o.value==='offline'));mode.value='proxy';mode.handlers.change();assert(!nodes().findLast(n=>n.className==='vm-network-grid').hidden);
  assert(!root.words.includes('Разрешённое доменное имя'));
  await click('Сохранить сеть');assert.deepEqual(calls.find(c=>c.operation==='qemu-network-save'),{operation:'qemu-network-save',name,route:{protocol:'socks5',proxy_host:'127.0.0.1',proxy_port:1080,policy:'upstream'}});
  assert.equal(vm.state,'Stopped');assert.equal(nodes().find(n=>n.attrs?.role==='switch').attrs['aria-checked'],'false');
  const removal=()=>nodes().find(n=>n.title==='Удалить VM');
  allowed=false;await removal().handlers.click();assert(!calls.some(c=>c.operation==='qemu-remove'));
  allowed=true;const before=confirms.length;await removal().handlers.click();assert.equal(confirms.length-before,2);assert(calls.some(c=>c.operation==='qemu-remove'));
 }finally{for(const k of ['document','location','history','window','fetch'])delete globalThis[k];}
});

test("network check is in the running VM header and environment/filter settings use real owner operations",async()=>{
  const root=new Element('div'),name='lyra-qemu-test',calls=[];
  const vm={name,state:'Running',cpus:2,memory_mib:4096,disk_gib:16,mounts:[],preferences:{resources:null,proxy:null,filter:{mode:"hide",ip:true,mac:true,host:true,paths:true,literals:[]}}};
  const all={projects:[],project_groups:[],project_groups_active:true,qemu:{regions:{utc:{country:"Default",city:"UTC",locale:"C",zone:"Etc/UTC"},tokyo:{country:"Japan",city:"Tokyo",locale:"ja_JP",zone:"Asia/Tokyo"}},capabilities:{project_groups:true,persistent_vm_preferences:true,vm_network_check:true,vm_environment:true,lyra_filter:true},vms:[vm],errors:[]}};
  Object.assign(globalThis,{document:{createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}},location:{hash:'#owner='+owner,pathname:'/'},history:{replaceState(){}},window:{confirm:()=>true},fetch:async(_,r)=>{
    const req=JSON.parse(r.body);calls.push(req);if(req.operation==="qemu-network-check")return Response.json({status:"online",ip:"203.0.113.42"});
    if(req.operation==="qemu-environment-save")vm.preferences.environment_pending=req.environment;
    if(req.operation==="qemu-filter-save")vm.preferences.filter=req.filter;return Response.json(all);
  }});
  try{
    await mountFixture();const nodes=()=>[...root.all()];const click=t=>nodes().find(n=>n.tag==='button'&&n.words===t).handlers.click();
    await click('Виртуальные машины');await nodes().find(n=>n.title==='Проверить сеть').handlers.click();assert(root.words.includes('203.0.113.42'));assert.deepEqual(calls.find(x=>x.operation==="qemu-network-check"),{operation:"qemu-network-check",name});
    const dashboard=nodes().find(n=>n.className==='machine-isolation-grid');
    assert(dashboard.words.includes('Без интернета'));assert(dashboard.words.includes('Не задан'));
    for(const label of ["Настройки прокси","Настройки окружения"]){
      const lock=nodes().find(n=>n.attrs?.["aria-label"]===label);
      assert.equal(lock.attrs["aria-disabled"],"true");
      assert.equal(lock.title,"Выключите VM, чтобы изменить настройки");
      await lock.handlers.click();assert.equal(lock.attrs["aria-expanded"],"false");
    }
    vm.state="Stopped";await click("Проекты");await click("Виртуальные машины");
    await nodes().find(n=>n.title==='Настройки окружения').handlers.click();
    const zone=nodes().filter(n=>n.tag==='label'&&n.words.startsWith('Часовой пояс')).at(-1).children.find(n=>n.tag==='select');zone.value='tokyo';
    await click('Сохранить окружение');assert.deepEqual(calls.find(x=>x.operation==="qemu-environment-save").environment,{region:"utc",language:"utc",timezone:"tokyo"});
    assert(root.words.includes("Phantom"));
    assert(nodes().find(n=>n.className==='machine-isolation-grid').words.includes('Tokyo'));
    const mode=nodes().find(n=>n.tag==='select'&&n.children.some(o=>o.value==="aliases"));mode.value="aliases";await click('Сохранить фильтр');assert.equal(calls.find(x=>x.operation==="qemu-filter-save").filter.mode,"aliases");
  }finally{for(const k of ['document','location','history','window','fetch'])delete globalThis[k];}
});

test("new VM creation includes typed environment and explicitly enabled management",async()=>{
 const root=new Element('div'),calls=[];
 const all={projects:[],project_groups:[],project_groups_active:true,qemu:{regions:{utc:{country:"Default",city:"UTC",locale:"C",zone:"Etc/UTC"},tokyo:{country:"Japan",city:"Tokyo",locale:"ja_JP",zone:"Asia/Tokyo"}},capabilities:{project_groups:true,persistent_vm_preferences:true,vm_environment:true,local_ssh:true},vms:[],errors:[]}};
 Object.assign(globalThis,{document:{createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}},location:{hash:'#owner='+owner,pathname:'/'},history:{replaceState(){}},window:{confirm:()=>true},fetch:async(_,r)=>{calls.push(JSON.parse(r.body));return Response.json(all);}});
 try{
  await mountFixture();const nodes=()=>[...root.all()];const click=t=>nodes().find(n=>n.tag==='button'&&n.words===t).handlers.click();
  await click('Виртуальные машины');
  nodes().find(n=>n.placeholder==='Введите название').value='fixture';
  const localeNodes=nodes().filter(n=>n.tag==='option'&&n.value==='tokyo');
  assert(localeNodes.some(n=>n.words.includes('🇯🇵')&&n.words.includes('Японский')));
  assert(localeNodes.every(n=>n.words.includes('🇯🇵')));
  assert(nodes().some(n=>n.tag==='option'&&n.value==='utc'&&n.words.includes('🌐')));
  nodes().find(n=>n.tag==='label'&&n.words.startsWith('Язык системы')).children.find(n=>n.tag==='select').value='tokyo';
  nodes().find(n=>n.tag==='label'&&n.words.startsWith('Часовой пояс')).children.find(n=>n.tag==='select').value='tokyo';
  const createResources=nodes().find(n=>n.className==='vm-resource-grid vm-create-resources');const ranges=[...createResources.all()].filter(n=>n.type==='range');ranges[0].value='6';ranges[1].value='5';[...createResources.all()].find(n=>n.type==='number').value='37';
  await click('Создать');const req=calls.find(c=>c.operation==="qemu-create-configured");assert.equal(req.name,"lyra-qemu-fixture");assert.equal(req.cpus,6);assert.equal(req.memory,6144);assert.equal(req.disk_gib,37);assert.equal(req.ssh,true);assert.deepEqual(req.environment,{region:"utc",language:"tokyo",timezone:"tokyo"});
 }finally{for(const k of ['document','location','history','window','fetch'])delete globalThis[k];}
});

test("relyra Filter custom rule and category labels, owner-only real preview contract",async()=>{
 const root=new Element('div'),name='lyra-qemu-test',calls=[];
 const vm={name,state:'Stopped',cpus:2,memory_mib:4096,disk_gib:16,mounts:[],preferences:{resources:null,filter:{mode:"hide",ip:true,mac:true,host:true,paths:true,literals:["old-secret"]}}};
 const all={projects:[],project_groups:[],project_groups_active:true,qemu:{capabilities:{project_groups:true,persistent_vm_preferences:true,lyra_filter:true},vms:[vm],errors:[]}};
 Object.assign(globalThis,{document:{createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}},location:{hash:'#owner='+owner,pathname:'/'},history:{replaceState(){}},window:{confirm:()=>true},fetch:async(_,r)=>{
   const req=JSON.parse(r.body);calls.push(req);
   if(req.operation==="qemu-filter-preview")return Response.json({before:"old-secret",after:"[MY_SECRET]"});
   if(req.operation==="qemu-filter-save")vm.preferences.filter=req.filter;return Response.json(all);
 }});
 try{
  await mountFixture();const nodes=()=>[...root.all()];const click=t=>nodes().find(n=>n.tag==='button'&&n.words===t).handlers.click();
  await click('Виртуальные машины');
  const mode=nodes().find(n=>n.tag==='select'&&n.children.some(o=>o.value==="aliases"));mode.value="aliases";mode.handlers.change();
  const source=nodes().find(n=>n.placeholder==="Исходное значение");assert.equal(source.value,"old-secret");
  const rule=nodes().find(n=>n.placeholder==="Метка");rule.value="MY_SECRET";
  nodes().find(n=>n.placeholder==="IP").value="MY_IP";
  await click("Предпросмотр");const preview=calls.find(x=>x.operation==="qemu-filter-preview");assert.deepEqual(preview.filter.rules,[{source:"old-secret",alias:"MY_SECRET",synthetic:""}]);assert.equal(preview.filter.templates.IP,"MY_IP");
  assert(root.words.includes("[MY_SECRET]"));
  assert(!calls.some(x=>x.operation==="qemu-filter-save"));
  await click("Сохранить фильтр");assert.deepEqual(calls.find(x=>x.operation==="qemu-filter-save").filter,preview.filter);
 }finally{for(const k of ['document','location','history','window','fetch'])delete globalThis[k];}
});

test("relyra Filter modes are separate and selected-only scope hides global categories",async()=>{
 const root=new Element('div'),name='lyra-qemu-test',calls=[];
 const vm={name,state:'Stopped',cpus:2,memory_mib:4096,disk_gib:16,mounts:[],preferences:{resources:null,filter:{mode:"aliases",scope:"all",ip:true,mac:true,host:true,paths:true,literals:[],templates:{IP:"DISPLAY"},rules:[{source:"10.1.2.3",alias:"MY_IP",synthetic:"192.0.2.42"}]}}};
 const all={projects:[],project_groups:[],project_groups_active:true,qemu:{capabilities:{project_groups:true,persistent_vm_preferences:true,lyra_filter:true},vms:[vm],errors:[]}};
 Object.assign(globalThis,{document:{createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}},location:{hash:'#owner='+owner,pathname:'/'},history:{replaceState(){}},window:{confirm:()=>true},fetch:async(_,r)=>{
   const req=JSON.parse(r.body);calls.push(req);
   if(req.operation==="qemu-filter-discover")return Response.json({values:["10.1.2.3","/Users/example","example","02:00:00:00:00:01"]});
   if(req.operation==="qemu-filter-preview")return Response.json({before:"10.1.2.3 10.1.2.4",after:"192.0.2.42 10.1.2.4"});
   return Response.json(all);
 }});
 try{
  await mountFixture();const nodes=()=>[...root.all()];const click=t=>nodes().find(n=>n.tag==='button'&&n.words===t).handlers.click();
  await click('Виртуальные машины');
  const mode=nodes().find(n=>n.tag==='select'&&n.children.some(o=>o.value==="synthetic"));
  const scope=nodes().find(n=>n.tag==='select'&&n.children.some(o=>o.value==="listed"));
  mode.value="synthetic";mode.handlers.change();scope.value="listed";scope.handlers.change();
  assert(nodes().find(n=>n.className==="vm-filter-grid").hidden);
  assert(!nodes().some(n=>n.placeholder==="Метка"));
  assert.equal(nodes().find(n=>n.placeholder==="Тестовое значение (или автоматически)").value,"192.0.2.42");
  await click("Предпросмотр");
  const rule=calls.find(c=>c.operation==="qemu-filter-preview").filter;
  assert.equal(rule.scope,"listed");assert.equal(rule.mode,"synthetic");assert.equal(rule.rules[0].synthetic,"192.0.2.42");
  assert(root.words.includes("192.0.2.42 10.1.2.4"));
  mode.value="hide";mode.handlers.change();assert(!nodes().some(n=>n.placeholder==="Тестовое значение (или автоматически)"||n.placeholder==="Метка"));
  mode.value="aliases";mode.handlers.change();assert.equal(nodes().find(n=>n.placeholder==="Метка").value,"MY_IP");
  await click("Обнаружить мои данные");
  assert.deepEqual(nodes().filter(n=>n.placeholder==="Исходное значение").map(n=>n.value),["10.1.2.3","/Users/example","example","02:00:00:00:00:01"]);
  assert(!calls.some(c=>c.operation==="qemu-filter-save"));
  await click("Обнаружить мои данные");
  assert.equal(nodes().filter(n=>n.placeholder==="Исходное значение").length,4);
  assert.equal(nodes().find(n=>n.placeholder==="Метка").value,"MY_IP");
  assert(nodes().some(n=>n.tag==="table"&&n.className==="vm-filter-table"));
  mode.value="synthetic";mode.handlers.change();
  const testValues=nodes().filter(n=>n.placeholder==="Тестовое значение (или автоматически)").map(n=>n.value);
  assert.deepEqual(testValues,["192.0.2.42","/example/home/example-user","example-user","02:00:00:00:00:01"]);
  assert(!calls.some(c=>c.operation==="qemu-filter-save"));
  await click("Обнаружить мои данные");
  assert.deepEqual(nodes().filter(n=>n.placeholder==="Тестовое значение (или автоматически)").map(n=>n.value),testValues);

 }finally{for(const k of ['document','location','history','window','fetch'])delete globalThis[k];}
});

test("relyra Filter initializes a selected synthetic draft without changing existing protection",async()=>{
 const root=new Element('div'),name='lyra-qemu-test',calls=[];
 const vm={name,state:'Stopped',cpus:2,memory_mib:4096,disk_gib:16,mounts:[],preferences:{filter_configured:false,filter:{mode:"hide",scope:"all",ip:true,mac:true,host:true,paths:true,literals:[],rules:[],templates:{}}}};
 const all={projects:[],project_groups:[],project_groups_active:true,qemu:{capabilities:{project_groups:true,persistent_vm_preferences:true,lyra_filter:true},vms:[vm],errors:[]}};
 Object.assign(globalThis,{document:{createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}},location:{hash:'#owner='+owner,pathname:'/'},history:{replaceState(){}},window:{confirm:()=>true},fetch:async(_,r)=>{calls.push(JSON.parse(r.body));return Response.json(all);}});
 try{
  await mountFixture();const nodes=()=>[...root.all()];
  await nodes().find(n=>n.tag==='button'&&n.words==='Виртуальные машины').handlers.click();
  assert.equal(nodes().find(n=>n.tag==='select'&&n.children.some(o=>o.value==="synthetic")).value,"synthetic");
  assert.equal(nodes().find(n=>n.tag==='select'&&n.children.some(o=>o.value==="listed")).value,"listed");
  assert(!calls.some(c=>c.operation==="qemu-filter-save"));
  assert(root.words.includes("До сохранения действует стандартное скрытие"));
 }finally{for(const k of ['document','location','history','window','fetch'])delete globalThis[k];}
});

test("owner worktree is available for a stopped SSH VM, not an unsupported checkout",async()=>{
 const root=new Element("div"),name="lyra-qemu-test",id="d".repeat(32),key="a".repeat(16),calls=[];
 const path="/home/demo/repo",git_state={git:true,root:path,repository_writable:true,owner_worktree:true,worktree:false};
 const p={id,name:"Alpha",enabled:true,folders:[{key,mode:"read-write",main:true,root:path,target:"/home/ubuntu/projects/repo",available:true}],git_state};
 const vm={name,state:"Stopped",cpus:2,memory_mib:4096,disk_gib:16,local_ssh:{state:"stopped"},mounts:[{key,mode:"read-write",filters:{private:true}}]};
 const all={projects:[{root:path,key,shared:true,sessions:{}}],project_groups_active:true,project_groups:[p],qemu:{capabilities:{project_groups:true,local_ssh:true},vms:[vm],errors:[]}};
 Object.assign(globalThis,{document:{createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}},location:{hash:"#owner="+owner,pathname:"/"},history:{replaceState(){}},window:{confirm:()=>true},fetch:async(_,r)=>{const v=JSON.parse(r.body);calls.push(v);return Response.json(v.operation==="worktree-list"?{worktrees:[]}:all);}});
 try{
  await mountFixture();
  const button=label=>[...root.all()].find(n=>n.tag==="button"&&n.words===label);
  const click=label=>{const b=button(label);assert(b,label);assert(!b.disabled,label);return b.handlers.click();};
  assert(root.words.includes("worktree для остановленной VM"));
  await click("Виртуальные машины");await click("Создать worktree");
  assert(calls.some(v=>v.operation==="worktree-create"&&v.name===name&&v.project===key));
  git_state.owner_worktree=false;
  await click("Проекты");await click("Виртуальные машины");
  assert(button("Создать worktree").disabled);
 }finally{for(const k of ["document","location","history","window","fetch"])delete globalThis[k];}
});

test("owner update tab exposes status and explicit opt-in only",async()=>{
  const root=new Element("div"),calls=[];let automatic=false,allow=false,unenrolled=true;
  globalThis.document={createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}};
  globalThis.window={confirm:()=>allow};
  globalThis.location={hash:"#owner="+owner,pathname:"/"};globalThis.history={replaceState(){}};
  globalThis.fetch=async(path,r)=>{
    assert.equal(r.headers["X-Lyra-Owner"],owner);
    const v=JSON.parse(r.body);calls.push(v);
    if(v.operation==="release-update-status")return Response.json(unenrolled?{state:"unenrolled"}:{state:"enrolled",current:"1.0.0",highest:"1.1.0",automatic});
    if(v.operation==="release-auto-configure"){automatic=v.enabled;return Response.json({state:"enrolled",current:"1.0.0",highest:"1.1.0",automatic});}
    return Response.json({projects:[],qemu:{vms:[],errors:[]}});
  };
  try{
    await mountFixture();
    const find=label=>[...root.all()].find(n=>n.tag==="button"&&n.words===label);
    const click=async label=>{const b=find(label);assert(b,label);await b.handlers.click();};
    await click("Обновления");assert(root.words.includes("Ключ релизов ещё не настроен"));assert(!find("Включить автообновление"));
    unenrolled=false;await click([...root.all()].find(n=>n.attrs?.["aria-current"]==="page").words);assert(root.words.includes("Установленная версия: 1.0.0"));
    await click("Включить автообновление");assert(!calls.some(v=>v.operation==="release-auto-configure"));
    allow=true;await click("Включить автообновление");
    assert.deepEqual(calls.find(v=>v.operation==="release-auto-configure"),{name:"",operation:"release-auto-configure",enabled:true});
    assert(find("Выключить автообновление"));await click("Выключить автообновление");assert(find("Включить автообновление"));
    for(const op of ["release-apply","release-rollback","release-enroll"])await assert.rejects(client(token,owner,()=>{throw Error("sent");})(op),/Нет доступа/);
  }finally{for(const k of ["document","window","location","history","fetch"])delete globalThis[k];}
});

test("first VM creation prepares only a missing base with an explicit source before create",async()=>{
  for(const image_ready of [false,true]){
    const root=new Element('div'),calls=[];
    const all={projects:[],project_groups:[],project_groups_active:true,qemu:{image_ready,capabilities:{project_groups:true,image_prepare:true},vms:[],errors:[]}};
    Object.assign(globalThis,{document:{createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}},location:{hash:'#owner='+owner,pathname:'/'},history:{replaceState(){}},window:{confirm:()=>true},fetch:async(_,r)=>{
      const req=JSON.parse(r.body);calls.push(req);
      if(req.operation==='qemu-base-prepare')return Response.json({image_ready:true,verified:true});
      return Response.json(all);
    }});
    try{
      await mountFixture();
      const nodes=()=>[...root.all()];const click=t=>nodes().find(n=>n.tag==='button'&&n.words===t).handlers.click();
      await click('Виртуальные машины');nodes().find(n=>n.tag==='input'&&n.placeholder==='Введите название').value='fixture';
      if(!image_ready){
        const source=nodes().find(n=>n.tag==='select'&&n.children.some(o=>o.value==='official'));
        assert.equal(source.value,'official');source.value='local';source.handlers.change();
        nodes().find(n=>n.tag==='input'&&n.placeholder==='/абсолютный/путь/к/официальному-образу.img').value='/private/original.img';
      }
      await click('Создать');
      const effects=calls.filter(c=>c.operation==='qemu-base-prepare'||c.operation==='qemu-create');
      assert.deepEqual(effects.map(c=>c.operation),image_ready?['qemu-create']:['qemu-base-prepare','qemu-create']);
      if(!image_ready)assert.deepEqual(effects[0],{operation:'qemu-base-prepare',name:'',source:'local',path:'/private/original.img'});
      assert.equal(effects.at(-1).name,'lyra-qemu-fixture');
      assert(!Object.hasOwn(effects.at(-1),'path'));
    }finally{for(const k of ['document','location','history','window','fetch'])delete globalThis[k];}
  }
});

test("failed first base verification never creates a VM",async()=>{
  const root=new Element('div'),calls=[];
  const all={projects:[],project_groups:[],project_groups_active:true,qemu:{image_ready:false,capabilities:{project_groups:true,image_prepare:true},vms:[],errors:[]}};
  Object.assign(globalThis,{document:{createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}},location:{hash:'#owner='+owner,pathname:'/'},history:{replaceState(){}},window:{confirm:()=>true},fetch:async(_,r)=>{
    const req=JSON.parse(r.body);calls.push(req);
    if(req.operation==='qemu-base-prepare')return Response.json({error:'Pinned image unavailable'},{status:409});
    return Response.json(all);
  }});
  try{
    await mountFixture();const nodes=()=>[...root.all()];const click=t=>nodes().find(n=>n.tag==='button'&&n.words===t).handlers.click();
    await click('Виртуальные машины');nodes().find(n=>n.tag==='input'&&n.placeholder==='Введите название').value='fixture';
    await click('Создать');assert.deepEqual(calls.find(c=>c.operation==='qemu-base-prepare'),{name:'',operation:'qemu-base-prepare',source:'official'});
    assert(!calls.some(c=>c.operation==='qemu-create'));assert(root.words.includes('Pinned image unavailable'));
  }finally{for(const k of ['document','location','history','window','fetch'])delete globalThis[k];}
});

test("Paseo package stage is advertised only by capability and requires running isolated console and SSH",async()=>{
  const name='lyra-qemu-test';
  for(const [suffix,cap,overrides,visible,disabled] of [
    ['no-cap',false,{},false,true],['stopped',true,{state:'Stopped'},true,true],
    ['no-console',true,{console:false},true,true],['no-ssh',true,{local_ssh:null},true,true],
    ['pending-ssh',true,{local_ssh:{state:'pending'}},true,true],['mounted',true,{mounts:[{key:'a'.repeat(16),mode:'read-only'}]},true,true],
    ['proxy',true,{network:'socks5'},true,true],['ready',true,{},true,false],
  ]){
    const root=new Element('div'),calls=[];
    const vm={name,state:'Running',console:true,network:'offline',local_ssh:{state:'ready'},cpus:2,memory_mib:4096,disk_gib:16,mounts:[],...overrides};
    const all={projects:[],project_groups:[],project_groups_active:true,qemu:{capabilities:{local_ssh:true,project_groups:true,paseo_package_stage:cap},vms:[vm],errors:[]}};
    Object.assign(globalThis,{document:{createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}},location:{hash:'#owner='+owner,pathname:'/'},history:{replaceState(){}},window:{confirm:()=>true},fetch:async(_,r)=>{calls.push(JSON.parse(r.body));return Response.json(all);}});
    try{
      await mountFixture();const nodes=()=>[...root.all()];
      await nodes().find(n=>n.tag==='button'&&n.words==='Виртуальные машины').handlers.click();
      const stage=nodes().find(n=>n.tag==='button'&&n.words==='Подготовить пакеты Paseo');
      assert.equal(!!stage,visible,suffix);if(visible)assert.equal(stage.disabled,disabled,suffix);
      assert(!calls.some(c=>c.operation==='qemu-paseo-stage'));
    }finally{for(const k of ['document','location','history','window','fetch'])delete globalThis[k];}
  }
});

test("Paseo package stage rechecks local SSH, confirms before current generation request and never starts daemon",async()=>{
  const root=new Element('div'),name='lyra-qemu-test',calls=[],terminal='a'.repeat(32);
  let confirmed=false,questions=[];
  const vm={name,state:'Running',console:true,network:'offline',local_ssh:{state:'pending'},cpus:2,memory_mib:4096,disk_gib:16,mounts:[]};
  const all={projects:[],project_groups:[],project_groups_active:true,qemu:{capabilities:{local_ssh:true,project_groups:true,paseo_package_stage:true},vms:[vm],errors:[]}};
  const proof={state:'ready',host:'127.0.0.1',port:2222,user:'ubuntu',fingerprint:'SHA256:'+'a'.repeat(43),alias:name,config_path:'/private/state/vms/'+name+'/ssh/client.conf'};
  Object.assign(globalThis,{document:{createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}},location:{hash:'#owner='+owner,pathname:'/'},history:{replaceState(){}},window:{confirm:m=>{questions.push(m);return confirmed;}},fetch:async(_,r)=>{
    const req=JSON.parse(r.body);calls.push(req);
    if(req.operation==='qemu-ssh-info')return Response.json({local_ssh:proof});
    if(req.operation==='qemu-console-open')return Response.json({terminal});
    if(req.operation==='qemu-paseo-stage')return Response.json({state:'staged',version:'0.22.4',arch:'arm64',daemon_started:false,provider_configured:false});
    return Response.json(all);
  }});
  try{
    await mountFixture();const nodes=()=>[...root.all()];const btn=t=>nodes().find(n=>n.tag==='button'&&n.words===t);const click=t=>btn(t).handlers.click();
    await click('Виртуальные машины');assert(btn('Подготовить пакеты Paseo').disabled);
    await click('Проверить SSH для Paseo');assert(!btn('Подготовить пакеты Paseo').disabled);
    assert.deepEqual(calls.find(c=>c.operation==='qemu-ssh-info'),{name,operation:'qemu-ssh-info',verify:true});
    await click('Подготовить пакеты Paseo');assert.equal(questions.length,1);
    assert(!calls.some(c=>c.operation==='qemu-console-open'||c.operation==='qemu-paseo-stage'));
    confirmed=true;await click('Подготовить пакеты Paseo');assert.equal(questions.length,2);
    assert.deepEqual(calls.filter(c=>c.operation==='qemu-console-open'||c.operation==='qemu-paseo-stage'),[
      {name,operation:'qemu-console-open'},{name,operation:'qemu-paseo-stage',terminal}
    ]);
    assert(root.words.includes('Пакеты Paseo 0.22.4 подготовлены. Демон не запущен, провайдеры не настроены.'));
    assert(btn('Подготовить пакеты Paseo').disabled);
    assert(!root.words.includes(proof.config_path));
  }finally{for(const k of ['document','location','history','window','fetch'])delete globalThis[k];}
});

test("Paseo package stage refuses malformed terminal or unconfirmed receipt and does not retry",async()=>{
  for(const [suffix,opened,result,expected] of [
    ['terminal',{terminal:'invalid'},null,0],['receipt',{terminal:'b'.repeat(32)},{state:'staged',version:'0.22.4',arch:'arm64',daemon_started:true,provider_configured:false},1],
    ['cache-missing',{terminal:'b'.repeat(32)},null,1],
  ]){
    const root=new Element('div'),name='lyra-qemu-test',calls=[];
    const vm={name,state:'Running',console:true,network:'offline',local_ssh:{state:'ready'},cpus:2,memory_mib:4096,disk_gib:16,mounts:[]};
    const all={projects:[],project_groups:[],project_groups_active:true,qemu:{capabilities:{local_ssh:true,project_groups:true,paseo_package_stage:true},vms:[vm],errors:[]}};
    Object.assign(globalThis,{document:{createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}},location:{hash:'#owner='+owner,pathname:'/'},history:{replaceState(){}},window:{confirm:()=>true},fetch:async(_,r)=>{
      const req=JSON.parse(r.body);calls.push(req);
      if(req.operation==='qemu-console-open')return Response.json(opened);
      if(req.operation==='qemu-paseo-stage')return result?Response.json(result):Response.json({error:'Verified cache missing'},{status:409});
      return Response.json(all);
    }});
    try{
      await mountFixture();const nodes=()=>[...root.all()];const btn=t=>nodes().find(n=>n.tag==='button'&&n.words===t);const click=t=>btn(t).handlers.click();
      await click('Виртуальные машины');await click('Подготовить пакеты Paseo');
      assert.equal(calls.filter(c=>c.operation==='qemu-console-open').length,1);
      assert.equal(calls.filter(c=>c.operation==='qemu-paseo-stage').length,expected);
      assert(root.words.includes('Подготовка не подтверждена'));
      assert(!root.words.includes('Пакеты Paseo 0.22.4 подготовлены.'));
      assert(btn('Подготовить пакеты Paseo').disabled);
    }finally{for(const k of ['document','location','history','window','fetch'])delete globalThis[k];}
  }
});

test("automatic Paseo preparation requires current capability, SSH and no effective mounts",async()=>{
  const key='a'.repeat(16),id='b'.repeat(16),name='lyra-qemu-fixture';
  for(const [suffix,cap,ssh,legacy,common,groups] of [
    ['no-capability',false,true,false,[],[]],['no-ssh',true,false,false,[],[]],
    ['clean',true,true,false,[],[]],['common',true,true,false,[{key,mode:'read-only',root:'/home/demo/shared',target:'/home/ubuntu/common/shared',available:true}],[]],
    ['project',true,true,false,[],[{id,name:'Alpha',enabled:true,folders:[{key,mode:'read-only',main:true,root:'/home/demo/project',available:true}]}]],
    ['disabled-project',true,true,false,[],[{id,name:'Alpha',enabled:false,folders:[{key,mode:'read-only',main:true,root:'/home/demo/project',available:true}]}]],
    ['legacy',true,true,true,[],[]],
  ]){
    const root=new Element('div'),calls=[];
    const project={root:'/home/demo/project',key,shared:true,sessions:{}};
    const all={projects:legacy?[project]:[],project_groups:groups,common_folders:common,project_groups_active:true,qemu:{image_ready:true,capabilities:{local_ssh:ssh,project_groups:!legacy,paseo_first_boot:cap,paseo_first_boot_auto:cap},vms:[],errors:[]}};
    Object.assign(globalThis,{document:{createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}},location:{hash:'#owner='+owner,pathname:'/'},history:{replaceState(){}},window:{confirm:()=>true},fetch:async(_,r)=>{calls.push(JSON.parse(r.body));return Response.json(all);}});
    try{
      await mountFixture();const nodes=()=>[...root.all()];const click=t=>nodes().find(n=>n.tag==='button'&&n.words===t).handlers.click();
      await click('Виртуальные машины');nodes().find(n=>n.tag==='input'&&n.placeholder==='Введите название').value='fixture';
      const checkbox=label=>nodes().find(n=>n.tag==='label'&&n.words.trim()===label)?.children.find(n=>n.tag==='input');
      assert.equal(checkbox('Подготовить пакеты Paseo при первом запуске'),undefined);
      assert.equal(checkbox('Локальное SSH-управление'),undefined);
      const enabled=cap&&ssh&&!common.length&&!groups.some(g=>g.enabled&&g.folders.length)&&!legacy;
      if(legacy){const mode=nodes().find(n=>n.tag==='select'&&n.children.some(o=>o.value==='read-only'));mode.value='read-only';}
      await click('Создать');const req=calls.find(c=>c.operation==='qemu-create');assert(req,suffix);assert.equal(req.name,name);if(ssh)assert.equal(req.ssh,true);
      if(enabled)assert.equal(req.paseo_first_boot,"auto",suffix);else assert(!Object.hasOwn(req,'paseo_first_boot'),suffix);
      assert(!calls.some(c=>c.operation==='qemu-paseo-stage'||c.operation==='qemu-console-open'));
    }finally{for(const k of ['document','location','history','window','fetch'])delete globalThis[k];}
  }
});

test("configured VMs request auto preparation without checkboxes or browser stage",async()=>{
  const root=new Element('div'),calls=[];
  const all={projects:[],project_groups:[],common_folders:[],project_groups_active:true,qemu:{image_ready:true,regions:{utc:{country:'Default',city:'UTC',locale:'C',zone:'Etc/UTC'}},capabilities:{local_ssh:true,vm_environment:true,project_groups:true,paseo_first_boot:true,paseo_first_boot_auto:true},vms:[],errors:[]}};
  Object.assign(globalThis,{document:{createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}},location:{hash:'#owner='+owner,pathname:'/'},history:{replaceState(){}},window:{confirm:()=>true},fetch:async(_,r)=>{calls.push(JSON.parse(r.body));return Response.json(all);}});
  try{
    await mountFixture();const nodes=()=>[...root.all()];const click=t=>nodes().find(n=>n.tag==='button'&&n.words===t).handlers.click();
    const stage=()=>nodes().find(n=>n.tag==='label'&&n.words.trim()==='Подготовить пакеты Paseo при первом запуске')?.children.find(n=>n.tag==='input');
    await click('Виртуальные машины');nodes().find(n=>n.tag==='input'&&n.placeholder==='Введите название').value='fixture';assert(!stage());
    await click('Создать');const effects=calls.filter(c=>c.operation==='qemu-create-configured');assert.equal(effects.length,1);assert.equal(effects[0].paseo_first_boot,'auto');assert.equal(effects[0].ssh,true);
    assert(!calls.some(c=>c.operation==='qemu-paseo-stage'||c.operation==='qemu-console-open'));
  }finally{for(const k of ['document','location','history','window','fetch'])delete globalThis[k];}
});

test("first boot Paseo state is rendered from native catalog without browser polling or repeating stage",async()=>{
  const root=new Element('div'),calls=[];
  const states=['pending','staged','failed','ambiguous'];
  const vms=states.map(state=>({name:'lyra-qemu-'+state,state:'Running',console:true,network:'offline',local_ssh:{state:'ready'},cpus:2,memory_mib:4096,disk_gib:16,mounts:[],preferences:{paseo_first_boot:{state}}}));
  const all={projects:[],project_groups:[],common_folders:[],project_groups_active:true,qemu:{image_ready:true,capabilities:{local_ssh:true,project_groups:true,paseo_first_boot:true,paseo_package_stage:true},vms,errors:[]}};
  Object.assign(globalThis,{document:{createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}},location:{hash:'#owner='+owner,pathname:'/'},history:{replaceState(){}},window:{confirm:()=>true},fetch:async(_,r)=>{calls.push(JSON.parse(r.body));return Response.json(all);}});
  try{
    await mountFixture();const nodes=()=>[...root.all()];await nodes().find(n=>n.tag==='button'&&n.words==='Виртуальные машины').handlers.click();
    for(const text of ['ожидает подготовки при первом запуске','пакеты подготовлены. Демон не запущен','подготовка при первом запуске не выполнена','результат подготовки не подтверждён'])assert(root.words.includes(text));
    const stage=nodes().filter(n=>n.tag==='button'&&n.words==='Подготовить пакеты Paseo');assert.equal(stage.length,4);assert(stage[0].disabled);assert(stage.slice(1).every(b=>!b.disabled));
    assert(!calls.some(c=>c.operation==='qemu-paseo-stage'||c.operation==='qemu-console-open'));
  }finally{for(const k of ['document','location','history','window','fetch'])delete globalThis[k];}
});

test("first-run VM setup and optional Paseo settings are separate; defaults prefill only new VMs",async()=>{
  const root=new Element('div'),calls=[];let allow=false,badReceipt=false;
  const candidate={path:'/Applications/Paseo.app',kind:'desktop-app',version:'0.22.4'};
  const host={platform:'macos',selection_supported:true,selected:null,candidates:[candidate],connection:'not-checked'};
  const observation={qemu:true,image_tool:true,ssh:true,curl:true,ubuntu:'missing',paseo:'missing'};
  const standard={cpus:2,memory:4096,disk_gib:16,environment:{region:'utc',language:'utc',timezone:'utc'}};
  const all={projects:[],project_groups:[],project_groups_active:true,qemu:{available:true,image_ready:false,vm_defaults:structuredClone(standard),regions:{utc:{country:'Default',city:'UTC',locale:'C',zone:'Etc/UTC'},berlin:{country:'Germany',city:'Berlin',locale:'de_DE',zone:'Europe/Berlin'},london:{country:'UK',city:'London',locale:'en_GB',zone:'Europe/London'},moscow:{country:'Russia',city:'Moscow',locale:'ru_RU',zone:'Europe/Moscow'}},capabilities:{onboarding:true,vm_defaults:true,paseo_host_selection:true,vm_environment:true,local_ssh:true,image_prepare:true,project_groups:true},vms:[],errors:[]}};
  Object.assign(globalThis,{document:{createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}},location:{hash:'#owner='+owner,pathname:'/'},history:{replaceState(){}},window:{confirm:()=>allow},fetch:async(_,r)=>{
    const req=JSON.parse(r.body);calls.push(req);
    if(req.operation==='onboarding-status')return Response.json(observation);
    if(req.operation==='paseo-host-status')return Response.json(host);
    if(req.operation==='paseo-host-select'){
      if(req.path!==candidate.path)return Response.json({error:'Не распознано'},{status:409});
      host.selected={state:'selected',...candidate};return Response.json(host);
    }
    if(req.operation==='paseo-host-clear'){host.selected=null;return Response.json(host);}
    if(req.operation==='vm-defaults-save'){all.qemu.vm_defaults=req.defaults||structuredClone(standard);return Response.json({vm_defaults:all.qemu.vm_defaults});}
    if(req.operation==='qemu-base-prepare'){observation.ubuntu='ready';all.qemu.image_ready=true;return Response.json({image_ready:true,verified:true});}
    if(req.operation==='paseo-cache-prepare'){
      if(badReceipt)return Response.json({state:'verified-cache',installed:true});
      observation.paseo='ready';return Response.json({state:'verified-cache',component:'relyra-guest-paseo',version:'0.22.4',arch:'arm64',installed:false});
    }
    return Response.json(all);
  }});
  try{
    await mountFixture();
    await new Promise(resolve=>setTimeout(resolve,0));
    const nodes=()=>[...root.all()],find=t=>nodes().find(n=>n.tag==='button'&&n.words===t);
    const click=async t=>{const b=find(t);assert(b,t);assert(!b.disabled,t);await b.handlers.click();};
    const fieldValue=name=>nodes().find(n=>n.tag==='label'&&n.words.startsWith(name)&&n.children.some(c=>c instanceof Element&&(c.tag==='input'||c.tag==='select'))).children.find(c=>c instanceof Element&&(c.tag==='input'||c.tag==='select'));
    assert.deepEqual(calls.map(c=>c.operation),['catalog','release-update-status','onboarding-status']);
    assert(root.words.includes('Подготовка виртуальных машин'));assert(!find('Подготовить кеш Paseo'));
    assert(find('Продолжить к настройкам Paseo').disabled);assert(find('Продолжить без Paseo').disabled);
    fieldValue('Процессоры').value='4';fieldValue('Оперативная память').value='2048';fieldValue('Диск, ГБ').value='20';fieldValue('Региональные форматы').value='berlin';fieldValue('Язык системы').value='london';fieldValue('Часовой пояс').value='moscow';
    await click('Сохранить параметры новых VM');
    assert.deepEqual(calls.find(c=>c.operation==='vm-defaults-save'),{name:'',operation:'vm-defaults-save',defaults:{cpus:4,memory:2048,disk_gib:20,environment:{region:'berlin',language:'london',timezone:'moscow'}}});
    assert(!calls.some(c=>c.operation==='qemu-create'||c.operation==='qemu-base-prepare'));
    await click('Подготовить образ Ubuntu');assert(!calls.some(c=>c.operation==='qemu-base-prepare'));
    allow=true;await click('Подготовить образ Ubuntu');
    assert.deepEqual(calls.find(c=>c.operation==='qemu-base-prepare'),{name:'',operation:'qemu-base-prepare',source:'official'});
    assert(!find('Продолжить без Paseo').disabled);assert(!calls.some(c=>c.operation==='paseo-cache-prepare'));
    await click('Продолжить без Paseo');assert(!root.words.includes('Локальные VM'));assert(nodes().some(n=>n.attrs['aria-label']==='Добавить VM'));
    const createdResources=nodes().find(n=>n.className==='vm-resource-grid vm-create-resources');const ranges=[...createdResources.all()].filter(n=>n.tag==='input'&&n.type==='range');assert.equal(Number(ranges[0].value),4);assert.equal(Number(ranges[1].value),1);assert.equal(Number([...createdResources.all()].find(n=>n.tag==='input'&&n.type==='number').value),20);assert.equal(fieldValue('Региональные форматы').value,'berlin');assert.equal(fieldValue('Язык системы').value,'london');assert.equal(fieldValue('Часовой пояс').value,'moscow');
    await click('Настройка');assert(root.words.includes('Контрольная сумма образа подтверждена'));
    await click('Продолжить к настройкам Paseo');assert(root.words.includes('Отдельный необязательный этап'));assert(!find('Подготовить образ Ubuntu'));
    assert(root.words.includes('Найденные установки'));assert(root.words.includes(candidate.path));
    const path=fieldValue('Путь к установленному Paseo');path.value='/wrong/paseo';await click('Сохранить путь');assert(root.words.includes('Не распознано'));
    await click('Использовать эту установку');assert(root.words.includes('Выбрано: Приложение · 0.22.4'));assert(root.words.includes('Подключение: не проверялось'));
    assert.deepEqual(calls.filter(c=>c.operation==='paseo-host-select').at(-1),{name:'',operation:'paseo-host-select',path:candidate.path});
    assert(!calls.some(c=>c.operation==='paseo-cache-prepare'));
    await click('Проверить установленный Paseo');assert(root.words.includes('Выбрано: Приложение'));
    await click('Очистить выбор');assert(root.words.includes('Установка ещё не выбрана.'));assert.equal(host.selected,null);
    allow=false;await click('Подготовить кеш Paseo');assert(!calls.some(c=>c.operation==='paseo-cache-prepare'));
    const source=nodes().find(n=>n.tag==='select'&&n.children.some(o=>o.value==='local'));source.value='local';source.handlers.change();
    nodes().find(n=>n.tag==='input'&&n.placeholder==='/абсолютный/путь/к/архивам').value='/private/offline-artifacts';
    badReceipt=true;await click('Подготовить кеш Paseo');assert(root.words.includes('Подготовка не подтверждена'));
    assert(!find('Перейти к созданию VM').disabled);
    badReceipt=false;await click('Подготовить кеш Paseo');
    assert.deepEqual(calls.filter(c=>c.operation==='paseo-cache-prepare').at(-1),{name:'',operation:'paseo-cache-prepare',source:'local',path:'/private/offline-artifacts'});
    assert(root.words.includes('Оба официальных архива проверены'));assert(find('Перейти к созданию VM'));
    assert(!calls.some(c=>c.operation==='qemu-create'||c.operation==='qemu-paseo-stage'));
    await click('Назад к настройке VM');assert(!find('Подготовить кеш Paseo'));
    await click('Сбросить параметры');assert.deepEqual(calls.filter(c=>c.operation==='vm-defaults-save').at(-1),{name:'',operation:'vm-defaults-save',defaults:null});
    observation.ubuntu='invalid';await click('Проверить зависимости');assert(root.words.includes('Существующий кеш не прошёл проверку'));assert(find('Продолжить к настройкам Paseo').disabled);
    observation.ubuntu='ready';observation.qemu=false;all.qemu.available=false;await click('Проверить зависимости');assert(root.words.includes('brew install qemu'));assert(find('Продолжить без Paseo').disabled);
  }finally{for(const k of ['document','location','history','window','fetch'])delete globalThis[k];}
});


test("owner Paseo connection is explicit, current-generation only and separately revocable",async()=>{
  const root=new Element('div'),calls=[];let allow=false,badReceipt=false;
  const name='lyra-qemu-test',terminal='a'.repeat(32),password='f'.repeat(48);
  const all={projects:[],qemu:{capabilities:{local_ssh:true,paseo_connection:true},vms:[{name,state:'Running',console:true,network:'offline',local_ssh:{state:'pending'},cpus:2,memory_mib:4096,disk_gib:16,mounts:[],preferences:{paseo_first_boot:{state:'staged'}}}],errors:[]}};
  const ready={state:'ready',host:'127.0.0.1',port:23456,password,version:'0.22.4',desktop_registered:false};
  Object.assign(globalThis,{document:{createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}},location:{hash:'#owner='+owner,pathname:'/'},history:{replaceState(){}},window:{confirm:()=>allow},fetch:async(_,r)=>{
    const req=JSON.parse(r.body);calls.push(req);
    if(req.operation==='qemu-console-open')return Response.json({terminal});
    if(req.operation==='qemu-paseo-connect'||req.operation==='qemu-paseo-connection-status')return Response.json(badReceipt?{...ready,host:'0.0.0.0'}:ready);
    if(req.operation==='qemu-paseo-disconnect')return Response.json({state:'disconnected'});
    return Response.json(all);
  }});
  try{
    await mountFixture();await new Promise(r=>setTimeout(r,0));
    const find=t=>[...root.all()].find(n=>n.tag==='button'&&n.words===t);
    const click=async t=>{const b=find(t);assert(b,t);assert(!b.disabled,t);await b.handlers.click();};
    await click('Виртуальные машины');assert(!calls.some(c=>c.operation.startsWith('qemu-paseo-')));
    await click('Подключить Paseo');assert(!calls.some(c=>c.operation==='qemu-paseo-connect'));
    allow=true;badReceipt=true;await click('Подключить Paseo');assert(root.words.includes('Runtime не подтвердил состояние подключения'));
    badReceipt=false;await click('Проверить подключение');assert(root.words.includes('Локальный daemon Paseo 0.22.4 готов'));assert(find('Подключить Paseo').disabled);
    assert([...root.all()].some(n=>n.tag==='input'&&n.value==='127.0.0.1:23456'&&n.readOnly));
    assert([...root.all()].some(n=>n.tag==='input'&&n.type==='password'&&n.value===password));
    assert.deepEqual(calls.filter(c=>c.operation==='qemu-paseo-connect')[0],{operation:'qemu-paseo-connect',name,terminal});
    await click('Отключить Paseo');assert(root.words.includes('Соединение отключено'));assert(!find('Подключить Paseo').disabled);
    assert.deepEqual(calls.filter(c=>c.operation==='qemu-paseo-disconnect')[0],{operation:'qemu-paseo-disconnect',name,terminal});
    assert(![...root.all()].some(n=>n.value===password));
  }finally{for(const k of ['document','location','history','window','fetch'])delete globalThis[k];}
});

test("folder permission changes keep the confirmed mode until the owner accepts",async()=>{
 const root=new Element("div"), key="c".repeat(16), calls=[];
 const folder={key,root:"/example/shared",mode:"read-only",available:true};
 const catalog={projects:[],project_groups:[],project_groups_active:true,common_folders:[folder],qemu:{capabilities:{project_groups:true},vms:[]}};
 let allow=false;
 const questions=[];
 Object.assign(globalThis,{
   document:{querySelector:s=>s==="#root"?root:{content:token}},
   location:{hash:"#owner="+owner,pathname:"/"},history:{replaceState(){}},
   window:{confirm:q=>{questions.push(q);return allow}},
   fetch:async(_,req)=>{
     const data=JSON.parse(req.body);calls.push(data);
     if(data.operation==="project-common-mode")folder.mode=data.mode;
     return Response.json(catalog);
   }
 });
 try{
   await mountFixture();
   const access=()=>[...root.all()].find(node=>node.attrs["aria-label"]==="Доступ к "+folder.root);
   assert.equal(access().value,"read-only");
   access().value="read-write";await access().handlers.change();
   assert.match(questions[0],/\/example\/shared\nЧтение и запись/);
   assert.equal(access().value,"read-only");
   assert.deepEqual(calls.map(x=>x.operation),["catalog","release-update-status"]);
   allow=true;
   access().value="read-write";await access().handlers.change();
   assert.deepEqual(calls.slice(2),[{name:"",operation:"project-common-mode",key,mode:"read-write"},{name:"",operation:"catalog"}]);
   assert.equal(access().value,"read-write");
 }finally{for(const k of ["document","location","history","window","fetch"])delete globalThis[k]}
});

 test("creation proxy is confirmed, saved on a stopped VM, then starts exactly once",async()=>{
 const root=new Element('div'),calls=[];let allow=false;
 const all={projects:[],project_groups:[],project_groups_active:true,qemu:{available:true,image_ready:true,capabilities:{project_groups:true,persistent_vm_preferences:true,approved_proxy:true},vms:[],errors:[]}};
 Object.assign(globalThis,{document:{createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}},location:{hash:'#owner='+owner,pathname:'/'},history:{replaceState(){}},window:{confirm:()=>allow},fetch:async(_,r)=>{const req=JSON.parse(r.body);calls.push(req);if(req.operation==='qemu-create') all.qemu.vms.push({name:req.name,state:'Stopped',cpus:2,memory_mib:4096,disk_gib:16,mounts:[],preferences:{proxy:null}});if(req.operation==='qemu-network-save'){all.qemu.vms[0].preferences.proxy={protocol:req.route.protocol,proxy_host:req.route.proxy_host,proxy_port:req.route.proxy_port,authenticated:!!req.route.credentials};return Response.json(all.qemu);}if(req.operation==='qemu-action'){assert.equal(req.action,'start');assert(all.qemu.vms[0].preferences.proxy);all.qemu.vms[0].state='Running';return Response.json(all.qemu);}return Response.json(all);}});
 try{
  await mountFixture();const nodes=()=>[...root.all()];const click=t=>nodes().find(n=>n.tag==='button'&&n.words===t).handlers.click();
  await click('Виртуальные машины');nodes().find(n=>n.placeholder==='Введите название').value='fixture';
  const radio=nodes().find(n=>n.type==='radio'&&n.value==='proxy');await radio.handlers.change();
  const credential=label=>nodes().find(n=>n.tag==='label'&&n.words===label).children.find(c=>c.tag==='input');
  const ip=credential('IP');let blocked=false;
  const paste=async text=>{blocked=false;await ip.handlers.paste({clipboardData:{getData:()=>text},preventDefault:()=>{blocked=true;}});return blocked;};
  assert.equal(await paste('127.0.0.1'),false);
  assert.equal(await paste('127.0.0.1:99999:fixture-user:fixture-secret'),true);assert.equal(ip.value,'127.0.0.1');assert.equal(credential('Пароль').value,'');
  assert.equal(await paste('127.0.0.1:3128:fixture-user:fixture:secret\n'),true);
  assert.equal(ip.value,'127.0.0.1');assert.equal(credential('Порт').value,'3128');assert.equal(credential('Логин').value,'fixture-user');assert.equal(credential('Пароль').value,'fixture:secret');assert.equal(credential('Пароль').type,'password');
  assert(!calls.some(c=>c.operation==='qemu-network-save'));
  await click('Создать');assert(!calls.some(c=>c.operation==='qemu-create'));
  allow=true;await click('Создать');const create=calls.find(c=>c.operation==='qemu-create'),save=calls.find(c=>c.operation==='qemu-network-save');
  assert.equal(create.network,'offline');assert(!Object.hasOwn(create,'route'));assert.deepEqual(save,{name:'lyra-qemu-fixture',operation:'qemu-network-save',route:{protocol:'socks5',proxy_host:'127.0.0.1',proxy_port:3128,policy:'upstream',credentials:{username:'fixture-user',password:'fixture:secret'}}});
  const starts=calls.filter(c=>c.operation==='qemu-action');assert.deepEqual(starts,[{name:'lyra-qemu-fixture',operation:'qemu-action',action:'start'}]);assert(calls.indexOf(create)<calls.indexOf(save)&&calls.indexOf(save)<calls.indexOf(starts[0]));assert.equal(all.qemu.vms[0].state,'Running');assert(root.words.includes('VM создана и запущена с сохранённым прокси.'));assert(!root.words.includes('не удалось подтвердить сохранение прокси'));
 }finally{for(const k of ['document','location','history','window','fetch'])delete globalThis[k];}
});


test("creation auto start requires a confirmed stopped VM and never starts after a failed proxy save",async()=>{
 for(const mode of ['offline','proxy-failure','start-failure']){
  const root=new Element('div'),calls=[];
  const all={projects:[],project_groups:[],project_groups_active:true,qemu:{available:true,image_ready:true,capabilities:{project_groups:true,persistent_vm_preferences:true,approved_proxy:true},vms:[],errors:[]}};
  Object.assign(globalThis,{document:{createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}},location:{hash:'#owner='+owner,pathname:'/'},history:{replaceState(){}},window:{confirm:()=>true},fetch:async(_,r)=>{const req=JSON.parse(r.body);calls.push(req);if(req.operation==='qemu-create'){all.qemu.vms.push({name:req.name,state:'Stopped',cpus:2,memory_mib:4096,disk_gib:16,mounts:[],preferences:{proxy:null}});return Response.json(all.qemu);}if(req.operation==='qemu-network-save')return Response.json({error:'fixture rejection'},{status:409});if(req.operation==='qemu-action'){if(mode==='start-failure')return Response.json({error:'fixture start rejected'},{status:409});all.qemu.vms[0].state='Running';return Response.json(all.qemu);}return Response.json(all);}});
  try{await mountFixture();const nodes=()=>[...root.all()];const click=t=>nodes().find(n=>n.tag==='button'&&n.words===t).handlers.click();await click('Виртуальные машины');nodes().find(n=>n.placeholder==='Введите название').value='fixture';if(mode==='proxy-failure')await nodes().find(n=>n.type==='radio'&&n.value==='proxy').handlers.change();await click('Создать');assert.equal(calls.filter(c=>c.operation==='qemu-create').length,1);const starts=calls.filter(c=>c.operation==='qemu-action');assert.equal(starts.length,mode==='proxy-failure'?0:1);assert.equal(all.qemu.vms[0].state,mode==='offline'?'Running':'Stopped');if(mode==='proxy-failure')assert(root.words.includes('автозапуск не выполнен'));if(mode==='start-failure')assert(root.words.includes('запуск не подтверждён'));}
  finally{for(const k of ['document','location','history','window','fetch'])delete globalThis[k];}
 }
});

test("shrink editor uses verified minimum, warns below 3 GB, and applies only after confirmation",async()=>{
 const root=new Element('div'),calls=[];let allow=false;
 const vm={name:'lyra-qemu-shrink',state:'Stopped',cpus:2,memory_mib:4096,disk_gib:8,mounts:[],preferences:{resources:null,proxy:null}};
 const all={projects:[],project_groups:[],project_groups_active:true,qemu:{available:true,image_ready:true,capabilities:{project_groups:true,persistent_vm_preferences:true,vm_disk_shrink:true},vms:[vm],errors:[]}};
 const g=1024**3;
 Object.assign(globalThis,{document:{createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}},location:{hash:'#owner='+owner,pathname:'/'},history:{replaceState(){}},window:{confirm:()=>allow},fetch:async(_,r)=>{const req=JSON.parse(r.body);calls.push(req);if(req.operation==='qemu-disk-shrink-assess')return Response.json({minimum_gib:4,current_gib:8,free_at_min_bytes:Math.floor(2.4*g),current_free_bytes:Math.floor(1.9*g),headroom_bytes:g/2,warning_below_bytes:3*g});if(req.operation==='qemu-disk-shrink'){vm.disk_gib=req.disk_gib;return Response.json({disk_gib:req.disk_gib,free_bytes:2*g,backup_retained:true});}return Response.json(all);}});
 try{
  await mountFixture();const nodes=()=>[...root.all()];const click=t=>nodes().find(n=>n.tag==='button'&&n.words===t).handlers.click();
  await click('Виртуальные машины');assert(!calls.some(c=>c.operation==='qemu-disk-shrink-assess'));
  const gear=nodes().find(n=>n.title==='Настройки ресурсов');await gear.handlers.click();await new Promise(r=>setTimeout(r,0));
  assert(calls.some(c=>c.operation==='qemu-disk-shrink-assess'));
  const editor=nodes().find(n=>n.className==='machine-resource-editor');const range=()=>[...editor.all()].filter(n=>n.type==='range').at(-1);const exact=()=>[...editor.all()].find(n=>n.type==='number');
  assert.equal(range().attrs.min,'4');assert.equal(exact().attrs.min,'4');
  const controls=()=>[...editor.all()].filter(n=>n.type==='range');
  await controls()[0].handlers.change({target:{value:'6'}});
  await controls()[1].handlers.change({target:{value:'5'}});
  exact().value='7';await exact().handlers.change({target:{value:'7',valueAsNumber:7}});
  const beforeCancel=calls.length;
  await [...editor.all()].find(n=>n.tag==='button'&&n.words==='Отмена').handlers.click();
  assert.equal(editor.hidden,true);assert.equal(calls.length,beforeCancel);
  await gear.handlers.click();await new Promise(r=>setTimeout(r,0));
  assert.equal(editor.hidden,false);assert.equal(String(exact().value),'8');
  assert.equal(String(controls()[0].value),'2');assert.equal(String(controls()[1].value),'3');
  assert(!root.words.includes('Мало свободного места'));
  for(const size of [9,8,5]){
    exact().value=String(size);await exact().handlers.change({target:{value:String(size),valueAsNumber:size}});
    assert(!root.words.includes('Мало свободного места'));
  }
  exact().value='3';await exact().handlers.change({target:{value:'3',valueAsNumber:3}});await click('Применить');assert(!calls.some(c=>c.operation==='qemu-disk-shrink'));
  exact().value='4';await exact().handlers.change({target:{value:'4',valueAsNumber:4}});assert(root.words.includes('Мало свободного места'));
  await click('Применить');assert(!calls.some(c=>c.operation==='qemu-disk-shrink'));
  allow=true;await click('Применить');assert.deepEqual(calls.find(c=>c.operation==='qemu-disk-shrink'),{name:vm.name,operation:'qemu-disk-shrink',disk_gib:4,confirm:true});assert.equal(vm.disk_gib,4);assert(!calls.some(c=>c.operation==='qemu-action'));
 }finally{for(const k of ['document','location','history','window','fetch'])delete globalThis[k];}
});

test("global privacy works without VMs and saves only after explicit confirmation",async()=>{
 const root=new Element("div"),calls=[];
 const all={projects:[],project_groups:[],project_groups_active:true,qemu:{capabilities:{global_privacy:true,lyra_filter:true},vms:[],errors:[],global_filter:null}};
 Object.assign(globalThis,{document:{createElement:t=>new Element(t),querySelector:s=>s==="#root"?root:{content:token}},location:{hash:"#owner="+owner,pathname:"/"},history:{replaceState(){}},window:{confirm:()=>true},fetch:async(_,r)=>{
  const req=JSON.parse(r.body);calls.push(req);
  if(req.operation==="global-filter-discover")return Response.json({values:["192.0.2.42","private-fixture"]});
  if(req.operation==="global-filter-preview")return Response.json({before:"private-fixture 192.0.2.42",after:"*** ***"});
  if(req.operation==="global-filter-save"){all.qemu.global_filter=req.filter;return Response.json({global_filter:req.filter});}
  return Response.json(all);
 }});
 try{
  await mountFixture();const nodes=()=>[...root.all()];const click=t=>nodes().find(n=>n.tag==="button"&&n.words===t).handlers.click();
  const tabs=nodes().filter(n=>n.className==="nav-item").map(n=>n.words);
  assert(tabs.indexOf("Виртуальные машины")<tabs.indexOf("Phantom"));
  await click("Phantom");
  assert(!nodes().some(n=>n.tag==="option"&&n.value==="synthetic"));
  await click("Найти мои данные");
  assert.deepEqual(nodes().filter(n=>n.placeholder==="Исходное значение").map(n=>n.value),["private-fixture","192.0.2.42"]);
  await click("Предпросмотр");
  assert(calls.some(r=>r.operation==="global-filter-preview"&&r.name===""));
  assert(!calls.some(r=>r.operation==="global-filter-save"));
  await click("Сохранить");
  const save=calls.find(r=>r.operation==="global-filter-save");assert(save);assert.equal(save.name,"");
  assert.equal(save.filter.rules[0].action,"label");assert.equal(save.filter.rules.length,2);
  assert.deepEqual(all.qemu.global_filter,save.filter);
 }finally{for(const k of ["document","location","history","window","fetch"])delete globalThis[k];}
});
