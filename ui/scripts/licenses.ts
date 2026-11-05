// The npm half of the licence gate (ADR-010): everything the UI ships must
// carry an allowed licence, nothing may be copyleft, and tldraw and
// @cosmograph/* are banned by name, shipped or not.
import { execFileSync } from 'node:child_process';

type Listing = Record<string, { name: string; versions: string[] }[]>;

const SHIPPED_OK = new Set([
  'MIT',
  'ISC',
  'Apache-2.0',
  'BSD-2-Clause',
  'BSD-3-Clause',
  '0BSD',
  'OFL-1.1',
  'CC0-1.0',
  'Unlicense',
  'MIT OR Apache-2.0',
  'Apache-2.0 OR MIT',
  '(MIT OR Apache-2.0)',
]);
const COPYLEFT = /\b(A?GPL|LGPL|EUPL|SSPL|CC-BY-NC|CC-BY-SA)\b/i;
const BANNED = (name: string) => name === 'tldraw' || name.startsWith('@tldraw/') || name.startsWith('@cosmograph/');

function list(prod: boolean): Listing {
  const args = ['licenses', 'list', '--json', ...(prod ? ['--prod'] : [])];
  const out = execFileSync('pnpm', args, { cwd: new URL('..', import.meta.url), encoding: 'utf8' });
  return JSON.parse(out) as Listing;
}

const problems: string[] = [];
for (const [licence, pkgs] of Object.entries(list(true))) {
  if (!SHIPPED_OK.has(licence)) {
    for (const p of pkgs) problems.push(`${p.name}@${p.versions.join(',')} ships under ${licence}`);
  }
}
for (const [licence, pkgs] of Object.entries(list(false))) {
  for (const p of pkgs) {
    if (COPYLEFT.test(licence)) problems.push(`${p.name} is ${licence} (copyleft)`);
    if (BANNED(p.name)) problems.push(`${p.name} is banned (ADR-010)`);
  }
}

if (problems.length) {
  console.error(`Licence gate failed:\n  ${problems.join('\n  ')}`);
  process.exit(1);
}
console.log('Licence gate: ok');
