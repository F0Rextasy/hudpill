use anyhow::{anyhow, bail, Result};

use crate::protocol::AgentState;

/// On Windows, walk the parent process tree from the current process to find the first
/// ancestor PID owning a visible top-level window (e.g. WindowsTerminal, Code, Alacritty).
#[cfg(windows)]
pub fn find_terminal_ancestor_pid() -> Option<u32> {
    let start_pid = std::process::id();
    let parent_map = snapshot_parent_pids();
    let mut cur = start_pid;
    let mut visited = std::collections::HashSet::new();

    for _ in 0..16 {
        if !visited.insert(cur) {
            break;
        }
        if cur > 4 && find_visible_window_for_pid(cur).is_some() {
            return Some(cur);
        }
        match parent_map.get(&cur).copied() {
            Some(parent) if parent > 4 && parent != cur => cur = parent,
            _ => break,
        }
    }
    None
}

#[cfg(not(windows))]
pub fn find_terminal_ancestor_pid() -> Option<u32> {
    None
}

#[cfg(windows)]
fn snapshot_parent_pids() -> std::collections::HashMap<u32, u32> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };

    let mut map = std::collections::HashMap::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE || snap.is_null() {
            return map;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snap, &mut entry) != 0 {
            loop {
                map.insert(entry.th32ProcessID, entry.th32ParentProcessID);
                if Process32NextW(snap, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
    }
    map
}

#[cfg(windows)]
fn find_visible_window_for_pid(target_pid: u32) -> Option<windows_sys::Win32::Foundation::HWND> {
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindow, GetWindowTextLengthW, GetWindowThreadProcessId, IsWindowVisible,
        GW_OWNER,
    };

    struct SearchCtx {
        pid: u32,
        primary: HWND,
        fallback: HWND,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam as *mut SearchCtx);
        let mut win_pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut win_pid);
        if win_pid == ctx.pid && IsWindowVisible(hwnd) != 0 {
            let is_top_level = GetWindow(hwnd, GW_OWNER).is_null();
            let has_title = GetWindowTextLengthW(hwnd) > 0;
            if is_top_level && has_title {
                ctx.primary = hwnd;
                return 0; // found ideal top-level window
            }
            if ctx.fallback.is_null() {
                ctx.fallback = hwnd;
            }
        }
        1
    }

    let mut ctx = SearchCtx {
        pid: target_pid,
        primary: std::ptr::null_mut(),
        fallback: std::ptr::null_mut(),
    };
    unsafe {
        EnumWindows(Some(enum_proc), (&mut ctx as *mut SearchCtx) as LPARAM);
    }
    if !ctx.primary.is_null() {
        Some(ctx.primary)
    } else if !ctx.fallback.is_null() {
        Some(ctx.fallback)
    } else {
        None
    }
}

/// Bring the top-level window belonging to `target_pid` (or its terminal ancestor) to the foreground.
/// Never hold `HudState` mutex while calling this function.
#[cfg(windows)]
pub fn focus_pid(target_pid: u32) -> bool {
    use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, IsIconic,
        SetForegroundWindow, ShowWindow, SW_RESTORE,
    };

    if target_pid <= 4 {
        return false;
    }

    // Try target_pid directly first; if it is a console child process without its own HWND,
    // walk up its ancestor chain to locate the owning terminal/IDE window.
    let mut hwnd = find_visible_window_for_pid(target_pid);
    if hwnd.is_none() {
        let parent_map = snapshot_parent_pids();
        let mut cur = target_pid;
        let mut visited = std::collections::HashSet::new();
        for _ in 0..16 {
            if !visited.insert(cur) {
                break;
            }
            match parent_map.get(&cur).copied() {
                Some(parent) if parent > 4 && parent != cur => {
                    if let Some(found) = find_visible_window_for_pid(parent) {
                        hwnd = Some(found);
                        break;
                    }
                    cur = parent;
                }
                _ => break,
            }
        }
    }

    let Some(target_hwnd) = hwnd else {
        return false;
    };

    unsafe {
        // Only restore if minimized so maximized terminals stay maximized
        if IsIconic(target_hwnd) != 0 {
            ShowWindow(target_hwnd, SW_RESTORE);
        }

        let fg = GetForegroundWindow();
        let fg_thread = if !fg.is_null() {
            GetWindowThreadProcessId(fg, std::ptr::null_mut())
        } else {
            0
        };
        let cur_thread = GetCurrentThreadId();
        let attached = fg_thread != 0
            && fg_thread != cur_thread
            && AttachThreadInput(cur_thread, fg_thread, 1) != 0;

        BringWindowToTop(target_hwnd);
        let ok = SetForegroundWindow(target_hwnd) != 0;

        if attached {
            AttachThreadInput(cur_thread, fg_thread, 0);
        }
        ok
    }
}

/// On macOS, raise the application owning `target_pid` via `osascript` (zero Cocoa/ObjC deps).
#[cfg(target_os = "macos")]
pub fn focus_pid(target_pid: u32) -> bool {
    if target_pid <= 1 {
        return false;
    }
    let script = format!(
        "tell application \"System Events\" to set frontmost of first process whose unix id is {} to true",
        target_pid
    );
    std::process::Command::new("osascript")
        .args(["-e", &script])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// On Linux, locate the window owned by `target_pid` via `wmctrl -lp` and activate it.
#[cfg(target_os = "linux")]
pub fn focus_pid(target_pid: u32) -> bool {
    if target_pid <= 1 {
        return false;
    }
    let Ok(out) = std::process::Command::new("wmctrl").arg("-lp").output() else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    let listing = String::from_utf8_lossy(&out.stdout);
    let pid_str = target_pid.to_string();
    let Some(win_id) = listing.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let id = parts.next()?;
        let _desktop = parts.next()?;
        let pid = parts.next()?;
        if pid == pid_str {
            Some(id.to_string())
        } else {
            None
        }
    }) else {
        return false;
    };
    std::process::Command::new("wmctrl")
        .args(["-i", "-a", &win_id])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub fn focus_pid(_target_pid: u32) -> bool {
    false
}

/// Play a subtle native alert chime when entering `NeedsApproval` or `Error`.
pub fn play_alert_sound(state: AgentState) {
    if !matches!(state, AgentState::NeedsApproval | AgentState::Error) {
        return;
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Diagnostics::Debug::MessageBeep;
        use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONEXCLAMATION, MB_ICONHAND};
        let kind = match state {
            AgentState::Error => MB_ICONHAND,
            _ => MB_ICONEXCLAMATION,
        };
        unsafe {
            let _ = MessageBeep(kind);
        }
    }
    #[cfg(not(windows))]
    {
        use std::io::Write;
        let mut stderr = std::io::stderr();
        let _ = stderr.write_all(b"\x07");
        let _ = stderr.flush();
    }
}

/// Send an optional OS-native desktop notification on macOS (`osascript`) or Linux (`notify-send`).
#[cfg(target_os = "macos")]
pub fn send_os_notification(title: &str, body: &str) -> bool {
    let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    let script = format!(
        "display notification \"{}\" with title \"{}\"",
        esc(body),
        esc(title)
    );
    std::process::Command::new("osascript")
        .args(["-e", &script])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[cfg(target_os = "linux")]
pub fn send_os_notification(title: &str, body: &str) -> bool {
    std::process::Command::new("notify-send")
        .args(["--app-name=hudpill", "--", title, body])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn send_os_notification(_title: &str, _body: &str) -> bool {
    false
}

/// Dispatch alert audio (when `--sound` is enabled) and non-Windows desktop notification.
pub fn notify_alert(state: AgentState, headline: &str, sound_enabled: bool) {
    if !matches!(state, AgentState::NeedsApproval | AgentState::Error) {
        return;
    }
    if sound_enabled {
        play_alert_sound(state);
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    if sound_enabled {
        let title = match state {
            AgentState::NeedsApproval => "hudpill: Approval Needed",
            AgentState::Error => "hudpill: Agent Error",
            _ => "hudpill",
        };
        let _ = send_os_notification(title, headline);
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (headline, send_os_notification("", ""));
    }
}

/// Panic Kill: safely terminate a runaway local agent process by PID.
/// Rejects protected PIDs (`<= 1`, self) and verifies local user ownership before terminating.
pub fn kill_pid(pid: u32) -> Result<()> {
    if pid <= 1 {
        bail!("Refusing to terminate protected PID {}", pid);
    }
    if pid == std::process::id() {
        bail!("Refusing to terminate hudpill's own PID {}", pid);
    }
    kill_pid_platform(pid)
}

#[cfg(windows)]
fn kill_pid_platform(pid: u32) -> Result<()> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, TerminateProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
    };

    unsafe {
        let handle = OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE,
            0,
            pid,
        );
        if handle.is_null() {
            return Err(anyhow!("OpenProcess failed for PID {}", pid));
        }

        let same_owner = verify_same_user_sid(handle);
        if !same_owner {
            CloseHandle(handle);
            bail!(
                "Refusing to terminate PID {}: process is not owned by the current user",
                pid
            );
        }

        let ok = TerminateProcess(handle, 1);
        CloseHandle(handle);
        if ok == 0 {
            return Err(anyhow!("TerminateProcess failed for PID {}", pid));
        }
    }
    Ok(())
}

#[cfg(windows)]
unsafe fn verify_same_user_sid(target_proc: windows_sys::Win32::Foundation::HANDLE) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{
        EqualSid, GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    unsafe fn get_token_user_buf(proc_handle: HANDLE) -> Option<Vec<u8>> {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(proc_handle, TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let mut needed: u32 = 0;
        GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut needed);
        if needed == 0 {
            CloseHandle(token);
            return None;
        }
        let mut buf = vec![0u8; needed as usize];
        let ok = GetTokenInformation(
            token,
            TokenUser,
            buf.as_mut_ptr() as *mut _,
            needed,
            &mut needed,
        );
        CloseHandle(token);
        if ok == 0 {
            None
        } else {
            Some(buf)
        }
    }

    let Some(self_buf) = get_token_user_buf(GetCurrentProcess()) else {
        return false;
    };
    let Some(target_buf) = get_token_user_buf(target_proc) else {
        return false;
    };
    let self_user = &*(self_buf.as_ptr() as *const TOKEN_USER);
    let target_user = &*(target_buf.as_ptr() as *const TOKEN_USER);
    EqualSid(self_user.User.Sid, target_user.User.Sid) != 0
}

#[cfg(not(windows))]
fn kill_pid_platform(pid: u32) -> Result<()> {
    // Verify the target process belongs to the current user before signalling it.
    let my_uid_out = std::process::Command::new("id").arg("-u").output()?;
    if !my_uid_out.status.success() {
        bail!("Failed to determine current user UID");
    }
    let my_uid = String::from_utf8_lossy(&my_uid_out.stdout)
        .trim()
        .to_string();

    let ps_out = std::process::Command::new("ps")
        .args(["-o", "uid=", "-p", &pid.to_string()])
        .output()?;
    if !ps_out.status.success() {
        bail!("Process {} not found or inaccessible", pid);
    }
    let target_uid = String::from_utf8_lossy(&ps_out.stdout).trim().to_string();
    if target_uid.is_empty() || target_uid != my_uid {
        bail!(
            "Refusing to terminate PID {}: process is not owned by the current user",
            pid
        );
    }

    let status = std::process::Command::new("kill")
        .args(["-TERM", &pid.to_string()])
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(anyhow!("kill -TERM {} failed", pid))
    }
}
