//! Show info for your Films and TV folders, from TMDB (api.themoviedb.org).
//! Each folder's film or show is found by the name and year its name gives
//! (a season's folder, "Season 2", by the folder above it), then its page is
//! read, with the seasons its files are in and their pictures. It's saved
//! as AniList's is (meta.rs): the text in metadata.json, the pictures in
//! %APPDATA%\VRV-REBORN\meta\tmdb\<movie|tv>-<id>\.
//!
//! Which folders: Settings > Library sets each library folder to Anime
//! (AniList) or Films and TV (TMDB), and Fix match can pick either for a
//! show.
//!
//! TMDB's terms allow nothing kept longer than six months. A title is read
//! again once its info is a month old (REFRESH), its pictures with it once
//! they're two months old (PICTURES_FRESH). When VRV starts, and twice a day
//! while it runs, info and pictures older than five months (PURGE: VRV wasn't
//! open in between) are deleted, then read again.
//!
//! Privacy: TMDB is sent the name (and year) a folder or its file gives, and
//! TMDB ids. No paths, files or watch history.

use std::cell::Cell;
use std::cmp::Reverse;
use std::collections::{BTreeSet, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::library;
use crate::meta::{EpisodeInfo, MetaEvent, MetaStore, ShowMeta, Source};
use crate::tmdb::{self, Auth, Id, Kind, Title};
use crate::tmdb_names;

const DAY: u64 = 86_400;
/// A title's info is read again once it's this old (seconds).
pub const REFRESH: u64 = 30 * DAY;
/// Pictures this old are fetched again when their title is read.
pub(crate) const PICTURES_FRESH: u64 = 60 * DAY;
/// Info and pictures older than this are deleted (TMDB: six months at most).
pub const PURGE: u64 = 150 * DAY;
/// A folder whose lookup failed (TMDB couldn't be reached) waits this long
/// before the next (seconds).
pub const RETRY: u64 = 10 * 60;
/// A search that found nothing is tried again after this long.
const NOT_FOUND_RETRY: u64 = DAY;
/// Between two requests. TMDB allows about 40 a second; a library asks far
/// fewer, and slowly.
const GAP: Duration = Duration::from_millis(150);
/// Posters for the library's cards and pages (sharper than Discover's w342).
const POSTER: &str = "w500";
/// Fix match's small covers.
const COVER_SMALL: &str = "w154";
/// A show's episodes in ShowMeta's maps: season * SEASON + episode.
const SEASON: u32 = 100_000;
const USER_AGENT: &str = "VRV-REBORN-MP (personal media player)";

/// A folder's film or show on TMDB, and what's needed to place its files'
/// episodes there.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TmdbRef {
    pub kind: Kind,
    pub id: i64,
    /// IMDb's id for it ("tt0903747"), when TMDB has one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub imdb: String,
    /// The season a season's folder holds (its name says so).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub season: Option<u32>,
    /// A show's seasons on TMDB and their episode counts (0: specials).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub seasons: Vec<(u32, u32)>,
    /// The episodes asked for (ep_key): a file past them has VRV read the
    /// show again.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub asked: BTreeSet<u32>,
}

impl TmdbRef {
    pub fn tmdb_id(&self) -> Id {
        Id { kind: self.kind, id: self.id }
    }

    /// Where a file's episode is in ShowMeta's maps: its place on TMDB for a
    /// show (season and episode), its number for anything else.
    pub fn key_of(&self, file: &str, number: Option<u32>) -> Option<u32> {
        let n = number?;
        match self.kind {
            Kind::Movie => Some(n),
            Kind::Tv => {
                let (s, e) = place(library::season_of(file), self.season, n, &self.seasons);
                Some(ep_key(s, e))
            }
        }
    }

    /// "tv-1396": the folder its pictures are in, under meta\tmdb.
    pub fn dir_name(&self) -> String {
        format!("{}-{}", self.kind.path(), self.id)
    }
}

/// A show's episode in ShowMeta's maps.
pub fn ep_key(season: u32, episode: u32) -> u32 {
    season.min(u32::MAX / SEASON - 1) * SEASON + episode.min(SEASON - 1)
}

/// The same back again.
pub fn season_and_episode(key: u32) -> (u32, u32) {
    (key / SEASON, key % SEASON)
}

/// Where a file's episode is on TMDB, (season, episode): the season its
/// name gives (S02E05), else its folder's (Season 2), else the first. TMDB
/// numbers each season from 1, so an episode numbered past its season's
/// count goes on into the next ones ("Show - 15" is S02E08 when season 1 has
/// 7; "Season 2\Show - 15" too). A name that gives a season means that one,
/// as long as TMDB has none after it: it can be an episode behind. Else
/// "S02E15" is that S02E08, too, and where others call one season what TMDB
/// has as several, "S01E063" is the first of season 2.
pub fn place(file_season: Option<u32>, folder_season: Option<u32>, number: u32, seasons: &[(u32, u32)]) -> (u32, u32) {
    let mut regular: Vec<(u32, u32)> = seasons.iter().copied().filter(|x| x.0 > 0).collect();
    regular.sort_unstable();
    match file_season.or(folder_season) {
        Some(s) => match seasons.iter().find(|x| x.0 == s).map(|x| x.1) {
            Some(count) if s > 0 && number > count && (file_season.is_none() || regular.last().is_some_and(|x| x.0 > s)) => {
                let before: u32 = regular.iter().filter(|x| x.0 < s).map(|x| x.1).sum();
                if number > before && number - before <= count {
                    return (s, number - before);
                }
                let mut n = number - count;
                for &(next, count) in regular.iter().filter(|x| x.0 > s && file_season.is_some()) {
                    if n <= count {
                        return (next, n);
                    }
                    n -= count;
                }
                (s, number)
            }
            _ => (s, number),
        },
        None => {
            let mut n = number;
            for &(s, count) in &regular {
                if n <= count {
                    return (s, n);
                }
                n -= count;
            }
            (regular.first().map_or(1, |x| x.0), number)
        }
    }
}

// ---------------------------------------------------------------- folders

/// What a library folder says about its film or show.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Folder {
    pub key: String,
    /// The name to search for ("" when the folder gives none), and the year
    /// its name gives.
    pub name: String,
    pub year: Option<i32>,
    /// Whose version it is, when its name says so: "The Office (UK)".
    pub country: Option<&'static str>,
    /// The season a season's folder holds.
    pub season: Option<u32>,
    /// Film or show, in the order to try: what the files say.
    pub kinds: Vec<Kind>,
    /// Each numbered file's (season its name gives, episode number).
    pub episodes: Vec<(Option<u32>, u32)>,
}

/// A library folder's name, year, season and files read for TMDB. `files`
/// are its videos with the episode number of each; `roots` the library
/// folders.
pub fn folder_of(key: &str, files: &[(String, Option<u32>)], roots: &[String]) -> Folder {
    let name_of = |p: &str| Path::new(p).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let is_root = |p: &str| roots.iter().any(|r| library::same_path(r, p));
    let own = name_of(key);
    let videos: Vec<&(String, Option<u32>)> = files.iter().filter(|(f, _)| !extra_file(f)).collect();
    let marked = videos.iter().any(|(f, _)| library::season_of(f).is_some() || library::explicit_episode(&stem(f)).is_some());
    let season = if is_root(key) { None } else { crate::series::season_named(&own) };
    let numbers: HashSet<u32> = videos.iter().filter_map(|(_, n)| *n).collect();
    let kinds = if marked || season.is_some() {
        vec![Kind::Tv]
    } else if numbers.len() >= 2 {
        // "Show 01", "Show 02" — or "Kill Bill Vol 1" and "Vol 2".
        vec![Kind::Tv, Kind::Movie]
    } else if videos.len() == 1 {
        vec![Kind::Movie]
    } else {
        vec![Kind::Movie, Kind::Tv]
    };
    // The name: the folder's; a season's or a kind's folder ("Season 2",
    // "Specials") gives the folder's above; a library folder itself, its one
    // file's (several films loose in it aren't one title).
    let from_files = || {
        let stems: Vec<String> = videos.iter().map(|(f, _)| stem(f)).collect();
        library::shared_show(stems.iter().map(String::as_str)).or(videos.first().map(|(f, _)| library::release_show_name(f))).unwrap_or_default()
    };
    let source = if is_root(key) {
        if videos.len() == 1 { stem(&videos[0].0) } else { String::new() }
    } else if crate::series::is_generic(&own) {
        match Path::new(key).parent().map(|p| p.to_string_lossy().into_owned()) {
            Some(p) if !p.is_empty() && !is_root(&p) && !crate::series::is_generic(&name_of(&p)) => name_of(&p),
            _ => from_files(),
        }
    } else {
        own
    };
    let (mut name, mut year) = title_year(crate::series::unnumbered(&source));
    let country = country(&source).0;
    // A folder named in release words alone: its files' name.
    if name.is_empty() && !is_root(key) && !videos.is_empty() {
        (name, year) = title_year(&from_files());
    }
    // A film's folder without its year ("The Odyssey"): the file's, when
    // the file names the same film.
    if year.is_none() && videos.len() == 1 && kinds == [Kind::Movie] {
        let (t, y) = title_year(&stem(&videos[0].0));
        if norm(&t) == norm(&name) {
            year = y;
        }
    }
    let episodes = videos.iter().filter_map(|(f, n)| n.map(|n| (library::season_of(f), n))).collect();
    Folder { key: key.to_string(), name, year, country, season, kinds, episodes }
}

fn stem(file: &str) -> String {
    Path::new(file).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| file.to_string())
}

/// A sample or a trailer beside the film: not what the folder is.
pub fn extra_file(file: &str) -> bool {
    let s = stem(file).to_lowercase();
    ["sample", "trailer", "featurette"].iter().any(|w| s.contains(w))
}

/// Release words: where a title ends in a release's name.
pub(crate) fn tag_word(w: &str) -> bool {
    const TAGS: &[&str] = &[
        "4k", "8k", "uhd", "bluray", "blu-ray", "bdrip", "brrip", "bdremux", "remux", "webrip", "web-rip", "web-dl", "webdl", "hdtv", "pdtv", "dvdrip", "dvdscr",
        "hdrip", "x264", "x265", "h264", "h265", "hevc", "avc", "xvid", "divx", "av1", "vp9", "10bit", "10-bit", "8bit", "hdr", "hdr10", "hdr10plus", "dovi",
        "dv", "sdr", "atmos", "truehd", "dts", "dts-hd", "dtshd", "dts-x", "ac3", "eac3", "aac", "ddp", "ddp5", "dd5", "dd2", "flac", "opus", "extended",
        "unrated", "uncut", "remastered", "proper", "repack", "rerip", "internal", "limited", "imax", "multi", "dual", "dubbed", "subbed", "multisub",
        "complete", "season", "nf", "amzn", "dsnp", "hmax", "atvp", "pcok",
    ];
    let w = w.to_lowercase();
    if TAGS.contains(&w.as_str()) {
        return true;
    }
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    // 1080p, 2160p
    if w.len() >= 4 && w.ends_with('p') && digits(&w[..w.len() - 1]) {
        return true;
    }
    // S01, S1, S01E05
    if let Some(r) = w.strip_prefix('s') {
        let (s, e) = r.split_once('e').unwrap_or((r, ""));
        if digits(s) && s.len() <= 2 && (e.is_empty() || digits(e)) {
            return true;
        }
    }
    // x265-GROUP
    w.split_once('-').is_some_and(|(head, _)| TAGS.contains(&head))
}

/// The title and year a folder's or file's name gives, release words aside:
/// "The.Odyssey.2026.2160p.UHD.BDRip" -> ("The Odyssey", 2026), "Blade
/// Runner 2049 (2017)" -> ("Blade Runner 2049", 2017),
/// "Breaking.Bad.S01.1080p" -> ("Breaking Bad", None). A title that is a
/// year keeps it ("1917.2019.1080p" -> "1917"), and a group's name in
/// brackets before it goes ("[Group] Title").
pub fn title_year(name: &str) -> (String, Option<i32>) {
    let this_year: i32 = tmdb::today().get(..4).and_then(|y| y.parse().ok()).unwrap_or(2026);
    // Words, and whether each is in brackets.
    let mut words: Vec<(String, bool)> = Vec::new();
    let mut depth = 0i32;
    let mut cur = String::new();
    for c in name.chars().chain(std::iter::once(' ')) {
        if matches!(c, '[' | '(' | '{' | ']' | ')' | '}' | '.' | '_' | ' ' | ',') {
            let w = cur.trim_matches('-');
            if !w.is_empty() {
                words.push((w.to_string(), depth > 0));
            }
            cur.clear();
            match c {
                '[' | '(' | '{' => depth += 1,
                ']' | ')' | '}' => depth = (depth - 1).max(0),
                _ => {}
            }
        } else {
            cur.push(c);
        }
    }
    let start = words.iter().position(|(_, br)| !br).unwrap_or(words.len());
    let words = &words[start..];
    let year_of = |w: &str| -> Option<i32> {
        (w.len() == 4 && w.bytes().all(|b| b.is_ascii_digit())).then(|| w.parse().ok()).flatten().filter(|y| (1900..=this_year + 2).contains(y))
    };
    let mut end = words.len();
    let mut year: Option<(usize, i32)> = None;
    for (i, (w, br)) in words.iter().enumerate().skip(1) {
        if let Some(y) = year_of(w) {
            year = Some((i, y));
        } else if *br || tag_word(w) {
            end = i;
            break;
        }
    }
    let upto = year.map_or(end, |(i, _)| i);
    let title = words[..upto].iter().map(|(w, _)| w.as_str()).collect::<Vec<_>>().join(" ");
    (title, year.map(|(_, y)| y))
}

// ---------------------------------------------------------------- matching

/// A title as compared: lowercase, accents and apostrophes off, "&" as
/// "and", other marks as spaces.
pub(crate) fn norm(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars().flat_map(char::to_lowercase) {
        let c = match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' => 'a',
            'ç' | 'č' => 'c',
            'è' | 'é' | 'ê' | 'ë' | 'ē' => 'e',
            'ì' | 'í' | 'î' | 'ï' | 'ī' => 'i',
            'ñ' => 'n',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' => 'o',
            'ù' | 'ú' | 'û' | 'ü' | 'ū' => 'u',
            'ý' | 'ÿ' => 'y',
            'š' => 's',
            'ž' => 'z',
            c => c,
        };
        match c {
            '&' => out.push_str(" and "),
            '\'' | '’' | '`' => {}
            // "Saiki Kusuo no Ψ-nan".
            'ψ' => out.push_str("psi"),
            c if c.is_alphanumeric() => out.push(c),
            _ => out.push(' '),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The same title: equal, or equal without a leading "the" or the spaces
/// ("Spiderman", "Spider-Man").
pub(crate) fn same(a: &str, b: &str) -> bool {
    let strip = |s: &str| s.strip_prefix("the ").unwrap_or(s).replace(' ', "");
    !a.is_empty() && !b.is_empty() && (a == b || strip(a) == strip(b))
}

/// Titles mostly alike: three in five of their words the same ("Harry
/// Potter and the Sorcerer's Stone", "...Philosopher's Stone").
fn alike(a: &str, b: &str) -> bool {
    let x: HashSet<&str> = a.split(' ').filter(|w| !w.is_empty()).collect();
    let y: HashSet<&str> = b.split(' ').filter(|w| !w.is_empty()).collect();
    let all = x.union(&y).count();
    all > 0 && x.intersection(&y).count() * 5 >= all * 3
}

/// What a title is without its subtitle: "Code Geass: Lelouch of the
/// Rebellion" -> "Code Geass", "Birdman or (The Unexpected Virtue of
/// Ignorance)" -> "Birdman".
fn before_subtitle(t: &str) -> Option<String> {
    let end = [": ", " - ", " – ", " ("].iter().filter_map(|m| t.find(m)).min()?;
    let main = norm(&t[..end]);
    Some(main.strip_suffix(" or").map(str::to_string).unwrap_or(main))
}

/// "The Office (UK)", "The.Office.US": whose version a name means, the way
/// TMDB has it ("GB"), and the name without that when it's a word of it.
fn country(name: &str) -> (Option<&'static str>, Option<&str>) {
    const TAGS: [(&str, &str); 10] = [("US", "US"), ("USA", "US"), ("UK", "GB"), ("GB", "GB"), ("AU", "AU"), ("CA", "CA"), ("NZ", "NZ"), ("IE", "IE"), ("JP", "JP"), ("KR", "KR")];
    let of = |w: &str| TAGS.iter().find(|t| t.0 == w).map(|t| t.1);
    if let Some(c) = name.split(['(', '[']).skip(1).find_map(|x| of(x.split([')', ']']).next()?.trim())) {
        return (Some(c), None);
    }
    match name.trim().rsplit_once(' ') {
        Some((rest, last)) if of(last).is_some() => (of(last), Some(rest)),
        _ => (None, None),
    }
}

/// The result a folder's name and year point to (its place in `results`):
/// its title or original title is the name and, when the name gives a year,
/// it came out then or a year either side. `strict` (films): the year must
/// fit; a show's folder often gives its season's year, so a show's title
/// alone will do. A title only like the name needs the year to fit; one that
/// is the name and a subtitle comes after those that are the name alone.
/// TMDB knows titles by other names, too, that its answers don't show: its
/// first one counts when the year is right, and a show that's its only one.
/// Of equals, the `country`'s, then TMDB's order (its relevance) decides. A
/// title hardly anyone knows doesn't stand in a well-known one's way.
pub fn pick(results: &[Title], name: &str, year: Option<i32>, strict: bool, country: Option<&str>) -> Option<usize> {
    let n = norm(name);
    if n.is_empty() {
        return None;
    }
    let year_ok = |t: &Title| matches!((year, t.year()), (Some(y), Some(ty)) if (ty - y).abs() <= 1);
    let sub = |t: &Title| [&t.name, &t.original].iter().filter_map(|x| before_subtitle(x)).any(|x| same(&x, &n));
    let known = results.iter().any(|t| t.votes > 1000 && year_ok(t) && sub(t));
    let score = |i: usize, t: &Title| -> Option<u8> {
        let names = [norm(&t.name), norm(&t.original)];
        let exact = names.iter().any(|x| same(x, &n));
        let near = names.iter().any(|x| alike(x, &n));
        let words: Vec<&str> = n.split(' ').collect();
        let most = words.iter().filter(|w| names.iter().any(|x| x.split(' ').any(|y| y == **w))).count() * 5 >= words.len() * 3;
        let (year_ok, sub) = (year_ok(t), sub(t));
        match (exact, year) {
            (true, Some(_)) if known && t.votes < 20 => Some(1),
            (true, None) => Some(4),
            (true, Some(_)) if year_ok => Some(5),
            (true, Some(_)) if !strict => Some(3),
            (false, Some(_)) if (near || sub) && year_ok => Some(4),
            (false, None) if sub => Some(2),
            (false, Some(_)) if i == 0 && year == t.year() => Some(1),
            (false, None) if results.len() == 1 && !strict && most => Some(1),
            _ => None,
        }
    };
    let from = |t: &Title| country.is_some_and(|c| t.countries.iter().any(|x| x == c));
    results.iter().enumerate().filter_map(|(i, t)| score(i, t).map(|s| (from(t), s, Reverse(i)))).max().map(|x| x.2.0)
}

pub(crate) fn search_path(kind: Kind, query: &str, year: Option<i32>) -> String {
    let mut p = format!("search/{}?query={}&include_adult=false&language=en-US&page=1", kind.path(), search::encode(query));
    if let (Kind::Movie, Some(y)) = (kind, year) {
        p.push_str(&format!("&year={y}"));
    }
    p
}

pub(crate) fn results(v: &Value, kind: Kind) -> Vec<Title> {
    v.get("results").and_then(Value::as_array).map(|a| a.iter().filter_map(|x| Title::from_json(kind, x)).collect()).unwrap_or_default()
}

pub(crate) type Get<'a> = &'a dyn Fn(&str) -> Result<Value, String>;
pub(crate) type Download<'a> = &'a dyn Fn(&str, &Path) -> bool;

/// The film or show a folder is, by its name: the name with its year (films),
/// the name alone, then the name with the year as part of it ("Space
/// 1999"). None when nothing TMDB has is it.
fn find(get: Get, f: &Folder) -> Result<Option<Id>, String> {
    if f.name.trim().is_empty() {
        return Ok(None);
    }
    let whole = f.year.map(|y| format!("{} {y}", f.name));
    let (tagged, plain) = country(&f.name);
    let from = f.country.or(tagged);
    for &kind in &f.kinds {
        // (search for, by year, pick by year)
        let mut tries: Vec<(&str, Option<i32>, Option<i32>)> = Vec::new();
        if kind == Kind::Movie && f.year.is_some() {
            tries.push((&f.name, f.year, f.year));
        }
        tries.push((&f.name, None, f.year));
        if let Some(p) = plain {
            tries.push((p, None, f.year));
        }
        if let Some(w) = &whole {
            tries.push((w, None, None));
        }
        for (q, by, want) in tries {
            let found = results(&get(&search_path(kind, q, by))?, kind);
            if let Some(i) = pick(&found, q, want, kind == Kind::Movie, from) {
                return Ok(Some(found[i].id));
            }
        }
    }
    Ok(None)
}

/// Fix match's search: films and shows by name, the ones titled so first,
/// then the more popular.
fn search_both(get: Get, query: &str) -> Result<Vec<Value>, String> {
    let n = norm(query);
    let mut found: Vec<(bool, f64, Value)> = Vec::new();
    let mut error = None;
    for kind in [Kind::Movie, Kind::Tv] {
        match get(&search_path(kind, query, None)) {
            Ok(v) => {
                for item in v.get("results").and_then(Value::as_array).into_iter().flatten() {
                    let Some(t) = Title::from_json(kind, item) else { continue };
                    let titled = same(&norm(&t.name), &n) || same(&norm(&t.original), &n);
                    let popular = item.get("popularity").and_then(Value::as_f64).unwrap_or(0.0);
                    found.push((titled, popular, summary(&t)));
                }
            }
            Err(e) => error = Some(e),
        }
    }
    if let Some(e) = error.filter(|_| found.is_empty()) {
        return Err(e);
    }
    found.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.total_cmp(&a.1)));
    Ok(found.into_iter().take(12).map(|x| x.2).collect())
}

/// One search result for Fix match (the shape AniList's results have).
fn summary(t: &Title) -> Value {
    json!({
        "id": t.id.id,
        "kind": t.id.kind.path(),
        "title": t.name,
        "romaji": if norm(&t.original) != norm(&t.name) { t.original.as_str() } else { "" },
        "year": t.year(),
        "format": t.id.kind.label(),
        "cover": tmdb::image(&t.poster, COVER_SMALL),
    })
}

/// How long ago a file was written (seconds); None without one.
pub(crate) fn age(path: &Path, now: u64) -> Option<u64> {
    let t = std::fs::metadata(path).ok()?.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs();
    Some(now.saturating_sub(t))
}

/// A title read for a folder: its page, the seasons the folder's files are
/// in (a show), and their pictures, saved under `cache_dir`\tmdb.
#[allow(clippy::too_many_arguments)]
fn build(get: Get, download: Download, cache_dir: &Path, f: &Folder, id: Id, query: &str, manual: bool, now: u64) -> Result<ShowMeta, String> {
    let v = get(&tmdb::paths(&tmdb::Request::Title(id), "")[0])?;
    let t = Title::from_details(id.kind, &v).ok_or_else(|| "TMDB sent a page VRV can't read.".to_string())?;
    let mut r = TmdbRef { kind: id.kind, id: id.id, imdb: t.imdb.clone(), ..Default::default() };
    let rel = format!("tmdb/{}", r.dir_name());
    let dir = cache_dir.join("tmdb").join(r.dir_name());
    let _ = std::fs::create_dir_all(&dir);
    let picture = |path: &str, size: &str, name: &str| -> Option<String> {
        let url = tmdb::image(path, size);
        if url.is_empty() {
            return None;
        }
        let ext = if path.to_ascii_lowercase().ends_with(".png") { "png" } else { "jpg" };
        let file = format!("{name}.{ext}");
        let at = dir.join(&file);
        (age(&at, now).is_some_and(|a| a < PICTURES_FRESH) || download(&url, &at)).then(|| format!("{rel}/{file}"))
    };
    let mut m = ShowMeta {
        source: Source::Tmdb,
        query: query.to_string(),
        manual,
        fetched: now,
        title: t.name.clone(),
        romaji: if norm(&t.original) != norm(&t.name) { t.original.clone() } else { String::new() },
        description: t.overview.clone(),
        genres: t.genres.clone(),
        year: t.year().map(i64::from),
        format: match id.kind {
            Kind::Movie => "MOVIE",
            Kind::Tv => "TV",
        }
        .into(),
        score: t.score.map(|s| (s * 10.0).round() as i64),
        cover: picture(&t.poster, POSTER, "poster"),
        banner: picture(&t.backdrop, tmdb::BACKDROP, "backdrop"),
        details_checked: true,
        ..Default::default()
    };
    match id.kind {
        Kind::Movie => m.length_min = t.runtime,
        Kind::Tv => {
            r.season = f.season;
            r.seasons = t.seasons.iter().map(|s| (s.number, s.episodes)).collect();
            let placed: Vec<(u32, u32)> = f.episodes.iter().map(|&(s, n)| place(s, f.season, n, &r.seasons)).collect();
            let mut seasons: BTreeSet<u32> = placed.iter().map(|p| p.0).collect();
            if seasons.is_empty() {
                seasons.extend(f.season);
            }
            let have: HashSet<(u32, u32)> = placed.iter().copied().collect();
            let mut total = 0;
            for s in seasons {
                // A season TMDB doesn't list: its files keep their own names.
                let Some(count) = r.seasons.iter().find(|x| x.0 == s).map(|x| x.1) else { continue };
                let sv = match get(&tmdb::paths(&tmdb::Request::Season(id.id, s), "")[0]) {
                    Ok(v) => v,
                    Err(e) if e == tmdb::NOT_THERE => continue,
                    Err(e) => return Err(e),
                };
                total += count;
                for e in tmdb::episodes_from(&sv) {
                    let k = ep_key(s, e.number);
                    let real = crate::names::real_title(&e.name);
                    if real {
                        m.episode_titles.insert(k, e.name.clone());
                    }
                    // Stills only for the episodes there are files of.
                    if let Some(p) = have.contains(&(s, e.number)).then(|| picture(&e.still, tmdb::STILL, &format!("s{s}e{}", e.number))).flatten() {
                        m.episode_thumbs.insert(k, p);
                    }
                    m.episode_info.insert(
                        k,
                        EpisodeInfo { title: if real { e.name } else { String::new() }, aired: e.date, length_min: e.runtime, synopsis: e.overview, ..Default::default() },
                    );
                }
            }
            m.episodes = (total > 0).then_some(i64::from(total));
            r.asked = placed.iter().map(|&(s, e)| ep_key(s, e)).collect();
        }
    }
    m.tmdb = Some(r);
    Ok(m)
}

// ---------------------------------------------------------------- what to do

/// What a show in a Films and TV folder needs from TMDB.
#[derive(Clone, Debug, PartialEq)]
pub enum Want {
    /// Find it by its name.
    Lookup,
    /// Read its match again: old, or files past what was read.
    Fetch { id: Id, manual: bool, query: String },
}

/// What a show whose info comes from TMDB needs, given what's saved (`m`):
/// a lookup when it has none, or AniList's (its folder was an anime one),
/// or a search found nothing a day ago; its match read again when that's a
/// month old or files came past it. Your Fix match pick is only read again;
/// your "none of these" stays.
pub fn wanted(m: Option<&ShowMeta>, f: &Folder, now: u64) -> Option<Want> {
    let named = !f.name.trim().is_empty();
    let stale = |m: &ShowMeta, r: &TmdbRef| {
        now.saturating_sub(m.fetched) > REFRESH
            || (r.kind == Kind::Tv && f.episodes.iter().any(|&(s, n)| {
                let (s, e) = place(s, f.season, n, &r.seasons);
                !r.asked.contains(&ep_key(s, e))
            }))
    };
    match m {
        None => named.then_some(Want::Lookup),
        Some(m) if m.manual => match &m.tmdb {
            Some(r) if m.source == Source::Tmdb && !m.not_found && stale(m, r) => Some(Want::Fetch { id: r.tmdb_id(), manual: true, query: m.query.clone() }),
            _ => None,
        },
        Some(m) if m.source != Source::Tmdb => named.then_some(Want::Lookup),
        Some(m) if m.not_found => (named && now.saturating_sub(m.fetched) > NOT_FOUND_RETRY).then_some(Want::Lookup),
        Some(m) => match &m.tmdb {
            Some(r) => stale(m, r).then(|| Want::Fetch { id: r.tmdb_id(), manual: false, query: m.query.clone() }),
            None => named.then_some(Want::Lookup),
        },
    }
}

/// Deletes TMDB info and pictures older than PURGE (TMDB's terms: six months
/// at most) and pictures no show has any more. A match whose info goes keeps
/// its id, so it's read again. True when metadata.json changed.
pub fn purge(store: &mut MetaStore, now: u64) -> bool {
    let mut changed = false;
    for m in store.shows.values_mut() {
        // (fetched 0: cleared already, waiting to be read again.)
        if m.source != Source::Tmdb || m.not_found || m.tmdb.is_none() || m.fetched == 0 || now.saturating_sub(m.fetched) <= PURGE {
            continue;
        }
        let tmdb = m.tmdb.take().map(|r| TmdbRef { kind: r.kind, id: r.id, season: r.season, ..Default::default() });
        *m = ShowMeta { source: Source::Tmdb, query: std::mem::take(&mut m.query), manual: m.manual, picked: m.picked, fetched: 0, tmdb, ..Default::default() };
        changed = true;
    }
    let used: HashSet<String> = store.shows.values().filter_map(|m| m.tmdb.as_ref()).map(TmdbRef::dir_name).collect();
    let root = store.cache_dir.join("tmdb");
    for d in std::fs::read_dir(&root).into_iter().flatten().flatten() {
        let path = d.path();
        let name = d.file_name().to_string_lossy().into_owned();
        // A folder written in the last day may be a title being read now.
        if !used.contains(&name) && age(&path, now).is_none_or(|a| a > DAY) {
            let _ = std::fs::remove_dir_all(&path);
            continue;
        }
        for f in std::fs::read_dir(&path).into_iter().flatten().flatten() {
            if age(&f.path(), now).is_none_or(|a| a > PURGE) {
                let _ = std::fs::remove_file(f.path());
            }
        }
    }
    tmdb_names::purge(store, now) || changed
}

// ---------------------------------------------------------------- the worker

pub enum Job {
    /// Find a folder's film or show by its name, then read it.
    Lookup { folder: Folder, auth: Auth },
    /// Read a title for a folder: your Fix match pick, or its match again.
    Fetch { folder: Folder, id: Id, manual: bool, query: String, auth: Auth },
    /// What an AniList entry's episodes lack (tmdb_names.rs).
    Names { ask: Box<tmdb_names::Ask>, auth: Auth },
    /// Fix match's search: films and shows by name.
    Search { query: String, auth: Auth },
}

impl Job {
    /// You asked for it: ahead of the library's own lookups.
    fn urgent(&self) -> bool {
        matches!(self, Job::Search { .. } | Job::Fetch { manual: true, .. })
    }
}

/// TMDB's client for the library, its requests GAP apart.
struct Client {
    agent: ureq::Agent,
    last: Cell<Option<Instant>>,
}

impl Client {
    fn new() -> Client {
        Client { agent: ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(10)).timeout(Duration::from_secs(20)).user_agent(USER_AGENT).build(), last: Cell::new(None) }
    }

    fn wait(&self) {
        if let Some(gone) = self.last.get().map(|t| t.elapsed()).filter(|g| *g < GAP) {
            std::thread::sleep(GAP - gone);
        }
        self.last.set(Some(Instant::now()));
    }

    fn get(&self, auth: &Auth, path: &str) -> Result<Value, String> {
        self.wait();
        tmdb::get(&self.agent, auth, path)
    }

    fn download(&self, url: &str, path: &Path) -> bool {
        self.wait();
        crate::meta::download(&self.agent, url, path)
    }
}

/// The library's TMDB lookups, on a thread of their own (Discover's requests
/// don't wait behind them); what you ask for in Fix match goes first. What
/// anime episodes lack has another: a long show's pictures take a while.
pub fn spawn_worker(cache_dir: PathBuf, notify: impl Fn(MetaEvent) + Send + Sync + 'static) -> Sender<Job> {
    let (tx, rx) = channel::<Job>();
    let (names_tx, names_rx) = channel::<(tmdb_names::Ask, Auth)>();
    let notify = std::sync::Arc::new(notify);
    std::thread::Builder::new()
        .name("vrv-tmdb-names".into())
        .spawn({
            let (cache_dir, notify) = (cache_dir.clone(), notify.clone());
            move || {
                let client = Client::new();
                tmdb_names::work(&names_rx, &|auth, p| client.get(auth, p), &|url, path| client.download(url, path), &cache_dir, &|e| notify(e), &crate::app::tlog);
            }
        })
        .expect("tmdb names worker");
    std::thread::Builder::new()
        .name("vrv-tmdb-library".into())
        .spawn(move || {
            let client = Client::new();
            let download = |url: &str, path: &Path| client.download(url, path);
            let mut queue: VecDeque<Job> = VecDeque::new();
            loop {
                queue.extend(rx.try_iter());
                if queue.is_empty() {
                    match rx.recv() {
                        Ok(j) => queue.push_back(j),
                        Err(_) => break,
                    }
                }
                // Only the newest search is still on screen.
                if let Some(newest) = queue.iter().rposition(|j| matches!(j, Job::Search { .. })) {
                    let mut i = 0;
                    queue.retain(|j| {
                        let keep = i == newest || !matches!(j, Job::Search { .. });
                        i += 1;
                        keep
                    });
                }
                let at = queue.iter().position(Job::urgent).unwrap_or(0);
                let Some(job) = queue.remove(at) else { continue };
                let started = Instant::now();
                let now = library::now();
                match job {
                    Job::Search { query, auth } => {
                        let get = |p: &str| client.get(&auth, p);
                        match search_both(&get, &query) {
                            Ok(results) => notify(MetaEvent::SearchResults { results, source: Source::Tmdb }),
                            Err(error) => notify(MetaEvent::Failed { key: None, error }),
                        }
                    }
                    Job::Lookup { folder, auth } => {
                        let get = |p: &str| client.get(&auth, p);
                        let key = folder.key.clone();
                        let r = find(&get, &folder).and_then(|id| match id {
                            Some(id) => build(&get, &download, &cache_dir, &folder, id, &folder.name, false, now),
                            None => Ok(ShowMeta { source: Source::Tmdb, query: folder.name.clone(), not_found: true, fetched: now, ..Default::default() }),
                        });
                        crate::app::tlog(&format!("tmdb library: lookup {:?} took {} ms", folder.name, started.elapsed().as_millis()));
                        match r {
                            Ok(meta) => notify(MetaEvent::Updated { key, meta }),
                            Err(error) => notify(MetaEvent::Failed { key: Some(key), error }),
                        }
                    }
                    Job::Names { ask, auth } => {
                        let _ = names_tx.send((*ask, auth));
                    }
                    Job::Fetch { folder, id, manual, query, auth } => {
                        let get = |p: &str| client.get(&auth, p);
                        let key = folder.key.clone();
                        let r = build(&get, &download, &cache_dir, &folder, id, &query, manual, now);
                        crate::app::tlog(&format!("tmdb library: {} took {} ms", id.key(), started.elapsed().as_millis()));
                        match r {
                            Ok(meta) => notify(MetaEvent::Updated { key, meta }),
                            Err(error) => notify(MetaEvent::Failed { key: Some(key), error }),
                        }
                    }
                }
            }
        })
        .expect("tmdb library worker");
    tx
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn titles_and_years_from_release_names() {
        let ty = |s: &str| {
            let (t, y) = title_year(s);
            (t, y)
        };
        assert_eq!(ty("The Odyssey 2026 2160p UHD BDRip HEVC 10bit HDR DTS-HD.MA.5.1 MUSHR00M"), ("The Odyssey".into(), Some(2026)));
        assert_eq!(ty("The.Odyssey.2026.2160p.UHD.BDRip.HEVC.10bit.HDR.DTS-HD.MA.5.1-MUSHR00M"), ("The Odyssey".into(), Some(2026)));
        assert_eq!(ty("Blade Runner 2049 (2017)"), ("Blade Runner 2049".into(), Some(2017)));
        assert_eq!(ty("Blade.Runner.2049.2017.1080p.BluRay.x264"), ("Blade Runner 2049".into(), Some(2017)));
        assert_eq!(ty("2001 A Space Odyssey (1968)"), ("2001 A Space Odyssey".into(), Some(1968)));
        assert_eq!(ty("1917.2019.1080p.WEB-DL"), ("1917".into(), Some(2019)));
        assert_eq!(ty("Breaking.Bad.S01.1080p.BluRay.x265-RARBG"), ("Breaking Bad".into(), None));
        assert_eq!(ty("Breaking Bad (2008) Season 1"), ("Breaking Bad".into(), Some(2008)));
        assert_eq!(ty("[Group] Dune Part Two (2024) [2160p]"), ("Dune Part Two".into(), Some(2024)));
        assert_eq!(ty("Mission Impossible - Dead Reckoning Part One (2023)"), ("Mission Impossible Dead Reckoning Part One".into(), Some(2023)));
        assert_eq!(ty("Spider-Man.No.Way.Home.2021.IMAX.2160p"), ("Spider-Man No Way Home".into(), Some(2021)));
        assert_eq!(ty("Ocean's Eleven"), ("Ocean's Eleven".into(), None));
        assert_eq!(ty("Charlotte's Web 2006"), ("Charlotte's Web".into(), Some(2006)));
        assert_eq!(ty("Space 1999"), ("Space".into(), Some(1999)));
        assert_eq!(ty("Star Wars Episode IV A New Hope 1977"), ("Star Wars Episode IV A New Hope".into(), Some(1977)));
        assert_eq!(ty("Dual 2022 1080p"), ("Dual".into(), Some(2022)));
        assert_eq!(ty("Movie.2019.Extended.Cut.1080p"), ("Movie".into(), Some(2019)));
        assert_eq!(ty(""), (String::new(), None));
    }

    #[test]
    fn release_words() {
        for w in ["1080p", "2160p", "S01", "s1", "S01E05", "x265-RARBG", "WEB-DL", "BluRay", "HEVC", "10bit"] {
            assert!(tag_word(w), "{w}");
        }
        for w in ["Se7en", "Seven", "Sex", "Web", "Episode", "Part", "Odyssey", "S"] {
            assert!(!tag_word(w), "{w}");
        }
    }

    fn files(names: &[&str]) -> Vec<(String, Option<u32>)> {
        names.iter().map(|n| (n.to_string(), library::episode_number(&stem(n)))).collect()
    }

    #[test]
    fn folders_read_for_tmdb() {
        let roots = vec!["F:\\Movies".to_string(), "F:\\TV".to_string()];
        // The user's own film folder (its name, as it is on disk).
        let f = folder_of(
            "F:\\Movies\\The Odyssey",
            &files(&["F:\\Movies\\The Odyssey\\The Odyssey 2026 2160p UHD BDRip HEVC 10bit HDR DTS-HD.MA.5.1 MUSHR00M.mkv"]),
            &roots,
        );
        assert_eq!((f.name.as_str(), f.year, f.season, f.kinds.as_slice()), ("The Odyssey", Some(2026), None, &[Kind::Movie][..]));
        // A film and its sample: still a film.
        let f = folder_of(
            "F:\\Movies\\Apollo 13 (1995)",
            &files(&["F:\\Movies\\Apollo 13 (1995)\\Apollo.13.1995.1080p.BluRay.mkv", "F:\\Movies\\Apollo 13 (1995)\\apollo.13.1995.sample.mkv"]),
            &roots,
        );
        assert_eq!((f.name.as_str(), f.year, f.kinds.as_slice()), ("Apollo 13", Some(1995), &[Kind::Movie][..]));
        // A season's folder right in the library: its files name the show,
        // with the episodes' titles in front.
        let f = folder_of("F:\\TV\\Season 1", &files(&["F:\\TV\\Season 1\\Pilot - Breaking Bad - S01E01.mkv", "F:\\TV\\Season 1\\Cat's in the Bag... - Breaking Bad - S01E02.mkv"]), &roots);
        assert_eq!((f.name.as_str(), f.season, f.episodes.len()), ("Breaking Bad", Some(1), 2));
        // A season's release.
        let f = folder_of(
            "F:\\TV\\Breaking.Bad.S01.1080p.BluRay.x265-RARBG",
            &files(&["F:\\TV\\Breaking.Bad.S01.1080p.BluRay.x265-RARBG\\Breaking.Bad.S01E01.1080p.mkv", "F:\\TV\\Breaking.Bad.S01.1080p.BluRay.x265-RARBG\\Breaking.Bad.S01E02.1080p.mkv"]),
            &roots,
        );
        assert_eq!((f.name.as_str(), f.season, f.kinds.as_slice()), ("Breaking Bad", Some(1), &[Kind::Tv][..]));
        assert_eq!(f.episodes, vec![(Some(1), 1), (Some(1), 2)]);
        // "Season 2" takes the show's name from the folder above.
        let f = folder_of("F:\\TV\\Breaking Bad (2008)\\Season 2", &files(&["F:\\TV\\Breaking Bad (2008)\\Season 2\\Breaking Bad - 01.mkv"]), &roots);
        assert_eq!((f.name.as_str(), f.year, f.season, f.kinds.as_slice()), ("Breaking Bad", Some(2008), Some(2), &[Kind::Tv][..]));
        assert_eq!(f.episodes, vec![(None, 1)]);
        // A season's folder right in a library folder: the files' name.
        let f = folder_of("F:\\TV\\Season 1", &files(&["F:\\TV\\Season 1\\Severance.S01E01.mkv"]), &roots);
        assert_eq!((f.name.as_str(), f.season), ("Severance", Some(1)));
        // One film loose in a library folder: its file's name; several: none.
        let f = folder_of("F:\\Movies", &files(&["F:\\Movies\\The.Matrix.1999.1080p.mkv"]), &roots);
        assert_eq!((f.name.as_str(), f.year), ("The Matrix", Some(1999)));
        let f = folder_of("F:\\Movies", &files(&["F:\\Movies\\The.Matrix.1999.1080p.mkv", "F:\\Movies\\Heat.1995.1080p.mkv"]), &roots);
        assert_eq!(f.name, "");
        assert_eq!(wanted(None, &f, 0), None);
    }

    #[test]
    fn episodes_find_their_season() {
        let seasons = [(0, 3), (1, 7), (2, 13), (3, 13)];
        assert_eq!(place(Some(2), None, 5, &seasons), (2, 5));
        assert_eq!(place(None, Some(2), 5, &seasons), (2, 5));
        assert_eq!(place(None, None, 5, &seasons), (1, 5));
        // Numbered on from season 1.
        assert_eq!(place(None, None, 8, &seasons), (2, 1));
        assert_eq!(place(None, None, 20, &seasons), (2, 13));
        assert_eq!(place(None, None, 21, &seasons), (3, 1));
        assert_eq!(place(None, Some(2), 15, &seasons), (2, 8));
        // The same with a season in the file's name, when that one is over...
        assert_eq!([(1, 8), (2, 15), (1, 21), (1, 99)].map(|(s, n)| place(Some(s), None, n, &seasons)), [(2, 1), (2, 8), (3, 1), (1, 99)]);
        // ... and not while TMDB may be behind, nor for specials.
        assert_eq!([(3, 22), (0, 99), (7, 2)].map(|(s, n)| place(Some(s), None, n, &seasons)), [(3, 22), (0, 99), (7, 2)]);
        // Past every season, or seasons not known yet: as numbered.
        assert_eq!(place(None, None, 99, &seasons), (1, 99));
        assert_eq!(place(None, None, 9, &[]), (1, 9));
        assert_eq!(ep_key(2, 5), 200_005);
        let r = TmdbRef { kind: Kind::Tv, id: 1396, season: None, seasons: seasons.to_vec(), ..Default::default() };
        assert_eq!(r.key_of("Breaking.Bad.S02E05.mkv", Some(5)), Some(200_005));
        assert_eq!(r.key_of("Breaking Bad - 08.mkv", Some(8)), Some(200_001));
        assert_eq!(TmdbRef { kind: Kind::Movie, ..r.clone() }.key_of("x.mkv", Some(3)), Some(3));
    }

    fn title(kind: Kind, id: i64, name: &str, original: &str, date: &str) -> Title {
        Title { id: Id { kind, id }, name: name.into(), original: original.into(), date: date.into(), ..Default::default() }
    }

    #[test]
    fn picks_the_title_the_name_and_year_say() {
        let m = |id, name: &str, date: &str| title(Kind::Movie, id, name, name, date);
        let dunes = [m(1, "Dune: Part Two", "2024-02-27"), m(2, "Dune", "1984-12-14"), m(3, "Dune", "2021-09-15")];
        assert_eq!(pick(&dunes, "Dune", Some(2021), true, None), Some(2));
        assert_eq!(pick(&dunes, "Dune", Some(1984), true, None), Some(1));
        // No year: TMDB's first of that title.
        assert_eq!(pick(&dunes, "Dune", None, true, None), Some(1));
        // A film's year a year off still fits; further off doesn't.
        assert_eq!(pick(&dunes, "Dune", Some(2022), true, None), Some(2));
        assert_eq!(pick(&dunes, "Dune", Some(2000), true, None), None);
        // A show's folder can give its season's year.
        let shows = [title(Kind::Tv, 1396, "Breaking Bad", "Breaking Bad", "2008-01-20")];
        assert_eq!(pick(&shows, "Breaking Bad", Some(2012), false, None), Some(0));
        assert_eq!(pick(&shows, "Breaking Good", None, false, None), None);
        // Punctuation, "&", accents, a leading "The".
        let more = [
            m(10, "Mission: Impossible - Dead Reckoning Part One", "2023-07-08"),
            m(11, "Amélie", "2001-04-25"),
            m(12, "Fast & Furious", "2009-04-02"),
            m(13, "The Matrix", "1999-03-30"),
        ];
        assert_eq!(pick(&more, "Mission Impossible Dead Reckoning Part One", Some(2023), true, None), Some(0));
        assert_eq!(pick(&more, "Amelie", None, true, None), Some(1));
        assert_eq!(pick(&more, "Fast and Furious", Some(2009), true, None), Some(2));
        assert_eq!(pick(&more, "Matrix", Some(1999), true, None), Some(3));
        // Only like the name: the year has to say so.
        let hp = [m(671, "Harry Potter and the Philosopher's Stone", "2001-11-16")];
        assert_eq!(pick(&hp, "Harry Potter and the Sorcerer's Stone", Some(2001), true, None), Some(0));
        assert_eq!(pick(&hp, "Harry Potter and the Sorcerer's Stone", None, true, None), None);
        // An original title counts too.
        let anime = [title(Kind::Movie, 372058, "Your Name.", "君の名は。", "2016-08-26")];
        assert_eq!(pick(&anime, "Your Name", Some(2016), true, None), Some(0));
        // A show by its name without the subtitle; one whose name it is goes
        // first, and a film's year must fit all the same.
        let show = |id, name: &str, date: &str, from: &str| Title { id: Id { kind: Kind::Tv, id }, name: name.into(), original: name.into(), date: date.into(), countries: vec![from.into()], ..Default::default() };
        let geass = [show(1, "Code Geass: Lelouch of the Rebellion", "2006-10-05", "JP"), show(2, "Code Geass: Rozé of the Recapture", "2024-06-21", "JP")];
        assert_eq!(pick(&geass, "Code Geass", None, false, None), Some(0));
        assert_eq!(pick(&geass, "Code Geass", Some(2024), false, None), Some(1));
        assert_eq!(pick(&geass, "Code", None, false, None), None);
        let trek = [show(1, "Star Trek: The Next Generation", "1987-09-28", "US"), show(2, "Star Trek", "1966-09-08", "US")];
        assert_eq!(pick(&trek, "Star Trek", None, false, None), Some(1));
        // Whose version it is.
        let offices = [show(1, "The Office", "2005-03-24", "US"), show(2, "The Office", "2001-07-09", "GB")];
        assert_eq!((pick(&offices, "The Office", None, false, Some("GB")), pick(&offices, "The Office", None, false, None)), (Some(1), Some(0)));
        assert_eq!((country("The Office (UK)"), country("The Office US"), country("The Last of Us")), ((Some("GB"), None), (Some("US"), Some("The Office")), (None, None)));
        let film = |id, name: &str, date: &str, votes| Title { id: Id { kind: Kind::Movie, id }, name: name.into(), original: name.into(), date: date.into(), votes, ..Default::default() };
        let birds = [film(1, "Birdman", "2014-03-01", 2), film(2, "Birdman or (The Unexpected Virtue of Ignorance)", "2014-10-17", 13000)];
        assert_eq!((pick(&birds, "Birdman", Some(2014), true, None), pick(&birds[..1], "Birdman", Some(2014), true, None)), (Some(1), Some(0)));
        // By a name TMDB knows and doesn't show: its first with the year, or
        // the only show.
        let svu = [show(1, "Law & Order: Special Victims Unit", "1999-09-20", "US")];
        assert_eq!((pick(&svu, "Law and Order SVU", None, false, None), pick(&svu, "Law and Order SVU", Some(1999), false, None)), (Some(0), Some(0)));
        assert_eq!((pick(&svu, "Law and Order SVU", None, true, None), pick(&svu, "Law and Order SVU", Some(1990), true, None)), (None, None));
    }

    #[test]
    fn what_a_show_needs() {
        let f = Folder { key: "F:\\TV\\Show".into(), name: "Show".into(), kinds: vec![Kind::Tv], episodes: vec![(Some(1), 1), (Some(1), 2)], ..Default::default() };
        let now = 1_800_000_000;
        assert_eq!(wanted(None, &f, now), Some(Want::Lookup));
        let anilist_nothing = ShowMeta { not_found: true, fetched: now, ..Default::default() };
        assert_eq!(wanted(Some(&anilist_nothing), &f, now), Some(Want::Lookup));
        let tmdb_nothing = ShowMeta { source: Source::Tmdb, not_found: true, fetched: now - 3600, ..Default::default() };
        assert_eq!(wanted(Some(&tmdb_nothing), &f, now), None);
        assert_eq!(wanted(Some(&ShowMeta { fetched: now - 2 * DAY, ..tmdb_nothing.clone() }), &f, now), Some(Want::Lookup));
        let r = TmdbRef { kind: Kind::Tv, id: 7, seasons: vec![(1, 10)], asked: [ep_key(1, 1), ep_key(1, 2)].into(), ..Default::default() };
        let matched = ShowMeta { source: Source::Tmdb, query: "Show".into(), fetched: now - DAY, tmdb: Some(r.clone()), ..Default::default() };
        assert_eq!(wanted(Some(&matched), &f, now), None);
        // A new episode file, or a month gone: read again.
        let f3 = Folder { episodes: vec![(Some(1), 1), (Some(1), 2), (Some(1), 3)], ..f.clone() };
        let again = Some(Want::Fetch { id: Id { kind: Kind::Tv, id: 7 }, manual: false, query: "Show".into() });
        assert_eq!(wanted(Some(&matched), &f3, now), again);
        assert_eq!(wanted(Some(&ShowMeta { fetched: now - REFRESH - 1, ..matched.clone() }), &f, now), again);
        // Your pick is read again; your "none of these" stays.
        let mine = ShowMeta { manual: true, fetched: now - REFRESH - 1, ..matched.clone() };
        assert_eq!(wanted(Some(&mine), &f, now), Some(Want::Fetch { id: Id { kind: Kind::Tv, id: 7 }, manual: true, query: "Show".into() }));
        let none = ShowMeta { manual: true, not_found: true, source: Source::Tmdb, ..Default::default() };
        assert_eq!(wanted(Some(&none), &f, now), None);
        // An AniList pick of yours stays AniList's.
        let anilist_pick = ShowMeta { manual: true, id: Some(5), ..Default::default() };
        assert_eq!(wanted(Some(&anilist_pick), &f, now), None);
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("vrv-tmdb-meta-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A show read from TMDB's answers (no network): its season's episodes
    /// placed, pictures saved for the files there are, the rest left.
    #[test]
    fn builds_a_show_from_tmdb_answers() {
        let dir = scratch("build");
        let answers: BTreeMap<&str, Value> = [
            (
                "tv/1396?language=en-US&append_to_response=external_ids",
                json!({ "id": 1396, "name": "Breaking Bad", "original_name": "Breaking Bad", "first_air_date": "2008-01-20", "overview": "A teacher.",
                        "poster_path": "/p.jpg", "backdrop_path": "/b.jpg", "vote_average": 8.9, "vote_count": 100,
                        "genres": [{ "id": 18, "name": "Drama" }], "external_ids": { "imdb_id": "tt0903747" },
                        "seasons": [{ "season_number": 0, "episode_count": 9 }, { "season_number": 1, "episode_count": 7 }, { "season_number": 2, "episode_count": 13 }] }),
            ),
            (
                "tv/1396/season/1?language=en-US",
                json!({ "episodes": [
                    { "episode_number": 1, "name": "Pilot", "air_date": "2008-01-20", "still_path": "/e1.jpg", "runtime": 58, "overview": "Walt." },
                    { "episode_number": 2, "name": "Episode 2", "air_date": "2008-01-27", "still_path": "/e2.jpg", "runtime": 48, "overview": "" },
                    { "episode_number": 3, "name": "...And the Bag's in the River", "air_date": "2008-02-10", "still_path": "/e3.jpg", "runtime": 48, "overview": "" } ] }),
            ),
        ]
        .into();
        let asked = std::cell::RefCell::new(Vec::new());
        let get = |p: &str| {
            asked.borrow_mut().push(p.to_string());
            answers.get(p).cloned().ok_or_else(|| tmdb::NOT_THERE.to_string())
        };
        let fetched = std::cell::RefCell::new(Vec::new());
        let download = |url: &str, path: &Path| {
            fetched.borrow_mut().push(url.to_string());
            std::fs::write(path, b"picture").is_ok()
        };
        let f = Folder { key: "F:\\TV\\Breaking Bad\\Season 1".into(), name: "Breaking Bad".into(), season: Some(1), kinds: vec![Kind::Tv], episodes: vec![(None, 1), (None, 2)], ..Default::default() };
        let now = library::now();
        let m = build(&get, &download, &dir, &f, Id { kind: Kind::Tv, id: 1396 }, "Breaking Bad", false, now).unwrap();
        assert_eq!((m.title.as_str(), m.year, m.format.as_str(), m.score, m.episodes), ("Breaking Bad", Some(2008), "TV", Some(89), Some(7)));
        assert_eq!((m.source, m.genres.clone(), m.cover.as_deref(), m.banner.as_deref()), (Source::Tmdb, vec!["Drama".to_string()], Some("tmdb/tv-1396/poster.jpg"), Some("tmdb/tv-1396/backdrop.jpg")));
        let r = m.tmdb.clone().unwrap();
        assert_eq!((r.imdb.as_str(), r.season, r.asked.iter().copied().collect::<Vec<_>>()), ("tt0903747", Some(1), vec![ep_key(1, 1), ep_key(1, 2)]));
        // Only season 1 was read; "Episode 2" isn't a title.
        assert_eq!(asked.borrow().len(), 2);
        assert_eq!(m.episode_titles.get(&ep_key(1, 1)).map(String::as_str), Some("Pilot"));
        assert!(!m.episode_titles.contains_key(&ep_key(1, 2)));
        assert_eq!(m.episode_titles.get(&ep_key(1, 3)).map(String::as_str), Some("...And the Bag's in the River"));
        let i = &m.episode_info[&ep_key(1, 1)];
        assert_eq!((i.aired.as_str(), i.length_min, i.synopsis.as_str()), ("2008-01-20", Some(58), "Walt."));
        // Pictures: poster, backdrop and the two episodes there are files of.
        assert_eq!(fetched.borrow().len(), 4);
        assert!(fetched.borrow()[0].ends_with("/w500/p.jpg"));
        assert_eq!(m.episode_thumbs.get(&ep_key(1, 1)).map(String::as_str), Some("tmdb/tv-1396/s1e1.jpg"));
        assert!(dir.join("tmdb").join("tv-1396").join("s1e2.jpg").is_file());
        assert!(!m.episode_thumbs.contains_key(&ep_key(1, 3)));
        // Read again soon after: the pictures are fresh, so not fetched again.
        fetched.borrow_mut().clear();
        build(&get, &download, &dir, &f, Id { kind: Kind::Tv, id: 1396 }, "Breaking Bad", false, now).unwrap();
        assert!(fetched.borrow().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn finds_a_film_by_name_and_year() {
        let get = |p: &str| -> Result<Value, String> {
            Ok(if p.starts_with("search/movie?query=The%20Odyssey&") && p.ends_with("&year=2026") {
                json!({ "results": [{ "id": 1033462, "title": "The Odyssey", "original_title": "The Odyssey", "release_date": "2026-07-15" }] })
            } else {
                json!({ "results": [] })
            })
        };
        let f = Folder { name: "The Odyssey".into(), year: Some(2026), kinds: vec![Kind::Movie], ..Default::default() };
        assert_eq!(find(&get, &f), Ok(Some(Id { kind: Kind::Movie, id: 1033462 })));
        // Nothing of that name: not found, after the name alone and the name with its year.
        let none = Folder { name: "Nothing Like It".into(), year: Some(2020), kinds: vec![Kind::Movie, Kind::Tv], ..Default::default() };
        let n = std::cell::Cell::new(0);
        let counting = |_: &str| -> Result<Value, String> {
            n.set(n.get() + 1);
            Ok(json!({ "results": [] }))
        };
        assert_eq!(find(&counting, &none), Ok(None));
        assert_eq!(n.get(), 5);
    }

    #[test]
    fn old_tmdb_info_and_pictures_go() {
        let dir = scratch("purge");
        let mut store = MetaStore::default();
        store.cache_dir = dir.clone();
        let now = library::now();
        let r = |id| TmdbRef { kind: Kind::Movie, id, imdb: "tt1".into(), ..Default::default() };
        let mk = |fetched, id| ShowMeta { source: Source::Tmdb, title: "A film".into(), query: "A film".into(), fetched, tmdb: Some(r(id)), ..Default::default() };
        store.shows.insert("old".into(), mk(now - PURGE - DAY, 1));
        store.shows.insert("new".into(), mk(now - DAY, 2));
        store.shows.insert("anime".into(), ShowMeta { id: Some(9), title: "Anime".into(), fetched: now - PURGE - DAY, ..Default::default() });
        for d in ["movie-1", "movie-2", "movie-3"] {
            std::fs::create_dir_all(dir.join("tmdb").join(d)).unwrap();
            std::fs::write(dir.join("tmdb").join(d).join("poster.jpg"), b"x").unwrap();
        }
        // movie-3 is no show's, but was written just now (being read).
        assert!(purge(&mut store, now));
        let old = &store.shows["old"];
        assert_eq!((old.title.as_str(), old.fetched, old.query.as_str()), ("", 0, "A film"));
        assert_eq!(old.tmdb.as_ref().map(|r| (r.id, r.imdb.as_str())), Some((1, "")));
        assert_eq!(store.shows["new"].title, "A film");
        assert_eq!(store.shows["anime"].title, "Anime");
        assert!(dir.join("tmdb").join("movie-3").is_dir());
        // A day on: movie-3 goes; pictures older than PURGE go too.
        assert!(!purge(&mut store, now + DAY + 60));
        assert!(!dir.join("tmdb").join("movie-3").exists());
        assert!(dir.join("tmdb").join("movie-2").join("poster.jpg").is_file());
        purge(&mut store, now + PURGE + DAY);
        assert!(!dir.join("tmdb").join("movie-2").join("poster.jpg").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// TMDB's real answers for real release names (network; a key in the
    /// file VRV_TEST_TMDB_KEY_FILE names; nothing is printed of it).
    #[test]
    #[ignore]
    fn live_library_lookups() {
        let key = std::fs::read_to_string(std::env::var("VRV_TEST_TMDB_KEY_FILE").expect("VRV_TEST_TMDB_KEY_FILE")).unwrap();
        let auth = Auth::from_key(key.lines().next().unwrap_or("")).expect("a TMDB key");
        let client = Client {
            agent: ureq::AgentBuilder::new().timeout(Duration::from_secs(20)).user_agent(USER_AGENT).build(),
            last: Cell::new(None),
        };
        let get = |p: &str| client.get(&auth, p);
        let roots = vec!["F:\\Movies".to_string(), "F:\\TV".to_string()];
        let film = folder_of(
            "F:\\Movies\\The Odyssey",
            &files(&["F:\\Movies\\The Odyssey\\The Odyssey 2026 2160p UHD BDRip HEVC 10bit HDR DTS-HD.MA.5.1 MUSHR00M.mkv"]),
            &roots,
        );
        let id = find(&get, &film).unwrap().expect("The Odyssey on TMDB");
        let dir = scratch("live");
        let download = |url: &str, path: &Path| client.download(url, path);
        let m = build(&get, &download, &dir, &film, id, &film.name, false, library::now()).unwrap();
        println!("  film: {} ({:?}) {:?} min, {} genres, imdb {:?}, cover {:?}", m.title, m.year, m.length_min, m.genres.len(), m.tmdb.as_ref().map(|r| r.imdb.clone()), m.cover);
        assert_eq!(id.kind, Kind::Movie);
        assert_eq!(m.year, Some(2026));
        // What people call their folders, and what TMDB has them as.
        let mut wrong = Vec::new();
        for (name, is) in [
            ("Code Geass\\Season 01", "tv 31724"),
            ("The Office (US)\\Season 1", "tv 2316"),
            ("The Office (UK)\\Season 1", "tv 2996"),
            ("The.Office.US.S01.1080p", "tv 2316"),
            ("Avatar The Last Airbender (2005)\\Season 1", "tv 246"),
            ("Avatar The Last Airbender (2024)\\Season 1", "tv 82452"),
            ("Shogun (2024)\\Season 1", "tv 126308"),
            ("House of Cards (US)\\Season 1", "tv 1425"),
            ("Marvels Agents of SHIELD\\Season 1", "tv 1403"),
            ("Law and Order SVU\\Season 1", "tv 2734"),
            ("The Last of Us\\Season 1", "tv 100088"),
            ("Kill Bill Vol 1 (2003)", "movie 24"),
            ("Dune Part Two (2024)", "movie 693134"),
            ("Dune Part 2 (2024)", "movie 693134"),
            ("Birdman (2014)", "movie 194662"),
            ("Spider-Man Into the Spider-Verse (2018)", "movie 324857"),
        ] {
            let key = format!("F:\\TV\\{name}");
            let f = folder_of(&key, &files(&[&if is.starts_with("tv") { format!("{key}\\Show S01E01.mkv") } else { format!("{key}\\film.mkv") }]), &roots);
            let got = find(&get, &f).unwrap().map_or("nothing".into(), |i| format!("{} {}", i.kind.path(), i.id));
            println!("  {name}: {got}");
            if got != is {
                wrong.push(format!("{name}: {got}, not {is}"));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
        let show = folder_of(
            "F:\\TV\\Breaking.Bad.S01.1080p.BluRay.x265",
            &files(&["F:\\TV\\Breaking.Bad.S01.1080p.BluRay.x265\\Breaking.Bad.S01E01.Pilot.1080p.mkv", "F:\\TV\\Breaking.Bad.S01.1080p.BluRay.x265\\Breaking.Bad.S01E02.1080p.mkv"]),
            &roots,
        );
        let id = find(&get, &show).unwrap().expect("Breaking Bad on TMDB");
        assert_eq!(id, Id { kind: Kind::Tv, id: 1396 });
        let m = build(&get, &download, &dir, &show, id, &show.name, false, library::now()).unwrap();
        println!("  show: {} ({:?}), {:?} episodes, S01E01 {:?}, S01E02 {:?}", m.title, m.year, m.episodes, m.episode_titles.get(&ep_key(1, 1)), m.episode_titles.get(&ep_key(1, 2)));
        assert_eq!(m.episodes, Some(7));
        assert_eq!(m.episode_titles.get(&ep_key(1, 1)).map(String::as_str), Some("Pilot"));
        assert!(m.episode_thumbs.contains_key(&ep_key(1, 2)));
        let found = search_both(&get, "Breaking Bad").unwrap();
        println!("  search: {:?}", found.iter().take(3).map(|v| (v["title"].as_str().unwrap_or("").to_string(), v["kind"].as_str().unwrap_or("").to_string(), v["year"].clone())).collect::<Vec<_>>());
        assert_eq!(found[0]["id"], json!(1396));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
