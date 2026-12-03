use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::cli::StateArg;

pub const MAX_FIELD_BYTES: usize = 512;
const TRANSCRIPT_TAIL_BYTES: u64 = 128 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentState {
    Idle,
    Done,
    Thinking,
    Error,
    NeedsApproval,
}

impl AgentState {
    /// Higher value wins primary pill display when multiple agents are active.
    pub fn priority(self) -> u8 {
        match self {
            AgentState::Idle => 0,
            AgentState::Done => 1,
            AgentState::Thinking => 2,
            AgentState::Error => 3,
            AgentState::NeedsApproval => 4,
        }
    }

    pub fn badge_label(self) -> &'static str {
        match self {
            AgentState::Idle => "IDLE",
            AgentState::Done => "DONE",
            AgentState::Thinking => "ACTIVE",
            AgentState::Error => "ERROR",
            AgentState::NeedsApproval => "APPROVE",
        }
    }
}

impl From<StateArg> for AgentState {
    fn from(arg: StateArg) -> Self {
        match arg {
            StateArg::Idle => AgentState::Idle,
            StateArg::Thinking => AgentState::Thinking,
            StateArg::NeedsApproval => AgentState::NeedsApproval,
            StateArg::Done => AgentState::Done,
            StateArg::Error => AgentState::Error,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentEvent {
    pub agent: String,
    pub session: String,
    pub state: AgentState,
    #[serde(default)]
    pub repo: Option<String>,
    #[serde(default)]
    pub tool: Option<String>,
    #[serde(default)]
    pub msg: Option<String>,
    #[serde(default)]
    pub tokens_in: u64,
    #[serde(default)]
    pub tokens_out: u64,
    #[serde(default)]
    pub cost_usd: f64,
    #[serde(default)]
    pub pid: Option<u32>,
    /// When true, `tokens_in`/`tokens_out`/`cost_usd` represent cumulative session totals
    /// (e.g. from a Claude Code JSONL transcript) rather than per-event deltas.
    #[serde(default)]
    pub cumulative_usage: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionInfo {
    pub agent: String,
    pub session: String,
    pub state: AgentState,
    pub repo: Option<String>,
    pub tool: Option<String>,
    pub msg: Option<String>,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub cost_usd: f64,
    pub pid: Option<u32>,
    pub updated_epoch_secs: u64,
    #[serde(default)]
    pub updated_seq: u64,
    #[serde(default)]
    pub pending_approval: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalDecision {
    pub allow: bool,
    #[serde(default)]
    pub reason: Option<String>,
}

fn default_approval_timeout_secs() -> u64 {
    120
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HudSnapshot {
    pub primary_state: AgentState,
    pub headline: String,
    /// Headline body without the leading badge label (prevents duplicate badges in TUI).
    #[serde(default)]
    pub summary: String,
    pub active_count: usize,
    pub total_tokens: u64,
    pub total_cost_usd: f64,
    #[serde(default)]
    pub seq: u64,
    pub sessions: Vec<SessionInfo>,
}

/// Authenticated RPC wire envelope. Every request must include a valid bearer token.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcEnvelope {
    pub token: String,
    #[serde(flatten)]
    pub request: RpcRequest,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum RpcRequest {
    Emit {
        event: AgentEvent,
    },
    RequestApproval {
        event: AgentEvent,
        #[serde(default = "default_approval_timeout_secs")]
        timeout_secs: u64,
    },
    ResolveApproval {
        session: String,
        allow: bool,
        #[serde(default)]
        reason: Option<String>,
    },
    Status,
    Clear {
        session: Option<String>,
    },
    Kill {
        session: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcResponse {
    pub ok: bool,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub snapshot: Option<HudSnapshot>,
    #[serde(default)]
    pub decision: Option<ApprovalDecision>,
}

impl RpcResponse {
    pub fn ok(message: Option<String>, snapshot: Option<HudSnapshot>) -> Self {
        Self {
            ok: true,
            message,
            snapshot,
            decision: None,
        }
    }

    pub fn err(message: impl Into<String>, snapshot: Option<HudSnapshot>) -> Self {
        Self {
            ok: false,
            message: Some(message.into()),
            snapshot,
            decision: None,
        }
    }
}

/// Format Claude Code's official PermissionRequest hook decision JSON.
pub fn format_claude_permission_decision(allow: bool, reason: Option<&str>) -> Value {
    let behavior = if allow { "allow" } else { "deny" };
    let msg = reason
        .map(|r| sanitize_text(r, MAX_FIELD_BYTES))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if allow {
                "Approved via hudpill".to_string()
            } else {
                "Denied via hudpill".to_string()
            }
        });

    serde_json::json!({
        "hookSpecificOutput": {
            "hookEventName": "PermissionRequest",
            "decision": {
                "behavior": behavior,
                "message": msg
            }
        }
    })
}

/// Return true if the raw Claude Code hook stdin JSON represents a `PermissionRequest` event.
pub fn is_claude_permission_request(raw: &str) -> bool {
    serde_json::from_str::<Value>(raw)
        .ok()
        .and_then(|v| {
            v.get("hook_event_name")
                .and_then(Value::as_str)
                .map(|s| s == "PermissionRequest")
        })
        .unwrap_or(false)
}

/// Strip all ANSI/VT escape sequences (CSI, OSC, DCS/PM/APC/SOS, 2-byte ESC) and
/// C0/C1 control characters, then truncate safely to `max_bytes` UTF-8 bytes.
pub fn sanitize_text(input: &str, max_bytes: usize) -> String {
    let bytes = input.as_bytes();
    let mut cleaned = String::with_capacity(input.len().min(max_bytes));
    let mut i = 0;

    while i < bytes.len() {
        let b = bytes[i];

        // ESC sequences
        if b == 0x1B {
            i += 1;
            if i >= bytes.len() {
                break;
            }
            match bytes[i] {
                // CSI: ESC [ ... (0x40..=0x7E)
                b'[' => {
                    i += 1;
                    while i < bytes.len() && !(0x40..=0x7E).contains(&bytes[i]) {
                        i += 1;
                    }
                    if i < bytes.len() {
                        i += 1;
                    }
                }
                // OSC (]), DCS (P), SOS (X), PM (^), APC (_): terminated by BEL (0x07) or ST (ESC \)
                b']' | b'P' | b'X' | b'^' | b'_' => {
                    i += 1;
                    while i < bytes.len() {
                        if bytes[i] == 0x07 {
                            i += 1;
                            break;
                        }
                        if bytes[i] == 0x1B && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                            i += 2;
                            break;
                        }
                        i += 1;
                    }
                }
                // 2-byte ESC sequence (e.g. ESC c, ESC ( B)
                _ => {
                    i += 1;
                }
            }
            continue;
        }

        // Decode next UTF-8 char
        let ch = match input[i..].chars().next() {
            Some(c) => c,
            None => break,
        };
        let ch_len = ch.len_utf8();
        i += ch_len;

        let cp = ch as u32;
        // Replace CR/LF/TAB with space; drop all other C0 (0x00..=0x1F), DEL (0x7F), C1 (0x80..=0x9F)
        if ch == '\n' || ch == '\r' || ch == '\t' {
            if !cleaned.ends_with(' ') {
                cleaned.push(' ');
            }
            continue;
        }
        if cp <= 0x1F || cp == 0x7F || (0x80..=0x9F).contains(&cp) {
            continue;
        }

        cleaned.push(ch);
    }

    let trimmed = cleaned.trim();
    truncate_utf8_bytes(trimmed, max_bytes)
}

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

/// Extract a concise human-readable detail string from Claude Code `tool_input`.
fn summarize_tool_input(tool_name: Option<&str>, tool_input: Option<&Value>) -> Option<String> {
    let input = tool_input?.as_object()?;
    let detail = input
        .get("command")
        .and_then(Value::as_str)
        .or_else(|| input.get("file_path").and_then(Value::as_str))
        .or_else(|| input.get("path").and_then(Value::as_str))
        .or_else(|| input.get("pattern").and_then(Value::as_str))
        .or_else(|| input.get("url").and_then(Value::as_str))
        .or_else(|| input.get("description").and_then(Value::as_str))?;

    let compact = sanitize_text(detail, 72);
    if compact.is_empty() {
        return None;
    }

    // For file paths, show the filename if path is long
    let display =
        if (input.contains_key("file_path") || input.contains_key("path")) && compact.len() > 36 {
            Path::new(&compact)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&compact)
                .to_string()
        } else {
            compact
        };

    match tool_name {
        Some(t) if !t.is_empty() => Some(format!("{}: {}", t, display)),
        _ => Some(display),
    }
}

/// Usage metrics extracted from a Claude Code JSONL transcript file.
#[derive(Debug, Default, Clone, Copy)]
pub struct TranscriptUsage {
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub cost_usd: f64,
}

/// Tail a Claude Code JSONL transcript file (up to 128 KiB from EOF) and sum usage
/// across assistant messages (deduplicated by message id if present).
pub fn parse_transcript_usage(path: &Path) -> Option<TranscriptUsage> {
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let start = len.saturating_sub(TRANSCRIPT_TAIL_BYTES);
    file.seek(SeekFrom::Start(start)).ok()?;

    let mut buf = String::new();
    file.read_to_string(&mut buf).ok()?;

    // If we seeked into the middle of a line, skip the partial first line.
    let content = if start > 0 {
        let idx = buf.find('\n')?;
        &buf[idx + 1..]
    } else {
        &buf
    };

    let mut total = TranscriptUsage::default();
    let mut seen_ids = std::collections::HashSet::new();
    let mut found_any = false;

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || !trimmed.starts_with('{') {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };

        // Top-level costUSD if provided by Claude Code
        let explicit_cost = v.get("costUSD").and_then(Value::as_f64);

        let msg_obj = v.get("message").unwrap_or(&v);
        if let Some(id) = msg_obj.get("id").and_then(Value::as_str) {
            if !seen_ids.insert(id.to_string()) {
                continue;
            }
        }

        let Some(usage) = msg_obj.get("usage").and_then(Value::as_object) else {
            if let Some(c) = explicit_cost {
                if c.is_finite() && c > 0.0 {
                    total.cost_usd += c;
                    found_any = true;
                }
            }
            continue;
        };

        let input_tokens = usage
            .get("input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let cache_create = usage
            .get("cache_creation_input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let cache_read = usage
            .get("cache_read_input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let output_tokens = usage
            .get("output_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);

        let all_in = input_tokens
            .saturating_add(cache_create)
            .saturating_add(cache_read);
        if all_in == 0 && output_tokens == 0 && explicit_cost.is_none() {
            continue;
        }

        found_any = true;
        total.tokens_in = total.tokens_in.saturating_add(all_in);
        total.tokens_out = total.tokens_out.saturating_add(output_tokens);

        if let Some(c) = explicit_cost {
            if c.is_finite() && c > 0.0 {
                total.cost_usd += c;
            }
        } else {
            let model = msg_obj
                .get("model")
                .and_then(Value::as_str)
                .unwrap_or("claude-sonnet");
            total.cost_usd +=
                estimate_claude_cost(model, input_tokens, cache_create, cache_read, output_tokens);
        }
    }

    if found_any {
        Some(total)
    } else {
        None
    }
}

/// Estimate USD cost from Claude model name and token counts (USD per 1M tokens).
fn estimate_claude_cost(
    model: &str,
    input: u64,
    cache_create: u64,
    cache_read: u64,
    output: u64,
) -> f64 {
    let lower = model.to_lowercase();
    let (in_rate, out_rate) = if lower.contains("opus") {
        (15.0, 75.0)
    } else if lower.contains("haiku") {
        (0.80, 4.0)
    } else {
        // Sonnet default
        (3.0, 15.0)
    };
    let cache_create_rate = in_rate * 1.25;
    let cache_read_rate = in_rate * 0.10;

    (input as f64 * in_rate
        + cache_create as f64 * cache_create_rate
        + cache_read as f64 * cache_read_rate
        + output as f64 * out_rate)
        / 1_000_000.0
}

/// Parse Claude Code hook JSON from stdin into a normalized `AgentEvent`.
pub fn parse_claude_hook_json(raw: &str) -> Result<AgentEvent> {
    let v: Value = serde_json::from_str(raw).context("Invalid JSON on stdin for Claude hook")?;
    let event_name = v
        .get("hook_event_name")
        .and_then(Value::as_str)
        .unwrap_or("PreToolUse");
    let session = v
        .get("session_id")
        .and_then(Value::as_str)
        .unwrap_or("claude-default")
        .to_string();
    let repo = v
        .get("cwd")
        .and_then(Value::as_str)
        .and_then(|p| Path::new(p).file_name())
        .and_then(|n| n.to_str())
        .map(ToOwned::to_owned);
    let tool = v
        .get("tool_name")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let tool_input = v.get("tool_input");
    let notif_msg = v
        .get("message")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let notif_type = v.get("notification_type").and_then(Value::as_str);

    let (state, msg) = match event_name {
        "PermissionRequest" => {
            let summary = summarize_tool_input(tool.as_deref(), tool_input)
                .or_else(|| tool.as_deref().map(|t| format!("Approve {}?", t)))
                .or(notif_msg)
                .or_else(|| Some("Approval required".into()));
            (AgentState::NeedsApproval, summary)
        }
        "Notification" => {
            let st = match notif_type {
                Some("permission_prompt") | Some("elicitation_dialog") => AgentState::NeedsApproval,
                Some("idle_prompt") => AgentState::Done,
                _ => {
                    let lower = notif_msg.as_deref().unwrap_or("").to_lowercase();
                    if lower.contains("permission")
                        || lower.contains("approve")
                        || lower.contains("waiting")
                    {
                        AgentState::NeedsApproval
                    } else {
                        AgentState::Thinking
                    }
                }
            };
            (st, notif_msg.or_else(|| Some("Awaiting input".into())))
        }
        "PreToolUse" => {
            let summary = summarize_tool_input(tool.as_deref(), tool_input)
                .or_else(|| tool.as_deref().map(|t| format!("Running {}", t)))
                .or_else(|| Some("Running tool".into()));
            (AgentState::Thinking, summary)
        }
        "PostToolUse" => {
            let summary = tool
                .as_deref()
                .map(|t| format!("Finished {}", t))
                .or_else(|| Some("Processing tool output".into()));
            (AgentState::Thinking, summary)
        }
        "PostToolUseFailure" => {
            let err_text = v
                .get("error")
                .and_then(Value::as_str)
                .map(|e| sanitize_text(e, 72));
            let summary = match (tool.as_deref(), err_text.as_deref()) {
                (Some(t), Some(e)) if !e.is_empty() => Some(format!("{} failed: {}", t, e)),
                (Some(t), _) => Some(format!("{} failed", t)),
                (None, Some(e)) if !e.is_empty() => Some(e.to_string()),
                _ => Some("Tool failed".into()),
            };
            (AgentState::Error, summary)
        }
        "Stop" | "SubagentStop" => (AgentState::Done, Some("Turn finished".into())),
        "SessionEnd" => (AgentState::Done, Some("Session ended".into())),
        _ => (AgentState::Thinking, notif_msg),
    };

    let (tokens_in, tokens_out, cost_usd, cumulative_usage) = v
        .get("transcript_path")
        .and_then(Value::as_str)
        .filter(|p| !p.is_empty())
        .and_then(|p| parse_transcript_usage(Path::new(p)))
        .map(|u| (u.tokens_in, u.tokens_out, u.cost_usd, true))
        .unwrap_or((0, 0, 0.0, false));

    Ok(AgentEvent {
        agent: "claude".to_string(),
        session,
        state,
        repo,
        tool,
        msg,
        tokens_in,
        tokens_out,
        cost_usd,
        pid: None,
        cumulative_usage,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_osc52_clipboard_injection_and_csi_sequences() {
        let malicious =
            "\x1b]52;c;SGVsbG8=\x07\x1b[1;31mDeploy\x1b[0m\x1b]0;EvilTitle\x1b\\ ok\r\nnext";
        let clean = sanitize_text(malicious, 512);
        assert_eq!(clean, "Deploy ok next");
        assert!(!clean.contains('\x1b'));
        assert!(!clean.contains('\x07'));
    }

    #[test]
    fn parses_permission_request_with_tool_input_command() {
        let raw = r#"{"hook_event_name":"PermissionRequest","session_id":"s1","cwd":"/work/hudpill","tool_name":"Bash","tool_input":{"command":"cargo test --all"}}"#;
        let ev = parse_claude_hook_json(raw).unwrap();
        assert_eq!(ev.state, AgentState::NeedsApproval);
        assert_eq!(ev.repo.as_deref(), Some("hudpill"));
        assert_eq!(ev.msg.as_deref(), Some("Bash: cargo test --all"));
    }

    #[test]
    fn parses_pre_tool_use_with_file_path() {
        let raw = r#"{"hook_event_name":"PreToolUse","session_id":"s1","cwd":"/work/hudpill","tool_name":"Edit","tool_input":{"file_path":"/very/long/workspace/path/to/src/main.rs"}}"#;
        let ev = parse_claude_hook_json(raw).unwrap();
        assert_eq!(ev.state, AgentState::Thinking);
        assert_eq!(ev.msg.as_deref(), Some("Edit: main.rs"));
    }

    #[test]
    fn parses_post_tool_use_failure_as_error() {
        let raw = r#"{"hook_event_name":"PostToolUseFailure","session_id":"s1","tool_name":"Bash","error":"exit code 101"}"#;
        let ev = parse_claude_hook_json(raw).unwrap();
        assert_eq!(ev.state, AgentState::Error);
        assert_eq!(ev.msg.as_deref(), Some("Bash failed: exit code 101"));
    }

    #[test]
    fn parses_notification_types_and_fallback_text() {
        let perm = parse_claude_hook_json(
            r#"{"hook_event_name":"Notification","session_id":"abc","notification_type":"permission_prompt","message":"Allow Bash?"}"#,
        )
        .unwrap();
        assert_eq!(perm.state, AgentState::NeedsApproval);

        let idle = parse_claude_hook_json(
            r#"{"hook_event_name":"Notification","session_id":"abc","notification_type":"idle_prompt","message":"Waiting"}"#,
        )
        .unwrap();
        assert_eq!(idle.state, AgentState::Done);
    }

    #[test]
    fn parses_stop_and_session_end_as_done() {
        let stop =
            parse_claude_hook_json(r#"{"hook_event_name":"Stop","session_id":"abc"}"#).unwrap();
        assert_eq!(stop.state, AgentState::Done);

        let end = parse_claude_hook_json(r#"{"hook_event_name":"SessionEnd","session_id":"abc"}"#)
            .unwrap();
        assert_eq!(end.state, AgentState::Done);
        assert_eq!(end.msg.as_deref(), Some("Session ended"));
    }

    #[test]
    fn parses_transcript_jsonl_tail_for_tokens_and_cost() {
        let tmp =
            std::env::temp_dir().join(format!("hudpill-transcript-{}.jsonl", std::process::id()));
        let jsonl = concat!(
            r#"{"type":"assistant","message":{"id":"m1","model":"claude-sonnet-4","usage":{"input_tokens":10000,"output_tokens":2000}}}"#,
            "\n",
            // Duplicate message id must be deduplicated
            r#"{"type":"assistant","message":{"id":"m1","model":"claude-sonnet-4","usage":{"input_tokens":10000,"output_tokens":2000}}}"#,
            "\n",
            r#"{"type":"assistant","costUSD":0.04,"message":{"id":"m2","model":"claude-sonnet-4","usage":{"input_tokens":5000,"cache_read_input_tokens":1000,"output_tokens":500}}}"#,
            "\n"
        );
        std::fs::write(&tmp, jsonl).unwrap();

        let hook_json = serde_json::json!({
            "hook_event_name": "PostToolUse",
            "session_id": "s1",
            "tool_name": "Read",
            "transcript_path": tmp.to_str().unwrap()
        });
        let ev = parse_claude_hook_json(&hook_json.to_string()).unwrap();
        assert!(ev.cumulative_usage);
        assert_eq!(ev.tokens_in, 16_000);
        assert_eq!(ev.tokens_out, 2_500);
        // m1: (10000*3 + 2000*15)/1e6 = 0.06, m2 explicit costUSD: 0.04 -> total 0.10
        assert!((ev.cost_usd - 0.10).abs() < 1e-6);

        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn formats_claude_permission_request_allow_and_deny_json() {
        let allow_json = format_claude_permission_decision(true, Some("\x1b[31mLooks safe\x1b[0m"));
        assert_eq!(
            allow_json["hookSpecificOutput"]["hookEventName"],
            "PermissionRequest"
        );
        assert_eq!(
            allow_json["hookSpecificOutput"]["decision"]["behavior"],
            "allow"
        );
        assert_eq!(
            allow_json["hookSpecificOutput"]["decision"]["message"],
            "Looks safe"
        );

        let deny_json = format_claude_permission_decision(false, None);
        assert_eq!(
            deny_json["hookSpecificOutput"]["decision"]["behavior"],
            "deny"
        );
        assert_eq!(
            deny_json["hookSpecificOutput"]["decision"]["message"],
            "Denied via hudpill"
        );
    }

    #[test]
    fn detects_claude_permission_request_event_name() {
        assert!(is_claude_permission_request(
            r#"{"hook_event_name":"PermissionRequest","session_id":"s1"}"#
        ));
        assert!(!is_claude_permission_request(
            r#"{"hook_event_name":"PreToolUse","session_id":"s1"}"#
        ));
        assert!(!is_claude_permission_request("not json"));
    }
}
