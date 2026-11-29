//! The native child window Veyra's engine presents into. It sits above the
//! Slint scene (z-order) inside the rectangle the player page reserves for
//! video. It never takes keyboard focus: clicks are forwarded to the app,
//! so the window keeps its shortcuts.
use std::sync::atomic::{AtomicI64, Ordering};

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
}

/// Last cursor position seen over the video (screen coords, packed x<<32|y).
static LAST_CURSOR: AtomicI64 = AtomicI64::new(i64::MIN);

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
            let mut pt = POINT::default();
            let _ = unsafe { GetCursorPos(&mut pt) };
            let packed = ((pt.x as i64) << 32) | (pt.y as u32 as i64);
            if LAST_CURSOR.swap(packed, Ordering::Relaxed) != packed {
                post(VideoEvent::MouseMove);
            }
            LRESULT(0)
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

    pub fn set_cursor_hidden(&self, hidden: bool) {
        unsafe {
            let cursor = if hidden { None } else { LoadCursorW(None, IDC_ARROW).ok() };
            SetClassLongPtrW(self.hwnd, GCLP_HCURSOR, cursor.map(|c| c.0 as isize).unwrap_or(0));
        }
    }
}
