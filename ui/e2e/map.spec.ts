import { expect, test, type APIRequestContext, type Page } from '@playwright/test';

const token = process.env.BRAID_TOKEN ?? '';
const auth = { Authorization: `Bearer ${token}` };

async function open(page: Page, scheme: 'light' | 'dark', width: number): Promise<string[]> {
  const errors: string[] = [];
  page.on('console', (m) => {
    if (m.type() === 'error') errors.push(m.text());
  });
  page.on('pageerror', (e) => errors.push(e.message));
  await page.emulateMedia({ colorScheme: scheme });
  await page.setViewportSize({ width, height: 900 });
  await page.addInitScript((t) => sessionStorage.setItem('braid.token', t), token);
  await page.goto('/app/');
  await expect(page.locator('.map canvas').first()).toBeVisible();
  // Regions and labels have drawn once the totals know the root.
  await expect(page.locator('.totals')).toContainText('changed in 24 h', { timeout: 15_000 });
  await page.waitForTimeout(1200);
  return errors;
}

test.skip(!token, 'set BRAID_TOKEN to run against a live daemon');

for (const scheme of ['light', 'dark'] as const) {
  for (const width of [1440, 1024, 760]) {
    test(`map renders in ${scheme} at ${width}`, async ({ page }) => {
      const errors = await open(page, scheme, width);
      await page.screenshot({ path: `test-results/map-${scheme}-${width}.png` });
      expect(errors).toEqual([]);
      await expect(page.getByRole('group', { name: 'Lens' })).toBeVisible();
      await expect(page.getByRole('button', { name: 'Changes' })).toHaveAttribute('aria-pressed', 'true');
      await expect(page.getByRole('button', { name: 'AI share' })).toBeEnabled();
      await expect(page.getByRole('group', { name: 'Lens' }).getByRole('button', { name: 'Agents' })).toBeDisabled();
    });
  }
}

test('keyboard selects regions and the panel never resizes the map', async ({ page }) => {
  await open(page, 'light', 1440);
  const map = page.getByRole('application');
  const before = await map.boundingBox();
  await map.focus();
  await page.keyboard.press('ArrowRight');
  await expect(page.locator('.map [aria-live]')).not.toHaveText('');
  await page.keyboard.press('Enter');
  await page.waitForTimeout(400);
  await page.keyboard.press('i');
  await expect(page.getByRole('complementary', { name: 'Details' })).toBeVisible();
  await expect(page.getByRole('heading', { name: 'Recent commits' })).toBeVisible();
  expect(await map.boundingBox()).toEqual(before);
  await page.waitForTimeout(600);
  await page.screenshot({ path: 'test-results/map-details.png' });
  await page.keyboard.press('Escape');
  await expect(page.getByRole('complementary', { name: 'Details' })).toBeHidden();
});

test('the palette flies to a search hit', async ({ page }) => {
  await open(page, 'dark', 1440);
  await page.keyboard.press(process.platform === 'darwin' ? 'Meta+k' : 'Control+k');
  const input = page.getByRole('combobox');
  await expect(input).toBeFocused();
  await input.fill('package.json');
  await expect(page.getByRole('option').first()).toBeVisible();
  await page.screenshot({ path: 'test-results/palette.png' });
  await page.keyboard.press('Enter');
  await expect(page.getByRole('dialog')).toBeHidden();
  await expect(page.getByRole('navigation', { name: 'Location' }).getByRole('button').last()).toHaveText(
    'package.json',
    { timeout: 10_000 },
  );
  await page.waitForTimeout(600);
  await page.screenshot({ path: 'test-results/fly-to.png' });
});

// Agents (ADR-012): sessions arrive through the real hook endpoints, the way
// `braid hook` forwards them, then show in the fleet, the inbox and on the map.

interface Where {
  cwd: string;
  repo: string;
}

async function where(request: APIRequestContext): Promise<Where> {
  const res = await request.get('/v1/workspaces', { headers: auth });
  const [ws] = (await res.json()) as { root: string; repos: { name: string; path: string }[] }[];
  const repo = ws?.repos[0];
  if (!ws || !repo) throw new Error('no repo in the served workspace');
  return { cwd: repo.path === '.' ? ws.root : `${ws.root}/${repo.path}`, repo: repo.name };
}

async function hook(request: APIRequestContext, agent: 'claude-code' | 'codex', body: object): Promise<void> {
  const res = await request.post(`/hooks/${agent}`, { headers: auth, data: body });
  expect(res.status()).toBe(200);
  // Braid never answers for the person: no decision, ever.
  expect(await res.text()).toBe('{}');
}

const run = Date.now().toString(36);
const cc = `e2e-cc-${run}`;
const cx = `thr_e2e_${run}`;
// Per-run words, so rows left by an earlier run can't pass for this one's.
const ask = `npm test -- e2e-${run}`;
const model = `gpt-e2e-${run}`;

test.describe('agents', () => {
  test.describe.configure({ mode: 'serial' });

  test.beforeAll(async ({ request }) => {
    const { cwd } = await where(request);
    const base = { cwd, transcript_path: '/dev/null' };
    await hook(request, 'claude-code', { ...base, session_id: cc, hook_event_name: 'SessionStart', source: 'startup' });
    await hook(request, 'claude-code', {
      ...base,
      session_id: cc,
      hook_event_name: 'PreToolUse',
      tool_name: 'Read',
      tool_input: { file_path: `${cwd}/README.md` },
      tool_use_id: 'toolu_e2e',
    });
    await hook(request, 'claude-code', {
      ...base,
      session_id: cc,
      hook_event_name: 'PermissionRequest',
      tool_name: 'Bash',
      tool_input: { command: ask, description: 'Run the tests' },
    });
    const patch = '*** Begin Patch\n*** Update File: README.md\n@@\n-x\n+y\n*** End Patch\n';
    await hook(request, 'codex', { ...base, session_id: cx, model, hook_event_name: 'SessionStart', source: 'startup' });
    await hook(request, 'codex', {
      ...base,
      session_id: cx,
      model,
      hook_event_name: 'PreToolUse',
      turn_id: 't1',
      tool_name: 'apply_patch',
      tool_use_id: 'call_e2e',
      tool_input: { command: patch },
    });
    await hook(request, 'codex', { ...base, session_id: cx, model, hook_event_name: 'Stop', turn_id: 't1' });
  });

  test.afterAll(async ({ request }) => {
    const { cwd } = await where(request);
    for (const [agent, id] of [['claude-code', cc], ['codex', cx]] as const) {
      await hook(request, agent, { cwd, transcript_path: '/dev/null', session_id: id, hook_event_name: 'SessionEnd', reason: 'other' });
    }
  });

  for (const scheme of ['light', 'dark'] as const) {
    test(`the inbox and the fleet work by keyboard alone in ${scheme}`, async ({ page }) => {
      const errors = await open(page, scheme, 1440);
      const map = page.getByRole('application');
      await map.focus();
      await page.keyboard.press('a');
      const panel = page.getByRole('complementary', { name: 'Agents' });
      await expect(panel).toBeVisible();
      const inboxTab = panel.getByRole('tab', { name: /Inbox/ });
      await expect(inboxTab).toBeFocused();
      await expect(inboxTab).toHaveAttribute('aria-selected', 'true');

      const asking = panel.getByRole('listitem').filter({ hasText: `Wants to run ${ask}` });
      await expect(asking).toHaveCount(1);
      await expect(panel.getByRole('listitem').filter({ hasText: model }).filter({ hasText: 'Finished its turn' })).toHaveCount(1);
      // Tab order: the selected tab, then Close, then the newest item's first action.
      await page.keyboard.press('Tab');
      await expect(panel.getByRole('button', { name: 'Close agents' })).toBeFocused();
      await page.keyboard.press('Tab');
      await expect(panel.getByRole('button', { name: 'Jump to session' }).first()).toBeFocused();
      // Nothing here answers the agent: only jumping to it, or showing it.
      await expect(panel.getByRole('button', { name: /allow|approve|deny/i })).toHaveCount(0);
      await page.screenshot({ path: `test-results/inbox-${scheme}.png` });

      // Show on map, by keyboard: the breadcrumb lands on the file it read.
      const show = asking.getByRole('button', { name: 'Show on map' });
      await show.focus();
      await page.keyboard.press('Enter');
      await expect(page.getByRole('navigation', { name: 'Location' }).getByRole('button').last()).toHaveText('README.md', {
        timeout: 10_000,
      });
      // Jump asks braidd to bring the terminal forward; with no terminal known it says so.
      const jump = asking.getByRole('button', { name: 'Jump to session' });
      await jump.focus();
      await page.keyboard.press('Enter');
      await expect(asking.getByRole('status')).toContainText('terminal');

      await inboxTab.focus();
      await page.keyboard.press('ArrowRight');
      const fleetTab = panel.getByRole('tab', { name: /Fleet/ });
      await expect(fleetTab).toHaveAttribute('aria-selected', 'true');
      await expect(panel.getByRole('button', { name: `Codex · ${model}` })).toBeVisible();
      await expect(panel.getByText('Needs you').first()).toBeVisible();
      await page.screenshot({ path: `test-results/fleet-${scheme}.png` });
      await page.keyboard.press('Escape');
      await expect(panel).toBeHidden();
      // Focus goes back to where the panel was opened from, never to <body>.
      await expect(map).toBeFocused();
      // The same for its Close button, opened from the top bar.
      const toggle = page.getByRole('button', { name: /^Agents panel/ });
      await toggle.focus();
      await page.keyboard.press('Enter');
      await expect(panel.getByRole('tab', { selected: true })).toBeFocused();
      await page.keyboard.press('Tab');
      await page.keyboard.press('Enter');
      await expect(panel).toBeHidden();
      await expect(toggle).toBeFocused();
      expect(errors).toEqual([]);
    });
  }

  test('agents sit on the map with accessible names, and the top bar counts who needs you', async ({ page }) => {
    await open(page, 'light', 1440);
    await expect(page.getByRole('button', { name: /^Claude Code in .+, waiting for permission$/ }).last()).toBeVisible();
    await expect(page.getByRole('button', { name: /^Codex in .+, finished its turn$/ }).last()).toBeVisible();
    await expect(page.getByRole('button', { name: /^Agents panel, \d+ needs? you$/ })).toBeVisible();
    // Every marker sits wholly inside the map, so focusing one never scrolls it.
    const area = await page.getByRole('application').boundingBox();
    const markers = page.getByRole('group', { name: 'Agents on the map' }).getByRole('button');
    for (const box of await Promise.all((await markers.all()).map((m) => m.boundingBox()))) {
      expect(box && area).toBeTruthy();
      if (!box || !area) continue;
      expect(box.x).toBeGreaterThanOrEqual(area.x);
      expect(box.y).toBeGreaterThanOrEqual(area.y);
      expect(box.x + box.width).toBeLessThanOrEqual(area.x + area.width);
      expect(box.y + box.height).toBeLessThanOrEqual(area.y + area.height);
    }
    // A marker is a button: Enter on it opens the inbox at its session.
    const marker = page.getByRole('button', { name: /^Claude Code in .+, waiting for permission$/ }).last();
    await marker.focus();
    await page.keyboard.press('Enter');
    const panel = page.getByRole('complementary', { name: 'Agents' });
    await expect(panel).toBeVisible();
    await expect(panel.getByRole('tab', { name: /Inbox/ })).toBeFocused();
    const scrolled = await page.getByRole('application').evaluate((el) => el.scrollTop + el.scrollLeft);
    expect(scrolled).toBe(0);
    await page.screenshot({ path: 'test-results/markers.png' });
  });

  for (const scheme of ['light', 'dark'] as const) {
    test(`the AI share lens shows its key and how it is measured in ${scheme}`, async ({ page }) => {
      await open(page, scheme, 1440);
      await page.getByRole('application').focus();
      await page.keyboard.press('2');
      await expect(page.getByRole('button', { name: 'AI share' })).toHaveAttribute('aria-pressed', 'true');
      const legend = page.getByRole('group', { name: 'Legend' });
      for (const word of ['Agent', 'Agent, then a person', 'Person', 'Unknown']) {
        await expect(legend.getByText(word, { exact: true })).toBeVisible();
      }
      await legend.getByRole('button', { name: "How it's measured" }).click();
      await expect(legend).toContainText('never counted as human');
      await page.waitForTimeout(400);
      await page.screenshot({ path: `test-results/ai-share-${scheme}.png` });
      await page.keyboard.press('1');
      await expect(page.getByRole('button', { name: 'Changes' })).toHaveAttribute('aria-pressed', 'true');
    });
  }
});
