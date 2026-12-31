//! The app: its state, what the window shows, and what each control does.
//! (The earlier WebView build split this between a JavaScript UI and the
//! shell's main.rs, see archive\webview-ui-2026-11-28.zip; here it is one
//! Rust module driving the Slint window.)
use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use serde_json::Value;
use slint::{ComponentHandle, Image, Model, ModelRc, SharedString, Timer, TimerMode, VecModel};
use std::rc::Rc;
use windows::Win32::Foundation::HWND;

use crate::art::{self, ArtCache, Kind};
use crate::delete;
use crate::erase;
use crate::manage::{At, Entry, Ep, Manage};
use crate::far;
use crate::discover;
use crate::find;
use crate::library::{self, Store};
use crate::meta::{self, MetaEvent, MetaStore};
use crate::moved;
use crate::gsync;
use crate::presets::{self, PRESETS};
use crate::rename;
use crate::series;
use crate::there;
use crate::tmdb;
use crate::tmdb_meta;
use crate::torrents::{self, Net};
use crate::video::{VideoEvent, VideoWindow};
use crate::{
    FarView,
    AudioOut, BgView, ChainNode, ChainRow, ChipItem, ContinueCard, ControlsWindow, DiscoverDetail, DiscoverEp, DiscoverGenre, DiscoverRow, DiscoverView, Enh, EpRow, EpisodesHead,
    DeleteChoice, DeleteView, Feature, FindHit, FindView, KV, MainWindow, ManageRow, ManageView, MatchResult, MetaInfo, Opt, RenameLine, RenameShow, RenameView, ShowCard, ShowDetail, Spotlight, SubView, TmdbInfo, TrackItem,
    ServerView, UpdateView,
    VrrView,
};

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Whether the media server is switched on, for the thread that follows it.
static SERVER_ON: AtomicBool = AtomicBool::new(false);

/// The media server's QR code, with the white edge cameras need.
fn qr_image(l: &crate::server::Link) -> slint::Image {
    let (n, dark) = (l.size + 8, l.squares.as_bytes());
    let mut b = slint::SharedPixelBuffer::<slint::Rgb8Pixel>::new(n as u32, n as u32);
    for (i, p) in b.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = ((i % n).wrapping_sub(4), (i / n).wrapping_sub(4));
        let on = x < l.size && y < l.size && dark.get(y * l.size + x) == Some(&b'1');
        let v = if on { 0 } else { 255 };
        *p = slint::Rgb8Pixel { r: v, g: v, b: v };
    }
    slint::Image::from_rgb8(b)
}

/// Runs `f` with the app. A call made while the app is already busy (for
/// example from inside a file dialog's message loop) runs right after.
pub fn with_app(f: impl FnOnce(&mut App) + 'static) {
    APP.with(|cell| match cell.try_borrow_mut() {
        Ok(mut guard) => {
            if let Some(app) = guard.as_mut() {
                f(app);
            }
        }
        Err(_) => Timer::single_shot(Duration::ZERO, move || with_app(f)),
    })
}

/// Files came from outside VRV (shell.rs): read on the UI thread.
pub fn on_shell_request() {
    with_app(|a| a.shell_requests());
}

pub fn on_video_event(e: VideoEvent) {
    with_app(move |a| match e {
        // With the Enhance panel open, a click on the picture closes it
        // (fullscreen hides the top bar's Enhance button); otherwise it pauses.
        VideoEvent::Click => {
            if a.drawer_open {
                a.set_drawer(false);
            } else {
                a.toggle_pause();
            }
        }
        VideoEvent::DoubleClick => a.toggle_fullscreen(None),
        VideoEvent::MouseMove => a.peek_controls(),
        VideoEvent::Wheel(notches) => a.wheel_volume(notches),
    });
}

/// Progress / results from the NVIDIA components installer threads.
pub fn on_nvidia(e: crate::nvidia::NvEvent) {
    with_app(move |a| a.nvidia_event(e));
}

/// A seek-bar preview frame from the preview worker.
pub fn on_preview_frame(generation: u64, slot: i64, frame: Option<crate::preview::Frame>) {
    tlog(&format!("preview frame slot={slot} ok={}", frame.is_some()));
    with_app(move |a| a.preview.frame(generation, slot, frame));
}

pub fn on_art_ready(key: String, buf: Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>>) {
    with_app(move |a| {
        if a.art.finish(key, buf) {
            a.schedule_art_render();
        }
    });
}

fn model<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(v))
}
fn ss(s: impl AsRef<str>) -> SharedString {
    SharedString::from(s.as_ref())
}
fn opts<V: ToString>(items: impl IntoIterator<Item = (V, &'static str)>) -> ModelRc<Opt> {
    model(items.into_iter().map(|(v, l)| Opt { value: ss(v.to_string()), label: ss(l) }).collect())
}

// ---- Settings > Playback > GPU priority -------------------------------------

/// The Select's rows, in order (pages.slint).
const GPU_PREFS: [library::GpuPref; 4] = [library::GpuPref::Auto, library::GpuPref::Normal, library::GpuPref::High, library::GpuPref::Realtime];

fn gpu_index_of(p: library::GpuPref) -> i32 {
    GPU_PREFS.iter().position(|&q| q == p).unwrap_or(2) as i32
}

fn gpu_pref_of(index: i32) -> library::GpuPref {
    usize::try_from(index).ok().and_then(|i| GPU_PREFS.get(i).copied()).unwrap_or_default()
}

/// The class to ask for: with "Automatic" High in a window and Realtime in
/// full screen. Beside a program that records or streams, High at most
/// (src/card.rs).
fn gpu_request(p: library::GpuPref, fullscreen: bool, records: bool) -> player::GpuPriority {
    use library::GpuPref;
    use player::GpuPriority as G;
    match p {
        GpuPref::Normal => G::Normal,
        GpuPref::Auto if fullscreen && !records => G::Realtime,
        GpuPref::Realtime if !records => G::Realtime,
        _ => G::High,
    }
}

fn gpu_help(p: library::GpuPref) -> &'static str {
    match p {
        library::GpuPref::Auto => {
            "High in a window, Realtime in full screen. High while the graphics card is fully loaded or another program records or streams, so that other programs keep running."
        }
        library::GpuPref::Normal => "The same as other programs.",
        library::GpuPref::High => "Ahead of other programs without starving them. VRV’s default.",
        library::GpuPref::Realtime => {
            "Ahead of everything, in a window too. High while the graphics card is fully loaded or another program records or streams, so that the desktop and other programs keep running."
        }
    }
}

fn gpu_class_name(p: Option<player::GpuPriority>) -> &'static str {
    match p {
        Some(player::GpuPriority::Normal) => "Normal",
        Some(player::GpuPriority::High) => "High",
        Some(player::GpuPriority::Realtime) => "Realtime",
        None => "unknown",
    }
}

/// What is in effect, and whether it is a warning. `held`: Realtime would be
/// asked for, but another program records or streams.
fn gpu_note(s: &player::GpuPriorityStatus, held: bool) -> (String, bool) {
    use player::GpuPriorityState as St;
    let now = gpu_class_name(s.actual);
    match s.state {
        St::Pending => ("Takes effect when the next video starts.".into(), false),
        St::Unavailable => ("Windows on this PC doesn’t offer GPU priorities.".into(), true),
        St::Rejected => (format!("Windows refused it; running at {now}."), true),
        St::Applied if held => (format!("Now: {now}. Another program is recording or streaming, and Realtime would slow it down."), false),
        St::Applied if s.overload_capped => (format!("Now: {now}. The graphics card is fully loaded, so Realtime waits until it has had room for 10 seconds."), false),
        St::Applied => (format!("Now: {now}."), false),
    }
}

/// 83 -> "1:23", 3700 -> "1:01:40".
fn fmt_time(t: f64) -> String {
    let t = if t.is_finite() && t > 0.0 { t } else { 0.0 } as u64;
    let (h, m, s) = (t / 3600, (t % 3600) / 60, t % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

/// 1234567 -> "1,234,567".
fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// "2023-09-29" -> "Aired 29 Sep 2023" ("Airs …" for a future date).
fn air_date(ymd: &str, today: &str) -> String {
    let p: Vec<&str> = ymd.split('-').collect();
    let months = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let (Some(y), Some(m), Some(d)) = (p.first(), p.get(1).and_then(|m| m.parse::<usize>().ok()), p.get(2).and_then(|d| d.parse::<u32>().ok())) else {
        return String::new();
    };
    let Some(mon) = months.get(m.wrapping_sub(1)) else { return String::new() };
    format!("{} {d} {mon} {y}", if ymd > today { "Airs" } else { "Aired" })
}

const LANGS: [(&str, &str); 41] = [
    ("en", "English"), ("eng", "English"), ("ja", "Japanese"), ("jpn", "Japanese"), ("es", "Spanish"), ("spa", "Spanish"),
    ("fr", "French"), ("fre", "French"), ("fra", "French"), ("de", "German"), ("ger", "German"), ("deu", "German"),
    ("pt", "Portuguese"), ("por", "Portuguese"), ("it", "Italian"), ("ita", "Italian"), ("ru", "Russian"), ("rus", "Russian"),
    ("zh", "Chinese"), ("chi", "Chinese"), ("zho", "Chinese"), ("ko", "Korean"), ("kor", "Korean"), ("ar", "Arabic"),
    ("ara", "Arabic"), ("hi", "Hindi"), ("hin", "Hindi"), ("pl", "Polish"), ("pol", "Polish"), ("tr", "Turkish"),
    ("tur", "Turkish"), ("th", "Thai"), ("tha", "Thai"), ("vi", "Vietnamese"), ("vie", "Vietnamese"), ("id", "Indonesian"),
    ("ind", "Indonesian"), ("ms", "Malay"), ("may", "Malay"), ("nl", "Dutch"), ("dut", "Dutch"),
];
/// A subtitle track's language as shown on the button ("English").
fn sub_lang(s: &player::Track) -> String {
    if s.embedded { lang_name(&s.language) } else { file_lang(&s.name).unwrap_or_else(|| lang_name(&s.language)) }
}

/// Release groups put a "Signs & Songs" track (on-screen text only, for dub
/// viewers) next to the full one: the last choice when dialogue is wanted.
fn signs_only(t: &player::Track) -> bool {
    let n = t.name.to_lowercase();
    (n.contains("sign") || n.contains("song") || n.contains("forced")) && !n.contains("full") && !n.contains("dialog")
}

/// Tracks that can be the second one: readable, and not the main track.
fn second_choices(subs: &[player::Track], primary: Option<usize>) -> Vec<usize> {
    (0..subs.len()).filter(|&i| subs[i].usable && Some(i) != primary).collect()
}

/// The first of `choices` that `keep` accepts, tracks with dialogue first.
fn first_dialogue(subs: &[player::Track], choices: &[usize], keep: impl Fn(&player::Track) -> bool) -> Option<usize> {
    choices.iter().copied().filter(|&i| keep(&subs[i])).min_by_key(|&i| signs_only(&subs[i]))
}

/// A second track in `want` (a language as the button shows it, "Japanese"),
/// if this file has one: what a new episode gets.
fn second_in(subs: &[player::Track], primary: Option<usize>, want: &str) -> Option<usize> {
    if want.is_empty() {
        return None;
    }
    first_dialogue(subs, &second_choices(subs, primary), |t| sub_lang(t) == want)
}

/// For the switch: the remembered language if this file has it; else a
/// different language from the main track; else any other readable track.
fn second_candidate(subs: &[player::Track], primary: Option<usize>, want: &str) -> Option<usize> {
    let choices = second_choices(subs, primary);
    let main = primary.and_then(|p| subs.get(p)).map(sub_lang).unwrap_or_default();
    second_in(subs, primary, want)
        .or_else(|| first_dialogue(subs, &choices, |t| sub_lang(t) != main))
        .or_else(|| first_dialogue(subs, &choices, |_| true))
}

fn lang_name(code: &str) -> String {
    let c = code.to_ascii_lowercase();
    let find = |k: &str| LANGS.iter().find(|(a, _)| *a == k).map(|(_, n)| n.to_string());
    find(&c)
        .or_else(|| find(c.split('-').next().unwrap_or("")))
        .unwrap_or_else(|| if c.is_empty() || c == "und" { String::new() } else { c.to_uppercase() })
}
/// A codec's short name as people know it: "hevc" -> "HEVC", "h264" -> "H.264".
fn codec_name(short: &str) -> String {
    match short {
        "h264" => "H.264".into(),
        "hevc" => "HEVC".into(),
        "mpeg2video" => "MPEG-2".into(),
        "mpeg4" => "MPEG-4".into(),
        "vc1" => "VC-1".into(),
        "prores" => "ProRes".into(),
        other => other.to_uppercase(),
    }
}
/// Bits per second, short: 4.2 Mb/s, 640 kb/s.
fn bitrate(bps: u64) -> String {
    if bps >= 1_000_000 { format!("{:.1} Mb/s", bps as f64 / 1e6) } else { format!("{} kb/s", (bps + 500) / 1000) }
}
fn chan_name(n: u32) -> String {
    match n {
        0 => String::new(),
        1 => "Mono".into(),
        2 => "Stereo".into(),
        6 => "5.1".into(),
        8 => "7.1".into(),
        n => format!("{n} ch"),
    }
}
/// Language of a subtitle file from its name: "Show - 05.en.srt" -> English.
fn file_lang(name: &str) -> Option<String> {
    let parts: Vec<&str> = name.split('.').collect();
    parts.iter().rev().skip(1).take(2).find_map(|p| {
        let l = lang_name(p);
        (!l.is_empty() && l.chars().any(|c| c.is_lowercase())).then_some(l)
    })
}

/// A track's language as the track lists name it.
fn track_lang(t: &player::Track, sub: bool) -> String {
    if sub { sub_lang(t) } else { lang_name(&t.language) }
}

/// How a picked track is remembered for its show (library::TrackChoice).
fn track_choice(tracks: &[player::Track], i: usize, sub: bool) -> Option<library::TrackChoice> {
    let t = tracks.get(i)?;
    let language = track_lang(t, sub);
    let nth = tracks[..i].iter().filter(|o| track_lang(o, sub) == language).count() as u32;
    Some(library::TrackChoice { off: false, language, name: t.name.clone(), codec: t.codec.clone(), nth, embedded: t.embedded })
}

/// The track in this file that matches a remembered pick: one in the same
/// language and from the same place (inside the video file, or a file
/// beside it), else none; among those the closest by title, then by its
/// place among that language's tracks, then by format.
fn matching_track(c: &library::TrackChoice, tracks: &[player::Track], sub: bool) -> Option<usize> {
    let mut nth = 0u32;
    let mut best: Option<(u32, usize)> = None;
    for (i, t) in tracks.iter().enumerate() {
        if track_lang(t, sub) != c.language {
            continue;
        }
        let place = nth;
        nth += 1;
        if t.embedded != c.embedded {
            continue;
        }
        let mut score = 0;
        if !c.name.trim().is_empty() && t.name.trim().eq_ignore_ascii_case(c.name.trim()) {
            score += 4;
        }
        if place == c.nth {
            score += 2;
        }
        if !c.codec.is_empty() && t.codec.eq_ignore_ascii_case(&c.codec) {
            score += 1;
        }
        if best.is_none_or(|(s, _)| score > s) {
            best = Some((score, i));
        }
    }
    best.map(|(_, i)| i)
}

fn track_title(t: &player::Track, i: usize, kind: &str) -> String {
    // A loaded file: its language (from the name) rather than the whole file name.
    if !t.embedded {
        return match file_lang(&t.name).or_else(|| Some(lang_name(&t.language)).filter(|l| !l.is_empty())) {
            Some(l) => format!("{l} · file"),
            None => t.name.clone(),
        };
    }
    let lang = lang_name(&t.language);
    if !t.name.is_empty() && !lang.is_empty() && !t.name.to_lowercase().contains(&lang.to_lowercase()) {
        return format!("{lang} · {}", t.name);
    }
    if !t.name.is_empty() {
        t.name.clone()
    } else if !lang.is_empty() {
        lang
    } else {
        format!("{kind} {}", i + 1)
    }
}

#[derive(Clone, PartialEq, Debug)]
enum Page {
    Home,
    Library,
    Show(String),
    Discover,
    /// A Discover show's page, by AniList id.
    DiscoverShow(i64),
    /// A film's or a show's page on Discover's Films or TV tab (TMDB).
    TmdbTitle(crate::tmdb::Id),
    Downloads,
    Settings,
}

/// How far you are with a show, in the Library's list.
fn so_far(watched: usize, all: usize, begun: bool) -> String {
    match watched {
        0 if !begun => "Not started".into(),
        w if w == all => format!("Watched · {all} episode{}", if all == 1 { "" } else { "s" }),
        w => format!("{w} of {all}"),
    }
}

fn film_so_far(done: bool, begun: bool) -> String {
    match (done, begun) {
        (true, _) => "Film · Watched",
        (_, true) => "Film · Started",
        _ => "Film",
    }
    .into()
}

/// A show on the Library page, with what its search, sort and filter read.
#[derive(Clone)]
struct LibCard {
    card: ShowCard,
    /// The show's folders (a series has one a season).
    keys: Vec<String>,
    /// Its titles (AniList's and the folders'), lowercase: the search.
    names: String,
    /// When an episode was last watched, and when the newest one came in.
    watched_at: u64,
    added: u64,
    /// AniList's year, 0 when unknown.
    year: i64,
    state: ShowState,
    /// In a Films and TV folder (Settings > Library), not an anime one.
    films_tv: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ShowState {
    NotStarted,
    InProgress,
    Finished,
}

/// How long before `now` a time was, in words: "just now", "5 hours ago",
/// "1 day ago", "3 days ago", "2 weeks ago", "4 months ago" (both seconds
/// since 1970). Elapsed time, not calendar days: it needs no time zone.
fn ago(now: u64, then: u64) -> String {
    let secs = now.saturating_sub(then);
    let (hours, days) = (secs / 3_600, secs / 86_400);
    match days {
        0 if hours == 0 => "just now".into(),
        0 if hours == 1 => "1 hour ago".into(),
        0 => format!("{hours} hours ago"),
        1 => "1 day ago".into(),
        2..=13 => format!("{days} days ago"),
        14..=59 => format!("{} weeks ago", days / 7),
        _ => format!("{} months ago", days / 30),
    }
}

/// Stream mode: an episode playing from a torrent that VRV doesn't keep
/// (torrent::Engine::stream). The torrent fetches into a hidden cache what the
/// player reads next; the cache goes when the player closes, when something
/// else plays, and when VRV ends.
struct StreamPlay {
    id: torrent::Id,
    info_hash: String,
    /// The torrent's name, shown above the episode's.
    name: String,
    /// Its videos in episode order: (file index, path in the cache). The next
    /// one plays next.
    files: Vec<(usize, String)>,
    /// The subtitle files that go with each video, fetched whole when it opens.
    subs: std::collections::HashMap<usize, Vec<usize>>,
    /// The next video's start and end were asked for.
    next_fetched: bool,
}

impl StreamPlay {
    fn has(&self, file: &str) -> bool {
        self.files.iter().any(|(_, p)| p.eq_ignore_ascii_case(file))
    }

    /// The video after `file`: (file index, path).
    fn after(&self, file: &str) -> Option<&(usize, String)> {
        let i = self.files.iter().position(|(_, p)| p.eq_ignore_ascii_case(file))?;
        self.files.get(i + 1)
    }
}

/// The "Rename files" window.
#[derive(Default)]
struct Renamer {
    /// The show it was opened for (its folder); None: the whole library.
    scope: Option<String>,
    plans: Vec<rename::Plan>,
    /// The shows whose list of files is open.
    open: Vec<bool>,
    /// What it is doing, else "".
    busy: &'static str,
    /// Names are changing on disk: the library isn't read meanwhile.
    renaming: bool,
    /// What the last rename or undo did: (text, something couldn't be done).
    result: Option<(String, bool)>,
    /// What Undo would put back (the last rename in the log).
    undo: Option<String>,
}

#[derive(Default)]
struct Tracks {
    audio: Vec<player::Track>,
    audio_sel: Option<i32>,
    subs: Vec<player::Track>,
    sub_sel: Option<usize>,
    /// Second track shown at the same time.
    sub2: Option<usize>,
}

pub struct App {
    ui: slint::Weak<MainWindow>,
    store: Store,
    meta: MetaStore,
    meta_jobs: Sender<meta::Job>,
    meta_error: Option<String>,
    art: ArtCache,
    art_timer: Timer,
    engine: Option<player::Engine>,
    video: Option<VideoWindow>,
    hwnd: Option<HWND>,
    view: library::View,
    runtime: Option<player::RuntimeInfo>,
    page: Page,
    boot_start: Instant,
    booted: bool,
    // playback
    file: Option<String>,
    player_visible: bool,
    resume: Option<f64>,
    resumed: bool,
    last_record: Instant,
    last_save: Instant,
    last_tracks: String,
    settings: Option<player::Settings>,
    show_key: Option<String>,
    show_has_own: bool,
    scope_show: bool,
    scope_for: Option<Option<String>>,
    stats: Option<player::Snapshot>,
    paused: bool,
    volume: f32,
    muted: bool,
    fps_history: VecDeque<f64>,
    /// How many looks at the player in a row it has been playing.
    steady: u32,
    skips: Skips,
    /// The small line of the bar, as it was last told.
    details: Vec<player::Detail>,
    /// The open file failed in the engine (its window stays hidden).
    failed: bool,
    tracks: Tracks,
    sub_offset: i32,
    /// The saved "second track" preference still has to be applied to this file.
    sub2_auto: bool,
    /// Where this file's show keeps its remembered track picks
    /// (Store::show_tracks), and whether they still have to be applied to
    /// this file (subtitles: until the viewer picks, as tracks get listed).
    track_key: Option<String>,
    audio_pick_pending: bool,
    sub_pick_pending: bool,
    /// A toast said the show's pick was used for this file.
    track_pick_told: bool,
    /// Seek-bar preview pictures.
    preview: crate::preview::Preview,
    /// Settings → NVIDIA features, and the timer that watches Downloads.
    nvidia: crate::nvidia::NvidiaSetup,
    nv_timer: Timer,
    drawer_open: bool,
    drawer_tab: &'static str,
    fullscreen: bool,
    controls_hovered: bool,
    /// The fullscreen controls' window (made the first time they show).
    overlay: Option<crate::overlay::Overlay>,
    tick_timer: Timer,
    push_timer: Timer,
    peek_timer: Timer,
    toasts: Vec<(u64, String)>,
    toast_seq: u64,
    /// Since when something has been going on that says so (`say_while`).
    since: [Option<Instant>; 2],
    /// When effects were last asked for: with a film, or a change.
    effects_asked: Option<Instant>,
    // Fix match
    match_key: Option<String>,
    /// The delete dialog, while it's open.
    deleting: Option<Deleting>,
    /// Settings > Library > Manage library, while it's open; what a worker
    /// brings for an earlier look at it doesn't count.
    managing: Option<Manage>,
    manage_seq: u64,
    /// Counts its openings: a slow look at the disk may end after it closed.
    delete_seq: u64,
    match_results: Vec<Value>,
    match_status: (String, bool),
    /// Where Fix match searches: AniList or TMDB.
    match_source: meta::Source,
    placement: Option<library::WindowPlacement>,
    shut_down: bool,
    // The Library page: its cards (render_library) and its search text.
    lib_cards: Vec<LibCard>,
    /// The Library's list as it's shown (its rows stay where they are when
    /// only something in them changes), and the shows' folders in each row.
    lib_rows: Rc<VecModel<ShowCard>>,
    lib_keys: Vec<Vec<String>>,
    /// The show the Library showed last.
    lib_show: String,
    lib_query: String,
    // G-SYNC (src/gsync.rs), asked on threads of its own: the driver can stall.
    /// What it said about each screen, and when it was asked, for which one.
    gsync_screens: Vec<gsync::Screen>,
    gsync_asked: Option<(isize, Instant)>,
    /// Since when it has been wanted without running.
    gsync_waits: Option<Instant>,
    /// Whether VRV may use it in a window. None: not read yet.
    gsync_permit: Option<Result<gsync::Permit, gsync::No>>,
    gsync_busy: bool,
    /// What came of the last change, and its tone.
    gsync_said: Option<(String, i32)>,
    // audio outputs, refreshed when the Audio & subs tab is drawn
    audio_devices: Vec<player::AudioDevice>,
    audio_seen: Option<String>,
    /// The screen and the PC are kept awake while a video plays.
    awake: crate::awake::Awake,
    /// How busy the graphics card is and whether someone records, while
    /// Realtime is wanted; and what the engine was told of it last.
    card: crate::card::Watch,
    card_told: bool,
    card_records: bool,
    /// The processor and the graphics card, while the stats are shown.
    sensors: crate::sensors::Watch,
    /// Last GPU priority state shown in Settings (its revision).
    gpu_shown: Option<u64>,
    // chapters of the playing file (raw from the file, classified once its length is known)
    chapters_raw: Option<Vec<player::Chapter>>,
    chapters: Vec<crate::chapters::Chapter>,
    chapter_now: Option<usize>,
    upnext_shown: bool,
    /// You cancelled the card for this file: don't show it again when it ends.
    upnext_dismissed: bool,
    upnext_count: i32,
    upnext_timer: Timer,
    prefetched: Option<String>,
    rate: f64,
    shot_waiting: Option<String>,
    // the monitor the window is on: (monitor handle, width, height, HDR on)
    screen: Option<crate::display::Screen>,
    /// Torrents: the engine, the Downloads page, which files are torrent files.
    torrents: torrents::Torrents,
    /// A link to add once the torrent engine runs.
    torrent_pending: Option<String>,
    /// The connected server's downloads (Downloads > Download to).
    there: there::There,
    /// What the next link was looked for as, for the server.
    torrent_aim: Option<(String, there::Aim)>,
    /// The last link added, to add it again elsewhere.
    dl_from: Option<(String, Option<crate::discover::Intent>, there::Aim)>,
    /// A file clicked while torrents were starting: played once they run.
    torrent_play_pending: Option<String>,
    /// Cancels the opening episode's "get its start from the torrent" step.
    torrent_prepare: Option<Arc<AtomicBool>>,
    /// One engine start or stop at a time (they share rqbit's saved state).
    torrent_lock: Arc<Mutex<()>>,
    torrent_ticks: u32,
    /// Which files the torrents hold, last time the library was drawn.
    torrent_files_seen: Vec<(String, bool)>,
    /// Stream mode: what plays from a torrent without being kept.
    stream: Option<StreamPlay>,
    /// A trim of the stream's cache is running (one at a time).
    stream_trimming: bool,
    /// The seek bar shows a torrent file's fetched parts.
    fetched_shown: bool,
    /// Search plugins (Lua files in <data dir>\plugins) and the last search.
    finder: crate::finder::Finder,
    /// Watches the library folders while VRV is open (Settings → Library).
    watcher: Option<crate::watch::Watcher>,
    /// The Discover tab (AniList rows, searches, show pages).
    discover: crate::discover::Discover,
    /// Counts filter changes: a search waits 400 ms and goes only if this is
    /// still its number (several genres ticked in a row make one request).
    discover_wait: u64,
    /// Discover's Films and TV tabs (TMDB): lists, searches, title pages.
    tmdb: crate::tmdb::Tmdb,
    tmdb_jobs: Sender<crate::tmdb::Job>,
    /// Films and TV folders' show info (tmdb_meta.rs), on a thread of its
    /// own; folders whose lookup failed, and when (tried again after RETRY).
    tmdb_lib_jobs: Sender<crate::tmdb_meta::Job>,
    /// Where the info of folders without a pick of their own comes from when
    /// others of their show have one (find_sources).
    sources: HashMap<String, meta::Source>,
    /// What each show's folder and files say it is (find.rs).
    wanted: HashMap<String, find::Wanted>,
    tmdb_lib_failed: HashMap<String, u64>,
    /// Twice a day: TMDB info past its age goes, and is read again.
    tmdb_lib_timer: Timer,
    /// The Discover tab on screen: None for Anime (AniList), else Films or TV.
    discover_kind: Option<crate::tmdb::Kind>,
    /// Settings > Show info: what the last TMDB key check said (text,
    /// warning), and the key being checked (saved if TMDB takes it).
    tmdb_note: Option<(String, bool)>,
    tmdb_checking: Option<String>,
    /// Find: the torrent search window for a Discover show.
    find: Option<crate::discover::Find>,
    /// What to do with the torrent Find added once its details come: the
    /// link it is for, the episode, play or not.
    torrent_intent: Option<(String, crate::discover::Intent)>,
    /// Settings > Updates.
    updater: crate::update::Updater,
    /// Settings > Media server: what it said last (None: it doesn't run),
    /// since when it was switched on, and the QR code shown (with how many
    /// devices were signed in then, and until when it works).
    server: Option<crate::server::State>,
    server_since: Instant,
    server_error: Option<String>,
    server_code: Option<(crate::server::Link, usize, Instant)>,
    /// Settings > Appearance: a picture is being read; why the last one
    /// couldn't be.
    bg_busy: bool,
    bg_error: Option<String>,
    /// ...and the winter look.
    winter: crate::winter::Winter,
    /// The "Rename files" window, while it is open.
    renamer: Option<Renamer>,
    /// Counts its plans: one worked out for an earlier look is dropped.
    rename_seq: u64,
    /// What was renamed here (someone may still say the old names), and on
    /// the media server's pages with when it said so last.
    renamed_here: rename::Told,
    renamed_there: (Option<std::time::SystemTime>, rename::Told),
    /// Bumped by every folder change; a re-read waits until they stop.
    library_changes: u64,
    /// What was in the library folders when they were last read.
    disk: library::Disk,
    reading: Reading,
    far: Far,
}

/// The server VRV is connected to (Settings > Connect to a server, far.rs).
#[derive(Default)]
struct Far {
    state: far::State,
    /// An address and a password were typed: it's being asked.
    asking: bool,
    disk: library::Disk,
    /// The videos' ids there, by their paths here.
    ids: HashMap<String, String>,
    /// The shows', by theirs.
    shows: HashMap<String, String>,
    /// The pictures from shows' own folders, by the shows' paths.
    posters: HashMap<String, PathBuf>,
    /// What plays from there.
    open: Option<(String, far::Opened)>,
    told: Option<Instant>,
    /// Where it's opened again, and where that was done last.
    from: Option<f64>,
    again: Option<(String, f64)>,
    /// The library's that was kept from last time.
    mark: String,
}

/// Reading the library folders: it happens on a thread of its own, since a
/// drive can sleep, or be busy.
#[derive(Default)]
struct Reading {
    on: bool,
    /// Asked for while it was on: once more after it.
    again: bool,
    /// Counts what VRV changed in the folders itself, and readings the window
    /// waited for: one that began before that is out of date.
    turn: u64,
    /// You asked for it: say what was found, and that it's going on when it
    /// takes a while.
    told: Option<Told>,
}

#[derive(Clone, Copy, PartialEq)]
enum Told {
    /// Settings > Library > Rescan now.
    Checked,
    /// A folder was added.
    Added,
}

/// What VRV keeps by a path moves to where that is `now`, after files were
/// renamed here or on the media server's pages: how far they were watched, a
/// show's own settings and tracks, its match. `titles`: the episodes' titles
/// that only the old names had. True when something moved.
fn go_along(store: &mut Store, meta: &mut MetaStore, now: &dyn Fn(&str) -> Option<String>, titles: Vec<(String, String)>) -> bool {
    let better = |new: &meta::ShowMeta, had: &meta::ShowMeta| !had.manual && (new.manual || new.is_matched() && !had.is_matched());
    let any = [rename::rekey(&mut store.progress, now, &|new, had| new.updated > had.updated), rename::rekey(&mut store.show_settings, now, &|_, _| true), rename::rekey(&mut store.show_tracks, now, &|_, _| true)].contains(&true);
    let info = [rename::rekey(&mut meta.shows, now, &better), rename::keep_titles(&mut meta.titles, now, titles)].contains(&true);
    if any {
        store.save();
    }
    if info {
        meta.save();
    }
    any || info
}

/// What VRV remembers of videos that were moved or renamed outside VRV goes
/// along to where they are now (moved.rs). `files`: the library's videos.
fn follow(store: &mut Store, shows: &mut std::collections::BTreeMap<String, meta::ShowMeta>, titles: &mut std::collections::BTreeMap<String, String>, files: &[String]) -> moved::Moves {
    let mut all = moved::Moves::default();
    // A show that came along can be what tells where another folder's is.
    for _ in 0..3 {
        let m = follow_once(store, shows, titles, files);
        if m == moved::Moves::default() {
            break;
        }
        all.files.extend(m.files);
        all.shows.extend(m.shows);
    }
    all
}

fn follow_once(store: &mut Store, shows: &mut std::collections::BTreeMap<String, meta::ShowMeta>, titles: &mut std::collections::BTreeMap<String, String>, files: &[String]) -> moved::Moves {
    // What's on the server isn't on this PC's drives, and never was.
    let here: Vec<String> = files.iter().filter(|f| !far::is_far(f)).cloned().collect();
    let files = here.as_slice();
    // A file whose title is all that's known of it goes along, too.
    let mut known = store.progress.clone();
    known.retain(|f, _| !far::is_far(f));
    for f in titles.keys().filter(|f| !far::is_far(f)) {
        known.entry(f.clone()).or_default();
    }
    let mut noted: Vec<String> = store.show_settings.keys().chain(store.show_tracks.keys()).chain(shows.keys()).filter(|k| !far::is_far(k)).cloned().collect();
    noted.sort_unstable();
    noted.dedup();
    // Your Fix match pick is worth more than what VRV matched by itself, and
    // a search that found nothing is worth nothing.
    let better = |shows: &std::collections::BTreeMap<String, meta::ShowMeta>, a: &str, b: &str| match (shows.get(a), shows.get(b)) {
        (Some(x), Some(y)) => !y.manual && (x.manual || x.is_matched() && !y.is_matched()),
        (Some(x), None) => x.manual || x.is_matched(),
        _ => false,
    };
    let found = {
        let title = |k: &str| {
            let m = shows.get(k).filter(|m| m.is_matched())?;
            m.tmdb.as_ref().map(|t| t.tmdb_id().key()).or(m.id.map(|n| n.to_string()))
        };
        moved::find(&moved::Library {
            files,
            progress: &known,
            shows: &noted,
            same_title: &|a, b| title(a).is_some_and(|t| title(b) == Some(t)),
            useful: &|a, b| {
                let lacks = |has: &dyn Fn(&str) -> bool| has(a) && !has(b);
                lacks(&|k| store.show_settings.contains_key(k)) || lacks(&|k| store.show_tracks.contains_key(k)) || better(shows, a, b)
            },
            there: &moved::on_disk(),
        })
    };
    moved::carry(&mut store.progress, &found.files);
    moved::carry(titles, &found.files);
    moved::carry(&mut store.show_settings, &found.shows);
    moved::carry(&mut store.show_tracks, &found.shows);
    for m in &found.shows {
        if better(shows, &m.from, &m.to) {
            shows.remove(&m.to);
        }
    }
    moved::carry(shows, &found.shows);
    // From an anime folder into one of films and TV, or the other way round:
    // its match stays what it was, as if you had picked it.
    for m in &found.shows {
        let films = library::root_of(&store.folders, &m.to).is_some_and(|r| store.library.is_films_tv(r));
        let kind = if films { meta::Source::Tmdb } else { meta::Source::Anilist };
        if let Some(x) = shows.get_mut(&m.to).filter(|x| x.is_matched() && x.source != kind) {
            x.manual = true;
        }
    }
    found
}

/// The delete dialog.
#[derive(Default)]
struct Deleting {
    /// The page it was opened on.
    key: String,
    title: String,
    /// The season, when there are others, and the whole show.
    choices: Vec<Doomed>,
    index: usize,
    busy: &'static str,
    /// It's being deleted.
    going: bool,
    error: String,
    /// On the server's disks: the show's id there, and its own words.
    far: Option<(String, far::Doomed)>,
    /// Only this file of it.
    one: Option<String>,
}

impl Deleting {
    fn len(&self) -> usize {
        self.far.as_ref().map_or(self.choices.len(), |f| f.1.choices.len())
    }
}

/// Deletes files on this PC for good, unless they aren't what was shown any
/// more. Its torrents let go first: one of nothing else leaves the list,
/// another one does without these files.
fn erase_here(engine: Option<&torrent::Engine>, sharing: &[torrent::Status], videos: &[String], folders: &[String], roots: &[String], plan: &delete::Plan) -> Result<(), String> {
    if delete::plan(videos, folders, roots) != *plan {
        return Err("Something changed in there since you looked. Have a look at it again.".into());
    }
    for t in sharing {
        let mine = |f: &torrent::FileStatus| videos.iter().any(|x| library::same_path(x, &t.folder.join(&f.path).to_string_lossy()));
        let left: Vec<usize> = t.files.iter().filter(|f| f.wanted && !mine(f)).map(|f| f.index).collect();
        let more = t.files.iter().any(|f| f.wanted && !mine(f) && torrents::is_video(&f.path));
        let Some(e) = engine else { continue };
        let r = if more { e.set_files(t.id, &left) } else { e.remove(t.id, false) };
        if let Err(e) = r {
            tlog(&format!("delete: {}: {e:#}", t.name));
        }
    }
    let paths: Vec<PathBuf> = plan.paths.iter().map(|p| p.0.clone()).collect();
    erase::delete(&paths).map_err(|e| e.say())
}

/// "2 seasons, 50 episodes and 3 other files (ass, jpg) · 48.3 GB", and where
/// that is, a line each.
fn what_goes(plan: &delete::Plan, seasons: usize, folders: &[String]) -> (String, String) {
    let count = |n: usize, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
    let seasons = if seasons > 0 { format!("{}, ", count(seasons, "season")) } else { String::new() };
    let others = match (plan.others, plan.kinds.len()) {
        (0, _) => String::new(),
        (n, 0) => format!(" and {}", count(n, "other file")),
        (n, _) => format!(" and {} ({})", count(n, "other file"), plan.kinds.iter().take(3).cloned().collect::<Vec<_>>().join(", ")),
    };
    let mut places: Vec<String> = Vec::new();
    for (p, _) in &plan.paths {
        // A folder that goes whole, or videos and what's named after them.
        let whole = folders.iter().any(|f| Path::new(f).starts_with(p));
        let place = if whole { p.display().to_string() } else { format!("files in {}", p.parent().unwrap_or(Path::new("")).display()) };
        if !places.contains(&place) {
            places.push(place);
        }
    }
    let more = places.len().saturating_sub(3);
    places.truncate(3);
    if more > 0 {
        places.push(format!("and {more} more"));
    }
    (format!("{seasons}{}{others} · {}", count(plan.videos, "video"), torrents::size(plan.bytes())), places.join("\n"))
}

/// "2 shows and 3 episodes", "1 show", "3 episodes".
fn shows_and_episodes(shows: usize, episodes: usize) -> String {
    let count = |n: usize, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
    match (shows, episodes) {
        (n, 0) => count(n, "show"),
        (0, n) => count(n, "episode"),
        (a, b) => format!("{} and {}", count(a, "show"), count(b, "episode")),
    }
}

/// Why the server didn't delete something.
fn not_deleted(e: &far::Trouble, name: &str) -> String {
    match e {
        far::Trouble::Old => format!("{name} can’t delete from here yet: update VRV on that PC first."),
        e => e.say(name),
    }
}

/// What can be deleted, and what's known about that.
#[derive(Clone, Default)]
struct Doomed {
    label: String,
    whole: bool,
    /// How many, when there are several.
    seasons: usize,
    videos: Vec<String>,
    folders: Vec<String>,
    plan: delete::Plan,
}

/// How long all renames together wait for files that something has open.
const RENAME_PATIENCE: Duration = Duration::from_secs(5);

/// "2 folders and 62 files", "1 folder", "12 files".
fn rename_count(folders: usize, files: usize) -> String {
    let part = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
    match (folders, files) {
        (0, n) => part(n, "file"),
        (n, 0) => part(n, "folder"),
        (a, b) => format!("{} and {}", part(a, "folder"), part(b, "file")),
    }
}

/// At start: VRV was closed while it renamed or put names back. What it keeps
/// of those files moves to the names that did change.
fn rename_recover(store: &mut Store, meta: &mut MetaStore, data_dir: &Path) {
    if rename::sort_out(data_dir).is_some() {
        let told = rename::Told::read(data_dir);
        go_along(store, meta, &|p| told.now(p), told.titles());
    }
}

/// Starts the app and runs until the window closes.
pub fn run() {
    let data_dir = library::data_dir();
    // Files from Explorer ("Open with", a double click) or typed after the
    // program's name. When a VRV with this data folder is already open, it
    // takes them and this one ends here (shell.rs).
    let Some(_instance) = crate::shell::claim(&data_dir, crate::shell::files_from_args()) else { return };
    unsafe {
        // File dialogs want a thread of this kind.
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
    }
    let logs = data_dir.join("logs");
    let _ = std::fs::create_dir_all(&logs);
    // A second VRV (or one that is still closing) keeps the file for itself:
    // then this one writes to one with its number.
    if player::open_log(&logs.join("engine.log").to_string_lossy()).is_err() {
        let _ = player::open_log(&logs.join(format!("engine-{}.log", std::process::id())).to_string_lossy());
    }

    // The fullscreen controls' window needs winit attributes of its own
    // (src/overlay.rs); every other window is left as Slint makes it.
    if let Err(e) = slint::BackendSelector::new()
        .backend_name("winit".into())
        .with_winit_window_attributes_hook(crate::overlay::window_attributes)
        .select()
    {
        tlog(&format!("backend: {e}"));
    }
    let ui = MainWindow::new().expect("main window");
    crate::shell::accept_drops(ui.window());
    let store = Store::load();
    let placement = store.ui.window;
    if let Some(p) = placement {
        if on_a_monitor(&p) && p.width >= 640 && p.height >= 400 {
            ui.window().set_position(slint::PhysicalPosition::new(p.x, p.y));
            ui.window().set_size(slint::PhysicalSize::new(p.width, p.height));
        }
    }
    let mut store = store;
    let mut meta_store = MetaStore::load(&data_dir);
    rename_recover(&mut store, &mut meta_store, &data_dir);
    // TMDB info and pictures past their age (VRV wasn't open for months)
    // go before anything shows them; they're read again.
    if crate::tmdb_meta::purge(&mut meta_store, library::now()) {
        meta_store.save();
    }
    let meta_jobs = meta::spawn_worker(meta_store.cache_dir.clone(), |e: MetaEvent| {
        let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.on_meta(e)));
    });
    let tmdb_lib_jobs = crate::tmdb_meta::spawn_worker(meta_store.cache_dir.clone(), |e: MetaEvent| {
        let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.on_meta(e)));
    });
    let tmdb_jobs = crate::tmdb::spawn_worker(|answer: crate::tmdb::Answer| {
        let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.on_tmdb(answer)));
    });
    set_static_options(&ui);
    wire(&ui);
    ui.window().on_close_requested(|| {
        // While a rename is under way the window stays: closing VRV would
        // stop it halfway. (If it does get stopped, the next start sorts it
        // out: see rename_recover.)
        let renaming = std::rc::Rc::new(std::cell::Cell::new(false));
        let seen = renaming.clone();
        with_app(move |a| {
            if a.renamer.as_ref().is_some_and(|r| r.renaming) {
                seen.set(true);
                a.toast("VRV closes when the rename is done: close it again then");
            } else {
                a.shutdown();
            }
        });
        if renaming.get() { slint::CloseRequestResponse::KeepWindowShown } else { slint::CloseRequestResponse::HideWindow }
    });
    let (volume, muted) = (store.ui.volume, store.ui.muted);
    let finder = crate::finder::Finder::new(store.torrents.search_plugin.clone());
    APP.with(|cell| {
        *cell.borrow_mut() = Some(App {
            ui: ui.as_weak(),
            store,
            meta: meta_store,
            meta_jobs,
            meta_error: None,
            art: ArtCache::new(),
            art_timer: Timer::default(),
            engine: None,
            video: None,
            hwnd: None,
            view: library::View::default(),
            runtime: None,
            page: Page::Home,
            boot_start: Instant::now(),
            booted: false,
            file: None,
            player_visible: false,
            resume: None,
            resumed: false,
            last_record: Instant::now(),
            last_save: Instant::now(),
            last_tracks: String::new(),
            settings: None,
            show_key: None,
            show_has_own: false,
            scope_show: false,
            scope_for: None,
            stats: None,
            paused: false,
            volume,
            muted,
            fps_history: VecDeque::new(),
            steady: 0,
            skips: Skips::default(),
            details: Vec::new(),
            failed: false,
            tracks: Tracks::default(),
            sub_offset: 0,
            sub2_auto: false,
            track_key: None,
            audio_pick_pending: false,
            sub_pick_pending: false,
            track_pick_told: false,
            preview: Default::default(),
            nvidia: crate::nvidia::NvidiaSetup::new(library::data_dir().join("downloads")),
            nv_timer: Timer::default(),
            drawer_open: false,
            drawer_tab: "picture",
            fullscreen: false,
            controls_hovered: false,
            overlay: None,
            tick_timer: Timer::default(),
            push_timer: Timer::default(),
            peek_timer: Timer::default(),
            toasts: Vec::new(),
            // The first few are for messages that stay (`say_while`).
            toast_seq: 9,
            since: [None; 2],
            effects_asked: None,
            match_key: None,
            deleting: None,
            managing: None,
            manage_seq: 0,
            delete_seq: 0,
            match_results: Vec::new(),
            match_status: (String::new(), false),
            match_source: meta::Source::Anilist,
            placement,
            shut_down: false,
            lib_cards: Vec::new(),
            lib_rows: Rc::default(),
            lib_keys: Vec::new(),
            lib_show: String::new(),
            lib_query: String::new(),
            gsync_screens: Vec::new(),
            gsync_asked: None,
            gsync_waits: None,
            gsync_permit: None,
            gsync_busy: false,
            gsync_said: None,
            audio_devices: Vec::new(),
            audio_seen: None,
            awake: Default::default(),
            card: Default::default(),
            card_told: false,
            card_records: false,
            sensors: Default::default(),
            gpu_shown: None,
            chapters_raw: None,
            chapters: Vec::new(),
            chapter_now: None,
            upnext_shown: false,
            upnext_dismissed: false,
            upnext_count: -1,
            upnext_timer: Timer::default(),
            prefetched: None,
            rate: 1.0,
            shot_waiting: None,
            screen: None,
            torrents: Default::default(),
            torrent_pending: None,
            there: Default::default(),
            torrent_aim: None,
            dl_from: None,
            torrent_play_pending: None,
            torrent_prepare: None,
            torrent_lock: Arc::new(Mutex::new(())),
            torrent_ticks: 0,
            torrent_files_seen: Vec::new(),
            stream: None,
            stream_trimming: false,
            fetched_shown: false,
            finder,
            watcher: None,
            library_changes: 0,
            disk: Default::default(),
            reading: Default::default(),
            far: Far::default(),
            discover: Default::default(),
            discover_wait: 0,
            tmdb: Default::default(),
            tmdb_jobs,
            tmdb_lib_jobs,
            sources: HashMap::new(),
            wanted: HashMap::new(),
            tmdb_lib_failed: HashMap::new(),
            tmdb_lib_timer: Timer::default(),
            discover_kind: None,
            tmdb_note: None,
            tmdb_checking: None,
            find: None,
            torrent_intent: None,
            updater: Default::default(),
            server: None,
            server_since: Instant::now(),
            server_error: None,
            server_code: None,
            bg_busy: false,
            bg_error: None,
            winter: crate::winter::Winter::new(),
            renamer: None,
            rename_seq: 0,
            renamed_here: rename::Told::read(&library::data_dir()),
            renamed_there: Default::default(),
        });
    });
    ui.show().expect("show window");
    // The native window exists once the event loop runs.
    Timer::single_shot(Duration::from_millis(20), || with_app(|a| a.start()));
    let _ = slint::run_event_loop();
    APP.with(|cell| {
        if let Some(a) = cell.borrow_mut().as_mut() {
            a.shutdown();
        }
    });
    // Everything is saved. NVIDIA's parts take seconds to say goodbye, and
    // Windows takes back what they hold anyway: so the program ends here. The
    // log's last lines are written out first, or they are lost.
    let _ = player::flush_log();
    unsafe {
        let _ = windows::Win32::System::Threading::TerminateProcess(windows::Win32::System::Threading::GetCurrentProcess(), 0);
    }
}

/// The window's saved place is on a connected monitor (an unplugged screen
/// must not leave the window off-screen).
fn on_a_monitor(p: &library::WindowPlacement) -> bool {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromPoint};
    let pt = POINT { x: p.x + p.width as i32 / 2, y: p.y + p.height as i32 / 2 };
    !unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONULL) }.is_invalid()
}

fn set_static_options(ui: &MainWindow) {
    ui.set_sr_families(model(presets::FAMILIES.iter().map(|f| Opt { value: ss(f.id), label: ss(f.label) }).collect()));
    ui.set_targets(model(presets::TARGETS.iter().map(|t| Opt { value: ss(t.1), label: ss(t.2) }).collect()));
    ui.set_tier_opts(opts(presets::TIER_NAMES.iter().enumerate().map(|(i, n)| (i, *n))));
    ui.set_level_opts(opts(presets::LEVELS));
    ui.set_fg_methods(model(presets::FG_METHODS.iter().map(|m| Opt { value: ss(format!("{:?}", m.0)), label: ss(m.1) }).collect()));
    ui.set_vfg_qualities(opts(presets::VFG_QUALITIES));
    ui.set_sub_langs(opts(presets::SUB_LANGS));
    ui.set_leveling_opts(opts([(0, "Off"), (1, "Level"), (2, "Night")]));
}

/// Connects every callback of the window to the app.
fn wire(ui: &MainWindow) {
    ui.on_navigate(|p| {
        with_app(move |a| {
            a.navigate(match p.as_str() {
                "library" => Page::Library,
                "discover" => Page::Discover,
                "downloads" => Page::Downloads,
                "settings" => Page::Settings,
                _ => Page::Home,
            })
        })
    });
    ui.on_open_show(|k| with_app(move |a| a.navigate(Page::Show(k.to_string()))));
    ui.on_show_season(|i| with_app(move |a| a.show_season(i)));
    // Rename to AniList names: "" is the whole library, else a show's folder.
    ui.on_manage_open(|| with_app(|a| a.manage_open()));
    ui.on_manage_edited(|q| with_app(move |a| a.manage_do(|m| m.query = q.to_string())));
    ui.on_manage_sorted(|i| with_app(move |a| a.manage_do(|m| m.sort = i)));
    ui.on_manage_toggle(|i| with_app(move |a| a.manage_do(|m| m.toggle(i))));
    ui.on_manage_none(|| with_app(|a| a.manage_do(|m| m.untick())));
    ui.on_manage_opened(|i| with_app(move |a| a.manage_opened(i)));
    ui.on_manage_ask(|on| with_app(move |a| a.manage_ask(on)));
    ui.on_manage_go(|| with_app(|a| a.manage_go()));
    ui.on_manage_close(|| with_app(|a| a.manage_close()));
    ui.on_delete_open(|k| with_app(move |a| a.delete_open(k.to_string())));
    ui.on_delete_episode(|k, f| with_app(move |a| a.delete_episode(k.to_string(), f.to_string())));
    ui.on_delete_pick(|i| with_app(move |a| a.delete_pick(i)));
    ui.on_delete_go(|| with_app(|a| a.delete_go()));
    ui.on_delete_close(|| with_app(|a| a.delete_close()));
    ui.on_rename_open(|k| with_app(move |a| a.rename_open(Some(k.to_string()).filter(|k| !k.is_empty()))));
    ui.on_rename_toggle(|i, on| with_app(move |a| a.rename_toggle(i, on)));
    ui.on_rename_expand(|i| with_app(move |a| a.rename_expand(i)));
    ui.on_rename_all(|on| with_app(move |a| a.rename_all(on)));
    ui.on_rename_apply(|| with_app(|a| a.rename_apply()));
    ui.on_rename_undo(|| with_app(|a| a.rename_undo()));
    ui.on_rename_close(|| with_app(|a| a.rename_close()));
    // Settings > Appearance. The file dialog runs its own message loop.
    ui.on_bg_choose(|| {
        let picked = rfd::FileDialog::new().set_title("Choose a picture for VRV's background").add_filter("Pictures", &crate::background::EXTENSIONS).pick_file();
        if let Some(file) = picked {
            with_app(move |a| a.bg_set(file));
        }
    });
    ui.on_bg_reset(|| with_app(|a| a.bg_reset()));
    ui.on_bg_dim(|v, done| with_app(move |a| a.bg_dim(v, done)));
    ui.on_winter_pick(|v| with_app(move |a| a.winter_pick(&v)));
    ui.global::<crate::Winter>().on_knock(|x, y, w| with_app(move |a| a.winter.knock(x, y, w)));
    ui.on_play(|f| with_app(move |a| a.play(f.as_str())));
    // File dialogs run their own message loop: open them outside the app.
    ui.on_add_folder(|| {
        if let Some(folder) = rfd::FileDialog::new().set_title("Add a folder to your VRV library").pick_folder() {
            with_app(move |a| {
                a.store.add_folder(&folder);
                a.store.save();
                a.reading.told = Some(Told::Added);
                a.refresh_library();
            });
        }
    });
    ui.on_remove_folder(|f| {
        with_app(move |a| {
            a.store.remove_folder(&f);
            a.store.save();
            a.show_library();
            a.refresh_library();
        })
    });
    // Settings > Library: a folder's kind, Anime (AniList) or Films and TV (TMDB).
    ui.on_folder_kind(|f, k| {
        with_app(move |a| {
            a.store.library.set_films_tv(&f, k == 1);
            a.store.save();
            a.show_library();
        })
    });
    ui.on_open_file(|| {
        if let Some(f) = rfd::FileDialog::new().add_filter("Video", library::PLAYS).pick_file() {
            with_app(move |a| a.play(&f.to_string_lossy()));
        }
    });
    // Downloads (torrents)
    ui.on_dl_add(|l| with_app(move |a| a.dl_add(l.to_string())));
    ui.on_dl_open_file(|| {
        if let Some(f) = rfd::FileDialog::new().set_title("Open a .torrent file").add_filter("Torrent", &["torrent"]).pick_file() {
            with_app(move |a| a.dl_add(f.to_string_lossy().into_owned()));
        }
    });
    ui.on_dl_cancel(|| with_app(|a| a.dl_cancel()));
    ui.on_dl_pick_toggle(|i| with_app(move |a| a.dl_pick_toggle(i)));
    ui.on_dl_pick_all(|on| with_app(move |a| a.dl_pick_all(on)));
    ui.on_dl_pick_confirm(|play| with_app(move |a| a.dl_pick_confirm(play)));
    ui.on_dl_pick_stream(|| with_app(|a| a.dl_pick_stream()));
    ui.on_dl_cache(|i| with_app(move |a| a.dl_set_cache(i)));
    ui.on_dl_clear_finished(|| {
        with_app(|a| {
            let done: Vec<i32> = a.torrents.statuses.iter().filter(|t| !t.stream && t.finished()).map(|t| t.id.0 as i32).collect();
            for id in done {
                a.dl_remove(id, false);
            }
            if a.there.items().iter().any(|i| i.finished) {
                a.there_do(String::new(), "clear", 0, None);
            }
        })
    });
    ui.on_dl_pick_folder(|| {
        if let Some(folder) = rfd::FileDialog::new().set_title("Where should this torrent go?").pick_folder() {
            with_app(move |a| {
                if let Some(p) = &mut a.torrents.pick {
                    p.folder = Some(folder);
                }
                a.render_downloads();
            });
        }
    });
    ui.on_dl_pick_cancel(|| {
        with_app(|a| {
            a.dl_pick_drop();
            a.render_downloads();
        })
    });
    ui.on_dl_pick_spot(|i| {
        with_app(move |a| {
            if let Some(p) = &mut a.there.pick {
                p.spot = usize::try_from(i).ok();
            }
            a.render_downloads();
        })
    });
    ui.on_dl_there(|on| with_app(move |a| a.dl_there(on)));
    ui.on_dl_pause(|id| with_app(move |a| a.dl_pause(id, true)));
    ui.on_dl_resume(|id| with_app(move |a| a.dl_pause(id, false)));
    ui.on_dl_remove(|id, delete| with_app(move |a| a.dl_remove(id, delete)));
    ui.on_dl_expand(|id| {
        with_app(move |a| {
            if let Some(hash) = a.there.hash(id).cloned() {
                if !a.there.open.remove(&hash) {
                    a.there.open.insert(hash);
                }
                return a.render_downloads();
            }
            let id = id as usize;
            if !a.torrents.open.remove(&id) {
                a.torrents.open.insert(id);
            }
            a.render_downloads();
        })
    });
    ui.on_dl_want(|id, i| with_app(move |a| a.dl_want(id, i)));
    ui.on_dl_net(|i| with_app(move |a| a.dl_net(i)));
    ui.on_dl_retry(|| with_app(|a| a.torrent_start()));
    ui.on_dl_open_folder(|| with_app(|a| a.dl_open_folder()));
    ui.on_dl_change_folder(|| {
        if let Some(folder) = rfd::FileDialog::new().set_title("Where should torrents download?").pick_folder() {
            with_app(move |a| a.dl_set_folder(folder));
        }
    });
    ui.on_dl_up_limit(|i| with_app(move |a| a.dl_set_limit(true, i)));
    ui.on_dl_down_limit(|i| with_app(move |a| a.dl_set_limit(false, i)));
    ui.on_dl_seed(|on| with_app(move |a| a.dl_set_seed(on)));
    ui.on_dl_show_folders(|on| {
        with_app(move |a| {
            a.store.torrents.show_folders = on;
            a.store.save();
            // A torrent waiting for its files to be chosen follows it too.
            let folder = match a.torrents.pick.as_ref() {
                Some(p) if on => a.show_folder_for(&p.listing, p.anilist),
                _ => None,
            };
            if let Some(p) = a.torrents.pick.as_mut() {
                p.show_folder = folder;
            }
            a.render_downloads();
        })
    });
    ui.on_dl_forward(|on| {
        with_app(move |a| {
            a.store.torrents.port_forward = on;
            a.store.save();
            if !on {
                a.torrents.forwarded = None;
            }
            // Listening moves to (or off) the forwarded port: restart.
            if matches!(a.torrents.net, Net::Running(Some(_))) {
                a.torrent_stop(Net::Off);
                a.torrent_start();
            }
            a.render_downloads();
        })
    });
    ui.on_dl_find(|q| with_app(move |a| a.dl_find(q.to_string())));
    ui.on_dl_plugin(|i| {
        with_app(move |a| {
            a.finder.choose_plugin(i);
            a.keep_plugin_choice();
            a.render_downloads();
        })
    });
    ui.on_dl_category(|i| {
        with_app(move |a| {
            a.finder.choose_category(i);
            a.render_downloads();
        })
    });
    ui.on_dl_get(|l| with_app(move |a| a.dl_add(l.to_string())));
    ui.on_discover_search(|q| with_app(move |a| a.discover_search(q.to_string())));
    ui.on_discover_clear(|| with_app(|a| a.discover_clear()));
    // A card's key: "movie:550" or "tv:1399" from TMDB, an AniList id alone.
    ui.on_discover_open(|k| {
        if let Some(id) = crate::tmdb::Id::parse(&k) {
            with_app(move |a| a.tmdb_title(id));
        } else if let Ok(id) = k.parse::<i64>() {
            with_app(move |a| a.discover_show(id));
        }
    });
    ui.on_discover_kind(|k| with_app(move |a| a.discover_set_kind(crate::tmdb::Kind::parse(&k))));
    ui.on_discover_season(|i| with_app(move |a| a.tmdb_season(i)));
    ui.on_tmdb_key_save(|k| with_app(move |a| a.tmdb_key_save(k.to_string())));
    ui.on_tmdb_key_remove(|| with_app(|a| a.tmdb_key_remove()));
    ui.on_discover_retry(|| with_app(|a| a.discover_retry()));
    ui.on_discover_filter(|kind, i| with_app(move |a| a.discover_filter(kind.as_str(), i)));
    ui.on_discover_year_edited(|t| with_app(move |a| a.discover_year(t.as_str())));
    ui.on_discover_more(|| with_app(|a| a.discover_more()));
    // 0: the whole show (a TMDB show: the season shown; a film: the film).
    ui.on_discover_find(|n| {
        with_app(move |a| {
            let n = u32::try_from(n).ok().filter(|n| *n > 0);
            if matches!(a.page, Page::TmdbTitle(_)) { a.tmdb_find(n) } else { a.find_open(n) }
        })
    });
    ui.on_discover_library(|k| with_app(move |a| a.navigate(Page::Show(k.to_string()))));
    ui.on_find_search(|q| with_app(move |a| a.find_search(q.to_string())));
    ui.on_find_title(|i| with_app(move |a| a.find_title(i)));
    ui.on_find_plugin(|i| with_app(move |a| a.find_plugin(i)));
    ui.on_find_play(|l| with_app(move |a| a.find_get(l.to_string(), true, false)));
    ui.on_find_download(|l| with_app(move |a| a.find_get(l.to_string(), false, false)));
    ui.on_find_stream(|l| with_app(move |a| a.find_get(l.to_string(), true, true)));
    // A result's page comes from the site's answer: only a web address is
    // handed to Windows to open (never a program or a file it might name).
    ui.on_find_page(|p| {
        if search::web_address(&p) {
            crate::display::open_url(&p);
        }
    });
    ui.on_find_plugins_folder(|| {
        let dir = crate::finder::plugins_dir();
        let _ = std::fs::create_dir_all(&dir);
        crate::display::open_url(&dir.to_string_lossy());
    });
    ui.on_find_close(|| with_app(|a| a.find_close()));
    ui.on_dl_page(|p| {
        if search::web_address(&p) {
            crate::display::open_url(&p);
        }
    });
    ui.on_dl_plugins_folder(|| {
        let dir = crate::finder::plugins_dir();
        let _ = std::fs::create_dir_all(&dir);
        crate::display::open_url(&dir.to_string_lossy());
    });
    ui.on_watch_folders_changed(|on| {
        with_app(move |a| {
            a.store.library.watch = on;
            a.store.save();
            a.sync_watcher(false);
            if let Some(ui) = a.ui() {
                ui.set_watch_folders(on);
            }
        })
    });
    ui.on_server_on(|on| with_app(move |a| a.server_switch(on)));
    ui.on_far_join(|address, password| {
        with_app(move |a| {
            if address.trim().is_empty() || password.is_empty() || a.far.asking {
                return;
            }
            a.far.asking = true;
            a.far.state.error.clear();
            a.render_far();
            far::join(address.to_string(), password.to_string());
        })
    });
    ui.on_far_leave(|| with_app(|a| a.far_leave()));
    ui.on_server_open(|| with_app(|a| a.server_open()));
    ui.on_server_code(|| with_app(|a| a.server_new_code()));
    ui.on_server_allow(|code| {
        let code = code.to_string();
        std::thread::spawn(move || {
            let done = crate::server::allow(&code);
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    if let Some(ui) = a.ui().filter(|_| done) {
                        ui.set_server_tv_code(ss(""));
                    }
                    a.toast(if done { "It’s signed in: its screen changes in a moment." } else { "No device shows that code now. Look at its screen again." });
                })
            });
        });
    });
    ui.on_server_keep(|on| {
        with_app(move |a| {
            a.store.server.keep = on;
            a.store.save();
            a.render_server();
        })
    });
    ui.on_server_with_windows(|on| {
        std::thread::spawn(move || {
            crate::server::start_with_windows(on);
            let s = crate::server::state();
            let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.server_told(s)));
        });
    });
    ui.on_update_check(|| with_app(|a| a.update_check(false)));
    ui.on_update_install(|| with_app(|a| a.update_install()));
    ui.on_update_page(|| {
        with_app(|a| {
            let page = a.updater.latest.as_ref().map(|r| r.page.clone()).filter(|p| p.starts_with("https://github.com/"));
            crate::display::open_url(&page.unwrap_or_else(|| crate::update::RELEASES.to_string()));
        })
    });
    ui.on_update_auto(|on| {
        with_app(move |a| {
            a.store.updates.check_at_start = on;
            a.store.save();
            a.render_update();
        })
    });
    ui.on_rescan(|| {
        with_app(|a| {
            a.reading.told = Some(Told::Checked);
            a.refresh_library();
            a.sync_watcher(true);
        })
    });
    ui.on_set_watched(|f, w| {
        with_app(move |a| {
            a.store.set_watched(&f, w);
            a.store.save();
            if let Some(id) = a.far.ids.get(f.as_str()) {
                far::set_watched(id.clone(), w);
            }
            a.show_library();
        })
    });
    ui.on_fix_match(|k| with_app(move |a| a.open_match(k.to_string())));
    ui.on_meta_enabled(|on| {
        with_app(move |a| {
            a.meta.enabled = on;
            a.meta.save();
            a.show_library();
            a.render_meta_status();
        })
    });
    ui.on_meta_refresh(|| {
        with_app(|a| {
            let shows = a.anilist_shows();
            a.meta.refresh_all(&shows, &a.meta_jobs);
            a.tmdb_lib_failed.clear();
            a.tmdb_library_queue(true);
            a.render_meta_status();
            a.toast("Refreshing show info…");
        })
    });
    // player
    ui.on_video_moved(|| with_app(|a| a.place_video()));
    ui.on_player_back(|| with_app(|a| a.close_player()));
    ui.on_chip(|id| with_app(move |a| a.apply_preset(id.as_str())));
    ui.on_enhance(|| with_app(|a| a.enhance()));
    ui.on_play_pause(|| with_app(|a| a.toggle_pause()));
    ui.on_seek_by(|d| with_app(move |a| a.seek_by(d as f64)));
    ui.on_seek_to(|t| {
        with_app(move |a| {
            if let Some(e) = &a.engine {
                let _ = e.seek((t as f64).max(0.0));
            }
        })
    });
    ui.on_next(|| with_app(|a| a.play_next()));
    ui.on_episodes(|| {
        tlog("episodes button");
        with_app(|a| a.toggle_episodes())
    });
    ui.on_tracks(|| with_app(|a| a.open_tracks()));
    ui.on_mute(|| with_app(|a| a.set_volume(a.volume, !a.muted)));
    ui.on_set_volume(|v| with_app(move |a| a.set_volume(v / 100.0, a.muted)));
    ui.on_wheel(|n| with_app(move |a| a.wheel_volume(n)));
    ui.on_toggle_fullscreen(|| with_app(|a| a.toggle_fullscreen(None)));
    ui.on_controls_hover(|h| {
        with_app(move |a| {
            a.controls_hovered = h;
            if a.fullscreen {
                a.peek_controls();
            }
        })
    });
    // drawer
    ui.on_drawer_tab_clicked(|t| {
        tlog(&format!("tab clicked {t}"));
        with_app(move |a| {
            a.drawer_tab = match t.as_str() {
                "episodes" => "episodes",
                "motion" => "motion",
                "audio" => "audio",
                _ => "picture",
            };
            a.render_drawer();
            a.set_drawer(true);
        })
    });
    ui.on_set_bool(|id, v| with_app(move |a| a.field_bool(id.as_str(), v)));
    ui.on_set_str(|id, v| with_app(move |a| a.field_str(id.as_str(), v.as_str())));
    ui.on_set_index(|id, i| with_app(move |a| a.field_index(id.as_str(), i)));
    ui.on_set_num(|id, v| with_app(move |a| a.field_num(id.as_str(), v)));
    ui.on_audio(|stream| {
        with_app(move |a| {
            if let Some(e) = &a.engine {
                let session = e.snapshot().map(|s| s.session_id).unwrap_or(0);
                if e.select_audio_track(session, stream).is_err() {
                    a.toast("Could not switch the audio track");
                } else {
                    a.audio_picked(stream);
                }
            }
            a.send_tracks(true);
        })
    });
    ui.on_sub(|i| with_app(move |a| a.select_sub(i)));
    ui.on_add_sub(|| {
        let start = APP.with(|c| c.try_borrow().ok().and_then(|g| g.as_ref().and_then(|a| a.file.clone())));
        let mut dlg = rfd::FileDialog::new()
            .set_title("Load a subtitle file")
            .add_filter("Subtitles", &["srt", "ass", "ssa", "vtt", "sup", "idx", "sub", "smi", "txt"]);
        if let Some(dir) = start.as_deref().and_then(|f| Path::new(f).parent()) {
            dlg = dlg.set_directory(dir);
        }
        if let Some(f) = dlg.pick_file() {
            with_app(move |a| a.load_subtitle_file(&f));
        }
    });
    ui.on_skip(|| with_app(|a| a.skip()));
    ui.on_rate_click(|| with_app(|a| a.cycle_rate()));
    ui.on_screenshot(|| with_app(|a| a.screenshot()));
    ui.on_sub_smaller(|| with_app(|a| a.sub_size_step(-1)));
    ui.on_sub_bigger(|| with_app(|a| a.sub_size_step(1)));
    ui.on_drawer_close(|| with_app(|a| a.set_drawer(false)));
    ui.on_upnext_play(|| with_app(|a| a.upnext_play()));
    ui.on_upnext_cancel(|| with_app(|a| a.upnext_cancel()));
    ui.on_seek_hover(|t, x, y| with_app(move |a| a.seek_hover(t as f64, x, y)));
    ui.on_nv_setup(|| with_app(|a| a.nv_setup()));
    ui.on_nv_page(|| open_or_log(nvsetup::RTX_SDK_PAGE));
    ui.on_nv_zip(|| {
        let f = rfd::FileDialog::new()
            .set_title("Pick the RTX Video SDK zip you downloaded from NVIDIA")
            .add_filter("RTX Video SDK", &["zip"])
            .set_directory(downloads_dir())
            .pick_file();
        if let Some(f) = f {
            with_app(move |a| a.nv_install_zip(f));
        }
    });
    ui.on_nv_cancel(|| {
        with_app(|a| {
            a.nvidia.cancel();
            a.nv_timer.stop();
            a.render_nvidia();
        })
    });
    ui.on_nv_restart(|| with_app(|a| a.restart_app()));
    // The Library page: its search box, sort menu and filter chips.
    ui.on_library_query_edited(|t| {
        with_app(move |a| {
            a.lib_query = t.to_string();
            a.render_library_grid();
        })
    });
    ui.on_library_sort_changed(|i| {
        with_app(move |a| {
            a.store.ui.library_sort = i.clamp(0, 3) as u32;
            a.store.save();
            a.render_library_grid();
        })
    });
    ui.on_library_filter_changed(|i| {
        with_app(move |a| {
            a.store.ui.library_filter = i.clamp(0, 3) as u32;
            a.store.save();
            a.render_library_grid();
        })
    });
    ui.on_library_kind_changed(|i| {
        with_app(move |a| {
            a.store.ui.library_kind = i.clamp(0, 2) as u32;
            a.store.save();
            a.render_library_grid();
        })
    });
    // The sidebar's search: your shows as you type, and where to look further.
    ui.on_search_edited(|t| with_app(move |a| a.search_hits(t.as_str())));
    ui.on_global_search(|kind, t| with_app(move |a| a.global_search(kind.as_str(), t.trim().to_string())));
    ui.on_stats_toggle(|| with_app(|a| a.toggle_stats()));
    ui.on_stats_bar_changed(|on| with_app(move |a| a.set_stats_bar(on)));
    ui.on_autoplay_changed(|on| {
        with_app(move |a| {
            a.store.playback.autoplay_next = on;
            a.store.save();
            if let Some(ui) = a.ui() {
                ui.set_autoplay(on);
            }
        })
    });
    ui.on_gpu_priority_changed(|i| with_app(move |a| a.set_gpu_priority(i)));
    ui.on_auto_subs_changed(|on| {
        with_app(move |a| {
            a.store.playback.auto_subs = on;
            a.store.save();
            if let Some(ui) = a.ui() {
                ui.set_auto_subs(on);
            }
        })
    });
    ui.on_vrr_allow(|| with_app(|a| a.gsync_change(true)));
    ui.on_vrr_restore(|| with_app(|a| a.gsync_change(false)));
    // Fix match
    ui.on_match_search(|q| with_app(move |a| a.match_search(q.to_string())));
    ui.on_match_choose(|i, id| with_app(move |a| a.match_choose(i, id as i64)));
    ui.on_match_source_changed(|i| with_app(move |a| a.match_source_changed(i)));
    ui.on_match_none(|| with_app(|a| a.match_none()));
    ui.on_match_close(|| with_app(|a| a.close_match()));
    // keyboard
    ui.on_key(|text, modded| {
        let mut used = false;
        APP.with(|cell| {
            if let Ok(mut g) = cell.try_borrow_mut() {
                if let Some(a) = g.as_mut() {
                    used = a.key(text.as_str(), modded);
                }
            }
        });
        used
    });
}

/// The fullscreen controls' window: the same handlers as the controls
/// under the video (wire), then it shows what changed.
fn wire_overlay(b: &ControlsWindow) {
    fn act(f: fn(&mut App)) -> impl Fn() + 'static {
        move || {
            with_app(move |a| {
                f(a);
                a.mirror_overlay();
            })
        }
    }
    b.on_play_pause(act(|a| a.toggle_pause()));
    b.on_seek_by(|d| {
        with_app(move |a| {
            a.seek_by(d as f64);
            a.mirror_overlay();
        })
    });
    b.on_seek_to(|t| {
        with_app(move |a| {
            if let Some(e) = &a.engine {
                let _ = e.seek((t as f64).max(0.0));
            }
        })
    });
    b.on_next(act(|a| a.play_next()));
    b.on_episodes(act(|a| a.toggle_episodes()));
    b.on_enhance(act(|a| a.enhance()));
    b.on_tracks(act(|a| a.open_tracks()));
    b.on_mute(act(|a| a.set_volume(a.volume, !a.muted)));
    b.on_set_volume(|v| {
        with_app(move |a| {
            a.set_volume(v / 100.0, a.muted);
            a.mirror_overlay();
        })
    });
    b.on_fullscreen(|| with_app(|a| a.toggle_fullscreen(None)));
    b.on_skip(act(|a| a.skip()));
    b.on_rate_click(act(|a| a.cycle_rate()));
    b.on_screenshot(act(|a| a.screenshot()));
    b.on_sub_smaller(act(|a| a.sub_size_step(-1)));
    b.on_sub_bigger(act(|a| a.sub_size_step(1)));
    // While the mouse is on the controls they stay (controls_idle looks
    // where the cursor is; a hidden window's hover can be stale).
    b.on_hover(|_| with_app(|a| a.peek_controls()));
    b.on_stirred(|| with_app(|a| a.peek_controls()));
    b.on_wheel(|n| with_app(move |a| a.wheel_volume(n)));
    b.on_seek_hover(|t, x, y| with_app(move |a| a.overlay_seek_hover(t as f64, x, y)));
    crate::shell::accept_drops(b.window());
}

/// Test runs (VRV_TEST_PAGE set) note what happened in <data dir>\test.log.
/// The Downloads folder VRV watches for NVIDIA's SDK zip (VRV_DOWNLOADS_DIR
/// overrides it for test runs).
fn downloads_dir() -> PathBuf {
    std::env::var_os("VRV_DOWNLOADS_DIR").map(PathBuf::from).unwrap_or_else(crate::display::downloads_dir)
}

/// Opens a page in the browser (test runs only log it).
fn open_or_log(url: &str) {
    if std::env::var_os("VRV_TEST_PAGE").is_some() {
        tlog(&format!("would open {url}"));
    } else {
        crate::display::open_url(url);
    }
}

pub(crate) fn tlog(msg: &str) {
    if std::env::var_os("VRV_TEST_PAGE").is_some() {
        use std::io::Write;
        // The metadata worker logs too: one writer at a time, a line a write.
        static ONE: Mutex<()> = Mutex::new(());
        let line = format!("{:?} {msg}\n", std::time::SystemTime::now());
        let _held = ONE.lock();
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(library::data_dir().join("test.log")) {
            let _ = f.write_all(line.as_bytes());
        }
    }
}

fn is_key(text: &str, key: slint::platform::Key) -> bool {
    let c: char = key.into();
    let mut it = text.chars();
    it.next() == Some(c) && it.next().is_none()
}

impl App {
    fn ui(&self) -> Option<MainWindow> {
        self.ui.upgrade()
    }

    // ---------------------------------------------------------------- startup

    fn start(&mut self) {
        let Some(ui) = self.ui() else { return };
        let hwnd = match ui.window().window_handle().window_handle().map(|h| h.as_raw()) {
            Ok(RawWindowHandle::Win32(h)) => Some(HWND(h.hwnd.get() as *mut _)),
            _ => None,
        };
        self.hwnd = hwnd;
        self.video = hwnd.and_then(|h| VideoWindow::create(h).ok());
        self.bg_load();
        self.winter.wire(&ui);
        self.winter_show();
        if self.placement.is_some_and(|p| p.maximized) {
            ui.window().set_maximized(true);
        }
        ui.set_volume(self.volume * 100.0);
        ui.set_muted(self.muted);
        ui.set_autoplay(self.store.playback.autoplay_next);
        #[cfg(feature = "trial")]
        ui.set_test_version(crate::trial::folder().is_some());
        ui.set_player_stats(self.store.ui.player_stats);
        ui.set_stats_bar(self.store.ui.stats_bar);
        ui.set_auto_subs(self.store.playback.auto_subs);
        ui.set_watch_folders(self.store.library.watch);
        self.render_update();
        self.tick_timer.start(TimerMode::Repeated, Duration::from_millis(500), || with_app(|a| a.tick()));
        self.tmdb_lib_timer.start(TimerMode::Repeated, Duration::from_secs(12 * 3600), || with_app(|a| a.tmdb_library_tick()));
        self.boot(1);
    }

    /// Startup steps, one per event-loop turn so the splash animates between them.
    fn boot(&mut self, step: u8) {
        let Some(ui) = self.ui() else { return };
        let next = |n: u8| Timer::single_shot(Duration::from_millis(16), move || with_app(move |a| a.boot(n)));
        match step {
            1 => {
                ui.set_boot_progress(0.15);
                ui.set_boot_status(ss("Loading video engine…"));
                self.start_engine();
                next(2);
            }
            2 => {
                ui.set_boot_progress(0.4);
                ui.set_boot_status(ss("Checking NVIDIA runtimes…"));
                self.runtime = player::runtime_info().ok();
                self.render_features();
                next(3);
            }
            3 => {
                ui.set_boot_progress(0.8);
                ui.set_boot_status(ss("Opening your library…"));
                self.far_last();
                match library::Disk::last(&self.store.folders) {
                    // As it was last time. What changed since shows as soon
                    // as the drives have answered.
                    Some(d) => {
                        self.disk = d;
                        self.show_library();
                        self.refresh_library();
                    }
                    None => self.refresh_library_now(),
                }
                self.render_meta_status();
                next(4);
            }
            _ => {
                ui.set_boot_progress(1.0);
                ui.set_boot_status(ss("Ready"));
                // The entrances take 1.2 s (splash.slint), and VRV is usually
                // ready before that: the splash stays for 1.5 s. Not when a
                // video waits to play (opened from Explorer).
                let intro = if crate::shell::pending() { 0 } else { 1500u64 };
                let ready = self.boot_start.elapsed().as_millis() as u64;
                tlog(&format!("ready after {ready} ms"));
                let wait = intro.saturating_sub(ready).max(200);
                Timer::single_shot(Duration::from_millis(wait), || {
                    with_app(|a| {
                        a.booted = true;
                        if let Some(ui) = a.ui() {
                            ui.set_app_visible(true);
                            ui.set_splash_fading(true);
                            ui.invoke_focus_keys();
                        }
                        a.render_library();
                        // A stream's cache left by a VRV that didn't end
                        // cleanly goes now, also when torrents can't start.
                        torrents::sweep_stream_cache();
                        // Torrents saved from last time carry on.
                        if torrents::has_saved_torrents() {
                            a.torrent_start();
                        }
                        a.far_begin();
                        a.test_hook();
                        // A video from Explorer or the command line, or one
                        // handed over or dropped while VRV was starting.
                        a.shell_requests();
                        Timer::single_shot(Duration::from_millis(800), || with_app(|a| a.prepare_effects()));
                        // Settings > Updates: installers from earlier updates go;
                        // GitHub is asked once VRV has settled.
                        std::thread::spawn(crate::update::clean_downloads);
                        a.server_begin();
                        if a.store.updates.check_at_start && crate::update::current().is_some() && std::env::var_os("VRV_TEST_PAGE").is_none() {
                            Timer::single_shot(Duration::from_secs(8), || with_app(|a| a.update_check(true)));
                        }
                    });
                    Timer::single_shot(Duration::from_millis(420), || with_app(|a| {
                        if let Some(ui) = a.ui() {
                            ui.set_show_splash(false);
                        }
                    }));
                });
            }
        }
    }

    /// The video engine, with everything that is set for all videos.
    fn start_engine(&mut self) {
        if self.video.is_none() {
            self.video = self.hwnd.and_then(|h| VideoWindow::create(h).ok());
        }
        if self.engine.is_none() {
            match player::Engine::new() {
                Ok(e) => self.engine = Some(e),
                Err(e) => self.toast(&format!("Video engine failed to start: {e}")),
            }
        }
        if let Some(e) = &self.engine {
            if let Some(s) = &self.store.global_settings {
                let _ = e.set_settings(&presets::offered(s));
            }
            let _ = e.set_volume(self.volume, self.muted);
            let p = self.store.subtitles.clone();
            let _ = e.set_subtitle_view(p.scale, p.background, p.bottom_margin);
            let _ = e.set_subtitle_language(&p.language);
            // G-SYNC switch, audio device and GPU priority (shared by every file).
            let pb = self.store.playback.clone();
            let _ = player::set_audio_output(&pb.audio_device);
            let _ = player::set_stereo_downmix(pb.stereo_downmix);
            let _ = player::set_audio_leveling(pb.audio_leveling);
        }
        self.push_presentation();
        // Process-wide; Windows applies it once a GPU session exists.
        self.apply_gpu_priority();
    }

    /// For screenshots of each screen: VRV_TEST_PAGE = library | settings |
    /// show (first show) | show-details | match | play:<file> | drawer:<tab>:<file>.
    fn test_hook(&mut self) {
        // VRV_TEST_HOVER=<x>,<y>: the mouse is there from the seventh second on
        // (a window on a hidden desktop is told at once that it left).
        if let Some((x, y)) = std::env::var("VRV_TEST_HOVER").ok().and_then(|v| v.split_once(',').and_then(|(x, y)| Some((x.parse().ok()?, y.parse().ok()?)))) {
            let ui = self.ui.clone();
            Timer::single_shot(std::time::Duration::from_secs(7), move || {
                if let Some(ui) = ui.upgrade() {
                    ui.window().dispatch_event(slint::platform::WindowEvent::PointerMoved { position: slint::LogicalPosition::new(x, y) });
                }
            });
        }
        // VRV_TEST_TORRENT=<magnet, link or .torrent file>: adds it from the
        // Downloads page; VRV_TEST_TORRENT_PEER=<ip:port> gives it a peer to
        // start with (a local seeder) and VRV_TEST_TORRENT_PLAY=1 picks
        // "Download and play", VRV_TEST_TORRENT_STREAM=1 "Stream" (see
        // dl_resolved).
        if let Ok(t) = std::env::var("VRV_TEST_TORRENT") {
            self.navigate(Page::Downloads);
            self.dl_add(t);
        }
        // VRV_TEST_FIND_GET=<magnet, link or .torrent file>: Play in Find on it
        // for episode VRV_TEST_FIND (0: the whole show); VRV_TEST_FIND_DOWNLOAD=1
        // presses Download instead, VRV_TEST_FIND_STREAM=1 Stream;
        // VRV_TEST_FIND_ID=<AniList id> is the show's.
        if let Ok(link) = std::env::var("VRV_TEST_FIND_GET") {
            let episode = std::env::var("VRV_TEST_FIND").ok().and_then(|v| v.parse::<u32>().ok()).filter(|n| *n > 0);
            let id = std::env::var("VRV_TEST_FIND_ID").ok().and_then(|v| v.parse::<i64>().ok()).unwrap_or(0);
            let mut f = discover::Find::new(&discover::Show { id, romaji: "Test".into(), ..Default::default() }, episode);
            // VRV_TEST_FIND_SEASON=<n>: a show's season from TMDB (no AniList id).
            if let Some(s) = std::env::var("VRV_TEST_FIND_SEASON").ok().and_then(|v| v.parse::<u32>().ok()) {
                (f.anilist, f.tmdb, f.season) = (None, true, Some(s));
            }
            self.find = Some(f);
            self.find_get(link, std::env::var_os("VRV_TEST_FIND_DOWNLOAD").is_none(), std::env::var_os("VRV_TEST_FIND_STREAM").is_some());
        }
        // VRV_TEST_SEARCH=<text>: searches with the first plugin.
        if let Ok(q) = std::env::var("VRV_TEST_SEARCH") {
            self.navigate(Page::Downloads);
            if let Some(ui) = self.ui() {
                ui.set_dl_query(ss(&q));
            }
            self.dl_find(q);
        }
        let Ok(v) = std::env::var("VRV_TEST_PAGE") else { return };
        // VRV_TEST_NVIDIA=setup: Settings → Set up NVIDIA features, 3 s in.
        if std::env::var("VRV_TEST_NVIDIA").as_deref() == Ok("setup") {
            Timer::single_shot(Duration::from_secs(3), || with_app(|a| a.nv_setup()));
        }
        // VRV_TEST_UPDATE=check | install: Settings → Updates, 3 s in (install
        // also presses "Update to" once the check found a newer release).
        if let Ok(how) = std::env::var("VRV_TEST_UPDATE") {
            Timer::single_shot(Duration::from_secs(3), move || {
                with_app(move |a| {
                    a.update_check(false);
                    if how == "install" {
                        Timer::single_shot(Duration::from_secs(4), || with_app(|a| a.update_install()));
                    }
                })
            });
        }
        // VRV_TEST_BG=<picture>: Settings > Appearance > Choose picture with
        // it; VRV_TEST_BG_DIM=<0..0.9> sets the dimming; VRV_TEST_BG=reset.
        if let Ok(p) = std::env::var("VRV_TEST_BG") {
            if p == "reset" {
                self.bg_reset();
            } else {
                self.bg_set(PathBuf::from(p));
            }
        }
        if let Some(v) = std::env::var("VRV_TEST_BG_DIM").ok().and_then(|v| v.parse::<f32>().ok()) {
            self.bg_dim(v, true);
        }
        // VRV_TEST_CONNECT=<address>, VRV_TEST_CONNECT_WORD=<a file with the
        // password>: Settings > Connect to a server. "leave": Disconnect.
        if let Ok(address) = std::env::var("VRV_TEST_CONNECT") {
            if let Some(ui) = self.ui() {
                ui.set_settings_jump(ss("connect"));
            }
            if address == "leave" {
                self.far_leave();
            } else if let Some(word) = std::env::var("VRV_TEST_CONNECT_WORD").ok().and_then(|f| std::fs::read_to_string(f).ok()) {
                self.far.asking = true;
                far::join(address, word.trim().to_string());
            }
        }
        // VRV_TEST_MANAGE=<s>:<step>;…: Manage library by the seconds since
        // the start: open, sort:<n>, find:<text>, tick:<title>, eps:<title>
        // (its arrow), ep:<n of the episodes shown>, ask, go, back, close; and
        // a show's own Delete: del:<title>, delgo; delep:<title>#<n>.
        if let Ok(steps) = std::env::var("VRV_TEST_MANAGE") {
            for (at, step) in steps.split(';').filter_map(|s| s.split_once(':')).filter_map(|(t, s)| Some((t.parse().ok()?, s.to_string()))) {
                Timer::single_shot(Duration::from_secs(at), move || {
                    with_app(move |a| {
                        let (what, arg) = step.split_once(':').unwrap_or((&step, ""));
                        match what {
                            "open" => a.manage_open(),
                            "sort" => a.manage_do(|m| m.sort = arg.parse().unwrap_or(0)),
                            "find" => a.manage_do(|m| m.query = arg.into()),
                            "tick" => a.manage_do(|m| m.toggle(m.shown.iter().position(|&(i, ep)| ep.is_none() && m.entries[i].title == arg).map_or(-1, |r| r as i32))),
                            "eps" => {
                                let row = a.managing.as_ref().and_then(|m| m.shown.iter().position(|&(i, ep)| ep.is_none() && m.entries[i].title == arg));
                                a.manage_opened(row.map_or(-1, |r| r as i32));
                            }
                            "ep" => a.manage_do(|m| m.toggle(m.shown.iter().enumerate().filter(|x| x.1.1.is_some()).nth(arg.parse().unwrap_or(0)).map_or(-1, |x| x.0 as i32))),
                            "ask" => a.manage_ask(true),
                            "back" => a.manage_ask(false),
                            "delep" => {
                                let (title, n) = arg.split_once('#').unwrap_or((arg, "0"));
                                if let Some(k) = a.lib_cards.iter().find(|c| c.card.title == title).map(|c| c.card.key.to_string()) {
                                    a.navigate(Page::Show(k.clone()));
                                    if let Some(e) = a.view.shows.iter().find(|s| s.key == k).and_then(|s| s.episodes.get(n.parse().unwrap_or(0))).map(|e| e.file.clone()) {
                                        a.delete_episode(k, e);
                                    }
                                }
                            }
                            "go" => a.manage_go(),
                            "close" => a.manage_close(),
                            "del" => {
                                if let Some(k) = a.lib_cards.iter().find(|c| c.card.title == arg).map(|c| c.card.key.to_string()) {
                                    a.navigate(Page::Show(k.clone()));
                                    a.delete_open(k);
                                }
                            }
                            "delgo" => a.delete_go(),
                            _ => {}
                        }
                        if let Some(m) = &a.managing {
                            let l: Vec<String> = m
                                .shown
                                .iter()
                                .map(|&(i, ep)| (&m.entries[i], ep))
                                .map(|(e, ep)| match ep.and_then(|k| e.eps.as_ref()?.get(k)) {
                                    Some(x) => format!("{}  {} {} {}", if x.on { "x " } else { "" }, x.season, x.title, x.bytes),
                                    None => format!("{}{}{} {}", if e.on { "x " } else { "" }, e.title, if e.there() { " @there" } else { "" }, e.bytes),
                                })
                                .collect();
                            tlog(&format!("test: manage {step}: {l:?} sure {} waits {} note {:?} result {:?}", m.sure, m.waits, m.note, m.result));
                        } else {
                            tlog(&format!("test: manage {step}: dialog {:?}", a.deleting.as_ref().map(|d| (&d.title, a.ui().map(|u| u.get_deleting().choices.iter().map(|c| format!("{} | {} | {}", c.label, c.info, c.place)).collect::<Vec<_>>()), d.busy, &d.error, d.far.as_ref().map(|f| f.1.choices.len()), d.choices.len()))));
                        }
                    })
                });
            }
        }
        // VRV_TEST_THERE=<s>:<step>;…: the server's downloads, by the seconds
        // since the start: on, off (the switch), or for its first torrent
        // pause, resume, want:<file>, remove, delete, open.
        if let Ok(steps) = std::env::var("VRV_TEST_THERE") {
            for (at, step) in steps.split(';').filter_map(|s| s.split_once(':')).filter_map(|(t, s)| Some((t.parse().ok()?, s.to_string()))) {
                Timer::single_shot(Duration::from_secs(at), move || {
                    with_app(move |a| {
                        tlog(&format!("test: there {step}"));
                        match step.as_str() {
                            "on" | "off" => a.dl_there(step == "on"),
                            "pause" | "resume" => a.dl_pause(-1, step == "pause"),
                            "remove" | "delete" => a.dl_remove(-1, step == "delete"),
                            "open" => a.there.open.extend(a.there.hash(-1).cloned()),
                            s => a.dl_want(-1, s.strip_prefix("want:").and_then(|n| n.parse().ok()).unwrap_or(0)),
                        }
                    })
                });
            }
        }
        // VRV_TEST_FAR_PLAY=<part of a path>: plays the first video from the
        // server that has it, 6 s in; VRV_TEST_FAR_CLOSE=<s> closes the player.
        if let Ok(part) = std::env::var("VRV_TEST_FAR_PLAY") {
            Timer::single_shot(Duration::from_secs(6), move || {
                with_app(move |a| {
                    let file = a.view.shows.iter().flat_map(|s| &s.episodes).map(|e| e.file.clone()).find(|f| far::is_far(f) && f.contains(&part));
                    tlog(&format!("test: far play {file:?}"));
                    if let Some(f) = file {
                        a.play(&f);
                    }
                })
            });
        }
        if let Some(t) = std::env::var("VRV_TEST_FAR_CLOSE").ok().and_then(|v| v.parse().ok()) {
            Timer::single_shot(Duration::from_secs(t), || {
                with_app(|a| {
                    let s = a.engine.as_ref().and_then(|e| e.snapshot().ok());
                    tlog(&format!("test: far close {:?}", s.map(|s| (s.running, s.failed, s.position_s, s.duration_s, s.source_size, s.status))));
                    a.close_player();
                })
            });
        }
        // VRV_TEST_WINTER=<snow, lights or off>: Settings > Appearance > Winter look.
        if let Ok(v) = std::env::var("VRV_TEST_WINTER") {
            self.winter_pick(&v);
        }
        // VRV_TEST_RENAME=<steps>: the Rename to AniList names window, one
        // step every 3 s from 4 s in, split by ";": open (the whole library),
        // open:<part of a show's title or folder>, tick:<n> / untick:<n>
        // (the nth show listed, from 0), all, none, expand:<n>, apply, undo,
        // close. test.log gets the plan and what each step did.
        if let Ok(steps) = std::env::var("VRV_TEST_RENAME") {
            let steps: Vec<String> = steps.split(';').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
            for (i, step) in steps.into_iter().enumerate() {
                Timer::single_shot(Duration::from_secs(4 + 3 * i as u64), move || with_app(move |a| a.test_rename_step(&step)));
            }
        }
        // VRV_TEST_DISCOVER=<steps>: Discover's search, one step every 3 s
        // from 4 s in, split by ";": text:<words> (typed, then Enter),
        // genre:<name> (ticks or unticks it), year:<as typed>,
        // season|format|status|sort:<index>, more (Load more), clear (Clear
        // filters), back (Back to the lists). test.log gets each answer.
        if let Ok(steps) = std::env::var("VRV_TEST_DISCOVER") {
            let steps: Vec<String> = steps.split(';').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
            for (i, step) in steps.into_iter().enumerate() {
                Timer::single_shot(Duration::from_secs(4 + 3 * i as u64), move || with_app(move |a| a.test_discover_step(&step)));
            }
        }
        // VRV_TEST_PLAYER=<steps>: the player at set times, split by ";", each
        // <seconds from start>:<step>: seek:<s> (negative: from the end), next
        // (the next episode), close (the player), log (test.log gets what
        // plays and, for a torrent file, what of it is on this PC).
        if let Ok(steps) = std::env::var("VRV_TEST_PLAYER") {
            for step in steps.split(';').map(str::trim).filter(|s| !s.is_empty()) {
                let Some((at, what)) = step.split_once(':') else { continue };
                let Ok(at) = at.trim().parse::<u64>() else { continue };
                let what = what.trim().to_string();
                Timer::single_shot(Duration::from_secs(at), move || with_app(move |a| a.test_player_step(&what)));
            }
        }
        let first = self.view.shows.first().map(|s| s.key.clone()).unwrap_or_default();
        match v.as_str() {
            "library" => self.navigate(Page::Library),
            "settings" => self.navigate(Page::Settings),
            "downloads" => self.navigate(Page::Downloads),
            "discover" => self.navigate(Page::Discover),
            // discover:movie or discover:tv: the Films or TV tab.
            s if s.starts_with("discover:") => {
                self.discover_kind = crate::tmdb::Kind::parse(&s["discover:".len()..]);
                self.navigate(Page::Discover);
            }
            // discover-show:<AniList id>; VRV_TEST_FIND=<episode> (0: the whole
            // show) opens Find on it once AniList has answered.
            s if s.starts_with("discover-show:") => {
                if let Ok(id) = s["discover-show:".len()..].parse::<i64>() {
                    self.discover_show(id);
                    if let Some(n) = std::env::var("VRV_TEST_FIND").ok().and_then(|v| v.parse::<u32>().ok()) {
                        Timer::single_shot(Duration::from_secs(6), move || with_app(move |a| a.find_open((n > 0).then_some(n))));
                    }
                }
            }
            // tmdb:<movie:id or tv:id>: a film's or a show's page; with
            // VRV_TEST_TMDB_SEASON=<n> that season shows; VRV_TEST_FIND=<episode>
            // (0: the season, or the film) opens Find on it once TMDB answered.
            s if s.starts_with("tmdb:") => {
                if let Some(id) = crate::tmdb::Id::parse(&s["tmdb:".len()..]) {
                    self.discover_kind = Some(id.kind);
                    if let Some(n) = std::env::var("VRV_TEST_TMDB_SEASON").ok().and_then(|v| v.parse::<u32>().ok()) {
                        self.tmdb.season_shown.insert(id.id, n);
                    }
                    self.tmdb_title(id);
                    if let Some(n) = std::env::var("VRV_TEST_FIND").ok().and_then(|v| v.parse::<u32>().ok()) {
                        Timer::single_shot(Duration::from_secs(6), move || with_app(move |a| a.tmdb_find((n > 0).then_some(n))));
                    }
                }
            }
            "show" => self.navigate(Page::Show(first)),
            // show:<part of a title>: that show's page.
            s if s.starts_with("show:") => {
                let key = self.test_show_key(&s[5..]).unwrap_or(first);
                self.navigate(Page::Show(key));
            }
            // match:<part of a title>: that show's Fix match.
            s if s.starts_with("match:") => {
                let key = self.test_show_key(&s[6..]).unwrap_or(first);
                self.navigate(Page::Show(key.clone()));
                self.open_match(key);
            }
            "show-details" => {
                self.navigate(Page::Show(first.clone()));
                let ep = self.view.shows.first().and_then(|s| s.episodes.first()).map(|e| e.file.clone()).unwrap_or_default();
                if let Some(ui) = self.ui() {
                    ui.set_show_open_ep(ss(ep));
                }
            }
            "match" => {
                self.navigate(Page::Show(first.clone()));
                self.open_match(first);
            }
            other => {
                if let Some(f) = other.strip_prefix("play:") {
                    self.play(f);
                    // VRV_TEST_FULLSCREEN=window: fullscreen's layout and
                    // controls 2 s in, the window staying a window (a test
                    // doesn't take over the screen).
                    if std::env::var("VRV_TEST_FULLSCREEN").as_deref() == Ok("window") {
                        Timer::single_shot(Duration::from_secs(2), || with_app(|a| a.toggle_fullscreen(Some(true))));
                    }
                    // VRV_TEST_SEEK=<s> (negative: from the end), VRV_TEST_SHOT=1: after 5 s.
                    // VRV_TEST_PAUSE=1: pause after the seek and save the frame 3 s
                    // later, so runs with different settings capture the same frame.
                    let seek = std::env::var("VRV_TEST_SEEK").ok().and_then(|v| v.parse::<f64>().ok());
                    let shot = std::env::var_os("VRV_TEST_SHOT").is_some();
                    let pause = std::env::var_os("VRV_TEST_PAUSE").is_some();
                    Timer::single_shot(Duration::from_secs(5), move || {
                        with_app(move |a| {
                            if let (Some(t), Some(e), Some(s)) = (seek, &a.engine, &a.stats) {
                                let to = if t < 0.0 { s.duration_s + t } else { t };
                                tlog(&format!("test seek {to:.1}"));
                                let _ = e.seek(to.max(0.0));
                            }
                            if pause {
                                if let Some(e) = &a.engine {
                                    let _ = e.pause(true);
                                }
                                if shot {
                                    Timer::single_shot(Duration::from_secs(3), || with_app(|a| a.screenshot()));
                                }
                            } else if shot {
                                a.screenshot();
                            }
                            if let Some(r) = std::env::var("VRV_TEST_RATE").ok().and_then(|v| v.parse::<f64>().ok()) {
                                a.set_rate(r);
                            }
                            // VRV_TEST_SUBSIZE=<steps>: as the A-/A+ buttons, 10% a step.
                            if let Some(n) = std::env::var("VRV_TEST_SUBSIZE").ok().and_then(|v| v.parse::<i32>().ok()) {
                                a.sub_size_step(n);
                            }
                            // VRV_TEST_HOVER=<0..1>: a seek-bar preview there, 3 s later.
                            if let Some(f) = std::env::var("VRV_TEST_HOVER").ok().and_then(|v| v.parse::<f64>().ok()) {
                                Timer::single_shot(Duration::from_secs(3), move || with_app(move |a| a.test_hover(f)));
                            }
                        })
                    });
                } else if let Some(rest) = other.strip_prefix("drawer:") {
                    let (tab, f) = rest.split_once(':').unwrap_or(("picture", ""));
                    let first_ep = self.view.shows.first().and_then(|s| s.episodes.first()).map(|e| e.file.clone()).unwrap_or_default();
                    let f = if f == "first" { first_ep.as_str() } else { f };
                    tlog(&format!("test drawer tab={tab} file={f}"));
                    self.play(f);
                    // VRV_TEST_SET=<id>=<0|1>[,...]: Enhance switches (fNr, fSr,
                    // fFg...) from 3 s in, 2 s apart (each waits for the engine to
                    // apply the one before, as clicks would).
                    if let Ok(set) = std::env::var("VRV_TEST_SET") {
                        let pairs: Vec<(String, bool)> =
                            set.split(',').filter_map(|p| p.split_once('=')).map(|(id, v)| (id.trim().to_string(), v.trim() == "1")).collect();
                        for (i, (id, on)) in pairs.into_iter().enumerate() {
                            Timer::single_shot(Duration::from_secs(3 + 2 * i as u64), move || {
                                with_app(move |a| {
                                    tlog(&format!("test set {id}={on}"));
                                    a.field_bool(&id, on);
                                })
                            });
                        }
                    }
                    // VRV_TEST_SEEK=<s>: as for play:, 5 s in.
                    if let Some(t) = std::env::var("VRV_TEST_SEEK").ok().and_then(|v| v.parse::<f64>().ok()) {
                        Timer::single_shot(Duration::from_secs(5), move || {
                            with_app(move |a| {
                                if let Some(e) = &a.engine {
                                    let _ = e.seek(t.max(0.0));
                                }
                            })
                        });
                    }
                    self.drawer_tab = match tab {
                        "episodes" => "episodes",
                        "motion" => "motion",
                        "audio" => "audio",
                        _ => "picture",
                    };
                    self.render_drawer();
                    self.set_drawer(true);
                    // VRV_TEST_FULLSCREEN=1: the same, in fullscreen.
                    if std::env::var_os("VRV_TEST_FULLSCREEN").is_some() {
                        Timer::single_shot(Duration::from_secs(2), || with_app(|a| a.toggle_fullscreen(Some(true))));
                    }
                    // VRV_TEST_SCROLL=<px>: scroll the drawer to a group further down.
                    if let Some(px) = std::env::var("VRV_TEST_SCROLL").ok().and_then(|v| v.parse::<f32>().ok()) {
                        Timer::single_shot(Duration::from_millis(400), move || {
                            with_app(move |a| {
                                if let Some(ui) = a.ui() {
                                    ui.set_drawer_scroll(-px);
                                }
                            })
                        });
                    }
                }
            }
        }
    }

    /// Saves everything (watch progress, volume, window place) and stops
    /// playback. Runs once, when the window closes.
    fn shutdown(&mut self) {
        if self.shut_down {
            return;
        }
        self.shut_down = true;
        if self.store.server.on && !self.store.server.keep {
            crate::server::stop();
        }
        // A VRV started from now on waits for this one to end.
        crate::shell::closing();
        if let Some(o) = self.overlay.as_mut() {
            o.hide();
        }
        self.remember_placement();
        if let Some(mut p) = self.placement {
            p.maximized = !self.fullscreen && self.ui().is_some_and(|u| u.window().is_maximized());
            self.store.ui.window = Some(p);
        }
        self.store.ui.volume = self.volume;
        self.store.ui.muted = self.muted;
        self.stop_playback(false);
        far::quit();
        if let Some(e) = self.torrents.engine.take() {
            let _guard = self.torrent_lock.lock();
            e.shutdown();
        }
        self.store.save();
        self.meta.save();
    }

    /// The window's normal place and size (not while fullscreen/maximized/minimized).
    fn remember_placement(&mut self) {
        let Some(ui) = self.ui() else { return };
        let w = ui.window();
        if self.fullscreen || w.is_maximized() || w.is_minimized() {
            return;
        }
        let (pos, size) = (w.position(), w.size());
        if size.width < 200 || size.height < 200 {
            return;
        }
        self.placement = Some(library::WindowPlacement { x: pos.x, y: pos.y, width: size.width, height: size.height, maximized: false });
    }

    fn toast(&mut self, text: &str) {
        tlog(&format!("toast: {text}"));
        self.toast_seq += 1;
        let id = self.toast_seq;
        self.toasts.push((id, text.to_string()));
        self.render_toasts();
        // In fullscreen the toast shows over the video with the controls.
        if self.fullscreen && self.player_visible {
            self.peek_controls();
        }
        Timer::single_shot(Duration::from_millis(4200), move || {
            with_app(move |a| {
                a.toasts.retain(|(i, _)| *i != id);
                a.render_toasts();
            })
        });
    }

    /// What takes a while says so for as long as it does, from a moment on:
    /// shorter ones need no words.
    fn say_while(&mut self, id: u64, on: bool, after: f64, words: &str) {
        let k = id as usize;
        self.since[k] = if on { Some(self.since[k].unwrap_or_else(Instant::now)) } else { None };
        let (says, shown) = (self.since[k].is_some_and(|t| t.elapsed().as_secs_f64() > after), self.toasts.iter().any(|t| t.0 == id));
        if says == shown {
            return;
        }
        if says {
            self.toasts.insert(0, (id, words.into()));
            tlog(&format!("says: {words}"));
            if self.fullscreen && self.player_visible {
                self.peek_controls();
            }
        } else {
            self.toasts.retain(|t| t.0 != id);
            tlog("  no longer");
        }
        self.render_toasts();
    }

    /// The film waits for its file (a torrent that's slow, a disk that slept);
    /// the effects are being made ready (the first time on a PC NVIDIA's take
    /// half a minute).
    fn say_waiting(&mut self, file: bool, effects: bool) {
        let torrent = file && self.file.as_deref().is_some_and(|f| self.torrents.streaming(f).is_some());
        self.say_while(0, file, 1.5, if torrent { "Waiting for the torrent…" } else { "Waiting for the file…" });
        self.say_while(1, effects, 4.5, "Preparing the effects. The first time this takes up to a minute…");
    }

    fn render_toasts(&self) {
        if let Some(ui) = self.ui() {
            ui.set_toasts(model(self.toasts.iter().map(|(_, t)| ss(t)).collect()));
        }
        if let Some(o) = &self.overlay {
            o.ui.set_toasts(model(self.toasts.iter().map(|(_, t)| ss(t)).collect()));
        }
    }

    // ---------------------------------------------------------------- library

    fn navigate(&mut self, page: Page) {
        self.page = page;
        self.preview.hide();
        if let Some(ui) = self.ui() {
            ui.set_page(ss(match self.page {
                Page::Home => "home",
                Page::Library => "library",
                Page::Show(_) => "show",
                Page::Discover => "discover",
                Page::DiscoverShow(_) | Page::TmdbTitle(_) => "discover-show",
                Page::Downloads => "downloads",
                Page::Settings => "settings",
            }));
            ui.set_show_scroll(0.0);
            ui.set_show_open_ep(ss(""));
            ui.set_show_desc_open(false);
            ui.set_dshow_scroll(0.0);
            ui.set_dshow_desc_open(false);
        }
        self.render_library();
        if self.page == Page::Downloads {
            self.torrents.adapters = torrent::net::choices();
            self.finder.reload();
            self.there_poll();
            self.render_downloads();
        }
        match self.page {
            Page::Discover => self.discover_open(),
            Page::DiscoverShow(_) => self.render_dshow(),
            Page::TmdbTitle(_) => self.render_tshow(),
            Page::Settings => {
                // What VRV said about a key you saved earlier is old news now.
                if self.tmdb_checking.is_none() {
                    self.tmdb_note = None;
                }
                self.render_tmdb_settings()
            }
            _ => {}
        }
    }

    /// Reads the library folders again, without making the window wait, and
    /// then shows what's in them. For what doesn't change the folders (what
    /// was watched, a show's info) `show_library` is enough.
    fn refresh_library(&mut self) {
        if self.reading.on {
            self.reading.again = true;
            return;
        }
        (self.reading.on, self.reading.again) = (true, false);
        let (turn, folders) = (self.reading.turn, self.store.folders.clone());
        std::thread::spawn(move || {
            let disk = library::Disk::read(&folders);
            let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.library_read(turn, disk)));
        });
        if self.reading.told.is_some() {
            Timer::single_shot(Duration::from_millis(700), || {
                with_app(|a| {
                    if a.reading.on && a.reading.told.is_some() {
                        a.toast("Reading your folders…");
                    }
                })
            });
        }
    }

    fn library_read(&mut self, turn: u64, disk: library::Disk) {
        self.reading.on = false;
        // Names are changing on disk, and VRV's records haven't moved to the
        // new ones yet: they're read when that is done (rename_finish).
        if self.renamer.as_ref().is_some_and(|r| r.renaming) {
            return;
        }
        let stale = turn != self.reading.turn || disk.folders != self.store.folders;
        if !stale {
            self.take_disk(disk);
        }
        if stale || self.reading.again {
            return self.refresh_library();
        }
        if let Some(told) = self.reading.told.take() {
            let (shows, eps) = (self.view.shows.len(), self.view.shows.iter().map(|s| s.episodes.len()).sum::<usize>());
            match told {
                Told::Checked => self.toast(&format!("Library checked: {shows} shows, {eps} episodes")),
                Told::Added if shows == 0 => self.toast("There are no videos in that folder that VRV knows"),
                Told::Added => {}
            }
        }
    }

    /// Reads them here and now: for what VRV itself just changed in them, when
    /// the next step goes by it.
    fn refresh_library_now(&mut self) {
        self.reading.turn += 1;
        let disk = library::Disk::read(&self.store.folders);
        self.take_disk(disk);
    }

    fn take_disk(&mut self, disk: library::Disk) {
        if disk != self.disk {
            self.disk = disk;
            let kept = self.disk.clone();
            std::thread::spawn(move || kept.keep());
        }
        self.show_disk(true);
    }

    /// Redraws everything that lists shows or episodes from what is known of
    /// the folders. No drive is asked.
    fn show_library(&mut self) {
        self.show_disk(false);
    }

    /// `fresh`: the folders were just read.
    fn show_disk(&mut self, fresh: bool) {
        let began = Instant::now();
        let all = self.disk.and(&self.far.disk);
        let mut view = self.store.view_of(&all);
        if fresh && self.follow_moved(&view) {
            view = self.store.view_of(&all);
        }
        for s in view.shows.iter_mut().filter(|s| far::is_far(&s.key)) {
            s.poster = self.far.posters.get(&s.key).filter(|p| p.exists()).map(|p| p.to_string_lossy().into_owned());
        }
        for c in view.continue_watching.iter_mut().filter(|c| far::is_far(&c.show_key)) {
            c.poster = view.shows.iter().find(|s| s.key == c.show_key).and_then(|s| s.poster.clone());
        }
        // Files of a torrent you didn't choose exist on disk too, empty.
        for s in &mut view.shows {
            s.episodes.retain(|e| !self.torrents.hidden(&e.file));
        }
        view.shows.retain(|s| !s.episodes.is_empty());
        view.continue_watching.retain(|c| !self.torrents.hidden(&c.file));
        self.wanted.clear();
        let roots = self.store.roots();
        for show in &mut view.shows {
            let files: Vec<(&str, Option<u32>)> = show.episodes.iter().map(|e| (e.file.as_str(), e.number)).collect();
            let w = find::wanted(&show.key, &files, &roots);
            show.search = w.names.first().cloned().unwrap_or_default();
            self.wanted.insert(show.key.clone(), w);
        }
        self.view = view;
        self.find_sources();
        // Anime folders' shows get their info from AniList, Films and TV
        // folders' from TMDB (a Fix match pick from where it was made, and
        // the show's other seasons with it). Extras are no entry of either.
        let shows = self.anilist_shows();
        let queued = self.meta.queue_missing(&shows, &self.meta_jobs) + self.tmdb_library_queue(false) + self.tmdb_names_queue();
        if queued > 0 {
            self.render_meta_status();
        }
        // A film from TMDB has no episode number, whatever digits its file's
        // name has ("Apollo.13.1995..."): none to show anywhere.
        let films: Vec<String> = self.view.shows.iter().filter(|s| self.tmdb_film(&s.key)).map(|s| s.key.clone()).collect();
        for s in self.view.shows.iter_mut().filter(|s| films.contains(&s.key)) {
            for e in &mut s.episodes {
                e.number = None;
            }
        }
        for c in self.view.continue_watching.iter_mut().filter(|c| films.contains(&c.show_key)) {
            c.number = None;
        }
        self.render_library();
        if self.file.is_some() {
            self.update_next_button();
            if self.drawer_open && self.drawer_tab == "episodes" {
                self.render_drawer();
            }
        }
        // It opens each folder, so the drive has to be awake for it.
        if fresh || self.watcher.as_ref().is_some_and(|w| w.folders != self.store.folders) {
            self.sync_watcher(false);
        }
        tlog(&format!("library shown{} in {:.1} ms: {} shows", if fresh { ", just read," } else { "" }, began.elapsed().as_secs_f64() * 1e3, self.view.shows.len()));
    }

    /// Videos that were moved or renamed outside VRV keep their progress and
    /// their show's picks. True when some did.
    fn follow_moved(&mut self, view: &library::View) -> bool {
        let files: Vec<String> = view.shows.iter().flat_map(|s| &s.episodes).map(|e| e.file.clone()).filter(|f| !self.torrents.hidden(f)).collect();
        let renamed = self.server_renamed();
        let found = follow(&mut self.store, &mut self.meta.shows, &mut self.meta.titles, &files);
        if found == moved::Moves::default() {
            return renamed;
        }
        for m in found.shows.iter().chain(&found.files) {
            tlog(&format!("moved: {} -> {}{}", m.from, m.to, if m.keep { " (kept)" } else { "" }));
        }
        self.store.save();
        self.meta.save();
        if let Page::Show(key) = &self.page {
            if let Some(m) = found.shows.iter().find(|m| m.from == *key) {
                self.page = Page::Show(m.to.clone());
            }
        }
        let n = found.files.len();
        if n > 0 {
            // Not under the splash.
            let text = format!("{n} moved video{} found: your progress went along", if n == 1 { "" } else { "s" });
            Timer::single_shot(Duration::from_millis(if self.booted { 0 } else { 2300 }), move || with_app(move |a| a.toast(&text)));
        }
        true
    }

    /// Watches the library folders (when that's on), restarting the watcher
    /// when the folders change; `recheck` (Rescan now) also restarts it for
    /// a folder that was missing before and exists now.
    fn sync_watcher(&mut self, recheck: bool) {
        let want: Vec<String> = if self.store.library.watch { self.store.folders.clone() } else { Vec::new() };
        let same = match &self.watcher {
            Some(w) if recheck => w.covers(&want),
            Some(w) => w.folders == want,
            None => want.is_empty(),
        };
        if same {
            return;
        }
        self.watcher = None; // stops the old one
        if !want.is_empty() {
            self.watcher = Some(crate::watch::Watcher::start(
                want,
                Arc::new(|| {
                    let _ = slint::invoke_from_event_loop(|| with_app(|a| a.library_changed()));
                }),
            ));
        }
    }

    /// Something in a library folder changed: read them again once changes
    /// have stopped for 2 s (a copy of a whole season is one re-read).
    fn library_changed(&mut self) {
        self.library_changes += 1;
        let n = self.library_changes;
        Timer::single_shot(Duration::from_secs(2), move || {
            with_app(move |a| {
                if a.library_changes == n {
                    a.refresh_library();
                }
            })
        });
    }

    /// Where a show's info comes from: your Fix match pick's source, else
    /// that of what you picked for its other seasons, else its library
    /// folder's kind (Settings > Library: Anime or Films and TV).
    fn wanted_source(&self, key: &str) -> meta::Source {
        // The server found that out.
        if let Some(m) = self.meta.shows.get(key).filter(|m| far::is_far(key) && m.is_matched()) {
            return m.source;
        }
        if let Some(m) = self.meta.shows.get(key).filter(|m| m.manual) {
            return m.source;
        }
        if let Some(s) = self.sources.get(key) {
            return *s;
        }
        if self.store.films_tv(key) { meta::Source::Tmdb } else { meta::Source::Anilist }
    }

    /// The shows whose info comes from AniList, and what their folders say.
    fn anilist_shows(&self) -> Vec<(String, find::Wanted)> {
        let ask = |s: &&library::Show| !far::is_far(&s.key) && self.wanted_source(&s.key) == meta::Source::Anilist && !series::extras_folder(&s.key);
        self.view.shows.iter().filter(ask).filter_map(|s| Some((s.key.clone(), self.wanted.get(&s.key)?.clone()))).collect()
    }

    /// Folders without a pick of their own whose show has one elsewhere.
    fn find_sources(&mut self) {
        let keys: Vec<&str> = self.view.shows.iter().map(|s| s.key.as_str()).collect();
        let picked: Vec<Option<meta::Source>> = keys.iter().map(|k| self.meta.shows.get(*k).filter(|m| m.manual && m.is_matched()).map(|m| m.source)).collect();
        self.sources = keys.iter().zip(series::inherited(&keys, &self.view.folders, &picked)).filter_map(|(k, s)| Some((k.to_string(), s?))).collect();
    }

    /// What was picked by hand on the media server's pages: VRV takes it over
    /// for the folders it has nothing newer picked for.
    fn server_picked(&mut self, picks: Vec<(String, meta::ShowMeta)>) {
        let picks: Vec<(String, meta::ShowMeta)> = picks.into_iter().map(|(k, m)| (self.called(k), m)).collect();
        if !self.meta.enabled {
            return;
        }
        let auth = self.tmdb_auth();
        let roots = self.store.folders.clone();
        let (mut changed, mut later) = (false, Vec::new());
        for (key, theirs) in picks {
            let Some(s) = self.view.shows.iter().find(|s| s.key == key) else { continue };
            // Being looked up right now: what was picked counts after that.
            if self.meta.is_pending(&key) {
                later.push((key, theirs));
                continue;
            }
            if !meta::ShowMeta::takes_over(self.meta.shows.get(&key), &theirs) {
                continue;
            }
            // None of what was found, or its name says it again.
            if !theirs.is_matched() || !theirs.manual {
                let none = meta::ShowMeta { manual: theirs.manual, picked: theirs.decided(), not_found: true, source: theirs.source, query: theirs.query.clone(), ..Default::default() };
                self.meta.accept(&key, none);
                changed = true;
                continue;
            }
            let sent = match (&theirs.tmdb, theirs.id) {
                (Some(r), _) => {
                    let files: Vec<(String, Option<u32>)> = s.episodes.iter().map(|e| (e.file.clone(), e.number)).collect();
                    let folder = tmdb_meta::folder_of(&key, &files, &roots);
                    auth.clone().is_some_and(|auth| self.tmdb_lib_jobs.send(tmdb_meta::Job::Fetch { folder, id: r.tmdb_id(), manual: true, query: theirs.query.clone(), auth }).is_ok())
                }
                (None, Some(id)) => self.meta_jobs.send(meta::Job::Fetch { key: key.clone(), id, manual: true, query: theirs.query.clone() }).is_ok(),
                _ => false,
            };
            if sent {
                tlog(&format!("picked on the server: {key}"));
                self.meta.start(&key);
            }
        }
        if !later.is_empty() {
            Timer::single_shot(Duration::from_secs(5), move || with_app(move |a| a.server_picked(later)));
        }
        if changed {
            self.show_library();
        }
        self.render_meta_status();
    }

    /// Sends TMDB the lookups the shows whose info comes from TMDB need: a
    /// match by name, or their match read again (a month old, or files past
    /// what was read). `all` (Refresh all show info): every one again.
    /// Returns how many went.
    fn tmdb_library_queue(&mut self, all: bool) -> usize {
        if !self.meta.enabled || self.tmdb.refused {
            return 0;
        }
        let Some(auth) = self.tmdb_auth() else { return 0 };
        let now = library::now();
        let roots = self.store.folders.clone();
        let picked: Vec<usize> = (0..self.view.shows.len()).filter(|&i| !far::is_far(&self.view.shows[i].key) && self.wanted_source(&self.view.shows[i].key) == meta::Source::Tmdb).collect();
        let mut sent = 0;
        for i in picked {
            let s = &self.view.shows[i];
            if self.meta.is_pending(&s.key) || (!all && self.tmdb_lib_failed.get(&s.key).is_some_and(|&t| now.saturating_sub(t) < tmdb_meta::RETRY)) {
                continue;
            }
            let files: Vec<(String, Option<u32>)> = s.episodes.iter().map(|e| (e.file.clone(), e.number)).collect();
            let folder = tmdb_meta::folder_of(&s.key, &files, &roots);
            let m = self.meta.shows.get(&s.key);
            let want = if all {
                match m {
                    Some(m) if m.source == meta::Source::Tmdb && !m.not_found && m.tmdb.is_some() => {
                        m.tmdb.as_ref().map(|r| tmdb_meta::Want::Fetch { id: r.tmdb_id(), manual: m.manual, query: m.query.clone() })
                    }
                    // Your "none of these" stays.
                    Some(m) if m.manual => None,
                    _ => (!folder.name.trim().is_empty()).then_some(tmdb_meta::Want::Lookup),
                }
            } else {
                tmdb_meta::wanted(m, &folder, now)
            };
            let Some(want) = want else { continue };
            let key = s.key.clone();
            let job = match want {
                tmdb_meta::Want::Lookup => tmdb_meta::Job::Lookup { folder, auth: auth.clone() },
                tmdb_meta::Want::Fetch { id, manual, query } => tmdb_meta::Job::Fetch { folder, id, manual, query, auth: auth.clone() },
            };
            if self.tmdb_lib_jobs.send(job).is_ok() {
                self.meta.start(&key);
                sent += 1;
            }
        }
        sent
    }

    /// What the episodes of the anime in the library lack, asked of TMDB last
    /// (tmdb_names.rs). Returns how many went.
    fn tmdb_names_queue(&mut self) -> usize {
        let Some(auth) = self.tmdb_auth().filter(|_| !self.tmdb.refused) else { return 0 };
        let anime: Vec<(String, std::collections::BTreeSet<u32>)> =
            self.view.shows.iter().filter(|s| !far::is_far(&s.key) && self.wanted_source(&s.key) == meta::Source::Anilist && !series::extras_folder(&s.key)).map(|s| (s.key.clone(), s.episodes.iter().filter_map(|e| e.number).collect())).collect();
        let (now, failed) = (library::now(), &self.tmdb_lib_failed);
        let wait = |key: &str| failed.get(key).is_some_and(|&t| now.saturating_sub(t) < tmdb_meta::RETRY);
        self.meta.queue_names(&anime, &wait, &auth, &self.meta_jobs, &self.tmdb_lib_jobs)
    }

    /// Twice a day while VRV runs: TMDB info and pictures past their age go
    /// (TMDB's terms: six months at most), and what they were for is read
    /// again.
    fn tmdb_library_tick(&mut self) {
        if tmdb_meta::purge(&mut self.meta, library::now()) {
            self.meta.save();
        }
        if self.tmdb_library_queue(false) + self.tmdb_names_queue() > 0 {
            self.render_meta_status();
        }
    }

    /// A show's info when it is matched (on AniList or TMDB).
    fn matched(&self, key: &str) -> Option<&meta::ShowMeta> {
        self.meta.shows.get(key).filter(|m| m.is_matched() && self.meta.enabled)
    }

    /// A film from TMDB: its card and page say "Film", not episodes.
    fn tmdb_film(&self, key: &str) -> bool {
        self.matched(key).is_some_and(|m| m.source == meta::Source::Tmdb && m.tmdb.as_ref().is_some_and(|r| r.kind == tmdb::Kind::Movie))
    }

    /// The file of a film from TMDB whose folder holds that film alone (a
    /// sample or a trailer beside it aside): nothing to count as episodes.
    fn film_file<'a>(&self, s: &'a library::Show) -> Option<&'a library::Episode> {
        let mut main = s.episodes.iter().filter(|e| !tmdb_meta::extra_file(&e.file));
        match (main.next(), main.next()) {
            (Some(e), None) if self.tmdb_film(&s.key) => Some(e),
            _ => None,
        }
    }

    /// Where an episode is in its show's info: its number in AniList's, its
    /// season and number on TMDB in a TMDB show's.
    fn meta_ep_key(m: &meta::ShowMeta, e: &library::Episode) -> Option<u32> {
        match &m.tmdb {
            Some(r) if m.source == meta::Source::Tmdb => r.key_of(&e.file, e.number),
            _ => e.number,
        }
    }

    fn meta_file(&self, rel: &Option<String>) -> Option<String> {
        rel.as_ref().map(|r| self.meta.cache_dir.join(r).to_string_lossy().into_owned())
    }

    /// The matched title, else what its folder is called; a season's or a
    /// kind's folder goes by the show's above it: "Code Geass\Season 02" is
    /// "Code Geass Season 2", "Alpha\Extra" "Alpha · Extras".
    fn show_title(&self, s: &library::Show) -> String {
        let matched = self.matched(&s.key).map(|m| m.title.clone()).filter(|t| !t.is_empty());
        let named = || self.wanted.get(&s.key).and_then(|w| w.title()).filter(|t| !t.is_empty());
        matched.or_else(named).unwrap_or_else(|| meta::folder_show_name(&s.key, &s.title))
    }

    /// The library's shows grouped into series: a show's seasons, specials
    /// and extras in their own folders share one card (series.rs).
    fn series(&self) -> Vec<series::Series> {
        let folders: Vec<series::Folder> = self
            .view
            .shows
            .iter()
            .map(|s| {
                let m = self.matched(&s.key);
                series::Folder {
                    key: s.key.clone(),
                    files: s.episodes.iter().map(|e| e.file.clone()).collect(),
                    anilist: m.and_then(|m| m.id),
                    format: m.map(|m| m.format.clone()).unwrap_or_default(),
                    title: m.map(|m| m.title.clone()).unwrap_or_default(),
                    romaji: m.map(|m| m.romaji.clone()).unwrap_or_default(),
                    tmdb: m.and_then(|m| m.tmdb.as_ref()).map(|r| r.tmdb_id().key()),
                    films_tv: self.wanted_source(&s.key) == meta::Source::Tmdb,
                }
            })
            .collect();
        // A show here and the same one on the server are two cards.
        let (there, here): (Vec<_>, Vec<_>) = folders.into_iter().enumerate().partition(|(_, f)| far::is_far(&f.key));
        let mut all = Vec::new();
        for part in [here, there] {
            let (at, part): (Vec<usize>, Vec<series::Folder>) = part.into_iter().unzip();
            for mut g in series::group(&part, &self.view.folders) {
                g.members.iter_mut().for_each(|m| *m = at[*m]);
                all.push(g);
            }
        }
        all
    }

    /// AniList matched this folder as a series (TV, TV short, ONA).
    fn matched_series(&self, key: &str) -> bool {
        self.matched(key).is_some_and(|m| matches!(m.format.to_uppercase().as_str(), "TV" | "TV SHORT" | "ONA"))
    }

    /// A card for a series of several folders: its title, poster, and the
    /// season you watched last (it opens that one).
    /// A show's poster card: its title, episodes, how many are watched, year.
    fn show_card(&mut self, s: &library::Show) -> ShowCard {
        let title = self.show_title(s);
        let n = s.episodes.len();
        let watched = s.episodes.iter().filter(|e| e.watched).count();
        // A film from TMDB: "Film", not "1 episode" (or 2 with its sample).
        let film = self.film_file(s);
        let mut sub = if film.is_some() { "Film".to_string() } else { format!("{n} episode{}", if n == 1 { "" } else { "s" }) };
        match film {
            Some(f) if f.watched => sub.push_str(" · Watched"),
            None if watched > 0 => sub.push_str(&format!(" · {watched} watched")),
            _ => {}
        }
        if let Some(y) = self.matched(&s.key).and_then(|m| m.year) {
            sub.push_str(&format!(" · {y}"));
        }
        let (img, has_img, c1, c2) = self.show_art(s, Kind::Cover);
        // A film counts its film, not its sample.
        let (pct, done) = match film {
            Some(f) => (if f.watched { 100.0 } else { 0.0 }, f.watched),
            None => (if n > 0 { watched as f32 * 100.0 / n as f32 } else { 0.0 }, n > 0 && watched == n),
        };
        let begun = s.episodes.iter().any(|e| e.pos > 0.0);
        let short = if film.is_some() { film_so_far(done, begun) } else { so_far(watched, n, begun) };
        ShowCard { key: ss(&s.key), title: ss(&title), sub: ss(sub), preset: s.has_settings, img, has_img, c1, c2, initials: ss(art::initials(&title)), pct, done, owned: false, far: far::is_far(&s.key), short: ss(short) }
    }

    /// The Library page's grid: the cards its search, filter and sort pick.
    fn render_library_grid(&mut self) {
        let Some(ui) = self.ui() else { return };
        let words: Vec<String> = self.lib_query.to_lowercase().split_whitespace().map(str::to_string).collect();
        let filter = self.store.ui.library_filter;
        // The kind switch shows with both kinds in the library; without, it
        // picks nothing (a kind left from before can't hide every show).
        let both = self.lib_cards.iter().any(|c| c.films_tv) && self.lib_cards.iter().any(|c| !c.films_tv);
        let kind = if both { self.store.ui.library_kind } else { 0 };
        let mut picked: Vec<&LibCard> = self
            .lib_cards
            .iter()
            .filter(|c| match kind {
                1 => !c.films_tv,
                2 => c.films_tv,
                _ => true,
            })
            .filter(|c| words.iter().all(|w| c.names.contains(w.as_str())))
            .filter(|c| match filter {
                1 => c.state == ShowState::InProgress,
                2 => c.state == ShowState::NotStarted,
                3 => c.state == ShowState::Finished,
                _ => true,
            })
            .collect();
        // lib_cards are A to Z already: the stable sorts keep that for ties.
        match self.store.ui.library_sort {
            1 => picked.sort_by_key(|c| Reverse(c.watched_at)),
            2 => picked.sort_by_key(|c| Reverse(c.added)),
            3 => picked.sort_by_key(|c| Reverse(c.year)),
            _ => {}
        }
        self.lib_keys = picked.iter().map(|c| c.keys.clone()).collect();
        let cards: Vec<ShowCard> = picked.into_iter().map(|c| c.card.clone()).collect();
        if self.lib_rows.row_count() == cards.len() {
            for (i, c) in cards.into_iter().enumerate() {
                if self.lib_rows.row_data(i).as_ref() != Some(&c) {
                    self.lib_rows.set_row_data(i, c);
                }
            }
        } else {
            self.lib_rows.set_vec(cards);
        }
        ui.set_library_shows(self.lib_rows.clone().into());
        ui.set_library_on(self.lib_row().map_or(-1, |i| i as i32));
        ui.set_library_sort(self.store.ui.library_sort as i32);
        ui.set_library_filter(self.store.ui.library_filter as i32);
        ui.set_library_kind(kind as i32);
        ui.set_library_kinds(both);
    }

    /// The row of the Library's list whose show is on the page.
    fn lib_row(&self) -> Option<usize> {
        let Page::Show(key) = &self.page else { return None };
        self.lib_keys.iter().position(|k| k.contains(key))
    }

    /// The show the Library opens with: the one it showed last, else the one
    /// you'd go on with, else the first; of those its list has.
    fn lib_pick(&self) -> Option<String> {
        let there = |k: &str| self.lib_keys.iter().flatten().any(|x| x == k);
        let next = self.view.continue_watching.first().map(|c| c.show_key.clone());
        Some(self.lib_show.clone())
            .filter(|k| there(k))
            .or_else(|| next.filter(|k| there(k)))
            .or_else(|| self.lib_first(0))
            .or_else(|| self.lib_cards.first().map(|c| c.card.key.to_string()))
    }

    fn lib_first(&self, row: usize) -> Option<String> {
        self.lib_rows.row_data(row).map(|c| c.key.to_string())
    }

    /// The up and down keys: the show above or below in the list.
    fn lib_step(&mut self, down: bool) {
        let rows = self.lib_rows.row_count();
        let to = match (self.lib_row(), down) {
            (None, _) => 0,
            (Some(i), true) => (i + 1).min(rows.saturating_sub(1)),
            (Some(i), false) => i.saturating_sub(1),
        };
        if Some(to) != self.lib_row()
            && let Some(key) = self.lib_first(to)
        {
            self.navigate(Page::Show(key));
        }
    }

    /// Whether a show's folder is in a Films and TV library folder.
    fn in_films_tv(&self, key: &str) -> bool {
        self.store.films_tv(key)
    }

    /// The sidebar search's list: up to six of your shows whose titles have
    /// every word typed (the Library search's rule), A to Z.
    fn search_hits(&mut self, text: &str) {
        let Some(ui) = self.ui() else { return };
        let words: Vec<String> = text.to_lowercase().split_whitespace().map(str::to_string).collect();
        let hits: Vec<ShowCard> = if words.is_empty() {
            Vec::new()
        } else {
            self.lib_cards.iter().filter(|c| words.iter().all(|w| c.names.contains(w.as_str()))).take(6).map(|c| c.card.clone()).collect()
        };
        ui.set_search_hits(model(hits));
    }

    /// The sidebar search, sent on: "library" (the Library page, searched),
    /// "anime" / "movie" / "tv" (Discover's tab, searched) or "torrents"
    /// (Downloads, searched with the plugin picked there).
    fn global_search(&mut self, kind: &str, text: String) {
        match kind {
            "anime" | "movie" | "tv" => {
                self.discover_set_kind(tmdb::Kind::parse(kind));
                self.navigate(Page::Discover);
                if let Some(ui) = self.ui() {
                    ui.set_discover_query(ss(&text));
                }
                self.discover_search(text);
            }
            "torrents" => {
                self.navigate(Page::Downloads);
                if let Some(ui) = self.ui() {
                    ui.set_dl_query(ss(&text));
                }
                if !text.is_empty() {
                    self.dl_find(text);
                }
            }
            _ => {
                self.lib_query = text.clone();
                if let Some(ui) = self.ui() {
                    ui.set_library_query(ss(&text));
                }
                self.navigate(Page::Library);
            }
        }
    }

    /// Home's spotlight picture: AniList's wide banner first (it fills the
    /// card), else the show's poster or cover (it stands at the card's
    /// right). Returns the picture, whether there is one, whether it is
    /// wide enough to fill the card, and the show's two colours.
    fn spotlight_art(&mut self, s: &library::Show) -> (Image, bool, bool, slint::Color, slint::Color) {
        let (c1, c2) = art::colors(&self.show_title(s));
        let wide = |img: &Image| {
            let size = img.size();
            size.width as f32 >= size.height as f32 * 1.4
        };
        let banner = self.matched(&s.key).and_then(|m| self.meta_file(&m.banner));
        if let Some(img) = banner.and_then(|p| self.art.file(&p, Kind::Banner)) {
            let w = wide(&img);
            return (img, true, w, c1, c2);
        }
        let (img, has_img, ..) = self.show_art(s, Kind::Cover);
        if has_img && wide(&img) {
            // A wide picture of the folder's own: at the banner's size, so
            // it stays sharp across the card.
            let (big, has_big, ..) = self.show_art(s, Kind::Banner);
            if has_big {
                return (big, true, true, c1, c2);
            }
        }
        let w = has_img && wide(&img);
        (img, has_img, w, c1, c2)
    }

    /// The player's bars button and key I: the boxes under the video, or the
    /// bar across its top.
    fn toggle_stats(&mut self) {
        self.store.ui.player_stats = !self.store.ui.player_stats;
        self.store.save();
        if let Some(ui) = self.ui() {
            ui.set_player_stats(self.store.ui.player_stats);
        }
        self.draw_bar();
        self.toast(match (self.store.ui.player_stats, self.fullscreen && !self.store.ui.stats_bar) {
            (true, false) => "Playback info shown (I hides it)",
            // The boxes have no room there.
            (true, true) => "Playback info shows once you leave full screen. For a bar in full screen, see Settings > Playback",
            (false, _) => "Playback info hidden (I shows it)",
        });
    }

    /// Settings > Playback > Playback info: the boxes, or the bar.
    fn set_stats_bar(&mut self, on: bool) {
        self.store.ui.stats_bar = on;
        self.store.save();
        if let Some(ui) = self.ui() {
            ui.set_stats_bar(on);
        }
        self.draw_bar();
    }

    /// The bar with the numbers across the top of the picture, when that's
    /// what is wanted. The engine draws it into the picture: a window over the
    /// video would take the screen away from it, and G-SYNC with it.
    fn draw_bar(&self) {
        let (Some(e), Some(ui)) = (&self.engine, self.ui()) else { return };
        let wanted = self.store.ui.player_stats && self.store.ui.stats_bar && self.player_visible && self.file.is_some();
        let (dpi, w, h) = (ui.window().scale_factor(), ui.get_video_w(), ui.get_video_h());
        if !wanted || w < 1.0 || h < 1.0 {
            let _ = e.set_bar(None);
            return;
        }
        let r = |l: f32| (l * dpi).round() as i32;
        // As `place_video` has it.
        let size = ((r(ui.get_video_x() + w) - r(ui.get_video_x())) as u32, (r(ui.get_video_y() + h) - r(ui.get_video_y())) as u32);
        let mut bar = bar_of(self.stats.as_ref(), &self.fps_history, &self.sensors.now(), self.skips.now(), bar_scale(h) * dpi);
        if self.stats.is_some() {
            bar.details = self.details.clone();
        }
        if let Err(x) = e.set_bar(Some((&bar, size))) {
            tlog(&format!("the bar couldn't be drawn: {x}"));
        }
    }

    /// What a show of one or several folders is called.
    fn series_title(&self, g: &series::Series, shows: &[library::Show]) -> String {
        let lead = &shows[g.members[0]];
        // The first season's AniList title, else an AniList title that is
        // the folders' name, else that name.
        if g.members.len() == 1 || self.matched_series(&lead.key) {
            return self.show_title(lead);
        }
        let squash = |t: &str| t.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
        g.members
            .iter()
            .filter_map(|&i| self.matched(&shows[i].key).map(|m| m.title.clone()))
            .find(|t| !g.name.is_empty() && squash(t) == squash(&g.name))
            .or_else(|| Some(g.name.clone()).filter(|n| !n.is_empty()))
            .unwrap_or_else(|| self.show_title(lead))
    }

    fn series_card(&mut self, g: &series::Series, shows: &[library::Show]) -> ShowCard {
        let members: Vec<&library::Show> = g.members.iter().map(|&i| &shows[i]).collect();
        let lead = members[0];
        let title = self.series_title(g, shows);
        // The poster of the first folder AniList matched as a series, else of
        // any matched folder, else one the folders have.
        let art = members
            .iter()
            .copied()
            .find(|s| self.matched_series(&s.key))
            .or_else(|| members.iter().copied().find(|s| self.matched(&s.key).is_some()))
            .or_else(|| members.iter().copied().find(|s| s.poster.is_some()))
            .unwrap_or(lead)
            .clone();
        let last = |s: &library::Show| s.episodes.iter().filter_map(|e| self.store.progress.get(&e.file).map(|p| p.updated)).max().unwrap_or(0);
        let open = members.iter().copied().filter(|s| last(s) > 0).max_by_key(|s| last(s)).unwrap_or(lead);
        let episodes: Vec<&library::Episode> = members.iter().zip(&g.extras).filter(|(_, x)| !**x).flat_map(|(s, _)| s.episodes.iter()).collect();
        let (n, watched) = (episodes.len(), episodes.iter().filter(|e| e.watched).count());
        let mut sub = format!("{n} episode{}", if n == 1 { "" } else { "s" });
        if g.seasons >= 2 {
            sub = format!("{} seasons · {sub}", g.seasons);
        }
        if watched > 0 {
            sub.push_str(&format!(" · {watched} watched"));
        }
        if let Some(y) = self.matched(&art.key).and_then(|m| m.year) {
            sub.push_str(&format!(" · {y}"));
        }
        let (key, preset) = (open.key.clone(), open.has_settings);
        let mut art = art;
        art.title = title.clone();
        let (img, has_img, c1, c2) = self.show_art(&art, Kind::Cover);
        let pct = if n > 0 { watched as f32 * 100.0 / n as f32 } else { 0.0 };
        ShowCard { key: ss(&key), title: ss(&title), sub: ss(sub), preset, img, has_img, c1, c2, initials: ss(art::initials(&title)), pct, done: n > 0 && watched == n, owned: false, far: far::is_far(&key), short: ss(so_far(watched, n, episodes.iter().any(|e| e.pos > 0.0))) }
    }

    /// The show page's season menu: the folders of this show's series, how
    /// much is in each, and which one `key` is.
    fn season_menu(&self, series: &[series::Series], key: &str) -> (Vec<Opt>, Vec<SharedString>, i32) {
        let shows = &self.view.shows;
        let Some(g) = series.iter().find(|g| g.members.len() > 1 && g.members.iter().any(|&i| shows[i].key == key)) else {
            return (Vec::new(), Vec::new(), -1);
        };
        let mut labels = g.labels.clone();
        // Two the same: the folder's name tells them apart.
        let same: Vec<bool> = labels.iter().map(|l| labels.iter().filter(|x| *x == l).count() > 1).collect();
        for (p, &i) in g.members.iter().enumerate() {
            if same[p] {
                labels[p] = format!("{} · {}", labels[p], shows[i].title);
            }
        }
        let index = g.members.iter().position(|&i| shows[i].key == key).map(|p| p as i32).unwrap_or(-1);
        let opts = g.members.iter().zip(labels).map(|(&i, l)| Opt { value: ss(&shows[i].key), label: ss(l) }).collect();
        let notes = g.members.iter().enumerate().map(|(k, &i)| ss(g.holds(k, shows[i].episodes.len()))).collect();
        (opts, notes, index)
    }

    /// The season menu: that folder's page, scrolled as far down as this one.
    fn show_season(&mut self, index: i32) {
        let Page::Show(key) = self.page.clone() else { return };
        let series = self.series();
        let (opts, ..) = self.season_menu(&series, &key);
        if let Some(o) = usize::try_from(index).ok().and_then(|i| opts.get(i)) {
            if o.value.as_str() != key {
                let at = self.ui().map_or(0.0, |ui| ui.get_show_scroll());
                self.navigate(Page::Show(o.value.to_string()));
                if let Some(ui) = self.ui() {
                    ui.set_show_scroll(at);
                }
            }
        }
    }

    /// (image, has image, glow colour, base colour) for a show's poster.
    fn show_art(&mut self, s: &library::Show, kind: Kind) -> (Image, bool, slint::Color, slint::Color) {
        let title = self.show_title(s);
        let (c1, c2) = art::colors(&title);
        let cover = self.matched(&s.key).and_then(|m| self.meta_file(&m.cover));
        let banner = self.matched(&s.key).and_then(|m| self.meta_file(&m.banner));
        let path = match kind {
            Kind::Banner => s.poster.clone().or(banner).or(cover),
            _ => s.poster.clone().or(cover),
        };
        let img = path.and_then(|p| self.art.file(&p, kind));
        (img.clone().unwrap_or_default(), img.is_some(), c1, c2)
    }

    fn episode_title(&self, show_key: &str, e: &library::Episode) -> String {
        let m = self.matched(show_key);
        let at = m.and_then(|m| Some((m, Self::meta_ep_key(m, e)?)));
        let known = at.and_then(|(m, k)| m.title_at(k));
        // (TMDB's for an anime episode only when its file has none.)
        if let Some(t) = known.filter(|_| !at.is_some_and(|(m, k)| m.fills_gap(k))) {
            return t.clone();
        }
        // A film's file: the film's title.
        let film = self.view.shows.iter().find(|s| s.key == show_key).and_then(|s| self.film_file(s)).is_some_and(|f| f.file == e.file);
        if let Some(m) = m.filter(|m| film && !m.title.is_empty()) {
            return m.title.clone();
        }
        // AniList has none: the one its file had before it was renamed, or
        // has in its name after the number ("S01E05 - The Raid" -> "The
        // Raid"), else the whole name.
        if let Some(t) = self.meta.titles.get(&e.file) {
            return t.clone();
        }
        let folder = self.view.shows.iter().find(|s| s.key == show_key);
        let names = [m.map_or("", |m| m.title.as_str()), m.map_or("", |m| m.romaji.as_str()), folder.map_or("", |s| s.title.as_str()), folder.map_or("", |s| s.search.as_str())];
        e.number.and_then(|n| crate::names::title_in_name(&e.file, n, &names)).or_else(|| known.cloned()).unwrap_or_else(|| e.title.clone())
    }

    fn ep_row(&mut self, show_key: &str, e: &library::Episode, now: bool, today: &str) -> EpRow {
        let pct = if e.dur > 0.0 { (e.pos / e.dur * 100.0).min(100.0) } else { 0.0 };
        let m = self.matched(show_key).cloned();
        let k = m.as_ref().and_then(|m| Self::meta_ep_key(m, e));
        let thumb_path = k.and_then(|k| m.as_ref().and_then(|m| m.thumb_at(k).cloned())).map(|f| self.meta.cache_dir.join(f).to_string_lossy().into_owned());
        let thumb = thumb_path.and_then(|p| self.art.file(&p, Kind::Thumb));
        let info = k.and_then(|k| m.as_ref().and_then(|m| m.info_at(k)));
        let source = if self.wanted_source(show_key) == meta::Source::Tmdb { "TMDB" } else { "AniList, Kitsu or TMDB" };
        let state = if now {
            "Playing".to_string()
        } else if e.watched {
            "Watched".to_string()
        } else if pct > 0.0 {
            format!("{} left", fmt_time(e.dur - e.pos))
        } else {
            String::new()
        };
        let info = info.unwrap_or_default();
        // No title from AniList, TMDB or the file's name: "Episode 5", with
        // the file's name under it.
        let title = self.episode_title(show_key, e);
        let (title, sub) = match e.number {
            Some(n) if title == e.title => (format!("Episode {n}"), e.title.clone()),
            _ => (title, String::new()),
        };
        EpRow {
            file: ss(&e.file),
            n: ss(e.number.map(|n| n.to_string()).unwrap_or_else(|| "•".into())),
            title: ss(title),
            sub: ss(sub),
            has_thumb: thumb.is_some(),
            thumb: thumb.unwrap_or_default(),
            pct: pct as f32,
            watched: e.watched,
            now,
            state: ss(state),
            has_details: !info.synopsis.is_empty() || !info.aired.is_empty() || !info.title_ja.is_empty() || info.length_min.is_some(),
            title_ja: ss(&info.title_ja),
            aired: ss(air_date(&info.aired, today)),
            length: ss(info.length_min.map(|l| format!("{l} min")).unwrap_or_default()),
            synopsis: ss(&info.synopsis),
            tag: ss(match (info.filler, info.recap) {
                (true, true) => "Filler, recap",
                (true, false) => "Filler",
                (false, true) => "Recap",
                _ => "",
            }),
            source: ss(source),
        }
    }

    fn render_library(&mut self) {
        let Some(ui) = self.ui() else { return };
        let view = self.view.clone();
        let today = meta::ymd(library::now() as i64);
        // Continue watching: the first is Home's spotlight, the rest its row.
        let mut cont = Vec::new();
        let mut spot = Spotlight::default();
        for (i, c) in view.continue_watching.iter().enumerate() {
            let show = view.shows.iter().find(|s| s.key == c.show_key);
            let pct = if c.dur > 0.0 { (c.pos / c.dur * 100.0).min(100.0) } else { 0.0 };
            let show_name = show.map(|s| self.show_title(s)).unwrap_or_else(|| c.show.clone());
            let meta_title = show.and_then(|s| s.episodes.iter().find(|e| e.file == c.file)).and_then(|e| {
                let t = self.episode_title(&c.show_key, e);
                (t != e.title).then_some(t)
            });
            let mut ep = c.number.map(|n| format!("Episode {n}")).unwrap_or_default();
            match (&meta_title, c.number) {
                (Some(t), Some(_)) => ep.push_str(&format!(" · {t}")),
                (Some(t), None) => ep.push_str(t),
                (None, None) => ep.push_str(&c.title),
                _ => {}
            }
            // The next episode, or one you stopped part way through.
            let next = c.pos <= 20.0;
            let left = if !next && c.dur > 0.0 { format!("{} left", fmt_time(c.dur - c.pos)) } else { String::new() };
            if i == 0 {
                let (img, has_img, wide, c1, c2) = match show {
                    Some(s) => self.spotlight_art(s),
                    None => {
                        let (c1, c2) = art::colors(&show_name);
                        (Image::default(), false, false, c1, c2)
                    }
                };
                let label = if next { c.number.map_or_else(|| "Play".to_string(), |n| format!("Play episode {n}")) } else { "Resume".to_string() };
                spot = Spotlight {
                    on: true,
                    file: ss(&c.file),
                    key: ss(&c.show_key),
                    show: ss(&show_name),
                    ep: ss(&ep),
                    label: ss(label),
                    left: ss(&left),
                    pct: pct as f32,
                    next,
                    far: far::is_far(&c.file),
                    img,
                    has_img,
                    wide,
                    c1,
                    c2,
                };
                continue;
            }
            if !left.is_empty() {
                ep.push_str(&format!(" · {left}"));
            }
            let (img, has_img, c1, c2) = match show {
                Some(s) => {
                    let mut s2 = s.clone();
                    if c.poster.is_some() {
                        s2.poster = c.poster.clone();
                    }
                    self.show_art(&s2, Kind::Banner)
                }
                None => {
                    let (c1, c2) = art::colors(&show_name);
                    (Image::default(), false, c1, c2)
                }
            };
            cont.push(ContinueCard { file: ss(&c.file), show: ss(&show_name), ep: ss(ep), pct: pct as f32, img, has_img, c1, c2, next, key: ss(&c.show_key), far: far::is_far(&c.show_key) });
        }
        ui.set_spotlight(spot);
        ui.set_continue_items(model(cont));
        // Recently added: shows (a series counts once, as in the library) not
        // in Continue watching whose newest unwatched episode came into its
        // folder in the last 30 days.
        let now = library::now();
        let in_cont: std::collections::HashSet<&str> = view.continue_watching.iter().map(|c| c.show_key.as_str()).collect();
        let series = self.series();
        let mut recent: Vec<(u64, ShowCard, Vec<&str>)> = Vec::new();
        for g in &series {
            let members: Vec<&library::Show> = g.members.iter().map(|&i| &view.shows[i]).collect();
            if members.iter().any(|s| in_cont.contains(s.key.as_str())) {
                continue;
            }
            // Each unwatched episode (not extras) with its folder.
            let new: Vec<(&library::Show, &library::Episode)> = members
                .iter()
                .zip(&g.extras)
                .filter(|(_, x)| !**x)
                .flat_map(|(s, _)| s.episodes.iter().map(move |e| (*s, e)))
                .filter(|(_, e)| !e.watched && e.added > 0 && !self.torrents.hidden(&e.file))
                .collect();
            let Some(newest) = new.iter().map(|(_, e)| e.added).max() else { continue };
            if now.saturating_sub(newest) > 30 * 86_400 {
                continue;
            }
            // The episodes that came in with the newest (within two days).
            let batch: Vec<&(&library::Show, &library::Episode)> = new.iter().filter(|(_, e)| e.added + 2 * 86_400 >= newest).collect();
            let what = match batch.as_slice() {
                [(_, e)] => e.number.map_or_else(|| "New episode".to_string(), |n| format!("Episode {n}")),
                b => format!("{} new episodes", b.len()),
            };
            // All from one folder: that folder's card (a new season opens at
            // that season). From several: the series' card.
            let first = batch[0].0;
            let mut card = if batch.iter().all(|(s, _)| s.key == first.key) { self.show_card(first) } else { self.series_card(g, &view.shows) };
            card.sub = ss(format!("{what} · {}", ago(now, newest)));
            recent.push((newest, card, members.iter().map(|s| s.key.as_str()).collect()));
        }
        recent.sort_by_key(|r| Reverse(r.0));
        recent.truncate(18);
        // Show posters: one a series (a show's seasons in folders of their own
        // share a card), in the order of the titles they show.
        let mut lib: Vec<LibCard> = Vec::new();
        for g in &series {
            let card = if g.members.len() > 1 { self.series_card(g, &view.shows) } else { self.show_card(&view.shows[g.members[0]]) };
            // What the Library's search, sort and filter read: the series'
            // episodes (not its folders of extras), titles and year.
            let eps: Vec<&library::Episode> = g
                .members
                .iter()
                .enumerate()
                .filter(|(k, _)| !g.extras.get(*k).copied().unwrap_or(false))
                .flat_map(|(_, &i)| view.shows[i].episodes.iter())
                .collect();
            let watched = eps.iter().filter(|e| e.watched).count();
            let state = if !eps.is_empty() && watched == eps.len() {
                ShowState::Finished
            } else if eps.iter().any(|e| e.watched || e.pos > 0.0) {
                ShowState::InProgress
            } else {
                ShowState::NotStarted
            };
            let mut names = card.title.to_lowercase();
            let mut year = 0;
            for &i in &g.members {
                let s = &view.shows[i];
                names.push('\n');
                names.push_str(&s.title.to_lowercase());
                if let Some(m) = self.matched(&s.key) {
                    names.push('\n');
                    names.push_str(&m.title.to_lowercase());
                    names.push('\n');
                    names.push_str(&m.romaji.to_lowercase());
                    if year == 0 {
                        year = m.year.unwrap_or(0);
                    }
                }
            }
            let films_tv = g.members.iter().any(|&i| self.in_films_tv(&view.shows[i].key));
            lib.push(LibCard {
                keys: g.members.iter().map(|&i| view.shows[i].key.clone()).collect(),
                films_tv,
                names,
                watched_at: eps.iter().filter_map(|e| self.store.progress.get(&e.file).map(|p| p.updated)).max().unwrap_or(0),
                added: eps.iter().map(|e| e.added).max().unwrap_or(0),
                year,
                state,
                card,
            });
        }
        lib.sort_by(|a, b| library::natural_cmp(&a.card.title.to_lowercase(), &b.card.title.to_lowercase()));
        ui.set_shows(model(lib.iter().map(|c| c.card.clone()).collect()));
        // Not started yet: nothing of it watched, the newest arrivals first
        // (shows in Recently added are there already).
        let in_recent: std::collections::HashSet<&str> = recent.iter().flat_map(|(_, _, keys)| keys.iter().copied()).collect();
        let mut fresh: Vec<&LibCard> = lib.iter().filter(|c| c.state == ShowState::NotStarted && !c.keys.iter().any(|k| in_recent.contains(k.as_str()))).collect();
        fresh.sort_by_key(|c| Reverse(c.added));
        ui.set_fresh_items(model(fresh.iter().take(18).map(|c| c.card.clone()).collect()));
        ui.set_recent_items(model(recent.into_iter().map(|(_, c, _)| c).collect()));
        self.lib_cards = lib;
        self.render_library_grid();
        // The Library has a show beside its list as soon as there is one.
        if self.page == Page::Library
            && let Some(key) = self.lib_pick()
        {
            self.page = Page::Show(key);
            ui.set_page(ss("show"));
            ui.set_library_on(self.lib_row().map_or(-1, |i| i as i32));
        }
        // The server's folders are its own to change.
        ui.set_folders(model(self.store.folders.iter().map(ss).collect()));
        ui.set_folder_kinds(model(self.store.folders.iter().map(|f| i32::from(self.store.library.is_films_tv(f))).collect()));

        // The show beside the Library's list.
        if let Page::Show(key) = self.page.clone() {
            self.lib_show = key.clone();
            match view.shows.iter().find(|s| s.key == key) {
                None => ui.set_detail(ShowDetail { found: false, ..Default::default() }),
                Some(s) => {
                    let title = self.show_title(s);
                    let m = self.matched(&s.key).cloned();
                    // A film from TMDB: Play plays the film (not its sample),
                    // and there are no episodes to count.
                    let film_file = self.film_file(s);
                    let film = film_file.is_some();
                    let next = film_file
                        .or_else(|| s.episodes.iter().find(|e| !e.watched && e.pos > 20.0))
                        .or_else(|| s.episodes.iter().find(|e| !e.watched))
                        .or_else(|| s.episodes.first());
                    let label = match next {
                        Some(e) if film => (if e.pos > 20.0 && !e.watched { "Resume" } else { "Play" }).to_string(),
                        Some(e) if e.pos > 20.0 && !e.watched => format!("Resume{}", e.number.map(|n| format!(" episode {n}")).unwrap_or_default()),
                        Some(e) => format!("Play {}", e.number.map(|n| format!("episode {n}")).unwrap_or_else(|| "next".into())),
                        None => "Play".into(),
                    };
                    let watched = s.episodes.iter().filter(|e| e.watched).count();
                    let mut facts: Vec<String> = Vec::new();
                    if let Some(m) = &m {
                        if let Some(y) = m.year {
                            facts.push(y.to_string());
                        }
                        if film {
                            facts.push("Film".into());
                            if let Some(l) = m.length_min.filter(|&l| l > 0) {
                                facts.push(match (l / 60, l % 60) {
                                    (0, min) => format!("{min} min"),
                                    (h, 0) => format!("{h}h"),
                                    (h, min) => format!("{h}h {min}m"),
                                });
                            }
                        } else if !m.format.is_empty() {
                            facts.push(m.format.clone());
                        }
                        if let Some(sc) = m.score {
                            facts.push(format!("{sc}% on {}", m.source.name()));
                        }
                    }
                    if film {
                        if film_file.is_some_and(|f| f.watched) {
                            facts.push("Watched".into());
                        }
                    } else {
                        let total = m.as_ref().and_then(|m| m.episodes).map(|e| e as usize).unwrap_or(s.episodes.len());
                        facts.push(format!("{watched} of {total} watched"));
                        facts.push(format!("{} file{}", s.episodes.len(), if s.episodes.len() == 1 { "" } else { "s" }));
                    }
                    if far::is_far(&s.key) {
                        facts.push(format!("On {}", self.far_name()));
                    }
                    let (img, has_img, c1, c2) = self.show_art(s, Kind::Cover);
                    let banner = m.as_ref().and_then(|m| self.meta_file(&m.banner)).and_then(|p| self.art.file(&p, Kind::Banner));
                    let (seasons, season_notes, season_index) = self.season_menu(&series, &s.key);
                    ui.set_detail(ShowDetail {
                        seasons: model(seasons),
                        season_notes: model(season_notes),
                        season_index,
                        found: true,
                        key: ss(&s.key),
                        title: ss(&title),
                        romaji: ss(m.as_ref().map(|m| m.romaji.clone()).filter(|r| !r.is_empty() && *r != title).unwrap_or_default()),
                        facts: ss(facts.join(" · ")),
                        preset: s.has_settings,
                        genres: model(m.as_ref().map(|m| m.genres.iter().map(ss).collect()).unwrap_or_default()),
                        desc: ss(m.as_ref().map(|m| m.description.clone()).unwrap_or_default()),
                        has_banner: banner.is_some(),
                        banner: banner.unwrap_or_default(),
                        img,
                        has_img,
                        c1,
                        c2,
                        initials: ss(art::initials(&title)),
                        play_label: ss(label),
                        play_file: ss(next.map(|e| e.file.clone()).unwrap_or_default()),
                        matched: m.is_some(),
                        far: far::is_far(&s.key),
                        source: ss(self.wanted_source(&s.key).name()),
                    });
                    let rows: Vec<EpRow> = s.episodes.clone().iter().map(|e| self.ep_row(&s.key, e, false, &today)).collect();
                    ui.set_detail_eps(model(rows));
                }
            }
        }
    }

    fn render_features(&self) {
        let Some(ui) = self.ui() else { return };
        let r = self.runtime.clone();
        let f = |ok: Option<bool>, name: &str, sub: &str| Feature { ok: ok.unwrap_or(false), name: ss(name), sub: ss(sub) };
        ui.set_features(model(vec![
            f(Some(true), "VRV’s own video engine", "written in Rust; plays without NVIDIA’s files, too"),
            f(r.as_ref().map(|r| r.rtx_video_sr), "RTX Video Super Resolution", "RTX Video SDK 1.1 · Standard tiers"),
            f(r.as_ref().map(|r| r.vfx_video_sr), "RTX Video SR · High bitrate / Streaming", "NVIDIA Video Effects SDK 1.3"),
            f(r.as_ref().map(|r| r.rtx_video_sr_183), "RTX Video SR 1.8.3 · 1:1 Deblur, SR strength", "nvngx_vsr 1.8.3, with Video Effects"),
            f(r.as_ref().map(|r| r.rtx_video_hdr), "RTX Video HDR", "needs Windows HDR on for HDR output"),
            f(r.as_ref().map(|r| r.vfg), "NVIDIA VFG frame generation", "2X–8X, from nvidia-vfx 0.2.0.0"),
            f(r.as_ref().map(|r| r.dlss_fg), "DLSS Frame Generation", "2X–6X on RTX 50"),
            f(r.as_ref().map(|r| r.dlss_sr), "DLSS Super Resolution", "DLSS 310.9.16"),
        ]));
        self.render_nvidia();
    }

    // ---------------------------------------------------------------- NVIDIA components

    fn render_nvidia(&self) {
        let Some(ui) = self.ui() else { return };
        ui.set_nv(self.nvidia.view());
        ui.set_nv_hint(ss(self.nvidia.hint()));
    }

    /// Settings → Set up NVIDIA features: DLSS and Video Effects download from
    /// NVIDIA now; for the RTX Video SDK the browser opens NVIDIA's page (it
    /// asks for a sign-in) and VRV installs the zip once it is in Downloads.
    fn nv_setup(&mut self) {
        if self.nvidia.busy() || self.nvidia.watching() {
            return;
        }
        if !nvsetup::writable(&self.nvidia.root) {
            self.nvidia.note(
                format!(
                    "VRV can’t write to {} (installed for all users?). Reinstall it for your account only, or start VRV once as administrator to set this up.",
                    self.nvidia.root.display()
                ),
                true,
            );
            return self.render_nvidia();
        }
        let missing = self.nvidia.missing();
        tlog(&format!("nvidia setup root={} missing={missing:?}", self.nvidia.root.display()));
        self.nvidia.download(missing.clone());
        if missing.contains(&nvsetup::Part::RtxSdk) {
            if let Some(zip) = nvsetup::find_sdk_zip(&downloads_dir()) {
                tlog(&format!("nvidia sdk zip already in Downloads: {}", zip.display()));
                self.nvidia.note("Found the RTX Video SDK in your Downloads folder: installing it.", false);
                self.nvidia.install_zip(zip);
            } else {
                open_or_log(nvsetup::RTX_SDK_PAGE);
                self.nvidia.watch();
                self.nv_timer.start(TimerMode::Repeated, Duration::from_secs(2), || with_app(|a| a.nv_poll()));
                self.nvidia.note(
                    "Your browser is opening NVIDIA’s RTX Video SDK page. Sign in (or create a free NVIDIA Developer account) and press Download: VRV installs it from your Downloads folder as soon as it’s there.",
                    false,
                );
            }
        } else if !missing.is_empty() {
            self.nvidia.note("Downloading from NVIDIA…", false);
        }
        self.render_nvidia();
    }

    /// While waiting for the SDK download: install it once it's complete.
    fn nv_poll(&mut self) {
        if let Some(zip) = self.nvidia.poll(&downloads_dir()) {
            self.nv_timer.stop();
            tlog(&format!("nvidia sdk zip arrived: {}", zip.display()));
            self.nvidia.note("The RTX Video SDK download is in: installing it.", false);
            self.nvidia.install_zip(zip);
            self.render_nvidia();
        } else if !self.nvidia.watching() {
            self.nv_timer.stop();
            self.render_nvidia();
        }
    }

    /// Settings → Add SDK zip….
    fn nv_install_zip(&mut self, zip: PathBuf) {
        if self.nvidia.busy() && !self.nvidia.watching() {
            return;
        }
        if !nvsetup::writable(&self.nvidia.root) {
            self.nvidia.note(format!("VRV can’t write to {}.", self.nvidia.root.display()), true);
            return self.render_nvidia();
        }
        self.nv_timer.stop();
        tlog(&format!("nvidia sdk zip picked: {}", zip.display()));
        self.nvidia.install_zip(zip);
        self.render_nvidia();
    }

    fn nvidia_event(&mut self, e: crate::nvidia::NvEvent) {
        match &e {
            crate::nvidia::NvEvent::Done(p) => tlog(&format!("nvidia installed {p:?}")),
            crate::nvidia::NvEvent::Failed(p, err) => tlog(&format!("nvidia failed {p:?}: {err}")),
            crate::nvidia::NvEvent::Progress(..) => {}
        }
        self.nvidia.event(e);
        self.render_nvidia();
    }

    /// Starts a fresh VRV and closes this one (the engine loads newly
    /// installed NVIDIA components when it starts).
    fn restart_app(&mut self) {
        let Ok(exe) = std::env::current_exe() else { return };
        self.shutdown();
        let _ = std::process::Command::new(exe).spawn();
        let _ = slint::quit_event_loop();
    }

    fn render_meta_status(&self) {
        let Some(ui) = self.ui() else { return };
        let busy = self.meta.busy();
        ui.set_meta(MetaInfo {
            enabled: self.meta.enabled,
            busy: ss(if busy > 0 { format!("looking up {busy} show{}…", if busy == 1 { "" } else { "s" }) } else { String::new() }),
            error: ss(self.meta_error.clone().unwrap_or_default()),
        });
    }

    fn schedule_art_render(&mut self) {
        // Images arrive in bursts: redraw once per burst.
        if !self.art_timer.running() {
            self.art_timer.start(TimerMode::SingleShot, Duration::from_millis(40), || {
                with_app(|a| {
                    a.render_library();
                    if a.drawer_open && a.drawer_tab == "episodes" {
                        a.render_drawer();
                    }
                    a.render_match_results();
                    a.render_discover();
                    a.render_dshow();
                    a.render_tshow();
                })
            });
        }
    }

    fn on_meta(&mut self, e: MetaEvent) {
        match e {
            MetaEvent::Updated { key, meta } => {
                // Your Fix match pick stays: a lookup that was under way when
                // you made it doesn't replace it.
                if !meta.manual && self.meta.shows.get(&key).is_some_and(|m| m.manual) {
                    self.meta.done(&key);
                    self.render_meta_status();
                    return;
                }
                if let Some(id) = meta.id {
                    // New images can reuse the old file names.
                    let dir = self.meta.cache_dir.join(id.to_string()).to_string_lossy().into_owned();
                    self.art.forget_prefix(&dir);
                }
                if let Some(r) = &meta.tmdb {
                    // (The same "tmdb/<title>" the pictures are saved as.)
                    let dir = self.meta.cache_dir.join(format!("tmdb/{}", r.dir_name())).to_string_lossy().into_owned();
                    self.art.forget_prefix(&dir);
                }
                self.tmdb_lib_failed.remove(&key);
                self.meta.accept(&key, meta);
                self.meta_error = None;
                self.show_library();
                self.render_meta_status();
            }
            MetaEvent::Names { key, id, result } => {
                match result {
                    Ok(names) => {
                        self.tmdb_lib_failed.remove(&key);
                        if self.meta.take_names(&key, id, names) {
                            let dir = self.meta.cache_dir.join(id.unwrap_or_default().to_string()).to_string_lossy().into_owned();
                            self.art.forget_prefix(&dir);
                            self.show_library();
                        }
                    }
                    // Nothing to tell: it's more than the others have, and
                    // the next try comes by itself.
                    Err(e) => {
                        self.meta.done(&key);
                        self.tmdb_lib_failed.insert(key, library::now());
                        if e == tmdb::KEY_REFUSED && !self.tmdb.refused {
                            self.tmdb.refused = true;
                            self.render_tmdb_settings();
                        }
                    }
                }
                self.render_meta_status();
            }
            MetaEvent::Same { key } => {
                self.meta.same(&key);
                self.meta_error = None;
                self.render_meta_status();
            }
            MetaEvent::SearchResults { results, source } => {
                // A search from before Fix match switched where it looks.
                if source != self.match_source {
                    return;
                }
                self.match_results = results;
                self.match_status = if self.match_results.is_empty() {
                    let text = match source {
                        meta::Source::Anilist => "Nothing found. Try another name (English or Japanese title).",
                        meta::Source::Tmdb => "Nothing found on TMDB. Try another name, or the original title.",
                    };
                    (text.into(), false)
                } else {
                    (String::new(), false)
                };
                self.render_match_results();
            }
            MetaEvent::Discover { request, result } => self.on_discover(request, result),
            MetaEvent::Failed { key, error } => {
                match &key {
                    Some(k) => {
                        self.meta.done(k);
                        // TMDB couldn't be reached: the next try waits a while.
                        if self.wanted_source(k) == meta::Source::Tmdb {
                            self.tmdb_lib_failed.insert(k.clone(), library::now());
                        }
                    }
                    None => {
                        self.match_results.clear();
                        self.match_status = (error.clone(), true);
                        self.render_match_results();
                    }
                }
                if error == tmdb::KEY_REFUSED && !self.tmdb.refused {
                    // Settings > Show info says so; lookups wait for a key TMDB takes.
                    self.tmdb.refused = true;
                    self.render_tmdb_settings();
                }
                self.meta_error = Some(error);
                self.render_meta_status();
            }
        }
    }

    // ---------------------------------------------------------------- Updates

    /// Asks GitHub for the latest release. `quiet` (the check at start): no
    /// status on failure, and a toast only when there is a newer release.
    fn update_check(&mut self, quiet: bool) {
        if self.updater.busy() {
            return;
        }
        if crate::update::current().is_none() {
            self.updater.state = crate::update::State::Failed("This is a development build: updates are for installed releases.".into());
            return self.render_update();
        }
        if !quiet {
            self.updater.state = crate::update::State::Checking;
            self.render_update();
        }
        std::thread::spawn(move || {
            let r = crate::update::check();
            let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.update_checked(r, quiet)));
        });
    }

    fn update_checked(&mut self, r: Result<crate::update::Release, String>, quiet: bool) {
        use crate::update::State;
        let current = crate::update::current().unwrap_or_default();
        match r {
            Ok(rel) if crate::update::newer(&rel.version, current) => {
                if quiet {
                    self.toast(&format!("VRV {} is available: Settings → Updates", rel.version));
                }
                tlog(&format!("update available {} (this {current})", rel.version));
                self.updater.latest = Some(rel);
                self.updater.state = State::Available;
            }
            Ok(rel) => {
                self.updater.latest = Some(rel);
                if !quiet {
                    self.updater.state = State::UpToDate;
                }
            }
            Err(e) if !quiet => self.updater.state = State::Failed(e),
            Err(e) => tlog(&format!("update check failed: {e}")),
        }
        self.render_update();
    }

    /// Downloads the newer release's installer, checks its SHA-256, then
    /// closes VRV and lets the installer update it and start it again.
    fn update_install(&mut self) {
        use crate::update::State;
        let Some(rel) = self.updater.latest.clone() else { return };
        if self.updater.busy() || !crate::update::newer(&rel.version, crate::update::current().unwrap_or_default()) {
            return;
        }
        // Installed for all users: a silent per-user update would install a second copy.
        let exe_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)).unwrap_or_default();
        if !nvsetup::writable(&exe_dir) {
            self.updater.state = State::Failed(format!("VRV can't write to {}: it was installed for all users. Run the installer from the release page instead.", exe_dir.display()));
            return self.render_update();
        }
        self.updater.state = State::Downloading(0, rel.size);
        self.render_update();
        std::thread::spawn(move || {
            let cancel = AtomicBool::new(false);
            let mut last = Instant::now() - Duration::from_secs(1);
            let mut progress = |done: u64, total: u64| {
                if done >= total || last.elapsed() >= Duration::from_millis(200) {
                    last = Instant::now();
                    let _ = slint::invoke_from_event_loop(move || {
                        with_app(move |a| {
                            if matches!(a.updater.state, crate::update::State::Downloading(..)) {
                                a.updater.state = crate::update::State::Downloading(done, total);
                                a.render_update();
                            }
                        })
                    });
                }
            };
            let r = crate::update::download(&rel, &crate::update::download_dir(), &mut progress, &cancel);
            let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.update_downloaded(r)));
        });
    }

    fn update_downloaded(&mut self, r: Result<PathBuf, String>) {
        use crate::update::State;
        let setup = match r {
            Ok(p) => p,
            Err(e) => {
                self.updater.state = State::Failed(format!("The download didn't work: {e}"));
                return self.render_update();
            }
        };
        // Tests: VRV_TEST_UPDATE_SETUP=<installer> runs that one instead
        // (after the real download and its check).
        let setup = std::env::var_os("VRV_TEST_UPDATE_SETUP").map(PathBuf::from).unwrap_or(setup);
        tlog(&format!("update: running {}", setup.display()));
        self.updater.state = State::Installing;
        self.render_update();
        // Its program is replaced, too; the new VRV starts it again.
        crate::server::stop();
        match crate::update::run_installer(&setup) {
            Ok(()) => {
                // The installer waits for this VRV to close, then starts the new one.
                self.shutdown();
                let _ = slint::quit_event_loop();
            }
            Err(e) => {
                self.updater.state = State::Failed(e);
                self.render_update();
            }
        }
    }

    fn render_update(&self) {
        let Some(ui) = self.ui() else { return };
        let (status, warn) = self.updater.status();
        let current = crate::update::current();
        ui.set_upd(UpdateView {
            current: ss(match current {
                Some(v) => format!("VRV (REBORN MP) {v}"),
                None => "VRV (REBORN MP), development build".to_string(),
            }),
            status: ss(status),
            warn,
            busy: self.updater.busy(),
            available: self.updater.state == crate::update::State::Available
                || matches!(self.updater.state, crate::update::State::Downloading(..) | crate::update::State::Installing),
            latest: ss(self.updater.latest.as_ref().map(|r| r.version.clone()).unwrap_or_default()),
            can_check: current.is_some(),
            progress: self.updater.progress(),
            check_at_start: self.store.updates.check_at_start,
        });
    }

    // ---------------------------------------------------------------- media server

    /// Once VRV is up: starts the server if it's switched on, and follows it.
    /// What the connected server had last time, before it answers.
    fn far_last(&mut self) {
        if let Some(l) = far::joined().then(far::Library::last).flatten() {
            self.far_take(&l);
            self.far.state.name = l.name;
            self.far.mark = l.mark;
        }
    }

    fn far_begin(&mut self) {
        far::follow(self.far.mark.clone(), |n| {
            let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.far_told(n)));
        });
    }

    fn far_name(&self) -> String {
        if self.far.state.name.is_empty() { "the server".into() } else { self.far.state.name.clone() }
    }

    fn far_take(&mut self, l: &far::Library) {
        self.store.far = l.roots();
        self.far.disk = l.disk();
        self.far.ids = l.ids();
        self.far.shows = l.show_ids();
        self.far.posters = l.shows.iter().filter(|s| s.poster).filter_map(|s| Some((l.key(s)?, far::poster(&s.id)?))).collect();
    }

    fn far_told(&mut self, n: far::News) {
        match n {
            far::News::State(s) => {
                let was = std::mem::replace(&mut self.far.state, s).how;
                if self.far.asking && (self.far.state.how == far::How::On || !self.far.state.error.is_empty()) {
                    self.far.asking = false;
                    if self.far.state.error.is_empty() {
                        let name = self.far_name();
                        self.toast(&format!("Connected to {name}"));
                        if let Some(ui) = self.ui() {
                            ui.set_far_password(ss(""));
                        }
                    }
                }
                tlog(&format!("connection: {was:?} -> {:?} {}", self.far.state.how, self.far.state.error));
                self.render_far();
                self.there_poll();
                self.render_downloads();
            }
            far::News::Library(l) => {
                self.far_take(&l);
                let mut infos: HashMap<String, meta::ShowMeta> = l.shows.iter().filter_map(|s| Some((l.key(s)?, s.info.clone()?))).collect();
                let mut art = Vec::new();
                for (key, m) in &infos {
                    // Read again since: a picture may have changed under its name.
                    let again = self.meta.shows.get(key).is_some_and(|had| had.fetched != m.fetched);
                    art.extend(far::pictures(m).map(|(first, p)| far::Wanted { first, name: p.clone(), info: true, again: again && first < 2 }));
                }
                art.extend(l.shows.iter().filter(|s| s.poster).map(|s| far::Wanted { first: 0, name: s.id.clone(), info: false, again: false }));
                self.meta.shows.retain(|k, _| !far::is_far(k));
                self.meta.shows.extend(infos.drain());
                self.meta.titles.retain(|f, _| !far::is_far(f));
                for s in &l.shows {
                    let Some(k) = l.key(s) else { continue };
                    self.meta.titles.extend(s.videos.iter().filter_map(|v| Some((l.file(&k, v), v.title.clone()?))));
                }
                self.meta.save();
                far::fetch(art, self.meta.cache_dir.clone(), |n| {
                    let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.far_told(n)));
                });
                self.far_watched(l.progress, true);
                self.store.save();
                self.show_library();
                self.render_far();
                self.there_play();
                self.render_downloads();
            }
            far::News::Watched { progress, all } => {
                if self.far_watched(progress, all) {
                    self.store.save();
                    self.show_library();
                }
            }
            far::News::Pictures => {
                self.art.retry();
                self.show_library();
            }
        }
    }

    /// Takes over what was watched elsewhere. `all`: it's everything the
    /// server knows, so what's newer here goes there.
    fn far_watched(&mut self, theirs: std::collections::BTreeMap<String, library::Progress>, all: bool) -> bool {
        let paths: HashMap<&str, &str> = self.far.ids.iter().map(|(f, id)| (id.as_str(), f.as_str())).collect();
        if all {
            for (file, p) in self.store.progress.iter().filter(|(f, _)| far::is_far(f) && self.file.as_deref() != Some(f.as_str())) {
                let Some(id) = self.far.ids.get(file) else { continue };
                match theirs.get(id) {
                    Some(t) if t.updated + 10 >= p.updated || t.watched == p.watched && (t.pos - p.pos).abs() < 1.0 => {}
                    had => {
                        // (In this order: "not watched" also sets it back to its start.)
                        if had.is_some_and(|t| t.watched) != p.watched {
                            far::set_watched(id.clone(), p.watched);
                        }
                        if p.dur > 0.0 {
                            far::at(far::At { id: id.clone(), key: String::new(), pos: p.pos, dur: p.dur, end: false });
                        }
                    }
                }
            }
        }
        let theirs: Vec<(String, library::Progress)> = theirs.into_iter().filter_map(|(id, p)| Some((paths.get(id.as_str())?.to_string(), p))).collect();
        far::merge(&mut self.store.progress, theirs.into_iter(), self.file.as_deref())
    }

    fn far_at(&self, file: &str, key: &str, (pos, dur): (f64, f64), end: bool) {
        if let Some(id) = self.far.ids.get(file) {
            far::at(far::At { id: id.clone(), key: key.into(), pos, dur, end });
        }
    }

    /// Settings > Connect to a server > Disconnect: the server's shows go
    /// from here; there, nothing changes.
    fn far_leave(&mut self) {
        if self.file.as_deref().is_some_and(far::is_far) {
            self.close_player();
        }
        far::leave();
        self.far = Far::default();
        if let Some(c) = &self.there.adding {
            c.store(true, Ordering::Relaxed);
        }
        self.there = Default::default();
        // Without a server there's nothing to choose: this PC downloads again.
        self.store.torrents.there = false;
        self.store.far.clear();
        self.store.progress.retain(|f, _| !far::is_far(f));
        self.store.show_settings.retain(|k, _| !far::is_far(k));
        self.store.show_tracks.retain(|k, _| !far::is_far(k));
        self.store.save();
        self.meta.shows.retain(|k, _| !far::is_far(k));
        self.meta.titles.retain(|f, _| !far::is_far(f));
        self.meta.save();
        self.show_library();
        self.render_far();
        self.toast("Disconnected. Nothing on the server was changed.");
    }

    fn render_far(&self) {
        let Some(ui) = self.ui() else { return };
        let s = &self.far.state;
        let videos = self.far.ids.len();
        let (status, note) = match s.how {
            far::How::None => (String::new(), String::new()),
            far::How::Joining => (format!("Looking for {}…", self.far_name()), String::new()),
            far::How::On => (
                format!("Connected to {}", self.far_name()),
                format!("{videos} video{} · {}{}", if videos == 1 { "" } else { "s" }, s.address, if s.away { " · over a VPN, not your home network: big files may be too much for it" } else { " · on your home network" }),
            ),
            far::How::Off => (format!("{} doesn’t answer", self.far_name()), "Is that PC on, and its media server running? VRV keeps looking for it.".into()),
            far::How::Stranger => (format!("{} doesn’t know this PC any more", self.far_name()), "Disconnect, then sign in again.".into()),
        };
        ui.set_far(FarView {
            joined: s.how != far::How::None,
            on: s.how == far::How::On,
            warn: matches!(s.how, far::How::Off | far::How::Stranger) || s.how == far::How::On && s.away,
            busy: self.far.asking,
            status: ss(status),
            note: ss(note),
            error: ss(&s.error),
        });
    }

    /// Plays a video that's on the server: it's opened there first, then the
    /// engine reads its file from there.
    fn far_play(&mut self, file: &str) {
        let Some(id) = self.far.ids.get(file).cloned() else {
            self.file = None;
            self.place_video();
            return self.toast("The server doesn’t have this video any more");
        };
        if let Some(ui) = self.ui() {
            ui.set_video_hint(ss(format!("Opening it on {}…", self.far_name())));
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.torrent_prepare = Some(cancel.clone());
        let (path, subs) = (file.to_string(), self.store.playback.auto_subs);
        std::thread::spawn(move || {
            let r = far::open(&id, &|| !cancel.load(Ordering::Relaxed));
            let opened = r.as_ref().ok().cloned();
            let f = path.clone();
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    if a.file.as_deref() != Some(path.as_str()) || cancel.load(Ordering::Relaxed) {
                        return;
                    }
                    a.torrent_prepare = None;
                    let from = a.far.from.take();
                    match r {
                        Ok(o) => {
                            let url = o.file.clone();
                            a.far.open = Some((path.clone(), o));
                            a.far.told = None;
                            a.load_chapters(&path, &url);
                            a.open_source(&path, &url);
                            if from.is_some() {
                                a.resume = from;
                            }
                        }
                        Err(e) => {
                            a.file = None;
                            a.place_video();
                            if let Some(ui) = a.ui() {
                                ui.set_video_hint(ss(&e));
                            }
                            a.toast(&e);
                        }
                    }
                })
            });
            // The subtitle files beside it, once the video is on its way.
            let Some(o) = opened.filter(|_| subs) else { return };
            let found = far::subtitles(&o);
            if found.is_empty() {
                return;
            }
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    if a.file.as_deref() != Some(f.as_str()) {
                        return;
                    }
                    if let Some(e) = &a.engine {
                        let n = found.iter().filter(|p| e.add_subtitle_file(&p.to_string_lossy()).is_ok()).count();
                        if n > 0 {
                            a.toast(&format!("Loaded {n} subtitle file{} from the server", if n == 1 { "" } else { "s" }));
                        }
                    }
                })
            });
        });
    }

    /// The server was restarted while it sent a video, or was gone for longer
    /// than the engine waits: what was read before has played out, and the
    /// video is opened again where it stopped. True: so nothing ended.
    fn far_again(&mut self, file: &str, s: &player::Snapshot) -> bool {
        use player::Transport;
        if self.far.open.as_ref().is_none_or(|o| o.0 != file) {
            return false;
        }
        if self.far.from.is_some() {
            return true;
        }
        let at = s.position_s;
        let broke = matches!(s.transport, Transport::Ended | Transport::Failed) && !s.status.is_empty();
        if !broke || !self.resumed || s.duration_s <= 0.0 || at > s.duration_s - 5.0 {
            return false;
        }
        // Not twice at one place: then it's the file.
        if self.far.again.as_ref().is_some_and(|(f, t)| f == file && (t - at).abs() < 3.0) {
            return false;
        }
        tlog(&format!("connection: {} broke off at {at:.1} s, opened again: {}", file, s.status));
        self.store.record(file, at, s.duration_s);
        self.store.save();
        self.far.again = Some((file.to_string(), at));
        self.far.from = Some(at);
        // Its tracks are picked anew, as `play` does it.
        self.tracks = Tracks::default();
        self.sub_offset = 0;
        let kept = self.track_key.as_ref().and_then(|k| self.store.show_tracks.get(k));
        self.audio_pick_pending = kept.is_some_and(|m| m.audio.is_some());
        self.sub_pick_pending = kept.is_some_and(|m| m.subtitle.is_some());
        self.toast(&format!("Connecting to {} again…", self.far_name()));
        self.far_play(file);
        true
    }

    /// Where a video is read from: its file, or its address on the server.
    fn source_of<'a>(&'a self, file: &'a str) -> &'a str {
        self.far.open.as_ref().filter(|o| o.0 == file).map_or(file, |o| o.1.file.as_str())
    }

    fn server_begin(&mut self) {
        SERVER_ON.store(self.store.server.on, Ordering::Relaxed);
        if self.store.server.on {
            self.server_start();
        }
        self.render_server();
        crate::server::follow(
            &SERVER_ON,
            |s| {
                let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.server_told(s)));
            },
            |p| {
                let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.server_watched(p)));
            },
            |p| {
                let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.server_picked(p)));
            },
            // It renamed files: reading the folders goes after them.
            || {
                let _ = slint::invoke_from_event_loop(|| with_app(|a| a.refresh_library()));
            },
        );
    }

    fn server_start(&mut self) {
        self.server_since = Instant::now();
        self.server_error = crate::server::start().err();
        if let Some(e) = &self.server_error {
            tlog(e);
        }
    }

    fn server_switch(&mut self, on: bool) {
        self.store.server.on = on;
        self.store.save();
        SERVER_ON.store(on, Ordering::Relaxed);
        self.server_code = None;
        self.server_error = None;
        if on {
            self.server_start();
        } else {
            self.server = None;
            // It takes a moment to end what it's sending.
            std::thread::spawn(crate::server::stop);
        }
        self.render_server();
    }

    fn server_told(&mut self, s: Option<crate::server::State>) {
        let s = s.filter(|_| self.store.server.on);
        // Someone used the code: it's gone.
        if let (Some((_, had, _)), Some(now)) = (&self.server_code, &s)
            && now.devices > *had
        {
            self.server_code = None;
            self.toast("A device signed in to the media server.");
        }
        if self.server_code.as_ref().is_some_and(|c| Instant::now() > c.2) {
            self.server_code = None;
        }
        self.server = s;
        self.render_server();
    }

    /// What was watched on other devices.
    fn server_watched(&mut self, p: std::collections::BTreeMap<String, library::Progress>) {
        let playing = self.file.clone();
        let p = p.into_iter().map(|(f, x)| (self.called(f), x)).collect();
        if crate::server::merge(&mut self.store.progress, p, playing.as_deref()) {
            self.store.save();
            // While a video plays here the lists wait until it's closed.
            if playing.is_none() {
                self.show_library();
            }
        }
    }

    /// What was renamed on its pages: VRV's records of those files go along.
    /// True when some did.
    fn server_renamed(&mut self) -> bool {
        let dir = crate::server::data();
        let when = rename::Told::when(&dir);
        let news = when != self.renamed_there.0;
        if news {
            self.renamed_there = (when, rename::Told::read(&dir));
        }
        let told = &self.renamed_there.1;
        if told.is_empty() {
            return false;
        }
        let any = go_along(&mut self.store, &mut self.meta, &|p| told.now(p), if news { told.titles() } else { Vec::new() });
        if any {
            tlog("renamed on the server: VRV's records went along");
            if let Page::Show(key) = &self.page
                && let Some(to) = told.now(key)
            {
                self.page = Page::Show(to);
            }
        }
        any
    }

    /// What a file or a folder is called now, where whoever says it doesn't
    /// know yet that VRV renamed it.
    fn called(&self, path: String) -> String {
        let here = |p: &str| self.view.shows.iter().any(|s| s.key == p || s.episodes.iter().any(|e| e.file == p));
        match self.renamed_here.leads(&path) {
            Some(to) if !here(&path) && here(&to) => to,
            _ => path,
        }
    }

    /// Its pages in this PC's browser, signed in (or its set-up).
    fn server_open(&mut self) {
        let ready = self.server.as_ref().is_some_and(|s| s.ready);
        std::thread::spawn(move || {
            if let Some(url) = crate::server::own_page(ready) {
                crate::display::open_url(&url);
            }
        });
    }

    fn server_new_code(&mut self) {
        let devices = self.server.as_ref().map_or(0, |s| s.devices);
        std::thread::spawn(move || {
            let Some(l) = crate::server::link() else { return };
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    a.server_code = Some((l, devices, Instant::now() + Duration::from_secs(590)));
                    a.render_server();
                })
            });
        });
    }

    fn render_server(&self) {
        let Some(ui) = self.ui() else { return };
        let on = self.store.server.on;
        let there = crate::server::exe().is_some();
        let (state, status, note) = match (&self.server, on) {
            (_, false) if !there => (0, "Not part of this copy of VRV".to_string(), "Installed releases have it.".to_string()),
            (_, false) => (0, "Off".into(), String::new()),
            (Some(s), _) if !s.ready => (2, "Almost there: choose its password".into(), "Your devices sign in with it once. Its set-up opens in your browser.".into()),
            (Some(s), _) => (
                3,
                "On".into(),
                match s.devices {
                    0 => "No device is signed in yet.".to_string(),
                    1 => "1 device is signed in.".into(),
                    n => format!("{n} devices are signed in."),
                },
            ),
            (None, _) => match &self.server_error {
                Some(e) => (4, "It isn’t running".into(), e.clone()),
                None if self.server_since.elapsed() < Duration::from_secs(12) => (1, "Starting…".into(), "Windows may ask whether it can use your network: allow it.".into()),
                None => (4, "It isn’t running".into(), "Switch it off and on again. Its log is server.log in VRV’s data folder.".into()),
            },
        };
        let code = self.server_code.as_ref();
        if let Some((l, _, _)) = code {
            ui.set_server_code_image(qr_image(l));
        }
        let strings = |v: Vec<String>| slint::ModelRc::new(slint::VecModel::from(v.into_iter().map(ss).collect::<Vec<_>>()));
        ui.set_server(ServerView {
            there,
            on,
            state,
            status: ss(status),
            note: ss(note),
            addresses: strings(self.server.as_ref().map(|s| s.addresses.clone()).unwrap_or_default()),
            watching: strings(self.server.as_ref().map(|s| s.watching.iter().map(|(who, what, how)| format!("{what} · {who} · {how}")).collect()).unwrap_or_default()),
            code: code.is_some(),
            code_address: ss(code.map(|(l, _, _)| format!("{}{}", l.addresses.first().map(String::as_str).unwrap_or(""), l.path)).unwrap_or_default()),
            keep: self.store.server.keep,
            with_windows: self.server.as_ref().is_some_and(|s| s.with_windows),
        });
    }

    // ---------------------------------------------------------------- background

    /// Settings > Appearance: this picture behind the pages. It is read,
    /// scaled and copied into VRV's folder on a worker thread (a large
    /// picture takes a moment).
    fn bg_set(&mut self, file: PathBuf) {
        if self.bg_busy {
            return;
        }
        self.bg_busy = true;
        self.bg_error = None;
        self.render_bg();
        let dir = library::data_dir();
        std::thread::spawn(move || {
            let r = crate::background::save(&file, &dir);
            let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.bg_saved(r, name)));
        });
    }

    fn bg_saved(&mut self, r: Result<slint::SharedPixelBuffer<slint::Rgba8Pixel>, String>, name: String) {
        self.bg_busy = false;
        match r {
            Ok(px) => {
                self.store.ui.background = true;
                self.store.ui.background_name = name;
                self.store.save();
                if let Some(ui) = self.ui() {
                    ui.set_bg_image(Image::from_rgba8(px));
                }
            }
            // The picture before it (or VRV's own background) stays.
            Err(e) => self.bg_error = Some(e),
        }
        self.render_bg();
    }

    /// Reset: VRV's own background again, and its copy of your picture goes.
    fn bg_reset(&mut self) {
        crate::background::remove(&library::data_dir());
        self.store.ui.background = false;
        self.store.ui.background_name.clear();
        self.store.save();
        self.bg_error = None;
        if let Some(ui) = self.ui() {
            ui.set_bg_image(Image::default());
        }
        self.render_bg();
    }

    /// The dimming slider: shown as it moves, saved when it's let go.
    fn bg_dim(&mut self, value: f32, done: bool) {
        self.store.ui.background_dim = crate::background::dim(value);
        if done {
            self.store.save();
        }
        self.render_bg();
    }

    /// At start: VRV's copy of your picture, read on a worker thread.
    fn bg_load(&mut self) {
        self.render_bg();
        if !self.store.ui.background {
            return;
        }
        let dir = library::data_dir();
        std::thread::spawn(move || {
            let px = crate::background::load(&dir);
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    match (px, a.ui()) {
                        (Some(px), Some(ui)) => ui.set_bg_image(Image::from_rgba8(px)),
                        // The copy is gone or unreadable: VRV's own background.
                        (None, _) => a.store.ui.background = false,
                        _ => {}
                    }
                    a.render_bg();
                })
            });
        });
    }

    fn render_bg(&self) {
        let Some(ui) = self.ui() else { return };
        let p = &self.store.ui;
        // The quieter text colours get lighter over a picture.
        ui.global::<crate::Theme>().set_custom_bg(p.background || p.winter == "lights");
        ui.set_bg(BgView {
            on: p.background,
            name: ss(&p.background_name),
            dim: p.background_dim,
            busy: self.bg_busy,
            error: ss(self.bg_error.clone().unwrap_or_default()),
        });
    }

    /// Settings > Appearance > Winter look.
    fn winter_pick(&mut self, word: &str) {
        self.store.ui.winter = ::winter::Look::of(word).word().into();
        self.store.save();
        self.winter_show();
    }

    fn winter_show(&mut self) {
        let Some(ui) = self.ui() else { return };
        self.winter.choose(::winter::Look::of(&self.store.ui.winter), &ui);
        ui.set_winter(ss(&self.store.ui.winter));
        self.render_bg();
        self.winter_run();
    }

    /// It moves only while the pages are seen and VRV is what's used.
    fn winter_run(&mut self) {
        let Some(ui) = self.ui() else { return };
        // Tests: nothing is in front on the desktop nobody sees.
        let test = std::env::var_os("VRV_TEST_WINTER").is_some();
        let seen = self.winter.on() && !self.player_visible && ui.get_app_visible() && !ui.window().is_minimized();
        if seen && (test || crate::winter::in_front()) && crate::winter::animations() {
            if !self.winter.timer.running() {
                self.winter.timer.start(TimerMode::Repeated, crate::winter::STEP, || with_app(|a| if let Some(ui) = a.ui() { a.winter.step(&ui) }));
                tlog("winter: moves");
            }
        } else {
            if self.winter.timer.running() {
                tlog("winter: rests");
            }
            self.winter.rest(&ui);
        }
    }

    // ---------------------------------------------------------------- rename

    /// What can't be renamed now: the files of torrents, VRV's own and the
    /// media server's (rqbit keeps a torrent's paths, so neither they nor a
    /// folder they are in can change name), and what's being watched, here or
    /// there.
    fn rename_in_use(&self) -> rename::InUse {
        let lists = [torrents::state_dir(), crate::server::data().join("torrents")];
        let held = lists.iter().flat_map(|d| torrent::held(&d.join("session"))).map(|p| p.to_string_lossy().into_owned());
        let there = self.server.iter().flat_map(|s| s.open.iter().cloned());
        rename::InUse::new(self.torrents.paths().into_iter().chain(held), self.file.iter().cloned().chain(there))
    }

    /// The library as rename.rs takes it.
    fn to_rename(&self) -> Vec<rename::Show> {
        let one = |s: &library::Show| {
            let m = self.matched(&s.key);
            let r = m.filter(|m| m.source == meta::Source::Tmdb).and_then(|m| m.tmdb.as_ref());
            let video = |e: &library::Episode| rename::Video {
                path: e.file.clone(),
                number: e.number,
                known: m.and_then(|m| Self::meta_ep_key(m, e).and_then(|k| m.title_at(k))).cloned(),
                spare: m.is_some_and(|m| Self::meta_ep_key(m, e).is_some_and(|k| m.fills_gap(k))),
                place: r.filter(|_| library::season_of(&e.file).is_none()).and_then(|r| r.key_of(&e.file, e.number)).map(tmdb_meta::season_and_episode),
            };
            rename::Show {
                key: s.key.clone(),
                videos: s.episodes.iter().map(video).collect(),
                is: m.map(|m| m.tmdb.as_ref().map_or_else(|| format!("anilist-{}", m.id.unwrap_or(0)), |r| r.dir_name())),
                tmdb: r.is_some(),
                film: r.is_some_and(|r| r.kind == tmdb::Kind::Movie),
                title: m.map(|m| m.title.clone()).unwrap_or_default(),
                original: m.map(|m| m.romaji.clone()).unwrap_or_default(),
                format: m.map(|m| m.format.clone()).unwrap_or_default(),
                year: m.and_then(|m| m.year),
                episodes: m.and_then(|m| m.episodes),
                seasons: r.map(|r| r.seasons.clone()).unwrap_or_default(),
            }
        };
        self.view.shows.iter().map(one).collect()
    }

    /// Settings > Library > Rename…, or Rename… on a show (`scope`: its folder).
    fn rename_open(&mut self, scope: Option<String>) {
        let undo = rename::load_log(&library::data_dir()).last().map(|b| b.what.clone());
        self.renamer = Some(Renamer { scope, undo, ..Default::default() });
        self.rename_plan();
    }

    /// Works out what renaming would do, on a worker thread (it looks into
    /// every season's folder). Nothing is changed.
    fn rename_plan(&mut self) {
        if self.renamer.is_none() {
            return;
        }
        self.rename_seq += 1;
        let seq = self.rename_seq;
        let shows = self.to_rename();
        // Files on the server are renamed on its own pages.
        let mut series = self.series();
        series.retain(|s| s.members.iter().all(|&i| !far::is_far(&shows[i].key)));
        // Folders that stay what they're called: the library's, and where
        // downloads go.
        let mut keep = self.view.folders.clone();
        keep.push(torrents::download_dir(&self.store.torrents).to_string_lossy().into_owned());
        let used = self.rename_in_use();
        let Some(r) = self.renamer.as_mut() else { return };
        let scope = r.scope.clone();
        r.busy = "Looking at your library…";
        r.plans.clear();
        r.open.clear();
        self.render_rename();
        std::thread::spawn(move || {
            let series: Vec<series::Series> = match &scope {
                Some(k) => series.into_iter().filter(|s| s.members.iter().any(|&i| shows[i].key == *k)).collect(),
                None => series,
            };
            let mut plans = rename::plan(&series, &shows, &keep, &used);
            // The whole library: the shows there is something to say about,
            // those with names to change first; no films.
            if scope.is_none() {
                plans.retain(|p| !p.film && !(p.idle() && p.warnings.is_empty() && p.notes.is_empty()));
            }
            plans.sort_by(|a, b| a.idle().cmp(&b.idle()).then_with(|| library::natural_cmp(&a.title.to_lowercase(), &b.title.to_lowercase())));
            let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.rename_planned(seq, plans)));
        });
    }

    fn rename_planned(&mut self, seq: u64, plans: Vec<rename::Plan>) {
        if seq != self.rename_seq {
            return;
        }
        let roots = self.view.folders.clone();
        let Some(r) = self.renamer.as_mut() else { return };
        tlog(&format!("rename plan: {} show(s)", plans.len()));
        for (i, p) in plans.iter().enumerate() {
            tlog(&format!("rename plan #{i} on={} {:?}: {} folder(s), {} episode(s), {} other file(s); warnings {:?}; notes {:?}", p.on, p.title, p.folders.len(), p.episodes, p.files.len() - p.episodes, p.warnings, p.notes));
            for f in p.folders.iter().chain(p.files.iter()) {
                tlog(&format!("rename plan #{i}   {:?} -> {:?}", rename::below(&f.from, &roots), rename::name(&f.to)));
            }
        }
        r.open = vec![false; plans.len()];
        r.plans = plans;
        r.busy = "";
        self.render_rename();
    }

    fn rename_toggle(&mut self, index: i32, on: bool) {
        let Some(r) = self.renamer.as_mut().filter(|r| r.busy.is_empty()) else { return };
        if let Some(p) = usize::try_from(index).ok().and_then(|i| r.plans.get_mut(i)) {
            p.on = on && !p.idle();
        }
        self.render_rename();
    }

    /// Show all / Show fewer of a show's files.
    fn rename_expand(&mut self, index: i32) {
        let Some(r) = self.renamer.as_mut() else { return };
        if let Some(o) = usize::try_from(index).ok().and_then(|i| r.open.get_mut(i)) {
            *o = !*o;
        }
        self.render_rename();
    }

    /// Tick all: every show with names to change, but not one with a warning
    /// (those are ticked one by one, after a look). Untick all: none.
    fn rename_all(&mut self, on: bool) {
        let Some(r) = self.renamer.as_mut().filter(|r| r.busy.is_empty()) else { return };
        for p in &mut r.plans {
            p.on = on && p.warnings.is_empty() && !p.idle();
        }
        self.render_rename();
    }

    /// Rename: the ticked shows, on a worker thread (rename.rs writes down what
    /// it is about to do, so VRV closed halfway still knows what it did).
    fn rename_apply(&mut self) {
        let used = self.rename_in_use();
        let Some(r) = self.renamer.as_mut().filter(|r| r.busy.is_empty()) else { return };
        let chosen: Vec<&rename::Plan> = r.plans.iter().filter(|p| p.on).collect();
        if chosen.is_empty() {
            return;
        }
        // The renames in the order to do them. What came into use since the
        // window opened keeps its name (`late` says so).
        let (items, late) = rename::order(&chosen, &used);
        let what = match chosen.as_slice() {
            [one] => one.title.clone(),
            many => format!("{} shows", many.len()),
        };
        r.busy = "Renaming…";
        r.renaming = true;
        r.result = None;
        tlog(&format!("rename apply: {} rename(s)", items.len()));
        self.render_rename();
        let dir = library::data_dir();
        std::thread::spawn(move || {
            let out = if items.is_empty() { Ok(rename::Outcome::default()) } else { rename::go(&dir, what, items, RENAME_PATIENCE) };
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    let (text, errors) = match out {
                        Err(e) => ("Nothing was renamed.".to_string(), vec![format!("The way back couldn't be written down: {e}")]),
                        Ok(o) => {
                            a.rename_moved(&o.done);
                            let folders = o.done.iter().filter(|d| d.folder).count();
                            let text = if o.done.is_empty() { "Nothing was renamed.".to_string() } else { format!("Renamed {}.", rename_count(folders, o.done.len() - folders)) };
                            (text, late.into_iter().chain(o.errors).collect())
                        }
                    };
                    a.rename_finish(text, errors);
                })
            });
        });
    }

    /// Undo the last rename: its names go back, on a worker thread.
    fn rename_undo(&mut self) {
        let used = self.rename_in_use();
        let Some(r) = self.renamer.as_mut().filter(|r| r.busy.is_empty()) else { return };
        r.busy = "Putting the names back…";
        r.renaming = true;
        r.result = None;
        tlog("rename undo");
        self.render_rename();
        let dir = library::data_dir();
        std::thread::spawn(move || {
            let out = rename::go_back(&dir, &used, RENAME_PATIENCE);
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    let (text, errors) = match out {
                        Err(e) => ("No name was put back.".to_string(), vec![format!("That couldn't be written down: {e}")]),
                        Ok(o) => {
                            let o = o.unwrap_or_default();
                            a.rename_moved(&o.done);
                            let n = o.done.len();
                            (if n == 0 { "No name was put back.".to_string() } else { format!("Put {n} name{} back.", if n == 1 { "" } else { "s" }) }, o.errors)
                        }
                    };
                    a.rename_finish(text, errors);
                })
            });
        });
    }

    /// VRV's own records of renamed files and folders move to the new names,
    /// and so does the show page that is open.
    fn rename_moved(&mut self, done: &[rename::Item]) {
        if done.is_empty() {
            return;
        }
        self.renamed_here = rename::Told::read(&library::data_dir());
        let steps = rename::Steps::of(done);
        go_along(&mut self.store, &mut self.meta, &|p| steps.now(p), rename::titles_of(done));
        if let Page::Show(key) = &self.page {
            if let Some(to) = steps.now(key) {
                self.page = Page::Show(to);
            }
        }
        if let Some(scope) = self.renamer.as_mut().and_then(|r| r.scope.as_mut()) {
            if let Some(to) = steps.now(scope) {
                *scope = to;
            }
        }
    }

    /// A rename or an undo is over: says what it did, reads the library
    /// again, and works out what there is to rename now.
    fn rename_finish(&mut self, mut text: String, errors: Vec<String>) {
        tlog(&format!("rename finished: {text} errors {errors:?}"));
        let undo = rename::load_log(&library::data_dir()).last().map(|b| b.what.clone());
        if let Some(r) = self.renamer.as_mut() {
            // The first few reasons; a long list says how many more.
            for e in errors.iter().take(4) {
                text.push(' ');
                text.push_str(e);
            }
            if errors.len() > 4 {
                text.push_str(&format!(" And {} more.", errors.len() - 4));
            }
            r.result = Some((text, !errors.is_empty()));
            r.renaming = false;
            r.busy = "";
            r.undo = undo;
        }
        self.refresh_library_now();
        self.rename_plan();
    }

    fn rename_close(&mut self) {
        // Not while names change: it closes when that is done.
        if self.renamer.as_ref().is_none_or(|r| r.renaming) {
            return;
        }
        self.renamer = None;
        self.rename_seq += 1;
        self.render_rename();
        if let Some(ui) = self.ui() {
            ui.invoke_focus_keys();
        }
    }

    fn render_rename(&self) {
        let Some(ui) = self.ui() else { return };
        let Some(r) = &self.renamer else { return ui.set_renamer(RenameView::default()) };
        let roots = &self.view.folders;
        // A show's first few files, or all of them once opened.
        const FEW: usize = 3;
        let line = |i: &rename::Item, from: String| RenameLine { from: ss(from), to: ss(rename::name(&i.to)) };
        let able = |p: &rename::Plan| !p.idle();
        let shows: Vec<RenameShow> = r
            .plans
            .iter()
            .enumerate()
            .map(|(n, p)| {
                let open = r.open.get(n).copied().unwrap_or(false);
                let shown = if open { p.files.len() } else { p.files.len().min(FEW) };
                let (eps, others) = (p.episodes, p.files.len() - p.episodes);
                let mut files = match eps {
                    0 => String::new(),
                    1 => "1 episode".to_string(),
                    n => format!("{n} episodes"),
                };
                if others > 0 {
                    files.push_str(&format!(" and {others} file{} that go{} with {}", if others == 1 { "" } else { "s" }, if others == 1 { "es" } else { "" }, if eps == 1 { "it" } else { "them" }));
                }
                RenameShow {
                    title: ss(&p.title),
                    on: p.on,
                    can: able(p),
                    folders: model(p.folders.iter().map(|i| line(i, rename::below(&i.from, roots))).collect()),
                    files: ss(files),
                    lines: model(p.files[..shown].iter().map(|i| line(i, rename::name(&i.from).to_string())).collect()),
                    more: (p.files.len() - shown) as i32,
                    open,
                    warnings: model(p.warnings.iter().map(|w| ss(w)).collect()),
                    notes: model(p.notes.iter().map(|n| ss(n)).collect()),
                }
            })
            .collect();
        let ticked: Vec<&rename::Plan> = r.plans.iter().filter(|p| p.on).collect();
        let (folders, files) = (ticked.iter().map(|p| p.folders.len()).sum::<usize>(), ticked.iter().map(|p| p.files.len()).sum::<usize>());
        let summary = if !ticked.is_empty() {
            format!("{} show{}: {}", ticked.len(), if ticked.len() == 1 { "" } else { "s" }, rename_count(folders, files))
        } else if r.plans.iter().any(able) {
            "Tick the shows to rename.".to_string()
        } else {
            String::new()
        };
        let looking = self.meta.busy();
        let note = if !self.meta.enabled {
            "Show info is turned off (Settings): VRV has no names to give while it is.".to_string()
        } else if looking > 0 {
            format!("VRV is still looking up {looking} show{}: open this window again when it’s done to see {} here.", if looking == 1 { "" } else { "s" }, if looking == 1 { "it" } else { "them" })
        } else {
            String::new()
        };
        ui.set_renamer(RenameView {
            open: true,
            shows: model(shows),
            busy: ss(r.busy),
            note: ss(note),
            summary: ss(summary),
            ticked: ticked.len() as i32,
            result: ss(r.result.as_ref().map(|x| x.0.as_str()).unwrap_or_default()),
            warn: r.result.as_ref().is_some_and(|x| x.1),
            can_undo: r.undo.is_some(),
            undo_label: ss(r.undo.as_ref().map(|w| format!("Undo last rename: {w}")).unwrap_or_default()),
        });
    }

    /// One step of VRV_TEST_RENAME (see test_hook).
    fn test_rename_step(&mut self, step: &str) {
        tlog(&format!("rename step {step:?}"));
        let (what, arg) = step.split_once(':').unwrap_or((step, ""));
        let n = arg.parse::<i32>().unwrap_or(0);
        match what {
            "open" if arg.is_empty() => self.rename_open(None),
            "open" => {
                let want = arg.to_lowercase();
                let key = self
                    .view
                    .shows
                    .iter()
                    .find(|x| self.show_title(x).to_lowercase().contains(&want) || x.key.to_lowercase().contains(&want))
                    .map(|x| x.key.clone());
                match key {
                    Some(k) => {
                        self.navigate(Page::Show(k.clone()));
                        self.rename_open(Some(k));
                    }
                    None => tlog("rename step: no such show"),
                }
            }
            "tick" => self.rename_toggle(n, true),
            "untick" => self.rename_toggle(n, false),
            "all" => self.rename_all(true),
            "none" => self.rename_all(false),
            "expand" => self.rename_expand(n),
            "apply" => self.rename_apply(),
            "undo" => self.rename_undo(),
            "close" => self.rename_close(),
            _ => tlog("rename step: unknown"),
        }
    }

    // ---------------------------------------------------------------- Discover

    /// The tab opened: its rows, fetched again after a quarter of an hour.
    fn discover_open(&mut self) {
        if let Some(kind) = self.discover_kind {
            return self.tmdb_open(kind);
        }
        if self.discover.needs_rows() {
            self.discover.loading = true;
            let _ = self.meta_jobs.send(meta::Job::Discover { request: discover::Request::Rows });
        }
        self.render_discover();
    }

    fn discover_retry(&mut self) {
        // A failed page of results: that page again.
        if let Some(kind) = self.discover_kind {
            let s = self.tmdb.shelf(kind);
            if s.search.is_some() && s.search_error.is_some() {
                return self.discover_more();
            }
            self.tmdb.shelf_mut(kind).loaded = None;
            return self.discover_open();
        }
        if self.discover.search.is_some() && self.discover.search_error.is_some() {
            return self.discover_more();
        }
        self.discover.loaded = None;
        self.discover_open();
    }

    /// The search box's text, for the tab on screen.
    fn discover_text(&mut self, text: String) {
        match self.discover_kind {
            Some(kind) => self.tmdb.shelf_mut(kind).filters.text = text,
            None => self.discover.filters.text = text,
        }
    }

    /// Enter in the search box, or Search: now, with the filters as set.
    fn discover_search(&mut self, q: String) {
        self.discover_text(q.trim().to_string());
        self.discover_apply();
    }

    /// Searches with the text and filters as set (the rows when nothing is).
    fn discover_apply(&mut self) {
        // A search still waiting for its 400 ms is this one.
        self.discover_wait += 1;
        if let Some(kind) = self.discover_kind {
            let f = self.tmdb.shelf(kind).filters.clone();
            if let Some(request) = self.tmdb.search_for(kind, f) {
                tlog(&format!("discover: asks TMDB for {request:?}"));
                self.tmdb_send(request);
            }
            return self.render_discover();
        }
        if let Some(request) = self.discover.search_for(self.discover.filters.clone()) {
            tlog(&format!("discover: asks for {request:?}"));
            let _ = self.meta_jobs.send(meta::Job::Discover { request });
        }
        self.render_discover();
    }

    /// A filter changed: drawn now, searched once nothing has changed for
    /// 400 ms. The text is what the search box holds, even before Enter.
    fn discover_soon(&mut self) {
        if let Some(text) = self.ui().map(|ui| ui.get_discover_query().trim().to_string()) {
            self.discover_text(text);
        }
        self.discover_wait += 1;
        let n = self.discover_wait;
        self.render_discover();
        Timer::single_shot(Duration::from_millis(400), move || {
            with_app(move |a| {
                if a.discover_wait == n {
                    a.discover_apply();
                }
            })
        });
    }

    /// The filter bar: "genre" (tick or untick that one), "genres" (none),
    /// "season", "format", "status", "sort" (that choice), "clear" (all).
    fn discover_filter(&mut self, kind: &str, i: i32) {
        let i = usize::try_from(i).unwrap_or(0);
        if let Some(media) = self.discover_kind {
            let s = self.tmdb.shelf_mut(media);
            match kind {
                "genre" => s.toggle_genre(i),
                "genres" => s.filters.genres.clear(),
                // A name search has one order (TMDB's best match): the sort
                // picked stays for the lists.
                "sort" if s.filters.text.trim().is_empty() => s.filters.sort = i.min(tmdb::sorts(media).len() - 1),
                "clear" => {
                    s.filters.clear();
                    s.year_bad = false;
                    if let Some(ui) = self.ui() {
                        ui.set_discover_year(ss(""));
                    }
                }
                _ => return,
            }
            return self.discover_soon();
        }
        let f = &mut self.discover.filters;
        match kind {
            "genre" => f.toggle_genre(i),
            "genres" => f.genres.clear(),
            "season" => f.season = i,
            "format" => f.format = i,
            "status" => f.status = i,
            "sort" => f.sort = i,
            "clear" => {
                f.clear();
                self.discover.year_bad = false;
                if let Some(ui) = self.ui() {
                    ui.set_discover_year(ss(""));
                }
            }
            _ => return,
        }
        self.discover_soon();
    }

    /// The year box changed: a year (or empty) searches; a year still being
    /// typed waits; anything else only marks the box.
    fn discover_year(&mut self, text: &str) {
        let (bad, year) = match self.discover_kind {
            Some(kind) => {
                let s = self.tmdb.shelf_mut(kind);
                (&mut s.year_bad, &mut s.filters.year)
            }
            None => (&mut self.discover.year_bad, &mut self.discover.filters.year),
        };
        let new = match discover::year_text(text) {
            discover::YearText::Any => None,
            discover::YearText::Year(y) => Some(y),
            discover::YearText::Typing => {
                *bad = false;
                return self.render_discover();
            }
            discover::YearText::Bad => {
                *bad = true;
                return self.render_discover();
            }
        };
        *bad = false;
        if *year == new {
            return self.render_discover();
        }
        *year = new;
        self.discover_soon();
    }

    /// Load more: the next page of results.
    fn discover_more(&mut self) {
        if let Some(kind) = self.discover_kind {
            if let Some(request) = self.tmdb.next_page(kind) {
                tlog(&format!("discover: asks TMDB for {request:?}"));
                self.tmdb_send(request);
            }
            return self.render_discover();
        }
        if let Some(request) = self.discover.next_page() {
            tlog(&format!("discover: asks for {request:?}"));
            let _ = self.meta_jobs.send(meta::Job::Discover { request });
        }
        self.render_discover();
    }

    /// Back to the lists: no text, no filters.
    fn discover_clear(&mut self) {
        self.discover_wait += 1;
        if let Some(kind) = self.discover_kind {
            let s = self.tmdb.shelf_mut(kind);
            s.filters = tmdb::Filters::default();
            s.year_bad = false;
            self.tmdb.search_for(kind, tmdb::Filters::default());
        } else {
            self.discover.filters = discover::Filters::default();
            self.discover.year_bad = false;
            self.discover.search_for(discover::Filters::default());
        }
        if let Some(ui) = self.ui() {
            ui.set_discover_query(ss(""));
            ui.set_discover_year(ss(""));
        }
        self.render_discover();
    }

    /// A show's page: drawn at once from what its card knew, completed
    /// (description, banner, episode titles) when AniList answers.
    fn discover_show(&mut self, id: i64) {
        let full = self.discover.shows.get(&id).is_some_and(|s| s.full);
        if !full && self.discover.pending.insert(id) {
            let _ = self.meta_jobs.send(meta::Job::Discover { request: discover::Request::Show(id) });
        }
        self.navigate(Page::DiscoverShow(id));
    }

    fn on_discover(&mut self, request: discover::Request, result: Result<Value, String>) {
        let error = result.as_ref().err().cloned();
        if !self.discover.accept(&request, result) {
            tlog(&format!("discover: dropped {request:?}"));
            return;
        }
        if let discover::Request::Search(f, page) = &request {
            let d = &self.discover;
            tlog(&format!("discover: page {page} of {}: {} shows in all, more {}, error {error:?}", f.summary(), d.results.len(), d.more));
        }
        match (&self.page, &request) {
            (Page::Discover, _) => self.render_discover(),
            (Page::DiscoverShow(id), discover::Request::Show(r)) if id == r => self.render_dshow(),
            _ => {}
        }
    }

    /// One VRV_TEST_DISCOVER step (see test_hook).
    fn test_discover_step(&mut self, step: &str) {
        let (what, arg) = step.split_once(':').unwrap_or((step, ""));
        tlog(&format!("discover step: {step}"));
        match what {
            "text" => {
                if let Some(ui) = self.ui() {
                    ui.set_discover_query(ss(arg));
                }
                self.discover_search(arg.to_string());
            }
            // kind:<anime | movie | tv>: that tab.
            "kind" => self.discover_set_kind(tmdb::Kind::parse(arg)),
            // open:<a card's key>: "movie:11", "tv:1396" or an AniList id.
            "open" => match tmdb::Id::parse(arg) {
                Some(id) => self.tmdb_title(id),
                None => self.discover_show(arg.parse().unwrap_or(0)),
            },
            // tvseason:<index in the list>: a show's season, on its page.
            "tvseason" => self.tmdb_season(arg.parse().unwrap_or(0)),
            "genre" => {
                let found = match self.discover_kind {
                    Some(kind) => self.tmdb.shelf(kind).genres.iter().position(|g| g.1.eq_ignore_ascii_case(arg)),
                    None => discover::GENRES.iter().position(|g| g.eq_ignore_ascii_case(arg)),
                };
                match found {
                    Some(i) => self.discover_filter("genre", i as i32),
                    None => tlog(&format!("discover step: no genre {arg:?}")),
                }
            }
            "year" => {
                if let Some(ui) = self.ui() {
                    ui.set_discover_year(ss(arg));
                }
                self.discover_year(arg);
            }
            "more" => self.discover_more(),
            "clear" => self.discover_filter("clear", 0),
            "back" => self.discover_clear(),
            kind => self.discover_filter(kind, arg.parse().unwrap_or(0)),
        }
    }

    /// Tests: the show whose title (the one shown, exact first) or folder has
    /// these words.
    fn test_show_key(&self, want: &str) -> Option<String> {
        let want = want.to_lowercase();
        let shows = &self.view.shows;
        shows
            .iter()
            .find(|x| self.show_title(x).to_lowercase() == want)
            .or_else(|| shows.iter().find(|x| self.show_title(x).to_lowercase().contains(&want)))
            .or_else(|| shows.iter().find(|x| x.key.to_lowercase().contains(&want)))
            .map(|x| x.key.clone())
    }

    /// Your library show matched to this TMDB title, if you have it.
    fn tmdb_library_key_for(&self, id: tmdb::Id) -> Option<String> {
        self.view.shows.iter().find(|s| self.matched(&s.key).and_then(|m| m.tmdb.as_ref()).is_some_and(|r| r.tmdb_id() == id)).map(|s| s.key.clone())
    }

    /// Your library show matched to this AniList id, if you have it.
    fn library_key_for(&self, id: i64) -> Option<String> {
        self.view.shows.iter().find(|s| self.meta.shows.get(&s.key).and_then(|m| m.id) == Some(id)).map(|s| s.key.clone())
    }

    fn discover_card(&mut self, s: &discover::Show) -> ShowCard {
        let title = s.title().to_string();
        let (c1, c2) = art::colors(&title);
        let img = self.art.url(&s.cover, Kind::Cover);
        ShowCard {
            key: ss(s.id.to_string()),
            initials: ss(art::initials(&title)),
            title: ss(title),
            sub: ss(s.card_sub()),
            preset: false,
            has_img: img.is_some(),
            img: img.unwrap_or_default(),
            c1,
            c2,
            owned: self.library_key_for(s.id).is_some(),
            far: false,
            ..Default::default()
        }
    }

    fn render_discover(&mut self) {
        if self.page != Page::Discover {
            return;
        }
        if let Some(kind) = self.discover_kind {
            return self.render_tmdb_discover(kind);
        }
        let pick = |ids: &[i64], d: &discover::Discover| -> Vec<discover::Show> { ids.iter().filter_map(|i| d.shows.get(i).cloned()).collect() };
        let rows: Vec<(&str, Vec<discover::Show>)> = self.discover.rows.iter().map(|(t, ids)| (*t, pick(ids, &self.discover))).collect();
        let results = pick(&self.discover.results, &self.discover);
        let d = &self.discover;
        // The first page's state shows under the search box; a later page's
        // error shows where Load more was.
        let first = d.page == 0;
        let (status, warn) = if let Some(f) = &d.search {
            match (&d.search_error, d.searching, results.is_empty()) {
                (Some(e), _, _) if first => (e.clone(), true),
                (_, true, _) if first => ("Searching AniList…".to_string(), false),
                (None, false, true) if f.filtered() => ("No anime on AniList has all of these. Try fewer filters.".into(), false),
                (None, false, true) => ("Nothing found on AniList. Try the English or Japanese title.".into(), false),
                _ => (String::new(), false),
            }
        } else if let Some(e) = &d.error {
            (e.clone(), true)
        } else if d.loading && rows.iter().all(|(_, s)| s.is_empty()) {
            ("Loading from AniList…".into(), false)
        } else {
            (String::new(), false)
        };
        let more_error = if first { String::new() } else { d.search_error.clone().unwrap_or_default() };
        let heading = match &d.search {
            Some(f) if !f.text.trim().is_empty() => format!("Results for {}", f.summary()),
            Some(f) => f.summary(),
            None => String::new(),
        };
        let f = &d.filters;
        let genres: Vec<DiscoverGenre> = discover::GENRES.iter().map(|g| DiscoverGenre { label: ss(g), on: f.genres.contains(g) }).collect();
        let index = |i: usize, len: usize| if i < len { i as i32 } else { 0 };
        let bar = DiscoverView {
            genres: model(genres),
            genres_text: ss(f.genres_label()),
            year_bad: d.year_bad,
            seasons: opts(discover::SEASONS),
            season_index: index(f.season, discover::SEASONS.len()),
            formats: opts(discover::FORMATS),
            format_index: index(f.format, discover::FORMATS.len()),
            statuses: opts(discover::STATUSES),
            status_index: index(f.status, discover::STATUSES.len()),
            sorts: opts(discover::SORTS),
            sort_index: index(f.sort, discover::SORTS.len()),
            filtered: f.filtered(),
            kind: ss("anime"),
            anime: true,
            lede: ss("New and popular anime from AniList. Open a show to find its episodes with your search plugins."),
            placeholder: ss("Search AniList for a show…"),
            ..Default::default()
        };
        let (loading, results_mode, searching, more, stale) = (d.loading, d.search.is_some(), d.searching, d.more, d.stale());
        let mut row_models = Vec::new();
        for (title, shows) in rows.into_iter().filter(|(_, s)| !s.is_empty()) {
            let cards: Vec<ShowCard> = shows.iter().map(|s| self.discover_card(s)).collect();
            row_models.push(DiscoverRow { title: ss(title), shows: model(cards) });
        }
        let results: Vec<ShowCard> = results.iter().map(|s| self.discover_card(s)).collect();
        let Some(ui) = self.ui() else { return };
        ui.set_discover(DiscoverView {
            loading,
            status: ss(status),
            warn,
            rows: model(row_models),
            results_mode,
            searching,
            heading: ss(heading),
            results: model(results),
            stale,
            more,
            more_error: ss(more_error),
            ..bar
        });
    }

    fn render_dshow(&mut self) {
        let Page::DiscoverShow(id) = self.page else { return };
        let loading = self.discover.pending.contains(&id);
        let error = self.discover.page_error.as_ref().filter(|(i, _)| *i == id).map(|(_, e)| e.clone()).unwrap_or_default();
        let Some(s) = self.discover.shows.get(&id).cloned() else {
            if let Some(ui) = self.ui() {
                ui.set_dshow(DiscoverDetail { found: false, loading, error: ss(error), source: ss("AniList"), ..Default::default() });
                ui.set_dshow_eps(model(Vec::new()));
            }
            return;
        };
        let title = s.title().to_string();
        let (c1, c2) = art::colors(&title);
        let img = self.art.url(&s.cover, Kind::Cover);
        let banner = self.art.url(&s.banner, Kind::Banner);
        let aired = s.aired();
        let mut numbers: Vec<u32> = (1..=aired.min(5000)).collect();
        // An airing show: the newest episode first.
        if matches!(s.status.as_str(), "RELEASING" | "HIATUS") {
            numbers.reverse();
        }
        let shown = numbers.len().min(500);
        let ep_note = if s.status == "NOT_YET_RELEASED" {
            "Not out yet, so there's nothing to find.".to_string()
        } else if aired == 0 {
            "AniList doesn't list its episodes: use Find torrents above.".to_string()
        } else if shown < numbers.len() {
            format!("{shown} of {} episodes listed; for another one, use Find torrents and add its number.", numbers.len())
        } else {
            String::new()
        };
        let movie = s.format == "MOVIE" && aired == 1;
        let mut eps = Vec::with_capacity(shown);
        for &n in numbers.iter().take(shown) {
            let (t, thumb) = s.episode_info.get(&n).cloned().unwrap_or_default();
            let th = if thumb.is_empty() { None } else { self.art.url(&thumb, Kind::Thumb) };
            eps.push(DiscoverEp {
                n: n as i32,
                label: ss(if movie { "The movie".to_string() } else { format!("Episode {n}") }),
                title: ss(t),
                has_thumb: th.is_some(),
                thumb: th.unwrap_or_default(),
            });
        }
        let detail = DiscoverDetail {
            found: true,
            loading,
            error: ss(error),
            id: ss(s.id.to_string()),
            romaji: ss(s.other_title()),
            facts: ss(s.facts()),
            genres: model(s.genres.iter().map(|g| ss(g)).collect()),
            desc: ss(&s.description),
            has_banner: banner.is_some(),
            banner: banner.unwrap_or_default(),
            has_img: img.is_some(),
            img: img.unwrap_or_default(),
            c1,
            c2,
            initials: ss(art::initials(&title)),
            airing: ss(s.airing_text(library::now() as i64)),
            library_key: ss(self.library_key_for(s.id).unwrap_or_default()),
            can_find: s.status != "NOT_YET_RELEASED",
            ep_note: ss(ep_note),
            title: ss(title),
            find_label: ss("Find torrents"),
            source: ss("AniList"),
            ..Default::default()
        };
        let Some(ui) = self.ui() else { return };
        ui.set_dshow(detail);
        ui.set_dshow_eps(model(eps));
    }

    // ------------------------------------------------- Films and TV (TMDB)

    /// The key Films and TV use: your own, else the one VRV carries.
    fn tmdb_auth(&self) -> Option<tmdb::Auth> {
        tmdb::key_for(&self.store.discover.tmdb_key)
    }

    /// Sends a request to TMDB (false without a key).
    fn tmdb_send(&mut self, request: tmdb::Request) -> bool {
        let Some(auth) = self.tmdb_auth() else { return false };
        self.tmdb_jobs.send(tmdb::Job { request, auth }).is_ok()
    }

    /// Anime, Films or TV, picked above Discover. Each keeps its own search;
    /// the boxes show the one picked.
    fn discover_set_kind(&mut self, kind: Option<tmdb::Kind>) {
        if self.discover_kind == kind {
            return;
        }
        // A search still waiting for its 400 ms was the other tab's.
        self.discover_wait += 1;
        self.discover_kind = kind;
        let (text, year) = match kind {
            Some(k) => {
                let f = &self.tmdb.shelf(k).filters;
                (f.text.clone(), f.year)
            }
            None => (self.discover.filters.text.clone(), self.discover.filters.year),
        };
        if let Some(ui) = self.ui() {
            ui.set_discover_query(ss(text));
            ui.set_discover_year(ss(year.map(|y| y.to_string()).unwrap_or_default()));
            ui.set_discover_scroll(0.0);
        }
        self.discover_open();
    }

    /// The Films or TV tab opened: its rows, fetched again after a quarter
    /// of an hour.
    fn tmdb_open(&mut self, kind: tmdb::Kind) {
        if self.tmdb.shelf(kind).needs_rows() && self.tmdb_send(tmdb::Request::Rows(kind)) {
            self.tmdb.shelf_mut(kind).loading = true;
        }
        self.render_discover();
    }

    /// A film's or a show's page: drawn at once from its card, completed
    /// when TMDB answers (then a show's season's episodes).
    fn tmdb_title(&mut self, id: tmdb::Id) {
        let full = self.tmdb.titles.get(&id).is_some_and(|t| t.full);
        let req = tmdb::Request::Title(id);
        if !full && !self.tmdb.pending.contains(&req) && self.tmdb_send(req.clone()) {
            self.tmdb.pending.insert(req);
        }
        self.tmdb_season_load(id);
        self.navigate(Page::TmdbTitle(id));
    }

    /// The season a show's page shows (the one picked, else the airing or
    /// first one): its episodes asked for if they weren't read yet.
    fn tmdb_season_load(&mut self, id: tmdb::Id) {
        let Some(t) = self.tmdb.titles.get(&id).filter(|t| t.full && id.kind == tmdb::Kind::Tv) else { return };
        let list = t.season_list();
        let picked = self.tmdb.season_shown.get(&id.id).copied().filter(|s| list.iter().any(|x| x.number == *s));
        let Some(season) = picked.or_else(|| t.first_season()) else { return };
        self.tmdb.season_shown.insert(id.id, season);
        let req = tmdb::Request::Season(id.id, season);
        if self.tmdb.episodes(id.id, season).is_none() && !self.tmdb.pending.contains(&req) && self.tmdb_send(req.clone()) {
            self.tmdb.pending.insert(req);
        }
    }

    /// A season picked on a show's page (its place in the season list).
    fn tmdb_season(&mut self, i: i32) {
        let Page::TmdbTitle(id) = self.page else { return };
        let Some(t) = self.tmdb.titles.get(&id) else { return };
        let Some(season) = usize::try_from(i).ok().and_then(|i| t.season_list().get(i).map(|s| s.number)) else { return };
        self.tmdb.season_shown.insert(id.id, season);
        self.tmdb_season_load(id);
        if let Some(ui) = self.ui() {
            ui.set_dshow_scroll(0.0);
        }
        self.render_tshow();
    }

    fn on_tmdb(&mut self, answer: tmdb::Answer) {
        let tmdb::Answer { request, results } = answer;
        if request == tmdb::Request::Check {
            return self.tmdb_checked(results.into_iter().next());
        }
        let failed: Vec<String> = results.iter().filter_map(|r| r.as_ref().err().cloned()).collect();
        if !self.tmdb.accept(&request, results) {
            tlog(&format!("tmdb: dropped {request:?}"));
            return;
        }
        if !failed.is_empty() {
            tlog(&format!("tmdb: {request:?}: {failed:?}"));
        }
        match &request {
            tmdb::Request::Rows(_) | tmdb::Request::Search(..) => {
                if let tmdb::Request::Rows(kind) = &request {
                    let s = self.tmdb.shelf(*kind);
                    let counts: Vec<String> = s.rows.iter().map(|(t, ids)| format!("{t} {}", ids.len())).collect();
                    tlog(&format!("tmdb: {} lists: {}; {} genres", kind.plural(), counts.join(", "), s.genres.len()));
                }
                if let tmdb::Request::Search(kind, ..) = &request {
                    let s = self.tmdb.shelf(*kind);
                    tlog(&format!("tmdb: page {} of a {} search: {} in all, more {}", s.page, kind.path(), s.results.len(), s.more));
                    // A name search filtered by genre kept nothing of that page: the next one.
                    if let Some(next) = self.tmdb.keep_looking(*kind) {
                        self.tmdb_send(next);
                    }
                }
                self.render_discover();
            }
            tmdb::Request::Title(id) => {
                self.tmdb_season_load(*id);
                if self.page == Page::TmdbTitle(*id) {
                    self.render_tshow();
                }
            }
            tmdb::Request::Season(show, _) => {
                if matches!(self.page, Page::TmdbTitle(id) if id.id == *show && id.kind == tmdb::Kind::Tv) {
                    self.render_tshow();
                }
            }
            tmdb::Request::Check => {}
        }
        if self.page == Page::Settings {
            self.render_tmdb_settings();
        }
    }

    fn tmdb_card(&mut self, t: &tmdb::Title, today: &str) -> ShowCard {
        let (c1, c2) = art::colors(&t.name);
        let img = self.art.url(&tmdb::image(&t.poster, tmdb::POSTER), Kind::Cover);
        ShowCard {
            key: ss(t.id.key()),
            initials: ss(art::initials(&t.name)),
            title: ss(&t.name),
            sub: ss(t.card_sub(today)),
            preset: false,
            has_img: img.is_some(),
            img: img.unwrap_or_default(),
            c1,
            c2,
            owned: self.tmdb_library_key_for(t.id).is_some(),
            far: false,
            ..Default::default()
        }
    }

    fn render_tmdb_discover(&mut self, kind: tmdb::Kind) {
        let today = tmdb::today();
        let s = self.tmdb.shelf(kind);
        let titles = &self.tmdb.titles;
        let pick = |ids: &[tmdb::Id]| -> Vec<tmdb::Title> { ids.iter().filter_map(|i| titles.get(i).cloned()).collect() };
        let rows: Vec<(&str, Vec<tmdb::Title>)> = s.rows.iter().map(|(t, ids)| (*t, pick(ids))).collect();
        let results = pick(&s.results);
        let what = kind.plural();
        // The first page's state shows under the search box; a later page's
        // error shows where Load more was.
        let first = s.page == 0;
        let (status, warn) = if let Some(f) = &s.search {
            match (&s.search_error, s.searching, results.is_empty()) {
                (Some(e), _, _) if first => (e.clone(), true),
                (_, true, true) => ("Searching TMDB…".to_string(), false),
                (_, true, _) if first => ("Searching TMDB…".to_string(), false),
                (None, false, true) if f.filtered() => (format!("No {what} on TMDB have all of these. Try fewer filters."), false),
                (None, false, true) => ("Nothing found on TMDB. Try another name, or the original title.".into(), false),
                _ => (String::new(), false),
            }
        } else if let Some(e) = &s.error {
            (e.clone(), true)
        } else if s.loading && rows.iter().all(|(_, t)| t.is_empty()) {
            ("Loading from TMDB…".into(), false)
        } else {
            (String::new(), false)
        };
        let more_error = if first { String::new() } else { s.search_error.clone().unwrap_or_default() };
        let heading = match &s.search {
            Some(f) if !f.text.trim().is_empty() => format!("Results for {}", s.summary(f, kind)),
            Some(f) => s.summary(f, kind),
            None => String::new(),
        };
        let f = &s.filters;
        let genres: Vec<DiscoverGenre> = s.genres.iter().map(|(id, name)| DiscoverGenre { label: ss(name), on: f.genres.contains(id) }).collect();
        // A name search has one order: TMDB's best match.
        let by_name = !f.text.trim().is_empty();
        let sorts = if by_name { opts([("", "Best match")]) } else { opts(tmdb::sorts(kind).iter().copied()) };
        let sort_index = if by_name { 0 } else { f.sort.min(tmdb::sorts(kind).len() - 1) as i32 };
        let own = tmdb::Auth::from_key(&self.store.discover.tmdb_key).is_some();
        let key_note = match (self.tmdb_auth().is_some(), self.tmdb.refused, own) {
            (false, ..) => "Films and TV come from TMDB (The Movie Database), which needs a key. Add yours in Settings > Show info: it's free at themoviedb.org.",
            (true, true, true) => "TMDB didn't take your key. Add another in Settings > Show info, or remove yours.",
            (true, true, false) => "TMDB didn't take the key VRV carries. Add your own in Settings > Show info: it's free at themoviedb.org.",
            _ => "",
        };
        let bar = DiscoverView {
            genres: model(genres),
            genres_text: ss(s.genres_label()),
            year_bad: s.year_bad,
            sorts,
            sort_index,
            filtered: f.filtered(),
            kind: ss(kind.path()),
            anime: false,
            needs_key: !key_note.is_empty(),
            key_note: ss(key_note),
            lede: ss(match kind {
                tmdb::Kind::Movie => "Popular and new films, from TMDB. Open one to find it with your search plugins.",
                tmdb::Kind::Tv => "Shows on TV and streaming, from TMDB. Open one to find its episodes with your search plugins.",
            }),
            placeholder: ss(format!("Search TMDB for a {}…", if kind == tmdb::Kind::Movie { "film" } else { "show" })),
            ..Default::default()
        };
        let (loading, results_mode, searching, more, stale) = (s.loading, s.search.is_some(), s.searching, s.more, s.stale());
        let mut row_models = Vec::new();
        for (title, list) in rows.into_iter().filter(|(_, l)| !l.is_empty()) {
            let cards: Vec<ShowCard> = list.iter().map(|t| self.tmdb_card(t, &today)).collect();
            row_models.push(DiscoverRow { title: ss(title), shows: model(cards) });
        }
        let results: Vec<ShowCard> = results.iter().map(|t| self.tmdb_card(t, &today)).collect();
        let Some(ui) = self.ui() else { return };
        ui.set_discover(DiscoverView {
            loading,
            status: ss(status),
            warn,
            rows: model(row_models),
            results_mode,
            searching,
            heading: ss(heading),
            results: model(results),
            stale,
            more,
            more_error: ss(more_error),
            ..bar
        });
    }

    /// A film's or a show's page; a show's has the season picked and its
    /// episodes out so far, each with Find.
    fn render_tshow(&mut self) {
        let Page::TmdbTitle(id) = self.page else { return };
        let today = tmdb::today();
        let loading = self.tmdb.pending.contains(&tmdb::Request::Title(id));
        let error = self.tmdb.page_error.as_ref().filter(|(i, _)| *i == id).map(|(_, e)| e.clone()).unwrap_or_default();
        let Some(mut t) = self.tmdb.titles.get(&id).cloned() else {
            if let Some(ui) = self.ui() {
                ui.set_dshow(DiscoverDetail { found: false, loading, error: ss(error), source: ss("TMDB"), ..Default::default() });
                ui.set_dshow_eps(model(Vec::new()));
            }
            return;
        };
        let (c1, c2) = art::colors(&t.name);
        let img = self.art.url(&tmdb::image(&t.poster, tmdb::POSTER), Kind::Cover);
        let banner = self.art.url(&tmdb::image(&t.backdrop, tmdb::BACKDROP), Kind::Banner);
        let seasons = t.season_list();
        let shown = self.tmdb.season_shown.get(&id.id).copied();
        let at = seasons.iter().position(|s| Some(s.number) == shown);
        let mut eps = Vec::new();
        let mut ep_note = String::new();
        let mut can_find = !t.upcoming(&today);
        let mut find_label = "Find torrents".to_string();
        if id.kind == tmdb::Kind::Tv {
            match (shown, at) {
                (Some(n), Some(i)) => {
                    let season_out = !seasons[i].date.is_empty() && seasons[i].date.as_str() <= today.as_str();
                    find_label = if n == 0 { "Find the specials".into() } else { format!("Find season {n}") };
                    let episodes = self.tmdb.episodes(id.id, n).cloned();
                    match episodes {
                        Some(all) => {
                            let out = tmdb::out(&all, season_out, &today);
                            can_find = !out.is_empty();
                            // The facts line's episode length: this season's usual one.
                            if t.runtime.is_none() {
                                t.runtime = tmdb::typical_minutes(&out);
                            }
                            for e in out.iter().take(500) {
                                let th = if e.still.is_empty() { None } else { self.art.url(&tmdb::image(&e.still, tmdb::STILL), Kind::Thumb) };
                                let title = match (e.name.is_empty(), e.date.is_empty()) {
                                    (false, false) => format!("{} · {}", e.name, e.date),
                                    (false, true) => e.name.clone(),
                                    _ => e.date.clone(),
                                };
                                eps.push(DiscoverEp {
                                    n: e.number as i32,
                                    label: ss(format!("Episode {}", e.number)),
                                    title: ss(title),
                                    has_thumb: th.is_some(),
                                    thumb: th.unwrap_or_default(),
                                });
                            }
                            ep_note = match (out.len(), all.len() - out.len()) {
                                (0, 0) => "TMDB lists no episodes for this season yet.".into(),
                                (0, _) => "No episode of this season is out yet.".into(),
                                (n, _) if n > 500 => format!("500 of {n} episodes listed; for another one, use Find above and add its number."),
                                (_, 0) => String::new(),
                                (_, 1) => "One more isn't out yet.".into(),
                                (_, later) => format!("{later} more aren't out yet."),
                            };
                        }
                        None => {
                            can_find = season_out;
                            ep_note = match &self.tmdb.season_error {
                                Some(((show, s), e)) if *show == id.id && *s == n => e.clone(),
                                _ => "Loading the episodes…".into(),
                            };
                        }
                    }
                }
                _ if t.full => {
                    can_find = false;
                    ep_note = "TMDB lists no seasons for this show yet.".into();
                }
                // Its seasons aren't in yet: Find waits for them.
                _ => can_find = false,
            }
        } else if t.upcoming(&today) {
            ep_note = "Not out yet, so there's nothing to find.".into();
        }
        let detail = DiscoverDetail {
            found: true,
            loading,
            error: ss(error),
            id: ss(id.key()),
            romaji: ss(if t.original != t.name { t.original.as_str() } else { "" }),
            facts: ss(t.facts()),
            genres: model(t.genres.iter().map(ss).collect()),
            desc: ss(&t.overview),
            has_banner: banner.is_some(),
            banner: banner.unwrap_or_default(),
            has_img: img.is_some(),
            img: img.unwrap_or_default(),
            c1,
            c2,
            initials: ss(art::initials(&t.name)),
            airing: ss(t.airing_text(&today)),
            library_key: ss(self.tmdb_library_key_for(id).unwrap_or_default()),
            can_find,
            ep_note: ss(ep_note),
            title: ss(&t.name),
            seasons: model(seasons.iter().map(|s| Opt { value: ss(s.number.to_string()), label: ss(s.label()) }).collect()),
            season_notes: model(seasons.iter().map(|s| ss(match s.episodes { 0 => String::new(), 1 => "1 episode".into(), n => format!("{n} episodes") })).collect()),
            season_index: at.map_or(0, |i| i as i32),
            find_label: ss(find_label),
            source: ss("TMDB"),
        };
        let Some(ui) = self.ui() else { return };
        ui.set_dshow(detail);
        ui.set_dshow_eps(model(eps));
    }

    /// Find for the film or show on screen: a show's episode `n` of the
    /// season shown, or the whole season; a film. It starts with the plugin
    /// chosen last for films and TV (one that finds by IMDb id, if none was).
    fn tmdb_find(&mut self, episode: Option<u32>) {
        let Page::TmdbTitle(id) = self.page else { return };
        let Some(t) = self.tmdb.titles.get(&id).cloned() else { return };
        self.finder.reload();
        self.finder.use_for_films(&self.store.torrents.film_plugin);
        let by_imdb = self.finder.plugin().is_some_and(|p| p.by_imdb);
        let season = self.tmdb.season_shown.get(&id.id).copied();
        let f = discover::Find::for_title(&t, season, episode, by_imdb);
        let query = f.query.clone();
        self.find = Some(f);
        if let Some(ui) = self.ui() {
            ui.set_find_query(ss(&query));
        }
        self.find_search(query);
    }

    // ------------------------------------------- Settings > Show info: TMDB

    /// Save in Settings: TMDB is asked about the key first; it's kept once
    /// TMDB takes it.
    fn tmdb_key_save(&mut self, text: String) {
        let key = tmdb::clean_key(&text).to_string();
        match tmdb::Auth::from_key(&key) {
            None if key.is_empty() => self.tmdb_note = Some(("Paste your key in the box first.".into(), true)),
            None => {
                self.tmdb_note = Some((
                    "That isn't a TMDB key. Copy the API Read Access Token (a long text with two dots in it) or the API key (32 letters and digits) from themoviedb.org > Settings > API.".into(),
                    true,
                ))
            }
            Some(auth) => {
                self.tmdb_checking = Some(key);
                self.tmdb_note = Some(("Asking TMDB about the key…".into(), false));
                let _ = self.tmdb_jobs.send(tmdb::Job { request: tmdb::Request::Check, auth });
            }
        }
        self.render_tmdb_settings();
    }

    /// TMDB's answer about a key from Settings.
    fn tmdb_checked(&mut self, result: Option<Result<Value, String>>) {
        let Some(key) = self.tmdb_checking.take() else { return };
        match result {
            Some(Ok(_)) => {
                self.store.discover.tmdb_key = key;
                self.store.save();
                self.tmdb.refused = false;
                self.tmdb_note = Some(("TMDB took your key: Films and TV use it now.".into(), false));
                // Lists that failed with the old key load again.
                for kind in [tmdb::Kind::Movie, tmdb::Kind::Tv] {
                    let s = self.tmdb.shelf_mut(kind);
                    if s.error.is_some() {
                        s.loaded = None;
                    }
                }
                if let Some(ui) = self.ui() {
                    ui.set_tmdb_key(ss(""));
                }
                // Films and TV folders that waited for a key.
                self.tmdb_lib_failed.clear();
                if self.tmdb_library_queue(false) + self.tmdb_names_queue() > 0 {
                    self.render_meta_status();
                }
            }
            Some(Err(e)) if e == tmdb::KEY_REFUSED => self.tmdb_note = Some(("TMDB didn't take that key: check that you copied all of it.".into(), true)),
            Some(Err(e)) => self.tmdb_note = Some((format!("{e} The key isn't saved: try Save again."), true)),
            None => {}
        }
        self.render_tmdb_settings();
    }

    fn tmdb_key_remove(&mut self) {
        self.store.discover.tmdb_key.clear();
        self.store.save();
        self.tmdb.refused = false;
        self.tmdb_note = Some((
            if tmdb::built_in().is_some() { "Your key is removed: Films and TV use VRV's own again." } else { "Your key is removed." }.into(),
            false,
        ));
        self.render_tmdb_settings();
        if self.tmdb_library_queue(false) + self.tmdb_names_queue() > 0 {
            self.render_meta_status();
        }
    }

    fn render_tmdb_settings(&mut self) {
        let own = tmdb::Auth::from_key(&self.store.discover.tmdb_key).is_some();
        let (status, warn) = match (&self.tmdb_note, own, tmdb::built_in().is_some(), self.tmdb.refused) {
            (Some(n), ..) => n.clone(),
            (None, true, _, true) => ("TMDB didn't take your key: add another, or remove it.".into(), true),
            (None, false, true, true) => ("TMDB didn't take VRV's own key: add yours.".into(), true),
            (None, true, _, false) => ("Uses your own key.".into(), false),
            (None, false, true, false) => ("Uses VRV's own key; you can add yours instead.".into(), false),
            (None, false, false, _) => ("No key yet: Discover's Films and TV and your Films and TV folders need one.".into(), true),
        };
        let Some(ui) = self.ui() else { return };
        ui.set_tmdb_info(TmdbInfo { status: ss(status), warn, own, checking: self.tmdb_checking.is_some() });
    }

    // ---------------------------------------------------------------- Find

    /// Find for the show on screen: episode `n`, or the whole show.
    fn find_open(&mut self, episode: Option<u32>) {
        let Page::DiscoverShow(id) = self.page else { return };
        let Some(show) = self.discover.shows.get(&id) else { return };
        let f = discover::Find::new(show, episode);
        let query = f.query.clone();
        self.find = Some(f);
        self.finder.reload();
        if let Some(ui) = self.ui() {
            ui.set_find_query(ss(&query));
        }
        self.find_search(query);
    }

    /// Searches with the chosen plugin over the torrents' network (the VPN),
    /// as the Downloads page does; the results are ranked for the episode.
    fn find_search(&mut self, query: String) {
        let Some(f) = self.find.as_mut() else { return };
        let query = query.trim().to_string();
        f.query = query.clone();
        let Some(plugin) = self.finder.plugin().cloned().filter(|_| !query.is_empty()) else { return self.render_find() };
        let interface = match torrents::choose_interface(&self.store.torrents) {
            Ok(i) => i,
            Err(Net::Waiting(n)) => {
                f.status = Some((format!("{n} isn't connected, so VRV won't search: searches use the torrents' network."), true));
                return self.render_find();
            }
            Err(_) => {
                f.status = Some(("Choose the network torrents may use first, on the Downloads page: searches use it too.".into(), true));
                return self.render_find();
            }
        };
        let category = self.finder.category();
        f.generation += 1;
        let generation = f.generation;
        f.busy = true;
        f.hits.clear();
        f.status = Some((format!("Searching {}…", plugin.name), false));
        self.render_find();
        std::thread::spawn(move || {
            let r = crate::finder::run(&plugin, &query, &category, interface.as_deref());
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    if let Some(f) = a.find.as_mut() {
                        f.done(generation, r);
                    }
                    a.render_find();
                })
            });
        });
    }

    /// One of the show's names (or a film's or show's IMDb id), picked above
    /// the results.
    fn find_title(&mut self, i: i32) {
        let Some(query) = self.find.as_ref().and_then(|f| f.queries.get(usize::try_from(i).ok()?).cloned()) else { return };
        if let Some(ui) = self.ui() {
            ui.set_find_query(ss(&query));
        }
        self.find_search(query);
    }

    /// A plugin picked in Find. For a film or a show it's kept as the one for
    /// films and TV, and the search becomes the one for that kind of plugin
    /// (by IMDb id or by name) unless you typed your own.
    fn find_plugin(&mut self, i: i32) {
        let Some(f) = self.find.as_ref() else { return };
        if f.tmdb {
            if let Some(name) = self.finder.pick_for_films(i)
                && self.store.torrents.film_plugin != name
            {
                self.store.torrents.film_plugin = name;
                self.store.save();
            }
        } else {
            self.finder.choose_plugin(i);
            self.keep_plugin_choice();
        }
        let Some(f) = self.find.as_ref() else { return };
        let by_imdb = self.finder.plugin().is_some_and(|p| p.by_imdb);
        let q = match f.query_for(by_imdb) {
            Some(q) if f.queries.contains(&f.query) => q,
            _ => f.query.clone(),
        };
        if let Some(ui) = self.ui() {
            ui.set_find_query(ss(&q));
        }
        self.find_search(q);
    }

    /// Saves which search plugin was chosen: Search and Find start with it
    /// next time, whatever else is in the plugins folder.
    fn keep_plugin_choice(&mut self) {
        if !self.finder.chosen.is_empty() && self.store.torrents.search_plugin != self.finder.chosen {
            self.store.torrents.search_plugin = self.finder.chosen.clone();
            self.store.save();
        }
    }

    fn find_close(&mut self) {
        // A film's or a show's Find showed the plugin for films and TV: the
        // one shown before comes back (Downloads > Search's, anime's).
        if self.find.take().is_some_and(|f| f.tmdb) {
            self.finder.restore();
        }
        self.render_find();
        if let Some(ui) = self.ui() {
            ui.invoke_focus_keys();
        }
    }

    /// Play, Download or Stream on a result: the torrent is added as from the
    /// Downloads page, then only the episode's file is taken from a batch
    /// (dl_resolved); Play downloads it and plays it while it downloads,
    /// Stream plays it without keeping it.
    fn find_get(&mut self, link: String, play: bool, stream: bool) {
        if self.torrents.resolving.is_some() || self.there.adding.is_some() {
            self.toast("Another torrent is still being added: try again in a moment");
            return;
        }
        let episode = self.find.as_ref().and_then(|f| f.episode);
        let anilist = self.find.as_ref().and_then(|f| f.anilist);
        let season = self.find.as_ref().filter(|f| f.tmdb).and_then(|f| f.season);
        let link = link.trim().trim_matches('"').to_string();
        // The server ticks the files and finds the show's folder by this.
        self.torrent_aim = self.find.as_ref().map(|f| {
            let is = match (self.page.clone(), f.anilist) {
                (Page::TmdbTitle(id), _) if f.tmdb => format!("{}-{}", id.kind.path(), id.id),
                (_, Some(id)) => format!("anilist-{id}"),
                _ => String::new(),
            };
            (link.clone(), there::Aim { title: f.show.clone(), is, films_tv: f.tmdb, season: f.season.filter(|_| !f.film), episode })
        });
        self.find_close();
        self.torrent_intent = Some((link.clone(), discover::Intent { episode, play, anilist, stream, season }));
        self.navigate(Page::Downloads);
        self.dl_add(link);
    }

    fn render_find(&mut self) {
        let Some(ui) = self.ui() else { return };
        let Some(f) = &self.find else {
            ui.set_find_view(FindView::default());
            return;
        };
        let plugins = self.finder.view();
        let note = match torrents::choose_interface(&self.store.torrents) {
            Ok(Some(i)) => format!("Searches and torrents go through {i}."),
            Ok(None) => "Searches and torrents may use any network (see the Downloads page).".into(),
            Err(_) => String::new(),
        };
        let note = if self.to_server() { format!("{note}{}{} downloads what you pick; Stream plays on this PC, over its own network.", if note.is_empty() { "" } else { " " }, self.far_name()) } else { note };
        let hits: Vec<FindHit> = f
            .hits
            .iter()
            .map(|h| FindHit {
                name: ss(&h.hit.name),
                cjk: discover::wide_script(&h.hit.name),
                info: ss(crate::finder::hit_info(&h.hit)),
                badges: model(h.badges().iter().map(|b| ss(b)).collect()),
                best: h.best,
                dim: h.dim(),
                link: ss(&h.hit.link),
                page: ss(&h.hit.page),
            })
            .collect();
        let (status, warn) = f.status.clone().unwrap_or_default();
        ui.set_find_view(FindView {
            open: true,
            show: ss(&f.show),
            sub: ss(f.subtitle()),
            titles: model(f.titles.iter().map(|t| ss(t)).collect()),
            has_plugins: plugins.has_plugins,
            folder: plugins.folder,
            plugins: plugins.plugins,
            plugin_index: plugins.plugin_index,
            busy: f.busy,
            status: ss(status),
            warn,
            note: ss(note),
            hits: model(hits),
        });
    }

    // ---------------------------------------------------------------- Delete

    /// The dialog that deletes a show, or the season its page is about.
    fn delete_open(&mut self, key: String) {
        if far::is_far(&key) {
            return self.delete_far(key, None);
        }
        let all = self.series();
        let shows = &self.view.shows;
        let Some((g, n)) = all.iter().find_map(|g| g.members.iter().position(|&i| shows[i].key == key).map(|n| (g, n))) else { return };
        let title = self.series_title(g, shows);
        // A season goes with what lies in its folder (its extras).
        let low = key.to_lowercase();
        let under = |k: &str| k.to_lowercase().strip_prefix(&low).is_some_and(|rest| rest.is_empty() || rest.starts_with('\\'));
        let season: Vec<usize> = g.members.iter().copied().filter(|&i| under(&shows[i].key)).collect();
        let of = |members: &[usize], label: String| Doomed {
            label,
            whole: members.len() == g.members.len(),
            videos: members.iter().flat_map(|&i| &shows[i].episodes).map(|e| e.file.clone()).collect(),
            folders: members.iter().map(|&i| shows[i].key.clone()).collect(),
            ..Default::default()
        };
        let mut choices = Vec::new();
        if season.len() < g.members.len() {
            choices.push(of(&season, g.labels[n].clone()));
        }
        let whole = if choices.is_empty() { title.clone() } else { "The whole show".into() };
        choices.push(Doomed { seasons: if g.seasons > 1 { g.seasons } else { 0 }, ..of(&g.members, whole) });
        let (seq, roots) = (self.delete_seq + 1, self.view.folders.clone());
        self.delete_seq = seq;
        self.deleting = Some(Deleting { key, title, busy: "Looking at the files…", ..Default::default() });
        self.render_delete();
        // A sleeping disk takes its time.
        std::thread::spawn(move || {
            for c in &mut choices {
                c.plan = delete::plan(&c.videos, &c.folders, &roots);
            }
            choices.retain(|c| c.plan.videos > 0);
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    let seq_now = a.delete_seq;
                    let Some(d) = a.deleting.as_mut().filter(|_| seq_now == seq) else { return };
                    d.busy = "";
                    if choices.is_empty() {
                        d.error = "Its files aren’t there any more.".into();
                    }
                    d.choices = choices;
                    a.render_delete();
                })
            });
        });
    }

    /// "Episode 5", or its title with the number before it.
    fn episode_name(&self, key: &str, e: &library::Episode) -> String {
        let title = self.episode_title(key, e);
        match e.number {
            Some(n) if title == e.title => format!("Episode {n}"),
            Some(n) => format!("{n} · {title}"),
            None => title,
        }
    }

    /// The same dialog for one episode, `file`, of the show `key`.
    fn delete_episode(&mut self, key: String, file: String) {
        let Some((s, e)) = self.view.shows.iter().find(|s| s.key == key).and_then(|s| Some((s, s.episodes.iter().find(|e| e.file == file)?))) else { return };
        let (title, label) = (self.show_title(s), self.episode_name(&key, e));
        let what = format!("{title}: {}", e.number.map_or(label.clone(), |n| format!("episode {n}")));
        if far::is_far(&key) {
            return self.delete_far(key, Some((file, what)));
        }
        let folders = Path::new(&file).parent().map(|p| p.to_string_lossy().into_owned()).into_iter().collect();
        let mut c = Doomed { label, videos: vec![file.clone()], folders, ..Default::default() };
        let (seq, roots) = (self.delete_seq + 1, self.view.folders.clone());
        self.delete_seq = seq;
        self.deleting = Some(Deleting { key, title: what, busy: "Looking at the file…", one: Some(file), ..Default::default() });
        self.render_delete();
        std::thread::spawn(move || {
            c.plan = delete::plan(&c.videos, &c.folders, &roots);
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    let seq_now = a.delete_seq;
                    let Some(d) = a.deleting.as_mut().filter(|_| seq_now == seq) else { return };
                    d.busy = "";
                    if c.plan.videos == 0 {
                        d.error = "Its file isn’t there any more.".into();
                    } else {
                        d.choices = vec![c];
                    }
                    a.render_delete();
                })
            });
        });
    }

    /// The same for one of the server's: it says what goes, and does it.
    /// `one`: only this file, and what that's called.
    fn delete_far(&mut self, key: String, one: Option<(String, String)>) {
        let Some(id) = self.far.shows.get(&key).cloned() else { return };
        let (one, what) = one.unzip();
        let ep = match &one {
            Some(f) => match self.far.ids.get(f) {
                Some(i) => Some(i.clone()),
                None => return,
            },
            None => None,
        };
        let title = what.unwrap_or_else(|| self.view.shows.iter().find(|s| s.key == key).map_or(String::new(), |s| self.show_title(s)));
        let seq = self.delete_seq + 1;
        self.delete_seq = seq;
        self.deleting = Some(Deleting { key, title, busy: "Looking at the files…", far: Some((id.clone(), far::Doomed::default())), one, ..Default::default() });
        self.render_delete();
        std::thread::spawn(move || {
            let r = ep.map_or_else(|| far::delete_look(&id), |e| far::delete_look_some(&id, &[e]));
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    let (seq_now, name) = (a.delete_seq, a.far_name());
                    let Some(d) = a.deleting.as_mut().filter(|_| seq_now == seq) else { return };
                    d.busy = "";
                    match r {
                        Ok(w) => {
                            if d.one.is_none() {
                                d.title = w.title.clone();
                            }
                            d.far = Some((id, w));
                        }
                        Err(e) => d.error = not_deleted(&e, &name),
                    }
                    a.render_delete();
                })
            });
        });
    }

    fn delete_far_go(&mut self) {
        let name = self.far_name();
        let Some(d) = self.deleting.as_mut().filter(|d| d.busy.is_empty()) else { return };
        let Some((id, g)) = d.far.as_ref().and_then(|(id, w)| Some((id.clone(), w.choices.get(d.index)?.clone()))) else { return };
        (d.busy, d.going) = ("Deleting…", true);
        d.error.clear();
        let (key, one) = (d.key.clone(), d.one.clone());
        self.render_delete();
        // What plays of it stops: its file is open.
        let mine = |s: &str| s == key || s.strip_prefix(key.as_str()).is_some_and(|r| r.starts_with('\\'));
        let shows: Vec<String> = if g.whole() { self.series().iter().find(|g| g.members.iter().any(|&i| self.view.shows[i].key == key)).map_or(Vec::new(), |g| g.members.iter().map(|&i| self.view.shows[i].key.clone()).collect()) } else { self.view.shows.iter().map(|s| s.key.clone()).filter(|k| mine(k)).collect() };
        if self.file.as_ref().is_some_and(|f| self.view.shows.iter().any(|s| shows.contains(&s.key) && s.episodes.iter().any(|e| e.file == *f && one.as_ref().is_none_or(|o| o == f)))) {
            self.close_player();
        }
        self.preview.hide();
        // Its page stays while there's more of it.
        let stays = one.is_some() && self.view.shows.iter().any(|s| s.key == key && s.episodes.len() > 1);
        std::thread::spawn(move || {
            let r = far::delete(&id, &g, false);
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| match r {
                    Ok(w) => {
                        a.deleting = None;
                        a.toast(&format!("{} is deleted: {} are free again on {name}", w.name, torrents::size(w.bytes)));
                        // Its library comes in a moment, without this.
                        if !stays && matches!(&a.page, Page::Show(k) if shows.contains(k)) {
                            a.navigate(Page::Library);
                        }
                        a.render_delete();
                    }
                    Err(e) => {
                        let Some(d) = a.deleting.as_mut() else { return a.toast(&not_deleted(&e, &name)) };
                        (d.busy, d.going, d.error) = ("", false, not_deleted(&e, &name));
                        a.render_delete();
                    }
                })
            });
        });
    }

    fn delete_pick(&mut self, index: i32) {
        if let Some(d) = self.deleting.as_mut().filter(|d| d.busy.is_empty()) {
            d.index = (index.max(0) as usize).min(d.len().saturating_sub(1));
        }
        self.render_delete();
    }

    fn delete_close(&mut self) {
        // While it's under way there is nothing to go back to.
        if self.deleting.as_ref().is_some_and(|d| d.going) {
            return;
        }
        self.deleting = None;
        self.render_delete();
        if let Some(ui) = self.ui() {
            ui.invoke_focus_keys();
        }
    }

    fn render_delete(&self) {
        let Some(ui) = self.ui() else { return };
        let Some(d) = &self.deleting else { return ui.set_deleting(DeleteView::default()) };
        if let Some((_, w)) = &d.far {
            let choices = w.choices.iter().map(|g| DeleteChoice { label: ss(&g.label), info: ss(&g.info), place: ss(&g.place) }).collect();
            return ui.set_deleting(DeleteView { open: true, title: ss(&d.title), choices: model(choices), index: d.index as i32, busy: ss(d.busy), error: ss(&d.error), more: ss(&w.more), at: ss(self.far_name()) });
        }
        let count = |n: usize, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
        let choices: Vec<DeleteChoice> = d
            .choices
            .iter()
            .map(|c| {
                let (info, place) = what_goes(&c.plan, c.seasons, &c.folders);
                DeleteChoice { label: ss(&c.label), info: ss(info), place: ss(place) }
            })
            .collect();
        let shared = d.choices.last().map_or(0, |c| self.torrents_with(&c.videos).len());
        let more = if shared == 0 { String::new() } else { format!("{} in Downloads has files of it. They aren’t shared or fetched again.", count(shared, "torrent")) };
        ui.set_deleting(DeleteView { open: true, title: ss(&d.title), choices: model(choices), index: d.index as i32, busy: ss(d.busy), error: ss(&d.error), more: ss(more), at: ss("") });
    }

    /// The torrents that have any of these files among those they fetch.
    fn torrents_with(&self, files: &[String]) -> Vec<torrent::Status> {
        self.torrents.statuses.iter().filter(|t| !t.stream && t.files.iter().any(|f| f.wanted && files.iter().any(|x| library::same_path(x, &t.folder.join(&f.path).to_string_lossy())))).cloned().collect()
    }

    fn delete_go(&mut self) {
        if self.deleting.as_ref().is_some_and(|d| d.far.is_some()) {
            return self.delete_far_go();
        }
        let Some(d) = self.deleting.as_mut().filter(|d| d.busy.is_empty()) else { return };
        let Some(c) = d.choices.get(d.index).cloned() else { return };
        (d.busy, d.going) = ("Deleting…", true);
        d.error.clear();
        let (title, key) = (d.title.clone(), d.key.clone());
        self.render_delete();
        // What plays of it stops: its file is open.
        if self.file.as_ref().is_some_and(|f| c.videos.iter().any(|v| library::same_path(v, f))) {
            self.close_player();
        }
        self.preview.hide();
        let (engine, sharing, roots) = (self.torrents.engine.clone(), self.torrents_with(&c.videos), self.view.folders.clone());
        std::thread::spawn(move || {
            let r = erase_here(engine.as_deref(), &sharing, &c.videos, &c.folders, &roots, &c.plan);
            let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.delete_done(title, key, c, r)));
        });
    }

    fn delete_done(&mut self, title: String, key: String, c: Doomed, r: Result<(), String>) {
        self.torrent_poll();
        if r.is_ok() {
            // Known without asking the drive; it's read after this.
            let gone: Vec<PathBuf> = c.plan.paths.iter().map(|p| p.0.clone()).collect();
            self.reading.turn += 1;
            self.disk.forget(&gone);
            self.show_library();
            self.refresh_library();
        } else {
            self.refresh_library_now();
        }
        let one = self.deleting.as_ref().is_some_and(|d| d.one.is_some());
        let name = if c.whole || one { title } else { format!("{title}, {}", c.label) };
        match r {
            Ok(()) => {
                self.deleting = None;
                self.toast(&format!("{name} is deleted: {} are free again", torrents::size(c.plan.bytes())));
                // Its page went with it: on to another season, or back.
                if matches!(&self.page, Page::Show(k) if *k == key) && !self.view.shows.iter().any(|s| s.key == key) {
                    let up = |k: &str| k.rsplit_once('\\').map(|x| x.0.to_lowercase());
                    let next = self.view.shows.iter().find(|s| !c.whole && up(&s.key) == up(&key) && self.view.folders.iter().all(|r| Some(r.trim_end_matches('\\').to_lowercase()) != up(&key))).map(|s| s.key.clone());
                    self.navigate(next.map_or(Page::Library, Page::Show));
                }
            }
            Err(e) => {
                let Some(d) = self.deleting.as_mut() else { return self.toast(&e) };
                (d.busy, d.going, d.error) = ("", false, e);
            }
        }
        self.render_delete();
    }

    // ---------------------------------------------------------------- Manage library

    /// Settings > Library > Manage…: the shows are there at once, their sizes
    /// once the disks were asked, and the server's once it answered.
    fn manage_open(&mut self) {
        self.manage_seq += 1;
        let sort = self.managing.as_ref().map_or(0, |m| m.sort);
        self.managing = Some(Manage { sort, ..Default::default() });
        if let Some(ui) = self.ui() {
            ui.set_manage_query(ss(""));
        }
        self.manage_look();
    }

    fn manage_look(&mut self) {
        let seq = self.manage_seq;
        let mut here: Vec<Entry> = Vec::new();
        for c in self.lib_cards.iter().filter(|c| !c.card.far) {
            let shows = || self.view.shows.iter().filter(|s| c.keys.contains(&s.key));
            let videos = shows().map(|s| s.episodes.len()).sum();
            let at = At::Here { videos: shows().flat_map(|s| &s.episodes).map(|e| e.file.clone()).collect(), folders: shows().map(|s| s.key.clone()).collect(), plan: Default::default() };
            here.push(Entry { title: c.card.title.to_string(), sub: c.card.sub.to_string(), done: c.card.done, watched_at: c.watched_at, added: c.added, card: Some(c.card.key.to_string()), at, bytes: 0, on: false, videos, open: false, eps: None, part: None });
        }
        let there = far::joined();
        let Some(m) = self.managing.as_mut() else { return };
        m.entries.clear();
        m.note.clear();
        m.waits = 1 + u8::from(there);
        m.arrange();
        self.render_manage();
        let roots = self.view.folders.clone();
        // A sleeping disk takes its time.
        std::thread::spawn(move || {
            for e in &mut here {
                if let At::Here { videos, folders, plan } = &mut e.at {
                    *plan = delete::plan(videos, folders, &roots);
                    e.bytes = plan.bytes();
                }
            }
            here.retain(|e| matches!(&e.at, At::Here { plan, .. } if plan.videos > 0));
            let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.manage_came(seq, Ok(here))));
        });
        if there {
            std::thread::spawn(move || {
                let r = far::manage();
                let _ = slint::invoke_from_event_loop(move || {
                    with_app(move |a| {
                        let name = a.far_name();
                        let r = r.map_err(|e| not_deleted(&e, &name)).map(|l| {
                            let card = |id: &str| a.lib_cards.iter().find(|c| c.card.far && c.keys.iter().any(|k| a.far.shows.get(k).is_some_and(|i| i == id)));
                            let videos = |c: &LibCard| a.view.shows.iter().filter(|s| c.keys.contains(&s.key)).map(|s| s.episodes.len()).sum();
                            l.into_iter()
                                .map(|w| {
                                    let c = card(&w.id);
                                    Entry { card: c.map(|c| c.card.key.to_string()), videos: c.map_or(0, videos), title: w.title, sub: w.sub, done: w.done, watched_at: w.watched_at, added: w.added, bytes: w.bytes, at: At::There { id: w.id, going: w.going }, on: false, open: false, eps: None, part: None }
                                })
                                .collect()
                        });
                        a.manage_came(seq, r);
                    })
                });
            });
        }
    }

    fn manage_came(&mut self, seq: u64, r: Result<Vec<Entry>, String>) {
        let now = self.manage_seq;
        let Some(m) = self.managing.as_mut().filter(|_| now == seq) else { return };
        m.waits = m.waits.saturating_sub(1);
        match r {
            Ok(l) => m.entries.extend(l),
            Err(e) => m.note = e,
        }
        m.arrange();
        self.render_manage();
    }

    /// A show's arrow: its episodes come below it, or go.
    fn manage_opened(&mut self, row: i32) {
        let seq = self.manage_seq;
        let Some(m) = self.managing.as_mut().filter(|m| m.free() && m.waits == 0) else { return };
        let Some((i, None)) = m.row(row) else { return };
        let e = &mut m.entries[i];
        if e.eps.is_some() {
            e.open = !e.open;
            m.arrange();
            return self.render_manage();
        }
        m.waits = 1;
        m.result = None;
        let at = e.at.clone();
        self.render_manage();
        let mut here: Vec<Ep> = Vec::new();
        if let At::Here { folders, .. } = &at {
            for g in self.series().iter().filter(|g| g.members.iter().any(|&i| folders.contains(&self.view.shows[i].key))) {
                for (p, &s) in g.members.iter().enumerate() {
                    let s = &self.view.shows[s];
                    let season = if g.members.len() > 1 { g.labels[p].clone() } else { String::new() };
                    here.extend(s.episodes.iter().map(|e| Ep { id: e.file.clone(), title: self.episode_name(&s.key, e), season: season.clone(), watched: e.watched, ..Default::default() }));
                }
            }
        }
        std::thread::spawn(move || {
            let r = match &at {
                At::Here { .. } => {
                    here.iter_mut().for_each(|e| e.bytes = std::fs::metadata(&e.id).map_or(0, |m| m.len()));
                    Ok(here)
                }
                At::There { id, .. } => far::episodes(id).map(|l| {
                    let title = |e: &far::One| match e.number {
                        Some(n) if e.title != format!("Episode {n}") => format!("{n} · {}", e.title),
                        _ => e.title.clone(),
                    };
                    l.into_iter().map(|e| Ep { title: title(&e), id: e.id, season: e.season, watched: e.watched, bytes: e.bytes, on: false }).collect()
                }),
            };
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    let (now, name) = (a.manage_seq, a.far_name());
                    let Some(m) = a.managing.as_mut().filter(|_| now == seq) else { return };
                    m.waits = 0;
                    match r {
                        Ok(l) => {
                            let e = &mut m.entries[i];
                            e.open = true;
                            e.eps = Some(l.into_iter().map(|x| Ep { on: e.on, ..x }).collect());
                        }
                        Err(e) => m.result = Some((not_deleted(&e, &name), true)),
                    }
                    m.arrange();
                    a.render_manage();
                })
            });
        });
    }

    /// The question before anything goes: what the ticked episodes take is
    /// looked for first.
    fn manage_ask(&mut self, on: bool) {
        let seq = self.manage_seq;
        let roots = self.view.folders.clone();
        let Some(m) = self.managing.as_mut().filter(|m| m.free() && m.waits == 0) else { return };
        m.sure = false;
        let some: Vec<(usize, Option<String>, Vec<String>)> = m.entries.iter().enumerate().filter(|x| x.1.some().next().is_some()).map(|(i, e)| (i, if let At::There { id, .. } = &e.at { Some(id.clone()) } else { None }, e.some().map(|x| x.id.clone()).collect())).collect();
        if !on || some.is_empty() {
            m.sure = on && m.ticked().next().is_some();
            return self.render_manage();
        }
        (m.waits, m.result) = (1, None);
        self.render_manage();
        std::thread::spawn(move || {
            let look = |there: &Option<String>, videos: &Vec<String>| match there {
                Some(id) => far::delete_look_some(id, videos).and_then(|d| d.choices.into_iter().next().ok_or(far::Trouble::Old)).map(|going| At::There { id: id.clone(), going }),
                None => {
                    let mut folders: Vec<String> = videos.iter().filter_map(|v| Path::new(v).parent()).map(|p| p.to_string_lossy().into_owned()).collect();
                    folders.dedup();
                    let plan = delete::plan(videos, &folders, &roots);
                    if plan.videos == 0 { Err(far::Trouble::Said("Their files aren’t there any more.".into())) } else { Ok(At::Here { videos: videos.clone(), folders, plan }) }
                }
            };
            let found: Vec<(usize, Result<At, far::Trouble>)> = some.iter().map(|(i, there, videos)| (*i, look(there, videos))).collect();
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    let (now, name) = (a.manage_seq, a.far_name());
                    let Some(m) = a.managing.as_mut().filter(|_| now == seq) else { return };
                    (m.waits, m.sure) = (0, true);
                    for (i, r) in found {
                        match r {
                            Ok(at) => m.entries[i].part = Some(at),
                            Err(e) => (m.sure, m.result) = (false, Some((format!("{}: {}", m.entries[i].title, not_deleted(&e, &name)), true))),
                        }
                    }
                    a.render_manage();
                })
            });
        });
    }

    /// Something in the list was changed by hand.
    fn manage_do(&mut self, f: impl FnOnce(&mut Manage)) {
        if let Some(m) = self.managing.as_mut().filter(|m| m.free()) {
            f(m);
            m.arrange();
            self.render_manage();
        }
    }

    fn manage_close(&mut self) {
        if self.managing.as_ref().is_some_and(|m| !m.free()) {
            return;
        }
        self.managing = None;
        self.manage_seq += 1;
        self.render_manage();
        if let Some(ui) = self.ui() {
            ui.invoke_focus_keys();
        }
    }

    /// The ticked ones go, one after another, on a worker thread.
    fn manage_go(&mut self) {
        let Some(m) = self.managing.as_mut().filter(|m| m.free() && m.sure && m.waits == 0) else { return };
        // The server's last: it reads its library again after them.
        let mut all: Vec<Entry> = m.ticked().filter(|e| e.goes().is_some()).cloned().collect();
        all.sort_by_key(Entry::there);
        if all.is_empty() {
            return;
        }
        m.going = "Deleting…".into();
        m.result = None;
        let open = self.file.as_ref().and_then(|f| self.view.shows.iter().find(|s| s.episodes.iter().any(|e| e.file == *f)).map(|s| (f, s.key.clone())));
        // One of the ticked episodes, or anything of a show that goes whole.
        let plays = open.is_some_and(|(f, k)| all.iter().any(|e| if e.on { self.manage_has(e, &k) } else { e.some().any(|x| x.id == *f || self.far.ids.get(f) == Some(&x.id)) }));
        if plays {
            self.close_player();
        }
        self.preview.hide();
        self.render_manage();
        let (engine, roots, name) = (self.torrents.engine.clone(), self.view.folders.clone(), self.far_name());
        let sharing: Vec<Vec<torrent::Status>> = all.iter().map(|e| if let Some(At::Here { videos, .. }) = e.goes() { self.torrents_with(videos) } else { Vec::new() }).collect();
        std::thread::spawn(move || {
            let (n, mut went, mut errors) = (all.len(), Vec::new(), Vec::new());
            for (i, e) in all.iter().enumerate() {
                if n > 1 {
                    let _ = slint::invoke_from_event_loop(move || {
                        with_app(move |a| {
                            if let Some(m) = a.managing.as_mut() {
                                m.going = format!("Deleting {} of {n}…", i + 1);
                            }
                            a.render_manage();
                        })
                    });
                }
                let r = match e.goes() {
                    Some(At::Here { videos, folders, plan }) => erase_here(engine.as_deref(), &sharing[i], videos, folders, &roots, plan),
                    Some(At::There { id, going }) => far::delete(id, going, i + 1 < n).map(|_| ()).map_err(|e| not_deleted(&e, &name)),
                    None => continue,
                };
                match r {
                    Ok(()) => went.push(e.clone()),
                    Err(why) => errors.push(format!("{}: {why}", e.name())),
                }
            }
            let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.manage_done(went, errors)));
        });
    }

    /// Whether a show page is one of this show's.
    fn manage_has(&self, e: &Entry, key: &str) -> bool {
        match &e.at {
            At::Here { folders, .. } => folders.iter().any(|f| f == key),
            At::There { .. } => self.lib_cards.iter().any(|c| Some(c.card.key.as_str()) == e.card.as_deref() && c.keys.iter().any(|k| k == key)),
        }
    }

    fn manage_done(&mut self, went: Vec<Entry>, errors: Vec<String>) {
        self.torrent_poll();
        let bytes: u64 = went.iter().map(Entry::going).sum();
        let parts: usize = went.iter().map(|e| e.some().count()).sum();
        let mut text = match went.as_slice() {
            [] => "Nothing was deleted.".to_string(),
            [one] => format!("{} {} deleted: {} are free again.", one.name(), if parts > 1 { "are" } else { "is" }, torrents::size(bytes)),
            l => format!("{} are deleted: {} are free again.", shows_and_episodes(l.iter().filter(|e| e.on).count(), parts), torrents::size(bytes)),
        };
        for e in errors.iter().take(4) {
            text.push(' ');
            text.push_str(e);
        }
        if errors.len() > 4 {
            text.push_str(&format!(" And {} more.", errors.len() - 4));
        }
        tlog(&format!("manage: {text}"));
        if matches!(&self.page, Page::Show(k) if went.iter().any(|e| e.on && self.manage_has(e, k))) {
            self.page = Page::Library;
        }
        // Known without asking the drive; it's read after this.
        let gone: Vec<PathBuf> = went.iter().filter_map(|e| if let Some(At::Here { plan, .. }) = e.goes() { Some(plan.paths.iter().map(|p| p.0.clone())) } else { None }).flatten().collect();
        if !gone.is_empty() {
            self.reading.turn += 1;
            self.disk.forget(&gone);
            self.show_library();
            self.refresh_library();
            // Its last episodes went, one by one.
            if matches!(&self.page, Page::Show(k) if !far::is_far(k) && !self.view.shows.iter().any(|s| s.key == *k)) {
                self.page = Page::Library;
            }
        }
        self.manage_seq += 1;
        if let Some(m) = self.managing.as_mut() {
            m.going.clear();
            m.sure = false;
            m.result = Some((text, !errors.is_empty()));
        }
        self.manage_look();
    }

    fn render_manage(&self) {
        let Some(ui) = self.ui() else { return };
        let Some(m) = &self.managing else { return ui.set_managing(ManageView::default()) };
        let name = self.far_name();
        let count = |n: usize| format!("{n} show{}", if n == 1 { "" } else { "s" });
        let mut high = 0.0;
        let rows: Vec<ManageRow> = m
            .shown
            .iter()
            .map(|&(i, ep)| {
                let e = &m.entries[i];
                let y = high;
                high += if ep.is_some() { 40.0 } else { 60.0 };
                if let Some(x) = ep.and_then(|k| e.eps.as_ref()?.get(k)) {
                    let title = if x.season.is_empty() { x.title.clone() } else { format!("{} · {}", x.season, x.title) };
                    return ManageRow { title: ss(title), size: ss(torrents::size(x.bytes)), on: x.on, y, ep: true, ..Default::default() };
                }
                let card = self.lib_cards.iter().map(|c| &c.card).find(|c| Some(c.key.as_str()) == e.card.as_deref()).cloned().unwrap_or_default();
                ManageRow { title: ss(&e.title), sub: ss(&e.sub), size: ss(torrents::size(e.bytes)), at: ss(if e.there() { name.as_str() } else { "" }), on: e.on, img: card.img, has_img: card.has_img, c1: card.c1, c2: card.c2, initials: ss(art::initials(&e.title)), y, ep: false, can_open: e.videos > 1, open: e.open, some: e.some().next().is_some() }
            })
            .collect();
        let (here, there) = (m.ticked().any(|e| !e.there()), m.ticked().any(Entry::there));
        let chosen: Vec<DeleteChoice> = if m.sure {
            m.ticked()
                .filter_map(|e| Some((e, e.goes()?)))
                .map(|(e, at)| match at {
                    At::Here { folders, plan, .. } => {
                        let (info, place) = what_goes(plan, 0, folders);
                        DeleteChoice { label: ss(e.name()), info: ss(info), place: ss(place) }
                    }
                    At::There { going, .. } => DeleteChoice { label: ss(e.name()), info: ss(&going.info), place: ss(format!("{name}: {}", going.place)) },
                })
                .collect()
        } else {
            Vec::new()
        };
        let (whole, parts) = m.count();
        let ticked = whole + parts;
        let what = match (whole, parts) {
            (1, 0) => "this show".into(),
            (0, 1) => "this episode".into(),
            (n, 0) => format!("these {}", count(n)),
            (0, n) => format!("these {n} episodes"),
            (n, k) => shows_and_episodes(n, k),
        };
        let busy = if !m.going.is_empty() { m.going.clone() } else if m.waits > 0 { "Looking at the files…".into() } else { String::new() };
        ui.set_managing(ManageView {
            open: true,
            rows: model(rows),
            sort: m.sort,
            all: ss(format!("{}, {} together", count(m.entries.len()), torrents::size(m.entries.iter().map(|e| e.bytes).sum()))),
            summary: ss(format!("{} · {}", shows_and_episodes(whole, parts), torrents::size(m.bytes()))),
            high,
            what: ss(what),
            note: ss(&m.note),
            ticked: ticked as i32,
            busy: ss(busy),
            result: ss(m.result.as_ref().map_or("", |r| r.0.as_str())),
            warn: m.result.as_ref().is_some_and(|r| r.1),
            sure: m.sure,
            chosen: model(chosen),
            places: ss(match (here, there) {
                (true, true) => format!("this PC and {name}"),
                (false, true) => name.clone(),
                _ => "this PC".into(),
            }),
        });
    }

    // ---------------------------------------------------------------- Fix match

    fn open_match(&mut self, key: String) {
        if far::is_far(&key) {
            return;
        }
        let Some(show) = self.view.shows.iter().find(|s| s.key == key).cloned() else { return };
        // It searches where the show's info comes from (the window can switch).
        self.match_source = self.wanted_source(&key);
        let named = match self.match_source {
            meta::Source::Anilist => self.wanted.get(&key).map(|w| w.query()).unwrap_or_default(),
            meta::Source::Tmdb => {
                let files: Vec<(String, Option<u32>)> = show.episodes.iter().map(|e| (e.file.clone(), e.number)).collect();
                tmdb_meta::folder_of(&key, &files, &self.store.folders).name
            }
        };
        let q = self
            .meta
            .shows
            .get(&key)
            .filter(|m| m.source == self.match_source)
            .map(|m| m.query.clone())
            .filter(|q| !q.is_empty())
            .or_else(|| (!named.is_empty()).then_some(named))
            .unwrap_or_else(|| show.title.clone());
        self.match_key = Some(key);
        if let Some(ui) = self.ui() {
            ui.set_match_title(ss(self.show_title(&show)));
            ui.set_match_query(ss(&q));
            ui.set_match_source(i32::from(self.match_source == meta::Source::Tmdb));
            ui.set_match_open(true);
        }
        self.match_search(q);
    }

    fn match_search(&mut self, q: String) {
        self.match_results.clear();
        self.match_status = ("Searching…".into(), false);
        self.render_match_results();
        if q.trim().is_empty() {
            return;
        }
        match self.match_source {
            meta::Source::Anilist => {
                let _ = self.meta_jobs.send(meta::Job::Search { query: q });
            }
            meta::Source::Tmdb => match self.tmdb_auth() {
                Some(auth) => {
                    let _ = self.tmdb_lib_jobs.send(tmdb_meta::Job::Search { query: q, auth });
                }
                None => {
                    self.match_status = ("TMDB needs a key: add one in Settings > Show info.".into(), true);
                    self.render_match_results();
                }
            },
        }
    }

    /// Fix match's AniList / TMDB switch: the same words, searched there.
    fn match_source_changed(&mut self, i: i32) {
        let source = if i == 1 { meta::Source::Tmdb } else { meta::Source::Anilist };
        if source == self.match_source {
            return;
        }
        self.match_source = source;
        let Some(ui) = self.ui() else { return };
        ui.set_match_source(i);
        let q = ui.get_match_query().to_string();
        self.match_search(q);
    }

    fn render_match_results(&mut self) {
        let Some(ui) = self.ui() else { return };
        if self.match_key.is_none() {
            return;
        }
        let results = self.match_results.clone();
        let rows: Vec<MatchResult> = results
            .iter()
            .map(|r| {
                let s = |k: &str| r.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                let title = s("title");
                let romaji = s("romaji");
                let mut info: Vec<String> = Vec::new();
                if let Some(y) = r.get("year").and_then(Value::as_i64) {
                    info.push(y.to_string());
                }
                if !s("format").is_empty() {
                    info.push(s("format").replace('_', " "));
                }
                if let Some(e) = r.get("episodes").and_then(Value::as_i64) {
                    info.push(format!("{e} episodes"));
                }
                let cover = self.art.url(&s("cover"), Kind::Small);
                MatchResult {
                    id: r.get("id").and_then(Value::as_i64).unwrap_or(0) as i32,
                    romaji: ss(if romaji != title { romaji } else { String::new() }),
                    title: ss(title),
                    info: ss(info.join(" · ")),
                    has_cover: cover.is_some(),
                    cover: cover.unwrap_or_default(),
                }
            })
            .collect();
        ui.set_match_results(model(rows));
        ui.set_match_status(ss(&self.match_status.0));
        ui.set_match_warn(self.match_status.1);
    }

    /// A Fix match result picked: `index` in the list, and its id.
    fn match_choose(&mut self, index: i32, id: i64) {
        let Some(key) = self.match_key.clone() else { return };
        let query = self.ui().map(|u| u.get_match_query().to_string()).unwrap_or_default();
        match self.match_source {
            meta::Source::Anilist => {
                let _ = self.meta_jobs.send(meta::Job::Fetch { key, id, manual: true, query });
            }
            meta::Source::Tmdb => {
                // Film or show: the result says (their ids overlap).
                let kind = usize::try_from(index)
                    .ok()
                    .and_then(|i| self.match_results.get(i))
                    .filter(|r| r.get("id").and_then(Value::as_i64) == Some(id))
                    .and_then(|r| r.get("kind").and_then(Value::as_str))
                    .and_then(tmdb::Kind::parse);
                let (Some(kind), Some(auth)) = (kind, self.tmdb_auth()) else { return };
                let files: Vec<(String, Option<u32>)> =
                    self.view.shows.iter().find(|s| s.key == key).map(|s| s.episodes.iter().map(|e| (e.file.clone(), e.number)).collect()).unwrap_or_default();
                let folder = tmdb_meta::folder_of(&key, &files, &self.store.folders);
                self.meta.start(&key);
                let _ = self.tmdb_lib_jobs.send(tmdb_meta::Job::Fetch { folder, id: tmdb::Id { kind, id }, manual: true, query, auth });
            }
        }
        self.close_match();
        self.render_meta_status();
        self.toast("Loading show info…");
    }

    fn match_none(&mut self) {
        let Some(key) = self.match_key.clone() else { return };
        // "Not this show": keep it unmatched; no automatic re-match.
        self.meta.accept(&key, meta::ShowMeta { source: self.match_source, manual: true, not_found: true, fetched: library::now(), ..Default::default() });
        self.close_match();
        self.show_library();
        self.toast("This show stays unmatched");
    }

    fn close_match(&mut self) {
        self.match_key = None;
        if let Some(ui) = self.ui() {
            ui.set_match_open(false);
            ui.invoke_focus_keys();
        }
    }

    // ---------------------------------------------------------------- player

    fn find_episode(&self, file: &str) -> Option<(library::Show, library::Episode)> {
        self.view.shows.iter().find_map(|s| s.episodes.iter().find(|e| e.file == file).map(|e| (s.clone(), e.clone())))
    }

    // ------------------------------------------------- from outside VRV

    /// Videos and subtitle files from Explorer, the command line, another
    /// VRV or a drop (shell.rs), once startup is done.
    fn shell_requests(&mut self) {
        if !self.booted {
            return;
        }
        for r in crate::shell::take() {
            if r.via == crate::shell::Via::OtherVrv {
                self.bring_to_front();
            }
            self.open_files(&r.files, r.via);
        }
    }

    /// Plays the first video of `files` and loads their subtitle files onto
    /// it (or onto the video playing).
    fn open_files(&mut self, files: &[PathBuf], via: crate::shell::Via) {
        use crate::shell::Kind;
        if files.is_empty() {
            return;
        }
        tlog(&format!("open: {} file(s) ({via:?})", files.len()));
        let (mut video, mut subs, mut not_opened) = (None, Vec::new(), Vec::new());
        for f in files {
            match crate::shell::kind(f) {
                Kind::Video if video.is_none() && f.is_file() => video = Some(f),
                Kind::Subtitle if f.is_file() => subs.push(f),
                _ => not_opened.push(f),
            }
        }
        if let Some(v) = video {
            let v = v.to_string_lossy().into_owned();
            tlog(&format!("open: playing {v}"));
            self.play(&v);
        }
        if !subs.is_empty() {
            if self.file.is_some() && self.player_visible {
                for s in subs {
                    self.load_subtitle_file(s);
                }
            } else {
                self.toast("Play a video first, then drop subtitle files on it");
            }
        }
        // One message for what wasn't opened.
        if let Some(f) = not_opened.first() {
            tlog(&format!("open: not opened {}", f.display()));
            let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| f.to_string_lossy().into_owned());
            let mut text = if !f.exists() {
                format!("Can't find {name}")
            } else if f.is_dir() {
                format!("{name} is a folder: to add it to your library, use Add folder")
            } else if crate::shell::kind(f) == Kind::Video {
                format!("VRV plays one video at a time, so {name} wasn't opened")
            } else {
                format!("{name} isn't a video or subtitle file")
            };
            if not_opened.len() > 1 {
                text.push_str(&format!(" (and {} more)", not_opened.len() - 1));
            }
            self.toast(&text);
        }
    }

    /// Another VRV handed over a file: this window comes forward (the
    /// handing VRV allowed it, as Explorer had started it).
    fn bring_to_front(&self) {
        use windows::Win32::UI::WindowsAndMessaging::{IsIconic, SW_RESTORE, SetForegroundWindow, ShowWindow};
        let Some(h) = self.hwnd else { return };
        unsafe {
            if IsIconic(h).as_bool() {
                let _ = ShowWindow(h, SW_RESTORE);
            }
            let front = SetForegroundWindow(h).as_bool();
            tlog(&format!("handoff: window to the front: {front}"));
        }
    }

    /// Loads a subtitle file onto the video playing (Load subtitle file, or
    /// one dropped on VRV).
    fn load_subtitle_file(&mut self, f: &Path) {
        if let Some(e) = &self.engine {
            let _ = e.add_subtitle_file(&f.to_string_lossy());
            let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            tlog(&format!("open: subtitle file {name}"));
            self.toast(&format!("Loading {name}"));
        }
    }

    fn play(&mut self, file: &str) {
        let Some(ui) = self.ui() else { return };
        let found = self.find_episode(file);
        let name = Path::new(file).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| file.to_string());
        match &found {
            Some((s, e)) => {
                ui.set_now_show(ss(self.show_title(s)));
                let t = self.episode_title(&s.key, e);
                ui.set_now_title(ss(match e.number {
                    Some(n) => format!("Episode {n} · {t}"),
                    None => t,
                }));
            }
            None => match self.stream.as_ref().filter(|s| s.has(file)) {
                Some(s) => {
                    ui.set_now_show(ss(&s.name));
                    ui.set_now_title(ss(&name));
                }
                None => {
                    ui.set_now_show(ss(&name));
                    ui.set_now_title(ss(file));
                }
            },
        }
        self.stats = None;
        self.failed = false;
        self.fps_history.clear();
        (self.steady, self.skips) = (0, Skips::default());
        // Chapters load from the file in the background (a container read).
        self.chapters_raw = None;
        self.chapters.clear();
        self.chapter_now = None;
        self.hide_upnext();
        self.upnext_dismissed = false;
        ui.set_chapter_marks(model(Vec::new()));
        ui.set_fetched_parts(model(Vec::new()));
        self.fetched_shown = false;
        ui.set_skip_label(ss(""));
        if self.torrents.streaming(file).is_none() && !far::is_far(file) {
            self.load_chapters(file, file);
        }
        self.tracks = Tracks::default();
        self.sub_offset = 0;
        self.sub2_auto = self.store.subtitles.second;
        // The show's remembered picks apply once this file's tracks are listed.
        self.track_key = Some(found.as_ref().map(|(s, _)| s.key.clone()).unwrap_or_else(|| Store::show_key_of(file)));
        let kept = self.track_key.as_ref().and_then(|k| self.store.show_tracks.get(k));
        self.audio_pick_pending = kept.is_some_and(|m| m.audio.is_some());
        self.sub_pick_pending = kept.is_some_and(|m| m.subtitle.is_some());
        self.track_pick_told = false;
        self.paused = false;
        ui.set_paused(false);
        ui.set_position(0.0);
        ui.set_duration(0.0);
        ui.set_sig(model(Vec::new()));
        ui.set_fx(model(Vec::new()));
        ui.set_fps_now(ss("–"));
        ui.set_fps_low(ss("–"));
        ui.set_fps_summary(ss(""));
        ui.set_graph_line(ss(""));
        ui.set_graph_area(ss(""));
        ui.set_graph_refs(ss(""));
        ui.set_video_hint(ss("Opening…"));
        self.player_visible = true;
        ui.set_player_visible(true);
        self.winter_run();
        self.start_playback(file);
        self.update_track_buttons();
        self.update_next_button();
        if self.drawer_open && self.drawer_tab == "episodes" {
            self.render_drawer();
        }
        self.refresh_settings();
    }

    fn start_playback(&mut self, file: &str) {
        let switching = self.file.is_some();
        self.stop_playback(false);
        // Stream mode: something else plays, so the stream and its cache go.
        if self.stream.as_ref().is_some_and(|s| !s.has(file)) {
            self.stream_end();
        }
        if switching {
            // The previous episode's progress was just saved.
            self.show_library();
        }
        let Some(video_hwnd) = self.video.as_ref().map(|v| v.hwnd) else {
            self.toast("Video window is not ready");
            return;
        };
        // Place the video before opening: the engine takes its size from it.
        self.file = Some(file.to_string());
        self.place_video();
        if self.engine.is_none() {
            self.file = None;
            self.place_video();
            self.toast("Video engine is not running");
            return;
        }
        let _ = video_hwnd;
        if far::is_far(file) {
            return self.far_play(file);
        }
        // A torrent file still downloading plays from the torrent's stream.
        if let Some(f) = self.torrents.streaming(file) {
            match self.torrents.engine.clone() {
                Some(te) => self.open_torrent(file, f, te),
                None => {
                    self.file = None;
                    self.place_video();
                    self.toast("This episode is still downloading, and torrents aren’t running: see Downloads");
                }
            }
            return;
        }
        // Torrents are starting: which files they hold isn't known yet.
        if self.torrents.engine.is_none() && matches!(self.torrents.net, Net::Starting(_)) && self.in_torrent_folder(file) {
            self.torrent_play_pending = Some(file.to_string());
            if let Some(ui) = self.ui() {
                ui.set_video_hint(ss("Starting torrents…"));
            }
            return;
        }
        self.open_source(file, file);
    }

    /// Reads the chapters of `source` (the file, or a torrent file's stream)
    /// in the background, for `file`.
    fn load_chapters(&self, file: &str, source: &str) {
        let (f, src) = (file.to_string(), source.to_string());
        std::thread::spawn(move || {
            let found = player::chapters(&src).unwrap_or_default();
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    if a.file.as_deref() == Some(f.as_str()) {
                        a.chapters_raw = Some(found);
                    }
                })
            });
        });
    }

    /// Opens `source` in the engine for `file`: the file itself, or the local
    /// stream of a torrent file that is still downloading.
    /// NVIDIA's part of the effects takes seconds to load. That happens while
    /// you're still on Home, so that the first video has them almost at once:
    /// those of the show you'd go on with, or the ones you used last.
    fn prepare_effects(&mut self) {
        if self.file.is_some() || self.stream.is_some() {
            return;
        }
        let (Some(engine), Some(video_hwnd)) = (&self.engine, self.video.as_ref().map(|v| v.hwnd)) else { return };
        let next = self.view.continue_watching.first().map(|c| c.file.clone()).unwrap_or_default();
        if let Some(s) = self.store.settings_for(&next) {
            let _ = engine.set_settings(&presets::offered(&s));
        }
        let _ = engine.prepare(video_hwnd.0);
    }

    fn open_source(&mut self, file: &str, source: &str) {
        let (Some(engine), Some(video_hwnd)) = (&self.engine, self.video.as_ref().map(|v| v.hwnd)) else { return };
        if let Some(s) = self.store.settings_for(file) {
            let _ = engine.set_settings(&presets::offered(&s));
        }
        match engine.open(video_hwnd.0, source) {
            Ok(()) => {
                self.effects_asked = Some(Instant::now());
                self.last_tracks.clear();
                self.resume = self.store.resume_at(file);
                self.resumed = false;
                // Keep the chosen speed across episodes.
                if (self.rate - 1.0).abs() > 0.001 {
                    let _ = engine.set_playback_rate(self.rate);
                }
                // Subtitle files next to the video (looked up off the UI thread).
                if self.store.playback.auto_subs && !far::is_far(file) {
                    let f = file.to_string();
                    std::thread::spawn(move || {
                        let found = crate::subs::find(Path::new(&f));
                        if found.is_empty() {
                            return;
                        }
                        let _ = slint::invoke_from_event_loop(move || {
                            with_app(move |a| {
                                if a.file.as_deref() != Some(f.as_str()) {
                                    return;
                                }
                                // A torrent's subtitle file that isn't complete would load half.
                                let found: Vec<PathBuf> = found.into_iter().filter(|p| a.torrents.file(&p.to_string_lossy()).is_none_or(|t| t.complete)).collect();
                                if let Some(e) = &a.engine {
                                    let n = found.iter().filter(|p| e.add_subtitle_file(&p.to_string_lossy()).is_ok()).count();
                                    if n > 0 {
                                        a.toast(&format!("Loaded {n} subtitle file{} from the folder", if n == 1 { "" } else { "s" }));
                                    }
                                }
                            })
                        });
                    });
                }
                if let Some(ui) = self.ui() {
                    ui.set_video_hint(ss(""));
                }
            }
            Err(e) => {
                self.file = None;
                self.place_video();
                self.toast(&format!("Could not open: {e}"));
            }
        }
    }

    fn stop_playback(&mut self, notify: bool) {
        self.sensors.want(false);
        if let Some(c) = self.torrent_prepare.take() {
            c.store(true, Ordering::Relaxed);
        }
        self.torrent_play_pending = None;
        self.say_waiting(false, false);
        self.preview.reset();
        if let (Some(e), Some(f)) = (&self.engine, self.file.take()) {
            let mut at = (0.0, 0.0);
            if let Ok(s) = e.snapshot() {
                self.store.record(&f, s.position_s, s.duration_s);
                self.store.save();
                at = (s.position_s, s.duration_s);
            }
            let _ = e.stop();
            (self.far.from, self.far.again) = (None, None);
            if let Some((_, o)) = self.far.open.take().filter(|o| o.0 == f) {
                self.far_at(&f, &o.key, at, true);
            }
        }
        self.place_video();
        // For tests: the card's memory is given back after so many seconds.
        #[cfg(feature = "unseen")]
        if let (Some(e), Some(s)) = (&self.engine, std::env::var("VRV_TEST_REST").ok().and_then(|v| v.parse().ok())) {
            e.rest_after(Duration::from_secs(s));
        }
        if notify {
            self.show_library();
            self.refresh_library();
        }
    }

    fn close_player(&mut self) {
        if self.fullscreen {
            self.toggle_fullscreen(Some(false));
        }
        self.stop_playback(true);
        self.stream_end();
        self.player_visible = false;
        self.set_drawer(false);
        if let Some(ui) = self.ui() {
            ui.set_player_visible(false);
        }
        self.place_video();
        self.render_library();
        self.winter_run();
    }

    /// Puts the engine's window over the player's video area (physical pixels).
    fn place_video(&self) {
        let (Some(v), Some(ui)) = (&self.video, self.ui()) else { return };
        tlog(&format!("place_video visible={} file={} failed={} upnext={}", self.player_visible, self.file.is_some(), self.failed, self.upnext_shown));
        if !(self.player_visible && self.file.is_some()) || self.failed || self.upnext_shown {
            v.place(0, 0, 1, 1, false);
            return;
        }
        let s = ui.window().scale_factor();
        let r = |l: f32| (l * s).round() as i32;
        let (x, y) = (r(ui.get_video_x()), r(ui.get_video_y()));
        let (w, h) = (r(ui.get_video_x() + ui.get_video_w()) - x, r(ui.get_video_y() + ui.get_video_h()) - y);
        v.place(x, y, w, h, true);
        self.place_overlay();
        self.draw_bar();
    }

    fn tick(&mut self) {
        self.remember_placement();
        self.winter_run();
        self.preview.idle();
        self.torrent_ticks = self.torrent_ticks.wrapping_add(1);
        if self.torrent_ticks % 2 == 0 {
            self.torrent_poll();
            self.torrent_play_tick();
        }
        if self.torrent_ticks % 4 == 0 {
            self.torrent_health();
            self.there_poll();
            self.there_play();
        }
        if self.torrent_ticks % 90 == 0 {
            self.torrent_renew_port();
        }
        // A plugin you just put in the folder (or fixed) shows up without
        // leaving the page.
        if self.torrent_ticks % 2 == 1 && (self.page == Page::Downloads || self.find.is_some()) && self.finder.reload_if_changed() {
            self.render_downloads();
            self.render_find();
        }
        // One snapshot a tick. Paused or at its end the screen may sleep.
        let snap = match (&self.engine, &self.file) {
            (Some(e), Some(_)) => e.snapshot().ok(),
            _ => None,
        };
        let playing = snap.as_ref().is_some_and(|s| s.running && !s.failed && s.transport == player::Transport::Playing);
        self.awake.keep(playing);
        self.watch_card(playing);
        if self.torrent_ticks % 4 == 0 && self.page == Page::Settings {
            self.render_gpu_priority(false);
        }
        let (Some(file), Some(s)) = (self.file.clone(), snap) else { return };
        if self.far_again(&file, &s) {
            return;
        }
        let Some(e) = &self.engine else { return };
        // Resume once the file is open and its duration known.
        if !self.resumed && s.running && s.duration_s > 0.0 {
            self.resumed = true;
            if let Some(t) = self.resume.take() {
                let _ = e.seek(t);
                self.toast(&format!("Resumed at {}:{:02}", (t / 60.0) as u64, (t % 60.0) as u64));
            }
        }
        if self.last_record.elapsed() > Duration::from_secs(5) && s.duration_s > 0.0 {
            self.last_record = Instant::now();
            self.store.record(&file, s.position_s, s.duration_s);
            // The server hears every ten seconds, for the other devices.
            if let Some((_, o)) = self.far.open.as_ref().filter(|o| o.0 == file)
                && self.far.told.is_none_or(|t| t.elapsed() > Duration::from_millis(9500))
            {
                let key = o.key.clone();
                self.far.told = Some(Instant::now());
                self.far_at(&file, &key, (s.position_s, s.duration_s), false);
            }
            if self.last_save.elapsed() > Duration::from_secs(20) {
                self.last_save = Instant::now();
                self.store.save();
            }
        }
        self.on_stats(s);
        self.send_tracks(false);
        if self.overlay.as_ref().is_some_and(|o| o.shown()) {
            self.mirror_overlay();
        }
    }

    fn toggle_pause(&mut self) {
        if self.file.is_none() {
            return;
        }
        self.paused = !self.paused;
        if let Some(e) = &self.engine {
            let _ = e.pause(self.paused);
        }
        if let Some(ui) = self.ui() {
            ui.set_paused(self.paused);
        }
        self.peek_controls();
    }

    fn seek_by(&mut self, d: f64) {
        if let (Some(e), Some(s)) = (&self.engine, &self.stats) {
            let _ = e.seek((s.position_s + d).max(0.0));
        }
    }

    fn set_volume(&mut self, v: f32, muted: bool) {
        self.volume = v.clamp(0.0, 2.0);
        self.muted = muted;
        if let Some(e) = &self.engine {
            let _ = e.set_volume(self.volume, self.muted);
        }
        self.store.ui.volume = self.volume;
        self.store.ui.muted = self.muted;
        if let Some(ui) = self.ui() {
            ui.set_volume((self.volume * 100.0).round());
            ui.set_muted(self.muted);
        }
    }

    /// The mouse wheel over the video or its controls: 5% of volume a notch
    /// (the arrow keys go 10%), and the controls show where it is.
    fn wheel_volume(&mut self, notches: f32) {
        if !self.player_visible || notches == 0.0 {
            return;
        }
        let v = ((self.volume + 0.05 * notches) * 100.0).round() / 100.0;
        self.set_volume(v, self.muted);
        tlog(&format!("wheel {notches:+}: volume {:.0}%", self.volume * 100.0));
        self.peek_controls();
        self.mirror_overlay();
    }

    fn toggle_fullscreen(&mut self, on: Option<bool>) {
        let on = on.unwrap_or(!self.fullscreen);
        self.fullscreen = on;
        if let Some(ui) = self.ui() {
            if std::env::var("VRV_TEST_FULLSCREEN").as_deref() != Ok("window") {
                ui.window().set_fullscreen(on);
            }
            ui.set_fullscreen(on);
        }
        if on {
            // The controls show for a moment once the window fills the
            // screen (the video's place is known after the resize).
            self.peek_controls();
            Timer::single_shot(Duration::from_millis(150), || {
                with_app(|a| {
                    if a.fullscreen {
                        a.peek_controls();
                    }
                })
            });
        } else {
            self.set_overlay(false);
            self.peek_controls();
        }
        // The engine restarts its scanout measurements, and Automatic GPU
        // priority asks for Realtime in fullscreen, High in a window.
        self.push_presentation();
        if self.store.playback.gpu_priority == library::GpuPref::Auto {
            self.apply_gpu_priority();
        }
    }

    /// The G-SYNC switch, for the engine.
    fn push_presentation(&self) {
        if let Some(e) = &self.engine {
            let _ = e.set_presentation(&player::Presentation {
                variable_refresh: self.store.playback.variable_refresh,
                display_sync: 2,
                fullscreen: self.fullscreen,
            });
        }
    }

    /// Settings > Playback > GPU priority.
    fn set_gpu_priority(&mut self, index: i32) {
        self.store.playback.gpu_priority = gpu_pref_of(index);
        self.store.save();
        self.apply_gpu_priority();
    }

    /// Asks the engine for the chosen GPU priority (Automatic follows fullscreen).
    fn apply_gpu_priority(&mut self) {
        let pref = self.store.playback.gpu_priority;
        let class = gpu_request(pref, self.fullscreen, self.card_records);
        let said = player::request_gpu_priority(class, pref == library::GpuPref::Auto);
        tlog(&format!("gpu priority: asked for {class:?} (choice {pref:?}, another program records: {}): {said:?}", self.card_records));
        self.render_gpu_priority(true);
    }

    /// While a video plays and Realtime is wanted: the engine is told how busy
    /// the graphics card is (it waits at High while the card is full), and
    /// beside a program that records or streams, High is the most.
    fn watch_card(&mut self, playing: bool) {
        let want = playing && gpu_request(self.store.playback.gpu_priority, self.fullscreen, false) == player::GpuPriority::Realtime;
        self.card.want(want);
        let load = self.card.now();
        if let Some(e) = self.engine.as_ref().filter(|_| want || self.card_told) {
            let _ = e.report_gpu_utilization(load.percent);
            self.card_told = want;
        }
        if load.records != self.card_records {
            self.card_records = load.records;
            self.apply_gpu_priority();
        }
    }

    /// The choice and what is in effect, for Settings > Playback.
    fn render_gpu_priority(&mut self, force: bool) {
        let Some(ui) = self.ui() else { return };
        let Ok(s) = player::gpu_priority() else { return };
        if !force && self.gpu_shown == Some(s.revision) {
            return;
        }
        self.gpu_shown = Some(s.revision);
        let pref = self.store.playback.gpu_priority;
        let held = self.card_records && gpu_request(pref, self.fullscreen, false) == player::GpuPriority::Realtime;
        let (note, warn) = gpu_note(&s, held);
        ui.set_gpu_priority(gpu_index_of(pref));
        ui.set_gpu_help(ss(gpu_help(pref)));
        ui.set_gpu_note(ss(&note));
        ui.set_gpu_warn(warn);
    }

    /// The mouse moved over the video or a key was pressed: the cursor
    /// shows, and in fullscreen the controls, until 5 s pass without either.
    fn peek_controls(&mut self) {
        if let Some(v) = &self.video {
            v.set_cursor_hidden(false);
        }
        self.set_overlay(true);
        self.peek_timer.start(TimerMode::SingleShot, PEEK_IDLE, || with_app(|a| a.controls_idle()));
    }

    /// 5 s without the mouse moving or a key: the fullscreen controls go and
    /// the cursor hides over the picture. Not while the mouse is on the
    /// controls or the video is paused (it looks again later); not at all
    /// with nothing playing.
    fn controls_idle(&mut self) {
        if !(self.player_visible && self.file.is_some()) || self.failed || self.upnext_shown {
            return;
        }
        let on_controls = if self.fullscreen { self.overlay.as_ref().is_some_and(|o| o.cursor_over_controls()) } else { self.controls_hovered };
        if self.paused || on_controls {
            self.peek_timer.start(TimerMode::SingleShot, PEEK_IDLE, || with_app(|a| a.controls_idle()));
            return;
        }
        self.set_overlay(false);
        if let Some(v) = &self.video {
            v.set_cursor_hidden(true);
        }
        tlog("idle: cursor hidden over the video");
    }

    /// Shows or hides the fullscreen controls' window (only shows in
    /// fullscreen, over the bottom of the video). Subtitles move up above
    /// them while they show.
    fn set_overlay(&mut self, on: bool) {
        if !(on && self.fullscreen && self.player_visible) {
            if let Some(o) = self.overlay.as_mut().filter(|o| o.shown()) {
                // Windows tells the video the cursor moved when the window
                // over it goes; it didn't.
                crate::video::note_cursor();
                o.hide();
                tlog("overlay: hidden");
                self.preview.hide();
                self.push_subtitle_view();
            }
            return;
        }
        if self.overlay.is_none() {
            let (Some(main), Some(at)) = (self.hwnd, self.overlay_rect(None)) else { return };
            let Some(o) = crate::overlay::Overlay::new(main, at) else {
                tlog("overlay: could not make the controls window");
                return;
            };
            wire_overlay(&o.ui);
            self.overlay = Some(o);
        }
        self.mirror_overlay();
        let at = self.overlay_rect(self.overlay.as_ref().map(|o| o.ui.get_window_height()));
        let Some(o) = self.overlay.as_mut() else { return };
        let Some(at) = at else { return };
        let was = o.shown();
        o.show(at);
        if !was {
            tlog(&format!("overlay: shown at {},{} {}x{}", at.left, at.top, at.right - at.left, at.bottom - at.top));
            if std::env::var_os("VRV_TEST_PAGE").is_some() {
                Timer::single_shot(Duration::from_millis(1500), || with_app(|a| a.test_overlay_snapshot()));
            }
        }
        if !o.attach() {
            Timer::single_shot(Duration::from_millis(30), || with_app(|a| a.attach_overlay(1)));
        }
        if !was {
            self.push_subtitle_view();
        }
    }

    /// Test runs: the controls' window as Slint draws it (an offscreen
    /// render, so the look and its alpha, not what DWM shows) to
    /// <data dir>\overlay-test.png, and the alpha down its middle.
    fn test_overlay_snapshot(&self) {
        let Some(o) = self.overlay.as_ref().filter(|o| o.shown()) else { return };
        match o.ui.window().take_snapshot() {
            Ok(buf) => {
                let (w, h) = (buf.width(), buf.height());
                let px = buf.as_bytes();
                let a = |y: u32| px.get(((y * w + w / 2) * 4 + 3) as usize).copied().unwrap_or(0);
                let rows: Vec<String> = [0, h / 4, h / 2, h * 3 / 4, h.saturating_sub(1)].iter().map(|&y| format!("y={y} a={}", a(y))).collect();
                let path = library::data_dir().join("overlay-test.png");
                let saved = image::save_buffer(&path, px, w, h, image::ColorType::Rgba8).is_ok();
                tlog(&format!("overlay snapshot {w}x{h} {} saved={saved}", rows.join(" ")));
            }
            Err(e) => tlog(&format!("overlay snapshot: {e}")),
        }
    }

    /// The controls' native window is made on a later turn of the event
    /// loop than their first show: take it then (and put it in place).
    fn attach_overlay(&mut self, attempt: u32) {
        let at = self.overlay_rect(self.overlay.as_ref().map(|o| o.ui.get_window_height()));
        let Some(o) = self.overlay.as_mut() else { return };
        if o.attach() {
            if let Some(at) = at {
                o.place(at);
            }
            tlog(&format!("overlay: window attached after {attempt} attempt(s)"));
        } else if attempt < 40 {
            Timer::single_shot(Duration::from_millis(30), move || with_app(move |a| a.attach_overlay(attempt + 1)));
        } else {
            tlog("overlay: the controls window never appeared");
        }
    }

    /// Screen rectangle of the fullscreen controls: the bottom `height`
    /// logical px of the video (a first guess while they don't exist yet).
    fn overlay_rect(&self, height: Option<f32>) -> Option<windows::Win32::Foundation::RECT> {
        let (Some(ui), Some(main)) = (self.ui(), self.hwnd) else { return None };
        let s = ui.window().scale_factor();
        let r = |l: f32| (l * s).round() as i32;
        let (x, y) = (r(ui.get_video_x()), r(ui.get_video_y()));
        let (right, bottom) = (r(ui.get_video_x() + ui.get_video_w()), r(ui.get_video_y() + ui.get_video_h()));
        if right <= x || bottom <= y {
            return None;
        }
        let h = r(height.unwrap_or(220.0)).min(bottom - y);
        let mut pt = windows::Win32::Foundation::POINT { x, y: bottom - h };
        unsafe {
            let _ = windows::Win32::Graphics::Gdi::ClientToScreen(main, &mut pt);
        }
        Some(windows::Win32::Foundation::RECT { left: pt.x, top: pt.y, right: pt.x + (right - x), bottom: pt.y + h })
    }

    /// The controls follow the video's place (drawer opened, window resized).
    fn place_overlay(&self) {
        let Some(o) = self.overlay.as_ref().filter(|o| o.shown()) else { return };
        if let Some(at) = self.overlay_rect(Some(o.ui.get_window_height())) {
            o.place(at);
        }
    }

    /// The fullscreen controls show what the main window's would.
    fn mirror_overlay(&self) {
        let (Some(o), Some(ui)) = (self.overlay.as_ref(), self.ui()) else { return };
        let b = &o.ui;
        b.set_now_show(ui.get_now_show());
        b.set_now_title(ui.get_now_title());
        b.set_paused(ui.get_paused());
        b.set_position(ui.get_position());
        b.set_duration(ui.get_duration());
        b.set_volume(ui.get_volume());
        b.set_muted(ui.get_muted());
        b.set_has_next(ui.get_has_next());
        b.set_audio_label(ui.get_audio_label());
        b.set_sub_label(ui.get_sub_label());
        b.set_audio_visible(ui.get_audio_visible());
        b.set_audio_on(ui.get_audio_on());
        b.set_subs_on(ui.get_subs_on());
        b.set_episodes_on(self.drawer_open && self.drawer_tab == "episodes");
        b.set_enhance_on(self.drawer_open && self.drawer_tab != "episodes");
        b.set_chapter_marks(ui.get_chapter_marks());
        b.set_fetched_parts(ui.get_fetched_parts());
        b.set_skip_label(ui.get_skip_label());
        b.set_rate_label(ui.get_rate_label());
        b.set_toasts(ui.get_toasts());
    }

    /// The subtitle style to the engine. While the fullscreen controls show,
    /// the lines sit above them: the controls' height and 24 px, logical.
    fn push_subtitle_view(&self) {
        let Some(e) = &self.engine else { return };
        let p = &self.store.subtitles;
        let lift = self.overlay.as_ref().filter(|o| o.shown()).map_or(0, |o| o.ui.get_controls_height().round() as i32 + 24);
        let _ = e.set_subtitle_view(p.scale, p.background, p.bottom_margin + lift);
    }

    /// The mouse is over the fullscreen controls' seek bar (see seek_hover).
    fn overlay_seek_hover(&mut self, t: f64, x: f32, bar_top: f32) {
        let at = self.overlay.as_ref().and_then(|o| o.hwnd().map(|h| (h, o.ui.window().scale_factor())));
        let (Some((owner, s)), Some(file)) = (at, self.file.clone()) else {
            return self.preview.hide();
        };
        if t < 0.0 || !self.player_visible || self.failed || self.torrents.streaming(&file).is_some() {
            return self.preview.hide();
        }
        let source = self.source_of(&file).to_string();
        self.preview.hover(owner, &source, t, x * s, bar_top * s, s);
    }

    fn current_show(&self) -> Option<library::Show> {
        self.file.as_deref().and_then(|f| self.find_episode(f)).map(|(s, _)| s)
    }

    fn next_episode(&self) -> Option<library::Episode> {
        if let Some(s) = self.stream.as_ref() {
            let file = self.file.as_deref()?;
            if s.has(file) {
                let (_, path) = s.after(file)?;
                let stem = Path::new(path).file_stem().map(|x| x.to_string_lossy().into_owned()).unwrap_or_default();
                return Some(library::Episode { file: path.clone(), number: library::episode_number(&stem), title: stem, ..Default::default() });
            }
        }
        let show = self.current_show()?;
        let file = self.file.as_deref()?;
        let i = show.episodes.iter().position(|e| e.file == file)?;
        show.episodes.get(i + 1).cloned()
    }

    fn update_next_button(&self) {
        if let Some(ui) = self.ui() {
            ui.set_has_next(self.next_episode().is_some());
        }
    }

    fn play_next(&mut self) {
        match self.next_episode() {
            Some(n) => {
                let label = n.number.map(|x| format!("episode {x}")).unwrap_or_else(|| n.title.clone());
                self.play(&n.file.clone());
                self.toast(&format!("Playing {label}"));
            }
            None => {
                let streaming = self.stream.as_ref().zip(self.file.as_deref()).is_some_and(|(s, f)| s.has(f));
                let msg = if self.current_show().is_some() || streaming { "This is the last episode" } else { "This file isn’t in your library" };
                self.toast(msg);
            }
        }
    }

    // ---------------------------------------------------------------- status bar

    fn on_stats(&mut self, s: player::Snapshot) {
        let Some(ui) = self.ui() else { return };
        use player::Transport;
        match s.transport {
            Transport::Paused => self.paused = true,
            Transport::Playing => self.paused = false,
            _ => {}
        }
        ui.set_paused(self.paused);
        if s.failed || s.transport == Transport::Failed {
            let hint = if s.status.contains("neither an MKV") { "VRV doesn’t play this kind of file yet: it plays MKV, WebM, MP4, M4V and MOV." } else { s.status.as_str() };
            ui.set_video_hint(ss(if hint.is_empty() { "Playback failed" } else { hint }));
            // Nothing will be drawn into the video window: show the message instead.
            if !self.failed {
                self.failed = true;
                self.place_video();
            }
        }
        ui.set_position(s.position_s as f32);
        ui.set_duration(s.duration_s as f32);
        let st = self.settings.clone();
        let method = presets::FG_METHODS[st.as_ref().map_or(0, |x| presets::fg_method(x.fg_backend))];
        let mult = if s.preview_fg_multiplier > 0 { s.preview_fg_multiplier } else { st.as_ref().map(|x| x.multiplier).unwrap_or(1) };
        let kv = |k: &str, v: String, tone: i32| KV { k: ss(k), v: ss(v), tone, extra: ss(""), extra_tone: 0 };
        let onoff = |b: bool| (if b { "on" } else { "off" }.to_string(), if b { 1 } else { 2 });
        // The screen the window is on (follows it between monitors).
        if let Some(h) = self.hwnd {
            self.screen = crate::display::query(h);
        }
        let mut audio = if s.audio_available {
            kv("Audio", format!("{} track{}", s.audio_tracks, if s.audio_tracks == 1 { "" } else { "s" }), 0)
        } else {
            kv("Audio", "none".into(), 2)
        };
        if s.audio_endpoint_error != 0 {
            audio.extra = ss(" device error");
            audio.extra_tone = 3;
        }
        let colour = format!(
            "{}{}",
            if !s.source_hdr_label.is_empty() { s.source_hdr_label.clone() } else if s.source_hdr { "HDR".into() } else { "SDR".into() },
            if s.video_hdr_active { " → HDR (RTX)" } else { "" }
        );
        let hz = if s.display_refresh_hz > 0.0 { format!(" · {} Hz", s.display_refresh_hz.round()) } else { String::new() };
        let mut screen = match self.screen {
            Some(sc) => kv("Screen", format!("{}×{}{hz}", sc.width, sc.height), 0),
            None => kv("Screen", hz.trim_start_matches(" · ").to_string(), 0),
        };
        if let Some(sc) = self.screen {
            screen.extra = ss(if sc.hdr { " · HDR" } else { " · SDR" });
            screen.extra_tone = if sc.hdr { 1 } else { 0 };
        }
        self.ask_gsync(&s);
        let (_, word, tone) = self.gsync_line(&s);
        let gsync = kv("G-SYNC", word.into(), tone);
        let mut video = kv(
            "Video file",
            format!("{}×{} · {} FPS", s.source_size.0, s.source_size.1, if s.nominal_source_fps > 0.0 { format!("{:.2}", s.nominal_source_fps) } else { "–".into() }),
            0,
        );
        if !s.source_video_codec.is_empty() {
            video.extra = ss(format!(" · {}", codec_name(&s.source_video_codec)));
        }
        // What the whole file has a second, where the engine doesn't measure.
        let size = |f: &str| match &self.far.open {
            Some((file, o)) if file == f => Some(o.size),
            _ => std::fs::metadata(f).ok().map(|m| m.len()),
        };
        let whole = || self.file.as_deref().and_then(size).filter(|_| s.duration_s > 1.0).map(|n| (n as f64 * 8.0 / s.duration_s) as u64);
        let rate = match (s.input_video_bps, s.input_audio_bps) {
            (0, 0) => whole().map_or_else(|| kv("Bitrate", "–".into(), 2), |b| kv("Bitrate", format!("{} on average", bitrate(b)), 0)),
            (v, 0) => kv("Bitrate", bitrate(v), 0),
            (0, a) => kv("Bitrate", format!("audio {}", bitrate(a)), 0),
            (v, a) => kv("Bitrate", format!("{} + audio {}", bitrate(v), bitrate(a)), 0),
        };
        let signal = vec![
            video,
            rate,
            kv("Content rate", if s.content_fps > 0 { format!("{} FPS", s.content_fps) } else { "not measured".into() }, 0),
            kv("Colour", colour, 0),
            screen,
            gsync,
            audio,
        ];
        if self.drawer_open && self.drawer_tab == "motion" {
            self.render_gsync(&ui);
        }
        // "Playing on …" under the device picker: redraw only when the device in
        // use changes (redrawing replaces the list, which would close it).
        if self.drawer_open && self.drawer_tab == "audio" {
            let now = player::active_audio_output().ok().flatten().map(|a| format!("{}|{}|{}|{}", a.id, a.fallback, a.channels, a.downmix));
            if now != self.audio_seen {
                self.audio_seen = now;
                self.render_audio_out(&ui);
            }
        }
        let (sr_v, sr_t) = onoff(s.sr_active);
        let sr = kv("Super resolution", sr_v, sr_t);
        let fg = if s.fg_active { kv("Frame generation", format!("{} {mult}X", method.2), 1) } else { kv("Frame generation", "off".into(), 2) };
        let (hdr_v, hdr_t) = onoff(s.video_hdr_active);
        let mut late = kv("Late (p95)", if s.late_p95_ms > 0.0 { format!("{:.1} ms", s.late_p95_ms) } else { "–".into() }, 0);
        if s.preview_skipped > 0 {
            late.extra = ss(format!(" · {} skipped", s.preview_skipped));
            late.extra_tone = 3;
        }
        self.sensors.want(self.store.ui.player_stats && (self.store.ui.stats_bar || !self.fullscreen));
        let pc = self.sensors.now();
        let row = |name: &str, parts: [Option<String>; 3]| {
            let parts: Vec<String> = parts.into_iter().flatten().collect();
            if parts.is_empty() { kv(name, "–".into(), 2) } else { kv(name, parts.join(" · "), 0) }
        };
        let with = |v: Option<f64>, unit: &str| v.map(|v| format!("{v:.0} {unit}"));
        let effects = vec![
            sr,
            fg,
            kv("RTX Video HDR", hdr_v, hdr_t),
            kv("Frames real / generated", format!("{} / {}", thousands(s.frames.saturating_sub(s.generated)), thousands(s.generated)), 0),
            late,
            row("CPU", [with(pc.load, "%"), pc.clock.map(|c| format!("{c:.2} GHz")), with(pc.draw, "W")]),
            row("GPU", [with(pc.card_load, "%"), with(pc.card_heat, "°C"), with(pc.card_draw, "W")]),
        ];
        let low = s.submission_low1_fps.map(|f| format!("{f:.1}")).unwrap_or_else(|| "–".into());
        self.details = details_of(&signal, &effects, &low, [&s.status, &s.backend_warning]);
        ui.set_sig(model(signal));
        ui.set_fx(model(effects));
        ui.set_fps_now(ss(s.submission_fps.map(|f| format!("{f:.1}")).unwrap_or_else(|| "–".into())));
        ui.set_fps_low(ss(low));
        // Not the first count after a pause or a jump: part of that time it
        // stood still, which would look like a stutter.
        self.steady = if s.transport == Transport::Playing && !s.waiting { self.steady.saturating_add(1) } else { 0 };
        self.skips.count(s.preview_skipped, self.steady > 3, Instant::now());
        if let Some(f) = s.submission_fps.filter(|_| self.steady > 3) {
            self.fps_history.push_back(f);
            while self.fps_history.len() > 120 {
                self.fps_history.pop_front();
            }
        }
        self.draw_graph(&ui);
        let mut parts: Vec<String> = Vec::new();
        if s.fg_active {
            parts.push(format!("Frame generation {mult}X · {}", method.1));
        }
        if s.nominal_source_fps > 0.0 {
            parts.push(format!("Source {:.2} FPS", s.nominal_source_fps));
        }
        if s.content_fps > 0 {
            parts.push(format!("content {} FPS", s.content_fps));
        }
        if s.display_refresh_hz > 0.0 {
            parts.push(format!("display {} Hz", s.display_refresh_hz.round()));
        }
        // What went wrong, and what the engine changed by itself.
        if !s.status.is_empty() {
            parts.push(s.status.clone());
        }
        if !s.backend_warning.is_empty() {
            parts.push(format!("⚠ {}", s.backend_warning));
        }
        let summary = parts.join(" · ");
        ui.set_fps_summary(ss(summary));
        self.update_chapters(&ui, &s);
        // Only what was asked for a moment ago: on a card that's too slow for a
        // step the engine tries it again by itself, minutes later.
        let asked = self.since[1].is_some() || self.effects_asked.is_some_and(|t| t.elapsed() < Duration::from_secs(5));
        self.say_waiting(s.waiting, asked && s.applying && s.transport == Transport::Playing);
        if let Some(name) = self.shot_waiting.clone() {
            if !s.saved_frame_path.is_empty() {
                self.shot_waiting = None;
                let saved = Path::new(&s.saved_frame_path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(name);
                self.toast(&format!("Screenshot saved: {saved}"));
            }
        }
        if s.transport == Transport::Ended && !self.upnext_shown && !self.upnext_dismissed {
            self.show_upnext();
        }
        self.stats = Some(s);
        self.draw_bar();
        self.paint_chain();
    }

    /// The fps line, its fill and reference lines at 60/120/144 fps.
    fn draw_graph(&self, ui: &MainWindow) {
        let (w, h) = (ui.get_graph_w() as f64, ui.get_graph_h() as f64);
        let hist: Vec<f64> = self.fps_history.iter().copied().collect();
        if hist.len() < 2 || w < 2.0 || h < 2.0 {
            ui.set_graph_line(ss(""));
            ui.set_graph_area(ss(""));
            ui.set_graph_refs(ss(""));
            return;
        }
        let max = hist.iter().copied().fold(30.0, f64::max) * 1.15;
        let mut refs = String::new();
        for r in [60.0, 120.0, 144.0] {
            if r < max {
                let y = h - r / max * h;
                refs.push_str(&format!("M0 {y:.1}L{w:.1} {y:.1}"));
            }
        }
        let mut line = String::new();
        for (i, v) in hist.iter().enumerate() {
            let (x, y) = (i as f64 / 119.0 * w, h - v / max * h);
            line.push_str(&format!("{}{x:.1} {y:.1}", if i == 0 { "M" } else { "L" }));
        }
        let last_x = (hist.len() - 1) as f64 / 119.0 * w;
        let area = format!("{line}L{last_x:.1} {h:.1}L0 {h:.1}Z");
        ui.set_graph_refs(ss(refs));
        ui.set_graph_line(ss(line));
        ui.set_graph_area(ss(area));
    }

    /// The processing order shown at the top of the drawer, wrapped to its width.
    fn paint_chain(&self) {
        let (Some(ui), Some(s)) = (self.ui(), &self.settings) else { return };
        let running = self.stats.as_ref().is_some_and(|x| x.running);
        let live = |f: fn(&player::Snapshot) -> bool| self.stats.as_ref().is_some_and(f);
        let sharp = s.sr && s.nis_sharpness > 0 && !presets::is_deblur(s.video_sr_quality) && (s.dual_sr.is_some() || s.video_sr_quality == presets::OWN);
        let nodes = [
            ("Input".to_string(), true, true),
            ("Video denoise".into(), s.denoise.is_some(), running),
            ("Debanding".into(), s.deband > 0, running),
            ("Super resolution".into(), s.sr, live(|x| x.sr_active)),
            ("Sharpening".into(), sharp, live(|x| x.sr_active)),
            ("RTX Video HDR".into(), s.video_hdr, live(|x| x.video_hdr_active)),
            (if s.multiplier > 1 { format!("Frame gen {}X", s.multiplier) } else { "Frame gen".into() }, s.multiplier > 1, live(|x| x.fg_active)),
            ("Output".into(), true, true),
        ];
        // Drawer content is 356 px wide; 12 px Segoe UI averages ~6.4 px a character.
        let width = |n: &str, first: bool| n.chars().count() as f32 * 6.4 + 20.0 + if first { 0.0 } else { 24.0 };
        let mut rows: Vec<Vec<ChainNode>> = vec![Vec::new()];
        let mut used = 0.0;
        for (i, (name, on, live)) in nodes.iter().enumerate() {
            let row_first = rows.last().is_some_and(|r| r.is_empty());
            let w = width(name, i == 0);
            if !row_first && used + w > 356.0 {
                rows.push(Vec::new());
                used = 0.0;
            }
            used += w;
            rows.last_mut().unwrap().push(ChainNode { name: ss(name), on: *on, live: *on && *live, first: i == 0 });
        }
        ui.set_chain(model(rows.into_iter().map(|r| ChainRow { nodes: model(r) }).collect()));
    }

    // ---------------------------------------------------------------- settings + presets

    /// Reads the engine's current settings (after open or a change).
    fn refresh_settings(&mut self) {
        let current = self.engine.as_ref().and_then(|e| e.settings().ok()).map(|s| presets::offered(&s));
        let show = self.file.as_deref().map(Store::show_key_of);
        self.show_has_own = show.as_ref().is_some_and(|k| self.store.show_settings.contains_key(k));
        // A show with its own saved settings keeps receiving your changes, so
        // they survive a restart (its settings take priority when it opens).
        if self.scope_for.as_ref() != Some(&show) {
            self.scope_for = Some(show.clone());
            self.scope_show = self.show_has_own;
        }
        self.show_key = show;
        self.settings = current;
        self.render_chips();
        self.render_drawer();
    }

    fn render_chips(&self) {
        let Some(ui) = self.ui() else { return };
        let cur = self.settings.as_ref().and_then(presets::current_preset);
        let mut chips: Vec<ChipItem> = PRESETS.iter().enumerate().map(|(i, p)| ChipItem { id: ss(p.id), label: ss(p.label), on: Some(i) == cur, enabled: true }).collect();
        if cur.is_none() {
            chips.push(ChipItem { id: ss("custom"), label: ss("Custom"), on: true, enabled: false });
        }
        ui.set_chips(model(chips));
    }

    fn apply_preset(&mut self, id: &str) {
        let (Some(p), Some(s)) = (PRESETS.iter().find(|p| p.id == id), self.settings.clone()) else { return };
        self.push_settings((p.apply)(&s));
        self.toast(&format!("Preset: {}", p.label));
    }

    /// Shows the new settings at once and sends them to the engine 120 ms
    /// after the last change (sliders send many).
    fn push_settings(&mut self, next: player::Settings) {
        self.settings = Some(next);
        self.render_chips();
        self.render_drawer();
        self.push_timer.start(TimerMode::SingleShot, Duration::from_millis(120), || {
            with_app(|a| {
                let scope = if a.scope_show { "show" } else { "global" };
                a.save_settings(scope);
            })
        });
    }

    fn save_settings(&mut self, scope: &str) {
        let Some(s) = self.settings.clone() else { return };
        self.effects_asked = Some(Instant::now());
        let result = match &self.engine {
            None => Err("video engine is not running".to_string()),
            Some(e) => e.set_settings(&s).map_err(|e| e.to_string()),
        };
        match result {
            Ok(()) => {
                match (scope, self.file.as_deref()) {
                    ("show", Some(f)) => {
                        self.store.show_settings.insert(Store::show_key_of(f), s.clone());
                    }
                    ("clear-show", Some(f)) => {
                        self.store.show_settings.remove(&Store::show_key_of(f));
                    }
                    _ => {}
                }
                self.store.global_settings = Some(s);
                self.store.save();
            }
            Err(e) => self.toast(&format!("Setting not applied: {e}")),
        }
        self.refresh_settings();
    }

    // ---------------------------------------------------------------- drawer

    fn set_drawer(&mut self, open: bool) {
        tlog(&format!("set_drawer open={open} tab={}", self.drawer_tab));
        self.drawer_open = open;
        if let Some(ui) = self.ui() {
            ui.set_drawer_open(open);
            ui.set_drawer_tab(ss(self.drawer_tab));
        }
    }

    fn enhance(&mut self) {
        if self.drawer_open && self.drawer_tab != "episodes" {
            self.set_drawer(false);
            return;
        }
        if self.drawer_tab == "episodes" {
            self.drawer_tab = "picture";
        }
        self.render_drawer();
        self.set_drawer(true);
    }

    fn toggle_episodes(&mut self) {
        tlog("toggle_episodes");
        if self.drawer_open && self.drawer_tab == "episodes" {
            self.set_drawer(false);
            return;
        }
        self.drawer_tab = "episodes";
        self.render_drawer();
        self.set_drawer(true);
        // Scroll the playing episode into view (rows are 48 px apart).
        if let (Some(ui), Some(show), Some(f)) = (self.ui(), self.current_show(), self.file.clone()) {
            if let Some(i) = show.episodes.iter().position(|e| e.file == f) {
                ui.set_drawer_scroll(-((i as f32 * 48.0 - 220.0).max(0.0)));
            }
        }
    }

    fn open_tracks(&mut self) {
        self.drawer_tab = "audio";
        self.render_drawer();
        self.set_drawer(true);
    }

    fn render_drawer(&mut self) {
        tlog(&format!("render_drawer tab={}", self.drawer_tab));
        let Some(ui) = self.ui() else { return };
        ui.set_drawer_tab(ss(self.drawer_tab));
        if self.drawer_tab == "episodes" {
            self.render_episodes_panel(&ui);
            return;
        }
        let Some(s) = self.settings.clone() else {
            ui.set_enh(Enh { loaded: false, ..Default::default() });
            return;
        };
        let (family, tier) = presets::family_of(s.video_sr_quality);
        // NVIDIA's 1.8.3 model: 1:1 Deblur and the strength are its own.
        let vsr_183 = self.runtime.as_ref().is_some_and(|r| r.rtx_video_sr_183);
        let method = presets::fg_method(s.fg_backend);
        ui.set_mult_opts(model((2..=presets::FG_METHODS[method].3).map(|m| Opt { value: ss(m.to_string()), label: ss(format!("{m}X")) }).collect()));
        let hz = self.stats.as_ref().map(|x| x.display_refresh_hz).filter(|h| *h > 0.0);
        ui.set_enh(Enh {
            loaded: true,
            sr: s.sr,
            sr_fam: family as i32,
            sr_tier: ss(tier.to_string()),
            tiers_enabled: presets::has_tiers(family),
            sr_target: ss(presets::target_id(s.sr_target)),
            deblur: presets::is_deblur(s.video_sr_quality),
            deblur_ok: vsr_183,
            vsr_shown: vsr_183 && presets::has_strength(s.video_sr_quality),
            vsr_strength: s.vsr_strength as f32,
            own_up: s.video_sr_quality == presets::OWN,
            sharp: s.dual_sr.is_some(),
            sharpness: s.nis_sharpness as f32,
            den: s.denoise.is_some(),
            den_level: ss(s.denoise.map_or(1, presets::denoise_level).to_string()),
            hdr: s.video_hdr,
            deband: s.deband > 0,
            deband_level: ss(if s.deband > 0 { s.deband } else { 2 }.to_string()),
            fg: s.multiplier > 1,
            fg_method: method as i32,
            mult: ss(if s.multiplier > 1 { s.multiplier } else { 0 }.to_string()),
            mult_help: ss(format!(
                "24 FPS anime: 5X = 120 FPS, 6X = 144 FPS, 8X = 192 FPS.{}",
                hz.map(|h| format!(" Your display: {} Hz.", h.round())).unwrap_or_default()
            )),
            is_vfg: s.fg_backend == player::FgBackend::Vfg,
            vfg_q: presets::VFG_QUALITIES.iter().position(|q| q.0 == s.vfg_quality).unwrap_or(1) as i32,
            vfg_warn: s.vfg_quality == 2 && s.multiplier >= 4,
            offset: if s.audio_sync == 1 { s.audio_offset_ms as f32 } else { 0.0 },
        });
        self.render_gsync(&ui);
        self.render_audio_out(&ui);
        ui.set_scope_show(self.scope_show);
        ui.set_scope_note(ss(format!(
            "{}{}",
            if self.scope_show { "Saving to this show only (turn off to use your global settings here)" } else { "Saving for every show" },
            if !self.scope_show && self.show_has_own { " · this show still has its own settings" } else { "" }
        )));
        self.render_tracks_panel(&ui);
        self.paint_chain();
    }

    fn render_tracks_panel(&self, ui: &MainWindow) {
        let t = &self.tracks;
        // The show's remembered picks, marked where this file has them.
        let kept = self.kept_tracks();
        let kept_audio = kept.as_ref().and_then(|m| m.audio.as_ref()).and_then(|c| matching_track(c, &t.audio, false));
        let kept_sub = kept.as_ref().and_then(|m| m.subtitle.as_ref()).map(|c| if c.off { None } else { matching_track(c, &t.subs, true).or(Some(usize::MAX)) });
        let show_tag = |on: bool| model(if on { vec![ss("This show")] } else { Vec::new() });
        let audio: Vec<TrackItem> = t
            .audio
            .iter()
            .enumerate()
            .map(|(i, a)| TrackItem {
                id: a.stream_index,
                title: ss(track_title(a, i, "Track")),
                sub: ss([a.codec.to_uppercase(), chan_name(a.channels)].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ")),
                on: Some(a.stream_index) == t.audio_sel,
                enabled: true,
                tags: show_tag(kept_audio == Some(i)),
            })
            .collect();
        let mut subs = vec![TrackItem { id: -1, title: ss("Off"), sub: ss(""), on: t.sub_sel.is_none(), enabled: true, tags: show_tag(kept_sub == Some(None)) }];
        for (i, s) in t.subs.iter().enumerate() {
            let mut tags: Vec<SharedString> = [(!s.embedded, "File"), (s.ass, "ASS"), (s.bitmap, "Image")].into_iter().filter(|x| x.0).map(|x| ss(x.1)).collect();
            if kept_sub == Some(Some(i)) {
                tags.push(ss("This show"));
            }
            subs.push(TrackItem {
                id: i as i32,
                title: ss(track_title(s, i, "Subtitle")),
                sub: ss([s.codec.to_uppercase(), if s.usable { String::new() } else { "unreadable".into() }].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ")),
                on: Some(i) == t.sub_sel,
                enabled: s.usable,
                tags: model(tags),
            });
        }
        ui.set_audio_tracks(model(audio));
        ui.set_sub_tracks(model(subs));
        let p = &self.store.subtitles;
        let choices = second_choices(&t.subs, t.sub_sel);
        ui.set_subv(SubView {
            scale: (p.scale * 100.0).round() as f32,
            background: p.background,
            lang: presets::SUB_LANGS.iter().position(|l| l.0 == p.language).map(|i| i as i32).unwrap_or(-1),
            delay: self.sub_offset as f32,
            delay_enabled: t.sub_sel.is_some(),
            second: t.sub2.is_some(),
            second_enabled: !choices.is_empty(),
            second_opts: model(choices.iter().map(|&i| Opt { value: ss(i.to_string()), label: ss(track_title(&t.subs[i], i, "Subtitle")) }).collect::<Vec<_>>()),
            second_index: t.sub2.and_then(|s| choices.iter().position(|&i| i == s)).map(|p| p as i32).unwrap_or(-1),
            kept: kept.is_some(),
        });
    }

    fn render_episodes_panel(&mut self, ui: &MainWindow) {
        let Some(show) = self.current_show() else {
            ui.set_eps_head(EpisodesHead { in_library: false, ..Default::default() });
            ui.set_eps(model(Vec::new()));
            return;
        };
        let title = self.show_title(&show);
        let watched = show.episodes.iter().filter(|e| e.watched).count();
        let (img, has_img, c1, c2) = self.show_art(&show, Kind::Cover);
        ui.set_eps_head(EpisodesHead {
            in_library: true,
            title: ss(title),
            help: ss(format!("{} episodes · {watched} watched · L toggles · N next", show.episodes.len())),
            img,
            has_img,
            c1,
            c2,
        });
        let today = meta::ymd(library::now() as i64);
        let playing = self.file.clone().unwrap_or_default();
        let rows: Vec<EpRow> = show.episodes.iter().map(|e| self.ep_row(&show.key, e, e.file == playing, &today)).collect();
        ui.set_eps(model(rows));
    }

    fn field_bool(&mut self, id: &str, on: bool) {
        match id {
            "fScope" => {
                self.scope_show = on;
                if !on && self.show_has_own {
                    self.save_settings("clear-show");
                }
                self.render_drawer();
            }
            "fMute" => self.set_volume(self.volume, !on),
            "fTrackForget" => {
                if let Some(k) = self.track_key.clone() {
                    if self.store.show_tracks.remove(&k).is_some() {
                        self.store.save();
                        self.toast("This show's track picks are forgotten");
                    }
                }
                self.audio_pick_pending = false;
                self.sub_pick_pending = false;
                if let Some(ui) = self.ui() {
                    self.render_tracks_panel(&ui);
                }
            }
            "fSubBg" => self.sub_view(None, Some(on), None),
            "fVrr" => {
                self.store.playback.variable_refresh = on;
                self.store.save();
                self.push_presentation();
                if let Some(ui) = self.ui() {
                    self.render_gsync(&ui);
                }
            }
            "fSub2" => {
                let Some(e) = &self.engine else { return };
                let pick = if on { second_candidate(&self.tracks.subs, self.tracks.sub_sel, &self.store.subtitles.second_language) } else { None };
                if on && pick.is_none() {
                    self.toast("No other subtitle track to show");
                    if let Some(ui) = self.ui() {
                        self.render_tracks_panel(&ui);
                    }
                    return;
                }
                let _ = e.select_secondary_subtitle(pick);
                self.store.subtitles.second = on;
                if let Some(i) = pick {
                    self.store.subtitles.second_language = sub_lang(&self.tracks.subs[i]);
                }
                self.store.save();
                self.send_tracks(true);
                if let Some(ui) = self.ui() {
                    self.render_tracks_panel(&ui);
                }
            }
            "fDownmix" => {
                self.store.playback.stereo_downmix = on;
                self.store.save();
                let _ = player::set_stereo_downmix(on);
                if let Some(ui) = self.ui() {
                    self.render_audio_out(&ui);
                }
            }
            _ => {
                if let Some(n) = self.settings.as_ref().and_then(|s| presets::apply_bool(s, id, on)) {
                    self.push_settings(n);
                }
            }
        }
    }

    fn field_str(&mut self, id: &str, v: &str) {
        if id == "fLeveling" {
            let mode = v.parse::<u32>().unwrap_or(0).min(2);
            self.store.playback.audio_leveling = mode;
            self.store.save();
            let _ = player::set_audio_leveling(mode);
            if let Some(ui) = self.ui() {
                self.render_audio_out(&ui);
            }
            return;
        }
        if let Some(n) = self.settings.as_ref().and_then(|s| presets::apply_str(s, id, v)) {
            self.push_settings(n);
        }
    }

    fn field_index(&mut self, id: &str, i: i32) {
        if id == "fAudioDev" {
            // Entry 0 is "Windows default"; then the devices in list order.
            let (dev, name) = match (i as usize).checked_sub(1).and_then(|k| self.audio_devices.get(k)) {
                Some(d) => (d.id.clone(), d.name.clone()),
                None if i <= 0 => (String::new(), String::new()),
                None => return, // the saved-but-unplugged entry: nothing to change
            };
            self.store.playback.audio_device = dev.clone();
            self.store.playback.audio_device_name = name.clone();
            self.store.save();
            let _ = player::set_audio_output(&dev);
            self.toast(&if dev.is_empty() { "Audio: Windows default output".to_string() } else { format!("Audio: {name}") });
            if let Some(ui) = self.ui() {
                self.render_audio_out(&ui);
            }
            return;
        }
        if id == "fSub2Track" {
            let choices = second_choices(&self.tracks.subs, self.tracks.sub_sel);
            let (Some(&k), Some(e)) = (choices.get(i.max(0) as usize), &self.engine) else { return };
            let _ = e.select_secondary_subtitle(Some(k));
            self.store.subtitles.second_language = sub_lang(&self.tracks.subs[k]);
            self.store.save();
            self.send_tracks(true);
            if let Some(ui) = self.ui() {
                self.render_tracks_panel(&ui);
            }
            return;
        }
        if id == "fSubLang" {
            if let Some(l) = presets::SUB_LANGS.get(i.max(0) as usize) {
                self.sub_view(None, None, Some(l.0.to_string()));
            }
            return;
        }
        if let Some(n) = self.settings.as_ref().and_then(|s| presets::apply_index(s, id, i.max(0) as usize)) {
            self.push_settings(n);
        }
    }

    fn field_num(&mut self, id: &str, v: f32) {
        match id {
            "fVol" => self.set_volume(v / 100.0, self.muted),
            "fSubSize" => self.sub_view(Some(v as f64 / 100.0), None, None),
            "fSubDelay" => {
                self.sub_offset = v.round() as i32;
                if let Some(e) = &self.engine {
                    let _ = e.set_subtitle_offset(self.sub_offset);
                }
            }
            _ => {
                if let Some(n) = self.settings.as_ref().and_then(|s| presets::apply_num(s, id, v)) {
                    self.push_settings(n);
                }
            }
        }
    }

    /// Subtitle look (saved for every file).
    /// Subtitle size in 10% steps (40%-300%), from the player bar or - / = keys.
    fn sub_size_step(&mut self, steps: i32) {
        let now = (self.store.subtitles.scale * 10.0).round() as i32;
        let next = (now + steps).clamp(4, 30);
        self.sub_view(Some(next as f64 / 10.0), None, None);
        self.toast(&format!("Subtitles {}%", next * 10));
    }

    fn sub_view(&mut self, scale: Option<f64>, background: Option<bool>, language: Option<String>) {
        {
            let p = &mut self.store.subtitles;
            if let Some(v) = scale {
                p.scale = v.clamp(0.4, 3.0);
            }
            if let Some(v) = background {
                p.background = v;
            }
            if let Some(v) = language {
                p.language = v;
            }
        }
        let p = self.store.subtitles.clone();
        self.store.save();
        self.push_subtitle_view();
        if let Some(e) = &self.engine {
            let _ = e.set_subtitle_language(&p.language);
        }
        if let Some(ui) = self.ui() {
            self.render_tracks_panel(&ui);
        }
    }

    // ---------------------------------------------------------------- tracks

    /// Audio + subtitle tracks (embedded subtitles arrive a moment after the
    /// file opens): redrawn when they change.
    fn send_tracks(&mut self, force: bool) {
        let (Some(e), Some(_)) = (&self.engine, &self.file) else { return };
        let (audio, audio_sel) = e.audio_tracks().unwrap_or_default();
        let subs = e.subtitle_tracks().ok();
        let sub2 = e.secondary_subtitle();
        // The show's remembered audio, once this file's tracks are in.
        if self.audio_pick_pending && !audio.is_empty() {
            self.audio_pick_pending = false;
            let kept = self.kept_tracks().and_then(|m| m.audio);
            if let Some(i) = kept.and_then(|c| matching_track(&c, &audio, false)).filter(|&i| Some(audio[i].stream_index) != audio_sel) {
                let session = e.snapshot().map(|s| s.session_id).unwrap_or(0);
                tlog(&format!("show's audio pick: track {i} ({})", track_title(&audio[i], i, "Track")));
                if e.select_audio_track(session, audio[i].stream_index).is_ok() {
                    self.tell_track_pick(&format!("Audio: {}", track_title(&audio[i], i, "Track")));
                    return self.send_tracks(true);
                }
            }
        }
        // The show's remembered subtitle: looked for again as tracks get
        // listed (files beside the video come before the ones inside it),
        // until the viewer picks one themselves.
        if self.sub_pick_pending {
            if let Some(list) = subs.as_ref().filter(|l| !l.tracks.is_empty()) {
                match self.kept_tracks().and_then(|m| m.subtitle) {
                    Some(c) => {
                        let want = if c.off { Some(None) } else { matching_track(&c, &list.tracks, true).map(Some) };
                        if let Some(w) = want.filter(|w| *w != list.selected) {
                            tlog(&format!("show's subtitle pick: {w:?} of {}", list.tracks.len()));
                            if e.select_subtitle(w).is_ok() {
                                self.tell_track_pick(&match w {
                                    Some(i) => format!("Subtitles: {}", track_title(&list.tracks[i], i, "Subtitle")),
                                    None => "Subtitles off".into(),
                                });
                                return self.send_tracks(true);
                            }
                            self.sub_pick_pending = false;
                        }
                    }
                    None => self.sub_pick_pending = false,
                }
            }
        }
        // The saved second-track preference, once this file's tracks are in.
        if self.sub2_auto && sub2.is_none() {
            if let Some(list) = &subs {
                if list.selected.is_some() {
                    // Only the remembered language on a new file (no surprise third language).
                    let want = &self.store.subtitles.second_language;
                    let pick = if want.is_empty() { second_candidate(&list.tracks, list.selected, "") } else { second_in(&list.tracks, list.selected, want) };
                    if let Some(c) = pick {
                        self.sub2_auto = false;
                        tlog(&format!("second subtitle auto={c}"));
                        let _ = e.select_secondary_subtitle(Some(c));
                        return self.send_tracks(true);
                    }
                }
            }
        }
        let sig = format!("{audio:?}{audio_sel:?}{:?}{sub2:?}", subs.as_ref().map(|s| (&s.tracks, s.selected)));
        if !force && sig == self.last_tracks {
            return;
        }
        self.last_tracks = sig;
        let sub_sel = subs.as_ref().and_then(|s| s.selected);
        if sub_sel != self.tracks.sub_sel {
            self.sub_offset = 0;
        }
        self.tracks = Tracks { audio, audio_sel, subs: subs.map(|s| s.tracks).unwrap_or_default(), sub_sel, sub2 };
        self.update_track_buttons();
        if self.drawer_open && self.drawer_tab == "audio" {
            if let Some(ui) = self.ui() {
                self.render_tracks_panel(&ui);
            }
        }
    }

    fn update_track_buttons(&self) {
        let Some(ui) = self.ui() else { return };
        let t = &self.tracks;
        let a = t.audio.iter().find(|x| Some(x.stream_index) == t.audio_sel);
        ui.set_audio_label(ss(a.map(|a| {
            let l = lang_name(&a.language);
            if !l.is_empty() { l } else if !a.name.is_empty() { a.name.clone() } else { "Audio".into() }
        }).unwrap_or_else(|| "Audio".into())));
        ui.set_audio_visible(t.audio.len() >= 2 || a.is_some());
        ui.set_audio_on(t.audio.len() > 1);
        let s = t.sub_sel.and_then(|i| t.subs.get(i));
        let label = |s: &player::Track| {
            let l = sub_lang(s);
            if !l.is_empty() { l } else if !s.name.is_empty() { s.name.clone() } else { "Subtitles".into() }
        };
        let second = t.sub2.and_then(|i| t.subs.get(i)).map(label);
        ui.set_sub_label(ss(match (s, second) {
            (Some(s), Some(two)) => format!("{} + {two}", label(s)),
            (Some(s), None) => label(s),
            (None, Some(two)) => two,
            (None, None) if !t.subs.is_empty() => "Subtitles off".into(),
            (None, None) => "Subtitles".into(),
        }));
        ui.set_subs_on(s.is_some());
    }

    /// The viewer picked a subtitle track (list or key): used now and kept
    /// for the show's other episodes.
    fn select_sub(&mut self, i: i32) {
        if let Some(e) = &self.engine {
            let _ = e.select_subtitle((i >= 0).then_some(i as usize));
        }
        self.sub_pick_pending = false;
        let choice = if i < 0 { Some(library::TrackChoice { off: true, ..Default::default() }) } else { track_choice(&self.tracks.subs, i as usize, true) };
        self.remember_track(choice, true);
        self.send_tracks(true);
    }

    /// The viewer picked an audio track (list or key): kept for the show.
    fn audio_picked(&mut self, stream: i32) {
        self.audio_pick_pending = false;
        let i = self.tracks.audio.iter().position(|t| t.stream_index == stream);
        let choice = i.and_then(|i| track_choice(&self.tracks.audio, i, false));
        self.remember_track(choice, false);
    }

    /// The show's remembered track picks (Store::show_tracks).
    fn kept_tracks(&self) -> Option<library::ShowTracks> {
        self.track_key.as_ref().and_then(|k| self.store.show_tracks.get(k)).cloned()
    }

    fn remember_track(&mut self, choice: Option<library::TrackChoice>, sub: bool) {
        let (Some(key), Some(c)) = (self.track_key.clone(), choice) else { return };
        let kept = self.store.show_tracks.entry(key).or_default();
        let slot = if sub { &mut kept.subtitle } else { &mut kept.audio };
        if slot.as_ref() != Some(&c) {
            tlog(&format!("kept for the show: {} {c:?}", if sub { "subtitle" } else { "audio" }));
            *slot = Some(c);
            self.store.save();
        }
    }

    /// Once per file: the show's remembered pick was used.
    fn tell_track_pick(&mut self, what: &str) {
        if !self.track_pick_told {
            self.track_pick_told = true;
            self.toast(&format!("{what} (as picked for this show)"));
        }
    }

    fn cycle_audio(&mut self) {
        let a = self.tracks.audio.clone();
        if a.len() < 2 {
            self.toast(if a.is_empty() { "No audio tracks" } else { "Only one audio track" });
            return;
        }
        let i = a.iter().position(|t| Some(t.stream_index) == self.tracks.audio_sel).map(|i| i as i64).unwrap_or(-1);
        let n = ((i + 1) as usize) % a.len();
        if let Some(e) = &self.engine {
            let session = e.snapshot().map(|s| s.session_id).unwrap_or(0);
            let _ = e.select_audio_track(session, a[n].stream_index);
        }
        self.audio_picked(a[n].stream_index);
        self.send_tracks(true);
        self.toast(&format!("Audio: {}", track_title(&a[n], n, "Track")));
    }

    fn cycle_subs(&mut self) {
        let usable: Vec<(usize, player::Track)> = self.tracks.subs.iter().cloned().enumerate().filter(|(_, t)| t.usable).collect();
        if usable.is_empty() {
            self.toast("No subtitles in this file");
            return;
        }
        let pos = usable.iter().position(|(i, _)| Some(*i) == self.tracks.sub_sel).map(|p| p as i64).unwrap_or(-1);
        let next = (pos + 1) as usize;
        if next >= usable.len() {
            // After the last one comes Off.
            self.select_sub(-1);
            self.toast("Subtitles off");
            return;
        }
        let (i, t) = usable[next].clone();
        self.select_sub(i as i32);
        self.toast(&format!("Subtitles: {}", track_title(&t, i, "Subtitle")));
    }

    // ---------------------------------------------------------------- keyboard

    /// A key pressed in the main window: its action, then the cursor (and
    /// in fullscreen the controls) show again for a while.
    fn key(&mut self, text: &str, modded: bool) -> bool {
        let used = self.key_action(text, modded);
        if self.player_visible && self.file.is_some() {
            self.peek_controls();
        }
        used
    }

    fn key_action(&mut self, text: &str, modded: bool) -> bool {
        use slint::platform::Key;
        tlog(&format!("key {text:?} modded={modded}"));
        if self.find.is_some() {
            if is_key(text, Key::Escape) {
                self.find_close();
                return true;
            }
            return false;
        }
        if self.match_key.is_some() {
            if is_key(text, Key::Escape) {
                self.close_match();
                return true;
            }
            return false;
        }
        if self.deleting.is_some() {
            if is_key(text, Key::Escape) {
                self.delete_close();
                return true;
            }
            return false;
        }
        if self.renamer.is_some() {
            if is_key(text, Key::Escape) {
                self.rename_close();
                return true;
            }
            return false;
        }
        if !self.player_visible && !modded && matches!(self.page, Page::Show(_)) {
            if is_key(text, Key::UpArrow) || is_key(text, Key::DownArrow) {
                self.lib_step(is_key(text, Key::DownArrow));
                return true;
            }
            if is_key(text, Key::Return) {
                let file = self.ui().map(|ui| ui.get_detail().play_file.to_string()).unwrap_or_default();
                if !file.is_empty() {
                    self.play(&file);
                }
                return true;
            }
        }
        if self.file.is_none() || !self.player_visible || modded {
            return false;
        }
        let lower = text.to_lowercase();
        // The Up next card takes Enter (play now) and Esc (cancel).
        if self.upnext_shown {
            if is_key(text, Key::Return) {
                self.upnext_play();
                return true;
            }
            if is_key(text, Key::Escape) {
                self.upnext_cancel();
                return true;
            }
        }
        if lower == "s" {
            self.skip();
        } else if lower == "p" {
            self.screenshot();
        } else if text == "-" {
            self.sub_size_step(-1);
        } else if text == "=" || text == "+" {
            self.sub_size_step(1);
        } else if text == "]" {
            self.step_rate(1);
        } else if text == "[" {
            self.step_rate(-1);
        } else if is_key(text, Key::Backspace) {
            self.set_rate(1.0);
        } else if text == " " {
            self.toggle_pause();
        } else if is_key(text, Key::LeftArrow) {
            self.seek_by(-10.0);
        } else if is_key(text, Key::RightArrow) {
            self.seek_by(10.0);
        } else if is_key(text, Key::UpArrow) {
            self.set_volume(self.volume + 0.1, self.muted);
        } else if is_key(text, Key::DownArrow) {
            self.set_volume(self.volume - 0.1, self.muted);
        } else if lower == "m" {
            self.set_volume(self.volume, !self.muted);
        } else if lower == "f" {
            self.toggle_fullscreen(None);
        } else if lower == "e" {
            self.enhance();
        } else if lower == "a" {
            self.cycle_audio();
        } else if lower == "c" {
            self.cycle_subs();
        } else if lower == "l" {
            self.toggle_episodes();
        } else if lower == "n" {
            self.play_next();
        } else if lower == "i" {
            self.toggle_stats();
        } else if is_key(text, Key::Escape) {
            if self.drawer_open {
                self.set_drawer(false);
            } else if self.fullscreen {
                self.toggle_fullscreen(Some(false));
            } else {
                self.close_player();
            }
        } else if let Some(d) = text.chars().next().filter(|c| ('1'..='5').contains(c) && text.len() == 1) {
            let id = PRESETS[(d as u8 - b'1') as usize].id;
            self.apply_preset(id);
        } else {
            return false;
        }
        true
    }
}

// ---------------------------------------------------------------- G-SYNC + audio output

/// Where it's noted how the driver's G-SYNC setting was before VRV changed it.
fn gsync_note() -> PathBuf {
    library::data_dir().join("driver-profiles").join("vrr.json")
}

/// Pictures the player had to leave out of late.
#[derive(Default)]
struct Skips {
    all: u64,
    new: u64,
    at: Option<Instant>,
}

impl Skips {
    /// For so long they are told of.
    const TOLD: Duration = Duration::from_secs(5);

    /// `all`: the player's own count. Those of a start or a jump say nothing
    /// about how it plays, so they don't count.
    fn count(&mut self, all: u64, steady: bool, now: Instant) {
        let more = all.saturating_sub(std::mem::replace(&mut self.all, all));
        if more > 0 && steady {
            let lately = self.at.is_some_and(|t| now.duration_since(t) < Self::TOLD);
            (self.new, self.at) = (more + if lately { self.new } else { 0 }, Some(now));
        }
    }

    fn now(&self) -> u64 {
        if self.at.is_some_and(|t| t.elapsed() < Self::TOLD) { self.new } else { 0 }
    }
}

/// The bar's size for a video this high (logical pixels): larger on a whole
/// screen, which is looked at from further away.
fn bar_scale(height: f32) -> f32 {
    (height / 1080.0 * 1.35).clamp(1.0, 2.5)
}

/// What the bar across the picture says.
fn bar_of(s: Option<&player::Snapshot>, history: &VecDeque<f64>, pc: &crate::sensors::Pc, skipped: u64, scale: f32) -> player::Bar {
    use player::{Tone, Transport};
    let with = |v: Option<f64>, unit: &str| v.map(|v| format!("{v:.0}{unit}"));
    let meter = |name: &str, load: Option<f64>, more: [Option<String>; 2]| player::Meter { name: name.into(), load: load.map(|v| (v / 100.0).clamp(0.0, 1.0) as f32), more: more.into_iter().flatten().collect::<Vec<_>>().join(" · ") };
    // The last half minute. The bottom is half of the most there was, so that
    // a dip is seen.
    let most = history.iter().rev().take(60).copied().fold(1.0, f64::max);
    let line = history.iter().skip(history.len().saturating_sub(60)).map(|f| (f / most * 2.0 - 1.0).clamp(0.0, 1.0) as f32).collect();
    let (word, more, tone) = match s {
        None => ("Opening".into(), String::new(), Tone::Plain),
        Some(s) if s.transport == Transport::Paused => ("Paused".into(), String::new(), Tone::Plain),
        Some(s) if s.transport == Transport::Ended => ("Ended".into(), String::new(), Tone::Plain),
        Some(s) if s.waiting || s.transport != Transport::Playing => ("Loading".into(), String::new(), Tone::Plain),
        Some(_) if skipped > 0 => (format!("{skipped} skipped"), "just now".into(), Tone::Warn),
        Some(s) => ("On time".into(), if s.late_p95_ms > 0.0 { format!("within {:.1} ms", s.late_p95_ms) } else { String::new() }, Tone::Good),
    };
    let playing = s.filter(|s| s.transport == Transport::Playing);
    player::Bar {
        fps: playing.and_then(|s| s.submission_fps).map_or("–".into(), |f| format!("{f:.1}")),
        line,
        meters: vec![meter("GPU", pc.card_load, [with(pc.card_heat, "°C"), with(pc.card_draw, " W")]), meter("CPU", pc.load, [pc.clock.map(|c| format!("{c:.2} GHz")), with(pc.draw, " W")])],
        word,
        more,
        tone,
        details: Vec::new(),
        scale,
    }
}

/// What the boxes say, for the small line of the bar: all but what stands
/// larger above it.
fn details_of(signal: &[KV], effects: &[KV], low: &str, wrong: [&str; 2]) -> Vec<player::Detail> {
    use player::Tone;
    // By its name in the boxes: the one here, and which go first where there
    // isn't room for all (the highest).
    const SMALL: [(&str, &str, u8); 11] = [
        ("Video file", "Video", 1),
        ("Bitrate", "Bitrate", 6),
        ("Content rate", "Content", 11),
        ("Colour", "Colour", 8),
        ("Audio", "Audio", 10),
        ("Super resolution", "Upscaling", 2),
        ("Frame generation", "Frame gen", 2),
        ("RTX Video HDR", "HDR", 7),
        ("Frames real / generated", "Real / made", 9),
        ("Screen", "Screen", 4),
        ("G-SYNC", "G-SYNC", 3),
    ];
    let tone = |t: i32| match t {
        1 => Tone::Good,
        2 => Tone::Off,
        3 => Tone::Warn,
        _ => Tone::Plain,
    };
    // What went wrong comes first; a sentence of that can be long.
    let wrong = wrong.iter().filter(|w| !w.is_empty()).map(|w| {
        let short: String = w.chars().take(70).collect();
        player::Detail { name: String::new(), value: if short.len() < w.len() { short + "…" } else { short }, tone: Tone::Warn, rank: 0 }
    });
    let mut all: Vec<player::Detail> = wrong.collect();
    for (long, name, rank) in SMALL {
        let Some(k) = signal.iter().chain(effects).find(|k| k.k == long) else { continue };
        let worst = if k.extra_tone == 3 { 3 } else { k.tone };
        all.push(player::Detail { name: name.into(), value: format!("{}{}", k.v, k.extra), tone: tone(worst), rank });
        if long == "Frames real / generated" {
            all.push(player::Detail { name: "1% low".into(), value: low.into(), tone: Tone::Plain, rank: 5 });
        }
    }
    // All that were left out since the start.
    if let Some(k) = effects.iter().find(|k| k.k == "Late (p95)" && !k.extra.is_empty()) {
        all.push(player::Detail { name: String::new(), value: k.extra.trim_start_matches(" · ").into(), tone: Tone::Warn, rank: 5 });
    }
    all
}

/// G-SYNC on the video's screen: a sentence for the panel, a word or two for
/// the playback info, and how good that is (0 plain, 1 good, 2 faint, 3 a
/// warning). `runs`: the engine has the driver's word that it runs; `waited`:
/// it was wanted for some seconds without that; `allowed`: VRV may use it in a
/// window.
fn gsync_words(wanted: bool, runs: bool, waited: bool, allowed: bool, hz: &str, screens: &[gsync::Screen]) -> (String, &'static str, i32) {
    use gsync::Hitch;
    let here = screens.iter().find(|s| s.here);
    let says = here.and_then(|s| s.says);
    if runs || says.is_some_and(|s| s.active) {
        return if wanted {
            (format!("G-SYNC active{hz}"), "active", 1)
        } else {
            (format!("G-SYNC is on in the driver; switch it on above to pace frames with it{hz}"), "on in driver", 0)
        };
    }
    // Another maker's card, or the driver hasn't been asked yet.
    let Some(says) = says else {
        return match (wanted, waited) {
            (false, _) => (format!("Not used{hz}"), "off", 2),
            (true, false) => (format!("G-SYNC requested{hz}"), "requested", 0),
            (true, true) => (format!("Requested. Whether it runs, only NVIDIA’s driver tells{hz}"), "requested", 0),
        };
    };
    let hitch = says.hitch();
    match (wanted, hitch) {
        (_, Some(Hitch::Neither)) => return (format!("No G-SYNC / VRR on this screen{hz}"), "not supported", 2),
        (false, None) => return (format!("G-SYNC available{hz}"), "available", 0),
        (false, Some(_)) => return (format!("G-SYNC isn’t available on this screen right now{hz}"), "not available", 2),
        (true, _) if !waited => return (format!("G-SYNC requested, waiting for the driver to confirm{hz}"), "waiting for driver", 0),
        _ => {}
    }
    let name = here.map_or("This screen", |s| s.name.as_str());
    match hitch {
        // Met when screens were unplugged and back: the driver keeps G-SYNC
        // for each of them, and had it on for another one.
        Some(Hitch::Off) => {
            let others: Vec<&str> = screens.iter().filter(|s| !s.here && s.says.is_some_and(|s| s.possible)).map(|s| s.name.as_str()).collect();
            let instead = if others.is_empty() { String::new() } else { format!(" It’s on for {} instead.", others.join(" and ")) };
            let steps = format!("In the NVIDIA Control Panel: Display → Set up G-SYNC, select {name}, tick “Enable settings for the selected display model”, Apply, then reopen the video");
            (format!("{name} supports G-SYNC, but the NVIDIA driver has it switched off for this screen.{instead} {steps}{hz}"), "off in NVIDIA driver", 3)
        }
        // Met with a changed EDID that left the range out.
        Some(Hitch::NoRange) => (
            format!("{name} isn’t offering variable refresh right now, so G-SYNC can’t start: the monitor reports no VRR range. Turn on Adaptive-Sync / FreeSync in the monitor’s own menu, and check for a custom resolution or EDID (CRU) that leaves it out{hz}"),
            "screen offers no VRR",
            3,
        ),
        Some(Hitch::NotInThisMode) => (
            format!("{name} supports variable refresh, but not in its current mode, so G-SYNC can’t start. Use its native resolution and refresh rate over DisplayPort (NVIDIA can’t use FreeSync over HDMI){hz}"),
            "not in this screen mode",
            3,
        ),
        _ if !allowed => (format!("The NVIDIA driver lets programs use G-SYNC in full screen only, so it can’t start in VRV yet: allow it below{hz}"), "not allowed in a window", 3),
        _ if says.mode => (format!("G-SYNC is on for this screen{hz}"), "on", 1),
        _ => (format!("G-SYNC requested, waiting for the driver to confirm{hz}"), "waiting for driver", 0),
    }
}

/// What the screen really does counts more than what the driver says of it
/// (`words`), except for a reason why it can't: that comes with what to do.
fn gsync_heard(words: (String, &'static str, i32), follows: Option<bool>, hz: &str) -> (String, &'static str, i32) {
    match follows {
        Some(true) => (format!("G-SYNC active: the screen follows the video{hz}"), "active", 1),
        Some(false) if words.2 != 3 => (format!("The screen keeps its own pace for VRV right now, so VRV fits the frames to it{hz}"), "screen doesn’t follow", 0),
        _ => words,
    }
}

impl App {
    fn gsync_line(&self, s: &player::Snapshot) -> (String, &'static str, i32) {
        let hz = if s.display_refresh_hz > 0.0 { format!(" · {} Hz", s.display_refresh_hz.round()) } else { String::new() };
        let waited = self.gsync_waits.is_some_and(|t| t.elapsed() >= Duration::from_secs(6));
        let allowed = !matches!(self.gsync_permit, Some(Ok(gsync::Permit::Missing | gsync::Permit::Shared)));
        let words = gsync_words(self.store.playback.variable_refresh, s.vrr.driver_enabled, waited, allowed, &hz, &self.gsync_screens);
        gsync_heard(words, s.vrr.screen_follows, &hz)
    }

    /// While a video plays: what does the driver say about the screens? Asked
    /// when the video comes to another one, and every ten seconds as long as
    /// it's to be seen somewhere.
    fn ask_gsync(&mut self, s: &player::Snapshot) {
        let waits = s.running && self.store.playback.variable_refresh && !s.vrr.driver_enabled;
        self.gsync_waits = waits.then(|| self.gsync_waits.unwrap_or_else(Instant::now));
        let seen = self.store.ui.player_stats || self.drawer_open && self.drawer_tab == "motion";
        let Some(monitor) = self.screen.map(|sc| sc.monitor).filter(|_| s.running && seen) else { return };
        if waits {
            self.gsync_read();
        }
        if self.gsync_asked.is_some_and(|(m, at)| m == monitor && at.elapsed() < Duration::from_secs(10)) {
            return;
        }
        self.gsync_asked = Some((monitor, Instant::now()));
        std::thread::spawn(move || {
            let found = gsync::screens(monitor);
            let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.gsync_screens = found));
        });
    }

    /// Asks the driver, once, whether VRV may use G-SYNC in a window.
    fn gsync_read(&mut self) {
        if self.gsync_permit.is_some() || std::mem::replace(&mut self.gsync_busy, true) {
            return;
        }
        std::thread::spawn(|| {
            let permit = gsync::permit();
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    (a.gsync_busy, a.gsync_permit) = (false, Some(permit));
                    if let Some(ui) = a.ui() {
                        a.render_gsync(&ui);
                    }
                })
            });
        });
    }

    fn render_gsync(&mut self, ui: &MainWindow) {
        use gsync::{No, Permit};
        self.gsync_read();
        let (mut driver, mut tone, can_allow) = match &self.gsync_permit {
            None => ("Checking…".to_string(), 2, false),
            Some(Ok(Permit::Given)) => ("Allowed: G-SYNC can run in a window and in VRV’s full screen.".into(), 1, false),
            Some(Ok(Permit::Missing)) => ("Not allowed for VRV yet: the NVIDIA driver lets programs use G-SYNC in full screen only, and VRV’s full screen is a window without a frame.".into(), 2, true),
            Some(Ok(Permit::Shared)) => (No::Shared.say(), 3, false),
            // Without an NVIDIA driver there's nothing to set.
            Some(Err(No::Driver)) => (String::new(), 2, false),
            Some(Err(no)) => (no.say(), 3, *no == No::Admin),
        };
        if let Some((said, t)) = &self.gsync_said {
            driver = format!("{said} {driver}").trim_end().to_string();
            tone = *t;
        }
        let (screen, _, screen_tone) = match self.stats.as_ref().filter(|s| s.running) {
            Some(s) => self.gsync_line(s),
            None => ("Checked while a video plays".into(), "", 2),
        };
        ui.set_vrr(VrrView {
            on: self.store.playback.variable_refresh,
            screen: ss(screen),
            screen_tone,
            profile: ss(driver),
            profile_tone: tone,
            can_allow,
            can_restore: gsync_note().is_file(),
            busy: self.gsync_busy,
        });
    }

    /// Lets VRV use G-SYNC in a window, or puts the driver's setting back to
    /// how it was before that.
    fn gsync_change(&mut self, allow: bool) {
        if std::mem::replace(&mut self.gsync_busy, true) {
            return;
        }
        self.gsync_said = None;
        if let Some(ui) = self.ui() {
            self.render_gsync(&ui);
        }
        std::thread::spawn(move || {
            let note = gsync_note();
            let done = if allow { gsync::allow(&note) } else { gsync::restore(&note) };
            let permit = gsync::permit();
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    a.gsync_said = match done {
                        Ok(changed) => {
                            let (said, toast) = if allow { ("Saved.", "G-SYNC driver setting saved.") } else { ("Restored.", "G-SYNC driver setting restored.") };
                            let tail = if changed { " Restart VRV for the driver to use it." } else { "" };
                            a.toast(&format!("{toast}{tail}"));
                            Some((format!("{said}{tail}"), 1))
                        }
                        // The page says that already.
                        Err(no) if permit.as_ref() == Err(&no) => None,
                        Err(no) => Some((no.say(), 3)),
                    };
                    (a.gsync_busy, a.gsync_permit) = (false, Some(permit));
                    if let Some(ui) = a.ui() {
                        a.render_gsync(&ui);
                    }
                })
            });
        });
    }

    /// The output device list: Windows default first, then every device;
    /// a saved device that is unplugged stays listed so the choice is visible.
    fn render_audio_out(&mut self, ui: &MainWindow) {
        self.audio_devices = player::audio_outputs().unwrap_or_default();
        let pb = self.store.playback.clone();
        let default_name = self.audio_devices.iter().find(|d| d.is_default).map(|d| d.name.clone());
        let mut list = vec![Opt {
            value: ss(""),
            label: ss(match &default_name {
                Some(n) => format!("Windows default ({n})"),
                None => "Windows default".into(),
            }),
        }];
        list.extend(self.audio_devices.iter().map(|d| Opt { value: ss(&d.id), label: ss(&d.name) }));
        let index = if pb.audio_device.is_empty() {
            0
        } else if let Some(k) = self.audio_devices.iter().position(|d| d.id == pb.audio_device) {
            k as i32 + 1
        } else {
            let name = if pb.audio_device_name.is_empty() { "Saved device".to_string() } else { pb.audio_device_name.clone() };
            list.push(Opt { value: ss(&pb.audio_device), label: ss(format!("{name} (not connected)")) });
            list.len() as i32 - 1
        };
        let (note, warn) = match player::active_audio_output().ok().flatten() {
            Some(a) if a.fallback => (format!("Your chosen device isn’t connected: playing on {} until it’s back.", a.name), true),
            Some(a) => (
                format!(
                    "Playing on {}{}{}",
                    a.name,
                    if a.channels > 0 { format!(" · {} ch", a.channels) } else { String::new() },
                    if a.downmix { " · mixed to stereo" } else { "" }
                ),
                false,
            ),
            None => (String::new(), false),
        };
        ui.set_audio_out(AudioOut { devices: model(list), index, downmix: pb.stereo_downmix, note: ss(note), note_warn: warn, leveling: ss(pb.audio_leveling.to_string()) });
    }
}

// ---------------------------------------------------------------- chapters, Up next, speed, screenshots

const RATES: [f64; 7] = [0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0];
/// No mouse movement or key this long: the fullscreen controls and the
/// cursor over the picture go.
const PEEK_IDLE: Duration = Duration::from_secs(5);
/// Seconds of "Up next" countdown before the next episode plays.
const UPNEXT_SECONDS: i32 = 8;
/// Bytes of the next episode read ahead so it opens without waiting on the disk.
const PREFETCH_BYTES: usize = 64 * 1024 * 1024;

fn rate_label(r: f64) -> String {
    let s = format!("{r:.2}");
    format!("{}×", s.trim_end_matches('0').trim_end_matches('.'))
}

/// A file name safe for Windows (no \ / : * ? " < > |).
fn safe_name(s: &str) -> String {
    s.chars().map(|c| if r#"\/:*?"<>|"#.contains(c) || c.is_control() { ' ' } else { c }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}

impl App {
    /// Classifies chapters once the file's length is known, then each tick:
    /// seek-bar marks, the Skip button, and prefetching the next episode.
    fn update_chapters(&mut self, ui: &MainWindow, s: &player::Snapshot) {
        if self.chapters.is_empty() && s.duration_s > 0.0 {
            if let Some(raw) = self.chapters_raw.take() {
                let list: Vec<(f64, f64, String)> = raw.iter().map(|c| (c.start_s, c.end_s, c.title.clone())).collect();
                self.chapters = crate::chapters::classify(&list, s.duration_s);
                let marks: Vec<f32> = self.chapters.iter().filter(|c| c.start > 0.5).map(|c| (c.start / s.duration_s) as f32).collect();
                ui.set_chapter_marks(model(marks));
            }
        }
        use crate::chapters::{Kind, at, skip_from};
        let now = at(&self.chapters, s.position_s);
        let label = now.and_then(|i| skip_from(&self.chapters, i).map(|_| self.chapters[i].kind)).map(|k| match k {
            Kind::Opening => "Skip opening",
            Kind::Ending => "Skip ending",
            Kind::Preview => "Skip preview",
            Kind::Other => "",
        });
        ui.set_skip_label(ss(if self.upnext_shown { "" } else { label.unwrap_or("") }));
        if now != self.chapter_now {
            self.chapter_now = now;
            // Fullscreen: show the controls (and the Skip button) as an opening/ending starts.
            if label.is_some_and(|l| !l.is_empty()) && self.fullscreen {
                self.peek_controls();
            }
        }
        let near_end = s.duration_s > 0.0 && s.position_s > s.duration_s - 150.0;
        let in_ending = now.is_some_and(|i| matches!(self.chapters[i].kind, Kind::Ending | Kind::Preview));
        if near_end || in_ending {
            self.prefetch_next();
        }
    }

    /// Reads the start of the next episode in the background, so the OS has
    /// it cached and it opens without waiting on the disk.
    fn prefetch_next(&mut self) {
        // Stream mode: the next episode's start and end come into the cache
        // (they're what the player reads to open it).
        if let (Some(s), Some(file)) = (self.stream.as_ref(), self.file.as_deref())
            && s.has(file)
        {
            let next = s.after(file).map(|(i, _)| *i);
            if let (Some(i), false, Some(te)) = (next, s.next_fetched, self.torrents.engine.clone()) {
                let id = s.id;
                if let Err(e) = te.prefetch(id, i) {
                    tlog(&format!("torrent: next episode's start: {e:#}"));
                }
                if let Some(s) = self.stream.as_mut() {
                    s.next_fetched = true;
                }
            }
            return;
        }
        let Some(next) = self.next_episode() else { return };
        if self.prefetched.as_deref() == Some(next.file.as_str()) {
            return;
        }
        self.prefetched = Some(next.file.clone());
        std::thread::Builder::new()
            .name("vrv-prefetch".into())
            .spawn(move || {
                use std::io::Read;
                if let Ok(mut f) = std::fs::File::open(&next.file) {
                    let mut buf = vec![0u8; 1024 * 1024];
                    let mut total = 0;
                    while total < PREFETCH_BYTES {
                        match f.read(&mut buf) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => total += n,
                        }
                    }
                }
            })
            .ok();
    }

    fn skip(&mut self) {
        use crate::chapters::{Skip, at, skip_from};
        let Some(pos) = self.stats.as_ref().map(|s| s.position_s) else { return };
        match at(&self.chapters, pos).and_then(|i| skip_from(&self.chapters, i)) {
            Some(Skip::To(t)) => {
                if let Some(e) = &self.engine {
                    let _ = e.seek(t + 0.05);
                }
            }
            Some(Skip::NextEpisode) => {
                if self.next_episode().is_some() {
                    self.play_next();
                } else {
                    self.show_upnext();
                }
            }
            None => {}
        }
    }

    /// The card in the video area: the next episode with a countdown, or
    /// "That was the last episode".
    fn show_upnext(&mut self) {
        let Some(ui) = self.ui() else { return };
        let next = self.next_episode();
        let show = self.current_show();
        tlog(&format!(
            "upnext file={:?} show={:?} next={:?} number={:?}",
            self.file,
            show.as_ref().map(|s| &s.key),
            next.as_ref().map(|n| &n.file),
            next.as_ref().map(|n| n.number)
        ));
        self.upnext_shown = true;
        self.place_video();
        let auto = self.store.playback.autoplay_next && next.is_some();
        self.upnext_count = if auto { UPNEXT_SECONDS } else { -1 };
        let (img, has_img, c1, c2) = match &show {
            Some(s) => self.show_art(s, Kind::Cover),
            None => (Image::default(), false, slint::Color::default(), slint::Color::default()),
        };
        let title = match (&next, &show) {
            (Some(n), Some(s)) => {
                let t = self.episode_title(&s.key, n);
                match n.number {
                    Some(k) => format!("Episode {k} · {t}"),
                    None => t,
                }
            }
            // Stream mode: the next file of the torrent.
            (Some(n), None) => n.title.clone(),
            _ => String::new(),
        };
        let stream_name = self.stream.as_ref().zip(self.file.as_deref()).filter(|(s, f)| s.has(f)).map(|(s, _)| s.name.clone());
        ui.set_upnext(crate::UpNextView {
            visible: true,
            last: next.is_none(),
            show: ss(show.as_ref().map(|s| self.show_title(s)).or(stream_name).unwrap_or_default()),
            title: ss(title),
            count: self.upnext_count,
            img,
            has_img,
            c1,
            c2,
        });
        tlog(&format!("upnext set visible={}", ui.get_upnext().visible));
        if auto {
            self.upnext_timer.start(TimerMode::Repeated, Duration::from_secs(1), || {
                with_app(|a| {
                    a.upnext_count -= 1;
                    if a.upnext_count <= 0 {
                        a.upnext_play();
                    } else if let Some(ui) = a.ui() {
                        let mut v = ui.get_upnext();
                        v.count = a.upnext_count;
                        ui.set_upnext(v);
                    }
                })
            });
        }
    }

    fn hide_upnext(&mut self) {
        self.upnext_timer.stop();
        self.upnext_shown = false;
        if let Some(ui) = self.ui() {
            let mut v = ui.get_upnext();
            v.visible = false;
            ui.set_upnext(v);
        }
    }

    fn upnext_play(&mut self) {
        tlog("upnext play");
        self.hide_upnext();
        if self.next_episode().is_some() {
            self.play_next();
        }
    }

    fn upnext_cancel(&mut self) {
        tlog("upnext cancel");
        let last = self.next_episode().is_none();
        self.hide_upnext();
        self.upnext_dismissed = true;
        if last {
            // "Back to the show": leave the player on the show's page.
            let key = self.current_show().map(|s| s.key);
            self.close_player();
            if let Some(k) = key {
                self.navigate(Page::Show(k));
            }
        } else {
            self.place_video();
        }
    }

    fn set_rate(&mut self, r: f64) {
        let Some(e) = &self.engine else { return };
        match e.set_playback_rate(r) {
            Ok(()) => {
                self.rate = r;
                if let Some(ui) = self.ui() {
                    ui.set_rate_label(ss(rate_label(r)));
                }
                self.toast(&format!("Speed {}", rate_label(r)));
            }
            Err(_) => self.toast("This speed isn’t available right now"),
        }
    }

    fn step_rate(&mut self, dir: i32) {
        let i = RATES.iter().position(|r| (r - self.rate).abs() < 0.01).unwrap_or(2) as i32;
        let j = (i + dir).clamp(0, RATES.len() as i32 - 1) as usize;
        self.set_rate(RATES[j]);
    }

    /// The speed button: 1× → 1.25× → … → 2× → 0.5× → 0.75× → 1×.
    fn cycle_rate(&mut self) {
        let i = RATES.iter().position(|r| (r - self.rate).abs() < 0.01).unwrap_or(2);
        self.set_rate(RATES[(i + 1) % RATES.len()]);
    }

    /// Saves the frame on screen (after every effect) to Pictures\VRV Screenshots.
    fn screenshot(&mut self) {
        let (Some(e), Some(file)) = (&self.engine, self.file.clone()) else { return };
        // Test runs (VRV_DATA_DIR) keep their screenshots in the test data.
        let dir = match std::env::var_os("VRV_DATA_DIR") {
            Some(d) => PathBuf::from(d).join("screenshots"),
            None => crate::display::pictures_dir().join("VRV Screenshots"),
        };
        if std::fs::create_dir_all(&dir).is_err() {
            self.toast("Couldn’t create the screenshot folder");
            return;
        }
        let pos = self.stats.as_ref().map(|s| s.position_s).unwrap_or(0.0).max(0.0);
        let at = format!("{}m{:02}s", (pos / 60.0) as u64, (pos % 60.0) as u64);
        let base = match self.find_episode(&file) {
            Some((s, ep)) => format!("{} - {}{at}", self.show_title(&s), ep.number.map(|n| format!("E{n:02} - ")).unwrap_or_default()),
            None => format!("{} - {at}", Path::new(&file).file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()),
        };
        let base = safe_name(&base);
        let mut path = dir.join(format!("{base}.png"));
        let mut k = 2;
        while path.exists() || path.with_extension("jxr").exists() {
            path = dir.join(format!("{base} ({k}).png"));
            k += 1;
        }
        match e.save_frame(&path.to_string_lossy()) {
            Ok(()) => self.shot_waiting = Some(base),
            Err(_) => self.toast("Couldn’t take a screenshot"),
        }
    }

    /// Seek-bar preview (step 7); `t` < 0 when the mouse left the bar.
    /// The mouse is over the seek bar at `t` seconds (-1 = it left); `x` and
    /// `bar_top` are logical window coordinates. Shows a preview above the bar.
    fn seek_hover(&mut self, t: f64, x: f32, bar_top: f32) {
        let (Some(owner), Some(file), Some(ui)) = (self.hwnd, self.file.clone(), self.ui()) else {
            return self.preview.hide();
        };
        if t < 0.0 || !self.player_visible || self.failed || self.torrents.streaming(&file).is_some() {
            return self.preview.hide();
        }
        let s = ui.window().scale_factor();
        let source = self.source_of(&file).to_string();
        self.preview.hover(owner, &source, t, x * s, bar_top * s, s);
    }

    /// Test runs (VRV_TEST_HOVER=<0..1>): hover the seek bar there, then log
    /// where the preview went and save the picture it drew.
    fn test_hover(&mut self, frac: f64) {
        let Some(ui) = self.ui() else { return };
        let dur = self.stats.as_ref().map(|s| s.duration_s).unwrap_or(0.0);
        // In fullscreen the seek bar is the controls' window's.
        if self.fullscreen {
            self.peek_controls();
        }
        let overlay_bar = self.overlay.as_ref().filter(|o| o.shown()).map(|o| (o.ui.get_seek_x(), o.ui.get_seek_y(), o.ui.get_seek_w()));
        let (bx, by, bw) = overlay_bar.unwrap_or((ui.get_seek_bar_x(), ui.get_seek_bar_y(), ui.get_seek_bar_w()));
        tlog(&format!("test hover {frac} bar=({bx},{by},{bw}) duration={dur:.1} overlay={}", overlay_bar.is_some()));
        self.preview.test_keep = true;
        if overlay_bar.is_some() {
            self.overlay_seek_hover(frac * dur, bx + frac as f32 * bw, by);
        } else {
            self.seek_hover(frac * dur, bx + frac as f32 * bw, by);
        }
        Timer::single_shot(Duration::from_millis(2500), || with_app(|a| a.test_hover_report()));
    }

    fn test_hover_report(&mut self) {
        let Some((px, r)) = self.preview.test_last.take() else {
            tlog("test hover: no preview shown");
            return;
        };
        let mut win = windows::Win32::Foundation::RECT::default();
        if let Some(h) = self.hwnd {
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::GetWindowRect(h, &mut win);
            }
        }
        // Premultiplied BGRA -> straight RGBA.
        let rgba: Vec<u8> = px
            .chunks(4)
            .flat_map(|p| {
                let a = p[3] as u32;
                let un = |c: u8| if a == 0 { 0 } else { ((c as u32 * 255 + a / 2) / a).min(255) as u8 };
                [un(p[2]), un(p[1]), un(p[0]), p[3]]
            })
            .collect();
        let (w, h) = ((r.right - r.left) as u32, (r.bottom - r.top) as u32);
        let path = library::data_dir().join("preview-test.png");
        let saved = image::save_buffer(&path, &rgba, w, h, image::ColorType::Rgba8).is_ok();
        tlog(&format!("test hover popup={},{} {}x{} window={},{} saved={saved}", r.left, r.top, w, h, win.left, win.top));
    }
}

#[cfg(test)]
mod follow_tests {
    use super::*;
    use crate::library::{Progress, ShowTracks};
    use std::collections::BTreeMap;

    #[test]
    fn picks_and_matches_go_along() {
        // Nothing of this is on the disk, as after a move.
        let d = std::env::temp_dir().join("vrv-follow-none");
        let at = |p: &str| d.join(p).to_string_lossy().into_owned();
        let files = vec![at(r"new\Show\Season 1\S01E01.mkv"), at(r"new\Show\Season 1\S01E02.mkv")];
        let (old, new) = (at(r"old\Show\Season 1"), at(r"new\Show\Season 1"));
        let mut s = Store::default();
        s.progress.insert(format!(r"{old}\S01E01.mkv"), Progress { watched: true, updated: 5, ..Default::default() });
        s.show_tracks.insert(old.clone(), ShowTracks::default());
        let m = |id, manual| meta::ShowMeta { id: Some(id), manual, ..Default::default() };
        // VRV had matched the new folder by itself: your pick is worth more.
        let mut shows = BTreeMap::from([(old.clone(), m(7, true)), (new.clone(), m(8, false))]);
        let f = follow(&mut s, &mut shows, &mut BTreeMap::new(), &files);
        assert_eq!((f.files.len(), f.shows.len()), (1, 1));
        assert!(s.progress[&files[0]].watched && s.progress.len() == 1);
        assert_eq!((s.show_tracks.keys().collect::<Vec<_>>(), shows.len(), shows[&new].id), (vec![&new], 1, Some(7)));
        assert_eq!(follow(&mut s, &mut shows, &mut BTreeMap::new(), &files), moved::Moves::default());
        // A pick made in the new place stays, and so does the old one.
        let mut shows = BTreeMap::from([(old.clone(), m(7, true)), (new.clone(), m(8, true))]);
        assert_eq!(follow(&mut s, &mut shows, &mut BTreeMap::new(), &files), moved::Moves::default());
        assert_eq!((shows[&old].id, shows[&new].id), (Some(7), Some(8)));
        // Into a folder for films and TV: what AniList said of it stays, also
        // when TMDB was asked already and knew nothing.
        s.folders = vec![at("new")];
        s.library.set_films_tv(&at("new"), true);
        let mut shows = BTreeMap::from([(old.clone(), m(7, false)), (new.clone(), meta::ShowMeta { not_found: true, source: meta::Source::Tmdb, ..Default::default() })]);
        assert_eq!(follow(&mut s, &mut shows, &mut BTreeMap::new(), &files).shows.len(), 1);
        assert_eq!((shows[&new].id, shows[&new].manual, shows.len()), (Some(7), true, 1));
        // A search that found nothing isn't carried: the new name may do better.
        let mut shows = BTreeMap::from([(old, meta::ShowMeta { not_found: true, ..Default::default() })]);
        assert_eq!(follow(&mut s, &mut shows, &mut BTreeMap::new(), &files), moved::Moves::default());
    }

    /// What would go along in a copy of your data (VRV_DATA_DIR); saves
    /// nothing. Run: cargo test -p vrv follow_real_library -- --ignored --nocapture
    #[test]
    #[ignore]
    fn follow_real_library() {
        let (mut s, mut m) = (Store::load(), MetaStore::load(&library::data_dir()));
        let count = |s: &Store| {
            let v = s.view();
            let watched = v.shows.iter().flat_map(|x| &x.episodes).filter(|e| e.watched).count();
            (watched, v.continue_watching.len(), v)
        };
        let (watched, next, v) = count(&s);
        let files: Vec<String> = v.shows.iter().flat_map(|x| &x.episodes).map(|e| e.file.clone()).collect();
        let had = (s.progress.len(), s.show_settings.len(), s.show_tracks.len(), m.shows.len());
        println!("{} videos, watched {watched}, to go on with {next}", files.len());
        let t = Instant::now();
        let f = follow(&mut s, &mut m.shows, &mut m.titles, &files);
        println!("{} files and {} shows go along, in {:?}", f.files.len(), f.shows.len(), t.elapsed());
        for x in f.shows.iter().chain(&f.files) {
            println!("  {}{}\n    -> {}", x.from, if x.keep { " (kept)" } else { "" }, x.to);
        }
        let (watched, next, _) = count(&s);
        println!("after: watched {watched}, to go on with {next}");
        let kept = f.files.iter().filter(|x| x.keep).count();
        assert_eq!((had.0 + kept, had.1, had.2), (s.progress.len(), s.show_settings.len(), s.show_tracks.len()));
        println!("matches: {} before, {} after", had.3, m.shows.len());
        let t = Instant::now();
        assert_eq!(follow(&mut s, &mut m.shows, &mut m.titles, &files), moved::Moves::default());
        println!("a second look, with nothing to do: {:?}", t.elapsed());
    }
}

#[cfg(test)]
mod track_memory_tests {
    use super::{matching_track, track_choice};

    fn t(lang: &str, name: &str, codec: &str, embedded: bool) -> player::Track {
        player::Track {
            stream_index: 0,
            language: lang.into(),
            name: name.into(),
            codec: codec.into(),
            channels: 0,
            embedded,
            usable: true,
            ass: codec == "ass",
            bitmap: false,
        }
    }

    #[test]
    fn the_same_track_is_found_in_another_episode() {
        // Episode 1: Signs first, the full track second; the viewer took the full one.
        let ep1 = [t("jpn", "Japanese", "ass", true), t("eng", "Signs & Songs", "ass", true), t("eng", "Full Subtitles", "ass", true)];
        let c = track_choice(&ep1, 2, true).unwrap();
        assert_eq!((c.language.as_str(), c.nth, c.embedded), ("English", 1, true));
        // Episode 2 lists them the other way round: the title decides.
        let ep2 = [t("eng", "Full Subtitles", "ass", true), t("eng", "Signs & Songs", "ass", true)];
        assert_eq!(matching_track(&c, &ep2, true), Some(0));
        // Titles that change per episode: the second English track again.
        let ep3 = [t("eng", "Signs [Group]", "ass", true), t("eng", "Dialogue [Group]", "ass", true)];
        assert_eq!(matching_track(&c, &ep3, true), Some(1));
        // One English track: that one.
        assert_eq!(matching_track(&c, &[t("jpn", "", "ass", true), t("eng", "", "ass", true)], true), Some(1));
        // No English at all: none (the default pick stays).
        assert_eq!(matching_track(&c, &[t("jpn", "", "ass", true)], true), None);
    }

    #[test]
    fn a_track_inside_the_file_never_matches_a_file_beside_it() {
        let c = track_choice(&[t("eng", "English", "subrip", true)], 0, true).unwrap();
        // Sidecar files are listed before the tracks inside the video: wait for those.
        let sidecar_only = [t("", "Show - 02.en.srt", "subrip", false)];
        assert_eq!(matching_track(&c, &sidecar_only, true), None);
        let listed = [t("", "Show - 02.en.srt", "subrip", false), t("eng", "English", "subrip", true)];
        assert_eq!(matching_track(&c, &listed, true), Some(1));
        // And a picked file beside the video finds the next episode's file.
        let f = track_choice(&listed, 0, true).unwrap();
        assert_eq!((f.language.as_str(), f.embedded), ("English", false));
        assert_eq!(matching_track(&f, &[t("eng", "English", "subrip", true), t("", "Show - 03.en.srt", "subrip", false)], true), Some(1));
    }

    #[test]
    fn audio_by_language_then_title() {
        let ep1 = [t("jpn", "Japanese 2.0", "flac", true), t("eng", "English 5.1", "eac3", true)];
        let c = track_choice(&ep1, 0, false).unwrap();
        assert_eq!(c.language, "Japanese");
        let ep2 = [t("eng", "English 5.1", "eac3", true), t("jpn", "Japanese 2.0", "flac", true)];
        assert_eq!(matching_track(&c, &ep2, false), Some(1));
    }
}

#[cfg(test)]
mod lang_tests {
    #[test]
    fn subtitle_file_languages() {
        assert_eq!(super::file_lang("Test Show - S01E05 - Sample.en.srt").as_deref(), Some("English"));
        assert_eq!(super::file_lang("Ep01.jpn.ass").as_deref(), Some("Japanese"));
        assert_eq!(super::file_lang("2_English.ass"), None);
        assert_eq!(super::file_lang("Show - 05.srt"), None);
    }

    #[test]
    fn second_subtitle_pick() {
        let t = |lang: &str, name: &str, usable: bool| player::Track {
            stream_index: 0, language: lang.into(), name: name.into(), codec: "ass".into(),
            channels: 0, embedded: true, usable, ass: true, bitmap: false,
        };
        // Call of the Night S2's tracks, plus a Spanish and an unreadable Japanese one.
        let subs = [
            t("eng", "Signs & Songs [Commie]", true),
            t("eng", "Full Subtitles [Commie]", true),
            t("jpn", "Japanese Subtitles (Netflix)", true),
            t("spa", "", true),
            t("jpn", "", false),
        ];
        assert!(super::signs_only(&subs[0]) && !super::signs_only(&subs[1]) && !super::signs_only(&subs[2]));
        assert!(super::signs_only(&t("eng", "Signs/Song for Dub", true)) && !super::signs_only(&t("eng", "English [Full] (PGS)", true)));
        // Never the main track or an unreadable one.
        assert_eq!(super::second_choices(&subs, Some(1)), vec![0, 2, 3]);
        // A new episode gets only the remembered language.
        assert_eq!(super::second_in(&subs, Some(1), "Japanese"), Some(2));
        assert_eq!(super::second_in(&subs, Some(1), "French"), None);
        assert_eq!(super::second_in(&subs, Some(1), ""), None);
        // The switch: remembered language, else another language, else any; dialogue before signs.
        assert_eq!(super::second_candidate(&subs, Some(1), "Japanese"), Some(2));
        let no_jp = [t("eng", "Signs & Songs", true), t("eng", "Dialogue", true), t("spa", "", true)];
        assert_eq!(super::second_candidate(&no_jp, Some(1), "Japanese"), Some(2));
        let eng_only = [t("eng", "Signs & Songs", true), t("eng", "Dialogue", true), t("eng", "Full (SRT)", true)];
        assert_eq!(super::second_candidate(&eng_only, Some(1), "Japanese"), Some(2));
        assert_eq!(super::second_candidate(&subs[..2], Some(1), "Japanese"), Some(0));
        assert_eq!(super::second_candidate(&subs[..1], Some(0), ""), None);
    }
}

// ---------------------------------------------------------------- torrents

impl App {
    /// `file` may be a torrent's: it's in the download folder, or in a folder
    /// a torrent saves into elsewhere (a show's folder, one chosen for it).
    fn in_torrent_folder(&self, file: &str) -> bool {
        let p = &self.store.torrents;
        torrents::is_under(file, &torrents::download_dir(p).to_string_lossy()) || p.saved_in.iter().any(|d| torrents::is_under(file, d))
    }

    /// Starts the torrent engine on a worker thread, held to the chosen network.
    fn torrent_start(&mut self) {
        if matches!(self.torrents.net, Net::Starting(_) | Net::Running(_)) {
            return;
        }
        let interface = match torrents::choose_interface(&self.store.torrents) {
            Ok(i) => i,
            Err(net) => {
                self.torrents.net = net;
                self.torrent_pending = None;
                self.render_downloads();
                return;
            }
        };
        // A VPN taken because nothing was chosen yet becomes the choice.
        if self.store.torrents.interface.is_empty() {
            if let Some(n) = &interface {
                self.store.torrents.interface = n.clone();
                self.store.save();
                self.toast(&format!("Torrents will use only {n}"));
            }
        }
        self.torrents.net = Net::Starting(interface.clone());
        self.render_downloads();
        let prefs = self.store.torrents.clone();
        let lock = self.torrent_lock.clone();
        std::thread::spawn(move || {
            // The VPN's forwarded port first: torrents listen on it.
            let forwarded = match (&interface, prefs.port_forward) {
                (Some(n), true) => torrents::forward_port(n),
                _ => None,
            };
            let port = forwarded.as_ref().and_then(|f| f.as_ref().ok().copied());
            let cfg = torrents::config(&prefs, interface.clone(), port);
            let r = {
                let _guard = lock.lock();
                torrent::Engine::start(&cfg).map(Arc::new).map_err(|e| format!("{e:#}"))
            };
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    a.torrents.forwarded = forwarded;
                    a.torrent_started(r, interface)
                })
            });
        });
    }

    /// Keeps the forwarded port (Proton's mapping lasts 60 s). If the VPN
    /// gives another port, torrents restart on it.
    fn torrent_renew_port(&mut self) {
        let (Net::Running(Some(n)), Some(Ok(port))) = (self.torrents.net.clone(), self.torrents.forwarded.clone()) else { return };
        std::thread::spawn(move || {
            let r = torrents::forward_port(&n);
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    match r {
                        Some(Ok(p)) if p != port => {
                            a.toast(&format!("The VPN forwards port {p} now: torrents restart on it"));
                            a.torrent_stop(Net::Off);
                            a.torrent_start();
                        }
                        Some(Ok(_)) => {}
                        Some(Err(e)) => a.torrents.forwarded = Some(Err(e)),
                        None => {}
                    }
                })
            });
        });
    }

    fn torrent_started(&mut self, r: Result<Arc<torrent::Engine>, String>, interface: Option<String>) {
        // Stopped or switched to another network meanwhile: this start is stale.
        if self.torrents.net != Net::Starting(interface.clone()) {
            if let Ok(e) = r {
                let lock = self.torrent_lock.clone();
                std::thread::spawn(move || {
                    let _guard = lock.lock();
                    e.shutdown();
                });
            }
            return;
        }
        match r {
            Ok(e) => {
                self.torrents.engine = Some(e);
                self.torrents.net = Net::Running(interface);
                self.torrent_poll();
                if let Some(link) = self.torrent_pending.take() {
                    self.dl_add_here(link);
                }
                if let Some(f) = self.torrent_play_pending.take() {
                    if self.file.as_deref() == Some(f.as_str()) {
                        self.start_playback(&f);
                    }
                }
            }
            Err(e) => {
                self.torrents.net = Net::Failed(e);
                self.torrent_pending = None;
            }
        }
        self.render_downloads();
    }

    /// Stops the engine on a worker thread (rqbit pauses every torrent and
    /// saves first). The file map stays: the library keeps hiding files you
    /// didn't choose, and their episodes say torrents aren't running.
    fn torrent_stop(&mut self, net: Net) {
        // A stream can't go on: its cache goes with the engine (Engine::shutdown).
        if let Some(s) = self.stream.take()
            && self.file.as_deref().is_some_and(|f| s.has(f))
        {
            self.close_player();
            self.toast("The stream stopped with the torrents");
        }
        if let Some(e) = self.torrents.engine.take() {
            let lock = self.torrent_lock.clone();
            std::thread::spawn(move || {
                let _guard = lock.lock();
                e.shutdown();
            });
        }
        self.torrents.net = net;
        self.render_downloads();
    }

    /// New statuses from the engine. Redraws the page, and the library when
    /// the torrents' files changed.
    fn torrent_poll(&mut self) {
        let Some(e) = self.torrents.engine.clone() else { return };
        self.torrents.update(e.torrents());
        // Where torrents save outside the download folder, for the next start.
        let outside = torrents::folders_outside(&self.torrents.statuses, &torrents::download_dir(&self.store.torrents).to_string_lossy());
        if outside != self.store.torrents.saved_in {
            self.store.torrents.saved_in = outside;
            self.store.save();
        }
        let mut seen: Vec<(String, bool)> = self
            .torrents
            .statuses
            .iter()
            .filter(|t| !t.stream)
            .flat_map(|t| t.files.iter().map(|f| (t.folder.join(&f.path).to_string_lossy().into_owned(), f.wanted)))
            .collect();
        seen.sort();
        if seen != self.torrent_files_seen {
            self.torrent_files_seen = seen;
            self.refresh_library();
        }
        // An episode opening from a torrent: how its start is coming along.
        if self.torrent_prepare.is_some() {
            if let (Some(f), Some(ui)) = (self.file.clone(), self.ui()) {
                if let Some(t) = self.torrents.file(&f).and_then(|r| self.torrents.statuses.iter().find(|t| t.id == r.id)) {
                    ui.set_video_hint(ss(format!(
                        "Getting the start of the episode from the torrent… {} peer{} · {}",
                        t.peers,
                        if t.peers == 1 { "" } else { "s" },
                        torrents::speed(t.down_bps)
                    )));
                }
            }
        }
        self.render_downloads();
    }

    /// Torrents pause when their network disconnects and carry on when it's back.
    fn torrent_health(&mut self) {
        let up = |n: &str| torrent::net::find(n).is_some_and(|a| a.usable());
        match self.torrents.net.clone() {
            Net::Running(Some(n)) if !up(&n) => {
                self.torrent_stop(Net::Waiting(n.clone()));
                self.toast(&format!("{n} disconnected: torrents paused"));
            }
            Net::Waiting(n) if up(&n) => {
                self.torrents.net = Net::Off;
                self.torrent_start();
                self.toast(&format!("{n} is back: torrents carry on"));
            }
            Net::NeedsChoice if self.store.torrents.interface.is_empty() && torrent::net::choices().iter().any(|a| a.vpn) => {
                self.torrents.net = Net::Off;
                self.torrent_start();
            }
            _ => {}
        }
        if self.page == Page::Downloads {
            self.torrents.adapters = torrent::net::choices();
        }
    }

    fn render_downloads(&mut self) {
        if self.page != Page::Downloads {
            return;
        }
        let Some(ui) = self.ui() else { return };
        let mut view = self.torrents.view(&self.store.torrents);
        if self.far.state.how != far::How::None {
            let there = self.to_server();
            let (say, tone) = self.there_line(there);
            (view.server, view.there, view.there_say, view.there_tone) = (ss(self.far_name()), there, ss(say), tone);
        }
        view.busy |= self.there.adding.is_some();
        // Where new ones go comes first.
        let (here, mut rows) = (self.torrents.rows(), self.there.rows(&self.far.ids));
        if view.there { rows.extend(here) } else { rows.splice(0..0, here); }
        ui.set_dl_view(view);
        ui.set_dl_rows(model(rows));
        ui.set_dl_any_done(self.torrents.statuses.iter().any(|t| !t.stream && t.finished()) || self.there.items().iter().any(|i| i.finished));
        ui.set_dl_pick(self.there.pick.as_ref().map_or_else(|| self.torrents.pick_view(&self.store.torrents), there::Pick::view));
        ui.set_dl_search(self.finder.view());
    }

    /// Searches with the chosen plugin on a worker thread. Its web requests go
    /// over the torrents' network (the VPN), like the torrents it finds.
    fn dl_find(&mut self, query: String) {
        let query = query.trim().to_string();
        if query.is_empty() || self.finder.busy {
            return;
        }
        let Some(plugin) = self.finder.plugin().cloned() else { return };
        let interface = match torrents::choose_interface(&self.store.torrents) {
            Ok(i) => i,
            Err(Net::Waiting(n)) => {
                self.finder.set_status(format!("{n} isn't connected, so VRV won't search: searches use the torrents' network."), true);
                return self.render_downloads();
            }
            Err(_) => {
                self.finder.set_status("Choose the network torrents may use first (above): searches use it too.".into(), true);
                return self.render_downloads();
            }
        };
        let category = self.finder.category();
        self.finder.busy = true;
        self.finder.set_status(format!("Searching {}…", plugin.name), false);
        self.render_downloads();
        std::thread::spawn(move || {
            let r = crate::finder::run(&plugin, &query, &category, interface.as_deref());
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    a.finder.done(r);
                    a.render_downloads();
                })
            });
        });
    }

    /// Reads a magnet link's, link's or .torrent file's details (a magnet's
    /// come from peers), then lets you choose the files.
    fn dl_add(&mut self, link: String) {
        let link = link.trim().trim_matches('"').to_string();
        // Find's intent belongs to its own link only.
        if self.torrent_intent.as_ref().is_some_and(|(l, _)| *l != link) {
            self.torrent_intent = None;
        }
        let aim = self.torrent_aim.take().filter(|(l, _)| *l == link).map(|(_, a)| a).unwrap_or_default();
        if link.is_empty() || self.torrents.resolving.is_some() || self.there.adding.is_some() {
            return;
        }
        let intent = self.torrent_intent.as_ref().map(|(_, i)| *i);
        self.dl_pick_drop();
        self.dl_from = Some((link.clone(), intent, aim.clone()));
        if self.to_server() && !intent.is_some_and(|i| i.stream) { self.there_add(link, aim) } else { self.dl_add_here(link) }
    }

    fn dl_add_here(&mut self, link: String) {
        if self.torrents.resolving.is_some() {
            return;
        }
        let Some(engine) = self.torrents.engine.clone() else {
            // Start first; the link is added once the engine runs.
            self.torrent_pending = Some(link);
            self.torrent_start();
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.torrents.resolving = Some(cancel.clone());
        self.torrents.pick = None;
        self.torrents.status = Some(("Getting the torrent’s details…".into(), false));
        self.render_downloads();
        std::thread::spawn(move || {
            let r = engine.resolve(&link, Duration::from_secs(120), &cancel).map_err(|e| format!("{e:#}"));
            let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.dl_resolved(r)));
        });
    }

    fn dl_resolved(&mut self, r: Result<torrent::Listing, String>) {
        let cancelled = self.torrents.resolving.take().is_some_and(|c| c.load(Ordering::Relaxed));
        let intent = self.torrent_intent.take().map(|(_, i)| i);
        match r {
            Ok(mut listing) => {
                self.torrents.status = None;
                if let Some(ui) = self.ui() {
                    ui.set_dl_link(ss(""));
                }
                if let Some(p) = std::env::var("VRV_TEST_TORRENT_PEER").ok().and_then(|p| p.parse().ok()) {
                    listing.peers.push(p);
                }
                torrents::sort_files(&mut listing);
                let on = torrents::default_choice(&listing);
                let anilist = intent.and_then(|i| i.anilist);
                let show_folder = self.show_folder_for(&listing, anilist);
                tlog(&format!("torrent: {} -> show folder {show_folder:?}", listing.name));
                self.torrents.pick = Some(torrents::Pick { listing, on, folder: None, show_folder, anilist });
                // From Find: only the episode's file, and Play starts it.
                if let (Some(i), Some(p)) = (intent, self.torrents.pick.as_mut()) {
                    // A whole season (TMDB) to download: in a pack of several, its files.
                    if let (None, Some(s), false, false) = (i.episode, i.season, i.play, i.stream) {
                        discover::choose_season(&p.listing.files, &mut p.on, s);
                    }
                    let one = (i.play || i.stream || i.episode.is_some()) && discover::choose_episode(&p.listing.files, &mut p.on, i.episode, i.season);
                    if i.stream && one {
                        self.dl_pick_stream();
                        return;
                    }
                    if i.play && one {
                        self.dl_pick_confirm(true);
                        return;
                    }
                    if let (Some(e), false) = (i.episode, one) {
                        self.torrents.status = Some((format!("Choose the file for episode {e} below: the file names don’t make it clear."), false));
                    }
                }
                // Tests: VRV_TEST_TORRENT_PICK=1 stops at the file choice (for a picture).
                if std::env::var_os("VRV_TEST_TORRENT").is_some() && std::env::var_os("VRV_TEST_TORRENT_PICK").is_none() {
                    if std::env::var_os("VRV_TEST_TORRENT_STREAM").is_some() {
                        self.dl_pick_stream();
                    } else {
                        self.dl_pick_confirm(std::env::var_os("VRV_TEST_TORRENT_PLAY").is_some());
                    }
                    return;
                }
            }
            Err(_) if cancelled => self.torrents.status = None,
            Err(e) => self.torrents.status = Some((format!("Couldn’t get the torrent: {e}"), true)),
        }
        self.render_downloads();
    }

    /// For a torrent with one episode: the folder of its show in your library
    /// (torrents::show_folder_for), when that's switched on and nothing there
    /// has the episode's file name.
    fn show_folder_for(&self, listing: &torrent::Listing, anilist: Option<i64>) -> Option<PathBuf> {
        let [file] = listing.files.as_slice() else { return None };
        if !self.store.torrents.show_folders || !torrents::is_video(&file.path) {
            return None;
        }
        let shows: Vec<torrents::LibraryShow> = self
            .view
            .shows
            .iter()
            .map(|s| {
                let m = self.meta.shows.get(&s.key).filter(|m| m.is_matched());
                let mut names = vec![s.title.clone()];
                if let Some(m) = m {
                    names.extend([m.title.clone(), m.romaji.clone()]);
                }
                torrents::LibraryShow {
                    folder: s.key.clone(),
                    anilist: m.and_then(|m| m.id),
                    names,
                    seasons: s.episodes.iter().map(|e| library::season_of(&e.file)).collect(),
                }
            })
            .collect();
        let dir = PathBuf::from(torrents::show_folder_for(&file.path, anilist, &shows)?);
        torrents::free_in(&dir, listing).then_some(dir)
    }

    /// The torrent waiting for its files to be chosen isn't wanted after all.
    fn dl_pick_drop(&mut self) {
        self.torrents.pick = None;
        if let Some(p) = self.there.pick.take() {
            std::thread::spawn(move || there::forget(&p.key));
        }
    }

    // ------------------------------------ Downloads > Download to: The server

    /// The connected server downloads what's added. Also while it doesn't
    /// answer: then nothing is downloaded, not on this PC either.
    fn to_server(&self) -> bool {
        self.store.torrents.there && (self.far.state.how != far::How::None || far::joined())
    }

    /// The switch. A torrent waiting for its files to be chosen goes along.
    fn dl_there(&mut self, on: bool) {
        if on == self.store.torrents.there {
            return;
        }
        self.store.torrents.there = on;
        self.store.save();
        self.torrents.status = None;
        if (self.torrents.pick.is_some() || self.there.pick.is_some())
            && let Some((link, intent, aim)) = self.dl_from.clone()
        {
            self.torrent_intent = intent.map(|i| (link.clone(), i));
            self.torrent_aim = Some((link.clone(), aim));
            self.dl_add(link);
        }
        self.there_poll();
        self.render_downloads();
    }

    /// What the page says beside the switch, and how good that is.
    fn there_line(&self, there: bool) -> (String, i32) {
        let name = self.far_name();
        if !there {
            return (format!("This PC downloads, over the network below. {name} can do it instead, also while this PC is off."), 2);
        }
        match (self.far.state.how, &self.there.list) {
            (far::How::Joining, _) => (format!("Looking for {name}…"), 2),
            (far::How::Off, _) => (format!("{name} doesn’t answer, so nothing new can be downloaded there. Is that PC on, and its media server running?"), 3),
            (far::How::Stranger, _) => (far::Trouble::Stranger.say(&name), 3),
            (_, None) => (format!("Asking {name}…"), 2),
            (_, Some(Err(e))) => (e.say(&name), 3),
            (_, Some(Ok(l))) => (format!("{name}: {}", l.say), match l.net.as_str() { "on" => 1, "start" => 2, _ => 3 }),
        }
    }

    /// Asks the server for its downloads, while their page is open.
    fn there_poll(&mut self) {
        if self.page != Page::Downloads || self.far.state.how != far::How::On {
            // What it did when it last answered says nothing about now.
            if self.far.state.how != far::How::On {
                self.there.list = None;
            }
            return;
        }
        if self.there.asking.is_some_and(|t| t.elapsed() < Duration::from_secs(30)) {
            return;
        }
        let since = Instant::now();
        self.there.asking = Some(since);
        std::thread::spawn(move || {
            let r = there::list();
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    // Another one was asked for meanwhile, or VRV left the server.
                    if a.there.asking != Some(since) {
                        return;
                    }
                    a.there.asking = None;
                    let r = Some(r);
                    if a.there.list != r {
                        a.there.list = r;
                        a.render_downloads();
                    }
                })
            });
        });
    }

    fn there_say(&mut self, text: String, warn: bool) {
        tlog(&format!("server's downloads: {text}"));
        self.torrents.status = Some((text, warn));
        self.render_downloads();
    }

    fn there_add(&mut self, link: String, aim: there::Aim) {
        let cancel = Arc::new(AtomicBool::new(false));
        self.there.adding = Some(cancel.clone());
        let text = format!("{} gets the torrent’s details…", self.far_name());
        self.there_say(text, false);
        std::thread::spawn(move || {
            let r = there::add(&link, &aim, &|| cancel.load(Ordering::Relaxed));
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    // Of a server VRV has left since: nothing to say any more.
                    if a.there.adding.as_ref().is_some_and(|c| Arc::ptr_eq(c, &cancel)) {
                        a.there_came(r);
                    }
                })
            });
        });
    }

    fn there_came(&mut self, r: Result<there::Pick, far::Trouble>) {
        let cancelled = self.there.adding.take().is_some_and(|c| c.load(Ordering::Relaxed));
        let intent = self.torrent_intent.take().map(|(_, i)| i);
        let name = self.far_name();
        if cancelled {
            if let Ok(p) = r {
                std::thread::spawn(move || there::forget(&p.key));
            }
            self.torrents.status = None;
            return self.render_downloads();
        }
        let p = match r {
            Ok(p) => p,
            Err(e) => return self.there_say(format!("Nothing was downloaded. {}", e.say(&name)), true),
        };
        if let Some(ui) = self.ui() {
            ui.set_dl_link(ss(""));
        }
        if p.listed() {
            self.there.open.insert(p.hash);
            self.there_poll();
            return self.there_say(format!("{name} has that torrent in its list already."), false);
        }
        self.torrents.status = p.note.clone().map(|n| (n, false));
        // Play in Find, when it's clear which file that is.
        let mut take = intent.is_some_and(|i| i.play) && p.clear();
        let mut play = take;
        // Tests, as in dl_resolved.
        if std::env::var_os("VRV_TEST_TORRENT").is_some() && std::env::var_os("VRV_TEST_TORRENT_PICK").is_none() {
            (take, play) = (true, std::env::var_os("VRV_TEST_TORRENT_PLAY").is_some());
        }
        tlog(&format!("server's downloads: to choose from {p:?}"));
        self.there.pick = Some(p);
        if take { self.there_take(play) } else { self.render_downloads() }
    }

    /// The server downloads the ticked files to the picked place.
    fn there_take(&mut self, play: bool) {
        let Some(pick) = self.there.pick.take() else { return };
        let Some(chosen) = pick.chosen() else {
            self.there.pick = Some(pick);
            return;
        };
        let text = format!("{} starts the download…", self.far_name());
        self.there_say(text, false);
        std::thread::spawn(move || {
            let r = there::take(&pick.key, chosen);
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| match r {
                    Ok((hash, id)) => {
                        tlog(&format!("server's downloads: started {hash} {id:?}"));
                        a.torrents.status = None;
                        a.there.open.insert(hash);
                        a.there.play = id.filter(|_| play).map(|id| (id, Instant::now() + Duration::from_secs(45)));
                        // Its library has the episodes from now on.
                        far::look();
                        a.there_poll();
                        a.there_play();
                        a.render_downloads();
                    }
                    Err(e) => {
                        // Another place, or another try.
                        if a.there.adding.is_none() && a.there.pick.is_none() && a.torrents.pick.is_none() {
                            a.there.pick = Some(pick);
                        }
                        let text = format!("Nothing was downloaded. {}", e.say(&a.far_name()));
                        a.there_say(text, true);
                    }
                })
            });
        });
    }

    /// "Download and play" goes on once the library here has the video.
    fn there_play(&mut self) {
        let Some((id, until)) = self.there.play.clone() else { return };
        // You went on to something else meanwhile.
        if self.file.is_some() {
            self.there.play = None;
            return;
        }
        if let Some(file) = self.far.ids.iter().find(|(_, x)| **x == id).map(|(f, _)| f.clone()) {
            self.there.play = None;
            tlog(&format!("server's downloads: plays {file}"));
            self.play(&file);
        } else if Instant::now() > until {
            self.there.play = None;
            let name = self.far_name();
            self.toast(&format!("{name} is downloading it, but it isn’t in the library here yet"));
        }
    }

    /// `done`: what to say once it did.
    fn there_do(&mut self, hash: String, what: &'static str, i: i32, done: Option<String>) {
        std::thread::spawn(move || {
            let r = there::act(&hash, what, i);
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    match r {
                        Ok(()) => {
                            if let Some(d) = done {
                                a.toast(&d);
                                far::look();
                            }
                        }
                        Err(e) => {
                            let text = e.say(&a.far_name());
                            a.toast(&text);
                        }
                    }
                    // The list from before that isn't waited for.
                    a.there.asking = None;
                    a.there_poll();
                })
            });
        });
    }

    fn there_remove(&mut self, hash: String, delete: bool) {
        let Some(item) = self.there.items().iter().find(|i| i.hash == hash) else { return };
        let done = format!("Removed {} from the server’s downloads", item.name);
        // The playing episode goes with it, unless it's whole and stays.
        let id = self.file.as_ref().and_then(|f| self.far.ids.get(f));
        if id.is_some_and(|id| item.files.iter().any(|f| f.id == *id && (delete || !f.whole()))) {
            self.close_player();
        }
        self.there_do(hash, if delete { "delete" } else { "remove" }, 0, Some(done));
    }

    fn dl_cancel(&mut self) {
        if let Some(c) = self.torrents.resolving.as_ref().or(self.there.adding.as_ref()) {
            c.store(true, Ordering::Relaxed);
            self.torrents.status = Some(("Cancelling…".into(), false));
        }
        self.render_downloads();
    }

    fn dl_pick_toggle(&mut self, index: i32) {
        if let Some(p) = &mut self.there.pick {
            p.toggle(index);
        }
        if let Some(p) = &mut self.torrents.pick {
            if let Some(k) = p.listing.files.iter().position(|f| f.index as i32 == index) {
                p.on[k] = !p.on[k];
            }
        }
        self.render_downloads();
    }

    fn dl_pick_all(&mut self, on: bool) {
        if let Some(p) = &mut self.there.pick {
            p.all(on);
        }
        if let Some(p) = &mut self.torrents.pick {
            for (f, o) in p.listing.files.iter().zip(p.on.iter_mut()) {
                *o = on && torrents::is_video(&f.path);
            }
        }
        self.render_downloads();
    }

    /// Downloads the chosen files, with the subtitle files that go with them.
    fn dl_pick_confirm(&mut self, play: bool) {
        if self.there.pick.is_some() {
            return self.there_take(play);
        }
        let (Some(pick), Some(engine)) = (self.torrents.pick.take(), self.torrents.engine.clone()) else { return };
        let files = torrents::with_subtitles(&pick.listing, &pick.on);
        if files.is_empty() {
            self.torrents.pick = Some(pick);
            return;
        }
        // Its own folder in the download folder (or the one you chose): named
        // after the show for one episode, after the torrent for several. One
        // episode of a show you have goes in that show's folder instead, if
        // still nothing there has its file's name (rqbit would write into it).
        let mut pick = pick;
        // Streaming it now: the download takes over, and the engine removes
        // the stream's cache before it adds the download (Engine::add).
        if self.stream.as_ref().is_some_and(|s| s.info_hash.eq_ignore_ascii_case(&pick.listing.info_hash)) {
            self.stream = None;
            self.close_player();
        }
        if pick.show_folder.as_deref().is_some_and(|d| !torrents::free_in(d, &pick.listing)) {
            pick.show_folder = None;
        }
        let target = pick.target(&self.store.torrents);
        let first_video = pick.listing.files.iter().zip(&pick.on).find(|(f, on)| **on && torrents::is_video(&f.path)).map(|(f, _)| f.index);
        if pick.folder.is_some() || pick.show_folder.is_none() {
            let base = pick.folder.clone().unwrap_or_else(|| torrents::download_dir(&self.store.torrents));
            let _ = std::fs::create_dir_all(&base);
            // In the library, so its episodes appear there.
            if !self.store.contains(&base) {
                self.store.add_folder(&base);
            }
        }
        tlog(&format!("torrent: saving {} in {}", pick.listing.name, target.display()));
        self.torrents.status = Some(("Starting the download…".into(), false));
        self.render_downloads();
        std::thread::spawn(move || {
            let r = engine.add(&pick.listing, &files, Some(&target)).map_err(|e| format!("{e:#}"));
            let path = r.as_ref().ok().and_then(|id| engine.status(*id)).zip(first_video).and_then(|(s, i)| s.file_path(i));
            let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.dl_added(r, path, play)));
        });
    }

    fn dl_added(&mut self, r: Result<torrent::Id, String>, path: Option<PathBuf>, play: bool) {
        match r {
            Ok(id) => {
                self.torrents.status = None;
                self.torrents.open.insert(id.0);
                self.torrent_poll();
                if let (true, Some(p)) = (play, path) {
                    self.refresh_library_now();
                    self.play(&p.to_string_lossy());
                } else {
                    self.refresh_library();
                }
            }
            Err(e) => self.torrents.status = Some((format!("Couldn’t start the download: {e}"), true)),
        }
        self.render_downloads();
    }

    /// Stream: plays the first chosen video without keeping it. The torrent
    /// fetches into a hidden cache only what the player reads next, and its
    /// other videos play after it (see StreamPlay).
    fn dl_pick_stream(&mut self) {
        let (Some(pick), Some(engine)) = (self.torrents.pick.take(), self.torrents.engine.clone()) else { return };
        let first = pick.listing.files.iter().zip(&pick.on).find(|(f, on)| **on && torrents::is_video(&f.path)).map(|(f, _)| f.index);
        let Some(first) = first else {
            self.torrents.pick = Some(pick);
            self.torrents.status = Some(("Choose the video to stream.".into(), true));
            return self.render_downloads();
        };
        tlog(&format!("torrent: streaming {} file {first}", pick.listing.name));
        self.torrents.status = Some(("Starting the stream…".into(), false));
        self.render_downloads();
        let listing = pick.listing;
        std::thread::spawn(move || {
            let r = engine.stream(&listing, first).map_err(|e| format!("{e:#}"));
            let st = match &r {
                Ok(torrent::Streamed::Cache(id) | torrent::Streamed::Download(id)) => engine.status(*id),
                Err(_) => None,
            };
            let _ = slint::invoke_from_event_loop(move || with_app(move |a| a.dl_streamed(r, st, listing, first)));
        });
    }

    fn dl_streamed(&mut self, r: Result<torrent::Streamed, String>, st: Option<torrent::Status>, listing: torrent::Listing, first: usize) {
        self.torrents.status = None;
        let (st, cache) = match (r, st) {
            (Ok(torrent::Streamed::Cache(_)), Some(st)) => (st, true),
            (Ok(torrent::Streamed::Download(_)), Some(st)) => (st, false),
            (Ok(_), None) => {
                self.torrents.status = Some(("Couldn’t stream it: the torrent went away".into(), true));
                return self.render_downloads();
            }
            (Err(e), _) => {
                self.torrents.status = Some((format!("Couldn’t stream it: {e}"), true));
                return self.render_downloads();
            }
        };
        if !cache {
            // In your downloads already: it plays from there (and stays).
            let wanted = st.files.iter().any(|f| f.index == first && f.wanted);
            match st.file_path(first).filter(|_| wanted) {
                Some(p) => {
                    self.torrent_poll();
                    self.play(&p.to_string_lossy());
                    self.toast("You’re downloading this torrent: it plays from the download");
                }
                None => {
                    self.torrents.status =
                        Some(("This torrent is in your downloads without that file: open it below and add the file to play it.".into(), true))
                }
            }
            return self.render_downloads();
        }
        let videos: Vec<usize> = listing.files.iter().filter(|f| torrents::is_video(&f.path)).map(|f| f.index).collect();
        let files: Vec<(usize, String)> = videos.iter().filter_map(|&i| st.file_path(i).map(|p| (i, p.to_string_lossy().into_owned()))).collect();
        let subs = videos
            .iter()
            .map(|&i| {
                let on: Vec<bool> = listing.files.iter().map(|f| f.index == i).collect();
                (i, torrents::with_subtitles(&listing, &on).into_iter().filter(|&x| x != i).collect())
            })
            .collect();
        let Some(path) = files.iter().find(|(i, _)| *i == first).map(|(_, p)| p.clone()) else { return self.render_downloads() };
        // A stream of another torrent ends once this one plays (one at a time).
        let old = self.stream.take().filter(|s| s.id != st.id);
        self.stream = Some(StreamPlay { id: st.id, info_hash: listing.info_hash.clone(), name: st.name.clone(), files, subs, next_fetched: false });
        self.torrent_poll();
        self.render_downloads();
        self.play(&path);
        if let Some(o) = old {
            self.stream_drop(o);
        }
    }

    /// Ends stream mode: its torrent and its cache are removed.
    fn stream_end(&mut self) {
        if let Some(s) = self.stream.take() {
            self.stream_drop(s);
        }
    }

    fn stream_drop(&mut self, s: StreamPlay) {
        let Some(engine) = self.torrents.engine.clone() else { return };
        tlog(&format!("torrent: the stream of {} ends, its cache goes", s.name));
        std::thread::spawn(move || {
            let r = engine.remove(s.id, true);
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    if let Err(e) = r {
                        tlog(&format!("torrent: removing the stream: {e:#}"));
                    }
                    a.torrent_poll();
                })
            });
        });
    }

    /// Each second while a torrent file plays: its fetched parts on the seek
    /// bar; in stream mode also how far ahead it fetches (two minutes of
    /// video) and the cache's size (what was watched goes first).
    fn torrent_play_tick(&mut self) {
        let Some(ui) = self.ui() else { return };
        let playing = match (self.file.as_deref(), &self.torrents.engine) {
            (Some(f), Some(te)) => self.torrents.streaming(f).map(|r| (r, te.clone())),
            _ => None,
        };
        let Some((r, te)) = playing else {
            if self.fetched_shown {
                self.fetched_shown = false;
                ui.set_fetched_parts(model(Vec::new()));
            }
            return;
        };
        let parts: Vec<crate::SeekPart> = te.fetched(r.id, r.index).unwrap_or_default().into_iter().map(|(start, end)| crate::SeekPart { start, end }).collect();
        ui.set_fetched_parts(model(parts));
        self.fetched_shown = true;
        let (Some(sp), Some(s), Some(file)) = (self.stream.as_ref().filter(|s| s.id == r.id), self.stats.as_ref(), self.file.as_deref()) else { return };
        let len = self.torrents.statuses.iter().find(|t| t.id == r.id).and_then(|t| t.files.iter().find(|f| f.index == r.index)).map_or(0, |f| f.len);
        if self.stream_trimming || s.duration_s <= 0.0 || len == 0 {
            return;
        }
        let bytes_per_sec = (len as f64 / s.duration_s) as u64;
        let cap = torrents::stream_cap(&self.store.torrents);
        let trim = torrent::Trim {
            file: r.index,
            playhead: ((s.position_s / s.duration_s).clamp(0.0, 1.0) * len as f64) as u64,
            bytes_per_sec,
            cap,
            next: if sp.next_fetched { sp.after(file).map(|(i, _)| *i) } else { None },
            keep: sp.subs.get(&r.index).cloned().unwrap_or_default(),
        };
        let window = torrent::cache::window(bytes_per_sec, cap);
        let id = r.id;
        self.stream_trimming = true;
        std::thread::spawn(move || {
            let r = te.set_stream_window(id, window).and_then(|()| te.trim_stream(id, &trim)).map_err(|e| format!("{e:#}"));
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    a.stream_trimming = false;
                    match r {
                        Ok(0) => {}
                        Ok(n) => tlog(&format!("torrent: the stream's cache let go of {} already watched", torrents::size(n))),
                        Err(e) => tlog(&format!("torrent: stream cache: {e}")),
                    }
                })
            });
        });
    }

    fn dl_set_cache(&mut self, index: i32) {
        let Some((mb, _)) = torrents::CACHE_SIZES.get(index as usize).copied() else { return };
        self.store.torrents.stream_cache_mb = mb;
        self.store.save();
        self.render_downloads();
    }

    /// One step of VRV_TEST_PLAYER (see test_hook).
    fn test_player_step(&mut self, step: &str) {
        tlog(&format!("test player: {step}"));
        match step {
            "next" => self.play_next(),
            "close" => self.close_player(),
            "log" => self.test_player_log(),
            // play:<file>, preset:<id>, shot, panel:<tab>, page:settings.
            s if s.starts_with("play:") => self.play(&s["play:".len()..]),
            s if s.starts_with("preset:") => self.apply_preset(&s["preset:".len()..]),
            s if s.starts_with("on:") => self.field_bool(&s["on:".len()..], true),
            s if s.starts_with("off:") => self.field_bool(&s["off:".len()..], false),
            "shot" => self.screenshot(),
            "full" => self.toggle_fullscreen(None),
            s if s.starts_with("bar:") => self.set_stats_bar(&s["bar:".len()..] == "1"),
            s if s.starts_with("rate:") => self.set_rate(s["rate:".len()..].parse().unwrap_or(1.0)),
            s if s.starts_with("key:") => {
                self.key(&s["key:".len()..], false);
            }
            s if s.starts_with("upscaler:") => self.field_index("fSrFam", s["upscaler:".len()..].parse().unwrap_or(0)),
            s if s.starts_with("fg:") => self.field_index("fFgMethod", s["fg:".len()..].parse().unwrap_or(0)),
            s if s.starts_with("times:") => self.field_str("fMult", &s["times:".len()..]),
            // settings:<section>
            s if s.starts_with("settings:") => {
                self.close_player();
                if let Some(ui) = self.ui() {
                    ui.set_settings_jump(ss(&s["settings:".len()..]));
                }
                self.navigate(Page::Settings);
            }
            "pause" => self.toggle_pause(),
            s if s.starts_with("panel:") => {
                self.drawer_tab = match &s["panel:".len()..] { "motion" => "motion", "audio" => "audio", "episodes" => "episodes", _ => "picture" };
                self.render_drawer();
                self.set_drawer(true);
            }
            s => {
                if let Some(t) = s.strip_prefix("seek:").and_then(|v| v.parse::<f64>().ok())
                    && let (Some(e), Some(st)) = (&self.engine, &self.stats)
                {
                    let to = if t < 0.0 { st.duration_s + t } else { t };
                    let _ = e.seek(to.max(0.0));
                }
            }
        }
    }

    fn test_player_log(&self) {
        let file = self.file.clone().unwrap_or_default();
        let at = self.stats.as_ref().map(|s| format!("{:.0} of {:.0} s", s.position_s, s.duration_s)).unwrap_or_default();
        let mut line = format!("test player log: {:?} at {at}", Path::new(&file).file_name().unwrap_or_default());
        if let Some(s) = &self.stats {
            line += &format!(
                "; {:?}, {} {}x{} {}, {:.1} FPS shown (source {:.2}), {} frames, {} made, late {:.1} ms, {} skipped, sr {} fg {} hdr {} {}X, sound {} track {}, subtitles {:?}, screen {} Hz vrr {} sync {}, status {:?}, warning {:?}",
                s.transport, s.source_video_codec, s.source_size.0, s.source_size.1, s.source_hdr_label, s.submission_fps.unwrap_or(s.fps), s.nominal_source_fps, s.frames, s.generated, s.late_p95_ms, s.preview_skipped,
                s.sr_active, s.fg_active, s.video_hdr_active, s.preview_fg_multiplier, s.audio_available, s.selected_audio_track, self.tracks.sub_sel.map(|i| (i, self.tracks.subs.len())), s.display_refresh_hz.round(), s.display_vrr, s.vrr_sync, s.status, s.backend_warning
            );
        }
        if let (Some(r), Some(te)) = (self.torrents.streaming(&file), &self.torrents.engine) {
            if let Some(t) = te.status(r.id) {
                line += &format!("; torrent has {} of {} bytes, {} peer(s), stream cache {}", t.done, t.total, t.peers, t.stream);
            }
            let parts: Vec<String> = te.fetched(r.id, r.index).unwrap_or_default().iter().map(|(a, b)| format!("{a:.3}-{b:.3}")).collect();
            line += &format!("; on this PC: {}", parts.join(" "));
            let readers: Vec<String> = te.readers(r.id).unwrap_or_default().iter().map(|(f, at)| format!("file {f} at {}", torrents::size(*at))).collect();
            line += &format!("; reading: {}", readers.join(", "));
            if let Some((next, _)) = self.stream.as_ref().filter(|s| s.id == r.id).and_then(|s| s.after(&file)) {
                let parts: Vec<String> = te.fetched(r.id, *next).unwrap_or_default().iter().map(|(a, b)| format!("{a:.3}-{b:.3}")).collect();
                line += &format!("; next (file {next}) on this PC: {}", parts.join(" "));
            }
        }
        let s = self.stream.as_ref().map(|s| format!("id {} of {} videos, next fetched {}", s.id.0, s.files.len(), s.next_fetched));
        line += &format!("; stream: {}; torrents running: {}", s.unwrap_or_else(|| "none".into()), self.torrents.statuses.len());
        tlog(&line);
    }

    fn dl_pause(&mut self, id: i32, pause: bool) {
        if let Some(hash) = self.there.hash(id).cloned() {
            return self.there_do(hash, if pause { "pause" } else { "resume" }, 0, None);
        }
        let Some(engine) = self.torrents.engine.clone() else { return };
        std::thread::spawn(move || {
            let id = torrent::Id(id as usize);
            let r = if pause { engine.pause(id) } else { engine.resume(id) };
            let msg = r.err().map(|e| format!("{e:#}"));
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    if let Some(m) = msg {
                        a.toast(&m);
                    }
                    a.torrent_poll();
                })
            });
        });
    }

    /// Adds one more file of a torrent to the download.
    fn dl_want(&mut self, id: i32, index: i32) {
        if let Some(hash) = self.there.hash(id).cloned() {
            return self.there_do(hash, "want", index, None);
        }
        let Some(engine) = self.torrents.engine.clone() else { return };
        let id = torrent::Id(id as usize);
        let Some(st) = self.torrents.statuses.iter().find(|t| t.id == id) else { return };
        let mut files: Vec<usize> = st.files.iter().filter(|f| f.wanted).map(|f| f.index).collect();
        files.push(index as usize);
        std::thread::spawn(move || {
            let msg = engine.set_files(id, &files).err().map(|e| format!("{e:#}"));
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    if let Some(m) = msg {
                        a.toast(&m);
                    }
                    a.torrent_poll();
                })
            });
        });
    }

    /// Removes a torrent. Without `delete` its finished files stay (they're in
    /// the library) and the unfinished ones are deleted: they can't be played.
    fn dl_remove(&mut self, id: i32, delete: bool) {
        if let Some(hash) = self.there.hash(id).cloned() {
            return self.there_remove(hash, delete);
        }
        let Some(engine) = self.torrents.engine.clone() else { return };
        let id = torrent::Id(id as usize);
        let Some(st) = self.torrents.statuses.iter().find(|t| t.id == id).cloned() else { return };
        // The playing episode goes with it, unless it's finished and kept.
        if let Some(f) = self.file.clone() {
            if self.torrents.file(&f).is_some_and(|r| r.id == id && (delete || !r.complete)) {
                self.close_player();
            }
        }
        std::thread::spawn(move || {
            // As it is now: the list is up to a second old. While its files are
            // being checked nobody may know what's whole: they all stay then.
            let st = engine.status(id).unwrap_or(st);
            let part = st.unfinished();
            let r = engine.remove(id, delete);
            if r.is_ok() && !delete {
                for f in st.files.iter().filter(|f| f.len == 0 || part.contains(&f.index)) {
                    let path = st.folder.join(&f.path);
                    if f.wanted || torrents::made_by_a_torrent(&path) {
                        let _ = std::fs::remove_file(path);
                    }
                }
                // The torrent's folder, if that left it empty (remove_dir only
                // removes an empty folder).
                let _ = std::fs::remove_dir(&st.folder);
            }
            let msg = match r {
                Ok(()) => format!("Removed {}", st.name),
                Err(e) => format!("Couldn’t remove it: {e:#}"),
            };
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    a.toast(&msg);
                    a.torrents.open.remove(&id.0);
                    a.torrent_poll();
                    a.refresh_library();
                })
            });
        });
    }

    /// The network dropdown: torrents restart on the new choice.
    fn dl_net(&mut self, index: i32) {
        let Some(value) = self.torrents.net_values.get(index as usize).cloned() else { return };
        if value.is_empty() || value.eq_ignore_ascii_case(&self.store.torrents.interface) {
            return;
        }
        self.store.torrents.interface = value;
        self.store.save();
        if matches!(self.torrents.net, Net::Off) {
            self.render_downloads();
        } else {
            self.torrent_stop(Net::Off);
            self.torrent_start();
        }
    }

    /// New torrents download there; ones already added stay where they are.
    fn dl_set_folder(&mut self, folder: PathBuf) {
        self.store.torrents.folder = folder.to_string_lossy().into_owned();
        self.store.save();
        if matches!(self.torrents.net, Net::Running(_)) {
            self.torrent_stop(Net::Off);
            self.torrent_start();
        }
        self.render_downloads();
    }

    fn dl_set_limit(&mut self, upload: bool, index: i32) {
        let Some((kib, _)) = torrents::LIMITS.get(index as usize).copied() else { return };
        if upload {
            self.store.torrents.upload_limit_kib = kib;
        } else {
            self.store.torrents.download_limit_kib = kib;
        }
        self.store.save();
        let p = &self.store.torrents;
        if let Some(e) = &self.torrents.engine {
            e.set_limits((p.upload_limit_kib > 0).then_some(p.upload_limit_kib), (p.download_limit_kib > 0).then_some(p.download_limit_kib));
        }
        self.render_downloads();
    }

    fn dl_set_seed(&mut self, on: bool) {
        self.store.torrents.seed = on;
        self.store.save();
        if let Some(e) = &self.torrents.engine {
            e.set_seeding(on);
        }
        self.render_downloads();
    }

    fn dl_open_folder(&mut self) {
        let dir = torrents::download_dir(&self.store.torrents);
        let _ = std::fs::create_dir_all(&dir);
        crate::display::open_url(&dir.to_string_lossy());
    }

    /// Opens an episode a torrent is still downloading: waits for its start
    /// and end (the player reads both when it opens a file), then plays the
    /// engine's local stream.
    fn open_torrent(&mut self, file: &str, f: torrents::FileRef, te: Arc<torrent::Engine>) {
        if let Some(ui) = self.ui() {
            ui.set_video_hint(ss("Getting the start of the episode from the torrent…"));
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.torrent_prepare = Some(cancel.clone());
        let path = file.to_string();
        // Stream mode: the cache moves on to this file (the next episode), and
        // the subtitle files that go with it come whole before it opens.
        let (switch, subs) = match self.stream.as_mut().filter(|s| s.id == f.id) {
            Some(s) => {
                s.next_fetched = false;
                (!f.wanted, s.subs.get(&f.index).cloned().unwrap_or_default())
            }
            None => (false, Vec::new()),
        };
        std::thread::spawn(move || {
            let r = (|| {
                if switch {
                    te.stream_switch(f.id, f.index)?;
                }
                te.prepare(f.id, f.index, Duration::from_secs(300), &cancel)?;
                for &sub in &subs {
                    let _ = te.prepare(f.id, sub, Duration::from_secs(30), &cancel);
                }
                te.stream_url(f.id, f.index)
            })()
            .map_err(|e| format!("{e:#}"));
            let _ = slint::invoke_from_event_loop(move || {
                with_app(move |a| {
                    if a.file.as_deref() != Some(path.as_str()) || cancel.load(Ordering::Relaxed) {
                        return;
                    }
                    a.torrent_prepare = None;
                    match r {
                        Ok(url) => {
                            a.load_chapters(&path, &url);
                            a.open_source(&path, &url);
                        }
                        Err(e) => {
                            a.file = None;
                            a.place_video();
                            if let Some(ui) = a.ui() {
                                ui.set_video_hint(ss(""));
                            }
                            a.toast(&format!("Couldn’t stream this episode: {e}"));
                        }
                    }
                })
            });
        });
    }
}

#[cfg(test)]
mod gsync_tests {
    use super::{gsync_heard, gsync_words};
    use crate::gsync::{Says, Screen};

    fn screen(name: &str, here: bool, says: Says) -> Screen {
        Screen { name: name.into(), here, says: Some(says) }
    }

    const FINE: Says = Says { active: false, possible: true, asked: false, mode: false, offers: Some((true, true)) };

    /// The driver said "on" while the screen kept refreshing 160 times a second
    /// (met in December 2026): what the screen does is what's told.
    #[test]
    fn what_the_screen_does_counts_more_than_the_driver() {
        let says = |word: &'static str, tone: i32| (format!("driver: {word}"), word, tone);
        assert_eq!(gsync_heard(says("on", 1), None, " · 160 Hz"), says("on", 1));
        assert_eq!(gsync_heard(says("on", 1), Some(true), " · 160 Hz"), ("G-SYNC active: the screen follows the video · 160 Hz".into(), "active", 1));
        let not = gsync_heard(says("on", 1), Some(false), " · 160 Hz");
        assert_eq!((not.1, not.2), ("screen doesn’t follow", 0));
        assert_eq!(gsync_heard(says("active", 1), Some(false), "").1, "screen doesn’t follow");
        // Why it can't, and what to do about it, is worth more than that it doesn't.
        assert_eq!(gsync_heard(says("off in NVIDIA driver", 3), Some(false), ""), says("off in NVIDIA driver", 3));
    }

    #[test]
    fn when_all_is_well() {
        let s = [screen("Main Monitor", true, FINE)];
        assert_eq!(gsync_words(true, true, true, true, " · 238 Hz", &s), ("G-SYNC active · 238 Hz".into(), "active", 1));
        assert_eq!(gsync_words(true, false, false, false, "", &s).1, "waiting for driver");
        assert_eq!(gsync_words(true, false, true, true, "", &s).1, "waiting for driver");
        assert_eq!(gsync_words(true, false, true, true, "", &[screen("A", true, Says { mode: true, ..FINE })]), ("G-SYNC is on for this screen".into(), "on", 1));
        assert_eq!((gsync_words(false, false, false, true, "", &s).1, gsync_words(false, true, false, true, "", &s).1), ("available", "on in driver"));
        // The driver may say it runs before the engine does.
        assert_eq!(gsync_words(true, false, false, true, "", &[screen("A", true, Says { active: true, ..FINE })]).1, "active");
    }

    #[test]
    fn when_it_is_not_allowed_in_a_window() {
        let (text, word, tone) = gsync_words(true, false, true, false, " · 240 Hz", &[screen("Main Monitor", true, FINE)]);
        assert!(text.contains("in full screen only") && text.contains("allow it below") && text.ends_with(" · 240 Hz"), "{text}");
        assert_eq!((word, tone), ("not allowed in a window", 3));
    }

    /// As met in November 2026: G-SYNC was on in the driver for another screen.
    #[test]
    fn when_another_screen_has_it() {
        let off = Says { possible: false, ..FINE };
        let s = [screen("Main Monitor", true, off), screen("Side Monitor", false, FINE), screen("Third Monitor", false, off)];
        let (text, word, tone) = gsync_words(true, false, true, true, "", &s);
        assert!(text.starts_with("Main Monitor supports G-SYNC, but the NVIDIA driver has it switched off for this screen. It’s on for Side Monitor instead."), "{text}");
        assert!(text.contains("select Main Monitor, tick"), "{text}");
        assert_eq!((word, tone), ("off in NVIDIA driver", 3));
        assert_eq!(gsync_words(false, false, false, true, "", &s).1, "not available");
    }

    #[test]
    fn when_the_screen_does_not_offer_it() {
        let says = |offers, possible| [screen("Main Monitor", true, Says { offers: Some(offers), possible, ..FINE })];
        let (text, word, _) = gsync_words(true, false, true, true, " · 238 Hz", &says((false, false), true));
        assert!(text.starts_with("Main Monitor isn’t offering variable refresh right now") && text.contains("Adaptive-Sync / FreeSync") && text.ends_with(" · 238 Hz"), "{text}");
        assert_eq!(word, "screen offers no VRR");
        assert_eq!(gsync_words(true, false, true, true, "", &says((true, false), true)).1, "not in this screen mode");
        assert_eq!(gsync_words(true, false, false, true, "", &says((false, false), false)), ("No G-SYNC / VRR on this screen".into(), "not supported", 2));
    }

    #[test]
    fn without_nvidias_driver() {
        let s = [Screen { name: "A".into(), here: true, says: None }];
        assert_eq!([gsync_words(true, false, true, true, "", &s).1, gsync_words(true, false, false, true, "", &[]).1, gsync_words(false, false, false, true, "", &s).1], ["requested", "requested", "off"]);
    }
}

#[cfg(test)]
mod home_tests {
    use super::ago;

    #[test]
    fn how_long_ago_in_words() {
        let now = 1_765_000_000;
        assert_eq!(ago(now, now), "just now");
        assert_eq!(ago(now, now - 59 * 60), "just now");
        assert_eq!(ago(now, now - 3_600), "1 hour ago");
        assert_eq!(ago(now, now - 5 * 3_600), "5 hours ago");
        assert_eq!(ago(now, now - 86_400), "1 day ago");
        assert_eq!(ago(now, now - 3 * 86_400), "3 days ago");
        assert_eq!(ago(now, now - 15 * 86_400), "2 weeks ago");
        assert_eq!(ago(now, now - 90 * 86_400), "3 months ago");
        // A file dated after now (the clock was changed): just now.
        assert_eq!(ago(now, now + 500), "just now");
    }
}

#[cfg(test)]
mod bar_tests {
    use super::*;
    use player::{Tone, Transport};

    #[test]
    fn left_out_pictures() {
        let (t, s) = (Instant::now(), Duration::from_secs(1));
        let mut k = Skips::default();
        // A start or a jump leaves some out; that's no stutter.
        k.count(9, false, t);
        k.count(9, true, t);
        assert_eq!(k.now(), 0);
        k.count(11, true, t);
        k.count(12, true, t + s);
        assert_eq!(k.now(), 3);
        k.count(13, true, t + 20 * s);
        assert_eq!(k.new, 1);
        // Another film: its count begins at nothing.
        k.count(0, true, t + 21 * s);
        k.count(2, true, t + 40 * s);
        assert_eq!(k.new, 2);
    }

    #[test]
    fn the_details_of_the_bar() {
        let kv = |k: &str, v: &str, tone, extra: &str, extra_tone| KV { k: ss(k), v: ss(v), tone, extra: ss(extra), extra_tone };
        let signal = [kv("Video file", "1920×1080 · 23.98 FPS", 0, " · HEVC", 0), kv("Bitrate", "2.7 Mb/s", 0, "", 0), kv("Content rate", "24 FPS", 0, "", 0), kv("Colour", "SDR", 0, "", 0), kv("Screen", "1920×1080 · 240 Hz", 0, " · SDR", 0), kv("G-SYNC", "active", 1, "", 0), kv("Audio", "2 tracks", 0, " device error", 3)];
        let mut effects = vec![kv("Super resolution", "on", 1, "", 0), kv("Frame generation", "VFG 3X", 1, "", 0), kv("RTX Video HDR", "off", 2, "", 0), kv("Frames real / generated", "2,410 / 4,820", 0, "", 0), kv("Late (p95)", "0.4 ms", 0, "", 0), kv("CPU", "9 %", 0, "", 0), kv("GPU", "41 %", 0, "", 0)];
        let all = details_of(&signal, &effects, "71.6", ["", ""]);
        let said: Vec<String> = all.iter().map(|d| format!("{} {}", d.name, d.value)).collect();
        assert_eq!(said, ["Video 1920×1080 · 23.98 FPS · HEVC", "Bitrate 2.7 Mb/s", "Content 24 FPS", "Colour SDR", "Audio 2 tracks device error", "Upscaling on", "Frame gen VFG 3X", "HDR off", "Real / made 2,410 / 4,820", "1% low 71.6", "Screen 1920×1080 · 240 Hz · SDR", "G-SYNC active"]);
        assert_eq!((all[4].tone, all[5].tone, all[7].tone), (Tone::Warn, Tone::Good, Tone::Off));
        // What went wrong is first and isn't endless; what was left out, last.
        effects[4].extra = ss(" · 3 skipped");
        let all = details_of(&signal, &effects, "–", ["", &"é".repeat(200)]);
        assert_eq!((all.len(), all[0].value.chars().count(), all[0].tone, all[0].rank), (14, 71, Tone::Warn, 0));
        assert_eq!((all[13].value.as_str(), all[13].tone), ("3 skipped", Tone::Warn));
    }

    #[test]
    fn what_the_bar_says() {
        let mut s = player::Engine::new().unwrap().snapshot().unwrap();
        let pc = crate::sensors::Pc { load: Some(9.2), clock: Some(4.449), draw: Some(48.4), card_load: Some(41.0), card_heat: Some(56.0), ..Default::default() };
        let past: VecDeque<f64> = (0..100).map(|i| if i == 99 { 90.0 } else { 120.0 }).collect();
        (s.transport, s.submission_fps, s.late_p95_ms, s.waiting) = (Transport::Playing, Some(119.96), 0.42, false);
        let b = bar_of(Some(&s), &past, &pc, 0, 1.5);
        assert_eq!((b.fps.as_str(), b.word.as_str(), b.more.as_str(), b.tone, b.scale), ("120.0", "On time", "within 0.4 ms", Tone::Good, 1.5));
        assert_eq!((b.line.len(), b.line[0], b.line[59]), (60, 1.0, 0.5));
        let m: Vec<_> = b.meters.iter().map(|m| (m.name.as_str(), m.load, m.more.as_str())).collect();
        assert_eq!(m, [("GPU", Some(0.41), "56°C"), ("CPU", Some(0.092), "4.45 GHz · 48 W")]);
        let b = bar_of(Some(&s), &past, &pc, 3, 1.0);
        assert_eq!((b.word.as_str(), b.tone), ("3 skipped", Tone::Warn));
        // Standing still it has no FPS, and nothing is late.
        s.transport = Transport::Paused;
        let b = bar_of(Some(&s), &past, &pc, 3, 1.0);
        assert_eq!((b.fps.as_str(), b.word.as_str(), b.tone), ("–", "Paused", Tone::Plain));
        let b = bar_of(None, &VecDeque::new(), &Default::default(), 0, 1.0);
        assert_eq!((b.word.as_str(), b.line.len(), b.meters[0].load, b.meters[1].more.as_str()), ("Opening", 0, None, ""));
        assert_eq!([400.0, 800.0, 1080.0, 1440.0, 4000.0].map(|h| (bar_scale(h) * 100.0).round()), [100.0, 100.0, 135.0, 180.0, 250.0]);
    }
}
