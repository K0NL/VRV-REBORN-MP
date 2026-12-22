// The encoder of an enhanced stream: NVENC on the engine's own D3D12 device, as
// Veyra's NvencD3D12Encoder (src/sink) sets it up, with what a stream needs on
// top: keyframes where asked, a bitrate it stays under, 10 bits, more pictures
// in flight (the card encodes while it works on the next ones), and dropping
// what's under way after a jump.
#pragma once

#include "veyra/pipeline/EnhanceGraph.h"
#include "veyra/pipeline/GpuPassUtils.h"
#include "veyra/gfx/D3D12DeviceContext.h"
#include "veyra/gfx/CommandSlotRing.h"

#include <ffnvcodec/nvEncodeAPI.h>

#include <array>
#include <cstdint>
#include <functional>
#include <string>
#include <vector>

namespace vrv {

struct EncoderWish {
    bool hevc = true, hdr = false;
    unsigned level = 0, quality = 24, mostKbps = 40000;
    unsigned rateNum = 24, rateDen = 1;
};

class StreamEncoder {
public:
    // The number given to encode(), and the picture with start codes. False: stop.
    using Writer = std::function<bool(uint64_t number, const uint8_t* data, size_t size, bool key)>;

    ~StreamEncoder() { close(); }
    bool open(veyra::gfx::D3D12DeviceContext&, veyra::gfx::CommandSlotRing&, veyra::pipeline::EnhanceGraph&, const EncoderWish&, Writer);
    // The picture in this slot of the graph's outputs. `key`: a keyframe.
    bool encode(unsigned slot, bool generated, bool key, uint64_t number);
    // Everything under way comes out, or is thrown away.
    bool drain(bool keep);
    void close();

    const std::vector<uint8_t>& headers() const { return headers_; }
    const std::string& error() const { return error_; }
    double waitedMs() const { return waitedMs_; }

private:
    static constexpr unsigned kSlots = 6;
    struct Slot {
        Microsoft::WRL::ComPtr<ID3D12Resource> input, output;
        NV_ENC_REGISTERED_PTR registeredIn = nullptr, registeredOut = nullptr;
        NV_ENC_INPUT_PTR mappedIn = nullptr, mappedOut = nullptr;
        NV_ENC_INPUT_RESOURCE_D3D12 in{};
        NV_ENC_OUTPUT_RESOURCE_D3D12 out{};
        uint64_t value = 0;
        bool pending = false;
    };
    bool fail(std::string why);
    bool check(NVENCSTATUS status, const char* what);
    bool take(Slot& s, bool keep);

    HMODULE dll_ = nullptr;
    void* encoder_ = nullptr;
    NV_ENCODE_API_FUNCTION_LIST api_{};
    veyra::gfx::D3D12DeviceContext* ctx_ = nullptr;
    veyra::gfx::CommandSlotRing* ring_ = nullptr;
    veyra::pipeline::EnhanceGraph* graph_ = nullptr;
    EncoderWish wish_;
    bool tenBits_ = false;
    unsigned w_ = 0, h_ = 0;
    uint64_t submitted_ = 0, completed_ = 0;
    std::string error_;
    Microsoft::WRL::ComPtr<ID3D12Fence> fence_;
    HANDLE event_ = nullptr;
    veyra::pipeline::ComputePass convert_;
    veyra::pipeline::StateTracker states_;
    Microsoft::WRL::ComPtr<ID3D12Resource> y_, uv_;
    Writer writer_;
    std::vector<uint8_t> headers_;
    std::array<Slot, kSlots> slots_;
    double waitedMs_ = 0;
};

} // namespace vrv
