// What only a browser can say about the budgets in docs/plan/06-git-client.md:
// how long a 5,000-line diff takes to show, and whether it scrolls smoothly.
// The numbers are in the job's log. And long lines, which the same drawing
// has to keep readable.
import { expect, test, type Page } from '@playwright/test';
import { Scratch, token } from './scratch.ts';

test.skip(!token, 'set BRAID_TOKEN to run against a live daemon');
test.setTimeout(90_000);

const LINES = 5000;
const lab = new Scratch();

test.beforeAll(async ({ request }) => {
  lab.repo('long', { 'a.ts': 'export const a = 1;\n' });
  const rows = Array.from({ length: LINES }, (_, i) => `export const token${i + 1} = compute('value-${i + 1}', ${i % 7}); // ${i % 3 ? 'one' : 'another'}`);
  lab.commit('long', 'Generate the palette', { 'palette.ts': `${rows.join('\n')}\n` });
  lab.commit('long', 'A small one', { 'a.ts': 'export const a = 2;\n' });
  const wide = (word: string): string => Array.from({ length: 40 }, (_, i) => (i === 9 ? `const long = '${word.repeat(60)}';` : `const short${i} = ${i};`)).join('\n');
  lab.repo('wide', { 'b.ts': wide('before-') });
  lab.write('wide/b.ts', wide('after-').replace('short30 = 30', 'short30 = 31'));
  await lab.add(request);
});

test.afterAll(async ({ request }) => {
  await lab.forget(request);
});

interface Took {
  /** From the click to the first rows painted, and to all of them. */
  first: number;
  all: number;
  /** The longest frame while the rest is drawn. */
  longest: number;
  /** Frames of a scroll through all of it. */
  frame: number;
  p95: number;
}

async function measure(page: Page, row: string): Promise<Took> {
  return page.evaluate(
    async ({ row, lines }) => {
      const wait = (ms: number): Promise<void> => new Promise((r) => setTimeout(r, ms));
      /** The next frame, once it is painted. */
      const frame = (): Promise<number> =>
        new Promise((done) =>
          requestAnimationFrame(() => {
            const c = new MessageChannel();
            c.port1.onmessage = () => done(performance.now());
            c.port2.postMessage(0);
          }),
        );
      const commit = (subject: string): HTMLElement => {
        const at = [...document.querySelectorAll<HTMLElement>('.commits [role="option"]')].find((o) => o.textContent?.includes(subject));
        if (!at) throw new Error(`no commit ${subject}`);
        return at;
      };
      const body = (): HTMLElement | null => document.querySelector('[aria-label^="Diff of palette.ts"]');
      commit('A small one').click();
      while (body()) await wait(20);
      await wait(300);

      const start = performance.now();
      commit('Generate the palette').click();
      let first = 0;
      let last = start;
      let longest = 0;
      for (;;) {
        const now = await frame();
        const n = body()?.querySelectorAll(row).length ?? 0;
        if (n && first) longest = Math.max(longest, now - last);
        if (n && !first) first = now - start;
        last = now;
        if (n >= lines) break;
        if (now - start > 20_000) throw new Error(`${n} rows after 20 s`);
      }
      const all = last - start;

      const el = body() as HTMLElement;
      const took: number[] = [];
      const step = (el.scrollHeight - el.clientHeight) / 150;
      let before = await frame();
      for (let i = 1; i <= 150; i++) {
        el.scrollTop = step * i;
        const now = await frame();
        took.push(now - before);
        before = now;
      }
      took.sort((a, b) => a - b);
      return { first, all, longest, frame: took[75] as number, p95: took[142] as number };
    },
    { row, lines: LINES },
  );
}

for (const [name, row] of [
  ['Inline', '.line'],
  ['Side by side', '.srow'],
] as const) {
  test(`a 5,000-line diff shows at once and scrolls smoothly: ${name}`, async ({ page }) => {
    await lab.open(page, 'light');
    await page.getByRole('application').focus();
    await page.keyboard.press('g');
    await page.keyboard.press('r');
    await expect(page.getByRole('listbox', { name: 'Commits', exact: true }).getByRole('option').first()).toBeVisible({ timeout: 15_000 });
    // A diff's own choice of layout, made on the small one.
    await page.getByRole('button', { name, exact: true }).click();

    const runs: Took[] = [];
    for (let i = 0; i < 3; i++) runs.push(await measure(page, row));
    const best = (of: (t: Took) => number): number => Math.round(Math.min(...runs.map(of)) * 10) / 10;
    const at = { first: best((t) => t.first), all: best((t) => t.all), longest: best((t) => t.longest), frame: best((t) => t.frame), p95: best((t) => t.p95) };
    console.log(`${name}: first rows ${at.first} ms, all ${LINES} ${at.all} ms, longest frame ${at.longest} ms; scrolling: median frame ${at.frame} ms, p95 ${at.p95} ms`);
    // A runner without a graphics card shares its few cores with the daemon
    // and the browser: there this only finds what got a lot slower.
    expect(at.first).toBeLessThan(process.env.CI ? 400 : 200);
    // 60 frames a second, give or take the clock.
    expect(at.frame).toBeLessThan(18);
  });
}

test('long lines never cover each other, and the hunk buttons stay in view', async ({ page }) => {
  await lab.open(page, 'dark');
  await page.getByRole('application').focus();
  await page.keyboard.press('g');
  await page.keyboard.press('r');
  await page.getByRole('tablist', { name: 'Repos in this workspace' }).getByRole('tab', { name: /^wide\b/ }).click();
  await page.keyboard.press('g');
  await page.keyboard.press('c');
  const diff = page.getByRole('region', { name: /^Diff of b\.ts/ });
  await expect(diff).toBeVisible({ timeout: 15_000 });

  // Side by side, each side keeps to its half: what doesn't fit wraps.
  await page.getByRole('button', { name: 'Side by side', exact: true }).click();
  await expect(diff.locator('.srow').first()).toBeVisible();
  expect(await diff.locator('.half .t').evaluateAll((all) => all.filter((t) => t.scrollWidth > t.clientWidth + 1).length)).toBe(0);
  expect(await diff.evaluate((el) => el.scrollWidth - el.clientWidth)).toBe(0);
  await page.screenshot({ path: 'test-results/long-lines-split.png' });

  // Inline they scroll, under headers that don't.
  await page.getByRole('button', { name: 'Inline', exact: true }).click();
  await expect(diff.locator('.line').first()).toBeVisible();
  expect(await diff.evaluate((el) => ((el.scrollLeft = 500), el.scrollLeft))).toBe(500);
  const buttons = diff.getByRole('button', { name: /^Stage hunk/ });
  await expect(buttons).toHaveCount(2);
  for (const b of await buttons.all()) await expect(b).toBeInViewport({ ratio: 1 });
  await page.screenshot({ path: 'test-results/long-lines-inline.png' });
});
