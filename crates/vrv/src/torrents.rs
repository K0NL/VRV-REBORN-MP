//! Torrents in VRV: the engine from crates/torrent (rqbit), the Downloads
//! page's rows, and which library files are torrent files.
//!
//! A torrent file still downloading plays through the engine's local stream:
//! VRV keeps the file's path as its identity (resume, library, up next) and
//! gives the player the stream's URL. Files of a torrent you didn't choose exist on
//! disk too (rqbit creates every file, empty), so the library hides them.
//!
//! Stream mode plays a torrent without keeping it: the engine fetches into a
//! hidden cache only what the player reads next (torrent::Engine::stream).
//! Such a torrent isn't one of your downloads, so the page doesn't list it.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use slint::{ModelRc, SharedString, VecModel};

use crate::library::TorrentPrefs;
use crate::{DlFile, DlPick, DlPickFile, DlRow, DlView, Opt};

const VIDEO_EXT: &[&str] = &["mkv", "mp4", "m4v", "avi", "mov", "webm", "ts", "m2ts", "wmv", "flv"];

pub fn is_video(name: &str) -> bool {
    Path::new(name).extension().is_some_and(|x| VIDEO_EXT.contains(&x.to_string_lossy().to_lowercase().as_str()))
}

/// Where downloads go: the setting, else Videos\VRV Downloads.
pub fn download_dir(p: &TorrentPrefs) -> PathBuf {
    if p.folder.trim().is_empty() { crate::display::videos_dir().join("VRV Downloads") } else { PathBuf::from(p.folder.trim()) }
}

/// rqbit's own files: the torrent list, resume data, DHT nodes.
pub fn state_dir() -> PathBuf {
    crate::library::data_dir().join("torrents")
}

/// Stream mode's hidden caches (torrent::Engine::stream).
pub fn stream_dir() -> PathBuf {
    state_dir().join("stream")
}

/// Deletes the stream caches a VRV that didn't end cleanly left behind. At
/// launch, before torrents run: the engine forgets their torrents when it
/// starts, but it may not start (its network isn't connected).
pub fn sweep_stream_cache() {
    let d = stream_dir();
    if d.is_dir() {
        let _ = std::fs::remove_dir_all(d);
    }
}

/// rqbit saved torrents in an earlier run (start at launch to carry on).
pub fn has_saved_torrents() -> bool {
    std::fs::read_dir(state_dir().join("session"))
        .map(|d| d.flatten().any(|e| e.path().extension().is_some_and(|x| x == "torrent")))
        .unwrap_or(false)
}

/// What the engine is doing, as the page's network line says it.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum Net {
    /// Not started (no torrents yet).
    #[default]
    Off,
    /// No interface chosen and no VPN found: the user has to choose.
    NeedsChoice,
    Starting(Option<String>),
    /// Held to that interface (None: any network).
    Running(Option<String>),
    /// The chosen interface isn't connected: nothing runs until it is.
    Waiting(String),
    Failed(String),
}

/// The interface to hold torrent traffic to: Ok(Some(name)), Ok(None) for any
/// network, or why nothing can start. With none chosen yet, a VPN that is
/// connected is taken (and the caller saves the choice).
pub fn choose_interface(p: &TorrentPrefs) -> Result<Option<String>, Net> {
    match p.interface.as_str() {
        "*" => Ok(None),
        "" => match torrent::net::choices().into_iter().find(|a| a.vpn) {
            Some(a) => Ok(Some(a.name)),
            None => Err(Net::NeedsChoice),
        },
        name => {
            if torrent::net::find(name).is_some_and(|a| a.usable()) {
                Ok(Some(name.to_string()))
            } else {
                Err(Net::Waiting(name.to_string()))
            }
        }
    }
}

pub fn config(p: &TorrentPrefs, interface: Option<String>, port: Option<u16>) -> torrent::Config {
    let mut c = torrent::Config::new(download_dir(p), state_dir());
    c.interface = interface;
    c.listen_port = port;
    c.upload_limit_kib = (p.upload_limit_kib > 0).then_some(p.upload_limit_kib);
    c.download_limit_kib = (p.download_limit_kib > 0).then_some(p.download_limit_kib);
    c.seed = p.seed;
    // Tests: VRV_TEST_NO_DHT=1 keeps a run on this PC (with a local seeder).
    c.dht = std::env::var_os("VRV_TEST_NO_DHT").is_none();
    c
}

/// A library file that a torrent downloads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileRef {
    pub id: torrent::Id,
    pub index: usize,
    pub wanted: bool,
    pub complete: bool,
    /// In a stream's cache (stream mode).
    pub stream: bool,
}

/// A torrent's details, waiting for you to choose files.
pub struct Pick {
    pub listing: torrent::Listing,
    pub on: Vec<bool>,
    /// Where to save it; None: the download folder.
    pub folder: Option<PathBuf>,
    /// For one episode of a show in your library: that show's folder.
    pub show_folder: Option<PathBuf>,
    /// The show's AniList id when it came from Find.
    pub anilist: Option<i64>,
}

impl Pick {
    /// Where its files go: its own folder in the folder you chose for it,
    /// else the show's folder in your library, else its own folder in the
    /// download folder.
    pub fn target(&self, prefs: &TorrentPrefs) -> PathBuf {
        match (&self.folder, &self.show_folder) {
            (Some(f), _) => target_folder(f, &self.listing),
            (None, Some(s)) => s.clone(),
            (None, None) => target_folder(&download_dir(prefs), &self.listing),
        }
    }
}

/// The folder a torrent's files go in: `base` plus, for one episode, a
/// folder named after its show (the library groups episodes by folder), or
/// for several files, one named after the torrent.
pub fn target_folder(base: &Path, listing: &torrent::Listing) -> PathBuf {
    if listing.files.len() == 1 {
        base.join(crate::library::show_folder_name(&listing.files[0].path))
    } else {
        base.join(crate::library::safe_folder_name(&listing.name))
    }
}

/// `path` is `dir` or inside it, in any case ("E:\Tv2" isn't inside "E:\Tv").
pub fn is_under(path: &str, dir: &str) -> bool {
    let p = path.to_lowercase().replace('/', "\\");
    let d = dir.to_lowercase().replace('/', "\\");
    let d = d.trim_end_matches('\\');
    !d.is_empty() && (p == d || p.starts_with(&format!("{d}\\")))
}

/// The folders outside the download folder that these torrents save into.
pub fn folders_outside(statuses: &[torrent::Status], download: &str) -> Vec<String> {
    let mut out: Vec<String> = statuses
        .iter()
        .filter(|t| !t.stream)
        .map(|t| t.folder.to_string_lossy().into_owned())
        .filter(|f| !is_under(f, download))
        .collect();
    out.sort_by_key(|f| f.to_lowercase());
    out.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    out
}

/// `dir` exists and none of the torrent's files is in it yet. VRV only puts
/// a torrent where it can't write over a file of yours: rqbit takes a file
/// it finds there as its own and rewrites the parts that don't match.
pub fn free_in(dir: &Path, listing: &torrent::Listing) -> bool {
    dir.is_dir() && listing.files.iter().all(|f| !dir.join(&f.path).exists())
}

/// A show in your library, as show_folder_for sees it.
#[derive(Clone, Debug, Default)]
pub struct LibraryShow {
    pub folder: String,
    /// The AniList id it's matched to.
    pub anilist: Option<i64>,
    /// The folder's name (cleaned) and AniList's titles.
    pub names: Vec<String>,
    /// The season each of its files is marked with (S02E05 -> 2).
    pub seasons: Vec<Option<u32>>,
}

/// Letters and digits only, lower case: "Frieren: Beyond Journey’s End" and
/// "Frieren - Beyond Journey's End" are the same name.
fn name_key(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// The folder of the show in your library that a torrent's only file, an
/// episode, belongs to: the show Find searched for (its AniList id), else
/// the show whose folder or AniList title is the show name in the file's
/// name. Only one show may fit, and it has to have the file's season (a
/// file marked S02 doesn't go in a folder of season 1).
pub fn show_folder_for(file: &str, anilist: Option<i64>, shows: &[LibraryShow]) -> Option<String> {
    // Nothing from here can be saved in the connected server's folders; a
    // show that's here and there is one show here.
    let shows: Vec<&LibraryShow> = shows.iter().filter(|s| !crate::far::is_far(&s.folder)).collect();
    let season = crate::library::season_of(file);
    let has_season = |s: &LibraryShow| match season {
        None => true,
        Some(1) => s.seasons.iter().all(|x| matches!(x, None | Some(1))) || s.seasons.contains(&Some(1)),
        Some(n) => s.seasons.contains(&Some(n)),
    };
    let only = |found: Vec<&LibraryShow>| -> Option<String> {
        let mut folders: Vec<&str> = found.iter().map(|s| s.folder.as_str()).collect();
        folders.dedup();
        match folders.as_slice() {
            [one] => Some(one.to_string()),
            _ => None,
        }
    };
    if let Some(id) = anilist {
        let by_id: Vec<&LibraryShow> = shows.iter().copied().filter(|s| s.anilist == Some(id)).collect();
        if !by_id.is_empty() {
            return only(by_id.into_iter().filter(|s| has_season(s)).collect());
        }
    }
    let key = name_key(&crate::library::release_show_name(file));
    if key.chars().count() < 2 {
        return None;
    }
    only(shows.iter().copied().filter(|s| s.names.iter().any(|n| name_key(n) == key) && has_season(s)).collect())
}

#[derive(Default)]
pub struct Torrents {
    pub engine: Option<Arc<torrent::Engine>>,
    pub net: Net,
    pub statuses: Vec<torrent::Status>,
    files: HashMap<String, FileRef>,
    /// The running "get details" step, to cancel it.
    pub resolving: Option<Arc<AtomicBool>>,
    pub pick: Option<Pick>,
    /// The page's status line: (text, warning).
    pub status: Option<(String, bool)>,
    /// Torrents whose file list is open on the page.
    pub open: HashSet<usize>,
    /// Interfaces to offer (refreshed every few seconds).
    pub adapters: Vec<torrent::net::Adapter>,
    /// The network dropdown's values, in the order last shown.
    pub net_values: Vec<String>,
    /// Port forwarding: the port the VPN forwards, or why there is none.
    pub forwarded: Option<Result<u16, String>>,
}

/// Asks the VPN behind `interface` to forward a port (Proton's NAT-PMP).
/// Only for Proton adapters: other VPNs do it their own way, if at all.
pub fn forward_port(interface: &str) -> Option<Result<u16, String>> {
    let a = torrent::net::find(interface)?;
    if !a.name.to_lowercase().contains("proton") && !a.description.to_lowercase().contains("proton") {
        return None;
    }
    let local = *a.v4.first()?;
    let gateway = a.gateway.unwrap_or(torrent::natpmp::PROTON_GATEWAY);
    Some(torrent::natpmp::proton(gateway, local).map_err(|e| format!("{e:#}")))
}

/// Whether a file that wasn't chosen is a torrent's leftover, not one you had
/// before: rqbit makes its files sparse, and older ones could be empty.
pub fn made_by_a_torrent(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    const SPARSE: u32 = 0x200;
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && (m.len() == 0 || m.file_attributes() & SPARSE != 0))
}

fn key(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

impl Torrents {
    /// New statuses from the engine; rebuilds the file map.
    pub fn update(&mut self, statuses: Vec<torrent::Status>) {
        self.files.clear();
        for t in &statuses {
            for f in &t.files {
                // One you didn't choose isn't hidden for what nobody knows: it
                // can be an episode you had before.
                let complete = f.len > 0 && (f.done >= f.len || !t.known && !f.wanted);
                self.files.insert(
                    key(&t.folder.join(&f.path)),
                    FileRef { id: t.id, index: f.index, wanted: f.wanted, complete, stream: t.stream },
                );
            }
        }
        self.statuses = statuses;
    }

    pub fn file(&self, path: &str) -> Option<FileRef> {
        self.files.get(&key(Path::new(path))).copied()
    }

    /// The paths of every torrent's files, lower case: none of them, and no
    /// folder they're in, can be renamed (rqbit keeps a torrent's paths).
    pub fn paths(&self) -> Vec<String> {
        self.files.keys().cloned().collect()
    }

    /// A chosen file that isn't complete yet: it plays through the stream.
    /// So does every file of a stream's cache: what is on disk of it can go
    /// while it plays (the cache keeps under its size).
    pub fn streaming(&self, path: &str) -> Option<FileRef> {
        self.file(path).filter(|f| f.stream || (f.wanted && !f.complete))
    }

    /// A torrent's file you didn't choose, unless all of it is there (an
    /// episode you had before).
    pub fn hidden(&self, path: &str) -> bool {
        self.file(path).is_some_and(|f| !f.wanted && !f.complete)
    }

    // ------------------------------------------------------------ page views

    pub fn view(&mut self, p: &TorrentPrefs) -> DlView {
        let (net, tone) = match &self.net {
            Net::Off => match p.interface.as_str() {
                "" => ("Not started. Torrents will use your VPN if one is connected; choose a network to be sure.".to_string(), 2),
                "*" => ("Not started. Torrents will use any network (no VPN).".to_string(), 2),
                n => (format!("Not started. Torrents will use only {n}."), 2),
            },
            Net::NeedsChoice => ("Choose the network torrents may use. No VPN is connected, so VRV won't pick one for you.".to_string(), 3),
            Net::Starting(_) => ("Starting…".to_string(), 0),
            Net::Running(Some(n)) => {
                let ip = self.adapters.iter().find(|a| a.name.eq_ignore_ascii_case(n)).and_then(|a| a.v4.first().map(|v| v.to_string()));
                let fwd = match &self.forwarded {
                    Some(Ok(port)) => format!(" Port {port} is forwarded, so other peers can connect to you."),
                    Some(Err(e)) => format!(" No port forwarding ({e}): downloads work, a little slower."),
                    None => String::new(),
                };
                (format!("Only {n}{} carries torrent traffic. If it disconnects, torrents pause.{fwd}", ip.map(|i| format!(" ({i})")).unwrap_or_default()), 1)
            }
            Net::Running(None) => ("Any network: torrents use your normal connection, without a VPN.".to_string(), 3),
            Net::Waiting(n) => (format!("{n} isn't connected, so torrents are paused. They carry on when it's back."), 3),
            Net::Failed(e) => (format!("Torrents couldn't start: {e}"), 3),
        };
        let mut nets: Vec<Opt> = Vec::new();
        let mut index = -1;
        if p.interface.is_empty() {
            nets.push(Opt { value: SharedString::new(), label: "Choose a network…".into() });
            index = 0;
        }
        for a in &self.adapters {
            if p.interface.eq_ignore_ascii_case(&a.name) {
                index = nets.len() as i32;
            }
            let label = if a.vpn { format!("{} · VPN", a.name) } else { a.name.clone() };
            nets.push(Opt { value: a.name.as_str().into(), label: label.into() });
        }
        if !p.interface.is_empty() && p.interface != "*" && index < 0 {
            // Not in the list: disconnected, or one the list leaves out (the loopback).
            let up = matches!(&self.net, Net::Running(Some(n)) if n.eq_ignore_ascii_case(&p.interface));
            index = nets.len() as i32;
            let label = if up { p.interface.clone() } else { format!("{} (not connected)", p.interface) };
            nets.push(Opt { value: p.interface.as_str().into(), label: label.into() });
        }
        if p.interface == "*" {
            index = nets.len() as i32;
        }
        nets.push(Opt { value: "*".into(), label: "Any network (no VPN)".into() });
        self.net_values = nets.iter().map(|o| o.value.to_string()).collect();
        let (status, warn) = self.status.clone().unwrap_or_default();
        DlView {
            folder: download_dir(p).to_string_lossy().into_owned().into(),
            net: net.into(),
            net_tone: tone,
            nets: ModelRc::new(VecModel::from(nets)),
            net_index: index,
            can_retry: matches!(self.net, Net::Waiting(_) | Net::Failed(_)),
            busy: self.resolving.is_some(),
            status: status.into(),
            warn,
            limit_opts: ModelRc::new(VecModel::from(
                LIMITS.iter().map(|(v, l)| Opt { value: v.to_string().into(), label: (*l).into() }).collect::<Vec<_>>(),
            )),
            up_index: limit_index(p.upload_limit_kib),
            down_index: limit_index(p.download_limit_kib),
            seed: p.seed,
            forward: p.port_forward,
            show_folders: p.show_folders,
            cache_opts: ModelRc::new(VecModel::from(
                CACHE_SIZES.iter().map(|(v, l)| Opt { value: v.to_string().into(), label: (*l).into() }).collect::<Vec<_>>(),
            )),
            cache_index: CACHE_SIZES.iter().enumerate().min_by_key(|(_, (v, _))| v.abs_diff(p.stream_cache_mb)).map(|(i, _)| i as i32).unwrap_or(0),
            ..DlView::default()
        }
    }

    pub fn rows(&self) -> Vec<DlRow> {
        self.statuses
            .iter()
            .filter(|t| !t.stream)
            .map(|t| {
                let pct = if t.total > 0 { (t.done as f64 * 100.0 / t.total as f64) as f32 } else { 0.0 };
                let (state, tone) = match &t.state {
                    torrent::State::Checking => ("Checking files".to_string(), 0),
                    torrent::State::Downloading => (format!("{pct:.0}%"), 0),
                    torrent::State::Seeding => ("Done · sharing".to_string(), 1),
                    torrent::State::Paused if t.finished() => ("Done".to_string(), 1),
                    torrent::State::Paused => ("Paused".to_string(), 2),
                    torrent::State::Error(e) => (format!("Error: {e}"), 3),
                };
                let mut detail = format!("{} of {}", size(t.done), size(t.total));
                if matches!(t.state, torrent::State::Downloading | torrent::State::Seeding) {
                    detail += &format!(" · ↓ {} · ↑ {} · {} peer{}", speed(t.down_bps), speed(t.up_bps), t.peers, if t.peers == 1 { "" } else { "s" });
                }
                if t.uploaded > 0 {
                    detail += &format!(" · shared {}", size(t.uploaded));
                }
                let files: Vec<DlFile> = t
                    .files
                    .iter()
                    .map(|f| DlFile {
                        index: f.index as i32,
                        name: f.path.as_str().into(),
                        size: size(f.len).into(),
                        pct: if f.len > 0 { (f.done as f64 * 100.0 / f.len as f64) as f32 } else { 0.0 },
                        done: f.len > 0 && f.done >= f.len,
                        wanted: f.wanted,
                        video: is_video(&f.path),
                        path: t.folder.join(&f.path).to_string_lossy().into_owned().into(),
                    })
                    .collect();
                let first_video = files.iter().find(|f| f.video && f.wanted).map(|f| f.path.clone()).unwrap_or_default();
                DlRow {
                    id: t.id.0 as i32,
                    name: t.name.as_str().into(),
                    state: state.into(),
                    tone,
                    pct,
                    detail: detail.into(),
                    paused: matches!(t.state, torrent::State::Paused),
                    open: self.open.contains(&t.id.0),
                    has_video: !first_video.is_empty(),
                    first_video,
                    done: t.finished(),
                    files: ModelRc::new(VecModel::from(files)),
                    there: false,
                }
            })
            .collect()
    }

    pub fn pick_view(&self, prefs: &TorrentPrefs) -> DlPick {
        let Some(p) = &self.pick else { return DlPick::default() };
        let files: Vec<DlPickFile> = p
            .listing
            .files
            .iter()
            .zip(&p.on)
            .map(|(f, on)| DlPickFile { index: f.index as i32, name: f.path.as_str().into(), size: size(f.len).into(), video: is_video(&f.path), on: *on })
            .collect();
        let chosen: u64 = p.listing.files.iter().zip(&p.on).filter(|(_, on)| **on).map(|(f, _)| f.len).sum();
        let count = p.on.iter().filter(|o| **o).count() as i32;
        let single = p.listing.files.len() == 1;
        DlPick {
            open: true,
            folder: p.target(prefs).to_string_lossy().into_owned().into(),
            show_folder: p.folder.is_none() && p.show_folder.is_some(),
            name: p.listing.name.as_str().into(),
            total: size(chosen).into(),
            count,
            single,
            files: ModelRc::new(VecModel::from(files)),
            ..DlPick::default()
        }
    }
}

/// Videos first (episode order), then subtitle files, then the rest.
pub fn sort_files(listing: &mut torrent::Listing) {
    let rank = |p: &str| {
        let l = p.to_lowercase();
        if is_video(p) {
            0
        } else if [".ass", ".ssa", ".srt", ".vtt", ".sup"].iter().any(|x| l.ends_with(x)) {
            1
        } else {
            2
        }
    };
    listing.files.sort_by(|a, b| rank(&a.path).cmp(&rank(&b.path)).then_with(|| natural(&a.path.to_lowercase(), &b.path.to_lowercase())));
}

/// "Show - 2" before "Show - 10".
fn natural(a: &str, b: &str) -> std::cmp::Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, _) => return std::cmp::Ordering::Less,
            (_, None) => return std::cmp::Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut n = String::new();
                    while let Some(c) = it.peek().copied().filter(char::is_ascii_digit) {
                        n.push(c);
                        it.next();
                    }
                    n.trim_start_matches('0').to_string()
                };
                let (n1, n2) = (take(&mut x), take(&mut y));
                let o = n1.len().cmp(&n2.len()).then_with(|| n1.cmp(&n2));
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

/// The files to start with: every video (a batch), or the one file.
pub fn default_choice(listing: &torrent::Listing) -> Vec<bool> {
    let any_video = listing.files.iter().any(|f| is_video(&f.path));
    listing.files.iter().map(|f| !any_video || is_video(&f.path)).collect()
}

/// Subtitle files of the same torrent that belong with the chosen videos
/// (same name, or in a subs folder): small, so they come along.
pub fn with_subtitles(listing: &torrent::Listing, on: &[bool]) -> Vec<usize> {
    let stems: Vec<String> = listing
        .files
        .iter()
        .zip(on)
        .filter(|(f, on)| **on && is_video(&f.path))
        .filter_map(|(f, _)| Path::new(&f.path).file_stem().map(|s| s.to_string_lossy().to_lowercase()))
        .collect();
    let mut out: Vec<usize> = listing.files.iter().zip(on).filter(|(_, on)| **on).map(|(f, _)| f.index).collect();
    for f in &listing.files {
        let lower = f.path.to_lowercase();
        let is_sub = [".ass", ".ssa", ".srt", ".vtt", ".sup"].iter().any(|x| lower.ends_with(x));
        if is_sub && !out.contains(&f.index) && stems.iter().any(|s| lower.contains(s.as_str())) {
            out.push(f.index);
        }
    }
    out
}

/// Speed limits offered: KiB/s (0 = none) and their labels.
pub const LIMITS: &[(u32, &str)] = &[
    (0, "No limit"),
    (128, "128 KB/s"),
    (256, "256 KB/s"),
    (512, "512 KB/s"),
    (1024, "1 MB/s"),
    (2048, "2 MB/s"),
    (5120, "5 MB/s"),
    (10240, "10 MB/s"),
    (25600, "25 MB/s"),
];

/// Stream mode's cache sizes offered: MiB and their labels.
pub const CACHE_SIZES: &[(u32, &str)] = &[(1024, "1 GB"), (2048, "2 GB"), (4096, "4 GB"), (8192, "8 GB"), (16384, "16 GB")];

/// The most a stream's cache may hold, in bytes.
pub fn stream_cap(p: &TorrentPrefs) -> u64 {
    u64::from(p.stream_cache_mb.max(256)) << 20
}

/// The offered limit closest to `kib`.
fn limit_index(kib: u32) -> i32 {
    LIMITS.iter().enumerate().min_by_key(|(_, (v, _))| v.abs_diff(kib)).map(|(i, _)| i as i32).unwrap_or(0)
}

pub fn size(b: u64) -> String {
    let b = b as f64;
    if b >= 1e9 {
        format!("{:.2} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.0} MB", b / 1e6)
    } else if b >= 1e3 {
        format!("{:.0} KB", b / 1e3)
    } else {
        format!("{b:.0} B")
    }
}

pub fn speed(bps: u64) -> String {
    let b = bps as f64;
    if b >= 1e6 {
        format!("{:.1} MB/s", b / 1e6)
    } else {
        format!("{:.0} KB/s", b / 1e3)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listing(files: &[&str]) -> torrent::Listing {
        torrent::Listing::for_test(files.iter().enumerate().map(|(i, p)| torrent::FileEntry { index: i, path: p.to_string(), len: 1000 }).collect())
    }

    /// Off the list, a file you didn't choose goes only if a torrent made it.
    #[test]
    fn leftovers_and_files_of_your_own() {
        let dir = std::env::temp_dir().join(format!("vrv-leftovers-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = |n: &str, b: &[u8]| {
            std::fs::write(dir.join(n), b).unwrap();
            dir.join(n)
        };
        let (mine, empty, part) = (f("mine.mkv", b"mine"), f("empty.mkv", b""), f("part.mkv", b"part"));
        assert!(std::process::Command::new("fsutil").args(["sparse", "setflag"]).arg(&part).output().unwrap().status.success());
        assert_eq!((made_by_a_torrent(&mine), made_by_a_torrent(&empty), made_by_a_torrent(&part), made_by_a_torrent(&dir)), (false, true, true, false));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn chooses_videos_and_their_subtitles() {
        let l = listing(&["Show\\Show - 01.mkv", "Show\\Show - 02.mkv", "Show\\Subs\\Show - 01.ass", "Show\\Subs\\Show - 02.ass", "Show\\readme.txt"]);
        let on = default_choice(&l);
        assert_eq!(on, vec![true, true, false, false, false]);
        let only_first = [true, false, false, false, false];
        assert_eq!(with_subtitles(&l, &only_first), vec![0, 2]);
        let single = listing(&["notes.txt"]);
        assert_eq!(default_choice(&single), vec![true]);
    }

    #[test]
    fn videos_first_in_episode_order() {
        let mut l = listing(&["readme.txt", "Subs\\Show - 01.ass", "Show - 10.mkv", "Show - 2.mkv", "Show - 01.mkv"]);
        sort_files(&mut l);
        let order: Vec<&str> = l.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(order, ["Show - 01.mkv", "Show - 2.mkv", "Show - 10.mkv", "Subs\\Show - 01.ass", "readme.txt"]);
        // The torrent's own indexes go along with each file.
        assert_eq!(l.files[0].index, 4);
    }

    fn show(folder: &str, anilist: Option<i64>, names: &[&str], files: &[&str]) -> LibraryShow {
        LibraryShow {
            folder: folder.into(),
            anilist,
            names: names.iter().map(|n| n.to_string()).collect(),
            seasons: files.iter().map(|f| crate::library::season_of(f)).collect(),
        }
    }

    #[test]
    fn episodes_go_to_the_show_you_have() {
        let shows = [
            show(
                "E:\\Tv\\[Judas] Rurouni Kenshin (2023) (Season 01)",
                Some(142877),
                &["Rurouni Kenshin", "Rurouni Kenshin", "Rurouni Kenshin: Meiji Kenkaku Romantan (2023)"],
                &["Rurouni Kenshin - 01.mkv"],
            ),
            show("E:\\Tv\\Frieren", Some(154587), &["Frieren", "Frieren: Beyond Journey’s End", "Sousou no Frieren"], &["Sousou no Frieren - 01.mkv", "Sousou no Frieren - 02.mkv"]),
            // Two seasons, both matched to the first season on AniList.
            show("E:\\Tv\\Call.of.the.Night.S01", Some(141391), &["Call of the Night S01", "Call of the Night", "Yofukashi no Uta"], &["Call.of.the.Night.S01E01.mkv"]),
            show("E:\\Tv\\Call.of.the.Night.S02", Some(141391), &["Call of the Night S02", "Call of the Night", "Yofukashi no Uta"], &["Call.of.the.Night.S02E01.mkv"]),
            show("E:\\Tv\\Unmatched Show", None, &["Unmatched Show"], &["Unmatched Show - 01.mkv"]),
        ];
        let find = |file: &str, id: Option<i64>| show_folder_for(file, id, &shows);
        // By the show's name in the file: the folder's name, or the English or romaji title.
        assert_eq!(find("[SubsPlease] Rurouni Kenshin (2023) - 13 (1080p) [ABCD].mkv", None).as_deref(), Some("E:\\Tv\\[Judas] Rurouni Kenshin (2023) (Season 01)"));
        assert_eq!(find("[SubsPlease] Sousou no Frieren - 05 (1080p).mkv", None).as_deref(), Some("E:\\Tv\\Frieren"));
        assert_eq!(find("Frieren - Beyond Journey's End - 05.mkv", None).as_deref(), Some("E:\\Tv\\Frieren"));
        assert_eq!(find("Unmatched.Show.S01E02.1080p.mkv", None).as_deref(), Some("E:\\Tv\\Unmatched Show"));
        // The show Find searched for comes first, whatever the file's called.
        assert_eq!(find("[Grp] Totally Different Name - 06.mkv", Some(154587)).as_deref(), Some("E:\\Tv\\Frieren"));
        // An id you don't have: by the name.
        assert_eq!(find("[SubsPlease] Sousou no Frieren - 06.mkv", Some(999)).as_deref(), Some("E:\\Tv\\Frieren"));
        // Two folders for one id or name: the file's season picks one, else neither.
        assert_eq!(find("Call.of.the.Night.S02E05.mkv", Some(141391)).as_deref(), Some("E:\\Tv\\Call.of.the.Night.S02"));
        assert_eq!(find("[Grp] Yofukashi no Uta - 05.mkv", None), None);
        assert_eq!(find("[Grp] Yofukashi no Uta - 05.mkv", Some(141391)), None);
        // A season the show doesn't have.
        assert_eq!(find("[Grp] Sousou no Frieren S02E03.mkv", None), None);
        // A show you don't have, or no name to go by.
        assert_eq!(find("[SubsPlease] One Piece - 1100 (1080p).mkv", None), None);
        assert_eq!(find("05.mkv", None), None);
    }

    #[test]
    fn a_show_thats_also_on_the_server() {
        let mut shows = vec![
            show("vrv:\\server\\Tv\\Frieren", Some(154587), &["Frieren"], &["Frieren - 01.mkv"]),
            show("E:\\Tv\\Frieren", Some(154587), &["Frieren"], &["Frieren - 01.mkv"]),
        ];
        assert_eq!(show_folder_for("Frieren - 05.mkv", Some(154587), &shows).as_deref(), Some("E:\\Tv\\Frieren"));
        assert_eq!(show_folder_for("Frieren - 05.mkv", None, &shows).as_deref(), Some("E:\\Tv\\Frieren"));
        // Only there: nothing from here can go in its folder.
        shows.pop();
        assert_eq!(show_folder_for("Frieren - 05.mkv", Some(154587), &shows), None);
    }

    #[test]
    fn folders_inside_folders() {
        assert!(is_under("E:\\Tv\\Show\\Show - 01.mkv", "E:\\Tv"));
        assert!(is_under("e:\\tv\\show\\show - 01.mkv", "E:\\Tv\\"));
        assert!(is_under("E:\\Tv", "E:\\Tv"));
        assert!(is_under("E:/Tv/Show/a.mkv", "E:\\Tv"));
        assert!(!is_under("E:\\Tv2\\Show\\a.mkv", "E:\\Tv"));
        assert!(!is_under("D:\\Tv\\a.mkv", "E:\\Tv"));
        assert!(!is_under("E:\\Tv\\a.mkv", ""));
    }

    #[test]
    fn never_into_a_file_of_yours() {
        let dir = std::env::temp_dir().join(format!("vrv-show-folder-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Show - 01.mkv"), b"mine").unwrap();
        assert!(free_in(&dir, &listing(&["Show - 02.mkv"])));
        assert!(!free_in(&dir, &listing(&["Show - 01.mkv"])));
        assert!(!free_in(&dir.join("missing"), &listing(&["Show - 02.mkv"])));
        // Where the files go: the folder you chose for the torrent, else the
        // show's folder, else its own folder in the download folder.
        let prefs = TorrentPrefs { folder: "D:\\Downloads".into(), ..TorrentPrefs::default() };
        let mut p = Pick { listing: listing(&["[Grp] Show - 02 (1080p).mkv"]), on: vec![true], folder: None, show_folder: Some(dir.clone()), anilist: None };
        assert_eq!(p.target(&prefs), dir);
        p.folder = Some(PathBuf::from("F:\\Elsewhere"));
        assert_eq!(p.target(&prefs), PathBuf::from("F:\\Elsewhere\\Show"));
        p.folder = None;
        p.show_folder = None;
        assert_eq!(p.target(&prefs), PathBuf::from("D:\\Downloads\\Show"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sizes_and_speeds() {
        assert_eq!(size(1_400_000_000), "1.40 GB");
        assert_eq!(size(12_300_000), "12 MB");
        assert_eq!(speed(2_100_000), "2.1 MB/s");
        assert_eq!(speed(300_000), "300 KB/s");
    }
}
