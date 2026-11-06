//! Codex's hook payloads (from its hook documentation; see the fixtures).
//! Edits arrive as `apply_patch` calls whose `tool_input.command` holds the
//! patch text.

use std::path::PathBuf;

use serde_json::Value;

use crate::redact::permission_summary;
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
    let edits = if kind == EventKind::ToolEnd {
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

    Ok(HookEvent {
        agent: Agent::Codex,
        session_id,
        cwd,
        kind,
        model: str_field(v, "model").map(str::to_string),
        transcript: None,
        tool,
        call: ToolCall::from_payload(v),
        files,
        edits,
        summary,
    })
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
