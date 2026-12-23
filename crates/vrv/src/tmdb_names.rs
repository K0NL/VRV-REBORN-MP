//! Names for anime episodes that AniList, MyAnimeList and Kitsu have none for:
//! TMDB's, with a picture and a description where those are missing. It's
//! asked last, for an AniList entry whose episodes in the library lack
//! something.
//!
//! An entry is found there by its name and by its days: it's the show of that
//! name whose episodes aired on the same days, one either way (`place`). TMDB
//! counts seasons its own way (AniList's second season can start at S1E26
//! there), so what's looked for is a place in its list, not a season's
//! number. Where the days don't say it (two episodes on the first evening,
//! the web days ahead of TV), a stretch of just as many episodes between two
//! breaks that began in the same weeks does (one season, a part of one, or
//! several).
//!
//! TMDB is a witness, too: AniList's list can have another season's names
//! (meta::list_is_own). When neither MyAnimeList nor Kitsu can tell, and the
//! names don't fit the place the days give, TMDB's count instead. Tried on
//! 540 popular and new entries on 2026-12-22: 518 were found. AniList's names
//! didn't fit for 70 of them, and each time they were another season's.
//!
//! What comes from there is kept apart from the others' (ShowMeta::tmdb_names):
//! TMDB's terms allow nothing kept longer than six months. It's asked again
//! after a month, and deleted after five, like the rest of TMDB's
//! (tmdb_meta.rs).
//!
//! Privacy: TMDB is sent the show's name and TMDB ids, nothing else.
//!
//! The same file in VRV and in VRV Server: keep it so.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::mpsc::{Receiver, Sender};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::meta::{self, EpisodeInfo, MetaEvent, MetaStore, ShowMeta, Source};
use crate::names::real_title;
use crate::tmdb::{self, Auth, Episode, Kind, Title};
use crate::tmdb_meta::{self, Download, Get, PICTURES_FRESH, PURGE, REFRESH, age, norm, results, same, search_path};

const DAY: u64 = 86_400;
/// While a show runs, what's missing is looked for again after this long: a
/// new episode has its name and picture within days.
const RUNNING: u64 = 2 * DAY;
/// Its entry is read again first when it's this old: its days, by which it's
/// found, can have moved since.
const ENTRY_FRESH: u64 = 7 * DAY;
/// A show runs while its newest episode is this young (days).
const RUNS: i64 = 45;
/// A file that wasn't there when TMDB was asked has it asked again, but not
/// more often than this (a season that's being downloaded).
const NEW_FILE: u64 = 600;
/// Pictures that never came (the program was closed) are fetched after this.
const UNFINISHED: u64 = 3600;
/// TMDB's genre "Animation": actors in a show of the same name aren't it.
const ANIMATION: i64 = 16;
/// Days without an episode that make a break.
const BREAK: i64 = 21;
/// A stretch that's just as long began at most this many days from ours.
const BEGUN: i64 = 28;
/// Shows read for one entry, at most, and seasons of each.
const PAGES: usize = 6;
const SEASONS: usize = 20;
/// Its pictures' names: "<AniList id>\tmdb-ep5.jpg".
const PICTURE: &str = "tmdb-ep";
/// Pictures of a long show are shown in parts.
const PART: usize = 40;

/// What TMDB has for an AniList entry, kept with it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Names {
    /// When it was asked.
    #[serde(default)]
    pub asked: u64,
    /// The show there; 0: none that fits.
    #[serde(default, skip_serializing_if = "zero")]
    pub show: i64,
    /// AniList's names (and their pictures) are another season's: these count
    /// instead.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub instead: bool,
    /// What the others don't have, by the episode's number.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub episodes: BTreeMap<u32, Extra>,
    /// The episodes that were in the library then.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub had: BTreeSet<u32>,
    /// Its pictures are still being fetched (or weren't when the program was
    /// closed).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unfinished: bool,
    /// To be asked again whatever its age (Refresh all show info).
    #[serde(skip)]
    pub again: bool,
}

/// What an episode lacked.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Extra {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub synopsis: String,
    /// YYYY-MM-DD
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub aired: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length_min: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumb: Option<String>,
}

fn zero(n: &i64) -> bool {
    *n == 0
}

impl ShowMeta {
    fn extra(&self, n: u32) -> Option<&Extra> {
        self.tmdb_names.as_ref()?.episodes.get(&n)
    }

    /// AniList's names are another season's.
    fn misnamed(&self) -> bool {
        self.tmdb_names.as_ref().is_some_and(|t| t.instead)
    }

    /// The name AniList, MyAnimeList or Kitsu have for an episode.
    fn listed(&self, n: u32) -> Option<&String> {
        let own = if self.misnamed() { self.episode_info.get(&n).map(|i| &i.title) } else { self.episode_titles.get(&n) };
        own.filter(|t| real_title(t))
    }

    /// An episode's name: AniList's, MyAnimeList's or Kitsu's, else TMDB's.
    pub fn title_at(&self, n: u32) -> Option<&String> {
        self.listed(n).or_else(|| self.extra(n).map(|x| &x.title).filter(|t| !t.is_empty()))
    }

    /// That name is TMDB's and only fills a gap: one that the episode's file
    /// has itself goes before it.
    pub fn fills_gap(&self, n: u32) -> bool {
        !self.misnamed() && self.listed(n).is_none() && self.title_at(n).is_some()
    }

    /// An episode's picture, as its file under the cache folder.
    pub fn thumb_at(&self, n: u32) -> Option<&String> {
        let more = self.extra(n).and_then(|x| x.thumb.as_ref());
        if self.misnamed() { more } else { self.episode_thumbs.get(&n).or(more) }
    }

    /// The rest that's known about an episode.
    pub fn info_at(&self, n: u32) -> Option<EpisodeInfo> {
        let (own, more) = (self.episode_info.get(&n), self.extra(n));
        if own.is_none() && more.is_none() {
            return None;
        }
        let mut i = own.cloned().unwrap_or_default();
        if let Some(x) = more {
            if i.synopsis.is_empty() {
                i.synopsis = x.synopsis.clone();
            }
            if i.aired.is_empty() {
                i.aired = x.aired.clone();
            }
            i.length_min = i.length_min.or(x.length_min);
        }
        Some(i)
    }
}

// ---------------------------------------------------------------- when to ask

/// An entry to look up: its folder, the numbers of the episodes in it, and
/// what's known about it.
pub struct Ask {
    pub key: String,
    pub have: BTreeSet<u32>,
    pub entry: ShowMeta,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Need {
    /// AniList's entry again: its days are what it's found by.
    Entry,
    Names,
}

/// What an entry needs, if anything. `have`: the numbers of the episodes in
/// the library.
fn need(m: &ShowMeta, have: &BTreeSet<u32>, now: u64) -> Option<Need> {
    if m.source != Source::Anilist || m.id.is_none() || m.not_found || !m.details_checked || matches!(m.format.as_str(), "MOVIE" | "MUSIC") {
        return None;
    }
    let newest = Ours::of(m, now).aired.into_values().max()?;
    let running = today(now) - newest <= RUNS;
    let lacks = |n: &u32| m.title_at(*n).is_none() || m.thumb_at(*n).is_none();
    let lacking = have.iter().any(lacks);
    let ask = match &m.tmdb_names {
        // AniList's list with nobody to check it: is it this season's?
        None => lacking || m.episode_titles.len() >= 3 && m.episode_info.values().filter(|i| real_title(&i.title)).count() < 3,
        Some(t) => {
            let old = now.saturating_sub(t.asked);
            t.again
                || (t.unfinished && old > UNFINISHED)
                || (!t.episodes.is_empty() && old > REFRESH)
                || (lacking && old > if running { RUNNING } else { REFRESH })
                || (old > NEW_FILE && have.iter().any(|n| !t.had.contains(n) && lacks(n)))
        }
    };
    ask.then_some(if running && now.saturating_sub(m.fetched) > ENTRY_FRESH { Need::Entry } else { Need::Names })
}

impl MetaStore {
    /// Asks for what the library's anime lack. `shows`: their folders, and
    /// the numbers of the episodes in them; `wait`: a folder whose last try
    /// failed just now. Returns how many went.
    pub fn queue_names(&mut self, shows: &[(String, BTreeSet<u32>)], wait: &dyn Fn(&str) -> bool, auth: &Auth, anilist: &Sender<meta::Job>, tmdb: &Sender<tmdb_meta::Job>) -> usize {
        if !self.enabled {
            return 0;
        }
        let now = crate::library::now();
        let mut n = 0;
        for (key, have) in shows {
            if self.is_pending(key) || wait(key) {
                continue;
            }
            let Some(m) = self.shows.get(key) else { continue };
            let sent = match need(m, have, now) {
                None => continue,
                Some(Need::Entry) => anilist.send(meta::Job::Fetch { key: key.clone(), id: m.id.unwrap_or_default(), manual: m.manual, query: m.query.clone() }).is_ok(),
                Some(Need::Names) => tmdb.send(tmdb_meta::Job::Names { ask: Box::new(Ask { key: key.clone(), have: have.clone(), entry: m.clone() }), auth: auth.clone() }).is_ok(),
            };
            if sent {
                self.start(key);
                n += 1;
            }
        }
        n
    }

    /// TMDB's answer for a folder's entry (its AniList id). False when the
    /// folder is something else by now, or knows more already.
    pub fn take_names(&mut self, key: &str, id: Option<i64>, names: Names) -> bool {
        self.done(key);
        match self.shows.get_mut(key) {
            Some(m) if m.source == Source::Anilist && m.id == id && !m.not_found && m.tmdb_names.as_ref().is_none_or(|t| t.asked <= names.asked) => {
                m.tmdb_names = Some(names);
                self.save();
                true
            }
            _ => false,
        }
    }
}

/// Names past their age go (TMDB's terms: six months at most), and pictures,
/// those of shows that are gone, too. True when metadata.json changed.
pub(crate) fn purge(store: &mut MetaStore, now: u64) -> bool {
    let mut changed = false;
    for m in store.shows.values_mut() {
        if m.tmdb_names.as_ref().is_some_and(|t| now.saturating_sub(t.asked) > PURGE) {
            m.tmdb_names = None;
            changed = true;
        }
    }
    for d in std::fs::read_dir(&store.cache_dir).into_iter().flatten().flatten() {
        if !d.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        for f in std::fs::read_dir(d.path()).into_iter().flatten().flatten() {
            if f.file_name().to_string_lossy().starts_with(PICTURE) && age(&f.path(), now).is_none_or(|a| a > PURGE) {
                let _ = std::fs::remove_file(f.path());
            }
        }
    }
    changed
}

// ---------------------------------------------------------------- the search

/// Days since 1970.
fn today(now: u64) -> i64 {
    (now / DAY) as i64
}

/// An entry's episodes: how many (0: AniList doesn't say), and the day each
/// aired. Days to come are guesses, and left out.
struct Ours {
    count: u32,
    aired: BTreeMap<u32, i64>,
}

impl Ours {
    fn of(m: &ShowMeta, now: u64) -> Ours {
        let count = m.episodes.and_then(|n| u32::try_from(n).ok()).unwrap_or(0);
        let ours = |n: &u32| *n >= 1 && (count == 0 || *n <= count);
        let aired = m.episode_info.iter().filter(|(n, _)| ours(n)).filter_map(|(n, i)| Some((*n, tmdb::days(&i.aired)?))).filter(|(_, d)| *d <= today(now)).collect();
        Ours { count, aired }
    }
}

/// An episode as TMDB lists it.
struct Theirs {
    season: u32,
    day: Option<i64>,
    e: Episode,
}

/// An entry on TMDB: the show, its episodes around ours, and which of them is
/// our first.
struct Found {
    show: i64,
    eps: Vec<Theirs>,
    first: usize,
    instead: bool,
}

/// A title without what's in brackets at its end: "Rurouni Kenshin (2023)",
/// "Little Witch Academia (TV)".
fn without_brackets(t: &str) -> &str {
    let mut t = t.trim();
    while t.ends_with(')')
        && let Some(i) = t.rfind(" (")
    {
        t = t[..i].trim_end();
    }
    t
}

/// A title without the season it names: "Mob Psycho 100 II", "Attack on Titan
/// Final Season Part 2", "Reincarnated as a Sword Season 2".
fn without_season(t: &str) -> String {
    let mut words: Vec<(usize, String)> = Vec::new();
    let mut at = 0;
    for w in t.split(' ') {
        words.push((at, w.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase()));
        at += w.len() + 1;
    }
    let counts = |w: &str| {
        let digits = w.trim_end_matches(|c: char| c.is_ascii_alphabetic());
        matches!(w, "the" | "final" | "last" | "first" | "second" | "third" | "fourth" | "fifth" | "sixth") || (!digits.is_empty() && matches!(&w[digits.len()..], "st" | "nd" | "rd" | "th") && digits.bytes().all(|b| b.is_ascii_digit()))
    };
    let mut cut = (1..words.len()).find(|&i| matches!(words[i].1.as_str(), "season" | "part" | "cour"));
    if let Some(c) = &mut cut {
        while *c > 1 && counts(&words[*c - 1].1) {
            *c -= 1;
        }
    }
    let last = words.len() - 1;
    if cut.is_none() && last > 0 && matches!(words[last].1.as_str(), "ii" | "iii" | "iv" | "v" | "vi" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9") {
        cut = Some(last);
    }
    let end = cut.map_or(t.len(), |c| words[c].0);
    t[..end].trim_end_matches(|c: char| c.is_whitespace() || matches!(c, ':' | ',' | '-' | '–')).to_string()
}

/// What the show may be called there: the English and the romaji title
/// without their season and as they are, and (`.1`) what's before a subtitle,
/// which can be another show's name, too.
fn names_of(m: &ShowMeta) -> (Vec<String>, Vec<String>) {
    let (mut whole, mut short): (Vec<String>, Vec<String>) = Default::default();
    let mut seen: HashSet<String> = HashSet::new();
    let mut add = |to: &mut Vec<String>, t: &str| {
        let n = norm(t);
        if n.chars().count() > 2 && seen.insert(n) {
            to.push(t.trim().to_string());
        }
    };
    let bare = |t: &str| without_brackets(&without_season(without_brackets(t))).to_string();
    for t in [&m.title, &m.romaji] {
        add(&mut whole, &bare(t));
        add(&mut whole, without_brackets(t));
    }
    for t in [&m.title, &m.romaji] {
        let t = bare(t);
        if let Some(i) = [": ", " - ", " -", "! "].iter().filter_map(|x| t.find(x)).min() {
            add(&mut short, &t[..i]);
        }
    }
    (whole, short)
}

/// Whether a title there goes by one of our names: Some(true) for the same,
/// Some(false) when it may be (one begins with the other, or half of their
/// words are the same).
fn called(t: &Title, whole: &[String], short: &[String]) -> Option<bool> {
    let theirs: Vec<String> = [norm(&t.name), norm(&t.original)].into_iter().filter(|x| !x.is_empty()).collect();
    if theirs.iter().any(|x| whole.iter().any(|n| same(x, n))) {
        return Some(true);
    }
    let begins = |a: &str, b: &str| a.strip_prefix(b).is_some_and(|rest| rest.starts_with(' '));
    let near = |a: &str, b: &str| {
        let (x, y): (HashSet<&str>, HashSet<&str>) = (a.split(' ').collect(), b.split(' ').collect());
        x.intersection(&y).count() * 2 >= x.union(&y).count()
    };
    let may = |x: &String, n: &String| same(x, n) || begins(x, n) || begins(n, x) || near(x, n);
    theirs.iter().any(|x| whole.iter().chain(short).any(|n| may(x, n))).then_some(false)
}

/// A show's regular episodes around ours, in order: from the season that was
/// on when ours began, to the end of what ours can reach.
fn episodes(get: Get, t: &Title, ours: &Ours) -> Result<Vec<Theirs>, String> {
    let (Some(lo), Some(hi)) = (ours.aired.values().min().copied(), ours.aired.values().max().copied()) else { return Ok(Vec::new()) };
    let mut seasons: Vec<&tmdb::Season> = t.seasons.iter().filter(|s| s.number > 0).collect();
    seasons.sort_by_key(|s| s.number);
    let from = seasons.iter().rposition(|s| tmdb::days(&s.date).is_some_and(|d| d <= lo + 1)).unwrap_or(0);
    let mut out: Vec<Theirs> = Vec::new();
    for s in seasons.iter().skip(from).take(SEASONS) {
        let later = tmdb::days(&s.date).is_none_or(|d| d > hi + BEGUN);
        if later && out.len() >= ours.count as usize {
            break;
        }
        match get(&format!("tv/{}/season/{}?language=en-US", t.id.id, s.number)) {
            Ok(v) => out.extend(tmdb::episodes_from(&v).into_iter().map(|e| Theirs { season: s.number, day: tmdb::days(&e.date), e })),
            Err(e) if e == tmdb::NOT_THERE => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(out)
}

/// Where a stretch of episodes begins: a season's first, or one after a break.
fn begins(eps: &[Theirs], i: usize) -> bool {
    i == 0 || eps[i].season != eps[i - 1].season || matches!((eps[i - 1].day, eps[i].day), (Some(a), Some(b)) if b - a > BREAK)
}

/// Whether our last episode is the end of a stretch there, too: a break, a new
/// season or nothing comes after it.
fn just_as_long(eps: &[Theirs], from: usize, count: u32) -> bool {
    let end = from + count as usize;
    count > 0 && (end == eps.len() || end < eps.len() && begins(eps, end))
}

/// Which episode there is our first. By the days: at the start of a stretch,
/// four in five of our episodes on their days, the first one among them (or
/// the stretch just as long as ours). Else, when the name is surely the
/// show's, by the length alone, if it began in the same weeks. None when no
/// place fits, or two do as well.
fn place(ours: &Ours, eps: &[Theirs], sure: bool) -> Option<usize> {
    let mut on: HashMap<i64, Vec<usize>> = HashMap::new();
    for (i, e) in eps.iter().enumerate() {
        if let Some(d) = e.day {
            on.entry(d).or_default().push(i);
        }
    }
    // Every place that has one of ours on its day, and how many it has.
    let mut votes: BTreeMap<usize, usize> = BTreeMap::new();
    for (&n, &d) in &ours.aired {
        let there: BTreeSet<usize> = (d - 1..=d + 1).filter_map(|x| on.get(&x)).flatten().copied().collect();
        for first in there.iter().filter_map(|i| (i + 1).checked_sub(n as usize)) {
            *votes.entry(first).or_default() += 1;
        }
    }
    let day = |first: usize, n: u32| eps.get(first + n as usize - 1).and_then(|e| e.day);
    let (&first_n, &begun) = ours.aired.first_key_value()?;
    let mut fit: Vec<(usize, usize)> = votes
        .into_iter()
        .filter(|&(first, agree)| {
            let could = ours.aired.keys().filter(|n| day(first, **n).is_some()).count();
            let begins_there = day(first, first_n).is_some_and(|d| (d - begun).abs() <= 1);
            begins(eps, first) && (begins_there || just_as_long(eps, first, ours.count)) && agree * 5 >= could * 4 && (agree >= 3 || sure)
        })
        .map(|(first, agree)| (agree, first))
        .collect();
    fit.sort_unstable_by(|a, b| b.cmp(a));
    match fit.as_slice() {
        [one] => return Some(one.1),
        [a, b, ..] => return (a.0 > b.0).then_some(a.1),
        [] => {}
    }
    if !sure || ours.count < 2 || first_n != 1 {
        return None;
    }
    let mut long = (0..eps.len()).filter(|&i| begins(eps, i) && eps[i].day.is_some_and(|d| (d - begun).abs() <= BEGUN) && just_as_long(eps, i, ours.count));
    long.next().filter(|_| long.next().is_none())
}

/// Shorts that ran along with the show they belong to have its days: the
/// episodes' lengths tell them apart.
fn other_length(m: &ShowMeta, eps: &[Theirs]) -> bool {
    let middle = |mut v: Vec<u32>| {
        v.sort_unstable();
        v.get(v.len() / 2).copied()
    };
    let theirs = middle(eps.iter().take(m.episode_info.len().max(1)).filter_map(|t| t.e.runtime).collect());
    let ours = middle(m.episode_info.values().filter_map(|i| i.length_min).collect()).or((m.format == "TV SHORT").then_some(5));
    matches!((ours, theirs), (Some(a), Some(b)) if a * 2 < b || b * 2 < a)
}

/// Whether the names we have for our episodes fit that place. None:
/// MyAnimeList's and Kitsu's don't, so it isn't the place. Some(true):
/// AniList's don't: they're another season's.
fn another_seasons(m: &ShowMeta, ours: &Ours, eps: &[Theirs], first: usize) -> Option<bool> {
    let fit = |names: &mut dyn Iterator<Item = (u32, &String)>| {
        let (mut alike, mut of) = (0, 0);
        for (n, t) in names.filter(|(n, t)| *n >= 1 && (ours.count == 0 || *n <= ours.count) && real_title(t)) {
            let Some(there) = eps.get(first + n as usize - 1).map(|x| x.e.name.as_str()).filter(|x| real_title(x)) else { continue };
            of += 1;
            alike += usize::from(meta::names_alike(&meta::name_words(t), &meta::name_words(there), t, there));
        }
        (alike, of)
    };
    // (Two in five, as for meta::list_is_own.)
    let differ = |(alike, of): (usize, usize)| of >= 3 && alike * 5 < of * 2;
    if differ(fit(&mut m.episode_info.iter().map(|(n, i)| (*n, &i.title)))) {
        return None;
    }
    Some(differ(fit(&mut m.episode_titles.iter().map(|(n, t)| (*n, t)))))
}

fn find(get: Get, m: &ShowMeta, ours: &Ours) -> Result<Option<Found>, String> {
    if ours.aired.is_empty() {
        return Ok(None);
    }
    let (whole, short) = names_of(m);
    let normed = |v: &[String]| v.iter().map(|n| norm(n)).collect::<Vec<_>>();
    let (known, parts) = (normed(&whole), normed(&short));
    let mut seen: HashSet<i64> = HashSet::new();
    for q in whole.iter().chain(&short) {
        let found = results(&get(&search_path(Kind::Tv, q, None))?, Kind::Tv);
        let mut found: Vec<(bool, i64)> = found.iter().take(8).filter(|t| t.genre_ids.contains(&ANIMATION)).filter_map(|t| Some((called(t, &known, &parts)?, t.id.id))).collect();
        found.sort_by_key(|x| !x.0);
        for (sure, id) in found {
            if seen.len() >= PAGES || !seen.insert(id) {
                continue;
            }
            let page = match get(&format!("tv/{id}?language=en-US&append_to_response=external_ids")) {
                Ok(v) => v,
                Err(e) if e == tmdb::NOT_THERE => continue,
                Err(e) => return Err(e),
            };
            let Some(t) = Title::from_details(Kind::Tv, &page) else { continue };
            let eps = episodes(get, &t, ours)?;
            let Some(first) = place(ours, &eps, sure).filter(|&i| !other_length(m, &eps[i..])) else { continue };
            if let Some(instead) = another_seasons(m, ours, &eps, first) {
                return Ok(Some(Found { show: id, eps, first, instead }));
            }
        }
    }
    Ok(None)
}

/// A picture to fetch: the episode's number, where TMDB has it, and the file
/// it goes to.
#[derive(Clone, Debug, PartialEq)]
struct Still {
    n: u32,
    url: String,
    file: String,
}

/// What TMDB has for an entry's episodes and the others don't, and the
/// pictures to fetch: for the episodes in the library only.
fn look(get: Get, cache_dir: &Path, ask: &Ask, now: u64) -> Result<(Names, Vec<Still>), String> {
    let m = &ask.entry;
    let ours = Ours::of(m, now);
    let (mut out, mut stills) = (Names { asked: now, had: ask.have.clone(), ..Default::default() }, Vec::new());
    let (Some(id), Some(f)) = (m.id, find(get, m, &ours)?) else { return Ok((out, stills)) };
    out.show = f.show;
    out.instead = f.instead;
    // The picture that's there already; else it's one to fetch.
    let mut picture = |path: &str, n: u32| -> Option<String> {
        let url = tmdb::image(path, tmdb::STILL);
        if url.is_empty() {
            return None;
        }
        let ext = if path.to_ascii_lowercase().ends_with(".png") { "png" } else { "jpg" };
        let file = format!("{id}/{PICTURE}{n}.{ext}");
        if age(&cache_dir.join(&file), now).is_some_and(|a| a < PICTURES_FRESH) {
            return Some(file);
        }
        stills.push(Still { n, url, file });
        None
    };
    // Does a number's day agree? None: not known on one of the sides.
    let there = |n: u32| f.eps.get(f.first + n as usize - 1);
    let agrees = |n: u32| Some((there(n)?.day? - ours.aired.get(&n)?).abs() <= 1);
    let last = if ours.count > 0 { ours.count } else { ours.aired.keys().next_back().copied().unwrap_or(0) };
    let whole = just_as_long(&f.eps, f.first, ours.count);
    // Where the two lists aren't the same length, one can have an episode the
    // other doesn't count, and all after it are off: only the days say so. A
    // day that's off by itself between two that agree is a slip.
    let ours_there = |n: u32| whole || agrees(n) == Some(true) || ((1..n).rev().find_map(agrees) == Some(true) && (n + 1..=last).find_map(agrees) == Some(true));
    let season = f.eps[f.first].season;
    let numbers: BTreeSet<u32> = (1..=last).chain(ask.have.iter().copied()).filter(|n| *n >= 1).collect();
    for n in numbers {
        let e = if n <= last {
            there(n).filter(|_| ours_there(n))
        } else {
            // A file numbered on from the season before ("26" of a second
            // season), as TMDB counts, too.
            f.eps.iter().find(|x| x.season == season && x.e.number == n)
        };
        let Some(e) = e.map(|x| &x.e) else { continue };
        let had = m.episode_info.get(&n);
        let mut x = Extra::default();
        if (f.instead || !m.episode_titles.get(&n).is_some_and(|t| real_title(t))) && real_title(&e.name) {
            x.title = e.name.clone();
        }
        if had.is_none_or(|i| i.synopsis.is_empty()) {
            x.synopsis = e.overview.clone();
        }
        if had.is_none_or(|i| i.aired.is_empty()) {
            x.aired = e.date.clone();
        }
        if had.is_none_or(|i| i.length_min.is_none()) {
            x.length_min = e.runtime;
        }
        if ask.have.contains(&n) && (f.instead || !m.episode_thumbs.contains_key(&n)) {
            x.thumb = picture(&e.still, n);
        }
        if x != Extra::default() {
            out.episodes.insert(n, x);
        }
    }
    out.unfinished = !stills.is_empty();
    Ok((out, stills))
}

/// An entry whose names are there, and whose pictures are on their way.
struct Begun {
    key: String,
    id: Option<i64>,
    names: Names,
    stills: Vec<Still>,
    fetched: usize,
}

/// The worker's loop: every entry's names first, then the pictures, for the
/// shows with the fewest first. Ends when nothing can come any more.
pub(crate) fn work(asks: &Receiver<(Ask, Auth)>, get: &dyn Fn(&Auth, &str) -> Result<Value, String>, download: Download, cache_dir: &Path, notify: &dyn Fn(MetaEvent), log: &dyn Fn(&str)) {
    let mut begun: Vec<Begun> = Vec::new();
    loop {
        let next = if begun.is_empty() { asks.recv().ok() } else { asks.try_recv().ok() };
        if let Some((ask, auth)) = next {
            let started = std::time::Instant::now();
            let result = look(&|p| get(&auth, p), cache_dir, &ask, crate::library::now());
            let what = match &result {
                Ok((n, _)) if n.show == 0 => "not found".into(),
                Ok((n, s)) => format!("tv {}, {} episodes{}, {} pictures to fetch", n.show, n.episodes.len(), if n.instead { " instead of AniList's" } else { "" }, s.len()),
                Err(e) => e.clone(),
            };
            log(&format!("tmdb names: {:?} took {} ms: {what}", ask.entry.title, started.elapsed().as_millis()));
            let (key, id) = (ask.key, ask.entry.id);
            let result = result.map(|(names, stills)| {
                if !stills.is_empty() {
                    let _ = id.map(|i| std::fs::create_dir_all(cache_dir.join(i.to_string())));
                    begun.push(Begun { key: key.clone(), id, names: names.clone(), stills, fetched: 0 });
                    begun.sort_by_key(|b| std::cmp::Reverse(b.stills.len()));
                }
                names
            });
            notify(MetaEvent::Names { key, id, result });
            continue;
        }
        let Some(b) = begun.last_mut() else { return };
        // (From its first episode on.)
        let s = b.stills.remove(0);
        if download(&s.url, &cache_dir.join(&s.file)) {
            b.names.episodes.entry(s.n).or_default().thumb = Some(s.file);
        }
        b.fetched += 1;
        b.names.unfinished = !b.stills.is_empty();
        if !b.names.unfinished || b.fetched % PART == 0 {
            notify(MetaEvent::Names { key: b.key.clone(), id: b.id, result: Ok(b.names.clone()) });
        }
        if b.stills.is_empty() {
            begun.pop();
        }
    }
}

#[cfg(test)]
mod tests;
