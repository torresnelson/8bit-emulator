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
least MIN_LANDSCAPE_RATIO of the viewport height. Prints the canvas height
ratio per viewport. Then repeats the desktop run in dark mode, once with a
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
import shutil
import sys
import tempfile
import threading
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
}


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


def check_layout(page: Page, view: Viewport) -> tuple[float, list[str]]:
    '''Returns the canvas height ratio and the layout problems.'''
    problems: list[str] = []
    canvas = page.locator('#screen').bounding_box()
    if canvas is None:
        return 0.0, ['canvas is not rendered']
    ratio = canvas['height'] / view.height
    if ratio < view.min_ratio:
        problems.append(f'canvas is {ratio:.0%} of the viewport height, want >= {view.min_ratio:.0%}')
    if not inside(canvas, view.width, view.height):
        problems.append(f'canvas {canvas} is not inside the viewport')
    for name, selector in CONTROLS.items():
        box = page.locator(selector).bounding_box()
        if box is None:
            problems.append(f'{name} is not visible')
        elif not inside(box, view.width, view.height):
            problems.append(f'{name} {box} is not inside the viewport')
        elif overlaps(box, canvas):
            problems.append(f'{name} {box} overlaps the canvas')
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


def check_viewport(page: Page, view: Viewport, url: str, rom: Path, shot: Path) -> list[str]:
    problems: list[str] = []
    page.on('pageerror', lambda e: problems.append(f'page error: {e}'))
    page.on('console', lambda m: problems.append(f'console: {m.text}') if m.type == 'error' else None)
    page.goto(url)
    page.set_input_files('#rom-input', str(rom))
    page.wait_for_selector('.screen.running', timeout=10_000)
    page.wait_for_timeout(3000)
    page.keyboard.down('Enter')
    page.wait_for_timeout(200)
    page.keyboard.up('Enter')
    page.wait_for_timeout(2500)
    page.screenshot(path=str(shot))
    ratio, layout = check_layout(page, view)
    problems += layout
    print(f'  canvas height {ratio:.1%} of the viewport')
    a = page.locator('.btn.a')
    a.dispatch_event('pointerdown', {'pointerId': 7})
    if 'pressed' not in (a.get_attribute('class') or ''):
        problems.append('on-screen A did not register a press')
    a.dispatch_event('pointerup', {'pointerId': 7})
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
