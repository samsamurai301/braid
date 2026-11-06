//! Line ranges as the Git AI standard writes them: `1,2,19-222,300`.

use std::fmt;
use std::str::FromStr;

/// A set of 1-based line numbers, kept as sorted, merged, inclusive runs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ranges(Vec<(u32, u32)>);

/// The most lines one parsed set may hold. Notes come from other people's
/// repos; `1-4000000000` must not become four billion of anything. No
/// source file has a million lines a tool would attribute.
pub const MAX_LINES: u64 = 1_000_000;

impl Ranges {
    /// From inclusive runs in any order, overlapping or not.
    pub fn from_runs(runs: impl IntoIterator<Item = (u32, u32)>) -> Ranges {
        let mut all: Vec<(u32, u32)> = runs
            .into_iter()
            .map(|(a, b)| (a.max(1), b))
            .filter(|(a, b)| a <= b)
            .collect();
        all.sort_unstable();
        let mut runs: Vec<(u32, u32)> = Vec::with_capacity(all.len());
        for (a, b) in all {
            match runs.last_mut() {
                Some((_, end)) if a <= end.saturating_add(1) => *end = (*end).max(b),
                _ => runs.push((a, b)),
            }
        }
        Ranges(runs)
    }

    /// Every line in either set.
    pub fn union(&self, other: &Ranges) -> Ranges {
        Ranges::from_runs(self.0.iter().chain(&other.0).copied())
    }

    /// The runs' lines up to `last`, for a file that has only that many.
    pub fn lines_upto(&self, last: u32) -> impl Iterator<Item = u32> + '_ {
        self.0
            .iter()
            .take_while(move |(a, _)| *a <= last)
            .flat_map(move |(a, b)| *a..=(*b).min(last))
    }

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

    /// Parses runs without expanding them, and refuses a set of more than
    /// [`MAX_LINES`] lines.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let mut runs = Vec::new();
        let mut total: u64 = 0;
        for part in s.split(',').filter(|p| !p.is_empty()) {
            let bad = || format!("line range `{part}`");
            let (a, b) = match part.split_once('-') {
                Some((a, b)) => (
                    a.trim().parse::<u32>().map_err(|_| bad())?,
                    b.trim().parse::<u32>().map_err(|_| bad())?,
                ),
                None => {
                    let a = part.trim().parse::<u32>().map_err(|_| bad())?;
                    (a, a)
                }
            };
            if a == 0 || b < a {
                return Err(bad());
            }
            total += u64::from(b - a) + 1;
            if total > MAX_LINES {
                return Err(format!("line ranges claim over {MAX_LINES} lines"));
            }
            runs.push((a, b));
        }
        Ok(Ranges::from_runs(runs))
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

    #[test]
    fn a_hostile_set_is_refused_without_being_expanded() {
        // Under the cap: kept as one run, never as 999,999 numbers.
        let r: Ranges = "1-999999".parse().unwrap();
        assert_eq!(r.runs(), &[(1, 999_999)]);
        assert_eq!(r.len(), 999_999);
        assert_eq!(r.lines_upto(3).collect::<Vec<_>>(), vec![1, 2, 3]);
        // Over it, in one run or in many: refused, and quickly.
        let started = std::time::Instant::now();
        assert!("1-4000000000".parse::<Ranges>().is_err());
        let many: String = (0..400u64)
            .map(|i| format!("{}-{}", i * 10_000_000 + 1, i * 10_000_000 + 9_999_999))
            .collect::<Vec<_>>()
            .join(",");
        assert!(many.parse::<Ranges>().is_err());
        assert!(started.elapsed().as_millis() < 500);
        // Overlaps and duplicates merge.
        let r: Ranges = "5-9,1-3,4,8-12,12".parse().unwrap();
        assert_eq!(r.to_string(), "1-12");
        let u = Ranges::from_lines([1, 2]).union(&Ranges::from_lines([4]));
        assert_eq!(u.to_string(), "1-2,4");
    }
}
