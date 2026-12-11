<p align="center"><img src="ui/brand/icon-256.png" width="96" alt="VRV (REBORN MP) icon"></p>

<h1 align="center">VRV (REBORN MP)</h1>

<p align="center">
A local anime and TV player for Windows that runs every episode through NVIDIA RTX upscaling,<br>
RTX Video HDR and AI frame generation, using <a href="https://github.com/Likely7/Veyra-NRVideo">Veyra</a>'s video engine.
</p>

<p align="center">
<b>Built for NVIDIA GeForce RTX.</b> NVIDIA VFG frame generation runs on RTX 40 and 50 cards, and on RTX 30 in Veyra's experimental mode;<br>
DLSS multi-frame generation (3X–6X, the "DLSS FG 4X" preset) needs an RTX 50 card.
</p>

<p align="center">
<a href="../../releases/latest"><b>Download the installer</b></a> ·
<a href="SETUP.txt">How to set it up</a> ·
<a href="#what-has-been-tested">What's been tested</a> ·
<a href="CREDITS.md">Credits</a>
</p>

![Call of the Night playing with English subtitles at the bottom and Japanese at the top, upscaled to 4K with NVIDIA VFG 5X frame generation (120 fps from 24)](docs/screenshots/01-player-dual-subs.jpg)

> **Unofficial personal project.** Not affiliated with Crunchyroll (whose old streaming service was also called VRV), NVIDIA, or the Veyra authors. VRV plays video files you already have; it doesn't stream anything.

---

## Contents
- [What it does](#what-it-does)
- [Screenshots](#screenshots)
- [What you need](#what-you-need)
- [Which features need which RTX card](#which-features-need-which-rtx-card)
- [Install](#install)
- [What has been tested](#what-has-been-tested)
- [Why NVIDIA's files aren't in the download](#why-nvidias-files-arent-in-the-download)
- [Build from source](#build-from-source)
- [Project layout](#project-layout)
- [Credits and licence](#credits-and-licence)

---

## What it does

### A library that looks like a streaming app, for your own files
- **Folders become shows.** Add a folder (`E:\Anime`, for example) and each folder of episodes becomes a show. Seasons sort in order (S01, S02…), and loose files are grouped by name. Your folders are listed in **Settings → Library**, where you add and remove them.
- **Home is what to watch next:**
  - The show you watched last fills the top, over its banner: the episode, the time left and a **Resume** (or **Play episode 3**) button.
  - **Continue watching** has the other shows you're part way through. Arrows at its ends slide it along, and **Up next** marks a show whose next episode is waiting.
  - **Recently added**: shows with episodes that came into your folders in the last 30 days ("11 new episodes · 2 days ago"). **Not started yet**: shows you haven't watched any of.
- **Library is every show:** a search box (English or Japanese title, or the folder's name), sorting (A to Z, recently watched, recently added, release year) and filters (in progress, not started, finished). VRV remembers the sort and the filter, and **Folders…** opens **Settings → Library**.
- **A show's seasons share one card.** Seasons, specials, OVAs and extras in folders of their own (`Show\Season 2`, `Show\Specials`, or `Show.S01…` and `Show.S02…` side by side) are one show: its card counts the seasons, and the **Season** menu on its page switches between them ("Season 2", "Season 2 · Openings & endings", "OVA").
- **Rename to AniList's names.** **Settings → Library → Rename…** (or **⋯ → Rename to AniList names…** on a show's page) gives your shows' folders and episode files the names AniList has for them:
  - A show's folder becomes `Title (Year)`, its season folders `Season 02`, its episodes `S02E05 - Episode title.mkv` (the folders already name the show; an episode loose in a library folder keeps it in front, `Title - S02E05 - Episode title.mkv`). Subtitle files named after an episode follow it. Nothing is moved to another folder.
  - You see every change first and tick the shows you want. A show whose match looks wrong starts unticked and says why: more episodes than AniList lists, another year in the folder's name, or episode titles that don't read like AniList's. Fix its match first (**⋯ → Fix the AniList match…** on its page).
  - An episode keeps the title its file already has when AniList has none. Specials and extras, files named for another show, files a torrent is using and names that are right already are left alone. A show numbered straight through its seasons (`Bleach - 252`) keeps those numbers.
  - Your watch progress, per-show settings and matches stay with the renamed files, and **Undo last rename** puts every name back.
- **New episodes show up by themselves.** VRV reads your folders every time it starts, and while it's open it watches them: episodes you add, download or delete appear about two seconds later. **Settings → Library** has the switch and a **Rescan now** button.
- **Your own background.** **Settings → Appearance** puts a picture of yours (JPEG, PNG or WebP) behind the pages, with a slider for how much it's dimmed so text stays readable. VRV keeps its own copy, so it stays if you move or delete the original; **Reset** brings VRV's background back.
- **Show info from AniList, MyAnimeList and Kitsu:** cover, banner, title (English and Japanese), synopsis, genres, score and year. For each episode: title, synopsis, Japanese title, air date, length, and a **Filler** or **Recap** tag where MyAnimeList marks one. Episode titles come from AniList first, then MyAnimeList, then Kitsu; when AniList's list for a season turns out to be another season's (its titles match none of MyAnimeList's and Kitsu's), VRV leaves it out. VRV only sends show names to AniList, and the show's ids to Kitsu and to Jikan (which reads MyAnimeList), and keeps the images on your PC. A wrong match is fixed from the **⋯** menu on the show's page (**Fix the AniList match…**); a show VRV couldn't match has a **Find on AniList** button.
- **Continue watching:**
  - VRV remembers where you stopped in every episode.
  - Episodes show watched progress, and you can mark them watched yourself.
  - Enhancement settings can be saved per show.

### Veyra's enhancement chain on every episode
VRV hands the video to [Veyra](https://github.com/Likely7/Veyra-NRVideo)'s engine (DirectX 12) and lays out its features in a player made for watching:
- **Upscaling:**
  - **RTX Video Super Resolution**: Standard, High bitrate and Streaming families, Low to Ultra tiers, Smart SR, and a strength setting.
  - **1:1 Deblur** (Veyra 2.2.3): RTX Video SR at the video's own size, to clear up a soft picture without enlarging it.
  - **Others:** DLSS Super Resolution, NVIDIA NIS (with its sharpening setting) and AMD FSR.
  - **Double SR:** upscale, shrink, upscale again.
  - **Output size:** 2K up to 8K.
- **Picture:**
  - video denoise (luma/chroma)
  - **AI noise reduction (DLSS NR)**: NVIDIA's neural denoiser from DLSS 5, as Veyra runs it (experimental, RTX 50 cards), after upscaling
  - **debanding** (Low/Medium/High), new in VRV
  - anti-aliasing (FXAA, SMAA with optional temporal, MLAA, DLAA)
  - **RTX Video HDR** (SDR to HDR on a Windows HDR screen)
- **Frame generation:**
  - **Methods:** NVIDIA VFG (2X–8X, quality tiers, motion detail), DLSS Frame Generation with optical flow (2X–6X), Intel XeSS FG and AMD FSR FG.
  - **Timing tools:** adaptive multiplier, frame-pacing repair, duplicate-frame removal, motion refinement, subtitle hold.
  - **Generated-frame fixes** (Veyra 2.2.3): screen-edge repair and anti-flicker.
- **Presets** for one-click looks (keys 1–5), and a **live view** of the processing chain.
- **Stats** under the picture (the bars button or `I`): the source and screen, the effects at work, and frame rate and pacing. They start hidden, so the picture gets the room.
- **Closing the Enhance panel:** its ✕ button, a click on the picture, or `Esc`. All three work in fullscreen.
- **G-SYNC / variable refresh switch**, including NVIDIA's "G-SYNC in a window" driver-profile step (with backup and restore).
- **While a video plays**, the screen and the PC stay awake and Windows doesn't slow VRV down when its window is in the background, as in Veyra. Paused or stopped, Windows decides again.
- **GPU priority** (Settings → Playback): High by default, as before. Automatic is Veyra's: High in a window, Realtime in fullscreen once the video is shown directly. Realtime drops back to High while the GPU is fully loaded or OBS is running, so the desktop and other programs keep running.

### Player features modelled on mpv
- **Fullscreen keeps the whole screen for the picture.** The controls appear over its bottom when the mouse moves and go after 5 seconds without the mouse or a key, and so does the cursor. They stay while the video is paused or the mouse is on them. ASS dialogue moves up above them while they show; signs stay where they are.
- **Mouse:** the wheel over the picture or the controls changes the volume (5% a notch), a click pauses, a double click is fullscreen.
- **Videos from File Explorer:** VRV is in **Open with** for video files. Choose **Always** there (or pick VRV in Windows' **Default apps**) and a double click plays the video in VRV. With VRV already open, the video plays in that window, which comes to the front.
- **Drag and drop:** drop a video on VRV to play it, or a subtitle file on a playing video to load it.
- **Chapters** are marked on the seek bar. **Skip opening / ending** (`S`) works from chapters, by name or by length and position.
- **Up next:** at the end of an episode, an 8-second countdown plays the next one (with read-ahead so it starts fast). `Enter` plays it now, `Esc` cancels.
- **Seek-bar previews:** hover the bar and a frame from that point appears above it.
- **Playback speed** 0.5×–2.0× with the pitch kept (`[` `]`, `Backspace` resets).
- **Screenshots** (`P`) of the processed frame, as PNG, to `Pictures\VRV Screenshots`.
- **Subtitles:**
  - Full ASS/SSA styling through libass, plus SRT, VTT and image subtitles.
  - Subtitle files next to the video, or in a `Subs` folder, load automatically.
  - **Two tracks at once:** your main track at the bottom and a second one at the top. Japanese is the default second track, and new episodes remember your choice.
  - Size straight from the player bar (**A− / A+**, or the `-` and `=` keys), so the video doesn't move while you adjust it. Subtitles stay centred at any size. Background, delay and preferred language are in the Enhance panel.
  - "Signs & Songs" tracks are skipped when VRV picks the default track.
  - **Per show:** the audio and subtitle tracks you pick are kept for the show's other episodes. They're marked **This show** in the panel; **Forget** clears them, so the next episodes get the usual picks again.
- **Audio:**
  - Output device (Windows default, or a specific device) and stereo downmix.
  - Volume up to 200%.
  - **Levelling / Night mode:** a compressor that brings dialogue up and explosions down.
  - Automatic or manual audio sync.

### Downloads (torrents)
A torrent client built in, in Rust ([rqbit](https://github.com/ikatson/rqbit)):
- **Add** a magnet link, a link to a .torrent file, an info hash, or a .torrent file. Choose the episodes you want (the subtitle files that go with them come along) and where to save them.
- **Episodes join the show you have:** a torrent with one episode of a show already in your library is saved in that show's folder (the show Discover searched for, or the show named in the file), instead of a folder of its own that would list the show twice. VRV never saves it where a file of the same name is already there. The download folder and this switch are under **Downloads → Settings**.
- **Remove** a torrent from the list once it's done: the episodes stay in your library. **Clear finished** does it for all finished torrents.
- **Watch while it downloads:** an episode plays as soon as its start and end have arrived. VRV fetches the part you're watching first, and subtitles keep coming as the file downloads. Finished episodes appear in your library like any other file.
- **VPN only:** choose the network torrents may use, e.g. your Proton VPN adapter. Every connection (peers, trackers, DHT, searches) is then held to it. If the VPN disconnects, torrents pause, and they carry on when it's back. Windows support for this is a patch to rqbit ([`third_party/`](third_party/)).
- **Proton port forwarding:** on Proton's P2P servers VRV asks for a forwarded port (NAT-PMP), so other peers can connect to you.
- Speed limits, and sharing finished torrents while VRV is open (on by default, can be turned off).
- **Search plugins:** VRV searches a site only through a plugin you add. **VRV comes with no search plugins.**
  - **A site description** (`.toml`) has no code. It says where the site's search is and which field or table cell is each result's name, link, size, seeders and date; VRV reads the site's answer itself, JSON or a web page. The format, with an example of each, is at the top of [`crates/search/src/site.rs`](crates/search/src/site.rs).
  - **A Lua script** (`.lua`) is for a site that needs more: a qBittorrent-style search engine ported to Lua. VRV runs it sandboxed, with no file or program access. Its format is at the top of [`crates/search/src/lib.rs`](crates/search/src/lib.rs).
  - Either kind gets web pages only through VRV, over the torrents' network. Put your files in `%APPDATA%\VRV-REBORN\plugins` (a button under **Downloads → Search** opens that folder). VRV lists a plugin as soon as its file is there, and says why when it can't use one.
  - **Unofficial plugins:** site descriptions for a couple of sites are in [`unofficial-search-plugins-for-rqbit/`](unofficial-search-plugins-for-rqbit/). They are not part of VRV or its installer: you add the ones you want yourself.

Only download what you have the right to. VRV doesn't come with, recommend or search any site by itself.

### Discover new shows
- **Discover tab:** what's trending, popular this season, coming next season, all-time popular and top rated on [AniList](https://anilist.co), and a search.
- **Filters**, with or without a search: genres (a show has every genre you tick), year, season, format (TV, movie, OVA…), status (airing, finished…) and the order (best match, most popular, trending, highest rated, newest, title). Results come 30 at a time, with **Load more** for the next.
- **A show's page** has its banner, description and genres, and every episode with its title and thumbnail where AniList has them. Shows you already have are marked "In your library".
- **Find an episode:** **Find** on an episode (or **Find torrents** for the whole show) searches it with your search plugins, over the torrents' network. Results are ranked: the right episode and season first (releases of another episode or season are faded), then 1080p, then seeders, with the **Best match** marked. The show's other names (English, romaji, a sequel's "S2") are one click away.
- **Play** streams the episode with the built-in torrent client; from a batch torrent VRV takes only that episode's file. **Download** adds it to Downloads with that episode ticked.

AniList gets the list queries and what you search for, nothing about your files or what you watch. VRV comes with no search plugins.

### NVIDIA setup inside the app
NVIDIA's runtime files aren't in the download ([why](#why-nvidias-files-arent-in-the-download)). **Settings → NVIDIA features → Set up NVIDIA features** fetches them:
- **DLSS** and **Video Effects** download straight from NVIDIA.
- **RTX Video SDK:** NVIDIA asks for a free NVIDIA Developer sign-in, so VRV opens that page in your browser. It then installs the zip from your Downloads folder as soon as it arrives.
- **Checked before use:** every file must carry NVIDIA's signature and match the exact version VRV was tested with.
- **DLSS NR** (optional, RTX 50): NVIDIA doesn't offer it for download, so VRV doesn't fetch it. **Copy from Veyra** takes NVIDIA's signed `nvngx_dlssnr.dll` 310.8.0.0 from a Veyra install on your PC (**Add file…** for a copy elsewhere), with the same signature and hash checks. Community-modified builds are refused.

---

## Screenshots

| | |
|---|---|
| ![Home page with the last-watched show over its banner, Continue watching and Recently added](docs/screenshots/03-home.jpg) | ![Library page with a search box, sorting, filters and every show](docs/screenshots/04-library.jpg) |
| **Home**: your last show, continue watching, recently added | **Library**: every show, with search, sorting and filters |
| ![Show page for Call of the Night with banner, cover, synopsis and episode list](docs/screenshots/05-show-page.jpg) | ![The Enhance drawer, Picture tab, during playback](docs/screenshots/02-enhance-drawer.jpg) |
| **Show page**: info from AniList, episodes | **Enhance → Picture**: upscaling, double SR, denoise… |
| ![Discover page with AniList's trending now and popular this season rows](docs/screenshots/06-discover.jpg) | ![Discover's genre picker open over Action and Fantasy TV shows sorted by rating](docs/screenshots/09-discover-filters.jpg) |
| **Discover**: what's trending and new on AniList | **Discover filters**: genres, year, season, format, status, sort |
| ![Discover page for Frieren with its banner, synopsis and episodes, each with a Find button](docs/screenshots/10-discover-show.jpg) | ![Settings page with every engine feature green and all NVIDIA components installed, DLSS NR included](docs/screenshots/08-settings.jpg) |
| **A show on Discover**: every episode, with Find | **Settings**: everything detected after the NVIDIA setup |

**Seek-bar preview:** hover the bar and see the frame at that point.

![The seek bar with a preview frame shown above it](docs/screenshots/07-seek-preview.jpg)

---

## What you need

- **Windows 10 or 11, 64-bit** (tested on Windows 11).
- **An NVIDIA GeForce RTX graphics card** and a current driver. VRV is built and tested on an **RTX 5070**.
- **Windows HDR** turned on, if you want RTX Video HDR.
- About **1 GB** free: the app is about 55 MB. NVIDIA's components take about 410 MB once installed (about 590 MB downloaded once).

## Which features need which RTX card

| Feature | RTX 20 | RTX 30 | RTX 40 | RTX 50 |
|---|:---:|:---:|:---:|:---:|
| RTX Video Super Resolution (all families), Smart SR | ✅ | ✅ | ✅ | ✅ |
| RTX Video HDR | ✅ | ✅ | ✅ | ✅ |
| DLSS Super Resolution, DLAA | ✅ | ✅ | ✅ | ✅ |
| **NVIDIA VFG** frame generation (2X–8X) | — | Experimental | ✅ | ✅ |
| **DLSS Frame Generation** | — | — | 2X | **2X–6X** |
| VRV's own effects (NIS, FSR, denoise, debanding, FXAA/SMAA/MLAA, levelling, subtitles…) | ✅ | ✅ | ✅ | ✅ |

Sources:
- RTX Video SDK: "GeForce RTX 20 series or newer" ([NVIDIA](https://developer.nvidia.com/rtx-video-sdk/getting-started)).
- NVIDIA Video Effects: GPUs with Tensor Cores, Turing and later (NVIDIA's `nvidia-vfx` package).
- NVIDIA VFG: Veyra runs it as NVIDIA ships it on Ada and Blackwell (RTX 40/50) GPUs. On RTX 30 it runs it in an experimental mode of its own: in VRV's memory only (the file on disk is not changed), NVIDIA's VFG library is told the card is an RTX 40 and is given copies of its GPU programs relabelled for RTX 30. This works only with the exact VFG file VRV's NVIDIA setup installs, and Veyra suggests trying 2X at High or Medium first. RTX 20 cards can't run it.
- DLSS multi-frame generation (3X and up): RTX 50 only (NVIDIA). On other cards Veyra caps the multiplier at what the driver reports, and VRV tells you so.

On cards other than the RTX 5070 these are NVIDIA's and Veyra's requirements, not something tested here (see [below](#what-has-been-tested)).

### The presets

| Key | Preset | What it does | Card |
|:---:|---|---|---|
| 1 | **Off** | The original picture | Any |
| 2 | **Veyra parity** | RTX Video SR (High bitrate, Ultra) to 4K, down to 1440p and NIS back to 4K, denoise, RTX Video HDR, **NVIDIA VFG 4X** | RTX 40 / 50 (RTX 30: experimental) |
| 3 | **Anime 144** | RTX Video SR (High bitrate, Ultra) to 4K, **NVIDIA VFG 6X** (24 fps → 144 fps) | RTX 40 / 50 (RTX 30: experimental) |
| 4 | **Crisp** | RTX Video SR (High bitrate, Ultra) to 4K, light denoise, no frame generation | Any RTX |
| 5 | **DLSS FG 4X** | RTX Video SR (Standard, needs the RTX Video SDK), **DLSS Frame Generation 4X** with optical flow | **RTX 50 only** |

Anything can be changed in the **Enhance** panel (`E`). A preset is a starting point.

---

## Install

1. Download **`VRV-REBORN-MP-Setup.exe`** from [Releases](../../releases/latest) and run it. It installs for your account only (no admin rights). The installer isn't code-signed, so SmartScreen may ask: **More info → Run anyway**.
2. Open **Settings → NVIDIA features → Set up NVIDIA features**:
   - **DLSS** (110 MB) and **NVIDIA Video Effects** (416 MB) download straight from NVIDIA.
   - **RTX Video SDK** (61 MB): your browser opens **<https://developer.nvidia.com/rtx-video-sdk/getting-started>**. NVIDIA asks you to **sign in or create a free NVIDIA Developer account** before the download starts. Press **Download**, and VRV installs the zip from your Downloads folder by itself. If you saved it elsewhere, use **Add SDK zip…**.
3. Click **Restart VRV now**. The cards under **Video engine** turn green.
4. **Add a folder** (on the Home page) → pick your anime folder → open a show → Play.

The RTX Video SDK is optional: without it you still get DLSS, NVIDIA VFG and RTX Video SR High bitrate/Streaming. It adds RTX Video HDR, the Standard SR tiers and Smart SR.

**Updates:** **Settings → Updates** checks this repository's releases (also when VRV starts, unless you turn that off; it only tells you). **Update to …** downloads the installer, checks it against the SHA-256 GitHub lists for it, installs it over your copy and starts VRV again: your library, settings and NVIDIA components stay. A copy from before this button existed updates by running the new installer once.

The full step-by-step guide, keyboard shortcuts and troubleshooting are in **[SETUP.txt](SETUP.txt)**, which is also installed next to the app.

---

## What has been tested

**Test PC:**
- NVIDIA GeForce **RTX 5070** (12 GB)
- Windows 11 Pro
- a 2560×1440 160 Hz HDR monitor and two 1920×1080 240 Hz monitors

Results come from the engine's own logs, measurements in test runs, and use by hand.

| Area | Result | How it was checked |
|---|---|---|
| **NVIDIA VFG frame generation** | ✅ Works at 2X, 3X, 4X, 5X, 6X and 8X | Engine logs from real use. At 3840×2160, 5X from 23.976 fps: 120 fps out, 1% low about 103–107 |
| VFG quality at 4K | ✅ Medium: 2X–5X without overload · ⚠️ High overloads at 4X (falls back to 2X) | Measured on 24 fps anime; the presets use Medium |
| **DLSS Frame Generation** | ✅ Works at 4X | Checked by hand (the DLSS FG 4X preset) |
| RTX Video SR High bitrate → NIS (double SR) to 4K | ✅ Works | Log: `firstRuntime=video-effects secondRuntime=nis` |
| RTX Video HDR | ✅ Works with Windows HDR on | Checked by hand after the NGX setup fix |
| Anti-aliasing | ✅ Works | Log: `[anti-alias] SMAA high` |
| **Debanding** | ✅ Works | Same paused frame (dark gradient) with it off and on: average change 0.5/255, brightness unchanged, flat banding steps 34% → 20% |
| **Levelling / Night mode** | ✅ Runs; not yet judged by ear | Tested offline: Night lifts quiet speech about 13 dB and lowers loud scenes about 7 dB, leaves hiss alone, never passes full scale. In the app: no audio underruns |
| Chapters, Skip opening, Up next | ✅ Works | Skip plus the 8 s countdown auto-played the next episode |
| Playback speed | ✅ Works, pitch kept | Engine log `playbackSpeed=1.501` |
| Screenshots | ✅ Works | PNG saved |
| Subtitle files auto-load | ✅ Works | The right episode's `.srt` loaded and the next episode's was left out |
| **Two subtitle tracks** | ✅ Works | Call of the Night S2: English (libass) at the bottom, Japanese at the top |
| Default subtitle pick | ✅ Skips "Signs & Songs" | Picks "Full Subtitles"/"Dialogue" tracks, which most releases list second |
| **Seek-bar previews** | ✅ Works | Checked by hand. First picture in about 60 ms; the preview decoder (about 80 MB) closes 15 s after the last hover |
| **In-app NVIDIA setup** | ✅ Works | Twice, end to end, on the public build with no NVIDIA files: DLSS downloaded from NVIDIA's GitHub, Video Effects and the SDK zip installed, then after **Restart** VFG 5X and RTX Video SR ran |
| **Library: new episodes while open** | ✅ Works | A test copy of VRV: two episodes written into its library folder (one of them a new show) appeared within 5 s with no click. **Rescan now**, the switch and its saved setting checked by hand. Tests: a new file is seen, writing to an existing file isn't, a deleted folder ends its watch, a folder that comes back is picked up by Rescan now. The scan at start takes about 33 ms for 62 shows / 1,298 episodes |
| Audio output devices | ✅ Works | All outputs listed, Windows default selected |
| Installer | ✅ Works | Per-user install, no admin rights |
| App memory | ✅ About 160–185 MB idle | One process (the interface is native, not a web view) |
| G-SYNC switch | ✅ Works | The NVIDIA driver confirmed VRR mode on a 240 Hz G-SYNC Compatible monitor while a video played in a window (engine log `level=4 … displayInVrrMode=true`, 239.76 Hz). When G-SYNC can't start, VRV says why: the driver has it off for that screen (and VRV names the screen it is on), or the screen offers no VRR in its current mode (seen with a custom EDID that had no VRR range) |
| **Torrents: play while downloading** | ✅ On the test PC only | A local seeder on the loopback adapter, no internet: a 158 MB episode played while about a third of it had arrived, and its subtitles kept coming to the end (scan done at 116 s). Engine tests: download, reading any part of a file early, saving to a chosen folder, removing while keeping finished files |
| **Torrents held to one network (VPN)** | ✅ On the test PC only | Tests: held to the loopback adapter, connections and datagrams to outside addresses are refused at once; held to an adapter, every socket uses its address (the ProtonVPN adapter: 10.2.0.2) |
| **Search plugins** | ✅ Both kinds | Site descriptions: tests read a JSON answer and a results page (paging, categories, links made whole, magnets made from info hashes), and a mistake in a description is reported with its line. Two of the test PC's own descriptions (one site that answers in JSON, one with a results page) each ran a real search over the ProtonVPN adapter: 50 and 150 results. A plugin fixed while VRV was open was listed again by itself. A result's page link that isn't a web address (a file, a program, a network share) is dropped. Scripts: no file, program or module access; runaway scripts stopped |
| **Updates** | ✅ Works | A test copy that called itself 2026.11.29.4 found 2026.11.30 on GitHub, downloaded its installer (SHA-256 matched GitHub's), started a stand-in installer silently and closed itself; the installer waited for it to close, then ran its start step. The installer's wait and start hooks were also tested on their own |
| **AI noise reduction (DLSS NR)** | ✅ Works on RTX 50 | NVIDIA's signed 310.8.0.0 copied from a Veyra install through VRV's checks; the engine loaded it from `nr-original` and created DLSS NR (NGX feature 18). At 1080p it took about 8–17 ms a frame (p95) on the RTX 5070. With RTX Video SR to 4K and VFG 4X the total was 43.6 ms against 41.7 ms for 24 fps, measured while another video played on the same GPU: use it with SR, or with frame generation below 4X |
| **Veyra 2.2.3 additions** | ✅ On a 1080p episode | With **1:1 Deblur** (Medium), **VFG 2X** with **720p motion detail**, **screen-edge repair** and **anti-flicker** all on, the engine log showed each one running: Deblur on NVIDIA's VSR 1.8.3 at 1920×1080 in and out, VFG working out motion at 720p, the edge repair on every generated frame (about 0.05 ms each). 48 fps out, no warnings |
| **GPU priority, keep-awake** | ✅ High (the default) | High was in effect while a video played (engine log `requested=4 … actual=4`). With Realtime chosen while OBS ran, VRV asked for High and Settings said why. VRV's own log showed the screen and PC kept awake while the video played and let go on pause |
| **Discover** | ✅ Works | Live from AniList: the five rows in one request (20 shows each), search, and a show's page with its 28 episode titles and thumbnails |
| **Find: search, rank, play** | ✅ On the test PC | A real search with a user's plugin over the ProtonVPN adapter: 48 results for one episode. A sequel's releases with more seeders came first, so the ranking now reads seasons (a test is built from that search). Play on a three-episode batch from a local seeder downloaded only episode 2 and streamed it |
| **Rename to AniList names** | ✅ On a copy of a library's names | A copy of the test PC's library as empty files with the real folder and file names (21 shows, 1,084 files). The 15 shows without a warning: 561 renames, each checked on disk, and a second look offered nothing more for them. The 6 with a wrong or missing match came unticked and were left alone. Watch progress, show settings and matches followed the files. **Undo** put all 561 names back: the folder tree was identical to before. Also checked: **Rename…** on one show; an episode a torrent (from a seeder on this PC) had saved into a show's folder kept its name, as did the folders it is in; and the state VRV is left in when it's closed during a rename, set up by hand (at the next start its records moved to the new names) |
| **Videos from File Explorer, drag and drop** | ✅ On a test copy | Started with a video named on the command line, from the video's folder as Explorer does: it played 1.2–2.3 s after starting. A second start with another video handed it over in 0.14 s and ended without a window; the open VRV played it and came to the front. A start while the open VRV was closing waited for it to end, then played. A VRV with another data folder ran alongside. Drops onto the picture, sent the way Windows sends them: a subtitle file loaded and was picked, a video with a subtitle played with it, a text file got a message. Tests cover the handoff, the closing case and the installer's list of video types |
| **Home and Library pages** | ✅ On a test copy | A copy of the test PC's library as 1-byte stand-ins with the real names and dates (1,030 files, 25 shows) and its watch progress. Home: the last show on top with **Resume** and the time left, Continue watching moved by its arrows, **Up next** on a show's next episode, Recently added from the files' dates (Overgeared: 11 new episodes, 2 days ago), Not started yet. Library: the search finds shows by English or romaji title (5 of 25 for "tok"), **In progress** kept 13 of 25, and the sort and filter picked are saved. **Folders…** opens Settings at Library. Stats are hidden at start and **I** shows them. Tests: when an episode came in, "how long ago" in words, the new settings saved and read back |
| Proton port forwarding (NAT-PMP) | ⚠️ Protocol only | Tested against a stand-in gateway on the test PC |

### Not tested yet
- **Any GPU other than the RTX 5070** (RTX 20 / 30 / 40, laptops). The card table above is NVIDIA's and Veyra's requirements.
- **VRV in Explorer's Open with** after installing: the installer's entries were checked by compiling it, not by installing it. Dragging from Explorer onto VRV's controls or library pages: Windows' drop target is in place there, but only drops onto the picture were tested.
- DLSS Frame Generation at 2X, 3X, 5X and 6X (4X was checked), DLSS Super Resolution, DLAA, and the Standard RTX Video SR tiers.
- Intel XeSS and AMD FSR frame generation.
- HDR10 / Dolby Vision source files with debanding on.
- Night mode by ear, and Windows 10.
- Installing "for all users" (into Program Files). The in-app NVIDIA setup needs to write next to the app, so it asks you to reinstall per user.
- Torrents with real peers through Proton VPN (a plugin search through it works), and Proton's real port forwarding.
- **Rename to AniList names** on real video files: it has run on a copy of a library's folder and file names (empty files), not on a library itself.
- **From Veyra 2.2.3:** the RTX Video SR strength and NIS sharpening sliders and the High model's motion detail on a video (their settings are checked by tests against the engine), and the **Automatic** and **Realtime** GPU priority choices while a video plays (OBS was running, so VRV kept them at High, as it should).

Found a problem? Please open an issue with your GPU, what you did, and `%APPDATA%\VRV-REBORN\logs\engine.log`.

---

## Why NVIDIA's files aren't in the download

NVIDIA's licences let apps include their runtime files (that's how games ship DLSS), but with conditions, and two of them clash with a public GPL-3.0 project like this one:
- The **NVIDIA RTX SDKs License** (DLSS and the RTX Video SDK) forbids using the SDK in any way that makes it subject to an open-source licence. VRV is GPL-3.0 because Veyra is.
- The **NVIDIA AI product terms** (Video Effects / `nvidia-vfx`) also restrict distributing it through public software repositories.

So the public download carries none of NVIDIA's files, and the app fetches them from NVIDIA on your PC instead:
- DLSS comes from [NVIDIA's own GitHub](https://github.com/NVIDIA/DLSS).
- Video Effects comes from NVIDIA's package server.
- The RTX Video SDK comes from [developer.nvidia.com](https://developer.nvidia.com/rtx-video-sdk/getting-started), where NVIDIA asks for a free sign-in.
- DLSS NR isn't published by NVIDIA for download: VRV only copies NVIDIA's signed file from your own PC.

The files and their licence texts end up in `runtime_local\` next to the app, and uninstalling removes them.

---

## Build from source

You only need this to change the app; the installer above is the normal way to get it.

**Requirements:**
- Windows 10/11 x64
- [Visual Studio 2022 or newer](https://visualstudio.microsoft.com/) with *Desktop development with C++* (MSVC, Windows SDK, CMake and Ninja)
- [Git](https://git-scm.com/) and [PowerShell 7](https://github.com/PowerShell/PowerShell)
- [Rust](https://rustup.rs/) stable (2024 edition)
- [Inno Setup 6](https://jrsoftware.org/isinfo.php), for the installer
- About 20 GB free (vcpkg builds FFmpeg)

Everything native lives in `C:\anime-build` (outside OneDrive and paths with spaces; `--root` changes it). The `cargo xtask` commands drive git, vcpkg, CMake and MSVC for you.

```powershell
# 1. This repo
git clone https://github.com/K0NL/VRV-REBORN-MP
cd VRV-REBORN-MP

# 2. Veyra 2.2.5, with VRV's patch (see veyra-patch/README.md)
git clone https://github.com/Likely7/Veyra-NRVideo C:\anime-build\veyra
git -C C:\anime-build\veyra checkout v2.2.5
git -C C:\anime-build\veyra apply veyra-patch\vrv-veyra.patch

# 3. The SDK headers Veyra's CMake expects (pinned commits; Veyra's own CI script)
pwsh C:\anime-build\veyra\scripts\ci\fetch-sdks.ps1 -VeyraRoot C:\anime-build\veyra -WorkRoot C:\anime-build\sdk-src -ManifestOut C:\anime-build\sdk-manifest.json

# 4. FFmpeg, dav1d and libass (vcpkg) and libdovi, built like Veyra's CI
cargo xtask deps

# 5. Veyra's engine, VRV's C bridge (veyra_capi) and the shaders
cargo xtask engine --targets veyra_engine,veyra_capi --shaders

# 6. Optional, for running from target\: NVIDIA's runtimes into C:\anime-build\runtime_local
#    (downloads DLSS and nvidia-vfx; takes the RTX Video SDK zip from your Downloads)
cargo xtask runtimes

# 7. The app, and the tests
cargo build -p vrv --release
cargo test -p vrv -p nvsetup --release

# 8. The public installer (no NVIDIA files) -> C:\anime-build\dist\public\VRV-REBORN-MP-Setup.exe
cargo xtask package --public --installer
```

`cargo xtask` lists every task. `icon` renders the app icon; `testplayer` runs a bare engine test player.

---

## Project layout

```
crates/
  vrv/        The app: Rust + Slint (ui/*.slint). Library, metadata, Discover and Find
              (src/discover.rs), library folder watching (src/watch.rs), seasons on
              one card (src/series.rs), renaming to AniList's names (src/rename.rs),
              updates (src/update.rs), player, drawer,
              seek previews (src/preview.rs), NVIDIA setup page (src/nvidia.rs)
  player/     Safe Rust wrapper over the engine bridge (settings, tracks, chapters, thumbnails)
  veyra-sys/  Raw FFI to veyra_capi.dll; build.rs stages the engine DLLs
  nvsetup/    NVIDIA components: download, Authenticode + SHA-256 checks, install
  torrent/    Torrents: rqbit in the app, the local stream VRV plays from, network
              interfaces, NAT-PMP port forwarding, a web client held to the VPN
  search/     Search plugins: site descriptions (.toml) read in Rust (src/site.rs),
              and Lua 5.4 scripts (mlua), sandboxed
  xtask/      Build tasks in Rust: deps, engine, runtimes, icon, package, testplayer
  testplayer/ Minimal player window for engine tests
engine/capi/  The C bridge (veyra_capi.dll) compiled into Veyra's CMake build
veyra-patch/  VRV's changes to Veyra (GPL-3.0), against Veyra 2.2.5 (4be50a12)
third_party/  rqbit crates with VRV's Windows network-interface patch (Apache-2.0)
packaging/    Inno Setup script
ui/brand/     Icon and logo
docs/         Screenshots
unofficial-search-plugins-for-rqbit/
              Search plugins for a couple of sites (site descriptions). Not part of
              VRV or its installer
```

---

## Credits and licence

- **[Veyra](https://github.com/Likely7/Veyra-NRVideo)** by Likely7 is the video engine behind everything you see. It is built from source with a small patch ([`veyra-patch/`](veyra-patch/)).
- **[mpv](https://github.com/mpv-player/mpv)** inspired the player features: chapters and skip, speed, screenshots, subtitle auto-loading, a second subtitle track, debanding, levelling and seek previews. They were written from scratch; no mpv code is used.
- **[rqbit](https://github.com/ikatson/rqbit)** by Igor Katson is the torrent engine (Apache-2.0), with VRV's patch in [`third_party/`](third_party/).
- **Search plugins:** scripts run on [Lua](https://www.lua.org) 5.4 through [mlua](https://github.com/mlua-rs/mlua) (both MIT). Site descriptions are read with [toml](https://github.com/toml-rs/toml) and [serde_json](https://github.com/serde-rs/json) (MIT or Apache-2.0), and web pages with [scraper](https://github.com/rust-scraper/scraper) (ISC).
- **Show information:** [AniList](https://anilist.co), [MyAnimeList](https://myanimelist.net) through [Jikan](https://jikan.moe), and [Kitsu](https://kitsu.io).
- **Interface:** [Slint](https://slint.dev).
- **Libraries:** FFmpeg, libass and the others listed in [CREDITS.md](CREDITS.md), with their licences.
- **NVIDIA:** VRV uses NVIDIA DLSS, the NVIDIA RTX Video SDK and the NVIDIA Video Effects SDK, which you download from NVIDIA under NVIDIA's licences. NVIDIA, GeForce RTX and DLSS are trademarks of NVIDIA Corporation. VRV is not sponsored or endorsed by NVIDIA.

VRV (REBORN MP) is free software under the **[GNU GPL v3](LICENSE)**, the same licence as Veyra. It comes with no warranty.
