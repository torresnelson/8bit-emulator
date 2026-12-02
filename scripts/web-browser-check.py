'''Drives the built browser frontend in headless Chromium (Playwright).

    python3 scripts/web-browser-check.py <site-dir> <rom.nes> <out-dir>

Serves <site-dir> on 127.0.0.1 and first checks the home screen install
metadata (manifest fields, every icon served at its stated PNG size, the
apple-touch-icon). Then for each viewport in VIEWPORTS
(desktop, phone landscape and portrait): loads the ROM through the LOAD ROM
file input, presses Start on the keyboard, saves a screenshot to
<out-dir>/<viewport>.png and checks that the on-screen A button registers
a pointer press. Layout checks: every control is fully inside the viewport
and does not overlap the canvas, and on landscape phones the canvas is at
least MIN_LANDSCAPE_RATIO of the viewport height. The NES hides the X/Y
and L/R buttons and shows a 256:240 picture. Prints the canvas height
ratio per viewport. PREVIEWS then force other machines' layouts on the
running page (picture aspect and the X/Y, L/R buttons, as main.js would
set them) at every viewport and repeat the layout checks with a
screenshot each. Every layout check also fails when two controls (or
their labels) overlap or a decoration (DECORATIONS, the speaker slots)
covers a control or its label (OVERLAPS_JS); each prints where the
speaker grille is drawn (in the corner or below A/B), at most one is,
and GRILLE_SHOWN (the landscape GBA and every portrait layout) must
show one; a broken .sfc file must show the core's load error. Real Game Boy, SNES and GBA
runs use ROM_RUNS from the shared testdata when present (skipped
otherwise): the machine's canvas size, its buttons only, a screenshot
each. With BATTERY_ROM fetched, the GBA battery save is checked
(check_battery): the game's save reaches IndexedDB, an imported .sav
replaces it and survives a page reload (EXPORT .SAV gives it back).
check_gb_battery does the same for a Game Boy battery cartridge built in
code (gb_battery_rom, no testdata needed): its RAM reaches IndexedDB and
is restored after a GB (DMG) GAMES restart and a page reload.
check_gb_clock runs that cartridge as MBC3+TIMER+RAM+BATTERY: the save
ends with a 48-byte clock footer stamped with the wall clock, hiding the
page stores a newer stamp, a reload restores it, an imported .sav with
a 44-byte footer sets the clock, a wrong size is refused and EXPORT
.SAV gives the RAM and the footer, and the clock keeps time while the
page stops running frames: an hour hidden (Date.now moved on) and ten
minutes in the STATE menu show up in the next save, and 25 hides of
0.4 s add 10 s. Then
checks save states (STATE_VIEWPORTS): the STATE menu opens over the
picture with 9 empty slots (screenshot <out-dir>/state-<viewport>.png),
SAVE stores slot 1 (its row shows the save time), F4 loads it, F3 opens
the menu where ArrowDown and Enter select the empty slot 2, key 5 and F2
save slot 5 (screenshot state-<viewport>-saved.png, slot 5
highlighted; the SLOT 5 SAVED toast, moved over the info line when the
menu opens, must cover no menu control, and the info line names the
zone of the slot times: SLOT 5 - TIMES UTC-3); on the first viewport DELETE (two taps) empties slot 5,
ArrowDown wraps 9 -> 1, EXPORT downloads a .state file that
IMPORT loads back, and a junk file shows the load error; with
STATE_OTHER_ROM fetched, that game saves and loads its own state (a second
record) and refuses the exported NES state. With DMG_MODE_ROM fetched,
check_dmg_mode sets GB (DMG) GAMES (persisted), runs the game in colour
and refuses its colour state after switching to DMG. check_cpu_revision
sets 2A03 CPU to late (persisted across a reload, screenshot
cpu-revision-setting.png) and switches a running NES game back to early
(its toast). Then repeats the
desktop run in dark mode, once with a
dark color scheme preference and once with Chrome's auto dark theme forced
on (DARK_MODES), and checks that the shell is still painted in the light
plastic color (the page opts out with `color-scheme: only light`).
Exits 1 on any problem, page error or console error.
Run it through scripts/web-check.sh, which provides Playwright and its
browsers from nixpkgs.
'''

import base64
import functools
import http.server
import json
import re
import shutil
import sys
import tempfile
import threading
import time
from pathlib import Path
from typing import NamedTuple
from urllib.parse import urljoin

from playwright.sync_api import FloatRect, Page, Playwright, sync_playwright


class Viewport(NamedTuple):
    width: int
    height: int
    # Touch device: hover none, coarse pointer, mobile viewport meta.
    mobile: bool
    # Minimum canvas height / viewport height, 0 for no check.
    min_ratio: float


MIN_LANDSCAPE_RATIO = 0.85
VIEWPORTS: dict[str, Viewport] = {
    'desktop': Viewport(1280, 720, False, 0),
    'phone': Viewport(915, 412, True, MIN_LANDSCAPE_RATIO),
    'phone-844x390': Viewport(844, 390, True, MIN_LANDSCAPE_RATIO),
    'phone-short': Viewport(740, 360, True, MIN_LANDSCAPE_RATIO),
    'portrait': Viewport(390, 844, True, 0),
    'portrait-tall': Viewport(412, 915, True, 0),
    'portrait-short': Viewport(360, 640, True, 0),
    # Narrow phones: iPhone SE (1st gen), Galaxy Fold folded, a width
    # where the portrait grille has four slots, and a tiny window where
    # SELECT and START have shrunk to keep room for it (web/style.css).
    'portrait-narrow': Viewport(320, 568, True, 0),
    'portrait-fold': Viewport(280, 653, True, 0),
    'portrait-min': Viewport(232, 520, True, 0),
    'portrait-tiny': Viewport(180, 400, True, 0),
}
# Every on-screen control; each must be visible, inside the viewport and
# clear of the canvas.
CONTROLS: dict[str, str] = {
    'd-pad': '#dpad',
    'A': '.btn.a',
    'B': '.btn.b',
    'Select': '.btn.select',
    'Start': '.btn.start',
    'LOAD ROM': '.cart-slot',
    'fullscreen': '#fullscreen',
    'STATE': '#state-open',
}
# Controls only some machines have (shown by .has-xy / .has-lr).
EXTRA_CONTROLS: dict[str, str] = {
    'X': '.btn.x',
    'Y': '.btn.y',
    'L': '.btn.shoulder.l',
    'R': '.btn.shoulder.r',
}


class Preview(NamedTuple):
    viewport: str
    # Picture size in pixels (sets the canvas aspect).
    width: int
    height: int
    # Console classes main.js sets from the machine's buttons.
    classes: tuple[str, ...]


# Every other machine's shape (picture size and console classes), each
# forced at every viewport as <machine>-<viewport>.
MACHINES: dict[str, tuple[int, int, tuple[str, ...]]] = {
    'snes': (256, 224, ('has-xy', 'has-lr')),
    'gb': (160, 144, ()),
    'gba': (240, 160, ('has-lr',)),
}
PREVIEWS: dict[str, Preview] = {
    f'{machine}-{view}': Preview(view, w, h, classes)
    for machine, (w, h, classes) in MACHINES.items()
    for view in VIEWPORTS
}
# Decorations drawn on the shell; none may cover a control or its label.
DECORATIONS: dict[str, str] = {
    'speaker grille': '.speaker i',
    'speaker grille below A/B': '.speaker-low i',
}
# Where each grille sits, for the printout (GRILLE_JS).
GRILLES: dict[str, str] = {
    'corner': '.speaker',
    'below A/B': '.speaker-low',
}
# Previews and ROM runs (screenshot names) that must show a speaker
# grille: the wide 3:2 GBA picture leaves the corner beside START too
# narrow at some sizes, and the grille then moves below A/B. Every
# portrait layout has it in the lower right corner beside START, down
# to the narrow ones (four smaller slots under 247px wide, beside a
# narrower START down to portrait-tiny).
PORTRAITS: tuple[str, ...] = tuple(v for v in VIEWPORTS if v.startswith('portrait'))
GRILLE_SHOWN: frozenset[str] = frozenset({
    'gba-desktop', 'gba-phone', 'gba-phone-844x390', 'gba-phone-short',
    'gba-hello', 'gba-hello-desktop',
    *PORTRAITS,
    *(f'{machine}-{view}' for machine in MACHINES for view in PORTRAITS),
    'gb-dmg-acid2-portrait', 'snes-mode7-portrait', 'gba-hello-portrait',
})
# Placement and slot width in pixels of each grille that is drawn.
GRILLE_JS = '''(grilles) => Object.entries(grilles).flatMap(([name, sel]) => {
  const slot = document.querySelector(`${sel} i`);
  // A hidden (display: none) slot still computes a width; it has no boxes.
  const w = slot && slot.getClientRects().length ? parseFloat(getComputedStyle(slot).width) : 0;
  return w > 0 ? [[name, w]] : [];
})'''
# Shapes of the shown controls and decorations in viewport pixels: a
# control is its box plus its label boxes (a label may stick out of its
# button, a shrunk button may not hold its label), or a circle for the
# round face buttons; a speaker slot is a capsule along its rotated
# axis (points and a radius). Returns the pairs that touch: controls
# with each other and decorations with controls.
OVERLAPS_JS = '''([controls, decorations]) => {
  const rect = (r) => ({x0: r.left, y0: r.top, x1: r.right, y1: r.bottom});
  const shown = (el) => { const r = el.getBoundingClientRect(); return r.width > 0 && r.height > 0; };
  const parts = [];
  for (const [name, sel] of Object.entries(controls)) {
    const el = document.querySelector(sel);
    if (!el || !shown(el)) continue;
    const shapes = [];
    if (el.matches('.btn.round')) {
      const r = el.getBoundingClientRect();
      shapes.push({circles: [[(r.left + r.right) / 2, (r.top + r.bottom) / 2]], r: el.offsetWidth / 2});
    } else {
      shapes.push(rect(el.getBoundingClientRect()));
    }
    for (const label of el.querySelectorAll(':scope > span')) {
      if (shown(label)) shapes.push(rect(label.getBoundingClientRect()));
    }
    parts.push({name, shapes});
  }
  const decos = [];
  for (const [name, sel] of Object.entries(decorations)) {
    const shapes = [];
    for (const el of document.querySelectorAll(sel)) {
      if (!shown(el)) continue;
      const r = el.getBoundingClientRect();
      const cx = (r.left + r.right) / 2, cy = (r.top + r.bottom) / 2;
      const m = new DOMMatrix(getComputedStyle(el.parentElement).transform);
      const half = Math.max(0, el.offsetHeight - el.offsetWidth) / 2;
      const dx = m.c * half, dy = m.d * half;
      const circles = [];
      for (let k = -8; k <= 8; k++) circles.push([cx + dx * k / 8, cy + dy * k / 8]);
      shapes.push({circles, r: el.offsetWidth / 2});
    }
    decos.push({name, shapes});
  }
  const rectRect = (a, b) => a.x0 < b.x1 && b.x0 < a.x1 && a.y0 < b.y1 && b.y0 < a.y1;
  const circleRect = ([x, y], r, b) => {
    const px = Math.min(Math.max(x, b.x0), b.x1), py = Math.min(Math.max(y, b.y0), b.y1);
    return (px - x) ** 2 + (py - y) ** 2 < r * r;
  };
  const touch = (a, b) => {
    if (a.circles && b.circles) {
      return a.circles.some(([ax, ay]) => b.circles.some(([bx, by]) =>
        (ax - bx) ** 2 + (ay - by) ** 2 < (a.r + b.r) ** 2));
    }
    if (a.circles) return a.circles.some((c) => circleRect(c, a.r, b));
    if (b.circles) return b.circles.some((c) => circleRect(c, b.r, a));
    return rectRect(a, b);
  };
  const hit = (p, q) => p.shapes.some((a) => q.shapes.some((b) => touch(a, b)));
  const found = [];
  for (let i = 0; i < parts.length; i++) {
    for (let j = i + 1; j < parts.length; j++) {
      if (hit(parts[i], parts[j])) found.push(`${parts[i].name} overlaps ${parts[j].name}`);
    }
    for (const d of decos) {
      if (hit(d, parts[i])) found.push(`${d.name} covers ${parts[i].name}`);
    }
  }
  return found;
}'''
# Viewports for the save state run; the first one runs every step, the
# others only check the open menu's layout.
STATE_VIEWPORTS = ('desktop', 'phone-short', 'portrait')
# Controls inside the open state menu; each must be inside the canvas.
STATE_CONTROLS: dict[str, str] = {
    'SAVE': '#state-save',
    'LOAD': '#state-load',
    'DELETE': '#state-delete',
    'EXPORT': '#state-export',
    'IMPORT': '.state-action:has(#state-input)',
    'BACK': '#state-close',
    'slot 1': '.state-slot:nth-child(1)',
    'slot 9': '.state-slot:nth-child(9)',
    'GB (DMG) GAMES': '#dmg-mode',
    '2A03 CPU': '#cpu-revision',
}
# Number of save slots per game in the STATE menu.
STATE_SLOTS = 9
# Another machine's ROM for the save state run (skipped when missing).
STATE_OTHER_ROM = 'testdata/snes-peterlemon/HelloWorld/HelloWorld.sfc'
# Number of records in the page's save state database.
STATE_COUNT_JS = '''() => new Promise((resolve, reject) => {
  const req = indexedDB.open('retrobox-states');
  req.onsuccess = () => {
    const db = req.result;
    const count = db.transaction('states').objectStore('states').count();
    count.onsuccess = () => { db.close(); resolve(count.result); };
    count.onerror = () => reject(count.error);
  };
  req.onerror = () => reject(req.error);
})'''
# Broken files: (name, expected part of the core's load error).
UNSUPPORTED = [('test.sfc', 'too small for a SNES header')]


class RomRun(NamedTuple):
    # ROM under the repo's testdata/ (scripts/fetch-gb-testdata.sh acid2,
    # scripts/fetch-snes-testdata.sh).
    path: str
    viewport: str
    # Expected canvas size in pixels.
    width: int
    height: int
    # EXTRA_CONTROLS the machine shows.
    extras: tuple[str, ...]
    # Shown size that sets the canvas aspect when it differs from the
    # pixels (SNES hi-res 512 wide, interlace 448 lines).
    display: tuple[int, int] | None = None


SNES_EXTRAS = ('X', 'Y', 'L', 'R')
ROM_RUNS: dict[str, RomRun] = {
    'gb-dmg-acid2': RomRun('testdata/acid2/dmg-acid2.gb', 'phone', 160, 144, ()),
    'gb-dmg-acid2-portrait': RomRun('testdata/acid2/dmg-acid2.gb', 'portrait', 160, 144, ()),
    'gbc-cgb-acid2': RomRun('testdata/acid2/cgb-acid2.gbc', 'desktop', 160, 144, ()),
    'snes-helloworld': RomRun('testdata/snes-peterlemon/HelloWorld/HelloWorld.sfc',
                              'phone', 256, 224, SNES_EXTRAS),
    'snes-mode7-portrait': RomRun(
        'testdata/snes-peterlemon/PPU/Mode7/RotZoom/RotZoom.sfc',
        'portrait', 256, 224, SNES_EXTRAS),
    'snes-mode7-perspective': RomRun(
        'testdata/snes-peterlemon/PPU/Mode7/Perspective/Perspective.sfc',
        'desktop', 256, 224, SNES_EXTRAS),
    # Hi-res and interlaced frames keep every pixel at the 256:224 aspect.
    'snes-hires-pseudo': RomRun(
        'testdata/snes-peterlemon/PPU/HDMA/HiColor64PerTileRowPseudoHiRes/'
        'HiColor64PerTileRowPseudoHiRes.sfc',
        'desktop', 512, 224, SNES_EXTRAS, (256, 224)),
    'snes-interlace-moogle': RomRun(
        'testdata/snes-peterlemon/PPU/Interlace/InterlaceMoogle/InterlaceMoogle.sfc',
        'phone', 512, 448, SNES_EXTRAS, (256, 224)),
    # scripts/fetch-gba-testdata.sh: 240x160 at 3:2, L and R shown.
    'gba-hello': RomRun('testdata/gba-tests/ppu/hello.gba', 'phone-844x390', 240, 160, ('L', 'R')),
    'gba-hello-portrait': RomRun('testdata/gba-tests/ppu/hello.gba', 'portrait', 240, 160,
                                 ('L', 'R')),
    'gba-hello-desktop': RomRun('testdata/gba-tests/ppu/hello.gba', 'desktop', 240, 160,
                                ('L', 'R')),
}
# A DMG-only Game Boy ROM for the GB (DMG) GAMES setting check
# (check_dmg_mode), and the setting's localStorage key in main.js.
DMG_MODE_ROM = 'testdata/acid2/dmg-acid2.gb'
DMG_MODE_KEY = 'retrobox.dmgMode'
# The 2A03 CPU setting's localStorage key in main.js.
CPU_REVISION_KEY = 'retrobox.cpuRevision'
# Distinct colours on the canvas: the DMG run shows at most 4 shades.
CANVAS_COLORS_JS = '''() => {
  const c = document.getElementById('screen');
  const px = c.getContext('2d').getImageData(0, 0, c.width, c.height).data;
  const seen = new Set();
  for (let i = 0; i < px.length; i += 4) seen.add((px[i] << 16) | (px[i + 1] << 8) | px[i + 2]);
  return seen.size;
}'''
# A GBA test that writes its 32 KiB SRAM, for the battery save check.
BATTERY_ROM = 'testdata/gba-tests/save/sram.gba'
# The page's battery save database (one record per game).
SAVE_RECORD_JS = '''() => new Promise((resolve, reject) => {
  const req = indexedDB.open('retrobox-saves');
  req.onsuccess = () => {
    const db = req.result;
    const all = db.transaction('saves').objectStore('saves').getAll();
    all.onsuccess = () => {
      db.close();
      resolve(all.result.map((r) => [r.name, Array.from(r.data)]));
    };
    all.onerror = () => reject(all.error);
  };
  req.onerror = () => reject(req.error);
})'''


class DarkMode(NamedTuple):
    # Extra Chromium flags for this run.
    args: list[str]
    # Playwright browser channel: None for the headless shell, 'chromium'
    # for the full browser in headless mode.
    channel: str | None
    # Emulated prefers-color-scheme.
    scheme: str


# Android and desktop Chrome darken light pages on their own when the
# user prefers dark (the auto dark theme, chrome://flags/#enable-force-dark).
# WebContentsForceDark is that switch; only the full browser applies it,
# the headless shell ignores it.
DARK_MODES: dict[str, DarkMode] = {
    'dark-preference': DarkMode([], None, 'dark'),
    'force-dark': DarkMode(['--enable-features=WebContentsForceDark'], 'chromium', 'dark'),
}
# A white page without opt-out: proves the auto dark theme is active.
FORCE_DARK_PROBE = '<body style="margin:0;background:#fff"></body>'
# Mean luma of the left column (plastic around the d-pad) still counted
# as the light shell: about 176 when undarkened, 146 or lower darkened.
MIN_SHELL_LUMA = 165
# Darkest pixel of the navy A label (#2d2f86, luma about 56): above this
# the printed labels were inverted to a light color.
MAX_INK_LUMA = 110
# Mean and minimum luma of a PNG (base64), decoded by the page itself.
LUMA_JS = '''async (data) => {
  const img = new Image();
  img.src = 'data:image/png;base64,' + data;
  await img.decode();
  const canvas = document.createElement('canvas');
  canvas.width = img.width;
  canvas.height = img.height;
  const g = canvas.getContext('2d');
  g.drawImage(img, 0, 0);
  const px = g.getImageData(0, 0, img.width, img.height).data;
  let sum = 0, low = 255;
  for (let i = 0; i < px.length; i += 4) {
    const luma = 0.299 * px[i] + 0.587 * px[i + 1] + 0.114 * px[i + 2];
    sum += luma;
    low = Math.min(low, luma);
  }
  return [Math.round(sum / (px.length / 4)), Math.round(low)];
}'''


class QuietHandler(http.server.SimpleHTTPRequestHandler):
    def log_message(self, format: str, *args: object) -> None:  # noqa: A002
        pass


def serve(site: Path) -> http.server.ThreadingHTTPServer:
    handler = functools.partial(QuietHandler, directory=str(site))
    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


def inside(box: FloatRect, width: int, height: int) -> bool:
    return (box['x'] >= 0 and box['y'] >= 0
            and box['x'] + box['width'] <= width
            and box['y'] + box['height'] <= height)


def overlaps(a: FloatRect, b: FloatRect) -> bool:
    return (a['x'] < b['x'] + b['width'] and b['x'] < a['x'] + a['width']
            and a['y'] < b['y'] + b['height'] and b['y'] < a['y'] + a['height'])


def check_layout(page: Page, view: Viewport, picture: tuple[int, int],
                 extras: dict[str, str]) -> tuple[float, list[str]]:
    '''Returns the canvas height ratio and the layout problems.

    `picture` is the machine's width and height, which the canvas aspect
    must match; `extras` are the EXTRA_CONTROLS that must be shown (the
    others must be hidden).
    '''
    problems: list[str] = []
    canvas = page.locator('#screen').bounding_box()
    if canvas is None:
        return 0.0, ['canvas is not rendered']
    ratio = canvas['height'] / view.height
    if ratio < view.min_ratio:
        problems.append(f'canvas is {ratio:.0%} of the viewport height, want >= {view.min_ratio:.0%}')
    if not inside(canvas, view.width, view.height):
        problems.append(f'canvas {canvas} is not inside the viewport')
    aspect, want = canvas['width'] / canvas['height'], picture[0] / picture[1]
    if abs(aspect / want - 1) > 0.01:
        problems.append(f'canvas aspect {aspect:.3f}, want {want:.3f} ({picture[0]}x{picture[1]})')
    for name, selector in {**CONTROLS, **extras}.items():
        box = page.locator(selector).bounding_box()
        if box is None:
            problems.append(f'{name} is not visible')
        elif not inside(box, view.width, view.height):
            problems.append(f'{name} {box} is not inside the viewport')
        elif overlaps(box, canvas):
            problems.append(f'{name} {box} overlaps the canvas')
    for name, selector in EXTRA_CONTROLS.items():
        if name not in extras and page.locator(selector).is_visible():
            problems.append(f'{name} is visible but the machine has no {name}')
    # No two controls (or their labels) touch; no decoration covers one.
    problems += page.evaluate(OVERLAPS_JS, [{**CONTROLS, **extras}, DECORATIONS])
    # Shoulders sit above the d-pad and the face buttons, not on them.
    for shoulder, below in (('L', '#dpad'), ('R', '.ab')):
        if shoulder in extras:
            a = page.locator(EXTRA_CONTROLS[shoulder]).bounding_box()
            b = page.locator(below).bounding_box()
            if a and b and overlaps(a, b):
                problems.append(f'{shoulder} {a} overlaps {below} {b}')
    return ratio, problems


def png_size(data: bytes) -> tuple[int, int] | None:
    '''Width and height from a PNG header, or None if it is not a PNG.'''
    if data[:8] != b'\x89PNG\r\n\x1a\n' or data[12:16] != b'IHDR':
        return None
    return int.from_bytes(data[16:20], 'big'), int.from_bytes(data[20:24], 'big')


def painted_luma(page: Page, selector: str) -> tuple[int, int]:
    '''Mean and minimum luma (0-255) of the pixels painted for an element.

    Taken from a screenshot because Chrome's auto dark theme recolors at
    paint time; getComputedStyle still reports the authored colors. The
    page decodes the PNG itself, so no image library is needed.
    '''
    box = page.locator(selector).first.bounding_box()
    if box is None:
        raise ValueError(f'{selector} is not rendered')
    png = base64.b64encode(page.screenshot(clip=box)).decode()
    mean, low = page.evaluate(LUMA_JS, png)
    return mean, low


def check_force_dark_active(page: Page) -> list[str]:
    '''The browser darkens a plain white page, so the run is meaningful.'''
    page.set_content(FORCE_DARK_PROBE)
    mean, _ = painted_luma(page, 'body')
    if mean > 128:
        return [f'auto dark theme is not active (white probe page has luma {mean})']
    return []


def check_dark_mode(p: Playwright, name: str, mode: DarkMode, url: str, rom: Path,
                    shot: Path) -> list[str]:
    '''Loads the page in dark mode and checks the shell keeps its colors.'''
    browser = p.chromium.launch(
        channel=mode.channel,
        args=['--autoplay-policy=no-user-gesture-required', *mode.args])
    try:
        view = VIEWPORTS['desktop']
        page = browser.new_page(
            viewport={'width': view.width, 'height': view.height},
            color_scheme=mode.scheme,
        )
        problems: list[str] = []
        if mode.args:
            problems += check_force_dark_active(page)
        print(f'{name}: {view.width}x{view.height}, screenshot {shot}')
        problems += check_viewport(page, view, url, rom, shot)
        shell, _ = painted_luma(page, 'section.left')
        _, ink = painted_luma(page, '.btn.a span')
        print(f'  shell luma {shell}, A label ink luma {ink}')
        if shell < MIN_SHELL_LUMA:
            problems.append(f'shell is dark (luma {shell}), want >= {MIN_SHELL_LUMA}')
        if ink > MAX_INK_LUMA:
            problems.append(f'labels are inverted (A ink luma {ink}), want <= {MAX_INK_LUMA}')
        scheme = page.evaluate('getComputedStyle(document.documentElement).colorScheme')
        # Chromium serializes `only light` as 'light only'.
        if sorted(scheme.split()) != ['light', 'only']:
            problems.append(f"root color-scheme is {scheme!r}, want 'only light'")
        return problems
    finally:
        browser.close()


def check_manifest(page: Page, url: str) -> list[str]:
    '''Checks the home screen install metadata the page links to.'''
    problems: list[str] = []
    page.goto(url)
    href = page.locator('link[rel=manifest]').get_attribute('href')
    if not href:
        return ['no <link rel=manifest>']
    manifest_url = urljoin(url, href)
    response = page.request.get(manifest_url)
    if not response.ok:
        return [f'manifest {manifest_url}: HTTP {response.status}']
    manifest = json.loads(response.text())
    for key in ('name', 'short_name', 'start_url', 'display', 'icons'):
        if not manifest.get(key):
            problems.append(f'manifest has no {key}')
    icons = manifest.get('icons', [])
    png_sizes = {i['sizes'] for i in icons if i.get('type') == 'image/png'}
    for size in ('192x192', '512x512'):
        if size not in png_sizes:
            problems.append(f'manifest has no {size} PNG icon')
    if not any('maskable' in i.get('purpose', '') for i in icons):
        problems.append('manifest has no maskable icon')
    apple = page.locator('link[rel=apple-touch-icon]').get_attribute('href')
    checks = [(i['src'], i.get('sizes', 'any')) for i in icons]
    checks.append((apple or 'missing-apple-touch-icon', '180x180'))
    for src, sizes in checks:
        icon = page.request.get(urljoin(manifest_url, src))
        if not icon.ok:
            problems.append(f'icon {src}: HTTP {icon.status}')
            continue
        if src.endswith('.png'):
            size = png_size(icon.body())
            if size is None or f'{size[0]}x{size[1]}' != sizes:
                problems.append(f'icon {src}: size {size}, manifest says {sizes}')
    names = ', '.join(sorted({src for src, _ in checks}))
    print(f'manifest: display {manifest.get("display")}, icons {names}')
    return problems


def watch_errors(page: Page, problems: list[str]) -> None:
    page.on('pageerror', lambda e: problems.append(f'page error: {e}'))
    page.on('console', lambda m: problems.append(f'console: {m.text}') if m.type == 'error' else None)


def start_game(page: Page, url: str, rom: Path) -> None:
    '''Loads the ROM through LOAD ROM and presses Start on the keyboard.'''
    page.goto(url)
    page.set_input_files('#rom-input', str(rom))
    page.wait_for_selector('.screen.running', timeout=10_000)
    page.wait_for_timeout(3000)
    page.keyboard.down('Enter')
    page.wait_for_timeout(200)
    page.keyboard.up('Enter')
    page.wait_for_timeout(2500)


def check_grille(page: Page, name: str) -> list[str]:
    '''Prints where the speaker grille is drawn; GRILLE_SHOWN must have one.

    Its overlap with the controls is checked by check_layout.
    '''
    shown = page.evaluate(GRILLE_JS, GRILLES)
    where = ', '.join(f'{place} (slots {width:.1f}px wide)' for place, width in shown)
    print(f'  speaker grille: {where or "hidden"}')
    if len(shown) > 1:
        return [f'two speaker grilles are drawn: {where}']
    if name in GRILLE_SHOWN and not shown:
        return ['speaker grille is hidden']
    return []


def check_press(page: Page, selector: str, name: str) -> list[str]:
    '''The on-screen button registers a pointer press.'''
    button = page.locator(selector)
    button.dispatch_event('pointerdown', {'pointerId': 7})
    pressed = 'pressed' in (button.get_attribute('class') or '')
    button.dispatch_event('pointerup', {'pointerId': 7})
    return [] if pressed else [f'on-screen {name} did not register a press']


def check_viewport(page: Page, view: Viewport, url: str, rom: Path, shot: Path) -> list[str]:
    problems: list[str] = []
    watch_errors(page, problems)
    start_game(page, url, rom)
    page.screenshot(path=str(shot))
    ratio, layout = check_layout(page, view, (256, 240), {})
    problems += layout
    print(f'  canvas height {ratio:.1%} of the viewport')
    problems += check_grille(page, shot.stem)
    problems += check_press(page, '.btn.a', 'A')
    return problems


def check_preview(page: Page, preview: Preview, url: str, rom: Path, shot: Path) -> list[str]:
    '''Forces another machine's layout on the running page and checks it.'''
    problems: list[str] = []
    watch_errors(page, problems)
    start_game(page, url, rom)
    page.evaluate('''([w, h, classes]) => {
      document.documentElement.style.setProperty('--ar-w', w);
      document.documentElement.style.setProperty('--ar-h', h);
      document.getElementById('console').classList.add(...classes);
    }''', [preview.width, preview.height, list(preview.classes)])
    page.wait_for_timeout(300)
    page.screenshot(path=str(shot))
    extras = {n: s for n, s in EXTRA_CONTROLS.items()
              if ('has-xy' in preview.classes and n in 'XY')
              or ('has-lr' in preview.classes and n in 'LR')}
    ratio, layout = check_layout(page, VIEWPORTS[preview.viewport],
                                 (preview.width, preview.height), extras)
    problems += layout
    print(f'  canvas height {ratio:.1%} of the viewport')
    problems += check_grille(page, shot.stem)
    for name, selector in extras.items():
        problems += check_press(page, selector, name)
    return problems


def check_rom_run(page: Page, run: RomRun, url: str, rom: Path, shot: Path) -> list[str]:
    '''Runs a Game Boy or SNES ROM: canvas size and that machine's buttons.'''
    problems: list[str] = []
    watch_errors(page, problems)
    page.goto(url)
    page.set_input_files('#rom-input', str(rom))
    page.wait_for_selector('.screen.running', timeout=10_000)
    page.wait_for_timeout(3000)
    page.screenshot(path=str(shot))
    size = page.evaluate('(c => [c.width, c.height])(document.getElementById("screen"))')
    if size != [run.width, run.height]:
        problems.append(f'canvas is {size[0]}x{size[1]} pixels, want {run.width}x{run.height}')
    extras = {name: EXTRA_CONTROLS[name] for name in run.extras}
    picture = run.display or (run.width, run.height)
    ratio, layout = check_layout(page, VIEWPORTS[run.viewport], picture, extras)
    problems += layout
    print(f'  canvas height {ratio:.1%} of the viewport')
    problems += check_grille(page, shot.stem)
    for name, selector in {'A': '.btn.a', **extras}.items():
        problems += check_press(page, selector, name)
    return problems


def wait_toast(page: Page, expected: str) -> list[str]:
    '''The status toast shows `expected` (a prefix) within a few seconds.'''
    try:
        page.wait_for_function(
            'text => (t => t.classList.contains("show") && t.textContent.startsWith(text))'
            '(document.getElementById("toast"))',
            arg=expected, timeout=5_000)
    except Exception:  # noqa: BLE001
        return [f'toast {page.locator("#toast").text_content()!r}, want {expected!r}...']
    print(f'  toast {page.locator("#toast").text_content()!r}')
    return []


TOAST_CLEAR_JS = '''() => {
  const toast = document.getElementById('toast');
  const box = (el) => { const r = el.getBoundingClientRect();
    return {x: r.x, y: r.y, width: r.width, height: r.height}; };
  const controls = [...document.querySelectorAll(
    '#state-menu button, #state-menu select, #state-menu label')]
    .filter((el) => el.offsetParent !== null)
    .map((el) => ({name: el.id || el.className || el.textContent, box: box(el)}));
  return {show: toast.classList.contains('show'), toast: box(toast), controls};
}'''


def check_toast_clear(page: Page, when: str) -> list[str]:
    '''The shown toast covers no visible control of the open STATE menu
    (slots, actions, the setting row and its select).'''
    found = page.evaluate(TOAST_CLEAR_JS)
    if not found['show']:
        return [f'{when}: no toast shown to check']
    hits = [c['name'] for c in found['controls'] if overlaps(found['toast'], c['box'])]
    print(f'  toast at {found["toast"]} clear of {len(found["controls"])} menu controls'
          if not hits else f'  toast overlaps {hits}')
    return [f'{when}: toast {found["toast"]} overlaps {name!r}' for name in hits]


def check_state_menu(page: Page, shot: Path) -> list[str]:
    '''Opens the STATE menu: every action is visible inside the canvas.'''
    problems: list[str] = []
    page.click('#state-open')
    page.wait_for_selector('#state-menu', state='visible', timeout=5_000)
    page.wait_for_timeout(300)
    page.screenshot(path=str(shot))
    canvas = page.locator('#screen').bounding_box()
    assert canvas is not None
    for name, selector in STATE_CONTROLS.items():
        box = page.locator(selector).bounding_box()
        if box is None:
            problems.append(f'state menu {name} is not visible')
            continue
        if not (box['x'] >= canvas['x'] - 1 and box['y'] >= canvas['y'] - 1
                and box['x'] + box['width'] <= canvas['x'] + canvas['width'] + 1
                and box['y'] + box['height'] <= canvas['y'] + canvas['height'] + 1):
            problems.append(f'state menu {name} {box} is not inside the canvas {canvas}')
    slots = page.locator('.state-slot').count()
    if slots != STATE_SLOTS:
        problems.append(f'state menu shows {slots} slots, want {STATE_SLOTS}')
    print(f'  state menu: {page.locator("#state-info").text_content()!r}')
    return problems


def check_slots(page: Page, selected: int, saved: set[int]) -> list[str]:
    '''The open menu highlights slot `selected` and lists `saved` as the
    only slots holding a state.'''
    problems: list[str] = []
    try:
        page.wait_for_function(
            'n => document.querySelectorAll(".state-slot:not(.empty)").length === n',
            arg=len(saved), timeout=5_000)
    except Exception:  # noqa: BLE001
        pass
    for i in range(1, STATE_SLOTS + 1):
        slot = page.locator(f'.state-slot:nth-child({i})')
        pressed = slot.get_attribute('aria-pressed') == 'true'
        empty = 'empty' in (slot.get_attribute('class') or '').split()
        if pressed != (i == selected):
            problems.append(f'slot {i} selected={pressed}, want {i == selected}')
        if empty == (i in saved):
            problems.append(f'slot {i} empty={empty}, want {i not in saved}')
    return problems


def check_save_states(page: Page, url: str, rom: Path, shot: Path,
                      full: bool, other: Path | None) -> list[str]:
    '''The menu layout empty and with saved slots (screenshots `shot` and
    `<shot>-saved`); with `full` also slot selection, delete, export and
    import. `other` is a ROM of another machine, or None.'''
    problems: list[str] = []
    watch_errors(page, problems)
    start_game(page, url, rom)
    problems += check_state_menu(page, shot)
    problems += check_slots(page, 1, set())
    page.click('#state-save')
    problems += wait_toast(page, 'SLOT 1 SAVED')
    if page.locator('#state-menu').is_visible():
        problems.append('state menu stays open after SAVE')
    count = page.evaluate(STATE_COUNT_JS)
    if count != 1:
        problems.append(f'{count} saved states in IndexedDB, want 1')
    page.wait_for_timeout(500)
    page.keyboard.press('F4')
    problems += wait_toast(page, 'SLOT 1 LOADED')
    page.keyboard.press('F3')
    if not page.locator('#state-menu').is_visible():
        problems.append('F3 does not open the slot menu')
    page.keyboard.press('ArrowDown')
    problems += check_slots(page, 2, {1})
    time = page.locator('.state-slot:nth-child(1) span').text_content() or ''
    if not re.fullmatch(r'\d{4}-\d\d-\d\d \d\d:\d\d', time):
        problems.append(f'slot 1 shows {time!r}, want its save time like 2026-12-01 14:05')
    page.keyboard.press('Enter')
    if page.locator('#state-menu').is_visible():
        problems.append('Enter does not close the slot menu')
    page.keyboard.press('F4')
    problems += wait_toast(page, 'SLOT 2 IS EMPTY')
    page.keyboard.press('F3')
    page.keyboard.press('5')
    page.keyboard.press('F3')
    if page.locator('#state-menu').is_visible():
        problems.append('F3 does not close the slot menu')
    page.keyboard.press('F2')
    problems += wait_toast(page, 'SLOT 5 SAVED')
    page.click('#state-open')
    problems += check_toast_clear(page, 'SLOT 5 SAVED, menu opened over it')
    info = page.locator('#state-info').text_content() or ''
    if not re.fullmatch(r'SLOT 5 - TIMES UTC([+-]\d{1,2}(:\d\d)?)?', info):
        problems.append(f'info line {info!r}, want SLOT 5 - TIMES UTC[+-H[:MM]]')
    problems += check_slots(page, 5, {1, 5})
    saved_shot = shot.with_name(f'{shot.stem}-saved.png')
    page.wait_for_timeout(300)
    page.screenshot(path=str(saved_shot))
    print(f'  saved slots: {page.locator("#state-info").text_content()!r}, screenshot {saved_shot}')
    if not full:
        return problems
    page.click('#state-delete')
    if page.locator('#state-delete').text_content() != 'SURE?':
        problems.append('DELETE does not ask for a second tap')
    page.click('#state-delete')
    problems += wait_toast(page, 'SLOT 5 DELETED')
    problems += check_slots(page, 5, {1})
    count = page.evaluate(STATE_COUNT_JS)
    if count != 1:
        problems.append(f'{count} saved states in IndexedDB after DELETE, want 1')
    page.click('.state-slot:nth-child(9)')
    page.keyboard.press('ArrowDown')
    problems += check_slots(page, 1, {1})
    page.keyboard.press('Escape')
    page.keyboard.press('F4')
    problems += wait_toast(page, 'SLOT 1 LOADED')
    page.click('#state-open')
    with page.expect_download() as info:
        page.click('#state-export')
    download = info.value
    problems += wait_toast(page, 'STATE EXPORTED')
    with tempfile.TemporaryDirectory() as tmp:
        state = Path(tmp) / download.suggested_filename
        download.save_as(state)
        print(f'  export {download.suggested_filename}, {state.stat().st_size} bytes')
        if download.suggested_filename != f'{rom.stem}.state' or state.stat().st_size == 0:
            problems.append(f'export gave {download.suggested_filename!r}, '
                            f'{state.stat().st_size} bytes')
        page.click('#state-open')
        page.set_input_files('#state-input', str(state))
        problems += wait_toast(page, 'STATE LOADED')
        page.click('#state-open')
        page.set_input_files('#state-input', {
            'name': 'junk.state', 'mimeType': 'application/octet-stream', 'buffer': b'junk'})
        problems += wait_toast(page, 'LOAD FAILED: ')
        if page.locator('#state-menu').is_visible():
            problems += check_toast_clear(page, 'LOAD FAILED')
        if not page.locator('.screen.running').count():
            problems.append('a failed load stopped the game')
        if other is None:
            print(f'  other machine: skipped, {STATE_OTHER_ROM} not fetched')
            return problems
        page.set_input_files('#rom-input', str(other))
        page.wait_for_selector('.screen.running', timeout=10_000)
        page.wait_for_timeout(1000)
        page.keyboard.press('F4')
        problems += wait_toast(page, 'SLOT 1 IS EMPTY')
        page.keyboard.press('F2')
        problems += wait_toast(page, 'SLOT 1 SAVED')
        page.keyboard.press('F4')
        problems += wait_toast(page, 'SLOT 1 LOADED')
        count = page.evaluate(STATE_COUNT_JS)
        if count != 2:
            problems.append(f'{count} saved states in IndexedDB, want 2 (one per game)')
        page.click('#state-open')
        page.set_input_files('#state-input', str(state))
        problems += wait_toast(page, 'LOAD FAILED: ')
        if not page.locator('.screen.running').count():
            problems.append('loading another machine\'s state stopped the game')
    return problems


def export_battery(page: Page) -> bytes | None:
    '''EXPORT .SAV from the state menu: the downloaded bytes.'''
    page.click('#state-open')
    with page.expect_download() as info:
        page.click('#save-export')
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / info.value.suggested_filename
        info.value.save_as(path)
        print(f'  export {info.value.suggested_filename}, {path.stat().st_size} bytes')
        return path.read_bytes() if path.name.endswith('.sav') else None


def check_battery(page: Page, url: str, rom: Path) -> list[str]:
    '''The GBA battery save: the game's writes reach IndexedDB, an
    imported .sav replaces them and is restored after a page reload.'''
    problems: list[str] = []
    watch_errors(page, problems)
    page.goto(url)
    page.set_input_files('#rom-input', str(rom))
    page.wait_for_selector('.screen.running', timeout=10_000)
    if 'has-battery' not in (page.locator('#console').get_attribute('class') or ''):
        problems.append('the console is not marked .has-battery')
    page.wait_for_timeout(2500)
    records = page.evaluate(SAVE_RECORD_JS)
    if len(records) != 1 or len(records[0][1]) != 0x8000:
        return problems + [f'{len(records)} battery saves stored, want one of 32768 bytes']
    written = bytes(records[0][1])
    used = sum(1 for b in written if b not in (0, 0xFF))
    print(f'  stored {records[0][0]!r}: {len(written)} bytes, {used} in use')
    if used == 0:
        problems.append('the stored battery save is blank')
    # A save with a marker where the test does not write.
    marked = written[:-4] + b'RBX!'
    page.click('#state-open')
    page.set_input_files('#state-input', {
        'name': 'test.sav', 'mimeType': 'application/octet-stream', 'buffer': marked})
    problems += wait_toast(page, 'SAVE FILE LOADED')
    page.click('#state-open')
    page.set_input_files('#state-input', {
        'name': 'junk.sav', 'mimeType': 'application/octet-stream', 'buffer': b'junk'})
    problems += wait_toast(page, 'SAVE FILE REJECTED: ')
    page.reload()
    page.set_input_files('#rom-input', str(rom))
    page.wait_for_selector('.screen.running', timeout=10_000)
    page.wait_for_timeout(1500)
    exported = export_battery(page)
    problems += wait_toast(page, 'SAVE FILE EXPORTED')
    if exported is None or exported[-4:] != b'RBX!':
        tail = None if exported is None else exported[-4:]
        problems.append(f'the imported save did not survive a reload (export ends {tail!r})')
    if len(page.evaluate(SAVE_RECORD_JS)) != 1:
        problems.append('a reload added a second battery save for the same game')
    return problems


def gb_battery_rom(cart: int = 0x03) -> bytes:
    '''A 32 KiB DMG-only MBC1+RAM+BATTERY cartridge (or `cart`, such as
    $10 MBC3+TIMER+RAM+BATTERY) with 8 KiB RAM that counts its boots in
    $A000 and writes "SAV" at $A001, then idles.'''
    rom = bytearray(0x8000)
    rom[0x100:0x104] = bytes([0x00, 0xC3, 0x50, 0x01])  # NOP; JP $0150
    rom[0x134:0x134 + 7] = b'RBXSAVE'
    rom[0x147] = cart
    rom[0x149] = 0x02  # 8 KiB
    code = bytes([
        0x3E, 0x0A, 0xEA, 0x00, 0x00,  # LD A,$0A; LD ($0000),A: RAM on
        0x21, 0x00, 0xA0, 0x34,  # LD HL,$A000; INC (HL)
        0x3E, ord('S'), 0xEA, 0x01, 0xA0,  # LD A,'S'; LD ($A001),A
        0x3E, ord('A'), 0xEA, 0x02, 0xA0,
        0x3E, ord('V'), 0xEA, 0x03, 0xA0,
        0x18, 0xFE,  # JR -2
    ])
    rom[0x150:0x150 + len(code)] = code
    checksum = 0
    for b in rom[0x134:0x14D]:
        checksum = (checksum - b - 1) & 0xFF
    rom[0x14D] = checksum
    return bytes(rom)


def wait_gb_save(page: Page, boots: int, size: int = 0x2000) -> list[str]:
    '''Waits for the one stored GB save to show `boots` boots.'''
    records: list = []
    for _ in range(30):
        records = page.evaluate(SAVE_RECORD_JS)
        if len(records) == 1 and records[0][1][:4] == [boots, *b'SAV']:
            print(f'  stored {records[0][0]!r}: {len(records[0][1])} bytes, {boots} boots')
            return [] if len(records[0][1]) == size else [f'the save is not {size} bytes']
        page.wait_for_timeout(200)
    found = [(name, data[:4]) for name, data in records]
    return [f'want one save starting with {boots} boots and SAV, found {found}']


def check_gb_battery(page: Page, url: str) -> list[str]:
    '''The Game Boy battery save: the game's RAM reaches IndexedDB, a
    GB (DMG) GAMES restart keeps it, and a page reload (now in colour
    mode, same ROM key) restores it before the game boots.'''
    problems: list[str] = []
    watch_errors(page, problems)
    rom = {'name': 'battery.gb', 'mimeType': 'application/octet-stream',
           'buffer': gb_battery_rom()}
    page.goto(url)
    page.set_input_files('#rom-input', rom)
    page.wait_for_selector('.screen.running', timeout=10_000)
    if 'has-battery' not in (page.locator('#console').get_attribute('class') or ''):
        problems.append('the console is not marked .has-battery')
    problems += wait_gb_save(page, 1)
    page.click('#state-open')
    page.select_option('#dmg-mode', 'cgb-left')
    problems += wait_toast(page, 'RESTARTED IN COLOR')
    page.click('#state-close')
    problems += wait_gb_save(page, 2)
    page.reload()
    page.set_input_files('#rom-input', rom)
    page.wait_for_selector('.screen.running', timeout=10_000)
    problems += wait_gb_save(page, 3)
    return problems


# Size of the MBC3 clock footer after the RAM in a .sav (the older form
# with a 32-bit time stamp is 44 bytes).
RTC_FOOTER = 48
# Hides the page as switching tabs would: visibilityState reads hidden
# and visibilitychange fires; then the real property shows through again.
HIDE_PAGE_JS = '''() => {
  Object.defineProperty(document, 'visibilityState', { value: 'hidden', configurable: true });
  document.dispatchEvent(new Event('visibilitychange'));
  delete document.visibilityState;
}'''
# Shows the page again: the real visibilityState (visible) and the event.
SHOW_PAGE_JS = "() => document.dispatchEvent(new Event('visibilitychange'))"
# Moves the page's wall clock (Date.now) on by `seconds`, as if that much
# time passed while it was hidden; `null` puts the real clock back.
SHIFT_CLOCK_JS = '''(seconds) => {
  const real = window.realNow ??= Date.now.bind(Date);
  window.clockShift = seconds === null ? 0 : (window.clockShift ?? 0) + seconds * 1000;
  Date.now = () => real() + window.clockShift;
}'''


def footer_clock(save: bytes | list[int]) -> tuple[int, int, int, int]:
    '''Seconds, minutes, hours and the time stamp of the 48-byte clock
    footer at the end of `save` (little-endian 32-bit registers S, M,
    H, DL, DH, the latched copy, then a 64-bit stamp).'''
    footer = bytes(save[-RTC_FOOTER:])
    word = [int.from_bytes(footer[i:i + 4], 'little') for i in range(0, 12, 4)]
    return word[0], word[1], word[2], int.from_bytes(footer[40:], 'little')


def stored_save(page: Page) -> bytes:
    '''The one stored battery save, or no bytes.'''
    records = page.evaluate(SAVE_RECORD_JS)
    return bytes(records[0][1]) if len(records) == 1 else b''


def check_gb_clock(page: Page, url: str) -> list[str]:
    '''The MBC3 clock in the Game Boy battery save: RAM plus a 48-byte
    footer stamped with the wall clock, written again when the page is
    hidden (the RAM unchanged), restored after a reload; IMPORT takes a
    44-byte footer and refuses a wrong size; EXPORT gives both parts.'''
    problems: list[str] = []
    watch_errors(page, problems)
    size = 0x2000 + RTC_FOOTER
    rom = {'name': 'clock.gb', 'mimeType': 'application/octet-stream',
           'buffer': gb_battery_rom(0x10)}
    page.goto(url)
    page.set_input_files('#rom-input', rom)
    page.wait_for_selector('.screen.running', timeout=10_000)
    found = wait_gb_save(page, 1, size)
    if found:
        return problems + found
    first = footer_clock(stored_save(page))[3]
    print(f'  footer stamp {first}, wall clock {time.time():.0f}')
    if abs(first - time.time()) > 60:
        problems.append(f'footer stamp {first} is not the wall clock')
    # Stamps are whole seconds: let one pass, then hide the page.
    page.wait_for_timeout(1500)
    page.evaluate(HIDE_PAGE_JS)
    later = first
    for _ in range(20):
        later = footer_clock(stored_save(page))[3]
        if later > first:
            break
        page.wait_for_timeout(100)
    print(f'  hidden: footer stamp {later}')
    if later <= first:
        problems.append('hiding the page did not store a newer clock stamp')
    page.reload()
    page.set_input_files('#rom-input', rom)
    page.wait_for_selector('.screen.running', timeout=10_000)
    problems += wait_gb_save(page, 2, size)
    # A .sav of another emulator: RAM (9 boots) and the 44-byte footer
    # with the clock at 0:05:00, stamped now.
    now = int(time.time())
    clock = [0, 5, 0, 0, 0] * 2
    footer44 = b''.join(v.to_bytes(4, 'little') for v in clock) + now.to_bytes(4, 'little')
    ram = bytes([9, *b'SAV']) + bytes(0x2000 - 4)
    page.click('#state-open')
    page.set_input_files('#state-input', {
        'name': 'clock.sav', 'mimeType': 'application/octet-stream', 'buffer': ram + footer44})
    problems += wait_toast(page, 'SAVE FILE LOADED')
    problems += wait_gb_save(page, 10, size)
    seconds, minutes, hours, stamp = footer_clock(stored_save(page))
    print(f'  imported 44-byte footer: clock {hours}:{minutes:02}:{seconds:02}, stamp {stamp}')
    if (hours, minutes) != (0, 5) or stamp < now:
        problems.append(f'imported clock reads {hours}:{minutes:02}:{seconds:02} stamped '
                        f'{stamp}, want 0:05:xx from {now}')
    page.click('#state-open')
    page.set_input_files('#state-input', {
        'name': 'junk.sav', 'mimeType': 'application/octet-stream', 'buffer': ram + bytes(10)})
    problems += wait_toast(page, 'SAVE FILE REJECTED: ')
    exported = export_battery(page)
    problems += wait_toast(page, 'SAVE FILE EXPORTED')
    if exported is None or len(exported) != size or footer_clock(exported)[1] != 5:
        length = None if exported is None else len(exported)
        problems.append(f'EXPORT .SAV gave {length} bytes, want {size} with the clock')
    problems += check_gb_clock_stops(page, now)
    return problems


def wait_clock_stamp(page: Page, after: int) -> tuple[int, int, int, int]:
    '''Hides the page (which stores the clock save) and shows it again,
    until the stored footer is stamped at `after` or later.'''
    clock = footer_clock(stored_save(page))
    for _ in range(20):
        page.evaluate(HIDE_PAGE_JS)
        page.evaluate(SHOW_PAGE_JS)
        clock = footer_clock(stored_save(page))
        if clock[3] >= after:
            break
        page.wait_for_timeout(100)
    return clock


def check_gb_clock_stops(page: Page, now: int) -> list[str]:
    '''The imported clock (0:05:00 at `now`) runs on while the page is
    hidden for an hour and the STATE menu is open for ten minutes: the
    page moves Date.now on in between, no frames run for it.'''
    problems: list[str] = []
    page.evaluate(HIDE_PAGE_JS)
    page.evaluate(SHIFT_CLOCK_JS, 3600)
    page.evaluate(SHOW_PAGE_JS)
    seconds, minutes, hours, stamp = wait_clock_stamp(page, now + 3600)
    print(f'  hidden an hour: clock {hours}:{minutes:02}:{seconds:02}, stamp {stamp}')
    if (hours, minutes) not in ((1, 5), (1, 6)) or stamp < now + 3600:
        problems.append(f'after an hour hidden the clock reads {hours}:{minutes:02}:{seconds:02}'
                        f' stamped {stamp}, want 1:05:xx from {now + 3600}')
    page.click('#state-open')
    page.wait_for_selector('#state-menu', state='visible', timeout=5_000)
    page.evaluate(SHIFT_CLOCK_JS, 600)
    page.click('#state-close')
    seconds, minutes, hours, stamp = wait_clock_stamp(page, now + 4200)
    print(f'  ten minutes in the menu: clock {hours}:{minutes:02}:{seconds:02}, stamp {stamp}')
    if (hours, minutes) not in ((1, 15), (1, 16)):
        problems.append(f'after ten minutes in the menu the clock reads '
                        f'{hours}:{minutes:02}:{seconds:02}, want 1:15:xx')
    problems += check_gb_clock_sub_second(page)
    page.evaluate(SHIFT_CLOCK_JS, None)
    return problems


def clock_offset(clock: tuple[int, int, int, int]) -> int:
    '''The clock (seconds, minutes, hours, stamp) minus its stamp: steady
    while the clock keeps wall time, give or take a second.'''
    seconds, minutes, hours, stamp = clock
    return seconds + 60 * minutes + 3600 * hours - stamp


def check_gb_clock_sub_second(page: Page) -> list[str]:
    '''Twenty-five 0.4 s hides (Date.now moved on, no frames run for
    them) add 10 s to the clock: the clock-minus-stamp offset stays
    within the two seconds of rounding its two readings carry. (The
    exact sum and the kept phase are unit tested in nes-web.)'''
    after = int(page.evaluate('Date.now() / 1000'))
    before = clock_offset(wait_clock_stamp(page, after))
    for _ in range(25):
        page.evaluate(HIDE_PAGE_JS)
        page.evaluate(SHIFT_CLOCK_JS, 0.4)
        page.evaluate(SHOW_PAGE_JS)
    after = int(page.evaluate('Date.now() / 1000'))
    later = clock_offset(wait_clock_stamp(page, after))
    print(f'  25 hides of 0.4 s: clock - stamp {before} -> {later}')
    if abs(later - before) > 2:
        return [f'25 hides of 0.4 s moved the clock - stamp offset from {before} to {later}']
    return []


def canvas_colors(page: Page) -> int:
    return int(page.evaluate(CANVAS_COLORS_JS))


def check_dmg_mode(page: Page, url: str, rom: Path, out: Path) -> list[str]:
    '''GB (DMG) GAMES: chosen before a load it colours a DMG-only game
    (screenshot gb-dmg-mode-color.png) and persists across a reload
    (gb-dmg-mode-setting.png, the open menu); switching it restarts the
    running game as a DMG, which then refuses the colour save state.'''
    problems: list[str] = []
    watch_errors(page, problems)
    page.goto(url)
    page.click('#state-open')
    page.wait_for_selector('#state-menu', state='visible', timeout=5_000)
    page.select_option('#dmg-mode', 'cgb-left')
    page.reload()
    page.click('#state-open')
    page.wait_for_selector('#state-menu', state='visible', timeout=5_000)
    page.wait_for_timeout(300)
    page.screenshot(path=str(out / 'gb-dmg-mode-setting.png'))
    kept = page.locator('#dmg-mode').input_value()
    if kept != 'cgb-left':
        problems.append(f'setting after a reload is {kept!r}, want cgb-left')
    stored = page.evaluate(f'localStorage.getItem({DMG_MODE_KEY!r})')
    print(f'  stored setting {stored!r}')
    page.click('#state-close')
    page.set_input_files('#rom-input', str(rom))
    page.wait_for_selector('.screen.running', timeout=10_000)
    page.wait_for_timeout(3000)
    page.screenshot(path=str(out / 'gb-dmg-mode-color.png'))
    color = canvas_colors(page)
    print(f'  colour run: {color} colours')
    if color <= 4:
        problems.append(f'colour run shows {color} colours, want more than the 4 DMG shades')
    # Save in colour, switch to DMG (restarts), then the state is refused.
    page.keyboard.press('F2')
    problems += wait_toast(page, 'SLOT 1 SAVED')
    page.click('#state-open')
    page.select_option('#dmg-mode', 'dmg')
    problems += wait_toast(page, 'RESTARTED AS DMG')
    problems += check_toast_clear(page, 'RESTARTED AS DMG')
    page.click('#state-close')
    page.wait_for_timeout(1500)
    dmg = canvas_colors(page)
    print(f'  DMG run: {dmg} colours')
    if dmg > 4:
        problems.append(f'DMG run shows {dmg} colours, want the 4 DMG shades at most')
    page.keyboard.press('F4')
    problems += wait_toast(page, 'LOAD FAILED: THIS STATE WAS SAVED IN COLOR MODE')
    return problems


def check_cpu_revision(page: Page, url: str, rom: Path, out: Path) -> list[str]:
    '''2A03 CPU: chosen without a game it persists across a reload
    (screenshot cpu-revision-setting.png, the open menu); switching it
    while an NES game runs applies at once (toast, no restart).'''
    problems: list[str] = []
    watch_errors(page, problems)
    page.goto(url)
    page.click('#state-open')
    page.wait_for_selector('#state-menu', state='visible', timeout=5_000)
    page.select_option('#cpu-revision', 'late')
    page.reload()
    page.click('#state-open')
    page.wait_for_selector('#state-menu', state='visible', timeout=5_000)
    page.wait_for_timeout(300)
    page.screenshot(path=str(out / 'cpu-revision-setting.png'))
    kept = page.locator('#cpu-revision').input_value()
    if kept != 'late':
        problems.append(f'setting after a reload is {kept!r}, want late')
    stored = page.evaluate(f'localStorage.getItem({CPU_REVISION_KEY!r})')
    print(f'  stored setting {stored!r}')
    page.click('#state-close')
    page.set_input_files('#rom-input', str(rom))
    page.wait_for_selector('.screen.running', timeout=10_000)
    page.wait_for_timeout(1000)
    page.click('#state-open')
    page.select_option('#cpu-revision', 'early')
    problems += wait_toast(page, 'CPU: EARLY')
    stored = page.evaluate(f'localStorage.getItem({CPU_REVISION_KEY!r})')
    if stored != 'early':
        problems.append(f'stored setting {stored!r} after the switch, want early')
    page.click('#state-close')
    page.wait_for_timeout(500)
    if not page.locator('.screen.running').count():
        problems.append('the game stopped after the switch')
    return problems


def check_unsupported(page: Page, url: str) -> list[str]:
    '''Broken ROM files show the core's load error.'''
    problems: list[str] = []
    watch_errors(page, problems)
    page.goto(url)
    for name, expected in UNSUPPORTED:
        page.set_input_files('#rom-input', {
            'name': name, 'mimeType': 'application/octet-stream', 'buffer': bytes(1024)})
        try:
            page.wait_for_function(
                'text => document.getElementById("message").textContent.includes(text)',
                arg=expected, timeout=10_000)
        except Exception:  # noqa: BLE001
            text = page.locator('#message').text_content()
            problems.append(f'{name}: message {text!r}, want {expected!r}')
            continue
        print(f'  {name}: {page.locator("#message").text_content()!r}')
    return problems


def main(argv: list[str]) -> int:
    if len(argv) != 4:
        print(__doc__, file=sys.stderr)
        return 2
    site, rom, out = Path(argv[1]), Path(argv[2]), Path(argv[3])
    out.mkdir(parents=True, exist_ok=True)
    problems: list[str] = []
    with tempfile.TemporaryDirectory() as tmp:
        # Copy so the file input sees a plain name without odd characters.
        rom_copy = Path(tmp) / 'test.nes'
        shutil.copy(rom, rom_copy)
        server = serve(site)
        url = f'http://127.0.0.1:{server.server_address[1]}/'
        try:
            with sync_playwright() as p:
                browser = p.chromium.launch(args=['--autoplay-policy=no-user-gesture-required'])
                page = browser.new_page()
                problems += [f'manifest: {m}' for m in check_manifest(page, url)]
                page.close()
                for name, view in VIEWPORTS.items():
                    page = browser.new_page(
                        viewport={'width': view.width, 'height': view.height},
                        is_mobile=view.mobile,
                        has_touch=view.mobile,
                    )
                    print(f'{name}: {view.width}x{view.height}, screenshot {out / name}.png')
                    found = check_viewport(page, view, url, rom_copy, out / f'{name}.png')
                    problems += [f'{name}: {p}' for p in found]
                    print(f'  title {page.title()!r}')
                    page.close()
                for name, preview in PREVIEWS.items():
                    view = VIEWPORTS[preview.viewport]
                    page = browser.new_page(
                        viewport={'width': view.width, 'height': view.height},
                        is_mobile=view.mobile,
                        has_touch=view.mobile,
                    )
                    print(f'{name}: {view.width}x{view.height} as {preview.width}x{preview.height}'
                          f' {" ".join(preview.classes)}, screenshot {out / name}.png')
                    found = check_preview(page, preview, url, rom_copy, out / f'{name}.png')
                    problems += [f'{name}: {m}' for m in found]
                    page.close()
                root = Path(__file__).resolve().parent.parent
                for name, run in ROM_RUNS.items():
                    run_rom = root / run.path
                    if not run_rom.is_file():
                        print(f'{name}: skipped, {run.path} not fetched')
                        continue
                    view = VIEWPORTS[run.viewport]
                    page = browser.new_page(
                        viewport={'width': view.width, 'height': view.height},
                        is_mobile=view.mobile,
                        has_touch=view.mobile,
                    )
                    print(f'{name}: {view.width}x{view.height}, screenshot {out / name}.png')
                    found = check_rom_run(page, run, url, run_rom, out / f'{name}.png')
                    problems += [f'{name}: {m}' for m in found]
                    page.close()
                for i, name in enumerate(STATE_VIEWPORTS):
                    view = VIEWPORTS[name]
                    page = browser.new_page(
                        viewport={'width': view.width, 'height': view.height},
                        is_mobile=view.mobile,
                        has_touch=view.mobile,
                        accept_downloads=True,
                    )
                    shot = out / f'state-{name}.png'
                    print(f'save states {name}: screenshot {shot}')
                    other = root / STATE_OTHER_ROM
                    found = check_save_states(page, url, rom_copy, shot, i == 0,
                                              other if other.is_file() else None)
                    problems += [f'save states {name}: {m}' for m in found]
                    page.close()
                battery_rom = root / BATTERY_ROM
                if battery_rom.is_file():
                    page = browser.new_page(accept_downloads=True)
                    print(f'battery save: {BATTERY_ROM}')
                    problems += [f'battery save: {m}'
                                 for m in check_battery(page, url, battery_rom)]
                    page.close()
                else:
                    print(f'battery save: skipped, {BATTERY_ROM} not fetched')
                page = browser.new_page()
                print('GB battery save: built-in MBC1 battery cartridge')
                problems += [f'GB battery save: {m}' for m in check_gb_battery(page, url)]
                page.close()
                page = browser.new_page(accept_downloads=True)
                print('GB clock save: built-in MBC3+TIMER+RAM+BATTERY cartridge')
                problems += [f'GB clock save: {m}' for m in check_gb_clock(page, url)]
                page.close()
                dmg_rom = root / DMG_MODE_ROM
                if dmg_rom.is_file():
                    page = browser.new_page(viewport={'width': 1280, 'height': 720})
                    print(f'GB (DMG) GAMES setting: {DMG_MODE_ROM}, screenshots '
                          f'{out}/gb-dmg-mode-*.png')
                    problems += [f'GB (DMG) GAMES: {m}'
                                 for m in check_dmg_mode(page, url, dmg_rom, out)]
                    page.close()
                else:
                    print(f'GB (DMG) GAMES setting: skipped, {DMG_MODE_ROM} not fetched')
                page = browser.new_page(viewport={'width': 1280, 'height': 720})
                print(f'2A03 CPU setting: screenshot {out}/cpu-revision-setting.png')
                problems += [f'2A03 CPU: {m}'
                             for m in check_cpu_revision(page, url, rom_copy, out)]
                page.close()
                page = browser.new_page()
                print('load errors:')
                problems += [f'load error: {m}' for m in check_unsupported(page, url)]
                page.close()
                browser.close()
                for name, mode in DARK_MODES.items():
                    found = check_dark_mode(p, name, mode, url, rom_copy, out / f'{name}.png')
                    problems += [f'{name}: {m}' for m in found]
        finally:
            server.shutdown()
    for problem in problems:
        print(problem, file=sys.stderr)
    return 1 if problems else 0


if __name__ == '__main__':
    sys.exit(main(sys.argv))
