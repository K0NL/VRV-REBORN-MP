<p align="center"><img src="ui/brand/icon-256.png" width="96" alt="VRV (REBORN MP) icon"></p>

<h1 align="center">VRV (REBORN MP)</h1>

<p align="center">
An anime, film and TV player for Windows with a video engine of its own, written in Rust.<br>
It upscales with RTX, raises the FPS, turns SDR into HDR, and looks like a streaming app for your own files.<br>
An optional media server brings the same library to an iPad, a phone or a TV.
</p>

<p align="center">
<a href="../../releases/latest"><b>Download the installer</b></a> ·
<a href="SETUP.txt">How to set it up</a> ·
<a href="#what-has-been-tested">What's been tested</a> ·
<a href="#credits">Credits</a>
</p>

<p align="center">
<a href="https://www.youtube.com/watch?v=ftbmhxNm7qE"><img src="docs/screenshots/00-clip.jpg" alt="The 30-second clip: a film at 24 FPS on the left, the same film with VRV at 120 FPS on the right"></a><br>
<sub><b><a href="https://www.youtube.com/watch?v=ftbmhxNm7qE">Watch the 30-second clip</a></b> · Film: <a href="https://commons.wikimedia.org/wiki/File:HERO_-_Blender_Open_Movie-full_movie.webm">HERO</a> by the Blender Foundation, <a href="https://creativecommons.org/licenses/by/4.0/">CC BY 4.0</a>, cut and enhanced with VRV</sub>
</p>

![Call of the Night playing in VRV with English subtitles at the bottom and Japanese at the top](docs/screenshots/01-player-dual-subs.jpg)

> **Unofficial personal project.** Not affiliated with Crunchyroll (whose old streaming service was also called VRV) or NVIDIA. VRV plays your own files and torrents you add yourself. It isn't a streaming service and comes with no videos and no sites.

## Contents
[In short](#in-short) · [The engine](#the-engine) · [Your library](#your-library) · [The player](#the-player) · [Downloads and Stream](#downloads-and-stream) · [Discover](#discover) · [The media server](#the-media-server) · [What you need](#what-you-need) · [Install](#install) · [What has been tested](#what-has-been-tested) · [Privacy](#privacy) · [Licence](#licence) · [Credits](#credits)

---

## In short

- **Its own engine.** VRV reads, improves and shows every picture itself. No other player is behind it, and nothing else has to be installed for it.
- **Sharper:** RTX Video Super Resolution or DLSS up to 4K, denoising, debanding, sharpening.
- **Smoother:** NVIDIA frame generation, 2X to 8X (24 FPS becomes up to 192), or DLSS up to 6X.
- **HDR** from HDR films, and from ordinary ones with RTX Video HDR.
- **Every picture on time:** made for 120, 144 and 240 Hz screens and for G-SYNC.
- **A library that looks like a streaming app,** with covers, episode names and pictures, "Continue watching", and seasons in one place: every show in a list, the one you pick beside it.
- **Torrents built in,** tied to your VPN: download, watch while it downloads, or stream and keep nothing.
- **A media server** for the iPad, the phone and the TV, with RTX for them, too.
- **Your shows are on another PC?** VRV here plays them from its server, with this PC's engine and effects.
- **No RTX card?** The same files play, with VRV's own upscaling, denoising and sharpening.

---

## The engine

| | |
|---|---|
| **Files** | MKV, WebM, MP4, M4V, MOV |
| **Video** | H.264, HEVC (H.265) and AV1, in 8 and 10 bits; HDR10 and HLG. On an ordinary screen HDR films get the right brightness and colours |
| **Sound** | AAC, FLAC, Opus, MP3, PCM, Apple Lossless, Dolby Digital and Digital Plus, **Dolby TrueHD** and **DTS-HD Master Audio** without loss, DTS |
| **Subtitles** | ASS and SSA with all their styling and the video's own fonts, SRT, WebVTT, PGS (Blu-ray). Two tracks at once |
| **Decoding** | on the graphics card, or on the processor when the card can't |

**What it can do to the picture** (each a switch of its own in the **Enhance** panel, `E`):

- **Upscaling:** RTX Video Super Resolution (Standard, High bitrate, Streaming; Low to Ultra), 1:1 Deblur, DLSS, or VRV's own for any graphics card. To 2K or 4K.
- **More FPS:** NVIDIA VFG 2X to 8X, or DLSS Frame Generation 2X to 6X. Nothing is made up between two equal pictures or across a cut, and subtitles go on top afterwards, so they never warp. If the card can't keep up, the engine lowers the FPS by itself and goes back up when there's room.
- **RTX Video HDR:** SDR to HDR on an HDR screen.
- **Denoising, debanding, sharpening:** VRV's own, for any graphics card.

![A film with the Enhance panel open: upscaling to 4K, denoising and frame generation at 6X](docs/screenshots/02-enhance-drawer.jpg)

**Timing:** every picture is shown at its own moment, on any refresh rate. A G-SYNC screen waits for the picture instead of the other way round: switch it on under **Enhance → Motion**, and it works in a window, too. VRV notices by itself which of the two a screen does.

**Presets** (keys `1` to `5`, or the strip at the top of the player):

| Key | Preset | What it does | Card |
|:---:|---|---|---|
| 1 | **Off** | The film as it is | any |
| 2 | **Everything** | RTX upscaling to 4K, sharpening, denoising, RTX HDR, 4X | RTX 40 / 50 |
| 3 | **Anime 144** | RTX upscaling to 4K, denoising, 6X: 24 FPS becomes 144 | RTX 40 / 50 |
| 4 | **Crisp** | RTX upscaling to 4K, light denoising | any RTX |
| 5 | **DLSS FG 4X** | RTX upscaling to 4K, DLSS Frame Generation 4X | RTX 50 |

A preset is a starting point. Settings can be kept for one show or for all.

**Not in it yet:** AVI, TS, WMV and FLV files, anti-aliasing, interlaced films made whole, Dolby Atmos objects (the sound itself plays), H.264 and HEVC in 12 bits or 4:4:4.

---

## Your library

- **Folders become shows.** Add a folder, and VRV finds covers, banners, descriptions, episode names and pictures: anime on AniList, MyAnimeList and Kitsu, with TMDB for the episode names they don't have; films and TV on TMDB. A wrong match is put right from the show's **⋯** menu.
- **Every show in a list,** the one you pick beside it with its episodes. Search, sort and filter it, or go through it with the arrow keys; `Enter` plays.
- **Seasons share one card,** with a dropdown that says how much is in each. Specials, OVAs and openings are in it, too.
- **Continue watching** remembers where you stopped, everywhere. **Recently added** shows what's new.
- **Rename files** in one form: the episode's name, the show, its number, like `The Day I Became a Shinigami - Bleach - S01E01.mkv`. You see every change first, and **Undo** puts all names back. Your progress and settings stay with the files.
- **Files that move keep their progress,** also to another drive.
- **Delete** a season or a show from its page, or tick several in Settings › Library › Manage library, where every show has its size. What's deleted is gone for good, and its space is free at once.
- **New episodes show up by themselves,** a couple of seconds after they're in the folder.
- **Search from anywhere:** `Ctrl+K`.
- **Your own background** behind the pages.
- **Two winter looks,** if you like: Snowed in (snow on the covers, which falls off under the mouse) or Northern lights. Off until you pick one in **Settings → Appearance**, and at rest while a video is open.

| | |
|---|---|
| ![Home with the last show over its banner, Continue watching and Recently added](docs/screenshots/03-home.jpg) | ![The library: every show in a list, the picked one beside it with its episodes](docs/screenshots/04-library.jpg) |
| **Home** | **Library** |
| ![Further down on a show: its episodes, with the mouse on one of them](docs/screenshots/05-show-page.jpg) | ![The search box over Home](docs/screenshots/11-search.jpg) |
| **A show's episodes** | **Search** |

---

## The player

- **Full screen belongs to the picture.** The controls come when the mouse moves and go after 5 seconds.
- **Skip opening** and **Skip ending** (`S`), **Up next** at the end of an episode, chapters on the seek bar, a preview picture when you point at it.
- **Half a minute ahead:** what comes next is loaded already, so a hard drive that is busy with something else doesn't stop the video, and skipping ahead in it is instant.
- **Speed** from 0.5× to 2× without changing the pitch, screenshots (`P`), volume to 200 %.
- **Tracks are remembered per show:** pick sound and subtitles once, and the next episodes open with them.
- **Night mode** lifts quiet speech and holds explosions down. Stereo from 5.1 for headphones.
- **Subtitles** in the size you like, straight from the player bar, with a delay and a box behind them if you want. Files beside the video load by themselves.
- **Playback info** (`I`): file, bitrate, FPS and pacing, what's at work, and how hard the CPU and the GPU work, down to the watts they draw. As boxes under the video, or as a bar across the top of the picture, in full screen too, with the same details and a live line of the FPS (**Settings → Playback**).
- **Open with** in File Explorer, and drag and drop.

All keys are in [SETUP.txt](SETUP.txt).

---

## Downloads and Stream

A torrent client is built in ([rqbit](https://github.com/ikatson/rqbit), Rust).

- **Tied to your VPN.** Choose the network torrents may use. Every connection is held to it; if the VPN drops, torrents pause.
- **Watch while it downloads,** or **Stream**: only what you're about to watch is fetched, into a cache that's gone when you stop.
- **Episodes join the show you have.** Tick the ones you want; the rest isn't even created.
- **Let your server do it:** connected to a VRV Server, one switch sends your downloads to that PC. It fetches them over its own VPN, into its own library.
- **Search plugins** are up to you: small text files that describe a site. VRV comes with none and recommends none.

Only download what you have the right to.

## Discover

What's trending, new and coming, from AniList and TMDB, with filters for genre, year, season and more. **Find** looks for an episode with your plugins; **Play**, **Download** or **Stream** does the rest.

| | |
|---|---|
| ![Discover's anime page](docs/screenshots/06-discover.jpg) | ![Discover's films](docs/screenshots/12-discover-films.jpg) |

---

## The media server

It comes with VRV and is off until you turn it on (**Settings → Media server**).

- **Nothing to install on the other device:** your library opens in its browser. A QR code lets it in.
- **One library, one progress:** stop on the iPad, go on at the PC.
- **Videos go out as they are** when the device can play them. Only what it can't play is converted.
- **Made for each screen:** your shows in a list with the picked one beside it on a PC or an iPad held sideways, covers on a phone.
- **RTX for every screen:** the PC upscales and raises the FPS while it streams, never more than that screen can show. Each can be turned off.
- **The same features:** subtitles as they were made, skip buttons, Up next, Discover, torrents, renaming, deleting, your own background, the winter looks.
- **On a PC of its own,** too, also one without a graphics card.
- **VRV on another PC can use it as well:** under **Settings → Connect to a server** its shows join that PC's library and play with that PC's own engine and effects. The server only sends the files, and the progress is shared. It can download for that PC, too, and its shows can be deleted from there.
- **Away from home:** through a private network such as [Tailscale](https://tailscale.com). Don't open a port in your router for it.

| | |
|---|---|
| ![The server's Home on an iPad](docs/screenshots/13-server-home.jpg) | ![The server's player on an iPad](docs/screenshots/14-server-player.jpg) |

![The server's library in a PC's browser](docs/screenshots/15-server-library.jpg)

---

## What you need

- **Windows 10 or 11,** 64-bit.
- **For the RTX features** an NVIDIA GeForce RTX card and a current driver:

| | any card | RTX 20 | RTX 30 | RTX 40 | RTX 50 |
|---|:---:|:---:|:---:|:---:|:---:|
| Playing, VRV's own upscaling, denoising, debanding, sharpening | ✅ | ✅ | ✅ | ✅ | ✅ |
| RTX upscaling, RTX Video HDR, DLSS upscaling | | ✅ | ✅ | ✅ | ✅ |
| NVIDIA VFG, 2X to 8X | | | | ✅ | ✅ |
| DLSS Frame Generation | | | | 2X | 2X to 6X |

(NVIDIA's requirements. Tried here on an RTX 5070.)

- **For RTX Video HDR and HDR films in HDR:** an HDR screen, with HDR on in Windows.

## Install

1. Run **`VRV-REBORN-MP-Setup.exe`** from [Releases](../../releases/latest). It installs for your account only. It isn't code-signed, so Windows may ask: **More info → Run anyway**.
2. With an RTX card: **Settings → NVIDIA features → Set up NVIDIA features**. VRV fetches DLSS and Video Effects from NVIDIA. For the RTX Video SDK NVIDIA wants a free account: VRV opens the page and installs the file as soon as it's in your Downloads. The first effect you switch on can take up to a minute to get ready; after that VRV loads them while you're still on Home.
3. **Add a folder,** open a show, play.

**Updates:** **Settings → Updates.** The download is checked against the checksum GitHub lists.

**Why NVIDIA's files aren't in the installer:** NVIDIA's terms don't let them be passed on in a public download like this one. VRV gets them from NVIDIA on your PC and checks NVIDIA's signature on each.

The full guide with all keys and help when something doesn't work: **[SETUP.txt](SETUP.txt)**.

---

## What has been tested

On one PC: Windows 11, RTX 5070, screens with 160 and 240 Hz.

| | |
|---|---|
| **Decoding** | Films and episodes in H.264, HEVC and AV1, picture by picture and sound by sound against FFmpeg: equal, on the graphics card and on the processor. DTS-HD without loss: not one of 207 million samples different |
| **Playing** | Jumps, pause, speeds, tracks, effects on and off while it plays, another window size, the next film: 37 to 52 steps in a row for each kind of film, with no picture lost |
| **Damaged files** | 7,600 damaged films: no crash, no hang |
| **In VRV** | Every kind of film above, streaming from a torrent, second subtitles, previews, resuming, 6X and DLSS |
| **Library, torrents, server** | see the [release notes](../../releases) of each version |

**Not tested:** Intel and AMD graphics cards, other NVIDIA cards, a PC that has no graphics card at all, Windows 10, a receiver for Dolby and DTS.

Found a problem? Open an issue with your graphics card, what you did, and the log (`%APPDATA%\VRV-REBORN\logs`).

---

## Privacy

VRV has no account and sends nothing about what you watch. To find covers and episode names it asks AniList, MyAnimeList (through Jikan), Kitsu and TMDB for a show by its name. When it starts, it looks on GitHub for a new version of itself, unless you turn that off in **Settings → Updates**. Torrents and plugin searches go only through the network you chose. The media server answers only devices you let in. If you connect VRV to a server of yours, VRV tells that server how far you watched its videos, and hands it the torrents you want it to download; it keeps no password, only a sign-in that Windows seals for your account.

## Licence

**VRV (REBORN MP) © K0NL.** You're welcome to use it for anything that isn't commercial, and to read the source here. Copying it, changing it or passing it on needs my permission: [PolyForm Strict License 1.0.0](https://polyformproject.org/licenses/strict/1.0.0). It comes with no warranty.

The video engine and the media server are part of VRV under the same licence; their source isn't in this repository, so VRV can't be built from here alone. Versions up to 2026.12.22.3 used Veyra's engine and stay under the GPL-3.0 they were released with.

## Credits

- **[Veyra](https://github.com/Likely7/Veyra-NRVideo)** by Likely7 was VRV's engine from the first version until December 2026, and showed what NVIDIA's tools can do for anime and films. VRV's own engine follows its example and has none of its code. If you want an open source player with these features and more, use Veyra.
- **[mpv](https://github.com/mpv-player/mpv)** set the bar for what a player should do. No mpv code is used.
- **Inside the engine:** [rav1d](https://github.com/memorysafety/rav1d) (AV1, BSD-2-Clause), [Symphonia](https://github.com/pdeljanov/Symphonia) (AAC, FLAC; MPL-2.0), [opus-pure](https://github.com/stephenberry/opus-pure) (BSD-3-Clause), [truehd](https://github.com/truehdd/truehdd) (Apache-2.0), [oxideav-dts](https://github.com/OxideAV/oxideav-dts) (MIT), filmcraft-ac3 (MIT or Apache-2.0), [HarfRust](https://github.com/harfbuzz/harfrust) (MIT).
- **Torrents:** [rqbit](https://github.com/ikatson/rqbit) by Igor Katson (Apache-2.0), with VRV's changes in [`third_party/`](third_party/).
- **Interface:** [Slint](https://slint.dev).
- **Show information:** [AniList](https://anilist.co), [MyAnimeList](https://myanimelist.net) through [Jikan](https://jikan.moe), [Kitsu](https://kitsu.io), and [TMDB](https://www.themoviedb.org). VRV uses TMDB and the TMDB APIs but is not endorsed, certified, or otherwise approved by TMDB.
- **NVIDIA:** DLSS, the RTX Video SDK and the Video Effects SDK are NVIDIA's, under NVIDIA's licences, and you download them from NVIDIA. NVIDIA, GeForce RTX and DLSS are trademarks of NVIDIA Corporation. VRV is not sponsored or endorsed by NVIDIA.

All licences: [CREDITS.md](CREDITS.md).
