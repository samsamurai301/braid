import { afterEach, describe, expect, it, vi } from 'vitest';
import { render } from 'svelte/server';
import ChangesView from '../src/lib/repo/components/ChangesView.svelte';
import { messageGap, NO_DRAFT, parseDraft, pastMessages, startOf, unwritten } from '../src/lib/repo/message.ts';
import { repo } from '../src/lib/repo/store.svelte.ts';
import type { MessageHelp } from '../src/lib/repo/types.ts';

const help = (text: string): MessageHelp => ({ template: { path: '.gitmessage', text, notes: '', problem: null }, recent: [] });

describe('the commit message', () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    repo.close();
    repo.draft = { ...NO_DRAFT };
  });

  it('starts as git’s template, and isn’t one until it’s filled in', () => {
    const h = help('type: \n\nTicket: \n');
    const start = startOf(h);
    expect(start).toEqual({ subject: 'type: ', body: 'Ticket: \n' });
    expect(unwritten(start, h)).toBe(true);
    expect(messageGap(start, h)).toBe('This is the commit template as it came. Fill it in to commit.');
    expect(messageGap({ ...start, subject: 'type: fix' }, h)).toBeNull();
    // A template that leaves the first line for the subject.
    expect(startOf(help('\n\nTicket: '))).toEqual({ subject: '', body: 'Ticket: ' });
    expect(startOf(null)).toEqual({ subject: '', body: '' });
    expect(unwritten({ subject: ' ', body: '' }, h)).toBe(true);
    expect(unwritten({ subject: '', body: 'x' }, null)).toBe(false);
    expect(messageGap({ subject: '', body: 'x' }, null)).toBe('Write a subject first.');
  });

  it('offers what was written here, then the branch’s, each once', () => {
    expect(pastMessages(['mine\n', 'both'], ['both', 'theirs'])).toEqual([
      { label: 'Written in this browser', messages: ['mine', 'both'] },
      { label: 'On this branch', messages: ['theirs'] },
    ]);
    expect(pastMessages([], [])).toEqual([]);
  });

  it('is kept per checkout while the person looks elsewhere', () => {
    const kept = new Map<string, string>();
    vi.stubGlobal('localStorage', { getItem: (k: string) => kept.get(k) ?? null, setItem: (k: string, v: string) => kept.set(k, v) });
    vi.stubGlobal('fetch', () => new Promise(() => {}));
    repo.open('w', 'one', null);
    Object.assign(repo.draft, { subject: 'half a thought', body: '' });
    repo.saveDraft(true);
    repo.open('w', 'two', null);
    expect(repo.draft).toEqual(NO_DRAFT);
    repo.open('w', 'one', null);
    expect(repo.draft.subject).toBe('half a thought');
    expect(render(ChangesView).body).toContain('value="half a thought"');
    repo.saveDraft(false);
    expect(parseDraft(kept.get('braid.draft.w/one/') ?? null)).toEqual(NO_DRAFT);
    expect(parseDraft('{"subject":3,"amend":"x"}')).toEqual(NO_DRAFT);
  });
});
