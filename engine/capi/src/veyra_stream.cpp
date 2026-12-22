// VRV (REBORN) engine bridge: a file, enhanced, as a stream of encoded
// pictures. See include/veyra_stream.h for the contract.
//
// The steps are those of Veyra's own export (src/engine/VideoExportJob.cpp),
// with three differences: files are decoded by the graphics card, the card
// always has the next picture to work on while it encodes the last ones, and
// the effects stay loaded between two runs.
#define VEYRA_CAPI_BUILD 1
#include "veyra_stream.h"
#include "stream_encoder.h"
#include "stream_settings.h"

#include "veyra/Log.h"
#include "veyra/RuntimePaths.h"
#include "veyra/engine/EngineController.h"
#include "veyra/engine/GraphDescription.h"
#include "veyra/ngx/NgxCoreCache.h"
#include "veyra/pipeline/VfgBackend.h"
#include "veyra/source/MediaFileSource.h"

extern "C" {
#include <libavutil/frame.h>
}

#include <atomic>
#include <chrono>
#include <cmath>
#include <cstring>
#include <deque>
#include <filesystem>
#include <format>
#include <fstream>
#include <iterator>
#include <memory>
#include <optional>
#include <string>
#include <thread>

using namespace veyra;
using Clock = std::chrono::steady_clock;

namespace {

double since(Clock::time_point t) { return std::chrono::duration<double, std::milli>(Clock::now() - t).count(); }

std::string narrow(const std::wstring& s) {
    std::string r(size_t(WideCharToMultiByte(CP_UTF8, 0, s.data(), int(s.size()), nullptr, 0, nullptr, nullptr)), '\0');
    WideCharToMultiByte(CP_UTF8, 0, s.data(), int(s.size()), r.data(), int(r.size()), nullptr, nullptr);
    return r;
}

std::wstring widen(const char* s) {
    const int n = s ? MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, s, -1, nullptr, 0) : 0;
    std::wstring w(n > 0 ? size_t(n - 1) : 0, L'\0');
    if (n > 1) MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, s, -1, w.data(), n);
    return w;
}

void put(char* to, size_t room, std::string_view s) {
    if (!to || !room) return;
    size_t n = std::min(room - 1, s.size());
    while (n > 0 && n < s.size() && (uint8_t(s[n]) & 0xC0) == 0x80) --n;
    std::memcpy(to, s.data(), n);
    to[n] = 0;
}

// The engine writes its log to the standard output when nobody says otherwise,
// where a stream's pictures go.
void noConsole() { Logger::instance().setConsoleEnabled(false); }

const char* backendName(engine::FailedBackend b) {
    switch (b) {
    case engine::FailedBackend::Fg: return "frame generation";
    case engine::FailedBackend::Sr: return "upscaling";
    case engine::FailedBackend::Nr: return "DLSS noise reduction";
    case engine::FailedBackend::VideoHdr: return "RTX Video HDR";
    case engine::FailedBackend::NgxCore: return "NVIDIA's NGX";
    default: return "the effects";
    }
}

// NVIDIA's NGX checks every one of its files it finds before it starts: with
// all of DLSS among them that takes 2.5 to 7 s, on one core. RTX Video SR needs
// only its own file, so it's started here with that folder alone, beside the
// rest of the opening, and put where the graph looks for a core that's running
// already (NgxCoreCache). Should the graph want another, it starts its own.
class QuickCore {
public:
    static bool enough(const engine::EnhancementSettings& s, const pipeline::EnhanceGraphDesc& gd) {
        return s.sr && engine::rtxVideoSr(s.videoSrQuality) && !tooLittle(s, gd);
    }

    // Something of DLSS, or RTX Video HDR: the whole core has to be there.
    static bool tooLittle(const engine::EnhancementSettings& s, const pipeline::EnhanceGraphDesc& gd) {
        return s.nr || gd.videoHdr.enabled || (s.antiAlias.enabled && s.antiAlias.method == engine::AntiAliasMethod::Dlaa) ||
            (s.multiplier > 1 && s.frameGenerationBackend == engine::FrameGenerationBackend::Dlss) || (s.sr && (s.videoSrQuality == 0 || s.dualSrEnabled));
    }

    void begin(ngx::NgxCoreCache& cache, ID3D12Device* device, const pipeline::EnhanceGraphDesc& gd) {
        const auto folder = std::filesystem::path(pipeline::VfgBackend::runtimeDirectory(gd.runtimeAbsPath));
        std::error_code ec;
        const auto id = word(gd.runtimeAbsPath, "ngxProjectId"), version = word(gd.runtimeAbsPath, "engineVersion");
        if (!std::filesystem::is_regular_file(folder / L"nvngx_vsr.dll", ec) || id.empty()) return;
        // The same key as the graph's (EnhanceGraph::initNgxFeatures).
        ngx::NgxCoreCache::Key key;
        key.device = device;
        key.vsrDirectory = std::filesystem::absolute(folder, ec).lexically_normal().wstring();
        key.runtimeDirectory = std::filesystem::absolute(gd.runtimeAbsPath, ec).lexically_normal().wstring();
        key.nrRuntime = int(engine::currentNrRuntime(gd.nrRuntime));
        if (!cache.prepare(std::move(key), true)) return;
        cache_ = &cache;
        thread_ = std::thread([this, device, id, version, where = folder.wstring()] {
            auto core = std::make_shared<ngx::NgxCoreHost>();
            Status st = Status::Ok;
            if (core->initialize(device, where, id.c_str(), version.c_str(), st)) core_ = std::move(core);
        });
    }

    void hand() {
        if (!thread_.joinable()) return;
        thread_.join();
        if (core_) cache_->publish(core_);
        core_.reset();
    }

    ~QuickCore() { hand(); }

private:
    // From runtime_local/config/ngx-local.json.
    static std::string word(const std::wstring& runtime, const char* name) {
        std::ifstream f(std::filesystem::path(runtime) / L".." / L"config" / L"ngx-local.json", std::ios::binary);
        const std::string text((std::istreambuf_iterator<char>(f)), std::istreambuf_iterator<char>());
        size_t at = text.find(std::format("\"{}\"", name));
        for (const char c : {':', '"'}) at = at == std::string::npos ? at : text.find(c, at + (c == ':' ? std::strlen(name) + 2 : 1));
        const size_t end = at == std::string::npos ? at : text.find('"', at + 1);
        return end == std::string::npos ? std::string() : text.substr(at + 1, end - at - 1);
    }

    ngx::NgxCoreCache* cache_ = nullptr;
    std::shared_ptr<ngx::NgxCoreHost> core_;
    std::thread thread_;
};

} // namespace

struct veyra_stream {
    veyra_stream_request want{};
    std::wstring path;
    std::atomic<bool> cancel{false};
    // Taken down in the reverse order (close below).
    gfx::D3D12DeviceContext ctx;
    gfx::CommandSlotRing ring;
    ngx::NgxCoreCache core;
    std::unique_ptr<pipeline::EnhanceGraph> graph;
    source::MediaFileSource source;
    vrv::StreamEncoder encoder;
    HANDLE done = nullptr;

    // What the graph and the encoder were built for.
    struct Built {
        uint32_t width = 0, height = 0;
        int num = 0, den = 0;
        unsigned depth = 8;
        bool hdrIn = false, hdrOut = false, hevc = true;
        uint32_t level = 0, quality = 0, kbps = 0, every = 1;
        engine::EnhancementSettings settings;
        bool operator==(const Built&) const = default;
    };
    std::optional<Built> built;
    struct { bool sr = false, fg = false, denoise = false, nr = false, hdr = false; } runs;
    bool quickCore = false;      // the core knows RTX Video SR and nothing else
    bool anyCore = false;        // the graph has started one that knows everything

    unsigned multiplier = 1;
    bool ahead = false;          // the next picture is worked on while this one still is
    double interval = 1.0 / 24;  // seconds a source picture, about
    double shift = 0;            // from the engine's times to the file's

    // What the encoder has, and hasn't given back yet.
    struct Under { double time; uint32_t part; bool generated; };
    std::deque<std::pair<uint64_t, Under>> under;
    uint64_t number = 0;
    // Whoever takes the pictures now.
    veyra_stream_sink sink = nullptr;
    void* user = nullptr;
    bool enough = false;
    double sinkMs = 0;
    std::string error;

    // A picture the card may still be working on: its slots and the decoded
    // surface it came from stay as they are until it's done.
    struct Pending {
        pipeline::EnhanceGraph::FrameOutputs out;
        uint64_t fence = 0;
        AVFrame* held = nullptr;
    };
    std::deque<Pending> pending;

    bool fail(std::string why) {
        if (error.empty()) error = std::move(why);
        log::error("stream", error);
        return false;
    }

    uint32_t memoryMb() const {
        uint64_t budget = 0, usage = 0;
        return ctx.videoMemoryInfo(budget, usage) ? uint32_t(usage >> 20) : 0;
    }

    bool wait(ID3D12Fence* fence, uint64_t value) {
        const auto begun = Clock::now();
        while (!pipeline::fenceComplete(fence, value)) {
            if (cancel) return false;
            if (!fence || FAILED(fence->SetEventOnCompletion(value, done))) return fail("the graphics card's work can't be waited for");
            if (pipeline::fenceComplete(fence, value)) break;
            WaitForSingleObject(done, 100);
            uint32_t reason = 0;
            if (fence->GetCompletedValue() == UINT64_MAX || (since(begun) > 1000 && !ctx.checkDeviceAlive(reason))) {
                ctx.reportDeviceFailure("stream", value);
                return fail(std::format("Windows has reset the graphics card (0x{:X})", reason));
            }
            if (since(begun) > 15000) return fail("the graphics card took over 15 s for a picture");
        }
        return true;
    }

    // The card is done with this one, and says how its generated pictures went.
    bool settled(Pending& p) {
        if (!wait(p.out.videoFenceObject.Get(), p.out.videoFenceValue) || !wait(p.out.genFenceObject.Get(), p.out.genFenceValue) || !wait(ctx.fence(), p.fence)) return false;
        const auto begun = Clock::now();
        while (!graph->resolveGeneration(p.out)) {
            if (cancel) return false;
            if (since(begun) > 15000) return fail("frame generation didn't answer in 15 s");
            Sleep(0);
        }
        return true;
    }

    bool finishOldest() {
        const bool well = settled(pending.front());
        if (well)
            for (uint32_t i = 0; i < pending.front().out.batch.count; ++i)
                if (pending.front().out.batch.frames[i].validity == pipeline::GenerationValidity::Failed) return fail("frame generation failed");
        if (well) drop();
        return well;
    }

    void drop() {
        av_frame_free(&pending.front().held);
        pending.pop_front();
    }

    // Lets go of everything the last run left.
    void quiet() {
        encoder.drain(false);
        under.clear();
        if (!pending.empty()) ring.drainQueue();
        while (!pending.empty()) drop();
    }

    bool give(uint64_t n, const uint8_t* data, size_t size, bool key) {
        if (under.empty() || under.front().first != n) return fail("the encoder gave a picture nobody asked for");
        const Under u = under.front().second;
        under.pop_front();
        const veyra_stream_picture p{data, size, u.time, u.part, uint8_t(key), uint8_t(u.generated)};
        const auto begun = Clock::now();
        enough = sink(user, &p) != 0;
        sinkMs += since(begun);
        return !enough;
    }

    // Takes the effects and the encoder down; the device and NVIDIA's core stay.
    void strip() {
        if (graph) quiet();
        encoder.close();
        if (ring.initialized()) ring.drainQueue();
        if (graph) graph->shutdown();
        graph.reset();
        built.reset();
    }

    ~veyra_stream() {
        strip();
        source.close();
        core.close("stream-end");
        ring.shutdown();
        ctx.shutdown();
        if (done) CloseHandle(done);
    }

    bool open(veyra_stream_info& info);
    int run(double start, veyra_stream_totals& totals);
};

// Opens the file, and loads what isn't there yet: the first time everything,
// for the next file of the same kind nothing.
bool veyra_stream::open(veyra_stream_info& info) {
    const auto begun = Clock::now();
    error.clear();
    engine::EnhancementSettings settings;
    if (const auto why = vrv::settingsFrom(want.settings, settings); !why.empty()) return fail("settings: " + why);
    // The engine's export makes a deblurred picture as large as the target.
    if (engine::deblurVideoSr(settings.videoSrQuality)) settings.srOutput = pipeline::SrOutput::Source;
    want.every = std::clamp(want.every, 1u, settings.multiplier);
    const auto options = engine::PlayerOptions::from(settings);
    if (graph) quiet();
    source.close();

    if (!ctx.initialized()) {
        done = CreateEventW(nullptr, FALSE, FALSE, nullptr);
        Status st = Status::Ok;
        gfx::DeviceContextDesc dd;
        dd.commandSlotCount = 12;
        if (!done || !ctx.initialize(dd, st) || !ring.initialize(ctx.device(), ctx.directQueue(), ctx.fence(), ctx.fenceEvent(), 12, st)) return fail("no graphics card that can do it (Direct3D 12)");
        if (!ctx.adapter().isNvidia) return fail("this needs an NVIDIA graphics card");
    }
    info.device_ms = uint32_t(since(begun));
    pipeline::EnhanceGraphDesc gd;
    gd.runtimeAbsPath = std::filesystem::absolute(runtime::localRuntimeDirectory()).lexically_normal().wstring();
    gd.nrRuntime = settings.nrRuntime;
    gd.videoHdr = settings.videoHdr;
    QuickCore quick;
    if (quickCore && QuickCore::tooLittle(settings, gd)) {
        // It has to know more now.
        strip();
        core.close("more-features");
        quickCore = false;
        anyCore = true;
    }
    if (!graph && !quickCore && !anyCore && QuickCore::enough(settings, gd)) {
        quick.begin(core, ctx.device(), gd);
        quickCore = true;
    }

    // The first picture says what the file really holds.
    const auto file = Clock::now();
    source::SourceOpenDesc od;
    od.path = path;
    od.preferHardwareDecode = true;
    od.d3d12Device = ctx.device();
    od.d3d12Queue = ctx.directQueue();
    od.d3d12AdapterLuid = ctx.adapter().luid;
    od.deinterlace = true;
    od.cancelled = &cancel;
    if (!source.open(od)) return fail("the file can't be opened: " + narrow(source.errorMessage()));
    pipeline::FramePacket packet;
    const AVFrame* frame = nullptr;
    if (source.read(packet, &frame) != source::SourceReadStatus::Frame || !frame) return fail("the file has no picture that can be read: " + narrow(source.errorMessage()));
    const auto& in = source.info();
    // The engine counts from the container's first moment, players from 0.
    const double first = packet.pts.toDouble();
    shift = !packet.pts.isUnknown() && std::isfinite(first) && want.first_s - first > 0.0015 ? want.first_s - first : 0;
    int num = in.nominalRateNum, den = in.nominalRateDen;
    if (num <= 0 || den <= 0) { num = 24000; den = 1001; }
    interval = want.frame_s > 0 ? want.frame_s : double(den) / num;
    info.file_ms = uint32_t(since(file));

    gd.hdrInput = in.color.isHdrPath();
    const bool makesHdr = settings.videoHdr.enabled && want.hdr && want.hevc && !gd.hdrInput;
    gd.hdrOutput = want.hdr && want.hevc && (gd.hdrInput || makesHdr);
    gd.captureBitDepth = in.color.pixelFormat == pipeline::SourcePixelFormat::P010 ? 10 : in.color.pixelFormat == pipeline::SourcePixelFormat::P016 ? 16 : 8;
    const Built now{in.width, in.height, num, den, gd.captureBitDepth, gd.hdrInput, gd.hdrOutput, want.hevc != 0, want.level, want.quality, want.most_kbps, want.every, settings};
    if (graph && built != now) strip();
    if (!graph) {
        const auto effects = Clock::now();
        engine::StageRequest stages;
        stages.nr = options.nr;
        stages.sr = options.sr;
        stages.fg = options.fg;
        stages.fgMultiplier = options.fgMultiplier;
        stages.width = in.width;
        stages.height = in.height;
        stages.exportJob = true;
        engine::describeStages(stages, options.snapshot(), gd);
        gd.videoHdr.enabled = makesHdr;
        if (!gd.fixedExecutionPlanError.empty()) return fail("settings: " + gd.fixedExecutionPlanError);
        gd.dlssgLite = false;
        if (options.fg && !gd.enableFg) return fail("this frame generation can't be used for a stream");
        gd.enableFg = options.fg;
        multiplier = options.fg ? options.fgMultiplier : 1;
        gd.fgMultiplier = multiplier;
        graph = std::make_unique<pipeline::EnhanceGraph>(ctx, ring, &core);
        // Asked a few times on the way: the first time before frame generation
        // is loaded, which goes on beside the core; then it has to be there.
        graph->setSupersededCheck([&quick, asked = 0, fg = gd.enableFg]() mutable {
            if (++asked > (fg ? 1 : 0)) quick.hand();
            return false;
        });
        if (!graph->initialize(gd, &cancel) || cancel || !graph->createViews()) return fail(std::format("{} didn't start", backendName(graph->failedBackend())));
        graph->setSupersededCheck({});
        anyCore = anyCore || QuickCore::tooLittle(settings, gd);
        // Others say only after the fact whether a generated picture is any good.
        ahead = !options.fg || settings.frameGenerationBackend == engine::FrameGenerationBackend::Vfg;
        info.effects_ms = uint32_t(since(effects));

        const auto encoding = Clock::now();
        vrv::EncoderWish wish;
        wish.hevc = want.hevc != 0;
        wish.hdr = gd.hdrOutput;
        wish.level = want.level;
        wish.quality = want.quality;
        wish.mostKbps = want.most_kbps;
        wish.rateNum = unsigned(num) * multiplier;
        wish.rateDen = unsigned(den) * want.every;
        if (!encoder.open(ctx, ring, *graph, wish, [this](uint64_t n, const uint8_t* d, size_t s, bool key) { return give(n, d, s, key); })) return fail(encoder.error());
        info.encoder_ms = uint32_t(since(encoding));
        built = now;
        runs.sr = gd.enableSr;
        runs.fg = gd.enableFg;
        runs.denoise = gd.videoDenoiseEnabled;
        runs.nr = gd.enableNr;
        runs.hdr = gd.hdrOutput;
    }

    info.source_width = in.width;
    info.source_height = in.height;
    info.width = graph->workWidth();
    info.height = graph->workHeight();
    info.rate_num = unsigned(num) * multiplier;
    info.rate_den = unsigned(den) * want.every;
    info.multiplier = multiplier;
    info.hdr = runs.hdr;
    info.hardware_decode = in.hardwareDecodeActive;
    info.sr = runs.sr;
    info.fg = runs.fg;
    info.denoise = runs.denoise;
    info.nr = runs.nr;
    if (encoder.headers().size() > sizeof info.headers) return fail("the encoder's headers are too long");
    info.headers_size = uint32_t(encoder.headers().size());
    std::memcpy(info.headers, encoder.headers().data(), encoder.headers().size());
    put(info.codec, sizeof info.codec, in.videoCodecName);
    info.memory_mb = memoryMb();
    info.open_ms = uint32_t(since(begun));
    log::info("stream", std::format("open: {} {}x{} -> {}x{} at {}/{}, decode {}, {} MB, {} ms (device {}, file {}, effects {}, encoder {})", info.codec, info.source_width, info.source_height, info.width, info.height, info.rate_num, info.rate_den, in.videoDecodePath, info.memory_mb, info.open_ms, info.device_ms, info.file_ms, info.effects_ms, info.encoder_ms));
    return true;
}

int veyra_stream::run(double start, veyra_stream_totals& totals) {
    const auto begun = Clock::now();
    const double waitedBefore = encoder.waitedMs();
    enough = false;
    sinkMs = 0;
    error.clear();
    quiet();
    const double part = want.part_s, frame_s = want.frame_s;
    const uint32_t every = want.every;
    // Whatever the engine may be off by when it's asked for a time: a little
    // early, and what's too early is passed over.
    const double from = std::max(0.0, start - shift - 2.5 * interval);
    if (!source.seek(pipeline::Rational{int64_t(std::llround(from * 1e6)), 1000000})) { fail("the file can't be sought in"); return VEYRA_E_FAILED; }

    // A picture's time as the file means it: many round to milliseconds, which
    // would make generated pictures come at uneven steps.
    const auto exact = [&](double t, bool& on) {
        on = false;
        if (frame_s <= 0) return t;
        const double even = want.first_s + std::round((t - want.first_s) / frame_s) * frame_s;
        on = std::abs(even - t) <= 0.0011;
        return on ? even : t;
    };
    double before = 0;            // the source picture before this one
    uint32_t partNow = 0;
    uint32_t lastSlot = 0;
    bool any = false, end = false, begunOut = false;
    // The place of the source picture before this one among all of them, for
    // `every`: counted from the file's start where its pictures come evenly, so
    // a part is cut the same way wherever playing began.
    int64_t place = 0;
    // `sub`: how many pictures after that one. `exactly`: its time is no guess.
    const auto encode = [&](unsigned slot, bool generated, double time, uint32_t sub, bool exactly) {
        const double slack = exactly ? 1e-6 * interval : 0.0006;
        if (time < start - slack || (place * multiplier + sub) % every) return true;
        const uint32_t in = part > 0 ? uint32_t(std::max(0.0, std::floor((time + slack) / part))) : 0;
        const bool key = !begunOut || in != partNow;
        partNow = in;
        begunOut = true;
        const auto t0 = Clock::now();
        under.emplace_back(number, Under{time, partNow, generated});
        const bool well = encoder.encode(slot, generated, key, number++);
        totals.encode_ms += since(t0);
        if (!well && !enough) fail(encoder.error());
        return well;
    };
    while (!cancel) {
        const auto t0 = Clock::now();
        while (pending.size() >= 2)
            if (!finishOldest()) break;
        if (pending.size() >= 2) break;
        const auto t1 = Clock::now();
        totals.wait_ms += std::chrono::duration<double, std::milli>(t1 - t0).count();
        pipeline::FramePacket packet;
        const AVFrame* frame = nullptr;
        const auto status = source.read(packet, &frame);
        if (status == source::SourceReadStatus::Eos) { end = true; break; }
        if (status != source::SourceReadStatus::Frame || !frame) { fail("the file can't be read further: " + narrow(source.errorMessage())); break; }
        bool even = false;
        const double raw = packet.pts.isUnknown() ? before + interval : packet.pts.toDouble() + shift;
        double time = exact(raw, even);
        // The one before `start` is needed: pictures between them come out.
        if (!any && time < start - (multiplier > 1 ? 1.25 : 0.25) * interval) continue;
        // Time that stands still or runs back: on by one picture.
        bool odd = false;
        if (any && !(time > before + 1e-6)) { time = before + interval; even = false; odd = true; }
        totals.read_ms += since(t1);
        if (!any) totals.seek_ms = since(begun);

        const auto t2 = Clock::now();
        Pending now;
        if (!graph->process(frame, time * 1000, !any || odd || pipeline::breaksHistory(packet.flags), now.out, packet.sequence, &packet.colorInfo, &packet.hardwareSurface, false)) { fail(std::format("{} failed at {:.3f} s", backendName(graph->failedBackend()), time)); break; }
        if (frame->hw_frames_ctx || packet.hardwareSurface.present()) now.held = av_frame_clone(frame);
        pending.push_back(std::move(now));
        auto& p = pending.back();
        totals.work_ms += since(t2);
        if (!ahead) {
            const auto t3 = Clock::now();
            const bool well = settled(p);
            totals.wait_ms += since(t3);
            if (!well) break;
        }
        bool well = true;
        if (any) {
            for (uint32_t j = 1; j < multiplier && well; ++j) {
                const pipeline::BatchFrame* made = nullptr;
                for (uint32_t k = 0; k < p.out.batch.count; ++k) {
                    const auto& f = p.out.batch.frames[k];
                    const bool good = f.validity == pipeline::GenerationValidity::Valid || (ahead && f.validity == pipeline::GenerationValidity::Pending);
                    if (f.kind == pipeline::FrameKind::Generated && f.subframe == j && good) made = &f;
                }
                const double at = before + (time - before) * j / multiplier;
                if (made) ++totals.generated; else ++totals.held;
                well = made ? encode(made->lease->slot, true, at, j, even) : encode(lastSlot, false, at, j, even);
            }
        }
        if (!well) break;
        const auto& real = p.out.batch.frames[p.out.batch.count - 1];
        place = even ? std::llround((time - want.first_s) / frame_s) : place + 1;
        lastSlot = real.lease->slot;
        ++totals.source;
        if (!encode(lastSlot, false, time, 0, even)) break;
        p.fence = ring.lastSignaledValue();
        for (uint32_t k = 0; k < p.out.batch.count; ++k)
            if (p.out.batch.frames[k].lease) p.out.batch.frames[k].lease->consumerFence = p.fence;
        totals.seconds += any ? time - before : interval;
        before = time;
        any = true;
    }
    if (end && any && !cancel && error.empty()) {
        // The last picture stays as long as the others did.
        for (uint32_t j = 1; j < multiplier; ++j, ++totals.held)
            if (!encode(lastSlot, false, before + interval * j / multiplier, j, frame_s > 0)) break;
        if (!enough && error.empty() && !encoder.drain(true) && !enough) fail(encoder.error());
    }
    quiet();
    totals.sink_ms = sinkMs;
    // The encoder's own waiting is part of encode_ms, without the sink's.
    totals.encode_ms -= sinkMs;
    totals.wait_ms += encoder.waitedMs() - waitedBefore;
    totals.memory_mb = memoryMb();
    log::info("stream", std::format("run from {:.3f} s: {} source, {} generated, {} held, {:.2f} s of video in {:.0f} ms (seek {:.0f}, read {:.0f}, work {:.0f}, encode {:.0f}, wait {:.0f}, sink {:.0f}), {} MB{}", start, totals.source, totals.generated, totals.held, totals.seconds, since(begun), totals.seek_ms, totals.read_ms, totals.work_ms, totals.encode_ms, totals.wait_ms, totals.sink_ms, totals.memory_mb, end ? ", to the end" : ""));
    if (!error.empty()) return VEYRA_E_FAILED;
    return end && !enough && !cancel ? VEYRA_STREAM_END : VEYRA_STREAM_ENOUGH;
}

extern "C" {

uint32_t veyra_stream_version(void) { return VEYRA_STREAM_VERSION; }

int veyra_stream_card_get(veyra_stream_card* out) {
    if (!out || out->struct_size != sizeof(veyra_stream_card)) return VEYRA_E_ARG;
    try {
        noConsole();
        gfx::D3D12DeviceContext ctx;
        gfx::DeviceContextDesc dd;
        Status st = Status::Ok;
        if (!ctx.initialize(dd, st)) return VEYRA_E_FAILED;
        const auto& a = ctx.adapter();
        out->nvidia = a.isNvidia;
        out->device_id = a.deviceId;
        out->memory = a.dedicatedVideoMemoryBytes;
        put(out->name, sizeof out->name, narrow(a.description));
        put(out->driver, sizeof out->driver, narrow(a.driverVersion));
        ctx.shutdown();
        return VEYRA_OK;
    } catch (...) {
        return VEYRA_E_EXCEPTION;
    }
}

veyra_stream* veyra_stream_open(const veyra_stream_request* request, veyra_stream_info* info, char* err, uint32_t err_size) {
    if (!request || request->struct_size != sizeof(veyra_stream_request) || !info || info->struct_size != sizeof(veyra_stream_info)) {
        put(err, err_size, "vrv-enhance and veyra_capi.dll are of different versions");
        return nullptr;
    }
    std::string why = "out of memory";
    try {
        noConsole();
        auto s = std::make_unique<veyra_stream>();
        s->want = *request;
        s->path = widen(request->path_utf8);
        *info = {};
        info->struct_size = sizeof(veyra_stream_info);
        if (s->path.empty()) why = "no file";
        else if (s->open(*info)) return s.release();
        else why = s->error;
    } catch (const std::exception& e) {
        why = e.what();
    } catch (...) {
    }
    put(err, err_size, why);
    return nullptr;
}

int veyra_stream_turn(veyra_stream* s, const veyra_stream_request* request, veyra_stream_info* info, char* err, uint32_t err_size) {
    if (!s || !request || request->struct_size != sizeof(veyra_stream_request) || !info || info->struct_size != sizeof(veyra_stream_info)) return VEYRA_E_ARG;
    bool well = false;
    // A stop from before was for the run before.
    s->cancel = false;
    try {
        s->want = *request;
        s->path = widen(request->path_utf8);
        *info = {};
        info->struct_size = sizeof(veyra_stream_info);
        well = s->open(*info);
    } catch (const std::exception& e) {
        s->error = e.what();
    } catch (...) {
        s->error = "something went wrong in the engine";
    }
    if (!well) put(err, err_size, s->error);
    return well ? VEYRA_OK : VEYRA_E_FAILED;
}

int veyra_stream_run(veyra_stream* s, double start_s, veyra_stream_sink sink, void* user, veyra_stream_totals* totals, char* err, uint32_t err_size) {
    if (!s || !sink || !std::isfinite(start_s) || !totals || totals->struct_size != sizeof(veyra_stream_totals)) return VEYRA_E_ARG;
    *totals = {};
    totals->struct_size = sizeof(veyra_stream_totals);
    s->sink = sink;
    s->user = user;
    int r = VEYRA_E_FAILED;
    s->cancel = false;
    try {
        r = s->run(start_s, *totals);
    } catch (const std::exception& e) {
        s->error = e.what();
    } catch (...) {
        s->error = "something went wrong in the engine";
    }
    if (r == VEYRA_E_FAILED) put(err, err_size, s->error);
    return r;
}

void veyra_stream_cancel(veyra_stream* s) {
    if (s) s->cancel = true;
}

void veyra_stream_close(veyra_stream* s) { delete s; }

} // extern "C"
