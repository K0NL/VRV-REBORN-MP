# VRV (REBORN) engine bridge. Added to Veyra's build through the one-line hook
# in engine/patches/0001-vrv-capi-hook.patch (VRV_CAPI_DIR), so it links the
# same targets, flags and SDK paths as Veyra's own executables.
set(VEYRA_UI_DIR "${CMAKE_SOURCE_DIR}/apps/veyra/ui")
add_library(veyra_capi SHARED
  src/veyra_capi.cpp
  # An enhanced stream for vrv-enhance.exe (include/veyra_stream.h).
  src/veyra_stream.cpp
  src/stream_encoder.cpp
  # Veyra's own subtitle renderer (layered window over the video), reused as-is.
  "${VEYRA_UI_DIR}/SubtitleOverlay.cpp")
target_include_directories(veyra_capi PUBLIC include PRIVATE "${VEYRA_UI_DIR}")
# NVENC headers, where Veyra has them.
target_include_directories(veyra_capi PRIVATE "${VEYRA_NVENC_HEADERS_ROOT}/include")
target_compile_features(veyra_capi PRIVATE cxx_std_20)
target_compile_options(veyra_capi PRIVATE /utf-8)
target_compile_definitions(veyra_capi PRIVATE VEYRA_CAPI_BUILD=1 NOMINMAX WIN32_LEAN_AND_MEAN UNICODE _UNICODE)
target_link_libraries(veyra_capi PRIVATE veyra_engine gdiplus comctl32 uxtheme dwmapi msimg32 usp10)

# Full ASS/SSA subtitles (fansub typesetting, karaoke, MKV fonts) via libass,
# exactly as Veyra's UI build does it (static libass + FreeType/FriBidi/HarfBuzz).
if(VEYRA_LIBASS_ROOT AND EXISTS "${VEYRA_LIBASS_ROOT}/include/ass/ass.h")
  target_sources(veyra_capi PRIVATE "${VEYRA_UI_DIR}/AssSubtitleRenderer.cpp")
  target_include_directories(veyra_capi PRIVATE "${VEYRA_LIBASS_ROOT}/include")
  target_compile_definitions(veyra_capi PRIVATE VEYRA_HAS_LIBASS=1)
  foreach(lib ass harfbuzz fribidi freetype libpng16 zs bz2 brotlidec brotlicommon)
    target_link_libraries(veyra_capi PRIVATE "${VEYRA_LIBASS_ROOT}/lib/${lib}.lib")
  endforeach()
  message(STATUS "VRV capi: libass ASS rendering enabled (${VEYRA_LIBASS_ROOT})")
else()
  message(STATUS "VRV capi: libass not found; ASS tracks use the plain styled renderer")
endif()

# Import library name the Rust side links against: veyra_capi.lib.
set_target_properties(veyra_capi PROPERTIES OUTPUT_NAME veyra_capi)
