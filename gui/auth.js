// Who may call the API (docs/GUI.md, Auth): today dredgr's API key, entered once, kept in
// localStorage, sent as X-Api-Key. Everything about it is here and in the one gate screen below, so
// a login screen can replace the gate later (the owner's open decision) without touching the rest:
// the rest asks only headers(), signedIn(), forget() and gate().

import {h, icon} from "./dom.js";

const KEY = "dredgr.apiKey";

function read() {
  try {
    return localStorage.getItem(KEY) || "";
  } catch (e) {
    return "";
  }
}

let current = read().trim();

export const signedIn = () => current !== "";

/** The headers that authorise a request. */
export const headers = () => (current ? {"X-Api-Key": current} : {});

function keep(key) {
  current = key;
  try {
    if (key) localStorage.setItem(KEY, key);
    else localStorage.removeItem(KEY);
  } catch (e) { /* storage refused: the key lasts this page only */ }
}

/** Forgets the key (this browser asks for it again). */
export const forget = () => keep("");

/**
 * The gate: asks for the key and resolves once dredgr accepts one. `verify(key)` calls dredgr with
 * it and resolves to null when accepted, or to the reason to show ("refused", "unreachable", or a
 * problem's text). `reason` is why the gate shows ("refused": the kept key stopped working).
 */
export function gate(root, verify, reason) {
  return new Promise(done => {
    const input = h("input", {
      id: "gate-key", name: "apikey", type: "password", required: true, autocomplete: "off",
      autocapitalize: "off", spellcheck: "false", "aria-describedby": "gate-help gate-error", class: "input mono",
    });
    const reveal = h("button", {type: "button", class: "btn icon-btn", "aria-label": "Show the key", "aria-pressed": "false"},
      icon("eye"));
    reveal.addEventListener("click", () => {
      const shown = input.type === "text";
      input.type = shown ? "password" : "text";
      reveal.setAttribute("aria-pressed", String(!shown));
      reveal.replaceChildren(icon(shown ? "eye" : "eyeOff"));
      input.focus();
    });
    const error = h("p", {id: "gate-error", class: "field-error", role: "alert"});
    const submit = h("button", {type: "submit", class: "btn primary"}, "Continue");
    const say = text => {
      error.replaceChildren(...(text ? [icon("error"), h("span", null, text)] : []));
      input.setAttribute("aria-invalid", text ? "true" : "false");
    };
    const form = h("form", {class: "gate-card", novalidate: true},
      h("div", {class: "brand"}, h("img", {src: "icon.svg", alt: "", width: 28, height: 28}), h("span", null, "dredgr")),
      h("h1", null, "Enter the API key"),
      h("p", {id: "gate-help", class: "muted"},
        "Find it as ", h("code", null, "api_key"), " in dredgr's config file or in ", h("code", null, "DREDGR_API_KEY"),
        ". Imported from Prowlarr? Use Prowlarr's key."),
      h("label", {for: "gate-key", class: "label"}, "API key"),
      h("div", {class: "input-row"}, input, reveal),
      error,
      submit,
      h("p", {class: "hint muted"}, "Saved in this browser."));
    form.addEventListener("submit", async e => {
      e.preventDefault();
      const key = input.value.trim();
      if (!key) {
        say("Enter the key.");
        input.focus();
        return;
      }
      submit.disabled = true;
      submit.textContent = "Checking…";
      const why = await verify(key);
      submit.disabled = false;
      submit.textContent = "Continue";
      if (why === null) {
        keep(key);
        done();
        return;
      }
      say(why === "refused" ? "That key does not match dredgr's. Copy it again from the config." : why === "unreachable"
        ? "dredgr is not answering. Is it running?" : why);
      input.focus();
      input.select();
    });
    root.replaceChildren(h("main", {class: "gate", id: "main"}, form));
    if (reason === "refused") say("The saved key no longer works. Enter the current one.");
    input.focus();
  });
}
