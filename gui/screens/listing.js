// What the Proxies and Tags screens share (GUI.md screen 9, U-38), as Apps does it (apps-list.js):
// their styles (proxies.css), the read again every 30 s while the tab is visible, a row's whole
// width opening its detail and Escape closing it, the question before a delete, an API failure in words.

import {h} from "../dom.js";

export const EVERY = 30_000;
let sheet = null;
export const styled = () => sheet ||= new Promise(done => document.head.append(h("link", {rel: "stylesheet",
  href: new URL("../proxies.css", import.meta.url).href, onload: done, onerror: done})));

export const describe = e => e.kind === "unreachable" ? "dredgr is not answering." : e.problem?.detail || e.problem?.title || String(e.message || e);

/** `run()` every 30 s while the page is visible (`hold()` true skips one), and when it becomes visible after 30 s. */
export function poll(signal, run, at, hold) {
  let timer = 0;
  const go = async () => {
    clearTimeout(timer);
    if (document.visibilityState === "visible" && !hold?.()) {
      try { await run(); } catch (e) { /* the shell says when dredgr does not answer */ }
    }
    if (!signal.aborted) timer = setTimeout(go, EVERY);
  };
  timer = setTimeout(go, EVERY);
  const onVisible = () => { if (document.visibilityState === "visible" && Date.now() - at() >= EVERY) go(); };
  document.addEventListener("visibilitychange", onVisible);
  signal.addEventListener("abort", () => {
    clearTimeout(timer);
    document.removeEventListener("visibilitychange", onVisible);
  });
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
