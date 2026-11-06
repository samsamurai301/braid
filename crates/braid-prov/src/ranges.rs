//! Line ranges as the Git AI standard writes them: `1,2,19-222,300`.

use std::fmt;
use std::str::FromStr;

/// A set of 1-based line numbers, kept as sorted, merged, inclusive runs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ranges(Vec<(u32, u32)>);

impl Ranges {
    pub fn from_lines(lines: impl IntoIterator<Item = u32>) -> Ranges {
        let mut all: Vec<u32> = lines.into_iter().filter(|l| *l > 0).collect();
        all.sort_unstable();
        all.dedup();
        let mut runs: Vec<(u32, u32)> = Vec::new();
        for l in all {
            match runs.last_mut() {
                Some((_, end)) if *end + 1 == l => *end = l,
                _ => runs.push((l, l)),
            }
        }
        Ranges(runs)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// How many lines the set holds.
    pub fn len(&self) -> u64 {
        self.0.iter().map(|(a, b)| u64::from(b - a) + 1).sum()
    }

    pub fn contains(&self, line: u32) -> bool {
        self.0
            .binary_search_by(|(a, b)| {
                if line < *a {
                    std::cmp::Ordering::Greater
                } else if line > *b {
                    std::cmp::Ordering::Less
                } else {
                    std::cmp::Ordering::Equal
                }
            })
            .is_ok()
    }

    pub fn lines(&self) -> impl Iterator<Item = u32> + '_ {
        self.0.iter().flat_map(|(a, b)| *a..=*b)
    }

    pub fn runs(&self) -> &[(u32, u32)] {
        &self.0
    }
}

impl fmt::Display for Ranges {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, (a, b)) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str(",")?;
            }
            if a == b {
                write!(f, "{a}")?;
            } else {
                write!(f, "{a}-{b}")?;
            }
        }
        Ok(())
    }
}

impl FromStr for Ranges {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let mut lines = Vec::new();
        for part in s.split(',').filter(|p| !p.is_empty()) {
            let bad = || format!("line range `{part}`");
            match part.split_once('-') {
                Some((a, b)) => {
                    let a: u32 = a.trim().parse().map_err(|_| bad())?;
                    let b: u32 = b.trim().parse().map_err(|_| bad())?;
                    if a == 0 || b < a || b - a > 10_000_000 {
                        return Err(bad());
                    }
                    lines.extend(a..=b);
                }
                None => {
                    let a: u32 = part.trim().parse().map_err(|_| bad())?;
                    if a == 0 {
                        return Err(bad());
                    }
                    lines.push(a);
                }
            }
        }
        Ok(Ranges::from_lines(lines))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_runs_like_the_standard() {
        let r = Ranges::from_lines([300, 1, 2, 19, 20, 21, 222, 22]);
        assert_eq!(r.to_string(), "1-2,19-22,222,300");
        assert_eq!(r.len(), 8);
        assert!(r.contains(20) && r.contains(300) && !r.contains(23) && !r.contains(0));
    }

    #[test]
    fn parses_what_it_writes_and_the_spec_example() {
        let r: Ranges = "1,2,19-222,300".parse().unwrap();
        assert_eq!(r.to_string(), "1-2,19-222,300");
        assert_eq!(r.len(), 2 + 204 + 1);
        assert!("0".parse::<Ranges>().is_err());
        assert!("5-3".parse::<Ranges>().is_err());
        assert!("x".parse::<Ranges>().is_err());
        assert!("".parse::<Ranges>().unwrap().is_empty());
    }
}
