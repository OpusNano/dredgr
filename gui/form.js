// The parts every form of the GUI builds its fields from (G4a, U-16; shared since G4c, U-19): a
// labelled field with its hint and error tied to the control, the error said or cleared, a text
// input, a secret's input with its show button, "(optional)" after a label, and the whole-number
// check the option fields share.

import {h, icon, fill} from "./dom.js";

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
