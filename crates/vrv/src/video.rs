//! The native child window Veyra's engine presents into. It sits above the
//! Slint scene (z-order) inside the rectangle the player page reserves for
//! video. It never takes keyboard focus: clicks are forwarded to the app,
//! so the window keeps its shortcuts.
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateSolidBrush, HBRUSH};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

/// What the video window reports; handled on the UI thread.
#[derive(Clone, Copy, Debug)]
pub enum VideoEvent {
    Click,
    DoubleClick,
    MouseMove,
    /// The wheel turned over the picture, in notches (+ is away from you).
    Wheel(f32),
}

/// Last cursor position seen over the video (screen coords, packed x<<32|y).
static LAST_CURSOR: AtomicI64 = AtomicI64::new(i64::MIN);

/// The cursor is hidden over the video (idle while playing).
static CURSOR_HIDDEN: AtomicBool = AtomicBool::new(false);

fn cursor_packed() -> i64 {
    let mut pt = POINT::default();
    let _ = unsafe { GetCursorPos(&mut pt) };
    ((pt.x as i64) << 32) | (pt.y as u32 as i64)
}

/// Counts where the cursor is now as seen: the move Windows sends when a
/// window over the video goes away (the fullscreen controls) isn't the
/// mouse moving.
pub fn note_cursor() {
    LAST_CURSOR.store(cursor_packed(), Ordering::Relaxed);
}

fn post(e: VideoEvent) {
    // The window procedure can run inside other code (SetWindowPos etc.):
    // handle the event from the event loop instead.
    let _ = slint::invoke_from_event_loop(move || crate::on_video_event(e));
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        // Keep focus in the main window so keyboard shortcuts keep working.
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_LBUTTONUP => {
            post(VideoEvent::Click);
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK => {
            post(VideoEvent::DoubleClick);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            // Windows also sends WM_MOUSEMOVE when a window is moved/resized
            // under a still cursor. In fullscreen that formed a loop: controls
            // hide -> video resizes -> fake move -> controls show -> resize ...
            // Only real cursor movement counts.
            let packed = cursor_packed();
            if LAST_CURSOR.swap(packed, Ordering::Relaxed) != packed {
                post(VideoEvent::MouseMove);
            }
            LRESULT(0)
        }
        // Windows sends the wheel to the window under the mouse (the setting
        // "Scroll inactive windows", on by default): volume (app.rs
        // wheel_volume). 120 is a notch; touchpads send less at a time.
        WM_MOUSEWHEEL => {
            let delta = ((wp.0 >> 16) & 0xFFFF) as u16 as i16;
            post(VideoEvent::Wheel(f32::from(delta) / 120.0));
            LRESULT(0)
        }
        // Files dragged onto the picture (shell.rs). VRV's other windows
        // take drops through winit; this one is VRV's own.
        WM_DROPFILES => {
            let files = unsafe { crate::shell::hdrop_files(windows::Win32::UI::Shell::HDROP(wp.0 as *mut _)) };
            crate::shell::dropped(files);
            LRESULT(0)
        }
        // Hidden: no cursor over the picture until the mouse moves or a key
        // is pressed (the app shows it again).
        WM_SETCURSOR if CURSOR_HIDDEN.load(Ordering::Relaxed) && (lp.0 & 0xFFFF) as u32 == HTCLIENT => {
            unsafe { SetCursor(None) };
            LRESULT(1)
        }
        // Black until the engine's first frame (never stale pixels).
        WM_ERASEBKGND => {
            unsafe {
                let mut rc = windows::Win32::Foundation::RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let hdc = windows::Win32::Graphics::Gdi::HDC(wp.0 as *mut _);
                windows::Win32::Graphics::Gdi::FillRect(hdc, &rc, windows::Win32::Graphics::Gdi::HBRUSH(windows::Win32::Graphics::Gdi::GetStockObject(windows::Win32::Graphics::Gdi::BLACK_BRUSH).0));
            }
            LRESULT(1)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

pub struct VideoWindow {
    pub hwnd: HWND,
}

impl VideoWindow {
    pub fn create(parent: HWND) -> windows::core::Result<Self> {
        unsafe {
            // The Slint scene must not draw over the video child.
            let style = GetWindowLongPtrW(parent, GWL_STYLE);
            SetWindowLongPtrW(parent, GWL_STYLE, style | WS_CLIPCHILDREN.0 as isize);
            let hinstance = GetModuleHandleW(None)?;
            let class = w!("VrvRebornVideo");
            let wc = WNDCLASSW {
                style: CS_DBLCLKS,
                lpfnWndProc: Some(wndproc),
                hInstance: hinstance.into(),
                lpszClassName: class,
                hbrBackground: HBRUSH(CreateSolidBrush(windows::Win32::Foundation::COLORREF(0)).0),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                ..Default::default()
            };
            RegisterClassW(&wc);
            let hwnd = CreateWindowExW(
                WS_EX_NOPARENTNOTIFY,
                class,
                w!("VRV video"),
                WS_CHILD | WS_CLIPSIBLINGS,
                0,
                0,
                16,
                16,
                Some(parent),
                None,
                Some(hinstance.into()),
                None,
            )?;
            // Takes files dragged onto the picture (WM_DROPFILES).
            windows::Win32::UI::Shell::DragAcceptFiles(hwnd, true);
            Ok(Self { hwnd })
        }
    }

    /// Physical client coordinates of the parent. Puts the video on top.
    pub fn place(&self, x: i32, y: i32, w: i32, h: i32, visible: bool) {
        unsafe {
            let flags = if visible { SWP_SHOWWINDOW } else { SWP_HIDEWINDOW } | SWP_NOACTIVATE;
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOP), x, y, w.max(1), h.max(1), flags);
        }
    }

    /// Hides or shows the cursor over the video. Takes effect at once when
    /// the cursor is over it (Windows only asks again on the next move).
    pub fn set_cursor_hidden(&self, hidden: bool) {
        if CURSOR_HIDDEN.swap(hidden, Ordering::Relaxed) == hidden {
            return;
        }
        unsafe {
            let mut pt = POINT::default();
            if GetCursorPos(&mut pt).is_ok() && WindowFromPoint(pt) == self.hwnd {
                let cursor = if hidden { None } else { LoadCursorW(None, IDC_ARROW).ok() };
                SetCursor(cursor);
            }
        }
    }
}
