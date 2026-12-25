import { describe, expect, it } from "vitest";
import { bytesToMb, fmtExact, fmtMb, fmtTime, mbToBytes, fmtClock, fmtFormat, fmtLeft, fmtLength } from "./format";

describe("fmtTime", () => {
  it("shows minutes, seconds and tenths", () => {
    expect(fmtTime(36.44)).toBe("0:36.4");
    expect(fmtTime(70)).toBe("1:10.0");
    expect(fmtTime(3725.25)).toBe("62:05.3");
  });
  it("never shows negative time", () => {
    expect(fmtTime(-1)).toBe("0:00.0");
  });
});

describe("sizes", () => {
  it("1 MB is 1024 x 1024 bytes, like Explorer and Discord", () => {
    expect(mbToBytes(25)).toBe(26214400);
    expect(bytesToMb(26214400)).toBe(25);
  });
  it("formats with one decimal under 100 MB", () => {
    expect(fmtMb(mbToBytes(24.14))).toBe("24.1 MB");
    expect(fmtMb(mbToBytes(243))).toBe("243 MB");
    expect(fmtMb(mbToBytes(31948))).toBe("31.2 GB");
  });
});

describe("fmtExact", () => {
  it("changes with every frame at 120 fps", () => {
    const seen = new Set(Array.from({ length: 240 }, (_, i) => fmtExact(i / 120)));
    expect(seen.size).toBe(240);
    expect(fmtExact(61.0333)).toBe("1:01.033");
    expect(fmtExact(59.9999)).toBe("1:00.000");
  });
});

describe("fmtFormat", () => {
  it("always writes fps", () => {
    expect(fmtFormat({ width: 1920, height: 1080, fps: 119.88 })).toBe("1080p, 120 fps");
    expect(fmtFormat({ width: 1280, height: 720, fps: 60 })).toBe("720p, 60 fps");
    expect(fmtFormat({ width: 720, height: 1280, fps: 60 })).toBe("720p, 60 fps");
  });
});

describe("fmtClock", () => {
  it("drops tenths on whole seconds", () => {
    expect(fmtClock(40)).toBe("0:40");
    expect(fmtClock(40.02)).toBe("0:40");
    expect(fmtClock(125)).toBe("2:05");
  });
  it("keeps tenths otherwise", () => {
    expect(fmtClock(39.5)).toBe("0:39.5");
  });
});

describe("lengths", () => {
  it("switches to minutes at one minute", () => {
    expect(fmtLength(11.84)).toBe("11.8 s");
    expect(fmtLength(59.94)).toBe("59.9 s");
    expect(fmtLength(59.96)).toBe("1:00");
    expect(fmtLength(134.6)).toBe("2:15");
  });
  it("counts down without reaching zero", () => {
    expect(fmtLeft(0.2)).toBe("1 s left");
    expect(fmtLeft(6.3)).toBe("7 s left");
    expect(fmtLeft(125)).toBe("2:05 left");
  });
});
