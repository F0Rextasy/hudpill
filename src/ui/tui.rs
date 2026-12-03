use std::fmt::Write as FmtWrite;
use std::io::{self, Write};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use anyhow::Result;

use crate::protocol::{AgentState, HudSnapshot};
use crate::state::{lock_state, HudState};

#[cfg(windows)]
fn enable_windows_vt() {
    use windows_sys::Win32::System::Console::{
        GetConsoleMode, GetStdHandle, SetConsoleMode, SetConsoleOutputCP,
        ENABLE_VIRTUAL_TERMINAL_PROCESSING, STD_OUTPUT_HANDLE,
    };

    unsafe {
        let _ = SetConsoleOutputCP(65001);
        let handle = GetStdHandle(STD_OUTPUT_HANDLE);
        if !handle.is_null() {
            let mut mode: u32 = 0;
            if GetConsoleMode(handle, &mut mode) != 0 {
                let _ = SetConsoleMode(handle, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING);
            }
        }
    }
}

#[cfg(not(windows))]
fn enable_windows_vt() {}

/// RAII guard that enters alternate screen + hides cursor, and restores both on exit.
struct TermGuard;

impl TermGuard {
    fn enter() -> io::Result<Self> {
        let mut stdout = io::stdout();
        write!(stdout, "\x1b[?1049h\x1b[?25l\x1b[2J\x1b[H")?;
        stdout.flush()?;
        Ok(Self)
    }
}

impl Drop for TermGuard {
    fn drop(&mut self) {
        let mut stdout = io::stdout();
        let _ = write!(stdout, "\x1b[?25h\x1b[?1049l");
        let _ = stdout.flush();
    }
}

/// Cross-platform live ANSI terminal HUD bar (macOS, Linux, and Windows `--tui`).
/// Uses alternate screen, cursor hide/restore, and dirty-flag redraws (zero flicker).
pub fn run_tui(bound_addr: &str, state: Arc<Mutex<HudState>>) -> Result<()> {
    enable_windows_vt();
    let _guard = TermGuard::enter()?;
    let mut stdout = io::stdout();

    let mut last_seq: Option<u64> = None;
    let mut last_pulse_alt: Option<bool> = None;
    let mut tick: usize = 0;

    loop {
        let snap = {
            let mut guard = lock_state(&state);
            guard.evict_expired_done();
            guard.snapshot()
        };

        let pulse_alt = snap.primary_state == AgentState::NeedsApproval && (tick / 2) % 2 == 1;
        let dirty = last_seq != Some(snap.seq) || last_pulse_alt != Some(pulse_alt);

        if dirty {
            let frame = render_frame(bound_addr, &snap, pulse_alt);
            write!(stdout, "\x1b[H{}\x1b[J", frame)?;
            stdout.flush()?;
            last_seq = Some(snap.seq);
            last_pulse_alt = Some(pulse_alt);
        }

        tick = tick.wrapping_add(1);
        thread::sleep(Duration::from_millis(180));
    }
}

/// Pure renderer for a single TUI frame (unit-tested for alignment, contrast, and badge parity).
pub(crate) fn render_frame(bound_addr: &str, snap: &HudSnapshot, pulse_alt: bool) -> String {
    let (dot_color, badge_color) = match snap.primary_state {
        AgentState::NeedsApproval => {
            if !pulse_alt {
                // High-contrast bright amber background with bold black text
                ("\x1b[1;93m●\x1b[0m", "\x1b[1;103;30m")
            } else {
                // High-contrast crimson background with bold bright white text
                ("\x1b[1;91m●\x1b[0m", "\x1b[1;41;97m")
            }
        }
        AgentState::Error => ("\x1b[1;91m●\x1b[0m", "\x1b[1;41;97m"),
        AgentState::Thinking => ("\x1b[1;96m●\x1b[0m", "\x1b[1;46;30m"),
        AgentState::Done => ("\x1b[1;92m●\x1b[0m", "\x1b[1;42;30m"),
        AgentState::Idle => ("\x1b[90m●\x1b[0m", "\x1b[100;97m"),
    };

    let mut out = String::with_capacity(1024);
    let _ = writeln!(
        out,
        "  ╭──────────────────────────────────────────────────────────────────────╮\x1b[K"
    );
    // Use `snap.summary` (no leading badge) so the capsule never duplicates `APPROVE`
    let body = if snap.summary.is_empty() {
        &snap.headline
    } else {
        &snap.summary
    };
    let _ = writeln!(
        out,
        "  │ {} {} {:<7} \x1b[0m {:<56} │\x1b[K",
        dot_color,
        badge_color,
        snap.primary_state.badge_label(),
        truncate_unicode(body, 56)
    );
    let _ = writeln!(
        out,
        "  ╰──────────────────────────────────────────────────────────────────────╯\x1b[K"
    );
    let _ = writeln!(
        out,
        "  IPC: {}  ·  Active: {}  ·  Tokens: {}  ·  Est. Cost: ${:.2}\x1b[K\n\x1b[K",
        bound_addr, snap.active_count, snap.total_tokens, snap.total_cost_usd
    );

    if snap.sessions.is_empty() {
        let _ = writeln!(
            out,
            "  Waiting for events... try:\x1b[K\n    hudpill emit --agent claude --state needs-approval --repo my-app --msg \"Allow Bash?\"\x1b[K"
        );
    } else {
        let _ = writeln!(
            out,
            "  {:<10} {:<12} {:<16} {:<26} {:>9}\x1b[K",
            "STATE", "AGENT", "REPO", "STATUS", "COST"
        );
        let _ = writeln!(
            out,
            "  -----------------------------------------------------------------------------\x1b[K"
        );
        for s in &snap.sessions {
            let msg = s.msg.as_deref().or(s.tool.as_deref()).unwrap_or("-");
            let _ = writeln!(
                out,
                "  {:<10} {:<12} {:<16} {:<26} {:>9}\x1b[K",
                s.state.badge_label(),
                truncate_unicode(&s.agent, 12),
                truncate_unicode(s.repo.as_deref().unwrap_or("-"), 16),
                truncate_unicode(msg, 26),
                format!("${:.2}", s.cost_usd)
            );
        }
    }
    let _ = writeln!(out, "\x1b[K\n  Press Ctrl+C to exit.\x1b[K");
    out
}

/// Unicode-safe character truncation with ellipsis.
pub(crate) fn truncate_unicode(s: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let count = s.chars().count();
    if count <= max_chars {
        s.to_string()
    } else if max_chars == 1 {
        "…".to_string()
    } else {
        let mut out: String = s.chars().take(max_chars - 1).collect();
        out.push('…');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::AgentEvent;

    #[test]
    fn tui_does_not_duplicate_approve_badge() {
        let mut hud = HudState::default();
        hud.apply_event(AgentEvent {
            agent: "codex".into(),
            session: "s1".into(),
            state: AgentState::NeedsApproval,
            repo: Some("hudpill".into()),
            tool: Some("Bash".into()),
            msg: Some("Run migration?".into()),
            tokens_in: 1000,
            tokens_out: 200,
            cost_usd: 0.04,
            pid: None,
            cumulative_usage: false,
        });
        let snap = hud.snapshot();
        let frame = render_frame("127.0.0.1:47821", &snap, false);
        let capsule_line = frame.lines().nth(1).unwrap();
        assert_eq!(capsule_line.matches("APPROVE").count(), 1);
        assert!(capsule_line.contains("codex"));
    }

    #[test]
    fn tui_empty_hint_uses_valid_needs_approval_flag() {
        let snap = HudState::default().snapshot();
        let frame = render_frame("127.0.0.1:47821", &snap, false);
        assert!(frame.contains("--state needs-approval"));
        assert!(!frame.contains("--state needs_approval"));
    }

    #[test]
    fn tui_aligns_cost_column_and_truncates_unicode_safely() {
        assert_eq!(truncate_unicode("ğüşiöç🚀✨", 5), "ğüşi…");
        assert_eq!(truncate_unicode("short", 10), "short");

        let mut hud = HudState::default();
        hud.apply_event(AgentEvent {
            agent: "claude".into(),
            session: "s1".into(),
            state: AgentState::Thinking,
            repo: Some("hudpill".into()),
            tool: None,
            msg: Some("Compiling".into()),
            tokens_in: 100,
            tokens_out: 50,
            cost_usd: 1.25,
            pid: None,
            cumulative_usage: false,
        });
        let frame = render_frame("127.0.0.1:47821", &hud.snapshot(), false);
        let header = frame.lines().find(|l| l.contains("COST")).unwrap();
        let row = frame
            .lines()
            .find(|l| l.starts_with("  ACTIVE") && l.contains("Compiling"))
            .unwrap();
        // COST header and $1.25 right-edge must end at the exact same column
        let header_end = header.find("COST").unwrap() + 4;
        let row_end = row.find("$1.25").unwrap() + 5;
        assert_eq!(header_end, row_end);
    }
}
