// VRV (REBORN) engine bridge: C ABI over veyra::engine::EngineController.
// See include/veyra_capi.h for the contract.
#define VEYRA_CAPI_BUILD 1
#include "veyra_capi.h"

#include "veyra/engine/EngineController.h"
#include "veyra/engine/EnhancementSettings.h"
#include "veyra/RuntimePaths.h"
#include "veyra/Log.h"
#include "veyra/pipeline/VfgBackend.h"
#include "veyra/pipeline/VfxSrBackend.h"
#include "veyra/gfx/NvidiaVrrProfile.h"
#include "veyra/gfx/GpuSchedulingPriority.h"
#include "veyra/sink/WasapiAudioSink.h"

extern "C" {
#include <libavcodec/avcodec.h>
#include <libavformat/avformat.h>
#include <libswscale/swscale.h>
}

#include "veyra/engine/Subtitles.h"
#include "SubtitleOverlay.h"   // Veyra's own renderer (apps/veyra/ui), reused as-is

#include <filesystem>

#include <windows.h>
#include <gdiplus.h>
#include <algorithm>
#include <cmath>
#include <cstring>
#include <cwctype>
#include <mutex>
#include <string>

using veyra::engine::EngineController;
using veyra::engine::EnhancementSettings;
using veyra::engine::PlayerOptions;
using veyra::engine::PlayerSnapshot;

// Subtitle state, mirroring Veyra's src/ui/bridge/Subtitles.cpp: one loader
// for the video file's own tracks, one for files the viewer adds. External
// tracks are listed first (indices 0..external-1), then the loaded ones.
struct SubState {
    std::unique_ptr<veyra::engine::SubtitleLoader> loader, fileLoader;
    uint64_t generation = 0, fileGeneration = 0;
    std::vector<veyra::engine::SubtitleTrack> tracks;
    size_t external = 0, loaded = 0;
    int primary = -1;
    int secondary = -1;           // v6: a second track at once (top, plain text); -1 off
    bool chosen = false;          // the viewer picked a track (or Off)
    std::wstring pendingFile;
    std::wstring language = L"en";
    HWND video = nullptr;
    // Veyra 2.2.5 draws subtitles inside the video swap chain: the rasterizer
    // turns the lines into a cropped image the presenter blends into each
    // frame. No separate window sits over the video any more.
    std::unique_ptr<veyra::ui::SubtitleRasterizer> rasterizer;
    double scale = 1.0;
    bool background = false;
    int bottomMargin = 0;
    uint64_t revision = 1;
};

struct veyra_engine {
    EngineController controller;
    std::mutex mutex;            // guards `settings`
    EnhancementSettings settings; // what the next open uses; mirrors live requests
    std::mutex subMutex;         // guards `sub`
    SubState sub;
};

namespace {

std::wstring widen(const char* s) {
    if (!s) return {};
    const int n = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, s, -1, nullptr, 0);
    if (n <= 0) return {};
    std::wstring w(size_t(n - 1), L'\0');
    MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, s, -1, w.data(), n);
    return w;
}

void copyUtf8(char* dst, size_t cap, const std::wstring& src) {
    if (!dst || !cap) return;
    dst[0] = 0;
    if (src.empty()) return;
    int n = WideCharToMultiByte(CP_UTF8, 0, src.c_str(), int(src.size()), dst, int(cap - 1), nullptr, nullptr);
    if (n <= 0) {  // too long: convert, then cut on a UTF-8 boundary
        std::string full(size_t(WideCharToMultiByte(CP_UTF8, 0, src.c_str(), int(src.size()), nullptr, 0, nullptr, nullptr)), '\0');
        WideCharToMultiByte(CP_UTF8, 0, src.c_str(), int(src.size()), full.data(), int(full.size()), nullptr, nullptr);
        size_t cut = cap - 1;
        while (cut > 0 && (uint8_t(full[cut]) & 0xC0) == 0x80) --cut;
        std::memcpy(dst, full.data(), cut);
        n = int(cut);
    }
    dst[n] = 0;
}

void copyUtf8(char* dst, size_t cap, const std::string& src) {
    if (!dst || !cap) return;
    const size_t n = std::min(cap - 1, src.size());
    std::memcpy(dst, src.data(), n);
    dst[n] = 0;
}

bool sized(const veyra_settings* s) { return s && s->struct_size == sizeof(veyra_settings); }

// Debanding levels -> (threshold, ring radius px, grain), on sqrt(linear)
// values. Medium is close to mpv's defaults (threshold 48/16384, range 16,
// grain 32/8192); low and high step either side of it.
struct DebandLevel { float threshold, range, grain; };
constexpr DebandLevel kDeband[4] = {{0.0f, 16.0f, 0.0f}, {0.0025f, 12.0f, 0.002f}, {0.0040f, 16.0f, 0.003f}, {0.0065f, 24.0f, 0.004f}};
uint32_t debandLevelOf(const veyra::engine::VideoDenoiseSettings& v) {
    if (v.debandThreshold <= 0.0f) return 0;
    uint32_t best = 1;
    for (uint32_t i = 2; i < 4; ++i)
        if (std::abs(kDeband[i].threshold - v.debandThreshold) < std::abs(kDeband[best].threshold - v.debandThreshold)) best = i;
    return best;
}

void toFlat(const EnhancementSettings& in, veyra_settings& o) {
    o = {};
    o.struct_size = sizeof(veyra_settings);
    o.sr = in.sr;
    o.sr_target = uint32_t(in.srTarget);
    o.video_sr_quality = in.videoSrQuality;
    o.dlss_sr_model = in.dlssSrModel;
    o.dual_sr = in.dualSrEnabled;
    o.dual_sr_target = uint32_t(in.dualSrTarget);
    o.dual_sr_quality = in.dualSrQuality;
    o.sr_prescale = uint32_t(in.srPrescale);
    o.smart_sr = in.smartSr;
    o.video_denoise = in.videoDenoiseEnabled;
    o.denoise_luma = in.videoDenoise.luma;
    o.denoise_chroma = in.videoDenoise.chroma;
    o.nr = in.nr;
    o.video_hdr = in.videoHdr.enabled;
    o.multiplier = in.multiplier;
    o.fg_backend = uint32_t(in.frameGenerationBackend);
    o.vfg_quality = in.vfgQuality;
    o.fg_adaptive = in.fgAdaptive;
    o.pacing_repair = in.pacingRepair;
    o.flow_quality = uint32_t(in.flow);
    o.fg_motion_refine = in.fgMotionRefine;
    o.content_rate = uint32_t(in.content);
    o.subtitle_hold = in.subtitleHold;
    o.hud_protect = uint32_t(in.hudProtect);
    o.audio_sync = uint32_t(in.audioSync);
    o.audio_offset_ms = in.audioOffsetMs;
    o.aa = in.antiAlias.enabled;
    o.aa_method = uint32_t(in.antiAlias.method);
    o.aa_quality = in.antiAlias.quality;
    o.aa_mlaa_threshold = in.antiAlias.mlaaThreshold;
    o.aa_mlaa_strength = in.antiAlias.mlaaStrength;
    o.aa_temporal = uint32_t(in.antiAlias.temporal);
    // The pass runs for debanding alone with zero denoise strength: that is
    // "denoise off" to the caller.
    o.deband = debandLevelOf(in.videoDenoise);
    if (o.deband && in.videoDenoise.luma == 0.0f && in.videoDenoise.chroma == 0.0f) {
        o.video_denoise = 0;
        o.denoise_luma = 0.20f;
        o.denoise_chroma = 0.60f;
    }
    // v8: Veyra 2.2.3 controls.
    o.vsr_strength = in.vsrStrength;
    o.nis_sharpness = in.nisSharpness;
    o.vfg_flow_resolution = in.vfgFlowResolution;
    o.vfg_high_flow_resolution = in.vfgHighFlowResolution;
    o.fg_border_guard = in.fgBorderGuard;
    o.fg_anti_flicker = in.fgAntiFlicker;
}

// Overlay the flat fields onto `base`; everything else in base is kept.
EnhancementSettings fromFlat(EnhancementSettings base, const veyra_settings& s) {
    using namespace veyra;
    base.sr = s.sr != 0;
    base.srTarget = pipeline::SrTarget(s.sr_target);
    base.videoSrQuality = s.video_sr_quality;
    base.dlssSrModel = s.dlss_sr_model;
    base.dualSrEnabled = s.dual_sr != 0;
    base.dualSrTarget = pipeline::SrTarget(s.dual_sr_target);
    base.dualSrQuality = s.dual_sr_quality;
    base.srPrescale = pipeline::SrPrescale(s.sr_prescale);
    base.smartSr = s.smart_sr != 0;
    base.videoDenoiseEnabled = s.video_denoise != 0;
    base.videoDenoise.luma = s.denoise_luma;
    base.videoDenoise.chroma = s.denoise_chroma;
    base.nr = s.nr != 0;
    // NR (DLSS 5's neural noise reduction): VRV installs only NVIDIA's signed
    // 310.8.0.0 runtime, in runtime_local\nvidia\nr-original (RTX 50), never
    // the community builds Veyra's default slot holds: use that slot when the
    // file is there.
    if (base.nr) {
        std::error_code ec;
        if (std::filesystem::is_regular_file(runtime::localRuntimeDirectory() / L"nr-original" / L"nvngx_dlssnr.dll", ec))
            base.nrRuntime = engine::NrRuntime::NvidiaOriginal;
    }
    base.videoHdr.enabled = s.video_hdr != 0;
    base.multiplier = s.multiplier;
    base.frameGenerationBackend = engine::FrameGenerationBackend(s.fg_backend);
    base.vfgQuality = s.vfg_quality;
    base.fgAdaptive = s.fg_adaptive != 0;
    base.pacingRepair = s.pacing_repair != 0;
    base.flow = engine::FlowQuality(s.flow_quality);
    base.fgMotionRefine = s.fg_motion_refine != 0;
    base.content = engine::ContentRate(s.content_rate);
    base.subtitleHold = s.subtitle_hold != 0;
    base.hudProtect = engine::HudProtectMode(uint8_t(s.hud_protect));
    base.audioSync = engine::AudioSyncMode(s.audio_sync);
    base.audioOffsetMs = s.audio_offset_ms;
    base.antiAlias.enabled = s.aa != 0;
    base.antiAlias.method = engine::AntiAliasMethod(uint8_t(s.aa_method));
    base.antiAlias.quality = uint8_t(s.aa_quality);
    base.antiAlias.mlaaThreshold = s.aa_mlaa_threshold;
    base.antiAlias.mlaaStrength = s.aa_mlaa_strength;
    base.antiAlias.temporal = engine::AntiAliasTemporal(uint8_t(s.aa_temporal));
    // Debanding shares the denoise pass: it runs for either, and with denoise
    // off its strengths are zero so the pass only debands.
    const DebandLevel& d = kDeband[s.deband <= 3 ? s.deband : 0];
    base.videoDenoise.debandThreshold = d.threshold;
    base.videoDenoise.debandRange = d.range;
    base.videoDenoise.debandGrain = d.grain;
    if (s.deband && !s.video_denoise) {
        base.videoDenoiseEnabled = true;
        base.videoDenoise.luma = 0.0f;
        base.videoDenoise.chroma = 0.0f;
    }
    // v8: Veyra 2.2.3 controls (EnhancementSettings::validate checks the values).
    base.vsrStrength = s.vsr_strength;
    base.nisSharpness = s.nis_sharpness;
    base.vfgFlowResolution = s.vfg_flow_resolution;
    base.vfgHighFlowResolution = s.vfg_high_flow_resolution;
    base.fgBorderGuard = s.fg_border_guard != 0;
    base.fgAntiFlicker = s.fg_anti_flicker != 0;
    // Veyra 2.2.4 added a DirectML "Performance Optimized" VFG and turns it on
    // by default. VRV doesn't build it (no ONNX Runtime/DirectML), so VFG runs
    // on CUDA. Say so here: the graph trusts this switch when it skips the
    // border guard pass and sizes VRAM, without checking DirectML was built.
    base.vfgPerfOptimized = false;
    ++base.revision;
    return base;
}

// Enum values outside their range never reach EnhancementSettings::validate
// (casting first would be UB-adjacent for scoped enums used as indices).
const char* rangeError(const veyra_settings& s) {
    if (s.sr_target > 5 || s.dual_sr_target > 5) return "sr_target out of range";
    if (s.sr_prescale > 4) return "sr_prescale out of range";
    if (s.fg_backend > 7) return "fg_backend out of range";
    if (s.flow_quality > 2) return "flow_quality out of range";
    if (s.content_rate > 6) return "content_rate out of range";
    if (s.hud_protect > 2) return "hud_protect out of range";
    if (s.audio_sync > 2) return "audio_sync out of range";
    if (s.multiplier < 1) return "multiplier must be >= 1";
    if (s.aa_method > 3) return "aa_method out of range";
    if (s.aa_quality > 3) return "aa_quality out of range";
    if (s.aa_temporal > 2) return "aa_temporal out of range";
    if (s.deband > 3) return "deband out of range";
    return nullptr;
}

template <class F> int guarded(F&& f) {
    try { return f(); } catch (...) { return VEYRA_E_EXCEPTION; }
}

// Takes the subtitles off the picture. The presenter keeps blending the last
// published image until another replaces it, and the rasterizer would call the
// same lines "unchanged", so both are reset. Caller holds subMutex.
void clearSubtitles(veyra_engine& e) {
    if (e.sub.rasterizer) e.sub.rasterizer->clearCache();
    auto& mailbox = e.controller.displayOverlays().subtitles;
    if (mailbox.serial() != 0) mailbox.publish({});
}

}  // namespace

// For veyra_stream.cpp (an enhanced stream instead of a window).
#include "stream_settings.h"
std::string vrv::settingsFrom(const veyra_settings& from, EnhancementSettings& to) {
    if (!sized(&from)) return "struct_size mismatch";
    if (const char* r = rangeError(from)) return r;
    to = fromFlat(EnhancementSettings{}, from);
    return to.validate();
}

extern "C" {

uint32_t veyra_capi_version(void) { return VEYRA_CAPI_VERSION; }

int veyra_log_open(const char* path_utf8) {
    if (!path_utf8) return VEYRA_E_ARG;
    return guarded([&]() -> int {
        const auto path = widen(path_utf8);
        if (path.empty()) return VEYRA_E_ARG;
        // Synchronous on purpose: the Logger singleton lives in this DLL, so
        // its destructor runs at DLL unload, after Windows has ended other
        // threads; with startAsync() it would wait on its dead writer thread
        // forever (seen as a hang on exit, 2026-11-28).
        auto& logger = veyra::Logger::instance();
        // Bounded like Veyra's own app log (apps/veyra-qml/main.cpp): a file of
        // 16 MiB or more at start, or one reaching 64 MiB while running, becomes
        // <name>.old<ext> (replacing the previous one) and a fresh file starts.
        // Before this the log only grew (95.8 MB after six days of use,
        // 2026-11-28 to 2026-12-04).
        logger.setRotation(16ull << 20, 64ull << 20);
        if (!logger.openFile(path, true)) return VEYRA_E_REJECTED;
        // No console in a windowed app; and a first line proves the file works.
        logger.setConsoleEnabled(false);
        veyra::log::info("vrv", std::format("log opened; capi v{} pid {}", VEYRA_CAPI_VERSION, GetCurrentProcessId()));
        logger.flush();
        return VEYRA_OK;
    });
}

int veyra_log_flush(void) {
    // Synchronous logger: takes the sink lock and fflushes (Logger::flush).
    return guarded([&]() -> int {
        veyra::Logger::instance().flush();
        return VEYRA_OK;
    });
}

int veyra_runtime_info_get(veyra_runtime_info* out) {
    if (!out || out->struct_size != sizeof(veyra_runtime_info)) return VEYRA_E_ARG;
    return guarded([&]() -> int {
        namespace fs = std::filesystem;
        namespace rt = veyra::runtime;
        veyra_runtime_info o{};
        o.struct_size = sizeof(veyra_runtime_info);
        const auto root = rt::applicationRoot();
        const auto shaders = rt::shaderDirectory();
        const auto runtime = rt::localRuntimeDirectory();
        const auto rootW = fs::absolute(runtime).lexically_normal().wstring();
        const auto vfg = veyra::pipeline::VfgBackend::runtimeDirectory(rootW);
        copyUtf8(o.app_root, sizeof o.app_root, root.wstring());
        copyUtf8(o.shader_dir, sizeof o.shader_dir, shaders.wstring());
        copyUtf8(o.runtime_dir, sizeof o.runtime_dir, rootW);
        copyUtf8(o.vfg_dir, sizeof o.vfg_dir, vfg);
        std::error_code ec;
        auto has = [&](const fs::path& p) { return uint8_t(fs::is_regular_file(p, ec)); };
        o.shaders_present = has(shaders / L"YuvToLinearRgb.dxil");
        o.dlss_sr = has(runtime / L"nvngx_dlss.dll");
        o.dlss_fg = has(runtime / L"nvngx_dlssg.dll");
        o.rtx_video_sr = has(runtime / L"nvngx_vsr.dll");
        o.rtx_video_hdr = has(runtime / L"nvngx_truehdr.dll");
        o.vfg = veyra::pipeline::VfgBackend::runtimeAvailable(rootW);
        o.vfx_video_sr = veyra::pipeline::VfxSrBackend::runtimeAvailable(rootW);
        // The check EnhanceGraph's resolveVsr183Directory makes (2.2.3).
        o.rtx_video_sr_183 = !vfg.empty() && has(fs::path(vfg) / L"nvngx_vsr.dll");
        *out = o;
        return VEYRA_OK;
    });
}

void veyra_settings_default(veyra_settings* out) {
    if (out) toFlat(EnhancementSettings{}, *out);
}

int veyra_settings_validate(const veyra_settings* s, char* err, uint32_t err_size) {
    return guarded([&]() -> int {
        if (!sized(s)) { copyUtf8(err, err_size, std::string("struct_size mismatch")); return VEYRA_E_ARG; }
        if (const char* r = rangeError(*s)) { copyUtf8(err, err_size, std::string(r)); return VEYRA_E_INVALID; }
        const auto full = fromFlat(EnhancementSettings{}, *s);
        const auto why = full.validate();
        copyUtf8(err, err_size, why);
        return why.empty() ? VEYRA_OK : VEYRA_E_INVALID;
    });
}

veyra_engine* veyra_create(void) {
    try { return new veyra_engine(); } catch (...) { return nullptr; }
}

void veyra_destroy(veyra_engine* e) {
    if (!e) return;
    try { e->controller.stop(); } catch (...) {}
    delete e;
}

int veyra_open(veyra_engine* e, void* hwnd, const char* path_utf8) {
    if (!e || !hwnd || !path_utf8) return VEYRA_E_ARG;
    return guarded([&]() -> int {
        const auto path = widen(path_utf8);
        if (path.empty()) return VEYRA_E_ARG;
        EnhancementSettings s;
        { std::lock_guard lock(e->mutex); s = e->settings; }
        e->controller.open(static_cast<HWND>(hwnd), path, PlayerOptions::from(s));
        // New file: forget the old tracks and scan this one's in the background.
        std::lock_guard lock(e->subMutex);
        auto& sub = e->sub;
        sub.video = static_cast<HWND>(hwnd);
        sub.tracks.clear(); sub.external = sub.loaded = 0;
        sub.primary = sub.secondary = -1; sub.chosen = false; sub.pendingFile.clear();
        if (sub.fileLoader) sub.fileGeneration = sub.fileLoader->requestFile(L"");
        if (!sub.loader) sub.loader = std::make_unique<veyra::engine::SubtitleLoader>();
        sub.generation = sub.loader->request(path);
        ++sub.revision;
        return VEYRA_OK;
    });
}

int veyra_stop(veyra_engine* e) {
    if (!e) return VEYRA_E_ARG;
    return guarded([&]() -> int {
        e->controller.stop();
        std::lock_guard lock(e->subMutex);
        auto& sub = e->sub;
        clearSubtitles(*e);
        sub.tracks.clear(); sub.external = sub.loaded = 0; sub.primary = sub.secondary = -1; sub.chosen = false;
        ++sub.revision;
        return VEYRA_OK;
    });
}

int veyra_pause(veyra_engine* e, int paused) {
    if (!e) return VEYRA_E_ARG;
    return guarded([&]() -> int { e->controller.pause(paused != 0); return VEYRA_OK; });
}

int veyra_seek(veyra_engine* e, double seconds) {
    if (!e) return VEYRA_E_ARG;
    return guarded([&]() -> int { e->controller.seek(seconds); return VEYRA_OK; });
}

int veyra_set_playback_rate(veyra_engine* e, double rate) {
    if (!e) return VEYRA_E_ARG;
    return guarded([&]() -> int { return e->controller.setPlaybackRate(rate) ? VEYRA_OK : VEYRA_E_REJECTED; });
}

int veyra_set_volume(veyra_engine* e, float gain, int muted) {
    if (!e) return VEYRA_E_ARG;
    return guarded([&]() -> int { e->controller.setVolume(gain, muted != 0); return VEYRA_OK; });
}

int veyra_select_audio_track(veyra_engine* e, uint64_t session_id, int stream_index) {
    if (!e) return VEYRA_E_ARG;
    return guarded([&]() -> int {
        return e->controller.selectAudioTrack(session_id, stream_index) ? VEYRA_OK : VEYRA_E_REJECTED;
    });
}

int veyra_set_settings(veyra_engine* e, const veyra_settings* s) {
    if (!e || !sized(s)) return VEYRA_E_ARG;
    return guarded([&]() -> int {
        if (rangeError(*s)) return VEYRA_E_INVALID;
        EnhancementSettings next;
        { std::lock_guard lock(e->mutex); next = fromFlat(e->settings, *s); }
        if (!next.validate().empty()) return VEYRA_E_INVALID;
        // A live session takes it now; with nothing open it is kept for the next open.
        const auto snap = e->controller.snapshot();
        if (snap.running && !e->controller.requestSettings(next)) return VEYRA_E_REJECTED;
        std::lock_guard lock(e->mutex);
        e->settings = next;
        return VEYRA_OK;
    });
}

int veyra_get_settings(veyra_engine* e, veyra_settings* out) {
    if (!e || !out) return VEYRA_E_ARG;
    return guarded([&]() -> int {
        std::lock_guard lock(e->mutex);
        toFlat(e->settings, *out);
        return VEYRA_OK;
    });
}

int veyra_get_snapshot(veyra_engine* e, veyra_snapshot* out) {
    if (!e || !out || out->struct_size != sizeof(veyra_snapshot)) return VEYRA_E_ARG;
    return guarded([&]() -> int {
        const PlayerSnapshot p = e->controller.snapshot();
        veyra_snapshot o{};
        o.struct_size = sizeof(veyra_snapshot);
        o.transport = uint32_t(p.transport);
        o.session_id = p.sessionId;
        o.position_s = p.position; o.duration_s = p.duration;
        o.fps = p.fps; o.nominal_source_fps = p.nominalSourceFps; o.playback_speed = p.playbackSpeed;
        o.source_width = p.sourceWidth; o.source_height = p.sourceHeight;
        o.source_hdr = p.sourceHdr;
        o.running = p.running; o.failed = p.failed; o.gpu_failed = p.gpuFailed; o.applying = p.applying;
        o.sr_active = p.srActive; o.nr_active = p.nrActive; o.fg_active = p.fgActive;
        o.video_hdr_active = p.videoHdrActive; o.smart_sr_active = p.smartSrActive;
        o.preview_fg_multiplier = p.previewFgMultiplier;
        o.content_fps = p.contentFps;
        o.frames = p.frames; o.generated = p.generated; o.preview_skipped = p.previewSkipped;
        o.submission_fps = p.submissionFps.value_or(-1.0);
        o.submission_low1_fps = p.submissionLow1Fps.value_or(-1.0);
        o.late_ms = p.lateMs; o.late_p95_ms = p.lateP95Ms;
        o.display_vrr = p.displayVrr; o.display_refresh_hz = p.displayFgRefreshHz;
        o.fg_multi_frame_max = p.fgMultiFrameMax;
        o.audio_available = p.audioAvailable; o.muted = p.muted; o.volume = p.volume;
        copyUtf8(o.status, sizeof o.status, p.status);
        copyUtf8(o.backend_warning, sizeof o.backend_warning, p.backendWarning);
        copyUtf8(o.source_hdr_label, sizeof o.source_hdr_label, p.sourceHdrLabel);
        o.audio_tracks = uint32_t(p.audioTracks.size());
        o.selected_audio_track = p.selectedAudioTrack;
        o.audio_rebuffering = p.audioRebuffering;
        o.audio_endpoint_recovering = p.audioEndpointRecovering;
        o.audio_endpoint_error = int32_t(p.audioEndpointError);
        o.audio_video_waits = p.audioVideoWaits;
        o.vrr_sync = p.presentationVrrSync;
        o.vrr_minimum_hz = p.displayVrrMinimumHz;
        o.display_vrr_flags = p.displayVrrFlags;
        copyUtf8(o.saved_frame_path, sizeof o.saved_frame_path, p.savedFramePath);
        copyUtf8(o.source_video_codec, sizeof o.source_video_codec, p.sourceVideoCodec);
        o.input_video_bps = p.inputVideoBps;
        o.input_audio_bps = p.inputAudioBps;
        *out = o;
        return VEYRA_OK;
    });
}

/* ---------------- tracks (v4) ---------------- */

int veyra_audio_tracks(veyra_engine* e, veyra_track_info* out, uint32_t cap, int32_t* selected) {
    if (!e) return VEYRA_E_ARG;
    return guarded([&]() -> int {
        const PlayerSnapshot p = e->controller.snapshot();
        if (selected) *selected = p.selectedAudioTrack;
        for (size_t k = 0; out && k < p.audioTracks.size() && k < cap; ++k) {
            if (out[k].struct_size != sizeof(veyra_track_info)) return VEYRA_E_ARG;
            const auto& t = p.audioTracks[k];
            veyra_track_info o{};
            o.struct_size = sizeof o;
            o.stream_index = t.streamIndex;
            o.channels = t.channels;
            o.usable = 1;
            copyUtf8(o.language, sizeof o.language, t.language);
            copyUtf8(o.name, sizeof o.name, t.title);
            copyUtf8(o.codec, sizeof o.codec, t.codec);
            out[k] = o;
        }
        return int(p.audioTracks.size());
    });
}

namespace {
std::wstring lower(std::wstring s) {
    for (auto& c : s) c = wchar_t(std::towlower(c));
    return s;
}
// "en" matches en / eng / english in the track's language or name.
bool languageMatches(const veyra::engine::SubtitleTrack& t, const std::wstring& want) {
    if (want.empty()) return false;
    static const std::vector<std::vector<std::wstring>> names = {
        {L"en", L"eng", L"english"}, {L"ja", L"jpn", L"japanese"}, {L"es", L"spa", L"spanish"},
        {L"fr", L"fre", L"fra", L"french"}, {L"de", L"ger", L"deu", L"german"}, {L"pt", L"por", L"portuguese"},
        {L"it", L"ita", L"italian"}, {L"ru", L"rus", L"russian"}, {L"zh", L"chi", L"zho", L"chinese"},
        {L"ko", L"kor", L"korean"}, {L"ar", L"ara", L"arabic"}};
    const auto lang = lower(t.language), name = lower(t.name);
    std::vector<std::wstring> keys{want};
    for (const auto& group : names)
        if (std::find(group.begin(), group.end(), want) != group.end()) keys = group;
    for (const auto& k : keys) {
        if (lang == k || lang.rfind(k + L"-", 0) == 0) return true;
        if (k.size() > 3 && name.find(k) != std::wstring::npos) return true;
    }
    return false;
}
std::wstring lowered(std::wstring s) {
    std::transform(s.begin(), s.end(), s.begin(), [](wchar_t c) { return wchar_t(std::towlower(c)); });
    return s;
}

// Release groups list a "Signs & Songs" track (on-screen text only, meant for
// dub viewers) before the full dialogue track. The default pick passes over
// it unless it is all there is.
bool signsOnly(const veyra::engine::SubtitleTrack& t) {
    const std::wstring n = lowered(t.name);
    const bool signs = n.find(L"sign") != std::wstring::npos || n.find(L"song") != std::wstring::npos ||
                       n.find(L"forced") != std::wstring::npos;
    return signs && n.find(L"full") == std::wstring::npos && n.find(L"dialog") == std::wstring::npos;
}

bool japaneseTrack(const veyra::engine::SubtitleTrack& t) {
    const std::wstring l = lowered(t.language), n = lowered(t.name);
    return l == L"jpn" || l == L"ja" || l == L"jp" || n.find(L"japanese") != std::wstring::npos ||
           n.find(L".ja.") != std::wstring::npos || n.find(L".jpn.") != std::wstring::npos;
}

void fillSub(veyra_track_info& o, const veyra::engine::SubtitleTrack& t) {
    o = {};
    o.struct_size = sizeof o;
    o.stream_index = t.streamIndex;
    o.embedded = t.embedded;
    o.usable = t.usable();
    o.ass = t.ass != nullptr;
    o.bitmap = !t.cues.empty() && t.cues.front().bitmap != nullptr;
    copyUtf8(o.language, sizeof o.language, t.language);
    copyUtf8(o.name, sizeof o.name, t.name);
    copyUtf8(o.codec, sizeof o.codec, t.codec);
}
// Poll both loaders and merge results (Veyra Subtitles.cpp tickSubtitles).
void collect(SubState& sub) {
    using veyra::engine::SubtitleTrack;
    if (sub.loader) {
        if (auto result = sub.loader->poll(); result && result->generation == sub.generation) {
            const size_t count = result->tracks.size();
            for (size_t k = 0; k < std::min(sub.loaded, count); ++k)
                result->tracks[k].offsetMs = sub.tracks[sub.external + k].offsetMs;
            sub.tracks.erase(sub.tracks.begin() + std::ptrdiff_t(sub.external),
                             sub.tracks.begin() + std::ptrdiff_t(sub.external + sub.loaded));
            sub.tracks.insert(sub.tracks.begin() + std::ptrdiff_t(sub.external),
                              std::make_move_iterator(result->tracks.begin()), std::make_move_iterator(result->tracks.end()));
            sub.loaded = count;
            if (!sub.chosen) {
                // The wanted language with dialogue first, then the wanted
                // language at all, then any track with dialogue, then any.
                int firstUsable = -1, usableDialogue = -1, firstWanted = -1, wantedDialogue = -1;
                for (size_t k = 0; k < sub.tracks.size(); ++k) {
                    const auto& t = sub.tracks[k];
                    if (!t.usable()) continue;
                    const bool dialogue = !signsOnly(t);
                    if (firstUsable < 0) firstUsable = int(k);
                    if (usableDialogue < 0 && dialogue) usableDialogue = int(k);
                    if (languageMatches(t, sub.language)) {
                        if (firstWanted < 0) firstWanted = int(k);
                        if (wantedDialogue < 0 && dialogue) wantedDialogue = int(k);
                    }
                }
                sub.primary = wantedDialogue >= 0 ? wantedDialogue : firstWanted >= 0 ? firstWanted
                            : usableDialogue >= 0 ? usableDialogue : firstUsable;
            }
            if (sub.secondary >= int(sub.tracks.size()) || sub.secondary == sub.primary) sub.secondary = -1;
            if (result->complete)
                for (const auto& t : sub.tracks)
                    veyra::log::info("subtitle", std::format("track lang={} codec={} embedded={} cues={}",
                        std::string(t.language.begin(), t.language.end()), std::string(t.codec.begin(), t.codec.end()),
                        t.embedded ? 1 : 0, t.cues.size()));
            ++sub.revision;
        }
    }
    if (sub.fileLoader) {
        if (auto result = sub.fileLoader->poll(); result && result->generation == sub.fileGeneration && result->complete && !sub.pendingFile.empty()) {
            sub.pendingFile.clear();
            const bool usable = std::any_of(result->tracks.begin(), result->tracks.end(), [](const auto& t) { return t.usable(); });
            if (usable) {
                const int added = int(result->tracks.size());
                int first = 0;
                while (!result->tracks[size_t(first)].usable()) ++first;
                sub.tracks.insert(sub.tracks.begin(), std::make_move_iterator(result->tracks.begin()), std::make_move_iterator(result->tracks.end()));
                sub.external += size_t(added);
                if (sub.secondary >= 0) sub.secondary += added;
                sub.primary = first;
                sub.chosen = true;
            } else {
                veyra::log::warn("subtitle", "external file has no usable subtitles");
            }
            ++sub.revision;
        }
    }
}
void ensureGdiplus() {
    static ULONG_PTR token = 0;
    if (token) return;
    Gdiplus::GdiplusStartupInput input;
    if (Gdiplus::GdiplusStartup(&token, &input, nullptr) != Gdiplus::Ok) token = 0;
}
}  // namespace

int veyra_sub_tracks(veyra_engine* e, veyra_track_info* out, uint32_t cap, int32_t* selected, uint64_t* revision) {
    if (!e) return VEYRA_E_ARG;
    return guarded([&]() -> int {
        std::lock_guard lock(e->subMutex);
        collect(e->sub);
        if (selected) *selected = e->sub.primary;
        if (revision) *revision = e->sub.revision;
        for (size_t k = 0; out && k < e->sub.tracks.size() && k < cap; ++k) {
            if (out[k].struct_size != sizeof(veyra_track_info)) return VEYRA_E_ARG;
            fillSub(out[k], e->sub.tracks[k]);
        }
        return int(e->sub.tracks.size());
    });
}

int veyra_sub_select(veyra_engine* e, int32_t index) {
    if (!e) return VEYRA_E_ARG;
    return guarded([&]() -> int {
        std::lock_guard lock(e->subMutex);
        if (index >= int(e->sub.tracks.size())) return VEYRA_E_ARG;
        e->sub.primary = index < 0 ? -1 : index;
        if (e->sub.secondary == e->sub.primary) e->sub.secondary = -1;
        e->sub.chosen = true;
        ++e->sub.revision;
        return VEYRA_OK;
    });
}

int veyra_sub_select_secondary(veyra_engine* e, int32_t index) {
    if (!e) return VEYRA_E_ARG;
    return guarded([&]() -> int {
        std::lock_guard lock(e->subMutex);
        auto& sub = e->sub;
        if (index >= int(sub.tracks.size())) return VEYRA_E_ARG;
        if (index >= 0 && (index == sub.primary || !sub.tracks[size_t(index)].usable())) return VEYRA_E_REJECTED;
        sub.secondary = index < 0 ? -1 : index;
        veyra::log::info("subtitle", std::format("primary={} secondary={}", sub.primary, sub.secondary));
        ++sub.revision;
        return VEYRA_OK;
    });
}

int veyra_sub_secondary(veyra_engine* e) {
    if (!e) return -1;
    std::lock_guard lock(e->subMutex);
    return e->sub.secondary;
}

int veyra_sub_add_file(veyra_engine* e, const char* path_utf8) {
    if (!e || !path_utf8) return VEYRA_E_ARG;
    return guarded([&]() -> int {
        const auto path = widen(path_utf8);
        if (path.empty()) return VEYRA_E_ARG;
        std::lock_guard lock(e->subMutex);
        if (!e->sub.fileLoader) e->sub.fileLoader = std::make_unique<veyra::engine::SubtitleLoader>();
        e->sub.pendingFile = path;
        e->sub.fileGeneration = e->sub.fileLoader->requestFile(path);
        return VEYRA_OK;
    });
}

int veyra_sub_scan(veyra_engine* e, const char* path_utf8) {
    if (!e || !path_utf8) return VEYRA_E_ARG;
    return guarded([&]() -> int {
        const auto path = widen(path_utf8);
        if (path.empty()) return VEYRA_E_ARG;
        std::lock_guard lock(e->subMutex);
        auto& sub = e->sub;
        if (!sub.loader) sub.loader = std::make_unique<veyra::engine::SubtitleLoader>();
        // A new request cancels the scan of the video itself; its results, from
        // an older generation, are ignored. The tracks it already listed stay
        // until the new source lists its own.
        sub.generation = sub.loader->request(path);
        veyra::log::info("subtitle", "subtitle tracks read from another source (VRV stream mode)");
        ++sub.revision;
        return VEYRA_OK;
    });
}

int veyra_sub_set_language(veyra_engine* e, const char* lang) {
    if (!e || !lang) return VEYRA_E_ARG;
    return guarded([&]() -> int {
        std::lock_guard lock(e->subMutex);
        e->sub.language = lower(widen(lang));
        return VEYRA_OK;
    });
}

int veyra_sub_set_view(veyra_engine* e, double scale, int background, int bottom_margin) {
    if (!e || !std::isfinite(scale)) return VEYRA_E_ARG;
    return guarded([&]() -> int {
        std::lock_guard lock(e->subMutex);
        e->sub.scale = std::clamp(scale, 0.4, 3.0);
        e->sub.background = background != 0;
        e->sub.bottomMargin = std::clamp(bottom_margin, 0, 400);
        return VEYRA_OK;
    });
}

int veyra_sub_set_offset(veyra_engine* e, int32_t offset_ms) {
    if (!e) return VEYRA_E_ARG;
    return guarded([&]() -> int {
        std::lock_guard lock(e->subMutex);
        auto& sub = e->sub;
        if (sub.primary < 0 || size_t(sub.primary) >= sub.tracks.size()) return VEYRA_E_REJECTED;
        sub.tracks[size_t(sub.primary)].offsetMs = std::clamp(offset_ms, -600000, 600000);
        ++sub.revision;
        return VEYRA_OK;
    });
}

int veyra_sub_tick(veyra_engine* e) {
    if (!e) return VEYRA_E_ARG;
    return guarded([&]() -> int {
        using namespace veyra;
        const PlayerSnapshot s = e->controller.snapshot();
        std::lock_guard lock(e->subMutex);
        auto& sub = e->sub;
        collect(sub);
        if (!sub.video || !IsWindow(sub.video)) {
            clearSubtitles(*e);
            return VEYRA_OK;
        }
        ensureGdiplus();
        if (!sub.rasterizer) sub.rasterizer = std::make_unique<ui::SubtitleRasterizer>();
        // Draw at the swap chain's size (the presenter reports it); before the
        // first frame, at the video window's.
        auto& mailbox = e->controller.displayOverlays().subtitles;
        int width = 0, height = 0;
        if (const uint64_t extent = mailbox.extent.load(std::memory_order_relaxed)) {
            width = int(extent >> 32);
            height = int(uint32_t(extent));
        } else {
            RECT client{};
            GetClientRect(sub.video, &client);
            width = int(client.right);
            height = int(client.bottom);
        }
        const UINT dpi = std::max(96u, GetDpiForWindow(sub.video));
        // A positive offset delays the subtitles (Veyra 2.2.5's sign, and what
        // VRV's "positive shows them later" says): a cue authored at t shows at
        // t + offset, so look the cues up at position - offset.
        std::vector<ui::SubtitleLine> draw;
        // Second track (v6), like mpv's secondary-sid: plain text at the top of
        // the picture, dialogue only, so it never collides with the main track
        // (which keeps its full ASS styling at the bottom). The painter stacks
        // bottom-up, so secondary lines go in first.
        if (s.running && !s.image && sub.secondary >= 0 && size_t(sub.secondary) < sub.tracks.size()) {
            const auto& track = sub.tracks[size_t(sub.secondary)];
            if (track.usable()) {
                const double at = s.position - double(track.offsetMs) / 1000.0;
                // Japanese in a Japanese UI font: the overlay's default, Microsoft
                // YaHei UI, would draw the kanji in their Chinese forms.
                const bool japanese = japaneseTrack(track);
                for (const auto* cue : engine::cuesAt(track, at, 3)) {
                    const int styleAlign = track.styles.empty() ? 2
                        : track.styles[size_t(std::clamp(cue->style, 0, int(track.styles.size()) - 1))].alignment;
                    const int align = cue->alignOverride ? cue->alignOverride : styleAlign;
                    // Signs: positioned (\pos, drawings) or anchored to the top.
                    if (!cue->bitmap && (cue->posX >= 0 || cue->posY >= 0 || align >= 7)) continue;
                    ui::SubtitleLine line;
                    line.text = cue->text; line.bitmap = cue->bitmap;
                    line.secondary = true;
                    if (!cue->bitmap) {
                        line.style = engine::SubtitleStyle{};
                        line.style.alignment = 8;
                        line.style.outlineWidth = 2.0;
                        if (japanese) line.style.font = L"Yu Gothic UI";
                    }
                    draw.push_back(std::move(line));
                }
            }
        }
        if (s.running && !s.image && sub.primary >= 0 && size_t(sub.primary) < sub.tracks.size()) {
            const auto& track = sub.tracks[size_t(sub.primary)];
            if (track.usable()) {
                const double at = s.position - double(track.offsetMs) / 1000.0;
#ifdef VEYRA_HAS_LIBASS
                if (track.ass) {
                    ui::SubtitleLine line;
                    line.ass = track.ass; line.assTimeMs = at * 1000.0;
                    line.text = engine::textAt(track, at);
                    draw.push_back(std::move(line));
                } else
#endif
                for (const auto* cue : engine::cuesAt(track, at, 3)) {
                    ui::SubtitleLine line;
                    line.text = cue->text; line.bitmap = cue->bitmap;
                    line.style = track.styles.empty() ? engine::SubtitleStyle{}
                               : track.styles[size_t(std::clamp(cue->style, 0, int(track.styles.size()) - 1))];
                    if (cue->alignOverride) line.style.alignment = cue->alignOverride;
                    line.alignOverride = cue->alignOverride;
                    line.posX = cue->posX >= 0 ? cue->posX / std::max(1.0, track.scriptWidth) : -1.0;
                    line.posY = cue->posY >= 0 ? cue->posY / std::max(1.0, track.scriptHeight) : -1.0;
                    if (line.style.outlineWidth <= 0) line.style.outlineWidth = 2.0;  // Veyra's "normal" outline
                    draw.push_back(std::move(line));
                }
            }
        }
        ui::SubtitleView view;
        view.scale = sub.scale;
        view.outline = true;
        view.background = sub.background;
        view.bottomMargin = sub.bottomMargin;
        view.preview = e->controller.previewView();
        view.videoWidth = s.metrics.resolution.output.width;
        view.videoHeight = s.metrics.resolution.output.height;
        // Hand the presenter a cropped image only when the picture changed; it
        // blends the latest one into every frame (generated ones included).
        std::shared_ptr<const engine::GpuOverlayImage> image;
        bool unchanged = true;
        sub.rasterizer->rasterize(width, height, dpi, draw, view, image, unchanged);
        if (!unchanged) mailbox.publish(std::move(image));
        return VEYRA_OK;
    });
}

/* ---------------- presentation and G-SYNC (v5) ---------------- */

int veyra_set_presentation(veyra_engine* e, const veyra_presentation* p) {
    if (!e || !p || p->struct_size != sizeof(veyra_presentation) || p->display_sync > 2) return VEYRA_E_ARG;
    return guarded([&]() -> int {
        auto next = e->controller.snapshot().presentation;
        next.variableRefresh = p->variable_refresh != 0;
        next.display = veyra::engine::DisplaySync(p->display_sync);
        next.fullscreen = p->fullscreen != 0;
        if (!next.valid()) return VEYRA_E_INVALID;
        e->controller.requestPresentation(next);
        return VEYRA_OK;
    });
}

int veyra_get_presentation(veyra_engine* e, veyra_presentation* out) {
    if (!e || !out) return VEYRA_E_ARG;
    return guarded([&]() -> int {
        const auto p = e->controller.snapshot().presentation;
        *out = {};
        out->struct_size = sizeof(veyra_presentation);
        out->variable_refresh = p.variableRefresh;
        out->display_sync = uint32_t(p.display);
        out->fullscreen = p.fullscreen;
        return VEYRA_OK;
    });
}

/* ---------------- GPU scheduling priority (v8) ---------------- */

int veyra_gpu_priority_request(uint32_t priority, int automatic) {
    if (priority != VEYRA_GPU_NORMAL && priority != VEYRA_GPU_HIGH && priority != VEYRA_GPU_REALTIME) return VEYRA_E_ARG;
    return guarded([&]() -> int {
        veyra::gfx::requestGpuPriority(veyra::gfx::GpuPriority(int(priority)), automatic != 0);
        return VEYRA_OK;
    });
}

int veyra_gpu_priority_get(veyra_gpu_priority* out) {
    if (!out || out->struct_size != sizeof(veyra_gpu_priority)) return VEYRA_E_ARG;
    return guarded([&]() -> int {
        namespace gfx = veyra::gfx;
        // WDDM keeps no scheduling record before the first GPU context: retry a
        // Pending request here, as Veyra's own app does on a 2 s timer.
        if (gfx::gpuPriorityStatus().state == gfx::GpuPriorityState::Pending) gfx::applyRequestedGpuPriority();
        const auto s = gfx::gpuPriorityStatus();
        veyra_gpu_priority o{};
        o.struct_size = sizeof(veyra_gpu_priority);
        o.requested = uint32_t(int(s.requested));
        o.actual = s.actual;
        o.state = uint32_t(s.state);
        o.ntstatus = s.status;
        o.revision = s.revision;
        o.automatic = s.automatic;
        o.capped = s.capped;
        o.overload_capped = s.overloadCapped;
        o.auto_held = s.autoHeld;
        *out = o;
        return VEYRA_OK;
    });
}

int veyra_report_gpu_utilization(veyra_engine* e, double percent) {
    if (!e) return VEYRA_E_ARG;
    return guarded([&]() -> int {
        e->controller.reportGpuUtilization(std::isfinite(percent) ? percent : -1.0);
        return VEYRA_OK;
    });
}

}  // extern "C"

namespace {

std::wstring thisExecutable() {
    std::wstring path(32768, L'\0');
    const DWORD n = GetModuleFileNameW(nullptr, path.data(), DWORD(path.size()));
    path.resize(n);
    return path;
}

// A snapshot crosses the C boundary as UTF-8; a name too long for the
// buffers can't round-trip, so writes refuse it (the driver re-read would
// differ and report "changed" anyway).
bool fromVrrFlat(const veyra_vrr_profile& f, veyra::gfx::VrrProfileSnapshot& s) {
    if (f.struct_size != sizeof(veyra_vrr_profile)) return false;
    if (!std::memchr(f.executable, 0, sizeof f.executable) || !std::memchr(f.profile_name, 0, sizeof f.profile_name)) return false;
    s.executable = widen(f.executable);
    s.profileName = widen(f.profile_name);
    s.exists = f.exists; s.isolated = f.isolated; s.settingCount = f.setting_count;
    for (int k = 0; k < 2; ++k) {
        s.settings[k] = {f.value[k], f.local[k] != 0};
        s.global[k] = {f.global_value[k], f.global_local[k] != 0};
    }
    return true;
}

void toVrrFlat(const veyra::gfx::VrrProfileResult& r, veyra_vrr_profile& f) {
    f = {};
    f.struct_size = sizeof(veyra_vrr_profile);
    const auto& s = r.snapshot;
    copyUtf8(f.executable, sizeof f.executable, s.executable);
    copyUtf8(f.profile_name, sizeof f.profile_name, s.profileName);
    f.exists = s.exists; f.isolated = s.isolated; f.configured = s.configured();
    f.setting_count = s.settingCount;
    for (int k = 0; k < 2; ++k) {
        f.value[k] = s.settings[k].value; f.local[k] = s.settings[k].local;
        f.global_value[k] = s.global[k].value; f.global_local[k] = s.global[k].local;
    }
    f.error = int32_t(r.error);   // VrrProfileError order matches VEYRA_VRR_*
    f.driver_status = r.driverStatus;
    f.changed = r.changed;
}

void copyDevice(veyra_audio_device& o, const std::wstring& id, const std::wstring& name, bool isDefault) {
    o = {};
    o.struct_size = sizeof(veyra_audio_device);
    copyUtf8(o.id, sizeof o.id, id);
    copyUtf8(o.name, sizeof o.name, name);
    o.is_default = isDefault;
}

}  // namespace

extern "C" {

int veyra_vrr_profile_inspect(veyra_vrr_profile* out) {
    if (!out || out->struct_size != sizeof(veyra_vrr_profile)) return VEYRA_E_ARG;
    return guarded([&]() -> int {
        toVrrFlat(veyra::gfx::inspectVrrProfile(thisExecutable()), *out);
        return VEYRA_OK;
    });
}

int veyra_vrr_profile_repair(const veyra_vrr_profile* expected, veyra_vrr_profile* out) {
    if (!expected || !out || out->struct_size != sizeof(veyra_vrr_profile)) return VEYRA_E_ARG;
    return guarded([&]() -> int {
        veyra::gfx::VrrProfileSnapshot before;
        if (!fromVrrFlat(*expected, before)) return VEYRA_E_ARG;
        toVrrFlat(veyra::gfx::repairVrrProfile(before), *out);
        return VEYRA_OK;
    });
}

int veyra_vrr_profile_restore(const veyra_vrr_profile* original, const veyra_vrr_profile* expected, veyra_vrr_profile* out) {
    if (!original || !expected || !out || out->struct_size != sizeof(veyra_vrr_profile)) return VEYRA_E_ARG;
    return guarded([&]() -> int {
        veyra::gfx::VrrProfileSnapshot was, now;
        if (!fromVrrFlat(*original, was) || !fromVrrFlat(*expected, now)) return VEYRA_E_ARG;
        toVrrFlat(veyra::gfx::restoreVrrProfile(was, now), *out);
        return VEYRA_OK;
    });
}

/* ---------------- audio output device (v5) ---------------- */

int veyra_audio_outputs(veyra_audio_device* out, uint32_t cap) {
    return guarded([&]() -> int {
        const auto list = veyra::sink::enumerateRenderEndpoints();
        for (uint32_t i = 0; out && i < cap && i < list.size(); ++i) {
            if (out[i].struct_size != sizeof(veyra_audio_device)) return VEYRA_E_ARG;
            copyDevice(out[i], list[i].id, list[i].name, list[i].isDefault);
        }
        return int(list.size());
    });
}

int veyra_set_audio_output(const char* id_utf8) {
    return guarded([&]() -> int {
        veyra::sink::setPreferredRenderEndpoint(id_utf8 ? widen(id_utf8) : std::wstring());
        return VEYRA_OK;
    });
}

int veyra_set_stereo_downmix(int on) {
    return guarded([&]() -> int { veyra::sink::setForceStereoDownmix(on != 0); return VEYRA_OK; });
}

int veyra_set_audio_leveling(uint32_t mode) {
    if (mode > 2) return VEYRA_E_ARG;
    return guarded([&]() -> int { veyra::sink::setAudioLeveling(veyra::sink::LevelingMode(uint8_t(mode))); return VEYRA_OK; });
}

int veyra_audio_active_output(veyra_audio_active* out) {
    if (!out || out->struct_size != sizeof(veyra_audio_active)) return VEYRA_E_ARG;
    return guarded([&]() -> int {
        const auto a = veyra::sink::activeRenderEndpoint();
        veyra_audio_active o{};
        o.struct_size = sizeof(veyra_audio_active);
        copyUtf8(o.id, sizeof o.id, a.id);
        copyUtf8(o.name, sizeof o.name, a.name);
        o.valid = a.valid; o.fallback = a.fallback; o.downmix = a.downmix; o.channels = a.channels;
        *out = o;
        return VEYRA_OK;
    });
}

}  // extern "C"

/* ---------------- chapters, screenshots, seek thumbnails (v6) ---------------- */

struct veyra_thumbs {
    AVFormatContext* fmt = nullptr;
    AVCodecContext* dec = nullptr;
    SwsContext* sws = nullptr;
    AVPacket* pkt = nullptr;
    AVFrame* frame = nullptr;
    int stream = -1;
    ~veyra_thumbs() {
        sws_freeContext(sws);
        av_frame_free(&frame);
        av_packet_free(&pkt);
        avcodec_free_context(&dec);
        avformat_close_input(&fmt);
    }
};

extern "C" {

int veyra_chapters(const char* path_utf8, veyra_chapter* out, uint32_t cap) {
    if (!path_utf8) return VEYRA_E_ARG;
    return guarded([&]() -> int {
        AVFormatContext* fmt = nullptr;
        if (avformat_open_input(&fmt, path_utf8, nullptr, nullptr) < 0) return VEYRA_E_REJECTED;
        const uint32_t n = fmt->nb_chapters;
        for (uint32_t i = 0; out && i < cap && i < n; ++i) {
            if (out[i].struct_size != sizeof(veyra_chapter)) { avformat_close_input(&fmt); return VEYRA_E_ARG; }
            const AVChapter* c = fmt->chapters[i];
            out[i].start_s = double(c->start) * av_q2d(c->time_base);
            out[i].end_s = double(c->end) * av_q2d(c->time_base);
            const AVDictionaryEntry* t = av_dict_get(c->metadata, "title", nullptr, 0);
            copyUtf8(out[i].title, sizeof out[i].title, std::string(t ? t->value : ""));
        }
        avformat_close_input(&fmt);
        return int(n);
    });
}

int veyra_save_frame(veyra_engine* e, const char* path_utf8) {
    if (!e || !path_utf8) return VEYRA_E_ARG;
    return guarded([&]() -> int {
        const auto path = widen(path_utf8);
        if (path.empty()) return VEYRA_E_ARG;
        e->controller.saveFrame(path);
        return VEYRA_OK;
    });
}

veyra_thumbs* veyra_thumbs_open(const char* path_utf8) {
    if (!path_utf8) return nullptr;
    try {
        auto t = std::make_unique<veyra_thumbs>();
        if (avformat_open_input(&t->fmt, path_utf8, nullptr, nullptr) < 0) return nullptr;
        // Matroska/MP4 headers already carry the video's codec and size. Probing
        // opens a decoder for every stream (each with a thread per core) and
        // cost ~150 MB on a 1080p HEVC file, so it runs only when the header
        // lacks them, and then single-threaded.
        const int found = av_find_best_stream(t->fmt, AVMEDIA_TYPE_VIDEO, -1, -1, nullptr, 0);
        const AVCodecParameters* head = found >= 0 ? t->fmt->streams[found]->codecpar : nullptr;
        if (!head || head->codec_id == AV_CODEC_ID_NONE || head->width <= 0 || head->height <= 0) {
            std::vector<AVDictionary*> opts(t->fmt->nb_streams, nullptr);
            for (auto& o : opts) av_dict_set(&o, "threads", "1", 0);
            const int probed = avformat_find_stream_info(t->fmt, opts.data());
            for (auto& o : opts) av_dict_free(&o);
            if (probed < 0) return nullptr;
        }
        const AVCodec* codec = nullptr;
        t->stream = av_find_best_stream(t->fmt, AVMEDIA_TYPE_VIDEO, -1, -1, &codec, 0);
        if (t->stream < 0 || !codec) return nullptr;
        // Only video packets are wanted: the demuxer skips the rest.
        for (unsigned i = 0; i < t->fmt->nb_streams; ++i)
            if (int(i) != t->stream) t->fmt->streams[i]->discard = AVDISCARD_ALL;
        t->dec = avcodec_alloc_context3(codec);
        if (!t->dec || avcodec_parameters_to_context(t->dec, t->fmt->streams[t->stream]->codecpar) < 0) return nullptr;
        // A small, low-priority side decoder: keyframes only, two slice threads
        // (frame threading keeps a whole decoder context per thread).
        t->dec->thread_count = 2;
        t->dec->thread_type = FF_THREAD_SLICE;
        t->dec->skip_frame = AVDISCARD_NONKEY;
        if (avcodec_open2(t->dec, codec, nullptr) < 0) return nullptr;
        t->pkt = av_packet_alloc();
        t->frame = av_frame_alloc();
        if (!t->pkt || !t->frame) return nullptr;
        return t.release();
    } catch (...) { return nullptr; }
}

int veyra_thumbs_info(veyra_thumbs* t, uint32_t* width, uint32_t* height, double* display_aspect) {
    if (!t) return VEYRA_E_ARG;
    const AVCodecParameters* p = t->fmt->streams[t->stream]->codecpar;
    if (width) *width = uint32_t(p->width);
    if (height) *height = uint32_t(p->height);
    if (display_aspect) {
        AVRational sar = av_guess_sample_aspect_ratio(t->fmt, t->fmt->streams[t->stream], nullptr);
        const double s = sar.num > 0 && sar.den > 0 ? av_q2d(sar) : 1.0;
        *display_aspect = p->height > 0 ? double(p->width) * s / double(p->height) : 16.0 / 9.0;
    }
    return VEYRA_OK;
}

int veyra_thumbs_get(veyra_thumbs* t, double seconds, uint32_t w, uint32_t h, uint8_t* out_rgba) {
    if (!t || !out_rgba || w == 0 || h == 0 || w > 4096 || h > 4096) return VEYRA_E_ARG;
    return guarded([&]() -> int {
        AVStream* st = t->fmt->streams[t->stream];
        const int64_t ts = av_rescale_q(int64_t(std::max(0.0, seconds) * AV_TIME_BASE), AV_TIME_BASE_Q, st->time_base);
        if (av_seek_frame(t->fmt, t->stream, ts, AVSEEK_FLAG_BACKWARD) < 0) return VEYRA_E_REJECTED;
        avcodec_flush_buffers(t->dec);
        // Feed packets until the decoder gives one (key)frame; give up after a while.
        for (int packets = 0; packets < 600; ) {
            const int got = avcodec_receive_frame(t->dec, t->frame);
            if (got == 0) {
                t->sws = sws_getCachedContext(t->sws, t->frame->width, t->frame->height, AVPixelFormat(t->frame->format),
                                              int(w), int(h), AV_PIX_FMT_RGBA, SWS_BILINEAR, nullptr, nullptr, nullptr);
                if (!t->sws) { av_frame_unref(t->frame); return VEYRA_E_REJECTED; }
                uint8_t* dst[4] = {out_rgba, nullptr, nullptr, nullptr};
                int stride[4] = {int(w) * 4, 0, 0, 0};
                sws_scale(t->sws, t->frame->data, t->frame->linesize, 0, t->frame->height, dst, stride);
                av_frame_unref(t->frame);
                return VEYRA_OK;
            }
            if (got != AVERROR(EAGAIN)) return VEYRA_E_REJECTED;
            const int r = av_read_frame(t->fmt, t->pkt);
            if (r < 0) {
                avcodec_send_packet(t->dec, nullptr);  // end of file: drain
                if (avcodec_receive_frame(t->dec, t->frame) == 0) continue;
                return VEYRA_E_REJECTED;
            }
            if (t->pkt->stream_index == t->stream) {
                avcodec_send_packet(t->dec, t->pkt);
                ++packets;
            }
            av_packet_unref(t->pkt);
        }
        return VEYRA_E_REJECTED;
    });
}

void veyra_thumbs_close(veyra_thumbs* t) {
    delete t;
}

}  // extern "C"
