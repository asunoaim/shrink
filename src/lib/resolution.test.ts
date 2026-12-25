import { describe, expect, it } from "vitest";
import type { Format, SizeAdvice } from "./api";
import { choices, current } from "./resolution";

const qhd: Format = { width: 2560, height: 1440, fps: 120 };
const hd120: Format = { width: 1280, height: 720, fps: 120 };
const hd60: Format = { width: 1280, height: 720, fps: 60 };
const roomy: SizeAdvice = { sliderMinBytes: 1, sliderMaxBytes: 100, tooSmall: false, suggestions: [] };
const tight: SizeAdvice = {
  ...roomy,
  tooSmall: true,
  suggestions: [
    { format: hd60, bpp: 0.05, clean: true, suggested: true },
    { format: hd120, bpp: 0.03, clean: false, suggested: false },
  ],
};

describe("choices", () => {
  it("offers nothing to change when the size is roomy", () => {
    expect(choices(roomy, qhd, null)).toEqual([{ value: null, format: qhd, verdict: "clean" }]);
    expect(choices(null, qhd, null)).toHaveLength(1);
  });

  it("lowers a tight clip by itself and keeps the recording's format one choice away", () => {
    const list = choices(tight, qhd, null);
    expect(list.map((c) => c.value)).toEqual([null, qhd, hd120]);
    expect(current(list, null)).toEqual({ value: null, format: hd60, verdict: "clean" });
    expect(current(list, qhd)).toEqual({ value: qhd, format: qhd, verdict: "blocky" });
    expect(current(list, hd120).verdict).toBe("blocky");
  });

  it("calls a clean but small picture soft", () => {
    const small = { width: 854, height: 480, fps: 60 };
    const list = choices({ ...tight, suggestions: [{ format: small, bpp: 0.05, clean: true, suggested: true }] }, qhd, null);
    expect(list[0].verdict).toBe("soft");
  });

  it("keeps showing a format picked for another clip", () => {
    const list = choices(roomy, qhd, hd60);
    expect(list).toHaveLength(2);
    expect(current(list, hd60).format).toEqual(hd60);
  });

  it("treats a kept recording format as automatic when the clip has room", () => {
    const list = choices(roomy, qhd, qhd);
    expect(list).toHaveLength(1);
    expect(current(list, qhd)).toEqual(list[0]);
  });

  it("warns when there is nothing lower to go to", () => {
    expect(choices({ ...tight, suggestions: [] }, qhd, null)).toEqual([{ value: null, format: qhd, verdict: "blocky" }]);
  });
});
