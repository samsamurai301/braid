//! Turns the graph into a layout tree and back into rectangles per node,
//! and keeps `.braid/map.json` (the shared anchors) up to date.

use std::collections::HashMap;
use std::path::Path;

use braid_graph::{Graph, NodeId, NodeKind};
use braid_map::{Anchors, Options, Rect, State, Tree, TreeNode, file_weight};

pub const WORLD: Options = Options {
    width: 1600.0,
    height: 1000.0,
};

pub fn compute(graph: &Graph, state: &mut State<NodeId>) -> HashMap<NodeId, Rect> {
    let Some(root) = graph.root() else {
        return HashMap::new();
    };
    let several_groups = graph.children(root).len() > 1;
    let mut tree: Tree<NodeId> = Tree {
        nodes: Vec::with_capacity(graph.len()),
    };
    let mut index: HashMap<NodeId, usize> = HashMap::with_capacity(graph.len());
    let mut ids: Vec<NodeId> = Vec::with_capacity(graph.len());

    let make = |id: NodeId, graph: &Graph| -> Option<TreeNode<NodeId>> {
        let n = graph.node(id)?;
        let anchor = match n.kind {
            NodeKind::Workspace => Some(String::new()),
            NodeKind::Group => Some(format!("g/{}", n.name)),
            NodeKind::Repo => {
                let group = n
                    .parent
                    .and_then(|p| graph.node(p))
                    .map_or("", |g| g.name.as_str());
                Some(format!("r/{group}/{}", n.name))
            }
            _ => None,
        };
        let header = match n.kind {
            NodeKind::Workspace | NodeKind::File => false,
            NodeKind::Group => several_groups,
            _ => true,
        };
        // The workspace and a lone group aren't drawn: no gutter for them.
        let inset = match n.kind {
            NodeKind::Workspace => false,
            NodeKind::Group => several_groups,
            _ => true,
        };
        Some(TreeNode {
            key: id,
            children: Vec::new(),
            weight: if n.kind == NodeKind::File {
                file_weight(n.lines)
            } else {
                0.0
            },
            anchor,
            header,
            inset,
        })
    };

    let Some(root_node) = make(root, graph) else {
        return HashMap::new();
    };
    tree.nodes.push(root_node);
    index.insert(root, 0);
    ids.push(root);
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        let at = index[&id];
        for &kid in graph.children(id) {
            let Some(node) = make(kid, graph) else {
                continue;
            };
            let i = tree.nodes.len();
            tree.nodes.push(node);
            tree.nodes[at].children.push(i);
            index.insert(kid, i);
            ids.push(kid);
            stack.push(kid);
        }
    }

    // Package dependencies relate repos for the first ordering.
    let mut by_package: HashMap<&str, usize> = HashMap::new();
    for n in graph.nodes() {
        if let (Some(name), Some(&i)) = (n.package.as_deref(), index.get(&n.id)) {
            by_package.insert(name, i);
        }
    }
    let mut edges = Vec::new();
    for n in graph.nodes() {
        let Some(&from) = index.get(&n.id) else {
            continue;
        };
        for dep in graph.deps(n.id) {
            if let Some(&to) = by_package.get(dep.as_str())
                && to != from
            {
                edges.push((from, to, 1.0));
            }
        }
    }

    let rects = braid_map::layout(&tree, &edges, state, &WORLD);
    ids.into_iter().zip(rects).collect()
}

/// Rounds anchors to six decimals, so `map.json` diffs stay readable.
pub fn round_anchors(anchors: &mut Anchors) {
    let r = |v: f64| (v * 1e6).round() / 1e6;
    for region in anchors.regions.values_mut() {
        for rect in region.values_mut() {
            *rect = Rect {
                x: r(rect.x),
                y: r(rect.y),
                w: r(rect.w),
                h: r(rect.h),
            };
        }
    }
}

pub fn load_anchors(path: &Path) -> Anchors {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save_anchors(path: &Path, anchors: &Anchors) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut text = serde_json::to_string_pretty(anchors).map_err(std::io::Error::other)?;
    text.push('\n');
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(tmp, path)
}
