// The one thing veyra_stream.cpp needs from veyra_capi.cpp: how the flat
// settings of the C interface become the engine's.
#pragma once

#include "veyra_capi.h"
#include "veyra/engine/EnhancementSettings.h"

#include <string>

namespace vrv {
// Empty: taken. Else why not.
std::string settingsFrom(const veyra_settings& from, veyra::engine::EnhancementSettings& to);
}
