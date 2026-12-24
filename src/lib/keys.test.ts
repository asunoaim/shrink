import { describe, expect, it } from "vitest";
import { keyAction, type KeyContext } from "./keys";

const idle: KeyContext = { typing: false, buttonFocusedByKeyboard: false, exporting: false, shift: false };

describe("keyAction", () => {
  it("Q and E jump between highlights", () => {
    expect(keyAction("q", idle)).toEqual({ kind: "jump", dir: -1 });
    expect(keyAction("E", idle)).toEqual({ kind: "jump", dir: 1 });
  });
  it("never takes Tab", () => {
    expect(keyAction("Tab", idle)).toBeNull();
    expect(keyAction("Tab", { ...idle, shift: true })).toBeNull();
  });
  it("Space plays after a mouse click on a button", () => {
    expect(keyAction(" ", idle)).toEqual({ kind: "toggle" });
  });
  it("Space presses a button reached by keyboard", () => {
    expect(keyAction(" ", { ...idle, buttonFocusedByKeyboard: true })).toBeNull();
  });
  it("does nothing while typing", () => {
    for (const k of ["q", "e", "i", "o", " ", "Delete", "ArrowLeft"]) expect(keyAction(k, { ...idle, typing: true })).toBeNull();
  });
  it("arrows step a frame, with Shift a second", () => {
    expect(keyAction("ArrowRight", idle)).toEqual({ kind: "step", unit: "frame", dir: 1 });
    expect(keyAction("ArrowLeft", { ...idle, shift: true })).toEqual({ kind: "step", unit: "second", dir: -1 });
  });
  it("during export only playback and jumping work", () => {
    const ex = { ...idle, exporting: true };
    expect(keyAction("e", ex)).toEqual({ kind: "jump", dir: 1 });
    expect(keyAction(" ", ex)).toEqual({ kind: "toggle" });
    expect(keyAction("i", ex)).toBeNull();
    expect(keyAction("Delete", ex)).toBeNull();
  });
  it("zooms, also during export", () => {
    expect(keyAction("=", idle)).toEqual({ kind: "zoom", dir: 1 });
    expect(keyAction("-", { ...idle, exporting: true })).toEqual({ kind: "zoom", dir: -1 });
    expect(keyAction("0", idle)).toEqual({ kind: "zoom", dir: 0 });
    expect(keyAction("0", { ...idle, ctrl: true })).toBeNull();
  });
  it("marks, removes and clears", () => {
    expect(keyAction("i", idle)).toEqual({ kind: "markIn" });
    expect(keyAction("O", idle)).toEqual({ kind: "markOut" });
    expect(keyAction("Backspace", idle)).toEqual({ kind: "remove" });
    expect(keyAction("Escape", idle)).toEqual({ kind: "clear" });
  });
});

describe("editing shortcuts", () => {
  const ctrl = { ...idle, ctrl: true };
  it("supports both redo shortcuts and leaves plain Z and Y alone", () => {
    expect(keyAction("z", ctrl)?.kind).toBe("undo");
    expect(keyAction("Z", { ...ctrl, shift: true })?.kind).toBe("redo");
    expect(keyAction("y", ctrl)?.kind).toBe("redo");
    expect(keyAction("z", idle)).toBeNull();
    expect(keyAction("y", idle)).toBeNull();
  });
  it("leaves input history alone and locks edits during export", () => {
    for (const key of ["z", "y"]) {
      expect(keyAction(key, { ...ctrl, typing: true })).toBeNull();
      expect(keyAction(key, { ...ctrl, exporting: true })).toBeNull();
    }
  });
  it("allows L during playback and export", () => {
    expect(keyAction("l", idle)?.kind).toBe("loop");
    expect(keyAction("L", { ...idle, exporting: true })?.kind).toBe("loop");
    expect(keyAction("l", { ...idle, typing: true })).toBeNull();
    expect(keyAction("l", ctrl)).toBeNull();
  });
});
