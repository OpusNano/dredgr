import {api} from "../api.js";
import * as auth from "../auth.js";
import {h, fill, icon} from "../dom.js";
import {field, say, input, secretInput, checkAsLeft, focusBad} from "../form.js";
import {tabs, watch, problemBox, loading, said} from "./settings.js";
import {SOURCE, describe, saveBar} from "./settings-form.js";

const METHODS = {forms: ["Username and password", "dredgr asks for them in this browser."],
  external: ["A reverse proxy", "The proxy in front of dredgr signs you in; this browser asks for the API key."]};
const REQUIRED = {enabled: ["Always", "Every browser signs in."],
  disabledForLocalAddresses: ["Not for local addresses", "A browser on this machine or your own network (10.x, 172.16 to 31.x, 192.168.x) is let in without signing in, when it names dredgr by an IP address, localhost or an allowed host, and not through a proxy."]};

function hostsProblem(v) {
  const bad = v.split(",").map(x => x.trim()).find(x => x && (!/^[A-Za-z0-9.-]+$/.test(x) || x.startsWith(".") || x.includes("..")));
  return bad === undefined ? null : `“${bad}” is not a host name: letters, digits, “-” and “.”, no port.`;
}

export async function render({el, signal, route}) {
  const [s, a] = await loading(el, Promise.all([api("settings", {signal}), api("auth", {signal})]), route);
  const section = h("section", {class: "set-section", "aria-labelledby": "au-head"});
  fill(el, h("div", {class: "set-page"}, tabs(route), h("div", {class: "set"}, section)));
  let form = null;
  build(s, a);
  watch({dirty: () => !!form?.dirty(), name: null}, signal);

  function build(s, a, done) {
    const fixed = n => SOURCE[s.sources?.[n]];
    const lockNote = n => fixed(n) ? h("p", {class: "set-source"}, icon("off"), h("span", null, `Set by ${fixed(n)}: change it there, then restart dredgr.`)) : null;
    const radios = (name, choices, value, locked) => h("div", {class: "set-choices"}, Object.entries(choices).map(([k, [label, hint]]) =>
      h("div", {class: "check-field"}, h("label", {class: "check", for: `${name}-${k}`}, h("input", {type: "radio", class: "pick", name, id: `${name}-${k}`,
        value: k, checked: k === value, disabled: locked, "aria-describedby": `${name}-${k}-hint`}), h("span", null, label)),
      h("p", {class: "field-hint muted", id: `${name}-${k}-hint`}, hint))));
    const picked = (box, was) => box.querySelector("input:checked")?.value ?? was;
    const group = (label, hint, control, note) => h("fieldset", {class: "set-row wide"},
      h("div", {class: "set-what"}, h("legend", {class: "label"}, label), hint ? h("p", {class: "field-hint muted"}, hint) : null, note), h("div", {class: "set-control"}, control));
    const row = (f, hint) => {
      const id = f.control.id;
      f.control.setAttribute("aria-describedby", [hint && `${id}-hint`, `${id}-error`].filter(Boolean).join(" "));
      return h("div", {class: "set-row"}, h("div", {class: "set-what"}, f.box.querySelector("label"), hint ? h("p", {class: "field-hint muted", id: `${id}-hint`}, hint) : null),
        h("div", {class: "set-control"}, f.box));
    };

    const login = auth.usesLogin(); // PUT /auth needs the current password when signed in with the login (or as local)
    const method = radios("au-method", METHODS, a.method, !!fixed("authenticationMethod"));
    const required = radios("au-required", REQUIRED, a.required, !!fixed("authenticationRequired"));
    const hosts = field("au-hosts", "Allowed hosts", input("au-hosts", {class: "input mono", dir: "ltr", value: (s.allowedHosts || []).join(", "),
      placeholder: "e.g. dredgr.lan", disabled: !!fixed("allowedHosts")}), null);
    const cgnat = h("div", {class: "check-field"}, h("label", {class: "check", for: "au-cgnat"}, h("input", {type: "checkbox", class: "pick", id: "au-cgnat",
      checked: !!s.trustCgnatIpAddresses, disabled: !!fixed("trustCgnatIpAddresses"), "aria-describedby": "au-cgnat-hint"}), h("span", null, "Count 100.64.0.0/10 as local")),
    h("p", {class: "field-hint muted", id: "au-cgnat-hint"}, "Carrier-grade NAT addresses, as Tailscale gives."));
    const user = field("au-user", "Username", input("au-user", {class: "input", value: a.username || "", autocomplete: "username", autocapitalize: "off"}), null);
    const pw = (id, label, auto) => {
      const sec = secretInput(id, label.toLowerCase(), {autocomplete: auto});
      return field(id, label, sec.control, null, sec.row);
    };
    const current = login ? pw("au-current", "Current password", "current-password") : null;
    const fresh = pw("au-new", a.passwordSet ? "New password" : "Password", "new-password");
    const again = pw("au-again", "Confirm", "new-password");
    const marks = {method: group("How to sign in", a.method === "none" ? "None chosen: this browser asks for the API key." : "The API key stays for the apps either way.", method, lockNote("authenticationMethod")),
      required: group("Required", null, required, lockNote("authenticationRequired")),
      allowedHosts: row(hosts, "Host names this machine has on your network, separated by commas; IP addresses and localhost always count. A browser naming another signs in."),
      trustCgnatIpAddresses: h("div", {class: "set-row"}, h("div", {class: "set-what"}), h("div", {class: "set-control"}, cgnat)),
      username: row(user, "Kept in lower case."), password: row(fresh, a.passwordSet ? "Leave it empty to keep the password." : "A first login needs one.")};
    const local = h("div", {class: "set-rows"}, marks.allowedHosts, lockNote("allowedHosts"), marks.trustCgnatIpAddresses, lockNote("trustCgnatIpAddresses"));
    const forms = h("div", {class: "set-rows"}, marks.required, local, marks.username, marks.password, row(again, null));
    const bar = saveBar("au", () => {
      if (saving) return;
      build(s, a);
      document.getElementById("au-save")?.focus();
    });
    const {submit, status} = bar;
    const problem = h("div", {class: "import-problem", role: "alert", id: "au-problem"});
    const f = h("form", {class: "set-fields", novalidate: true, "aria-label": "Sign-in"},
      h("div", {class: "set-rows"}, marks.method),
      forms, current ? h("div", {class: "set-rows"}, row(current, "Needed to save any change here.")) : null,
      bar.el, problem);
    fill(section, h("div", {class: "set-section-head"}, h("h2", {id: "au-head"}, "Sign-in"),
      h("p", {class: "muted"}, "Who may use this interface. The apps use the API key."),
      h("p", {class: "muted", id: "au-ends"}, "A change of method, user or password ends every login session.")), f);
    if (done) said(status, true, done);

    const m = () => picked(method, a.method), r = () => picked(required, a.required);
    const shown = () => {
      forms.hidden = m() !== "forms";
      local.hidden = r() !== "disabledForLocalAddresses";
    };
    shown();
    f.addEventListener("change", shown);
    const name = () => user.control.value.trim();
    const checks = [[hosts, () => hostsProblem(hosts.control.value)],
      [user, () => m() === "forms" && !name() && !a.username ? "Enter a username." : name().length > 256 ? "At most 256 characters." : null],
      [fresh, () => m() === "forms" && !a.passwordSet && !fresh.control.value ? "Enter a password." : fresh.control.value.length > 1024 ? "At most 1024 characters." : null],
      [again, () => again.control.value !== fresh.control.value ? "The passwords differ." : null]];
    if (current) checks.push([current, () => current.control.value ? null : "Enter your password as it is now."]);
    checkAsLeft(f, checks);
    const hostList = () => hosts.control.value.split(",").map(x => x.trim().toLowerCase()).filter(Boolean);
    const body = () => {
      const b = {};
      if (m() !== a.method) b.method = m();
      if (m() === "forms") {
        if (r() !== a.required) b.required = r();
        if (JSON.stringify(hostList()) !== JSON.stringify(s.allowedHosts || [])) b.allowedHosts = hostList();
        if (cgnat.querySelector("input").checked !== !!s.trustCgnatIpAddresses) b.trustCgnatIpAddresses = cgnat.querySelector("input").checked;
        if (name() && name().toLowerCase() !== (a.username || "")) b.username = name();
        if (fresh.control.value) b.password = fresh.control.value;
      }
      return b;
    };
    let saving = false;
    form = {dirty: () => !saving && Object.keys(body()).length > 0};
    const mark = () => {
      const b = body();
      for (const [k, r] of Object.entries(marks)) r.classList.toggle("changed", k in b);
      bar.mark(Object.keys(b).length);
    };
    mark();
    f.addEventListener("input", () => {
      fill(status);
      mark();
    });

    f.addEventListener("submit", async e => {
      e.preventDefault();
      if (saving) return;
      fill(problem);
      const todo = body();
      if (!Object.keys(todo).length) return fill(status, "Nothing changed.");
      let bad = null, n = 0;
      for (const [fld, why] of checks) {
        if (fld.box.closest("[hidden]") && fld !== current) continue;
        const t = why();
        say(fld, t);
        if (t) n++;
        if (t && !bad) bad = fld;
      }
      if (bad) {
        said(status, false, n === 1 ? "1 field needs fixing." : `${n} fields need fixing.`);
        return focusBad(bad.control);
      }
      if (current) todo.currentPassword = current.control.value;
      saving = true;
      bar.busy();
      try {
        const next = await api("auth", {method: "PUT", body: todo});
        auth.told(next);
        // Another method (or a session the change ended): the page decides again who is let in.
        if (todo.method || !next.signedIn) return location.reload();
        build(await api("settings"), next, todo.password ? "Saved: the new password counts from now on." : "Saved.");
        document.getElementById("au-save")?.focus();
      } catch (err) {
        if (err.name === "AbortError" || err.kind === "unauthorized") return;
        if (!submit.isConnected) return;
        if (current && err.status === 403 && err.type !== "csrf") {
          say(current, "The password is wrong.");
          return focusBad(current.control);
        }
        if (err.type === "too-many-logins") return problemBox(problem, "Not saved", `Too many wrong passwords: try again in ${err.problem.retryAfter || 1} s.`);
        const x = [["allowedHosts", hosts], ["username", user], ["password", fresh]].find(([k]) => (err.problem?.detail || "").startsWith(`${k}:`));
        if (x && err.status === 400) say(x[1], describe(err).replace(/^\w+: /, ""));
        problemBox(problem, err.status === 409 ? "Not saved: set at start" : "Not saved", describe(err));
        (x && err.status === 400 ? x[1].control : submit).focus();
      } finally {
        saving = false;
        if (submit.isConnected) mark();
      }
    });
  }
}
