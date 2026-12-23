<script lang="ts">
  // One commit: its message, people, parents and children, signature and
  // the authorship its sealed note records; then its files and the diff of
  // the one picked.
  import Copy from '@lucide/svelte/icons/copy';
  import MapIcon from '@lucide/svelte/icons/map';
  import { title } from '../../agents.ts';
  import { app } from '../../app.svelte.ts';
  import { ago } from '../../format.ts';
  import { failure } from '../api.ts';
  import { fileMenu } from '../menus.ts';
  import { showOnMap } from '../onmap.ts';
  import { repo, type MenuItem } from '../store.svelte.ts';
  import Linked from './Linked.svelte';
  import { dateTime, plural, refWords, short, signatureWords } from '../text.ts';
  import type { CommitDetail, DiffFile } from '../types.ts';
  import CommitAuthorship from './CommitAuthorship.svelte';
  import DiffPane from './DiffPane.svelte';
  import FileList from './FileList.svelte';

  let { sha }: { sha: string } = $props();

  let detail = $state.raw<CommitDetail | null>(null);
  let error = $state<string | null>(null);
  let path = $state<string | null>(null);
  let parent = $state(1);
  /** The parent the files listed now compare with. */
  let against = $state(1);
  /** The diff last fetched, and the file it was asked for: no file in it
   * means there's nothing to show, not that it's still loading. */
  let shown = $state.raw<{ path: string; file: DiffFile | null } | null>(null);
  let diffError = $state<string | null>(null);
  let full = $state(false);
  let open = $state(true);

  // The commit, again whenever braidd may have changed something.
  $effect(() => {
    const api = repo.api;
    const want = sha;
    const nth = parent;
    void repo.version;
    if (!api) return;
    let gone = false;
    error = null;
    api
      .commit(want, nth)
      .then((d) => {
        if (gone) return;
        if (!d.files.some((f) => f.path === path)) {
          path = d.files[0]?.path ?? null;
          full = false;
        }
        against = nth;
        detail = d;
      })
      .catch((e: unknown) => {
        if (!gone) error = failure(e).message;
      });
    return () => {
      gone = true;
    };
  });

  /** The commit read, and the picked file's old name in it. */
  const have = $derived(detail?.sha ?? null);
  const orig = $derived(detail?.files.find((f) => f.path === path)?.orig);
  /** A diff that failed is tried again with the next refresh. */
  let failed = $state(false);
  const retry = $derived(failed ? repo.version : -1);

  // The picked file's diff. A commit never changes, so the details being
  // read again are no reason to read this again.
  $effect(() => {
    const api = repo.api;
    const p = path;
    const q = { orig, ws: repo.ws, context: repo.context, parent: against, full };
    void retry;
    if (!api || !p || have !== sha) {
      shown = null;
      return;
    }
    let gone = false;
    diffError = null;
    api
      .diff({ from: 'commit', sha, path: p, ...q })
      .then((r) => {
        if (gone) return;
        shown = { path: p, file: r.files.find((f) => f.path === p) ?? r.files[0] ?? null };
        failed = false;
      })
      .catch((e: unknown) => {
        if (gone) return;
        diffError = failure(e).message;
        failed = true;
      });
    return () => {
      gone = true;
    };
  });

  async function copy(text: string): Promise<void> {
    try {
      await navigator.clipboard.writeText(text);
      repo.say('Copied the SHA.');
    } catch {
      repo.say('The browser didn’t allow copying here.');
    }
  }

  function patchMenu(p: string): MenuItem[] {
    const orig = detail?.files.find((f) => f.path === p)?.orig ?? null;
    return fileMenu(p, detail?.sha ?? null, detail ? { from: 'commit', sha: detail.sha, parent: against } : null, orig);
  }

  const sig = $derived(signatureWords(detail?.signature));
</script>

<section class="details" id="commit-details" tabindex="-1" aria-label="Commit {short(sha)}">
  {#if error}
    <p class="msg" role="alert">{error}</p>
  {:else if !detail}
    <p class="msg">Loading {short(sha)}…</p>
  {:else}
    <header class="meta">
      <div class="title">
        <h2><Linked text={detail.subject} /></h2>
        {#if detail.files.length}
          <button
            class="bd-btn bd-btn--sm bd-btn--ghost icon"
            aria-label="Show on the map"
            title="Show this commit on the map"
            onclick={() => detail && void showOnMap({ from: 'commit', sha: detail.sha, parent: against }, `commit ${short(detail.sha)}`, detail.subject)}
          >
            <MapIcon size={16} strokeWidth={1.5} aria-hidden="true" />
          </button>
        {/if}
        <button class="bd-btn bd-btn--sm bd-btn--ghost" aria-expanded={open} onclick={() => (open = !open)}>
          {open ? 'Less' : 'More'}
        </button>
      </div>
      {#if open}
        {#if detail.body.trim()}<pre class="body"><Linked text={detail.body.trim()} /></pre>{/if}
        <dl>
          <dt>Author</dt>
          <dd>{detail.author} <span class="faint">&lt;{detail.email}&gt;</span> · <span title={dateTime(detail.time)}>{ago(detail.time)}</span></dd>
          {#if detail.committer !== detail.author || detail.commit_time !== detail.time}
            <dt>Committer</dt>
            <dd>
              {detail.committer} <span class="faint">&lt;{detail.committer_email}&gt;</span> ·
              <span title={dateTime(detail.commit_time)}>{ago(detail.commit_time)}</span>
            </dd>
          {/if}
          <dt>SHA</dt>
          <dd class="mono">
            {detail.sha}
            <button class="bd-btn bd-btn--sm bd-btn--ghost icon" aria-label="Copy SHA" title="Copy SHA" onclick={() => void copy(detail?.sha ?? '')}>
              <Copy size={16} strokeWidth={1.5} aria-hidden="true" />
            </button>
          </dd>
          {#if detail.parents.length}
            <dt>{detail.parents.length === 1 ? 'Parent' : 'Parents'}</dt>
            <dd class="links">
              {#each detail.parents as p (p)}<button class="link mono" onclick={() => repo.showCommit(p)}>{short(p)}</button>{/each}
            </dd>
          {/if}
          {#if detail.children.length}
            <dt>{detail.children.length === 1 ? 'Child' : 'Children'}</dt>
            <dd class="links">
              {#each detail.children as c (c)}<button class="link mono" onclick={() => repo.showCommit(c)}>{short(c)}</button>{/each}
            </dd>
          {/if}
          {#if detail.refs.length}
            <dt>Refs</dt>
            <dd class="links">
              {#each detail.refs as l (l.kind + l.name)}<span class="ref" title={refWords(l)}>{l.name}</span>{/each}
            </dd>
          {/if}
          {#if sig}
            <dt>Signature</dt>
            <dd><span class="bd-badge bd-badge--{sig.tone}">{sig.text}</span></dd>
          {/if}
          {#if detail.authorship}
            <dt>Written by</dt>
            <dd>
              <CommitAuthorship of={detail.authorship} merge={detail.parents.length > 1} />
              {#if detail.sessions?.length}
                <ul class="wrote" aria-label="Sessions">
                  {#each detail.sessions as s (s.key)}
                    <li>
                      <span class="bd-grade bd-grade--{s.grade.toLowerCase()}" title="Evidence grade {s.grade}">{s.grade}</span>
                      <span>
                        {title(s)}: {plural(s.lines + s.mixed, 'line')}{s.mixed ? `, ${s.mixed} changed by a person first` : ''}
                      </span>
                      {#if s.id}
                        {@const id = s.id}
                        <button class="bd-btn bd-btn--ghost bd-btn--sm" onclick={() => app.openSession(id)}>Open session</button>
                      {:else}
                        <span class="faint">Not on this machine, or too old</span>
                      {/if}
                    </li>
                  {/each}
                </ul>
              {/if}
            </dd>
          {/if}
        </dl>
      {/if}
      {#if detail.parents.length > 1}
        <label class="parent">
          <span>Changes against</span>
          <select value={String(parent)} onchange={(e) => (parent = Number(e.currentTarget.value))}>
            {#each detail.parents as p, i (p)}<option value={String(i + 1)}>parent {i + 1} ({short(p)})</option>{/each}
          </select>
        </label>
      {/if}
    </header>
    <div class="split">
      <FileList
        files={detail.files}
        selected={path}
        label="Files changed in {short(detail.sha)}"
        onselect={(p) => {
          path = p;
          full = false;
        }}
        onmenu={(p, at) => repo.openMenu(p, patchMenu(p), at)}
      />
      {#if detail.files.length}
        <DiffPane
          {shown}
          error={diffError}
          oldRev={detail.parents[against - 1] ?? null}
          newRev={detail.sha}
          onLoadAll={() => (full = true)}
        />
      {:else}
        <p class="msg">{detail.parents.length > 1 ? 'Nothing differs from this parent.' : 'This commit changes no files.'}</p>
      {/if}
    </div>
  {/if}
</section>

<style>
  .details {
    display: grid;
    grid-template-rows: auto minmax(0, 1fr);
    min-height: 0;
    min-width: 0;
    background: var(--surface-raised);
    outline: none;
  }
  .details:focus-visible {
    box-shadow: inset 0 0 0 var(--stroke-strong) var(--accent);
  }
  .meta {
    padding: var(--space-3) var(--space-4);
    border-bottom: 1px solid var(--line);
    display: grid;
    gap: var(--space-2);
    max-height: 40vh;
    overflow: auto;
  }
  .title {
    display: flex;
    align-items: flex-start;
    gap: var(--space-2);
  }
  h2 {
    flex: 1;
    margin: 0;
    font: var(--heading);
  }
  .body {
    margin: 0;
    font: var(--body-sm);
    white-space: pre-wrap;
    color: var(--ink);
  }
  dl {
    display: grid;
    grid-template-columns: max-content minmax(0, 1fr);
    gap: var(--space-1) var(--space-3);
    margin: 0;
    font: var(--body-sm);
  }
  dt {
    color: var(--ink-muted);
  }
  dd {
    margin: 0;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .mono {
    font: var(--code-sm);
  }
  .faint {
    color: var(--ink-muted);
  }
  .links {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-1);
  }
  .link {
    border: 0;
    background: none;
    padding: 0 2px;
    color: var(--ink);
    text-decoration: underline;
    text-decoration-color: var(--line-strong);
    cursor: pointer;
  }
  .link:hover {
    text-decoration-color: var(--ink);
  }
  .ref {
    font: var(--code-sm);
    padding: 0 var(--space-1);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-sm);
  }
  .wrote {
    list-style: none;
    margin: var(--space-1) 0 0;
    padding: 0;
    display: grid;
    gap: var(--space-1);
  }
  .wrote li {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }
  .icon {
    width: 24px;
    height: 22px;
    padding: 0;
    justify-content: center;
    vertical-align: middle;
  }
  .parent {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    font: var(--body-sm);
    color: var(--ink-muted);
  }
  select {
    font: var(--body-sm);
    color: var(--ink);
    background: var(--surface-sunken);
    border: 1px solid var(--line);
    border-radius: var(--radius-md);
    height: 26px;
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
