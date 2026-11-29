// Short notes about what an action did where it was not in view, and failures (docs/GUI.md,
// States; G2b, U-9): a stack at the window's bottom, over the screen (fixed: nothing moves, CLS
// 0). A note that something worked goes by itself after 6 s (not while pointed at or focused); a
// failure stays until closed and may carry the action that helps ("Enable anyway"). The region is
// a polite live region; a failure is an alert. At most 4 show, the oldest going first.

import {h, icon} from "./dom.js";

// A refused test's own words as a sentence: ApiError.type is test-failed or captcha (D-374).
export const testReason = e => (e = e?.type && e.problem.reason) && e[0].toUpperCase() + e.slice(1) + (/[.?!]$/.test(e) ? "" : ".");

const LIFE = 6000;
const MAX = 4;
let region = null;
// The notes' styles (toast.css), read with the first note (U-38): no screen's first load carries
// them, and a note goes into the page only once they are there (an unstyled one would move it).
let sheet = null;
const styled = () => sheet ||= new Promise(done => document.head.append(h("link", {rel: "stylesheet",
  href: new URL("toast.css", import.meta.url).href, onload: done, onerror: done})));

/** Puts the region in the page ahead of the first note, so screen readers hear the first one too. */
export function mount() {
  region ||= h("section", {class: "toasts", "aria-label": "Notifications", "aria-live": "polite"});
  if (!region.isConnected) document.body.append(region);
  return region;
}

/**
 * Shows a note: toast("Deleted 1337x."), toast("TorrentLeech was not enabled", {tone: "danger",
 * detail: "The test failed: ...", action: {label: "Enable anyway", run: f}, back: () => control}).
 * Returns a function that closes it.
 */
export function toast(text, {tone = "ok", detail = "", action = null, back = null} = {}) {
  mount();
  const failure = tone === "danger" || tone === "warn";
  const close = h("button", {type: "button", class: "btn icon-btn toast-close", "aria-label": "Dismiss"}, icon("close"));
  const act = action ? h("button", {type: "button", class: "btn toast-action"}, action.label) : null;
  const el = h("div", {class: `toast tone-${tone}`, role: failure ? "alert" : null},
    icon(tone === "ok" ? "ok" : tone === "danger" ? "error" : tone === "warn" ? "warning" : "notice", "toast-icon"),
    h("div", {class: "toast-text"}, h("p", {class: "toast-title", dir: "auto"}, text),
      detail ? h("p", {class: "toast-detail", dir: "auto"}, detail) : null,
      act),
    close);
  let timer = 0, gone = false;
  const done = () => {
    gone = true;
    clearTimeout(timer);
    // Focus inside a note that goes would fall to the page's start: it moves to the next note, or
    // to `back()`, the control the note is about.
    const had = el.contains(document.activeElement);
    el.remove();
    if (had) (region.querySelector(".toast-close") || back?.())?.focus();
  };
  close.addEventListener("click", done);
  act?.addEventListener("click", () => {
    done();
    action.run();
  });
  if (!failure) {
    const arm = () => { clearTimeout(timer); timer = setTimeout(done, LIFE); };
    el.addEventListener("pointerenter", () => clearTimeout(timer));
    el.addEventListener("pointerleave", arm);
    el.addEventListener("focusin", () => clearTimeout(timer));
    el.addEventListener("focusout", e => { if (!el.contains(e.relatedTarget)) arm(); });
    arm();
  }
  styled().then(() => {
    if (gone) return;
    region.append(el);
    while (region.children.length > MAX) region.firstElementChild.remove();
  });
  return done;
}
