// Logs (GUI.md screen 11, U-40; D-372): dredgr's log, newest first (GET /logs, 100 a page, Older
// adding the next), filtered by level (#/logs?level=warn: that level and the ones above it), and
// where it is written (GET /system/status's logFile, the 4 older files, standard output) with
// the level setting (GET /settings: the level and where it is set). New entries come on top as
// they are written (live.js's follow; at most LIVE shown, then Older waits for a Refresh); Refresh
// reads the newest again. Styles: system.css (Health's).

import {api} from "../api.js";
import {h, icon, fill, path, pending} from "../dom.js";
import {has} from "../openapi.js";
import {follow} from "../live.js";

export const title = "Logs";

let sheet = null;
const styled = () => sheet ||= new Promise(done => document.head.append(h("link", {rel: "stylesheet",
  href: new URL("../system.css", import.meta.url).href, onload: done, onerror: done})));

// The levels as Settings names them; each adds to the one before (openapi.json's LogLevel).
const LEVELS = {error: "Errors", warn: "Warnings", info: "Information", debug: "Debug"};
// The filter: a level and the ones above it ("": every entry).
const SHOWN = {"": "All", info: "Information", warn: "Warnings", error: "Errors"};
const NONE = {"": "The log has no entries yet.", info: "No entries at Information or above.",
  warn: "No warnings or errors in the log.", error: "No errors in the log."};
const TAG = {error: "Error", warn: "Warning", info: "Info", debug: "Debug"};
const SOURCE = {file: "the config file", environment: "a DREDGR_* environment variable", flag: "a command-line flag"};
const COPY = !!navigator.clipboard && window.isSecureContext;
const PAGE = 100;
const LIVE = 1000;

export async function render({el, query, signal}) {
  const level = Object.hasOwn(SHOWN, query.get("level")) ? query.get("level") : "";
  const settings = has("GET /settings") ? api("settings", {signal}) : null;
  const first = has("GET /logs") ? read(level, null, signal).catch(e => ({error: e})) : null;
  const [s, set, page] = await pending(el, Promise.all([api("system/status", {signal}), settings, first, styled()]),
    () => draw(null, settings ? undefined : null, level, null, signal));
  fill(el, draw(s, set, level, page, signal));
}

const read = (level, before, signal) => api("logs", {signal, query: {level, before, limit: PAGE}});

// The palette's: the page's actions (GUI.md, Keyboard).
export const commands = () => [[".log-refresh", "Read the log again", "refresh newest"], [".log-copy", "Copy the log file's path", "clipboard dredgr.txt"]]
  .map(([sel, label, keywords]) => [document.querySelector(sel), label, keywords]).filter(([b]) => b)
  .map(([b, label, keywords]) => ({label, keywords, run: () => b.click()}));

// The page with data or, as the skeleton, without (the same frame: nothing moves when it comes);
// `set` null: dredgr has no settings to read (no Level row), undefined: not read yet; `page`
// null: not read yet, or no route reads the log.
function draw(s, set, level, page, signal) {
  const bar = () => h("span", {class: "skeleton-bar"});
  const sep = s?.os === "windows" ? "\\" : "/";
  // A dredgr from before logFile: the folder its setting's words name.
  const file = s && (s.logFile !== undefined ? s.logFile : s.dataDirectory.replace(/[\\/]+$/, "") + sep + "logs" + sep + "dredgr.txt");
  const copy = COPY && file && h("button", {type: "button", class: "btn log-copy"}, h("span", null, "Copy"));
  copy?.addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(file);
      fill(copy, icon("ok"), h("span", null, "Copied"));
    } catch (e) { /* refused: the path can still be selected */ }
  });
  const lvl = set?.logLevel;
  const from = SOURCE[set?.sources?.logLevel];
  const facts = [
    ["File", !s ? bar() : file ? h("span", {class: "log-file"}, path(file), copy)
      : h("span", {class: "danger"}, "None: the file could not be written, so the lines go to standard output only (dredgr's first lines there say why)")],
    ["Older files", s ? "At 1 MiB the file starts anew; the 4 before it are kept as dredgr.1.txt (newest) to dredgr.4.txt." : bar()],
    ["Console", s ? "The same lines on standard output: the terminal, or the service's log (journalctl, docker logs)." : bar()],
    set !== null && ["Level", set ? h("span", null, LEVELS[lvl] || lvl, h("span", {class: "muted"},
      from ? ` · set by ${from}` : lvl === "debug" ? "" : " · Debug adds every request served, query and grab, with times."),
    !from && has("PATCH /settings") ? h("a", {href: "#/settings", class: "log-change"}, "Change") : null) : bar()],
  ].filter(Boolean);
  return h("div", {class: "overview", "aria-busy": s ? null : "true"},
    has("GET /logs") ? log(level, s ? page : null, signal) : null,
    h("section", {class: "panel", "aria-labelledby": "log-where"},
      h("h2", {id: "log-where", class: "panel-title"}, "Where the log is"),
      h("dl", {class: "facts"}, facts.map(([dt, dd]) => h("div", {class: "fact"}, h("dt", null, dt), h("dd", null, dd))))),
    h("section", {class: "panel", "aria-labelledby": "log-instead"},
      h("h2", {id: "log-instead", class: "panel-title"}, "Often quicker than the log"),
      h("ul", {class: "tally"}, [
        has("GET /history") && ["#/history?ok=no", "Failed searches and grabs", "History: each one's reason and the site's answer"],
        has("GET /health/checks") && ["#/system", "What is failing now", "Health: indexers, apps, proxies and why"],
      ].filter(Boolean).map(([to, label, more]) => h("li", null, h("a", {class: "tally-row log-link", href: to},
        h("span", null, label, h("span", {class: "muted"}, ` · ${more}`)), icon("chevron", "go")))))));
}

// The log's panel: the level filter and Refresh, the entries, Older.
function log(level, page, signal) {
  const list = h("ol", {class: "log-lines", "aria-label": "Log entries, newest first"});
  const note = h("p", {class: "log-none", hidden: true, role: "status"});
  const older = h("button", {type: "button", class: "btn log-older", hidden: true}, "Older");
  const refresh = h("button", {type: "button", class: "btn log-refresh", disabled: !page}, "Refresh");
  const filter = h("div", {class: "segmented", role: "group", "aria-label": "Level"}, Object.entries(SHOWN).map(([k, text]) => {
    const b = h("button", {type: "button", class: "segment", "data-level": k, "aria-pressed": String(k === level)}, text);
    b.addEventListener("click", () => {
      if (k === level) return;
      const q = new URLSearchParams(k ? {level: k} : {});
      location.hash = "#/logs" + (k ? `?${q}` : "");
    });
    return b;
  }));
  let next = null;
  let reading = 0, held = []; // entries written while the newest are read: added after, if newer
  const add = e => {
    list.prepend(entry(e));
    note.hidden = true;
    if (list.childElementCount <= LIVE) return;
    while (list.childElementCount > LIVE) list.lastElementChild.remove();
    next = null; // what Older would read on from is gone: Refresh first
    older.hidden = true;
  };
  const show = (got, more) => {
    if (got.error) {
      note.hidden = false;
      note.className = "log-none danger";
      note.textContent = `The log could not be read: ${got.error.message}`;
      older.hidden = true;
      return;
    }
    if (!more) list.replaceChildren();
    list.append(...got.entries.map(entry));
    next = got.next;
    older.hidden = next === null;
    note.hidden = list.childElementCount > 0;
    note.className = "log-none muted";
    note.textContent = NONE[level];
    if (more) older.focus();
  };
  const busy = async (button, before, more) => {
    button.disabled = true;
    if (!more) reading++;
    try {
      const got = await read(level, before, signal);
      show(got, more);
      if (!more && !got.error) {
        // Those of the page's newest millisecond are told apart by their text.
        const top = got.entries[0], same = new Set(got.entries.filter(x => x.at === top?.at).map(x => x.message));
        for (const e of held) if (!top || e.at > top.at || (e.at === top.at && !same.has(e.message))) add(e);
      }
    } catch (e) {
      if (!signal.aborted) show({error: e}, more);
    } finally {
      button.disabled = false;
      if (!more && !--reading) held = [];
    }
  };
  older.addEventListener("click", () => busy(older, next, true));
  refresh.addEventListener("click", () => busy(refresh, null, false));
  if (page) show(page, false);
  if (page && !page.error && has("GET /events")) {
    follow(signal, level || "debug", e => reading ? held.push(e) : add(e), () => busy(refresh, null, false));
  }
  return h("section", {class: "panel log", "aria-labelledby": "log-title", "aria-busy": page ? null : "true"},
    h("h2", {id: "log-title", class: "panel-title"}, "Log"),
    h("div", {class: "toolbar log-bar"}, filter, refresh),
    page ? [list, note, older] : h("div", {class: "skeleton-box log-skel"}));
}

function entry(e) {
  return h("li", {class: `log-line lvl-${e.level}`},
    at(e.at),
    h("span", {class: "log-lvl"}, TAG[e.level] || e.level),
    h("span", {class: "log-msg"}, e.message));
}

// Local time to the second (the date too when not today), the full one to the millisecond as its
// tooltip: entries a moment apart told apart.
const hms = new Intl.DateTimeFormat("en", {timeStyle: "medium"});
const dhms = new Intl.DateTimeFormat("en", {month: "short", day: "numeric", hour: "numeric", minute: "2-digit", second: "2-digit"});
const full = new Intl.DateTimeFormat("en", {year: "numeric", month: "short", day: "numeric", hour: "numeric", minute: "2-digit", second: "2-digit", fractionalSecondDigits: 3});

function at(iso) {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return h("span", {class: "log-at"}, String(iso));
  const today = d.toDateString() === new Date().toDateString();
  return h("time", {class: "log-at", datetime: iso, title: full.format(d)}, (today ? hms : dhms).format(d));
}
