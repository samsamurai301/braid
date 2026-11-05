//! Records a repo's recent first-parent history as a layout corpus: the
//! file tree with line counts at the oldest commit, then each commit's
//! adds, deletes, edits and renames with new line counts.
//!
//! ```text
//! cargo run -p braid-map --example record -- <repo> <out.json> [commits] [source-url]
//! ```
//!
//! Only record public repos under a permissive licence: the corpus is
//! committed to Braid's public repo.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};

type Res<T> = Result<T, Box<dyn std::error::Error>>;

fn main() -> Res<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(repo), Some(out)) = (args.first(), args.get(1)) else {
        return Err("usage: record <repo> <out.json> [commits] [source-url]".into());
    };
    let commits: usize = args.get(2).map(|s| s.parse()).transpose()?.unwrap_or(100);
    let source = args.get(3).cloned().unwrap_or_default();
    let repo = Path::new(repo);

    let list = git(
        repo,
        &[
            "rev-list",
            "--first-parent",
            "-n",
            &(commits + 1).to_string(),
            "HEAD",
        ],
    )?;
    let mut shas: Vec<String> = String::from_utf8(list)?
        .lines()
        .map(str::to_string)
        .collect();
    shas.reverse();
    let base = shas.first().ok_or("no commits")?.clone();

    let mut lines = base_tree(repo, &base)?;
    let files: Vec<serde_json::Value> = lines
        .iter()
        .map(|(p, n)| serde_json::json!([p, n]))
        .collect();

    let mut history = Vec::new();
    for pair in shas.windows(2) {
        let (parent, sha) = (&pair[0], &pair[1]);
        let numstat = git(repo, &["diff", "--numstat", "-z", "-M", parent, sha])?;
        let status = git(repo, &["diff", "--name-status", "-z", "-M", parent, sha])?;
        let deltas = parse_numstat(&numstat);
        let mut ops = Vec::new();
        let mut fields = status
            .split(|b| *b == 0)
            .map(|f| String::from_utf8_lossy(f).into_owned());
        while let Some(code) = fields.next() {
            if code.is_empty() {
                continue;
            }
            let first = code.chars().next().unwrap_or(' ');
            match first {
                'R' => {
                    let (Some(from), Some(to)) = (fields.next(), fields.next()) else {
                        break;
                    };
                    let old = lines.remove(&from).unwrap_or(0);
                    let new = apply(old, deltas.get(&to));
                    lines.insert(to.clone(), new);
                    ops.push(serde_json::json!(["R", from, to, new]));
                }
                'C' => {
                    let (Some(_from), Some(to)) = (fields.next(), fields.next()) else {
                        break;
                    };
                    let new = apply(0, deltas.get(&to));
                    lines.insert(to.clone(), new);
                    ops.push(serde_json::json!(["A", to, new]));
                }
                'A' | 'M' | 'T' => {
                    let Some(path) = fields.next() else { break };
                    let old = if first == 'A' {
                        0
                    } else {
                        lines.get(&path).copied().unwrap_or(0)
                    };
                    let new = apply(old, deltas.get(&path));
                    lines.insert(path.clone(), new);
                    let op = if first == 'A' { "A" } else { "M" };
                    ops.push(serde_json::json!([op, path, new]));
                }
                'D' => {
                    let Some(path) = fields.next() else { break };
                    lines.remove(&path);
                    ops.push(serde_json::json!(["D", path]));
                }
                _ => {
                    fields.next();
                }
            }
        }
        history.push(serde_json::json!({ "sha": sha, "ops": ops }));
    }

    let corpus = serde_json::json!({
        "source": source,
        "base": base,
        "files": files,
        "commits": history,
    });
    let mut f = std::fs::File::create(out)?;
    serde_json::to_writer(&mut f, &corpus)?;
    f.write_all(b"\n")?;
    eprintln!(
        "{} files, {} commits -> {out}",
        corpus["files"].as_array().map_or(0, Vec::len),
        history.len()
    );
    Ok(())
}

fn apply(old: u64, delta: Option<&(u64, u64, bool)>) -> u64 {
    match delta {
        Some((_, _, true)) | None => old,
        Some((a, d, false)) => (old + a).saturating_sub(*d),
    }
}

/// Line counts of every blob in the tree at `rev`.
fn base_tree(repo: &Path, rev: &str) -> Res<BTreeMap<String, u64>> {
    let tree = git(repo, &["ls-tree", "-r", "-z", rev])?;
    let mut entries = Vec::new();
    for rec in tree.split(|b| *b == 0) {
        let rec = String::from_utf8_lossy(rec);
        let Some((meta, path)) = rec.split_once('\t') else {
            continue;
        };
        let parts: Vec<&str> = meta.split(' ').collect();
        if parts.get(1) == Some(&"blob") {
            entries.push((path.to_string(), parts[2].to_string()));
        }
    }
    let mut child = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut stdin = child.stdin.take().ok_or("no stdin")?;
    let shas: Vec<String> = entries.iter().map(|(_, s)| s.clone()).collect();
    let writer = std::thread::spawn(move || {
        for s in shas {
            if writeln!(stdin, "{s}").is_err() {
                break;
            }
        }
    });
    let mut out = Vec::new();
    child
        .stdout
        .take()
        .ok_or("no stdout")?
        .read_to_end(&mut out)?;
    let _ = writer.join();
    child.wait()?;

    let mut lines = BTreeMap::new();
    let mut pos = 0;
    for (path, _) in entries {
        let nl = out[pos..]
            .iter()
            .position(|b| *b == b'\n')
            .ok_or("short cat-file output")?;
        let header = String::from_utf8_lossy(&out[pos..pos + nl]).into_owned();
        pos += nl + 1;
        let size: usize = header.rsplit(' ').next().unwrap_or("0").parse()?;
        let body = &out[pos..pos + size];
        pos += size + 1;
        let n = if body[..body.len().min(8000)].contains(&0) {
            0
        } else {
            let k = body.iter().filter(|b| **b == b'\n').count() as u64;
            if body.last().is_some_and(|b| *b != b'\n') {
                k + 1
            } else {
                k
            }
        };
        lines.insert(path, n);
    }
    Ok(lines)
}

fn parse_numstat(bytes: &[u8]) -> BTreeMap<String, (u64, u64, bool)> {
    let mut out = BTreeMap::new();
    let mut fields = bytes.split(|b| *b == 0);
    while let Some(rec) = fields.next() {
        if rec.is_empty() {
            continue;
        }
        let text = String::from_utf8_lossy(rec);
        let mut parts = text.splitn(3, '\t');
        let (Some(a), Some(d), Some(path)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        let path = if path.is_empty() {
            let _old = fields.next();
            fields
                .next()
                .map(|p| String::from_utf8_lossy(p).into_owned())
                .unwrap_or_default()
        } else {
            path.to_string()
        };
        let binary = a == "-";
        out.insert(
            path,
            (a.parse().unwrap_or(0), d.parse().unwrap_or(0), binary),
        );
    }
    out
}

fn git(repo: &Path, args: &[&str]) -> Res<Vec<u8>> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()?;
    if !out.status.success() {
        return Err(format!("git {args:?}: {}", String::from_utf8_lossy(&out.stderr)).into());
    }
    Ok(out.stdout)
}
