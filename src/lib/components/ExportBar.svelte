<script lang="ts">
  import { untrack } from "svelte";
  import type { AudioTrack, ClipOutcome, Encoder, Format, SizeAdvice } from "$lib/api";
  import { bytesToMb, fmtFormat, fmtMb, mbToBytes } from "$lib/format";
  import { posToValue, valueToPos } from "$lib/slider";
  import { say } from "$lib/announce.svelte";
  import { radioKeys } from "$lib/radio-keys";
  import { choices, current, type Choice } from "$lib/resolution";

  export type Phase = "idle" | "exporting" | "done";
  export type Progress = { clip: number; completed: number; count: number; fraction: number; eta: number | null; preparing: boolean };

  let {
    mode = $bindable("original"),
    targetMb = $bindable(20),
    chosenFormat = $bindable(null),
    selectedTracks = $bindable([]),
    clipSize,
    combinedSize,
    onsize,
    active,
    job,
    canCopyPreview,
    fraction,
    copied,
    comparing,
    onprepare,
    onstop,
    advice,
    combinedAdvice,
    clipAdvice,
    source,
    hdr,
    tracks,
    count,
    encoder,
    phase,
    progress,
    outcomes,
    copiedToClipboard,
    removed,
    onexport,
    oncancel,
    onreveal,
    ondone,
    onretry,
  }: {
    mode?: "original" | "shrink";
    targetMb?: number;
    chosenFormat?: Format | null;
    selectedTracks?: number[];
    /** "9.6 MB" or "about 96 MB" for the selected clip, empty when unknown. */
    clipSize: string;
    combinedSize: string;
    /** The user settled on a size, so the next recording should start with it. */
    onsize: (mb: number) => void;
    active?: { number: number; start: number; end: number };
    job: "copy" | "combine" | "compare" | null;
    canCopyPreview: boolean;
    fraction: number;
    copied: "copy" | "combine" | null;
    comparing: boolean;
    onprepare: (action: "copy" | "combine" | "compare") => void;
    onstop: () => void;
    advice: SizeAdvice | null;
    combinedAdvice: SizeAdvice | null;
    /** For the selected clip, or the longest one when none is selected. */
    clipAdvice: SizeAdvice | null;
    source: Format;
    hdr: boolean;
    tracks: AudioTrack[];
    count: number;
    encoder: Encoder | null;
    phase: Phase;
    progress: Progress | null;
    outcomes: ClipOutcome[];
    copiedToClipboard: boolean;
    /** Clip numbers deleted from the timeline since the export. */
    removed: number[];
    onexport: () => void;
    oncancel: () => void;
    onreveal: () => void;
    ondone: () => void;
    onretry: () => void;
  } = $props();

  const minMb = $derived(advice ? bytesToMb(advice.sliderMinBytes) : 1);
  const maxMb = $derived(advice ? Math.max(bytesToMb((combinedAdvice ?? advice).sliderMaxBytes), minMb) : 100);
  const pos = $derived(valueToPos(targetMb, minMb, maxMb));
  const tooLow = $derived(mode === "shrink" && !!advice && mbToBytes(targetMb) < advice.sliderMinBytes);
  const formats = $derived(choices(clipAdvice, source, chosenFormat));
  const used = $derived(current(formats, chosenFormat));
  const combinedUse = $derived(current(choices(combinedAdvice, source, chosenFormat), chosenFormat));
  const blocky = $derived(mode === "shrink" && !tooLow && used.verdict === "blocky");
  /** Rounded up the way it is shown, so the number on the button really is enough. */
  const enough = $derived(minMb < 10 ? Math.ceil(minMb * 10) / 10 : Math.ceil(minMb));
  const combineNeeds = $derived(
    mode === "shrink" && combinedAdvice && mbToBytes(targetMb) < combinedAdvice.sliderMinBytes
      ? Math.ceil(bytesToMb(combinedAdvice.sliderMinBytes) * 10) / 10
      : 0,
  );

  let copyOptions = $state<HTMLDivElement>();
  let options = $state<HTMLDivElement>();
  let formatMenu = $state<HTMLDivElement>();
  const percent = $derived(Math.floor(fraction * 100));
  let editing = $state(false);
  let typed = $state("");
  let showDetails = $state(false);

  const trackName = (t: AudioTrack) => t.title ?? `Audio ${t.index + 1}`;
  const leftOut = $derived(
    tracks
      .filter((t) => !selectedTracks.includes(t.index))
      .map(trackName)
      .join(", "),
  );
  const done = $derived(outcomes.filter((o) => o.kind === "done") as Extract<ClipOutcome, { kind: "done" }>[]);
  const failed = $derived(
    outcomes.flatMap((o, i) => (o.kind === "failed" && !removed.includes(i + 1) ? [{ ...o, number: i + 1 }] : [])),
  );
  const cancelled = $derived(outcomes.filter((o, i) => o.kind === "cancelled" && !removed.includes(i + 1)).length);
  const summary = $derived(
    [
      done.length && `${done.length} saved`,
      failed.length && `${failed.length} failed`,
      cancelled && `${cancelled} cancelled`,
    ]
      .filter(Boolean)
      .join(", "),
  );
  $effect(() => {
    if (phase !== "done") return;
    untrack(() => {
      const problem = failed.length ? ` ${failed[0].error}` : "";
      say(`Export finished: ${summary || "nothing saved"}.${problem}${copiedToClipboard ? " Copied to clipboard." : ""}`);
    });
  });
  function showMb(mb: number) {
    return mb < 10 ? mb.toFixed(1) : Math.round(mb).toString();
  }

  /** One press is a step you can see and hear, not a thousandth of the track. */
  function onSlideKey(e: KeyboardEvent) {
    const dir = { ArrowRight: 1, ArrowUp: 1, ArrowLeft: -1, ArrowDown: -1 }[e.key];
    if (!dir) return;
    e.preventDefault();
    if (dir > 0 && targetMb >= maxMb) return; // keep a remembered size that is larger than this clip
    const step = targetMb < 10 || (targetMb === 10 && dir < 0) ? 0.5 : 1;
    targetMb = Math.min(maxMb, Math.max(minMb, Math.round((targetMb + dir * step) / step) * step));
    chosenFormat = null;
  }

  function onSlide(e: Event) {
    const p = Number((e.currentTarget as HTMLInputElement).value) / 1000;
    const v = posToValue(p, minMb, maxMb);
    targetMb = v < 10 ? Math.round(v * 10) / 10 : Math.round(v);
    chosenFormat = null;
  }

  function startEdit() {
    typed = showMb(targetMb);
    editing = true;
  }

  function commitEdit() {
    const v = Number(typed.replace(",", "."));
    if (editing && Number.isFinite(v) && v > 0) setSize(Math.min(1000, Math.max(1, v)));
    editing = false;
  }

  function setSize(mb: number) {
    targetMb = mb;
    chosenFormat = null;
    onsize(mb);
  }

  /** For narrow windows: only the half that differs from the recording. */
  const shortFormat = (f: Format) =>
    fmtFormat(f).split(" · ")[f.height === source.height && Math.round(f.fps) !== Math.round(source.fps) ? 1 : 0];

  function describe(c: Choice) {
    const look = { clean: "", soft: "softer picture", blocky: "may look blocky" }[c.verdict];
    const who = c.value === null ? "Automatic" : c.format === source ? "Same as your recording" : "";
    const text = [who, look].filter(Boolean).join(", ") || "Has enough room";
    return text[0].toUpperCase() + text.slice(1);
  }

  function toggleTrack(i: number) {
    selectedTracks = selectedTracks.includes(i)
      ? selectedTracks.filter((t) => t !== i)
      : [...selectedTracks, i].sort((a, b) => a - b);
  }

  function focusSelect(node: HTMLInputElement) {
    // after the click that opened it has finished, or focus stays on the old button
    requestAnimationFrame(() => {
      node.focus();
      node.select();
    });
  }

  $effect(() => {
    if (phase !== "done") showDetails = false;
  });
</script>

{#snippet chevron()}
  <svg width="16" height="16" viewBox="0 0 16 16" fill="none" aria-hidden="true">
    <path d="m3 5.5 5 5 5-5" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" />
  </svg>
{/snippet}

<div class="dock">
  {#if phase === "idle"}
    {@const outputLabel = mode === "original" ? "Original quality" : showMb(targetMb) + " MB"}
    <div class="row">
      <button class="btn ghost dropdown" popovertarget="output-options" aria-label={`Output quality and size: ${outputLabel}`}>
        {outputLabel}
        {@render chevron()}
      </button>
      <div id="output-options" class="options" bind:this={options} popover="auto">
        <div class="seg" role="radiogroup" use:radioKeys aria-label="Export mode">
          <button
            role="radio"
            aria-checked={mode === "original"}
            tabindex={mode === "original" ? 0 : -1}
            class:on={mode === "original"}
            onclick={() => (mode = "original")}
          >
            Original quality
          </button>
          <button
            role="radio"
            aria-checked={mode === "shrink"}
            tabindex={mode === "shrink" ? 0 : -1}
            class:on={mode === "shrink"}
            onclick={() => (mode = "shrink")}
          >
            Shrink to size
          </button>
        </div>

        {#if mode === "shrink"}
          <div class="presets">
            {#each [10, 20, 50, 100] as mb}
              <button
                class="btn small"
                class:ghost={targetMb !== mb}
                aria-pressed={targetMb === mb}
                onclick={() => {
                  setSize(mb);
                  options?.hidePopover();
                }}
              >
                {mb} MB
              </button>
            {/each}
          </div>
          <div class="size">
            <div class="slider" class:warn={blocky}>
              <div class="fill" style:width={`${pos * 100}%`}></div>
              <input
                type="range"
                min="0"
                max="1000"
                step="1"
                value={Math.round(pos * 1000)}
                oninput={onSlide}
                onchange={() => onsize(targetMb)}
                onkeydown={onSlideKey}
                onkeyup={() => onsize(targetMb)}
                aria-label="Target size per file"
                aria-valuetext={`${showMb(targetMb)} MB, ${fmtFormat(used.format)}`}
              />
            </div>
            {#if editing}
              <input
                class="typed"
                aria-label="Target size in MB"
                use:focusSelect
                bind:value={typed}
                onblur={commitEdit}
                onkeydown={(e) => {
                  if (e.key === "Enter") commitEdit();
                  if (e.key === "Escape") editing = false;
                  e.stopPropagation();
                }}
              />
            {:else}
              <button class="val" class:warn={blocky} onclick={startEdit} title="Click to type a size">
                {showMb(targetMb)} MB<small>{count > 1 ? "per file" : ""}</small>
              </button>
            {/if}
          </div>
          {#if hdr}
            <div class="size note">HDR becomes normal colour, so the clip looks right in any chat.</div>
          {/if}
          {#if advice && targetMb > maxMb}
            <div class="size note">
              This clip will be about {showMb(maxMb)} MB at most. That is its size in the recording.
            </div>
          {/if}
        {:else}
          <div class="size note">
            Your clip may start before your mark. How much earlier depends on the recording.
          </div>
        {/if}
      </div>
      {#if tracks.length === 1}
        <button class="btn ghost audio" aria-pressed={selectedTracks.length > 0} onclick={() => toggleTrack(tracks[0].index)}>
          <i></i>Audio
        </button>
      {:else if tracks.length >= 2}
        <button class="btn ghost dropdown" popovertarget="tracks" title={leftOut ? `Left out: ${leftOut}` : ""}>
          {selectedTracks.length ? `Audio · ${selectedTracks.length} of ${tracks.length}` : "No audio"}
          {@render chevron()}
        </button>
        <div class="options" id="tracks" popover="auto">
          <p class="note">
            {!selectedTracks.length
              ? "The clip will be silent."
              : mode === "shrink" && selectedTracks.length > 1
                ? `The clip mixes these into one track.${leftOut ? ` Left out: ${leftOut}` : ""}`
                : mode === "original" && selectedTracks.length > 1
                  ? "The clip keeps these as separate tracks. Many chats play only the first."
                  : leftOut
                    ? `Left out: ${leftOut}`
                    : "The clip keeps this track."}
          </p>
          <div class="chips" role="group" aria-label="Audio tracks">
            {#each tracks as t}
              <button
                class="chip"
                class:on={selectedTracks.includes(t.index)}
                aria-pressed={selectedTracks.includes(t.index)}
                onclick={() => toggleTrack(t.index)}
              >
                {trackName(t)}
              </button>
            {/each}
          </div>
        </div>
      {/if}
      {#if mode === "shrink"}
        <button class="btn ghost" disabled={!active || !!job} aria-pressed={comparing} onclick={() => onprepare("compare")}>
          {comparing ? "Close comparison" : job === "compare" ? percent + "%" : "Compare"}
        </button>
      {/if}
      {#if mode === "shrink" && count && !tooLow}
        {#if formats.length > 1}
          <button
            class="btn ghost dropdown"
            class:blocky
            popovertarget="formats"
            aria-label={`Resolution: ${fmtFormat(used.format)}, ${chosenFormat ? "your choice" : "lowered to fit"}${blocky ? ", may look blocky" : ""}`}
          >
            {#if blocky}<span class="dot">!</span>{/if}
            <span class="long">{chosenFormat ? "" : "Lowered to "}{fmtFormat(used.format)}</span>
            <span class="short">{chosenFormat ? "" : "↓ "}{shortFormat(used.format)}</span>
            {@render chevron()}
          </button>
          <div class="options" id="formats" popover="auto" bind:this={formatMenu}>
            <p class="note">
              {#if clipAdvice?.tooSmall}
                {showMb(targetMb)} MB is tight for {active ? "this clip" : "the longest clip"}. At {fmtFormat(source)}, fast
                movement may look blocky.
              {:else}
                {active ? "This clip" : "Every clip"} has room for {fmtFormat(source)}.
              {/if}
              {#if count > 1}{chosenFormat ? "Your choice applies to every clip." : "shrink lowers only the clips that need it."}{/if}
            </p>
            <div class="formats" role="radiogroup" use:radioKeys aria-label="Resolution">
              {#each formats as c (c.value === null ? "auto" : fmtFormat(c.format))}
                <button
                  role="radio"
                  aria-checked={c === used}
                  tabindex={c === used ? 0 : -1}
                  onclick={(e) => {
                    chosenFormat = c.value;
                    if (e.detail) formatMenu?.hidePopover(); // arrow keys keep it open
                  }}
                >
                  <b>{fmtFormat(c.format)}</b>
                  <span>{describe(c)}</span>
                </button>
              {/each}
            </div>
          </div>
        {:else}
          <span class="format" class:muted={!blocky} class:blocky>
            {fmtFormat(used.format)}{blocky ? ", may look blocky" : ""}
          </span>
        {/if}
      {/if}
      <span class="grow"></span>
      {#if job}
        <button class="btn ghost small" onclick={onstop}>Cancel</button>
      {:else}
        <div class="summary">
          {#if active}
            <span>Clip {active.number} · {(active.end - active.start).toFixed(1)}s{#if clipSize}<i class="long">{" · "}</i><i>{clipSize}</i>{/if}</span>
          {:else}
            <span class="muted">{count ? "Select a clip to copy" : "Drag on the timeline to mark a clip"}</span>
          {/if}
          {#if copied === "combine"}
            <span class="combined-status">Copied {count} clips as one video{combinedSize ? ` · ${combinedSize}` : ""}</span>
          {/if}
        </div>
      {/if}
      <button class="btn ghost" disabled={!count || !!job} onclick={onexport}>
        {count > 1 ? "Export " + count + " clips" : "Export"}
      </button>
      <div class="copy-group" class:split={count > 1}>
        <button
          class="btn copy"
          class:working={job === "copy" || job === "combine"}
          disabled={!active || (!!job && !canCopyPreview)}
          onclick={() => onprepare("copy")}
          title={canCopyPreview ? "Copy when ready instead of opening Compare" : "Copy the selected clip"}
        >
          {#if job === "copy" || job === "combine"}
            {job === "copy" && mode === "original" ? "Preparing" : percent + "%"}
            {#if mode === "shrink"}<progress value={fraction} max="1" aria-label="Compression"></progress>{/if}
          {:else}
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
              {#if copied === "copy"}<path d="m4 12 5 5L20 6" />{:else}<rect x="8" y="8" width="13" height="13" rx="2" /><path
                  d="M15 5V3H3v12h2"
                />{/if}
            </svg>{copied === "copy" ? "Copied" : "Copy"}
          {/if}
        </button>
        {#if count > 1}
          <button
            class="btn more"
            disabled={!!job}
            aria-label="More copy options"
            title="More copy options"
            popovertarget="copy-options"
          >
            {@render chevron()}
          </button>
          <div id="copy-options" popover="auto" bind:this={copyOptions}>
            <button
              class="combine"
              disabled={!!job || !!combineNeeds}
              onclick={() => {
                copyOptions?.hidePopover();
                onprepare("combine");
              }}
            >
              <b>Combine and copy</b>
              <span>{count} clips in one video{mode === "shrink" ? ` · ${showMb(targetMb)} MB total` : ""}</span>
              {#if combineNeeds}
                <span class="warning">Needs at least {showMb(combineNeeds)} MB.</span>
              {:else if mode === "shrink" && combinedUse.verdict === "blocky"}
                <span class="warning">Fast movement may look blocky.</span>
              {:else if mode === "shrink" && !chosenFormat && combinedUse.format !== source}
                <span>Lowered to {fmtFormat(combinedUse.format)} to fit</span>
              {/if}
            </button>
          </div>
        {/if}
      </div>
    </div>

    {#if tooLow}
      <div class="line">
        <span class="dot">!</span>
        <span><b>{showMb(targetMb)} MB is too small</b> <span class="muted"> · {count > 1 ? "The longest clip" : "This clip"} needs at least {showMb(enough)} MB.</span></span>
        <span class="grow"></span>
        <button class="fix" onclick={() => setSize(enough)}>Use {showMb(enough)} MB</button>
      </div>
    {/if}
    {#if mode === "shrink" && encoder === "x264"}
      <div class="line quiet">
        <span class="muted">No graphics-card encoder found. Shrinking uses the CPU (slower).</span>
      </div>
    {/if}
  {:else if phase === "exporting" && progress}
    {@const overall = Math.min(1, Math.max(0, progress.fraction))}
    <div class="prog">
      <div class="prog-top">
        <span>
          {#if progress.preparing}
            Preparing…
          {:else if progress.count > 1}
            Exporting <b>{progress.count} clips</b> ({progress.completed} of {progress.count} done) · {mode === "shrink"
              ? `shrinking to ${showMb(targetMb)} MB`
              : "copying losslessly"}
          {:else}
            Clip <b>{progress.clip} of {progress.count}</b> · {mode === "shrink"
              ? `shrinking to ${showMb(targetMb)} MB`
              : "copying losslessly"}
          {/if}
        </span>
        <span>
          <b>{Math.round(overall * 100)}%</b>{progress.eta !== null ? ` · ~${Math.ceil(progress.eta)} s left` : ""}
        </span>
      </div>
      <div class="bar"><i style:width={`${overall * 100}%`}></i></div>
      <div class="prog-actions"><button class="btn ghost" onclick={oncancel}>Cancel</button></div>
    </div>
  {:else if phase === "done"}
    <div class="row">
      {#if done.length > 0 && failed.length + cancelled === 0}
        <span class="check">✓</span>
      {:else}
        <span class="dot">!</span>
      {/if}
      <span class="grow result">
        {#if done.length > 0}
          <b>
            {failed.length + cancelled > 0 ? summary : done.length === 1 ? "1 clip saved" : `${done.length} clips saved`}
          </b>
          {#if failed.length > 0}<span class="err">· {failed[0].error}</span>{/if}
          <span class="muted">
            · {done.map((d) => fmtMb(d.sizeBytes)).join(" · ")}{copiedToClipboard ? " · copied to clipboard" : ""}
          </span>
        {:else}
          <b>Nothing was saved</b>
          {#if failed.length > 0}<span class="err">· {failed[0].error}</span>{/if}
        {/if}
      </span>
      {#if failed.length > 0}
        <button class="btn ghost small" aria-expanded={showDetails} onclick={() => (showDetails = !showDetails)}>
          Details
        </button>
      {/if}
      {#if failed.length + cancelled > 0}
        <button class="btn ghost" onclick={onretry}>{failed.length > 0 ? "Try again" : "Export the rest"}</button>
      {/if}
      {#if done.length > 0}
        <button class="btn ghost" onclick={onreveal}>Show in folder</button>
      {/if}
      <button class="btn" onclick={ondone}>Done</button>
    </div>
    {#if showDetails && failed.length > 0}
      <ul class="details">
        {#each failed as o (o.number)}
          <li>
            <b>Clip {o.number}:</b>
            {o.error}{#if o.detail}
              <code>{o.detail}</code>{/if}
          </li>
        {/each}
      </ul>
    {/if}
  {/if}
</div>

<style>
  .format {
    font-size: var(--t-sm);
  }
  .dock {
    padding: var(--s4);
    border-top: 1px solid var(--line);
    margin-top: var(--s2);
  }
  .row > .btn,
  .copy-group > .btn {
    height: 36px; /* geometry */
  }
  .row > .btn {
    padding-inline: var(--s3);
  }
  .dropdown:not(:focus-visible):has(+ .options:popover-open) {
    border-color: var(--accent);
  }
  [popovertarget="output-options"] {
    anchor-name: --output-options;
  }
  #output-options {
    position-anchor: --output-options;
  }
  [popovertarget="formats"] {
    anchor-name: --formats;
  }
  #formats {
    position-anchor: --formats;
  }
  .blocky {
    color: var(--warn);
  }
  .formats {
    display: grid;
    gap: var(--s1);
  }
  .formats button {
    display: flex;
    justify-content: space-between;
    align-items: baseline;
    gap: var(--s4);
    padding: var(--s2) var(--s3);
    border: 1px solid transparent;
    border-radius: var(--r-sm);
    background: transparent;
    text-align: left;
  }
  .formats button:hover {
    background: var(--panel-2);
  }
  .formats button[aria-checked="true"] {
    border-color: var(--accent);
  }
  .formats b {
    font-weight: var(--w-bold);
    white-space: nowrap;
  }
  .formats span {
    color: var(--muted-hi);
    font-size: var(--t-sm);
  }
  [popovertarget="tracks"] {
    anchor-name: --tracks;
  }
  #tracks {
    position-anchor: --tracks;
  }
  .options {
    background: var(--panel);
    color: var(--text);
    border: 1px solid var(--line);
    padding: var(--s4);
    border-radius: var(--r-md);
    position: fixed;
    inset: auto auto calc(anchor(top) + var(--s2)) anchor(left);
    margin: 0;
    box-shadow: var(--shadow);
    width: min(420px, 90%); /* geometry */
  } /* geometry */
  .options::backdrop {
    background: var(--tint);
  }
  .size,
  .presets {
    margin-top: var(--s3);
  }
  .presets {
    display: flex;
    gap: var(--s2);
  }
  .chips {
    flex-wrap: wrap;
  }
  .combined-status {
    color: var(--accent);
    font-size: var(--t-sm);
  }
  .summary {
    display: grid;
    text-align: right;
    line-height: 1.35;
    white-space: nowrap;
    font-variant-numeric: tabular-nums;
  }
  .summary i {
    font-style: normal;
  }
  .short {
    display: none;
  }
  .copy,
  .dropdown,
  .audio {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: var(--s2);
  }
  .copy-group {
    display: flex;
  }
  .split .copy {
    border-radius: var(--r-sm) 0 0 var(--r-sm);
  }
  .more {
    anchor-name: --copy-options;
    display: grid;
    place-items: center;
    width: 36px; /* geometry */
    padding: 0;
    border-radius: 0 var(--r-sm) var(--r-sm) 0;
    border-left: 1px solid var(--line);
  }
  #copy-options {
    position: fixed;
    position-anchor: --copy-options;
    inset: auto anchor(right) calc(anchor(top) + var(--s2)) auto;
    margin: 0;
    padding: var(--s1);
    background: var(--panel);
    border: 1px solid var(--line);
    border-radius: var(--r-md);
    box-shadow: var(--shadow);
  }
  .combine {
    display: grid;
    gap: var(--s1);
    padding: var(--s3);
    text-align: left;
    background: transparent;
    border: none;
    border-radius: var(--r-sm);
    color: var(--text);
  }
  .combine:hover, .combine:focus-visible {
    background: var(--panel-2);
  }
  .combine span {
    color: var(--muted-hi);
    font-size: var(--t-sm);
  }
  .combine .warning {
    color: var(--warn);
  }
  .copy {
    position: relative;
    width: 104px; /* geometry */
    padding: 0;
  } /* geometry */
  .copy.working {
    background: var(--panel-2);
    color: var(--text);
    opacity: 1;
  }
  progress {
    position: absolute;
    bottom: var(--s1);
    width: 80%;
    height: var(--s1);
    appearance: none;
  }
  progress::-webkit-progress-bar {
    background: var(--line);
    border-radius: var(--r-sm);
  }
  progress::-webkit-progress-value {
    background: var(--accent);
    border-radius: var(--r-sm);
  }
  .audio i {
    display: flex;
    width: var(--s6);
    background: var(--muted);
    border-radius: var(--r-pill);
    padding: var(--s1);
  }
  .audio i:before {
    content: "";
    width: var(--s3);
    height: var(--s3);
    border-radius: 50%;
    background: var(--bg);
  }
  .audio[aria-pressed="true"] i {
    background: var(--accent);
    justify-content: flex-end;
  }
  .row {
    display: flex;
    align-items: center;
    gap: var(--s4);
    min-height: 36px; /* geometry */
  }
  .grow {
    flex: 1;
  }
  .seg {
    display: flex;
    background: var(--panel-2);
    border-radius: var(--r-pill);
    padding: var(--s1);
  }
  .seg button {
    flex: 1;
    border: none;
    background: transparent;
    padding: var(--s2) var(--s4);
    border-radius: var(--r-pill);
    color: var(--muted-hi);
  }
  .seg button.on {
    background: var(--bg);
    color: var(--text);
    font-weight: var(--w-bold);
  }
  .size {
    flex: 1;
    min-width: 200px; /* geometry */
    display: flex;
    align-items: center;
    gap: var(--s3);
  }
  #tracks .note,
  #formats .note {
    margin: 0 0 var(--s3);
    color: var(--muted);
    font-size: var(--t-sm);
  }
  .size.note {
    color: var(--muted);
    font-size: var(--t-sm);
  }
  .slider {
    position: relative;
    flex: 1;
    height: 22px; /* geometry */
  }
  .slider .fill {
    position: absolute;
    left: 0;
    top: 8px; /* geometry */
    height: 6px; /* geometry */
    border-radius: var(--r-sm);
    pointer-events: none;
  }
  .slider::before {
    content: "";
    position: absolute;
    left: 0;
    right: 0;
    top: 8px; /* geometry */
    height: 6px; /* geometry */
    border-radius: var(--r-sm);
    background: var(--panel-2);
  }
  .slider .fill {
    background: var(--accent);
  }
  .slider.warn .fill {
    background: var(--warn);
  }
  .slider input {
    position: absolute;
    inset: 0;
    width: 100%;
    margin: 0;
    background: transparent;
    appearance: none;
    cursor: pointer;
  }
  .slider input::-webkit-slider-runnable-track {
    height: 22px; /* geometry */
    background: transparent;
  }
  .slider input::-webkit-slider-thumb {
    appearance: none;
    width: 16px; /* geometry */
    height: 16px; /* geometry */
    margin-top: 3px; /* geometry */
    border-radius: 50%;
    background: var(--text);
    box-shadow: var(--shadow);
  }
  .slider.warn input::-webkit-slider-thumb {
    box-shadow: 0 0 0 3px var(--warn-ring); /* geometry */
  }
  .val {
    border: none;
    background: transparent;
    font-weight: var(--w-bold);
    font-size: var(--t-md);
    white-space: nowrap;
    padding: var(--s1) var(--s2);
    border-radius: var(--r-sm);
    min-width: 72px; /* geometry */
    text-align: right;
  }
  .val:hover {
    background: var(--panel-2);
  }
  .val.warn {
    color: var(--warn);
  }
  .val small {
    color: var(--muted);
    font-size: var(--t-xs);
    margin-left: var(--s1);
    font-weight: var(--w-regular);
  }
  .typed {
    width: 72px; /* geometry */
    padding: var(--s1) var(--s2);
    border-radius: var(--r-sm);
    border: 1px solid var(--accent);
    background: var(--panel-2);
    color: var(--text);
    font: inherit;
    font-weight: var(--w-bold);
    text-align: right;
  }
  .chips {
    display: flex;
    gap: var(--s2);
  }
  .chip {
    font-size: var(--t-sm);
    padding: var(--s1) var(--s3);
    border-radius: var(--r-pill);
    border: 1px solid var(--line);
    background: transparent;
    color: var(--muted-hi);
  }
  .chip.on {
    border-color: var(--accent);
    color: var(--text);
    background: var(--accent-soft);
  }
  .line {
    display: flex;
    align-items: center;
    gap: var(--s3);
    flex-wrap: wrap;
    margin-top: var(--s3);
    padding-top: var(--s3);
    border-top: 1px dashed var(--line);
  }
  .line.quiet {
    border-top: none;
    margin-top: var(--s1);
    padding-top: 0;
    font-size: var(--t-sm);
  }
  .dot {
    width: 18px; /* geometry */
    height: 18px; /* geometry */
    border-radius: 50%;
    background: var(--warn);
    color: var(--on-warn);
    display: grid;
    place-items: center;
    font-weight: var(--w-bold);
    font-size: var(--t-sm);
    flex: none;
  }
  .fix {
    font-size: var(--t-sm);
    padding: var(--s1) var(--s3);
    border-radius: var(--r-pill);
    border: 1px solid var(--warn);
    color: var(--warn);
    font-weight: var(--w-bold);
    background: transparent;
  }
  .fix:hover {
    background: var(--warn-soft);
  }
  .prog {
    display: flex;
    flex-direction: column;
  }
  .prog-top {
    display: flex;
    justify-content: space-between;
    color: var(--muted);
    font-size: var(--t-sm);
    margin-bottom: var(--s2);
  }
  .prog-top b {
    color: var(--text);
    font-weight: var(--w-bold);
  }
  .bar {
    height: 6px; /* geometry */
    border-radius: var(--r-sm);
    background: var(--panel-2);
    overflow: hidden;
  }
  .bar i {
    display: block;
    height: 100%;
    background: var(--accent);
    border-radius: var(--r-sm);
    transition: width 0.2s linear;
  }
  .prog-actions {
    text-align: right;
    margin-top: var(--s2);
  }
  .check {
    color: var(--ok);
    font-weight: var(--w-bold);
    font-size: var(--t-lg);
  }
  .result {
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .err {
    color: var(--warn);
  }
  .details {
    margin: var(--s2) 0 0;
    padding: var(--s2) var(--s3);
    border-top: 1px solid var(--line);
    font-size: var(--t-sm);
    list-style: none;
    user-select: text;
    max-height: 160px; /* geometry */
    overflow: auto;
  }
  .details code {
    display: block;
    color: var(--muted);
    white-space: pre-wrap;
    margin: var(--s1) 0 var(--s2);
  }
  @media (max-width: 1100px) { /* geometry */
    /* geometry */
    .format {
      display: none;
    }
    .row {
      gap: var(--s2);
      flex-wrap: wrap;
    }
    .row > .btn {
      padding-inline: var(--s2);
    }
    .row .summary {
      font-size: var(--t-sm);
    }
  }
  @media (max-width: 940px) { /* geometry */
    .long {
      display: none;
    }
    .short,
    .summary i:not(.long) {
      display: block;
    }
  }
</style>
