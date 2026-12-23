<script lang="ts">
  // Blame with authorship: each line's commit, and who or what wrote it
  // (human, agent, mixed or unknown, always colour plus pattern) with its
  // evidence grade. Unknown stays unknown, never human.
  import { ago } from '../../format.ts';
  import { failure } from '../api.ts';
  import { openIn, showLineHistory } from '../extras.ts';
  import { langFor, tokenizeLines } from '../syntax.ts';
  import { showHistory } from '../menus.ts';
  import { repo } from '../store.svelte.ts';
  import { dateTime, short } from '../text.ts';
  import type { Blame, BlameLine } from '../types.ts';

  let { path, rev = null }: { path: string; rev?: string | null } = $props();

  let blame = $state.raw<Blame | null>(null);
  let error = $state<string | null>(null);

  $effect(() => {
    const api = repo.api;
    const p = path;
    const r = rev;
    void repo.version;
    if (!api) return;
    let gone = false;
    error = null;
    api
      .blame(p, r)
      .then((b) => {
        if (!gone) blame = b;
      })
      .catch((e: unknown) => {
        if (!gone) error = failure(e).message;
      });
    return () => {
      gone = true;
    };
  });

  /** Lines picked by their numbers (shift extends), for line history and
   * the editor. */
  let pick = $state<[number, number] | null>(null);
  let anchor: number | null = null;

  const toks = $derived(blame ? tokenizeLines(langFor(path), blame.lines.map((l) => l.text)) : []);

  // Another file or revision: nothing picked.
  $effect(() => {
    void path;
    void rev;
    pick = null;
    anchor = null;
  });

  function pickLine(n: number, extend: boolean): void {
    if (extend && anchor !== null) pick = [Math.min(anchor, n), Math.max(anchor, n)];
    else {
      anchor = n;
      pick = pick && pick[0] === n && pick[1] === n ? null : [n, n];
    }
  }

  const KIND = { human: 'Human', ai: 'Agent', mixed: 'Mixed', unknown: 'Unknown' } as const;

  const totals = $derived.by(() => {
    const t = { human: 0, ai: 0, mixed: 0, unknown: 0 };
    for (const l of blame?.lines ?? []) t[l.kind]++;
    return t;
  });

  /** The first line of each run of one commit shows the commit. */
  function first(lines: BlameLine[], i: number): boolean {
    return i === 0 || lines[i - 1]?.sha !== lines[i]?.sha;
  }

  function who(l: BlameLine): string {
    if (l.kind === 'ai') return `written by ${l.agent ?? 'an agent'}`;
    if (l.kind === 'mixed') return `written by ${l.agent ?? 'an agent'}, then changed by a person`;
    if (l.kind === 'human') return 'written by a person';
    return 'no record of who wrote it';
  }
</script>

<section class="blame" aria-label="Blame of {path}">
  <header>
    <h2><span class="mono">{path}</span>{#if rev}<span class="at"> at {short(rev)}</span>{/if}</h2>
    {#if pick}
      {@const [a, b] = pick}
      <span class="picked" aria-live="polite">{a === b ? `Line ${a}` : `Lines ${a}–${b}`}</span>
      <button class="bd-btn bd-btn--sm" onclick={() => showLineHistory({ path, from: a, to: b, rev: rev ?? 'WORK' })}>History of {a === b ? 'this line' : 'these lines'}</button>
      <button class="bd-btn bd-btn--sm bd-btn--ghost" onclick={() => void openIn('editor', path, a)}>Open in editor at line {a}</button>
    {:else}
      <button class="bd-btn bd-btn--sm bd-btn--ghost" onclick={() => void openIn('editor', path)}>Open in editor</button>
    {/if}
    <button class="bd-btn bd-btn--sm" onclick={() => showHistory(path)}>History of this file</button>
    <button class="bd-btn bd-btn--sm bd-btn--ghost" onclick={() => (repo.mode = 'history')}>Back to commits</button>
  </header>
  {#if blame}
    <div class="bd-authkey key" aria-label="Authorship of this file">
      <span><i class="bd-auth bd-auth--human"></i> Human {totals.human}</span>
      <span><i class="bd-auth bd-auth--ai"></i> Agent {totals.ai}</span>
      <span><i class="bd-auth bd-auth--mixed"></i> Mixed {totals.mixed}</span>
      <span><i class="bd-auth bd-auth--unknown"></i> Unknown {totals.unknown}</span>
      <span class="note">Grades: A captured, B observed, C imported, D weak signal, U unknown.</span>
    </div>
  {/if}
  <div class="scroll">
    {#if error}
      <p class="msg" role="alert">{error}</p>
    {:else if !blame}
      <p class="msg">Loading blame…</p>
    {:else}
      <table>
        <thead class="sr-only">
          <tr><th>Commit</th><th>Authorship</th><th>Grade</th><th>Line</th><th>Code</th></tr>
        </thead>
        <tbody>
          {#each blame.lines as l, i (l.line)}
            {@const top = first(blame.lines, i)}
            <tr class:top>
              <td class="commit">
                {#if top}
                  {#if l.sha}
                    <button class="sha" onclick={() => l.sha && repo.showCommit(l.sha)} title={l.summary ?? ''}>{short(l.sha)}</button>
                    <span class="who">{l.author}</span>
                    <span class="when" title={l.time ? dateTime(l.time) : ''}>{l.time ? ago(l.time) : ''}</span>
                  {:else}
                    <span class="who">Not committed yet</span>
                  {/if}
                {/if}
              </td>
              <td class="kind">
                <span class="bd-auth bd-auth--{l.kind}" title="{KIND[l.kind]}: {who(l)}"></span>
                <span class="sr-only">{KIND[l.kind]}, {who(l)}</span>
              </td>
              <td class="grade"><span class="bd-grade bd-grade--{l.grade.toLowerCase()}" title="Evidence grade {l.grade}">{l.grade}</span></td>
              <td class="no">
                <button
                  class="ln"
                  class:on={!!pick && l.line >= pick[0] && l.line <= pick[1]}
                  aria-pressed={!!pick && l.line >= pick[0] && l.line <= pick[1]}
                  aria-label="Pick line {l.line}"
                  title="Pick this line; shift-click to pick a range"
                  onclick={(e) => pickLine(l.line, e.shiftKey)}>{l.line}</button
                >
              </td>
              <!-- prettier-ignore -->
              <td class="code" class:on={!!pick && l.line >= pick[0] && l.line <= pick[1]}>{#each toks[i] ?? [] as t, k (k)}{#if t.kind}<span class="tk-{t.kind}">{t.text}</span>{:else}{t.text}{/if}{/each}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    {/if}
  </div>
</section>

<style>
  .blame {
    display: flex;
    flex-direction: column;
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
  .at {
    color: var(--ink-muted);
  }
  .key {
    padding: var(--space-2) var(--space-4);
    border-bottom: 1px solid var(--line);
  }
  .key i {
    font-style: normal;
  }
  .note {
    color: var(--ink-muted);
  }
  .scroll {
    flex: 1;
    overflow: auto;
    min-height: 0;
    scrollbar-color: var(--line-strong) transparent;
    scrollbar-width: thin;
  }
  table {
    border-collapse: collapse;
    width: 100%;
    font: var(--code-sm);
  }
  td {
    padding: 0 var(--space-2);
    vertical-align: middle;
    height: 20px;
    white-space: nowrap;
  }
  tr.top td {
    border-top: 1px solid var(--line);
  }
  .commit {
    width: 260px;
    max-width: 260px;
    overflow: hidden;
    text-overflow: ellipsis;
    color: var(--ink-muted);
    font: var(--body-sm);
  }
  .sha {
    font: var(--code-sm);
    border: 0;
    background: none;
    padding: 0;
    color: var(--ink);
    text-decoration: underline;
    text-decoration-color: var(--line-strong);
    cursor: pointer;
  }
  .who {
    margin-left: var(--space-1);
  }
  .when {
    margin-left: var(--space-1);
    color: var(--ink-faint);
  }
  .kind,
  .grade {
    width: 24px;
    padding: 0 2px;
  }
  .grade .bd-grade {
    width: 18px;
    height: 18px;
  }
  .no {
    width: 48px;
    text-align: right;
    color: var(--ink-faint);
    user-select: none;
  }
  .code {
    white-space: pre;
    tab-size: 4;
    width: 100%;
  }
  .code.on {
    background: color-mix(in srgb, var(--accent-soft) 70%, transparent);
  }
  .ln {
    all: unset;
    display: block;
    width: 100%;
    text-align: right;
    cursor: pointer;
    font: inherit;
    color: inherit;
  }
  .ln:hover,
  .ln.on {
    color: var(--ink);
  }
  .ln:focus-visible {
    outline: var(--stroke-strong) solid var(--accent);
    outline-offset: 2px;
  }
  .picked {
    font: var(--code-sm);
    color: var(--ink-muted);
  }
  .msg {
    margin: var(--space-4);
    font: var(--body-sm);
    color: var(--ink-muted);
  }
</style>
