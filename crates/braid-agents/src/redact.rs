//! Short, redacted summaries of what an agent asks to do, for the inbox.
//! Anything that looks like a secret is replaced with `…`.

/// At most this many characters of a command are kept.
pub const MAX_SUMMARY: usize = 160;

const SECRET_NAMES: [&str; 9] = [
    "key",
    "token",
    "secret",
    "password",
    "passwd",
    "pwd",
    "auth",
    "credential",
    "apikey",
];
const SECRET_PREFIXES: [&str; 9] = [
    "sk-",
    "ghp_",
    "gho_",
    "ghs_",
    "ghu_",
    "github_pat_",
    "xoxb-",
    "xoxp-",
    "AKIA",
];

fn looks_secret(token: &str) -> bool {
    let t = token.trim_matches(|c| c == '"' || c == '\'');
    if SECRET_PREFIXES.iter().any(|p| t.starts_with(p)) && t.len() >= 12 {
        return true;
    }
    // Long runs of letters and digits mixed together: keys, hashes, tokens.
    let long = t.len() >= 32
        && t.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_+/=".contains(c));
    let mixed = t.chars().any(|c| c.is_ascii_digit()) && t.chars().any(|c| c.is_ascii_alphabetic());
    long && mixed
}

/// Redacts one shell command line.
pub fn command(cmd: &str) -> String {
    let first = cmd.lines().next().unwrap_or("").trim();
    let mut out: Vec<String> = Vec::new();
    let mut hide_next = false;
    for tok in first.split_whitespace() {
        let lower = tok.to_ascii_lowercase();
        let scheme = matches!(lower.as_str(), "bearer" | "basic" | "token");
        if hide_next {
            if scheme {
                // `Authorization: Bearer <token>`: the word stays, the token goes.
                out.push(tok.to_string());
            } else {
                out.push("…".into());
                hide_next = false;
            }
            continue;
        }
        if scheme || lower.ends_with("authorization:") {
            out.push(tok.to_string());
            hide_next = true;
            continue;
        }
        if let Some((k, _)) = tok.split_once('=') {
            let name = k.trim_start_matches('-').to_ascii_lowercase();
            if SECRET_NAMES.iter().any(|s| name.contains(s)) {
                out.push(format!("{k}=…"));
                continue;
            }
        }
        if looks_secret(tok) {
            out.push("…".into());
            continue;
        }
        out.push(tok.to_string());
    }
    let mut s = out.join(" ");
    if cmd.lines().nth(1).is_some() {
        s.push_str(" …");
    }
    truncate(&s)
}

pub fn truncate(s: &str) -> String {
    if s.chars().count() <= MAX_SUMMARY {
        return s.to_string();
    }
    let mut t: String = s.chars().take(MAX_SUMMARY - 1).collect();
    t.push('…');
    t
}

/// "Wants to …" for a tool and its input.
pub fn permission_summary(tool: &str, input: &serde_json::Value, cwd: &std::path::Path) -> String {
    let file = || {
        input
            .get("file_path")
            .or_else(|| input.get("path"))
            .and_then(|v| v.as_str())
            .map(|p| {
                let p = std::path::Path::new(p);
                p.strip_prefix(cwd).unwrap_or(p).display().to_string()
            })
    };
    match tool {
        "Bash" | "shell" | "exec_command" | "local_shell" => {
            let cmd = match input.get("command") {
                Some(serde_json::Value::String(s)) => s.clone(),
                Some(serde_json::Value::Array(a)) => a
                    .iter()
                    .filter_map(|x| x.as_str())
                    .collect::<Vec<_>>()
                    .join(" "),
                _ => String::new(),
            };
            if cmd.is_empty() {
                "Wants to run a command".into()
            } else {
                format!("Wants to run {}", command(&cmd))
            }
        }
        "Write" | "Edit" | "MultiEdit" | "NotebookEdit" | "apply_patch" => match file() {
            Some(f) => truncate(&format!("Wants to edit {f}")),
            None => "Wants to edit files".into(),
        },
        "Read" => match file() {
            Some(f) => truncate(&format!("Wants to read {f}")),
            None => "Wants to read a file".into(),
        },
        "WebFetch" => {
            let url = input.get("url").and_then(|v| v.as_str()).unwrap_or("");
            let host = url
                .split("://")
                .nth(1)
                .unwrap_or(url)
                .split('/')
                .next()
                .unwrap_or("");
            if host.is_empty() {
                "Wants to fetch a web page".into()
            } else {
                truncate(&format!("Wants to fetch {host}"))
            }
        }
        "WebSearch" => "Wants to search the web".into(),
        other => {
            if let Some(rest) = other.strip_prefix("mcp__") {
                let mut parts = rest.splitn(2, "__");
                let server = parts.next().unwrap_or("");
                let name = parts.next().unwrap_or(rest);
                truncate(&format!("Wants to use {name} from {server}"))
            } else {
                truncate(&format!("Wants to use {other}"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn commands_keep_their_words_and_lose_their_secrets() {
        assert_eq!(command("npm test"), "npm test");
        assert_eq!(
            command("curl -H 'Authorization: Bearer abc.def' https://x.dev"),
            "curl -H 'Authorization: Bearer … https://x.dev"
        );
        assert_eq!(
            command("API_KEY=hunter2 npm run deploy"),
            "API_KEY=… npm run deploy"
        );
        assert_eq!(
            command("gh auth login --with-token ghp_abcdefghijklmnop1234"),
            "gh auth login --with-token …"
        );
        assert_eq!(
            command("echo 3f9a1b2c4d5e6f708192a3b4c5d6e7f8091a2b3c"),
            "echo …"
        );
        assert_eq!(command("ls\nrm -rf x"), "ls …");
        assert!(command(&"a ".repeat(200)).chars().count() <= MAX_SUMMARY);
    }

    #[test]
    fn summaries_say_what_is_wanted() {
        let cwd = std::path::Path::new("/w");
        assert_eq!(
            permission_summary("Bash", &json!({"command": "npm test"}), cwd),
            "Wants to run npm test"
        );
        assert_eq!(
            permission_summary("Edit", &json!({"file_path": "/w/src/a.ts"}), cwd),
            "Wants to edit src/a.ts"
        );
        assert_eq!(
            permission_summary("WebFetch", &json!({"url": "https://docs.rs/x"}), cwd),
            "Wants to fetch docs.rs"
        );
        assert_eq!(
            permission_summary("mcp__github__create_issue", &json!({}), cwd),
            "Wants to use create_issue from github"
        );
    }
}
