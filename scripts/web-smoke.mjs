// Headless check of the browser build without a browser: loads nes.wasm
// the way web/main.js does, runs a ROM and prints timing, audio and frame
// statistics.
//
//   node scripts/web-smoke.mjs target/web/nes.wasm <rom> [frames]
//
// The machine comes from the extension as in web/main.js (.gb/.gbc Game
// Boy, .sfc/.smc SNES, anything else NES).
//
// Presses Start for frames 120-129. Fails (exit 1) when the module imports
// anything, the ROM does not load or a frame reports an error.
import { readFileSync } from 'node:fs';
import { createHash } from 'node:crypto';

const [wasmPath, romPath, framesArg = '300'] = process.argv.slice(2);
if (!wasmPath || !romPath) {
  console.error('usage: node scripts/web-smoke.mjs <nes.wasm> <rom> [frames]');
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
const rom = readFileSync(romPath);
// Get the pointer first: allocating may grow (and detach) memory.buffer.
const romPtr = w.nes_rom_buffer(rom.length);
new Uint8Array(w.memory.buffer, romPtr, rom.length).set(rom);
const systems = { gb: 1, gbc: 2, sfc: 3, smc: 3 };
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
