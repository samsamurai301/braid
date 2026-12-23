// What the Repository view's components draw, rendered to HTML.
import { render } from 'svelte/server';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { app } from '../src/lib/app.svelte.ts';
import { svgUrl } from '../src/lib/repo/api.ts';
import DiffPane from '../src/lib/repo/components/DiffPane.svelte';
import RepoView from '../src/lib/repo/RepoView.svelte';
import { repo } from '../src/lib/repo/store.svelte.ts';
import { Tabs } from '../src/lib/repo/tabs.svelte.ts';
import { tabInfo } from '../src/lib/repo/text.ts';
import ActivityPanel from '../src/lib/repo/components/ActivityPanel.svelte';
import type { Activity, DiffFile, DiffLine, RepoBrief, SubmoduleMove } from '../src/lib/repo/types.ts';

const line = (k: DiffLine['k'], t: string, o: number | null, n: number | null): DiffLine => ({ k, t, o, n });

function file(over: Partial<DiffFile> = {}): DiffFile {
  return {
    path: 'src/a.ts', orig: null, status: 'M', binary: false, image: false, old_mode: '100644', new_mode: '100644', old_size: null, new_size: null, submodule: null,
    hunks: [], truncated: false, key: 'k', ...over,
  };
}

const oneLine = file({
  hunks: [{ header: '@@ -1 +1 @@', old_start: 1, old_lines: 1, new_start: 1, new_lines: 1, lines: [line('-', 'a', 1, null), line('+', 'b', null, 1)] }],
});

afterEach(() => {
  repo.ws = 'none';
  repo.marks = false;
});

/** The text a person reads, tags and Svelte's markers left out. */
const text = (html: string): string => html.replace(/<style[\s\S]*?<\/style>/g, '').replace(/<[^>]*>/g, ' ').replace(/\s+/g, ' ').trim();

describe('a file’s diff', () => {
  const pane = (shown: { file: DiffFile | null } | null): string => text(render(DiffPane, { props: { shown } }).body);

  it('says it is loading only until braidd answers', () => {
    expect(pane(null)).toBe('Loading the diff…');
    expect(pane({ file: oneLine })).toContain('@@ -1 +1 @@');
  });

  it('says only whitespace changed, and offers to show it', () => {
    repo.ws = 'all';
    // git leaves the file out altogether, or lists it without hunks.
    expect(pane({ file: null })).toBe('Only whitespace changed, and it’s ignored here. Show whitespace changes');
    expect(pane({ file: file() })).toContain('Only whitespace changed, and it’s ignored here. Show whitespace changes');
  });

  it('offers to stage lines only when no change is hidden', () => {
    const out = (): string => render(DiffPane, { props: { shown: { file: oneLine }, side: 'work' } }).body;
    expect(out()).toContain('Select added line 1');
    expect(text(out())).toContain('Stage hunk');
    repo.ws = 'all';
    expect(out()).not.toContain('Select added line 1');
    expect(text(out())).not.toContain('Stage hunk');
    expect(text(out())).toContain('Whitespace changes are hidden, so lines can’t be staged one by one. Show whitespace changes');
  });

  it('gives every hunk’s buttons a name of their own', () => {
    const two = file({
      hunks: [
        { header: '@@ -1 +1 @@', old_start: 1, old_lines: 1, new_start: 1, new_lines: 1, lines: [line('-', 'a', 1, null), line('+', 'b', null, 1)] },
        { header: '@@ -9,2 +9 @@', old_start: 9, old_lines: 3, new_start: 9, new_lines: 1, lines: [line(' ', 'x', 9, 9), line('-', 'y', 10, null), line('-', 'z', 11, null)] },
      ],
    });
    const names = (side: 'work' | 'index'): string[] =>
      [...render(DiffPane, { props: { shown: { file: two }, side } }).body.matchAll(/aria-label="([^"]*hunk \d[^"]*)"/g)].map((m) => m[1] as string);
    expect(names('work')).toEqual([
      'Stage hunk 1 of 2, line 1',
      'Discard hunk 1 of 2, line 1',
      'Stage hunk 2 of 2, removed lines 10–11',
      'Discard hunk 2 of 2, removed lines 10–11',
    ]);
    expect(names('index')).toEqual(['Unstage hunk 1 of 2, line 1', 'Unstage hunk 2 of 2, removed lines 10–11']);
  });

  it('says how big a binary file was and is', () => {
    const says = (old_size: number | null, new_size: number | null): string =>
      pane({ file: file({ path: 'a.zip', binary: true, old_size, new_size }) });
    expect(says(1000, 12_700)).toContain('Binary file: 1,000 bytes before, 12.4 KB after (11.4 KB larger).');
    expect(says(3_400_000, 1_500_000)).toContain('Binary file: 3.2 MB before, 1.4 MB after (1.8 MB smaller).');
    expect(says(null, 1)).toContain('New binary file, 1 byte.');
    expect(says(2048, null)).toContain('Deleted binary file. It was 2 KB.');
    expect(says(2048, 2048)).toContain('Binary file, still 2 KB, with other content.');
  });

  it('lists the commits a submodule moves over', () => {
    const c = (subject: string) => ({ sha: subject.repeat(8), subject, author: 'Ana Lima', time: 0 });
    const move = { old: 'a'.repeat(40), new: 'b'.repeat(40), added: [], removed: [], more: false, missing: false, dirty: false };
    const says = (over: Partial<SubmoduleMove>): string => pane({ file: file({ path: 'libs/x', submodule: { ...move, ...over }, hunks: oneLine.hunks }) });
    const out = says({ added: [c('later'), c('later still')], removed: [c('undone')], dirty: true });
    expect(out).toContain('The submodule moves to another line of history. It also has changes of its own');
    expect(out).toMatch(/Brings in 2 commits .*later still.*Leaves behind 1 commit .*undone/);
    expect(out).not.toContain('@@');
    expect(says({ added: [c('x')] })).toContain('The submodule moves forward.');
    expect(says({ removed: [c('x')] })).toContain('The submodule moves back.');
    expect(says({ missing: true })).toContain('Update it here to list the commits between.');
    expect(says({ old: null })).toContain('A new submodule, at bbbbbbb.');
  });

  it('marks spaces, tabs and line ends over the text, on request', () => {
    const f = file({
      hunks: [
        {
          header: '@@ -1 +1 @@', old_start: 1, old_lines: 1, new_start: 1, new_lines: 1,
          lines: [line('-', '\ta  b', 1, null), line('+', '\ta  b\r', null, 1), line('\\', ' No newline at end of file', null, null)],
        },
      ],
    });
    const html = (): string => render(DiffPane, { props: { shown: { file: f } } }).body.replace(/<!--.*?-->/g, '');
    expect(text(html())).toContain('Line endings change from LF to CRLF. Mark line ends');
    expect(html()).not.toContain('data-mark');
    repo.marks = true;
    const marked = html();
    expect(marked).toMatch(/data-mark="→">\t<\/span>a<span class="ws[^"]*" data-mark="··"> {2}<\/span>b/);
    expect(marked).toMatch(/data-mark="CR">\r<\/span>/);
    // The removed line ends in a line break; the added one is the file's
    // last and doesn't, and git's note isn't text of the file.
    expect(marked.match(/data-mark="↵"/g)).toHaveLength(1);
    expect(marked).toContain('aria-pressed="true" title="Mark spaces');
  });

  it('shows the start of a hunk too long to send, and says so on its buttons', () => {
    const cut = file({
      status: 'A',
      truncated: true,
      whole: [7000, 0],
      hunks: [{ header: '@@ -0,0 +1,7000 @@', old_start: 0, old_lines: 0, new_start: 1, new_lines: 7000, lines: [line('+', 'a', null, 1)] }],
    });
    const out = text(render(DiffPane, { props: { shown: { file: cut }, side: 'work' } }).body);
    expect(out).toContain('Stage the lines shown Discard the lines shown');
    expect(out).toContain('This diff is long, so only the start is shown.');
    expect(out).toContain('+7000 −0');
    expect(out).not.toContain('No changes');
  });

  it('shows an SVG as an image and as text with line staging', () => {
    const svg = { ...oneLine, path: 'logo.svg', image: true };
    const out = text(render(DiffPane, { props: { shown: { file: svg }, side: 'work', oldRev: 'INDEX', newRev: 'WORK' } }).body);
    expect(out).toContain('Loading the image…');
    expect(out).toContain('@@ -1 +1 @@ Stage hunk Discard hunk');
    // A real image has no text to show.
    const png = file({ path: 'logo.png', image: true, binary: true });
    expect(text(render(DiffPane, { props: { shown: { file: png } } }).body)).not.toMatch(/Binary file|same on both/);
  });

  it('gives an SVG to <img> as inert data, bytes intact', () => {
    const bytes = new TextEncoder().encode('<svg xmlns="http://www.w3.org/2000/svg"><title>é</title></svg>');
    const url = svgUrl(bytes);
    expect(url.startsWith('data:image/svg+xml;base64,')).toBe(true);
    expect([...atob(url.split(',')[1] ?? '')].map((c) => c.charCodeAt(0))).toEqual([...bytes]);
    expect(svgUrl(new Uint8Array(100_000)).length).toBeGreaterThan(130_000);
  });

  it('names other changes that have no lines', () => {
    expect(pane({ file: file({ status: 'R', orig: 'src/b.ts' }) })).toContain('Renamed, with no change to its content.');
    expect(pane({ file: file({ new_mode: '100755' }) })).toContain('Only the file’s mode changed.');
    expect(pane({ file: file({ status: 'A', old_mode: null }) })).toContain('A new, empty file.');
  });
});

const brief = (id: string, over: Partial<RepoBrief> = {}): RepoBrief => ({
  id, name: id, branch: 'main', sha: 'a'.repeat(40), changed: 0, conflicted: 0, ahead: 0, behind: 0, error: null, ...over,
});

describe('repo tabs', () => {
  it('read a repo again when braidd says it changed, once per burst', async () => {
    vi.useFakeTimers();
    const now = new Map([['web', brief('web')], ['api', brief('api')]]);
    const asked: (string | null)[] = [];
    const tabs = new Tabs((_ws, only = null) => {
      asked.push(only);
      return Promise.resolve({ repos: [...now.values()].filter((b) => !only || b.id === only) });
    });
    await tabs.load('w');
    expect(tabs.briefs.api?.branch).toBe('main');
    now.set('api', brief('api', { branch: 'feat/x', changed: 3 }));
    tabs.touch('api');
    tabs.touch('api');
    tabs.touch('web');
    await vi.advanceTimersByTimeAsync(500);
    expect(asked).toEqual([null, 'api', 'web']);
    expect(tabs.briefs.api).toMatchObject({ branch: 'feat/x', changed: 3 });
    tabs.stop();
    vi.useRealTimers();
  });

  it('show the branch and changes of every repo, not only the open one', () => {
    expect(tabInfo(null, brief('api', { branch: 'feat/x', changed: 3 }), 'main')).toEqual({ branch: 'feat/x', changed: 3 });
    expect(tabInfo(null, brief('api', { branch: null }), 'main').branch).toBe('aaaaaaa');
    expect(tabInfo(null, undefined, 'main')).toEqual({ branch: 'main', changed: 0 });
  });

  it('draw a dot and say the count for a repo that isn’t open', () => {
    app.ws = 'w';
    app.workspaces = [{ id: 'w', name: 'acme', root: '/acme', version: 1, files: 0, lines: 0, changes: 0, repos: ['web', 'api'].map((id) => ({
      id, name: id, path: id, branch: 'main', sha: null, error: null, files: 0, changes: 0,
    })) }];
    app.repo = 'web';
    const tabs = new Tabs();
    tabs.briefs = { api: brief('api', { branch: 'feat/x', changed: 3 }) };
    const { body } = render(RepoView, { props: { tabs } });
    const tab = body.slice(body.indexOf('id="tab-api"'), body.indexOf('</button>', body.indexOf('id="tab-api"')));
    expect(text(tab)).toContain('feat/x , 3 uncommitted changes');
    expect(tab).toContain('title="3 uncommitted changes"');
    // A tab list holds tabs only: a screen reader counts what is in it.
    const list = body.slice(body.indexOf('role="tablist"'), body.indexOf('</div>', body.indexOf('role="tablist"')));
    expect(list.match(/<button/g)).toHaveLength(2);
    expect(list.match(/role="tab"/g)).toHaveLength(2);
  });
});

describe('git activity', () => {
  const activity = (over: Partial<Activity>): Activity => ({
    id: 'a', ws: 'w', repo: 'web', title: 'Fetch', command: 'git fetch origin', can_cancel: true, state: 'running', started: 0, ended: null, progress: null, output: '', ...over,
  });

  it('lists the commands that ran, and cancels only what can stop', () => {
    app.activities = [activity({})];
    expect(text(render(ActivityPanel).body)).toContain('git fetch origin');
    expect(render(ActivityPanel).body).toContain('Cancel</button>');
    app.activities = [activity({ title: 'Remove worktree x', command: 'git worktree remove -- /x', can_cancel: false })];
    expect(render(ActivityPanel).body).not.toContain('Cancel</button>');
    app.activities = [activity({ state: 'failed', command: '' })];
    expect(text(render(ActivityPanel).body)).toContain('No command changed anything.');
    app.activities = [];
  });
});
