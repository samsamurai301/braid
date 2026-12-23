<script lang="ts">
  // Local changes: conflicts first, then unstaged and staged files (stage
  // and unstage by key, button, double click or drag), the diff of the
  // file picked with line and hunk staging, and the commit box.
  import Sparkles from '@lucide/svelte/icons/sparkles';
  import { tick, untrack } from 'svelte';
  import { discard, push, stashPush } from '../actions.ts';
  import { failure, newActivity } from '../api.ts';
  import { aiMessage, cancelAi, installedAgents } from '../extras.ts';
  import { sameDiff } from '../diff.ts';
  import { listMove } from '../keys.ts';
  import { joinMessage, messageGap, pastMessages, recentMessages, rememberMessage, splitMessage, startOf, unwritten } from '../message.ts';
  import { changeMenu, changesMenu } from '../menus.ts';
  import { menuFor, pick, type Keys } from '../picks.ts';
  import { repo } from '../store.svelte.ts';
  import {
    conflicted,
    plural,
    renamedFrom,
    splitPath,
    staged,
    statusLetter,
    statusWord,
    unstaged,
  } from '../text.ts';
  import type { DiffFile, FileStatus, MessageHelp } from '../types.ts';
  import DiffPane from './DiffPane.svelte';

  type Side = 'work' | 'index';

  let picks = $state<{ work: Set<string>; index: Set<string> }>({ work: new Set(), index: new Set() });
  let anchor = $state<{ work: string | null; index: string | null }>({ work: null, index: null });
  const draft = $derived(repo.draft);
  let help = $state.raw<MessageHelp | null>(null);
  let signoff = $state(false);
  let sign = $state<'config' | 'yes' | 'no'>('config');
  let noVerify = $state(false);
  let committing = $state(false);
  /** The diff last fetched and what it was asked for. No file in it means
   * nothing to show (only whitespace changed), not that it's loading. */
  let shown = $state.raw<{ path: string; from: Side; file: DiffFile | null } | null>(null);
  let diffError = $state<string | null>(null);
  let full = $state(false);
  let dragFrom = $state<Side | null>(null);
  /** An agent writing the message now: which, and as which activity. */
  let writing = $state<{ name: string; activity: string } | null>(null);

  const work = $derived(unstaged(repo.files));
  const index = $derived(staged(repo.files));
  const conflicts = $derived(conflicted(repo.files));
  const recent = $derived(pastMessages(repo.api ? recentMessages(repo.api.repo) : [], help?.recent ?? []));
  const head = $derived(repo.state?.head);
  const up = $derived(repo.state?.upstream ?? null);
  const pushed = $derived(draft.amend && !!up && up.ahead === 0 && !up.gone);
  const gap = $derived(messageGap(draft, help));
  const canCommit = $derived(!gap && (index.length > 0 || draft.amend) && !repo.state?.counts.conflicted);

  const sideOf = (f: FileStatus, side: Side): FileStatus['work'] => (side === 'work' ? (f.index === '?' ? '?' : f.work) : f.index);
  const listOf = (side: Side): FileStatus[] => (side === 'work' ? work : index);

  // Pick the first file when nothing is picked, or the pick went away.
  $effect(() => {
    const c = repo.change;
    const inList = c && listOf(c.from).some((f) => f.path === c.path);
    if (inList) return;
    const first = work[0] ? { path: work[0].path, from: 'work' as const } : index[0] ? { path: index[0].path, from: 'index' as const } : null;
    if (c && !inList) {
      // Staged or unstaged whole: follow it to the other list.
      const other: Side = c.from === 'work' ? 'index' : 'work';
      if (listOf(other).some((f) => f.path === c.path)) {
        repo.change = { path: c.path, from: other };
        return;
      }
    }
    repo.change = first;
  });

  $effect(() => {
    const api = repo.api;
    const c = repo.change;
    const q = { ws: repo.ws, context: repo.context, full };
    void repo.version;
    if (!api || !c) {
      shown = null;
      return;
    }
    let gone = false;
    diffError = null;
    api
      .diff({ from: c.from, path: c.path, orig: untrack(() => renamedFrom(repo.files, c.path, c.from)), ...q })
      .then((d) => {
        if (gone) return;
        const file = d.files.find((f) => f.path === c.path) ?? d.files[0] ?? null;
        // Read again with nothing new in it: a long one isn't drawn again.
        if (file && shown?.file && shown.path === c.path && shown.from === c.from && sameDiff(shown.file, file)) return;
        shown = { path: c.path, from: c.from, file };
      })
      .catch((e: unknown) => {
        if (!gone) diffError = failure(e).message;
      });
    return () => {
      gone = true;
    };
  });

  // The template and past messages; an empty box starts as the template.
  $effect(() => {
    const api = repo.api;
    void repo.version;
    if (!api) return;
    let gone = false;
    api.message().then(
      (h) => {
        if (gone) return;
        untrack(() => {
          // Only on the way in, or when the template itself changed: a box
          // the person emptied stays empty.
          const changed = help !== null && help.template?.text !== h.template?.text;
          if (!draft.amend && (changed || help === null) && unwritten(draft, help ?? h)) Object.assign(repo.draft, startOf(h));
          help = h;
        });
      },
      () => {
        // Without them the box still works.
      },
    );
    return () => {
      gone = true;
    };
  });

  // What is written stays while the person looks elsewhere.
  $effect(() => {
    repo.saveDraft(draft.amend || !unwritten(draft, help));
  });

  /** Amending starts from the last commit's message; changing one's mind
   * takes it out again, unless it was edited. */
  let amended: { subject: string; body: string } | null = null;
  async function setAmend(on: boolean): Promise<void> {
    draft.amend = on;
    if (!on) {
      if (amended && draft.subject === amended.subject && draft.body === amended.body) Object.assign(repo.draft, startOf(help));
      amended = null;
      return;
    }
    const api = repo.api;
    if (!api || !head?.sha || !unwritten(draft, help)) return;
    try {
      const d = await api.commit(head.sha);
      if (repo.api !== api || !draft.amend || !unwritten(draft, help)) return;
      amended = { subject: d.subject, body: d.body.trim() };
      Object.assign(repo.draft, amended);
    } catch (e) {
      repo.problem = failure(e);
    }
  }

  function select(side: Side, path: string, e?: Keys): void {
    const next = pick(listOf(side).map((f) => f.path), picks[side], anchor[side], path, e);
    anchor = { ...anchor, [side]: next.anchor };
    picks = { work: new Set(), index: new Set(), [side]: next.set };
    full = false;
    repo.change = { path, from: side };
  }

  /** The files an action applies to: the picked ones, else the current. */
  function chosen(side: Side): string[] {
    const set = listOf(side).filter((f) => picks[side].has(f.path));
    if (set.length) return set.map((f) => f.path);
    return repo.change?.from === side ? [repo.change.path] : [];
  }
  /** What is picked when that is more than one file. */
  const several = $derived.by((): string[] => {
    const c = [...chosen('work'), ...chosen('index')];
    return c.length > 1 ? c : [];
  });

  /** The menu of a file, or of every picked file when it is one of them. */
  function openMenu(side: Side, f: FileStatus, at: HTMLElement | { x: number; y: number }): void {
    const paths = menuFor(listOf(side).map((x) => x.path), picks[side], f.path);
    if (!picks[side].has(f.path)) select(side, f.path);
    if (paths.length > 1) repo.openMenu(plural(paths.length, 'file'), changesMenu(listOf(side).filter((x) => paths.includes(x.path)), side), at);
    else repo.openMenu(f.path, changeMenu(f.path, side, f.index === '?', f.orig), at);
  }

  async function stage(paths: string[]): Promise<void> {
    if (!paths.length) return;
    await repo.write(paths.length === 1 ? 'Stage' : `Stage ${paths.length} files`, 'stage', { paths });
    picks = { ...picks, work: new Set() };
  }

  async function unstage(paths: string[]): Promise<void> {
    if (!paths.length) return;
    await repo.write(paths.length === 1 ? 'Unstage' : `Unstage ${paths.length} files`, 'unstage', { paths });
    picks = { ...picks, index: new Set() };
  }

  function listKey(side: Side, e: KeyboardEvent): void {
    const list = listOf(side);
    const at = list.findIndex((f) => f.path === repo.change?.path && repo.change?.from === side);
    const next = listMove(e.key, at, list.length);
    if (next !== null && !e.metaKey && !e.ctrlKey && !e.altKey) {
      e.preventDefault();
      const f = list[next];
      if (f) {
        select(side, f.path, { shiftKey: e.shiftKey });
        document.getElementById(`ch-${side}-${CSS.escape(f.path)}`)?.scrollIntoView({ block: 'nearest' });
      }
      return;
    }
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'a' && list.length) {
      e.preventDefault();
      picks = { work: new Set(), index: new Set(), [side]: new Set(list.map((f) => f.path)) };
      if (repo.change?.from !== side && list[0]) repo.change = { path: list[0].path, from: side };
      return;
    }
    if (e.metaKey || e.ctrlKey || e.altKey) return;
    if ((e.key === 's' || e.key === 'Enter' || e.key === ' ') && side === 'work') {
      e.preventDefault();
      e.stopPropagation();
      void stage(chosen('work'));
    } else if ((e.key === 'u' || e.key === 'Enter' || e.key === ' ') && side === 'index') {
      e.preventDefault();
      e.stopPropagation();
      void unstage(chosen('index'));
    } else if (e.key === 'x' && side === 'work') {
      e.preventDefault();
      e.stopPropagation();
      discard(chosen('work'));
    } else if (e.key === 'ContextMenu' || (e.key === 'F10' && e.shiftKey)) {
      e.preventDefault();
      const c = repo.change;
      if (!c || c.from !== side) return;
      const f = list.find((x) => x.path === c.path);
      const el = document.getElementById(`ch-${side}-${CSS.escape(c.path)}`);
      if (f && el) openMenu(side, f, el);
    }
  }

  async function commit(andPush: boolean): Promise<void> {
    if (committing) return;
    committing = true;
    const api = repo.api;
    try {
      // Asked for right after "Stage": what it stages is on its way.
      if (!canCommit) await repo.idle();
      if (!canCommit || repo.api !== api) return;
      const message = joinMessage(draft.subject, draft.body);
      const r = await repo.write(
        draft.amend ? 'Amend' : 'Commit',
        'commit',
        {
          message,
          amend: draft.amend,
          signoff,
          sign: sign === 'config' ? null : sign === 'yes',
          no_verify: noVerify,
        },
        draft.amend ? 'Amended the last commit.' : `Committed ${plural(index.length, 'file')}.`,
      );
      if (!r) return;
      if (repo.api) rememberMessage(repo.api.repo, message);
      amended = null;
      Object.assign(repo.draft, startOf(help), { amend: false });
      if (andPush) {
        const u = repo.state?.upstream;
        const branch = repo.state?.head.branch;
        const remote = u ? (repo.refs?.remotes.find((x) => u.name.startsWith(`${x.name}/`))?.name ?? null) : null;
        if (u && branch && remote) {
          await repo.write(
            'Push',
            'push',
            { remote, branch, to: u.name.slice(remote.length + 1), force: 'no', tags: false, set_upstream: false },
            `Pushed to ${u.name}.`,
          );
        } else push();
      }
    } finally {
      committing = false;
    }
  }

  function messageKey(e: KeyboardEvent): void {
    if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      void commit(e.shiftKey);
    }
  }

  const agents = $derived(installedAgents());

  /** Asks the person's agent for a message; it lands in the fields for
   * editing and is never committed by itself. */
  async function writeWith(id: 'claude' | 'codex', name: string): Promise<void> {
    if (writing) return;
    if (!index.length && !draft.amend) {
      repo.say('Stage the changes first: the agent writes the message from the staged diff.');
      return;
    }
    const go = async (): Promise<void> => {
      const activity = newActivity();
      writing = { name, activity };
      try {
        const m = await aiMessage(id, draft.amend, activity);
        if (m) {
          Object.assign(repo.draft, splitMessage(m));
          repo.say(`${name} wrote a message. Read it and edit it before you commit.`);
          await tick();
          document.getElementById('commit-subject')?.focus();
        }
      } finally {
        writing = null;
      }
    };
    if (!unwritten(draft, help)) {
      repo.confirm('Replace the message', `Replace what you’ve written with ${name}’s message?`, 'Replace it', go, false);
    } else await go();
  }

  function agentMenu(at: HTMLElement): void {
    repo.openMenu(
      'Write the message with',
      agents.map((a) => ({ label: `Write with ${a.name}`, run: () => void writeWith(a.id, a.name) })),
      at,
    );
  }

  function useRecent(m: string): void {
    Object.assign(repo.draft, splitMessage(m));
    void tick().then(() => document.getElementById('commit-subject')?.focus());
  }

  function drop(to: Side): void {
    const from = dragFrom;
    dragFrom = null;
    if (!from || from === to) return;
    if (to === 'index') void stage(chosen('work'));
    else void unstage(chosen('index'));
  }
</script>

{#snippet list(side: Side, files: FileStatus[])}
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
  <ul
    role="listbox"
    aria-label={side === 'work' ? 'Unstaged files' : 'Staged files'}
    aria-multiselectable="true"
    tabindex="0"
    class:over={dragFrom && dragFrom !== side}
    aria-activedescendant={repo.change?.from === side ? `ch-${side}-${repo.change.path}` : undefined}
    onkeydown={(e) => listKey(side, e)}
    ondragover={(e) => {
      if (dragFrom && dragFrom !== side) e.preventDefault();
    }}
    ondrop={(e) => {
      e.preventDefault();
      drop(side);
    }}
  >
    {#each files as f (f.path)}
      {@const code = sideOf(f, side)}
      {@const sp = splitPath(f.path)}
      {@const cur = repo.change?.from === side && repo.change.path === f.path}
      <li
        id="ch-{side}-{f.path}"
        role="option"
        tabindex="-1"
        aria-selected={picks[side].has(f.path) || cur}
        aria-label="{statusWord(code)}: {f.path}"
        class:cur
        class:picked={picks[side].has(f.path)}
        draggable="true"
        ondragstart={(e) => {
          if (!picks[side].has(f.path)) select(side, f.path);
          dragFrom = side;
          e.dataTransfer?.setData('text/plain', f.path);
        }}
        ondragend={() => (dragFrom = null)}
        onclick={(e) => select(side, f.path, e)}
        ondblclick={() => (side === 'work' ? void stage([f.path]) : void unstage([f.path]))}
        oncontextmenu={(e) => {
          e.preventDefault();
          openMenu(side, f, { x: e.clientX, y: e.clientY });
        }}
        onkeydown={() => {}}
      >
        <span class="st st-{statusLetter(code)}" aria-hidden="true">{statusLetter(code)}</span>
        <span class="name" title={f.orig ? `${f.orig} → ${f.path}` : f.path}><span class="dir">{sp.dir}</span>{sp.name}</span>
        <button
          class="act bd-btn bd-btn--sm bd-btn--ghost"
          tabindex="-1"
          aria-label="{side === 'work' ? 'Stage' : 'Unstage'} {f.path}"
          onclick={(e) => {
            e.stopPropagation();
            if (side === 'work') void stage([f.path]);
            else void unstage([f.path]);
          }}>{side === 'work' ? 'Stage' : 'Unstage'}</button
        >
      </li>
    {:else}
      <li class="none" role="presentation">{side === 'work' ? 'Nothing unstaged.' : 'Nothing staged yet.'}</li>
    {/each}
  </ul>
{/snippet}

<section class="changes" aria-label="Local changes">
  <div class="left">
    {#if conflicts.length}
      <div class="block conflicts">
        <h3>Conflicts <span class="n">{conflicts.length}</span></h3>
        <ul class="plain">
          {#each conflicts as f (f.path)}
            <li>
              <span class="st st-U" aria-hidden="true">U</span>
              <span class="name">{f.path}</span>
              <button
                class="bd-btn bd-btn--sm"
                onclick={() => {
                  repo.path = f.path;
                  repo.mode = 'conflict';
                }}>Resolve</button
              >
            </li>
          {/each}
        </ul>
      </div>
    {/if}
    <div class="block">
      <h3>
        Unstaged <span class="n">{work.length}</span>
        <span class="grow"></span>
        {#if work.length}
          <button class="bd-btn bd-btn--sm bd-btn--ghost" onclick={() => stashPush(several.length ? several : undefined)}>
            {several.length ? `Stash ${plural(several.length, 'file')}…` : 'Stash all…'}
          </button>
          <button class="bd-btn bd-btn--sm" onclick={() => void repo.write('Stage all', 'stage', { paths: [], all: true })}>
            Stage all
          </button>
        {/if}
      </h3>
      {@render list('work', work)}
    </div>
    <div class="block">
      <h3>
        Staged <span class="n">{index.length}</span>
        <span class="grow"></span>
        {#if index.length}
          <button class="bd-btn bd-btn--sm" onclick={() => void repo.write('Unstage all', 'unstage', { paths: [], all: true })}>
            Unstage all
          </button>
        {/if}
      </h3>
      {@render list('index', index)}
    </div>

    <form
      class="commit"
      aria-label="Commit"
      onsubmit={(e) => {
        e.preventDefault();
        void commit(false);
      }}
    >
      {#if head?.detached}
        <p class="warn" role="note">You’re not on a branch: this commit won’t be on any branch until you create one.</p>
      {/if}
      {#if pushed}
        <p class="warn" role="note">The last commit is on {up?.name} already. Amending rewrites it, so you’d need to force push.</p>
      {/if}
      <label class="subject">
        <span class="sr-only">Subject</span>
        <input
          id="commit-subject"
          type="text"
          placeholder={draft.amend ? 'Subject of the amended commit' : 'Subject: what this commit does'}
          bind:value={draft.subject}
          onkeydown={messageKey}
          spellcheck="true"
          autocomplete="off"
          aria-keyshortcuts="Meta+Enter Control+Enter"
          aria-describedby="subject-count"
        />
        <span id="subject-count" class="count" class:long={draft.subject.length > 72}>
          {draft.subject.length}<span class="sr-only"> characters{draft.subject.length > 72 ? ', long subjects are cut off in many tools' : ''}</span>
        </span>
      </label>
      <label>
        <span class="sr-only">Description</span>
        <textarea rows="3" placeholder="Description (optional)" bind:value={draft.body} onkeydown={messageKey} spellcheck="true"></textarea>
      </label>
      {#if help?.template?.problem}
        <p class="hint">The commit template {help.template.path} can’t be read: {help.template.problem}.</p>
      {:else if help?.template?.notes}
        <details class="notes">
          <summary>Notes in the commit template</summary>
          <p>{help.template.notes}</p>
        </details>
      {/if}
      <div class="opts">
        <label><input type="checkbox" checked={draft.amend} onchange={(e) => void setAmend(e.currentTarget.checked)} /> Amend last commit</label>
        <label><input type="checkbox" bind:checked={signoff} /> Sign off</label>
        <label><input type="checkbox" bind:checked={noVerify} /> Skip hooks</label>
        <label class="sel">
          <span class="sr-only">Signing</span>
          <select bind:value={sign}>
            <option value="config">Sign as configured</option>
            <option value="yes">Sign this commit</option>
            <option value="no">Don’t sign</option>
          </select>
        </label>
        {#if writing}
          <span class="ai" role="status">Writing with {writing.name}…</span>
          <button type="button" class="bd-btn bd-btn--sm bd-btn--ghost" onclick={() => writing && void cancelAi(writing.activity)}>Cancel</button>
        {:else if agents.length === 1}
          {@const a = agents[0]}
          {#if a}
            <button
              type="button"
              class="bd-btn bd-btn--sm bd-btn--ghost"
              title="Runs {a.name} on your machine with your own account; you edit the result."
              onclick={() => void writeWith(a.id, a.name)}
            >
              <Sparkles size={16} strokeWidth={1.5} aria-hidden="true" />
              Write with {a.name}
            </button>
          {/if}
        {:else if agents.length > 1}
          <button
            type="button"
            class="bd-btn bd-btn--sm bd-btn--ghost"
            aria-haspopup="menu"
            title="Runs your agent on your machine with your own account; you edit the result."
            onclick={(e) => agentMenu(e.currentTarget)}
          >
            <Sparkles size={16} strokeWidth={1.5} aria-hidden="true" />
            Write with…
          </button>
        {/if}
        {#if recent.length}
          <label class="sel">
            <span class="sr-only">Recent messages</span>
            <select
              value=""
              onchange={(e) => {
                if (e.currentTarget.value) useRecent(e.currentTarget.value);
                e.currentTarget.value = '';
              }}
            >
              <option value="">Recent messages</option>
              {#each recent as g (g.label)}
                <optgroup label={g.label}>
                  {#each g.messages as m (m)}<option value={m}>{m.split('\n')[0]}</option>{/each}
                </optgroup>
              {/each}
            </select>
          </label>
        {/if}
      </div>
      <div class="buttons">
        <button type="submit" class="bd-btn bd-btn--primary" aria-disabled={canCommit && !committing ? undefined : 'true'}>
          {committing ? 'Committing…' : draft.amend ? 'Amend last commit' : `Commit ${plural(index.length, 'file')}`}
          <kbd class="bd-kbd">⌘↵</kbd>
        </button>
        <button type="button" class="bd-btn" aria-disabled={canCommit && !committing ? undefined : 'true'} onclick={() => void commit(true)}>
          Commit and push
        </button>
      </div>
      {#if !index.length && !draft.amend && !gap}
        <p class="hint">Stage the changes to commit first.</p>
      {:else if index.length && gap && !unwritten(draft, null)}
        <p class="hint">{gap}</p>
      {/if}
    </form>
  </div>

  <div class="right">
    {#if repo.change}
      <DiffPane
        {shown}
        error={diffError}
        side={shown?.from}
        oldRev={shown?.from === 'work' ? 'INDEX' : (repo.state?.head.sha ?? null)}
        newRev={shown?.from === 'work' ? 'WORK' : 'INDEX'}
        onLoadAll={() => (full = true)}
      />
    {:else if !repo.files.length}
      <div class="clean">
        <p class="big">Nothing to commit.</p>
        <p class="msg">The working tree matches {head?.branch ?? 'HEAD'}.</p>
      </div>
    {:else}
      <p class="msg">Pick a file to see its changes.</p>
    {/if}
  </div>
</section>

<style>
  .changes {
    display: grid;
    grid-template-columns: minmax(260px, 380px) minmax(0, 1fr);
    min-height: 0;
    min-width: 0;
  }
  .left {
    display: flex;
    flex-direction: column;
    min-height: 0;
    border-right: 1px solid var(--line);
    background: var(--surface-raised);
  }
  .block {
    display: flex;
    flex-direction: column;
    min-height: 0;
    flex: 1 1 0;
    border-bottom: 1px solid var(--line);
  }
  .conflicts {
    flex: 0 0 auto;
    max-height: 30%;
  }
  h3 {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    margin: 0;
    padding: var(--space-2) var(--space-3);
    font: var(--label);
    color: var(--ink-muted);
    text-transform: none;
  }
  .grow {
    flex: 1;
  }
  .n {
    font: var(--code-sm);
    color: var(--ink-faint);
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0 0 var(--space-1);
    overflow: auto;
    flex: 1;
    min-height: 40px;
    outline: none;
    scrollbar-color: var(--line-strong) transparent;
    scrollbar-width: thin;
  }
  ul.over {
    box-shadow: inset 0 0 0 var(--stroke-strong) var(--accent);
  }
  ul:focus-visible li.cur {
    box-shadow: inset 0 0 0 var(--stroke-strong) var(--accent);
  }
  li {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    min-height: 28px;
    padding: 0 var(--space-2) 0 var(--space-3);
    font: var(--body-sm);
  }
  li[role='option']:hover {
    background: var(--surface-sunken);
  }
  li.picked,
  li.cur {
    background: var(--accent-soft);
  }
  .plain li {
    min-height: 32px;
  }
  .st {
    flex: none;
    width: 14px;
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
  }
  .dir {
    color: var(--ink-muted);
  }
  .act {
    visibility: hidden;
  }
  li:hover .act,
  li.cur .act {
    visibility: visible;
  }
  .none {
    color: var(--ink-muted);
    padding: var(--space-2) var(--space-3);
  }
  .commit {
    flex: none;
    display: grid;
    gap: var(--space-2);
    padding: var(--space-3);
    background: var(--surface);
  }
  .subject {
    position: relative;
    display: block;
  }
  input[type='text'],
  textarea,
  select {
    width: 100%;
    font: var(--body-sm);
    color: var(--ink);
    background: var(--surface-raised);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-md);
    padding: var(--space-2) var(--space-3);
  }
  input[type='text'] {
    padding-right: 44px;
    font-weight: 600;
  }
  textarea {
    resize: vertical;
    min-height: 56px;
    display: block;
  }
  select {
    padding: 0 var(--space-2);
    height: 26px;
    width: auto;
    max-width: 180px;
  }
  .count {
    position: absolute;
    right: var(--space-3);
    top: 50%;
    transform: translateY(-50%);
    font: var(--code-sm);
    color: var(--ink-faint);
  }
  .count.long {
    color: var(--warn);
  }
  .opts {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-1) var(--space-3);
    font: var(--body-sm);
  }
  .ai {
    display: inline-flex;
    align-items: center;
    color: var(--ink-muted);
  }
  .opts label {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
  }
  .opts input {
    accent-color: var(--accent);
  }
  .buttons {
    display: flex;
    gap: var(--space-2);
  }
  .buttons [aria-disabled='true'] {
    opacity: 0.55;
    cursor: default;
  }
  .warn {
    margin: 0;
    font: var(--body-sm);
    color: var(--warn);
  }
  .notes {
    font: var(--body-sm);
    color: var(--ink-muted);
  }
  .notes p {
    margin: var(--space-1) 0 0;
    max-height: 120px;
    overflow: auto;
    white-space: pre-wrap;
  }
  .hint {
    margin: 0;
    font: var(--body-sm);
    color: var(--ink-muted);
  }
  .right {
    display: grid;
    min-height: 0;
    min-width: 0;
    background: var(--surface-raised);
  }
  .msg {
    margin: var(--space-4);
    font: var(--body-sm);
    color: var(--ink-muted);
  }
  .clean {
    align-self: center;
    justify-self: center;
    text-align: center;
  }
  .big {
    margin: 0;
    font: var(--title);
  }
</style>
