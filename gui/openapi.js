import {api} from "./api.js";

const KEY = "dredgr.operations";
let ops = null;
let keptFor = "";
try {
  const kept = JSON.parse(localStorage.getItem(KEY) || "null");
  if (kept && Array.isArray(kept.ops)) {
    ops = new Set(kept.ops);
    keptFor = kept.process || "";
  }
} catch (e) {}

const listeners = new Set();

/** Whether dredgr documents `op` ("GET /system/status"); true while nothing is known. */
export const has = op => ops === null || ops.has(op);

export const onChange = f => listeners.add(f);

/** Makes sure the list is the one of `status`'s process (from GET /system/status). */
export async function sync(status) {
  const process = `${status.version}@${status.startTime}`;
  if (ops !== null && process === keptFor) return;
  await new Promise(r => requestAnimationFrame(() => setTimeout(r, 0)));
  const spec = await api("openapi.json");
  const found = [];
  for (const [path, item] of Object.entries(spec.paths || {}))
    for (const m of Object.keys(item))
      if (["get", "put", "post", "delete", "patch"].includes(m)) found.push(`${m.toUpperCase()} ${path}`);
  ops = new Set(found);
  keptFor = process;
  try {
    localStorage.setItem(KEY, JSON.stringify({process, ops: found}));
  } catch (e) { /* kept for this page only */ }
  for (const f of listeners) f();
}
