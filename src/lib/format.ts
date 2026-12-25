// Display helpers. Sizes use 1 MB = 1024 × 1024 bytes, like Explorer and Discord.

const MIB = 1024 * 1024;

export const mbToBytes = (mb: number) => Math.round(mb * MIB);
export const bytesToMb = (bytes: number) => bytes / MIB;

export function fmtMb(bytes: number): string {
  const mb = bytesToMb(bytes);
  if (mb >= 1000) return `${(mb / 1024).toFixed(1)} GB`;
  return mb >= 100 ? `${Math.round(mb)} MB` : `${mb.toFixed(1)} MB`;
}

/** m:ss.t */
export function fmtTime(sec: number): string {
  const tenths = Math.round(Math.max(0, sec) * 10);
  const m = Math.floor(tenths / 600);
  const s = (tenths % 600) / 10;
  return `${m}:${s.toFixed(1).padStart(4, "0")}`;
}

/** m:ss.mmm, fine enough to see a single frame step. */
export function fmtExact(sec: number): string {
  const ms = Math.round(Math.max(0, sec) * 1000);
  return `${Math.floor(ms / 60000)}:${((ms % 60000) / 1000).toFixed(3).padStart(6, "0")}`;
}

/** "1080p, 120 fps", the one way a format is written anywhere. A vertical 1080 × 1920 is 1080p too. */
export const fmtFormat = (f: { width: number; height: number; fps: number }) =>
  `${Math.min(f.width, f.height)}p, ${Math.round(f.fps)} fps`;

/** m:ss, with tenths only when the time isn't a whole second. */
export function fmtClock(sec: number): string {
  const tenths = Math.round(Math.max(0, sec) * 10);
  const whole = tenths % 10 === 0;
  const m = Math.floor(tenths / 600);
  const s = (tenths % 600) / 10;
  return `${m}:${whole ? String(Math.round(s)).padStart(2, "0") : s.toFixed(1).padStart(4, "0")}`;
}

/** How long something is: "11.8 s", or m:ss from a minute on. */
export const fmtLength = (sec: number) => (sec < 59.95 ? `${sec.toFixed(1)} s` : fmtClock(Math.round(sec)));

/** Time to go, for progress: "7 s left" or "2:05 left". */
export function fmtLeft(sec: number): string {
  const s = Math.max(1, Math.ceil(sec));
  return s < 60 ? `${s} s left` : `${fmtClock(s)} left`;
}
