// Headless check of the browser build without a browser: loads nes.wasm
// the way web/main.js does, runs a ROM and prints timing, audio and frame
// statistics.
//
//   node scripts/web-smoke.mjs target/web/nes.wasm <rom> [frames] [dmg-mode]
//
// `dmg-mode` (a nes_web::DMG_MODES id such as `cgb`) sets how a
// DMG-only Game Boy cartridge runs, as the page's GB (DMG) GAMES setting.
//
// The machine comes from the extension as in web/main.js (.gb/.gbc Game
// Boy, .sfc/.smc SNES, .gba Game Boy Advance, anything else NES).
//
// Before the load it sets the CPU revision to late (nes_set_cpu_revision,
// as the page's 2A03 CPU setting); an NES load must run on it and take
// early back at once, the run itself is on early.
//
// Presses Start for frames 120-129. Fails (exit 1) when the module imports
// anything, the CPU revision round trip fails, the ROM does not load, a
// frame reports an error, a save
// state does not load back to itself, or a battery save (when the
// cartridge has one) does not load back.
import { readFileSync } from 'node:fs';
import { createHash } from 'node:crypto';

const [wasmPath, romPath, framesArg = '300', dmgMode] = process.argv.slice(2);
if (!wasmPath || !romPath) {
  console.error('usage: node scripts/web-smoke.mjs <nes.wasm> <rom> [frames] [dmg-mode]');
  process.exit(2);
}
const frames = Number(framesArg);
const module = await WebAssembly.compile(readFileSync(wasmPath));
const imports = WebAssembly.Module.imports(module);
if (imports.length > 0) {
  console.error('nes.wasm must not import anything:', imports);
  process.exit(1);
}
const w = (await WebAssembly.instantiate(module, {})).exports;
if (dmgMode) {
  const id = new TextEncoder().encode(dmgMode);
  // The export first: it may grow (and detach) memory.buffer.
  const idPtr = w.nes_state_buffer(id.length);
  new Uint8Array(w.memory.buffer, idPtr, id.length).set(id);
  if (w.nes_set_dmg_mode() !== 0) {
    console.error(`DMG mode ${dmgMode} refused`);
    process.exit(1);
  }
  console.log(`DMG-only Game Boy games: ${dmgMode}`);
}
// CPU revision setting (nes_web::CPU_REVISION_EARLY 0, _LATE 1) as the
// page's 2A03 CPU select sends it: stored before a load, an unknown id
// refused.
const cpuFail = (what) => {
  console.error(`CPU revision: ${what}`);
  process.exit(1);
};
if (w.nes_set_cpu_revision(1) !== 0 || w.nes_cpu_revision() !== 1) cpuFail('late not stored');
if (w.nes_set_cpu_revision(7) !== 1 || w.nes_cpu_revision() !== 1) cpuFail('id 7 not refused');
const rom = readFileSync(romPath);
// Get the pointer first: allocating may grow (and detach) memory.buffer.
const romPtr = w.nes_rom_buffer(rom.length);
new Uint8Array(w.memory.buffer, romPtr, rom.length).set(rom);
const systems = { gb: 1, gbc: 2, sfc: 3, smc: 3, gba: 4 };
const system = systems[romPath.split('.').pop().toLowerCase()] ?? 0;
if (w.nes_load_system(system) !== 0) {
  const msg = new Uint8Array(w.memory.buffer, w.nes_message_ptr(), w.nes_message_len());
  console.error('load failed:', new TextDecoder().decode(msg));
  process.exit(1);
}
const width = w.nes_frame_width();
const height = w.nes_frame_height();
const rate = w.nes_frame_rate();
if (width * height === 0 || !(rate > 0)) {
  console.error(`bad machine shape: ${width}x${height} at ${rate} Hz`);
  process.exit(1);
}
// An NES load runs on the stored revision and takes a change at once
// (3); other machines only store it (0). The run below uses early.
if (system === 0) {
  if (w.nes_cpu_revision() !== 1) cpuFail('the NES load did not use late');
  if (w.nes_set_cpu_revision(0) !== 3 || w.nes_cpu_revision() !== 0) cpuFail('early not applied');
  console.log('CPU revision: late on load, early applied to the running game');
} else if (w.nes_set_cpu_revision(0) !== 0 || w.nes_cpu_revision() !== 0) {
  cpuFail('early not stored');
}
console.log(`machine: ${width}x${height} at ${rate.toFixed(3)} Hz, buttons 0x${w.nes_button_mask().toString(16)}`);
w.nes_set_sample_rate(48000);
let samples = 0;
const t0 = performance.now();
for (let i = 0; i < frames; i++) {
  w.nes_set_buttons(0, i >= 120 && i < 130 ? 0x08 : 0);
  const r = w.nes_run_frame();
  if (r !== 0) {
    console.error(`frame ${i}: nes_run_frame returned ${r}`);
    process.exit(1);
  }
  samples += w.nes_audio_len();
}
const ms = performance.now() - t0;
// The size can change while running (SNES overscan, hi-res, interlace):
// read it again.
const [lastW, lastH] = [w.nes_frame_width(), w.nes_frame_height()];
const px = new Uint8Array(w.memory.buffer, w.nes_frame_ptr(), lastW * lastH * 4);
const colors = new Set();
for (let i = 0; i < px.length; i += 4) colors.add((px[i] << 16) | (px[i + 1] << 8) | px[i + 2]);
console.log(`frames=${frames} ${(ms / frames).toFixed(2)} ms/frame (${(16.64 / (ms / frames)).toFixed(1)}x real time)`);
console.log(`audio samples=${samples} (about ${Math.round(48000 / 60.1)} per frame expected)`);
console.log(`last frame: ${lastW}x${lastH} shown as ${w.nes_display_width()}x${w.nes_display_height()}, ${colors.size} colors, sha256 ${createHash('sha256').update(px).digest('hex').slice(0, 16)}`);

// Save state round trip as web/main.js does it: snapshot, run on, upload
// the snapshot and load it; a second snapshot must match the first, and
// a junk blob must be refused.
const message = () => new TextDecoder().decode(
  new Uint8Array(w.memory.buffer, w.nes_message_ptr(), w.nes_message_len()));
const snapshot = () => new Uint8Array(w.memory.buffer, w.nes_state_ptr(), w.nes_state_len()).slice();
const upload = (data) => {
  const ptr = w.nes_state_buffer(data.length);
  new Uint8Array(w.memory.buffer, ptr, data.length).set(data);
  return w.nes_load_state();
};
if (w.nes_save_state() !== 0) {
  console.error('save state failed');
  process.exit(1);
} else {
  const saved = snapshot();
  for (let i = 0; i < 30; i++) w.nes_run_frame();
  const t1 = performance.now();
  if (upload(saved) !== 0) {
    console.error('load state failed:', message());
    process.exit(1);
  }
  const loadMs = performance.now() - t1;
  w.nes_save_state();
  const again = snapshot();
  if (Buffer.compare(Buffer.from(saved), Buffer.from(again)) !== 0) {
    console.error('a loaded state does not snapshot back to itself');
    process.exit(1);
  }
  if (upload(new TextEncoder().encode('junk')) !== 1) {
    console.error('a junk state was accepted');
    process.exit(1);
  }
  console.log(`save state: ${saved.length} bytes, loads in ${loadMs.toFixed(2)} ms, junk refused (${message()})`);
}

// Battery save as web/main.js handles it: copy it out when dirty, upload
// it back; a junk save must be refused. One wall clock time for both
// sides, so a clock footer reads back the same.
const batteryLen = w.nes_battery_len();
const now = Math.floor(Date.now() / 1000);
if (batteryLen === 0) {
  console.log('battery save: none');
} else {
  const dirty = w.nes_battery_dirty();
  const clock = w.nes_battery_clock();
  const savePtr = w.nes_battery_ptr(now);
  const save = new Uint8Array(w.memory.buffer, savePtr, batteryLen).slice();
  w.nes_battery_clear_dirty();
  const used = save.filter((b) => b !== 0xff && b !== 0).length;
  const ptr = w.nes_state_buffer(save.length);
  new Uint8Array(w.memory.buffer, ptr, save.length).set(save);
  if (w.nes_load_battery(now) !== 0) {
    console.error('battery save does not load back:', message());
    process.exit(1);
  }
  const backPtr = w.nes_battery_ptr(now);
  const back = new Uint8Array(w.memory.buffer, backPtr, w.nes_battery_len());
  if (Buffer.compare(Buffer.from(save), Buffer.from(back)) !== 0) {
    console.error('a loaded battery save reads back different');
    process.exit(1);
  }
  const junk = w.nes_state_buffer(3);
  new Uint8Array(w.memory.buffer, junk, 3).set([1, 2, 3]);
  if (w.nes_load_battery(now) !== 1) {
    console.error('a junk battery save was accepted');
    process.exit(1);
  }
  const footer = clock ? ' (with a 48-byte clock footer)' : '';
  console.log(`battery save: ${batteryLen} bytes${footer}, ${dirty ? 'written' : 'untouched'} by the game, ${used} bytes in use, junk refused (${message()})`);
}
