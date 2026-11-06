//! Line hashes. The ledger never stores a line, only these:
//!
//! - [`line_hash`]: FNV-1a over the line with all whitespace removed, so a
//!   formatter that re-indents or re-spaces doesn't erase authorship.
//! - [`simhash`]: a 64-bit fingerprint of the line's tokens, so a line an
//!   agent wrote and a person then edited can still be recognised (mixed).
//!
//! Both are stable across versions and machines: they are stored on disk.

use std::collections::HashMap;

use sha2::{Digest, Sha256};

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

fn fnv(bytes: impl IntoIterator<Item = u8>) -> u64 {
    let mut h = FNV_OFFSET;
    for b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(FNV_PRIME);
    }
    h
}

/// The line without whitespace or a trailing carriage return.
pub fn normalize(line: &str) -> String {
    line.chars().filter(|c| !c.is_whitespace()).collect()
}

/// Whitespace-insensitive hash, as a signed integer so SQLite stores it as is.
pub fn line_hash(line: &str) -> i64 {
    fnv(normalize(line).into_bytes()) as i64
}

/// Words, numbers and single punctuation marks.
pub fn tokens(line: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    for (i, c) in line.char_indices() {
        let word = c.is_alphanumeric() || c == '_';
        match (word, start) {
            (true, None) => start = Some(i),
            (true, Some(_)) => {}
            (false, Some(s)) => {
                out.push(&line[s..i]);
                start = None;
            }
            (false, None) => {}
        }
        if !word && !c.is_whitespace() {
            out.push(&line[i..i + c.len_utf8()]);
        }
    }
    if let Some(s) = start {
        out.push(&line[s..]);
    }
    out
}

/// A 64-bit simhash of the line's tokens. Words weigh three times as much
/// as punctuation, which every line of code shares.
pub fn simhash(line: &str) -> i64 {
    let mut weights = [0i32; 64];
    for t in tokens(line) {
        let h = fnv(t.bytes());
        let word = t
            .chars()
            .next()
            .is_some_and(|c| c.is_alphanumeric() || c == '_');
        let weight = if word { 3 } else { 1 };
        for (bit, w) in weights.iter_mut().enumerate() {
            if (h >> bit) & 1 == 1 {
                *w += weight;
            } else {
                *w -= weight;
            }
        }
    }
    let mut out: u64 = 0;
    for (bit, w) in weights.iter().enumerate() {
        if *w > 0 {
            out |= 1 << bit;
        }
    }
    out as i64
}

/// Lines shorter than this many tokens are never called mixed: too little
/// to tell an edit from a different line.
pub const MIXED_MIN_TOKENS: usize = 4;
/// Fingerprints at most this many bits apart count as the same line edited.
pub const MIXED_MAX_BITS: u32 = 10;

/// Whether `line` looks like an edited version of a line with fingerprint
/// `sim` and `sim_tokens` tokens.
pub fn similar(line: &str, sim: i64, sim_tokens: usize) -> bool {
    let n = tokens(line).len();
    if n < MIXED_MIN_TOKENS || sim_tokens < MIXED_MIN_TOKENS {
        return false;
    }
    ((simhash(line) ^ sim) as u64).count_ones() <= MIXED_MAX_BITS
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(DIGITS[usize::from(b >> 4)] as char);
        s.push(DIGITS[usize::from(b & 15)] as char);
    }
    s
}

/// The Git AI session key: `s_` plus the first 14 hex characters of
/// SHA-256 over `<tool>:<conversation_id>`.
pub fn session_key(tool: &str, conversation_id: &str) -> String {
    let digest = Sha256::digest(format!("{tool}:{conversation_id}").as_bytes());
    format!("s_{}", &hex(&digest)[..14])
}

/// A fresh Git AI trace ID: `t_` plus 14 random hex characters.
pub fn trace_id() -> String {
    // A ULID's random part is its low 80 bits; take the last 56.
    let r = ulid::Ulid::new().random();
    let h = hex(&r.to_be_bytes());
    format!("t_{}", &h[h.len() - 14..])
}

/// What changed between two versions of some text, by line, as multisets:
/// the lines `after` has that `before` didn't (inserted), and the reverse
/// (removed). Lines that merely moved count as neither, so an edit never
/// claims the context it kept.
pub fn inserted_lines(before: &str, after: &str) -> (Vec<String>, Vec<String>) {
    let mut have: HashMap<i64, usize> = HashMap::new();
    for l in before.lines() {
        *have.entry(line_hash(l)).or_default() += 1;
    }
    let mut inserted = Vec::new();
    for l in after.lines() {
        match have.get_mut(&line_hash(l)) {
            Some(n) if *n > 0 => *n -= 1,
            _ => inserted.push(l.to_string()),
        }
    }
    let mut kept: HashMap<i64, usize> = HashMap::new();
    for l in after.lines() {
        *kept.entry(line_hash(l)).or_default() += 1;
    }
    let mut removed = Vec::new();
    for l in before.lines() {
        match kept.get_mut(&line_hash(l)) {
            Some(n) if *n > 0 => *n -= 1,
            _ => removed.push(l.to_string()),
        }
    }
    (inserted, removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whitespace_never_changes_a_line_hash() {
        assert_eq!(line_hash("  if (a) {\r"), line_hash("if(a){"));
        assert_ne!(line_hash("if (a) {"), line_hash("if (b) {"));
        // Pinned: these values are stored on disk.
        assert_eq!(line_hash(""), FNV_OFFSET as i64);
        assert_eq!(fnv(*b"a"), 0xaf63_dc4c_8601_ec8c);
    }

    #[test]
    fn simhash_tells_an_edit_from_a_different_line() {
        let ai = "const total = items.reduce((sum, item) => sum + item.price, 0);";
        let edited = "const total = items.reduce((sum, item) => sum + item.cost, 0);";
        let other = "export function formatDate(d: Date): string {";
        assert!(similar(edited, simhash(ai), tokens(ai).len()));
        assert!(!similar(other, simhash(ai), tokens(ai).len()));
        let fetch = "  return fetch(url, { method: 'POST', body });";
        let fetch2 = "  return fetch(url, { method: 'PUT', body, headers });";
        assert!(similar(fetch2, simhash(fetch), tokens(fetch).len()));
        let throw = "  if (!response.ok) throw new Error(response.statusText);";
        assert!(!similar(throw, simhash(fetch), tokens(fetch).len()));
        let foo = "import { foo } from './foo';";
        assert!(!similar(
            "import { bar } from './bar';",
            simhash(foo),
            tokens(foo).len()
        ));
        // Short lines are never mixed.
        assert!(!similar("}", simhash("};"), 2));
    }

    #[test]
    fn tokens_split_words_and_marks() {
        assert_eq!(
            tokens("a.b(c_1, 22)"),
            vec!["a", ".", "b", "(", "c_1", ",", "22", ")"]
        );
    }

    #[test]
    fn session_keys_follow_the_standard() {
        let k = session_key("claude", "abc123");
        assert_eq!(k.len(), 16);
        assert!(k.starts_with("s_"));
        assert_eq!(k, session_key("claude", "abc123"));
        assert_ne!(k, session_key("codex", "abc123"));
        // sha256("claude:abc123") starts with these hex digits.
        assert_eq!(
            k,
            format!("s_{}", &hex(&Sha256::digest(b"claude:abc123"))[..14])
        );
        let t = trace_id();
        assert_eq!(t.len(), 16);
        assert_ne!(t, trace_id());
        // Every hex digit is random: across many IDs, each position varies.
        let ids: Vec<String> = (0..64).map(|_| trace_id()).collect();
        for pos in 2..16 {
            let first = ids[0].as_bytes()[pos];
            assert!(
                ids.iter().any(|t| t.as_bytes()[pos] != first),
                "digit {pos} never changes"
            );
        }
    }

    #[test]
    fn inserted_lines_skip_kept_context() {
        let (ins, rem) = inserted_lines("a\nb\nc\n", "a\nB\nc\nd\n");
        assert_eq!(ins, vec!["B", "d"]);
        assert_eq!(rem, vec!["b"]);
        // Duplicates count: one more `}` is one inserted `}`.
        let (ins, _) = inserted_lines("}\n", "}\n}\n");
        assert_eq!(ins, vec!["}"]);
        let (ins, rem) = inserted_lines("", "x\n");
        assert_eq!((ins.len(), rem.len()), (1, 0));
    }
}
