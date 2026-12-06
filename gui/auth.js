const KEY = "dredgr.apiKey";

function read() {
  try {
    return localStorage.getItem(KEY) || "";
  } catch (e) {
    return "";
  }
}

let current = read().trim(), login = false, accepted = true, csrf = null;

export const signedIn = () => accepted && (login || current !== "");
export const usesLogin = () => login;

export const headers = () => (login ? csrf ? {"X-Dredgr-Csrf": csrf} : {} : current ? {"X-Api-Key": current} : {});

export function keep(key) {
  current = key;
  accepted = true;
  try {
    if (key) localStorage.setItem(KEY, key);
    else localStorage.removeItem(KEY);
  } catch (e) { /* storage refused: the key lasts this page only */ }
}

/** Takes GET /auth's answer, or a login's. */
export function told(a) {
  login = a.method === "forms" && a.loginSet;
  if (login && current) keep("");
  accepted = a.signedIn;
  csrf = a.csrf;
}

export const forget = () => { keep(""); accepted = false; };
