//! The stability test from ADR-003: replay 100 recorded commits of real
//! repos and measure how far files that the commit didn't touch move.
//! The MVP target is under 5% of the view width on average.

#![allow(clippy::unwrap_used)]

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use braid_map::{Options, Rect, State, Tree, TreeNode, file_weight, layout};

const TARGET: f64 = 0.05;
/// Regions longer than 8:1 are hard to read and to hit; keep them rare.
const MAX_SLIVERS: f64 = 0.01;

/// Builds the containment tree for a file set: folders first, then files,
/// each by name, like the daemon orders children.
fn tree(files: &BTreeMap<String, u64>) -> (Tree<String>, HashMap<String, usize>) {
    let mut kids: BTreeMap<String, Vec<(bool, String)>> = BTreeMap::new();
    let mut dirs: HashSet<String> = HashSet::new();
    for path in files.keys() {
        let mut child = path.clone();
        let mut is_dir = false;
        loop {
            let parent = child
                .rsplit_once('/')
                .map(|(p, _)| p.to_string())
                .unwrap_or_default();
            let fresh = kids.entry(parent.clone()).or_default();
            if !fresh.iter().any(|(_, c)| *c == child) {
                fresh.push((is_dir, child.clone()));
            }
            if parent.is_empty() || !dirs.insert(parent.clone()) {
                break;
            }
            child = parent;
            is_dir = true;
        }
    }
    let mut nodes = vec![TreeNode {
        inset: true,
        key: "d:".to_string(),
        children: vec![],
        weight: 0.0,
        anchor: None,
        header: true,
    }];
    let mut index = HashMap::new();
    let mut stack = vec![(0usize, String::new())];
    while let Some((at, dir)) = stack.pop() {
        let mut list = kids.remove(&dir).unwrap_or_default();
        list.sort_by(|a, b| {
            let name = |p: &str| p.rsplit('/').next().unwrap_or(p).to_string();
            (!a.0)
                .cmp(&!b.0)
                .then_with(|| name(&a.1).to_lowercase().cmp(&name(&b.1).to_lowercase()))
                .then_with(|| name(&a.1).cmp(&name(&b.1)))
        });
        for (is_dir, path) in list {
            let i = nodes.len();
            nodes.push(TreeNode {
                inset: true,
                key: format!("{}:{path}", if is_dir { "d" } else { "f" }),
                children: vec![],
                weight: if is_dir {
                    0.0
                } else {
                    file_weight(files[&path])
                },
                anchor: None,
                header: is_dir,
            });
            nodes[at].children.push(i);
            if is_dir {
                stack.push((i, path));
            } else {
                index.insert(path, i);
            }
        }
    }
    (Tree { nodes }, index)
}

struct Result {
    name: String,
    mean: f64,
    worst_commit: f64,
    commits: usize,
    /// Share of regions (files and folders) longer than 8:1 at the end.
    slivers: f64,
    median_aspect: f64,
}

/// Region shapes: share of slivers (over 8:1) and the median aspect.
fn shapes(rects: &[Rect]) -> (f64, f64) {
    let mut aspects: Vec<f64> = rects
        .iter()
        .skip(1)
        .filter(|r| r.w > 0.0 && r.h > 0.0)
        .map(|r| (r.w / r.h).max(r.h / r.w))
        .collect();
    if aspects.is_empty() {
        return (0.0, 1.0);
    }
    aspects.sort_by(f64::total_cmp);
    let slivers = aspects.iter().filter(|a| **a > 8.0).count() as f64 / aspects.len() as f64;
    (slivers, aspects[aspects.len() / 2])
}

fn replay(path: &Path) -> Result {
    let corpus: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut files: BTreeMap<String, u64> = corpus["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (f[0].as_str().unwrap().to_string(), f[1].as_u64().unwrap()))
        .collect();
    let opts = Options::default();
    let mut state = State::default();
    let (t, idx) = tree(&files);
    let rects = layout(&t, &[], &mut state, &opts);
    let mut prev: HashMap<String, Rect> = idx.iter().map(|(p, i)| (p.clone(), rects[*i])).collect();

    let (mut sum, mut count, mut worst) = (0.0f64, 0usize, 0.0f64);
    let mut last = rects;
    let commits = corpus["commits"].as_array().unwrap();
    for commit in commits {
        let mut touched = HashSet::new();
        for op in commit["ops"].as_array().unwrap() {
            let s = |i: usize| op[i].as_str().unwrap().to_string();
            match op[0].as_str().unwrap() {
                "A" | "M" => {
                    touched.insert(s(1));
                    files.insert(s(1), op[2].as_u64().unwrap());
                }
                "D" => {
                    touched.insert(s(1));
                    files.remove(&s(1));
                }
                "R" => {
                    touched.insert(s(1));
                    touched.insert(s(2));
                    files.remove(&s(1));
                    files.insert(s(2), op[3].as_u64().unwrap());
                }
                other => panic!("unknown op {other}"),
            }
        }
        let (t, idx) = tree(&files);
        let rects = layout(&t, &[], &mut state, &opts);
        let (mut csum, mut ccount) = (0.0f64, 0usize);
        let mut next = HashMap::with_capacity(idx.len());
        for (p, i) in &idx {
            let r = rects[*i];
            if !touched.contains(p)
                && let Some(old) = prev.get(p)
            {
                let (ax, ay) = old.center();
                let (bx, by) = r.center();
                let d = ((ax - bx).powi(2) + (ay - by).powi(2)).sqrt() / opts.width;
                csum += d;
                ccount += 1;
            }
            next.insert(p.clone(), r);
        }
        if ccount > 0 {
            worst = worst.max(csum / ccount as f64);
        }
        last = rects;
        sum += csum;
        count += ccount;
        prev = next;
    }
    let (slivers, median_aspect) = shapes(&last);
    Result {
        slivers,
        median_aspect,
        name: path.file_stem().unwrap().to_string_lossy().into_owned(),
        mean: if count > 0 { sum / count as f64 } else { 0.0 },
        worst_commit: worst,
        commits: commits.len(),
    }
}

#[test]
fn untouched_files_stay_put_and_regions_stay_readable() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus");
    let mut corpora: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    corpora.sort();
    assert!(
        corpora.len() >= 3,
        "expected three corpora in {}",
        dir.display()
    );
    let mut failures = Vec::new();
    for path in corpora {
        let r = replay(&path);
        println!(
            "{:<12} {:>3} commits  mean {:>6.3}%  worst commit {:>6.3}%  slivers {:>5.1}%  median aspect {:.2}",
            r.name,
            r.commits,
            r.mean * 100.0,
            r.worst_commit * 100.0,
            r.slivers * 100.0,
            r.median_aspect
        );
        if r.mean >= TARGET {
            failures.push(format!(
                "{}: moves {:.2}% on average",
                r.name,
                r.mean * 100.0
            ));
        }
        if r.slivers >= MAX_SLIVERS {
            failures.push(format!("{}: {:.1}% slivers", r.name, r.slivers * 100.0));
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}
