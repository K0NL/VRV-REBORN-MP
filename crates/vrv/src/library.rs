//! Local library: folders you add, scanned into shows/episodes, plus watch
//! progress and per-show enhancement presets. Stored as JSON in
//! %APPDATA%\VRV-REBORN\library.json. Nothing leaves this machine.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// What VRV calls a video: the library, files from Explorer or dropped on VRV.
/// Some of these it only shows and doesn't play yet: see `PLAYS`.
pub const VIDEO_EXT: &[&str] = &["mkv", "mp4", "m4v", "avi", "mov", "webm", "ts", "m2ts", "wmv", "flv"];
/// What VRV plays: Open file, and the types the installer registers VRV for
/// (packaging/vrv.iss VideoTypes, kept the same by a test in shell.rs).
pub const PLAYS: &[&str] = &["mkv", "mp4", "m4v", "mov", "webm"];
const POSTER_NAMES: &[&str] = &["poster.jpg", "poster.png", "folder.jpg", "folder.png", "cover.jpg", "cover.png"];

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Progress {
    pub pos: f64,
    pub dur: f64,
    pub updated: u64,
    pub watched: bool,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Store {
    pub folders: Vec<String>,
    #[serde(default)]
    pub progress: BTreeMap<String, Progress>,
    /// Per-show enhancement settings (key = show folder).
    #[serde(default)]
    pub show_settings: BTreeMap<String, player::Settings>,
    /// The audio and subtitle track picked last in each show (key = the
    /// show's folder): its other episodes open with them.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub show_tracks: BTreeMap<String, ShowTracks>,
    /// Last settings used anywhere: the default for shows without their own.
    #[serde(default)]
    pub global_settings: Option<player::Settings>,
    /// Subtitle look and default language, shared by every file.
    #[serde(default)]
    pub subtitles: SubtitlePrefs,
    /// Volume, mute and the window's size/position.
    #[serde(default)]
    pub ui: UiPrefs,
    /// G-SYNC switch and audio output device, shared by every file.
    #[serde(default)]
    pub playback: PlaybackPrefs,
    /// Downloads page: folder, network interface, speed limits, seeding.
    #[serde(default)]
    pub torrents: TorrentPrefs,
    /// Watching the library folders while VRV is open.
    #[serde(default)]
    pub library: LibraryPrefs,
    /// Settings > Updates.
    #[serde(default)]
    pub updates: UpdatePrefs,
    /// Discover's films and TV (TMDB).
    #[serde(default)]
    pub discover: DiscoverPrefs,
    /// Settings > Media server.
    #[serde(default)]
    pub server: ServerPrefs,
    /// The folders of the server VRV is connected to (far.rs), and whether
    /// each is for films and TV.
    #[serde(skip)]
    pub far: Vec<(String, bool)>,
    #[serde(skip)]
    path: PathBuf,
}

fn yes() -> bool {
    true
}

/// A show's remembered track picks (Store::show_tracks).
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShowTracks {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<TrackChoice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<TrackChoice>,
}

/// A track as the viewer picked it, described so the same track can be
/// found in another episode's file (where its index can differ).
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackChoice {
    /// Subtitles off.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub off: bool,
    /// Language as the track lists name it ("English"); empty for none.
    #[serde(default)]
    pub language: String,
    /// The track's title in the file (for a subtitle file: its file name).
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub codec: String,
    /// Which of the file's tracks in that language it was (0 = the first).
    #[serde(default)]
    pub nth: u32,
    /// Inside the video file (false: a subtitle file beside it).
    #[serde(default = "yes")]
    pub embedded: bool,
}

impl Default for PlaybackPrefs {
    fn default() -> Self {
        Self { variable_refresh: false, audio_device: String::new(), audio_device_name: String::new(), stereo_downmix: false, audio_leveling: 0, autoplay_next: true, auto_subs: true, gpu_priority: GpuPref::High }
    }
}

/// Settings > Playback > GPU priority: this process's Windows GPU
/// scheduling class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GpuPref {
    /// High in a window, Realtime in full screen.
    Auto,
    Normal,
    /// What VRV has always run at.
    #[default]
    High,
    Realtime,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaybackPrefs {
    /// Play the next episode after the "Up next" countdown.
    #[serde(default = "yes")]
    pub autoplay_next: bool,
    /// Load subtitle files found next to the video (same name / episode).
    #[serde(default = "yes")]
    pub auto_subs: bool,
    /// Use G-SYNC / VRR on whichever screen the video is on, when it can.
    #[serde(default)]
    pub variable_refresh: bool,
    /// Audio output endpoint id; empty = follow the Windows default.
    #[serde(default)]
    pub audio_device: String,
    /// Display name of that device, for when it is unplugged.
    #[serde(default)]
    pub audio_device_name: String,
    #[serde(default)]
    pub stereo_downmix: bool,
    /// Loudness levelling before the volume: 0 off, 1 level, 2 night.
    #[serde(default)]
    pub audio_leveling: u32,
    #[serde(default)]
    pub gpu_priority: GpuPref,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdatePrefs {
    /// Ask GitHub for a newer release when VRV starts (it only tells you;
    /// installing is your click).
    #[serde(default = "yes")]
    pub check_at_start: bool,
}

impl Default for UpdatePrefs {
    fn default() -> Self {
        Self { check_at_start: true }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryPrefs {
    /// Notice episodes added or removed while VRV is open (the folders are
    /// always read again when VRV starts).
    #[serde(default = "yes")]
    pub watch: bool,
    /// The library folders of films and TV: their shows' info comes from
    /// TMDB. The others are anime folders (AniList, MyAnimeList, Kitsu).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub films_tv: Vec<String>,
}

impl Default for LibraryPrefs {
    fn default() -> Self {
        Self { watch: true, films_tv: Vec::new() }
    }
}

impl LibraryPrefs {
    /// `folder` is a Films and TV library folder.
    pub fn is_films_tv(&self, folder: &str) -> bool {
        self.films_tv.iter().any(|f| same_path(f, folder))
    }

    pub fn set_films_tv(&mut self, folder: &str, on: bool) {
        self.films_tv.retain(|f| !same_path(f, folder));
        if on {
            self.films_tv.push(folder.to_string());
        }
    }
}

/// Two paths name the same folder (Windows: case and slashes aside).
pub fn same_path(a: &str, b: &str) -> bool {
    let n = |p: &str| p.replace('/', "\\").trim_end_matches('\\').to_lowercase();
    n(a) == n(b)
}

/// The library folder a show's folder is in (the longest that holds it):
/// a show belongs to the folder it was found under.
pub fn root_of<'a>(roots: &'a [String], key: &str) -> Option<&'a str> {
    let k = key.replace('/', "\\").to_lowercase();
    roots
        .iter()
        .filter(|r| {
            let r = r.replace('/', "\\").trim_end_matches('\\').to_lowercase();
            k == r || k.strip_prefix(&r).is_some_and(|rest| rest.starts_with('\\'))
        })
        .max_by_key(|r| r.len())
        .map(String::as_str)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TorrentPrefs {
    /// Where torrents download; "" = Videos\VRV Downloads.
    #[serde(default)]
    pub folder: String,
    /// The network interface all torrent traffic is held to, by the name
    /// Windows shows (e.g. "ProtonVPN"). "" = not chosen yet, "*" = any.
    #[serde(default)]
    pub interface: String,
    /// The connected server downloads what's added, not this PC (there.rs).
    #[serde(default)]
    pub there: bool,
    /// KiB/s; 0 = no limit.
    #[serde(default)]
    pub upload_limit_kib: u32,
    #[serde(default)]
    pub download_limit_kib: u32,
    /// Keep uploading finished torrents while VRV is open.
    #[serde(default = "yes")]
    pub seed: bool,
    /// Ask a Proton VPN gateway to forward a port (NAT-PMP), so peers can
    /// connect in.
    #[serde(default = "yes")]
    pub port_forward: bool,
    /// A torrent with one episode of a show in your library goes in that
    /// show's folder (see torrents::show_folder_for).
    #[serde(default = "yes")]
    pub show_folders: bool,
    /// Folders outside the download folder that torrents save into (a show's
    /// folder, one chosen for a torrent), as the running torrents last had
    /// them: while torrents start, an episode there waits for them too.
    #[serde(default)]
    pub saved_in: Vec<String>,
    /// Stream mode: the most its hidden cache may hold, in MiB (it drops
    /// what you've watched to stay under it).
    #[serde(default = "stream_cache_mb")]
    pub stream_cache_mb: u32,
    /// The search plugin chosen last, by its file name: Search and Find
    /// start with it, not with whichever file comes first in the folder.
    #[serde(default)]
    pub search_plugin: String,
    /// The plugin chosen last in Find for a film or a show (from TMDB), by
    /// its file name: those find best by IMDb id, anime by name.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub film_plugin: String,
}

fn stream_cache_mb() -> u32 {
    4096
}

impl Default for TorrentPrefs {
    fn default() -> Self {
        Self {
            folder: String::new(),
            interface: String::new(),
            there: false,
            upload_limit_kib: 0,
            download_limit_kib: 0,
            seed: true,
            port_forward: true,
            show_folders: true,
            saved_in: Vec::new(),
            stream_cache_mb: stream_cache_mb(),
            search_plugin: String::new(),
            film_plugin: String::new(),
        }
    }
}

/// Settings > Media server (server.rs).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerPrefs {
    #[serde(default)]
    pub on: bool,
    /// It goes on when VRV closes.
    #[serde(default = "yes")]
    pub keep: bool,
}

impl Default for ServerPrefs {
    fn default() -> Self {
        Self { on: false, keep: true }
    }
}

/// Discover: your own TMDB key (Settings > Show info), used before the one
/// VRV's installer carries.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DiscoverPrefs {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tmdb_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubtitlePrefs {
    /// Picked by default when a file has it ("en", "ja", ...).
    pub language: String,
    /// Size multiplier, 1.0 = the engine's usual size.
    pub scale: f64,
    pub background: bool,
    /// Extra space below subtitles, logical px.
    pub bottom_margin: i32,
    /// Show a second track at the same time (top of the picture).
    #[serde(default)]
    pub second: bool,
    /// Language (display name, "Japanese") the second track uses on new
    /// files: the one picked last, Japanese to start. "" = any other language.
    #[serde(default = "japanese")]
    pub second_language: String,
}

fn japanese() -> String {
    "Japanese".into()
}

impl Default for SubtitlePrefs {
    fn default() -> Self {
        Self { language: "en".into(), scale: 1.0, background: false, bottom_margin: 0, second: false, second_language: japanese() }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UiPrefs {
    pub volume: f32,
    pub muted: bool,
    /// Last normal (not fullscreen) window placement, physical pixels.
    pub window: Option<WindowPlacement>,
    /// Settings > Appearance: your own picture is behind the pages (VRV's
    /// copy of it is in the data folder, see background.rs), the name its
    /// file had, and how much it's dimmed (0 as it is, 0.9 nearly black).
    #[serde(default)]
    pub background: bool,
    #[serde(default)]
    pub background_name: String,
    #[serde(default = "background_dim")]
    pub background_dim: f32,
    /// The winter look: "" none, "snow" or "lights" (winter::Look).
    #[serde(default)]
    pub winter: String,
    /// The player's Signal / Effects / Frame rate boxes under the video
    /// (the bars button, key I). Off: more room for the picture.
    #[serde(default)]
    pub player_stats: bool,
    /// They are one line across the top of the picture instead of the boxes
    /// under it (Settings > Playback).
    #[serde(default)]
    pub stats_bar: bool,
    /// The Library page: how its shows are sorted (0 A to Z, 1 recently
    /// watched, 2 recently added, 3 release year) and which it shows (0 all,
    /// 1 in progress, 2 not started, 3 finished).
    #[serde(default)]
    pub library_sort: u32,
    #[serde(default)]
    pub library_filter: u32,
    /// The Library page's kind switch (0 everything, 1 anime, 2 films and
    /// TV); it shows when the library has both.
    #[serde(default)]
    pub library_kind: u32,
}

fn background_dim() -> f32 {
    0.6
}

impl Default for UiPrefs {
    fn default() -> Self {
        Self {
            volume: 1.0,
            muted: false,
            window: None,
            background: false,
            background_name: String::new(),
            background_dim: background_dim(),
            winter: String::new(),
            player_stats: false,
            stats_bar: false,
            library_sort: 0,
            library_filter: 0,
            library_kind: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct WindowPlacement {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Episode {
    pub file: String,
    pub title: String,
    pub number: Option<u32>,
    pub pos: f64,
    pub dur: f64,
    pub watched: bool,
    /// From AniList when it has this episode: its title and cached thumbnail URL.
    pub meta_title: Option<String>,
    pub thumb: Option<String>,
    /// When the file came into its folder (created there; else last
    /// changed), seconds since 1970; 0 when Windows didn't say.
    pub added: u64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Show {
    pub key: String,
    pub title: String,
    pub poster: Option<String>,
    pub episodes: Vec<Episode>,
    pub has_settings: bool,
    /// AniList details (title, cover, banner, description...) once matched.
    pub meta: Option<serde_json::Value>,
    /// The show's name as its files, else its folder, give it (find.rs).
    pub search: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ContinueItem {
    pub file: String,
    pub show: String,
    pub show_key: String,
    pub title: String,
    pub number: Option<u32>,
    pub pos: f64,
    pub dur: f64,
    pub poster: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct View {
    pub folders: Vec<String>,
    pub shows: Vec<Show>,
    #[serde(rename = "continue")]
    pub continue_watching: Vec<ContinueItem>,
}

/// Writes a file whole, or not at all: nobody ever finds half of it. Someone
/// reading the old one (VRV, a backup, a virus scanner) can hold it for a
/// moment: then it tries again.
pub fn write_whole(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    // On the disk before it takes the old one's place: otherwise a power cut
    // can leave the new name with nothing in it.
    let mut f = std::fs::File::create(&tmp)?;
    std::io::Write::write_all(&mut f, bytes)?;
    f.sync_all()?;
    drop(f);
    let mut tries = 0;
    loop {
        match std::fs::rename(&tmp, path) {
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied && tries < 15 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            done => return done,
        }
    }
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Where VRV keeps its files: %APPDATA%\VRV-REBORN, or VRV_DATA_DIR (tests
/// point it at a copy so they never touch your real library).
pub fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("VRV_DATA_DIR") {
        return PathBuf::from(d);
    }
    #[cfg(feature = "trial")]
    if let Some(d) = crate::trial::folder() {
        return d.to_path_buf();
    }
    std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(".")).join("VRV-REBORN")
}

/// What's saved in a file of VRV's, None when there's nothing yet. A file
/// that's there and can't be read (cut short when the PC lost power, say)
/// would be written over, and with it what was watched or matched by hand. So
/// it's kept aside, and the one VRV last opened fine is used.
pub(crate) fn read_kept<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let beside = |what: &str| path.with_file_name(format!("{}.{what}.json", path.file_stem().unwrap_or_default().to_string_lossy()));
    let good = beside("last-good");
    // Another program (a virus scanner, a backup) can hold it a moment.
    let mut tries = 0;
    let bytes = loop {
        match std::fs::read(path) {
            Ok(b) => break b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
            Err(_) if tries < 20 => std::thread::sleep(std::time::Duration::from_millis(100)),
            Err(_) => break Vec::new(),
        }
        tries += 1;
    };
    if let Ok(v) = serde_json::from_slice(&bytes) {
        let _ = std::fs::copy(path, &good);
        return Some(v);
    }
    if let Some(aside) = (1..100).map(|n| beside(&format!("unreadable-{n}"))).find(|p| !p.exists()) {
        let _ = std::fs::copy(path, aside);
    }
    serde_json::from_slice(&std::fs::read(&good).ok()?).ok()
}

impl Store {
    pub fn load() -> Self {
        let dir = data_dir();
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("library.json");
        let mut s: Store = read_kept(&path).unwrap_or_default();
        s.path = path;
        s
    }

    pub fn save(&self) {
        if let Ok(json) = serde_json::to_vec_pretty(self) {
            let tmp = self.path.with_extension("json.tmp");
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(&tmp, &self.path);
            }
        }
    }

    pub fn add_folder(&mut self, folder: &Path) {
        let f = folder.to_string_lossy().into_owned();
        if !self.folders.iter().any(|x| x.eq_ignore_ascii_case(&f)) {
            self.folders.push(f);
            self.save();
        }
    }

    pub fn remove_folder(&mut self, folder: &str) {
        self.folders.retain(|x| !x.eq_ignore_ascii_case(folder));
        self.library.set_films_tv(folder, false);
        self.save();
    }

    pub fn record(&mut self, file: &str, pos: f64, dur: f64) {
        if !(pos.is_finite() && dur.is_finite()) || dur <= 0.0 {
            return;
        }
        let watched = pos >= dur * 0.92 || dur - pos < 90.0;
        let e = self.progress.entry(file.to_string()).or_default();
        e.pos = pos;
        e.dur = dur;
        e.updated = now();
        e.watched |= watched;
    }

    pub fn set_watched(&mut self, file: &str, watched: bool) {
        let e = self.progress.entry(file.to_string()).or_default();
        e.watched = watched;
        if !watched {
            e.pos = 0.0;
        }
        e.updated = now();
        self.save();
    }

    /// Where to resume, if anywhere.
    pub fn resume_at(&self, file: &str) -> Option<f64> {
        let p = self.progress.get(file)?;
        (!p.watched && p.pos > 20.0 && p.pos < p.dur - 60.0).then_some(p.pos)
    }

    /// Every folder the library is made of: this PC's, and the server's.
    pub fn roots(&self) -> Vec<String> {
        self.folders.iter().cloned().chain(self.far.iter().map(|f| f.0.clone())).collect()
    }

    /// A show's folder is in a library folder for films and TV.
    pub fn films_tv(&self, key: &str) -> bool {
        if crate::far::is_far(key) {
            let roots: Vec<String> = self.far.iter().map(|f| f.0.clone()).collect();
            return root_of(&roots, key).is_some_and(|r| self.far.iter().any(|f| f.0 == r && f.1));
        }
        root_of(&self.folders, key).is_some_and(|r| self.library.is_films_tv(r))
    }

    /// Reads the folders, and what's in them as VRV shows it.
    #[cfg(test)]
    pub fn view(&self) -> View {
        self.view_of(&Disk::read(&self.folders))
    }

    /// What VRV shows of what was in the folders. Asks no drive.
    pub fn view_of(&self, disk: &Disk) -> View {
        let mut shows: Vec<Show> = Vec::new();
        let roots = self.roots();
        for (key, found) in &disk.shows {
            // Its library folder was taken off the list since.
            if root_of(&roots, key).is_none() {
                continue;
            }
            let dir = Path::new(key);
            let mut show = Show {
                title: clean_title(&dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()),
                poster: found.poster.as_ref().map(|n| dir.join(n).to_string_lossy().into_owned()),
                has_settings: self.show_settings.contains_key(key),
                meta: None,
                search: String::new(),
                key: key.clone(),
                episodes: Vec::with_capacity(found.files.len()),
            };
            for (name, added) in &found.files {
                let f = dir.join(name);
                let file = f.to_string_lossy().into_owned();
                let stem = f.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                let p = self.progress.get(&file).cloned().unwrap_or_default();
                show.episodes.push(Episode {
                    number: episode_number(&stem),
                    title: clean_title(&stem),
                    file,
                    pos: p.pos,
                    dur: p.dur,
                    watched: p.watched,
                    meta_title: None,
                    thumb: None,
                    added: *added,
                });
            }
            shows.push(show);
        }
        for s in &mut shows {
            // Season first (a folder can hold S01 and S03 files), then episode.
            s.episodes.sort_by(|a, b| {
                let season = |e: &Episode| Path::new(&e.file).file_stem().and_then(|n| season_number(&n.to_string_lossy())).unwrap_or(0);
                // Files without a number go last. By name with some files and
                // by number with others they'd have no order at all, and
                // sorting ends the program when it notices.
                let number = |e: &Episode| (e.number.is_none(), e.number);
                season(a).cmp(&season(b)).then_with(|| number(a).cmp(&number(b))).then_with(|| natural_cmp(&a.file, &b.file))
            });
        }
        shows.sort_by(|a, b| natural_cmp(&a.title.to_lowercase(), &b.title.to_lowercase()));

        // Continue watching: started, not finished, most recent first. Then the
        // next unwatched episode of shows you recently finished an episode of.
        let mut cont: Vec<(u64, ContinueItem)> = Vec::new();
        for s in &shows {
            let mut latest: Option<(u64, usize)> = None;
            for (i, e) in s.episodes.iter().enumerate() {
                if let Some(p) = self.progress.get(&e.file) {
                    if latest.is_none_or(|(t, _)| p.updated > t) {
                        latest = Some((p.updated, i));
                    }
                }
            }
            let Some((t, i)) = latest else { continue };
            let e = &s.episodes[i];
            let pick = if !e.watched && e.pos > 20.0 { Some(e) } else { s.episodes[i + 1..].iter().find(|n| !n.watched) };
            if let Some(e) = pick {
                cont.push((t, ContinueItem {
                    file: e.file.clone(),
                    show: s.title.clone(),
                    show_key: s.key.clone(),
                    title: e.title.clone(),
                    number: e.number,
                    pos: e.pos,
                    dur: e.dur,
                    poster: s.poster.clone(),
                }));
            }
        }
        cont.sort_by(|a, b| b.0.cmp(&a.0));
        View { folders: roots, shows, continue_watching: cont.into_iter().map(|c| c.1).take(20).collect() }
    }

    pub fn show_key_of(file: &str) -> String {
        Path::new(file).parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()
    }

    /// Settings for a file: its show's own, else the global last-used.
    pub fn settings_for(&self, file: &str) -> Option<player::Settings> {
        self.show_settings.get(&Self::show_key_of(file)).cloned().or_else(|| self.global_settings.clone())
    }

    /// True if `path` is inside one of the library folders (for serving posters).
    pub fn contains(&self, path: &Path) -> bool {
        let p = path.to_string_lossy().to_lowercase();
        self.folders.iter().any(|f| p.starts_with(&f.to_lowercase()))
    }
}

/// What was in the library folders when they were last read. Reading them can
/// take seconds, when a drive sleeps or is busy; showing what was in them
/// doesn't need the drive at all (`Store::view_of`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Disk {
    /// The library folders that were read.
    pub folders: Vec<String>,
    /// Every folder with videos right in it, by its path.
    shows: BTreeMap<String, Found>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Found {
    /// The name of its picture ("poster.jpg").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    poster: Option<String>,
    /// Each video's name, and when it came into the folder (`Episode::added`).
    files: Vec<(String, u64)>,
}

impl Disk {
    /// Reads the folders. Not for the thread that draws the window.
    pub fn read(folders: &[String]) -> Disk {
        // For tests: a drive that has to wake up first.
        #[cfg(feature = "unseen")]
        if let Some(ms) = std::env::var("VRV_TEST_SLOW_DRIVE").ok().and_then(|v| v.parse().ok()) {
            std::thread::sleep(std::time::Duration::from_millis(ms));
        }
        let mut shows = BTreeMap::new();
        for root in folders {
            walk(Path::new(root), 0, &mut shows);
        }
        Disk { folders: folders.to_vec(), shows }
    }

    /// One that no drive was read for: folders, each with its videos' names
    /// and when they came.
    pub fn made(folders: Vec<String>, shows: impl Iterator<Item = (String, Vec<(String, u64)>)>) -> Disk {
        Disk { folders, shows: shows.map(|(key, files)| (key, Found { poster: None, files })).collect() }
    }

    /// This one and another together.
    pub fn and(&self, other: &Disk) -> Disk {
        let mut all = self.clone();
        all.shows.extend(other.shows.iter().map(|(k, f)| (k.clone(), f.clone())));
        all
    }

    /// How it was when VRV last looked, so that the library is there at once
    /// when VRV starts. None: these folders were never read, or others were.
    pub fn last(folders: &[String]) -> Option<Disk> {
        let d: Disk = serde_json::from_slice(&std::fs::read(Disk::file()).ok()?).ok()?;
        (d.folders == folders).then_some(d)
    }

    /// Kept for the next start.
    pub fn keep(&self) {
        if let Ok(b) = serde_json::to_vec(self) {
            let _ = write_whole(&Disk::file(), &b);
        }
    }

    fn file() -> PathBuf {
        data_dir().join("files.json")
    }

    /// These files and folders were just deleted.
    pub fn forget(&mut self, gone: &[PathBuf]) {
        let gone: Vec<String> = gone.iter().map(|p| p.to_string_lossy().trim_end_matches('\\').to_lowercase()).collect();
        let went = |p: &str| {
            let p = p.to_lowercase();
            gone.iter().any(|g| p.strip_prefix(g.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with('\\')))
        };
        self.shows.retain(|dir, f| {
            f.files.retain(|(name, _)| !went(&Path::new(dir).join(name).to_string_lossy()));
            !f.files.is_empty()
        });
    }
}

/// The folders with videos in them from `dir` on. When each file came in
/// (`Episode::added`) and which pictures there are comes with the listing, so
/// it costs no extra look at the disk. A library folder inside another one is
/// read twice, and there once.
fn walk(dir: &Path, depth: u32, out: &mut BTreeMap<String, Found>) {
    if depth > 6 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let (mut here, mut key, mut picture) = (Found::default(), None, POSTER_NAMES.len());
    for e in entries.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        let name = e.file_name().to_string_lossy().into_owned();
        let low = name.to_lowercase();
        if ft.is_dir() {
            if !low.starts_with('.') && low != "$recycle.bin" && low != "system volume information" {
                walk(&e.path(), depth + 1, out);
            }
        } else if let Some(n) = POSTER_NAMES.iter().position(|p| *p == low) {
            picture = picture.min(n);
        } else if Path::new(&low).extension().is_some_and(|x| VIDEO_EXT.iter().any(|v| x == *v)) {
            let m = e.metadata().ok();
            // A download's placeholder. (A link has no size of its own.)
            if ft.is_file() && m.as_ref().is_some_and(|m| m.len() == 0) {
                continue;
            }
            let added = m
                .and_then(|m| m.created().or_else(|_| m.modified()).ok())
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs());
            // As the files' own paths say it: a library folder can be written
            // with a backslash at its end.
            key.get_or_insert_with(|| e.path().parent().unwrap_or(dir).to_string_lossy().into_owned());
            here.files.push((name, added));
        }
    }
    if let Some(key) = key {
        here.poster = POSTER_NAMES.get(picture).map(|n| n.to_string());
        out.insert(key, here);
    }
}

/// A folder name for a show from one episode's release name, so single
/// episodes downloaded one by one land together (the library groups episodes
/// by folder): "[Grp] Show Name - 05 (1080p) [ABCD].mkv" -> "Show Name".
pub fn show_folder_name(release: &str) -> String {
    safe_folder_name(&release_show_name(release))
}

/// The show's name in one episode's release name: "[Grp] Show Name - 05
/// (1080p) [ABCD].mkv" and "Show.Name.S01E05.1080p.mkv" -> "Show Name".
pub fn release_show_name(release: &str) -> String {
    let stem = Path::new(release).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| release.to_string());
    // "[Group] Show 2 [07][1080p]", "[Group][Show][09]": the show is what's
    // before its episode, or the bracket before it.
    if explicit_episode(&stem).is_none()
        && let Some((i, _)) = bracketed_episode(&stem)
    {
        let before = stem[..i].trim();
        let name = clean_title(before);
        if name != before {
            return name;
        }
        if let Some((group, show)) = before.trim_end_matches(']').rsplit_once('[')
            && !group.trim().is_empty()
        {
            return show.replace(['_', '.'], " ").trim().to_string();
        }
    }
    let t = clean_title(&stem);
    // "Show - 05", "86 - Eighty Six - 05": before the last " - " that an episode follows.
    // "05", "05v2", "E05", "EP05", "S01E05", "S01E05-E06" (up to 4 digits).
    let episode_like = |w: &str| {
        let w = w.to_ascii_lowercase();
        let digits = |s: &str| !s.is_empty() && s.len() <= 4 && s.chars().all(|c| c.is_ascii_digit());
        digits(w.split('v').next().unwrap_or(""))
            || w.strip_prefix("ep").is_some_and(|r| digits(r.trim_start_matches('.')))
            || w.strip_prefix('e').is_some_and(|r| digits(r))
            || w.strip_prefix('s').and_then(|r| r.split_once('e')).is_some_and(|(s, e)| digits(s) && digits(e.split('-').next().unwrap_or("")))
    };
    let mut name = t.clone();
    if let Some(i) = t.rfind(" - ") {
        if t[i + 3..].split_whitespace().next().is_some_and(|w| episode_like(w)) && i > 0 {
            name = t[..i].to_string();
        }
    }
    if name == t {
        let words: Vec<&str> = t.split_whitespace().collect();
        if let Some(k) = words.iter().enumerate().skip(1).find(|(_, w)| episode_like(w)).map(|(k, _)| k) {
            name = words[..k].join(" ");
        }
    }
    name
}

/// The season a file's name marks ("Show S02E05.mkv" -> 2), None without one.
pub(crate) fn season_of(file: &str) -> Option<u32> {
    season_number(&Path::new(file).file_stem()?.to_string_lossy())
}

/// A name Windows accepts for a folder: no \ / : * ? " < > | or control
/// characters, no dots or spaces at the end.
pub fn safe_folder_name(name: &str) -> String {
    let name: String = name.chars().filter(|c| !matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') && !c.is_control()).collect();
    let name = name.trim().trim_end_matches(['.', ' ', '-']).trim().to_string();
    if name.is_empty() { "Downloads".into() } else { name }
}

/// "[Group] Show Name - 03 [1080p][ABCD1234]" -> "Show Name - 03"
pub(crate) fn clean_title(s: &str) -> String {
    let mut out = String::new();
    let mut depth = 0i32;
    for c in s.chars() {
        match c {
            '[' | '(' | '{' => depth += 1,
            ']' | ')' | '}' => depth = (depth - 1).max(0),
            _ if depth == 0 => out.push(if c == '_' || c == '.' { ' ' } else { c }),
            _ => {}
        }
    }
    let t = out.split_whitespace().collect::<Vec<_>>().join(" ");
    let t = t.trim_matches(|c: char| c == '-' || c.is_whitespace()).to_string();
    if t.is_empty() { s.to_string() } else { t }
}

/// A name that ends in its episode, as the renaming writes it: "Title - Show
/// - S01E05", "Title - Show - E252", "... - S01E05-E06". Where the " - " in
/// front of that is, the season (None: it says none) and the number.
pub(crate) fn at_the_end(stem: &str) -> Option<(usize, Option<u32>, u32)> {
    let i = stem.rfind(" - ").filter(|&i| i > 0)?;
    let last = stem[i + 3..].trim_end().to_ascii_lowercase();
    let number = |s: &str, most: usize| if !s.is_empty() && s.len() <= most && s.bytes().all(|b| b.is_ascii_digit()) { s.parse::<u32>().ok() } else { None };
    let (season, rest) = match last.strip_prefix('s').and_then(|r| r.split_once('e')) {
        Some((s, e)) => (Some(number(s, 2)?), e.to_string()),
        None => (None, last.strip_prefix('e')?.to_string()),
    };
    let n = rest.bytes().take_while(u8::is_ascii_digit).count();
    let episode = number(&rest[..n], 4)?;
    let more = &rest[n..];
    let on = more.strip_prefix('-').unwrap_or(more);
    let on = on.strip_prefix('e').unwrap_or(on);
    (more.is_empty() || on.len() < more.len() && number(on, 4).is_some()).then_some((i, season, episode))
}

/// The show's name in files that are called "Title - Show - S01E05": what
/// stands before the episode on all of them. None when most aren't called so,
/// or when they don't differ (then the name is simply what's before it).
pub(crate) fn shared_show<'a>(stems: impl Iterator<Item = &'a str>) -> Option<String> {
    let (mut all, mut mine) = (0, 0);
    let mut same: Option<Vec<&str>> = None;
    let mut differ = false;
    for s in stems {
        all += 1;
        let Some((at, ..)) = at_the_end(s) else { continue };
        mine += 1;
        let parts: Vec<&str> = s[..at].split(" - ").collect();
        same = Some(match same {
            None => parts,
            Some(had) => {
                let n = had.iter().rev().zip(parts.iter().rev()).take_while(|(a, b)| a.trim().eq_ignore_ascii_case(b.trim())).count();
                differ |= n < had.len() || n < parts.len();
                had[had.len() - n..].to_vec()
            }
        });
    }
    same.filter(|s| differ && !s.is_empty() && mine * 2 >= all).map(|s| s.join(" - "))
}

/// "Title - Show - S01E05" without the title, when the show is called so.
pub(crate) fn untitled<'a>(stem: &'a str, show: Option<&str>) -> &'a str {
    let from = || {
        let (at, ..) = at_the_end(stem)?;
        let start = at.checked_sub(show?.len())?;
        (start > 3 && stem.is_char_boundary(start) && stem[..start].ends_with(" - ") && stem[start..at].eq_ignore_ascii_case(show?)).then_some(start)
    };
    from().map_or(stem, |i| &stem[i..])
}

/// "S03E01" -> 3 (only together with an episode, so "S01" in a title alone
/// doesn't count).
fn season_number(stem: &str) -> Option<u32> {
    if let Some((_, season, _)) = at_the_end(stem) {
        return season;
    }
    let b = stem.to_ascii_lowercase().into_bytes();
    for i in 0..b.len() {
        if b[i] != b's' || (i > 0 && b[i - 1].is_ascii_alphabetic()) {
            continue;
        }
        let mut j = i + 1;
        while j < b.len() && b[j].is_ascii_digit() && j - i <= 2 {
            j += 1;
        }
        if j > i + 1 && j < b.len() && b[j] == b'e' && b.get(j + 1).is_some_and(u8::is_ascii_digit) {
            return std::str::from_utf8(&b[i + 1..j]).ok()?.parse().ok();
        }
    }
    None
}

/// An episode's number in a bracket of its own, and where that begins:
/// "[Group] Show 2 [07][1080p]", "[Group][Show][09v2][720p]", "[12 END]".
fn bracketed_episode(stem: &str) -> Option<(usize, u32)> {
    let mut from = 0;
    while let Some(i) = stem[from..].find('[').map(|i| from + i) {
        let part = stem[i + 1..].split_once(']')?.0;
        from = i + part.len() + 2;
        let word = part.trim().to_lowercase();
        let word = word.trim_end_matches("end").trim_end_matches("fin").trim_end();
        let digits = word.split('v').next().unwrap_or("");
        // The first bracket is the group; 264 or 720 say how it's encoded.
        if i > 0 && matches!(digits.len(), 1..=3) && digits.bytes().all(|b| b.is_ascii_digit()) && !["264", "265", "480", "540", "576", "720"].contains(&digits) {
            return Some((i, digits.parse().ok()?));
        }
    }
    None
}

/// S01E03 / E03 / EP03 / " - 03" / " 03 " (1-4 digits, not a year/resolution).
pub(crate) fn episode_number(stem: &str) -> Option<u32> {
    explicit_episode(stem).or_else(|| bracketed_episode(stem).map(|x| x.1)).or_else(|| {
        let clean = clean_title(stem);
        clean.split_whitespace().rev().find_map(|w| {
            let n: u32 = w.parse().ok()?;
            (w.len() <= 3 && n < 2000).then_some(n)
        })
    })
}

/// An episode number the name marks as one: S01E03, E03, EP03, " - 03".
pub(crate) fn explicit_episode(stem: &str) -> Option<u32> {
    if let Some((.., n)) = at_the_end(stem) {
        return Some(n);
    }
    let lower = stem.to_lowercase();
    let b = lower.as_bytes();
    let digits_at = |i: usize| -> Option<(u32, usize)> {
        let mut j = i;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        (j > i && j - i <= 4).then(|| (lower[i..j].parse().ok().unwrap_or(0), j))
    };
    // "S01E05" says it best, wherever it stands: a show can be called "E7
    // Squad", or "24 - 7".
    for i in (0..b.len()).filter(|&i| b[i] == b's' && (i == 0 || !b[i - 1].is_ascii_alphabetic())) {
        let mut j = i + 1;
        while j < b.len() && b[j].is_ascii_digit() && j - i <= 2 {
            j += 1;
        }
        if j > i + 1
            && b.get(j) == Some(&b'e')
            && let Some((n, _)) = digits_at(j + 1)
        {
            return Some(n);
        }
    }
    // "EP07", "Ep 07", "ep.07" (not inside a word)
    for (i, w) in b.windows(2).enumerate() {
        if w == b"ep" && (i == 0 || !b[i - 1].is_ascii_alphabetic()) {
            let mut j = i + 2;
            if j < b.len() && matches!(b[j], b' ' | b'.' | b'_') {
                j += 1;
            }
            if let Some((n, _)) = digits_at(j) {
                return Some(n);
            }
        }
    }
    for (i, w) in b.windows(2).enumerate() {
        if (w[0] == b'e' && w[1].is_ascii_digit()) && (i == 0 || !b[i - 1].is_ascii_alphabetic() || b[i - 1] == b'p' || b[i - 1].is_ascii_digit()) {
            if let Some((n, _)) = digits_at(i + 1) {
                return Some(n);
            }
        }
    }
    if let Some(i) = lower.find(" - ") {
        if let Some((n, _)) = digits_at(i + 3) {
            return Some(n);
        }
    }
    None
}

pub(crate) fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, _) => return std::cmp::Ordering::Less,
            (_, None) => return std::cmp::Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let mut n1 = String::new();
                while let Some(c) = x.peek().copied().filter(char::is_ascii_digit) {
                    n1.push(c);
                    x.next();
                }
                let mut n2 = String::new();
                while let Some(d) = y.peek().copied().filter(char::is_ascii_digit) {
                    n2.push(d);
                    y.next();
                }
                let o = n1.trim_start_matches('0').len().cmp(&n2.trim_start_matches('0').len()).then(n1.cmp(&n2));
                if o != std::cmp::Ordering::Equal {
                    return o;
                }
            }
            (Some(c), Some(d)) => {
                if c != d {
                    return c.cmp(&d);
                }
                x.next();
                y.next();
            }
        }
    }
}

/// A Windows path in a test, as the system it runs on writes one:
/// "E:\\Tv\\Show" is "/E/Tv/Show" on Linux.
#[cfg(test)]
pub fn here(p: &str) -> String {
    if cfg!(windows) { p.into() } else { p.replacen(":\\", "\\", 1).split('\\').fold(String::new(), |all, x| all + "/" + x) }
}

#[cfg(test)]
mod tests {
    /// Its own folder for one test, gone when it ends.
    struct Kept(std::path::PathBuf);
    impl Drop for Kept {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Names as the renaming writes them: the title comes first, and says
    /// nothing about season, number or show.
    #[test]
    fn names_that_end_in_their_episode() {
        for (name, at) in [
            ("The Day I Became a Shinigami - Bleach - S01E01", Some((Some(1), 1))),
            ("S2E9 - Bleach - E252", Some((None, 252))),
            ("Both - Show - S01E05-E06", Some((Some(1), 5))),
            ("Bleach - S01E100", Some((Some(1), 100))),
            ("Bleach - 252", None),
            ("Bleach - S01E05 - The Raid", None),
            ("S01E05", None),
            ("Show - Extra", None),
            ("Show - S01E05v2", None),
        ] {
            assert_eq!(at_the_end(name).map(|x| (x.1, x.2)), at, "{name}");
        }
        assert_eq!((season_of("/tv/S2E9 - Bleach - E252.mkv"), season_of("/tv/S9E9 - Show - S02E05.mkv")), (None, Some(2)));
        let show = |names: &[&str]| shared_show(names.iter().copied());
        assert_eq!(show(&["Night Flight - Call of the Night - S01E01", "Call of the Night - S01E02", "Can You Do It? - Call of the Night - S01E03"]).as_deref(), Some("Call of the Night"));
        assert_eq!(show(&["One - Kaguya-sama - Love is War - S01E01", "Two - Kaguya-sama - Love is War - S01E02", "NCED01"]).as_deref(), Some("Kaguya-sama - Love is War"));
        // One show's files without titles, loose files of several shows, one
        // file alone, other names: nothing that all share.
        for names in [&["Show - S01E01", "Show - S01E02"][..], &["One - Show - S01E01", "Two - Other - S01E02"], &["One - Show - S01E01"], &["Show - 01", "Show - 02"], &[]] {
            assert_eq!(show(names), None, "{names:?}");
        }
        assert_eq!(untitled("Part 2 - Show - S01E05", Some("Show")), "Show - S01E05");
        assert_eq!((untitled("Show - S01E05", Some("Show")), untitled("Part 2 - Show - S01E05", None)), ("Show - S01E05", "Part 2 - Show - S01E05"));
    }

    #[test]
    fn a_damaged_library_is_kept_aside_and_the_last_good_one_used() {
        let d = Kept(std::env::temp_dir().join(format!("vrv-library-{}", std::process::id())));
        std::fs::create_dir_all(&d.0).unwrap();
        let (f, good, aside) = (d.0.join("library.json"), d.0.join("library.last-good.json"), d.0.join("library.unreadable-1.json"));
        let read = |f: &std::path::Path| super::read_kept::<super::Store>(f).unwrap_or_default();
        // Nothing yet: an empty library, and nothing is made up.
        assert!(read(&f).folders.is_empty() && !good.exists());
        let mut s = super::Store { folders: vec!["D:\\anime".into()], path: f.clone(), ..Default::default() };
        s.progress.insert("a".into(), super::Progress { pos: 5.0, dur: 9.0, updated: 1, watched: false });
        s.save();
        assert_eq!(read(&f).progress.len(), 1);
        // Cut short: what was there stays beside it, what was watched is back.
        let whole = std::fs::read(&f).unwrap();
        std::fs::write(&f, &whole[..whole.len() / 2]).unwrap();
        let back = read(&f);
        assert_eq!((back.folders.len(), back.progress.len()), (1, 1));
        assert_eq!(std::fs::read(&aside).unwrap().len(), whole.len() / 2);
        // Zeros, as a power cut can leave: a second one is kept, too.
        std::fs::write(&f, vec![0; 700]).unwrap();
        assert_eq!(read(&f).progress.len(), 1);
        assert!(d.0.join("library.unreadable-2.json").is_file());
        // Taken away on purpose: VRV starts afresh.
        std::fs::remove_file(&f).unwrap();
        assert!(read(&f).folders.is_empty());
    }

    #[test]
    fn window_and_volume_may_be_missing() {
        let s: super::Store = serde_json::from_str(r#"{"folders":["D:\\anime"],"ui":{"muted":true}}"#).unwrap();
        assert!(s.ui.muted && s.ui.volume == 1.0 && s.ui.window.is_none() && s.folders.len() == 1);
    }

    use super::*;
    #[test]
    fn episode_numbers() {
        assert_eq!(episode_number("[SubsPlease] Frieren - 03 (1080p) [ABCD]"), Some(3));
        assert_eq!(episode_number("Show.S02E11.1080p.WEB"), Some(11));
        assert_eq!(episode_number("Show EP07"), Some(7));
        assert_eq!(episode_number("Movie 2019 1080p"), None);
        assert_eq!(episode_number("The Apothecary Diaries - S01E02 - Chilly Apothecary"), Some(2));
        assert_eq!(season_number("The.Apothecary.Diaries.S03E01.1080p.CR.WEB-DL"), Some(3));
        assert_eq!(season_number("The Apothecary Diaries - S01E02 - Chilly Apothecary"), Some(1));
        assert_eq!(season_number("Show S2 Special"), None);
        assert_eq!(season_number("[SubsPlease] Frieren - 03 (1080p)"), None);
        for (name, n) in [("Bleach - 252", Some(252)), ("E7 and S2E3 at 9 - Bleach - S01E05", Some(5)), ("Episode 9 - Bleach - E252", Some(252)), ("Two in One - Show - S01E05-E06", Some(5)), ("Ep 3 - The Raid", Some(3)), ("The Raid - E", None)] {
            assert_eq!(episode_number(name), n, "{name}");
        }
    }
    #[test]
    fn names_in_brackets() {
        for (name, n) in [("[Nekomoe kissaten][Seitokai ni mo Ana wa Aru!][09][1080p][JPSC]", Some(9)), ("[Group] [Show] [12 END] [WebRip]", Some(12)), ("[Group][Show][03v2][720p]", Some(3)), ("[Group][Show][1080p]", None), ("[Group] Show 2 [07][1080p]", Some(7)), ("[VCB-Studio] Show [01][Ma10p_1080p][x265_flac]", Some(1)), ("[VCB-Studio] Show [NCOP1][Ma10p_1080p]", None), ("[Group] Show - 07 [720]", Some(7)), ("Show 07 [720][x264]", Some(7)), ("[86] Show", None)] {
            assert_eq!(episode_number(name), n, "{name}");
        }
        for (name, show) in [("[Nekomoe kissaten][Seitokai ni mo Ana wa Aru!][09][1080p][JPSC].mp4", "Seitokai ni mo Ana wa Aru!"), ("[VCB-Studio] Show 2 [01][Ma10p_1080p].mkv", "Show 2"), ("[Group][Show.Name][03v2].mkv", "Show Name"), ("[Group] Show - 05 [07].mkv", "Show")] {
            assert_eq!(release_show_name(name), show, "{name}");
        }
    }
    #[test]
    fn titles() {
        assert_eq!(clean_title("[SubsPlease] Frieren - 03 (1080p) [ABCD]"), "Frieren - 03");
        assert_eq!(clean_title("Show_Name.S01E02"), "Show Name S01E02");
    }
    /// Read-only: how long scanning your library takes (the start-up scan).
    /// Run: cargo test -p vrv scan_real_library -- --ignored --nocapture
    #[test]
    #[ignore]
    fn scan_real_library() {
        let s = Store::load();
        for round in 1..=2 {
            let t = std::time::Instant::now();
            let d = Disk::read(&s.folders);
            let (read, t) = (t.elapsed(), std::time::Instant::now());
            let v = s.view_of(&d);
            let eps: usize = v.shows.iter().map(|s| s.episodes.len()).sum();
            println!("scan {round}: {} folders, {} shows, {eps} episodes read in {read:?}, put together in {:?}", s.folders.len(), v.shows.len(), t.elapsed());
        }
    }

    /// What the folders held is enough to show the library: nothing on the
    /// drive is asked again, not even when it's gone.
    #[test]
    fn what_was_read_is_shown_without_the_drive() {
        let dir = std::env::temp_dir().join(format!("vrv-disk-{}", std::process::id()));
        let at = |p: &str| dir.join(p);
        for d in ["Anime\\Show A", "Anime\\Show B\\Season 2", "Anime\\Kids\\Show C", "Anime\\.hidden"] {
            std::fs::create_dir_all(at(d)).unwrap();
        }
        for f in ["Anime\\Show A\\Show A - 01.mkv", "Anime\\Show A\\Show A - 02.MKV", "Anime\\Show B\\Season 2\\Show B S02E01.mp4", "Anime\\Kids\\Show C\\Show C - 01.mkv", "Anime\\.hidden\\x - 01.mkv", "Anime\\Show A\\cover.jpg", "Anime\\Show A\\Folder.JPG", "Anime\\Show A\\notes.txt"] {
            std::fs::write(at(f), b"x").unwrap();
        }
        std::fs::write(at("Anime\\Show A\\Show A - 03.mkv"), b"").unwrap(); // a download's placeholder
        let anime = at("Anime").to_string_lossy().into_owned();
        // A library folder inside another one, and one with a backslash at its end.
        let folders = vec![anime.clone(), format!("{anime}\\Kids\\")];
        let mut disk = Disk::read(&folders);
        let copy: Disk = serde_json::from_slice(&serde_json::to_vec(&disk).unwrap()).unwrap();
        assert_eq!(copy, disk);
        let _ = std::fs::remove_dir_all(&dir);

        let mut st = Store { folders, ..Default::default() };
        st.progress.insert(format!("{anime}\\Show A\\Show A - 01.mkv"), Progress { pos: 300.0, dur: 1400.0, updated: 5, watched: false });
        let v = st.view_of(&disk);
        // Show C is there once, though two library folders hold it.
        let mut there: Vec<(&str, usize)> = v.shows.iter().map(|s| (&s.key[anime.len()..], s.episodes.len())).collect();
        there.sort_unstable();
        assert_eq!(there, [("\\Kids\\Show C", 1), ("\\Show A", 2), ("\\Show B\\Season 2", 1)]);
        let a = v.shows.iter().find(|s| s.title == "Show A").unwrap();
        // Of its pictures the one that comes first among the names VRV knows.
        assert_eq!(a.poster.as_deref(), Some(format!("{anime}\\Show A\\folder.jpg").as_str()));
        assert_eq!((a.episodes[0].pos, a.episodes[1].pos, v.continue_watching.len()), (300.0, 0.0, 1));
        // What was watched since shows without a new look at the drive.
        st.progress.get_mut(&a.episodes[0].file).unwrap().watched = true;
        assert!(st.view_of(&disk).shows.iter().find(|s| s.title == "Show A").unwrap().episodes[0].watched);
        // Deleted: a file, and a whole folder. "Show A" isn't "Show A 2".
        disk.forget(&[PathBuf::from(format!("{anime}\\show a\\Show A - 02.MKV")), PathBuf::from(format!("{anime}\\Show B")), PathBuf::from(format!("{anime}\\Show"))]);
        let left = st.view_of(&disk);
        assert_eq!(left.shows.iter().map(|s| (s.title.as_str(), s.episodes.len())).collect::<Vec<_>>(), [("Show A", 1), ("Show C", 1)]);
        // A library folder that's taken off the list is gone at once.
        st.folders.remove(0);
        assert_eq!(st.view_of(&disk).shows.iter().map(|s| s.title.as_str()).collect::<Vec<_>>(), ["Show C"]);
    }

    /// Loose files of many shows, some with a number and some without.
    #[test]
    fn a_folder_with_mixed_names_has_an_order() {
        let dir = std::env::temp_dir().join(format!("vrv-mixed-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..60 {
            let show = ["Zeta", "Alpha", "Mid", "Beta"][i % 4];
            let name = if i % 3 == 0 { format!("{show} film {}x.mkv", (b'a' + (i % 26) as u8) as char) } else { format!("{show} - {:02}.mkv", (i * 7) % 24 + 1) };
            std::fs::write(dir.join(name), b"x").unwrap();
        }
        let v = Store { folders: vec![dir.to_string_lossy().into_owned()], ..Default::default() }.view();
        let _ = std::fs::remove_dir_all(&dir);
        let numbers: Vec<Option<u32>> = v.shows[0].episodes.iter().map(|e| e.number).collect();
        assert!(numbers.is_sorted_by_key(|n| (n.is_none(), *n)) && numbers.contains(&None) && numbers.contains(&Some(2)), "{numbers:?}");
    }

    #[test]
    fn show_folders_for_single_episodes() {
        assert_eq!(show_folder_name("[SubsPlease] Sousou no Frieren - 05 (1080p) [ABCD1234].mkv"), "Sousou no Frieren");
        assert_eq!(show_folder_name("[Group] 86 - Eighty Six - 05v2 [1080p].mkv"), "86 - Eighty Six");
        assert_eq!(show_folder_name("Show.Name.S01E05.1080p.WEB-DL.mkv"), "Show Name");
        assert_eq!(show_folder_name("[Erai-raws] Kimi no Na wa [1080p].mkv"), "Kimi no Na wa");
        assert_eq!(show_folder_name("Show Name EP07.mp4"), "Show Name");
        assert_eq!(show_folder_name("[Grp] Re:Zero - 03.mkv"), "ReZero");
        assert_eq!(show_folder_name("[Grp] [1080p].mkv"), "[Grp] [1080p]");
    }
    #[test]
    fn settings_and_prefs_survive_save_and_load() {
        // Your real file from before this change (no "ui" section) still loads.
        let old = r#"{"folders":["D:\\anime"],"progress":{},"show_settings":{},"global_settings":null,
                      "subtitles":{"language":"en","scale":1.0,"background":false,"bottom_margin":0}}"#;
        let s: Store = serde_json::from_str(old).expect("old file loads");
        assert_eq!(s.ui.volume, 1.0);
        assert!(s.ui.window.is_none());

        let dir = std::env::temp_dir().join(format!("vrv-store-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut st = Store { path: dir.join("library.json"), ..Default::default() };
        let mut global = player::Settings::default();
        global.multiplier = 3;
        let mut own = player::Settings::default();
        own.multiplier = 5;
        st.global_settings = Some(global.clone());
        st.show_settings.insert(r"D:\anime".into(), own.clone());
        st.ui = UiPrefs {
            volume: 0.6,
            muted: true,
            window: Some(WindowPlacement { x: 40, y: 50, width: 1600, height: 900, maximized: true }),
            background: true,
            background_name: "wallpaper.jpg".into(),
            background_dim: 0.35,
            winter: "lights".into(),
            player_stats: true,
            stats_bar: true,
            library_sort: 2,
            library_filter: 1,
            library_kind: 2,
        };
        st.save();

        let back: Store = serde_json::from_slice(&std::fs::read(dir.join("library.json")).unwrap()).unwrap();
        assert_eq!(back.global_settings, Some(global));
        assert_eq!(back.ui.volume, 0.6);
        assert!(back.ui.muted);
        let w = back.ui.window.expect("window placement saved");
        assert_eq!((w.x, w.y, w.width, w.height, w.maximized), (40, 50, 1600, 900, true));
        assert_eq!(back.ui.winter, "lights");
        assert_eq!((back.ui.background, back.ui.background_name.as_str(), back.ui.background_dim), (true, "wallpaper.jpg", 0.35));
        assert_eq!((back.ui.player_stats, back.ui.stats_bar, back.ui.library_sort, back.ui.library_filter, back.ui.library_kind), (true, true, 2, 1, 2));
        // Settings saved before the background existed: VRV's own, dimmed 60% once you set one.
        let old: UiPrefs = serde_json::from_str(r#"{"volume":1.0,"muted":false,"window":null}"#).unwrap();
        assert_eq!((old.background, old.background_name.as_str(), old.background_dim, old.winter.as_str()), (false, "", 0.6, ""));
        // ...and from before the UI rework: stats hidden, the library A to Z, all shows.
        assert_eq!((old.player_stats, old.stats_bar, old.library_sort, old.library_filter), (false, false, 0, 0));
        // A show's own settings win over the global ones when its episode opens.
        assert_eq!(back.settings_for(r"D:\anime\ep 01.mkv"), Some(own));
        assert_eq!(back.settings_for(r"D:\other\ep 01.mkv").map(|s| s.multiplier), Some(3));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn natural_order() {
        assert_eq!(natural_cmp("ep 2", "ep 10"), std::cmp::Ordering::Less);
    }

    /// Home's Recently added: each episode knows when it came into its folder.
    #[test]
    fn episodes_know_when_they_came_in() {
        let dir = std::env::temp_dir().join(format!("vrv-added-test-{}", std::process::id()));
        let show = dir.join("Test Show");
        std::fs::create_dir_all(&show).unwrap();
        std::fs::write(show.join("Test Show - 01.mkv"), b"x").unwrap();
        let st = Store { path: dir.join("library.json"), folders: vec![dir.to_string_lossy().into_owned()], ..Default::default() };
        let v = st.view();
        let _ = std::fs::remove_dir_all(&dir);
        let s = v.shows.iter().find(|s| s.title.contains("Test Show")).expect("the show");
        let (added, now) = (s.episodes[0].added, now());
        assert!(added + 600 > now && added <= now + 5, "added {added}, now {now}");
    }

    #[test]
    fn folder_kinds_and_where_a_show_is() {
        let roots = vec!["F:\\Movies".to_string(), "F:\\Movies\\Kids".to_string(), "E:\\Tv\\".to_string()];
        assert_eq!(root_of(&roots, "F:\\Movies\\The Odyssey"), Some("F:\\Movies"));
        // The innermost library folder; case and slashes aside.
        assert_eq!(root_of(&roots, "f:/movies/kids/Up (2009)"), Some("F:\\Movies\\Kids"));
        // Files right in a library folder are that folder's show.
        assert_eq!(root_of(&roots, "F:\\Movies"), Some("F:\\Movies"));
        assert_eq!(root_of(&roots, "F:\\Movies2\\Heat"), None);
        assert_eq!(root_of(&roots, "E:\\Tv\\Frieren"), Some("E:\\Tv\\"));
        let mut p = LibraryPrefs::default();
        p.set_films_tv("F:\\Movies\\", true);
        assert!(p.is_films_tv("f:\\movies") && !p.is_films_tv("E:\\Tv") && !p.is_films_tv("F:\\Movies\\Kids"));
        p.set_films_tv("F:\\Movies", true);
        assert_eq!(p.films_tv.len(), 1);
        p.set_films_tv("F:/Movies", false);
        assert!(p.films_tv.is_empty());
        // Saved only when a folder is set so: older library.json files stay as they were.
        assert!(!serde_json::to_string(&p).unwrap().contains("films_tv"));
    }
}
