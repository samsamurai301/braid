<script lang="ts">
  // One file's diff: inline or side by side, +/- marks as well as colour,
  // changed words highlighted, whitespace and context controls, find, and
  // n / N between hunks. In Local changes, lines and hunks can be picked
  // and staged, unstaged or discarded.
  import ChevronDown from '@lucide/svelte/icons/chevron-down';
  import ChevronUp from '@lucide/svelte/icons/chevron-up';
  import Ellipsis from '@lucide/svelte/icons/ellipsis';
  import Pilcrow from '@lucide/svelte/icons/pilcrow';
  import { tick, untrack } from 'svelte';
  import { discard as discardFiles } from '../actions.ts';
  import {
    countLines,
    countSelected,
    endingsChange,
    endsLine,
    findLines,
    hunkName,
    hunkPairs,
    hunkWords,
    isCut,
    isImagePath,
    lineKey,
    markMatches,
    rangeKeys,
    rowBlocks,
    selectable,
    selectionPairs,
    sideBySide,
    spaceParts,
    stepHunk,
    type Span,
  } from '../diff.ts';
  import { externalTool, filesName, openIn, showLineHistory } from '../extras.ts';
  import { typing } from '../keys.ts';
  import { editorLine, pickedLines } from '../lines.ts';
  import { showBlame } from '../menus.ts';
  import { hunkTokens, langFor, layer, type Piece } from '../syntax.ts';
  import { repo, savePref } from '../store.svelte.ts';
  import { binaryWords, byteSize, linesLabel, plural, spotText, statusWord } from '../text.ts';
  import type { DiffFile, DiffLine, Whitespace } from '../types.ts';
  import EmptyDiff from './EmptyDiff.svelte';
  import SubmoduleDiff from './SubmoduleDiff.svelte';

  let {
    file,
    side = null,
    oldRev = null,
    newRev = null,
    onLoadAll,
    label,
  }: {
    file: DiffFile;
    /** Local changes: `work` stages or discards, `index` unstages. */
    side?: 'work' | 'index' | null;
    /** Revisions for image diffs (a SHA, `INDEX` or `WORK`). */
    oldRev?: string | null;
    newRev?: string | null;
    onLoadAll?: () => void;
    /** What this diff is, for screen readers. */
    label?: string;
  } = $props();

  /** Single lines can be staged only from a diff that shows every change. */
  const picks = $derived(repo.ws === 'none' ? side : null);
  const NEEDS_ALL = 'Show whitespace changes to stage, unstage or discard single lines.';

  let sel = $state<Set<string>>(new Set());
  let anchor = $state<[number, number] | null>(null);
  let cursor = $state<[number, number] | null>(null);
  let hunkAt = $state(-1);
  let find = $state('');
  let findAt = $state(0);
  let body = $state<HTMLElement>();
  /** What is in view of the lines, without the scrollbar. */
  let view = $state(0);
  let images = $state<{ old: string | null; new: string | null; loading: boolean; error: string | null }>({
    old: null,
    new: null,
    loading: true,
    error: null,
  });
  let imageMode = $state<'side' | 'swipe' | 'onion'>('side');
  let swipe = $state(50);
  let onion = $state(50);

  const words = $derived(file.hunks.map((h) => hunkWords(h)));
  /** Syntax tokens per hunk line, carrying comments and strings across lines. */
  const lang = $derived(langFor(file.path));
  const toks = $derived(file.hunks.map((h) => hunkTokens(lang, h.lines)));
  const counts = $derived(countLines(file));
  const pairs = $derived(selectionPairs(sel));
  const picked = $derived(countSelected(file, pairs));
  const hits = $derived(findLines(file, find.trim()));
  const endings = $derived(endingsChange(file));
  const showImage = $derived(file.image || (file.binary && isImagePath(file.path)));

  // A long diff takes a while to draw whole: the first rows show at once
  // and the rest follow a step per frame, with their room kept.
  const STEP = 400;
  /** What the first frame draws: more than a tall screen shows. */
  const FIRST = 200;
  const BLOCK = 100;
  /** A row's height, as the styles below set it. */
  const ROW = 20;
  const split = $derived(repo.diffLayout === 'split' ? file.hunks.map((h) => sideBySide(h)) : null);
  const sizes = $derived(file.hunks.map((h, i) => split?.[i]?.length ?? h.lines.length));
  const total = $derived(sizes.reduce((a, n) => a + n, 0));
  /** Another diff starts again; the same one, changed, stays drawn. */
  const drawing = $derived([oldRev, newRev, file.path].join('\n'));
  let progress = $state.raw({ of: '', rows: FIRST });
  const drawn = $derived(progress.of === drawing ? progress.rows : FIRST);
  const blocks = $derived(rowBlocks(sizes, BLOCK));

  $effect(() => {
    if (drawn >= total) return;
    const next = { of: drawing, rows: drawn + STEP };
    const frame = requestAnimationFrame(() => (progress = next));
    return () => cancelAnimationFrame(frame);
  });

  /** Draws down to a line, to scroll to it. */
  function reach(h: number, l: number): void {
    const rows = sizes.slice(0, h).reduce((a, n) => a + n, l + 1);
    if (rows > drawn) progress = { of: drawing, rows };
  }

  /** Changes only when the diff does. Every read brings a new `file`, and
   * one comes each time anything in the repo moves: what is picked stays. */
  const version = $derived(file.key);

  // A different file, or the same file changed: drop the selection.
  $effect(() => {
    void version;
    void picks;
    sel = new Set();
    anchor = null;
    cursor = null;
    hunkAt = -1;
    findAt = 0;
  });

  /** Changes only when the pictures do, not on every refresh. */
  const imageKey = $derived(showImage ? [file.key, file.path, oldRev, newRev].join('\n') : null);

  // Image diffs fetch both sides' bytes.
  $effect(() => {
    const api = repo.api;
    if (!imageKey || !api) return;
    const { path, orig, status } = untrack(() => file);
    const wantOld = status !== 'A' && oldRev;
    const wantNew = status !== 'D' && newRev;
    let gone = false;
    const urls: string[] = [];
    images = { old: null, new: null, loading: true, error: null };
    void Promise.all([wantOld ? api.blob(oldRev as string, orig ?? path) : null, wantNew ? api.blob(newRev as string, path) : null])
      .then(([o, n]) => {
        if (o) urls.push(o);
        if (n) urls.push(n);
        if (!gone) images = { old: o, new: n, loading: false, error: null };
      })
      .catch(() => {
        if (!gone) images = { old: null, new: null, loading: false, error: 'Braid couldn’t load this image.' };
      });
    return () => {
      gone = true;
      for (const u of urls) URL.revokeObjectURL(u);
    };
  });

  function setLayout(l: 'inline' | 'split'): void {
    repo.diffLayout = l;
    savePref('braid.diff-layout', l);
  }

  function toggle(h: number, l: number, e?: MouseEvent | KeyboardEvent): void {
    if (!picks) return;
    const line = file.hunks[h]?.lines[l];
    if (!selectable(line)) return;
    const k = lineKey(h, l);
    const next = new Set(sel);
    if (e?.shiftKey && anchor) {
      for (const key of rangeKeys(file, anchor, [h, l])) next.add(key);
    } else if (next.has(k)) next.delete(k);
    else next.add(k);
    sel = next;
    anchor = [h, l];
    cursor = [h, l];
  }

  /** The selected lines, else the hunk under the cursor or picked by n/N. */
  function target(): { lines: [number, number][]; what: string } | null {
    if (pairs.length) return { lines: pairs, what: linesLabel('', pairs.length).trim() };
    const h = cursor?.[0] ?? hunkAt;
    if (h < 0 || !file.hunks[h]) return null;
    return { lines: hunkPairs(file, h), what: 'this hunk' };
  }

  async function apply(action: 'stage' | 'unstage' | 'discard', lines: [number, number][], what: string): Promise<void> {
    if (!lines.length) return;
    const run = async (): Promise<void> => {
      const r = await repo.write(
        action === 'stage' ? 'Stage lines' : action === 'unstage' ? 'Unstage lines' : 'Discard lines',
        'lines',
        { path: file.path, from: side, action, key: file.key, lines, context: repo.context, ws: repo.ws },
      );
      if (r) sel = new Set();
    };
    if (action === 'discard') {
      const n = countSelected(file, lines);
      repo.confirm(
        'Discard lines',
        `Discard ${plural(n.added + n.removed, 'changed line')} in ${file.path}? Braid keeps a copy, so you can undo it.`,
        `Discard ${what}`,
        run,
      );
    } else await run();
  }

  function hunkAction(h: number, action: 'stage' | 'unstage' | 'discard'): void {
    void apply(action, hunkPairs(file, h), 'this hunk');
  }

  async function go(h: number): Promise<void> {
    hunkAt = h;
    await tick();
    body?.querySelector<HTMLElement>(`[data-hunk="${h}"]`)?.scrollIntoView({ block: 'start' });
  }

  async function findNext(dir: 1 | -1): Promise<void> {
    if (!hits.length) return;
    findAt = (findAt + dir + hits.length) % hits.length;
    const [h, l] = hits[findAt] as [number, number];
    reach(h, l);
    await tick();
    body?.querySelector<HTMLElement>(`[data-line="${h}:${l}"]`)?.scrollIntoView({ block: 'center' });
  }

  function onWindowKey(e: KeyboardEvent): void {
    if (e.defaultPrevented || typing(e.target) || repo.dialog || repo.menu || e.metaKey || e.ctrlKey || e.altKey) return;
    if (e.key === 'n' || e.key === 'N') {
      e.preventDefault();
      void go(stepHunk(file.hunks.length, hunkAt, e.key === 'n' ? 1 : -1));
    }
  }

  function onBodyKey(e: KeyboardEvent): void {
    if (e.metaKey || e.ctrlKey || e.altKey) return;
    const flat: [number, number][] = [];
    file.hunks.forEach((h, hi) => h.lines.forEach((l, li) => selectable(l) && flat.push([hi, li])));
    const at = cursor ? flat.findIndex(([h, l]) => h === cursor?.[0] && l === cursor?.[1]) : -1;
    if (e.key === 'ArrowDown' || e.key === 'j' || e.key === 'ArrowUp' || e.key === 'k') {
      if (!picks || !flat.length) return;
      e.preventDefault();
      const down = e.key === 'ArrowDown' || e.key === 'j';
      const next = flat[Math.max(0, Math.min(flat.length - 1, at < 0 ? 0 : at + (down ? 1 : -1)))] as [number, number];
      cursor = next;
      hunkAt = next[0];
      if (e.shiftKey) toggle(next[0], next[1], e);
      reach(next[0], next[1]);
      void tick().then(() => body?.querySelector<HTMLElement>(`[data-line="${next[0]}:${next[1]}"]`)?.scrollIntoView({ block: 'nearest' }));
      return;
    }
    if (e.key === ' ' && picks && cursor) {
      e.preventDefault();
      toggle(cursor[0], cursor[1]);
      return;
    }
    const t = target();
    if (!t || !side) return;
    if (!picks) {
      if (e.key !== (side === 'work' ? 's' : 'u') && !(side === 'work' && e.key === 'x')) return;
      e.preventDefault();
      e.stopPropagation();
      repo.say(NEEDS_ALL);
      return;
    }
    if (e.key === 's' && side === 'work') {
      e.preventDefault();
      e.stopPropagation();
      void apply('stage', t.lines, t.what);
    } else if (e.key === 'u' && side === 'index') {
      e.preventDefault();
      e.stopPropagation();
      void apply('unstage', t.lines, t.what);
    } else if (e.key === 'x' && side === 'work') {
      e.preventDefault();
      e.stopPropagation();
      if (file.status === 'A' && !pairs.length && file.hunks.length <= 1) discardFiles([file.path]);
      else void apply('discard', t.lines, t.what);
    } else if (e.key === 'Escape' && sel.size) {
      e.preventDefault();
      e.stopPropagation();
      sel = new Set();
    }
  }

  function lineClass(l: DiffLine): string {
    return l.k === '+' ? 'add' : l.k === '-' ? 'del' : l.k === '\\' ? 'note' : 'ctx';
  }

  const size = (n: number | null): string => (n === null ? '' : ` · ${byteSize(n)}`);

  const mark = (l: DiffLine): string => (l.k === ' ' ? '' : l.k === '\\' ? '' : l.k);

  function spansOf(h: number, i: number, l: DiffLine): Span[] {
    return words[h]?.get(i) ?? [{ text: l.t, changed: false }];
  }

  /** A line as syntax pieces with changed words marked on top. */
  function piecesOf(h: number, i: number, l: DiffLine): Piece[] {
    const t = toks[h]?.[i];
    const spans = spansOf(h, i, l);
    if (!t || (t.length === 1 && !t[0]?.kind)) return spans.map((sp) => ({ text: sp.text, kind: null, changed: sp.changed }));
    return layer(t, spans);
  }

  function moreMenu(at: HTMLElement): void {
    const hunk = cursor?.[0] ?? hunkAt;
    const spot = pickedLines(file, pairs, hunk, oldRev, newRev);
    const line = editorLine(file, pairs, hunk);
    const shaRev = newRev && newRev !== 'WORK' && newRev !== 'INDEX' ? newRev : null;
    const items = [
      { label: line ? `Open in editor at line ${line}` : 'Open in editor', run: () => void openIn('editor', file.path, line) },
      { label: `Show in ${filesName()}`, run: () => void openIn('files', file.path) },
      { label: 'Blame', run: () => showBlame(file.path, shaRev) },
      {
        label: spot ? `History of ${spotText(spot)}` : 'History of these lines',
        disabled: !spot,
        run: () => spot && showLineHistory(spot),
      },
    ];
    if (side || shaRev) {
      items.push({
        label: 'Open in diff tool',
        disabled: false,
        run: () => externalTool('diff', file.path, side ?? 'commit', side ? null : shaRev),
      });
    }
    repo.openMenu(file.path, items, at);
  }

  function lineLabel(l: DiffLine): string {
    if (l.k === '+') return `added line ${l.n}`;
    if (l.k === '-') return `removed line ${l.o}`;
    return '';
  }
</script>

<svelte:window onkeydown={onWindowKey} />

<!-- prettier-ignore -->
{#snippet chars(t: string)}{#if repo.marks}{#each spaceParts(t) as s, k (k)}{#if s.mark}<span class="ws" class:cr={s.mark === 'CR'} data-mark={s.mark}>{s.text}</span>{:else}{s.text}{/if}{/each}{:else}{t}{/if}{/snippet}

<!-- prettier-ignore -->
{#snippet text(h: number, i: number, l: DiffLine)}{#if l.k === '\\'}{l.t}{:else if find.trim()}{#each markMatches(l.t, find.trim()) as m, k (k)}{#if m.hit}<mark>{@render chars(m.text)}</mark>{:else}{@render chars(m.text)}{/if}{/each}{:else}{#each piecesOf(h, i, l) as p, k (k)}{#if p.changed}<em class={p.kind ? `tk-${p.kind}` : undefined}>{@render chars(p.text)}</em>{:else if p.kind}<span class="tk-{p.kind}">{@render chars(p.text)}</span>{:else}{@render chars(p.text)}{/if}{/each}{/if}{#if repo.marks && file.hunks[h] && endsLine(file.hunks[h], i)}<span class="ws end" data-mark="↵"></span>{/if}{/snippet}

{#snippet pick(h: number, i: number, l: DiffLine)}
  {#if picks}
    {#if selectable(l)}
      <input
        class="pick"
        type="checkbox"
        tabindex="-1"
        checked={sel.has(lineKey(h, i))}
        aria-label="Select {lineLabel(l)}"
        onclick={(e) => {
          e.preventDefault();
          toggle(h, i, e);
        }}
      />
    {:else}
      <span class="pick"></span>
    {/if}
  {/if}
{/snippet}

<section class="diff" aria-label={label ?? `Changes in ${file.path}`}>
  <header class="bar">
    <span class="what">
      <span class="status">{statusWord(file.status)}</span>
      <span class="path" title={file.path}>{#if file.orig && file.orig !== file.path}{file.orig} → {/if}{file.path}</span>
      {#if !file.binary && !file.submodule}
        <span class="bd-add">+{counts.added}</span>
        <span class="bd-del">−{counts.removed}</span>
      {/if}
    </span>
    <span class="tools">
      <span class="seg" role="group" aria-label="Layout">
        <button class="bd-btn bd-btn--sm bd-btn--ghost" aria-pressed={repo.diffLayout === 'inline'} onclick={() => setLayout('inline')}>
          Inline
        </button>
        <button class="bd-btn bd-btn--sm bd-btn--ghost" aria-pressed={repo.diffLayout === 'split'} onclick={() => setLayout('split')}>
          Side by side
        </button>
      </span>
      <select aria-label="Whitespace" value={repo.ws} onchange={(e) => (repo.ws = e.currentTarget.value as Whitespace)}>
        <option value="none">Show whitespace changes</option>
        <option value="change">Ignore changes in amount</option>
        <option value="eol">Ignore at line ends</option>
        <option value="all">Ignore all whitespace</option>
      </select>
      <button
        class="bd-btn bd-btn--sm bd-btn--ghost icon"
        aria-label="Mark spaces, tabs and line ends"
        aria-pressed={repo.marks}
        title="Mark spaces (·), tabs (→) and line ends (↵, CR before it for CRLF)"
        onclick={() => repo.setMarks(!repo.marks)}
      >
        <Pilcrow size={16} strokeWidth={1.5} aria-hidden="true" />
      </button>
      <select aria-label="Context lines" value={String(repo.context)} onchange={(e) => (repo.context = Number(e.currentTarget.value))}>
        {#each [0, 1, 3, 5, 10, 25] as n (n)}<option value={String(n)}>{plural(n, 'line')} of context</option>{/each}
      </select>
      <label class="find">
        <span class="sr-only">Find in diff</span>
        <input
          type="search"
          placeholder="Find"
          bind:value={find}
          autocomplete="off"
          spellcheck="false"
          onkeydown={(e) => {
            if (e.key === 'Enter') {
              e.preventDefault();
              void findNext(e.shiftKey ? -1 : 1);
            }
          }}
        />
        {#if find.trim()}<span class="hits" aria-live="polite">{hits.length ? `${findAt + 1} of ${hits.length}` : 'None'}</span>{/if}
      </label>
      <button
        class="bd-btn bd-btn--sm bd-btn--ghost icon"
        aria-label="Previous hunk"
        title="Previous hunk (N)"
        aria-keyshortcuts="Shift+N"
        onclick={() => void go(stepHunk(file.hunks.length, hunkAt, -1))}
      >
        <ChevronUp size={16} strokeWidth={1.5} aria-hidden="true" />
      </button>
      <button
        class="bd-btn bd-btn--sm bd-btn--ghost icon"
        aria-label="Next hunk"
        title="Next hunk (n)"
        aria-keyshortcuts="n"
        onclick={() => void go(stepHunk(file.hunks.length, hunkAt, 1))}
      >
        <ChevronDown size={16} strokeWidth={1.5} aria-hidden="true" />
      </button>
      <button
        class="bd-btn bd-btn--sm bd-btn--ghost icon"
        aria-label="More for {file.path}"
        title="Open in editor, diff tool, blame, line history"
        onclick={(e) => moreMenu(e.currentTarget)}
      >
        <Ellipsis size={16} strokeWidth={1.5} aria-hidden="true" />
      </button>
    </span>
  </header>

  {#if side && pairs.length}
    <div class="selbar" role="toolbar" aria-label="Selected lines">
      <span>{plural(pairs.length, 'line')} selected</span>
      {#if side === 'work'}
        <button class="bd-btn bd-btn--sm bd-btn--primary" onclick={() => void apply('stage', pairs, linesLabel('', pairs.length).trim())}>
          {linesLabel('Stage', pairs.length)}
          <kbd class="bd-kbd">S</kbd>
        </button>
        <button class="bd-btn bd-btn--sm bd-btn--danger" onclick={() => void apply('discard', pairs, linesLabel('', pairs.length).trim())}>
          {linesLabel('Discard', pairs.length)}
          <kbd class="bd-kbd">X</kbd>
        </button>
      {:else}
        <button class="bd-btn bd-btn--sm bd-btn--primary" onclick={() => void apply('unstage', pairs, linesLabel('', pairs.length).trim())}>
          {linesLabel('Unstage', pairs.length)}
          <kbd class="bd-kbd">U</kbd>
        </button>
      {/if}
      <button class="bd-btn bd-btn--sm bd-btn--ghost" onclick={() => (sel = new Set())}>Clear</button>
      <span class="sr-only" aria-live="polite">{picked.added} added and {picked.removed} removed lines selected</span>
    </div>
  {/if}

  {#if file.old_mode && file.new_mode && file.old_mode !== file.new_mode}
    <p class="info">File mode {file.old_mode} → {file.new_mode}</p>
  {/if}

  {#if side && !picks && file.hunks.length}
    <p class="info">
      Whitespace changes are hidden, so lines can’t be staged one by one.
      <button class="bd-btn bd-btn--sm bd-btn--ghost" onclick={() => (repo.ws = 'none')}>Show whitespace changes</button>
    </p>
  {/if}

  {#if endings}
    <p class="info">
      {endings}
      {#if !repo.marks}<button class="bd-btn bd-btn--sm bd-btn--ghost" onclick={() => repo.setMarks(true)}>Mark line ends</button>{/if}
    </p>
  {/if}

  <!-- A scrollable region takes focus so it scrolls and takes its keys. -->
  <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
  <div
    class="body"
    class:split={repo.diffLayout === 'split'}
    class:picks={!!picks}
    bind:this={body}
    bind:clientWidth={view}
    style:--view={view ? `${view}px` : undefined}
    tabindex="0"
    role="region"
    aria-busy={drawn < total}
    aria-label="Diff of {file.path}{picks ? ': arrows move, Space selects a line, S stages, X discards, U unstages' : ''}"
    onkeydown={onBodyKey}
  >
    {#if showImage}
      <div class="images">
        {#if images.error}
          <p class="info">{images.error}</p>
        {:else if images.loading}
          <p class="info">Loading the image…</p>
        {:else}
          <span class="seg" role="group" aria-label="Image comparison">
            {#each [['side', 'Side by side'], ['swipe', 'Swipe'], ['onion', 'Onion skin']] as [id, name] (id)}
              <button
                class="bd-btn bd-btn--sm bd-btn--ghost"
                aria-pressed={imageMode === id}
                onclick={() => (imageMode = id as 'side' | 'swipe' | 'onion')}>{name}</button
              >
            {/each}
          </span>
          {#if imageMode === 'side' || !images.old || !images.new}
            <div class="pair">
              <figure>
                <figcaption>Before{size(file.old_size)}</figcaption>
                {#if images.old}<img src={images.old} alt="{file.orig ?? file.path} before" />{:else}<p class="info">No file</p>{/if}
              </figure>
              <figure>
                <figcaption>After{size(file.new_size)}</figcaption>
                {#if images.new}<img src={images.new} alt="{file.path} after" />{:else}<p class="info">Deleted</p>{/if}
              </figure>
            </div>
          {:else if imageMode === 'swipe'}
            <div class="stack">
              <img src={images.old} alt="{file.path} before" />
              <img src={images.new} alt="{file.path} after" class="top" style:clip-path="inset(0 0 0 {swipe}%)" />
            </div>
            <label class="slider">Before ↔ after <input type="range" min="0" max="100" bind:value={swipe} /></label>
          {:else}
            <div class="stack">
              <img src={images.old} alt="{file.path} before" />
              <img src={images.new} alt="{file.path} after" class="top" style:opacity={onion / 100} />
            </div>
            <label class="slider">Before ↔ after <input type="range" min="0" max="100" bind:value={onion} /></label>
          {/if}
        {/if}
      </div>
    {/if}
    <!-- An SVG is an image and text: its lines follow the picture. -->
    {#if file.submodule}
      <SubmoduleDiff of={file.submodule} path={file.path} />
    {:else if file.binary}
      {#if !showImage || images.error}<p class="info">{binaryWords(file)}</p>{/if}
    {:else if !file.hunks.length}
      <EmptyDiff {file} />
    {:else}
      <div class="hunks">
        {#each file.hunks as hunk, h (h)}
          <div class="hunk" data-hunk={h} class:current={h === hunkAt}>
            <div class="hhead">
              <code>{hunk.header}</code>
              {#if picks}
                {@const what = isCut(hunk) ? 'the lines shown' : 'hunk'}
                {@const name = `${what}${isCut(hunk) ? ' of hunk' : ''} ${hunkName(file, h)}`}
                {#if side === 'work'}
                  <button class="bd-btn bd-btn--sm" aria-label="Stage {name}" onclick={() => hunkAction(h, 'stage')}>Stage {what}</button>
                  <button class="bd-btn bd-btn--sm bd-btn--ghost danger" aria-label="Discard {name}" onclick={() => hunkAction(h, 'discard')}>
                    Discard {what}
                  </button>
                {:else}
                  <button class="bd-btn bd-btn--sm" aria-label="Unstage {name}" onclick={() => hunkAction(h, 'unstage')}>Unstage {what}</button>
                {/if}
              {/if}
            </div>
            {#each blocks[h] ?? [] as b (b.from)}
              {@const here = b.at < drawn}
              {@const room = `${(b.to - b.from) * ROW}px`}
              <div class="block" style:contain-intrinsic-block-size="auto {room}" style:min-height={here ? undefined : room}>
                {#if !here}
                  <!-- Its rows come in a moment. -->
                {:else if split}
                  {#each (split[h] ?? []).slice(b.from, b.to) as row, r (r)}
                    <div class="srow">
                      {#each [row.left, row.right] as s, half (half)}
                        {#if s}
                          {@const isCur = cursor?.[0] === h && cursor?.[1] === s.i}
                          <div
                            class="half {lineClass(s.line)}"
                            class:sel={sel.has(lineKey(h, s.i))}
                            class:cur={isCur}
                            data-line="{h}:{s.i}"
                          >
                            {@render pick(h, s.i, s.line)}
                            <span class="no">{half === 0 ? (s.line.o ?? '') : (s.line.n ?? '')}</span>
                            <span class="mk" aria-hidden="true">{mark(s.line)}</span>
                            <span class="t">{@render text(h, s.i, s.line)}</span>
                          </div>
                        {:else}
                          <div class="half empty"></div>
                        {/if}
                      {/each}
                    </div>
                  {/each}
                {:else}
                  {#each hunk.lines.slice(b.from, b.to) as l, j (j)}
                    {@const i = b.from + j}
                    <div
                      class="line {lineClass(l)}"
                      class:sel={sel.has(lineKey(h, i))}
                      class:cur={cursor?.[0] === h && cursor?.[1] === i}
                      data-line="{h}:{i}"
                    >
                      {@render pick(h, i, l)}
                      <span class="no">{l.o ?? ''}</span>
                      <span class="no">{l.n ?? ''}</span>
                      <span class="mk" aria-hidden="true">{mark(l)}</span>
                      <span class="t">{@render text(h, i, l)}</span>
                    </div>
                  {/each}
                {/if}
              </div>
            {/each}
          </div>
        {/each}
      </div>
    {/if}
    {#if file.truncated}
      <div class="more">
        <p>This diff is long, so only the start is shown.</p>
        {#if onLoadAll}<button class="bd-btn bd-btn--sm" onclick={onLoadAll}>Load the whole diff</button>{/if}
      </div>
    {/if}
  </div>
</section>

<style>
  /* A column, not fixed grid rows: the optional parts above come and go,
     and the main area must take the free space either way. */
  .diff {
    flex: 1;
    display: flex;
    flex-direction: column;
    min-height: 0;
    min-width: 0;
    background: var(--surface-raised);
  }
  .bar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-2);
    padding: var(--space-2) var(--space-3);
    border-bottom: 1px solid var(--line);
  }
  .what {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    min-width: 0;
    font: var(--body-sm);
  }
  .status {
    font: var(--label);
    color: var(--ink-muted);
  }
  .path {
    font: var(--code-sm);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .what .bd-add,
  .what .bd-del {
    font: var(--code-sm);
  }
  .tools {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-1);
  }
  .seg {
    display: inline-flex;
    gap: 2px;
    padding: 2px;
    border-radius: var(--radius-md);
    background: var(--surface-sunken);
  }
  .seg .bd-btn[aria-pressed='true'] {
    background: var(--surface-raised);
    box-shadow: inset 0 0 0 1px var(--line-strong);
  }
  select,
  .find input {
    font: var(--body-sm);
    color: var(--ink);
    background: var(--surface-sunken);
    border: 1px solid var(--line);
    border-radius: var(--radius-md);
    height: 26px;
    padding: 0 var(--space-2);
  }
  .find {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
  }
  .find input {
    width: 120px;
  }
  .hits {
    font: var(--code-sm);
    color: var(--ink-muted);
  }
  .icon {
    width: 26px;
    padding: 0;
    justify-content: center;
  }
  .selbar {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-2) var(--space-3);
    border-bottom: 1px solid var(--line);
    background: var(--accent-soft);
    font: var(--body-sm);
  }
  .info {
    margin: var(--space-3);
    font: var(--body-sm);
    color: var(--ink-muted);
  }
  .body {
    flex: 1;
    overflow: auto;
    min-height: 0;
    font: var(--code-sm);
    outline: none;
    scrollbar-color: var(--line-strong) transparent;
    scrollbar-width: thin;
  }
  .body:focus-visible {
    box-shadow: inset 0 0 0 var(--stroke-strong) var(--accent);
  }
  /* As wide as the longest line, so that every row's colour reaches as far
     as any text; the headers stay in view whichever way it scrolls. */
  .hunks {
    width: max-content;
    min-width: 100%;
  }
  .hunk {
    border-bottom: 1px solid var(--line);
  }
  /* The browser lays out and paints only the blocks near what is in view. */
  .block {
    content-visibility: auto;
  }
  .hhead {
    position: sticky;
    top: 0;
    left: 0;
    z-index: 1;
    box-sizing: border-box;
    width: var(--view, 100%);
    display: flex;
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-1) var(--space-3);
    background: var(--surface-sunken);
    color: var(--ink-muted);
  }
  /* The hunk n and N land on: outlined like any selection. */
  .hunk.current .hhead {
    outline: var(--stroke-strong) solid var(--accent);
    outline-offset: calc(-1 * var(--stroke-strong));
    color: var(--ink);
  }
  .hhead code {
    flex: 1;
    font: var(--code-sm);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .hhead .danger {
    color: var(--crit);
  }
  .line,
  .half {
    display: grid;
    grid-template-columns: 44px 44px 16px minmax(0, 1fr);
    min-height: 20px;
    line-height: 20px;
  }
  /* Two sides next to each other have no room to scroll: lines wrap. */
  .split .hunks {
    width: 100%;
  }
  .half .pick {
    align-self: start;
    height: 20px;
  }
  .half .t {
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .half {
    grid-template-columns: 44px 16px minmax(0, 1fr);
    border-right: 1px solid var(--line);
  }
  /* The checkbox column is only there when lines can be picked. */
  .picks .line {
    grid-template-columns: auto 44px 44px 16px minmax(0, 1fr);
  }
  .picks .half {
    grid-template-columns: auto 44px 16px minmax(0, 1fr);
  }
  .srow {
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
  }
  .no {
    padding: 0 var(--space-2);
    text-align: right;
    color: var(--ink-faint);
    user-select: none;
    font-variant-numeric: tabular-nums;
  }
  .mk {
    text-align: center;
    color: var(--ink-muted);
    user-select: none;
  }
  .t {
    white-space: pre;
    padding-right: var(--space-3);
    tab-size: 4;
  }
  /* Drawn over the whitespace, which stays text: it copies as it is. */
  .ws {
    position: relative;
  }
  .ws::before {
    content: attr(data-mark);
    content: attr(data-mark) / '';
    position: absolute;
    left: 0;
    color: var(--ink-faint);
    pointer-events: none;
  }
  .ws.cr {
    padding-right: 1.2em;
  }
  .add {
    background: color-mix(in srgb, var(--ok) 12%, transparent);
  }
  .add .mk {
    color: var(--ok);
  }
  .del {
    background: color-mix(in srgb, var(--crit) 11%, transparent);
  }
  .del .mk {
    color: var(--crit);
  }
  /* Faint comments keep their contrast on the tinted rows. */
  .add :global(.tk-com),
  .del :global(.tk-com) {
    color: var(--ink-muted);
  }
  .add em {
    font-style: normal;
    background: color-mix(in srgb, var(--ok) 30%, transparent);
    border-radius: 2px;
  }
  .del em {
    font-style: normal;
    background: color-mix(in srgb, var(--crit) 28%, transparent);
    border-radius: 2px;
  }
  .note {
    color: var(--ink-muted);
    font-style: italic;
  }
  .empty {
    background: var(--surface-sunken);
  }
  mark {
    background: color-mix(in srgb, var(--warn) 35%, transparent);
    color: inherit;
    border-radius: 2px;
  }
  /* Selected lines: the ticked box says so; the row takes accent-soft. */
  .sel {
    background: color-mix(in srgb, var(--accent-soft) 70%, transparent);
  }
  .cur {
    outline: 1px dashed var(--accent);
    outline-offset: -1px;
  }
  .pick {
    width: 22px;
    margin: 0 0 0 var(--space-1);
    accent-color: var(--accent);
    align-self: center;
  }
  span.pick {
    display: inline-block;
  }
  .more {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    padding: var(--space-3);
    font: var(--body-sm);
    color: var(--ink-muted);
  }
  .more p {
    margin: 0;
  }
  .images {
    display: grid;
    gap: var(--space-3);
    padding: var(--space-3);
    justify-items: start;
  }
  .pair {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: var(--space-3);
    width: 100%;
  }
  figure {
    margin: 0;
    display: grid;
    gap: var(--space-1);
  }
  figcaption {
    font: var(--label);
    color: var(--ink-muted);
  }
  img {
    max-width: 100%;
    max-height: 420px;
    object-fit: contain;
    background-color: var(--surface-sunken);
    background-image:
      linear-gradient(45deg, var(--line) 25%, transparent 25%),
      linear-gradient(-45deg, var(--line) 25%, transparent 25%),
      linear-gradient(45deg, transparent 75%, var(--line) 75%),
      linear-gradient(-45deg, transparent 75%, var(--line) 75%);
    background-size: 12px 12px;
    background-position: 0 0, 0 6px, 6px -6px, -6px 0;
  }
  .stack {
    position: relative;
    display: inline-grid;
  }
  .stack img {
    grid-area: 1 / 1;
  }
  .slider {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    font: var(--body-sm);
    color: var(--ink-muted);
  }
  .slider input {
    accent-color: var(--accent);
    width: 240px;
  }
  .bd-btn[aria-pressed] {
    font-weight: 500;
  }
  .icon[aria-pressed='true'] {
    background: var(--surface-sunken);
    box-shadow: inset 0 0 0 1px var(--line-strong);
  }
</style>
