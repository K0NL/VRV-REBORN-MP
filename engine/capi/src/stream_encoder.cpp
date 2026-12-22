#include "stream_encoder.h"

#include "veyra/Log.h"

#include <d3dcompiler.h>
#include <algorithm>
#include <bit>
#include <chrono>
#include <cstring>
#include <format>

namespace vrv {
using namespace veyra::pipeline;

// The headers and the structures' layout belong together, as in Veyra's encoder.
static_assert(NVENCAPI_MAJOR_VERSION == 13 && NVENCAPI_MINOR_VERSION == 0, "NVENC needs the 13.0 headers Veyra uses");

namespace {
// The picture as encoders take it: a plane of brightness, one of colour at half
// the size. Compiled here at the start (a few milliseconds), so the installed
// app needs no further shader file. Mode 0: 8 bits, 1: 10 bits, 2: HDR10, whose
// picture comes in PQ and BT.2020 already. Colour sits where H.264 and H.265
// say it does when nothing else is written: on the left column, between rows.
constexpr char kShader[] = R"(
Texture2D<float4> rgb : register(t0);
RWTexture2D<float> yPlane : register(u0);
RWTexture2D<float2> uvPlane : register(u1);
cbuffer Constants : register(b0) { uint width; uint height; uint mode; uint unused; uint4 more; };
float3 yuv(float3 c) {
    const float3 k = mode == 2 ? float3(0.2627, 0.6780, 0.0593) : float3(0.2126, 0.7152, 0.0722);
    const float y = dot(c, k);
    return float3(y, (c.b - y) / (2.0 * (1.0 - k.z)), (c.r - y) / (2.0 * (1.0 - k.x)));
}
float luma(float y) { return mode == 0 ? (16.0 + 219.0 * y) / 255.0 : round(64.0 + 876.0 * y) * 64.0 / 65535.0; }
float2 chroma(float2 uv) { return mode == 0 ? (128.0 + 224.0 * uv) / 255.0 : round(512.0 + 896.0 * uv) * 64.0 / 65535.0; }
float3 at(int2 p) { return saturate(rgb[clamp(p, int2(0, 0), int2(width - 1, height - 1))].rgb); }
[numthreads(16, 16, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (id.x >= width || id.y >= height) return;
    const int2 p = int2(id.xy);
    yPlane[id.xy] = luma(yuv(at(p)).x);
    if ((id.x & 1) == 0 && (id.y & 1) == 0) {
        const float3 c = (at(p + int2(-1, 0)) + 2.0 * at(p) + at(p + int2(1, 0)) + at(p + int2(-1, 1)) + 2.0 * at(p + int2(0, 1)) + at(p + int2(1, 1))) / 8.0;
        uvPlane[id.xy / 2] = chroma(yuv(c).yz);
    }
}
)";

bool compile(std::vector<uint8_t>& out, std::string& why) {
    Microsoft::WRL::ComPtr<ID3DBlob> code, words;
    const HRESULT hr = D3DCompile(kShader, sizeof(kShader) - 1, "stream-planes", nullptr, nullptr, "main", "cs_5_1", D3DCOMPILE_OPTIMIZATION_LEVEL3, 0, &code, &words);
    if (FAILED(hr)) {
        why = words ? std::string(static_cast<const char*>(words->GetBufferPointer()), words->GetBufferSize()) : std::format("0x{:08X}", unsigned(hr));
        return false;
    }
    const auto* b = static_cast<const uint8_t*>(code->GetBufferPointer());
    out.assign(b, b + code->GetBufferSize());
    return true;
}
} // namespace

bool StreamEncoder::fail(std::string why) {
    error_ = std::move(why);
    veyra::log::error("stream-encoder", error_);
    return false;
}

bool StreamEncoder::check(NVENCSTATUS status, const char* what) {
    if (status == NV_ENC_SUCCESS) return true;
    const char* more = encoder_ && api_.nvEncGetLastErrorString ? api_.nvEncGetLastErrorString(encoder_) : "";
    return fail(std::format("NVENC {}: status {} {}", what, int(status), more ? more : ""));
}

bool StreamEncoder::open(veyra::gfx::D3D12DeviceContext& ctx, veyra::gfx::CommandSlotRing& ring, EnhanceGraph& graph, const EncoderWish& wish, Writer writer) {
    ctx_ = &ctx; ring_ = &ring; graph_ = &graph; wish_ = wish; writer_ = std::move(writer);
    w_ = graph.workWidth(); h_ = graph.workHeight();
    tenBits_ = wish.hevc;
    // It may have been open before, for other pictures.
    states_ = {}; convert_ = {}; headers_.clear(); error_.clear();
    submitted_ = completed_ = 0;
    if ((w_ | h_) & 1) return fail(std::format("the picture has to be even: {}x{}", w_, h_));
    if (wish.hdr && !(wish.hevc && graph.hdr10Output())) return fail("HDR needs H.265 and an HDR10 picture");

    wchar_t dir[MAX_PATH]{};
    GetSystemDirectoryW(dir, MAX_PATH);
    dll_ = LoadLibraryExW((std::wstring(dir) + L"\\nvEncodeAPI64.dll").c_str(), nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (!dll_) return fail(std::format("no nvEncodeAPI64.dll (Windows error {})", GetLastError()));
    using Create = NVENCSTATUS(NVENCAPI*)(NV_ENCODE_API_FUNCTION_LIST*);
    const auto create = reinterpret_cast<Create>(GetProcAddress(dll_, "NvEncodeAPICreateInstance"));
    if (!create) return fail("nvEncodeAPI64.dll has no NvEncodeAPICreateInstance");
    api_.version = NV_ENCODE_API_FUNCTION_LIST_VER;
    if (!check(create(&api_), "CreateInstance")) return false;
    NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS session{};
    session.version = NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS_VER;
    session.apiVersion = NVENCAPI_VERSION;
    session.device = ctx.device();
    session.deviceType = NV_ENC_DEVICE_TYPE_DIRECTX;
    if (!check(api_.nvEncOpenEncodeSessionEx(&session, &encoder_), "OpenSession")) return false;

    const GUID codec = wish.hevc ? NV_ENC_CODEC_HEVC_GUID : NV_ENC_CODEC_H264_GUID;
    const GUID quality = NV_ENC_PRESET_P4_GUID;
    const auto tuning = NV_ENC_TUNING_INFO_LOW_LATENCY;
    NV_ENC_PRESET_CONFIG preset{};
    preset.version = NV_ENC_PRESET_CONFIG_VER;
    preset.presetCfg.version = NV_ENC_CONFIG_VER;
    if (!check(api_.nvEncGetEncodePresetConfigEx(encoder_, codec, quality, tuning, &preset), "GetPreset")) return false;
    auto& c = preset.presetCfg;
    // Pictures come out in the order they're shown, and keyframes only where
    // they're asked for: a part begins with one, and has no other.
    c.frameIntervalP = 1;
    c.gopLength = NVENC_INFINITE_GOPLENGTH;
    auto& rc = c.rcParams;
    rc.rateControlMode = NV_ENC_PARAMS_RC_VBR;
    rc.averageBitRate = 0;
    rc.targetQuality = uint8_t(std::clamp(wish.quality, 1u, 51u));
    rc.maxBitRate = wish.mostKbps * 1000;
    rc.vbvBufferSize = wish.mostKbps * 1000; // more would need the codecs' High tier
    rc.vbvInitialDelay = rc.vbvBufferSize;
    rc.enableLookahead = 0;
    rc.multiPass = NV_ENC_MULTI_PASS_DISABLED;
    // Dark, flat stretches show blocks first: they get more.
    rc.enableAQ = 1;
    rc.aqStrength = 0;
    const auto colours = [&](auto& vui) {
        vui.videoSignalTypePresentFlag = 1;
        vui.videoFormat = NV_ENC_VUI_VIDEO_FORMAT_UNSPECIFIED;
        vui.videoFullRangeFlag = 0;
        vui.colourDescriptionPresentFlag = 1;
        vui.colourPrimaries = wish.hdr ? NV_ENC_VUI_COLOR_PRIMARIES_BT2020 : NV_ENC_VUI_COLOR_PRIMARIES_BT709;
        vui.transferCharacteristics = wish.hdr ? NV_ENC_VUI_TRANSFER_CHARACTERISTIC_SMPTE2084 : NV_ENC_VUI_TRANSFER_CHARACTERISTIC_BT709;
        vui.colourMatrix = wish.hdr ? NV_ENC_VUI_MATRIX_COEFFS_BT2020_NCL : NV_ENC_VUI_MATRIX_COEFFS_BT709;
    };
    if (wish.hevc) {
        c.profileGUID = NV_ENC_HEVC_PROFILE_MAIN10_GUID;
        auto& x = c.encodeCodecConfig.hevcConfig;
        x.idrPeriod = NVENC_INFINITE_GOPLENGTH;
        x.repeatSPSPPS = 0;
        x.level = wish.level;
        x.tier = NV_ENC_TIER_HEVC_MAIN;
        x.inputBitDepth = x.outputBitDepth = NV_ENC_BIT_DEPTH_10;
        colours(x.hevcVUIParameters);
    } else {
        c.profileGUID = NV_ENC_H264_PROFILE_HIGH_GUID;
        auto& x = c.encodeCodecConfig.h264Config;
        x.idrPeriod = NVENC_INFINITE_GOPLENGTH;
        x.repeatSPSPPS = 0;
        x.level = wish.level;
        colours(x.h264VUIParameters);
    }
    const auto format = tenBits_ ? NV_ENC_BUFFER_FORMAT_YUV420_10BIT : NV_ENC_BUFFER_FORMAT_NV12;
    NV_ENC_INITIALIZE_PARAMS init{};
    init.version = NV_ENC_INITIALIZE_PARAMS_VER;
    init.encodeGUID = codec;
    init.presetGUID = quality;
    init.tuningInfo = tuning;
    init.encodeWidth = init.maxEncodeWidth = init.darWidth = w_;
    init.encodeHeight = init.maxEncodeHeight = init.darHeight = h_;
    init.frameRateNum = wish.rateNum;
    init.frameRateDen = wish.rateDen;
    init.enablePTD = 1;
    init.encodeConfig = &c;
    init.bufferFormat = format;
    if (!check(api_.nvEncInitializeEncoder(encoder_, &init), "InitializeEncoder")) return false;
    headers_.resize(1024);
    uint32_t size = 0;
    NV_ENC_SEQUENCE_PARAM_PAYLOAD seq{};
    seq.version = NV_ENC_SEQUENCE_PARAM_PAYLOAD_VER;
    seq.inBufferSize = uint32_t(headers_.size());
    seq.spsppsBuffer = headers_.data();
    seq.outSPSPPSPayloadSize = &size;
    if (!check(api_.nvEncGetSequenceParams(encoder_, &seq), "GetSequenceParams")) return false;
    headers_.resize(size);

    if (FAILED(ctx.device()->CreateFence(0, D3D12_FENCE_FLAG_NONE, IID_PPV_ARGS(&fence_)))) return fail("no fence for the encoder");
    event_ = CreateEventW(nullptr, FALSE, FALSE, nullptr);
    if (!event_) return fail("no event for the encoder");
    const auto one = tenBits_ ? DXGI_FORMAT_R16_UNORM : DXGI_FORMAT_R8_UNORM;
    const auto two = tenBits_ ? DXGI_FORMAT_R16G16_UNORM : DXGI_FORMAT_R8G8_UNORM;
    y_ = makeTexture(ctx.device(), w_, h_, one, true);
    uv_ = makeTexture(ctx.device(), w_ / 2, h_ / 2, two, true);
    if (!y_ || !uv_) return fail("no room for the encoder's planes");
    std::vector<uint8_t> code;
    std::string why;
    if (!compile(code, why)) return fail("the encoder's shader: " + why);
    if (!convert_.create(ctx.device(), code, kOutputPoolSlots + 2, 1, 2)) return fail("the encoder's shader wasn't taken");
    for (unsigned i = 0; i < kOutputPoolSlots; ++i)
        if (auto* from = i < 2 ? graph.videoFrameResource(i) : graph.generatedFrameResource(i - 2)) makeSrv(ctx.device(), from, graph.outputFormat(), cpuHandleOf(convert_, i));
    makeUav(ctx.device(), y_.Get(), one, cpuHandleOf(convert_, kOutputPoolSlots));
    makeUav(ctx.device(), uv_.Get(), two, cpuHandleOf(convert_, kOutputPoolSlots + 1));
    for (auto& s : slots_) {
        s.input = makeTexture(ctx.device(), w_, h_, tenBits_ ? DXGI_FORMAT_P010 : DXGI_FORMAT_NV12, false);
        D3D12_HEAP_PROPERTIES hp{};
        hp.Type = D3D12_HEAP_TYPE_READBACK;
        D3D12_RESOURCE_DESC bd{};
        bd.Dimension = D3D12_RESOURCE_DIMENSION_BUFFER;
        bd.Width = (uint64_t(w_) * h_ * 4 + 4095) & ~4095ull;
        bd.Height = bd.DepthOrArraySize = bd.MipLevels = 1;
        bd.SampleDesc.Count = 1;
        bd.Layout = D3D12_TEXTURE_LAYOUT_ROW_MAJOR;
        if (!s.input || FAILED(ctx.device()->CreateCommittedResource(&hp, D3D12_HEAP_FLAG_NONE, &bd, D3D12_RESOURCE_STATE_COPY_DEST, nullptr, IID_PPV_ARGS(&s.output)))) return fail("no room for the encoder's pictures");
        const auto place = [&](ID3D12Resource* what, bool out, NV_ENC_REGISTERED_PTR& registered, NV_ENC_INPUT_PTR& mapped) {
            NV_ENC_REGISTER_RESOURCE r{};
            r.version = NV_ENC_REGISTER_RESOURCE_VER;
            r.resourceType = NV_ENC_INPUT_RESOURCE_TYPE_DIRECTX;
            r.resourceToRegister = what;
            r.width = out ? uint32_t(bd.Width) : w_;
            r.height = out ? 1 : h_;
            r.bufferFormat = out ? NV_ENC_BUFFER_FORMAT_U8 : format;
            r.bufferUsage = out ? NV_ENC_OUTPUT_BITSTREAM : NV_ENC_INPUT_IMAGE;
            if (!check(api_.nvEncRegisterResource(encoder_, &r), "RegisterResource")) return false;
            registered = r.registeredResource;
            NV_ENC_MAP_INPUT_RESOURCE m{};
            m.version = NV_ENC_MAP_INPUT_RESOURCE_VER;
            m.registeredResource = registered;
            if (!check(api_.nvEncMapInputResource(encoder_, &m), "MapResource")) return false;
            mapped = m.mappedResource;
            return true;
        };
        if (!place(s.input.Get(), false, s.registeredIn, s.mappedIn) || !place(s.output.Get(), true, s.registeredOut, s.mappedOut)) return false;
        s.in.version = NV_ENC_INPUT_RESOURCE_D3D12_VER;
        s.in.pInputBuffer = s.mappedIn;
        s.in.inputFencePoint.version = NV_ENC_FENCE_POINT_D3D12_VER;
        s.in.inputFencePoint.pFence = ctx.fence();
        s.in.inputFencePoint.bWait = 1;
        s.out.version = NV_ENC_OUTPUT_RESOURCE_D3D12_VER;
        s.out.pOutputBuffer = s.mappedOut;
        s.out.outputFencePoint.version = NV_ENC_FENCE_POINT_D3D12_VER;
        s.out.outputFencePoint.pFence = fence_.Get();
        s.out.outputFencePoint.bSignal = 1;
    }
    veyra::log::info("stream-encoder", std::format("{} {}x{} {}/{} a second, quality {}, at most {} kb/s, level {}, {} bits{}", wish.hevc ? "HEVC" : "H264", w_, h_, wish.rateNum, wish.rateDen, wish.quality, wish.mostKbps, wish.level, tenBits_ ? 10 : 8, wish.hdr ? ", HDR10" : ""));
    return true;
}

bool StreamEncoder::take(Slot& s, bool keep) {
    if (!s.pending) return true;
    const auto begun = std::chrono::steady_clock::now();
    if (fence_->GetCompletedValue() < s.value && (FAILED(fence_->SetEventOnCompletion(s.value, event_)) || WaitForSingleObject(event_, 10000) != WAIT_OBJECT_0)) return fail("the encoder didn't finish a picture in 10 s");
    NV_ENC_LOCK_BITSTREAM lock{};
    lock.version = NV_ENC_LOCK_BITSTREAM_VER;
    lock.outputBitstream = &s.out;
    if (!check(api_.nvEncLockBitstream(encoder_, &lock), "LockBitstream")) return false;
    waitedMs_ += std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - begun).count();
    const bool on = !keep || writer_(lock.outputTimeStamp, static_cast<const uint8_t*>(lock.bitstreamBufferPtr), lock.bitstreamSizeInBytes, lock.pictureType == NV_ENC_PIC_TYPE_IDR);
    const bool let = check(api_.nvEncUnlockBitstream(encoder_, &s.out), "UnlockBitstream");
    s.pending = false;
    ++completed_;
    return on && let;
}

bool StreamEncoder::encode(unsigned slot, bool generated, bool key, uint64_t number) {
    auto& s = slots_[submitted_ % kSlots];
    if (!take(s, true)) return false;
    if (slot >= (generated ? kGeneratedPoolSlots : 2)) return fail("the encoder was given a picture that doesn't exist");
    veyra::Status st = veyra::Status::Ok;
    uint32_t at = 0;
    auto* list = ring_->acquireNext(at, st);
    if (!list) return fail("no command list for the encoder");
    auto* from = generated ? graph_->generatedFrameResource(slot) : graph_->videoFrameResource(slot);
    states_.transition(list, from, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);
    states_.transition(list, y_.Get(), D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
    states_.transition(list, uv_.Get(), D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
    const float values[8] = {std::bit_cast<float>(w_), std::bit_cast<float>(h_), std::bit_cast<float>(wish_.hdr ? 2u : tenBits_ ? 1u : 0u), 0, 0, 0, 0, 0};
    convert_.bind(list, values, gpuHandleOf(convert_, slot + (generated ? 2 : 0)).ptr, gpuHandleOf(convert_, kOutputPoolSlots).ptr);
    list->Dispatch((w_ + 15) / 16, (h_ + 15) / 16, 1);
    states_.uavBarrier(list, y_.Get());
    states_.uavBarrier(list, uv_.Get());
    states_.transition(list, y_.Get(), D3D12_RESOURCE_STATE_COPY_SOURCE);
    states_.transition(list, uv_.Get(), D3D12_RESOURCE_STATE_COPY_SOURCE);
    states_.transition(list, s.input.Get(), D3D12_RESOURCE_STATE_COPY_DEST);
    for (unsigned plane = 0; plane < 2; ++plane) {
        D3D12_TEXTURE_COPY_LOCATION a{}, b{};
        a.pResource = plane ? uv_.Get() : y_.Get();
        b.pResource = s.input.Get();
        a.Type = b.Type = D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX;
        b.SubresourceIndex = plane;
        list->CopyTextureRegion(&b, 0, 0, 0, &a, nullptr);
    }
    states_.transition(list, s.input.Get(), D3D12_RESOURCE_STATE_COMMON);
    states_.transition(list, from, D3D12_RESOURCE_STATE_COMMON);
    if (!ring_->submitAndSignal(at)) return fail("the encoder's work wasn't taken");
    s.in.inputFencePoint.waitValue = ring_->lastSignaledValue();
    s.value = submitted_ + 1;
    s.out.outputFencePoint.signalValue = s.value;
    NV_ENC_PIC_PARAMS pic{};
    pic.version = NV_ENC_PIC_PARAMS_VER;
    pic.inputWidth = w_;
    pic.inputHeight = h_;
    pic.inputBuffer = &s.in;
    pic.outputBitstream = &s.out;
    pic.bufferFmt = tenBits_ ? NV_ENC_BUFFER_FORMAT_YUV420_10BIT : NV_ENC_BUFFER_FORMAT_NV12;
    pic.pictureStruct = NV_ENC_PIC_STRUCT_FRAME;
    pic.inputTimeStamp = number;
    pic.inputDuration = 1;
    if (key) pic.encodePicFlags = NV_ENC_PIC_FLAG_FORCEIDR;
    if (!check(api_.nvEncEncodePicture(encoder_, &pic), "EncodePicture")) return false;
    s.pending = true;
    ++submitted_;
    return true;
}

bool StreamEncoder::drain(bool keep) {
    bool well = true;
    while (completed_ < submitted_) {
        auto& s = slots_[completed_ % kSlots];
        if (!s.pending) { ++completed_; continue; }
        // One that says stop still leaves the rest to be thrown away.
        if (!take(s, keep && well)) well = false;
        if (s.pending) return false;
    }
    return well;
}

void StreamEncoder::close() {
    if (encoder_) {
        drain(false);
        for (auto& s : slots_) {
            if (s.mappedOut) api_.nvEncUnmapInputResource(encoder_, s.mappedOut);
            if (s.mappedIn) api_.nvEncUnmapInputResource(encoder_, s.mappedIn);
            if (s.registeredOut) api_.nvEncUnregisterResource(encoder_, s.registeredOut);
            if (s.registeredIn) api_.nvEncUnregisterResource(encoder_, s.registeredIn);
            s = {};
        }
        api_.nvEncDestroyEncoder(encoder_);
        encoder_ = nullptr;
    }
    if (event_) CloseHandle(event_);
    event_ = nullptr;
    if (dll_) FreeLibrary(dll_);
    dll_ = nullptr;
}

} // namespace vrv
