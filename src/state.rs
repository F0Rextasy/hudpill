use std::collections::BTreeMap;
use std::sync::{mpsc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::protocol::{
    sanitize_text, AgentEvent, AgentState, ApprovalDecision, HudSnapshot, SessionInfo,
    MAX_FIELD_BYTES,
};

pub const MAX_SESSIONS: usize = 64;
pub const DONE_TTL_SECS: u64 = 300;
const SECS_PER_DAY: u64 = 86_400;

/// Lock `HudState`, recovering cleanly even if a previous holder panicked.
pub fn lock_state(mutex: &Mutex<HudState>) -> MutexGuard<'_, HudState> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[derive(Debug)]
pub struct HudState {
    sessions: BTreeMap<String, SessionInfo>,
    pending_approvals: BTreeMap<String, Vec<mpsc::Sender<ApprovalDecision>>>,
    daily_tokens: u64,
    daily_cost_usd: f64,
    day_index: u64,
    seq: u64,
}

impl Default for HudState {
    fn default() -> Self {
        Self {
            sessions: BTreeMap::new(),
            pending_approvals: BTreeMap::new(),
            daily_tokens: 0,
            daily_cost_usd: 0.0,
            day_index: now_epoch_secs() / SECS_PER_DAY,
            seq: 0,
        }
    }
}

/// Result of resolving a pending approval or NeedsApproval session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalResolution {
    pub resolved: bool,
    pub waiters_notified: usize,
}

impl HudState {
    /// Apply an agent event and return `Some(state)` if the session newly entered
    /// an alert state (`NeedsApproval` or `Error`) for chime/notification triggers.
    pub fn apply_event(&mut self, event: AgentEvent) -> Option<AgentState> {
        self.apply_event_at(event, now_epoch_secs())
    }

    pub(crate) fn apply_event_at(&mut self, event: AgentEvent, now: u64) -> Option<AgentState> {
        self.rollover_day_if_needed(now);
        self.evict_expired_done_at(now);

        let agent = {
            let s = sanitize_text(&event.agent, MAX_FIELD_BYTES);
            if s.is_empty() {
                "agent".to_string()
            } else {
                s
            }
        };
        let session = {
            let s = sanitize_text(&event.session, MAX_FIELD_BYTES);
            if s.is_empty() {
                "default".to_string()
            } else {
                s
            }
        };
        let repo = event
            .repo
            .as_deref()
            .map(|r| sanitize_text(r, MAX_FIELD_BYTES))
            .filter(|r| !r.is_empty());
        let tool = event
            .tool
            .as_deref()
            .map(|t| sanitize_text(t, MAX_FIELD_BYTES))
            .filter(|t| !t.is_empty());
        let msg = event
            .msg
            .as_deref()
            .map(|m| sanitize_text(m, MAX_FIELD_BYTES))
            .filter(|m| !m.is_empty());

        // Enforce maximum session cap before inserting a new session
        if !self.sessions.contains_key(&session) && self.sessions.len() >= MAX_SESSIONS {
            if let Some(evict_key) = self
                .sessions
                .iter()
                .min_by(|(_, a), (_, b)| {
                    a.state
                        .priority()
                        .cmp(&b.state.priority())
                        .then_with(|| a.updated_seq.cmp(&b.updated_seq))
                })
                .map(|(k, _)| k.clone())
            {
                self.sessions.remove(&evict_key);
                self.pending_approvals.remove(&evict_key);
            }
        }

        self.seq = self.seq.saturating_add(1);
        let seq = self.seq;

        let prev_state = self.sessions.get(&session).map(|s| s.state);
        let is_existing = prev_state.is_some();
        let entry = self
            .sessions
            .entry(session.clone())
            .or_insert_with(|| SessionInfo {
                agent: agent.clone(),
                session: session.clone(),
                state: event.state,
                repo: repo.clone(),
                tool: tool.clone(),
                msg: msg.clone(),
                tokens_in: 0,
                tokens_out: 0,
                cost_usd: 0.0,
                pid: event.pid,
                updated_epoch_secs: now,
                updated_seq: seq,
                pending_approval: false,
            });

        let state_changed = is_existing && entry.state != event.state;
        entry.agent = agent;
        entry.state = event.state;

        if repo.is_some() {
            entry.repo = repo;
        }
        if state_changed {
            // Clear stale msg/tool on state transition so old prompts never linger
            entry.tool = tool;
            entry.msg = msg;
        } else {
            if tool.is_some() {
                entry.tool = tool;
            }
            if msg.is_some() {
                entry.msg = msg;
            }
        }
        if event.pid.is_some() {
            entry.pid = event.pid;
        }
        if event.state != AgentState::NeedsApproval {
            self.pending_approvals.remove(&session);
        }
        entry.pending_approval = self
            .pending_approvals
            .get(&session)
            .is_some_and(|w| !w.is_empty());

        let (delta_in, delta_out, delta_cost) = if event.cumulative_usage {
            let d_in = event.tokens_in.saturating_sub(entry.tokens_in);
            let d_out = event.tokens_out.saturating_sub(entry.tokens_out);
            let d_cost = if event.cost_usd.is_finite() && event.cost_usd > entry.cost_usd {
                event.cost_usd - entry.cost_usd
            } else {
                0.0
            };
            (d_in, d_out, d_cost)
        } else {
            let d_cost = if event.cost_usd.is_finite() && event.cost_usd > 0.0 {
                event.cost_usd
            } else {
                0.0
            };
            (event.tokens_in, event.tokens_out, d_cost)
        };

        entry.tokens_in = entry.tokens_in.saturating_add(delta_in);
        entry.tokens_out = entry.tokens_out.saturating_add(delta_out);
        if delta_cost > 0.0 {
            entry.cost_usd += delta_cost;
        }
        entry.updated_epoch_secs = now;
        entry.updated_seq = seq;

        self.daily_tokens = self
            .daily_tokens
            .saturating_add(delta_in)
            .saturating_add(delta_out);
        if delta_cost > 0.0 {
            self.daily_cost_usd += delta_cost;
        }

        let newly_alerted = matches!(event.state, AgentState::NeedsApproval | AgentState::Error)
            && prev_state != Some(event.state);
        if newly_alerted {
            Some(event.state)
        } else {
            None
        }
    }

    /// Register a blocking approval request for `event`. Forces `NeedsApproval` state
    /// and returns the sanitized session key, an `mpsc::Receiver` awaiting the user's
    /// decision, and whether this newly triggered an alert state.
    pub fn register_approval(
        &mut self,
        mut event: AgentEvent,
    ) -> (String, mpsc::Receiver<ApprovalDecision>, Option<AgentState>) {
        event.state = AgentState::NeedsApproval;
        let session_key = {
            let s = sanitize_text(&event.session, MAX_FIELD_BYTES);
            if s.is_empty() {
                "default".to_string()
            } else {
                s
            }
        };
        let alerted = self.apply_event(event);
        let (tx, rx) = mpsc::channel();
        self.pending_approvals
            .entry(session_key.clone())
            .or_default()
            .push(tx);
        if let Some(info) = self.sessions.get_mut(&session_key) {
            info.pending_approval = true;
        }
        self.seq = self.seq.saturating_add(1);
        (session_key, rx, alerted)
    }

    /// Resolve a pending approval (or a non-blocking `NeedsApproval` session) with `allow` or `deny`.
    pub fn resolve_approval(
        &mut self,
        session: &str,
        allow: bool,
        reason: Option<String>,
    ) -> ApprovalResolution {
        let session_key = sanitize_text(session, MAX_FIELD_BYTES);
        let clean_reason = reason
            .as_deref()
            .map(|r| sanitize_text(r, MAX_FIELD_BYTES))
            .filter(|r| !r.is_empty());

        let decision = ApprovalDecision {
            allow,
            reason: clean_reason.clone(),
        };

        let mut waiters_notified = 0usize;
        if let Some(waiters) = self.pending_approvals.remove(&session_key) {
            for tx in waiters {
                if tx.send(decision.clone()).is_ok() {
                    waiters_notified += 1;
                }
            }
        }

        let session_updated = if let Some(entry) = self.sessions.get_mut(&session_key) {
            let was_approval = entry.state == AgentState::NeedsApproval || entry.pending_approval;
            entry.pending_approval = false;
            if was_approval || waiters_notified > 0 {
                self.seq = self.seq.saturating_add(1);
                entry.updated_seq = self.seq;
                entry.updated_epoch_secs = now_epoch_secs();
                if allow {
                    entry.state = AgentState::Thinking;
                    entry.msg = Some(
                        clean_reason
                            .map(|r| format!("Approved: {}", r))
                            .unwrap_or_else(|| "Approved".to_string()),
                    );
                } else {
                    entry.state = AgentState::Done;
                    entry.msg = Some(
                        clean_reason
                            .map(|r| format!("Denied: {}", r))
                            .unwrap_or_else(|| "Denied".to_string()),
                    );
                }
                true
            } else {
                false
            }
        } else {
            false
        };

        ApprovalResolution {
            resolved: waiters_notified > 0 || session_updated,
            waiters_notified,
        }
    }

    /// Clean up pending approval bookkeeping after a blocking request times out.
    pub fn expire_approval(&mut self, session: &str) {
        let session_key = sanitize_text(session, MAX_FIELD_BYTES);
        self.pending_approvals.remove(&session_key);
        if let Some(entry) = self.sessions.get_mut(&session_key) {
            entry.pending_approval = false;
            if entry.state == AgentState::NeedsApproval {
                entry.state = AgentState::Thinking;
                entry.msg = Some("Approval timed out (failed open)".to_string());
                self.seq = self.seq.saturating_add(1);
                entry.updated_seq = self.seq;
                entry.updated_epoch_secs = now_epoch_secs();
            }
        }
    }

    pub fn evict_expired_done(&mut self) -> usize {
        let now = now_epoch_secs();
        self.rollover_day_if_needed(now);
        self.evict_expired_done_at(now)
    }

    pub(crate) fn evict_expired_done_at(&mut self, now: u64) -> usize {
        let before = self.sessions.len();
        self.sessions.retain(|_, s| {
            !(s.state == AgentState::Done
                && now.saturating_sub(s.updated_epoch_secs) >= DONE_TTL_SECS)
        });
        let removed = before - self.sessions.len();
        if removed > 0 {
            self.seq = self.seq.saturating_add(1);
        }
        removed
    }

    fn rollover_day_if_needed(&mut self, now: u64) {
        let today = now / SECS_PER_DAY;
        if today != self.day_index {
            self.day_index = today;
            self.daily_tokens = 0;
            self.daily_cost_usd = 0.0;
        }
    }

    pub fn clear(&mut self, session: Option<&str>) -> usize {
        let removed = if let Some(id) = session {
            self.pending_approvals.remove(id);
            usize::from(self.sessions.remove(id).is_some())
        } else {
            let before = self.sessions.len();
            self.sessions
                .retain(|_, s| !matches!(s.state, AgentState::Done | AgentState::Idle));
            let active_keys: std::collections::HashSet<&String> = self.sessions.keys().collect();
            self.pending_approvals
                .retain(|k, _| active_keys.contains(k));
            before - self.sessions.len()
        };
        if removed > 0 {
            self.seq = self.seq.saturating_add(1);
        }
        removed
    }

    pub fn session_pid(&self, session: &str) -> Option<u32> {
        self.sessions.get(session).and_then(|s| s.pid)
    }

    #[cfg(any(windows, test))]
    pub fn primary_pid(&self) -> Option<u32> {
        self.primary_session().and_then(|s| s.pid)
    }

    #[cfg(any(windows, test))]
    pub(crate) fn primary_session(&self) -> Option<&SessionInfo> {
        self.sessions.values().max_by(|a, b| {
            a.state
                .priority()
                .cmp(&b.state.priority())
                .then_with(|| a.updated_seq.cmp(&b.updated_seq))
        })
    }

    #[cfg(test)]
    pub fn seq(&self) -> u64 {
        self.seq
    }

    pub fn snapshot(&self) -> HudSnapshot {
        let mut sessions: Vec<SessionInfo> = self.sessions.values().cloned().collect();
        sessions.sort_by(|a, b| {
            b.state
                .priority()
                .cmp(&a.state.priority())
                .then_with(|| b.updated_seq.cmp(&a.updated_seq))
        });

        let primary = sessions.first();
        let primary_state = primary.map(|s| s.state).unwrap_or(AgentState::Idle);
        let (headline, summary) = match primary {
            None => (
                "hudpill · idle · 0 agents".to_string(),
                "hudpill · 0 agents".to_string(),
            ),
            Some(s) => {
                let mut body = vec![s.agent.clone()];
                if let Some(repo) = &s.repo {
                    body.push(repo.clone());
                }
                if let Some(msg) = &s.msg {
                    body.push(msg.clone());
                } else if let Some(tool) = &s.tool {
                    body.push(tool.clone());
                }
                if self.daily_cost_usd > 0.0 {
                    body.push(format!("${:.2}", self.daily_cost_usd));
                }
                let summary_str = body.join(" · ");
                let headline_str = format!("{} · {}", s.state.badge_label(), summary_str);
                (headline_str, summary_str)
            }
        };

        let active_count = sessions
            .iter()
            .filter(|s| !matches!(s.state, AgentState::Idle | AgentState::Done))
            .count();

        HudSnapshot {
            primary_state,
            headline,
            summary,
            active_count,
            total_tokens: self.daily_tokens,
            total_cost_usd: (self.daily_cost_usd * 10_000.0).round() / 10_000.0,
            seq: self.seq,
            sessions,
        }
    }
}

pub(crate) fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(session: &str, state: AgentState) -> AgentEvent {
        AgentEvent {
            agent: "claude".into(),
            session: session.into(),
            state,
            repo: Some("hudpill".into()),
            tool: None,
            msg: None,
            tokens_in: 0,
            tokens_out: 0,
            cost_usd: 0.0,
            pid: None,
            cumulative_usage: false,
        }
    }

    #[test]
    fn needs_approval_overrides_thinking_and_aggregates_cost() {
        let mut hud = HudState::default();
        let mut e1 = ev("s1", AgentState::Thinking);
        e1.repo = Some("mcpdiet".into());
        e1.tool = Some("Edit".into());
        e1.msg = Some("Refactoring parser".into());
        e1.tokens_in = 10_000;
        e1.tokens_out = 2_000;
        e1.cost_usd = 0.06;
        e1.pid = Some(1111);
        hud.apply_event_at(e1, 1_700_000_000);

        let mut e2 = ev("s2", AgentState::NeedsApproval);
        e2.agent = "codex".into();
        e2.tool = Some("Bash".into());
        e2.msg = Some("Run migration?".into());
        e2.tokens_in = 4_000;
        e2.tokens_out = 500;
        e2.cost_usd = 0.02;
        e2.pid = Some(2222);
        hud.apply_event_at(e2, 1_700_000_001);

        let snap = hud.snapshot();
        assert_eq!(snap.primary_state, AgentState::NeedsApproval);
        assert_eq!(snap.active_count, 2);
        assert_eq!(snap.total_tokens, 16_500);
        assert!((snap.total_cost_usd - 0.08).abs() < 1e-6);
        assert!(snap.headline.contains("APPROVE"));
        assert!(snap.headline.contains("codex"));
        assert!(!snap.summary.starts_with("APPROVE"));
        assert_eq!(hud.primary_pid(), Some(2222));
    }

    #[test]
    fn active_count_excludes_done_and_idle() {
        let mut hud = HudState::default();
        hud.apply_event_at(ev("s1", AgentState::Thinking), 1_700_000_000);
        hud.apply_event_at(ev("s2", AgentState::Done), 1_700_000_000);
        hud.apply_event_at(ev("s3", AgentState::Idle), 1_700_000_000);
        hud.apply_event_at(ev("s4", AgentState::Error), 1_700_000_000);

        let snap = hud.snapshot();
        assert_eq!(snap.sessions.len(), 4);
        assert_eq!(snap.active_count, 2);
    }

    #[test]
    fn monotonic_seq_ensures_snapshot_and_primary_session_always_agree() {
        let mut hud = HudState::default();
        let mut a = ev("alpha", AgentState::Thinking);
        a.pid = Some(1001);
        let mut b = ev("beta", AgentState::Thinking);
        b.pid = Some(2002);

        // Same timestamp, same priority: `beta` arrives second so its seq is higher
        hud.apply_event_at(a, 1_700_000_000);
        hud.apply_event_at(b, 1_700_000_000);

        let snap = hud.snapshot();
        let primary_from_snap = snap.sessions.first().unwrap();
        let primary_from_fn = hud.primary_session().unwrap();
        assert_eq!(primary_from_snap.session, "beta");
        assert_eq!(primary_from_fn.session, primary_from_snap.session);
        assert_eq!(hud.primary_pid(), Some(2002));
        assert_eq!(snap.seq, hud.seq());
    }

    #[test]
    fn state_transition_clears_stale_msg_and_tool() {
        let mut hud = HudState::default();
        let mut e1 = ev("s1", AgentState::NeedsApproval);
        e1.tool = Some("Bash".into());
        e1.msg = Some("Approve rm?".into());
        let alert1 = hud.apply_event_at(e1, 1_700_000_000);
        assert_eq!(alert1, Some(AgentState::NeedsApproval));

        // Repeated same alert state should not re-trigger alert chime
        let alert_repeat = hud.apply_event_at(ev("s1", AgentState::NeedsApproval), 1_700_000_001);
        assert_eq!(alert_repeat, None);

        let alert2 = hud.apply_event_at(ev("s1", AgentState::Done), 1_700_000_002);
        assert_eq!(alert2, None);

        let snap = hud.snapshot();
        assert_eq!(snap.sessions[0].state, AgentState::Done);
        assert_eq!(snap.sessions[0].tool, None);
        assert_eq!(snap.sessions[0].msg, None);
    }

    #[test]
    fn register_and_resolve_approval_allow_and_deny_notify_waiters() {
        let mut hud = HudState::default();
        let (key, rx, alerted) = hud.register_approval(ev("perm-1", AgentState::Thinking));
        assert_eq!(key, "perm-1");
        assert_eq!(alerted, Some(AgentState::NeedsApproval));
        assert!(hud.snapshot().sessions[0].pending_approval);

        let res = hud.resolve_approval("perm-1", true, Some("ok to run".into()));
        assert!(res.resolved);
        assert_eq!(res.waiters_notified, 1);
        let dec = rx.try_recv().unwrap();
        assert!(dec.allow);
        assert_eq!(dec.reason.as_deref(), Some("ok to run"));
        assert_eq!(hud.snapshot().sessions[0].state, AgentState::Thinking);
        assert!(!hud.snapshot().sessions[0].pending_approval);

        let (_, rx2, _) = hud.register_approval(ev("perm-2", AgentState::NeedsApproval));
        let res2 = hud.resolve_approval("perm-2", false, Some("too risky".into()));
        assert!(res2.resolved);
        assert_eq!(res2.waiters_notified, 1);
        let dec2 = rx2.try_recv().unwrap();
        assert!(!dec2.allow);
        assert_eq!(dec2.reason.as_deref(), Some("too risky"));
        let denied_session = hud
            .snapshot()
            .sessions
            .into_iter()
            .find(|s| s.session == "perm-2")
            .unwrap();
        assert_eq!(denied_session.state, AgentState::Done);
        assert!(!denied_session.pending_approval);
    }

    #[test]
    fn expire_approval_clears_pending_flag_and_leaves_needs_approval() {
        let mut hud = HudState::default();
        let (_key, _rx, _) = hud.register_approval(ev("exp-1", AgentState::NeedsApproval));
        assert_eq!(hud.snapshot().primary_state, AgentState::NeedsApproval);
        hud.expire_approval("exp-1");
        let snap = hud.snapshot();
        assert_eq!(snap.primary_state, AgentState::Thinking);
        assert!(!snap.sessions[0].pending_approval);
    }

    #[test]
    fn sanitizes_ansi_osc_c0_c1_and_caps_string_length_to_512_bytes() {
        let mut hud = HudState::default();
        let mut e = ev("s1", AgentState::Thinking);
        e.msg = Some("\x1b]52;c;cHduZWQ=\x07\x1b[31mhello\x1b[0m\u{009B}2J world\x00!".into());
        e.repo = Some("a".repeat(900));
        hud.apply_event_at(e, 1_700_000_000);

        let snap = hud.snapshot();
        let s = &snap.sessions[0];
        assert_eq!(s.msg.as_deref(), Some("hello2J world!"));
        assert_eq!(s.repo.as_deref().unwrap().len(), MAX_FIELD_BYTES);
    }

    #[test]
    fn enforces_max_64_sessions_cap() {
        let mut hud = HudState::default();
        for i in 0..80 {
            hud.apply_event_at(
                ev(&format!("s{}", i), AgentState::Thinking),
                1_700_000_000 + i,
            );
        }
        let snap = hud.snapshot();
        assert_eq!(snap.sessions.len(), MAX_SESSIONS);
        assert!(snap.sessions.iter().any(|s| s.session == "s79"));
    }

    #[test]
    fn evicts_expired_done_sessions_after_ttl() {
        let mut hud = HudState::default();
        hud.apply_event_at(ev("done-old", AgentState::Done), 1_700_000_000);
        hud.apply_event_at(ev("active-1", AgentState::Thinking), 1_700_000_000);

        // Before TTL: still present
        assert_eq!(
            hud.evict_expired_done_at(1_700_000_000 + DONE_TTL_SECS - 1),
            0
        );
        assert_eq!(hud.snapshot().sessions.len(), 2);

        // At TTL: Done evicted, Thinking retained
        assert_eq!(hud.evict_expired_done_at(1_700_000_000 + DONE_TTL_SECS), 1);
        let snap = hud.snapshot();
        assert_eq!(snap.sessions.len(), 1);
        assert_eq!(snap.sessions[0].session, "active-1");
    }

    #[test]
    fn resets_daily_counters_on_utc_day_rollover() {
        let mut hud = HudState::default();
        let day1 = 1_700_000_000;
        let mut e1 = ev("s1", AgentState::Thinking);
        e1.tokens_in = 5_000;
        e1.cost_usd = 0.25;
        hud.apply_event_at(e1, day1);
        assert_eq!(hud.snapshot().total_tokens, 5_000);

        let day2 = day1 + SECS_PER_DAY;
        let mut e2 = ev("s1", AgentState::Thinking);
        e2.tokens_in = 1_000;
        e2.cost_usd = 0.05;
        hud.apply_event_at(e2, day2);

        let snap = hud.snapshot();
        assert_eq!(snap.total_tokens, 1_000);
        assert!((snap.total_cost_usd - 0.05).abs() < 1e-6);
    }

    #[test]
    fn cumulative_usage_does_not_double_count_tokens_or_cost() {
        let mut hud = HudState::default();
        let mut e1 = ev("s1", AgentState::Thinking);
        e1.tokens_in = 1_000;
        e1.tokens_out = 200;
        e1.cost_usd = 0.01;
        e1.cumulative_usage = true;
        hud.apply_event_at(e1.clone(), 1_700_000_000);
        // Re-sending identical cumulative transcript totals adds 0
        hud.apply_event_at(e1, 1_700_000_001);

        let mut e2 = ev("s1", AgentState::Done);
        e2.tokens_in = 2_500;
        e2.tokens_out = 500;
        e2.cost_usd = 0.03;
        e2.cumulative_usage = true;
        hud.apply_event_at(e2, 1_700_000_002);

        let snap = hud.snapshot();
        assert_eq!(snap.total_tokens, 3_000);
        assert!((snap.total_cost_usd - 0.03).abs() < 1e-6);
    }

    #[test]
    fn recovers_cleanly_from_poisoned_mutex() {
        let state = std::sync::Arc::new(Mutex::new(HudState::default()));
        let cloned = std::sync::Arc::clone(&state);
        let _ = std::thread::spawn(move || {
            let mut g = cloned.lock().unwrap();
            g.apply_event_at(ev("s1", AgentState::Thinking), 1_700_000_000);
            panic!("intentional poison");
        })
        .join();

        let guard = lock_state(&state);
        assert_eq!(guard.snapshot().active_count, 1);
    }
}
