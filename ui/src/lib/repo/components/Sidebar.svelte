<script lang="ts">
  // The sidebar: Local changes, All commits, then branches (in folders by
  // `/`), remotes, tags, stashes, worktrees and submodules. A tree: arrows
  // move and open, Enter acts (checks out a branch, shows a tag), the menu
  // key or a right click shows everything else. A branch dragged onto
  // another offers to merge or rebase; the branch menus do the same by key.
  // Several branches, tags or stashes are picked as in a file list: ⌘ click
  // or Ctrl Space for one more, Shift for a range, ⌘A for all of a kind.
  import ChevronDown from '@lucide/svelte/icons/chevron-down';
  import ChevronRight from '@lucide/svelte/icons/chevron-right';
  import Ellipsis from '@lucide/svelte/icons/ellipsis';
  import EyeOff from '@lucide/svelte/icons/eye-off';
  import { app } from '../../app.svelte.ts';
  import { checkoutBranch, checkoutRemote } from '../actions.ts';
  import { DRAG_TYPE, readDragged, type Dragged, type DropTarget } from '../drop.ts';
  import { dropMenu, lfsPull } from '../extras.ts';
  import {
    branchMenu,
    branchesMenu,
    flowBranchMenu,
    flowMenu,
    lfsMenu,
    lfsPatternMenu,
    pickedMenu,
    remoteBranchMenu,
    remoteMenu,
    remotesMenu,
    showStash,
    stashesMenu,
    stashMenu,
    submoduleMenu,
    submodulesMenu,
    tagMenu,
    worktreeMenu,
  } from '../menus.ts';
  import { pickable, pickAll, pickedRows, pickedWords, rangePick, togglePick } from '../pick.ts';
  import { isShown, localRef, remoteRef, tagRef, wholeRemote } from '../shown.ts';
  import { repo, type MenuItem } from '../store.svelte.ts';
  import { plural } from '../text.ts';
  import { parentOf, sidebar, visible, type TreeNode } from '../tree.ts';

  function loadOpen(): Set<string> {
    try {
      const raw = localStorage.getItem('braid.sidebar-open');
      if (raw) return new Set(JSON.parse(raw) as string[]);
    } catch {
      // Defaults below.
    }
    return new Set(['sec:branches', 'sec:remotes', 'sec:stashes', 'sec:worktrees']);
  }

  let open = $state(loadOpen());
  let filter = $state('');
  let active = $state<string>('history');
  let tree = $state<HTMLElement>();
  /** Rows picked to act on together, and where a range starts. */
  let picks = $state<string[]>([]);
  let anchor = $state<string | null>(null);
  /** A branch being dragged, the row it's over, and what a screen reader
   * hears about it. */
  let dragging = $state<Dragged | null>(null);
  let dropOn = $state<string | null>(null);
  let dragNote = $state('');

  function draggedFrom(n: TreeNode): Dragged | null {
    const d = n.data;
    if (d.kind === 'branch') return { name: d.branch.name, remote: false };
    if (d.kind === 'remote-branch') return { name: d.branch.full, remote: true };
    return null;
  }

  function dropTarget(n: TreeNode): DropTarget | null {
    const d = n.data;
    if (d.kind !== 'branch') return null;
    return { name: d.branch.name, current: d.branch.current, worktree: d.branch.worktree };
  }

  function dragStart(n: TreeNode, e: DragEvent): void {
    const x = draggedFrom(n);
    if (!x || !e.dataTransfer) return;
    e.dataTransfer.setData(DRAG_TYPE, JSON.stringify(x));
    e.dataTransfer.setData('text/plain', x.name);
    e.dataTransfer.effectAllowed = 'move';
    dragging = x;
    dragNote = `Dragging ${x.name}. Drop it on a branch to merge or rebase.`;
  }

  function dragOver(n: TreeNode, e: DragEvent): void {
    const y = dropTarget(n);
    if (!dragging || !y || (!dragging.remote && dragging.name === y.name)) return;
    e.preventDefault();
    if (e.dataTransfer) e.dataTransfer.dropEffect = 'move';
    if (dropOn !== n.id) {
      dropOn = n.id;
      dragNote = `Drop on ${y.name} to merge or rebase.`;
    }
  }

  function dragEnd(): void {
    dragging = null;
    dropOn = null;
    dragNote = '';
  }

  function drop(n: TreeNode, e: DragEvent): void {
    e.preventDefault();
    const y = dropTarget(n);
    const x = readDragged(e.dataTransfer?.getData(DRAG_TYPE) ?? '') ?? dragging;
    dragEnd();
    if (!x || !y) return;
    active = n.id;
    dropMenu(x, y, { x: e.clientX, y: e.clientY });
  }

  const changes = $derived(repo.files.length);
  const nodes = $derived(repo.refs ? sidebar({ refs: repo.refs, changes, filter, lfs: repo.lfs, flow: repo.flow }) : []);
  const rows = $derived(visible(nodes, open, !!filter.trim()));

  const picked = $derived(pickedRows(rows, picks));
  const many = $derived(picked.length > 1);

  function unpick(): void {
    picks = [];
    anchor = null;
  }

  function click(n: TreeNode, e: MouseEvent): void {
    if ((e.metaKey || e.ctrlKey) && pickable(n)) {
      picks = togglePick(rows, picks, active, n.id);
      anchor = n.id;
      active = n.id;
    } else if (e.shiftKey && pickable(rows.find((r) => r.id === (anchor ?? active)))) {
      anchor ??= active;
      picks = rangePick(rows, anchor, n.id);
      active = n.id;
    } else {
      unpick();
      activate(n, false);
    }
  }

  // Follow the view: Local changes or All commits light up.
  $effect(() => {
    if (repo.mode === 'changes' || repo.mode === 'conflict') active = 'changes';
    else if (repo.mode === 'history' && (active === 'changes' || !rows.some((r) => r.id === active))) active = 'history';
  });

  function save(): void {
    try {
      localStorage.setItem('braid.sidebar-open', JSON.stringify([...open]));
    } catch {
      // Not remembered.
    }
  }

  function toggle(n: TreeNode, to?: boolean): void {
    const next = new Set(open);
    const want = to ?? !next.has(n.id);
    if (want) next.add(n.id);
    else next.delete(n.id);
    open = next;
    save();
  }

  /** A click or Enter: the row's main action. */
  function activate(n: TreeNode, primary: boolean): void {
    active = n.id;
    const d = n.data;
    switch (n.kind) {
      case 'changes':
        repo.mode = 'changes';
        return;
      case 'history':
        repo.mode = 'history';
        if (repo.query.scope !== 'all') repo.setQuery({ scope: 'all', refs: [] });
        return;
      case 'section':
      case 'folder':
      case 'remote':
        toggle(n);
        return;
    }
    if (d.kind === 'branch') {
      if (primary) checkoutBranch(d.branch.name);
      else repo.showCommit(d.branch.sha);
    } else if (d.kind === 'remote-branch') {
      if (primary) checkoutRemote(d.branch);
      else repo.showCommit(d.branch.sha);
    } else if (d.kind === 'tag') repo.showCommit(d.tag.sha);
    else if (d.kind === 'stash') showStash(d.stash.index);
    else if (d.kind === 'worktree') {
      if (primary && !d.worktree.current) app.openRepo(app.repo, d.worktree.main ? null : d.worktree.path);
      else if (d.worktree.sha) repo.showCommit(d.worktree.sha);
    } else if (d.kind === 'flow') {
      const b = repo.refs?.branches.find((x) => x.name === d.branch);
      if (primary && b && !b.current) checkoutBranch(d.branch);
      else if (b) repo.showCommit(b.sha);
    } else if (d.kind === 'lfs-file' && primary && !d.downloaded) lfsPull();
  }

  const SECTION_MENUS: Partial<Record<string, () => MenuItem[]>> = {
    branches: branchesMenu,
    remotes: remotesMenu,
    stashes: stashesMenu,
    submodules: submodulesMenu,
    lfs: lfsMenu,
    flow: flowMenu,
  };

  function menuFor(n: TreeNode): MenuItem[] | null {
    if (many && picks.includes(n.id)) return pickedMenu(picked);
    const d = n.data;
    switch (d.kind) {
      case 'branch':
        return branchMenu(d.branch);
      case 'remote':
        return remoteMenu(d.name);
      case 'remote-branch':
        return remoteBranchMenu(d.branch);
      case 'tag':
        return tagMenu(d.tag);
      case 'stash':
        return stashMenu(d.stash);
      case 'worktree':
        return worktreeMenu(d.worktree);
      case 'submodule':
        return submoduleMenu(d.submodule);
      case 'section':
        return SECTION_MENUS[d.name]?.() ?? null;
      case 'lfs-pattern':
        return lfsPatternMenu(d.pattern);
      case 'lfs-file':
        return lfsMenu();
      case 'flow':
        return flowBranchMenu(d.flow, d.name, d.branch);
      default:
        return null;
    }
  }

  function showMenu(n: TreeNode, at: { x: number; y: number } | HTMLElement): void {
    const items = menuFor(n);
    if (items) repo.openMenu(many && picks.includes(n.id) ? pickedWords(picked) : n.label, items, at);
  }

  function onKey(e: KeyboardEvent): void {
    const i = rows.findIndex((r) => r.id === active);
    const n = rows[i];
    let next = -1;
    if (e.shiftKey && (e.key === 'ArrowDown' || e.key === 'ArrowUp') && pickable(n)) {
      e.preventDefault();
      const step = e.key === 'ArrowDown' ? 1 : -1;
      let j = i + step;
      while (rows[j] && rows[j]?.kind !== n.kind) j += step;
      const to = rows[j];
      if (!to) return;
      anchor ??= n.id;
      picks = rangePick(rows, anchor, to.id);
      active = to.id;
      document.getElementById(`sb-${to.id}`)?.scrollIntoView({ block: 'nearest' });
      return;
    }
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'a' && pickable(n)) {
      e.preventDefault();
      picks = pickAll(rows, n.id);
      return;
    }
    if (e.ctrlKey && e.key === ' ' && pickable(n)) {
      e.preventDefault();
      picks = togglePick(rows, picks, active, n.id);
      anchor = n.id;
      return;
    }
    if (e.key === 'Escape' && picks.length) {
      e.preventDefault();
      unpick();
      return;
    }
    if (e.metaKey || e.ctrlKey || e.altKey) return;
    switch (e.key) {
      case 'ArrowDown':
      case 'j':
        next = Math.min(rows.length - 1, i + 1);
        break;
      case 'ArrowUp':
      case 'k':
        next = Math.max(0, i - 1);
        break;
      case 'Home':
        next = 0;
        break;
      case 'End':
        next = rows.length - 1;
        break;
      case 'ArrowRight':
        if (n?.children.length) {
          if (!open.has(n.id) && !filter.trim()) toggle(n, true);
          else next = i + 1;
        }
        break;
      case 'ArrowLeft':
        if (n?.children.length && open.has(n.id) && !filter.trim()) toggle(n, false);
        else next = parentOf(rows, i);
        break;
      case 'Enter':
        if (n) activate(n, true);
        e.preventDefault();
        return;
      case ' ':
        if (n) activate(n, false);
        e.preventDefault();
        return;
      case 'ContextMenu':
      case 'F10':
        if (e.key === 'F10' && !e.shiftKey) return;
        e.preventDefault();
        if (n) {
          const el = document.getElementById(`sb-${n.id}`);
          if (el) showMenu(n, el);
        }
        return;
      default:
        return;
    }
    e.preventDefault();
    const target = rows[next];
    if (target) {
      unpick();
      active = target.id;
      document.getElementById(`sb-${target.id}`)?.scrollIntoView({ block: 'nearest' });
      // Moving onto a ref shows its commit, as Fork does.
      const d = target.data;
      if (d.kind === 'branch') repo.showCommit(d.branch.sha);
      else if (d.kind === 'remote-branch') repo.showCommit(d.branch.sha);
      else if (d.kind === 'tag') repo.showCommit(d.tag.sha);
    }
  }

  function aheadBehind(n: TreeNode): string {
    if (n.data.kind !== 'branch') return '';
    const b = n.data.branch;
    const parts: string[] = [];
    if (b.ahead) parts.push(`↑${b.ahead}`);
    if (b.behind) parts.push(`↓${b.behind}`);
    return parts.join(' ');
  }

  /** Hidden from the graph, or not among the ones picked for it. */
  function left(n: TreeNode): boolean {
    const d = n.data;
    if (repo.query.scope === 'head') return false;
    if (d.kind === 'branch') return !(d.branch.current && repo.query.scope === 'all') && !isShown(repo.shown, localRef(d.branch.name));
    if (d.kind === 'remote-branch') return !isShown(repo.shown, remoteRef(d.branch.full));
    if (d.kind === 'remote') return repo.query.scope === 'all' && repo.query.hide.includes(wholeRemote(d.name));
    return d.kind === 'tag' && !isShown(repo.shown, tagRef(d.tag.name));
  }

  function label(n: TreeNode): string {
    return left(n) ? `${words(n)}, not in the graph` : words(n);
  }

  function words(n: TreeNode): string {
    const d = n.data;
    if (d.kind === 'branch') {
      const b = d.branch;
      const bits = [b.current ? `${b.name}, current branch` : b.name];
      if (b.ahead) bits.push(`${plural(b.ahead, 'commit')} to push`);
      if (b.behind) bits.push(`${plural(b.behind, 'commit')} to pull`);
      if (b.gone) bits.push('its upstream is gone');
      if (b.worktree) bits.push(`checked out in ${b.worktree}`);
      return bits.join(', ');
    }
    if (n.kind === 'changes') return `Local changes, ${plural(changes, 'file')}`;
    if (n.count !== undefined && n.kind !== 'history') return `${n.label}, ${n.count}`;
    return n.label;
  }
</script>

<nav class="side" aria-label="Repository">
  <input
    class="filter"
    type="search"
    placeholder="Filter branches and tags"
    aria-label="Filter branches and tags"
    bind:value={filter}
    autocomplete="off"
    spellcheck="false"
    onkeydown={(e) => {
      if (e.key === 'ArrowDown') {
        e.preventDefault();
        tree?.focus();
      }
    }}
  />
  <ul
    class="tree"
    role="tree"
    aria-label="Branches, remotes, tags and more"
    aria-multiselectable="true"
    tabindex="0"
    bind:this={tree}
    aria-activedescendant={rows.some((r) => r.id === active) ? `sb-${active}` : undefined}
    onkeydown={onKey}
  >
    {#each rows as n (n.id)}
      {@const d = n.data}
      {@const hasKids = n.children.length > 0}
      {@const ab = aheadBehind(n)}
      <li
        id="sb-{n.id}"
        role="treeitem"
        tabindex="-1"
        aria-level={n.level}
        aria-expanded={hasKids ? open.has(n.id) || !!filter.trim() : undefined}
        aria-selected={many ? picks.includes(n.id) : n.id === active}
        aria-label={label(n)}
        class="row {n.kind}"
        class:active={n.id === active}
        class:picked={many && picks.includes(n.id)}
        class:unpicked={many && !picks.includes(n.id)}
        class:current={d.kind === 'branch' && d.branch.current}
        class:drop={dropOn === n.id}
        draggable={draggedFrom(n) ? 'true' : undefined}
        ondragstart={(e) => dragStart(n, e)}
        ondragend={dragEnd}
        ondragover={(e) => dragOver(n, e)}
        ondragleave={() => {
          if (dropOn === n.id) dropOn = null;
        }}
        ondrop={(e) => drop(n, e)}
        style:padding-left="calc({n.level - 1} * var(--space-3) + var(--space-2))"
        onclick={(e) => click(n, e)}
        ondblclick={() => activate(n, true)}
        oncontextmenu={(e) => {
          if (!picks.includes(n.id)) unpick();
          if (!menuFor(n)) return;
          e.preventDefault();
          active = n.id;
          showMenu(n, { x: e.clientX, y: e.clientY });
        }}
        onkeydown={() => {}}
      >
        <span class="twist" aria-hidden="true">
          {#if hasKids}
            {#if open.has(n.id) || filter.trim()}<ChevronDown size={14} strokeWidth={1.5} />{:else}<ChevronRight size={14} strokeWidth={1.5} />{/if}
          {/if}
        </span>
        {#if d.kind === 'branch' && d.branch.current}<span class="dot" aria-hidden="true"></span>{/if}
        <span class="label" title={n.label}>{n.label}</span>
        {#if d.kind === 'branch' && d.branch.gone}<span class="gone">gone</span>{/if}
        {#if d.kind === 'branch' && d.branch.worktree}<span class="wt" title="Checked out in {d.branch.worktree}">wt</span>{/if}
        {#if left(n)}<span class="off" title="Not in the graph"><EyeOff size={14} strokeWidth={1.5} aria-hidden="true" /></span>{/if}
        {#if ab}<span class="ab" aria-hidden="true">{ab}</span>{/if}
        {#if n.count !== undefined && n.kind !== 'history' && (n.kind !== 'changes' || n.count > 0)}
          <span class="count" aria-hidden="true">{n.count}</span>
        {/if}
        {#if menuFor(n)}
          <button
            class="more"
            tabindex="-1"
            aria-label="Actions for {n.label}"
            onclick={(e) => {
              e.stopPropagation();
              if (!picks.includes(n.id)) unpick();
              active = n.id;
              showMenu(n, e.currentTarget);
            }}
          >
            <Ellipsis size={16} strokeWidth={1.5} aria-hidden="true" />
          </button>
        {/if}
      </li>
    {/each}
  </ul>
  {#if many}
    <div class="picks" role="group" aria-label="What’s picked">
      <span role="status">{pickedWords(picked)}</span>
      <button class="bd-btn bd-btn--sm" aria-haspopup="menu" onclick={(e) => repo.openMenu(pickedWords(picked), pickedMenu(picked), e.currentTarget)}>
        Actions
      </button>
      <button class="bd-btn bd-btn--sm bd-btn--ghost" onclick={unpick}>Clear</button>
    </div>
  {/if}
  <p class="sr-only" aria-live="polite">{dragNote}</p>
</nav>

<style>
  .side {
    display: flex;
    flex-direction: column;
    min-height: 0;
    background: var(--surface);
    border-right: 1px solid var(--line);
  }
  .filter {
    margin: var(--space-2);
    font: var(--body-sm);
    color: var(--ink);
    background: var(--surface-sunken);
    border: 1px solid var(--line);
    border-radius: var(--radius-md);
    height: 28px;
    padding: 0 var(--space-2);
  }
  .tree {
    flex: 1;
    min-height: 0;
    list-style: none;
    margin: 0;
    padding: 0 0 var(--space-3);
    overflow: auto;
    outline: none;
    scrollbar-color: var(--line-strong) transparent;
    scrollbar-width: thin;
  }
  .row {
    display: flex;
    align-items: center;
    gap: var(--space-1);
    min-height: 26px;
    padding-right: var(--space-1);
    font: var(--body-sm);
    color: var(--ink);
    cursor: default;
    user-select: none;
  }
  .row:hover {
    background: var(--surface-sunken);
  }
  .row.active:not(.unpicked),
  .row.picked {
    background: var(--accent-soft);
  }
  .picks {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-1) var(--space-2);
    padding: var(--space-2);
    border-top: 1px solid var(--line);
    font: var(--body-sm);
  }
  .picks span {
    flex: 1;
  }
  /* A branch something is dropped on: outlined like a selection. */
  .row.drop {
    background: var(--accent-soft);
    outline: var(--stroke-strong) solid var(--accent);
    outline-offset: calc(-1 * var(--stroke-strong));
  }
  .row[draggable='true'] {
    cursor: grab;
  }
  .tree:focus-visible .row.active {
    box-shadow: inset 0 0 0 var(--stroke-strong) var(--accent);
  }
  .row.section {
    margin-top: var(--space-2);
    font: var(--label);
    color: var(--ink-muted);
  }
  .row.changes,
  .row.history {
    font-weight: 600;
    min-height: 30px;
  }
  .twist {
    flex: none;
    width: 14px;
    display: grid;
    place-items: center;
    color: var(--ink-muted);
  }
  .dot {
    flex: none;
    width: 7px;
    height: 7px;
    border-radius: var(--radius-pill);
    background: var(--ink);
  }
  .label {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .branch .label,
  .remote-branch .label,
  .tag .label,
  .folder .label,
  .worktree .label,
  .submodule .label {
    font: var(--code-sm);
  }
  .current .label {
    font-weight: 600;
  }
  .count,
  .ab {
    flex: none;
    font: var(--code-sm);
    color: var(--ink-muted);
  }
  .off {
    flex: none;
    display: grid;
    color: var(--ink-muted);
  }
  .gone,
  .wt {
    flex: none;
    font: var(--eyebrow);
    color: var(--warn);
    border: 1px solid currentColor;
    border-radius: var(--radius-sm);
    padding: 0 3px;
  }
  .wt {
    color: var(--ink-muted);
  }
  .more {
    flex: none;
    width: 22px;
    height: 22px;
    display: grid;
    place-items: center;
    border: 0;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--ink-muted);
    cursor: pointer;
    visibility: hidden;
  }
  .row:hover .more,
  .row.active .more {
    visibility: visible;
  }
  /* Rows without a menu keep its room, so counts line up down the list. */
  .row > :global(:last-child:not(.more)) {
    margin-right: calc(22px + var(--space-1));
  }
  .more:hover {
    background: var(--surface-raised);
    color: var(--ink);
  }
</style>
