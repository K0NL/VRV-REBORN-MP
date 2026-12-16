//! Renaming the library to AniList's names (Settings > Library > "Rename to
//! AniList names…"). A plan first, which changes nothing: a show's folder
//! becomes "Title (Year)", its season folders "Season 02", its episodes
//! "S02E05 - Episode title.mkv" (the folders name the show; loose in one
//! that doesn't, "Title - S02E05 - Episode title.mkv"), and the files named
//! after an episode (subtitles) follow it. A file named so already keeps any
//! tags after its title. Then the renames of the shows you ticked, and a log
//! that puts every name back. The layout stays: nothing moves to another
//! folder. Plain Rust, no UI: app.rs draws the window and moves VRV's own
//! records (watch progress, per-show settings, AniList matches) along.
//!
//! What keeps it safe on a real library:
//! - A show whose AniList match doesn't fit its files comes unticked, with
//!   the reason: more episodes than the entry lists, another year in the
//!   folder's name, episode titles that read like another show's.
//! - Only a show's own folders are renamed: never a library folder, a folder
//!   of several shows, or one that merely holds a single show ("Anime").
//! - An episode keeps the title its file has when AniList has none, and
//!   files named as specials or extras, or for another show, keep their
//!   names (a folder of loose episodes of several shows isn't renamed).
//! - Nothing a torrent holds or the player has open is renamed, and no name
//!   is given that is taken: nothing is ever written over.
//! - Folders are renamed first, so a long new file name only goes into a
//!   folder that has its new name; when a folder can't be renamed, what is
//!   in it stays as it is.
//! - The log gets the renames before they start: VRV closed halfway sorts
//!   itself out at the next start (`recover`), and Undo still works.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::library::{clean_title, explicit_episode, season_of};
use crate::series::{Kind, Part, Series, is_generic, season_named, series_name};

/// One library show (a folder of episodes) and what AniList says about it.
#[derive(Clone, Debug, Default)]
pub struct Show {
    /// The folder.
    pub key: String,
    /// Its video files and the episode number of each.
    pub files: Vec<(String, Option<u32>)>,
    pub anilist: Option<i64>,
    /// AniList's English title (its romaji one when it has none).
    pub title: String,
    /// Its romaji title: files are often named by it.
    pub romaji: String,
    /// "TV", "MOVIE", "OVA"...
    pub format: String,
    pub year: Option<i64>,
    /// How many episodes AniList lists.
    pub episodes: Option<i64>,
    pub episode_titles: BTreeMap<u32, String>,
    /// Its info comes from TMDB (a Films and TV folder): no AniList names
    /// for it.
    pub tmdb: bool,
}

/// One rename: a folder or a file gets a new name where it is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub from: String,
    pub to: String,
    pub folder: bool,
}

/// What renaming one show would do.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    /// "Kaguya-sama - Love is War (2019)"; the folders' own name for a show
    /// AniList hasn't matched.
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
    /// Ticked in the window.
    pub on: bool,
    /// A show whose info comes from TMDB: nothing to rename (the whole
    /// library's window leaves it out).
    pub tmdb: bool,
}

/// A name Windows takes for a file or folder: ": " becomes " - ", and the
/// characters it refuses go. "Re:ZERO" -> "Re-ZERO".
pub fn safe(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut out = String::new();
    for (i, &c) in chars.iter().enumerate() {
        match c {
            ':' => out.push_str(if chars.get(i + 1) == Some(&' ') { " -" } else { "-" }),
            '/' | '\\' | '|' => out.push('-'),
            '"' => out.push('\''),
            '?' | '*' | '<' | '>' => {}
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ").trim_end_matches(['.', ' ']).to_string()
}

fn norm(p: &str) -> String {
    p.replace('/', "\\").trim_end_matches('\\').to_string()
}

fn parent(p: &str) -> Option<&str> {
    p.rsplit_once('\\').map(|(h, _)| h).filter(|h| !h.is_empty())
}

fn leaf(p: &str) -> &str {
    p.rsplit('\\').next().unwrap_or(p)
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// `p` is somewhere inside the folder `dir`.
fn inside(p: &str, dir: &str) -> bool {
    p.len() > dir.len() && p.as_bytes()[dir.len()] == b'\\' && p.get(..dir.len()).is_some_and(|h| same(h, dir))
}

/// Letters and digits, lower case: how two titles are compared.
fn squash(t: &str) -> String {
    t.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

fn as_series(format: &str) -> bool {
    matches!(format.to_uppercase().as_str(), "TV" | "TV SHORT" | "ONA")
}

/// Lower-case runs of letters and digits: the words of a name.
fn words(t: &str) -> Vec<String> {
    t.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
}

/// A name without its bracketed parts ("[Group]", "(1080p)"), "_" as a space,
/// and dots as spaces too when it has no space of its own (a scene name:
/// "Show.S01E03.The.Raid.1080p.WEB"). Unlike library::clean_title it keeps
/// the dots of a spaced name ("Ichigo vs. Ichigo").
fn plain(stem: &str) -> String {
    let mut out = String::new();
    let mut depth = 0i32;
    for c in stem.chars() {
        match c {
            '[' | '(' | '{' => depth += 1,
            ']' | ')' | '}' => depth = (depth - 1).max(0),
            '_' if depth == 0 => out.push(' '),
            c if depth == 0 => out.push(c),
            _ => {}
        }
    }
    // "Episode.mkv.mkv": the stem still ends in an extension.
    for ext in ["mkv", "mp4", "avi", "m4v", "mov", "webm"] {
        if out.len() > ext.len() + 1 && out.to_ascii_lowercase().ends_with(&format!(".{ext}")) {
            out.truncate(out.len() - ext.len() - 1);
        }
    }
    if !out.trim().contains(' ') {
        out = out.replace('.', " ");
    }
    out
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
    numbered || (explicit_episode(stem).is_none() && ts.iter().any(|w| kind(w) && !matches!(w.as_str(), "op" | "ed" | "sp" | "nc")))
}

/// Where the episode's number starts and ends in a (plain) name: "S01E05",
/// "E05" / "EP 05", or the number itself. The show's name is before it, the
/// episode's title after it.
fn marker(t: &str, episode: u32) -> Option<(usize, usize)> {
    let b = t.to_ascii_lowercase().into_bytes();
    let alnum = |i: usize| b.get(i).is_some_and(u8::is_ascii_alphanumeric);
    let digits = |from: usize| {
        let mut j = from;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        j
    };
    let value = |a: usize, z: usize| std::str::from_utf8(&b[a..z]).ok().and_then(|x| x.parse::<u32>().ok());
    // "v2" right after the number belongs to it.
    let version = |j: usize| if b.get(j) == Some(&b'v') && b.get(j + 1).is_some_and(u8::is_ascii_digit) && !alnum(j + 2) { j + 2 } else { j };
    // S01E05
    for i in 0..b.len() {
        if b[i] == b's' && (i == 0 || !alnum(i - 1)) {
            let j = digits(i + 1);
            if j > i + 1 && j - i <= 3 && b.get(j) == Some(&b'e') {
                let k = digits(j + 1);
                if k > j + 1 && k - j <= 5 {
                    return Some((i, version(k)));
                }
            }
        }
    }
    // E05, EP05, Ep 05, Episode 05
    for i in 0..b.len() {
        if b[i] != b'e' || (i > 0 && alnum(i - 1)) {
            continue;
        }
        let mut j = i + 1;
        let word = if b[j..].starts_with(b"pisode") {
            j += 6;
            true
        } else if b.get(j) == Some(&b'p') {
            j += 1;
            true
        } else {
            false
        };
        if word && b.get(j).is_some_and(|c| matches!(c, b' ' | b'.')) {
            j += 1;
        }
        let k = digits(j);
        if k > j && k - j <= 4 && !alnum(version(k)) && value(j, k) == Some(episode) {
            return Some((i, version(k)));
        }
    }
    // The number on its own: the one after a dash if there is one ("Show 2 -
    // 02 - Title"), else the last.
    let mut found: Vec<(usize, usize, bool)> = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if !b[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let k = digits(i);
        if (i == 0 || !alnum(i - 1)) && k - i <= 4 && !alnum(version(k)) && value(i, k) == Some(episode) {
            let before = t[..i].trim_end();
            found.push((i, version(k), before.ends_with('-') || before.ends_with('–')));
        }
        i = k;
    }
    found.iter().find(|f| f.2).or(found.last()).map(|f| (f.0, f.1))
}

/// The show a file's own name says it is of, before the episode's number
/// (letters and digits only): "[Grp] Sousou no Frieren - 05" gives
/// "sousounofrieren", "S01E05 - Title" gives "".
fn show_in(stem: &str, episode: u32) -> String {
    let t = plain(stem);
    match marker(&t, episode) {
        Some((start, _)) => squash(&t[..start]),
        None => String::new(),
    }
}

/// The episode title a file's own name carries after its number, if it has
/// one: "Show - 05 - The Raid" and "Show.S01E05.The.Raid.1080p.WEB-DL" give
/// "The Raid"; "[Group] Show - 05 [1080p]" gives none.
fn own_title(stem: &str, episode: u32, show: &[String]) -> Option<String> {
    let t = plain(stem);
    let scene = !stem.trim().contains(' ');
    let rest = &t[marker(&t, episode)?.1..];
    let mut kept: Vec<&str> = Vec::new();
    for w in rest.split_whitespace() {
        let l = w.to_lowercase();
        let l = l.trim_matches(|c: char| !c.is_alphanumeric());
        // What follows a title in a release name: "1080p", and in a scene
        // name its other tags.
        let size = l.len() >= 4 && l.ends_with('p') && l[..l.len() - 1].bytes().all(|b| b.is_ascii_digit());
        let tag = scene && matches!(l, "repack" | "proper" | "uncensored" | "uncut" | "bluray" | "bdrip" | "brrip" | "bd" | "remux" | "web" | "webrip" | "web-dl" | "webdl" | "hdtv" | "dvdrip" | "hevc" | "x264" | "x265" | "h264" | "h265" | "multi" | "dual");
        if size || tag {
            break;
        }
        kept.push(w);
    }
    let title = kept.join(" ");
    let title = safe(title.trim_matches(|c: char| c.is_whitespace() || matches!(c, '-' | '–' | '_' | ':' | '.')));
    let key = squash(&title);
    let named = !key.is_empty() && title.chars().any(char::is_alphabetic) && !matches!(key.as_str(), "end" | "final" | "finale") && !show.contains(&key);
    named.then_some(title)
}

/// A name without the bracketed tags at its end ("Title (Asinine) Crisis
/// [Dual Audio] [1080p]" -> "Title (Asinine) Crisis").
fn without_tags(stem: &str) -> &str {
    let mut t = stem.trim_end();
    while let Some(open) = match t.chars().last() {
        Some(']') => t.rfind('['),
        Some(')') => t.rfind('('),
        _ => None,
    } {
        t = t[..open].trim_end();
    }
    t
}

/// A folder's name says the show (one of its AniList `titles`, letters and
/// digits only): "Shangri-La Frontier (2023)", "Call of the Night (2022) -
/// Season 1", "[Anime Time] Bleach Complete Series & Movies"; not "anime".
fn names_show(folder: &str, titles: &[String]) -> bool {
    let show = squash(&series_name(folder));
    let whole = squash(&clean_title(folder));
    titles.iter().any(|t| show == *t || whole.starts_with(t.as_str()))
}

/// The episode title a file's name carries after its number, to show where
/// AniList has none: "S01E05 - The Raid.mkv" gives "The Raid". `names` are
/// the show's names: a file "titled" with one of them only isn't titled.
pub fn title_in_name(file: &str, episode: u32, names: &[&str]) -> Option<String> {
    let stem = Path::new(file).file_stem()?.to_string_lossy().into_owned();
    let names: Vec<String> = names.iter().map(|n| squash(n)).filter(|n| !n.is_empty()).collect();
    own_title(&stem, episode, &names)
}

/// A file name of `limit` characters at most. What follows its first `keep`
/// characters (the show and the episode's number), the episode's title, is
/// cut where one of its parts ends (" - "), else at a word; with no room for
/// any of it only those first characters stay.
fn shorten(name: &str, keep: usize, limit: usize) -> String {
    if name.chars().count() <= limit {
        return name.to_string();
    }
    let head: String = name.chars().take(keep).collect();
    let Some(title) = name[head.len()..].strip_prefix(" - ") else { return head };
    let fits = |out: &str, more: &str| out.chars().count() + more.chars().count() <= limit;
    // As many of its parts as fit...
    let mut out = head.clone();
    for part in title.split(" - ") {
        let more = format!(" - {part}");
        if !fits(&out, &more) {
            break;
        }
        out.push_str(&more);
    }
    if out.len() > head.len() {
        return out;
    }
    // ...or as many words of the first one.
    let mut out = format!("{head} -");
    for word in title.split(" - ").next().unwrap_or_default().split(' ') {
        let more = format!(" {word}");
        if !fits(&out, &more) {
            break;
        }
        out.push_str(&more);
    }
    if out.len() > head.len() + 2 { out.trim_end_matches([' ', '.', ',', '-']).to_string() } else { head }
}

/// A title AniList really has for an episode: not "Untitled", "TBA" or
/// "Episode 5".
pub(crate) fn real_title(t: &str) -> bool {
    let ws = words(t);
    let placeholder = match ws.as_slice() {
        [] => true,
        [one] => matches!(one.as_str(), "untitled" | "tba" | "tbd" | "tbc"),
        [first, n] => first == "episode" && n.bytes().all(|b| b.is_ascii_digit()),
        _ => false,
    };
    !placeholder
}

/// Two titles of an episode read alike: a third of their words (the small
/// ones aside) are the same. Different translations still pass; another
/// show's titles don't.
pub(crate) fn alike(a: &str, b: &str) -> bool {
    let set = |t: &str| -> HashSet<String> { words(t).into_iter().filter(|w| !matches!(w.as_str(), "the" | "a" | "an" | "of" | "to" | "and" | "in" | "on" | "is" | "for" | "no" | "wa")).collect() };
    let (x, y) = (set(a), set(b));
    if x.is_empty() || y.is_empty() {
        return squash(a) == squash(b);
    }
    let both = x.intersection(&y).count();
    both * 3 >= x.union(&y).count()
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

/// One episode file of a season's folder.
struct Ep {
    path: String,
    old: String,
    stem: String,
    ext: String,
    number: u32,
    /// The season its own name marks (S02E05 -> 2).
    marked: Option<u32>,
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

/// A path as `in_use` compares it: lower case, backslashes, none at the end.
pub fn busy_key(path: &str) -> String {
    norm(path).to_lowercase()
}

/// `path` is one of the paths in use (each a `busy_key`), is a folder with
/// one in it, or is in one that is a folder (the download folder stands in
/// for the files of torrents that haven't started yet).
pub fn in_use(busy: &[String], path: &str) -> bool {
    let p = busy_key(path);
    busy.iter().any(|b| *b == p || inside(b, &p) || inside(&p, b))
}

/// What renaming each series would do. Nothing is changed. `busy` says a
/// path is in use: a torrent's file, a folder with one in it, the episode
/// playing.
pub fn plan(series: &[Series], shows: &[Show], roots: &[String], busy: &dyn Fn(&str) -> bool) -> Vec<Plan> {
    let roots: Vec<String> = roots.iter().map(|r| norm(r)).collect();
    let paths: Vec<String> = shows.iter().map(|s| norm(&s.key)).collect();
    let mut owner = vec![usize::MAX; shows.len()];
    for (si, s) in series.iter().enumerate() {
        for &i in &s.members {
            owner[i] = si;
        }
    }
    series.iter().enumerate().map(|(si, s)| plan_one(si, s, shows, &paths, &owner, &roots, busy)).collect()
}

fn plan_one(si: usize, s: &Series, shows: &[Show], paths: &[String], owner: &[usize], roots: &[String], busy: &dyn Fn(&str) -> bool) -> Plan {
    let members = &s.members;
    let lead = members[0];
    if members.iter().any(|&i| shows[i].tmdb) {
        return Plan {
            title: if s.name.is_empty() { leaf(&paths[lead]).to_string() } else { s.name.clone() },
            notes: vec!["Its info comes from TMDB (a Films and TV folder): VRV renames to AniList’s names only.".into()],
            tmdb: true,
            ..Plan::default()
        };
    }
    let matched = |i: usize| shows[i].anilist.is_some() && !safe(&shows[i].title).is_empty();
    // Whose AniList title names the show: a lone folder's own; else the first
    // season's when AniList has it as a series; else a folder's whose AniList
    // title is the name the folders themselves give. (A first season matched
    // to a movie, or to nothing, doesn't name the show.)
    let source = if members.len() == 1 {
        Some(lead).filter(|&i| matched(i))
    } else if matched(lead) && as_series(&shows[lead].format) {
        Some(lead)
    } else {
        members.iter().copied().find(|&i| matched(i) && !s.name.is_empty() && squash(&shows[i].title) == squash(&s.name))
    };
    let Some(src) = source else {
        return Plan {
            title: if s.name.is_empty() { leaf(&paths[lead]).to_string() } else { s.name.clone() },
            notes: vec!["AniList hasn’t matched this show (or its first season): open it, use Find on AniList or Fix match, then come back.".into()],
            ..Plan::default()
        };
    };
    let title = safe(&shows[src].title);
    // "Title (Year)"; a title that ends in the year already says it once
    // ("Hunter x Hunter (2011)").
    let named = match shows[src].year {
        Some(y) if !title.ends_with(&format!("({y})")) => format!("{title} ({y})"),
        _ => title.clone(),
    };
    let mut plan = Plan { title: named.clone(), ..Plan::default() };

    // The names the show goes by (letters and digits only): what its folders
    // call it, and AniList's titles for them.
    let mut names: Vec<String> = vec![squash(&s.name), squash(&shows[src].title), squash(&shows[src].romaji)];
    names.extend(members.iter().flat_map(|&i| [squash(&series_name(leaf(&paths[i]))), squash(&shows[i].title), squash(&shows[i].romaji)]));
    names.retain(|n| n.len() >= 3);

    // The episodes of the season folders and the main one.
    let mut seasons: Vec<Season> = Vec::new();
    for (p, &i) in members.iter().enumerate() {
        let season = match &s.parts[p] {
            Part::Season(n, _) => *n,
            Part::Main => 1,
            _ => continue,
        };
        let sh = &shows[i];
        let (mut eps, mut unnumbered, mut extras) = (Vec::new(), 0, 0);
        for (file, number) in &sh.files {
            let path = norm(file);
            let old = leaf(&path).to_string();
            let (stem, ext) = match old.rsplit_once('.') {
                Some((st, x)) => (st.to_string(), format!(".{x}")),
                None => (old.clone(), String::new()),
            };
            if extra_file(&stem) {
                extras += 1;
            } else if let Some(number) = *number {
                eps.push(Ep { marked: season_of(&path), path, old, stem, ext, number });
            } else {
                unnumbered += 1;
            }
        }
        // Files named for another show: a folder of loose episodes of several
        // shows that AniList matched to one of them. They aren't this show's
        // to name. (One name VRV doesn't know on every file of the folder,
        // "HxH - 001", is this show under another name.)
        let keys: Vec<String> = eps.iter().map(|e| show_in(&e.stem, e.number)).collect();
        let known = |k: &str| k.len() < 3 || names.iter().any(|n| n.starts_with(k) || k.starts_with(n.as_str()));
        let unknown: Vec<&str> = keys.iter().map(String::as_str).filter(|k| !known(k)).collect();
        let alias = unknown.len() == keys.iter().filter(|k| k.len() >= 3).count() && unknown.iter().all(|k| k.starts_with(unknown[0]) || unknown[0].starts_with(*k));
        let strange: Vec<bool> = keys.iter().map(|k| !alias && !known(k)).collect();
        let total = eps.len();
        let mut is_strange = strange.iter();
        eps.retain(|_| !*is_strange.next().unwrap_or(&false));
        let strangers = total - eps.len();
        // A later season numbered across the whole show ("Season 13" holds
        // episode 252): its files carry no season, start past 1, and don't
        // fit in the season AniList has for the folder.
        let plain_numbers: Vec<u32> = eps.iter().filter(|e| e.marked.is_none()).map(|e| e.number).collect();
        let fits = sh.anilist.is_some() && sh.episodes.is_some_and(|n| plain_numbers.iter().all(|&x| i64::from(x) <= n));
        let across = season >= 2 && plain_numbers.iter().min().is_some_and(|&low| low > 1) && !fits;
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
        let mut marks: Vec<u32> = shows[i].files.iter().filter_map(|f| season_of(&f.0)).filter(|&x| x > 0).collect();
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
        let mut numbers: Vec<u32> = s.parts.iter().filter_map(|p| match p {
            Part::Season(n, _) => Some(*n),
            Part::Main => Some(1),
            _ => None,
        }).collect();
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
            // A part AniList has as an entry of its own.
            Part::Named(_) if matched(i) && shows[i].anilist != shows[src].anilist => Some(safe(&shows[i].title)),
            _ => None,
        };
        if let Some(n) = new {
            wants.push((path.clone(), n));
        }
    }
    let mut taken: HashSet<String> = HashSet::new();
    for (old, new) in wants {
        let Some(dir) = parent(&old) else { continue };
        let to = format!("{dir}\\{new}");
        let name = leaf(&old);
        if to == old {
            continue;
        }
        if roots.iter().any(|r| same(r, &old) || inside(r, &old)) {
            plan.notes.push(format!("“{name}” keeps its name: a library folder is in it."));
        } else if mixed.iter().any(|m| same(m, &old)) {
            plan.notes.push(format!("“{name}” keeps its name: most of the files in it are named for other shows."));
        } else if busy(&old) {
            plan.notes.push(format!("“{name}” keeps its name: a torrent or the player is using something in it."));
        } else if !taken.insert(to.to_lowercase()) {
            plan.notes.push(format!("“{name}” keeps its name: another folder becomes “{new}”."));
        } else if !same(&to, &old) && Path::new(&to).exists() {
            plan.notes.push(format!("“{name}” keeps its name: “{new}” is there already."));
        } else {
            plan.folders.push(Item { from: old, to, folder: true });
        }
    }

    // One way of numbering for the whole show: straight through ("E252")
    // when a season's numbers run on from the ones before, else by season
    // ("S02E05"). A file that marks its own season keeps it. The number comes
    // first and the episode's title after it; the folders name the show.
    let digits = |n: u32| if n >= 1000 { 4 } else if n >= 100 { 3 } else { 2 };
    let straight = seasons.iter().any(|m| m.across);
    let straight_width = digits(seasons.iter().flat_map(|m| m.eps.iter().filter(|e| e.marked.is_none()).map(|e| e.number)).max().unwrap_or(0));
    // Where each folder is once this show's folders have their new names: a
    // new file name has to fit there (the folders are renamed first).
    let renamed = sequence(&plan.folders.iter().collect::<Vec<_>>(), &[]);
    // AniList's titles for the show, without a year ("Hunter x Hunter (2011)").
    let titles: Vec<String> = members.iter().flat_map(|&i| [squash(&clean_title(&shows[i].title)), squash(&clean_title(&shows[i].romaji))]).filter(|n| n.len() >= 3).collect();
    for m in &seasons {
        let (season, sh, dir) = (m.season, &shows[m.i], &paths[m.i]);
        let folder = leaf(dir);
        let new_dir = moved(&renamed, dir).unwrap_or_else(|| dir.clone());
        // The folders name the show ("Title (Year)\Season 02", "Bleach
        // Complete Series\Season 13"), so a file starts with its episode;
        // loose in a library folder or in one named otherwise, it keeps the
        // show's name in front ("Title - S01E05 - Episode title").
        let by_folder = [Some(new_dir.as_str()), parent(&new_dir)].into_iter().flatten().any(|d| names_show(leaf(d), &titles));
        // The AniList entry the folder is matched to is this season's own
        // when no lower season among the folders shares it (season 2 and 3
        // are often matched to the first season's entry).
        let lower = members.iter().enumerate().any(|(q, &j)| j != m.i && shows[j].anilist == sh.anilist && matches!(&s.parts[q], Part::Season(n, _) if *n < season));
        let own_entry = sh.anilist.is_some() && !lower;
        // Its episode titles are this folder's only then, and for a later
        // season only from an entry whose title names that season.
        let titled = own_entry && as_series(&sh.format) && !m.across && (season == 1 || season_named(&sh.title) == Some(season));
        if own_entry {
            let count = m.eps.iter().filter(|e| e.marked.is_none_or(|x| x == season)).count() as i64;
            if let Some(n) = sh.episodes.filter(|n| *n > 0 && count > *n) {
                plan.warnings.push(format!("“{folder}” has {count} episodes but AniList lists {n} for “{}”: check the match (Fix match) before renaming.", sh.title));
            }
            // A first season's folder that gives a year: the entry's.
            let years = years_in(folder);
            if let Some(y) = sh.year.filter(|y| season == 1 && !years.is_empty() && !years.iter().any(|x| (x - y).abs() <= 1)) {
                plan.warnings.push(format!("“{folder}” says {}, but AniList’s “{}” is from {y}: check the match (Fix match) before renaming.", years[0], sh.title));
            }
        }
        let others: Vec<String> = std::fs::read_dir(dir)
            .map(|d| d.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_file())).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
            .unwrap_or_default();
        let videos: HashSet<String> = sh.files.iter().map(|f| leaf(&norm(&f.0)).to_lowercase()).collect();
        let width = digits(m.eps.iter().map(|e| e.number).max().unwrap_or(0));
        let (mut in_use, mut twice, mut there) = (0, 0, 0);
        // Files with a title of their own that AniList titles too: (how many, how many read alike).
        let (mut both, mut same_title) = (0, 0);
        let mut planned: Vec<(Item, Vec<Item>)> = Vec::new();
        for e in &m.eps {
            if busy(&e.path) {
                in_use += 1;
                continue;
            }
            // The title: AniList's when it has a real one for this file,
            // else the one the file's name has already.
            let own = own_title(&e.stem, e.number, &names);
            let theirs = sh.episode_titles.get(&e.number).filter(|t| titled && e.marked.is_none_or(|x| x == season) && real_title(t)).map(|t| safe(t)).filter(|t| !t.is_empty());
            if let (Some(a), Some(b)) = (&own, &theirs) {
                both += 1;
                same_title += usize::from(alike(a, b));
            }
            let base = match (e.marked, by_folder) {
                (None, true) if straight => format!("E{:0w$}", e.number, w = straight_width),
                (None, false) if straight => format!("{title} - {:0w$}", e.number, w = straight_width),
                (_, true) => format!("S{:02}E{:0w$}", e.marked.unwrap_or(season), e.number, w = width),
                (_, false) => format!("{title} - S{:02}E{:0w$}", e.marked.unwrap_or(season), e.number, w = width),
            };
            let mut name = match theirs.or(own) {
                Some(t) => format!("{base} - {t}"),
                None => base.clone(),
            };
            // Some episode titles are a paragraph: 150 characters at most,
            // and a whole path that every Windows program still takes.
            let room = 250usize.saturating_sub(new_dir.chars().count() + e.ext.chars().count() + 1);
            name = shorten(&name, base.chars().count(), room.min(150));
            if format!("{name}{}", e.ext) == e.old {
                continue;
            }
            // Named so already, with tags of its own after the title
            // ("S02E26 - Title [Dual Audio] [1080p]"): it keeps them. Not
            // "S01E01-Title [CRC]", nor a doubled ".mkv".
            let after = e.stem.get(..base.len()).filter(|h| h.eq_ignore_ascii_case(&base)).map(|_| &e.stem[base.len()..]);
            let doubled = ["mkv", "mp4", "avi", "m4v", "mov", "webm"].iter().any(|x| e.stem.to_ascii_lowercase().ends_with(&format!(".{x}")));
            if after.is_some_and(|a| a.starts_with(" - ") || a.starts_with(" [") || a.starts_with(" (")) && !doubled && squash(without_tags(&e.stem)) == squash(&name) {
                continue;
            }
            // The files named after it follow: "Episode.en.ass", "Episode.srt".
            let mut side = Vec::new();
            for o in &others {
                let l = o.to_lowercase();
                let after = o.len() > e.stem.len() && o.as_bytes()[e.stem.len()] == b'.' && o.get(..e.stem.len()).is_some_and(|h| same(h, &e.stem));
                if after && l != e.old.to_lowercase() && !videos.contains(&l) && !busy(&format!("{dir}\\{o}")) {
                    side.push(Item { from: format!("{dir}\\{o}"), to: format!("{dir}\\{name}{}", &o[e.stem.len()..]), folder: false });
                }
            }
            planned.push((Item { from: e.path.clone(), to: format!("{dir}\\{name}{}", e.ext), folder: false }, side));
        }
        // The files' own episode titles are another show's: a wrong match.
        if both >= 3 && same_title * 3 < both {
            plan.warnings.push(format!("The episode titles in “{folder}” don’t read like AniList’s for “{}”: check the match (Fix match) before renaming.", sh.title));
        }
        let mut targets: HashMap<String, usize> = HashMap::new();
        for (v, _) in &planned {
            *targets.entry(v.to.to_lowercase()).or_default() += 1;
        }
        for (v, side) in planned {
            if targets[&v.to.to_lowercase()] > 1 {
                twice += 1;
            } else if !same(&v.to, &v.from) && Path::new(&v.to).exists() {
                there += 1;
            } else {
                plan.episodes += 1;
                plan.files.push(v);
                plan.files.extend(side.into_iter().filter(|x| same(&x.to, &x.from) || !Path::new(&x.to).exists()));
            }
        }
        let mut note = |n: usize, why: &str| {
            if n > 0 {
                plan.notes.push(format!("{n} file{} in “{folder}” keep{} {} name: {why}.", if n == 1 { "" } else { "s" }, if n == 1 { "s" } else { "" }, if n == 1 { "its" } else { "their" }));
            }
        };
        note(m.unnumbered, "VRV can’t tell which episode");
        note(m.extras, if m.extras == 1 { "its name says a special or an extra, not an episode" } else { "their names say specials or extras, not episodes" });
        note(m.strangers, if m.strangers == 1 { "it is named for another show" } else { "they are named for other shows" });
        note(in_use, "a torrent or the player is using");
        note(twice, "two would get the same name");
        note(there, "a file with the new name is there already");
    }
    plan.on = plan.warnings.is_empty() && !(plan.folders.is_empty() && plan.files.is_empty());
    plan
}

fn rename_one(item: &Item, done: &mut Vec<Item>, errors: &mut Vec<String>) {
    if !same(&item.from, &item.to) && Path::new(&item.to).exists() {
        errors.push(format!("“{}” is there already, so “{}” kept its name.", leaf(&item.to), leaf(&item.from)));
        return;
    }
    match std::fs::rename(&item.from, &item.to) {
        Ok(()) => done.push(item.clone()),
        Err(e) => errors.push(format!("“{}” kept its name: {e}", leaf(&item.from))),
    }
}

/// These renames in the order to do them, each written as its path is by
/// then: the folders first, from the top down, then the files. A plan names
/// everything by the paths of now; here a file in a folder that gets a new
/// name is found under that new name.
fn sequence(folders: &[&Item], files: &[&Item]) -> Vec<Item> {
    let mut folders = folders.to_vec();
    folders.sort_by_key(|f| f.from.matches('\\').count());
    let mut out: Vec<Item> = Vec::new();
    for f in folders.into_iter().chain(files.iter().copied()) {
        let from = moved(&out, &f.from).unwrap_or_else(|| f.from.clone());
        let to = match parent(&from) {
            Some(dir) => format!("{dir}\\{}", leaf(&f.to)),
            None => f.to.clone(),
        };
        out.push(Item { from, to, folder: f.folder });
    }
    out
}

/// The renames of these plans in the order to do them (see `sequence`):
/// folders first, so a long new file name only ever goes into a folder that
/// has its new name already. What came into use since the plan was made
/// (`busy`) is left out, and said.
pub fn order(plans: &[&Plan], busy: &dyn Fn(&str) -> bool) -> (Vec<Item>, Vec<String>) {
    let mut late = Vec::new();
    let mut free = |i: &&Item| {
        if busy(&i.from) {
            late.push(format!("“{}” kept its name: a torrent or the player is using {}.", leaf(&i.from), if i.folder { "something in it" } else { "it" }));
        }
        !busy(&i.from)
    };
    let folders: Vec<&Item> = plans.iter().flat_map(|p| p.folders.iter()).filter(&mut free).collect();
    let files: Vec<&Item> = plans.iter().flat_map(|p| p.files.iter()).filter(&mut free).collect();
    (sequence(&folders, &files), late)
}

/// Does these renames, in order. When a folder can't have its new name, what
/// is in it stays as it is (its renames were written for the new name, and a
/// long file name doesn't go into a folder still under its long old one).
/// What was done, in that order, and what couldn't be.
pub fn apply(items: &[Item]) -> (Vec<Item>, Vec<String>) {
    let (mut done, mut errors) = (Vec::new(), Vec::new());
    // The folders that kept their old names, by the new ones.
    let mut stuck: Vec<&str> = Vec::new();
    let mut waiting = 0;
    for item in items {
        if stuck.iter().any(|s| inside(&item.from, s)) {
            waiting += 1;
            continue;
        }
        let before = done.len();
        rename_one(item, &mut done, &mut errors);
        if item.folder && done.len() == before {
            stuck.push(&item.to);
        }
    }
    if waiting > 0 {
        errors.push(format!("{waiting} name{} in {} stayed as {} with it.", if waiting == 1 { "" } else { "s" }, if stuck.len() == 1 { "that folder" } else { "those folders" }, if waiting == 1 { "it was" } else { "they were" }));
    }
    (done, errors)
}

/// Which of these renames (in the order they were to be done) did happen:
/// a rename's new name is there and its old one isn't, seen through the
/// folder renames after it. For a rename VRV was closed in the middle of.
pub fn applied(items: &[Item]) -> Vec<Item> {
    let mut done: Vec<Item> = Vec::new();
    for d in items.iter().rev() {
        let now = |p: &str| moved(&done, p).unwrap_or_else(|| p.to_string());
        let (from, to) = (now(&d.from), now(&d.to));
        if Path::new(&to).exists() && (same(&from, &to) || !Path::new(&from).exists()) {
            done.insert(0, d.clone());
        }
    }
    done
}

/// A path as the window shows it: from its library folder down.
pub fn below(path: &str, roots: &[String]) -> String {
    let p = norm(path);
    match roots.iter().map(|r| norm(r)).filter(|r| inside(&p, r)).max_by_key(|r| r.len()) {
        Some(r) => p[r.len() + 1..].to_string(),
        None => p,
    }
}

/// The last part of a path.
pub fn name(path: &str) -> &str {
    leaf(path.trim_end_matches(['\\', '/']))
}

/// Where a path is after these renames (in the order they were done), when
/// one of them moved it: VRV's records of a file or folder move with it.
pub fn moved(done: &[Item], path: &str) -> Option<String> {
    let mut p = norm(path);
    let mut touched = false;
    for d in done {
        if same(&p, &d.from) {
            p = d.to.clone();
            touched = true;
        } else if d.folder && inside(&p, &d.from) {
            p = format!("{}{}", d.to, &p[d.from.len()..]);
            touched = true;
        }
    }
    touched.then_some(p)
}

/// Puts the names back, last rename first: the files, then their folders
/// from the deepest up. A name stays when it is in use (`busy`) or its old
/// name is taken, and then the folders it is in keep their new names too
/// (what is left to undo names them). What isn't where the rename left it
/// any more (you moved or renamed it since) is dropped: there is nothing to
/// put back. The renames back that were done, what couldn't be and why, and
/// the entries of `done` still to undo.
pub fn undo(done: &[Item], busy: &dyn Fn(&str) -> bool) -> (Vec<Item>, Vec<String>, Vec<Item>) {
    let (mut back, mut errors, mut left): (Vec<Item>, Vec<String>, Vec<Item>) = (Vec::new(), Vec::new(), Vec::new());
    let (mut waiting, mut gone) = (0, 0);
    for d in done.iter().rev() {
        if d.folder && left.iter().any(|l| inside(&l.to, &d.to)) {
            waiting += 1;
            left.push(d.clone());
            continue;
        }
        if !Path::new(&d.to).exists() {
            gone += 1;
            continue;
        }
        if busy(&d.to) {
            errors.push(format!("“{}” keeps its name for now: a torrent or the player is using {}.", leaf(&d.to), if d.folder { "something in it" } else { "it" }));
        } else {
            let before = back.len();
            rename_one(&Item { from: d.to.clone(), to: d.from.clone(), folder: d.folder }, &mut back, &mut errors);
            if back.len() > before {
                continue;
            }
        }
        left.push(d.clone());
    }
    left.reverse();
    if waiting > 0 {
        errors.push(format!("{waiting} folder{} with {} in {} keep{} {} name until then.", if waiting == 1 { "" } else { "s" }, if left.len() - waiting == 1 { "it" } else { "them" }, if waiting == 1 { "it" } else { "them" }, if waiting == 1 { "s" } else { "" }, if waiting == 1 { "its" } else { "their" }));
    }
    if gone > 0 {
        errors.push(format!("{gone} file{} or folder{} {} where the rename left {}: nothing to put back there.", if gone == 1 { "" } else { "s" }, if gone == 1 { "" } else { "s" }, if gone == 1 { "isn’t" } else { "aren’t" }, if gone == 1 { "it" } else { "them" }));
    }
    (back, errors, left)
}

/// One press of Rename, for Undo: what it renamed ("Bleach (2004)", "12
/// shows") and its renames in the order they were done.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Batch {
    pub what: String,
    pub items: Vec<Item>,
    /// "rename" or "undo" while VRV is doing that (written before it starts,
    /// with the renames it is about to do), else empty. Still set when VRV
    /// starts: it was closed in the middle (see `recover`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub doing: String,
}

/// For a rename or an undo VRV was closed in the middle of: the renames that
/// did happen (VRV's records move with them), and the batch as Undo should
/// see it from here on (what is renamed and can be put back).
pub fn recover(batch: &mut Batch) -> Vec<Item> {
    match std::mem::take(&mut batch.doing).as_str() {
        "rename" => {
            batch.items = applied(&batch.items);
            batch.items.clone()
        }
        "undo" => {
            let back: Vec<Item> = batch.items.iter().rev().map(|d| Item { from: d.to.clone(), to: d.from.clone(), folder: d.folder }).collect();
            let undone = applied(&back);
            batch.items.retain(|d| !undone.iter().any(|u| u.from == d.to && u.to == d.from));
            undone
        }
        _ => Vec::new(),
    }
}

/// How many presses of Rename can be undone, the last one first.
const KEPT: usize = 20;

/// The renames VRV did, for Undo.
pub fn log_path(data_dir: &Path) -> PathBuf {
    data_dir.join("renames.json")
}

pub fn save_log(data_dir: &Path, log: &[Batch]) {
    let log: Vec<&Batch> = log.iter().filter(|b| !b.items.is_empty()).collect();
    let log = &log[log.len().saturating_sub(KEPT)..];
    let path = log_path(data_dir);
    if log.is_empty() {
        let _ = std::fs::remove_file(path);
    } else if let Ok(json) = serde_json::to_vec_pretty(log) {
        // Written whole, then put in place: a log cut short would lose Undo.
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, json).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
}

pub fn load_log(data_dir: &Path) -> Vec<Batch> {
    std::fs::read(log_path(data_dir)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::series::{Folder, group};

    /// A library on disk: empty files where the names say.
    struct Lib {
        root: PathBuf,
        shows: Vec<Show>,
    }

    impl Lib {
        fn new(name: &str) -> Lib {
            let root = std::env::temp_dir().join(format!("vrv-rename-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            Lib { root, shows: Vec::new() }
        }

        fn path(&self, rel: &str) -> String {
            self.root.join(rel).to_string_lossy().into_owned()
        }

        fn touch(&self, rel: &str) {
            let p = self.root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"").unwrap();
        }

        /// A show folder with these episode files (name, number).
        fn show(&mut self, folder: &str, files: &[(&str, Option<u32>)], anilist: Option<(i64, &str, &str, i64, i64)>, titles: &[(u32, &str)]) {
            for (f, _) in files {
                self.touch(&format!("{folder}\\{f}"));
            }
            let (id, title, format, year, episodes) = anilist.map(|a| (Some(a.0), a.1, a.2, Some(a.3), Some(a.4))).unwrap_or((None, "", "", None, None));
            self.shows.push(Show {
                key: self.path(folder),
                files: files.iter().map(|(f, n)| (self.path(&format!("{folder}\\{f}")), *n)).collect(),
                anilist: id,
                title: title.into(),
                format: format.into(),
                romaji: String::new(),
                tmdb: false,
                year,
                episodes,
                episode_titles: titles.iter().map(|(n, t)| (*n, t.to_string())).collect(),
            });
        }

        fn roots(&self) -> Vec<String> {
            vec![self.root.to_string_lossy().into_owned()]
        }

        fn series(&self) -> Vec<Series> {
            let folders: Vec<Folder> = self
                .shows
                .iter()
                .map(|s| Folder { key: s.key.clone(), files: s.files.iter().map(|f| f.0.clone()).collect(), anilist: s.anilist, format: s.format.clone(), title: s.title.clone(), romaji: String::new(), tmdb: None, films_tv: false })
                .collect();
            group(&folders, &self.roots())
        }

        fn plans(&self, busy: &dyn Fn(&str) -> bool) -> Vec<Plan> {
            plan(&self.series(), &self.shows, &self.roots(), busy)
        }

        /// Every file and folder below the library, relative, sorted.
        fn tree(&self) -> Vec<String> {
            fn walk(dir: &Path, root: &Path, out: &mut Vec<String>) {
                for e in std::fs::read_dir(dir).unwrap().flatten() {
                    let p = e.path();
                    out.push(p.strip_prefix(root).unwrap().to_string_lossy().into_owned());
                    if p.is_dir() {
                        walk(&p, root, out);
                    }
                }
            }
            let mut out = Vec::new();
            walk(&self.root, &self.root, &mut out);
            out.sort();
            out
        }

        /// The plan's renames as "old -> new" names, relative to the library.
        fn lines(&self, items: &[Item]) -> Vec<String> {
            let rel = |p: &str| p[self.root.to_string_lossy().len() + 1..].to_string();
            items.iter().map(|i| format!("{} -> {}", rel(&i.from), leaf(&i.to))).collect()
        }
    }

    impl Drop for Lib {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    /// A library like the user's, in a folder of its own for each test (they
    /// run at the same time).
    fn library(name: &str) -> Lib {
        let mut l = Lib::new(name);
        let saga = "Saga of Tanya The evil";
        // Season 1 is matched to the movie; the TV entry is on season 2's folder.
        l.show(&format!("{saga}\\Season 1"), &[("Saga - S01E01 - The Devil.mkv", Some(1)), ("Saga - S01E02.mkv", Some(2))], Some((100878, "Saga of Tanya the Evil - the Movie -", "MOVIE", 2019, 1)), &[(1, "The Movie")]);
        l.touch(&format!("{saga}\\Season 1\\Saga - S01E01 - The Devil.en.ass"));
        l.show(&format!("{saga}\\Season 2"), &[("Saga.S02E01.mkv", Some(1))], Some((21613, "Saga of Tanya the Evil", "TV", 2017, 12)), &[(1, "The Devil of the Rhine")]);
        l.show(&format!("{saga}\\Specials"), &[("Saga - S00E15 - Movie.mkv", Some(15))], None, &[]);
        l.show(&format!("{saga}\\Trailers"), &[("Trailer 1.mkv", Some(1))], None, &[]);
        let night = Some((141391, "Call of the Night", "TV", 2022, 13));
        l.show("Call.of.the.Night.S01.1080p.BluRay", &[("Call.of.the.Night.S01E01.1080p.mkv", Some(1))], night, &[(1, "Night Flight")]);
        l.show("Call.of.the.Night.S02.1080p.BluRay", &[("Call.of.the.Night.S02E01.1080p.mkv", Some(1))], night, &[(1, "Night Flight")]);
        l.show("[Anime Time] Bleach Complete Series & Movies\\Season 1 - The Substitute", &[("Bleach - 07 - Greetings.mkv", Some(7))], None, &[]);
        l.show("[Anime Time] Bleach Complete Series & Movies\\Season 13 - Zanpakuto", &[("Bleach - 252 - Byakuya.mkv", Some(252))], None, &[]);
        l.show(
            "Bleach",
            &[("Bleach - 01 - A Shinigami is Born!.mkv", Some(1)), ("Bleach - 02.mkv", Some(2)), ("Bleach - 03 - Sibling Rivalry.mkv", Some(3)), ("Bleach - Special 1 - Jump Festa 2004.mkv", Some(1))],
            Some((269, "Bleach", "TV", 2004, 366)),
            &[(1, "A Shinigami Is Born!"), (2, "A Shinigami's Work: Part 2?"), (3, "Untitled")],
        );
        l.show("Unmatched Show", &[("Unmatched Show - 01.mkv", Some(1))], None, &[]);
        l
    }

    /// The plan for a library on disk with its metadata, written out: run it
    /// after a naming rule changes, on a copy of the library's names (this
    /// only reads, and the copy keeps it so). VRV_PLAN_DATA is a data folder
    /// (library.json's folders, metadata.json), VRV_PLAN_OUT the file to write:
    /// cargo test -p vrv plan_of_a_library_on_disk -- --ignored
    #[test]
    #[ignore]
    fn plan_of_a_library_on_disk() {
        let data = PathBuf::from(std::env::var("VRV_PLAN_DATA").expect("VRV_PLAN_DATA"));
        let out = std::env::var("VRV_PLAN_OUT").expect("VRV_PLAN_OUT");
        let store: crate::library::Store = serde_json::from_slice(&std::fs::read(data.join("library.json")).unwrap()).unwrap();
        let meta = crate::meta::MetaStore::load(&data);
        let view = store.view();
        let matched = |k: &str| meta.shows.get(k).filter(|m| m.id.is_some() && !m.not_found && meta.enabled);
        let folders: Vec<Folder> = view
            .shows
            .iter()
            .map(|s| {
                let m = matched(&s.key);
                Folder {
                    key: s.key.clone(),
                    files: s.episodes.iter().map(|e| e.file.clone()).collect(),
                    anilist: m.and_then(|m| m.id),
                    format: m.map(|m| m.format.clone()).unwrap_or_default(),
                    title: m.map(|m| m.title.clone()).unwrap_or_default(),
                    romaji: m.map(|m| m.romaji.clone()).unwrap_or_default(),
                    tmdb: None,
                    films_tv: false,
                }
            })
            .collect();
        let series = group(&folders, &view.folders);
        let shows: Vec<Show> = view
            .shows
            .iter()
            .map(|s| {
                let m = matched(&s.key);
                Show {
                    key: s.key.clone(),
                    files: s.episodes.iter().map(|e| (e.file.clone(), e.number)).collect(),
                    anilist: m.and_then(|m| m.id),
                    title: m.map(|m| m.title.clone()).unwrap_or_default(),
                    romaji: m.map(|m| m.romaji.clone()).unwrap_or_default(),
                    tmdb: false,
                    format: m.map(|m| m.format.clone()).unwrap_or_default(),
                    year: m.and_then(|m| m.year),
                    episodes: m.and_then(|m| m.episodes),
                    episode_titles: m.map(|m| m.episode_titles.clone()).unwrap_or_default(),
                }
            })
            .collect();
        let plans = plan(&series, &shows, &view.folders, &|_| false);
        let mut text = String::new();
        for p in &plans {
            if p.folders.is_empty() && p.files.is_empty() && p.warnings.is_empty() && p.notes.is_empty() {
                continue;
            }
            text += &format!("== {} (on: {}, {} episode(s))\n", p.title, p.on, p.episodes);
            for w in &p.warnings {
                text += &format!("  ! {w}\n");
            }
            for n in &p.notes {
                text += &format!("  - {n}\n");
            }
            for i in p.folders.iter().chain(&p.files) {
                text += &format!("  {} -> {}\n", i.from, leaf(&i.to));
            }
        }
        std::fs::write(&out, text).unwrap();
    }

    #[test]
    fn names_windows_takes() {
        assert_eq!(safe("Kaguya-sama: Love is War?"), "Kaguya-sama - Love is War");
        assert_eq!(safe("Re:ZERO -Starting Life in Another World-"), "Re-ZERO -Starting Life in Another World-");
        assert_eq!(safe("Fate/stay night  <UBW> \"x\"."), "Fate-stay night UBW 'x'");
        assert_eq!(safe("  ...  "), "");
    }

    #[test]
    fn plans_a_library() {
        let l = library("plan");
        let plans = l.plans(&|_| false);
        let by_title = |t: &str| plans.iter().find(|p| p.title == t).unwrap_or_else(|| panic!("no plan {t}: {:?}", plans.iter().map(|p| &p.title).collect::<Vec<_>>()));
        // Saga: named by the TV entry (the movie on season 1 doesn't name
        // it), one show folder, seasons numbered, no episode titles from a
        // wrong or unsure entry (an episode keeps the one its file has), the
        // subtitle file along, and a warning.
        let saga = by_title("Saga of Tanya the Evil (2017)");
        assert_eq!(l.lines(&saga.folders), ["Saga of Tanya The evil -> Saga of Tanya the Evil (2017)", "Saga of Tanya The evil\\Season 1 -> Season 01", "Saga of Tanya The evil\\Season 2 -> Season 02"]);
        assert_eq!(
            l.lines(&saga.files),
            [
                "Saga of Tanya The evil\\Season 1\\Saga - S01E01 - The Devil.mkv -> S01E01 - The Devil.mkv",
                "Saga of Tanya The evil\\Season 1\\Saga - S01E01 - The Devil.en.ass -> S01E01 - The Devil.en.ass",
                "Saga of Tanya The evil\\Season 1\\Saga - S01E02.mkv -> S01E02.mkv",
                "Saga of Tanya The evil\\Season 2\\Saga.S02E01.mkv -> S02E01.mkv",
            ]
        );
        assert_eq!(saga.episodes, 3);
        assert!(saga.warnings.len() == 1 && saga.warnings[0].contains("has 2 episodes but AniList lists 1") && !saga.on, "{:?}", saga.warnings);
        // Seasons side by side: each folder says its season; titles only for
        // the season the shared AniList entry is.
        let night = by_title("Call of the Night (2022)");
        assert_eq!(l.lines(&night.folders), ["Call.of.the.Night.S01.1080p.BluRay -> Call of the Night (2022) - Season 1", "Call.of.the.Night.S02.1080p.BluRay -> Call of the Night (2022) - Season 2"]);
        assert_eq!(
            l.lines(&night.files),
            [
                "Call.of.the.Night.S01.1080p.BluRay\\Call.of.the.Night.S01E01.1080p.mkv -> S01E01 - Night Flight.mkv",
                "Call.of.the.Night.S02.1080p.BluRay\\Call.of.the.Night.S02E01.1080p.mkv -> S02E01.mkv",
            ]
        );
        assert!(night.on && night.warnings.is_empty());
        // Bleach: the main folder is the show's; the batch folder and its
        // "Season N - arc" folders keep their names. "Season 13" holds
        // episode 252, so the show is numbered straight through: every
        // episode keeps its number, padded alike ("E007", "E252").
        // AniList's titles where it has real ones, else the file's own; the
        // special keeps its name.
        let bleach = by_title("Bleach (2004)");
        assert_eq!(l.lines(&bleach.folders), ["Bleach -> Bleach (2004)"]);
        assert_eq!(
            l.lines(&bleach.files),
            [
                "[Anime Time] Bleach Complete Series & Movies\\Season 1 - The Substitute\\Bleach - 07 - Greetings.mkv -> E007 - Greetings.mkv",
                "[Anime Time] Bleach Complete Series & Movies\\Season 13 - Zanpakuto\\Bleach - 252 - Byakuya.mkv -> E252 - Byakuya.mkv",
                "Bleach\\Bleach - 01 - A Shinigami is Born!.mkv -> E001 - A Shinigami Is Born!.mkv",
                "Bleach\\Bleach - 02.mkv -> E002 - A Shinigami's Work - Part 2.mkv",
                "Bleach\\Bleach - 03 - Sibling Rivalry.mkv -> E003 - Sibling Rivalry.mkv",
            ]
        );
        assert!(bleach.notes.iter().any(|n| n.contains("[Anime Time] Bleach Complete Series & Movies") && n.contains("several folders")), "{:?}", bleach.notes);
        assert!(bleach.notes.iter().any(|n| n.contains("1 file in “Bleach” keeps its name: its name says a special or an extra")), "{:?}", bleach.notes);
        assert!(bleach.on && bleach.warnings.is_empty(), "{:?}", bleach.warnings);
        // Not matched: nothing to rename, and why.
        let none = by_title("Unmatched Show");
        assert!(none.folders.is_empty() && none.files.is_empty() && !none.on && none.notes[0].contains("AniList hasn’t matched"));
    }

    #[test]
    fn leaves_films_and_tv_folders_alone() {
        let mut l = Lib::new("tmdb");
        l.show("Breaking.Bad.S01.1080p", &[("Breaking.Bad.S01E01.mkv", Some(1)), ("Breaking.Bad.S01E02.mkv", Some(2))], None, &[]);
        l.shows[0].tmdb = true;
        l.shows[0].title = "Breaking Bad".into();
        l.show("show", &[("Show - 01.mkv", Some(1))], Some((1, "Show", "TV", 2020, 12)), &[]);
        let plans = l.plans(&|_| false);
        let bb = plans.iter().find(|p| p.tmdb).expect("the TMDB show's plan");
        assert!(bb.folders.is_empty() && bb.files.is_empty() && !bb.on && bb.notes[0].contains("comes from TMDB"), "{bb:?}");
        // The AniList show beside it is renamed as before.
        let show = plans.iter().find(|p| !p.tmdb).unwrap();
        assert!(!show.files.is_empty() && !show.tmdb);
        let _ = std::fs::remove_dir_all(&l.root);
    }

    #[test]
    fn reads_a_file_name() {
        let show = [squash("Bleach")];
        let own = |stem: &str, e: u32| own_title(stem, e, &show);
        // The title after the number, whatever marks the number.
        assert_eq!(own("Bleach - 08 - June 17, a Memory of Rain", 8).as_deref(), Some("June 17, a Memory of Rain"));
        assert_eq!(own("Bleach - 06 - Fight to the Death! Ichigo vs. Ichigo", 6).as_deref(), Some("Fight to the Death! Ichigo vs. Ichigo"));
        assert_eq!(own("Berserk  E01 - The Branded Swordsman", 1).as_deref(), Some("The Branded Swordsman"));
        assert_eq!(own("S01E02-Chilly Apothecary [8BFEA0FA]", 2).as_deref(), Some("Chilly Apothecary"));
        assert_eq!(own("[Prof] S01E24 - To the Wandering, Blooming Flowers", 24).as_deref(), Some("To the Wandering, Blooming Flowers"));
        assert_eq!(own("Show 2 - 02 - Second Time", 2).as_deref(), Some("Second Time"));
        assert_eq!(own("S00E01 - Valentines of Crystal Polymorphism.mkv", 1).as_deref(), Some("Valentines of Crystal Polymorphism"));
        // What the show page shows for a file AniList has no title for.
        let names = ["Shangri-La Frontier", "Shangri-La Frontier: Kusoge Hunter, Kamige ni Idoman to su", "Season 01"];
        assert_eq!(title_in_name("E:\\Tv\\Shangri-La Frontier (2023)\\Season 01\\S01E01 - What Do You Play Games For.mkv", 1, &names).as_deref(), Some("What Do You Play Games For"));
        assert_eq!(title_in_name("E:\\Tv\\Season 01\\Shangri-La Frontier - S01E02 - Sword Saint and Black Wolf.mkv", 2, &names).as_deref(), Some("Sword Saint and Black Wolf"));
        assert_eq!(
            title_in_name("E:\\Tv\\Season 02\\S02E26 - Half-Naked Birdman and the Gang in Golem Paradise [en-US+ja-JP] [K0NL] [AV1] [Dual Audio] [1080p].mkv", 26, &names).as_deref(),
            Some("Half-Naked Birdman and the Gang in Golem Paradise")
        );
        assert_eq!(title_in_name("E:\\Tv\\Bleach\\E252 - Byakuya.mkv", 252, &["Bleach"]).as_deref(), Some("Byakuya"));
        for (file, e) in [("E:\\Tv\\Season 01\\S01E03.mkv", 3), ("E:\\Tv\\Bleach\\Bleach - 13 - Bleach.mkv", 13), ("E:\\Tv\\[SubsPlease] Frieren - 05 (1080p).mkv", 5)] {
            assert_eq!(title_in_name(file, e, &["Bleach", "Frieren"]), None, "{file}");
        }
        // A scene name: its dots are spaces, and its tags end the title.
        assert_eq!(own("Firefly.Wedding.S01E03.A.Guardian.Mouse.1080p.NF.WEB-DL.JPN.AAC2.0.H.264.MSubs-ToonsHub", 3).as_deref(), Some("A Guardian Mouse"));
        assert_eq!(own("Saga.of.Tanya.the.Evil.S02E12.Exit.REPACK.1080p.CR.WEB-DL.JPN.AAC2.0.H.264.MSubs-ToonsHub", 12).as_deref(), Some("Exit"));
        // No title of its own.
        for (stem, e) in [
            ("[Judas] Hunter x Hunter (2011) - S01E001", 1),
            ("[Judas] Rurouni Kenshin (2023) - S01E01v2", 1),
            ("[Cleo]Drifters_-_01_(Dual Audio_10bit_BD1080p_x265)", 1),
            ("[Reaktor] Serial Experiments Lain - E01 [1080p][x265][10-bit][Dual-Audio]", 1),
            ("Call.of.the.Night.S01E01.1080p.BluRay.10-Bit.Dual-Audio.FLAC2.0.x265-YURASUKA", 1),
            ("[Erai-raws] Hotaru no Yomeiri - 01 [1080p CR WEBRip HEVC AAC][MultiSub][22A470FD]", 1),
            ("[Anime Time] Kaguya Sama - Love Is War Season 2 - 01", 1),
            ("Bleach - 12 - END", 12),
            ("Bleach - 13 - Bleach", 13),
            ("Bleach", 1),
        ] {
            assert_eq!(own(stem, e), None, "{stem}");
        }
        // Specials and extras by their own names; an episode with such a
        // word in its title is an episode.
        for stem in ["Bleach - Special 1 - Jump Festa Anime Tour 2004 - Memories in the Rain", "Show - OVA 2", "[Grp] Show - NCED01 [1080p]", "Show SP1", "Show - OVA", "Show Trailer"] {
            assert!(extra_file(stem), "{stem}");
        }
        for stem in ["Bleach - 303 - Real World and Shinigami! The New Year Special!", "Bleach - 298 - Film! Festival! Shinigami Film Festival!", "Show - 05 - The Movie Star", "Show - S01E05", "Edens Zero - 03"] {
            assert!(!extra_file(stem), "{stem}");
        }
        // What isn't a title, what reads alike, the years a folder gives.
        assert!(real_title("The Black Swordsman") && real_title("Episode 5 Reloaded") && !real_title("Untitled") && !real_title("Episode 5") && !real_title("TBA") && !real_title(" "));
        assert!(alike("The Branded Swordsman", "The Black Swordsman") && alike("The Band of the Hawk", "Band of the Hawk") && alike("Ryozanpaku Where the Powerful Gather!", "Ryozanpaku: Where the Powerful Gather!"));
        assert!(!alike("Prologue to the Beginning and End", "Missing Link of the Annihilator -Absolute Zero-") && !alike("Time Travel Paranoia", "Epigraph of the Closed Curve"));
        assert_eq!(years_in("[Judas] Rurouni Kenshin (2023) (Season 01) [1080p][HEVC x265 10bit]"), [2023]);
        assert_eq!(years_in("Show [2016-2020] (BD 1080p)"), [2016, 2020]);
        assert!(years_in("Blade Runner 2049 (Season 1)").is_empty());
    }

    #[test]
    fn warns_about_matches_that_do_not_fit() {
        let mut l = Lib::new("fit");
        // The 2023 remake matched to the 1996 series: the folder's year says so.
        l.show(
            "[Judas] Rurouni Kenshin (2023) (Season 01) [1080p][HEVC x265 10bit]",
            &[("[Judas] Rurouni Kenshin (2023) - S01E01v2.mkv", Some(1)), ("[Judas] Rurouni Kenshin (2023) - S01E02v2.mkv", Some(2))],
            Some((45, "Rurouni Kenshin", "TV", 1996, 94)),
            &[(1, "The Handsome Swordsman of Legend")],
        );
        // Another show's episodes in the folder: their titles say so.
        l.show(
            "Steins;Gate 0 (2018)",
            &[
                ("Steins;Gate - S01E01 - Prologue to the Beginning and End.mkv", Some(1)),
                ("Steins;Gate - S01E02 - Time Travel Paranoia.mkv", Some(2)),
                ("Steins;Gate - S01E03 - Parallel World Paranoia.mkv", Some(3)),
                ("S00E01 - Valentines of Crystal Polymorphism.mkv.mkv", Some(1)),
            ],
            Some((21127, "Steins;Gate 0", "TV", 2018, 23)),
            &[(1, "Missing Link of the Annihilator -Absolute Zero-"), (2, "Epigraph of the Closed Curve -Closed Epigraph-"), (3, "Protocol of the Two-sided Gospel -X-Day Protocol-")],
        );
        // A long show: numbers padded alike.
        l.show("[Judas] Hunter x Hunter (2011) - Episodes 001-148", &[("[Judas] Hunter x Hunter (2011) - S01E001.mkv", Some(1)), ("[Judas] Hunter x Hunter (2011) - S01E148.mkv", Some(148))], Some((11061, "Hunter x Hunter (2011)", "TV", 2011, 148)), &[(1, "Departure × And × Friends")]);
        // Season 3's folder is matched to the first season's entry, as season
        // 1's is: nothing to count or compare it by.
        let kaguya = Some((101921, "Kaguya-sama: Love is War", "TV", 2019, 12));
        l.show("Kaguya\\Season 1", &[("Kaguya - 01.mkv", Some(1))], kaguya, &[]);
        l.show("Kaguya\\Season 03", &(1..=13).map(|n| (format!("Kaguya S3 - {n:02}.mkv"), Some(n))).collect::<Vec<_>>().iter().map(|(f, n)| (f.as_str(), *n)).collect::<Vec<_>>(), kaguya, &[]);
        let plans = l.plans(&|_| false);
        let by_title = |t: &str| plans.iter().find(|p| p.title == t).unwrap_or_else(|| panic!("no plan {t}: {:?}", plans.iter().map(|p| &p.title).collect::<Vec<_>>()));
        let kenshin = by_title("Rurouni Kenshin (1996)");
        assert!(!kenshin.on && kenshin.warnings.len() == 1 && kenshin.warnings[0].contains("says 2023, but AniList’s “Rurouni Kenshin” is from 1996"), "{:?}", kenshin.warnings);
        let steins = by_title("Steins;Gate 0 (2018)");
        assert!(!steins.on && steins.warnings.len() == 1 && steins.warnings[0].contains("The episode titles in “Steins;Gate 0 (2018)” don’t read like AniList’s for “Steins;Gate 0”"), "{:?}", steins.warnings);
        // (Its special keeps its own title, and loses the doubled ".mkv".)
        assert!(l.lines(&steins.files).contains(&"Steins;Gate 0 (2018)\\S00E01 - Valentines of Crystal Polymorphism.mkv.mkv -> S00E01 - Valentines of Crystal Polymorphism.mkv".to_string()), "{:?}", l.lines(&steins.files));
        // (AniList's title has the year already: it isn't said twice.)
        let hunter = by_title("Hunter x Hunter (2011)");
        assert!(hunter.on && hunter.warnings.is_empty(), "{:?}", hunter.warnings);
        assert_eq!(
            l.lines(&hunter.files),
            [
                "[Judas] Hunter x Hunter (2011) - Episodes 001-148\\[Judas] Hunter x Hunter (2011) - S01E001.mkv -> S01E001 - Departure × And × Friends.mkv",
                "[Judas] Hunter x Hunter (2011) - Episodes 001-148\\[Judas] Hunter x Hunter (2011) - S01E148.mkv -> S01E148.mkv",
            ]
        );
        let kaguya = by_title("Kaguya-sama - Love is War (2019)");
        assert!(kaguya.on && kaguya.warnings.is_empty(), "{:?}", kaguya.warnings);
        assert_eq!(l.lines(&kaguya.folders), ["Kaguya -> Kaguya-sama - Love is War (2019)", "Kaguya\\Season 1 -> Season 01"]);
        assert_eq!(kaguya.episodes, 14);
    }

    #[test]
    fn folders_that_are_not_one_season() {
        let mut l = Lib::new("mixed");
        // A folder of loose episodes of several seasons next to the seasons'
        // own folders: it keeps its name, and each file its season.
        let diaries = Some((161645, "The Apothecary Diaries", "TV", 2023, 24));
        l.show(
            "The Apothecary Diaries\\New folder",
            &[("The Apothecary Diaries - S01E01 - Maomao.mkv", Some(1)), ("The Apothecary Diaries - S01E02 - Chilly Apothecary.mkv", Some(2)), ("The Apothecary Diaries - S02E19 - Festival.mkv", Some(19)), ("The.Apothecary.Diaries.S03E01.1080p.CR.WEB-DL.mkv", Some(1))],
            diaries,
            &[(1, "Maomao"), (2, "Chilly Apothecary")],
        );
        l.show("The Apothecary Diaries\\The Apothecary Diaries S01 1080p Dual Audio BDRip", &[("S01E01-Maomao [6846AA97].mkv", Some(1))], diaries, &[(1, "Maomao")]);
        l.show("The Apothecary Diaries\\The Apothecary Diaries S02 1080p Dual Audio WEBRip", &[("S02E01-Maomao and Maomao [F878C427].mkv", Some(1))], Some((176301, "The Apothecary Diaries Season 2", "TV", 2025, 24)), &[]);
        // One season under two names, side by side: no "- Season 1" on it.
        let firefly = Some((185660, "Firefly Wedding", "TV", 2026, 12));
        l.show("Firefly Wedding", &[("Firefly.Wedding.S01E03.A.Guardian.Mouse.1080p.NF.WEB-DL.mkv", Some(3))], firefly, &[]);
        l.show("Hotaru no Yomeiri", &[("[SubsPlease] Hotaru no Yomeiri - 02 (1080p) [3DE42609].mkv", Some(2))], firefly, &[]);
        let plans = l.plans(&|_| false);
        let by_title = |t: &str| plans.iter().find(|p| p.title == t).unwrap_or_else(|| panic!("no plan {t}: {:?}", plans.iter().map(|p| &p.title).collect::<Vec<_>>()));
        let diaries = by_title("The Apothecary Diaries (2023)");
        assert_eq!(
            l.lines(&diaries.folders),
            [
                "The Apothecary Diaries -> The Apothecary Diaries (2023)",
                "The Apothecary Diaries\\The Apothecary Diaries S01 1080p Dual Audio BDRip -> Season 01",
                "The Apothecary Diaries\\The Apothecary Diaries S02 1080p Dual Audio WEBRip -> Season 02",
            ]
        );
        assert!(diaries.notes.iter().any(|n| n.contains("“New folder” keeps its name: it holds episodes of several seasons")), "{:?}", diaries.notes);
        // (In the mixed folder each file keeps its own season.)
        let mut files = l.lines(&diaries.files);
        files.sort();
        assert_eq!(
            files,
            [
                "The Apothecary Diaries\\New folder\\The Apothecary Diaries - S01E01 - Maomao.mkv -> S01E01 - Maomao.mkv",
                "The Apothecary Diaries\\New folder\\The Apothecary Diaries - S01E02 - Chilly Apothecary.mkv -> S01E02 - Chilly Apothecary.mkv",
                "The Apothecary Diaries\\New folder\\The Apothecary Diaries - S02E19 - Festival.mkv -> S02E19 - Festival.mkv",
                "The Apothecary Diaries\\New folder\\The.Apothecary.Diaries.S03E01.1080p.CR.WEB-DL.mkv -> S03E01.mkv",
                "The Apothecary Diaries\\The Apothecary Diaries S01 1080p Dual Audio BDRip\\S01E01-Maomao [6846AA97].mkv -> S01E01 - Maomao.mkv",
                "The Apothecary Diaries\\The Apothecary Diaries S02 1080p Dual Audio WEBRip\\S02E01-Maomao and Maomao [F878C427].mkv -> S02E01 - Maomao and Maomao.mkv",
            ]
        );
        assert!(diaries.on && diaries.warnings.is_empty(), "{:?}", diaries.warnings);
        let firefly = by_title("Firefly Wedding (2026)");
        assert_eq!(l.lines(&firefly.folders), ["Firefly Wedding -> Firefly Wedding (2026)"]);
        assert!(firefly.notes.iter().any(|n| n.contains("“Hotaru no Yomeiri” keeps its name: another folder becomes “Firefly Wedding (2026)”")), "{:?}", firefly.notes);
        assert_eq!(
            l.lines(&firefly.files),
            [
                "Firefly Wedding\\Firefly.Wedding.S01E03.A.Guardian.Mouse.1080p.NF.WEB-DL.mkv -> S01E03 - A Guardian Mouse.mkv",
                // (Its folder keeps a name VRV doesn't know the show by: the file says it.)
                "Hotaru no Yomeiri\\[SubsPlease] Hotaru no Yomeiri - 02 (1080p) [3DE42609].mkv -> Firefly Wedding - S01E02.mkv",
            ]
        );
    }

    #[test]
    fn starts_with_the_episode_where_the_folders_name_the_show() {
        let mut l = Lib::new("lead");
        let shangri = Some((176508, "Shangri-La Frontier Season 2", "TV", 2024, 25));
        let titles: &[(u32, &str)] = &[(26, "Half-Naked Birdman and the Gang in Golem Paradise"), (27, "The Uncompromising Gatekeeper")];
        // Named so already with tags of its own: it keeps them. Another
        // file's tags, or a group's in front, aren't kept.
        l.show(
            "Shangri-La Frontier (2023)\\Season 02",
            &[
                ("S02E26 - Half-Naked Birdman and the Gang in Golem Paradise [en-US+ja-JP] [K0NL] [AV1] [Dual Audio] [1080p].mkv", Some(26)),
                ("Shangri-La Frontier - S02E27 - The Uncompromising Gatekeeper [1080p].mkv", Some(27)),
                ("[Grp] S02E28 - Accelerating Meetings [1080p].mkv", Some(28)),
            ],
            shangri,
            titles,
        );
        let plans = l.plans(&|_| false);
        assert_eq!(
            l.lines(&plans[0].files),
            [
                "Shangri-La Frontier (2023)\\Season 02\\Shangri-La Frontier - S02E27 - The Uncompromising Gatekeeper [1080p].mkv -> S02E27 - The Uncompromising Gatekeeper.mkv",
                "Shangri-La Frontier (2023)\\Season 02\\[Grp] S02E28 - Accelerating Meetings [1080p].mkv -> S02E28 - Accelerating Meetings.mkv",
            ]
        );
        // Loose in a library folder ("D:\anime"): the show's name stays in front.
        let mut l = Lib::new("loose");
        let council = Some((185000, "Even the Student Council Has Its Holes!", "TV", 2026, 12));
        l.show("anime", &[("Even the Student Council Has Its Holes - 01 - Episode 1.mkv", Some(1)), ("Even the Student Council Has Its Holes - 02 - Episode 2.mkv", Some(2))], council, &[]);
        let roots = vec![l.path("anime")];
        let folders: Vec<Folder> = l
            .shows
            .iter()
            .map(|s| Folder { key: s.key.clone(), files: s.files.iter().map(|f| f.0.clone()).collect(), anilist: s.anilist, format: s.format.clone(), title: s.title.clone(), romaji: String::new(), tmdb: None, films_tv: false })
            .collect();
        let plans = plan(&group(&folders, &roots), &l.shows, &roots, &|_| false);
        let council = &plans[0];
        assert!(council.folders.is_empty() && council.notes.iter().any(|n| n.contains("“anime” is a library folder")), "{council:?}");
        assert_eq!(
            l.lines(&council.files),
            [
                "anime\\Even the Student Council Has Its Holes - 01 - Episode 1.mkv -> Even the Student Council Has Its Holes! - S01E01.mkv",
                "anime\\Even the Student Council Has Its Holes - 02 - Episode 2.mkv -> Even the Student Council Has Its Holes! - S01E02.mkv",
            ]
        );
        assert_eq!(without_tags("S02E50 - The Anonymous (Asinine) A-Team and a Crisis [en-US+ja-JP] [K0NL] [AV1] [Dual Audio] [1080p]"), "S02E50 - The Anonymous (Asinine) A-Team and a Crisis");
        assert_eq!(without_tags("S01E05 (1080p)"), "S01E05");
        assert_eq!(without_tags("S01E05 - Title"), "S01E05 - Title");
        // Which folder names say the show.
        let t = |s: &str| squash(&clean_title(s));
        let names = [t("Shangri-La Frontier"), t("Hunter x Hunter (2011)"), t("Bleach")];
        for (folder, yes) in [
            ("Shangri-La Frontier (2023)", true),
            ("Hunter x Hunter (2011)", true),
            ("[Anime Time] Bleach Complete Series & Movies", true),
            ("Call of the Night (2022) - Season 1", false),
            ("Season 02", false),
            ("anime", false),
            ("to watch", false),
        ] {
            assert_eq!(names_show(folder, &names), yes, "{folder}");
        }
        assert!(names_show("Call of the Night (2022) - Season 1", &[t("Call of the Night")]));
    }

    #[test]
    fn leaves_other_shows_files_alone() {
        let mut l = Lib::new("strangers");
        // A folder of loose episodes that AniList matched to one of the
        // shows in it: only that show's files are its to name, and the
        // folder isn't.
        l.show(
            "to watch",
            &[("[SubsPlease] Sousou no Frieren - 05 (1080p) [ABCD1234].mkv", Some(5)), ("[Erai-raws] Dandadan - 03 [1080p].mkv", Some(3)), ("Dandadan - 04 - Kicking Turbo Granny's Ass.mkv", Some(4)), ("Bleach - 12.mkv", Some(12))],
            Some((171018, "DAN DA DAN", "TV", 2024, 12)),
            &[],
        );
        l.shows[0].romaji = "Dandadan".into();
        // A show's folder with one stray file: the file stays as it is.
        l.show("Claymore", &[("Claymore - 01.mkv", Some(1)), ("Claymore - 02.mkv", Some(2)), ("Claymore - 03.mkv", Some(3)), ("Other Show - 07.mkv", Some(7))], Some((1818, "Claymore", "TV", 2007, 26)), &[]);
        // Every file under a name VRV doesn't know: the show's own, by
        // another name. And files named by the romaji title.
        l.show("Hunter x Hunter", &[("HxH - 001.mkv", Some(1)), ("HxH - 002.mkv", Some(2))], Some((11061, "Hunter x Hunter (2011)", "TV", 2011, 148)), &[]);
        l.show("Attack on Titan", &[("[Grp] Shingeki no Kyojin - 01.mkv", Some(1)), ("Attack on Titan - 02.mkv", Some(2))], Some((16498, "Attack on Titan", "TV", 2013, 25)), &[]);
        l.shows[3].romaji = "Shingeki no Kyojin".into();
        let plans = l.plans(&|_| false);
        let by_title = |t: &str| plans.iter().find(|p| p.title == t).unwrap_or_else(|| panic!("no plan {t}: {:?}", plans.iter().map(|p| &p.title).collect::<Vec<_>>()));
        let mixed = by_title("DAN DA DAN (2024)");
        assert!(mixed.folders.is_empty(), "{:?}", mixed.folders);
        // ("to watch" doesn't name the show: the files do.)
        assert_eq!(l.lines(&mixed.files), ["to watch\\[Erai-raws] Dandadan - 03 [1080p].mkv -> DAN DA DAN - S01E03.mkv", "to watch\\Dandadan - 04 - Kicking Turbo Granny's Ass.mkv -> DAN DA DAN - S01E04 - Kicking Turbo Granny's Ass.mkv"]);
        let notes = mixed.notes.join(" | ");
        for why in ["“to watch” keeps its name: most of the files in it are named for other shows", "2 files in “to watch” keep their name: they are named for other shows"] {
            assert!(notes.contains(why), "{why} not in {notes}");
        }
        let claymore = by_title("Claymore (2007)");
        assert_eq!(l.lines(&claymore.folders), ["Claymore -> Claymore (2007)"]);
        assert_eq!(claymore.episodes, 3);
        assert!(claymore.notes.iter().any(|n| n.contains("1 file in “Claymore” keeps its name: it is named for another show")), "{:?}", claymore.notes);
        let hunter = by_title("Hunter x Hunter (2011)");
        assert_eq!(l.lines(&hunter.files), ["Hunter x Hunter\\HxH - 001.mkv -> S01E01.mkv", "Hunter x Hunter\\HxH - 002.mkv -> S01E02.mkv"]);
        assert!(hunter.notes.is_empty(), "{:?}", hunter.notes);
        let titan = by_title("Attack on Titan (2013)");
        assert_eq!(l.lines(&titan.files), ["Attack on Titan\\[Grp] Shingeki no Kyojin - 01.mkv -> S01E01.mkv", "Attack on Titan\\Attack on Titan - 02.mkv -> S01E02.mkv"]);
        assert!(titan.notes.is_empty(), "{:?}", titan.notes);
        // The show a file's own name says it is of.
        for (stem, e, show) in [
            ("[SubsPlease] Sousou no Frieren - 05 (1080p) [ABCD1234]", 5, "sousounofrieren"),
            ("S01E01-Maomao [6846AA97]", 1, ""),
            ("The.Apothecary.Diaries.S03E01.1080p.CR.WEB-DL", 1, "theapothecarydiaries"),
            ("[Anime Time] Kaguya Sama - Love Is War Season 2 - 01", 1, "kaguyasamaloveiswarseason2"),
            ("86 - Eighty Six - 05", 5, "86eightysix"),
            ("Berserk  E01 - The Branded Swordsman", 1, "berserk"),
            ("Episode 07 - The Raid", 7, ""),
            ("05", 5, ""),
        ] {
            assert_eq!(show_in(stem, e), show, "{stem}");
        }
    }

    #[test]
    fn leaves_what_is_in_use_or_taken() {
        let mut l = Lib::new("busy");
        let show = Some((1, "Show", "TV", 2020, 12));
        l.show("show", &[("Show - 01.mkv", Some(1)), ("Show - 01v2.mkv", Some(1)), ("Show - 02.mkv", Some(2)), ("Show - 03.mkv", Some(3)), ("Show - 04.mkv", Some(4)), ("Extra clip.mkv", None)], show, &[]);
        l.touch("show\\S01E04.mkv");
        let busy_file = l.path("show\\Show - 03.mkv");
        let plans = l.plans(&|p| same(p, &busy_file));
        let p = &plans[0];
        // Episode 2 only: 1 would be two files, 3 is in use, 4's name is taken.
        assert_eq!(l.lines(&p.files), ["show\\Show - 02.mkv -> S01E02.mkv"]);
        assert_eq!(l.lines(&p.folders), ["show -> Show (2020)"]);
        let notes = p.notes.join(" | ");
        for why in ["2 files in “show” keep their name: two would get the same name", "1 file in “show” keeps its name: a torrent or the player is using", "a file with the new name is there already", "VRV can’t tell which episode"] {
            assert!(notes.contains(why), "{why} not in {notes}");
        }
        // The folder too, when something in it is in use.
        let folder = l.path("show");
        let plans = l.plans(&|p| same(p, &folder));
        assert!(plans[0].folders.is_empty() && plans[0].notes.iter().any(|n| n.contains("“show” keeps its name")));
        // A folder of several shows is never renamed: each show's own folder is.
        let mut l = Lib::new("category");
        l.show("Anime\\Frieren", &[("Frieren - 01.mkv", Some(1))], Some((154587, "Frieren: Beyond Journey’s End", "TV", 2023, 28)), &[]);
        l.show("Anime\\Bleach", &[("Bleach - 01.mkv", Some(1))], Some((269, "Bleach", "TV", 2004, 366)), &[]);
        let plans = l.plans(&|_| false);
        assert_eq!(l.lines(&plans[0].folders), ["Anime\\Frieren -> Frieren - Beyond Journey’s End (2023)"]);
        assert_eq!(l.lines(&plans[1].folders), ["Anime\\Bleach -> Bleach (2004)"]);
        // Nor a folder that only happens to hold one show ("Downloads",
        // "Anime"): the show's folder is the one named after it, or the one
        // its "Season 1" is in.
        let mut l = Lib::new("lone");
        l.show("Downloads\\Frieren", &[("Frieren - 01.mkv", Some(1))], Some((154587, "Frieren: Beyond Journey’s End", "TV", 2023, 28)), &[]);
        l.show("Anime\\Vinland Saga\\Season 1", &[("Vinland Saga - 01.mkv", Some(1))], Some((101348, "Vinland Saga", "TV", 2019, 24)), &[]);
        l.show("[Judas] Dandadan (Seasons 1-2)\\[Judas] Dandadan S1", &[("Dandadan - 01.mkv", Some(1))], Some((171018, "DAN DA DAN", "TV", 2024, 12)), &[]);
        let plans = l.plans(&|_| false);
        assert_eq!(l.lines(&plans[0].folders), ["Downloads\\Frieren -> Frieren - Beyond Journey’s End (2023)"]);
        assert_eq!(l.lines(&plans[1].folders), ["Anime\\Vinland Saga -> Vinland Saga (2019)", "Anime\\Vinland Saga\\Season 1 -> Season 01"]);
        assert_eq!(l.lines(&plans[2].folders), ["[Judas] Dandadan (Seasons 1-2) -> DAN DA DAN (2024)", "[Judas] Dandadan (Seasons 1-2)\\[Judas] Dandadan S1 -> Season 01"]);
        // A folder with a library folder in it keeps its name.
        let mut roots = l.roots();
        roots.push(l.path("Anime\\Vinland Saga\\Season 1"));
        let plans = plan(&l.series(), &l.shows, &roots, &|_| false);
        let vinland = plans.iter().find(|p| p.title == "Vinland Saga (2019)").unwrap();
        assert!(vinland.folders.is_empty() && vinland.notes.iter().any(|n| n.contains("a library folder")), "{vinland:?}");
    }

    #[test]
    fn renames_and_puts_back() {
        let l = library("apply");
        let before = l.tree();
        let plans = l.plans(&|_| false);
        let all: Vec<&Plan> = plans.iter().collect();
        let (done, errors) = apply(&order(&all, &|_| false).0);
        assert!(errors.is_empty(), "{errors:?}");
        let after = l.tree();
        for want in [
            "Saga of Tanya the Evil (2017)\\Season 01\\S01E01 - The Devil.mkv",
            "Saga of Tanya the Evil (2017)\\Season 01\\S01E01 - The Devil.en.ass",
            "Saga of Tanya the Evil (2017)\\Season 02\\S02E01.mkv",
            "Saga of Tanya the Evil (2017)\\Specials\\Saga - S00E15 - Movie.mkv",
            "Saga of Tanya the Evil (2017)\\Trailers\\Trailer 1.mkv",
            "Call of the Night (2022) - Season 2\\S02E01.mkv",
            "Bleach (2004)\\E001 - A Shinigami Is Born!.mkv",
            "Bleach (2004)\\Bleach - Special 1 - Jump Festa 2004.mkv",
            "[Anime Time] Bleach Complete Series & Movies\\Season 1 - The Substitute\\E007 - Greetings.mkv",
            "[Anime Time] Bleach Complete Series & Movies\\Season 13 - Zanpakuto\\E252 - Byakuya.mkv",
            "Unmatched Show\\Unmatched Show - 01.mkv",
        ] {
            assert!(after.contains(&want.to_string()), "{want} missing in {after:#?}");
        }
        assert_eq!(before.len(), after.len());
        // VRV's records follow: a file in a renamed folder, a folder, a folder below one.
        assert_eq!(moved(&done, &l.path("Saga of Tanya The evil\\Season 1\\Saga - S01E02.mkv")), Some(l.path("Saga of Tanya the Evil (2017)\\Season 01\\S01E02.mkv")));
        assert_eq!(moved(&done, &l.path("Saga of Tanya The evil\\Season 2")), Some(l.path("Saga of Tanya the Evil (2017)\\Season 02")));
        assert_eq!(moved(&done, &l.path("Saga of Tanya The evil\\Trailers\\Trailer 1.mkv")), Some(l.path("Saga of Tanya the Evil (2017)\\Trailers\\Trailer 1.mkv")));
        assert_eq!(moved(&done, &l.path("Unmatched Show\\Unmatched Show - 01.mkv")), None);
        // The log, and everything back as it was.
        let data = std::env::temp_dir().join(format!("vrv-rename-apply-data-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        std::fs::create_dir_all(&data).unwrap();
        let batch = Batch { what: "4 shows".into(), items: done.clone(), doing: String::new() };
        save_log(&data, &[batch.clone()]);
        let log = load_log(&data);
        assert_eq!(log, [batch]);
        let (back, errors, left) = undo(&log[0].items, &|_| false);
        assert!(errors.is_empty() && left.is_empty(), "{errors:?}");
        assert_eq!(back.len(), done.len());
        save_log(&data, &[Batch { what: "4 shows".into(), items: left, doing: String::new() }]);
        assert!(!log_path(&data).exists());
        std::fs::remove_dir_all(&data).unwrap();
        assert_eq!(l.tree(), before);
        assert_eq!(moved(&back, &l.path("Saga of Tanya the Evil (2017)\\Season 01\\S01E02.mkv")), Some(l.path("Saga of Tanya The evil\\Season 1\\Saga - S01E02.mkv")));
    }

    #[test]
    fn nothing_left_to_rename_afterwards() {
        // Kaguya's folder as it is on disk: about as long as a path may be,
        // and episodes whose AniList titles are three titles in one.
        let mut l = Lib::new("again");
        let top = "[Anime Time] Kaguya Sama - Love Is War (S01+S02+S03+OVA+PV) [BD][Dual Audio][1080p][HEVC 10bit x265][AAC][Eng Sub] [Batch] Kaguya-sama wa Kokurasetai Tensai-tachi no Renai Zunousen";
        let kaguya = Some((101921, "Kaguya-sama: Love is War", "TV", 2019, 12));
        l.show(
            &format!("{top}\\[Anime Time] Kaguya Sama - Love Is War"),
            &[("[Anime Time] Kaguya Sama - Love Is War - 01.mkv", Some(1)), ("[Anime Time] Kaguya Sama - Love Is War - 11.mkv", Some(11))],
            kaguya,
            &[
                (1, "I Will Make You Invite Me to a Movie / Kaguya Wants to Be Stopped / Kaguya Wants It"),
                (11, "Ai Hayasaka Wants to Get Soaked / Chika Fujiwara Really Wants to Eat It / Miyuki Shirogane Wants to See You and to Watch the Fireworks Tonight / I Can't Hear the Fireworks, Part 1"),
            ],
        );
        l.show(&format!("{top}\\[Anime Time] Kaguya Sama - Love Is War Season 02"), &[("[Anime Time] Kaguya Sama - Love Is War Season 2 - 01.mkv", Some(1))], kaguya, &[]);
        let plans = l.plans(&|_| false);
        // The titles count against the folder as it will be named (in the
        // one it is in now they wouldn't fit), and a title too long for a
        // file name ends where one of its parts does.
        assert_eq!(
            l.lines(&plans[0].files),
            [
                format!("{top}\\[Anime Time] Kaguya Sama - Love Is War\\[Anime Time] Kaguya Sama - Love Is War - 01.mkv -> S01E01 - I Will Make You Invite Me to a Movie - Kaguya Wants to Be Stopped - Kaguya Wants It.mkv"),
                format!("{top}\\[Anime Time] Kaguya Sama - Love Is War\\[Anime Time] Kaguya Sama - Love Is War - 11.mkv -> S01E11 - Ai Hayasaka Wants to Get Soaked - Chika Fujiwara Really Wants to Eat It.mkv"),
                format!("{top}\\[Anime Time] Kaguya Sama - Love Is War Season 02\\[Anime Time] Kaguya Sama - Love Is War Season 2 - 01.mkv -> S02E01.mkv"),
            ]
        );
        // The folders get their names first, then the files in them.
        let (items, late) = order(&plans.iter().collect::<Vec<_>>(), &|_| false);
        assert!(late.is_empty());
        assert_eq!(
            l.lines(&items)[..4],
            [
                format!("{top} -> Kaguya-sama - Love is War (2019)"),
                "Kaguya-sama - Love is War (2019)\\[Anime Time] Kaguya Sama - Love Is War -> Season 01".to_string(),
                "Kaguya-sama - Love is War (2019)\\[Anime Time] Kaguya Sama - Love Is War Season 02 -> Season 02".to_string(),
                "Kaguya-sama - Love is War (2019)\\Season 01\\[Anime Time] Kaguya Sama - Love Is War - 01.mkv -> S01E01 - I Will Make You Invite Me to a Movie - Kaguya Wants to Be Stopped - Kaguya Wants It.mkv".to_string(),
            ]
        );
        let (done, errors) = apply(&items);
        assert!(errors.is_empty() && done == items, "{errors:?}");
        // Read again under the new names, there is nothing more to rename.
        let mut after = Lib { root: l.root.clone(), shows: l.shows.clone() };
        for sh in &mut after.shows {
            sh.key = moved(&done, &sh.key).unwrap();
            for f in &mut sh.files {
                f.0 = moved(&done, &f.0).unwrap();
            }
        }
        assert!(Path::new(&after.shows[0].files[1].0).exists(), "{}", after.shows[0].files[1].0);
        let again = after.plans(&|_| false);
        assert!(again.iter().all(|p| p.folders.is_empty() && p.files.is_empty() && p.warnings.is_empty()), "{again:#?}");
        std::mem::forget(after);
        // A folder that can't have its new name (something has it): what is
        // in it stays exactly as it was.
        let mut l = Lib::new("blocked");
        l.show("show\\Season 1", &[("Show - 01.mkv", Some(1))], Some((1, "Show", "TV", 2020, 12)), &[]);
        let before = l.tree();
        let plans = l.plans(&|_| false);
        let (items, _) = order(&plans.iter().collect::<Vec<_>>(), &|_| false);
        std::fs::create_dir_all(l.path("Show (2020)\\Season 1")).unwrap();
        l.touch("Show (2020)\\Season 1\\Show - 01.mkv");
        let (done, errors) = apply(&items);
        assert!(done.is_empty(), "{done:?}");
        assert!(errors.len() == 2 && errors[0].contains("“Show (2020)” is there already, so “show” kept its name") && errors[1].contains("2 names in that folder stayed as they were with it"), "{errors:?}");
        std::fs::remove_dir_all(l.path("Show (2020)")).unwrap();
        assert_eq!(l.tree(), before);
    }

    #[test]
    fn leaves_what_came_into_use() {
        let mut l = Lib::new("late");
        l.show("show", &[("Show - 01.mkv", Some(1)), ("Show - 02.mkv", Some(2))], Some((1, "Show", "TV", 2020, 12)), &[]);
        let plans = l.plans(&|_| false);
        // Episode 2 was opened after the plan was made: it and the folder it
        // is in keep their names.
        let opened = l.path("show\\Show - 02.mkv");
        let folder = l.path("show");
        let (items, late) = order(&plans.iter().collect::<Vec<_>>(), &|p| same(p, &opened) || same(p, &folder));
        let (done, errors) = apply(&items);
        assert_eq!(l.lines(&done), ["show\\Show - 01.mkv -> S01E01.mkv"]);
        assert!(errors.is_empty(), "{errors:?}");
        assert!(late.len() == 2 && late[0].contains("“show” kept its name: a torrent or the player is using something in it") && late[1].contains("“Show - 02.mkv” kept its name: a torrent or the player is using it"), "{late:?}");
        assert_eq!(l.tree(), ["show", "show\\S01E01.mkv", "show\\Show - 02.mkv"]);
    }

    #[test]
    fn sorts_out_a_rename_it_was_closed_during() {
        let mut l = Lib::new("recover");
        let show = Some((1, "Show", "TV", 2020, 12));
        l.show("show\\Season 1", &[("Show - 01.mkv", Some(1)), ("Show - 02.mkv", Some(2))], show, &[]);
        l.show("show\\Season 2", &[("Show S2 - 01.mkv", Some(1))], show, &[]);
        let before = l.tree();
        let plans = l.plans(&|_| false);
        let (items, _) = order(&plans.iter().collect::<Vec<_>>(), &|_| false);
        // The show's folder, its two seasons' folders, then the three files.
        assert_eq!(items.len(), 3 + 3);
        assert_eq!(l.lines(&items[..2]), ["show -> Show (2020)", "Show (2020)\\Season 1 -> Season 01"]);
        // Closed after the first two: those two happened.
        let (done, _) = apply(&items[..2]);
        let mut batch = Batch { what: "Show (2020)".into(), items: items.clone(), doing: "rename".into() };
        assert_eq!(recover(&mut batch), done);
        assert_eq!((batch.items.clone(), batch.doing.as_str()), (done.clone(), ""));
        // Closed with one file to go: all but that one, and VRV's record of
        // the file moves with its folders.
        let (more, _) = apply(&items[2..5]);
        let mut batch = Batch { what: "Show (2020)".into(), items: items.clone(), doing: "rename".into() };
        let happened = recover(&mut batch);
        assert_eq!(happened, [done.clone(), more].concat());
        assert_eq!(moved(&happened, &l.path("show\\Season 2\\Show S2 - 01.mkv")), Some(l.path("Show (2020)\\Season 02\\Show S2 - 01.mkv")));
        // All of it, then an undo closed after two files had their names
        // back: those two happened, and Undo has the other four left.
        apply(&items[5..]);
        let mut batch = Batch { what: "Show (2020)".into(), items: items.clone(), doing: "rename".into() };
        assert_eq!(recover(&mut batch), items);
        let back: Vec<Item> = items.iter().rev().map(|d| Item { from: d.to.clone(), to: d.from.clone(), folder: d.folder }).collect();
        let (undone, _) = apply(&back[..2]);
        let mut batch = Batch { what: "Show (2020)".into(), items: items.clone(), doing: "undo".into() };
        assert_eq!(recover(&mut batch), undone);
        assert_eq!(batch.items, items[..4]);
        assert_eq!(moved(&undone, &l.path("Show (2020)\\Season 02\\S02E01.mkv")), Some(l.path("Show (2020)\\Season 02\\Show S2 - 01.mkv")));
        let (rest, errors, left) = undo(&batch.items, &|_| false);
        assert!(errors.is_empty() && left.is_empty() && rest.len() == 4, "{errors:?}");
        assert_eq!(l.tree(), before);
        // An undo closed after everything but the show's folder was back.
        let (all, _) = apply(&items);
        assert_eq!(all, items);
        let (undone, _) = apply(&back[..5]);
        let mut batch = Batch { what: "Show (2020)".into(), items: items.clone(), doing: "undo".into() };
        assert_eq!(recover(&mut batch), undone);
        assert_eq!(batch.items, items[..1]);
        assert!(undo(&batch.items, &|_| false).2.is_empty());
        assert_eq!(l.tree(), before);
        // Nothing was going on: nothing to sort out.
        let mut batch = Batch { what: "Show (2020)".into(), items: items.clone(), doing: String::new() };
        assert!(recover(&mut batch).is_empty() && batch.items == items);
    }

    #[test]
    fn tells_what_is_in_use() {
        let busy = [busy_key("E:\\Tv\\Show\\Season 1\\[Grp] Show - 05.mkv"), busy_key("D:/Videos/VRV Downloads/")];
        // The torrent's file, every folder it is in, and nothing beside them.
        assert!(in_use(&busy, "e:\\tv\\show\\season 1\\[grp] show - 05.MKV"));
        assert!(in_use(&busy, "E:\\Tv\\Show\\Season 1") && in_use(&busy, "E:\\Tv\\Show") && in_use(&busy, "E:\\Tv"));
        assert!(!in_use(&busy, "E:\\Tv\\Show\\Season 1\\[Grp] Show - 04.mkv") && !in_use(&busy, "E:\\Tv\\Show\\Season 2") && !in_use(&busy, "E:\\Tv\\Show 2"));
        // A folder torrents save into: itself, what is in it, what it is in.
        assert!(in_use(&busy, "D:\\Videos\\VRV Downloads") && in_use(&busy, "D:\\Videos\\VRV Downloads\\Show\\01.mkv") && in_use(&busy, "D:\\Videos"));
        assert!(!in_use(&busy, "D:\\Videos\\VRV Downloads 2\\01.mkv"));
    }

    #[test]
    fn puts_back_what_it_can() {
        let mut l = Lib::new("undo");
        let show = Some((1, "Show", "TV", 2020, 12));
        l.show("show\\Season 1", &[("Show - 01.mkv", Some(1)), ("Show - 02.mkv", Some(2))], show, &[]);
        l.show("show\\Season 2", &[("Show S2 - 01.mkv", Some(1))], show, &[]);
        l.show("second", &[("Second - 01.mkv", Some(1))], Some((2, "Second", "TV", 2021, 12)), &[]);
        let before = l.tree();
        let plans = l.plans(&|_| false);
        let (done, errors) = apply(&order(&plans.iter().collect::<Vec<_>>(), &|_| false).0);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(done.len(), 3 + 3 + 1 + 1);
        // An episode of the show is playing now, and you renamed the second
        // show's episode yourself.
        let playing = l.path("Show (2020)\\Season 01\\S01E02.mkv");
        std::fs::rename(l.path("Second (2021)\\S01E01.mkv"), l.path("Second (2021)\\Mine.mkv")).unwrap();
        let (back, errors, left) = undo(&done, &|p| same(p, &playing));
        // The episode keeps its new name, and so do the two folders it is
        // in; everything else is back, and there was nothing to put back for
        // the file you renamed.
        let mut names = l.lines(&back);
        names.sort();
        assert_eq!(names, ["Second (2021) -> second", "Show (2020)\\Season 01\\S01E01.mkv -> Show - 01.mkv", "Show (2020)\\Season 02 -> Season 2", "Show (2020)\\Season 02\\S02E01.mkv -> Show S2 - 01.mkv"]);
        assert_eq!(l.lines(&left), ["show -> Show (2020)", "Show (2020)\\Season 1 -> Season 01", "Show (2020)\\Season 01\\Show - 02.mkv -> S01E02.mkv"]);
        let said = errors.join(" | ");
        for why in ["“S01E02.mkv” keeps its name for now: a torrent or the player is using it", "2 folders with it in them keep their name until then", "1 file or folder isn’t where the rename left it"] {
            assert!(said.contains(why), "{why} not in {said}");
        }
        for there in ["Show (2020)\\Season 01\\S01E02.mkv", "Show (2020)\\Season 01\\Show - 01.mkv", "Show (2020)\\Season 2\\Show S2 - 01.mkv", "second\\Mine.mkv"] {
            assert!(Path::new(&l.path(there)).exists(), "{there}");
        }
        // Stopped: the rest goes back.
        let (back, errors, left) = undo(&left, &|_| false);
        assert!(errors.is_empty() && left.is_empty() && back.len() == 3, "{errors:?}");
        std::fs::rename(l.path("second\\Mine.mkv"), l.path("second\\Second - 01.mkv")).unwrap();
        assert_eq!(l.tree(), before);
    }
}
