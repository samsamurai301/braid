<script lang="ts">
  // One session: what it did turn by turn, the files it wrote, the commits
  // its lines are in and what it used. It fills the agents panel, and keeps
  // up while the agent works.
  import ArrowLeft from '@lucide/svelte/icons/arrow-left';
  import ChevronRight from '@lucide/svelte/icons/chevron-right';
  import FileText from '@lucide/svelte/icons/file-text';
  import GitCommit from '@lucide/svelte/icons/git-commit-horizontal';
  import Globe from '@lucide/svelte/icons/globe';
  import Hourglass from '@lucide/svelte/icons/hourglass';
  import MessageSquare from '@lucide/svelte/icons/message-square';
  import Pencil from '@lucide/svelte/icons/pencil';
  import Search from '@lucide/svelte/icons/search';
  import Terminal from '@lucide/svelte/icons/terminal';
  import Workflow from '@lucide/svelte/icons/workflow';
  import Wrench from '@lucide/svelte/icons/wrench';
  import X from '@lucide/svelte/icons/x';
  import { onMount, tick } from 'svelte';
  import { context, duration, markerClass, modelName, needs, stateLabel, title } from '../agents.ts';
  import { ApiError } from '../api.ts';
  import { app } from '../app.svelte.ts';
  import { ago, formatCount, formatNumber } from '../format.ts';
  import {
    digest,
    LEVEL,
    loadSession,
    loadTurns,
    mergeTurns,
    money,
    overlapsOf,
    plusMinus,
    against,
    spent,
    spentInFull,
    stepWords,
    sum,
    tokens,
    tone,
    took,
    turnLines,
    type SessionDetail,
    type Step,
    type StepKind,
    type Turn,
    type TurnPage,
  } from '../observe.ts';
  import type { Session } from '../types.ts';

  let { id, back }: { id: string; back: string } = $props();

  type Part = 'timeline' | 'files' | 'commits' | 'usage';

  let detail = $state.raw<SessionDetail | null>(null);
  let page = $state.raw<TurnPage | null>(null);
  let error = $state<string | null>(null);
  let part = $state<Part>('timeline');
  /** Turns the person opened or closed; the newest is open by itself. */
  let turned = $state<Record<number, boolean>>({});
  /** Turns whose earlier steps are showing too. */
  let whole = $state<Record<number, boolean>>({});
  let older = $state(false);
  let note = $state<string | null>(null);
  let now = $state(Date.now());

  /** Steps an open turn shows before "earlier steps". */
  const STEPS = 12;
  /** While an agent works, how often to read its log again at most. */
  const GAP = 1500;

  const icons: Record<StepKind, typeof FileText> = {
    read: FileText,
    edit: Pencil,
    run: Terminal,
    search: Search,
    web: Globe,
    agent: Workflow,
    other: Wrench,
    wait: Hourglass,
    commit: GitCommit,
  };

  let root: HTMLElement;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let read = 0;
  let gone = false;

  const live = $derived(app.sessions.find((s) => s.id === id));
  const session = $derived<Session | null>(live ?? detail?.session ?? null);
  const clashes = $derived(overlapsOf(app.overlaps, id));
  const parts = $derived<{ id: Part; label: string; n: number | null }[]>([
    { id: 'timeline', label: 'Timeline', n: null },
    { id: 'files', label: 'Files', n: detail?.files.length ?? null },
    { id: 'commits', label: 'Commits', n: detail?.commits.length ?? null },
    { id: 'usage', label: 'Usage', n: null },
  ]);

  onMount(() => {
    const t = setInterval(() => (now = Date.now()), 30_000);
    root.querySelector<HTMLElement>('.back')?.focus();
    return () => {
      gone = true;
      clearInterval(t);
      if (timer) clearTimeout(timer);
    };
  });

  // Its last event moved, or a repo changed (its lines may be committed now).
  $effect(() => {
    void live?.last;
    void live?.state;
    void app.repoPulse;
    if (timer) return;
    timer = setTimeout(() => void load(), Math.max(0, read + GAP - Date.now()));
  });

  async function load(): Promise<void> {
    timer = null;
    read = Date.now();
    try {
      const [d, t] = await Promise.all([loadSession(id), loadTurns(id)]);
      if (gone) return;
      detail = d;
      page = mergeTurns(page, t);
      error = null;
      now = Date.now();
    } catch (e) {
      if (!gone) error = failure(e);
    }
  }

  async function loadOlder(): Promise<void> {
    if (!page?.more || older) return;
    older = true;
    try {
      const at = page.more;
      const next = await loadTurns(id, at);
      if (gone || page.more !== at) return;
      page = { turns: [...page.turns, ...next.turns], more: next.more };
    } catch (e) {
      note = failure(e);
    } finally {
      older = false;
    }
  }

  function failure(e: unknown): string {
    return e instanceof ApiError ? e.message : 'Can’t reach braidd. Is it running?';
  }

  async function jump(): Promise<void> {
    note = null;
    try {
      const r = await app.jump(id);
      note = r.focused ? r.message : `${r.message} It runs in ${r.cwd}.`;
    } catch (e) {
      note = failure(e);
    }
  }

  /** Where the repo's own path starts for a file this agent named: it
   * names them from the folder it worked in. */
  function inRepo(path: string): string {
    const s = session;
    const repo = app.workspace?.repos.find((r) => r.id === s?.repo);
    if (!s || !repo || !app.workspace) return path;
    const top = s.worktree
      ? app.worktrees.find((w) => w.repo === repo.id && w.name === s.worktree)?.path
      : repo.path === '.'
        ? app.workspace.root
        : `${app.workspace.root}/${repo.path}`;
    const from = top && s.cwd.startsWith(`${top}/`) ? s.cwd.slice(top.length + 1).split('/') : [];
    for (const p of path.split('/')) {
      if (p === '..') from.pop();
      else if (p !== '.') from.push(p);
    }
    return from.join('/');
  }

  async function show(path: string): Promise<void> {
    note = null;
    const repo = session?.repo;
    try {
      if (!repo || !(await app.flyToPath(repo, inRepo(path)))) note = `${path} isn’t on the map: it’s gone, or only its worktree has it.`;
    } catch (e) {
      note = failure(e);
    }
  }

  const today = $derived(new Date(now).toDateString());
  /** "14:02", with the day when it isn't today. */
  function clock(at: number): string {
    const d = new Date(at);
    const time = d.toLocaleTimeString('en', { hour: '2-digit', minute: '2-digit', hour12: false });
    return d.toDateString() === today ? time : `${d.toLocaleDateString('en', { day: 'numeric', month: 'short' })} ${time}`;
  }
  const full = (at: number): string => new Date(at).toLocaleString('en', { dateStyle: 'medium', timeStyle: 'medium', hour12: false });

  const isOpen = (t: Turn, i: number): boolean => turned[t.id] ?? i === 0;

  /** "6 min · waited 2 min for you · +120 −14 · est. $0.42" */
  function meta(t: Turn): string {
    const lines = turnLines(t);
    const out = [t.end === null ? `${took(Math.max(1000, now - t.start))} so far` : took(t.end - t.start)];
    if (t.waited >= 1000) out.push(`waited ${took(t.waited)} for you`);
    if (lines.added || lines.removed) out.push(plusMinus(lines.added, lines.removed));
    if (t.usage) out.push(spent(t.usage));
    return out.join(' · ');
  }

  /** How long a step took, when that says something. */
  function length(s: Step): string {
    if (s.kind === 'commit' || s.ms === null) return '';
    return s.ms >= 1000 || s.kind === 'run' ? took(s.ms) : '';
  }

  /** What became of the lines it wrote. */
  const fate = $derived.by(() => {
    const o = detail?.outcome;
    if (!o || !o.written) return [];
    const rest = Math.max(0, o.written - o.committed - o.changed - o.pending);
    return [
      { id: 'committed', n: o.committed, label: 'committed as written' },
      { id: 'changed', n: o.changed, label: 'committed after a person changed them' },
      { id: 'pending', n: o.pending, label: 'not committed yet' },
      { id: 'gone', n: rest, label: 'not in its files or commits now' },
    ].filter((x) => x.n > 0);
  });
  const all = $derived(detail ? sum(detail.models) : null);

  function partKey(e: KeyboardEvent): void {
    const ids = parts.map((p) => p.id);
    const i = ids.indexOf(part);
    const to: Record<string, number> = { ArrowLeft: i - 1, ArrowRight: i + 1, Home: 0, End: ids.length - 1 };
    const next = to[e.key];
    if (next === undefined) return;
    e.preventDefault();
    part = ids[(next + ids.length) % ids.length] ?? 'timeline';
    void tick().then(() => root.querySelector<HTMLElement>('.parts [aria-selected="true"]')?.focus());
  }
</script>

<div class="session" bind:this={root}>
  <header class="bar">
    <button class="back bd-btn bd-btn--ghost bd-btn--sm" onclick={() => (app.opened = null)}>
      <ArrowLeft size={16} strokeWidth={1.5} aria-hidden="true" />{back}
    </button>
    <button class="close bd-btn bd-btn--ghost bd-btn--sm" aria-label="Close agents" title="Close (A)" onclick={() => (app.agents = false)}>
      <X size={16} strokeWidth={1.5} aria-hidden="true" />
    </button>
  </header>

  <div class="scroll">
    {#if !session}
      <p class="msg" role={error ? 'alert' : 'status'}>{error ?? 'Reading its log…'}</p>
    {:else}
      <section class="head" aria-label="Session">
        <div class="who">
          <span class={markerClass(session, clashes.some((o) => o.level === 'conflict'))} aria-hidden="true">{session.monogram}</span>
          <h2>{title(session)}</h2>
          <span class="bd-badge" class:bd-badge--warn={session.state === 'waiting'}>{stateLabel(session)}</span>
        </div>
        <p class="where">{context(session)}</p>
        {#if session.state === 'waiting'}<p class="wants">{needs(session)}</p>{/if}

        <dl class="figures">
          <div>
            <dt>Cost</dt>
            {#if session.usage}
              <dd title={spentInFull(session.usage)}>{session.usage.cost === null ? '–' : money(session.usage.cost)}</dd>
              <dd class="sub">
                {session.usage.cost === null ? 'no price known' : 'at list price'} · {tokens(session.usage.output)} tokens written
              </dd>
            {:else}
              <dd class="none">–</dd>
              <dd class="sub">{detail && !detail.reading ? 'switched off' : 'none read'}</dd>
            {/if}
          </div>
          <div>
            <dt>Lines</dt>
            <dd>
              <span class="bd-add">+{formatNumber(session.added)}</span>
              <span class="bd-del">−{formatNumber(session.removed)}</span>
            </dd>
            <dd class="sub">in {formatCount(session.edited, 'file')}</dd>
          </div>
          <div>
            <dt>Time</dt>
            <dd>{duration((session.state === 'ended' ? session.last : now) - session.started)}</dd>
            <dd class="sub" title={full(session.started)}>since {clock(session.started)}</dd>
          </div>
        </dl>

        {#if fate.length}
          <div class="fate">
            <div class="ribbon" aria-hidden="true">
              {#each fate as f (f.id)}<i class={f.id} style:flex={f.n}></i>{/each}
            </div>
            <ul aria-label="What became of the {formatCount(detail?.outcome.written ?? 0, 'line')} it wrote">
              {#each fate as f (f.id)}
                <li><i class={f.id} aria-hidden="true"></i><b>{formatNumber(f.n)}</b> {f.label}</li>
              {/each}
            </ul>
          </div>
        {/if}

        {#each clashes as o (o.id)}
          <button class="clash" onclick={() => app.openOverlap(o.id)}>
            <span class="bd-badge bd-badge--{tone(o.level) ?? 'warn'}">{LEVEL[o.level]}</span>
            <span>with {against(o, id, app.sessions)} in <code>{o.files[0]?.path}</code>{o.count > 1 ? ` and ${formatCount(o.count - 1, 'more file')}` : ''}</span>
          </button>
        {/each}

        <div class="actions">
          {#if session.state !== 'ended'}<button class="bd-btn bd-btn--sm" onclick={jump}>Jump to session</button>{/if}
          {#if session.target.length}
            <button class="bd-btn bd-btn--sm" onclick={() => session && app.showSession(session)}>Show on map</button>
          {/if}
        </div>
        {#if note}<p class="sub" role="status">{note}</p>{/if}
        {#if error}<p class="sub" role="alert">{error}</p>{/if}
      </section>

      <div class="parts" role="tablist" aria-label="Session">
        {#each parts as p (p.id)}
          <button
            id="session-tab-{p.id}"
            role="tab"
            aria-selected={part === p.id}
            aria-controls={part === p.id ? `session-${p.id}` : undefined}
            tabindex={part === p.id ? 0 : -1}
            onclick={() => (part = p.id)}
            onkeydown={partKey}>{p.label}{#if p.n !== null}<span class="n">{formatNumber(p.n)}</span>{/if}</button
          >
        {/each}
      </div>

      <div id="session-{part}" role="tabpanel" aria-labelledby="session-tab-{part}" class="part">
        {#if part === 'timeline'}
          {#if !page}
            <p class="msg" role="status">Reading its log…</p>
          {:else if page.turns.length === 0}
            <p class="msg">Nothing logged yet. Turns show here once it gets a prompt.</p>
          {:else}
            <ol class="turns">
              {#each page.turns as t, i (t.id)}
                {@const open = isOpen(t, i)}
                <li class="turn">
                  <button class="turn-head" aria-expanded={open} title={full(t.start)} onclick={() => (turned[t.id] = !open)}>
                    <span class="chevron" class:open><ChevronRight size={16} strokeWidth={1.5} aria-hidden="true" /></span>
                    <span class="digest">{digest(t)}</span>
                    <time datetime={new Date(t.start).toISOString()}>{clock(t.start)}</time>
                    <span class="meta">{meta(t)}</span>
                  </button>
                  {#if open}
                    {@const hidden = whole[t.id] ? 0 : Math.max(0, t.steps.length - STEPS)}
                    <ol class="steps">
                      {#if t.prompt}
                        <li class="step">
                          <MessageSquare size={16} strokeWidth={1.5} aria-hidden="true" />
                          <span title="Braid never stores the words">You sent a prompt</span>
                        </li>
                      {/if}
                      {#if hidden}
                        <li class="step">
                          <span></span>
                          <button class="more" onclick={() => (whole[t.id] = true)}>{formatCount(hidden, 'earlier step')}</button>
                        </li>
                      {/if}
                      {#each t.steps.slice(hidden) as s, j (hidden + j)}
                        {@const Icon = icons[s.kind]}
                        {@const w = stepWords(s)}
                        <li class="step" class:wait={s.kind === 'wait'}>
                          <Icon size={16} strokeWidth={1.5} aria-hidden="true" />
                          <div class="say" title={full(s.at)}>
                            <span>
                              {w.say}
                              {#if s.kind === 'commit' && s.sha && session.repo}
                                {@const sha = s.sha}
                                <button class="sha" onclick={() => session?.repo && app.openCommit(session.repo, sha)}>{w.code}</button>
                              {:else if w.code}<code>{w.code}</code>{/if}{w.rest}
                            </span>
                            {#if s.files.length > 1}
                              <span class="names">{s.files.slice(0, 4).join(', ')}{s.files.length > 4 ? ` and ${s.files.length - 4} more` : ''}</span>
                            {/if}
                          </div>
                          <span class="right">
                            {#if s.failed}<span class="bad">{s.count > 1 ? `${s.failed} failed` : 'failed'}</span>{/if}
                            {#if s.added}<span class="bd-add">+{formatNumber(s.added)}</span>{/if}
                            {#if s.removed}<span class="bd-del">−{formatNumber(s.removed)}</span>{/if}
                            {#if length(s)}<span>{length(s)}</span>{/if}
                          </span>
                        </li>
                      {/each}
                      {#if t.end === null}
                        <li class="step now"><span class="dot" aria-hidden="true"></span><span>{session.state === 'waiting' ? 'Waiting for you' : 'Working'}</span></li>
                      {/if}
                    </ol>
                  {/if}
                </li>
              {/each}
            </ol>
            {#if page.more}
              <button class="older bd-btn bd-btn--sm" disabled={older} onclick={loadOlder}>{older ? 'Reading…' : 'Show earlier turns'}</button>
            {:else}
              <p class="msg end">That’s all of it. Braid keeps names, times and counts, never prompts, file contents or output.</p>
            {/if}
          {/if}
        {:else if part === 'files'}
          {#if !detail?.files.length}
            <p class="msg">It hasn’t written to a file.</p>
          {:else}
            <ul class="rows">
              {#each detail.files as f (f.path)}
                <li>
                  <button class="row" title="Show {f.path} on the map" onclick={() => show(f.path)}>
                    <code>{f.path}</code>
                    <span class="right">
                      {#if f.added}<span class="bd-add">+{formatNumber(f.added)}</span>{/if}
                      {#if f.removed}<span class="bd-del">−{formatNumber(f.removed)}</span>{/if}
                    </span>
                    <span class="sub">{formatCount(f.edits, 'edit')}, last {ago(f.last / 1000, now / 1000)}</span>
                  </button>
                </li>
              {/each}
            </ul>
          {/if}
        {:else if part === 'commits'}
          {#if !detail?.commits.length}
            <p class="msg">None of its lines are in a commit yet.</p>
          {:else}
            <ul class="rows">
              {#each detail.commits as c (c.repo + c.sha)}
                <li>
                  <button class="row" title="Open in the Repository view" onclick={() => app.openCommit(c.repo, c.sha)}>
                    <span class="subject">{c.subject}</span>
                    <span class="right"><code>{c.sha.slice(0, 7)}</code></span>
                    <span class="sub">
                      {c.repo_name} · {formatNumber(c.lines + c.mixed)} of its lines{c.mixed ? `, ${formatNumber(c.mixed)} changed by a person first` : ''} · {ago(c.at / 1000, now / 1000)}
                    </span>
                  </button>
                </li>
              {/each}
            </ul>
          {/if}
        {:else if !detail}
          <p class="msg" role="status">Reading…</p>
        {:else if !detail.reading && !detail.models.length}
          <p class="msg">Reading usage is switched off: <code>usage = false</code> in <code>~/.braid/settings.toml</code>.</p>
        {:else if !detail.models.length}
          <p class="msg">Braid has read no usage for this session. Its own session file may be gone, or it hasn’t answered yet.</p>
        {:else}
          <div class="table">
            <table>
              <thead><tr><th scope="col">Model</th><th scope="col">Read</th><th scope="col">Cached</th><th scope="col">Written</th><th scope="col">Estimate</th></tr></thead>
              <tbody>
                {#each detail.models as m (m.model)}
                  <tr>
                    <th scope="row" title={m.model}>{modelName(m.model)}<span class="sub">{formatCount(m.requests, 'response')}</span></th>
                    <td title={formatNumber(m.input + m.cache_write)}>{tokens(m.input + m.cache_write)}</td>
                    <td title={formatNumber(m.cache_read)}>{tokens(m.cache_read)}</td>
                    <td title={formatNumber(m.output)}>{tokens(m.output)}</td>
                    <td>{m.cost === null ? 'no price' : money(m.cost)}</td>
                  </tr>
                {/each}
              </tbody>
              {#if detail.models.length > 1 && all}
                <tfoot>
                  <tr>
                    <th scope="row">Together</th>
                    <td>{tokens(all.input + all.cache_write)}</td>
                    <td>{tokens(all.cache_read)}</td>
                    <td>{tokens(all.output)}</td>
                    <td>{all.cost === null ? 'no price' : money(all.cost)}</td>
                  </tr>
                </tfoot>
              {/if}
            </table>
          </div>
          <p class="msg end">
            Tokens as {session.name} reported them. The estimate uses list prices read on {detail.prices_read}; a subscription isn’t
            billed per token.{#if all?.unpriced && all.cost !== null}{' '}It leaves out {formatCount(all.unpriced, 'response')} from models with no known price.{/if}
          </p>
        {/if}
      </div>
    {/if}
  </div>
</div>

<style>
  .session {
    display: grid;
    grid-template-rows: auto minmax(0, 1fr);
    min-height: 0;
  }
  .bar {
    display: flex;
    justify-content: space-between;
    padding: var(--space-2);
    border-bottom: 1px solid var(--line);
  }
  .close {
    width: 26px;
    padding: 0;
    justify-content: center;
    color: var(--ink-muted);
  }
  .scroll {
    overflow-y: auto;
    scrollbar-color: var(--line-strong) transparent;
    scrollbar-width: thin;
  }
  .head {
    display: grid;
    gap: var(--space-3);
    padding: var(--space-3) var(--space-4) var(--space-4);
  }
  .who {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }
  h2 {
    flex: 1;
    min-width: 0;
    margin: 0;
    font: 600 var(--body-size) / var(--body-line) var(--font-sans);
    overflow-wrap: anywhere;
  }
  .where {
    margin: 0;
    font: var(--code-sm);
    color: var(--ink-muted);
    overflow-wrap: anywhere;
  }
  .wants {
    margin: 0;
    font-weight: 600;
    overflow-wrap: anywhere;
  }
  .figures {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: var(--space-3);
    margin: 0;
  }
  .figures dt {
    font: var(--label);
    letter-spacing: var(--label-tracking);
    color: var(--ink-muted);
  }
  .figures dd {
    margin: 0;
    font: 600 var(--heading-size) / var(--heading-line) var(--font-sans);
  }
  .figures dd.sub,
  .sub {
    margin: 0;
    font: 400 var(--label-size) / var(--label-line) var(--font-sans);
    color: var(--ink-muted);
  }
  .fate {
    display: grid;
    gap: var(--space-2);
  }
  /* How settled its lines are, dark to hollow: not an authorship colour. */
  .ribbon {
    display: flex;
    gap: 2px;
    height: 8px;
  }
  .ribbon i {
    min-width: 3px;
    border-radius: 2px;
  }
  .fate i.committed {
    background: var(--ink);
  }
  .fate i.changed {
    background: var(--line-strong);
  }
  .fate i.pending {
    background: transparent;
    box-shadow: inset 0 0 0 var(--stroke-mark) var(--ink-muted);
  }
  .fate i.gone {
    background: var(--surface-sunken);
    box-shadow: inset 0 0 0 1px var(--line);
  }
  .fate ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 2px;
    font: 400 var(--label-size) / var(--label-line) var(--font-sans);
    color: var(--ink-muted);
  }
  .fate li {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }
  .fate li i {
    width: 10px;
    height: 10px;
    border-radius: 2px;
    flex: none;
  }
  .fate b {
    font-weight: 600;
    color: var(--ink);
    font-variant-numeric: tabular-nums;
  }
  .clash {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-2);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-md);
    background: none;
    color: var(--ink);
    font: var(--body-sm);
    text-align: left;
    overflow-wrap: anywhere;
    cursor: pointer;
  }
  .clash:hover {
    background: var(--surface-sunken);
  }
  .actions {
    display: flex;
    gap: var(--space-2);
  }
  .parts {
    position: sticky;
    top: 0;
    z-index: 1;
    display: flex;
    gap: var(--space-4);
    padding: 0 var(--space-4);
    border-bottom: 1px solid var(--line);
    background: var(--surface-raised);
  }
  .parts button {
    display: inline-flex;
    gap: var(--space-1);
    padding: var(--space-2) 0;
    border: 0;
    background: none;
    color: var(--ink-muted);
    font: var(--label);
    letter-spacing: var(--label-tracking);
    cursor: pointer;
  }
  .parts [aria-selected='true'] {
    color: var(--ink);
    box-shadow: inset 0 calc(-1 * var(--stroke-strong)) 0 var(--ink);
  }
  .n {
    font: var(--code-sm);
    color: var(--ink-muted);
  }
  .turns,
  .steps,
  .rows {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .turn + .turn {
    border-top: 1px solid var(--line);
  }
  .turn-head {
    width: 100%;
    display: grid;
    grid-template-columns: 16px minmax(0, 1fr) auto;
    gap: 2px var(--space-2);
    padding: var(--space-2) var(--space-4) var(--space-2) var(--space-3);
    border: 0;
    background: none;
    color: var(--ink);
    font: var(--body-sm);
    text-align: left;
    cursor: pointer;
  }
  .turn-head:hover,
  .row:hover {
    background: var(--surface-sunken);
  }
  .chevron {
    display: grid;
    place-items: center;
    height: var(--body-sm-line);
    color: var(--ink-muted);
  }
  .chevron.open {
    transform: rotate(90deg);
  }
  .digest {
    font-weight: 600;
  }
  time {
    font: var(--code-sm);
    line-height: var(--body-sm-line);
    color: var(--ink-muted);
  }
  .meta {
    grid-column: 2 / -1;
    font: var(--code-sm);
    color: var(--ink-muted);
  }
  .steps {
    display: grid;
    padding: 0 var(--space-4) var(--space-3) calc(var(--space-3) + 16px + var(--space-2));
  }
  .step {
    display: grid;
    grid-template-columns: 16px minmax(0, 1fr) auto;
    gap: var(--space-2);
    padding: 3px 0;
    color: var(--ink);
  }
  .step > :global(svg) {
    margin-top: 1px;
    color: var(--ink-muted);
  }
  .step.wait > :global(svg) {
    color: var(--warn);
  }
  .say {
    display: grid;
    overflow-wrap: anywhere;
  }
  .names {
    font: var(--code-sm);
    color: var(--ink-muted);
  }
  code {
    font: var(--code-sm);
    color: var(--ink);
    overflow-wrap: anywhere;
  }
  .right {
    display: flex;
    gap: var(--space-2);
    font: var(--code-sm);
    line-height: var(--body-sm-line);
    color: var(--ink-muted);
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }
  .bad {
    color: var(--crit);
  }
  .more,
  .sha {
    justify-self: start;
    padding: 0;
    border: 0;
    background: none;
    color: var(--ink);
    font: var(--body-sm);
    text-decoration: underline;
    text-decoration-color: var(--line-strong);
    text-underline-offset: 2px;
    cursor: pointer;
  }
  .sha {
    font: var(--code-sm);
  }
  .more:hover,
  .sha:hover {
    text-decoration-color: var(--ink);
  }
  .now {
    color: var(--ink-muted);
  }
  .dot {
    align-self: center;
    justify-self: center;
    width: 7px;
    height: 7px;
    border-radius: var(--radius-pill);
    background: var(--accent);
  }
  .older {
    margin: var(--space-3) var(--space-4);
  }
  .row {
    width: 100%;
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    gap: 2px var(--space-3);
    padding: var(--space-2) var(--space-4);
    border: 0;
    border-bottom: 1px solid var(--line);
    background: none;
    color: var(--ink);
    font: var(--body-sm);
    text-align: left;
    cursor: pointer;
  }
  .row .sub {
    grid-column: 1 / -1;
  }
  .subject {
    overflow-wrap: anywhere;
  }
  .table {
    overflow-x: auto;
    padding: var(--space-2) var(--space-4) 0;
  }
  table {
    width: 100%;
    border-collapse: collapse;
    font: var(--body-sm);
    font-variant-numeric: tabular-nums;
  }
  th,
  td {
    padding: var(--space-2) 0 var(--space-2) var(--space-3);
    border-bottom: 1px solid var(--line);
    text-align: right;
    vertical-align: top;
    white-space: nowrap;
  }
  thead th {
    font: var(--label);
    letter-spacing: var(--label-tracking);
    color: var(--ink-muted);
  }
  th:first-child {
    padding-left: 0;
    text-align: left;
    white-space: normal;
    overflow-wrap: anywhere;
  }
  tbody th {
    font-weight: 400;
  }
  tbody th .sub {
    display: block;
  }
  tfoot th,
  tfoot td {
    font-weight: 600;
    border-bottom: 0;
  }
  .msg {
    margin: 0;
    padding: var(--space-3) var(--space-4);
    color: var(--ink-muted);
  }
  .end {
    font: 400 var(--label-size) / var(--label-line) var(--font-sans);
  }
  button:focus-visible {
    outline: var(--stroke-strong) solid var(--accent);
    outline-offset: 2px;
  }
  .turn-head:focus-visible,
  .row:focus-visible {
    outline-offset: -2px;
  }
</style>
