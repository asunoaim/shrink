import { describe, expect, it } from "vitest";
import { follow, fullView, isZoomed, pan, tickTimes, zoomAt } from "./zoom";

const HOUR = 3600;

describe("zoomAt", () => {
  it("keeps the time under the pointer in place", () => {
    const v = zoomAt(fullView(HOUR), 4, 900, HOUR);
    expect(v.span).toBe(900);
    expect((900 - v.start) / v.span).toBeCloseTo(0.25);
  });
  it("stops at two seconds and at the full recording", () => {
    expect(zoomAt(fullView(HOUR), 1e6, 10, HOUR).span).toBe(2);
    expect(zoomAt({ start: 100, span: 10 }, 0.0001, 105, HOUR)).toEqual(fullView(HOUR));
    expect(zoomAt(fullView(1), 8, 0.5, 1)).toEqual(fullView(1));
  });
  it("never shows time outside the recording", () => {
    for (const at of [0, HOUR]) {
      const v = zoomAt(fullView(HOUR), 100, at, HOUR);
      expect(v.start).toBeGreaterThanOrEqual(0);
      expect(v.start + v.span).toBeLessThanOrEqual(HOUR);
    }
  });
});

describe("pan and follow", () => {
  const v = { start: 100, span: 20 };
  it("pans up to the edges", () => {
    expect(pan(v, 5, HOUR).start).toBe(105);
    expect(pan(v, -500, HOUR).start).toBe(0);
    expect(pan(v, 1e5, HOUR).start).toBe(HOUR - 20);
  });
  it("follows the playhead only when it leaves", () => {
    expect(follow(v, 110, HOUR)).toBe(v);
    expect(follow(v, 121, HOUR).start).toBe(119);
    expect(follow(v, 50, HOUR).start).toBe(48);
  });
  it("knows when it is zoomed", () => {
    expect(isZoomed(v, HOUR)).toBe(true);
    expect(isZoomed(fullView(HOUR), HOUR)).toBe(false);
  });
});

describe("tickTimes", () => {
  it("labels only the visible part", () => {
    expect(tickTimes({ start: 100, span: 10 })).toEqual([100, 101, 102, 103, 104, 105, 106, 107, 108, 109, 110]);
    expect(tickTimes(fullView(180))).toEqual([0, 30, 60, 90, 120, 150, 180]);
  });
  it("shows parts of a second up close", () => {
    expect(tickTimes({ start: 10, span: 2 })).toHaveLength(11);
  });
});
