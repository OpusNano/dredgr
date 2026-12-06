// Settings, General (#/settings) and Global proxy (#/settings/proxy).

import {api} from "../api.js";
import {h, fill, icon, when, theme, setTheme} from "../dom.js";
import {field, say, input, optional, secretInput, wholeProblem, whole, checkAsLeft, focusBad} from "../form.js";
import {has} from "../openapi.js";
import {toast} from "../toast.js";
import {tabs, watch, problemBox, loading, said} from "./settings.js";
import {settingsForm, SOURCE, describe, idle} from "./settings-form.js";
import {authSection} from "./settings-auth.js";

// listing.js's, here so Settings does not load that file for one line (the first load).
const sentence = t => t ? t[0].toUpperCase() + t.slice(1) + (/[.!?]$/.test(t) ? "" : ".") : "No reason given.";

export async function render({el, signal, route}) {
  const login = route !== "proxy" && has("PUT /auth");
  const [s, a] = await loading(el, Promise.all([api("settings", {signal}), login ? api("auth", {signal}) : null]), route);
  if (route === "proxy") return proxyPage(el, s, signal);
  const page = h("div", {class: "set"});
  fill(el, h("div", {class: "set-page"}, tabs(""), page));
  const form = settingsForm(s, GENERAL, "set");
  // Sign-in (settings-auth.js): its own Save, PUT /auth; both forms' changes guard leaving.
  const signIn = a ? authSection(s, a) : null;
  page.append(form.el, signIn ? signIn.el : "", appearance());
  watch({dirty: () => form.dirty() || !!signIn?.dirty(), name: null}, signal);
}

// Appearance: this browser's theme (dom.js), outside both forms: applied and kept at the click,
// no Save, never unsaved, never sent to dredgr.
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

// General: each a setting's name (GET /settings), its words and how it is entered.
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

// ---- the global proxy ---------------------------------------------------------------------------

const KINDS = {http: ["HTTP", "Plain sites' requests go to it whole; HTTPS sites through a tunnel (CONNECT)."],
  socks5: ["SOCKS5", "The proxy looks up the sites' addresses."], socks4: ["SOCKS4", "dredgr looks up the sites' addresses (IPv4 only)."]};

function hostProblem(v) {
  if (!v) return "Enter the proxy's host: a name or an IP address.";
  if (/^[a-z][a-z0-9+.-]*:\/\//i.test(v)) return "Leave the scheme (http://) out: the protocol says it.";
  if (/[\s/?#@]/.test(v)) return "Only the name or address: no spaces, path or user name.";
  if (/^[^:[\]]+:\d*$/.test(v)) return "Put the port in Port, not after the host.";
  return null;
}

// The global proxy: carries every indexer no proxy of Proxies carries, the apps' calls and the
// definitions' download, except to the hosts it bypasses. Not tested before it is saved (the API's
// rule); the health check names it when it fails. `done`: what the save before said, beside Save.
function proxyPage(el, s, outer, done) {
  const life = new AbortController(); // this page's form; a save builds the next
  const signal = life.signal;
  outer.addEventListener("abort", () => life.abort(), {signal});
  const g = s.globalProxy;
  const src = s.sources?.globalProxy || "default";
  const locked = !!SOURCE[src] || !has("PATCH /settings");
  const on = h("input", {type: "checkbox", class: "pick", id: "gp-on", checked: !!g, disabled: locked, "aria-describedby": "gp-on-hint"});
  const kinds = h("fieldset", {class: "field multi"}, h("legend", {class: "label"}, "Protocol"),
    Object.entries(KINDS).map(([k, [label, means]]) => h("div", {class: "check-field"},
      h("label", {class: "check", for: `gp-kind-${k}`}, h("input", {type: "radio", class: "pick", name: "gp-kind", id: `gp-kind-${k}`, value: k,
        checked: k === (g?.kind || "http"), "aria-describedby": `gp-kind-${k}-hint`}), h("span", null, label)),
      h("p", {class: "field-hint muted", id: `gp-kind-${k}-hint`}, means))));
  const kind = () => kinds.querySelector("input:checked").value;
  const host = field("gp-host", "Host", input("gp-host", {class: "input mono", value: g?.host ?? "", placeholder: "e.g. proxy.example.org"}),
    "A name or an IP address, without a scheme or port.");
  const port = field("gp-port", "Port", input("gp-port", {class: "input mono", inputmode: "numeric", value: g?.port ?? ""}), null);
  const user = field("gp-user", optional("User name"), input("gp-user", {class: "input mono", value: g?.username ?? ""}), null);
  const sec = secretInput("gp-pass", "password", g?.passwordSet ? {placeholder: "Saved: type to replace it"} : {});
  const pass = field("gp-pass", g?.passwordSet ? [optional("Password"), " ", h("span", {class: "tag secret-state"}, "Set")] : optional("Password"),
    sec.control, g?.passwordSet ? "Leave it empty to keep the saved one; a new user name needs its password typed again." : "It goes with the user name; SOCKS5 takes both or neither.", sec.row);
  const bypass = field("gp-bypass", optional("Bypass"), input("gp-bypass", {class: "input mono", value: (g?.bypass || []).join(", "),
    placeholder: "e.g. *.example.org, 192.168.1.*"}), "Hosts reached straight, not through it, separated by commas; * stands for any run of characters.");
  const local = h("div", {class: "check-field"}, h("label", {class: "check", for: "gp-local"},
    h("input", {type: "checkbox", class: "pick", id: "gp-local", checked: g ? g.bypassLocal : true, "aria-describedby": "gp-local-hint"}),
    h("span", null, "Reach local addresses straight")), h("p", {class: "field-hint muted", id: "gp-local-hint"}, "This machine and names without a dot (localhost, tracker)."));
  const parts = h("fieldset", {class: "add-all", disabled: locked}, kinds, h("div", {class: "set-where"}, host.box, port.box), user.box, pass.box, bypass.box, local);
  const submit = h("button", {type: "submit", class: "btn primary", id: "gp-save", hidden: locked}, "Save");
  const status = h("p", {class: "add-status muted set-said", role: "status", id: "gp-said"});
  const problem = h("div", {class: "import-problem", role: "alert", id: "gp-problem"});
  if (done) said(status, true, done);
  const failing = h("div", {class: "set-failing", "aria-live": "polite"});
  const f = h("form", {class: "add-fields", novalidate: true, "aria-label": "Global proxy"},
    h("div", {class: "check-field"}, h("label", {class: "check", for: "gp-on"}, on, h("span", null, "Use a global proxy")),
      h("p", {class: "field-hint muted", id: "gp-on-hint"}, "Off: those requests go straight to the sites.")),
    parts, h("div", {class: "form-actions"}, submit, status), problem);
  fill(el, h("div", {class: "set-page"}, tabs("proxy"), h("div", {class: "set add-form"},
    h("p", {class: "muted"}, "Used by every indexer without a proxy of its own (", has("GET /proxies") ? h("a", {href: "#/proxies"}, "Indexer proxies") : "Indexer proxies",
      "), by the calls to the apps and by the definitions' download. It is not tested before saving: the health check says when it fails."),
    SOURCE[src] ? h("p", {class: "set-source"}, icon("off"), h("span", null, `Set by ${SOURCE[src]}: change it there, then restart dredgr.`)) : null,
    failing, f)));

  const shown = () => {
    parts.hidden = !on.checked;
    pass.box.hidden = kind() === "socks4";
  };
  shown();
  on.addEventListener("change", shown);
  kinds.addEventListener("change", shown);
  const checks = [[host, () => hostProblem(host.control.value.trim())],
    [port, () => !port.control.value.trim() ? "Enter the proxy's port." : wholeProblem(port.control.value, 1, 65535)],
    [user, () => kind() === "http" && user.control.value.includes(":") ? "An HTTP proxy's user name cannot hold “:”." : null],
    [pass, () => {
      const k = kind(), u = user.control.value.trim(), w = sec.control.value;
      const kept = g?.passwordSet && u === g.username;
      if (k === "socks4" || !w && !(k === "socks5" && u && !kept)) return null;
      return w && !u ? "Enter the user name this password goes with." : !w ? "SOCKS5 needs the password with the user name." : null;
    }]];
  checkAsLeft(f, checks);
  const snap = () => JSON.stringify([...f.elements].map(c => c.type === "checkbox" || c.type === "radio" ? c.checked : c.value ?? ""));
  const start = snap();
  let saving = false;
  const mark = () => idle(submit, snap() === start); // Save idle until something changes
  mark();
  f.addEventListener("input", () => {
    fill(status); // what it said is of the form before
    mark();
  });
  watch({dirty: () => !saving && snap() !== start, name: "the global proxy"}, signal);

  // Whether dredgr finds it failing (its status: what the connections through it found).
  if (g?.status?.failingSince) fill(failing, h("section", {class: "detail-status tone-danger", "aria-label": "Status"},
    h("p", {class: "status danger"}, icon("error"), h("strong", null, "Failing"), h("span", {class: "muted status-more"}, " · since ", when(g.status.failingSince))),
    h("p", {class: "reason", dir: "auto"}, sentence(g.status.lastFailureReason))));

  f.addEventListener("submit", async e => {
    e.preventDefault();
    if (saving || locked) return;
    fill(problem);
    if (on.checked) {
      let bad = null, n = 0;
      for (const [fld, w] of checks) {
        if (fld.box.hidden) continue;
        const t = w();
        say(fld, t);
        if (t) n++;
        if (t && !bad) bad = fld;
      }
      if (bad) {
        said(status, false, n === 1 ? "1 field needs fixing." : `${n} fields need fixing.`);
        return focusBad(bad.control);
      }
    }
    if (snap() === start) return fill(status, "Nothing changed.");
    const k = kind();
    const v = {kind: k, host: host.control.value.trim().replace(/^\[(.*)\]$/, "$1"), port: whole(port.control.value),
      username: user.control.value.trim(), bypass: bypass.control.value.split(",").map(x => x.trim()).filter(Boolean),
      bypassLocal: f.querySelector("#gp-local").checked};
    if (k !== "socks4" && sec.control.value) v.password = sec.control.value;
    if (k === "socks4" && g?.passwordSet) v.password = "";
    saving = true;
    submit.setAttribute("aria-disabled", "true");
    fill(submit, "Saving…");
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
