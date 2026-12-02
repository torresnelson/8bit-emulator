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
const SYSTEMS = { nes: 0, gb: 1, gbc: 2, sfc: 3, smc: 3, gba: 4 };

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
// The state menu is open: emulation waits.
let paused = false;
// The running game: { key, name, base } (see romKey), null before a load.
let game = null;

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
  closeStateMenu();
  // Keep what the outgoing game saved before replacing it.
  flushBattery(true);
  // Sound joins in whenever the audio graph is ready; the game does not
  // wait for it (it may never start, e.g. without an output device).
  startAudio().then(() => {
    if (running && audio) wasm.nes_set_sample_rate(audio.ctx.sampleRate);
  });
  showMessage(`LOADING ${file.name.toUpperCase()}...`);
  try {
    if (!wasm) {
      wasm = await loadWasm();
      sendDmgMode();
      sendCpuRevision();
    }
  } catch (e) {
    showMessage(`CANNOT LOAD EMULATOR: ${e.message}`);
    return;
  }
  const data = new Uint8Array(await file.arrayBuffer());
  const key = await romKey(data);
  const ptr = wasm.nes_rom_buffer(data.length);
  new Uint8Array(wasm.memory.buffer, ptr, data.length).set(data);
  const ext = file.name.split('.').pop().toLowerCase();
  if (wasm.nes_load_system(SYSTEMS[ext] ?? SYSTEMS.nes) !== 0) {
    showMessage(`CANNOT LOAD ${file.name}: ${wasmMessage()}`);
    return;
  }
  applyMachine();
  wasm.nes_set_sample_rate(audio ? audio.ctx.sampleRate : 0);
  const base = file.name.replace(/\.[^.]+$/, '');
  game = { key, name: file.name, base };
  consoleBox.classList.toggle('has-battery', wasm.nes_battery_len() > 0);
  // The game reads its battery save when it boots: restore it first.
  await restoreBattery(key);
  slot = 1;
  document.title = `${base} - retrobox`;
  screenBox.classList.add('running');
  led.classList.add('on');
  budget = 0;
  last = performance.now();
  running = true;
  syncClock();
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
  if (!running || paused) return;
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
  if (down && onHotkey(e)) return;
  // The settings selects take their own arrow keys (releases still count).
  if (down && e.target instanceof HTMLSelectElement) return;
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
  const file = e.dataTransfer.files[0];
  const name = file?.name.toLowerCase() ?? '';
  if (name.endsWith('.state')) importState(file);
  else if (name.endsWith('.sav')) importBattery(file);
  else loadRom(file);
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

// Save states: SLOT_COUNT slots per game in IndexedDB (database
// STATE_DB), saved and loaded from the STATE menu (F3, its slot list is
// the selector) or with F2 and F4 (the desktop keys), plus export to and
// import from `.state` files. The blob comes from the core and names the ROM it
// belongs to, so the core refuses another game's state with a message
// and keeps running. Its own database name keeps it clear of other
// stores of the page.
const STATE_DB = 'retrobox-states';
const STATE_STORE = 'states';
const SLOT_COUNT = 9;
const TOAST_MS = 2000;
// A second DELETE tap within this time deletes the slot.
const DELETE_CONFIRM_MS = 3000;
const NO_STORAGE = 'NO STORAGE IN THIS BROWSER';
const stateMenu = $('state-menu');
const stateInfo = $('state-info');
const stateOpen = $('state-open');
const stateSlots = $('state-slots');
const stateDelete = $('state-delete');
const toastBox = $('toast');
let toastTimer = 0;
let stateDb = null;
// Selected slot, 1..=SLOT_COUNT; back to 1 on every game load.
let slot = 1;
// performance.now() of the first DELETE tap, 0 when not armed.
let deleteArmed = 0;
// Save time (ms) per slot, index slot - 1, null when empty; filled by
// refreshSlots while the menu is open.
let slotSaved = Array(SLOT_COUNT).fill(null);

// A state is 76 KB (NES) to 1.3 MB (SNES): IndexedDB, not localStorage.
// Battery saves (SAVE_DB) use the same ROM key.
// Key of a ROM: SHA-256 of its bytes, or FNV-1a and the length on
// plain-http pages (a LAN address), where crypto.subtle is missing.
async function romKey(data) {
  if (globalThis.crypto?.subtle) {
    const hash = new Uint8Array(await crypto.subtle.digest('SHA-256', data));
    return `sha256-${Array.from(hash, (b) => b.toString(16).padStart(2, '0')).join('')}`;
  }
  let h = 0x811c9dc5;
  for (const b of data) h = Math.imul(h ^ b, 0x01000193);
  return `fnv1a-${(h >>> 0).toString(16)}-${data.length}`;
}

// Record key of slot `n` of a game: slot 1 keeps the plain ROM key of
// the one-slot version, so those saves still load; slot N >= 2 appends
// `/N`. The desktop `nes` numbers its slots the same way.
function slotKey(key, n) {
  return n === 1 ? key : `${key}/${n}`;
}

function toast(text) {
  toastBox.textContent = text;
  placeToast();
  toastBox.classList.add('show');
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => toastBox.classList.remove('show'), TOAST_MS);
}

// Puts the toast where it covers no control: over the bottom of the
// picture while playing, and exactly over the STATE menu's info line
// (text, not a control) while the menu is open, its font shrunk to fit
// that one line. Runs on every toast and when the menu opens or closes,
// so a toast from F2 moves when F3 opens the menu over it.
function placeToast() {
  const inMenu = !stateMenu.hidden;
  toastBox.classList.toggle('in-menu', inMenu);
  toastBox.style.top = inMenu ? `${stateInfo.offsetTop}px` : '';
  toastBox.style.height = inMenu ? `${stateInfo.offsetHeight}px` : '';
  toastBox.style.lineHeight = inMenu ? `${stateInfo.offsetHeight}px` : '';
  toastBox.style.fontSize = '';
  if (inMenu && toastBox.scrollWidth > toastBox.clientWidth) {
    const size = parseFloat(getComputedStyle(toastBox).fontSize);
    toastBox.style.fontSize = `${Math.floor(size * toastBox.clientWidth / toastBox.scrollWidth)}px`;
  }
}

function errorText(e) {
  return String(e?.message ?? e).toUpperCase();
}

// Opens database `name` with its one object store `store`.
function openDb(name, store) {
  return new Promise((resolve, reject) => {
    const req = indexedDB.open(name, 1);
    req.onupgradeneeded = () => req.result.createObjectStore(store);
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error);
  });
}

// Runs `action(store)` in one transaction of `db` (a promise of an open
// database) and resolves, once it commits, with the result of the
// request `action` returned, or the results of an array of requests (one
// bulk read instead of a transaction each).
async function withStore(db, store, mode, action) {
  const tx = (await db).transaction(store, mode);
  const req = action(tx.objectStore(store));
  return new Promise((resolve, reject) => {
    tx.oncomplete = () => resolve(Array.isArray(req) ? req.map((r) => r.result) : req.result);
    tx.onerror = () => reject(tx.error);
    tx.onabort = () => reject(tx.error);
  });
}

function withStates(mode, action) {
  stateDb ??= openDb(STATE_DB, STATE_STORE);
  return withStore(stateDb, STATE_STORE, mode, action);
}

// The core's snapshot of the running game, copied out of wasm memory.
function snapshot() {
  if (wasm.nes_save_state() !== 0) throw new Error(wasmMessage());
  const len = wasm.nes_state_len();
  return new Uint8Array(wasm.memory.buffer, wasm.nes_state_ptr(), len).slice();
}

// Restores a snapshot; toasts `done`, or the core's error.
function restore(data, done) {
  const ptr = wasm.nes_state_buffer(data.length);
  new Uint8Array(wasm.memory.buffer, ptr, data.length).set(data);
  if (wasm.nes_load_state() !== 0) {
    toast(`LOAD FAILED: ${wasmMessage().toUpperCase()}`);
    return;
  }
  budget = 0;
  // The state set the cartridge clock; stop it again if paused.
  syncClock();
  // The core dropped its buffered sound; drop the queued old moment too.
  audio?.node.port.postMessage('flush');
  toast(done);
}

async function saveState() {
  closeStateMenu();
  if (!running) return toast('LOAD A ROM FIRST');
  const { key, name } = game;
  const n = slot;
  try {
    const data = snapshot();
    await withStates('readwrite', (s) => s.put({ name, saved: Date.now(), data }, slotKey(key, n)));
    toast(`SLOT ${n} SAVED`);
  } catch (e) {
    toast(`SAVE FAILED: ${errorText(e)}`);
  }
}

async function loadState() {
  closeStateMenu();
  if (!running) return toast('LOAD A ROM FIRST');
  const { key } = game;
  const n = slot;
  let entry;
  try {
    entry = await withStates('readonly', (s) => s.get(slotKey(key, n)));
  } catch (e) {
    return toast(`LOAD FAILED: ${errorText(e)}`);
  }
  // The player may have switched games while the database answered.
  if (game?.key !== key) return;
  if (!entry) return toast(`SLOT ${n} IS EMPTY`);
  restore(entry.data, `SLOT ${n} LOADED`);
}

// DELETE asks for a second tap (the label turns to SURE?) within
// DELETE_CONFIRM_MS, then removes the selected slot; the menu stays open
// on the updated list.
async function deleteState() {
  if (!running) return;
  if (!deleteArmed || performance.now() - deleteArmed > DELETE_CONFIRM_MS) {
    deleteArmed = performance.now();
    stateDelete.textContent = 'SURE?';
    stateDelete.classList.add('armed');
    return;
  }
  disarmDelete();
  const { key } = game;
  const n = slot;
  try {
    const found = await withStates('readwrite', (s) => {
      const count = s.count(slotKey(key, n));
      s.delete(slotKey(key, n));
      return count;
    });
    toast(found ? `SLOT ${n} DELETED` : `SLOT ${n} IS EMPTY`);
  } catch (e) {
    toast(`DELETE FAILED: ${errorText(e)}`);
  }
  if (!stateMenu.hidden) refreshSlots();
}

function disarmDelete() {
  deleteArmed = 0;
  stateDelete.textContent = 'DELETE';
  stateDelete.classList.remove('armed');
}

function exportState() {
  closeStateMenu();
  if (!running) return toast('LOAD A ROM FIRST');
  let data;
  try {
    data = snapshot();
  } catch (e) {
    return toast(`SAVE FAILED: ${errorText(e)}`);
  }
  const link = document.createElement('a');
  link.href = URL.createObjectURL(new Blob([data], { type: 'application/octet-stream' }));
  link.download = `${game.base}.state`;
  link.click();
  setTimeout(() => URL.revokeObjectURL(link.href), 10_000);
  toast('STATE EXPORTED');
}

async function importState(file) {
  closeStateMenu();
  if (!file) return;
  if (file.name.toLowerCase().endsWith('.sav')) return importBattery(file);
  if (!running) return toast('LOAD A ROM FIRST');
  restore(new Uint8Array(await file.arrayBuffer()), 'STATE LOADED');
}

// Battery saves: the cartridge's save memory (GBA SRAM, Flash or
// EEPROM, Game Boy battery RAM), the `.sav` file of other emulators.
// One record per game in IndexedDB (database SAVE_DB, keyed like the
// states by the ROM hash, so not by the GB (DMG) GAMES mode),
// restored before the game's first frame. While it runs, flushBattery
// stores it at most every SAVE_FLUSH_MS after the game wrote to it, and
// when the page is hidden or another ROM is loaded. Game Boy MBC3 clock
// carts end the save with the clock footer (the `.sav` RTC footer of
// other emulators) stamped with the wall clock, so their save is stored
// again on leaving even when the game wrote nothing, and the clock runs
// on by the time the page was away. EXPORT .SAV downloads it; IMPORT
// (or a drop) of a `.sav` file replaces it (RAM, plus a 48 or 44 byte
// clock footer on clock carts) and restarts the game so it reads the
// new save.
const SAVE_DB = 'retrobox-saves';
const SAVE_STORE = 'saves';
const SAVE_FLUSH_MS = 1000;
let saveDb = null;

function withSaves(mode, action) {
  saveDb ??= openDb(SAVE_DB, SAVE_STORE);
  return withStore(saveDb, SAVE_STORE, mode, action);
}

// Wall clock for the cartridge clock, Unix seconds (wasm has none).
function unixNow() {
  return Date.now() / 1000;
}

// The battery save of the running game, copied out of wasm memory. The
// pointer call builds the save (it may grow memory): view after it.
function batteryBytes() {
  const len = wasm.nes_battery_len();
  const ptr = wasm.nes_battery_ptr(unixNow());
  return new Uint8Array(wasm.memory.buffer, ptr, len).slice();
}

// Uploads `data` as the running game's battery save; returns the core's
// error message, or null.
function uploadBattery(data) {
  const ptr = wasm.nes_state_buffer(data.length);
  new Uint8Array(wasm.memory.buffer, ptr, data.length).set(data);
  const ok = wasm.nes_load_battery(unixNow()) === 0;
  // A clock footer set the clock as of now: stop it again if frames
  // are not running.
  syncClock();
  return ok ? null : wasmMessage();
}

// Restores the stored battery save of game `key` into the loaded game.
async function restoreBattery(key) {
  if (wasm.nes_battery_len() === 0) return;
  let entry;
  try {
    entry = await withSaves('readonly', (s) => s.get(key));
  } catch (e) {
    console.warn('battery save not restored:', e);
    return;
  }
  if (!entry) return;
  const error = uploadBattery(entry.data);
  if (error) toast(`SAVE FILE REJECTED: ${error.toUpperCase()}`);
}

// Stores the battery save if the game changed it, or when `leaving`
// (the page is hidden or another game loads) on a clock cart, so its
// stored clock stamp is current. The bytes are copied at once, so a
// game switch while IndexedDB answers cannot mix games.
async function flushBattery(leaving = false) {
  if (!running || !(wasm.nes_battery_dirty() || (leaving && wasm.nes_battery_clock()))) return;
  const { key, name } = game;
  const data = batteryBytes();
  wasm.nes_battery_clear_dirty();
  try {
    await withSaves('readwrite', (s) => s.put({ name, saved: Date.now(), data }, key));
  } catch (e) {
    toast(`GAME SAVE FAILED: ${errorText(e)}`);
  }
}
setInterval(() => flushBattery(), SAVE_FLUSH_MS);
addEventListener('pagehide', () => flushBattery(true));
document.addEventListener('visibilitychange', () => {
  // Stop first: the save then carries the stop-time clock footer.
  syncClock();
  if (document.visibilityState === 'hidden') flushBattery(true);
});

// The cartridge clock (MBC3) is battery-backed and runs while the
// console is on, so it keeps time whenever the page stops running
// frames: a hidden tab (requestAnimationFrame stops) or the STATE
// menu. The core is told when frames stop and start again and moves
// the clock on by the time in between (to the microsecond, keeping
// its sub-second phase), without running frames. Call it after
// anything that changes `paused`, the visibility, or the clock itself
// (a loaded state or save); repeated calls are harmless.
function syncClock() {
  if (!wasm) return;
  if (paused || document.visibilityState === 'hidden') wasm.nes_clock_stop(unixNow());
  else wasm.nes_clock_start(unixNow());
}

function exportBattery() {
  closeStateMenu();
  if (!running) return toast('LOAD A ROM FIRST');
  if (wasm.nes_battery_len() === 0) return toast('THIS GAME HAS NO SAVE FILE');
  const link = document.createElement('a');
  link.href = URL.createObjectURL(new Blob([batteryBytes()], { type: 'application/octet-stream' }));
  link.download = `${game.base}.sav`;
  link.click();
  setTimeout(() => URL.revokeObjectURL(link.href), 10_000);
  toast('SAVE FILE EXPORTED');
}

async function importBattery(file) {
  closeStateMenu();
  if (!file) return;
  if (!running) return toast('LOAD A ROM FIRST');
  if (wasm.nes_battery_len() === 0) return toast('THIS GAME HAS NO SAVE FILE');
  const error = uploadBattery(new Uint8Array(await file.arrayBuffer()));
  if (error) return toast(`SAVE FILE REJECTED: ${error.toUpperCase()}`);
  wasm.nes_reset();
  audio?.node.port.postMessage('flush');
  const { key, name } = game;
  try {
    await withSaves('readwrite', (s) => s.put({ name, saved: Date.now(), data: batteryBytes() }, key));
  } catch (e) {
    return toast(`GAME SAVE FAILED: ${errorText(e)}`);
  }
  toast('SAVE FILE LOADED');
}

// The zone of an offset in minutes east of UTC: `UTC`, `UTC-3`,
// `UTC+5:30`, as the desktop `nes` writes it (slot_menu.rs zone_label).
function zoneLabel(minutes) {
  const sign = minutes < 0 ? '-' : '+';
  const h = Math.floor(Math.abs(minutes) / 60);
  const m = Math.abs(minutes) % 60;
  if (h === 0 && m === 0) return 'UTC';
  return `UTC${sign}${h}${m ? `:${String(m).padStart(2, '0')}` : ''}`;
}

// The menu's info line: the selected slot and the zone of the slot
// times (rows have no room for it on a phone).
function slotInfo() {
  return `SLOT ${slot} - TIMES ${zoneLabel(-new Date().getTimezoneOffset())}`;
}

// Save time on a slot row, local time: `2026-12-01 14:05` (the zone is
// on the info line, slotInfo).
function slotTime(ms) {
  const d = new Date(ms);
  const two = (n) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())} `
    + `${two(d.getHours())}:${two(d.getMinutes())}`;
}

// The slot rows, built once: the number, then the save time or EMPTY.
const slotButtons = Array.from({ length: SLOT_COUNT }, (_, i) => {
  const button = document.createElement('button');
  button.type = 'button';
  button.className = 'state-slot';
  const number = document.createElement('b');
  number.textContent = String(i + 1);
  button.append(number, document.createElement('span'));
  button.addEventListener('click', () => selectSlot(i + 1));
  stateSlots.append(button);
  return button;
});

// Paints the slot rows and the info line from slotSaved and slot.
function paintSlots() {
  slotButtons.forEach((button, i) => {
    const saved = slotSaved[i];
    button.setAttribute('aria-pressed', String(i + 1 === slot));
    button.classList.toggle('empty', saved === null);
    button.lastChild.textContent = saved === null ? 'EMPTY' : slotTime(saved);
  });
  if (running && stateInfo.textContent !== NO_STORAGE) stateInfo.textContent = slotInfo();
}

// Reads the game's slots in one transaction and repaints the menu.
async function refreshSlots() {
  slotSaved = Array(SLOT_COUNT).fill(null);
  paintSlots();
  if (!running) return;
  const { key } = game;
  let entries;
  try {
    entries = await withStates('readonly', (s) =>
      slotButtons.map((_, i) => s.get(slotKey(key, i + 1))));
  } catch (e) {
    stateInfo.textContent = NO_STORAGE;
    return;
  }
  if (game?.key !== key || stateMenu.hidden) return;
  slotSaved = entries.map((entry) => entry?.saved ?? null);
  paintSlots();
}

function selectSlot(n) {
  if (!running) return;
  slot = n;
  disarmDelete();
  paintSlots();
}

function openStateMenu() {
  stateOpen.blur();
  paused = true;
  keyMask = 0;
  stateMenu.hidden = false;
  syncClock();
  disarmDelete();
  for (const el of stateMenu.querySelectorAll('.state-action, .state-slot')) {
    el.classList.toggle('disabled', !running);
  }
  stateInfo.textContent = running ? slotInfo() : 'LOAD A ROM FIRST';
  refreshSlots();
  placeToast();
}

function closeStateMenu() {
  if (stateMenu.hidden) return;
  stateMenu.hidden = true;
  placeToast();
  disarmDelete();
  paused = false;
  syncClock();
  last = performance.now();
}

function toggleStateMenu() {
  if (stateMenu.hidden) openStateMenu();
  else closeStateMenu();
}

// Keys of the open menu, the slot selector: ArrowUp/ArrowDown move the
// selection (wrapping), 1-9 jump to a slot, Enter or Escape go back to
// the game with that slot selected. Returns whether the key was taken.
function onMenuKey(e) {
  const digit = /^(?:Digit|Numpad)([1-9])$/.exec(e.code);
  if (digit && Number(digit[1]) <= SLOT_COUNT) selectSlot(Number(digit[1]));
  else if (e.code === 'ArrowUp') selectSlot(((slot + SLOT_COUNT - 2) % SLOT_COUNT) + 1);
  else if (e.code === 'ArrowDown') selectSlot((slot % SLOT_COUNT) + 1);
  else if (e.code === 'Enter' || e.code === 'NumpadEnter' || e.code === 'Escape') closeStateMenu();
  else return false;
  return true;
}

// F2 saves and F4 loads the selected slot (as on the desktop), F3 opens
// or closes the slot menu. Returns whether the key was taken; held keys
// do not repeat.
function onHotkey(e) {
  const fkey = e.code === 'F2' || e.code === 'F3' || e.code === 'F4';
  if (fkey && e.repeat) {
    // Taken, nothing to do.
  } else if (e.code === 'F2') saveState();
  else if (e.code === 'F3') toggleStateMenu();
  else if (e.code === 'F4') loadState();
  else if (stateMenu.hidden || e.target instanceof HTMLSelectElement || !onMenuKey(e)) return false;
  e.preventDefault();
  return true;
}

stateOpen.addEventListener('click', toggleStateMenu);
$('state-save').addEventListener('click', saveState);
$('state-load').addEventListener('click', loadState);
stateDelete.addEventListener('click', deleteState);
$('state-export').addEventListener('click', exportState);
$('save-export').addEventListener('click', exportBattery);
$('state-close').addEventListener('click', closeStateMenu);
$('state-input').addEventListener('change', (e) => {
  importState(e.target.files[0]);
  e.target.value = '';
});

// GB (DMG) GAMES setting: how DMG-only Game Boy cartridges run, one of
// nes_web::DMG_MODES (the desktop `nes` uses the same ids): `dmg` the
// DMG's green shades,
// `cgb` coloured with the CGB boot ROM's palette for the title, or a
// `cgb-<direction>[-a|-b]` boot button combination's palette. Kept in
// localStorage; sent to the core before each load and on change, when a
// running DMG-only game restarts with it (its save memory is kept).
const DMG_MODE_KEY = 'retrobox.dmgMode';
const dmgSelect = $('dmg-mode');

function readSetting(key) {
  try {
    return localStorage.getItem(key);
  } catch {
    return null; // Storage blocked (privacy mode, sandboxed frame).
  }
}

function writeSetting(key, value) {
  try {
    localStorage.setItem(key, value);
  } catch {
    // Not persisted; the choice still holds for this page.
  }
}

// Sends the selected mode to the core; returns nes_set_dmg_mode's
// result (3 = the running game restarted with it).
function sendDmgMode() {
  const id = new TextEncoder().encode(dmgSelect.value);
  const ptr = wasm.nes_state_buffer(id.length);
  new Uint8Array(wasm.memory.buffer, ptr, id.length).set(id);
  const result = wasm.nes_set_dmg_mode();
  if (result === 1) console.warn('DMG mode refused:', wasmMessage());
  return result;
}

const savedMode = readSetting(DMG_MODE_KEY);
if ([...dmgSelect.options].some((o) => o.value === savedMode)) dmgSelect.value = savedMode;
dmgSelect.addEventListener('change', () => {
  writeSetting(DMG_MODE_KEY, dmgSelect.value);
  if (!wasm || sendDmgMode() !== 3) return;
  // The core restarted the game on the new model.
  applyMachine();
  budget = 0;
  audio?.node.port.postMessage('flush');
  toast(dmgSelect.value === 'dmg' ? 'RESTARTED AS DMG' : 'RESTARTED IN COLOR');
});

// 2A03 CPU setting: the CPU revision of NES games, `early` (letterless,
// E, G before 1990; the default) or `late` (G from 1990, H: a 1-byte DMC
// sample can play twice), as the desktop's `--nes-cpu`. Kept in
// localStorage; the core keeps it for every later NES load, and a
// running NES game switches at once (a hardware setting: resets and
// save state loads keep it, nothing restarts).
const CPU_REVISION_KEY = 'retrobox.cpuRevision';
// nes_web::CPU_REVISION_EARLY and CPU_REVISION_LATE.
const CPU_REVISIONS = { early: 0, late: 1 };
const cpuSelect = $('cpu-revision');

// Sends the selected revision to the core; returns
// nes_set_cpu_revision's result (3 = the running NES game took it).
function sendCpuRevision() {
  const result = wasm.nes_set_cpu_revision(CPU_REVISIONS[cpuSelect.value]);
  if (result === 1) console.warn('CPU revision refused:', wasmMessage());
  return result;
}

const savedCpu = readSetting(CPU_REVISION_KEY);
if (Object.hasOwn(CPU_REVISIONS, savedCpu)) cpuSelect.value = savedCpu;
cpuSelect.addEventListener('change', () => {
  writeSetting(CPU_REVISION_KEY, cpuSelect.value);
  if (!wasm || sendCpuRevision() !== 3) return;
  toast(cpuSelect.value === 'late' ? 'CPU: LATE (1990+ G, H)' : 'CPU: EARLY (TO 1989 G)');
});

requestAnimationFrame(tick);
