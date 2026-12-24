import { describe, expect, it } from "vitest";
import type { ClipOutcome } from "./api";
import { doneOutputs, mergeRetry, retrySections } from "./exporting";
import { addSection, numbered, removeSection, type Section } from "./sections";

const done = (output: string): ClipOutcome => ({ kind: "done", output, sizeBytes: 1 });
const failed: ClipOutcome = { kind: "failed", error: "disk full", detail: "" };

describe("retrySections", () => {
  const exported = [
    { id: 1, start: 0, end: 5, number: 1 },
    { id: 2, start: 10, end: 15, number: 2 },
    { id: 3, start: 20, end: 25, number: 3 },
  ];
  const outcomes = [done("a"), failed, { kind: "cancelled" } as ClipOutcome];
  it("keeps the numbers of unfinished clips", () => {
    expect(retrySections(exported, outcomes, exported).map((s) => s.number)).toEqual([2, 3]);
  });
  it("leaves out a clip that was deleted, even after a new one is drawn", () => {
    const drawn = [0, 10, 20].reduce((list, t) => addSection(list, t, t + 5, 60), [] as Section[]);
    const left = addSection(removeSection(drawn, drawn[2].id), 40, 45, 60);
    expect(retrySections(numbered(drawn), outcomes, left).map((s) => s.number)).toEqual([2]);
  });
  it("uses the clip as it is now", () => {
    const moved = exported.map((s) => (s.id === 2 ? { ...s, end: 12 } : s));
    expect(retrySections(exported, outcomes, moved)[0]).toMatchObject({ start: 10, end: 12, number: 2 });
  });
});

describe("mergeRetry", () => {
  it("replaces only the retried clips, by clip number", () => {
    const before = [done("a - clip 1.mp4"), failed, done("a - clip 3.mp4")];
    const after = mergeRetry(before, [2], [done("a - clip 2.mp4")]);
    expect(after).toEqual([done("a - clip 1.mp4"), done("a - clip 2.mp4"), done("a - clip 3.mp4")]);
  });
  it("lists every finished file for the clipboard", () => {
    expect(doneOutputs([done("x"), failed, done("y")])).toEqual(["x", "y"]);
  });
});
