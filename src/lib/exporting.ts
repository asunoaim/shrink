// Export bookkeeping that doesn't touch the screen.

import type { ClipOutcome } from "./api";
import type { Section } from "./sections";

/** Keep the size target inside the slider's range, rounded the way the slider shows it. */
export function clampTarget(mb: number, min: number, max: number): number {
  const v = Math.min(max, Math.max(min, mb));
  if (v === min) return v;
  return v < 10 ? Math.floor(v * 10) / 10 : Math.floor(v);
}

/** Outcomes after "Try again": the retried clip numbers (1-based) get their new results. */
export function mergeRetry(previous: ClipOutcome[], retried: number[], results: ClipOutcome[]): ClipOutcome[] {
  const merged = [...previous];
  retried.forEach((n, i) => {
    if (results[i]) merged[n - 1] = results[i];
  });
  return merged;
}

type NumberedSection = Section & { number: number };

/** What "Try again" exports: unfinished clips that are still on the timeline, as they are now. */
export function retrySections(exported: NumberedSection[], outcomes: ClipOutcome[], current: Section[]): NumberedSection[] {
  // in time order like the engine's results, also when a clip was moved past another
  return exported
    .flatMap((s) => {
      const now = current.find((c) => c.id === s.id);
      return now && outcomes[s.number - 1]?.kind !== "done" ? [{ ...now, number: s.number }] : [];
    })
    .sort((a, b) => a.start - b.start);
}

export function doneOutputs(outcomes: ClipOutcome[]): string[] {
  return outcomes.flatMap((o) => (o.kind === "done" ? [o.output] : []));
}
