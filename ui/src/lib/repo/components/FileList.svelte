<script lang="ts">
  // Changed files as a list or a folder tree, with status letters, line
  // counts, a filter, arrow keys and a menu per file.
  import ListTree from '@lucide/svelte/icons/list-tree';
  import List from '@lucide/svelte/icons/list';
  import { listMove } from '../keys.ts';
  import { savePref } from '../store.svelte.ts';
  import { splitPath, statusLetter, statusWord } from '../text.ts';
  import { fileTree, flattenFiles } from '../tree.ts';
  import type { FileItem as Item } from '../types.ts';

  let {
    files,
    selected,
    label,
    onselect,
    onmenu,
  }: {
    files: Item[];
    selected: string | null;
    label: string;
    onselect: (path: string) => void;
    onmenu?: (path: string, at: { x: number; y: number } | HTMLElement) => void;
  } = $props();

  function loadTree(): boolean {
    try {
      return localStorage.getItem('braid.file-tree') === '1';
    } catch {
      return false;
    }
  }

  let tree = $state(loadTree());
  let filter = $state('');

  const shown = $derived.by(() => {
    const q = filter.trim().toLowerCase();
    return q ? files.filter((f) => f.path.toLowerCase().includes(q)) : files;
  });
  const rows = $derived(tree ? flattenFiles(fileTree(shown, (f) => f.path)) : null);
  const order = $derived(rows ? rows.filter((r) => r.file).map((r) => r.file as Item) : shown);
  const at = $derived(order.findIndex((f) => f.path === selected));

  function setTree(v: boolean): void {
    tree = v;
    savePref('braid.file-tree', v ? '1' : '0');
  }

  function onKey(e: KeyboardEvent): void {
    const next = listMove(e.key, at, order.length);
    if (next !== null) {
      e.preventDefault();
      const f = order[next];
      if (f) {
        onselect(f.path);
        document.getElementById(`f-${CSS.escape(f.path)}`)?.scrollIntoView({ block: 'nearest' });
      }
    } else if ((e.key === 'ContextMenu' || (e.key === 'F10' && e.shiftKey)) && selected && onmenu) {
      e.preventDefault();
      const el = document.getElementById(`f-${CSS.escape(selected)}`);
      if (el) onmenu(selected, el);
    }
  }

  function counts(f: Item): string {
    if (f.binary) return 'binary';
    const parts: string[] = [];
    if (f.added) parts.push(`${f.added} added`);
    if (f.removed) parts.push(`${f.removed} removed`);
    return parts.join(', ');
  }
</script>

{#snippet row(f: Item, name: string, depth: number)}
  {@const sp = splitPath(f.path)}
  <li
    id="f-{f.path}"
    role="option"
    tabindex="-1"
    aria-selected={f.path === selected}
    aria-label="{statusWord(f.status)}: {f.path}{counts(f) ? `, ${counts(f)}` : ''}"
    class:sel={f.path === selected}
    style:padding-left="calc({depth} * var(--space-4) + var(--space-3))"
    onclick={() => onselect(f.path)}
    oncontextmenu={(e) => {
      if (!onmenu) return;
      e.preventDefault();
      onselect(f.path);
      onmenu(f.path, { x: e.clientX, y: e.clientY });
    }}
    onkeydown={() => {}}
  >
    <span class="st st-{statusLetter(f.status)}" aria-hidden="true">{statusLetter(f.status)}</span>
    <span class="name" title={f.orig && f.orig !== f.path ? `${f.orig} → ${f.path}` : f.path}>
      {#if tree}{name}{:else}<span class="dir">{sp.dir}</span>{sp.name}{/if}
    </span>
    {#if !f.binary && (f.added || f.removed)}
      <span class="n" aria-hidden="true">
        {#if f.added}<span class="bd-add">+{f.added}</span>{/if}
        {#if f.removed}<span class="bd-del">−{f.removed}</span>{/if}
      </span>
    {/if}
  </li>
{/snippet}

<div class="files">
  <div class="top">
    <input type="search" placeholder="Filter files" aria-label="Filter files" bind:value={filter} autocomplete="off" spellcheck="false" />
    <span class="seg" role="group" aria-label="Show files as">
      <button class="bd-btn bd-btn--sm bd-btn--ghost" aria-pressed={!tree} aria-label="List" title="List" onclick={() => setTree(false)}>
        <List size={16} strokeWidth={1.5} aria-hidden="true" />
      </button>
      <button class="bd-btn bd-btn--sm bd-btn--ghost" aria-pressed={tree} aria-label="Folders" title="Folders" onclick={() => setTree(true)}>
        <ListTree size={16} strokeWidth={1.5} aria-hidden="true" />
      </button>
    </span>
  </div>
  <ul
    role="listbox"
    aria-label={label}
    tabindex="0"
    aria-activedescendant={selected ? `f-${selected}` : undefined}
    onkeydown={onKey}
  >
    {#if rows}
      {#each rows as r (r.id)}
        {#if r.file}
          {@render row(r.file, r.name, r.depth)}
        {:else}
          <li class="folder" role="presentation" style:padding-left="calc({r.depth} * var(--space-4) + var(--space-3))">
            {r.name}/
          </li>
        {/if}
      {/each}
    {:else}
      {#each shown as f (f.path)}
        {@render row(f, f.path, 0)}
      {/each}
    {/if}
    {#if !shown.length}
      <li class="none" role="presentation">{files.length ? 'No file matches.' : 'No files changed.'}</li>
    {/if}
  </ul>
</div>

<style>
  .files {
    display: grid;
    grid-template-rows: auto minmax(0, 1fr);
    min-height: 0;
    border-right: 1px solid var(--line);
    background: var(--surface-raised);
  }
  .top {
    display: flex;
    gap: var(--space-1);
    padding: var(--space-2);
    border-bottom: 1px solid var(--line);
  }
  input {
    flex: 1;
    min-width: 0;
    font: var(--body-sm);
    color: var(--ink);
    background: var(--surface-sunken);
    border: 1px solid var(--line);
    border-radius: var(--radius-md);
    height: 26px;
    padding: 0 var(--space-2);
  }
  .seg {
    display: inline-flex;
    gap: 2px;
    padding: 2px;
    border-radius: var(--radius-md);
    background: var(--surface-sunken);
  }
  .seg .bd-btn {
    width: 26px;
    height: 22px;
    padding: 0;
    justify-content: center;
    color: var(--ink-muted);
  }
  .seg .bd-btn[aria-pressed='true'] {
    background: var(--surface-raised);
    color: var(--ink);
    box-shadow: inset 0 0 0 1px var(--line-strong);
  }
  ul {
    list-style: none;
    margin: 0;
    padding: var(--space-1) 0;
    overflow: auto;
    outline: none;
    scrollbar-color: var(--line-strong) transparent;
    scrollbar-width: thin;
  }
  ul:focus-visible li.sel {
    box-shadow: inset 0 0 0 var(--stroke-strong) var(--accent);
  }
  li {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    min-height: 26px;
    padding-right: var(--space-3);
    font: var(--body-sm);
    cursor: default;
  }
  li[role='option']:hover {
    background: var(--surface-sunken);
  }
  li.sel {
    background: var(--accent-soft);
  }
  .folder {
    font: var(--code-sm);
    color: var(--ink-muted);
  }
  .st {
    flex: none;
    width: 16px;
    text-align: center;
    font: 600 var(--code-sm-size) / 1 var(--font-mono);
    color: var(--ink-muted);
  }
  .st-A,
  .st-N {
    color: var(--ok);
  }
  .st-D {
    color: var(--crit);
  }
  .st-U {
    color: var(--warn);
  }
  .name {
    flex: 1;
    min-width: 0;
    font: var(--code-sm);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    direction: ltr;
  }
  .dir {
    color: var(--ink-muted);
  }
  .n {
    flex: none;
    display: flex;
    gap: var(--space-1);
    font: var(--code-sm);
  }
  .none {
    padding: var(--space-3);
    font: var(--body-sm);
    color: var(--ink-muted);
  }
</style>
