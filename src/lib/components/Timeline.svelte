<script lang="ts">
  import { untrack } from "svelte";
  import { waveformPart } from "$lib/api";
  import { fmtExact, fmtTime } from "$lib/format";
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
    joined,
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
    /** All clips become one video, so all of them light up. */
    joined: boolean;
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
  const colour = (n: number) => `k${((n - 1) % 6) + 1}`;
  const lit = (id: number) => joined || activeId === id;

  /** Too narrow for film holes, or too narrow for anything but a coloured mark. */
  const NARROW = 26;
  const TINY = 14;
  const px = (seconds: number) => (seconds / view.span) * trackWidth;
  const size = (s: Section) => (px(s.end - s.start) < TINY ? "tiny" : px(s.end - s.start) < NARROW ? "narrow" : "");
  /** With the playhead on the edge of a clip, the edge is easier to grab than the line. */
  const onEdge = $derived(
    !locked && list.some((s) => Math.min(Math.abs(px(s.start - currentTime)), Math.abs(px(s.end - currentTime))) < 24),
  );
  /** The number of a tiny clip stands beside it, unless the next clip is in the way. */
  function numberSide(i: number): "in" | "right" | "left" | "none" {
    if (size(list[i]) !== "tiny") return "in";
    const next = list[i + 1];
    if (!next || px(next.start - list[i].end) >= 20) return "right";
    return activeId === list[i].id ? "left" : "none";
  }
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
    const plain = style.color;
    const colours = Array.from({ length: 6 }, (_, i) => style.getPropertyValue(`--clip-${i + 1}`).trim());
    // between the film edges, and clear of the number in a low track
    const low = cssH < 70;
    const top = cssH * (low ? 0.4 : 0.33);
    const innerH = cssH * (low ? 0.44 : 0.54);
    const n = peaks.length;
    const slot = ((span / n) * cssW) / view.span;
    // a few samples share one bar, so the bars stay apart when the whole recording is in view
    const group = Math.max(1, Math.ceil(3 / slot));
    const pitch = slot * group;
    const barW = Math.max(1, Math.min(pitch - 1, pitch * 0.68, 5));
    const first = Math.max(0, Math.floor(((view.start - start) / span) * n));
    const last = Math.min(n, Math.ceil(((view.start + view.span - start) / span) * n));
    const clips = list.map((s) => ({
      from: ((s.start - view.start) / view.span) * cssW,
      to: ((s.end - view.start) / view.span) * cssW,
      colour: colours[(s.number - 1) % 6],
      lit: lit(s.id),
      // room for the handles
      gap: px(s.end - s.start) < NARROW ? 0 : activeId === s.id || px(s.end - s.start) > 60 ? 11 : 5,
    }));

    for (let i = first - (first % group); i < last; i += group) {
      const x = i * slot - ((view.start - start) / view.span) * cssW;
      const mid = x + barW / 2;
      let clip;
      let hidden = false;
      for (const c of clips) {
        if (mid < c.from || mid > c.to) continue;
        if (!clip || c.lit) clip = c;
        if (mid - c.from < c.gap || c.to - mid < c.gap) hidden = true;
      }
      if (hidden) continue;
      let peak = 0;
      for (let k = i; k < Math.min(n, i + group); k++) peak = Math.max(peak, peaks[k]);
      const h = Math.max(2, innerH * Math.sqrt(peak / peakMax));
      ctx.fillStyle = clip ? clip.colour : plain;
      ctx.globalAlpha = clip && !clip.lit ? 0.78 : 1;
      ctx.beginPath();
      ctx.roundRect(x, top + (innerH - h) / 2, barW, h, barW / 2);
      ctx.fill();
    }
    ctx.globalAlpha = 1;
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

  // Dragging past the edge of a zoomed timeline keeps moving it, so a clip can outgrow the view.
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
  <div class="track" bind:this={track} role="group" aria-label="Clips" onpointerdown={onTrackDown}>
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

    {#each list as s, i (s.id)}
      {@const real = showActualStart ? actualStart(keyframes, s.start) : s.start}
      {@const side = numberSide(i)}
      {#if showActualStart && s.start - real > 0.05 && !size(s)}
        <div
          class="lead {colour(s.number)}"
          style:left={pct(real)}
          style:width={`calc(${width(s.start - real)} + 7px)`}
          title={`Original quality starts here, ${(s.start - real).toFixed(1)} s before your mark`}
        ></div>
      {/if}
      <div
        class="section {colour(s.number)} {size(s)}"
        class:selected={activeId === s.id}
        class:lit={lit(s.id)}
        style:left={pct(s.start)}
        style:width={width(s.end - s.start)}
        role="button"
        tabindex={tabStop === s.id ? 0 : -1}
        data-highlight={s.id}
        aria-pressed={activeId === s.id}
        aria-label={`Clip ${s.number}, ${fmtTime(s.start)} to ${fmtTime(s.end)}`}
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
        {#if side !== "none"}
          <b
            class="number {side}"
            style:left={side === "in" ? `calc(${(Math.max(0, view.start - s.start) / (s.end - s.start)) * 100}% + 9px)` : undefined}
            >{s.number}</b
          >
        {/if}
        {#if !locked}
          <span class="edge start" role="presentation" onpointerdown={(e) => onEdgeDown(e, s, "start")}></span>
          <span class="edge end" role="presentation" onpointerdown={(e) => onEdgeDown(e, s, "end")}></span>
        {/if}
      </div>
    {/each}

    {#if drag?.kind === "draw" && drag.moved}
      {@const from = Math.min(drag.from, drag.to)}
      <div
        class="section drawing lit {colour(list.filter((s) => s.start < from).length + 1)}"
        style:left={pct(from)}
        style:width={width(Math.abs(drag.to - drag.from))}
      ></div>
    {/if}

    {#if pendingIn !== null}
      <div class="pending" style:left={pct(pendingIn)} title="Start marked. Press O to set the end."></div>
    {/if}
  </div>

  {#if zoomed}
    <div class="overview" role="presentation" title="Drag to move along the recording" onpointerdown={onOverviewDown}>
      {#each list as s (s.id)}
        <i class="mark {colour(s.number)}" style:left={ofAll(s.start)} style:width={ofAll(s.end - s.start)}></i>
      {/each}
      <i class="window" style:left={ofAll(view.start)} style:width={ofAll(view.span)}></i>
    </div>
  {/if}

  <span id="highlight-keys" hidden>Q and E go to the previous or next clip. Enter selects this one, Delete removes it.</span>

  {#if hover !== null && !drag}
    <div class="ghost" style:left={pct(hover)}><span>{view.span < 30 ? fmtExact(hover) : fmtTime(hover)}</span></div>
  {/if}

  <div class="playhead" class:away={!inView(view, currentTime)} style:left={inView(view, currentTime) ? pct(currentTime) : 0}>
    <span
      class="grab"
      class:short={onEdge}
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
    margin: 0 var(--s4);
    height: calc(var(--track-h) + 46px); /* geometry */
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
  /* where the zoomed part sits in the whole recording */
  .overview {
    position: absolute;
    top: calc(26px + var(--track-h)); /* geometry */
    left: 0;
    right: 0;
    height: 18px; /* geometry */
    cursor: grab;
  }
  .overview::before,
  .overview i {
    content: "";
    position: absolute;
    top: 7px; /* geometry */
    height: 6px; /* geometry */
    border-radius: 3px; /* geometry */
  }
  .overview::before {
    inset-inline: 0;
    background: var(--panel-2);
  }
  .overview .mark {
    min-width: 3px; /* geometry */
    background: var(--cl);
  }
  .overview .window {
    top: 5px; /* geometry */
    height: 10px; /* geometry */
    min-width: 14px; /* geometry */
    border-radius: var(--s1);
    box-shadow: 0 0 0 1.5px var(--text); /* geometry */
  }
  .track {
    position: relative;
    isolation: isolate;
    height: var(--track-h);
    border-radius: var(--r-sm);
    background: var(--track);
    cursor: crosshair;
  }
  /* the 6 px keeps the edges of clips usable */
  .zoomed .track {
    clip-path: inset(-30px -6px); /* geometry */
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
    inset: 8px 0; /* geometry */
    z-index: -2;
    background-size: 100% 100%;
    opacity: 0.6;
  }
  .tiles {
    display: flex;
    overflow: hidden;
  }
  .tiles i {
    flex: 1;
  }
  /*
   * A soft piece of film: thin coloured edges with small holes, open at the sides.
   * The selected clip is lit from behind, so its holes and sound glow. No outline.
   */
  .section {
    --edge: color-mix(in srgb, var(--cl) 24%, var(--track));
    --inside: color-mix(in srgb, var(--cl) 5%, transparent);
    --hole: var(--film-hole);
    position: absolute;
    top: 0;
    bottom: 0;
    min-width: 6px; /* geometry */
    border-radius: 7px; /* geometry */
    cursor: grab;
  }
  .section.lit {
    --edge: color-mix(in srgb, var(--cl) 30%, var(--track));
    --inside: color-mix(in srgb, var(--cl) 21%, transparent);
    --hole: color-mix(in srgb, var(--cl) 88%, white);
  }
  /* behind the sound, which is drawn in the clip's colour */
  .section::before,
  .section::after {
    content: "";
    position: absolute;
    z-index: -1;
    inset: 0;
    border-radius: inherit;
  }
  .section::before {
    background: linear-gradient(var(--edge) 8px, var(--inside) 8px calc(100% - 8px), var(--edge) calc(100% - 8px)); /* geometry */
  }
  .section::after {
    inset: 0 3px; /* geometry */
    background: var(--hole);
    mask:
      var(--film-holes) 0 2px / 11px 4px round no-repeat, /* geometry */
      var(--film-holes) 0 calc(100% - 2px) / 11px 4px round no-repeat; /* geometry */
  }
  .section.narrow {
    border-radius: var(--r-sm);
  }
  .section.tiny {
    border-radius: var(--r-xs);
  }
  .section.tiny::before {
    background: color-mix(in srgb, var(--cl) 55%, var(--track));
  }
  .section.tiny.lit::before {
    background: var(--cl);
  }
  .section.narrow::after,
  .section.tiny::after {
    display: none;
  }
  .section.drawing {
    pointer-events: none;
  }
  .number {
    position: absolute;
    top: 13px; /* geometry */
    color: var(--cl);
    font-size: var(--t-sm);
    font-weight: var(--w-bold);
    line-height: 1;
    pointer-events: none;
  }
  /* over pictures */
  .strip ~ .section .number.in {
    padding: 2px var(--s1);
    border-radius: var(--r-xs);
    background: var(--cl);
    color: var(--on-clip);
  }
  .narrow .number.in {
    left: 6px !important; /* geometry */
  }
  .number.right {
    left: calc(100% + 5px); /* geometry */
  }
  .number.left {
    right: calc(100% + 5px); /* geometry */
  }
  .edge {
    position: absolute;
    top: 0;
    bottom: 0;
    width: 18px; /* geometry */
    cursor: ew-resize;
  }
  .edge.start {
    left: -8px; /* geometry */
  }
  .edge.end {
    right: -8px; /* geometry */
  }
  .narrow .edge {
    width: 12px; /* geometry */
  }
  /* a tiny clip keeps its middle free for picking it up */
  .tiny .edge {
    width: 8px; /* geometry */
  }
  .edge::before {
    content: "";
    position: absolute;
    top: 50%;
    left: 12px; /* geometry */
    width: var(--s1);
    height: 26px; /* geometry */
    margin-top: -13px; /* geometry */
    border-radius: 2px;
    background: var(--cl);
    opacity: 0;
  }
  .edge.end::before {
    left: 2px;
  }
  .narrow .edge::before {
    left: 9px; /* geometry */
  }
  .narrow .edge.end::before {
    left: -1px;
  }
  .selected .edge::before,
  .edge:hover::before {
    opacity: 1;
  }
  .edge:hover::before {
    background: var(--text);
  }
  .tiny .edge::before {
    display: none;
  }
  /* original quality starts at the closest full picture, a little before the mark */
  .lead {
    position: absolute;
    z-index: -1;
    top: 0;
    bottom: 0;
    border-radius: 7px 0 0 7px; /* geometry */
    background: repeating-linear-gradient(
      135deg,
      color-mix(in srgb, var(--cl) 34%, var(--track)) 0 2px,
      transparent 2px 6px /* geometry */
    );
  }
  .pending {
    position: absolute;
    top: 0;
    bottom: 0;
    width: 2px; /* geometry */
    background: var(--muted-hi);
    pointer-events: none;
  }
  .playhead {
    position: absolute;
    top: 19px; /* geometry */
    height: calc(var(--track-h) + 10px); /* geometry */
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
  .grab.short {
    bottom: calc(var(--track-h) + 2px);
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
    background: var(--key-hi);
    padding: var(--s1) var(--s2);
    border-radius: var(--r-sm);
    white-space: nowrap;
  }
</style>
