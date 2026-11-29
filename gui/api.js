// The API client: every call to dredgr goes through api(). Paths are relative to the GUI's own
// address, so dredgr's URL base holds without being told (the GUI is served at {base}/). Failures
// come back as ApiError with a kind the shell acts on:
//   unreachable  no answer at all (dredgr down, the connection cut): never navigator.onLine (U-2)
//   unauthorized 401: the key is missing or wrong
//   problem      any other non-2xx, with dredgr's problem details (RFC 9457)
// The shell listens on `events` for "unreachable", "unauthorized" and "reachable" (an answer came).

import {headers} from "./auth.js";

export const BASE = new URL("dredgr/v1/", document.baseURI);
export const events = new EventTarget();

export class ApiError extends Error {
  constructor(kind, status, problem) {
    super(problem?.detail || problem?.title || kind);
    this.kind = kind;
    this.status = status;
    this.problem = problem;
  }

  get type() { return /#problem-(.+)/.exec(this.problem?.type)?.[1]; }
}

async function problem(res) {
  try {
    const p = await res.json();
    if (p && typeof p === "object") return p;
  } catch (e) { /* not JSON: the status says it */ }
  return {title: res.statusText || `HTTP ${res.status}`, status: res.status, detail: ""};
}

// live.js's watch(), after the paint: off the first load (D-373).
export const watch = (...a) => requestAnimationFrame(() => setTimeout(() => import("./live.js").then(m => m.watch(...a))));

const signal = (name, detail) => events.dispatchEvent(new CustomEvent(name, {detail}));

/**
 * Calls dredgr: api("system/status"), api("indexers/3", {method: "PUT", body: {...}}).
 * `key` tries a key other than the kept one (the gate) and raises no shell events. A Blob body
 * (a file) is sent as its bytes with `type` as its Content-Type; any other body as JSON. `raw`:
 * the Response, body unread.
 */
export async function api(path, {method = "GET", body, type, signal: abort, key, query, raw: whole} = {}) {
  const url = new URL(path.replace(/^\//, ""), BASE);
  for (const [k, v] of Object.entries(query || {})) if (v != null && v !== "") url.searchParams.set(k, v);
  const hdr = {Accept: whole ? "*/*" : "application/json", ...(key ? {"X-Api-Key": key} : headers())};
  const raw = body instanceof Blob;
  if (body !== undefined) hdr["Content-Type"] = raw ? type || body.type || "application/octet-stream" : "application/json";
  const quiet = key !== undefined;
  let res, data;
  try {
    res = await fetch(url, {method, headers: hdr, body: body === undefined ? undefined : raw ? body : JSON.stringify(body),
      signal: abort, cache: "no-store", credentials: "omit"});
    if (res.ok) data = whole ? res : res.status === 204 ? null
      : (res.headers.get("Content-Type") || "").includes("json") ? await res.json() : await res.text();
  } catch (e) {
    if (e.name === "AbortError") throw e;
    if (e.name === "SyntaxError") throw new ApiError("problem", res.status, {title: "Unreadable answer",
      detail: `dredgr's answer to ${method} ${path} is not valid JSON.`});
    if (!quiet) signal("unreachable");
    throw new ApiError("unreachable", 0, null);
  }
  if (!quiet) signal("reachable");
  if (res.ok) return data;
  const p = await problem(res);
  if (res.status === 401) {
    if (!quiet) signal("unauthorized");
    throw new ApiError("unauthorized", 401, p);
  }
  throw new ApiError("problem", res.status, p);
}
