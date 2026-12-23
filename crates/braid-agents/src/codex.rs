//! Codex's hook payloads (from its hook documentation; see the fixtures).
//! Edits arrive as `apply_patch` calls whose `tool_input.command` holds the
//! patch text.

use std::path::PathBuf;

use serde_json::Value;

use crate::redact::{detail, permission_summary};
use crate::{
    Agent, EditBase, EventKind, FileEdit, HookEvent, Result, ToolCall, absolute, net_lines, patch,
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
        "PermissionRequest" => EventKind::PermissionRequest,
        // Both end the turn: the agent waits for the person.
        "Stop" | "Interrupt" => EventKind::TurnEnd,
        "SessionEnd" => EventKind::SessionEnd,
        other => EventKind::Other(other.to_string()),
    };

    let patch_text = if tool.as_deref() == Some("apply_patch") {
        patch_text(&input)
    } else {
        None
    };
    let parsed = patch_text.as_deref().map(patch::parse).unwrap_or_default();
    let files: Vec<PathBuf> = parsed.iter().map(|f| absolute(&cwd, &f.path)).collect();
    // Only a patch that applied wrote anything. Lines from one that failed
    // never landed: claiming them would later call a person's identical line
    // AI, and their `-` lines would drop real pending AI lines. An outcome
    // that can't be read counts as failed: unclaimed lines stay unknown,
    // which is the honest answer, while a wrong claim is never undone.
    let edits = if kind == EventKind::ToolEnd
        && !parsed.is_empty()
        && applied(v.get("tool_response")) == Some(true)
    {
        parsed
            .into_iter()
            .filter(|f| !f.deleted)
            .map(|f| {
                let (inserted, removed) = net_lines(f.added, f.removed);
                FileEdit {
                    path: absolute(&cwd, &f.path),
                    inserted,
                    removed,
                    base: EditBase::Exact,
                }
            })
            .filter(|e| !e.inserted.is_empty() || !e.removed.is_empty())
            .collect()
    } else {
        Vec::new()
    };
    let summary = match kind {
        EventKind::PermissionRequest => {
            let t = tool.as_deref().unwrap_or("a tool");
            let t = if t == "apply_patch" { "Edit" } else { t };
            let mut input = input.clone();
            if let (Some(f), Some(obj)) = (files.first(), input.as_object_mut()) {
                obj.insert("file_path".into(), Value::String(f.display().to_string()));
            }
            Some(permission_summary(t, &input, &cwd))
        }
        _ => None,
    };

    let detail = tool.as_deref().and_then(|t| detail(t, &input));

    Ok(HookEvent {
        agent: Agent::Codex,
        session_id,
        cwd,
        kind,
        model: str_field(v, "model").map(str::to_string),
        transcript: str_field(v, "transcript_path").map(PathBuf::from),
        tool,
        call: ToolCall::from_payload(v),
        files,
        edits,
        detail,
        summary,
    })
}

/// Whether a tool call succeeded, from its `tool_response`: the recorded
/// text (`Exit code: 0 … Success.`), the documented `{"success": true}`, or
/// an exit code. `None` when it doesn't say.
fn applied(response: Option<&Value>) -> Option<bool> {
    match response? {
        Value::Bool(b) => Some(*b),
        Value::String(s) => {
            if let Ok(v @ Value::Object(_)) = serde_json::from_str::<Value>(s) {
                return applied(Some(&v));
            }
            for line in s.lines().map(str::trim) {
                if let Some(code) = line.strip_prefix("Exit code:") {
                    return code.trim().parse::<i64>().ok().map(|c| c == 0);
                }
            }
            s.lines()
                .any(|l| l.trim_start().starts_with("Success."))
                .then_some(true)
        }
        Value::Object(o) => {
            if let Some(b) = o.get("success").and_then(Value::as_bool) {
                return Some(b);
            }
            if o.get("error").is_some_and(|e| !e.is_null()) {
                return Some(false);
            }
            let code = o
                .get("exit_code")
                .or_else(|| o.get("metadata").and_then(|m| m.get("exit_code")));
            if let Some(c) = code.and_then(Value::as_i64) {
                return Some(c == 0);
            }
            applied(o.get("output"))
        }
        _ => None,
    }
}

/// The patch from `tool_input`, whichever shape it comes in.
fn patch_text(input: &Value) -> Option<String> {
    let looks = |s: &str| s.contains("*** Begin Patch");
    for key in ["command", "input", "patch"] {
        match input.get(key) {
            Some(Value::String(s)) if looks(s) => return Some(s.clone()),
            Some(Value::Array(parts)) => {
                if let Some(s) = parts.iter().filter_map(|p| p.as_str()).find(|s| looks(s)) {
                    return Some(s.to_string());
                }
            }
            _ => {}
        }
    }
    match input {
        Value::String(s) if looks(s) => Some(s.clone()),
        _ => None,
    }
}
