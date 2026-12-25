<script lang="ts">
  import PatchNotes from "$lib/components/PatchNotes.svelte";
  import { onMount, tick, untrack } from "svelte";
  import { open } from "@tauri-apps/plugin-dialog";
  import { revealItemInDir } from "@tauri-apps/plugin-opener";
  import { getCurrentWebview } from "@tauri-apps/api/webview";
  import {
    cancelExport,
    waveform,
    prepareClip,
    onClipProgress,
    clipKeyframes,
    clipThumbs,
    copyToClipboard,
    fileName,
    fileUrl,
    folderExists,
    getSettings,
    initialFile,
    makeProxy,
    onEncoderReady,
    onExportDone,
    onExportEvent,
    onProxyProgress,
    openClip,
    setSettings,
    sizeAdvice,
    startExport,
    type ClipOutcome,
    type ClipView,
    type Encoder,
    type Format,
    type PreparedClip,
    type Settings,
    type SizeAdvice,
  } from "$lib/api";
  import { bytesToMb, fmtExact, fmtFormat, fmtLength, fmtTime, fmtMb, mbToBytes } from "$lib/format";
  import { doneOutputs, mergeRetry, retrySections } from "$lib/exporting";
  import { estimate, showMb, type Limit } from "$lib/limit";
  import { automatic, choices, current, sameFormat } from "$lib/resolution";
  import { keyAction } from "$lib/keys";
  import { live, say } from "$lib/announce.svelte";
  import { DEFAULT_SETTINGS, initialTracks, migrateTargetMb, resolveOutDir } from "$lib/settings";
  import { record, restore, type History } from "$lib/history";
  import { actualStart } from "$lib/slider";
  import { editsKey, type Edits } from "$lib/kept-edits";
  import type { MarkState } from "$lib/sections";
  import { longest, markIn, markOut, neighbour, numbered, removeSection, type Section } from "$lib/sections";
  import Player from "$lib/components/Player.svelte";
  import Timeline from "$lib/components/Timeline.svelte";
  import Sidebar, { type Item, type Note, type Phase, type Row, type SaveState } from "$lib/components/Sidebar.svelte";
  import SettingsPage from "$lib/components/SettingsPage.svelte";
  import UpdateNotice from "$lib/components/UpdateNotice.svelte";

  const VIDEO_EXT = ["mp4", "mkv", "mov", "m4v", "webm", "avi", "ts", "flv"];
  const PROXY_CONTAINERS = new Set(["mkv", "flv", "ts", "avi"]);

  let settings: Settings = $state({ ...DEFAULT_SETTINGS });
  let screen: "editor" | "settings" = $state("editor");

  function updateSettings(s: Settings) {
    settings = s;
    setSettings(s).catch((e) => (error = `Couldn't save settings: ${e}`));
  }

  /** For "Same as last time". A recording without sound says nothing about what someone wants to keep. */
  function rememberAudio() {
    if (!info?.audioTracks.length || String(settings.lastAudio) === String(selectedTracks)) return;
    updateSettings({ ...settings, lastAudio: selectedTracks });
  }

  function openSettings() {
    if (phase === "exporting" || job) return;
    player?.pause();
    screen = "settings";
  }

  let gearButton: HTMLButtonElement | undefined = $state();

  async function closeSettings() {
    // a size typed but not yet committed saves on blur ("change"), before the page goes
    (document.activeElement as HTMLElement | null)?.blur();
    screen = "editor";
    await tick();
    // how focus arrived stays as before settings opened: a clicked gear keeps Space on play
    gearButton?.focus();
  }

  // clip
  let view = $state<ClipView | null>(null);
  let detectedEncoder = $state<Encoder | null>(null);
  let src = $state("");
  let loading = $state(false);
  let error = $state("");
  let dragOver = $state(false);
  let proxyProgress: number | null = $state(null);
  let proxyStage: "none" | "auto" | "transcode" = "none";
  let proxyTicket = 0;
  let keyframesReady = $state(false);
  let peaks = $state<number[]>([]);
  let useWave = $state(true);
  let timeline: Timeline | undefined = $state();
  let zoomed = $state(false);
  let waveReady = $state(false);
  let loadingName = $state("");

  // playback + sections
  let player: Player | undefined = $state();
  let currentTime = $state(0);
  let paused = $state(true);
  let sections: Section[] = $state.raw([]);
  let selected: number | null = $state(null);
  let pendingIn: number | null = $state(null);

  let history: History = $state.raw({ undo: [], redo: [] });
  let gesture: MarkState | null = $state.raw(null);
  let looping = $state(false);

  // Highlights of recordings opened earlier in this session.
  const keptEdits = new Map<string, Edits>();
  let previous = $state.raw<{ path: string; count: number } | null>(null);

  function snapshot(): MarkState {
    return { sections, selected, pendingIn };
  }

  function finishGesture() {
    if (gesture) history = record(history, gesture, snapshot());
    gesture = null;
  }

  function changeHistory(direction: "undo" | "redo") {
    if (gesture || phase === "exporting") return;
    const result = restore(history, direction);
    if (!result) return;
    history = result.history;
    ({ sections, selected, pendingIn } = result.state);
  }

  // What to make: separate clips, or one video of all of them. Each side has its own size and picture.
  let wantsVideo = $state(false);
  const joined = $derived(wantsVideo && sections.length > 1);
  let clipLimit: Limit = $state.raw({ mode: "original", targetMb: DEFAULT_SETTINGS.targetMb, format: null });
  let videoLimit: Limit | null = $state.raw(null); // null: not chosen yet, starts like the clips
  const limit = $derived(joined ? (videoLimit ?? clipLimit) : clipLimit);
  let selectedTracks: number[] = $state([]);
  /** For the longest clip, or for the whole video. */
  let advice: SizeAdvice | null = $state(null);
  /** For the selected clip, or the same as `advice`. */
  let clipAdvice: SizeAdvice | null = $state(null);
  /** For the shortest clip, or the same as `advice`. */
  let shortAdvice: SizeAdvice | null = $state(null);
  let adviceTicket = 0;

  function setLimit(patch: Partial<Limit>) {
    if (joined) videoLimit = { ...limit, ...patch };
    else clipLimit = { ...limit, ...patch };
  }

  /** null is the original quality. A new size gets an automatic picture again. */
  const setSize = (mb: number | null) =>
    setLimit(mb === null ? { mode: "original", format: null } : { mode: "shrink", targetMb: mb, format: null });

  function join(on: boolean) {
    if (on && !videoLimit) videoLimit = { ...clipLimit, format: null };
    wantsVideo = on;
    comparingKey = "";
  }

  // export run
  let phase: Phase = $state("idle");
  let progress = $state.raw<{ completed: number; count: number; fraction: number; eta: number | null; preparing: boolean } | null>(null);
  let outcomes: ClipOutcome[] = $state([]);
  let copiedToClipboard = $state(false);
  let lastRun = $state.raw<{ sections: (Section & { number: number })[]; outDir: string; joined: boolean } | null>(null);
  let runNumbers: number[] = $state.raw([]); // clip numbers in the current run, in order
  let fractions: Record<number, number> = $state.raw({}); // how far each started clip is
  let fresh: Record<number, ClipOutcome> = $state.raw({}); // clips this run has finished
  let retrying = false;
  let picking = $state(false); // folder dialog open: a second Save click must not start another run
  let startedAt = 0;
  let installingUpdate = $state(false); // the app is about to close, so nothing new may start
  const info = $derived(view?.info ?? null);
  const source: Format = $derived(
    info ? { width: info.width, height: info.height, fps: info.fps } : { width: 0, height: 0, fps: 0 },
  );

  const orderedCuts = $derived(numbered(sections));
  const active = $derived(
    orderedCuts.find((c) => c.id === selected) ?? (orderedCuts.length === 1 ? orderedCuts[0] : undefined),
  );
  $effect(() => {
    if (!active) looping = false;
  });

  function toggleLoop() {
    if (!active) return;
    looping = !looping;
    if (looping) {
      player?.seek(active.start);
      if (paused) player?.toggle();
    }
  }

  let job = $state<"copy" | "compare" | null>(null);
  let jobKey = $state("");
  let fraction = $state(0);
  let preparedMap = $state<Record<string, PreparedClip>>({});
  let copiedKey = $state("");
  let comparingKey = $state("");
  let revision = 0;
  let shortcuts: HTMLDialogElement;
  type Cut = Section & { number: number };
  /** Everything that makes one finished file different from another. */
  const keyOf = (cut: Cut, how: Limit = clipLimit) =>
    info ? JSON.stringify([info.path, cut.number, cut.start, cut.end, how, selectedTracks]) : "";
  const videoKey = $derived(info && joined ? JSON.stringify([info.path, orderedCuts, limit, selectedTracks]) : "");
  const activeCutKey = $derived(active ? keyOf(active) : "");
  /** The file on screen: the selected clip, or the whole video. */
  const shownKey = $derived(joined ? videoKey : activeCutKey);
  const canTakeOver = $derived(job === "compare" && !!shownKey && jobKey === shownKey);
  const comparing = $derived(!!shownKey && comparingKey === shownKey);
  const canCompare = $derived(limit.mode === "shrink" && !!active);

  /** The recording's own share of these seconds. */
  const share = (seconds: number) => (info ? (info.sizeBytes * seconds) / info.duration : 0);
  const lead = (cut: Section) => (info && keyframesReady ? cut.start - actualStart(info.keyframes, cut.start) : 0);
  const totalSeconds = $derived(orderedCuts.reduce((sum, c) => sum + c.end - c.start, 0));

  const picture = $derived.by(() => {
    const tight = clipAdvice ?? advice;
    const formats = choices(tight, source, limit.format);
    const used = current(formats, limit.format);
    const tooSmall = limit.mode === "shrink" && !!advice && mbToBytes(limit.targetMb) < advice.sliderMinBytes;
    const roomy = !!tight && mbToBytes(limit.targetMb) >= tight.sliderMaxBytes;
    const varies =
      limit.mode === "shrink" && !limit.format && !tooSmall && !sameFormat(automatic(advice, source), automatic(shortAdvice, source));
    return { formats, used, tooSmall, roomy, varies, blocky: limit.mode === "shrink" && !tooSmall && used.verdict === "blocky" };
  });

  function describe(key: string, seconds: number, extra: number, startsEarly: string): Pick<Item, "size" | "notes" | "copy"> {
    const ready = preparedMap[key];
    const copied = !!key && copiedKey === key;
    const original = limit.mode === "original";
    const full = share(seconds + (original ? extra : 0));
    const bytes = ready?.sizeBytes ?? estimate(limit, full);
    const notes: Note[] = [];
    if (copied) {
      const less = bytesToMb(share(seconds) - bytes);
      notes.push({ text: `${original ? "Full size" : less >= 0.05 ? `${less.toFixed(1)} MB lighter` : "Copied"}. Ctrl+V to paste.` });
    } else if (original && bytesToMb(bytes) > 20) notes.push({ text: "Too big for a 20 MB chat." });
    if (picture.blocky) notes.push({ text: "Fast movement may look blocky.", warn: true });
    if (original && startsEarly) notes.push({ text: startsEarly });
    return {
      size: `${ready ? "" : "~"}${fmtMb(bytes)}`,
      notes,
      copy: job === "copy" && jobKey === key ? "busy" : copied ? "copied" : "idle",
    };
  }

  /** What saving did to clip `number` of the last run. The joined video counts as clip 1. */
  function saveState(number: number): SaveState | null {
    if (phase === "exporting" && runNumbers.includes(number) && !fresh[number]) {
      return number in fractions ? { kind: "running", fraction: fractions[number] } : { kind: "waiting" };
    }
    const o = phase === "idle" ? undefined : (fresh[number] ?? outcomes[number - 1]);
    if (!o) return null;
    if (o.kind === "done") return { kind: "done", size: fmtMb(o.sizeBytes) };
    return o.kind === "failed" ? { kind: "failed", error: o.error, detail: o.detail } : { kind: "cancelled" };
  }

  const rows: Row[] = $derived(
    orderedCuts.map((cut) => {
      const early = lead(cut);
      const ran = !joined && !lastRun?.joined ? lastRun?.sections.find((s) => s.id === cut.id) : undefined;
      const finished = ran ? saveState(ran.number) : null;
      return {
        id: cut.id,
        number: cut.number,
        start: cut.start,
        end: cut.end,
        ...describe(joined ? "" : keyOf(cut), cut.end - cut.start, early, early > 0.05 ? `Starts ${early.toFixed(1)} s before your mark.` : ""),
        save: finished,
      };
    }),
  );
  const video: Item = $derived.by(() => {
    const extra = orderedCuts.reduce((sum, c) => sum + lead(c), 0);
    const early = orderedCuts.some((c) => lead(c) > 0.05);
    return {
      ...describe(videoKey, totalSeconds, extra, early ? "Some clips start a little before your mark." : ""),
      save: lastRun?.joined ? saveState(1) : null,
    };
  });

  /** Clips that still need saving. One that was deleted meanwhile no longer counts. */
  const unsaved = $derived.by(() => {
    const left = { failed: 0, cancelled: 0 };
    outcomes.forEach((o, i) => {
      if (o.kind === "done") return;
      if (!lastRun?.joined && !sections.some((c) => c.id === lastRun?.sections[i]?.id)) return;
      left[o.kind]++;
    });
    return left;
  });
  const result = $derived.by(() => {
    const saved = outcomes.filter((o) => o.kind === "done").length;
    if (!saved) return "";
    const what = lastRun?.joined ? "Video saved." : saved === 1 ? "1 file saved." : `${saved} files saved.`;
    return what + (copiedToClipboard ? " Ctrl+V to paste." : "");
  });

  // The next change starts afresh, unless something still has to be saved again.
  let savedEdit = "";
  const edit = $derived(JSON.stringify([sections, clipLimit, videoLimit, wantsVideo, selectedTracks]));
  $effect(() => {
    if (phase !== "done" || edit === savedEdit) return;
    untrack(() => {
      const otherSide = lastRun?.joined !== joined;
      if (otherSide || !(unsaved.failed + unsaved.cancelled)) phase = "idle";
    });
  });

  // Playback and seeking do not change the prepared file; switching clips preserves prior cache entries.
  $effect(() => {
    const key = shownKey;
    untrack(() => {
      if (comparingKey && comparingKey !== key) comparingKey = "";
      if (job && jobKey && jobKey !== key) {
        jobKey = "";
        revision++;
        void cancelExport().catch(() => {});
      }
    });
  });

  function stopPrepare() {
    jobKey = "";
    revision++;
    comparingKey = "";
    if (job) void cancelExport().catch(() => {});
  }

  function resetPreparedState() {
    revision++;
    preparedMap = {};
    copiedKey = "";
    comparingKey = "";
    jobKey = "";
    if (job) void cancelExport().catch(() => {});
  }

  async function prepare(action: "copy" | "compare") {
    // Copy takes over the same file and progress without opening the preview.
    if (action === "copy" && canTakeOver) {
      job = "copy";
      return;
    }
    if (action === "compare" && comparing) {
      comparingKey = "";
      return;
    }
    if (!info || loading || job || picking || installingUpdate || phase === "exporting") return;
    const cuts = joined ? orderedCuts : active ? [active] : [];
    if (!cuts.length || (action === "compare" && !active)) return;
    const key = shownKey;
    const version = revision;
    error = "";
    job = action;
    jobKey = key;
    fraction = 0;
    try {
      const file =
        preparedMap[key] ||
        (await prepareClip(info.path, {
          sections: cuts.map(({ start, end, number }) => ({ start, end, number })),
          mode: engineMode(),
          audioTracks: selectedTracks,
          outDir: "",
        }));
      if (revision !== version || shownKey !== key) return;
      preparedMap = { ...preparedMap, [key]: file };
      if (job !== "compare") {
        await copyToClipboard([file.path]);
        if (revision === version && shownKey === key) {
          copiedKey = key;
          rememberAudio();
          say(joined ? `Copied ${cuts.length} clips as one video.` : `Copied clip ${cuts[0].number}.`);
        }
      } else if (active) {
        player?.pause();
        player?.seek(currentTime >= active.start && currentTime < active.end ? currentTime : active.start);
        comparingKey = key;
      }
    } catch (e) {
      if (revision === version && String(e) !== "Cancelled.") {
        const next = { ...preparedMap };
        delete next[key];
        preparedMap = next;
        if (copiedKey === key) copiedKey = "";
        error = String(e);
      }
    } finally {
      job = null;
      jobKey = "";
    }
  }

  const engineMode = () =>
    limit.mode === "original"
      ? ({ kind: "original" } as const)
      : ({ kind: "shrink", targetBytes: mbToBytes(limit.targetMb), format: limit.format } as const);

  async function copyRow(row: Row | null) {
    if (row && row.id !== active?.id) {
      if (job) return;
      selected = row.id;
      await tick();
    }
    await prepare("copy");
  }

  /** The finished file next to the recording, for the clip under the divider. */
  const comparison = $derived.by(() => {
    const file = preparedMap[shownKey];
    if (!comparing || !file || !active) return null;
    const before = joined ? orderedCuts.filter((c) => c.number < active.number) : [];
    return {
      src: fileUrl(file.path),
      start: active.start,
      end: active.end,
      offset: before.reduce((sum, c) => sum + c.end - c.start, 0),
      before: `Original, ${fmtMb(share(joined ? totalSeconds : active.end - active.start))}`,
      after: `Shrunk, ${fmtMb(file.sizeBytes)}`,
    };
  });

  /** Keyboard focus follows when it is already on a clip in the timeline. */
  async function pick(cut: { id: number; start: number }) {
    const following = !!document.activeElement?.closest("[data-highlight]");
    selected = cut.id;
    player?.seek(cut.start);
    say(`Clip ${orderedCuts.find((c) => c.id === cut.id)?.number} selected.`);
    if (!following) return;
    await tick();
    document.querySelector<HTMLElement>(`[data-highlight="${cut.id}"]`)?.focus({ preventScroll: true });
  }

  function jump(dir: 1 | -1) {
    const next = neighbour(sections, selected, dir);
    if (next) pick(next);
  }

  async function remove(id: number | undefined) {
    if (id === undefined) return;
    const focused = !!document.activeElement?.closest("[data-highlight]");
    const before = snapshot();
    const number = orderedCuts.find((c) => c.id === id)?.number;
    const after = neighbour(sections, id, 1);
    sections = removeSection(sections, id);
    if (selected === id) selected = null;
    looping = false;
    history = record(history, before, snapshot());
    say(`Clip ${number} removed.`);
    if (!focused) return;
    await tick();
    const next = document.querySelector<HTMLElement>(`[data-highlight="${after?.id}"]`);
    (next ?? document.querySelector<HTMLElement>('[aria-label="Playhead"]'))?.focus({ preventScroll: true });
  }

  /** A short message that goes away by itself. */
  let hint = $state("");
  let hintTimer: ReturnType<typeof setTimeout> | undefined;
  function tooShort() {
    hint = "Too short. A clip needs at least 0.1 s.";
    say(hint);
    clearTimeout(hintTimer);
    hintTimer = setTimeout(() => (hint = ""), 5000);
  }
  function mark(edge: "in" | "out") {
    if (!info || phase === "exporting") return;
    if (gesture) return;
    const before = snapshot();
    const apply = edge === "in" ? markIn : markOut;
    const next = apply(before, currentTime, info.duration);
    if (next === before) return tooShort();
    ({ sections, pendingIn, selected } = next);
    history = record(history, before, snapshot());
    hint = "";
    const at = fmtTime(currentTime);
    const added = sections.length > before.sections.length ? sections[sections.length - 1] : null;
    if (added) say(`Clip added, ${fmtTime(added.start)} to ${fmtTime(added.end)}.`);
    else if (selected === null) say(`Start marked at ${at}. Press O to set the end.`);
    else say(`Clip ${edge === "in" ? "starts" : "ends"} at ${at}.`);
  }

  // size advice for the longest, selected and shortest clip, or for all of them joined (rAF-coalesced during drags)
  $effect(() => {
    const len = joined ? totalSeconds : longest(sections);
    const hasAudio = selectedTracks.length > 0;
    const bytes = mbToBytes(limit.targetMb);
    const ticket = ++adviceTicket;
    if (!info || len <= 0) {
      advice = clipAdvice = shortAdvice = null;
      return;
    }
    const own = active && !joined ? active.end - active.start : len;
    const least = joined ? len : Math.min(...sections.map((s) => s.end - s.start));
    const raf = requestAnimationFrame(async () => {
      if (ticket !== adviceTicket) return;
      const ask = (seconds: number) => sizeAdvice(seconds, bytes, hasAudio).catch(() => null);
      const first = ask(len);
      const answers = await Promise.all([first, own === len ? first : ask(own), least === len ? first : ask(least)]);
      if (ticket === adviceTicket) [advice, clipAdvice, shortAdvice] = answers;
    });
    return () => cancelAnimationFrame(raf);
  });

  /** Put the open recording's clips aside and return the ones kept for `next`. */
  function keepEdits(next: ClipView): Edits | undefined {
    if (view) {
      const key = editsKey(view.info);
      if (sections.length || history.undo.length) keptEdits.set(key, { sections, selected, history });
      else keptEdits.delete(key);
      if (key !== editsKey(next.info)) {
        previous = sections.length ? { path: view.info.path, count: sections.length } : null;
      }
    }
    return keptEdits.get(editsKey(next.info));
  }

  async function openPath(path: string) {
    if (phase === "exporting" || job || loading || picking || installingUpdate) return;
    loading = true;
    loadingName = fileName(path);
    error = "";
    try {
      const v = await openClip(path);
      finishGesture();
      const kept = keepEdits(v);
      resetPreparedState();
      proxyTicket++;
      proxyStage = "none";
      proxyProgress = null;
      player?.pause();
      player?.seek(0);
      view = v;
      const needsProactiveProxy = PROXY_CONTAINERS.has(v.info.containerExt.toLowerCase());
      src = needsProactiveProxy ? "" : fileUrl(v.info.path);
      advice = clipAdvice = shortAdvice = null;
      history = kept?.history ?? { undo: [], redo: [] };
      looping = false;
      sections = kept?.sections ?? [];
      selected = kept?.selected ?? null;
      pendingIn = null;
      lastRun = null;
      outcomes = [];
      wantsVideo = false;
      videoLimit = null;
      clipLimit = { mode: settings.startMode, targetMb: settings.targetMb, format: null };
      selectedTracks = initialTracks(settings.audio, settings.lastAudio, v.info.audioTracks.length);
      currentTime = 0;
      paused = true;
      phase = "idle";
      keyframesReady = false;
      screen = "editor"; // dropped or opened while the settings page was up
      const opened = v.info.path;
      // background prep arrives later; drop results if another clip was opened meanwhile
      peaks = [];
      const loadThumbs = () => {
        if (!v.thumbs && view?.info.path === opened) {
          clipThumbs(opened)
            .then((t) => {
              if (view?.info.path === opened) view = { ...view, thumbs: t };
            })
            .catch(() => {});
        }
      };
      if (v.info.audioTracks.length) {
        waveform(opened)
          .then((values) => {
            if (view?.info.path === opened && values?.some(Boolean)) peaks = values;
          })
          .catch(() => {})
          .finally(() => {
            if (useWave) loadThumbs();
          });
        if (!useWave) loadThumbs();
      } else {
        loadThumbs();
      }
      clipKeyframes(opened)
        .then((k) => {
          if (view?.info.path !== opened) return;
          view = { ...view, info: { ...view.info, keyframes: k } };
          keyframesReady = true;
        })
        .catch(() => {});
      if (needsProactiveProxy) {
        void startProxy(opened, false);
      }
    } catch (e) {
      error = String(e);
    } finally {
      loading = false;
    }
  }

  async function pickFile() {
    const f = await open({ multiple: false, directory: false, filters: [{ name: "Videos", extensions: VIDEO_EXT }] });
    if (typeof f === "string") openPath(f);
  }

  async function startProxy(opened: string, forceTranscode: boolean) {
    if (proxyProgress !== null) return;
    const ticket = ++proxyTicket;
    proxyStage = forceTranscode ? "transcode" : "auto";
    proxyProgress = 0;
    try {
      const proxyPath = await makeProxy(forceTranscode);
      if (ticket === proxyTicket && view?.info.path === opened) {
        src = fileUrl(proxyPath);
      }
    } catch (e) {
      if (ticket === proxyTicket && view?.info.path === opened && String(e) !== "Cancelled.") {
        error = `Can't preview this clip: ${e}`;
      }
    } finally {
      if (ticket === proxyTicket && view?.info.path === opened) {
        proxyProgress = null;
      }
    }
  }

  // the built-in player can't decode this file: remux or transcode a playable copy
  async function onPlayerError() {
    if (!view || !src || proxyProgress !== null) return;
    const opened = view.info.path;
    if (proxyStage === "none") {
      await startProxy(opened, false);
    } else if (proxyStage === "auto") {
      // A fast remux was rejected by WebView2; fall back once to a transcoded H.264 proxy.
      await startProxy(opened, true);
    } else {
      error = "Can't preview this clip in the built-in player.";
    }
  }

  async function save(ordered: Cut[], outDir?: string) {
    if (!info || ordered.length === 0 || job || loading || picking || installingUpdate || phase === "exporting") return;
    let dir = outDir;
    if (!dir) {
      // set before the first await, so a second Export click meanwhile is ignored
      picking = true;
      try {
        // an unreachable folder counts as missing: ask instead
        const hasFolder =
          settings.saveTo === "folder" && !!settings.folder && (await folderExists(settings.folder).catch(() => false));
        const target = resolveOutDir(settings, info.path, hasFolder);
        if (target.kind === "dir") {
          dir = target.dir;
        } else {
          const picked = await open({ directory: true, title: target.title });
          if (typeof picked !== "string") return;
          dir = picked;
        }
      } finally {
        picking = false;
      }
    }
    if (settings.copyToClipboard) copiedKey = "";
    comparingKey = "";
    retrying = outDir !== undefined;
    if (!retrying) {
      lastRun = { sections: ordered, outDir: dir, joined };
      outcomes = [];
      rememberAudio();
    }
    runNumbers = joined ? [1] : ordered.map((s) => s.number);
    fractions = {};
    fresh = {};
    progress = { completed: 0, count: runNumbers.length, fraction: 0, eta: null, preparing: true };
    startedAt = performance.now();
    phase = "exporting";
    try {
      await startExport(
        {
          sections: ordered.map((s) => ({ start: s.start, end: s.end, number: s.number })),
          mode: engineMode(),
          audioTracks: selectedTracks,
          outDir: dir,
        },
        settings.copyToClipboard,
        joined,
      );
    } catch (e) {
      // Cancel pressed while it was still preparing: nothing ran, nothing failed
      if (String(e) === "Cancelled.") {
        finish(retrying ? outcomes : []);
        return;
      }
      const err: ClipOutcome = { kind: "failed", error: String(e), detail: "" };
      const failed = runNumbers.map(() => err);
      copiedToClipboard = false;
      finish(retrying ? mergeRetry(outcomes, runNumbers, failed) : failed);
    }
  }

  function finish(all: ClipOutcome[]) {
    outcomes = all;
    fresh = {};
    savedEdit = edit;
    progress = null;
    phase = all.every((o) => o.kind === "cancelled") ? "idle" : "done";
    if (phase === "idle") return say("Saving cancelled.");
    const problem = all.find((o) => o.kind === "failed");
    const missing = unsaved.failed ? ` ${unsaved.failed} not saved.` : "";
    say(`${result || "Nothing was saved."}${missing}${problem?.kind === "failed" ? ` ${problem.error}` : ""}`);
  }

  /** "Try again": the clips keep their numbers and folder. Without a row, everything that is left. */
  function retry(row: Row | null) {
    if (!lastRun) return;
    if (lastRun.joined) return save(orderedCuts, lastRun.outDir);
    const left = retrySections(lastRun.sections, outcomes, sections);
    save(row ? left.filter((s) => s.id === row.id) : left, lastRun.outDir);
  }

  function reveal() {
    const first = outcomes.find((o) => o.kind === "done");
    if (first && first.kind === "done") revealItemInDir(first.output);
  }

  function step(seconds: number) {
    player?.seek(currentTime + seconds);
  }

  // How focus last moved. WebView2 marks a mouse-focused button :focus-visible
  // on the first key press, so we track it ourselves: a click means Space
  // should still play, a Tab means Space should press the focused button.
  let focusByPointer = false;

  function onKey(e: KeyboardEvent) {
    if (document.querySelector("dialog[open], :popover-open")) return;
    if (screen === "settings") {
      if (e.key === "Escape") closeSettings();
      return;
    }
    const target = e.target as HTMLElement;
    if (!info || screen !== "editor") return;
    if (e.altKey || e.metaKey || gesture) return;
    const onHighlight = target.closest<HTMLElement>("[data-highlight]");
    if (onHighlight && e.key === " " && !focusByPointer) {
      e.preventDefault();
      onHighlight.click();
      return;
    }
    const action = keyAction(e.key, {
      typing:
        target.tagName === "SELECT" ||
        (target.tagName === "INPUT" && !(target.matches('input[type="range"]') && e.key === " ")) ||
        target.tagName === "TEXTAREA",
      buttonFocusedByKeyboard: target.tagName === "BUTTON" && !focusByPointer,
      exporting: phase === "exporting",
      shift: e.shiftKey,
      ctrl: e.ctrlKey,
    });
    if (!action) return;
    e.preventDefault();
    const frame = 1 / (info.fps || 60);
    switch (action.kind) {
      case "undo":
      case "redo":
        changeHistory(action.kind);
        break;
      case "loop":
        if (!e.repeat) toggleLoop();
        break;
      case "jump":
        jump(action.dir);
        break;
      case "toggle":
        player?.toggle();
        break;
      case "step":
        step(action.dir * (action.unit === "second" ? 1 : frame));
        break;
      case "zoom":
        timeline?.zoom(action.dir);
        break;
      case "markIn":
        mark("in");
        break;
      case "markOut":
        mark("out");
        break;
      case "remove":
        // the one with keyboard focus, or else the one that looks selected
        remove(!focusByPointer && onHighlight ? Number(onHighlight.dataset.highlight) : active?.id);
        break;
      case "clear":
        looping = false;
        selected = null;
        pendingIn = null;
        break;
    }
  }

  onMount(() => {
    const unlisten: Promise<() => void>[] = [
      onClipProgress((f) => {
        if (job) fraction = Math.max(fraction, Math.min(0.99, f));
      }),
      onEncoderReady((enc) => {
        detectedEncoder = enc;
        if (view) view = { ...view, encoder: enc };
      }),
      onExportEvent((e) => {
        if (!progress) return;
        const known = e.clipNumber in fractions ? fractions[e.clipNumber] : 0;
        const now = e.kind === "progress" ? Math.max(known, Math.min(1, e.fraction)) : e.kind === "clipFinished" ? 1 : known;
        fractions = { ...fractions, [e.clipNumber]: now };
        if (e.kind === "clipFinished") fresh = { ...fresh, [e.clipNumber]: e.outcome };
        const sum = Object.values(fractions).reduce((a, b) => a + b, 0);
        const overall = Math.min(1, Math.max(progress.fraction, sum / Math.max(1, progress.count)));
        const elapsed = (performance.now() - startedAt) / 1000;
        const eta = overall > 0.03 && overall < 0.999 && elapsed > 1 ? (elapsed * (1 - overall)) / overall : null;
        progress = { ...progress, completed: Object.keys(fresh).length, fraction: overall, eta, preparing: false };
      }),
      onExportDone(async (d) => {
        let all = d.outcomes;
        if (retrying) {
          all = mergeRetry(outcomes, runNumbers, d.outcomes);
          const files = doneOutputs(all);
          copiedToClipboard =
            settings.copyToClipboard &&
            files.length > 0 &&
            (await copyToClipboard(files).then(
              () => true,
              () => false,
            ));
        } else copiedToClipboard = d.copiedToClipboard;
        finish(all);
      }),
      onProxyProgress((e) => {
        if (view?.info.path === e.path && proxyProgress !== null) {
          proxyProgress = e.fraction;
        }
      }),
      getCurrentWebview().onDragDropEvent((e) => {
        const p = e.payload;
        if (p.type === "enter" || p.type === "over") dragOver = true;
        else if (p.type === "leave") dragOver = false;
        else if (p.type === "drop") {
          dragOver = false;
          if (p.paths.length > 0) openPath(p.paths[0]);
        }
      }),
    ];
    Promise.all([
      Promise.all(unlisten).catch(() => null),
      getSettings().catch(() => null),
      initialFile().catch(() => null),
    ]).then(([, s, f]) => {
      if (s) {
        let stored: string | null = null;
        try {
          stored = localStorage.getItem("shrink.targetMb");
        } catch {
          /* no storage: nothing to take over */
        }
        const migrated = migrateTargetMb(s, stored);
        if (migrated) {
          settings = migrated;
          // the old value goes only once the new file has it; a failed save retries next launch
          setSettings(migrated)
            .then(() => {
              try {
                localStorage.removeItem("shrink.targetMb");
              } catch {
                /* ignore */
              }
            })
            .catch((e) => (error = `Couldn't save settings: ${e}`));
        } else {
          settings = s;
        }
        clipLimit = { ...clipLimit, targetMb: settings.targetMb };
      }
      // "Open in shrink": open the clip once the settings are in, so it starts with them
      if (f) openPath(f);
    });
    return () => unlisten.forEach((u) => u.then((f) => f()));
  });
</script>

<svelte:window
  onpointerdowncapture={() => (focusByPointer = true)}
  onkeydowncapture={(e) => e.key === "Tab" && (focusByPointer = false)}
  onkeydown={onKey}
/>

<dialog bind:this={shortcuts} aria-labelledby="shortcuts-h">
  <h2 id="shortcuts-h">Keyboard shortcuts</h2>
  <dl>
    {#each [
      [["I"], ["O"], "Mark the start, mark the end"],
      [["Q"], ["E"], "Previous, next clip"],
      [["Space"], "Play or pause"],
      [["L"], "Loop the selected clip"],
      [["←"], ["→"], "One frame. With Shift, one second"],
      [["Mouse wheel"], "One second. With Shift, five seconds"],
      [["Ctrl", "Mouse wheel"], "Zoom the timeline"],
      [["+"], ["-"], ["0"], "Zoom in, zoom out, show the whole recording"],
      [["Delete"], "Remove the selected clip"],
      [["Ctrl", "Z"], ["Ctrl", "Y"], "Undo, redo an edit"],
      [["Esc"], "Clear the selection"],
    ] as row}
      <dt>
        {#each row.slice(0, -1) as keys}
          <span>{#each keys as key, i}{i ? " + " : ""}<kbd>{key}</kbd>{/each}</span>
        {/each}
      </dt>
      <dd>{row.at(-1)}</dd>
    {/each}
  </dl>
  <form method="dialog"><button class="btn">Close</button></form>
</dialog>
<div class="app">
  <header>
    <div class="logo"><img src="/shrink.svg" width="25" alt="" />shrink</div>
    <div class="file">
      {#if screen === "settings"}<b>Settings</b>{:else if info}<b>{fileName(info.path)}</b>
        <span>{fmtFormat(info)}{info.hdr ? ", HDR" : ""}, {fmtMb(info.sizeBytes)}</span>{/if}
    </div>
    <PatchNotes />
    <UpdateNotice busy={phase === "exporting" || !!job || loading} bind:installing={installingUpdate} />
    {#if screen === "settings"}
      <button class="btn" onclick={closeSettings}>Back</button>
    {:else}
      <button class="btn sq" title="Keyboard shortcuts" aria-label="Keyboard shortcuts" onclick={() => shortcuts.showModal()}>
        <svg viewBox="0 0 24 24" width="17" height="17" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
          <rect x="2.5" y="5.5" width="19" height="13" rx="2" /><path d="M6.5 9.5h.01M10.2 9.5h.01M13.8 9.5h.01M17.5 9.5h.01M8 14.5h8" />
        </svg>
      </button>
      <button
        class="btn sq"
        bind:this={gearButton}
        aria-label="Settings"
        title="Settings"
        onclick={openSettings}
        disabled={phase === "exporting" || !!job}
      >
        <svg viewBox="0 0 24 24" width="17" height="17" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
          <path d="M4 7h9m5 0h2M4 17h2m5 0h9" /><circle cx="15.5" cy="7" r="2.5" /><circle cx="8.5" cy="17" r="2.5" />
        </svg>
      </button>
    {/if}
    {#if screen === "editor" && info}
      <button class="btn" onclick={pickFile} disabled={phase === "exporting" || !!job}>Open…</button>
    {/if}
  </header>

  <div class="screen" hidden={screen === "settings"}>
    {#if view && info}
      <main>
        <div class="stage"><Player
          bind:this={player}
          {src}
          duration={info.duration}
          bind:currentTime
          bind:paused
          loop={looping && !gesture ? active : undefined}
          onerror={onPlayerError}
          {comparison}
          oncompareerror={() => {
            comparingKey = "";
            error = "Couldn't play the shrunk video.";
          }}
        /></div>
        <div class="transport">
          <div class="controls">
            <div class="time"><b>{paused ? fmtExact(currentTime) : fmtTime(currentTime)}</b><span class="total">/ {fmtTime(info.duration)}</span></div>
            <button class="bare" aria-label="Undo" title="Undo (Ctrl+Z)" disabled={!history.undo.length || phase === "exporting" || !!gesture}
              onclick={() => changeHistory("undo")}>
              <svg aria-hidden="true" viewBox="0 0 24 24"><path d="M9 4 3 10l6 6M3 10h11a6 6 0 0 1 6 6v3" /></svg>
            </button>
            <button class="bare" aria-label="Redo" title="Redo (Ctrl+Y)" disabled={!history.redo.length || phase === "exporting" || !!gesture}
              onclick={() => changeHistory("redo")}>
              <svg aria-hidden="true" viewBox="0 0 24 24"><path d="m15 4 6 6-6 6m6-6H10a6 6 0 0 0-6 6v3" /></svg>
            </button>
          </div>
          <div class="controls playback">
            {#snippet skipIcon(previous: boolean)}
              <svg aria-hidden="true" viewBox="0 0 24 24">
                <g transform={previous ? "translate(24 0) scale(-1 1)" : undefined}>
                  <path d="M4 5.6a1.2 1.2 0 0 1 1.85-1L16 11a1.2 1.2 0 0 1 0 2L5.85 19.4a1.2 1.2 0 0 1-1.85-1z" />
                  <rect x="18" y="4.5" width="2.5" height="15" rx="1.25" />
                </g>
              </svg>
            {/snippet}
            <button class="bare" aria-label="Previous clip" title="Previous clip (Q)" disabled={!sections.length} onclick={() => jump(-1)}>
              {@render skipIcon(true)}
            </button>
            <button class="bare play" aria-label={paused ? "Play" : "Pause"} title={paused ? "Play (Space)" : "Pause (Space)"}
              onclick={() => player?.toggle()}>
              <svg aria-hidden="true" viewBox="0 0 24 24">
                {#if paused}
                  <path d="M5 4.7a1.6 1.6 0 0 1 2.4-1.39l12.6 7.3a1.6 1.6 0 0 1 0 2.78l-12.6 7.3A1.6 1.6 0 0 1 5 19.3z" />
                {:else}
                  <rect x="5" y="3.5" width="5" height="17" rx="1.5" />
                  <rect x="14" y="3.5" width="5" height="17" rx="1.5" />
                {/if}
              </svg>
            </button>
            <button class="bare" aria-label="Next clip" title="Next clip (E)" disabled={!sections.length} onclick={() => jump(1)}>
              {@render skipIcon(false)}
            </button>
            <button class="bare loop" aria-label="Loop clip" title="Loop clip (L)" aria-pressed={looping}
              disabled={!active} onclick={toggleLoop}>
              <svg aria-hidden="true" viewBox="0 0 24 24"><path d="m15 2 4 4-4 4M19 6H7a4 4 0 0 0-4 4v2m6 10-4-4 4-4m-4 4h12a4 4 0 0 0 4-4v-2" /></svg>
            </button>
          </div>
          <div class="controls">
            <button
              class="btn compare"
              class:gone={limit.mode === "original"}
              disabled={!canCompare || picture.tooSmall || phase === "exporting" || !!job}
              aria-pressed={comparing}
              title={!active ? "Select a clip first" : comparing ? "Close the comparison" : "See the original and the shrunk video side by side"}
              onclick={() => prepare("compare")}
            >Compare</button>
            <button class="btn" aria-label="Mark start" title="Mark the start (I)" disabled={phase === "exporting"} onclick={() => mark("in")}><kbd>I</kbd>In</button>
            <button class="btn" aria-label="Mark end" title="Mark the end (O)" disabled={phase === "exporting"} onclick={() => mark("out")}><kbd>O</kbd>Out</button>
            <div class="zoom" role="group" aria-label="Timeline">
              {#if (peaks.length || waveReady) && view.thumbs}
                {@const other = useWave ? "Show pictures on the timeline" : "Show sound on the timeline"}
                <button class="bare" aria-label={other} title={other} onclick={() => (useWave = !useWave)}>
                  <svg aria-hidden="true" viewBox="0 0 24 24">
                    {#if useWave}<rect x="3" y="5" width="18" height="14" rx="2" /><path d="m3 16 5-5 4 4 3-3 6 5" />{:else}<path d="M4 10v4M8 6v12M12 3v18M16 7v10M20 10v4" />{/if}
                  </svg>
                </button>
              {/if}
              <button class="bare" aria-label="Zoom out" title="Zoom out (-)" disabled={!zoomed} onclick={() => timeline?.zoom(-1)}>
                <svg aria-hidden="true" viewBox="0 0 24 24"><path d="M5 12h14" /></svg>
              </button>
              <button class="bare fit" aria-label="Show the whole recording" title="Show the whole recording (0)" disabled={!zoomed} onclick={() => timeline?.zoom(0)}>
                <svg aria-hidden="true" viewBox="0 0 24 24"><path d="M3 5v14M21 5v14M7 12h10M9.5 9l-3 3 3 3M14.5 9l3 3-3 3" /></svg>
              </button>
              <button class="bare" aria-label="Zoom in" title="Zoom in (+)" onclick={() => timeline?.zoom(1)}>
                <svg aria-hidden="true" viewBox="0 0 24 24"><path d="M5 12h14M12 5v14" /></svg>
              </button>
            </div>
          </div>
        </div>
        {#key info.path}<Timeline
          bind:this={timeline}
          bind:zoomed
          bind:waveReady
          path={info.path}
          duration={info.duration}
          {currentTime}
          playing={!paused}
          onseek={(t) => {
            if (active && (t < active.start || t >= active.end)) comparingKey = "";
            player?.seek(t);
          }}
          onscrub={(t) => {
            if (active && (t < active.start || t >= active.end)) comparingKey = "";
            player?.scrub(t);
          }}
          {peaks}
          hasSound={info.audioTracks.length > 0}
          showWave={useWave}
          thumbCount={view.thumbCount}
          thumbs={view.thumbs ? fileUrl(view.thumbs) : null}
          keyframes={info.keyframes}
          showActualStart={limit.mode === "original" && keyframesReady}
          {joined}
          activeId={active?.id}
          {pendingIn}
          locked={phase === "exporting"}
          oneditstart={() => (gesture = snapshot())}
          oneditend={finishGesture}
          onpick={pick}
          ontooshort={tooShort}
          bind:sections
          bind:selected
        />{/key}
        <div class="side"><Sidebar
          {rows}
          {video}
          seconds={totalSeconds}
          {joined}
          activeId={active?.id}
          duration={info.duration}
          {src}
          strip={view.thumbs ? fileUrl(view.thumbs) : null}
          stripCount={view.thumbCount}
          {limit}
          formats={picture.formats}
          used={picture.used}
          roomy={picture.roomy}
          varies={picture.varies}
          tooSmall={picture.tooSmall}
          {source}
          hdr={info.hdr}
          slow={(view.encoder ?? detectedEncoder) === "x264"}
          minMb={advice ? bytesToMb(advice.sliderMinBytes) : 1}
          tracks={info.audioTracks}
          bind:selectedTracks
          {phase}
          saving={progress && {
            count: progress.count,
            eta: progress.eta,
            preparing: progress.preparing,
          }}
          {result}
          {unsaved}
          {job}
          {canTakeOver}
          {fraction}
          onjoin={join}
          onpick={pick}
          oncopy={copyRow}
          onlimit={setSize}
          onformat={(format) => setLimit({ format })}
          onsave={() => save(orderedCuts)}
          onretry={retry}
          onretryall={() => retry(null)}
          onstop={stopPrepare}
          oncancel={() => cancelExport()}
          onreveal={reveal}
          ondone={() => (phase = "idle")}
        /></div>
      </main>
    {:else}
      <div class="drop" role="main" class:over={dragOver}>
        <img src="/shrink.svg" alt="" width="108" />
        {#if loading}
          <h1>Opening {loadingName}…</h1>
        {:else if dragOver}
          <h1>Let go. It won't feel a thing.</h1>
        {:else}
          <h1>Drop a clip here</h1>
          <p>Making it smaller is our only skill.</p>
          <button class="btn go" onclick={pickFile}>Open file…</button>
          <small>Or right-click any video and choose Open in shrink.</small>
        {/if}
        {#if error}
          <div class="error">{error}</div>
        {/if}
      </div>
    {/if}
  </div>
  {#if screen === "settings"}<SettingsPage {settings} onchange={updateSettings} oncleared={resetPreparedState} />{/if}

  {#if view && (dragOver || loading)}
    <div class="overlay">{loading ? `Opening ${loadingName}…` : "Let go. It won't feel a thing."}</div>
  {/if}
  {#if proxyProgress !== null}
    <div class="overlay">Preparing preview… {Math.round(proxyProgress * 100)}%</div>
  {/if}
  {#if previous && !error && !hint && !comparing && phase === "idle" && screen === "editor"}
    {@const back = previous}
    <div class="toast quiet" role="status">
      {back.count === 1 ? "1 clip" : `${back.count} clips`} in {fileName(back.path)} kept until you close shrink.
      <button class="btn" disabled={!!job || loading} onclick={() => openPath(back.path)}>Go back</button>
      <button class="bare" aria-label="Dismiss" onclick={() => (previous = null)}>✕</button>
    </div>
  {/if}
  {#if view && hint && !error}
    <div class="toast">{hint} <button class="bare" aria-label="Dismiss" onclick={() => (hint = "")}>✕</button></div>
  {/if}
  <div class="spoken" role="status">{live.text}</div>
  {#if view && error}
    <div class="toast" role="alert">{error} <button class="bare" aria-label="Dismiss" onclick={() => (error = "")}>✕</button></div>
  {/if}
</div>

<style>
  .app {
    position: relative;
    display: flex;
    flex-direction: column;
    height: 100vh; /* geometry */
  }
  header {
    display: flex;
    align-items: center;
    flex: none;
    gap: var(--s2);
    height: 52px; /* geometry */
    padding: 0 var(--s4);
  }
  .logo {
    display: flex;
    align-items: center;
    gap: 9px; /* geometry */
    font-family: var(--font-logo);
    font-weight: 800; /* Sora wordmark */
    font-size: 19px; /* geometry */
    letter-spacing: -0.03em;
  }
  .file {
    flex: 1;
    min-width: 0; /* geometry */
    margin: 0 10px; /* geometry */
    color: var(--muted);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .file b {
    margin-right: var(--s2);
    color: var(--text);
    font-weight: var(--w-bold);
  }
  .screen {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
  }
  .screen[hidden] {
    display: none;
  }
  main {
    flex: 1;
    min-height: 0; /* geometry */
    display: grid;
    grid-template: minmax(0, 1fr) 56px auto / minmax(0, 1fr) var(--rail-w); /* geometry */
    overflow-x: clip; /* zoomed clips reach far past the edge */
  }
  .stage {
    display: flex;
    min-height: 0; /* geometry */
    padding: 0 var(--s4);
  }
  .side {
    grid-area: 1 / 2 / 3 / 3;
    display: grid;
    min-height: 0; /* geometry */
  }
  main > :global(.timeline) {
    grid-area: 3 / 1 / 4 / 3;
  }
  dialog {
    padding: var(--s5);
  }
  dialog h2 {
    margin: 0 0 var(--s4);
    font-size: 18px; /* geometry */
    font-weight: var(--w-bold);
  }
  dialog dl {
    display: grid;
    grid-template-columns: auto 1fr;
    gap: var(--s3) var(--s4);
    margin: 0 0 var(--s4);
  }
  dialog dt {
    display: flex;
    gap: var(--s2);
  }
  dialog dd {
    margin: 0;
    color: var(--muted-hi);
  }
  dt kbd {
    padding: var(--s1) 6px; /* geometry */
    border-radius: var(--s1);
    background: var(--field);
    color: var(--text);
  }
  .transport {
    display: grid;
    grid-template-columns: 1fr auto 1fr;
    align-items: center;
    column-gap: 14px; /* geometry */
    padding: 0 var(--s4);
  }
  .controls {
    display: flex;
    align-items: center;
    gap: var(--s2);
  }
  .controls:last-child {
    justify-self: end;
  }
  .controls svg {
    width: 20px; /* geometry */
    height: 20px; /* geometry */
    fill: none;
    stroke: currentColor;
    stroke-width: 2;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
  .time {
    min-width: 66px; /* geometry */
    margin-right: var(--s1);
    color: var(--muted);
    white-space: nowrap;
  }
  .time b {
    margin-right: 5px; /* geometry */
    color: var(--text);
    font-weight: var(--w-bold);
  }
  .compare {
    min-width: 74px; /* geometry */
  }
  .gone {
    visibility: hidden;
  }
  .zoom {
    display: flex;
  }
  .zoom .bare {
    width: 28px; /* geometry */
  }
  .playback .bare:not(.loop) svg {
    fill: currentColor;
    stroke: none;
  }
  .playback .play {
    width: 44px; /* geometry */
    color: var(--text);
  }
  .playback .play svg {
    width: 26px; /* geometry */
    height: 26px; /* geometry */
  }
  .loop {
    position: relative;
  }
  .loop[aria-pressed="true"] {
    background: var(--key-hi);
    color: var(--text);
  }
  .loop[aria-pressed="true"]::after {
    content: "";
    position: absolute;
    bottom: 3px; /* geometry */
    left: calc(50% - 2px);
    width: var(--s1);
    height: var(--s1);
    border-radius: 50%;
    background: currentColor;
  }
  kbd {
    color: var(--muted);
    font-family: var(--font);
    font-size: var(--t-xs);
    font-weight: var(--w-bold);
    line-height: 1;
  }
  .drop {
    flex: 1;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    margin: 0 var(--s4) var(--s4);
    border-radius: var(--r-md);
    background: var(--panel);
    text-align: center;
  }
  .drop.over {
    background: var(--panel-2);
  }
  .drop img {
    transition: transform 0.45s cubic-bezier(0.16, 1, 0.3, 1);
  }
  /* it shrinks */
  .drop.over img,
  .drop:has(.btn:hover) img {
    transform: scale(0.84);
  }
  .drop h1 {
    max-width: 90%;
    margin: 26px 0 var(--s2); /* geometry */
    font-size: 42px; /* geometry */
    font-weight: var(--w-bold);
    line-height: 1.1;
    letter-spacing: -0.025em;
    overflow-wrap: anywhere;
  }
  .drop p {
    margin: 0 0 var(--s5);
    color: var(--muted-hi);
    font-size: 16px; /* geometry */
  }
  .drop .btn {
    height: 40px; /* geometry */
    padding: 0 20px; /* geometry */
    font-size: 14px; /* geometry */
  }
  .drop small {
    margin-top: var(--s4);
    color: var(--muted);
    font-size: var(--t-md);
  }
  .error {
    max-width: 520px; /* geometry */
    margin-top: var(--s4);
    color: var(--warn);
  }
  .overlay {
    position: absolute;
    inset: 0;
    z-index: 10;
    display: grid;
    place-items: center;
    padding: var(--s5);
    background: var(--scrim);
    font-size: 30px; /* geometry */
    font-weight: var(--w-bold);
    letter-spacing: -0.02em;
    text-align: center;
    overflow-wrap: anywhere;
  }
  .toast {
    position: absolute;
    top: 56px; /* geometry */
    left: calc((100% - var(--rail-w)) / 2);
    z-index: 11;
    display: flex;
    align-items: center;
    gap: var(--s2);
    width: max-content;
    max-width: calc(100% - var(--rail-w) - var(--s6));
    padding: 6px 6px 6px var(--s4); /* geometry */
    border-radius: var(--r-md);
    background: var(--key);
    box-shadow: var(--shadow-menu);
    transform: translateX(-50%);
    overflow-wrap: anywhere;
  }
  .toast::before {
    content: "";
    flex: none;
    width: var(--s2);
    height: var(--s2);
    border-radius: 50%;
    background: var(--warn);
  }
  .toast.quiet::before {
    display: none;
  }
  .toast .bare {
    width: 28px; /* geometry */
    height: 28px; /* geometry */
  }
  .toast .btn {
    background: var(--key-hi);
  }
  /* read by screen readers, never shown */
  .spoken {
    position: absolute;
    width: 1px; /* geometry */
    height: 1px; /* geometry */
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }

  @media (max-width: 1040px) { /* geometry */
    .total {
      display: none;
    }
    .controls .btn {
      padding: 0 9px; /* geometry */
    }
    .controls:last-child {
      gap: 6px; /* geometry */
    }
  }
  @media (max-width: 880px), (max-height: 640px) { /* geometry */
    header {
      height: 48px; /* geometry */
    }
    main {
      grid-template-rows: minmax(0, 1fr) 48px auto; /* geometry */
    }
  }
  @media (max-width: 880px) { /* geometry */
    .transport {
      column-gap: var(--s2);
      padding-right: var(--s3);
    }
    .controls {
      gap: var(--s1);
    }
    .controls .btn {
      padding: 0 var(--s2);
    }
    .controls .bare:not(.play) {
      width: 28px; /* geometry */
    }
    .controls kbd,
    .controls .fit {
      display: none;
    }
  }
</style>
