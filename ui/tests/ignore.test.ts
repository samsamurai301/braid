import { afterEach, describe, expect, it } from 'vitest';
import type { RepoApi } from '../src/lib/repo/api.ts';
import { ignore } from '../src/lib/repo/actions.ts';
import { invalid } from '../src/lib/repo/dialogs.ts';
import { badPattern, matcher, matchWords, suggestions } from '../src/lib/repo/ignore.svelte.ts';
import { toolbarMore } from '../src/lib/repo/menus.ts';
import { repo } from '../src/lib/repo/store.svelte.ts';

describe('ignoring by a pattern', () => {
  afterEach(() => {
    repo.api = null;
    repo.dialog = null;
    matcher.reset();
  });

  it('starts from the file, its kind and its folder, and stays free to type', () => {
    expect(suggestions('src/logs/a.log')).toEqual([
      { value: '/src/logs/a.log', label: 'This file' },
      { value: '*.log', label: 'Every .log file' },
      { value: '/src/logs/', label: 'The folder src/logs' },
    ]);
    // Characters that mean something in an ignore file mean themselves.
    expect(suggestions('app/[id].tsx')[0]?.value).toBe('/app/\\[id\\].tsx');
    expect(suggestions('.env').map((x) => x.value)).toEqual(['/.env']);

    ignore('src/a.log');
    const d = repo.dialog;
    if (!d) throw new Error('no dialog');
    expect(d.submit({ pattern: 'src/*.log' })).toBe('Ignore src/*.log');
    expect(invalid(d.fields, { pattern: '# note' })).toContain('is a comment');
    expect(badPattern(' ')).toBe('Type a pattern.');
    expect(toolbarMore().some((i) => 'label' in i && i.label === 'Ignore files by a pattern…')).toBe(true);
  });

  it('says what the pattern matches as it’s typed', async () => {
    let done: (() => void)[] = [];
    repo.api = {
      ignoreMatch: (p: string) =>
        new Promise((ok) => done.push(() => ok(p === '*.log' ? { files: ['a.log', 'b.log'], count: 60, tracked: 1 } : { files: [], count: 0, tracked: 0 }))),
    } as unknown as RepoApi;
    const slow = matcher.fetch('*.lo');
    const now = matcher.fetch('*.log');
    done[1]?.();
    await now;
    done[0]?.();
    await slow;
    expect(matcher.text).toBe('It hides 60 new files. 1 file git tracks already matches too, and stays tracked.');
    expect(matcher.files).toBe('a.log\nb.log\nand 58 more');
    expect(matchWords('x', { files: [], count: 0, tracked: 0 })).toEqual({ text: 'It matches no new file now.', tone: 'warn' });
    expect(matchWords('!old/', { files: ['old/d'], count: 1, tracked: 0 })).toEqual({ text: 'It shows 1 new file again.', tone: 'ok' });
    done = [];
    await matcher.fetch('');
    expect([matcher.text, done.length]).toEqual(['', 0]);
  });
});
