<script lang="ts">
  // One tag in full: who made it and when, what it says, whether its
  // signature holds, and the commit it names.
  import { ago } from '../../format.ts';
  import { failure } from '../api.ts';
  import { repo } from '../store.svelte.ts';
  import { dateTime, short, signatureWords } from '../text.ts';
  import type { TagInfo } from '../types.ts';
  import Linked from './Linked.svelte';
  import SidePanel from './SidePanel.svelte';

  let { name }: { name: string } = $props();

  let tag = $state.raw<TagInfo | null>(null);
  let error = $state<string | null>(null);

  $effect(() => {
    const api = repo.api;
    const want = name;
    void repo.version;
    if (!api) return;
    let gone = false;
    api
      .tag(want)
      .then((t) => {
        if (gone) return;
        tag = t;
        error = null;
      })
      .catch((e: unknown) => {
        if (gone) return;
        tag = null;
        error = failure(e).message;
      });
    return () => {
      gone = true;
    };
  });

  const sig = $derived(tag ? signatureWords(tag.signature) : null);
</script>

<SidePanel title="Tag {name}">
  {#if error}
    <p class="msg" role="alert">{error}</p>
  {:else if !tag}
    <p class="msg" role="status">Loading {name}…</p>
  {:else}
    <div class="tag">
      {#if tag.message}<pre><Linked text={tag.message} /></pre>{/if}
      <dl>
        {#if tag.object}
          <dt>Tagger</dt>
          <dd>{tag.tagger ?? 'Unknown'}{#if tag.email}{' '}<span class="faint">&lt;{tag.email}&gt;</span>{/if}</dd>
          {#if tag.time}
            <dt>Tagged</dt>
            <dd>{dateTime(tag.time)} <span class="faint">({ago(tag.time)})</span></dd>
          {/if}
          <dt>Signature</dt>
          <dd>{#if sig}<span class="bd-badge bd-badge--{sig.tone}">{sig.text}</span>{:else}Not signed{/if}</dd>
        {:else}
          <dt>Kind</dt>
          <dd>Lightweight: a name for a commit, with no tagger, date or message of its own.</dd>
        {/if}
        <dt>{tag.kind === 'commit' ? 'Commit' : `Points at a ${tag.kind}`}</dt>
        <dd>
          {#if tag.kind === 'commit'}
            <button class="link" onclick={() => tag && repo.showCommit(tag.sha)}>{short(tag.sha)}</button>
            {tag.subject ?? ''}
          {:else}
            <span class="mono">{short(tag.sha)}</span>
          {/if}
        </dd>
      </dl>
    </div>
  {/if}
</SidePanel>

<style>
  .msg {
    margin: 0;
    padding: var(--space-4);
    font: var(--body-sm);
    color: var(--ink-muted);
  }
  .tag {
    display: flex;
    flex-direction: column;
    gap: var(--space-4);
    padding: var(--space-4);
  }
  pre {
    margin: 0;
    font: var(--body-sm);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  dl {
    display: grid;
    grid-template-columns: max-content minmax(0, 1fr);
    gap: var(--space-2) var(--space-3);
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
  .faint {
    color: var(--ink-muted);
  }
  .mono,
  .link {
    font: var(--code-sm);
  }
  .link {
    padding: 0;
    border: 0;
    background: none;
    color: var(--ink);
    text-decoration: underline;
    text-underline-offset: 2px;
    cursor: pointer;
  }
  .link:focus-visible {
    outline: var(--stroke-strong) solid var(--accent);
    outline-offset: 2px;
  }
</style>
