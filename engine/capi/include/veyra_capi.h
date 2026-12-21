/* VRV (REBORN) engine bridge: a small C ABI over Veyra's EngineController.
 *
 * Built as veyra_capi.dll from Veyra's Qt-free engine libraries. Rust binds it
 * through crates/veyra-sys. All strings are UTF-8 (in) / UTF-8 (out buffers).
 *
 * Threading: create/destroy/open on the thread that owns the video HWND (the
 * UI thread). Other calls are safe from any thread; the engine runs its own
 * control, decode and render threads.
 *
 * Window rule (from Veyra's Playback.cpp): give the video window its final
 * size before veyra_open(). The presenter samples the client size once at
 * initialisation; opening a not-yet-sized window gives a 1x1 swap chain.
 */
#ifndef VEYRA_CAPI_H
#define VEYRA_CAPI_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#if defined(VEYRA_CAPI_BUILD)
#define VEYRA_API __declspec(dllexport)
#else
#define VEYRA_API __declspec(dllimport)
#endif

#define VEYRA_CAPI_VERSION 10u

typedef struct veyra_engine veyra_engine;

/* Result codes. */
enum {
    VEYRA_OK = 0,
    VEYRA_E_ARG = -1,        /* null pointer, bad size, bad UTF-8 */
    VEYRA_E_INVALID = -2,    /* settings rejected by EnhancementSettings::validate */
    VEYRA_E_REJECTED = -3,   /* engine refused the request (e.g. still applying) */
    VEYRA_E_EXCEPTION = -4,  /* C++ exception caught at the boundary */
};

/* Frame generation backends (Veyra FrameGenerationBackend, stable IDs). */
enum { VEYRA_FG_DLSS = 0, VEYRA_FG_XESS = 1, VEYRA_FG_FSR = 2, VEYRA_FG_FSR4 = 3,
       VEYRA_FG_VFG = 4, VEYRA_FG_ANR = 5, VEYRA_FG_AMD_FRC = 6, VEYRA_FG_RIFE = 7 };
/* SR targets (pipeline::SrTarget). */
enum { VEYRA_SR_QHD = 0, VEYRA_SR_4K = 1, VEYRA_SR_8K = 2, VEYRA_SR_5K = 3, VEYRA_SR_6K = 4, VEYRA_SR_7K = 5 };
/* Transport (engine::TransportState). */
enum { VEYRA_T_EMPTY = 0, VEYRA_T_OPENING, VEYRA_T_PLAYING, VEYRA_T_PAUSED, VEYRA_T_ENDED,
       VEYRA_T_STOPPING, VEYRA_T_FAILED };

/* The main effect controls. Fields map 1:1 onto Veyra's EnhancementSettings;
 * everything not listed here keeps the engine's current value (or Veyra's
 * default), so presets can grow without breaking this struct. Always set
 * struct_size = sizeof(veyra_settings). */
typedef struct veyra_settings {
    uint32_t struct_size;
    /* Super resolution */
    uint8_t  sr;                  /* 0/1 */
    uint32_t sr_target;           /* VEYRA_SR_* */
    uint32_t video_sr_quality;    /* Veyra videoSrQuality: 0 DLSS SR, 1-4 RTX Video SR tiers,
                                     5 FSR, 12-15 RTX Video 1:1 Deblur tiers (v8: source size,
                                     no enlargement), 16-19/21/23 Video Effects SR (high
                                     bitrate / streaming), 24 NIS, ... */
    uint32_t dlss_sr_model;
    uint8_t  dual_sr;             /* "double super resolution" */
    uint32_t dual_sr_target;
    uint32_t dual_sr_quality;
    uint32_t sr_prescale;         /* pipeline::SrPrescale: 0 off, 1 720p, 2 900p, 3 1080p, 4 1440p */
    uint8_t  smart_sr;
    /* Denoise and HDR */
    uint8_t  video_denoise;
    float    denoise_luma;        /* 0..1 */
    float    denoise_chroma;      /* 0..1 */
    uint8_t  nr;                  /* DLSS NR layers on/off (layer details stay as configured) */
    uint8_t  video_hdr;           /* RTX Video HDR (TrueHDR) */
    /* Frame generation */
    uint32_t multiplier;          /* 1 = off, 2..8 */
    uint32_t fg_backend;          /* VEYRA_FG_* */
    uint32_t vfg_quality;         /* 0..5, Veyra vfgQuality */
    uint8_t  fg_adaptive;         /* adaptive multiplier */
    uint8_t  pacing_repair;
    uint32_t flow_quality;        /* 0 performance, 1 balanced, 2 quality */
    uint8_t  fg_motion_refine;    /* "Edge Aegis"-style refinement for flow-driven FG */
    uint32_t content_rate;        /* engine::ContentRate: 0 transport, 1 auto dedup, ... */
    uint8_t  subtitle_hold;       /* protect burned-in subtitles during FG */
    uint32_t hud_protect;         /* 0 off, 1 center, 2 regions */
    /* Audio sync */
    uint32_t audio_sync;          /* 0 automatic, 1 manual, 2 off */
    int32_t  audio_offset_ms;
    /* Anti-aliasing (v5): Veyra's AntiAliasSettings, run at source resolution
     * before any enlargement. */
    uint8_t  aa;                  /* 0/1 */
    uint32_t aa_method;           /* 0 FXAA, 1 SMAA, 2 MLAA, 3 DLAA (NVIDIA RTX) */
    uint32_t aa_quality;          /* FXAA 0..2 (medium/high/ultra), SMAA 0..3 (low..ultra); MLAA/DLAA 0 */
    float    aa_mlaa_threshold;   /* MLAA edge threshold 0.02..0.30 */
    float    aa_mlaa_strength;    /* MLAA strength 0..1 */
    uint32_t aa_temporal;         /* SMAA only, experimental: 0 off, 1 T2x, 2 4x */
    /* Debanding (v6): 0 off, 1 low, 2 medium, 3 high. Runs in the video
     * denoise pass at source size; with denoise off the pass only debands. */
    uint32_t deband;
    /* Veyra 2.2.3 controls (v8). The engine ignores each one where it does
     * not apply (EnhancementSettings::active). */
    uint32_t vsr_strength;        /* RTX Video SR model strength 0..100 (100 = full) */
    uint32_t nis_sharpness;       /* NIS (video_sr_quality 24) sharpness 0..100 (Veyra 25) */
    uint32_t vfg_flow_resolution; /* VFG Medium model (vfg_quality 1, 3, 5): flow short edge
                                     540 (default), 720, 864 or 1080; higher = finer motion, heavier */
    uint32_t vfg_high_flow_resolution; /* VFG High model (vfg_quality 2, 3, 4): 540 (default),
                                     480, 448, 416 or 384; lower = lighter */
    uint8_t  fg_border_guard;     /* repair motion entering/leaving the picture edge on
                                     generated frames (all in-graph FG, VFG too); off by default */
    uint8_t  fg_anti_flicker;     /* hold back brightness/sharpness pumping of moving detail on
                                     generated frames; off by default */
} veyra_settings;

/* Live stats for the status bar. Always set struct_size. */
typedef struct veyra_snapshot {
    uint32_t struct_size;
    uint32_t transport;           /* VEYRA_T_* */
    uint64_t session_id;
    double   position_s, duration_s;
    double   fps, nominal_source_fps, playback_speed;
    uint32_t source_width, source_height;
    uint8_t  source_hdr;
    uint8_t  running, failed, gpu_failed, applying;
    uint8_t  sr_active, nr_active, fg_active, video_hdr_active, smart_sr_active;
    uint32_t preview_fg_multiplier;
    int32_t  content_fps;         /* detected content rate after dedup */
    uint64_t frames, generated, preview_skipped;
    double   submission_fps;      /* -1 when unknown */
    double   submission_low1_fps; /* -1 when unknown */
    double   late_ms, late_p95_ms;
    uint32_t display_vrr;         /* 0 unknown .. 4 active */
    double   display_refresh_hz;
    int32_t  fg_multi_frame_max;  /* DLSSG MultiFrameCountMax (5 = 6X) */
    uint8_t  audio_available, muted;
    float    volume;
    char     status[256];         /* UTF-8, engine status line */
    char     backend_warning[256];
    char     source_hdr_label[32];
    /* Audio (v3) */
    uint32_t audio_tracks;        /* audio streams the file offers */
    int32_t  selected_audio_track;
    uint8_t  audio_rebuffering, audio_endpoint_recovering;
    int32_t  audio_endpoint_error; /* HRESULT of the output device, 0 = S_OK */
    uint64_t audio_video_waits;
    /* Variable refresh (v5) */
    uint8_t  vrr_sync;            /* the variable refresh switch is presenting with VRR */
    double   vrr_minimum_hz;      /* lower end of the VRR range when the driver reports it */
    /* Screenshot (v6): set once the last veyra_save_frame has been written;
     * the extension can differ from the request (HDR frames are saved as .jxr). */
    char     saved_frame_path[520];
    /* Variable refresh detail (v7): what the driver and the monitor reported
     * for the screen the video is on, VEYRA_VRR_* bits. */
    uint32_t display_vrr_flags;
    /* Source detail (v10, Veyra 2.2.6): the video codec's FFmpeg name, and the
     * input bitrates of the last whole second played (0 until measured). */
    char     source_video_codec[32];
    uint64_t input_video_bps;
    uint64_t input_audio_bps;
} veyra_snapshot;

/* display_vrr_flags (v7). DRIVER_* are NVIDIA GetVRRInfo flags; CAPS_* are the
 * monitor capabilities NVIDIA reports. */
#define VEYRA_VRR_DRIVER_ENABLED     0x001u
#define VEYRA_VRR_DRIVER_POSSIBLE    0x002u
#define VEYRA_VRR_DRIVER_REQUESTED   0x004u
#define VEYRA_VRR_DRIVER_INDICATOR   0x008u
#define VEYRA_VRR_DRIVER_IN_VRR_MODE 0x010u
#define VEYRA_VRR_CAPS_KNOWN         0x020u
#define VEYRA_VRR_CAPS_SUPPORTS      0x040u
#define VEYRA_VRR_CAPS_CURRENT_MODE  0x080u
#define VEYRA_VRR_CAPS_GSYNC_MODULE  0x100u
#define VEYRA_VRR_AMD                0x200u
#define VEYRA_VRR_SIMULATED          0x400u
#define VEYRA_VRR_KNOWN              0x800u

/* Where the engine looks for its files, and which features have them.
 * Veyra resolves everything from the running .exe: the app root is the first
 * folder at or above it (up to 6 levels) that contains runtime_local/;
 * shaders come from <exe dir>/shaders or <root>/shaders; NVIDIA runtimes from
 * <root>/runtime_local/nvidia (or <root>/runtime/experimental). File checks
 * only: nothing is loaded and the GPU is not touched. */
typedef struct veyra_runtime_info {
    uint32_t struct_size;
    char app_root[520];
    char shader_dir[520];
    char runtime_dir[520];
    char vfg_dir[520];          /* where NVIDIA VFG / Video Effects SR are looked up */
    uint8_t shaders_present;    /* a known core shader (YuvToLinearRgb.dxil) exists */
    uint8_t dlss_sr;            /* nvngx_dlss.dll */
    uint8_t dlss_fg;            /* nvngx_dlssg.dll */
    uint8_t rtx_video_sr;       /* nvngx_vsr.dll in runtime_dir (RTX Video SDK path) */
    uint8_t rtx_video_hdr;      /* nvngx_truehdr.dll in runtime_dir */
    uint8_t vfg;                /* VfgBackend::runtimeAvailable */
    uint8_t vfx_video_sr;       /* VfxSrBackend::runtimeAvailable (high bitrate / streaming SR) */
    uint8_t rtx_video_sr_183;   /* v8: nvngx_vsr.dll in vfg_dir. Veyra 2.2.3 then runs every RTX
                                   Video SR family natively (VSR 1.8.3); the 1:1 Deblur family
                                   (video_sr_quality 12-15) needs it */
} veyra_runtime_info;

VEYRA_API uint32_t veyra_capi_version(void);
/* Veyra's own log file, appended, written synchronously (an async writer
 * thread inside a DLL would hang process exit). Call once, before
 * veyra_create. path: UTF-8. Size-bounded (v8): a file of 16 MiB or more at
 * open, or one that reaches 64 MiB while running, is renamed to
 * <name>.old<ext> (replacing the previous one) and a fresh file starts. */
VEYRA_API int veyra_log_open(const char* path_utf8);
/* v8: writes out what the log holds in memory. Info lines otherwise reach the
 * file only when 250 ms have passed since the last write-out (warnings and
 * errors at once), so call it before ending the process abruptly
 * (TerminateProcess) or the last lines are lost. */
VEYRA_API int veyra_log_flush(void);
VEYRA_API int veyra_runtime_info_get(veyra_runtime_info* out);

/* Settings helpers (pure CPU, no engine needed). */
VEYRA_API void veyra_settings_default(veyra_settings* out);
/* 0 when valid; otherwise VEYRA_E_INVALID and the reason in err (UTF-8). */
VEYRA_API int  veyra_settings_validate(const veyra_settings* s, char* err, uint32_t err_size);

VEYRA_API veyra_engine* veyra_create(void);
VEYRA_API void veyra_destroy(veyra_engine* e);

/* hwnd: the child window to present into (HWND). path: UTF-8 file path or URL. */
VEYRA_API int  veyra_open(veyra_engine* e, void* hwnd, const char* path_utf8);
VEYRA_API int  veyra_stop(veyra_engine* e);
VEYRA_API int  veyra_pause(veyra_engine* e, int paused);
VEYRA_API int  veyra_seek(veyra_engine* e, double seconds);
VEYRA_API int  veyra_set_playback_rate(veyra_engine* e, double rate);
VEYRA_API int  veyra_set_volume(veyra_engine* e, float gain, int muted);
VEYRA_API int  veyra_select_audio_track(veyra_engine* e, uint64_t session_id, int stream_index);

/* Applies s on top of the engine's current settings. Live while playing; also
 * used by the next veyra_open. */
VEYRA_API int  veyra_set_settings(veyra_engine* e, const veyra_settings* s);
VEYRA_API int  veyra_get_settings(veyra_engine* e, veyra_settings* out);
VEYRA_API int  veyra_get_snapshot(veyra_engine* e, veyra_snapshot* out);

/* ---- Audio and subtitle tracks (v4) ----------------------------------- */

typedef struct veyra_track_info {
    uint32_t struct_size;
    int32_t  stream_index;        /* container stream (-1 for external files) */
    uint8_t  embedded;            /* subtitle: inside the video file */
    uint8_t  usable;              /* subtitle: has cues we can show */
    uint8_t  ass;                 /* subtitle: ASS/SSA (full libass styling) */
    uint8_t  bitmap;              /* subtitle: PGS/VobSub picture subtitles */
    uint32_t channels;            /* audio */
    char     language[32];
    char     name[192];
    char     codec[32];
} veyra_track_info;

/* Audio tracks of the open file. Fills up to `cap`, returns the total count;
 * *selected = stream_index of the playing track (-1 unknown). Select with
 * veyra_select_audio_track(session_id, stream_index). */
VEYRA_API int veyra_audio_tracks(veyra_engine* e, veyra_track_info* out, uint32_t cap, int32_t* selected);

/* Subtitle tracks found so far (embedded tracks load in the background after
 * open; external files are listed first). *selected = list index or -1 (off).
 * *revision changes whenever the list or selection changes. */
VEYRA_API int veyra_sub_tracks(veyra_engine* e, veyra_track_info* out, uint32_t cap, int32_t* selected, uint64_t* revision);
VEYRA_API int veyra_sub_select(veyra_engine* e, int32_t index);           /* -1 = off */
/* v6: a second track shown at the same time (top of the picture, plain text,
 * dialogue only). -1 = off. Rejected for the primary track. Resets with the file. */
VEYRA_API int veyra_sub_select_secondary(veyra_engine* e, int32_t index);
VEYRA_API int veyra_sub_secondary(veyra_engine* e);                       /* index or -1 */
VEYRA_API int veyra_sub_add_file(veyra_engine* e, const char* path_utf8);  /* .srt .ass .ssa .vtt .sup .idx ... */
/* v9: reads the open file's own subtitle tracks from path_utf8 instead (a
 * file or an http:// URL holding the same tracks), in place of what was read
 * from the video so far. VRV's stream mode points it at a Matroska view of
 * only the subtitle blocks already fetched, so the scan fetches nothing. */
VEYRA_API int veyra_sub_scan(veyra_engine* e, const char* path_utf8);
/* First usable track in this language is picked by default ("en", "ja", ...). */
VEYRA_API int veyra_sub_set_language(veyra_engine* e, const char* lang);
/* Viewer style: size multiplier (1.0 = default), background box, extra bottom
 * margin (logical px), per-track delay (ms, positive = later). */
VEYRA_API int veyra_sub_set_view(veyra_engine* e, double scale, int background, int bottom_margin);
VEYRA_API int veyra_sub_set_offset(veyra_engine* e, int32_t offset_ms);
/* Call on the UI thread ~30x/s while playing: collects loaded tracks and
 * draws the current subtitles into the video's swap chain (Veyra 2.2.5's
 * in-swapchain compositor; no window sits over the video). */
VEYRA_API int veyra_sub_tick(veyra_engine* e);

/* ---- Presentation and G-SYNC (v5) ------------------------------------- */

/* Veyra PresentationSettings (the parts VRV uses). With variable_refresh on
 * and the monitor able to run VRR, Automatic presents with V-Sync inside the
 * VRR range: frames show as they arrive, without tearing. */
typedef struct veyra_presentation {
    uint32_t struct_size;
    uint8_t  variable_refresh;    /* 0/1 */
    uint32_t display_sync;        /* 0 tearing, 1 vsync, 2 automatic (Veyra default) */
    uint8_t  fullscreen;          /* v8: the video window is fullscreen. The engine restarts
                                     its scanout/composition measurements on a change (the
                                     automatic GPU priority below reads them) */
} veyra_presentation;
VEYRA_API int veyra_set_presentation(veyra_engine* e, const veyra_presentation* p);
VEYRA_API int veyra_get_presentation(veyra_engine* e, veyra_presentation* out);

/* ---- GPU scheduling priority (v8) ------------------------------------- */

/* Process-wide (no engine needed): this process's Windows GPU scheduling
 * class (D3DKMTSetProcessSchedulingPriorityClass), Veyra gfx::GpuPriority.
 * Veyra's default is High. Applied as soon as a GPU session exists (Pending
 * until then; every open applies the current request again).
 * automatic = 1 marks an automatic choice (Veyra's "Auto": High in a window,
 * Realtime in fullscreen): an automatic Realtime stays at High until the
 * engine has seen the video presented without desktop composition (overlay or
 * independent flip) for 2 s. Whenever Realtime is in effect, the engine's
 * overload guard holds it at High while the GPU is overloaded (frames late,
 * frame generation stepping down, GPU utilisation >= 92 % as reported with
 * veyra_report_gpu_utilization, or a slow Present -> scanout), so other
 * programs and the desktop keep running. */
enum { VEYRA_GPU_NORMAL = 2, VEYRA_GPU_HIGH = 4, VEYRA_GPU_REALTIME = 5 };
enum { VEYRA_GPU_PENDING = 0, VEYRA_GPU_APPLIED = 1, VEYRA_GPU_UNAVAILABLE = 2, VEYRA_GPU_REJECTED = 3 };
typedef struct veyra_gpu_priority {
    uint32_t struct_size;
    uint32_t requested;           /* VEYRA_GPU_NORMAL/HIGH/REALTIME */
    int32_t  actual;              /* class in effect (2/4/5), -1 unknown */
    uint32_t state;               /* VEYRA_GPU_PENDING .. VEYRA_GPU_REJECTED */
    uint32_t ntstatus;            /* the scheduler's last status, 0 = success */
    uint64_t revision;            /* changes with every request or state change */
    uint8_t  automatic;           /* the request is an automatic one */
    uint8_t  capped;              /* in effect below the request (a cap, the overload guard) */
    uint8_t  overload_capped;     /* the overload guard holds Realtime at High */
    uint8_t  auto_held;           /* automatic Realtime held at High (composition not confirmed) */
} veyra_gpu_priority;
VEYRA_API int veyra_gpu_priority_request(uint32_t priority, int automatic);
/* Retries a Pending request first (as Veyra's app does every 2 s). */
VEYRA_API int veyra_gpu_priority_get(veyra_gpu_priority* out);
/* The busiest GPU engine's utilisation in percent (< 0 = unknown), about
 * once a second while playing: one of the overload guard's inputs. */
VEYRA_API int veyra_report_gpu_utilization(veyra_engine* e, double percent);

/* NVIDIA driver profile that allows G-SYNC for this exe in windowed and
 * full-screen mode (Veyra gfx::NvidiaVrrProfile). Touches only a profile tied
 * to this exe's exact path; writes re-check `expected` first and verify after.
 * The caller saves the snapshot from inspect BEFORE repair, to restore later. */
enum { VEYRA_VRR_OK = 0, VEYRA_VRR_UNAVAILABLE = 1, VEYRA_VRR_DRIVER = 2, VEYRA_VRR_UNSAFE = 3,
       VEYRA_VRR_CHANGED = 4, VEYRA_VRR_VERIFICATION = 5, VEYRA_VRR_BUSY = 6 };
typedef struct veyra_vrr_profile {
    uint32_t struct_size;
    char     executable[1024];    /* UTF-8, lower-case full path */
    char     profile_name[1024];
    uint8_t  exists, isolated, configured;
    uint32_t setting_count;
    uint32_t value[2];  uint8_t local[2];          /* this exe's two VRR settings */
    uint32_t global_value[2]; uint8_t global_local[2];
    int32_t  error;               /* VEYRA_VRR_* */
    int32_t  driver_status;       /* NvAPI status; -175 = needs administrator */
    uint8_t  changed;             /* a write changed the driver settings */
} veyra_vrr_profile;
VEYRA_API int veyra_vrr_profile_inspect(veyra_vrr_profile* out);
VEYRA_API int veyra_vrr_profile_repair(const veyra_vrr_profile* expected, veyra_vrr_profile* out);
VEYRA_API int veyra_vrr_profile_restore(const veyra_vrr_profile* original, const veyra_vrr_profile* expected, veyra_vrr_profile* out);

/* ---- Audio output device (v5) ----------------------------------------- */

/* Process-wide (no engine needed). Empty id = follow the Windows default;
 * a chosen device that disappears falls back to the default and is used again
 * when it returns. Changing it rebuilds the live output in place. */
typedef struct veyra_audio_device {
    uint32_t struct_size;
    char     id[512];             /* UTF-8 endpoint id */
    char     name[256];
    uint8_t  is_default;          /* the Windows default output */
} veyra_audio_device;
/* Fills up to cap, returns the total number of active output devices. */
VEYRA_API int veyra_audio_outputs(veyra_audio_device* out, uint32_t cap);
VEYRA_API int veyra_set_audio_output(const char* id_utf8);        /* "" or NULL = Windows default */
VEYRA_API int veyra_set_stereo_downmix(int on);
/* v6: loudness levelling before the volume: 0 off, 1 level (gentle), 2 night
 * (strong). Applies live on the next render period. */
VEYRA_API int veyra_set_audio_leveling(uint32_t mode);
typedef struct veyra_audio_active {
    uint32_t struct_size;
    char     id[512];
    char     name[256];
    uint8_t  valid;               /* a renderer has opened */
    uint8_t  fallback;            /* the chosen device is missing: playing on the default */
    uint8_t  downmix;
    uint32_t channels;
} veyra_audio_active;
VEYRA_API int veyra_audio_active_output(veyra_audio_active* out);

/* ---- Chapters, screenshots, seek thumbnails (v6) ---------------------- */

typedef struct veyra_chapter {
    uint32_t struct_size;
    double   start_s, end_s;
    char     title[256];          /* UTF-8, "" when the file has none */
} veyra_chapter;
/* Chapters of a media file (FFmpeg demuxer; no engine needed). Fills up to
 * cap, returns the total count (0 = none), VEYRA_E_REJECTED if unreadable. */
VEYRA_API int veyra_chapters(const char* path_utf8, veyra_chapter* out, uint32_t cap);

/* Saves the frame on screen (after all effects) to path (UTF-8, .png); the
 * written path appears in veyra_snapshot.saved_frame_path. */
VEYRA_API int veyra_save_frame(veyra_engine* e, const char* path_utf8);

/* Seek-bar previews: a separate small CPU decoder on its own file handle,
 * independent of playback. get() decodes the keyframe at or before `seconds`
 * into w x h RGBA (out_rgba: w*h*4 bytes). Use from one thread at a time. */
typedef struct veyra_thumbs veyra_thumbs;
VEYRA_API veyra_thumbs* veyra_thumbs_open(const char* path_utf8);
VEYRA_API int  veyra_thumbs_get(veyra_thumbs* t, double seconds, uint32_t w, uint32_t h, uint8_t* out_rgba);
/* Source size and display aspect (width / height after sample aspect). */
VEYRA_API int  veyra_thumbs_info(veyra_thumbs* t, uint32_t* width, uint32_t* height, double* display_aspect);
VEYRA_API void veyra_thumbs_close(veyra_thumbs* t);

#ifdef __cplusplus
}
#endif
#endif /* VEYRA_CAPI_H */
