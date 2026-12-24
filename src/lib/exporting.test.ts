import { describe, expect, it } from "vitest";
import type { ClipOutcome } from "./api";
import { clampTarget, doneOutputs, mergeRetry, retrySections } from "./exporting";
import { addSection, numbered, removeSection, type Section } from "./sections";

const done = (output: string): ClipOutcome => ({ kind: "done", output, sizeBytes: 1 });
const failed: ClipOutcome = { kind: "failed", error: "disk full", detail: "" };

describe("clampTarget", () => {
  it("pulls a remembered target down to what the section can use", () => {
    expect(clampTarget(40, 1, 14.2)).toBe(14);
  });
  it("keeps one decimal under 10 MB", () => {
    expect(clampTarget(9.87, 1, 9.87)).toBe(9.8);
  });
  it("raises a target below the minimum", () => {
    expect(clampTarget(0.5, 1.3, 50)).toBe(1.3);
  });
  it("leaves a valid target alone", () => {
    expect(clampTarget(25, 1, 50)).toBe(25);
  });
});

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

describe("retrying clips that swapped places", () => {
  it("gives each clip its own result", () => {
    const exported = [
      { id: 1, start: 0, end: 5, number: 1 },
      { id: 2, start: 10, end: 15, number: 2 },
    ];
    const moved = [{ id: 1, start: 30, end: 35 }, exported[1]];
    const run = retrySections(exported, [failed, failed], moved);
    // the engine answers in time order: clip 2 first
    expect(run.map((s) => s.number)).toEqual([2, 1]);
    const merged = mergeRetry([failed, failed], run.map((s) => s.number), [done("clip 2"), failed]);
    expect(merged).toEqual([failed, done("clip 2")]);
    expect(retrySections(exported, merged, moved).map((s) => s.number)).toEqual([1]);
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
