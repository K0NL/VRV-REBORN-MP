//! Renaming the library's files: every episode "The Day I Became a Shinigami
//! - Bleach - S01E01". A plan first, which changes nothing: a show's folder
//! becomes "Bleach (2004)", its seasons' folders "Season 02", its episodes
//! "Title - Bleach - S02E05" (one whose title nobody knows "Bleach -
//! S02E05"), and the files named after an episode (subtitles) follow it. Then the renames of the shows that
//! were ticked, and a log that puts every name back. The layout stays:
//! nothing moves to another folder. Plain Rust, no pages.
//!
//! What keeps it safe on a real library:
//! - A show whose match doesn't fit its files comes unticked, with the
//!   reason: more episodes than there are of it, another year in the
//!   folder's name, episode titles that read like another show's.
//! - Only a show's own folders are renamed: never a library folder, a folder
//!   of several shows, or one that merely holds a single show ("Anime").
//! - Files named as specials or extras, or for another show, keep their
//!   names (a folder of loose episodes of several shows isn't renamed).
//! - Nothing a torrent holds or someone watches is renamed, and no name is
//!   given that is taken: nothing is ever written over.
//! - Folders are renamed first, so a long new file name only goes into a
//!   folder that has its new name; when a folder can't be renamed, what is
//!   in it stays as it is.
//! - The log gets the renames before they start: one that was cut short sorts
//!   itself out at the next start (`recover`), and Undo still works.
//! - A title that an episode's old name has and the new one doesn't (AniList
//!   calls it something else, or the path would be too long) is kept
//!   (`Item::title`), so the pages can show it.
//! - VRV and VRV Server read the same folders: each tells the other what it
//!   renamed (`tell`, `Told`), and what that keeps of the files goes along.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{MAIN_SEPARATOR as SEP, Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::library::{self, VIDEO_EXT, at_the_end, episode_number, explicit_episode, season_of};
use crate::names::{alike, marker, numberless, own_title, plain, real_title, safe, show_from, squash, through, title_in_front, words};
use crate::series::{Kind, Part, Series, bare_title, is_generic, season_named, series_name};

/// The longest path that every Windows program still takes.
const LONGEST: usize = 250;

/// What an episode's title gets of a path that's tight: the show's name, which
/// the folder says too, makes that much room for it.
const TITLE_ROOM: usize = 40;

/// A video in a show's folder.
#[derive(Clone, Debug, Default)]
pub struct Video {
    pub path: String,
    pub number: Option<u32>,
    /// What AniList or TMDB call the episode.
    pub known: Option<String>,
    /// That only fills a gap (tmdb_names.rs): a title its file's name has
    /// itself goes before it.
    pub spare: bool,
    /// Where TMDB has it, season and number, when its name says no season.
    pub place: Option<(u32, u32)>,
}

/// A show of the library (a folder of episodes) and what it was found as.
#[derive(Clone, Debug, Default)]
pub struct Show {
    /// The folder.
    pub key: String,
    pub videos: Vec<Video>,
    /// "anilist-21", "tv-1396"; None: nothing was found for it.
    pub is: Option<String>,
    /// TMDB says so, not AniList.
    pub tmdb: bool,
    /// A film: only shows are renamed.
    pub film: bool,
    /// Its title (AniList's English one; its romaji one when it has none).
    pub title: String,
    /// Its romaji or original title: files are often named by that.
    pub original: String,
    /// "TV", "MOVIE", "OVA"...
    pub format: String,
    pub year: Option<i64>,
    /// How many episodes AniList's entry has.
    pub episodes: Option<i64>,
    /// TMDB's seasons and how many episodes each has.
    pub seasons: Vec<(u32, u32)>,
}

impl Show {
    /// How many episodes a season of it has.
    fn holds(&self, season: u32) -> Option<i64> {
        if self.tmdb { self.seasons.iter().find(|x| x.0 == season).map(|x| i64::from(x.1)) } else { self.episodes }
    }

    /// More than this in a folder can't be right. (TMDB may split into seasons
    /// what others count through.)
    fn most(&self) -> Option<i64> {
        if self.tmdb { Some(self.seasons.iter().filter(|x| x.0 > 0).map(|x| i64::from(x.1)).sum()) } else { self.episodes }
    }
}

/// One rename: a folder or a file gets a new name where it is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub from: String,
    pub to: String,
    pub folder: bool,
    /// The episode's title in the old name, when the new one doesn't have it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
}

impl Item {
    /// The same, back again.
    fn back(&self) -> Item {
        Item { from: self.to.clone(), to: self.from.clone(), folder: self.folder, title: String::new() }
    }
}

/// What renaming one show would do.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    /// "Kaguya-sama - Love is War (2019)"; the folders' own name for a show
    /// nothing was found for.
    pub title: String,
    pub folders: Vec<Item>,
    /// Episodes, and the files named after them.
    pub files: Vec<Item>,
    /// How many of `files` are episodes.
    pub episodes: usize,
    /// Reasons to look before renaming (the show starts unticked).
    pub warnings: Vec<String>,
    /// What keeps its name, and why.
    pub notes: Vec<String>,
    /// Ticked.
    pub on: bool,
    /// A film: nothing to rename (the whole library's list leaves it out).
    pub film: bool,
}

impl Plan {
    /// Nothing gets another name.
    pub fn idle(&self) -> bool {
        self.folders.is_empty() && self.files.is_empty()
    }
}

/// Why something keeps its name for now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    /// A torrent has it. Its path is the torrent's: neither the file nor a
    /// folder it's in can be called something else.
    Torrent,
    /// Someone watches it.
    Open,
}

/// What's in use now.
#[derive(Clone, Debug, Default)]
pub struct InUse {
    torrents: Vec<String>,
    open: Vec<String>,
}

fn in_use_key(path: &str) -> String {
    norm(path).to_lowercase()
}

impl InUse {
    /// Paths of torrents' files (or of folders they're in), and of what's
    /// being watched.
    pub fn new(torrents: impl IntoIterator<Item = String>, open: impl IntoIterator<Item = String>) -> InUse {
        InUse { torrents: torrents.into_iter().map(|p| in_use_key(&p)).collect(), open: open.into_iter().map(|p| in_use_key(&p)).collect() }
    }

    /// `path` is in use, is a folder with something in it that is, or is in a
    /// folder that is.
    pub fn of(&self, path: &str) -> Option<Held> {
        let p = in_use_key(path);
        let any = |all: &[String]| all.iter().any(|b| *b == p || inside(b, &p) || inside(&p, b));
        if any(&self.open) {
            Some(Held::Open)
        } else if any(&self.torrents) {
            Some(Held::Torrent)
        } else {
            None
        }
    }
}

fn norm(p: &str) -> String {
    let p = if cfg!(windows) { p.replace('/', "\\") } else { p.to_string() };
    p.trim_end_matches(SEP).to_string()
}

fn parent(p: &str) -> Option<&str> {
    p.rsplit_once(SEP).map(|(h, _)| h).filter(|h| !h.is_empty())
}

fn leaf(p: &str) -> &str {
    p.rsplit(SEP).next().unwrap_or(p)
}

/// The same path or name to the system.
fn same(a: &str, b: &str) -> bool {
    if cfg!(windows) { a.eq_ignore_ascii_case(b) } else { a == b }
}

/// `p` is somewhere inside the folder `dir`.
fn inside(p: &str, dir: &str) -> bool {
    p.len() > dir.len() && p.as_bytes()[dir.len()] == SEP as u8 && p.get(..dir.len()).is_some_and(|h| same(h, dir))
}

fn there(p: &str) -> bool {
    Path::new(p).exists()
}

fn letters(s: &str) -> usize {
    s.chars().count()
}

fn is_video(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|x| VIDEO_EXT.contains(&x.1.to_lowercase().as_str()))
}

fn as_series(format: &str) -> bool {
    matches!(format.to_uppercase().as_str(), "TV" | "TV SHORT" | "TV_SHORT" | "ONA")
}

/// The file's own name says it is a special, an OVA, an opening or a trailer
/// ("Special 3", "OVA 2", "NCED01", "Show - OVA"): not an episode of the
/// season. An episode whose title has such a word ("- 303 - The New Year
/// Special!") is still an episode.
fn extra_file(stem: &str) -> bool {
    let ts = words(&plain(stem));
    let kind = |w: &str| matches!(w, "special" | "specials" | "sp" | "ova" | "oad" | "movie" | "ncop" | "nced" | "nc" | "op" | "ed" | "pv" | "trailer" | "preview" | "teaser");
    let all_digits = |w: &str| !w.is_empty() && w.bytes().all(|b| b.is_ascii_digit());
    let numbered = ts.iter().enumerate().any(|(i, w)| {
        let word = w.trim_end_matches(|c: char| c.is_ascii_digit());
        kind(word) && (word.len() < w.len() || ts.get(i + 1).is_some_and(|n| all_digits(n)))
    });
    // "Special 7 - S01E05" says itself that it's an episode, and so does
    // "Special 7 - Show - E252".
    if season_of(&format!("{stem}.mkv")).is_some_and(|s| s > 0) || at_the_end(stem).is_some_and(|x| x.1.is_none()) {
        return false;
    }
    numbered || (explicit_episode(stem).is_none() && ts.iter().any(|w| kind(w) && !matches!(w.as_str(), "op" | "ed" | "sp" | "nc")))
}

/// A name (letters and digits only) is one of the show's, or the beginning
/// of one, or one with more after it.
fn goes_by(name: &str, show: &[String]) -> bool {
    name.len() < 3 || show.iter().any(|n| n.len() >= 3 && (n.starts_with(name) || name.starts_with(n.as_str())))
}

/// The show a file's own name says it is of, before the episode's number
/// (letters and digits only): "[Grp] Sousou no Frieren - 05" gives
/// "sousounofrieren", "S01E05 - Title" gives "". `show`: the names of the
/// folder's show, to tell it from the title in "Title - Show - S01E05".
fn show_in(stem: &str, episode: u32, show: &[String]) -> String {
    let t = plain(stem);
    if let (Some((i, _, n)), Some((j, ..))) = (at_the_end(stem), at_the_end(&t))
        && n == episode
    {
        let (raw, bare) = (&stem[..i], &t[..j]);
        if let Some(name) = [raw, bare].iter().find_map(|x| show_from(x, show).map(|at| squash(&x[at..]))) {
            return name;
        }
        // "Bleach - Thousand-Year Blood War": its name and more. Else
        // another show's file, or this one's under a name nobody knows.
        let whole = squash(bare);
        return if goes_by(&whole, show) { whole } else { squash(bare.rsplit_once(" - ").map_or(bare, |x| x.1)) };
    }
    match marker(&t, episode) {
        Some((start, _)) => squash(&t[..start]),
        None => String::new(),
    }
}

/// The years a folder's name gives in brackets: "(2011)", "[2016-2020]".
fn years_in(name: &str) -> Vec<i64> {
    let mut out = Vec::new();
    let mut rest = name;
    while let Some(a) = rest.find(['(', '[']) {
        let Some(len) = rest[a + 1..].find([')', ']']) else { break };
        let inner = &rest[a + 1..a + 1 + len];
        if inner.chars().all(|c| c.is_ascii_digit() || matches!(c, ' ' | '-' | '–')) {
            out.extend(inner.split(|c: char| !c.is_ascii_digit()).filter(|y| y.len() == 4).filter_map(|y| y.parse::<i64>().ok()).filter(|y| (1950..2100).contains(y)));
        }
        rest = &rest[a + 1 + len + 1..];
    }
    out
}

/// A show's name where the path is too long for all of it: what's before a
/// " - " in it ("Magic Repo Man - Dumped by My Party..."), else as much as
/// there is room for.
fn shorter(name: &str, room: usize) -> Option<String> {
    if letters(name) <= room {
        return Some(name.to_string());
    }
    let heads = name.match_indices(" - ").map(|(i, _)| &name[..i]).filter(|h| (8..=room).contains(&letters(h)));
    heads.last().map(String::from).or_else(|| cut(name, room))
}

/// As much of a name as there is room for, in whole words. None: too little
/// of it would be left.
fn cut(name: &str, room: usize) -> Option<String> {
    if letters(name) <= room {
        return Some(name.to_string());
    }
    let mut out = String::new();
    for w in name.split(' ') {
        if letters(&out) + usize::from(!out.is_empty()) + letters(w) > room {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(w);
    }
    // It doesn't end in the middle of "Fairy to Become".
    let small = |w: &str| matches!(w.to_lowercase().as_str(), "a" | "an" | "the" | "to" | "of" | "and" | "or" | "but" | "in" | "on" | "at" | "by" | "with" | "for" | "from" | "as" | "i" | "my" | "is" | "that");
    let mut out = out.as_str();
    loop {
        out = out.trim_end_matches([' ', '.', ',', '-', '–', ':', ';', '&']);
        match out.rsplit_once(' ') {
            Some((head, last)) if small(last) => out = head,
            _ => break,
        }
    }
    (letters(out) >= 8).then(|| out.to_string())
}

/// One episode file of a season's folder.
struct Ep {
    path: String,
    old: String,
    stem: String,
    ext: String,
    number: u32,
    /// It holds the ones up to this one, too ("S01E05-E06" -> 6).
    through: Option<u32>,
    /// The season its own name marks (S02E05 -> 2).
    marked: Option<u32>,
    known: Option<String>,
    spare: bool,
    /// TMDB has it in another season or under another number: the folder's
    /// numbers run on from the seasons before.
    elsewhere: bool,
}

/// A season's (or the main) folder and its episodes.
struct Season {
    /// Which show.
    i: usize,
    season: u32,
    eps: Vec<Ep>,
    unnumbered: usize,
    extras: usize,
    /// Files named for another show (they aren't in `eps`), and whether
    /// they are half the folder or more: then it isn't this show's folder.
    strangers: usize,
    mixed: bool,
    /// Its numbers run on from the seasons before ("Season 13" holds 252).
    across: bool,
}

/// What renaming each series would do. Nothing is changed. `keep`: the
/// library's folders, and others that stay what they're called.
pub fn plan(series: &[Series], shows: &[Show], keep: &[String], used: &InUse) -> Vec<Plan> {
    let keep: Vec<String> = keep.iter().map(|r| norm(r)).collect();
    let paths: Vec<String> = shows.iter().map(|s| norm(&s.key)).collect();
    let mut owner = vec![usize::MAX; shows.len()];
    for (si, s) in series.iter().enumerate() {
        for &i in &s.members {
            owner[i] = si;
        }
    }
    series.iter().enumerate().map(|(si, s)| plan_one(si, s, shows, &paths, &owner, &keep, used)).collect()
}

fn plan_one(si: usize, s: &Series, shows: &[Show], paths: &[String], owner: &[usize], roots: &[String], used: &InUse) -> Plan {
    let members = &s.members;
    let lead = members[0];
    let none = |why: &str, film: bool| Plan {
        title: if film && !shows[lead].title.is_empty() {
            shows[lead].title.clone()
        } else if s.name.is_empty() {
            leaf(&paths[lead]).to_string()
        } else {
            s.name.clone()
        },
        notes: vec![why.into()],
        film,
        ..Plan::default()
    };
    if members.iter().all(|&i| shows[i].film) {
        return none("It's a film: only shows are renamed.", true);
    }
    let matched = |i: usize| shows[i].is.is_some() && !shows[i].film && !safe(&shows[i].title).is_empty();
    // Whose title names the show: a lone folder's own; else the first
    // season's when that was found as a series; else a folder's whose title
    // is the name the folders themselves give. (A first season matched to a
    // movie, or to nothing, doesn't name the show.)
    let source = if members.len() == 1 {
        Some(lead).filter(|&i| matched(i))
    } else if matched(lead) && as_series(&shows[lead].format) {
        Some(lead)
    } else {
        members.iter().copied().find(|&i| matched(i) && !s.name.is_empty() && squash(&shows[i].title) == squash(&s.name))
    };
    let Some(src) = source else {
        return none("Nobody knows yet which show this is (or its first season): open it, pick it with Fix match, then come back.", false);
    };
    let title = safe(&shows[src].title);
    // "Title (Year)"; a title that ends in the year already says it once
    // ("Hunter x Hunter (2011)").
    let named = match shows[src].year {
        Some(y) if !title.ends_with(&format!("({y})")) => format!("{title} ({y})"),
        _ => title.clone(),
    };
    // What its episodes begin with.
    let show = Some(safe(&bare_title(&shows[src].title))).filter(|t| !t.is_empty()).unwrap_or(title);
    let mut plan = Plan { title: named.clone(), ..Plan::default() };

    // The names the show goes by (letters and digits only): what its folders
    // call it, and the titles they were found as.
    let mut every: Vec<String> = vec![squash(&s.name), squash(&shows[src].title), squash(&shows[src].original), squash(&show)];
    every.extend(members.iter().flat_map(|&i| [squash(&series_name(leaf(&paths[i]))), squash(&shows[i].title), squash(&shows[i].original)]));
    every.retain(|n| !n.is_empty());
    // Long enough to tell a folder's name by its beginning.
    let names: Vec<&String> = every.iter().filter(|n| n.len() >= 3).collect();

    // The episodes of the season folders and the main one.
    let mut seasons: Vec<Season> = Vec::new();
    for (p, &i) in members.iter().enumerate() {
        let season = match &s.parts[p] {
            Part::Season(n, _) => *n,
            Part::Main => 1,
            _ => continue,
        };
        let sh = &shows[i];
        if sh.film {
            continue;
        }
        let (mut eps, mut unnumbered, mut extras) = (Vec::new(), 0, 0);
        for v in &sh.videos {
            let path = norm(&v.path);
            let old = leaf(&path).to_string();
            let (stem, ext) = match old.rsplit_once('.') {
                Some((st, x)) => (st.to_string(), format!(".{x}")),
                None => (old.clone(), String::new()),
            };
            if extra_file(&stem) {
                extras += 1;
            } else if let Some(number) = v.number {
                eps.push(Ep { marked: season_of(&path), through: through(&stem, number), path, old, stem, ext, number, known: v.known.clone(), spare: v.spare, elsewhere: v.place.is_some_and(|at| at != (season, number)) });
            } else {
                unnumbered += 1;
            }
        }
        // Files named for another show: a folder of loose episodes of several
        // shows that was taken for one of them. They aren't this show's to
        // name. (One name nobody knows on every file of the folder, "HxH -
        // 001", is this show under another name.)
        let keys: Vec<String> = eps.iter().map(|e| show_in(&e.stem, e.number, &every)).collect();
        let known = |k: &str| goes_by(k, &every);
        let unknown: Vec<&str> = keys.iter().map(String::as_str).filter(|k| !known(k)).collect();
        let alias = unknown.len() == keys.iter().filter(|k| k.len() >= 3).count() && unknown.iter().all(|k| k.starts_with(unknown[0]) || unknown[0].starts_with(*k));
        let strange: Vec<bool> = keys.iter().map(|k| !alias && !known(k)).collect();
        let total = eps.len();
        let mut is_strange = strange.iter();
        eps.retain(|_| !*is_strange.next().unwrap_or(&false));
        let strangers = total - eps.len();
        // A later season numbered across the whole show ("Season 13" holds
        // episode 252): its files carry no season, start past 1, and don't
        // fit in the season that was found for the folder.
        let plain_numbers: Vec<u32> = eps.iter().filter(|e| e.marked.is_none()).map(|e| e.number).collect();
        let fits = sh.is.is_some() && sh.holds(season).is_some_and(|n| plain_numbers.iter().all(|&x| i64::from(x) <= n));
        let across = season >= 2 && plain_numbers.iter().min().is_some_and(|&low| low > 1) && !fits || eps.iter().any(|e| e.marked.is_none() && e.elsewhere);
        seasons.push(Season { i, season, eps, unnumbered, extras, strangers, mixed: strangers > 0 && strangers * 2 >= total, across });
    }
    // Folders that are mostly other shows' files: not this show's to name.
    let mixed: Vec<&str> = seasons.iter().filter(|m| m.mixed).map(|m| paths[m.i].as_str()).collect();

    // The show's own folders: from each member's folder up, below its library
    // folder, while the folder above is the show's too. It is when this one
    // has a name like "Season 2" or "Specials", or when the one above is
    // named after the show; and it holds nothing but this show. So a folder
    // of several shows is never renamed, nor one like "Anime" or "Downloads"
    // that happens to hold a single show.
    let top_of = |i: usize| -> Option<String> {
        let p = paths[i].as_str();
        let root = roots.iter().filter(|r| inside(p, r)).max_by_key(|r| r.len())?;
        let only_this = |c: &str| (0..shows.len()).all(|j| owner[j] == si || !(same(&paths[j], c) || inside(&paths[j], c)));
        let mut top = p;
        while let Some(up) = parent(top).filter(|up| inside(up, root)) {
            let above = squash(&series_name(leaf(up)));
            let named = above.len() >= 3 && names.iter().any(|n| n.starts_with(&above) || above.starts_with(n.as_str()));
            if !(is_generic(leaf(top)) || named) || !only_this(up) {
                break;
            }
            top = up;
        }
        Some(top.to_string())
    };
    let tops_of: Vec<Option<String>> = members.iter().map(|&i| top_of(i)).collect();
    let mut tops: Vec<String> = Vec::new();
    for t in tops_of.iter().flatten() {
        if !tops.iter().any(|x| same(x, t)) {
            tops.push(t.clone());
        }
    }
    // A folder whose files are marked with more than one season ("S01E24",
    // "S02E19"): not one season's folder.
    let several = |i: usize| {
        let mut marks: Vec<u32> = shows[i].videos.iter().filter_map(|v| season_of(&v.path)).filter(|&x| x > 0).collect();
        marks.sort_unstable();
        marks.dedup();
        marks.len() > 1
    };
    // Folders and the names they'd get.
    let mut wants: Vec<(String, String)> = Vec::new();
    if let [only] = tops.as_slice() {
        wants.push((only.clone(), named.clone()));
    } else {
        // Seasons side by side: "Title (Year) - Season 2" (when the show has
        // more than one season here); the main folder "Title (Year)"; a
        // folder of several parts keeps its name.
        let mut numbers: Vec<u32> = s
            .parts
            .iter()
            .filter_map(|p| match p {
                Part::Season(n, _) => Some(*n),
                Part::Main => Some(1),
                _ => None,
            })
            .collect();
        numbers.sort_unstable();
        numbers.dedup();
        for t in &tops {
            let here: Vec<usize> = (0..members.len()).filter(|&p| tops_of[p].as_deref().is_some_and(|x| same(x, t))).collect();
            let own = here.iter().copied().find(|&p| same(&paths[members[p]], t));
            match own.map(|p| (&s.parts[p], several(members[p]))) {
                Some((Part::Season(..), true)) => plan.notes.push(format!("“{}” keeps its name: it holds episodes of several seasons.", leaf(t))),
                Some((Part::Season(n, rest), _)) if rest.is_empty() && here.len() == 1 => wants.push((t.clone(), if numbers.len() > 1 { format!("{named} - Season {n}") } else { named.clone() })),
                Some((Part::Main, _)) => wants.push((t.clone(), named.clone())),
                _ => plan.notes.push(format!("“{}” keeps its name: this show is in several folders.", leaf(t))),
            }
        }
    }
    for (p, &i) in members.iter().enumerate() {
        let path = &paths[i];
        if tops_of[p].is_none() {
            plan.notes.push(format!("“{}” is a library folder: it keeps its name.", leaf(path)));
            continue;
        }
        if tops.iter().any(|t| same(t, path)) {
            continue;
        }
        let own = leaf(path);
        if matches!(&s.parts[p], Part::Season(..) | Part::Main) && several(i) {
            plan.notes.push(format!("“{own}” keeps its name: it holds episodes of several seasons."));
            continue;
        }
        let new = match &s.parts[p] {
            Part::Season(n, rest) if rest.is_empty() => Some(format!("Season {n:02}")),
            Part::Main => Some("Season 01".to_string()),
            // "Bleach Movies", "Drifters OVA", "Special": the kind alone.
            Part::Kind(k @ (Kind::Specials | Kind::Ova | Kind::Movies)) if is_generic(own) || squash(&series_name(own)) == squash(&s.name) => Some(k.label().to_string()),
            // A part that is an entry of its own.
            Part::Named(_) if matched(i) && shows[i].is != shows[src].is => Some(safe(&shows[i].title)),
            _ => None,
        };
        if let Some(n) = new {
            wants.push((path.clone(), n));
        }
    }
    let mut taken: HashSet<String> = HashSet::new();
    for (old, new) in wants {
        let Some(dir) = parent(&old) else { continue };
        let to = format!("{dir}{SEP}{new}");
        let name = leaf(&old);
        if to == old {
            continue;
        }
        if roots.iter().any(|r| same(r, &old) || inside(r, &old)) {
            plan.notes.push(format!("“{name}” keeps its name: a library folder is in it."));
        } else if mixed.iter().any(|m| same(m, &old)) {
            plan.notes.push(format!("“{name}” keeps its name: most of the files in it are named for other shows."));
        } else if let Some(why) = used.of(&old) {
            plan.notes.push(match why {
                Held::Torrent => format!("“{name}” keeps its name: a torrent in Downloads has files in it. Take that off the list first (the files stay), then rename."),
                Held::Open => format!("“{name}” keeps its name: something in it is being watched."),
            });
        } else if !taken.insert(to.to_lowercase()) {
            plan.notes.push(format!("“{name}” keeps its name: another folder becomes “{new}”."));
        } else if !same(&to, &old) && there(&to) {
            plan.notes.push(format!("“{name}” keeps its name: “{new}” is there already."));
        } else {
            plan.folders.push(Item { from: old, to, folder: true, title: String::new() });
        }
    }

    // One way of numbering for the whole show: straight through ("Bleach -
    // E252") when a season's numbers run on from the ones before, else by
    // season ("S02E05"). A file that marks its own season keeps it.
    let straight = seasons.iter().any(|m| m.across);
    let mut counted_on = None;
    // Where each folder is once this show's folders have their new names: a
    // new file name has to fit there (the folders are renamed first).
    let renamed = sequence(&plan.folders.iter().collect::<Vec<_>>(), &[]);
    for m in &seasons {
        let (season, sh, dir) = (m.season, &shows[m.i], &paths[m.i]);
        let folder = leaf(dir);
        let site = if sh.tmdb { "TMDB" } else { "AniList" };
        let new_dir = moved(&renamed, dir).unwrap_or_else(|| dir.clone());
        // The AniList entry the folder is matched to is this season's own
        // when no lower season among the folders shares it (season 2 and 3
        // are often matched to the first season's entry). TMDB has one for
        // all seasons, and says how many episodes each has.
        let lower = members.iter().enumerate().any(|(q, &j)| j != m.i && shows[j].is == sh.is && matches!(&s.parts[q], Part::Season(n, _) if *n < season));
        let own_entry = sh.is.is_some() && (sh.tmdb || !lower);
        // The episodes' titles there are this folder's only then, and for a
        // later season of AniList's only from an entry whose title names that
        // season.
        let titled = own_entry && (sh.tmdb || as_series(&sh.format) && !m.across && (season == 1 || season_named(&sh.title) == Some(season)));
        if own_entry {
            // One that's there twice counts once.
            let count = m.eps.iter().filter(|e| e.marked.is_none_or(|x| x == season)).map(|e| e.number).collect::<HashSet<_>>().len() as i64;
            if let Some(n) = sh.most().filter(|n| *n > 0 && count > *n) {
                plan.warnings.push(format!("“{folder}” has {count} episodes but {site} lists {n} for “{}”: check the match (Fix match) before renaming.", sh.title));
            }
            // A first season's folder that gives a year: the entry's.
            let years = years_in(folder);
            if let Some(y) = sh.year.filter(|y| season == 1 && !years.is_empty() && !years.iter().any(|x| (x - y).abs() <= 1)) {
                plan.warnings.push(format!("“{folder}” says {}, but {site}'s “{}” is from {y}: check the match (Fix match) before renaming.", years[0], sh.title));
            }
        }
        let others: Vec<String> = std::fs::read_dir(dir).map(|d| d.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_file())).map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| !is_video(n)).collect()).unwrap_or_default();
        let tail = |e: &Ep| {
            let to = e.through.map(|n| format!("-E{n:02}")).unwrap_or_default();
            match e.marked {
                None if straight => format!(" - E{:02}{to}", e.number),
                marked => format!(" - S{:02}E{:02}{to}", marked.unwrap_or(season), e.number),
            }
        };
        // What the files' own names call the episodes. One "title" on most of
        // them isn't one ("Dual Audio", the show's name in another language).
        let mut owns: Vec<Option<String>> = m.eps.iter().map(|e| own_title(&e.stem, e.number, &every).filter(|t| real_title(t))).collect();
        let mut often: HashMap<String, usize> = HashMap::new();
        for t in owns.iter().flatten() {
            *often.entry(squash(t)).or_default() += 1;
        }
        for t in &mut owns {
            *t = t.take().filter(|t| often[&squash(t)] < 2 || often[&squash(t)] * 2 <= m.eps.len());
        }
        let listed = |e: &Ep| e.known.clone().filter(|t| titled && e.marked.is_none_or(|x| x == season) && real_title(t));
        // The title its new name begins with: the site's, else the file's own.
        // When the two don't read alike the file knows better, and one that's
        // named in this way already stays as it is. (Named in this way for
        // another show, before the match was put right: so was its title.)
        let title_of = |e: &Ep, own: &Option<String>| -> Option<String> {
            let there = listed(e).filter(|_| e.through.is_none());
            let in_front = |names: &[String]| title_in_front(&e.stem, e.number, names).is_some();
            let ours = in_front(&[squash(&show)]);
            let t = match (own, there) {
                (Some(o), Some(k)) if !ours && (in_front(&every) || !e.spare && alike(o, &k)) => k,
                (Some(o), _) => o.clone(),
                (None, k) => k?,
            };
            let mut t = safe(numberless(&t, e.number));
            if t.starts_with('[') {
                t = t.replace('[', "(").replace(']', ")");
            }
            while let Some(x) = t.strip_suffix(" -").or(t.strip_prefix("- ")) {
                t = x.trim().to_string();
            }
            Some(t).filter(|t| !squash(t).is_empty() && !every.contains(&squash(t)))
        };
        let titles: Vec<Option<String>> = m.eps.iter().zip(&owns).map(|(e, own)| title_of(e, own)).collect();
        // The files named after each: "Episode.en.ass", "Episode.srt".
        let sides: Vec<Vec<&str>> = m
            .eps
            .iter()
            .map(|e| others.iter().map(String::as_str).filter(|o| o.len() > e.stem.len() && o.as_bytes()[e.stem.len()] == b'.' && o.get(..e.stem.len()).is_some_and(|h| same(h, &e.stem))).collect())
            .collect();
        // The show's name, the same on every file of the folder: as much of
        // it as each has room for, with a title in front.
        let ends: Vec<usize> = m.eps.iter().zip(&sides).map(|(e, side)| letters(&tail(e)) + side.iter().map(|o| letters(&o[e.stem.len()..])).chain([letters(&e.ext)]).max().unwrap_or(0)).collect();
        let room = |end: usize| LONGEST.saturating_sub(letters(&new_dir) + 1 + end);
        let least = room(ends.iter().copied().max().unwrap_or(0));
        let begins = Some(TITLE_ROOM + 3).filter(|_| titles.iter().any(Option::is_some)).and_then(|t| shorter(&show, least.saturating_sub(t))).or_else(|| shorter(&show, least));
        let (mut torrents, mut open, mut twice, mut taken) = (0, 0, 0, 0);
        // Files with a title of their own that has one there, too: (how many,
        // how many read alike).
        let (mut both, mut same_title) = (0, 0);
        let mut planned: Vec<(Item, Vec<Item>)> = Vec::new();
        for (k, e) in m.eps.iter().enumerate() {
            let own = &owns[k];
            if let (Some(a), Some(b)) = (own, listed(e)) {
                both += 1;
                same_title += usize::from(alike(a, &b));
            }
            let Some(begins) = &begins else { continue };
            let title = titles[k].as_ref().and_then(|t| cut(t, room(ends[k] + letters(begins) + 3)));
            let name = match &title {
                Some(t) => format!("{t} - {begins}{}", tail(e)),
                None => format!("{begins}{}", tail(e)),
            };
            if format!("{name}{}", e.ext) == e.old {
                continue;
            }
            match used.of(&e.path) {
                Some(Held::Torrent) => torrents += 1,
                Some(Held::Open) => open += 1,
                None => {}
            }
            if used.of(&e.path).is_some() {
                continue;
            }
            // The files named after it follow.
            let side = sides[k].iter().filter(|o| used.of(&format!("{dir}{SEP}{o}")).is_none()).map(|o| Item { from: format!("{dir}{SEP}{o}"), to: format!("{dir}{SEP}{name}{}", &o[e.stem.len()..]), ..Item::default() }).collect();
            if e.marked.is_none() && straight {
                counted_on.get_or_insert_with(|| name.clone());
            }
            planned.push((Item { from: e.path.clone(), to: format!("{dir}{SEP}{name}{}", e.ext), folder: false, title: own.clone().filter(|o| title.as_ref().is_none_or(|t| !squash(t).contains(&squash(o)))).unwrap_or_default() }, side));
        }
        // The files' own episode titles are another show's: a wrong match.
        if both >= 3 && same_title * 3 < both {
            plan.warnings.push(format!("The episode titles in “{folder}” don't read like {site}'s for “{}”: check the match (Fix match) before renaming.", sh.title));
        }
        let mut targets: HashMap<String, usize> = HashMap::new();
        for (v, _) in &planned {
            *targets.entry(v.to.to_lowercase()).or_default() += 1;
        }
        for (v, side) in planned {
            if targets[&v.to.to_lowercase()] > 1 {
                twice += 1;
            } else if !same(&v.to, &v.from) && there(&v.to) {
                taken += 1;
            } else {
                plan.episodes += 1;
                plan.files.push(v);
                plan.files.extend(side.into_iter().filter(|x| same(&x.to, &x.from) || !there(&x.to)));
            }
        }
        let mut note = |n: usize, why: &str| {
            if n > 0 {
                let (s, keep, their) = if n == 1 { ("", "keeps", "its name") } else { ("s", "keep", "their names") };
                plan.notes.push(format!("{n} file{s} in “{folder}” {keep} {their}: {why}."));
            }
        };
        note(m.unnumbered, "nobody can tell which episode");
        note(m.extras, if m.extras == 1 { "its name says a special or an extra, not an episode" } else { "their names say specials or extras, not episodes" });
        note(m.strangers, if m.strangers == 1 { "it is named for another show" } else { "they are named for other shows" });
        note(torrents, "a torrent in Downloads has them. Take that off the list first (the files stay), then rename");
        note(open, "being watched right now");
        note(twice, "two would get the same name");
        note(taken, "a file with the new name is there already");
        if begins.is_none() {
            note(m.eps.len(), "the path to that folder is too long for the show's name");
        }
    }
    if let Some(name) = counted_on {
        plan.notes.push(format!("Its episodes are numbered straight through all seasons, and stay so: “{name}”."));
    }
    plan.on = plan.warnings.is_empty() && !plan.idle();
    plan
}

/// These renames in the order to do them, each written as its path is by
/// then: the folders first, from the top down, then the files. A plan names
/// everything by the paths of now; here a file in a folder that gets a new
/// name is found under that new name.
fn sequence(folders: &[&Item], files: &[&Item]) -> Vec<Item> {
    let mut folders = folders.to_vec();
    folders.sort_by_key(|f| f.from.matches(SEP).count());
    let mut out: Vec<Item> = Vec::new();
    for f in folders {
        let one = written(&Steps::of(&out), f);
        out.push(one);
    }
    // Files don't move each other.
    let steps = Steps::of(&out);
    out.extend(files.iter().map(|f| written(&steps, f)));
    out
}

fn written(steps: &Steps, f: &Item) -> Item {
    let from = steps.now(&f.from).unwrap_or_else(|| f.from.clone());
    let to = match parent(&from) {
        Some(dir) => format!("{dir}{SEP}{}", leaf(&f.to)),
        None => f.to.clone(),
    };
    Item { from, to, folder: f.folder, title: f.title.clone() }
}

/// The renames of these plans in the order to do them (see `sequence`):
/// folders first, so a long new file name only ever goes into a folder that
/// has its new name already. What came into use since the plan was made is
/// left out, and said.
pub fn order(plans: &[&Plan], used: &InUse) -> (Vec<Item>, Vec<String>) {
    let mut late = Vec::new();
    let mut free = |i: &&Item| match used.of(&i.from) {
        None => true,
        Some(why) => {
            let what = match (why, i.folder) {
                (Held::Torrent, true) => "a torrent has files in it",
                (Held::Torrent, false) => "a torrent has it",
                (Held::Open, true) => "something in it is being watched",
                (Held::Open, false) => "it's being watched",
            };
            late.push(format!("“{}” kept its name: {what}.", leaf(&i.from)));
            false
        }
    };
    let folders: Vec<&Item> = plans.iter().flat_map(|p| p.folders.iter()).filter(&mut free).collect();
    let files: Vec<&Item> = plans.iter().flat_map(|p| p.files.iter()).filter(&mut free).collect();
    (sequence(&folders, &files), late)
}

/// Does renames, and waits a little for a file that something has open: what
/// works in the background lets go of it in a moment. All of them together
/// wait no longer than `patience`.
struct Hands {
    until: Instant,
    done: Vec<Item>,
    errors: Vec<String>,
}

impl Hands {
    fn new(patience: Duration) -> Hands {
        Hands { until: Instant::now() + patience, done: Vec::new(), errors: Vec::new() }
    }

    fn rename(&mut self, item: &Item) -> bool {
        if !same(&item.from, &item.to) && there(&item.to) {
            self.errors.push(format!("“{}” is there already, so “{}” kept its name.", leaf(&item.to), leaf(&item.from)));
            return false;
        }
        loop {
            let e = match std::fs::rename(&item.from, &item.to) {
                Ok(()) => {
                    self.done.push(item.clone());
                    return true;
                }
                Err(e) => e,
            };
            // 32: another program has it open. 5: something in the folder is.
            let held = matches!(e.raw_os_error(), Some(32 | 5)) && cfg!(windows);
            if !held || Instant::now() >= self.until {
                let why = if held { if item.folder { "a program has something in it open".to_string() } else { "a program has it open".into() } } else { e.to_string() };
                self.errors.push(format!("“{}” kept its name: {why}.", leaf(&item.from)));
                return false;
            }
            std::thread::sleep(Duration::from_millis(80));
        }
    }
}

/// Does these renames, in order. When a folder can't have its new name, what
/// is in it stays as it is (its renames were written for the new name, and a
/// long file name doesn't go into a folder still under its long old one).
/// What was done, in that order, and what couldn't be.
fn apply(items: &[Item], patience: Duration) -> (Vec<Item>, Vec<String>) {
    let mut h = Hands::new(patience);
    // The folders that kept their old names, by the new ones.
    let mut stuck: Vec<&str> = Vec::new();
    let mut waiting = 0;
    for item in items {
        if stuck.iter().any(|s| inside(&item.from, s)) {
            waiting += 1;
        } else if !h.rename(item) && item.folder {
            stuck.push(&item.to);
        }
    }
    if waiting > 0 {
        h.errors.push(format!("{waiting} name{} in {} stayed as {} with it.", if waiting == 1 { "" } else { "s" }, if stuck.len() == 1 { "that folder" } else { "those folders" }, if waiting == 1 { "it was" } else { "they were" }));
    }
    (h.done, h.errors)
}

/// Which of these renames (in the order they were to be done) did happen:
/// a rename's new name is there and its old one isn't, seen through the
/// folder renames after it. For a rename that was cut short.
fn applied(items: &[Item]) -> Vec<Item> {
    let mut done: Vec<Item> = Vec::new();
    for d in items.iter().rev() {
        let now = |p: &str| moved(&done, p).unwrap_or_else(|| p.to_string());
        let (from, to) = (now(&d.from), now(&d.to));
        if there(&to) && (same(&from, &to) || !there(&from)) {
            done.insert(0, d.clone());
        }
    }
    done
}

/// A path as a page shows it: from its library folder down.
pub fn below(path: &str, roots: &[String]) -> String {
    let p = norm(path);
    match roots.iter().map(|r| norm(r)).filter(|r| inside(&p, r)).max_by_key(|r| r.len()) {
        Some(r) => p[r.len() + 1..].to_string(),
        None => p,
    }
}

/// The last part of a path.
pub fn name(path: &str) -> &str {
    leaf(path.trim_end_matches(SEP))
}

/// Puts the names back, last rename first: the files, then their folders
/// from the deepest up. A name stays when it is in use or its old name is
/// taken, and then the folders it is in keep their new names too (what is
/// left to undo names them). What isn't where the rename left it any more
/// (it was moved or renamed since) is dropped: there is nothing to put back.
/// The renames back that were done, what couldn't be and why, and the
/// entries of `done` still to undo.
fn undo(done: &[Item], used: &InUse, patience: Duration) -> (Vec<Item>, Vec<String>, Vec<Item>) {
    let mut h = Hands::new(patience);
    let mut left: Vec<Item> = Vec::new();
    let (mut waiting, mut gone) = (0, 0);
    for d in done.iter().rev() {
        if d.folder && left.iter().any(|l| inside(&l.to, &d.to)) {
            waiting += 1;
        } else if !there(&d.to) {
            gone += 1;
            continue;
        } else if let Some(why) = used.of(&d.to) {
            let what = match (why, d.folder) {
                (Held::Torrent, true) => "a torrent has files in it",
                (Held::Torrent, false) => "a torrent has it",
                (Held::Open, true) => "something in it is being watched",
                (Held::Open, false) => "it's being watched",
            };
            h.errors.push(format!("“{}” keeps its name for now: {what}.", leaf(&d.to)));
        } else if h.rename(&d.back()) {
            continue;
        }
        left.push(d.clone());
    }
    left.reverse();
    if waiting > 0 {
        h.errors.push(format!("{waiting} folder{} with {} in {} keep{} {} until then.", if waiting == 1 { "" } else { "s" }, if left.len() - waiting == 1 { "it" } else { "them" }, if waiting == 1 { "it" } else { "them" }, if waiting == 1 { "s" } else { "" }, if waiting == 1 { "its name" } else { "their names" }));
    }
    if gone > 0 {
        h.errors.push(format!("{gone} file{} or folder{} {} where the rename left {}: nothing to put back there.", if gone == 1 { "" } else { "s" }, if gone == 1 { "" } else { "s" }, if gone == 1 { "isn't" } else { "aren't" }, if gone == 1 { "it" } else { "them" }));
    }
    (h.done, h.errors, left)
}

// ---- where something is now

/// Renames that were done, for finding where something is since. A run of
/// files is looked up by name, the few folders one after the other.
#[derive(Debug, Default)]
pub struct Steps(Vec<Step>);

#[derive(Debug)]
enum Step {
    Folder(String, String),
    Files {
        to: HashMap<String, String>,
        /// Where they went.
        ends: HashSet<String>,
    },
}

/// A path as `Steps` finds it.
fn low(p: &str) -> String {
    if cfg!(windows) { p.to_ascii_lowercase() } else { p.to_string() }
}

impl Steps {
    pub fn of<'a>(items: impl IntoIterator<Item = &'a Item>) -> Steps {
        let mut all = Steps::default();
        for i in items {
            if i.folder {
                all.0.push(Step::Folder(i.from.clone(), i.to.clone()));
                continue;
            }
            let from = low(&i.from);
            if !matches!(all.0.last(), Some(Step::Files { to, ends }) if !to.contains_key(&from) && !ends.contains(&from)) {
                all.0.push(Step::Files { to: HashMap::new(), ends: HashSet::new() });
            }
            if let Some(Step::Files { to, ends }) = all.0.last_mut() {
                ends.insert(low(&i.to));
                to.insert(from, i.to.clone());
            }
        }
        all
    }

    /// Where a path is after them, when one of them moved it.
    pub fn now(&self, path: &str) -> Option<String> {
        let mut p = norm(path);
        let mut touched = false;
        for s in &self.0 {
            let to = match s {
                Step::Folder(from, to) if same(&p, from) => to.clone(),
                Step::Folder(from, to) if inside(&p, from) => format!("{to}{}", &p[from.len()..]),
                Step::Folder(..) => continue,
                Step::Files { to, .. } => match to.get(&low(&p)) {
                    Some(to) => to.clone(),
                    None => continue,
                },
            };
            p = to;
            touched = true;
        }
        touched.then_some(p)
    }
}

/// Where a path is after these renames, when one of them moved it.
pub fn moved(done: &[Item], path: &str) -> Option<String> {
    Steps::of(done).now(path)
}

/// Moves what is kept by a path to where that is `now`. Of two for one path
/// the one that comes stays when it's `better` than the one that's there.
pub fn rekey<V>(map: &mut BTreeMap<String, V>, now: &dyn Fn(&str) -> Option<String>, better: &dyn Fn(&V, &V) -> bool) -> bool {
    let moves: Vec<(String, String)> = map.keys().filter_map(|k| now(k).filter(|to| to != k).map(|to| (k.clone(), to))).collect();
    let taken: Vec<(String, V)> = moves.into_iter().filter_map(|(from, to)| map.remove(&from).map(|v| (to, v))).collect();
    let any = !taken.is_empty();
    for (to, v) in taken {
        if map.get(&to).is_none_or(|had| better(&v, had)) {
            map.insert(to, v);
        }
    }
    any
}

/// A file's name says this title itself, or another one after the number.
fn says_title(path: &str, title: &str) -> bool {
    let stem = leaf(path).rsplit_once('.').map_or(leaf(path), |x| x.0);
    squash(stem).contains(&squash(title)) || episode_number(stem).is_some_and(|n| own_title(stem, n, &[]).is_some())
}

/// The episodes' titles that only old names had: they go along to where the
/// files are `now`, `new` ones come in, and one goes when its file's name says
/// it (again).
pub fn keep_titles(titles: &mut BTreeMap<String, String>, now: &dyn Fn(&str) -> Option<String>, new: impl IntoIterator<Item = (String, String)>) -> bool {
    let had = titles.clone();
    rekey(titles, now, &|_, _| true);
    titles.extend(new);
    titles.retain(|f, t| !says_title(f, t));
    *titles != had
}

/// The titles that only the old names of these had, by the new ones.
pub fn titles_of(done: &[Item]) -> Vec<(String, String)> {
    done.iter().filter(|i| !i.title.is_empty()).map(|i| (i.to.clone(), i.title.clone())).collect()
}

// ---- the log

/// One press of Rename, for Undo: what it renamed ("Bleach (2004)", "12
/// shows") and its renames in the order they were done.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Batch {
    pub what: String,
    pub items: Vec<Item>,
    /// "rename" or "undo" while that is being done (written before it starts,
    /// with the renames it is about to do), else empty. Still set at the next
    /// start: it was cut short (see `recover`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub doing: String,
    /// When, seconds since 1970.
    #[serde(default)]
    pub at: u64,
}

/// For a rename or an undo that was cut short: the renames that did happen
/// (what's kept of the files moves with them), and the batch as Undo should
/// see it from here on (what is renamed and can be put back).
fn recover(batch: &mut Batch) -> Vec<Item> {
    match std::mem::take(&mut batch.doing).as_str() {
        "rename" => {
            batch.items = applied(&batch.items);
            batch.items.clone()
        }
        "undo" => {
            let back: Vec<Item> = batch.items.iter().rev().map(Item::back).collect();
            let undone = applied(&back);
            batch.items.retain(|d| !undone.iter().any(|u| u.from == d.to && u.to == d.from));
            undone
        }
        _ => Vec::new(),
    }
}

/// How many presses of Rename can be undone, the last one first.
const KEPT: usize = 20;

/// The renames done here, for Undo.
fn log_path(dir: &Path) -> PathBuf {
    dir.join("renames.json")
}

pub fn save_log(dir: &Path, log: &[Batch]) -> std::io::Result<()> {
    let log: Vec<&Batch> = log.iter().filter(|b| !b.items.is_empty()).collect();
    let log = &log[log.len().saturating_sub(KEPT)..];
    if log.is_empty() {
        let _ = std::fs::remove_file(log_path(dir));
        return Ok(());
    }
    library::write_whole(&log_path(dir), &serde_json::to_vec_pretty(log).map_err(std::io::Error::other)?)
}

pub fn load_log(dir: &Path) -> Vec<Batch> {
    std::fs::read(log_path(dir)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// What came of a renaming, or of putting names back.
#[derive(Debug, Default, PartialEq)]
pub struct Outcome {
    pub done: Vec<Item>,
    /// What kept its name, and why.
    pub errors: Vec<String>,
}

/// Renames, with the log and the word to the other program. Nothing is done
/// when the log can't be written: there would be no way back.
pub fn go(dir: &Path, what: String, items: Vec<Item>, patience: Duration) -> std::io::Result<Outcome> {
    let mut log = load_log(dir);
    log.push(Batch { what, items: items.clone(), doing: "rename".into(), at: library::now() });
    save_log(dir, &log)?;
    let (done, errors) = apply(&items, patience);
    if let Some(last) = log.last_mut() {
        last.items = done.clone();
        last.doing.clear();
    }
    // It says "rename" still if this fails: then `recover` sorts it out.
    let _ = save_log(dir, &log);
    tell(dir, &done);
    Ok(Outcome { done, errors })
}

/// Puts the names of the last renaming back. None: there is none.
pub fn go_back(dir: &Path, used: &InUse, patience: Duration) -> std::io::Result<Option<Outcome>> {
    let mut log = load_log(dir);
    let Some(last) = log.last_mut() else { return Ok(None) };
    let items = last.items.clone();
    last.doing = "undo".into();
    save_log(dir, &log)?;
    let (done, errors, left) = undo(&items, used, patience);
    if let Some(last) = log.last_mut() {
        // What couldn't go back yet stays for the next time.
        last.items = left;
        last.doing.clear();
    }
    let _ = save_log(dir, &log);
    tell(dir, &done);
    Ok(Some(Outcome { done, errors }))
}

/// At the start: what a renaming did that was cut short. It's told as if it
/// had ended: whoever keeps something of the files reads it there.
pub fn sort_out(dir: &Path) -> Option<Vec<Item>> {
    let mut log = load_log(dir);
    let done = recover(log.last_mut().filter(|b| !b.doing.is_empty())?);
    let _ = save_log(dir, &log);
    tell(dir, &done);
    Some(done)
}

// ---- the other of VRV and VRV Server

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Word {
    at: u64,
    items: Vec<Item>,
}

/// The renamings the other program is told of at most, and their names.
const TOLD: usize = 40;
const TOLD_NAMES: usize = 20_000;

fn told_path(dir: &Path) -> PathBuf {
    dir.join("renamed.json")
}

/// (A newer version's file, or half a one, says nothing.)
fn heard(dir: &Path) -> Vec<Word> {
    std::fs::read(told_path(dir)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Writes down what was renamed here, for the other program to read. What it
/// keeps of those files goes along then.
fn tell(dir: &Path, items: &[Item]) {
    if items.is_empty() {
        return;
    }
    let mut all = heard(dir);
    all.push(Word { at: library::now(), items: items.to_vec() });
    while all.len() > TOLD || all.len() > 1 && all.iter().map(|w| w.items.len()).sum::<usize>() > TOLD_NAMES {
        all.remove(0);
    }
    if let Ok(json) = serde_json::to_vec(&all) {
        let _ = library::write_whole(&told_path(dir), &json);
    }
}

/// What a program renamed, read from its folder: each renaming's steps, and
/// the titles that only the old names had.
#[derive(Debug, Default)]
pub struct Told(Vec<(Steps, Vec<(String, String)>)>);

impl Told {
    pub fn read(dir: &Path) -> Told {
        Told(heard(dir).into_iter().map(|w| (Steps::of(&w.items), titles_of(&w.items))).collect())
    }

    /// When its word was written last: another time says there's news.
    pub fn when(dir: &Path) -> Option<std::time::SystemTime> {
        std::fs::metadata(told_path(dir)).and_then(|m| m.modified()).ok()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn after(&self, renaming: usize, path: &str) -> String {
        self.0[renaming..].iter().fold(path.to_string(), |p, w| w.0.now(&p).unwrap_or(p))
    }

    /// Where a file or folder is, by its renames alone.
    pub fn leads(&self, path: &str) -> Option<String> {
        Some(self.after(0, path)).filter(|to| to != path)
    }

    /// Where a file or folder is now: only when it really is there, and no
    /// longer where it was.
    pub fn now(&self, path: &str) -> Option<String> {
        self.leads(path).filter(|to| same(to, path) || !there(path) && there(to))
    }

    /// The titles that only old names had, by where the files are now.
    pub fn titles(&self) -> Vec<(String, String)> {
        let all = self.0.iter().enumerate().flat_map(|(k, w)| w.1.iter().map(move |(at, t)| (self.after(k + 1, at), t.clone())));
        all.filter(|(p, t)| !says_title(p, t) && there(p)).collect()
    }
}

#[cfg(test)]
mod tests;
