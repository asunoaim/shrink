<script lang="ts">
  import { dropPicture, takePicture } from "$lib/frames";

  let {
    src,
    start,
    end,
    duration,
    strip,
    stripCount,
  }: { src: string; start: number; end: number; duration: number; strip: string | null; stripCount: number } = $props();

  let canvas: HTMLCanvasElement | undefined = $state();
  let ready = $state(false);
  const middle = $derived((start + end) / 2);
  const at = $derived(Math.min(stripCount - 1, Math.floor((middle / duration) * stripCount)));

  $effect(() => {
    const [target, file, time] = [canvas, src, middle];
    if (!target || !file) return;
    // wait until a drag on the timeline has settled
    const timer = setTimeout(() => takePicture(file, time, target, () => (ready = true)), 350);
    return () => {
      clearTimeout(timer);
      dropPicture(target);
    };
  });
</script>

<div
  class="picture"
  aria-hidden="true"
  style:background-image={strip ? `url("${strip}")` : undefined}
  style:background-size={`${stripCount * 100}% 100%`}
  style:background-position={`${(at / Math.max(1, stripCount - 1)) * 100}% 0`}
>
  <canvas bind:this={canvas} width="192" height="108" class:ready></canvas>
</div>

<style>
  .picture {
    height: 100%;
    background-color: var(--track);
  }
  canvas {
    display: block;
    width: 100%;
    height: 100%;
    object-fit: cover;
    opacity: 0;
  }
  .ready {
    opacity: 1;
  }
</style>
