"""The shell's interaction flows that one page load cannot show (docs/GUI.md, "Interaction tests";
G0f, U-7), in the `gui` namespace's Chromium against the `imported` scenario through the dev server:

- dredgr stops while a screen shows: the strip says so (role alert), the screen stays; dredgr back:
  the strip goes by itself (the retry), no reload needed;
- the theme setting: pinned dark survives a reload (theme.js before the first paint), System
  hands back to prefers-color-scheme;
- "Forget key": asks first (Cancel keeps it); then the gate, the key entered, the screen again;
- under 768 px the menu button opens the navigation and following a link closes it;
- Indexers (G2a, U-8): `/` focuses the filter; typing, the status and the sort go into the URL
  without a history entry and survive a reload; a row opens the detail beside the list (focus on
  its title, the list kept), Escape closes it (focus back on the row), Back reopens it; a bare
  #/ opens Indexers.

    tools/gui/shots.sh flows      # (check.sh) or, in the namespace:
    RIG_NS=gui rig/in.sh ~/tools/pw/bin/python -I tools/gui/flows_test.py
"""

import os
import pathlib
import subprocess
import sys
import threading
import time
import unittest

sys.dont_write_bytecode = True
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import serve  # noqa: E402

ROOT = pathlib.Path(__file__).resolve().parents[2]
KEY = "guifixture0000000000000000000000"
FIXTURE = ["python3", "-I", str(ROOT / "tools/gui/fixture.py")]
READY = "#content[data-state=ready]"


def fixture(*args):
    subprocess.run(FIXTURE + list(args), check=True, stdout=subprocess.DEVNULL)


class Flows(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if os.environ.get("DREDGR_CONTAINED") != "1":
            raise unittest.SkipTest("run inside the rig namespace (RIG_NS=gui rig/in.sh ...)")
        from playwright.sync_api import sync_playwright
        fixture("up", "imported")
        cls.srv = serve.make_server(("127.0.0.1", 0), ("127.0.0.1", 9696), "", ROOT / "gui", quiet=True)
        threading.Thread(target=cls.srv.serve_forever, daemon=True).start()
        cls.base = f"http://127.0.0.1:{cls.srv.server_address[1]}/"
        cls.pw = sync_playwright().start()
        cls.browser = cls.pw.chromium.launch()

    @classmethod
    def tearDownClass(cls):
        cls.browser.close()
        cls.pw.stop()
        cls.srv.shutdown()
        cls.srv.server_close()

    def page(self, key=KEY, **ctx):
        c = self.browser.new_context(storage_state={"cookies": [], "origins": [{"origin": self.base.rstrip("/"),
                                     "localStorage": [{"name": "dredgr.apiKey", "value": key}]}]}, **ctx)
        c.set_default_timeout(10_000)
        self.addCleanup(c.close)
        p = c.new_page()
        self.errors = []
        p.on("pageerror", lambda e: self.errors.append(str(e)))
        return p

    def test_dredgr_stops_and_comes_back(self):
        p = self.page()
        p.goto(self.base + "#/system")
        p.wait_for_selector(READY)
        self.assertTrue(p.is_hidden(".conn"))
        fixture("down")
        try:
            # The next health read (every 30 s, or when the tab shows again) finds nobody.
            p.evaluate("document.dispatchEvent(new Event('visibilitychange'))")
            p.wait_for_selector(".conn:not([hidden])")
            self.assertIn("not answering", p.text_content(".conn"))
            self.assertEqual(p.get_attribute(".conn", "role"), "alert")
            self.assertEqual(p.get_attribute("#content", "data-state"), "ready")  # the screen stays
        finally:
            fixture("up", "imported")
        t = time.monotonic()
        p.wait_for_selector(".conn", state="hidden", timeout=20_000)  # tried again with no click
        self.assertLess(time.monotonic() - t, 20)
        self.assertEqual(self.errors, [])

    def test_down_at_load_then_back(self):
        fixture("down")
        try:
            p = self.page()
            p.goto(self.base + "#/system")
            p.wait_for_selector("#content[data-state=unreachable]")
            self.assertIn("Next try in", p.text_content("#content"))
        finally:
            fixture("up", "imported")
        p.click("#content button")  # "Try now"
        p.wait_for_selector(READY)
        self.assertEqual(self.errors, [])

    def test_theme_setting(self):
        p = self.page(color_scheme="light")
        p.goto(self.base + "#/system")
        p.wait_for_selector(READY)
        bg = "getComputedStyle(document.body).backgroundColor"
        light = p.evaluate(bg)
        p.click(".segment[data-theme-value=dark]")
        self.assertEqual(p.get_attribute("html", "data-theme"), "dark")
        dark = p.evaluate(bg)
        self.assertNotEqual(light, dark)
        p.reload()
        p.wait_for_selector(READY)
        self.assertEqual(p.get_attribute("html", "data-theme"), "dark")
        self.assertEqual(p.evaluate(bg), dark)
        self.assertEqual(p.get_attribute(".segment[data-theme-value=dark]", "aria-pressed"), "true")
        p.click(".segment[data-theme-value=system]")
        self.assertIsNone(p.get_attribute("html", "data-theme"))
        self.assertEqual(p.evaluate(bg), light)
        self.assertEqual(self.errors, [])

    def test_forget_key_then_enter_it(self):
        p = self.page()
        p.goto(self.base + "#/system")
        p.wait_for_selector(READY)
        forget = ".side-foot .btn.quiet"
        p.click(forget)  # asks first; Cancel keeps the key
        p.click("dialog[open] button[value=cancel]")
        self.assertEqual(p.evaluate("localStorage.getItem('dredgr.apiKey')"), KEY)
        self.assertTrue(p.is_visible("#content[data-state=ready]"))
        p.click(forget)
        p.click("dialog[open] button[value=forget]")
        p.wait_for_selector("#gate-key")
        self.assertIsNone(p.evaluate("localStorage.getItem('dredgr.apiKey')"))
        self.assertTrue(p.evaluate("document.activeElement.id === 'gate-key'"))
        p.fill("#gate-key", KEY)
        p.press("#gate-key", "Enter")
        p.wait_for_selector(READY)
        self.assertEqual(p.evaluate("localStorage.getItem('dredgr.apiKey')"), KEY)
        self.assertEqual(self.errors, [])

    def test_mobile_menu(self):
        p = self.page(viewport={"width": 390, "height": 844}, is_mobile=True, has_touch=True)
        p.goto(self.base + "#/nowhere")
        p.wait_for_selector("#content[data-state=missing]")
        self.assertTrue(p.is_hidden(".nav-link"))
        p.click(".menu-button")
        self.assertEqual(p.get_attribute(".menu-button", "aria-expanded"), "true")
        p.click(".nav-link")
        p.wait_for_selector(READY)
        self.assertTrue(p.is_hidden(".nav-link"))
        self.assertEqual(p.get_attribute(".menu-button", "aria-expanded"), "false")
        self.assertEqual(self.errors, [])

    def test_indexers_filter_sort_url(self):
        p = self.page()
        p.goto(self.base + "#/")
        p.wait_for_selector(READY)
        self.assertTrue(p.url.endswith("#/indexers"))
        rows = "#content tbody tr"
        self.assertEqual(p.locator(rows).count(), 11)
        depth = p.evaluate("history.length")
        p.keyboard.press("/")
        self.assertTrue(p.evaluate("document.activeElement.id === 'ix-filter'"))
        p.keyboard.type("feed")
        p.wait_for_url("**q=feed")  # the list follows the keystroke's paint (U-8)
        self.assertEqual(p.locator(rows).count(), 4)
        self.assertIn("q=feed", p.url)
        self.assertIn("4 of 11 indexers", p.text_content(".ix-count"))
        p.click("th[data-key=priority] .sort")
        p.click("th[data-key=priority] .sort")
        self.assertEqual(p.get_attribute("th[data-key=priority]", "aria-sort"), "descending")
        self.assertIn("sort=-priority", p.url)
        p.click(".segment[data-status=disabled]")
        self.assertEqual(p.locator(".ix-none:not([hidden])").count(), 1)  # no disabled feed
        p.click(".ix-none button")  # Clear filters
        self.assertEqual(p.locator(rows).count(), 11)
        self.assertEqual(p.evaluate("history.length"), depth)  # replaced, never pushed
        p.click(".segment[data-status=disabled]")
        p.reload()
        p.wait_for_selector(READY)
        self.assertEqual(p.locator(rows).count(), 1)
        self.assertEqual(p.get_attribute(".segment[data-status=disabled]", "aria-pressed"), "true")
        self.assertEqual(p.get_attribute("th[data-key=priority]", "aria-sort"), "descending")
        self.assertEqual(self.errors, [])

    def test_indexers_detail(self):
        p = self.page()
        p.goto(self.base + "#/indexers")
        p.wait_for_selector(READY)
        p.click("tr[data-id='2'] td.c-kind")  # anywhere on the row
        p.wait_for_selector("#ix-detail:not([hidden])")
        self.assertTrue(p.url.endswith("#/indexers/2"))
        self.assertEqual(p.text_content("#ix-detail-title"), "TorrentLeech")
        self.assertTrue(p.evaluate("document.activeElement.id === 'ix-detail-title'"))
        self.assertEqual(p.locator("#content tbody tr").count(), 11)  # the list stays
        self.assertIn("/2/api", p.input_value("#ix-feed"))
        p.keyboard.press("Escape")
        p.wait_for_selector("#ix-detail", state="hidden")
        self.assertTrue(p.url.endswith("#/indexers"))
        self.assertEqual(p.evaluate("document.activeElement.closest('tr')?.dataset.id"), "2")
        p.go_back()
        p.wait_for_selector("#ix-detail:not([hidden])")
        self.assertEqual(p.text_content("#ix-detail-title"), "TorrentLeech")
        p.goto(self.base + "#/indexers/999")
        p.wait_for_selector("#ix-detail:not([hidden])")
        self.assertEqual(p.text_content("#ix-detail-title"), "Not found")
        self.assertEqual(self.errors, [])


if __name__ == "__main__":
    os.environ.setdefault("PLAYWRIGHT_BROWSERS_PATH", str(pathlib.Path.home() / "tools/pw-browsers"))
    unittest.main(verbosity=1)
