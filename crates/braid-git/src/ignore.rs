//! Ignore-file templates (Fork parity, G6): short lists of what common
//! stacks and systems leave behind, written for Braid. Adding one appends
//! only the lines the file doesn't have yet, under a header naming it.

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

/// The template's lines `existing` doesn't have yet, in order.
pub fn missing<'a>(template: &'a Template, existing: &str) -> Vec<&'a str> {
    let have: std::collections::HashSet<&str> = existing.lines().map(str::trim).collect();
    template
        .lines
        .iter()
        .copied()
        .filter(|l| !have.contains(l))
        .collect()
}

impl Repo {
    /// Adds a template to `.gitignore` (or `.git/info/exclude` when
    /// `local`): only its new lines, under `# <name>`. Returns how many
    /// lines it added.
    pub fn ignore_template(&self, id: &str, local: bool) -> Result<usize> {
        let Some(t) = TEMPLATES.iter().find(|t| t.id == id) else {
            return Err(Error::Invalid(format!("There's no {id} template.")));
        };
        let file = if local {
            let dir = self.common_dir()?.join("info");
            std::fs::create_dir_all(&dir).map_err(|e| Error::Invalid(e.to_string()))?;
            dir.join("exclude")
        } else {
            self.root().join(".gitignore")
        };
        let mut text = std::fs::read_to_string(&file).unwrap_or_default();
        let new = missing(t, &text);
        if new.is_empty() {
            return Ok(0);
        }
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&format!("# {}\n", t.name));
        for l in &new {
            text.push_str(l);
            text.push('\n');
        }
        std::fs::write(&file, text)
            .map_err(|e| Error::Invalid(format!("Braid can't write {}: {e}", file.display())))?;
        Ok(new.len())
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
    fn only_new_lines_are_added() {
        let node = TEMPLATES.iter().find(|t| t.id == "node").unwrap();
        let m = missing(node, "node_modules/\n  dist/  \n");
        assert!(!m.contains(&"node_modules/") && !m.contains(&"dist/"));
        assert!(m.contains(&".eslintcache"));
    }
}
