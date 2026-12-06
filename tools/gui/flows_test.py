"""The shell's interaction flows that one page load cannot show, in the `gui` namespace's
Chromium against the `imported` scenario, served by its dredgr:

- dredgr stops while a screen shows: the strip says so (role alert), the screen stays; dredgr back:
  the strip goes by itself (the retry), no reload needed;
- the theme setting: not in the sidebar; the palette's commands set it from any screen; pinned
  dark survives a reload (theme.js before the first paint) and Settings, General shows it chosen;
  its control there applies at once, marks nothing unsaved, sends nothing and leaving does not
  ask; System hands back to prefers-color-scheme;
- "Sign out" with the key: asks first (Cancel keeps it); then the gate, the key entered, the screen again;
- under 768 px the menu button opens the navigation and following a link closes it;
- Indexers: `/` focuses the filter; typing, the status and the sort go into the URL
  without a history entry and survive a reload; a row opens the detail beside the list (focus on
  its title, the list kept), Escape closes it (focus back on the row), Back reopens it; a bare
  #/ opens Indexers;
- Indexer actions: what the GUI sends for an indexer is every property IndexerInput
  has, and sent back unchanged it changes nothing (every kind of the backup); the switch disables
  at once and saves, enabling a failing site is rolled back with dredgr's problem and "Enable
  anyway" saves it untested; a test from a row's menu says its result in a note, from the detail
  in the detail; a priority out of range is refused in place, one in range saved; delete asks
  first (Cancel keeps it), then the row goes and the focus lands on its neighbour; the menu works
  by keyboard; the list follows a change made elsewhere as dredgr announces it (GET /events).
- Bulk actions: a tick shows the bar; shift ticks a range, `x` the focused row, the
  header the page, "Select all" every match; a filter keeps only the ticks it shows; Escape clears;
  disable and enable over ticked rows (a refused enable named, "anyway" saves it untested); the
  priority refused in place then set on all; tags made, added and taken off; a test of several in
  one note; delete asks first, then the rows go. The detail names the definition's verification.
- The command palette: Ctrl-K opens it with the focus in its field and the detail's
  actions first; arrows move (wrapping), Escape closes with the focus back, Ctrl-K again closes;
  a screen by name, an indexer from another screen by its letters in order, nothing matching said;
  a click runs an option; an indexer disabled, a filter, the details closed, every row ticked and
  the ticked rows' actions offered; Ctrl-K does nothing over another dialog.
- Import from Prowlarr: the empty Indexers list leads to it (Indexers stays the
  current place); a file that is no .zip is refused in place with no request; a dropped .zip
  dredgr cannot read shows its 400 as an alert; the backup chosen, its answer held while the
  user leaves and comes back (still busy), a note at its end leads to the report (counts, notes), kept over a reload and linked from the picker; then the list holds the indexers, the
  picker says so before a file is chosen, and a second import is refused with dredgr's 409.
- Add indexer: the toolbar leads to the picker (Indexers stays the current place, the
  find field has the focus); typing and the protocol go into the URL without a history entry, Enter
  opens the first match; a taken name is said on leaving its field, a bad address on Save with
  nothing sent; a working site is tested and saved, the new indexer's detail then shows; a site
  that is down is refused with dredgr's reason and "Save without testing" saves it with forceSave;
  a preset that needs a key refuses Save without one, nothing sent; "Choose another" goes back to
  the picker as it was; the palette offers "Add indexer…" from another screen.
- The captcha: see test_captcha. Apps: test_apps; the app form: test_app_form; sync profiles:
  test_sync_profiles. Health: test_health. Search: test_search; its options, narrowing, More and a
  release's detail: test_search_options, _narrow, _more, _release. History and Stats: test_history,
  test_stats. Logs: test_logs. Proxies and Tags: test_proxies, test_proxy_form, test_tags.
  Settings: test_settings_general, _global_proxy, _definitions, _backup (two real restores),
  test_webhooks.
- Add from a definition: the picker leads to a definition's form; its text shows
  without markup, its links offered with "Another address…" (a bad one said, nothing sent); only
  the settings changed from the definition's defaults are sent, a refused test then forceSave
  stores them; a native tracker's required settings are refused empty, a multi-select sent joined
  by commas; a select without a default must be chosen; a feed address keeps its query; saved
  disabled, nothing is tested.

    tools/gui/shots.sh flows      # (check.sh) or, in the namespace:
    RIG_NS=gui rig/in.sh ~/tools/pw/bin/python -I tools/gui/flows_test.py
"""

import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import time
import unittest
import urllib.error
import urllib.parse
import urllib.request

sys.dont_write_bytecode = True

ROOT = pathlib.Path(__file__).resolve().parents[2]
KEY = "guifixture0000000000000000000000"
FIXTURE = ["python3", "-I", str(ROOT / "tools/gui/fixture.py")]
READY = "#content[data-state=ready]"


def fixture(*args):
    subprocess.run(FIXTURE + list(args), check=True, stdout=subprocess.DEVNULL)


def hash_query(url):
    """The pairs of a GUI URL's query (after `#/screen?`), decoded."""
    return urllib.parse.parse_qsl(url.partition("#")[2].partition("?")[2], keep_blank_values=True)


def mock_site(name, cfg):
    """Sets the fixture mock's site `name` (as fixture.py's site())."""
    req = urllib.request.Request(f"http://127.0.0.1:18100/__mock/sites/{name}", method="PUT",
                                 data=json.dumps(cfg).encode(), headers={"Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=10) as r:
        assert r.status == 200, r.status


def dredgr(method, path, body=None):
    """Calls the fixture's dredgr directly: (status, JSON or None)."""
    req = urllib.request.Request("http://127.0.0.1:9696/dredgr/v1/" + path, method=method,
                                 data=None if body is None else json.dumps(body).encode(),
                                 headers={"X-Api-Key": KEY, "Content-Type": "application/json"})
    try:
        with urllib.request.urlopen(req, timeout=30) as r:
            raw = r.read()
            return r.status, json.loads(raw) if raw else None
    except urllib.error.HTTPError as e:
        with e:
            return e.code, json.loads(e.read() or b"null")


class Flows(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if os.environ.get("DREDGR_CONTAINED") != "1":
            raise unittest.SkipTest("run inside the rig namespace (RIG_NS=gui rig/in.sh ...)")
        from playwright.sync_api import sync_playwright
        fixture("up", "imported")
        cls.base = "http://127.0.0.1:9696/"  # dredgr serves the GUI itself
        cls.pw = sync_playwright().start()
        cls.browser = cls.pw.chromium.launch()

    @classmethod
    def tearDownClass(cls):
        cls.browser.close()
        cls.pw.stop()

    def page(self, key=KEY, **ctx):
        c = self.browser.new_context(storage_state={"cookies": [], "origins": [{"origin": self.base.rstrip("/"),
                                     "localStorage": [{"name": "dredgr.apiKey", "value": key}]}]}, **ctx)
        c.set_default_timeout(10_000)
        self.addCleanup(c.close)
        p = c.new_page()
        self.errors = getattr(self, "errors", [])  # a test's every page (one instance a test)
        p.on("pageerror", lambda e: self.errors.append(str(e)))
        return p

    def until(self, check, what, ms=10_000):
        """Polls `check` (wait_for_function evaluates a string: the CSP refuses it)."""
        for _ in range(ms // 20):
            if check():
                return
            time.sleep(0.02)
        self.fail(f"not within {ms} ms: {what}")

    def test_dredgr_stops_and_comes_back(self):
        p = self.page()
        p.goto(self.base + "#/system")
        p.wait_for_selector(READY)
        self.assertTrue(p.is_hidden(".conn"))
        fixture("down")
        try:
            # The event stream, cut, cannot be opened again (2 s on): that is how the GUI learns it.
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
        # dredgr serves the GUI: its API refused as a stopped dredgr's, once the files are in.
        p, api = self.page(), re.compile(r"/dredgr/v1/")
        p.route(api, lambda route: route.abort("connectionrefused"))
        p.goto(self.base + "#/system")
        p.wait_for_selector("#content[data-state=unreachable]")
        self.assertIn("Trying again in", p.text_content("#content"))
        p.unroute(api)
        p.click("#content button")  # "Try now"
        p.wait_for_selector(READY)
        self.assertEqual(self.errors, [])

    def test_theme_setting(self):
        p = self.page(color_scheme="light")
        p.goto(self.base + "#/system")
        p.wait_for_selector(READY)
        self.assertEqual(p.locator(".side-foot [data-theme-value]").count(), 0)  # not in the sidebar
        bg = "getComputedStyle(document.body).backgroundColor"
        light = p.evaluate(bg)
        # The palette's command, on a screen without the Settings control.
        p.keyboard.press("Control+k")
        p.wait_for_selector(".palette[open] [role=option]")
        p.keyboard.type("theme dark")
        self.assertEqual(p.evaluate("document.getElementById(document.querySelector('.palette-input')"
                                    ".getAttribute('aria-activedescendant'))?.textContent"), "Theme: Dark")
        p.keyboard.press("Enter")
        p.wait_for_selector(".palette", state="hidden")
        self.assertEqual(p.get_attribute("html", "data-theme"), "dark")
        dark = p.evaluate(bg)
        self.assertNotEqual(light, dark)
        # Kept: dark before the first paint after a reload; Settings shows it chosen.
        p.goto(self.base + "#/settings")
        p.reload()
        self.assertEqual(p.evaluate("document.documentElement.dataset.theme"), "dark")
        p.wait_for_selector(READY + " #ap-theme-choice")
        self.assertEqual(p.evaluate(bg), dark)
        pressed = "[...document.querySelectorAll('#ap-theme-choice [aria-pressed=true]')].map(b => b.dataset.themeValue)"
        self.assertEqual(p.evaluate(pressed), ["dark"])
        # Settings' control: at once, no unsaved change, nothing sent; leaving does not ask.
        sent = []
        p.on("request", lambda r: sent.append(r.url) if r.method != "GET" else None)
        p.click("#ap-theme-choice [data-theme-value=light]")
        self.assertEqual(p.get_attribute("html", "data-theme"), "light")
        self.assertEqual(p.evaluate(pressed), ["light"])
        self.assertEqual(p.evaluate("localStorage.getItem('dredgr.theme')"), "light")
        self.assertEqual(p.locator(".set-row.changed").count(), 0)
        # The palette from Settings: the control follows.
        p.keyboard.press("Control+k")
        p.wait_for_selector(".palette[open] [role=option]")
        p.keyboard.type("theme system")
        p.keyboard.press("Enter")
        p.wait_for_selector(".palette", state="hidden")
        self.assertIsNone(p.get_attribute("html", "data-theme"))
        self.assertIsNone(p.evaluate("localStorage.getItem('dredgr.theme')"))
        self.assertEqual(p.evaluate(pressed), ["system"])
        self.assertEqual(p.evaluate(bg), light)
        p.click("a.nav-link[href='#/system']")
        p.wait_for_selector("#content[data-screen=system][data-state=ready]")
        self.assertEqual(p.locator("dialog[open]").count(), 0)
        self.assertEqual(sent, [])
        self.assertEqual(self.errors, [])

    def test_forget_key_then_enter_it(self):
        p = self.page()
        p.goto(self.base + "#/system")
        p.wait_for_selector(READY)
        forget = ".side-foot .btn.quiet"
        self.assertEqual(p.text_content(forget), "Sign out")  # the same words as with a login
        self.assertEqual(p.get_attribute(forget, "title"), "Forgets the API key on this browser")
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

    def test_login(self):
        # No login set, so after the key "Set a login"; then signed in with the cookie
        # (no key kept, changes with the CSRF token), out, in again, and back to the login screen
        # with "Signed out" when the session ends.
        self.fresh()
        self.assertEqual(dredgr("PUT", "auth", {"method": "none"})[0], 200)
        p = self.page()
        p.goto(self.base + "#/tags")
        p.wait_for_selector("#set-user")
        p.fill("#set-user", "Owner")
        p.fill("#set-password", "pw-one")
        p.fill("#set-again", "pw-two")
        p.press("#set-again", "Enter")
        p.wait_for_selector(".field-error:has-text('The passwords differ')")
        p.fill("#set-again", "pw-one")
        p.press("#set-again", "Enter")
        p.wait_for_selector(READY)
        self.assertIsNone(p.evaluate("localStorage.getItem('dredgr.apiKey')"))
        cookies = {c["name"]: c for c in p.context.cookies()}
        self.assertTrue(cookies["DredgrAuth"]["httpOnly"])
        self.assertEqual(cookies["DredgrAuth"]["sameSite"], "Strict")
        self.assertEqual(cookies["DredgrAuth"]["expires"], -1)  # not "Stay signed in"
        self.assertEqual(dredgr("GET", "auth")[1]["username"], "owner")
        # A change through the GUI's own client: the cookie and the CSRF token, no key.
        made = p.evaluate("""import(document.querySelector('script[type=module]').src.replace(/main\\.js$/, 'api.js'))
          .then(m => m.api('tags', {method: 'POST', body: {label: 'signedin'}})).then(t => t.label)""")
        self.assertEqual(made, "signedin")
        p.click(".side-foot #forget-key")
        p.wait_for_selector("#login-user")
        self.assertNotIn("DredgrAuth", {c["name"] for c in p.context.cookies()})
        p.fill("#login-user", "owner")
        p.fill("#login-password", "wrong")
        p.press("#login-password", "Enter")
        p.wait_for_selector(".field-error:has-text('The username or the password is wrong')")
        p.fill("#login-password", "pw-one")
        p.check("#login-stay")
        p.press("#login-password", "Enter")
        p.wait_for_selector(READY)
        self.assertGreater({c["name"]: c for c in p.context.cookies()}["DredgrAuth"]["expires"], time.time() + 6 * 86400)
        self.assertEqual(p.text_content(".side-foot #forget-key"), "Sign out")
        # A password changed elsewhere ends the session: the next call's 401 shows the login screen.
        self.assertEqual(dredgr("PUT", "auth", {"password": "pw-two"})[0], 200)
        p.goto(self.base + "#/system")
        p.wait_for_selector("#login-user")
        self.assertIn("Signed out", p.text_content("#main"))
        # Prowlarr's sign-in address leads to the same screen.
        p.goto(self.base + "login?returnUrl=%2F")
        p.wait_for_selector("#login-user")
        self.assertTrue(p.url.startswith(self.base) and "login" not in p.url, p.url)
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
        # A press on the dimmed page under the open menu closes it.
        p.click(".menu-button")
        self.assertTrue(p.evaluate("document.elementFromPoint(195, 800).matches('.side-body')"))
        p.mouse.click(195, 800)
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
        p.wait_for_url("**q=feed")  # the list follows the keystroke's paint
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


    # ---- indexer actions ----------------------------------------------------------------------

    def fresh(self):
        """A changing test leaves the scenario as it found it."""
        self.addCleanup(fixture, "up", "imported")

    def test_indexer_input_is_complete_and_round_trips(self):
        self.fresh()
        spec = json.loads((ROOT / "crates/dredgr-server/src/openapi.json").read_text())
        props = set(spec["components"]["schemas"]["IndexerInput"]["properties"])
        p = self.page()
        p.goto(self.base + "#/indexers")
        p.wait_for_selector(READY)
        _, indexers = dredgr("GET", "indexers")
        self.assertEqual({ix["kind"] for ix in indexers}, {"definition", "torznab", "newznab", "native"})
        for ix in indexers:
            sent = p.evaluate("async ix => (await import(new URL('input.js', document.querySelector('script[type=module]').src))).inputOf(ix)", ix)
            self.assertEqual(set(sent), props, ix["name"])  # nothing left to its default by omission
            status, back = dredgr("PUT", f"indexers/{ix['id']}?forceSave=true", sent)
            self.assertEqual(status, 200, (ix["name"], back))
            self.assertEqual({k: v for k, v in back.items() if k != "status"},
                             {k: v for k, v in ix.items() if k != "status"}, ix["name"])
            self.assertEqual(dredgr("GET", f"indexers/{ix['id']}")[1]["settings"], ix["settings"])
        self.assertEqual(self.errors, [])

    def test_enable_switch_and_rollback(self):
        self.fresh()
        p = self.page()
        p.goto(self.base + "#/indexers/9")  # Failing feed: its site answers 404
        p.wait_for_selector("#ix-enable[aria-checked=true]")
        p.click("#ix-enable")
        self.assertEqual(p.get_attribute("#ix-enable", "aria-checked"), "false")  # at once
        p.wait_for_selector("#ix-enable:not([aria-busy])")
        self.assertIn("Disabled", p.text_content("tr[data-id='9'] .c-status"))
        self.assertFalse(dredgr("GET", "indexers/9")[1]["enable"])
        p.click("#ix-enable")  # dredgr tests it first: refused, rolled back with its problem
        self.assertEqual(p.get_attribute("#ix-enable", "aria-checked"), "true")
        self.assertIn("Enabling", p.text_content("tr[data-id='9'] .c-status"))
        p.wait_for_selector(".toast.tone-danger")
        self.assertEqual(p.get_attribute("#ix-enable", "aria-checked"), "false")
        self.assertEqual(p.get_attribute(".toast.tone-danger", "role"), "alert")
        self.assertIn("Failing feed was not enabled", p.text_content(".toast"))
        # The reason alone: dredgr's advice to API clients (?forceSave) is the button here.
        self.assertEqual(p.text_content(".toast-detail"), "Site answered HTTP 404.")
        self.assertFalse(dredgr("GET", "indexers/9")[1]["enable"])
        self.assertIn("Not enabled", p.text_content(".test-result"))  # kept after the note goes
        p.click(".toast-action")  # Enable anyway
        p.wait_for_selector("#ix-enable[aria-checked=true]:not([aria-busy])")
        self.assertEqual(p.locator(".toast").count(), 0)
        self.assertEqual(p.evaluate("document.activeElement.id"), "ix-enable")
        self.assertTrue(dredgr("GET", "indexers/9")[1]["enable"])
        self.assertEqual(p.text_content(".test-result"), "")  # the refusal is over
        self.assertEqual(self.errors, [])

    def test_test_from_menu_and_detail(self):
        self.fresh()
        p = self.page()
        p.goto(self.base + "#/indexers")
        p.wait_for_selector(READY)
        p.click("tr[data-id='5'] [data-part=menu]")  # TV feed works
        p.wait_for_selector("#ix-menu:popover-open")
        self.assertEqual(p.get_attribute("tr[data-id='5'] [data-part=menu]", "aria-expanded"), "true")
        self.assertEqual(p.evaluate("document.activeElement.textContent"), "Edit")  # reads first
        p.keyboard.press("ArrowDown")
        self.assertEqual(p.evaluate("document.activeElement.textContent"), "Test")
        p.keyboard.press("Enter")
        p.wait_for_selector(".toast.tone-ok")
        self.assertRegex(p.text_content(".toast"), r"TV feed works: \d+ releases?\.")
        self.assertEqual(p.evaluate("document.activeElement.dataset.part"), "menu")  # back on its button
        p.click("tr[data-id='9'] td.c-kind")  # Failing feed, from the detail
        p.wait_for_selector("#ix-detail:not([hidden])")
        p.click("#ix-test")
        p.wait_for_selector(".test-result .test-line.danger")
        self.assertIn("Test failed", p.text_content(".test-result"))
        self.assertIn("404", p.text_content(".test-result"))
        self.assertIn("Back-off", p.text_content(".detail-status"))  # read again after the test
        self.assertIn("Back-off", p.text_content("tr[data-id='9'] .c-status"))
        self.assertEqual(p.locator(".toast.tone-danger").count(), 0)  # the detail said it
        self.assertEqual(self.errors, [])

    def test_menu_by_keyboard(self):
        p = self.page()
        p.goto(self.base + "#/indexers")
        p.wait_for_selector(READY)
        p.focus("tr[data-id='2'] [data-part=menu]")
        p.keyboard.press("Enter")
        p.wait_for_selector("#ix-menu:popover-open")
        for want in ("Test", "Search", "Enable"):  # Edit, Test, Search; the state's change after a line
            p.keyboard.press("ArrowDown")
            self.assertEqual(p.evaluate("document.activeElement.textContent"), want)  # TorrentLeech is off
        p.keyboard.press("End")
        self.assertEqual(p.evaluate("document.activeElement.textContent"), "Delete…")
        p.keyboard.press("ArrowDown")
        self.assertEqual(p.evaluate("document.activeElement.textContent"), "Edit")
        p.keyboard.press("Escape")
        p.wait_for_selector("#ix-menu:not(:popover-open)", state="attached")
        self.assertEqual(p.evaluate("document.activeElement.closest('tr')?.dataset.id"), "2")
        self.assertTrue(p.url.endswith("#/indexers"))  # Escape closed the menu only
        p.click("tr[data-id='2'] [data-part=menu]")
        p.wait_for_selector("#ix-menu:popover-open")
        p.click("tr[data-id='2'] [data-part=menu]")  # its button again closes it
        p.wait_for_timeout(100)
        self.assertFalse(p.evaluate("document.querySelector('#ix-menu').matches(':popover-open')"))
        self.assertEqual(self.errors, [])

    def test_priority(self):
        self.fresh()
        p = self.page()
        p.goto(self.base + "#/indexers/2")
        p.wait_for_selector("#ix-priority")
        self.assertEqual(p.input_value("#ix-priority"), "5")
        p.fill("#ix-priority", "0")
        p.press("#ix-priority", "Enter")
        self.assertEqual(p.get_attribute("#ix-priority", "aria-invalid"), "true")
        self.assertIn("1 to 50", p.text_content("#ix-priority-error"))
        self.assertEqual(dredgr("GET", "indexers/2")[1]["priority"], 5)
        p.fill("#ix-priority", "7")
        p.press("#ix-priority", "Enter")
        self.assertEqual(p.text_content("tr[data-id='2'] .c-priority"), "7")  # at once
        p.wait_for_selector("#ix-priority:not([aria-busy])")
        self.assertIsNone(p.get_attribute("#ix-priority", "aria-invalid"))
        self.assertEqual(p.text_content(".prio-state"), "Saved")
        self.assertEqual(dredgr("GET", "indexers/2")[1]["priority"], 7)
        self.assertEqual(p.evaluate("document.activeElement.id"), "ix-priority")
        self.assertEqual(self.errors, [])

    def test_delete(self):
        self.fresh()
        p = self.page()
        p.goto(self.base + "#/indexers/10")  # Movies feed
        p.wait_for_selector("#ix-delete")
        p.click("#ix-delete")
        p.wait_for_selector("dialog[open]")
        self.assertIn("Delete Movies feed?", p.text_content("dialog[open] h2"))
        p.click("dialog[open] button[value=cancel]")
        self.assertEqual(p.evaluate("document.activeElement.id"), "ix-delete")
        self.assertEqual(dredgr("GET", "indexers/10")[0], 200)
        names = p.locator("#content tbody .row-link").all_text_contents()
        after = names[names.index("Movies feed") + 1]
        p.click("#ix-delete")
        p.click("dialog[open] button[value=delete]")
        p.wait_for_selector("tr[data-id='10']", state="detached")
        self.assertTrue(p.url.endswith("#/indexers"))
        self.assertTrue(p.is_hidden("#ix-detail"))
        self.assertEqual(p.evaluate("document.activeElement.textContent"), after)
        self.assertIn("Deleted Movies feed.", p.text_content(".toast"))
        self.assertEqual(dredgr("GET", "indexers/10")[0], 404)
        self.assertEqual(self.errors, [])

    def test_list_follows_changes_elsewhere(self):
        self.fresh()
        p = self.page()
        p.clock.install()
        p.goto(self.base + "#/indexers")
        p.wait_for_selector(READY)
        p.focus("tr[data-id='5'] [data-part=menu]")
        _, ix = dredgr("GET", "indexers/5")
        ix["priority"] = 3
        sent = p.evaluate("async ix => (await import(new URL('input.js', document.querySelector('script[type=module]').src))).inputOf(ix)", ix)
        self.assertEqual(dredgr("PUT", "indexers/5?forceSave=true", sent)[0], 200)
        self.assertEqual(p.text_content("tr[data-id='5'] .c-priority"), "25")
        p.clock.run_for(1_000)  # announced at once; the read waits only for the page's timers
        p.wait_for_selector("tr[data-id='5'] .c-priority:text-is('3')")
        self.assertEqual(p.evaluate("document.activeElement.closest('tr')?.dataset.id"), "5")  # focus kept
        self.assertEqual(self.errors, [])

    # ---- bulk actions -------------------------------------------------------------------------

    def ticks(self, p):
        return sorted(int(i) for i in p.evaluate(
            "[...document.querySelectorAll('tbody tr.picked')].map(tr => tr.dataset.id)"))

    def tick(self, p, *ids, shift=False):
        for i in ids:
            p.click(f"tr[data-id='{i}'] [data-part=pick]", modifiers=["Shift"] if shift else [])

    def test_bulk_ticks(self):
        p = self.page()
        p.goto(self.base + "#/indexers")  # sorted by name: 0DayFiles 4, 1337x 1, 13City 3, Failing feed 9, ...
        p.wait_for_selector(READY)
        self.assertTrue(p.is_hidden(".bulk"))
        order = [int(i) for i in p.evaluate("[...document.querySelectorAll('tbody tr')].map(tr => tr.dataset.id)")]
        self.tick(p, order[0])
        p.wait_for_selector(".bulk:not([hidden])")
        self.assertEqual(p.text_content(".bulk-count"), "1 selected")
        self.assertTrue(p.evaluate("document.querySelector('#ix-pick-page').indeterminate"))
        self.tick(p, order[3], shift=True)  # the range from the last tick
        self.assertEqual(self.ticks(p), sorted(order[:4]))
        self.assertTrue(p.url.endswith("#/indexers"))  # a tick opens no detail
        p.focus(f"tr[data-id='{order[5]}'] .row-link")
        p.keyboard.press("x")
        self.assertEqual(self.ticks(p), sorted(order[:4] + [order[5]]))
        p.click("#ix-pick-all")  # every match
        self.assertEqual(p.text_content(".bulk-count"), "11 selected")
        self.assertTrue(p.is_checked("#ix-pick-page"))
        self.assertTrue(p.is_hidden("#ix-pick-all"))
        p.click("#ix-pick-page")  # the header's box: the page clear again
        self.assertTrue(p.is_hidden(".bulk"))
        p.click("#ix-pick-page")
        self.assertEqual(p.text_content(".bulk-count"), "11 selected")
        p.fill("#ix-filter", "feed")  # the filter keeps only the ticks it shows
        p.wait_for_url("**q=feed")
        self.assertEqual(p.text_content(".bulk-count"), "4 selected")
        p.fill("#ix-filter", "")
        p.wait_for_url("**/#/indexers")
        self.assertEqual(p.text_content(".bulk-count"), "4 selected")  # not ticked again
        p.focus("tr[data-id='5'] .row-link")
        p.keyboard.press("Escape")
        self.assertTrue(p.is_hidden(".bulk"))
        self.assertEqual(self.ticks(p), [])
        self.assertEqual(self.errors, [])

    def test_bulk_disable_then_enable(self):
        self.fresh()
        p = self.page()
        p.goto(self.base + "#/indexers")
        p.wait_for_selector(READY)
        self.tick(p, 5, 9, 2)  # TV feed, Failing feed (its site answers 404), TorrentLeech (off)
        p.click(".bulk [data-bulk=disable]")
        p.wait_for_selector(".toast.tone-ok")
        self.assertIn("Disabled 2 indexers.", p.text_content(".toast"))
        self.assertIn("1 indexer already disabled", p.text_content(".toast"))
        self.assertFalse(dredgr("GET", "indexers/5")[1]["enable"])
        self.assertFalse(dredgr("GET", "indexers/9")[1]["enable"])
        self.assertEqual(self.ticks(p), [2, 5, 9])  # kept for the next action
        p.click(".toast-close")
        p.click(".bulk [data-bulk=enable]")
        p.wait_for_selector(".toast.tone-danger")
        self.assertIn("2 of 3 indexers were not enabled", p.text_content(".toast-title"))
        self.assertIn("Failing feed:", p.text_content(".toast-detail"))
        self.assertTrue(dredgr("GET", "indexers/5")[1]["enable"])
        self.assertFalse(dredgr("GET", "indexers/9")[1]["enable"])
        self.assertEqual(p.text_content(".toast-action"), "Enable these 2 anyway")
        p.click(".toast-action")
        p.wait_for_selector(".toast.tone-ok")
        self.assertIn("Enabled 2 indexers.", p.text_content(".toast"))
        self.assertTrue(dredgr("GET", "indexers/9")[1]["enable"])
        self.assertTrue(dredgr("GET", "indexers/2")[1]["enable"])
        self.assertEqual(self.errors, [])

    def test_bulk_priority_and_tags(self):
        self.fresh()
        p = self.page()
        p.goto(self.base + "#/indexers")
        p.wait_for_selector(READY)
        self.tick(p, 5, 11, 10)  # tags: tv, tv, movies
        p.click(".bulk [data-bulk=priority]")
        p.wait_for_selector("dialog[open] #bulk-prio")
        self.assertEqual(p.evaluate("document.activeElement.id"), "bulk-prio")
        self.assertEqual(p.input_value("#bulk-prio"), "25")  # all the same
        p.fill("#bulk-prio", "51")
        p.keyboard.press("Enter")
        self.assertEqual(p.get_attribute("#bulk-prio", "aria-invalid"), "true")
        self.assertIn("1 to 50", p.text_content("#bulk-prio-error"))
        p.fill("#bulk-prio", "7")
        p.keyboard.press("Enter")
        p.wait_for_selector(".toast.tone-ok")
        self.assertIn("Priority 7 set on 3 indexers.", p.text_content(".toast"))
        self.assertEqual([dredgr("GET", f"indexers/{i}")[1]["priority"] for i in (5, 10, 11)], [7, 7, 7])
        self.assertEqual(p.evaluate("document.activeElement.dataset.bulk"), "priority")
        p.click(".toast-close")
        p.click(".bulk [data-bulk=tags]")
        p.wait_for_selector("dialog[open] .tag-option")
        boxes = {o.text_content().split("new")[0].split(" of ")[0].rstrip("0123456789 "): o
                 for o in p.locator("dialog[open] .tag-option").all()}
        tv = boxes["tv"].locator("input")
        self.assertTrue(tv.evaluate("b => b.indeterminate"))  # 2 of 3 hold it
        self.assertIn("2 of 3", boxes["tv"].text_content())
        tv.click()  # some -> all
        boxes["movies"].locator("input").click()  # some -> all
        boxes["movies"].locator("input").click()  # all -> none
        p.fill("#bulk-tag-new", "Bad tag!")
        p.press("#bulk-tag-new", "Enter")
        self.assertIn("A tag takes letters, digits", p.text_content("#bulk-tag-error"))
        p.fill("#bulk-tag-new", "Bulk-New")
        p.press("#bulk-tag-new", "Enter")  # added to the list, ticked; the dialog stays
        self.assertTrue(p.is_visible("dialog[open]"))
        self.assertTrue(p.is_checked("dialog[open] .tag-option:has-text('bulk-new') input"))
        p.click("dialog[open] button[value=ok]")
        p.wait_for_selector(".toast.tone-ok")
        self.assertIn("Tags changed on 3 indexers.", p.text_content(".toast"))
        _, tags = dredgr("GET", "tags")
        by = {t["label"]: t for t in tags}
        self.assertEqual(sorted(by["tv"]["indexerIds"]), [5, 10, 11])
        self.assertEqual(by["movies"]["indexerIds"], [])
        self.assertEqual(sorted(by["bulk-new"]["indexerIds"]), [5, 10, 11])
        self.assertIn("bulk-new", p.text_content("tr[data-id='10'] .c-tags"))
        self.assertEqual(self.errors, [])

    def test_bulk_test(self):
        p = self.page()
        p.goto(self.base + "#/indexers")
        p.wait_for_selector(READY)
        self.tick(p, 5, 9)
        p.click(".bulk [data-bulk=test]")
        p.wait_for_selector(".toast.tone-danger")
        self.assertIn("1 of 2 indexers failed its test", p.text_content(".toast-title"))
        self.assertIn("Failing feed:", p.text_content(".toast-detail"))
        self.assertIn("Back-off", p.text_content("tr[data-id='9'] .c-status"))  # read again after
        self.assertEqual(p.get_attribute(".bulk [data-bulk=test]", "aria-disabled"), "false")
        self.assertEqual(self.errors, [])

    def test_bulk_delete(self):
        self.fresh()
        p = self.page()
        p.goto(self.base + "#/indexers")
        p.wait_for_selector(READY)
        self.tick(p, 10, 11)
        p.click(".bulk [data-bulk=delete]")
        p.wait_for_selector("dialog[open]")
        self.assertIn("Delete 2 indexers?", p.text_content("dialog[open] h2"))
        self.assertIn("Movies feed", p.text_content("dialog[open] .name-list"))
        p.click("dialog[open] button[value=cancel]")
        self.assertEqual(p.evaluate("document.activeElement.dataset.bulk"), "delete")
        self.assertEqual(dredgr("GET", "indexers/10")[0], 200)
        p.click(".bulk [data-bulk=delete]")
        p.click("dialog[open] button[value=ok]")
        p.wait_for_selector(".toast.tone-ok")
        self.assertIn("Deleted 2 indexers.", p.text_content(".toast"))
        self.assertEqual(p.locator("#content tbody tr").count(), 9)
        self.assertTrue(p.is_hidden(".bulk"))
        self.assertEqual(p.evaluate("document.activeElement.classList.contains('row-link')"), True)
        self.assertEqual(dredgr("GET", "indexers/10")[0], 404)
        self.assertEqual(dredgr("GET", "indexers/11")[0], 404)
        self.assertEqual(self.errors, [])

    def test_verification_level(self):
        p = self.page()
        p.goto(self.base + "#/indexers/1")  # 1337x, a definition
        p.wait_for_selector(".fact:has-text('Verified') dd:not(:has-text('…'))")
        text = p.text_content(".fact:has-text('Verified') dd")
        self.assertRegex(text, r"^[A-Z].* · level [0-3] of 3$")  # the words first
        self.assertTrue(p.get_attribute(".fact:has-text('Verified') .level", "title"))
        p.goto(self.base + "#/indexers/5")  # a Generic Torznab feed: no definition
        p.wait_for_selector("#ix-detail-title:text-is('TV feed')")
        self.assertEqual(p.locator(".fact:has-text('Verified')").count(), 0)
        self.assertEqual(self.errors, [])


    # ---- the command palette -------------------------------------------------------------------

    def palette(self, p, key="Control+k"):
        p.keyboard.press(key)
        p.wait_for_selector(".palette[open] [role=option]")
        self.assertTrue(p.evaluate("document.activeElement.classList.contains('palette-input')"))

    def active_option(self, p):
        return p.evaluate("document.getElementById(document.querySelector('.palette-input')"
                          ".getAttribute('aria-activedescendant'))?.textContent")

    def test_palette_goes_and_finds(self):
        p = self.page()
        p.goto(self.base + "#/indexers")
        p.wait_for_selector(READY)
        p.click("tr[data-id='5'] .row-link")
        p.wait_for_selector("#ix-detail-title:text-is('TV feed')")
        p.focus("tr[data-id='5'] .row-link")
        self.palette(p)
        self.assertIn("Test TV feed", self.active_option(p))  # the detail's actions first
        p.keyboard.press("ArrowDown")
        self.assertIn("TV feed", self.active_option(p))
        self.assertNotIn("Test", self.active_option(p))
        p.keyboard.press("ArrowUp")
        p.keyboard.press("ArrowUp")  # wraps to the last
        self.assertIn("Sign out", self.active_option(p))
        p.keyboard.press("Escape")
        p.wait_for_selector(".palette", state="hidden")
        self.assertEqual(p.evaluate("document.activeElement.closest('tr')?.dataset.id"), "5")  # focus back
        self.palette(p)
        p.keyboard.press("Control+k")  # again: closes
        p.wait_for_selector(".palette", state="hidden")
        # A screen by name.
        self.palette(p)
        p.keyboard.type("heal")
        self.assertEqual(self.active_option(p), "Health")
        p.keyboard.press("Enter")
        p.wait_for_selector("#content[data-screen=system][data-state=ready]")
        self.assertTrue(p.url.endswith("#/system"))
        self.assertEqual(p.evaluate("document.activeElement.id"), "title")
        # An indexer from another screen: its letters in order, its tag or definition find it too.
        self.palette(p)
        p.wait_for_selector(".palette-foot:has-text('11 indexers')")
        p.keyboard.type("ptp")
        self.assertIn("PassThePopcorn", self.active_option(p))
        p.fill(".palette-input", "torrentleech")
        p.wait_for_selector(".palette [role=option]:has-text('TorrentLeech')")
        self.assertEqual(p.text_content(".palette-group-name"), "Indexers")  # the best match's group first
        p.keyboard.press("Enter")
        p.wait_for_selector("#ix-detail-title:text-is('TorrentLeech')")
        self.assertTrue(p.url.endswith("#/indexers/2"))
        # Nothing matches: said, and Enter does nothing.
        self.palette(p)
        p.keyboard.type("zzzq")
        self.assertIn("Nothing matches", p.text_content(".palette-empty"))
        p.keyboard.press("Enter")
        self.assertTrue(p.is_visible(".palette"))
        p.keyboard.press("Escape")
        # The pointer: a click on an option runs it.
        p.click("button:is(.go-button, .go-small):visible")
        p.wait_for_selector(".palette[open] [role=option]")
        p.click(".palette [role=option]:has-text('Theme: Dark')")
        self.assertEqual(p.get_attribute("html", "data-theme"), "dark")
        self.assertEqual(self.errors, [])

    def test_palette_actions(self):
        self.fresh()
        p = self.page()
        p.goto(self.base + "#/indexers/5")
        p.wait_for_selector("#ix-detail-title:text-is('TV feed')")
        self.palette(p)
        p.keyboard.type("disable")
        self.assertEqual(self.active_option(p), "Disable TV feed")
        p.keyboard.press("Enter")
        p.wait_for_selector("#ix-enable[aria-checked=false]:not([aria-busy])")
        self.assertFalse(dredgr("GET", "indexers/5")[1]["enable"])
        # A filter, then the ticked rows' actions.
        self.palette(p)
        p.keyboard.type("show disabled")
        p.keyboard.press("Enter")
        p.wait_for_selector("#content tbody tr[data-id='5']")
        self.assertIn("status=disabled", p.url)
        self.palette(p)
        p.keyboard.type("close the details")
        p.keyboard.press("Enter")
        p.wait_for_selector("#ix-detail", state="hidden")
        self.palette(p)
        p.keyboard.type("select all")
        p.keyboard.press("Enter")
        p.wait_for_selector(".bulk:not([hidden])")
        self.assertEqual(p.locator("tbody tr.picked").count(), p.locator("tbody tr").count())
        self.palette(p)
        p.keyboard.type("enable")
        self.assertRegex(self.active_option(p), r"^Enable \d+ selected$")
        p.keyboard.press("Escape")
        # Not over another dialog: a delete being confirmed keeps the key to itself.
        p.goto(self.base + "#/indexers/5")
        p.wait_for_selector("#ix-delete")
        p.click("#ix-delete")
        p.wait_for_selector("dialog[open]")
        p.keyboard.press("Control+k")
        self.assertEqual(p.locator(".palette[open]").count(), 0)
        self.assertEqual(self.errors, [])

    def test_import_from_prowlarr(self):
        self.fresh()
        fixture("up", "empty")
        p = self.page()
        posts = []
        p.on("request", lambda r: posts.append(r.url) if r.method == "POST" else None)
        p.goto(self.base + "#/")
        p.click("#content .ix-none a:has-text('Import from Prowlarr')")
        p.wait_for_selector("#content[data-state=ready] .drop")
        self.assertTrue(p.url.endswith("#/import"))
        self.assertEqual(p.get_attribute(".nav-link[aria-current=page]", "href"), "#/indexers")
        # Not a zip: refused here, nothing sent.
        p.set_input_files("#import-file", files=[{"name": "notes.txt", "mimeType": "text/plain", "buffer": b"hello"}])
        p.wait_for_selector(".import-problem:has-text('is not a .zip file')")
        self.assertEqual(posts, [])
        self.assertEqual(p.get_attribute(".import-problem", "role"), "alert")
        # Dropped (anywhere on the page): a .zip dredgr cannot read, its 400 shown.
        dt = p.evaluate_handle("""() => { const d = new DataTransfer();
            d.items.add(new File(["not a zip"], "prowlarr_backup.zip", {type: "application/zip"})); return d; }""")
        p.dispatch_event(".import", "drop", {"dataTransfer": dt})
        p.wait_for_selector(".import-problem:has-text('dredgr cannot read this backup')")
        self.assertIn("could not be read", p.text_content(".problem-detail"))
        self.assertEqual(len(posts), 1)
        self.assertFalse(p.is_disabled(".drop button"))
        # The backup, its answer held while the user goes elsewhere: the import goes on, a note
        # says when it ends and leads to the report, kept.
        held = []
        p.route("**/dredgr/v1/import", lambda route: held.append(route))
        p.set_input_files("#import-file", str(ROOT / "verify/golden/prowlarr-2.7.0.5723/import/backup.zip"))
        p.wait_for_selector(".drop button[disabled]:has-text('Importing…')")
        self.assertIn("backup.zip", p.text_content(".import-status"))
        p.click(".nav-link[href='#/system']")
        p.wait_for_selector(READY)
        p.goto(self.base + "#/import")  # back while it runs: still busy, nothing sent twice
        p.wait_for_selector(".drop button[disabled]")
        p.click(".nav-link[href='#/system']")
        p.wait_for_selector(READY)
        while not held:
            p.wait_for_timeout(20)
        self.assertEqual(len(held), 1)
        held[0].continue_()
        p.click(".toast button:has-text('View the report')")
        p.wait_for_selector(".import-report")
        p.unroute("**/dredgr/v1/import")
        self.assertTrue(p.url.endswith("#/import/report"))
        self.assertEqual(p.text_content(".count-box:has(dt:text-is('Indexers')) dd"), "11")
        # The backup's notes (folder, download clients, listen, log level, grabs, the key's override):
        # 7 now that dredgr builds the trackers whose "not imported" notes made it 9.
        self.assertEqual(p.locator(".note").count(), 7)
        p.reload()
        # The backup's sign-in came without a user dredgr can read: a login is set first.
        p.wait_for_selector("#set-user")
        p.fill("#set-user", "owner")
        p.fill("#set-password", "pw-import")
        p.fill("#set-again", "pw-import")
        p.press("#set-again", "Enter")
        p.wait_for_selector(".import-report")
        self.assertIn("backup.zip", p.text_content(".report-head"))
        p.click(".report-actions a")
        p.wait_for_selector(READY + " tbody tr")
        self.assertEqual(p.locator("#content tbody tr").count(), 11)
        # A second import: the picker links the last report; dredgr refuses, naming what it holds.
        p.goto(self.base + "#/import")
        p.wait_for_selector(".import-last a[href='#/import/report']")
        self.assertIn("already has 11 indexers", p.text_content(".import-notice"))
        p.set_input_files("#import-file", str(ROOT / "verify/golden/prowlarr-2.7.0.5723/import/backup.zip"))
        p.wait_for_selector(".import-problem:has-text('dredgr is not empty')")
        self.assertIn("1337x", p.text_content(".problem-detail"))
        self.assertEqual(self.errors, [])

    def test_add_indexer(self):
        self.fresh()
        p = self.page()
        posts = []
        p.on("request", lambda r: posts.append(r.url) if r.method == "POST" and "/indexers" in r.url else None)
        p.goto(self.base + "#/indexers")
        p.wait_for_selector(READY)
        p.click("#content .add-btn")
        p.wait_for_selector(READY + " #add-rows tr")
        self.assertTrue(p.url.endswith("#/add"))
        self.assertEqual(p.get_attribute(".nav-link[aria-current=page]", "href"), "#/indexers")
        for _ in range(100):  # wait_for_function evaluates a string: the CSP refuses it
            if p.evaluate("document.activeElement?.id") == "add-filter":
                break
            p.wait_for_timeout(20)
        self.assertEqual(p.evaluate("document.activeElement?.id"), "add-filter")
        depth = p.evaluate("history.length")
        p.keyboard.type("generic")
        p.click("#content [data-protocol=torrent]")
        for _ in range(100):  # replaceState: no navigation to wait for
            if p.url.endswith("#/add?q=generic&protocol=torrent"):
                break
            p.wait_for_timeout(20)
        self.assertTrue(p.url.endswith("#/add?q=generic&protocol=torrent"), p.url)
        self.assertEqual(p.text_content("#add-rows tr:first-child .row-link"), "Generic Torznab")
        self.assertNotIn("Usenet", p.text_content("#add-rows"))
        self.assertEqual(p.evaluate("history.length"), depth)
        p.focus("#add-filter")
        p.keyboard.press("Enter")
        p.wait_for_selector(READY + " #add-save")
        self.assertTrue(p.url.endswith("#/add/torznab"))
        # A taken name, said when the field is left; a bad address, said on Save: nothing sent.
        p.fill("#add-name", "movies FEED")
        p.focus("#add-url")
        p.wait_for_selector("#add-name-error:has-text('Another indexer is called')")
        p.fill("#add-name", "Added feed")
        self.assertEqual(p.text_content("#add-name-error"), "")  # corrected as typed
        p.fill("#add-url", "http://127.0.14.5:18100/site/syncall/?x=1")
        p.click("#add-save")
        p.wait_for_selector("#add-url-error:has-text('Leave the query')")
        self.assertEqual(p.evaluate("document.activeElement.id"), "add-url")
        self.assertEqual(posts, [])
        # A working site: tested before saving (Test saves nothing), then saved, its detail shown.
        p.fill("#add-url", "http://127.0.14.5:18100/site/syncall/")
        tests = []
        p.on("request", lambda r: tests.append(json.loads(r.post_data or "null")) if r.method == "POST" and r.url.endswith("/indexer-test") else None)
        p.click("#add-test")
        p.wait_for_selector("#add-problem.ok:has-text('Works: the site gave')")
        self.assertIn("Nothing is saved yet", p.text_content("#add-problem"))
        self.assertEqual(p.text_content("#add-test"), "Test")
        self.assertEqual([(t["name"], t["kind"], t["baseUrl"]) for t in tests], [("Added feed", "torznab", "http://127.0.14.5:18100/site/syncall/")])
        self.assertEqual(posts, [])
        self.assertNotIn("Added feed", [ix["name"] for ix in dredgr("GET", "indexers")[1]])
        p.click("#add-save")
        p.wait_for_selector(READY + " #ix-detail-title:has-text('Added feed')")
        self.assertRegex(p.url, r"#/indexers/\d+$")
        self.assertIn("Added Added feed.", p.text_content(".toasts"))
        self.assertEqual(len(posts), 1)
        self.assertNotIn("forceSave", posts[0])
        _, made = dredgr("GET", "indexers")
        new = [ix for ix in made if ix["name"] == "Added feed"][0]
        self.assertEqual((new["kind"], new["baseUrl"], new["enable"], new["generic"]["apiPath"], new["generic"]["apiKeySet"]),
                         ("torznab", "http://127.0.14.5:18100/site/syncall/", True, "/api", False))
        # A site that is down: dredgr's reason, then saved untested on request.
        p.goto(self.base + "#/add/newznab")
        p.wait_for_selector(READY + " #add-save")
        p.fill("#add-name", "Down site")
        p.fill("#add-url", "http://127.0.0.1:9")
        p.fill("#add-key", "abc")
        p.click("#add-test")
        p.wait_for_selector("#add-problem:has-text('The site\\'s test failed')")
        self.assertIn("127.0.0.1:9", p.text_content("#add-problem .problem-detail"))
        self.assertFalse(p.evaluate("document.getElementById('add-problem').classList.contains('ok')"))
        p.click("#add-save")
        p.wait_for_selector("#add-problem:has-text('Not saved')")
        self.assertIn("127.0.0.1:9", p.text_content("#add-problem .problem-detail"))
        self.assertEqual(p.evaluate("document.activeElement.textContent"), "Save without testing")
        p.click("#add-problem button:has-text('Save without testing')")
        p.wait_for_selector(READY + " #ix-detail-title:has-text('Down site')")
        self.assertIn("without testing", p.text_content(".toasts"))
        self.assertIn("forceSave=true", posts[-1])
        _, made = dredgr("GET", "indexers")
        down = [ix for ix in made if ix["name"] == "Down site"][0]
        self.assertEqual((down["kind"], down["generic"]["apiKeySet"]), ("newznab", True))
        # A preset that needs a key: refused here without one.
        n = len(posts)
        p.goto(self.base + "#/add?q=dog")
        p.wait_for_selector(READY + " #add-rows tr")
        p.click("#add-rows a:has-text('DOGnzb')")
        p.wait_for_selector(READY + " #add-save")
        self.assertEqual(p.input_value("#add-url"), "https://api.dognzb.cr")
        p.click("#add-save")
        p.wait_for_selector("#add-key-error:has-text('needs your API key')")
        self.assertEqual(len(posts), n)
        # Back to the picker as it was.
        p.click(".back-link.always")
        p.wait_for_selector(READY + " #add-rows tr")
        self.assertTrue(p.url.endswith("#/add?q=dog"))
        self.assertEqual(p.input_value("#add-filter"), "dog")
        # The palette, from another screen.
        p.goto(self.base + "#/system")
        p.wait_for_selector(READY)
        p.keyboard.press("Control+k")
        p.wait_for_selector(".palette[open]")
        p.keyboard.type("add ind")
        p.keyboard.press("Enter")
        p.wait_for_selector(READY + " #add-rows tr")
        self.assertTrue(p.url.endswith("#/add"))
        self.assertEqual(self.errors, [])

    def test_add_from_definition(self):
        self.fresh()
        p = self.page()
        posts = []
        p.on("request", lambda r: posts.append((r.url, json.loads(r.post_data or "null")))
             if r.method == "POST" and r.url.split("?")[0].endswith("/indexers") else None)
        p.goto(self.base + "#/add?q=1337x")
        p.wait_for_selector(READY + " #add-rows tr")
        p.focus("#add-filter")
        p.keyboard.press("Enter")
        p.wait_for_selector(READY + " #add-save")
        self.assertTrue(p.url.endswith("#/add/definition/1337x"), p.url)
        self.assertEqual(p.input_value("#add-name"), "1337x (2)")  # the user has a 1337x
        self.assertIn("Same releases as Prowlarr", p.text_content(".add-facts"))
        # The definition's text: tags dropped, its <br> a line break; dredgr's own for FlareSolverr.
        info = p.locator(".setting-info .info-text").first.inner_text()
        self.assertIn("all results.\nNote:", info)
        self.assertNotIn("<", p.text_content(".add-settings"))
        self.assertIn("Bot protection", p.text_content(".add-settings"))
        text = p.evaluate("""import(new URL('screens/indexer-form.js', document.querySelector('script[type=module]').src)).then(m => m.infoText(
            'Go to <a href="https://site.example/x" target="_blank">your <b>profile</b></a>:<ol><li>Copy &lt;it&gt;</li>'
            + '<li>Paste &amp; save&#33;</li></ol>Then\\n  wait.<script>alert(1)</script><img src=x onerror=y>'))""")
        self.assertEqual(text, "Go to your profile (https://site.example/x):\n• Copy <it>\n• Paste & save!\nThen wait.alert(1)")
        # The address: the definition's links, or another one (a bad one said on Save, nothing sent).
        self.assertEqual(p.input_value("#add-site"), "https://1337x.to/")
        self.assertEqual(p.locator("#add-site option").count(), 6)
        self.assertFalse(p.is_visible("#add-url"))
        p.select_option("#add-site", "")
        self.assertEqual(p.evaluate("document.activeElement.id"), "add-url")
        p.fill("#add-url", "ftp://x")
        p.click("#add-save")
        p.wait_for_selector("#add-url-error:has-text('http://')")
        self.assertEqual(posts, [])
        p.fill("#add-url", "http://127.0.14.9:18100/site/none/")
        p.fill("#add-set-0", "someone")
        p.select_option("#add-set-4", "magnet:")
        p.check("#add-set-6")
        p.click("#add-save")
        p.wait_for_selector("#add-problem:has-text('Not saved')")
        p.click("#add-problem button:has-text('Save without testing')")
        p.wait_for_selector(READY + " #ix-detail-title:has-text('1337x (2)')")
        self.assertEqual(len(posts), 2)
        self.assertIn("forceSave=true", posts[1][0])
        self.assertEqual(posts[1][1], {"name": "1337x (2)", "kind": "definition", "definition": "1337x", "enable": True,
                                       "baseUrl": "http://127.0.14.9:18100/site/none/", "settings": [
                                           {"name": "uploader", "value": "someone"},
                                           {"name": "fallbackdownloadlink", "value": "magnet:"},
                                           {"name": "disablesort", "value": "true"}]})
        _, made = dredgr("GET", "indexers")
        new = [ix for ix in made if ix["name"] == "1337x (2)"][0]
        self.assertEqual(new["baseUrl"], "http://127.0.14.9:18100/site/none/")
        self.assertEqual({x["name"]: x["value"] if not x["secret"] else x["set"] for x in new["settings"]},
                         {"uploader": True, "fallbackdownloadlink": "magnet:", "disablesort": "true"})
        # A native tracker: its required settings refused empty, nothing sent; a multi-select joined.
        p.goto(self.base + "#/add/native/hdbits")
        p.wait_for_selector(READY + " #add-save")
        self.assertIn("Built into dredgr", p.text_content(".add-facts"))
        p.click("#add-save")
        p.wait_for_selector("#add-set-0-error:has-text('Enter your username')")
        self.assertIn("Enter your passkey", p.text_content("#add-set-1-error"))
        self.assertEqual(p.evaluate("document.activeElement.id"), "add-set-0")
        self.assertEqual(len(posts), 2)
        p.fill("#add-set-0", "me")
        p.fill("#add-set-1", "pass key ")  # a secret is sent as typed
        self.assertEqual(p.get_attribute("#add-set-1", "type"), "password")
        p.click("button[aria-label='Show the passkey as typed']")
        self.assertEqual(p.get_attribute("#add-set-1", "type"), "text")
        p.check("#add-set-2-0")
        p.check("#add-set-2-4")
        p.uncheck("#add-set-6")
        p.select_option("#add-site", "")
        p.fill("#add-url", "http://127.0.0.1:9/")
        p.uncheck("#add-enable")
        p.click("#add-save")
        p.wait_for_selector(READY + " #ix-detail-title:has-text('HDBits')")
        self.assertNotIn("forceSave", posts[-1][0])
        self.assertEqual(posts[-1][1], {"name": "HDBits", "kind": "native", "definition": "hdbits", "enable": False,
                                        "baseUrl": "http://127.0.0.1:9/", "settings": [
                                            {"name": "username", "value": "me"}, {"name": "apiKey", "value": "pass key "},
                                            {"name": "codecs", "value": "1,5"}, {"name": "useFilenames", "value": "false"}]})
        # A select whose definition gives no default: chosen before anything is sent.
        n = len(posts)
        p.goto(self.base + "#/add/definition/korsar")
        p.wait_for_selector(READY + " #add-save")
        self.assertIn("How to get the cookie", p.text_content(".add-settings"))
        self.assertEqual(p.input_value("#add-set-4"), "")
        p.click("#add-save")
        p.wait_for_selector("#add-set-4-error:has-text('Choose')")
        self.assertEqual(len(posts), n)
        p.select_option("#add-set-4", "sz")
        self.assertEqual(p.text_content("#add-set-4-error"), "")  # corrected as chosen
        # A feed's address keeps its query.
        p.goto(self.base + "#/add/native/torrentrss")
        p.click("dialog[open] button[value=leave]")  # the choice made above, not saved: asked first
        p.wait_for_selector(READY + " #add-url")
        self.assertEqual(p.locator("#add-site").count(), 0)
        p.fill("#add-url", "http://127.0.14.9:18100/rss?passkey=x&cat=1")
        p.fill("#add-set-2", "1,5")
        p.uncheck("#add-enable")
        p.click("#add-save")
        p.wait_for_selector("#add-set-2-error:has-text('number')")
        p.fill("#add-set-2", "1.5")
        p.click("#add-save")
        p.wait_for_selector(READY + " #ix-detail-title:has-text('Torrent RSS Feed')")
        self.assertEqual(posts[-1][1]["baseUrl"], "http://127.0.14.9:18100/rss?passkey=x&cat=1")
        self.assertEqual(posts[-1][1]["settings"], [{"name": "defaultReleaseSize", "value": "1.5"}])
        self.assertEqual(self.errors, [])

    def test_add_offered_limits(self):
        """A definition's offered limits (/definitions) pre-filled and shown;
        sent unless emptied; none for a definition without one."""
        self.fresh()
        p = self.page()
        posts = []
        p.on("request", lambda r: posts.append(json.loads(r.post_data or "null"))
             if r.method == "POST" and r.url.split("?")[0].endswith("/indexers") else None)
        p.goto(self.base + "#/add/native/torrentscsv")
        p.wait_for_selector(READY + " #add-save")
        self.assertEqual([p.input_value("#opt-query"), p.input_value("#opt-unit")], ["", "day"])
        self.assertFalse(p.is_visible("#opt-query"))  # "More options" closed
        p.goto(self.base + "#/add/native/ptp")
        p.wait_for_selector(READY + " #add-title:has-text('PassThePopcorn')")
        self.assertEqual([p.input_value("#opt-query"), p.input_value("#opt-grab"), p.input_value("#opt-unit")], ["150", "", "hour"])
        self.assertTrue(p.is_visible("#opt-query"))
        self.assertIn("site's own limit", p.text_content("#opt-limits-hint"))
        settings = p.locator(".add-settings input:not([type=checkbox])")
        settings.nth(0).fill("flowuser")
        settings.nth(1).fill("flowkey")
        p.uncheck("#add-enable")  # saved untested: the mock has no PassThePopcorn
        p.click("#add-save")
        p.wait_for_selector(READY + " #ix-detail-title:has-text('PassThePopcorn')")
        self.assertEqual([posts[-1].get("queryLimit"), posts[-1].get("limitsUnit"), "grabLimit" in posts[-1]], [150, "hour", False])
        self.assertEqual(self.errors, [])

    def test_add_options(self):
        """The options every kind shares. Each refused in place (one under "More options"
        opens it), nothing sent; a tag typed and not added is made with the save; only what differs
        from dredgr's default sent, and stored as sent; Newznab offers no seeding or redirect."""
        self.fresh()
        p = self.page()
        sent = []
        p.on("request", lambda r: sent.append((r.url.split("?")[0].rsplit("/", 1)[1], json.loads(r.post_data or "null")))
             if r.method == "POST" else None)
        p.goto(self.base + "#/add/torznab")
        p.wait_for_selector(READY + " #add-save")
        p.fill("#add-name", "With options")
        p.fill("#add-url", "http://127.0.0.1:9")
        p.uncheck("#add-enable")  # saved untested: the site is down
        self.assertEqual(p.input_value("#opt-priority"), "25")
        self.assertFalse(p.is_visible("#opt-ratio"))  # under "More options", closed
        p.fill("#opt-priority", "0")
        p.click("#add-save")
        p.wait_for_selector("#opt-priority-error:has-text('1 to 50')")
        self.assertEqual(p.evaluate("document.activeElement.id"), "opt-priority")
        p.fill("#opt-priority", "7")
        p.click("#content .opt-more summary")
        p.fill("#opt-ratio", "0")
        p.click("#content .opt-more summary")  # closed again
        p.click("#add-save")
        p.wait_for_selector("#opt-ratio-error:has-text('above 0')")
        self.assertTrue(p.is_visible("#opt-ratio"), "the invalid field's group opened")
        self.assertEqual(p.evaluate("document.activeElement.id"), "opt-ratio")
        self.assertEqual(sent, [])
        # A new tag: refused in place when it is no tag; Enter in the field adds it, not the form's submit.
        p.fill("#opt-tag-new", "4k uhd")
        p.press("#opt-tag-new", "Enter")
        p.wait_for_selector("#opt-tag-new-error:has-text('no spaces: 4k-uhd')")
        self.assertEqual(sent, [])
        p.fill("#opt-tag-new", "Fresh-One")
        p.press("#opt-tag-new", "Enter")
        p.wait_for_selector(".tag-pick:has-text('fresh-one') input:checked")
        self.assertEqual(p.input_value("#opt-tag-new"), "")
        p.fill("#opt-tag-new", "later")  # typed, not added: made with the save
        p.check(".tag-pick:has-text('tv') input")
        p.select_option("#opt-profile", label="Interactive")
        self.assertIn("needs 7 seeders", p.text_content("#opt-profile-hint"))
        self.assertIn("profile's (7)", p.text_content("#opt-seeders-hint"))
        p.fill("#opt-ratio", "1,5")  # a decimal comma read as the dot it means, never as 15
        p.fill("#opt-query", "100")
        p.select_option("#opt-unit", "hour")
        p.fill("#opt-timeout", "30")
        p.check("#opt-redirect")
        p.fill("#opt-seeders", "0")
        p.fill("#opt-packtime", "90")
        p.check("#opt-magnet")
        p.fill("#opt-vip", "2027-03-01")
        p.click("#add-save")
        p.wait_for_selector(READY + " #ix-detail-title:has-text('With options')")
        _, tags = dredgr("GET", "tags")
        tid = {t["label"]: t["id"] for t in tags}
        self.assertEqual([x for x in sent if x[0] == "tags"], [("tags", {"label": "fresh-one"}), ("tags", {"label": "later"})])
        body = [x[1] for x in sent if x[0] == "indexers"]
        self.assertEqual(body, [{
            "name": "With options", "kind": "torznab", "baseUrl": "http://127.0.0.1:9",
            "generic": {"apiPath": "/api", "apiKey": None, "additionalParameters": None},
            "priority": 7, "tags": [tid["tv"], tid["fresh-one"], tid["later"]],
            "syncProfileId": 2, "requestTimeoutSeconds": 30, "queryLimit": 100, "limitsUnit": "hour", "redirect": True,
            "vipExpiration": "2027-03-01",
            "torrent": {"minimumSeeders": 0, "seedRatio": 1.5, "packSeedTimeMinutes": 90, "preferMagnetUrl": True},
            "enable": False}])
        _, ixs = dredgr("GET", "indexers")
        ix = [x for x in ixs if x["name"] == "With options"][0]
        self.assertEqual((ix["priority"], sorted(ix["tags"]), ix["syncProfileId"], ix["requestTimeoutSeconds"], ix["queryLimit"],
                          ix["grabLimit"], ix["limitsUnit"], ix["redirect"], ix["vipExpiration"], ix["torrent"]),
                         (7, sorted([tid["tv"], tid["fresh-one"], tid["later"]]), 2, 30, 100, None, "hour", True, "2027-03-01",
                          {"minimumSeeders": 0, "seedRatio": 1.5, "seedTimeMinutes": None, "packSeedTimeMinutes": 90,
                           "preferMagnetUrl": True}))
        # Newznab: no seeding, no redirect (always on); the profile's words without seeders.
        p.goto(self.base + "#/add/newznab")
        p.wait_for_selector(READY + " #add-save")
        self.assertEqual(p.locator("#opt-seeders, #opt-ratio, #opt-magnet, #opt-redirect").count(), 0)
        self.assertNotIn("seeder", p.text_content("#opt-profile-hint"))
        # A definition: its options sent beside its settings.
        n = len(sent)
        p.goto(self.base + "#/add/definition/1337x")
        p.wait_for_selector(READY + " #add-save")
        self.assertEqual(p.locator("#opt-redirect").count(), 0)  # a definition's grabs go through dredgr
        p.fill("#opt-priority", "3")
        p.uncheck("#add-enable")
        p.click("#add-save")
        p.wait_for_selector(READY + " #ix-detail-title:has-text('1337x (2)')")
        self.assertEqual(sent[n:], [("indexers", {"name": "1337x (2)", "kind": "definition", "definition": "1337x",
                                                  "baseUrl": "https://1337x.to/", "settings": [], "priority": 3, "enable": False})])
        self.assertEqual(self.errors, [])


    def test_edit_indexer(self):
        """Editing. The form filled from the indexer, secrets shown as set (empty keeps,
        Remove empties one that may be empty, a required one cannot be removed); only a real change
        sent, as a PATCH of what changed; leaving with changes asks (Cancel, the
        navigation, Back), saving or leaving unchanged does not; a config-file indexer read only."""
        self.fresh()
        p = self.page()
        sent = []
        p.on("request", lambda r: sent.append((r.method, r.url.split("/dredgr/v1/")[1].split("?")[0], json.loads(r.post_data or "null")))
             if r.method in ("PUT", "PATCH", "POST") else None)
        put = lambda: [x[2] for x in sent if x[0] == "PATCH"]  # noqa: E731

        # A Generic site, from its detail: filled, the key set and not shown; unchanged, nothing sent.
        p.goto(self.base + "#/indexers/5")  # TV feed
        p.click("#ix-edit")
        p.wait_for_selector(READY + " #add-save")
        self.assertTrue(p.url.endswith("#/edit/5"))
        _, tv = dredgr("GET", "indexers/5")
        self.assertEqual([p.input_value(s) for s in ("#add-name", "#add-url", "#add-path", "#add-key", "#add-params", "#opt-priority")],
                         ["TV feed", tv["baseUrl"], "/api", "", "&extended=1", "25"])
        self.assertIn("Leave it empty to keep the saved one.", p.text_content("#add-key-hint"))
        self.assertEqual(p.text_content("label[for=add-key] .secret-state"), "Set")
        self.assertTrue(p.is_checked(".tag-pick:has-text('tv') input"))
        p.click("#add-save")
        p.wait_for_selector(READY + " #ix-detail-title:has-text('TV feed')")
        p.wait_for_selector(".toast:has-text('Nothing changed in TV feed.')")
        self.assertEqual(sent, [])

        # A change: only what changed (the parameters removed: null); the key kept (not sent).
        p.goto(self.base + "#/edit/5")
        p.wait_for_selector(READY + " #add-save")
        p.fill("#opt-priority", "9")
        p.fill("#add-params", "")
        p.uncheck(".tag-pick:has-text('tv') input")
        p.uncheck("#add-enable")
        p.click("#add-save")
        p.wait_for_selector(READY + " #ix-detail-title:has-text('TV feed')")
        p.wait_for_selector(".toast:has-text('Saved TV feed.')")
        self.assertEqual(put(), [{"priority": 9, "tags": [], "enable": False, "generic": {"additionalParameters": None}}])
        self.assertFalse([x for x in sent if x[0] == "PUT"])
        _, now = dredgr("GET", "indexers/5")
        self.assertEqual((now["priority"], now["tags"], now["enable"], now["generic"]),
                         (9, [], False, {"apiPath": "/api", "apiKeySet": True, "additionalParameters": None}))

        # Remove: the key sent empty; typing again keeps it from going.
        p.goto(self.base + "#/edit/5")
        p.wait_for_selector(READY + " #add-save")
        p.click("#add-key ~ button:has-text('Remove')")
        self.assertIn("Removed when you save", p.text_content("#add-key-hint"))
        self.assertEqual(p.text_content("label[for=add-key] .secret-state"), "Removed")
        p.fill("#add-key", "x")
        self.assertIn("Leave it empty to keep the saved one.", p.text_content("#add-key-hint"))
        p.fill("#add-key", "")
        p.click("#add-key ~ button:has-text('Remove')")
        p.click("#add-save")
        p.wait_for_selector(READY + " #ix-detail-title:has-text('TV feed')")
        self.assertEqual(put()[-1], {"generic": {"apiKey": ""}})
        self.assertFalse(dredgr("GET", "indexers/5")[1]["generic"]["apiKeySet"])

        # A definition: only the select changed is sent, the other settings kept by dredgr.
        _, city = dredgr("GET", "indexers/3")  # 13City
        p.goto(self.base + "#/edit/3")
        p.wait_for_selector(READY + " #add-save")
        self.assertEqual(p.input_value("#add-site"), "")  # an address the definition does not list
        self.assertEqual(p.input_value("#add-url"), city["baseUrl"])
        sort = p.locator("#add-settings-title ~ .field select").first
        self.assertEqual(sort.input_value(), "4")
        sort.select_option("7")
        self.assertTrue(p.is_visible("details.opt-more[open]"))  # its seeding options set: shown
        p.uncheck("#add-enable")
        p.click("#add-save")
        p.wait_for_selector(READY + " #ix-detail-title:has-text('13City')")
        self.assertEqual(put()[-1], {"enable": False, "settings": [{"name": "sort", "value": "7"}]})
        self.assertEqual([(x["name"], x["set"], x["value"]) for x in dredgr("GET", "indexers/3")[1]["settings"]],
                         [("cookie", True, None), ("freeleech", True, "false"), ("sort", True, "7"), ("type", True, "desc")])

        # A native: its user shown, its required key set and kept, never removable.
        p.goto(self.base + "#/edit/8")  # PassThePopcorn
        p.wait_for_selector(READY + " #add-save")
        user = p.locator(".field:has(label:has-text('API User')) input")
        self.assertEqual(user.input_value(), "riguser")
        key = p.locator(".field:has(label:has-text('API Key'))")
        self.assertEqual(key.locator("input").input_value(), "")
        self.assertEqual(key.locator("button:has-text('Remove')").count(), 0)
        user.fill("otheruser")
        p.uncheck("#add-enable")
        p.click("#add-save")
        p.wait_for_selector(READY + " #ix-detail-title:has-text('PassThePopcorn')")
        self.assertEqual(put()[-1], {"enable": False, "settings": [{"name": "apiUser", "value": "otheruser"}]})
        self.assertTrue([x for x in dredgr("GET", "indexers/8")[1]["settings"] if x["name"] == "apiKey"][0]["set"])

        # A taken name refused in place, nothing sent; leaving with a change asks.
        n = len(sent)
        p.goto(self.base + "#/edit/6")  # Usenet
        p.wait_for_selector(READY + " #add-save")
        p.fill("#add-name", "tv FEED")
        p.click("#add-save")
        p.wait_for_selector("#add-name-error:has-text('Another indexer')")
        self.assertEqual(len(sent), n)
        p.click(".form-actions a:has-text('Cancel')")
        p.wait_for_selector("dialog[open]")
        self.assertIn("Usenet", p.text_content("dialog[open]"))
        self.assertTrue(p.url.endswith("#/edit/6"))
        p.click("dialog[open] button[value=stay]")
        self.assertEqual(p.input_value("#add-name"), "tv FEED")
        p.click("nav[aria-label=Screens] a:has-text('Indexers')")
        p.wait_for_selector("dialog[open]")
        p.click("dialog[open] button[value=leave]")
        p.wait_for_selector(READY + " #ix-filter")
        self.assertTrue(p.url.endswith("#/indexers"))
        # Back with a change: asked; Stay keeps the form. Unchanged: Back leaves at once.
        p.goto(self.base + "#/edit/6")
        p.wait_for_selector(READY + " #add-save")
        p.fill("#add-name", "Usenet two")
        p.go_back()
        p.wait_for_selector("dialog[open]")
        p.click("dialog[open] button[value=stay]")
        self.assertTrue(p.url.endswith("#/edit/6"))
        self.assertEqual(p.input_value("#add-name"), "Usenet two")
        p.fill("#add-name", "Usenet")  # as it was: nothing to lose
        p.click(".form-actions a:has-text('Cancel')")
        p.wait_for_selector(READY + " #ix-detail-title:has-text('Usenet')")
        self.assertEqual(p.locator("dialog[open]").count(), 0)
        # Two tags, listed by label (anime, flare) but held by id (4, 5): saved unchanged, nothing sent.
        p.click("#ix-edit")
        p.wait_for_selector(READY + " #add-save")
        p.click("#add-save")
        p.wait_for_selector(".toast:has-text('Nothing changed in Usenet.')")
        # The Add forms ask too ("Choose another").
        p.goto(self.base + "#/add/torznab")
        p.wait_for_selector(READY + " #add-save")
        p.fill("#add-name", "Half done")
        p.click(".back-link:has-text('Choose another')")
        p.wait_for_selector("dialog[open]")
        self.assertIn("What you entered is not saved yet", p.text_content("dialog[open]"))
        p.click("dialog[open] button[value=leave]")
        p.wait_for_selector(READY + " #add-rows tr")
        self.assertEqual(len(sent), n)

        # From the row menu and the palette.
        p.goto(self.base + "#/indexers")
        p.wait_for_selector(READY + " tr[data-id='11']")
        p.click("tr[data-id='11'] [data-part=menu]")
        p.click("#ix-menu [role=menuitem]:has-text('Edit')")
        p.wait_for_selector(READY + " #add-name")
        self.assertTrue(p.url.endswith("#/edit/11"))
        self.assertEqual(p.input_value("#add-name"), "Grab feed")
        p.goto(self.base + "#/indexers/10")
        p.wait_for_selector(READY + " #ix-detail-title")
        self.palette(p)
        p.keyboard.type("edit movies")
        p.keyboard.press("Enter")
        p.wait_for_selector(READY + " #add-name")
        self.assertTrue(p.url.endswith("#/edit/10"))

        # A config-file indexer: every field read only, no Save, where it is changed.
        p.route("**/dredgr/v1/indexers/10", lambda r: r.fulfill(json={**dredgr("GET", "indexers/10")[1], "source": "file"})
                if r.request.method == "GET" else r.continue_())
        p.goto(self.base + "#/edit/10")
        p.reload()
        p.wait_for_selector(READY + " #add-file")
        self.assertIn("config file", p.text_content("#add-file"))
        self.assertTrue(p.is_disabled("#add-name"))
        self.assertTrue(p.is_visible("#opt-query"))  # "More options" open: everything in view
        self.assertEqual(p.locator("#add-save").count(), 0)
        p.goto(self.base + "#/indexers")  # nothing to lose: no question
        p.wait_for_selector(READY + " #ix-filter")
        self.assertEqual(p.locator("dialog[open]").count(), 0)
        self.assertEqual(len(sent), n)
        self.assertEqual(self.errors, [])

    def test_captcha(self):
        """On `failing`: a definition failing for a captcha shows "Answer the captcha" in
        its status (asked of dredgr only for it); the dialog shows the site's image, refuses an empty
        answer unsent, says the site's refusal, gets a new image only when asked, logs in with the
        right answer (the test's outcome in the detail, the focus back on Test); a replaced image
        (409) shows the one waiting now; an Add refused for a captcha saves untested and shows the
        image at once, and the detail keeps the captcha waiting after Cancel; a test that meets a
        captcha offers it too."""
        fixture("up", "failing")
        self.addCleanup(fixture, "up", "imported")
        p = self.page()
        asked = []
        p.on("request", lambda r: asked.append((r.method, r.url.split("/dredgr/v1/")[1].split("?")[0]))
             if "/dredgr/v1/" in r.url and "captcha" in r.url else None)
        answers = lambda: [a for a in asked if a[1].endswith("/answer")]  # noqa: E731
        fetched = lambda: [a for a in asked if a == ("POST", "indexers/9/captcha")]  # noqa: E731

        # A failing site that is no definition is not asked; the captcha site is, and offers it.
        p.goto(self.base + "#/indexers/4")  # Server error site
        p.wait_for_selector(READY + " #ix-detail-title")
        with p.expect_request(lambda r: r.method == "GET" and r.url.endswith("/indexers/9/captcha")):  # asked after the paint
            p.click("tr[data-id='9'] .row-link")
            p.wait_for_selector("#ix-captcha")
        self.assertEqual(asked, [("GET", "indexers/9/captcha")])
        self.assertIn("Captcha waiting", p.text_content(".detail-status"))
        self.assertIn("Until", p.text_content(".detail-status"))  # its back-off still said
        self.palette(p)
        self.assertIn("Answer the captcha of", p.text_content(".palette [role=listbox]"))
        p.keyboard.press("Escape")

        # The dialog: the image, the focus in the field; empty refused unsent.
        p.click("#ix-captcha")
        p.wait_for_selector("#captcha-dialog[open] .captcha-img")
        self.assertTrue(p.get_attribute(".captcha-img", "src").startswith("data:image/png;base64,iVBOR"))
        self.assertTrue(p.evaluate("document.querySelector('.captcha-img').naturalWidth") > 100)
        self.assertEqual(p.evaluate("document.activeElement.id"), "captcha-answer")
        p.keyboard.press("Enter")
        self.assertIn("Type the characters", p.text_content("#captcha-answer-error"))
        self.assertEqual(answers(), [])

        # A wrong answer: the site's reason; no new image until asked for.
        p.fill("#captcha-answer", "WRONG")
        p.keyboard.press("Enter")
        p.wait_for_selector("#captcha-note.tone-danger")
        self.assertIn("The code you typed is wrong.", p.text_content("#captcha-note"))
        self.assertNotIn("..", p.text_content("#captcha-note"))
        self.assertEqual(p.text_content("#captcha-go"), "New image")
        self.assertTrue(p.is_disabled("#captcha-answer"))
        self.assertEqual(fetched(), [])
        self.assertEqual(p.evaluate("document.activeElement.id"), "captcha-go")
        self.assertFalse(p.is_visible("#captcha-new"))  # the main button says it
        # Closed now, the detail still offers it: a new image is asked for then.
        p.keyboard.press("Escape")
        p.wait_for_selector("#ix-captcha:focus")
        self.assertIn("Captcha waiting", p.text_content(".detail-status"))
        self.assertEqual(fetched(), [])
        p.click("#ix-captcha")
        p.wait_for_selector("#captcha-dialog[open] .captcha-img")
        self.assertEqual(len(fetched()), 1)
        self.assertEqual(p.evaluate("document.activeElement.id"), "captcha-answer")

        # Replaced meanwhile (409, routed once): the one waiting now, to answer.
        p.route("**/indexers/9/captcha/answer", lambda r: r.fulfill(status=409, content_type="application/problem+json",
                body=json.dumps({"type": "about:blank", "title": "Conflict", "status": 409, "detail": "No captcha waits."})), times=1)
        p.fill("#captcha-answer", "STALE")
        p.click("#captcha-go")
        p.wait_for_selector("#captcha-note:has-text('replaced')")
        self.assertEqual(p.input_value("#captcha-answer"), "")
        self.assertEqual(p.text_content("#captcha-go"), "Log in")

        # Refused with a new image (routed once: the mock shows none): taken at once, the field cleared.
        src = p.get_attribute(".captcha-img", "src")
        p.route("**/indexers/9/captcha/answer", lambda r: r.fulfill(status=200, content_type="application/json", body=json.dumps(
            {"ok": False, "releases": 0, "reason": "login failed: wrong code", "disabledUntil": None,
             "captcha": {"id": "next", "contentType": "image/gif", "imageData": "R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAICRAEAOw=="}})), times=1)
        p.fill("#captcha-answer", "NOPE")
        p.click("#captcha-go")
        p.wait_for_selector("#captcha-note:has-text('new image')")
        self.assertTrue(p.get_attribute(".captcha-img", "src").startswith("data:image/gif;base64,"))
        self.assertEqual(p.input_value("#captcha-answer"), "")
        self.assertEqual(p.evaluate("document.activeElement.id"), "captcha-answer")
        p.route("**/indexers/9/captcha/answer", lambda r: r.fulfill(status=409, content_type="application/problem+json",
                body=json.dumps({"type": "about:blank", "title": "Conflict", "status": 409, "detail": "No captcha waits."})), times=1)
        p.fill("#captcha-answer", "STALE")
        p.click("#captcha-go")
        p.wait_for_selector("#captcha-note:has-text('replaced')")
        self.assertEqual(p.get_attribute(".captcha-img", "src"), src)  # the one dredgr holds

        # The right answer: logged in, the outcome in the detail, the focus back on Test.
        p.fill("#captcha-answer", "ACC7Q")
        p.click("#captcha-go")
        p.wait_for_selector("#captcha-dialog", state="detached", timeout=20_000)
        p.wait_for_selector(".toast.tone-ok")
        self.assertRegex(p.text_content(".toast"), r"Logged in to Captcha site: \d+ releases\.")
        p.wait_for_selector(".detail-status.tone-ok")
        self.assertIn("Works: ", p.text_content(".test-result"))
        self.assertEqual(p.locator("#ix-captcha").count(), 0)
        p.wait_for_selector("#ix-test:focus")
        self.assertIsNone(dredgr("GET", "indexers/9")[1]["status"]["failingSince"])

        # Added: refused for its captcha, saved untested, the image at once; Cancel keeps it waiting.
        p.goto(self.base + "#/add/definition/dredgrbenchcaptcha")
        p.reload()  # Indexers' module loads after the save: it still learns of the image
        p.wait_for_selector(READY + " #add-save")
        p.fill("#add-set-0", "gui")
        p.fill("#add-set-1", "fixture")
        p.click("#add-save")
        p.wait_for_selector("#add-anyway")
        self.assertIn("captcha", p.text_content("#add-problem .problem-head"))
        self.assertNotIn("forceSave", p.text_content("#add-problem"))  # dredgr's API words not shown
        self.assertEqual(p.text_content("#add-anyway"), "Save, then answer the captcha")
        p.click("#add-anyway")
        p.wait_for_selector("#captcha-dialog[open] .captcha-img")
        self.assertIn("Added without a test.", p.text_content("#captcha-note"))
        self.assertEqual(p.locator(".toast").count(), 0)  # said in the dialog, not under it
        new = int(p.evaluate("location.hash").rsplit("/", 1)[1])
        _, ix = dredgr("GET", f"indexers/{new}")
        self.assertTrue(ix["enable"])
        self.assertIn(("POST", f"indexers/{new}/captcha"), asked)
        p.click("#captcha-cancel")
        p.wait_for_selector("#ix-captcha:focus")  # the close event comes after the click
        self.assertIn("Captcha waiting", p.text_content(".detail-status"))  # not OK: never logged in

        # A test that meets the captcha says so and keeps offering it.
        p.click("#ix-test")
        p.wait_for_selector(".test-result .test-line.warn")
        self.assertIn("Captcha waiting", p.text_content(".test-result"))
        self.assertEqual(p.locator("#ix-captcha").count(), 1)
        self.assertEqual(self.errors, [])

    # ---- apps ------------------------------------------------------------------------------------

    def sonarr(self, method, path):
        """The `apps` scenario's real Sonarr (fixture.py SONARR_KEY): (status, JSON or None)."""
        req = urllib.request.Request("http://127.0.0.1:8989/api/v3/" + path, method=method,
                                     headers={"X-Api-Key": "guisonarr0000000000000000000000a"})
        with urllib.request.urlopen(req, timeout=30) as r:
            raw = r.read()
            return r.status, json.loads(raw) if raw else None

    def test_apps(self):
        """On `apps` (a real Sonarr, Radarr down, Lidarr off): the list and its states;
        the detail's test and Sync now (busy in place, nothing below moving, the report naming the
        indexer it put back into the real Sonarr and the warnings, a refused sync's reason); Test
        all; the palette; delete asked first, then gone from dredgr, the focus on the next row."""
        fixture("up", "apps")
        self.addCleanup(fixture, "up", "imported")
        p = self.page()
        p.goto(self.base + "#/apps")
        p.wait_for_selector(READY + " .apps-table")
        self.assertEqual(p.get_attribute("a.nav-link[aria-current=page]", "href"), "#/apps")
        self.assertEqual(p.locator(".apps-table tbody .row-link").all_text_contents(), ["Lidarr", "Radarr", "Sonarr"])
        status = lambda i: p.text_content(f"tr[data-id='{i}'] .c-status")  # noqa: E731
        self.assertEqual(status(1), "OK")
        self.assertIn("Failing", status(2))
        self.assertEqual(status(3), "Sync off")
        self.assertNotIn("Not yet", p.text_content("tr[data-id='1'] .c-sync"))
        self.assertEqual(p.text_content("tr[data-id='2'] .c-sync"), "Not yet")

        # Sonarr's detail: its test passes with the real Sonarr's version.
        p.click("tr[data-id='1'] td.c-status")
        p.wait_for_selector("#app-detail-title:text-is('Sonarr')")
        self.assertTrue(p.url.endswith("#/apps/1"))
        self.assertEqual(p.evaluate("document.activeElement.id"), "app-detail-title")
        self.assertIn("Those tagged tv or anime with a category", p.text_content("#app-detail .facts"))
        p.click("#app-test")
        p.wait_for_selector(".test-result .test-line.ok")
        self.assertRegex(p.text_content(".test-result"), r"^Works: 4\.\d")
        self.assertEqual(p.locator(".toast").count(), 0)  # the detail said it

        # Sync now: an entry deleted in Sonarr is put back; no box before, the box keeps its height
        # from "Syncing…" to the report.
        _, entries = self.sonarr("GET", "indexer")
        tv = next(e for e in entries if e["name"].startswith("TV feed"))
        self.sonarr("DELETE", f"indexer/{tv['id']}")
        held = []
        p.route("**/dredgr/v1/apps/1/sync", lambda r: held.append(r))
        box = lambda: p.evaluate("(b => [b.top, b.height])(document.querySelector('.sync-box').getBoundingClientRect())")  # noqa: E731
        facts = lambda: p.evaluate("document.querySelector('#app-detail .facts').getBoundingClientRect().top")  # noqa: E731
        self.assertTrue(p.is_hidden(".sync-box"))
        p.click("#app-sync")
        p.wait_for_selector("#app-sync:has-text('Syncing…')")
        self.assertIn("Syncing…", p.text_content(".sync-box"))
        self.assertEqual(p.text_content("tr[data-id='1'] .c-status"), "Syncing…")
        before, below = box(), facts()
        while not held:
            p.wait_for_timeout(50)
        held[0].continue_()
        p.unroute("**/dredgr/v1/apps/1/sync")
        p.wait_for_selector(".sync-details summary")
        self.assertEqual((box(), facts()), (before, below))  # the summary in the same two lines
        summary = p.text_content(".sync-details summary")
        self.assertIn("1 added", summary)
        self.assertIn("2 warnings", summary)
        p.click(".sync-details summary")
        self.assertEqual(p.get_attribute(".sync-part a", "href"), "#/indexers/5")
        self.assertEqual(p.text_content(".sync-part a"), "TV feed")
        self.assertIn("categories cannot be known", p.text_content(".sync-box"))
        self.assertEqual(p.locator(".sync-part li a[href='#/indexers/6']").count(), 1)  # the note's indexerId, by its name
        self.assertNotIn("Indexer 6", p.text_content(".sync-box"))
        self.assertTrue(any(e["name"].startswith("TV feed") for e in self.sonarr("GET", "indexer")[1]))
        # A refused sync says dredgr's reason in the same place.
        p.route("**/dredgr/v1/apps/1/sync", lambda r: r.fulfill(status=502, content_type="application/problem+json",
                body=json.dumps({"title": "Bad Gateway", "status": 502, "detail": "Sonarr could not be reached."})))
        p.click("#app-sync")
        p.wait_for_selector(".sync-head.danger")
        self.assertIn("Sync failed", p.text_content(".sync-box"))
        self.assertIn("Sonarr could not be reached.", p.text_content(".sync-box"))
        p.unroute("**/dredgr/v1/apps/1/sync")
        p.keyboard.press("Escape")
        p.wait_for_selector("#app-detail", state="hidden")
        self.assertTrue(p.url.endswith("#/apps"))
        self.assertEqual(p.evaluate("document.activeElement.textContent"), "Sonarr")  # back on its row

        # Test all: each outcome, the failures named in one note.
        p.click("#apps-test-all")
        p.wait_for_selector(".toast.tone-danger")
        note = p.text_content(".toast")
        self.assertIn("2 of 3 apps failed their test", note)
        self.assertIn("Radarr, Lidarr: their details say why.", note)
        self.assertEqual(p.locator(".toast-detail a").evaluate_all("as => as.map(a => a.getAttribute('href'))"), ["#/apps/2", "#/apps/3"])
        self.assertEqual(status(1), "OK")
        self.assertIn("Failing", status(3))  # its sync is off, but it does not answer
        p.click("tr[data-id='3'] .row-link")
        p.wait_for_selector("#app-detail-title:text-is('Lidarr')")
        self.assertEqual(p.get_attribute("#app-sync", "aria-disabled"), "true")  # a sync would write nothing
        self.assertIn("connection refused", p.text_content("#app-detail .detail-status").lower())  # the whole reason
        self.assertNotIn("Last failure", p.text_content("#app-detail .facts"))  # said once, in the status

        # The palette finds an app and offers its actions.
        self.palette(p)
        p.keyboard.type("radarr")
        self.assertIn("Radarr", self.active_option(p))
        p.keyboard.press("Enter")
        p.wait_for_selector("#app-detail-title:text-is('Radarr')")
        self.assertIn("Failing", p.text_content(".detail-status"))
        self.assertIn("connection failed", p.text_content(".detail-status .reason"))
        self.palette(p)
        self.assertIn("Sync Radarr now", self.active_option(p))
        p.keyboard.press("Escape")

        # Delete: asked first (the entries stay in the app), cancelled, then done.
        p.click("#app-delete")
        p.wait_for_selector("dialog[open]")
        self.assertIn("Delete Radarr?", p.text_content("dialog[open] h2"))
        self.assertIn("stay there", p.text_content("dialog[open]"))
        p.click("dialog[open] button[value=cancel]")
        self.assertEqual(p.evaluate("document.activeElement.id"), "app-delete")
        self.assertEqual(dredgr("GET", "apps/2")[0], 200)
        p.click("#app-delete")
        p.click("dialog[open] button[value=delete]")
        p.wait_for_selector("tr[data-id='2']", state="detached")
        self.assertTrue(p.url.endswith("#/apps"))
        self.assertIn("Deleted Radarr.", p.text_content(".toast.tone-ok"))
        self.assertEqual(p.evaluate("document.activeElement.textContent"), "Sonarr")
        self.assertEqual(dredgr("GET", "apps/2")[0], 404)
        self.assertEqual(self.errors, [])

    def test_app_form(self):
        """On `apps`: the toolbar's Add app leads to the kinds, then Sonarr's form (a free name,
        the usual categories, dredgr's address as the other apps have it); a missing key, a taken
        name and no category refused in place with nothing sent; saved against the real Sonarr with
        a new tag (exact body), its detail then; a Radarr that does not answer refused, then saved
        with forceSave; editing sends nothing unchanged, then the exact PUT without the key, untested
        when the sync is off; leaving with changes asks; the palette's Add app and Edit."""
        fixture("up", "apps")
        self.addCleanup(fixture, "up", "imported")
        p = self.page()
        sent = []
        p.on("request", lambda r: sent.append((r.method, r.url, r.post_data)) if "/dredgr/v1/apps" in r.url and r.method in ("POST", "PUT") else None)
        p.goto(self.base + "#/apps")
        p.wait_for_selector(READY + " .apps-table")
        p.click(".toolbar a.add-btn")
        p.wait_for_selector(READY + " .kind-list")
        self.assertTrue(p.url.endswith("#/apps/add"))
        self.assertEqual(p.text_content("#title"), "Add app")
        self.assertEqual(p.get_attribute("a.nav-link[aria-current=page]", "href"), "#/apps")
        self.assertIn("Added", p.text_content(".kind-choice[href$='/sonarr']"))
        self.assertEqual(p.locator(".kind-choice[href$='/whisparr'] .used").count(), 0)
        p.click(".kind-choice[href$='/sonarr']")
        p.wait_for_selector(READY + " #app-save")
        self.assertEqual(p.input_value("#app-name"), "Sonarr (2)")
        self.assertEqual(p.input_value("#app-url"), "http://localhost:8989")
        self.assertEqual(p.input_value("#app-dredgr"), "http://127.0.0.1:9696")
        ticked = lambda sel: [int(x) for x in p.eval_on_selector_all(sel + " input:checked", "l => l.map(b => b.value)")]  # noqa: E731
        self.assertEqual(ticked("#app-cats"), [5000, 5010, 5020, 5030, 5040, 5045, 5050, 5090])
        self.assertEqual(ticked("#app-anime"), [5070])
        self.assertTrue(p.is_checked("#app-level-fullSync"))
        self.assertTrue(p.is_checked("#app-standard"))

        # Refused in place, nothing sent: the key missing, a taken name (on leaving it), no category.
        p.click("#app-save")
        self.assertIn("needs Sonarr's API key", p.text_content("#app-key-error"))
        self.assertEqual(p.evaluate("document.activeElement.id"), "app-key")
        p.fill("#app-name", "radarr")
        p.focus("#app-url")
        self.assertIn("Another app is called", p.text_content("#app-name-error"))
        p.fill("#app-name", "Sonarr 4K")
        self.assertEqual(p.text_content("#app-name-error"), "")
        self.assertIn("TV/Anime · standard numbering too", p.text_content("details:has(#app-anime) summary"))
        p.click("details:has(#app-anime) summary")  # folded while as Sonarr has it by default
        for box in p.query_selector_all("#app-cats input:checked, #app-anime input:checked"):
            box.uncheck()
        p.fill("#app-key", "guisonarr0000000000000000000000a")
        p.click("#app-save")
        self.assertIn("Tick a category", p.text_content("#app-cats-error"))
        self.assertEqual(sent, [])
        p.check("#app-cats-5045")
        self.assertEqual(p.text_content("#app-cats-error"), "")  # corrected in place

        # Saved against the real Sonarr: a tag made on the way, the body exact.
        p.fill("#app-url", "http://127.0.0.1:8989")
        p.check(".tag-pick:has-text('tv') input")
        p.fill("#app-tag-new", "uhd")
        p.check("#app-level-addOnly")
        p.check("#app-reject")
        p.click("#app-save")
        p.wait_for_selector("#app-detail-title:text-is('Sonarr 4K')")
        self.assertIn("Added Sonarr 4K.", p.locator(".toast").last.text_content())
        posted = [x for x in sent if x[1].endswith("/apps")]
        self.assertEqual(len(posted), 1)
        uhd = next(t["id"] for t in dredgr("GET", "tags")[1] if t["label"] == "uhd")
        self.assertEqual(json.loads(posted[0][2]), {
            "name": "Sonarr 4K", "kind": "sonarr", "baseUrl": "http://127.0.0.1:8989", "dredgrUrl": "http://127.0.0.1:9696",
            "syncLevel": "addOnly", "syncCategories": [5045], "animeSyncCategories": [], "animeStandardFormatSearch": True,
            "rejectBlocklistedTorrentHashes": True, "tags": sorted([2, uhd]), "apiKey": "guisonarr0000000000000000000000a"})
        new = int(p.url.rsplit("/", 1)[1])
        self.assertEqual(dredgr("GET", f"apps/{new}")[1]["syncCategories"], [5045])

        # A Radarr that does not answer: dredgr's reason, then saved untested; no anime, reject kept.
        p.goto(self.base + "#/apps/add/radarr")
        p.wait_for_selector(READY + " #app-save")
        self.assertEqual(p.locator("#app-anime, #app-standard").count(), 0)
        p.fill("#app-url", "http://127.0.0.1:9")
        p.fill("#app-key", "0123456789abcdef0123456789abcdef")
        p.click("#app-save")
        p.wait_for_selector("#app-problem:not(:empty)")
        self.assertIn("Not saved: Radarr's test failed", p.text_content("#app-problem"))
        self.assertNotIn("forceSave", p.text_content("#app-problem"))  # API words: the button says it
        self.assertIn("127.0.0.1:9", p.text_content("#app-problem"))
        self.assertEqual(p.evaluate("document.activeElement.id"), "app-anyway")
        p.click("#app-anyway")
        p.wait_for_selector("#app-detail-title:text-is('Radarr (2)')")
        self.assertIn("without testing it", p.locator(".toast").last.text_content())
        self.assertIn("forceSave=true", sent[-1][1])
        p.goto(self.base + "#/apps/add/whisparr")
        p.wait_for_selector(READY + " #app-save")
        self.assertEqual(p.locator("#app-reject").count(), 0)

        # Editing Sonarr from its detail: the key shows as set; unchanged, nothing is sent.
        p.goto(self.base + "#/apps/1")
        p.wait_for_selector("#app-detail-title:text-is('Sonarr')")
        p.click("#app-edit")
        p.wait_for_selector(READY + " #app-save")
        self.assertEqual(p.text_content("#title"), "Edit app")
        self.assertIn("Set", p.text_content("label[for=app-key]"))
        self.assertEqual(p.input_value("#app-key"), "")
        n = len(sent)
        p.click("#app-save")
        p.wait_for_selector("#app-detail-title:text-is('Sonarr')")
        self.assertIn("Nothing changed in Sonarr.", p.locator(".toast").last.text_content())
        self.assertEqual(len(sent), n)

        # Sync off and a tag taken off: the PUT is the app as it was with those changes, no key, no test.
        before = dredgr("GET", "apps/1")[1]
        p.click("#app-edit")
        p.wait_for_selector(READY + " #app-save")
        p.check("#app-level-disabled")
        p.uncheck("#app-tag-0")  # anime
        p.click("#app-save")
        p.wait_for_selector("#app-detail-title:text-is('Sonarr')")
        put = sent[-1]
        self.assertEqual(put[0], "PUT")
        self.assertNotIn("forceSave", put[1])
        want = {k: before[k] for k in ("name", "kind", "baseUrl", "dredgrUrl", "animeStandardFormatSearch", "rejectBlocklistedTorrentHashes")}
        want.update(syncLevel="disabled", syncCategories=sorted(before["syncCategories"]),
                    animeSyncCategories=sorted(before["animeSyncCategories"]), tags=[2])
        self.assertEqual(json.loads(put[2]), want)
        self.assertEqual(dredgr("GET", "apps/1")[1]["tags"], [2])

        # Leaving with changes asks: kept, then discarded.
        p.click("#app-edit")
        p.wait_for_selector(READY + " #app-save")
        p.fill("#app-name", "Sonarr renamed")
        p.click("a.nav-link[href='#/indexers']")
        p.wait_for_selector("dialog[open]")
        self.assertIn("Discard changes?", p.text_content("dialog[open] h2"))
        p.click("dialog[open] button[value=stay]")
        self.assertTrue(p.url.endswith("#/apps/edit/1"))
        self.assertEqual(p.input_value("#app-name"), "Sonarr renamed")
        p.click("a.nav-link[href='#/indexers']")
        p.click("dialog[open] button[value=leave]")
        p.wait_for_selector(READY + " table")
        self.assertEqual(dredgr("GET", "apps/1")[1]["name"], "Sonarr")

        # The palette: Add app on the list, Edit on the detail.
        p.goto(self.base + "#/apps/1")
        p.wait_for_selector("#app-detail-title:text-is('Sonarr')")
        self.palette(p)
        p.keyboard.type("edit son")
        self.assertIn("Edit Sonarr", self.active_option(p))
        p.keyboard.press("Enter")
        p.wait_for_selector(READY + " #app-save")
        self.assertTrue(p.url.endswith("#/apps/edit/1"))
        p.goto(self.base + "#/apps")
        p.wait_for_selector(READY + " .apps-table")
        self.palette(p)
        p.keyboard.type("add app")
        self.assertIn("Add app", self.active_option(p))
        p.keyboard.press("Enter")
        p.wait_for_selector(READY + " .kind-list")
        self.assertEqual(self.errors, [])

    def test_sync_profiles(self):
        """On `apps`: the profiles under the apps; an indexer's detail links its profile, whose
        dialog names the indexers holding it; a bad value refused in place with nothing sent, the
        exact PUT, nothing sent unchanged; a taken name on its field (dredgr's 409), Enter saves a new
        one; delete not offered while indexers hold it (said why), asked first otherwise; the default has no
        Delete; Escape closes, the focus back on the row; a missing id said."""
        fixture("up", "apps")
        self.addCleanup(fixture, "up", "imported")
        p = self.page()
        sent = []
        p.on("request", lambda r: sent.append((r.method, r.url, r.post_data)) if "/syncprofiles" in r.url and r.method != "GET" else None)
        p.goto(self.base + "#/indexers/4")
        p.wait_for_selector("#ix-detail-title:text-is('0DayFiles')")
        p.click("#ix-detail a[href='#/apps/profiles/2']")
        p.wait_for_selector("dialog[open] #profile-held a")
        self.assertTrue(p.url.endswith("#/apps/profiles/2"))
        self.assertEqual(p.text_content("#profile-title"), "Edit sync profile")
        self.assertEqual(p.text_content("#profile-held"), "Used by 0DayFiles. To delete it, give them another sync profile first.")
        self.assertEqual(p.locator("#profile-delete").count(), 0)  # held: not offered
        self.assertEqual(p.locator("tr[data-profile]").all_text_contents()[0], "StandardDefaultAll19")

        # A bad value: said in place, nothing sent; then the exact PUT.
        p.fill("#profile-seeders", "x")
        p.click("dialog[open] button[value=save]")
        self.assertIn("whole number", p.text_content("#profile-seeders-error"))
        self.assertEqual(sent, [])
        p.fill("#profile-seeders", "5")
        self.assertEqual(p.text_content("#profile-seeders-error"), "")
        p.check("#profile-enableRss")
        p.uncheck("#profile-enableInteractiveSearch")
        p.click("dialog[open] button[value=save]")
        p.wait_for_selector("dialog[open]", state="detached")
        p.wait_for_url("**/#/apps")
        self.assertEqual(sent[-1][0], "PUT")
        self.assertEqual(json.loads(sent[-1][2]), {"name": "Interactive", "minimumSeeders": 5, "enableRss": True,
                                                   "enableAutomaticSearch": False, "enableInteractiveSearch": False})
        self.assertIn("Saved Interactive.", p.locator(".toast").last.text_content())
        p.wait_for_selector("tr[data-profile='2'] .c-searches:text-is('RSS')")
        self.assertEqual(p.text_content("tr[data-profile='2'] .c-seeders"), "5")
        self.assertEqual(p.evaluate("document.activeElement.textContent"), "Interactive")
        # A change made elsewhere (GET /events) draws the rows again: the focused one keeps the focus
        # (lost, a save's own event arriving late failed this flow now and then).
        _, prof = dredgr("GET", "syncprofiles/2")
        self.assertEqual(dredgr("PUT", "syncprofiles/2", {k: prof[k] for k in json.loads(sent[-1][2])} | {"minimumSeeders": 6})[0], 200)
        p.wait_for_selector("tr[data-profile='2'] .c-seeders:text-is('6')")
        self.assertEqual(p.evaluate("document.activeElement.textContent"), "Interactive")

        # Unchanged: nothing sent. Escape closes too.
        p.click("tr[data-profile='2'] .row-link")
        p.wait_for_selector("dialog[open] #profile-name")
        n = len(sent)
        p.click("dialog[open] button[value=save]")
        p.wait_for_selector("dialog[open]", state="detached")
        self.assertEqual(len(sent), n)
        p.click("tr[data-profile='1'] .row-link")
        p.wait_for_selector("dialog[open] #profile-name")
        self.assertEqual(p.locator("#profile-delete").count(), 0)  # the default is never deleted
        p.keyboard.press("Escape")
        p.wait_for_selector("dialog[open]", state="detached")
        p.wait_for_url("**/#/apps")
        self.assertEqual(p.evaluate("document.activeElement.textContent"), "Standard")

        # A new one: a taken name on its field, then Enter saves.
        p.click("a[href='#/apps/profiles/new']")
        p.wait_for_selector("dialog[open] #profile-name")
        self.assertEqual(p.text_content("#profile-title"), "Add sync profile")
        p.fill("#profile-name", "standard")
        p.press("#profile-name", "Enter")
        p.wait_for_selector("#profile-name[aria-invalid=true]")
        self.assertIn("name", p.text_content("#profile-name-error").lower())
        p.fill("#profile-name", "Spare")
        p.press("#profile-name", "Enter")
        p.wait_for_selector("dialog[open]", state="detached")
        self.assertEqual(json.loads(sent[-1][2]), {"name": "Spare", "minimumSeeders": 1, "enableRss": True,
                                                   "enableAutomaticSearch": True, "enableInteractiveSearch": True})
        new = next(x["id"] for x in dredgr("GET", "syncprofiles")[1] if x["name"] == "Spare")
        p.wait_for_selector(f"tr[data-profile='{new}']")
        self.assertEqual(p.evaluate("document.activeElement.textContent"), "Spare")

        # Delete (not offered while indexers hold it, above): asked first, kept, then done.
        p.click(f"tr[data-profile='{new}'] .row-link")
        p.click("#profile-delete")
        self.assertIn("Delete Spare?", p.text_content(".profile-ask"))
        p.click(".profile-ask button:text-is('Cancel')")
        self.assertEqual(p.evaluate("document.activeElement.id"), "profile-delete")
        self.assertEqual(dredgr("GET", f"syncprofiles/{new}")[0], 200)
        p.click("#profile-delete")
        p.click("#profile-delete-yes")
        p.wait_for_selector(f"tr[data-profile='{new}']", state="detached")
        self.assertEqual(dredgr("GET", f"syncprofiles/{new}")[0], 404)
        self.assertIn("Deleted Spare.", p.locator(".toast").last.text_content())

        p.goto(self.base + "#/apps/profiles/99")
        p.wait_for_selector("dialog[open] #profile-title:text-is('Sync profile not found')")
        self.assertEqual(self.errors, [])

    # ---- health -------------------------------------------------------------------------------

    def test_logs(self):
        """The log newest first as GET /logs gives it, each entry's level and
        message; the level filter in the URL and the request; the log's file from the status's
        `logFile`, Copy putting that path on the clipboard; the level as Settings words it, the
        Debug hint only below Debug, Change to Settings; the ways to History's failures and to
        Health."""
        self.fresh()
        p = self.page(permissions=["clipboard-read", "clipboard-write"])
        _, st = dredgr("GET", "system/status")
        file = st["logFile"]
        self.assertTrue(file.endswith("/logs/dredgr.txt"), file)
        p.goto(self.base + "#/logs")
        p.wait_for_selector(READY + " .overview")
        self.assertEqual(p.get_attribute("a.nav-link[aria-current=page]", "href"), "#/logs")
        _, got = dredgr("GET", "logs?limit=100")
        shown = p.locator(".log-line .log-msg").all_text_contents()
        self.assertTrue(shown, "the server's own lines are shown")
        self.assertEqual(shown[-1], got["entries"][len(shown) - 1]["message"], "in the API's order")
        self.assertEqual(p.get_attribute(".log .segment[aria-pressed=true]", "data-level") or "", "")
        with p.expect_request(lambda r: "/logs?" in r.url and "level=warn" in r.url):
            p.click(".log .segment:text-is('Warnings')")
        p.wait_for_selector(READY + " .log .segment[aria-pressed=true]:text-is('Warnings')")
        self.assertTrue(p.url.endswith("#/logs?level=warn"), p.url)
        levels = set(p.locator(".log-line .log-lvl").all_text_contents())
        self.assertLessEqual(levels, {"Warning", "Error"})
        p.goto(self.base + "#/logs")
        p.wait_for_selector(READY + " .overview")
        self.assertEqual(p.text_content(".log-file .path"), file)
        p.click(".log-copy")
        p.wait_for_selector(".log-copy:has-text('Copied')")
        self.assertEqual(p.evaluate("navigator.clipboard.readText()"), file)
        fact = lambda dt: p.locator(f".fact:has(dt:text-is('{dt}')) dd")  # noqa: E731
        words = {"error": "Errors", "warn": "Warnings", "info": "Information", "debug": "Debug"}
        _, set_ = dredgr("GET", "settings")
        self.assertNotEqual(set_["logLevel"], "debug")
        self.assertTrue(fact("Level").text_content().startswith(words[set_["logLevel"]]))
        self.assertIn("Debug adds", fact("Level").text_content())
        self.assertEqual(fact("Level").locator("a").get_attribute("href"), "#/settings")
        self.assertEqual(p.get_attribute(".log-link:has-text('Failed searches')", "href"), "#/history?ok=no")
        self.assertEqual(p.get_attribute(".log-link:has-text('failing now')", "href"), "#/system")
        self.assertEqual(dredgr("PATCH", "settings", {"logLevel": "debug"})[0], 200)
        p.reload()
        p.wait_for_selector(READY + " .overview")
        self.assertTrue(fact("Level").text_content().startswith("Debug"))
        self.assertNotIn("Debug adds", fact("Level").text_content())
        self.assertEqual(self.errors, [])

    def test_health(self):
        """One health read on load, shared with the header's indicator; the counts as the
        lists word them, each a link to its filtered list (none: no link); the list follows a change
        once announced, with the focus kept; on `failing`, each issue's link leads to its subject."""
        self.fresh()
        p = self.page()
        reads = []
        p.on("request", lambda r: reads.append(r.url) if r.url.endswith("/health/checks") else None)
        p.clock.install()
        p.goto(self.base + "#/system")
        p.wait_for_selector(READY + " .overview")
        p.wait_for_selector("#health-button:not([hidden])")
        p.clock.run_for(2_000)
        self.assertEqual(len(reads), 1)  # the shell's poll after the screen reuses the screen's read
        self.assertEqual(p.get_attribute("a.nav-link[aria-current=page]", "href"), "#/system")
        row = lambda panel, label: p.locator(f"[aria-labelledby=glance-{panel}] .tally-row:has-text('{label}')")  # noqa: E731
        # Never used since added: counted apart from OK, quiet, as Apps' Not checked.
        self.assertEqual(row("indexers", "Not used yet").locator(".n").text_content(), "10")
        self.assertEqual(row("indexers", "Not used yet").get_attribute("href"), "#/indexers?status=unused")
        self.assertEqual(row("indexers", "OK").evaluate("e => e.tagName"), "SPAN")  # none: no link
        self.assertEqual(row("indexers", "Failing").evaluate("e => e.tagName"), "SPAN")
        self.assertEqual(row("indexers", "Disabled").get_attribute("href"), "#/indexers?status=disabled")
        self.assertEqual(row("apps", "Sync off").get_attribute("href"), "#/apps/3")  # one app: its detail
        self.assertEqual(row("apps", "Not checked").get_attribute("href"), "#/apps")
        self.assertIn("· 11", p.text_content("#glance-indexers"))

        # A change made elsewhere shows once announced (GET /events); the focused link keeps the focus.
        row("indexers", "Not used yet").focus()
        _, ix = dredgr("GET", "indexers/5")
        self.assertTrue(ix["enable"])
        ix["enable"] = False
        sent = p.evaluate("async ix => (await import(new URL('input.js', document.querySelector('script[type=module]').src))).inputOf(ix)", ix)
        self.assertEqual(dredgr("PUT", "indexers/5", sent)[0], 200)
        p.clock.run_for(1_000)
        p.wait_for_selector("[aria-labelledby=glance-indexers] .tally-row:has-text('Disabled') .n:text-is('2')")
        self.assertEqual(row("indexers", "Not used yet").locator(".n").text_content(), "9")
        self.assertEqual(p.evaluate("document.activeElement.getAttribute('href')"), "#/indexers?status=unused")
        self.assertEqual(len(reads), 2)  # on Health the indicator leaves the read to the page
        p.click("[aria-labelledby=glance-indexers] .tally-row:has-text('Disabled')")
        p.wait_for_selector(READY + "[data-screen=indexers]")
        self.assertEqual(sorted(p.locator("tbody tr").evaluate_all("rows => rows.map(r => r.dataset.id)")), sorted(
            str(i["id"]) for i in dredgr("GET", "indexers")[1] if not i["enable"]))

        # Issues on `failing`: an app's link to its detail, the failing indexers' to the filtered list.
        fixture("up", "failing")
        p.goto(self.base + "#/system")
        p.wait_for_selector(READY + " .overview .issue")
        # The header's count leads to the page's own list, not a popover over it; an error's count red.
        p.click("#health-button")
        self.assertEqual(p.evaluate("document.activeElement.id"), "sys-issues")
        self.assertEqual(p.locator("#health-panel:popover-open").count(), 0)
        self.assertEqual(row("apps", "Failing").locator(".icon.dot").get_attribute("class"), p.locator(".issue.error .icon").first.get_attribute("class"))
        p.click(".overview .issue:has-text('Apps failing') .issue-link")
        p.wait_for_selector("#app-detail-title:text-is('Sonarr')")
        self.assertTrue(p.url.endswith("#/apps/1"))
        p.go_back()
        p.wait_for_selector(READY + " .overview .issue")
        p.click(".overview .issue:has-text('Indexers failing') .issue-link")
        p.wait_for_selector(READY + "[data-screen=indexers]")
        self.assertTrue(p.url.endswith("#/indexers?status=failing"))
        self.assertIsNone(p.query_selector(".overview .issue:has-text('Proxies failing') .issue-link"))  # no screen yet
        self.assertEqual(self.errors, [])

    def test_search(self):
        """On `failing`: the field has the focus; a search goes into the URL and streams:
        the quick feed's releases show while the slow feed is still awaited (named), then every
        indexer that failed or was not asked is named, each one's outcome in the list opened from the
        status; releases in the order found, a column sorts them (natural order, reverse, found);
        the title opens the release's detail (the site's page there; Escape closes it, the focus back on
        its row), the download link is copied; Back to a finished search
        shows it without asking again, the button asks anew; Stop ends one under way (the awaited
        named, nothing more added); a scope with no enabled indexer sends nothing; a refused
        search shows dredgr's problem; leaving mid-search raises nothing."""
        fixture("up", "failing")
        self.addCleanup(fixture, "up", "imported")
        p = self.page(permissions=["clipboard-read", "clipboard-write"])
        searches = []
        p.on("request", lambda r: searches.append(r.url) if "/dredgr/v1/search" in r.url else None)
        p.goto(self.base + "#/search")
        p.wait_for_selector(READY + " .search[data-end=none]")
        self.until(lambda: p.evaluate("document.activeElement?.id") == "search-q", "the field focused")
        self.assertEqual(searches, [])

        # Streaming: rows before the slow feed's part, which the status names as awaited.
        p.fill("#search-q", "mock")
        p.press("#search-q", "Enter")
        p.wait_for_selector(".rel-table tbody tr")
        self.assertTrue(p.url.endswith("#/search?q=mock"))
        self.assertEqual(p.get_attribute(".search", "data-end"), "running")
        self.assertIn("Slow feed", p.text_content(".ss-more"))
        self.assertTrue(p.is_visible("#search-stop"))
        p.wait_for_selector(".search[data-end=done]", timeout=20_000)
        self.assertEqual(len(searches), 1)
        self.assertIn("30 releases from 3 of 9 indexers", p.text_content(".ss-line"))
        more = p.text_content(".ss-more")
        for name in ("Server error site", "Rate limited site", "Hanging site", "Garbage answers", "Behind a dead proxy", "Captcha site"):
            self.assertIn(name, more)
        self.assertNotIn("Slow feed", more)
        self.assertFalse(p.is_visible("#search-stop"))  # invisible, its place kept
        indexer = lambda: p.locator(".rel-table tbody td.c-indexer").all_text_contents()  # noqa: E731
        self.assertEqual(indexer()[0], "Quick feed")  # the order found: the quick feed first
        self.assertEqual(indexer()[-1], "Slow feed")

        # Each indexer's outcome, opened from the status.
        p.click("#search-parts-btn")
        self.assertEqual(p.locator(".part").count(), 9)
        self.assertIn("10 releases", p.text_content(".part[data-id='3']"))
        self.assertIn("asked again in", p.text_content(".part[data-id='5']"))  # the 429's back-off (3 h)
        self.assertEqual(p.get_attribute(".part[data-id='5']", "data-status"), "backoff")
        self.assertEqual(p.text_content(".part[data-id='5'] .part-ms"), "—")  # not asked: no time
        self.assertEqual(p.get_attribute(".part[data-id='5'] a.part-name", "href"), "#/indexers/5")

        # Sort: natural order (largest first), reverse, then the order found again.
        size = lambda: [float(t.split()[0]) * {"GiB": 1024, "MiB": 1}[t.split()[1]]  # noqa: E731
                        for t in p.locator(".rel-table tbody td.c-size").all_text_contents()]
        p.click("th[data-key=size] .sort")
        self.assertTrue(p.url.endswith("sort=-size"))
        self.assertEqual(size(), sorted(size(), reverse=True))
        self.assertEqual(p.get_attribute("th[data-key=size]", "aria-sort"), "descending")
        p.click("th[data-key=size] .sort")
        self.assertEqual(size(), sorted(size()))
        p.click("th[data-key=size] .sort")
        self.assertTrue(p.url.endswith("#/search?q=mock"))
        self.assertEqual(indexer()[0], "Quick feed")
        self.assertEqual(len(searches), 1)  # sorting asks nothing

        # Links: the title opens the release's detail, which holds the site's page in a new tab;
        # the download link copied (no magnet on the mock).
        first = p.locator(".rel-table tbody tr").first
        self.assertEqual(first.locator("a.rel-title").get_attribute("href"), "#/search?q=mock&rel=1.1")
        first.locator("a.rel-title").click()
        self.until(lambda: p.evaluate("document.activeElement?.id") == "rel-detail-title", "the detail's title focused")
        site = p.locator("#rel-detail .rel-acts a[target=_blank]")
        self.assertEqual(site.get_attribute("href"), "http://127.1.0.1:18100/site/quick/details/1")
        self.assertIn("Quick feed", p.text_content("#rel-detail .facts"))
        p.keyboard.press("Escape")
        p.wait_for_selector("#rel-detail", state="hidden")
        self.assertTrue(p.url.endswith("#/search?q=mock"))
        self.assertEqual(p.evaluate("document.activeElement.closest('tr')?.dataset.rel"), "1.1")
        get = first.locator("a[download]")
        # Named by dredgr's answer (`file`, the title, plus .torrent), not by the attribute.
        self.assertEqual(get.get_attribute("download"), "")
        link = get.get_attribute("href")
        self.assertTrue(link.startswith(self.base + "1/download?link="), link)
        self.assertTrue(link.endswith("&file=Mock.Release.0001.S01E01.1080p.WEB-DL.DDP5.1.H.264-MOCK"), link)
        first.locator("[data-part=copy]").click()
        self.assertEqual(p.evaluate("navigator.clipboard.readText()"), link)
        self.assertEqual(first.locator("[data-part=copy]").get_attribute("aria-label"), "Copied")

        # Back to a finished search shows it as it was; the button asks anew.
        p.click("a.nav-link[href='#/apps']")
        p.wait_for_selector(READY + "[data-screen=apps]")
        p.go_back()
        p.wait_for_selector(READY + " .search[data-end=done]")
        self.assertEqual(p.locator(".rel-table tbody tr").count(), 30)
        self.assertEqual(len(searches), 1)
        p.click("#search-go")
        p.wait_for_selector(".search[data-end=done]", timeout=20_000)
        self.assertEqual(len(searches), 2)

        # Stop: the awaited named, nothing more added after it.
        p.fill("#search-q", "stop me")
        p.press("#search-q", "Enter")
        p.wait_for_selector(".search[data-end=running] .rel-table tbody tr")  # this search's own rows
        p.click("#search-stop")
        self.assertEqual(p.get_attribute(".search", "data-end"), "stopped")
        self.assertIn("Not waited for", p.text_content(".ss-more"))
        self.assertIn("Slow feed", p.text_content(".ss-more"))
        rows = p.locator(".rel-table tbody tr").count()
        self.assertIn(rows, (10, 20))  # the quick feed's, perhaps the steady one's
        p.wait_for_timeout(3_000)  # the slow feed answers at 2.5 s: nothing of it shows
        self.assertEqual(p.locator(".rel-table tbody tr").count(), rows)
        self.assertNotIn("Slow feed", indexer())

        # A scope with no enabled indexer: said; dredgr's start names no indexer (it is asked).
        p.click("#search-in")
        p.click(".ip-panel [data-in=usenet]")
        p.click("#search-go")
        p.wait_for_selector(".search[data-end=nothing]")
        self.assertIn("No usenet indexer is enabled", p.text_content(".ss-line"))
        self.assertEqual(searches[3:], [self.base + "dredgr/v1/search?query=stop+me&indexerIds=-1"])

        # A search dredgr refuses: its problem in the status, the unknown id offered as it is.
        p.goto(self.base + "#/search?q=x&in=999")
        p.wait_for_selector(READY + " .search[data-end=refused]")
        self.assertIn("999", p.text_content(".ss-more") + p.text_content(".ss-line"))
        self.assertEqual(p.text_content("#search-in"), "Indexer 999")

        # Leaving mid-search: nothing raised; coming back searches again (it had not finished).
        p.goto(self.base + "#/search?q=leave")
        p.wait_for_selector(".search[data-end=running]")
        p.click("a.nav-link[href='#/indexers']")
        p.wait_for_selector(READY + "[data-screen=indexers]")
        n = len(searches)
        p.go_back()
        p.wait_for_selector(".search[data-end=done]", timeout=20_000)
        self.assertEqual(len(searches), n + 1)
        self.assertEqual(self.errors, [])

    # ---- the search's options, narrowing, More, a release's detail

    def searching(self, p):
        """The /search requests the page sends, each as its decoded query pairs."""
        sent = []
        p.on("request", lambda r: sent.append(urllib.parse.parse_qsl(urllib.parse.urlsplit(r.url).query))
             if "/dredgr/v1/search" in r.url else None)
        return sent

    def rows(self, p):
        return p.locator(".rel-table tbody tr").count()

    def asked(self, p, act):
        """Runs `act`, which starts a search, and waits for its end: the request's query pairs."""
        with p.expect_request(lambda r: "/dredgr/v1/search" in r.url) as req:
            act()
        p.wait_for_selector(".search[data-end=done]", timeout=20_000)
        return urllib.parse.parse_qsl(urllib.parse.urlsplit(req.value.url).query)

    def test_search_pick(self):
        """On `failing` with one indexer disabled: several indexers ticked go into the URL and are
        sent as `indexerIds`; a reload ticks them again; a tag ticks its enabled indexers; a protocol
        unticks them all; disabled indexers come after every enabled one."""
        fixture("up", "failing")
        self.addCleanup(fixture, "up", "imported")
        self.assertEqual(dredgr("PATCH", "indexers/7", {"enable": False})[0], 200)
        p = self.page()
        sent = self.searching(p)
        p.goto(self.base + "#/search")
        p.wait_for_selector(READY + " .search[data-end=none]")
        self.assertEqual(p.text_content("#search-in"), "All indexers")
        p.click("#search-in")
        boxes = p.locator(".ip-list .check")
        muted = [boxes.nth(i).evaluate("e => e.classList.contains('muted')") for i in range(boxes.count())]
        self.assertEqual(muted, sorted(muted))  # the disabled after the enabled
        self.assertEqual(muted.count(True), 1)
        p.check(".ip-list .check:has-text('Quick feed') input")
        p.check(".ip-list .check:has-text('Steady feed') input")
        self.assertEqual(p.text_content("#search-in"), "2 indexers")
        p.fill("#search-q", "two")
        p.click("#search-go")
        p.wait_for_selector(".search[data-end=done]", timeout=20_000)
        self.assertEqual(dict(hash_query(p.url))["in"], "1,2")
        self.assertEqual(dict(sent[-1])["indexerIds"], "1,2")
        p.reload()
        p.wait_for_selector(READY + " .search[data-end=done]", timeout=20_000)
        self.assertEqual(p.text_content("#search-in"), "2 indexers")
        p.click("#search-in")
        self.assertTrue(p.is_checked(".ip-list .check:has-text('Quick feed') input"))
        p.click(".ip-panel .menu-item:has-text('via-proxy')")
        self.assertFalse(p.is_visible(".ip-panel"))
        self.assertEqual(p.text_content("#search-in"), "Behind a dead proxy")
        p.click("#search-in")
        p.click(".ip-panel [data-in=torrent]")
        self.assertEqual(p.text_content("#search-in"), "Torrent indexers")
        self.assertEqual(p.locator(".ip-list input:checked").count(), 0)

    def test_search_options(self):
        """On `failing`: the options are closed until set; the type, its id (one kind at a
        time), its fields, categories (a subcategory in its folded family) and the releases per indexer
        go into the URL under the API's names and are sent as asked; the summary says what is set; a
        reload fills them again from the URL; another id kind replaces the first; another type keeps the
        id they share and drops the rest; Back shows the kept search, its options as they were."""
        fixture("up", "failing")
        self.addCleanup(fixture, "up", "imported")
        p = self.page()
        sent = self.searching(p)
        p.goto(self.base + "#/search")
        p.wait_for_selector(READY + " .search[data-end=none]")
        self.assertIsNone(p.get_attribute(".search-opts", "open"))
        self.assertIn("any type, all categories", p.text_content(".so-said"))

        p.click(".search-opts > summary")
        p.select_option("#so-type", "tv")
        self.assertEqual(p.input_value("#so-ref"), "tvdbId")  # the type's first id
        p.fill("#so-ref-v", "81189")
        p.fill("#so-season", "1")
        p.fill("#so-episode", "2")
        self.assertFalse(p.is_visible("#so-c5040"))  # folded beside its family
        p.click(".so-subs[data-top='5000'] > summary")
        p.check("#so-c5040")
        # A ticked category takes in its subcategories: shown ticked and fixed, not sent on their own;
        # unticked, each is as it was.
        p.check("#so-c5000")
        self.assertTrue(p.is_checked("#so-c5020") and p.is_disabled("#so-c5020") and p.is_disabled("#so-c5040"))
        self.assertIn("TV", p.text_content(".so-said"))
        self.assertNotIn("TV/HD", p.text_content(".so-said"))
        p.uncheck("#so-c5000")
        self.assertTrue(p.is_checked("#so-c5040") and p.is_enabled("#so-c5040"))
        self.assertFalse(p.is_checked("#so-c5020"))
        p.check("#so-c2000")
        p.fill("#so-limit", "7")
        said = p.text_content(".so-said")
        for w in ("TV", "TheTVDB 81189", "Season 1", "Episode 2", "7 per indexer"):
            self.assertIn(w, said)
        p.fill("#search-q", "show")
        self.asked(p, lambda: p.press("#search-q", "Enter"))
        self.assertEqual(hash_query(p.url), [("q", "show"), ("type", "tv"), ("tvdbId", "81189"), ("season", "1"),
                                             ("episode", "2"), ("cats", "2000,5040"), ("limit", "7")])
        self.assertEqual(len(sent), 1)
        self.assertEqual(dict(sent[0]), {"query": "show", "type": "tvsearch", "tvdbId": "81189", "season": "1",
                                         "episode": "2", "categories": "2000,5040", "limit": "7"})

        # A reload: the options open and filled from the URL, the search sent again as it was.
        p.reload()
        p.wait_for_selector(READY + " .search-opts[open] #so-ref-v")
        p.wait_for_selector(".search[data-end=done]", timeout=20_000)
        self.assertEqual([p.input_value(f) for f in ("#so-type", "#so-ref", "#so-ref-v", "#so-season", "#so-episode", "#so-limit")],
                         ["tv", "tvdbId", "81189", "1", "2", "7"])
        self.assertTrue(p.is_checked("#so-c2000") and p.is_checked("#so-c5040"))
        self.assertFalse(p.is_checked("#so-c5000"))
        self.assertEqual(p.get_attribute(".so-subs[data-top='5000']", "open"), "")  # a ticked subcategory unfolds
        self.assertIsNone(p.get_attribute(".so-subs[data-top='2000']", "open"))
        self.assertEqual(sent[1], sent[0])

        # Another id kind replaces the first.
        p.select_option("#so-ref", "imdbId")
        p.fill("#so-ref-v", "tt0944947")
        self.asked(p, lambda: p.click("#search-go"))
        q = dict(hash_query(p.url))
        self.assertEqual((q.get("imdbId"), q.get("tvdbId")), ("tt0944947", None))
        self.assertEqual((dict(sent[2]).get("imdbId"), dict(sent[2]).get("tvdbId")), ("tt0944947", None))
        tv_url = p.url

        # Movies: the IMDb id kept (both types take it), season and episode dropped; categories as they were.
        p.select_option("#so-type", "movie")
        self.assertEqual((p.input_value("#so-ref"), p.input_value("#so-ref-v")), ("imdbId", "tt0944947"))
        self.assertEqual(p.locator("#so-season").count(), 0)
        self.asked(p, lambda: p.click("#search-go"))
        self.assertEqual(hash_query(p.url), [("q", "show"), ("type", "movie"), ("imdbId", "tt0944947"),
                                             ("cats", "2000,5040"), ("limit", "7")])
        self.assertEqual(dict(sent[3]), {"query": "show", "type": "movie", "imdbId": "tt0944947",
                                         "categories": "2000,5040", "limit": "7"})

        # Back: the TV search kept from this visit, its options shown as they were, nothing sent.
        p.go_back()
        self.until(lambda: p.url == tv_url, "Back to the TV search")
        p.wait_for_selector(".search[data-end=done]")
        self.assertEqual([p.input_value(f) for f in ("#so-type", "#so-ref", "#so-ref-v", "#so-season", "#so-episode")],
                         ["tv", "imdbId", "tt0944947", "1", "2"])
        self.assertEqual(len(sent), 4)
        self.assertEqual(self.errors, [])

    def test_search_narrow(self):
        """On `failing` (three feeds of the same ten titles: six TV, four movies): words,
        an indexer and a category narrow what came, in the URL without a history entry and without
        asking again; the lists offer only what came, with counts; "N of M releases"; a family takes
        its subcategories; Back to the search shows it narrowed as left; nothing matching says so and
        "Clear filters" brings every release back, the focus in the filter."""
        fixture("up", "failing")
        self.addCleanup(fixture, "up", "imported")
        p = self.page()
        sent = self.searching(p)
        p.goto(self.base + "#/search?q=mock")
        p.wait_for_selector(READY + " .search[data-end=done]", timeout=20_000)
        self.assertEqual(self.rows(p), 30)
        depth = p.evaluate("history.length")
        opts = lambda sel: p.eval_on_selector_all(sel + " option", "os => os.map(o => [o.value, o.textContent])")  # noqa: E731
        self.assertEqual(opts("#search-from"), [["", "From all indexers"], ["1", "Quick feed (10)"], ["3", "Slow feed (10)"],
                                                ["2", "Steady feed (10)"]])
        self.assertEqual([v for v, _ in opts("#search-cat")], ["", "2000", "2040", "5000", "5040"])
        self.assertIn("(12)", opts("#search-cat")[1][1])  # four movies from each feed

        p.fill("#search-find", "e10")
        self.until(lambda: hash_query(p.url) == [("q", "mock"), ("find", "e10")], "find in the URL")
        self.assertEqual(self.rows(p), 3)
        self.assertEqual(p.text_content(".rel-shown"), "3 of 30 releases")
        p.fill("#search-find", "S01E0 release")  # every word, any case
        p.select_option("#search-cat", "5000")
        self.until(lambda: self.rows(p) == 18, "18 TV releases of episodes 1 to 9")
        self.assertEqual(p.text_content(".rel-shown"), "18 of 30 releases")
        p.select_option("#search-from", "2")
        self.until(lambda: self.rows(p) == 6, "the steady feed's six")
        self.assertEqual(set(p.locator(".rel-table tbody td.c-indexer").all_text_contents()), {"Steady feed"})
        self.assertEqual(hash_query(p.url), [("q", "mock"), ("find", "S01E0 release"), ("from", "2"), ("cat", "5000")])
        p.select_option("#search-cat", "2000")  # the family: its subcategory's releases too
        self.until(lambda: self.rows(p) == 3, "the steady feed's movies of episodes 1 to 9")
        self.assertEqual(p.evaluate("history.length"), depth)
        self.assertEqual(len(sent), 1)  # narrowing asks nothing

        # Back to the search: narrowed as it was left, nothing asked again.
        p.click("a.nav-link[href='#/indexers']")
        p.wait_for_selector(READY + "[data-screen=indexers]")
        p.go_back()
        p.wait_for_selector(READY + " .search[data-end=done]")
        self.assertEqual(self.rows(p), 3)
        self.assertEqual([p.input_value(f) for f in ("#search-find", "#search-from", "#search-cat")], ["S01E0 release", "2", "2000"])
        self.assertEqual(len(sent), 1)

        # Nothing matching: said, and the way back to every release.
        p.fill("#search-find", "nothing like it")
        p.wait_for_selector(".search-none:not([hidden])")
        self.assertIn("None of the 30 releases match the filters.", p.text_content(".search-none"))
        p.click(".search-none button")
        self.until(lambda: self.rows(p) == 30, "every release back")
        self.assertEqual(hash_query(p.url), [("q", "mock")])
        self.assertEqual([p.input_value(f) for f in ("#search-find", "#search-from", "#search-cat")], ["", "", ""])
        self.assertEqual(p.evaluate("document.activeElement?.id"), "search-find")
        self.assertEqual(p.text_content(".rel-shown"), "")
        self.assertEqual(len(sent), 1)
        self.assertEqual(self.errors, [])

    def test_search_more(self):
        """On `failing` with the steady feed holding 60 releases: More asks each
        indexer dredgr says may have more (its part's `nextOffset`) in one request, each from its
        own offset (10 for the quick and slow feeds, 60 for the steady one), the other parameters
        as the search's; with no sort the page moves to where the new releases start; an empty
        answer ends More. With a limit, only those that gave a full page are asked again. Stop
        during More: the awaited named, nothing more added."""
        fixture("up", "failing")
        self.addCleanup(fixture, "up", "imported")
        mock_site("steady", {"kind": "xml", "total": 60, "latency_ms": 600})
        p = self.page()
        sent = self.searching(p)
        p.goto(self.base + "#/search?q=mock")
        p.wait_for_selector(READY + " .search[data-end=done]", timeout=20_000)
        self.assertEqual(p.text_content(".pager .muted"), "1–50 of 80")
        self.assertEqual(p.text_content("#search-more"), "More from 3 indexers")
        p.click("#search-more")
        self.until(lambda: p.get_attribute(".search", "data-round") == "2", "round 2")
        p.wait_for_selector(".search[data-end=done]", timeout=20_000)
        self.assertEqual(len(sent), 2)
        d = dict(sent[1])
        self.assertEqual((d["indexerIds"], d["offset"], d["query"]), ("1,2,3", "1:10,2:60,3:10", "mock"))
        self.assertEqual(dict(hash_query(p.url)).get("page"), "2")  # where the next would have started
        self.assertEqual(p.text_content(".pager .muted"), "51–80 of 80")
        self.assertTrue(p.locator(".rel-more").is_hidden())  # nothing came: none has more

        # A limit: a full page asks again, a short one does not; Stop during More.
        p.goto(self.base + "#/search?q=mock&limit=5")
        self.until(lambda: p.get_attribute(".search", "data-end") == "done" and self.rows(p) == 15, "the search with a limit")
        with p.expect_request(lambda r: "/dredgr/v1/search" in r.url) as req:
            p.click("#search-more")
        self.assertEqual(dict(urllib.parse.parse_qsl(urllib.parse.urlsplit(req.value.url).query)),
                         {"query": "mock", "indexerIds": "1,2,3", "offset": "1:5,2:5,3:5", "limit": "5"})
        self.until(lambda: self.rows(p) >= 20, "the quick feed's next five")
        p.click("#search-stop")
        self.assertEqual(p.get_attribute(".search", "data-end"), "stopped")
        self.assertIn("Not waited for", p.text_content(".ss-more"))
        self.assertIn("Slow feed", p.text_content(".ss-more"))
        rows = self.rows(p)
        p.wait_for_timeout(3_000)  # the slow feed answers at 2.5 s: nothing of it shows
        self.assertEqual(self.rows(p), rows)
        self.assertEqual(p.locator(".rel-table tbody td.c-indexer", has_text="Slow feed").count(), 5)
        self.assertTrue(p.locator(".rel-more").is_hidden())  # a stopped search is not asked for more

        # The limit honoured round by round: the steady feed shortened to 7, only the full pages asked again.
        mock_site("steady", {"kind": "xml", "total": 7, "latency_ms": 600})
        self.asked(p, lambda: p.click("#search-go"))
        p.click("#search-more")
        p.wait_for_selector(".search[data-round='2'][data-end=done]", timeout=20_000)
        self.assertEqual(self.rows(p), 27)  # 5 + 5, 5 + 2, 5 + 5
        self.assertEqual(p.text_content("#search-more"), "More from 2 indexers")
        with p.expect_request(lambda r: "/dredgr/v1/search" in r.url) as req:
            p.click("#search-more")
        d = dict(urllib.parse.parse_qsl(urllib.parse.urlsplit(req.value.url).query))
        self.assertEqual((d["indexerIds"], d["offset"]), ("1,3", "1:10,3:10"))
        self.assertEqual(self.errors, [])

    def test_search_release(self):
        """On `failing`: a deep link to the slow feed's release while the search runs says
        "Waiting", then shows it without taking the focus; the open row is marked; Escape in the filled
        field leaves it open, from the detail closes it (the focus on its row); a sort while it is open
        keeps it and its links keep the sort; a release the search did not send is "Not found"; on a
        phone the detail takes the screen and "All releases" goes back to its row."""
        fixture("up", "failing")
        self.addCleanup(fixture, "up", "imported")
        p = self.page()
        sent = self.searching(p)
        p.goto(self.base + "#/search?q=mock&rel=3.1")
        p.wait_for_selector(READY + " .search[data-end=running]")
        p.wait_for_selector("#rel-detail-title:text('Waiting for the release')")
        self.until(lambda: p.evaluate("document.activeElement?.id") == "rel-detail-title", "the detail's title focused")
        p.focus("#search-q")
        p.wait_for_selector(".search[data-end=done]", timeout=20_000)
        self.assertTrue(p.text_content("#rel-detail-title").startswith("Mock.Release.0001.S01E01"))
        self.assertIn("Slow feed", p.text_content("#rel-detail .facts"))
        self.assertEqual(p.evaluate("document.activeElement?.id"), "search-q")  # the focus kept
        self.assertIn("selected", p.get_attribute("tr[data-rel='3.1']", "class"))
        self.assertEqual(p.get_attribute("tr[data-rel='3.1'] .rel-title", "aria-current"), "true")

        # Escape in the filled field is the field's; from the detail it closes it.
        p.press("#search-q", "Escape")
        self.assertTrue(p.is_visible("#rel-detail"))
        p.focus("#rel-detail-title")
        p.keyboard.press("Escape")
        p.wait_for_selector("#rel-detail", state="hidden")
        self.assertEqual(hash_query(p.url), [("q", "mock")])
        self.assertEqual(p.evaluate("document.activeElement.closest('tr')?.dataset.rel"), "3.1")

        # A sort while one is open: the same release, every link keeping the sort.
        p.click("tr[data-rel='1.1'] .rel-title")
        p.wait_for_selector("#rel-detail .rel-acts")
        self.assertFalse(p.is_visible("th[data-key=size]"))  # the list beside the detail: the order as a list
        p.select_option("#search-order", "-size")
        self.until(lambda: hash_query(p.url) == [("q", "mock"), ("sort", "-size"), ("rel", "1.1")], "the sort in the URL")
        self.assertIn("Quick feed", p.text_content("#rel-detail .facts"))
        self.assertTrue(p.text_content("#rel-detail-title").startswith("Mock.Release.0001.S01E01"))
        self.assertEqual(p.get_attribute("#rel-detail .detail-close", "href"), "#/search?q=mock&sort=-size")
        self.assertEqual(p.get_attribute("tr[data-rel='2.4'] .rel-title", "href"), "#/search?q=mock&sort=-size&rel=2.4")
        p.click("#rel-detail .detail-close")
        p.wait_for_selector("#rel-detail", state="hidden")
        self.assertEqual(p.get_attribute("th[data-key=size]", "aria-sort"), "descending")

        # A release this search did not send.
        p.goto(self.base + "#/search?q=mock&rel=1.99")
        p.wait_for_selector("#rel-detail-title:text('Not found')")
        self.assertEqual(len(sent), 1)  # the same search, kept

        self.assertEqual(self.errors, [])

        # A phone: the detail alone on the screen, "All releases" back to its row.
        m = self.page(viewport={"width": 390, "height": 844}, is_mobile=True, has_touch=True)
        m.goto(self.base + "#/search?q=mock&rel=2.3")
        m.wait_for_selector(READY + " .search[data-end=done] #rel-detail .rel-acts", timeout=20_000)
        self.assertFalse(m.is_visible("#search-q"))
        self.assertFalse(m.is_visible(".rel-table"))
        m.click("#rel-detail .back-link")
        m.wait_for_selector("#rel-detail", state="hidden")
        self.assertTrue(m.is_visible(".rel-table"))
        self.assertEqual(hash_query(m.url), [("q", "mock")])
        self.until(lambda: m.evaluate("document.activeElement.closest('tr')?.dataset.rel") == "2.3", "the focus on its row")
        self.assertEqual(self.errors, [])


    def feed_entry(self, indexer, q):
        """One more entry in the history: the indexer's feed asked as an app would."""
        url = f"http://127.0.0.1:9696/{indexer}/api?apikey={KEY}&t=search&q={urllib.parse.quote(q)}"
        req = urllib.request.Request(url, headers={"User-Agent": "Sonarr/4.0.15.2941"})
        with urllib.request.urlopen(req, timeout=30) as r:
            self.assertEqual(r.status, 200)

    def test_history(self):
        """On `failing`: the newest first; the filters go into the URL without a history
        entry and are what dredgr is asked; none matching, "Clear filters" (the focus on the first
        segment); a row's width opens its detail (the focus on its title), a nothing-found entry
        shows the site's answer and its links; Escape closes it (the focus back on its row), Back
        opens it again; an entry off the page is read alone, a missing one "Not found". Paged (the
        API's `limit` lowered to 5 on the way): Older and Newer by the API's `next` and `prev`, also
        after a reload, the total beside them; Newer up to the top is the newest page (its URL); page 1 read again when an entry is recorded, a new entry on top with the focus kept."""
        self.fresh()
        fixture("up", "failing")
        _, got = dredgr("GET", "history?limit=50")
        entries = {e["id"]: e for e in got["entries"]}
        self.assertEqual(len(entries), 14)
        # The one search's nine entries come in any order; the server error site's failure is one.
        err = next(i for i, e in entries.items() if e["indexerId"] == 4)
        p = self.page()
        asked = []
        p.on("request", lambda r: asked.append(urllib.parse.urlsplit(r.url).query) if "/dredgr/v1/history" in r.url else None)
        rows = lambda: p.locator(".hist-table tbody tr").evaluate_all("rs => rs.map(r => Number(r.dataset.id))")  # noqa: E731
        p.goto(self.base + "#/history")
        p.wait_for_selector(READY + " .hist-table tbody tr")
        self.assertEqual(rows(), sorted(entries, reverse=True))
        self.assertEqual(p.get_attribute("a.nav-link[aria-current=page]", "href"), "#/history")
        self.assertEqual(p.text_content(".view-tabs a[aria-current=page]"), "Entries")
        self.assertIn("“Nothing Here” · From 1000", p.text_content("tr[data-id='12'] .c-request"))
        self.assertIn("S01E02", p.text_content("tr[data-id='11'] .c-request"))
        self.assertIn("IMDb tt0111161", p.text_content("tr[data-id='13'] .c-request"))
        self.assertIn("Failed", p.text_content(f"tr[data-id='{err}'] .c-outcome"))

        # The filters: in the URL, replaced (no history entry), and what dredgr is asked.
        depth = p.evaluate("history.length")
        p.click(".segmented[aria-label=Outcome] .segment[data-value=no]")
        failed = sorted((i for i, e in entries.items() if not e["successful"]), reverse=True)
        self.until(lambda: rows() == failed, "the failures alone")
        self.assertEqual(hash_query(p.url), [("ok", "no")])
        self.assertIn("successful=false", asked[-1])
        p.select_option("#hist-indexer", "4")
        self.until(lambda: rows() == [err], "the server error site's failure")
        self.assertEqual(hash_query(p.url), [("in", "4"), ("ok", "no")])
        self.assertIn("indexerIds=4", asked[-1])
        p.click(".segmented[aria-label=Event] .segment[data-value=grab]")
        p.wait_for_selector(".hist .ix-none:has-text('No entry matches these filters')")
        self.assertFalse(p.is_visible(".hist-table"))
        self.assertEqual(p.get_attribute(".segmented[aria-label=Event] .segment[data-value=grab]", "aria-pressed"), "true")
        p.click(".hist .ix-none button:has-text('Clear filters')")
        self.until(lambda: rows() == sorted(entries, reverse=True), "every entry again")
        self.assertTrue(p.url.endswith("#/history"))
        self.assertEqual(p.evaluate("document.activeElement.dataset.value"), "")
        self.assertEqual(p.evaluate("history.length"), depth)

        # A row's width opens its detail; the site's answer for a nothing-found entry.
        p.click("tr[data-id='12'] .c-time")
        p.wait_for_selector("#hist-detail .hist-answer")
        self.assertTrue(p.url.endswith("#/history/12"))
        self.assertEqual(p.evaluate("document.activeElement.id"), "hist-detail-title")
        self.assertEqual(p.text_content("#hist-detail-title"), "Search")
        self.assertIn("selected", p.get_attribute("tr[data-id='12']", "class"))
        fact = lambda dt: p.text_content(f"#hist-detail .fact:has(dt:text-is('{dt}')) dd")  # noqa: E731
        self.assertEqual(fact("Asked by"), "Sonarr through the indexer's feed")
        self.assertEqual(fact("Results"), "0")
        self.assertEqual(fact("Narrowed by"), "From 1000")
        self.assertEqual(p.get_attribute("#hist-detail a:has-text('Search again')", "href"), "#/search?q=Nothing+Here&in=1")
        self.assertEqual(p.get_attribute("#hist-detail a:has-text(\"This indexer's entries\")", "href"), "#/history?in=1")
        self.assertEqual(p.text_content(".hist-excerpt"), entries[12]["answer"]["excerpt"])
        p.keyboard.press("Escape")
        p.wait_for_selector("#hist-detail", state="hidden")
        self.assertTrue(p.url.endswith("#/history"))
        self.assertEqual(p.evaluate("document.activeElement.closest('tr')?.dataset.id"), "12")
        p.go_back()
        p.wait_for_selector("#hist-detail .hist-answer")
        # A grab has no "Search again"; a failure's reason on red.
        p.click("tr[data-id='14'] .row-link")
        p.wait_for_selector("#hist-detail-title:text-is('Grab')")
        self.assertEqual(p.locator("#hist-detail a:has-text('Search again')").count(), 0)
        p.click(f"tr[data-id='{err}'] .row-link")
        p.wait_for_selector("#hist-detail .detail-status.tone-danger")

        # An entry off the page (a grab filter, a search entry) is read alone; a missing one is not found.
        p.goto(self.base + "#/history/13?event=grab")
        p.wait_for_selector("#hist-detail-title:text-is('Search')")
        self.assertIn("before=14&limit=1", asked[-1])
        self.assertEqual(rows(), [14])
        p.goto(self.base + "#/history/999")
        p.wait_for_selector("#hist-detail-title:text-is('Not found')")
        self.assertEqual(self.errors, [])

        # Paged by 5: Older and Newer by the API's cursors, a reload too; the top is the newest page.
        q = self.page()
        q.route(re.compile(r"/dredgr/v1/history\?"), lambda r: r.continue_(url=r.request.url.replace("limit=50", "limit=5")))
        q.clock.install()
        rows = lambda: q.locator(".hist-table tbody tr").evaluate_all("rs => rs.map(r => Number(r.dataset.id))")  # noqa: E731
        q.goto(self.base + "#/history")
        q.wait_for_selector(READY + " .hist-table tbody tr")
        self.assertEqual(rows(), [14, 13, 12, 11, 10])
        self.assertEqual(q.get_attribute(".pager span.btn", "aria-disabled"), "true")
        self.assertEqual(q.text_content(".pager span.btn"), "Newer")
        q.click(".pager a[rel=next]")
        self.until(lambda: rows() == [9, 8, 7, 6, 5], "page 2")
        self.assertEqual(hash_query(q.url), [("before", "10")])
        self.assertEqual(q.get_attribute(".pager a[rel=prev]", "href"), "#/history?after=9")
        self.assertIn("14 entries", q.text_content(".pager span.muted"))
        q.click(".pager a[rel=next]")
        self.until(lambda: rows() == [4, 3, 2, 1], "page 3")
        self.assertEqual(q.text_content(".pager span[aria-disabled]"), "Older")
        q.click(".pager a[rel=prev]")
        self.until(lambda: rows() == [9, 8, 7, 6, 5], "page 2 again")
        self.assertEqual(hash_query(q.url), [("after", "4")])
        q.reload()
        q.wait_for_selector(READY + " .hist-table tbody tr")
        self.assertEqual(rows(), [9, 8, 7, 6, 5])
        self.assertEqual(q.get_attribute(".pager a.btn:first-child", "href"), "#/history?after=9")  # the server says

        # Page 1 read again when an entry is recorded (at most every 5 s): a new entry on top, the
        # focused row keeps the focus.
        q.click(".pager a.btn:first-child")
        self.until(lambda: rows() == [14, 13, 12, 11, 10], "page 1")
        self.until(lambda: q.url.endswith("#/history"), "the top is the newest page")
        q.focus("tr[data-id='12'] .row-link")
        self.feed_entry(1, "poll")
        q.clock.run_for(6_000)
        self.until(lambda: rows() == [15, 14, 13, 12, 11], "the new entry on top")
        self.assertEqual(q.evaluate("document.activeElement.closest('tr')?.dataset.id"), "12")
        self.assertEqual(self.errors, [])

    def test_stats(self):
        """On `failing`: searches over the last week by default; the figures summed (the
        failed share, the indexers with one); by app (unnamed as "Not named"), by indexer with the
        counts and failures leading to History filtered; a sort by a column into the URL (twice: the
        other way, aria-sort said); RSS and grabs; a window with none says so and offers everything
        kept; the tabs to Entries; more than 50 indexers paged here."""
        self.fresh()
        fixture("up", "failing")
        p = self.page()
        asked = []
        p.on("request", lambda r: asked.append(urllib.parse.urlsplit(r.url).query) if "/dredgr/v1/stats" in r.url else None)
        names = lambda: p.locator(".stats-ix tbody .c-name").evaluate_all("cs => cs.map(c => c.textContent)")  # noqa: E731
        fig = lambda dt: p.text_content(f".stats-figure:has(dt:text-is('{dt}')) dd")  # noqa: E731
        p.goto(self.base + "#/stats")
        p.wait_for_selector(READY + " .stats-ix tbody tr")
        self.assertEqual(p.get_attribute("a.nav-link[aria-current=page]", "href"), "#/history")
        self.assertEqual(p.text_content(".view-tabs a[aria-current=page]"), "Stats")
        self.assertRegex(asked[0], r"^since=\d{4}-\d\d-\d\dT")
        self.assertEqual(p.get_attribute(".segmented[aria-label=Period] [aria-pressed=true]", "data-value"), "week")
        self.assertEqual(fig("Searches"), "12")
        self.assertEqual(fig("Failed"), "6 · 50%")
        self.assertEqual(fig("Indexers used"), "9")
        self.assertEqual(p.locator(".stats-apps tbody .c-name").evaluate_all("cs => cs.map(c => c.textContent)"),
                         ["Not named", "Sonarr", "Radarr"])
        self.assertEqual(names()[0], "Quick feed")
        self.assertEqual(p.get_attribute(".stats-ix tbody tr:first-child .c-count a", "href"), "#/history?in=1&event=query")
        self.assertEqual(p.get_attribute(".stats-ix tbody tr:has-text('Server error site') .c-failed a", "href"),
                         "#/history?in=4&event=query&ok=no")
        self.assertIn("Sonarr 2", p.get_attribute(".stats-ix tbody tr:first-child .c-count a", "title"))
        # To History by app (its `app=`; "Not named": no User-Agent); no failure, no link.
        self.assertEqual(p.locator(".stats-apps a").evaluate_all("as => as.map(a => a.getAttribute('href'))"),
                         ["#/history?app=&event=query", "#/history?app=&event=query&ok=no",
                          "#/history?app=Sonarr&event=query", "#/history?app=Radarr&event=query"])

        # Sorting: by name ascending, then descending; in the URL, replaced.
        depth = p.evaluate("history.length")
        p.click(".stats-ix th[data-key=name] button")
        all_names = sorted(names(), key=str.casefold)
        self.until(lambda: names() == all_names, "sorted by name")
        self.assertEqual(hash_query(p.url), [("sort", "name")])
        self.assertEqual(p.get_attribute(".stats-ix th[data-key=name]", "aria-sort"), "ascending")
        p.click(".stats-ix th[data-key=name] button")
        self.until(lambda: names() == all_names[::-1], "sorted by name, the other way")
        self.assertEqual(p.get_attribute(".stats-ix th[data-key=name]", "aria-sort"), "descending")
        self.assertIsNone(p.get_attribute(".stats-ix th[data-key=count]", "aria-sort"))
        self.assertEqual(p.evaluate("history.length"), depth)

        # Another event, another window: RSS and grabs, the day (a new read).
        p.click(".segmented[aria-label=Event] .segment[data-value=rss]")
        self.until(lambda: names() == ["Quick feed"], "RSS: the quick feed alone")
        self.assertEqual(fig("RSS syncs"), "1")
        self.assertEqual(p.get_attribute(".stats-ix tbody .c-count a", "href"), "#/history?in=1&event=rss")
        n = len(asked)
        p.click(".segmented[aria-label=Period] .segment[data-value=day]")
        self.until(lambda: len(asked) == n + 1, "the day read")
        self.assertEqual(hash_query(p.url), [("period", "day"), ("event", "rss"), ("sort", "-name")])
        p.click(".segmented[aria-label=Event] .segment[data-value=grab]")
        self.until(lambda: fig("Grabs") == "1", "one grab")

        # A window with none (dredgr's answer emptied on the way): said, and everything kept offered.
        _, real = dredgr("GET", "stats")
        later = self.page()
        later.route(re.compile(r"/dredgr/v1/stats\?since="), lambda r: r.fulfill(json={**real, "indexers": [], "sources": []}))
        later.goto(self.base + "#/stats?period=day")
        later.wait_for_selector(READY + " .stats .ix-none:not([hidden])")
        self.assertIn("the last 24 hours", later.text_content(".stats .ix-none"))
        later.click(".stats .ix-none button:has-text('Show all')")
        later.wait_for_selector(".stats-ix tbody tr")
        self.assertEqual(hash_query(later.url), [("period", "all")])
        self.assertEqual(later.text_content(".stats-window"), "All the history keeps")

        # More than 50 indexers: paged here, 50 a page.
        one = real["indexers"][0]
        many = {**real, "indexers": real["indexers"] + [{**one, "indexerId": 100 + i, "name": f"Extra {i:02}"} for i in range(60)]}
        wide = self.page()
        wide.route("**/dredgr/v1/stats*", lambda r: r.fulfill(json=many))
        wide.goto(self.base + "#/stats?sort=name")
        wide.wait_for_selector(READY + " .stats-ix tbody tr")
        self.assertEqual(wide.locator(".stats-ix tbody tr").count(), 50)
        self.assertEqual(wide.text_content(".stats .pager .muted"), "1–50 of 69 indexers")
        wide.click(".stats .pager a[rel=next]")
        self.until(lambda: wide.locator(".stats-ix tbody tr").count() == 19, "page 2")
        self.assertEqual(hash_query(wide.url), [("sort", "name"), ("page", "2")])

        # The tabs: Entries.
        p.click(".view-tabs a:text-is('Entries')")
        p.wait_for_selector(READY + " .hist-table tbody tr")
        self.assertEqual(self.errors, [])

    def test_proxies(self):
        """The proxies in the order dredgr picks them (by id), kind and address; a row's
        width opens its detail (the focus on its title): sign-in, tags linked, what it carries and the
        tagged indexers an earlier proxy carries; Escape closes it (the focus back on its row), Back
        opens it again; a test that fails names the site tried and why, its status then calls it
        failing; one that works (dredgr's answer on the way) says so; a proxy of the config file has no
        Edit or Delete; a delete asks first (Cancel keeps it), then the row goes, the focus on its
        neighbour; a missing id is not found."""
        self.fresh()
        p = self.page()
        ids = lambda: p.locator(".px-table tbody tr").evaluate_all("rs => rs.map(r => Number(r.dataset.id))")  # noqa: E731
        cell = lambda i, c: p.text_content(f".px-table tr[data-id='{i}'] .{c}")  # noqa: E731
        p.goto(self.base + "#/proxies")
        p.wait_for_selector(READY + " .px-table tbody tr")
        self.assertEqual(p.get_attribute("a.nav-link[aria-current=page]", "href"), "#/proxies")
        self.assertEqual(ids(), [1, 2, 3, 4])
        self.assertEqual([cell(i, "c-kind") for i in (1, 2, 3, 4)], ["HTTP", "SOCKS5", "SOCKS4", "FlareSolverr"])
        self.assertEqual(cell(2, "c-addr"), "127.0.0.1:18182")
        self.assertEqual(cell(4, "c-addr"), "http://127.0.0.1:18100/site/flaresolverr/")
        self.assertEqual(cell(1, "c-status"), "Not checked")
        self.assertEqual(cell(3, "c-status"), "Carries nothing")
        self.assertEqual(cell(3, "c-tags"), "No tags")
        self.assertEqual(p.get_attribute(".px-table tr[data-id='2'] .c-carries", "title"), "Usenet")
        self.assertEqual(p.get_attribute(".toolbar a[href='#/settings/proxy']", "href"), "#/settings/proxy")

        # The detail: a row's width opens it; what it carries, and the tagged indexer another carries.
        p.click(".px-table tr[data-id='2'] .c-kind")
        p.wait_for_selector("#px-detail-title:text-is('Socks5 proxy')")
        self.assertTrue(p.url.endswith("#/proxies/2"))
        self.assertEqual(p.evaluate("document.activeElement.id"), "px-detail-title")
        self.assertIn("selected", p.get_attribute(".px-table tr[data-id='2']", "class"))
        fact = lambda dt: p.text_content(f"#px-detail .fact:has(dt:text-is('{dt}')) dd")  # noqa: E731
        self.assertEqual(fact("Sign-in"), "proxyuser · password set")
        self.assertEqual(p.locator("#px-detail .fact:has(dt:text-is('Tags')) a").evaluate_all("as => as.map(a => a.getAttribute('href'))"),
                         ["#/tags/3", "#/tags/5"])
        self.assertEqual(p.get_attribute("#px-detail .fact:has(dt:text-is('Carries')) a", "href"), "#/indexers/6")
        self.assertEqual(fact("Tagged, routed elsewhere"), "13City through Http proxy")
        self.assertEqual(p.get_attribute("#px-detail .fact:has(dt:text-is('Tagged, routed elsewhere')) a:last-child", "href"), "#/proxies/1")
        self.assertEqual(p.get_attribute("#px-edit", "href"), "#/proxies/edit/2")
        p.keyboard.press("Escape")
        p.wait_for_selector("#px-detail", state="hidden")
        self.assertTrue(p.url.endswith("#/proxies"))
        self.assertEqual(p.evaluate("document.activeElement.closest('tr')?.dataset.id"), "2")
        p.go_back()
        p.wait_for_selector("#px-detail-title:text-is('Socks5 proxy')")

        # A test that works (dredgr's answer on the way): each site reached; the row says so too.
        p.route("**/dredgr/v1/proxies/2/test", lambda r: r.fulfill(json={"ok": True, "reason": None, "sites": [
            {"site": "http://127.0.14.4:18100", "indexerIds": [6], "ok": True, "detail": "Reached through it."}]}))
        p.click("#px-test")
        p.wait_for_selector("#px-detail .detail-status:has-text('Works')")
        self.assertIn("Each site it carries was reached through it.", p.text_content("#px-detail .detail-status"))
        self.assertIn("Tested", p.text_content("#px-detail .status-times"))
        self.assertIn("http://127.0.14.4:18100", p.text_content("#px-detail .px-sites"))
        self.assertIn("Usenet", p.text_content("#px-detail .px-sites"))
        self.assertEqual(cell(2, "c-status"), "Works")
        self.assertEqual(p.locator(".toast").count(), 0)  # said in the detail, not in a note

        # A test that fails: the site and why; the health check then names it failing.
        p.click(".px-table tr[data-id='1'] .row-link")
        p.wait_for_selector("#px-detail-title:text-is('Http proxy')")
        p.click("#px-test")
        p.wait_for_selector("#px-detail .px-sites .status.danger")
        self.assertIn("http://127.0.16.3:18100", p.text_content("#px-detail .px-sites"))
        # Failing in amber as an indexer's or app's; the site's reason is the status's, said once (P6c2).
        p.wait_for_selector("#px-detail .detail-status .status.warn:has-text('Failing')")
        self.assertIn("Connection refused", p.text_content("#px-detail .detail-status .reason"))
        self.assertEqual(p.locator("#px-detail .px-site-detail").count(), 0)
        self.assertEqual(cell(1, "c-status"), "Failing")
        self.assertIn("127.0.0.1:18181", p.get_attribute(".px-table tr[data-id='1'] .c-status", "title"))
        _, checks = dredgr("GET", "health/checks")
        self.assertIn(1, next(c for c in checks if c["check"] == "proxiesFailing")["proxies"])

        # A proxy of the config file: no Edit or Delete, said where to change it; its form refuses.
        q = self.page()
        def from_file(route):
            res = route.fetch()
            route.fulfill(response=res, json=[{**x, "source": "file"} if x["id"] == 3 else x for x in res.json()])
        q.route(re.compile(r"/dredgr/v1/proxies$"), from_file)
        q.goto(self.base + "#/proxies/3")
        q.wait_for_selector(READY + " #px-detail-title:text-is('Socks4 proxy')")
        self.assertIn("Listed in dredgr's config file", q.text_content("#px-detail"))
        self.assertEqual(q.locator("#px-edit, #px-delete").count(), 0)
        q.goto(self.base + "#/proxies/edit/3")
        q.wait_for_selector(READY + " .state")
        self.assertIn("listed in dredgr's config file", q.text_content(".state"))
        self.assertEqual(q.get_attribute(".state a", "href"), "#/proxies/3")

        # Delete asks first: Cancel keeps it (the focus back on Delete); then the row goes.
        p.click(".px-table tr[data-id='3'] .row-link")
        p.wait_for_selector("#px-detail-title:text-is('Socks4 proxy')")
        self.assertIn("It has no tags", p.text_content("#px-detail .detail-status"))
        p.click("#px-delete")
        p.wait_for_selector("dialog[open]")
        self.assertIn("Delete Socks4 proxy?", p.text_content("dialog[open] h2"))
        self.assertEqual(p.text_content("dialog[open] p"), "It carries no indexer now. This cannot be undone.")
        p.click("dialog[open] button[value=cancel]")
        p.wait_for_selector("dialog[open]", state="detached")
        self.assertEqual(p.evaluate("document.activeElement.id"), "px-delete")
        self.assertEqual(ids(), [1, 2, 3, 4])
        p.click("#px-delete")
        p.click("dialog[open] button[value=yes]")
        self.until(lambda: ids() == [1, 2, 4], "the row gone")
        self.assertTrue(p.url.endswith("#/proxies"))
        self.assertEqual(p.evaluate("document.activeElement.closest('tr')?.dataset.id"), "4")
        self.assertIn("Deleted Socks4 proxy.", p.locator(".toast").last.text_content())
        self.assertEqual(dredgr("GET", "proxies/3")[0], 404)
        # Deleting one that carries says what happens to its indexers.
        p.click(".px-table tr[data-id='4'] .row-link")
        p.click("#px-delete")
        self.assertEqual(p.text_content("dialog[open] p"),
                         "The indexer it carries is no longer helped past bot checks, unless another FlareSolverr shares a tag with it. This cannot be undone.")
        p.keyboard.press("Escape")
        p.wait_for_selector("dialog[open]", state="detached")

        p.goto(self.base + "#/proxies/99")
        p.wait_for_selector("#px-detail-title:text-is('Not found')")
        self.assertEqual(self.errors, [])

    def test_proxy_form(self):
        """Add proxy (a free name, HTTP); refused in place with nothing sent: a scheme
        or a port in the host, a port out of range, a user name with ":" for HTTP, SOCKS5's user name
        without its password, a taken name; SOCKS4 has no password; the indexers the ticked tags bind
        (one an earlier proxy carries said so); dredgr's failed test, then "Save without testing" (the
        exact body, forceSave), its detail then. Editing sends nothing unchanged, then the exact PUT
        without the password (kept); leaving with changes asks. A FlareSolverr: its URL and timeout
        checked, 60 s by default."""
        self.fresh()
        p = self.page()
        sent = []
        p.on("request", lambda r: sent.append((r.method, r.url.split("/dredgr/v1/")[1], r.post_data))
             if "/dredgr/v1/proxies" in r.url and r.method in ("POST", "PUT") else None)
        p.goto(self.base + "#/proxies")
        p.wait_for_selector(READY + " .px-table tbody tr")
        p.click("#px-add")
        p.wait_for_selector(READY + " #px-save")
        self.assertTrue(p.url.endswith("#/proxies/add"))
        self.assertEqual(p.text_content("#title"), "Add proxy")
        self.assertEqual(p.get_attribute("a.nav-link[aria-current=page]", "href"), "#/proxies")
        self.assertEqual(p.input_value("#px-name"), "Proxy")
        self.assertTrue(p.is_checked("#px-kind-http"))
        self.assertEqual(p.evaluate("document.activeElement.id"), "px-host")

        # Refused in place, nothing sent.
        p.click("#px-save")
        self.assertIn("Enter the proxy's host", p.text_content("#px-host-error"))
        self.assertEqual(p.evaluate("document.activeElement.id"), "px-host")
        p.fill("#px-host", "http://proxy.lan")
        p.focus("#px-port")
        self.assertIn("Leave the scheme", p.text_content("#px-host-error"))
        p.fill("#px-host", "proxy.lan:3128")
        p.click("#px-save")
        self.assertIn("Put the port in Port", p.text_content("#px-host-error"))
        p.fill("#px-host", "127.0.0.1")
        p.fill("#px-port", "70000")
        p.click("#px-save")
        self.assertNotEqual(p.text_content("#px-port-error"), "")
        self.assertEqual(p.evaluate("document.activeElement.id"), "px-port")
        p.fill("#px-port", "9")
        p.fill("#px-user", "a:b")
        p.click("#px-save")
        self.assertIn("cannot hold “:”", p.text_content("#px-user-error"))
        p.check("#px-kind-socks5")
        p.click("#px-save")
        self.assertEqual(p.text_content("#px-user-error"), "")
        self.assertIn("SOCKS5 needs the password", p.text_content("#px-pass-error"))
        p.check("#px-kind-socks4")
        self.assertFalse(p.is_visible("#px-pass"))
        p.check("#px-kind-socks5")
        p.fill("#px-pass", "secret")
        p.fill("#px-name", "http proxy")
        p.click("#px-save")
        self.assertIn("Another proxy is called", p.text_content("#px-name-error"))
        self.assertEqual(p.evaluate("document.activeElement.id"), "px-name")
        self.assertEqual(sent, [])

        # The tags' indexers: one an earlier proxy carries, then one it would carry itself.
        binds = lambda: p.text_content(".px-binds")  # noqa: E731
        self.assertEqual(binds(), "With no tag ticked it carries no indexer.")
        p.check(".tag-pick:has-text('proxied') input")
        self.assertEqual(binds(), "It would carry none of the indexers with these tags. 13City goes through one listed before it.")
        p.check(".tag-pick:has-text('public') input")
        self.assertTrue(binds().startswith("It would carry 1 indexer: 1337x."))

        # dredgr's test fails (nothing listens on port 9): its reason, then saved untested.
        p.fill("#px-name", "Spare")
        p.click("#px-save")
        p.wait_for_selector("#px-problem:not(:empty)")
        self.assertIn("Not saved: the test failed", p.text_content("#px-problem"))
        self.assertIn("127.0.0.1:9", p.text_content("#px-problem .problem-detail"))
        self.assertNotIn("forceSave", p.text_content("#px-problem"))
        self.assertEqual(p.evaluate("document.activeElement.id"), "px-anyway")
        p.click("#px-anyway")
        p.wait_for_selector("#px-detail-title:text-is('Spare')")
        self.assertIn("Added Spare without testing it.", p.locator(".toast").last.text_content())
        self.assertEqual([(m, u) for m, u, _ in sent], [("POST", "proxies"), ("POST", "proxies?forceSave=true")])
        self.assertEqual(json.loads(sent[1][2]), {"name": "Spare", "kind": "socks5", "host": "127.0.0.1", "port": 9,
                                                  "username": "a:b", "tags": [3, 6], "password": "secret"})
        new = int(p.url.rsplit("/", 1)[1])
        got = dredgr("GET", f"proxies/{new}")[1]
        self.assertEqual((got["kind"], got["indexerIds"], got["passwordSet"]), ("socks5", [1], True))

        # Editing: unchanged sends nothing; a changed port is a PUT without the password (kept).
        sent.clear()
        p.goto(self.base + "#/proxies/edit/2")
        p.wait_for_selector(READY + " #px-save")
        self.assertEqual(p.text_content("#title"), "Edit proxy")
        self.assertTrue(p.is_checked("#px-kind-socks5"))
        self.assertEqual(p.input_value("#px-user"), "proxyuser")
        self.assertEqual(p.input_value("#px-pass"), "")
        self.assertIn("Set", p.text_content("label[for=px-pass]"))
        p.click("#px-save")
        p.wait_for_selector("#px-detail-title:text-is('Socks5 proxy')")
        self.assertIn("Nothing changed in Socks5 proxy.", p.locator(".toast").last.text_content())
        self.assertEqual(sent, [])
        p.goto(self.base + "#/proxies/edit/2")
        p.wait_for_selector(READY + " #px-save")
        p.fill("#px-port", "18185")
        p.click("a.nav-link[href='#/tags']")
        p.wait_for_selector("dialog[open]")
        self.assertIn("Discard changes?", p.text_content("dialog[open] h2"))
        p.click("dialog[open] button[value=stay]")
        p.wait_for_selector("dialog[open]", state="detached")
        self.assertTrue(p.url.endswith("#/proxies/edit/2"))
        self.assertEqual(p.input_value("#px-port"), "18185")
        p.click("#px-save")
        p.wait_for_selector("#px-anyway")
        p.click("#px-anyway")
        p.wait_for_selector("#px-detail-title:text-is('Socks5 proxy')")
        self.assertEqual(sent[-1][:2], ("PUT", "proxies/2?forceSave=true"))
        self.assertEqual(json.loads(sent[-1][2]), {"name": "Socks5 proxy", "kind": "socks5", "host": "127.0.0.1", "port": 18185,
                                                   "username": "proxyuser", "tags": [3, 5]})
        got = dredgr("GET", "proxies/2")[1]
        self.assertEqual((got["port"], got["passwordSet"]), (18185, True))

        # A FlareSolverr: its URL and timeout checked; the timeout empty is 60 s.
        sent.clear()
        p.goto(self.base + "#/proxies")
        p.wait_for_selector(READY + " #px-add-fs")
        p.click("#px-add-fs")
        p.wait_for_selector(READY + " #px-save")
        self.assertEqual(p.text_content("#title"), "Add FlareSolverr")
        self.assertEqual(p.input_value("#px-name"), "FlareSolverr (2)")
        self.assertEqual(p.locator("#px-host, [name=px-kind]").count(), 0)
        p.fill("#px-url", "ftp://127.0.0.1:8191/")
        p.fill("#px-timeout", "700")
        p.click("#px-save")
        self.assertIn("must start with http://", p.text_content("#px-url-error"))
        self.assertNotEqual(p.text_content("#px-timeout-error"), "")
        self.assertEqual(sent, [])
        p.fill("#px-url", "http://127.0.0.1:9/")
        p.fill("#px-timeout", "")
        p.click("#px-save")
        p.wait_for_selector("#px-anyway")
        p.click("#px-anyway")
        p.wait_for_selector("#px-detail-title:text-is('FlareSolverr (2)')")
        self.assertEqual(json.loads(sent[-1][2]), {"name": "FlareSolverr (2)", "kind": "flaresolverr", "url": "http://127.0.0.1:9/",
                                                   "timeoutSeconds": 60, "tags": []})
        self.assertIn("60 s to solve a challenge", p.text_content("#px-detail .fact:has(dt:text-is('Timeout')) dd"))
        self.assertEqual(self.errors, [])

    def test_tags(self):
        """The tags by label with what holds them (no Webhooks column while none
        does); the detail names the holders, linked; a held tag's Delete is off and says why; a label
        refused in place (spaces, other characters), another tag's label refused by dredgr; a rename
        re-sorts the list, the focus kept in the field; Add makes a tag and opens it, an existing
        label opens that one with nothing sent; a delete asks first (Cancel keeps it), then the row
        goes, the focus on its neighbour; Escape closes the detail; a missing id is not found."""
        self.fresh()
        p = self.page()
        sent = []
        p.on("request", lambda r: sent.append((r.method, r.url.split("/dredgr/v1/")[1], r.post_data))
             if "/dredgr/v1/tags" in r.url and r.method != "GET" else None)
        labels = lambda: p.locator(".tags-table tbody .row-link").evaluate_all("as => as.map(a => a.textContent)")  # noqa: E731
        p.goto(self.base + "#/tags")
        p.wait_for_selector(READY + " .tags-table tbody tr")
        self.assertEqual(p.get_attribute("a.nav-link[aria-current=page]", "href"), "#/tags")
        self.assertEqual(labels(), ["anime", "flare", "movies", "proxied", "public", "tv"])
        self.assertEqual(p.locator(".tags-table thead th").evaluate_all("ts => ts.map(t => t.textContent)"),
                         ["Tag", "Indexers", "Apps", "Proxies"])
        self.assertEqual(p.locator(".tags-table tr[data-id='3'] td").evaluate_all("ts => ts.map(t => t.textContent)"),
                         ["proxied", "1", "0", "2"])

        # A held tag: its holders linked, Delete off with the reason.
        p.click(".tags-table tr[data-id='3'] .c-held >> nth=0")
        p.wait_for_selector("#tag-detail-title:text-is('proxied')")
        self.assertTrue(p.url.endswith("#/tags/3"))
        self.assertEqual(p.evaluate("document.activeElement.id"), "tag-detail-title")
        part = lambda name: p.locator(f"#tag-detail .tg-part[aria-label={name}]")  # noqa: E731
        self.assertEqual(part("Indexers").locator("a").get_attribute("href"), "#/indexers/3")
        self.assertEqual(part("Proxies").locator("a").evaluate_all("as => as.map(a => [a.textContent, a.getAttribute('href')])"),
                         [["Http proxy", "#/proxies/1"], ["Socks5 proxy", "#/proxies/2"]])
        self.assertIn("No apps.", part("Apps").text_content())
        self.assertEqual(p.get_attribute("#tag-delete", "aria-disabled"), "true")
        self.assertEqual(p.text_content("#tag-delete-note"), "Used by 1 indexer, 2 proxies: take it off them first.")
        p.click("#tag-delete", force=True)  # aria-disabled: still focusable, does nothing
        self.assertEqual(p.locator("dialog[open]").count(), 0)

        # Renaming: refused in place, refused by dredgr, then saved and the list sorted again.
        self.assertEqual(p.input_value("#tag-label"), "proxied")
        p.fill("#tag-label", "via proxy")
        p.click("#tag-rename")
        self.assertIn("A tag has no spaces: via-proxy, for one.", p.text_content("#tag-label-error"))
        p.fill("#tag-label", "via_proxy")
        p.click("#tag-rename")
        self.assertIn("letters, digits and “-” only", p.text_content("#tag-label-error"))
        self.assertEqual(sent, [])
        p.fill("#tag-label", "tv")
        p.click("#tag-rename")
        p.wait_for_selector("#tag-label-error:has-text('Another tag is called tv.')")
        p.fill("#tag-label", "Behind-Proxy")
        p.click("#tag-rename")
        self.until(lambda: labels() == ["anime", "behind-proxy", "flare", "movies", "public", "tv"], "renamed and sorted")
        self.assertEqual(p.text_content("#tag-detail-title"), "behind-proxy")
        self.assertEqual(p.evaluate("document.activeElement.id"), "tag-label")
        self.assertIn("Renamed proxied to behind-proxy.", p.locator(".toast").last.text_content())
        self.assertEqual(dredgr("GET", "tags/3")[1]["label"], "behind-proxy")
        self.assertEqual(sent[-1], ("PUT", "tags/3", '{"label":"behind-proxy"}'))

        # Adding: an existing label opens it, nothing sent; a new one is made and opened.
        sent.clear()
        p.fill("#tag-new", "TV")
        p.click("#tag-add")
        p.wait_for_selector("#tag-detail-title:text-is('tv')")
        self.assertTrue(p.url.endswith("#/tags/2"))
        self.assertIn("The tag “tv” exists already.", p.locator(".toast").last.text_content())
        self.assertEqual(sent, [])
        p.fill("#tag-new", "a b")
        p.click("#tag-add")
        self.assertIn("A tag has no spaces: a-b", p.text_content("#tag-new-error"))
        p.fill("#tag-new", "spare")
        p.click("#tag-add")
        p.wait_for_selector("#tag-detail-title:text-is('spare')")
        new = int(p.url.rsplit("/", 1)[1])
        self.assertEqual(sent, [("POST", "tags", '{"label":"spare"}')])
        self.assertIn("spare", labels())
        self.assertEqual(p.get_attribute("#tag-delete", "aria-disabled"), "false")
        self.assertEqual(p.text_content("#tag-delete-note"), "Nothing uses it.")

        # Delete asks first: Cancel keeps it; then the row goes and the focus lands on its neighbour.
        p.click("#tag-delete")
        p.wait_for_selector("dialog[open]")
        self.assertIn("Delete the tag spare?", p.text_content("dialog[open] h2"))
        p.click("dialog[open] button[value=cancel]")
        p.wait_for_selector("dialog[open]", state="detached")
        self.assertEqual(p.evaluate("document.activeElement.id"), "tag-delete")
        p.click("#tag-delete")
        p.click("dialog[open] button[value=yes]")
        self.until(lambda: "spare" not in labels(), "the row gone")
        self.assertTrue(p.url.endswith("#/tags"))
        self.assertEqual(p.evaluate("document.activeElement.textContent"), "tv")
        self.assertEqual(dredgr("GET", f"tags/{new}")[0], 404)

        # Escape closes a detail, the focus back on its row; a missing id.
        p.click(".tags-table tr[data-id='5'] .row-link")
        p.wait_for_selector("#tag-detail-title:text-is('anime')")
        p.keyboard.press("Escape")
        p.wait_for_selector("#tag-detail", state="hidden")
        self.assertEqual(p.evaluate("document.activeElement.closest('tr')?.dataset.id"), "5")
        p.goto(self.base + "#/tags/99")
        p.wait_for_selector("#tag-detail-title:text-is('Not found')")
        self.assertEqual(self.errors, [])
    def test_settings_general(self):
        """Settings, General: each setting's source said (the config file's disabled, one set
        here with "Reset to default", an address in use until the next start); Save with nothing
        changed sends nothing; a value out of range or malformed is refused in place, nothing sent;
        only the changed settings are PATCHed, then shown as set here; a reset DELETEs that one and
        keeps what was typed in another row; leaving with changes asks."""
        self.fresh()
        p = self.page()
        sent = []
        p.on("request", lambda r: sent.append((r.method, r.url.split("/dredgr/v1/")[1], r.post_data))
             if "/dredgr/v1/settings" in r.url and r.method != "GET" else None)
        p.goto(self.base + "#/settings")
        p.wait_for_selector(READY + " #set-save")
        self.assertEqual(p.get_attribute("a.nav-link[aria-current=page]", "href"), "#/settings")
        self.assertEqual(p.text_content(".set-tabs [aria-current=page]"), "General")
        self.assertEqual(p.input_value("#set-deadlineSeconds"), "95")
        self.assertEqual(p.locator("#set-deadlineSeconds-reset, #set-logLevel-reset").count(), 0)  # defaults
        self.assertTrue(p.is_checked("#set-certificateValidation-disabledForLocalAddresses"))
        self.assertEqual(p.locator("#set-certificateValidation-reset").count(), 1)
        self.assertTrue(p.is_disabled("#set-listen"))
        self.assertIn("Set by the config file", p.text_content("#set-listen-source"))
        self.assertIn("set-listen-source", p.get_attribute("#set-listen", "aria-describedby"))
        self.assertEqual(p.input_value("#set-urlBase"), "/prowlarr")
        self.assertEqual(p.text_content("#set-urlBase-now"), "In use until the next start: none")
        self.assertEqual(p.locator("#set-listen-now").count(), 0)  # what is set is what is in use

        # Nothing changed: Save idle (aria-disabled, so Enter in a field still says it), nothing
        # sent. Refused in place: nothing sent, the focus on the first, how many beside Save; a change
        # clears it. A changed row is marked until saved.
        self.assertEqual(p.get_attribute("#set-save", "aria-disabled"), "true")
        p.press("#set-deadlineSeconds", "Enter")
        self.assertEqual(p.text_content("#set-said"), "Nothing changed.")
        p.fill("#set-deadlineSeconds", "0")
        p.fill("#set-urlBase", "a b")
        self.assertEqual(p.text_content("#set-said"), "")
        self.assertEqual(p.get_attribute("#set-save", "aria-disabled"), "false")
        self.assertEqual(p.locator(".set-row.changed").count(), 2)
        p.click("#set-save")
        self.assertEqual(p.text_content("#set-said"), "2 settings need fixing.")
        self.assertNotEqual(p.text_content("#set-deadlineSeconds-error"), "")
        self.assertIn("between the slashes", p.text_content("#set-urlBase-error"))
        self.assertEqual(p.evaluate("document.activeElement.id"), "set-deadlineSeconds")
        self.assertEqual(sent, [])

        # Only what changed is sent; the rows built again from dredgr's answer.
        p.fill("#set-deadlineSeconds", "95")
        p.fill("#set-urlBase", "/prowlarr")
        p.fill("#set-historyDays", "60")
        p.select_option("#set-logLevel", "debug")
        self.assertIn("every request served", p.text_content(".set-row:has(#set-logLevel) .set-control"))
        p.click("#set-save")
        p.wait_for_selector("#set-logLevel-reset")
        self.assertEqual(sent, [("PATCH", "settings", '{"logLevel":"debug","historyDays":60}')])
        self.assertEqual(p.text_content("#set-said"), "Settings saved.")
        self.assertEqual(p.evaluate("document.activeElement.id"), "set-save")
        self.assertEqual((p.locator(".set-row.changed").count(), p.get_attribute("#set-save", "aria-disabled")), (0, "true"))
        _, s = dredgr("GET", "settings")
        self.assertEqual((s["logLevel"], s["historyDays"], s["sources"]["logLevel"]), ("debug", 60, "api"))
        # One at the next start says so.
        p.fill("#set-urlBase", "/dredgr")
        p.click("#set-save")
        p.wait_for_selector("#set-said:has-text('URL base: saved.')")
        self.assertEqual(p.text_content("#set-urlBase-now"), "In use until the next start: none")
        self.assertEqual(p.text_content("#set-said"), "URL base: saved. URL base: from the next start of dredgr.")
        self.assertEqual(p.text_content("#set-urlBase-source"), "Changed from its default: empty.Reset")

        # A reset: that setting alone, a value typed in another row kept.
        sent.clear()
        p.fill("#set-deadlineSeconds", "90")
        p.click("#set-historyDays-reset")
        p.wait_for_selector("#set-historyDays-reset", state="detached")
        self.assertEqual(sent, [("DELETE", "settings/historyDays", None)])
        self.assertEqual(p.input_value("#set-deadlineSeconds"), "90")
        self.assertEqual(p.evaluate("document.activeElement.id"), "set-historyDays")
        self.assertIn("History kept: back to its default.", p.locator(".toast").last.text_content())
        _, s = dredgr("GET", "settings")
        self.assertEqual(s["sources"]["historyDays"], "default")
        self.assertEqual(p.input_value("#set-historyDays"), str(s["historyDays"]))

        # Leaving with the typed deadline asks.
        p.click("a.nav-link[href='#/tags']")
        p.wait_for_selector("dialog[open]")
        self.assertIn("Discard changes?", p.text_content("dialog[open] h2"))
        p.click("dialog[open] button[value=stay]")
        p.wait_for_selector("dialog[open]", state="detached")
        self.assertTrue(p.url.endswith("#/settings"))
        self.assertEqual(p.input_value("#set-deadlineSeconds"), "90")
        self.assertEqual(self.errors, [])

    def test_settings_global_proxy(self):
        """Settings, Global proxy: shown as set (the password only as "Set"); a failing one
        named from the health check; refused in place with nothing sent; the exact PATCH (no password
        typed: none sent); off is a DELETE, then the parts hidden; Save unchanged sends nothing."""
        self.fresh()
        p = self.page()
        sent = []
        p.on("request", lambda r: sent.append((r.method, r.url.split("/dredgr/v1/")[1], r.post_data))
             if "/dredgr/v1/settings" in r.url and r.method != "GET" else None)
        p.goto(self.base + "#/settings/proxy")
        p.wait_for_selector(READY + " #gp-save")
        self.assertEqual(p.text_content(".set-tabs [aria-current=page]"), "Global proxy")
        self.assertTrue(p.is_checked("#gp-on"))
        self.assertTrue(p.is_checked("#gp-kind-socks5"))
        self.assertEqual([p.input_value(f"#gp-{k}") for k in ("host", "port", "user", "pass", "bypass")],
                         ["127.0.0.1", "18184", "globaluser", "", "127.0.14.*, localhost"])
        self.assertIn("Set", p.text_content("label[for=gp-pass]"))
        self.assertTrue(p.is_checked("#gp-local"))
        self.assertEqual(p.text_content(".set-failing"), "")
        self.assertEqual(p.get_attribute("#gp-save", "aria-disabled"), "true")  # idle until a change
        p.press("#gp-host", "Enter")
        self.assertEqual(p.text_content("#gp-said"), "Nothing changed.")

        # Failing, as its status says (dredgr's answer on the way).
        q = self.page()
        def failing_global(route):
            res = route.fetch()
            body = res.json()
            at = "2026-11-29T10:00:00Z"
            body["globalProxy"]["status"] = {"failingSince": at, "lastFailure": at, "lastFailureReason": "connection refused (os error 111)",
                                             "lastCheck": at, "lastCheckOk": False}
            route.fulfill(response=res, json=body)
        q.route(re.compile(r"/dredgr/v1/settings$"), failing_global)
        q.goto(self.base + "#/settings/proxy")
        q.wait_for_selector(READY + " .set-failing .detail-status")
        self.assertEqual(q.text_content(".set-failing .reason"), "Connection refused (os error 111).")

        # Refused in place, nothing sent; then the exact PATCH.
        p.check("#gp-kind-http")
        p.fill("#gp-host", "http://proxy.lan")
        p.fill("#gp-user", "a:b")
        p.click("#gp-save")
        self.assertIn("Leave the scheme", p.text_content("#gp-host-error"))
        self.assertIn("cannot hold “:”", p.text_content("#gp-user-error"))
        self.assertEqual(p.text_content("#gp-said"), "2 fields need fixing.")
        self.assertEqual(p.evaluate("document.activeElement.id"), "gp-host")
        p.check("#gp-kind-socks4")
        self.assertFalse(p.is_visible("#gp-pass"))
        p.check("#gp-kind-http")
        self.assertEqual(sent, [])
        p.fill("#gp-host", "127.0.0.1")
        p.fill("#gp-port", "3128")
        p.fill("#gp-user", "globaluser")
        p.fill("#gp-bypass", " *.lan,, 10.0.0.* ")
        p.uncheck("#gp-local")
        p.click("#gp-save")
        p.wait_for_selector("#gp-port[value='3128']")
        self.assertEqual(sent, [("PATCH", "settings", json.dumps({"globalProxy": {"kind": "http", "host": "127.0.0.1", "port": 3128,
                         "username": "globaluser", "bypass": ["*.lan", "10.0.0.*"], "bypassLocal": False}}, separators=(",", ":")))])
        self.assertEqual(p.text_content("#gp-said"), "Saved: requests go through it from now on.")
        g = dredgr("GET", "settings")[1]["globalProxy"]
        self.assertEqual((g["kind"], g["port"], g["bypass"], g["bypassLocal"]), ("http", 3128, ["*.lan", "10.0.0.*"], False))

        # Off: a DELETE, the parts hidden.
        sent.clear()
        p.uncheck("#gp-on")
        self.assertFalse(p.is_visible("#gp-host"))
        p.click("#gp-save")
        self.until(lambda: p.locator("#gp-said:has-text('The global proxy is off')").count() == 1, "off")
        self.assertEqual(sent, [("DELETE", "settings/globalProxy", None)])
        self.assertFalse(p.is_checked("#gp-on"))
        self.assertFalse(p.is_visible("#gp-host"))
        self.assertIsNone(dredgr("GET", "settings")[1]["globalProxy"])
        self.assertEqual(self.errors, [])

    def test_settings_definitions(self):
        """Settings, Definitions: no source (the config file's, its row disabled, no Refresh);
        the files not offered first, the counts per view; a filter by id and the view in the URL
        without a history entry, kept over a reload; at most 100 rows; none matching said. With a
        source (dredgr's answers on the way): Refresh now, its outcome in a note and the status, the
        files read again after an install."""
        self.fresh()
        _, files = dredgr("GET", "definition-files")
        order = ["refused", "dropped", "hidden"]
        refused = [f["id"] for f in sorted((f for f in files if f["state"] != "offered"), key=lambda f: (order.index(f["state"]), f["id"]))]
        p = self.page()
        ids = lambda: p.locator(".def-table tbody .c-def > .mono:first-child").evaluate_all("cs => cs.map(c => c.textContent)")  # noqa: E731
        p.goto(self.base + "#/settings/definitions")
        p.wait_for_selector(READY + " .def-table")
        self.assertEqual(p.text_content(".set-tabs [aria-current=page]"), "Definitions")
        self.assertIn("No source", p.text_content(".set-refresh"))
        self.assertEqual(p.locator("#def-refresh").count(), 0)
        self.assertTrue(p.is_disabled("#def-definitionsUrl"))
        self.assertIn("Set by the config file", p.text_content("#def-definitionsUrl-source"))
        self.assertFalse(p.is_visible("#def-save"))
        self.assertEqual(ids(), refused)
        self.assertEqual(p.get_attribute(".segment[data-value=problems]", "aria-pressed"), "true")
        seg = lambda k: p.text_content(f".segment[data-value={k}] .seg-count")  # noqa: E731
        self.assertEqual([seg("problems"), seg("offered"), seg("all")],
                         [str(len(refused)), f"{len(files) - len(refused):,}", f"{len(files):,}"])
        # The first file not offered (the pinned definitions all load now: a hidden one).
        first = next(f for f in files if f["id"] == refused[0] and f["state"] != "offered")
        self.assertIn(first["state"].capitalize(), p.text_content(".def-table tbody tr:first-child .c-state"))
        # The folders said once, each row's path under them (whole in its title), every state counted;
        # a refusal's reason without the path, a hidden file's the one used instead.
        base = os.path.commonpath([f["file"] for f in files]) + "/"
        by = {k: sum(f["state"] == k for f in files) for k in ("refused", "dropped", "hidden", "offered")}
        self.assertEqual(p.text_content(".set-section-head p"), f"{len(files):,} files in {base}: "
                         + ", ".join(f"{n:,} {k}" for k, n in by.items() if n) + ".")
        self.assertEqual(p.text_content(".def-table tbody tr:first-child .def-file"), first["file"][len(base):])
        self.assertEqual(p.get_attribute(".def-table tbody tr:first-child .def-file", "title"), first["file"])
        self.assertNotIn(first["file"], p.text_content(".def-table tbody tr:first-child .c-why"))
        hidden = [f for f in files if f["state"] == "hidden"]
        if hidden:
            row = p.locator(".def-table tbody tr", has=p.locator(f".c-def > .mono:text-is('{hidden[0]['id']}')"))
            self.assertEqual(row.locator(".c-why").text_content(), hidden[0]["reason"][len(base):] + " is used instead.")

        # The view and the filter: in the URL, replaced; a reload keeps them.
        depth = p.evaluate("history.length")
        p.click(".segment[data-value=all]")
        self.assertEqual(p.locator(".def-table tbody tr").count(), 100)
        self.assertEqual(p.text_content(".set-section p[aria-live]"), f"Showing 100 of {len(files):,}: filter by id to find one.")
        p.fill("#def-q", "1337")
        self.until(lambda: ids() == sorted(f["id"] for f in files if "1337" in f["id"]), "filtered")
        self.assertEqual(seg("all"), str(len(ids())))  # the counts are the filter's
        self.assertEqual(hash_query(p.url), [("show", "all"), ("q", "1337")])
        self.assertEqual(p.evaluate("history.length"), depth)
        p.reload()
        p.wait_for_selector(READY + " .def-table tbody tr")
        self.assertEqual(p.input_value("#def-q"), "1337")
        self.assertEqual(p.get_attribute(".segment[data-value=all]", "aria-pressed"), "true")
        p.fill("#def-q", "no-such-site")
        self.assertEqual(p.text_content(".set-section p[aria-live]"), "No file's id holds that.")

        # With a source: Refresh now, then the files read again.
        now = "2026-11-20T12:00:00Z"
        one = {"source": "https://defs.example/package.zip", "folder": "/data/definitions/defs.example-package.zip-0a1b2c3d", "checked": now,
               "etag": None, "lastModified": None, "definitions": 580, "note": None, "next": "2026-11-21T12:00:00Z",
               "lastTry": now, "outcome": "unchanged", "written": 0, "removed": 0, "kept": 0, "blocked": 0, "failures": 0, "error": None}
        state = {"sources": [one]}
        q = self.page()
        reads = []
        q.on("request", lambda r: reads.append(r.method) if r.url.endswith("/definition-files") else None)
        q.route("**/dredgr/v1/definition-refresh", lambda r: r.fulfill(json=state if r.request.method == "GET" else
                {"sources": [{**one, "outcome": "installed", "written": 3, "removed": 1, "kept": 2}]}))
        q.goto(self.base + "#/settings/definitions")
        q.wait_for_selector(READY + " #def-refresh")
        self.assertIn("Up to date", q.text_content(".set-refresh"))
        self.assertIn("580 definitions", q.text_content(".set-facts"))
        q.click("#def-refresh")
        q.wait_for_selector(".set-refresh:has-text('Updated')")
        self.assertIn("3 definitions written, 1 removed, 2 kept for the indexers that use them.", q.text_content(".set-refresh"))
        self.assertIn("Definitions updated: 3 files written.", q.locator(".toast").last.text_content())
        self.until(lambda: len(reads) == 2, "the files read again")
        self.until(lambda: q.evaluate("document.activeElement.id") == "def-refresh", "the focus back on Refresh now")
        self.assertEqual(self.errors, [])

    def test_settings_backup(self):
        """Settings, Backups: a backup downloaded under dredgr's name, said with its size; the
        schedule saved alone, its folder as in use; a restore refuses a file that is no .zip with
        nothing sent, asks first (Cancel keeps all), a Prowlarr backup's 400 leads to Import; the
        downloaded backup restored for real: its report while dredgr starts again, then "Restored"
        once the new process answers; "Restore another" goes back to the chooser."""
        self.fresh()
        scratch = ROOT / ".scratch/gui/flows-backup"
        shutil.rmtree(scratch, ignore_errors=True)
        scratch.mkdir(parents=True)
        self.addCleanup(shutil.rmtree, scratch, True)
        p = self.page()
        sent = []
        p.on("request", lambda r: sent.append((r.method, r.url.split("/dredgr/v1/")[1]))
             if r.method in ("POST", "PATCH", "DELETE") and "/dredgr/v1/" in r.url else None)
        p.goto(self.base + "#/settings/backup")
        p.wait_for_selector(READY + " #bk-download")
        self.assertEqual(p.text_content(".set-tabs [aria-current=page]"), "Backups")

        # Download: dredgr's name for it, its size said.
        with p.expect_download() as got:
            p.click("#bk-download")
        name = got.value.suggested_filename
        self.assertRegex(name, r"^[\w.-]+\.zip$")
        backup = scratch / name
        got.value.save_as(backup)
        p.wait_for_selector("#bk-status:not(:empty)")
        self.assertTrue(p.text_content("#bk-status").startswith(f"Made {name} ("))
        self.assertEqual(backup.read_bytes()[:2], b"PK")

        # The schedule: saved alone; the folder in use.
        _, s = dredgr("GET", "settings")
        self.assertEqual(p.text_content("#bk-backupFolder-now"), f"Written to: {s['backupFolderInUse']}")
        p.fill("#bk-backupIntervalDays", "7")
        self.assertEqual(p.text_content("#bk-save"), "Save schedule")
        p.click("#bk-save")
        self.until(lambda: dredgr("GET", "settings")[1]["backupIntervalDays"] == 7, "the schedule saved")
        p.wait_for_selector("#bk-said:has-text('Every: saved.')")
        self.assertEqual(sent, [("PATCH", "settings")])

        # The restore: no .zip refused in place; asked first; a Prowlarr backup refused, Import offered.
        sent.clear()
        notes = scratch / "notes.txt"
        notes.write_text("not a backup\n")
        p.set_input_files("#bk-file", str(notes))
        p.wait_for_selector("#bk-problem:has-text('is not a .zip file')")
        self.assertEqual(p.locator("dialog[open]").count(), 0)
        p.set_input_files("#bk-file", str(ROOT / "verify/golden/prowlarr-2.7.0.5723/import/backup.zip"))
        p.wait_for_selector("dialog[open]")
        self.assertIn("Restore backup.zip?", p.text_content("dialog[open] h2"))
        p.click("dialog[open] button[value=cancel]")
        p.wait_for_selector("dialog[open]", state="detached")
        self.until(lambda: p.evaluate("document.activeElement.id") == "bk-choose", "the focus back on the chooser")
        self.assertEqual(sent, [])
        p.set_input_files("#bk-file", str(ROOT / "verify/golden/prowlarr-2.7.0.5723/import/backup.zip"))
        p.click("dialog[open] button[value=yes]")
        p.wait_for_selector("#bk-problem:has-text('is not a backup this dredgr can take')")
        self.assertEqual(p.get_attribute("#bk-problem a", "href"), "#/import")
        # dredgr's reason without what the heading says or the API route (the button is the way).
        detail = p.text_content("#bk-problem .problem-detail")
        self.assertTrue(detail[0].isupper() and "Nothing was changed" not in detail and "POST" not in detail, detail)
        self.until(lambda: p.evaluate("(r => r.top >= 0 && r.bottom <= innerHeight)(document.getElementById('bk-problem').getBoundingClientRect())"),
                   "the refusal scrolled into view")
        self.assertEqual(sent, [("POST", "restore")])

        # A backup restored for real: dredgr starts again with it. Made with the URL base the import
        # set (pending: not in use) taken off; the first one still holds it. The schedule changed
        # after it was made shows the backup's once dredgr is back.
        self.assertEqual(dredgr("DELETE", "settings/urlBase")[0], 200)
        with p.expect_download() as got:
            p.click("#bk-download")
        plain = scratch / ("plain-" + got.value.suggested_filename)
        got.value.save_as(plain)
        self.assertEqual(dredgr("PATCH", "settings", {"backupIntervalDays": 9})[0], 200)
        p.reload()
        p.wait_for_selector(READY + " #bk-backupIntervalDays[value='9']")
        _, before = dredgr("GET", "system/status")
        p.set_input_files("#bk-file", str(plain))
        p.click("dialog[open] button[value=yes]")
        p.wait_for_selector("#bk-report:has-text('Restored')", timeout=30_000)
        fact = lambda dt: p.text_content(f".set-facts .fact:has(dt:text-is('{dt}')) dd")  # noqa: E731
        self.assertEqual(fact("Brings"), "11 indexers, 3 apps, 6 tags, 4 proxies")
        self.assertEqual(fact("Download links"), "The links the apps hold keep working.")
        self.assertIn("dredgr runs with the restored backup.", p.locator(".toast").last.text_content())
        self.assertEqual(p.get_attribute("#bk-report ~ .problem-ways a", "href"), "#/indexers")
        _, after = dredgr("GET", "system/status")
        self.assertNotEqual(after["startTime"], before["startTime"])
        self.assertEqual(dredgr("GET", "settings")[1]["backupIntervalDays"], 7)  # as the backup held it
        p.wait_for_selector("#bk-backupIntervalDays[value='7']")
        p.click("#bk-again")
        p.wait_for_selector("#bk-choose")
        self.assertEqual(p.evaluate("document.activeElement.id"), "bk-choose")

        # The first backup holds the URL base /prowlarr: dredgr comes back under it, not at this
        # address; said at once, not after two minutes of waiting.
        p.set_input_files("#bk-file", str(backup))
        p.click("dialog[open] button[value=yes]")
        p.wait_for_selector("#bk-report:has-text('Restored, at another address')", timeout=30_000)
        self.assertIn("URL base", p.text_content("#bk-report"))
        # Linked where it answers now (the report's urlBase).
        self.assertTrue(p.locator("#bk-report a[href$='/prowlarr/']").count() == 1, p.inner_html("#bk-report"))
        self.assertEqual(p.locator("#bk-again").count(), 0)
        self.assertEqual(self.errors, [])

    def test_backups_folder(self):
        """The backups' folder: the schedule's status; "Back up to the folder" makes one into
        the folder (listed with its name and size, said in a toast, the focus kept on the button);
        its delete asked first (Cancel keeps it), then gone from the folder and the list."""
        self.fresh()
        p = self.page()
        sent = []
        p.on("request", lambda r: sent.append((r.method, r.url.split("/dredgr/v1/")[1]))
             if r.method in ("POST", "DELETE") and "/dredgr/v1/" in r.url else None)
        p.goto(self.base + "#/settings/backup")
        p.wait_for_selector(READY + " #bk-make")
        self.assertIn("None in the folder yet.", p.text_content("section[aria-labelledby=bk-made-title]"))
        p.click("#bk-make")
        p.wait_for_selector(".bk-list tbody tr")
        _, listed = dredgr("GET", "backups")
        self.assertEqual(len(listed), 1)
        name = listed[0]["name"]
        self.assertEqual(p.text_content(".bk-list tbody td:nth-child(2)"), name)
        self.assertIn("Backup made.", p.locator(".toast").last.text_content())
        self.until(lambda: p.evaluate("document.activeElement.id") == "bk-make", "the focus kept on the button")
        self.assertIn("Newest made", p.text_content("section[aria-label=Schedule]"))
        p.click(f"button[data-k='delete:{name}']")
        p.wait_for_selector("dialog[open]")
        self.assertEqual(p.text_content("dialog[open] h2"), f"Delete \u201c{name}\u201d?")
        p.click("dialog[open] button[value=cancel]")
        p.wait_for_selector("dialog[open]", state="detached")
        self.assertEqual(sent, [("POST", "backups")])
        p.click(f"button[data-k='delete:{name}']")
        p.click("dialog[open] button[value=yes]")
        p.wait_for_selector("section[aria-labelledby=bk-made-title]:has-text('None in the folder yet.')")
        self.assertEqual(sent, [("POST", "backups"), ("DELETE", f"backups/{name}")])
        self.assertEqual(dredgr("GET", "backups")[1], [])
        self.assertEqual(self.errors, [])

    def test_webhooks(self):
        """Settings, Webhooks: the list (events in words) and a row's detail (its facts; Escape
        closes it, the focus back on its row); a test refused by the receiver, then taken; the form:
        a free name, health events by default, warnings off without them, a URL refused in place
        (none, another scheme, a user name in it) with nothing sent, dredgr's failed test then "Save
        without testing" (the exact body, forceSave); editing sends nothing unchanged, then the exact
        PUT without the password; a delete asks first, then the row goes, the focus on its neighbour."""
        self.fresh()
        p = self.page()
        sent = []
        p.on("request", lambda r: sent.append((r.method, r.url.split("/dredgr/v1/")[1], r.post_data))
             if "/dredgr/v1/webhooks" in r.url and r.method in ("POST", "PUT", "DELETE") and not r.url.endswith("/test") else None)
        ids = lambda: p.locator(".wh-table tbody tr").evaluate_all("rs => rs.map(r => Number(r.dataset.id))")  # noqa: E731
        p.goto(self.base + "#/settings/webhooks")
        p.wait_for_selector(READY + " .wh-table tbody tr")
        self.assertEqual(p.text_content(".set-tabs [aria-current=page]"), "Webhooks")
        self.assertEqual(p.text_content(".wh-table tr[data-id='1'] .c-events"), "Grabs")
        self.assertEqual(p.text_content(".wh-table tr[data-id='1'] .c-status"), "Not checked")
        p.click(".wh-table tr[data-id='1'] .c-events")
        p.wait_for_selector("#wh-detail-title:text-is('Webhook')")
        self.assertTrue(p.url.endswith("#/settings/webhooks/1"))
        self.assertEqual(p.evaluate("document.activeElement.id"), "wh-detail-title")
        fact = lambda dt: p.text_content(f"#wh-detail .fact:has(dt:text-is('{dt}')) dd")  # noqa: E731
        self.assertEqual([fact(k) for k in ("Method", "Events", "Sign-in", "Tags")], ["POST", "Grabs", "None", "None: every grab"])

        # A test the receiver refuses (no such site on the mock), then one it takes.
        p.click("#wh-test")
        p.wait_for_selector("#wh-detail .detail-status .status.warn:has-text('Failing')")  # amber, as elsewhere (P6c2)
        self.assertIn("answered 404", p.text_content("#wh-detail .detail-status .reason"))
        mock_site("webhook", {})
        p.click("#wh-test")
        p.wait_for_selector("#wh-detail .detail-status:has-text('Works')")
        self.assertEqual(p.text_content(".wh-table tr[data-id='1'] .c-status"), "Works")
        p.keyboard.press("Escape")
        p.wait_for_selector("#wh-detail", state="hidden")
        self.assertEqual(p.evaluate("document.activeElement.closest('tr')?.dataset.id"), "1")

        # The form: refused in place, nothing sent; dredgr's failed test; saved untested.
        p.click("#wh-add")
        p.wait_for_selector(READY + " #wh-save")
        self.assertTrue(p.url.endswith("#/settings/webhooks/add"))
        self.assertEqual(p.input_value("#wh-name"), "Webhook (2)")
        self.assertEqual([p.is_checked(f"#wh-{k}") for k in ("onHealthIssue", "onHealthRestored", "includeHealthWarnings", "onGrab")],
                         [True, True, False, False])
        self.assertTrue(p.is_checked("#wh-method-POST"))
        p.click("#wh-save")
        self.assertIn("Enter where to send the events.", p.text_content("#wh-url-error"))
        self.assertEqual(p.evaluate("document.activeElement.id"), "wh-url")
        p.fill("#wh-url", "ftp://127.0.0.1/hook")
        p.click("#wh-save")
        self.assertIn("http:// or https://", p.text_content("#wh-url-error"))
        p.fill("#wh-url", "http://me:pw@127.0.0.1:9/hook")
        p.click("#wh-save")
        self.assertIn("Give the user name and password below", p.text_content("#wh-url-error"))
        p.uncheck("#wh-onHealthIssue")
        p.uncheck("#wh-onHealthRestored")
        self.assertTrue(p.is_disabled("#wh-includeHealthWarnings"))
        p.check("#wh-onGrab")
        p.check("#wh-method-PUT")
        self.assertEqual(sent, [])
        p.fill("#wh-url", "http://127.0.0.1:9/hook")
        p.fill("#wh-user", "me")
        p.fill("#wh-pass", "pw")
        p.click("#wh-save")
        p.wait_for_selector("#wh-anyway")
        self.assertIn("Not saved: the test failed", p.text_content("#wh-problem"))
        self.assertNotIn("forceSave", p.text_content("#wh-problem"))
        p.click("#wh-anyway")
        p.wait_for_selector("#wh-detail-title:text-is('Webhook (2)')")
        self.assertEqual([x[:2] for x in sent], [("POST", "webhooks"), ("POST", "webhooks?forceSave=true")])
        self.assertEqual(json.loads(sent[1][2]), {"name": "Webhook (2)", "url": "http://127.0.0.1:9/hook", "method": "PUT", "username": "me",
                         "tags": [], "onHealthIssue": False, "onHealthRestored": False, "includeHealthWarnings": False, "onGrab": True, "password": "pw"})
        new = int(p.url.rsplit("/", 1)[1])
        self.assertEqual(fact("Sign-in"), "me · Basic")

        # Editing: unchanged sends nothing; a change is the exact PUT, the password kept (not sent).
        sent.clear()
        p.goto(self.base + "#/settings/webhooks/edit/1")
        p.wait_for_selector(READY + " #wh-save")
        p.click("#wh-save")
        p.wait_for_selector("#wh-detail-title:text-is('Webhook')")
        self.assertIn("Nothing changed in Webhook.", p.locator(".toast").last.text_content())
        self.assertEqual(sent, [])
        p.click("#wh-edit")
        p.wait_for_selector(READY + " #wh-save")
        p.check("#wh-onHealthIssue")
        p.check(".tag-pick:has-text('tv') input")
        p.click("#wh-save")
        p.wait_for_selector("#wh-detail-title:text-is('Webhook')")
        self.assertEqual(sent[-1][:2], ("PUT", "webhooks/1"))
        self.assertEqual(json.loads(sent[-1][2]), {"name": "Webhook", "url": "http://127.0.0.1:18100/site/webhook/", "method": "POST", "username": "",
                         "tags": [2], "onHealthIssue": True, "onHealthRestored": False, "includeHealthWarnings": False, "onGrab": True})
        self.assertEqual(fact("Events"), "Issues, Grabs")

        # Delete asks first, then the row goes; the focus on its neighbour.
        p.goto(self.base + f"#/settings/webhooks/{new}")
        p.wait_for_selector(f"#wh-detail-title:text-is('Webhook (2)')")
        p.click("#wh-delete")
        p.wait_for_selector("dialog[open]")
        self.assertIn("(grabs)", p.text_content("dialog[open] p"))
        p.click("dialog[open] button[value=yes]")
        self.until(lambda: ids() == [1], "the row gone")
        self.assertEqual(p.evaluate("document.activeElement.closest('tr')?.dataset.id"), "1")
        self.assertEqual(dredgr("GET", f"webhooks/{new}")[0], 404)
        self.assertEqual(self.errors, [])

if __name__ == "__main__":
    os.environ.setdefault("PLAYWRIGHT_BROWSERS_PATH", str(pathlib.Path.home() / "tools/pw-browsers"))
    unittest.main(verbosity=1)
