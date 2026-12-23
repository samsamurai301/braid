<script lang="ts">
  // A whole diff at once: two commits compared, one with the files on disk, a
  // stash's changes, or what a stash has against the files on disk. The files
  // come from the diff itself.
  import ArrowLeftRight from '@lucide/svelte/icons/arrow-left-right';
  import Ellipsis from '@lucide/svelte/icons/ellipsis';
  import MapIcon from '@lucide/svelte/icons/map';
  import { stashApply, stashDrop } from '../actions.ts';
  import { failure } from '../api.ts';
  import { countLines } from '../diff.ts';
  import { fileMenu } from '../menus.ts';
  import { showOnMap } from '../onmap.ts';
  import { patchItems, patchName } from '../patches.ts';
  import { repo } from '../store.svelte.ts';
  import type { DiffFile, FileItem, PatchOf } from '../types.ts';
  import DiffView from './DiffView.svelte';
  import EmptyDiff from './EmptyDiff.svelte';
  import FileList from './FileList.svelte';

  let {
    base = null,
    sha = null,
    stash = null,
    disk = false,
    names = null,
    note = '',
    onswap,
    onstop,
  }: {
    base?: string | null;
    sha?: string | null;
    stash?: number | null;
    /** `base` against the files on disk. */
    disk?: boolean;
    /** What the two sides were named by. */
    names?: { base: string; sha: string } | null;
    /** Said after the names. */
    note?: string;
    onswap?: () => void;
    onstop?: () => void;
  } = $props();

  const from = $derived(names?.base ?? repo.nameOf(base ?? ''));
  const to = $derived(names?.sha ?? (disk ? 'working tree' : repo.nameOf(sha ?? '')));

  let files = $state.raw<DiffFile[]>([]);
  let loaded = $state(false);
  let error = $state<string | null>(null);
  let path = $state<string | null>(null);
  let full = $state(false);

  const onDisk = $derived(stash !== null && repo.stashOnDisk);
  const info = $derived(stash !== null ? repo.refs?.stashes.find((s) => s.index === stash) : null);

  /** What is compared, in the words braidd takes. */
  const of = $derived<PatchOf>(
    stash !== null
      ? { from: onDisk ? 'stash-work' : 'stash', index: stash }
      : disk
        ? { from: 'tree', base: base ?? undefined }
        : { from: 'range', base: base ?? undefined, sha: sha ?? undefined },
  );
  const patch = $derived(patchName(stash !== null ? `${info?.message || `stash-${stash}`}${onDisk ? '-to-disk' : ''}` : `${from}-to-${to}`));

  $effect(() => {
    const api = repo.api;
    const q = of;
    const opts = { ws: repo.ws, context: repo.context, full };
    void repo.version;
    if (!api) return;
    let gone = false;
    error = null;
    api
      .diff({ ...q, ...opts })
      .then((d) => {
        if (gone) return;
        files = d.files;
        loaded = true;
        if (!d.files.some((f) => f.path === path)) path = d.files[0]?.path ?? null;
      })
      .catch((e: unknown) => {
        if (!gone) error = failure(e).message;
      });
    return () => {
      gone = true;
    };
  });

  const items = $derived<FileItem[]>(
    files.map((f) => {
      const n = countLines(f);
      return { path: f.path, orig: f.orig, status: f.status, added: n.added, removed: n.removed, binary: f.binary };
    }),
  );
  const file = $derived(files.find((f) => f.path === path) ?? null);
</script>

{#snippet more()}
  {#if files.length}
    <button
      class="bd-btn bd-btn--sm bd-btn--ghost icon"
      aria-label="Show on the map"
      title="Show these changes on the map"
      onclick={() =>
        void (stash !== null
          ? showOnMap(of, `stash@{${stash}}${onDisk ? ' → on disk' : ''}`, info?.message ?? '')
          : showOnMap(of, `${from} → ${to}`, ''))}
    >
      <MapIcon size={16} strokeWidth={1.5} aria-hidden="true" />
    </button>
    <button
      class="bd-btn bd-btn--sm bd-btn--ghost icon"
      aria-label="Patch of these changes"
      title="Copy or save these changes as a patch"
      onclick={(e) => repo.openMenu('These changes', patchItems(of, [], patch), e.currentTarget)}
    >
      <Ellipsis size={16} strokeWidth={1.5} aria-hidden="true" />
    </button>
  {/if}
{/snippet}

<section class="range" aria-label={stash !== null ? `Stash ${stash}` : `Comparing ${from} with ${to}`}>
  <header>
    {#if stash !== null}
      <h2>{info?.message || `stash@{${stash}}`}{#if onDisk}{' '}<span class="against">→ on disk</span>{/if}</h2>
      <button class="bd-btn bd-btn--sm" aria-pressed={onDisk} onclick={() => (repo.stashOnDisk = !onDisk)}>Compare with disk</button>
      <button class="bd-btn bd-btn--sm" onclick={() => stashApply(stash as number, false)}>Apply</button>
      <button class="bd-btn bd-btn--sm" onclick={() => stashApply(stash as number, true)}>Pop</button>
      <button class="bd-btn bd-btn--sm bd-btn--ghost danger" onclick={() => info && stashDrop([info])}>Drop</button>
      {@render more()}
    {:else}
      <h2>
        Comparing <span class="mono">{from}</span> → <span class="mono">{to}</span>
      </h2>
      {#if note}<span class="note">{note}</span>{/if}
      {#if onswap}
        <button class="bd-btn bd-btn--sm" onclick={onswap}>
          <ArrowLeftRight size={16} strokeWidth={1.5} aria-hidden="true" />
          Swap
        </button>
      {/if}
      {@render more()}
      {#if onstop}<button class="bd-btn bd-btn--sm bd-btn--ghost" onclick={onstop}>Stop comparing</button>{/if}
    {/if}
  </header>
  {#if error}
    <p class="msg" role="alert">{error}</p>
  {:else if !loaded}
    <p class="msg">Loading…</p>
  {:else}
    <div class="split">
      <FileList
        files={items}
        selected={path}
        label="Changed files"
        onselect={(p) => (path = p)}
        onmenu={(p, at) => repo.openMenu(p, fileMenu(p, stash === null ? sha : null, of, files.find((f) => f.path === p)?.orig ?? null), at)}
      />
      {#if file}
        <DiffView
          {file}
          oldRev={stash === null ? base : !info ? null : onDisk ? info.sha : `${info.sha}^1`}
          newRev={disk || onDisk ? 'WORK' : stash === null ? sha : (info?.sha ?? null)}
          onLoadAll={() => (full = true)}
        />
      {:else if repo.ws !== 'none'}
        <EmptyDiff />
      {:else}
        <p class="msg">
          {onDisk
            ? 'The files this stash changed are the same on disk.'
            : stash !== null
              ? 'This stash has no changes.'
              : disk
                ? 'Your files are the same as there.'
                : 'These commits have the same content.'}
        </p>
      {/if}
    </div>
  {/if}
</section>

<style>
  .range {
    display: grid;
    grid-template-rows: auto minmax(0, 1fr);
    min-height: 0;
    min-width: 0;
    background: var(--surface-raised);
  }
  header {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-3) var(--space-4);
    border-bottom: 1px solid var(--line);
  }
  h2 {
    flex: 1;
    margin: 0;
    font: var(--heading);
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .mono {
    font: var(--code);
  }
  .bd-btn[aria-pressed='true'] {
    background: var(--accent-soft);
  }
  .against {
    color: var(--ink-muted);
  }
  .note {
    flex: none;
    font: var(--body-sm);
    color: var(--ink-muted);
  }
  .danger {
    color: var(--crit);
  }
  .icon {
    width: 26px;
    padding: 0;
    justify-content: center;
  }
  .split {
    display: grid;
    grid-template-columns: minmax(180px, 280px) minmax(0, 1fr);
    min-height: 0;
  }
  .msg {
    margin: var(--space-4);
    font: var(--body-sm);
    color: var(--ink-muted);
  }
</style>
