import {api} from "../api.js";
import {h, fill, icon, clock, theme, setTheme} from "../dom.js";
import {field, input, optional, whole, checkAsLeft, choice, refused, said} from "../form.js";
import {has} from "../openapi.js";
import {toast} from "../toast.js";
import {tabs, watch, problemBox, loading} from "./settings.js";
import {settingsForm, saveBar, SOURCE, describe} from "./settings-form.js";
import {endpoint} from "./proxy-fields.js";

const sentence = t => t ? t[0].toUpperCase() + t.slice(1) + (/[.!?]$/.test(t) ? "" : ".") : "No reason given.";

export async function render({el, signal, route}) {
  const s = await loading(el, api("settings", {signal}), route);
  if (route === "proxy") return proxyPage(el, s, signal);
  const form = settingsForm(s, GENERAL, "set");
  fill(el, h("div", {class: "set-page"}, tabs(""), h("div", {class: "set"}, form.el, appearance())));
  watch(form, signal);
}

function appearance() {
  const now = theme();
  const buttons = ["system", "light", "dark"].map(t => h("button", {type: "button", class: "segment", "data-theme-value": t,
    "aria-pressed": String(t === now)}, t[0].toUpperCase() + t.slice(1)));
  for (const b of buttons) b.addEventListener("click", () => setTheme(b.dataset.themeValue));
  return h("section", {class: "set-section", "aria-labelledby": "ap-head"},
    h("div", {class: "set-section-head"}, h("h2", {id: "ap-head"}, "Appearance"),
      h("p", {class: "muted"}, "For this browser only; takes effect at once.")),
    h("div", {class: "set-rows"}, h("div", {class: "set-row"},
      h("div", {class: "set-what"}, h("span", {class: "label", id: "ap-theme"}, "Theme"),
        h("p", {class: "field-hint muted", id: "ap-theme-hint"}, "System follows this device's light or dark setting.")),
      h("div", {class: "set-control"}, h("div", {class: "segmented", role: "group", "aria-labelledby": "ap-theme",
        "aria-describedby": "ap-theme-hint", id: "ap-theme-choice"}, buttons)))));
}

const GENERAL = [
  {title: "Requests", rows: [
    {name: "deadlineSeconds", label: "Request deadline", kind: "whole", min: 1, max: 600, unit: "seconds",
      hint: "How long a search, a feed, a grab or a test may take before dredgr answers with a failure. The apps stop waiting after 100 s: under that, they hear of the failure."},
    {name: "certificateValidation", label: "Certificate validation", kind: "choice", choices: {
      enabled: ["Check every site", "A site whose certificate is not valid is not reached."],
      disabledForLocalAddresses: ["Not for local addresses", "Sites on your own network are reached without the check."],
      disabled: ["Never check", "Any certificate is taken, a forged one too."]},
    hint: "Sites addressed as this machine (localhost) are never checked."},
  ]},
  {title: "Logs and history", rows: [
    {name: "logLevel", label: "Log level", kind: "select", choices: {
      error: ["Errors", "Only what failed that needs you: the store, a start."],
      warn: ["Warnings", "Also what failed that dredgr goes on from: a search, a grab, a sync, a definition."],
      info: ["Information", "Also what changed: the start, changes made here, the apps' syncs."],
      debug: ["Debug", "Also every request served, every query and grab, with times."]},
    hint: "Written to the console and to logs/dredgr.txt in the data directory."},
    {name: "historyDays", label: "History kept", kind: "whole", min: 0, max: 36500, unit: "days",
      hint: "0 keeps everything. Older entries go within the hour."},
  ]},
  {title: "Address", note: "From the next start of dredgr.", rows: [
    {name: "listen", label: "Listen on", kind: "text", mono: true, placeholder: "0.0.0.0:9696", inUse: "listenInUse", check: listenProblem,
      hint: "An IP address and a port: 0.0.0.0:9696 for every network, 127.0.0.1:9696 for this machine only, [::]:9696 for IPv6 too."},
    {name: "urlBase", label: "URL base", kind: "text", mono: true, placeholder: "/dredgr", inUse: "urlBaseInUse", check: baseProblem,
      hint: "The path in front of every address, for a reverse proxy serving dredgr under it; empty for none. This page's address changes with it."},
  ]},
];

function listenProblem(v) {
  const m = /^(?:\d{1,3}(?:\.\d{1,3}){3}|\[[0-9a-f:.]+\]):(\d{1,5})$/i.exec(v);
  if (!m) return v.includes(":") ? "Enter an IP address and a port, as 0.0.0.0:9696 (an IPv6 address in brackets)." : "Enter an IP address and a port, as 0.0.0.0:9696.";
  return Number(m[1]) >= 1 && Number(m[1]) <= 65535 ? null : "The port is a number from 1 to 65535.";
}

function baseProblem(v) {
  return !v || /^\/?[A-Za-z0-9._~-]+(\/[A-Za-z0-9._~-]+)*\/?$/.test(v) ? null : "Use letters, digits, “-”, “.”, “_” and “~” between the slashes, as /dredgr.";
}

// The API saves the global proxy untested. `done`: what the save before said, beside Save.
function proxyPage(el, s, outer, done) {
  const life = new AbortController();
  const signal = life.signal;
  outer.addEventListener("abort", () => life.abort(), {signal});
  const g = s.globalProxy;
  const src = s.sources?.globalProxy || "default";
  const locked = !!SOURCE[src] || !has("PATCH /settings");
  const on = h("input", {type: "checkbox", class: "pick", id: "gp-on", checked: !!g, disabled: locked, "aria-describedby": "gp-on-hint"});
  const ep = endpoint("gp", g, false);
  const bypass = field("gp-bypass", optional("Bypass"), input("gp-bypass", {class: "input mono", value: (g?.bypass || []).join(", "),
    placeholder: "e.g. *.example.org, 192.168.1.*"}), "Hosts reached straight, not through it, separated by commas; * stands for any run of characters.");
  const local = choice({type: "checkbox", id: "gp-local", checked: g ? g.bypassLocal : true}, "Reach local addresses straight", "This machine and names without a dot (localhost, tracker).");
  const parts = h("fieldset", {class: "add-all", disabled: locked}, ep.kinds, ep.where, ep.user.box, ep.pass.box, bypass.box, local);
  const bar = saveBar("gp", () => {
    if (saving) return;
    life.abort();
    proxyPage(el, s, outer);
    document.getElementById("gp-save")?.focus();
  });
  bar.el.hidden = locked;
  const {submit, status} = bar;
  const problem = h("div", {class: "import-problem", role: "alert", id: "gp-problem"});
  if (done) said(status, true, done);
  const failing = h("div", {class: "set-failing", "aria-live": "polite"});
  const f = h("form", {class: "add-fields", novalidate: true, "aria-label": "Global proxy"},
    choice(on, "Use a global proxy", "Off: those requests go straight to the sites."),
    parts, bar.el, problem);
  fill(el, h("div", {class: "set-page"}, tabs("proxy"), h("div", {class: "set add-form"},
    h("p", {class: "muted"}, "Used by every indexer without a proxy of its own (", has("GET /proxies") ? h("a", {href: "#/proxies"}, "Indexer proxies") : "Indexer proxies",
      "), by the calls to the apps and by the definitions' download. It is not tested before saving: the health check says when it fails."),
    SOURCE[src] ? h("p", {class: "set-source"}, icon("off"), h("span", null, `Set by ${SOURCE[src]}: change it there, then restart dredgr.`)) : null,
    failing, f)));

  const shown = () => { parts.hidden = !on.checked; };
  shown();
  on.addEventListener("change", shown);
  checkAsLeft(f, ep.checks);
  const fields = [...f.elements].filter(c => c.matches("input:not([type=radio])"));
  const value = c => c.type === "checkbox" ? c.checked : c.value;
  const start = fields.map(value);
  const firstKind = ep.kind();
  const changes = () => fields.filter((c, i) => value(c) !== start[i]).length + (ep.kind() !== firstKind ? 1 : 0);
  let saving = false;
  const mark = () => bar.mark(changes());
  mark();
  f.addEventListener("input", () => {
    fill(status);
    mark();
  });
  watch({dirty: () => !saving && changes() > 0, name: "the global proxy"}, signal);

  if (g?.status?.failingSince) fill(failing, h("section", {class: "detail-status tone-warn", "aria-label": "Status"},
    h("p", {class: "status warn"}, icon("warning"), h("strong", null, "Failing")),
    h("p", {class: "reason", dir: "auto"}, sentence(g.status.lastFailureReason)),
    h("p", {class: "status-times muted"}, "Failing since ", clock(g.status.failingSince))));

  f.addEventListener("submit", async e => {
    e.preventDefault();
    if (saving || locked) return;
    fill(problem);
    if (on.checked && refused(ep.checks, status)) return;
    if (!changes()) return fill(status, "Nothing changed.");
    const v = {...ep.input(), bypass: bypass.control.value.split(",").map(x => x.trim()).filter(Boolean), bypassLocal: f.querySelector("#gp-local").checked};
    saving = true;
    bar.busy();
    try {
      const off = !on.checked;
      if (off && g) await api("settings/globalProxy", {method: "DELETE"});
      else if (!off) await api("settings", {method: "PATCH", body: {globalProxy: v}});
      const next = await api("settings", {signal});
      life.abort();
      proxyPage(el, next, outer, off ? "The global proxy is off: requests go straight to the sites." : "Saved: requests go through it from now on.");
      document.getElementById("gp-save")?.focus();
    } catch (err) {
      if (err.name === "AbortError" || err.kind === "unauthorized") return;
      if (!submit.isConnected) return toast("The global proxy was not saved", {tone: "danger", detail: describe(err)});
      problemBox(problem, "Not saved", describe(err));
      submit.focus();
    } finally {
      saving = false;
      if (submit.isConnected) mark();
    }
  });
}
