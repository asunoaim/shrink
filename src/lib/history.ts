import type { MarkState } from "./sections";

type Edit = { before: MarkState; after: MarkState };
export type History = { undo: Edit[]; redo: Edit[] };

// Section helpers replace arrays and never mutate earlier cuts.
export function record(history: History, before: MarkState, after: MarkState): History {
  if (
    before.pendingIn === after.pendingIn &&
    before.sections.length === after.sections.length &&
    before.sections.every(({ id, start, end }, i) => {
      const next = after.sections[i];
      return id === next.id && start === next.start && end === next.end;
    })
  ) return history;

  return { undo: [...history.undo.slice(-99), { before, after }], redo: [] };
}

export function restore(history: History, direction: "undo" | "redo") {
  const edit = history[direction].at(-1);
  if (!edit) return;
  const { undo, redo } = history;
  return direction === "undo"
    ? { state: edit.before, history: { undo: undo.slice(0, -1), redo: [...redo, edit] } }
    : { state: edit.after, history: { undo: [...undo, edit], redo: redo.slice(0, -1) } };
}
