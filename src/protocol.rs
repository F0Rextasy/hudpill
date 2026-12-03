use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::cli::StateArg;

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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HudSnapshot {
    pub primary_state: AgentState,
    pub headline: String,
    pub active_count: usize,
    pub total_tokens: u64,
    pub total_cost_usd: f64,
    pub sessions: Vec<SessionInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum RpcRequest {
    Emit { event: AgentEvent },
    Status,
    Clear { session: Option<String> },
    Kill { session: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcResponse {
    pub ok: bool,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub snapshot: Option<HudSnapshot>,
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
    let notif_msg = v
        .get("message")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);

    let (state, msg) = match event_name {
        "Notification" => {
            let lower = notif_msg.as_deref().unwrap_or("").to_lowercase();
            let st = if lower.contains("permission")
                || lower.contains("approve")
                || lower.contains("waiting")
            {
                AgentState::NeedsApproval
            } else {
                AgentState::Thinking
            };
            (st, notif_msg.or_else(|| Some("Awaiting input".into())))
        }
        "PreToolUse" => {
            let summary = tool
                .as_deref()
                .map(|t| format!("Running {}", t))
                .unwrap_or_else(|| "Running tool".into());
            (AgentState::Thinking, Some(summary))
        }
        "PostToolUse" => (AgentState::Thinking, Some("Processing tool output".into())),
        "Stop" | "SubagentStop" => (AgentState::Done, Some("Turn finished".into())),
        _ => (AgentState::Thinking, notif_msg),
    };

    Ok(AgentEvent {
        agent: "claude".to_string(),
        session,
        state,
        repo,
        tool,
        msg,
        tokens_in: 0,
        tokens_out: 0,
        cost_usd: 0.0,
        pid: None,
    })
}
