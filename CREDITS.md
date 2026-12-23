# Credits and third-party notices

What VRV (REBORN MP) owes to others: whose work is in it, whose work it learned from, and the licences. The installer also carries the texts: `licenses\THIRD-PARTY.txt` has every library in VRV's programs with its licence.

## Veyra, by Likely7

**[Veyra](https://github.com/Likely7/Veyra-NRVideo)** (GPL-3.0) was VRV's video engine from its first version until 2026.12.22.3. Everything you saw in those versions, from RTX upscaling to frame generation, HDR and the pacing of every picture, came from it.

It also showed what NVIDIA's tools can do for anime and films, and how much a player gains from them. VRV's own engine follows that example. It was written new, from NVIDIA's documentation and the published standards, and has none of Veyra's code in it. If you want an open source player with these features and many more, use Veyra.

Those earlier versions, with the changes VRV made to Veyra, stay available under the GPL-3.0 in this repository's history and [releases](https://github.com/K0NL/VRV-REBORN-MP/releases).

## Whose work VRV learned from

No code of theirs is in VRV.

- **[mpv](https://github.com/mpv-player/mpv)** set the bar for what a player should do: chapters and skipping, speed with the pitch kept, screenshots, subtitles beside the file, a second subtitle track, debanding, night mode, preview pictures on the seek bar.
- **Plex, Jellyfin and Hayase** showed what a good media server and web player offer.
- **[qBittorrent's search plugins](https://github.com/qbittorrent/search-plugins)** gave VRV's Lua search plugins their shape: a `search(what, category)` function whose results have a name, link, size, seeders and leechers. VRV comes with no plugins.
- **FFmpeg** was the measure: what VRV's engine decodes was compared with FFmpeg's result, picture by picture and sample by sample.

## Inside VRV

Every library is listed in `licenses\THIRD-PARTY.txt`. The ones that do the most:

| Library | Licence | What it does in VRV |
|---|---|---|
| [Slint](https://slint.dev) | Slint Royalty-free License 2.0 | the whole interface |
| [rav1d](https://github.com/memorysafety/rav1d), after VideoLAN's dav1d | BSD-2-Clause | AV1 on the processor |
| [Symphonia](https://github.com/pdeljanov/Symphonia) | MPL-2.0, unchanged | AAC and FLAC |
| [opus-pure](https://github.com/stephenberry/opus-pure) | BSD-3-Clause | Opus |
| [truehd](https://github.com/truehdd/truehdd) | Apache-2.0, with VRV's changes | Dolby TrueHD |
| [oxideav-dts](https://github.com/OxideAV/oxideav-dts) | MIT, with VRV's changes | DTS |
| filmcraft-ac3 | MIT or Apache-2.0 | Dolby Digital and Digital Plus |
| [HarfRust](https://github.com/harfbuzz/harfrust), [ttf-parser](https://github.com/harfbuzz/ttf-parser) | MIT; MIT or Apache-2.0 | letters of the subtitles |
| [rqbit](https://github.com/ikatson/rqbit), by Igor Katson | Apache-2.0, with VRV's changes in [`third_party/`](third_party/) | torrents |
| [mlua](https://github.com/mlua-rs/mlua) with Lua 5.4 | MIT | search plugins written in Lua |
| [windows-rs](https://github.com/microsoft/windows-rs) | MIT or Apache-2.0 | everything asked of Windows |
| Microsoft Visual C++ runtime | Microsoft's redistributable terms | needed by NVIDIA's part of the engine |

Decoding H.264 and H.265, drawing, timing, sound output, subtitles, and VRV's own upscaling, sharpening, denoising and debanding are VRV's own work. NVIDIA's driver is asked about G-SYNC, and its encoder used, by the header files NVIDIA publishes under the MIT licence ([NVAPI](https://github.com/NVIDIA/nvapi), Video Codec SDK).

## VRV Server

The media server in `server\` is a program of its own.
- **Its licence and those of its libraries:** `server\licenses\VRV-Server.txt` and `server\licenses\THIRD-PARTY.txt`.
- **FFmpeg 9.0.2** (`ffmpeg.exe`, `ffprobe.exe` and their DLLs) converts what a device can't play: LGPL-2.1+, built from its unchanged source without the GPL parts, with zimg (WTFPL), dav1d (BSD-2-Clause), Intel VPL (MIT) and zlib. How it was built, where its source is, and every text: `server\licenses\FFmpeg.txt`.
- **`vrv-enhance.exe`,** which makes its RTX streams, is VRV's engine without a window.

## Show information
- **[AniList](https://anilist.co)**: covers, banners, titles, synopses, genres, scores and the airing schedule, through its public GraphQL API.
- **[MyAnimeList](https://myanimelist.net)**, through **[Jikan](https://jikan.moe)**, and **[Kitsu](https://kitsu.io)**: per-episode synopses, titles, air dates and lengths, through their public APIs.
- **[TMDB](https://www.themoviedb.org)**: Discover's Films and TV (lists, search, film and show pages, seasons and episodes), the films and shows in your Films and TV folders, and the names, pictures and descriptions of anime episodes that AniList, MyAnimeList and Kitsu don't have, through its API. VRV uses TMDB and the TMDB APIs but is not endorsed, certified, or otherwise approved by TMDB. The TMDB logo in Settings → About is TMDB's own ([`crates/vrv/ui/credits/`](crates/vrv/ui/credits/)).

VRV only sends them show names (to AniList) and the numbers found for them, and keeps the images on your PC. You can turn it off in Settings. TMDB gets only what Discover's Films and TV ask for (the lists, your searches, the pages you open), your Films and TV folders' names and years, and the names of anime with episodes nobody else has a name for. Discover keeps TMDB's pictures in memory only; the TMDB info and pictures of what's in your library are saved on your PC, read again after a month, and deleted when five months old (TMDB's terms allow six).

## NVIDIA
VRV uses **NVIDIA DLSS** (DLSS Super Resolution, DLSS Frame Generation), the **NVIDIA RTX Video SDK** (RTX Video Super Resolution, RTX Video HDR) and the **NVIDIA Video Effects SDK** (`nvidia-vfx`: NVIDIA VFG frame generation and Video Effects super resolution).

These are NVIDIA's proprietary runtimes under NVIDIA's own licences (the NVIDIA RTX SDKs License, and the NVIDIA Software License Agreement with its AI product terms). **VRV does not include or redistribute them.** The app downloads them from NVIDIA (DLSS from NVIDIA's GitHub, `nvidia-vfx` from NVIDIA's package server), or installs the RTX Video SDK zip you download from developer.nvidia.com yourself. It checks each file's NVIDIA signature and SHA-256 first. The licence texts are saved next to the files in `runtime_local\licenses\`.

NVIDIA, GeForce, GeForce RTX, RTX and DLSS are trademarks of NVIDIA Corporation. VRV is not sponsored or endorsed by NVIDIA.

## The name
"VRV" was also the name of Crunchyroll's streaming service, which closed in 2023. This project has no connection to Crunchyroll, Sony or that service. VRV (REBORN MP) is an unofficial personal media player for files you already have.
