import { describe, expect, it } from 'vitest';
import { hunkTokens, langFor, layer, tokenize, tokenizeBlock, tokenizeLines, type Tok } from '../src/lib/repo/syntax.ts';

/** The text of tokens of one kind. */
const of = (toks: Tok[], kind: Tok['kind']): string[] => toks.filter((t) => t.kind === kind).map((t) => t.text);
const line = (lang: Parameters<typeof tokenize>[0], text: string): Tok[] => tokenize(lang, text).toks;
const joined = (toks: Tok[]): string => toks.map((t) => t.text).join('');

describe('languages', () => {
  it('come from extensions and a few names', () => {
    expect(langFor('src/app.tsx')).toBe('js');
    expect(langFor('crates/x/src/lib.rs')).toBe('rust');
    expect(langFor('a/b.PY')).toBe('py');
    expect(langFor('ui/App.svelte')).toBe('html');
    expect(langFor('Dockerfile')).toBe('sh');
    expect(langFor('Cargo.lock')).toBe('toml');
    expect(langFor('Main.kt')).toBe('clike');
    expect(langFor('LICENSE')).toBeNull();
  });
});

describe('the scanner', () => {
  it('keeps every character, in order', () => {
    const src = 'const total = items.reduce((n, i) => n + i.price * 2, 0); // sum';
    expect(joined(line('js', src))).toBe(src);
  });

  it('reads JS keywords, strings, numbers and comments', () => {
    const t = line('js', "export const a = 'x' + `y` + 0x1f; // done");
    expect(of(t, 'kw')).toEqual(['export', 'const']);
    expect(of(t, 'str').join('|')).toContain("'x'");
    expect(of(t, 'num')).toEqual(['0x1f']);
    expect(of(t, 'com')).toEqual(['// done']);
  });

  it('keeps escaped quotes inside strings and comment marks inside strings', () => {
    const t = line('js', 'const s = "a \\"//\\" b"; x');
    expect(of(t, 'str')).toEqual(['"a \\"//\\" b"']);
    expect(of(t, 'com')).toEqual([]);
  });

  it('carries block comments and template strings across lines', () => {
    const toks = tokenizeLines('js', ['/** Doc', ' * more', ' */', 'let x = `a', 'b` + 1']);
    expect(toks[0]?.[0]?.kind).toBe('com');
    expect(toks[1]?.[0]?.kind).toBe('com');
    expect(toks[2]?.[0]?.kind).toBe('com');
    expect(of(toks[3] ?? [], 'kw')).toEqual(['let']);
    expect(toks[4]?.[0]).toEqual({ text: 'b`', kind: 'str' });
    expect(of(toks[4] ?? [], 'num')).toEqual(['1']);
  });

  it('tells Rust lifetimes from chars and reads raw strings', () => {
    const t = line('rust', "fn f<'a>(c: char) -> &'a str { let x = 'z'; r#\"raw \"q\"\"# }");
    expect(of(t, 'str')).toEqual(["'z'", 'r#"raw "q""#']);
    expect(of(t, 'kw')).toContain('fn');
  });

  it('reads Python triple strings across lines and hash comments', () => {
    const toks = tokenizeLines('py', ['def f():', '    """Doc', '    still doc"""', '    return None  # nothing']);
    expect(of(toks[0] ?? [], 'kw')).toEqual(['def']);
    expect(toks[1]?.some((t) => t.kind === 'str')).toBe(true);
    expect(toks[2]?.[0]?.kind).toBe('str');
    expect(of(toks[3] ?? [], 'com')).toEqual(['# nothing']);
    expect(of(toks[3] ?? [], 'num')).toEqual(['None']);
  });

  it('keeps apostrophes in words out of strings in shell', () => {
    const t = line('sh', "echo don't # it's fine");
    expect(of(t, 'str')).toEqual([]);
    expect(of(t, 'com')).toEqual(["# it's fine"]);
    expect(of(line('sh', 'curl https://x.test/a#frag'), 'com')).toEqual([]);
  });

  it('reads SQL keywords in any case', () => {
    expect(of(line('sql', "SELECT id FROM t where x = 'a' -- c"), 'kw')).toEqual(['SELECT', 'FROM', 'where']);
  });

  it('reads JSON keys apart from values', () => {
    const t = line('json', '  "name": "braid", "n": 3, "ok": true');
    expect(of(t, 'kw')).toEqual(['"name"']);
    expect(of(t, 'num')).toEqual(['3', 'true']);
  });

  it('reads YAML and TOML keys, and TOML tables', () => {
    expect(of(line('yaml', '  runs-on: ubuntu-latest # x'), 'kw')).toEqual(['runs-on']);
    expect(of(line('yaml', '- name: Build'), 'kw')).toEqual(['name']);
    expect(of(line('toml', '[workspace.dependencies]'), 'kw')).toEqual(['[workspace.dependencies]']);
    expect(of(line('toml', 'serde = { version = "1" }'), 'kw')).toEqual(['serde']);
  });

  it('reads Markdown headings, inline code and fences', () => {
    expect(of(line('md', '## Keys'), 'kw')).toEqual(['## Keys']);
    expect(of(line('md', 'Run `braid open` now'), 'str')).toEqual(['`braid open`']);
    const toks = tokenizeLines('md', ['```bash', 'cargo test', '```', 'after']);
    expect(toks[1]?.[0]?.kind).toBe('str');
    expect(toks[3]?.[0]?.kind).toBe(null);
  });

  it('reads HTML tags, attribute values and comments', () => {
    const t = line('html', '<a href="/x">hi</a> <!-- note -->');
    expect(of(t, 'kw')).toEqual(['<a', '</a']);
    expect(of(t, 'str')).toEqual(['"/x"']);
    expect(of(t, 'com')).toEqual(['<!-- note -->']);
  });

  it('reads CSS at-rules, hex colours and units', () => {
    const t = line('css', '@media (min-width: 40rem) { color: #fff !important; }');
    expect(of(t, 'kw')).toEqual(['@media', '!important']);
    expect(of(t, 'num')).toEqual(['40rem', '#fff']);
  });

  it('leaves unknown languages and very long lines plain', () => {
    expect(line(null, 'a = "b"')).toEqual([{ text: 'a = "b"', kind: null }]);
    const long = 'x'.repeat(3000);
    expect(line('js', long)).toEqual([{ text: long, kind: null }]);
  });

  it('keeps line breaks in blocks', () => {
    expect(joined(tokenizeBlock('js', 'let a = 1;\nlet b = 2;'))).toBe('let a = 1;\nlet b = 2;');
  });
});

describe('diff lines', () => {
  it('follow each side through a hunk', () => {
    const toks = hunkTokens('js', [
      { k: '-', t: '/* old' },
      { k: '+', t: 'const a = 1;' },
      { k: '-', t: 'still old */' },
      { k: ' ', t: 'let b;' },
    ]);
    expect(toks[0]?.[0]?.kind).toBe('com');
    expect(of(toks[1] ?? [], 'kw')).toEqual(['const']);
    expect(toks[2]?.[0]?.kind).toBe('com');
    expect(of(toks[3] ?? [], 'kw')).toEqual(['let']);
  });

  it('lay word-diff marks over syntax without losing text', () => {
    const toks = line('js', 'const total = 2;');
    const spans = [
      { text: 'const ', changed: false },
      { text: 'total', changed: true },
      { text: ' = 2;', changed: false },
    ];
    const p = layer(toks, spans);
    expect(p.map((x) => x.text).join('')).toBe('const total = 2;');
    expect(p.find((x) => x.changed)?.text).toBe('total');
    expect(p.find((x) => x.kind === 'kw')?.text).toBe('const');
    expect(p.find((x) => x.kind === 'num')?.text).toBe('2');
  });

  it('scan a 5,000-line diff quickly', () => {
    const lines = Array.from({ length: 5000 }, (_, i) => ({ k: i % 3 ? '+' : ' ', t: `  const value${i} = compute("${i}", ${i}); // line ${i}` }));
    const t0 = performance.now();
    hunkTokens('js', lines);
    expect(performance.now() - t0).toBeLessThan(500);
  });
});
