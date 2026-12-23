// What agents did, used and are about to collide over (ADR-014), in the
// app: two worktrees that git really can't merge, sessions that arrive
// through the hook endpoint, and usage read from a session file.
import { expect, test } from '@playwright/test';
import { Agent, auth, Scratch, token } from './scratch.ts';

test.skip(!token, 'set BRAID_TOKEN to run against a live daemon');
test.describe.configure({ mode: 'serial' });

const lab = new Scratch();
const cart = (five: string, more = ''): string =>
  `${Array.from({ length: 12 }, (_, i) => (i === 4 ? five : `export const line${i + 1} = ${i + 1};`)).join('\n')}\n${more}`;
const run = Date.now().toString(36);

test.beforeAll(async ({ request }) => {
  lab.repo('shop', { 'src/cart.ts': cart('export const line5 = 5;'), 'src/menu.ts': 'export const menu = [];\n' });
  for (const name of ['retry', 'express']) lab.git('shop', 'worktree', 'add', '-q', '-b', `braid/${name}`, `../shop.worktrees/${name}`);
  await lab.add(request);

  const retry = new Agent(lab, request, `retry-${run}`, 'shop.worktrees/retry');
  await retry.start();
  await retry.write('src/cart.ts', cart('export const line5 = 55;'));
  await retry.run('npm test');
  retry.respond(1000, 2000);
  await retry.hook('Stop');

  const express = new Agent(lab, request, `express-${run}`, 'shop.worktrees/express', 'claude-sonnet-5-6');
  await express.start();
  // Committed through Braid's own git hook, so the line is sealed to it.
  await express.write('src/menu.ts', 'export const menu = [];\nexport const open = true;\n');
  lab.git('shop.worktrees/express', 'commit', '-qam', 'Open the menu');
  const sealed = await request.post('/hooks/git', { headers: auth, data: { hook: 'post-commit', cwd: `${lab.root}/shop.worktrees/express` } });
  expect(sealed.status()).toBe(200);
  await express.write('src/cart.ts', cart('export const line5 = 500;'));
  express.respond(1000, 1000);
  await express.hook('Stop');

  // The daemon works all this out after it has answered the hooks.
  await expect
    .poll(async () => (await (await request.get(`/v1/overlaps?ws=${lab.ws}`, { headers: auth })).json()).map((o: { level: string }) => o.level), { timeout: 20_000 })
    .toEqual(['conflict']);
  await expect
    .poll(async () => (await (await request.get(`/v1/usage?ws=${lab.ws}&starts=${Date.now() - 86_400_000}`, { headers: auth })).json()).session_count, { timeout: 20_000 })
    .toBe(2);
});

test.afterAll(async ({ request }) => {
  await lab.forget(request);
});

for (const scheme of ['light', 'dark'] as const) {
  test(`a conflict between two worktrees is in the inbox and on the map in ${scheme}`, async ({ page }) => {
    const errors = await lab.open(page, scheme);
    // On the map, in words as well as colour, before any panel is open.
    const chip = page.getByRole('group', { name: 'Overlaps on the map' }).getByRole('button', { name: /^Conflict: / });
    await expect(chip).toBeVisible();
    await page.screenshot({ path: `test-results/overlap-map-${scheme}.png` });
    await chip.focus();
    await page.keyboard.press('Enter');

    const panel = page.getByRole('complementary', { name: 'Agents' });
    const item = panel.locator('[data-overlap]');
    await expect(item).toHaveCount(1);
    await expect(item).toContainText('Claude Code (retry)');
    await expect(item).toContainText('laude Code (express)');
    await expect(item).toContainText('src/cart.ts');
    await expect(item).toContainText('Git can’t merge these two versions.');
    await page.screenshot({ path: `test-results/overlap-inbox-${scheme}.png` });

    await item.getByRole('button', { name: 'Show on map' }).press('Enter');
    await expect(page.getByRole('navigation', { name: 'Location' }).getByRole('button').last()).toHaveText('cart.ts', { timeout: 10_000 });
    // Clear of the panel: a region under it would look like nothing happened.
    const edge = await panel.boundingBox();
    const at = await chip.boundingBox();
    expect(at && edge && at.x > edge.x + edge.width).toBe(true);

    // Dismissed, it no longer asks for you, but it isn't gone.
    await item.getByRole('button', { name: 'Dismiss' }).press('Enter');
    await expect(item).toHaveCount(0);
    await expect(chip).toHaveCount(0);
    await panel.getByRole('button', { name: /dismissed/i }).press('Enter');
    await item.getByRole('button', { name: 'Bring back' }).press('Enter');
    await expect(chip).toBeVisible();
    expect(errors).toEqual([]);
  });
}

test('a session says what it did, what it used and where its lines went', async ({ page }) => {
  const errors = await lab.open(page);
  await page.getByRole('application').focus();
  await page.keyboard.press('a');
  const panel = page.getByRole('complementary', { name: 'Agents' });
  await panel.getByRole('tab', { name: /Fleet/ }).click();
  const card = panel.getByRole('button', { name: 'Claude Code · Sonnet 5.6' });
  await card.press('Enter');

  const head = panel.getByRole('region', { name: 'Session' });
  await expect(head).toContainText('worktree express');
  // 1,000 tokens read at $2 a million, 1,000 written at $10.
  await expect(head).toContainText('$0.01');
  await expect(head).toContainText('committed as written');
  await expect(head).toContainText('Conflict');

  // By keyboard through its parts, each filled from the record.
  const timeline = panel.getByRole('tab', { name: 'Timeline' });
  await expect(panel.getByRole('tabpanel')).toContainText('Edited');
  await expect(panel.getByRole('tabpanel')).toContainText('src/cart.ts');
  await expect(panel.getByRole('tabpanel')).toContainText('Open the menu');
  await page.screenshot({ path: 'test-results/session.png' });
  await timeline.focus();
  await page.keyboard.press('ArrowRight');
  await expect(panel.getByRole('tab', { name: /Files/ })).toBeFocused();
  await expect(panel.getByRole('tabpanel')).toContainText('src/menu.ts');
  await page.keyboard.press('ArrowRight');
  await expect(panel.getByRole('tab', { name: /Commits/ })).toBeFocused();

  // To the commit, and from the commit back to who wrote it.
  await panel.getByRole('tabpanel').getByRole('button', { name: /Open the menu/ }).press('Enter');
  await expect(page.getByRole('heading', { name: 'Open the menu' })).toBeVisible({ timeout: 15_000 });
  await page.getByRole('button', { name: 'Open session' }).press('Enter');
  await expect(head).toContainText('worktree express');

  // Escape goes back a step at a time: the list, then the map.
  await page.keyboard.press('Escape');
  await expect(card).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(panel).toBeHidden();
  expect(errors).toEqual([]);
});

for (const scheme of ['light', 'dark'] as const) {
  test(`the Usage tab adds up what the agents reported in ${scheme}`, async ({ page }) => {
    const errors = await lab.open(page, scheme);
    await page.getByRole('application').focus();
    await page.keyboard.press('u');
    const panel = page.getByRole('complementary', { name: 'Agents' });
    await expect(panel.getByRole('tab', { name: 'Usage' })).toBeFocused();
    // Opus: 1,000 × $4 + 2,000 × $20 a million. Sonnet: 1,000 × $2 + 1,000 × $10.
    await expect(panel).toContainText('$0.06');
    await expect(panel).toContainText('estimate at list price · 2 sessions');
    await expect(panel.getByRole('button', { name: /^Opus 5.6/ })).toContainText('$0.04');

    // The days can be read without a pointer.
    const days = panel.getByRole('slider');
    await days.focus();
    const today = await days.getAttribute('aria-valuetext');
    expect(today).toContain('3,000 tokens written');
    await page.keyboard.press('ArrowLeft');
    await expect(days).toHaveAttribute('aria-valuetext', /no usage/);
    await panel.getByRole('button', { name: 'Show as a table' }).press('Enter');
    await expect(panel.getByRole('table').getByRole('row')).toHaveCount(8);
    await page.screenshot({ path: `test-results/usage-${scheme}.png` });
    expect(errors).toEqual([]);
  });
}

test('the Agents lens shows where agents wrote, and says it for a screen reader', async ({ page }) => {
  await lab.open(page);
  await page.getByRole('application').focus();
  await page.keyboard.press('3');
  await expect(page.getByRole('group', { name: 'Lens' }).getByRole('button', { name: 'Agents' })).toHaveAttribute('aria-pressed', 'true');
  await expect(page.getByRole('group', { name: 'Legend' })).toContainText('since an agent last wrote there');
  await page.keyboard.press(process.platform === 'darwin' ? 'Meta+k' : 'Control+k');
  await page.getByRole('combobox').fill('menu.ts');
  await expect(page.getByRole('option', { name: /menu\.ts/ }).first()).toBeVisible();
  await page.keyboard.press('Enter');
  await expect(page.locator('.map [aria-live]')).toContainText(/Claude Code (just now|\d+ min ago)/, { timeout: 10_000 });
  await page.screenshot({ path: 'test-results/agents-lens.png' });
});
