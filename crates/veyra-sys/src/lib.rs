//! Raw bindings to `veyra_capi.h` (hand-written; keep in sync with
//! anime-app/engine/capi/include/veyra_capi.h). The C side checks
//! `struct_size`, so a layout mismatch fails loudly with `VEYRA_E_ARG`.
#![allow(non_camel_case_types)]

use std::ffi::{c_char, c_int, c_void};

/// A file, enhanced, as a stream (veyra_stream.h).
pub mod stream;

pub const VEYRA_CAPI_VERSION: u32 = 10;

pub const VEYRA_OK: c_int = 0;
pub const VEYRA_E_ARG: c_int = -1;
pub const VEYRA_E_INVALID: c_int = -2;
pub const VEYRA_E_REJECTED: c_int = -3;
pub const VEYRA_E_EXCEPTION: c_int = -4;

pub const VEYRA_FG_DLSS: u32 = 0;
pub const VEYRA_FG_XESS: u32 = 1;
pub const VEYRA_FG_FSR: u32 = 2;
pub const VEYRA_FG_FSR4: u32 = 3;
pub const VEYRA_FG_VFG: u32 = 4;
pub const VEYRA_FG_ANR: u32 = 5;
pub const VEYRA_FG_AMD_FRC: u32 = 6;
pub const VEYRA_FG_RIFE: u32 = 7;

pub const VEYRA_SR_QHD: u32 = 0;
pub const VEYRA_SR_4K: u32 = 1;
pub const VEYRA_SR_8K: u32 = 2;
pub const VEYRA_SR_5K: u32 = 3;
pub const VEYRA_SR_6K: u32 = 4;
pub const VEYRA_SR_7K: u32 = 5;

pub const VEYRA_T_EMPTY: u32 = 0;
pub const VEYRA_T_OPENING: u32 = 1;
pub const VEYRA_T_PLAYING: u32 = 2;
pub const VEYRA_T_PAUSED: u32 = 3;
pub const VEYRA_T_ENDED: u32 = 4;
pub const VEYRA_T_STOPPING: u32 = 5;
pub const VEYRA_T_FAILED: u32 = 6;

#[repr(C)]
pub struct veyra_engine {
    _private: [u8; 0],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct veyra_settings {
    pub struct_size: u32,
    pub sr: u8,
    pub sr_target: u32,
    pub video_sr_quality: u32,
    pub dlss_sr_model: u32,
    pub dual_sr: u8,
    pub dual_sr_target: u32,
    pub dual_sr_quality: u32,
    pub sr_prescale: u32,
    pub smart_sr: u8,
    pub video_denoise: u8,
    pub denoise_luma: f32,
    pub denoise_chroma: f32,
    pub nr: u8,
    pub video_hdr: u8,
    pub multiplier: u32,
    pub fg_backend: u32,
    pub vfg_quality: u32,
    pub fg_adaptive: u8,
    pub pacing_repair: u8,
    pub flow_quality: u32,
    pub fg_motion_refine: u8,
    pub content_rate: u32,
    pub subtitle_hold: u8,
    pub hud_protect: u32,
    pub audio_sync: u32,
    pub audio_offset_ms: i32,
    // v5: anti-aliasing
    pub aa: u8,
    pub aa_method: u32,
    pub aa_quality: u32,
    pub aa_mlaa_threshold: f32,
    pub aa_mlaa_strength: f32,
    pub aa_temporal: u32,
    // v6: debanding 0 off, 1 low, 2 medium, 3 high
    pub deband: u32,
    // v8: Veyra 2.2.3 controls
    pub vsr_strength: u32,
    pub nis_sharpness: u32,
    pub vfg_flow_resolution: u32,
    pub vfg_high_flow_resolution: u32,
    pub fg_border_guard: u8,
    pub fg_anti_flicker: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct veyra_snapshot {
    pub struct_size: u32,
    pub transport: u32,
    pub session_id: u64,
    pub position_s: f64,
    pub duration_s: f64,
    pub fps: f64,
    pub nominal_source_fps: f64,
    pub playback_speed: f64,
    pub source_width: u32,
    pub source_height: u32,
    pub source_hdr: u8,
    pub running: u8,
    pub failed: u8,
    pub gpu_failed: u8,
    pub applying: u8,
    pub sr_active: u8,
    pub nr_active: u8,
    pub fg_active: u8,
    pub video_hdr_active: u8,
    pub smart_sr_active: u8,
    pub preview_fg_multiplier: u32,
    pub content_fps: i32,
    pub frames: u64,
    pub generated: u64,
    pub preview_skipped: u64,
    pub submission_fps: f64,
    pub submission_low1_fps: f64,
    pub late_ms: f64,
    pub late_p95_ms: f64,
    pub display_vrr: u32,
    pub display_refresh_hz: f64,
    pub fg_multi_frame_max: i32,
    pub audio_available: u8,
    pub muted: u8,
    pub volume: f32,
    pub status: [c_char; 256],
    pub backend_warning: [c_char; 256],
    pub source_hdr_label: [c_char; 32],
    pub audio_tracks: u32,
    pub selected_audio_track: i32,
    pub audio_rebuffering: u8,
    pub audio_endpoint_recovering: u8,
    pub audio_endpoint_error: i32,
    pub audio_video_waits: u64,
    // v5: variable refresh
    pub vrr_sync: u8,
    pub vrr_minimum_hz: f64,
    // v6: screenshot
    pub saved_frame_path: [c_char; 520],
    // v7: VEYRA_VRR_* bits
    pub display_vrr_flags: u32,
    // v10 (Veyra 2.2.6): source codec and input bitrates (0 until measured)
    pub source_video_codec: [c_char; 32],
    pub input_video_bps: u64,
    pub input_audio_bps: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct veyra_runtime_info {
    pub struct_size: u32,
    pub app_root: [c_char; 520],
    pub shader_dir: [c_char; 520],
    pub runtime_dir: [c_char; 520],
    pub vfg_dir: [c_char; 520],
    pub shaders_present: u8,
    pub dlss_sr: u8,
    pub dlss_fg: u8,
    pub rtx_video_sr: u8,
    pub rtx_video_hdr: u8,
    pub vfg: u8,
    pub vfx_video_sr: u8,
    // v8: nvngx_vsr.dll (VSR 1.8.3) in vfg_dir
    pub rtx_video_sr_183: u8,
}

impl Default for veyra_runtime_info {
    fn default() -> Self {
        // SAFETY: plain-old-data; all-zero is valid.
        let mut s: Self = unsafe { std::mem::zeroed() };
        s.struct_size = std::mem::size_of::<Self>() as u32;
        s
    }
}

impl Default for veyra_snapshot {
    fn default() -> Self {
        // SAFETY: plain-old-data; all-zero is a valid value for every field.
        let mut s: Self = unsafe { std::mem::zeroed() };
        s.struct_size = std::mem::size_of::<Self>() as u32;
        s
    }
}

unsafe extern "C" {
    pub fn veyra_capi_version() -> u32;
    pub fn veyra_log_open(path_utf8: *const c_char) -> c_int;
    // v8
    pub fn veyra_log_flush() -> c_int;
    pub fn veyra_runtime_info_get(out: *mut veyra_runtime_info) -> c_int;
    pub fn veyra_settings_default(out: *mut veyra_settings);
    pub fn veyra_settings_validate(s: *const veyra_settings, err: *mut c_char, err_size: u32) -> c_int;
    pub fn veyra_create() -> *mut veyra_engine;
    pub fn veyra_destroy(e: *mut veyra_engine);
    pub fn veyra_open(e: *mut veyra_engine, hwnd: *mut c_void, path_utf8: *const c_char) -> c_int;
    pub fn veyra_stop(e: *mut veyra_engine) -> c_int;
    pub fn veyra_pause(e: *mut veyra_engine, paused: c_int) -> c_int;
    pub fn veyra_seek(e: *mut veyra_engine, seconds: f64) -> c_int;
    pub fn veyra_set_playback_rate(e: *mut veyra_engine, rate: f64) -> c_int;
    pub fn veyra_set_volume(e: *mut veyra_engine, gain: f32, muted: c_int) -> c_int;
    pub fn veyra_select_audio_track(e: *mut veyra_engine, session_id: u64, stream_index: c_int) -> c_int;
    pub fn veyra_set_settings(e: *mut veyra_engine, s: *const veyra_settings) -> c_int;
    pub fn veyra_get_settings(e: *mut veyra_engine, out: *mut veyra_settings) -> c_int;
    pub fn veyra_get_snapshot(e: *mut veyra_engine, out: *mut veyra_snapshot) -> c_int;
    pub fn veyra_audio_tracks(e: *mut veyra_engine, out: *mut veyra_track_info, cap: u32, selected: *mut i32) -> c_int;
    pub fn veyra_sub_tracks(e: *mut veyra_engine, out: *mut veyra_track_info, cap: u32, selected: *mut i32, revision: *mut u64) -> c_int;
    pub fn veyra_sub_select(e: *mut veyra_engine, index: i32) -> c_int;
    pub fn veyra_sub_select_secondary(e: *mut veyra_engine, index: i32) -> c_int;
    pub fn veyra_sub_secondary(e: *mut veyra_engine) -> c_int;
    pub fn veyra_sub_add_file(e: *mut veyra_engine, path_utf8: *const c_char) -> c_int;
    /// v9: the open file's own subtitle tracks are read from `path_utf8` instead.
    pub fn veyra_sub_scan(e: *mut veyra_engine, path_utf8: *const c_char) -> c_int;
    pub fn veyra_sub_set_language(e: *mut veyra_engine, lang: *const c_char) -> c_int;
    pub fn veyra_sub_set_view(e: *mut veyra_engine, scale: f64, background: c_int, bottom_margin: c_int) -> c_int;
    pub fn veyra_sub_set_offset(e: *mut veyra_engine, offset_ms: i32) -> c_int;
    pub fn veyra_sub_tick(e: *mut veyra_engine) -> c_int;
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct veyra_track_info {
    pub struct_size: u32,
    pub stream_index: i32,
    pub embedded: u8,
    pub usable: u8,
    pub ass: u8,
    pub bitmap: u8,
    pub channels: u32,
    pub language: [c_char; 32],
    pub name: [c_char; 192],
    pub codec: [c_char; 32],
}

impl Default for veyra_track_info {
    fn default() -> Self {
        // SAFETY: plain-old-data; all-zero is valid.
        let mut s: Self = unsafe { std::mem::zeroed() };
        s.struct_size = std::mem::size_of::<Self>() as u32;
        s
    }
}

// ---- v5: presentation / G-SYNC / audio output ----------------------------

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct veyra_presentation {
    pub struct_size: u32,
    pub variable_refresh: u8,
    pub display_sync: u32,
    // v8
    pub fullscreen: u8,
}

pub const VEYRA_VRR_OK: i32 = 0;
pub const VEYRA_VRR_UNAVAILABLE: i32 = 1;
pub const VEYRA_VRR_DRIVER: i32 = 2;
pub const VEYRA_VRR_UNSAFE: i32 = 3;
pub const VEYRA_VRR_CHANGED: i32 = 4;
pub const VEYRA_VRR_VERIFICATION: i32 = 5;
pub const VEYRA_VRR_BUSY: i32 = 6;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct veyra_vrr_profile {
    pub struct_size: u32,
    pub executable: [c_char; 1024],
    pub profile_name: [c_char; 1024],
    pub exists: u8,
    pub isolated: u8,
    pub configured: u8,
    pub setting_count: u32,
    pub value: [u32; 2],
    pub local: [u8; 2],
    pub global_value: [u32; 2],
    pub global_local: [u8; 2],
    pub error: i32,
    pub driver_status: i32,
    pub changed: u8,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct veyra_audio_device {
    pub struct_size: u32,
    pub id: [c_char; 512],
    pub name: [c_char; 256],
    pub is_default: u8,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct veyra_audio_active {
    pub struct_size: u32,
    pub id: [c_char; 512],
    pub name: [c_char; 256],
    pub valid: u8,
    pub fallback: u8,
    pub downmix: u8,
    pub channels: u32,
}

macro_rules! zeroed_default {
    ($($t:ty),*) => {$(
        impl Default for $t {
            fn default() -> Self {
                // SAFETY: plain-old-data; all-zero is valid.
                let mut s: Self = unsafe { std::mem::zeroed() };
                s.struct_size = std::mem::size_of::<Self>() as u32;
                s
            }
        }
    )*};
}
zeroed_default!(veyra_vrr_profile, veyra_audio_device, veyra_audio_active);

unsafe extern "C" {
    pub fn veyra_set_presentation(e: *mut veyra_engine, p: *const veyra_presentation) -> c_int;
    pub fn veyra_get_presentation(e: *mut veyra_engine, out: *mut veyra_presentation) -> c_int;
    pub fn veyra_vrr_profile_inspect(out: *mut veyra_vrr_profile) -> c_int;
    pub fn veyra_vrr_profile_repair(expected: *const veyra_vrr_profile, out: *mut veyra_vrr_profile) -> c_int;
    pub fn veyra_vrr_profile_restore(original: *const veyra_vrr_profile, expected: *const veyra_vrr_profile, out: *mut veyra_vrr_profile) -> c_int;
    pub fn veyra_audio_outputs(out: *mut veyra_audio_device, cap: u32) -> c_int;
    pub fn veyra_set_audio_output(id_utf8: *const c_char) -> c_int;
    pub fn veyra_set_stereo_downmix(on: c_int) -> c_int;
    pub fn veyra_set_audio_leveling(mode: u32) -> c_int;
    pub fn veyra_audio_active_output(out: *mut veyra_audio_active) -> c_int;
}

// ---- v6: chapters, screenshots, seek thumbnails ---------------------------

#[repr(C)]
#[derive(Clone, Copy)]
pub struct veyra_chapter {
    pub struct_size: u32,
    pub start_s: f64,
    pub end_s: f64,
    pub title: [c_char; 256],
}
zeroed_default!(veyra_chapter);

#[repr(C)]
pub struct veyra_thumbs {
    _private: [u8; 0],
}

unsafe extern "C" {
    pub fn veyra_chapters(path_utf8: *const c_char, out: *mut veyra_chapter, cap: u32) -> c_int;
    pub fn veyra_save_frame(e: *mut veyra_engine, path_utf8: *const c_char) -> c_int;
    pub fn veyra_thumbs_open(path_utf8: *const c_char) -> *mut veyra_thumbs;
    pub fn veyra_thumbs_get(t: *mut veyra_thumbs, seconds: f64, w: u32, h: u32, out_rgba: *mut u8) -> c_int;
    pub fn veyra_thumbs_info(t: *mut veyra_thumbs, width: *mut u32, height: *mut u32, display_aspect: *mut f64) -> c_int;
    pub fn veyra_thumbs_close(t: *mut veyra_thumbs);
}

// ---- v8: GPU scheduling priority ------------------------------------------

pub const VEYRA_GPU_NORMAL: u32 = 2;
pub const VEYRA_GPU_HIGH: u32 = 4;
pub const VEYRA_GPU_REALTIME: u32 = 5;

pub const VEYRA_GPU_PENDING: u32 = 0;
pub const VEYRA_GPU_APPLIED: u32 = 1;
pub const VEYRA_GPU_UNAVAILABLE: u32 = 2;
pub const VEYRA_GPU_REJECTED: u32 = 3;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct veyra_gpu_priority {
    pub struct_size: u32,
    pub requested: u32,
    pub actual: i32,
    pub state: u32,
    pub ntstatus: u32,
    pub revision: u64,
    pub automatic: u8,
    pub capped: u8,
    pub overload_capped: u8,
    pub auto_held: u8,
}
zeroed_default!(veyra_gpu_priority);

unsafe extern "C" {
    pub fn veyra_gpu_priority_request(priority: u32, automatic: c_int) -> c_int;
    pub fn veyra_gpu_priority_get(out: *mut veyra_gpu_priority) -> c_int;
    pub fn veyra_report_gpu_utilization(e: *mut veyra_engine, percent: f64) -> c_int;
}