// An indexer as PUT /indexers/{id} takes it (G2b, U-9, U-20); the edit form (indexer-form.js) sends
// only what it changed (PATCH, D-370), so another client's change meanwhile is kept.

/** `ix` (GET /indexers/{id}) as PUT takes it, secrets left out (kept); flows_test.py: complete, round trips. */
export function inputOf(ix) {
  const own = ix.kind === "definition" || ix.kind === "native";
  const t = ix.torrent;
  return {
    name: ix.name, kind: ix.kind, definition: ix.definition, baseUrl: ix.baseUrl,
    settings: own ? ix.settings.map(s => ({name: s.name, value: s.secret ? null : s.value})) : null,
    generic: ix.generic && {apiPath: ix.generic.apiPath, additionalParameters: ix.generic.additionalParameters},
    requestTimeoutSeconds: ix.requestTimeoutSeconds, tags: ix.tags, syncProfileId: ix.syncProfileId,
    enable: ix.enable, priority: ix.priority,
    torrent: t && {minimumSeeders: t.minimumSeeders, seedRatio: t.seedRatio, seedTimeMinutes: t.seedTimeMinutes,
      packSeedTimeMinutes: t.packSeedTimeMinutes, preferMagnetUrl: t.preferMagnetUrl},
    queryLimit: ix.queryLimit, grabLimit: ix.grabLimit, limitsUnit: ix.limitsUnit, redirect: ix.redirect,
    vipExpiration: ix.vipExpiration ?? null,
  };
}

/** The merge patch making input `was` into `now`: what differs, objects by member, settings by name. */
export function patchOf(was, now) {
  const out = {}, obj = v => v && typeof v === "object" && !Array.isArray(v);
  for (const [k, b] of Object.entries(now)) {
    const a = was[k];
    if (same(a, b)) continue;
    if (k === "settings" && b) {
      const c = b.filter(s => !same(s, a?.find(o => o.name === s.name)));
      if (c.length) out[k] = c;
    } else if (obj(a) && obj(b)) {
      const m = patchOf(a, b);
      for (const x in a) if (!(x in b) && a[x] !== null) m[x] = null;
      if (Object.keys(m).length) out[k] = m;
    } else out[k] = b;
  }
  return out;
}

/** Whether two JSON values are the same (the order of an object's keys aside). */
export function same(a, b) {
  if (a === b) return true;
  if (typeof a !== "object" || typeof b !== "object" || a === null || b === null || Array.isArray(a) !== Array.isArray(b)) return false;
  const ka = Object.keys(a), kb = Object.keys(b);
  return ka.length === kb.length && ka.every(k => Object.hasOwn(b, k) && same(a[k], b[k]));
}
