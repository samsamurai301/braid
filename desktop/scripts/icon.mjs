// Renders icons/source.png (1024 px): the Braid mark from docs/plan/04-design.md,
// in its light-surface colours from tokens.json, on a rounded tile.
// Then derives the macOS and Linux icons from it and drops the rest.
import { execFileSync } from 'node:child_process';
import { readdirSync, readFileSync, rmSync } from 'node:fs';
import { createRequire } from 'node:module';

const require = createRequire(new URL('../../ui/package.json', import.meta.url));
const { chromium } = require('@playwright/test');
const tokens = JSON.parse(readFileSync(new URL('../../docs/design/tokens.json', import.meta.url), 'utf8'));
const light = (name) => tokens.color.tokens.find((t) => t.name === name).value.light;

const strand = (d, colour) =>
  `<path d="${d}" fill="none" stroke="${colour}" stroke-width="2" stroke-linecap="round"/>`;
const html = `<body style="margin:0;background:transparent">
<div style="width:1024px;height:1024px;display:grid;place-items:center">
  <div style="width:824px;height:824px;border-radius:184px;background:${light('surface-raised')};
              box-shadow:inset 0 0 0 4px ${light('line')};display:grid;place-items:center">
    <svg width="616" height="448" viewBox="0 0 22 16">
      ${strand('M1 8 C6 0, 10 16, 15 8 S 21 2, 21 2', light('human'))}
      ${strand('M1 8 C6 16, 10 0, 15 8 S 21 14, 21 14', light('ai'))}
    </svg>
  </div>
</div></body>`;

const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1024, height: 1024 } });
await page.setContent(html);
await page.screenshot({ path: new URL('../icons/source.png', import.meta.url).pathname, omitBackground: true });
await browser.close();
execFileSync('pnpm', ['exec', 'tauri', 'icon', 'icons/source.png', '-o', 'src-tauri/icons'], { stdio: 'inherit' });
const keep = new Set(['32x32.png', '128x128.png', '128x128@2x.png', 'icon.icns', 'icon.png']);
const dir = new URL('../src-tauri/icons/', import.meta.url);
for (const f of readdirSync(dir)) if (!keep.has(f)) rmSync(new URL(f, dir), { recursive: true });
console.log('icons: source.png and', [...keep].join(', '));
