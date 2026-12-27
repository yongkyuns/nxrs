import {readFile} from 'node:fs/promises';
import assert from 'node:assert/strict';
import {test} from 'node:test';

const wasm = await readFile(process.env.NXRS_WEARABLE_WASM || new URL('../../../target/wasm32-unknown-unknown/release/nxrs_wearable_browser.wasm', import.meta.url));
async function demo(flash, app) {
  const {instance: {exports: e}} = await WebAssembly.instantiate(wasm);
  if (flash) {
    const p = e.flash_ptr(app);
    assert.equal(e.flash_len(app), flash.length);
    new Uint8Array(e.memory.buffer, p, flash.length).set(flash);
  }
  const flashImage = app => {
    const p = e.flash_ptr(app);
    return new Uint8Array(e.memory.buffer, p, e.flash_len(app)).slice();
  };
  const state = app => {
    const pointer = e.status(app);
    return JSON.parse(new TextDecoder().decode(new Uint8Array(e.memory.buffer, pointer, e.status_len())));
  };
  const tap = (x,y) => { e.touch(0,x,y); e.touch(2,x,y); };
  const voiceTap = () => { e.button(1); e.advance(1,80); e.button(0); e.advance(1,80); };
  const hold = (ms = 350) => { e.button(1); e.advance(1,ms); e.button(0); };
  return {e,state,tap,voiceTap,hold,flashImage};
}

test('watch pixels, gestures, health freshness, alert and history consent', async () => {
  const {e,state,tap} = await demo();
  const pixels = () => { const pointer = e.pixels(); return new Uint16Array(e.memory.buffer,pointer,240*240).slice(); };
  const first = pixels();
  assert.equal(state(0).page,'Home');
  e.advance(0,6000);
  assert.equal(state(0).pulse,82);
  assert.equal(state(0).temperature,3169);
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
  assert.equal(state(0).pulse,82);
  e.control(0,0,2); e.advance(0,6000);
  assert.equal(state(0).pulse,102);
  assert.ok(state(0).raw_optical.some(value => value > 80));
  e.advance(0,3000);
  assert.equal(state(0).pulse,null); // The recorded recovery signal becomes unusable.
  e.control(0,10,0); e.advance(0,1000);
  assert.equal(state(0).pulse,null); assert.equal(state(0).temperature,null);
  assert.ok(state(0).raw_optical.slice(-20).every(value => value === null));
  assert.notEqual(state(0).steps,null);
  e.control(0,10,1); e.control(0,0,0); e.advance(0,9000);
  assert.equal(state(0).pulse,73);
  tap(170,220); tap(120,163);
  assert.match(state(0).alarm,/^Armed/);
  e.advance(0,60000);
  assert.equal(state(0).alarm,'Fired');
  assert.equal(state(0).history,1);
  tap(120,163); assert.equal(state(0).alarm,'Off');
  e.control(0,2,1); e.control(0,3,0);
  assert.equal(state(0).notice,'MEETING AT 10');
  tap(120,80); assert.equal(state(0).notice,'MEETING AT 10');
  assert.equal(state(0).notice_status,'Dismissal requested');
  e.control(0,9,0); assert.equal(state(0).notice,null);
  assert.equal(state(0).notice_status,'Dismissed');
  tap(120,220); tap(120,100); assert.equal(state(0).granted,false);
  tap(120,121); e.control(0,6,0); assert.equal(state(0).synced,0);
  tap(120,110); assert.equal(state(0).granted,true);
  e.control(0,6,0); e.advance(0,100); assert.equal(state(0).synced,1);
  const summary = state(0).phone_records[0];
  assert.ok(summary.temperature >= 3150 && summary.temperature <= 3190);
  assert.ok(summary.pulse >= 70 && summary.pulse <= 90);
  assert.equal(summary.steps,state(0).steps);
  e.control(0,2,0); e.control(0,2,1); e.control(0,6,0);
  assert.equal(state(0).granted,false); assert.equal(state(0).synced,1);
  assert.equal(state(0).download.state,"History: Unavailable");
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
  assert.equal(state(1).received_samples,state(1).committed);
  const livePeaks = state(1).waveform;
  assert.ok(livePeaks.some(peak => peak > 1000));
  e.advance(1,600); assert.equal(state(1).outcome,'Replied(Timer(300))');
  assert.equal(state(1).phone_activity,'Timer set · 5 min');
  assert.equal(state(1).led,false);
  e.control(1,5,0); e.advance(1,100); assert.equal(e.audio_len(),0);
  assert.equal(state(1).download.state,'History: Unavailable');
  voiceTap(); voiceTap(); voiceTap(); hold();
  e.control(1,3,1); e.control(1,5,0); e.advance(1,100); assert.equal(e.audio_len(),0);
  e.control(1,3,0); e.control(1,5,0); e.advance(1,80);
  const partial = state(1).download;
  assert.equal(partial.active,true); assert.ok(partial.offset > 0);
  assert.equal(e.audio_len(),0);
  e.control(1,0,0); e.advance(1,1000);
  assert.equal(state(1).download.received_bytes,partial.received_bytes);
  assert.match(state(1).download.state,/Interrupted/);
  // Replaced peers cannot use the local grant; partial bytes remain on the phone.
  e.control(1,0,1); e.control(1,5,0); e.advance(1,100);
  assert.equal(state(1).download.state,'History: Unavailable');
  assert.equal(state(1).download.received_bytes,partial.received_bytes);
  voiceTap(); voiceTap(); voiceTap(); hold();
  e.control(1,5,0); e.advance(1,6000);
  assert.equal(state(1).download.state,'Complete');
  assert.equal(e.audio_len(),state(1).committed);
  const pcm = new Int16Array(e.memory.buffer,e.audio_ptr(),e.audio_len()).slice();
  assert.ok(pcm.some(value => Math.abs(value) > 1000));
  const tail = pcm.slice(-livePeaks.length*320);
  assert.deepEqual(livePeaks,livePeaks.map((_,i) => Math.max(...Array.from(tail.slice(i*320,(i+1)*320),Math.abs))));
  voiceTap(); // stop the new active grant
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

test('live microphone uses ordered incoming PCM, rejects stale sessions and reports missing input', async () => {
  const {e,state,voiceTap,hold} = await demo();
  e.control(1,7,1);
  e.control(1,2,0);
  e.control(1,0,1);
  e.button(1);
  e.advance(1,350);
  const session = state(1).capture_session;
  assert.ok(session > 0);
  e.advance(1,500);
  assert.equal(state(1).accepted,0); // No prerecorded samples are synthesized.
  assert.equal(e.microphone_started(session),1);
  assert.equal(e.microphone_started(session),0);
  assert.equal(e.microphone_block(session+1,0),0);
  for (let index=0;index<10;index++) {
    e.advance(1,20);
    const samples = new Int16Array(e.memory.buffer,e.microphone_ptr(),320);
    samples.fill(1000+index*200);
    assert.equal(e.microphone_block(session,index*320),1);
  }
  e.button(0);
  assert.equal(state(1).capture_session,null);
  assert.equal(state(1).committed,3200);
  assert.equal(e.microphone_block(session,3200),0);
  e.advance(1,5100); // Live speech has no recognition service or scripted reply.
  for (let index=0;index<3;index++) voiceTap();
  hold();
  e.control(1,5,0);
  e.advance(1,6000);
  assert.equal(state(1).download.state,'Complete');
  const clip = new Int16Array(e.memory.buffer,e.audio_ptr(),e.audio_len()).slice();
  assert.equal(clip.length,3200);
  for (let index=0;index<10;index++) assert.equal(clip[index*320],1000+index*200);
  voiceTap(); // revoke the sync grant
  e.button(1);
  e.advance(1,350);
  const next = state(1).capture_session;
  assert.notEqual(next,session);
  assert.equal(e.microphone_started(next),1);
  assert.equal(e.microphone_block(session,0),0);
  e.advance(1,2100);
  assert.equal(state(1).capture_session,null);
  assert.equal(state(1).end,'CaptureFailed');
  assert.equal(state(1).accepted,0);
  e.button(0);
  e.button(1);
  e.advance(1,350);
  const interrupted = state(1).capture_session;
  assert.equal(e.microphone_started(interrupted),1);
  assert.equal(e.microphone_block(interrupted,320),0); // Missing the first block.
  assert.equal(state(1).end,'CaptureFailed');
  e.button(0);
});

test('watch reboot recovers flash history, revokes peer and commits a new summary', async () => {
  const before = await demo();
  before.e.advance(0,60000);
  assert.equal(before.state(0).temperature,3181);
  before.e.advance(0,40);
  assert.equal(before.state(0).pulse,null);
  assert.ok(before.state(0).temperature !== null);
  assert.equal(before.state(0).raw_optical.length,1);
  before.e.control(0,2,1);
  before.tap(120,220); before.tap(120,110);
  assert.equal(before.state(0).granted,true);
  const after = await demo(before.flashImage(0),0);
  assert.equal(after.state(0).history,1);
  assert.equal(after.state(0).connected,false);
  assert.equal(after.state(0).granted,false);
  after.e.control(0,2,1);
  after.e.control(0,6,0);
  assert.equal(after.state(0).synced,0);
  after.e.advance(0,60000);
  assert.equal(after.state(0).history,2);
  after.tap(120,220); after.tap(120,110); after.e.control(0,6,0); after.e.advance(0,60);
  assert.equal(after.state(0).synced,1);
  after.e.control(0,2,0);
  for (let i=0; i<10; i++) after.e.advance(0,60000);
  after.e.control(0,2,1); after.e.control(0,6,0);
  assert.equal(after.state(0).synced,1);
  after.tap(120,110); after.e.control(0,6,0); after.e.advance(0,1000);
  assert.equal(after.state(0).synced,12);
  assert.equal(after.state(0).phone_records.length,12);
  assert.equal(after.state(0).download.received_bytes,12*17);
  assert.equal(after.state(0).download.state,'Complete');
});

test('voice reboot preserves committed clip bytes and discards interrupted capture state', async () => {
  const before = await demo();
  before.e.control(1,0,1);
  before.e.button(1); before.e.advance(1,2200); before.e.button(0);
  before.e.advance(1,600);
  const committed = before.state(1).committed;
  assert.ok(committed > 0);
  before.voiceTap(); before.voiceTap(); before.voiceTap(); before.hold();
  before.e.control(1,5,0); before.e.advance(1,6000);
  const expected = new Int16Array(before.e.memory.buffer,before.e.audio_ptr(),before.e.audio_len()).slice();
  assert.equal(expected.length,committed);
  before.voiceTap(); // revoke the grant and stop the sync gesture
  before.e.button(1); before.e.advance(1,2000);
  assert.equal(before.state(1).led,true);
  assert.ok(before.state(1).committed > 0);
  assert.ok(before.state(1).accepted > before.state(1).committed);
  const after = await demo(before.flashImage(1),1);
  assert.equal(after.state(1).led,false);
  assert.equal(after.state(1).connected,false);
  assert.equal(after.state(1).retained,committed);
  after.e.control(1,0,1); after.e.control(1,5,0); after.e.advance(1,100);
  assert.equal(after.e.audio_len(),0);
  after.voiceTap(); after.voiceTap(); after.voiceTap(); after.hold();
  after.e.control(1,5,0); after.e.advance(1,6000);
  assert.deepEqual(new Int16Array(after.e.memory.buffer,after.e.audio_ptr(),after.e.audio_len()),expected);
  after.voiceTap(); after.e.button(1); after.e.advance(1,1400); after.e.button(0);
  after.e.advance(1,600);
  assert.equal(after.state(1).end,'Finished');
  assert.ok(after.state(1).retained > 0);
  assert.notEqual(after.state(1).retained,committed);
});
