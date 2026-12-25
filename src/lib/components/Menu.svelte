<script lang="ts">
  import type { Snippet } from "svelte";

  // A key that opens a short list. Arrow keys move through it, Escape closes it.
  let {
    id,
    name,
    label,
    value,
    disabled = false,
    title,
    width = 190,
    children,
  }: {
    id: string;
    /** What is being chosen, for screen readers. */
    name: string;
    label: string;
    value?: Snippet;
    disabled?: boolean;
    title?: string;
    width?: number;
    children: Snippet<[close: () => void]>;
  } = $props();

  let list: HTMLDivElement | undefined = $state();
  const close = () => list?.hidePopover();

  const items = () => [...(list?.querySelectorAll<HTMLElement>("button") ?? [])];
  function onToggle(e: ToggleEvent) {
    if (e.newState !== "open") return;
    (list?.querySelector<HTMLElement>('[aria-checked="true"]') ?? items()[0])?.focus();
  }
  function onKey(e: KeyboardEvent) {
    const step = { ArrowDown: 1, ArrowUp: -1 }[e.key];
    if (!step) return;
    e.preventDefault();
    const all = items();
    all[(all.indexOf(document.activeElement as HTMLElement) + step + all.length) % all.length]?.focus();
  }
</script>

<button
  class="btn"
  {disabled}
  {title}
  popovertarget={id}
  aria-haspopup="menu"
  aria-label={`${name}: ${label}`}
  style:anchor-name={`--${id}`}
>
  <span class="text">{#if value}{@render value()}{:else}{label}{/if}</span>
  <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m6 9 6 6 6-6" /></svg>
</button>
<div
  {id}
  class="menu"
  role="menu"
  tabindex="-1"
  aria-label={name}
  popover="auto"
  bind:this={list}
  ontoggle={onToggle}
  onkeydown={onKey}
  style:position-anchor={`--${id}`}
  style:width={`${width}px`}
>
  {@render children(close)}
</div>

<style>
  .btn {
    min-width: 0;
    max-width: 100%;
    flex-shrink: 1;
  }
  .text {
    overflow: hidden;
    text-overflow: ellipsis;
  }
</style>
