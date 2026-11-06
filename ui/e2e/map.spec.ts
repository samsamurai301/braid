import { expect, test, type Page } from '@playwright/test';

const token = process.env.BRAID_TOKEN ?? '';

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
