<script lang="ts">
  import File from '@lucide/svelte/icons/file';
  import Folder from '@lucide/svelte/icons/folder';
  import GitBranch from '@lucide/svelte/icons/git-branch';
  import GitCommit from '@lucide/svelte/icons/git-commit-horizontal';
  import Layers from '@lucide/svelte/icons/layers';
  import Package from '@lucide/svelte/icons/package';
  import Search from '@lucide/svelte/icons/search';
  import Zap from '@lucide/svelte/icons/zap';
  import { untrack } from 'svelte';
  import { api } from '../api.ts';
  import { app } from '../app.svelte.ts';
  import { type Item, matches, paletteActions } from '../palette.ts';
  import type { Hit } from '../types.ts';

  const icons: Record<Item['kind'], typeof File> = {
    git: GitBranch,
    commit: GitCommit,
    workspace: Layers,
    group: Layers,
    repo: GitBranch,
    package: Package,
    folder: Folder,
    file: File,
    action: Zap,
  };

  let dialog: HTMLDialogElement;
  /** What had focus when the palette opened, to give it back on close. */
  let opener: HTMLElement | null = null;
  let input = $state<HTMLInputElement | null>(null);
  let query = $state('');
  let hits = $state<Hit[]>([]);
  /** Commits and files of the repo, in the Repository view. */
  let things = $state.raw<Item[]>([]);
  let active = $state(0);
  let searching = $state(false);
  let timer: ReturnType<typeof setTimeout> | null = null;
  let seq = 0;

  const actions = $derived(paletteActions());

  /** The best actions come before commits and files, the rest after. */
  const BEST = 8;
  const MOST = 60;
  const git = $derived.by((): Item[] => {
    if (!app.palette || app.paletteMode !== 'repo') return [];
    const found = query.trim() ? (app.repoFind?.actions(query) ?? matches(app.repoActions, query)) : app.repoActions;
    return found.map((a) => ({ ...a, kind: 'git' as const }));
  });

  const items = $derived.by((): Item[] => {
    const q = query.trim().toLowerCase();
    if (app.paletteMode === 'workspaces' && !q) return actions.filter((a) => a.kind === 'workspace');
    if (app.paletteMode === 'repo') {
      if (!q) return git;
      const mine = [...git, ...matches(actions, query)];
      return [...mine.slice(0, BEST), ...things, ...mine.slice(BEST, MOST)];
    }
    const matched = q ? actions.filter((a) => a.label.toLowerCase().includes(q)) : actions;
    const found: Item[] = hits.map((h) => ({
      id: h.id,
      label: h.name,
      detail: h.path,
      kind: h.kind,
      run: () => {
        app.openMap();
        app.flyTo(h.id, h.lineage);
      },
    }));
    return q ? [...found, ...matched] : matched;
  });

  $effect(() => {
    if (app.palette && !dialog.open) {
      query = '';
      hits = [];
      things = [];
      active = 0;
      opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
      dialog.showModal();
      queueMicrotask(() => input?.focus());
    } else if (!app.palette && dialog.open) {
      dialog.close();
    }
  });

  /** Gives focus back where it came from or, when that is gone (the view
   * changed underneath), to the current view's main list or the map: never
   * leaves it on the palette's hidden field, where every key would count
   * as typing. */
  /** Escape or a click outside: close now and put focus back now, so the
   * next key never lands on the hidden field. */
  function dismiss(): void {
    app.palette = false;
    if (dialog.open) dialog.close();
    restoreFocus();
  }

  /** Focus is still on the palette (or nowhere) after it closed. */
  function stranded(): boolean {
    const a = document.activeElement;
    return !a || a === document.body || dialog.contains(a);
  }

  function restoreFocus(): void {
    const from = opener;
    opener = null;
    if (from?.isConnected && from !== document.body && !from.closest('dialog')) {
      from.focus();
      return;
    }
    // In order of preference: one selector list would return whichever
    // comes first in the page, which is always the sidebar.
    const wanted = app.view === 'repo' ? ['.main [role="listbox"]', '.main [role="tree"]', '[role="tree"]'] : ['.map'];
    const target = wanted.map((sel) => document.querySelector<HTMLElement>(sel)).find((el) => el !== null) ?? null;
    if (target) target.focus();
    else if (document.activeElement instanceof HTMLElement && dialog.contains(document.activeElement)) {
      document.activeElement.blur();
    }
  }

  $effect(() => {
    const q = query.trim();
    const ws = app.ws;
    active = 0;
    // Whatever is on its way answers an older query.
    seq += 1;
    if (timer) clearTimeout(timer);
    const find = app.paletteMode === 'repo' ? app.repoFind : null;
    if (app.palette && q.length > 1 && find) {
      searching = true;
      const mine = ++seq;
      timer = setTimeout(async () => {
        const found = await find.things(q).catch(() => []);
        if (mine !== seq) return;
        // They arrive above some rows: stay on the one picked.
        const on = untrack(() => items[active]?.id);
        things = found;
        active = Math.max(0, untrack(() => items.findIndex((x) => x.id === on)));
        searching = false;
      }, 120);
      return;
    }
    things = [];
    // Closed: no searches, so none lands after its workspace is gone.
    if (!app.palette || !q || !ws || app.paletteMode === 'repo') {
      hits = [];
      searching = false;
      return;
    }
    searching = true;
    const mine = ++seq;
    timer = setTimeout(async () => {
      try {
        const res = await api<Hit[]>(`/v1/search?ws=${encodeURIComponent(ws)}&q=${encodeURIComponent(q)}&limit=12`);
        if (mine === seq) hits = res;
      } catch {
        if (mine === seq) hits = [];
      } finally {
        if (mine === seq) searching = false;
      }
    }, 70);
  });

  function run(item: Item | undefined): void {
    if (!item) return;
    app.palette = false;
    item.run();
  }

  function onKeydown(e: KeyboardEvent): void {
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      active = Math.min(items.length - 1, active + 1);
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      active = Math.max(0, active - 1);
    } else if (e.key === 'Enter') {
      e.preventDefault();
      run(items[active]);
    }
  }

  // Keep the active row in view.
  $effect(() => {
    const id = items[active]?.id;
    if (id) document.getElementById(`opt-${CSS.escape(id)}`)?.scrollIntoView({ block: 'nearest' });
  });
</script>

<dialog
  bind:this={dialog}
  aria-label={app.paletteMode === 'repo' ? 'Git actions' : 'Fly to'}
  oncancel={(e) => {
    e.preventDefault();
    dismiss();
  }}
  onclose={() => {
    // The browser fires close a moment after the dialog shuts, and input
    // runs ahead of it: after Escape then ⌘K the palette is open again by
    // the time this arrives. It's stale then, and mustn't close it.
    if (dialog.open) return;
    app.palette = false;
    // After an action ran, it decides where focus goes; only rescue focus
    // left behind on the palette.
    if (stranded()) restoreFocus();
    else opener = null;
  }}
  onclick={(e) => {
    if (e.target === dialog) dismiss();
  }}
>
  <div class="box">
    <label class="field">
      <Search size={16} strokeWidth={1.5} aria-hidden="true" />
      <!-- The dialog's one field: focused as it opens, so no keystroke is lost. -->
      <!-- svelte-ignore a11y_autofocus -->
      <input
        bind:this={input}
        bind:value={query}
        onkeydown={onKeydown}
        autofocus
        placeholder={app.paletteMode === 'workspaces'
          ? 'Open a workspace'
          : app.paletteMode === 'repo'
            ? 'Find an action, a branch, a commit or a file'
            : 'Fly to a file, folder or repo'}
        role="combobox"
        aria-expanded="true"
        aria-controls="palette-list"
        aria-activedescendant={items[active] ? `opt-${items[active]?.id}` : undefined}
        aria-autocomplete="list"
        autocomplete="off"
        spellcheck="false"
      />
      <kbd class="bd-kbd">Esc</kbd>
    </label>

    <ul id="palette-list" role="listbox" aria-label="Results">
      {#each items as item, i (item.id)}
        {@const Icon = icons[item.kind]}
        <li
          id="opt-{item.id}"
          role="option"
          aria-selected={i === active}
          class:active={i === active}
          onclick={() => run(item)}
          onkeydown={() => {}}
          onpointermove={() => (active = i)}
        >
          <span class="icon"><Icon size={16} strokeWidth={1.5} aria-hidden="true" /></span>
          <span class="text">
            <span class="label">{item.label}</span>
            {#if item.detail}<span class="detail" class:mono={item.kind !== 'action' && item.kind !== 'git' && item.kind !== 'commit'}>{item.detail}</span>{/if}
          </span>
          {#if item.hint}<kbd class="bd-kbd">{item.hint}</kbd>{/if}
        </li>
      {:else}
        <li class="empty" role="presentation">
          {searching ? 'Searching…' : `Nothing matches “${query.trim()}”.`}
        </li>
      {/each}
    </ul>
  </div>
</dialog>

<style>
  dialog {
    width: min(560px, calc(100vw - 2 * var(--space-4)));
    max-height: min(520px, calc(100vh - 120px));
    margin: 72px auto auto;
    padding: 0;
    border: 1px solid var(--line);
    border-radius: var(--radius-lg);
    background: var(--surface-raised);
    color: var(--ink);
    box-shadow: var(--shadow-pop);
    overflow: hidden;
  }
  dialog::backdrop {
    background: color-mix(in srgb, var(--surface-sunken) 60%, transparent);
  }
  dialog[open] {
    animation: pop 120ms cubic-bezier(0.2, 0.8, 0.2, 1);
  }
  @keyframes pop {
    from {
      transform: translateY(-4px);
      opacity: 0;
    }
  }
  .box {
    display: flex;
    flex-direction: column;
    max-height: inherit;
  }
  .field {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    padding: 0 var(--space-3) 0 var(--space-4);
    height: var(--topbar-height);
    border-bottom: 1px solid var(--line);
    color: var(--ink-muted);
    flex: none;
  }
  input {
    flex: 1;
    min-width: 0;
    height: 100%;
    border: 0;
    outline: none;
    background: transparent;
    font: var(--body);
    color: var(--ink);
    caret-color: var(--accent);
  }
  input::placeholder {
    color: var(--ink-muted);
  }
  ul {
    list-style: none;
    margin: 0;
    padding: var(--space-1);
    overflow-y: auto;
    scrollbar-color: var(--line-strong) transparent;
    scrollbar-width: thin;
  }
  li {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    min-height: 40px;
    padding: var(--space-1) var(--space-3);
    border-radius: var(--radius-md);
    cursor: pointer;
  }
  li.active {
    background: var(--accent-soft);
  }
  .icon {
    flex: none;
    display: grid;
    color: var(--ink-muted);
  }
  .text {
    flex: 1;
    min-width: 0;
    display: grid;
  }
  .label {
    font: 600 var(--body-sm-size) / var(--body-sm-line) var(--font-sans);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .detail {
    font: var(--body-sm);
    color: var(--ink-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .detail.mono {
    font: var(--code-sm);
  }
  .empty {
    cursor: default;
    color: var(--ink-muted);
    font: var(--body-sm);
    justify-content: center;
    min-height: 56px;
  }
</style>
