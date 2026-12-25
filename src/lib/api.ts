// Typed access to the Rust engine (src-tauri/src/commands.rs). Field names mirror its serde output.

import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type Encoder = "nvenc" | "amf" | "qsv" | "x264";
export type AudioTrack = { index: number; channels: number; title: string | null };
export type Format = { width: number; height: number; fps: number };

export type ClipInfo = {
  path: string;
  formatName: string;
  containerExt: string;
  duration: number;
  sizeBytes: number;
  bitrate: number;
  width: number;
  height: number;
  fps: number;
  videoCodec: string;
  hdr: boolean;
  audioTracks: AudioTrack[];
  keyframes: number[];
};

export type ClipView = { info: ClipInfo; thumbs: string | null; thumbCount: number; encoder: Encoder | null };

export type Suggestion = { format: Format; bpp: number; clean: boolean; suggested: boolean };
export type SizeAdvice = {
  sliderMinBytes: number;
  sliderMaxBytes: number;
  tooSmall: boolean;
  suggestions: Suggestion[];
};

export type Mode = { kind: "original" } | { kind: "shrink"; targetBytes: number; format: Format | null };
export type ExportRequest = {
  sections: { start: number; end: number; number: number }[];
  mode: Mode;
  audioTracks: number[];
  outDir: string;
};

export type SaveTo = "ask" | "nextToOriginal" | "folder";
export type AudioDefault = "first" | "all" | "last";
export type Settings = {
  saveTo: SaveTo;
  folder: string | null;
  copyToClipboard: boolean;
  audio: AudioDefault;
  lastAudio: number[];
  startMode: "original" | "shrink";
  targetMb: number;
};

export type ClipOutcome =
  | { kind: "done"; output: string; sizeBytes: number }
  | { kind: "failed"; error: string; detail: string }
  | { kind: "cancelled" };

export type RunEvent =
  | { kind: "clipStarted"; clipNumber: number; clipCount: number }
  | { kind: "progress"; clipNumber: number; fraction: number }
  | { kind: "clipFinished"; clipNumber: number; outcome: ClipOutcome };

export type ExportDone = { outcomes: ClipOutcome[]; copiedToClipboard: boolean };

export const getSettings = () => invoke<Settings>("get_settings");
export const setSettings = (settings: Settings) => invoke<void>("set_settings", { settings });
export const folderExists = (path: string) => invoke<boolean>("folder_exists", { path });
export const cacheSize = () => invoke<number>("cache_size");
export const clearCache = () => invoke<number>("clear_cache");
export const clipKeyframes = (path: string) => invoke<number[]>("clip_keyframes", { path });
export const clipThumbs = (path: string) => invoke<string>("clip_thumbs", { path });

export const openClip = (path: string) => invoke<ClipView>("open_clip", { path });
export const sizeAdvice = (longest: number, targetBytes: number, hasAudio: boolean) =>
  invoke<SizeAdvice>("size_advice", { longest, targetBytes, hasAudio });
/** With `joined`, all sections become one file that counts as clip 1. */
export const startExport = (request: ExportRequest, copyToClipboard: boolean, joined: boolean) =>
  invoke<unknown[]>("start_export", { request, copyToClipboard, joined });
export const cancelExport = () => invoke<void>("cancel_export");
export const makeProxy = (forceTranscode?: boolean) => invoke<string>("make_proxy", { forceTranscode });
export const initialFile = () => invoke<string | null>("initial_file");
export const copyToClipboard = (paths: string[]) => invoke<void>("copy_to_clipboard", { paths });

export const onExportEvent = (f: (e: RunEvent) => void): Promise<UnlistenFn> =>
  listen<RunEvent>("export-event", (e) => f(e.payload));
export const onExportDone = (f: (e: ExportDone) => void): Promise<UnlistenFn> =>
  listen<ExportDone>("export-done", (e) => f(e.payload));
export type ProxyProgress = { path: string; fraction: number };
export const onProxyProgress = (f: (event: ProxyProgress) => void): Promise<UnlistenFn> =>
  listen<ProxyProgress>("proxy-progress", (e) => f(e.payload));
export const onEncoderReady = (f: (encoder: Encoder) => void): Promise<UnlistenFn> =>
  listen<Encoder>("encoder-ready", (e) => f(e.payload));

export const fileUrl = (path: string) => convertFileSrc(path);

/** "Replay 2026-09-26 00-28-31.mp4" from a full Windows path. */
export const fileName = (path: string) => path.split(/[\\/]/).pop() ?? path;

export type PreparedClip = { path: string; sizeBytes: number };
export const prepareClip = (path: string, request: ExportRequest) =>
  invoke<PreparedClip>("prepare_clip", { path, request });
export const onClipProgress = (f: (fraction: number) => void) =>
  listen<number>("clip-progress", (event) => f(event.payload));
export const waveformPart = (path: string, start: number, span: number) =>
  invoke<number[]>("waveform_part", { path, start, span });
export const waveform = (path: string) => invoke<number[]>("waveform", { path });
