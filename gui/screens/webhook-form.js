// Add or edit a webhook (GUI.md screen 10, U-39): #/settings/webhooks/add, .../edit/{id}. Save sends
// every value (PUT replaces; no password typed keeps it), only a change; dredgr sends it a test event
// first, and a failed test offers "Save without testing" (forceSave).

import {api} from "../api.js";
import {h, fill, pending} from "../dom.js";
import {field, say, input, optional, secretInput, tagPicker, ask, checkAsLeft, focusBad} from "../form.js";
import {same} from "../input.js";
import {toast} from "../toast.js";
import {has} from "../openapi.js";
import {urlProblem, problemBox, said} from "./settings.js";

let shown = null;

const title = text => {
  fill(document.getElementById("title") || h("i"), text);
  document.title = `${text} · dredgr`;
};

export const leave = () => shown?.dirty() ? ask(shown.name) : null;

const EVENTS = [
  ["onHealthIssue", "Health issues", "When a health check starts finding an error."],
  ["onHealthRestored", "Health restored", "When an issue it was sent stops."],
  ["includeHealthWarnings", "Warnings too", "Issues and restored ones of the warning level as well, not only errors."],
  ["onGrab", "Grabs", "After each grab through an indexer's link, a failed one too: the release, the indexer, the app."],
];
const inputOf = w => ({name: w.name, url: w.url, method: w.method, username: w.username, onHealthIssue: w.onHealthIssue,
  onHealthRestored: w.onHealthRestored, includeHealthWarnings: w.includeHealthWarnings, onGrab: w.onGrab, tags: w.tags.toSorted((a, b) => a - b)});

function skeleton() {
  return h("div", {class: "add-form", "aria-busy": "true"}, Array.from({length: 4}, () =>
    h("div", {class: "field"}, h("span", {class: "skeleton-bar"}), h("div", {class: "input skeleton-box"}))));
}

/** `params` as webhooks.js got them: ["add"] or ["edit", id]. */
export async function render({el, params: [what, arg, more], signal}) {
  shown = null;
  const editing = what === "edit";
  title(editing ? "Edit webhook" : "Add webhook");
  const [hooks, tags] = await pending(el, Promise.all([api("webhooks", {signal}),
    has("GET /tags") ? api("tags", {signal}).catch(e => { if (e.name === "AbortError" || e.kind === "unauthorized") throw e; return null; }) : null]), skeleton);
  const w = editing ? hooks.find(x => String(x.id) === arg) : null;
  if (more !== undefined || (editing ? !w : arg !== undefined)) {
    fill(el, h("div", {class: "state"}, h("p", null, editing ? `No webhook has the id ${arg}; it may have been deleted.` : ["There is no page at ", h("code", null, location.hash), "."]),
      h("a", {class: "btn primary", href: "#/settings/webhooks"}, "Go to Webhooks")));
    return;
  }
  build(el, signal, hooks, tags?.toSorted((a, b) => a.label.localeCompare(b.label)), w);
}

function build(el, signal, hooks, tags, w) {
  const names = new Set(hooks.filter(x => x.id !== w?.id).map(x => x.name.toLowerCase()));
  let free = "Webhook";
  for (let n = 2; !w && names.has(free.toLowerCase()); n++) free = `Webhook (${n})`;
  const name = field("wh-name", "Name", input("wh-name", {value: w ? w.name : free, dir: "auto"}), "What dredgr calls it.");
  const url = field("wh-url", "URL", input("wh-url", {type: "url", inputmode: "url", class: "input mono", value: w?.url ?? "", placeholder: "https://example.org/hook"}),
    "Where the events are sent, with the path and query the receiver wants.");
  const methods = h("fieldset", {class: "field multi"}, h("legend", {class: "label"}, "Method"), h("div", {class: "wh-methods"},
    ["POST", "PUT"].map(m => h("label", {class: "check", for: `wh-method-${m}`}, h("input", {type: "radio", class: "pick", name: "wh-method", id: `wh-method-${m}`, value: m,
      checked: m === (w?.method || "POST")}), h("span", {class: "mono"}, m)))));
  const fresh = !w;
  const on = {onHealthIssue: fresh || w.onHealthIssue, onHealthRestored: fresh || w.onHealthRestored, includeHealthWarnings: !!w?.includeHealthWarnings, onGrab: !!w?.onGrab};
  const events = h("fieldset", {class: "field multi"}, h("legend", {class: "label"}, "Events"),
    EVENTS.map(([k, label, hint]) => h("div", {class: `check-field${k === "includeHealthWarnings" ? " wh-sub" : ""}`},
      h("label", {class: "check", for: `wh-${k}`}, h("input", {type: "checkbox", class: "pick", id: `wh-${k}`, checked: on[k], "aria-describedby": `wh-${k}-hint`}), h("span", null, label)),
      h("p", {class: "field-hint muted", id: `wh-${k}-hint`}, hint))));
  const ev = k => events.querySelector(`#wh-${k}`);
  const user = field("wh-user", optional("User name"), input("wh-user", {class: "input mono", value: w?.username ?? ""}), "Sent as Basic authentication, with the password.");
  // The API does not say whether one is saved (an ask): no "Set" badge as a proxy's or an app's.
  const s = secretInput("wh-pass", "password", {});
  const pass = field("wh-pass", optional("Password"), s.control, w ? "Never shown. Leave it empty to keep the saved one, if it has one." : null, s.row);
  const tagPart = tags ? tagPicker("wh", tags, w ? w.tags : [], "With tags, only the grabs of indexers sharing one are sent; health events always are.") : null;
  const submit = h("button", {type: "submit", class: "btn primary", id: "wh-save"}, "Save");
  const status = h("p", {class: "add-status muted set-said", role: "status"});
  const problem = h("div", {class: "import-problem", role: "alert", id: "wh-problem"});
  const away = w ? `#/settings/webhooks/${w.id}` : "#/settings/webhooks";
  const f = h("form", {class: "add-fields", novalidate: true, "aria-labelledby": "add-title"},
    name.box, url.box, methods, events, user.box, pass.box, tagPart?.box,
    h("div", {class: "form-actions"}, submit, h("a", {class: "btn", href: away}, "Cancel"), status), problem);
  fill(el, h("div", {class: "add-form"},
    h("a", {class: "back-link always", href: away}, h("span", null, w ? "Back to the webhook" : "All webhooks")),
    h("div", {class: "add-head"}, h("h2", {id: "add-title", dir: "auto"}, w ? w.name : "Webhook"),
      h("p", {class: "add-facts"}, "dredgr sends it a test event before saving.")), f));

  // Warnings go with the health events; without either they mean nothing.
  const sub = () => {
    const any = ev("onHealthIssue").checked || ev("onHealthRestored").checked;
    ev("includeHealthWarnings").disabled = !any;
  };
  sub();
  events.addEventListener("change", sub);

  const checks = [
    [name, () => {
      const v = name.control.value.trim();
      return !v ? "Give it a name." : names.has(v.toLowerCase()) ? `Another webhook is called “${v}”.` : null;
    }],
    [url, () => {
      const v = url.control.value.trim();
      if (!v) return "Enter where to send the events.";
      return urlProblem(v) || (/^[^/]*\/\/[^/?#]*@/.test(v) ? "Give the user name and password below, not in the URL." : null);
    }],
    ...tagPart?.check ? [tagPart.check] : [],
  ];
  const snap = () => JSON.stringify([...f.elements].map(c => c.type === "checkbox" || c.type === "radio" ? c.checked : c.value ?? ""));
  const start = snap();
  let done = false, saving = false;
  const mine = {dirty: () => !done && !saving && snap() !== start, name: w?.name};
  shown = mine;
  const unload = e => { if (mine.dirty()) e.preventDefault(); };
  addEventListener("beforeunload", unload);
  signal.addEventListener("abort", () => {
    removeEventListener("beforeunload", unload);
    if (shown === mine) shown = null;
  });
  checkAsLeft(el.querySelector(".add-form"), checks);
  f.addEventListener("input", () => { if (!saving) fill(status); });

  const body = () => {
    const v = {name: name.control.value.trim(), url: url.control.value.trim(), method: f.querySelector("[name=wh-method]:checked").value,
      username: user.control.value.trim(), tags: tagPart ? tagPart.ids() : w ? w.tags.toSorted((a, b) => a - b) : []};
    for (const [k] of EVENTS) v[k] = ev(k).checked && !ev(k).disabled;
    if (s.control.value) v.password = s.control.value;
    return v;
  };

  const save = async force => {
    if (saving) return;
    let bad = null, n = 0;
    for (const [fld, why] of checks) {
      const t = why();
      say(fld, t);
      if (t) n++;
      if (t && !bad) bad = fld;
    }
    fill(problem);
    if (bad) {
      said(status, false, n === 1 ? "1 field needs fixing." : `${n} fields need fixing.`);
      return focusBad(bad.control);
    }
    saving = true;
    submit.setAttribute("aria-disabled", "true");
    fill(submit, force ? "Saving…" : "Testing…");
    fill(status, force ? "" : "dredgr is sending it a test event.");
    let v = body();
    try {
      await tagPart?.prepare();
      v = body();
      if (w && !force && same(v, inputOf(w))) {
        done = true;
        toast(`Nothing changed in ${w.name}.`);
        location.hash = away;
        return;
      }
      const saved = await api(w ? `webhooks/${w.id}` : "webhooks", {method: w ? "PUT" : "POST", body: v, query: force ? {forceSave: "true"} : null});
      done = true;
      const words = `${w ? "Saved" : "Added"} ${saved.name}${force ? " without testing it" : ""}.`;
      if (signal.aborted) toast(words, {action: {label: "Show it", run: () => { location.hash = `#/settings/webhooks/${saved.id}`; }}});
      else {
        toast(words);
        location.hash = `#/settings/webhooks/${saved.id}`;
      }
    } catch (e) {
      if (e.name === "AbortError" || e.kind === "unauthorized") return;
      const why = e.kind === "unreachable" ? "dredgr is not answering. Nothing was saved; try again once it is back." : e.problem?.detail || e.message;
      if (signal.aborted) return toast(w ? `The changes to ${w.name} were not saved` : `${v.name} was not added`, {tone: "danger", detail: why});
      if (e.status === 409 && /^name: /.test(why)) {
        say(name, "Another webhook has this name.");
        return name.control.focus();
      }
      // dredgr's words for a failed test end in what an API client sends next: the reason alone here.
      const failed = e.status === 400 && /^The webhook's test failed, so it was not saved: ([^]*?)\. Correct it, or send [^]*forceSave/.exec(why);
      const anyway = failed ? h("button", {type: "button", class: "btn", id: "wh-anyway"}, "Save without testing") : null;
      anyway?.addEventListener("click", () => save(true));
      problemBox(problem, e.tag ? `Not saved: the tag “${e.tag}” was not made` : e.status === 404 && w ? "Not saved: the webhook is gone"
        : failed ? "Not saved: the test failed" : "Not saved", e.status === 404 && w ? "It was deleted after this page read it." : failed ? `${failed[1][0].toUpperCase()}${failed[1].slice(1)}.` : why, anyway);
      (anyway || submit).focus();
    } finally {
      saving = false;
      if (submit.isConnected) {
        submit.removeAttribute("aria-disabled");
        fill(submit, "Save");
        fill(status);
      }
    }
  };
  f.addEventListener("submit", e => {
    e.preventDefault();
    save(false);
  });
  if (matchMedia("(hover: hover) and (pointer: fine)").matches) setTimeout(() => { if (!signal.aborted) (w ? name : url).control.focus(); }, 0);
}

