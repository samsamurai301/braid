<script lang="ts">
  import Copy from '@lucide/svelte/icons/copy';
  import File from '@lucide/svelte/icons/file';
  import Folder from '@lucide/svelte/icons/folder';
  import GitBranch from '@lucide/svelte/icons/git-branch';
  import Package from '@lucide/svelte/icons/package';
  import Layers from '@lucide/svelte/icons/layers';
  import X from '@lucide/svelte/icons/x';
  import { api } from '../api.ts';
  import { app } from '../app.svelte.ts';
  import { accessibleName, markerClass, title } from '../agents.ts';
  import { ago, facts, formatCount, formatNumber } from '../format.ts';
  import { AUTHORSHIP, percent, unknownLines } from '../map/lens.ts';
  import { changedIn, type Changed } from '../map/mapped.ts';
  import { LEVEL, loud, overlapSentence, since, tone, worstFirst } from '../observe.ts';
  import { isContainer, type Kind, type MapNode, type NodeDetails } from '../types.ts';

  const icons: Record<Kind, typeof File> = {
    workspace: Layers,
    group: Layers,
    repo: GitBranch,
    package: Package,
    folder: Folder,
    file: File,
  };

  let details = $state<NodeDetails | null>(null);
  let error = $state<string | null>(null);
  let copied = $state(false);
  let timer: ReturnType<typeof setTimeout> | null = null;

  const node = $derived.by((): MapNode | null => {
    void app.rev;
    return app.graph.get(app.selected) ?? null;
  });

  // Fetch commits for the selection, a beat after it settles.
  $effect(() => {
    const id = app.selected;
    const ws = app.ws;
    void app.rev;
    if (timer) clearTimeout(timer);
    error = null;
    if (!id || !ws) {
      details = null;
      return;
    }
    if (details?.node.id !== id) details = null;
    timer = setTimeout(async () => {
      try {
        const d = await api<NodeDetails>(`/v1/node/${ws}/${id}`);
        if (app.selected === id) details = d;
      } catch (e) {
        if (app.selected === id) error = e instanceof Error ? e.message : String(e);
      }
    }, 150);
  });

  const inside = (n: MapNode): Changed => changedIn(n, app.shownChange);

  // Containers list what changed most inside them.
  const hot = $derived.by((): MapNode[] => {
    void app.rev;
    if (!node || !isContainer(node.kind)) return [];
    return app.graph
      .kids(node.id)
      .filter((k) => inside(k).files > 0)
      .sort((a, b) => inside(b).lines - inside(a).lines)
      .slice(0, 6);
  });

  // Load its children so the list above can fill in.
  $effect(() => {
    if (node && isContainer(node.kind) && node.kids > 0) app.openContainers([node.id]);
  });

  /** Authorship segments for the ribbon, in reading order. */
  const ribbon = $derived.by(() => {
    if (!node) return [];
    const counts: Record<string, number> = {
      ai: node.ai,
      mixed: node.mixed,
      human: node.human,
      unknown: unknownLines(node),
    };
    return AUTHORSHIP.map((a) => ({ ...a, lines: counts[a.kind] ?? 0 })).filter((a) => a.lines > 0);
  });

  /** Who wrote here in the last day, most recent first. */
  const lately = $derived.by(() => {
    void app.heatRev;
    return node ? app.heat.get(node.id) : undefined;
  });
  /** Overlaps in or below this node. */
  const clashes = $derived(
    node ? app.overlaps.filter((o) => loud(o) && o.files.some((f) => tone(f.level) && f.target.includes(node.id))).sort(worstFirst) : [],
  );

  /** Sessions working in or below this node. */
  const here = $derived(node ? app.sessions.filter((s) => s.state !== 'ended' && s.target.includes(node.id)) : []);

  async function copyPath(): Promise<void> {
    if (!node) return;
    try {
      await navigator.clipboard.writeText(app.graph.displayPath(node.id));
      copied = true;
      setTimeout(() => (copied = false), 1400);
    } catch {
      error = 'Can’t copy here. Select the path above instead.';
    }
  }

  function go(n: MapNode): void {
    app.select(n.id);
    app.controls?.flyTo(n.id);
  }
</script>

<aside class="panel" aria-label="Details">
  {#if node}
    {@const Icon = icons[node.kind]}
    <header>
      <span class="icon"><Icon size={16} strokeWidth={1.5} aria-hidden="true" /></span>
      <div class="title">
        <h2>{node.name}</h2>
        <p class="path">{app.graph.displayPath(node.id)}</p>
      </div>
      <button class="close bd-btn bd-btn--ghost bd-btn--sm" aria-label="Close details" title="Close (Esc)" onclick={() => (app.panel = false)}>
        <X size={16} strokeWidth={1.5} aria-hidden="true" />
      </button>
    </header>

    <p class="facts">{facts(node, app.shownChange)}</p>

    <div class="actions">
      <button class="bd-btn bd-btn--sm" onclick={() => app.controls?.flyTo(node.id)}>Zoom to {node.kind}</button>
      <button class="bd-btn bd-btn--sm" onclick={copyPath}>
        <Copy size={16} strokeWidth={1.5} aria-hidden="true" />{copied ? 'Copied' : 'Copy path'}
      </button>
    </div>

    {#if node.lines > 0}
      <section>
        <h3>Authorship</h3>
        <div
          class="bd-ribbon"
          role="img"
          aria-label={ribbon.map((r) => `${r.label}: ${formatCount(r.lines, 'line')}`).join('; ')}
        >
          {#each ribbon as r (r.kind)}
            <i class="bd-auth bd-auth--{r.kind}" style:flex={r.lines} title="{r.title}: {formatNumber(r.lines)}"></i>
          {/each}
        </div>
        <p class="numbers">
          {#if node.ai + node.mixed + node.human === 0}
            No evidence yet for any of these {formatCount(node.lines, 'line')}
          {:else}
            {percent(node.ai, node.lines)}% by agents · {formatNumber(node.ai)} of {formatCount(node.lines, 'line')}{#if node.mixed}
              · {formatNumber(node.mixed)} changed by a person afterwards{/if}{#if node.human}
              · {formatNumber(node.human)} by people{/if}
          {/if}
        </p>
        <div class="bd-authkey">
          {#each AUTHORSHIP as a (a.kind)}
            <span title={a.title}><i class="bd-auth bd-auth--{a.kind}"></i>{a.label}</span>
          {/each}
        </div>
        <p class="note">
          Unknown lines have no evidence either way and are never counted as human. <code>braid blame</code> shows each
          line with its evidence grade.
        </p>
      </section>
    {/if}

    {#if clashes.length}
      <section>
        <h3>Overlaps</h3>
        <ul class="rows">
          {#each clashes.slice(0, 5) as o (o.id)}
            <li>
              <button class="row clash" aria-label={overlapSentence(o, app.sessions)} onclick={() => app.openOverlap(o.id)}>
                <span class="bd-badge bd-badge--{tone(o.level) ?? 'warn'}">{LEVEL[o.level]}</span>
                <span class="name">{o.a.name === o.b.name ? o.a.name : `${o.a.name} and ${o.b.name}`}</span>
                {#if node.kind !== 'file'}<span class="num">{o.files[0]?.path.split('/').pop()}</span>{/if}
              </button>
            </li>
          {/each}
        </ul>
      </section>
    {/if}

    {#if lately}
      <section>
        <h3>Written by agents in 24 h</h3>
        <p class="numbers">
          <span class="bd-add">+{formatNumber(lately.added)}</span>
          <span class="bd-del">−{formatNumber(lately.removed)}</span> by {formatCount(lately.sessions, 'session')}
        </p>
        <ul class="rows">
          {#each lately.by as t (t.session)}
            <li>
              <button class="row" onclick={() => app.openSession(t.session)}>
                <span class="name">{t.name} <span class="in">in {t.place}</span></span>
                <span class="num">{since(t.at, Math.max(app.heatNow, t.at))}</span>
              </button>
            </li>
          {/each}
        </ul>
      </section>
    {/if}

    {#if here.length}
      <section>
        <h3>Agents here</h3>
        <ul class="rows">
          {#each here as s (s.id)}
            <li>
              <button class="row agent" aria-label={accessibleName(s)} onclick={() => app.openSession(s.id)}>
                <span class={markerClass(s)} aria-hidden="true">{s.monogram}</span>
                <span class="name">{title(s)}</span>
                <span class="num">{s.file ?? ''}</span>
              </button>
            </li>
          {/each}
        </ul>
      </section>
    {/if}

    {#if hot.length}
      <section>
        <h3>Changed most inside</h3>
        <ul class="rows">
          {#each hot as k (k.id)}
            <li>
              <button class="row" onclick={() => go(k)}>
                <span class="name">{k.name}</span>
                <span class="num">{formatNumber(inside(k).lines)}</span>
              </button>
            </li>
          {/each}
        </ul>
      </section>
    {/if}

    <section>
      <h3>Recent commits</h3>
      {#if error}
        <p class="note">{error}</p>
      {:else if !details}
        <ul class="rows" aria-busy="true" aria-label="Loading commits">
          {#each [0, 1, 2] as i (i)}
            <li class="skeleton"><span></span><span></span></li>
          {/each}
        </ul>
      {:else if details.commits.length === 0}
        <p class="note">No commits yet.</p>
      {:else}
        <ul class="rows commits">
          {#each details.commits as c (c.sha)}
            <li>
              <span class="subject">{c.subject}</span>
              <span class="meta"><code>{c.sha.slice(0, 7)}</code> · {c.author} · {ago(c.time)}</span>
            </li>
          {/each}
        </ul>
      {/if}
    </section>
  {:else}
    <header>
      <div class="title">
        <h2>Details</h2>
        <p class="path">Select a region on the map.</p>
      </div>
      <button class="close bd-btn bd-btn--ghost bd-btn--sm" aria-label="Close details" onclick={() => (app.panel = false)}>
        <X size={16} strokeWidth={1.5} aria-hidden="true" />
      </button>
    </header>
  {/if}
</aside>

<style>
  .panel {
    position: absolute;
    top: calc(var(--space-2) + var(--map-top, 0px));
    right: var(--space-2);
    max-height: calc(100% - var(--space-2) - var(--space-3) - 104px - var(--map-top, 0px));
    z-index: 4;
    width: min(var(--panel-width), calc(100% - 2 * var(--space-2)));
    display: flex;
    flex-direction: column;
    gap: var(--space-4);
    padding: var(--space-4);
    overflow-y: auto;
    border: 1px solid var(--line);
    border-radius: var(--radius-lg);
    background: var(--surface-raised);
    box-shadow: var(--shadow-raised);
    font: var(--body-sm);
    color: var(--ink);
    scrollbar-color: var(--line-strong) transparent;
    scrollbar-width: thin;
    animation: slide 160ms cubic-bezier(0.2, 0.8, 0.2, 1);
  }
  @keyframes slide {
    from {
      transform: translateX(var(--space-2));
      opacity: 0;
    }
  }
  header {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr) auto;
    gap: var(--space-2);
    align-items: start;
  }
  .icon {
    display: grid;
    place-items: center;
    width: 24px;
    height: 24px;
    color: var(--ink-muted);
  }
  .title {
    min-width: 0;
  }
  h2 {
    margin: 0;
    font: var(--heading);
    overflow-wrap: anywhere;
  }
  .path {
    margin: 2px 0 0;
    font: var(--code-sm);
    color: var(--ink-muted);
    overflow-wrap: anywhere;
    user-select: all;
  }
  .close {
    width: 26px;
    padding: 0;
    justify-content: center;
    color: var(--ink-muted);
  }
  .facts {
    margin: 0;
    color: var(--ink-muted);
    font-variant-numeric: tabular-nums;
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
  }
  section {
    display: grid;
    gap: var(--space-2);
  }
  h3 {
    margin: 0;
    font: var(--label);
    letter-spacing: var(--label-tracking);
    color: var(--ink-muted);
  }
  .rows {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
  }
  .row {
    width: 100%;
    display: flex;
    justify-content: space-between;
    gap: var(--space-3);
    padding: 6px var(--space-2);
    margin: 0 calc(-1 * var(--space-2));
    width: calc(100% + 2 * var(--space-2));
    border: 0;
    border-radius: var(--radius-sm);
    background: none;
    font: var(--body-sm);
    color: var(--ink);
    text-align: left;
    cursor: pointer;
  }
  .row:hover {
    background: var(--surface-sunken);
  }
  .row:focus-visible {
    outline: var(--stroke-strong) solid var(--accent);
    outline-offset: 0;
  }
  .name {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .in {
    color: var(--ink-muted);
  }
  .num {
    font: var(--code-sm);
    color: var(--ink-muted);
    font-variant-numeric: tabular-nums;
  }
  .numbers {
    margin: 0;
    font-variant-numeric: tabular-nums;
  }
  .agent {
    align-items: center;
    justify-content: flex-start;
  }
  .agent .num {
    margin-left: auto;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .clash {
    align-items: center;
  }
  .clash .bd-badge {
    flex: none;
  }
  .clash .name {
    flex: 1 1 auto;
  }
  .clash .num {
    margin-left: auto;
    min-width: 6ch;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .commits li {
    display: grid;
    gap: 2px;
    padding: var(--space-2) 0;
    border-top: 1px solid var(--line);
  }
  .commits li:first-child {
    border-top: 0;
    padding-top: 0;
  }
  .subject {
    overflow-wrap: anywhere;
  }
  .meta {
    color: var(--ink-faint);
  }
  code {
    font: var(--code-sm);
    color: var(--ink-muted);
  }
  .note {
    margin: 0;
    color: var(--ink-muted);
  }
  .skeleton {
    display: grid;
    gap: 6px;
    padding: var(--space-2) 0;
  }
  .skeleton span {
    height: 10px;
    border-radius: var(--radius-sm);
    background: var(--surface-sunken);
  }
  .skeleton span + span {
    width: 55%;
  }
  .bd-btn:focus-visible {
    outline: var(--stroke-strong) solid var(--accent);
    outline-offset: 2px;
  }
</style>
