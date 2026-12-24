// One line for screen readers. The page keeps it in a live region.

export const live = $state({ text: "" });

let timer: ReturnType<typeof setTimeout> | undefined;

export function say(text: string) {
  // empty it first, so the same words twice in a row are read twice
  live.text = "";
  clearTimeout(timer);
  timer = setTimeout(() => (live.text = text), 60);
}
