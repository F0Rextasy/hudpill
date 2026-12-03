use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{anyhow, Result};
use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreatePen,
    CreateRoundRectRgn, CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, Ellipse, EndPaint,
    FillRect, GetMonitorInfoW, InvalidateRect, LineTo, MonitorFromPoint, MoveToEx, RoundRect,
    ScreenToClient, SelectObject, SetBkMode, SetTextColor, SetWindowRgn, DT_CENTER,
    DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, HDC, MONITORINFO,
    MONITOR_DEFAULTTOPRIMARY, PAINTSTRUCT, PS_SOLID, SRCCOPY, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{
    GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetMessageW, GetWindowRect, KillTimer, LoadCursorW, LoadIconW,
    PostMessageW, PostQuitMessage, RegisterClassW, SetForegroundWindow, SetLayeredWindowAttributes,
    SetTimer, SetWindowPos, ShowWindow, TrackPopupMenu, TranslateMessage, CS_HREDRAW, CS_VREDRAW,
    IDC_HAND, IDI_APPLICATION, LWA_ALPHA, MF_SEPARATOR, MF_STRING, MSG, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_NOZORDER, SW_SHOWNOACTIVATE, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP,
    WM_CONTEXTMENU, WM_DESTROY, WM_DPICHANGED, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONUP, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::actions::focus_pid;
use crate::protocol::AgentState;
use crate::state::{lock_state, HudState};
use crate::ui::drawer::{
    compute_layout, hit_test, scale_dpi, DrawerHit, UiRect, BASE_PILL_HEIGHT, BASE_PILL_WIDTH,
};

const BASE_TOP_MARGIN: i32 = 10;
const PULSE_TIMER_ID: usize = 1;
const PULSE_INTERVAL_MS: u32 = 360;
const WM_APP_UPDATE: u32 = WM_APP + 1;
const WM_APP_TRAY: u32 = WM_APP + 2;
const TRAY_ICON_ID: u32 = 1;
const DRAG_THRESHOLD_PX: i32 = 4;

const MENU_APPROVE: usize = 1000;
const MENU_DENY: usize = 1001;
const MENU_TOGGLE_DRAWER: usize = 1002;
const MENU_JUMP: usize = 1003;
const MENU_CLEAR_DONE: usize = 1004;
const MENU_QUIT: usize = 1005;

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
    expanded: AtomicBool,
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

/// Wake the Win32 pill window immediately when IPC updates `HudState` (zero idle polling).
pub fn notify_redraw() {
    let raw = PILL_HWND.load(Ordering::Acquire);
    if raw != 0 {
        unsafe {
            let _ = PostMessageW(raw as HWND, WM_APP_UPDATE, 0, 0);
        }
    }
}

/// Apply true semicircular pill region when collapsed, or crisp rounded OLED card when expanded.
unsafe fn apply_pill_region(hwnd: HWND, width: i32, height: i32, expanded: bool, dpi: u32) {
    let corner = if expanded { scale_dpi(26, dpi) } else { height };
    let rgn = CreateRoundRectRgn(0, 0, width + 1, height + 1, corner, corner);
    if !rgn.is_null() && SetWindowRgn(hwnd, rgn, 1) == 0 {
        DeleteObject(rgn);
    }
}

unsafe fn sync_window_geometry(hwnd: HWND) {
    let Some(ui) = GLOBAL_UI.get() else { return };
    let expanded = ui.expanded.load(Ordering::Acquire);
    let snap = lock_state(&ui.hud).snapshot();
    let dpi = GetDpiForWindow(hwnd);
    let layout = compute_layout(expanded, &snap, dpi);

    let mut cur: RECT = std::mem::zeroed();
    GetWindowRect(hwnd, &mut cur);
    let cur_w = cur.right - cur.left;
    let cur_h = cur.bottom - cur.top;

    if cur_w != layout.width || cur_h != layout.height {
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            0,
            0,
            layout.width,
            layout.height,
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
        apply_pill_region(hwnd, layout.width, layout.height, expanded, dpi);
    }
}

unsafe fn add_tray_icon(hwnd: HWND) {
    let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = TRAY_ICON_ID;
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    nid.uCallbackMessage = WM_APP_TRAY;
    nid.hIcon = LoadIconW(std::ptr::null_mut(), IDI_APPLICATION);
    let tip = wide("hudpill: Coding Agent HUD");
    let copy_len = tip.len().min(nid.szTip.len());
    nid.szTip[..copy_len].copy_from_slice(&tip[..copy_len]);
    let _ = Shell_NotifyIconW(NIM_ADD, &nid);
}

unsafe fn remove_tray_icon(hwnd: HWND) {
    let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = TRAY_ICON_ID;
    let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
}

/// Launch the native Win32 topmost Dynamic Island pill window + system tray (zero Electron, zero WebView2).
pub fn run_win32_pill(state: Arc<Mutex<HudState>>) -> Result<()> {
    let _ = GLOBAL_UI.set(WinUiState {
        hud: state,
        tick: AtomicUsize::new(0),
        pulse_active: AtomicBool::new(false),
        expanded: AtomicBool::new(false),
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
            hIcon: LoadIconW(std::ptr::null_mut(), IDI_APPLICATION),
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
        apply_pill_region(hwnd, width, height, false, dpi);
        SetLayeredWindowAttributes(hwnd, 0, 246, LWA_ALPHA);
        add_tray_icon(hwnd);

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

    let (pending_session, is_expanded) = GLOBAL_UI
        .get()
        .map(|ui| {
            let snap = lock_state(&ui.hud).snapshot();
            let pending = snap
                .sessions
                .iter()
                .find(|s| s.state == AgentState::NeedsApproval)
                .map(|s| s.session.clone());
            (pending, ui.expanded.load(Ordering::Acquire))
        })
        .unwrap_or((None, false));

    if let Some(sess) = &pending_session {
        let approve_label = wide(&format!("Approve Pending ({})", sess));
        let deny_label = wide(&format!("Deny Pending ({})", sess));
        AppendMenuW(menu, MF_STRING, MENU_APPROVE, approve_label.as_ptr());
        AppendMenuW(menu, MF_STRING, MENU_DENY, deny_label.as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
    }

    let toggle_label = wide(if is_expanded {
        "Collapse Session Drawer"
    } else {
        "Expand Session Drawer"
    });
    let jump_label = wide("Jump to Active Agent");
    let clear_label = wide("Clear Done Sessions");
    let quit_label = wide("Quit hudpill");

    AppendMenuW(menu, MF_STRING, MENU_TOGGLE_DRAWER, toggle_label.as_ptr());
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
        MENU_APPROVE => {
            if let (Some(ui), Some(sess)) = (GLOBAL_UI.get(), pending_session) {
                lock_state(&ui.hud).resolve_approval(
                    &sess,
                    true,
                    Some("Approved from tray menu".into()),
                );
                notify_redraw();
            }
        }
        MENU_DENY => {
            if let (Some(ui), Some(sess)) = (GLOBAL_UI.get(), pending_session) {
                lock_state(&ui.hud).resolve_approval(
                    &sess,
                    false,
                    Some("Denied from tray menu".into()),
                );
                notify_redraw();
            }
        }
        MENU_TOGGLE_DRAWER => {
            if let Some(ui) = GLOBAL_UI.get() {
                ui.expanded.fetch_xor(true, Ordering::AcqRel);
                sync_window_geometry(hwnd);
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
        }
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
            sync_window_geometry(hwnd);
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_APP_TRAY => {
            let tray_ev = (lparam & 0xFFFF) as u32;
            match tray_ev {
                WM_RBUTTONUP | WM_CONTEXTMENU => {
                    show_context_menu(hwnd);
                }
                WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
                    if let Some(ui) = GLOBAL_UI.get() {
                        ui.expanded.fetch_xor(true, Ordering::AcqRel);
                        sync_window_geometry(hwnd);
                        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                        InvalidateRect(hwnd, std::ptr::null(), 0);
                    }
                }
                _ => {}
            }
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
            let (expanded, snap) = GLOBAL_UI
                .get()
                .map(|ui| {
                    (
                        ui.expanded.load(Ordering::Acquire),
                        lock_state(&ui.hud).snapshot(),
                    )
                })
                .unwrap_or_else(|| (false, HudState::default().snapshot()));
            let layout = compute_layout(expanded, &snap, new_dpi);
            let suggested = &*(lparam as *const RECT);
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                suggested.left,
                suggested.top,
                layout.width,
                layout.height,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            apply_pill_region(hwnd, layout.width, layout.height, expanded, new_dpi);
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
                    let mut pt = POINT { x: 0, y: 0 };
                    GetCursorPos(&mut pt);
                    ScreenToClient(hwnd, &mut pt);
                    let dpi = GetDpiForWindow(hwnd);
                    let expanded = ui.expanded.load(Ordering::Acquire);
                    let snap = lock_state(&ui.hud).snapshot();
                    let layout = compute_layout(expanded, &snap, dpi);

                    match hit_test(pt.x, pt.y, &layout) {
                        Some(DrawerHit::ToggleHeader) => {
                            ui.expanded.store(!expanded, Ordering::Release);
                            sync_window_geometry(hwnd);
                            InvalidateRect(hwnd, std::ptr::null(), 0);
                        }
                        Some(DrawerHit::Approve { session }) => {
                            lock_state(&ui.hud).resolve_approval(
                                &session,
                                true,
                                Some("Approved from hudpill".into()),
                            );
                            notify_redraw();
                        }
                        Some(DrawerHit::Deny { session }) => {
                            lock_state(&ui.hud).resolve_approval(
                                &session,
                                false,
                                Some("Denied from hudpill".into()),
                            );
                            notify_redraw();
                        }
                        Some(DrawerHit::Jump { pid, .. }) => {
                            let target = pid.or_else(|| lock_state(&ui.hud).primary_pid());
                            if let Some(p) = target {
                                let _ = focus_pid(p);
                            }
                        }
                        None => {}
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
            remove_tray_icon(hwnd);
            KillTimer(hwnd, PULSE_TIMER_ID);
            PILL_HWND.store(0, Ordering::Release);
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn state_colors(state: AgentState, tick: usize) -> (COLORREF, COLORREF) {
    match state {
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
    }
}

unsafe fn draw_button(
    hdc: HDC,
    r: UiRect,
    label: &str,
    fill_rgb: COLORREF,
    border_rgb: COLORREF,
    text_rgb: COLORREF,
    dpi: u32,
) {
    let radius = scale_dpi(10, dpi);
    let brush = CreateSolidBrush(fill_rgb);
    let pen = CreatePen(PS_SOLID, 1, border_rgb);
    let old_b = SelectObject(hdc, brush);
    let old_p = SelectObject(hdc, pen);
    RoundRect(hdc, r.left, r.top, r.right, r.bottom, radius, radius);
    SelectObject(hdc, old_b);
    SelectObject(hdc, old_p);
    DeleteObject(brush);
    DeleteObject(pen);

    SetTextColor(hdc, text_rgb);
    let mut tr = RECT {
        left: r.left,
        top: r.top,
        right: r.right,
        bottom: r.bottom,
    };
    let w = wide(label);
    DrawTextW(
        hdc,
        w.as_ptr(),
        (w.len() - 1) as i32,
        &mut tr,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );
}

unsafe fn paint_pill(hwnd: HWND) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let hdc = BeginPaint(hwnd, &mut ps);

    let mut client: RECT = std::mem::zeroed();
    GetWindowRect(hwnd, &mut client);
    let width = (client.right - client.left).max(1);
    let height = (client.bottom - client.top).max(1);
    let dpi = GetDpiForWindow(hwnd);

    let (snap, tick, expanded) = match GLOBAL_UI.get() {
        Some(ui) => {
            let s = lock_state(&ui.hud).snapshot();
            (
                s,
                ui.tick.load(Ordering::Relaxed),
                ui.expanded.load(Ordering::Acquire),
            )
        }
        None => (HudState::default().snapshot(), 0, false),
    };

    let layout = compute_layout(expanded, &snap, dpi);
    let (dot_rgb, border_rgb) = state_colors(snap.primary_state, tick);

    // Double-buffered offscreen DC to eliminate any flicker
    let mem_dc = CreateCompatibleDC(hdc);
    let mem_bmp = CreateCompatibleBitmap(hdc, width, height);
    let old_bmp = SelectObject(mem_dc, mem_bmp);

    let bg_brush = CreateSolidBrush(rgb(9, 11, 14));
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
    let corner_diam = if expanded {
        scale_dpi(24, dpi)
    } else {
        height - border_px
    };
    RoundRect(
        mem_dc,
        inset,
        inset,
        width - inset,
        height - inset,
        corner_diam,
        corner_diam,
    );

    // Header Status LED dot
    let dot_size = scale_dpi(12, dpi);
    let dot_x = scale_dpi(16, dpi);
    let dot_y = (layout.header_height - dot_size) / 2;
    let dot_brush = CreateSolidBrush(dot_rgb);
    let dot_pen = CreatePen(PS_SOLID, 1, dot_rgb);
    SelectObject(mem_dc, dot_brush);
    SelectObject(mem_dc, dot_pen);
    Ellipse(mem_dc, dot_x, dot_y, dot_x + dot_size, dot_y + dot_size);

    // Crisp DPI-scaled UI fonts
    let face = wide("Segoe UI");
    let header_font = CreateFontW(
        -scale_dpi(14, dpi),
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
    let small_font = CreateFontW(
        -scale_dpi(12, dpi),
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
        5,
        0,
        face.as_ptr(),
    );

    let old_font = SelectObject(mem_dc, header_font);
    SetBkMode(mem_dc, TRANSPARENT as i32);
    SetTextColor(mem_dc, rgb(241, 245, 249));

    let chevron_w = scale_dpi(28, dpi);
    let mut text_rect = RECT {
        left: scale_dpi(38, dpi),
        top: 0,
        right: width - scale_dpi(12, dpi) - chevron_w,
        bottom: layout.header_height,
    };
    let text_w = wide(&snap.headline);
    DrawTextW(
        mem_dc,
        text_w.as_ptr(),
        (text_w.len() - 1) as i32,
        &mut text_rect,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
    );

    // Drawer chevron + session count indicator on right edge of header
    SetTextColor(mem_dc, rgb(148, 163, 184));
    let mut chev_rect = RECT {
        left: width - scale_dpi(12, dpi) - chevron_w,
        top: 0,
        right: width - scale_dpi(12, dpi),
        bottom: layout.header_height,
    };
    let chev_text = if expanded {
        "▲".to_string()
    } else if snap.sessions.len() > 1 {
        format!("{}▾", snap.sessions.len())
    } else {
        "▾".to_string()
    };
    let chev_w = wide(&chev_text);
    DrawTextW(
        mem_dc,
        chev_w.as_ptr(),
        (chev_w.len() - 1) as i32,
        &mut chev_rect,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );

    // Render expanded multi-session drawer rows + clickable [Approve] / [Deny] / [Jump] buttons
    if expanded {
        let sep_pen = CreatePen(PS_SOLID, 1, rgb(32, 39, 52));
        SelectObject(mem_dc, sep_pen);
        MoveToEx(
            mem_dc,
            scale_dpi(14, dpi),
            layout.header_height,
            std::ptr::null_mut(),
        );
        LineTo(mem_dc, width - scale_dpi(14, dpi), layout.header_height);

        SelectObject(mem_dc, small_font);
        if layout.rows.is_empty() {
            SetTextColor(mem_dc, rgb(148, 163, 184));
            let mut empty_rc = RECT {
                left: scale_dpi(18, dpi),
                top: layout.header_height + scale_dpi(6, dpi),
                right: width - scale_dpi(18, dpi),
                bottom: height - scale_dpi(8, dpi),
            };
            let msg = wide("No active agent sessions");
            DrawTextW(
                mem_dc,
                msg.as_ptr(),
                (msg.len() - 1) as i32,
                &mut empty_rc,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
        } else {
            for (i, row) in layout.rows.iter().enumerate() {
                if i > 0 {
                    SelectObject(mem_dc, sep_pen);
                    MoveToEx(
                        mem_dc,
                        row.row_rect.left,
                        row.row_rect.top,
                        std::ptr::null_mut(),
                    );
                    LineTo(mem_dc, row.row_rect.right, row.row_rect.top);
                }

                let (row_dot_rgb, _) = state_colors(row.session.state, tick);
                let rd_size = scale_dpi(8, dpi);
                let rd_x = row.row_rect.left + scale_dpi(4, dpi);
                let rd_y = (row.row_rect.top + row.row_rect.bottom - rd_size) / 2;
                let rd_brush = CreateSolidBrush(row_dot_rgb);
                let rd_pen = CreatePen(PS_SOLID, 1, row_dot_rgb);
                SelectObject(mem_dc, rd_brush);
                SelectObject(mem_dc, rd_pen);
                Ellipse(mem_dc, rd_x, rd_y, rd_x + rd_size, rd_y + rd_size);
                DeleteObject(rd_brush);
                DeleteObject(rd_pen);

                let detail = row
                    .session
                    .msg
                    .as_deref()
                    .or(row.session.tool.as_deref())
                    .unwrap_or("-");
                let repo_part = row
                    .session
                    .repo
                    .as_deref()
                    .map(|r| format!(" · {}", r))
                    .unwrap_or_default();
                let label = format!("{}{} · {}", row.session.agent, repo_part, detail);
                SetTextColor(mem_dc, rgb(226, 232, 240));
                let mut tr = RECT {
                    left: rd_x + rd_size + scale_dpi(8, dpi),
                    top: row.row_rect.top,
                    right: row.text_right,
                    bottom: row.row_rect.bottom,
                };
                let rw = wide(&label);
                DrawTextW(
                    mem_dc,
                    rw.as_ptr(),
                    (rw.len() - 1) as i32,
                    &mut tr,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
                );

                if let Some(btn) = row.approve_btn {
                    draw_button(
                        mem_dc,
                        btn,
                        "Approve",
                        rgb(16, 62, 38),
                        rgb(34, 197, 94),
                        rgb(134, 239, 172),
                        dpi,
                    );
                }
                if let Some(btn) = row.deny_btn {
                    draw_button(
                        mem_dc,
                        btn,
                        "Deny",
                        rgb(68, 20, 24),
                        rgb(239, 68, 68),
                        rgb(252, 165, 165),
                        dpi,
                    );
                }
                if let Some(btn) = row.jump_btn {
                    draw_button(
                        mem_dc,
                        btn,
                        "Jump",
                        rgb(24, 32, 46),
                        rgb(71, 85, 105),
                        rgb(203, 213, 225),
                        dpi,
                    );
                }
            }
        }
        DeleteObject(sep_pen);
    }

    BitBlt(hdc, 0, 0, width, height, mem_dc, 0, 0, SRCCOPY);

    SelectObject(mem_dc, old_font);
    SelectObject(mem_dc, old_brush);
    SelectObject(mem_dc, old_pen);
    SelectObject(mem_dc, old_bmp);
    DeleteObject(small_font);
    DeleteObject(header_font);
    DeleteObject(dot_pen);
    DeleteObject(dot_brush);
    DeleteObject(border_pen);
    DeleteObject(bg_brush);
    DeleteObject(mem_bmp);
    DeleteDC(mem_dc);
    EndPaint(hwnd, &ps);
}
