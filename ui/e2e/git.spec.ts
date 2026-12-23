// The git client writing: every test does it in the app and then asks git
// itself what happened. Each has a repo of its own in a throwaway
// workspace (scratch.ts), so nothing here depends on another test.
import { expect, test, type Locator, type Page } from '@playwright/test';
import { Scratch, token } from './scratch.ts';

test.skip(!token, 'set BRAID_TOKEN to run against a live daemon');
test.setTimeout(60_000);

const lab = new Scratch();
const notes = (edit: Record<number, string> = {}): string =>
  `${Array.from({ length: 30 }, (_, i) => edit[i + 1] ?? `line ${i + 1}`).join('\n')}\n`;

test.beforeAll(async ({ request }) => {
  lab.repo('staging', { 'notes.txt': notes(), 'old.txt': 'gone soon\n' });
  lab.write('staging/notes.txt', notes({ 2: 'second', 28: 'twenty-eighth' }));
  lab.write('staging/new.txt', 'new\n');

  lab.repo('merging', { 'notes.txt': notes() });

  lab.repo('conflict', { 'price.txt': 'price = 1\n', 'other.txt': 'a\n' });
  lab.git('conflict', 'checkout', '-qb', 'sale');
  lab.commit('conflict', 'Halve the price', { 'price.txt': 'price = 0.5\n' });
  lab.git('conflict', 'checkout', '-q', 'main');
  lab.commit('conflict', 'Raise the price', { 'price.txt': 'price = 2\n' });

  lab.repo('sharing', { 'notes.txt': notes() });
  lab.git('sharing', 'init', '-q', '--bare', '-b', 'main', `${lab.beside}/origin.git`);
  lab.git('sharing', 'remote', 'add', 'origin', `${lab.beside}/origin.git`);
  lab.git('sharing', 'push', '-qu', 'origin', 'main');
  lab.commit('sharing', 'Only here so far', { 'mine.txt': 'mine\n' });

  lab.repo('discarding', { 'notes.txt': notes() });
  lab.write('discarding/notes.txt', notes({ 3: 'third' }));

  lab.repo('lines', { 'notes.txt': notes() });
  lab.write('lines/notes.txt', notes({ 2: 'second', 4: 'fourth' }));

  lab.repo('stashing', { 'notes.txt': notes() });
  lab.write('stashing/notes.txt', notes({ 3: 'third' }));
  lab.write('stashing/new.txt', 'new\n');

  lab.repo('switching', { 'notes.txt': notes(), 'plain.txt': 'plain\n' });
  lab.git('switching', 'checkout', '-qb', 'other');
  lab.commit('switching', 'Theirs', { 'notes.txt': notes({ 5: 'theirs' }) });
  lab.git('switching', 'checkout', '-q', 'main');
  lab.write('switching/notes.txt', notes({ 5: 'mine' }));
  lab.write('switching/plain.txt', 'plainer\n');

  await lab.add(request);
});

test.afterAll(async ({ request }) => {
  await lab.forget(request);
});

/** The Repository view on one repo, reached the way a person does. */
async function open(page: Page, repo: string, scheme: 'light' | 'dark' = 'light'): Promise<string[]> {
  const errors = await lab.open(page, scheme);
  await page.getByRole('application').focus();
  await page.keyboard.press('g');
  await page.keyboard.press('r');
  const tab = page.getByRole('tablist', { name: 'Repos in this workspace' }).getByRole('tab', { name: new RegExp(`^${repo}\\b`) });
  await tab.click();
  await expect(tab).toHaveAttribute('aria-selected', 'true');
  await expect(page.getByRole('listbox', { name: 'Commits', exact: true }).getByRole('option').first()).toBeVisible({ timeout: 15_000 });
  return errors;
}

async function changes(page: Page): Promise<{ work: Locator; index: Locator; form: Locator }> {
  await page.keyboard.press('g');
  await page.keyboard.press('c');
  const form = page.getByRole('form', { name: 'Commit', exact: true });
  await expect(form).toBeVisible();
  return {
    work: page.getByRole('listbox', { name: 'Unstaged files' }),
    index: page.getByRole('listbox', { name: 'Staged files', exact: true }),
    form,
  };
}

const accel = process.platform === 'darwin' ? 'Meta' : 'Control';
/** A dialog's own submit, whatever it says it will do. */
const submit = (page: Page): Locator => page.getByRole('dialog').locator('button[type="submit"]');

/** Undo asks first, naming what it will undo. */
async function undo(page: Page, from: Locator): Promise<void> {
  await from.focus();
  await page.keyboard.press(`${accel}+z`);
  await expect(page.getByRole('dialog', { name: 'Undo' })).toContainText('go back to how they were');
  await submit(page).click();
}

test('stage one hunk, commit it, and undo the commit', async ({ page }) => {
  const errors = await open(page, 'staging');
  const { work, index, form } = await changes(page);
  await expect(work.getByRole('option')).toHaveCount(2);
  await work.getByRole('option', { name: /notes\.txt/ }).click();

  // Two hunks: only the first is staged, and git agrees.
  const diff = page.getByRole('region', { name: 'Changes in notes.txt' });
  await expect(diff.getByRole('button', { name: /^Stage hunk/ })).toHaveCount(2);
  await page.screenshot({ path: 'test-results/git-hunks.png' });
  await diff.getByRole('button', { name: /^Stage hunk/ }).first().click();
  await expect(index.getByRole('option', { name: /notes\.txt/ })).toHaveCount(1);
  const cached = lab.git('staging', 'diff', '--cached');
  expect(cached).toContain('+second');
  expect(cached).not.toContain('twenty-eighth');

  await form.getByRole('textbox', { name: 'Subject' }).fill('Rename the second line');
  await page.keyboard.press(`${accel}+Enter`);
  await expect(index.getByRole('option')).toHaveCount(0);
  expect(lab.git('staging', 'log', '-1', '--format=%s')).toBe('Rename the second line');
  expect(lab.git('staging', 'show', 'HEAD:notes.txt')).toBe(notes({ 2: 'second' }).trimEnd());
  // What wasn't staged is still there, uncommitted.
  expect(lab.git('staging', 'status', '--porcelain').split('\n').sort()).toEqual([' M notes.txt', '?? new.txt'].sort());

  // Undo gives the commit back as staged changes; nothing is lost.
  await undo(page, work);
  await expect(index.getByRole('option', { name: /notes\.txt/ })).toHaveCount(1);
  expect(lab.git('staging', 'log', '-1', '--format=%s')).toBe('Start');
  expect(lab.git('staging', 'diff', '--cached')).toContain('+second');
  expect(errors).toEqual([]);
});

test('branch, commit there, and merge it back', async ({ page }) => {
  const errors = await open(page, 'merging', 'dark');
  await page.keyboard.press('b');
  await page.getByRole('dialog').getByLabel('Name').fill('feature');
  await submit(page).click();
  await expect(page.getByRole('dialog')).toBeHidden();
  await expect.poll(() => lab.git('merging', 'branch', '--show-current')).toBe('feature');

  // A change made outside Braid shows up by itself, and is committed whole.
  lab.write('merging/notes.txt', notes({ 5: 'fifth' }));
  const { work, form } = await changes(page);
  await expect(work.getByRole('option', { name: /notes\.txt/ })).toHaveCount(1, { timeout: 10_000 });
  await page.getByRole('button', { name: 'Stage all', exact: true }).click();
  await form.getByRole('textbox', { name: 'Subject' }).fill('Say fifth');
  await page.keyboard.press(`${accel}+Enter`);
  await expect.poll(() => lab.git('merging', 'log', '-1', '--format=%s')).toBe('Say fifth');

  await page.getByRole('tree').getByRole('treeitem', { name: /^main\b/ }).dblclick();
  await expect.poll(() => lab.git('merging', 'branch', '--show-current')).toBe('main');
  // Clicking a branch shows its commits.
  await page.getByRole('listbox', { name: 'Commits', exact: true }).focus();
  await page.keyboard.press('m');
  const dialog = page.getByRole('dialog', { name: 'Merge into main' });
  await dialog.getByLabel('Merge', { exact: true }).fill('feature');
  await dialog.getByLabel('How').selectOption('no');
  await page.screenshot({ path: 'test-results/git-merge-dialog.png' });
  await submit(page).click();
  await expect(dialog).toBeHidden();
  await expect.poll(() => lab.git('merging', 'log', '-1', '--format=%P').split(' ').length).toBe(2);
  expect(lab.git('merging', 'show', 'HEAD:notes.txt')).toBe(notes({ 5: 'fifth' }).trimEnd());
  expect(errors).toEqual([]);
});

test('a merge that conflicts is resolved and finished in Braid', async ({ page }) => {
  await open(page, 'conflict');
  await page.keyboard.press('m');
  const dialog = page.getByRole('dialog', { name: 'Merge into main' });
  await dialog.getByLabel('Merge', { exact: true }).fill('sale');
  // Said before merging, not after.
  await expect(dialog).toContainText(/conflict/i, { timeout: 10_000 });
  await submit(page).click();

  await page.getByRole('button', { name: 'Resolve 1 conflict' }).click();
  await page.getByRole('region', { name: 'Local changes' }).getByRole('button', { name: 'Resolve', exact: true }).click();
  const conflict = page.getByRole('group', { name: 'Conflict 1 of 1' });
  await expect(conflict).toBeVisible();
  await page.screenshot({ path: 'test-results/git-conflict.png' });
  // Named by branch: nobody has to know which side is "ours".
  await conflict.getByRole('button', { name: 'Take sale', exact: true }).click();
  await page.getByRole('button', { name: 'Mark price.txt as resolved' }).click();
  await expect.poll(() => lab.git('conflict', 'status', '--porcelain')).toBe('M  price.txt');
  await page.getByRole('button', { name: 'Continue' }).click();
  await expect.poll(() => lab.git('conflict', 'log', '-1', '--format=%P').split(' ').length).toBe(2);
  expect(lab.git('conflict', 'show', 'HEAD:price.txt')).toBe('price = 0.5');
});

test('push, then pull what someone else pushed', async ({ page }) => {
  await open(page, 'sharing');
  await page.keyboard.press('p');
  await expect(submit(page)).toHaveText(/Push 1 commit to origin\/main/);
  await submit(page).click();
  await expect.poll(() => lab.git('sharing', '--git-dir', `${lab.beside}/origin.git`, 'log', '-1', '--format=%s', 'main')).toBe('Only here so far');

  lab.git('.', 'clone', '-q', `${lab.beside}/origin.git`, `${lab.beside}/theirs`);
  for (const args of [
    ['config', 'user.name', 'Sam Example'],
    ['config', 'user.email', 'sam@example.com'],
    ['commit', '-q', '--allow-empty', '-m', 'From someone else'],
    ['push', '-q'],
  ]) lab.git('.', '-C', `${lab.beside}/theirs`, ...args);

  await page.getByRole('listbox', { name: 'Commits', exact: true }).focus();
  await page.keyboard.press('l');
  await submit(page).click();
  await expect.poll(() => lab.git('sharing', 'log', '-1', '--format=%s'), { timeout: 15_000 }).toBe('From someone else');
  await expect(page.getByRole('listbox', { name: 'Commits', exact: true }).getByRole('option').first()).toContainText('From someone else');
});

test('discarding asks first, and can be undone', async ({ page }) => {
  await open(page, 'discarding');
  const { work } = await changes(page);
  await work.focus();
  await page.keyboard.press('x');
  await expect(page.getByRole('dialog')).toContainText('Braid keeps a copy, so you can undo it.');
  await submit(page).click();
  await expect(page.getByRole('dialog')).toBeHidden();
  expect(lab.read('discarding/notes.txt')).toBe(notes());
  await undo(page, work);
  await expect.poll(() => lab.read('discarding/notes.txt')).toBe(notes({ 3: 'third' }));
});

test('stage one line, commit it, then amend with the rest', async ({ page }) => {
  await open(page, 'lines');
  const { work, index, form } = await changes(page);
  await work.getByRole('option', { name: /notes\.txt/ }).click();
  const diff = page.getByRole('region', { name: 'Changes in notes.txt' });
  // One hunk changes two lines: only the first change is picked.
  await diff.getByRole('checkbox', { name: 'Select removed line 2', exact: true }).click();
  await diff.getByRole('checkbox', { name: 'Select added line 2', exact: true }).click();
  // An agent writes another file meanwhile: what is picked stays picked.
  lab.write('lines/other.txt', 'from an agent\n');
  await expect(work.getByRole('option', { name: /other\.txt/ })).toHaveCount(1, { timeout: 10_000 });
  await diff.getByRole('toolbar', { name: 'Selected lines' }).getByRole('button', { name: /^Stage 2 lines/ }).click();
  await expect(index.getByRole('option', { name: /notes\.txt/ })).toHaveCount(1);
  expect(lab.git('lines', 'show', ':notes.txt')).toBe(notes({ 2: 'second' }).trimEnd());

  await form.getByRole('textbox', { name: 'Subject' }).fill('Second');
  await page.keyboard.press(`${accel}+Enter`);
  await expect.poll(() => lab.git('lines', 'log', '-1', '--format=%s')).toBe('Second');

  // Amending starts from the message the commit has.
  await page.getByRole('button', { name: 'Stage all', exact: true }).click();
  await form.getByRole('checkbox', { name: 'Amend last commit' }).check();
  await expect(form.getByRole('textbox', { name: 'Subject' })).toHaveValue('Second');
  await form.getByRole('textbox', { name: 'Subject' }).fill('Second and fourth');
  await form.getByRole('button', { name: /^Amend last commit/ }).click();
  await expect.poll(() => lab.git('lines', 'log', '--format=%s').split('\n')).toEqual(['Second and fourth', 'Start']);
  expect(lab.git('lines', 'show', 'HEAD:notes.txt')).toBe(notes({ 2: 'second', 4: 'fourth' }).trimEnd());
  expect(lab.git('lines', 'status', '--porcelain')).toBe('');
});

test('going back to a repo reads it once', async ({ page }) => {
  await open(page, 'conflict');
  const tab = (name: string): Locator =>
    page.getByRole('tablist', { name: 'Repos in this workspace' }).getByRole('tab', { name: new RegExp(`^${name}\\b`) });
  // Something changes in the repo shown, so there is a frame to react to.
  lab.git('conflict', 'branch', '-f', 'seen', 'main');
  await expect(page.getByRole('tree').getByRole('treeitem', { name: /^seen\b/ })).toBeVisible({ timeout: 10_000 });
  const logs: string[] = [];
  page.on('request', (r) => {
    if (r.url().includes('/log?')) logs.push(r.url());
  });
  // A busy machine can bring a frame of its own now and then, not each time.
  await expect(async () => {
    await tab('sharing').click();
    await page.waitForTimeout(600);
    logs.length = 0;
    await tab('conflict').click();
    await page.waitForTimeout(600);
    expect(logs).toHaveLength(1);
  }).toPass({ timeout: 15_000 });
});

test('stash everything, then pop it', async ({ page }) => {
  await open(page, 'stashing', 'dark');
  await page.getByRole('button', { name: 'Stash', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: 'Stash changes' });
  await dialog.getByLabel('Message').fill('Half an idea');
  await submit(page).click();
  await expect(dialog).toBeHidden();
  await expect.poll(() => lab.git('stashing', 'status', '--porcelain')).toBe('');
  expect(lab.git('stashing', 'stash', 'list')).toContain('Half an idea');

  const row = page.getByRole('tree').getByRole('treeitem', { name: /Half an idea/ });
  await row.click({ button: 'right' });
  await page.getByRole('menuitem', { name: /^Pop/ }).click();
  await submit(page).click();
  await expect.poll(() => lab.git('stashing', 'stash', 'list')).toBe('');
  expect(lab.read('stashing/notes.txt')).toBe(notes({ 3: 'third' }));
  expect(lab.read('stashing/new.txt')).toBe('new\n');
});

test('changes in the way of a checkout come along, and one undo takes it all back', async ({ page }) => {
  await open(page, 'switching');
  const git = (...args: string[]): string => lab.git('switching', ...args);
  await page.getByRole('tree').getByRole('treeitem', { name: /^other\b/ }).dblclick();

  // Nothing is checked out before the person says so.
  const dialog = page.getByRole('dialog', { name: 'Take your changes to other?' });
  await expect(dialog).toContainText('notes.txt');
  expect(git('branch', '--show-current')).toBe('main');
  await submit(page).click();
  await expect(dialog).toBeHidden();
  await expect.poll(() => git('status', '--porcelain')).toContain('UU notes.txt');
  expect(git('branch', '--show-current')).toBe('other');
  expect(lab.read('switching/plain.txt')).toBe('plainer\n');
  // They conflict, so the stash keeps them whole.
  expect(git('show', 'stash@{0}:notes.txt')).toBe(notes({ 5: 'mine' }).trimEnd());

  await page.getByRole('button', { name: 'Resolve', exact: true }).click();
  const conflict = page.getByRole('group', { name: 'Conflict 1 of 1' });
  await expect(conflict.getByRole('button', { name: 'Take the stash', exact: true })).toBeVisible();

  await page.getByRole('toolbar', { name: 'Git actions' }).getByRole('button', { name: 'Undo', exact: true }).click();
  await expect(page.getByRole('dialog', { name: 'Undo' })).toContainText('Check out other');
  await submit(page).click();
  await expect(page.getByText('Undid “Check out other”.')).toBeVisible();
  await expect.poll(() => git('branch', '--show-current')).toBe('main');
  await expect.poll(() => git('stash', 'list')).toBe('');
  expect(lab.read('switching/notes.txt')).toBe(notes({ 5: 'mine' }));
  expect(lab.read('switching/plain.txt')).toBe('plainer\n');
});
