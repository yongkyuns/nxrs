import {readFile} from 'node:fs/promises';
import assert from 'node:assert/strict';
import {test} from 'node:test';

const wasm = await readFile(process.env.NXRS_WEARABLE_WASM || new URL('../../../target/wasm32-unknown-unknown/release/nxrs_wearable_browser.wasm', import.meta.url));
async function demo() {
  const {instance: {exports: e}} = await WebAssembly.instantiate(wasm);
  const state = app => {
    const pointer = e.status(app);
    return JSON.parse(new TextDecoder().decode(new Uint8Array(e.memory.buffer, pointer, e.status_len())));
  };
  const tap = (x,y) => { e.touch(0,x,y); e.touch(2,x,y); };
  const voiceTap = () => { e.button(1); e.advance(1,80); e.button(0); e.advance(1,80); };
  const hold = (ms = 350) => { e.button(1); e.advance(1,ms); e.button(0); };
  return {e,state,tap,voiceTap,hold};
}

test('watch pixels, gestures, health freshness, alert and history consent', async () => {
  const {e,state,tap} = await demo();
  const pixels = () => { const pointer = e.pixels(); return new Uint16Array(e.memory.buffer,pointer,240*240).slice(); };
  const first = pixels();
  assert.equal(state(0).page,'Home');
  e.advance(0,6000);
  assert.equal(state(0).pulse,60);
  assert.equal(state(0).temperature,3625);
  e.advance(0,100);
  const stable = state(0).draws;
  e.advance(0,100);
  assert.equal(state(0).draws,stable);
  e.touch(0,120,180); e.touch(1,120,90); e.touch(2,120,90);
  assert.equal(state(0).page,'Activity');
  assert.notDeepEqual(pixels(),first);
  e.control(0,0,1); e.advance(0,3000);
  assert.ok(state(0).steps >= 4);
  assert.equal(state(0).pulse,null);
  e.control(0,1,0); e.advance(0,1000);
  assert.equal(state(0).steps,null);
  assert.equal(state(0).temperature,null);
  e.control(0,0,0); e.control(0,1,1); e.advance(0,6000);
  assert.equal(state(0).pulse,60);
  tap(170,220); tap(120,163);
  assert.match(state(0).alarm,/^Armed/);
  e.advance(0,60000);
  assert.equal(state(0).alarm,'Fired');
  assert.equal(state(0).history,1);
  tap(120,163); assert.equal(state(0).alarm,'Off');
  e.control(0,2,1); e.control(0,3,0);
  assert.equal(state(0).notice,'MEETING AT 10');
  tap(120,80); assert.equal(state(0).notice,null);
  tap(120,220); e.control(0,6,0); assert.equal(state(0).synced,0);
  tap(120,110); assert.equal(state(0).granted,true);
  e.control(0,6,0); assert.equal(state(0).synced,1);
  e.control(0,2,0); e.control(0,2,1); e.control(0,6,0);
  assert.equal(state(0).granted,false); assert.equal(state(0).synced,0);
});

test('voice capture and peer behavior from observed button gestures', async () => {
  const {e,state,voiceTap,hold} = await demo();
  e.control(1,0,1);
  e.button(1); e.advance(1,250); assert.equal(state(1).led,false);
  e.advance(1,100); assert.equal(state(1).led,true);
  e.advance(1,2000); e.button(0);
  assert.equal(state(1).feedback,'AwaitingReply');
  assert.equal(state(1).accepted,state(1).committed);
  assert.ok(state(1).committed > 30000);
  e.advance(1,600); assert.equal(state(1).outcome,'Replied(Timer(300))');
  assert.equal(state(1).led,false);
  e.control(1,5,0); assert.equal(e.audio_len(),0);
  voiceTap(); voiceTap(); voiceTap(); hold();
  e.control(1,3,1); e.control(1,5,0); assert.equal(e.audio_len(),0);
  e.control(1,3,0); e.control(1,5,0);
  assert.equal(e.audio_len(),state(1).committed);
  const pcm = new Int16Array(e.memory.buffer,e.audio_ptr(),e.audio_len());
  assert.ok(pcm.some(value => Math.abs(value) > 1000));
  // Replaced peers cannot use the local grant.
  e.control(1,0,0); e.control(1,0,1); assert.equal(e.audio_len(),0); e.control(1,5,0);
  assert.equal(e.audio_len(),0);
  voiceTap(); // stop latched sync gesture
  voiceTap(); hold(); e.advance(1,1200); voiceTap();
  assert.equal(state(1).outcome,'LocalOnly');
  assert.equal(state(1).end,'Finished');
  voiceTap(); voiceTap(); hold(); e.advance(1,1200); voiceTap();
  assert.equal(state(1).outcome,'LocalOnly');
  e.button(1); e.advance(1,1200); e.control(1,0,0); e.advance(1,400); e.button(0);
  assert.match(state(1).outcome,/Pending/);
  assert.ok(state(1).committed > 0);
  e.control(1,1,0); e.button(1); e.advance(1,500); assert.equal(state(1).led,false); e.button(0);
  e.control(1,1,1); e.button(1); e.advance(1,1200); e.control(1,6,0); e.button(0);
  assert.equal(state(1).led,false); assert.equal(state(1).end,'CaptureFailed');
  const committed = state(1).committed;
  e.advance(1,60000); assert.equal(state(1).committed,committed);
});
