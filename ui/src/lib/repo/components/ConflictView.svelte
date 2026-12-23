<script lang="ts">
  // The three-way resolver: each conflict shows both sides, named by branch,
  // never ours and theirs, and what was there before both; take a side, both,
  // or edit the result, then mark the file resolved.
  import { tick } from 'svelte';
  import { failure } from '../api.ts';
  import { chosen, conflicts, hasMarkers, parseConflicts, resolveText, versions, withBase, type Choice, type Part } from '../conflict.ts';
  import { externalTool } from '../extras.ts';
  import { typing } from '../keys.ts';
  import Code from './Code.svelte';
  import { repo } from '../store.svelte.ts';
  import { plural } from '../text.ts';
  import type { Conflict } from '../types.ts';

  let { path }: { path: string } = $props();

  let data = $state.raw<Conflict | null>(null);
  let error = $state<string | null>(null);
  let parts = $state.raw<Part[]>([]);
  let choices = $state<(Choice | null)[]>([]);
  let result = $state('');
  let edited = $state(false);
  let at = $state(0);
  /** Resolving it here says so itself. */
  let resolving = $state(false);

  const blocks = $derived(conflicts(parts));
  const left = $derived(choices.filter((c) => !c).length);
  const deletion = $derived(!!data && (data.kind === 'DU' || data.kind === 'UD' || data.kind === 'DD' || data.kind === 'AU' || data.kind === 'UA'));
  const ours = $derived(data?.ours_label || 'your side');
  const theirs = $derived(data?.theirs_label || 'their side');

  $effect(() => {
    const api = repo.api;
    const p = path;
    if (!api) return;
    let gone = false;
    error = null;
    api
      .conflict(p)
      .then((c) => {
        if (gone) return;
        data = c;
        parts = withBase(parseConflicts(c.merged ?? ''), c.diff3);
        choices = conflicts(parts).map(() => null);
        result = c.merged ?? '';
        edited = false;
        at = 0;
      })
      .catch((e: unknown) => {
        if (!gone) error = failure(e).message;
      });
    return () => {
      gone = true;
    };
  });

  // Resolved elsewhere (a merge tool, the terminal), or the merge aborted:
  // what's shown here is no longer the file.
  $effect(() => {
    if (!data || resolving || repo.files.some((f) => f.path === path && f.conflict)) return;
    // After an undo or an abort from here, what it says matters more.
    if (!repo.acting) repo.say(`${path} has no conflict any more.`);
    repo.mode = 'changes';
    repo.path = null;
  });

  function choose(i: number, c: Choice): void {
    const next = [...choices];
    next[i] = next[i] === c ? null : c;
    choices = next;
    result = resolveText(parts, choices);
    edited = false;
    // On to the next one not decided.
    const n = next.findIndex((x, j) => j > i && !x);
    if (n >= 0) void go(n);
  }

  function all(c: Choice): void {
    choices = blocks.map(() => c);
    result = resolveText(parts, choices);
    edited = false;
  }

  async function go(i: number): Promise<void> {
    if (!blocks.length) return;
    at = (i + blocks.length) % blocks.length;
    await tick();
    document.getElementById(`cf-${at}`)?.scrollIntoView({ block: 'center' });
  }

  async function resolve(content: string | null, take: 'ours' | 'theirs' | null, del = false): Promise<void> {
    const body = del ? { path, delete: true } : take ? { path, take } : { path, content };
    resolving = true;
    const r = await repo.write('Resolve', 'resolve', body, `Resolved ${path}.`);
    resolving = false;
    if (r) {
      repo.mode = 'changes';
      repo.path = null;
    }
  }

  function markResolved(): void {
    if (hasMarkers(result)) {
      repo.confirm(
        'Conflict markers left',
        `The result still has ${plural(conflicts(parseConflicts(result)).length, 'conflict')} marked in it. Mark ${path} as resolved anyway?`,
        'Mark as resolved',
        () => resolve(result, null),
      );
      return;
    }
    void resolve(result, null);
  }

  function onKey(e: KeyboardEvent): void {
    if (e.defaultPrevented || typing(e.target) || repo.dialog || e.metaKey || e.ctrlKey || e.altKey) return;
    if (e.key === 'n' || e.key === 'N') {
      e.preventDefault();
      e.stopImmediatePropagation();
      void go(at + (e.key === 'n' ? 1 : -1));
    }
  }

  const lines = (l: string[]): string => (l.length ? l.join('\n') : '(nothing)');

  /** Plain text between conflicts, shortened to its edges. */
  function context(lines: string[], before: boolean, after: boolean): { text: string; cut: number } {
    const keep = 3;
    if (lines.length <= keep * 2 + 1) return { text: lines.join('\n'), cut: 0 };
    const head = after ? lines.slice(0, keep) : [];
    const tail = before ? lines.slice(-keep) : [];
    return { text: [...head, '⋯', ...tail].join('\n'), cut: lines.length - head.length - tail.length };
  }
</script>

<svelte:window onkeydown={onKey} />

<section class="conflict" aria-label="Resolve {path}">
  <header>
    <h2>Resolve <span class="mono">{path}</span></h2>
    {#if blocks.length}
      <span class="n" aria-live="polite">{left ? `${plural(left, 'conflict')} left of ${blocks.length}` : 'Every conflict decided'}</span>
      <button class="bd-btn bd-btn--sm bd-btn--ghost" onclick={() => void go(at - 1)} aria-keyshortcuts="Shift+N">Previous</button>
      <button class="bd-btn bd-btn--sm bd-btn--ghost" onclick={() => void go(at + 1)} aria-keyshortcuts="n">Next</button>
    {/if}
    <button class="bd-btn bd-btn--sm bd-btn--ghost" onclick={() => externalTool('merge', path)}>Open in merge tool</button>
    <button class="bd-btn bd-btn--sm bd-btn--ghost" onclick={() => (repo.mode = 'changes')}>Back to changes</button>
  </header>

  {#if error}
    <p class="msg" role="alert">{error}</p>
  {:else if !data}
    <p class="msg">Loading…</p>
  {:else if data.binary || deletion || !blocks.length}
    <div class="whole">
      <p>
        {#if deletion}
          One side deleted {path} and the other changed it. Keep a version, or delete the file.
        {:else if data.binary}
          Braid can’t merge {path} line by line: it’s binary, or text that isn’t UTF-8. Keep one side’s version.
        {:else}
          Braid found no conflict markers in {path}. If it looks right, mark it resolved.
        {/if}
      </p>
      <div class="acts">
        {#each versions(data) as v (v.take)}
          <button class="bd-btn" onclick={() => void resolve(null, v.take)}>Keep {v.name}’s version</button>
        {/each}
        {#if deletion}<button class="bd-btn bd-btn--danger" onclick={() => void resolve(null, null, true)}>Delete the file</button>{/if}
        {#if !data.binary && !deletion}<button class="bd-btn bd-btn--primary" onclick={() => void resolve(result, null)}>Mark as resolved</button>{/if}
      </div>
    </div>
  {:else}
    <div class="body">
      <div class="whole-acts">
        <span>For every conflict:</span>
        <button class="bd-btn bd-btn--sm" onclick={() => all('ours')}>Take {ours}</button>
        <button class="bd-btn bd-btn--sm" onclick={() => all('theirs')}>Take {theirs}</button>
      </div>
      <div class="parts">
        {#each parts as p, pi (pi)}
          {#if p.kind === 'text'}
            {@const c = context(p.lines, pi > 0, pi < parts.length - 1)}
            <pre class="ctx" aria-label={c.cut ? `${c.cut} unchanged lines` : undefined}><Code text={c.text} {path} /></pre>
          {:else}
            {@const bi = parts.slice(0, pi).filter((x) => x.kind === 'conflict').length}
            {@const ch = choices[bi] ?? null}
            <div class="block" id="cf-{bi}" class:current={bi === at} class:done={!!ch}>
              <div class="sides" class:three={!!p.base}>
                <div class="side">
                  <div class="label">{ours}</div>
                  <pre><Code text={lines(p.ours)} {path} /></pre>
                </div>
                {#if p.base}
                  <div class="side base">
                    <div class="label">{p.wide ? 'Before both, with the lines around it' : 'Before both'}</div>
                    <pre><Code text={lines(p.base)} {path} /></pre>
                  </div>
                {/if}
                <div class="side">
                  <div class="label">{theirs}</div>
                  <pre><Code text={lines(p.theirs)} {path} /></pre>
                </div>
              </div>
              <div class="choose" role="group" aria-label="Conflict {bi + 1} of {blocks.length}">
                <button class="bd-btn bd-btn--sm" aria-pressed={ch === 'ours'} onclick={() => choose(bi, 'ours')}>Take {ours}</button>
                <button class="bd-btn bd-btn--sm" aria-pressed={ch === 'theirs'} onclick={() => choose(bi, 'theirs')}>Take {theirs}</button>
                <button class="bd-btn bd-btn--sm" aria-pressed={ch === 'both'} onclick={() => choose(bi, 'both')}>Both, {ours} first</button>
                <button class="bd-btn bd-btn--sm" aria-pressed={ch === 'both-theirs-first'} onclick={() => choose(bi, 'both-theirs-first')}>
                  Both, {theirs} first
                </button>
                {#if p.base && !p.wide}
                  <button class="bd-btn bd-btn--sm" aria-pressed={ch === 'base'} onclick={() => choose(bi, 'base')}>Put back what was there before</button>
                {/if}
                {#if ch}<span class="picked">Result: {plural(chosen(p, ch).length, 'line')}</span>{/if}
              </div>
            </div>
          {/if}
        {/each}
      </div>
      <div class="result">
        <label for="cf-result" class="label">
          Result{#if edited}<span class="faint">, edited by hand</span>{/if}
        </label>
        <textarea
          id="cf-result"
          spellcheck="false"
          value={result}
          oninput={(e) => {
            result = e.currentTarget.value;
            edited = true;
          }}
        ></textarea>
        <div class="acts">
          <button class="bd-btn bd-btn--primary" onclick={markResolved}>Mark {path} as resolved</button>
          <button
            class="bd-btn bd-btn--ghost"
            onclick={() => {
              choices = blocks.map(() => null);
              result = data?.merged ?? '';
              edited = false;
            }}>Start over</button
          >
        </div>
      </div>
    </div>
  {/if}
</section>

<style>
  .conflict {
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
  .n {
    font: var(--body-sm);
    color: var(--ink-muted);
  }
  .body {
    display: grid;
    grid-template-rows: auto minmax(0, 1fr) minmax(160px, 35%);
    min-height: 0;
  }
  .whole-acts {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-2) var(--space-4);
    font: var(--body-sm);
    color: var(--ink-muted);
    border-bottom: 1px solid var(--line);
  }
  .parts {
    overflow: auto;
    padding: var(--space-3) var(--space-4);
    display: grid;
    gap: var(--space-2);
    align-content: start;
  }
  pre {
    margin: 0;
    font: var(--code-sm);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    tab-size: 4;
  }
  .ctx {
    color: var(--ink-muted);
    padding: 0 var(--space-2);
  }
  .block {
    border: 1px solid var(--warn);
    border-radius: var(--radius-md);
    overflow: hidden;
  }
  .block.done {
    border-color: var(--line-strong);
  }
  .block.current {
    box-shadow: 0 0 0 var(--stroke-strong) var(--accent);
  }
  .sides {
    display: grid;
    grid-template-columns: 1fr 1fr;
  }
  .sides.three {
    grid-template-columns: 1fr 1fr 1fr;
  }
  .side {
    min-width: 0;
    border-right: 1px solid var(--line);
  }
  .side:last-child {
    border-right: 0;
  }
  .side pre {
    padding: var(--space-2);
  }
  .base {
    background: var(--surface-sunken);
  }
  .label {
    display: block;
    font: var(--label);
    color: var(--ink-muted);
    padding: var(--space-1) var(--space-2);
    border-bottom: 1px solid var(--line);
    background: var(--surface);
  }
  .choose {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-1);
    padding: var(--space-2);
    border-top: 1px solid var(--line);
    background: var(--surface);
  }
  .choose .bd-btn[aria-pressed='true'] {
    background: var(--accent-soft);
    border-color: var(--accent);
  }
  .picked {
    font: var(--body-sm);
    color: var(--ink-muted);
    margin-left: var(--space-2);
  }
  .result {
    display: grid;
    grid-template-rows: auto minmax(0, 1fr) auto;
    border-top: 1px solid var(--line);
    min-height: 0;
  }
  .faint {
    color: var(--ink-faint);
    font-weight: 400;
  }
  textarea {
    font: var(--code-sm);
    color: var(--ink);
    background: var(--surface-sunken);
    border: 0;
    padding: var(--space-2) var(--space-4);
    resize: none;
    min-height: 0;
    tab-size: 4;
  }
  .acts {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
    padding: var(--space-2) var(--space-4);
  }
  .whole {
    padding: var(--space-4);
    font: var(--body-sm);
  }
  .whole p {
    margin: 0 0 var(--space-3);
  }
  .msg {
    margin: var(--space-4);
    font: var(--body-sm);
    color: var(--ink-muted);
  }
</style>
