// What a screenshot would show and no other test measured: the Repository
// view's main areas take the free space, whatever optional parts are there.
// Read-only, against a live daemon, like repo.spec.ts.
import { expect, test, type Locator, type Page } from '@playwright/test';

const token = process.env.BRAID_TOKEN ?? '';
test.skip(!token, 'set BRAID_TOKEN to run against a live daemon');

async function box(l: Locator): Promise<{ x: number; y: number; width: number; height: number }> {
  const b = await l.boundingBox();
  if (!b) throw new Error('nothing drawn');
  return b;
}

async function openRepo(page: Page): Promise<void> {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.addInitScript((t) => sessionStorage.setItem('braid.token', t), token);
  await page.goto('/app/');
  await page.getByRole('group', { name: 'View', exact: true }).getByRole('button', { name: 'Repository', exact: true }).click();
  await expect(page.getByRole('listbox', { name: 'Commits', exact: true }).getByRole('option').first()).toBeVisible({ timeout: 15_000 });
}

test('the repository view fills the window', async ({ page }) => {
  await openRepo(page);
  const view = await box(page.locator('.repo-view'));
  const main = await box(page.locator('.repo-view > .body > .main'));
  const status = await box(page.locator('.repo-view > .status'));
  // Tabs above and the status line below, and nothing else left over.
  expect(main.height).toBeGreaterThan(view.height * 0.85);
  expect(Math.abs(status.y + status.height - (view.y + view.height))).toBeLessThan(2);

  // The commit list scrolls inside its own half, with the filters shut or open.
  const list = page.locator('.commits');
  const scroller = page.locator('.commits .scroller');
  const inside = async (): Promise<void> => {
    const a = await box(list);
    const b = await box(scroller);
    expect(b.height).toBeGreaterThan(80);
    expect(b.y + b.height).toBeLessThanOrEqual(a.y + a.height + 1);
  };
  await inside();
  // It opens on a commit, so the lower half isn't empty.
  await expect(page.getByRole('region', { name: /^Commit [0-9a-f]{7}$/ })).toBeVisible();
  await page.getByRole('button', { name: 'Filters' }).click();
  await inside();
  await page.getByRole('button', { name: 'Filters' }).click();
});

test('the commit you are on looks like a commit, not a table heading', async ({ page }) => {
  await openRepo(page);
  const head = page.locator('.commits .row.head .text');
  await expect(head).toHaveCount(1);
  await expect(head).toHaveCSS('text-transform', 'none');
});

test('added, removed and unchanged code lines up', async ({ page }) => {
  await openRepo(page);
  const commits = page.getByRole('listbox', { name: 'Commits', exact: true });
  await commits.focus();
  await page.keyboard.press('ArrowDown');
  await expect(page.locator('.diff .line .t').first()).toBeVisible({ timeout: 15_000 });
  const lefts = await page.locator('.diff .line .t').evaluateAll((els) => [...new Set(els.map((e) => Math.round(e.getBoundingClientRect().x)))]);
  expect(lefts).toHaveLength(1);
});

test('a banner that stays takes its own room, and gives it back', async ({ page }) => {
  await page.route('**/v1/git', (r) => r.fulfill({ json: { version: '2.30.1', problem: 'Braid needs git 2.38 or later, and this machine has 2.30.1.' } }));
  await openRepo(page);
  const banner = page.getByRole('alert').filter({ hasText: 'Braid needs git 2.38' });
  await expect(banner).toBeVisible();
  const view = page.locator('.repo-view');
  const at = await box(banner);
  // It lay on the tabs and the git buttons.
  await expect.poll(async () => (await box(view)).y).toBeGreaterThanOrEqual(at.y + at.height - 1);
  await banner.getByRole('button', { name: 'Hide', exact: true }).click();
  await expect(banner).toBeHidden();
  await expect.poll(async () => (await box(view)).y).toBeLessThanOrEqual(at.y + 1);
});
