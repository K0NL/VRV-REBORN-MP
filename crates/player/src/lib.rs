//! Safe wrapper over `veyra_capi.dll`: the VRV (REBORN) video engine.
//!
//! ```no_run
//! let engine = player::Engine::new()?;
//! let mut s = player::Settings::default();
//! s.sr = true;
//! s.fg_backend = player::FgBackend::Vfg;
//! s.multiplier = 6; // 1 = frame generation off
//! engine.set_settings(&s)?;
//! // engine.open(video_hwnd, r"D:\anime\ep01.mkv")?;   // window already at final size
//! # Ok::<(), player::Error>(())
//! ```
use std::ffi::{CStr, CString, c_char, c_void};
use std::fmt;

use serde::{Deserialize, Serialize};
use veyra_sys as sys;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// Null/size/UTF-8 problem at the boundary.
    Arg,
    /// Settings rejected by Veyra's validation; the reason when known.
    Invalid(String),
    /// The engine refused the request (e.g. a multiplier the GPU can't do).
    Rejected,
    /// A C++ exception was caught inside the bridge.
    Exception,
    /// veyra_create returned null.
    CreateFailed,
    /// Header/DLL version mismatch.
    Version { dll: u32, expected: u32 },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Arg => write!(f, "invalid argument"),
            Error::Invalid(why) => write!(f, "invalid settings: {why}"),
            Error::Rejected => write!(f, "engine rejected the request"),
            Error::Exception => write!(f, "engine threw an exception"),
            Error::CreateFailed => write!(f, "engine could not be created"),
            Error::Version { dll, expected } => write!(f, "veyra_capi version {dll}, expected {expected}"),
        }
    }
}
impl std::error::Error for Error {}

fn check(code: i32) -> Result<(), Error> {
    match code {
        sys::VEYRA_OK => Ok(()),
        sys::VEYRA_E_INVALID => Err(Error::Invalid(String::new())),
        sys::VEYRA_E_REJECTED => Err(Error::Rejected),
        sys::VEYRA_E_EXCEPTION => Err(Error::Exception),
        _ => Err(Error::Arg),
    }
}

fn text(buf: &[c_char]) -> String {
    // SAFETY: the bridge always NUL-terminates inside the buffer.
    unsafe { CStr::from_ptr(buf.as_ptr()) }.to_string_lossy().into_owned()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FgBackend { Dlss, XeSS, Fsr, Fsr4, Vfg, Anr, AmdFrc, Rife }

impl FgBackend {
    fn id(self) -> u32 { self as u32 }
    fn from_id(v: u32) -> Self {
        match v { 1 => Self::XeSS, 2 => Self::Fsr, 3 => Self::Fsr4, 4 => Self::Vfg, 5 => Self::Anr, 6 => Self::AmdFrc, 7 => Self::Rife, _ => Self::Dlss }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SrTarget { Qhd = 0, Uhd4K = 1, Uhd8K = 2, Uhd5K = 3, Uhd6K = 4, Uhd7K = 5 }
impl SrTarget {
    fn from_id(v: u32) -> Self {
        match v { 0 => Self::Qhd, 2 => Self::Uhd8K, 3 => Self::Uhd5K, 4 => Self::Uhd6K, 5 => Self::Uhd7K, _ => Self::Uhd4K }
    }
}

/// The main effect controls (Veyra field names in comments). Unlisted Veyra
/// settings keep their current values inside the engine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub sr: bool,
    pub sr_target: SrTarget,
    /// videoSrQuality: 0 DLSS SR, 1-4 RTX Video SR tiers, 5 FSR, 12-15 RTX
    /// Video 1:1 Deblur tiers, 16-19/21/23 Video Effects SR, 24 NIS.
    pub video_sr_quality: u32,
    pub dlss_sr_model: u32,
    pub dual_sr: Option<(SrTarget, u32)>,
    pub sr_prescale: u32,
    pub smart_sr: bool,
    pub denoise: Option<(f32, f32)>,
    pub nr: bool,
    pub video_hdr: bool,
    /// Frame generation method; kept even while `multiplier` is 1 (off).
    pub fg_backend: FgBackend,
    /// 1 = off; 2..=8 (VFG), 2..=6 (DLSS on Blackwell).
    pub multiplier: u32,
    /// Veyra vfgQuality 0..=5 (Low/Medium/High + mixed tiers).
    pub vfg_quality: u32,
    pub fg_adaptive: bool,
    pub pacing_repair: bool,
    pub flow_quality: u32,
    pub fg_motion_refine: bool,
    pub content_rate: u32,
    pub subtitle_hold: bool,
    pub hud_protect: u32,
    pub audio_sync: u32,
    pub audio_offset_ms: i32,
    /// Spatial anti-aliasing at source resolution, before upscaling.
    #[serde(default)]
    pub anti_alias: AntiAlias,
    /// Debanding at source size: 0 off, 1 low, 2 medium, 3 high.
    #[serde(default)]
    pub deband: u32,
    // Veyra 2.2.3 (bridge v8). Saved settings from before keep Veyra's
    // defaults, never zero (a strength of 0 would switch the effect off).
    /// RTX Video SR model strength 0..=100 (Veyra 100).
    #[serde(default = "default_vsr_strength")]
    pub vsr_strength: u32,
    /// NIS sharpness 0..=100 (video_sr_quality 24; Veyra 25).
    #[serde(default = "default_nis_sharpness")]
    pub nis_sharpness: u32,
    /// VFG Medium model (vfg_quality 1, 3, 5) flow short edge: 540 (default),
    /// 720, 864 or 1080. Higher = finer motion, more GPU time.
    #[serde(default = "default_flow_resolution")]
    pub vfg_flow_resolution: u32,
    /// VFG High model (vfg_quality 2, 3, 4) flow short edge: 540 (default),
    /// 480, 448, 416 or 384. Lower = less GPU time.
    #[serde(default = "default_flow_resolution")]
    pub vfg_high_flow_resolution: u32,
    /// Repair motion entering/leaving the picture edge on generated frames.
    #[serde(default)]
    pub fg_border_guard: bool,
    /// Hold back brightness/sharpness pumping of moving detail on generated frames.
    #[serde(default)]
    pub fg_anti_flicker: bool,
}

/// Veyra 2.2.3's defaults for the v8 fields (EnhancementSettings{}); a test
/// checks them against the DLL.
pub const DEFAULT_VSR_STRENGTH: u32 = 100;
pub const DEFAULT_NIS_SHARPNESS: u32 = 25;
pub const DEFAULT_FLOW_RESOLUTION: u32 = 540;
fn default_vsr_strength() -> u32 { DEFAULT_VSR_STRENGTH }
fn default_nis_sharpness() -> u32 { DEFAULT_NIS_SHARPNESS }
fn default_flow_resolution() -> u32 { DEFAULT_FLOW_RESOLUTION }

/// Veyra AntiAliasMethod.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AaMethod { Fxaa, Smaa, Mlaa, Dlaa }

/// Veyra AntiAliasSettings (the instance in front of super resolution).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AntiAlias {
    pub enabled: bool,
    pub method: AaMethod,
    /// FXAA 0..=2 (medium/high/ultra), SMAA 0..=3 (low..ultra); MLAA and DLAA 0.
    pub quality: u32,
    /// MLAA edge threshold 0.02..=0.30.
    pub mlaa_threshold: f32,
    /// MLAA strength 0..=1.
    pub mlaa_strength: f32,
    /// SMAA only, experimental: 0 off, 1 T2x, 2 4x.
    pub temporal: u32,
}

impl Default for AntiAlias {
    /// Veyra's defaults (AntiAliasSettings{}): off, SMAA High.
    fn default() -> Self {
        Self { enabled: false, method: AaMethod::Smaa, quality: 2, mlaa_threshold: 0.08, mlaa_strength: 1.0, temporal: 0 }
    }
}

impl Default for Settings {
    /// Veyra's own defaults (EnhancementSettings{}).
    fn default() -> Self {
        let mut raw = sys::veyra_settings::default();
        // SAFETY: valid out pointer.
        unsafe { sys::veyra_settings_default(&mut raw) };
        Self::from_raw(&raw)
    }
}

impl Settings {
    fn from_raw(r: &sys::veyra_settings) -> Self {
        Self {
            sr: r.sr != 0,
            sr_target: SrTarget::from_id(r.sr_target),
            video_sr_quality: r.video_sr_quality,
            dlss_sr_model: r.dlss_sr_model,
            dual_sr: (r.dual_sr != 0).then(|| (SrTarget::from_id(r.dual_sr_target), r.dual_sr_quality)),
            sr_prescale: r.sr_prescale,
            smart_sr: r.smart_sr != 0,
            denoise: (r.video_denoise != 0).then_some((r.denoise_luma, r.denoise_chroma)),
            nr: r.nr != 0,
            video_hdr: r.video_hdr != 0,
            fg_backend: FgBackend::from_id(r.fg_backend),
            multiplier: r.multiplier,
            vfg_quality: r.vfg_quality,
            fg_adaptive: r.fg_adaptive != 0,
            pacing_repair: r.pacing_repair != 0,
            flow_quality: r.flow_quality,
            fg_motion_refine: r.fg_motion_refine != 0,
            content_rate: r.content_rate,
            subtitle_hold: r.subtitle_hold != 0,
            hud_protect: r.hud_protect,
            audio_sync: r.audio_sync,
            audio_offset_ms: r.audio_offset_ms,
            anti_alias: AntiAlias {
                enabled: r.aa != 0,
                method: match r.aa_method { 0 => AaMethod::Fxaa, 2 => AaMethod::Mlaa, 3 => AaMethod::Dlaa, _ => AaMethod::Smaa },
                quality: r.aa_quality,
                mlaa_threshold: r.aa_mlaa_threshold,
                mlaa_strength: r.aa_mlaa_strength,
                temporal: r.aa_temporal,
            },
            deband: r.deband,
            vsr_strength: r.vsr_strength,
            nis_sharpness: r.nis_sharpness,
            vfg_flow_resolution: r.vfg_flow_resolution,
            vfg_high_flow_resolution: r.vfg_high_flow_resolution,
            fg_border_guard: r.fg_border_guard != 0,
            fg_anti_flicker: r.fg_anti_flicker != 0,
        }
    }

    fn to_raw(&self) -> sys::veyra_settings {
        let (dual, dual_t, dual_q) = match self.dual_sr {
            Some((t, q)) => (1, t as u32, q),
            None => (0, SrTarget::Uhd4K as u32, self.video_sr_quality),
        };
        let (den, luma, chroma) = match self.denoise {
            Some((l, c)) => (1, l, c),
            None => (0, 0.20, 0.60),
        };
        sys::veyra_settings {
            struct_size: std::mem::size_of::<sys::veyra_settings>() as u32,
            sr: self.sr as u8,
            sr_target: self.sr_target as u32,
            video_sr_quality: self.video_sr_quality,
            dlss_sr_model: self.dlss_sr_model,
            dual_sr: dual,
            dual_sr_target: dual_t,
            dual_sr_quality: dual_q,
            sr_prescale: self.sr_prescale,
            smart_sr: self.smart_sr as u8,
            video_denoise: den,
            denoise_luma: luma,
            denoise_chroma: chroma,
            nr: self.nr as u8,
            video_hdr: self.video_hdr as u8,
            multiplier: self.multiplier,
            fg_backend: self.fg_backend.id(),
            vfg_quality: self.vfg_quality,
            fg_adaptive: self.fg_adaptive as u8,
            pacing_repair: self.pacing_repair as u8,
            flow_quality: self.flow_quality,
            fg_motion_refine: self.fg_motion_refine as u8,
            content_rate: self.content_rate,
            subtitle_hold: self.subtitle_hold as u8,
            hud_protect: self.hud_protect,
            audio_sync: self.audio_sync,
            audio_offset_ms: self.audio_offset_ms,
            aa: self.anti_alias.enabled as u8,
            aa_method: self.anti_alias.method as u32,
            aa_quality: self.anti_alias.quality,
            aa_mlaa_threshold: self.anti_alias.mlaa_threshold,
            aa_mlaa_strength: self.anti_alias.mlaa_strength,
            aa_temporal: self.anti_alias.temporal,
            deband: self.deband,
            vsr_strength: self.vsr_strength,
            nis_sharpness: self.nis_sharpness,
            vfg_flow_resolution: self.vfg_flow_resolution,
            vfg_high_flow_resolution: self.vfg_high_flow_resolution,
            fg_border_guard: self.fg_border_guard as u8,
            fg_anti_flicker: self.fg_anti_flicker as u8,
        }
    }

    /// Runs Veyra's own validation (CPU only).
    pub fn validate(&self) -> Result<(), Error> {
        let raw = self.to_raw();
        let mut err = [0 as c_char; 512];
        // SAFETY: valid pointers and buffer length.
        let code = unsafe { sys::veyra_settings_validate(&raw, err.as_mut_ptr(), err.len() as u32) };
        match code {
            sys::VEYRA_OK => Ok(()),
            sys::VEYRA_E_INVALID => Err(Error::Invalid(text(&err))),
            other => check(other),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Transport { Empty, Opening, Playing, Paused, Ended, Stopping, Failed }

/// Everything the status bar shows.
#[derive(Debug, Clone, Serialize)]
pub struct Snapshot {
    pub transport: Transport,
    pub session_id: u64,
    pub position_s: f64,
    pub duration_s: f64,
    pub fps: f64,
    pub nominal_source_fps: f64,
    pub playback_speed: f64,
    pub source_size: (u32, u32),
    pub source_hdr: bool,
    pub source_hdr_label: String,
    pub running: bool,
    pub failed: bool,
    pub gpu_failed: bool,
    pub applying: bool,
    pub sr_active: bool,
    pub nr_active: bool,
    pub fg_active: bool,
    pub video_hdr_active: bool,
    pub smart_sr_active: bool,
    pub preview_fg_multiplier: u32,
    pub content_fps: i32,
    pub frames: u64,
    pub generated: u64,
    pub preview_skipped: u64,
    pub submission_fps: Option<f64>,
    pub submission_low1_fps: Option<f64>,
    pub late_ms: f64,
    pub late_p95_ms: f64,
    pub display_vrr: u32,
    pub display_refresh_hz: f64,
    pub fg_multi_frame_max: i32,
    pub audio_available: bool,
    pub muted: bool,
    pub volume: f32,
    pub status: String,
    pub backend_warning: String,
    pub audio_tracks: u32,
    pub selected_audio_track: i32,
    pub audio_rebuffering: bool,
    pub audio_endpoint_recovering: bool,
    /// HRESULT of the audio output device (0 = OK).
    pub audio_endpoint_error: i32,
    pub audio_video_waits: u64,
    /// The variable refresh switch is presenting with G-SYNC / VRR.
    pub vrr_sync: bool,
    /// Lower end of the VRR range when the driver reports it (0 = unknown).
    pub vrr_minimum_hz: f64,
    /// Where the last `save_frame` was written ("" until it has been).
    pub saved_frame_path: String,
    /// What the driver and the monitor report for the screen the video is on.
    pub vrr: VrrFlags,
    /// FFmpeg's name for the video codec ("hevc", "h264", "av1"; "" before open).
    pub source_video_codec: String,
    /// Input bitrates of the last whole second played, in bits/s (0 until measured).
    pub input_video_bps: u64,
    pub input_audio_bps: u64,
}

/// The screen's variable refresh as reported (bridge v7). `driver_*` are
/// NVIDIA's GetVRRInfo flags, `monitor_*` the monitor capabilities NVIDIA reads.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct VrrFlags {
    pub known: bool,
    pub driver_enabled: bool,
    pub driver_possible: bool,
    pub driver_requested: bool,
    pub driver_indicator: bool,
    pub driver_in_vrr_mode: bool,
    pub monitor_known: bool,
    pub monitor_supports: bool,
    pub monitor_current_mode: bool,
    pub gsync_module: bool,
    pub amd: bool,
    pub simulated: bool,
}

impl VrrFlags {
    pub fn from_bits(b: u32) -> Self {
        let on = |m: u32| b & m != 0;
        Self {
            driver_enabled: on(0x001),
            driver_possible: on(0x002),
            driver_requested: on(0x004),
            driver_indicator: on(0x008),
            driver_in_vrr_mode: on(0x010),
            monitor_known: on(0x020),
            monitor_supports: on(0x040),
            monitor_current_mode: on(0x080),
            gsync_module: on(0x100),
            amd: on(0x200),
            simulated: on(0x400),
            known: on(0x800),
        }
    }

    /// The monitor can do VRR in its current mode, but the NVIDIA driver
    /// reports none of it (not possible, requested or active): G-SYNC is
    /// most likely switched off for this screen in the NVIDIA Control Panel.
    pub fn off_in_driver(&self) -> bool {
        self.known && !self.amd && !self.simulated && self.monitor_known && self.monitor_supports
            && self.monitor_current_mode && !self.driver_possible && !self.driver_requested
            && !self.driver_enabled && !self.driver_in_vrr_mode
    }

    /// The driver would allow G-SYNC, but the monitor's capabilities say its
    /// current mode can't do VRR, so it never starts. Seen 2026-11-29: a
    /// monitor on a custom EDID with no VRR range (supportVRR off), and a
    /// FreeSync screen whose current mode isn't VRR-capable.
    pub fn no_vrr_in_mode(&self) -> bool {
        self.known && !self.amd && !self.simulated && self.monitor_known
            && !(self.monitor_supports && self.monitor_current_mode)
            && (self.driver_possible || self.driver_requested)
            && !self.driver_enabled && !self.driver_in_vrr_mode
    }
}

impl Snapshot {
    fn from_raw(r: &sys::veyra_snapshot) -> Self {
        let t = match r.transport {
            1 => Transport::Opening, 2 => Transport::Playing, 3 => Transport::Paused, 4 => Transport::Ended,
            5 => Transport::Stopping, 6 => Transport::Failed, _ => Transport::Empty,
        };
        let opt = |v: f64| (v >= 0.0).then_some(v);
        Self {
            transport: t,
            session_id: r.session_id,
            position_s: r.position_s,
            duration_s: r.duration_s,
            fps: r.fps,
            nominal_source_fps: r.nominal_source_fps,
            playback_speed: r.playback_speed,
            source_size: (r.source_width, r.source_height),
            source_hdr: r.source_hdr != 0,
            source_hdr_label: text(&r.source_hdr_label),
            running: r.running != 0,
            failed: r.failed != 0,
            gpu_failed: r.gpu_failed != 0,
            applying: r.applying != 0,
            sr_active: r.sr_active != 0,
            nr_active: r.nr_active != 0,
            fg_active: r.fg_active != 0,
            video_hdr_active: r.video_hdr_active != 0,
            smart_sr_active: r.smart_sr_active != 0,
            preview_fg_multiplier: r.preview_fg_multiplier,
            content_fps: r.content_fps,
            frames: r.frames,
            generated: r.generated,
            preview_skipped: r.preview_skipped,
            submission_fps: opt(r.submission_fps),
            submission_low1_fps: opt(r.submission_low1_fps),
            late_ms: r.late_ms,
            late_p95_ms: r.late_p95_ms,
            display_vrr: r.display_vrr,
            display_refresh_hz: r.display_refresh_hz,
            fg_multi_frame_max: r.fg_multi_frame_max,
            audio_available: r.audio_available != 0,
            muted: r.muted != 0,
            volume: r.volume,
            status: text(&r.status),
            backend_warning: text(&r.backend_warning),
            audio_tracks: r.audio_tracks,
            selected_audio_track: r.selected_audio_track,
            audio_rebuffering: r.audio_rebuffering != 0,
            audio_endpoint_recovering: r.audio_endpoint_recovering != 0,
            audio_endpoint_error: r.audio_endpoint_error,
            audio_video_waits: r.audio_video_waits,
            vrr_sync: r.vrr_sync != 0,
            vrr_minimum_hz: r.vrr_minimum_hz,
            saved_frame_path: text(&r.saved_frame_path),
            vrr: VrrFlags::from_bits(r.display_vrr_flags),
            source_video_codec: text(&r.source_video_codec),
            input_video_bps: r.input_video_bps,
            input_audio_bps: r.input_audio_bps,
        }
    }
}

/// One engine instance. Create, open and drop on the thread that owns the
/// video window; the other methods may be called from any thread.
pub struct Engine {
    raw: *mut sys::veyra_engine,
}

// The bridge synchronises internally (EngineController is thread-safe for
// these calls); only open/drop are tied to the window's thread by contract.
unsafe impl Send for Engine {}
unsafe impl Sync for Engine {}

/// Which engine features have their files in place (no GPU work).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RuntimeInfo {
    pub app_root: String,
    pub shader_dir: String,
    pub runtime_dir: String,
    pub vfg_dir: String,
    pub shaders_present: bool,
    pub dlss_sr: bool,
    pub dlss_fg: bool,
    pub rtx_video_sr: bool,
    pub rtx_video_hdr: bool,
    pub vfg: bool,
    pub vfx_video_sr: bool,
    /// nvngx_vsr.dll (VSR 1.8.3) in the VFG folder: every RTX Video SR family
    /// runs natively, and the 1:1 Deblur family (12-15) is available.
    pub rtx_video_sr_183: bool,
}

pub fn runtime_info() -> Result<RuntimeInfo, Error> {
    let mut r = sys::veyra_runtime_info::default();
    check(unsafe { sys::veyra_runtime_info_get(&mut r) })?;
    Ok(RuntimeInfo {
        app_root: text(&r.app_root),
        shader_dir: text(&r.shader_dir),
        runtime_dir: text(&r.runtime_dir),
        vfg_dir: text(&r.vfg_dir),
        shaders_present: r.shaders_present != 0,
        dlss_sr: r.dlss_sr != 0,
        dlss_fg: r.dlss_fg != 0,
        rtx_video_sr: r.rtx_video_sr != 0,
        rtx_video_hdr: r.rtx_video_hdr != 0,
        vfg: r.vfg != 0,
        vfx_video_sr: r.vfx_video_sr != 0,
        rtx_video_sr_183: r.rtx_video_sr_183 != 0,
    })
}

/// Turns on Veyra's own log file (call once, before creating an Engine).
pub fn open_log(path: &str) -> Result<(), Error> {
    let c = CString::new(path).map_err(|_| Error::Arg)?;
    check(unsafe { sys::veyra_log_open(c.as_ptr()) })
}

/// Writes out what Veyra's log holds in memory. Info lines otherwise reach
/// the file only every 250 ms, so call this before ending the process
/// abruptly, or its last lines are lost.
pub fn flush_log() -> Result<(), Error> {
    // SAFETY: no arguments.
    check(unsafe { sys::veyra_log_flush() })
}

pub fn capi_version() -> u32 {
    // SAFETY: no arguments.
    unsafe { sys::veyra_capi_version() }
}

impl Engine {
    pub fn new() -> Result<Self, Error> {
        let v = capi_version();
        if v != sys::VEYRA_CAPI_VERSION {
            return Err(Error::Version { dll: v, expected: sys::VEYRA_CAPI_VERSION });
        }
        // SAFETY: no arguments; null is handled.
        let raw = unsafe { sys::veyra_create() };
        if raw.is_null() { Err(Error::CreateFailed) } else { Ok(Self { raw }) }
    }

    /// `hwnd`: the child video window (already at its final size).
    pub fn open(&self, hwnd: *mut c_void, path: &str) -> Result<(), Error> {
        let c = CString::new(path).map_err(|_| Error::Arg)?;
        check(unsafe { sys::veyra_open(self.raw, hwnd, c.as_ptr()) })
    }
    pub fn stop(&self) -> Result<(), Error> { check(unsafe { sys::veyra_stop(self.raw) }) }
    pub fn pause(&self, paused: bool) -> Result<(), Error> { check(unsafe { sys::veyra_pause(self.raw, paused as i32) }) }
    pub fn seek(&self, seconds: f64) -> Result<(), Error> { check(unsafe { sys::veyra_seek(self.raw, seconds) }) }
    pub fn set_playback_rate(&self, rate: f64) -> Result<(), Error> { check(unsafe { sys::veyra_set_playback_rate(self.raw, rate) }) }
    pub fn set_volume(&self, gain: f32, muted: bool) -> Result<(), Error> { check(unsafe { sys::veyra_set_volume(self.raw, gain, muted as i32) }) }
    pub fn select_audio_track(&self, session_id: u64, stream_index: i32) -> Result<(), Error> {
        check(unsafe { sys::veyra_select_audio_track(self.raw, session_id, stream_index) })
    }

    pub fn set_settings(&self, s: &Settings) -> Result<(), Error> {
        s.validate()?;
        let raw = s.to_raw();
        check(unsafe { sys::veyra_set_settings(self.raw, &raw) })
    }

    pub fn settings(&self) -> Result<Settings, Error> {
        let mut raw = sys::veyra_settings::default();
        check(unsafe { sys::veyra_get_settings(self.raw, &mut raw) })?;
        Ok(Settings::from_raw(&raw))
    }

    pub fn snapshot(&self) -> Result<Snapshot, Error> {
        let mut raw = sys::veyra_snapshot::default();
        check(unsafe { sys::veyra_get_snapshot(self.raw, &mut raw) })?;
        Ok(Snapshot::from_raw(&raw))
    }
}

/// An audio or subtitle track of the open file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Track {
    /// Audio: pass to `select_audio_track`. Subtitles: container stream (-1 = external file).
    pub stream_index: i32,
    pub language: String,
    pub name: String,
    pub codec: String,
    pub channels: u32,
    pub embedded: bool,
    pub usable: bool,
    pub ass: bool,
    pub bitmap: bool,
}

impl Track {
    fn from_raw(r: &sys::veyra_track_info) -> Self {
        Self {
            stream_index: r.stream_index,
            language: text(&r.language),
            name: text(&r.name),
            codec: text(&r.codec),
            channels: r.channels,
            embedded: r.embedded != 0,
            usable: r.usable != 0,
            ass: r.ass != 0,
            bitmap: r.bitmap != 0,
        }
    }
}

/// Subtitle tracks plus the selected list index (None = off) and a revision
/// that changes whenever either changes.
#[derive(Debug, Clone, Serialize)]
pub struct SubtitleList {
    pub tracks: Vec<Track>,
    pub selected: Option<usize>,
    pub revision: u64,
}

impl Engine {
    /// Audio tracks and the playing one's stream index.
    pub fn audio_tracks(&self) -> Result<(Vec<Track>, Option<i32>), Error> {
        let mut sel = -1i32;
        let n = unsafe { sys::veyra_audio_tracks(self.raw, std::ptr::null_mut(), 0, &mut sel) };
        if n < 0 {
            return check(n).map(|_| (Vec::new(), None));
        }
        let mut buf = vec![sys::veyra_track_info::default(); n as usize];
        let n = unsafe { sys::veyra_audio_tracks(self.raw, buf.as_mut_ptr(), buf.len() as u32, &mut sel) };
        if n < 0 {
            check(n)?;
        }
        buf.truncate((n as usize).min(buf.len()));
        // The bridge fills `embedded` for subtitles only; audio tracks are
        // always the video file's own streams.
        let tracks = buf.iter().map(|r| Track { embedded: true, ..Track::from_raw(r) }).collect();
        Ok((tracks, (sel >= 0).then_some(sel)))
    }

    pub fn subtitle_tracks(&self) -> Result<SubtitleList, Error> {
        let (mut sel, mut rev) = (-1i32, 0u64);
        let n = unsafe { sys::veyra_sub_tracks(self.raw, std::ptr::null_mut(), 0, &mut sel, &mut rev) };
        if n < 0 {
            check(n)?;
        }
        let mut buf = vec![sys::veyra_track_info::default(); n.max(0) as usize];
        let n = unsafe { sys::veyra_sub_tracks(self.raw, buf.as_mut_ptr(), buf.len() as u32, &mut sel, &mut rev) };
        if n < 0 {
            check(n)?;
        }
        buf.truncate((n.max(0) as usize).min(buf.len()));
        Ok(SubtitleList { tracks: buf.iter().map(Track::from_raw).collect(), selected: (sel >= 0).then_some(sel as usize), revision: rev })
    }

    /// `None` turns subtitles off.
    pub fn select_subtitle(&self, index: Option<usize>) -> Result<(), Error> {
        check(unsafe { sys::veyra_sub_select(self.raw, index.map(|i| i as i32).unwrap_or(-1)) })
    }
    /// A second track shown at the same time (top, plain text). `None` = off.
    pub fn select_secondary_subtitle(&self, index: Option<usize>) -> Result<(), Error> {
        check(unsafe { sys::veyra_sub_select_secondary(self.raw, index.map(|i| i as i32).unwrap_or(-1)) })
    }
    pub fn secondary_subtitle(&self) -> Option<usize> {
        let i = unsafe { sys::veyra_sub_secondary(self.raw) };
        (i >= 0).then_some(i as usize)
    }
    pub fn add_subtitle_file(&self, path: &str) -> Result<(), Error> {
        let c = CString::new(path).map_err(|_| Error::Arg)?;
        check(unsafe { sys::veyra_sub_add_file(self.raw, c.as_ptr()) })
    }
    /// Reads the open file's own subtitle tracks from `source` (a file or an
    /// http:// URL holding the same tracks) instead of the video: VRV's stream
    /// mode gives a view of only the subtitles already fetched.
    pub fn scan_subtitles(&self, source: &str) -> Result<(), Error> {
        let c = CString::new(source).map_err(|_| Error::Arg)?;
        check(unsafe { sys::veyra_sub_scan(self.raw, c.as_ptr()) })
    }
    /// Preferred subtitle language for the default pick ("en", "ja", ...).
    pub fn set_subtitle_language(&self, lang: &str) -> Result<(), Error> {
        let c = CString::new(lang).map_err(|_| Error::Arg)?;
        check(unsafe { sys::veyra_sub_set_language(self.raw, c.as_ptr()) })
    }
    pub fn set_subtitle_view(&self, scale: f64, background: bool, bottom_margin: i32) -> Result<(), Error> {
        check(unsafe { sys::veyra_sub_set_view(self.raw, scale, background as i32, bottom_margin) })
    }
    /// Delay of the selected subtitle track in ms (positive = later).
    pub fn set_subtitle_offset(&self, ms: i32) -> Result<(), Error> {
        check(unsafe { sys::veyra_sub_set_offset(self.raw, ms) })
    }
    /// Call ~30x/s on the window's thread while playing: draws subtitles.
    pub fn subtitle_tick(&self) -> Result<(), Error> {
        check(unsafe { sys::veyra_sub_tick(self.raw) })
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // SAFETY: raw came from veyra_create and is destroyed exactly once.
        unsafe { sys::veyra_destroy(self.raw) };
    }
}

// ---- Presentation and G-SYNC (bridge v5) ----------------------------------

/// How frames reach the display (Veyra PresentationSettings, the parts VRV uses).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Presentation {
    /// Use G-SYNC / VRR on whichever monitor the video is on, when that
    /// monitor can run it; elsewhere playback presents as usual. Veyra
    /// re-checks the monitor whenever the window moves to another one.
    pub variable_refresh: bool,
    /// 0 tearing, 1 V-Sync, 2 automatic (Veyra's default).
    pub display_sync: u32,
    /// The video window is fullscreen (bridge v8). The engine restarts its
    /// scanout and composition measurements when this changes; the automatic
    /// GPU priority reads them.
    #[serde(default)]
    pub fullscreen: bool,
}

impl Default for Presentation {
    fn default() -> Self {
        Self { variable_refresh: false, display_sync: 2, fullscreen: false }
    }
}

impl Engine {
    pub fn set_presentation(&self, p: &Presentation) -> Result<(), Error> {
        let raw = sys::veyra_presentation {
            struct_size: std::mem::size_of::<sys::veyra_presentation>() as u32,
            variable_refresh: p.variable_refresh as u8,
            display_sync: p.display_sync,
            fullscreen: p.fullscreen as u8,
        };
        check(unsafe { sys::veyra_set_presentation(self.raw, &raw) })
    }
    pub fn presentation(&self) -> Result<Presentation, Error> {
        let mut raw = sys::veyra_presentation::default();
        check(unsafe { sys::veyra_get_presentation(self.raw, &mut raw) })?;
        Ok(Presentation { variable_refresh: raw.variable_refresh != 0, display_sync: raw.display_sync, fullscreen: raw.fullscreen != 0 })
    }
}

// ---- GPU scheduling priority (bridge v8) ----------------------------------

/// This process's Windows GPU scheduling class (Veyra gfx::GpuPriority).
/// Veyra's default is High.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GpuPriority { Normal, High, Realtime }

impl GpuPriority {
    fn id(self) -> u32 {
        match self { Self::Normal => sys::VEYRA_GPU_NORMAL, Self::High => sys::VEYRA_GPU_HIGH, Self::Realtime => sys::VEYRA_GPU_REALTIME }
    }
    fn from_id(v: i64) -> Option<Self> {
        match v { 2 => Some(Self::Normal), 4 => Some(Self::High), 5 => Some(Self::Realtime), _ => None }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum GpuPriorityState {
    /// No GPU session yet: applied when the next one starts.
    Pending,
    Applied,
    /// Windows offers no scheduling-class call here.
    Unavailable,
    /// Windows refused it; `actual` is what runs (a refused Realtime keeps High).
    Rejected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct GpuPriorityStatus {
    pub requested: GpuPriority,
    /// The class in effect; None until known.
    pub actual: Option<GpuPriority>,
    pub state: GpuPriorityState,
    /// The scheduler's last NTSTATUS (0 = success).
    pub ntstatus: u32,
    /// Changes with every request or state change.
    pub revision: u64,
    /// The request is an automatic one (Realtime only in fullscreen, after the
    /// engine confirms the video is shown without desktop composition).
    pub automatic: bool,
    /// In effect below the request.
    pub capped: bool,
    /// The engine's overload guard holds Realtime at High (GPU overloaded).
    pub overload_capped: bool,
    /// An automatic Realtime held at High: direct presentation not confirmed.
    pub auto_held: bool,
}

/// Asks for a GPU scheduling class for this process. Applied now if a GPU
/// session exists, otherwise when the next one starts; every open applies the
/// current request again. `automatic`: see `GpuPriorityStatus::automatic`.
pub fn request_gpu_priority(p: GpuPriority, automatic: bool) -> Result<(), Error> {
    check(unsafe { sys::veyra_gpu_priority_request(p.id(), automatic as i32) })
}

/// The current request and what is in effect (retries a pending request).
pub fn gpu_priority() -> Result<GpuPriorityStatus, Error> {
    let mut r = sys::veyra_gpu_priority::default();
    check(unsafe { sys::veyra_gpu_priority_get(&mut r) })?;
    Ok(GpuPriorityStatus {
        requested: GpuPriority::from_id(r.requested as i64).unwrap_or(GpuPriority::High),
        actual: GpuPriority::from_id(r.actual as i64),
        state: match r.state {
            sys::VEYRA_GPU_APPLIED => GpuPriorityState::Applied,
            sys::VEYRA_GPU_UNAVAILABLE => GpuPriorityState::Unavailable,
            sys::VEYRA_GPU_REJECTED => GpuPriorityState::Rejected,
            _ => GpuPriorityState::Pending,
        },
        ntstatus: r.ntstatus,
        revision: r.revision,
        automatic: r.automatic != 0,
        capped: r.capped != 0,
        overload_capped: r.overload_capped != 0,
        auto_held: r.auto_held != 0,
    })
}

impl Engine {
    /// The busiest GPU engine's utilisation in percent (None = unknown),
    /// about once a second while playing: an input of the overload guard
    /// that keeps Realtime from starving other programs.
    pub fn report_gpu_utilization(&self, percent: Option<f64>) -> Result<(), Error> {
        check(unsafe { sys::veyra_report_gpu_utilization(self.raw, percent.unwrap_or(-1.0)) })
    }
}

/// Why a driver profile operation did not complete.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VrrProfileError { None, Unavailable, Driver, UnsafeProfile, Changed, Verification, Busy }

/// The NVIDIA driver profile that lets G-SYNC run for this exe in a window
/// and in borderless full screen (Veyra's two profile settings). Saved as
/// JSON before a change so it can be put back exactly.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VrrProfile {
    pub executable: String,
    pub profile_name: String,
    pub exists: bool,
    /// A profile only this exe uses (or none yet): safe to change.
    pub isolated: bool,
    /// Both settings allow windowed + full-screen G-SYNC for this exe.
    pub configured: bool,
    pub setting_count: u32,
    pub value: [u32; 2],
    pub local: [bool; 2],
    pub global_value: [u32; 2],
    pub global_local: [bool; 2],
    pub error: VrrProfileError,
    /// NvAPI status of the failing call; -175 means it needs administrator rights.
    pub driver_status: i32,
    pub changed: bool,
}

fn fill(dst: &mut [c_char], s: &str) -> Result<(), Error> {
    let b = s.as_bytes();
    if b.len() >= dst.len() || b.contains(&0) {
        return Err(Error::Arg);
    }
    for (d, c) in dst.iter_mut().zip(b) {
        *d = *c as c_char;
    }
    dst[b.len()] = 0;
    Ok(())
}

impl VrrProfile {
    fn from_raw(r: &sys::veyra_vrr_profile) -> Self {
        Self {
            executable: text(&r.executable),
            profile_name: text(&r.profile_name),
            exists: r.exists != 0,
            isolated: r.isolated != 0,
            configured: r.configured != 0,
            setting_count: r.setting_count,
            value: r.value,
            local: [r.local[0] != 0, r.local[1] != 0],
            global_value: r.global_value,
            global_local: [r.global_local[0] != 0, r.global_local[1] != 0],
            error: match r.error {
                0 => VrrProfileError::None,
                1 => VrrProfileError::Unavailable,
                3 => VrrProfileError::UnsafeProfile,
                4 => VrrProfileError::Changed,
                5 => VrrProfileError::Verification,
                6 => VrrProfileError::Busy,
                _ => VrrProfileError::Driver,
            },
            driver_status: r.driver_status,
            changed: r.changed != 0,
        }
    }
    fn to_raw(&self) -> Result<sys::veyra_vrr_profile, Error> {
        let mut r = sys::veyra_vrr_profile::default();
        fill(&mut r.executable, &self.executable)?;
        fill(&mut r.profile_name, &self.profile_name)?;
        r.exists = self.exists as u8;
        r.isolated = self.isolated as u8;
        r.configured = self.configured as u8;
        r.setting_count = self.setting_count;
        r.value = self.value;
        r.local = [self.local[0] as u8, self.local[1] as u8];
        r.global_value = self.global_value;
        r.global_local = [self.global_local[0] as u8, self.global_local[1] as u8];
        Ok(r)
    }
    pub fn ok(&self) -> bool {
        self.error == VrrProfileError::None
    }
}

/// Reads this exe's G-SYNC driver profile (read-only).
pub fn vrr_profile_inspect() -> Result<VrrProfile, Error> {
    let mut out = sys::veyra_vrr_profile::default();
    check(unsafe { sys::veyra_vrr_profile_inspect(&mut out) })?;
    Ok(VrrProfile::from_raw(&out))
}

/// Allows windowed + full-screen G-SYNC for this exe. `expected` is the state
/// just read; the driver refuses if it changed since. Save `expected` first.
pub fn vrr_profile_repair(expected: &VrrProfile) -> Result<VrrProfile, Error> {
    let e = expected.to_raw()?;
    let mut out = sys::veyra_vrr_profile::default();
    check(unsafe { sys::veyra_vrr_profile_repair(&e, &mut out) })?;
    Ok(VrrProfile::from_raw(&out))
}

/// Puts back `original` (saved before repair), if nothing else changed it.
pub fn vrr_profile_restore(original: &VrrProfile, expected: &VrrProfile) -> Result<VrrProfile, Error> {
    let (o, e) = (original.to_raw()?, expected.to_raw()?);
    let mut out = sys::veyra_vrr_profile::default();
    check(unsafe { sys::veyra_vrr_profile_restore(&o, &e, &mut out) })?;
    Ok(VrrProfile::from_raw(&out))
}

// ---- Audio output device (bridge v5) --------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AudioDevice {
    pub id: String,
    pub name: String,
    /// The current Windows default output.
    pub is_default: bool,
}

/// Active audio output devices.
pub fn audio_outputs() -> Result<Vec<AudioDevice>, Error> {
    let n = unsafe { sys::veyra_audio_outputs(std::ptr::null_mut(), 0) };
    if n < 0 {
        return check(n).map(|_| Vec::new());
    }
    let mut buf = vec![sys::veyra_audio_device::default(); n as usize];
    let n = unsafe { sys::veyra_audio_outputs(buf.as_mut_ptr(), buf.len() as u32) };
    if n < 0 {
        check(n)?;
    }
    buf.truncate((n as usize).min(buf.len()));
    Ok(buf.iter().map(|d| AudioDevice { id: text(&d.id), name: text(&d.name), is_default: d.is_default != 0 }).collect())
}

/// Plays through this device; "" follows the Windows default. A chosen device
/// that is unplugged falls back to the default until it returns.
pub fn set_audio_output(id: &str) -> Result<(), Error> {
    let c = CString::new(id).map_err(|_| Error::Arg)?;
    check(unsafe { sys::veyra_set_audio_output(c.as_ptr()) })
}

/// Mix everything down to stereo (headphones on a 5.1/7.1 device).
pub fn set_stereo_downmix(on: bool) -> Result<(), Error> {
    check(unsafe { sys::veyra_set_stereo_downmix(on as i32) })
}

/// Loudness levelling before the volume: 0 off, 1 level (gentle), 2 night (strong).
pub fn set_audio_leveling(mode: u32) -> Result<(), Error> {
    check(unsafe { sys::veyra_set_audio_leveling(mode) })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveAudioOutput {
    pub id: String,
    pub name: String,
    /// The chosen device is missing: playing on the Windows default.
    pub fallback: bool,
    pub downmix: bool,
    pub channels: u32,
}

/// What the playing audio actually uses (None before audio has opened).
pub fn active_audio_output() -> Result<Option<ActiveAudioOutput>, Error> {
    let mut out = sys::veyra_audio_active::default();
    check(unsafe { sys::veyra_audio_active_output(&mut out) })?;
    Ok((out.valid != 0).then(|| ActiveAudioOutput {
        id: text(&out.id),
        name: text(&out.name),
        fallback: out.fallback != 0,
        downmix: out.downmix != 0,
        channels: out.channels,
    }))
}

#[cfg(test)]
mod v5_tests {
    /// Read-only: lists audio outputs and reads this exe's G-SYNC driver
    /// profile. Run: cargo test -p player v5_read_only -- --ignored --nocapture
    #[test]
    #[ignore]
    fn v5_read_only() {
        assert_eq!(super::capi_version(), super::sys::VEYRA_CAPI_VERSION);
        let devs = super::audio_outputs().expect("audio outputs");
        for d in &devs {
            println!("audio: {}{} [{}]", d.name, if d.is_default { " (default)" } else { "" }, d.id);
        }
        assert!(devs.iter().any(|d| d.is_default), "a Windows default output");
        let p = super::vrr_profile_inspect().expect("inspect");
        println!("vrr profile: exists={} isolated={} configured={} error={:?} status={} values={:?} global={:?} name={}", p.exists, p.isolated, p.configured, p.error, p.driver_status, p.value, p.global_value, p.profile_name);
        let s = super::Settings::default();
        println!("aa default: {:?}", s.anti_alias);
        assert_eq!(s.anti_alias, super::AntiAlias::default());
    }
}

// ---- Chapters, screenshots, seek thumbnails (bridge v6) -------------------

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Chapter {
    pub start_s: f64,
    pub end_s: f64,
    pub title: String,
}

/// A file's chapters (empty when it has none). Reads the container only.
pub fn chapters(path: &str) -> Result<Vec<Chapter>, Error> {
    let c = CString::new(path).map_err(|_| Error::Arg)?;
    let n = unsafe { sys::veyra_chapters(c.as_ptr(), std::ptr::null_mut(), 0) };
    if n <= 0 {
        return check(n.min(0)).map(|_| Vec::new());
    }
    let mut buf = vec![sys::veyra_chapter::default(); n as usize];
    let n = unsafe { sys::veyra_chapters(c.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
    if n < 0 {
        check(n)?;
    }
    buf.truncate((n as usize).min(buf.len()));
    Ok(buf.iter().map(|c| Chapter { start_s: c.start_s, end_s: c.end_s, title: text(&c.title) }).collect())
}

impl Engine {
    /// Saves the frame on screen (after every effect). The written path shows
    /// up in `Snapshot::saved_frame_path` (HDR frames become .jxr).
    pub fn save_frame(&self, path: &str) -> Result<(), Error> {
        let c = CString::new(path).map_err(|_| Error::Arg)?;
        check(unsafe { sys::veyra_save_frame(self.raw, c.as_ptr()) })
    }
}

/// Seek-bar preview decoder: its own file handle and a small CPU decoder,
/// independent of playback. Keyframe accuracy.
pub struct Thumbs {
    raw: *mut sys::veyra_thumbs,
    pub width: u32,
    pub height: u32,
    /// Width / height as displayed (sample aspect applied).
    pub aspect: f64,
}

// One thread at a time uses it (the bridge keeps no shared state for it).
unsafe impl Send for Thumbs {}

impl Thumbs {
    pub fn open(path: &str) -> Option<Self> {
        let c = CString::new(path).ok()?;
        let raw = unsafe { sys::veyra_thumbs_open(c.as_ptr()) };
        if raw.is_null() {
            return None;
        }
        let (mut w, mut h, mut a) = (0u32, 0u32, 0f64);
        unsafe { sys::veyra_thumbs_info(raw, &mut w, &mut h, &mut a) };
        Some(Self { raw, width: w, height: h, aspect: if a > 0.1 { a } else { 16.0 / 9.0 } })
    }

    /// RGBA pixels (w * h * 4) of the keyframe at or before `seconds`.
    pub fn frame(&mut self, seconds: f64, w: u32, h: u32) -> Option<Vec<u8>> {
        let mut buf = vec![0u8; (w * h * 4) as usize];
        let r = unsafe { sys::veyra_thumbs_get(self.raw, seconds, w, h, buf.as_mut_ptr()) };
        (r == sys::VEYRA_OK).then_some(buf)
    }
}

impl Drop for Thumbs {
    fn drop(&mut self) {
        unsafe { sys::veyra_thumbs_close(self.raw) };
    }
}

#[cfg(test)]
mod v6_tests {
    /// This process's private bytes, MB (K32GetProcessMemoryInfo).
    fn private_mb() -> f64 {
        #[repr(C)]
        #[derive(Default)]
        struct Counters {
            cb: u32,
            page_faults: u32,
            peak_working_set: usize,
            working_set: usize,
            quota_peak_paged: usize,
            quota_paged: usize,
            quota_peak_nonpaged: usize,
            quota_nonpaged: usize,
            pagefile: usize,
            peak_pagefile: usize,
            private: usize,
        }
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn K32GetProcessMemoryInfo(process: isize, counters: *mut Counters, cb: u32) -> i32;
            fn GetCurrentProcess() -> isize;
        }
        let mut c = Counters { cb: std::mem::size_of::<Counters>() as u32, ..Default::default() };
        unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
        c.private as f64 / 1048576.0
    }

    /// Reads chapters and one preview frame from a real file.
    /// Run: cargo test -p player v6_file -- --ignored --nocapture  (VRV_TEST_FILE=<video>)
    #[test]
    #[ignore]
    fn v6_file() {
        let f = std::env::var("VRV_TEST_FILE").expect("VRV_TEST_FILE");
        assert_eq!(super::capi_version(), super::sys::VEYRA_CAPI_VERSION);
        let ch = super::chapters(&f).expect("chapters");
        for c in &ch {
            println!("chapter {:8.2}-{:8.2} {:?}", c.start_s, c.end_s, c.title);
        }
        let before = private_mb();
        let mut t = super::Thumbs::open(&f).expect("thumbs");
        println!("source {}x{} aspect {:.4}", t.width, t.height, t.aspect);
        println!("memory: open +{:.1} MB", private_mb() - before);
        let start = std::time::Instant::now();
        let px = t.frame(300.0, 160, 90).expect("frame");
        println!("frame at 300 s: {} bytes in {:?}", px.len(), start.elapsed());
        let start = std::time::Instant::now();
        let px2 = t.frame(600.0, 160, 90).expect("frame 2");
        println!("frame at 600 s: {} bytes in {:?}", px2.len(), start.elapsed());
        for s in [60.0, 120.0, 900.0, 1200.0] {
            let start = std::time::Instant::now();
            t.frame(s, 224, 126).expect("frame n");
            println!("frame at {s} s in {:?}", start.elapsed());
        }
        println!("memory: after frames +{:.1} MB", private_mb() - before);
        assert!(px.iter().any(|b| *b > 16), "not a black frame");
        assert_ne!(px, px2);
        drop(t);
        println!("memory: after close +{:.1} MB", private_mb() - before);
    }
}

#[cfg(test)]
mod vrr_flag_tests {
    use super::VrrFlags;

    // Bit patterns from the user's engine.log, 2026-11-29 (Veyra's vrrFlags).
    const LG_AFTER_RECONNECT: u32 = 0x800 | 0x020 | 0x040 | 0x080; // caps say VRR, driver flags clear
    const LG_BEFORE: u32 = LG_AFTER_RECONNECT | 0x002 | 0x010; // + possible, in VRR mode
    const SAMSUNG_NOW: u32 = 0x800 | 0x020 | 0x002; // driver possible, caps say no VRR (a custom EDID without a VRR range)
    // The same screens later (nvprobe and engine.log, 2026-11-29 22:53-22:55):
    // the Samsung on its own EDID with G-SYNC working, and a FreeSync screen
    // whose current mode can't do VRR.
    const SAMSUNG_WORKING: u32 = LG_BEFORE;
    const MODE_NOT_CAPABLE: u32 = 0x800 | 0x020 | 0x040 | 0x002; // caps support VRR, not in this mode

    #[test]
    fn no_vrr_in_mode_only_when_the_monitor_says_so() {
        assert!(VrrFlags::from_bits(SAMSUNG_NOW).no_vrr_in_mode(), "custom EDID without a VRR range");
        assert!(VrrFlags::from_bits(MODE_NOT_CAPABLE).no_vrr_in_mode());
        assert!(!VrrFlags::from_bits(SAMSUNG_WORKING).no_vrr_in_mode());
        assert!(!VrrFlags::from_bits(LG_AFTER_RECONNECT).no_vrr_in_mode(), "that one is off in the driver");
        assert!(!VrrFlags::from_bits(SAMSUNG_NOW | 0x010).no_vrr_in_mode(), "the display says it is in VRR mode");
        assert!(!VrrFlags::from_bits(SAMSUNG_NOW | 0x001).no_vrr_in_mode(), "enabled");
        assert!(!VrrFlags::from_bits(SAMSUNG_NOW | 0x200).no_vrr_in_mode(), "AMD");
        assert!(!VrrFlags::from_bits(SAMSUNG_NOW | 0x400).no_vrr_in_mode(), "simulated");
        assert!(!VrrFlags::from_bits(SAMSUNG_NOW & !0x020).no_vrr_in_mode(), "caps unknown");
        assert!(!VrrFlags::from_bits(0x800 | 0x020).no_vrr_in_mode(), "driver allows nothing: level 1, not this");
    }

    #[test]
    fn off_in_driver_only_when_the_driver_reports_nothing() {
        assert!(VrrFlags::from_bits(LG_AFTER_RECONNECT).off_in_driver());
        assert!(!VrrFlags::from_bits(LG_BEFORE).off_in_driver());
        assert!(!VrrFlags::from_bits(SAMSUNG_NOW).off_in_driver());
        assert!(!VrrFlags::from_bits(LG_AFTER_RECONNECT | 0x004).off_in_driver(), "requested");
        assert!(!VrrFlags::from_bits(LG_AFTER_RECONNECT | 0x200).off_in_driver(), "AMD answers differently");
        assert!(!VrrFlags::from_bits(LG_AFTER_RECONNECT | 0x400).off_in_driver(), "simulated");
        assert!(!VrrFlags::from_bits(LG_AFTER_RECONNECT & !0x800).off_in_driver(), "unknown");
        assert!(!VrrFlags::from_bits(0x800 | 0x020 | 0x040).off_in_driver(), "not in the current mode");
    }

    #[test]
    fn bits_map_to_fields() {
        let f = VrrFlags::from_bits(LG_BEFORE | 0x001 | 0x004 | 0x008 | 0x100);
        assert!(f.known && f.driver_enabled && f.driver_possible && f.driver_requested && f.driver_indicator);
        assert!(f.driver_in_vrr_mode && f.monitor_known && f.monitor_supports && f.monitor_current_mode && f.gsync_module);
        assert!(!f.amd && !f.simulated);
        assert_eq!(VrrFlags::from_bits(0), VrrFlags::default());
    }
}
