<script lang="ts">
  // One thing out of many in a dialog: a list that comes from somewhere
  // slow, narrowed by typing. The arrows move through it while the focus
  // stays in the field, and Enter submits the dialog.
  import { failure } from '../api.ts';
  import { matching, type Choices, type Field } from '../dialogs.ts';

  let {
    field,
    value,
    error,
    onpick,
  }: { field: Field & { kind: 'choose' }; value: string; error: string | null; onpick: (value: string) => void } = $props();

  let q = $state('');
  let choices = $state.raw<Choices | null>(null);
  let problem = $state<string | null>(null);
  let list = $state<HTMLElement>();

  const shown = $derived(matching(choices?.options ?? [], q));
  const at = $derived(shown.findIndex((o) => o.value === value));

  $effect(() => {
    let gone = false;
    choices = null;
    problem = null;
    field
      .load()
      .then((c) => {
        if (!gone) choices = c;
      })
      .catch((e: unknown) => {
        if (!gone) problem = failure(e).message;
      });
    return () => {
      gone = true;
    };
  });

  function go(i: number): void {
    const o = shown[Math.max(0, Math.min(shown.length - 1, i))];
    if (!o) return;
    onpick(o.value);
    list?.children[shown.indexOf(o)]?.scrollIntoView({ block: 'nearest' });
  }
</script>

<div class="field">
  <label class="lab" for="ch-{field.id}">{field.label}</label>
  <input
    id="ch-{field.id}"
    type="text"
    role="combobox"
    aria-expanded="true"
    aria-autocomplete="list"
    aria-controls="ch-{field.id}-list"
    aria-activedescendant={at >= 0 ? `ch-${field.id}-${at}` : undefined}
    aria-invalid={error ? 'true' : undefined}
    aria-describedby="ch-{field.id}-note"
    placeholder="Type to narrow the list"
    autocomplete="off"
    spellcheck="false"
    value={q}
    oninput={(e) => {
      q = e.currentTarget.value;
      const now = matching(choices?.options ?? [], q);
      if (!now.some((o) => o.value === value)) onpick(q.trim() ? (now[0]?.value ?? '') : '');
    }}
    onkeydown={(e) => {
      if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp') return;
      e.preventDefault();
      go(at + (e.key === 'ArrowDown' ? 1 : -1));
    }}
  />
  <ul id="ch-{field.id}-list" role="listbox" aria-label={field.label} aria-busy={!choices && !problem} bind:this={list}>
    {#each shown as o, i (o.value)}
      <li id="ch-{field.id}-{i}" role="option" tabindex="-1" aria-selected={o.value === value} onclick={() => onpick(o.value)} onkeydown={() => {}}>
        <span class="name">{o.label}</span>
        {#each o.marks ?? [] as m (m)}<span class="bd-badge">{m}</span>{/each}
        {#if o.about}<span class="about">{o.about}</span>{/if}
      </li>
    {/each}
  </ul>
  {#if error && !problem}
    <p id="ch-{field.id}-note" class="crit">{error}</p>
  {:else}
    <p id="ch-{field.id}-note" class:crit={!!problem} role={problem ? 'alert' : 'status'}>
      {#if problem}{problem}{:else if !choices}{field.loading}{:else if !choices.options.length}{field.none}{:else if !shown.length}Nothing matches “{q}”.{:else}{choices.note ?? ''}{/if}
    </p>
  {/if}
</div>

<style>
  .field {
    display: grid;
    gap: var(--space-1);
    min-width: 0;
  }
  .lab {
    font: var(--label);
    color: var(--ink-muted);
  }
  input {
    font: var(--body-sm);
    color: var(--ink);
    background: var(--surface-sunken);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-md);
    padding: var(--space-2) var(--space-3);
    min-height: 34px;
  }
  input[aria-invalid='true'] {
    border-color: var(--crit);
  }
  ul {
    list-style: none;
    margin: 0;
    padding: var(--space-1);
    height: 220px;
    overflow: auto;
    border: 1px solid var(--line);
    border-radius: var(--radius-md);
  }
  li {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 0 var(--space-2);
    padding: var(--space-1) var(--space-2);
    border-radius: var(--radius-sm);
    font: var(--body-sm);
    cursor: pointer;
  }
  li:hover {
    background: var(--surface-sunken);
  }
  li[aria-selected='true'] {
    background: var(--accent-soft);
    box-shadow: inset 0 0 0 1px var(--accent);
  }
  .name {
    font: var(--code-sm);
    overflow-wrap: anywhere;
  }
  .about {
    flex-basis: 100%;
    color: var(--ink-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  p {
    margin: 0;
    min-height: var(--space-4);
    font: var(--body-sm);
    color: var(--ink-muted);
  }
  p.crit {
    color: var(--crit);
  }
</style>
