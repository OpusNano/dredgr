import {api} from "../api.js";
import {h, fill, bar, focusSoon} from "../dom.js";
import {has} from "../openapi.js";
import {field, say, input, checkAsLeft, working, track, refused, explain} from "../form.js";
import {same} from "../input.js";
import {toast, testReason} from "../toast.js";

export const title = text => {
  fill(document.getElementById("title") || h("i"), text);
  document.title = `${text} · dredgr`;
};

/** A form's place while its reads are on the way; `lead` goes above the fields. */
export const skeleton = lead => h("div", {class: "add-form", "aria-busy": "true"}, lead, Array.from({length: 4}, () =>
  h("div", {class: "field"}, bar(), h("div", {class: "input skeleton-box"}))));

/** GET `path` when the API has `op`: a promise of its answer, or of null when it is refused (the form goes without it). */
export const soft = (signal, op, path) => has(op) ? api(path, {signal}).catch(e => {
  if (e.name === "AbortError" || e.kind === "unauthorized") throw e;
  return null;
}) : Promise.resolve(null);

/** The tags, sorted by label: a promise of null when they cannot be read. */
export const readTags = signal => soft(signal, "GET /tags", "tags").then(t => t?.toSorted((a, b) => a.label.localeCompare(b.label)));

/**
 * The name field `<p>-name` and its check ([field, why]). A new one is called `base`, numbered
 * ("Proxy (2)") past the names of `list` (each {id, name}); no two of them share a name, case aside.
 */
export function nameField(p, noun, list, record, base, required = false) {
  const names = new Set(list.filter(x => x.id !== record?.id).map(x => x.name.toLowerCase()));
  let free = base;
  for (let n = 2; !record && names.has(free.toLowerCase()); n++) free = `${base} (${n})`;
  const fld = field(`${p}-name`, "Name", input(`${p}-name`, {value: record ? record.name : free, required, dir: "auto"}), "What dredgr calls it.");
  return [fld, () => {
    const v = fld.control.value.trim();
    return !v ? "Give it a name." : names.has(v.toLowerCase()) ? `Another ${noun} is called “${v}”.` : null;
  }];
}

/**
 * Why `text`, an http(s) address, will be refused, or null: `empty` when there is none. The words
 * given as `user`, `query` and `hash` refuse a user name, a query and a fragment; those not given are allowed.
 */
export function addressProblem(text, empty, {user, query, hash} = {}) {
  if (!text) return empty;
  let u;
  try { u = new URL(text); } catch (e) { return "Enter a whole address, starting with http:// or https://."; }
  if (!/^https?:$/.test(u.protocol)) return "The address must start with http:// or https://.";
  if (/\s/.test(text)) return "Leave spaces out of the address.";
  if (user && (u.username || u.password)) return user;
  if (query && (u.search || text.includes("?"))) return query;
  if (hash && (u.hash || text.includes("#"))) return hash;
  return null;
}

/** Why a save failed, in words: dredgr's own, or that it is not answering. */
export const failure = e => e.kind === "unreachable" ? "dredgr is not answering. Nothing was saved; try again once it is back." : e.problem?.detail || e.message;

/**
 * Lays out an add or edit form in `el` and saves it to the API: POST `path` for a new one, PUT
 * `path/{id}` for `record`. A save checks every field first, makes the new tags, and goes nowhere
 * when nothing changed (`inputOf(record)` equals `body()`). When `tests()` it is tested before it
 * is saved; a failed test offers "Save without testing" (forceSave), with `failedNote` above it.
 *
 * spec: p (id prefix), noun, path, record (or null), list (hash of all), back ([href, text] of a new
 * one), head, facts, fields, checks ([field, why], the name's first: each checked as it is left and
 * at a save), atSave (checked at a save only), tags (a tagPicker, or null: the record's tags are
 * kept), body() (the input but its tags), inputOf (tags ascending), focus (a field), tests(), testing
 * (status while testing), idle() (status meanwhile), saved(saved) (the toast's detail), failedHead,
 * failedNote, count (status counts the wrong fields).
 * Returns the form.
 */
export function recordForm(el, signal, spec) {
  const {p, noun, path, record: r, list, tags, idle = () => "", tests = () => true} = spec;
  const checks = [...spec.checks, ...tags?.check ? [tags.check] : []];
  const body = () => ({...spec.body(), tags: tags ? tags.ids() : r ? r.tags.toSorted((a, b) => a - b) : []});
  const [name] = checks[0];
  const submit = h("button", {type: "submit", class: "btn primary", id: `${p}-save`}, "Save");
  const status = h("p", {class: "add-status muted set-said", role: "status"});
  const problem = h("div", {class: "import-problem", role: "alert", id: `${p}-problem`});
  const away = r ? `${list}/${r.id}` : list;
  const f = h("form", {class: "add-fields", novalidate: true, "aria-labelledby": "add-title"}, spec.fields,
    h("div", {class: "form-actions"}, submit, h("a", {class: "btn", href: away}, "Cancel"), status), problem);
  const [backTo, backText] = r ? [away, `Back to the ${noun}`] : spec.back;
  fill(el, h("div", {class: "add-form"},
    h("a", {class: "back-link always", href: backTo}, h("span", null, backText)),
    h("div", {class: "add-head"}, h("h2", {id: "add-title", dir: "auto"}, r ? r.name : spec.head), h("p", {class: "add-facts"}, spec.facts)), f));
  fill(status, idle());

  const state = track(f, signal, r?.name);
  checkAsLeft(el.querySelector(".add-form"), checks);
  f.addEventListener("input", () => { if (!state.busy) fill(status, idle()); });

  const save = async force => {
    if (state.busy) return;
    fill(problem);
    if (refused([...checks, ...spec.atSave ?? []], spec.count ? status : null)) return;
    const tested = tests();
    const test = tested && !force;
    state.busy = true;
    const after = working(submit, status, test ? "Testing…" : "Saving…", test ? spec.testing : "");
    let v = body();
    try {
      await tags?.prepare();
      v = body();
      if (r && !force && same(v, spec.inputOf(r))) {
        state.done = true;
        toast(`Nothing changed in ${r.name}.`);
        location.hash = away;
        return;
      }
      const saved = await api(r ? `${path}/${r.id}` : path, {method: r ? "PUT" : "POST", body: v, query: force ? {forceSave: "true"} : null});
      state.done = true;
      const words = `${r ? "Saved" : "Added"} ${saved.name}${force && tested ? " without testing it" : ""}.`;
      const there = `${list}/${saved.id}`;
      const detail = spec.saved?.(saved);
      if (signal.aborted) toast(words, {detail, action: {label: "Show it", run: () => { location.hash = there; }}});
      else {
        toast(words, {detail});
        location.hash = there;
      }
    } catch (e) {
      if (e.name === "AbortError" || e.kind === "unauthorized") return;
      const why = failure(e);
      if (signal.aborted) return toast(r ? `The changes to ${r.name} were not saved` : `${v.name} was not added`, {tone: "danger", detail: why});
      if (e.status === 409 && /^name: /.test(why)) {
        say(name, `Another ${noun} has this name.`);
        return name.control.focus();
      }
      // A failed test is the 400 whose problem type says so; any other 400 is a value, shown as dredgr says it.
      const failed = e.type === "test-failed" && testReason(e);
      const anyway = failed ? h("button", {type: "button", class: "btn", id: `${p}-anyway`}, "Save without testing") : null;
      anyway?.addEventListener("click", () => save(true));
      const gone = e.status === 404 && r;
      requestAnimationFrame(() => problem.scrollIntoView({block: "nearest"}));
      explain(problem, e.tag ? `Not saved: the tag “${e.tag}” was not made` : gone ? `Not saved: the ${noun} is gone`
        : failed ? spec.failedHead || "Not saved: the test failed" : "Not saved", gone ? "It was deleted after this page read it." : failed || why,
      {note: anyway && spec.failedNote, ways: [anyway]});
      (anyway || submit).focus();
    } finally {
      state.busy = false;
      after(idle());
    }
  };
  f.addEventListener("submit", e => {
    e.preventDefault();
    save(false);
  });
  focusSoon(signal, () => spec.focus.control);
  return f;
}
