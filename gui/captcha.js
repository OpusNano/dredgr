// The captcha a site's login shows (docs/GUI.md screen 4; G4e, U-21): a modal dialog with the
// site's image, the answer and a new image, loaded the first time one is shown (its look in
// captcha.css, loaded with it). Opened from an indexer's detail (its status says a captcha waits),
// a test's result, the palette, and an Add or edit form whose save dredgr refused for a captcha
// (saved untested first, then the image fetched).
//
// The answer is POST /indexers/{id}/captcha/answer: dredgr logs in with it and tests the site at
// once; the test's outcome is the answer's. Refused, the site may show a new image (taken at once)
// or none: then "New image" asks the site's login page again (POST /indexers/{id}/captcha), only
// when the user presses it. A 409 (the image was replaced meanwhile) shows the one waiting now.
//
// What is learnt is told to the screens by a "dredgr:captcha" event on `document` ({id, waiting:
// the captcha, null when none waits, undefined when not known; test: a test's outcome or null}).
// The image is shown only as a data: URL of an image type, its data checked as base64; the site's
// words only as text.

import {api} from "./api.js";
import {h, icon, fill, plural} from "./dom.js";
import {has} from "./openapi.js";
import {field, say, input} from "./form.js";

const TYPE = /^image\/[a-z0-9.+-]+$/i;
const B64 = /^[A-Za-z0-9+/]+={0,2}$/;

/** The image of captcha `c` as a data: URL, or null when its type or data is not an image's. */
export const imageUrl = c => TYPE.test(c?.contentType || "") && B64.test(c?.imageData || "")
  ? `data:${c.contentType.toLowerCase()};base64,${c.imageData}` : null;

const tell = (id, waiting, test = null) => document.dispatchEvent(new CustomEvent("dredgr:captcha", {detail: {id, waiting, test}}));
const stop = t => /[.!?…]$/.test(t) ? t : `${t}.`;
// The login needs a captcha and none is held (the last one answered wrong or replaced): the
// screens keep offering one, which then asks the site for a new image.
export const USED = {used: true};
const why = e => e.kind === "unreachable" ? "dredgr is not answering." : e.problem?.detail || e.message;

let current = null; // the dialog on show: one at a time
let sheet = null; // captcha.css, loaded with the first dialog

const styled = () => sheet ||= new Promise(done => document.head.append(h("link", {rel: "stylesheet",
  href: new URL("captcha.css", import.meta.url).href, onload: done, onerror: done})));

/** Asks dredgr whether a captcha waits for indexer `id` (nothing is sent to the site) and tells. */
export const ask = id => has("GET /indexers/{id}/captcha") && api(`indexers/${id}/captcha`).then(c => tell(id, c.captcha), () => {});

/**
 * Shows the dialog for indexer `id` (`name` in its title): `captcha` the one waiting, or `fetch`
 * true to ask the site for one first. `back()` is where the focus goes after (else where it was).
 * Resolves when it closes.
 */
export function answerCaptcha({id, name, captcha = null, fetch = false, saved = "", back = null}) {
  if (current) return current;
  const from = document.activeElement;
  const fresh = has("POST /indexers/{id}/captcha");
  const img = h("img", {class: "captcha-img", alt: "The site's captcha image"});
  const holder = h("div", {class: "captcha-image", "aria-busy": "false"});
  const again = fresh ? h("button", {type: "button", class: "btn", id: "captcha-new"}, h("span", null, "New image")) : null;
  const answer = field("captcha-answer", "Characters in the image",
    input("captcha-answer", {autocapitalize: "off", enterkeyhint: "go", maxlength: "64"}));
  // A fixed place for what happened (a refusal, the site's reason): its arrival moves nothing.
  const note = h("p", {class: "captcha-note", id: "captcha-note", role: "status", dir: "auto"});
  const go = h("button", {type: "submit", class: "btn primary", id: "captcha-go"});
  const form = h("form", {method: "dialog", novalidate: true},
    h("h2", {id: "captcha-title", dir: "auto"}, `Log in to ${name}`),
    holder, again ? h("div", {class: "captcha-tools"}, again) : null,
    answer.box, note,
    h("div", {class: "dialog-actions"}, h("button", {type: "submit", value: "cancel", class: "btn", id: "captcha-cancel"}, "Cancel"), go));
  const dialog = h("dialog", {class: "dialog captcha-dialog", id: "captcha-dialog", "aria-labelledby": "captcha-title",
    "aria-describedby": "captcha-note"}, form);

  let shown = null; // the captcha the image is of (its id is the answer's)
  let busy = ""; // "fetch" | "answer"
  let mode = "answer"; // what the primary button does: "answer", "fetch" (a new image), "close"

  const HINT = "dredgr logs in with what you type, then tests the site.";
  const set = (text = HINT, tone = "") => {
    fill(note, tone ? icon(tone === "ok" ? "ok" : "error") : null, text ? h("span", null, text) : null);
    note.className = `captcha-note${tone ? ` tone-${tone}` : ""}`;
    note.title = text || "";
  };
  const draw = () => {
    const url = imageUrl(shown);
    holder.setAttribute("aria-busy", String(busy === "fetch"));
    if (busy === "fetch") fill(holder, h("span", {class: "muted"}, "Asking the site for its image…"));
    else if (url) { img.src = url; fill(holder, img); }
    else if (shown) fill(holder, h("span", {class: "muted"}, `The site's image cannot be shown (${shown.contentType || "no type"}).`));
    else fill(holder, h("span", {class: "muted"}, mode === "fetch" ? "That image is used up: ask the site for a new one." : "No image waits."));
    answer.control.disabled = mode !== "answer" || !shown;
    if (again) {
      // The image used up, the main button asks for a new one: this one would say it twice.
      again.parentElement.classList.toggle("idle", mode === "fetch" && busy !== "fetch");
      again.setAttribute("aria-disabled", String(!!busy));
      fill(again, busy === "fetch" ? h("span", {class: "spinner", "aria-hidden": "true"}) : null, h("span", null, "New image"));
    }
    go.setAttribute("aria-disabled", String(!!busy));
    fill(go, busy === "answer" ? "Logging in…" : busy === "fetch" ? "Fetching…"
      : mode === "fetch" ? "New image" : mode === "close" ? "Close" : "Log in");
  };
  const focusNext = () => (mode === "answer" && shown ? answer.control : go).focus();

  // A new image from the site (its login page asked again).
  const fetchNew = async () => {
    if (busy || !fresh) return;
    busy = "fetch";
    say(answer, "");
    draw();
    try {
      const got = (await api(`indexers/${id}/captcha`, {method: "POST"})).captcha;
      shown = got;
      tell(id, got);
      mode = got ? "answer" : "close";
      answer.control.value = "";
      set(got ? opening : "The login page shows no captcha now: dredgr's next login goes without one. Test the indexer to log in.");
      opening = HINT;
    } catch (e) {
      if (e.kind === "unauthorized") return dialog.close();
      mode = "fetch";
      set(`No new image: ${why(e)}`, "danger");
    } finally {
      busy = "";
      if (dialog.open) { draw(); focusNext(); }
    }
  };

  const send = async () => {
    if (busy) return;
    const text = answer.control.value.trim();
    if (!text) {
      say(answer, "Type the characters the image shows.");
      answer.control.focus();
      return;
    }
    say(answer, "");
    busy = "answer";
    set("dredgr is logging in and testing the site; a slow site takes a while.");
    draw();
    const asked = shown;
    try {
      const t = await api(`indexers/${id}/captcha/answer`, {method: "POST", body: {captchaId: asked.id, answer: text}});
      tell(id, t.ok ? null : t.captcha || USED, t);
      if (t.ok) {
        busy = "";
        done = {ok: true, test: t};
        if (dialog.open) dialog.close("ok");
        else notify(`Logged in to ${name}: ${plural(t.releases, "release")}.`);
        return;
      }
      // "Not logged in" says the login failed: dredgr's own "login failed: " would say it twice (U-47).
      const reason = stop((t.reason || "no reason given").replace(/^login failed: /i, ""));
      if (t.captcha) {
        shown = t.captcha;
        mode = "answer";
        answer.control.value = "";
        set(`Not logged in: ${reason} The site shows a new image.`, "danger");
      } else {
        // The answer was taken and the site said no (or the login worked and the search failed):
        // no captcha waits now. A new image only when asked for.
        shown = null;
        mode = fresh ? "fetch" : "close";
        answer.control.value = "";
        tell(id, USED);
        set(`Not logged in: ${reason}`, "danger");
      }
      if (!dialog.open) notify(`${name}: not logged in`, "danger", reason);
    } catch (e) {
      if (e.kind === "unauthorized") return dialog.close();
      if (e.status === 409) {
        // Replaced meanwhile (another login met a new one) or answered elsewhere: what waits now.
        let now;
        try { now = (await api(`indexers/${id}/captcha`)).captcha; } catch (e2) { now = undefined; }
        if (now !== undefined) tell(id, now || USED);
        shown = now || null;
        mode = shown ? "answer" : fresh ? "fetch" : "close";
        answer.control.value = "";
        set(shown ? "That image was replaced: another login met a new captcha. Answer this one." : "No captcha waits any more: it was answered or replaced.", "danger");
      } else {
        mode = "answer";
        set(`Not sent: ${why(e)}`, "danger");
      }
    } finally {
      busy = "";
      if (dialog.open) { draw(); focusNext(); }
    }
  };

  let done = {ok: false, test: null};
  // Opened by a save refused for a captcha: what was saved, said here (a note would wait under it).
  let opening = saved ? `${saved} without a test. ${HINT}` : HINT;
  form.addEventListener("submit", e => {
    if (e.submitter !== go) { // Cancel: closes, a request under way goes on (its outcome as a note)
      dialog.returnValue = "cancel";
      return;
    }
    e.preventDefault();
    if (busy) return;
    if (mode === "close") dialog.close("close");
    else if (mode === "fetch") fetchNew();
    else send();
  });
  // Enter in the field answers (the form's first button is Cancel).
  answer.control.addEventListener("keydown", e => {
    if (e.key === "Enter") {
      e.preventDefault();
      form.requestSubmit(go);
    }
  });
  again?.addEventListener("click", fetchNew);

  current = new Promise(resolve => {
    dialog.addEventListener("close", () => {
      dialog.remove();
      current = null;
      if (done.ok) notify(`Logged in to ${name}: ${plural(done.test.releases, "release")}.`);
      const b = back?.() || (from?.isConnected ? from : null);
      b?.focus();
      resolve(done);
    });
  });
  shown = captcha;
  mode = captcha || fetch ? "answer" : fresh ? "fetch" : "close";
  set(captcha || fetch ? opening : "No captcha waits.");
  draw();
  styled().then(() => { // shown styled, never in its unstyled first look
    document.body.append(dialog);
    dialog.showModal();
    if (fetch && !captcha) fetchNew();
    else focusNext();
  });
  return current;
}

// The notes (toast.js), read when one is needed.
function notify(text, tone = "ok", detail = "") {
  import("./toast.js").then(m => m.toast(text, {tone, detail}));
}
