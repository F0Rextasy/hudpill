use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::Serialize;
use serde_json::{json, Map, Value};

use crate::cli::HookTarget;

const CLAUDE_HOOK_CMD: &str = "hudpill emit --from-claude-hook";
const CLAUDE_APPROVAL_HOOK_CMD: &str = "hudpill emit --from-claude-hook --wait-approval";
const CODEX_NOTIFY_LINE: &str = r#"notify = ["hudpill", "emit", "--agent", "codex", "--state", "done", "--msg", "Codex turn finished"] # hudpill"#;
const OPENCODE_MARKER: &str = "// hudpill-managed-plugin";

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

/// Cursor hook events in `~/.cursor/hooks.json`.
pub const CURSOR_EVENTS: [(&str, &str); 3] = [
    (
        "beforeShellExecution",
        "hudpill emit --agent cursor --state thinking --tool Shell",
    ),
    (
        "afterFileEdit",
        "hudpill emit --agent cursor --state thinking --tool Edit",
    ),
    (
        "stop",
        "hudpill emit --agent cursor --state done --msg \"Turn finished\"",
    ),
];

/// Gemini CLI hook events in `~/.gemini/settings.json`.
pub const GEMINI_MATCHER_EVENTS: [(&str, &str); 3] = [
    (
        "BeforeTool",
        "hudpill emit --agent gemini --state thinking --msg \"Running tool\"",
    ),
    (
        "AfterTool",
        "hudpill emit --agent gemini --state thinking --msg \"Finished tool\"",
    ),
    (
        "Notification",
        "hudpill emit --agent gemini --state needs-approval --msg \"Gemini notification\"",
    ),
];
pub const GEMINI_LIFECYCLE_EVENTS: [(&str, &str); 1] = [(
    "SessionEnd",
    "hudpill emit --agent gemini --state done --msg \"Session ended\"",
)];

const OPENCODE_PLUGIN_JS: &str = r#"// hudpill-managed-plugin
// Emits live OpenCode session telemetry to hudpill (fail-open if daemon is offline).
import { spawn } from "node:child_process";

function emit(state, msg, tool) {
  const args = ["emit", "--agent", "opencode", "--state", state];
  if (tool) args.push("--tool", tool);
  if (msg) args.push("--msg", msg);
  try {
    const child = spawn("hudpill", args, { stdio: "ignore", detached: true });
    child.unref();
  } catch {
    // Fail open silently
  }
}

export const HudpillPlugin = async () => ({
  event: async ({ event }) => {
    if (!event || !event.type) return;
    if (event.type === "permission.asked") {
      emit("needs-approval", "OpenCode permission prompt");
    } else if (event.type === "session.error") {
      emit("error", "OpenCode session error");
    } else if (event.type === "session.idle") {
      emit("done", "Turn finished");
    }
  },
  "tool.execute.before": async (input) => {
    const toolName = input && input.tool ? String(input.tool) : "Tool";
    emit("thinking", `Running ${toolName}`, toolName);
  },
});
"#;

#[derive(Debug, Clone, Serialize)]
pub struct HookStatus {
    pub agent: String,
    pub path: String,
    pub installed: bool,
    pub hook_count: usize,
}

pub fn all_hook_targets() -> [HookTarget; 5] {
    [
        HookTarget::Claude,
        HookTarget::Codex,
        HookTarget::Opencode,
        HookTarget::Cursor,
        HookTarget::Gemini,
    ]
}

pub fn hook_target_name(target: HookTarget) -> &'static str {
    match target {
        HookTarget::Claude => "claude",
        HookTarget::Codex => "codex",
        HookTarget::Opencode => "opencode",
        HookTarget::Cursor => "cursor",
        HookTarget::Gemini => "gemini",
    }
}

pub fn default_hook_path_in_home(home: &Path, target: HookTarget) -> PathBuf {
    match target {
        HookTarget::Claude => home.join(".claude").join("settings.json"),
        HookTarget::Codex => home.join(".codex").join("config.toml"),
        HookTarget::Opencode => home
            .join(".config")
            .join("opencode")
            .join("plugins")
            .join("hudpill.js"),
        HookTarget::Cursor => home.join(".cursor").join("hooks.json"),
        HookTarget::Gemini => home.join(".gemini").join("settings.json"),
    }
}

pub fn default_hook_path(target: HookTarget) -> Result<PathBuf> {
    let home =
        std::env::home_dir().context("Could not determine home directory for agent hook config")?;
    Ok(default_hook_path_in_home(&home, target))
}

pub fn install_hooks(target: HookTarget, path: &Path) -> Result<usize> {
    match target {
        HookTarget::Claude => install_claude_hooks(path),
        HookTarget::Codex => install_codex_hooks(path),
        HookTarget::Opencode => install_opencode_hooks(path),
        HookTarget::Cursor => install_cursor_hooks(path),
        HookTarget::Gemini => install_gemini_hooks(path),
    }
}

pub fn uninstall_hooks(target: HookTarget, path: &Path) -> Result<usize> {
    match target {
        HookTarget::Claude => uninstall_claude_hooks(path),
        HookTarget::Codex => uninstall_codex_hooks(path),
        HookTarget::Opencode => uninstall_opencode_hooks(path),
        HookTarget::Cursor => uninstall_cursor_hooks(path),
        HookTarget::Gemini => uninstall_gemini_hooks(path),
    }
}

pub fn inspect_hooks(target: HookTarget, path: &Path) -> HookStatus {
    let hook_count = count_installed_hooks(target, path);
    HookStatus {
        agent: hook_target_name(target).to_string(),
        path: path.display().to_string(),
        installed: hook_count > 0,
        hook_count,
    }
}

fn count_installed_hooks(target: HookTarget, path: &Path) -> usize {
    if !path.is_file() {
        return 0;
    }
    match target {
        HookTarget::Claude => {
            let Ok(root) = load_or_empty_object(path) else {
                return 0;
            };
            let Some(hooks_obj) = root.get("hooks").and_then(Value::as_object) else {
                return 0;
            };
            MATCHER_EVENTS
                .iter()
                .chain(LIFECYCLE_EVENTS.iter())
                .filter(|ev| {
                    hooks_obj
                        .get(**ev)
                        .and_then(Value::as_array)
                        .is_some_and(|arr| has_hudpill_hook(arr))
                })
                .count()
        }
        HookTarget::Codex => fs::read_to_string(path)
            .map(|raw| usize::from(raw.lines().any(is_codex_hudpill_notify_line)))
            .unwrap_or(0),
        HookTarget::Opencode => fs::read_to_string(path)
            .map(|raw| usize::from(raw.contains(OPENCODE_MARKER)))
            .unwrap_or(0),
        HookTarget::Cursor => {
            let Ok(root) = load_or_empty_object(path) else {
                return 0;
            };
            let Some(hooks_obj) = root.get("hooks").and_then(Value::as_object) else {
                return 0;
            };
            CURSOR_EVENTS
                .iter()
                .filter(|(ev, _)| {
                    hooks_obj
                        .get(*ev)
                        .and_then(Value::as_array)
                        .is_some_and(|arr| arr.iter().any(hook_item_is_hudpill))
                })
                .count()
        }
        HookTarget::Gemini => {
            let Ok(root) = load_or_empty_object(path) else {
                return 0;
            };
            let Some(hooks_obj) = root.get("hooks").and_then(Value::as_object) else {
                return 0;
            };
            GEMINI_MATCHER_EVENTS
                .iter()
                .map(|(ev, _)| *ev)
                .chain(GEMINI_LIFECYCLE_EVENTS.iter().map(|(ev, _)| *ev))
                .filter(|ev| {
                    hooks_obj
                        .get(*ev)
                        .and_then(Value::as_array)
                        .is_some_and(|arr| has_hudpill_hook(arr))
                })
                .count()
        }
    }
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

        let cmd = if event_name == "PermissionRequest" {
            CLAUDE_APPROVAL_HOOK_CMD
        } else {
            CLAUDE_HOOK_CMD
        };

        if !has_hudpill_hook(list) {
            list.push(json!({
                "matcher": "",
                "hooks": [{
                    "type": "command",
                    "command": cmd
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
                    "command": CLAUDE_HOOK_CMD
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
    uninstall_nested_json_hooks(
        settings_path,
        &MATCHER_EVENTS
            .iter()
            .chain(LIFECYCLE_EVENTS.iter())
            .copied()
            .collect::<Vec<_>>(),
    )
}

/// Idempotently install a top-level `notify = [...]` command in OpenAI Codex `~/.codex/config.toml`.
pub fn install_codex_hooks(config_path: &Path) -> Result<usize> {
    let existing = if config_path.is_file() {
        fs::read_to_string(config_path)
            .with_context(|| format!("Failed to read {}", config_path.display()))?
    } else {
        String::new()
    };

    if existing.lines().any(is_codex_hudpill_notify_line) {
        return Ok(0);
    }

    // Check for an existing non-hudpill top-level `notify =` key
    let mut in_table = false;
    for line in existing.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && !trimmed.starts_with("[[") {
            in_table = true;
        }
        if !in_table && is_toml_notify_assignment(trimmed) {
            bail!(
                "Existing non-hudpill `notify` setting found in {}; remove or chain it manually",
                config_path.display()
            );
        }
    }

    backup_if_needed(config_path)?;

    // Insert top-level `notify = ...` before the first `[table]` header so TOML stays valid
    let mut out_lines: Vec<String> = Vec::new();
    let mut inserted = false;
    for line in existing.lines() {
        let trimmed = line.trim();
        if !inserted && trimmed.starts_with('[') {
            out_lines.push(CODEX_NOTIFY_LINE.to_string());
            out_lines.push(String::new());
            inserted = true;
        }
        out_lines.push(line.to_string());
    }
    if !inserted {
        out_lines.push(CODEX_NOTIFY_LINE.to_string());
    }
    let content = out_lines.join("\n") + "\n";
    atomic_write_text(config_path, &content)?;
    Ok(1)
}

/// Remove ONLY the `hudpill` notify line from `~/.codex/config.toml`.
pub fn uninstall_codex_hooks(config_path: &Path) -> Result<usize> {
    if !config_path.is_file() {
        return Ok(0);
    }
    let existing = fs::read_to_string(config_path)
        .with_context(|| format!("Failed to read {}", config_path.display()))?;
    backup_if_needed(config_path)?;

    let mut removed = 0usize;
    let mut kept = Vec::new();
    for line in existing.lines() {
        if is_codex_hudpill_notify_line(line) {
            removed += 1;
        } else {
            kept.push(line);
        }
    }
    if removed > 0 {
        let content = if kept.is_empty() {
            String::new()
        } else {
            kept.join("\n") + "\n"
        };
        atomic_write_text(config_path, &content)?;
    }
    Ok(removed)
}

/// Idempotently install the `hudpill` OpenCode plugin (`~/.config/opencode/plugins/hudpill.js`).
pub fn install_opencode_hooks(plugin_path: &Path) -> Result<usize> {
    if plugin_path.is_file() {
        let existing = fs::read_to_string(plugin_path)
            .with_context(|| format!("Failed to read {}", plugin_path.display()))?;
        if existing.contains(OPENCODE_MARKER) {
            return Ok(0);
        }
        backup_if_needed(plugin_path)?;
    }
    atomic_write_text(plugin_path, OPENCODE_PLUGIN_JS)?;
    Ok(1)
}

/// Remove the `hudpill`-managed OpenCode plugin (never deletes user-authored files).
pub fn uninstall_opencode_hooks(plugin_path: &Path) -> Result<usize> {
    if !plugin_path.is_file() {
        return Ok(0);
    }
    let existing = fs::read_to_string(plugin_path)
        .with_context(|| format!("Failed to read {}", plugin_path.display()))?;
    if !existing.contains(OPENCODE_MARKER) {
        return Ok(0);
    }
    backup_if_needed(plugin_path)?;
    fs::remove_file(plugin_path)
        .with_context(|| format!("Failed to remove {}", plugin_path.display()))?;
    Ok(1)
}

/// Idempotently install `hudpill` hooks into Cursor's `~/.cursor/hooks.json`.
pub fn install_cursor_hooks(hooks_path: &Path) -> Result<usize> {
    let mut root = load_or_empty_object(hooks_path)?;
    backup_if_needed(hooks_path)?;

    let obj = root
        .as_object_mut()
        .context("hooks.json root must be a JSON object")?;
    obj.entry("version").or_insert_with(|| json!(1));
    let hooks_obj = obj
        .entry("hooks")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .context("hooks.json 'hooks' must be a JSON object")?;

    let mut added = 0usize;
    for (event_name, cmd) in CURSOR_EVENTS {
        let list = hooks_obj
            .entry(event_name)
            .or_insert_with(|| Value::Array(Vec::new()))
            .as_array_mut()
            .with_context(|| format!("hooks.{} must be an array", event_name))?;
        if !list.iter().any(hook_item_is_hudpill) {
            list.push(json!({ "command": cmd }));
            added += 1;
        }
    }

    atomic_write_json(hooks_path, &root)?;
    Ok(added)
}

/// Remove ONLY `hudpill` entries from Cursor's `~/.cursor/hooks.json`.
pub fn uninstall_cursor_hooks(hooks_path: &Path) -> Result<usize> {
    if !hooks_path.is_file() {
        return Ok(0);
    }
    let mut root = load_or_empty_object(hooks_path)?;
    backup_if_needed(hooks_path)?;

    let mut removed = 0usize;
    if let Some(hooks_obj) = root.get_mut("hooks").and_then(Value::as_object_mut) {
        for (event_name, _) in CURSOR_EVENTS {
            if let Some(list) = hooks_obj.get_mut(event_name).and_then(Value::as_array_mut) {
                let before = list.len();
                list.retain(|item| !hook_item_is_hudpill(item));
                removed += before - list.len();
            }
        }
    }

    atomic_write_json(hooks_path, &root)?;
    Ok(removed)
}

/// Idempotently install `hudpill` hooks into Gemini CLI's `~/.gemini/settings.json`.
pub fn install_gemini_hooks(settings_path: &Path) -> Result<usize> {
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
    for (event_name, cmd) in GEMINI_MATCHER_EVENTS {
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
                    "command": cmd
                }]
            }));
            added += 1;
        }
    }

    for (event_name, cmd) in GEMINI_LIFECYCLE_EVENTS {
        let list = hooks_obj
            .entry(event_name)
            .or_insert_with(|| Value::Array(Vec::new()))
            .as_array_mut()
            .with_context(|| format!("hooks.{} must be an array", event_name))?;
        if !has_hudpill_hook(list) {
            list.push(json!({
                "hooks": [{
                    "type": "command",
                    "command": cmd
                }]
            }));
            added += 1;
        }
    }

    atomic_write_json(settings_path, &root)?;
    Ok(added)
}

/// Remove ONLY `hudpill` entries from Gemini CLI's `~/.gemini/settings.json`.
pub fn uninstall_gemini_hooks(settings_path: &Path) -> Result<usize> {
    let events: Vec<&str> = GEMINI_MATCHER_EVENTS
        .iter()
        .map(|(ev, _)| *ev)
        .chain(GEMINI_LIFECYCLE_EVENTS.iter().map(|(ev, _)| *ev))
        .collect();
    uninstall_nested_json_hooks(settings_path, &events)
}

fn uninstall_nested_json_hooks(settings_path: &Path, event_names: &[&str]) -> Result<usize> {
    if !settings_path.is_file() {
        return Ok(0);
    }
    let mut root = load_or_empty_object(settings_path)?;
    backup_if_needed(settings_path)?;

    let mut removed = 0usize;
    if let Some(hooks_obj) = root.get_mut("hooks").and_then(Value::as_object_mut) {
        for event_name in event_names {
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

fn is_toml_notify_assignment(trimmed: &str) -> bool {
    if trimmed.starts_with('#') {
        return false;
    }
    let Some(rest) = trimmed.strip_prefix("notify") else {
        return false;
    };
    rest.trim_start().starts_with('=')
}

fn is_codex_hudpill_notify_line(line: &str) -> bool {
    let trimmed = line.trim();
    is_toml_notify_assignment(trimmed) && trimmed.contains("hudpill")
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

/// Write UTF-8 text atomically via temp file in the same directory + rename.
fn atomic_write_text(path: &Path, content: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let mut tmp_name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_else(|| "config".into());
    tmp_name.push(format!(".tmp.{}", std::process::id()));
    let tmp_path = path.with_file_name(tmp_name);

    {
        let mut file = fs::File::create(&tmp_path)
            .with_context(|| format!("Failed to create temp file {}", tmp_path.display()))?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
    }

    fs::rename(&tmp_path, path).with_context(|| {
        let _ = fs::remove_file(&tmp_path);
        format!("Failed to atomically replace {}", path.display())
    })?;
    Ok(())
}

/// Write JSON atomically via temp file in the same directory + rename.
fn atomic_write_json(path: &Path, root: &Value) -> Result<()> {
    let serialized = serde_json::to_string_pretty(root)? + "\n";
    atomic_write_text(path, &serialized)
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

    #[test]
    fn claude_permission_request_wires_wait_approval_flag() {
        let dir = std::env::temp_dir().join(format!("hudpill-hook-wait-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let settings = dir.join("settings.json");

        assert_eq!(install_claude_hooks(&settings).unwrap(), 7);
        let parsed: Value = serde_json::from_str(&fs::read_to_string(&settings).unwrap()).unwrap();
        let cmd = parsed["hooks"]["PermissionRequest"][0]["hooks"][0]["command"]
            .as_str()
            .unwrap();
        assert!(cmd.contains("--wait-approval"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn codex_hook_install_inserts_before_toml_table_is_idempotent_and_uninstalls() {
        let dir = std::env::temp_dir().join(format!("hudpill-hook-codex-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let cfg = dir.join("config.toml");
        let original = "model = \"o3\"\n\n[mcp_servers.demo]\ncommand = \"node\"\n";
        fs::write(&cfg, original).unwrap();

        assert_eq!(install_codex_hooks(&cfg).unwrap(), 1);
        assert_eq!(install_codex_hooks(&cfg).unwrap(), 0); // idempotent
        assert_eq!(
            fs::read_to_string(dir.join("config.toml.bak")).unwrap(),
            original
        );

        let text = fs::read_to_string(&cfg).unwrap();
        let notify_pos = text.find("notify = [").unwrap();
        let table_pos = text.find("[mcp_servers.demo]").unwrap();
        assert!(
            notify_pos < table_pos,
            "top-level notify must precede TOML tables"
        );
        assert_eq!(inspect_hooks(HookTarget::Codex, &cfg).hook_count, 1);

        assert_eq!(uninstall_codex_hooks(&cfg).unwrap(), 1);
        assert_eq!(inspect_hooks(HookTarget::Codex, &cfg).hook_count, 0);
        let after = fs::read_to_string(&cfg).unwrap();
        assert!(after.contains("[mcp_servers.demo]"));
        assert!(!after.contains("hudpill"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cursor_hook_install_is_idempotent_preserves_siblings_and_uninstalls() {
        let dir = std::env::temp_dir().join(format!("hudpill-hook-cursor-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let cfg = dir.join("hooks.json");
        fs::write(
            &cfg,
            r#"{"version":1,"hooks":{"stop":[{"command":"echo keep"}]}}"#,
        )
        .unwrap();

        assert_eq!(install_cursor_hooks(&cfg).unwrap(), 3);
        assert_eq!(install_cursor_hooks(&cfg).unwrap(), 0);
        assert_eq!(inspect_hooks(HookTarget::Cursor, &cfg).hook_count, 3);

        assert_eq!(uninstall_cursor_hooks(&cfg).unwrap(), 3);
        let after: Value = serde_json::from_str(&fs::read_to_string(&cfg).unwrap()).unwrap();
        assert_eq!(after["hooks"]["stop"].as_array().unwrap().len(), 1);
        assert_eq!(after["hooks"]["stop"][0]["command"], json!("echo keep"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn gemini_hook_install_is_idempotent_preserves_siblings_and_uninstalls() {
        let dir = std::env::temp_dir().join(format!("hudpill-hook-gemini-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let cfg = dir.join("settings.json");
        fs::write(
            &cfg,
            r#"{"hooks":{"BeforeTool":[{"matcher":"","hooks":[{"type":"command","command":"echo custom"}]}]}}"#,
        )
        .unwrap();

        assert_eq!(install_gemini_hooks(&cfg).unwrap(), 4);
        assert_eq!(install_gemini_hooks(&cfg).unwrap(), 0);
        assert_eq!(inspect_hooks(HookTarget::Gemini, &cfg).hook_count, 4);

        assert_eq!(uninstall_gemini_hooks(&cfg).unwrap(), 4);
        let after: Value = serde_json::from_str(&fs::read_to_string(&cfg).unwrap()).unwrap();
        let before_tool = after["hooks"]["BeforeTool"].as_array().unwrap();
        assert_eq!(before_tool.len(), 1);
        assert_eq!(before_tool[0]["hooks"][0]["command"], json!("echo custom"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn opencode_plugin_install_is_idempotent_and_preserves_unmanaged_files() {
        let dir =
            std::env::temp_dir().join(format!("hudpill-hook-opencode-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let plugin = dir.join("hudpill.js");

        assert_eq!(install_opencode_hooks(&plugin).unwrap(), 1);
        assert_eq!(install_opencode_hooks(&plugin).unwrap(), 0);
        assert_eq!(inspect_hooks(HookTarget::Opencode, &plugin).hook_count, 1);

        assert_eq!(uninstall_opencode_hooks(&plugin).unwrap(), 1);
        assert!(!plugin.exists());

        // Unmanaged user file must NOT be deleted by uninstall
        fs::write(&plugin, "// custom user plugin\nexport default {};\n").unwrap();
        assert_eq!(uninstall_opencode_hooks(&plugin).unwrap(), 0);
        assert!(plugin.is_file());

        let _ = fs::remove_dir_all(&dir);
    }
}
