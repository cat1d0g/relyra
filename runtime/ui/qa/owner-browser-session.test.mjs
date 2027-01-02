import test from "node:test";
import assert from "node:assert/strict";
import {webcrypto} from "node:crypto";
import {ownerForBrowser} from "../app.js";
const token="a".repeat(64), owner="b".repeat(64), fresh="c".repeat(64);
const storage=()=>{const values=new Map();return {getItem:k=>values.get(k)??null,setItem:(k,v)=>values.set(k,v),removeItem:k=>values.delete(k),values};};
const history={replaceState(){}};
const loc=hash=>({hash,pathname:"/"});
test("ordinary URL remembers an authorized browser without storing raw owner or browser token persistently",async()=>{
  const persistent=storage();
  assert.equal(await ownerForBrowser(token,loc(""),history,storage(),persistent,webcrypto),null);
  assert.equal(await ownerForBrowser(token,loc("#owner="+owner),history,storage(),persistent,webcrypto),owner);
  const bytes=[...persistent.values.values()].join("");
  assert(!bytes.includes(owner));assert(!bytes.includes(token));
  assert.equal(await ownerForBrowser(token,loc(""),history,storage(),persistent,webcrypto),owner);
  assert.equal(await ownerForBrowser(fresh,loc(""),history,storage(),persistent,webcrypto),null);
});
test("invalid link never falls back to remembered authorization",async()=>{
  const persistent=storage();
  await ownerForBrowser(token,loc("#owner="+owner),history,storage(),persistent,webcrypto);
  assert.equal(await ownerForBrowser(token,loc("#owner=invalid"),history,storage(),persistent,webcrypto),null);
  assert.equal(await ownerForBrowser(token,loc(""),history,storage(),persistent,webcrypto),null);
});
