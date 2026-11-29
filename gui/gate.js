// The key gate (docs/GUI.md, Auth; shown by login.js's enter()): one screen asking for dredgr's API key, read
// with gate.css only when it shows, so a page with a kept key loads neither (U-48).

import {h, icon} from "./dom.js";

// Styled before it draws: never shown unstyled.
const styled = new Promise(done => document.head.append(h("link", {rel: "stylesheet",
  href: new URL("gate.css", import.meta.url).href, onload: done, onerror: done})));

/**
 * The gate: asks for the key and resolves once dredgr accepts one. `verify(key)` calls dredgr with
 * it and resolves to null when accepted, or to the reason to show ("refused", "unreachable", or a
 * problem's text). `reason` is why the gate shows ("refused": the kept key stopped working); `keep`
 * keeps an accepted key (auth.js).
 */
export async function gate(root, verify, reason, keep) {
  await styled;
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
    // Why the gate shows again (the kept key refused): a note over the field, not the field's own error.
    const note = reason === "refused" ? h("p", {class: "gate-note", role: "status"}, icon("warning"),
      h("span", null, "The saved key no longer works. Enter the current one.")) : null;
    const submit = h("button", {type: "submit", class: "btn primary"}, "Continue");
    const say = text => {
      error.replaceChildren(...(text ? [icon("error"), h("span", null, text)] : []));
      input.setAttribute("aria-invalid", text ? "true" : "false");
    };
    const form = h("form", {class: "gate-card", novalidate: true},
      h("div", {class: "brand"}, h("img", {src: new URL("icon.svg", import.meta.url).href, alt: "", width: 28, height: 28}), h("span", null, "dredgr")),
      h("h1", null, "Enter the API key"),
      h("p", {id: "gate-help", class: "muted"},
        "Find it as ", h("code", null, "api_key"), " in dredgr's config file or in ", h("code", null, "DREDGR_API_KEY"),
        ". Imported from Prowlarr? Use Prowlarr's key."),
      note,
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
      note?.remove();
      input.focus();
      input.select();
    });
    root.replaceChildren(h("main", {class: "gate", id: "main"}, form));
    input.focus();
  });
}
