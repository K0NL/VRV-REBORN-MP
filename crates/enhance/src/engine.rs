//! The engine's streams (veyra_stream.h), safe to use.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::Path;

use veyra_sys as sys;
use veyra_sys::stream as raw;

fn text(b: &[c_char]) -> String {
    // SAFETY: the bridge ends every text it writes with a 0 inside the buffer,
    // and ours start out zeroed.
    unsafe { CStr::from_ptr(b.as_ptr()) }.to_string_lossy().trim().to_string()
}

pub struct Card {
    pub nvidia: bool,
    pub name: String,
    pub driver: String,
    pub device: u32,
    pub memory: u64,
}

pub fn card() -> Option<Card> {
    // SAFETY: plain numbers and texts, for which zeros are fine.
    let mut c: raw::veyra_stream_card = unsafe { std::mem::zeroed() };
    c.struct_size = size_of_val(&c) as u32;
    // SAFETY: a valid place to write to, of the size it says.
    (unsafe { raw::veyra_stream_card_get(&mut c) } == sys::VEYRA_OK).then(|| Card { nvidia: c.nvidia != 0, name: text(&c.name), driver: text(&c.driver), device: c.device_id, memory: c.memory })
}

/// The files the effects need, as far as they're installed.
pub fn parts() -> Option<sys::veyra_runtime_info> {
    let mut r = sys::veyra_runtime_info::default();
    // SAFETY: the same.
    (unsafe { sys::veyra_runtime_info_get(&mut r) } == sys::VEYRA_OK).then_some(r)
}

pub fn log_to(path: &Path) {
    if let Some(p) = path.to_str().and_then(|p| CString::new(p).ok()) {
        // SAFETY: a text that ends with a 0.
        unsafe { sys::veyra_log_open(p.as_ptr()) };
    }
}

pub fn flush_log() {
    // SAFETY: no arguments.
    unsafe { sys::veyra_log_flush() };
}

pub struct Wish<'a> {
    pub file: &'a str,
    pub settings: sys::veyra_settings,
    pub hevc: bool,
    pub hdr: bool,
    pub level: u32,
    pub quality: u32,
    pub kbps: u32,
    pub every: u32,
    /// Seconds a part, seconds a picture (0: unknown), when the first is shown.
    pub part: f64,
    pub frame: f64,
    pub first: f64,
}

pub struct Picture<'a> {
    pub data: &'a [u8],
    pub time: f64,
    pub part: u32,
    pub key: bool,
}

pub struct Stream {
    raw: *mut raw::veyra_stream,
    pub info: raw::veyra_stream_info,
}

/// Lets another thread end a run.
#[derive(Clone, Copy)]
pub struct Stopper(*mut raw::veyra_stream);

// SAFETY: veyra_stream_cancel only sets a flag, from any thread; streams live
// until the program ends (Stream has no Drop).
unsafe impl Send for Stopper {}

impl Stopper {
    pub fn stop(self) {
        // SAFETY: see above.
        unsafe { raw::veyra_stream_cancel(self.0) }
    }
}

impl Wish<'_> {
    fn raw(&self, path: &CStr) -> raw::veyra_stream_request {
        raw::veyra_stream_request {
            struct_size: size_of::<raw::veyra_stream_request>() as u32,
            path_utf8: path.as_ptr(),
            settings: self.settings,
            hevc: self.hevc as u8,
            hdr: self.hdr as u8,
            level: self.level,
            quality: self.quality,
            most_kbps: self.kbps,
            every: self.every,
            part_s: self.part,
            frame_s: self.frame,
            first_s: self.first,
        }
    }
}

fn no_info() -> raw::veyra_stream_info {
    // SAFETY: numbers and texts, for which zeros are fine.
    let mut info: raw::veyra_stream_info = unsafe { std::mem::zeroed() };
    info.struct_size = size_of_val(&info) as u32;
    info
}

impl Stream {
    pub fn open(w: &Wish) -> Result<Stream, String> {
        // SAFETY: no arguments.
        if unsafe { raw::veyra_stream_version() } != raw::VEYRA_STREAM_VERSION {
            return Err("vrv-enhance and veyra_capi.dll are of different versions".into());
        }
        let path = CString::new(w.file).map_err(|_| "the file's name has a 0 in it")?;
        let (mut info, mut why) = (no_info(), [0; 512]);
        // SAFETY: everything lives until it returns, and the sizes are right.
        let s = unsafe { raw::veyra_stream_open(&w.raw(&path), &mut info, why.as_mut_ptr(), why.len() as u32) };
        if s.is_null() { Err(text(&why)) } else { Ok(Stream { raw: s, info }) }
    }

    /// To another file, or other effects. After an error it's of no use.
    pub fn turn(&mut self, w: &Wish) -> Result<(), String> {
        let path = CString::new(w.file).map_err(|_| "the file's name has a 0 in it")?;
        let (mut info, mut why) = (no_info(), [0; 512]);
        // SAFETY: the same, and the stream is open.
        let r = unsafe { raw::veyra_stream_turn(self.raw, &w.raw(&path), &mut info, why.as_mut_ptr(), why.len() as u32) };
        if r != sys::VEYRA_OK {
            return Err(text(&why));
        }
        self.info = info;
        Ok(())
    }

    pub fn stopper(&self) -> Stopper {
        Stopper(self.raw)
    }

    pub fn headers(&self) -> &[u8] {
        &self.info.headers[..(self.info.headers_size as usize).min(self.info.headers.len())]
    }

    /// Pictures from `start` seconds on, until `take` says false. True: that
    /// was all, to the file's end.
    pub fn run(&mut self, start: f64, mut take: impl FnMut(Picture) -> bool) -> (Result<bool, String>, raw::veyra_stream_totals) {
        unsafe extern "C" fn sink<F: FnMut(Picture) -> bool>(user: *mut c_void, p: *const raw::veyra_stream_picture) -> c_int {
            // SAFETY: `user` is the closure below, which outlives the run, and
            // the picture is valid until this returns.
            let (take, p) = unsafe { (&mut *user.cast::<F>(), &*p) };
            let data = unsafe { std::slice::from_raw_parts(p.data, p.size as usize) };
            // A panic must not run through the engine.
            let go = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| take(Picture { data, time: p.time_s, part: p.part, key: p.key != 0 })));
            c_int::from(!go.unwrap_or(false))
        }
        fn sink_of<F: FnMut(Picture) -> bool>(_: &F) -> raw::veyra_stream_sink {
            sink::<F>
        }
        let mut totals = raw::veyra_stream_totals { struct_size: size_of::<raw::veyra_stream_totals>() as u32, ..Default::default() };
        let mut why = [0; 512];
        let f = sink_of(&take);
        // SAFETY: the stream is open; the rest lives until it returns.
        let r = unsafe { raw::veyra_stream_run(self.raw, start, f, (&raw mut take).cast(), &mut totals, why.as_mut_ptr(), why.len() as u32) };
        let r = match r {
            raw::VEYRA_STREAM_END => Ok(true),
            raw::VEYRA_STREAM_ENOUGH => Ok(false),
            raw::VEYRA_E_FAILED => Err(text(&why)),
            n => Err(format!("the engine answered {n}")),
        };
        (r, totals)
    }
}
