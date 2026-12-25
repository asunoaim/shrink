<script lang="ts">
  import { onMount } from "svelte";
  import { check, type Update } from "@tauri-apps/plugin-updater";
  import { relaunch } from "@tauri-apps/plugin-process";

  // `installing` covers only the last step, when the app closes. Work can go on during the download.
  let { busy, installing = $bindable(false) }: { busy: boolean; installing?: boolean } = $props();

  let update: Update | null = $state(null);
  let status: "idle" | "downloading" | "ready" | "failed" = $state("idle");
  let percent = $state(0);

  onMount(() => {
    // quiet when offline or when there's nothing new
    check()
      .then((u) => (update = u))
      .catch(() => {});
  });

  async function download() {
    if (!update) return;
    status = "downloading";
    percent = 0;
    let total = 0;
    let got = 0;
    try {
      await update.download((e) => {
        if (e.event === "Started") total = e.data.contentLength ?? 0;
        if (e.event === "Progress") {
          got += e.data.chunkLength;
          percent = total ? Math.round((got / total) * 100) : 0;
        }
      });
      status = "ready";
    } catch {
      status = "failed";
    }
  }

  async function install() {
    if (!update || busy || installing) return;
    installing = true;
    try {
      await update.install();
      await relaunch();
    } catch {
      installing = false;
      status = "failed";
    }
  }
</script>

{#if update}
  <div class="notice" title={update.body ?? ""}>
    {#if installing}
      <span>Restarting…</span>
    {:else if status === "downloading"}
      <span>Downloading {percent}%</span>
    {:else if status === "ready"}
      <span>Update ready</span>
      <button class="btn" onclick={install} disabled={busy} title={busy ? "Finish saving first" : ""}>Restart</button>
    {:else if status === "failed"}
      <span>Update failed.</span>
      <button class="btn" onclick={download}>Retry</button>
    {:else}
      <span>Version {update.version} is out</span>
      <button class="btn" onclick={download}>Update</button>
    {/if}
  </div>
{/if}

<style>
  .notice {
    display: flex;
    align-items: center;
    gap: var(--s2);
    margin-right: var(--s1);
    color: var(--muted-hi);
    white-space: nowrap;
  }
</style>
