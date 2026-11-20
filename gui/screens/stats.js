// Stats (docs/GUI.md screen 8; G8b, U-37): the history summed (GET /stats), one event at a time
// (searches, RSS syncs, grabs): how many, how many failed, the mean and 95th percentile time of
// those that worked, over the last day, week, 30 days or everything kept; in all, by app and by
// indexer. A view of History (the tabs above both): an indexer's count leads to its entries there.
// Styles: history.css.
//
// The URL holds it all: #/stats?period=day&event=rss&sort=-p95&page=2. The API answers every
// indexer at once (no paging; 500 are about 380 KB, Known gaps); the table shows 50 a page, sorted
// here. Read again every 60 s while the tab shows, the window moved on to now.

import {api} from "../api.js";
import {h, icon, fill, clock, count, plural, pending} from "../dom.js";
import {has} from "../openapi.js";

export const title = "Stats";

const PAGE = 50;
const EVERY = 60_000;
const DAY = 86_400_000;
// key -> [segment label, span, the words after "in"/"over"]
const PERIODS = {day: ["Day", DAY, "the last 24 hours"], week: ["Week", 7 * DAY, "the last 7 days"],
  month: ["30 days", 30 * DAY, "the last 30 days"], all: ["All", 0, "everything the history keeps"]};
// key -> [segment label, the API's member, one, many]
const EVENTS = {query: ["Searches", "queries", "search", "searches"], rss: ["RSS", "rss", "RSS sync", "RSS syncs"],
  grab: ["Grabs", "grabs", "grab", "grabs"]};
const COLUMNS = [["name", "Indexer", "c-name"], ["count", "Count", "c-count num"], ["failed", "Failed", "c-failed num"],
  ["mean", "Mean", "c-mean num"], ["p95", "p95", "c-p95 num"]];
const TIPS = {failed: "Sorted by the share that failed", mean: "The mean time of those that worked",
  p95: "95% of those that worked took this long or less"};

let sheet = null;
const styled = () => sheet ||= new Promise(done => document.head.append(h("link", {rel: "stylesheet",
  href: new URL("../history.css", import.meta.url).href, onload: done, onerror: done})));

let ui = null; // the parts on show
let want = null; // what the URL asks for
let data = null; // {period, stats, error} on show
let reading = null; // {period, abort}

function parse(query) {
  const pick = (k, o, d) => Object.hasOwn(o, query.get(k)) ? query.get(k) : d;
  const sort = query.get("sort") || "";
  const page = Number(query.get("page"));
  return {period: pick("period", PERIODS, "week"), event: pick("event", EVENTS, "query"),
    sort: COLUMNS.some(c => c[0] === sort.replace(/^-/, "")) ? sort : "-count",
    page: Number.isInteger(page) && page > 1 ? page : 1};
}

function href(s) {
  const q = new URLSearchParams();
  if (s.period !== "week") q.set("period", s.period);
  if (s.event !== "query") q.set("event", s.event);
  if (s.sort !== "-count") q.set("sort", s.sort);
  if (s.page > 1) q.set("page", String(s.page));
  const qs = q.toString();
  return `#/stats${qs ? `?${qs}` : ""}`;
}

function read(period, signal) {
  const span = PERIODS[period][1];
  const since = span ? new Date(Date.now() - span).toISOString().replace(/\.\d+Z$/, "Z") : "";
  return api("stats", {signal, query: {since}});
}

// ---- the screen ----------------------------------------------------------------------------------

export async function render({el, query, signal}) {
  want = parse(query);
  ui = null;
  const [stats] = await pending(el, Promise.all([read(want.period, signal), styled()]), skeleton);
  data = {period: want.period, stats, error: null};
  build(el, signal);
  draw();
  poll(signal);
}

export function update({query}) {
  if (!ui) return false;
  want = parse(query);
  if (want.period !== data.period) load();
  draw();
  return true;
}

// The window asked for; what is on show stays (marked busy) until it comes.
async function load(quiet = false) {
  const period = want.period;
  if (reading?.period === period && !quiet) return;
  reading?.abort.abort();
  const abort = new AbortController();
  const stop = () => abort.abort();
  ui.signal.addEventListener("abort", stop);
  reading = {period, abort};
  if (!quiet) ui.root.setAttribute("aria-busy", "true");
  try {
    data = {period, stats: await read(period, abort.signal), error: null};
  } catch (e) {
    if (e.name === "AbortError") return;
    if (quiet) return; // a poll: the shell says when dredgr does not answer; the numbers stay
    data = {period, stats: null, error: e};
  } finally {
    ui?.signal.removeEventListener("abort", stop);
    if (reading?.abort === abort) reading = null;
  }
  if (!ui || want.period !== period) return;
  ui.root.removeAttribute("aria-busy");
  draw();
}

function poll(signal) {
  let timer = 0, at = Date.now();
  const run = () => {
    clearTimeout(timer);
    if (document.visibilityState === "visible" && !data.error) {
      at = Date.now();
      load(true);
    }
    timer = setTimeout(run, EVERY);
  };
  timer = setTimeout(run, EVERY);
  const onVisible = () => { if (document.visibilityState === "visible" && Date.now() - at >= EVERY) run(); };
  document.addEventListener("visibilitychange", onVisible);
  signal.addEventListener("abort", () => {
    clearTimeout(timer);
    document.removeEventListener("visibilitychange", onVisible);
  });
}

// A choice changed: the URL replaced (no history entry each), the first page.
function refine(change) {
  want = {...want, page: 1, ...change};
  history.replaceState(history.state, "", href(want));
  if (want.period !== data.period) load();
  draw();
}

// The two views of the history (also in history.js).
export const views = () => h("nav", {class: "view-tabs", "aria-label": "History views"},
  has("GET /history") ? h("a", {href: "#/history"}, "Entries") : null, h("a", {href: "#/stats", "aria-current": "page"}, "Stats"));

function segments(label, words, key) {
  const buttons = Object.entries(words).map(([k, w]) => {
    const b = h("button", {type: "button", class: "segment", "data-value": k}, w[0]);
    b.addEventListener("click", () => refine({[key]: k}));
    return b;
  });
  return {buttons, el: h("div", {class: "segmented", role: "group", "aria-label": label}, buttons)};
}

function table(cls, heads, body) {
  return h("table", {class: `table stats-table ${cls}`},
    h("colgroup", null, COLUMNS.map(c => h("col", {class: c[2].split(" ")[0]}))),
    h("thead", null, h("tr", null, heads)), h("tbody", null, body));
}

function build(el, signal) {
  const periods = segments("Period", PERIODS, "period");
  const events = segments("Event", EVENTS, "event");
  const heads = COLUMNS.map(([key, label, cls]) => {
    const b = h("button", {type: "button", class: "sort", title: TIPS[key] || null}, h("span", null, label), icon("sort", "sort-icon"));
    b.addEventListener("click", () => refine({sort: want.sort === `-${key}` ? key : key === "name" && want.sort !== key ? key : `-${key}`}));
    return h("th", {scope: "col", class: cls, "data-key": key}, b);
  });
  const appHeads = COLUMNS.map(([key, label, cls]) => h("th", {scope: "col", class: cls, title: TIPS[key] || null},
    key === "name" ? "App" : label));
  const ixBody = h("tbody");
  const ixTable = table("stats-ix", heads, []);
  ixTable.querySelector("tbody").replaceWith(ixBody);
  const appBody = h("tbody");
  const appTable = table("stats-apps", appHeads, []);
  appTable.querySelector("tbody").replaceWith(appBody);
  const root = h("div", {class: "stats"},
    views(),
    h("div", {class: "toolbar"}, periods.el, events.el, h("p", {class: "stats-window muted"})),
    h("div", {class: "stats-main"},
      h("dl", {class: "stats-figures"}),
      h("section", {class: "stats-part", "aria-labelledby": "stats-apps-title"},
        h("h2", {id: "stats-apps-title"}, "By app"), appTable),
      h("section", {class: "stats-part", "aria-labelledby": "stats-ix-title"},
        h("h2", {id: "stats-ix-title"}, "By indexer"), ixTable, h("nav", {class: "pager", "aria-label": "Pages"}))),
    h("div", {class: "ix-none", hidden: true}));
  el.replaceChildren(root);
  ui = {root, periods: periods.buttons, events: events.buttons, heads, ixBody, appBody, signal,
    window: root.querySelector(".stats-window"), main: root.querySelector(".stats-main"), figures: root.querySelector(".stats-figures"),
    apps: root.querySelector(".stats-part"), pager: root.querySelector(".pager"), none: root.querySelector(".ix-none")};
  signal.addEventListener("abort", () => {
    reading?.abort.abort();
    reading = null;
    if (ui?.root === root) ui = null;
  });
}

// ---- the numbers ---------------------------------------------------------------------------------

function ms(n) {
  if (n == null) return h("span", {class: "muted", title: "None worked"}, "–");
  return n < 1000 ? `${count(n)} ms` : n < 10_000 ? `${(n / 1000).toFixed(1)} s` : n < 120_000 ? `${Math.round(n / 1000)} s` : `${Math.round(n / 60_000)} min`;
}

const rate = s => s.count ? s.failed / s.count : 0;
const percent = r => r === 0 ? "0%" : r < 0.001 ? "<0.1%" : r < 0.1 ? `${(r * 100).toFixed(1)}%` : `${Math.round(r * 100)}%`;

// The sum of rows: counts added, the mean weighted by those that worked; a p95 cannot be summed.
function total(list) {
  let n = 0, failed = 0, sum = 0, ok = 0;
  for (const s of list) {
    n += s.count;
    failed += s.failed;
    if (s.averageMs != null) {
      sum += s.averageMs * (s.count - s.failed);
      ok += s.count - s.failed;
    }
  }
  return {count: n, failed, averageMs: ok ? Math.round(sum / ok) : null};
}

const BY = {
  name: (a, b) => a.name.localeCompare(b.name, "en"),
  count: (a, b) => a.s.count - b.s.count,
  failed: (a, b) => rate(a.s) - rate(b.s) || a.s.failed - b.s.failed,
  mean: (a, b) => a.s.averageMs - b.s.averageMs,
  p95: (a, b) => a.s.p95Ms - b.s.p95Ms,
};
const NULLABLE = {mean: "averageMs", p95: "p95Ms"};

function sorted(rows) {
  const desc = want.sort.startsWith("-");
  const key = want.sort.replace(/^-/, "");
  const by = BY[key];
  const k = NULLABLE[key];
  return rows.toSorted((a, b) => {
    if (k && (a.s[k] == null || b.s[k] == null)) return (a.s[k] == null) - (b.s[k] == null); // none worked: last either way
    return (desc ? by(b, a) : by(a, b)) || a.name.localeCompare(b.name, "en") || a.id - b.id;
  });
}

function draw() {
  for (const b of ui.periods) b.setAttribute("aria-pressed", String(b.dataset.value === want.period));
  for (const b of ui.events) b.setAttribute("aria-pressed", String(b.dataset.value === want.event));
  const [key, dir] = want.sort.startsWith("-") ? [want.sort.slice(1), "descending"] : [want.sort, "ascending"];
  for (const th of ui.heads) {
    const on = th.dataset.key === key;
    const arrow = on ? (dir === "ascending" ? "up" : "down") : "sort";
    if (on) th.setAttribute("aria-sort", dir);
    else th.removeAttribute("aria-sort");
    if (th.dataset.arrow !== arrow) {
      th.querySelector(".sort-icon").replaceWith(icon(arrow, "sort-icon"));
      th.dataset.arrow = arrow;
    }
  }
  const {stats, error} = data;
  const [, member, one, many] = EVENTS[want.event];
  const words = PERIODS[data.period][2];
  fill(ui.window, stats ? stats.since ? ["Since ", clock(stats.since)] : "All the history keeps" : null);
  const rows = stats ? stats.indexers.map(ix => ({id: ix.indexerId, name: ix.name, s: ix[member], sources: ix.sources}))
    .filter(r => r.s.count) : [];
  const apps = stats ? stats.sources.filter(a => a[member].count).toSorted((a, b) => b[member].count - a[member].count
    || a.source.localeCompare(b.source, "en")) : [];
  ui.main.hidden = !rows.length;
  ui.none.hidden = !!rows.length;
  if (error) {
    const retry = h("button", {type: "button", class: "btn"}, h("span", null, "Try again"));
    retry.addEventListener("click", () => load());
    fill(ui.none, h("h2", null, "Stats could not be loaded"), h("p", {dir: "auto"}, error.kind === "unreachable" ? "dredgr is not answering." : error.message), retry);
  } else if (!rows.length) {
    const asked = stats.indexers.length > 0;
    const wider = data.period === "all" ? null : h("button", {type: "button", class: "btn"}, h("span", null, "Show all"));
    wider?.addEventListener("click", () => refine({period: "all"}));
    fill(ui.none, asked ? h("p", null, `No ${many} in ${words}.`)
      : [h("h2", null, data.period === "all" ? "Nothing asked yet" : `Nothing asked in ${words}`),
        h("p", {class: "muted"}, "Searches, RSS syncs and grabs sent to your indexers are counted here.")],
      // As History's: nothing asked leads to Search, the one way to make an entry here; a shorter
      // period also offers all (whether older entries exist is not known before asking).
      h("p", {class: "empty-actions"}, asked || !has("GET /search") ? null : h("a", {class: "btn primary", href: "#/search"}, h("span", null, "Search")), wider));
  }
  if (!rows.length) return;

  const all = total(rows.map(r => r.s));
  const figure = (label, value, tip) => h("div", {class: "stats-figure", title: tip || null}, h("dt", null, label), h("dd", null, value));
  fill(ui.figures,
    figure(many[0].toUpperCase() + many.slice(1), count(all.count)),
    figure("Failed", [h("span", {class: "muted"}, `${count(all.failed)} · `), percent(rate(all))]), // as a row's
    figure("Mean", ms(all.averageMs), TIPS.mean),
    figure("Indexers used", count(rows.length), `Indexers with a ${one} in ${words}`));

  ui.apps.hidden = !apps.length;
  fill(ui.appBody, apps.map(a => line(a.source ? h("bdi", null, a.source) : h("span", {class: "muted", title: "Requests without a User-Agent"}, "Not named"),
    a[member], null, null)));

  const pages = Math.ceil(rows.length / PAGE);
  const page = Math.min(want.page, pages);
  const shown = sorted(rows).slice((page - 1) * PAGE, page * PAGE);
  const linked = has("GET /history");
  fill(ui.ixBody, shown.map(r => line(has("GET /indexers") ? h("a", {class: "row-link", href: `#/indexers/${r.id}`, title: r.name}, h("bdi", null, r.name))
    : h("bdi", {title: r.name}, r.name), r.s, linked ? r : null, r.sources)));
  ui.pager.hidden = pages < 2;
  const to = (p, text, rel) => p < 1 || p > pages ? h("span", {class: "btn", "aria-disabled": "true"}, text)
    : h("a", {class: "btn", href: href({...want, page: p}), rel}, text);
  fill(ui.pager, to(page - 1, "Previous", "prev"),
    h("span", {class: "muted"}, `${count((page - 1) * PAGE + 1)}–${count((page - 1) * PAGE + shown.length)} of ${plural(rows.length, "indexer")}`),
    to(page + 1, "Next", "next"));
}

// A row: its name, the count (to its entries, the apps that asked in the tooltip), the failed share
// and how many (to the failures), the mean and p95 time.
function line(name, s, ix, sources) {
  const tip = sources?.filter(a => a[EVENTS[want.event][1]].count)
    .map(a => `${a.source || "Not named"} ${count(a[EVENTS[want.event][1]].count)}`).join(" · ") || null;
  const to = (q, text, t) => ix ? h("a", {href: `#/history?${new URLSearchParams({in: ix.id, event: want.event, ...q})}`, title: t}, text)
    : h("span", {title: t}, text);
  return h("tr", null,
    h("td", {class: "c-name"}, name),
    h("td", {class: "c-count num"}, to({}, count(s.count), tip)),
    // Every one failed: the red dot, so a dead indexer does not read as a quiet one.
    h("td", {class: "c-failed num"}, s.failed ? to({ok: "no"}, [s.failed === s.count ? icon("error") : null,
      h("span", {class: "muted"}, `${count(s.failed)} · `), percent(rate(s))])
      : h("span", {class: "muted"}, "0")),
    h("td", {class: "c-mean num"}, ms(s.averageMs)),
    h("td", {class: "c-p95 num"}, ms(s.p95Ms)));
}

function skeleton() {
  const bar = () => h("span", {class: "skeleton-bar"});
  return h("div", {class: "stats", "aria-busy": "true"},
    views(),
    h("div", {class: "toolbar"}, h("div", {class: "segmented skeleton-box stats-skel-period"}), h("div", {class: "segmented skeleton-box stats-skel-event"}),
      h("p", {class: "stats-window muted"}, "\u00a0")),
    h("div", {class: "stats-main"},
      h("div", {class: "stats-figures skeleton-box"}),
      h("section", {class: "stats-part"}, h("h2", null, "By app"),
        table("stats-apps", COLUMNS.map(c => h("th", {scope: "col", class: c[2]}, c[0] === "name" ? "App" : c[1])),
          Array.from({length: 2}, () => h("tr", null, COLUMNS.map(c => h("td", {class: c[2]}, bar()))))))));
}

// The palette: the other periods and events, the entries.
export function commands() {
  if (!ui) return [];
  const out = [];
  for (const [k, w] of Object.entries(PERIODS)) if (k !== want.period)
    out.push({label: `Stats over ${w[2]}`, keywords: "period day week month all", group: "View", run: () => refine({period: k})});
  for (const [k, w] of Object.entries(EVENTS)) if (k !== want.event)
    out.push({label: `Stats of ${w[3]}`, keywords: "event searches rss grabs", group: "View", run: () => refine({event: k})});
  if (has("GET /history")) out.push({label: "History entries", keywords: "history list log", group: "View", run: () => { location.hash = "#/history"; }});
  return out;
}
