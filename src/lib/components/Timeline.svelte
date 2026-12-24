<script lang="ts">
  import { untrack } from "svelte";
  import { waveformPart } from "$lib/api";
  import { fmtClock, fmtExact, fmtTime } from "$lib/format";
  import { addSection, moveSection, numbered, resizeSection, type Edge, type Section } from "$lib/sections";
  import { actualStart, wheelNotches, wheelSeconds } from "$lib/slider";
  import { follow, fullView, inView, isZoomed, pan, tickTimes, zoomAt, type View } from "$lib/zoom";

  let {
    path,
    duration,
    currentTime,
    playing,
    onseek,
    onscrub,
    activeId,
    peaks,
    hasSound,
    showWave,
    thumbs,
    thumbCount,
    keyframes,
    showActualStart,
    pendingIn,
    oneditstart,
    oneditend,
    onpick,
    ontooshort,
    locked,
    sections = $bindable([]),
    selected = $bindable(null),
    zoomed = $bindable(false),
    waveReady = $bindable(false),
  }: {
    path: string;
    duration: number;
    currentTime: number;
    playing: boolean;
    onseek: (t: number) => void;
    onscrub?: (t: number) => void;
    activeId?: number;
    peaks: number[];
    hasSound: boolean;
    showWave: boolean;
    thumbs: string | null;
    thumbCount: number;
    keyframes: number[];
    showActualStart: boolean;
    pendingIn: number | null;
    oneditstart: () => void;
    oneditend: () => void;
    /** A highlight chosen with the keyboard or a screen reader. */
    onpick: (s: Section) => void;
    ontooshort: () => void;
    locked: boolean;
    sections?: Section[];
    selected?: number | null;
    zoomed?: boolean;
    waveReady?: boolean;
  } = $props();

  type Drag =
    | { kind: "scrub" }
    | { kind: "pan"; grab: number }
    | { kind: "draw"; from: number; to: number; x0: number; moved: boolean }
    | { kind: "move"; id: number; t0: number; base: Section[]; x0: number; moved: boolean }
    | { kind: "resize"; id: number; edge: Edge };

  let track: HTMLDivElement | undefined = $state();
  let waveCanvas: HTMLCanvasElement | undefined = $state();
  let trackRect: DOMRect | null = null;
  let trackWidth = $state(0);
  let drag: Drag | null = $state(null);
  /** Time under the mouse, for the hover preview line. */
  let hover: number | null = $state(null);
  let scrubRaf = 0;
  let queuedScrubTime: number | null = null;

  // svelte-ignore state_referenced_locally (the page makes a new timeline for each recording)
  let view: View = $state.raw(fullView(duration));
  $effect(() => {
    zoomed = isZoomed(view, duration);
  });

  const pct = (t: number) => `${((t - view.start) / view.span) * 100}%`;
  const width = (seconds: number) => `${(seconds / view.span) * 100}%`;
  const ofAll = (seconds: number) => `${(seconds / duration) * 100}%`;
  const ticks = $derived(tickTimes(view));

  /** Finer peaks for the stretch on screen and a bit around it. */
  let part = $state.raw<{ start: number; span: number; peaks: number[] } | null>(null);
  const PART_VIEW = 120;
  const partFits = $derived(
    !!part &&
      zoomed &&
      view.start >= part.start - 0.01 &&
      view.start + view.span <= part.start + part.span + 0.01 &&
      part.span <= view.span * 4,
  );
  $effect(() => {
    if (!zoomed || !hasSound || !showWave || partFits || view.span > PART_VIEW) return;
    const start = Math.max(0, view.start - view.span / 2);
    const span = Math.min(view.span * 2, duration - start);
    const timer = setTimeout(() => {
      waveformPart(path, start, span)
        .then((values) => {
          if (values.length) part = { start, span, peaks: values };
        })
        .catch(() => {});
    }, 120);
    return () => clearTimeout(timer);
  });
  const wave = $derived(
    // no overall waveform means a silent recording, or one over 30 minutes long
    partFits && part && (peaks.length || part.peaks.some(Boolean))
      ? part
      : { start: 0, span: duration, peaks },
  );
  const peakMax = $derived(Math.max(1, ...peaks, ...wave.peaks));
  $effect(() => {
    waveReady = wave.peaks.length > 0;
  });

  /** Zoomed in, pictures keep their shape instead of stretching. */
  const tiles = $derived.by(() => {
    if (!zoomed || !trackWidth) return [];
    const n = Math.max(1, Math.round(trackWidth / 82));
    return Array.from({ length: n }, (_, i) => {
      const at = Math.floor(((view.start + ((i + 0.5) / n) * view.span) / duration) * thumbCount);
      return `${(Math.min(thumbCount - 1, at) / Math.max(1, thumbCount - 1)) * 100}% 0`;
    });
  });

  // Turn the page when playback runs off the edge, or when anything else moves the playhead.
  // Looking around elsewhere while it plays is left alone.
  let lastTime = 0;
  $effect(() => {
    const t = currentTime;
    untrack(() => {
      if (!drag && (!playing || inView(view, lastTime) || Math.abs(t - lastTime) > 1)) {
        view = follow(view, t, duration);
      }
      lastTime = t;
    });
  });

  /** 1 = closer, -1 = further away, 0 = the whole recording. */
  export function zoom(dir: 1 | -1 | 0) {
    if (dir === 0) view = fullView(duration);
    else {
      const anchor = inView(view, currentTime) ? currentTime : view.start + view.span / 2;
      view = zoomAt(view, dir > 0 ? 2 : 0.5, anchor, duration);
    }
  }
  const list = $derived(numbered(sections));
  /** All highlights together are one Tab stop. Q and E move between them. */
  let focused: number | null = $state(null);
  const tabStop = $derived(focused ?? activeId ?? list[0]?.id);

  // Cache track bounds on resize so pointermove never forces synchronous layout reflow.
  $effect(() => {
    const el = track;
    if (!el) return;
    const update = () => {
      trackRect = el.getBoundingClientRect();
      trackWidth = trackRect.width;
    };
    update();
    const ro = new ResizeObserver(update);
    ro.observe(el);
    return () => {
      ro.disconnect();
      if (scrubRaf) {
        cancelAnimationFrame(scrubRaf);
        scrubRaf = 0;
      }
    };
  });

  // Render the waveform bars on one HiDPI canvas instead of hundreds of DOM nodes.
  $effect(() => {
    const canvas = waveCanvas;
    const { peaks, start, span } = wave;
    if (!canvas || !peaks.length || trackWidth <= 0) return;
    const rect = canvas.getBoundingClientRect();
    const cssW = Math.max(1, rect.width || trackWidth);
    const cssH = Math.max(1, rect.height || 58);
    const dpr = Math.min(window.devicePixelRatio || 1, 3);
    const pxW = Math.round(cssW * dpr);
    const pxH = Math.round(cssH * dpr);
    if (canvas.width !== pxW || canvas.height !== pxH) {
      canvas.width = pxW;
      canvas.height = pxH;
    }
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, cssW, cssH);

    const style = getComputedStyle(canvas);
    const color = style.color || style.getPropertyValue("--muted").trim();
    const padTop = 16;
    const padBottom = 4;
    const innerH = Math.max(4, cssH - padTop - padBottom);
    const n = peaks.length;
    const slot = ((span / n) * cssW) / view.span;
    const barW = Math.max(1, slot - (slot < 2 ? 0 : 1));
    const first = Math.max(0, Math.floor(((view.start - start) / span) * n));
    const last = Math.min(n, Math.ceil(((view.start + view.span - start) / span) * n));

    ctx.fillStyle = color;
    for (let i = first; i < last; i++) {
      const ratio = Math.max(0.04, Math.sqrt(peaks[i] / peakMax));
      const h = innerH * ratio;
      const x = i * slot - ((view.start - start) / view.span) * cssW;
      const y = padTop + (innerH - h) / 2;
      ctx.fillRect(x, y, barW, h);
    }
  });

  function scheduleScrub(t: number) {
    queuedScrubTime = t;
    if (scrubRaf) return;
    scrubRaf = requestAnimationFrame(() => {
      scrubRaf = 0;
      if (queuedScrubTime !== null) {
        const next = queuedScrubTime;
        queuedScrubTime = null;
        (onscrub ?? onseek)(next);
      }
    });
  }

  function flushExactSeek(t: number) {
    queuedScrubTime = null;
    if (scrubRaf) {
      cancelAnimationFrame(scrubRaf);
      scrubRaf = 0;
    }
    onseek(t);
  }

  function timeAt(e: { clientX: number }): number {
    const r = trackRect ?? track!.getBoundingClientRect();
    const across = Math.min(1, Math.max(0, (e.clientX - r.left) / r.width));
    return view.start + across * view.span;
  }

  // Dragging past the edge of a zoomed timeline keeps moving it, so a highlight can outgrow the view.
  let edgeRaf = 0;
  let pointerX = 0;
  function edgePan() {
    edgeRaf = 0;
    if (!drag || drag.kind === "pan" || !zoomed || !trackRect) return;
    const past = pointerX < trackRect.left ? pointerX - trackRect.left : Math.max(0, pointerX - trackRect.right);
    if (past) {
      view = pan(view, (Math.max(-20, Math.min(20, past)) / 20) * view.span * 0.02, duration);
      dragTo(pointerX);
    }
    edgeRaf = requestAnimationFrame(edgePan);
  }
  $effect(() => () => cancelAnimationFrame(edgeRaf));

  function onOverviewDown(e: PointerEvent) {
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
    const t = ((e.clientX - r.left) / r.width) * duration;
    if (!inView(view, t)) view = pan(view, t - (view.start + view.span / 2), duration);
    begin(e, { kind: "pan", grab: t - view.start });
  }

  function begin(e: PointerEvent, d: Drag) {
    if (e.button !== 0) return;
    e.stopPropagation();
    if (track) trackRect = track.getBoundingClientRect();
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    if (d.kind !== "scrub" && d.kind !== "pan") oneditstart();
    drag = d;
    pointerX = e.clientX;
    if (zoomed && !edgeRaf) edgeRaf = requestAnimationFrame(edgePan);
  }

  function onScrubDown(e: PointerEvent) {
    begin(e, { kind: "scrub" });
    scheduleScrub(timeAt(e));
  }

  function onTrackDown(e: PointerEvent) {
    if (track) trackRect = track.getBoundingClientRect();
    const t = timeAt(e);
    if (locked) return onScrubDown(e);
    begin(e, { kind: "draw", from: t, to: t, x0: e.clientX, moved: false });
  }

  function onSectionDown(e: PointerEvent, s: Section) {
    if (e.button !== 0) return;
    if (locked) {
      selected = s.id;
      return onScrubDown(e);
    }
    if (track) trackRect = track.getBoundingClientRect();
    begin(e, { kind: "move", id: s.id, t0: timeAt(e), base: sections, x0: e.clientX, moved: false });
    selected = s.id;
  }

  function onEdgeDown(e: PointerEvent, s: Section, edge: Edge) {
    if (locked || e.button !== 0) return;
    begin(e, { kind: "resize", id: s.id, edge });
    selected = s.id;
  }

  function onWheel(e: WheelEvent) {
    // Windows turns Shift + wheel into sideways scrolling
    const delta = e.deltaY || (e.shiftKey ? e.deltaX : 0);
    if (e.ctrlKey) {
      // a touchpad pinch arrives as Ctrl + wheel too
      e.preventDefault();
      if (track) trackRect = track.getBoundingClientRect();
      view = zoomAt(view, 1.5 ** -wheelNotches(delta, e.deltaMode), timeAt(e), duration);
    } else if (!e.shiftKey && Math.abs(e.deltaX) > Math.abs(e.deltaY)) {
      if (!zoomed) return;
      e.preventDefault();
      view = pan(view, (e.deltaX / Math.max(1, trackWidth)) * view.span, duration);
    } else if (delta) {
      e.preventDefault();
      onseek(currentTime + wheelSeconds(wheelNotches(delta, e.deltaMode), e.shiftKey));
    }
  }

  function onMove(e: PointerEvent) {
    const t = timeAt(e);
    hover = drag?.kind === "scrub" ? null : t;
    pointerX = e.clientX;
    if (drag) dragTo(e.clientX);
  }

  function dragTo(clientX: number) {
    if (!drag) return;
    const t = timeAt({ clientX });
    switch (drag.kind) {
      case "pan": {
        const r = trackRect ?? track!.getBoundingClientRect();
        const at = ((clientX - r.left) / r.width) * duration;
        view = pan(view, at - drag.grab - view.start, duration);
        break;
      }
      case "scrub":
        scheduleScrub(t);
        break;
      case "draw":
        drag.to = t;
        drag.moved ||= Math.abs(clientX - drag.x0) > 4;
        break;
      case "move":
        // a sloppy click shouldn't shift the section
        drag.moved ||= Math.abs(clientX - drag.x0) > 6;
        if (drag.moved) sections = moveSection(drag.base, drag.id, t - drag.t0, duration);
        break;
      case "resize":
        sections = resizeSection(sections, drag.id, drag.edge, t, duration);
        scheduleScrub(t);
        break;
    }
  }

  function onUp(e: PointerEvent) {
    if (!drag) return;
    if (drag.kind === "scrub" || drag.kind === "resize") {
      flushExactSeek(timeAt(e));
    } else if (drag.kind === "draw") {
      if (drag.moved) {
        const before = sections.length;
        sections = addSection(sections, drag.from, drag.to, duration);
        if (sections.length > before) selected = sections[sections.length - 1].id;
        else ontooshort();
      } else {
        selected = null;
        onseek(timeAt(e));
      }
    } else if (drag.kind === "move" && !drag.moved) {
      // a click on a section selects it and puts the playhead where you clicked (Q/E jump to starts)
      onseek(timeAt(e));
    }
    if (drag.kind !== "scrub" && drag.kind !== "pan") oneditend();
    drag = null;
  }
</script>

<div
  class="timeline"
  class:scrubbing={drag?.kind === "scrub" || drag?.kind === "pan"}
  class:zoomed
  role="presentation"
  onpointermove={onMove}
  onpointerup={onUp}
  onpointercancel={onUp}
  onpointerleave={() => (hover = null)}
  onwheel={onWheel}
>
  <div
    class="ruler"
    role="presentation"
    onpointerdown={onScrubDown}
    title="Drag to scrub · mouse wheel skips 1 s (Shift: 5 s) · Ctrl + wheel zooms"
  >
    {#each ticks as t}
      <span
        class="tick"
        class:first={t - view.start < view.span * 0.02}
        class:last={view.start + view.span - t < view.span * 0.02}
        style:left={pct(t)}>{view.span < 10 ? fmtTime(t) : fmtTime(t).replace(/\.\d$/, "")}</span
      >
    {/each}
  </div>
  {#if zoomed}
    <div class="overview" role="presentation" title="Drag to move along the recording" onpointerdown={onOverviewDown}>
      {#each sections as s (s.id)}
        <i class="mark" style:left={ofAll(s.start)} style:width={ofAll(s.end - s.start)}></i>
      {/each}
      <i class="window" style:left={ofAll(view.start)} style:width={ofAll(view.span)}></i>
    </div>
  {/if}

  <div class="track" bind:this={track} role="group" aria-label="Highlights" onpointerdown={onTrackDown}>
    {#if showWave && wave.peaks.length}
      <canvas class="wave" bind:this={waveCanvas} aria-hidden="true"></canvas>
    {:else if zoomed && thumbs}
      <div class="strip tiles">
        {#each tiles as position}
          <i
            style:background-image={`url("${thumbs}")`}
            style:background-size={`${thumbCount * 100}% 100%`}
            style:background-position={position}
          ></i>
        {/each}
      </div>
    {:else}
      <div class="strip" style:background-image={thumbs ? `url("${thumbs}")` : "none"}></div>
    {/if}

    {#each list as s (s.id)}
      {@const real = showActualStart ? actualStart(keyframes, s.start) : s.start}
      {#if showActualStart && s.start - real > 0.05}
        <div
          class="lead"
          style:left={pct(real)}
          style:width={width(s.start - real)}
          title="Lossless cuts start at the closest point before your mark"
        >
          <span class="lead-label">starts {fmtClock(real)}</span>
        </div>
      {/if}
      <div
        class="section"
        class:selected={activeId === s.id}
        style:left={pct(s.start)}
        style:width={width(s.end - s.start)}
        role="button"
        tabindex={tabStop === s.id ? 0 : -1}
        data-highlight={s.id}
        aria-pressed={activeId === s.id}
        aria-label={`Highlight ${s.number}, ${fmtTime(s.start)} to ${fmtTime(s.end)}`}
        aria-describedby="highlight-keys"
        onfocus={() => {
          focused = s.id;
          view = follow(view, s.start, duration);
        }}
        onblur={() => (focused = null)}
        onclick={(e) => e.detail === 0 && onpick(s)}
        onkeydown={(e) => e.key === "Enter" && onpick(s)}
        onpointerdown={(e) => onSectionDown(e, s)}
      >
        <i
          class="badge"
          style:left={`calc(${(Math.max(0, view.start - s.start) / (s.end - s.start)) * 100}% + 6px)`}>{s.number}</i
        >
        <span class="edge start" role="presentation" onpointerdown={(e) => onEdgeDown(e, s, "start")}></span>
        <span class="edge end" role="presentation" onpointerdown={(e) => onEdgeDown(e, s, "end")}></span>
      </div>
    {/each}

    {#if drag?.kind === "draw" && drag.moved}
      <div
        class="section drawing"
        style:left={pct(Math.min(drag.from, drag.to))}
        style:width={width(Math.abs(drag.to - drag.from))}
      ></div>
    {/if}

    {#if pendingIn !== null}
      <div class="pending" style:left={pct(pendingIn)} title="Start marked. Press O to set the end."></div>
    {/if}
  </div>

  <span id="highlight-keys" hidden>Q and E go to the previous or next highlight. Enter selects this one, Delete removes it.</span>

  {#if hover !== null && !drag}
    <div class="ghost" style:left={pct(hover)}><span>{view.span < 30 ? fmtExact(hover) : fmtTime(hover)}</span></div>
  {/if}

  <div class="playhead" class:away={!inView(view, currentTime)} style:left={inView(view, currentTime) ? pct(currentTime) : 0}>
    <span
      class="grab"
      role="slider"
      tabindex="0"
      aria-label="Playhead"
      aria-valuemin={0}
      aria-valuemax={duration}
      aria-valuenow={currentTime}
      aria-valuetext={fmtTime(currentTime)}
      onpointerdown={onScrubDown}
    ></span>
  </div>
</div>

<style>
  .timeline {
    position: relative;
    margin: 0 var(--s1) var(--s4);
  }
  .ruler {
    position: relative;
    height: 26px; /* geometry */
    cursor: grab;
    border-radius: var(--r-sm);
  }
  .ruler:hover {
    background: var(--tint);
  }
  .scrubbing,
  .scrubbing * {
    cursor: grabbing !important;
  }
  .tick {
    position: absolute;
    top: 6px; /* geometry */
    transform: translateX(-50%);
    font-size: var(--t-xs);
    color: var(--muted);
    font-variant-numeric: tabular-nums;
    pointer-events: none;
  }
  .tick.last {
    transform: translateX(-100%);
  }
  .tick.first {
    transform: none;
  }
  .zoomed .tick {
    top: 9px; /* geometry */
  }
  .overview {
    position: absolute;
    top: 0;
    left: 0;
    right: 0;
    height: 9px; /* geometry */
    cursor: grab;
  }
  .overview::before,
  .overview i {
    content: "";
    position: absolute;
    top: 2px; /* geometry */
    height: 5px; /* geometry */
    border-radius: var(--r-pill);
  }
  .overview::before {
    inset-inline: 0;
    background: var(--panel-2);
  }
  .overview .mark {
    min-width: 2px; /* geometry */
    background: var(--accent);
  }
  .overview .window {
    top: 0;
    height: 9px; /* geometry */
    min-width: 12px; /* geometry */
    border: 1px solid var(--text);
    background: var(--tint);
  }
  .track {
    position: relative;
    height: 58px; /* geometry */
    cursor: crosshair;
  }
  /* the 6 px keeps edge handles and the start label usable */
  .zoomed .track {
    clip-path: inset(-30px -6px); /* geometry */
  }
  .track:has(.wave) {
    isolation: isolate;
    background: var(--panel);
    border-radius: var(--r-sm);
  }
  .wave {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    display: block;
    color: var(--muted);
    pointer-events: none;
  }
  .strip {
    position: absolute;
    inset: 6px 0; /* geometry */
    border-radius: var(--r-md);
    background-color: var(--panel-2);
    background-size: 100% 100%;
    opacity: 0.55;
  }
  .tiles {
    display: flex;
    overflow: hidden;
  }
  .tiles i {
    flex: 1;
  }
  .section {
    position: absolute;
    top: 2px; /* geometry */
    bottom: 2px; /* geometry */
    border-radius: var(--r-md);
    border: 1px solid var(--muted-hi);
    background: var(--tint);
    cursor: grab;
    min-width: 6px; /* geometry */
  }
  .section.selected {
    background: var(--accent-strong);
    border: 2px solid var(--accent);
    border-inline-width: var(--r-sm);
  }
  /* Only the tint goes behind the bars. Keep borders and handles in front. */
  .wave ~ .section {
    background: none;
  }
  .wave ~ .section::before {
    content: "";
    position: absolute;
    inset: 0;
    z-index: -1;
    border-radius: inherit;
    background: var(--tint);
  }
  .wave ~ .section.selected::before {
    background: color-mix(in srgb, var(--accent) 8%, transparent);
  }
  .section.drawing {
    border-style: dashed;
    pointer-events: none;
  }
  .section:not(.selected) .badge {
    background: var(--panel-2);
    color: var(--text);
  }
  .badge {
    position: absolute;
    top: 2px; /* geometry */
    font-style: normal;
    font-size: var(--t-xs);
    font-weight: var(--w-bold);
    background: var(--accent);
    color: var(--on-accent);
    padding: var(--s1) var(--s2);
    border-radius: var(--r-pill);
    pointer-events: none;
  }
  .edge {
    position: absolute;
    top: 0;
    bottom: 0;
    width: 10px; /* geometry */
    cursor: ew-resize;
  }
  .edge.start {
    left: -6px; /* geometry */
  }
  .edge.end {
    right: -6px; /* geometry */
  }
  .lead {
    position: absolute;
    top: 10px; /* geometry */
    bottom: 10px; /* geometry */
    border-top: 2px dashed var(--accent);
    border-bottom: 2px dashed var(--accent);
    border-left: 2px dashed var(--accent);
    border-radius: var(--r-sm) 0 0 var(--r-sm);
    opacity: 0.75;
    pointer-events: none;
  }
  .lead-label {
    position: absolute;
    bottom: -24px; /* geometry */
    left: 0;
    font-size: var(--t-xs);
    color: var(--muted);
    white-space: nowrap;
  }
  .pending {
    position: absolute;
    top: 0;
    bottom: 0;
    width: 2px; /* geometry */
    background: var(--accent);
    pointer-events: none;
  }
  .playhead {
    position: absolute;
    top: 22px; /* geometry */
    bottom: -2px; /* geometry */
    width: 2px; /* geometry */
    margin-left: -1px; /* geometry */
    background: var(--text);
    pointer-events: none;
    z-index: 3;
  }
  .playhead.away {
    visibility: hidden;
  }
  /* big, forgiving grab zone: the knob plus a wide strip down the whole timeline */
  .grab {
    position: absolute;
    top: -5px; /* geometry */
    bottom: 0;
    left: -12px; /* geometry */
    width: 26px; /* geometry */
    pointer-events: auto;
    cursor: grab;
  }
  .grab::before {
    content: "";
    position: absolute;
    top: 0;
    left: 6px; /* geometry */
    width: 14px; /* geometry */
    height: var(--s3);
    clip-path: polygon(0 0, 100% 0, 50% 100%); /* geometry */
    background: var(--text);
    box-shadow: var(--shadow);
  }
  .grab:hover::before,
  .scrubbing .grab::before {
    box-shadow:
      0 0 0 var(--s1) var(--knob-halo),
      var(--shadow); /* geometry */
  }
  .ghost {
    position: absolute;
    top: 4px; /* geometry */
    bottom: 0;
    width: 1px; /* geometry */
    background: var(--ghost-line);
    pointer-events: none;
    z-index: 2;
  }
  .ghost span {
    position: absolute;
    top: -20px; /* geometry */
    left: 50%;
    transform: translateX(-50%);
    font-size: var(--t-xs);
    font-variant-numeric: tabular-nums;
    background: var(--panel-2);
    border: 1px solid var(--line);
    padding: var(--s1) var(--s2);
    border-radius: var(--r-sm);
    white-space: nowrap;
  }
</style>
