<script lang="ts" module>
  export type Phase = "idle" | "exporting" | "done";
  /** What saving did to one clip, or to the joined video. */
  export type SaveState =
    | { kind: "waiting" | "cancelled" }
    | { kind: "running"; fraction: number }
    | { kind: "done"; size: string }
    | { kind: "failed"; error: string; detail: string };
  export type Note = { text: string; warn?: boolean };
  export type Item = {
    /** "9.2 MB" once the file exists, "~9.2 MB" before that. */
    size: string;
    notes: Note[];
    copy: "idle" | "busy" | "copied";
    save: SaveState | null;
  };
  export type Row = Item & { id: number; number: number; start: number; end: number };
</script>

<script lang="ts">
  import type { AudioTrack, Format } from "$lib/api";
  import { fmtFormat, fmtLeft, fmtLength, fmtTime } from "$lib/format";
  import { limitLabel, limitToPos, posToMb, showMb, sliderTop, stepMb, type Limit } from "$lib/limit";
  import { radioKeys } from "$lib/radio-keys";
  import type { Choice } from "$lib/resolution";
  import ClipPicture from "./ClipPicture.svelte";
  import Menu from "./Menu.svelte";
  import SizeBox from "./SizeBox.svelte";

  let {
    rows,
    video,
    seconds,
    joined,
    activeId,
    duration,
    src,
    strip,
    stripCount,
    limit,
    formats,
    used,
    roomy,
    varies,
    source,
    hdr,
    slow,
    minMb,
    tooSmall,
    tracks,
    selectedTracks = $bindable([]),
    phase,
    saving,
    result,
    unsaved,
    job,
    canTakeOver,
    fraction,
    onjoin,
    onpick,
    oncopy,
    onlimit,
    onformat,
    onsave,
    onretry,
    onretryall,
    onstop,
    oncancel,
    onreveal,
    ondone,
  }: {
    rows: Row[];
    /** The joined video, when there is more than one clip. */
    video: Item;
    /** Length of all clips together. */
    seconds: number;
    joined: boolean;
    activeId?: number;
    duration: number;
    src: string;
    strip: string | null;
    stripCount: number;
    limit: Limit;
    formats: Choice[];
    used: Choice;
    /** The limit is above what the recording itself needs, so nothing has to give. */
    roomy: boolean;
    /** Automatic gives longer clips a lower picture than shorter ones. */
    varies: boolean;
    source: Format;
    hdr: boolean;
    /** Shrinking runs on the processor. */
    slow: boolean;
    /** Smallest size that still works for the longest clip, or for the whole video. */
    minMb: number;
    tooSmall: boolean;
    tracks: AudioTrack[];
    selectedTracks?: number[];
    phase: Phase;
    saving: { count: number; eta: number | null; preparing: boolean } | null;
    /** One line about the finished save. */
    result: string;
    /** Clips that were cancelled or failed. */
    unsaved: { failed: number; cancelled: number };
    job: "copy" | "compare" | null;
    /** Copy may take over the file Compare is making. */
    canTakeOver: boolean;
    fraction: number;
    onjoin: (joined: boolean) => void;
    onpick: (row: Row) => void;
    /** null copies the joined video. */
    oncopy: (row: Row | null) => void;
    onlimit: (mb: number | null) => void;
    onformat: (f: Format | null) => void;
    onsave: () => void;
    onretry: (row: Row | null) => void;
    onretryall: () => void;
    onstop: () => void;
    oncancel: () => void;
    onreveal: () => void;
    ondone: () => void;
  } = $props();

  const busy = $derived(phase === "exporting");
  const label = $derived(limitLabel(limit));
  const top = $derived(sliderTop(minMb));
  const pos = $derived(limitToPos(limit, top));
  /** Rounded up the way it is shown, so the number on the button really is enough. */
  const enough = $derived(minMb < 10 ? Math.ceil(minMb * 10) / 10 : Math.ceil(minMb));
  const scope = $derived(joined ? "Whole video" : rows.length > 1 ? "Each clip" : "This clip");
  const colour = (n: number) => `k${((n - 1) % 6) + 1}`;

  const trackName = (t: AudioTrack) => t.title ?? `Audio ${t.index + 1}`;
  const sound = $derived.by(() => {
    if (!selectedTracks.length) return "No sound";
    if (tracks.length === 1) return "On";
    if (selectedTracks.length > 1) return `${selectedTracks.length} of ${tracks.length} tracks`;
    const only = tracks.find((t) => t.index === selectedTracks[0]);
    return only ? trackName(only) : "1 track";
  });
  const soundNote = $derived(
    selectedTracks.length < 2
      ? ""
      : limit.mode === "shrink"
        ? "Mixed into one track."
        : "Kept as separate tracks. Many chats play only the first.",
  );
  function toggleTrack(i: number) {
    selectedTracks = selectedTracks.includes(i)
      ? selectedTracks.filter((t) => t !== i)
      : [...selectedTracks, i].sort((a, b) => a - b);
  }

  function describe(c: Choice) {
    if (c.verdict === "blocky") return "May look blocky";
    if (c.value === null) return varies ? "For this clip, others differ" : "Lowered so it fits";
    if (c.format === source) return "Same as your recording";
    return "Softer picture";
  }

  function onSlideKey(e: KeyboardEvent) {
    const dir = ({ ArrowRight: 1, ArrowUp: 1, ArrowLeft: -1, ArrowDown: -1 } as const)[e.key];
    if (!dir) return;
    e.preventDefault();
    onlimit(stepMb(limit, dir, top));
  }

  // Keep the selected clip in sight, and hint at rows below the edge.
  let list: HTMLElement | undefined = $state();
  let more = $state(false);
  let scrollbar = $state(0);
  const measure = () => {
    if (!list) return;
    more = list.scrollHeight - list.scrollTop - list.clientHeight > 4;
    scrollbar = list.offsetWidth - list.clientWidth;
  };
  $effect(() => {
    void [rows, joined, phase, limit];
    if (!list) return;
    measure();
    const seen = new ResizeObserver(measure);
    seen.observe(list);
    return () => seen.disconnect();
  });
  $effect(() => {
    void joined;
    if (activeId !== undefined) list?.querySelector(`[data-row="${activeId}"]`)?.scrollIntoView({ block: "nearest" });
  });
</script>

{#snippet copyIcon(done: boolean)}
  <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
    {#if done}<path d="m4 12 5 5L20 6" />{:else}<rect x="8" y="8" width="13" height="13" rx="2" /><path d="M15 5V3H3v12h2" />{/if}
  </svg>
{/snippet}

{#snippet bigCopy(item: Item, word: string, row: Row | null)}
  <button
    class="btn go copy"
    class:whole={!row}
    disabled={busy || (!!job && item.copy !== "busy" && !(canTakeOver && (row ? row.id === activeId : joined)))}
    aria-busy={item.copy === "busy"}
    title={canTakeOver ? "Copy when it is ready instead of opening the comparison" : undefined}
    onclick={() => item.copy !== "busy" && oncopy(row)}
  >
    {#if item.copy === "busy"}<i style:width={`${limit.mode === "original" ? 100 : fraction * 100}%`}></i>{:else}{@render copyIcon(item.copy === "copied")}{/if}
    <span>{item.copy === "copied" ? "Copied" : item.copy === "busy" ? (limit.mode === "original" ? "Copying" : "Shrinking") : word}</span>
  </button>
{/snippet}

{#snippet bar(value: number)}
  <div class="bar" role="progressbar" aria-label="Saving" aria-valuemin="0" aria-valuemax="100" aria-valuenow={Math.round(value * 100)}>
    <i style:width={`${value * 100}%`}></i>
  </div>
{/snippet}

{#snippet status(save: SaveState, row: Row | null)}
  {#if save.kind === "running"}
    <span class="status now">{Math.round(save.fraction * 100)}%</span>
  {:else if save.kind === "waiting"}
    <span class="status">Waiting</span>
  {:else if save.kind === "done"}
    <span class="status"><svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" role="img" aria-label="Saved"><path d="m4 12 5 5L20 6" /></svg></span>
  {:else}
    <button class="btn" disabled={busy || !!job} onclick={() => onretry(row)}>{save.kind === "failed" ? "Try again" : "Save"}</button>
  {/if}
{/snippet}

{#snippet under(item: Item)}
  {#if item.save?.kind === "running"}
    {@render bar(item.save.fraction)}
  {:else}
    <small>{item.save?.kind === "done" ? item.save.size : item.save?.kind === "failed" ? "Not saved" : item.save?.kind === "cancelled" ? "Cancelled" : item.size}</small>
  {/if}
{/snippet}

{#snippet notes(item: Item)}
  {#if item.save?.kind === "failed"}
    <div class="notes">
      <p class="warn">{item.save.error}</p>
      {#if item.save.detail && item.save.detail !== item.save.error}
        <details><summary>Details</summary><code>{item.save.detail}</code></details>
      {/if}
    </div>
  {:else if item.notes.length && !item.save}
    <div class="notes">{#each item.notes as note (note.text)}<p class:warn={note.warn}>{note.text}</p>{/each}</div>
  {/if}
{/snippet}

<aside class="rail" aria-label="Clips and size">
  {#if rows.length > 1}
    <div class="switch" role="radiogroup" use:radioKeys aria-label="What to make" inert={busy} class:off={busy}>
      {#each [false, true] as one}
        <button role="radio" aria-checked={joined === one} tabindex={joined === one ? 0 : -1} onclick={() => onjoin(one)}>
          <span class="blocks" class:one aria-hidden="true">{#each rows.slice(0, 3) as r (r.id)}<i class={colour(r.number)}></i>{/each}</span>
          {one ? "1 video" : `${rows.length} clips`}
        </button>
      {/each}
    </div>
  {/if}

  {#if rows.length}
    <ul class="list" class:more class:fused={joined} class:lone={rows.length === 1} class:tens={rows.length > 9} style:--scrollbar={`${scrollbar}px`} bind:this={list} onscroll={measure}>
      {#each rows as row (row.id)}
        {@const on = row.id === activeId}
        <li class="clip {colour(row.number)}" class:on data-row={row.id}>
          <button
            class="pick"
            aria-pressed={on}
            aria-label={`Clip ${row.number}, ${fmtLength(row.end - row.start)}, starts at ${fmtTime(row.start)}`}
            onclick={() => onpick(row)}
          >
            <b class="num">{row.number}</b>
            <span class="pic"><ClipPicture {src} start={row.start} end={row.end} {duration} {strip} {stripCount} /></span>
            <span class="what">
              <strong>{fmtLength(row.end - row.start)}</strong>
              {#if !joined}{@render under(row)}{/if}
            </span>
          </button>
          {#if !joined}
            {#if row.save}
              {@render status(row.save, row)}
            {:else if on || row.copy === "busy"}
              {@render bigCopy(row, "Copy", row)}
            {:else}
              <button
                class="btn sq"
                disabled={busy || !!job}
                aria-label={row.copy === "copied" ? `Clip ${row.number} copied. Copy again` : `Copy clip ${row.number}`}
                title={`Copy clip ${row.number}`}
                onclick={() => oncopy(row)}>{@render copyIcon(row.copy === "copied")}</button
              >
            {/if}
            {#if on || row.save?.kind === "failed"}{@render notes(row)}{/if}
          {/if}
        </li>
      {/each}
    </ul>
    {#if joined}
      <div class="sum">
        <div class="what">
          <strong>{fmtLength(seconds)} in total</strong>
          {@render under(video)}
        </div>
        {#if video.save}{@render status(video.save, null)}{:else}{@render bigCopy(video, "Copy video", null)}{/if}
        {@render notes(video)}
      </div>
    {/if}
    <div class="actions">
      {#if busy && saving}
        <span class="msg">
          {saving.preparing ? "Preparing…" : `${saving.count > 1 ? `Saving ${saving.count} files` : "Saving"}${saving.eta === null ? "" : `, ${fmtLeft(saving.eta)}`}`}
        </span>
        <button class="btn" onclick={oncancel}>Cancel</button>
      {:else if job}
        <span class="msg">{[job === "compare" && "Making the comparison", limit.mode === "shrink" && `${Math.floor(fraction * 100)}%`].filter(Boolean).join(", ")}</span>
        <button class="btn" onclick={onstop}>Cancel</button>
      {:else if phase === "done"}
        {#if result}<p class="result">{result}</p>{/if}
        {#if unsaved.failed + unsaved.cancelled > 1}
          <button class="btn wide" onclick={onretryall}>{unsaved.failed ? `Try all ${unsaved.failed + unsaved.cancelled} again` : `Save the other ${unsaved.cancelled}`}</button>
        {/if}
        {#if result}<button class="btn grow" onclick={onreveal}>Show in folder</button>{/if}
        <button class="btn" class:grow={!result} onclick={ondone}>Done</button>
      {:else}
        <button class="btn wide" onclick={onsave}>{joined ? "Save video" : rows.length > 1 ? `Save ${rows.length} files` : "Save file"}</button>
      {/if}
    </div>
  {:else}
    <div class="blank">
      <strong>{fmtLength(duration)} of footage. The good bit is in there somewhere.</strong>
      <p>Drag across the timeline to mark it, or press I and O while it plays.</p>
    </div>
  {/if}

  <div class="settings" inert={busy} class:off={busy}>
    <div class="line">
      <span class="name">{scope}{limit.mode === "shrink" ? ", up to" : ""}</span>
      <SizeBox id="size-options" name="Largest size" {limit} onpick={onlimit} />
    </div>
    <input
      class="slider"
      type="range"
      min="0"
      max="1000"
      value={Math.round(pos * 1000)}
      style:--p={pos}
      oninput={(e) => onlimit(posToMb(Number(e.currentTarget.value) / 1000, top))}
      onkeydown={onSlideKey}
      aria-label="Largest size"
      aria-valuetext={label}
    />
    <div class="ends" aria-hidden="true"><span>Smaller file</span><span>Better picture</span></div>
    {#if tooSmall && rows.length}
      <div class="note warn" role="status">
        <span><b>{showMb(limit.targetMb)} MB is too small.</b> {joined ? "This video" : rows.length > 1 ? "The longest clip" : "This clip"} needs at least {showMb(enough)} MB.</span>
        <button class="btn" onclick={() => onlimit(enough)}>Use {showMb(enough)} MB</button>
      </div>
    {/if}
    <div class="line">
      <span class="name">Picture</span>
      {#if limit.mode === "original" || roomy || !rows.length || tooSmall || formats.length < 2}
        <span class="plain">{varies ? "Varies by clip" : fmtFormat(limit.mode === "original" || roomy || tooSmall ? source : used.format)}</span>
      {:else}
        <Menu id="picture-options" name="Picture" label={varies ? "Auto: varies by clip" : `${used.value === null ? "Auto: " : ""}${fmtFormat(used.format)}`}>
          {#snippet children(close)}
            {#each formats as c (c.value === null ? "auto" : fmtFormat(c.format))}
              <button
                role="menuitemradio"
                aria-checked={c === used}
                onclick={() => {
                  onformat(c.value);
                  close();
                }}
              >
                {c.value === null ? "Auto: " : c.format === source ? "Keep " : ""}{fmtFormat(c.format)}
                <small class:warn={c.verdict === "blocky"}>{describe(c)}</small>
              </button>
            {/each}
          {/snippet}
        </Menu>
      {/if}
    </div>
    <div class="line">
      <span class="name">Sound</span>
      {#if tracks.length}
        <Menu id="sound-options" name="Sound" label={sound}>
          {#each tracks as t (t.index)}
            {@const on = selectedTracks.includes(t.index)}
            <button class="track" role="menuitemcheckbox" aria-checked={on} onclick={() => toggleTrack(t.index)}>
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="3" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">{#if on}<path d="m4 12 5 5L20 6" />{/if}</svg>
              <span>{trackName(t)}</span>
            </button>
          {/each}
          {#if soundNote}<small class="foot">{soundNote}</small>{/if}
        </Menu>
      {:else}
        <span class="plain">None recorded</span>
      {/if}
    </div>
    {#if limit.mode === "shrink" && hdr}<p class="aside">HDR becomes normal colour, so it looks right in any chat.</p>{/if}
    {#if limit.mode === "shrink" && slow}<p class="aside">No graphics card encoder found, so shrinking is slower.</p>{/if}
  </div>
</aside>

<style>
  .rail {
    display: flex;
    flex-direction: column;
    min-height: 0; /* geometry */
    overflow: hidden;
    border-radius: var(--r-md) 0 0 var(--r-md);
    background: var(--panel);
  }
  .rail > :not(.list) {
    flex: none;
  }
  .off {
    opacity: 0.42;
  }
  strong {
    display: block;
    font-size: 14px; /* geometry */
    font-weight: var(--w-bold);
    white-space: nowrap;
  }
  small {
    color: var(--muted);
    font-size: var(--t-sm);
    white-space: nowrap;
  }
  .warn {
    color: var(--warn);
  }

  .switch {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 3px; /* geometry */
    margin: var(--s3) var(--s3) var(--s2);
    padding: 3px; /* geometry */
    border-radius: 7px; /* geometry */
    background: var(--field);
  }
  .switch button {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 9px; /* geometry */
    height: 32px; /* geometry */
    padding: 0;
    border: none;
    border-radius: var(--r-sm);
    background: none;
    color: var(--muted-hi);
  }
  .switch button:hover {
    color: var(--text);
  }
  .switch [aria-checked="true"] {
    background: var(--key-hi);
    box-shadow: var(--raised);
    color: var(--text);
    font-weight: var(--w-bold);
  }
  .blocks {
    display: flex;
    gap: 3px; /* geometry */
  }
  .blocks i {
    width: 8px; /* geometry */
    height: 12px; /* geometry */
    border-radius: 2px;
    background: var(--cl);
  }
  .blocks.one {
    gap: 0;
    overflow: hidden;
    border-radius: 2px;
  }
  .blocks.one i {
    border-radius: 0;
  }

  .list {
    --num-w: 10px; /* geometry */
    --pic-cut: 0px; /* geometry */
    flex: 0 1 auto;
    min-height: 0; /* geometry */
    margin: 0;
    padding: 0;
    overflow-y: auto;
    list-style: none;
    scrollbar-width: thin;
    scrollbar-color: var(--field-line) transparent;
  }
  .list.tens {
    --num-w: 16px; /* geometry */
    --pic-cut: 8px; /* geometry */
  }
  .list.lone {
    padding-top: var(--s1);
  }
  .list.more {
    mask: linear-gradient(black calc(100% - 26px), transparent); /* geometry */
  }
  .clip {
    /* the scrollbar sits in the padding, so it takes nothing from the text */
    --pad-end: max(2px, calc(var(--s3) - var(--scrollbar, 0px))); /* geometry */
    --pic-w: 88px; /* geometry */
    --pic-h: 50px; /* geometry */
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    align-items: center;
    column-gap: var(--s2);
    padding: 9px var(--s3); /* geometry */
    padding-right: var(--pad-end);
  }
  .clip:hover {
    background: var(--tint);
  }
  .clip.on {
    background: var(--panel-2);
  }
  .pick {
    display: grid;
    grid-template-columns: var(--num-w) calc(var(--pic-w) - var(--pic-cut)) minmax(0, 1fr);
    align-items: center;
    gap: var(--s2);
    padding: 0;
    border: none;
    background: none;
    text-align: left;
    line-height: 1.35;
  }
  .pic {
    position: relative;
    display: block;
    height: var(--pic-h);
    overflow: hidden;
    border-radius: var(--r-md);
  }
  .num {
    color: var(--cl);
    font-size: var(--t-md);
    font-weight: var(--w-bold);
    font-variant-numeric: tabular-nums;
    text-align: center;
  }
  .what {
    min-width: 0; /* geometry */
    line-height: 1.35;
  }
  .notes {
    grid-column: 1 / -1;
    padding-top: var(--s2);
    color: var(--muted-hi);
    font-size: var(--t-sm);
    overflow-wrap: anywhere;
    user-select: text;
  }
  .notes p {
    margin: 0;
  }
  .notes .warn {
    color: var(--warn);
  }
  .notes summary {
    cursor: pointer;
  }
  .notes code {
    display: block;
    max-height: 90px; /* geometry */
    overflow: auto;
    color: var(--muted);
    white-space: pre-wrap;
  }
  .copy {
    min-width: 82px; /* geometry */
  }
  .copy.whole {
    min-width: 112px; /* geometry */
  }
  .copy i {
    position: absolute;
    inset: 0 auto 0 0;
    background: var(--accent-shade);
    transition: width 0.2s linear;
  }
  .copy > :global(:not(i)) {
    position: relative;
  }
  .copy[aria-busy="true"] {
    cursor: default;
  }
  .status {
    padding-right: var(--s1);
    color: var(--muted);
    font-size: var(--t-sm);
  }
  .status.now {
    color: var(--text);
    font-weight: var(--w-bold);
  }
  .status svg {
    display: block;
    color: var(--accent);
  }
  .bar {
    height: var(--s1);
    margin-top: 7px; /* geometry */
    overflow: hidden;
    border-radius: 2px;
    background: var(--field-line);
  }
  .bar i {
    display: block;
    height: 100%;
    border-radius: 2px;
    background: var(--accent);
    transition: width 0.2s linear;
  }

  /* one video: the rows become one strip */
  .fused {
    margin: 0 var(--s3);
    border-radius: var(--r-sm);
    background: var(--track);
  }
  .fused .clip {
    padding: 0 var(--s3) 0 var(--s2);
  }
  .fused .pic {
    border-radius: 0;
  }
  .fused .pic::after {
    content: "";
    position: absolute;
    inset: 0 auto 0 0;
    width: var(--s1);
    background: var(--cl);
  }
  .sum {
    display: grid;
    grid-template-columns: 1fr auto;
    align-items: center;
    padding: 10px var(--s3) 0; /* geometry */
  }
  .sum .bar {
    width: 110px; /* geometry */
  }
  .sum .notes {
    padding-top: 5px; /* geometry */
  }

  .actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--s2);
    padding: 10px var(--s3); /* geometry */
  }
  .wide {
    width: 100%;
  }
  .grow {
    flex: 1;
  }
  .msg {
    margin-right: auto;
    color: var(--muted-hi);
    white-space: nowrap;
  }
  .result {
    width: 100%;
    margin: 0;
    color: var(--muted-hi);
    font-size: var(--t-sm);
  }
  .blank {
    padding: var(--s4) 14px; /* geometry */
  }
  .blank strong {
    margin-bottom: var(--s2);
    font-size: 18px; /* geometry */
    line-height: 1.25;
    white-space: normal;
  }
  .blank p {
    margin: 0;
    color: var(--muted);
    line-height: 1.35;
  }

  .settings {
    margin-top: auto;
    padding: 10px var(--s3) 10px; /* geometry */
    border-top: 1px solid var(--line);
  }
  .line {
    display: flex;
    align-items: center;
    gap: var(--s2);
    min-height: 36px; /* geometry */
  }
  .name {
    margin-right: auto;
    white-space: nowrap;
  }
  .plain {
    color: var(--muted-hi);
  }
  .slider {
    display: block;
    width: 100%;
    height: 28px; /* geometry */
    margin: 0;
    appearance: none;
    background: none;
    cursor: pointer;
  }
  .slider::-webkit-slider-runnable-track {
    height: 6px; /* geometry */
    border-radius: 3px; /* geometry */
    background: linear-gradient(var(--accent), var(--accent)) 0 / calc(9px + (100% - 18px) * var(--p)) 100% no-repeat var(--field-line); /* geometry */
  }
  .slider::-webkit-slider-thumb {
    width: 18px; /* geometry */
    height: 18px; /* geometry */
    margin-top: -6px; /* geometry */
    appearance: none;
    border-radius: 50%;
    background: var(--text);
    box-shadow: var(--shadow);
  }
  .ends {
    display: flex;
    justify-content: space-between;
    margin: -3px 0 5px; /* geometry */
    color: var(--muted);
    font-size: var(--t-xs);
  }
  .note {
    display: flex;
    align-items: center;
    gap: var(--s2);
    padding: var(--s1) 0;
    font-size: var(--t-sm);
    line-height: 1.35;
  }
  .note b {
    font-weight: var(--w-bold);
  }
  .aside {
    margin: 0;
    padding-bottom: var(--s1);
    color: var(--muted);
    font-size: var(--t-xs);
    line-height: 1.35;
  }
  .track {
    display: flex;
    align-items: center;
    gap: var(--s2);
  }
  .track svg {
    flex: none;
  }
  .track span {
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .foot {
    padding: var(--s1) var(--s2);
    white-space: normal;
  }

  @media (max-width: 1040px) { /* geometry */
    .clip {
      --pic-w: 70px; /* geometry */
      --pic-h: 42px; /* geometry */
      padding-block: 7px; /* geometry */
    }
    .copy {
      min-width: 78px; /* geometry */
    }
  }
  @media (max-width: 880px), (max-height: 640px) { /* geometry */
    .clip {
      --pic-w: 52px; /* geometry */
      --pic-h: 34px; /* geometry */
      column-gap: 6px; /* geometry */
      padding-block: 5px; /* geometry */
    }
    .switch {
      margin: var(--s2) var(--s3) var(--s1);
    }
    .switch button {
      height: 28px; /* geometry */
    }
    .notes {
      padding-top: 5px; /* geometry */
    }
    .actions {
      padding-block: 6px; /* geometry */
    }
    .settings {
      padding: 5px var(--s3); /* geometry */
    }
    .line {
      min-height: 33px; /* geometry */
    }
    .slider {
      height: 24px; /* geometry */
    }
    .ends {
      display: none;
    }
  }
</style>
