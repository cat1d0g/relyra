import {test} from "node:test";
import assert from "node:assert/strict";
import {build} from "esbuild";
import {fileURLToPath} from "node:url";
const {outputFiles:[compiled]}=await build({
  entryPoints:[fileURLToPath(new URL("../src/environment-check.jsx",import.meta.url))],
  bundle:true,format:"esm",write:false,jsx:"automatic",
  define:{"process.env.NODE_ENV":'"production"'},
});
const {normalizeEnvironmentReport,normalizeIpIntelligence}=await import("data:text/javascript;base64,"+Buffer.from(compiled.text).toString("base64"));
const row=(id,category,status,rest={})=>({id,category,status,label:id,source:"guest",value:"",detail:"",...rest});
test("technical report honors actual score, coverage and unknown/non-applicable results",()=>{
  const report=normalizeEnvironmentReport({
    version:1,mode:"proxy",score:75,coverage:{checked:2,total:3},
    checks:[row("https","network","pass"),row("dns","network","warn"),
      row("ipv6","external_ip","unknown"),row("netro_engine","environment","na")],
    categories:[
      {id:"network",score:75,checked:2,total:2},
      {id:"external_ip",score:null,checked:0,total:1},
      {id:"environment",score:null,checked:0,total:0},
    ],
  });
  assert.equal(report.categories.length,5);
  assert.equal(report.score,75);assert.equal(report.checked,2);assert.equal(report.total,3);
  assert.equal(report.categories.find(x=>x.id==="external_ip").score,null);
  assert.equal(report.categories.find(x=>x.id==="environment").total,0);
  assert.equal(report.categories.find(x=>x.id==="isolation").score,null);
});
test("inconsistent scores or counts never display a successful rating",()=>{
  const raw={version:1,mode:"offline",score:100,coverage:{checked:1,total:2},
    checks:[row("route","isolation","fail"),row("dns","network","unknown")],
    categories:[{id:"isolation",score:100,checked:1,total:1}]};
  const inconsistent=normalizeEnvironmentReport(raw);
  assert.equal(inconsistent.score,null);
  assert.equal(inconsistent.categories.find(x=>x.id==="isolation").score,null);
  const miscount=normalizeEnvironmentReport({...raw,score:0,coverage:{checked:2,total:2}});
  assert.equal(miscount.confirmed,false); assert.equal(miscount.score,null);
});
test("missing optional fields remain neutral; malformed report or duplicate IDs fail closed",()=>{
  const raw={version:1,mode:"offline",checks:[
    {id:"time",category:"environment",status:"unknown",label:"Часы"},
  ]};
  const report=normalizeEnvironmentReport(raw);
  assert.equal(report.score,null);assert.equal(report.total,1);assert.equal(report.checked,0);
  assert.equal(report.checks[0].source,null);assert.equal(report.checks[0].detail,"");
  assert.throws(()=>normalizeEnvironmentReport({...raw,version:2}));
  assert.throws(()=>normalizeEnvironmentReport({...raw,checks:[raw.checks[0],raw.checks[0]]}));
  assert.throws(()=>normalizeEnvironmentReport({...raw,checks:[{...raw.checks[0],status:"reassuring"}]}));
});

test("additional IP evidence does not expose a score or unrecognized fields",()=>{
  const raw={version:1,mode:"proxy",score:100,checks:[row("asn","external_ip","pass",{source:"external",value:"Example",extra:"discard"}),row("optional","external_ip","unknown",{source:"external"})]};
  const report=normalizeIpIntelligence(raw);
  assert.equal(report.score,undefined);
  assert.equal(report.checks[0].extra,undefined);
  assert.equal(report.checks[0].value,"Example");
  assert.equal(report.checks[1].status,"unknown");
  assert.throws(()=>normalizeIpIntelligence({...raw,mode:"offline"}));
  assert.throws(()=>normalizeIpIntelligence({...raw,checks:[row("a","network","pass",{source:"external"})]}));
  assert.throws(()=>normalizeIpIntelligence({...raw,checks:[row("a","external_ip","fail",{source:"external"})]}));
  assert.throws(()=>normalizeIpIntelligence({...raw,checks:[raw.checks[0],raw.checks[0]]}));
});

test("ipnet external score stays independent of technical score and coverage",()=>{
  const raw={version:1,mode:"proxy",score:75,coverage:{checked:2,total:2},checks:[row("route","network","warn"),row("external_ipv4","external_ip","pass",{source:"external"}),row("external_ipv6","external_ip","na",{source:"external"})],ipv6:"not_observed",ipnet:{score:91,family:"IPv4",checks:[row("ipnet_ipv4","external_ip","pass",{source:"external"}),row("ipnet_ipv6","external_ip","na",{source:"external"})]}};
  const report=normalizeEnvironmentReport(raw);
  assert.equal(report.score,75);assert.equal(report.total,2);assert.equal(report.ipv6,"not_observed");
  assert.equal(report.ipnet.score,91);assert.equal(report.ipnet.family,"IPv4");
  assert.equal(normalizeEnvironmentReport({...raw,ipnet:{...raw.ipnet,score:101}}).ipnet.score,null);
  assert.equal(normalizeEnvironmentReport({...raw,ipnet:null}).ipnet.score,null);
  assert.equal(normalizeEnvironmentReport({...raw,mode:"offline"}).ipnet.score,null);
  assert.equal(normalizeEnvironmentReport({...raw,ipv6:undefined}).ipv6,"not_checked");
  assert.equal(normalizeEnvironmentReport({...raw,ipnet:{...raw.ipnet,checks:[{id:"bad"}]}}).score,75);
  const noMatchingObserved=normalizeEnvironmentReport({...raw,checks:raw.checks.filter(row=>row.id!=="external_ipv4")});
  assert.equal(noMatchingObserved.ipnet.score,null);assert.equal(noMatchingObserved.ipnet.family,null);assert.equal(noMatchingObserved.ipv6,"not_checked");
  assert.equal(normalizeEnvironmentReport({...raw,ipnet:{...raw.ipnet,family:"IPv6"}}).ipnet.score,null);
  assert.equal(normalizeEnvironmentReport({...raw,ipnet:{...raw.ipnet,checks:raw.ipnet.checks.slice(1)}}).ipnet.score,null);
});
