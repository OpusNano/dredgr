// What the Proxies and Tags screens share (GUI.md screen 9, U-38), as Apps does it (apps-list.js):
// their styles (proxies.css), the read again when what they show changed (live.js), a row's whole
// width opening its detail and Escape closing it, the question before a delete, an API failure in words.

import {h} from "../dom.js";
import {watch} from "../api.js";

let sheet = null;
export const styled = () => sheet ||= new Promise(done => document.head.append(h("link", {rel: "stylesheet",
  href: new URL("../proxies.css", import.meta.url).href, onload: done, onerror: done})));

export const describe = e => e.kind === "unreachable" ? "dredgr is not answering." : e.problem?.detail || e.problem?.title || String(e.message || e);

/** `run()` when one of `lists` changed since `from` (when the data shown was asked for), while the page is visible;
 * while `hold()` is true (the user's own change under way) it waits for it. */
export function poll(signal, lists, run, from, hold) {
  watch(signal, lists, async () => {
    while (hold?.() && !signal.aborted) await new Promise(r => setTimeout(r, 500));
    if (!signal.aborted) await run();
  }, {from});
}

/** A row's whole width follows its link; Escape (no dialog or popover open) runs `close` while `open()`. */
export function rows(tbody, signal, open, close) {
  tbody.addEventListener("click", e => {
    const tr = e.target.closest("tr[data-id]");
    if (!tr || e.target.closest("a, button, input") || getSelection().toString()) return;
    tr.querySelector("a").click();
  });
  const onKey = e => {
    if (e.key !== "Escape" || e.defaultPrevented || !open() || document.querySelector("dialog[open], :popover-open")) return;
    e.preventDefault();
    close();
  };
  document.addEventListener("keydown", onKey);
  signal.addEventListener("abort", () => document.removeEventListener("keydown", onKey));
}

/** Asks before a delete: a promise of whether to go on. `title` and `what` are text or nodes. */
export function ask(id, title, what, yes = "Delete") {
  const dialog = h("dialog", {class: "dialog", "aria-labelledby": `${id}-title`, "aria-describedby": `${id}-what`},
    h("form", {method: "dialog"},
      h("h2", {id: `${id}-title`}, title),
      h("p", {id: `${id}-what`, class: "muted"}, what),
      h("div", {class: "dialog-actions"},
        h("button", {type: "submit", value: "cancel", class: "btn", autofocus: true}, "Cancel"),
        h("button", {type: "submit", value: "yes", class: "btn danger-btn"}, yes))));
  document.body.append(dialog);
  dialog.returnValue = "";
  dialog.showModal();
  return new Promise(done => dialog.addEventListener("close", () => {
    dialog.remove();
    done(dialog.returnValue === "yes");
  }));
}

/**
 * A health check's sentence names every failing proxy or webhook, "Proxies failing: a (why), b (why).":
 * `name`'s why, capitalised (the whole sentence when it is not found). Until the API asks (U-38, U-39).
 */
export function why(msg, name) {
  for (const pre of name ? [": ", ", "] : []) {
    const i = msg.indexOf(`${pre}${name} (`);
    const from = i + pre.length + name.length + 2;
    for (let j = from, d = 1; i >= 0 && j < msg.length; j++) {
      if (msg[j] === "(") d++;
      else if (msg[j] === ")" && !--d) return msg[from].toUpperCase() + msg.slice(from + 1, j) + ".";
    }
  }
  return msg;
}
