// The parts every form of the GUI builds its fields from (G4a, U-16; shared since G4c, U-19): a
// labelled field with its hint and error tied to the control, the error said or cleared, a text
// input, a secret's input with its show button, "(optional)" after a label, the whole-number
// check the option fields share, the tags, and the question before changes are discarded.

import {h, icon, fill} from "./dom.js";
import {api} from "./api.js";
import {has} from "./openapi.js";

export const optional = label => [label, " ", h("span", {class: "optional"}, "(optional)")];

/** A labelled field: its hint and error tied to the control (aria-describedby). */
export function field(id, label, control, hint, extra) {
  const err = h("p", {class: "field-error", id: `${id}-error`});
  control.setAttribute("aria-describedby", [hint ? `${id}-hint` : null, `${id}-error`].filter(Boolean).join(" "));
  const box = h("div", {class: "field"}, h("label", {class: "label", for: id}, label), extra || control, err,
    hint ? h("p", {class: "field-hint muted", id: `${id}-hint`, dir: "auto"}, hint) : null);
  return {box, control, err};
}

export function say(f, text) {
  fill(f.err, ...(text ? [icon("error"), h("span", null, text)] : []));
  f.control.setAttribute("aria-invalid", text ? "true" : "false");
}

export const input = (id, attrs) => h("input", {id, class: "input", autocomplete: "off", spellcheck: "false", ...attrs});

/** A secret's field: written, hidden, with a button that shows it while asked. */
export function secretInput(id, what, attrs) {
  const control = input(id, {type: "password", class: "input mono", ...attrs});
  const reveal = h("button", {type: "button", class: "btn icon-btn", "aria-label": `Show the ${what}`, title: `Show the ${what}`, "aria-pressed": "false",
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

/**
 * Why `text` is not a whole number from `min` to `max`, or null; empty is null too (the caller says
 * whether a value is needed). Digits only: "1,5" or "2.5" is refused, never read as 15 or rounded.
 */
export function wholeProblem(text, min, max) {
  const t = text.trim();
  if (!t) return null;
  const n = /^\d+$/.test(t) ? Number(t) : NaN;
  if (n >= min && n <= max) return null;
  // A bound past any real use (2^31 - 1) is not worth reading out.
  return max >= 2147483647 ? `Enter a whole number, ${fmt.format(min)} or more.` : `Enter a whole number from ${fmt.format(min)} to ${fmt.format(max)}.`;
}

/** The whole number `text` holds (wholeProblem said it is one), or null when empty. */
export const whole = text => (text.trim() ? Number(text.trim()) : null);

/**
 * Checks each field of `checks` ([field, why]) when left, and again as it is corrected once it
 * showed a problem (G4a; shared since G5c). Left by a press on something else in `box`, its message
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
 * A form's tags (G4c, U-19; the app form's too, G5b): a box per tag of `tags` (/tags, sorted), those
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
  // The tag typed in the field: ticked in the list (added to it when new).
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

/** Leaving a form with changes not saved (G4d, U-20): a promise of whether to leave, asked. */
export function discard(name) {
  const dialog = h("dialog", {class: "dialog", "aria-labelledby": "leave-title", "aria-describedby": "leave-what"},
    h("form", {method: "dialog"},
      h("h2", {id: "leave-title"}, "Discard changes?"),
      h("p", {id: "leave-what", class: "muted"}, name ? ["Your changes to ", h("bdi", null, name), " are not saved yet."]
        : "What you entered is not saved yet."),
      h("div", {class: "dialog-actions"},
        h("button", {type: "submit", value: "stay", class: "btn", autofocus: true}, "Keep editing"),
        h("button", {type: "submit", value: "leave", class: "btn danger-btn"}, "Discard"))));
  document.body.append(dialog);
  dialog.returnValue = "";
  dialog.showModal();
  return new Promise(done => dialog.addEventListener("close", () => {
    dialog.remove();
    done(dialog.returnValue === "leave");
  }));
}
