//! Claude Code's hook payloads (recorded from 2.1.267; see the fixtures).

use std::path::PathBuf;

use serde_json::Value;

use crate::redact::{permission_summary, truncate};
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
        summary,
    })
}

fn lines(s: &str) -> Vec<String> {
    s.lines().map(str::to_string).collect()
}

/// What a Write, Edit or MultiEdit inserted.
fn edit(tool: &str, input: &Value, response: Option<&Value>, path: PathBuf) -> Option<FileEdit> {
    let resp = response.unwrap_or(&Value::Null);
    if tool == "Write" {
        let content = input.get("content")?.as_str()?;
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
    // No patch in the response: work it out from the strings.
    let pairs: Vec<(String, String, bool)> = if tool == "MultiEdit" {
        input
            .get("edits")?
            .as_array()?
            .iter()
            .filter_map(|e| {
                Some((
                    e.get("old_string")?.as_str()?.to_string(),
                    e.get("new_string")?.as_str()?.to_string(),
                    e.get("replace_all")
                        .and_then(|x| x.as_bool())
                        .unwrap_or(false),
                ))
            })
            .collect()
    } else {
        vec![(
            input.get("old_string")?.as_str()?.to_string(),
            input.get("new_string")?.as_str()?.to_string(),
            input
                .get("replace_all")
                .and_then(|x| x.as_bool())
                .unwrap_or(false),
        )]
    };
    let original = resp.get("originalFile").and_then(|x| x.as_str());
    let mut inserted = Vec::new();
    let mut removed = Vec::new();
    for (old, new, all) in pairs {
        let times = match (all, original) {
            (true, Some(text)) if !old.is_empty() => text.matches(old.as_str()).count().max(1),
            _ => 1,
        };
        let (ins, rem) = braid_prov::inserted_lines(&old, &new);
        for _ in 0..times {
            inserted.extend(ins.iter().cloned());
            removed.extend(rem.iter().cloned());
        }
    }
    Some(FileEdit {
        path,
        inserted,
        removed,
        base: EditBase::Exact,
    })
}
