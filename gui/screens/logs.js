// Logs (GUI.md screen 11, U-40): dredgr's API cannot read its log yet (API ask: GET /logs), so this
// screen says where the log is (GET /system/status: the data directory and the platform's
// separator) and how much goes in it (GET /settings: the level and where it is set), and points to
// the screens that answer most "why did that fail" questions without the log: History and Health.
// When the API can read the log, this screen shows it instead. Styles: system.css (Health's).

import {api} from "../api.js";
import {h, icon, fill, path, pending} from "../dom.js";
import {has} from "../openapi.js";

export const title = "Logs";

let sheet = null;
const styled = () => sheet ||= new Promise(done => document.head.append(h("link", {rel: "stylesheet",
  href: new URL("../system.css", import.meta.url).href, onload: done, onerror: done})));

// The levels as Settings names them; each adds to the one before (openapi.json's LogLevel).
const LEVELS = {error: "Errors", warn: "Warnings", info: "Information", debug: "Debug"};
const SOURCE = {file: "the config file", environment: "a DREDGR_* environment variable", flag: "a command-line flag"};
const COPY = !!navigator.clipboard && window.isSecureContext;

export async function render({el, signal}) {
  const settings = has("GET /settings") ? api("settings", {signal}) : null;
  const [s, set] = await pending(el, Promise.all([api("system/status", {signal}), settings, styled()]), () => draw(null, settings ? undefined : null));
  fill(el, draw(s, set));
}

// The palette's: the page's one action (GUI.md, Keyboard).
export const commands = () => {
  const b = document.querySelector(".log-copy");
  return b ? [{label: "Copy the log file's path", keywords: "clipboard dredgr.txt", run: () => b.click()}] : [];
};

// The page with data or, as the skeleton, without (the same size: nothing moves when it comes);
// `set` null: dredgr has no settings to read (no Level row), undefined: not read yet.
function draw(s, set) {
  const bar = () => h("span", {class: "skeleton-bar"});
  const sep = s?.os === "windows" ? "\\" : "/";
  const dir = s && s.dataDirectory.replace(/[\\/]+$/, "") + sep + "logs" + sep;
  const copy = COPY && s && h("button", {type: "button", class: "btn log-copy"}, h("span", null, "Copy"));
  copy?.addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(dir + "dredgr.txt");
      fill(copy, icon("ok"), h("span", null, "Copied"));
    } catch (e) { /* refused: the path can still be selected */ }
  });
  const level = set?.logLevel;
  const from = SOURCE[set?.sources?.logLevel];
  const facts = [
    ["File", s ? h("span", {class: "log-file"}, path(dir + "dredgr.txt"), copy) : bar()],
    ["Older files", s ? "At 1 MiB the file starts anew; the 4 before it are kept as dredgr.1.txt (newest) to dredgr.4.txt." : bar()],
    ["Console", s ? "The same lines on standard output: the terminal, or the service's log (journalctl, docker logs)." : bar()],
    set !== null && ["Level", set ? h("span", null, LEVELS[level] || level, h("span", {class: "muted"},
      from ? ` · set by ${from}` : level === "debug" ? "" : " · Debug adds every request served, query and grab, with times."),
    !from && has("PATCH /settings") ? h("a", {href: "#/settings", class: "log-change"}, "Change") : null) : bar()],
  ].filter(Boolean);
  return h("div", {class: "overview", "aria-busy": s ? null : "true"},
    h("section", {class: "panel", "aria-labelledby": "log-where"},
      h("h2", {id: "log-where", class: "panel-title"}, "Where the log is"),
      h("p", {class: "log-note"}, "dredgr cannot show its log here yet: its API has no way to read it. It writes it here:"),
      h("dl", {class: "facts"}, facts.map(([dt, dd]) => h("div", {class: "fact"}, h("dt", null, dt), h("dd", null, dd))))),
    h("section", {class: "panel", "aria-labelledby": "log-instead"},
      h("h2", {id: "log-instead", class: "panel-title"}, "Often quicker than the log"),
      h("ul", {class: "tally"}, [
        has("GET /history") && ["#/history?ok=no", "Failed searches and grabs", "History: each one's reason and the site's answer"],
        has("GET /health/checks") && ["#/system", "What is failing now", "Health: indexers, apps, proxies and why"],
      ].filter(Boolean).map(([to, label, more]) => h("li", null, h("a", {class: "tally-row log-link", href: to},
        h("span", null, label, h("span", {class: "muted"}, ` · ${more}`)), icon("chevron", "go")))))));
}
