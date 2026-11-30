// What the bar of ticked indexers does (docs/GUI.md screen 2; G2c, U-10), loaded with the first
// tick: enable, disable, test, priority, tags, delete, each over the ticked rows the filters show.
//
// A run sends dredgr's bulk calls (PATCH /indexers, POST /indexers/test, DELETE /indexers; U-10,
// D-371) for CHUNK indexers at a time (changeMany, testMany, deleteMany below): each part
// shown as it goes, the bar counting, Stop sending no more. One note at the end says what was done
// and what was not, and why (the first reasons by name). Indexers listed in the config file are left as they
// are (changed there), and so are those already as asked. An enable is tested by dredgr (D-282):
// the refused ones can be enabled anyway, untested. Priority and tags are saved untested, as one
// row's priority: they are not the site's business, and a site down must not keep its old ones.

import {api, ApiError} from "../api.js";
import {h, icon, fill, count, plural} from "../dom.js";
import {has} from "../openapi.js";
import {toast} from "../toast.js";
import {list as L, nameOf, describe} from "./indexers.js";

// Its styles (bulk.css: the bar and its dialogs), read here so no page reads them before a tick
// (U-40); the module is ready once they are, and indexers.js shows the bar then.
await new Promise(done => document.head.append(h("link", {rel: "stylesheet", href: new URL("../bulk.css", import.meta.url).href,
  onload: done, onerror: done})));

const CHUNK = 50; // indexers per call: dredgr tests them several at once; the bar counts parts
const NAMED = 3; // failures named in a note; the rest counted

// ---- the bar and what it works on (indexers.js's list; here, off the screen's first load) -----------

const indexerOf = id => L.data?.byId.get(id)?.ix;
const isRunning = () => L.run !== null;
const setRun = r => { L.run = r; };
const restFocus = () => (L.ui?.tbody.querySelector(".row-link") || L.ui?.filter)?.focus();

/** The bar of the list `ui` (made with its first showing, under the list's root). */
export function bar(ui) {
  if (!ui.bar) {
    ui.bar = bulkBar(ui);
    ui.root.append(ui.bar.el);
  }
  return ui.bar;
}

// At the window's bottom while rows are ticked (fixed: nothing in the list moves): how many, the
// whole match, the actions; during a run its progress and Stop.
function bulkBar(ui) {
  const {picked} = L;
  const label = h("p", {class: "bulk-count", role: "status"});
  const all = h("button", {type: "button", class: "btn link-btn", id: "ix-pick-all"});
  all.addEventListener("click", () => {
    if (L.run) return;
    for (const r of ui.shown) picked.add(r.ix.id);
    L.showPicks();
  });
  const PATCH = "PATCH /indexers";
  const ACTIONS = [
    ["enable", "Enable", PATCH], ["disable", "Disable", PATCH], ["test", "Test", "POST /indexers/test"],
    ["priority", "Priority…", PATCH], ["tags", "Tags…", PATCH], ["delete", "Delete…", "DELETE /indexers"],
  ];
  const buttons = ACTIONS.filter(a => has(a[2])).map(([key, text]) => {
    const b = h("button", {type: "button", class: `btn bulk-btn${key === "delete" ? " danger-outline" : ""}`, "data-bulk": key}, text);
    b.addEventListener("click", () => {
      if (!L.run && picked.size) start(key, [...picked], b);
    });
    return b;
  });
  const clear = h("button", {type: "button", class: "btn icon-btn bulk-clear", "aria-label": "Clear the ticks", title: "Clear (Esc)"}, icon("close"));
  clear.addEventListener("click", () => {
    if (L.run) L.run.stop = true;
    else {
      L.clearPicks();
      ui.filter.focus();
    }
  });
  const el = h("section", {class: "bulk", "aria-label": "Ticked indexers", hidden: true},
    h("div", {class: "bulk-what"}, clear, label), h("div", {class: "bulk-actions"}, buttons), all);
  return {
    el,
    show() {
      const run = L.run;
      el.hidden = picked.size === 0 && !run;
      if (el.hidden) return;
      const n = ui.shown?.length ?? 0;
      if (run) {
        fill(label, h("span", {class: "spinner", "aria-hidden": "true"}), ` ${run.label} ${count(run.done)} of ${count(run.total)}…`);
      } else {
        // Ticks out of sight (other pages) said, so an action's reach is never a surprise.
        const here = ui.tbody.querySelectorAll("tr.picked").length;
        fill(label, `${count(picked.size)} selected`, picked.size > here
          ? h("span", {class: "muted"}, ` · ${count(picked.size - here)} on other pages`) : null);
      }
      all.hidden = !!run || picked.size >= n;
      fill(all, `Select all ${count(n)}`);
      for (const b of buttons) b.setAttribute("aria-disabled", String(!!run));
      clear.setAttribute("aria-label", run ? "Stop after the ones under way" : "Clear the ticks");
      clear.title = run ? "Stop" : "Clear (Esc)";
      fill(clear, run ? h("span", {class: "bulk-stop"}, "Stop") : icon("close"));
      clear.classList.toggle("icon-btn", !run);
    },
  };
}

/** A tag made meanwhile, so its rows name it before the next read. */
function learnTag(t) {
  const data = L.data;
  if (!data || data.labels.has(t.id)) return;
  data.labels.set(t.id, t.label);
  data.allTags = [...data.allTags, {...t, indexerIds: []}].sort((a, b) => L.collate(a.label, b.label));
}
/** Rows ticked no more (done with, or deleted). */
function unpick(ids) {
  for (const id of ids) L.picked.delete(id);
  L.showPicks();
}
// The ids `go` of `ids` that a bulk call may take (shown, not `taken`), and [id, "gone" | "busy"]
// for the others.
function split(ids, taken) {
  const go = [];
  const left = [];
  for (const id of ids) {
    if (!L.data?.byId.has(id)) left.push([id, "gone"]);
    else if (taken.has(id)) left.push([id, "busy"]);
    else go.push(id);
  }
  return {go, left};
}
const problemOf = p => new ApiError("problem", p.status, p);
// Gone elsewhere meanwhile (a bulk call's 404): out of the list, quietly (the run's note counts it).
function forget(id) {
  L.drop(id);
  L.picked.delete(id);
  L.tests.delete(id);
}

/**
 * Changes the indexers `ids` by one change in one call (PATCH /indexers; `body` {enable},
 * {priority} or {tagsAdded, tagsRemoved}): each shown at once as `show(ix)` gives it (none for an
 * enable: dredgr tests first), then as dredgr answers, rolled back where refused. Gives
 * [id, "saved" | "gone" | "busy" | "failed", the ApiError when failed] for each; throws when the
 * call itself fails (the rows rolled back).
 */
async function changeMany(ids, body, {what, force = false, show = null}) {
  const {busy, tests, set} = L;
  const {go, left} = split(ids, busy);
  if (!go.length) return left;
  const before = new Map(go.map(id => [id, L.data.byId.get(id).ix]));
  for (const [id, ix] of before) {
    busy.set(id, what);
    if (show) set(show(ix));
  }
  L.redraw();
  const out = [...left];
  try {
    const answer = await api("indexers", {method: "PATCH", body: {ids: go, ...body}, query: force ? {forceSave: "true"} : null});
    for (const {id, indexer, problem} of answer) {
      if (!before.has(id)) continue;
      busy.delete(id);
      if (indexer) set(indexer);
      else if (problem.status === 404) forget(id);
      else set(before.get(id));
      out.push([id, indexer ? "saved" : problem.status === 404 ? "gone" : "failed", indexer ? null : problemOf(problem)]);
      // A refused enable leaves no trace in dredgr (its test ran on a copy): kept beside Test.
      if (what !== "enable") continue;
      if (indexer) tests.get(id)?.refused && tests.delete(id);
      else if (problemOf(problem).type) tests.set(id, {ok: false, refused: true, reason: describe(problemOf(problem)), at: new Date().toISOString()});
    }
  } finally {
    for (const [id, ix] of before) if (busy.delete(id)) set(ix); // not answered: as it was
    L.redraw();
  }
  return out;
}

/**
 * Tests the indexers `ids` in one call (POST /indexers/test): [id, dredgr's TestResult, null] or
 * [id, null, the ApiError] for each tested or refused (one gone is left out of the list); throws
 * when the call itself fails.
 */
async function testMany(ids) {
  const {testing, tests, captchas} = L;
  const {go} = split(ids, testing);
  if (!go.length) return [];
  for (const id of go) testing.add(id);
  L.redraw();
  const out = [];
  try {
    const at = new Date().toISOString();
    for (const {id, test, problem} of await api("indexers/test", {method: "POST", body: {ids: go}})) {
      testing.delete(id);
      if (test) {
        tests.set(id, {...test, at});
        if (test.captcha || test.ok) captchas.set(id, has("POST /indexers/{id}/captcha/answer") && test.captcha);
        out.push([id, test, null]);
      } else if (problem.status === 404) forget(id);
      else out.push([id, null, problemOf(problem)]);
    }
  } finally {
    for (const id of go) testing.delete(id);
    L.redraw();
  }
  return out;
}

/**
 * Deletes the indexers `ids` in one call (DELETE /indexers): [id, "deleted" | "gone" | "busy" or the
 * ApiError] for each; the rows go from the list. Throws when the call itself fails.
 */
async function deleteMany(ids) {
  const {busy} = L;
  const {go, left} = split(ids, busy);
  if (!go.length) return left;
  for (const id of go) busy.set(id, "delete");
  L.redraw();
  const out = [...left];
  try {
    for (const {id, problem} of await api("indexers", {method: "DELETE", body: {ids: go}})) {
      busy.delete(id);
      if (!problem || problem.status === 404) forget(id);
      out.push([id, !problem ? "deleted" : problem.status === 404 ? "gone" : problemOf(problem)]);
    }
  } finally {
    for (const id of go) busy.delete(id);
    L.redraw();
  }
  return out;
}

/** The list read again now (after a bulk action: tags, statuses); false if it could not be. */
async function reload() {
  try {
    const [indexers, tags, profiles] = await L.load();
    if (!L.ui) return false;
    L.data = L.prepare(indexers, tags, profiles, L.data);
    L.draw();
    return true;
  } catch (e) {
    return false;
  }
}

/** Runs the bar's action `key` over the indexers `ids`; `from` is the button pressed (focus returns there). */
export async function start(key, ids, from) {
  if (isRunning()) return;
  const back = () => (from.isConnected ? from : null);
  if (key === "enable" || key === "disable") return switchAll(ids, key === "enable", false, back);
  if (key === "test") return testAll(ids, back);
  if (key === "priority") return priorityAll(ids, back);
  if (key === "tags") return tagsAll(ids, back);
  if (key === "delete") return deleteAll(ids, back);
}

// ---- running and saying what happened -------------------------------------------------------------

// work(part) for the ids in parts of CHUNK, one after the other, the bar showing "label n of m";
// true when Stop (or the key refused) cut it short. A part whose call failed: each of its ids in
// `fails` with the reason.
async function each(label, ids, work, fails) {
  const run = {label, done: 0, total: ids.length, stop: false};
  setRun(run);
  try {
    for (let at = 0; at < ids.length && !run.stop; at += CHUNK) {
      const part = ids.slice(at, at + CHUNK);
      try {
        await work(part);
      } catch (e) {
        if (e.kind === "unauthorized") break; // the shell asks for the key; the rest not tried
        for (const id of part) fails.push([id, describe(e)]);
      }
      run.done += part.length;
      setRun(run);
    }
  } finally {
    setRun(null);
  }
  return run.done < ids.length;
}

// Splits the ticked ids into those an action changes and those it leaves: listed in the config file,
// gone meanwhile, or already as asked (`already(ix)`).
function sort(ids, already) {
  const go = [];
  let file = 0;
  let same = 0;
  for (const id of ids) {
    const ix = indexerOf(id);
    if (!ix) continue;
    if (ix.source === "file") file++;
    else if (already?.(ix)) same++;
    else go.push(id);
  }
  return {go, file, same};
}

const named = fails => {
  const some = fails.slice(0, NAMED).map(([id, why]) => `${nameOf(id)}: ${why}`);
  return [some.join("; "), fails.length > NAMED ? `; and ${count(fails.length - NAMED)} more` : "", "."].join("");
};

/**
 * One note for a run: `did` ("Disabled") with the count done, or how many failed and why; what was
 * left and why. `fails`: [[id, reason]]. `tried`: how many were tried.
 */
function report({did, not, tried, done, fails, file = 0, same = 0, sameWords = "", stopped = false, action = null, back}) {
  const left = [
    stopped ? `Stopped: ${count(tried - done - fails.length)} not tried.` : "",
    file ? `${plural(file, "indexer")} listed in the config file left as ${file === 1 ? "it is" : "they are"}.` : "",
    same ? `${plural(same, "indexer")} ${sameWords}.` : "",
  ].filter(Boolean).join(" ");
  if (fails.length) {
    toast(`${count(fails.length)} of ${plural(tried, "indexer")} ${fails.length === 1 ? "was" : "were"} not ${not}`,
      {tone: "danger", detail: [named(fails), left].filter(Boolean).join(" "), action, back});
  } else if (done) {
    toast(`${did} ${plural(done, "indexer")}.`, {tone: stopped ? "warn" : "ok", detail: left, back});
  } else {
    toast(`Nothing to change`, {tone: "warn", detail: left || "No ticked indexer is left.", back});
  }
}

// The control that had the focus went away (a row deleted, the bar hidden): the list takes it.
function settle(back) {
  const a = document.activeElement;
  if (a && a !== document.body) return;
  const b = back();
  if (b && !b.closest("[hidden]")) b.focus();
  else restFocus();
}

// ---- enable, disable, test ------------------------------------------------------------------------

async function switchAll(ids, on, force, back) {
  const {go, file, same} = sort(ids, ix => ix.enable === on);
  const fails = [];
  const refused = [];
  let done = 0;
  const stopped = await each(on ? "Enabling" : "Disabling", go, async part => {
    for (const [id, result, error] of await changeMany(part, {enable: on}, {what: on ? "enable" : "disable", force,
      show: on ? null : ix => ({...ix, enable: false})})) {
      if (result === "saved") done++;
      else if (error) {
        fails.push([id, describe(error)]);
        if (on && !force && error.type) refused.push(id); // its test refused it (D-374): a value would fail again
      }
    }
  }, fails);
  report({did: on ? "Enabled" : "Disabled", not: on ? "enabled" : "disabled", tried: go.length, done, fails, file, same,
    sameWords: on ? "already enabled" : "already disabled", stopped, back,
    // dredgr tests what it enables and refuses a site that fails it: those saved untested.
    action: refused.length ? {label: refused.length === 1 ? "Enable anyway" : `Enable these ${count(refused.length)} anyway`,
      run: () => { if (!isRunning()) switchAll(refused, true, true, back); }} : null});
  settle(back);
}

async function testAll(ids, back) {
  const go = ids.filter(id => indexerOf(id));
  let passed = 0;
  const fails = [];
  const stopped = await each("Testing", go, async part => {
    for (const [id, found, failure] of await testMany(part)) {
      if (found?.ok) passed++;
      else fails.push([id, failure ? describe(failure) : found.captcha ? "the site's login asks for a captcha" : found.reason || "no reason given"]);
    }
  }, fails);
  await reload(); // the statuses the tests set
  if (fails.length) {
    toast(`${count(fails.length)} of ${plural(go.length, "indexer")} failed ${fails.length === 1 ? "its" : "their"} test`,
      {tone: "danger", detail: [named(fails), stopped ? `Stopped: ${count(go.length - passed - fails.length)} not tested.` : ""].filter(Boolean).join(" "), back});
  } else {
    toast(passed ? `${passed === go.length ? "All " : ""}${plural(passed, "indexer")} passed the test.` : "Nothing tested.",
      {tone: stopped ? "warn" : "ok", detail: stopped ? `Stopped: ${count(go.length - passed)} not tested.` : "", back});
  }
  settle(back);
}

// ---- dialogs --------------------------------------------------------------------------------------

/**
 * A modal question: resolves true for `ok`, false for Cancel or Escape. `check()` may refuse the
 * answer (it shows why itself); Enter in a field answers `ok` (the form's first button is Cancel).
 */
function ask({id, title, body, ok, danger = false, check = null}) {
  return new Promise(resolve => {
    const yes = h("button", {type: "submit", value: "ok", class: `btn ${danger ? "danger-btn" : "primary"}`}, ok);
    const form = h("form", {method: "dialog", novalidate: true},
      h("h2", {id: `${id}-title`}, title), body,
      h("div", {class: "dialog-actions"}, h("button", {type: "submit", value: "cancel", class: "btn", autofocus: danger}, "Cancel"), yes));
    const dialog = h("dialog", {class: "dialog", "aria-labelledby": `${id}-title`, id}, form);
    form.addEventListener("keydown", e => {
      if (e.key === "Enter" && e.target instanceof HTMLInputElement && e.target.type !== "checkbox") {
        e.preventDefault();
        form.requestSubmit(yes);
      }
    });
    form.addEventListener("submit", e => {
      if (e.submitter === yes && check && !check()) e.preventDefault();
    });
    dialog.addEventListener("close", () => {
      dialog.remove();
      resolve(dialog.returnValue === "ok");
    });
    (document.querySelector(".ix") || document.body).append(dialog);
    dialog.returnValue = "";
    dialog.showModal();
  });
}

function fieldError(el, text) {
  fill(el, text ? [icon("error"), h("span", null, text)] : null);
  return !text;
}

// ---- priority -------------------------------------------------------------------------------------

async function priorityAll(ids, back) {
  const values = new Set(ids.map(id => indexerOf(id)?.priority).filter(p => p !== undefined));
  const input = h("input", {type: "number", id: "bulk-prio", class: "input prio-input", min: "1", max: "50", step: "1",
    inputmode: "numeric", autofocus: true, "aria-describedby": "bulk-prio-hint bulk-prio-error",
    value: values.size === 1 ? String([...values][0]) : null, placeholder: values.size > 1 ? "Mixed" : null});
  const error = h("p", {id: "bulk-prio-error", class: "field-error"});
  const check = () => {
    const text = input.value.trim();
    const n = Number(text);
    const bad = !/^\d+$/.test(text) || n < 1 || n > 50 ? "Enter a whole number from 1 to 50." : "";
    if (bad) input.setAttribute("aria-invalid", "true");
    else input.removeAttribute("aria-invalid");
    return fieldError(error, bad);
  };
  const now = [...values].sort((a, b) => a - b);
  const yes = await ask({id: "bulk-prio-dialog", title: `Set the priority of ${plural(ids.length, "indexer")}`, ok: "Set priority", check,
    body: h("div", {class: "field"},
      h("label", {for: "bulk-prio", class: "label"}, "Priority"), input,
      h("p", {id: "bulk-prio-hint", class: "muted field-hint"}, "1 = the apps' first choice, 50 = last. ",
        now.length === 1 ? `Now ${now[0]} for ${ids.length === 1 ? "it" : "all"}.` : now.length ? `Now ${now[0]} to ${now.at(-1)}.` : ""),
      error)});
  if (!yes) return back()?.focus();
  const n = Number(input.value.trim());
  const {go, file, same} = sort(ids, ix => ix.priority === n);
  const fails = [];
  let done = 0;
  const stopped = await each("Saving", go, async part => {
    for (const [id, r, e] of await changeMany(part, {priority: n}, {what: "priority", force: true, show: ix => ({...ix, priority: n})})) {
      if (r === "saved") done++;
      else if (e) fails.push([id, describe(e)]);
    }
  }, fails);
  report({did: `Priority ${n} set on`, not: "changed", tried: go.length, done, fails, file, same, sameWords: `already at ${n}`, stopped, back});
  settle(back);
}

// ---- tags -----------------------------------------------------------------------------------------
// Each tag a box with three states, as the ticked indexers hold it: all of them (ticked), none
// (clear), some (a dash, left as it is). A press goes some -> all -> none -> some (the dash only
// for a tag some held to begin with). New tags are made when the answer is given.

const LABEL = /^[A-Za-z0-9-]+$/;

async function tagsAll(ids, back) {
  const held = new Map(); // tag id -> how many of the ticked hold it
  for (const id of ids) for (const t of indexerOf(id)?.tags || []) held.set(t, (held.get(t) || 0) + 1);
  const options = []; // {id (null for new), label, start, state, box}
  const list = h("div", {class: "tag-options", role: "group", "aria-label": "Tags"});
  const empty = h("p", {class: "muted"}, "No tags yet.");
  function addOption(id, label, start, state = start) {
    const box = h("input", {type: "checkbox", class: "pick", id: `bulk-tag-${options.length}`});
    const n = id === null ? 0 : held.get(id) || 0;
    // Beside each tag what saving does with it: how many hold it while unchanged, else the change.
    const effect = h("span", {class: "muted tag-held"});
    const show = () => {
      box.checked = o.state === "all";
      box.indeterminate = o.state === "some";
      const what = o.state === o.start ? (n && n < ids.length ? `${count(n)} of ${count(ids.length)}` : "")
        : o.state === "all" ? `add to ${count(ids.length - n)}` : o.state === "none" ? `remove from ${count(n)}` : "";
      fill(effect, id === null && what ? `new, ${what}` : what);
      effect.classList.toggle("changes", o.state !== o.start);
    };
    const o = {id, label, start, state, box, show};
    box.addEventListener("click", () => {
      o.state = o.state === "some" ? "all" : o.state === "all" ? "none" : o.start === "some" ? "some" : "all";
      show();
    });
    show();
    list.append(h("label", {class: "tag-option", for: box.id}, box, h("span", {class: "tag-name"}, label), effect));
    empty.hidden = true;
    options.push(o);
    return o;
  }
  for (const t of L.data?.allTags || []) {
    const n = held.get(t.id) || 0;
    addOption(t.id, t.label, n === 0 ? "none" : n === ids.length ? "all" : "some");
  }
  empty.hidden = options.length > 0;
  const error = h("p", {id: "bulk-tag-error", class: "field-error"});
  let adder = null;
  if (has("POST /tags")) {
    const input = h("input", {type: "text", id: "bulk-tag-new", class: "input", autocomplete: "off", spellcheck: "false",
      "aria-describedby": "bulk-tag-error", "aria-label": "New tag", placeholder: "New tag"});
    const add = h("button", {type: "button", class: "btn"}, "Add");
    const run = () => {
      const label = input.value.trim().toLowerCase();
      if (!label) return input.focus();
      if (!LABEL.test(label)) {
        input.setAttribute("aria-invalid", "true");
        fieldError(error, "A tag takes letters, digits and “-” only.");
        return input.focus();
      }
      input.removeAttribute("aria-invalid");
      fieldError(error, "");
      const o = options.find(x => x.label.toLowerCase() === label) || addOption(null, label, "none", "all");
      o.state = "all";
      o.show();
      input.value = "";
      o.box.scrollIntoView({block: "nearest"});
      input.focus();
    };
    add.addEventListener("click", run);
    input.addEventListener("keydown", e => {
      if (e.key !== "Enter") return;
      e.preventDefault();
      e.stopPropagation();
      run();
    });
    adder = h("div", {class: "input-row"}, input, add);
  }
  const first = options[0]?.box;
  if (first) first.autofocus = true;
  const yes = await ask({id: "bulk-tags-dialog", title: `Tags of ${plural(ids.length, "indexer")}`, ok: `Save for ${plural(ids.length, "indexer")}`,
    body: [list, empty, adder, error]});
  if (!yes) return back()?.focus();
  const changed = options.filter(o => o.state !== o.start);
  if (!changed.length) return back()?.focus();
  // New tags first (dredgr finds one of the same label instead of making it twice).
  for (const o of changed.filter(x => x.id === null && x.state === "all")) {
    try {
      const t = await api("tags", {method: "POST", body: {label: o.label}});
      learnTag(t);
      o.id = t.id;
    } catch (e) {
      if (e.kind !== "unauthorized") toast(`The tag ${o.label} was not made`, {tone: "danger", detail: describe(e), back});
      return back()?.focus();
    }
  }
  const add = changed.filter(o => o.state === "all" && o.id !== null).map(o => o.id);
  const drop = new Set(changed.filter(o => o.state === "none" && o.id !== null).map(o => o.id));
  // dredgr adds and takes off the tags over each indexer's own as it is then (no read first).
  const body = {tagsAdded: add, tagsRemoved: [...drop]};
  const next = tags => [...tags.filter(t => !drop.has(t)), ...add.filter(t => !tags.includes(t))];
  const same = (a, b) => a.length === b.length && a.every((t, i) => t === b[i]);
  const {go, file, same: already} = sort(ids, ix => same(next(ix.tags), ix.tags));
  const fails = [];
  let done = 0;
  const stopped = await each("Saving", go, async part => {
    for (const [id, r, e] of await changeMany(part, body, {what: "tags", force: true, show: ix => ({...ix, tags: next(ix.tags)})})) {
      if (r === "saved") done++;
      else if (e) fails.push([id, describe(e)]);
    }
  }, fails);
  await reload(); // the tag filter's list and counts
  report({did: "Tags changed on", not: "changed", tried: go.length, done, fails, file, same: already, sameWords: "already tagged so", stopped, back});
  settle(back);
}

// ---- delete ---------------------------------------------------------------------------------------

async function deleteAll(ids, back) {
  const {go, file} = sort(ids);
  if (!go.length) {
    toast("Nothing to delete", {tone: "warn", detail: "The ticked indexers are listed in the config file: change them there.", back});
    return;
  }
  const names = go.slice(0, 5).map(id => h("li", null, h("bdi", null, nameOf(id))));
  const yes = await ask({id: "bulk-delete-dialog", danger: true, title: `Delete ${plural(go.length, "indexer")}?`,
    ok: `Delete ${plural(go.length, "indexer")}`,
    body: [h("ul", {class: "name-list"}, names, go.length > 5 ? h("li", {class: "muted"}, `and ${count(go.length - 5)} more`) : null),
      h("p", {class: "muted"}, `${go.length === 1 ? "Its feed stops" : "Their feeds stop"} answering and dredgr removes ${go.length === 1 ? "it" : "them"} from the apps. This cannot be undone.`),
      file ? h("p", {class: "muted"}, `${plural(file, "indexer")} listed in the config file ${file === 1 ? "stays" : "stay"}.`) : null,
      go.length > 1 && go.length === (L.data?.rows.length ?? 0) ? h("p", {class: "danger-note"}, "That is every indexer: the apps will have none left.") : null]});
  if (!yes) return back()?.focus();
  const fails = [];
  let done = 0;
  const stopped = await each("Deleting", go, async part => {
    for (const [id, r] of await deleteMany(part)) {
      if (r === "deleted" || r === "gone") done++;
      else if (r instanceof Error) fails.push([id, describe(r)]);
      else fails.push([id, "another change was being saved"]);
    }
  }, fails);
  unpick(go.filter(id => !indexerOf(id)));
  await reload();
  report({did: "Deleted", not: "deleted", tried: go.length, done, fails, file, stopped, back});
  settle(back);
}

/** One indexer's delete, asked first (indexers.js reads it here, off its first load; U-47); `back`
 * takes the focus on a no. */
export function confirmDelete(id, back, {remove, home, root}) {
  const name = nameOf(id);
  const dialog = h("dialog", {class: "dialog", "aria-labelledby": "ix-delete-title", "aria-describedby": "ix-delete-what"},
    h("form", {method: "dialog"},
      h("h2", {id: "ix-delete-title"}, "Delete ", h("bdi", null, name), "?"),
      h("p", {id: "ix-delete-what", class: "muted"}, "Its feed stops answering and dredgr removes it from the apps. This cannot be undone."),
      h("div", {class: "dialog-actions"},
        h("button", {type: "submit", value: "cancel", class: "btn", autofocus: true}, "Cancel"),
        h("button", {type: "submit", value: "delete", class: "btn danger-btn"}, "Delete"))));
  dialog.addEventListener("close", () => {
    dialog.remove();
    if (dialog.returnValue === "delete") remove(id);
    else (back?.isConnected ? back : home(id, "del"))?.focus();
  });
  (root || document.body).append(dialog);
  dialog.returnValue = "";
  dialog.showModal();
}
