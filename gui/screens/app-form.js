// Add or edit an app (docs/GUI.md screen 5, G5b): #/apps/add (which app: Sonarr, Radarr, Lidarr or
// Whisparr), #/apps/add/{kind} and #/apps/edit/{id}, loaded by apps.js for these routes. Save is
// POST /apps or PUT /apps/{id} with every value (PUT replaces the app; the API key left out keeps
// it), only when something changed. dredgr tests the app first unless its sync is off, and refuses
// it when the test fails: after a 400 "Save without testing" is offered (forceSave; which 400 was
// the test only its text tells, GUI.md API asks). A 409 is the name, or editing with the name
// unchanged, a change made meanwhile (dredgr's words). Leaving with changes asks first.

import {api} from "../api.js";
import {h, icon, fill, pending} from "../dom.js";
import {field, say, input, optional, secretInput, tagPicker, discard} from "../form.js";
import {same} from "../input.js";
import {categoryName, categories} from "../categories.js";
import {toast} from "../toast.js";
import {has} from "../openapi.js";
import {KIND, LEVEL, LEVEL_MEANS} from "./apps.js";

// Each kind: what it manages, where it listens and its usual categories (AppInput's defaults).
const range = (from, to, skip) => categories().filter(n => n >= from && n <= to && n !== skip);
const KINDS = {
  sonarr: {what: "TV series", port: 8989, family: 5000, cats: [5000, 5010, 5020, 5030, 5040, 5045, 5050, 5090]},
  radarr: {what: "Films", port: 7878, family: 2000, cats: range(2000, 2090)},
  lidarr: {what: "Music", port: 8686, family: 3000, cats: [3000, 3010, 3030, 3040, 3050, 3060]},
  whisparr: {what: "Adult films", port: 6969, family: 6000, cats: range(6000, 6090, 6060)},
};

let shown = null; // the form on show: {dirty(), name}

const title = text => {
  fill(document.getElementById("title") || h("i"), text);
  document.title = `${text} · dredgr`;
};

/** #/apps/add[/{kind}] and #/apps/edit/{id}: `params` as apps.js got them. */
export async function render({el, params: [what, arg, more], signal}) {
  shown = null;
  const editing = what === "edit";
  title(editing ? "Edit app" : "Add app");
  if (!editing && arg === undefined) return choose(el, signal);
  const reads = Promise.all([api("apps", {signal}), has("GET /tags") ? api("tags", {signal}).catch(e => {
    if (e.name === "AbortError" || e.kind === "unauthorized") throw e;
    return null; // the app's tags kept as they are, none offered
  }) : null]);
  const [apps, tags] = await pending(el, reads, skeleton);
  const app = editing ? apps.find(a => String(a.id) === arg) : null;
  if (more !== undefined || (editing ? !app : !KINDS[arg])) {
    fill(el, h("div", {class: "state"}, h("p", null, editing ? `No app has the id ${arg}; it may have been deleted.` : "dredgr syncs Sonarr, Radarr, Lidarr and Whisparr only."),
      h("a", {class: "btn primary", href: editing ? "#/apps" : "#/apps/add"}, editing ? "Go to Apps" : "Choose the app")));
    return;
  }
  form(el, signal, apps, tags?.toSorted((a, b) => a.label.localeCompare(b.label)), app, app ? app.kind : arg);
}

/** Leaving with changes not saved: a promise of whether to leave (asked), or null. */
export const leave = () => shown?.dirty() ? discard(shown.name) : null;

function skeleton() {
  return h("div", {class: "add-form", "aria-busy": "true"}, Array.from({length: 4}, () =>
    h("div", {class: "field"}, h("span", {class: "skeleton-bar"}), h("div", {class: "input skeleton-box"}))));
}

// The kind first: one link each, with how many dredgr syncs already.
async function choose(el, signal) {
  const apps = await pending(el, api("apps", {signal}), skeleton);
  fill(el, h("div", {class: "add-form"},
    h("a", {class: "back-link always", href: "#/apps"}, icon("back"), h("span", null, "All apps")),
    h("div", {class: "add-head"}, h("h2", {id: "app-kinds"}, "Which app?"),
      h("p", {class: "muted"}, "dredgr writes its indexers into the app and keeps them in step.")),
    h("ul", {class: "kind-list", "aria-labelledby": "app-kinds"}, Object.entries(KINDS).map(([k, d]) => {
      const n = apps.filter(a => a.kind === k).length;
      return h("li", null, h("a", {class: "kind-choice", href: `#/apps/add/${k}`},
        h("span", null, h("strong", null, KIND[k]), h("span", {class: "muted"}, ` · ${d.what}`)),
        n ? h("span", {class: "tag used"}, n === 1 ? "Added" : `${n} added`) : null, icon("arrow")));
    }))));
  if (matchMedia("(hover: hover) and (pointer: fine)").matches) el.querySelector(".kind-choice")?.focus();
}

// The categories' boxes: the kind's family in view, the others folded (open when one is held).
// A number dredgr has no name for is kept as held.
function catPicker(id, legend, hint, held, family) {
  const nums = [...new Set([...categories(), ...held])].sort((a, b) => a - b);
  const top = n => n - n % 1000;
  const boxes = [];
  const box = n => {
    const b = h("input", {type: "checkbox", class: "pick", id: `${id}-${n}`, value: n, checked: held.includes(n)});
    boxes.push(b);
    const name = categoryName(n);
    return h("label", {class: "check", for: b.id, title: String(n)}, b, h("span", null, name));
  };
  const group = (t, list, cls) => h("fieldset", {class: `field multi ${cls}`}, h("legend", {class: "label"}, categoryName(t)),
    h("div", {class: "multi-options"}, list.map(box)));
  const tops = [...new Set(nums.map(top))].filter(t => t !== family);
  const err = h("p", {class: "field-error", id: `${id}-error`});
  const ticked = h("span", {class: "muted"});
  const others = h("details", {class: "opt-more", open: held.some(n => top(n) !== family) || null},
    h("summary", null, h("span", {class: "opt-more-title"}, "Other categories"), h("span", {class: "muted"}, ` ${tops.map(categoryName).join(", ")}`), ticked),
    h("div", {class: "opt-more-body"}, tops.map(t => group(t, nums.filter(n => top(n) === t), "cat-group"))));
  const fs = h("fieldset", {class: "field multi", id, "aria-describedby": `${id}-hint ${id}-error`},
    h("legend", {class: "label"}, legend), h("p", {class: "field-hint muted", id: `${id}-hint`}, hint),
    h("div", {class: "multi-options"}, nums.filter(n => top(n) === family).map(box)), others, err);
  // How many of the folded ones are ticked, in the summary: none hides there unseen.
  const count = () => {
    const n = boxes.filter(b => b.checked && top(Number(b.value)) !== family).length;
    fill(ticked, n ? ` · ${n} ticked` : "");
  };
  count();
  fs.addEventListener("change", count);
  return {box: fs, fld: {err, control: boxes[0]}, ids: () => boxes.filter(b => b.checked).map(b => Number(b.value))};
}

// The app as PUT /apps/{id} takes it, the API key left out (kept); lists ascending to compare.
const up = l => l && l.toSorted((a, b) => a - b);
const inputOf = a => ({name: a.name, kind: a.kind, baseUrl: a.baseUrl, dredgrUrl: a.dredgrUrl, syncLevel: a.syncLevel,
  syncCategories: up(a.syncCategories), animeSyncCategories: up(a.animeSyncCategories),
  animeStandardFormatSearch: a.animeStandardFormatSearch, rejectBlocklistedTorrentHashes: a.rejectBlocklistedTorrentHashes, tags: up(a.tags)});

/** Why an app's address will be refused, or null. */
function urlProblem(text, app) {
  if (!text) return `Enter ${app}'s address.`;
  let u;
  try { u = new URL(text); } catch (e) { return "Enter a whole address, starting with http:// or https://."; }
  if (!/^https?:$/.test(u.protocol)) return "The address must start with http:// or https://.";
  if (/\s/.test(text)) return "Leave spaces out of the address.";
  if (u.username || u.password) return "Leave the user name out of the address.";
  if (u.search || u.hash || /[?#]/.test(text)) return "Leave the part from ? or # out.";
  return null;
}

function form(el, signal, apps, tags, a, kind) {
  const k = KINDS[kind];
  const app = KIND[kind];
  const names = new Set(apps.filter(x => x.id !== a?.id).map(x => x.name.toLowerCase()));
  let free = app;
  for (let n = 2; !a && names.has(free.toLowerCase()); n++) free = `${app} (${n})`;
  const name = field("app-name", "Name", input("app-name", {value: a ? a.name : free, required: true, dir: "auto"}), "What dredgr calls it.");
  const url = field("app-url", "App address", input("app-url", {type: "url", inputmode: "url", class: "input mono", required: true,
    value: a ? a.baseUrl : `http://localhost:${k.port}`}), `Where dredgr reaches ${app}, its URL base included.`);
  const s = secretInput("app-key", "API key", a ? {placeholder: "Saved: type to replace it"} : {required: true});
  const key = field("app-key", a ? ["API key ", h("span", {class: "tag secret-state"}, "Set")] : "API key", s.control,
    `In ${app}: Settings, General, Security.${a ? " Set, and never shown: leave it empty to keep it, or type a new one." : ""}`, s.row);
  // A new app reaches dredgr as the others do, when they agree.
  const theirs = [...new Set(apps.map(x => x.dredgrUrl))];
  const back = field("app-dredgr", optional("dredgr address"), input("app-dredgr", {type: "url", inputmode: "url", class: "input mono",
    value: a ? a.dredgrUrl : theirs.length === 1 ? theirs[0] : "", placeholder: "http://localhost:9696"}),
  `How ${app} reaches dredgr: its indexers search there. In another container or on another machine, ${app} needs dredgr's address as it sees it, not localhost.${!a && theirs.length === 1 ? " Filled in as your other apps have it." : ""} Empty: http://localhost and dredgr's port.`);
  const level = a ? a.syncLevel : "fullSync";
  const levels = h("fieldset", {class: "field multi"}, h("legend", {class: "label"}, "Sync"),
    Object.entries(LEVEL).map(([v, label]) => h("div", {class: "check-field"},
      h("label", {class: "check", for: `app-level-${v}`}, h("input", {type: "radio", class: "pick", name: "app-level", id: `app-level-${v}`,
        value: v, checked: v === level, "aria-describedby": `app-level-${v}-hint`}), h("span", null, label)),
      h("p", {class: "field-hint muted", id: `app-level-${v}-hint`}, LEVEL_MEANS[v]))));
  const tagPart = tags ? tagPicker("app", tags, a ? a.tags : [], `With tags, ${app} gets only the indexers sharing one; without, every indexer.`) : null;
  const cats = catPicker("app-cats", "Categories", `${app} gets the indexers that have one of these${a ? "" : `; ${app}'s usual ones are ticked`}.`,
    a ? a.syncCategories : k.cats, k.family);
  const sonarr = kind === "sonarr";
  const anime = sonarr ? catPicker("app-anime", optional("Anime categories"), "Searched for anime series, as Sonarr's own setting.",
    a ? a.animeSyncCategories : [5070], 5000) : null;
  const check = (id, label, on, hint) => h("div", {class: "check-field"},
    h("label", {class: "check", for: id}, h("input", {type: "checkbox", class: "pick", id, checked: on, "aria-describedby": `${id}-hint`}), h("span", null, label)),
    h("p", {class: "field-hint muted", id: `${id}-hint`}, hint));
  const standard = sonarr ? check("app-standard", "Search anime by standard numbering too", a ? a.animeStandardFormatSearch : true,
    "Sonarr then searches anime by season and episode as well as by absolute episode number.") : null;
  // Sonarr's anime settings in a group of their own (two category grids alike are easy to mix up),
  // folded while as Sonarr has them by default; its summary says what they are.
  const animeNow = () => [anime.ids().map(categoryName).join(", ") || "No categories", standard.querySelector("input").checked ? "standard numbering too" : ""].filter(Boolean).join(" · ");
  const animeSum = sonarr ? h("span", {class: "muted"}) : null;
  const animeBox = sonarr ? h("details", {class: "opt-more", open: !same(a ? up(a.animeSyncCategories) : [5070], [5070]) || a?.animeStandardFormatSearch === false || null},
    h("summary", null, h("span", {class: "opt-more-title"}, "Anime"), animeSum), h("div", {class: "opt-more-body"}, anime.box, standard)) : null;
  if (sonarr) {
    const sum = () => fill(animeSum, ` ${animeNow()}`);
    sum();
    animeBox.addEventListener("change", sum);
  }
  const reject = kind === "whisparr" ? null : check("app-reject", "Reject blocklisted torrents when grabbing", a ? a.rejectBlocklistedTorrentHashes : false,
    `${app} checks a grabbed torrent's hash against its blocklist before sending it on; some sites' releases are only caught so.`);
  const submit = h("button", {type: "submit", class: "btn primary", id: "app-save"}, "Save");
  const status = h("p", {class: "add-status muted", role: "status"});
  const problem = h("div", {class: "import-problem", role: "alert", id: "app-problem"});
  const away = a ? `#/apps/${a.id}` : "#/apps";
  const f = h("form", {class: "add-fields", novalidate: true, "aria-labelledby": "add-title"},
    name.box, url.box, key.box, back.box, levels,
    h("section", {class: "add-settings", "aria-labelledby": "app-which"}, h("h3", {id: "app-which"}, "Indexers"),
      h("p", {class: "muted"}, `Which of dredgr's indexers ${app} gets, and how.`),
      tagPart?.box, cats.box, animeBox, reject),
    h("div", {class: "form-actions"}, submit, h("a", {class: "btn", href: away}, "Cancel"), status), problem);
  fill(el, h("div", {class: "add-form"},
    a ? h("a", {class: "back-link always", href: away}, icon("back"), h("span", null, "Back to the app"))
      : h("a", {class: "back-link always", href: "#/apps/add"}, icon("back"), h("span", null, "Choose another")),
    h("div", {class: "add-head"}, h("h2", {id: "add-title", dir: "auto"}, a ? a.name : app),
      h("p", {class: "add-facts"}, `${a ? `${app} · ` : ""}${k.what}`)),
    f));

  const checks = [
    [name, () => {
      const v = name.control.value.trim();
      return !v ? "Give it a name." : names.has(v.toLowerCase()) ? `Another app is called “${v}”.` : null;
    }],
    [url, () => urlProblem(url.control.value.trim(), app)],
    [key, () => a || s.control.value.trim() ? null : `dredgr needs ${app}'s API key to write into it.`],
    [back, () => back.control.value.trim() ? urlProblem(back.control.value.trim(), "dredgr") : null],
    ...tagPart?.check ? [tagPart.check] : [],
  ];
  const catsCheck = () => cats.ids().length || anime?.ids().length ? null : `Tick a category: without one ${app} gets no indexer.`;

  const snap = () => JSON.stringify([...f.elements].map(c => c.type === "checkbox" || c.type === "radio" ? c.checked : c.value ?? ""));
  const start = snap();
  let done = false, saving = false;
  const mine = {dirty: () => !done && !saving && snap() !== start, name: a?.name};
  shown = mine;
  const unload = e => { if (mine.dirty()) e.preventDefault(); };
  addEventListener("beforeunload", unload);
  signal.addEventListener("abort", () => {
    removeEventListener("beforeunload", unload);
    if (shown === mine) shown = null;
  });

  // Checked when left (not for Save, Cancel or the way back: Save checks all), and as corrected.
  let pressing = null;
  const later = [];
  el.querySelector(".add-form").addEventListener("pointerdown", e => {
    pressing = e.target.closest(".form-actions, .back-link") ? "leave" : "other";
    // A press to leave is over once released (a field left next is checked); another's checks wait
    // until its click has landed.
    addEventListener("pointerup", () => {
      if (pressing === "leave") pressing = null;
      setTimeout(() => {
        pressing = null;
        for (const g of later.splice(0)) g();
      }, 0);
    }, {once: true});
  });
  for (const [fld, why] of checks) {
    fld.control.addEventListener("blur", e => {
      if (pressing === "leave" || e.relatedTarget?.closest?.(".form-actions, .back-link") || !fld.control.value.trim()) return;
      const run = () => { if (fld.control.isConnected) say(fld, why()); };
      if (pressing) later.push(run);
      else run();
    });
    fld.control.addEventListener("input", () => { if (fld.control.getAttribute("aria-invalid") === "true") say(fld, why()); });
  }
  f.addEventListener("change", e => { if (e.target.closest("#app-cats, #app-anime") && cats.fld.control.getAttribute("aria-invalid") === "true") say(cats.fld, catsCheck()); });

  const body = () => {
    const v = {
      name: name.control.value.trim(), kind, baseUrl: url.control.value.trim(), dredgrUrl: back.control.value.trim() || null,
      syncLevel: f.querySelector("[name=app-level]:checked").value, syncCategories: cats.ids(),
      animeSyncCategories: anime ? anime.ids() : null,
      animeStandardFormatSearch: standard ? standard.querySelector("input").checked : null,
      rejectBlocklistedTorrentHashes: reject ? reject.querySelector("input").checked : !!a?.rejectBlocklistedTorrentHashes,
      tags: tagPart ? tagPart.ids() : a ? up(a.tags) : [],
    };
    if (s.control.value.trim()) v.apiKey = s.control.value.trim();
    return v;
  };

  const save = async force => {
    if (saving) return;
    let bad = null;
    for (const [fld, why] of [...checks, [cats.fld, catsCheck]]) {
      const w = why();
      say(fld, w);
      if (w && !bad) bad = fld;
    }
    fill(problem);
    if (bad) {
      const closed = bad.control.closest("details:not([open])");
      if (closed) closed.open = true;
      return bad.control.focus();
    }
    const test = f.querySelector("#app-level-disabled:checked") === null && !force;
    let v = body();
    saving = true;
    submit.setAttribute("aria-disabled", "true");
    fill(submit, test ? "Testing…" : "Saving…");
    fill(status, test ? `dredgr is testing ${app} at its address.` : "");
    try {
      await tagPart?.prepare();
      v = body();
      if (a && !force && same(v, inputOf(a))) {
        done = true;
        toast(`Nothing changed in ${a.name}.`);
        location.hash = away;
        return;
      }
      const saved = await api(a ? `apps/${a.id}` : "apps", {method: a ? "PUT" : "POST", body: v, query: force ? {forceSave: "true"} : null});
      done = true;
      const words = `${a ? "Saved" : "Added"} ${saved.name}${force && v.syncLevel !== "disabled" ? " without testing it" : ""}.`;
      const detail = saved.syncLevel === "disabled" ? "" : `dredgr is writing its indexers into ${app} now.`;
      if (signal.aborted) toast(words, {detail, action: {label: "Show it", run: () => { location.hash = `#/apps/${saved.id}`; }}});
      else {
        toast(words, {detail});
        location.hash = `#/apps/${saved.id}`;
      }
    } catch (e) {
      if (e.name === "AbortError" || e.kind === "unauthorized") return;
      const why = e.kind === "unreachable" ? "dredgr is not answering. Nothing was saved; try again once it is back." : e.problem?.detail || e.message;
      if (signal.aborted) return toast(a ? `The changes to ${a.name} were not saved.` : `${v.name} was not added.`, {tone: "danger", detail: why});
      if (e.status === 409 && (!a || v.name.toLowerCase() !== a.name.toLowerCase())) {
        say(name, e.problem?.detail || "Another app has this name.");
        return name.control.focus();
      }
      const tested = test && e.status === 400;
      // dredgr's words for a failed test end in what an API client sends next: the reason alone here.
      const failed = tested && /^The app's test failed, so it was not saved: ([^]*?)\. Correct it, or send [^]*forceSave/.exec(why);
      const anyway = tested ? h("button", {type: "button", class: "btn", id: "app-anyway"}, "Save without testing") : null;
      anyway?.addEventListener("click", () => save(true));
      fill(problem, icon("error"), h("div", null,
        h("p", {class: "problem-head"}, e.tag ? `Not saved: the tag “${e.tag}” was not made` : e.status === 404 && a ? "Not saved: the app is gone"
          : failed ? `Not saved: ${app}'s test failed` : tested ? `Not saved: ${app}'s test or a value failed` : "Not saved"),
        h("p", {class: "problem-detail", dir: "auto"}, e.status === 404 && a ? "It was deleted after this page read it." : failed ? `${failed[1]}.` : why),
        anyway ? h("p", {class: "muted"}, "Saved without a test, its syncs show whether dredgr reaches it.") : null,
        anyway ? h("p", {class: "problem-ways"}, anyway) : null));
      (anyway || submit).focus();
    } finally {
      saving = false;
      if (submit.isConnected) {
        submit.removeAttribute("aria-disabled");
        fill(submit, "Save");
        fill(status);
      }
    }
  };
  f.addEventListener("submit", e => {
    e.preventDefault();
    save(false);
  });
  if (matchMedia("(hover: hover) and (pointer: fine)").matches) setTimeout(() => { if (!signal.aborted) (a ? name : s).control.focus(); }, 0);
}
