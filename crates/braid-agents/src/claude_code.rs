//! Claude Code's hook payloads (recorded from 2.1.267; see the fixtures).

use std::collections::HashMap;
use std::path::PathBuf;

use serde_json::Value;

use crate::redact::{detail, permission_summary, truncate};
use crate::{
    Agent, EditBase, EventKind, FileEdit, HookEvent, Result, ToolCall, absolute, net_lines,
    required, str_field,
};

pub fn parse(v: &Value) -> Result<HookEvent> {
    let name = required(v, "hook_event_name")?;
    let session_id = required(v, "session_id")?.to_string();
    let cwd = PathBuf::from(required(v, "cwd")?);
    let tool = str_field(v, "tool_name").map(str::to_string);
    let input = v.get("tool_input").cloned().unwrap_or(Value::Null);
    let kind = match name {
        "SessionStart" => EventKind::SessionStart,
        "UserPromptSubmit" => EventKind::Prompt,
        "PreToolUse" => EventKind::ToolStart,
        "PostToolUse" => EventKind::ToolEnd,
        "PostToolUseFailure" => EventKind::ToolFailed,
        "PermissionDenied" => EventKind::PermissionDenied,
        "PermissionRequest" => EventKind::PermissionRequest,
        "Notification" => match str_field(v, "notification_type").unwrap_or("") {
            "permission_prompt" => EventKind::PermissionRequest,
            "idle_prompt"
            | "agent_needs_input"
            | "elicitation_dialog"
            | "elicitation_url_dialog" => EventKind::NeedsInput,
            _ => EventKind::Other("notification".into()),
        },
        "Stop" | "StopFailure" => EventKind::TurnEnd,
        "SessionEnd" => EventKind::SessionEnd,
        other => EventKind::Other(other.to_string()),
    };

    let mut files = Vec::new();
    for key in ["file_path", "notebook_path", "path"] {
        if let Some(p) = input.get(key).and_then(|x| x.as_str()) {
            files.push(absolute(&cwd, p));
            break;
        }
    }

    let edits = if kind == EventKind::ToolEnd {
        match (tool.as_deref(), files.first()) {
            (Some(t @ ("Write" | "Edit" | "MultiEdit")), Some(path)) => {
                edit(t, &input, v.get("tool_response"), path.clone())
                    .into_iter()
                    .collect()
            }
            _ => Vec::new(),
        }
    } else {
        Vec::new()
    };

    // A notification only says which tool, if anything.
    let asks_for = (kind == EventKind::PermissionRequest && name == "Notification")
        .then(|| str_field(v, "message").unwrap_or(""))
        .and_then(|msg| msg.split_once("to use "))
        .map(|(_, t)| t.trim().trim_end_matches('.'))
        .filter(|t| !t.is_empty());
    let call = match asks_for {
        Some(t) => Some(ToolCall {
            id: None,
            tool: t.to_string(),
            input: None,
        }),
        None => ToolCall::from_payload(v),
    };

    let summary = match (&kind, name) {
        (EventKind::PermissionRequest, "PermissionRequest") => {
            tool.as_deref().map(|t| permission_summary(t, &input, &cwd))
        }
        (EventKind::PermissionRequest, _) => Some(match asks_for {
            Some(t) => truncate(&format!("Wants to use {t}")),
            None => "Wants your permission".into(),
        }),
        (EventKind::NeedsInput, _) => Some(
            match str_field(v, "notification_type") {
                Some("elicitation_dialog" | "elicitation_url_dialog") => "Asks you a question",
                _ => "Waiting for your input",
            }
            .into(),
        ),
        _ => None,
    };

    let detail = tool.as_deref().and_then(|t| detail(t, &input));

    Ok(HookEvent {
        agent: Agent::ClaudeCode,
        session_id,
        cwd,
        kind,
        model: str_field(v, "model").map(str::to_string),
        transcript: str_field(v, "transcript_path").map(PathBuf::from),
        tool,
        call,
        files,
        edits,
        detail,
        summary,
    })
}

fn lines(s: &str) -> Vec<String> {
    s.lines().map(str::to_string).collect()
}

/// What a Write, Edit or MultiEdit inserted.
///
/// With `userModified`, the person changed Claude's proposal in their
/// editor's diff before accepting it: the response (`content`, `newString`,
/// `structuredPatch`) holds what landed, the input still holds what Claude
/// proposed. Only landed lines that Claude proposed too are claimed; the
/// person's own lines get no claim, and when what landed can't be told,
/// nothing is claimed.
fn edit(tool: &str, input: &Value, response: Option<&Value>, path: PathBuf) -> Option<FileEdit> {
    let resp = response.unwrap_or(&Value::Null);
    let modified = resp.get("userModified").and_then(Value::as_bool) == Some(true);
    let mut e = landed(tool, input, resp, modified, path)?;
    if modified {
        keep_proposed(&mut e.inserted, &proposed(tool, input, resp));
    }
    Some(e)
}

/// What the tool call left in the file.
fn landed(
    tool: &str,
    input: &Value,
    resp: &Value,
    modified: bool,
    path: PathBuf,
) -> Option<FileEdit> {
    if tool == "Write" {
        // The response's content is what landed; the input's is Claude's.
        let content = match resp.get("content") {
            Some(Value::String(c)) => c.as_str(),
            _ if modified => return None,
            _ => input.get("content")?.as_str()?,
        };
        return Some(match resp.get("originalFile") {
            Some(Value::String(before)) => {
                let (inserted, removed) = braid_prov::inserted_lines(before, content);
                FileEdit {
                    path,
                    inserted,
                    removed,
                    base: EditBase::Exact,
                }
            }
            Some(Value::Null) => FileEdit {
                path,
                inserted: lines(content),
                removed: Vec::new(),
                base: EditBase::Exact,
            },
            _ => FileEdit {
                path,
                inserted: lines(content),
                removed: Vec::new(),
                base: if resp.get("type").and_then(|t| t.as_str()) == Some("create") {
                    EditBase::Exact
                } else {
                    EditBase::AgainstHead
                },
            },
        });
    }
    // Edit and MultiEdit: the structured patch says exactly what changed,
    // every occurrence included.
    if let Some(Value::Array(hunks)) = resp.get("structuredPatch") {
        let mut plus = Vec::new();
        let mut minus = Vec::new();
        for h in hunks {
            for l in h
                .get("lines")
                .and_then(|x| x.as_array())
                .into_iter()
                .flatten()
            {
                let Some(l) = l.as_str() else { continue };
                if let Some(a) = l.strip_prefix('+') {
                    plus.push(a.to_string());
                } else if let Some(r) = l.strip_prefix('-') {
                    minus.push(r.to_string());
                }
            }
        }
        let (inserted, removed) = net_lines(plus, minus);
        return Some(FileEdit {
            path,
            inserted,
            removed,
            base: EditBase::Exact,
        });
    }
    // No patch in the response: work it out from the strings, the person's
    // when they changed them (only an Edit's response has them).
    let pairs = if modified {
        if tool != "Edit" {
            return None;
        }
        let all = resp
            .get("replaceAll")
            .or_else(|| input.get("replace_all"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        vec![(
            resp.get("oldString")?.as_str()?.to_string(),
            resp.get("newString")?.as_str()?.to_string(),
            all,
        )]
    } else {
        pairs(tool, input)?
    };
    let before = resp.get("originalFile").and_then(|x| x.as_str());
    let (inserted, removed) = applied(before, &pairs);
    Some(FileEdit {
        path,
        inserted,
        removed,
        base: EditBase::Exact,
    })
}

/// The lines Claude's own proposal (the tool's input) inserts.
fn proposed(tool: &str, input: &Value, resp: &Value) -> Vec<String> {
    let before = resp.get("originalFile").and_then(|x| x.as_str());
    if tool == "Write" {
        return match input.get("content").and_then(Value::as_str) {
            Some(content) => braid_prov::inserted_lines(before.unwrap_or(""), content).0,
            None => Vec::new(),
        };
    }
    match pairs(tool, input) {
        Some(pairs) => applied(before, &pairs).0,
        None => Vec::new(),
    }
}

/// Keeps the inserted lines that are also in `proposed`, each at most as
/// often as it is there.
fn keep_proposed(inserted: &mut Vec<String>, proposed: &[String]) {
    let mut have: HashMap<i64, usize> = HashMap::new();
    for l in proposed {
        *have.entry(braid_prov::line_hash(l)).or_default() += 1;
    }
    inserted.retain(|l| match have.get_mut(&braid_prov::line_hash(l)) {
        Some(n) if *n > 0 => {
            *n -= 1;
            true
        }
        _ => false,
    });
}

/// An Edit's or MultiEdit's (old_string, new_string, replace_all) pairs.
fn pairs(tool: &str, input: &Value) -> Option<Vec<(String, String, bool)>> {
    let pair = |e: &Value| {
        Some((
            e.get("old_string")?.as_str()?.to_string(),
            e.get("new_string")?.as_str()?.to_string(),
            e.get("replace_all")
                .and_then(|x| x.as_bool())
                .unwrap_or(false),
        ))
    };
    if tool == "MultiEdit" {
        Some(
            input
                .get("edits")?
                .as_array()?
                .iter()
                .filter_map(pair)
                .collect(),
        )
    } else {
        Some(vec![pair(input)?])
    }
}

/// The lines `pairs` inserted and removed: replayed on the file before them
/// when there is one, else each pair's own lines, once. That may claim
/// fewer lines than a replace_all wrote, never more.
fn applied(before: Option<&str>, pairs: &[(String, String, bool)]) -> (Vec<String>, Vec<String>) {
    if let Some(before) = before
        && let Some(after) = replay(before, pairs)
    {
        return braid_prov::inserted_lines(before, &after);
    }
    let mut inserted = Vec::new();
    let mut removed = Vec::new();
    for (old, new, _) in pairs {
        let (ins, rem) = braid_prov::inserted_lines(old, new);
        inserted.extend(ins);
        removed.extend(rem);
    }
    (inserted, removed)
}

/// The file after `pairs` (old, new, replace_all), replayed in order on the
/// file before them, so a replace_all inside lines claims the whole lines
/// it changed, as the structured patch does. Parsing runs before the hook's
/// reply, so the work stays proportional to the payload: `None` when the
/// text would grow past twice what the payload carries (a short string
/// replaced everywhere by a long one), when replaying would scan more than
/// eight times that, or when an `old_string` isn't there to replace.
fn replay(before: &str, pairs: &[(String, String, bool)]) -> Option<String> {
    let carried = before.len()
        + pairs
            .iter()
            .map(|(o, n, _)| o.len() + n.len())
            .sum::<usize>();
    let mut budget = 8 * carried;
    let mut text = before.to_string();
    for (old, new, all) in pairs {
        if old.is_empty() {
            // Only creates a file.
            if !text.is_empty() {
                return None;
            }
            text.clone_from(new);
            continue;
        }
        budget = budget.checked_sub(2 * text.len())?;
        let n = if *all {
            text.matches(old.as_str()).count()
        } else {
            usize::from(text.contains(old.as_str()))
        };
        if n == 0
            || (text.len() - n * old.len()).saturating_add(n.saturating_mul(new.len()))
                > 2 * carried
        {
            return None;
        }
        text = if *all {
            text.replace(old.as_str(), new)
        } else {
            text.replacen(old.as_str(), new, 1)
        };
    }
    Some(text)
}
