import { describe, expect, it } from "vitest";
import { record, restore, type History } from "./history";
import { markIn, markOut, moveSection, type MarkState } from "./sections";

const empty: History = { undo: [], redo: [] };
const start: MarkState = { sections: [], pendingIn: null, selected: null };
const pending = markIn(start, 2, 20);
const cut = { ...markOut(pending, 7, 20), selected: 1 };

describe("highlight history", () => {
  it("restores both the pending mark and the completed cut", () => {
    const history = record(record(empty, start, pending), pending, cut);
    const back = restore(history, "undo")!;
    expect(back.state).toEqual(pending);
    expect(restore(back.history, "undo")?.state).toEqual(start);
    expect(restore(back.history, "redo")?.state).toEqual(cut);
  });

  it("restores the selection after deletion", () => {
    const back = restore(record(empty, cut, start), "undo")!;
    expect(back.state).toEqual(cut);
    expect(restore(back.history, "redo")?.state).toEqual(start);
  });

  it("keeps redo through clicks and unchanged drags, then drops it on a new edit", () => {
    const history = restore(record(empty, cut, start), "undo")!.history;
    const unchanged = { selected: null, pendingIn: null, sections: moveSection(cut.sections, 1, 0, 20) };
    expect(record(history, cut, unchanged)).toBe(history);
    const moved = { ...cut, sections: moveSection(cut.sections, 1, 3, 20) };
    expect(restore(record(history, cut, moved), "redo")).toBeUndefined();
  });

  it("keeps the last 100 edits", () => {
    let history = empty;
    for (let i = 0; i < 101; i++) {
      history = record(history, markIn(start, i, 120), markIn(start, i + 1, 120));
    }
    expect(history.undo).toHaveLength(100);
    expect(history.undo[0].before.pendingIn).toBe(1);
  });
});
