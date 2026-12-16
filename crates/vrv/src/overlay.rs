//! The fullscreen controls (ui/bar.slint): a see-through window of their own
//! over the bottom of the video. The video keeps the whole screen; Windows
//! blends the two while the controls show and gives the video the screen to
//! itself again once they hide.
//!
//! The window is owned by the main window, so it stays above it and off the
//! taskbar, and it is never activated: a click on it leaves the keyboard (and
//! with it the shortcuts) with the main window, which stays the foreground
//! fullscreen window, so the taskbar stays hidden too.
use std::cell::Cell;
use std::sync::atomic::{AtomicIsize, Ordering};

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::ComponentHandle;
use slint::winit_030::winit::dpi::{PhysicalPosition, PhysicalSize};
use slint::winit_030::winit::platform::windows::WindowAttributesExtWindows;
use slint::winit_030::winit::window::WindowAttributes;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::ControlsWindow;

thread_local! {
    /// While the controls window is being made: its owner and first place
    /// (screen pixels), for the backend's window attributes hook.
    static MAKING: Cell<Option<(isize, RECT)>> = const { Cell::new(None) };
}

/// winit's window procedure, which ours hands everything else to.
static WINIT_PROC: AtomicIsize = AtomicIsize::new(0);

/// For `BackendSelector::with_winit_window_attributes_hook`: the controls
/// window is owned by the main window, off the taskbar, starts where it will
/// show (so on that monitor, at its scale) and shows without being
/// activated. Every other window stays as Slint makes it, except in a test
/// run with VRV_TEST_QUIET set: then it shows without being activated too,
/// so what you type stays in the window you're using (an active window gets
/// keys even when it's disabled and behind the others).
pub fn window_attributes(a: WindowAttributes) -> WindowAttributes {
    match MAKING.get() {
        Some((owner, r)) => a
            .with_owner_window(owner)
            .with_skip_taskbar(true)
            .with_active(false)
            .with_decorations(false)
            .with_position(PhysicalPosition::new(r.left, r.top))
            .with_inner_size(PhysicalSize::new((r.right - r.left).max(1) as u32, (r.bottom - r.top).max(1) as u32)),
        None if std::env::var_os("VRV_TEST_QUIET").is_some() => a.with_active(false),
        None => a,
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // A click works the controls without activating their window.
    if msg == WM_MOUSEACTIVATE {
        return LRESULT(MA_NOACTIVATE as isize);
    }
    let prev: WNDPROC = unsafe { std::mem::transmute::<isize, WNDPROC>(WINIT_PROC.load(Ordering::Relaxed)) };
    unsafe { CallWindowProcW(prev, hwnd, msg, wp, lp) }
}

pub struct Overlay {
    pub ui: ControlsWindow,
    hwnd: Option<HWND>,
    shown: bool,
}

impl Overlay {
    /// Makes the window (hidden), owned by `owner`, for the screen
    /// rectangle `at`.
    pub fn new(owner: HWND, at: RECT) -> Option<Self> {
        MAKING.set(Some((owner.0 as isize, at)));
        let ui = ControlsWindow::new().ok();
        // The window adapter, made with these attributes, comes with the
        // component; asking for the window makes sure it exists by now.
        if let Some(u) = &ui {
            let _ = u.window().scale_factor();
        }
        MAKING.set(None);
        Some(Self { ui: ui?, hwnd: None, shown: false })
    }

    pub fn shown(&self) -> bool {
        self.shown
    }

    /// The native window, once it exists.
    pub fn hwnd(&self) -> Option<HWND> {
        self.hwnd
    }

    /// Shows the controls over `at` (screen pixels).
    pub fn show(&mut self, at: RECT) {
        self.place(at);
        if !self.shown {
            self.shown = true;
            let _ = self.ui.show();
        }
    }

    pub fn hide(&mut self) {
        if self.shown {
            self.shown = false;
            let _ = self.ui.hide();
        }
    }

    /// Moves the window over `at` (screen pixels), shown or not.
    pub fn place(&self, at: RECT) {
        let (w, h) = ((at.right - at.left).max(1), (at.bottom - at.top).max(1));
        let Some(hwnd) = self.hwnd else {
            // Not made yet: where Slint makes it.
            self.ui.window().set_position(slint::PhysicalPosition::new(at.left, at.top));
            self.ui.window().set_size(slint::PhysicalSize::new(w as u32, h as u32));
            return;
        };
        unsafe {
            // Moving onto a monitor of another scale makes winit resize the
            // window as it arrives: once more then.
            for _ in 0..2 {
                let _ = SetWindowPos(hwnd, None, at.left, at.top, w, h, SWP_NOACTIVATE | SWP_NOZORDER);
                let mut r = RECT::default();
                if GetWindowRect(hwnd, &mut r).is_err() || r == at {
                    break;
                }
            }
        }
    }

    /// Takes the native window once Slint has made it (the first show only
    /// asks for it) and keeps clicks from activating it. Whether it exists.
    pub fn attach(&mut self) -> bool {
        if self.hwnd.is_some() {
            return true;
        }
        let Ok(RawWindowHandle::Win32(h)) = self.ui.window().window_handle().window_handle().map(|h| h.as_raw()) else {
            return false;
        };
        let hwnd = HWND(h.hwnd.get() as *mut _);
        unsafe {
            let prev = SetWindowLongPtrW(hwnd, GWLP_WNDPROC, wndproc as *const () as isize);
            WINIT_PROC.store(prev, Ordering::Relaxed);
        }
        self.hwnd = Some(hwnd);
        true
    }

    /// The cursor is over the controls themselves (not the fade above them).
    pub fn cursor_over_controls(&self) -> bool {
        let Some(hwnd) = self.hwnd.filter(|_| self.shown) else { return false };
        let mut r = RECT::default();
        let mut pt = POINT::default();
        unsafe {
            if GetWindowRect(hwnd, &mut r).is_err() || GetCursorPos(&mut pt).is_err() {
                return false;
            }
        }
        let top = r.bottom - (self.ui.get_controls_height() * self.ui.window().scale_factor()).round() as i32;
        pt.x >= r.left && pt.x < r.right && pt.y >= top && pt.y < r.bottom
    }
}
