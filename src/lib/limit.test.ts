import { describe, expect, it } from "vitest";
import { mbToBytes } from "./format";
import { estimate, limitLabel, limitToPos, parseSize, posToMb, sliderTop, stepMb, type Limit } from "./limit";

const mb = (targetMb: number): Limit => ({ mode: "shrink", targetMb, format: null });
const original: Limit = { mode: "original", targetMb: 20, format: null };

describe("size slider", () => {
  it("goes from small to Original and back to the same size", () => {
    expect(limitToPos(original, 100)).toBe(1);
    expect(posToMb(1, 100)).toBeNull();
    for (const size of [2, 5, 10, 20, 35, 50, 100]) expect(posToMb(limitToPos(mb(size), 100), 100)).toBe(size);
  });
  it("lands on a common size when it is close", () => {
    expect(posToMb(limitToPos(mb(20), 100) + 0.01, 100)).toBe(20);
    expect(posToMb(limitToPos(mb(27), 100), 100)).toBe(27);
  });
  it("keeps typed sizes beyond its ends on the scale", () => {
    expect(limitToPos(mb(1), 100)).toBe(0);
    expect(limitToPos(mb(400), 100)).toBeLessThan(0.965);
  });
  it("reaches further for very long clips", () => {
    expect(sliderTop(1)).toBe(100);
    expect(sliderTop(60)).toBe(300);
    expect(sliderTop(500)).toBe(1000);
  });
  it("steps with the arrow keys", () => {
    expect(stepMb(mb(9.5), 1, 100)).toBe(10);
    expect(stepMb(mb(10), -1, 100)).toBe(9.5);
    expect(stepMb(mb(1), -1, 100)).toBe(1);
    expect(stepMb(mb(100), 1, 100)).toBeNull();
    expect(stepMb(original, 1, 100)).toBeNull();
    expect(stepMb(original, -1, 100)).toBe(100);
  });
});

describe("typed sizes", () => {
  it("reads numbers with a point or a comma", () => {
    expect(parseSize("12,5 MB")).toBe(12.5);
    expect(parseSize("0.2")).toBe(1);
    expect(parseSize("9999")).toBe(1000);
  });
  it("reads Original and ignores nonsense", () => {
    expect(parseSize("original")).toBeNull();
    expect(parseSize("")).toBeUndefined();
    expect(parseSize("big")).toBeUndefined();
    expect(limitLabel(original)).toBe("Original");
    expect(limitLabel(mb(9.5))).toBe("9.5 MB");
    expect(limitLabel(mb(20))).toBe("20 MB");
  });
});

describe("estimate", () => {
  it("stays under the limit and never exceeds the recording", () => {
    expect(estimate(mb(10), mbToBytes(70))).toBeLessThan(mbToBytes(10));
    expect(estimate(mb(50), mbToBytes(8))).toBeLessThan(mbToBytes(8));
    expect(estimate(original, 123)).toBe(123);
  });
});
