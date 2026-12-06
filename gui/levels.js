// How far a definition is verified (GET /definitions' `verification`), in words: shared by the
// Indexers detail and the picker of Add indexer.

export const LEVELS = {
  L3: "Same releases as Prowlarr",
  L2: "Same requests as Prowlarr",
  L1: "Same capabilities as Prowlarr",
  L0: "Loads; not compared",
  prowlarrOnly: "As Prowlarr's code, not the site",
  jackettOnly: "As Jackett's code, not the site",
};

const MEANS = {
  L3: "The releases it reads from a page made from its own selectors equal Prowlarr's; its requests and capabilities too.",
  L2: "The requests it sends the site, logins included, equal Prowlarr's; its capabilities too.",
  L1: "Its capabilities (search modes, parameters, categories) equal Prowlarr's.",
  L0: "dredgr reads it whole and everything in it compiles.",
  prowlarrOnly: "A native tracker: matches a model of the site made from Prowlarr's code, never the site itself.",
  jackettOnly: "A native tracker Prowlarr lacks: matches a model of the site made from Jackett's code, never the site itself.",
};

/** The level's words, then what they mean and what it was compared with: a tooltip. */
export function levelTitle(v) {
  return [
    `${LEVELS[v.level] || v.level}.`,
    MEANS[v.level] || "",
    v.comparedWith ? `Compared with ${v.level === "jackettOnly" ? "Jackett" : "Prowlarr"} ${v.comparedWith}.` : v.level === "prowlarrOnly" || v.level === "jackettOnly" ? "" : "Never compared: a custom file, or changed since dredgr's comparison.",
    v.stoppedBy ? `Not higher: ${v.stoppedBy}` : "",
    v.declaredDifferences.length ? `Differs on purpose: ${v.declaredDifferences.join("; ")}.` : "",
  ].filter(Boolean).join(" ");
}
