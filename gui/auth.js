// Who may call the API (docs/GUI.md, Auth): today dredgr's API key, entered once, kept in
// localStorage, sent as X-Api-Key. Everything about it is here and in the one gate screen (gate.js), so
// a login screen can replace the gate later (the owner's open decision) without touching the rest:
// the rest asks only headers(), signedIn(), forget() and gate().

const KEY = "dredgr.apiKey";

function read() {
  try {
    return localStorage.getItem(KEY) || "";
  } catch (e) {
    return "";
  }
}

let current = read().trim();

export const signedIn = () => current !== "";

/** The headers that authorise a request. */
export const headers = () => (current ? {"X-Api-Key": current} : {});

function keep(key) {
  current = key;
  try {
    if (key) localStorage.setItem(KEY, key);
    else localStorage.removeItem(KEY);
  } catch (e) { /* storage refused: the key lasts this page only */ }
}

/** Forgets the key (this browser asks for it again). */
export const forget = () => keep("");

/**
 * The gate screen: asks for the key and resolves once dredgr accepts one (gate.js, read with its CSS
 * only when it shows). `verify(key)` resolves to null when dredgr accepts it, or to the reason to
 * show; `reason` is why the gate shows ("refused": the kept key stopped working).
 */
export const gate = async (root, verify, reason) => (await import("./gate.js")).gate(root, verify, reason, keep);
