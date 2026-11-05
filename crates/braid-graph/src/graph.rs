use std::cmp::Ordering;
use std::collections::HashMap;

use crate::model::{Delta, Node, NodeId, NodeKind};

/// The code graph for one workspace: nodes plus the containment tree.
#[derive(Clone, Default, Debug)]
pub struct Graph {
    nodes: HashMap<NodeId, Node>,
    children: HashMap<NodeId, Vec<NodeId>>,
    root: Option<NodeId>,
    deps: HashMap<NodeId, Vec<String>>,
}

impl Graph {
    /// Builds the tree from nodes, sorts children (containers first, then by
    /// name) and sums lines, files and changes up the tree.
    pub(crate) fn build(nodes: Vec<Node>, deps: HashMap<NodeId, Vec<String>>) -> Graph {
        let mut graph = Graph {
            nodes: nodes.into_iter().map(|n| (n.id, n)).collect(),
            children: HashMap::new(),
            root: None,
            deps,
        };
        for node in graph.nodes.values() {
            match node.parent {
                Some(p) if graph.nodes.contains_key(&p) => {
                    graph.children.entry(p).or_default().push(node.id)
                }
                Some(_) => {}
                None if node.kind == NodeKind::Workspace => graph.root = Some(node.id),
                None => {}
            }
        }
        let nodes = &graph.nodes;
        for list in graph.children.values_mut() {
            list.sort_by(|a, b| child_order(&nodes[a], &nodes[b]));
        }
        if let Some(root) = graph.root {
            graph.aggregate(root);
        }
        graph
    }

    fn aggregate(&mut self, root: NodeId) {
        // Post-order without recursion: visit, then sum children into parents.
        let mut order = Vec::with_capacity(self.nodes.len());
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            order.push(id);
            if let Some(kids) = self.children.get(&id) {
                stack.extend(kids.iter().copied());
            }
        }
        for id in order.into_iter().rev() {
            let Some(kids) = self.children.get(&id) else {
                if let Some(n) = self.nodes.get_mut(&id)
                    && n.kind.is_container()
                {
                    n.lines = 0;
                    n.files = 0;
                    n.changes = 0;
                }
                continue;
            };
            let (mut lines, mut files, mut changes) = (0, 0, 0);
            for k in kids {
                let n = &self.nodes[k];
                lines += n.lines;
                files += n.files;
                changes += n.changes;
            }
            if let Some(n) = self.nodes.get_mut(&id) {
                n.lines = lines;
                n.files = files;
                n.changes = changes;
            }
        }
    }

    pub fn root(&self) -> Option<NodeId> {
        self.root
    }

    pub fn node(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(&id)
    }

    pub fn children(&self, id: NodeId) -> &[NodeId] {
        self.children.get(&id).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    pub fn nodes(&self) -> impl Iterator<Item = &Node> {
        self.nodes.values()
    }

    /// The `package.json` dependency names of a repo or package.
    pub fn deps(&self, id: NodeId) -> &[String] {
        self.deps.get(&id).map(Vec::as_slice).unwrap_or(&[])
    }

    /// The node and its ancestors, from the root down.
    pub fn lineage(&self, id: NodeId) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut cur = Some(id);
        while let Some(c) = cur {
            let Some(n) = self.nodes.get(&c) else { break };
            out.push(c);
            cur = n.parent;
        }
        out.reverse();
        out
    }

    /// `repo/path` for code nodes, the name otherwise.
    pub fn display_path(&self, id: NodeId) -> String {
        let Some(n) = self.nodes.get(&id) else {
            return String::new();
        };
        match (n.kind, n.repo.and_then(|r| self.nodes.get(&r))) {
            (NodeKind::Package | NodeKind::Folder | NodeKind::File, Some(repo)) => {
                format!("{}/{}", repo.name, n.path)
            }
            _ => n.name.clone(),
        }
    }

    /// Fly-to search over names and paths. Exact names first, then
    /// prefixes, substrings and finally in-order letter matches.
    pub fn search(&self, query: &str, limit: usize) -> Vec<NodeId> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        let mut hits: Vec<(u32, usize, NodeId)> = Vec::new();
        for n in self.nodes.values() {
            if n.kind == NodeKind::Workspace {
                continue;
            }
            let name = n.name.to_lowercase();
            let path = self.display_path(n.id).to_lowercase();
            let score = if name == q {
                100
            } else if name.starts_with(&q) {
                80
            } else if name.contains(&q) {
                60
            } else if path.contains(&q) {
                40
            } else if subsequence(&q, &path) {
                10
            } else {
                continue;
            };
            hits.push((score, path.len(), n.id));
        }
        hits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
        hits.into_iter().take(limit).map(|h| h.2).collect()
    }

    /// The changes that turn `old` into `new`.
    pub fn diff(old: &Graph, new: &Graph) -> Delta {
        let mut delta = Delta::default();
        for (id, node) in &new.nodes {
            if old.nodes.get(id) != Some(node) {
                delta.upserts.push(node.clone());
            }
        }
        for id in old.nodes.keys() {
            if !new.nodes.contains_key(id) {
                delta.removes.push(*id);
            }
        }
        // Parents before children, so a client can apply upserts in order.
        delta
            .upserts
            .sort_by_key(|n| (n.kind.code(), n.path.matches('/').count()));
        delta.removes.sort();
        delta
    }

    pub(crate) fn into_nodes(self) -> (HashMap<NodeId, Node>, HashMap<NodeId, Vec<String>>) {
        (self.nodes, self.deps)
    }
}

fn child_order(a: &Node, b: &Node) -> Ordering {
    let rank = |n: &Node| if n.kind.is_container() { 0 } else { 1 };
    rank(a)
        .cmp(&rank(b))
        .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        .then_with(|| a.name.cmp(&b.name))
}

fn subsequence(needle: &str, hay: &str) -> bool {
    let mut it = hay.chars();
    needle.chars().all(|c| it.any(|h| h == c))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(kind: NodeKind, parent: Option<NodeId>, name: &str, lines: u64) -> Node {
        Node {
            id: NodeId::random(),
            kind,
            parent,
            repo: None,
            name: name.into(),
            path: name.into(),
            lines,
            files: u64::from(kind == NodeKind::File),
            changes: lines / 10,
            binary: false,
            package: None,
        }
    }

    #[test]
    fn sums_up_the_tree_and_orders_containers_first() {
        let ws = node(NodeKind::Workspace, None, "ws", 0);
        let dir = node(NodeKind::Folder, Some(ws.id), "zeta", 0);
        let a = node(NodeKind::File, Some(dir.id), "a.ts", 100);
        let b = node(NodeKind::File, Some(ws.id), "Alpha.ts", 50);
        let c = node(NodeKind::File, Some(dir.id), "b.ts", 20);
        let g = Graph::build(
            vec![ws.clone(), dir.clone(), a.clone(), b.clone(), c],
            HashMap::new(),
        );
        let root = g.node(ws.id).unwrap();
        assert_eq!((root.lines, root.files, root.changes), (170, 3, 10 + 5 + 2));
        assert_eq!(g.children(ws.id), &[dir.id, b.id]);
        assert_eq!(g.lineage(a.id), vec![ws.id, dir.id, a.id]);
    }

    #[test]
    fn search_ranks_exact_then_prefix_then_substring() {
        let ws = node(NodeKind::Workspace, None, "ws", 0);
        let exact = node(NodeKind::File, Some(ws.id), "cart", 1);
        let prefix = node(NodeKind::File, Some(ws.id), "cartItem.ts", 1);
        let inner = node(NodeKind::File, Some(ws.id), "useCart.ts", 1);
        let other = node(NodeKind::File, Some(ws.id), "pay.ts", 1);
        let g = Graph::build(
            vec![ws, exact.clone(), prefix.clone(), inner.clone(), other],
            HashMap::new(),
        );
        assert_eq!(g.search("Cart", 10), vec![exact.id, prefix.id, inner.id]);
        assert!(g.search("  ", 10).is_empty());
    }

    #[test]
    fn diff_lists_changed_new_and_removed_nodes() {
        let ws = node(NodeKind::Workspace, None, "ws", 0);
        let a = node(NodeKind::File, Some(ws.id), "a", 1);
        let b = node(NodeKind::File, Some(ws.id), "b", 1);
        let old = Graph::build(vec![ws.clone(), a.clone(), b.clone()], HashMap::new());
        let mut a2 = a.clone();
        a2.lines = 9;
        let c = node(NodeKind::File, Some(ws.id), "c", 1);
        let new = Graph::build(vec![ws.clone(), a2, c.clone()], HashMap::new());
        let d = Graph::diff(&old, &new);
        let ups: Vec<NodeId> = d.upserts.iter().map(|n| n.id).collect();
        assert!(ups.contains(&ws.id) && ups.contains(&a.id) && ups.contains(&c.id));
        assert_eq!(d.removes, vec![b.id]);
    }
}
