<p align="center"><img src="ui/brand/icon-256.png" width="104" alt="The VRV (REBORN MP) icon"></p>

<h1 align="center">VRV (REBORN MP)</h1>

<p align="center">
<b>Your anime, films and TV. Looking their best.</b><br>
A player and library for Windows with a video engine of its own, written in Rust.
</p>

<p align="center">
<a href="../../releases/latest"><img src="https://img.shields.io/github/v/release/K0NL/VRV-REBORN-MP?style=for-the-badge&label=Download&color=3f8cff" alt="Download the latest version"></a>
<img src="https://img.shields.io/badge/Windows-10%20%7C%2011-1b2a4a?style=for-the-badge" alt="For Windows 10 and 11">
<a href="#on-ipad-and-iphone"><img src="https://img.shields.io/badge/iPad%20%7C%20iPhone-17%2B-1b2a4a?style=for-the-badge" alt="For iPad and iPhone with version 17 or later"></a>
<img src="https://img.shields.io/badge/Price-free-1b2a4a?style=for-the-badge" alt="Free">
</p>

<p align="center">
<a href="https://www.youtube.com/watch?v=I4riL2M7wsc"><img src="docs/screenshots/00-24-120.webp" alt="Call of the Night at half speed: 24 FPS on the left, the same scene with VRV at 120 FPS on the right"></a><br>
<b><a href="https://www.youtube.com/watch?v=I4riL2M7wsc">▶ Watch the video</a></b> (72 seconds)<br>
<sub>The same scene at half speed: 24 FPS as it is, and 120 FPS with VRV.</sub>
</p>

<p align="center">
<a href="#install"><b>Install</b></a> ·
<a href="#what-it-does">What it does</a> ·
<a href="#the-media-server">Media server</a> ·
<a href="#on-ipad-and-iphone">iPad and iPhone</a> ·
<a href="#which-graphics-card">Which card?</a> ·
<a href="#questions">Questions</a> ·
<a href="#credits">Credits</a>
</p>

> **An unofficial personal project.** Not affiliated with Crunchyroll (whose old streaming service was also called VRV) or NVIDIA. VRV plays your own files and torrents you add yourself. It isn't a streaming service, and it comes with no videos and no sites.

---

## What it does

|  |  |
|---|---|
| **Sharper.** Upscales to 4K with RTX Video Super Resolution or DLSS, cleans up noise and banding. | **Smoother.** Turns 24 FPS into up to 192, without touching the subtitles. |
| **HDR.** Plays HDR films, and makes HDR from ordinary ones. | **On time.** Every frame at its own moment, on 60 to 240 Hz screens and with G-SYNC. |
| **Your library, sorted.** Covers, episode names, seasons, and where you stopped. | **On every screen.** Its own server brings the same library to an iPad, a phone, a TV or another PC. |
| **Torrents built in.** Held to the VPN you choose. Download, or watch and keep nothing. | **No RTX card?** Your files still play, and VRV's own upscaling works on any card. |

### One click for a better picture

![The player with the Enhance panel open: the Anime 144 preset, with 6X frame generation and G-SYNC on](docs/screenshots/02-enhance-drawer.jpg)

Pick a preset at the top of the player, or press `1` to `5`. Every effect also has its own switch in the **Enhance** panel (`E`), and you can keep your settings for one show or for all of them.

| Key | Preset | What it does | Card |
|:---:|---|---|---|
| `1` | **Off** | The film as it is | any |
| `2` | **Everything** | RTX upscaling to 4K, sharpening, denoising, RTX HDR, 4X the FPS | RTX 40 / 50 |
| `3` | **Anime 144** | RTX upscaling to 4K, denoising, 6X the FPS: 24 becomes 144 | RTX 40 / 50 |
| `4` | **Crisp** | RTX upscaling to 4K, light denoising | any RTX |
| `5` | **DLSS FG 4X** | RTX upscaling to 4K, DLSS Frame Generation 4X | RTX 50 |

### A library that looks like a streaming app

| | |
|---|---|
| ![Home: Call of the Night over its banner, then Continue watching and Recently added](docs/screenshots/03-home.jpg) | ![The library: every show in a list, Call of the Night beside it with its episodes](docs/screenshots/04-library.jpg) |
| **Home** remembers where you stopped | **Library** with every season and episode |
| ![The search box with a show found in the library](docs/screenshots/11-search.jpg) | ![Discover: what's trending and popular this season](docs/screenshots/06-discover.jpg) |
| **Search** everything with `Ctrl+K` | **Discover** what's new on AniList and TMDB |

- **Add a folder, and that's it.** VRV finds covers, descriptions, episode names and pictures by itself. New episodes show up a couple of seconds after they're there.
- **Rename files** in one tidy form, like `The Day I Became a Shinigami - Bleach - S01E01.mkv`. You see every change first, and **Undo** puts the old names back.
- **Move files** to another folder or drive, and your progress goes with them.
- **Manage library** shows the size of every show and deletes what you tick. Deleted is gone for good, and the space is free at once.
- **Make it yours:** your own background, and two winter looks.

| | |
|---|---|
| ![The Snowed in look: snow on the covers and falling flakes](docs/screenshots/16-snowed-in.jpg) | ![The Northern lights look: green and blue light behind the pages](docs/screenshots/17-northern-lights.jpg) |
| **Snowed in** | **Northern lights** |

### A player that stays out of the way

![Call of the Night playing with English subtitles at the bottom and Japanese at the top](docs/screenshots/01-player-dual-subs.jpg)

- **Two subtitles at once,** with all their styling. Size, delay and a box behind them, straight from the player.
- **Skip opening** and **Skip ending** (`S`), **Up next**, chapters, and a preview when you point at the seek bar.
- **Half a minute ahead:** what comes next is loaded already, so a busy hard drive doesn't stop the video.
- **Night mode** lifts quiet speech and holds explosions down.
- **Playback info** (`I`): the file, the FPS, and how hard your CPU and GPU work.
- **Open with** in File Explorer, and drag and drop.

### Downloads

- **Tied to your VPN.** Choose the network torrents may use. If the VPN drops, they pause.
- **Watch while it downloads,** or **Stream**: only what you're about to watch is fetched, and it's gone when you stop.
- **Episodes join the show you have.** Tick the ones you want.
- **Let your server do it:** one switch sends your downloads to your server instead.
- **Search plugins** are up to you: small text files that describe a site. VRV comes with none and recommends none.

Only download what you have the right to.

---

## The media server

![The same library on a PC, an iPad and a phone](docs/screenshots/13-server-devices.jpg)

It comes with VRV and is off until you turn it on (**Settings → Media server**).

- **Nothing to install on the other device.** Your library opens in its browser, and a QR code lets it in.
- **Stop on the iPad, go on at the PC.** One library, one progress.
- **RTX for every screen.** The PC can upscale and raise the FPS while it streams, never more than that screen can show.
- **Only what a device can't play is converted.** Everything else goes out as it is.
- **From VRV on another PC, too** (**Settings → Connect to a server**): the server's shows join that PC's library and play with that PC's own engine and effects.
- **On a PC of its own,** also one without a graphics card.
- **Away from home** through a private network such as [Tailscale](https://tailscale.com). Don't open a port in your router for it. **[Step-by-step guide](docs/away-from-home.md)**: Tailscale, ProtonVPN for torrents only, and your own domain name.

---

## On iPad and iPhone

![VRV on an iPad with the library open, and on an iPhone with a show's page](docs/screenshots/18-ipad-iphone.jpg)

The server's website works in Safari. There's also a real app: it signs in to your server, and the iPad's own hardware plays the video.

- **What's on your server:** your library, Discover, search, downloads and following shows. The server does the downloading.
- **A full player:** sound tracks, two subtitles at once, skipping openings and endings, the next episode by itself, and a picture while you drag the seek bar.
- **Quality:** the file as it is, or a smaller picture from the server while the connection is too slow for it.
- **VRV's own picture effects:** upscaling, denoising, debanding, sharpening, and extra FPS with iPadOS or iOS 26.
- **Both winter looks,** and your own background.
- **Without a server, too:** it plays video files that are on the device.

**[Download the app](../../releases/tag/ipad-v0.3.7)** (`.ipa`). It isn't in the App Store and the file is **unsigned**, so you need a signing app of your own to install it. It needs iPadOS or iOS 17 or later. For everything it can do, the PC with the server needs [VRV 2026.12.31.2](../../releases/tag/v2026.12.31.2) or later. If something plays badly, it can send its log to your own server. It looks here for updates; you sign and install them the same way.

It has been tried on an iPad Pro 11" (M5) and in Apple's simulator, not yet on a real iPhone or an older iPad. How well extra FPS runs on them hasn't been measured.

---

## Install

1. **Download `VRV-REBORN-MP-Setup.exe`** from [the latest release](../../releases/latest) and run it. It isn't code-signed, so Windows may ask: **More info → Run anyway**.
2. **With an RTX card:** **Settings → NVIDIA features → Set up NVIDIA features**. VRV gets the files from NVIDIA and installs them.
3. **Add a folder,** open a show, play.

Updates come through **Settings → Updates**. All keys, and help when something doesn't work, are in **[SETUP.txt](SETUP.txt)**.

## Which graphics card?

| | any card | RTX 20 | RTX 30 | RTX 40 | RTX 50 |
|---|:---:|:---:|:---:|:---:|:---:|
| Playing, VRV's own upscaling, denoising, debanding, sharpening | ✅ | ✅ | ✅ | ✅ | ✅ |
| RTX upscaling, RTX Video HDR, DLSS upscaling | | ✅ | ✅ | ✅ | ✅ |
| More FPS with NVIDIA VFG, 2X to 8X | | | | ✅ | ✅ |
| More FPS with DLSS Frame Generation | | | | 2X | 2X to 6X |

These are NVIDIA's requirements. VRV itself has only been tried on an RTX 5070. You also need Windows 10 or 11 (64-bit), and for HDR an HDR screen with HDR on in Windows.

---

## Questions

<details>
<summary><b>Which files does it play?</b></summary>
<br>

| | |
|---|---|
| **Files** | MKV, WebM, MP4, M4V, MOV |
| **Video** | H.264, HEVC (H.265) and AV1, in 8 and 10 bits; HDR10 and HLG. On an ordinary screen HDR films get the right brightness and colours |
| **Sound** | AAC, FLAC, Opus, MP3, PCM, Apple Lossless, Dolby Digital and Digital Plus, DTS, and **Dolby TrueHD** and **DTS-HD Master Audio** without loss |
| **Subtitles** | ASS and SSA with their styling and the video's own fonts, SRT, WebVTT, PGS (Blu-ray) |
| **Decoding** | on the graphics card, or on the processor when the card can't |

**Not yet:** AVI, TS, WMV and FLV files, anti-aliasing, interlaced films made whole, Dolby Atmos objects (the sound itself plays), H.264 and HEVC in 12 bits or 4:4:4.
</details>

<details>
<summary><b>What exactly can the engine do to the picture?</b></summary>
<br>

- **Upscaling:** RTX Video Super Resolution (Standard, High bitrate, Streaming; Low to Ultra), 1:1 Deblur, DLSS, or VRV's own for any graphics card. To 2K or 4K.
- **More FPS:** NVIDIA VFG 2X to 8X, or DLSS Frame Generation 2X to 6X. Nothing is made up between two equal frames or across a cut, and subtitles go on top afterwards, so they never warp. If the card can't keep up, the engine lowers the FPS by itself and goes back up when there's room.
- **RTX Video HDR:** SDR to HDR on an HDR screen.
- **Denoising, debanding, sharpening:** VRV's own, for any graphics card.
- **Timing:** a G-SYNC screen waits for the frame instead of the other way round, in a window, too. Switch it on under **Enhance → Motion**.
</details>

<details>
<summary><b>Why do I have to set up the NVIDIA features myself?</b></summary>
<br>

NVIDIA's terms don't let its files be passed on in a public download like this one. VRV gets them from NVIDIA on your PC and checks NVIDIA's signature on each. For the RTX Video SDK NVIDIA wants a free account: VRV opens the page and installs the file as soon as it's in your Downloads. The first effect you switch on can take up to a minute to get ready.
</details>

<details>
<summary><b>What has been tested, and what hasn't?</b></summary>
<br>

On one PC: Windows 11, RTX 5070, screens with 160 and 240 Hz.

| | |
|---|---|
| **Decoding** | Films and episodes in H.264, HEVC and AV1, frame by frame and sound by sound against FFmpeg: equal, on the graphics card and on the processor. DTS-HD without loss: not one of 207 million samples different |
| **Playing** | Jumps, pause, speeds, tracks, effects on and off while it plays, another window size, the next film: 37 to 52 steps in a row for each kind of film, with no frame lost |
| **Damaged files** | 7,600 damaged films: no crash, no hang |
| **In VRV** | Every kind of film above, streaming from a torrent, second subtitles, previews, resuming, 6X and DLSS |
| **Library, torrents, server** | see the [release notes](../../releases) of each version |

**Not tested:** Intel and AMD graphics cards, other NVIDIA cards, a PC that has no graphics card at all, Windows 10, a receiver for Dolby and DTS.
</details>

<details>
<summary><b>What does VRV send, and to whom?</b></summary>
<br>

VRV has no account and sends nothing about what you watch. To find covers and episode names it asks AniList, MyAnimeList (through Jikan), Kitsu and TMDB for a show by its name. When it starts, it looks on GitHub for a new version of itself, unless you turn that off in **Settings → Updates**; the iPad app does the same. Torrents and plugin searches go only through the network you chose.

The media server answers only devices you let in. If you connect VRV to a server of yours, VRV tells that server how far you watched its videos, and hands it the torrents you want it to download. It keeps no password, only a sign-in that Windows seals for your account.
</details>

<details>
<summary><b>Something doesn't work. What now?</b></summary>
<br>

Look in [SETUP.txt](SETUP.txt) first. Then [open an issue](../../issues) with your graphics card, what you did, and the log (`%APPDATA%\VRV-REBORN\logs`).
</details>

---

## Licence

**VRV (REBORN MP) © K0NL.** You're welcome to use it for anything that isn't commercial, and to read the source here. Copying it, changing it or passing it on needs my permission: [PolyForm Strict License 1.0.0](https://polyformproject.org/licenses/strict/1.0.0). It comes with no warranty.

The video engine, the media server and the iPad app are part of VRV under the same licence; their source isn't published, so VRV can't be built from here alone. Versions up to 2026.12.22.3 used Veyra's engine and stay under the GPL-3.0 they were released with.

## Credits

- **[Veyra](https://github.com/Likely7/Veyra-NRVideo)** by Likely7 was VRV's engine from the first version until December 2026, and showed what NVIDIA's tools can do for anime and films. VRV's own engine follows its example and has none of its code. If you want an open source player with these features and more, use Veyra.
- **[mpv](https://github.com/mpv-player/mpv)** set the bar for what a player should do. No mpv code is used.
- **Inside the engine:** [rav1d](https://github.com/memorysafety/rav1d) (AV1, BSD-2-Clause), [Symphonia](https://github.com/pdeljanov/Symphonia) (AAC, FLAC; MPL-2.0), [opus-pure](https://github.com/stephenberry/opus-pure) (BSD-3-Clause), [truehd](https://github.com/truehdd/truehdd) (Apache-2.0), [oxideav-dts](https://github.com/OxideAV/oxideav-dts) (MIT), filmcraft-ac3 (MIT or Apache-2.0), [HarfRust](https://github.com/harfbuzz/harfrust) (MIT).
- **Torrents:** [rqbit](https://github.com/ikatson/rqbit) by Igor Katson (Apache-2.0), with VRV's changes in [`third_party/`](third_party/).
- **Interface:** [Slint](https://slint.dev).
- **Show information:** [AniList](https://anilist.co), [MyAnimeList](https://myanimelist.net) through [Jikan](https://jikan.moe), [Kitsu](https://kitsu.io), and [TMDB](https://www.themoviedb.org). VRV uses TMDB and the TMDB APIs but is not endorsed, certified, or otherwise approved by TMDB.
- **NVIDIA:** DLSS, the RTX Video SDK and the Video Effects SDK are NVIDIA's, under NVIDIA's licences, and you download them from NVIDIA. NVIDIA, GeForce RTX and DLSS are trademarks of NVIDIA Corporation. VRV is not sponsored or endorsed by NVIDIA.
- **In the pictures:** scenes from *Call of the Night* (© Kotoyama, Shogakukan / Call of the Night Production Committee) and the covers of other shows belong to their makers and are shown only to demonstrate VRV.

All licences: [CREDITS.md](CREDITS.md).
