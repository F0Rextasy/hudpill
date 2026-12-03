use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::protocol::{AgentEvent, AgentState, HudSnapshot, SessionInfo};

#[derive(Debug, Default)]
pub struct HudState {
    sessions: BTreeMap<String, SessionInfo>,
    daily_tokens: u64,
    daily_cost_usd: f64,
}

impl HudState {
    pub fn apply_event(&mut self, event: AgentEvent) {
        let now = now_epoch_secs();
        self.daily_tokens = self
            .daily_tokens
            .saturating_add(event.tokens_in)
            .saturating_add(event.tokens_out);
        if event.cost_usd.is_finite() && event.cost_usd > 0.0 {
            self.daily_cost_usd += event.cost_usd;
        }

        let entry = self
            .sessions
            .entry(event.session.clone())
            .or_insert_with(|| SessionInfo {
                agent: event.agent.clone(),
                session: event.session.clone(),
                state: event.state,
                repo: event.repo.clone(),
                tool: event.tool.clone(),
                msg: event.msg.clone(),
                tokens_in: 0,
                tokens_out: 0,
                cost_usd: 0.0,
                pid: event.pid,
                updated_epoch_secs: now,
            });

        entry.agent = event.agent;
        entry.state = event.state;
        if event.repo.is_some() {
            entry.repo = event.repo;
        }
        if event.tool.is_some() {
            entry.tool = event.tool;
        }
        if event.msg.is_some() {
            entry.msg = event.msg;
        }
        if event.pid.is_some() {
            entry.pid = event.pid;
        }
        entry.tokens_in = entry.tokens_in.saturating_add(event.tokens_in);
        entry.tokens_out = entry.tokens_out.saturating_add(event.tokens_out);
        if event.cost_usd.is_finite() && event.cost_usd > 0.0 {
            entry.cost_usd += event.cost_usd;
        }
        entry.updated_epoch_secs = now;
    }

    pub fn clear(&mut self, session: Option<&str>) -> usize {
        if let Some(id) = session {
            usize::from(self.sessions.remove(id).is_some())
        } else {
            let before = self.sessions.len();
            self.sessions
                .retain(|_, s| !matches!(s.state, AgentState::Done | AgentState::Idle));
            before - self.sessions.len()
        }
    }

    pub fn session_pid(&self, session: &str) -> Option<u32> {
        self.sessions.get(session).and_then(|s| s.pid)
    }

    #[cfg(any(windows, test))]
    pub fn primary_pid(&self) -> Option<u32> {
        self.primary_session().and_then(|s| s.pid)
    }

    #[cfg(any(windows, test))]
    fn primary_session(&self) -> Option<&SessionInfo> {
        self.sessions.values().max_by(|a, b| {
            a.state
                .priority()
                .cmp(&b.state.priority())
                .then_with(|| a.updated_epoch_secs.cmp(&b.updated_epoch_secs))
        })
    }

    pub fn snapshot(&self) -> HudSnapshot {
        let mut sessions: Vec<SessionInfo> = self.sessions.values().cloned().collect();
        sessions.sort_by(|a, b| {
            b.state
                .priority()
                .cmp(&a.state.priority())
                .then_with(|| b.updated_epoch_secs.cmp(&a.updated_epoch_secs))
        });

        let primary = sessions.first();
        let primary_state = primary.map(|s| s.state).unwrap_or(AgentState::Idle);
        let headline = match primary {
            None => "hudpill · idle · 0 agents".to_string(),
            Some(s) => {
                let mut parts = vec![s.state.badge_label().to_string(), s.agent.clone()];
                if let Some(repo) = &s.repo {
                    parts.push(repo.clone());
                }
                if let Some(msg) = &s.msg {
                    parts.push(msg.clone());
                } else if let Some(tool) = &s.tool {
                    parts.push(tool.clone());
                }
                if self.daily_cost_usd > 0.0 {
                    parts.push(format!("${:.2}", self.daily_cost_usd));
                }
                parts.join(" · ")
            }
        };

        let active_count = sessions
            .iter()
            .filter(|s| !matches!(s.state, AgentState::Idle))
            .count();

        HudSnapshot {
            primary_state,
            headline,
            active_count,
            total_tokens: self.daily_tokens,
            total_cost_usd: (self.daily_cost_usd * 10_000.0).round() / 10_000.0,
            sessions,
        }
    }
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::parse_claude_hook_json;

    #[test]
    fn needs_approval_overrides_thinking_and_aggregates_cost() {
        let mut hud = HudState::default();
        hud.apply_event(AgentEvent {
            agent: "claude".into(),
            session: "s1".into(),
            state: AgentState::Thinking,
            repo: Some("mcpdiet".into()),
            tool: Some("Edit".into()),
            msg: Some("Refactoring parser".into()),
            tokens_in: 10_000,
            tokens_out: 2_000,
            cost_usd: 0.06,
            pid: Some(1111),
        });
        hud.apply_event(AgentEvent {
            agent: "codex".into(),
            session: "s2".into(),
            state: AgentState::NeedsApproval,
            repo: Some("hudpill".into()),
            tool: Some("Bash".into()),
            msg: Some("Run migration?".into()),
            tokens_in: 4_000,
            tokens_out: 500,
            cost_usd: 0.02,
            pid: Some(2222),
        });

        let snap = hud.snapshot();
        assert_eq!(snap.primary_state, AgentState::NeedsApproval);
        assert_eq!(snap.active_count, 2);
        assert_eq!(snap.total_tokens, 16_500);
        assert!((snap.total_cost_usd - 0.08).abs() < 1e-6);
        assert!(snap.headline.contains("APPROVE"));
        assert!(snap.headline.contains("codex"));
        assert_eq!(hud.primary_pid(), Some(2222));
    }

    #[test]
    fn parses_claude_hook_notification_and_stop() {
        let ev = parse_claude_hook_json(
            r#"{"hook_event_name":"Notification","session_id":"abc","cwd":"/work/hudpill","message":"Waiting for permission to run Bash"}"#,
        )
        .unwrap();
        assert_eq!(ev.state, AgentState::NeedsApproval);
        assert_eq!(ev.repo.as_deref(), Some("hudpill"));

        let stop = parse_claude_hook_json(
            r#"{"hook_event_name":"Stop","session_id":"abc","cwd":"/work/hudpill"}"#,
        )
        .unwrap();
        assert_eq!(stop.state, AgentState::Done);
    }
}
