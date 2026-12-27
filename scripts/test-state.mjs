import {test} from "node:test";
import assert from "node:assert/strict";
import {OperatorState, mergeSelection} from "../src/dashboard/state.js";
import {dispatchJob, operatorClient} from "../src/dashboard/api.js";

test("workspace instance owns drafts, approval choices and uncertain deliveries",()=>{
  const state=new OperatorState();
  const first={instance:"first"},second={instance:"second"};
  state.mount(null,first);
  state.scope.drafts.set("same-id","private");
  state.scope.choices.set("same-id",{model:"fast"});
  state.scope.retry={name:"turn_start",args:{request_id:"one"}};
  const read=state.beginRead();
  state.mount(first,second);
  assert.equal(state.scope.drafts.size,0);
  assert.equal(state.scope.choices.size,0);
  assert.equal(state.scope.retry,null);
  state.mount(second,first);
  assert(!state.accepts(read));
  assert.equal(state.scope.drafts.get("same-id"),"private");
  assert.equal(state.scope.retry.args.request_id,"one");
  state.mount(first,{instance:"third",replaced:"first"});
  assert.equal(state.lookup("first"),undefined);
  assert.equal(state.scope.choices.size,0);
  state.expire();
  assert(state.view.expired);
});

test("a late IPC result from the same instance but an older view cannot win",async()=>{
  const state=new OperatorState();
  const a={instance:"a"},b={instance:"b"};
  state.mount(null,a);
  let finish;
  const call=operatorClient({request:()=>new Promise(resolve=>{finish=resolve;})},state);
  const pending=call("state");
  state.mount(a,b);
  state.mount(b,a);
  finish({sessions:["stale"]});
  await assert.rejects(pending,/stale_connection/);
});

test("uncertain HTTP or IPC submission resolves by request ID before any retry",async()=>{
  const actions=[];
  const result=await dispatchJob(async(name,args)=>{
    actions.push([name,args]);
    return {turn_id:"original"};
  },{name:"turn_start",uncertain:true,args:{session_id:"s",request_id:"r",prompt:"sensitive"}});
  assert.equal(result.turn_id,"original");
  assert.deepEqual(actions,[["turn_read",{session_id:"s",request_id:"r",view:"status"}]]);
});

test("progress and receipt reuse require matching turn and cursor",()=>{
  const prior={id:"one",events:4,output:{progress:[{text:"start"}]}};
  const fresh={id:"one",output:{afterSeq:4,progress:[{text:"end"}]}};
  const next={format:"selection",sessions:[{turns:[fresh]}]};
  assert.throws(()=>mergeSelection(next,{...prior,id:"two"},null),/state_changed/);
  mergeSelection(next,prior,null);
  assert.deepEqual(fresh.output.progress.map(p=>p.text),["start","end"]);
  next.sessions[0].turns=[{id:"one",outputUnchanged:true,outputDigest:"new"}];
  assert.throws(()=>mergeSelection(next,{...prior,outputDigest:"old"},null),/state_changed/);
});
