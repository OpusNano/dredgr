import {h, icon, fill, plural} from "./dom.js";
import {api} from "./api.js";
import {has} from "./openapi.js";

export const optional = label => [label, " ", h("span", {class: "optional"}, "(optional)")];

/**
 * Focuses the first field a save found wrong: opened if a closed <details> holds it, and
 * scrolled only as far as needed to show its whole box, its label just under a sticky top bar
 * (scroll-padding). `focus()` alone centres a field out of view, which on a phone leaves what is
 * above it, such as the form's back link, a sliver under the top bar where a tap leaves the form.
 */
export function focusBad(control) {
  const closed = control.closest("details:not([open])");
  if (closed) closed.open = true;
  control.focus({preventScroll: true});
  (control.closest(".field, .set-row") || control).scrollIntoView({block: "nearest"});
}

/** Leaving a form with changes: discard.js asks whether to (read then); unread, the form stays. */
export const ask = name => import("./discard.js").then(m => m.discard(name), () => false);

export function field(id, label, control, hint, extra) {
  const err = h("p", {class: "field-error", id: `${id}-error`});
  control.setAttribute("aria-describedby", [hint ? `${id}-hint` : null, `${id}-error`].filter(Boolean).join(" "));
  const box = h("div", {class: "field"}, h("label", {class: "label", for: id}, label), extra || control, err,
    hint ? h("p", {class: "field-hint muted", id: `${id}-hint`, dir: "auto"}, hint) : null);
  return {box, control, err};
}

/**
 * A checkbox or radio with its label and, when there is one, its `hint` below: `input` is the
 * element or its attributes (type and id at least).
 */
export function choice(input, label, hint, cls = "check-field") {
  const box = input instanceof Element ? input : h("input", {class: "pick", "aria-describedby": hint ? `${input.id}-hint` : null, ...input});
  return h("div", {class: cls}, h("label", {class: "check", for: box.id}, box, h("span", null, label)),
    hint ? h("p", {class: "field-hint muted", id: `${box.id}-hint`}, hint) : null);
}

/**
 * Shows `button` busy as `label` and `status`, when given, as `text`: the function returned (a
 * no-op once `button` left the page) puts `button` back as it was and `status` to its argument.
 */
export function working(button, status, label, text) {
  const was = [...button.childNodes];
  button.setAttribute("aria-disabled", "true");
  fill(button, label);
  if (status) fill(status, text);
  return idle => {
    if (!button.isConnected) return;
    button.removeAttribute("aria-disabled");
    fill(button, ...was);
    if (status) fill(status, idle);
  };
}

export function say(f, text) {
  fill(f.err, ...(text ? [icon("error"), h("span", null, text)] : []));
  f.control.setAttribute("aria-invalid", text ? "true" : "false");
}

export const input = (id, attrs) => h("input", {id, class: "input", autocomplete: "off", spellcheck: "false", ...attrs});

export function secretInput(id, what, attrs) {
  const control = input(id, {type: "password", class: "input mono", ...attrs});
  const reveal = h("button", {type: "button", class: "btn icon-btn", "aria-label": `Show the ${what} as typed`, title: `Show the ${what} as typed`, "aria-pressed": "false",
    "aria-controls": id}, icon("eye"));
  reveal.addEventListener("click", () => {
    const shown = control.type === "text";
    control.type = shown ? "password" : "text";
    reveal.setAttribute("aria-pressed", String(!shown));
    reveal.replaceChildren(icon(shown ? "eye" : "eyeOff"));
  });
  return {control, row: h("div", {class: "input-row"}, control, reveal)};
}

const fmt = new Intl.NumberFormat("en");
const NO_REAL_LIMIT = 2 ** 31 - 1;

/**
 * Why `text` is not a whole number from `min` to `max`, or null; empty is null too (the caller says
 * whether a value is needed). Digits only: "1,5" or "2.5" is refused, never read as 15 or rounded.
 */
export function wholeProblem(text, min, max) {
  const t = text.trim();
  if (!t) return null;
  const n = /^\d+$/.test(t) ? Number(t) : NaN;
  if (n >= min && n <= max) return null;
  return max >= NO_REAL_LIMIT ? `Enter a whole number, ${fmt.format(min)} or more.` : `Enter a whole number from ${fmt.format(min)} to ${fmt.format(max)}.`;
}

/** The whole number `text` holds (wholeProblem said it is one), or null when empty. */
export const whole = text => (text.trim() ? Number(text.trim()) : null);

/**
 * Checks each field of `checks` ([field, why]) when left, and again as it is corrected once it
 * showed a problem. Left by a press on something else in `box`, its message
 * waits until that press's click has landed (a message appearing between press and release moves
 * what is below from under the pointer); left for Save, Cancel or the way back, none (Save checks
 * all), that press over at its release. Safari does not focus a button it clicks: the press says it.
 * `onPress` runs at each press in `box`.
 */
export function checkAsLeft(box, checks, onPress) {
  let pressing = null; // "leave" (Save, Cancel, back) or "other"
  const later = [];
  box.addEventListener("pointerdown", e => {
    onPress?.();
    pressing = e.target.closest(".form-actions, .back-link") ? "leave" : "other";
    addEventListener("pointerup", () => {
      if (pressing === "leave") pressing = null;
      setTimeout(() => {
        pressing = null;
        for (const g of later.splice(0)) g();
      }, 0);
    }, {once: true});
  });
  for (const [fld, why] of checks) {
    const c = fld.control;
    c.addEventListener("blur", e => {
      if (pressing === "leave" || e.relatedTarget?.closest?.(".form-actions, .back-link") || !c.value.trim()) return;
      const run = () => { if (c.isConnected) say(fld, why()); };
      if (pressing) later.push(run);
      else run();
    });
    c.addEventListener(c.tagName === "SELECT" ? "change" : "input", () => { if (c.getAttribute("aria-invalid") === "true") say(fld, why()); });
  }
}

const LABEL = /^[a-z0-9-]+$/;

/**
 * A form's tags (the indexer and app forms'): a box per tag of `tags` (/tags, sorted), those
 * in `held` ticked; one typed is added ticked, made by `prepare()` (POST /tags) when the form is
 * saved. `p` prefixes the ids. {box, check ([field, why] or null), ids() ascending, prepare()}.
 */
export function tagPicker(p, tags, held, hint) {
  const picks = []; // {id (null: to make), label, box}
  const list = h("div", {class: "tag-picks"});
  const pick = (id, label, on) => {
    const box = h("input", {type: "checkbox", class: "pick", id: `${p}-tag-${picks.length}`, checked: on});
    list.append(h("label", {class: "tag-pick", for: box.id}, box, h("span", null, label)));
    picks.push({id, label, box});
    return box;
  };
  for (const t of tags) pick(t.id, t.label, held.includes(t.id));
  let fresh = null, adder = null;
  const problem = () => {
    const v = fresh.control.value.trim();
    if (!v || LABEL.test(v.toLowerCase())) return null;
    const dashed = v.toLowerCase().replace(/\s+/g, "-");
    return LABEL.test(dashed) ? `A tag has no spaces: ${dashed}, for one.` : "A tag takes letters, digits and “-” only.";
  };
  const take = () => {
    const label = fresh?.control.value.trim().toLowerCase();
    if (!label || problem()) return;
    const have = picks.find(x => x.label === label);
    (have ? have.box : pick(null, label, true)).checked = true;
    fresh.control.value = "";
  };
  if (has("POST /tags")) {
    fresh = field(`${p}-tag-new`, "New tag", input(`${p}-tag-new`, {maxlength: 64, "aria-label": "New tag", placeholder: "New tag"}), null);
    const button = h("button", {type: "button", class: "btn"}, "Add");
    const add = () => {
      say(fresh, problem());
      take();
      fresh.control.focus();
    };
    button.addEventListener("click", add);
    fresh.control.addEventListener("keydown", e => {
      if (e.key !== "Enter") return;
      e.preventDefault(); // not the form's submit
      add();
    });
    adder = h("div", {class: "input-row tag-new"}, fresh.control, button);
  }
  const box = h("fieldset", {class: "field multi", "aria-describedby": `${p}-tags-hint`},
    h("legend", {class: "label"}, optional("Tags")),
    h("p", {class: "field-hint muted", id: `${p}-tags-hint`}, hint),
    tags.length ? null : h("p", {class: "muted"}, "No tags yet."), list, adder, fresh?.err);
  return {
    box, check: fresh && [fresh, problem],
    ids: () => picks.filter(x => x.box.checked && x.id !== null).map(x => x.id).sort((a, b) => a - b),
    async prepare() {
      take();
      for (const x of picks.filter(y => y.id === null && y.box.checked)) {
        try {
          x.id = (await api("tags", {method: "POST", body: {label: x.label}})).id;
        } catch (e) {
          e.tag = x.label;
          throw e;
        }
      }
    },
  };
}

let shown = null; // the form on show, from track()

/** Leaving with changes not saved: a promise of whether to leave (asked), or null. */
export const leave = () => shown?.dirty() ? ask(shown.name) : null;

/**
 * Makes `form` ({dirty(), name}) the one leave() and closing the tab ask about while it is dirty,
 * until `signal` aborts. Returns `form`.
 */
export function guard(form, signal) {
  shown = form;
  const unload = e => { if (form.dirty()) e.preventDefault(); };
  addEventListener("beforeunload", unload);
  signal.addEventListener("abort", () => {
    removeEventListener("beforeunload", unload);
    if (shown === form) shown = null;
  });
  return form;
}

/**
 * Guards `form` (an element) while its fields differ from what they hold now. The state returned
 * stops asking once `done` (saved) or while `busy` (saving); `off` never asks.
 */
export function track(form, signal, name, off = false) {
  const snap = () => JSON.stringify([...form.elements].map(c => c.type === "checkbox" || c.type === "radio" ? c.checked : c.value ?? ""));
  const start = snap();
  const mine = {done: false, busy: false, name, dirty: () => !off && !mine.done && !mine.busy && snap() !== start};
  return guard(mine, signal);
}

/**
 * Says each check's problem ([field, why]), skipping the fields `skip` names (by default those in
 * a hidden box), and focuses the first wrong field; `status`, when given, says how many are wrong
 * (each a `noun`). Whether any is.
 */
export function refused(checks, status = null, skip = fld => fld.box?.hidden, noun = "field") {
  let bad = null, n = 0;
  for (const [fld, why] of checks) {
    if (skip(fld)) continue;
    const t = why();
    say(fld, t);
    if (t) n++;
    if (t && !bad) bad = fld;
  }
  if (bad && status) said(status, false, `${plural(n, noun)} ${n === 1 ? "needs" : "need"} fixing.`);
  if (bad) focusBad(bad.control);
  return !!bad;
}

export const said = (status, ok, ...words) => fill(status, icon(ok ? "ok" : "error"), h("span", {class: ok ? null : "said-bad"}, words));

/** Fills `box` with a problem, or with a result (`mark` "ok" or "warning"): its head, detail, a note and the ways on (buttons). */
export function explain(box, head, detail, {note = null, ways = [], mark = "error"} = {}) {
  ways = ways.filter(Boolean);
  return fill(box, icon(mark), h("div", null, h("p", {class: "problem-head"}, head), detail ? h("p", {class: "problem-detail", dir: "auto"}, detail) : null,
    note ? h("p", {class: "muted"}, note) : null, ways.length ? h("p", {class: "problem-ways"}, ways) : null));
}

/** The page in `el` when there is nothing to show at this address: `text`, and a way to `href`. */
export const missing = (el, text, href, label) => fill(el, h("div", {class: "state"}, h("p", null, text), h("a", {class: "btn primary", href}, label)));
