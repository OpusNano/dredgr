export const title = "Edit indexer";

let form = null;

export async function render({el, params, signal}) {
  form = await import("./indexer-form.js");
  if (params.length !== 1) params = [""];
  return form.editForm({el, id: params[0], signal});
}

export const leave = () => form?.leave() ?? null;
