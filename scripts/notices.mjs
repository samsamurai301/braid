// Writes the licence notices of everything a release ships: the Rust crates
// linked into braid, braidd and the desktop app, and the npm packages and
// fonts inside the UI. Needs `pnpm --dir ui install` first.
//   node scripts/notices.mjs <output file> [target triple]
import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('..', import.meta.url));
const out = process.argv[2];
if (!out) {
  console.error('Usage: node scripts/notices.mjs <output file> [target triple]');
  process.exit(1);
}
const target =
  process.argv[3] ?? /host: (\S+)/.exec(execFileSync('rustc', ['-vV'], { encoding: 'utf8' }))?.[1];

/** name@version → { licence, source, texts } */
const found = new Map();

function texts(dir) {
  return readdirSync(dir, { withFileTypes: true })
    .filter((e) => e.isFile() && /^(licen[cs]e|copying|notice|copyright|unlicense)/i.test(e.name))
    .map((e) => readFileSync(join(dir, e.name), 'utf8').trim())
    .filter(Boolean);
}

function crates(manifest, roots) {
  const json = execFileSync(
    'cargo',
    ['metadata', '--locked', '--format-version', '1', '--filter-platform', target, '--manifest-path', join(root, manifest)],
    { encoding: 'utf8', maxBuffer: 256 * 1024 * 1024 },
  );
  const meta = JSON.parse(json);
  const packages = new Map(meta.packages.map((p) => [p.id, p]));
  const nodes = new Map(meta.resolve.nodes.map((n) => [n.id, n]));
  const queue = meta.packages.filter((p) => !p.source && roots.includes(p.name)).map((p) => p.id);
  if (queue.length !== roots.length) throw new Error(`${manifest}: expected ${roots.join(', ')}`);
  const seen = new Set(queue);
  while (queue.length) {
    const id = queue.pop();
    const p = packages.get(id);
    // Braid's own crates have no source; their licences ship beside this file.
    if (p.source) {
      found.set(`${p.name}@${p.version}`, {
        licence: p.license ?? 'see the text below',
        source: p.repository ?? `https://crates.io/crates/${p.name}`,
        texts: texts(dirname(p.manifest_path)),
      });
    }
    for (const d of nodes.get(id).deps) {
      // Build and test dependencies aren't in the binaries.
      if (!seen.has(d.pkg) && d.dep_kinds.some((k) => k.kind === null)) {
        seen.add(d.pkg);
        queue.push(d.pkg);
      }
    }
  }
}

function npm() {
  const ui = JSON.parse(readFileSync(join(root, 'ui/package.json'), 'utf8'));
  // Svelte is a dev dependency, but its runtime is compiled into the UI.
  for (const name of [...Object.keys(ui.dependencies), 'svelte']) {
    const dir = join(root, 'ui/node_modules', name);
    if (!existsSync(dir)) throw new Error(`${name} isn't installed. Run pnpm --dir ui install.`);
    const p = JSON.parse(readFileSync(join(dir, 'package.json'), 'utf8'));
    found.set(`${p.name}@${p.version}`, {
      licence: p.license,
      source: `https://www.npmjs.com/package/${p.name}`,
      texts: texts(dir),
    });
  }
}

crates('Cargo.toml', ['braidd', 'braid-cli']);
crates('desktop/src-tauri/Cargo.toml', ['braid-desktop']);
npm();

const parts = [
  'Third-party software in Braid\n\nBraid includes the packages below. Each is listed with its licence, where it\ncomes from, and the notices its authors ship with it.',
];
let bare = 0;
for (const [id, f] of [...found].sort(([a], [b]) => (a < b ? -1 : 1))) {
  if (!f.texts.length) bare++;
  const body = f.texts.length ? f.texts.join('\n\n') : '(The package ships no licence file.)';
  parts.push(`${'='.repeat(78)}\n${id}\nLicence: ${f.licence}\nSource: ${f.source}\n\n${body}`);
}
writeFileSync(out, `${parts.join('\n\n')}\n`);
console.log(`notices: ${found.size} packages for ${target}, ${bare} without a licence file`);
