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

/** At or above this many bits per pixel a picture counts as clean, like CLEAN_BPP in the engine. */
const CLEAN_BPP = 0.045;

/** 1080p and 720p at the recording's frame rate, for a tight size. */
function familiar(advice: SizeAdvice, source: Format): Choice[] {
  const known = advice.suggestions[0];
  if (!known) return [];
  const rate = (f: Format) => f.width * f.height * f.fps;
  const bits = known.bpp * rate(known.format);
  const short = Math.min(source.width, source.height);
  const side = (n: number, p: number) => (n === short ? p : Math.max(1, Math.round((n * p) / short / 2)) * 2);
  return [1080, 720]
    .filter((p) => p < short)
    .map((p) => {
      const format = { width: side(source.width, p), height: side(source.height, p), fps: source.fps };
      return { value: format, format, verdict: verdict(format, bits / rate(format) >= CLEAN_BPP, source) };
    });
}

/** The picture the engine picks by itself. */
export const automatic = (advice: SizeAdvice | null, source: Format): Format =>
  advice?.suggestions.find((s) => s.suggested)?.format ?? source;

/** Automatic first, then the recording's own format, then lower ones from large to small. */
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
  const lower: Choice[] = others.map((s) => ({
    value: s.format,
    format: s.format,
    verdict: verdict(s.format, s.clean, source),
  }));
  for (const c of auto && advice ? familiar(advice, source) : []) {
    if (!lower.some((l) => sameFormat(l.format, c.format))) lower.push(c);
  }
  list.push(
    ...lower
      .filter((c) => !sameFormat(c.format, source))
      .sort((a, b) => b.format.width * b.format.height * b.format.fps - a.format.width * a.format.height * a.format.fps),
  );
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
