use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// A random, sortable node ID (a ULID). Never derived from a path.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NodeId(pub ulid::Ulid);

impl NodeId {
    pub fn random() -> Self {
        Self(ulid::Ulid::new())
    }
}

impl fmt::Display for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl FromStr for NodeId {
    type Err = ulid::DecodeError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        ulid::Ulid::from_string(s).map(Self)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NodeKind {
    Workspace,
    Group,
    Repo,
    Package,
    Folder,
    File,
}

impl NodeKind {
    pub fn is_container(self) -> bool {
        self != NodeKind::File
    }

    pub(crate) fn code(self) -> i64 {
        match self {
            NodeKind::Workspace => 0,
            NodeKind::Group => 1,
            NodeKind::Repo => 2,
            NodeKind::Package => 3,
            NodeKind::Folder => 4,
            NodeKind::File => 5,
        }
    }

    pub(crate) fn from_code(code: i64) -> Option<Self> {
        Some(match code {
            0 => NodeKind::Workspace,
            1 => NodeKind::Group,
            2 => NodeKind::Repo,
            3 => NodeKind::Package,
            4 => NodeKind::Folder,
            5 => NodeKind::File,
            _ => return None,
        })
    }
}

/// One code node on the map.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Node {
    pub id: NodeId,
    pub kind: NodeKind,
    pub parent: Option<NodeId>,
    /// The repo a node belongs to; a repo points at itself.
    pub repo: Option<NodeId>,
    pub name: String,
    /// For a repo: its folder relative to the workspace. For packages,
    /// folders and files: relative to the repo. Empty otherwise.
    pub path: String,
    /// Lines of text, summed for containers.
    pub lines: u64,
    /// Files below a container; 1 for a file.
    pub files: u64,
    /// Lines changed in the Changes window, summed for containers.
    pub changes: u64,
    pub binary: bool,
    /// The `name` from `package.json`, for repos and packages that have one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
}

/// What changed between two graph states.
#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct Delta {
    pub upserts: Vec<Node>,
    pub removes: Vec<NodeId>,
}

impl Delta {
    pub fn is_empty(&self) -> bool {
        self.upserts.is_empty() && self.removes.is_empty()
    }
}
