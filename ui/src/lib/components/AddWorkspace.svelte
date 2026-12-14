<script lang="ts">
  // Adding a workspace from the app: the first-run screen when Braid maps
  // nothing yet, and a dialog over the map after that. It does what
  // `braid init <folder>` does, after showing what it found.
  import { onMount, tick } from 'svelte';
  import { ApiError } from '../api.ts';
  import { app } from '../app.svelte.ts';
  import { byGroup, count, found, sample } from '../folders.ts';
  import type { FolderPreview, FolderSuggestion } from '../types.ts';

  let { dialog = false }: { dialog?: boolean } = $props();

  let suggestions = $state<FolderSuggestion[] | null>(null);
  let path = $state('');
  let preview = $state<FolderPreview | null>(null);
  let busy = $state<'looking' | 'mapping' | null>(null);
  let error = $state<string | null>(null);

  let box = $state<HTMLDialogElement>();
  let root = $state<HTMLElement>();
  let field = $state<HTMLInputElement>();

  const groups = $derived(preview ? byGroup(preview.repos) : []);

  onMount(() => {
    if (dialog) box?.showModal();
    app
      .suggestFolders()
      .then((s) => (suggestions = s))
      .catch(() => (suggestions = []));
    // The screen's one job: start where the typing goes.
    field?.focus();
  });

  function failure(e: unknown): string {
    return e instanceof ApiError ? e.message : 'Can’t reach braidd. Is it running?';
  }

  async function look(target: string): Promise<void> {
    if (!target.trim()) {
      error = 'Name the folder that holds your repos.';
      field?.focus();
      return;
    }
    busy = 'looking';
    error = null;
    try {
      preview = await app.previewFolder(target);
      path = preview.display;
    } catch (e) {
      error = failure(e);
      busy = null;
      await tick();
      field?.focus();
      return;
    }
    busy = null;
    await tick();
    root?.querySelector<HTMLElement>('.found .bd-btn--primary, .found .bd-btn')?.focus();
  }

  async function map(): Promise<void> {
    if (!preview) return;
    busy = 'mapping';
    error = null;
    try {
      await app.addWorkspace(preview.path);
      // This screen is gone; the keyboard goes to the new map.
      requestAnimationFrame(() => document.querySelector<HTMLElement>('.map')?.focus());
    } catch (e) {
      error = failure(e);
      busy = null;
    }
  }

  function openMapped(id: string): void {
    app.adding = false;
    app.open(id);
  }

  async function again(): Promise<void> {
    preview = null;
    error = null;
    await tick();
    field?.focus();
    field?.select();
  }

  function submit(e: SubmitEvent): void {
    e.preventDefault();
    void look(path);
  }
</script>

{#snippet body()}
  <section class="add" aria-labelledby="add-title" aria-busy={busy !== null} bind:this={root}>
    <h2 id="add-title">Map a folder of repos</h2>
    <p class="lede">
      Braid finds the git repos in a folder and draws them as one map. It reads them on this machine; nothing leaves it.
    </p>

    {#if !preview}
      {#if suggestions?.length}
        <h3 id="add-found">Found on this machine</h3>
        <ul class="suggestions" aria-labelledby="add-found">
          {#each suggestions as s (s.path)}
            <li>
              <button class="suggestion" disabled={busy !== null} onclick={() => look(s.path)}>
                <span class="where">{s.display}</span>
                <span class="n">{count(s.repos, 'repo')}</span>
                <span class="names">{sample(s.sample, s.repos)}</span>
              </button>
            </li>
          {/each}
        </ul>
      {/if}
      <form class="pick" onsubmit={submit}>
        <label for="add-folder">{suggestions?.length ? 'Or name a folder' : 'Folder'}</label>
        <div class="row">
          <input
            id="add-folder"
            bind:this={field}
            bind:value={path}
            placeholder="~/code"
            autocomplete="off"
            spellcheck="false"
            aria-describedby="add-hint"
            aria-invalid={error ? true : undefined}
          />
          <button type="submit" class="bd-btn" disabled={busy !== null}>
            {busy === 'looking' ? 'Looking…' : 'Look'}
          </button>
        </div>
        <p id="add-hint" class="hint">The folder that holds your repos. Start it with ~ for your home folder.</p>
      </form>
    {:else}
      <div class="found">
        <h3><code>{preview.display}</code></h3>
        {#if preview.repos.length === 0}
          <p>No git repos in this folder, or up to four folders down. Name the folder that holds them.</p>
          <div class="bd-actions">
            <button class="bd-btn" onclick={again}>Pick another folder</button>
          </div>
        {:else}
          <p class="summary">{found(preview)}</p>
          <ul class="groups">
            {#each groups.slice(0, 8) as g (g.group)}
              <li>
                <span class="group">{g.group}</span>
                <span class="names">{g.names.join(', ')}</span>
              </li>
            {/each}
            {#if groups.length > 8}
              <li class="more">and {count(groups.length - 8, 'more group')}</li>
            {/if}
          </ul>
          {#if preview.mapped}
            {@const mapped = preview.mapped}
            <p>Braid maps this folder already, as {preview.name}.</p>
            <div class="bd-actions">
              <button class="bd-btn bd-btn--primary" onclick={() => openMapped(mapped)}>Open {preview.name}</button>
              <button class="bd-btn bd-btn--ghost" onclick={again}>Pick another folder</button>
            </div>
          {:else}
            {#if preview.overlaps}
              <p class="note">Part of it is in the {preview.overlaps} workspace too, so those repos would show on both maps.</p>
            {/if}
            <p class="note">
              {#if preview.has_manifest}
                It has a <code>braid.toml</code> already: Braid keeps its names and groups.
              {:else}
                Braid writes <code>braid.toml</code> in this folder. Rename groups and repos there any time.
              {/if}
            </p>
            <div class="bd-actions">
              <button class="bd-btn bd-btn--primary" disabled={busy !== null} onclick={map}>
                {busy === 'mapping' ? 'Mapping…' : `Map ${count(preview.repos.length, 'repo')}`}
              </button>
              <button class="bd-btn bd-btn--ghost" disabled={busy !== null} onclick={again}>Pick another folder</button>
            </div>
          {/if}
        {/if}
      </div>
    {/if}

    {#if error}
      <p class="error" role="alert">{error}</p>
    {/if}
    <p class="status" role="status">
      {busy === 'mapping' && preview ? `Reading ${count(preview.repos.length, 'repo')}…` : ''}
    </p>
    <p class="cli">Or from a terminal: <code>braid init ~/code</code></p>
  </section>
{/snippet}

{#if dialog}
  <dialog
    bind:this={box}
    aria-labelledby="add-title"
    onclose={() => (app.adding = false)}
    onclick={(e) => {
      if (e.target === box && busy !== 'mapping') app.adding = false;
    }}
  >
    {@render body()}
  </dialog>
{:else}
  {@render body()}
{/if}

<style>
  .add {
    width: min(560px, 100%);
    display: grid;
    gap: var(--space-3);
    font: var(--body);
    color: var(--ink);
  }
  dialog {
    width: min(600px, calc(100vw - 2 * var(--space-4)));
    max-height: calc(100vh - 2 * var(--space-6));
    margin: 72px auto auto;
    padding: var(--space-5);
    border: 1px solid var(--line);
    border-radius: var(--radius-lg);
    background: var(--surface-raised);
    color: var(--ink);
    box-shadow: var(--shadow-pop);
    overflow-y: auto;
  }
  dialog::backdrop {
    background: color-mix(in srgb, var(--ink) 24%, transparent);
  }
  h2 {
    margin: 0;
    font: var(--title);
  }
  h3 {
    margin: var(--space-2) 0 0;
    font: var(--label);
    letter-spacing: var(--label-tracking);
    color: var(--ink-muted);
  }
  .found h3 {
    margin: 0;
  }
  p {
    margin: 0;
    color: var(--ink-muted);
  }
  .lede {
    max-width: 52ch;
  }
  .suggestions,
  .groups {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: var(--space-2);
  }
  .suggestion {
    width: 100%;
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    gap: 2px var(--space-3);
    padding: var(--space-2) var(--space-3);
    border: 1px solid var(--line);
    border-radius: var(--radius-md);
    background: var(--surface);
    color: var(--ink);
    font: var(--body-sm);
    text-align: left;
    cursor: pointer;
  }
  .suggestion:hover:not(:disabled) {
    border-color: var(--line-strong);
  }
  .suggestion:disabled {
    cursor: progress;
  }
  .where {
    font: var(--code);
    overflow-wrap: anywhere;
  }
  .n {
    font: var(--code-sm);
    font-variant-numeric: tabular-nums;
    color: var(--ink-muted);
  }
  .names {
    grid-column: 1 / -1;
    color: var(--ink-muted);
    overflow-wrap: anywhere;
  }
  .pick {
    display: grid;
    gap: var(--space-2);
    margin-top: var(--space-2);
  }
  label {
    font: var(--label);
    letter-spacing: var(--label-tracking);
    color: var(--ink-muted);
  }
  .row {
    display: flex;
    gap: var(--space-2);
  }
  input {
    flex: 1;
    min-width: 0;
    height: 32px;
    padding: 0 var(--space-2);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-md);
    background: var(--surface-sunken);
    color: var(--ink);
    font: var(--code);
  }
  input::placeholder {
    color: var(--ink-muted);
  }
  input[aria-invalid='true'] {
    border-color: var(--crit);
  }
  .hint,
  .cli,
  .note {
    font: var(--body-sm);
  }
  .found {
    display: grid;
    gap: var(--space-2);
    padding: var(--space-3);
    border: 1px solid var(--line);
    border-radius: var(--radius-md);
    background: var(--surface);
  }
  .found .bd-actions {
    flex-wrap: wrap;
    margin-top: var(--space-1);
  }
  .summary {
    color: var(--ink);
  }
  .groups li {
    display: grid;
    grid-template-columns: minmax(80px, max-content) minmax(0, 1fr);
    gap: var(--space-3);
    font: var(--body-sm);
  }
  .group {
    font: var(--code-sm);
    color: var(--ink);
    overflow-wrap: anywhere;
  }
  .groups .names {
    grid-column: auto;
  }
  .more {
    color: var(--ink-muted);
  }
  .error {
    color: var(--crit);
    overflow-wrap: anywhere;
  }
  .status:empty {
    display: none;
  }
  code {
    font: var(--code-sm);
    color: var(--ink);
    background: var(--surface-sunken);
    border-radius: var(--radius-sm);
    padding: 0 var(--space-1);
    overflow-wrap: anywhere;
  }
  .bd-btn:focus-visible,
  .suggestion:focus-visible,
  input:focus-visible {
    outline: var(--stroke-strong) solid var(--accent);
    outline-offset: 2px;
  }
  .bd-btn:disabled {
    opacity: 0.55;
    cursor: progress;
  }
</style>
