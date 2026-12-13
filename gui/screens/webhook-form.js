import {api} from "../api.js";
import {h, pending} from "../dom.js";
import {field, input, optional, secretInput, tagPicker, choice, missing} from "../form.js";
import {urlProblem} from "./settings.js";
import {title, skeleton, readTags, nameField, recordForm} from "./record-form.js";

export {leave} from "../form.js";

const EVENTS = [
  ["onHealthIssue", "Health issues", "When a health check starts finding an error."],
  ["onHealthRestored", "Health restored", "When an issue it was sent stops."],
  ["includeHealthWarnings", "Warnings too", "Issues and restored ones of the warning level as well, not only errors."],
  ["onGrab", "Grabs", "After each grab through an indexer's link, a failed one too: the release, the indexer, the app."],
];
const inputOf = w => ({name: w.name, url: w.url, method: w.method, username: w.username, onHealthIssue: w.onHealthIssue,
  onHealthRestored: w.onHealthRestored, includeHealthWarnings: w.includeHealthWarnings, onGrab: w.onGrab, tags: w.tags.toSorted((a, b) => a - b)});

/** `params` as webhooks.js got them: ["add"] or ["edit", id]. */
export async function render({el, params: [what, arg, more], signal}) {
  const editing = what === "edit";
  title(editing ? "Edit webhook" : "Add webhook");
  const [hooks, tags] = await pending(el, Promise.all([api("webhooks", {signal}), readTags(signal)]), skeleton);
  const w = editing ? hooks.find(x => String(x.id) === arg) : null;
  if (more !== undefined || (editing ? !w : arg !== undefined)) {
    missing(el, editing ? `No webhook has the id ${arg}; it may have been deleted.` : ["There is no page at ", h("code", null, location.hash), "."],
      "#/settings/webhooks", "Go to Webhooks");
    return;
  }
  build(el, signal, hooks, tags, w);
}

function build(el, signal, hooks, tags, w) {
  const [name, named] = nameField("wh", "webhook", hooks, w, "Webhook");
  const url = field("wh-url", "URL", input("wh-url", {type: "url", inputmode: "url", class: "input mono", value: w?.url ?? "", placeholder: "https://example.org/hook"}),
    "Where the events are sent, with the path and query the receiver wants.");
  const methods = h("fieldset", {class: "field multi"}, h("legend", {class: "label"}, "Method"), h("div", {class: "wh-methods"},
    ["POST", "PUT"].map(m => h("label", {class: "check", for: `wh-method-${m}`}, h("input", {type: "radio", class: "pick", name: "wh-method", id: `wh-method-${m}`, value: m,
      checked: m === (w?.method || "POST")}), h("span", {class: "mono"}, m)))));
  const on = {onHealthIssue: !w || w.onHealthIssue, onHealthRestored: !w || w.onHealthRestored, includeHealthWarnings: !!w?.includeHealthWarnings, onGrab: !!w?.onGrab};
  const events = h("fieldset", {class: "field multi"}, h("legend", {class: "label"}, "Events"),
    EVENTS.map(([k, label, hint]) => choice({type: "checkbox", id: `wh-${k}`, checked: on[k]}, label, hint, `check-field${k === "includeHealthWarnings" ? " wh-sub" : ""}`)));
  const ev = k => events.querySelector(`#wh-${k}`);
  const user = field("wh-user", optional("User name"), input("wh-user", {class: "input mono", value: w?.username ?? ""}), "Sent as Basic authentication, with the password.");
  const saved = !!w?.passwordSet;
  const s = secretInput("wh-pass", "password", saved ? {placeholder: "Saved: type to replace it"} : {});
  const pass = field("wh-pass", saved ? [optional("Password"), " ", h("span", {class: "tag secret-state"}, "Set")] : optional("Password"), s.control,
    saved ? "Never shown. Leave it empty to keep the saved one." : null, s.row);
  const tagPart = tags ? tagPicker("wh", tags, w ? w.tags : [], "With tags, only the grabs of indexers sharing one are sent; health events always are.") : null;
  const f = recordForm(el, signal, {
    p: "wh", noun: "webhook", path: "webhooks", record: w, list: "#/settings/webhooks", back: ["#/settings/webhooks", "All webhooks"],
    head: "Webhook", facts: "dredgr sends it a test event before saving.", fields: [name.box, url.box, methods, events, user.box, pass.box, tagPart?.box],
    checks: [[name, named],
      [url, () => {
        const v = url.control.value.trim();
        if (!v) return "Enter where to send the events.";
        return urlProblem(v) || (/^[^/]*\/\/[^/?#]*@/.test(v) ? "Give the user name and password below, not in the URL." : null);
      }]],
    tags: tagPart, inputOf, focus: w ? name : url, count: true, testing: "dredgr is sending it a test event.",
    body: () => {
      const v = {name: name.control.value.trim(), url: url.control.value.trim(), method: f.querySelector("[name=wh-method]:checked").value,
        username: user.control.value.trim()};
      for (const [k] of EVENTS) v[k] = ev(k).checked && !ev(k).disabled;
      if (s.control.value) v.password = s.control.value;
      return v;
    },
  });

  // Warnings go with the health events; without either they mean nothing.
  const sub = () => {
    const any = ev("onHealthIssue").checked || ev("onHealthRestored").checked;
    ev("includeHealthWarnings").disabled = !any;
  };
  sub();
  events.addEventListener("change", sub);
}
