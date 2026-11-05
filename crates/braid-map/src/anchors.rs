//! Anchors for the top tiers, saved in `.braid/map.json` so "payments is
//! bottom left" is true on every machine.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

use crate::order::fiedler_order;
use crate::{Rect, Tree, strip};

/// Saved rectangles of anchored nodes, grouped by the anchor key of their
/// parent ("" for the root) and stored as fractions of the parent's inner
/// area.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Anchors {
    pub version: u32,
    #[serde(default)]
    pub regions: BTreeMap<String, BTreeMap<String, Rect>>,
}

impl Anchors {
    pub fn is_empty(&self) -> bool {
        self.regions.values().all(BTreeMap::is_empty)
    }
}

/// Places the anchored children of `container` inside `inner`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn place<K>(
    tree: &Tree<K>,
    container: usize,
    parent_key: &str,
    inner: Rect,
    weights: &[f64],
    edges: &HashMap<(usize, usize), f64>,
    anchors: &mut Anchors,
    rects: &mut [Rect],
) {
    anchors.version = 1;
    let kids = &tree.nodes[container].children;
    let key_of = |c: usize| tree.nodes[c].anchor.clone().unwrap_or_default();
    let saved = anchors.regions.entry(parent_key.to_string()).or_default();

    // Remove anchors of children that are gone, handing their space to the
    // neighbour that shares the longest edge.
    let present: Vec<String> = kids.iter().map(|c| key_of(*c)).collect();
    let gone: Vec<String> = saved
        .keys()
        .filter(|k| !present.contains(k))
        .cloned()
        .collect();
    for g in gone {
        if let Some(rect) = saved.remove(&g) {
            absorb(saved, &rect);
        }
    }

    let known: Vec<usize> = kids
        .iter()
        .copied()
        .filter(|c| saved.contains_key(&key_of(*c)))
        .collect();
    if known.is_empty() {
        // First layout: order by relations, then an ordered treemap.
        let local: HashMap<(usize, usize), f64> = edges
            .iter()
            .filter_map(|(&(a, b), &w)| {
                let pa = kids.iter().position(|c| *c == a)?;
                let pb = kids.iter().position(|c| *c == b)?;
                Some(((pa, pb), w))
            })
            .collect();
        let order = fiedler_order(kids.len(), &local);
        let items: Vec<(usize, f64)> = order.iter().map(|&p| (kids[p], weights[kids[p]])).collect();
        let mut scratch = vec![Rect::default(); rects.len()];
        // Lay out in the parent's real aspect, then store as fractions.
        strip::layout(&items, inner, &mut scratch);
        for &c in kids {
            saved.insert(key_of(c), scratch[c].relative_to(&inner));
        }
    } else {
        // New children take space from their most related sibling, or the
        // largest one.
        for &c in kids {
            let key = key_of(c);
            if saved.contains_key(&key) {
                continue;
            }
            let host = kids
                .iter()
                .copied()
                .filter(|h| *h != c && saved.contains_key(&key_of(*h)))
                .max_by(|a, b| {
                    let rel = |h: usize| edges.get(&(c.min(h), c.max(h))).copied().unwrap_or(0.0);
                    let area = |h: usize| saved.get(&key_of(h)).map(Rect::area).unwrap_or(0.0);
                    rel(*a)
                        .total_cmp(&rel(*b))
                        .then(area(*a).total_cmp(&area(*b)))
                        .then(b.cmp(a))
                });
            let Some(host) = host else { continue };
            let host_key = key_of(host);
            let Some(host_rect) = saved.get(&host_key).copied() else {
                continue;
            };
            let share = weights[c] / (weights[c] + weights[host]).max(f64::EPSILON);
            let before = key < host_key;
            let (h, n) = split(&host_rect, share, before, &inner);
            saved.insert(host_key, h);
            saved.insert(key, n);
        }
    }

    for &c in kids {
        if let Some(rel) = saved.get(&key_of(c)) {
            rects[c] = rel.absolute_in(&inner);
        }
    }
}

/// Splits `host` along its longer side (as seen in the parent's real
/// aspect). The new piece gets `share` of it, before or after the host.
fn split(host: &Rect, share: f64, before: bool, inner: &Rect) -> (Rect, Rect) {
    let share = share.clamp(0.05, 0.95);
    let wide = host.w * inner.w >= host.h * inner.h;
    if wide {
        let nw = host.w * share;
        let hw = host.w - nw;
        if before {
            (
                Rect {
                    x: host.x + nw,
                    w: hw,
                    ..*host
                },
                Rect { w: nw, ..*host },
            )
        } else {
            (
                Rect { w: hw, ..*host },
                Rect {
                    x: host.x + hw,
                    w: nw,
                    ..*host
                },
            )
        }
    } else {
        let nh = host.h * share;
        let hh = host.h - nh;
        if before {
            (
                Rect {
                    y: host.y + nh,
                    h: hh,
                    ..*host
                },
                Rect { h: nh, ..*host },
            )
        } else {
            (
                Rect { h: hh, ..*host },
                Rect {
                    y: host.y + hh,
                    h: nh,
                    ..*host
                },
            )
        }
    }
}

/// Gives a removed region's space to a neighbour that shares a full edge
/// with it, so the union stays a rectangle. Leaves a gap when none does,
/// until the next "tidy".
fn absorb(saved: &mut BTreeMap<String, Rect>, gone: &Rect) {
    let e = 1e-9;
    let close = |a: f64, b: f64| (a - b).abs() < e;
    let mut best: Option<(String, Rect, f64)> = None;
    for (k, r) in saved.iter() {
        let union = if close(r.y, gone.y) && close(r.h, gone.h) {
            if close(r.x + r.w, gone.x) || close(gone.x + gone.w, r.x) {
                Some(Rect {
                    x: r.x.min(gone.x),
                    w: r.w + gone.w,
                    ..*r
                })
            } else {
                None
            }
        } else if close(r.x, gone.x) && close(r.w, gone.w) {
            if close(r.y + r.h, gone.y) || close(gone.y + gone.h, r.y) {
                Some(Rect {
                    y: r.y.min(gone.y),
                    h: r.h + gone.h,
                    ..*r
                })
            } else {
                None
            }
        } else {
            None
        };
        if let Some(u) = union {
            let edge = if close(r.y, gone.y) { r.h } else { r.w };
            if best.as_ref().is_none_or(|b| edge > b.2) {
                best = Some((k.clone(), u, edge));
            }
        }
    }
    if let Some((k, u, _)) = best {
        saved.insert(k, u);
    }
}

#[cfg(test)]
mod tests {
    use crate::{Options, State, TreeNode, layout};

    use super::*;

    fn tree(repos: &[(&str, f64)]) -> Tree<String> {
        let mut nodes = vec![TreeNode {
            key: "ws".to_string(),
            children: (1..=repos.len()).collect(),
            weight: 0.0,
            anchor: Some(String::new()),
            header: false,
            inset: false,
        }];
        for (name, w) in repos {
            nodes.push(TreeNode {
                key: name.to_string(),
                children: vec![],
                weight: *w,
                anchor: Some(format!("r/{name}")),
                header: true,
                inset: true,
            });
        }
        Tree { nodes }
    }

    #[test]
    fn anchored_repos_keep_their_place_when_weights_change() {
        let opts = Options::default();
        let mut state = State::default();
        let first = layout(
            &tree(&[("api", 50.0), ("web", 50.0)]),
            &[],
            &mut state,
            &opts,
        );
        let second = layout(
            &tree(&[("api", 500.0), ("web", 50.0)]),
            &[],
            &mut state,
            &opts,
        );
        assert_eq!(first, second);
        state.tidy();
        let tidied = layout(
            &tree(&[("api", 500.0), ("web", 50.0)]),
            &[],
            &mut state,
            &opts,
        );
        assert!(tidied[1].area() > tidied[2].area() * 5.0);
    }

    #[test]
    fn a_new_repo_takes_space_from_one_sibling_only() {
        let opts = Options::default();
        let mut state = State::default();
        let before = layout(
            &tree(&[("api", 50.0), ("sdk", 50.0), ("web", 50.0)]),
            &[],
            &mut state,
            &opts,
        );
        let after = layout(
            &tree(&[("api", 50.0), ("sdk", 50.0), ("web", 50.0), ("zz", 50.0)]),
            &[],
            &mut state,
            &opts,
        );
        let moved = (1..=3).filter(|i| before[*i] != after[*i]).count();
        assert_eq!(moved, 1);
        let total: f64 = (1..=4).map(|i| after[i].area()).sum();
        let before_total: f64 = (1..=3).map(|i| before[i].area()).sum();
        assert!((total - before_total).abs() < 1e-6);
    }

    #[test]
    fn a_removed_repo_hands_its_space_to_a_neighbour() {
        let opts = Options::default();
        let mut state = State::default();
        layout(
            &tree(&[("api", 50.0), ("web", 50.0)]),
            &[],
            &mut state,
            &opts,
        );
        let after = layout(&tree(&[("api", 50.0)]), &[], &mut state, &opts);
        assert!((after[1].area() - after[0].area()).abs() < 1e-6);
    }

    #[test]
    fn anchors_round_trip_through_json() {
        let mut state: State<String> = State::default();
        layout(
            &tree(&[("api", 50.0), ("web", 50.0)]),
            &[],
            &mut state,
            &Options::default(),
        );
        let json = serde_json::to_string(&state.anchors).unwrap();
        let back: Anchors = serde_json::from_str(&json).unwrap();
        assert_eq!(back, state.anchors);
        assert_eq!(back.regions[""].len(), 2);
    }
}
