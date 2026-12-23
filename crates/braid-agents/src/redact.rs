//! Short, redacted summaries of what an agent asks to do, for the inbox.
//! Anything that looks like a secret is replaced with `…`:
//!
//! - the user and password in a URL: `https://…@github.com/o/r.git`;
//! - the value of a secret-named variable, flag, query or form field, or
//!   JSON field: `API_KEY=…`, `--token …`, `?token=…`, `{"password":"…"}`;
//! - the value of a header that carries a credential:
//!   `-H 'X-Api-Key: …'`, `Authorization: Bearer …`;
//! - the password in `user:password`: `curl -u admin:…`;
//! - a password given to a program that takes one as a flag: `mysql -p…`,
//!   `sshpass -p …`, `docker login -p …`;
//! - known key prefixes, and long runs of mixed letters and digits.
//!
//! It errs towards hiding: a false alarm costs a word of the summary, a miss
//! puts a credential in `events.db` and on every client's screen.

/// At most this many characters of a command are kept.
pub const MAX_SUMMARY: usize = 160;

/// Parts of a name that mark its value as a secret.
const SECRET_WORDS: [&str; 10] = [
    "key",
    "token",
    "secret",
    "pass",
    "pwd",
    "auth",
    "credential",
    "cookie",
    "session",
    "signature",
];
const SECRET_PREFIXES: [&str; 17] = [
    "sk-",
    "sk_live_",
    "rk_live_",
    "ghp_",
    "gho_",
    "ghs_",
    "ghu_",
    "ghr_",
    "github_pat_",
    "glpat-",
    "xoxa-",
    "xoxb-",
    "xoxp-",
    "xoxs-",
    "npm_",
    "AKIA",
    "ASIA",
];
/// Words that come before a credential in a header value.
const SCHEMES: [&str; 6] = ["bearer", "basic", "token", "digest", "bot", "negotiate"];
/// Flags named like secrets that take a file, a type or a switch instead.
const NOT_A_VALUE: [&str; 6] = ["stdin", "file", "path", "type", "env", "dir"];
/// Commands inside commands (`bash -c "…"`) are redacted this deep.
const MAX_DEPTH: u8 = 2;

fn looks_secret(token: &str) -> bool {
    let t = token.trim_matches(|c: char| "\"'`.,;".contains(c));
    let tokenish = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    if t.len() >= 12 && SECRET_PREFIXES.iter().any(|p| t.starts_with(p)) && t.chars().all(tokenish)
    {
        // Upper-case prefixes are also how constants start; keys have digits.
        let upper = t.starts_with("AKIA") || t.starts_with("ASIA");
        if !upper || t.chars().any(|c| c.is_ascii_digit()) {
            return true;
        }
    }
    // Long runs of letters and digits mixed together: keys, hashes, tokens.
    let long = t.len() >= 32
        && t.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_+/=".contains(c));
    let mixed = t.chars().any(|c| c.is_ascii_digit()) && t.chars().any(|c| c.is_ascii_alphabetic());
    long && mixed
}

/// Whether a variable, flag, field or header with this name holds a secret.
fn secret_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    // `--author` and `authority` aren't credentials; `authorization` is.
    let n = n
        .replace("authoriz", "auth")
        .replace("authoris", "auth")
        .replace("author", "");
    SECRET_WORDS.iter().any(|w| n.contains(w)) || n == "sig"
}

/// A flag named like a secret whose value is the next word.
fn secret_flag(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    secret_name(&n) && !n.starts_with("no-") && !NOT_A_VALUE.iter().any(|s| n.ends_with(s))
}

fn is_scheme(word: &str) -> bool {
    SCHEMES.contains(&word.to_ascii_lowercase().as_str())
}

/// The short flag a program takes a password with (`mysql -phunter2`).
fn password_flag(program: &str) -> Option<char> {
    Some(match program {
        "mysql" | "mysqldump" | "mysqladmin" | "mysqlimport" | "mysqlcheck" | "mysqlshow"
        | "mysqlpump" | "mysqlsh" | "mariadb" | "mariadb-dump" | "mariadb-admin" | "mycli"
        | "sshpass" | "mongo" | "mongosh" | "mongodump" | "mongorestore" | "mongoexport"
        | "mongoimport" | "7z" | "7za" | "7zz"
        // `docker login -p`, `podman login -p`, `az login -p`.
        | "login" => 'p',
        "redis-cli" | "valkey-cli" => 'a',
        "ldapsearch" | "ldapadd" | "ldapmodify" | "ldapdelete" | "ldapwhoami" | "ldappasswd" => {
            'w'
        }
        "sqlcmd" | "bcp" | "zip" | "unzip" => 'P',
        _ => return None,
    })
}

/// One word of a command line, split the way the shell would.
struct Word<'a> {
    /// As written.
    raw: &'a str,
    /// Without its quotes and escapes.
    value: String,
    /// The first quote it used.
    quote: Option<char>,
    /// Written right after the previous word, with no space (`a;`).
    glued: bool,
}

/// The words of a line, one at a time, so a long line costs only as much as
/// the summary keeps.
struct Words<'a> {
    line: &'a str,
    pos: usize,
    glued: bool,
}

impl<'a> Iterator for Words<'a> {
    type Item = Word<'a>;

    fn next(&mut self) -> Option<Word<'a>> {
        let rest = &self.line[self.pos..];
        let trimmed = rest.trim_start();
        if trimmed.len() != rest.len() {
            self.glued = false;
        }
        self.pos += rest.len() - trimmed.len();
        let glued = std::mem::replace(&mut self.glued, true);
        if trimmed.starts_with(';') {
            self.pos += 1;
            return Some(Word {
                raw: &trimmed[..1],
                value: ";".into(),
                quote: None,
                glued,
            });
        }
        let mut chars = trimmed.char_indices().peekable();
        chars.peek()?;
        let mut value = String::new();
        let mut quote = None;
        let mut open: Option<char> = None;
        let mut end = trimmed.len();
        while let Some((i, c)) = chars.next() {
            match open {
                Some(q) if c == q => open = None,
                Some('"') if c == '\\' => match chars.peek() {
                    Some(&(_, n)) if matches!(n, '"' | '\\' | '$' | '`') => {
                        value.push(n);
                        chars.next();
                    }
                    _ => value.push(c),
                },
                Some(_) => value.push(c),
                None if c.is_whitespace() || c == ';' => {
                    end = i;
                    break;
                }
                None if c == '\'' || c == '"' => {
                    open = Some(c);
                    quote.get_or_insert(c);
                }
                None if c == '\\' => {
                    if let Some((_, n)) = chars.next() {
                        value.push(n);
                    }
                }
                None => value.push(c),
            }
        }
        self.pos += end;
        Some(Word {
            raw: &trimmed[..end],
            value,
            quote,
            glued,
        })
    }
}

#[derive(Clone, Copy)]
enum Pending {
    /// The next word is a secret. A `soft` one only if it isn't another
    /// flag; with `scheme`, a scheme word (`Bearer`) goes first.
    Value { soft: bool, scheme: bool },
    /// The next word may be `user:password`.
    UserPass,
    /// The next word is a header (it follows `-H`).
    Header,
}

/// What the words so far say about the next one.
#[derive(Default)]
struct Context {
    pending: Option<Pending>,
    /// Short flags that take a password in this command (`mysql … -p`).
    pass_flags: Vec<char>,
    /// After `config` or `configure`: the next key names what follows it.
    config: bool,
}

enum Header {
    /// The header, with its credential hidden.
    Hidden(String),
    /// A header whose value is the next word.
    ValueNext,
    No,
}

/// Redacts one shell command line.
pub fn command(cmd: &str) -> String {
    let first = cmd.lines().next().unwrap_or("").trim();
    let (mut s, _) = redact_line(first, 0);
    if cmd.lines().nth(1).is_some() {
        s.push_str(" …");
    }
    truncate(&s)
}

/// A line with its secrets hidden, and whether anything was hidden or cut.
/// Words past what the summary keeps aren't looked at.
fn redact_line(line: &str, depth: u8) -> (String, bool) {
    let mut out = String::new();
    let mut chars = 0;
    let mut changed = false;
    let mut cx = Context::default();
    let words = Words {
        line,
        pos: 0,
        glued: false,
    };
    for w in words {
        if chars > MAX_SUMMARY {
            changed = true;
            break;
        }
        let redacted = cx.word(&w, depth);
        if !out.is_empty() && !w.glued {
            out.push(' ');
            chars += 1;
        }
        let text = match &redacted {
            Some(r) => {
                changed = true;
                r.as_str()
            }
            None => w.raw,
        };
        out.push_str(text);
        chars += text.chars().count();
    }
    (out, changed)
}

fn requote(w: &Word, s: &str) -> String {
    match w.quote {
        Some(q) => format!("{q}{s}{q}"),
        None => s.to_string(),
    }
}

impl Context {
    /// What to write instead of `w`, if it holds a secret.
    fn word(&mut self, w: &Word, depth: u8) -> Option<String> {
        let v = w.value.as_str();
        if w.quote.is_none() && matches!(v, ";" | "&&" | "||" | "|" | "&") {
            // The next command.
            *self = Context::default();
            return None;
        }
        let mut after_h = false;
        match self.pending.take() {
            Some(Pending::Value { soft, scheme }) => {
                if scheme && is_scheme(v) {
                    self.pending = Some(Pending::Value {
                        soft: false,
                        scheme: false,
                    });
                    return None;
                }
                if !(soft && v.starts_with('-')) {
                    return Some(requote(w, "…"));
                }
            }
            Some(Pending::UserPass) => {
                if let Some((user, _)) = v.split_once(':') {
                    return Some(requote(w, &format!("{user}:…")));
                }
            }
            Some(Pending::Header) => after_h = true,
            None => {}
        }

        let program = v.rsplit('/').next().unwrap_or(v);
        if let Some(flag) = password_flag(program) {
            if !self.pass_flags.contains(&flag) {
                self.pass_flags.push(flag);
            }
            return None;
        }
        if self.config && v != "set" && !v.starts_with('-') {
            // `npm config set <key> <value>`, `git config <key> <value>`.
            self.config = false;
            if !v.contains('=') && secret_name(v) {
                self.pending = Some(Pending::Value {
                    soft: false,
                    scheme: false,
                });
            }
        }
        if matches!(v, "config" | "configure") {
            self.config = true;
            return None;
        }

        if let Some(name) = v.strip_prefix("--") {
            match name {
                "user" | "proxy-user" => {
                    self.pending = Some(Pending::UserPass);
                    return None;
                }
                "header" => {
                    self.pending = Some(Pending::Header);
                    return None;
                }
                _ if !name.contains(['=', ':']) && secret_flag(name) => {
                    self.pending = Some(Pending::Value {
                        soft: true,
                        scheme: false,
                    });
                    return None;
                }
                _ => {}
            }
        } else if let Some(name) = v.strip_prefix('-') {
            match name {
                "u" | "U" => {
                    self.pending = Some(Pending::UserPass);
                    return None;
                }
                "H" | "header" => {
                    self.pending = Some(Pending::Header);
                    return None;
                }
                _ => {}
            }
            let mut letters = name.chars();
            if let Some(c) = letters.next()
                && self.pass_flags.contains(&c)
            {
                if letters.as_str().is_empty() {
                    self.pending = Some(Pending::Value {
                        soft: true,
                        scheme: false,
                    });
                    return None;
                }
                // `-phunter2`.
                return Some(requote(w, &format!("-{c}…")));
            }
            if name.starts_with('u')
                && let Some((user, _)) = v.split_once(':')
            {
                // `-uadmin:hunter2`.
                return Some(requote(w, &format!("{user}:…")));
            }
            if name.chars().count() > 1 && !name.contains(['=', ':']) && secret_flag(name) {
                // `-passin pass:hunter2`, `-storepass hunter2`.
                self.pending = Some(Pending::Value {
                    soft: true,
                    scheme: false,
                });
                return None;
            }
        }
        if w.quote.is_none() && matches!(v.to_ascii_lowercase().as_str(), "bearer" | "basic") {
            self.pending = Some(Pending::Value {
                soft: false,
                scheme: false,
            });
            return None;
        }

        let mut s = pairs(&json_fields(&userinfo(v)));
        match header(&s, after_h) {
            Header::Hidden(h) => s = h,
            Header::ValueNext => {
                self.pending = Some(Pending::Value {
                    soft: false,
                    scheme: true,
                });
            }
            Header::No => {
                // `--header=…`, `http.extraHeader=…`.
                if let Some((k, rest)) = s.split_once('=')
                    && let Header::Hidden(h) =
                        header(rest, k.to_ascii_lowercase().ends_with("header"))
                {
                    s = format!("{k}={h}");
                }
            }
        }
        let s = keys(&s);
        if s != v {
            return Some(requote(w, &s));
        }
        if depth < MAX_DEPTH && w.quote.is_some() && v.contains(char::is_whitespace) {
            // A command inside a command: `bash -c "…"`, `ssh host '…'`.
            let (inner, changed) = redact_line(v, depth + 1);
            if changed {
                return Some(requote(w, &inner));
            }
        }
        None
    }
}

/// `scheme://user:password@host` becomes `scheme://…@host`, anywhere in `s`.
fn userinfo(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find("://") {
        let (head, tail) = rest.split_at(at + 3);
        out.push_str(head);
        let end = tail
            .find(|c: char| matches!(c, '/' | '?' | '#' | '"' | '\'') || c.is_whitespace())
            .unwrap_or(tail.len());
        let authority = &tail[..end];
        match authority.rfind('@') {
            Some(i) if i > 0 => {
                out.push('…');
                out.push_str(&authority[i..]);
            }
            _ => out.push_str(authority),
        }
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

/// The value of each secret-named `name=value`: `API_KEY=…`, `--password=…`,
/// `?token=…&page=2`. A value runs to the next space, or inside a query or
/// a form (`a=1&b=2`), to the next `&` or `;`.
fn pairs(s: &str) -> String {
    let name_char = |c: char| c.is_ascii_alphanumeric() || "_.-".contains(c);
    let mut out = String::with_capacity(s.len());
    let mut done = 0;
    let mut from = 0;
    while let Some(off) = s[from..].find('=') {
        let eq = from + off;
        let (start, before) = s[..eq]
            .char_indices()
            .rev()
            .find(|&(_, c)| !name_char(c))
            .map_or((0, None), |(i, c)| (i + c.len_utf8(), Some(c)));
        let value = eq + 1;
        from = value;
        if start == eq || !secret_name(&s[start..eq]) {
            continue;
        }
        let in_query = matches!(before, Some('?' | '&' | ';'));
        let end = s[value..]
            .find(|c: char| c.is_whitespace() || (in_query && matches!(c, '&' | ';' | '#')))
            .map_or(s.len(), |i| value + i);
        if end > value {
            out.push_str(&s[done..value]);
            out.push('…');
            done = end;
            from = end;
        }
    }
    out.push_str(&s[done..]);
    out
}

/// Where a string opened with `q` just before `from` closes.
fn closing(s: &str, from: usize, q: char) -> Option<usize> {
    let mut escaped = false;
    for (i, c) in s[from..].char_indices() {
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == q {
            return Some(from + i);
        }
    }
    None
}

/// The value of each secret-named JSON field: `{"password":"…"}`, also with
/// single quotes or a bare value.
fn json_fields(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut done = 0;
    let mut from = 0;
    while let Some(off) = s[from..].find(['"', '\'']) {
        let open = from + off;
        let q = if s[open..].starts_with('"') {
            '"'
        } else {
            '\''
        };
        let Some(close) = closing(s, open + 1, q) else {
            break;
        };
        from = close + 1;
        let rest = &s[from..];
        let Some(after_colon) = rest.trim_start().strip_prefix(':') else {
            continue;
        };
        let at = s.len() - after_colon.trim_start().len();
        let (start, end, next) = match s[at..].chars().next() {
            Some(c @ ('"' | '\'')) => match closing(s, at + 1, c) {
                Some(e) => (at + 1, e, e + 1),
                None => (at + 1, s.len(), s.len()),
            },
            Some(_) => {
                let e = s[at..]
                    .find(|c: char| matches!(c, ',' | '}' | ']') || c.is_whitespace())
                    .map_or(s.len(), |i| at + i);
                (at, e, e)
            }
            None => break,
        };
        if end > start && secret_name(&s[open + 1..close]) {
            out.push_str(&s[done..start]);
            out.push('…');
            done = end;
        }
        from = next;
    }
    out.push_str(&s[done..]);
    out
}

/// `Name: value` for a header that carries a credential. After `-H` any
/// secret-like name counts; elsewhere only names that are clearly headers
/// (`Authorization`, `Cookie`, `X-Api-Key`), so `auth: fix login` in a
/// commit message stays.
fn header(s: &str, after_h: bool) -> Header {
    let Some((name, rest)) = s.split_once(':') else {
        return Header::No;
    };
    let name = name.trim();
    let lower = name.to_ascii_lowercase();
    let well_formed = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        && !rest.starts_with("//");
    let clearly = lower.contains("authoriz") || lower.contains("cookie") || lower.contains('-');
    if !well_formed || !secret_name(name) || !(after_h || clearly) {
        return Header::No;
    }
    let at = s.len() - rest.trim_start().len();
    let value = &s[at..];
    let (first, more) = match value.split_once(char::is_whitespace) {
        Some((f, m)) => (f, m.trim()),
        None => (value, ""),
    };
    if value.is_empty() || (is_scheme(first) && more.is_empty()) {
        return Header::ValueNext;
    }
    if is_scheme(first) {
        return Header::Hidden(format!("{} …", &s[..at + first.len()]));
    }
    Header::Hidden(format!("{}…", &s[..at]))
}

/// Each piece of `s` that looks like a key on its own, hidden.
fn keys(s: &str) -> String {
    fn piece(out: &mut String, p: &str) {
        if looks_secret(p) {
            out.push('…');
        } else if let Some((k, v)) = p.split_once('=')
            && looks_secret(v)
        {
            out.push_str(k);
            out.push_str("=…");
        } else {
            out.push_str(p);
        }
    }
    let mut out = String::with_capacity(s.len());
    let mut start = 0;
    for (i, c) in s.char_indices() {
        if c.is_whitespace() || ":@?&,;\"'(){}[]<>".contains(c) {
            piece(&mut out, &s[start..i]);
            out.push(c);
            start = i + c.len_utf8();
        }
    }
    piece(&mut out, &s[start..]);
    out
}

pub fn truncate(s: &str) -> String {
    if s.chars().count() <= MAX_SUMMARY {
        return s.to_string();
    }
    let mut t: String = s.chars().take(MAX_SUMMARY - 1).collect();
    t.push('…');
    t
}

/// The host (and port) a URL points at: no user, password, path or query.
fn url_host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host)
        .trim()
}

/// The command line in a shell tool's input.
fn shell_line(input: &serde_json::Value) -> String {
    match input.get("command") {
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(serde_json::Value::Array(a)) => a
            .iter()
            .filter_map(|x| x.as_str())
            .collect::<Vec<_>>()
            .join(" "),
        _ => String::new(),
    }
}

/// What a tool call runs, fetches or calls: a redacted command, a host, or
/// `name from server` for an MCP tool. Search patterns and prompts to
/// subagents are contents, so those calls have no detail.
pub fn detail(tool: &str, input: &serde_json::Value) -> Option<String> {
    let text = match tool {
        "Bash" | "shell" | "exec_command" | "local_shell" => command(&shell_line(input)),
        "WebFetch" => truncate(url_host(input.get("url").and_then(|v| v.as_str())?)),
        other => {
            let (server, name) = other.strip_prefix("mcp__")?.split_once("__")?;
            truncate(&format!("{name} from {server}"))
        }
    };
    (!text.is_empty()).then_some(text)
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
            let cmd = shell_line(input);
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
            let host = url_host(url);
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
            "curl -H 'Authorization: Bearer …' https://x.dev"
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
    fn details_name_the_command_or_the_host_and_never_contents() {
        let d = |tool: &str, v: serde_json::Value| detail(tool, &v);
        assert_eq!(
            d("Bash", json!({"command": "API_KEY=hunter2 npm test"})).as_deref(),
            Some("API_KEY=… npm test")
        );
        assert_eq!(
            d("shell", json!({"command": ["npm", "ci"]})).as_deref(),
            Some("npm ci")
        );
        assert_eq!(
            d("WebFetch", json!({"url": "https://a:b@docs.dev/x?token=y"})).as_deref(),
            Some("docs.dev")
        );
        assert_eq!(
            d("mcp__linear__create_issue", json!({"title": "Secret"})).as_deref(),
            Some("create_issue from linear")
        );
        for (tool, input) in [
            ("Grep", json!({"pattern": "hunter2"})),
            ("Task", json!({"prompt": "hunter2"})),
            ("Write", json!({"file_path": "a", "content": "hunter2"})),
            ("Bash", json!({})),
        ] {
            assert_eq!(d(tool, input), None, "{tool}");
        }
    }

    #[test]
    fn credentials_in_commands_are_hidden() {
        let cases = [
            (
                "git clone https://x-access-token:ghs_abc@github.com/o/r.git",
                "git clone https://…@github.com/o/r.git",
            ),
            (
                "psql postgresql://app:s3cr3tPass@db.example.com/x",
                "psql postgresql://…@db.example.com/x",
            ),
            (
                "curl -u admin:hunter2 https://x",
                "curl -u admin:… https://x",
            ),
            ("mysql -u root -phunter2", "mysql -u root -p…"),
            (
                "docker login --password hunter2",
                "docker login --password …",
            ),
            ("sshpass -p hunter2 ssh h", "sshpass -p … ssh h"),
            (
                "curl -H 'X-Api-Key: 9f8e7d6c5b4a' u",
                "curl -H 'X-Api-Key: …' u",
            ),
            (
                "curl -H 'Authorization:Bearer abc.def.ghi' u",
                "curl -H 'Authorization:Bearer …' u",
            ),
            (
                r#"curl -d '{"password":"hunter2"}' u"#,
                r#"curl -d '{"password":"…"}' u"#,
            ),
            (
                "npm config set //registry.npmjs.org/:_authToken npm_abcd1234",
                "npm config set //registry.npmjs.org/:_authToken …",
            ),
            // The same, in the other shapes they come in.
            (
                "DATABASE_URL=postgres://app:pw@db/x npm start",
                "DATABASE_URL=postgres://…@db/x npm start",
            ),
            ("curl --user admin:hunter2 u", "curl --user admin:… u"),
            ("curl -uadmin:hunter2 u", "curl -uadmin:… u"),
            (
                "docker exec db mysql -uroot -phunter2 app",
                "docker exec db mysql -uroot -p… app",
            ),
            (
                "docker login -u me -p hunter2 ghcr.io",
                "docker login -u me -p … ghcr.io",
            ),
            ("redis-cli -a hunter2 ping", "redis-cli -a … ping"),
            (
                "openssl pkcs12 -in a.p12 -passin pass:hunter2",
                "openssl pkcs12 -in a.p12 -passin …",
            ),
            (
                "curl -H \"Authorization: token ghp_x\" u",
                "curl -H \"Authorization: token …\" u",
            ),
            (
                "curl -H Authorization: Bearer abc u",
                "curl -H Authorization: Bearer … u",
            ),
            ("curl -H 'Cookie: sid=abc' u", "curl -H 'Cookie: …' u"),
            (
                r#"curl -d '{"user": "ana", "api_key": "abc"}' u"#,
                r#"curl -d '{"user": "ana", "api_key": "…"}' u"#,
            ),
            (
                "curl -d 'user=ana&password=hunter2' u",
                "curl -d 'user=ana&password=…' u",
            ),
            (
                "curl 'https://x.dev/a?token=abc&page=2'",
                "curl 'https://x.dev/a?token=…&page=2'",
            ),
            (
                "git -c http.extraHeader=\"Authorization: Bearer abc\" clone u",
                "git -c \"http.extraHeader=Authorization: Bearer …\" clone u",
            ),
            (
                "bash -c \"mysql -uroot -phunter2 app\"",
                "bash -c \"mysql -uroot -p… app\"",
            ),
            (
                "git config --global github.token abc123",
                "git config --global github.token …",
            ),
            ("cargo publish --token abc123", "cargo publish --token …"),
            (
                "npm config set //registry.npmjs.org/:_authToken=npm_abcd1234",
                "npm config set //registry.npmjs.org/:_authToken=…",
            ),
        ];
        for (cmd, want) in cases {
            assert_eq!(command(cmd), want, "{cmd}");
        }
    }

    #[test]
    fn ordinary_commands_stay_readable() {
        for cmd in [
            "npm test",
            "git commit -m \"fix\"",
            "cargo build -p braidd",
            "git commit -m \"auth: fix the login form\"",
            "git log --author=Ana",
            "git log --author Ana",
            "docker run -p 8080:80 nginx",
            "ssh git@github.com",
            "mkdir -p src/lib && cargo test -p braid-agents",
            "mysql -u root -p app; cargo build -p braidd",
            "git push origin feature/auth:main",
            "docker login --password-stdin ghcr.io",
        ] {
            let want = if cmd.starts_with("mysql") {
                // The database name after a bare `-p` is hidden with it;
                // what follows the `;` is another command.
                "mysql -u root -p …; cargo build -p braidd".to_string()
            } else {
                cmd.to_string()
            };
            assert_eq!(command(cmd), want, "{cmd}");
        }
    }

    #[test]
    fn odd_lines_never_panic_and_long_ones_are_cut() {
        for cmd in [
            "é=1 ü:2 'unbalanced",
            "\"a…b=c\" '{\"é\": \"…\"}' x=",
            "curl -H",
            "mysql -p",
            "a\\",
            ";;; && || |",
            "\"key\":",
            "PASSWORD=",
            "x://@ y://a@ z://",
        ] {
            assert!(command(cmd).chars().count() <= MAX_SUMMARY, "{cmd}");
        }
        let long = format!(
            "echo {} --token ghp_abcdefghijklmnop1234",
            "word ".repeat(200_000)
        );
        let got = command(&long);
        assert_eq!(got.chars().count(), MAX_SUMMARY);
        assert!(!got.contains("ghp_"));
        let one_word = format!("curl -H 'X-Api-Key: {}'", "k".repeat(500_000));
        assert_eq!(command(&one_word), "curl -H 'X-Api-Key: …'");
    }

    #[test]
    fn web_fetches_name_only_the_host() {
        let cwd = std::path::Path::new("/w");
        let fetch = |url: &str| permission_summary("WebFetch", &json!({ "url": url }), cwd);
        assert_eq!(
            fetch("https://admin:hunter2@intranet.example.com"),
            "Wants to fetch intranet.example.com"
        );
        assert_eq!(fetch("https://x.dev?token=abc"), "Wants to fetch x.dev");
        assert_eq!(
            fetch("https://localhost:3000/a#b"),
            "Wants to fetch localhost:3000"
        );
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
