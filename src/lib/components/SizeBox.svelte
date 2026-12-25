<script lang="ts">
  import { COMMON_SIZES, limitLabel, parseSize, type Limit } from "$lib/limit";

  // Type a size, or pick a common one from the arrow. null means Original.
  let {
    id,
    name,
    limit,
    onpick,
  }: { id: string; name: string; limit: Pick<Limit, "mode" | "targetMb">; onpick: (mb: number | null) => void } = $props();

  let input: HTMLInputElement | undefined = $state();
  let list: HTMLDivElement | undefined = $state();
  const label = $derived(limitLabel(limit));
  const options = [...COMMON_SIZES, null];
  const isOn = (mb: number | null) => (mb === null ? limit.mode === "original" : limit.mode === "shrink" && limit.targetMb === mb);

  function commit() {
    if (!input) return;
    const size = input.value === label ? undefined : parseSize(input.value);
    if (size !== undefined) onpick(size);
    // the same size typed another way leaves the label unchanged, so write it back here
    input.value = size === undefined ? label : size === null ? "Original" : limitLabel({ mode: "shrink", targetMb: size });
  }

  function onListKey(e: KeyboardEvent) {
    const step = { ArrowDown: 1, ArrowUp: -1 }[e.key];
    if (!step) return;
    e.preventDefault();
    const all = [...(list?.querySelectorAll("button") ?? [])];
    all[(all.indexOf(document.activeElement as HTMLButtonElement) + step + all.length) % all.length]?.focus();
  }
</script>

<div class="field" style:anchor-name={`--${id}`}>
  <input
    bind:this={input}
    aria-label={`${name} in MB`}
    value={label}
    spellcheck="false"
    autocomplete="off"
    onfocus={(e) => e.currentTarget.select()}
    onchange={commit}
    onkeydown={(e) => {
      if (e.key === "Enter") e.currentTarget.blur();
      if (e.key === "Escape") {
        e.currentTarget.value = label;
        e.currentTarget.blur();
        e.stopPropagation();
      }
    }}
  />
  <button popovertarget={id} aria-haspopup="menu" aria-label="Common sizes" title="Common sizes">
    <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m6 9 6 6 6-6" /></svg>
  </button>
</div>
<div
  {id}
  class="menu"
  role="menu"
  tabindex="-1"
  aria-label={name}
  popover="auto"
  bind:this={list}
  onkeydown={onListKey}
  ontoggle={(e) =>
    e.newState === "open" && (list?.querySelector<HTMLElement>('[aria-checked="true"]') ?? list?.querySelector("button"))?.focus()}
  style:position-anchor={`--${id}`}
  style:width="anchor-size(width)"
>
  {#each options as mb (mb)}
    <button
      role="menuitemradio"
      aria-checked={isOn(mb)}
      onclick={() => {
        onpick(mb);
        list?.hidePopover();
      }}>{mb === null ? "Original" : `${mb} MB`}</button
    >
  {/each}
</div>

<style>
  .field {
    display: flex;
    align-items: center;
    flex: none;
    width: 112px; /* geometry */
    height: 30px; /* geometry */
    border-radius: var(--r-sm);
    background: var(--field);
    box-shadow: inset 0 0 0 1px var(--field-line);
  }
  .field:hover,
  .field:focus-within {
    box-shadow: inset 0 0 0 1px var(--muted);
  }
  input {
    flex: 1;
    width: 100%;
    min-width: 0;
    height: 100%;
    padding: 0 0 0 10px; /* geometry */
    border: none;
    outline: none;
    background: none;
    color: var(--text);
    font: inherit;
    font-size: var(--t-md);
    font-weight: var(--w-bold);
    user-select: text;
  }
  .field button {
    display: grid;
    place-items: center;
    flex: none;
    width: 30px; /* geometry */
    height: 30px; /* geometry */
    padding: 0;
    border: none;
    background: none;
    color: var(--muted-hi);
  }
  .field button:hover {
    color: var(--text);
  }
  @media (max-width: 880px), (max-height: 640px) { /* geometry */
    .field {
      width: 94px; /* geometry */
    }
    .field button {
      width: 26px; /* geometry */
    }
  }
</style>
