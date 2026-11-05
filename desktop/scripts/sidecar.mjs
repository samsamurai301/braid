// Copies the release braidd into src-tauri/binaries/ under the name Tauri
// expects for a sidecar (braidd-<target triple>). Build braidd first:
//   cargo build --release -p braidd
import { execFileSync } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync } from 'node:fs';

const triple = /host: (\S+)/.exec(execFileSync('rustc', ['-vV'], { encoding: 'utf8' }))?.[1];
if (!triple) throw new Error('Can’t read the Rust host triple from `rustc -vV`.');
const ext = process.platform === 'win32' ? '.exe' : '';
const from = new URL(`../../target/release/braidd${ext}`, import.meta.url);
if (!existsSync(from)) {
  console.error('No release braidd. Run `cargo build --release -p braidd` first.');
  process.exit(1);
}
const dir = new URL('../src-tauri/binaries/', import.meta.url);
mkdirSync(dir, { recursive: true });
copyFileSync(from, new URL(`braidd-${triple}${ext}`, dir));
console.log(`sidecar: braidd-${triple}${ext}`);
