// Which picture size a shrunk clip gets, and what else to offer. The engine makes the same automatic choice.

import type { Format, SizeAdvice } from "./api";

export type Verdict = "clean" | "soft" | "blocky";
export type Choice = {
  /** What to ask the engine for; null lets it choose. */
  value: Format | null;
  format: Format;
  verdict: Verdict;
};

export const sameFormat = (a: Format, b: Format) =>
  a.width === b.width && a.height === b.height && Math.round(a.fps) === Math.round(b.fps);

/** Small pictures have few details left, so a good bitrate alone doesn't make them look clean. */
function verdict(f: Format, clean: boolean, source: Format): Verdict {
  if (!clean) return "blocky";
  return Math.min(f.width, f.height) >= Math.min(720, source.width, source.height) ? "clean" : "soft";
}

/** Automatic first, then the recording's own format, then anything else worth offering. */
export function choices(advice: SizeAdvice | null, source: Format, chosen: Format | null): Choice[] {
  const auto = advice?.suggestions.find((s) => s.suggested);
  const others = advice?.suggestions.filter((s) => !s.suggested) ?? [];
  const own: Verdict = advice?.tooSmall ? "blocky" : "clean";
  const list: Choice[] = auto
    ? [
        { value: null, format: auto.format, verdict: verdict(auto.format, auto.clean, source) },
        { value: source, format: source, verdict: own },
      ]
    : [{ value: null, format: source, verdict: own }];
  for (const s of others) {
    if (!sameFormat(s.format, source)) {
      list.push({ value: s.format, format: s.format, verdict: verdict(s.format, s.clean, source) });
    }
  }
  // picked for another clip: it still applies to this one
  if (chosen && !list.some((c) => sameFormat(c.format, chosen))) {
    list.push({ value: chosen, format: chosen, verdict: verdict(chosen, !advice?.tooSmall, source) });
  }
  return list;
}

/** The choice in use. */
export function current(list: Choice[], chosen: Format | null): Choice {
  return (chosen && (list.find((c) => c.value && sameFormat(c.value, chosen)) ?? list.find((c) => sameFormat(c.format, chosen)))) || list[0];
}
