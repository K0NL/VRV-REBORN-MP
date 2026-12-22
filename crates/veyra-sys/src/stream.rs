//! Raw bindings to `veyra_stream.h`: a file, enhanced, as a stream of encoded
//! pictures (hand-written; keep in sync with
//! anime-app/engine/capi/include/veyra_stream.h).

use std::ffi::{c_char, c_int, c_void};

use crate::veyra_settings;

pub const VEYRA_STREAM_VERSION: u32 = 1;
pub const VEYRA_STREAM_END: c_int = 1;
pub const VEYRA_STREAM_ENOUGH: c_int = 0;
pub const VEYRA_E_FAILED: c_int = -5;

#[repr(C)]
pub struct veyra_stream {
    _private: [u8; 0],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct veyra_stream_card {
    pub struct_size: u32,
    pub nvidia: u8,
    pub device_id: u32,
    pub memory: u64,
    pub name: [c_char; 128],
    pub driver: [c_char; 64],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct veyra_stream_request {
    pub struct_size: u32,
    pub path_utf8: *const c_char,
    pub settings: veyra_settings,
    pub hevc: u8,
    pub hdr: u8,
    pub level: u32,
    pub quality: u32,
    pub most_kbps: u32,
    pub every: u32,
    pub part_s: f64,
    pub frame_s: f64,
    pub first_s: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct veyra_stream_info {
    pub struct_size: u32,
    pub source_width: u32,
    pub source_height: u32,
    pub width: u32,
    pub height: u32,
    pub rate_num: u32,
    pub rate_den: u32,
    pub multiplier: u32,
    pub hdr: u8,
    pub hardware_decode: u8,
    pub sr: u8,
    pub fg: u8,
    pub denoise: u8,
    pub nr: u8,
    pub headers_size: u32,
    pub headers: [u8; 1024],
    pub codec: [c_char; 32],
    pub memory_mb: u32,
    pub open_ms: u32,
    pub device_ms: u32,
    pub file_ms: u32,
    pub effects_ms: u32,
    pub encoder_ms: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct veyra_stream_picture {
    pub data: *const u8,
    pub size: u64,
    pub time_s: f64,
    pub part: u32,
    pub key: u8,
    pub generated: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct veyra_stream_totals {
    pub struct_size: u32,
    pub source: u64,
    pub generated: u64,
    pub held: u64,
    pub seconds: f64,
    pub seek_ms: f64,
    pub read_ms: f64,
    pub work_ms: f64,
    pub encode_ms: f64,
    pub wait_ms: f64,
    pub sink_ms: f64,
    pub memory_mb: u32,
}

pub type veyra_stream_sink = unsafe extern "C" fn(user: *mut c_void, picture: *const veyra_stream_picture) -> c_int;

unsafe extern "C" {
    pub fn veyra_stream_version() -> u32;
    pub fn veyra_stream_card_get(out: *mut veyra_stream_card) -> c_int;
    pub fn veyra_stream_open(request: *const veyra_stream_request, info: *mut veyra_stream_info, err: *mut c_char, err_size: u32) -> *mut veyra_stream;
    pub fn veyra_stream_turn(s: *mut veyra_stream, request: *const veyra_stream_request, info: *mut veyra_stream_info, err: *mut c_char, err_size: u32) -> c_int;
    pub fn veyra_stream_run(s: *mut veyra_stream, start_s: f64, sink: veyra_stream_sink, user: *mut c_void, totals: *mut veyra_stream_totals, err: *mut c_char, err_size: u32) -> c_int;
    pub fn veyra_stream_cancel(s: *mut veyra_stream);
    pub fn veyra_stream_close(s: *mut veyra_stream);
}
