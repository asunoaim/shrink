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
  import { fmtExact, fmtFormat, fmtTime, fmtMb, mbToBytes } from "$lib/format";
  import { doneOutputs, mergeRetry, retrySections } from "$lib/exporting";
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
  import ExportBar, { type Phase, type Progress } from "$lib/components/ExportBar.svelte";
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

  // export settings: every clip starts in Original; the size is remembered
  let mode: "original" | "shrink" = $state("original");
  let targetMb = $state(DEFAULT_SETTINGS.targetMb);
  let chosenFormat: Format | null = $state(null); // null: the engine picks one per file
  let selectedTracks: number[] = $state([]);
  let advice: SizeAdvice | null = $state(null);
  let combinedAdvice: SizeAdvice | null = $state(null);
  let clipAdvice: SizeAdvice | null = $state(null);
  let adviceTicket = 0;

  // export run
  let phase: Phase = $state("idle");
  let progress: Progress | null = $state(null);
  let outcomes: ClipOutcome[] = $state([]);
  let copiedToClipboard = $state(false);
  let lastRun = $state.raw<{ sections: (Section & { number: number })[]; outDir: string } | null>(null);
  let runNumbers: number[] = []; // clip numbers in the current run, in order
  let clipFractions = new Map<number, number>();
  let clipDone = new Set<number>();
  let retrying = false;
  let picking = $state(false); // folder dialog open: a second Export click must not start another run
  let startedAt = 0;
  let installingUpdate = $state(false); // the app is about to close, so nothing new may start
  const removed = $derived(
    (lastRun?.sections ?? []).filter((s) => !sections.some((c) => c.id === s.id)).map((s) => s.number),
  );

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

  let job = $state<"copy" | "combine" | "compare" | null>(null);
  let jobKey = $state("");
  let fraction = $state(0);
  let preparedMap = $state<Record<string, PreparedClip>>({});
  let copiedKey = $state("");
  let comparingKey = $state("");
  let revision = 0;
  let shortcuts: HTMLDialogElement;
  const activeCutKey = $derived(
    active && info
      ? JSON.stringify([info.path, active.number, active.start, active.end, mode, targetMb, chosenFormat, selectedTracks])
      : "",
  );
  const canCopyPreview = $derived(job === "compare" && !!activeCutKey && jobKey === activeCutKey);
  const prepared = $derived(activeCutKey ? preparedMap[activeCutKey]?.path : undefined);
  /** The finished file's size once there is one; before that, what a lossless copy will roughly be. */
  const clipSize = $derived.by(() => {
    if (!active || !info) return "";
    const ready = preparedMap[activeCutKey];
    if (ready) return fmtMb(ready.sizeBytes);
    if (mode === "shrink" || !keyframesReady) return "";
    const length = active.end - actualStart(info.keyframes, active.start);
    return `about ${fmtMb((info.sizeBytes * length) / info.duration)}`;
  });
  const combinedKey = $derived(
    info && orderedCuts.length > 1
      ? JSON.stringify([info.path, orderedCuts, mode, targetMb, chosenFormat, selectedTracks])
      : "",
  );
  const copied = $derived(copiedKey && copiedKey === combinedKey ? "combine" :
    copiedKey && copiedKey === activeCutKey ? "copy" : null);
  const comparing = $derived(!!activeCutKey && comparingKey === activeCutKey);

  // Playback and seeking do not change the prepared file; switching clips preserves prior cache entries.
  $effect(() => {
    const key = activeCutKey;
    const pendingKey = job === "combine" ? combinedKey : key;
    untrack(() => {
      if (comparingKey && comparingKey !== key) comparingKey = "";
      if (job && jobKey && jobKey !== pendingKey) {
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

  async function prepare(action: "copy" | "combine" | "compare") {
    // Copy takes over the same file and progress without opening the preview.
    if (action === "copy" && canCopyPreview) {
      job = "copy";
      return;
    }
    if (action === "compare" && comparing) {
      comparingKey = "";
      return;
    }
    if (!info || loading || job || picking || installingUpdate || phase !== "idle") return;
    const combine = action === "combine";
    const cuts = combine ? orderedCuts : active ? [active] : [];
    if (cuts.length < (combine ? 2 : 1)) return;
    const cut = cuts[0];
    const key = combine ? combinedKey : activeCutKey;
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
          mode:
            mode === "original"
              ? { kind: "original" }
              : { kind: "shrink", targetBytes: mbToBytes(targetMb), format: chosenFormat },
          audioTracks: selectedTracks,
          outDir: "",
        }));
      if (revision !== version || (combine ? combinedKey : activeCutKey) !== key) return;
      preparedMap = { ...preparedMap, [key]: file };
      if (job !== "compare") {
        await copyToClipboard([file.path]);
        if (revision === version && (combine ? combinedKey : activeCutKey) === key) {
          copiedKey = key;
          rememberAudio();
          say(combine ? `Copied ${cuts.length} clips as one video.` : `Copied clip ${cut.number}.`);
        }
      } else {
        player?.pause();
        player?.seek(currentTime >= cut.start && currentTime < cut.end ? currentTime : cut.start);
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

  /** Keyboard focus follows when it is already on a highlight. */
  async function pick(cut: Section) {
    const following = !!document.activeElement?.closest("[data-highlight]");
    selected = cut.id;
    player?.seek(cut.start);
    say(`Highlight ${orderedCuts.find((c) => c.id === cut.id)?.number} selected.`);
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
    say(`Highlight ${number} removed.`);
    if (!focused) return;
    await tick();
    const next = document.querySelector<HTMLElement>(`[data-highlight="${after?.id}"]`);
    (next ?? document.querySelector<HTMLElement>('[aria-label="Playhead"]'))?.focus({ preventScroll: true });
  }

  /** A short message that goes away by itself. */
  let hint = $state("");
  let hintTimer: ReturnType<typeof setTimeout> | undefined;
  function tooShort() {
    hint = "Too short. A highlight needs at least 0.1 s.";
    say(hint);
    clearTimeout(hintTimer);
    hintTimer = setTimeout(() => (hint = ""), 5000);
  }
  function mark(edge: "in" | "out") {
    if (!info || phase !== "idle") return;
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
    if (added) say(`Highlight added, ${fmtTime(added.start)} to ${fmtTime(added.end)}.`);
    else if (selected === null) say(`Start marked at ${at}. Press O to set the end.`);
    else say(`Highlight ${edge === "in" ? "starts" : "ends"} at ${at}.`);
  }

  // size advice for the longest section, the selected one and all of them joined (rAF-coalesced during drags)
  $effect(() => {
    const len = longest(sections);
    const hasAudio = selectedTracks.length > 0;
    const bytes = mbToBytes(targetMb);
    const ticket = ++adviceTicket;
    if (!info || len <= 0) {
      advice = clipAdvice = combinedAdvice = null;
      return;
    }
    const own = active ? active.end - active.start : len;
    const total = sections.length > 1 ? sections.reduce((sum, s) => sum + (s.end - s.start), 0) : 0;
    const raf = requestAnimationFrame(async () => {
      if (ticket !== adviceTicket) return;
      const ask = (seconds: number) => sizeAdvice(seconds, bytes, hasAudio).catch(() => null);
      const forLongest = ask(len);
      const answers = await Promise.all([forLongest, own === len ? forLongest : ask(own), total ? ask(total) : null]);
      if (ticket === adviceTicket) [advice, clipAdvice, combinedAdvice] = answers;
    });
    return () => cancelAnimationFrame(raf);
  });

  /** Put the open recording's highlights aside and return the ones kept for `next`. */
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
      advice = clipAdvice = combinedAdvice = null;
      history = kept?.history ?? { undo: [], redo: [] };
      looping = false;
      sections = kept?.sections ?? [];
      selected = kept?.selected ?? null;
      pendingIn = null;
      lastRun = null;
      chosenFormat = null;
      mode = settings.startMode;
      targetMb = settings.targetMb;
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

  async function runExport(ordered: (Section & { number: number })[], outDir?: string) {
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
    retrying = outDir !== undefined;
    if (!retrying) {
      lastRun = { sections: ordered, outDir: dir };
      outcomes = [];
      rememberAudio();
    }
    runNumbers = ordered.map((s) => s.number);
    clipFractions = new Map(runNumbers.map((n) => [n, 0]));
    clipDone = new Set();
    progress = { clip: 1, completed: 0, count: ordered.length, fraction: 0, eta: null, preparing: true };
    startedAt = performance.now();
    phase = "exporting";
    try {
      await startExport(
        {
          sections: ordered.map((s) => ({ start: s.start, end: s.end, number: s.number })),
          mode:
            mode === "original"
              ? { kind: "original" }
              : { kind: "shrink", targetBytes: mbToBytes(targetMb), format: chosenFormat },
          audioTracks: selectedTracks,
          outDir: dir,
        },
        settings.copyToClipboard,
      );
    } catch (e) {
      // Cancel pressed while it was still preparing: nothing ran, nothing failed
      if (String(e) === "Cancelled.") {
        phase = "idle";
        progress = null;
        return;
      }
      phase = "done";
      const err: ClipOutcome = { kind: "failed", error: String(e), detail: "" };
      outcomes = retrying
        ? mergeRetry(
            outcomes,
            runNumbers,
            runNumbers.map(() => err),
          )
        : ordered.map(() => err);
      copiedToClipboard = false;
    }
  }

  // "Try again": the failed clips keep their numbers and folder
  function retryFailed() {
    if (!lastRun) return;
    runExport(retrySections(lastRun.sections, outcomes, sections), lastRun.outDir);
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
        const count = Math.max(1, progress.count);
        if (e.kind === "clipStarted") {
          const clipIdx = runNumbers.indexOf(e.clipNumber);
          progress = {
            ...progress,
            clip: clipIdx >= 0 ? clipIdx + 1 : progress.clip,
            count: e.clipCount,
            preparing: false,
          };
        } else if (e.kind === "progress") {
          clipFractions.set(e.clipNumber, Math.max(0, Math.min(1, e.fraction)));
        } else if (e.kind === "clipFinished") {
          clipFractions.set(e.clipNumber, 1);
          clipDone.add(e.clipNumber);
        }
        let sum = 0;
        for (const v of clipFractions.values()) sum += v;
        const overall = Math.min(1, Math.max(progress.fraction, sum / count));
        const elapsed = (performance.now() - startedAt) / 1000;
        const eta = overall > 0.03 && overall < 0.999 && elapsed > 1 ? (elapsed * (1 - overall)) / overall : null;
        progress = { ...progress, completed: clipDone.size, fraction: overall, eta, preparing: false };
      }),
      onExportDone(async (d) => {
        if (retrying) {
          outcomes = mergeRetry(outcomes, runNumbers, d.outcomes);
          const all = doneOutputs(outcomes);
          copiedToClipboard =
            settings.copyToClipboard &&
            all.length > 0 &&
            (await copyToClipboard(all).then(
              () => true,
              () => false,
            ));
        } else {
          outcomes = d.outcomes;
          copiedToClipboard = d.copiedToClipboard;
        }
        phase = outcomes.every((o) => o.kind === "cancelled") ? "idle" : "done";
        if (phase === "idle") say("Export cancelled.");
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
        targetMb = settings.targetMb;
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
      [["Q"], ["E"], "Previous, next highlight"],
      [["Space"], "Play or pause"],
      [["L"], "Loop the selected highlight"],
      [["←"], ["→"], "One frame. With Shift, one second"],
      [["Mouse wheel"], "One second. With Shift, five seconds"],
      [["Ctrl", "Mouse wheel"], "Zoom the timeline"],
      [["+"], ["-"], ["0"], "Zoom in, zoom out, show the whole recording"],
      [["Delete"], "Remove the selected highlight"],
      [["Ctrl", "Z"], ["Ctrl", "Y"], "Undo, redo a highlight edit"],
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
      {#if screen === "settings"}<b>Settings</b>{:else if info}<b>{fileName(info.path)}</b>{fmtFormat(info)}{info.hdr
          ? " · HDR"
          : ""} · {fmtMb(info.sizeBytes)}{/if}
    </div>
    <PatchNotes />
    <UpdateNotice busy={phase === "exporting" || !!job || loading} bind:installing={installingUpdate} />
    {#if screen === "settings"}
      <button class="btn ghost small" onclick={closeSettings}>← Back</button>
    {:else}
      <button class="icon" title="Keyboard shortcuts" aria-label="Keyboard shortcuts" onclick={() => shortcuts.showModal()}>
        <svg viewBox="0 0 24 24" width="18" height="18" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.7">
          <rect x="2" y="5" width="20" height="14" rx="3" /><path
            d="M6 9h1m3 0h1m3 0h1m2 0h1M6 12h1m3 0h1m3 0h1m2 0h1M9 15h6"
          />
        </svg>
      </button>
      <button
        class="icon"
        bind:this={gearButton}
        aria-label="Settings"
        title="Settings"
        onclick={openSettings}
        disabled={phase === "exporting" || !!job}
      >
        <svg viewBox="0 0 24 24" width="18" height="18" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round">
          <path d="M10 2h4l.6 2.8 2.1 1.2 2.7-.9 2 3.5-2.1 1.9v3l2.1 1.9-2 3.5-2.7-.9-2.1 1.2L14 22h-4l-.6-2.8L7.3 18l-2.7.9-2-3.5 2.1-1.9v-3L2.6 8.6l2-3.5 2.7.9 2.1-1.2Z" />
          <circle cx="12" cy="12" r="3.5" />
        </svg>
      </button>
    {/if}
    {#if screen === "editor" && info}
      <button class="btn ghost small" onclick={pickFile} disabled={phase === "exporting" || !!job}>Open…</button>
    {/if}
  </header>

  <div class="screen" hidden={screen === "settings"}>
    {#if view && info}
      <main>
        <Player
          bind:this={player}
          {src}
          duration={info.duration}
          bind:currentTime
          bind:paused
          loop={looping && !gesture ? active : undefined}
          onerror={onPlayerError}
          comparison={comparing && prepared && active
            ? { src: fileUrl(prepared), start: active.start, end: active.end }
            : null}
          oncompareerror={() => {
            comparingKey = "";
            error = "Unable to play the compressed preview.";
          }}
        />
        <div class="transport">
          <div class="controls">
            <div class="time">{paused ? fmtExact(currentTime) : fmtTime(currentTime)} <span class="muted"> / {fmtTime(info.duration)}</span></div>
            <button aria-label="Undo" title="Undo (Ctrl+Z)" disabled={!history.undo.length || phase === "exporting" || !!gesture}
              onclick={() => changeHistory("undo")}>
              <svg aria-hidden="true" viewBox="0 0 24 24"><path d="M9 4 3 10l6 6M3 10h11a6 6 0 0 1 6 6v3" /></svg>
            </button>
            <button aria-label="Redo" title="Redo (Ctrl+Y)" disabled={!history.redo.length || phase === "exporting" || !!gesture}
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
            <button aria-label="Previous highlight" title="Previous highlight (Q)" disabled={!sections.length} onclick={() => jump(-1)}>
              {@render skipIcon(true)}
            </button>
            <button class="play" aria-label={paused ? "Play" : "Pause"} title={paused ? "Play (Space)" : "Pause (Space)"}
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
            <button aria-label="Next highlight" title="Next highlight (E)" disabled={!sections.length} onclick={() => jump(1)}>
              {@render skipIcon(false)}
            </button>
            <button class="loop" aria-label="Loop highlight" title="Loop highlight (L)" aria-pressed={looping}
              disabled={!active} onclick={toggleLoop}>
              <svg aria-hidden="true" viewBox="0 0 24 24"><path d="m15 2 4 4-4 4M19 6H7a4 4 0 0 0-4 4v2m6 10-4-4 4-4m-4 4h12a4 4 0 0 0 4-4v-2" /></svg>
            </button>
          </div>
          <div class="controls">
            {#if (peaks.length || waveReady) && view.thumbs}<button class="muted" onclick={() => (useWave = !useWave)}>
                {useWave ? "Thumbnails" : "Waveform"}
              </button>{/if}
            <div class="zoom" role="group" aria-label="Timeline zoom">
              <button aria-label="Zoom out" title="Zoom out (-)" disabled={!zoomed} onclick={() => timeline?.zoom(-1)}>
                <svg aria-hidden="true" viewBox="0 0 24 24"><path d="M5 12h14" /></svg>
              </button>
              <button class="fit" title="Show the whole recording (0)" disabled={!zoomed} onclick={() => timeline?.zoom(0)}>Fit</button>
              <button aria-label="Zoom in" title="Zoom in (+)" onclick={() => timeline?.zoom(1)}>
                <svg aria-hidden="true" viewBox="0 0 24 24"><path d="M5 12h14M12 5v14" /></svg>
              </button>
            </div>
            <button aria-label="Mark start" disabled={phase !== "idle"} onclick={() => mark("in")}>
              <kbd>I</kbd> In
            </button><button aria-label="Mark end" disabled={phase !== "idle"} onclick={() => mark("out")}>
              <kbd>O</kbd> Out
            </button>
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
          showActualStart={mode === "original" && keyframesReady}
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
      </main>
      <ExportBar
        bind:mode
        bind:targetMb
        bind:chosenFormat
        bind:selectedTracks
        {clipSize}
        combinedSize={preparedMap[combinedKey] ? fmtMb(preparedMap[combinedKey].sizeBytes) : ""}
        onsize={(mb) => mb !== settings.targetMb && updateSettings({ ...settings, targetMb: mb })}
        {advice}
        {combinedAdvice}
        {clipAdvice}
        {active}
        {job}
        {canCopyPreview}
        {fraction}
        {copied}
        {comparing}
        onprepare={prepare}
        onstop={stopPrepare}
        {source}
        hdr={info.hdr}
        tracks={info.audioTracks}
        count={sections.length}
        encoder={view.encoder ?? detectedEncoder}
        {phase}
        {progress}
        {outcomes}
        {copiedToClipboard}
        {removed}
        onexport={() => runExport(numbered(sections))}
        oncancel={() => cancelExport()}
        onreveal={reveal}
        ondone={() => (phase = "idle")}
        onretry={retryFailed}
      />
    {:else}
      <div class="drop" class:over={dragOver}>
        {#if loading}
          <div class="big">Opening {loadingName}…</div>
        {:else}
          <img src="/shrink.svg" alt="" width="58" />
          <div class="big">Drop a clip here</div>
          <div class="muted">or right-click any video → Open in shrink</div>
          <button class="btn ghost" onclick={pickFile}>Open file…</button>
        {/if}
        {#if error}
          <div class="error">{error}</div>
        {/if}
      </div>
    {/if}
  </div>
  {#if screen === "settings"}<SettingsPage {settings} onchange={updateSettings} oncleared={resetPreparedState} />{/if}

  {#if view && (dragOver || loading)}
    <div class="overlay">{loading ? `Opening ${loadingName}…` : "Drop to open"}</div>
  {/if}
  {#if proxyProgress !== null}
    <div class="overlay">Preparing preview… {Math.round(proxyProgress * 100)}%</div>
  {/if}
  {#if previous && !error && !hint && phase === "idle" && screen === "editor"}
    {@const back = previous}
    <div class="toast quiet" role="status">
      {back.count === 1 ? "1 highlight" : `${back.count} highlights`} in {fileName(back.path)} kept until you close shrink.
      <button class="link" disabled={!!job || loading} onclick={() => openPath(back.path)}>Go back</button>
      <button aria-label="Dismiss" onclick={() => (previous = null)}>✕</button>
    </div>
  {/if}
  {#if view && hint && !error}
    <div class="toast">{hint} <button aria-label="Dismiss" onclick={() => (hint = "")}>✕</button></div>
  {/if}
  <div class="spoken" role="status">{live.text}</div>
  {#if view && error}
    <div class="toast" role="alert">{error} <button aria-label="Dismiss" onclick={() => (error = "")}>✕</button></div>
  {/if}
</div>

<style>
  .app {
    height: 100vh; /* geometry */
    display: flex;
    flex-direction: column;
    position: relative;
  }
  header {
    display: flex;
    align-items: center;
    gap: var(--s4);
    padding: var(--s3) var(--s4) var(--s3);
  }
  .logo {
    display: flex;
    align-items: center;
    gap: var(--s2);
    font-family: var(--font-logo);
    font-weight: 800; /* Sora wordmark */
    font-size: var(--t-xl);
    letter-spacing: -0.02em;
  }
  .file {
    text-align: center;
    flex: 1;
    min-width: 0; /* geometry */
    font-size: var(--t-sm);
    color: var(--muted);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .file b {
    color: var(--text);
    font-weight: var(--w-medium);
    margin-right: var(--s3);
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
  .icon {
    padding: 0;
    flex: none;
    width: 28px; /* geometry */
    height: 28px; /* geometry */
    border-radius: var(--r-sm);
    border: 1px solid var(--line);
    background: transparent;
    color: var(--muted-hi);
    display: grid;
    place-items: center;
  }
  .icon:hover {
    background: var(--panel-2);
  }
  .icon:disabled {
    opacity: 0.45;
    cursor: default;
  }
  main {
    flex: 1;
    min-height: 0; /* geometry */
    display: flex;
    flex-direction: column;
    gap: var(--s3);
    padding: 0 var(--s4);
    overflow-x: clip; /* zoomed highlights reach far past the edge */
  }
  dialog {
    background: var(--panel);
    color: var(--text);
    border: 1px solid var(--line);
    border-radius: var(--r-md);
    padding: var(--s5);
  }
  dialog h2 {
    margin: 0 0 var(--s4);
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
  dialog::backdrop {
    background: var(--scrim);
  }
  .transport {
    display: grid;
    grid-template-columns: 1fr auto 1fr;
    align-items: center;
    font-variant-numeric: tabular-nums;
  }
  .controls {
    display: flex;
    gap: var(--s2);
    align-items: center;
  }
  .controls:last-child {
    justify-self: end;
  }
  .controls button {
    display: flex;
    align-items: center;
    background: none;
    border: none;
    padding: var(--s2);
    border-radius: var(--r-sm);
  }
  .controls button:disabled {
    opacity: 0.5;
  }
  .controls button:hover {
    background: var(--panel-2);
  }
  .controls svg {
    width: var(--t-xl);
    height: var(--t-xl);
    fill: none;
    stroke: currentColor;
    stroke-width: 1.6;
  }
  .time {
    min-width: 17ch; /* the digits change width between playing and paused */
  }
  .zoom {
    display: flex;
    align-items: center;
  }
  /* the smallest windows only have room for the buttons that can't be done another way */
  @media (max-width: 900px) { /* geometry */
    .controls .fit {
      display: none;
    }
    .controls:last-child {
      gap: 0;
    }
  }
  .playback {
    position: relative;
    gap: var(--s4);
  }
  .playback button {
    justify-content: center;
    width: 40px; /* geometry */
    height: 36px; /* geometry */
    padding: 0;
    color: var(--muted-hi);
    transition: background-color 140ms ease-out, color 140ms ease-out;
  }
  .playback button:disabled {
    cursor: default;
    background: none;
  }
  .playback button:where(:enabled:hover),
  .playback .play {
    color: var(--text);
  }
  .playback button:not(.loop) svg {
    fill: currentColor;
    stroke: none;
  }
  .playback .play svg {
    width: 28px; /* geometry */
    height: 28px; /* geometry */
  }
  @media (prefers-reduced-motion: no-preference) {
    .playback svg {
      transition: transform 120ms ease-out;
    }
    .playback button:enabled:active svg {
      transform: scale(0.9);
    }
  }
  .loop {
    position: absolute;
    left: calc(100% + var(--s4));
  }
  .loop svg {
    stroke-width: 2;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
  .playback .loop[aria-pressed="true"] {
    color: var(--accent);
    background: var(--accent-soft);
  }
  .loop[aria-pressed="true"]::after {
    content: "";
    position: absolute;
    bottom: 2px;
    width: var(--s1);
    height: var(--s1);
    border-radius: 50%;
    background: currentColor;
  }
  kbd {
    font-family: var(--font);
    font-size: var(--t-xs);
    padding: var(--s1) var(--s1);
    border-radius: var(--r-sm);
    border: 1px solid var(--line);
    background: var(--panel);
    color: var(--text);
    margin: 0 var(--s1);
  }
  .drop {
    flex: 1;
    margin: var(--s1) var(--s4) var(--s4);
    border: 2px dashed var(--line);
    border-radius: var(--r-md);
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: var(--s3);
    text-align: center;
    transition:
      border-color 0.15s,
      background 0.15s;
  }
  .drop.over {
    border-color: var(--accent);
    background: var(--accent-soft);
  }
  .big {
    font-family: var(--font-logo);
    font-size: var(--t-2xl);
    font-weight: 800; /* Sora wordmark */
  }
  .error {
    color: var(--warn);
    max-width: 520px; /* geometry */
    font-size: var(--t-sm);
  }
  .overlay {
    position: absolute;
    inset: 0;
    display: grid;
    place-items: center;
    background: var(--scrim);
    font-family: var(--font-logo);
    font-size: var(--t-2xl);
    font-weight: 800; /* Sora wordmark */
    z-index: 10;
  }
  .toast {
    position: absolute;
    top: 56px; /* geometry */
    left: 50%;
    transform: translateX(-50%);
    background: var(--panel);
    border: 1px solid var(--warn);
    color: var(--text);
    padding: var(--s2) var(--s3);
    border-radius: var(--r-md);
    font-size: var(--t-sm);
    z-index: 11;
    max-width: 80%;
  }
  .toast button {
    border: none;
    background: transparent;
    color: var(--muted);
    margin-left: var(--s2);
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
  .toast.quiet {
    border-color: var(--line);
    overflow-wrap: anywhere;
  }
  .toast .link {
    color: var(--accent);
    font-weight: var(--w-bold);
  }
</style>
