// Who may call the API (docs/GUI.md, Auth), as GET /auth says (told()): under forms with a user a
// login (login.js), its cookie and CSRF token (D-383); else dredgr's API key from the gate (gate.js),
// kept in localStorage, sent as X-Api-Key.

const KEY = "dredgr.apiKey";

function read() {
  try {
    return localStorage.getItem(KEY) || "";
  } catch (e) {
    return "";
  }
}

let current = read().trim(), login = false, ok = true, csrf = null; // ok: dredgr lets it in

export const signedIn = () => ok && (login || current !== "");
export const usesLogin = () => login;

/** The headers that authorise a request. */
export const headers = () => (login ? csrf ? {"X-Dredgr-Csrf": csrf} : {} : current ? {"X-Api-Key": current} : {});

/** Keeps the key the gate took, or none. */
export function keep(key) {
  current = key;
  ok = true;
  try {
    if (key) localStorage.setItem(KEY, key);
    else localStorage.removeItem(KEY);
  } catch (e) { /* storage refused: the key lasts this page only */ }
}

/** Takes GET /auth's answer, or a login's. */
export function told(a) {
  login = a.method === "forms" && a.loginSet;
  if (login && current) keep("");
  ok = a.signedIn;
  csrf = a.csrf;
}

/** Forgets the key or the login (this browser asks again). */
export const forget = () => { keep(""); ok = false; };
