// Which part of the recording the timeline shows. Pure functions, times in seconds.

export type View = { start: number; span: number };

/** Closest zoom: enough to place a mark on a single frame. */
const MIN_SPAN = 2;

export const fullView = (duration: number): View => ({ start: 0, span: duration });

export const isZoomed = (v: View, duration: number) => v.span < duration - 1e-6;

function place(start: number, span: number, duration: number): View {
  return { start: Math.min(Math.max(0, start), duration - span), span };
}

/** Zoom by `factor` (2 = twice as close) while the time under `anchor` stays where it is. */
export function zoomAt(v: View, factor: number, anchor: number, duration: number): View {
  const span = Math.min(duration, Math.max(Math.min(MIN_SPAN, duration), v.span / factor));
  const at = Math.min(v.start + v.span, Math.max(v.start, anchor));
  return place(at - ((at - v.start) / v.span) * span, span, duration);
}

export const pan = (v: View, seconds: number, duration: number) => place(v.start + seconds, v.span, duration);

export const inView = (v: View, t: number) => t >= v.start - 1e-6 && t <= v.start + v.span + 1e-6;

/** Turn the page when `t` has left the view, keeping a little of what came before. */
export function follow(v: View, t: number, duration: number): View {
  return inView(v, t) ? v : place(t - v.span * 0.1, v.span, duration);
}

/** Ruler labels inside the view, at most about ten. */
export function tickTimes(v: View): number[] {
  const steps = [0.2, 0.5, 1, 2, 5, 10, 15, 30, 60, 120, 300, 600];
  const step = steps.find((s) => v.span / s <= 10) ?? 1200;
  const out: number[] = [];
  for (let i = Math.max(0, Math.ceil(v.start / step - 1e-6)); i * step <= v.start + v.span + 1e-6; i++) out.push(i * step);
  return out;
}
