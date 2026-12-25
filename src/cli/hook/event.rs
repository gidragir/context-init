//! Fields of a hook payload, as Claude Code and Antigravity send them.

use serde_json::Value;
use std::path::PathBuf;

pub(super) fn extract_target_path(v: &Value) -> Option<String> {
    let candidates = [
        v.pointer("/tool_input/file_path"),
        v.pointer("/tool_input/path"),
        v.pointer("/toolCall/args/Path"),
        v.pointer("/toolCall/args/AbsolutePath"),
        v.pointer("/toolCall/args/file_path"),
        v.pointer("/toolCall/args/path"),
        v.get("file_path"),
        v.get("path"),
    ];
    candidates
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::trim)
        .find(|s| !s.is_empty())
        .map(str::to_string)
}

pub(super) fn extract_cwd_hint(v: &Value) -> Option<PathBuf> {
    let candidates = [v.get("cwd"), v.pointer("/workspacePaths/0")];
    candidates
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::trim)
        .find(|s| !s.is_empty())
        .map(PathBuf::from)
}
