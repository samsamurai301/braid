// Fails the build when the first download (HTML, JS, CSS and the fonts the
// CSS references) passes 500 KB gzipped (docs/plan/03-architecture.md).
import { readFileSync } from 'node:fs';
import { gzipSync } from 'node:zlib';

const BUDGET = 500 * 1024;
const dist = new URL('../dist/', import.meta.url);
const read = (rel: string) => readFileSync(new URL(rel, dist));

const html = read('index.html').toString();
const assets = new Set([...html.matchAll(/(?:src|href)="\/app\/([^"]+)"/g)].map((m) => m[1] ?? ''));
for (const css of [...assets].filter((a) => a.endsWith('.css'))) {
  for (const m of read(css).toString().matchAll(/url\(\/app\/([^)]+\.woff2)\)/g)) assets.add(m[1] ?? '');
}

let total = gzipSync(read('index.html')).length;
const rows: string[] = [];
for (const a of [...assets].filter(Boolean).sort()) {
  const bytes = read(a);
  // Fonts are already compressed; everything else is served gzipped.
  const size = a.endsWith('.woff2') ? bytes.length : gzipSync(bytes, { level: 9 }).length;
  total += size;
  rows.push(`${(size / 1024).toFixed(1).padStart(7)} KB  ${a}`);
}
console.log(rows.join('\n'));
console.log(`${(total / 1024).toFixed(1).padStart(7)} KB  total (budget ${BUDGET / 1024} KB)`);
if (total > BUDGET) process.exit(1);
