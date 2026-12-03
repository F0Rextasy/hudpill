use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde_json::{json, Map, Value};

const HOOK_CMD: &str = "hudpill emit --from-claude-hook";

/// Events that accept a regex `matcher` field (empty string `""` = catch-all).
pub const MATCHER_EVENTS: [&str; 5] = [
    "PermissionRequest",
    "PreToolUse",
    "PostToolUse",
    "PostToolUseFailure",
    "Notification",
];

/// Lifecycle events that do not use a `matcher` field in Claude Code.
pub const LIFECYCLE_EVENTS: [&str; 2] = ["Stop", "SessionEnd"];

pub fn default_claude_settings_path() -> Result<PathBuf> {
    let home = std::env::home_dir()
        .context("Could not determine home directory for ~/.claude/settings.json")?;
    Ok(home.join(".claude").join("settings.json"))
}

/// Idempotently install `hudpill` hooks into Claude Code's `settings.json`,
/// preserving all existing user hooks and keeping the original `.bak` backup intact.
pub fn install_claude_hooks(settings_path: &Path) -> Result<usize> {
    let mut root = load_or_empty_object(settings_path)?;
    backup_if_needed(settings_path)?;

    let hooks_obj = root
        .as_object_mut()
        .context("settings.json root must be a JSON object")?
        .entry("hooks")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .context("settings.json 'hooks' must be a JSON object")?;

    let mut added = 0usize;

    for event_name in MATCHER_EVENTS {
        let list = hooks_obj
            .entry(event_name)
            .or_insert_with(|| Value::Array(Vec::new()))
            .as_array_mut()
            .with_context(|| format!("hooks.{} must be an array", event_name))?;

        if !has_hudpill_hook(list) {
            list.push(json!({
                "matcher": "",
                "hooks": [{
                    "type": "command",
                    "command": HOOK_CMD
                }]
            }));
            added += 1;
        }
    }

    for event_name in LIFECYCLE_EVENTS {
        let list = hooks_obj
            .entry(event_name)
            .or_insert_with(|| Value::Array(Vec::new()))
            .as_array_mut()
            .with_context(|| format!("hooks.{} must be an array", event_name))?;

        if !has_hudpill_hook(list) {
            list.push(json!({
                "hooks": [{
                    "type": "command",
                    "command": HOOK_CMD
                }]
            }));
            added += 1;
        }
    }

    atomic_write_json(settings_path, &root)?;
    Ok(added)
}

/// Remove ONLY `hudpill` command entries from Claude Code's `settings.json`,
/// preserving sibling user hooks even inside the same matcher block.
pub fn uninstall_claude_hooks(settings_path: &Path) -> Result<usize> {
    if !settings_path.is_file() {
        return Ok(0);
    }
    let mut root = load_or_empty_object(settings_path)?;
    backup_if_needed(settings_path)?;

    let mut removed = 0usize;
    if let Some(hooks_obj) = root.get_mut("hooks").and_then(Value::as_object_mut) {
        for event_name in MATCHER_EVENTS.iter().chain(LIFECYCLE_EVENTS.iter()) {
            if let Some(list) = hooks_obj.get_mut(*event_name).and_then(Value::as_array_mut) {
                let mut i = 0;
                while i < list.len() {
                    let mut remove_block = false;
                    if let Some(inner_hooks) =
                        list[i].get_mut("hooks").and_then(Value::as_array_mut)
                    {
                        let before = inner_hooks.len();
                        inner_hooks.retain(|h| !hook_item_is_hudpill(h));
                        let diff = before - inner_hooks.len();
                        removed += diff;
                        if diff > 0 && inner_hooks.is_empty() {
                            remove_block = true;
                        }
                    }
                    if remove_block {
                        list.remove(i);
                    } else {
                        i += 1;
                    }
                }
            }
        }
    }

    atomic_write_json(settings_path, &root)?;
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

/// Create `<path>.bak` only if `path` exists AND `<path>.bak` does not already exist,
/// so double-install never overwrites the user's original backup.
fn backup_if_needed(path: &Path) -> Result<()> {
    if path.is_file() {
        let mut bak = path.as_os_str().to_os_string();
        bak.push(".bak");
        let bak_path = PathBuf::from(bak);
        if !bak_path.exists() {
            fs::copy(path, &bak_path)?;
        }
    }
    Ok(())
}

/// Write JSON atomically via temp file in the same directory + rename.
fn atomic_write_json(path: &Path, root: &Value) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let serialized = serde_json::to_string_pretty(root)? + "\n";

    let mut tmp_name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_else(|| "settings.json".into());
    tmp_name.push(format!(".tmp.{}", std::process::id()));
    let tmp_path = path.with_file_name(tmp_name);

    {
        let mut file = fs::File::create(&tmp_path)
            .with_context(|| format!("Failed to create temp file {}", tmp_path.display()))?;
        file.write_all(serialized.as_bytes())?;
        file.sync_all()?;
    }

    fs::rename(&tmp_path, path).with_context(|| {
        let _ = fs::remove_file(&tmp_path);
        format!("Failed to atomically replace {}", path.display())
    })?;
    Ok(())
}

fn has_hudpill_hook(list: &[Value]) -> bool {
    list.iter().any(|entry| {
        entry
            .get("hooks")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().any(hook_item_is_hudpill))
            .unwrap_or(false)
    })
}

fn hook_item_is_hudpill(hook_item: &Value) -> bool {
    hook_item
        .get("command")
        .and_then(Value::as_str)
        .map(|c| c.contains("hudpill emit"))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_registers_all_7_events_with_valid_matchers_and_is_idempotent() {
        let dir = std::env::temp_dir().join(format!("hudpill-hook-7-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let settings = dir.join("settings.json");

        fs::write(
            &settings,
            r#"{"theme":"dark","hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"echo custom"}]}]}}"#,
        )
        .unwrap();

        assert_eq!(install_claude_hooks(&settings).unwrap(), 7);
        assert_eq!(install_claude_hooks(&settings).unwrap(), 0); // idempotent!

        let parsed: Value = serde_json::from_str(&fs::read_to_string(&settings).unwrap()).unwrap();
        assert_eq!(parsed["theme"], json!("dark"));
        for ev in MATCHER_EVENTS {
            let arr = parsed["hooks"][ev].as_array().unwrap();
            let hud_entry = arr
                .iter()
                .find(|e| has_hudpill_hook(&[(*e).clone()]))
                .unwrap();
            assert_eq!(hud_entry["matcher"], json!(""));
        }
        for ev in LIFECYCLE_EVENTS {
            let arr = parsed["hooks"][ev].as_array().unwrap();
            assert!(arr[0].get("matcher").is_none());
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn double_install_preserves_original_bak_file() {
        let dir = std::env::temp_dir().join(format!("hudpill-hook-bak-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let settings = dir.join("settings.json");
        let original = r#"{"original":true}"#;
        fs::write(&settings, original).unwrap();

        assert_eq!(install_claude_hooks(&settings).unwrap(), 7);
        assert_eq!(install_claude_hooks(&settings).unwrap(), 0);

        let bak = dir.join("settings.json.bak");
        assert_eq!(fs::read_to_string(&bak).unwrap(), original);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn uninstall_preserves_sibling_user_hooks_in_same_matcher_block() {
        let dir = std::env::temp_dir().join(format!("hudpill-hook-sib-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let settings = dir.join("settings.json");

        fs::write(
            &settings,
            r#"{
              "hooks": {
                "PreToolUse": [
                  {
                    "matcher": "",
                    "hooks": [
                      {"type": "command", "command": "echo keep-me"},
                      {"type": "command", "command": "hudpill emit --from-claude-hook"}
                    ]
                  }
                ]
              }
            }"#,
        )
        .unwrap();

        assert_eq!(uninstall_claude_hooks(&settings).unwrap(), 1);
        let after: Value = serde_json::from_str(&fs::read_to_string(&settings).unwrap()).unwrap();
        let pre = after["hooks"]["PreToolUse"].as_array().unwrap();
        assert_eq!(pre.len(), 1);
        let inner = pre[0]["hooks"].as_array().unwrap();
        assert_eq!(inner.len(), 1);
        assert_eq!(inner[0]["command"], json!("echo keep-me"));

        let _ = fs::remove_dir_all(&dir);
    }
}
