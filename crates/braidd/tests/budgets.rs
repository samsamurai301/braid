//! The git client's budgets (`docs/plan/06-git-client.md`), measured through
//! the routes the UI calls, in-process: git, Braid's work around it and the
//! JSON, but no socket and no painting.
//!
//! `cargo test`, and so CI, runs a repo a tenth of the size. Its limits are
//! generous, twice the budgets of the big one on the best of nine runs, so
//! they hold on a busy machine; how many git commands each answer takes is
//! held close. The real thing, 100,000 commits and 10,000 files, is
//! `scripts/budgets.sh`.

#![allow(clippy::unwrap_used)]

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::Request;
use braid_git::commands_run;
use serde_json::{Value, json};
use tower::ServiceExt;

const PORT: u16 = 7471;
/// These tests time things and count commands: one at a time.
static ALONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
/// Changed lines in the commit whose details and diff are read.
const CHANGED: usize = 1_000;
const BIG_DIFF: usize = 5_000;

fn git_command(dir: &Path) -> Command {
    let mut c = Command::new("git");
    c.arg("-C")
        .arg(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1");
    c
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = git_command(dir).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

struct Size {
    commits: usize,
    files: usize,
}

fn path_of(i: usize) -> String {
    format!("src/area{}/part{}/file{i}.ts", i / 500, i / 25 % 20)
}

/// `n` lines, some of them the same whatever `mark` is.
fn lines(n: usize, mark: &str) -> String {
    let mut out = String::new();
    for i in 0..n {
        let _ = writeln!(out, "export const value{i} = {{ at: {i}, by: '{mark}' }};");
    }
    out
}

/// A repo with the shape of a real one: every tenth commit merges a side
/// branch, a hundred tags and fifty branches point into the history, and
/// each commit changes one file. Its last two commits change 1,000 lines
/// of one file and 5,000 of another.
fn make(dir: &Path, size: &Size) {
    std::fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q", "-b", "main"]);
    for (k, v) in [
        ("user.name", "Test"),
        ("user.email", "test@example.com"),
        ("commit.gpgsign", "false"),
        ("gc.auto", "0"),
    ] {
        git(dir, &["config", k, v]);
    }
    let mut child = git_command(dir)
        .args(["fast-import", "--quiet", "--force", "--done"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut w = std::io::BufWriter::new(child.stdin.take().unwrap());
    let commit = |branch: &str, mark: usize, at: usize, from: &str, body: &str| {
        let subject = format!("Change number {at}");
        format!(
            "commit {branch}\nmark :{mark}\ncommitter Test <test{}@example.com> {} +0000\ndata {}\n{subject}\n{from}{body}\n",
            at % 40,
            1_600_000_000 + at * 60,
            subject.len(),
        )
    };
    let file =
        |path: &str, text: &str| format!("M 100644 inline {path}\ndata {}\n{text}\n", text.len());
    let mut input = String::new();
    let mut all = String::new();
    for i in 0..size.files {
        all.push_str(&file(&path_of(i), &format!("export const at = {i};\n")));
    }
    input.push_str(&commit("refs/heads/main", 1, 0, "", &all));
    let mut tip = 1;
    for i in 1..size.commits - 1 {
        let mark = i + 1;
        let body = file(
            &path_of(i % size.files),
            &format!("export const at = {i};\n"),
        );
        // The second to last of every ten starts on a side of its own, and
        // the last merges it.
        match i % 10 {
            8 => input.push_str(&commit(
                "refs/heads/side",
                mark,
                i,
                &format!("from :{tip}\n"),
                &body,
            )),
            9 => {
                let from = format!("from :{tip}\nmerge :{}\n", mark - 1);
                input.push_str(&commit("refs/heads/main", mark, i, &from, &body));
                tip = mark;
            }
            _ => {
                input.push_str(&commit(
                    "refs/heads/main",
                    mark,
                    i,
                    &format!("from :{tip}\n"),
                    &body,
                ));
                tip = mark;
            }
        }
        if i % (size.commits / 100).max(1) == 0 {
            let _ = write!(input, "reset refs/tags/v{i}\nfrom :{tip}\n\n");
        }
        if i % (size.commits / 50).max(1) == 0 {
            let _ = write!(input, "reset refs/heads/feat/{i}\nfrom :{tip}\n\n");
        }
        if input.len() > 1 << 20 {
            std::io::Write::write_all(&mut w, input.as_bytes()).unwrap();
            input.clear();
        }
    }
    for (n, name) in [(CHANGED / 2, "wide.ts"), (BIG_DIFF, "big.ts")] {
        let mark = size.commits + n;
        input.push_str(&commit(
            "refs/heads/main",
            mark,
            size.commits + n,
            &format!("from :{tip}\n"),
            &(file("wide.ts", &lines(CHANGED / 2, "one")) + &file(name, &lines(n, "two"))),
        ));
        tip = mark;
    }
    input.push_str(&commit(
        "refs/heads/main",
        size.commits + 1,
        size.commits + 9_000,
        &format!("from :{tip}\n"),
        &file("wide.ts", &lines(CHANGED / 2, "three")),
    ));
    input.push_str("done\n");
    std::io::Write::write_all(&mut w, input.as_bytes()).unwrap();
    drop(w);
    assert!(child.wait().unwrap().success());
    git(dir, &["reset", "-q", "--hard", "main"]);
    // origin is a little behind, as it is on most days.
    git(
        dir,
        &["remote", "add", "origin", "https://example.invalid/web.git"],
    );
    git(dir, &["update-ref", "refs/remotes/origin/main", "main~20"]);
    git(dir, &["branch", "-q", "--set-upstream-to=origin/main"]);
    for i in (0..size.files).step_by(size.files / 40) {
        std::fs::write(dir.join(path_of(i)), "export const at = 'here';\n").unwrap();
    }
    std::fs::write(dir.join("wide.ts"), lines(CHANGED / 2, "disk")).unwrap();
    std::fs::write(dir.join("new.ts"), "export {};\n").unwrap();
}

struct Daemon {
    app: Arc<braidd::AppState>,
    token: String,
    at: String,
    web: PathBuf,
    _tmp: tempfile::TempDir,
}

impl Daemon {
    async fn start(size: &Size) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let web = base.join("acme/web");
        make(&web, size);
        let home = base.join("home");
        braid_ws::init_workspace(&base.join("acme"), 4, &home).unwrap();
        let token = braidd::token::load_or_create(&home).unwrap();
        let app = Arc::new(braidd::AppState::new(home, token.clone(), PORT, false));
        app.load_registry().await;
        let mut d = Daemon {
            app,
            token,
            at: String::new(),
            web,
            _tmp: tmp,
        };
        let list = d.call("GET", "/v1/workspaces", None).await;
        d.at = format!(
            "/v1/repos/{}/{}",
            list[0]["id"].as_str().unwrap(),
            list[0]["repos"][0]["id"].as_str().unwrap()
        );
        d
    }

    async fn call(&self, method: &str, path: &str, body: Option<Value>) -> Value {
        let req = Request::builder()
            .method(method)
            .uri(path)
            .header("host", format!("127.0.0.1:{PORT}"))
            .header("authorization", format!("Bearer {}", self.token))
            .header("content-type", "application/json")
            .body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))
            .unwrap();
        let res = braidd::router(self.app.clone()).oneshot(req).await.unwrap();
        let status = res.status();
        let bytes = axum::body::to_bytes(res.into_body(), 64 << 20)
            .await
            .unwrap();
        let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        assert!(status.is_success(), "{method} {path}: {status} {v}");
        v
    }

    async fn get(&self, rest: &str) -> Value {
        self.call("GET", &format!("{}/{rest}", self.at), None).await
    }

    async fn post(&self, rest: &str, body: Value) -> Value {
        self.call("POST", &format!("{}/{rest}", self.at), Some(body))
            .await
    }
}

struct Took {
    what: &'static str,
    /// Git commands one run takes.
    commands: u64,
    budget: Duration,
    best: Duration,
    middle: Duration,
}

impl Took {
    fn of(what: &'static str, budget: u64, commands: u64, mut all: Vec<Duration>) -> Self {
        all.sort();
        Took {
            what,
            commands,
            budget: Duration::from_millis(budget),
            best: all[0],
            middle: all[all.len() / 2],
        }
    }
}

/// Runs `f` a few times, `reset` after each.
async fn time<T>(
    what: &'static str,
    budget: u64,
    into: &mut Vec<Took>,
    mut f: impl AsyncFnMut() -> T,
    reset: impl Fn(),
) -> T {
    let mut last = f().await;
    reset();
    let mut all = Vec::new();
    // The fewest: what the daemon sees to after a slow read runs beside the
    // next one, and is counted with it.
    let mut commands = u64::MAX;
    for _ in 0..9 {
        let (t, before) = (Instant::now(), commands_run());
        last = f().await;
        all.push(t.elapsed());
        commands = commands.min(commands_run() - before);
        reset();
    }
    into.push(Took::of(what, budget, commands, all));
    last
}

/// Opens the repo as the view does: its four parts at once, HEAD's commit
/// and its first diff as soon as the list is there, and the extras once the
/// parts are. How long until that diff is there, which is what the person
/// waits for.
async fn open(d: &Daemon) -> Duration {
    let started = Instant::now();
    let listed = tokio::sync::Notify::new();
    let seen = async {
        let log = d.get("log?limit=500").await;
        listed.notify_one();
        let sha = log["commits"][0]["sha"].as_str().unwrap();
        let commit = d.get(&format!("commit/{sha}")).await;
        let path = commit["files"][0]["path"].as_str().unwrap();
        let diff = d
            .get(&format!("diff?from=commit&sha={sha}&path={path}"))
            .await;
        assert_eq!(changed(&diff), CHANGED);
        started.elapsed()
    };
    let rest = async {
        tokio::join!(
            d.get("state"),
            d.get("status"),
            d.get("refs"),
            listed.notified()
        );
        tokio::join!(
            d.get("forge"),
            d.get("lfs"),
            d.get("flow"),
            d.get("commands")
        );
    };
    tokio::join!(seen, rest).0
}

/// How much longer a read that runs one git command takes than the command,
/// run by the same git: on macOS the daemon goes past Apple's stand-in.
async fn overhead(d: &Daemon) -> Took {
    let real = Path::new(&git(&d.web, &["--exec-path"])).join("git");
    let mut over = Vec::new();
    for _ in 0..25 {
        let t = Instant::now();
        let out = Command::new(&real)
            .arg("-C")
            .arg(&d.web)
            .args(["-c", "core.quotePath=false", "status", "--porcelain=v2"])
            .args(["-z", "--branch", "--untracked-files=all"])
            .arg("--ignore-submodules=dirty")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .output()
            .unwrap();
        let alone = t.elapsed();
        assert!(out.status.success());
        let t = Instant::now();
        d.get("status").await;
        over.push(t.elapsed().saturating_sub(alone));
    }
    Took::of("the daemon's own part of one git command", 10, 1, over)
}

async fn measure(size: &Size) -> Vec<Took> {
    let d = Daemon::start(size).await;
    let mut took = Vec::new();

    // The first reads of a big repo are slow, and the daemon sees to what
    // makes them so: git's commit graph, and an index that knows its files.
    let t = Instant::now();
    d.get("log?limit=500").await;
    let first_log = t.elapsed();
    let t = Instant::now();
    d.get("status").await;
    let first_status = t.elapsed();
    println!(
        "the first time ever: log {} ms, status {} ms",
        first_log.as_millis(),
        first_status.as_millis()
    );
    tokio::time::sleep(first_status * 3).await;
    let graph = d.web.join(".git/objects/info/commit-graph");
    while first_log > Duration::from_millis(150) && !graph.exists() {
        assert!(t.elapsed() < Duration::from_secs(60), "no commit graph");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let log = time(
        "the first 500 commits with the graph",
        150,
        &mut took,
        async || d.get("log?limit=500").await,
        || {},
    )
    .await;
    assert_eq!(log["commits"].as_array().unwrap().len(), 500);
    assert_eq!(log["graph"].as_array().unwrap().len(), 500);

    // The list's own budget has to hold all of it.
    let mut opens = Vec::new();
    let mut commands = u64::MAX;
    for _ in 0..9 {
        let before = commands_run();
        opens.push(open(&d).await);
        commands = commands.min(commands_run() - before);
    }
    took.push(Took::of(
        "opening a repo: the list, HEAD's commit and its diff",
        150,
        commands,
        opens,
    ));

    let status = time(
        "status",
        100,
        &mut took,
        async || d.get("status").await,
        || {},
    )
    .await;
    // Forty edited, wide.ts and new.ts.
    assert_eq!(status["files"].as_array().unwrap().len(), 42);

    let sha = git(&d.web, &["rev-parse", "HEAD"]);
    let diff = time(
        "commit details, then the diff of 1,000 changed lines",
        100,
        &mut took,
        async || {
            let c = d.get(&format!("commit/{sha}")).await;
            assert_eq!(c["files"][0]["path"], "wide.ts");
            d.get(&format!("diff?from=commit&sha={sha}&path=wide.ts"))
                .await
        },
        || {},
    )
    .await;
    assert_eq!(changed(&diff), CHANGED);

    let before = git(&d.web, &["rev-parse", "HEAD^"]);
    let big = time(
        "the diff of 5,000 lines, read but not drawn",
        200,
        &mut took,
        async || {
            d.get(&format!("diff?from=commit&sha={before}&path=big.ts"))
                .await
        },
        || {},
    )
    .await;
    assert_eq!(changed(&big), BIG_DIFF);

    let file = d.get("diff?from=work&path=wide.ts").await["files"][0].clone();
    let picked: Vec<Value> = (0..10).map(|i| json!([0, i])).collect();
    let body = json!({ "path": "wide.ts", "from": "work", "action": "stage", "key": file["key"], "lines": picked });
    time(
        "staging a selection",
        150,
        &mut took,
        async || d.post("lines", body.clone()).await,
        || {
            git(&d.web, &["reset", "-q", "--", "wide.ts"]);
        },
    )
    .await;

    took.push(overhead(&d).await);
    took
}

fn changed(diff: &Value) -> usize {
    diff["files"][0]["hunks"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|h| h["lines"].as_array().unwrap())
        .filter(|l| l["k"] == "+" || l["k"] == "-")
        .count()
}

fn report(size: &Size, took: &[Took]) {
    println!("{} commits, {} files", size.commits, size.files);
    println!(
        "{:<54} {:>9} {:>9} {:>9} {:>9}",
        "", "budget", "best", "middle", "commands"
    );
    let ms = |d: Duration| format!("{:.1} ms", d.as_secs_f64() * 1000.0);
    for t in took {
        println!(
            "{:<54} {:>9} {:>9} {:>9} {:>9}",
            t.what,
            ms(t.budget),
            ms(t.best),
            ms(t.middle),
            t.commands
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repo_a_tenth_of_the_size_stays_far_within_the_budgets() {
    let _alone = ALONE.lock().await;
    let size = Size {
        commits: 10_000,
        files: 1_000,
    };
    let took = measure(&size).await;
    report(&size, &took);
    // The clock differs from machine to machine; how many commands an answer
    // takes doesn't, and one more is a few milliseconds more everywhere.
    let most = [6, 42, 1, 7, 2, 7, 1];
    assert_eq!(took.len(), most.len());
    for (t, most) in took.iter().zip(most) {
        assert!(
            t.commands <= most,
            "{} takes {} git commands",
            t.what,
            t.commands
        );
        assert!(
            t.best < t.budget * 2,
            "{} took {:?} at best",
            t.what,
            t.best
        );
    }
}

/// `scripts/budgets.sh` runs this one, optimised and alone.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "takes a minute: run scripts/budgets.sh"]
async fn the_budgets_hold_on_a_hundred_thousand_commits() {
    let _alone = ALONE.lock().await;
    let size = Size {
        commits: 100_000,
        files: 10_000,
    };
    let took = measure(&size).await;
    report(&size, &took);
    for t in &took {
        assert!(t.middle < t.budget, "{} is over its budget", t.what);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_slow_first_read_is_seen_to_in_the_background_once() {
    let _alone = ALONE.lock().await;
    let size = Size {
        commits: 600,
        files: 80,
    };
    let d = Daemon::start(&size).await;
    let repo = braid_git::Repo::open(&d.web).unwrap();
    let wait = async |done: &dyn Fn() -> bool| {
        let t = Instant::now();
        while !done() {
            assert!(t.elapsed() < Duration::from_secs(30), "nothing happened");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let slow = Duration::from_secs(1);
    let quick = Duration::from_millis(5);

    let graph = d.web.join(".git/objects/info/commit-graph");
    d.app.repos.after_log(&repo, quick);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!graph.exists(), "a quick log needs none");
    d.app.repos.after_log(&repo, slow);
    wait(&|| graph.exists()).await;
    let log = d.get("log?limit=500").await;
    assert_eq!(log["commits"].as_array().unwrap().len(), 500);
    // Once: a person who deletes it doesn't get it back at every read.
    std::fs::remove_file(&graph).unwrap();
    d.app.repos.after_log(&repo, slow);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!graph.exists());

    // A file written again as it was: git has to read it to know.
    let path = d.web.join(path_of(1));
    let same = std::fs::read(&path).unwrap();
    std::fs::write(&path, same).unwrap();
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1_500_000_000))
        .unwrap();
    let unsure = || git(&d.web, &["diff-files", "--name-only"]).contains(&path_of(1));
    assert!(unsure());
    // Not through the route: on a busy machine even this one can be slow.
    repo.status().unwrap();
    d.app.repos.after_status(&d.web, &repo, quick);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(unsure(), "a status leaves the index alone");
    d.app.repos.after_status(&d.web, &repo, slow);
    wait(&|| !unsure()).await;
}
