//! Seek-bar previews. Frames come from `player::Thumbs` (its own file handle
//! and a small CPU decoder, keyframe accuracy) on a worker thread, and show in
//! a small layered popup above the seek bar: the video is a native child
//! window, and Slint content cannot draw over it. The time under the mouse is
//! already shown by the player's time label.
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, ClientToScreen, CreateCompatibleDC,
    CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

/// Seconds per cache slot: the mouse within the same 2 s reuses a frame.
const SLOT_S: f64 = 2.0;
/// Frames kept (each about 120-250 KB at 224 px wide).
const CACHE: usize = 64;
/// Picture width in logical pixels; the height follows the video's shape.
const WIDTH: f32 = 224.0;
/// Close the decoder after this long without a hover: it holds a file handle
/// and decoder memory (~80 MB for 1080p 10-bit HEVC, all returned on close).
/// The cache of pictures stays.
const IDLE: Duration = Duration::from_secs(15);
/// Theme.line-hover, the border round the picture.
const BORDER: [u8; 3] = [0x31, 0x40, 0x6a];

pub struct Frame {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

// ---------------------------------------------------------------- worker

struct Shared {
    /// Latest request only (slot, seconds, width): older ones are dropped
    /// while the mouse moves.
    want: Option<(i64, f64, u32)>,
    stop: bool,
}

struct Worker {
    shared: Arc<(Mutex<Shared>, Condvar)>,
}

impl Worker {
    fn start(file: String, generation: u64) -> Self {
        let shared = Arc::new((Mutex::new(Shared { want: None, stop: false }), Condvar::new()));
        let inner = shared.clone();
        let _ = std::thread::Builder::new().name("vrv-preview".into()).spawn(move || {
            // Opened on the first request, off the UI thread (probing a file
            // on a hard disk can take a moment).
            let mut thumbs: Option<player::Thumbs> = None;
            let mut opened = false;
            loop {
                let (slot, at, w) = {
                    let (lock, cv) = &*inner;
                    let mut g = lock.lock().unwrap();
                    while g.want.is_none() && !g.stop {
                        g = cv.wait(g).unwrap();
                    }
                    if g.stop {
                        return;
                    }
                    g.want.take().unwrap()
                };
                if !opened {
                    opened = true;
                    thumbs = player::Thumbs::open(&file);
                }
                let frame = thumbs.as_mut().and_then(|t| {
                    let h = (((w as f64 / t.aspect).round() as u32).max(2)) & !1;
                    t.frame(at, w, h).map(|rgba| Frame { w, h, rgba })
                });
                let _ = slint::invoke_from_event_loop(move || crate::app::on_preview_frame(generation, slot, frame));
            }
        });
        Self { shared }
    }

    fn request(&self, slot: i64, at: f64, w: u32) {
        let (lock, cv) = &*self.shared;
        lock.lock().unwrap().want = Some((slot, at, w));
        cv.notify_one();
    }
}

impl Drop for Worker {
    /// The thread finishes a decode in progress, then exits and closes the file.
    fn drop(&mut self) {
        let (lock, cv) = &*self.shared;
        lock.lock().unwrap().stop = true;
        cv.notify_one();
    }
}

// ---------------------------------------------------------------- popup

unsafe extern "system" fn popup_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

/// Click-through, never activated, owned by the main window (so it stays
/// above it, fullscreen too, and never above other apps).
struct Popup {
    hwnd: HWND,
    /// Size on screen (physical px) of what it shows.
    size: (i32, i32),
}

impl Popup {
    fn create(owner: HWND) -> Option<Self> {
        unsafe {
            let hinstance = GetModuleHandleW(None).ok()?;
            let class = w!("VrvRebornPreview");
            let wc = WNDCLASSW { lpfnWndProc: Some(popup_proc), hInstance: hinstance.into(), lpszClassName: class, ..Default::default() };
            RegisterClassW(&wc);
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class,
                w!("VRV preview"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                Some(owner),
                None,
                Some(hinstance.into()),
                None,
            )
            .ok()?;
            Some(Self { hwnd, size: (0, 0) })
        }
    }

    /// Draws the picture with a rounded border and shows it at (x, y), screen px.
    /// Returns the premultiplied BGRA pixels drawn (for test runs).
    fn render(&mut self, f: &Frame, x: i32, y: i32, scale: f32, keep: bool) -> Option<Vec<u8>> {
        let border = ((2.0 * scale).round() as i32).max(1);
        let radius = 8.0 * scale;
        let (w, h) = (f.w as i32 + 2 * border, f.h as i32 + 2 * border);
        let px = paint(f, w, h, border, radius);
        unsafe {
            let screen = GetDC(None);
            let mem = CreateCompatibleDC(Some(screen));
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h, // top-down
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            if let Ok(dib) = CreateDIBSection(Some(mem), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
                if !bits.is_null() {
                    std::ptr::copy_nonoverlapping(px.as_ptr(), bits as *mut u8, px.len());
                    let old = SelectObject(mem, dib.into());
                    let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
                    let (dst, size, src) = (POINT { x, y }, SIZE { cx: w, cy: h }, POINT::default());
                    let _ = UpdateLayeredWindow(self.hwnd, Some(screen), Some(&dst), Some(&size), Some(mem), Some(&src), COLORREF(0), Some(&blend), ULW_ALPHA);
                    SelectObject(mem, old);
                    self.size = (w, h);
                }
                let _ = DeleteObject(dib.into());
            }
            let _ = DeleteDC(mem);
            ReleaseDC(None, screen);
            // On top: in fullscreen the controls' own window is under it.
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOP), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
        keep.then_some(px)
    }

    fn move_to(&self, x: i32, y: i32) {
        unsafe {
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOP), x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
    }

    fn hide(&self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }
}

/// Coverage (0..1) of a rounded rectangle at a pixel centre, 1 px antialiasing.
fn coverage(cx: f32, cy: f32, w: f32, h: f32, r: f32) -> f32 {
    let qx = (cx - w / 2.0).abs() - (w / 2.0 - r);
    let qy = (cy - h / 2.0).abs() - (h / 2.0 - r);
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - r;
    (0.5 - outside).clamp(0.0, 1.0)
}

/// Premultiplied BGRA: the frame inside a `border`-wide rounded frame.
fn paint(f: &Frame, w: i32, h: i32, border: i32, radius: f32) -> Vec<u8> {
    let mut px = vec![0u8; (w * h * 4) as usize];
    let inner_r = (radius - border as f32).max(0.0);
    for y in 0..h {
        for x in 0..w {
            let (cx, cy) = (x as f32 + 0.5, y as f32 + 0.5);
            let alpha = coverage(cx, cy, w as f32, h as f32, radius);
            if alpha <= 0.0 {
                continue;
            }
            let (ix, iy) = (x - border, y - border);
            let inside = ix >= 0 && iy >= 0 && ix < f.w as i32 && iy < f.h as i32;
            let pic = if inside { coverage(cx - border as f32, cy - border as f32, f.w as f32, f.h as f32, inner_r) } else { 0.0 };
            let j = if inside { ((iy as u32 * f.w + ix as u32) * 4) as usize } else { 0 };
            let mut rgb = [0f32; 3];
            for c in 0..3 {
                let p = if inside { f.rgba[j + c] as f32 } else { 0.0 };
                rgb[c] = p * pic + BORDER[c] as f32 * (1.0 - pic);
            }
            let i = ((y * w + x) * 4) as usize;
            px[i] = (rgb[2] * alpha).round() as u8;
            px[i + 1] = (rgb[1] * alpha).round() as u8;
            px[i + 2] = (rgb[0] * alpha).round() as u8;
            px[i + 3] = (alpha * 255.0).round() as u8;
        }
    }
    px
}

// ---------------------------------------------------------------- state

#[derive(Default)]
pub struct Preview {
    popup: Option<Popup>,
    worker: Option<Worker>,
    owner: HWND,
    file: String,
    /// Bumped per file: frames from an older file's worker are dropped.
    generation: u64,
    cache: HashMap<i64, Rc<Frame>>,
    order: VecDeque<i64>,
    hovering: bool,
    want: i64,
    shown: Option<i64>,
    /// Physical client px: the mouse x and the seek bar's top.
    at: (f32, f32),
    scale: f32,
    last_hover: Option<Instant>,
    /// Test runs: the last drawn picture (premultiplied BGRA) and its screen rect.
    pub test_keep: bool,
    pub test_last: Option<(Vec<u8>, RECT)>,
}

impl Preview {
    /// The mouse is over the seek bar at `t` seconds; `x` and `bar_top` are
    /// physical client pixels of `owner`: the main window, or in fullscreen
    /// the controls' own window (the popup belongs to the main window).
    pub fn hover(&mut self, owner: HWND, file: &str, t: f64, x: f32, bar_top: f32, scale: f32) {
        if self.file != file {
            self.reset();
            self.file = file.to_string();
            self.generation += 1;
        }
        if self.popup.is_none() {
            self.popup = Popup::create(unsafe { GetAncestor(owner, GA_ROOTOWNER) });
        }
        self.owner = owner;
        self.hovering = true;
        self.at = (x, bar_top);
        self.scale = scale;
        self.last_hover = Some(Instant::now());
        let slot = (t.max(0.0) / SLOT_S).floor() as i64;
        self.want = slot;
        let width = ((WIDTH * scale).round() as u32).max(2) & !1;
        if let Some(f) = self.cache.get(&slot).filter(|f| f.w == width).cloned() {
            self.show(slot, &f);
            return;
        }
        // Keep the last picture under the mouse until the new one arrives.
        if self.shown.is_some() {
            if let Some(p) = &self.popup {
                let (x, y) = self.place(p.size);
                p.move_to(x, y);
            }
        }
        let generation = self.generation;
        let file = self.file.clone();
        self.worker.get_or_insert_with(|| Worker::start(file, generation)).request(slot, t.max(0.0), width);
    }

    /// A decoded frame arrived from the worker.
    pub fn frame(&mut self, generation: u64, slot: i64, frame: Option<Frame>) {
        if generation != self.generation {
            return;
        }
        let Some(f) = frame else { return };
        let f = Rc::new(f);
        if self.cache.insert(slot, f.clone()).is_none() {
            self.order.push_back(slot);
        }
        while self.order.len() > CACHE {
            if let Some(old) = self.order.pop_front() {
                self.cache.remove(&old);
            }
        }
        // The wanted one, or anything while nothing is up yet.
        if self.hovering && (slot == self.want || self.shown.is_none()) {
            self.show(slot, &f);
        }
    }

    pub fn hide(&mut self) {
        self.hovering = false;
        self.shown = None;
        if let Some(p) = &self.popup {
            p.hide();
        }
    }

    /// New file or playback stopped: hide, stop the decoder, forget frames.
    pub fn reset(&mut self) {
        self.hide();
        self.worker = None;
        self.cache.clear();
        self.order.clear();
        self.file.clear();
    }

    /// From the app's tick: close an idle decoder.
    pub fn idle(&mut self) {
        if self.worker.is_some() && !self.hovering && self.last_hover.is_some_and(|t| t.elapsed() > IDLE) {
            self.worker = None;
        }
    }

    fn show(&mut self, slot: i64, f: &Frame) {
        let border = ((2.0 * self.scale).round() as i32).max(1);
        let size = (f.w as i32 + 2 * border, f.h as i32 + 2 * border);
        let (x, y) = self.place(size);
        let keep = self.test_keep;
        let Some(p) = self.popup.as_mut() else { return };
        if let Some(px) = p.render(f, x, y, self.scale, keep) {
            self.test_last = Some((px, RECT { left: x, top: y, right: x + size.0, bottom: y + size.1 }));
        }
        self.shown = Some(slot);
    }

    /// Screen position of a popup `size` px big: centred on the mouse, kept
    /// inside the window, its bottom a little above the seek bar.
    fn place(&self, size: (i32, i32)) -> (i32, i32) {
        let gap = (8.0 * self.scale).round() as i32;
        let margin = (6.0 * self.scale).round() as i32;
        let mut client = RECT::default();
        unsafe {
            let _ = GetClientRect(self.owner, &mut client);
        }
        let max_x = (client.right - size.0 - margin).max(margin);
        let x = ((self.at.0.round() as i32) - size.0 / 2).clamp(margin, max_x);
        let y = self.at.1.round() as i32 - gap - size.1;
        let mut pt = POINT { x, y };
        unsafe {
            let _ = ClientToScreen(self.owner, &mut pt);
        }
        (pt.x, pt.y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounded_frame() {
        let f = Frame { w: 20, h: 10, rgba: vec![200; 20 * 10 * 4] };
        let (w, h) = (24, 14);
        let px = paint(&f, w, h, 2, 6.0);
        let at = |x: i32, y: i32| &px[((y * w + x) * 4) as usize..((y * w + x) * 4 + 4) as usize];
        // Corner outside the rounding: transparent.
        assert_eq!(at(0, 0), &[0, 0, 0, 0]);
        // Middle of the top edge: the border colour, opaque (BGRA).
        assert_eq!(at(12, 0), &[BORDER[2], BORDER[1], BORDER[0], 255]);
        // Centre: the picture, opaque.
        assert_eq!(at(12, 7), &[200, 200, 200, 255]);
        // Premultiplied everywhere: no channel above alpha.
        assert!(px.chunks(4).all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]));
    }
}
