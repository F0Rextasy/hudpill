use std::io::{self, Write};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use anyhow::Result;

use crate::protocol::AgentState;
use crate::state::HudState;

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

/// Cross-platform live ANSI terminal HUD bar (macOS, Linux, and Windows `--tui`).
pub fn run_tui(bound_addr: &str, state: Arc<Mutex<HudState>>) -> Result<()> {
    enable_windows_vt();
    let mut stdout = io::stdout();
    let mut tick: usize = 0;

    loop {
        let snap = {
            let guard = state.lock().expect("hudpill state lock poisoned");
            guard.snapshot()
        };

        let (dot_color, badge_color) = match snap.primary_state {
            AgentState::NeedsApproval => {
                if tick.is_multiple_of(2) {
                    ("\x1b[1;33m●\x1b[0m", "\x1b[1;43;30m")
                } else {
                    ("\x1b[1;31m●\x1b[0m", "\x1b[1;41;97m")
                }
            }
            AgentState::Error => ("\x1b[1;31m●\x1b[0m", "\x1b[1;41;97m"),
            AgentState::Thinking => ("\x1b[1;36m●\x1b[0m", "\x1b[1;46;30m"),
            AgentState::Done => ("\x1b[1;32m●\x1b[0m", "\x1b[1;42;30m"),
            AgentState::Idle => ("\x1b[90m●\x1b[0m", "\x1b[100;97m"),
        };

        // Clear screen & draw compact Dynamic Island capsule + active sessions table
        write!(stdout, "\x1b[2J\x1b[H")?;
        writeln!(
            stdout,
            "  ╭──────────────────────────────────────────────────────────────────────╮"
        )?;
        writeln!(
            stdout,
            "  │ {} {} {:<7} \x1b[0m {:<56} │",
            dot_color,
            badge_color,
            snap.primary_state.badge_label(),
            truncate(&snap.headline, 56)
        )?;
        writeln!(
            stdout,
            "  ╰──────────────────────────────────────────────────────────────────────╯"
        )?;
        writeln!(
            stdout,
            "  IPC: {}  ·  Active: {}  ·  Tokens: {}  ·  Est. Cost: ${:.2}\n",
            bound_addr, snap.active_count, snap.total_tokens, snap.total_cost_usd
        )?;

        if snap.sessions.is_empty() {
            writeln!(
                stdout,
                "  Waiting for events... try:\n    hudpill emit --agent claude --state needs_approval --repo my-app --msg \"Allow Bash?\""
            )?;
        } else {
            writeln!(
                stdout,
                "  {:<10} {:<12} {:<16} {:<26} {:>9}",
                "STATE", "AGENT", "REPO", "STATUS", "COST"
            )?;
            writeln!(
                stdout,
                "  ----------------------------------------------------------------------------"
            )?;
            for s in &snap.sessions {
                let msg = s.msg.as_deref().or(s.tool.as_deref()).unwrap_or("-");
                writeln!(
                    stdout,
                    "  {:<10} {:<12} {:<16} {:<26} {:>8}",
                    s.state.badge_label(),
                    truncate(&s.agent, 12),
                    truncate(s.repo.as_deref().unwrap_or("-"), 16),
                    truncate(msg, 26),
                    format!("${:.2}", s.cost_usd)
                )?;
            }
        }
        writeln!(stdout, "\n  Press Ctrl+C to exit.")?;
        stdout.flush()?;

        tick = tick.wrapping_add(1);
        thread::sleep(Duration::from_millis(250));
    }
}

fn truncate(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}
