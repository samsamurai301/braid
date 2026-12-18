// A small syntax highlighter for diffs, blame and conflicts: one scanner
// driven by a spec per language, line by line, carrying a state across
// lines for block comments and multi-line strings. Monochrome by design:
// keywords are bold, strings muted, comments faint and italic, numbers in
// tabular figures; no colours of its own (docs/plan/06-git-client.md).

export type TokKind = 'kw' | 'str' | 'com' | 'num';

export interface Tok {
  text: string;
  kind: TokKind | null;
}

export type Lang =
  | 'js'
  | 'rust'
  | 'py'
  | 'go'
  | 'json'
  | 'css'
  | 'html'
  | 'md'
  | 'sh'
  | 'yaml'
  | 'toml'
  | 'sql'
  | 'clike';

/** Where a line leaves the scanner: inside a block comment, a multi-line
 * string or a fenced code block (the delimiter that ends it), or nowhere. */
export type LexState = string | null;

const EXT: Record<string, Lang> = {
  js: 'js',
  mjs: 'js',
  cjs: 'js',
  jsx: 'js',
  ts: 'js',
  mts: 'js',
  cts: 'js',
  tsx: 'js',
  rs: 'rust',
  py: 'py',
  pyi: 'py',
  go: 'go',
  json: 'json',
  jsonc: 'json',
  json5: 'json',
  css: 'css',
  scss: 'css',
  sass: 'css',
  less: 'css',
  html: 'html',
  htm: 'html',
  svelte: 'html',
  vue: 'html',
  xml: 'html',
  svg: 'html',
  md: 'md',
  markdown: 'md',
  mdx: 'md',
  sh: 'sh',
  bash: 'sh',
  zsh: 'sh',
  fish: 'sh',
  yml: 'yaml',
  yaml: 'yaml',
  toml: 'toml',
  sql: 'sql',
  java: 'clike',
  kt: 'clike',
  kts: 'clike',
  c: 'clike',
  h: 'clike',
  cc: 'clike',
  cpp: 'clike',
  cxx: 'clike',
  hpp: 'clike',
  cs: 'clike',
  swift: 'clike',
  scala: 'clike',
  dart: 'clike',
};

const NAMES: Record<string, Lang> = {
  dockerfile: 'sh',
  makefile: 'sh',
  '.bashrc': 'sh',
  '.zshrc': 'sh',
  '.env': 'sh',
  'cargo.lock': 'toml',
};

/** The language of a path, or null to leave it plain. */
export function langFor(path: string): Lang | null {
  const base = (path.split('/').pop() ?? path).toLowerCase();
  if (NAMES[base]) return NAMES[base] ?? null;
  const dot = base.lastIndexOf('.');
  if (dot < 0) return null;
  return EXT[base.slice(dot + 1)] ?? null;
}

interface Str {
  open: string;
  close: string;
  /** Can run over several lines. */
  multi: boolean;
}

interface Spec {
  keywords: Set<string>;
  constants: Set<string>;
  line: string[];
  block: [string, string][];
  strings: Str[];
  caseless?: boolean;
}

const words = (s: string): Set<string> => new Set(s.split(/\s+/).filter(Boolean));

const C_STR: Str[] = [
  { open: '"', close: '"', multi: false },
  { open: "'", close: "'", multi: false },
];

const SPECS: Record<Exclude<Lang, 'json' | 'md' | 'html'>, Spec> = {
  js: {
    keywords: words(
      'abstract as async await break case catch class const continue debugger declare default delete do else enum export extends finally for from function get if implements import in infer instanceof interface is keyof let namespace new of override private protected public readonly return satisfies set static super switch this throw try type typeof var void while with yield',
    ),
    constants: words('true false null undefined NaN Infinity'),
    line: ['//'],
    block: [['/*', '*/']],
    strings: [{ open: '`', close: '`', multi: true }, ...C_STR],
  },
  rust: {
    keywords: words(
      'as async await break const continue crate dyn else enum extern fn for if impl in let loop match mod move mut pub ref return self Self static struct super trait type unsafe use where while',
    ),
    constants: words('true false None Some Ok Err'),
    line: ['//'],
    block: [['/*', '*/']],
    // `'` only for char literals: stringAt tells them from lifetimes.
    strings: [
      { open: '"', close: '"', multi: true },
      { open: "'", close: "'", multi: false },
    ],
  },
  py: {
    keywords: words(
      'and as assert async await break class continue def del elif else except finally for from global if import in is lambda match nonlocal not or pass raise return try while with yield',
    ),
    constants: words('True False None self cls'),
    line: ['#'],
    block: [],
    strings: [
      { open: '"""', close: '"""', multi: true },
      { open: "'''", close: "'''", multi: true },
      ...C_STR,
    ],
  },
  go: {
    keywords: words(
      'break case chan const continue default defer else fallthrough for func go goto if import interface map package range return select struct switch type var',
    ),
    constants: words('true false nil iota'),
    line: ['//'],
    block: [['/*', '*/']],
    strings: [{ open: '`', close: '`', multi: true }, ...C_STR],
  },
  css: {
    keywords: words('!important from to and not only'),
    constants: words('inherit initial unset none auto'),
    line: ['//'],
    block: [['/*', '*/']],
    strings: C_STR,
  },
  sh: {
    keywords: words(
      'if then else elif fi for while until do done case esac in function return local export readonly declare unset shift exit set source alias select time',
    ),
    constants: words('true false'),
    line: ['#'],
    block: [],
    strings: C_STR,
  },
  yaml: {
    keywords: words(''),
    constants: words('true false null yes no on off ~'),
    line: ['#'],
    block: [],
    strings: C_STR,
  },
  toml: {
    keywords: words(''),
    constants: words('true false inf nan'),
    line: ['#'],
    block: [],
    strings: [
      { open: '"""', close: '"""', multi: true },
      { open: "'''", close: "'''", multi: true },
      ...C_STR,
    ],
  },
  sql: {
    keywords: words(
      'select from where and or not insert into values update set delete create table alter drop index view join left right inner outer full on as group by order having limit offset union all distinct case when then else end primary key foreign references default unique check constraint begin commit rollback transaction with returning is in like between exists',
    ),
    constants: words('true false null'),
    line: ['--'],
    block: [['/*', '*/']],
    strings: [{ open: "'", close: "'", multi: false }, { open: '"', close: '"', multi: false }],
    caseless: true,
  },
  clike: {
    keywords: words(
      'abstract auto bool break case catch char class const continue default delete do double else enum extends extern final finally float for fun func goto if implements import in inline int interface internal let long namespace new object open operator override package private protected public return sealed short signed sizeof static struct super switch template this throw throws try typedef typename union unsigned using val var virtual void volatile when while',
    ),
    constants: words('true false null nullptr NULL nil'),
    line: ['//'],
    block: [['/*', '*/']],
    strings: C_STR,
  },
};

const JSON_SPEC: Spec = {
  keywords: words(''),
  constants: words('true false null'),
  line: ['//'],
  block: [['/*', '*/']],
  strings: [{ open: '"', close: '"', multi: false }],
};

const IDENT_START = /[\p{L}_$@]/u;
const IDENT = /[\p{L}\p{N}_$-]/u;
const NUMBER = /^(?:0[xX][0-9a-fA-F_]+|0[bB][01_]+|0[oO][0-7_]+|\d[\d_]*(?:\.\d[\d_]*)?(?:[eE][+-]?\d+)?)[a-zA-Z%]*/;

/** Appends text, merging with the last token when they're the same kind. */
function push(out: Tok[], text: string, kind: TokKind | null): void {
  if (!text) return;
  const last = out[out.length - 1];
  if (last && last.kind === kind) last.text += text;
  else out.push({ text, kind });
}

/** Scans one line with a spec, from `state`. */
function scan(spec: Spec, lang: Lang, text: string, state: LexState, out: Tok[]): LexState {
  let i = 0;
  // Finish what the previous line left open.
  if (state) {
    const [kind, close] = [state.slice(0, 3) as 'com' | 'str', state.slice(4)];
    const end = text.indexOf(close);
    if (end < 0) {
      push(out, text, kind);
      return state;
    }
    push(out, text.slice(0, end + close.length), kind);
    i = end + close.length;
  }
  const n = text.length;
  while (i < n) {
    const rest = text.slice(i);
    // Block comments.
    const block = spec.block.find(([open]) => rest.startsWith(open));
    if (block) {
      const end = text.indexOf(block[1], i + block[0].length);
      if (end < 0) {
        push(out, rest, 'com');
        return `com:${block[1]}`;
      }
      push(out, text.slice(i, end + block[1].length), 'com');
      i = end + block[1].length;
      continue;
    }
    // Line comments: `#` only where a word can't continue (so `a#b` in a
    // URL stays plain in shell).
    const line = spec.line.find((p) => rest.startsWith(p) && (p !== '#' || i === 0 || /\s/.test(text[i - 1] ?? ' ')));
    if (line) {
      push(out, rest, 'com');
      return null;
    }
    // Strings.
    const str = stringAt(spec, lang, text, i);
    if (str) {
      const end = closeOf(text, i + str.open.length, str.close);
      if (end < 0) {
        push(out, rest, 'str');
        return str.multi ? `str:${str.close}` : null;
      }
      push(out, text.slice(i, end + str.close.length), 'str');
      i = end + str.close.length;
      continue;
    }
    const ch = text[i] ?? '';
    const prev = i > 0 ? (text[i - 1] ?? '') : '';
    // Numbers, where a word doesn't continue.
    if (/[0-9]/.test(ch) && !IDENT.test(prev)) {
      const m = NUMBER.exec(rest);
      if (m) {
        push(out, m[0], 'num');
        i += m[0].length;
        continue;
      }
    }
    // CSS hex colours count as numbers.
    if (lang === 'css' && ch === '#' && /^#[0-9a-fA-F]{3,8}\b/.test(rest)) {
      const m = /^#[0-9a-fA-F]{3,8}/.exec(rest);
      if (m) {
        push(out, m[0], 'num');
        i += m[0].length;
        continue;
      }
    }
    // Words: keywords, constants or plain.
    if (IDENT_START.test(ch) || (ch === '!' && lang === 'css')) {
      let j = i + 1;
      while (j < n && IDENT.test(text[j] ?? '')) j++;
      let word = text.slice(i, j);
      // A trailing dash belongs to the next token (`a-` in `a-b` is fine).
      if (lang !== 'css' && word.includes('-')) {
        word = word.slice(0, word.indexOf('-')) || word;
        j = i + word.length;
      }
      const key = spec.caseless ? word.toLowerCase() : word;
      const kind: TokKind | null =
        spec.keywords.has(key) || (lang === 'css' && word.startsWith('@'))
          ? 'kw'
          : spec.constants.has(key)
            ? 'num'
            : null;
      push(out, word, kind);
      i = j;
      continue;
    }
    push(out, ch, null);
    i++;
  }
  return null;
}

/** A string opening at `i`, if one does. */
function stringAt(spec: Spec, lang: Lang, text: string, i: number): Str | null {
  for (const s of spec.strings) {
    if (!text.startsWith(s.open, i)) continue;
    // Rust lifetimes (`'a`) aren't strings; chars (`'a'`, `'\n'`) are.
    if (lang === 'rust' && s.open === "'") {
      return /^'(?:\\.|[^\\'])'/.test(text.slice(i)) ? s : null;
    }
    // An apostrophe inside a word (`don't` in a comment-less shell line)
    // isn't a string start.
    if (s.open === "'" && i > 0 && /[\p{L}\p{N}]/u.test(text[i - 1] ?? '') && lang !== 'sql') continue;
    return s;
  }
  // Rust raw strings: r"…" and r#"…"#.
  if (lang === 'rust' && text[i] === 'r' && /^r#*"/.test(text.slice(i)) && !IDENT.test(text[i - 1] ?? '')) {
    const hashes = /^r(#*)"/.exec(text.slice(i))?.[1] ?? '';
    return { open: `r${hashes}"`, close: `"${hashes}`, multi: true };
  }
  return null;
}

/** Where `close` ends a string opened before `from`, skipping escapes. */
function closeOf(text: string, from: number, close: string): number {
  let j = from;
  while (j < text.length) {
    if (text[j] === '\\' && close.length === 1) {
      j += 2;
      continue;
    }
    if (text.startsWith(close, j)) return j;
    j++;
  }
  return -1;
}

/** YAML and TOML: a key before `:` or `=` reads as a keyword; a TOML table
 * header is one. */
function keyed(lang: 'yaml' | 'toml', text: string, state: LexState, out: Tok[]): LexState {
  if (state) return scan(SPECS[lang], lang, text, state, out);
  if (lang === 'toml') {
    const t = /^(\s*)(\[\[?[^\]]*\]\]?)(.*)$/.exec(text);
    if (t) {
      push(out, t[1] ?? '', null);
      push(out, t[2] ?? '', 'kw');
      return scan(SPECS.toml, 'toml', t[3] ?? '', null, out);
    }
  }
  const sep = lang === 'yaml' ? ':' : '=';
  const re =
    lang === 'yaml'
      ? /^(\s*(?:-\s+)?)([^\s#:'"][^:#]*?|"[^"]*"|'[^']*')(\s*:)(\s|$)/
      : /^(\s*)([A-Za-z0-9_.\-"']+?)(\s*=)/;
  const m = re.exec(text);
  if (!m) return scan(SPECS[lang], lang, text, null, out);
  push(out, m[1] ?? '', null);
  push(out, m[2] ?? '', 'kw');
  push(out, m[3] ?? sep, null);
  return scan(SPECS[lang], lang, text.slice((m[1] ?? '').length + (m[2] ?? '').length + (m[3] ?? '').length), null, out);
}

/** JSON: keys read as keywords, the rest as values. */
function json(text: string, state: LexState, out: Tok[]): LexState {
  if (state) return scan(JSON_SPEC, 'json', text, state, out);
  const m = /^(\s*)("(?:\\.|[^"\\])*")(\s*:)/.exec(text);
  if (!m) return scan(JSON_SPEC, 'json', text, null, out);
  push(out, m[1] ?? '', null);
  push(out, m[2] ?? '', 'kw');
  push(out, m[3] ?? '', null);
  return scan(JSON_SPEC, 'json', text.slice(m[0].length), null, out);
}

/** Markdown: headings, fenced code, inline code. */
function markdown(text: string, state: LexState, out: Tok[]): LexState {
  const fence = /^\s*(```+|~~~+)/.exec(text);
  if (state?.startsWith('str:')) {
    push(out, text, 'str');
    return fence && text.trim().startsWith(state.slice(4)) ? null : state;
  }
  if (fence) {
    push(out, text, 'str');
    return `str:${fence[1]}`;
  }
  if (/^\s{0,3}#{1,6}(\s|$)/.test(text)) {
    push(out, text, 'kw');
    return null;
  }
  let i = 0;
  const re = /`[^`]+`/g;
  let m: RegExpExecArray | null;
  while ((m = re.exec(text))) {
    push(out, text.slice(i, m.index), null);
    push(out, m[0], 'str');
    i = m.index + m[0].length;
  }
  push(out, text.slice(i), null);
  return null;
}

/** HTML, Svelte, Vue, XML: tags read as keywords, attribute values as
 * strings, comments as comments. */
function html(text: string, state: LexState, out: Tok[]): LexState {
  let rest = text;
  if (state) {
    const end = rest.indexOf('-->');
    if (end < 0) {
      push(out, rest, 'com');
      return state;
    }
    push(out, rest.slice(0, end + 3), 'com');
    rest = rest.slice(end + 3);
  }
  let i = 0;
  while (i < rest.length) {
    if (rest.startsWith('<!--', i)) {
      const end = rest.indexOf('-->', i + 4);
      if (end < 0) {
        push(out, rest.slice(i), 'com');
        return 'com:-->';
      }
      push(out, rest.slice(i, end + 3), 'com');
      i = end + 3;
      continue;
    }
    const tag = /^<\/?[A-Za-z][\w:.-]*/.exec(rest.slice(i));
    if (tag) {
      push(out, tag[0], 'kw');
      i += tag[0].length;
      continue;
    }
    const q = rest[i];
    if ((q === '"' || q === "'") && /=\s*$/.test(rest.slice(0, i))) {
      const end = rest.indexOf(q, i + 1);
      const stop = end < 0 ? rest.length : end + 1;
      push(out, rest.slice(i, stop), 'str');
      i = stop;
      continue;
    }
    push(out, q ?? '', null);
    i++;
  }
  return null;
}

function lexLine(lang: Lang, text: string, state: LexState): { toks: Tok[]; state: LexState } {
  const out: Tok[] = [];
  let next: LexState;
  switch (lang) {
    case 'json':
      next = json(text, state, out);
      break;
    case 'md':
      next = markdown(text, state, out);
      break;
    case 'html':
      next = html(text, state, out);
      break;
    case 'yaml':
    case 'toml':
      next = keyed(lang, text, state, out);
      break;
    default:
      next = scan(SPECS[lang], lang, text, state, out);
  }
  return { toks: out, state: next };
}

const cache = new Map<string, { toks: Tok[]; state: LexState }>();
const CACHE_MAX = 20_000;

/** One line's tokens and the state it leaves, cached by language, state
 * and text, so a long diff is scanned once. */
export function tokenize(lang: Lang | null, text: string, state: LexState = null): { toks: Tok[]; state: LexState } {
  if (!lang || text.length > 2000) return { toks: [{ text, kind: null }], state: null };
  const key = `${lang}\u0001${state ?? ''}\u0001${text}`;
  const hit = cache.get(key);
  if (hit) return hit;
  const got = lexLine(lang, text, state);
  if (cache.size >= CACHE_MAX) cache.clear();
  cache.set(key, got);
  return got;
}

/** Tokens for a run of lines that follow each other. */
export function tokenizeLines(lang: Lang | null, lines: string[]): Tok[][] {
  let state: LexState = null;
  return lines.map((l) => {
    const r = tokenize(lang, l, state);
    state = r.state;
    return r.toks;
  });
}

/** A block of text as tokens with its line breaks kept, for `<pre>`. */
export function tokenizeBlock(lang: Lang | null, text: string): Tok[] {
  const lines = text.split('\n');
  const out: Tok[] = [];
  tokenizeLines(lang, lines).forEach((toks, i) => {
    if (i > 0) out.push({ text: '\n', kind: null });
    for (const t of toks) out.push(t);
  });
  return out;
}

/** A piece of a line: its syntax kind and whether a word diff marked it. */
export interface Piece {
  text: string;
  kind: TokKind | null;
  changed: boolean;
}

/** Lays syntax tokens and word-diff spans over each other, splitting
 * where either changes, so changed words keep their highlight on top. */
export function layer(toks: Tok[], spans: { text: string; changed: boolean }[]): Piece[] {
  const out: Piece[] = [];
  let ti = 0;
  let si = 0;
  let toff = 0;
  let soff = 0;
  while (ti < toks.length && si < spans.length) {
    const t = toks[ti] as Tok;
    const s = spans[si] as { text: string; changed: boolean };
    const tLeft = t.text.length - toff;
    const sLeft = s.text.length - soff;
    const take = Math.min(tLeft, sLeft);
    if (take > 0) {
      const text = t.text.slice(toff, toff + take);
      const last = out[out.length - 1];
      if (last && last.kind === t.kind && last.changed === s.changed) last.text += text;
      else out.push({ text, kind: t.kind, changed: s.changed });
    }
    toff += take;
    soff += take;
    if (toff >= t.text.length) {
      ti++;
      toff = 0;
    }
    if (soff >= s.text.length) {
      si++;
      soff = 0;
    }
  }
  return out;
}

/** Tokens for each line of each hunk of a diff, following the old side
 * through removed lines and the new side through added ones, so a block
 * comment or multi-line string carries across lines correctly. */
export function hunkTokens(lang: Lang | null, lines: { k: string; t: string }[]): Tok[][] {
  let old: LexState = null;
  let neu: LexState = null;
  return lines.map((l) => {
    if (l.k === '\\') return [{ text: l.t, kind: null }];
    if (l.k === '-') {
      const r = tokenize(lang, l.t, old);
      old = r.state;
      return r.toks;
    }
    const r = tokenize(lang, l.t, neu);
    neu = r.state;
    if (l.k === ' ') old = r.state;
    return r.toks;
  });
}
