use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde_json::{json, Map, Value};

const HOOK_CMD: &str = "hudpill emit --from-claude-hook";
const CLAUDE_EVENTS: [&str; 4] = ["PreToolUse", "PostToolUse", "Notification", "Stop"];

pub fn default_claude_settings_path() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".claude")
        .join("settings.json")
}

/// Idempotently install `hudpill` hooks into Claude Code's `settings.json`,
/// preserving all existing user hooks and writing a `.bak` backup first.
pub fn install_claude_hooks(settings_path: &Path) -> Result<usize> {
    let mut root = load_or_empty_object(settings_path)?;
    backup_if_exists(settings_path)?;

    let hooks_obj = root
        .as_object_mut()
        .context("settings.json root must be a JSON object")?
        .entry("hooks")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .context("settings.json 'hooks' must be a JSON object")?;

    let mut added = 0usize;
    for event_name in CLAUDE_EVENTS {
        let list = hooks_obj
            .entry(event_name)
            .or_insert_with(|| Value::Array(Vec::new()))
            .as_array_mut()
            .with_context(|| format!("hooks.{} must be an array", event_name))?;

        if !has_hudpill_hook(list) {
            list.push(json!({
                "matcher": "*",
                "hooks": [{
                    "type": "command",
                    "command": HOOK_CMD
                }]
            }));
            added += 1;
        }
    }

    if let Some(parent) = settings_path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(settings_path, serde_json::to_string_pretty(&root)? + "\n")?;
    Ok(added)
}

/// Remove only `hudpill` hook entries from Claude Code's `settings.json`.
pub fn uninstall_claude_hooks(settings_path: &Path) -> Result<usize> {
    if !settings_path.is_file() {
        return Ok(0);
    }
    let mut root = load_or_empty_object(settings_path)?;
    backup_if_exists(settings_path)?;

    let mut removed = 0usize;
    if let Some(hooks_obj) = root.get_mut("hooks").and_then(Value::as_object_mut) {
        for event_name in CLAUDE_EVENTS {
            if let Some(list) = hooks_obj.get_mut(event_name).and_then(Value::as_array_mut) {
                let before = list.len();
                list.retain(|entry| !entry_is_hudpill(entry));
                removed += before - list.len();
            }
        }
    }

    fs::write(settings_path, serde_json::to_string_pretty(&root)? + "\n")?;
    Ok(removed)
}

fn load_or_empty_object(path: &Path) -> Result<Value> {
    if !path.is_file() {
        return Ok(Value::Object(Map::new()));
    }
    let raw =
        fs::read_to_string(path).with_context(|| format!("Failed to read {}", path.display()))?;
    if raw.trim().is_empty() {
        return Ok(Value::Object(Map::new()));
    }
    serde_json::from_str(&raw).with_context(|| format!("Invalid JSON in {}", path.display()))
}

fn backup_if_exists(path: &Path) -> Result<()> {
    if path.is_file() {
        let mut bak = path.as_os_str().to_os_string();
        bak.push(".bak");
        fs::copy(path, PathBuf::from(bak))?;
    }
    Ok(())
}

fn has_hudpill_hook(list: &[Value]) -> bool {
    list.iter().any(entry_is_hudpill)
}

fn entry_is_hudpill(entry: &Value) -> bool {
    entry
        .get("hooks")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter().any(|h| {
                h.get("command")
                    .and_then(Value::as_str)
                    .map(|c| c.contains("hudpill emit"))
                    .unwrap_or(false)
            })
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_is_idempotent_and_preserves_user_hooks() {
        let dir = std::env::temp_dir().join(format!("hudpill-hook-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let settings = dir.join("settings.json");

        fs::write(
            &settings,
            r#"{"theme":"dark","hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"echo custom"}]}]}}"#,
        )
        .unwrap();

        assert_eq!(install_claude_hooks(&settings).unwrap(), 4);
        assert_eq!(install_claude_hooks(&settings).unwrap(), 0); // idempotent!

        let parsed: Value = serde_json::from_str(&fs::read_to_string(&settings).unwrap()).unwrap();
        assert_eq!(parsed["theme"], json!("dark"));
        assert_eq!(parsed["hooks"]["PreToolUse"].as_array().unwrap().len(), 2);

        assert_eq!(uninstall_claude_hooks(&settings).unwrap(), 4);
        let after: Value = serde_json::from_str(&fs::read_to_string(&settings).unwrap()).unwrap();
        assert_eq!(after["hooks"]["PreToolUse"].as_array().unwrap().len(), 1);

        let _ = fs::remove_dir_all(&dir);
    }
}
