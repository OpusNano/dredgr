// An indexer as PUT /indexers/{id} takes it (G2b, U-9; its own module since G4d, U-20): Indexers'
// one-value changes and the edit form (screens/indexer-form.js) both start from it, so a property
// the form does not show is sent back as it is, never left to its default.

/**
 * The indexer `ix` (GET /indexers/{id}) as PUT /indexers/{id} takes it, every value as it is:
 * secrets left out (null keeps them), the rest as shown. tools/gui/flows_test.py proves it sends
 * every property IndexerInput has and that a round trip changes nothing.
 */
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

/** Whether two JSON values are the same (the order of an object's keys aside). */
export function same(a, b) {
  if (a === b) return true;
  if (typeof a !== "object" || typeof b !== "object" || a === null || b === null || Array.isArray(a) !== Array.isArray(b)) return false;
  const ka = Object.keys(a), kb = Object.keys(b);
  return ka.length === kb.length && ka.every(k => Object.hasOwn(b, k) && same(a[k], b[k]));
}
