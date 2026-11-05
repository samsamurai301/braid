//! End-to-end tests of indexing and identity against real git repos.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::Command;

use braid_graph::{NodeId, NodeKind, Workspace};

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "init.defaultBranch=main",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn write(dir: &Path, rel: &str, text: &str) {
    let path = dir.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn lines(n: usize, tag: &str) -> String {
    (0..n).map(|i| format!("{tag} line {i}\n")).collect()
}

struct Fixture {
    _tmp: tempfile::TempDir,
    home: PathBuf,
    root: PathBuf,
    manifest: PathBuf,
}

impl Fixture {
    fn new() -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let root = tmp.path().join("acme");
        let web = root.join("web");
        let api = root.join("api");
        for repo in [&web, &api] {
            std::fs::create_dir_all(repo).unwrap();
            git(repo, &["init", "-q"]);
        }
        write(
            &web,
            "package.json",
            r#"{"name":"@acme/web","dependencies":{"@acme/sdk":"1"},"devDependencies":{"vite":"7"}}"#,
        );
        write(&web, "src/cart/useCart.ts", &lines(20, "cart"));
        write(&web, "src/pay.ts", &lines(10, "pay"));
        write(&web, "packages/ui/package.json", r#"{"name":"@acme/ui"}"#);
        write(&web, "packages/ui/button.tsx", &lines(4, "button"));
        git(&web, &["add", "-A"]);
        git(&web, &["commit", "-qm", "first"]);
        write(&api, "main.go", &lines(8, "main"));
        git(&api, &["add", "-A"]);
        git(&api, &["commit", "-qm", "first"]);

        let report = braid_ws::init_workspace(&root, 4, &home).unwrap();
        Fixture {
            root: report.manifest_path.parent().unwrap().to_path_buf(),
            manifest: report.manifest_path,
            home,
            _tmp: tmp,
        }
    }

    fn web(&self) -> PathBuf {
        self.root.join("web")
    }

    fn open(&self) -> Workspace {
        Workspace::open(&self.manifest, &self.home).unwrap()
    }
}

fn id_at(ws: &Workspace, repo: &str, path: &str) -> Option<NodeId> {
    let g = ws.graph();
    let repo_id = g
        .nodes()
        .find(|n| n.kind == NodeKind::Repo && n.name == repo)?
        .id;
    g.nodes()
        .find(|n| n.repo == Some(repo_id) && n.kind != NodeKind::Repo && n.path == path)
        .map(|n| n.id)
}

fn repo_id(ws: &Workspace, name: &str) -> NodeId {
    ws.repos().into_iter().find(|r| r.name == name).unwrap().id
}

#[test]
fn indexes_repos_packages_folders_and_files() {
    let fx = Fixture::new();
    write(&fx.web(), "src/new.ts", &lines(5, "new"));
    let ws = fx.open();
    let g = ws.graph();

    let root = g.node(g.root().unwrap()).unwrap();
    assert_eq!(root.kind, NodeKind::Workspace);
    assert_eq!(root.files, 7);

    let web = g.node(repo_id(&ws, "web")).unwrap();
    assert_eq!(web.package.as_deref(), Some("@acme/web"));
    assert_eq!(
        g.deps(web.id),
        &["@acme/sdk".to_string(), "vite".to_string()]
    );

    let ui = g.node(id_at(&ws, "web", "packages/ui").unwrap()).unwrap();
    assert_eq!(ui.kind, NodeKind::Package);
    assert_eq!(ui.package.as_deref(), Some("@acme/ui"));

    let cart = g
        .node(id_at(&ws, "web", "src/cart/useCart.ts").unwrap())
        .unwrap();
    assert_eq!((cart.lines, cart.changes), (20, 20)); // committed just now
    let new = g.node(id_at(&ws, "web", "src/new.ts").unwrap()).unwrap();
    assert_eq!(new.changes, 5); // untracked counts as new lines

    // Containers before files, then by name.
    let src = id_at(&ws, "web", "src").unwrap();
    let names: Vec<&str> = g
        .children(src)
        .iter()
        .map(|id| g.node(*id).unwrap().name.as_str())
        .collect();
    assert_eq!(names, vec!["cart", "new.ts", "pay.ts"]);
}

#[test]
fn restart_keeps_every_id_without_reading_files_again() {
    let fx = Fixture::new();
    let first = fx.open();
    let ids: Vec<(NodeId, String)> = first
        .graph()
        .nodes()
        .map(|n| (n.id, first.graph().display_path(n.id)))
        .collect();
    drop(first);

    let second = fx.open();
    assert_eq!(second.last_scan().read, 0);
    assert_eq!(second.last_scan().reused, 6);
    for (id, path) in ids {
        assert_eq!(second.graph().display_path(id), path);
    }
}

#[test]
fn a_committed_rename_keeps_the_file_id() {
    let fx = Fixture::new();
    let mut ws = fx.open();
    let pay = id_at(&ws, "web", "src/pay.ts").unwrap();

    std::fs::create_dir_all(fx.web().join("src/checkout")).unwrap();
    git(&fx.web(), &["mv", "src/pay.ts", "src/checkout/pay.ts"]);
    write(
        &fx.web(),
        "src/checkout/pay.ts",
        &(lines(10, "pay") + "export {}\n"),
    );
    git(&fx.web(), &["commit", "-qam", "move pay"]);

    let delta = ws.refresh_repo(repo_id(&ws, "web")).unwrap();
    assert_eq!(id_at(&ws, "web", "src/checkout/pay.ts"), Some(pay));
    assert!(
        delta
            .upserts
            .iter()
            .any(|n| n.id == pay && n.path == "src/checkout/pay.ts")
    );
    assert!(!delta.removes.contains(&pay));
}

#[test]
fn an_uncommitted_move_keeps_the_file_id_even_after_a_restart() {
    let fx = Fixture::new();
    let cart = id_at(&fx.open(), "web", "src/cart/useCart.ts").unwrap();

    // A fresh daemon has no signatures in memory; the old content comes
    // from HEAD.
    let mut ws = fx.open();
    std::fs::rename(
        fx.web().join("src/cart/useCart.ts"),
        fx.web().join("src/useBasket.ts"),
    )
    .unwrap();
    ws.refresh_repo(repo_id(&ws, "web")).unwrap();
    assert_eq!(id_at(&ws, "web", "src/useBasket.ts"), Some(cart));
}

#[test]
fn a_renamed_folder_keeps_its_id() {
    let fx = Fixture::new();
    let mut ws = fx.open();
    let folder = id_at(&ws, "web", "src/cart").unwrap();
    let file = id_at(&ws, "web", "src/cart/useCart.ts").unwrap();

    std::fs::rename(fx.web().join("src/cart"), fx.web().join("src/basket")).unwrap();
    ws.refresh_repo(repo_id(&ws, "web")).unwrap();
    assert_eq!(id_at(&ws, "web", "src/basket"), Some(folder));
    assert_eq!(id_at(&ws, "web", "src/basket/useCart.ts"), Some(file));
}

#[test]
fn a_delete_then_a_create_seconds_later_is_a_move() {
    let fx = Fixture::new();
    write(&fx.web(), "src/draft.ts", &lines(30, "draft"));
    let mut ws = fx.open();
    let web = repo_id(&ws, "web");
    let draft = id_at(&ws, "web", "src/draft.ts").unwrap();

    std::fs::remove_file(fx.web().join("src/draft.ts")).unwrap();
    let gone = ws.refresh_repo(web).unwrap();
    assert!(gone.removes.contains(&draft));

    write(
        &fx.web(),
        "lib/draft.ts",
        &(lines(30, "draft") + "// moved\n"),
    );
    ws.refresh_repo(web).unwrap();
    assert_eq!(id_at(&ws, "web", "lib/draft.ts"), Some(draft));
}

#[test]
fn unrelated_new_files_get_new_ids() {
    let fx = Fixture::new();
    let mut ws = fx.open();
    let pay = id_at(&ws, "web", "src/pay.ts").unwrap();
    std::fs::remove_file(fx.web().join("src/pay.ts")).unwrap();
    write(&fx.web(), "src/other.ts", &lines(10, "other"));
    ws.refresh_repo(repo_id(&ws, "web")).unwrap();
    let other = id_at(&ws, "web", "src/other.ts").unwrap();
    assert_ne!(other, pay);
}

#[test]
fn a_missing_repo_is_reported_not_fatal() {
    let fx = Fixture::new();
    std::fs::remove_dir_all(fx.root.join("api")).unwrap();
    let ws = fx.open();
    let api = ws.repos().into_iter().find(|r| r.name == "api").unwrap();
    assert!(api.error.unwrap().contains("not a git repo"));
    assert!(ws.graph().children(api.id).is_empty());
    assert!(ws.graph().node(api.id).is_some());
}

#[test]
fn search_and_log_reach_real_nodes() {
    let fx = Fixture::new();
    let ws = fx.open();
    let hits = ws.graph().search("usecart", 5);
    assert_eq!(ws.graph().display_path(hits[0]), "web/src/cart/useCart.ts");
    let log = ws.log(hits[0], 5).unwrap();
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].subject, "first");
}

#[test]
fn repo_containing_maps_absolute_paths() {
    let fx = Fixture::new();
    let ws = fx.open();
    let web = repo_id(&ws, "web");
    let (repo, rel) = ws
        .repo_containing(&fx.web().canonicalize().unwrap().join("src/pay.ts"))
        .unwrap();
    assert_eq!((repo, rel.as_str()), (web, "src/pay.ts"));
    assert!(ws.repo_containing(Path::new("/elsewhere/x")).is_none());
}
