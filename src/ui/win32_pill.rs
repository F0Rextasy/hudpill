use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{anyhow, Result};
use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreatePen, CreateRoundRectRgn, CreateSolidBrush, DeleteObject,
    DrawTextW, Ellipse, EndPaint, FillRect, InvalidateRect, RoundRect, SelectObject, SetBkMode,
    SetTextColor, SetWindowRgn, DT_LEFT, DT_SINGLELINE, DT_VCENTER, PAINTSTRUCT, PS_SOLID,
    TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, GetSystemMetrics, LoadCursorW,
    PostQuitMessage, RegisterClassW, SetLayeredWindowAttributes, SetTimer, ShowWindow,
    TranslateMessage, CS_HREDRAW, CS_VREDRAW, IDC_HAND, LWA_ALPHA, MSG, SM_CXSCREEN,
    SW_SHOWNOACTIVATE, WM_DESTROY, WM_LBUTTONUP, WM_PAINT, WM_RBUTTONUP, WM_TIMER, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::actions::focus_pid;
use crate::protocol::AgentState;
use crate::state::HudState;

const PILL_WIDTH: i32 = 476;
const PILL_HEIGHT: i32 = 44;
const PILL_TOP_MARGIN: i32 = 10;
const TIMER_ID: usize = 1;

struct WinUiState {
    hud: Arc<Mutex<HudState>>,
    tick: std::sync::atomic::AtomicUsize,
}

static GLOBAL_UI: OnceLock<WinUiState> = OnceLock::new();

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Launch the native Win32 topmost Dynamic Island pill window (zero Electron, zero WebView2).
pub fn run_win32_pill(state: Arc<Mutex<HudState>>) -> Result<()> {
    let _ = GLOBAL_UI.set(WinUiState {
        hud: state,
        tick: std::sync::atomic::AtomicUsize::new(0),
    });

    unsafe {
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

        let screen_w = GetSystemMetrics(SM_CXSCREEN);
        let x = (screen_w - PILL_WIDTH) / 2;

        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_NOACTIVATE,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            x,
            PILL_TOP_MARGIN,
            PILL_WIDTH,
            PILL_HEIGHT,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinstance,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            return Err(anyhow!("CreateWindowExW failed for hudpill overlay"));
        }

        let rgn = CreateRoundRectRgn(0, 0, PILL_WIDTH + 1, PILL_HEIGHT + 1, 22, 22);
        SetWindowRgn(hwnd, rgn, 1);
        SetLayeredWindowAttributes(hwnd, 0, 242, LWA_ALPHA);
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        SetTimer(hwnd, TIMER_ID, 120, None);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_TIMER => {
            if let Some(ui) = GLOBAL_UI.get() {
                ui.tick.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_LBUTTONUP => {
            if let Some(ui) = GLOBAL_UI.get() {
                if let Ok(guard) = ui.hud.lock() {
                    if let Some(pid) = guard.primary_pid() {
                        let _ = focus_pid(pid);
                    }
                }
            }
            0
        }
        WM_RBUTTONUP => {
            PostQuitMessage(0);
            0
        }
        WM_PAINT => {
            paint_pill(hwnd);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn paint_pill(hwnd: HWND) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let hdc = BeginPaint(hwnd, &mut ps);

    let (snap, tick) = match GLOBAL_UI.get() {
        Some(ui) => {
            let s = ui
                .hud
                .lock()
                .map(|g| g.snapshot())
                .unwrap_or_else(|_| HudState::default().snapshot());
            (s, ui.tick.load(std::sync::atomic::Ordering::Relaxed))
        }
        None => (HudState::default().snapshot(), 0),
    };

    let (dot_rgb, border_rgb) = match snap.primary_state {
        AgentState::NeedsApproval => {
            if (tick / 3).is_multiple_of(2) {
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

    let bg_brush = CreateSolidBrush(rgb(15, 19, 26));
    let full = RECT {
        left: 0,
        top: 0,
        right: PILL_WIDTH,
        bottom: PILL_HEIGHT,
    };
    FillRect(hdc, &full, bg_brush);

    let border_pen = CreatePen(PS_SOLID, 2, border_rgb);
    let old_pen = SelectObject(hdc, border_pen);
    let old_brush = SelectObject(hdc, bg_brush);
    RoundRect(hdc, 1, 1, PILL_WIDTH - 1, PILL_HEIGHT - 1, 20, 20);

    // Status dot
    let dot_brush = CreateSolidBrush(dot_rgb);
    let dot_pen = CreatePen(PS_SOLID, 1, dot_rgb);
    SelectObject(hdc, dot_brush);
    SelectObject(hdc, dot_pen);
    Ellipse(hdc, 16, 16, 28, 28);

    // Crisp UI text
    let face = wide("Segoe UI");
    let font = CreateFontW(16, 0, 0, 0, 600, 0, 0, 0, 0, 0, 0, 5, 0, face.as_ptr());
    let old_font = SelectObject(hdc, font);
    SetBkMode(hdc, TRANSPARENT as i32);
    SetTextColor(hdc, rgb(241, 245, 249));

    let mut text_rect = RECT {
        left: 38,
        top: 0,
        right: PILL_WIDTH - 14,
        bottom: PILL_HEIGHT,
    };
    let text_w = wide(&snap.headline);
    DrawTextW(
        hdc,
        text_w.as_ptr(),
        (text_w.len() - 1) as i32,
        &mut text_rect,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE,
    );

    SelectObject(hdc, old_font);
    SelectObject(hdc, old_brush);
    SelectObject(hdc, old_pen);
    DeleteObject(font);
    DeleteObject(dot_pen);
    DeleteObject(dot_brush);
    DeleteObject(border_pen);
    DeleteObject(bg_brush);
    EndPaint(hwnd, &ps);
}
