use std::path::PathBuf;

use anyhow::Context;

pub fn run(dir: Option<PathBuf>, depth: usize) -> anyhow::Result<()> {
    let dir = match dir {
        Some(d) => d,
        None => std::env::current_dir().context("can't read the current folder")?,
    };
    let home = braid_ws::braid_home()?;
    let report = braid_ws::init_workspace(&dir, depth, &home)?;
    let m = &report.manifest;

    let verb = if report.created { "Wrote" } else { "Updated" };
    println!("{verb} {}", report.manifest_path.display());
    let width = m.groups.iter().map(|g| g.name.len()).max().unwrap_or(0);
    for group in &m.groups {
        let names: Vec<&str> = group.repos.iter().map(|r| r.name.as_str()).collect();
        println!("  {:width$}  {}", group.name, names.join(", "));
    }
    for path in &report.added {
        println!("  + {path}");
    }
    for path in &report.removed {
        println!("  - {path} (gone)");
    }
    let repos = m.repo_count();
    let groups = m.groups.len();
    println!(
        "{repos} {} in {groups} {}. Next: braid open",
        plural(repos, "repo", "repos"),
        plural(groups, "group", "groups"),
    );
    Ok(())
}

fn plural<'a>(n: usize, one: &'a str, many: &'a str) -> &'a str {
    if n == 1 { one } else { many }
}
