// Writes src/styles/tokens.css from docs/design/tokens.json.
import { readFileSync, writeFileSync } from 'node:fs';
import { render, type Tokens } from './tokens-render.ts';

const source = new URL('../../docs/design/tokens.json', import.meta.url);
const target = new URL('../src/styles/tokens.css', import.meta.url);
const tokens = JSON.parse(readFileSync(source, 'utf8')) as Tokens;
const css = render(tokens);
let current = '';
try {
  current = readFileSync(target, 'utf8');
} catch {
  // First run.
}
if (current !== css) writeFileSync(target, css);
