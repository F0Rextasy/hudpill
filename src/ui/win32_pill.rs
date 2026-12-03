use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{anyhow, Result};
use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreatePen,
    CreateRoundRectRgn, CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, Ellipse, EndPaint,
    FillRect, GetMonitorInfoW, InvalidateRect, MonitorFromPoint, RoundRect, SelectObject,
    SetBkMode, SetTextColor, SetWindowRgn, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE,
    DT_VCENTER, MONITORINFO, MONITOR_DEFAULTTOPRIMARY, PAINTSTRUCT, PS_SOLID, SRCCOPY, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{
    GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetMessageW, GetWindowRect, KillTimer, LoadCursorW,
    PostMessageW, PostQuitMessage, RegisterClassW, SetForegroundWindow, SetLayeredWindowAttributes,
    SetTimer, SetWindowPos, ShowWindow, TrackPopupMenu, TranslateMessage, CS_HREDRAW, CS_VREDRAW,
    IDC_HAND, LWA_ALPHA, MF_SEPARATOR, MF_STRING, MSG, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
    SW_SHOWNOACTIVATE, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP, WM_DESTROY, WM_DPICHANGED,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONUP, WM_TIMER, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::actions::focus_pid;
use crate::protocol::AgentState;
use crate::state::{lock_state, HudState};

const BASE_PILL_WIDTH: i32 = 476;
const BASE_PILL_HEIGHT: i32 = 44;
const BASE_TOP_MARGIN: i32 = 10;
const PULSE_TIMER_ID: usize = 1;
const PULSE_INTERVAL_MS: u32 = 360;
const WM_APP_UPDATE: u32 = WM_APP + 1;
const DRAG_THRESHOLD_PX: i32 = 4;

const MENU_JUMP: usize = 1001;
const MENU_CLEAR_DONE: usize = 1002;
const MENU_QUIT: usize = 1003;

struct DragState {
    capturing: bool,
    moved: bool,
    start_cursor: POINT,
    start_win_x: i32,
    start_win_y: i32,
}

struct WinUiState {
    hud: Arc<Mutex<HudState>>,
    tick: AtomicUsize,
    pulse_active: AtomicBool,
    drag: Mutex<DragState>,
}

static GLOBAL_UI: OnceLock<WinUiState> = OnceLock::new();
static PILL_HWND: AtomicIsize = AtomicIsize::new(0);

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn scale_dpi(px: i32, dpi: u32) -> i32 {
    let d = if dpi == 0 { 96 } else { dpi } as i32;
    (px * d + 48) / 96
}

/// Wake the Win32 pill window immediately when IPC updates `HudState` (zero idle polling).
pub fn notify_redraw() {
    let raw = PILL_HWND.load(Ordering::Acquire);
    if raw != 0 {
        unsafe {
            let _ = PostMessageW(raw as HWND, WM_APP_UPDATE, 0, 0);
        }
    }
}

/// Apply true semicircular pill region; cleans up region handle if `SetWindowRgn` fails.
unsafe fn apply_pill_region(hwnd: HWND, width: i32, height: i32) {
    let rgn = CreateRoundRectRgn(0, 0, width + 1, height + 1, height, height);
    if !rgn.is_null() && SetWindowRgn(hwnd, rgn, 1) == 0 {
        DeleteObject(rgn);
    }
}

/// Launch the native Win32 topmost Dynamic Island pill window (zero Electron, zero WebView2).
pub fn run_win32_pill(state: Arc<Mutex<HudState>>) -> Result<()> {
    let _ = GLOBAL_UI.set(WinUiState {
        hud: state,
        tick: AtomicUsize::new(0),
        pulse_active: AtomicBool::new(false),
        drag: Mutex::new(DragState {
            capturing: false,
            moved: false,
            start_cursor: POINT { x: 0, y: 0 },
            start_win_x: 0,
            start_win_y: 0,
        }),
    });

    unsafe {
        // Enable Per-Monitor DPI v2 awareness for crisp rendering on 125%/150%/200% displays
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        let hinstance = GetModuleHandleW(std::ptr::null());
        let class_name = wide("HudpillDynamicIslandClass");
        let title = wide("hudpill");

        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: std::ptr::null_mut(),
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_HAND),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class_name.as_ptr(),
        };
        RegisterClassW(&wc);

        // Position centered inside the primary monitor's rcWork (respecting taskbar/multi-monitor)
        let hmon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        let work = if GetMonitorInfoW(hmon, &mut mi) != 0 {
            mi.rcWork
        } else {
            RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            }
        };

        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_NOACTIVATE,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            work.left,
            work.top + BASE_TOP_MARGIN,
            BASE_PILL_WIDTH,
            BASE_PILL_HEIGHT,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinstance,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            return Err(anyhow!("CreateWindowExW failed for hudpill overlay"));
        }

        let dpi = GetDpiForWindow(hwnd);
        let width = scale_dpi(BASE_PILL_WIDTH, dpi);
        let height = scale_dpi(BASE_PILL_HEIGHT, dpi);
        let top_margin = scale_dpi(BASE_TOP_MARGIN, dpi);
        let x = work.left + ((work.right - work.left) - width) / 2;
        let y = work.top + top_margin;

        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            x,
            y,
            width,
            height,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
        apply_pill_region(hwnd, width, height);
        SetLayeredWindowAttributes(hwnd, 0, 244, LWA_ALPHA);

        PILL_HWND.store(hwnd as isize, Ordering::Release);
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        // Trigger initial sync (starts pulse timer only if already in NeedsApproval)
        let _ = PostMessageW(hwnd, WM_APP_UPDATE, 0, 0);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}

unsafe fn sync_pulse_timer(hwnd: HWND, needs_approval: bool) {
    let Some(ui) = GLOBAL_UI.get() else { return };
    if needs_approval {
        if !ui.pulse_active.swap(true, Ordering::AcqRel) {
            SetTimer(hwnd, PULSE_TIMER_ID, PULSE_INTERVAL_MS, None);
        }
    } else if ui.pulse_active.swap(false, Ordering::AcqRel) {
        KillTimer(hwnd, PULSE_TIMER_ID);
    }
}

unsafe fn show_context_menu(hwnd: HWND) {
    let menu = CreatePopupMenu();
    if menu.is_null() {
        return;
    }
    let jump_label = wide("Jump to Active Agent");
    let clear_label = wide("Clear Done Sessions");
    let quit_label = wide("Quit hudpill");

    AppendMenuW(menu, MF_STRING, MENU_JUMP, jump_label.as_ptr());
    AppendMenuW(menu, MF_STRING, MENU_CLEAR_DONE, clear_label.as_ptr());
    AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
    AppendMenuW(menu, MF_STRING, MENU_QUIT, quit_label.as_ptr());

    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);
    // Required by Win32 so clicking outside the popup menu dismisses it
    let _ = SetForegroundWindow(hwnd);
    let cmd = TrackPopupMenu(
        menu,
        TPM_RETURNCMD | TPM_RIGHTBUTTON,
        pt.x,
        pt.y,
        0,
        hwnd,
        std::ptr::null(),
    ) as usize;
    DestroyMenu(menu);

    match cmd {
        MENU_JUMP => {
            if let Some(ui) = GLOBAL_UI.get() {
                let pid_opt = lock_state(&ui.hud).primary_pid();
                if let Some(pid) = pid_opt {
                    let _ = focus_pid(pid);
                }
            }
        }
        MENU_CLEAR_DONE => {
            if let Some(ui) = GLOBAL_UI.get() {
                lock_state(&ui.hud).clear(None);
                notify_redraw();
            }
        }
        MENU_QUIT => {
            KillTimer(hwnd, PULSE_TIMER_ID);
            DestroyWindow(hwnd);
        }
        _ => {}
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_APP_UPDATE => {
            let needs_approval = GLOBAL_UI
                .get()
                .map(|ui| lock_state(&ui.hud).snapshot().primary_state == AgentState::NeedsApproval)
                .unwrap_or(false);
            sync_pulse_timer(hwnd, needs_approval);
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_TIMER => {
            if let Some(ui) = GLOBAL_UI.get() {
                ui.tick.fetch_add(1, Ordering::Relaxed);
                let needs_approval =
                    lock_state(&ui.hud).snapshot().primary_state == AgentState::NeedsApproval;
                sync_pulse_timer(hwnd, needs_approval);
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_DPICHANGED => {
            let new_dpi = (wparam & 0xFFFF) as u32;
            let width = scale_dpi(BASE_PILL_WIDTH, new_dpi);
            let height = scale_dpi(BASE_PILL_HEIGHT, new_dpi);
            let suggested = &*(lparam as *const RECT);
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                suggested.left,
                suggested.top,
                width,
                height,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            apply_pill_region(hwnd, width, height);
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_LBUTTONDOWN => {
            if let Some(ui) = GLOBAL_UI.get() {
                let mut pt = POINT { x: 0, y: 0 };
                let mut rc: RECT = std::mem::zeroed();
                GetCursorPos(&mut pt);
                GetWindowRect(hwnd, &mut rc);
                let mut drag = ui.drag.lock().unwrap_or_else(|p| p.into_inner());
                drag.capturing = true;
                drag.moved = false;
                drag.start_cursor = pt;
                drag.start_win_x = rc.left;
                drag.start_win_y = rc.top;
                SetCapture(hwnd);
            }
            0
        }
        WM_MOUSEMOVE => {
            if let Some(ui) = GLOBAL_UI.get() {
                let mut drag = ui.drag.lock().unwrap_or_else(|p| p.into_inner());
                if drag.capturing {
                    let mut pt = POINT { x: 0, y: 0 };
                    GetCursorPos(&mut pt);
                    let dx = pt.x - drag.start_cursor.x;
                    let dy = pt.y - drag.start_cursor.y;
                    if !drag.moved
                        && (dx.abs() >= DRAG_THRESHOLD_PX || dy.abs() >= DRAG_THRESHOLD_PX)
                    {
                        drag.moved = true;
                    }
                    if drag.moved {
                        SetWindowPos(
                            hwnd,
                            std::ptr::null_mut(),
                            drag.start_win_x + dx,
                            drag.start_win_y + dy,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                }
            }
            0
        }
        WM_LBUTTONUP => {
            let was_drag = if let Some(ui) = GLOBAL_UI.get() {
                let mut drag = ui.drag.lock().unwrap_or_else(|p| p.into_inner());
                let moved = drag.moved;
                if drag.capturing {
                    drag.capturing = false;
                    drag.moved = false;
                    ReleaseCapture();
                }
                moved
            } else {
                false
            };

            if !was_drag {
                if let Some(ui) = GLOBAL_UI.get() {
                    // Copy PID and release state lock BEFORE calling OS focus APIs
                    let pid_opt = lock_state(&ui.hud).primary_pid();
                    if let Some(pid) = pid_opt {
                        let _ = focus_pid(pid);
                    }
                }
            }
            0
        }
        WM_RBUTTONUP => {
            show_context_menu(hwnd);
            0
        }
        WM_PAINT => {
            paint_pill(hwnd);
            0
        }
        WM_DESTROY => {
            KillTimer(hwnd, PULSE_TIMER_ID);
            PILL_HWND.store(0, Ordering::Release);
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn paint_pill(hwnd: HWND) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let hdc = BeginPaint(hwnd, &mut ps);

    let mut client: RECT = std::mem::zeroed();
    GetWindowRect(hwnd, &mut client);
    let width = (client.right - client.left).max(1);
    let height = (client.bottom - client.top).max(1);
    let dpi = GetDpiForWindow(hwnd);

    let (snap, tick) = match GLOBAL_UI.get() {
        Some(ui) => {
            let s = lock_state(&ui.hud).snapshot();
            (s, ui.tick.load(Ordering::Relaxed))
        }
        None => (HudState::default().snapshot(), 0),
    };

    let (dot_rgb, border_rgb) = match snap.primary_state {
        AgentState::NeedsApproval => {
            if tick.is_multiple_of(2) {
                (rgb(251, 191, 36), rgb(245, 158, 11))
            } else {
                (rgb(239, 68, 68), rgb(239, 68, 68))
            }
        }
        AgentState::Error => (rgb(248, 113, 113), rgb(220, 38, 38)),
        AgentState::Thinking => (rgb(56, 189, 248), rgb(56, 189, 248)),
        AgentState::Done => (rgb(74, 222, 128), rgb(34, 197, 94)),
        AgentState::Idle => (rgb(113, 113, 122), rgb(48, 54, 66)),
    };

    // Double-buffered offscreen DC to eliminate any flicker
    let mem_dc = CreateCompatibleDC(hdc);
    let mem_bmp = CreateCompatibleBitmap(hdc, width, height);
    let old_bmp = SelectObject(mem_dc, mem_bmp);

    let bg_brush = CreateSolidBrush(rgb(12, 15, 21));
    let full = RECT {
        left: 0,
        top: 0,
        right: width,
        bottom: height,
    };
    FillRect(mem_dc, &full, bg_brush);

    let border_px = scale_dpi(2, dpi).max(1);
    let border_pen = CreatePen(PS_SOLID, border_px, border_rgb);
    let old_pen = SelectObject(mem_dc, border_pen);
    let old_brush = SelectObject(mem_dc, bg_brush);
    let inset = border_px / 2;
    RoundRect(
        mem_dc,
        inset,
        inset,
        width - inset,
        height - inset,
        height - border_px,
        height - border_px,
    );

    // Status LED dot
    let dot_size = scale_dpi(12, dpi);
    let dot_x = scale_dpi(16, dpi);
    let dot_y = (height - dot_size) / 2;
    let dot_brush = CreateSolidBrush(dot_rgb);
    let dot_pen = CreatePen(PS_SOLID, 1, dot_rgb);
    SelectObject(mem_dc, dot_brush);
    SelectObject(mem_dc, dot_pen);
    Ellipse(mem_dc, dot_x, dot_y, dot_x + dot_size, dot_y + dot_size);

    // Crisp DPI-scaled UI text with DT_NOPREFIX | DT_END_ELLIPSIS
    let face = wide("Segoe UI");
    let font_height = -scale_dpi(14, dpi);
    let font = CreateFontW(
        font_height,
        0,
        0,
        0,
        600,
        0,
        0,
        0,
        0,
        0,
        0,
        5, // CLEARTYPE_QUALITY
        0,
        face.as_ptr(),
    );
    let old_font = SelectObject(mem_dc, font);
    SetBkMode(mem_dc, TRANSPARENT as i32);
    SetTextColor(mem_dc, rgb(241, 245, 249));

    let mut text_rect = RECT {
        left: scale_dpi(38, dpi),
        top: 0,
        right: width - scale_dpi(16, dpi),
        bottom: height,
    };
    let text_w = wide(&snap.headline);
    DrawTextW(
        mem_dc,
        text_w.as_ptr(),
        (text_w.len() - 1) as i32,
        &mut text_rect,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
    );

    BitBlt(hdc, 0, 0, width, height, mem_dc, 0, 0, SRCCOPY);

    SelectObject(mem_dc, old_font);
    SelectObject(mem_dc, old_brush);
    SelectObject(mem_dc, old_pen);
    SelectObject(mem_dc, old_bmp);
    DeleteObject(font);
    DeleteObject(dot_pen);
    DeleteObject(dot_brush);
    DeleteObject(border_pen);
    DeleteObject(bg_brush);
    DeleteObject(mem_bmp);
    DeleteDC(mem_dc);
    EndPaint(hwnd, &ps);
}
