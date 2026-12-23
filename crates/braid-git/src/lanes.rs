//! Lanes for the commit graph, laid out once in the daemon so every client
//! only draws. Lanes never shift sideways: a line is straight, or bends
//! once into or out of a node, so each row can be drawn on its own and the
//! list can scroll virtually.

use std::collections::HashMap;

use serde::Serialize;

/// How many colours lanes cycle through.
pub const COLORS: u8 = 8;

/// A line in one row: `[kind, from_lane, to_lane, colour]`. Kind 0 runs
/// straight through the row; 1 comes from the top of `from_lane` into the
/// node; 2 leaves the node for the bottom of `to_lane`.
pub type Line = [u16; 4];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GraphRow {
    pub lane: u16,
    pub color: u16,
    pub lines: Vec<Line>,
}

#[derive(Clone)]
struct Slot {
    /// The commit this lane is waiting for.
    want: String,
    color: u16,
}

/// The number of lanes some rows of a layout use.
pub fn width(rows: &[GraphRow]) -> u16 {
    rows.iter()
        .flat_map(|r| {
            let ends = r.lines.iter().flat_map(|l| [l[1], l[2]]);
            ends.chain([r.lane])
        })
        .max()
        .map_or(0, |lane| lane + 1)
}

/// Lays out lanes for commits in display order (children before parents).
/// Returns one row per commit and the number of lanes used.
pub fn layout<'a>(
    commits: impl IntoIterator<Item = (&'a str, &'a [String])>,
) -> (Vec<GraphRow>, u16) {
    let mut lanes: Vec<Option<Slot>> = Vec::new();
    let mut rows = Vec::new();
    let mut next_color: u16 = 0;
    let mut width: u16 = 0;
    let mut take_color = || {
        let c = next_color;
        next_color = (next_color + 1) % u16::from(COLORS);
        c
    };
    for (sha, parents) in commits {
        let mut lines: Vec<Line> = Vec::new();
        // Lanes waiting for this commit.
        let waiting: Vec<usize> = lanes
            .iter()
            .enumerate()
            .filter(|(_, s)| s.as_ref().is_some_and(|s| s.want == sha))
            .map(|(i, _)| i)
            .collect();
        let (lane, color) = match waiting.first() {
            Some(&i) => (i, lanes[i].as_ref().map_or(0, |s| s.color)),
            None => {
                let i = free_lane(&mut lanes);
                (i, take_color())
            }
        };
        for &i in &waiting {
            let c = lanes[i].as_ref().map_or(color, |s| s.color);
            lines.push([1, i as u16, lane as u16, c]);
            if i != lane {
                lanes[i] = None;
            }
        }
        // Lanes passing straight through.
        for (i, s) in lanes.iter().enumerate() {
            if let Some(s) = s
                && i != lane
                && !waiting.contains(&i)
            {
                lines.push([0, i as u16, i as u16, s.color]);
            }
        }
        // The commit's lane continues to its first parent.
        let mut first = true;
        lanes[lane] = None;
        for parent in parents {
            if first {
                first = false;
                // Another lane may already wait for this parent (a branch
                // that forked from it): still keep our own lane, joined at
                // the parent row.
                lanes[lane] = Some(Slot {
                    want: parent.clone(),
                    color,
                });
                lines.push([2, lane as u16, lane as u16, color]);
                continue;
            }
            let existing = lanes
                .iter()
                .position(|s| s.as_ref().is_some_and(|s| &s.want == parent));
            match existing {
                Some(i) => {
                    let c = lanes[i].as_ref().map_or(color, |s| s.color);
                    lines.push([2, lane as u16, i as u16, c]);
                }
                None => {
                    let i = free_lane(&mut lanes);
                    let c = take_color();
                    lanes[i] = Some(Slot {
                        want: parent.clone(),
                        color: c,
                    });
                    lines.push([2, lane as u16, i as u16, c]);
                }
            }
        }
        // Keep the lane list tight at the right edge.
        while lanes.last().is_some_and(Option::is_none) {
            lanes.pop();
        }
        let used = lines
            .iter()
            .map(|l| l[1].max(l[2]) + 1)
            .max()
            .unwrap_or(0)
            .max(lane as u16 + 1);
        width = width.max(used);
        rows.push(GraphRow {
            lane: lane as u16,
            color,
            lines,
        });
    }
    (rows, width)
}

fn free_lane(lanes: &mut Vec<Option<Slot>>) -> usize {
    match lanes.iter().position(Option::is_none) {
        Some(i) => i,
        None => {
            lanes.push(None);
            lanes.len() - 1
        }
    }
}

/// Collapses merges: for each merge in `which` (every merge when None),
/// hides the commits only its second and later parents bring in, as far as
/// `commits` reaches. Returns the hidden SHAs, and per collapsed merge how
/// many it hides; draw a collapsed merge with its first parent only.
pub fn collapse(
    commits: &[(String, Vec<String>)],
    which: Option<&std::collections::HashSet<String>>,
) -> (std::collections::HashSet<String>, HashMap<String, u32>) {
    use std::collections::HashSet;
    let parents: HashMap<&str, &Vec<String>> =
        commits.iter().map(|(s, p)| (s.as_str(), p)).collect();
    let mut hidden: HashSet<String> = HashSet::new();
    let mut counts: HashMap<String, u32> = HashMap::new();
    for (sha, ps) in commits {
        if ps.len() < 2 || which.is_some_and(|w| !w.contains(sha)) {
            continue;
        }
        // Everything the first parent reaches stays.
        let mut main: HashSet<&str> = HashSet::new();
        let mut stack: Vec<&str> = vec![ps[0].as_str()];
        while let Some(c) = stack.pop() {
            if !main.insert(c) {
                continue;
            }
            if let Some(p) = parents.get(c) {
                stack.extend(p.iter().map(String::as_str));
            }
        }
        // What only the other parents reach goes.
        let mut side: HashSet<&str> = HashSet::new();
        let mut stack: Vec<&str> = ps[1..].iter().map(String::as_str).collect();
        while let Some(c) = stack.pop() {
            if main.contains(c) || !parents.contains_key(c) || !side.insert(c) {
                continue;
            }
            if let Some(p) = parents.get(c) {
                stack.extend(p.iter().map(String::as_str));
            }
        }
        counts.insert(sha.clone(), side.len() as u32);
        hidden.extend(side.into_iter().map(str::to_string));
    }
    (hidden, counts)
}

/// Each commit's children among `commits`: parent → the commits that
/// name it.
pub fn children(commits: &[(String, Vec<String>)]) -> HashMap<String, Vec<String>> {
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    for (sha, parents) in commits {
        for p in parents {
            out.entry(p.clone()).or_default().push(sha.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(list: &[(&str, &[&str])]) -> (Vec<GraphRow>, u16) {
        let owned: Vec<(String, Vec<String>)> = list
            .iter()
            .map(|(s, p)| (s.to_string(), p.iter().map(|x| x.to_string()).collect()))
            .collect();
        layout(owned.iter().map(|(s, p)| (s.as_str(), p.as_slice())))
    }

    #[test]
    fn a_straight_history_uses_one_lane() {
        let (rows, width) = run(&[("c", &["b"]), ("b", &["a"]), ("a", &[])]);
        assert_eq!(width, 1);
        assert!(rows.iter().all(|r| r.lane == 0));
        assert_eq!(rows[0].lines, vec![[2, 0, 0, 0]]);
        assert_eq!(rows[1].lines, vec![[1, 0, 0, 0], [2, 0, 0, 0]]);
        assert_eq!(rows[2].lines, vec![[1, 0, 0, 0]]);
    }

    #[test]
    fn a_merge_opens_a_lane_and_a_fork_point_joins_it() {
        // m merges f into b; f and b both come from a.
        let (rows, width) = run(&[("m", &["b", "f"]), ("f", &["a"]), ("b", &["a"]), ("a", &[])]);
        assert_eq!(width, 2);
        assert_eq!(rows[0].lane, 0);
        assert!(rows[0].lines.contains(&[2, 0, 1, 1]), "{:?}", rows[0].lines);
        assert_eq!(rows[1].lane, 1);
        // b passes lane 1 (waiting for a) straight through.
        assert_eq!(rows[2].lane, 0);
        assert!(rows[2].lines.contains(&[0, 1, 1, 1]));
        // a collects both lanes.
        assert_eq!(rows[3].lane, 0);
        assert!(rows[3].lines.contains(&[1, 0, 0, 0]));
        assert!(rows[3].lines.contains(&[1, 1, 0, 1]));
    }

    #[test]
    fn two_branch_tips_take_two_lanes_and_free_slots_are_reused() {
        let (rows, _) = run(&[("x", &["a"]), ("y", &["a"]), ("a", &[]), ("z", &[])]);
        assert_eq!(rows[0].lane, 0);
        assert_eq!(rows[1].lane, 1);
        assert_eq!(rows[2].lane, 0);
        // After a closes both lanes, the orphan z starts again at 0.
        assert_eq!(rows[3].lane, 0);
    }

    #[test]
    fn collapsing_a_merge_hides_only_what_its_side_brought_in() {
        // m merges f2-f1 (from a) into b; c is older on main.
        let list: Vec<(String, Vec<String>)> = [
            ("m", vec!["b", "f2"]),
            ("f2", vec!["f1"]),
            ("b", vec!["a"]),
            ("f1", vec!["a"]),
            ("a", vec!["c"]),
            ("c", vec![]),
        ]
        .iter()
        .map(|(s, p)| (s.to_string(), p.iter().map(|x| x.to_string()).collect()))
        .collect();
        let (hidden, counts) = collapse(&list, None);
        let mut h: Vec<&str> = hidden.iter().map(String::as_str).collect();
        h.sort_unstable();
        assert_eq!(h, ["f1", "f2"]);
        assert_eq!(counts["m"], 2);
        // Only the merges named.
        let none: std::collections::HashSet<String> = ["x".to_string()].into_iter().collect();
        assert!(collapse(&list, Some(&none)).0.is_empty());
    }

    #[test]
    fn an_octopus_merge_draws_a_line_to_every_parent() {
        let (rows, width) = run(&[
            ("o", &["a", "b", "c"]),
            ("c", &["r"]),
            ("b", &["r"]),
            ("a", &["r"]),
            ("r", &[]),
        ]);
        assert_eq!(width, 3);
        let outs = rows[0].lines.iter().filter(|l| l[0] == 2).count();
        assert_eq!(outs, 3);
    }
}
