<script lang="ts">
  let {
    src,
    comparison,
    oncompareerror,
    duration,
    currentTime = $bindable(0),
    paused = $bindable(true),
    onerror,
  }: {
    src: string;
    comparison: { src: string; start: number; end: number } | null;
    oncompareerror: () => void;
    duration: number;
    currentTime?: number;
    paused?: boolean;
    onerror?: () => void;
  } = $props();

  let video: HTMLVideoElement | undefined = $state();

  let output: HTMLVideoElement | undefined = $state();
  let divider = $state(50);
  function sync() {
    if (!comparison || !output || !video || !output.readyState) return;
    const t = video.currentTime - comparison.start;
    const delta = Math.abs(output.currentTime - t);
    if (!output.seeking && delta > (video.paused ? 0.001 : 0.08)) output.currentTime = Math.max(0, t);
    if (video.paused) output.pause();
    else if (output.paused && !output.ended) output.play().catch(() => {});
  }
  $effect(() => {
    if (!comparison || !video) return;
    if (currentTime >= comparison.end || currentTime < comparison.start - 0.001) {
      pause();
      seek(comparison.start);
    }
    void paused;
    sync();
  });

  export function seek(t: number) {
    if (!video) return;
    const clamped = Math.min(Math.max(0, t), duration);
    video.currentTime = clamped;
    currentTime = clamped;
  }

  export function toggle() {
    if (!video) return;
    if (video.paused) video.play();
    else video.pause();
  }

  export function pause() {
    video?.pause();
  }
</script>

<div class="stage">
  <!-- svelte-ignore a11y_media_has_caption -->
  <video bind:this={video} {src} bind:currentTime bind:paused preload="auto" onerror={() => onerror?.()} onclick={toggle}
  ></video>
  {#if comparison}
    <video
      bind:this={output}
      src={comparison.src}
      muted
      playsinline
      onloadeddata={sync}
      onerror={oncompareerror}
      style:clip-path={`inset(0 0 0 ${divider}%)`}
    ></video>
    <div class="divider" style:left={divider + "%"}></div>
    <span class="original">Source</span><span class="result">Compressed</span>
    <input type="range" min="0" max="100" bind:value={divider} aria-label="Source visible on the left, percent" />
  {/if}
</div>

<style>
  .stage {
    position: relative;
    flex: 1;
    min-height: 0; /* geometry */
    border-radius: var(--r-md);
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
    outline: 2px solid var(--accent);
  }
  .divider {
    position: absolute;
    inset-block: 0;
    width: 2px;
    background: var(--text);
  }
  .divider::before {
    content: "‹ ›";
    position: absolute;
    top: 50%;
    transform: translate(-50%, -50%);
    white-space: nowrap;
    border-radius: var(--r-pill);
    background: var(--text);
    color: var(--bg);
    padding: var(--s2);
    font-weight: var(--w-bold);
  }
  span {
    position: absolute;
    top: var(--s3);
    background: var(--hud-bg-hover);
    color: var(--hud-text);
    padding: var(--s1) var(--s2);
    border-radius: var(--r-sm);
  }
  .original {
    left: var(--s3);
  }
  .result {
    right: var(--s3);
  }
</style>
