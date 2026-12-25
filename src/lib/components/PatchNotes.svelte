<script lang="ts">
  const files = import.meta.glob<string>("/docs/releases/[0-9]*.md", {
    query: "?raw", import: "default", eager: true,
  });

  // Show the change list from each release, without download instructions or issue links.
  const releases = Object.entries(files)
    .sort(([a], [b]) => b.localeCompare(a, "en", { numeric: true }))
    .map(([path, text]) => ({
      version: path.split("/").pop()!.replace(/\.md$/, ""),
      title: text.match(/^## [^:]+: (.+)/)?.[1],
      changes: Array.from(text.matchAll(/^- (.+)/gm), ([, line]) => line.replaceAll("*", "")),
    }));

  let dialog: HTMLDialogElement;
</script>

<button class="btn" aria-haspopup="dialog" onclick={() => dialog.showModal()}>Patch notes</button>
<dialog bind:this={dialog} aria-labelledby="notes-title">
  <form method="dialog">
    <h2 id="notes-title">Patch notes</h2>
    <button class="btn">Close</button>
  </form>
  <div class="history">
    {#each releases as release, index}
      <details open={index === 0}>
        <summary><strong>{release.version}</strong> {release.title ?? ""}</summary>
        <ul>
          {#each release.changes as change}
            <li>{change}</li>
          {/each}
        </ul>
      </details>
    {/each}
  </div>
</dialog>

<style>
  dialog {
    width: 540px; /* geometry */
    max-height: 85vh;
  }
  dialog[open] {
    display: flex;
    flex-direction: column;
  }
  form {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: var(--s4) var(--s5);
    border-bottom: 1px solid var(--line);
  }
  h2 {
    margin: 0;
    font-size: 18px; /* geometry */
    font-weight: var(--w-bold);
  }
  .history {
    padding: 0 var(--s5);
    overflow: auto;
  }
  details + details {
    border-top: 1px solid var(--line);
  }
  summary {
    cursor: pointer;
    padding: var(--s4) 0;
    outline-offset: -2px;
    color: var(--muted-hi);
  }
  summary:hover, details[open] summary {
    color: var(--text);
  }
  strong {
    margin: 0 var(--s2);
    font-variant-numeric: tabular-nums;
    font-weight: var(--w-bold);
  }
    ul {
    margin: 0;
    padding: 0 0 var(--s4) var(--s4);
    line-height: 1.5;
    color: var(--muted-hi);
    user-select: text;
  }
  li + li {
    margin-top: var(--s2);
  }
  li::marker {
    color: var(--muted);
  }
</style>
