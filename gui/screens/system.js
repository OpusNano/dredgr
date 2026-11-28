// Health (GUI.md screen 6; G6a, U-28; the route keeps its first name, #/system): what the health
// checks find (read and drawn through health.js, so the header's indicator says the same), the
// indexers and apps at a glance (counted as their screens word a status; each count leads to them)
// and what runs (GET /system/status). All read at once and drawn once (nothing moves as answers
// arrive); again every 30 s while the tab shows, the focus kept on the link that had it.
// Styles: system.css.

import {api} from "../api.js";
import {h, icon, fill, when, count, plural, pending, path} from "../dom.js";
import {has} from "../openapi.js";
import {read, issueList} from "../health.js";

export const title = "Health";

const EVERY = 30_000;
let sheet = null;
const styled = () => sheet ||= new Promise(done => document.head.append(h("link", {rel: "stylesheet",
  href: new URL("../system.css", import.meta.url).href, onload: done, onerror: done})));

// The status words of Indexers and Apps (their own screens' STATUS; back-off is counted as failing,
// as Indexers' filter does). [key, label, icon, class]
const IX = [["ok", "OK", "ok", "ok"], ["failing", "Failing", "warning", "warn"], ["disabled", "Disabled", "off", "off"]];
const APPS = [["ok", "OK", "ok", "ok"], ["failing", "Failing", "warning", "warn"], ["off", "Sync off", "off", "off"],
  ["unchecked", "Not checked", "notice", "off"]];
const backoff = (st, now) => st.disabledUntil && Date.parse(st.disabledUntil) > now;
const ixStatus = (ix, now) => !ix.enable ? "disabled" : ix.status.failingSince || backoff(ix.status, now) ? "failing" : "ok";
function appStatus(a, now) {
  const st = a.status;
  if (st.failingSince || backoff(st, now)) return "failing";
  if (a.syncLevel === "disabled") return "off";
  return st.lastSync || st.lastFailure ? "ok" : "unchecked";
}

function load(signal) {
  const get = (op, path) => has(op) ? api(path, {signal}) : null;
  return Promise.all([api("system/status", {signal}), has("GET /health/checks") ? read(signal) : null,
    get("GET /indexers", "indexers"), get("GET /apps", "apps")]);
}

export async function render({el, signal}) {
  const [data] = await pending(el, Promise.all([load(signal), styled()]), skeleton);
  draw(el, data);
  let at = Date.now(), timer = 0;
  const again = () => {
    clearTimeout(timer);
    if (document.visibilityState === "visible") {
      at = Date.now();
      // A failure: the shell and the indicator say why; the last answer stays.
      load(signal).then(d => signal.aborted || draw(el, d), () => {});
    }
    timer = setTimeout(again, EVERY);
  };
  timer = setTimeout(again, EVERY);
  const onVisible = () => { if (document.visibilityState === "visible" && Date.now() - at >= EVERY) again(); };
  document.addEventListener("visibilitychange", onVisible);
  signal.addEventListener("abort", () => {
    clearTimeout(timer);
    document.removeEventListener("visibilitychange", onVisible);
  });
}

function draw(el, [s, issues, indexers, apps]) {
  const focused = el.contains(document.activeElement) ? document.activeElement.getAttribute("href") : null;
  const now = Date.now();
  fill(el, h("div", {class: "overview"},
    issues && h("section", {class: "panel", id: "sys-issues", tabindex: "-1", "aria-labelledby": "health-issues"},
      h("h2", {id: "health-issues", class: "panel-title"}, "Issues", issues.length ? h("span", {class: "count muted"},
        ` · ${["error", "warning", "notice"].map(l => [l, issues.filter(i => i.level === l).length]).filter(x => x[1])
          .map(([l, n]) => plural(n, l)).join(", ")}`) : null),
      issueList(issues)),
    (indexers || apps) && h("div", {class: "glance"},
      indexers && glance("indexers", "Indexers", indexers, IX.map(([k, ...rest]) => {
        const these = indexers.filter(ix => ixStatus(ix, now) === k);
        const off = k === "failing" ? these.filter(ix => backoff(ix.status, now)).length : 0;
        return [...worst(rest, k, issues, "indexers"), these.length, `#/indexers?status=${k}`, off ? `${count(off)} in back-off` : null];
      }), has("POST /indexers") && ["#/add", "Add indexer", "btn primary"]),
      apps && glance("apps", "Apps", apps, APPS.map(([k, ...rest]) => {
        const these = apps.filter(a => appStatus(a, now) === k);
        return [...worst(rest, k, issues, "apps"), these.length, these.length === 1 ? `#/apps/${these[0].id}` : "#/apps", null];
      }), has("POST /apps") && ["#/apps/add", "Add app", "btn"])),
    facts(s)));
  if (focused) [...el.querySelectorAll("a")].find(a => a.getAttribute("href") === focused)?.focus();
}

// A Failing count's dot says what the health checks make of it: red when an issue naming those
// indexers (apps) is an error, as the Issues list above says it (U-51); amber otherwise.
const worst = (rest, k, issues, of) => k === "failing" && issues?.some(i => i.level === "error" && i[of]?.length)
  ? [rest[0], "error", "danger"] : rest;

// A count per status, each a link to what it counts (none: quiet, no link); with nothing at all,
// one sentence and the way to add one (the indexers' primary: nothing works without one).
function glance(id, name, all, rows, add) {
  return h("section", {class: "panel", "aria-labelledby": `glance-${id}`},
    h("h2", {id: `glance-${id}`, class: "panel-title"}, name, h("span", {class: "count muted"}, ` · ${count(all.length)}`)),
    all.length ? h("ul", {class: "tally"}, rows.map(([label, ic, cls, n, to, more]) => h("li", null,
      h(n ? "a" : "span", {class: `tally-row ${n ? cls : "zero"}`, href: n ? to : null},
        icon(ic), h("span", null, label, more && h("span", {class: "muted"}, ` · ${more}`)), h("span", {class: "n"}, count(n)),
        n ? icon("chevron", "go") : h("span", {class: "go"})))))
      : h("p", {class: "glance-none"}, h("span", {class: "muted"}, `No ${id} yet.`), add && h("a", {href: add[0], class: add[2]}, add[1])));
}

const ROWS = ["Version", "Started", "Platform", "App syncs", "URL base", "Data directory"];

// The same panel with data or, as the skeleton, without.
function facts(s) {
  const none = text => h("span", {class: "muted"}, text);
  const values = s && [s.version, when(s.startTime), `${s.os}, ${s.arch}`, s.appSyncsPending ? "Queued or running" : none("None waiting"),
    s.urlBase ? h("span", {class: "mono"}, s.urlBase) : none("None"), path(s.dataDirectory)];
  return h("section", {class: "panel", "aria-labelledby": "system-status"},
    h("h2", {id: "system-status", class: "panel-title"}, "System"),
    h("dl", {class: "facts"}, ROWS.map((label, i) => h("div", {class: "fact"},
      h("dt", null, label), h("dd", null, values ? values[i] : h("span", {class: "skeleton-bar"}))))));
}

function skeleton() {
  const bars = n => h("ul", {class: "tally"}, Array.from({length: n}, () => h("li", null,
    h("span", {class: "tally-row zero"}, h("span", {class: "skeleton-bar"})))));
  const panel = (name, n) => h("section", {class: "panel"}, h("h2", {class: "panel-title"}, name), bars(n));
  return h("div", {class: "overview", "aria-busy": "true"}, panel("Issues", 1),
    h("div", {class: "glance"}, panel("Indexers", 3), panel("Apps", 4)), facts(null));
}
