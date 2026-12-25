<script lang="ts">
  import { onMount } from "svelte";
  import { open } from "@tauri-apps/plugin-dialog";
  import { openUrl } from "@tauri-apps/plugin-opener";
  import { getVersion } from "@tauri-apps/api/app";
  import { cacheSize, clearCache, type AudioDefault, type SaveTo, type Settings } from "$lib/api";
  import { fmtMb } from "$lib/format";
  import Menu from "./Menu.svelte";
  import SizeBox from "./SizeBox.svelte";

  let {
    settings,
    onchange,
    oncleared,
  }: { settings: Settings; onchange: (s: Settings) => void; oncleared: () => void } = $props();

  let cached: number | null = $state(null);
  let clearing: "no" | "busy" | "done" | "failed" = $state("no");

  async function clear() {
    clearing = "busy";
    try {
      cached = await clearCache();
      oncleared();
      clearing = "done";
    } catch {
      clearing = "failed";
    }
  }

  let version = $state("");
  onMount(() => {
    getVersion().then((v) => (version = v));
    cacheSize()
      .then((n) => (cached = n))
      .catch(() => {});
  });

  const set = (patch: Partial<Settings>) => onchange({ ...settings, ...patch });

  async function chooseFolder(): Promise<string | null> {
    const picked = await open({ directory: true, title: "Always save clips to…" });
    return typeof picked === "string" ? picked : null;
  }

  async function pickSaveTo(v: SaveTo) {
    if (v === "folder" && !settings.folder) {
      const f = await chooseFolder();
      if (!f) return;
      set({ saveTo: v, folder: f });
    } else {
      set({ saveTo: v });
    }
  }

  async function changeFolder() {
    const f = await chooseFolder();
    if (f) set({ saveTo: "folder", folder: f });
  }

  const saveOptions: [SaveTo, string][] = [
    ["ask", "Ask every time"],
    ["nextToOriginal", "Next to the original recording"],
    ["folder", "Always this folder"],
  ];
  const audioOptions: [AudioDefault, string][] = [
    ["first", "First track"],
    ["all", "All tracks"],
    ["last", "Same as last time"],
  ];
</script>

<div class="page" role="main">
  <div class="column">
    <section class="row">
      <div>
        <h3>Save clips to</h3>
        {#if settings.saveTo === "folder" && settings.folder}
          <p class="path">{settings.folder}</p>
        {:else}
          <p>Where the Save button puts your files.</p>
        {/if}
      </div>
      <div class="keys">
        {#if settings.saveTo === "folder"}<button class="btn" onclick={changeFolder}>Change…</button>{/if}
        <Menu id="save-options" name="Save clips to" label={saveOptions.find(([v]) => v === settings.saveTo)![1]} width={230}>
          {#snippet children(close)}
            {#each saveOptions as [value, label] (value)}
              <button
                role="menuitemradio"
                aria-checked={settings.saveTo === value}
                onclick={() => {
                  close();
                  pickSaveTo(value);
                }}>{label}</button
              >
            {/each}
          {/snippet}
        </Menu>
      </div>
    </section>
    <section class="row">
      <div>
        <h3 id="clip-h">Copy after saving</h3>
        <p>So you can paste the files straight into a chat.</p>
      </div>
      <button class="toggle" role="switch" aria-checked={settings.copyToClipboard} aria-labelledby="clip-h"
        onclick={() => set({ copyToClipboard: !settings.copyToClipboard })}><i></i></button>
    </section>

    <h2>When a recording opens</h2>
    <section class="row">
      <div>
        <h3>Size</h3>
        <p>The largest size for each clip. You can still change it for each recording.</p>
      </div>
      <SizeBox
        id="start-size"
        name="Size when a recording opens"
        limit={{ mode: settings.startMode, targetMb: settings.targetMb }}
        onpick={(mb) => set(mb === null ? { startMode: "original" } : { startMode: "shrink", targetMb: mb })}
      />
    </section>
    <section class="row">
      <div>
        <h3>Sound</h3>
        <p>Which tracks end up in the clip.</p>
      </div>
      <Menu id="start-sound" name="Sound when a recording opens" label={audioOptions.find(([v]) => v === settings.audio)![1]}>
        {#snippet children(close)}
          {#each audioOptions as [value, label] (value)}
            <button
              role="menuitemradio"
              aria-checked={settings.audio === value}
              onclick={() => {
                set({ audio: value });
                close();
              }}>{label}</button
            >
          {/each}
        {/snippet}
      </Menu>
    </section>

    <h2>Storage</h2>
    <section class="row">
      <div>
        <h3>Temporary files{cached === null ? "" : `, ${fmtMb(cached)}`}</h3>
        <p role="status">
          {#if clearing === "done"}
            Cleared.{cached ? " The open recording keeps its preview." : ""}
          {:else if clearing === "failed"}
            Couldn't clear them. Try again in a moment.
          {:else}
            Copied clips and previews, deleted after 7 days. If you clear them now, clips you copied can't be pasted
            anymore. Saved clips are safe.
          {/if}
        </p>
      </div>
      <button class="btn" onclick={clear} disabled={clearing === "busy" || !cached}>Clear</button>
    </section>

    <footer>
      shrink {version}
      <button onclick={() => openUrl(`https://github.com/asunoaim/shrink/releases/tag/v${version}`)}>What's new</button>
      <button onclick={() => openUrl("https://github.com/asunoaim/shrink")}>GitHub</button>
    </footer>
  </div>
</div>

<style>
  .page {
    flex: 1;
    overflow: auto;
    padding: var(--s1) var(--s4) 20px; /* geometry */
    scrollbar-width: thin;
    scrollbar-color: var(--field-line) transparent;
  }
  .column {
    width: min(660px, 100%); /* geometry */
    margin: 0 auto;
  }
  h2 {
    margin: 26px 0 2px; /* geometry */
    font-size: 17px; /* geometry */
    font-weight: var(--w-bold);
  }
  .row {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    align-items: center;
    gap: var(--s5);
    padding: 14px 0; /* geometry */
    border-bottom: 1px solid var(--line);
  }
  h3 {
    margin: 0;
    font-size: 14px; /* geometry */
    font-weight: var(--w-bold);
  }
  p {
    max-width: 52ch;
    margin: 2px 0 0;
    color: var(--muted);
    line-height: 1.35;
  }
  .path {
    max-width: none;
    overflow-wrap: anywhere;
    user-select: text;
  }
  .keys {
    display: flex;
    gap: var(--s2);
  }
  .toggle {
    position: relative;
    width: 42px; /* geometry */
    height: 24px; /* geometry */
    padding: 0;
    border: none;
    border-radius: 7px; /* geometry */
    background: var(--field);
    box-shadow: inset 0 0 0 1px var(--field-line);
  }
  .toggle i {
    position: absolute;
    left: 3px; /* geometry */
    top: 3px; /* geometry */
    width: 18px; /* geometry */
    height: 18px; /* geometry */
    border-radius: var(--r-sm);
    background: var(--muted);
    transition: transform 0.16s ease-out;
  }
  .toggle[aria-checked="true"] {
    background: var(--accent);
    box-shadow: none;
  }
  .toggle[aria-checked="true"] i {
    background: var(--on-accent);
    transform: translateX(18px); /* geometry */
  }
  footer {
    display: flex;
    gap: var(--s4);
    margin-top: 20px; /* geometry */
    color: var(--muted);
  }
  footer button {
    padding: 0;
    border: none;
    background: none;
    color: var(--muted-hi);
    text-decoration: underline;
    text-underline-offset: 3px; /* geometry */
  }
</style>
