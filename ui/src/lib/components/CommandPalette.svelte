<script lang="ts">
  import File from '@lucide/svelte/icons/file';
  import Folder from '@lucide/svelte/icons/folder';
  import GitBranch from '@lucide/svelte/icons/git-branch';
  import Layers from '@lucide/svelte/icons/layers';
  import Package from '@lucide/svelte/icons/package';
  import Search from '@lucide/svelte/icons/search';
  import Zap from '@lucide/svelte/icons/zap';
  import { context, needs } from '../agents.ts';
  import { api } from '../api.ts';
  import { app } from '../app.svelte.ts';
  import type { Hit, Kind } from '../types.ts';

  interface Item {
    id: string;
    label: string;
    detail?: string;
    hint?: string;
    kind: Kind | 'action' | 'git';
    run(): void;
  }

  const icons: Record<Kind | 'action' | 'git', typeof File> = {
    git: GitBranch,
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
  let active = $state(0);
  let searching = $state(false);
  let timer: ReturnType<typeof setTimeout> | null = null;
  let seq = 0;

  const actions = $derived.by((): Item[] => {
    const list: Item[] = [
      app.view === 'repo'
        ? { id: 'a:map', label: 'Show the map', hint: 'g m', kind: 'action', run: () => app.openMap() }
        : { id: 'a:repo', label: 'Open the repository view', detail: 'Branches, commits, changes: the git client.', hint: 'g r', kind: 'action', run: () => app.openRepo() },
      { id: 'a:changes', label: 'Changes lens', hint: '1', kind: 'action', run: () => (app.lens = 'changes') },
      { id: 'a:ai', label: 'AI share lens', hint: '2', kind: 'action', run: () => (app.lens = 'ai') },
      { id: 'a:agents-lens', label: 'Agents lens', detail: 'Where agents wrote last.', hint: '3', kind: 'action', run: () => (app.lens = 'agents') },
      {
        id: 'a:inbox',
        label: 'Show the inbox',
        kind: 'action',
        run: () => app.openAgents('inbox'),
      },
      { id: 'a:fleet', label: 'Show the fleet', kind: 'action', run: () => app.openAgents('fleet') },
      { id: 'a:usage', label: 'Show agent usage and cost', hint: 'U', kind: 'action', run: () => app.openAgents('usage') },
      { id: 'a:worktrees', label: 'Show worktrees', hint: 'W', kind: 'action', run: () => app.openAgents('worktrees') },
      {
        id: 'a:new-worktree',
        label: 'New worktree',
        detail: 'A worktree and branch for one task, set up and ready for an agent.',
        kind: 'action',
        run: () => app.newWorktree(),
      },
      {
        id: 'a:panel',
        label: app.panel ? 'Hide details' : 'Show details',
        hint: 'I',
        kind: 'action',
        run: () => (app.panel = !app.panel),
      },
      { id: 'a:fit', label: 'Fit workspace', hint: 'F', kind: 'action', run: () => app.controls?.fit() },
      { id: 'a:in', label: 'Zoom in', hint: '+', kind: 'action', run: () => app.controls?.zoom(1.6) },
      { id: 'a:out', label: 'Zoom out', hint: '−', kind: 'action', run: () => app.controls?.zoom(1 / 1.6) },
      {
        id: 'a:tidy',
        label: 'Tidy the layout',
        detail: 'Lays repos out again by size. Positions change for everyone sharing map.json.',
        kind: 'action',
        run: () => void app.tidy(),
      },
      { id: 'a:system', label: 'Theme: match the system', kind: 'action', run: () => app.setTheme('system') },
      { id: 'a:light', label: 'Theme: light', kind: 'action', run: () => app.setTheme('light') },
      { id: 'a:dark', label: 'Theme: dark', kind: 'action', run: () => app.setTheme('dark') },
    ];
    for (const s of app.sessions.filter((x) => x.inbox)) {
      list.push({
        id: `s:${s.id}`,
        label: `${s.name}: ${needs(s)}`,
        detail: context(s),
        kind: 'action',
        run: () => {
          app.showSession(s);
          app.openAgents('inbox');
        },
      });
    }
    for (const w of app.workspaces) {
      if (w.id === app.ws) continue;
      list.push({
        id: `w:${w.id}`,
        label: `Open ${w.name}`,
        detail: w.root,
        kind: 'workspace',
        run: () => app.open(w.id),
      });
    }
    list.push({
      id: 'w:add',
      label: 'Add a workspace',
      detail: 'Map another folder of repos',
      kind: 'workspace',
      run: () => (app.adding = true),
    });
    const current = app.workspace;
    if (current) {
      list.push({
        id: 'a:forget',
        label: `Stop mapping ${current.name}`,
        detail: 'Braid forgets it. The folder and its braid.toml stay as they are.',
        kind: 'action',
        run: () =>
          void app.forgetWorkspace().catch((e: unknown) => app.say(e instanceof Error ? e.message : 'Can’t reach braidd.')),
      });
    }
    return list;
  });

  /** The Repository view's git actions, while it's open. */
  const git = $derived<Item[]>(app.repoActions.map((a) => ({ ...a, kind: 'git' as const })));

  const items = $derived.by((): Item[] => {
    const q = query.trim().toLowerCase();
    if (app.paletteMode === 'workspaces' && !q) return actions.filter((a) => a.kind === 'workspace');
    if (app.paletteMode === 'repo') {
      const all = [...git, ...actions];
      return q ? all.filter((a) => a.label.toLowerCase().includes(q) || a.detail?.toLowerCase().includes(q)) : git;
    }
    const matched = q ? actions.filter((a) => a.label.toLowerCase().includes(q)) : actions;
    const found: Item[] = hits.map((h) => ({
      id: h.id,
      label: h.name,
      detail: h.path,
      kind: h.kind,
      run: () => app.flyTo(h.id, h.lineage),
    }));
    return q ? [...found, ...matched] : matched;
  });

  $effect(() => {
    if (app.palette && !dialog.open) {
      query = '';
      hits = [];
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
    if (timer) clearTimeout(timer);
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
            ? 'Run a git action or check out a branch'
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
            {#if item.detail}<span class="detail" class:mono={item.kind !== 'action' && item.kind !== 'git'}>{item.detail}</span>{/if}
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
