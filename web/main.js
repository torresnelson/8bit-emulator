// Browser frontend: loads nes.wasm (crates/nes-web), feeds it ROMs and
// input, draws frames to the canvas and plays the audio. The picture
// size, frame rate and buttons come from the loaded machine.

// Cap on emulated time per animation frame (tab switches, stalls).
const MAX_STEP_MS = 100;

// nes_web::pad: the generic 12-button superset (NES ignores X, Y, L, R).
const BUTTONS = {
  A: 0x001, B: 0x002, SELECT: 0x004, START: 0x008,
  UP: 0x010, DOWN: 0x020, LEFT: 0x040, RIGHT: 0x080,
  X: 0x100, Y: 0x200, L: 0x400, R: 0x800,
};

// Player 1 keyboard, matching the desktop defaults.
const KEYS = {
  ArrowUp: 'UP', ArrowDown: 'DOWN', ArrowLeft: 'LEFT', ArrowRight: 'RIGHT',
  KeyX: 'A', KeyZ: 'B', Enter: 'START',
  ShiftRight: 'SELECT', ShiftLeft: 'SELECT', Backspace: 'SELECT',
  KeyF: 'X', KeyV: 'Y', KeyQ: 'L', KeyE: 'R',
};

// File extension -> nes_web SYSTEM_* id. Anything else is tried as NES.
const SYSTEMS = { nes: 0, gb: 1, gbc: 2, sfc: 3, smc: 3 };

const $ = (id) => document.getElementById(id);
const canvas = $('screen');
const ctx = canvas.getContext('2d');
let image = ctx.createImageData(canvas.width, canvas.height);
const screenBox = canvas.parentElement;
const consoleBox = $('console');
const message = $('message');
const led = $('led');

let wasm = null;
let running = false;
let audio = null;
let keyMask = 0;
let touchMask = 0;
let dpadMask = 0;
let budget = 0;
let last = 0;
let framePeriod = 1000 / (39375000 / 655171);
let fourButtons = false;

// Sizes the canvas to the machine's current picture and the screen aspect
// (style.css --ar-w / --ar-h) to its display size: the SNES can switch
// between 224 and 239 lines, to 512-wide hi-res and to 448 or 478
// interlaced lines, so draw() calls this whenever the size changes. The
// canvas keeps every pixel; a hi-res frame is squeezed to the base aspect.
function fitCanvas() {
  const width = wasm.nes_frame_width();
  const height = wasm.nes_frame_height();
  if (canvas.width === width && canvas.height === height) return;
  canvas.width = width;
  canvas.height = height;
  image = ctx.createImageData(width, height);
  document.documentElement.style.setProperty('--ar-w', wasm.nes_display_width());
  document.documentElement.style.setProperty('--ar-h', wasm.nes_display_height());
}

// Applies the loaded machine: picture size, frame rate, and X/Y and L/R
// shown only where they exist.
function applyMachine() {
  fitCanvas();
  framePeriod = 1000 / wasm.nes_frame_rate();
  const used = wasm.nes_button_mask();
  fourButtons = (used & (BUTTONS.X | BUTTONS.Y)) !== 0;
  consoleBox.classList.toggle('has-xy', fourButtons);
  consoleBox.classList.toggle('has-lr', (used & (BUTTONS.L | BUTTONS.R)) !== 0);
}

function showMessage(text) {
  message.textContent = text;
  screenBox.classList.remove('running');
  led.classList.remove('on');
  running = false;
}

function wasmMessage() {
  const ptr = wasm.nes_message_ptr();
  const len = wasm.nes_message_len();
  return new TextDecoder().decode(new Uint8Array(wasm.memory.buffer, ptr, len));
}

async function loadWasm() {
  const url = new URL('nes.wasm', import.meta.url);
  const { instance } = await WebAssembly.instantiateStreaming(fetch(url), {});
  return instance.exports;
}

// Must run from a user gesture (the file picker or a drop) so browsers
// allow the audio context to start.
async function startAudio() {
  if (audio) {
    if (audio.ctx.state === 'suspended') await audio.ctx.resume();
    return;
  }
  try {
    const ctx = new AudioContext({ latencyHint: 'interactive' });
    await ctx.audioWorklet.addModule(new URL('audio-worklet.js', import.meta.url));
    const node = new AudioWorkletNode(ctx, 'nes-audio', { outputChannelCount: [2] });
    node.connect(ctx.destination);
    audio = { ctx, node };
  } catch (e) {
    console.warn('no audio output, running silently:', e);
  }
}

async function loadRom(file) {
  if (!file) return;
  // Sound joins in whenever the audio graph is ready; the game does not
  // wait for it (it may never start, e.g. without an output device).
  startAudio().then(() => {
    if (running && audio) wasm.nes_set_sample_rate(audio.ctx.sampleRate);
  });
  showMessage(`LOADING ${file.name.toUpperCase()}...`);
  try {
    wasm ??= await loadWasm();
  } catch (e) {
    showMessage(`CANNOT LOAD EMULATOR: ${e.message}`);
    return;
  }
  const data = new Uint8Array(await file.arrayBuffer());
  const ptr = wasm.nes_rom_buffer(data.length);
  new Uint8Array(wasm.memory.buffer, ptr, data.length).set(data);
  const ext = file.name.split('.').pop().toLowerCase();
  if (wasm.nes_load_system(SYSTEMS[ext] ?? SYSTEMS.nes) !== 0) {
    showMessage(`CANNOT LOAD ${file.name}: ${wasmMessage()}`);
    return;
  }
  applyMachine();
  wasm.nes_set_sample_rate(audio ? audio.ctx.sampleRate : 0);
  document.title = `${file.name.replace(/\.[^.]+$/, '')} - 8bit-emulator`;
  screenBox.classList.add('running');
  led.classList.add('on');
  budget = 0;
  last = performance.now();
  running = true;
}

function gamepadMask(pad) {
  if (!pad) return 0;
  const b = (i) => pad.buttons[i]?.pressed;
  const [x = 0, y = 0] = pad.axes;
  let mask = 0;
  // Standard mapping: 0 south, 1 east, 2 west, 3 north, 4/5 shoulders,
  // 6/7 triggers, 8 back, 9 start, 12-15 d-pad. Two-button machines take
  // B from east or west; four-button ones (SNES) use west = Y, north = X.
  if (b(0)) mask |= BUTTONS.A;
  if (b(1) || (!fourButtons && b(2))) mask |= BUTTONS.B;
  if (fourButtons && b(2)) mask |= BUTTONS.Y;
  if (fourButtons && b(3)) mask |= BUTTONS.X;
  if (b(4) || b(6)) mask |= BUTTONS.L;
  if (b(5) || b(7)) mask |= BUTTONS.R;
  if (b(8)) mask |= BUTTONS.SELECT;
  if (b(9)) mask |= BUTTONS.START;
  if (b(12) || y < -0.5) mask |= BUTTONS.UP;
  if (b(13) || y > 0.5) mask |= BUTTONS.DOWN;
  if (b(14) || x < -0.5) mask |= BUTTONS.LEFT;
  if (b(15) || x > 0.5) mask |= BUTTONS.RIGHT;
  return mask;
}

function pollInput() {
  const pads = (navigator.getGamepads?.() ?? []).filter(Boolean);
  wasm.nes_set_buttons(0, keyMask | touchMask | dpadMask | gamepadMask(pads[0]));
  wasm.nes_set_buttons(1, gamepadMask(pads[1]));
}

function draw() {
  fitCanvas();
  const ptr = wasm.nes_frame_ptr();
  image.data.set(new Uint8ClampedArray(wasm.memory.buffer, ptr, image.data.length));
  ctx.putImageData(image, 0, 0);
}

function tick(now) {
  requestAnimationFrame(tick);
  if (!running) return;
  budget += Math.min(Math.max(now - last, 0), MAX_STEP_MS);
  last = now;
  pollInput();
  let ran = false;
  while (budget >= framePeriod) {
    budget -= framePeriod;
    if (wasm.nes_run_frame() !== 0) {
      showMessage(wasmMessage().toUpperCase());
      return;
    }
    ran = true;
    if (audio) {
      const len = wasm.nes_audio_len();
      if (len > 0) {
        const samples = new Float32Array(wasm.memory.buffer, wasm.nes_audio_ptr(), len).slice();
        audio.node.port.postMessage(samples, [samples.buffer]);
      }
    }
  }
  if (ran) draw();
}

// Keyboard.
function onKey(e, down) {
  const name = KEYS[e.code];
  if (!name) return;
  e.preventDefault();
  keyMask = down ? keyMask | BUTTONS[name] : keyMask & ~BUTTONS[name];
}
addEventListener('keydown', (e) => onKey(e, true));
addEventListener('keyup', (e) => onKey(e, false));
addEventListener('blur', () => { keyMask = 0; touchMask = 0; dpadMask = 0; });

// Keeps pointer events coming to `el` while the finger is down; best
// effort, a missing capture only loses the release outside the button.
function capture(el, e) {
  try {
    el.setPointerCapture(e.pointerId);
  } catch {
    // Synthetic or already released pointer.
  }
}

// On-screen buttons (A, B, X, Y, L, R, Select, Start): each pointer
// holds one button.
const held = new Map();
function refreshTouch() {
  touchMask = 0;
  for (const name of held.values()) touchMask |= BUTTONS[name];
  for (const el of document.querySelectorAll('.btn[data-button]')) {
    el.classList.toggle('pressed', [...held.values()].includes(el.dataset.button));
  }
}
for (const el of document.querySelectorAll('.btn[data-button]')) {
  el.addEventListener('pointerdown', (e) => {
    e.preventDefault();
    capture(el, e);
    held.set(e.pointerId, el.dataset.button);
    refreshTouch();
  });
  const release = (e) => { held.delete(e.pointerId); refreshTouch(); };
  el.addEventListener('pointerup', release);
  el.addEventListener('pointercancel', release);
  el.addEventListener('contextmenu', (e) => e.preventDefault());
}

// D-pad: direction from the pointer position relative to the center, so
// sliding a thumb across it and diagonals work.
const dpad = $('dpad');
const dpadPointers = new Map();
function refreshDpad() {
  dpadMask = 0;
  for (const m of dpadPointers.values()) dpadMask |= m;
  for (const dir of ['up', 'down', 'left', 'right']) {
    dpad.querySelector(`.${dir}`).classList.toggle('pressed', (dpadMask & BUTTONS[dir.toUpperCase()]) !== 0);
  }
}
function dpadDirection(e) {
  const r = dpad.getBoundingClientRect();
  const dx = (e.clientX - (r.left + r.width / 2)) / (r.width / 2);
  const dy = (e.clientY - (r.top + r.height / 2)) / (r.height / 2);
  const dead = 0.25;
  let mask = 0;
  // Diagonal only when both axes are clearly pushed.
  const diag = Math.min(Math.abs(dx), Math.abs(dy)) > 0.5 * Math.max(Math.abs(dx), Math.abs(dy));
  if (Math.abs(dx) > dead && (diag || Math.abs(dx) >= Math.abs(dy))) mask |= dx < 0 ? BUTTONS.LEFT : BUTTONS.RIGHT;
  if (Math.abs(dy) > dead && (diag || Math.abs(dy) > Math.abs(dx))) mask |= dy < 0 ? BUTTONS.UP : BUTTONS.DOWN;
  return mask;
}
dpad.addEventListener('pointerdown', (e) => {
  e.preventDefault();
  capture(dpad, e);
  dpadPointers.set(e.pointerId, dpadDirection(e));
  refreshDpad();
});
dpad.addEventListener('pointermove', (e) => {
  if (!dpadPointers.has(e.pointerId)) return;
  dpadPointers.set(e.pointerId, dpadDirection(e));
  refreshDpad();
});
for (const type of ['pointerup', 'pointercancel']) {
  dpad.addEventListener(type, (e) => { dpadPointers.delete(e.pointerId); refreshDpad(); });
}

// ROM loading: the cartridge slot picker, or drag and drop anywhere.
$('rom-input').addEventListener('change', (e) => {
  loadRom(e.target.files[0]);
  e.target.value = '';
});
addEventListener('dragover', (e) => { e.preventDefault(); document.body.classList.add('dragging'); });
addEventListener('dragleave', () => document.body.classList.remove('dragging'));
addEventListener('drop', (e) => {
  e.preventDefault();
  document.body.classList.remove('dragging');
  loadRom(e.dataTransfer.files[0]);
});

// Fullscreen hides the browser bars on phones. Hidden where the page
// cannot go fullscreen (iPhone Safari); the landscape lock is best effort
// (most browsers only allow it in fullscreen, some never).
const fullscreenButton = $('fullscreen');
const root = document.documentElement;
const requestFullscreen = root.requestFullscreen ?? root.webkitRequestFullscreen;
const exitFullscreen = document.exitFullscreen ?? document.webkitExitFullscreen;
const fullscreenElement = () => document.fullscreenElement ?? document.webkitFullscreenElement;
async function toggleFullscreen() {
  // Drop focus so Space or Enter during play does not toggle it again.
  fullscreenButton.blur();
  try {
    if (fullscreenElement()) {
      await exitFullscreen.call(document);
      return;
    }
    await requestFullscreen.call(root, { navigationUI: 'hide' });
  } catch (e) {
    console.warn('fullscreen refused:', e);
    return;
  }
  try {
    await screen.orientation?.lock?.('landscape');
  } catch {
    // No orientation lock on this browser or device.
  }
}
// Installed to the home screen (see manifest.webmanifest) the app already
// runs without browser bars, so the button is not needed there.
const installed = matchMedia('(display-mode: fullscreen), (display-mode: standalone)').matches
  || navigator.standalone === true;
if (!installed && requestFullscreen && (document.fullscreenEnabled ?? document.webkitFullscreenEnabled)) {
  fullscreenButton.hidden = false;
  fullscreenButton.addEventListener('click', toggleFullscreen);
  for (const type of ['fullscreenchange', 'webkitfullscreenchange']) {
    document.addEventListener(type, () => {
      fullscreenButton.firstElementChild.textContent = fullscreenElement() ? 'EXIT FULL' : 'FULLSCREEN';
    });
  }
}

// Browsers start audio suspended without a user gesture (e.g. `?rom=`).
for (const type of ['pointerdown', 'keydown']) {
  addEventListener(type, () => audio?.ctx.resume(), { capture: true });
}

// `?rom=<url>` loads a ROM from a URL (same origin or CORS enabled).
const romUrl = new URLSearchParams(location.search).get('rom');
if (romUrl) {
  fetch(romUrl)
    .then((r) => (r.ok ? r.blob() : Promise.reject(new Error(`HTTP ${r.status}`))))
    .then((blob) => loadRom(new File([blob], decodeURIComponent(romUrl.split('/').pop()))))
    .catch((e) => showMessage(`CANNOT FETCH ROM: ${e.message}`));
}

requestAnimationFrame(tick);
