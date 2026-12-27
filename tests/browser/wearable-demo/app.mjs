import {Microphone} from './microphone.mjs';

const $ = id => document.getElementById(id);
const isVoice = new URLSearchParams(location.search).get('app') === 'voice';
const app = isVoice ? 1 : 0;
let firmware;
let module;
let running = true;
let lastTick = performance.now();
let lastDraws = -1;
// Phone data remains available when the device disconnects or restarts.
const healthArchive = new Map();
let savedAudio = null;
let savedClip = null;
let savedEnd = null;
let renderedRecords = '';
let microphoneSelection = 0;
let microphonePreparing = false;

const put = (id, value) => { const element = $(id); const text = String(value ?? 'Unavailable'); if (element.textContent !== text) element.textContent = text; };
const status = () => {
  const pointer = firmware.status(app);
  return JSON.parse(new TextDecoder().decode(new Uint8Array(firmware.memory.buffer, pointer, firmware.status_len())));
};
function connection(prefix, connected) {
  const label = $(`${prefix}-connection`);
  label.dataset.connected = String(connected);
  label.textContent = connected ? 'Paired' : 'Disconnected';
  $(`${prefix}-connect`).checked = connected;
}
function download(prefix, state) {
  put(`${prefix}-download`, state.state);
  const bar = $(`${prefix}-progress`);
  bar.max = Math.max(1, state.total_records);
  bar.value = state.records + (state.record_bytes ? state.offset/state.record_bytes : 0);
  put(`${prefix}-transfer-detail`, state.total_records ? `${state.records} / ${state.total_records} records · ${state.received_bytes.toLocaleString()} bytes${state.offset ? ` · record offset ${state.offset}` : ""}` : 'No transfer yet');
  $(`${prefix}-sync`).disabled = state.active;
}
function plot(id, samples, low, high, bars = false) {
  const canvas = $(id);
  if (!canvas || canvas.getClientRects().length === 0) return;
  const ctx = canvas.getContext('2d');
  const color = getComputedStyle(canvas).getPropertyValue('--blue');
  ctx.clearRect(0,0,canvas.width,canvas.height);
  ctx.strokeStyle = ctx.fillStyle = color;
  const y = value => canvas.height * (1 - Math.min(1, Math.max(0,(value-low)/(high-low))));
  if (bars) {
    const step = canvas.width / 60;
    samples.forEach((sample, i) => {
      const height = Math.max(1, (1-y(sample)/canvas.height)*(canvas.height-4));
      ctx.fillRect((60-samples.length+i)*step, (canvas.height-height)/2, Math.max(1,step-1),height);
    });
  } else {
    ctx.lineWidth = 1.5;
    ctx.beginPath();
    let previous = false;
    samples.forEach((sample,i) => {
      if (sample === null) { previous = false; return; }
      const x = (75-samples.length+i)*canvas.width/74;
      if (previous) ctx.lineTo(x,y(sample)); else ctx.moveTo(x,y(sample));
      previous = true;
    });
    ctx.stroke();
  }
}
function renderHealth(records) {
  for (const record of records) healthArchive.set(record.id, record);
  put('watch-synced', healthArchive.size);
  $('watch-empty').hidden = healthArchive.size > 0;
  $('watch-history-list').hidden = healthArchive.size === 0;
  const recent = [...healthArchive.values()].sort((a,b) => b.id-a.id).slice(0,8);
  const signature = JSON.stringify(recent);
  if (signature === renderedRecords) return;
  renderedRecords = signature;
  const rows = recent.map(record => {
    const row = document.createElement('tr');
    if (record.gap !== 'None') row.title = `Missing samples before record: ${record.gap}`;
    const time = record.minute === null ? '—' : new Date(record.minute*60000).toISOString().slice(11,16);
    for (const value of [time, record.steps, record.pulse, record.temperature === null ? null : (record.temperature/100).toFixed(2)]) {
      const cell = document.createElement('td'); cell.textContent = value ?? '—'; row.append(cell);
    }
    return row;
  });
  $('watch-records').replaceChildren(...rows);
}
function renderRecording(state) {
  if (state.archive_id !== null && state.archive_id !== savedClip) {
    savedClip = state.archive_id;
    savedEnd = state.archive_end;
    savedAudio = new Int16Array(firmware.memory.buffer, firmware.audio_ptr(), firmware.audio_len()).slice();
  }
  put('voice-clip-title', savedAudio ? 'Saved voice clip' : 'No clip received');
  put('voice-clip-duration', savedAudio ? `${(savedAudio.length/16000).toFixed(2)} s · ${savedAudio.length.toLocaleString()} samples · ${savedEnd}` : '');
  $('voice-play').hidden = $('voice-play').disabled = !savedAudio?.length;
}
function render() {
  const s = status();
  if (!isVoice) {
    if (s.draws !== lastDraws) {
      const pointer = firmware.pixels();
      const pixels = new Uint16Array(firmware.memory.buffer, pointer, 240 * 240);
      const context = $('panel').getContext('2d');
      const image = context.createImageData(240, 240);
      for (let i = 0; i < pixels.length; i++) {
        const pixel = pixels[i];
        image.data[i * 4] = ((pixel >> 11) & 31) * 255 / 31;
        image.data[i * 4 + 1] = ((pixel >> 5) & 63) * 255 / 63;
        image.data[i * 4 + 2] = (pixel & 31) * 255 / 31;
        image.data[i * 4 + 3] = 255;
      }
      context.putImageData(image, 0, 0);
      lastDraws = s.draws;
    }
    for (const key of ['page', 'steps', 'history', 'draws', 'bytes', 'message']) put(`watch-${key}`, s[key]);
    put('watch-pulse', s.pulse === null ? null : `${s.pulse} bpm`);
    put('watch-temperature', s.temperature === null ? null : `${(s.temperature / 100).toFixed(2)} °C`);
    put('watch-alarm', s.alarm.startsWith('Armed') ? 'Armed' : s.alarm);
    connection('watch', s.connected);
    put('watch-notification', s.phone_notice ?? 'None');
    put('watch-notice-status', s.notice_status);
    $('watch-ack').hidden = $('watch-ack').disabled = !s.dismiss_requested;
    $('watch-notice').disabled = !s.connected;
    put('watch-grant', s.granted ? 'Granted' : 'Denied');
    $('watch-grant').dataset.granted = String(s.granted);
    download('watch', s.download);
    renderHealth(s.phone_records);
    plot('raw-accel', s.raw_accel, 0, 25);
    plot('raw-optical', s.raw_optical, -250, 250);
    $('activity-shortcuts').hidden = s.page !== 'Activity';
    $('alert-shortcuts').hidden = s.page !== 'Alerts';
    put('battery-value', `${s.battery}%`);
  } else {
    for (const key of ['feedback', 'accepted', 'committed', 'retained', 'message']) put(`voice-${key}`, s[key]);
    put('voice-blocks', s.live_blocks);
    put('voice-end', s.end ?? '—');
    put('voice-outcome', s.outcome ?? '—');
    put('voice-microphone', s.led ? (s.feedback === 'Acquiring' ? 'Opening' : 'Capturing') : 'Idle (closed)');
    $('voice-source').disabled = s.led || s.pressed;
    for (const id of ['physical-button', 'voice-tap', 'voice-hold']) $(id).disabled = microphonePreparing;
    $('voice-idle').disabled = s.led || s.pressed;
    if (s.live_input && s.capture_session !== null) microphone.start(s.capture_session);
    else if (microphone.session !== null) microphone.stop();
    $('indicator').classList.toggle('on', s.led);
    $('indicator').setAttribute('aria-label', `Recording LED ${s.led ? 'on' : 'off'}`);
    $('physical-button').setAttribute('aria-pressed', String(s.pressed));
    put('voice-hold', s.pressed ? 'Release button' : 'Hold button');
    connection('voice', s.connected);
    put('voice-phone-activity', s.phone_activity);
    put('voice-received', `${(s.received_samples / 16000).toFixed(2)} s received`);
    plot('voice-waveform', s.waveform, 0, 32768, true);
    download('voice', s.download);
    renderRecording(s);
  }
}
function tick() {
  const now = performance.now();
  const elapsed = Math.floor(now - lastTick);
  if (elapsed > 0) {
    lastTick += elapsed;
    if (running) {
      const limit = microphone.session === null ? 1000 : 60000;
      firmware.advance(app, Math.min(limit, elapsed));
    }
  }
}
function action(fn) { tick(); fn(); render(); }

const microphone = new Microphone(
  session => { tick(); return firmware.microphone_started(session); },
  (session, firstSample, samples) => {
    tick();
    if (!(samples instanceof Int16Array) || samples.length !== 320) {
      firmware.microphone_fault(session);
      render();
      return false;
    }
    new Int16Array(firmware.memory.buffer, firmware.microphone_ptr(), 320).set(samples);
    return firmware.microphone_block(session, firstSample);
  },
  (session, error) => {
    action(() => firmware.microphone_fault(session));
    put('voice-source-status', error);
  },
);

function closeMicrophone() {
  microphoneSelection++;
  microphonePreparing = false;
  microphone.close();
}

function retirePageMicrophone() {
  if (!isVoice) return;
  const state = status();
  if (!microphonePreparing && !state.live_input) return;
  if (state.live_input && state.capture_session !== null) {
    firmware.microphone_fault(state.capture_session);
  }
  if (state.pressed) firmware.button(0);
  closeMicrophone();
  selectSample();
  put('voice-source-status', 'Sample command ready');
}

function selectSample() {
  $('voice-source').value = 'sample';
  $('voice-reply').checked = true;
  firmware.control(app, 7, 0);
  firmware.control(app, 2, 1);
}

async function chooseVoiceSource() {
  closeMicrophone();
  if ($('voice-source').value === 'sample') {
    action(selectSample);
    put('voice-source-status', 'Sample command ready');
    return;
  }
  const selection = microphoneSelection;
  microphonePreparing = true;
  put('voice-source-status', 'Requesting microphone permission…');
  render();
  try {
    if (!await microphone.enable() || selection !== microphoneSelection) return;
    action(() => {
      firmware.control(app, 7, 1);
      firmware.control(app, 2, 0);
      $('voice-reply').checked = false;
    });
    put('voice-source-status', 'Microphone ready · audio stays in this demo');
  } catch (error) {
    if (selection !== microphoneSelection) return;
    action(selectSample);
    put('voice-source-status', `Microphone unavailable: ${error.message}. Sample selected.`);
  } finally {
    if (selection === microphoneSelection) {
      microphonePreparing = false;
      render();
    }
  }
}
const control = (id, command, value = 0) => $(id).addEventListener('click', () => action(() => firmware.control(app, command, value)));
const check = (id, command) => $(id).addEventListener('change', e => action(() => firmware.control(app, command, Number(e.target.checked))));
function reboot() {
  if (isVoice) {
    closeMicrophone();
    put('voice-source-status', 'Sample command ready');
  }
  const count = firmware.flash_len(app);
  const pointer = firmware.flash_ptr(app);
  const flash = new Uint8Array(firmware.memory.buffer, pointer, count).slice();
  // Start a new VM. Transfer flash only, before the lazy Rust owner opens it.
  firmware = new WebAssembly.Instance(module).exports;
  const restored = firmware.flash_ptr(app);
  new Uint8Array(firmware.memory.buffer, restored, firmware.flash_len(app)).set(flash);
  const demo = $(isVoice ? 'voice-demo' : 'watch-demo');
  for (const input of demo.querySelectorAll('input')) {
    if (input.type === 'checkbox') input.checked = input.defaultChecked;
    else input.value = input.defaultValue;
  }
  for (const select of demo.querySelectorAll('select')) select.selectedIndex = 0;
  running = true;
  lastTick = performance.now();
  lastDraws = -1;
  put('watch-pause', 'Pause simulation');
  render();
}
function bindWatch() {
  const canvas = $('panel');
  let pointer = null;
  const send = (event, e) => {
    const b = canvas.getBoundingClientRect();
    const x = Math.min(239, Math.max(0, Math.floor((e.clientX - b.left) * 240 / b.width)));
    const y = Math.min(239, Math.max(0, Math.floor((e.clientY - b.top) * 240 / b.height)));
    action(() => firmware.touch(event, x, y));
  };
  canvas.addEventListener('pointerdown', e => { if (pointer !== null) return; pointer = e.pointerId; canvas.setPointerCapture(pointer); send(0, e); });
  canvas.addEventListener('pointermove', e => { if (pointer === e.pointerId) send(1, e); });
  for (const type of ['pointerup', 'pointercancel', 'lostpointercapture']) canvas.addEventListener(type, e => { if (pointer !== e.pointerId) return; pointer = null; send(type === 'pointerup' ? 2 : 3, e); });
  for (const button of document.querySelectorAll('[data-tap]')) button.addEventListener('click', () => action(() => {
    const [x, y] = button.dataset.tap.split(',').map(Number);
    firmware.touch(0, x, y); firmware.touch(2, x, y);
  }));
  $('activity').addEventListener('change', e => action(() => firmware.control(app, 0, Number(e.target.value))));
  check('sensors', 1); check('skin-contact', 10); check('watch-connect', 2); $('watch-notice').addEventListener('click', () => action(() => firmware.control(app, 3, Number($('watch-notice-title').value)))); control('watch-ack', 9); control('watch-clock', 5); control('watch-sync', 6); control('watch-remote-alarm', 7); control('watch-clear-alarm', 8);
  $('watch-battery').addEventListener('input', e => action(() => firmware.control(app, 4, Number(e.target.value))));
  $('watch-minute').addEventListener('click', () => action(() => firmware.advance(app, 60000)));
  $('watch-pause').addEventListener('click', () => { tick(); running = !running; put('watch-pause', running ? 'Pause simulation' : 'Resume simulation'); render(); });
}
function bindVoice() {
  const physical = $('physical-button');
  let pointer = null;
  let keyboardHeld = false;
  const releaseKeyboard = () => { if (keyboardHeld) { keyboardHeld = false; action(() => firmware.button(0)); } };
  physical.addEventListener('pointerdown', e => { if (pointer !== null) return; pointer = e.pointerId; physical.setPointerCapture(pointer); action(() => firmware.button(1)); });
  for (const type of ['pointerup','pointercancel','lostpointercapture']) physical.addEventListener(type, e => { if (pointer !== e.pointerId) return; pointer = null; action(() => firmware.button(0)); });
  physical.addEventListener('keydown', e => { if ([' ', 'Enter'].includes(e.key) && !e.repeat && pointer === null && !status().pressed) { e.preventDefault(); keyboardHeld = true; action(() => firmware.button(1)); } });
  physical.addEventListener('keyup', e => { if ([' ', 'Enter'].includes(e.key) && keyboardHeld) { e.preventDefault(); releaseKeyboard(); } });
  $('voice-tap').addEventListener('click', () => action(() => { if (!status().pressed) { firmware.button(1); firmware.advance(app, 80); firmware.button(0); } }));
  $('voice-hold').addEventListener('click', () => action(() => firmware.button(Number(!status().pressed))));
  $('voice-source').addEventListener('change', chooseVoiceSource);
  check('voice-connect',0); check('voice-power',1); check('voice-reply',2); check('voice-stall',3);
  control('voice-cancel',4); control('voice-sync',5); control('voice-fault',6);
  $('voice-idle').addEventListener('click', () => action(() => firmware.advance(app, 60000)));
  $('voice-play').addEventListener('click', async () => {
    if (!savedAudio?.length) return;
    const data = savedAudio;
    const count = data.length;
    const context = new AudioContext();
    try {
      await context.resume();
      const buffer = context.createBuffer(1, count, 16000);
      const channel = buffer.getChannelData(0);
      for (let i = 0; i < count; i++) channel[i] = data[i] / 32768;
      const source = context.createBufferSource(); source.buffer = buffer; source.connect(context.destination); source.onended = () => context.close(); source.start();
    } catch (error) { await context.close(); put('voice-message', `Audio playback: ${error.message}`); }
  });
  physical.addEventListener('blur', releaseKeyboard);
  window.addEventListener('blur', () => { releaseKeyboard(); if (pointer !== null) { pointer = null; action(() => firmware.button(0)); } });
}
try {
  const response = await fetch('wearable.wasm');
  if (!response.ok) throw new Error(`HTTP ${response.status}`);
  ({module, instance: {exports: firmware}} = await WebAssembly.instantiate(await response.arrayBuffer()));
  put('demo-title', isVoice ? 'Voice wearable' : 'Smartwatch');
  (isVoice ? bindVoice : bindWatch)();
  $(isVoice ? 'voice-reboot' : 'watch-reboot').addEventListener('click', reboot);
  $(isVoice ? 'voice-demo' : 'watch-demo').hidden = false;
  $('loading').hidden = true;
  lastTick = performance.now();
  render();
  const refresh = () => { tick(); render(); };
  let timer = setInterval(refresh, 100);
  document.addEventListener('visibilitychange', () => {
    if (document.hidden) retirePageMicrophone();
    else render();
  });
  window.addEventListener('pagehide', () => {
    clearInterval(timer);
    retirePageMicrophone();
  });
  window.addEventListener('pageshow', event => { if (event.persisted) { lastTick = performance.now(); timer = setInterval(refresh, 100); } });
} catch (error) { put('loading', `Unable to start the wearable application: ${error.message}`); }
