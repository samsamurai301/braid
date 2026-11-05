//! MinHash signatures over a file's set of distinct lines, so a moved file
//! can be matched to the file it came from (ADR-004: 60% or more alike).

const LEN: usize = 32;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Sig([u64; LEN]);

impl Sig {
    /// None for content with no non-blank lines: empty files are never
    /// matched to each other.
    pub(crate) fn of(content: &[u8]) -> Option<Sig> {
        let mut mins = [u64::MAX; LEN];
        let mut any = false;
        for line in content.split(|b| *b == b'\n') {
            let line = line.trim_ascii();
            if line.is_empty() {
                continue;
            }
            any = true;
            let h = fnv1a(line);
            for (i, slot) in mins.iter_mut().enumerate() {
                let v = splitmix(h ^ (i as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15));
                if v < *slot {
                    *slot = v;
                }
            }
        }
        any.then_some(Sig(mins))
    }

    /// Estimated Jaccard similarity of the two line sets, 0.0–1.0.
    pub(crate) fn similarity(&self, other: &Sig) -> f64 {
        let same = self
            .0
            .iter()
            .zip(other.0.iter())
            .filter(|(a, b)| a == b)
            .count();
        same as f64 / LEN as f64
    }
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn splitmix(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(range: std::ops::Range<usize>) -> Vec<u8> {
        range
            .map(|i| format!("line {i}\n"))
            .collect::<String>()
            .into_bytes()
    }

    #[test]
    fn identical_content_is_fully_similar() {
        let a = Sig::of(&text(0..100)).unwrap();
        assert_eq!(a.similarity(&Sig::of(&text(0..100)).unwrap()), 1.0);
    }

    #[test]
    fn mostly_shared_lines_stay_above_the_threshold() {
        // 90 of 110 distinct lines shared: Jaccard about 0.82.
        let a = Sig::of(&text(0..100)).unwrap();
        let b = Sig::of(&text(10..110)).unwrap();
        assert!(a.similarity(&b) > 0.6, "{}", a.similarity(&b));
    }

    #[test]
    fn unrelated_content_falls_below_the_threshold() {
        let a = Sig::of(&text(0..100)).unwrap();
        let b = Sig::of(&text(500..600)).unwrap();
        assert!(a.similarity(&b) < 0.2);
    }

    #[test]
    fn blank_files_have_no_signature() {
        assert!(Sig::of(b"").is_none());
        assert!(Sig::of(b"\n  \n\t\n").is_none());
    }
}
