// Settings, Definitions (GUI.md screen 10, U-39; #/settings/definitions): where the upstream
// definitions come from (the `definitionsUrl` setting) and how their refresh went (GET
// /definition-refresh) with Refresh now (POST), and the files of the definition folders (GET
// /definition-files): those not offered first, with why. The files are not paged by the API (a few
// hundred): at most 100 rows show, a filter by id narrows them. The URL holds the filter
// (?show=all|offered&q=...).
// The folders' common part is said once over the list; a row shows its path under it (the whole in
// its title), and a refusal's reason without the path it starts with: line and field, then the
// loader's words, a quoted selector or filter in a one-line block that scrolls (U-51).

import {api} from "../api.js";
import {h, fill, icon, when, count, plural, path} from "../dom.js";
import {has} from "../openapi.js";
import {toast} from "../toast.js";
import {tabs, watch, urlProblem, loading} from "./settings.js";
import {settingsForm} from "./settings-form.js";

const ROWS = 100;
const STATE = {
  refused: ["Refused", "error", "dredgr's loader refuses it: its id is not offered."],
  dropped: ["Dropped", "warning", "Its source holds it no more: kept while an indexer uses it."],
  hidden: ["Hidden", "off", "A file of the same id in an earlier folder is used instead."], // its reason: that file
  offered: ["Offered", "ok", ""],
};
const SHOW = {problems: "Not offered", offered: "Offered", all: "All"};

let ui = null;
let files = null; // DefinitionFile[] or null (not read)
let base = ""; // the folders' common part, up to its last "/" ("" when they share none)
let want = {show: "problems", q: ""};

const parse = query => ({show: SHOW[query?.get("show")] ? query.get("show") : "problems", q: query?.get("q") || ""});

export async function render({el, query, signal}) {
  ui = null;
  want = parse(query);
  const [refresh, s, list] = await loading(el, Promise.all([has("GET /definition-refresh") ? api("definition-refresh", {signal}) : null,
    has("GET /settings") ? api("settings", {signal}) : null, has("GET /definition-files") ? api("definition-files", {signal}) : null]), "definitions");
  files = list;
  const status = h("div", {class: "set-section"});
  const source = s ? settingsForm(s, [{rows: [{name: "definitionsUrl", label: "Definitions source", kind: "text", mono: true,
    placeholder: "https://…/package.zip", check: urlProblem,
    hint: "A zip archive of definition files, asked for every 24 h with what it holds kept meanwhile; Prowlarr's by default. Empty: none are downloaded."}]}],
  "def", () => reread(signal)) : null;
  const list_ = h("section", {class: "set-section", "aria-labelledby": "def-files-title"});
  fill(el, h("div", {class: "set-page"}, tabs("definitions"), h("div", {class: "set"},
    h("section", {class: "set-section", "aria-labelledby": "def-source-title"},
      h("div", {class: "set-section-head"}, h("h2", {id: "def-source-title"}, "Source")), refresh ? status : null, source?.el),
    files ? list_ : null)));
  ui = {status, list: list_, signal};
  if (source) watch(source, signal);
  if (refresh) drawRefresh(refresh);
  if (files) buildFiles();
}

export function update({params, query}) {
  if (!ui || params.length) return false;
  want = parse(query);
  if (files) drawFiles();
  return true;
}

export function commands() {
  return ui?.refresh && !ui.busy ? [{label: "Refresh the definitions now", keywords: "download update source", run: () => ui.refresh.click()}] : [];
}

// A new source is asked at once: its outcome shows a moment later.
async function reread(signal) {
  if (!has("GET /definition-refresh")) return;
  try {
    const r = await api("definition-refresh", {signal});
    if (ui) drawRefresh(r);
  } catch (e) { /* the shell says when dredgr does not answer */ }
}

const fact = (label, value) => h("div", {class: "fact"}, h("dt", null, label), h("dd", null, value));

function drawRefresh(r) {
  const failed = r.outcome === "failed";
  const [word, dot, reason] = !r.source ? ["No source", "off", "No definitions are downloaded: only the folders' own files are offered."]
    : failed ? ["Refresh failed", "error", r.error || "No reason given."]
    : r.outcome === "installed" ? ["Updated", "ok", `${plural(r.written, "definition")} written, ${count(r.removed)} removed${r.kept ? `, ${count(r.kept)} kept for the indexers that use them` : ""}.`]
    : r.outcome === "unchanged" ? ["Up to date", "ok", "The source has nothing new since the last download."]
    : r.checked ? ["Downloaded", "ok", "Not asked since dredgr started."] : ["Not downloaded yet", "notice", "The source is asked soon after a start."];
  const button = r.source && has("POST /definition-refresh") ? h("button", {type: "button", class: "btn", id: "def-refresh"},
    ui.busy ? [h("span", {class: "spinner", "aria-hidden": "true"}), h("span", null, "Refreshing…")] : h("span", null, "Refresh now")) : null;
  if (ui.busy) button?.setAttribute("aria-disabled", "true");
  button?.addEventListener("click", () => run(button));
  ui.refresh = button;
  fill(ui.status, h("div", {class: "set-refresh"},
    h("section", {class: `detail-status tone-${failed ? "danger" : dot === "ok" ? "ok" : "off"}`, "aria-label": "Status", "aria-live": "polite"},
      h("p", {class: `status ${failed ? "danger" : dot === "ok" ? "ok" : "off"}`}, icon(dot), h("strong", null, word)),
      h("p", {class: `reason${failed ? "" : " quiet"}`, dir: "auto"}, reason),
      h("p", {class: "status-times muted"}, r.lastTry ? ["Last asked ", when(r.lastTry)] : "Not asked since dredgr started",
        failed && r.failures > 1 ? ` · ${plural(r.failures, "failure")} in a row` : null)),
    button ? h("div", {class: "detail-buttons"}, button) : null),
  r.checked || r.lastModified || r.next ? h("dl", {class: "facts set-facts"},
    r.checked ? fact("Holds", [plural(r.definitions, "definition"), h("span", {class: "muted"}, " · downloaded "), when(r.checked)]) : null,
    r.lastModified ? fact("Source's date", h("span", {class: "mono"}, r.lastModified)) : null,
    r.next ? fact("Next ask", when(r.next)) : null) : null);
}

async function run(button) {
  if (ui.busy) return;
  ui.busy = true;
  const signal = ui.signal;
  fill(button, h("span", {class: "spinner", "aria-hidden": "true"}), h("span", null, "Refreshing…"));
  button.setAttribute("aria-disabled", "true");
  let r = null;
  try {
    r = await api("definition-refresh", {method: "POST"});
  } catch (e) {
    if (e.kind === "unauthorized") return;
    toast("The definitions were not refreshed", {tone: "danger", detail: e.kind === "unreachable" ? "dredgr is not answering." : e.problem?.detail || String(e.message)});
  } finally {
    if (ui) ui.busy = false;
  }
  if (!r) return reread(signal);
  toast(r.outcome === "failed" ? "The refresh failed" : r.outcome === "installed" ? `Definitions updated: ${plural(r.written, "file")} written.` : "The definitions are up to date.",
    {tone: r.outcome === "failed" ? "danger" : "ok", detail: r.outcome === "failed" ? r.error || "" : ""});
  if (!ui || signal.aborted) return;
  drawRefresh(r);
  if (r.outcome === "installed" && has("GET /definition-files")) {
    try {
      files = await api("definition-files", {signal});
      drawFiles();
    } catch (e) { /* kept as it was */ }
  }
  ui.refresh?.focus();
}

// ---- the files ----------------------------------------------------------------------------------

function buildFiles() {
  const by = Object.fromEntries(Object.keys(STATE).map(k => [k, 0]));
  for (const f of files) by[f.state] = (by[f.state] || 0) + 1;
  base = files.reduce((b, f) => { while (b && !f.file.startsWith(b)) b = b.length > 1 ? b.slice(0, b.lastIndexOf("/", b.length - 2) + 1) : ""; return b; },
    files[0]?.file.slice(0, files[0].file.lastIndexOf("/") + 1) || "");
  if (base.length < 2) base = "";
  const segs = Object.entries(SHOW).map(([k, label]) => {
    const b = h("button", {type: "button", class: "segment", "data-value": k}, label, " ", h("span", {class: "seg-count"}));
    b.addEventListener("click", () => refine({show: k}));
    return b;
  });
  const q = h("input", {type: "search", id: "def-q", class: "input", placeholder: "Filter by id", "aria-label": "Filter by id",
    "aria-keyshortcuts": "/", autocomplete: "off", spellcheck: "false", value: want.q});
  q.addEventListener("input", () => refine({q: q.value.trim()}));
  const tbody = h("tbody");
  const more = h("p", {class: "muted", "aria-live": "polite"});
  fill(ui.list, h("div", {class: "set-section-head"}, h("h2", {id: "def-files-title"}, "Files"),
    h("p", {class: "muted set-wrap"}, plural(files.length, "file"), " in ", base ? path(base) : "the definition folders", ": ",
      Object.keys(STATE).filter(k => by[k]).map(k => `${count(by[k])} ${STATE[k][0].toLowerCase()}`).join(", "), ".")),
  h("div", {class: "toolbar set-toolbar"}, h("div", {class: "segmented", role: "group", "aria-label": "Show"}, segs),
    h("div", {class: "filter-box"}, q, h("kbd", {class: "key-hint", "aria-hidden": "true"}, "/"))),
  h("table", {class: "table def-table"}, h("thead", null, h("tr", null, h("th", {scope: "col", class: "c-def"}, "Definition"),
    h("th", {scope: "col", class: "c-state"}, "State"), h("th", {scope: "col", class: "c-why"}, "Why"))), tbody), more);
  ui.files = {segs, q, tbody, more};
  // "/" focuses the filter, as on every list with one (Indexers, the picker, Search).
  const onKey = e => {
    const t = e.target;
    if (e.key !== "/" || e.defaultPrevented || e.ctrlKey || e.metaKey || e.altKey || !q.isConnected
      || t instanceof HTMLElement && (t.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(t.tagName))
      || document.querySelector("dialog[open], :popover-open")) return;
    e.preventDefault();
    q.focus();
    q.select();
  };
  document.addEventListener("keydown", onKey);
  ui.signal.addEventListener("abort", () => document.removeEventListener("keydown", onKey));
  drawFiles();
}

function refine(change) {
  want = {...want, ...change};
  const p = new URLSearchParams();
  if (want.show !== "problems") p.set("show", want.show);
  if (want.q) p.set("q", want.q);
  history.replaceState(history.state, "", `#/settings/definitions${p.size ? `?${p}` : ""}`);
  drawFiles();
}

function drawFiles() {
  const {segs, q, tbody, more} = ui.files;
  for (const b of segs) b.setAttribute("aria-pressed", String(b.dataset.value === want.show));
  if (q.value.trim() !== want.q) q.value = want.q;
  const needle = want.q.toLowerCase();
  const order = Object.keys(STATE);
  const found = files.filter(f => !needle || f.id.toLowerCase().includes(needle));
  // The counts are of what the filter finds.
  for (const b of segs) fill(b.lastChild, count(found.filter(f => b.dataset.value === "all" || (b.dataset.value === "offered") === (f.state === "offered")).length));
  const hit = found.filter(f => want.show === "all" || (want.show === "offered") === (f.state === "offered"))
    .sort((a, b) => order.indexOf(a.state) - order.indexOf(b.state) || a.id.localeCompare(b.id));
  fill(tbody, hit.slice(0, ROWS).map(f => {
    const [word, dot] = STATE[f.state] || [f.state, "off"];
    // Narrow, the Why column goes: the reason under the file instead.
    return h("tr", null,
      h("td", {class: "c-def"}, h("span", {class: "mono"}, f.id), h("span", {class: "def-file muted", title: f.file}, path(short(f.file))),
        h("div", {class: "def-why def-why-under", dir: "auto"}, why(f))),
      h("td", {class: "c-state"}, h("span", {class: "status"}, icon(dot), h("span", null, word))),
      h("td", {class: "c-why"}, h("div", {class: "def-why", dir: "auto"}, why(f))));
  }));
  fill(more, !hit.length ? (needle ? "No file's id holds that." : want.show === "problems" ? "Every file is offered." : "No files.")
    : hit.length > ROWS ? `Showing ${count(ROWS)} of ${count(hit.length)}: filter by id to find one.` : "");
}

const short = file => base && file.startsWith(base) ? file.slice(base.length) : file;

// A file's reason as a reader wants it: a hidden one names the file used instead; a refusal's
// errors (one a line, each "<file>: line N (field): words") lose the path, keep line and field in
// mono, and a quoted selector or filter longer than a few words goes in a block that scrolls.
function why(f) {
  if (f.state === "hidden" && f.reason) return h("p", null, path(short(f.reason)), " is used instead.");
  const text = f.reason || STATE[f.state]?.[2];
  if (!text) return h("span", {class: "muted"}, "—");
  return text.split("\n").map(line => {
    line = line.startsWith(`${f.file}: `) ? line.slice(f.file.length + 2) : line;
    const m = /^line (\d+) \(([^)]*)\): /.exec(line);
    if (m) line = line.slice(m[0].length);
    const words = line.replace(/^\p{Ll}/u, c => c.toUpperCase()).split(/`([^`]*)`/).map((t, i) => !(i % 2) ? t
      : t.length > 40 ? h("code", {class: "def-code", tabindex: "0", title: t}, t) : h("code", null, t));
    return h("p", null, m ? h("span", {class: "def-where mono muted"}, `Line ${m[1]} · ${m[2]}`) : null, words);
  });
}
