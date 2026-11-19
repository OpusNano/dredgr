// Edit an indexer (docs/GUI.md screen 4, G4d, U-20): #/edit/{id}, reached from the indexer's detail,
// its row menu and the palette. The form is the Add form's (screens/indexer-form.js), filled from
// GET /indexers/{id}; an indexer the config file lists shows read only.

export const title = "Edit indexer";

let form = null; // screens/indexer-form.js once loaded

export async function render({el, params, signal}) {
  form = await import("./indexer-form.js");
  if (params.length !== 1) params = [""];
  return form.editForm({el, id: params[0], signal});
}

/** Leaving with changes not saved asks first (main.js). */
export const leave = () => form?.leave() ?? null;
