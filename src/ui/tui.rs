use std::fmt::Write as FmtWrite;
use std::io::{self, Write};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use anyhow::Result;

use crate::actions::focus_pid;
use crate::protocol::{AgentState, HudSnapshot};
use crate::state::{lock_state, HudState};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TuiKey {
    Up,
    Down,
    Approve,
    Deny,
    ClearDone,
    Jump,
    Quit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TuiAction {
    None,
    Redraw,
    JumpPid(u32),
    Quit,
}

#[derive(Debug, Default, Clone)]
pub struct TuiState {
    pub selected: usize,
    pub status_banner: Option<String>,
}

impl TuiState {
    pub fn clamp(&mut self, session_count: usize) {
        if session_count == 0 {
            self.selected = 0;
        } else if self.selected >= session_count {
            self.selected = session_count - 1;
        }
    }

    /// Process a single interactive hotkey against `HudState` and return the resulting action.
    pub fn handle_key(&mut self, key: TuiKey, hud: &mut HudState) -> TuiAction {
        let snap = hud.snapshot();
        self.clamp(snap.sessions.len());

        match key {
            TuiKey::Quit => TuiAction::Quit,
            TuiKey::Up => {
                if self.selected > 0 {
                    self.selected -= 1;
                    TuiAction::Redraw
                } else {
                    TuiAction::None
                }
            }
            TuiKey::Down => {
                if !snap.sessions.is_empty() && self.selected + 1 < snap.sessions.len() {
                    self.selected += 1;
                    TuiAction::Redraw
                } else {
                    TuiAction::None
                }
            }
            TuiKey::Approve => {
                if let Some(target) = snap.sessions.get(self.selected) {
                    let res = hud.resolve_approval(
                        &target.session,
                        true,
                        Some("Approved via TUI".into()),
                    );
                    if res.resolved {
                        self.status_banner = Some(format!("Approved '{}'", target.session));
                    } else {
                        self.status_banner = Some(format!(
                            "Session '{}' is not awaiting approval",
                            target.session
                        ));
                    }
                    TuiAction::Redraw
                } else {
                    TuiAction::None
                }
            }
            TuiKey::Deny => {
                if let Some(target) = snap.sessions.get(self.selected) {
                    let res =
                        hud.resolve_approval(&target.session, false, Some("Denied via TUI".into()));
                    if res.resolved {
                        self.status_banner = Some(format!("Denied '{}'", target.session));
                    } else {
                        self.status_banner = Some(format!(
                            "Session '{}' is not awaiting approval",
                            target.session
                        ));
                    }
                    TuiAction::Redraw
                } else {
                    TuiAction::None
                }
            }
            TuiKey::ClearDone => {
                let removed = hud.clear(None);
                self.status_banner = Some(format!("Cleared {} finished session(s)", removed));
                let after_len = hud.snapshot().sessions.len();
                self.clamp(after_len);
                TuiAction::Redraw
            }
            TuiKey::Jump => {
                if let Some(target) = snap.sessions.get(self.selected) {
                    if let Some(pid) = target.pid {
                        self.status_banner =
                            Some(format!("Focusing '{}' (PID {})", target.session, pid));
                        return TuiAction::JumpPid(pid);
                    }
                    self.status_banner = Some(format!("No PID tracked for '{}'", target.session));
                    TuiAction::Redraw
                } else {
                    TuiAction::None
                }
            }
        }
    }
}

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

#[cfg(windows)]
fn poll_key_nonblocking() -> Option<TuiKey> {
    use windows_sys::Win32::System::Console::{
        GetNumberOfConsoleInputEvents, GetStdHandle, ReadConsoleInputW, INPUT_RECORD, KEY_EVENT,
        STD_INPUT_HANDLE,
    };
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_DOWN, VK_RETURN, VK_UP};

    unsafe {
        let handle = GetStdHandle(STD_INPUT_HANDLE);
        if handle.is_null() {
            return None;
        }
        let mut count: u32 = 0;
        if GetNumberOfConsoleInputEvents(handle, &mut count) == 0 || count == 0 {
            return None;
        }
        let mut rec: INPUT_RECORD = std::mem::zeroed();
        let mut read: u32 = 0;
        for _ in 0..count.min(16) {
            if ReadConsoleInputW(handle, &mut rec, 1, &mut read) == 0 || read == 0 {
                break;
            }
            if rec.EventType != KEY_EVENT as u16 {
                continue;
            }
            let ke = rec.Event.KeyEvent;
            if ke.bKeyDown == 0 {
                continue;
            }
            let vk = ke.wVirtualKeyCode;
            if vk == VK_UP {
                return Some(TuiKey::Up);
            }
            if vk == VK_DOWN {
                return Some(TuiKey::Down);
            }
            if vk == VK_RETURN {
                return Some(TuiKey::Jump);
            }
            let ch = ke.uChar.UnicodeChar;
            match ch as u8 {
                b'k' | b'K' => return Some(TuiKey::Up),
                b'j' | b'J' => return Some(TuiKey::Down),
                b'a' | b'A' => return Some(TuiKey::Approve),
                b'd' | b'D' => return Some(TuiKey::Deny),
                b'c' | b'C' => return Some(TuiKey::ClearDone),
                b'g' | b'G' => return Some(TuiKey::Jump),
                b'q' | b'Q' | 0x03 => return Some(TuiKey::Quit),
                _ => {}
            }
        }
    }
    None
}

#[cfg(unix)]
fn poll_key_nonblocking() -> Option<TuiKey> {
    use std::io::{IsTerminal, Read};
    if !io::stdin().is_terminal() {
        return None;
    }
    let mut buf = [0u8; 8];
    let n = io::stdin().read(&mut buf).unwrap_or(0);
    if n == 0 {
        return None;
    }
    parse_unix_key_bytes(&buf[..n])
}

#[cfg(not(any(windows, unix)))]
fn poll_key_nonblocking() -> Option<TuiKey> {
    None
}

/// Pure ANSI/byte key decoder (used on Unix and unit-tested on all platforms).
#[cfg(any(unix, test))]
pub(crate) fn parse_unix_key_bytes(bytes: &[u8]) -> Option<TuiKey> {
    if bytes.is_empty() {
        return None;
    }
    if bytes.starts_with(b"\x1b[A") {
        return Some(TuiKey::Up);
    }
    if bytes.starts_with(b"\x1b[B") {
        return Some(TuiKey::Down);
    }
    match bytes[0] {
        b'k' | b'K' => Some(TuiKey::Up),
        b'j' | b'J' => Some(TuiKey::Down),
        b'a' | b'A' => Some(TuiKey::Approve),
        b'd' | b'D' => Some(TuiKey::Deny),
        b'c' | b'C' => Some(TuiKey::ClearDone),
        b'g' | b'G' | b'\r' | b'\n' => Some(TuiKey::Jump),
        b'q' | b'Q' | 0x03 => Some(TuiKey::Quit),
        _ => None,
    }
}

/// RAII guard that enters alternate screen + hides cursor (+ cbreak mode on Unix), and restores on exit.
struct TermGuard {
    #[cfg(unix)]
    saved_stty: Option<String>,
}

impl TermGuard {
    fn enter() -> io::Result<Self> {
        #[cfg(unix)]
        let saved_stty = {
            use std::io::IsTerminal;
            if io::stdin().is_terminal() {
                let saved = std::process::Command::new("stty")
                    .arg("-g")
                    .stdin(std::process::Stdio::inherit())
                    .output()
                    .ok()
                    .filter(|o| o.status.success())
                    .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                    .filter(|s| !s.is_empty());
                if saved.is_some() {
                    let _ = std::process::Command::new("stty")
                        .args(["-icanon", "-echo", "min", "0", "time", "0"])
                        .stdin(std::process::Stdio::inherit())
                        .status();
                }
                saved
            } else {
                None
            }
        };

        let mut stdout = io::stdout();
        write!(stdout, "\x1b[?1049h\x1b[?25l\x1b[2J\x1b[H")?;
        stdout.flush()?;
        Ok(Self {
            #[cfg(unix)]
            saved_stty,
        })
    }
}

impl Drop for TermGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(ref mode) = self.saved_stty {
            let _ = std::process::Command::new("stty")
                .arg(mode)
                .stdin(std::process::Stdio::inherit())
                .status();
        }
        let mut stdout = io::stdout();
        let _ = write!(stdout, "\x1b[?25h\x1b[?1049l");
        let _ = stdout.flush();
    }
}

/// Cross-platform interactive ANSI terminal HUD bar (macOS, Linux, and Windows `--tui`).
/// Uses alternate screen, cursor hide/restore, non-blocking hotkeys, and dirty-flag redraws.
pub fn run_tui(bound_addr: &str, state: Arc<Mutex<HudState>>) -> Result<()> {
    enable_windows_vt();
    let _guard = TermGuard::enter()?;
    let mut stdout = io::stdout();
    let mut tui_state = TuiState::default();

    let mut last_seq: Option<u64> = None;
    let mut last_pulse_alt: Option<bool> = None;
    let mut force_redraw = true;
    let mut tick: usize = 0;

    loop {
        if let Some(key) = poll_key_nonblocking() {
            let action = {
                let mut guard = lock_state(&state);
                tui_state.handle_key(key, &mut guard)
            };
            match action {
                TuiAction::Quit => break,
                TuiAction::JumpPid(pid) => {
                    let _ = focus_pid(pid);
                    force_redraw = true;
                }
                TuiAction::Redraw => {
                    force_redraw = true;
                }
                TuiAction::None => {}
            }
        }

        let snap = {
            let mut guard = lock_state(&state);
            guard.evict_expired_done();
            guard.snapshot()
        };
        tui_state.clamp(snap.sessions.len());

        let pulse_alt = snap.primary_state == AgentState::NeedsApproval && (tick / 3) % 2 == 1;
        let dirty = force_redraw || last_seq != Some(snap.seq) || last_pulse_alt != Some(pulse_alt);

        if dirty {
            let frame = render_frame_with_state(bound_addr, &snap, pulse_alt, &tui_state);
            write!(stdout, "\x1b[H{}\x1b[J", frame)?;
            stdout.flush()?;
            last_seq = Some(snap.seq);
            last_pulse_alt = Some(pulse_alt);
            force_redraw = false;
        }

        tick = tick.wrapping_add(1);
        thread::sleep(Duration::from_millis(80));
    }

    Ok(())
}

/// Pure renderer for a single TUI frame (compatibility helper for unit tests).
#[cfg(test)]
pub(crate) fn render_frame(bound_addr: &str, snap: &HudSnapshot, pulse_alt: bool) -> String {
    render_frame_with_state(bound_addr, snap, pulse_alt, &TuiState::default())
}

/// Pure renderer for a single interactive TUI frame with selection and status banner.
pub(crate) fn render_frame_with_state(
    bound_addr: &str,
    snap: &HudSnapshot,
    pulse_alt: bool,
    tui: &TuiState,
) -> String {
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

    let mut out = String::with_capacity(1280);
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
        for (idx, s) in snap.sessions.iter().enumerate() {
            let msg = s.msg.as_deref().or(s.tool.as_deref()).unwrap_or("-");
            let prefix = if idx == tui.selected { "> " } else { "  " };
            let (row_on, row_off) = if idx == tui.selected {
                ("\x1b[1m", "\x1b[0m")
            } else {
                ("", "")
            };
            let _ = writeln!(
                out,
                "{}{}{:<10} {:<12} {:<16} {:<26} {:>9}{}\x1b[K",
                row_on,
                prefix,
                s.state.badge_label(),
                truncate_unicode(&s.agent, 12),
                truncate_unicode(s.repo.as_deref().unwrap_or("-"), 16),
                truncate_unicode(msg, 26),
                format!("${:.2}", s.cost_usd),
                row_off
            );
        }
    }

    if let Some(banner) = &tui.status_banner {
        let _ = writeln!(out, "\x1b[K\n  \x1b[36m{}\x1b[0m\x1b[K", banner);
    }
    let _ = writeln!(
        out,
        "\x1b[K\n  Keys: [j/k] select · [a] approve · [d] deny · [c] clear done · [Enter] jump · [q] quit\x1b[K"
    );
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
            .find(|l| {
                (l.starts_with("\x1b[1m> ACTIVE") || l.starts_with("  ACTIVE"))
                    && l.contains("Compiling")
            })
            .unwrap();
        // Strip leading bold ANSI sequence before comparing column indices
        let row_plain = row.trim_start_matches("\x1b[1m");
        let header_end = header.find("COST").unwrap() + 4;
        let row_end = row_plain.find("$1.25").unwrap() + 5;
        assert_eq!(header_end, row_end);
    }

    #[test]
    fn tui_keyboard_navigation_approve_deny_clear_jump_and_quit() {
        let mut hud = HudState::default();
        let (_k1, rx1, _) = hud.register_approval(AgentEvent {
            agent: "claude".into(),
            session: "s-approve".into(),
            state: AgentState::NeedsApproval,
            repo: Some("hudpill".into()),
            tool: Some("Bash".into()),
            msg: Some("cargo test".into()),
            tokens_in: 0,
            tokens_out: 0,
            cost_usd: 0.0,
            pid: Some(7777),
            cumulative_usage: false,
        });
        hud.apply_event(AgentEvent {
            agent: "codex".into(),
            session: "s-done".into(),
            state: AgentState::Done,
            repo: Some("mcpdiet".into()),
            tool: None,
            msg: Some("Finished".into()),
            tokens_in: 0,
            tokens_out: 0,
            cost_usd: 0.0,
            pid: Some(8888),
            cumulative_usage: false,
        });

        let mut tui = TuiState::default();
        assert_eq!(tui.selected, 0);

        // Move down to s-done, then back up to s-approve
        assert_eq!(tui.handle_key(TuiKey::Down, &mut hud), TuiAction::Redraw);
        assert_eq!(tui.selected, 1);
        assert_eq!(
            tui.handle_key(TuiKey::Jump, &mut hud),
            TuiAction::JumpPid(8888)
        );

        assert_eq!(tui.handle_key(TuiKey::Up, &mut hud), TuiAction::Redraw);
        assert_eq!(tui.selected, 0);

        // Approve s-approve via hotkey 'a'
        assert_eq!(tui.handle_key(TuiKey::Approve, &mut hud), TuiAction::Redraw);
        let dec = rx1.try_recv().unwrap();
        assert!(dec.allow);
        assert!(tui.status_banner.as_deref().unwrap().contains("Approved"));

        // Clear done via hotkey 'c'
        assert_eq!(
            tui.handle_key(TuiKey::ClearDone, &mut hud),
            TuiAction::Redraw
        );
        assert_eq!(hud.snapshot().sessions.len(), 1);

        // Quit via hotkey 'q'
        assert_eq!(tui.handle_key(TuiKey::Quit, &mut hud), TuiAction::Quit);
    }

    #[test]
    fn tui_unix_key_decoder_parses_arrows_and_hotkeys() {
        assert_eq!(parse_unix_key_bytes(b"\x1b[A"), Some(TuiKey::Up));
        assert_eq!(parse_unix_key_bytes(b"\x1b[B"), Some(TuiKey::Down));
        assert_eq!(parse_unix_key_bytes(b"k"), Some(TuiKey::Up));
        assert_eq!(parse_unix_key_bytes(b"j"), Some(TuiKey::Down));
        assert_eq!(parse_unix_key_bytes(b"a"), Some(TuiKey::Approve));
        assert_eq!(parse_unix_key_bytes(b"d"), Some(TuiKey::Deny));
        assert_eq!(parse_unix_key_bytes(b"c"), Some(TuiKey::ClearDone));
        assert_eq!(parse_unix_key_bytes(b"\r"), Some(TuiKey::Jump));
        assert_eq!(parse_unix_key_bytes(b"q"), Some(TuiKey::Quit));
        assert_eq!(parse_unix_key_bytes(b"\x03"), Some(TuiKey::Quit));
        assert_eq!(parse_unix_key_bytes(b""), None);
    }
}
