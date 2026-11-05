//! Braid's map layout (ADR-003).
//!
//! The map is a containment map: every node is a rectangle inside its
//! parent. Two rules keep it stable:
//!
//! - **Anchored tiers** (groups and repos) are laid out once, in an order
//!   that puts related siblings side by side, and saved as anchors. After
//!   that a sibling moves only when one is added or removed, or on "tidy".
//! - **Inside a repo**, folders and files keep path order in an ordered
//!   strip treemap, so a new file lands between its neighbours. A region
//!   resizes only when its weight changes by more than 10%.

mod anchors;
mod order;
mod strip;

use std::collections::HashMap;
use std::hash::Hash;

pub use anchors::Anchors;
use serde::{Deserialize, Serialize};

/// A rectangle in world units.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn center(&self) -> (f64, f64) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    pub fn area(&self) -> f64 {
        self.w * self.h
    }

    /// The area left for children once the label header and gutters are
    /// taken off. Insets scale with the region, so nesting reads the same
    /// at every zoom.
    pub fn inner(&self, header: bool) -> Rect {
        let m = self.w.min(self.h);
        let gutter = m * GUTTER;
        let head = if header {
            (m * HEADER).min(self.h * 0.25)
        } else {
            0.0
        };
        Rect {
            x: self.x + gutter,
            y: self.y + gutter + head,
            w: (self.w - 2.0 * gutter).max(0.0),
            h: (self.h - 2.0 * gutter - head).max(0.0),
        }
    }

    /// Converts to fractions of `outer`, for anchors that scale with their
    /// parent.
    fn relative_to(&self, outer: &Rect) -> Rect {
        let fx = |v: f64, o: f64, s: f64| if s > 0.0 { (v - o) / s } else { 0.0 };
        Rect {
            x: fx(self.x, outer.x, outer.w),
            y: fx(self.y, outer.y, outer.h),
            w: if outer.w > 0.0 { self.w / outer.w } else { 0.0 },
            h: if outer.h > 0.0 { self.h / outer.h } else { 0.0 },
        }
    }

    fn absolute_in(&self, outer: &Rect) -> Rect {
        Rect {
            x: outer.x + self.x * outer.w,
            y: outer.y + self.y * outer.h,
            w: self.w * outer.w,
            h: self.h * outer.h,
        }
    }
}

/// Gutter around children, as a share of a region's shorter side.
const GUTTER: f64 = 0.012;
/// Room for the label plate at the top, as a share of the shorter side.
const HEADER: f64 = 0.045;
/// A region keeps its previous weight until it drifts more than this.
const HYSTERESIS: f64 = 0.10;
/// The smallest file weight: a 20-line file's.
pub const MIN_WEIGHT: f64 = 4.47;

/// A file's weight: the square root of its lines, with a minimum, so a
/// 5,000-line file doesn't swallow its folder and a tiny one stays visible.
pub fn file_weight(lines: u64) -> f64 {
    (lines as f64).sqrt().max(MIN_WEIGHT)
}

/// The tree to lay out. Node 0 is the root.
#[derive(Clone, Debug, Default)]
pub struct Tree<K> {
    pub nodes: Vec<TreeNode<K>>,
}

#[derive(Clone, Debug)]
pub struct TreeNode<K> {
    pub key: K,
    /// Indexes of children, in the order they should appear.
    pub children: Vec<usize>,
    /// The weight of a leaf; containers sum their children.
    pub weight: f64,
    /// Set on nodes of anchored tiers (groups, repos): a name that is the
    /// same on every machine, saved in `.braid/map.json`.
    pub anchor: Option<String>,
    /// Reserve room for a label at the top of this region.
    pub header: bool,
    /// Keep a gutter around the children. Off for levels that aren't drawn
    /// (the workspace, a lone group), so they waste no space.
    pub inset: bool,
}

/// What carries over between layouts: anchors (shared through git) and the
/// weights last used (local).
#[derive(Clone, Debug, Default)]
pub struct State<K> {
    pub anchors: Anchors,
    weights: HashMap<K, f64>,
}

impl<K> State<K> {
    pub fn new(anchors: Anchors) -> Self {
        Self {
            anchors,
            weights: HashMap::new(),
        }
    }

    /// Forgets every anchor and weight, so the next layout starts fresh.
    pub fn tidy(&mut self) {
        self.anchors = Anchors::default();
        self.weights.clear();
    }
}

/// The world the root fills.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub width: f64,
    pub height: f64,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            width: 1600.0,
            height: 1000.0,
        }
    }
}

/// Lays out `tree`, returning one rectangle per node index.
///
/// `edges` are relations between any two nodes (package dependencies);
/// they decide the order of anchored siblings on their first layout.
pub fn layout<K: Clone + Eq + Hash>(
    tree: &Tree<K>,
    edges: &[(usize, usize, f64)],
    state: &mut State<K>,
    opts: &Options,
) -> Vec<Rect> {
    let n = tree.nodes.len();
    let mut rects = vec![Rect::default(); n];
    if n == 0 {
        return rects;
    }
    let weights = settle_weights(tree, state);
    let parents = parents(tree);

    rects[0] = Rect {
        x: 0.0,
        y: 0.0,
        w: opts.width,
        h: opts.height,
    };
    let mut stack = vec![0usize];
    while let Some(i) = stack.pop() {
        let node = &tree.nodes[i];
        if node.children.is_empty() {
            continue;
        }
        let inner = if node.inset {
            rects[i].inner(node.header)
        } else {
            rects[i]
        };
        let anchored = node
            .children
            .iter()
            .all(|c| tree.nodes[*c].anchor.is_some());
        if anchored {
            let parent_key = node.anchor.clone().unwrap_or_default();
            anchors::place(
                tree,
                i,
                &parent_key,
                inner,
                &weights,
                &lift_edges(tree, &parents, i, edges),
                &mut state.anchors,
                &mut rects,
            );
        } else {
            let items: Vec<(usize, f64)> =
                node.children.iter().map(|c| (*c, weights[*c])).collect();
            strip::layout(&items, inner, &mut rects);
        }
        stack.extend(node.children.iter().copied());
    }
    rects
}

/// Leaf and container weights with hysteresis: a node keeps the weight it
/// was last laid out with until the real one drifts more than 10%.
fn settle_weights<K: Clone + Eq + Hash>(tree: &Tree<K>, state: &mut State<K>) -> Vec<f64> {
    let n = tree.nodes.len();
    let mut out = vec![0.0; n];
    // Children before parents.
    let mut order = Vec::with_capacity(n);
    let mut stack = vec![0usize];
    while let Some(i) = stack.pop() {
        order.push(i);
        stack.extend(tree.nodes[i].children.iter().copied());
    }
    let mut next = HashMap::with_capacity(n);
    for &i in order.iter().rev() {
        let node = &tree.nodes[i];
        let real = if node.children.is_empty() {
            node.weight.max(MIN_WEIGHT)
        } else {
            node.children.iter().map(|c| out[*c]).sum::<f64>()
        };
        let kept = match state.weights.get(&node.key) {
            Some(&old) if old > 0.0 && ((real - old) / old).abs() <= HYSTERESIS => old,
            _ => real,
        };
        out[i] = kept;
        next.insert(node.key.clone(), kept);
    }
    state.weights = next;
    out
}

fn parents<K>(tree: &Tree<K>) -> Vec<Option<usize>> {
    let mut p = vec![None; tree.nodes.len()];
    for (i, node) in tree.nodes.iter().enumerate() {
        for c in &node.children {
            p[*c] = Some(i);
        }
    }
    p
}

/// Maps edges between any nodes onto the children of `container` that hold
/// them, summing weights; edges inside one child are dropped.
fn lift_edges<K>(
    tree: &Tree<K>,
    parents: &[Option<usize>],
    container: usize,
    edges: &[(usize, usize, f64)],
) -> HashMap<(usize, usize), f64> {
    let child_of = |mut n: usize| -> Option<usize> {
        loop {
            let p = parents[n]?;
            if p == container {
                return Some(n);
            }
            n = p;
        }
    };
    let mut out = HashMap::new();
    if tree.nodes[container].children.len() < 2 {
        return out;
    }
    for &(a, b, w) in edges {
        if let (Some(ca), Some(cb)) = (child_of(a), child_of(b))
            && ca != cb
        {
            let key = (ca.min(cb), ca.max(cb));
            *out.entry(key).or_insert(0.0) += w;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaf(key: &str, weight: f64) -> TreeNode<String> {
        TreeNode {
            key: key.into(),
            children: vec![],
            weight,
            anchor: None,
            header: false,
            inset: true,
        }
    }

    fn folder(key: &str, children: Vec<usize>) -> TreeNode<String> {
        TreeNode {
            key: key.into(),
            children,
            weight: 0.0,
            anchor: None,
            header: true,
            inset: true,
        }
    }

    fn inside(inner: &Rect, outer: &Rect) -> bool {
        let e = 1e-9;
        inner.x >= outer.x - e
            && inner.y >= outer.y - e
            && inner.x + inner.w <= outer.x + outer.w + e
            && inner.y + inner.h <= outer.y + outer.h + e
    }

    #[test]
    fn children_stay_inside_parents_and_areas_follow_weights() {
        let tree = Tree {
            nodes: vec![
                folder("root", vec![1, 4]),
                folder("src", vec![2, 3]),
                leaf("src/a", 30.0),
                leaf("src/b", 10.0),
                leaf("README", 10.0),
            ],
        };
        let mut state = State::default();
        let rects = layout(&tree, &[], &mut state, &Options::default());
        for (i, node) in tree.nodes.iter().enumerate() {
            for c in &node.children {
                assert!(inside(&rects[*c], &rects[i].inner(node.header)));
            }
        }
        let ratio = rects[2].area() / rects[3].area();
        assert!((ratio - 3.0).abs() < 1e-6, "{ratio}");
    }

    #[test]
    fn small_weight_changes_dont_move_anything() {
        let mut tree = Tree {
            nodes: vec![
                folder("root", vec![1, 2, 3]),
                leaf("a", 20.0),
                leaf("b", 20.0),
                leaf("c", 20.0),
            ],
        };
        let mut state = State::default();
        let opts = Options::default();
        let before = layout(&tree, &[], &mut state, &opts);
        tree.nodes[2].weight = 21.5; // +7.5%
        let after = layout(&tree, &[], &mut state, &opts);
        assert_eq!(before, after);
        tree.nodes[2].weight = 30.0; // +50%
        let grown = layout(&tree, &[], &mut state, &opts);
        assert!(grown[2].area() > before[2].area());
    }

    #[test]
    fn file_weight_has_a_floor() {
        assert_eq!(file_weight(0), MIN_WEIGHT);
        assert!((file_weight(10_000) - 100.0).abs() < 1e-9);
    }
}
