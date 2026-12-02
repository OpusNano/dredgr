"""The GUI's data scenarios (docs/GUI.md, G0c, U-4): dredgr (debug) and dredgr-mock started in a rig
namespace, the scenario's data filled through dredgr's public API only, kept in .rig/gui/<scenario>/
(another namespace than `gui`: .rig/gui/<ns>-<scenario>/).
Python standard library only; started by tools/gui/fixture.sh, which builds the binaries first.

    RIG_NS=gui rig/in.sh python3 -I tools/gui/fixture.py up <scenario> [--dredgr-port 9696] [--mock-port 18100]
    RIG_NS=gui rig/in.sh python3 -I tools/gui/fixture.py down | status
    RIG_NS=gui rig/in.sh python3 -I tools/gui/fixture.py sse

Scenarios (each starts from an empty data folder):
- empty: nothing configured.
- imported: the recorded Prowlarr backup (verify/golden/prowlarr-2.7.0.5723/import/backup.zip)
  through `POST /import`: 11 indexers, 3 apps, 6 tags, 3 sync profiles, 4 proxies. Its Generic
  feeds answer from the mock (the "Failing feed" not, as recorded); its definition sites get the
  mock's 404 and its native ones (FileList, PassThePopcorn) no route: those fail when used.
- stress: 500 indexers (Torznab and Newznab on the mock; long, CJK, RTL and mixed-direction names;
  some switched off, priorities and tags spread, ten on a failing site), about 10k history rows
  from searches through `GET /search` as Sonarr, Radarr and a caller without a user agent.
- apps: `imported`, and a real Sonarr (vendor/sonarr, rig/pins.env's version) in the namespace on
  8989: the backup's Sonarr app pointed at it with its key, tested and synced (its entries made);
  Radarr tested while nothing listens at its address (failing); Lidarr's sync level off.
- failing: healthy feeds of different delays (quick, steady, slow), sites in back-off (500, 429
  with Retry-After, a hang cut by the request timeout, garbage), a captcha waiting
  (rig/defs/dredgrbenchcaptcha.yml: the answer is ACC7Q), an indexer behind a proxy that refuses
  connections, Sonarr down.
- showcase: the README's screenshots (D-478): twelve indexers named after real ones (public,
  private and Usenet; one switched off), tags and priorities as a user sets them, all searched
  once; every site answers a search with its own fixed releases of the open movie Sintel (2010,
  CC BY), so a search for it reads like a real one. Not used by the GUI's checks.
`sse` proves, from dredgr as the GUI reads it, that a streaming search's `indexer`
events arrive as each indexer answers: on `failing`, the quick feed's event before the slow one's.

The API key is fixed and not a secret (the mock's sites have nothing): FIXTURE_KEY, printed by
`up` and `status`. Refuses to run outside a rig namespace.
"""

import argparse
import http.client
import html
import json
import os
import pathlib
import re
import shutil
import signal
import subprocess
import sys
import time
import urllib.parse

ROOT = pathlib.Path(__file__).resolve().parents[2]
STATE = ROOT / ".rig" / "gui"
# Each namespace runs its own dredgr and mock (the preview's apart from the loop's, U-2): state of
# `gui` in .rig/gui/<scenario>/ and run.json, of another in .rig/gui/<ns>-<scenario>/ and run-<ns>.json.
NS = os.environ.get("RIG_NS") or "gui"
PREFIX = "" if NS == "gui" else f"{NS}-"
RUN = STATE / f"run{'' if NS == 'gui' else '-' + NS}.json"
FIXTURE_KEY = "guifixture0000000000000000000000"
BACKUP = ROOT / "verify/golden/prowlarr-2.7.0.5723/import/backup.zip"
DEFS = ROOT / "vendor/indexers/definitions"
SCENARIOS = ("empty", "imported", "stress", "failing", "apps", "login", "showcase")
# The login of `login` (not a secret): the GUI's sign-in under the method forms (V11-b3).
FIXTURE_USER, FIXTURE_PASSWORD = "fixture", "guifixture-password"
STRESS_INDEXERS = 500
STRESS_HISTORY = 10_000
# The real Sonarr of `apps`: its key is set in its config.xml before its first start (not a secret).
SONARR_KEY = "guisonarr0000000000000000000000a"
SONARR_PORT = 8989
# A port nothing in the namespace listens on: the failing proxy and Sonarr point there.
DEAD_PORT = 18999


def die(msg):
    sys.exit(f"fixture: {msg}")


class Http:
    """One host's HTTP client: JSON in and out, the API key as a header."""

    def __init__(self, port, key=None, host="127.0.0.1"):
        self.host, self.port, self.key = host, port, key

    def call(self, method, path, body=None, ctype="application/json", headers=None, timeout=120):
        c = http.client.HTTPConnection(self.host, self.port, timeout=timeout)
        h = dict(headers or {})
        if self.key:
            h["X-Api-Key"] = self.key
        if body is not None:
            if not isinstance(body, bytes):
                body = json.dumps(body).encode()
            h["Content-Type"] = ctype
        try:
            c.request(method, path, body=body, headers=h)
            r = c.getresponse()
            data = r.read()
        finally:
            c.close()
        try:
            parsed = json.loads(data) if data else None
        except ValueError:
            parsed = data.decode("utf-8", "replace")
        return r.status, parsed

    def ok(self, method, path, body=None, want=(200, 201), **kw):
        status, answer = self.call(method, path, body, **kw)
        if status not in want:
            die(f"{method} {path}: {status} {str(answer)[:600]}")
        return answer


# ---- processes -------------------------------------------------------------------------------

def alive(pid, name):
    """Whether pid runs the binary `name` (a reused pid is not ours)."""
    try:
        return name in pathlib.Path(f"/proc/{pid}/cmdline").read_bytes().split(b"\0")[0].decode()
    except OSError:
        return False


def running():
    try:
        run = json.loads(RUN.read_text())
    except (OSError, ValueError):
        return None
    run["up"] = {n: alive(p, n) for n, p in run["pids"].items()}
    return run


def stop():
    run = running()
    if not run:
        return
    for name, pid in run["pids"].items():
        if run["up"][name]:
            os.kill(pid, signal.SIGTERM)
    deadline = time.monotonic() + 10
    for name, pid in run["pids"].items():
        while alive(pid, name) and time.monotonic() < deadline:
            time.sleep(0.05)
        if alive(pid, name):
            os.kill(pid, signal.SIGKILL)
    RUN.unlink()


def start(cmd, log, env=None):
    """The started process (its Popen: whether it exited is asked of it, not of /proc, whose cmdline
    can read empty or the parent's while the exec is still under way on a busy machine)."""
    with open(log, "ab") as f:
        return subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=f, stderr=subprocess.STDOUT,
                                env=env, start_new_session=True, cwd=ROOT)


def wait_ready(client, path, what, proc, log, limit=60):
    deadline = time.monotonic() + limit
    while time.monotonic() < deadline:
        if proc.poll() is not None:
            die(f"{what} exited at start; its log ({log}):\n{log.read_text()[-2000:]}")
        try:
            if client.call("GET", path, timeout=2)[0] == 200:
                return
        except OSError:
            pass
        time.sleep(0.05)
    die(f"{what} not ready within {limit} s ({log})")


def bring_up(scenario, dredgr_port, mock_port):
    for b in ("target/debug/dredgr", "target/release/dredgr-mock"):
        if not (ROOT / b).is_file():
            die(f"{b} missing: tools/gui/fixture.sh builds it")
    stop()
    data = STATE / (PREFIX + scenario)
    shutil.rmtree(data, ignore_errors=True)
    data.mkdir(parents=True)
    mock_log, dredgr_log = data / "mock.log", data / "dredgr.log"
    # Every address of the namespace's loopback (as the rig's mock): each indexer has a host of its
    # own, since dredgr spaces requests per host (2 s, as Prowlarr) and queues the rest.
    mock_proc = start([str(ROOT / "target/release/dredgr-mock"), "--listen", f"0.0.0.0:{mock_port}"], mock_log)
    mock = Http(mock_port)
    wait_ready(mock, "/__mock/health", "dredgr-mock", mock_proc, mock_log)
    folders = [str(DEFS / "v12"), str(DEFS / "v11")]
    if scenario == "failing":
        folders.insert(0, str(ROOT / "rig/defs"))  # the captcha site's definition
    for f in folders:
        if not pathlib.Path(f).is_dir():
            die(f"{f} missing: rig/fetch.sh fetches the definitions")
    config = {"listen": f"127.0.0.1:{dredgr_port}", "data_dir": str(data / "data"), "definitions_url": "",
              "definitions": folders}
    (data / "config.json").write_text(json.dumps(config, indent=1) + "\n")
    env = dict(os.environ, DREDGR_API_KEY=FIXTURE_KEY)
    dredgr_proc = start([str(ROOT / "target/debug/dredgr"), "--config", str(data / "config.json")], dredgr_log, env)
    RUN.write_text(json.dumps({"scenario": scenario, "dredgrPort": dredgr_port, "mockPort": mock_port,
                               "pids": {"dredgr": dredgr_proc.pid, "dredgr-mock": mock_proc.pid}}) + "\n")
    api = Http(dredgr_port, FIXTURE_KEY)
    if scenario == "apps":
        sonarr_proc, sonarr_log = start_sonarr(data / "sonarr")
        run = json.loads(RUN.read_text())
        run["pids"]["Sonarr"] = sonarr_proc.pid
        RUN.write_text(json.dumps(run) + "\n")
        wait_ready(Http(SONARR_PORT), "/ping", "Sonarr", sonarr_proc, sonarr_log, limit=120)
    wait_ready(api, "/dredgr/v1/health", "dredgr", dredgr_proc, dredgr_log)
    return api, mock


def start_sonarr(data):
    """Sonarr from vendor/ (rig/fetch.sh sonarr) with a fresh data folder whose config.xml sets its
    key, address and no authentication for local addresses."""
    version = next(l.split("=", 1)[1].strip() for l in (ROOT / "rig/pins.env").read_text().splitlines()
                   if l.startswith("SONARR_VERSION="))
    binary = ROOT / f"vendor/sonarr/{version}/Sonarr/Sonarr"
    if not binary.is_file():
        die(f"{binary} missing: rig/fetch.sh sonarr")
    data.mkdir(parents=True)
    (data / "config.xml").write_text(
        f"<Config>\n  <BindAddress>127.0.0.1</BindAddress>\n  <Port>{SONARR_PORT}</Port>\n"
        f"  <ApiKey>{SONARR_KEY}</ApiKey>\n  <AuthenticationMethod>External</AuthenticationMethod>\n"
        "  <AuthenticationRequired>DisabledForLocalAddresses</AuthenticationRequired>\n"
        "  <AnalyticsEnabled>False</AnalyticsEnabled>\n  <UpdateMechanism>External</UpdateMechanism>\n"
        "  <LogLevel>info</LogLevel>\n</Config>\n")
    log = data.parent / "sonarr.log"
    # No ICU in the rig: .NET's invariant culture (the app's own text is English anyway).
    env = dict(os.environ, DOTNET_SYSTEM_GLOBALIZATION_INVARIANT="1")
    return start([str(binary), "-nobrowser", f"-data={data}"], log, env), log


# ---- scenario helpers ------------------------------------------------------------------------

V1 = "/dredgr/v1"


def host(n):
    """The n-th indexer's own loopback address (1 to 62500): 127.1.0.1, 127.1.0.2, ..."""
    return f"127.1.{(n - 1) // 250}.{(n - 1) % 250 + 1}"


def site(mock, name, **cfg):
    """Sets the mock site `name` (a Torznab feed unless `kind` says otherwise); returns a function
    giving its URL at the n-th indexer's own host."""
    mock.ok("PUT", f"/__mock/sites/{name}", {"kind": "xml", "total": 10, **cfg}, want=(200,))
    return lambda n: f"http://{host(n)}:{mock.port}/site/{name}/"


def tag(api, label):
    return api.ok("POST", f"{V1}/tags", {"label": label})["id"]


# Saved without the test an enabled indexer gets first (D-282): the failing sites are meant to fail,
# the captcha site's test meets its captcha, and 500 tests would only slow the fill.
def indexer(api, name, kind, url, **extra):
    return api.ok("POST", f"{V1}/indexers?forceSave=true", {"name": name, "kind": kind, "baseUrl": url, **extra})["id"]


def search(api, ids=None, query=None, agent=None):
    q = {}
    if query:
        q["query"] = query
    if ids:
        q["indexerIds"] = ",".join(map(str, ids))
    headers = {"Accept": "application/json"}
    if agent:
        headers["User-Agent"] = agent
    return api.ok("GET", f"{V1}/search?{urllib.parse.urlencode(q)}", headers=headers, want=(200,))["indexers"]


# ---- scenarios -------------------------------------------------------------------------------

def fill_imported(api, mock, scenario="imported"):
    # The recording's Generic feeds sit at the mock's port on 127.0.14.x (compare_backup.rs): served
    # here as plain feeds, except syncmovies ("Failing feed"), unset there too.
    for name in ("synctv", "syncnzb", "syncall", "syncoff"):
        site(mock, name, latency_ms=80)
    report = api.ok("POST", f"{V1}/import", BACKUP.read_bytes(), ctype="application/zip")
    (STATE / (PREFIX + scenario) / "import-report.json").write_text(json.dumps(report, indent=1, ensure_ascii=False) + "\n")
    return {"indexers": len(api.ok("GET", f"{V1}/indexers")), "apps": len(api.ok("GET", f"{V1}/apps")),
            "notes": len(report.get("notes") or [])}


def fill_apps(api, mock):
    out = fill_imported(api, mock, "apps")  # the report in apps' own folder
    apps = {a["name"]: a for a in api.ok("GET", f"{V1}/apps")}
    # Sonarr pointed at the real one with its key: the save tests it first (refused if it fails).
    sonarr = apps["Sonarr"]
    body = {k: v for k, v in sonarr.items() if k not in ("id", "status")}
    api.ok("PUT", f"{V1}/apps/{sonarr['id']}", {**body, "baseUrl": f"http://127.0.0.1:{SONARR_PORT}", "apiKey": SONARR_KEY})
    report = api.ok("POST", f"{V1}/apps/{sonarr['id']}/sync", want=(200,))
    entries = Http(SONARR_PORT, None).call("GET", "/api/v3/indexer", headers={"X-Api-Key": SONARR_KEY})[1]
    if not isinstance(entries, list) or not entries:
        die(f"Sonarr holds no entry after the sync: {str(entries)[:300]} (report {report})")
    out["sonarrEntries"] = sorted(e["name"] for e in entries)
    # Radarr: nothing listens at its address; its test fails (no back-off in dredgr's first 15 minutes).
    out["radarrTest"] = api.ok("POST", f"{V1}/apps/{apps['Radarr']['id']}/test", want=(200,))["ok"]
    return out


# Names that test what a list must survive: length, scripts, direction. Each gets a number to stay unique.
NAME_STEMS = [
    "{n:03} Torznab Feed",
    "Alpha Tracker {n:03}",
    "An indexer with a rather long name that will not fit in a narrow column, number {n:03}",
    "動画トラッカー {n:03}",
    "中文字幕种子站 {n:03}",
    "한국 트래커 {n:03}",
    "מאגר טורנטים {n:03}",
    "متتبع التورنت {n:03}",
    "Mixed עברית and English {n:03}",
    "Ünïcödé Ñame {n:03}",
]


def fill_stress(api, mock):
    sites = [site(mock, f"s{i:02}", latency_ms=20 * i, jitter_ms=40, total=5 + i) for i in range(20)]
    bad = site(mock, "broken", status=500)
    nzb = [site(mock, f"n{i}", latency_ms=50 * i, total=8) for i in range(3)]
    tags = [tag(api, t) for t in ("tv", "movies", "anime", "private", "4k", "public")]
    ids = []
    for n in range(1, STRESS_INDEXERS + 1):
        name = NAME_STEMS[n % len(NAME_STEMS)].format(n=n)
        extra = {"priority": 1 + (n * 7) % 50, "enable": n % 9 != 0,
                 "tags": [tags[n % 6]] + ([tags[(n // 6) % 6]] if n % 4 == 0 else [])}
        if n % 15 == 0:
            ids.append(indexer(api, name, "newznab", nzb[n % 3](n), **extra))
        else:
            url = bad if n % 50 == 7 else sites[n % 20]
            ids.append(indexer(api, name, "torznab", url(n), **extra))
    rows, k = 0, 0
    agents = ("Sonarr/4.0.15.2941", "Radarr/5.26.2.10099", None)
    while rows < STRESS_HISTORY:
        k += 1
        parts = search(api, query=f"stress query {k}", agent=agents[k % 3])
        rows += sum(p["status"] in ("ok", "failed", "timedOut") for p in parts)
    return {"indexers": len(ids), "searches": k, "historyRows": rows}


def fill_failing(api, mock):
    out = {}
    out["quick"] = indexer(api, "Quick feed", "torznab", site(mock, "quick", latency_ms=50)(1))
    out["steady"] = indexer(api, "Steady feed", "torznab", site(mock, "steady", latency_ms=600)(2))
    out["slow"] = indexer(api, "Slow feed", "torznab", site(mock, "slow", latency_ms=2500)(3))
    out["error500"] = indexer(api, "Server error site", "torznab", site(mock, "err500", status=500)(4))
    out["ratelimited"] = indexer(api, "Rate limited site", "torznab",
                                 site(mock, "ratelimit", status=429, retry_after_s=7200)(5))
    out["hang"] = indexer(api, "Hanging site", "torznab", site(mock, "hang", fault="hang")(6), requestTimeoutSeconds=3)
    out["garbage"] = indexer(api, "Garbage answers", "torznab", site(mock, "garbage", fault="garbage")(7))
    # Behind a proxy that refuses connections: the proxy binds by tag.
    via = tag(api, "via-proxy")
    api.ok("POST", f"{V1}/proxies?forceSave=true",
           {"name": "Dead proxy", "kind": "http", "host": "127.0.0.1", "port": DEAD_PORT, "tags": [via]})
    out["proxied"] = indexer(api, "Behind a dead proxy", "torznab", site(mock, "proxied")(8), tags=[via])
    # The captcha site (rig/defs/dredgrbenchcaptcha.yml at its link: /site/benchcaptcha/).
    mock.ok("PUT", "/__mock/sites/benchcaptcha", captcha_site(), want=(200,))
    out["captcha"] = api.ok("POST", f"{V1}/indexers?forceSave=true", {
        "name": "Captcha site", "kind": "definition", "definition": "dredgrbenchcaptcha",
        "settings": [{"name": "username", "value": "gui"}, {"name": "password", "value": "fixture"}]})["id"]
    # Sonarr down: saved without its test, then a sync asked for (fails, the app goes into back-off).
    app = api.ok("POST", f"{V1}/apps?forceSave=true", {"name": "Sonarr", "kind": "sonarr",
                 "baseUrl": f"http://127.0.0.1:{DEAD_PORT}", "apiKey": "0" * 32})["id"]
    api.call("POST", f"{V1}/apps/{app}/sync")
    # One search over every indexer: the failing ones fail and go into back-off.
    parts = search(api, query="failing scenario")
    out["search"] = {p["name"]: p["status"] for p in parts}
    # The apps' entries in the history (screen 8, G8a): through the quick feed, as Sonarr and Radarr
    # ask it: an RSS sync, a TV search, a page past the feed's end (nothing found: the site's answer
    # kept), a movie search, then a grab of the first release's download link.
    def feed(query, agent):
        status, body = api.call("GET", f"/{out['quick']}/api?apikey={FIXTURE_KEY}&{query}", headers={"User-Agent": agent})
        if status != 200:
            die(f"feed {query}: {status} {str(body)[:300]}")
        return str(body)
    rss = feed("t=search&cat=5000,5040", "Sonarr/4.0.15.2941")
    feed("t=tvsearch&q=Show+Name&season=1&ep=2&cat=5000", "Sonarr/4.0.15.2941")
    feed("t=search&q=Nothing+Here&offset=1000", "Sonarr/4.0.15.2941")
    feed("t=movie&q=A+Film&imdbid=tt0111161&cat=2000", "Radarr/5.26.2.10099")
    link = re.search(r'<enclosure url="([^"]+)"', rss) or re.search(r"<link>([^<]*/download[^<]*)</link>", rss)
    if not link:
        die(f"no download link in the quick feed: {rss[:300]}")
    grab = urllib.parse.urlsplit(html.unescape(link.group(1)))
    status, _ = api.call("GET", f"{grab.path}?{grab.query}", headers={"User-Agent": "Sonarr/4.0.15.2941"})
    if status not in (200, 301, 302, 303, 307, 308):
        die(f"grab: {status}")
    # The captcha: the login page fetched now, the image waiting for an answer.
    status, answer = api.call("POST", f"{V1}/indexers/{out['captcha']}/captcha")
    if status != 200 or not (answer or {}).get("captcha"):
        status, answer = api.call("GET", f"{V1}/indexers/{out['captcha']}/captcha")
    out["captchaWaiting"] = status == 200 and bool((answer or {}).get("captcha"))
    if not out["captchaWaiting"]:
        die(f"no captcha waiting: {status} {str(answer)[:400]}")
    return out


# ---- showcase (the README's screenshots, D-478) ----------------------------------------------
# name, kind, tags, priority, enabled, the releases its site holds: (title, GiB, days old,
# seeders (None on Usenet), grabs). The site answers every search with them (a fixed route);
# caps at its own route first. Sintel (Blender Foundation, 2010) is CC BY 3.0.
SHOWCASE = (
    ("1337x", "torznab", ("movies", "tv"), 25, True, (
        ("Sintel.2010.1080p.BluRay.x264-OPENFILM", 1.62, 820, 412, 3120),
        ("Sintel.2010.720p.BluRay.x264-OPENFILM", 0.81, 820, 128, 1840),
        ("Sintel.2010.2160p.WEB-DL.DDP5.1.HEVC-ATMOSPHERE", 9.43, 96, 96, 655))),
    ("BroadcasTheNet", "torznab", ("tv",), 5, True, ()),
    ("DrunkenSlug", "newznab", ("usenet",), 15, True, (
        ("Sintel.2010.720p.BluRay.x264-OPENFILM", 0.81, 815, None, 540),
        ("Sintel.2010.1080p.BluRay.REMUX.AVC.DTS-HD.MA.5.1-BLENDR", 19.8, 402, None, 96))),
    ("EZTV", "torznab", ("tv",), 30, True, ()),
    ("FileList", "torznab", (), 10, True, (
        ("Sintel.2010.1080p.BluRay.DD5.1.x264-DUSK", 4.37, 9, 38, 211),)),
    ("NZBFinder", "newznab", ("usenet",), 20, True, (
        ("Sintel.2010.MULTi.1080p.BluRay.x264-LOST", 2.91, 33, None, 155),)),
    ("NZBgeek", "newznab", ("usenet",), 15, True, (
        ("Sintel.2010.1080p.BluRay.x264-OPENFILM", 1.62, 818, None, 862),
        ("Sintel.2010.2160p.WEB-DL.DDP5.1.HEVC-ATMOSPHERE", 9.43, 95, None, 301))),
    ("Nyaa.si", "torznab", ("anime",), 25, True, ()),
    ("PassThePopcorn", "torznab", ("movies",), 5, True, (
        ("Sintel.2010.2160p.UHD.BluRay.REMUX.HDR.HEVC-BLENDR", 38.6, 142, 54, 210),
        ("Sintel.2010.1080p.BluRay.REMUX.AVC.DTS-HD.MA.5.1-BLENDR", 19.8, 611, 77, 389))),
    ("SubsPlease", "torznab", ("anime",), 25, True, ()),
    ("TorrentGalaxy", "torznab", ("movies", "tv"), 25, False, ()),
    ("YTS", "torznab", ("movies",), 30, True, (
        ("Sintel (2010) [1080p] [BluRay] [5.1]", 1.51, 1190, 640, 12480),
        ("Sintel (2010) [2160p] [4K] [WEB] [5.1]", 4.22, 88, 211, 2034))),
)


def showcase_caps():
    return ('<?xml version="1.0" encoding="UTF-8"?>\n<caps><server title="Feed"/><limits max="100" default="100"/>'
            '<searching><search available="yes" supportedParams="q"/>'
            '<tv-search available="yes" supportedParams="q,season,ep"/>'
            '<movie-search available="yes" supportedParams="q,imdbid"/></searching><categories>'
            '<category id="2000" name="Movies"><subcat id="2040" name="Movies/HD"/><subcat id="2045" name="Movies/UHD"/></category>'
            '<category id="5000" name="TV"><subcat id="5040" name="TV/HD"/><subcat id="5070" name="TV/Anime"/></category>'
            '</categories></caps>\n')


def showcase_feed(base, releases, usenet):
    ns, attr = (("newznab", "http://www.newznab.com/DTD/2010/feeds/attributes/") if usenet
                else ("torznab", "http://torznab.com/schemas/2015/feed"))
    now = time.time()
    items = []
    for i, (title, gib, days, seeders, grabs) in enumerate(releases, 1):
        size = int(gib * 1024 ** 3)
        cat = "2045" if "2160p" in title else "2040"
        when = time.strftime("%a, %d %b %Y %H:%M:%S +0000", time.gmtime(now - days * 86400 - i * 3907))
        link = f"{base}download/{i}.{'nzb' if usenet else 'torrent'}"
        extra = "" if seeders is None else (f'<{ns}:attr name="seeders" value="{seeders}"/>'
                                            f'<{ns}:attr name="peers" value="{seeders + seeders // 7 + 2}"/>')
        items.append(f"<item><title>{html.escape(title)}</title><guid>{base}details/{i}</guid><link>{link}</link>"
                     f"<comments>{base}details/{i}</comments><pubDate>{when}</pubDate><size>{size}</size>"
                     f'<enclosure url="{link}" length="{size}" type="application/x-{"nzb" if usenet else "bittorrent"}"/>'
                     f'<{ns}:attr name="category" value="2000"/><{ns}:attr name="category" value="{cat}"/>'
                     f'<{ns}:attr name="size" value="{size}"/>{extra}<{ns}:attr name="grabs" value="{grabs}"/></item>')
    return (f'<?xml version="1.0" encoding="UTF-8"?>\n<rss version="2.0" xmlns:{ns}="{attr}"><channel>'
            f'<title>Feed</title><link>{base}</link><{ns}:response offset="0" total="{len(releases)}"/>'
            + "".join(items) + "</channel></rss>\n")


def fill_showcase(api, mock):
    tags = {t: tag(api, t) for t in ("movies", "tv", "anime", "usenet")}
    ids = []
    for n, (name, kind, labels, priority, enable, releases) in enumerate(SHOWCASE, 1):
        slug = re.sub(r"[^a-z0-9]", "", name.lower())
        usenet = kind == "newznab"
        url = site(mock, slug, latency_ms=60 + 37 * n, routes=[
            {"path": "api", "query": "t=caps", "content_type": "application/xml", "body": showcase_caps()},
            {"path": "api", "content_type": "application/rss+xml",
             "body": showcase_feed(f"http://{host(n)}:{mock.port}/site/{slug}/", releases, usenet)}])(n)
        ids.append(indexer(api, name, kind, url, priority=priority, enable=enable, tags=[tags[t] for t in labels]))
    parts = search(api, query="sintel")
    bad = {p["name"]: p["status"] for p in parts if p["status"] != "ok"}
    if bad:
        die(f"showcase: indexers not answering: {bad}")
    return {"indexers": len(ids), "searched": len(parts)}


# The captcha's image: "ACC7Q" in a 5x7 dot font, 4x, on a light ground with a few grey specks and
# lines, as a site's would look (152x50 PNG, greyscale; xtask's 1x1 GIF shows nothing to read).
GLYPHS = {"A": [".###.", "#...#", "#...#", "#####", "#...#", "#...#", "#...#"],
          "C": [".###.", "#...#", "#....", "#....", "#....", "#...#", ".###."],
          "7": ["#####", "....#", "...#.", "..#..", ".#...", ".#...", ".#..."],
          "Q": [".###.", "#...#", "#...#", "#...#", "#.#.#", "#..#.", ".##.#"]}


def captcha_png(text="ACC7Q", scale=4, w=152, h=50):
    import random
    import struct
    import zlib
    rnd = random.Random(7)
    px = [[235] * w for _ in range(h)]
    for _ in range(260):  # specks
        px[rnd.randrange(h)][rnd.randrange(w)] = rnd.choice((150, 180, 205))
    for _ in range(3):  # lines across
        y0, y1 = rnd.randrange(h), rnd.randrange(h)
        for x in range(w):
            px[min(h - 1, max(0, y0 + (y1 - y0) * x // w))][x] = 165
    x0 = 14
    for i, ch in enumerate(text):
        dy = 8 + (i % 3) * 2
        for gy, line in enumerate(GLYPHS[ch]):
            for gx, dot in enumerate(line):
                if dot == "#":
                    for yy in range(scale):
                        for xx in range(scale):
                            px[dy + gy * scale + yy][x0 + gx * scale + xx] = 40
        x0 += 5 * scale + 6
    raw = b"".join(b"\0" + bytes(row) for row in px)
    chunk = lambda kind, data: struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    png = (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 0, 0, 0, 0))
           + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))
    return png.decode("latin-1")


LOGGED_IN = "<html><body><a href=\"logout.php\">Log out</a></body></html>"


def captcha_site():
    """The mock site of xtask/src/arr_captcha.rs: the HTML bench site behind a form login whose page
    shows an image captcha; only the answer ACC7Q logs in."""
    login_page = ("<html><body><form id=\"loginform\" action=\"takelogin.php\" method=\"post\">"
                  "<input type=\"text\" name=\"username\" value=\"\"><input type=\"password\" name=\"password\">"
                  "<img class=\"captcha\" src=\"captcha.php?r=7\" alt=\"CAPTCHA\">"
                  "<input type=\"text\" name=\"code\" value=\"\"><input type=\"submit\" name=\"submit\" value=\"Log in\">"
                  "</form></body></html>")
    refused = "<html><body><div class=\"error\"><span class=\"reason\">The code you typed is wrong.</span></div></body></html>"
    return {
        "kind": "html", "total": 20,
        "session": {"cookie": "accsid=cap1", "logged_out": {"status": 302, "headers": [["Location", "login.php?returnto=%2Fbrowse.php"]]}},
        "routes": [
            {"method": "GET", "path": "welcome.php", "needs_session": True, "body": LOGGED_IN},
            {"method": "GET", "path": "index.php", "needs_session": True, "body": LOGGED_IN},
            {"method": "GET", "path": "login.php", "body": login_page},
            {"method": "GET", "path": "captcha.php", "content_type": "image/png", "body": captcha_png(), "body_latin1": True},
            {"method": "POST", "path": "takelogin.php", "body_has": "code=ACC7Q", "login": True, "status": 302,
             "headers": [["Location", "welcome.php"]]},
            {"method": "POST", "path": "takelogin.php", "body": refused},
        ],
    }


# ---- the streaming proof ---------------------------------------------------------------------

def sse():
    """A streaming search, as the GUI reads it from dredgr, over the quick, steady and slow feeds of
    `failing`: each `indexer` event timed as it arrives; the quick one must come long before the
    slow one, and the `end` event last."""
    run = running()
    if not run or run["scenario"] != "failing" or not all(run["up"].values()):
        die("sse needs the failing scenario up: fixture.sh up failing")
    api = Http(run["dredgrPort"], FIXTURE_KEY)
    names = {i["name"]: i["id"] for i in api.ok("GET", f"{V1}/indexers")}
    ids = [names["Quick feed"], names["Steady feed"], names["Slow feed"]]
    c = http.client.HTTPConnection("127.0.0.1", run["dredgrPort"], timeout=30)
    try:
        q = urllib.parse.urlencode({"query": f"sse {time.time_ns()}", "indexerIds": ",".join(map(str, ids))})
        t0 = time.monotonic()
        c.request("GET", f"{V1}/search?{q}", headers={"Accept": "text/event-stream", "X-Api-Key": FIXTURE_KEY})
        r = c.getresponse()
        if r.status != 200 or not r.getheader("Content-Type", "").startswith("text/event-stream"):
            die(f"search: {r.status} {r.getheader('Content-Type')}")
        events, event = [], None
        while not events or events[-1][0] != "end":  # the connection stays open after `end`
            line = r.readline()  # chunked framing decoded, each line as soon as it is there
            if not line:
                break
            line = line.decode().rstrip("\r\n")
            if line.startswith("event:"):
                event = line[6:].strip()
            elif line.startswith("data:") and event:
                data = json.loads(line[5:])
                events.append((event, round((time.monotonic() - t0) * 1000), data.get("name"), data.get("status")))
                event = None
    finally:
        c.close()
    for e in events:
        print(f"  {e[1]:>6} ms  {e[0]:<8} {e[2] or ''} {e[3] or ''}")
    got = [e for e in events if e[0] == "indexer"]
    order = [e[2] for e in got]
    at = {e[2]: e[1] for e in got}
    fine = (order == ["Quick feed", "Steady feed", "Slow feed"] and events[-1][0] == "end"
            and all(e[3] == "ok" for e in got) and at["Slow feed"] - at["Quick feed"] >= 2000)
    print("sse: " + ("passed: the events came as each indexer answered" if fine else "FAILED"))
    return 0 if fine else 1


# ---- commands --------------------------------------------------------------------------------

def main():
    ap = argparse.ArgumentParser(description="The GUI's data scenarios (docs/GUI.md, G0c).")
    sub = ap.add_subparsers(dest="cmd", required=True)
    up = sub.add_parser("up")
    up.add_argument("scenario", choices=SCENARIOS)
    up.add_argument("--dredgr-port", type=int, default=9696)
    up.add_argument("--mock-port", type=int, default=18100)
    sub.add_parser("down")
    sub.add_parser("status")
    sub.add_parser("sse")
    a = ap.parse_args()
    if os.environ.get("DREDGR_CONTAINED") != "1":
        die("refusing: run inside a rig namespace (RIG_NS=gui rig/in.sh ...)")
    STATE.mkdir(parents=True, exist_ok=True)
    if a.cmd == "down":
        stop()
        print("fixture: down")
    elif a.cmd == "status":
        run = running()
        if not run:
            print("fixture: nothing running")
            return 1
        print(f"fixture: {run['scenario']}, dredgr on 127.0.0.1:{run['dredgrPort']} (key {FIXTURE_KEY}), "
              f"mock on 127.0.0.1:{run['mockPort']}, running: {run['up']}")
        return 0 if all(run["up"].values()) else 1
    elif a.cmd == "sse":
        return sse()
    else:
        t0 = time.monotonic()
        api, mock = bring_up(a.scenario, a.dredgr_port, a.mock_port)
        filled = {"empty": lambda *_: {}, "imported": fill_imported, "stress": fill_stress,
                  "failing": fill_failing, "apps": fill_apps, "login": lambda *_: {},
                  "showcase": fill_showcase}[a.scenario](api, mock)
        # The GUI as before the login screen (D-386): the key gate, under `external` (imported
        # backups bring Prowlarr's forms); `login` signs in with its user.
        api.ok("PUT", f"{V1}/auth", {"method": "forms", "username": FIXTURE_USER, "password": FIXTURE_PASSWORD}
               if a.scenario == "login" else {"method": "external"})
        (STATE / (PREFIX + a.scenario) / "filled.json").write_text(json.dumps(filled, indent=1, ensure_ascii=False) + "\n")
        print(f"fixture: {a.scenario} up in {time.monotonic() - t0:.1f} s: dredgr on 127.0.0.1:{a.dredgr_port} "
              f"(key {FIXTURE_KEY}), mock on 127.0.0.1:{a.mock_port}; {json.dumps(filled, ensure_ascii=False)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
