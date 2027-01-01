import test from 'node:test';
import assert from 'node:assert/strict';
import {ChatOperationQueue} from './server/chat-operation-queue.mjs';
const turn=()=>new Promise(r=>setImmediate(r));
const req=(id,action='delete')=>({action,targets:[{hostId:'srv_host',agentId:id,title:id}]});
test('operations are accepted immediately, run sequentially, and overlapping trees are rejected',async()=>{
 let release;const calls=[];const queue=new ChatOperationQueue(async r=>{calls.push(r.targets[0].agentId);if(calls.length===1)await new Promise(r=>release=r);return {affected:1};});
 assert.deepEqual(queue.enqueue('1',req('a')),{queued:true,id:'1'});assert.deepEqual(queue.enqueue('2',req('b','archive')),{queued:true,id:'2'});
 assert.throws(()=>queue.enqueue('3',req('a')));assert.deepEqual(queue.snapshot().map(j=>j.state),['running','queued']);assert.deepEqual(calls,['a']);
 release();await turn();assert.deepEqual(calls,['a','b']);assert.deepEqual(queue.snapshot().map(j=>j.state),['complete','complete']);
});
test('failure is visible, does not re-run the task, and next queued operation proceeds',async()=>{
 const calls=[];const queue=new ChatOperationQueue(async r=>{calls.push(r.targets[0].agentId);if(calls.length===1)throw Error('stale topology');return {affected:1};});
 queue.enqueue('1',req('a'));queue.enqueue('2',req('b'));await turn();assert.deepEqual(calls,['a','b']);assert.equal(queue.snapshot()[0].error,'stale topology');assert.equal(queue.snapshot()[1].state,'complete');
});
test('disposing the plugin never starts queued destructive operations',async()=>{
 let release;const calls=[];const queue=new ChatOperationQueue(async r=>{calls.push(r.targets[0].agentId);await new Promise(r=>release=r);return {affected:1};});
 queue.enqueue('1',req('a'));queue.enqueue('2',req('b'));queue.close();release();await turn();assert.deepEqual(calls,['a']);assert.equal(queue.snapshot()[1].state,'failed');
});
