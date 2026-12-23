//! A show's seasons on one card. The library makes a show of every folder of
//! episodes, so a show kept as "Show\Season 1", "Show\Season 2" and
//! "Show\Specials", or as "Show.S01.1080p" and "Show.S02.1080p" side by side,
//! would be several cards. This groups those folders into one series and
//! labels each ("Season 2", "Specials", "Season 1 · Extras") for the show
//! page's season menu. Plain Rust, no UI: app.rs draws it.

use std::collections::HashMap;

use crate::library::{clean_title, season_of};

/// One library show (a folder of episodes), as grouping sees it.
#[derive(Clone, Debug, Default)]
pub struct Folder {
    /// The folder: the library show's key.
    pub key: String,
    /// Its video files.
    pub files: Vec<String>,
    /// The AniList entry it's matched to, its format ("TV", "MOVIE", "OVA",
    /// "SPECIAL", "ONA"), its title and romaji title.
    pub anilist: Option<i64>,
    pub format: String,
    pub title: String,
    pub romaji: String,
    /// The TMDB title it's matched to instead ("tv:1396"), if it is.
    pub tmdb: Option<String>,
    /// Its info comes from TMDB (a Films and TV folder, or a Fix match pick
    /// there): it's one series only with folders whose info does too.
    pub films_tv: bool,
}

/// One show's folders.
#[derive(Clone, Debug, PartialEq)]
pub struct Series {
    /// Indexes into the folders given, in the season menu's order.
    pub members: Vec<usize>,
    /// The menu's label for each member.
    pub labels: Vec<String>,
    /// Members that hold extras (openings, trailers, samples...), not episodes.
    pub extras: Vec<bool>,
    /// Members that are seasons: numbered, the main folder, or a named part.
    pub seasons: usize,
    /// The show's name as its folders give it ("" if they give none).
    pub name: String,
    /// Each member's place in the series.
    pub parts: Vec<Part>,
}

impl Series {
    /// How much member `k` holds, for the season menu: `n` files.
    pub fn holds(&self, k: usize, n: usize) -> String {
        let files = self.extras.get(k) == Some(&true) || self.parts.get(k) == Some(&Part::Kind(Kind::Movies));
        format!("{n} {}{}", if files { "file" } else { "episode" }, if n == 1 { "" } else { "s" })
    }
}

/// What kind of folder holds something other than a season's episodes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Movies,
    Ova,
    Specials,
    Extras,
    Openings,
    Trailers,
    Samples,
    Other,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Movies => "Movies",
            Kind::Ova => "OVA",
            Kind::Specials => "Specials",
            Kind::Extras => "Extras",
            Kind::Openings => "Openings & endings",
            Kind::Trailers => "Trailers",
            Kind::Samples => "Samples",
            Kind::Other => "Other",
        }
    }

    /// Not episodes of the show.
    pub fn extra(self) -> bool {
        self >= Kind::Extras
    }
}

/// What a folder's own name says about it.
#[derive(Clone, Debug, PartialEq)]
enum Tag {
    /// "Season 2", "S02", "2nd Season", "Season 13 - The Alternate Tale".
    Season(u32, String),
    /// "Specials", "NCOP & NCED", "Trailers".
    Kind(Kind),
    /// "New folder": nothing.
    Plain,
}

/// A folder's place in its series: a season (and what its folder calls it),
/// the main folder, a part with a name of its own, or a kind of folder.
#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    Season(u32, String),
    Main,
    Named(String),
    Kind(Kind),
}

/// Lower-case runs of letters and digits with where they start and end:
/// "Steins;Gate 0" -> steins, gate, 0.
fn spans(s: &str) -> Vec<(usize, usize, String)> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in s.char_indices() {
        match (c.is_alphanumeric(), start) {
            (true, None) => start = Some(i),
            (false, Some(st)) => {
                out.push((st, i, s[st..i].to_lowercase()));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(st) = start {
        out.push((st, s.len(), s[st..].to_lowercase()));
    }
    out
}

pub(crate) fn tokens(s: &str) -> Vec<String> {
    spans(s).into_iter().map(|(_, _, w)| w).collect()
}

fn number(s: &str) -> Option<u32> {
    (!s.is_empty() && s.len() <= 2 && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse().ok()).flatten()
}

/// A season the words at `i` name, and how many words that takes: "season
/// 2", "s02", "2nd season". Not "s01e05": that's an episode.
fn season_at(ts: &[String], i: usize) -> Option<(u32, usize)> {
    let t = ts[i].as_str();
    if t == "season" {
        return ts.get(i + 1).and_then(|n| number(n)).map(|n| (n, 2));
    }
    if let Some(n) = t.strip_prefix('s').and_then(number) {
        return Some((n, 1));
    }
    let ord = ["st", "nd", "rd", "th"].iter().find_map(|x| t.strip_suffix(x)).and_then(number);
    match (ord, ts.get(i + 1)) {
        (Some(n), Some(next)) if next == "season" => Some((n, 2)),
        _ => None,
    }
}

/// A word naming a kind of folder ("Specials", "NCOP", "Trailers").
pub(crate) fn kind_word(w: &str) -> Option<Kind> {
    Some(match w {
        "movie" | "movies" | "film" | "films" => Kind::Movies,
        "ova" | "ovas" | "oad" | "oads" => Kind::Ova,
        "special" | "specials" | "sp" | "sps" => Kind::Specials,
        "extra" | "extras" | "bonus" | "featurette" | "featurettes" => Kind::Extras,
        "nc" | "ncop" | "nced" | "creditless" | "op" | "ed" | "ops" | "eds" | "openings" | "endings" => Kind::Openings,
        "trailer" | "trailers" | "pv" | "pvs" | "cm" | "cms" | "promo" | "promos" | "preview" | "previews" | "teaser" | "teasers" => {
            Kind::Trailers
        }
        "sample" | "samples" => Kind::Samples,
        "other" | "others" | "misc" => Kind::Other,
        _ => return None,
    })
}

/// Release and batch words that end a show's name in a folder's name.
pub(crate) fn junk_word(t: &str) -> bool {
    matches!(
        t,
        "complete"
            | "batch"
            | "episodes"
            | "episode"
            | "bluray"
            | "bdrip"
            | "bd"
            | "web"
            | "webrip"
            | "webdl"
            | "hevc"
            | "avc"
            | "x264"
            | "x265"
            | "h264"
            | "h265"
            | "10bit"
            | "8bit"
            | "dual"
            | "multi"
            | "multisub"
            | "multisubs"
            | "remux"
    ) || (t.len() >= 4 && t.ends_with('p') && t[..t.len() - 1].bytes().all(|b| b.is_ascii_digit()))
}

/// Kind words that end a show's name ("Bleach Movies", "Drifters OVA").
pub(crate) fn ends_name(t: &str) -> bool {
    matches!(
        t,
        "movies"
            | "movie"
            | "ova"
            | "ovas"
            | "oad"
            | "oads"
            | "specials"
            | "extras"
            | "nc"
            | "ncop"
            | "nced"
            | "creditless"
            | "trailers"
            | "pv"
            | "pvs"
            | "samples"
            | "sample"
            | "featurettes"
    )
}

/// Separators and "the" / "and" / "of" off the end of a name.
pub(crate) fn trim_name(s: &str) -> String {
    let mut s = s.to_string();
    loop {
        let t = s.trim_end_matches(|c: char| !c.is_alphanumeric() && !matches!(c, '!' | '?' | ')')).trim_end().to_string();
        match t.rsplit_once(' ') {
            Some((head, last)) if matches!(last.to_lowercase().as_str(), "the" | "and" | "of") => s = head.to_string(),
            _ => return t,
        }
    }
}

/// "01. Tokyo Ghoul" -> 1, "Tokyo Ghoul": numbered so that they sort.
fn numbered(name: &str) -> (Option<u32>, &str) {
    match name.split_once(". ").map(|(n, rest)| (number(n.trim()), rest.trim())) {
        Some((Some(n), rest)) if !rest.is_empty() && !rest.eq_ignore_ascii_case("season") => (Some(n), rest),
        _ => (None, name),
    }
}

pub(crate) fn unnumbered(name: &str) -> &str {
    numbered(name).1
}

/// The show's name in a folder's name, before its season, release or batch
/// words: "Call.of.the.Night.S02.1080p.BluRay" -> "Call of the Night",
/// "[Anime Time] Bleach Complete Series & Movies" -> "Bleach".
pub fn series_name(folder: &str) -> String {
    let t = clean_title(unnumbered(folder));
    let sp = spans(&t);
    let ts: Vec<String> = sp.iter().map(|x| x.2.clone()).collect();
    let cut = (1..ts.len()).find(|&i| season_at(&ts, i).is_some() || junk_word(&ts[i]) || ends_name(&ts[i]));
    trim_name(match cut {
        Some(i) => &t[..sp[i].0],
        None => &t,
    })
}

/// What a folder's name alone says: a season, a kind of folder, or nothing
/// ("New folder"); None for a name of its own.
fn tag(name: &str) -> Option<Tag> {
    let t = clean_title(unnumbered(name));
    let sp = spans(&t);
    let ts: Vec<String> = sp.iter().map(|x| x.2.clone()).collect();
    if ts.is_empty() {
        return None;
    }
    if let Some((n, len)) = season_at(&ts, 0) {
        // "Season 13 - Zanpakutō The Alternate Tale": the rest is its name.
        let rest = sp.get(len).map(|x| t[x.0..].trim().to_string()).unwrap_or_default();
        return Some(Tag::Season(n, rest));
    }
    if ts.iter().all(|w| kind_word(w).is_some() || w == "and") {
        return ts.iter().find_map(|w| kind_word(w)).map(Tag::Kind);
    }
    let plain = ts[0] == "new" && ts.get(1).is_some_and(|w| w == "folder") && ts.len() <= 3;
    plain.then_some(Tag::Plain)
}

/// The folder's name alone is a season or a kind of folder ("Season 2",
/// "Specials", "NC", "New folder"), not a name of its own.
pub fn is_generic(name: &str) -> bool {
    tag(name).is_some()
}

/// A folder of openings, samples or trailers by its own name ("Extra", "NC").
pub fn extras_folder(key: &str) -> bool {
    matches!(tag(last_part(key)), Some(Tag::Kind(k)) if k.extra())
}

/// The kind of folder a name alone says ("Specials", "NCOP & NCED").
pub(crate) fn kind_named(name: &str) -> Option<Kind> {
    match tag(name) {
        Some(Tag::Kind(k)) => Some(k),
        _ => None,
    }
}

/// The season a title names ("Mushoku Tensei Season 2" -> 2), if it names one.
pub fn season_named(title: &str) -> Option<u32> {
    let ts = tokens(title);
    (0..ts.len()).find_map(|i| season_at(&ts, i).map(|x| x.0))
}

/// A title without the season in it, for names that say the season
/// themselves: "Aoashi Season 2" -> "Aoashi".
pub fn bare_title(title: &str) -> String {
    let sp = spans(title);
    let ts: Vec<String> = sp.iter().map(|x| x.2.clone()).collect();
    match (1..ts.len()).find(|&i| season_at(&ts, i).is_some()) {
        Some(i) => trim_name(&title[..sp[i].0]),
        None => title.trim().to_string(),
    }
}

/// What kind of file a name says ("... - NCED01", "Season 2 OVA", "The
/// Movie 3"), for a folder whose name doesn't.
pub(crate) fn file_kind(file: &str) -> Option<Kind> {
    let stem = std::path::Path::new(file).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    tokens(&stem).iter().find_map(|w| match w.trim_end_matches(|c: char| c.is_ascii_digit()) {
        "ova" | "oad" => Some(Kind::Ova),
        "special" | "specials" => Some(Kind::Specials),
        "movie" => Some(Kind::Movies),
        "ncop" | "nced" | "nc" | "creditless" => Some(Kind::Openings),
        "trailer" | "pv" | "preview" | "teaser" => Some(Kind::Trailers),
        _ => None,
    })
}

/// The value at least half of the items have (and at least one).
fn most<T: PartialEq + Clone>(items: impl Iterator<Item = Option<T>>) -> Option<T> {
    let items: Vec<Option<T>> = items.collect();
    let mut best: Option<(T, usize)> = None;
    for v in items.iter().flatten() {
        let n = items.iter().filter(|x| x.as_ref() == Some(v)).count();
        if best.as_ref().is_none_or(|(_, m)| n > *m) {
            best = Some((v.clone(), n));
        }
    }
    best.filter(|(_, n)| *n * 2 >= items.len()).map(|(v, _)| v)
}

/// The text of `name` after its first `k` words, without what separates it:
/// "Tokyo Ghoul √A" -> "√A".
fn after_words(name: &str, k: usize) -> String {
    let at = k.checked_sub(1).map_or(0, |k| spans(name).get(k).map_or(name.len(), |x| x.1));
    name[at..].trim_start_matches(|c: char| c.is_whitespace() || "-–—:~.,;!?'\"/&+)".contains(c)).trim_end().to_string()
}

/// The first `k` words of `name`, as written.
fn first_words(name: &str, k: usize) -> String {
    match spans(name).get(k.saturating_sub(1)) {
        Some(x) if k > 0 => trim_name(&name[..x.1]),
        _ => String::new(),
    }
}

fn norm_path(p: &str) -> String {
    p.replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

fn parent(p: &str) -> Option<&str> {
    p.rsplit_once('\\').map(|(h, _)| h).filter(|h| !h.is_empty())
}

fn last_part(p: &str) -> &str {
    p.rsplit(['\\', '/']).find(|x| !x.is_empty()).unwrap_or(p)
}

/// The year a folder's name gives ("Rurouni Kenshin (2023)").
fn year(name: &str) -> Option<u32> {
    tokens(name).iter().skip(1).filter(|t| t.len() == 4).filter_map(|t| t.parse().ok()).find(|y| (1950..2100).contains(y))
}

/// What folders say by where they are and what they're called, whatever
/// they're matched to.
struct Places<'a> {
    paths: Vec<String>,
    roots: Vec<String>,
    /// The folder's own name.
    own: Vec<&'a str>,
    /// The show's name a folder gives, its own or a generic folder's parent's
    /// ("Saga of Tanya The evil\Season 2"), and the year beside it; none for
    /// one in a library folder.
    show: Vec<(String, Option<u32>)>,
}

impl<'a> Places<'a> {
    fn new(keys: &[&'a str], roots: &[String]) -> Self {
        let roots: Vec<String> = roots.iter().map(|r| norm_path(r)).collect();
        let show = |key: &str| {
            let mut dir = key.trim_end_matches(['\\', '/']);
            loop {
                if tag(last_part(dir)).is_none() {
                    return (series_name(last_part(dir)), year(last_part(dir)));
                }
                match dir.rsplit_once(['\\', '/']) {
                    Some((up, _)) if !up.is_empty() && !roots.contains(&norm_path(up)) => dir = up,
                    _ => return Default::default(),
                }
            }
        };
        let show = keys.iter().map(|k| show(k)).collect();
        Places { paths: keys.iter().map(|k| norm_path(k)).collect(), own: keys.iter().map(|k| last_part(k)).collect(), show, roots }
    }

    fn is_root(&self, p: &str) -> bool {
        self.roots.iter().any(|r| r == p)
    }

    /// Its own name says it's a part of a show ("Season 2", "Show S02",
    /// "Extra"), not a show.
    fn part(&self, i: usize) -> bool {
        tag(self.own[i]).is_some() || season_named(self.own[i]).is_some()
    }

    /// Both folders give the same show, and not two years.
    fn same_show(&self, i: usize, j: usize) -> bool {
        let ((a, x), (b, y)) = (&self.show[i], &self.show[j]);
        !a.is_empty() && tokens(a) == tokens(b) && (x.is_none() || y.is_none() || x == y)
    }

    /// A folder, and one it's in, the nearest first.
    fn inside(&self) -> Vec<(usize, usize)> {
        let at: HashMap<&str, usize> = self.paths.iter().enumerate().map(|(i, p)| (p.as_str(), i)).collect();
        let mut out = Vec::new();
        for (i, p) in self.paths.iter().enumerate() {
            let mut up = parent(p);
            while let Some(d) = up.filter(|d| !self.is_root(d)) {
                out.extend(at.get(d).map(|&j| (i, j)));
                up = parent(d);
            }
        }
        out
    }

    /// Side by side in a folder that isn't a library folder, and named after
    /// it, or starting with the same two words.
    fn beside(&self) -> Vec<(usize, usize)> {
        let squash = |s: &str| tokens(s).concat();
        let mut kids: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, p) in self.paths.iter().enumerate() {
            if let Some(d) = parent(p).filter(|d| !self.is_root(d)) {
                kids.entry(d).or_default().push(i);
            }
        }
        let mut out = Vec::new();
        for (dir, ks) in &kids {
            let dir_name = squash(&series_name(last_part(dir)));
            let related = |i: usize| {
                let me = squash(&self.show[i].0);
                tag(self.own[i]).is_some() || (dir_name.len() >= 3 && me.len() >= 3 && (me.starts_with(&dir_name) || dir_name.starts_with(&me)))
            };
            let named: Vec<usize> = ks.iter().copied().filter(|&i| related(i)).collect();
            let parts: Vec<usize> = named.iter().copied().filter(|&i| self.part(i)).collect();
            out.extend(parts.windows(2).chain(named.windows(2)).map(|w| (w[0], w[1])));
            for (a, &i) in ks.iter().enumerate() {
                for &j in &ks[a + 1..] {
                    let (x, y) = (tokens(&self.show[i].0), tokens(&self.show[j].0));
                    if x.iter().zip(&y).take_while(|(p, q)| p == q).count() >= 2 {
                        out.push((i, j));
                    }
                }
            }
        }
        out
    }

    /// Folders of one name in one library folder ("Call.of.the.Night.S01..."
    /// and "...S02..."), unless their years differ.
    fn alike(&self) -> Vec<(usize, usize)> {
        let root = |i: usize| self.roots.iter().filter(|r| self.paths[i].starts_with(&format!("{r}\\"))).max_by_key(|r| r.len());
        let mut out = Vec::new();
        let mut had: HashMap<(Option<&String>, String), Vec<usize>> = HashMap::new();
        for (i, (name, _)) in self.show.iter().enumerate() {
            let name = tokens(name).join(" ");
            if name.len() < 3 {
                continue;
            }
            let others = had.entry((root(i), name)).or_default();
            out.extend(others.iter().filter(|&&j| self.same_show(i, j)).map(|&j| (i, j)));
            others.push(i);
        }
        out
    }
}

/// What a folder goes by that nothing was picked for: the pick of the folder
/// it's in, else the one all the picked folders of its show have. (Season 1
/// was matched on AniList by hand: so Season 2 is looked for there, too.)
pub fn inherited<T: Copy + PartialEq>(keys: &[&str], roots: &[String], picked: &[Option<T>]) -> Vec<Option<T>> {
    let p = Places::new(keys, roots);
    let inside = p.inside();
    let mut set: Vec<usize> = (0..keys.len()).collect();
    for (a, b) in inside.iter().copied().chain(p.beside()).chain(p.alike()) {
        let (a, b) = (set[a], set[b]);
        set.iter_mut().filter(|x| **x == a).for_each(|x| *x = b);
    }
    (0..keys.len())
        .map(|i| {
            picked[i].or_else(|| inside.iter().filter(|x| x.0 == i).find_map(|x| picked[x.1])).or_else(|| {
                let mut all = (0..keys.len()).filter(|&k| set[k] == set[i]).filter_map(|k| picked[k]);
                all.next().filter(|first| all.all(|x| x == *first))
            })
        })
        .collect()
}

/// Folders joined into series. A set keeps the TMDB title its folders are
/// matched to: sets of two different ones never join (TMDB has one title
/// for all of a show's seasons, so two are a film and its remake, or two
/// shows of one name). Anime folders and Films and TV folders don't join
/// either: a live-action One Piece isn't a season of the anime. Only where
/// the folders themselves say so ("Show\Season 1" and "Show\Season 2") they
/// are one show, whatever each is matched to.
struct Sets {
    up: Vec<usize>,
    title: Vec<Option<String>>,
    /// None: it has both.
    films_tv: Vec<Option<bool>>,
}

impl Sets {
    fn new(folders: &[Folder]) -> Sets {
        Sets {
            up: (0..folders.len()).collect(),
            title: folders.iter().map(|f| f.tmdb.clone()).collect(),
            films_tv: folders.iter().map(|f| Some(f.films_tv)).collect(),
        }
    }

    fn find(&mut self, i: usize) -> usize {
        let mut r = i;
        while self.up[r] != r {
            r = self.up[r];
        }
        let mut i = i;
        while self.up[i] != r {
            let next = self.up[i];
            self.up[i] = r;
            i = next;
        }
        r
    }

    /// `sure`: the folders say that they're one show's.
    fn join(&mut self, a: usize, b: usize, sure: bool) {
        let (a, b) = (self.find(a), self.find(b));
        let two_kinds = matches!((self.films_tv[a], self.films_tv[b]), (Some(x), Some(y)) if x != y);
        let two_titles = matches!((&self.title[a], &self.title[b]), (Some(x), Some(y)) if x != y);
        if a == b || !sure && (two_kinds || two_titles) {
            return;
        }
        let (keep, gone) = (a.min(b), a.max(b));
        self.up[gone] = keep;
        if self.films_tv[keep] != self.films_tv[gone] {
            self.films_tv[keep] = None;
        }
        if self.title[keep].is_none() {
            self.title[keep] = self.title[gone].take();
        }
    }
}

/// The folders grouped into series, in the order of each one's first folder.
/// Folders are one show's when:
/// - one is inside the other (a show's "Extras" or "Specials" folder);
/// - they're matched to the same AniList entry or TMDB title (folders
///   matched to two different TMDB titles aren't, nor an anime folder's show
///   and a Films and TV folder's, unless their own names say they're parts of
///   the show they lie in: "Season 2", "Extra");
/// - they give the same show name ("Call.of.the.Night.S01..." and "...S02...";
///   a folder named "Season 2" or "Specials" gives its parent folder's);
/// - they're side by side in a folder (not a library folder itself) and named
///   after it, or start with the same two words ("Saiki K\Saiki Kusuo no
///   Psi-nan" and "...Psi-nan 2"). A folder of unrelated shows stays apart.
pub fn group(folders: &[Folder], roots: &[String]) -> Vec<Series> {
    let n = folders.len();
    let keys: Vec<&str> = folders.iter().map(|f| f.key.as_str()).collect();
    let places = Places::new(&keys, roots);
    let mut sets = Sets::new(folders);
    // Inside another show's folder.
    for (i, j) in places.inside() {
        sets.join(i, j, places.part(i) && places.same_show(i, j));
    }
    // The same AniList entry; the same show name, as the folders give it or
    // as AniList titles it ("Firefly Wedding" and a "Hotaru no Yomeiri"
    // folder matched to Firefly Wedding).
    let mut first: HashMap<String, usize> = HashMap::new();
    for i in 0..n {
        let f = &folders[i];
        // A folder of extras is no entry's: what was found for "Extra" is
        // some other show, or another show's extras, too.
        let extras = matches!(tag(places.own[i]), Some(Tag::Kind(k)) if k.extra());
        let titles = if extras { ["", ""] } else { [f.title.as_str(), f.romaji.as_str()] };
        let names = [places.show[i].0.as_str(), titles[0], titles[1]].map(|s| tokens(s).join(" "));
        let mut keys: Vec<String> = f.anilist.filter(|_| !extras).map(|id| format!("id {id}")).into_iter().collect();
        keys.extend(f.tmdb.as_ref().filter(|_| !extras).map(|t| format!("tmdb {t}")));
        keys.extend(names.into_iter().filter(|s| s.len() >= 3).map(|s| format!("name {s}")));
        // Anime and Films and TV folders' keys apart: a name of both joins
        // each one's own.
        for k in keys.into_iter().map(|k| if f.films_tv { format!("films {k}") } else { k }) {
            match first.get(&k) {
                Some(&j) => sets.join(i, j, false),
                None => {
                    first.insert(k, i);
                }
            }
        }
    }
    for (i, j) in places.beside() {
        sets.join(i, j, places.part(i) && places.part(j) && places.same_show(i, j));
    }
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut slot: HashMap<usize, usize> = HashMap::new();
    for i in 0..n {
        let r = sets.find(i);
        let g = *slot.entry(r).or_insert_with(|| {
            groups.push(Vec::new());
            groups.len() - 1
        });
        groups[g].push(i);
    }
    groups.into_iter().map(|m| series(folders, &places, m)).collect()
}

/// One series: its name, each member's part, label and place.
fn series(folders: &[Folder], places: &Places, members: Vec<usize>) -> Series {
    let (paths, own) = (&places.paths, &places.own);
    let show: Vec<&str> = places.show.iter().map(|s| s.0.as_str()).collect();
    // The show's name: the words all its folders' show names start with,
    // else the one most of them give.
    let named: Vec<usize> = members.iter().copied().filter(|&i| !show[i].is_empty()).collect();
    let all: Vec<Vec<String>> = named.iter().map(|&i| tokens(show[i])).collect();
    let k = all.first().map(|f| (0..f.len()).take_while(|&w| all.iter().all(|t| t.get(w) == f.get(w))).count()).unwrap_or(0);
    let name = match named.first() {
        Some(&i) if k > 0 => first_words(show[i], k),
        _ => most(named.iter().map(|&i| Some(tokens(show[i]).join(" "))))
            .and_then(|t| named.iter().find(|&&i| tokens(show[i]).join(" ") == t).map(|&i| show[i].to_string()))
            .unwrap_or_default(),
    };
    let base = tokens(&name);
    let mut parts: Vec<Part> = members
        .iter()
        .map(|&i| {
            let f = &folders[i];
            match tag(own[i]) {
                Some(Tag::Season(s, rest)) => return Part::Season(s, rest),
                Some(Tag::Kind(k)) => return Part::Kind(k),
                _ => {}
            }
            let mine = clean_title(unnumbered(own[i]));
            let ts = tokens(&mine);
            if let Some(s) = (0..ts.len()).find_map(|w| season_at(&ts, w).map(|x| x.0)) {
                return Part::Season(s, String::new());
            }
            if let Some(s) = most(f.files.iter().map(|x| season_of(x))) {
                return if s == 0 { Part::Kind(Kind::Specials) } else { Part::Season(s, String::new()) };
            }
            if let Some(k) = most(f.files.iter().map(|x| file_kind(x))) {
                return Part::Kind(k);
            }
            // What its name adds to the show's ("Kanketsu-hen"; "2" is season 2).
            if !base.is_empty() && ts.len() > base.len() && ts[..base.len()] == base[..] {
                let rest = after_words(&mine, base.len());
                let rest_ts = tokens(&rest);
                let cut = (0..rest_ts.len()).find(|&w| season_at(&rest_ts, w).is_some() || junk_word(&rest_ts[w]) || ends_name(&rest_ts[w]));
                let rest = match cut {
                    Some(0) => String::new(),
                    Some(w) => first_words(&rest, w),
                    None => trim_name(&rest),
                };
                if let Some(s) = number(&rest) {
                    return Part::Season(s, String::new());
                }
                if !rest.is_empty() {
                    return Part::Named(rest);
                }
            }
            match f.format.to_uppercase().as_str() {
                "MOVIE" => Part::Kind(Kind::Movies),
                "OVA" => Part::Kind(Kind::Ova),
                "SPECIAL" => Part::Kind(Kind::Specials),
                _ => Part::Main,
            }
        })
        .collect();
    // The one main folder next to seasons 2 and up is season 1.
    let mains: Vec<usize> = (0..parts.len()).filter(|&p| parts[p] == Part::Main).collect();
    let first = |parts: &[Part]| parts.iter().any(|p| matches!(p, Part::Season(1, _)));
    let later = parts.iter().any(|p| matches!(p, Part::Season(x, _) if *x >= 2));
    if mains.len() == 1 && !first(&parts) && later {
        parts[mains[0]] = Part::Season(1, String::new());
    }
    // Next to season 1 alone, main folders are season 1 too: another copy, or
    // episodes downloaded under another name.
    if first(&parts) && !later {
        for p in parts.iter_mut().filter(|p| **p == Part::Main) {
            *p = Part::Season(1, String::new());
        }
    }
    let label = |i: usize, p: &Part| match p {
        Part::Season(s, rest) if rest.is_empty() => format!("Season {s}"),
        Part::Season(s, rest) => format!("Season {s} – {rest}"),
        Part::Main => Some(folders[i].title.clone())
            .filter(|t| !t.is_empty())
            .or_else(|| Some(series_name(own[i])).filter(|t| !t.is_empty()))
            .unwrap_or_else(|| clean_title(own[i])),
        Part::Named(r) => r.clone(),
        Part::Kind(k) => k.label().to_string(),
    };
    let mut labels: Vec<String> = members.iter().zip(&parts).map(|(&i, p)| label(i, p)).collect();
    // Extras inside another member's folder are that member's ("Season 2 ·
    // Openings & endings"), and so is a kind of folder whose label another
    // member has too ("Specials · Tanya Mini").
    let holder: Vec<Option<usize>> = members
        .iter()
        .map(|&i| {
            (0..members.len()).filter(|&o| members[o] != i && paths[i].starts_with(&format!("{}\\", paths[members[o]]))).max_by_key(|&o| paths[members[o]].len())
        })
        .collect();
    let own_labels = labels.clone();
    for p in 0..members.len() {
        let twice = own_labels.iter().filter(|l| **l == own_labels[p]).count() > 1;
        if let (Part::Kind(k), Some(h)) = (&parts[p], holder[p]) {
            if k.extra() || twice {
                let mine = if own_labels[p] == own_labels[h] { clean_title(own[members[p]]) } else { own_labels[p].clone() };
                labels[p] = format!("{} · {mine}", own_labels[h]);
            }
        }
    }
    let rank = |p: &Part| -> (u32, u32) {
        match p {
            Part::Season(s, _) => (0, *s),
            Part::Main => (1, 0),
            Part::Named(_) => (2, 0),
            Part::Kind(k) => (3 + *k as u32, 0),
        }
    };
    let mut order: Vec<usize> = (0..members.len()).collect();
    order.sort_by(|&a, &b| {
        let key = |p: usize| match (&parts[p], holder[p]) {
            (Part::Kind(_), Some(h)) => (rank(&parts[h]), 1, rank(&parts[p])),
            _ => (rank(&parts[p]), 0, (0, 0)),
        };
        // The number a batch gives its folders goes before the alphabet.
        let place = |p: usize| numbered(own[members[p]]).0;
        key(a).cmp(&key(b)).then_with(|| place(a).cmp(&place(b))).then_with(|| labels[a].to_lowercase().cmp(&labels[b].to_lowercase())).then(members[a].cmp(&members[b]))
    });
    let extras: Vec<bool> = order.iter().map(|&p| matches!(parts[p], Part::Kind(k) if k.extra())).collect();
    // Seasons: each number once (two folders of season 1 are one season),
    // the main folder, named parts.
    let mut numbers: Vec<u32> = parts.iter().filter_map(|p| if let Part::Season(s, _) = p { Some(*s) } else { None }).collect();
    numbers.sort_unstable();
    numbers.dedup();
    let seasons = numbers.len() + parts.iter().filter(|p| matches!(p, Part::Main | Part::Named(_))).count();
    Series {
        members: order.iter().map(|&p| members[p]).collect(),
        labels: order.iter().map(|&p| labels[p].clone()).collect(),
        extras,
        seasons,
        name,
        parts: order.iter().map(|&p| parts[p].clone()).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(key: &str, files: &[&str], anilist: Option<i64>, format: &str, title: &str) -> Folder {
        Folder {
            key: key.into(),
            files: files.iter().map(|f| format!("{key}\\{f}")).collect(),
            anilist,
            format: format.into(),
            title: title.into(),
            romaji: String::new(),
            tmdb: None,
            films_tv: false,
        }
    }

    /// The series as (labels in order), by its first member's folder name.
    fn shapes(folders: &[Folder]) -> Vec<Vec<String>> {
        group(folders, &["E:\\Tv".to_string()]).into_iter().map(|s| s.labels).collect()
    }

    #[test]
    fn show_names_in_folder_names() {
        assert_eq!(series_name("Call.of.the.Night.S02.1080p.BluRay.Dual-Audio.Opus.2.0.x265-YURASUKA"), "Call of the Night");
        assert_eq!(series_name("[Anime Time] Bleach Complete Series & Movies"), "Bleach");
        assert_eq!(series_name("[Judas] Hunter x Hunter (2011) - Episodes 001-148"), "Hunter x Hunter");
        assert_eq!(series_name("Shijou Saikyou no Deshi Kenichi S01 1080p Dual Audio BDRip 10 bits DD x265-EMBER"), "Shijou Saikyou no Deshi Kenichi");
        assert_eq!(series_name("[Anime Time] Kaguya Sama - Love Is War Season 02"), "Kaguya Sama - Love Is War");
        assert_eq!(series_name("Drifters OVA"), "Drifters");
        assert_eq!(series_name("Bleach The Movie"), "Bleach");
        assert_eq!(series_name("Steins;Gate 0 (2018)"), "Steins;Gate 0");
        assert_eq!(series_name("Special A"), "Special A");
        assert_eq!(tag("Season 13 - Zanpakutō The Alternate Tale"), Some(Tag::Season(13, "Zanpakutō The Alternate Tale".into())));
        assert_eq!(tag("S02"), Some(Tag::Season(2, String::new())));
        assert_eq!(tag("2nd Season"), Some(Tag::Season(2, String::new())));
        assert_eq!(tag("NCOP & NCED"), Some(Tag::Kind(Kind::Openings)));
        assert_eq!(tag("New folder"), Some(Tag::Plain));
        assert_eq!(tag("Saiki Kusuo no Psi-nan"), None);
    }

    #[test]
    fn seasons_in_their_own_folders() {
        let t = "E:\\Tv\\Saga of Tanya The evil";
        let k = "E:\\Tv\\Saiki K";
        let a = "E:\\Tv\\The Apothecary Diaries";
        let folders = [
            folder(&format!("{t}\\Other"), &["Saga of Tanya The Evil - (S1) NCED 1 - Los! Los! Los!.mkv"], None, "", ""),
            folder(&format!("{t}\\Season 1"), &["Saga Of Tanya The Evil - S01E01 - The Devil Of The Rhine.mkv"], Some(100878), "MOVIE", "Saga of Tanya the Evil - the Movie -"),
            folder(&format!("{t}\\Season 2"), &["Saga.of.Tanya.the.Evil.S02E01.Salamander.Combat.Team.mkv"], Some(21613), "TV", "Saga of Tanya the Evil"),
            folder(&format!("{t}\\Specials"), &["Saga Of Tanya The Evil - S00E15 - Saga Of Tanya The Evil The Movie.mkv"], Some(100878), "MOVIE", ""),
            folder(&format!("{t}\\Specials\\Tanya Mini"), &["Saga Of Tanya The Evil - S00E01 - Mini - Episode 00.mkv"], Some(100878), "MOVIE", ""),
            folder(&format!("{t}\\Trailers"), &["Saga of Tanya The Evil - Season 1 Trailer 1.mkv"], Some(21613), "TV", ""),
            folder(&format!("{k}\\Saiki Kusuo no Psi-nan"), &["[DB]Saiki Kusuo no Psi-nan_-_01_(Dual Audio_10bit_BD1080p_x265).mkv"], Some(19469), "ONA", "Saiki Kusuo no Ψ-nan (ONA)"),
            folder(&format!("{k}\\Saiki Kusuo no Psi-nan 2"), &["[DB]Saiki Kusuo no Psi-nan 2_-_01_(10bit_BD1080p_x265).mkv"], Some(19469), "ONA", ""),
            folder(&format!("{k}\\Saiki Kusuo no Psi-nan 2\\Extras"), &["[DB]Saiki Kusuo no Psi-nan 2_-_NCED01_(10bit_BD1080p_x265).mkv"], None, "", ""),
            folder(&format!("{k}\\Saiki Kusuo no Psi-nan Kanketsu-hen"), &["[DB]Saiki Kusuo no Psi-nan Kanketsu-hen_-_01_(10bit_WEB1080p_x265).mkv"], None, "", ""),
            folder(&format!("{k}\\Saiki Kusuo no Psi-nan\\Extras"), &["[DB]Saiki Kusuo no Psi-nan_-_NCED01_(10bit_BD1080p_x265).mkv"], None, "", ""),
            folder(&format!("{a}\\New folder"), &["The Apothecary Diaries - S01E01 - Maomao.mkv", "The Apothecary Diaries - S01E02 - Chilly Apothecary.mkv"], Some(161645), "TV", "The Apothecary Diaries"),
            folder(&format!("{a}\\The Apothecary Diaries S02 1080p Dual Audio WEBRip DD+ x265-EMBER"), &["S02E01-Maomao and Maomao [F878C427].mkv"], None, "", ""),
        ];
        assert_eq!(
            shapes(&folders),
            [
                vec!["Season 1", "Season 2", "Specials", "Specials · Tanya Mini", "Trailers", "Other"],
                vec!["Season 1", "Season 1 · Extras", "Season 2", "Season 2 · Extras", "Kanketsu-hen"],
                vec!["Season 1", "Season 2"],
            ]
        );
        let s = group(&folders, &["E:\\Tv".to_string()]);
        assert_eq!((s[0].name.as_str(), s[1].name.as_str(), s[2].name.as_str()), ("Saga of Tanya The evil", "Saiki Kusuo no Psi-nan", "The Apothecary Diaries"));
        assert_eq!((s[0].seasons, s[1].seasons), (2, 3));
        assert_eq!(s[0].extras, [false, false, false, false, true, true]);
    }

    #[test]
    fn seasons_side_by_side_and_batches() {
        let b = "E:\\Tv\\[Anime Time] Bleach Complete Series & Movies";
        let kg = "E:\\Tv\\[Anime Time] Kaguya Sama - Love Is War (S01+S02+S03+OVA+PV) [BD][Dual Audio][1080p] [Batch] Kaguya-sama wa Kokurasetai Tensai-tachi no Renai Zunousen";
        let folders = [
            folder("E:\\Tv\\Call.of.the.Night.S01.1080p.BluRay.10-Bit.Dual-Audio.FLAC2.0.x265-YURASUKA", &["Call.of.the.Night.S01E01.1080p.mkv"], Some(141391), "TV", "Call of the Night"),
            folder("E:\\Tv\\Call.of.the.Night.S02.1080p.BluRay.Dual-Audio.Opus.2.0.x265-YURASUKA", &["Call.of.the.Night.S02E01.1080p.mkv"], Some(141391), "TV", "Call of the Night"),
            folder(&format!("{b}\\Bleach Movies"), &["Bleach - The Movie 3 - Fade To Black.mkv"], None, "", ""),
            folder(&format!("{b}\\Season 1 - The Substitute Soul Reaper"), &["Bleach - 007 - Greetings From A Stuffed Toy.mkv"], None, "", ""),
            folder(&format!("{b}\\Season 13 - Zanpakutō The Alternate Tale"), &["Bleach - 252 - Byakuya.mkv"], None, "", ""),
            folder("E:\\Tv\\Bleach", &["Bleach - 01 - A Shinigami is Born!.mkv", "Bleach - 02 - A Shinigami's Work.mkv"], Some(269), "TV", "Bleach"),
            folder(kg, &["[Anime Time] Kaguya Sama - Love Is War Season 2 OVA.mkv", "[Anime Time] Kaguya Sama - Love Is War Season 3 OVA.mkv"], Some(101921), "TV", "Kaguya-sama: Love is War"),
            folder(&format!("{kg}\\[Anime Time] Kaguya Sama - Love Is War"), &["[Anime Time] Kaguya Sama - Love Is War - 01.mkv"], Some(101921), "TV", "Kaguya-sama: Love is War"),
            folder(&format!("{kg}\\[Anime Time] Kaguya Sama - Love Is War Season 02"), &["[Anime Time] Kaguya Sama - Love Is War Season 2 - 01.mkv"], Some(101921), "TV", "Kaguya-sama: Love is War"),
            folder(&format!("{kg}\\[Anime Time] Kaguya Sama - Love Is War Season 02\\NC"), &["ED.mkv"], None, "", ""),
            folder("E:\\Tv\\Drifters", &["[Cleo]Drifters_-_01_(Dual Audio_10bit_BD1080p_x265).mkv"], Some(21123), "TV", "DRIFTERS"),
            folder("E:\\Tv\\Drifters\\Drifters OVA", &["[Cleo]Drifters_-_OVA_1_(10bit_BD1080p_x265).mkv"], Some(16932), "OVA", "Drifters (OVA)"),
            folder("E:\\Tv\\berserk", &["Berserk  E01 - The Branded Swordsman.mkv"], Some(33), "TV", "Berserk"),
            folder("E:\\Tv\\berserk\\Sample", &["Berserk - S00E01 - Outtake 1.mkv"], None, "", ""),
            // Not matched, but named as AniList titles the other one.
            folder("E:\\Tv\\Firefly Wedding", &["Firefly.Wedding.S01E03.A.Guardian.Mouse.1080p.mkv"], None, "", ""),
            Folder { romaji: "Hotaru no Yomeiri".into(), ..folder("E:\\Tv\\Hotaru no Yomeiri", &["[Erai-raws] Hotaru no Yomeiri - 01 [1080p].mkv"], Some(181444), "TV", "Firefly Wedding") },
            folder("E:\\Tv\\Claymore", &["[Judas] Claymore - 01 - Great Sword.mkv"], Some(1818), "TV", "Claymore"),
        ];
        assert_eq!(
            shapes(&folders),
            [
                vec!["Season 1", "Season 2"],
                vec!["Season 1 – The Substitute Soul Reaper", "Season 13 – Zanpakutō The Alternate Tale", "Bleach", "Movies"],
                vec!["Season 1", "Season 2", "Season 2 · Openings & endings", "OVA"],
                vec!["DRIFTERS", "OVA"],
                vec!["Berserk", "Berserk · Samples"],
                vec!["Season 1", "Season 1"],
                vec!["Claymore"],
            ]
        );
        // The two Firefly Wedding folders are one season.
        assert_eq!(group(&folders, &["E:\\Tv".to_string()])[5].seasons, 1);
    }

    #[test]
    fn unrelated_shows_in_one_folder_stay_apart() {
        let folders = [
            folder("D:\\Video\\Anime\\Frieren", &["Frieren - 01.mkv"], Some(154587), "TV", "Frieren"),
            folder("D:\\Video\\Anime\\Bleach", &["Bleach - 01.mkv"], Some(269), "TV", "Bleach"),
            folder("D:\\Video\\Anime\\The Eminence in Shadow", &["The Eminence in Shadow - 01.mkv"], Some(130298), "TV", "The Eminence in Shadow"),
            folder("D:\\Video\\Anime\\The Apothecary Diaries", &["The Apothecary Diaries - 01.mkv"], Some(161645), "TV", "The Apothecary Diaries"),
            folder("D:\\Video\\Anime\\Attack on Titan", &["Attack on Titan - 01.mkv"], Some(16498), "TV", "Attack on Titan"),
            folder("D:\\Video\\Anime\\Attack on Titan Final Season", &["Attack on Titan Final Season - 01.mkv"], Some(110277), "TV", "Attack on Titan Final Season"),
        ];
        let s = group(&folders, &["D:\\Video".to_string()]);
        let sizes: Vec<usize> = s.iter().map(|x| x.members.len()).collect();
        assert_eq!(sizes, [1, 1, 1, 1, 2]);
        assert_eq!(s[4].labels, ["Attack on Titan", "Final Season"]);
    }

    #[test]
    fn tmdb_titles_join_and_keep_apart() {
        let tmdb = |key: &str, file: &str, id: &str, title: &str| Folder {
            tmdb: Some(id.to_string()),
            films_tv: true,
            ..folder(key, &[file], None, if id.starts_with("movie") { "MOVIE" } else { "TV" }, title)
        };
        let folders = [
            // Two seasons' releases of one show, named apart: TMDB's one title.
            tmdb("F:\\TV\\Breaking.Bad.S01.1080p.BluRay", "Breaking.Bad.S01E01.mkv", "tv:1396", "Breaking Bad"),
            tmdb("F:\\TV\\BB.Complete.S02.720p", "BB.S02E01.mkv", "tv:1396", "Breaking Bad"),
            // Two shows of one name.
            tmdb("F:\\TV\\The Office (US)", "The.Office.US.S01E01.mkv", "tv:2316", "The Office"),
            tmdb("F:\\TV\\The Office (UK)", "The.Office.UK.S01E01.mkv", "tv:2996", "The Office"),
            // A film and its remake, side by side in a folder of their own.
            tmdb("F:\\Movies\\Disney\\The Lion King (1994)", "The.Lion.King.1994.mkv", "movie:8587", "The Lion King"),
            tmdb("F:\\Movies\\Disney\\The Lion King (2019)", "The.Lion.King.2019.mkv", "movie:420818", "The Lion King"),
            // Not matched yet: it joins the one its name says.
            Folder { films_tv: true, ..folder("F:\\TV\\Breaking Bad Season 3", &["Breaking Bad - 01.mkv"], None, "", "") },
        ];
        let s = group(&folders, &["F:\\TV".to_string(), "F:\\Movies".to_string()]);
        let sizes: Vec<usize> = s.iter().map(|x| x.members.len()).collect();
        assert_eq!(sizes, [3, 1, 1, 1, 1]);
        // Without TMDB's titles, the names would have joined them.
        let plain: Vec<Folder> = folders.iter().map(|f| Folder { tmdb: None, ..f.clone() }).collect();
        let sizes: Vec<usize> = group(&plain, &["F:\\TV".to_string(), "F:\\Movies".to_string()]).iter().map(|x| x.members.len()).collect();
        assert_eq!(sizes, [3, 2, 2]);
    }

    #[test]
    fn anime_and_films_tv_shows_keep_apart() {
        let films_tv = |f: Folder| Folder { films_tv: true, ..f };
        let folders = [
            // The anime on AniList, and a season of it not matched yet.
            folder("E:\\Tv\\One Piece", &["One Piece - 1100.mkv"], Some(21), "TV", "ONE PIECE"),
            folder("E:\\Tv\\One.Piece.S02", &["One.Piece.S02E01.mkv"], None, "", ""),
            // The live-action show of the same name in a Films and TV folder,
            // and its next season there, not matched yet.
            films_tv(Folder { tmdb: Some("tv:111110".into()), ..folder("F:\\TV\\One.Piece.2023.S01", &["One.Piece.2023.S01E01.mkv"], None, "TV", "One Piece") }),
            films_tv(folder("F:\\TV\\One.Piece.S02.1080p", &["One.Piece.S02E01.mkv"], None, "", "")),
        ];
        let s = group(&folders, &["E:\\Tv".to_string(), "F:\\TV".to_string()]);
        let members: Vec<Vec<usize>> = s.iter().map(|x| x.members.clone()).collect();
        assert_eq!(members, [vec![0, 1], vec![2, 3]]);
        // Both in anime folders: one show, as before.
        let anime: Vec<Folder> = folders.iter().map(|f| Folder { films_tv: false, tmdb: None, ..f.clone() }).collect();
        assert_eq!(group(&anime, &["E:\\Tv".to_string(), "F:\\TV".to_string()]).len(), 1);
    }

    #[test]
    fn one_shows_folders_share_a_card() {
        let films_tv = |f: Folder| Folder { films_tv: true, ..f };
        let tmdb = |id: &str, f: Folder| Folder { tmdb: Some(id.into()), films_tv: true, ..f };
        let g = "F:\\TV\\Code Geass";
        let b = "F:\\TV\\Bleach (2004)";
        let folders = [
            // Season 1 was matched on AniList by hand, the rest by TMDB.
            folder(&format!("{g}\\Season 01"), &["S01E01 - Stage 01.mkv"], Some(1575), "TV", "Code Geass: Lelouch of the Rebellion"),
            films_tv(folder(&format!("{g}\\Season 02"), &["S02E01 - Turn 01.mkv"], None, "", "")),
            folder(b, &["E001 - The Day I Became a Shinigami.mkv"], Some(269), "TV", "Bleach"),
            tmdb("tv:30984", folder(&format!("{b}\\special"), &["Bleach - Special 1 - Memories in the Rain.mkv"], None, "TV", "Bleach")),
            // Seasons of one show, whatever each was taken for.
            tmdb("tv:1", folder("F:\\TV\\Dark\\Season 1", &["01.mkv"], None, "TV", "Dark")),
            tmdb("tv:2", folder("F:\\TV\\Dark\\Season 2", &["01.mkv"], None, "TV", "Dark Matter")),
            // Two shows that start alike, and two of one name.
            tmdb("tv:3", folder("F:\\TV\\Zombies\\The Walking Dead S01", &["01.mkv"], None, "TV", "The Walking Dead")),
            tmdb("tv:4", folder("F:\\TV\\Zombies\\The Walking Dead Daryl Dixon S01", &["01.mkv"], None, "TV", "The Walking Dead: Daryl Dixon")),
            tmdb("tv:5", folder("F:\\TV\\Kenshin\\Kenshin (1996) S01", &["01.mkv"], None, "TV", "Rurouni Kenshin")),
            tmdb("tv:6", folder("F:\\TV\\Kenshin\\Kenshin (2023) S01", &["01.mkv"], None, "TV", "Rurouni Kenshin")),
            // Extras that were taken for the same strange thing.
            folder("F:\\TV\\Tokyo Ghoul", &["Tokyo Ghoul - 01.mkv"], Some(20605), "TV", "Tokyo Ghoul"),
            folder("F:\\TV\\Tokyo Ghoul\\Extra", &["NCED.mkv"], Some(3525), "OVA", "EXTRA"),
            folder("F:\\TV\\Lain", &["Lain - 01.mkv"], Some(339), "TV", "Serial Experiments Lain"),
            folder("F:\\TV\\Lain\\Extra", &["NCOP.mkv"], Some(3525), "OVA", "EXTRA"),
        ];
        let members: Vec<Vec<usize>> = group(&folders, &["F:\\TV".to_string()]).iter().map(|x| x.members.clone()).collect();
        assert_eq!(members, [vec![0, 1], vec![2, 3], vec![4, 5], vec![6], vec![7], vec![8], vec![9], vec![10, 11], vec![12, 13]]);
    }

    #[test]
    fn a_numbered_batch_is_one_show() {
        let t = "F:\\TV\\(CBB) Tokyo Ghoul - The Complete Series (BD 1080p)(Dual-Audio)";
        let folders = [
            folder(&format!("{t}\\01. Tokyo Ghoul"), &["Tokyo Ghoul - 01.mkv"], Some(20605), "TV", "Tokyo Ghoul"),
            folder(&format!("{t}\\01. Tokyo Ghoul\\Extra"), &["NCED.mkv"], None, "", ""),
            folder(&format!("{t}\\02. Tokyo Ghoul √A"), &["Tokyo Ghoul √A - 01.mkv"], Some(20850), "TV", "Tokyo Ghoul √A"),
            folder(&format!("{t}\\03. Tokyo Ghoul ~ re (Part 1)"), &["Tokyo Ghoul re - 01.mkv"], Some(100240), "TV", "Tokyo Ghoul:re"),
            // Numbered, but of other shows.
            folder("F:\\TV\\Studio Ghibli\\01. Nausicaa", &["Nausicaa.mkv"], Some(572), "MOVIE", "Nausicaä"),
            folder("F:\\TV\\Studio Ghibli\\02. Laputa", &["Laputa.mkv"], Some(513), "MOVIE", "Laputa"),
            folder("F:\\TV\\Dark\\01. Season 1", &["01.mkv"], None, "", ""),
            folder("F:\\TV\\Dark\\02. Season 2", &["01.mkv"], None, "", ""),
        ];
        let s = group(&folders, &["F:\\TV".to_string()]);
        assert_eq!(s.iter().map(|x| x.members.clone()).collect::<Vec<_>>(), [vec![0, 1, 2, 3], vec![4], vec![5], vec![6, 7]]);
        assert_eq!((s[0].labels.clone(), s[0].name.as_str(), s[0].seasons), (["Tokyo Ghoul", "Tokyo Ghoul · Extras", "√A", "re"].map(String::from).to_vec(), "Tokyo Ghoul", 3));
        assert_eq!(s[3].labels, ["Season 1", "Season 2"]);
        // No numbering: the show's name starts with it.
        assert_eq!(["86 - Eighty Six", "07-Ghost", "2.43 - Seiin", "91 Days", "3. Season"].map(unnumbered), ["86 - Eighty Six", "07-Ghost", "2.43 - Seiin", "91 Days", "3. Season"]);
    }

    #[test]
    fn seasons_go_by_what_was_picked_for_their_show() {
        let roots = ["E:\\Tv".to_string(), "F:\\TV".to_string()];
        let of = |rows: &[(&str, Option<char>)]| -> String {
            let keys: Vec<String> = rows.iter().map(|r| r.0.to_string()).collect();
            let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
            inherited(&keys, &roots, &rows.iter().map(|r| r.1).collect::<Vec<_>>()).into_iter().map(|x| x.unwrap_or('-')).collect()
        };
        // The other seasons, and what lies in them.
        assert_eq!(of(&[("F:\\TV\\Code Geass\\Season 01", Some('a')), ("F:\\TV\\Code Geass\\Season 02", None), ("F:\\TV\\Code Geass\\Season 02\\Extra", None), ("F:\\TV\\Dark", None)]), "aaa-");
        assert_eq!(of(&[("F:\\TV\\Bleach (2004)", Some('a')), ("F:\\TV\\Bleach (2004)\\special", None)]), "aa");
        // Releases of one name, in the same library folder only.
        assert_eq!(of(&[("F:\\TV\\Call.of.the.Night.S01.1080p", Some('a')), ("F:\\TV\\Call.of.the.Night.S03.1080p", None), ("E:\\Tv\\Call of the Night", None)]), "aa-");
        // Another year is another show; the folder it's in goes first.
        assert_eq!(of(&[("F:\\TV\\Rurouni Kenshin (2023)", Some('a')), ("F:\\TV\\Rurouni Kenshin (1996)", None)]), "a-");
        assert_eq!(of(&[("F:\\TV\\One Piece\\Season 1", Some('a')), ("F:\\TV\\One Piece\\Season 2", Some('t')), ("F:\\TV\\One Piece\\Season 2\\Extra", None), ("F:\\TV\\One Piece\\Season 3", None)]), "att-");
    }

    /// The cards a real library gives. VRV_DATA_DIR: a copy of its data; the
    /// video folders are only read.
    #[test]
    #[ignore]
    fn cards_of_a_library() {
        use crate::meta::{MetaStore, Source};
        let store = crate::library::Store::load();
        let meta = MetaStore::load(&crate::library::data_dir());
        let view = store.view();
        let keys: Vec<&str> = view.shows.iter().map(|s| s.key.as_str()).collect();
        let manual = |k: &str| meta.shows.get(k).filter(|m| m.manual);
        let picked: Vec<Option<Source>> = keys.iter().map(|k| manual(k).filter(|m| m.is_matched()).map(|m| m.source)).collect();
        let films = |k: &str| crate::library::root_of(&store.folders, k).is_some_and(|r| store.library.is_films_tv(r));
        let from = inherited(&keys, &view.folders, &picked);
        let folders: Vec<Folder> = view
            .shows
            .iter()
            .zip(&from)
            .map(|(s, from)| {
                let m = meta.shows.get(&s.key).filter(|m| m.is_matched());
                Folder {
                    key: s.key.clone(),
                    files: s.episodes.iter().map(|e| e.file.clone()).collect(),
                    anilist: m.and_then(|m| m.id),
                    format: m.map(|m| m.format.clone()).unwrap_or_default(),
                    title: m.map(|m| m.title.clone()).unwrap_or_default(),
                    romaji: m.map(|m| m.romaji.clone()).unwrap_or_default(),
                    tmdb: m.and_then(|m| m.tmdb.as_ref()).map(|r| r.tmdb_id().key()),
                    films_tv: manual(&s.key).map(|m| m.source).or(*from).map_or(films(&s.key), |s| s == Source::Tmdb),
                }
            })
            .collect();
        let all = group(&folders, &view.folders);
        println!("{} folders, {} cards", folders.len(), all.len());
        for g in all {
            println!("* {} ({} seasons)", g.name, g.seasons);
            for (&i, l) in g.members.iter().zip(&g.labels) {
                let f = &folders[i];
                println!("    {l:<34} {:<9} {:>4} files  {}{}", f.tmdb.clone().unwrap_or(f.anilist.map_or("-".into(), |i| format!("al {i}"))), f.files.len(), f.key, if picked[i].is_none() && from[i].is_some() { "   <- its show's pick" } else { "" });
            }
        }
    }
}
