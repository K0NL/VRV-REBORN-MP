//! Films and TV for Discover, from TMDB (The Movie Database,
//! api.themoviedb.org): its lists, searches, a title's page and a season's
//! episodes, read in Rust. Plain data, no UI: app.rs draws it.
//!
//! TMDB needs a key. VRV's installer carries one (VRV_TMDB_KEY when it was
//! packaged, read from a file outside the repository: see xtask package), and
//! Settings > Show info takes your own, which goes first. Both kinds TMDB
//! gives out work: the API Read Access Token (sent as a Bearer header) and
//! the shorter API key (sent as api_key).
//!
//! TMDB's terms for its free API: no commercial use, the TMDB logo and its
//! notice in the app's credits (Settings > About), and nothing kept for
//! longer than six months. Discover keeps TMDB's answers and images in
//! memory only, while VRV runs; your Films and TV folders' info is saved on
//! disk and read again well before six months (tmdb_meta.rs).

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

const API: &str = "https://api.themoviedb.org/3";
const IMAGES: &str = "https://image.tmdb.org/t/p";
const USER_AGENT: &str = "VRV-REBORN-MP (personal media player)";
const ROWS_FRESH: Duration = Duration::from_secs(15 * 60);
/// Pages in a row a name search filtered by genre reads with none of their
/// titles kept (TMDB's name search can't filter by genre, so VRV does), before
/// it waits for Load more.
const EMPTY_PAGES: u32 = 4;

/// The error for an answer that says TMDB doesn't take the key.
pub const KEY_REFUSED: &str = "TMDB didn't take the key. Add your own in Settings > Show info.";
/// The error for an address TMDB has nothing at (HTTP 404).
pub const NOT_THERE: &str = "TMDB doesn't have this.";

/// Image sizes TMDB serves: posters on cards and pages, the page's backdrop,
/// episode stills.
pub const POSTER: &str = "w342";
pub const BACKDROP: &str = "w1280";
pub const STILL: &str = "w300";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[default]
    Movie,
    Tv,
}

impl Kind {
    /// TMDB's word for it, in its addresses.
    pub fn path(self) -> &'static str {
        match self {
            Kind::Movie => "movie",
            Kind::Tv => "tv",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Movie => "Film",
            Kind::Tv => "TV",
        }
    }

    /// "films", "shows".
    pub fn plural(self) -> &'static str {
        match self {
            Kind::Movie => "films",
            Kind::Tv => "shows",
        }
    }

    pub fn parse(s: &str) -> Option<Kind> {
        match s {
            "movie" => Some(Kind::Movie),
            "tv" => Some(Kind::Tv),
            _ => None,
        }
    }
}

/// A film or a show on TMDB. As a card's key: "movie:550", "tv:1399" (an
/// AniList show's key is its number alone).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Id {
    pub kind: Kind,
    pub id: i64,
}

impl Id {
    pub fn key(self) -> String {
        format!("{}:{}", self.kind.path(), self.id)
    }

    pub fn parse(key: &str) -> Option<Id> {
        let (k, n) = key.split_once(':')?;
        let id = n.parse::<i64>().ok().filter(|i| *i > 0)?;
        Some(Id { kind: Kind::parse(k)?, id })
    }
}

// ---------------------------------------------------------------- the key

/// How a key goes with each request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Auth {
    /// TMDB's API Read Access Token: "Authorization: Bearer …".
    Bearer(String),
    /// The API key (32 hexadecimal digits): "?api_key=…".
    Query(String),
}

/// A key as pasted, without the spaces and quotes around it.
pub fn clean_key(key: &str) -> &str {
    key.trim().trim_matches(|c| c == '"' || c == '\'').trim()
}

impl Auth {
    /// A key as pasted (spaces and quotes around it dropped); None for text
    /// that is neither kind.
    pub fn from_key(key: &str) -> Option<Auth> {
        let k = clean_key(key);
        if k.len() == 32 && k.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(Auth::Query(k.to_string()));
        }
        // A token is three parts of letters, digits, "-" and "_", joined by dots.
        let part = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        let parts: Vec<&str> = k.split('.').collect();
        (parts.len() == 3 && parts.iter().all(|p| part(p))).then(|| Auth::Bearer(k.to_string()))
    }

    fn secret(&self) -> &str {
        match self {
            Auth::Bearer(k) | Auth::Query(k) => k,
        }
    }
}

/// The key VRV's installer carries (VRV_TMDB_KEY when it was built).
pub fn built_in() -> Option<Auth> {
    Auth::from_key(&unmask(option_env!("VRV_TMDB_KEY")?)?)
}

/// VRV_TMDB_KEY as xtask package hands it over: "x1:" and hex, the key's
/// bytes mixed with this mask so the exe doesn't hold it as plain text (not
/// a secret: anyone who looks can still find it). Anything else is a plain key.
const MASK: &[u8] = b"VRV REBORN MP / TMDB";

fn unmask(v: &str) -> Option<String> {
    let Some(hex) = v.strip_prefix("x1:") else { return Some(v.to_string()) };
    if hex.len() % 2 != 0 {
        return None;
    }
    let bytes: Option<Vec<u8>> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok()).collect();
    String::from_utf8(bytes?.iter().zip(MASK.iter().cycle()).map(|(b, m)| b ^ m).collect()).ok()
}

/// The key to use: your own (Settings), else the one VRV carries.
pub fn key_for(own: &str) -> Option<Auth> {
    Auth::from_key(own).or_else(built_in)
}

/// Text that may hold the address a request went to, without the key in it.
fn redact(text: &str, auth: &Auth) -> String {
    let k = auth.secret();
    if k.is_empty() { text.to_string() } else { text.replace(k, "…") }
}

/// An image's address at a TMDB size ("w342"); "" when TMDB has none.
pub fn image(path: &str, size: &str) -> String {
    if path.len() > 1 && path.starts_with('/') && !path.contains("..") { format!("{IMAGES}/{size}{path}") } else { String::new() }
}

// ---------------------------------------------------------------- dates

/// "2026-12-15" -> days since 1970-01-01 (days-from-civil, Howard Hinnant).
pub(crate) fn days(date: &str) -> Option<i64> {
    let mut it = date.get(..10)?.split('-');
    let (y, m, d): (i64, i64, i64) = (it.next()?.parse().ok()?, it.next()?.parse().ok()?, it.next()?.parse().ok()?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

/// "today", "tomorrow", "in 3 days"; None for a day already gone or no date.
fn when(today: &str, date: &str) -> Option<String> {
    match days(date)? - days(today)? {
        n if n < 0 => None,
        0 => Some("today".into()),
        1 => Some("tomorrow".into()),
        n => Some(format!("in {n} days")),
    }
}

/// Today where you are, "2026-12-15". TMDB's dates are plain calendar days:
/// a film out tomorrow stays Upcoming until your midnight, not UTC's (six
/// hours earlier in UTC-6), and an episode isn't out before its day here.
pub fn today() -> String {
    let mut t = windows_sys::Win32::Foundation::SYSTEMTIME::default();
    // SAFETY: GetLocalTime only writes the struct it's handed.
    unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t) };
    if t.wYear == 0 {
        return crate::meta::ymd(crate::library::now() as i64);
    }
    format!("{:04}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay)
}

// ---------------------------------------------------------------- titles

/// A season as a show's page lists it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Season {
    /// 0: Specials.
    pub number: u32,
    pub episodes: u32,
    pub date: String,
}

impl Season {
    fn from_json(v: &Value) -> Option<Season> {
        Some(Season {
            number: u32::try_from(v.get("season_number")?.as_u64()?).ok()?,
            episodes: v.get("episode_count").and_then(Value::as_u64).unwrap_or(0) as u32,
            date: text(v, "air_date"),
        })
    }

    /// "Season 2 (2010)", "Specials".
    pub fn label(&self) -> String {
        let name = if self.number == 0 { "Specials".to_string() } else { format!("Season {}", self.number) };
        match self.date.get(..4) {
            Some(y) if self.number > 0 => format!("{name} ({y})"),
            _ => name,
        }
    }
}

/// An episode TMDB names as the last or next to air.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Air {
    pub season: u32,
    pub episode: u32,
    pub date: String,
}

impl Air {
    fn from_json(v: &Value) -> Option<Air> {
        v.as_object()?;
        Some(Air {
            season: u32::try_from(v.get("season_number")?.as_u64()?).ok()?,
            episode: u32::try_from(v.get("episode_number")?.as_u64()?).ok()?,
            date: text(v, "air_date"),
        })
    }
}

/// One episode of a season.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Episode {
    pub number: u32,
    pub name: String,
    pub date: String,
    /// TMDB's picture of it (an image path).
    pub still: String,
    /// Its length in minutes, when TMDB has it.
    pub runtime: Option<u32>,
    /// What happens in it (your library's episode details).
    pub overview: String,
}

/// A season's episodes, from TMDB's answer for it.
pub fn episodes_from(v: &Value) -> Vec<Episode> {
    list(v, "episodes")
        .iter()
        .filter_map(|e| {
            Some(Episode {
                number: u32::try_from(e.get("episode_number")?.as_u64()?).ok()?,
                name: text(e, "name"),
                date: text(e, "air_date"),
                still: text(e, "still_path"),
                runtime: minutes(e.get("runtime")),
                overview: text(e, "overview"),
            })
        })
        .collect()
}

/// A season's usual episode length: the middle one of the lengths TMDB has,
/// so a long finale or a short special doesn't move it.
pub fn typical_minutes(episodes: &[&Episode]) -> Option<u32> {
    let mut m: Vec<u32> = episodes.iter().filter_map(|e| e.runtime).collect();
    m.sort_unstable();
    m.get(m.len().checked_sub(1)? / 2).copied()
}

/// Minutes as TMDB gives them; None for none, 0 or nonsense.
fn minutes(x: Option<&Value>) -> Option<u32> {
    x.and_then(Value::as_u64).filter(|m| (1..10_000).contains(m)).map(|m| m as u32)
}

/// The episodes out by `today`. One without a date counts when its season
/// is out (some older shows have no dates for their episodes).
pub fn out<'a>(episodes: &'a [Episode], season_out: bool, today: &str) -> Vec<&'a Episode> {
    episodes.iter().filter(|e| if e.date.is_empty() { season_out } else { e.date.as_str() <= today }).collect()
}

fn text(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or("").trim().to_string()
}

fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}

fn names(v: &Value, key: &str) -> Vec<String> {
    list(v, key).iter().map(|x| text(x, "name")).filter(|n| !n.is_empty()).collect()
}

/// "tt0903747": IMDb's id for a title.
pub fn is_imdb(s: &str) -> bool {
    s.len() >= 4 && s.starts_with("tt") && s[2..].bytes().all(|b| b.is_ascii_digit())
}

/// "S01E05".
pub fn sxe(season: u32, episode: u32) -> String {
    format!("S{season:02}E{episode:02}")
}

/// A film or a show: what a list says about it, and once its page was read
/// (`full`), the rest.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Title {
    pub id: Id,
    pub name: String,
    pub original: String,
    /// When a film came out, or a show started ("2008-01-20").
    pub date: String,
    pub overview: String,
    pub poster: String,
    pub backdrop: String,
    pub genre_ids: Vec<i64>,
    /// TMDB's user score, 0 to 10.
    pub score: Option<f64>,
    pub full: bool,
    pub genres: Vec<String>,
    pub imdb: String,
    /// A film's length, or a show's episodes', in minutes.
    pub runtime: Option<u32>,
    /// TMDB's status ("Released", "Returning Series", "Ended", …).
    pub status: String,
    pub seasons: Vec<Season>,
    pub next: Option<Air>,
    pub last: Option<Air>,
    pub episodes: Option<u32>,
    /// A show's last air date.
    pub end_date: String,
    /// A show's networks, or a film's companies (two at most).
    pub makers: Vec<String>,
    /// Where a show is from ("GB"), and how many scored it.
    pub countries: Vec<String>,
    pub votes: u64,
}

impl Title {
    /// One item of a list or a search; None for an adult title, or one of
    /// another kind in a mixed list.
    pub fn from_json(kind: Kind, v: &Value) -> Option<Title> {
        let id = v.get("id")?.as_i64().filter(|i| *i > 0)?;
        if v.get("media_type").and_then(Value::as_str).is_some_and(|m| m != kind.path()) || v.get("adult").and_then(Value::as_bool) == Some(true) {
            return None;
        }
        let (name, original, date) = match kind {
            Kind::Movie => (text(v, "title"), text(v, "original_title"), text(v, "release_date")),
            Kind::Tv => (text(v, "name"), text(v, "original_name"), text(v, "first_air_date")),
        };
        if name.is_empty() && original.is_empty() {
            return None;
        }
        Some(Title {
            id: Id { kind, id },
            name: if name.is_empty() { original.clone() } else { name },
            original,
            date,
            overview: text(v, "overview"),
            poster: text(v, "poster_path"),
            backdrop: text(v, "backdrop_path"),
            genre_ids: list(v, "genre_ids").iter().filter_map(Value::as_i64).collect(),
            votes: v.get("vote_count").and_then(Value::as_u64).unwrap_or(0),
            countries: list(v, "origin_country").iter().filter_map(|c| c.as_str().map(str::to_string)).collect(),
            score: v.get("vote_average").and_then(Value::as_f64).filter(|s| *s > 0.0 && v.get("vote_count").and_then(Value::as_u64) != Some(0)),
            ..Default::default()
        })
    }

    /// A title's own page (for a show, asked with its external ids).
    pub fn from_details(kind: Kind, v: &Value) -> Option<Title> {
        let mut t = Title::from_json(kind, v)?;
        t.full = true;
        t.genres = names(v, "genres");
        t.genre_ids = list(v, "genres").iter().filter_map(|g| g.get("id").and_then(Value::as_i64)).collect();
        let s = |p: &str| v.pointer(p).and_then(Value::as_str).unwrap_or("").trim().to_string();
        t.imdb = match kind {
            Kind::Movie => s("/imdb_id"),
            Kind::Tv => s("/external_ids/imdb_id"),
        };
        if !is_imdb(&t.imdb) {
            t.imdb.clear();
        }
        t.status = s("/status");
        match kind {
            Kind::Movie => {
                t.runtime = minutes(v.get("runtime"));
                t.makers = names(v, "production_companies");
            }
            Kind::Tv => {
                // TMDB's usual episode length, which it mostly leaves empty
                // now. Not the last episode's: that's often a long finale
                // (Breaking Bad's 56 min, Game of Thrones' 80). The page
                // takes the season's usual length instead (typical_minutes).
                t.runtime = minutes(list(v, "episode_run_time").first());
                t.makers = names(v, "networks");
                t.seasons = list(v, "seasons").iter().filter_map(Season::from_json).collect();
                t.next = v.get("next_episode_to_air").and_then(Air::from_json);
                t.last = v.get("last_episode_to_air").and_then(Air::from_json);
                t.episodes = v.get("number_of_episodes").and_then(Value::as_u64).filter(|n| *n > 0).map(|n| n as u32);
                t.end_date = s("/last_air_date");
            }
        }
        t.makers.truncate(2);
        Some(t)
    }

    /// A newer copy: a list's copy doesn't replace what a page said.
    pub fn merge(&mut self, new: Title) {
        if new.full || !self.full {
            *self = new;
            return;
        }
        if new.score.is_some() {
            self.score = new.score;
        }
        if !new.poster.is_empty() {
            self.poster = new.poster;
        }
        if !new.backdrop.is_empty() {
            self.backdrop = new.backdrop;
        }
    }

    pub fn year(&self) -> Option<i32> {
        self.date.get(..4)?.parse().ok()
    }

    /// "74%", as AniList's scores show.
    fn score_text(&self) -> Option<String> {
        self.score.map(|s| format!("{}%", (s * 10.0).round() as i64))
    }

    /// Not out by `today` (its date is later, or it has none yet).
    pub fn upcoming(&self, today: &str) -> bool {
        match self.id.kind {
            Kind::Movie => self.date.is_empty() || self.date.as_str() > today,
            Kind::Tv => self.last.is_none() && (self.date.is_empty() || self.date.as_str() > today),
        }
    }

    /// Under a card: "Film · 2024 · 74%".
    pub fn card_sub(&self, today: &str) -> String {
        let mut p = vec![self.id.kind.label().to_string()];
        if self.upcoming(today) {
            p.push("Upcoming".into());
        } else if let Some(y) = self.year() {
            p.push(y.to_string());
        }
        p.extend(self.score_text());
        p.join(" · ")
    }

    fn status_label(&self) -> String {
        match self.status.as_str() {
            "Released" => String::new(),
            "Returning Series" => "Returning".into(),
            "Canceled" => "Cancelled".into(),
            "In Production" => "In production".into(),
            "Post Production" => "Post-production".into(),
            "Rumored" => "Rumoured".into(),
            other => other.to_string(),
        }
    }

    /// The page's line: "Film · 2024 · 2 h 46 min · 82% · Legendary
    /// Pictures", "TV · Ended · 2008–2013 · 5 seasons · 62 episodes · 47 min
    /// · 89% · AMC".
    pub fn facts(&self) -> String {
        let mut p = vec![self.id.kind.label().to_string(), self.status_label()];
        match self.id.kind {
            Kind::Movie => {
                p.extend(self.year().map(|y| y.to_string()));
                p.extend(self.runtime.map(|m| match (m / 60, m % 60) {
                    (0, m) => format!("{m} min"),
                    (h, 0) => format!("{h} h"),
                    (h, m) => format!("{h} h {m} min"),
                }));
            }
            Kind::Tv => {
                let end: Option<i32> = self.end_date.get(..4).and_then(|y| y.parse().ok());
                match (self.year(), end, self.status.as_str()) {
                    (Some(a), Some(b), "Ended" | "Canceled") if b > a => p.push(format!("{a}–{b}")),
                    (Some(a), _, "Returning Series") => p.push(format!("since {a}")),
                    (Some(a), _, _) => p.push(a.to_string()),
                    _ => {}
                }
                let seasons = self.seasons.iter().filter(|s| s.number > 0 && s.episodes > 0).count();
                if seasons > 0 {
                    p.push(format!("{seasons} season{}", if seasons == 1 { "" } else { "s" }));
                }
                p.extend(self.episodes.map(|e| format!("{e} episode{}", if e == 1 { "" } else { "s" })));
                p.extend(self.runtime.map(|m| format!("{m} min")));
            }
        }
        p.extend(self.score_text());
        p.extend(self.makers.first().cloned());
        p.retain(|x| !x.is_empty());
        p.join(" · ")
    }

    /// "Season 2, episode 5 airs in 3 days"; for a film not out yet, "Out
    /// tomorrow".
    pub fn airing_text(&self, today: &str) -> String {
        match self.id.kind {
            Kind::Tv => {
                let Some(n) = &self.next else { return String::new() };
                match when(today, &n.date) {
                    Some(w) => format!("Season {}, episode {} airs {w}", n.season, n.episode),
                    None if !n.date.is_empty() => format!("Season {}, episode {} is out", n.season, n.episode),
                    None => format!("Season {}, episode {} is next", n.season, n.episode),
                }
            }
            Kind::Movie => when(today, &self.date).filter(|_| self.upcoming(today)).map(|w| format!("Out {w}")).unwrap_or_default(),
        }
    }

    /// The seasons to choose from: in order, Specials last, none without
    /// episodes.
    pub fn season_list(&self) -> Vec<Season> {
        let mut v: Vec<Season> = self.seasons.iter().filter(|s| s.number > 0 && s.episodes > 0).cloned().collect();
        v.sort_by_key(|s| s.number);
        v.extend(self.seasons.iter().filter(|s| s.number == 0 && s.episodes > 0).cloned());
        v
    }

    /// The season a show's page opens at: the one airing (the last episode
    /// out is in it), else the first.
    pub fn first_season(&self) -> Option<u32> {
        let list = self.season_list();
        let airing = self.next.as_ref().and(self.last.as_ref()).map(|l| l.season).filter(|s| list.iter().any(|x| x.number == *s));
        airing.or_else(|| list.first().map(|s| s.number))
    }

    /// What Find searches for: by IMDb id ("tt0903747 S01E05", for a plugin
    /// that finds by it), and by name ("Breaking Bad S01E05"). A film: its
    /// id, and its name with its year. A whole season: its first episode by
    /// id (sites list the season's packs with it), "Name S01" by name.
    pub fn searches(&self, season: Option<u32>, episode: Option<u32>) -> (Option<String>, String) {
        let name = crate::discover::torrent_query(&self.name, None);
        let id = (!self.imdb.is_empty()).then_some(self.imdb.as_str());
        match (self.id.kind, season) {
            (Kind::Tv, Some(s)) => {
                let by_name = match episode {
                    Some(e) => format!("{name} {}", sxe(s, e)),
                    None => format!("{name} S{s:02}"),
                };
                (id.map(|i| format!("{i} {}", sxe(s, episode.unwrap_or(1)))), by_name)
            }
            (Kind::Movie, _) => (id.map(String::from), self.year().map_or(name.clone(), |y| format!("{name} {y}"))),
            (Kind::Tv, None) => (id.map(String::from), name),
        }
    }
}

// ---------------------------------------------------------------- requests

/// The rows of each kind: heading and TMDB list.
pub const MOVIE_ROWS: [(&str, &str); 5] = [
    ("Trending this week", "trending/movie/week"),
    ("In theaters", "movie/now_playing"),
    ("Coming soon", "movie/upcoming"),
    ("Popular", "movie/popular"),
    ("Top rated", "movie/top_rated"),
];
pub const TV_ROWS: [(&str, &str); 5] = [
    ("Trending this week", "trending/tv/week"),
    ("Airing today", "tv/airing_today"),
    ("On this week", "tv/on_the_air"),
    ("Popular", "tv/popular"),
    ("Top rated", "tv/top_rated"),
];

fn rows_of(kind: Kind) -> &'static [(&'static str, &'static str); 5] {
    match kind {
        Kind::Movie => &MOVIE_ROWS,
        Kind::Tv => &TV_ROWS,
    }
}

/// The sorts for a list without a name typed (TMDB's discover). With a name,
/// results come in TMDB's best-match order.
pub const MOVIE_SORTS: [(&str, &str); 4] =
    [("popularity.desc", "Most popular"), ("vote_average.desc", "Top rated"), ("primary_release_date.desc", "Newest"), ("title.asc", "Title A–Z")];
pub const TV_SORTS: [(&str, &str); 4] =
    [("popularity.desc", "Most popular"), ("vote_average.desc", "Top rated"), ("first_air_date.desc", "Newest"), ("name.asc", "Name A–Z")];

pub fn sorts(kind: Kind) -> &'static [(&'static str, &'static str)] {
    match kind {
        Kind::Movie => &MOVIE_SORTS,
        Kind::Tv => &TV_SORTS,
    }
}

/// A Films or TV search: the text and the filters.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Filters {
    pub text: String,
    /// TMDB genre ids, in TMDB's order; a title must have every one.
    pub genres: Vec<i64>,
    /// The year a film came out or a show started.
    pub year: Option<i32>,
    /// An index into sorts(kind) (0: most popular).
    pub sort: usize,
}

impl Filters {
    /// No text and nothing picked: the rows instead of results.
    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && !self.filtered()
    }

    /// Something other than the text is picked (the sort counts).
    pub fn filtered(&self) -> bool {
        !self.genres.is_empty() || self.year.is_some() || self.sort != 0
    }

    /// The filters back to "any"; the text stays.
    pub fn clear(&mut self) {
        *self = Filters { text: std::mem::take(&mut self.text), ..Filters::default() };
    }

    /// A name search: TMDB finds by name alone, so VRV keeps the titles
    /// with every genre picked.
    fn by_name(&self) -> bool {
        !self.text.trim().is_empty()
    }
}

/// What VRV asks TMDB.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Request {
    /// A kind's rows, and its genres.
    Rows(Kind),
    /// A page of results (from 1).
    Search(Kind, Filters, u32),
    /// A title's page.
    Title(Id),
    /// A show's season (by show id and season number): its episodes.
    Season(i64, u32),
    /// Settings: does TMDB take this key?
    Check,
}

/// The addresses a request reads, after /3/, in the order their answers come
/// back.
pub fn paths(request: &Request, today: &str) -> Vec<String> {
    const LANG: &str = "language=en-US";
    match request {
        Request::Rows(kind) => {
            let mut v: Vec<String> = rows_of(*kind).iter().map(|(_, p)| format!("{p}?{LANG}&page=1")).collect();
            v.push(format!("genre/{}/list?{LANG}", kind.path()));
            v
        }
        Request::Search(kind, f, page) => vec![search_path(*kind, f, *page, today)],
        Request::Title(id) => vec![match id.kind {
            Kind::Movie => format!("movie/{}?{LANG}", id.id),
            Kind::Tv => format!("tv/{}?{LANG}&append_to_response=external_ids", id.id),
        }],
        Request::Season(show, n) => vec![format!("tv/{show}/season/{n}?{LANG}")],
        Request::Check => vec!["authentication".into()],
    }
}

fn search_path(kind: Kind, f: &Filters, page: u32, today: &str) -> String {
    let mut q = vec!["include_adult=false".to_string(), "language=en-US".into(), format!("page={page}")];
    let year = |y: i32| match kind {
        Kind::Movie => format!("primary_release_year={y}"),
        Kind::Tv => format!("first_air_date_year={y}"),
    };
    if f.by_name() {
        q.insert(0, format!("query={}", search::encode(&f.text)));
        q.extend(f.year.map(year));
        return format!("search/{}?{}", kind.path(), q.join("&"));
    }
    let sort = sorts(kind).get(f.sort).unwrap_or(&sorts(kind)[0]).0;
    q.push(format!("sort_by={sort}"));
    if !f.genres.is_empty() {
        // Commas: every one (TMDB: "comma (AND) or pipe (OR)").
        q.push(format!("with_genres={}", f.genres.iter().map(i64::to_string).collect::<Vec<_>>().join(",")));
    }
    q.extend(f.year.map(year));
    q.push(match kind {
        Kind::Movie => "include_video=false".into(),
        Kind::Tv => "include_null_first_air_dates=false".into(),
    });
    // Top rated: titles enough people rated. Newest: out already.
    if sort.starts_with("vote_average") {
        q.push(format!("vote_count.gte={}", if kind == Kind::Movie { 300 } else { 200 }));
    }
    if sort.ends_with("date.desc") {
        q.push(format!("{}.lte={today}", if kind == Kind::Movie { "primary_release_date" } else { "first_air_date" }));
    }
    format!("discover/{}?{}", kind.path(), q.join("&"))
}

// ---------------------------------------------------------------- the worker

pub struct Job {
    pub request: Request,
    pub auth: Auth,
}

/// What a request brought back: an answer for each of its paths().
pub struct Answer {
    pub request: Request,
    pub results: Vec<Result<Value, String>>,
}

/// TMDB's requests, on a thread of their own (AniList's pacing doesn't hold
/// them up); a request of several addresses reads them at once.
pub fn spawn_worker(notify: impl Fn(Answer) + Send + 'static) -> Sender<Job> {
    let (tx, rx) = channel::<Job>();
    std::thread::Builder::new()
        .name("vrv-tmdb".into())
        .spawn(move || {
            let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(10)).timeout(Duration::from_secs(20)).user_agent(USER_AGENT).build();
            while let Ok(first) = rx.recv() {
                let mut jobs = vec![first];
                jobs.extend(rx.try_iter());
                for job in newest_searches(jobs) {
                    let results = fetch_all(&agent, &job.auth, &paths(&job.request, &today()));
                    notify(Answer { request: job.request, results });
                }
            }
        })
        .expect("tmdb worker");
    tx
}

/// Of the searches waiting, the newest of each kind: an older one's answer
/// would be dropped anyway.
fn newest_searches(jobs: Vec<Job>) -> Vec<Job> {
    let last = |kind: Kind| jobs.iter().rposition(|j| matches!(&j.request, Request::Search(k, ..) if *k == kind));
    let keep = [last(Kind::Movie), last(Kind::Tv)];
    jobs.into_iter().enumerate().filter(|(i, j)| !matches!(j.request, Request::Search(..)) || keep.contains(&Some(*i))).map(|(_, j)| j).collect()
}

fn fetch_all(agent: &ureq::Agent, auth: &Auth, paths: &[String]) -> Vec<Result<Value, String>> {
    if let [one] = paths {
        return vec![get(agent, auth, one)];
    }
    std::thread::scope(|s| {
        let running: Vec<_> = paths.iter().map(|p| s.spawn(move || get(agent, auth, p))).collect();
        running.into_iter().map(|h| h.join().unwrap_or_else(|_| Err("The request to TMDB stopped.".into()))).collect()
    })
}

/// One TMDB address (after /3/), read with the key; a busy answer (429) is
/// waited out twice.
pub(crate) fn get(agent: &ureq::Agent, auth: &Auth, path: &str) -> Result<Value, String> {
    let mut url = format!("{API}/{path}");
    if let Auth::Query(k) = auth {
        url.push(if url.contains('?') { '&' } else { '?' });
        url.push_str("api_key=");
        url.push_str(k);
    }
    for attempt in 0..3 {
        let mut req = agent.get(&url).set("Accept", "application/json");
        if let Auth::Bearer(t) = auth {
            req = req.set("Authorization", &format!("Bearer {t}"));
        }
        match req.call() {
            Ok(r) => {
                let body = r.into_string().map_err(|e| redact(&format!("TMDB's answer didn't arrive whole: {e}"), auth))?;
                return serde_json::from_str(&body).map_err(|e| format!("TMDB sent an answer VRV can't read ({e})."));
            }
            Err(ureq::Error::Status(429, r)) if attempt < 2 => {
                let secs = r.header("Retry-After").and_then(|s| s.trim().parse::<u64>().ok()).unwrap_or(2).clamp(1, 10);
                std::thread::sleep(Duration::from_secs(secs));
            }
            Err(ureq::Error::Status(401, _)) => return Err(KEY_REFUSED.into()),
            Err(ureq::Error::Status(404, _)) => return Err(NOT_THERE.into()),
            Err(ureq::Error::Status(code, _)) => return Err(format!("TMDB answered HTTP {code}.")),
            Err(e) => return Err(redact(&format!("Couldn't reach TMDB: {e}"), auth)),
        }
    }
    Err("TMDB is busy: try again in a moment.".into())
}

// ---------------------------------------------------------------- the state

/// One kind's side of Discover: its rows and genres, and the search on
/// screen.
#[derive(Default)]
pub struct Shelf {
    pub rows: Vec<(&'static str, Vec<Id>)>,
    /// TMDB's genres for this kind: id and English name, in TMDB's order.
    pub genres: Vec<(i64, String)>,
    pub loaded: Option<Instant>,
    pub loading: bool,
    pub error: Option<String>,
    /// The filter bar as set (its text is the search box's).
    pub filters: Filters,
    /// The search on screen (None: the rows).
    pub search: Option<Filters>,
    pub searching: bool,
    pub results: Vec<Id>,
    /// Pages of results read, and whether TMDB has another.
    pub page: u32,
    pub more: bool,
    pub search_error: Option<String>,
    /// The year box holds something that isn't a year.
    pub year_bad: bool,
    /// Pages in a row that kept none of their titles (see EMPTY_PAGES).
    empty_pages: u32,
}

impl Shelf {
    /// The rows were never loaded, or are older than a quarter of an hour.
    pub fn needs_rows(&self) -> bool {
        !self.loading && self.loaded.is_none_or(|t| t.elapsed() > ROWS_FRESH)
    }

    /// The results on screen are an earlier search's.
    pub fn stale(&self) -> bool {
        self.searching && self.page == 0 && !self.results.is_empty()
    }

    fn genre_name(&self, id: i64) -> Option<&str> {
        self.genres.iter().find(|g| g.0 == id).map(|g| g.1.as_str())
    }

    /// Ticks or unticks the genre at `i` in TMDB's list, keeping its order.
    pub fn toggle_genre(&mut self, i: usize) {
        let Some(id) = self.genres.get(i).map(|g| g.0) else { return };
        let f = &mut self.filters;
        match f.genres.iter().position(|&g| g == id) {
            Some(at) => {
                f.genres.remove(at);
            }
            None => f.genres.push(id),
        }
        let order = &self.genres;
        f.genres.sort_by_key(|g| order.iter().position(|x| x.0 == *g));
    }

    /// The genre picker's button: "Drama", "Drama, Crime", "Drama + 2 more";
    /// "" for none.
    pub fn genres_label(&self) -> String {
        let n: Vec<&str> = self.filters.genres.iter().filter_map(|g| self.genre_name(*g)).collect();
        match n.as_slice() {
            [] => String::new(),
            [a] => a.to_string(),
            [a, b] => format!("{a}, {b}"),
            [a, rest @ ..] => format!("{a} + {} more", rest.len()),
        }
    }

    /// The results' heading: "“dune” · Science Fiction · 2021", "All films ·
    /// Top rated".
    pub fn summary(&self, f: &Filters, kind: Kind) -> String {
        let mut parts: Vec<String> = Vec::new();
        let text = f.text.trim();
        if !text.is_empty() {
            parts.push(format!("“{text}”"));
        }
        parts.extend(f.genres.iter().filter_map(|g| self.genre_name(*g)).map(String::from));
        parts.extend(f.year.map(|y| y.to_string()));
        if parts.is_empty() {
            parts.push(format!("All {}", kind.plural()));
        }
        if text.is_empty() && f.sort != 0 {
            parts.extend(sorts(kind).get(f.sort).map(|s| s.1.to_string()));
        }
        parts.join(" · ")
    }
}

/// Films and TV: every title seen, a shelf for each, and the pages asked
/// for.
#[derive(Default)]
pub struct Tmdb {
    pub titles: HashMap<Id, Title>,
    pub films: Shelf,
    pub tv: Shelf,
    /// Title and Season requests on their way.
    pub pending: HashSet<Request>,
    pub page_error: Option<(Id, String)>,
    /// Shows' seasons as read: (show, season) -> episodes.
    pub seasons: HashMap<(i64, u32), Vec<Episode>>,
    pub season_error: Option<((i64, u32), String)>,
    /// The season on each show's page.
    pub season_shown: HashMap<i64, u32>,
    /// The last answer said TMDB doesn't take the key.
    pub refused: bool,
}

/// The titles of a list or a search, kept in `titles`; their ids in order.
fn take(titles: &mut HashMap<Id, Title>, kind: Kind, items: &[Value]) -> Vec<Id> {
    let mut ids = Vec::new();
    for v in items {
        let Some(t) = Title::from_json(kind, v) else { continue };
        if ids.contains(&t.id) {
            continue;
        }
        ids.push(t.id);
        match titles.get_mut(&t.id) {
            Some(old) => old.merge(t),
            None => {
                titles.insert(t.id, t);
            }
        }
    }
    ids
}

fn genre_list(v: &Value) -> Vec<(i64, String)> {
    list(v, "genres").iter().filter_map(|g| Some((g.get("id")?.as_i64()?, text(g, "name")))).filter(|g| !g.1.is_empty()).collect()
}

impl Tmdb {
    pub fn shelf(&self, kind: Kind) -> &Shelf {
        match kind {
            Kind::Movie => &self.films,
            Kind::Tv => &self.tv,
        }
    }

    pub fn shelf_mut(&mut self, kind: Kind) -> &mut Shelf {
        match kind {
            Kind::Movie => &mut self.films,
            Kind::Tv => &mut self.tv,
        }
    }

    /// Shows the results for these filters, or the rows when nothing is set;
    /// the request to send.
    pub fn search_for(&mut self, kind: Kind, f: Filters) -> Option<Request> {
        let s = self.shelf_mut(kind);
        s.search_error = None;
        s.page = 0;
        s.more = false;
        s.empty_pages = 0;
        s.searching = !f.is_empty();
        s.search = (!f.is_empty()).then_some(f);
        if s.search.is_none() {
            s.results.clear();
        }
        s.search.clone().map(|f| Request::Search(kind, f, 1))
    }

    /// The next page of results, or the one that failed once more. None while
    /// one is on its way or when TMDB has no more.
    pub fn next_page(&mut self, kind: Kind) -> Option<Request> {
        let s = self.shelf_mut(kind);
        let f = s.search.clone()?;
        if s.searching || !(s.more || s.search_error.is_some()) {
            return None;
        }
        s.searching = true;
        s.search_error = None;
        Some(Request::Search(kind, f, s.page + 1))
    }

    /// A name search filtered by genre read a page that kept none of its
    /// titles: the next page, a few in a row at most.
    pub fn keep_looking(&mut self, kind: Kind) -> Option<Request> {
        let s = self.shelf(kind);
        if s.empty_pages == 0 || s.empty_pages >= EMPTY_PAGES || s.search_error.is_some() {
            return None;
        }
        self.next_page(kind)
    }

    /// The episodes of a show's season, once read.
    pub fn episodes(&self, show: i64, season: u32) -> Option<&Vec<Episode>> {
        self.seasons.get(&(show, season))
    }

    /// An answer from TMDB. False for one nobody waits for anymore.
    pub fn accept(&mut self, request: &Request, results: Vec<Result<Value, String>>) -> bool {
        if results.iter().any(|r| r.as_ref().err().is_some_and(|e| e == KEY_REFUSED)) {
            self.refused = true;
        } else if results.iter().any(Result::is_ok) {
            self.refused = false;
        }
        let mut results = results.into_iter();
        match request {
            Request::Rows(kind) => {
                let kind = *kind;
                let (mut rows, mut error) = (Vec::new(), None);
                for (title, _) in rows_of(kind) {
                    match results.next() {
                        Some(Ok(v)) => rows.push((*title, take(&mut self.titles, kind, list(&v, "results")))),
                        Some(Err(e)) => {
                            error.get_or_insert(e);
                        }
                        None => {}
                    }
                }
                let genres = results.next().and_then(Result::ok).map(|v| genre_list(&v)).filter(|g| !g.is_empty());
                let s = self.shelf_mut(kind);
                s.loading = false;
                if let Some(g) = genres {
                    s.genres = g;
                }
                rows.retain(|r| !r.1.is_empty());
                if rows.is_empty() {
                    s.error = Some(error.unwrap_or_else(|| "TMDB sent empty lists.".into()));
                } else {
                    s.rows = rows;
                    s.loaded = Some(Instant::now());
                    s.error = None;
                }
                true
            }
            Request::Search(kind, f, page) => {
                let kind = *kind;
                {
                    let s = self.shelf(kind);
                    // Another search, or a page already read.
                    if s.search.as_ref() != Some(f) || *page != s.page + 1 {
                        return false;
                    }
                }
                let answer = results.next().unwrap_or_else(|| Err("TMDB sent nothing.".into()));
                let ids = match &answer {
                    Ok(v) => take(&mut self.titles, kind, list(v, "results")),
                    Err(_) => Vec::new(),
                };
                let kept: Vec<Id> = if f.by_name() && !f.genres.is_empty() {
                    let titles = &self.titles;
                    ids.into_iter().filter(|id| titles.get(id).is_some_and(|t| f.genres.iter().all(|g| t.genre_ids.contains(g)))).collect()
                } else {
                    ids
                };
                let s = self.shelf_mut(kind);
                s.searching = false;
                match answer {
                    Ok(v) => {
                        if *page == 1 {
                            s.results.clear();
                        }
                        let before = s.results.len();
                        for id in kept {
                            if !s.results.contains(&id) {
                                s.results.push(id);
                            }
                        }
                        s.empty_pages = if s.results.len() == before { s.empty_pages + 1 } else { 0 };
                        s.page = *page;
                        s.more = u64::from(*page) < v.get("total_pages").and_then(Value::as_u64).unwrap_or(0);
                        s.search_error = None;
                    }
                    // Page 1: the earlier search's results go. A later page:
                    // what's shown stays, and Try again asks for it again.
                    Err(e) => {
                        if *page == 1 {
                            s.results.clear();
                        }
                        s.search_error = Some(e);
                    }
                }
                true
            }
            Request::Title(id) => {
                self.pending.remove(request);
                match results.next().unwrap_or_else(|| Err("TMDB sent nothing.".into())) {
                    Ok(v) => match Title::from_details(id.kind, &v).filter(|t| t.id == *id) {
                        Some(t) => {
                            match self.titles.get_mut(id) {
                                Some(old) => old.merge(t),
                                None => {
                                    self.titles.insert(*id, t);
                                }
                            }
                            self.page_error = None;
                        }
                        None => self.page_error = Some((*id, "TMDB sent nothing VRV can show for this title.".into())),
                    },
                    Err(e) => self.page_error = Some((*id, e)),
                }
                true
            }
            Request::Season(show, n) => {
                self.pending.remove(request);
                match results.next().unwrap_or_else(|| Err("TMDB sent nothing.".into())) {
                    Ok(v) => {
                        self.seasons.insert((*show, *n), episodes_from(&v));
                        self.season_error = None;
                    }
                    Err(e) => self.season_error = Some(((*show, *n), e)),
                }
                true
            }
            Request::Check => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Answers in the shapes TMDB's API description documents (its examples
    /// for these addresses), with made-up titles.
    fn film_item(id: i64, title: &str, genres: &[i64]) -> Value {
        json!({"adult": false, "backdrop_path": "/b.jpg", "genre_ids": genres, "id": id, "original_language": "en", "original_title": title,
               "overview": "A film.", "popularity": 12.5, "poster_path": "/p.jpg", "release_date": "2023-03-08", "title": title,
               "video": false, "vote_average": 7.374, "vote_count": 684, "media_type": "movie"})
    }

    fn show_item(id: i64, name: &str) -> Value {
        json!({"backdrop_path": "/sb.jpg", "first_air_date": "2008-01-20", "genre_ids": [18, 80], "id": id, "name": name,
               "origin_country": ["US"], "original_language": "en", "original_name": name, "overview": "A show.",
               "popularity": 300.1, "poster_path": "/sp.jpg", "vote_average": 8.9, "vote_count": 15000})
    }

    fn show_page() -> Value {
        json!({
            "backdrop_path": "/sb.jpg", "first_air_date": "2008-01-20", "last_air_date": "2013-09-29",
            "episode_run_time": [47], "genres": [{"id": 18, "name": "Drama"}, {"id": 80, "name": "Crime"}],
            "id": 1396, "in_production": false, "name": "Demo Show", "original_name": "Demo Show",
            "last_episode_to_air": {"id": 62161, "name": "Last", "air_date": "2013-09-29", "episode_number": 16, "season_number": 5, "runtime": 55, "still_path": "/s.jpg"},
            "next_episode_to_air": null,
            "networks": [{"id": 174, "logo_path": "/n.png", "name": "AMC", "origin_country": "US"}],
            "number_of_episodes": 62, "number_of_seasons": 5,
            "seasons": [
                {"air_date": "2009-02-17", "episode_count": 9, "id": 3577, "name": "Specials", "season_number": 0},
                {"air_date": "2008-01-20", "episode_count": 7, "id": 3572, "name": "Season 1", "season_number": 1},
                {"air_date": "2009-03-08", "episode_count": 13, "id": 3573, "name": "Season 2", "season_number": 2},
                {"air_date": null, "episode_count": 0, "id": 9, "name": "Season 6", "season_number": 6}
            ],
            "status": "Ended", "type": "Scripted", "overview": "A show.", "poster_path": "/sp.jpg",
            "vote_average": 8.9, "vote_count": 15000,
            "external_ids": {"imdb_id": "tt0903747", "tvdb_id": 81189}
        })
    }

    fn rows_answer(kind: Kind) -> Vec<Result<Value, String>> {
        let mut v: Vec<Result<Value, String>> = (0..5)
            .map(|r| {
                let items: Vec<Value> = (0..3).map(|i| if kind == Kind::Movie { film_item(100 * r + i + 1, "Film", &[28]) } else { show_item(100 * r + i + 1, "Show") }).collect();
                Ok(json!({"page": 1, "results": items, "total_pages": 9, "total_results": 170}))
            })
            .collect();
        v.push(Ok(json!({"genres": [{"id": 28, "name": "Action"}, {"id": 12, "name": "Adventure"}, {"id": 878, "name": "Science Fiction"}]})));
        v
    }

    #[test]
    fn keys() {
        let hex = "0123456789abcdef0123456789ABCDEF";
        assert_eq!(Auth::from_key(&format!("  \"{hex}\" ")), Some(Auth::Query(hex.into())));
        let token = "eyJhbGciOiJIUzI1NiJ9.eyJhdWQiOiJ4In0.abc-DEF_123";
        assert_eq!(Auth::from_key(token), Some(Auth::Bearer(token.into())));
        for bad in ["", "hello", "0123456789abcdef", "a.b", "a.b.c.d", "eyJ.a b.c", "https://x.example/a.b"] {
            assert_eq!(Auth::from_key(bad), None, "{bad:?}");
        }
        assert_eq!(key_for(hex), Some(Auth::Query(hex.into())));
        // No key of your own: the built-in one, if this build has one.
        assert_eq!(key_for(""), built_in());
        let a = Auth::Query(hex.into());
        assert_eq!(redact(&format!("https://api.themoviedb.org/3/x?api_key={hex}: refused"), &a), "https://api.themoviedb.org/3/x?api_key=…: refused");
        // The built-in key as xtask package masks it (the same vector as
        // its test), or a plain one.
        assert_eq!(unmask("x1:373035").as_deref(), Some("abc"));
        assert_eq!(unmask(hex).as_deref(), Some(hex));
        for bad in ["x1:3", "x1:zz", "x1:3g"] {
            assert_eq!(unmask(bad), None, "{bad:?}");
        }
        let masked: String = token.bytes().zip(MASK.iter().cycle()).map(|(b, m)| format!("{:02x}", b ^ m)).collect();
        assert_eq!(unmask(&format!("x1:{masked}")).as_deref(), Some(token));
    }

    #[test]
    fn ids_and_images() {
        let id = Id { kind: Kind::Tv, id: 1399 };
        assert_eq!(id.key(), "tv:1399");
        assert_eq!(Id::parse("tv:1399"), Some(id));
        assert_eq!(Id::parse("movie:550"), Some(Id { kind: Kind::Movie, id: 550 }));
        for bad in ["1399", "tv:", "tv:x", "show:1", "movie:-3", "movie:0"] {
            assert_eq!(Id::parse(bad), None, "{bad:?}");
        }
        assert_eq!(image("/p.jpg", POSTER), "https://image.tmdb.org/t/p/w342/p.jpg");
        assert_eq!(image("", POSTER), "");
        assert_eq!(image("p.jpg", POSTER), "");
        assert_eq!(image("/../x", POSTER), "");
    }

    #[test]
    fn dates() {
        assert_eq!(days("1970-01-01"), Some(0));
        for d in ["2000-02-29", "2024-12-31", "2026-03-01", "1999-01-01"] {
            assert_eq!(crate::meta::ymd(days(d).unwrap() * 86_400), d);
        }
        assert_eq!(days("2026-13-01"), None);
        assert_eq!(days(""), None);
        assert_eq!(when("2026-12-15", "2026-12-15").as_deref(), Some("today"));
        assert_eq!(when("2026-12-31", "2027-01-01").as_deref(), Some("tomorrow"));
        assert_eq!(when("2026-12-15", "2026-12-25").as_deref(), Some("in 10 days"));
        assert_eq!(when("2026-12-15", "2026-12-14"), None);
        // Today on this PC's clock: a date, and at most a day from UTC's.
        let local = days(&today()).expect("today() is a date");
        let utc = days(&crate::meta::ymd(crate::library::now() as i64)).unwrap();
        assert!((local - utc).abs() <= 1, "{} vs UTC {}", today(), crate::meta::ymd(crate::library::now() as i64));
    }

    #[test]
    fn addresses() {
        let p = paths(&Request::Rows(Kind::Movie), "2026-12-15");
        assert_eq!(p.len(), 6);
        assert_eq!(p[0], "trending/movie/week?language=en-US&page=1");
        assert_eq!(p[5], "genre/movie/list?language=en-US");
        assert_eq!(paths(&Request::Title(Id { kind: Kind::Tv, id: 1399 }), "")[0], "tv/1399?language=en-US&append_to_response=external_ids");
        assert_eq!(paths(&Request::Title(Id { kind: Kind::Movie, id: 11 }), "")[0], "movie/11?language=en-US");
        assert_eq!(paths(&Request::Season(1399, 2), "")[0], "tv/1399/season/2?language=en-US");
        // A name: TMDB's search, with the year.
        let f = Filters { text: "Dune: Part Two".into(), genres: vec![878], year: Some(2024), sort: 2 };
        assert_eq!(
            search_path(Kind::Movie, &f, 1, "2026-12-15"),
            "search/movie?query=Dune%3A%20Part%20Two&include_adult=false&language=en-US&page=1&primary_release_year=2024"
        );
        // Filters only: discover, every genre, the sort.
        let f = Filters { genres: vec![18, 80], year: Some(2008), sort: 1, ..Default::default() };
        assert_eq!(
            search_path(Kind::Tv, &f, 2, "2026-12-15"),
            "discover/tv?include_adult=false&language=en-US&page=2&sort_by=vote_average.desc&with_genres=18,80&first_air_date_year=2008&include_null_first_air_dates=false&vote_count.gte=200"
        );
        let f = Filters { sort: 2, ..Default::default() };
        assert!(search_path(Kind::Movie, &f, 1, "2026-12-15").ends_with("sort_by=primary_release_date.desc&include_video=false&primary_release_date.lte=2026-12-15"));
    }

    #[test]
    fn titles_from_lists_and_pages() {
        let t = Title::from_json(Kind::Movie, &film_item(934433, "Demo Film", &[27, 9648])).unwrap();
        assert_eq!((t.id.key(), t.name.as_str(), t.year(), t.genre_ids.clone()), ("movie:934433".into(), "Demo Film", Some(2023), vec![27, 9648]));
        assert_eq!(t.card_sub("2026-12-15"), "Film · 2023 · 74%");
        // A person in a mixed list, an adult title, a film in a TV list.
        assert!(Title::from_json(Kind::Movie, &json!({"id": 5, "media_type": "person", "name": "X"})).is_none());
        assert!(Title::from_json(Kind::Movie, &json!({"id": 5, "adult": true, "title": "X"})).is_none());
        assert!(Title::from_json(Kind::Tv, &film_item(1, "Film", &[])).is_none());
        // Not rated yet: no score.
        assert_eq!(Title::from_json(Kind::Movie, &json!({"id": 9, "title": "New", "vote_average": 0, "vote_count": 0})).unwrap().score, None);

        let page = json!({"adult": false, "backdrop_path": "/b.jpg", "genres": [{"id": 12, "name": "Adventure"}, {"id": 28, "name": "Action"}],
            "id": 11, "imdb_id": "tt0076759", "original_title": "Demo Film", "overview": "A film.", "poster_path": "/p.jpg",
            "production_companies": [{"id": 1, "name": "Demo Pictures"}, {"id": 2, "name": "Other"}, {"id": 3, "name": "Third"}],
            "release_date": "1977-05-25", "runtime": 121, "status": "Released", "title": "Demo Film", "vote_average": 8.2, "vote_count": 22061});
        let f = Title::from_details(Kind::Movie, &page).unwrap();
        assert!(f.full);
        assert_eq!((f.imdb.as_str(), f.runtime, f.genres.clone(), f.makers.len()), ("tt0076759", Some(121), vec!["Adventure".to_string(), "Action".into()], 2));
        assert_eq!(f.facts(), "Film · 1977 · 2 h 1 min · 82% · Demo Pictures");
        assert_eq!(f.searches(None, None), (Some("tt0076759".into()), "Demo Film 1977".into()));

        let s = Title::from_details(Kind::Tv, &show_page()).unwrap();
        assert_eq!(s.imdb, "tt0903747");
        assert_eq!(s.runtime, Some(47));
        // TMDB leaves episode_run_time empty for most shows now: no length,
        // rather than the last episode's (a finale's 55 min here).
        let mut bare = show_page();
        bare["episode_run_time"] = json!([]);
        assert_eq!(Title::from_details(Kind::Tv, &bare).unwrap().runtime, None);
        assert_eq!(s.last, Some(Air { season: 5, episode: 16, date: "2013-09-29".into() }));
        assert_eq!(s.next, None);
        assert_eq!(s.facts(), "TV · Ended · 2008–2013 · 2 seasons · 62 episodes · 47 min · 89% · AMC");
        let list: Vec<u32> = s.season_list().iter().map(|x| x.number).collect();
        assert_eq!(list, vec![1, 2, 0], "Specials last, an empty season left out");
        assert_eq!(s.season_list()[0].label(), "Season 1 (2008)");
        assert_eq!(s.season_list()[2].label(), "Specials");
        assert_eq!(s.first_season(), Some(1));
        assert_eq!(s.searches(Some(1), Some(5)), (Some("tt0903747 S01E05".into()), "Demo Show S01E05".into()));
        assert_eq!(s.searches(Some(2), None), (Some("tt0903747 S02E01".into()), "Demo Show S02".into()));
        // A page's copy stays when a list's copy comes later.
        let mut kept = s.clone();
        kept.merge(Title::from_json(Kind::Tv, &show_item(1396, "Demo Show")).unwrap());
        assert!(kept.full && kept.imdb == "tt0903747");
    }

    #[test]
    fn airing() {
        let mut s = Title::from_details(Kind::Tv, &show_page()).unwrap();
        s.status = "Returning Series".into();
        s.next = Some(Air { season: 5, episode: 17, date: "2026-12-18".into() });
        assert_eq!(s.airing_text("2026-12-15"), "Season 5, episode 17 airs in 3 days");
        assert_eq!(s.airing_text("2026-12-19"), "Season 5, episode 17 is out");
        assert_eq!(s.first_season(), Some(1), "season 5 isn't in this list: the first one");
        assert!(s.facts().contains("Returning · since 2008"));
        let mut f = Title::from_json(Kind::Movie, &film_item(1, "Soon", &[])).unwrap();
        f.date = "2026-12-16".into();
        assert!(f.upcoming("2026-12-15"));
        assert_eq!(f.airing_text("2026-12-15"), "Out tomorrow");
        assert_eq!(f.card_sub("2026-12-15"), "Film · Upcoming · 74%");
        assert_eq!(f.airing_text("2026-12-16"), "");
    }

    #[test]
    fn rows_and_searches() {
        let mut t = Tmdb::default();
        assert!(t.films.needs_rows());
        t.films.loading = true;
        assert!(t.accept(&Request::Rows(Kind::Movie), rows_answer(Kind::Movie)));
        assert_eq!(t.films.rows.len(), 5);
        assert_eq!(t.films.rows[0].0, "Trending this week");
        assert_eq!(t.films.genres.len(), 3);
        assert!(!t.films.needs_rows());
        // A row that failed is left out; all failing is an error.
        let mut answer = rows_answer(Kind::Tv);
        answer[1] = Err("TMDB answered HTTP 500.".into());
        t.accept(&Request::Rows(Kind::Tv), answer);
        assert_eq!(t.tv.rows.len(), 4);
        let mut fresh = Tmdb::default();
        fresh.accept(&Request::Rows(Kind::Tv), (0..6).map(|_| Err(KEY_REFUSED.to_string())).collect());
        assert_eq!(fresh.tv.error.as_deref(), Some(KEY_REFUSED));
        assert!(fresh.refused);

        // Genre ticks keep TMDB's order; the label names them.
        t.films.toggle_genre(2);
        t.films.toggle_genre(0);
        assert_eq!(t.films.filters.genres, vec![28, 878]);
        assert_eq!(t.films.genres_label(), "Action, Science Fiction");
        t.films.toggle_genre(2);
        assert_eq!(t.films.filters.genres, vec![28]);

        // A name with a genre: TMDB searches by name, VRV keeps the titles
        // with the genre.
        let f = Filters { text: "demo".into(), genres: vec![878], ..Default::default() };
        assert_eq!(t.films.summary(&f, Kind::Movie), "“demo” · Science Fiction");
        let req = t.search_for(Kind::Movie, f.clone()).unwrap();
        assert_eq!(req, Request::Search(Kind::Movie, f.clone(), 1));
        let page = |items: Vec<Value>, total: u64| vec![Ok(json!({"page": 1, "results": items, "total_pages": total}))];
        assert!(t.accept(&req, page(vec![film_item(1, "A", &[28]), film_item(2, "B", &[28, 878])], 3)));
        assert_eq!(t.films.results, vec![Id { kind: Kind::Movie, id: 2 }]);
        assert!(t.films.more);
        assert_eq!(t.keep_looking(Kind::Movie), None, "the page kept a title");
        // The next page keeps none: VRV reads on by itself, a few pages at most.
        let req2 = t.next_page(Kind::Movie).unwrap();
        assert!(t.accept(&req2, page(vec![film_item(3, "C", &[28])], 9)));
        let req3 = t.keep_looking(Kind::Movie).expect("an empty page reads on");
        assert_eq!(req3, Request::Search(Kind::Movie, f.clone(), 3));
        // An older search's answer is dropped.
        let old = Request::Search(Kind::Movie, Filters { text: "old".into(), ..Default::default() }, 1);
        assert!(!t.accept(&old, page(vec![film_item(4, "D", &[878])], 1)));
        // Nothing set: back to the rows.
        assert_eq!(t.search_for(Kind::Movie, Filters::default()), None);
        assert!(t.films.results.is_empty() && t.films.search.is_none());
        assert_eq!(t.films.summary(&Filters { sort: 1, ..Default::default() }, Kind::Movie), "All films · Top rated");
    }

    #[test]
    fn pages_and_seasons() {
        let mut t = Tmdb::default();
        let id = Id { kind: Kind::Tv, id: 1396 };
        let req = Request::Title(id);
        t.pending.insert(req.clone());
        assert!(t.accept(&req, vec![Ok(show_page())]));
        assert!(t.pending.is_empty());
        assert!(t.titles[&id].full);
        // Another title's answer for this id isn't taken.
        let other = Request::Title(Id { kind: Kind::Tv, id: 5 });
        t.accept(&other, vec![Ok(show_page())]);
        assert!(t.page_error.as_ref().is_some_and(|(i, _)| i.id == 5));
        let season = json!({"_id": "x", "air_date": "2008-01-20", "episodes": [
            {"air_date": "2008-01-20", "episode_number": 1, "episode_type": "standard", "id": 1, "name": "Pilot", "runtime": 58, "season_number": 1, "show_id": 1396, "still_path": "/e1.jpg"},
            {"air_date": "2099-01-27", "episode_number": 2, "id": 2, "name": "Later", "season_number": 1, "show_id": 1396, "still_path": null},
            {"air_date": null, "episode_number": 3, "id": 3, "name": "", "season_number": 1, "show_id": 1396}
        ], "name": "Season 1", "season_number": 1});
        let req = Request::Season(1396, 1);
        t.accept(&req, vec![Ok(season)]);
        let eps = t.episodes(1396, 1).unwrap();
        assert_eq!(eps.len(), 3);
        assert_eq!((eps[0].name.as_str(), eps[0].still.as_str(), eps[0].runtime), ("Pilot", "/e1.jpg", Some(58)));
        assert_eq!(eps[1].runtime, None);
        let shown: Vec<u32> = out(eps, true, "2026-12-15").iter().map(|e| e.number).collect();
        assert_eq!(shown, vec![1, 3], "one in 2099 isn't out; one without a date counts when its season is");
        assert_eq!(out(eps, false, "2026-12-15").len(), 1);
        t.accept(&Request::Season(1396, 2), vec![Err("TMDB doesn't have this.".into())]);
        assert!(t.season_error.is_some());
        // A season's usual length: the middle one, not a long finale's.
        let ep = |runtime: Option<u32>| Episode { runtime, ..Default::default() };
        let season = [ep(Some(47)), ep(Some(48)), ep(None), ep(Some(45)), ep(Some(75))];
        let refs: Vec<&Episode> = season.iter().collect();
        assert_eq!(typical_minutes(&refs), Some(47));
        assert_eq!(typical_minutes(&refs[..2]), Some(47), "two: the shorter");
        assert_eq!(typical_minutes(&refs[2..3]), None);
        assert_eq!(typical_minutes(&[]), None);
    }

    #[test]
    fn only_the_newest_search_of_each_kind_is_read() {
        let a = Auth::Query("x".into());
        let job = |r: Request| Job { request: r, auth: a.clone() };
        let s = |kind: Kind, text: &str| Request::Search(kind, Filters { text: text.into(), ..Default::default() }, 1);
        let jobs = vec![job(s(Kind::Movie, "a")), job(Request::Rows(Kind::Tv)), job(s(Kind::Tv, "b")), job(s(Kind::Movie, "c")), job(Request::Check)];
        let kept: Vec<Request> = newest_searches(jobs).into_iter().map(|j| j.request).collect();
        assert_eq!(kept, vec![Request::Rows(Kind::Tv), s(Kind::Tv, "b"), s(Kind::Movie, "c"), Request::Check]);
    }

    /// Against TMDB itself, with a key from a file (never printed). Run:
    ///   VRV_TEST_TMDB_KEY_FILE=C:\anime-build\tmdb-key.txt
    ///   cargo test -p vrv live_tmdb -- --ignored --nocapture
    #[test]
    #[ignore]
    fn live_tmdb() {
        let file = std::env::var("VRV_TEST_TMDB_KEY_FILE").expect("VRV_TEST_TMDB_KEY_FILE");
        let auth = Auth::from_key(&std::fs::read_to_string(file).expect("the key file")).expect("a TMDB key in the file");
        println!("key kind: {}", if matches!(auth, Auth::Bearer(_)) { "read access token" } else { "API key" });
        let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(20)).user_agent(USER_AGENT).build();
        let today = today();
        let mut t = Tmdb::default();
        let ask = |t: &mut Tmdb, r: Request| {
            let started = Instant::now();
            let results = fetch_all(&agent, &auth, &paths(&r, &today));
            let failed: Vec<&String> = results.iter().filter_map(|x| x.as_ref().err()).collect();
            println!("{r:?}: {} answer(s) in {} ms, failed: {failed:?}", results.len(), started.elapsed().as_millis());
            t.accept(&r, results);
        };
        ask(&mut t, Request::Check);
        assert!(!t.refused, "TMDB didn't take the key");
        for kind in [Kind::Movie, Kind::Tv] {
            ask(&mut t, Request::Rows(kind));
            let s = t.shelf(kind);
            println!("  genres: {:?}", s.genres);
            for (title, ids) in &s.rows {
                let first: Vec<String> = ids.iter().take(3).map(|i| format!("{} ({})", t.titles[i].name, t.titles[i].card_sub(&today))).collect();
                println!("  {title}: {} titles, first {first:?}", ids.len());
            }
            assert_eq!(s.rows.len(), 5);
        }
        let f = Filters { text: "breaking bad".into(), ..Default::default() };
        let r = t.search_for(Kind::Tv, f).unwrap();
        ask(&mut t, r);
        println!("  search: {:?}", t.tv.results.iter().take(3).map(|i| &t.titles[i].name).collect::<Vec<_>>());
        let f = Filters { genres: vec![878], year: Some(2024), sort: 1, ..Default::default() };
        let r = t.search_for(Kind::Movie, f).unwrap();
        ask(&mut t, r);
        println!("  discover: {:?}", t.films.results.iter().take(3).map(|i| &t.titles[i].name).collect::<Vec<_>>());
        for id in [Id { kind: Kind::Tv, id: 1396 }, Id { kind: Kind::Movie, id: 11 }] {
            ask(&mut t, Request::Title(id));
            let x = &t.titles[&id];
            println!("  {}: imdb {} · {} · seasons {:?}", x.name, x.imdb, x.facts(), x.season_list().iter().map(Season::label).collect::<Vec<_>>());
            assert!(is_imdb(&x.imdb), "no IMDb id for {id:?}");
        }
        ask(&mut t, Request::Season(1396, 1));
        let eps = t.episodes(1396, 1).expect("season 1");
        println!("  season 1: {} episodes, first {:?}", eps.len(), eps.first().map(|e| (&e.name, &e.date, &e.still)));
    }
}
