'''Drives the built browser frontend in headless Chromium (Playwright).

    python3 scripts/web-browser-check.py <site-dir> <rom.nes> <out-dir>

Serves <site-dir> on 127.0.0.1, then for a desktop and a phone landscape
viewport: loads the ROM through the LOAD ROM file input, presses Start on
the keyboard, saves a screenshot to <out-dir>/<viewport>.png and checks
that the on-screen A button registers a pointer press. Exits 1 on any page
error or console error. Run it through scripts/web-check.sh, which provides
Playwright and its browsers from nixpkgs.
'''

import functools
import http.server
import shutil
import sys
import tempfile
import threading
from pathlib import Path

from playwright.sync_api import Page, sync_playwright

VIEWPORTS: dict[str, tuple[int, int]] = {'desktop': (1280, 720), 'phone': (844, 390)}


class QuietHandler(http.server.SimpleHTTPRequestHandler):
    def log_message(self, format: str, *args: object) -> None:  # noqa: A002
        pass


def serve(site: Path) -> http.server.ThreadingHTTPServer:
    handler = functools.partial(QuietHandler, directory=str(site))
    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


def check_viewport(page: Page, url: str, rom: Path, shot: Path) -> list[str]:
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
                for name, (width, height) in VIEWPORTS.items():
                    page = browser.new_page(viewport={'width': width, 'height': height})
                    found = check_viewport(page, url, rom_copy, out / f'{name}.png')
                    problems += [f'{name}: {p}' for p in found]
                    print(f'{name}: {width}x{height}, title {page.title()!r}, screenshot {out / name}.png')
                    page.close()
                browser.close()
        finally:
            server.shutdown()
    for problem in problems:
        print(problem, file=sys.stderr)
    return 1 if problems else 0


if __name__ == '__main__':
    sys.exit(main(sys.argv))
