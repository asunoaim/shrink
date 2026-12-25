<script lang="ts">
  let {
    src,
    comparison,
    loop,
    oncompareerror,
    duration,
    currentTime = $bindable(0),
    paused = $bindable(true),
    onerror,
  }: {
    src: string;
    loop?: { start: number; end: number };
    /** `offset` is where this clip begins inside the compared file. */
    comparison: { src: string; start: number; end: number; offset: number; before: string; after: string } | null;
    oncompareerror: () => void;
    duration: number;
    currentTime?: number;
    paused?: boolean;
    onerror?: () => void;
  } = $props();

  let video: HTMLVideoElement | undefined = $state();
  let output: HTMLVideoElement | undefined = $state();
  let divider = $state(50);
  let pendingSeek: number | null = null;

  function sync() {
    if (!comparison || !output || !video || !output.readyState) return;
    const t = video.currentTime - comparison.start + comparison.offset;
    const delta = Math.abs(output.currentTime - t);
    if (!output.seeking && delta > (video.paused ? 0.001 : 0.08)) output.currentTime = Math.max(0, t);
    if (video.paused) output.pause();
    else if (output.paused && !output.ended) output.play().catch(() => {});
  }

  // Smooth 60+ fps playhead readout while playing without two-way bind:currentTime fighting seeks.
  $effect(() => {
    if (!video || paused) return;
    let raf = 0;
    const tick = () => {
      if (video && !video.seeking && pendingSeek === null) {
        currentTime = video.currentTime;
      }
      if (!paused) raf = requestAnimationFrame(tick);
    };
    raf = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(raf);
  });

  $effect(() => {
    if (!video) return;
    if (loop && video.ended) return;
    if (loop && !paused && (currentTime >= loop.end || currentTime < loop.start - 0.001)) {
      seek(loop.start);
    }
    if (!comparison) return;
    if (currentTime >= comparison.end || currentTime < comparison.start - 0.001) {
      pause();
      seek(comparison.start);
    }
    void paused;
    sync();
  });

  function onTimeUpdate() {
    if (!video || video.seeking || pendingSeek !== null) return;
    currentTime = video.currentTime;
  }

  function onSeeked() {
    if (!video) return;
    if (pendingSeek !== null) {
      const next = pendingSeek;
      pendingSeek = null;
      if (Math.abs(video.currentTime - next) > 0.001) {
        video.currentTime = next;
        return;
      }
    }
    currentTime = video.currentTime;
    sync();
  }

  /** Frame-exact seek for stepping, clicks, jumps, and pointer release. */
  export function seek(t: number) {
    if (!video) return;
    const clamped = Math.min(Math.max(0, t), duration);
    pendingSeek = null;
    video.currentTime = clamped;
    currentTime = clamped;
  }

  /** Coalesced exact seek for continuous scrubbing so high-rate pointer events never stall the decoder
   *  or snap the playhead backward to an earlier keyframe. */
  export function scrub(t: number) {
    if (!video) return;
    const clamped = Math.min(Math.max(0, t), duration);
    currentTime = clamped;
    if (video.seeking) {
      pendingSeek = clamped;
      return;
    }
    pendingSeek = null;
    video.currentTime = clamped;
  }

  export function toggle() {
    if (!video) return;
    if (video.paused) {
      if (loop && (currentTime < loop.start || currentTime >= loop.end)) seek(loop.start);
      video.play().catch(() => {});
    } else video.pause();
  }

  // At the end of the source the browser can pause before the next animation frame.
  function onEnded() {
    if (loop && video?.ended) {
      seek(loop.start);
      video.play().catch(() => {});
    }
  }

  export function pause() {
    video?.pause();
  }
</script>

<div class="stage">
  <!-- svelte-ignore a11y_media_has_caption -->
  <video
    bind:this={video}
    {src}
    muted={!!comparison}
    preload="auto"
    onloadstart={() => {
      paused = true;
      pendingSeek = null;
    }}
    onemptied={() => {
      paused = true;
      pendingSeek = null;
    }}
    onplay={() => (paused = false)}
    onpause={() => (paused = true)}
    onended={onEnded}
    ontimeupdate={onTimeUpdate}
    onseeked={onSeeked}
    onerror={() => onerror?.()}
    onclick={toggle}
  ></video>
  {#if comparison}
    <!-- the sound comes from the result, so a muted track stays muted here too -->
    <!-- svelte-ignore a11y_media_has_caption -->
    <video
      bind:this={output}
      src={comparison.src}
      playsinline
      onloadeddata={sync}
      onerror={oncompareerror}
      style:clip-path={`inset(0 0 0 ${divider}%)`}
    ></video>
    <div class="divider" style:left={divider + "%"}></div>
    <span class="original">{comparison.before}</span><span class="result">{comparison.after}</span>
    <input type="range" min="0" max="100" bind:value={divider} aria-label="Original visible on the left, percent" />
  {/if}
</div>

<style>
  .stage {
    position: relative;
    flex: 1;
    min-height: 0; /* geometry */
    border-radius: var(--r-xs);
    overflow: hidden;
    background: var(--stage);
  }
  video {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    object-fit: contain;
    display: block;
  }
  input {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    margin: 0;
    cursor: ew-resize;
    opacity: 0;
  }
  .stage:has(:focus-visible) {
    outline: 2px solid var(--text);
  }
  .divider {
    position: absolute;
    inset-block: 0;
    width: 2px;
    margin-left: -1px;
    background: var(--text);
    box-shadow: var(--shadow);
  }
  .divider::before {
    content: "";
    position: absolute;
    left: -4px; /* geometry */
    top: 50%;
    width: 10px; /* geometry */
    height: 36px; /* geometry */
    margin-top: -18px; /* geometry */
    border-radius: var(--s1);
    background: var(--text);
  }
  span {
    position: absolute;
    top: var(--s3);
    padding: var(--s1) var(--s2);
    border-radius: var(--s1);
    background: var(--hud-bg);
    font-size: var(--t-sm);
    font-weight: var(--w-bold);
  }
  .original {
    left: var(--s3);
  }
  .result {
    right: var(--s3);
  }
</style>
