// The Repository view (ADR-013) on Braid's own repo, read-only: it never
// stages, commits or moves a ref here. Runs against a live daemon, like
// map.spec.ts: set BRAID_TOKEN (and BRAID_URL if not the default).
import { expect, test, type Page } from '@playwright/test';

const token = process.env.BRAID_TOKEN ?? '';

async function open(page: Page, scheme: 'light' | 'dark'): Promise<string[]> {
  const errors: string[] = [];
  page.on('pageerror', (e) => errors.push(e.message));
  await page.emulateMedia({ colorScheme: scheme });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.addInitScript((t) => sessionStorage.setItem('braid.token', t), token);
  await page.goto('/app/');
  await expect(page.locator('.map canvas').first()).toBeVisible();
  await expect(page.locator('.totals')).toContainText('changed in 24 h', { timeout: 15_000 });
  return errors;
}

test.skip(!token, 'set BRAID_TOKEN to run against a live daemon');
// It walks many views in one go; slow CI machines need the room.
test.setTimeout(60_000);

/** What the open dialog shows, for failure messages. */
async function paletteState(page: Page): Promise<unknown> {
  return page.evaluate(() => {
    const d = document.querySelector('dialog[open]');
    const input = d?.querySelector('input');
    return {
      open: !!d,
      name: d?.getAttribute('aria-label') ?? null,
      value: input instanceof HTMLInputElement ? input.value : null,
      options: [...(d?.querySelectorAll('[role="option"]') ?? [])].slice(0, 30).map((o) => o.textContent?.trim()),
      focus: document.activeElement?.outerHTML.slice(0, 120) ?? null,
    };
  });
}

for (const scheme of ['light', 'dark'] as const) {
  test(`the repository view reads history by keyboard in ${scheme}`, async ({ page }) => {
    const errors = await open(page, scheme);
    await page.getByRole('application').focus();

    // g r opens the git client beside the map.
    await page.keyboard.press('g');
    await page.keyboard.press('r');
    await expect(page.getByRole('group', { name: 'View', exact: true }).getByRole('button', { name: 'Repository', exact: true })).toHaveAttribute(
      'aria-pressed',
      'true',
    );
    const commits = page.getByRole('listbox', { name: 'Commits', exact: true });
    await expect(commits.getByRole('option').first()).toBeVisible({ timeout: 15_000 });
    await expect(page.getByRole('tablist', { name: 'Repos in this workspace', exact: true }).getByRole('tab').first()).toBeVisible();
    await expect(page.getByRole('tree', { name: 'Branches, remotes, tags and more', exact: true })).toBeVisible();
    // The graph column is drawn.
    await expect(page.locator('.commits svg.graph circle').first()).toBeVisible();

    // Arrow onto the newest commit: its details and a file's diff show.
    await commits.focus();
    await page.keyboard.press('ArrowDown');
    await expect(commits.getByRole('option', { selected: true })).toHaveCount(1);
    const details = page.getByRole('region', { name: /^Commit [0-9a-f]{7}$/ });
    await expect(details).toBeVisible();
    await expect(details.getByRole('heading', { level: 2 })).not.toBeEmpty();
    await expect(page.getByRole('region', { name: /^Changes in / }).or(page.getByText('This commit changes no files.'))).toBeVisible({
      timeout: 15_000,
    });
    // A file in a language Braid knows shows highlighted tokens.
    const shown = ((await page.locator('.diff .bar .path').first().textContent()) ?? '').trim();
    if (/\.(ya?ml|tsx?|jsx?|rs|json|toml|md|css|svelte|html|sh)$/.test(shown)) {
      await expect(page.locator('.diff .tk-kw, .diff .tk-str, .diff .tk-com, .diff .tk-num').first()).toBeVisible();
    }
    await page.waitForTimeout(400);
    await page.screenshot({ path: `test-results/repo-history-${scheme}.png` });

    // Space looks at it without leaving the list; Escape closes the look.
    await page.keyboard.press('Space');
    await expect(page.getByRole('dialog', { name: /^Quick look at / })).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(page.getByRole('dialog', { name: /^Quick look at / })).toBeHidden();

    // g c: local changes, with the commit box.
    await page.keyboard.press('g');
    await page.keyboard.press('c');
    await expect(page.getByRole('region', { name: 'Local changes', exact: true })).toBeVisible();
    await expect(page.getByRole('form', { name: 'Commit', exact: true })).toBeVisible();
    await expect(page.getByRole('listbox', { name: 'Unstaged files', exact: true })).toBeVisible();
    await expect(page.getByRole('listbox', { name: 'Staged files', exact: true })).toBeVisible();
    await page.waitForTimeout(300);
    await page.screenshot({ path: `test-results/repo-changes-${scheme}.png` });

    // The palette offers git actions here.
    await page.keyboard.press(process.platform === 'darwin' ? 'Meta+k' : 'Control+k');
    const palette = page.getByRole('dialog', { name: 'Git actions', exact: true });
    await expect(palette).toBeVisible();
    await expect(palette.getByRole('option', { name: /^Fetch/ }).first()).toBeVisible();
    // Merges can be collapsed from here (nothing is collapsed on a fresh run).
    const field = palette.getByRole('combobox');
    await expect(field).toBeFocused();
    await field.fill('merges');
    await expect(palette.getByRole('option', { name: 'Collapse all merges', exact: true })).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(palette).toBeHidden();
    // Focus came back to the view, not left on the palette's hidden field,
    // where every key would count as typing.
    await expect
      .poll(
        () =>
          page.evaluate(() => {
            const a = document.activeElement;
            if (!a) return 'nothing';
            const role = a.getAttribute('role');
            return `${a.tagName.toLowerCase()}${role ? `[role=${role}]` : ''}${a.closest('dialog') ? ' in a dialog' : ''}`;
          }),
        { message: 'where focus went when the palette closed', timeout: 2_000 },
      )
      .not.toContain('in a dialog');

    // Statistics, from the palette: a commit count shows.
    await page.keyboard.press(process.platform === 'darwin' ? 'Meta+k' : 'Control+k');
    await expect(palette).toBeVisible();
    const search = palette.getByRole('combobox');
    await expect(search).toBeFocused();
    await search.fill('Repository statistics');
    await expect(search).toHaveValue('Repository statistics');
    await expect(palette.getByRole('option', { name: 'Repository statistics', exact: true }))
      .toBeVisible()
      .catch(async (e: unknown) => {
        // Say what the palette showed instead, so a failure explains itself.
        console.log('palette state:', JSON.stringify(await paletteState(page)), 'page errors:', JSON.stringify(errors));
        throw e;
      });
    await page.keyboard.press('Enter');
    await expect(page.getByRole('region', { name: /^Statistics for / })).toBeVisible();
    await expect(page.getByTestId('stats-commits')).toHaveText(/^\d[\d,]*$/, { timeout: 15_000 });
    await page.waitForTimeout(300);
    await page.screenshot({ path: `test-results/repo-stats-${scheme}.png` });

    // g m: back to the map.
    await page.keyboard.press('g');
    await page.keyboard.press('m');
    await expect(page.getByRole('group', { name: 'View', exact: true }).getByRole('button', { name: 'Map', exact: true })).toHaveAttribute(
      'aria-pressed',
      'true',
    );
    await expect(page.getByRole('listbox', { name: 'Commits', exact: true })).toBeHidden();

    expect(errors).toEqual([]);
  });
}
