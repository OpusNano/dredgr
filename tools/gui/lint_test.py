"""Proof of tools/gui/lint.py (U-7): a clean GUI passes, each planted fault is found once."""

import pathlib
import re
import shutil
import sys
import tempfile
import unittest

sys.dont_write_bytecode = True
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import lint  # noqa: E402

ROOT = pathlib.Path(__file__).resolve().parents[2]
OPS = lint.operations()


class Lint(unittest.TestCase):
    def setUp(self):
        self.tmp = pathlib.Path(tempfile.mkdtemp(dir=ROOT / ".scratch/gui/tmp" if (ROOT / ".scratch/gui/tmp").is_dir() else None))
        self.gui = self.tmp / "gui"
        shutil.copytree(ROOT / "gui", self.gui)

    def tearDown(self):
        shutil.rmtree(self.tmp)

    def found(self):
        return lint.lint(self.gui, OPS)

    def plant(self, file, text):
        """Appends `text` to the copy's `file`, starting from the GUI's own."""
        (self.gui / file).write_text((ROOT / "gui" / file).read_text() + text)

    def test_clean(self):
        self.assertEqual(self.found(), [])

    def test_js_faults(self):
        for code, want in [
            ("el.innerHTML = name;", "innerHTML"),
            ("el.outerHTML = x;", "innerHTML"),
            ("el.insertAdjacentHTML('beforeend', x);", "insertAdjacentHTML"),
            ("document.write(x);", "document.write"),
            ("eval(x);", "eval"),
            ("new Function('a', x);", "new Function"),
            ("el.setAttribute('style', 'color: red');", "style or event attribute"),
            ("el.setAttribute(\"onclick\", x);", "style or event attribute"),
            ("setTimeout('go()', 5);", "timer given a string"),
            ("new DOMParser().parseFromString(x, 'text/html');", "HTML parsed"),
            ("api(\"indexers/3/nothing\");", "GET /indexers/3/nothing is not in openapi.json"),
            ("api('system/status', {method: \"DELETE\"});", "DELETE /system/status is not in openapi.json"),
        ]:
            with self.subTest(code=code):
                self.plant("main.js", "\n" + code + "\n")
                f = self.found()
                self.assertEqual(len(f), 1, f)
                self.assertIn(want, f[0])

    def test_comments_and_documented_calls_pass(self):
        self.plant("main.js", "\n// el.innerHTML = x\n/* eval(x) */\napi(\"indexers/7\", {method: \"PUT\", body: x});\n")
        self.assertEqual(self.found(), [])

    def test_html_faults(self):
        for code in ["<script>alert(1)</script>", "<style>p{}</style>", "<p style=\"color:red\">x</p>",
                     "<button onclick=\"x()\">x</button>"]:
            with self.subTest(code=code):
                self.plant("index.html", code)
                self.assertEqual(len(self.found()), 1, code)

    def test_preload_map_follows_screens(self):
        theme = (ROOT / "gui/theme.js").read_text()
        for planted in (theme.replace('import: "import", ', ""), theme.replace('system: "system"', 'system: "indexers"'),
                        theme.replace('"": "indexers"', '"": "system"')):
            (self.gui / "theme.js").write_text(planted)
            self.assertEqual(len(self.found()), 1, planted)
        (self.gui / "theme.js").write_text(theme)
        self.plant("main.js", '\nconst X = [{route: "nowhere", label: "Nowhere", load: () => import("./screens/nowhere.js")}];\n')
        self.assertEqual(len(self.found()), 1)

    def test_dark_blocks_in_step(self):
        p = self.gui / "tokens.css"
        css = p.read_text()
        # The pinned dark block's value (the last one), whatever the theme holds now, changed by one.
        m = list(re.finditer(r"--danger: #([0-9a-f]{6});", css))[-1]
        other = "%06x" % (int(m.group(1), 16) ^ 1)
        p.write_text(css[:m.start(1)] + other + css[m.end(1):])
        f = self.found()
        self.assertEqual(len(f), 1, f)
        self.assertIn("--danger", f[0])


if __name__ == "__main__":
    unittest.main(verbosity=1)
