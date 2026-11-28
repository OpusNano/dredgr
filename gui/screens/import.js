// First run (docs/GUI.md screen 3; G3a, U-13): Prowlarr's backup imported through POST /import, and
// the report of what came over. Not in the navigation: the Indexers empty state and the palette
// lead here.
//
// #/import is the picker (a file chosen or dropped is sent at once: the import is all or nothing
// and refused into a dredgr that holds anything, so there is nothing to confirm); #/import/report
// the last report. The API gives the report once, so it is kept in localStorage (`dredgr.import`)
// with the file's name and the time. The import is not tied to the screen: leaving the page's
// screen does not cancel it, and the report shows when it ends if the screen is back by then.

import {api, ApiError} from "../api.js";
import {h, icon, fill, clock, when, count, plural} from "../dom.js";
import {toast} from "../toast.js";
import {has} from "../openapi.js";

export const title = "Import from Prowlarr";

const KEY = "dredgr.import";
const LIMIT = 268435456; // POST /import's documented limit (256 MiB)
const CLI = "dredgr import <backup.zip> --config <file>";

let job = null; // {file, done: promise} while an import runs
let ui = null; // the picker's parts while it shows
let missed = null; // [error, file] of an import that failed while the screen was elsewhere

function kept() {
  try {
    const k = JSON.parse(localStorage.getItem(KEY) || "null");
    return k && k.report && Array.isArray(k.report.notes) ? k : null;
  } catch (e) { return null; }
}

// As Search writes a release's size (U-45): a decimal only under 100.
const size = n => n >= 1048576 ? `${n < 104857600 ? (n / 1048576).toFixed(1) : Math.round(n / 1048576)} MiB`
  : n >= 1024 ? `${Math.round(n / 1024)} KiB` : plural(n, "byte");

// Its styles (import.css), before anything shows: no shift once they arrive.
let sheet = null;
const styled = () => sheet ||= new Promise(done => document.head.append(h("link", {rel: "stylesheet",
  href: new URL("../import.css", import.meta.url).href, onload: done, onerror: done})));

export async function render({el, params, signal}) {
  await styled();
  if (params[0] === "report") return report(el);
  if (params.length) {
    fill(el, h("div", {class: "state"}, h("p", null, "There is no page at ", h("code", null, location.hash), "."),
      h("a", {class: "btn primary", href: "#/import"}, "Import from Prowlarr")));
    return;
  }
  // An indexer of dredgr's own (not the config file's) makes dredgr refuse an import: said before
  // a file is chosen. Apps, tags and sync profiles also do; dredgr's 409 names them.
  let own = 0;
  try {
    own = (await api("indexers", {signal})).filter(ix => ix.source !== "file").length;
  } catch (e) {
    if (e.name === "AbortError" || e.kind === "unauthorized") throw e;
  }
  picker(el, signal, own);
}

/** The palette's actions here. */
export function commands() {
  if (!ui?.choose.isConnected || job) return [];
  return [{label: "Choose Prowlarr's backup…", keywords: "import file zip", run: () => ui.input.click()}];
}

// ---- the picker -----------------------------------------------------------------------------------

function picker(el, signal, own) {
  const input = h("input", {type: "file", accept: ".zip,application/zip", hidden: true, id: "import-file"});
  // dredgr known not to be empty (U-47): the way on is the notice's, the file stays a second choice.
  const choose = h("button", {type: "button", class: own ? "btn" : "btn primary", "aria-describedby": "import-hint"},
    h("span", null, "Choose backup file…"));
  const zone = h("div", {class: "drop"},
    h("p", {class: "drop-words"}, "Drop Prowlarr's backup here, or"),
    choose,
    h("p", {id: "import-hint", class: "muted"}, "The .zip from Prowlarr: System → Backup. At most 256\u00a0MiB."), input);
  const status = h("p", {class: "import-status", role: "status"});
  const problem = h("div", {class: "import-problem", role: "alert"});
  // Said before a file is chosen; a refusal under the zone then says it again with dredgr's words,
  // so this one goes (U-46: two boxes saying one thing).
  const notice = own ? h("p", {class: "import-notice"}, icon("warning"), h("span", null,
    `dredgr already has ${plural(own, "indexer")}, so it would refuse the import. Import into a new dredgr (a new data directory).`,
    h("a", {class: "btn primary", href: "#/indexers"}, "Go to Indexers"))) : null;
  const last = kept();
  fill(el, h("div", {class: "import"},
    h("p", {class: "lead"}, "Bring Prowlarr's indexers, apps, tags, sync profiles, proxies, webhooks and settings into dredgr in one go."),
    h("ul", {class: "import-facts"},
      h("li", null, "dredgr must have no indexers, apps, tags, sync profiles, proxies or webhooks yet."),
      h("li", null, "If dredgr refuses the backup, nothing changes."),
      h("li", null, "The apps are not changed until their next sync.")),
    notice, zone,
    own || !has("POST /indexers") ? null : h("p", {class: "muted"}, "No backup from Prowlarr? ", h("a", {href: "#/add"}, "Add an indexer"), " instead."),
    status, problem,
    last ? h("p", {class: "muted import-last"}, "Last import in this browser: ", clock(last.at), " · ",
      h("a", {href: "#/import/report"}, "View its report")) : null));
  ui = {input, choose, zone, status, problem, notice};

  choose.addEventListener("click", () => input.click());
  input.addEventListener("change", () => {
    const f = input.files[0];
    input.value = ""; // the same file chosen again is a change too
    if (f) start(f);
  });
  // A file dropped anywhere on the page is taken here; the browser would otherwise open it and
  // leave the GUI.
  let depth = 0;
  const over = e => {
    if (!e.dataTransfer?.types.includes("Files")) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = job ? "none" : "copy";
  };
  const enter = e => { if (e.dataTransfer?.types.includes("Files")) { depth++; zone.classList.add("over"); } };
  const leave = () => { if (--depth <= 0) { depth = 0; zone.classList.remove("over"); } };
  const drop = e => {
    if (!e.dataTransfer?.types.includes("Files")) return;
    e.preventDefault();
    depth = 0;
    zone.classList.remove("over");
    const files = [...e.dataTransfer.files];
    if (job || !files.length) return;
    if (files.length > 1) return refuse("Drop one file: Prowlarr's backup .zip.");
    start(files[0]);
  };
  const opts = {signal};
  document.addEventListener("dragover", over, opts);
  document.addEventListener("dragenter", enter, opts);
  document.addEventListener("dragleave", leave, opts);
  document.addEventListener("drop", drop, opts);
  signal.addEventListener("abort", () => { if (ui?.input === input) ui = null; });
  if (job) busy(job.file);
  else if (missed) {
    failed(...missed);
    missed = null;
  }
}

function busy(file) {
  if (!ui) return;
  ui.choose.disabled = true;
  ui.choose.setAttribute("aria-disabled", "true");
  fill(ui.choose.lastChild, "Importing…");
  fill(ui.status, "Importing ", h("bdi", null, file.name), ` (${size(file.size)})…`);
  fill(ui.problem);
}

function idle() {
  if (!ui) return;
  ui.choose.disabled = false;
  ui.choose.removeAttribute("aria-disabled");
  fill(ui.choose.lastChild, "Choose backup file…");
  fill(ui.status);
}

/** A refusal under the drop zone: what went wrong, the detail, and the ways on. */
function refuse(head, detail, ...ways) {
  if (!ui) return;
  idle();
  if (ui.notice) ui.notice.hidden = true;
  fill(ui.problem, icon("error"), h("div", null,
    h("p", {class: "problem-head"}, head),
    detail ? h("p", {class: "problem-detail"}, detail) : null,
    ways.length ? h("p", {class: "problem-ways"}, ways) : null));
}

async function start(file) {
  // What dredgr would refuse anyway, said before sending.
  if (!/\.zip$/i.test(file.name) && !/zip/.test(file.type)) {
    return refuse(["“", h("bdi", null, file.name), "” is not a .zip file."], "Choose the .zip Prowlarr's backup made.");
  }
  if (file.size === 0) return refuse(["“", h("bdi", null, file.name), "” is empty."], "Choose the .zip Prowlarr's backup made.");
  if (file.size > LIMIT) {
    return refuse(["“", h("bdi", null, file.name), `” is ${size(file.size)}: the import takes at most 256 MiB.`],
      ["Import it from the command line, with dredgr stopped: ", h("code", null, CLI)]);
  }
  const mine = job = {file, done: null};
  busy(file);
  try {
    const r = await (mine.done = api("import", {method: "POST", body: file, type: "application/zip"}));
    const entry = {at: new Date().toISOString(), file: file.name, size: file.size, report: r};
    try { localStorage.setItem(KEY, JSON.stringify(entry)); } catch (e) { /* shown once, below */ }
    job = null;
    if (ui) {
      ui = null;
      location.replace("#/import/report");
    } else {
      toast(`Imported from Prowlarr: ${plural(r.indexers, "indexer")}, ${plural(r.apps, "app")}.`,
        {action: {label: "View the report", run: () => { location.hash = "#/import/report"; }}});
    }
  } catch (e) {
    job = null;
    if (e instanceof ApiError && e.kind === "unauthorized") return; // the gate shows
    if (ui) return failed(e, file);
    missed = [e, file];
    toast("The import from Prowlarr failed", {tone: "danger",
      action: {label: "See why", run: () => { location.hash = "#/import"; }}});
  }
}

function failed(e, file) {
  const detail = e instanceof ApiError ? e.problem?.detail || null : String(e?.message || e);
  const again = () => {
    const b = h("button", {type: "button", class: "btn"}, h("span", null, "Try again"));
    b.addEventListener("click", () => start(file));
    return b;
  };
  const indexers = () => h("a", {class: "btn", href: "#/indexers"}, "Go to Indexers");
  if (!(e instanceof ApiError)) return refuse("The import failed.", detail, again());
  switch (e.kind === "unreachable" ? 0 : e.status) {
    case 0: return refuse("dredgr is not answering.",
      "The import happens completely or not at all: once dredgr answers, Indexers shows whether it did.", again(), " ", indexers());
    case 400: return refuse("dredgr cannot read this backup.", detail);
    // The way out first; what dredgr holds (its detail names every one) folded away (U-47).
    case 409: return refuse("dredgr is not empty, so nothing was imported.",
      ["Import into a dredgr without indexers, apps, tags, sync profiles, proxies or webhooks: a new data directory, or delete them first.",
        detail ? h("details", {class: "problem-more"}, h("summary", null, "What dredgr holds"), h("span", {dir: "auto"}, detail)) : null], indexers());
    case 413: return refuse("The file is larger than the import takes.", detail,
      ["Import it from the command line, with dredgr stopped: ", h("code", null, CLI)]);
    case 502: return refuse("The definitions the backup needs could not be downloaded, so nothing was imported.", detail, again());
    case 503: return refuse("dredgr's store has stopped, so nothing was imported.", detail, again());
    default: return refuse(e.problem?.title || `The import failed (HTTP ${e.status}).`, detail, again());
  }
}

// ---- the report ---------------------------------------------------------------------------------

const SETTINGS = {
  listen: "Address", urlBase: "URL base", certificateValidation: "Certificate validation", historyDays: "History kept, days",
  backupIntervalDays: "Backup every, days", backupRetentionDays: "Backups kept, days", globalProxy: "Global proxy",
  deadlineSeconds: "Deadline, seconds", definitionsUrl: "Definitions source", logLevel: "Log level", backupFolder: "Backup folder",
};
const NEXT_START = new Set(["listen", "urlBase"]); // ImportedSetting.inUse: these from the next start

// The global proxy's value is its stored JSON; said in words when it reads as one.
function settingValue(name, value) {
  if (name === "globalProxy") {
    try {
      const p = JSON.parse(value);
      if (p && typeof p === "object" && p.host) {
        const bits = [`${p.kind || "proxy"} ${p.host}${p.port ? ":" + p.port : ""}`];
        if (p.username) bits.push(`as ${p.username}`);
        if (Array.isArray(p.bypass) && p.bypass.length) bits.push(`bypassing ${p.bypass.join(", ")}`);
        if (p.bypass_local) bits.push("and local addresses");
        return h("span", {title: value}, bits.join(", ").replace(", and local", " and local"));
      }
    } catch (e) { /* shown as stored */ }
  }
  return h("span", {class: "mono"}, value);
}

// dredgr's words, starting with a capital.
const sentence = t => t ? t[0].toUpperCase() + t.slice(1) : t;

function report(el, entry = kept()) {
  if (!entry) {
    fill(el, h("div", {class: "state"}, h("h2", null, "No import report in this browser"),
      h("p", {class: "muted"}, "The report shows here after an import from this browser."),
      h("a", {class: "btn primary", href: "#/import"}, "Import from Prowlarr")));
    return;
  }
  const r = entry.report;
  const notes = {notImported: [], changed: []};
  for (const n of r.notes) (notes[n.outcome] || notes.changed).push(n);
  const overridden = new Set(r.notes.map(n => /^setting (\S+)$/.exec(n.subject)?.[1]).filter(Boolean));
  const counts = [
    ["Indexers", r.indexers], ["Apps", r.apps], ["Tags", r.tags], ["Sync profiles", r.syncProfiles],
    ["Proxies", r.proxies], ["Webhooks", r.webhooks],
  ];
  const later = [
    `Apps are not synced yet: each is at its next scheduled sync, which takes over the ${plural(r.appEntries, "indexer entry", "indexer entries")} Prowlarr made in them.`,
  ];
  if (r.apiKey) later.push("Prowlarr's API key is stored. Unless the config file or DREDGR_API_KEY sets a key (a note then says so), dredgr uses Prowlarr's from its next start, and this browser asks for it.");
  const waiting = r.settings.filter(s => !s.inUse && NEXT_START.has(s.name) && !overridden.has(s.name));
  if (waiting.length) later.push(`From dredgr's next start: ${waiting.map(s => `${SETTINGS[s.name]} ${s.value}`).join(", ")}.`);
  if (r.sessions) later.push(`${plural(r.sessions, "login session")} taken over: those indexers search without logging in again until the site ends the session.`);
  if (r.uses) later.push(`${plural(r.uses, "query or grab", "queries and grabs")} of the last day count against the indexers' limits.`);

  const noteList = (list, cls) => h("ul", {class: "notes"}, list.map(n => h("li", {class: "note"},
    h("span", {class: `note-subject ${cls}`}, h("bdi", null, n.subject)), h("span", {class: "note-why"}, sentence(n.why)))));
  const sections = [];
  if (notes.notImported.length) {
    sections.push(h("section", {class: "panel", "aria-labelledby": "notes-not"},
      h("h2", {id: "notes-not", class: "panel-title"}, "Not imported ", h("span", {class: "muted count"}, count(notes.notImported.length))),
      noteList(notes.notImported, "")));
  }
  if (notes.changed.length) {
    sections.push(h("section", {class: "panel", "aria-labelledby": "notes-changed"},
      h("h2", {id: "notes-changed", class: "panel-title"}, "Imported with a difference ", h("span", {class: "muted count"}, count(notes.changed.length))),
      noteList(notes.changed, "")));
  }
  if (r.settings.length) {
    sections.push(h("section", {class: "panel", "aria-labelledby": "import-settings"},
      h("h2", {id: "import-settings", class: "panel-title"}, "Settings ", h("span", {class: "muted count"}, count(r.settings.length))),
      h("dl", {class: "facts"}, r.settings.map(s => h("div", {class: "fact"},
        h("dt", null, SETTINGS[s.name] || s.name),
        h("dd", {class: "setting"}, settingValue(s.name, s.value),
          s.inUse ? h("span", {class: "setting-use muted"}, "In use")
            : h("span", {class: "setting-use"}, overridden.has(s.name) ? "Config file's in use"
              : NEXT_START.has(s.name) ? "From the next start" : "Not in use")))))));
  }
  fill(el, h("div", {class: "import-report"},
    h("div", {class: "report-head"},
      h("p", {class: "report-done"}, icon("ok"), h("span", null, "Import complete")),
      h("p", {class: "muted"}, "From ", h("bdi", null, entry.file), ", ", when(entry.at), ".")),
    h("dl", {class: "counts"}, counts.map(([label, n]) => h("div", {class: "count-box"}, h("dt", null, label), h("dd", null, count(n))))),
    h("ul", {class: "report-next"}, later.map(t => h("li", null, t))),
    h("p", {class: "report-actions"}, h("a", {class: "btn primary", href: "#/indexers"}, "Go to Indexers")),
    sections));
}
