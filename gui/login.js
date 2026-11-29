// Who is let in, when nobody is (docs/GUI.md, Auth; main.js's toGate()), read with gate.css only
// then, off every first load: GET /auth decides (auth.js). Under the method forms with a user the
// sign-in (D-383), slowed after failures (D-384); else the key gate (gate.js); after the key, while
// no login is set, the first run's "Set a login" (D-381: forms or external; none is not offered,
// as in Prowlarr).

import {h, icon} from "./dom.js";
import {api} from "./api.js";
import * as auth from "./auth.js";

const styled = new Promise(done => document.head.append(h("link", {rel: "stylesheet",
  href: new URL("gate.css", import.meta.url).href, onload: done, onerror: done})));

const why = e => e.kind === "unreachable" ? "dredgr is not answering. Is it running?"
  : [e.problem?.title, e.problem?.detail].filter(Boolean).join(": ") || String(e.message || e);

// A screen: the card with dredgr's name, its fields, the error under them and the button.
function screen(root, title, parts, button) {
  const error = h("p", {class: "field-error", role: "alert"});
  const submit = h("button", {type: "submit", class: "btn primary"}, button);
  const form = h("form", {class: "gate-card", novalidate: true},
    h("div", {class: "brand"}, h("img", {src: new URL("icon.svg", import.meta.url).href, alt: "", width: 28, height: 28}), h("span", null, "dredgr")),
    h("h1", null, title), parts, error, submit);
  root.replaceChildren(h("main", {class: "gate", id: "main"}, form));
  const say = text => error.replaceChildren(...(text ? [icon("error"), h("span", null, text)] : []));
  // Runs `go` with the button busy; its error (thrown) is said.
  const busy = async (label, go) => {
    submit.disabled = true;
    submit.textContent = label;
    say("");
    try {
      return await go();
    } finally {
      submit.disabled = false;
      submit.textContent = button;
    }
  };
  return {form, submit, say, busy};
}

const field = (id, label, attrs) => [h("label", {for: id, class: "label"}, label),
  h("input", {id, class: "input", required: true, autocapitalize: "off", spellcheck: "false", ...attrs})];

const check = (id, label, attrs) => h("label", {class: "check", for: id}, h("input", {type: "checkbox", class: "pick", id, ...attrs}), h("span", null, label));

/**
 * Resolves once this browser is let in. `a`: GET /auth's answer as the first load read it (null:
 * no answer), read here when not given; `reason` "refused": the kept key, or the session, ended;
 * "out": the shell's "Sign out". `key: ""` in every call: the kept headers, no shell events.
 */
export async function enter(root, reason, a) {
  if (reason === "out") await api("auth/logout", {method: "POST", key: ""}).catch(() => null).then(auth.forget);
  const first = a !== undefined;
  if (!first) a = await api("auth", {key: ""}).catch(() => null);
  if (a) auth.told(a);
  if (!auth.signedIn()) {
    const login = auth.usesLogin();
    document.title = `${login ? "Sign in" : "API key"} · dredgr`;
    // A key kept from before the login: no note.
    await (login ? signIn(root, first ? null : reason) : (await import("./gate.js")).gate(root, verify, reason, auth.keep));
  }
  if (a && !a.loginSet) {
    document.title = "Set a login · dredgr";
    await setLogin(root);
  }
}

// The gate's check of a key: null when dredgr takes it, else the reason to show.
async function verify(key) {
  try {
    await api("system/status", {key});
    return null;
  } catch (e) {
    return e.kind === "unauthorized" ? "refused" : e.kind === "unreachable" ? "unreachable" : why(e);
  }
}

// The sign-in: resolves once dredgr opens a session.
async function signIn(root, reason) {
  await styled;
  return new Promise(done => {
    const [ul, user] = field("login-user", "Username", {name: "username", autocomplete: "username"});
    const [pl, pass] = field("login-password", "Password", {name: "password", type: "password", autocomplete: "current-password"});
    const note = reason === "refused" ? h("p", {class: "gate-note", role: "status"}, icon("warning"), h("span", null, "Signed out. Sign in again.")) : null;
    const stay = check("login-stay", "Stay signed in");
    const {form, submit, say, busy} = screen(root, "Sign in", [note, ul, user, pl, pass, stay], "Sign in");
    let until = 0; // slowed (429): no try before then
    const slowed = () => {
      const left = Math.ceil((until - Date.now()) / 1000);
      submit.disabled = left > 0;
      if (left > 0) {
        say(`Too many failed sign-ins: try again in ${left} s.`);
        setTimeout(slowed, 1000);
      } else say("");
    };
    form.addEventListener("submit", async e => {
      e.preventDefault();
      if (Date.now() < until) return;
      const name = user.value.trim();
      if (!name || !pass.value) {
        say("Enter the username and the password.");
        (name ? pass : user).focus();
        return;
      }
      try {
        auth.told(await busy("Signing in…", () => api("auth/login", {method: "POST", key: "",
          body: {username: name, password: pass.value, rememberMe: stay.firstChild.checked}})));
        done();
      } catch (e2) {
        note?.remove();
        if (e2.type === "too-many-logins") {
          until = Date.now() + (e2.problem.retryAfter || 1) * 1000;
          slowed();
        } else say(e2.type === "login-failed" ? "The username or the password is wrong." : why(e2));
        pass.select();
        pass.focus();
      }
    });
    user.focus();
  });
}

// The first run's "Set a login", with the key: resolves once one is set.
async function setLogin(root) {
  await styled;
  return new Promise(done => {
    const kinds = h("fieldset", {class: "field multi"}, h("legend", {class: "label"}, "How to sign in"),
      [["forms", "Username and password", "dredgr asks for them in this browser."],
        ["external", "A reverse proxy", "The proxy in front of dredgr signs you in; this browser keeps the API key."]].map(([v, label, hint]) =>
        h("div", {class: "check-field"}, h("label", {class: "check", for: `set-${v}`}, h("input", {type: "radio", class: "pick", name: "set-kind",
          id: `set-${v}`, value: v, checked: v === "forms", "aria-describedby": `set-${v}-hint`}), h("span", null, label)),
        h("p", {class: "field-hint muted", id: `set-${v}-hint`}, hint))));
    const [ul, user] = field("set-user", "Username", {name: "username", autocomplete: "username"});
    const [pl, pass] = field("set-password", "Password", {name: "password", type: "password", autocomplete: "new-password"});
    const [cl, again] = field("set-again", "Password again", {type: "password", autocomplete: "new-password"});
    const login = h("div", {class: "set-login"}, ul, user, pl, pass, cl, again);
    const {form, say, busy} = screen(root, "Set a login", [h("p", {class: "muted"},
      "Choose how this interface asks who you are. The API key stays for the apps."), kinds, login], "Save");
    // Started from the config (a 409): dredgr keeps it; the key goes on working.
    const anyway = h("button", {type: "button", class: "btn", hidden: true}, "Continue with the key");
    anyway.addEventListener("click", () => done());
    form.append(anyway);
    const forms = () => form.querySelector("#set-forms").checked;
    kinds.addEventListener("change", () => { login.hidden = !forms(); });
    form.addEventListener("submit", async e => {
      e.preventDefault();
      const name = user.value.trim();
      const miss = forms() && (!name ? user : !pass.value ? pass : pass.value !== again.value ? again : null);
      if (miss) {
        say(miss === again ? "The passwords differ." : "Enter a username and a password.");
        miss.focus();
        return;
      }
      try {
        await busy("Saving…", async () => {
          if (!forms()) return auth.told(await api("auth", {method: "PUT", key: "", body: {method: "external"}}));
          await api("auth", {method: "PUT", key: "", body: {method: "forms", username: name, password: pass.value}});
          auth.told(await api("auth/login", {method: "POST", key: "", body: {username: name, password: pass.value, rememberMe: false}}));
        });
        done();
      } catch (e2) {
        say(why(e2));
        anyway.hidden = e2.status !== 409;
      }
    });
    user.focus();
  });
}
