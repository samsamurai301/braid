//! The rewrite corpus (03-architecture.md, "Testing strategy"): scripted
//! histories against real git with expected blame per line, for a Claude
//! Code and a Codex session each.
//!
//! The git hooks run the real provenance code while git runs them, because
//! some of what it reads (`CHERRY_PICK_HEAD`, `.git/rebase-merge`) exists
//! only at that moment: each hook re-runs this test binary on `hook_entry`.

#![allow(clippy::unwrap_used)]

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use braid_git::Repo;
use braid_prov::carry::{self, GitHook};
use braid_prov::links::{Links, in_commit, live};
use braid_prov::{
    AI_REF, AgentId, AuthorshipLog, BRAID_REF, Blamer, BraidNote, Capture, Grade, Kind, Ledger,
    SessionInfo, blame, counts, inserted_lines, session_key,
};

/// What a hook does when git runs it; a no-op in a normal test run.
#[test]
fn hook_entry() {
    let Ok(name) = std::env::var("BRAID_TEST_HOOK") else {
        return;
    };
    let args: Vec<String> = std::env::var("BRAID_TEST_HOOK_ARGS")
        .unwrap_or_default()
        .split_whitespace()
        .map(str::to_string)
        .collect();
    let mut stdin = String::new();
    if name == "post-rewrite" {
        std::io::stdin().read_to_string(&mut stdin).unwrap();
    }
    let home = PathBuf::from(std::env::var("BRAID_TEST_HOME").unwrap());
    let ledger = Ledger::open_in(&home).unwrap();
    let repo = Repo::open(&std::env::current_dir().unwrap()).unwrap();
    let hook = GitHook::from_args(&name, &args, &stdin).unwrap();
    carry::handle(Some(&ledger), &repo, &hook).unwrap();
}

const TOOLS: [(&str, &str); 2] = [("claude", "cc-session-1"), ("codex", "thr_codex_1")];

struct Lab {
    _tmp: tempfile::TempDir,
    home: PathBuf,
    dir: PathBuf,
    repo: Repo,
    ledger: Ledger,
    session: SessionInfo,
}

fn run_git(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> String {
    let (ok, out) = try_git(dir, args, env);
    assert!(ok, "git {args:?}: {out}");
    out
}

/// Runs git and says whether it succeeded, with its output.
fn try_git(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> (bool, String) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Ana")
        .env("GIT_AUTHOR_EMAIL", "ana@example.com")
        .env("GIT_COMMITTER_NAME", "Ana")
        .env("GIT_COMMITTER_EMAIL", "ana@example.com")
        .env("GIT_EDITOR", "true")
        .envs(env.iter().copied())
        .stdin(Stdio::null())
        .output()
        .unwrap();
    if out.status.success() {
        (
            true,
            String::from_utf8_lossy(&out.stdout).trim().to_string(),
        )
    } else {
        (
            false,
            format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
        )
    }
}

impl Lab {
    fn new(tool: &str, id: &str) -> Lab {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let dir = tmp.path().join("repo");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(dir.join("src")).unwrap();
        run_git(&dir, &["init", "-q"], &[]);
        let hooks = tmp.path().join("hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        let exe = std::env::current_exe().unwrap();
        for name in ["post-commit", "post-rewrite", "post-merge"] {
            let script = format!(
                "#!/bin/sh\nBRAID_TEST_HOOK={name} BRAID_TEST_HOOK_ARGS=\"$*\" BRAID_TEST_HOME='{home}' \
                 '{exe}' --exact hook_entry --test-threads=1 -q --nocapture >>'{home}/hook.log' 2>&1 \
                 || echo \"{name} $*: failed\" >> '{home}/hook-errors'\n",
                home = home.display(),
                exe = exe.display(),
            );
            let path = hooks.join(name);
            std::fs::write(&path, script).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        run_git(
            &dir,
            &["config", "core.hooksPath", &hooks.display().to_string()],
            &[],
        );
        let repo = Repo::open(&dir).unwrap();
        let ledger = Ledger::open_in(&home).unwrap();
        let session = SessionInfo {
            key: session_key(tool, id),
            agent: AgentId::new(tool, id, "test-model"),
            braid_session: Some("01JTESTSESSION".into()),
        };
        let lab = Lab {
            _tmp: tmp,
            home,
            dir,
            repo,
            ledger,
            session,
        };
        lab.human_write("README.md", "# demo\n");
        lab.commit("init");
        lab
    }

    fn git(&self, args: &[&str]) -> String {
        run_git(&self.dir, args, &[])
    }

    fn git_env(&self, args: &[&str], env: &[(&str, &str)]) -> String {
        run_git(&self.dir, args, env)
    }

    /// Runs git expecting it to stop, as a conflict does.
    fn git_stops(&self, args: &[&str]) {
        let (ok, out) = try_git(&self.dir, args, &[]);
        assert!(!ok, "git {args:?} was expected to stop: {out}");
    }

    fn read(&self, path: &str) -> String {
        std::fs::read_to_string(self.dir.join(path)).unwrap_or_default()
    }

    fn human_write(&self, path: &str, text: &str) {
        let full = self.dir.join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, text).unwrap();
    }

    /// An agent's tool call: what it inserted goes to the ledger.
    fn agent_write(&self, path: &str, text: &str) {
        let before = self.read(path);
        self.human_write(path, text);
        let (inserted, removed) = inserted_lines(&before, text);
        self.ledger
            .record(&Capture {
                session: self.session.clone(),
                worktree: self.dir.clone(),
                path: path.to_string(),
                inserted,
                removed,
            })
            .unwrap();
    }

    fn agent_append(&self, path: &str, text: &str) {
        let now = self.read(path);
        self.agent_write(path, &format!("{now}{text}"));
    }

    fn commit(&self, msg: &str) -> String {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", msg]);
        self.head()
    }

    fn head(&self) -> String {
        self.git(&["rev-parse", "HEAD"])
    }

    /// `a` AI, `m` mixed, `h` human, `?` unknown, per line of the working tree.
    fn kinds(&self, path: &str) -> String {
        self.no_hook_errors();
        let lines = blame(Some(&self.ledger), &self.repo, path, None).unwrap();
        // The overlay's blamer reads all notes at once; it must agree.
        let eager = Blamer::eager(self.repo.clone()).unwrap();
        assert_eq!(
            eager.blame(Some(&self.ledger), path).unwrap(),
            lines,
            "{path}"
        );
        for l in &lines {
            match l.kind {
                Kind::Ai | Kind::Mixed => {
                    assert_eq!(l.grade, Grade::A, "{path}:{} grade", l.line);
                    assert_eq!(l.agent.as_ref().unwrap().tool, self.session.agent.tool);
                }
                Kind::Unknown => assert_eq!(l.grade, Grade::U),
                Kind::Human => {}
            }
        }
        lines
            .iter()
            .map(|l| match l.kind {
                Kind::Ai => 'a',
                Kind::Mixed => 'm',
                Kind::Human => 'h',
                Kind::Unknown => '?',
            })
            .collect()
    }

    fn note(&self, commit: &str) -> Option<AuthorshipLog> {
        self.repo
            .note(AI_REF, commit)
            .unwrap()
            .map(|t| AuthorshipLog::parse(&t).unwrap())
    }

    fn no_hook_errors(&self) {
        let errors = std::fs::read_to_string(self.home.join("hook-errors")).unwrap_or_default();
        let log = std::fs::read_to_string(self.home.join("hook.log")).unwrap_or_default();
        assert!(errors.is_empty(), "hooks failed: {errors}\n{log}");
    }

    /// Writes an interactive-rebase todo list and runs the rebase.
    fn rebase_i(&self, onto: &str, todo: &str) {
        let todo_file = self.home.join("todo");
        std::fs::write(&todo_file, todo).unwrap();
        let editor = format!("cp '{}'", todo_file.display());
        self.git_env(
            &["rebase", "-q", "-i", onto],
            &[("GIT_SEQUENCE_EDITOR", &editor)],
        );
    }
}

const CART: &str = "export function total(items) {\n  return items.reduce((sum, item) => sum + item.price, 0);\n}\n";

fn each_tool(f: impl Fn(&Lab)) {
    for (tool, id) in TOOLS {
        let lab = Lab::new(tool, id);
        f(&lab);
        lab.no_hook_errors();
    }
}

#[test]
fn a_commit_seals_agent_lines_and_leaves_the_rest_unknown() {
    each_tool(|lab| {
        lab.agent_write("src/cart.ts", CART);
        lab.human_write("src/cart.ts", &format!("{CART}// reviewed\n"));
        let c = lab.commit("cart");
        assert_eq!(lab.kinds("src/cart.ts"), "aaa?");

        let log = lab.note(&c).unwrap();
        assert_eq!(log.meta.schema_version, "authorship/3.0.0");
        assert_eq!(log.meta.base_commit_sha, c);
        let rec = &log.meta.sessions[&lab.session.key];
        assert_eq!(rec.agent_id, lab.session.agent);
        let text = lab.repo.note(AI_REF, &c).unwrap().unwrap();
        assert!(text.starts_with(&format!("src/cart.ts\n  {}::t_", lab.session.key)));
        assert!(text.contains(" 1-3\n---\n"));
        let braid = BraidNote::parse(&lab.repo.note(BRAID_REF, &c).unwrap().unwrap()).unwrap();
        assert_eq!(braid.grade(&lab.session.key), Some(Grade::A));
        assert_eq!(
            braid.sessions[&lab.session.key].session.as_deref(),
            Some("01JTESTSESSION")
        );
        // Sealed lines leave the ledger.
        assert!(lab.ledger.pending(&lab.dir, None).unwrap().is_empty());
        // Unknown is never counted as human.
        let readme = blame(Some(&lab.ledger), &lab.repo, "README.md", None).unwrap();
        assert_eq!(counts(&readme).human, 0);
        assert_eq!(counts(&readme).unknown, 1);
    });
}

#[test]
fn sealing_a_commit_again_changes_nothing() {
    each_tool(|lab| {
        lab.agent_write("src/cart.ts", CART);
        lab.human_write("src/cart.ts", &format!("{CART}// reviewed\n"));
        lab.agent_write("src/m.ts", CART);
        lab.human_write("src/m.ts", &CART.replace("item.price", "item.cost"));
        let c = lab.commit("cart");
        assert_eq!(lab.kinds("src/m.ts"), "ama");
        let ai = lab.repo.note(AI_REF, &c).unwrap();
        let braid = lab.repo.note(BRAID_REF, &c).unwrap();
        assert!(ai.is_some() && braid.is_some());
        // braidd sealed it and then the shim did too, or a hook ran twice.
        carry::handle(Some(&lab.ledger), &lab.repo, &GitHook::PostCommit).unwrap();
        assert_eq!(lab.repo.note(AI_REF, &c).unwrap(), ai);
        assert_eq!(lab.repo.note(BRAID_REF, &c).unwrap(), braid);
        assert_eq!(lab.kinds("src/cart.ts"), "aaa?");
        assert_eq!(lab.kinds("src/m.ts"), "ama");
    });
}

#[test]
fn amend_keeps_attribution_and_drops_the_old_note() {
    each_tool(|lab| {
        lab.agent_write("src/cart.ts", CART);
        let old = lab.commit("cart");
        lab.human_write("src/cart.ts", &format!("// cart\n{CART}// end\n"));
        lab.agent_append("src/cart.ts", "export const VERSION = 2;\n");
        lab.git(&["commit", "-qa", "--amend", "-m", "cart, amended"]);
        let new = lab.head();
        assert_ne!(old, new);
        assert_eq!(lab.kinds("src/cart.ts"), "?aaa?a");
        assert!(lab.note(&old).is_none());
        assert!(lab.repo.note(BRAID_REF, &old).unwrap().is_none());
        assert!(lab.note(&new).is_some());
    });
}

/// A commit links to every session that wrote it, and each session back to
/// the commits that still hold its lines, whatever a rewrite does to them.
#[test]
fn commits_and_sessions_link_both_ways_through_rewrites() {
    each_tool(|lab| {
        let other = SessionInfo {
            key: session_key("codex", "thr_other"),
            agent: AgentId::new("codex", "thr_other", "gpt-5.6-luna"),
            braid_session: Some("01JOTHER".into()),
        };
        let as_other = |path: &str, text: &str| {
            lab.human_write(path, text);
            lab.ledger
                .record(&Capture {
                    session: other.clone(),
                    worktree: lab.dir.clone(),
                    path: path.into(),
                    inserted: text.lines().map(str::to_string).collect(),
                    removed: Vec::new(),
                })
                .unwrap();
        };
        let mut links = Links::default();
        let mut written = |key: &str| -> Vec<(String, u64, u64)> {
            links.refresh(&lab.repo).unwrap();
            live(&lab.repo, links.of_session(key))
                .unwrap()
                .into_iter()
                .map(|(w, c)| (c.subject, w.lines, w.mixed))
                .collect()
        };

        lab.git(&["checkout", "-qb", "feat"]);
        lab.agent_write("src/cart.ts", CART);
        lab.human_write("src/cart.ts", &CART.replace("item.price", "item.cost"));
        as_other("src/pay.ts", "export const pay = 1;\n");
        let sha = lab.commit("both");
        let shares = in_commit(&lab.repo, &sha).unwrap();
        assert_eq!(shares.len(), 2);
        assert_eq!(shares[0].key, lab.session.key);
        assert_eq!((shares[0].lines, shares[0].mixed), (2, 1));
        assert_eq!(shares[1].agent, other.agent);
        assert_eq!(shares[1].session.as_deref(), Some("01JOTHER"));
        assert_eq!((shares[1].lines, shares[1].grade), (1, Grade::A));
        assert_eq!(written(&lab.session.key), [("both".into(), 2, 1)]);
        assert_eq!(written(&other.key), [("both".into(), 1, 0)]);

        lab.git(&["commit", "-q", "--amend", "-m", "both, amended"]);
        assert_eq!(written(&other.key), [("both, amended".into(), 1, 0)]);
        // Pushed, so a remote branch keeps this version from here on.
        lab.git(&["update-ref", "refs/remotes/origin/feat", "HEAD"]);

        lab.git(&["checkout", "-q", "main"]);
        lab.human_write("LICENSE", "MIT\n");
        lab.commit("license");
        lab.git(&["checkout", "-q", "feat"]);
        lab.git(&["rebase", "-q", "main"]);
        assert_eq!(in_commit(&lab.repo, &lab.head()).unwrap().len(), 2);
        assert_eq!(written(&lab.session.key), [("both, amended".into(), 2, 1)]);
        assert_eq!(written(&other.key), [("both, amended".into(), 1, 0)]);

        // It knows both it was made from, the first one's note long gone.
        let last = lab.head();
        let note = lab.git(&["notes", "--ref=refs/notes/braid", "show", "HEAD"]);
        assert_eq!(BraidNote::parse(&note).unwrap().replaces.len(), 2);

        // Back to what was pushed: that is what counts again, whatever a
        // stash or Braid's undo still sits on.
        lab.git(&["update-ref", "refs/braid/undo/1", &last]);
        std::fs::write(lab.dir.join("LICENSE"), "changed\n").unwrap();
        lab.git(&["stash", "-q"]);
        lab.git(&["reset", "-q", "--hard", "origin/feat"]);
        assert_eq!(written(&other.key), [("both, amended".into(), 1, 0)]);
        lab.git(&["reset", "-q", "--hard", &last]);
        assert_eq!(written(&other.key), [("both, amended".into(), 1, 0)]);
        lab.git(&["update-ref", "-d", "refs/remotes/origin/feat"]);

        // Thrown away: no branch reaches it any more.
        lab.git(&["checkout", "-q", "main"]);
        lab.git(&["branch", "-qD", "feat"]);
        assert!(written(&other.key).is_empty());
    });
}

/// Rewording the last commit while the agent keeps working: the pending
/// lines aren't in the amended commit, so they mustn't be spent on the
/// lines it took from the old one (its `}`, or a person's blank line).
#[test]
fn amend_leaves_unrelated_pending_agent_work_pending() {
    each_tool(|lab| {
        lab.agent_write("src/cart.ts", CART);
        lab.human_write("src/cart.ts", &format!("{CART}\n"));
        lab.commit("cart");
        assert_eq!(lab.kinds("src/cart.ts"), "aaa?");
        lab.agent_append("src/cart.ts", "export function f() {\n\n  return 1;\n}\n");
        lab.git(&["commit", "-q", "--amend", "-m", "cart, better message"]);
        assert_eq!(lab.kinds("src/cart.ts"), "aaa?aaaa");
        assert_eq!(lab.ledger.pending(&lab.dir, None).unwrap().len(), 4);
        lab.commit("more");
        assert_eq!(lab.kinds("src/cart.ts"), "aaa?aaaa");
        assert!(lab.ledger.pending(&lab.dir, None).unwrap().is_empty());
    });
}

#[test]
fn rebase_onto_a_moved_base_recomputes_line_numbers() {
    each_tool(|lab| {
        lab.human_write("src/cart.ts", "// header\n// a\n// b\n// c\n");
        lab.commit("base");
        lab.git(&["checkout", "-qb", "feat"]);
        lab.agent_append("src/cart.ts", CART);
        lab.commit("feat");
        lab.git(&["checkout", "-q", "main"]);
        lab.human_write(
            "src/cart.ts",
            "// license\n// line 2\n// header\n// a\n// b\n// c\n",
        );
        lab.commit("license");
        lab.git(&["checkout", "-q", "feat"]);
        lab.git(&["rebase", "-q", "main"]);
        assert_eq!(lab.kinds("src/cart.ts"), "??????aaa");
        let log = lab.note(&lab.head()).unwrap();
        assert_eq!(log.files[0].1[0].ranges.to_string(), "7-9");
    });
}

#[test]
fn squash_and_fixup_in_an_interactive_rebase_combine_attribution() {
    each_tool(|lab| {
        lab.git(&["checkout", "-qb", "feat"]);
        lab.agent_write("src/x.ts", "export const a = 1;\nexport const b = 2;\n");
        let c1 = lab.commit("one");
        lab.agent_append("src/x.ts", "export const c = 3;\nexport const d = 4;\n");
        let c2 = lab.commit("two");
        lab.rebase_i("main", &format!("pick {c1}\nsquash {c2}\n"));
        let squashed = lab.head();
        assert_eq!(lab.git(&["rev-list", "--count", "main..HEAD"]), "1");
        assert_eq!(lab.kinds("src/x.ts"), "aaaa");
        assert!(lab.note(&squashed).is_some());

        lab.agent_append("src/x.ts", "export const e = 5;\n");
        lab.git(&["add", "-A"]);
        lab.git(&["commit", "-q", &format!("--fixup={squashed}")]);
        lab.git_env(
            &["rebase", "-q", "-i", "--autosquash", "main"],
            &[("GIT_SEQUENCE_EDITOR", "true")],
        );
        assert_eq!(lab.git(&["rev-list", "--count", "main..HEAD"]), "1");
        assert_eq!(lab.kinds("src/x.ts"), "aaaaa");
    });
}

#[test]
fn reordering_commits_keeps_each_files_authors() {
    each_tool(|lab| {
        lab.git(&["checkout", "-qb", "feat"]);
        lab.agent_write("src/p.ts", "export const p = 1;\nexport const q = 2;\n");
        let c1 = lab.commit("agent");
        lab.human_write("src/q.ts", "export const human = true;\n");
        let c2 = lab.commit("person");
        lab.rebase_i("main", &format!("pick {c2}\npick {c1}\n"));
        assert_eq!(lab.kinds("src/p.ts"), "aa");
        assert_eq!(lab.kinds("src/q.ts"), "?");
    });
}

#[test]
fn an_edit_stop_with_more_agent_work_is_attributed_after_the_rebase() {
    each_tool(|lab| {
        lab.git(&["checkout", "-qb", "feat"]);
        lab.agent_write("src/e.ts", "export const one = 1;\n");
        let c1 = lab.commit("one");
        lab.rebase_i("main", &format!("edit {c1}\n"));
        lab.agent_append("src/e.ts", "export const two = 2;\n");
        lab.git(&["commit", "-qa", "--amend", "--no-edit"]);
        lab.git(&["rebase", "--continue"]);
        assert_eq!(lab.kinds("src/e.ts"), "aa");
    });
}

/// Splitting a commit at an `edit` stop: git maps the original only to
/// the last of the new commits, so the first one was never sealed.
#[test]
fn splitting_a_commit_at_an_edit_stop_keeps_both_halves() {
    each_tool(|lab| {
        lab.git(&["checkout", "-qb", "feat"]);
        lab.agent_write("src/a.ts", "export const a1 = 1;\nexport const a2 = 2;\n");
        lab.agent_write("src/b.ts", "export const b1 = 1;\nexport const b2 = 2;\n");
        let c1 = lab.commit("both");
        lab.rebase_i("main", &format!("edit {c1}\n"));
        lab.git(&["reset", "-q", "HEAD^"]);
        lab.git(&["add", "src/a.ts"]);
        lab.git(&["commit", "-qm", "a only"]);
        lab.git(&["add", "src/b.ts"]);
        lab.git(&["commit", "-qm", "b only"]);
        lab.git(&["rebase", "--continue"]);
        assert_eq!(lab.git(&["rev-list", "--count", "main..HEAD"]), "2");
        assert_eq!(lab.kinds("src/a.ts"), "aa");
        assert_eq!(lab.kinds("src/b.ts"), "aa");
        assert!(lab.note(&lab.head()).is_some());
        assert!(lab.note(&lab.git(&["rev-parse", "HEAD^"])).is_some());
    });
}

/// New commits made at stops of a rebase onto a moved base: the picked
/// commit itself was rewritten too, and the mapping names only the last.
#[test]
fn commits_made_at_rebase_stops_are_sealed() {
    each_tool(|lab| {
        lab.git(&["checkout", "-qb", "feat"]);
        lab.agent_write("src/e.ts", "export const one = 1;\n");
        let c1 = lab.commit("one");
        lab.agent_write("src/f.ts", "export const f = 1;\n");
        let c2 = lab.commit("two");
        lab.git(&["checkout", "-q", "main"]);
        lab.human_write("other.md", "x\n");
        lab.commit("other");
        lab.git(&["checkout", "-q", "feat"]);
        lab.rebase_i("main", &format!("edit {c1}\npick {c2}\nbreak\n"));
        lab.agent_write("src/n.ts", "export const inserted = 42;\n");
        lab.commit("inserted during the stop");
        lab.git(&["rebase", "--continue"]);
        // Stopped at the `break`, after the last pick.
        lab.agent_write("src/z.ts", "export const last = 9;\n");
        lab.commit("made at the break");
        lab.git(&["rebase", "--continue"]);
        assert_eq!(lab.git(&["rev-list", "--count", "main..HEAD"]), "4");
        for path in ["src/e.ts", "src/n.ts", "src/f.ts", "src/z.ts"] {
            assert_eq!(lab.kinds(path), "a", "{path}");
        }
        assert!(lab.ledger.pending(&lab.dir, None).unwrap().is_empty());
    });
}

#[test]
fn cherry_pick_carries_attribution_to_the_new_commit() {
    each_tool(|lab| {
        lab.git(&["checkout", "-qb", "feat"]);
        lab.agent_write("src/y.ts", CART);
        let c = lab.commit("feat");
        lab.git(&["checkout", "-q", "main"]);
        lab.human_write("other.md", "unrelated\n");
        lab.commit("other");
        lab.git(&["cherry-pick", &c]);
        assert_ne!(lab.head(), c);
        assert_eq!(lab.kinds("src/y.ts"), "aaa");
        // The source keeps its note.
        assert!(lab.note(&c).is_some());
    });
}

/// A `-x` line naming a commit this clone never had (a patch picked
/// elsewhere) is no reason to fail: the commit is sealed from the ledger.
#[test]
fn a_cherry_pick_line_naming_a_missing_commit_is_ignored() {
    each_tool(|lab| {
        lab.agent_write("src/p.ts", CART);
        lab.git(&["add", "-A"]);
        lab.git(&[
            "commit",
            "-qm",
            "patch\n\n(cherry picked from commit 0123456789abcdef0123456789abcdef01234567)",
        ]);
        assert_eq!(lab.kinds("src/p.ts"), "aaa");
    });
}

/// A cherry-pick that stops on a conflict is finished by `git commit` or
/// `cherry-pick --continue`; either way `CHERRY_PICK_HEAD` is gone by
/// post-commit and the reflog says `commit (cherry-pick): …`. With `-x`
/// the message names the source even when the author date changed.
#[test]
fn a_cherry_pick_finished_after_a_conflict_carries_attribution() {
    let finishes: [(&str, &[&str]); 3] = [
        ("", &["commit", "-q", "--no-edit"]),
        ("", &["cherry-pick", "--continue"]),
        (
            "-x",
            &["commit", "-q", "--no-edit", "--date=2001-02-03T04:05:06"],
        ),
    ];
    for (pick, finish) in finishes {
        each_tool(|lab| {
            lab.human_write("c.txt", "base\n");
            lab.commit("c base");
            lab.git(&["checkout", "-qb", "feat"]);
            lab.agent_write("src/y.ts", CART);
            lab.human_write("c.txt", "feat\n");
            let c = lab.commit("feat");
            lab.git(&["checkout", "-q", "main"]);
            lab.human_write("c.txt", "main\n");
            lab.commit("main");
            let pick: Vec<&str> = ["cherry-pick", pick, &c]
                .into_iter()
                .filter(|a| !a.is_empty())
                .collect();
            lab.git_stops(&pick);
            lab.human_write("c.txt", "resolved\n");
            lab.git(&["add", "-A"]);
            lab.git(finish);
            assert_ne!(lab.head(), c);
            assert_eq!(lab.kinds("src/y.ts"), "aaa", "{pick:?}, then {finish:?}");
        });
    }
}

#[test]
fn merge_squash_moves_attribution_into_the_next_commit() {
    each_tool(|lab| {
        lab.git(&["checkout", "-qb", "side"]);
        lab.agent_write("src/z.ts", "export const z1 = 1;\n");
        lab.commit("z1");
        lab.agent_append("src/z.ts", "export const z2 = 2;\n");
        lab.commit("z2");
        lab.git(&["checkout", "-q", "main"]);
        lab.git(&["merge", "-q", "--squash", "side"]);
        lab.git(&["commit", "-q", "--no-edit"]);
        assert_eq!(lab.kinds("src/z.ts"), "aa");
    });
}

/// Pending lines are kept per file, so a file renamed before its lines
/// were committed lost them: across a `merge --squash` whose branch
/// renamed the file, and a rename before the first commit.
#[test]
fn pending_lines_follow_a_renamed_file() {
    each_tool(|lab| {
        lab.git(&["checkout", "-qb", "side"]);
        lab.agent_write("src/a.ts", CART);
        lab.commit("a");
        lab.git(&["mv", "src/a.ts", "src/b.ts"]);
        lab.commit("rename");
        lab.git(&["checkout", "-q", "main"]);
        lab.git(&["merge", "-q", "--squash", "side"]);
        lab.git(&["commit", "-q", "--no-edit"]);
        assert_eq!(lab.kinds("src/b.ts"), "aaa");

        lab.agent_write(
            "src/c.ts",
            "export const moved = 1;\nexport const along = 2;\n",
        );
        std::fs::rename(lab.dir.join("src/c.ts"), lab.dir.join("src/d.ts")).unwrap();
        lab.commit("d");
        assert_eq!(lab.kinds("src/d.ts"), "aa");
        assert!(lab.ledger.pending(&lab.dir, None).unwrap().is_empty());
    });
}

/// The other side: a line still in its own file stays that file's, so a
/// person's identical line elsewhere is never taken for it.
#[test]
fn a_pending_line_still_in_its_file_is_not_lent_to_another() {
    each_tool(|lab| {
        lab.agent_write("src/a.ts", "export const shared = 1;\n");
        lab.human_write("src/b.ts", "export const shared = 1;\n");
        lab.git(&["add", "src/b.ts"]);
        lab.git(&["commit", "-qm", "b only"]);
        assert_eq!(lab.kinds("src/b.ts"), "?");
        assert_eq!(lab.kinds("src/a.ts"), "a");

        // Nor is a stray `}` of a file someone deleted: that file didn't
        // move here.
        lab.agent_write("src/gone.ts", CART);
        std::fs::remove_file(lab.dir.join("src/gone.ts")).unwrap();
        lab.human_write("src/c.ts", "export function mine() {\n  return 1;\n}\n");
        lab.git(&["add", "src/c.ts"]);
        lab.git(&["commit", "-qm", "c"]);
        assert_eq!(lab.kinds("src/c.ts"), "???");
    });
}

#[test]
fn reset_soft_then_commit_keeps_attribution() {
    each_tool(|lab| {
        lab.agent_write("src/r.ts", "export const r1 = 1;\n");
        lab.commit("r1");
        lab.agent_append("src/r.ts", "export const r2 = 2;\n");
        lab.commit("r2");
        lab.git(&["reset", "-q", "--soft", "HEAD~2"]);
        lab.git(&["commit", "-qm", "r squashed"]);
        assert_eq!(lab.kinds("src/r.ts"), "aa");
    });
}

/// An agent iterating on one function over three commits, squashed with
/// `reset --soft`: most of what the dropped commits attributed was
/// replaced by the last of them, which is no sign the reset was unrelated.
#[test]
fn reset_soft_over_iterations_keeps_the_last_version() {
    each_tool(|lab| {
        lab.agent_write(
            "src/r.ts",
            "export function v1(alpha) {\n  const first = alpha * 2;\n  return first + 1;\n}\n",
        );
        lab.commit("v1");
        lab.agent_write(
            "src/r.ts",
            "export function v2(beta) {\n  const second = beta * 3;\n  return second + 7;\n}\n",
        );
        lab.commit("v2");
        lab.agent_write(
            "src/r.ts",
            "export function v3(gamma) {\n  const third = gamma * 5;\n  return third + 9;\n}\n",
        );
        lab.commit("v3");
        lab.git(&["reset", "-q", "--soft", "HEAD~3"]);
        lab.git(&["commit", "-qm", "squashed"]);
        assert_eq!(lab.kinds("src/r.ts"), "aaaa");
    });
}

#[test]
fn a_hard_reset_does_not_lend_attribution_to_new_human_work() {
    each_tool(|lab| {
        lab.agent_write(
            "src/h.ts",
            "export function agentOnly(a) {\n  const x = a * 2;\n  const y = x + 1;\n  return y;\n}\n",
        );
        lab.commit("agent");
        lab.git(&["reset", "-q", "--hard", "HEAD~1"]);
        lab.human_write("src/h.ts", "export function mine() {\n  return 1;\n}\n");
        lab.commit("mine");
        assert_eq!(lab.kinds("src/h.ts"), "???");
    });
}

#[test]
fn reformatting_never_takes_lines_from_their_authors() {
    each_tool(|lab| {
        lab.agent_write("src/f.ts", CART);
        // Re-indented before the commit: still the agent's lines.
        lab.human_write("src/f.ts", &CART.replace("  return", "    return"));
        lab.commit("cart");
        assert_eq!(lab.kinds("src/f.ts"), "aaa");
        // A whitespace-only commit afterwards: blame ignores it.
        lab.human_write("src/f.ts", &CART.replace("  return", "\treturn"));
        lab.commit("tabs");
        assert_eq!(lab.kinds("src/f.ts"), "aaa");
    });
}

#[test]
fn a_person_editing_an_agent_line_makes_it_mixed() {
    each_tool(|lab| {
        lab.agent_write("src/m.ts", CART);
        lab.human_write("src/m.ts", &CART.replace("item.price", "item.cost"));
        lab.commit("cart");
        assert_eq!(lab.kinds("src/m.ts"), "ama");
        // Mixed lines live in Braid's note, not in the Git AI one.
        let c = lab.head();
        let log = lab.note(&c).unwrap();
        assert_eq!(log.files[0].1[0].ranges.to_string(), "1,3");
        let braid = BraidNote::parse(&lab.repo.note(BRAID_REF, &c).unwrap().unwrap()).unwrap();
        assert_eq!(braid.mixed_lines().len(), 1);
        // A rebase carries mixed lines too.
        lab.human_write("other.md", "x\n");
        lab.commit("other");
        lab.rebase_i("HEAD~2", &format!("pick {}\npick {c}\n", lab.head()));
        assert_eq!(lab.kinds("src/m.ts"), "ama");
    });
}

/// Two similar agent lines, and a person edits the first: the second is
/// still exactly the agent's, so it mustn't be spent as the first one's
/// close match. Before the commit (blame) and after it (sealing).
#[test]
fn an_exact_match_is_never_taken_by_a_close_one() {
    each_tool(|lab| {
        lab.agent_write(
            "src/m.ts",
            "const alpha = items.map((x) => x.id).filter(Boolean);\nconst beta = items.map((x) => x.name).filter(Boolean);\n",
        );
        lab.human_write(
            "src/m.ts",
            "const alpha = items.map((x) => x.key).filter(Boolean);\nconst beta = items.map((x) => x.name).filter(Boolean);\n",
        );
        assert_eq!(lab.kinds("src/m.ts"), "ma");
        lab.commit("m");
        assert_eq!(lab.kinds("src/m.ts"), "ma");
    });
}

const SEVEN: &str = "// top\n// 1\n// 2\n// 3\n// 4\n// 5\n// bottom\n";
const AGENT_TWO: &str = "export const agentOne = 1;\nexport const agentTwo = 2;\n";

/// `git stash`, a commit, `git stash pop`: the agent's lines were off the
/// disk while the commit was sealed, and must still be the agent's after.
#[test]
fn stashed_agent_work_survives_a_commit_made_meanwhile() {
    each_tool(|lab| {
        lab.human_write("src/f.ts", SEVEN);
        lab.commit("f");
        lab.agent_append("src/f.ts", AGENT_TWO);
        lab.git(&["stash", "-q"]);
        lab.human_write("src/f.ts", &SEVEN.replace("top", "TOP"));
        lab.commit("typo");
        lab.git(&["stash", "pop", "-q"]);
        assert_eq!(lab.kinds("src/f.ts"), "???????aa");
        lab.commit("agent work");
        assert_eq!(lab.kinds("src/f.ts"), "???????aa");

        // Once the stash is gone, so are lines that never came back.
        lab.agent_append("src/f.ts", "export const dropped = 3;\n");
        lab.git(&["stash", "-q"]);
        lab.git(&["stash", "drop", "-q"]);
        lab.human_write(
            "src/f.ts",
            &format!("{}{AGENT_TWO}// more\n", SEVEN.replace("top", "TOP")),
        );
        lab.commit("more");
        assert!(lab.ledger.pending(&lab.dir, None).unwrap().is_empty());
    });
}

/// `rebase --autostash` puts the agent's uncommitted lines aside while it
/// replays commits, and back after.
#[test]
fn autostashed_agent_work_survives_a_rebase() {
    each_tool(|lab| {
        lab.human_write("src/f.ts", SEVEN);
        lab.commit("f");
        lab.git(&["checkout", "-qb", "feat"]);
        lab.human_write("src/f.ts", &SEVEN.replace("top", "TOP"));
        lab.commit("typo");
        lab.git(&["checkout", "-q", "main"]);
        lab.human_write("other.md", "x\n");
        lab.commit("other");
        lab.git(&["checkout", "-q", "feat"]);
        lab.agent_append("src/f.ts", AGENT_TWO);
        lab.git(&["rebase", "-q", "--autostash", "main"]);
        assert_eq!(lab.kinds("src/f.ts"), "???????aa");
        assert_eq!(lab.ledger.pending(&lab.dir, None).unwrap().len(), 2);
    });
}

#[test]
fn uncommitted_agent_lines_show_in_blame() {
    each_tool(|lab| {
        lab.agent_write("src/new.ts", "export const fresh = 1;\n");
        lab.human_write("README.md", "# demo\nmore\n");
        assert_eq!(lab.kinds("src/new.ts"), "a");
        assert_eq!(lab.kinds("README.md"), "??");
        lab.agent_append("README.md", "agent line\n");
        assert_eq!(lab.kinds("README.md"), "??a");
    });
}

/// Another Git AI tool's note on `commit`: a person's line, a legacy
/// prompt's line and another agent's session, each with metadata Braid
/// doesn't know, plus a version and an unknown top-level field.
fn foreign_note(commit: &str, path: &str, human: u32, prompt: u32, session: u32) -> String {
    format!(
        "{path}\n  h_0123456789abcd {human}\n  9f86d081884c7d65 {prompt}\n  s_00000000c0ffee::t_00000000000001 {session}\n---\n{{
  \"schema_version\": \"authorship/3.0.0\",
  \"git_ai_version\": \"1.4.5\",
  \"base_commit_sha\": \"{commit}\",
  \"prompts\": {{
    \"9f86d081884c7d65\": {{
      \"agent_id\": {{ \"tool\": \"cursor\", \"id\": \"c-1\", \"model\": \"gpt-5\" }},
      \"total_additions\": 1
    }}
  }},
  \"sessions\": {{
    \"s_00000000c0ffee\": {{
      \"agent_id\": {{ \"tool\": \"opencode\", \"id\": \"o-1\", \"model\": \"m\" }},
      \"human_author\": \"Ana <ana@example.com>\",
      \"custom_attributes\": {{ \"team\": \"web\" }},
      \"origin\": \"cli\"
    }}
  }},
  \"humans\": {{ \"h_0123456789abcd\": {{ \"author\": \"Ana <ana@example.com>\", \"editor\": \"zed\" }} }},
  \"future_field\": [1, 2]
}}
"
    )
}

/// Everything [`foreign_note`] says is still in `log`.
fn assert_foreign_kept(log: &AuthorshipLog) {
    let m = &log.meta;
    assert_eq!(m.git_ai_version.as_deref(), Some("1.4.5"));
    assert_eq!(m.extra["future_field"], serde_json::json!([1, 2]));
    assert_eq!(m.prompts["9f86d081884c7d65"]["total_additions"], 1);
    assert_eq!(m.humans["h_0123456789abcd"].extra["editor"], "zed");
    let s = &m.sessions["s_00000000c0ffee"];
    assert_eq!(s.agent_id.tool, "opencode");
    assert_eq!(s.human_author.as_deref(), Some("Ana <ana@example.com>"));
    assert_eq!(s.custom_attributes.as_ref().unwrap()["team"], "web");
    assert_eq!(s.extra["origin"], "cli");
}

/// Who blame says wrote each line: the tool, or `person` for a person.
fn authors(lab: &Lab, path: &str) -> Vec<String> {
    blame(Some(&lab.ledger), &lab.repo, path, None)
        .unwrap()
        .iter()
        .map(|l| match (l.kind, &l.agent) {
            (Kind::Human, _) => "person".to_string(),
            (Kind::Unknown, _) => "?".to_string(),
            (_, Some(a)) => a.tool.clone(),
            (_, None) => "agent?".to_string(),
        })
        .collect()
}

#[test]
fn sealing_merges_into_another_tools_note_on_the_commit() {
    each_tool(|lab| {
        lab.git(&["config", "core.hooksPath", "/dev/null"]);
        lab.agent_write("src/g.ts", CART);
        let extra = "// by hand\nexport const fromCursor = 1;\nexport const fromOpenCode = 2;\n";
        lab.human_write("src/g.ts", &format!("{CART}{extra}"));
        let c = lab.commit("g");
        // Another tool's post-commit hook ran before Braid's.
        lab.repo
            .set_note(AI_REF, &c, &foreign_note(&c, "src/g.ts", 4, 5, 6))
            .unwrap();
        let report = carry::post_commit(Some(&lab.ledger), &lab.repo)
            .unwrap()
            .unwrap();
        assert_eq!((report.ai, report.human, report.unknown), (5, 1, 0));
        let tool = lab.session.agent.tool.clone();
        assert_eq!(
            authors(lab, "src/g.ts"),
            [&tool, &tool, &tool, "person", "cursor", "opencode"]
        );
        let log = lab.note(&c).unwrap();
        assert_foreign_kept(&log);
        assert_eq!(
            log.meta.sessions[&lab.session.key].agent_id,
            lab.session.agent
        );
    });
}

/// File names git quotes: a quote, a tab, a newline, and one that reads
/// like the note's own divider. Each is sealed and read back.
#[test]
fn files_with_awkward_names_are_sealed_and_blamed() {
    each_tool(|lab| {
        let names = [
            "src/my \"q\" file.ts",
            "src/tab\there.ts",
            "src/new\nline.ts",
            "---",
        ];
        for name in names {
            lab.agent_write(name, CART);
        }
        let c = lab.commit("awkward");
        for name in names {
            assert_eq!(lab.kinds(name), "aaa", "{name:?}");
        }
        let log = lab.note(&c).unwrap();
        let mut noted: Vec<&str> = log.files.iter().map(|(p, _)| p.as_str()).collect();
        noted.sort_unstable();
        let mut want = names.to_vec();
        want.sort_unstable();
        assert_eq!(noted, want);
    });
}

/// Notes arrive with fetched refs. One whose ranges claim far more lines
/// than its files have must cost no more than its size: blame and sealing
/// walk runs only as far as the file goes, and a note over the cap is
/// treated as unreadable (its lines stay unknown).
#[test]
fn a_note_claiming_millions_of_lines_costs_nothing() {
    each_tool(|lab| {
        lab.human_write("src/x.ts", "export const a = 1;\nexport const b = 2;\n");
        let c = lab.commit("x");
        let note = |ranges: &str, files: usize| {
            let attest: String = (0..files)
                .map(|i| {
                    let path = if i == 0 {
                        "src/x.ts".to_string()
                    } else {
                        format!("src/f{i}.ts")
                    };
                    format!("{path}\n  9f86d081884c7d65 {ranges}\n")
                })
                .collect();
            format!(
                "{attest}---\n{{\"schema_version\": \"authorship/3.0.0\", \"base_commit_sha\": \"{c}\", \"prompts\": {{\"9f86d081884c7d65\": {{\"agent_id\": {{\"tool\": \"cursor\", \"id\": \"c\", \"model\": \"m\"}}}}}}}}\n"
            )
        };
        let started = std::time::Instant::now();
        // Under the cap: read as runs, and both lines are cursor's.
        lab.repo.set_note(AI_REF, &c, &note("1-999999", 3)).unwrap();
        assert_eq!(authors(lab, "src/x.ts"), ["cursor", "cursor"]);
        let eager = Blamer::eager(lab.repo.clone()).unwrap();
        assert_eq!(eager.blame(Some(&lab.ledger), "src/x.ts").unwrap().len(), 2);
        // A rebase carries them by reading only the two lines there are.
        lab.git(&["commit", "-q", "--amend", "-m", "x, again"]);
        assert_eq!(authors(lab, "src/x.ts"), ["cursor", "cursor"]);
        // Over it: unreadable, so unknown.
        let head = lab.head();
        lab.repo
            .set_note(AI_REF, &head, &note("1-999999", 6))
            .unwrap();
        assert_eq!(authors(lab, "src/x.ts"), ["?", "?"]);
        let ms = started.elapsed().as_millis();
        assert!(ms < 5000, "took {ms} ms");
    });
}

#[test]
fn sealing_never_removes_or_rewrites_a_note_braid_did_not_write() {
    each_tool(|lab| {
        lab.git(&["config", "core.hooksPath", "/dev/null"]);
        // A person's commit, which another tool noted; Braid finds nothing.
        lab.human_write(
            "src/h.ts",
            "export const h = 1;\nexport const i = 2;\nexport const j = 3;\n",
        );
        let c = lab.commit("h");
        let note = foreign_note(&c, "src/h.ts", 1, 2, 3);
        lab.repo.set_note(AI_REF, &c, &note).unwrap();
        carry::post_commit(Some(&lab.ledger), &lab.repo).unwrap();
        assert_eq!(
            lab.repo.note(AI_REF, &c).unwrap().as_deref(),
            Some(note.as_str())
        );

        // A note Braid can't read is left as it is, even with agent lines to seal.
        lab.agent_write("src/k.ts", CART);
        let k = lab.commit("k");
        lab.repo
            .set_note(AI_REF, &k, "not a Git AI v3 note\n")
            .unwrap();
        carry::post_commit(Some(&lab.ledger), &lab.repo).unwrap();
        assert_eq!(
            lab.repo.note(AI_REF, &k).unwrap().as_deref(),
            Some("not a Git AI v3 note\n")
        );
        // Nor does an amend take it away from the old commit.
        let hooks = lab.home.parent().unwrap().join("hooks");
        lab.git(&["config", "core.hooksPath", &hooks.display().to_string()]);
        lab.git(&["commit", "-q", "--amend", "-m", "k, again"]);
        assert_eq!(
            lab.repo.note(AI_REF, &k).unwrap().as_deref(),
            Some("not a Git AI v3 note\n")
        );
    });
}

#[test]
fn another_tools_lines_keep_their_metadata_through_rewrites() {
    each_tool(|lab| {
        lab.human_write("src/base.ts", "// a\n");
        lab.commit("base");
        lab.git(&["checkout", "-qb", "feat"]);
        lab.agent_write("src/g.ts", CART);
        lab.human_write(
            "src/g.ts",
            &format!(
                "{CART}// by hand\nexport const fromCursor = 1;\nexport const fromOpenCode = 2;\n"
            ),
        );
        let c = lab.commit("work");
        // The other tool notes its lines after Braid sealed the commit.
        let mut log = lab.note(&c).unwrap();
        let theirs = AuthorshipLog::parse(&foreign_note(&c, "src/g.ts", 4, 5, 6)).unwrap();
        log.files[0].1.extend(theirs.files[0].1.clone());
        let ours = log.meta.sessions.clone();
        log.meta = theirs.meta;
        log.meta.sessions.extend(ours);
        lab.repo.set_note(AI_REF, &c, &log.to_text()).unwrap();
        let tool = lab.session.agent.tool.clone();
        let expected = [&tool, &tool, &tool, "person", "cursor", "opencode"];
        assert_eq!(authors(lab, "src/g.ts"), expected);

        // A rebase onto a moved base: every line keeps its author.
        lab.git(&["checkout", "-q", "main"]);
        lab.human_write("src/base.ts", "// license\n// a\n");
        lab.commit("license");
        lab.git(&["checkout", "-q", "feat"]);
        lab.git(&["rebase", "-q", "main"]);
        assert_eq!(authors(lab, "src/g.ts"), expected);
        assert_foreign_kept(&lab.note(&lab.head()).unwrap());

        // An amend: the new note carries it all, the old one goes.
        let before = lab.head();
        lab.git(&["commit", "-q", "--amend", "-m", "work, reworded"]);
        assert_eq!(authors(lab, "src/g.ts"), expected);
        assert_foreign_kept(&lab.note(&lab.head()).unwrap());
        assert!(lab.note(&before).is_none());
    });
}

/// The budget is 100 ms for 1,000 lines in a release build
/// (03-architecture.md); debug builds get more room.
#[test]
fn sealing_a_thousand_agent_lines_is_quick() {
    let lab = Lab::new("claude", "cc-big");
    lab.git(&["config", "core.hooksPath", "/dev/null"]);
    let text: String = (0..1000)
        .map(|i| format!("export const value{i} = compute({i}, \"{i}\");\n"))
        .collect();
    lab.agent_write("src/big.ts", &text);
    lab.commit("big");
    let started = std::time::Instant::now();
    let report = carry::post_commit(Some(&lab.ledger), &lab.repo)
        .unwrap()
        .unwrap();
    let ms = started.elapsed().as_millis();
    assert_eq!(report.ai, 1000);
    let budget = if cfg!(debug_assertions) { 1000 } else { 100 };
    assert!(ms < budget, "sealing 1,000 lines took {ms} ms");
    eprintln!("sealed 1,000 lines in {ms} ms");
}

/// The worst case for mixed matching: every committed line misses the
/// ledger, so each one is compared with the pending lines it might be an
/// edit of. 2,000 against 2,000 used to compare every pair, tokenizing the
/// line again each time (975 ms in a release build).
#[test]
fn sealing_lines_that_miss_a_full_ledger_is_quick() {
    let budget = if cfg!(debug_assertions) { 2000 } else { 200 };
    // A machine busy with other tests can hold one try up, not all three.
    let mut took = Vec::new();
    while took.len() < 3 && took.iter().all(|ms| *ms >= budget) {
        took.push(seal_what_misses());
    }
    assert!(
        took.iter().any(|ms| *ms < budget),
        "sealing 2,000 lines against 2,000 took {took:?} ms"
    );
}

/// Milliseconds to seal 2,000 lines a person wrote over 2,000 of an agent's.
fn seal_what_misses() -> u128 {
    let lab = Lab::new("claude", "cc-mixed");
    lab.git(&["config", "core.hooksPath", "/dev/null"]);
    let n = 2000;
    let agent: String = (0..n)
        .map(|i| format!("let w{i}a = q{i}b(r{i}c, s{i}d, t{i}e, u{i}f);\n"))
        .collect();
    lab.agent_write("src/big.ts", &agent);
    // A person rewrote it all, keeping every tenth line as an edit.
    let human: String = (0..n)
        .map(|i| {
            if i % 10 == 0 {
                format!("let w{i}a = q{i}b(r{i}c, s{i}d, t{i}e, u{i}f, extra);\n")
            } else {
                format!("zz{i} yy{i} xx{i} vv{i} kk{i} jj{i}\n")
            }
        })
        .collect();
    lab.human_write("src/big.ts", &human);
    lab.commit("big");
    let started = std::time::Instant::now();
    let report = carry::post_commit(Some(&lab.ledger), &lab.repo)
        .unwrap()
        .unwrap();
    let ms = started.elapsed().as_millis();
    assert_eq!(report.mixed, n / 10);
    assert_eq!(report.unknown, n - n / 10);
    assert_eq!(report.ai, 0);
    eprintln!("sealed 2,000 lines against 2,000 pending in {ms} ms");
    ms
}
