# Credits and third-party notices

VRV (REBORN MP) is a small Rust app wrapped around other people's excellent work. This page lists what it is built on, what was used for reference only, and the licence each comes under. The installer also carries the licence texts in `licenses\`.

## Projects this one is built on

### Veyra (Veyra-NRVideo), by Likely7: the video engine
- https://github.com/Likely7/Veyra-NRVideo · **GPL-3.0**
- **Code used:** yes, the whole engine. Decoding, every upscaler and enhancement (RTX Video SR, DLSS, NIS, FSR, denoise, anti-aliasing, RTX Video HDR), every frame-generation backend (NVIDIA VFG, DLSS FG with optical flow, XeSS, FSR), frame pacing, HDR output, the WASAPI audio renderer with tempo control, and the subtitle loader and overlay (libass) all come from Veyra.
- VRV builds Veyra 2.2.6 (commit `c1f37dad`) from source with a small patch, published in [`veyra-patch/`](veyra-patch/). The patch adds debanding, loudness levelling and the hook for VRV's C bridge.
- VRV's own code is the Rust app, the Slint interface and the C bridge (`engine/capi`) that exposes the engine to Rust.
- Three parts of the app are Rust versions of Veyra 2.2.3's own app code: keeping the screen awake and opting out of Windows power throttling while a video plays (`crates/vrv/src/power.rs`, after Veyra's `PlaybackPowerGuard`), the GPU load reading that feeds the engine's overload guard (`crates/vrv/src/gpu_load.rs`, after Veyra's utilisation sampler), and keeping the GPU priority at High while OBS runs (`crates/vrv/src/obs.rs`, after Veyra's OBS compatibility rule).
- Nearly all of the picture quality you see comes from Veyra.

### mpv, by the mpv developers: reference for player features
- https://github.com/mpv-player/mpv · GPL-2.0+ / LGPL-2.1+
- **Code used:** none. These VRV features were modelled on mpv's behaviour and written from scratch:
  - chapters and skipping the opening/ending
  - playback speed with the pitch kept
  - screenshots
  - loading subtitle files next to the video (like `sub-auto`)
  - a second subtitle track at the top of the picture (like `secondary-sid`)
  - **debanding:** the ring-sampling idea of mpv's `deband` filter, itself after flash3kyuu
  - **loudness levelling / night mode:** the compressor idea behind mpv's audio filters
  - **seek-bar previews:** the thumbnail idea from mpv's community scripts

### rqbit, by Igor Katson: the torrent engine
- https://github.com/ikatson/rqbit · **Apache-2.0**
- **Code used:** yes. `librqbit` and its crates run the Downloads page: magnet links, peers, DHT, trackers, and the streams VRV plays from while a torrent downloads.
- VRV adds Windows support for holding all of it to one network interface (a VPN's), as changed copies of two crates in [`third_party/`](third_party/) (see its README).

### qBittorrent's search plugins: reference for the plugin format
- https://github.com/qbittorrent/search-plugins · GPL-2.0+
- **Code used:** none. VRV's Lua search plugins take the same shape (a `search(what, category)` function, results with name, link, size, seeders, leechers), so plugins written for qBittorrent can be ported to Lua. VRV ships no plugins.

### Through Veyra
Veyra credits these in its [THIRD_PARTY_NOTICES.md](https://github.com/Likely7/Veyra-NRVideo/blob/main/THIRD_PARTY_NOTICES.md) (copied into the installer as `licenses\Veyra-THIRD_PARTY_NOTICES.md`). The ones VRV leans on most:
- **Magpie** ([Blinue/Magpie](https://github.com/Blinue/Magpie), GPL-3.0) and **Anime4K** ([bloc97/Anime4K](https://github.com/bloc97/Anime4K), MIT): the bilateral video denoise. VRV's debanding was added to this same shader.
- **Magpie experimental branch** ([SAOG0721/Magpie](https://github.com/SAOG0721/Magpie), MIT notices): FXAA / SMAA / MLAA anti-aliasing.
- **NVIDIA Image Scaling SDK** ([NVIDIAGameWorks/NVIDIAImageScaling](https://github.com/NVIDIAGameWorks/NVIDIAImageScaling), MIT): NIS upscaling.
- **AMD FidelityFX SDK** (MIT) and **Intel XeSS SDK** (Intel Simplified Software License): FSR and XeSS frame generation.

## Libraries in the installer
| Library | Licence | Used for |
|---|---|---|
| FFmpeg 9.0.2 (built by vcpkg with Veyra's patches) | LGPL-2.1+ / GPL (see `licenses\ffmpeg-copyright.txt`) | Decoding and demuxing; seek-bar previews |
| dav1d | BSD-2-Clause | AV1 decoding |
| libass, FreeType, FriBidi, HarfBuzz | ISC, FTL/GPL-2, LGPL-2.1, MIT | ASS/SSA subtitle rendering |
| zlib | zlib | Compression |
| libdovi (dovi_tool) | MIT | Dolby Vision metadata |
| Microsoft Visual C++ runtime | Microsoft redistributable | Runtime for the engine DLLs |

## VRV Server
The media server in `server\` is a separate program under its own licence, the PolyForm Strict License 1.0.0 (`server\licenses\VRV-Server.txt`). It contains no code from Veyra or any other GPL project.
- **Rust crates:** 348, every one with its licence, address and text in `server\licenses\THIRD-PARTY.txt`. rqbit is in it too, with VRV's changes.
- **FFmpeg 9.0.2** (`ffmpeg.exe`, `ffprobe.exe` and their DLLs): LGPL-2.1+, built from its unchanged source without the GPL parts, with zimg (WTFPL), dav1d (BSD-2-Clause), Intel VPL (MIT) and zlib. How it was built, where its source is, and every text: `server\licenses\FFmpeg.txt`.
- **`vrv-enhance.exe`,** which makes its RTX streams, is part of VRV: Veyra's engine, GPL-3.0, source in [`crates/enhance`](crates/enhance) and [`engine/capi`](engine/capi).
- **Plex, Jellyfin and Hayase** showed what a good media server and web player offer. No code of theirs is in it.

## Rust crates in the app
| Crate | Licence |
|---|---|
| [Slint](https://slint.dev) 1.19 (the whole interface) | GPL-3.0 (one of Slint's licence options) |
| windows (windows-rs) | MIT or Apache-2.0 |
| image | MIT or Apache-2.0 |
| serde, serde_json | MIT or Apache-2.0 |
| ureq | MIT or Apache-2.0 |
| rfd | MIT |
| raw-window-handle | MIT, Apache-2.0 or Zlib |
| zip | MIT |
| sha2 | MIT or Apache-2.0 |
| tiny-skia (build tool only) | BSD-3-Clause |
| librqbit and its crates (rqbit) | Apache-2.0 (two patched copies in `third_party/`) |
| tokio, reqwest, bytes, rand, anyhow, url | MIT or Apache-2.0 |
| windows-sys | MIT or Apache-2.0 |
| mlua, lua-src (Lua 5.4 built in) | MIT; Lua itself MIT (`licenses\Lua-MIT.txt`) |

## Show information
- **[AniList](https://anilist.co)**: covers, banners, titles, synopses, genres, scores and the airing schedule, through its public GraphQL API.
- **[Kitsu](https://kitsu.io)**: per-episode synopses, titles, air dates and lengths, through its public API.
- **[TMDB](https://www.themoviedb.org)**: Discover's Films and TV (lists, search, film and show pages, seasons and episodes), and the films and shows in your Films and TV folders, through its API. VRV uses TMDB and the TMDB APIs but is not endorsed, certified, or otherwise approved by TMDB. The TMDB logo in Settings → About is TMDB's own ([`crates/vrv/ui/credits/`](crates/vrv/ui/credits/)).

VRV only sends them show names (to AniList) and AniList ids (to Kitsu), and keeps the images on your PC. You can turn it off in Settings. TMDB gets only what Discover's Films and TV ask for (the lists, your searches, the pages you open) and your Films and TV folders' names and years. Discover keeps TMDB's pictures in memory only; your folders' TMDB info and pictures are saved on your PC, read again after a month, and deleted when five months old (TMDB's terms allow six).

## NVIDIA
VRV uses **NVIDIA DLSS** (DLSS Super Resolution, DLAA, DLSS Frame Generation), the **NVIDIA RTX Video SDK** (RTX Video Super Resolution, RTX Video HDR) and the **NVIDIA Video Effects SDK** (`nvidia-vfx`: NVIDIA VFG frame generation and Video Effects super resolution).

These are NVIDIA's proprietary runtimes under NVIDIA's own licences (the NVIDIA RTX SDKs License, and the NVIDIA Software License Agreement with its AI product terms). **VRV does not include or redistribute them.** The app downloads them from NVIDIA (DLSS from NVIDIA's GitHub, `nvidia-vfx` from NVIDIA's package server), or installs the RTX Video SDK zip you download from developer.nvidia.com yourself. It checks each file's NVIDIA signature and SHA-256 first. The licence texts are saved next to the files in `runtime_local\licenses\`.

NVIDIA, GeForce, GeForce RTX, RTX and DLSS are trademarks of NVIDIA Corporation. VRV is not sponsored or endorsed by NVIDIA.

## The name
"VRV" was also the name of Crunchyroll's streaming service, which closed in 2023. This project has no connection to Crunchyroll, Sony or that service. VRV (REBORN MP) is an unofficial personal media player for files you already have.
