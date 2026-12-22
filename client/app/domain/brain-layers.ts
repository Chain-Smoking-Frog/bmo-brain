import * as api from "./brain-api";

// The layers a picker finds at the brain for the words typed, past the pages the index had read, after the choices the
// picker leads with; nothing where the brain does not answer.
export async function layerChoices(
  brainId: number,
  words: string,
  leading: readonly { value: string; label: string }[] = []
): Promise<{ value: string; label: string }[]> {
  try {
    const page = await api.layerPage(brainId, { q: words.trim(), limit: 50 });

    return [...leading, ...page.items.map((layer) => ({ value: String(layer.id), label: layer.name }))];
  } catch {
    return [];
  }
}
