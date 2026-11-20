// Add or edit a proxy or a FlareSolverr (GUI.md screen 9, U-38): #/proxies/add (a proxy: HTTP,
// SOCKS4 or SOCKS5), #/proxies/add/flaresolverr, #/proxies/edit/{id}. Save sends every value (PUT
// replaces; no password typed keeps it), only a change; dredgr tests it first on the indexers it
// would carry, and a failed test offers "Save without testing". Under the tags, the indexers they
// bind (those an earlier proxy carries say so). A proxy of the config file is changed there.

import {api} from "../api.js";
import {h, icon, fill, plural, pending} from "../dom.js";
import {field, say, input, optional, secretInput, tagPicker, ask, checkAsLeft, wholeProblem, whole, focusBad} from "../form.js";
import {same} from "../input.js";
import {toast} from "../toast.js";
import {has} from "../openapi.js";
import {KIND, KIND_MEANS} from "./proxies.js";

let shown = null; // the form on show: {dirty(), name}

const title = text => {
  fill(document.getElementById("title") || h("i"), text);
  document.title = `${text} · dredgr`;
};

/** Leaving with changes not saved: a promise of whether to leave (asked), or null. */
export const leave = () => shown?.dirty() ? ask(shown.name) : null;

function skeleton() {
  return h("div", {class: "add-form", "aria-busy": "true"}, Array.from({length: 4}, () =>
    h("div", {class: "field"}, h("span", {class: "skeleton-bar"}), h("div", {class: "input skeleton-box"}))));
}

const soft = (signal, path) => api(path, {signal}).catch(e => {
  if (e.name === "AbortError" || e.kind === "unauthorized") throw e;
  return null; // offered without it
});

/** `params` as proxies.js got them: ["add"], ["add", "flaresolverr"] or ["edit", id]. */
export async function render({el, params: [what, arg, more], signal}) {
  shown = null;
  const editing = what === "edit";
  title(editing ? "Edit proxy" : arg === "flaresolverr" ? "Add FlareSolverr" : "Add proxy");
  const [proxies, tags, ixs] = await pending(el, Promise.all([api("proxies", {signal}),
    has("GET /tags") ? soft(signal, "tags") : null, has("GET /indexers") ? soft(signal, "indexers") : null]), skeleton);
  const p = editing ? proxies.find(x => String(x.id) === arg) : null;
  const bad = more !== undefined || (editing ? !p : arg !== undefined && arg !== "flaresolverr");
  if (bad || p?.source === "file") {
    fill(el, h("div", {class: "state"}, h("p", null, bad ? editing ? `No proxy has the id ${arg}; it may have been deleted.` : "There is no such kind of proxy."
      : "This proxy is listed in dredgr's config file: change it there, then restart dredgr."),
    h("a", {class: "btn primary", href: p ? `#/proxies/${p.id}` : "#/proxies"}, p ? "Back to the proxy" : "Go to Proxies")));
    return;
  }
  if (p) title(p.kind === "flaresolverr" ? "Edit FlareSolverr" : "Edit proxy");
  build(el, signal, proxies, tags?.toSorted((a, b) => a.label.localeCompare(b.label)), ixs, p, p ? p.kind === "flaresolverr" : arg === "flaresolverr");
}

// What the API takes for each kind; lists ascending to compare (PUT /proxies/{id} as the proxy is).
const up = l => l.toSorted((a, b) => a - b);
const inputOf = p => p.kind === "flaresolverr" ? {name: p.name, kind: p.kind, url: p.url, timeoutSeconds: p.timeoutSeconds, tags: up(p.tags)}
  : {name: p.name, kind: p.kind, host: p.host, port: p.port, username: p.username, tags: up(p.tags)};

function hostProblem(v) {
  if (!v) return "Enter the proxy's host: a name or an IP address.";
  if (/^[a-z][a-z0-9+.-]*:\/\//i.test(v)) return "Leave the scheme (http://) out: the kind says it.";
  if (/[\s/?#@]/.test(v)) return "Only the name or address: no spaces, path or user name.";
  if (/^[^:[\]]+:\d*$/.test(v)) return "Put the port in Port, not after the host.";
  return null;
}

function urlProblem(v) {
  if (!v) return "Enter the FlareSolverr's address, as http://localhost:8191/.";
  let u;
  try { u = new URL(v); } catch (e) { return "Enter a whole address, starting with http:// or https://."; }
  if (!/^https?:$/.test(u.protocol)) return "The address must start with http:// or https://.";
  if (/\s/.test(v)) return "Leave spaces out of the address.";
  return null;
}

function build(el, signal, proxies, tags, ixs, p, fs) {
  const names = new Set(proxies.filter(x => x.id !== p?.id).map(x => x.name.toLowerCase()));
  let free = fs ? "FlareSolverr" : "Proxy";
  for (let n = 2; !p && names.has(free.toLowerCase()); n++) free = `${fs ? "FlareSolverr" : "Proxy"} (${n})`;
  const name = field("px-name", "Name", input("px-name", {value: p ? p.name : free, required: true, dir: "auto"}), "What dredgr calls it.");
  const kinds = fs ? null : h("fieldset", {class: "field multi"}, h("legend", {class: "label"}, "Protocol"),
    ["http", "socks5", "socks4"].map(k => h("div", {class: "check-field"},
      h("label", {class: "check", for: `px-kind-${k}`}, h("input", {type: "radio", class: "pick", name: "px-kind", id: `px-kind-${k}`, value: k,
        checked: k === (p ? p.kind : "http"), "aria-describedby": `px-kind-${k}-hint`}), h("span", null, KIND[k])),
      h("p", {class: "field-hint muted", id: `px-kind-${k}-hint`}, KIND_MEANS[k]))));
  const kind = () => fs ? "flaresolverr" : kinds.querySelector("[name=px-kind]:checked").value;
  // A proxy's: host, port, user name, password. A FlareSolverr's: URL and timeout.
  const host = fs ? null : field("px-host", "Host", input("px-host", {class: "input mono", required: true, value: p?.host ?? "",
    placeholder: "proxy.example.org"}), "A name or an IP address, without a scheme or port.");
  const port = fs ? null : field("px-port", "Port", input("px-port", {class: "input mono px-port", inputmode: "numeric", required: true,
    value: p?.port ?? "", placeholder: "8080"}), null);
  const user = fs ? null : field("px-user", optional("User name"), input("px-user", {class: "input mono", value: p?.username ?? ""}), null);
  const s = fs ? null : secretInput("px-pass", "password", p?.passwordSet ? {placeholder: "Saved: type to replace it"} : {});
  const pass = fs ? null : field("px-pass", p?.passwordSet ? [optional("Password"), " ", h("span", {class: "tag secret-state"}, "Set")] : optional("Password"),
    s.control, p?.passwordSet ? "Leave it empty to keep the saved one; a new user name needs its password typed again." : "It goes with the user name; SOCKS5 takes both or neither.", s.row);
  const url = fs ? field("px-url", "URL", input("px-url", {type: "url", inputmode: "url", class: "input mono", required: true,
    value: p ? p.url : "http://localhost:8191/"}), "Where dredgr reaches FlareSolverr's API.") : null;
  const timeout = fs ? field("px-timeout", optional("Timeout"), input("px-timeout", {class: "input px-port", inputmode: "numeric",
    value: p && p.timeoutSeconds !== 60 ? p.timeoutSeconds : "", placeholder: "60"}), "Seconds it may take to solve a challenge, 1 to 600. Empty: 60.") : null;
  const tagPart = tags ? tagPicker("px", tags, p ? p.tags : [], `It carries the indexers that share one of these tags.`) : null;
  const binds = tagPart && ixs ? h("p", {class: "muted px-binds", "aria-live": "polite"}) : null;
  const submit = h("button", {type: "submit", class: "btn primary", id: "px-save"}, "Save");
  const idle = "Save tests it first."; // Save is the test: the API tests saved proxies only
  const status = h("p", {class: "add-status muted", role: "status"}, idle);
  const problem = h("div", {class: "import-problem", role: "alert", id: "px-problem"});
  const away = p ? `#/proxies/${p.id}` : "#/proxies";
  const f = h("form", {class: "add-fields", novalidate: true, "aria-labelledby": "add-title"},
    name.box, kinds, fs ? [url.box, timeout.box] : [h("div", {class: "px-where"}, host.box, port.box), user.box, pass.box],
    tagPart ? [tagPart.box, binds] : null,
    h("div", {class: "form-actions"}, submit, h("a", {class: "btn", href: away}, "Cancel"), status), problem);
  fill(el, h("div", {class: "add-form"},
    h("a", {class: "back-link always", href: away}, h("span", null, p ? "Back to the proxy" : "All proxies")),
    h("div", {class: "add-head"}, h("h2", {id: "add-title", dir: "auto"}, p ? p.name : fs ? "FlareSolverr" : "Proxy"),
      h("p", {class: "add-facts"}, fs ? KIND_MEANS.flaresolverr : "Carries the requests of the indexers sharing its tags to their sites: searches, logins, grabs.")),
    f));

  // SOCKS4 takes no password.
  const kindShown = () => { if (pass) pass.box.hidden = kind() === "socks4"; };
  kindShown();
  kinds?.addEventListener("change", kindShown);

  // The indexers the tags ticked bind; those a proxy (or FlareSolverr) listed before this one carries.
  const showBinds = () => {
    const ids = tagPart.ids();
    const hit = ids.length ? ixs.filter(i => i.tags.some(t => ids.includes(t))) : [];
    const before = new Set(proxies.filter(x => (x.kind === "flaresolverr") === fs && (!p || x.id < p.id)).flatMap(x => x.indexerIds));
    const first = hit.filter(i => !before.has(i.id));
    const rest = hit.filter(i => before.has(i.id));
    const names = l => l.slice(0, 5).map(i => i.name).join(", ") + (l.length > 5 ? ` and ${l.length - 5} more` : "");
    fill(binds, !ids.length ? "With no tag ticked it carries no indexer."
      : !hit.length ? "No indexer has these tags yet."
      : [first.length ? `It would carry ${plural(first.length, "indexer")}: ${names(first)}.` : "It would carry none of the indexers with these tags.",
        rest.length ? ` ${names(rest)} ${rest.length === 1 ? "goes" : "go"} through one listed before it.` : ""]);
  };
  if (binds) {
    showBinds();
    tagPart.box.addEventListener("change", showBinds);
  }

  const portCheck = () => !port.control.value.trim() ? "Enter the proxy's port." : wholeProblem(port.control.value, 1, 65535);
  const checks = [
    [name, () => {
      const v = name.control.value.trim();
      return !v ? "Give it a name." : names.has(v.toLowerCase()) ? `Another proxy is called “${v}”.` : null;
    }],
    ...fs ? [[url, () => urlProblem(url.control.value.trim())], [timeout, () => wholeProblem(timeout.control.value, 1, 600)]]
      : [[host, () => hostProblem(host.control.value.trim())], [port, portCheck],
        [user, () => kind() === "http" && user.control.value.includes(":") ? "An HTTP proxy's user name cannot hold “:”." : null],
        [pass, () => {
          const k = kind(), u = user.control.value.trim(), w = s.control.value;
          const kept = p?.passwordSet && u === p.username;
          if (k === "socks4" || !w && !(k === "socks5" && u && !kept)) return null;
          return w && !u ? "Enter the user name this password goes with." : !w ? "SOCKS5 needs the password with the user name." : null;
        }]],
    ...tagPart?.check ? [tagPart.check] : [],
  ];

  const snap = () => JSON.stringify([...f.elements].map(c => c.type === "checkbox" || c.type === "radio" ? c.checked : c.value ?? ""));
  const start = snap();
  let done = false, saving = false;
  const mine = {dirty: () => !done && !saving && snap() !== start, name: p?.name};
  shown = mine;
  const unload = e => { if (mine.dirty()) e.preventDefault(); };
  addEventListener("beforeunload", unload);
  signal.addEventListener("abort", () => {
    removeEventListener("beforeunload", unload);
    if (shown === mine) shown = null;
  });
  checkAsLeft(el.querySelector(".add-form"), checks);
  // A changed protocol checks the sign-in again (SOCKS5 needs both).
  kinds?.addEventListener("change", () => { if (pass.control.getAttribute("aria-invalid") === "true") say(pass, checks.find(c => c[0] === pass)[1]()); });

  const body = () => {
    const k = kind();
    const v = fs ? {name: name.control.value.trim(), kind: k, url: url.control.value.trim(), timeoutSeconds: whole(timeout.control.value) ?? 60}
      : {name: name.control.value.trim(), kind: k, host: host.control.value.trim().replace(/^\[(.*)\]$/, "$1"), port: whole(port.control.value),
        username: user.control.value.trim()};
    v.tags = tagPart ? tagPart.ids() : p ? up(p.tags) : [];
    if (!fs && k !== "socks4" && s.control.value) v.password = s.control.value;
    if (!fs && k === "socks4" && p?.passwordSet) v.password = ""; // SOCKS4 takes none
    return v;
  };

  const save = async force => {
    if (saving) return;
    let bad = null;
    for (const [fld, why] of checks) {
      if (fld.box?.hidden) continue;
      const w = why();
      say(fld, w);
      if (w && !bad) bad = fld;
    }
    fill(problem);
    if (bad) return focusBad(bad.control);
    saving = true;
    submit.setAttribute("aria-disabled", "true");
    fill(submit, force ? "Saving…" : "Testing…");
    fill(status, force ? "" : "dredgr is testing it on the indexers it would carry.");
    let v = body();
    try {
      await tagPart?.prepare();
      v = body();
      if (p && !force && same(v, inputOf(p))) {
        done = true;
        toast(`Nothing changed in ${p.name}.`);
        location.hash = away;
        return;
      }
      const saved = await api(p ? `proxies/${p.id}` : "proxies", {method: p ? "PUT" : "POST", body: v, query: force ? {forceSave: "true"} : null});
      done = true;
      const words = `${p ? "Saved" : "Added"} ${saved.name}${force ? " without testing it" : ""}.`;
      const detail = saved.indexerIds.length ? `It carries ${plural(saved.indexerIds.length, "indexer")} from their next request.` : "It carries no indexer.";
      if (signal.aborted) toast(words, {detail, action: {label: "Show it", run: () => { location.hash = `#/proxies/${saved.id}`; }}});
      else {
        toast(words, {detail});
        location.hash = `#/proxies/${saved.id}`;
      }
    } catch (e) {
      if (e.name === "AbortError" || e.kind === "unauthorized") return;
      const why = e.kind === "unreachable" ? "dredgr is not answering. Nothing was saved; try again once it is back." : e.problem?.detail || e.message;
      if (signal.aborted) return toast(p ? `The changes to ${p.name} were not saved` : `${v.name} was not added`, {tone: "danger", detail: why});
      if (e.status === 409 && /^name: /.test(why)) {
        say(name, "Another proxy has this name.");
        return name.control.focus();
      }
      // dredgr's words for a failed test end in what an API client sends next: the reason alone here.
      const failed = e.status === 400 && /^The proxy's test failed, so it was not saved: ([^]*?)\. Correct it, or send [^]*forceSave/.exec(why);
      const anyway = failed ? h("button", {type: "button", class: "btn", id: "px-anyway"}, "Save without testing") : null;
      anyway?.addEventListener("click", () => save(true));
      fill(problem, icon("error"), h("div", null,
        h("p", {class: "problem-head"}, e.tag ? `Not saved: the tag “${e.tag}” was not made` : e.status === 404 && p ? "Not saved: the proxy is gone"
          : failed ? "Not saved: the test failed" : "Not saved"),
        h("p", {class: "problem-detail", dir: "auto"}, e.status === 404 && p ? "It was deleted after this page read it." : failed ? `${failed[1][0].toUpperCase()}${failed[1].slice(1)}.` : why),
        anyway ? h("p", {class: "muted"}, "Without the test, its indexers will show whether it works.") : null,
        anyway ? h("p", {class: "problem-ways"}, anyway) : null));
      (anyway || submit).focus();
    } finally {
      saving = false;
      if (submit.isConnected) {
        submit.removeAttribute("aria-disabled");
        fill(submit, "Save");
        fill(status, idle);
      }
    }
  };
  f.addEventListener("submit", e => {
    e.preventDefault();
    save(false);
  });
  if (matchMedia("(hover: hover) and (pointer: fine)").matches) setTimeout(() => { if (!signal.aborted) (p ? name : fs ? url : host).control.focus(); }, 0);
}
