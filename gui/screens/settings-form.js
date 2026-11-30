// Settings' form of rows (GUI.md screen 10, U-39): each setting a row, its source said (one set at
// start is shown, not changed; one set here can be reset), only what changed saved, all or nothing.
// The General tab, the Definitions' source and the Backups' schedule are made of it.

import {api} from "../api.js";
import {h, fill, icon} from "../dom.js";
import {say, input, wholeProblem, whole, checkAsLeft, focusBad} from "../form.js";
import {has} from "../openapi.js";
import {toast} from "../toast.js";
import {problemBox, said} from "./settings.js";

export const SOURCE = {file: "the config file", environment: "a DREDGR_* environment variable", flag: "a command-line flag"};
const LATER = new Set(["listen", "urlBase"]); // at the next start


export const describe = e => e.kind === "unreachable" ? "dredgr is not answering. Nothing was saved; try again once it is back."
  : e.problem?.detail || e.problem?.title || String(e.message || e);

/** A Save button idle until something changes (G-5): aria-disabled keeps its focus; a press says "Nothing changed". */
export function idle(b, yes, words = "Save") {
  fill(b, words);
  b.setAttribute("aria-disabled", String(yes));
  b.classList.toggle("idle", yes);
}

// One row's control and how its value is read and checked.
function control(r, id, value, locked) {
  const attrs = {disabled: locked};
  if (r.kind === "choice") {
    const boxes = Object.entries(r.choices).map(([k, [label, hint]]) => h("div", {class: "check-field"},
      h("label", {class: "check", for: `${id}-${k}`}, h("input", {type: "radio", class: "pick", name: id, id: `${id}-${k}`, value: k,
        checked: k === value, "aria-describedby": `${id}-${k}-hint`, ...attrs}), h("span", null, label)),
      h("p", {class: "field-hint muted", id: `${id}-${k}-hint`}, hint)));
    const el = h("div", {class: "set-choices"}, boxes);
    return {el, focus: el.querySelector("input"), get: () => el.querySelector("input:checked")?.value ?? value};
  }
  if (r.kind === "select") {
    const sel = h("select", {id, class: "input select", ...attrs}, Object.entries(r.choices).map(([k, [label]]) => h("option", {value: k, selected: k === value}, label)));
    return {el: sel, focus: sel, get: () => sel.value};
  }
  const inp = input(id, {value: value ?? "", class: `input${r.mono ? " mono" : ""}${r.kind === "whole" ? " set-num" : ""}`,
    inputmode: r.kind === "whole" ? "numeric" : null, placeholder: r.placeholder, dir: r.mono ? "ltr" : "auto", ...attrs});
  const el = r.unit ? h("div", {class: "set-unit"}, inp, h("span", {class: "muted"}, r.unit)) : inp;
  return {el, focus: inp, input: inp, get: () => r.kind === "whole" ? whole(inp.value) : inp.value.trim(),
    check: () => r.kind === "whole" ? (inp.value.trim() ? wholeProblem(inp.value, r.min, r.max) : "Enter a number.") : r.check?.(inp.value.trim()) ?? null};
}

/**
 * The form of `sections` (each {title, note, rows}; no title: rows under the caller's heading) over the settings `start`: built again from the
 * settings each save or reset answers, keeping what was typed in the other rows. `onSaved(s)` after. `save`: the button's
 * words, then a secondary button (a page whose primary is another, Backups). A save's answer is said beside it (U-51).
 */
export function settingsForm(start, sections, id, onSaved, save_) {
  let s = start;
  const el = h("div", {class: "set-form"});
  let rows = []; // {r, c, f, was}
  let saving = false;
  let mark = () => {}; // the changed rows marked, Save idle when none (G-5)
  const value = r => s[r.name];
  const changed = () => rows.filter(x => !x.locked && JSON.stringify(x.c.get()) !== JSON.stringify(x.was));
  const snapshot = () => new Map(changed().map(x => [x.r.name, x.c.input ? x.c.input.value : x.c.get()]));

  function build(typed) {
    rows = [];
    const submit = h("button", {type: "submit", class: save_ ? "btn" : "btn primary", id: `${id}-save`}, save_ || "Save");
    const status = h("p", {class: "add-status muted set-said", role: "status", id: `${id}-said`});
    const problem = h("div", {class: "import-problem", role: "alert", id: `${id}-problem`});
    const f = h("form", {class: "set-fields", novalidate: true, "aria-label": "Settings"},
      sections.map(sec => h("section", {class: "set-section", "aria-labelledby": sec.title ? `${id}-${sec.title.replace(/\W+/g, "-")}` : null},
        sec.title ? h("div", {class: "set-section-head"}, h("h2", {id: `${id}-${sec.title.replace(/\W+/g, "-")}`}, sec.title),
          sec.note ? h("p", {class: "muted"}, sec.note) : null) : null,
        h("div", {class: "set-rows"}, sec.rows.map(r => row(r, typed))))),
      // Nothing to save when every row is set at start.
      h("div", {class: "form-actions", hidden: rows.every(x => x.locked)}, submit, status), problem);
    fill(el, f);
    checkAsLeft(f, rows.filter(x => x.c.check).map(x => [x.f, x.c.check]));
    f.addEventListener("submit", e => {
      e.preventDefault();
      save(submit, status, problem);
    });
    mark = () => {
      const c = changed();
      for (const x of rows) x.f.box.classList.toggle("changed", c.includes(x));
      idle(submit, !c.length, save_);
    };
    mark();
    f.addEventListener("input", () => {
      fill(status); // what it said is of the form before
      mark();
    });
  }

  // A row's default as the row shows a value (GET /settings' `defaults`), after a colon.
  function byDefault(r) {
    const d = s.defaults?.[r.name];
    if (d == null) return null;
    const shown = r.choices ? r.choices[d]?.[0] ?? String(d) : r.unit ? `${d} ${r.unit}` : d === "" ? "empty" : h("bdi", {class: r.mono ? "mono" : null}, d);
    return [": ", shown];
  }

  function row(r, typed) {
    const src = s.sources?.[r.name] || "default";
    const locked = !!SOURCE[src] || !has("PATCH /settings");
    const rid = `${id}-${r.name}`;
    const c = control(r, rid, typed?.has(r.name) && !r.kind.match(/whole|text/) ? typed.get(r.name) : value(r), locked);
    if (typed?.has(r.name) && c.input) c.input.value = typed.get(r.name);
    const err = h("p", {class: "field-error", id: `${rid}-error`});
    const hint = h("p", {class: "field-hint muted", id: `${rid}-hint`}, r.hint);
    const reset = src === "api" && has("DELETE /settings/{name}") ? h("button", {type: "button", class: "set-reset", id: `${rid}-reset`}, "Reset") : null;
    reset?.addEventListener("click", () => resetOne(r, reset));
    const source = SOURCE[src] ? h("p", {class: "set-source", id: `${rid}-source`}, icon("off"), h("span", null, `Set by ${SOURCE[src]}: change it there, then restart dredgr.`))
      : reset ? h("p", {class: "set-source", id: `${rid}-source`}, h("span", null, "Changed from its default", byDefault(r), "."), reset) : null;
    // What is in use: until the next start when it differs, or (`always`) where the value leads.
    const now = r.inUse && (r.always || s[r.inUse] !== value(r)) ? h("p", {class: "set-source", id: `${rid}-now`}, r.always ? null : icon("notice"),
      h("span", null, r.always || "In use until the next start", ": ", h("bdi", {class: "mono"}, s[r.inUse] || "none"))) : null;
    const ids = [`${rid}-hint`, source && `${rid}-source`, now && `${rid}-now`, `${rid}-error`].filter(Boolean).join(" ");
    const choice = r.kind === "choice";
    // A choice of several is its own group, the name its legend; any other control has a label.
    if (!choice) c.focus.setAttribute("aria-describedby", ids);
    const name = choice ? h("legend", {class: "label"}, r.label) : h("label", {class: "label", for: rid}, r.label);
    const what = h("div", {class: "set-what"}, name, hint, source, now);
    const box = choice ? h("fieldset", {class: "set-row wide", "aria-describedby": ids}, what, h("div", {class: "set-control"}, c.el, err))
      : h("div", {class: "set-row"}, what, h("div", {class: "set-control"}, c.el, err));
    if (r.kind === "select") {
      // The level's meaning under it, as chosen.
      const means = h("p", {class: "field-hint muted", "aria-live": "polite"});
      const say_ = () => fill(means, r.choices[c.get()]?.[1] || "");
      say_();
      c.el.addEventListener("change", say_);
      box.lastChild.append(means);
    }
    rows.push({r, c, f: {box, control: c.focus, err}, was: value(r), locked});
    return box;
  }

  async function save(submit, status, problem) {
    if (saving) return;
    let bad = null, n = 0;
    for (const x of rows) {
      if (x.locked || !x.c.check) continue;
      const w = x.c.check();
      say(x.f, w);
      if (w) n++;
      if (w && !bad) bad = x;
    }
    fill(problem);
    if (bad) {
      said(status, false, n === 1 ? "1 setting needs fixing." : `${n} settings need fixing.`);
      return focusBad(bad.c.focus);
    }
    const todo = changed();
    if (!todo.length) return fill(status, "Nothing changed.");
    saving = true;
    submit.setAttribute("aria-disabled", "true");
    fill(submit, "Saving…");
    try {
      s = await api("settings", {method: "PATCH", body: Object.fromEntries(todo.map(x => [x.r.name, x.c.get()]))});
      const later = todo.filter(x => LATER.has(x.r.name));
      build();
      el.querySelector(`#${id}-save`)?.focus(); // where it was: the form is new
      said(el.querySelector(`#${id}-said`), true, todo.length === 1 ? `${todo[0].r.label}: saved.` : "Settings saved.",
        later.length ? ` ${later.map(x => x.r.label).join(" and ")}: from the next start of dredgr.` : "");
      onSaved?.(s);
    } catch (e) {
      if (e.name === "AbortError" || e.kind === "unauthorized") return;
      if (!submit.isConnected) return toast("The settings were not saved", {tone: "danger", detail: describe(e)});
      const x = rows.find(y => (e.problem?.detail || "").includes(y.r.name));
      if (x && e.status === 400) say(x.f, describe(e).replace(new RegExp(`^${x.r.name}: `), ""));
      problemBox(problem, e.status === 409 ? "Not saved: set at start" : "Not saved", describe(e));
      (x && e.status === 400 ? x.c.focus : submit).focus();
    } finally {
      saving = false;
      if (submit.isConnected) mark();
    }
  }

  async function resetOne(r, button) {
    if (saving) return;
    const keep = snapshot();
    keep.delete(r.name);
    button.setAttribute("aria-disabled", "true");
    try {
      s = await api(`settings/${encodeURIComponent(r.name)}`, {method: "DELETE"});
      build(keep);
      (el.querySelector(`#${id}-${r.name}`) || el.querySelector(`[name="${id}-${r.name}"]`))?.focus();
      toast(`${r.label}: back to its default.`, {detail: LATER.has(r.name) ? "From the next start of dredgr." : ""});
      onSaved?.(s);
    } catch (e) {
      if (e.name === "AbortError" || e.kind === "unauthorized") return;
      button.removeAttribute("aria-disabled");
      toast(`${r.label} was not reset`, {tone: "danger", detail: describe(e)});
    }
  }

  build();
  return {el, dirty: () => !saving && changed().length > 0, name: null, settings: () => s};
}
