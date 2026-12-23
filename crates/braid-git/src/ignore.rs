//! Ignore-file templates (Fork parity, G6): short lists of what common
//! stacks and systems leave behind, written for Braid. Adding one appends
//! only the lines the file doesn't have yet, under a header naming it.
//! Also single patterns, with what they would match before they are added.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::{Error, Repo, Result};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Template {
    pub id: &'static str,
    pub name: &'static str,
    pub lines: &'static [&'static str],
}

const TEMPLATES: &[Template] = &[
    Template {
        id: "macos",
        name: "macOS",
        lines: &[
            ".DS_Store",
            ".AppleDouble",
            ".LSOverride",
            "._*",
            ".Spotlight-V100",
            ".Trashes",
        ],
    },
    Template {
        id: "windows",
        name: "Windows",
        lines: &["Thumbs.db", "ehthumbs.db", "Desktop.ini", "$RECYCLE.BIN/"],
    },
    Template {
        id: "linux",
        name: "Linux",
        lines: &["*~", ".directory", ".Trash-*"],
    },
    Template {
        id: "node",
        name: "Node.js",
        lines: &[
            "node_modules/",
            "npm-debug.log*",
            "yarn-debug.log*",
            "yarn-error.log*",
            "pnpm-debug.log*",
            ".pnpm-store/",
            ".npm/",
            ".eslintcache",
            "coverage/",
            ".nyc_output/",
            "dist/",
            ".env",
            ".env.local",
            ".env.*.local",
        ],
    },
    Template {
        id: "vite",
        name: "Vite and SvelteKit",
        lines: &["dist/", "dist-ssr/", ".vite/", ".svelte-kit/", "*.local"],
    },
    Template {
        id: "next",
        name: "Next.js",
        lines: &[".next/", "out/", "next-env.d.ts", ".vercel/"],
    },
    Template {
        id: "rust",
        name: "Rust",
        lines: &["target/", "**/*.rs.bk", "*.pdb"],
    },
    Template {
        id: "python",
        name: "Python",
        lines: &[
            "__pycache__/",
            "*.py[cod]",
            "*.egg-info/",
            ".venv/",
            "venv/",
            ".pytest_cache/",
            ".mypy_cache/",
            ".ruff_cache/",
            ".coverage",
            "htmlcov/",
            "build/",
            "dist/",
        ],
    },
    Template {
        id: "go",
        name: "Go",
        lines: &["bin/", "*.exe", "*.test", "*.out", "coverage.txt"],
    },
    Template {
        id: "jvm",
        name: "Java and Kotlin (Gradle, Maven)",
        lines: &["*.class", ".gradle/", "build/", "out/", "target/", "*.log"],
    },
    Template {
        id: "dotnet",
        name: ".NET",
        lines: &["bin/", "obj/", "*.user", ".vs/"],
    },
    Template {
        id: "c",
        name: "C and C++",
        lines: &[
            "*.o",
            "*.obj",
            "*.so",
            "*.dylib",
            "*.dll",
            "*.a",
            "*.lib",
            "*.exe",
            "build/",
            "cmake-build-*/",
        ],
    },
    Template {
        id: "swift",
        name: "Swift and Xcode",
        lines: &[
            "xcuserdata/",
            "DerivedData/",
            "*.xcuserstate",
            ".build/",
            ".swiftpm/",
        ],
    },
    Template {
        id: "ruby",
        name: "Ruby",
        lines: &[
            ".bundle/",
            "vendor/bundle/",
            "log/*.log",
            "tmp/",
            "coverage/",
        ],
    },
    Template {
        id: "terraform",
        name: "Terraform",
        lines: &[
            ".terraform/",
            "*.tfstate",
            "*.tfstate.*",
            "crash.log",
            "override.tf",
            "override.tf.json",
        ],
    },
    Template {
        id: "unity",
        name: "Unity",
        lines: &[
            "[Ll]ibrary/",
            "[Tt]emp/",
            "[Oo]bj/",
            "[Bb]uild/",
            "[Bb]uilds/",
            "[Ll]ogs/",
            "[Uu]ser[Ss]ettings/",
        ],
    },
    Template {
        id: "jetbrains",
        name: "JetBrains IDEs",
        lines: &[".idea/", "*.iml", "out/"],
    },
    Template {
        id: "vscode",
        name: "VS Code",
        lines: &[
            ".vscode/*",
            "!.vscode/settings.json",
            "!.vscode/tasks.json",
            "!.vscode/launch.json",
            "!.vscode/extensions.json",
        ],
    },
    Template {
        id: "logs",
        name: "Logs",
        lines: &["*.log", "logs/"],
    },
];

pub fn templates() -> &'static [Template] {
    TEMPLATES
}

/// How many matching files a preview names.
const SHOWN: usize = 50;

/// What a pattern would do, before it is added.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct IgnoreMatch {
    /// New files it hides, or shows again when it starts with `!`: the first
    /// ones, and how many there are.
    pub files: Vec<String>,
    pub count: usize,
    /// Files it matches that git tracks already, which ignoring leaves alone.
    pub tracked: usize,
}

/// A pattern as git reads it: spaces at its end don't count unless escaped.
fn cleaned(pattern: &str) -> Result<&str> {
    let line = pattern.trim_end_matches(['\r', '\n']);
    let bare = line.trim_end();
    let p = if bare.ends_with('\\') && line.len() > bare.len() {
        &line[..=bare.len()]
    } else {
        bare
    };
    if p.is_empty() || p == "!" || p.contains(['\n', '\r', '\0']) {
        return Err(Error::Invalid("Give one pattern.".into()));
    }
    if p.starts_with('#') {
        return Err(Error::Invalid(
            "A line that starts with # is a comment. Write \\# for a file whose name starts with #."
                .into(),
        ));
    }
    Ok(p)
}

/// Adds `lines` to a file, under `heading`, leaving what is there byte for
/// byte. Lines it has already aren't added again. Returns how many were.
fn append(file: &Path, heading: Option<&str>, lines: &[&str]) -> Result<usize> {
    let cannot =
        |e: std::io::Error| Error::Invalid(format!("Braid can't write {}: {e}", file.display()));
    let mut text = match std::fs::read(file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(cannot(e)),
    };
    let have: HashSet<&[u8]> = text
        .split(|b| *b == b'\n')
        .map(|l| l.trim_ascii())
        .collect();
    let new: Vec<&str> = lines
        .iter()
        .copied()
        .filter(|l| !have.contains(l.trim().as_bytes()))
        .collect();
    if new.is_empty() {
        return Ok(0);
    }
    let end: &[u8] = if text.windows(2).any(|w| w == b"\r\n") {
        b"\r\n"
    } else {
        b"\n"
    };
    if !text.is_empty() && !text.ends_with(b"\n") {
        text.extend(end);
    }
    if let Some(h) = heading {
        if !text.is_empty() {
            text.extend(end);
        }
        text.extend(format!("# {h}").as_bytes());
        text.extend(end);
    }
    for l in &new {
        text.extend(l.as_bytes());
        text.extend(end);
    }
    std::fs::write(file, text).map_err(cannot)?;
    Ok(new.len())
}

impl Repo {
    /// `.gitignore` at the top of the checkout, or `.git/info/exclude`.
    fn ignore_file(&self, local: bool) -> Result<PathBuf> {
        if !local {
            return Ok(self.root().join(".gitignore"));
        }
        let dir = self.common_dir()?.join("info");
        std::fs::create_dir_all(&dir).map_err(|e| Error::Invalid(e.to_string()))?;
        Ok(dir.join("exclude"))
    }

    /// Adds a pattern, once.
    pub fn ignore(&self, pattern: &str, local: bool) -> Result<()> {
        append(&self.ignore_file(local)?, None, &[cleaned(pattern)?])?;
        Ok(())
    }

    /// The files a pattern matches, read at the top of the checkout as both
    /// ignore files are.
    pub fn ignore_match(&self, pattern: &str) -> Result<IgnoreMatch> {
        let pattern = cleaned(pattern)?;
        let extra = format!("--exclude={pattern}");
        let list = |args: &[&str]| -> Result<Vec<String>> {
            let mut all = vec!["ls-files", "-z"];
            all.extend(args);
            let out = self.run(&all)?;
            Ok(String::from_utf8_lossy(&out)
                .split_terminator('\0')
                .map(str::to_string)
                .collect())
        };
        let new = ["--others", "--exclude-standard"];
        let now = list(&new)?;
        let then = list(&[new[0], new[1], &extra])?;
        let (from, to) = if pattern.starts_with('!') {
            (then, now)
        } else {
            (now, then)
        };
        let left: HashSet<&String> = to.iter().collect();
        let mut files: Vec<String> = from.iter().filter(|f| !left.contains(f)).cloned().collect();
        let count = files.len();
        files.truncate(SHOWN);
        let tracked = if pattern.starts_with('!') {
            0
        } else {
            list(&["--cached", "--ignored", &extra])?.len()
        };
        Ok(IgnoreMatch {
            files,
            count,
            tracked,
        })
    }

    /// Adds a template to `.gitignore` (or `.git/info/exclude` when
    /// `local`): only its new lines, under `# <name>`. Returns how many
    /// lines it added.
    pub fn ignore_template(&self, id: &str, local: bool) -> Result<usize> {
        let Some(t) = TEMPLATES.iter().find(|t| t.id == id) else {
            return Err(Error::Invalid(format!("There's no {id} template.")));
        };
        append(&self.ignore_file(local)?, Some(t.name), t.lines)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_and_templates_are_short_and_plain() {
        let mut ids: Vec<&str> = TEMPLATES.iter().map(|t| t.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), TEMPLATES.len());
        for t in TEMPLATES {
            assert!(!t.lines.is_empty() && t.lines.len() <= 20, "{}", t.id);
            assert!(
                t.lines
                    .iter()
                    .all(|l| !l.trim().is_empty() && !l.starts_with('#'))
            );
        }
    }

    #[test]
    fn a_pattern_is_read_as_git_reads_it() {
        assert_eq!(cleaned("*.log  ").unwrap(), "*.log");
        assert_eq!(cleaned("odd\\   ").unwrap(), "odd\\ ");
        assert_eq!(cleaned("\\#notes").unwrap(), "\\#notes");
        for bad in ["", "  ", "!", "# a comment", "a\nb"] {
            assert!(cleaned(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn adding_lines_keeps_what_is_there_byte_for_byte() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".gitignore");
        std::fs::write(&file, b"caf\xe9/\r\n  dist/  ").unwrap();
        assert_eq!(append(&file, None, &["dist/", "*.log"]).unwrap(), 1);
        assert_eq!(append(&file, Some("Logs"), &["*.log"]).unwrap(), 0);
        assert_eq!(append(&file, Some("Node"), &["dist/", "out/"]).unwrap(), 1);
        assert_eq!(
            std::fs::read(&file).unwrap(),
            b"caf\xe9/\r\n  dist/  \r\n*.log\r\n\r\n# Node\r\nout/\r\n"
        );
    }
}
