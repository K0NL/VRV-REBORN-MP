//! Which AniList entry a folder is. Its name and its files' names say the
//! show, and often a season, a part or a year. A few searches go out in one
//! request, and of the entries they give the one that fits best is taken,
//! not the first: "Hunter x Hunter (2011)" is searched as "Hunter x Hunter",
//! and AniList lists 1999's before 2011's.

use std::collections::HashMap;
use std::path::Path;

use serde_json::{Value, json};

use crate::library::{self, clean_title, release_show_name, season_of};
use crate::series::{self, Kind};
use crate::tmdb_meta::{norm, same, tag_word};

/// Counted up when names are read better: what was found by itself before
/// is looked up once more.
pub const READS: u32 = 1;

/// What a folder says it holds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wanted {
    /// The names it goes by, best first: its files', its own.
    pub names: Vec<String>,
    pub season: Option<u32>,
    pub part: Option<u32>,
    pub year: Option<i64>,
    /// How many numbered episodes it holds.
    pub episodes: usize,
    /// The highest number among them.
    pub highest: u32,
    /// "OVA", "Movies": what the folder calls itself.
    pub kind: Option<Kind>,
}

/// Folder names that say nothing about what's in them.
const GENERIC: &[&str] = &[
    "anime", "animes", "videos", "video", "downloads", "download", "tv", "shows", "tv shows", "series", "movies", "films", "media", "new folder", "library", "vrv downloads", "torrents", "complete",
];

/// What a name (a folder's, a file's) says.
#[derive(Clone, Debug, Default, PartialEq)]
struct Said {
    name: String,
    season: Option<u32>,
    part: Option<u32>,
    year: Option<i64>,
    kind: Option<Kind>,
}

struct Word {
    from: usize,
    text: String,
    /// In brackets: a group, a year, release words.
    aside: bool,
}

fn words(s: &str) -> Vec<Word> {
    let mut out: Vec<Word> = Vec::new();
    let (mut depth, mut start) = (0i32, None);
    for (i, c) in s.char_indices().chain(std::iter::once((s.len(), ' '))) {
        // An apostrophe belongs to its word: "Returner's".
        let inside = c.is_alphanumeric() || (matches!(c, '\'' | '’') && start.is_some() && s[i + c.len_utf8()..].starts_with(char::is_alphanumeric));
        match (inside, start) {
            (true, None) => start = Some(i),
            (false, Some(from)) => {
                out.push(Word { from, text: s[from..i].to_lowercase(), aside: depth > 0 });
                start = None;
            }
            _ => {}
        }
        match c {
            '[' | '(' | '{' => depth += 1,
            ']' | ')' | '}' => depth = (depth - 1).max(0),
            _ => {}
        }
    }
    out
}

fn small(s: &str) -> Option<u32> {
    (!s.is_empty() && s.len() <= 2 && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse().ok()).flatten().filter(|n| *n > 0)
}

fn year_of(w: &str) -> Option<i64> {
    let y: i64 = (w.len() == 4 && w.bytes().all(|b| b.is_ascii_digit())).then(|| w.parse().ok())??;
    (1950..=crate::tmdb::today().get(..4)?.parse::<i64>().ok()? + 2).contains(&y).then_some(y)
}

fn roman(w: &str) -> Option<u32> {
    ["i", "ii", "iii", "iv", "v", "vi"].iter().position(|r| *r == w).map(|i| i as u32 + 1)
}

/// "First".. "sixth", as in "Second Season".
fn ordinal(w: &str) -> Option<u32> {
    ["first", "second", "third", "fourth", "fifth", "sixth"].iter().position(|o| *o == w).map(|i| i as u32 + 1).or_else(|| ["st", "nd", "rd", "th"].iter().find_map(|x| w.strip_suffix(x)).and_then(small))
}

/// A season said at `i`, and the words it takes: "season 2", "2nd season",
/// "second season", "s02".
fn season_at(ws: &[&str], i: usize) -> Option<(u32, usize)> {
    let next = ws.get(i + 1).copied().unwrap_or("");
    match ws[i] {
        "season" | "seasons" => small(next).or_else(|| roman(next).filter(|n| *n > 1)).map(|n| (n, 2)),
        w if next == "season" => ordinal(w).map(|n| (n, 2)),
        w => w.strip_prefix('s').and_then(small).map(|n| (n, 1)),
    }
}

/// "Part 2", "Cour 2", "Part II", "2nd Cour".
fn part_at(ws: &[&str], i: usize) -> Option<(u32, usize)> {
    let next = ws.get(i + 1).copied().unwrap_or("");
    match ws[i] {
        "part" | "cour" | "pt" => small(next).or_else(|| roman(next)).map(|n| (n, 2)),
        w if matches!(next, "part" | "cour") => ordinal(w).map(|n| (n, 2)),
        _ => None,
    }
}

/// "s01e05": its season.
fn marked(w: &str) -> Option<u32> {
    let (s, e) = w.strip_prefix('s')?.split_once('e')?;
    let digits = |x: &str| !x.is_empty() && x.len() <= 4 && x.bytes().all(|b| b.is_ascii_digit());
    (digits(s) && digits(e)).then(|| s.parse().ok()).flatten()
}

fn read(raw: &str) -> Said {
    let ws = words(raw);
    let texts: Vec<&str> = ws.iter().map(|w| w.text.as_str()).collect();
    // A name all in brackets, "[Group][Title][09][1080p]": the second pair.
    let Some(first) = ws.iter().position(|w| !w.aside) else {
        let title = raw.split(['[', ']']).map(str::trim).filter(|x| !x.is_empty()).nth(1).unwrap_or("");
        return Said { name: title.to_string(), ..Default::default() };
    };
    let mut said = Said::default();
    let mut seasons: Vec<u32> = Vec::new();
    // Where the name ends.
    let mut cut: Option<usize> = None;
    let mut i = first;
    while i < ws.len() {
        let w = &ws[i];
        let named = i > first;
        if named && let Some((n, len)) = season_at(&texts, i) {
            seasons.push(n);
            cut.get_or_insert(w.from);
            i += len;
            continue;
        }
        if named && let Some((n, len)) = part_at(&texts, i) {
            said.part.get_or_insert(n);
            cut.get_or_insert(w.from);
            i += len;
            continue;
        }
        if w.aside {
            if let Some(y) = year_of(&w.text) {
                said.year.get_or_insert(y);
                cut.get_or_insert(w.from);
            }
        } else if named {
            if let Some(s) = marked(&w.text) {
                seasons.push(s);
                cut.get_or_insert(w.from);
            } else {
                let rest = ws.get(i + 1);
                let last = rest.is_none_or(|x| x.aside || release(&x.text) || season_at(&texts, i + 1).is_some() || marked(&x.text).is_some());
                if let Some(y) = year_of(&w.text).filter(|_| last && cut.is_none()) {
                    said.year.get_or_insert(y);
                    cut = Some(w.from);
                } else if release(&w.text) {
                    cut.get_or_insert(w.from);
                } else if let Some(k) = series::kind_word(&w.text).filter(|_| last && series::ends_name(&w.text)) {
                    // "Brotherhood + OVA" holds the show too.
                    if ws[i - 1].text != "and" && !raw[ws[i - 1].from..w.from].contains(['+', '&']) {
                        said.kind.get_or_insert(k);
                    }
                    cut.get_or_insert(w.from);
                }
            }
        }
        i += 1;
    }
    seasons.dedup();
    // "S01+S02+OVA" is all of them.
    said.season = (seasons.len() == 1).then(|| seasons[0]);
    let end = cut.unwrap_or(raw.len());
    said.name = series::trim_name(&clean_title(&raw[ws[first].from..end]));
    said
}

fn release(w: &str) -> bool {
    tag_word(w) || series::junk_word(w)
}

/// What the folder `key` and its videos (with the number of each) say.
/// `roots` are the library's own folders: their names aren't shows'.
pub fn wanted(key: &str, files: &[(&str, Option<u32>)], roots: &[String]) -> Wanted {
    let name_of = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let is_root = |p: &Path| roots.iter().any(|r| library::same_path(r, &p.to_string_lossy()));
    let plain = |n: &str| GENERIC.contains(&clean_title(n).to_lowercase().as_str());
    let path = Path::new(key);
    let own = name_of(path);
    let mut w = Wanted::default();

    // The folder's name; a season's or a kind's folder by the one above it.
    let mut said = Said::default();
    let mut up = path;
    if !is_root(path) {
        w.kind = series::kind_named(&own);
        if series::is_generic(&own) {
            w.season = series::season_named(&own);
        }
        while series::is_generic(&name_of(up)) {
            match up.parent() {
                Some(p) if !is_root(p) => up = p,
                _ => break,
            }
        }
        let name = name_of(up);
        if !is_root(up) && !series::is_generic(&name) && !plain(&name) {
            said = read(series::unnumbered(&name));
        }
        // The batch above a season's folder: its own seasons aren't this one's.
        if up == path || w.season.is_none() {
            w.season = w.season.or(said.season);
        }
    }
    w.part = said.part;
    w.year = said.year;
    w.kind = w.kind.or(said.kind);

    // What most of the files are called; of "Title - Show - S01E05" only what
    // follows the title, which can say anything ("The Movie, Part 2").
    let stems: Vec<String> = files.iter().map(|(f, _)| Path::new(f).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()).collect();
    let shared = library::shared_show(stems.iter().map(String::as_str));
    let named: Vec<Said> = stems
        .iter()
        .map(|s| library::untitled(s, shared.as_deref()))
        .filter(|s| !crate::meta::leads_with_episode(&clean_title(s)))
        .map(|s| {
            // Everything up to the episode, then what that says.
            let show = read(s);
            let short = read(&release_show_name(&format!("{s}.mkv")));
            Said { name: if short.name.chars().count() < show.name.chars().count() { short.name } else { show.name }, season: show.season, part: show.part, year: show.year, kind: show.kind }
        })
        .collect();
    let most = |f: &dyn Fn(&Said) -> Option<String>| -> Option<String> {
        let mut n: HashMap<String, usize> = HashMap::new();
        for x in named.iter().filter_map(f) {
            *n.entry(x).or_default() += 1;
        }
        n.into_iter().max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(&a.0))).filter(|(_, c)| *c * 2 >= named.len()).map(|(x, _)| x)
    };
    let file_name = most(&|s| Some(norm(&s.name)).filter(|n| n.chars().filter(|c| c.is_alphabetic()).count() >= 2)).and_then(|n| named.iter().find(|s| norm(&s.name) == n)).cloned();
    if w.season.is_none() {
        let mut n: HashMap<u32, usize> = HashMap::new();
        for s in files.iter().filter_map(|(f, _)| season_of(f)) {
            *n.entry(s).or_default() += 1;
        }
        w.season = n.into_iter().max_by_key(|x| (x.1, x.0)).filter(|x| x.0 > 0 && x.1 * 2 >= files.len()).map(|x| x.0).or(file_name.as_ref().and_then(|s| s.season));
    }
    if let Some(f) = &file_name {
        w.part = w.part.or(f.part);
        w.year = w.year.or(f.year);
        w.kind = w.kind.or(f.kind);
        w.names.push(f.name.clone());
    }
    if !said.name.is_empty() && !w.names.iter().any(|n| same(&norm(n), &norm(&said.name))) {
        w.names.push(said.name);
    }
    let mut numbers: Vec<u32> = files.iter().filter_map(|(_, n)| *n).collect();
    numbers.sort_unstable();
    numbers.dedup();
    w.episodes = numbers.len();
    w.highest = numbers.last().copied().unwrap_or(0);
    w
}

impl Wanted {
    /// Openings, samples, trailers: nothing AniList has an entry for.
    pub fn extra(&self) -> bool {
        self.kind.is_some_and(Kind::extra)
    }

    /// What came out beside the show's seasons.
    fn beside(&self) -> bool {
        matches!(self.kind, Some(Kind::Ova | Kind::Specials | Kind::Movies))
    }

    /// Several films in one folder aren't one entry.
    pub fn nothing(&self) -> bool {
        self.names.is_empty() || self.extra() || (self.kind == Some(Kind::Movies) && self.episodes > 1)
    }

    /// The name as it's searched for, and shown in Fix match.
    pub fn query(&self) -> String {
        let name = self.names.first().map_or("", String::as_str);
        match (self.season, self.part) {
            (Some(s), Some(p)) if s > 1 && p > 1 => format!("{name} Season {s} Part {p}"),
            (Some(s), _) if s > 1 => format!("{name} Season {s}"),
            (_, Some(p)) if p > 1 => format!("{name} Part {p}"),
            _ => name.to_string(),
        }
    }

    /// What to call the folder as long as nothing was found for it, by the
    /// name it was given: "Call of the Night Season 2".
    pub fn title(&self) -> Option<String> {
        let own = Wanted { names: vec![self.names.last()?.clone()], ..self.clone() };
        let name = own.query();
        let says = words(&name).last().is_some_and(|w| series::kind_word(&w.text).is_some());
        Some(match self.kind {
            Some(k) if !says => format!("{name} · {}", k.label()),
            _ => name,
        })
    }

    /// What to search for, most telling first.
    fn searches(&self) -> Vec<String> {
        let mut out = vec![self.query()];
        match self.kind {
            Some(Kind::Ova) => out.push(format!("{} OVA", self.query())),
            Some(Kind::Movies) => out.push(format!("{} Movie", self.query())),
            _ => {}
        }
        for n in &self.names {
            out.push(n.clone());
        }
        // A word AniList spells another way ("Arent", "Psi-nan") finds
        // nothing; the first few words do, or the last.
        for n in &self.names {
            let ws: Vec<&str> = n.split_whitespace().filter(|w| w.chars().any(char::is_alphanumeric)).collect();
            if ws.len() >= 4 {
                let few = ws.len().div_ceil(2).clamp(2, 4);
                out.push(ws[..few].join(" "));
                out.push(ws[ws.len() - few..].join(" "));
            }
        }
        let mut seen = Vec::new();
        out.retain(|q| {
            let k = q.to_lowercase();
            !q.trim().is_empty() && !seen.contains(&k) && {
                seen.push(k);
                true
            }
        });
        out.truncate(6);
        out
    }
}

/// How many entries each search gives.
const EACH: usize = 8;
/// What the fit is judged by, on top of what the entry's page needs.
const JUDGED: &str = "synonyms popularity startDate{year} relations{edges{relationType(version:2) node{id type format seasonYear episodes title{romaji english}}}}";

/// One request with all the searches of a folder.
fn request(w: &Wanted, fields: &str) -> (String, Value) {
    let asked = w.searches();
    let head: Vec<String> = (0..asked.len()).map(|i| format!("$q{i}:String")).collect();
    let body: Vec<String> = (0..asked.len()).map(|i| format!("p{i}:Page(perPage:{EACH}){{media(search:$q{i},type:ANIME,sort:SEARCH_MATCH){{...f}}}}")).collect();
    let vars = asked.iter().enumerate().map(|(i, q)| (format!("q{i}"), json!(q))).collect::<serde_json::Map<_, _>>();
    (format!("query({}){{{}}}fragment f on Media{{{fields} {JUDGED}}}", head.join(","), body.join(" ")), Value::Object(vars))
}

/// The entries of a request's answer, each once, with its place in the
/// search that gave it first.
fn entries(v: &Value) -> Vec<(usize, Value)> {
    let mut out: Vec<(usize, Value)> = Vec::new();
    for i in 0.. {
        let Some(list) = v.pointer(&format!("/data/p{i}/media")).and_then(Value::as_array) else { break };
        for (at, m) in list.iter().enumerate() {
            match out.iter_mut().find(|(_, x)| x.get("id") == m.get("id")) {
                Some(x) => x.0 = x.0.min(at),
                None => out.push((at, m.clone())),
            }
        }
    }
    out
}

fn text<'a>(m: &'a Value, p: &str) -> &'a str {
    m.pointer(p).and_then(Value::as_str).unwrap_or("")
}

fn titles(m: &Value) -> Vec<&str> {
    let more = m.get("synonyms").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str);
    [text(m, "/title/english"), text(m, "/title/romaji"), text(m, "/title/native")].into_iter().chain(more).filter(|t| !t.is_empty()).collect()
}

/// The words before a season or a part, and which these are.
fn split(title: &str) -> (Vec<String>, Option<u32>, Option<u32>) {
    let whole = norm(title);
    let ws: Vec<&str> = whole.split(' ').filter(|w| !w.is_empty()).collect();
    let (mut season, mut part, mut end) = (None, None, ws.len());
    let mut i = 1;
    while i < ws.len() {
        if let Some((n, len)) = season_at(&ws, i) {
            season.get_or_insert(n);
            end = end.min(i);
            i += len;
        } else if let Some((n, len)) = part_at(&ws, i) {
            part.get_or_insert(n);
            end = end.min(i);
            i += len;
        } else {
            i += 1;
        }
    }
    (ws[..end].iter().map(|w| w.to_string()).collect(), season, part)
}

/// How alike an entry is to what's wanted.
#[derive(Clone, Debug, Default, PartialEq)]
struct Like {
    /// 0 to 100: the names, seasons aside.
    name: i32,
    /// The season and part each of its titles gives, 1 where it says none.
    /// Only those that are our name with something after it, when there are
    /// any: "Code Geass: Hangyaku no Lelouch 2nd Season" isn't the first
    /// season, whereas "Saiki Kusuo no Psi-nan 2" is what a folder of that
    /// name holds, whatever its English title counts.
    says: Vec<(u32, u32)>,
}

fn like(w: &Wanted, m: &Value) -> Like {
    let ours: Vec<Vec<String>> = w.names.iter().map(|n| split(n).0).collect();
    let mut all = Vec::new();
    for t in titles(m) {
        let (theirs, mut season, part) = split(t);
        let mut name = 0;
        for o in &ours {
            let (a, b) = (o.join(" "), theirs.join(" "));
            let n = if same(&a, &b) {
                100
            } else if let Some(n) = theirs.strip_prefix(o.as_slice()).filter(|r| r.len() == 1).and_then(|r| small(&r[0]).or_else(|| roman(&r[0]))).filter(|n| *n > 1 && season.is_none()) {
                // "Saiki K. 2", "Overlord IV".
                season = Some(n);
                95
            } else if w.beside() && theirs.strip_prefix(o.as_slice()).is_some_and(|r| r.iter().any(|x| series::kind_word(x).is_some())) {
                // "Drifters (OVA)", "Brotherhood OVA Collection": what a
                // folder "OVA" of that show holds.
                95
            } else if theirs.starts_with(o) {
                75 - 3 * (theirs.len() - o.len()).min(8) as i32
            } else if o.starts_with(&theirs) && !theirs.is_empty() {
                70 - 10 * (o.len() - theirs.len()).min(7) as i32
            } else {
                let both = o.iter().filter(|x| theirs.contains(x)).count();
                (70 * both / o.len().max(theirs.len()).max(1)) as i32
            };
            name = name.max(n);
        }
        all.push((name, (season.unwrap_or(1), part.unwrap_or(1))));
    }
    let name = all.iter().map(|x| x.0).max().unwrap_or(0);
    Like { name, says: all.into_iter().filter(|x| name < 90 || x.0 >= 90).map(|x| x.1).collect() }
}

const SERIES: [&str; 3] = ["TV", "TV_SHORT", "ONA"];

fn count(m: &Value) -> Option<i64> {
    m.get("episodes").and_then(Value::as_i64)
}

/// Whether the entry is the season and part that's wanted.
fn right(w: &Wanted, l: &Like) -> bool {
    match (w.season.unwrap_or(1), w.part.unwrap_or(1)) {
        // An OVA is as often called a second season as none.
        (1, 1) => w.beside() || l.says.iter().all(|x| *x == (1, 1)),
        // "Part 2" is a second season for AniList now and then.
        (1, p) => l.says.contains(&(1, p)) || l.says.contains(&(p, 1)),
        // ... and the other way round.
        (s, 1) => l.says.contains(&(s, 1)) || l.says.contains(&(1, s)),
        both => l.says.contains(&both),
    }
}

fn fit(w: &Wanted, at: usize, m: &Value) -> i32 {
    let l = like(w, m);
    let mut n = l.name;
    n += if right(w, &l) {
        // "Season 2" itself before a "Part 2".
        if l.says.contains(&(w.season.unwrap_or(1), w.part.unwrap_or(1))) { 25 } else { 15 }
    } else if w.season.is_some_and(|s| s > 1 && l.says.iter().any(|x| x.0 == s)) {
        10
    } else {
        -45
    };
    // The year is the show's first one: a later season has another.
    if let (Some(y), true) = (w.year, w.season.unwrap_or(1) == 1 && w.part.unwrap_or(1) == 1) {
        let theirs = m.get("seasonYear").and_then(Value::as_i64).or_else(|| m.pointer("/startDate/year").and_then(Value::as_i64));
        n += match theirs.map(|t| (t - y).abs()) {
            Some(0) => 30,
            Some(1) => 5,
            Some(_) => -40,
            None => 0,
        };
    }
    let format = text(m, "/format");
    n += match w.kind {
        Some(Kind::Movies) => if format == "MOVIE" { 20 } else { -20 },
        Some(Kind::Ova | Kind::Specials) => if matches!(format, "OVA" | "SPECIAL" | "ONA") { 20 } else { -15 },
        _ if w.episodes >= 2 => if SERIES.contains(&format) { 10 } else { -20 },
        _ => 0,
    };
    if format == "MUSIC" {
        n -= 60;
    }
    // It can't hold more episodes than there are.
    if count(m).is_some_and(|c| w.episodes as i64 > c + 1) {
        n -= 30;
    }
    let known = m.get("popularity").and_then(Value::as_f64).unwrap_or(0.0);
    n + ((known + 1.0).log10() * 5.0) as i32 - at as i32
}

/// What to do with a search's answer.
#[derive(Debug, PartialEq)]
enum Found {
    /// This entry.
    Entry(Value),
    /// The season `after` this many more than the entry `id`, which has to
    /// be read; `first` is the show's first season.
    Later { id: i64, after: u32, first: Value },
    Nothing,
}

/// Entries whose names have less in common than this aren't it.
const ENOUGH: i32 = 50;

fn pick(w: &Wanted, found: &[(usize, Value)]) -> Found {
    let best = |want: &Wanted| {
        found
            .iter()
            .filter(|(_, m)| like(want, m).name >= ENOUGH)
            .map(|(at, m)| (fit(want, *at, m), m))
            .max_by(|a, b| a.0.cmp(&b.0))
            .map(|(_, m)| m)
    };
    let Some(m) = best(w) else { return Found::Nothing };
    let l = like(w, m);
    let number = w.season.or(w.part).unwrap_or(1);
    if number < 2 || (l.name >= 90 && (right(w, &l) || l.says.iter().any(|x| Some(x.0) == w.season))) {
        return Found::Entry(m.clone());
    }
    // No entry names that season. The show's first one either holds it (a
    // long show is one entry: Bleach's 366 episodes), or leads to it.
    let first = Wanted { season: None, part: None, ..w.clone() };
    let Some(m) = best(&first) else { return Found::Nothing };
    if !SERIES.contains(&text(m, "/format")) || count(m).is_none_or(|c| c >= 13 * number as i64) {
        return Found::Entry(m.clone());
    }
    match sequel(m) {
        Some(id) => Found::Later { id, after: number - 2, first: m.clone() },
        None => Found::Entry(m.clone()),
    }
}

/// The entry of a folder; `ask` sends one request and gives its answer.
pub fn look(w: &Wanted, fields: &str, mut ask: impl FnMut(&str, Value) -> Result<Value, String>) -> Result<Option<Value>, String> {
    if w.nothing() {
        return Ok(None);
    }
    let (q, vars) = request(w, fields);
    let (mut id, mut after, first) = match pick(w, &entries(&ask(&q, vars)?)) {
        Found::Entry(m) => return Ok(Some(m)),
        Found::Nothing => return Ok(None),
        Found::Later { id, after, first } => (id, after, first),
    };
    for _ in 0..8 {
        let (q, vars) = step(id, fields);
        let Some(m) = ask(&q, vars)?.pointer("/data/Media").filter(|m| !m.is_null()).cloned() else { break };
        // A film between two seasons isn't one; neither is its retelling in
        // a few episodes (Demon Slayer's Mugen Train), or a season's second
        // part.
        let own = SERIES.contains(&text(&m, "/format")) && count(&m).is_none_or(|c| c >= 8) && titles(&m).iter().all(|t| split(t).2.is_none_or(|p| p == 1));
        if own && after == 0 {
            return Ok(Some(m));
        }
        let Some(next) = sequel(&m) else { break };
        (id, after) = (next, if own { after - 1 } else { after });
    }
    Ok(Some(first))
}

/// What comes after an entry: another series, else a film that leads on.
fn sequel(m: &Value) -> Option<i64> {
    let after: Vec<&Value> = m.pointer("/relations/edges").and_then(Value::as_array)?.iter().filter(|e| text(e, "/relationType") == "SEQUEL" && text(e, "/node/type") == "ANIME").collect();
    let node = |only: &dyn Fn(&str) -> bool| after.iter().find(|e| only(text(e, "/node/format"))).and_then(|e| e.pointer("/node/id")).and_then(Value::as_i64);
    node(&|f| SERIES.contains(&f)).or_else(|| node(&|f| f == "MOVIE"))
}

/// A sequel's request.
fn step(id: i64, fields: &str) -> (String, Value) {
    (format!("query($id:Int){{Media(id:$id,type:ANIME){{{fields} {JUDGED}}}}}"), json!({ "id": id }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(key: &str, files: &[&str]) -> Wanted {
        let numbered: Vec<(&str, Option<u32>)> = files.iter().map(|f| (*f, library::episode_number(Path::new(f).file_stem().unwrap().to_str().unwrap()))).collect();
        wanted(key, &numbered, &["E:\\Tv".into(), "D:\\anime".into()])
    }

    #[cfg(windows)]
    #[test]
    fn folders_say_what_they_hold() {
        // (folder, a few of its files) -> (search, year)
        let q = |key: &str, files: &[&str]| {
            let w = folder(key, files);
            (w.query(), w.year)
        };
        assert_eq!(q("E:\\Tv\\Call.of.the.Night.S02.1080p.BluRay.Dual-Audio.Opus.2.0.x265-YURASUKA", &["a\\Call.of.the.Night.S02E01.1080p.BluRay.x265-YURASUKA.mkv", "a\\Call.of.the.Night.S02E02.1080p.BluRay.x265-YURASUKA.mkv"]), ("Call of the Night Season 2".into(), None));
        assert_eq!(q("E:\\Tv\\[Judas] Hunter x Hunter (2011) - Episodes 001-148", &["a\\[Judas] Hunter x Hunter - 001.mkv", "a\\[Judas] Hunter x Hunter - 002.mkv"]), ("Hunter x Hunter".into(), Some(2011)));
        assert_eq!(q("E:\\Tv\\[Judas] Rurouni Kenshin (2023) (Season 01) [1080p][HEVC x265 10bit][Dual-Audio]", &[]), ("Rurouni Kenshin".into(), Some(2023)));
        // Files called "Title - Show - S01E05": the titles say nothing about
        // the show, whatever is in them.
        assert_eq!(q("D:\\anime", &["a\\The Movie, Part 2 - Even the Student Council Has Its Holes! - S01E01.mkv", "a\\S2E9 (2019) - Even the Student Council Has Its Holes! - S01E02.mkv"]), ("Even the Student Council Has Its Holes!".into(), None));
        assert_eq!(q("E:\\Tv\\Bleach (2004)", &["a\\The Day I Became a Shinigami - Bleach - S01E01.mkv", "a\\Season 2, OVA - Bleach - S01E02.mkv", "a\\Bleach - S01E03.mkv"]), ("Bleach".into(), Some(2004)));
        assert_eq!(q("E:\\Tv\\Shangri-La Frontier (2023)\\Season 02", &["a\\Half-Naked Birdman - Shangri-La Frontier - S02E26.mkv", "a\\Another - Shangri-La Frontier - S02E27.mkv"]), ("Shangri-La Frontier Season 2".into(), Some(2023)));
        // The season's folder by the one above it, whose year is the show's.
        assert_eq!(q("E:\\Tv\\Shangri-La Frontier (2023)\\Season 02", &["a\\S02E26 - Half-Naked Birdman.mkv", "a\\S02E27 - Another.mkv"]), ("Shangri-La Frontier Season 2".into(), Some(2023)));
        assert_eq!(q("E:\\Tv\\[Anime Time] Bleach Complete Series & Movies\\Season 13 - Zanpakutō The Alternate Tale", &[]), ("Bleach Season 13".into(), None));
        assert_eq!(q("E:\\Tv\\The Apothecary Diaries\\The Apothecary Diaries S02 1080p Dual Audio WEBRip DD+ x265-EMBER", &[]), ("The Apothecary Diaries Season 2".into(), None));
        assert_eq!(q("E:\\Tv\\[Anime Time] Kaguya Sama - Love Is War Season 03", &["a\\[Anime Time] Kaguya Sama - Love Is War Season 03 - 01.mkv", "a\\[Anime Time] Kaguya Sama - Love Is War Season 03 - 02.mkv"]), ("Kaguya Sama - Love Is War Season 3".into(), None));
        // Parts, and a number that sorts the folders.
        assert_eq!(q("E:\\Tv\\(CBB) Tokyo Ghoul - The Complete Series (BD 1080p)\\04. Tokyo Ghoul ~ re (Part 2)", &[]), ("Tokyo Ghoul ~ re Part 2".into(), None));
        assert_eq!(q("E:\\Tv\\NieR Automata Ver1.1a\\NieR Automata Ver1.1a Part 2", &["a\\NieR Automata Ver1.1a Part 2 - 01.mkv", "a\\NieR Automata Ver1.1a Part 2 - 02.mkv"]), ("NieR Automata Ver1 1a Part 2".into(), None));
        // Every season in one folder is no season.
        assert_eq!(folder("E:\\Tv\\[Anime Time] Kaguya Sama - Love Is War (S01+S02+S03+OVA+PV) [BD]", &[]).season, None);
        // Loose files in a library folder, or one that says nothing.
        assert_eq!(q("D:\\anime", &["a\\Frieren - 01.mkv", "a\\Frieren - 02.mkv", "a\\Frieren - 03.mkv"]), ("Frieren".into(), None));
        assert_eq!(q("D:\\anime", &["a\\01.mkv", "a\\02.mkv"]).0, "");
        assert_eq!(q("E:\\Tv\\Season 01", &["a\\S01E01 - What Do You Play Games For.mkv"]).0, "");
        // Names that end in a number, or in a word that can be a folder's.
        assert_eq!(q("E:\\Tv\\Steins;Gate 0 (2018)", &["a\\Steins;Gate 0 - 01.mkv", "a\\Steins;Gate 0 - 02.mkv"]), ("Steins;Gate 0".into(), Some(2018)));
        assert_eq!(q("E:\\Tv\\A Returner's Magic Should Be Special", &[]).0, "A Returner's Magic Should Be Special");
        assert_eq!(q("E:\\Tv\\Mob Psycho 100", &["a\\Mob Psycho 100 - 01.mkv", "a\\Mob Psycho 100 - 02.mkv"]).0, "Mob Psycho 100");
        // One release's name with everything in brackets.
        assert_eq!(read("[Nekomoe kissaten][Seitokai ni mo Ana wa Aru!][09][1080p][JPSC]").name, "Seitokai ni mo Ana wa Aru!");
        // The files' own name comes first, the folder's after it.
        assert_eq!(folder("E:\\Tv\\Nia Liston - The Merciless Maiden (2026)", &["a\\Kyouran Reijou Nia Liston - 01.mkv", "a\\Kyouran Reijou Nia Liston - 02.mkv"]).names, ["Kyouran Reijou Nia Liston", "Nia Liston - The Merciless Maiden"]);
        assert_eq!(folder("E:\\Tv\\[Group] Fullmetal Alchemist Brotherhood + OVA Complete v2 [1080p]", &[]).kind, None);
        // What they are called until something is found for them.
        let title = |key: &str| folder(key, &[]).title().unwrap_or_default();
        assert_eq!(title("E:\\Tv\\Call.of.the.Night.S02.1080p.BluRay.Dual-Audio.Opus.2.0.x265-YURASUKA"), "Call of the Night Season 2");
        assert_eq!(title("E:\\Tv\\Aoashi\\Season 02"), "Aoashi Season 2");
        assert_eq!(title("E:\\Tv\\Steins;Gate (2011)\\Season 01"), "Steins;Gate");
        assert_eq!(title("E:\\Tv\\Saga of Tanya The evil\\Specials"), "Saga of Tanya The evil · Specials");
        assert_eq!(title("E:\\Tv\\Drifters\\Drifters OVA"), "Drifters · OVA");
        assert_eq!(title("E:\\Tv"), "");
        assert_eq!(folder("E:\\Tv\\[WIP] Drifters (2017) OVA", &[]).kind, Some(Kind::Ova));
        // Not a show's episodes.
        assert!(folder("E:\\Tv\\Trigun (1998)\\NCOP & NCED", &[]).nothing());
        assert!(folder("E:\\Tv\\berserk\\Sample", &[]).nothing());
    }

    /// An entry as AniList gives it: id, titles, format, year, episodes,
    /// popularity.
    fn entry(id: i64, titles: &[&str], format: &str, year: i64, episodes: i64, known: i64) -> Value {
        json!({ "id": id, "title": { "english": titles[0], "romaji": titles[0] }, "synonyms": titles[1..], "format": format, "seasonYear": year, "episodes": episodes, "popularity": known })
    }

    fn picked(w: &Wanted, list: &[Value]) -> Option<i64> {
        let found: Vec<(usize, Value)> = list.iter().cloned().enumerate().collect();
        match pick(w, &found) {
            Found::Entry(m) => m["id"].as_i64(),
            Found::Later { id, .. } => Some(-id),
            Found::Nothing => None,
        }
    }

    fn of(name: &str, season: Option<u32>, year: Option<i64>, episodes: usize) -> Wanted {
        Wanted { names: vec![name.into()], season, year, episodes, highest: episodes as u32, ..Default::default() }
    }

    /// AniList's own answers of 2026-12-21, in its order.
    #[test]
    fn the_entry_that_fits() {
        let hunter = [
            entry(136, &["Hunter x Hunter"], "TV", 1999, 62, 139086),
            entry(11061, &["Hunter x Hunter (2011)"], "TV", 2011, 148, 867656),
            entry(138, &["HUNTER×HUNTER: Greed Island"], "OVA", 2003, 8, 35054),
            entry(13271, &["Hunter x Hunter: Phantom Rouge"], "MOVIE", 2013, 1, 66348),
        ];
        assert_eq!(picked(&of("Hunter x Hunter", None, Some(2011), 148), &hunter), Some(11061));
        assert_eq!(picked(&of("Hunter x Hunter", None, Some(1999), 62), &hunter), Some(136));
        let geass = [
            entry(126830, &["Code Geass: Rozé of the Recapture"], "ONA", 2024, 12, 36038),
            entry(126169, &["Code Geass: Hangyaku no Lelouch DVD Magazine"], "SPECIAL", 2008, 10, 3148),
            entry(97880, &["Code Geass: Lelouch of the Re;surrection"], "MOVIE", 2019, 1, 99956),
            entry(1575, &["Code Geass: Lelouch of the Rebellion"], "TV", 2006, 25, 521215),
            entry(2904, &["Code Geass: Lelouch of the Rebellion R2", "Code Geass: Hangyaku no Lelouch 2nd Season"], "TV", 2008, 25, 375372),
        ];
        assert_eq!(picked(&of("Code Geass", Some(1), None, 25), &geass), Some(1575));
        let kaguya = [
            entry(101921, &["Kaguya-sama: Love is War"], "TV", 2019, 12, 540000),
            entry(112641, &["Kaguya-sama: Love is War?", "Kaguya-sama: Love is War Season 2"], "TV", 2020, 12, 390000),
            entry(125367, &["Kaguya-sama: Love is War -Ultra Romantic-", "Kaguya-sama: Love is War Season 3"], "TV", 2022, 13, 330000),
        ];
        assert_eq!(picked(&of("Kaguya Sama - Love Is War", None, None, 12), &kaguya), Some(101921));
        assert_eq!(picked(&of("Kaguya Sama - Love Is War", Some(2), None, 12), &kaguya), Some(112641));
        assert_eq!(picked(&of("Kaguya Sama - Love Is War", Some(3), None, 13), &kaguya), Some(125367));
        // A long show is one entry: its fourth season isn't its fourth film,
        // nor the fourth part of the show after it.
        let bleach = [
            entry(8247, &["Bleach the Movie: Hell Verse", "Bleach Movie 4"], "MOVIE", 2010, 1, 60000),
            entry(185874, &["BLEACH: Thousand-Year Blood War - The Calamity", "BLEACH: Thousand-Year Blood War Part 4"], "TV", 2026, 10, 60000),
            entry(269, &["Bleach"], "TV", 2004, 366, 640000),
        ];
        assert_eq!(picked(&of("Bleach", Some(4), None, 28), &bleach), Some(269));
        // One title calls it "Cour 2", another "2nd Season".
        let nier = [entry(145665, &["NieR:Automata Ver1.1a", "NieR Automata Ver1.1a"], "TV", 2023, 12, 124451), entry(167420, &["NieR:Automata Ver1.1a Cour 2", "NieR:Automata Ver1.1a 2nd Season"], "TV", 2024, 12, 38365)];
        let named = |season, part| Wanted { part, ..of("NieR Automata Ver1 1a", season, None, 12) };
        assert_eq!(picked(&named(None, Some(2)), &nier), Some(167420));
        assert_eq!(picked(&named(Some(1), Some(2)), &nier), Some(167420));
        assert_eq!(picked(&named(Some(2), None), &nier), Some(167420));
        assert_eq!(picked(&named(Some(1), None), &nier), Some(145665));
        let drifters = [entry(21123, &["DRIFTERS"], "TV", 2016, 12, 160000), entry(16932, &["Drifters (OVA)"], "OVA", 2012, 1, 9000), entry(97988, &["DRIFTERS OVA", "Drifters 2nd Season"], "OVA", 2017, 3, 20000)];
        assert_eq!(picked(&of("Drifters", None, None, 12), &drifters), Some(21123));
        assert_eq!(picked(&Wanted { kind: Some(Kind::Ova), ..of("Drifters", None, Some(2017), 0) }, &drifters), Some(97988));
        // A second season that's only called a part, unless there is one.
        let blood = [entry(116674, &["BLEACH: Thousand-Year Blood War"], "TV", 2022, 13, 300000), entry(159322, &["BLEACH: Thousand-Year Blood War - The Separation", "BLEACH: Thousand-Year Blood War Part 2"], "TV", 2023, 13, 180000)];
        assert_eq!(picked(&of("Bleach Thousand-Year Blood War", Some(2), None, 13), &blood), Some(159322));
        let split = [entry(1, &["Show Part 2"], "TV", 2020, 12, 900000), entry(2, &["Show Season 2"], "TV", 2022, 12, 90000)];
        assert_eq!(picked(&of("Show", Some(2), None, 12), &split), Some(2));
        // The show's own number, whatever its English title says; and a name
        // that is another season's own.
        let saiki = [
            entry(21804, &["The Disastrous Life of Saiki K.", "Saiki Kusuo no Ψ-nan"], "TV_SHORT", 2016, 120, 420000),
            entry(98034, &["The Disastrous Life of Saiki K. Season 2", "Saiki Kusuo no Ψ-nan 2"], "TV", 2018, 24, 230000),
        ];
        assert_eq!(picked(&of("Saiki Kusuo no Psi-nan 2", None, None, 0), &saiki), Some(98034));
        assert_eq!(picked(&of("Saiki Kusuo no Psi-nan 2", Some(1), None, 24), &saiki), Some(98034));
        assert_eq!(picked(&of("Saiki Kusuo no Psi-nan", None, None, 0), &saiki), Some(21804));
        assert_eq!(picked(&of("Saiki Kusuo no Psi-nan", Some(2), None, 24), &saiki), Some(98034));
        let titan = [entry(16498, &["Attack on Titan", "AoT"], "TV", 2013, 25, 990000), entry(110277, &["Attack on Titan Final Season", "Attack on Titan Season 4"], "TV", 2021, 16, 560000)];
        assert_eq!(picked(&of("Attack on Titan Final Season", None, None, 16), &titan), Some(110277));
        assert_eq!(picked(&of("Attack on Titan", Some(4), None, 16), &titan), Some(110277));
        assert_eq!(picked(&of("Attack on Titan", None, Some(2013), 25), &titan), Some(16498));
        let brothers = [entry(5114, &["Fullmetal Alchemist: Brotherhood"], "TV", 2009, 64, 1100000), entry(6421, &["Fullmetal Alchemist: Brotherhood OVA Collection"], "OVA", 2009, 4, 60000)];
        assert_eq!(picked(&Wanted { kind: Some(Kind::Ova), ..of("Fullmetal Alchemist Brotherhood", None, None, 4) }, &brothers), Some(6421));
        assert_eq!(picked(&of("Fullmetal Alchemist Brotherhood", None, None, 64), &brothers), Some(5114));
        // Another show altogether is worse than none.
        assert_eq!(picked(&of("Attack on Titan The Last Attack", None, None, 0), &[entry(16498, &["Attack on Titan"], "TV", 2013, 25, 990000)]), None);
        assert_eq!(picked(&of("Tanya Mini", None, None, 0), &[entry(21613, &["Saga of Tanya the Evil"], "TV", 2017, 12, 300000)]), None);
    }

    #[test]
    fn a_season_no_name_gives_is_found_by_the_sequels() {
        // Made-up shows: the second season has a name of its own, a film and
        // its retelling come between it and the third, which has two parts.
        let after = |mut m: Value, id: i64, format: &str| {
            m["relations"] = json!({ "edges": [
                { "relationType": "ADAPTATION", "node": { "id": 9, "type": "MANGA", "format": "MANGA" } },
                { "relationType": "SEQUEL", "node": { "id": id, "type": "ANIME", "format": format } },
            ] });
            m
        };
        let first = after(entry(1, &["Lantern"], "TV", 2019, 13, 9000), 2, "TV");
        let all = [
            after(entry(2, &["Lantern: Harbour Arc"], "TV", 2020, 12, 9000), 3, "MOVIE"),
            after(entry(3, &["Lantern the Movie"], "MOVIE", 2021, 1, 9000), 7, "TV"),
            after(entry(7, &["Lantern: Bridge Arc"], "TV", 2021, 7, 9000), 4, "TV"),
            after(entry(4, &["Lantern: Mountain Arc"], "TV", 2022, 12, 9000), 5, "TV"),
            after(entry(5, &["Lantern: Mountain Arc Part 2"], "TV", 2022, 12, 9000), 6, "TV"),
            entry(6, &["Lantern: Last Arc"], "TV", 2023, 12, 9000),
        ];
        let found = |season: u32| {
            let mut asked = 0;
            let m = look(&of("Lantern", Some(season), None, 12), "id", |q, vars| {
                asked += 1;
                Ok(if q.contains("Page") { json!({ "data": { "p0": { "media": [first] }, "p1": { "media": [] } } }) } else { json!({ "data": { "Media": all.iter().find(|m| m["id"] == vars["id"]) } }) })
            });
            (m.unwrap().unwrap()["id"].as_i64().unwrap(), asked)
        };
        assert_eq!(found(1), (1, 1));
        assert_eq!(found(2), (2, 2));
        assert_eq!(found(3), (4, 5));
        assert_eq!(found(4), (6, 7));
        // More seasons than there are: the show is right, at least.
        assert_eq!(found(5).0, 1);
    }

    #[test]
    fn one_request_asks_for_several_names() {
        let w = Wanted { names: vec!["My Stepmother and Stepsisters Arent Wicked".into(), "Mamahaha".into()], season: Some(2), ..Default::default() };
        assert_eq!(w.searches(), ["My Stepmother and Stepsisters Arent Wicked Season 2", "My Stepmother and Stepsisters Arent Wicked", "Mamahaha", "My Stepmother and", "Stepsisters Arent Wicked"]);
        let (q, vars) = request(&w, "id");
        assert!(q.starts_with("query($q0:String,$q1:String,"), "{q}");
        assert_eq!(vars["q2"], "Mamahaha");
        assert_eq!(q.matches('{').count(), q.matches('}').count());
    }
}
