// Which operations this dredgr documents (docs/GUI.md: the GUI hides a feature whose operation is
// missing, never calls an undocumented route). openapi.json is about 260 KB, so it is never read
// before the first paint (U-7): the operations ("GET /indexers/{id}") are kept in localStorage under
// the dredgr process that served them (version and start time: a new build is a new process); a
// page uses the kept list at once, and reads openapi.json after its first paint only when the
// process differs. With nothing kept yet everything shows until the list arrives.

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
} catch (e) { /* nothing kept */ }

const listeners = new Set();

/** Whether dredgr documents `op` ("GET /system/status"); true while nothing is known. */
export const has = op => ops === null || ops.has(op);

/** Calls `f` when the known operations change. */
export const onChange = f => listeners.add(f);

/** Makes sure the list is the one of `status`'s process (from GET /system/status). */
export async function sync(status) {
  const process = `${status.version}@${status.startTime}`;
  if (ops !== null && process === keptFor) return;
  await new Promise(r => requestAnimationFrame(() => setTimeout(r, 0))); // after the paint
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
