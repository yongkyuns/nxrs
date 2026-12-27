const $ = id => document.getElementById(id);
const isVoice = new URLSearchParams(location.search).get('app') === 'voice';
const app = isVoice ? 1 : 0;
let firmware;
let module;
let running = true;
let lastTick = performance.now();
let lastDraws = -1;
const put = (id, value) => { $(id).textContent = value ?? 'Unavailable'; };
const status = () => {
  const pointer = firmware.status(app);
  return JSON.parse(new TextDecoder().decode(new Uint8Array(firmware.memory.buffer, pointer, firmware.status_len())));
};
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
    for (const key of ['page', 'steps', 'history', 'draws', 'bytes', 'message', 'synced']) put(`watch-${key}`, s[key]);
    put('watch-pulse', s.pulse === null ? null : `${s.pulse} bpm`);
    put('watch-temperature', s.temperature === null ? null : `${(s.temperature / 100).toFixed(2)} °C`);
    put('watch-alarm', s.alarm.startsWith('Armed') ? 'Armed' : s.alarm);
    put('watch-notification', s.notice ?? 'None');
    put('watch-grant', s.granted ? 'Granted' : 'Denied');
    $('activity-shortcuts').hidden = s.page !== 'Activity';
    $('alert-shortcuts').hidden = s.page !== 'Alerts';
    put('battery-value', `${s.battery}%`);
  } else {
    for (const key of ['feedback', 'accepted', 'committed', 'retained', 'message']) put(`voice-${key}`, s[key]);
    put('voice-blocks', s.live_blocks);
    put('voice-end', s.end ?? '—');
    put('voice-outcome', s.outcome ?? '—');
    put('voice-microphone', s.led ? 'Capturing' : 'Idle (closed)');
    put('voice-owner', s.led ? 'Processing audio' : s.feedback === 'AwaitingReply' ? 'Waiting for peer / deadline' : 'Waiting for an event');
    $('indicator').classList.toggle('on', s.led);
    $('indicator').setAttribute('aria-label', `Recording LED ${s.led ? 'on' : 'off'}`);
    $('physical-button').setAttribute('aria-pressed', String(s.pressed));
    put('voice-hold', s.pressed ? 'Release button' : 'Hold button');
    $('voice-play').disabled = !s.playback;
  }
}
function tick() {
  const now = performance.now();
  const elapsed = Math.min(1000, Math.floor(now - lastTick));
  lastTick = now;
  if (running && elapsed > 0) firmware.advance(app, elapsed);
}
function action(fn) { tick(); fn(); render(); }
const control = (id, command, value = 0) => $(id).addEventListener('click', () => action(() => firmware.control(app, command, value)));
const check = (id, command) => $(id).addEventListener('change', e => action(() => firmware.control(app, command, Number(e.target.checked))));
function reboot() {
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
  put('watch-pause', 'Pause clock');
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
  check('sensors', 1); check('watch-connect', 2); control('watch-notice', 3); control('watch-clock', 5); control('watch-sync', 6); control('watch-remote-alarm', 7); control('watch-clear-alarm', 8);
  $('watch-battery').addEventListener('input', e => action(() => firmware.control(app, 4, Number(e.target.value))));
  $('watch-minute').addEventListener('click', () => action(() => firmware.advance(app, 60000)));
  $('watch-pause').addEventListener('click', () => { tick(); running = !running; put('watch-pause', running ? 'Pause clock' : 'Resume clock'); render(); });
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
  check('voice-connect',0); check('voice-power',1); check('voice-reply',2); check('voice-stall',3);
  control('voice-cancel',4); control('voice-sync',5); control('voice-fault',6);
  $('voice-idle').addEventListener('click', () => action(() => firmware.advance(app, 60000)));
  $('voice-play').addEventListener('click', async () => {
    const count = firmware.audio_len();
    if (!count) return;
    const pointer = firmware.audio_ptr();
    const data = new Int16Array(firmware.memory.buffer, pointer, count).slice();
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
  window.addEventListener('pagehide', () => clearInterval(timer));
  window.addEventListener('pageshow', event => { if (event.persisted) { lastTick = performance.now(); timer = setInterval(refresh, 100); } });
} catch (error) { put('loading', `Unable to start the wearable application: ${error.message}`); }
