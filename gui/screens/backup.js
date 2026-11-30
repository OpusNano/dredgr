// Settings, Backups (GUI.md screen 10, U-39; #/settings/backup): a backup made now and saved by the
// browser (GET /backup, read with the key in its header, never in a link), the scheduled backups'
// settings, and a restore (POST /restore): asked first (it replaces everything dredgr holds), then
// its report while dredgr starts again with it, until the new process answers. The backups' folder
// (V12-f2): the schedule's status, a backup made into it now (POST /backups), the failed-backup health
// issue as Health shows it, and its backups (GET /backups), newest first, each saved the same way
// (GET /backups/{name}), restored by name (POST /backups/{name}/restore) or deleted, asked first.

import {api, ApiError, watch as listen} from "../api.js";
import {h, fill, icon, clock, when, count, plural} from "../dom.js";
import {read, issueList} from "../health.js";
import {has} from "../openapi.js";
import {toast} from "../toast.js";
import {tabs, watch, problemBox, loading, said} from "./settings.js";
import {settingsForm} from "./settings-form.js";

// listing.js's question, read when asked (off the first load, as live.js through api.js's watch).
const ask = (...a) => import("./listing.js").then(m => m.ask(...a));
const describe = e => e.kind === "unreachable" ? "dredgr is not answering." : e.problem?.detail || e.problem?.title || String(e.message || e);

const LIMIT = 268435456; // POST /restore's documented limit (256 MiB)
const CLI = "dredgr restore <backup.zip> --config <file>";
const WAIT = 120_000; // how long a restart is awaited before saying so

let ui = null;
let drops = null; // the drop listeners' AbortController
let job = null; // {file, phase: "sending" | "restarting" | "back" | "slow", report} of the restore under way or last done

// As Search writes a release's size (U-45): a decimal only under 100.
const size = n => n >= 1048576 ? `${n < 104857600 ? (n / 1048576).toFixed(1) : Math.round(n / 1048576)} MiB`
  : n >= 1024 ? `${Math.round(n / 1024)} KiB` : plural(n, "byte");

export async function render({el, signal}) {
  ui = null;
  const from = Date.now();
  // The folder read with the settings and drawn with them: nothing moves as its answer comes.
  const [s, folder] = await loading(el, Promise.all([has("GET /settings") ? api("settings", {signal}) : null,
    has("GET /backups") ? readMade(signal) : null]), "backup");
  const now = has("GET /backup") ? h("section", {class: "set-section", "aria-labelledby": "bk-now-title"},
    h("div", {class: "set-section-head"}, h("h2", {id: "bk-now-title"}, "Back up now")),
    h("p", {class: "muted"}, "A zip of everything a restore needs: indexers with their credentials, apps, tags, sync profiles, proxies, webhooks, settings, history, the config file and the definitions in use."),
    h("p", {class: "set-source"}, icon("warning"), h("span", null, "It holds every password and key dredgr holds: keep it as safe as the data directory.")),
    h("div", {class: "form-actions"}, h("button", {type: "button", class: "btn primary", id: "bk-download"}, h("span", null, "Download backup")),
      h("p", {class: "add-status muted set-said", role: "status", id: "bk-status"}))) : null;
  const schedule = s ? scheduleForm(s) : null;
  const made = has("GET /backups") ? h("section", {class: "set-section", "aria-labelledby": "bk-made-title"}) : null;
  const restore = has("POST /restore") ? h("section", {class: "set-section", "aria-labelledby": "bk-restore-title"}) : null;
  fill(el, h("div", {class: "set-page"}, tabs("backup"), h("div", {class: "set"}, now, schedule?.el, made, restore)));
  ui = {el, restore, made, signal, schedule: schedule?.el};
  if (schedule) watch(schedule, signal);
  now?.querySelector("#bk-download").addEventListener("click", e => download(e.currentTarget, "backup", "Download backup"));
  if (made) {
    drawMade(folder);
    listen(signal, ["backups", "settings"], () => drawMade(), {least: 1000, from}); // made or removed on the schedule, the schedule changed
  }
  if (restore) drawRestore();
  signal.addEventListener("abort", () => { if (ui?.el === el) ui = null; });
}

const scheduleForm = s => settingsForm(s, [{title: "Scheduled backups", note: "dredgr checks once an hour whether one is due.", rows: [
  {name: "backupIntervalDays", label: "Every", kind: "whole", min: 0, max: 365, unit: "days", hint: "Days between backups; 0 makes none."},
  {name: "backupRetentionDays", label: "Kept for", kind: "whole", min: 1, max: 3650, unit: "days",
    hint: "Older ones are removed within the hour; the newest is always kept. With backups off, none is removed."},
  {name: "backupFolder", label: "Folder", kind: "text", mono: true, placeholder: "backups", inUse: "backupFolderInUse", always: "Written to",
    hint: "Empty: backups in the data directory; a relative path is relative to it."},
]}], "bk", null, "Save schedule"); // secondary: Download backup is the page's primary

// After a restore the schedule is the backup's: the form built again from the new process's settings.
async function reread() {
  const {signal} = ui || {};
  if (ui?.made) drawMade();
  if (!ui?.schedule) return;
  try {
    const form = scheduleForm(await api("settings", {signal}));
    if (!ui?.schedule?.isConnected) return;
    ui.schedule.replaceWith(form.el);
    ui.schedule = form.el;
    watch(form, signal);
  } catch (e) { /* kept as it was */ }
}

export function commands() {
  if (!ui) return [];
  const out = [];
  const b = document.getElementById("bk-download");
  if (b) out.push({label: "Download a backup", keywords: "backup save zip", run: () => b.click()});
  const c = document.getElementById("bk-choose");
  if (c && !c.disabled) out.push({label: "Restore a backup…", keywords: "restore zip file", run: () => c.click()});
  const m = document.getElementById("bk-make");
  if (m) out.push({label: "Back up to the folder", keywords: "backup make create", run: () => m.click()});
  return out;
}

// ---- the folder ---------------------------------------------------------------------------------

let drawn = 0; // the newest drawMade's number: an older answer arriving later is dropped
let acting = false; // a make or delete under way

const fact = (t, v) => h("div", {class: "fact"}, h("dt", null, t), h("dd", null, v));

// The folder (V12-f2): the schedule's status and a backup made into the folder now, the health issue
// when its last run failed (as Health shows it), and the backups with download, restore and delete.
// [backups, schedule, health issues], or {e} the failure.
const readMade = signal => Promise.all([api("backups", {signal}),
  has("GET /backups/schedule") ? api("backups/schedule", {signal}) : null,
  has("GET /health/checks") ? read(signal).catch(() => null) : null]).catch(e => ({e}));

// `got`: readMade's answer, read with the page (drawn at once); none: read now.
async function drawMade(got) {
  const box = ui.made, n = ++drawn;
  const head = h("div", {class: "set-section-head"}, h("h2", {id: "bk-made-title"}, "In the backups' folder"));
  got ||= await readMade(ui.signal);
  if (!box.isConnected || n !== drawn || got.e?.name === "AbortError") return;
  if (got.e) return fill(box, head, h("p", {class: "muted", dir: "auto"}, describe(got.e)));
  const [list, sc, issues] = got;
  const k = document.activeElement?.dataset?.k; // the button with focus, found again once drawn
  const failing = issues ? issues.filter(i => i.check === "backupFailing") : sc?.failure ? [{level: "warning", message: sc.failure}] : [];
  const make = has("POST /backups") ? h("button", {type: "button", class: "btn", id: "bk-make", "data-k": "make"}, h("span", null, "Back up to the folder")) : null;
  make?.addEventListener("click", () => act(make, "Backing up…", () => api("backups", {method: "POST"}), b => ["Backup made.", `${b.name}, ${size(b.size)}.`], "The backup was not made"));
  const on = sc?.intervalDays > 0;
  const status = sc ? h("section", {class: `detail-status tone-${on ? "ok" : "off"}`, "aria-label": "Schedule"},
    h("p", {class: `status ${on ? "ok" : "off"}`}, icon(on ? "ok" : "off"), h("strong", null, on ? "On" : "Off")),
    h("p", {class: "reason quiet"}, on ? `Every ${plural(sc.intervalDays, "day")}, kept for ${plural(sc.retentionDays, "day")}, in ` : "None are made on the schedule; those in ",
      h("bdi", {class: "mono set-wrap"}, sc.folder), on ? "." : " are kept."),
    h("p", {class: "status-times muted"}, sc.lastBackup ? ["Newest made ", when(sc.lastBackup)] : "None made yet",
      " · ", sc.lastRun ? ["checked ", when(sc.lastRun)] : "not checked since dredgr started", on && sc.nextDue ? new Date(sc.nextDue) > Date.now() ? [" · next due ", when(sc.nextDue)] : " · due now: made within the hour" : null)) : null;
  const top = status || make ? h("div", {class: "set-refresh"}, status || h("p", {class: "muted"}, "Backups made on the schedule or here."), make ? h("div", {class: "detail-buttons"}, make) : null) : null;
  const get = has("GET /backups/{name}"), back = ui.restore && has("POST /backups/{name}/restore"), del = has("DELETE /backups/{name}");
  const row = b => {
    const named = ["“", h("bdi", null, b.name), "”"];
    const btn = (key, label, run, cls = "btn") => {
      const x = h("button", {type: "button", class: cls, "data-k": `${key}:${b.name}`, "aria-label": `${label} ${b.name}`}, h("span", null, label));
      x.addEventListener("click", () => run(x));
      return x;
    };
    return h("tr", null, h("td", null, clock(b.made)), h("td", {class: "mono", title: b.name}, b.name), h("td", {class: "num"}, size(b.size)),
      h("td", null, h("div", {class: "bk-acts"},
        get ? btn("get", "Download", x => download(x, `backups/${encodeURIComponent(b.name)}`, "Download")) : null,
        back ? btn("restore", "Restore…", () => start({name: b.name, size: b.size, listed: true}, document.getElementById("bk-problem"))) : null,
        del ? btn("delete", "Delete…", async x => {
          if (!await ask("bk-delete", ["Delete ", ...named, "?"], "The file is removed from the backups' folder. This cannot be undone.")) return x.focus();
          act(x, "Deleting…", () => api(`backups/${encodeURIComponent(b.name)}`, {method: "DELETE"}), () => ["Backup deleted.", b.name], "The backup was not deleted");
        }) : null)));
  };
  fill(box, head, top, failing.length ? issueList(failing) : null,
    !list.length ? h("p", {class: "muted"}, "None in the folder yet.") : h("table", {class: "table bk-list"},
      h("thead", null, h("tr", null, h("th", {scope: "col"}, "Made"), h("th", {scope: "col"}, "Name"), h("th", {scope: "col", class: "num"}, "Size"),
        h("th", {scope: "col"}, h("span", {class: "visually-hidden"}, "Actions")))),
      h("tbody", null, list.map(row))));
  if (k) (box.querySelector(`[data-k="${CSS.escape(k)}"]`) || make)?.focus();
}

// A make or delete: the button busy meanwhile, a toast either way, the folder drawn again.
async function act(button, doing, call, done, fail) {
  if (acting) return;
  acting = true;
  const label = button.textContent;
  button.setAttribute("aria-disabled", "true");
  fill(button, h("span", {class: "spinner", "aria-hidden": "true"}), h("span", null, doing));
  try {
    const [said_, detail] = done(await call());
    toast(said_, {detail});
  } catch (e) {
    if (e.name === "AbortError" || e.kind === "unauthorized") return;
    if (e.status !== 404) toast(fail, {tone: "danger", detail: describe(e)}); // a 404: gone already
  } finally {
    acting = false;
    if (button.isConnected) {
      button.removeAttribute("aria-disabled");
      fill(button, h("span", null, label));
    }
    if (ui?.made) drawMade();
  }
}

// ---- the backup ---------------------------------------------------------------------------------

let saving = false;

// A backup saved by the browser: one made now (`backup`) or a scheduled one (`backups/<name>`).
async function download(button, path, label) {
  if (saving) return;
  saving = true;
  const now = path === "backup";
  const status = now ? document.getElementById("bk-status") : null;
  button.setAttribute("aria-disabled", "true");
  fill(button, h("span", {class: "spinner", "aria-hidden": "true"}), h("span", null, now ? "Making the backup…" : "Downloading…"));
  fill(status);
  try {
    const res = await api(path, {raw: true});
    const blob = await res.blob();
    // The name dredgr offers (Content-Disposition), else one of the same kind.
    const offered = /filename="?([^";]+)"?/.exec(res.headers.get("Content-Disposition") || "")?.[1];
    const name = offered && /^[\w.-]+\.zip$/.test(offered) ? offered : `dredgr_backup_${new Date().toISOString().replace(/[-:]/g, ".").slice(0, 19).replace("T", "_")}.zip`;
    const url = URL.createObjectURL(blob);
    const a = h("a", {href: url, download: name, hidden: true});
    document.body.append(a);
    a.click();
    a.remove();
    setTimeout(() => URL.revokeObjectURL(url), 60_000);
    if (status?.isConnected) said(status, true, "Made ", h("span", {class: "mono"}, name), ` (${size(blob.size)}).`);
    else toast(now ? "Backup made." : "Backup downloaded.", {detail: `${name}, ${size(blob.size)}.`});
  } catch (e) {
    if (e.name === "AbortError" || e.kind === "unauthorized") return;
    toast(now ? "The backup was not made" : "The backup was not downloaded", {tone: "danger", detail: describe(e)});
  } finally {
    saving = false;
    if (button.isConnected) {
      button.removeAttribute("aria-disabled");
      fill(button, h("span", null, label));
    }
  }
}

// ---- the restore --------------------------------------------------------------------------------

function drawRestore() {
  const box = ui.restore;
  const head = h("div", {class: "set-section-head"}, h("h2", {id: "bk-restore-title"}, "Restore"));
  if (job && job.phase !== "failed") return fill(box, head, report());
  const input = h("input", {type: "file", accept: ".zip,application/zip", hidden: true, id: "bk-file"});
  const choose = h("button", {type: "button", class: "btn", id: "bk-choose", "aria-describedby": "bk-restore-hint"}, h("span", null, "Choose backup file…"));
  const zone = h("div", {class: "drop"}, h("p", {class: "drop-words"}, "Drop a dredgr backup here, or"), choose,
    h("p", {id: "bk-restore-hint", class: "muted"}, "A .zip dredgr made: here, scheduled, or by another dredgr. At most 256 MiB."), input);
  const problem = h("div", {class: "import-problem", role: "alert", id: "bk-problem"});
  fill(box, head,
    h("p", {class: "muted"}, "dredgr becomes what the backup holds, then starts again. Everything it holds now is replaced; the files replaced are kept beside, until the next restore. The config file is never changed: its settings and indexers stay over the backup's."),
    zone, problem);
  if (job?.phase === "failed") failed(problem, job.error, job.file);
  choose.addEventListener("click", () => input.click());
  input.addEventListener("change", () => {
    const f = input.files[0];
    input.value = "";
    if (f) start(f, problem);
  });
  // The page's drop listeners, one set at a time (a failed restore draws this again).
  drops?.abort();
  const mine = drops = new AbortController();
  ui.signal.addEventListener("abort", () => mine.abort(), {once: true});
  const opts = {signal: mine.signal};
  let depth = 0;
  const has_ = e => e.dataTransfer?.types.includes("Files");
  document.addEventListener("dragover", e => { if (has_(e)) { e.preventDefault(); e.dataTransfer.dropEffect = "copy"; } }, opts);
  document.addEventListener("dragenter", e => { if (has_(e)) { depth++; zone.classList.add("over"); } }, opts);
  document.addEventListener("dragleave", () => { if (--depth <= 0) { depth = 0; zone.classList.remove("over"); } }, opts);
  document.addEventListener("drop", e => {
    if (!has_(e)) return;
    e.preventDefault();
    depth = 0;
    zone.classList.remove("over");
    const files = [...e.dataTransfer.files];
    if (files.length > 1) return problemBox(problem, "Drop one file: the backup's .zip.");
    if (files[0] && (!job || job.phase === "failed")) start(files[0], problem);
  }, opts);
}

// `file`: one chosen or dropped, or one in the folder ({name, size, listed}: restored by its name).
async function start(file, problem) {
  if (job && job.phase !== "failed") return;
  const named = ["“", h("bdi", null, file.name), "”"];
  if (!file.listed && !/\.zip$/i.test(file.name) && !/zip/.test(file.type)) return problemBox(problem, [...named, " is not a .zip file."], "Choose the .zip a dredgr backup made.");
  if (!file.listed && file.size > LIMIT) {
    return problemBox(problem, [...named, ` is ${size(file.size)}: a restore here takes at most 256 MiB.`], ["Restore it from the command line, with dredgr stopped: ", h("code", null, CLI)]);
  }
  const yes = await ask("bk-confirm", ["Restore ", h("bdi", null, file.name), "?"],
    "dredgr's indexers, apps, tags, sync profiles, proxies, webhooks, settings and history are replaced by the backup's, and dredgr starts again. The searches and syncs under way stop.", "Restore");
  if (!yes) return file.listed ? undefined : document.getElementById("bk-choose")?.focus();
  let before = null;
  try { before = (await api("system/status")).startTime; } catch (e) { /* compared below only when known */ }
  job = {file, phase: "sending", report: null};
  redraw();
  if (file.listed) ui?.restore?.scrollIntoView({block: "nearest"});
  try {
    job.report = await api(file.listed ? `backups/${encodeURIComponent(file.name)}/restore` : "restore",
      file.listed ? {method: "POST"} : {method: "POST", body: file, type: "application/zip"});
  } catch (e) {
    if (e instanceof ApiError && e.kind === "unauthorized") { job = null; return; }
    job = {file, phase: "failed", error: e};
    return redraw();
  }
  job.phase = "restarting";
  redraw();
  back(job, before);
}

// The new process answers with another start time; the old one may answer a moment more. A 404 is
// the new one under another URL base (the backup's settings): no longer at this page's address.
async function back(mine, before) {
  const until = Date.now() + WAIT;
  while (job === mine && Date.now() < until) {
    await new Promise(done => setTimeout(done, 1000));
    try {
      const st = await api("system/status");
      if (before === null || st.startTime !== before) {
        mine.phase = "back";
        mine.at = st.startTime;
        toast("dredgr runs with the restored backup.");
        redraw();
        return reread();
      }
    } catch (e) {
      if (e.kind === "unauthorized") return; // the backup's API key: the gate asks for it
      if (e.status === 404 && job === mine) {
        mine.phase = "moved";
        return redraw();
      }
    }
  }
  if (job === mine) {
    mine.phase = "slow";
    redraw();
  }
}

function redraw() { if (ui?.restore?.isConnected) drawRestore(); }

const CONFIG = {
  same: null,
  differs: "The backup's config file differs from the one in use, which stays; the backup's copy is in the archive.",
  absent: "The backup holds no config file.",
  noneInUse: "dredgr runs without a config file: the backup's copy is in the archive only.",
};

const at = url => h("a", {href: url}, h("bdi", {class: "mono"}, url));

// Not answering here: the restored dredgr's address when its port differs from this page's (the report's
// `listen`: this page's host at that port, its URL base), else its log.
function slow(r) {
  const port = /:(\d+)$/.exec(r?.listen || "")?.[1];
  const here = location.port || (location.protocol === "https:" ? "443" : "80");
  if (!port || port === here) return "dredgr has not answered for two minutes since the restore: its log says why. This page goes on once it answers.";
  const u = new URL(`${r.urlBase}/`, location.origin);
  u.port = port;
  return ["dredgr has not answered here for two minutes since the restore: the backup has it listen on ", h("bdi", {class: "mono"}, r.listen),
    ", so it may answer at ", at(u.href), ". This page goes on once it answers."];
}

function report() {
  const {file, phase, report: r} = job;
  const status = phase === "sending" ? ["Restoring…", "notice", ["Checking and staging ", h("bdi", null, file.name), ` (${size(file.size)})…`]]
    : phase === "restarting" ? ["Starting again…", "notice", "dredgr is starting again with the backup. This page goes on once it answers."]
    : phase === "back" ? ["Restored", "ok", ["dredgr started again with the backup ", job.at ? clock(job.at) : null, "."]]
    : phase === "moved" ? ["Restored, at another address", "warning", ["dredgr started again with the backup, under its URL base: ", at(new URL(`${r.urlBase}/`, location.origin).href), "."]]
    : ["Not back yet", "warning", slow(r)];
  const done = phase === "back";
  const warn = phase === "slow" || phase === "moved";
  const again = h("button", {type: "button", class: "btn", id: "bk-again"}, "Restore another");
  again.addEventListener("click", () => { job = null; redraw(); document.getElementById("bk-choose")?.focus(); });
  return [
    h("section", {class: `detail-status tone-${warn ? "warn" : done ? "ok" : "off"}`, "aria-label": "Restore", "aria-live": "polite", id: "bk-report"},
      h("p", {class: `status ${warn ? "warn" : done ? "ok" : "off"}`}, phase === "sending" || phase === "restarting" ? h("span", {class: "spinner", "aria-hidden": "true"}) : icon(status[1]),
        h("strong", null, status[0])),
      h("p", {class: "reason quiet", dir: "auto"}, status[2])),
    r ? h("dl", {class: "facts set-facts"},
      h("div", {class: "fact"}, h("dt", null, "Backup"), h("dd", null, ["Made ", clock(r.made), " by dredgr ", h("span", {class: "mono"}, r.madeBy)])),
      h("div", {class: "fact"}, h("dt", null, "Brings"), h("dd", null,
        [plural(r.indexers, "indexer"), plural(r.apps, "app"), plural(r.tags, "tag"), plural(r.proxies, "proxy", "proxies")].join(", "))),
      h("div", {class: "fact"}, h("dt", null, "Definitions"), h("dd", null, `${count(r.customDefinitions)} custom; ${count(r.upstreamDefinitions)} downloaded put back`)),
      h("div", {class: "fact"}, h("dt", null, "Download links"), h("dd", null, r.linkKey ? "The links the apps hold keep working."
        : "The backup holds no link key: the links the apps hold from before no longer work; their next search gets new ones.")),
      CONFIG[r.configFile] ? h("div", {class: "fact"}, h("dt", null, "Config file"), h("dd", null, CONFIG[r.configFile])) : null) : null,
    done ? h("p", {class: "problem-ways"}, has("GET /indexers") ? h("a", {class: "btn primary", href: "#/indexers"}, "Go to Indexers") : null, again) : null,
  ];
}

// dredgr's reason under a heading that says it was refused and nothing changed: without its own
// "not a backup dredgr can restore: ", "Nothing was changed." and the API route it names (the way out
// is a button here), its first letter capital.
const tidy = d => d && d.replace(/^not a backup dredgr can restore: /, "").replace(/\s*Nothing was changed\.$/, "")
  .replace(/:? (GET|POST|PUT|PATCH|DELETE) \/[\w/{}-]+/g, "").replace(/^\p{Ll}/u, c => c.toUpperCase());

function failed(problem, e, file) {
  const again = h("button", {type: "button", class: "btn"}, "Try again");
  again.addEventListener("click", () => { job = null; start(file, problem); });
  const detail = tidy(e instanceof ApiError ? e.problem?.detail || null : String(e?.message || e));
  const named = ["“", h("bdi", null, file.name), "”"];
  switch (e instanceof ApiError ? e.kind === "unreachable" ? 0 : e.status : -1) {
    case 0: return problemBox(problem, "dredgr is not answering: nothing was restored.", "Try again once it is back.", again);
    case 400: return problemBox(problem, [...named, " is not a backup this dredgr can take. Nothing was changed."], detail,
      has("POST /import") ? h("a", {class: "btn", href: "#/import"}, "Prowlarr's backup? Import it") : null);
    case 409: return problemBox(problem, "dredgr would not start with this backup and its config file. Nothing was changed.", detail);
    case 413: return problemBox(problem, [...named, " is too large to restore here."], ["Restore it from the command line, with dredgr stopped: ", h("code", null, CLI)]);
    default: return problemBox(problem, "The restore failed. Nothing was changed.", detail, again);
  }
}
