use anyhow::{anyhow, Result};

/// Bring the top-level window belonging to `pid` to the foreground (Windows native).
#[cfg(windows)]
pub fn focus_pid(target_pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, IsWindowVisible, SetForegroundWindow, ShowWindow,
        SW_RESTORE,
    };

    struct SearchCtx {
        pid: u32,
        found: HWND,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam as *mut SearchCtx);
        let mut win_pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut win_pid);
        if win_pid == ctx.pid && IsWindowVisible(hwnd) != 0 {
            ctx.found = hwnd;
            return 0; // stop enumeration
        }
        1
    }

    let mut ctx = SearchCtx {
        pid: target_pid,
        found: std::ptr::null_mut(),
    };
    unsafe {
        EnumWindows(Some(enum_proc), (&mut ctx as *mut SearchCtx) as LPARAM);
        if !ctx.found.is_null() {
            ShowWindow(ctx.found, SW_RESTORE);
            SetForegroundWindow(ctx.found);
            return true;
        }
    }
    false
}

#[cfg(not(windows))]
pub fn focus_pid(_target_pid: u32) -> bool {
    false
}

/// Panic Kill: safely terminate a runaway agent process by PID.
#[cfg(windows)]
pub fn kill_pid(pid: u32) -> Result<()> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};

    unsafe {
        let handle = OpenProcess(PROCESS_TERMINATE, 0, pid);
        if handle.is_null() {
            return Err(anyhow!("OpenProcess failed for PID {}", pid));
        }
        let ok = TerminateProcess(handle, 1);
        CloseHandle(handle);
        if ok == 0 {
            return Err(anyhow!("TerminateProcess failed for PID {}", pid));
        }
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn kill_pid(pid: u32) -> Result<()> {
    let status = std::process::Command::new("kill")
        .args(["-TERM", &pid.to_string()])
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(anyhow!("kill -TERM {} failed", pid))
    }
}
