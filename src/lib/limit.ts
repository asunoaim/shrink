// The size someone picks for a clip or for the whole video: a limit in MB, or the original quality.

import type { Format } from "./api";
import { mbToBytes } from "./format";
import { posToValue, valueToPos } from "./slider";

export type Limit = {
  mode: "original" | "shrink";
  /** Kept while the original quality is on, so the size is still there afterwards. */
  targetMb: number;
  /** null lets the engine choose the picture size for each file. */
  format: Format | null;
};

export const COMMON_SIZES = [10, 20, 50, 100];
export const MAX_MB = 1000;

/** The slider ends with Original, a little apart from the largest size. */
const TOP = 0.93;
const ORIGINAL_FROM = 0.965;
const LOWEST = 2;

export const showMb = (mb: number) => (mb < 10 && mb % 1 ? mb.toFixed(1) : Math.round(mb).toString());
export const limitLabel = (l: Pick<Limit, "mode" | "targetMb">) => (l.mode === "original" ? "Original" : `${showMb(l.targetMb)} MB`);

/** 100 MB is plenty, unless the clip is so long that it needs more room than that. */
export const sliderTop = (minMb: number) => Math.min(MAX_MB, Math.max(100, Math.ceil(minMb * 5)));

export const limitToPos = (l: Pick<Limit, "mode" | "targetMb">, top: number) =>
  l.mode === "original" ? 1 : valueToPos(l.targetMb, LOWEST, top) * TOP;

/** MB for a slider position, or null for Original. Lands on a common size when it is very close. */
export function posToMb(pos: number, top: number): number | null {
  if (pos > ORIGINAL_FROM) return null;
  const near = COMMON_SIZES.find((mb) => Math.abs(valueToPos(mb, LOWEST, top) * TOP - pos) < 0.018);
  const mb = near ?? posToValue(pos / TOP, LOWEST, top);
  return mb < 10 ? Math.round(mb * 2) / 2 : Math.round(mb);
}

/** One arrow key press on the slider. null is Original. */
export function stepMb(l: Pick<Limit, "mode" | "targetMb">, dir: 1 | -1, top: number): number | null {
  if (l.mode === "original") return dir > 0 ? null : top;
  if (dir > 0 && l.targetMb >= top) return null;
  const step = l.targetMb < 10 || (l.targetMb === 10 && dir < 0) ? 0.5 : 1;
  return Math.max(1, Math.round((l.targetMb + dir * step) / step) * step);
}

/** What someone typed: MB, null for Original, or undefined when it means nothing. */
export function parseSize(text: string): number | null | undefined {
  if (/^\s*o/i.test(text)) return null;
  const v = parseFloat(text.replace(",", "."));
  return v > 0 ? Math.min(MAX_MB, Math.max(1, v)) : undefined;
}

/** Roughly how big the file will be. The engine aims a little under the limit and never over the recording. */
export const estimate = (l: Limit, originalBytes: number) =>
  l.mode === "original" ? originalBytes : Math.min(mbToBytes(l.targetMb), originalBytes) * 0.96;
