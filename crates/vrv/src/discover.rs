//! Discover: new and popular anime from AniList, and finding a show's
//! episodes with your search plugins. Plain Rust with no UI: the AniList
//! queries and their answers, the rows, the search text for a torrent site,
//! ranking what a plugin finds, and choosing the episode's file in a batch
//! torrent. app.rs draws it; meta.rs sends the requests (one AniList client,
//! kept under AniList's rate limit).
//!
//! Privacy: AniList gets the list queries and what you type in the search,
//! nothing about your files or what you watch.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// Fields for cards (checked against AniList on 2026-11-29: one request with
/// the five rows of 20 shows passes its complexity limit, about 77 KB).
const LIGHT: &str = "id title{romaji english native} synonyms format status episodes season seasonYear averageScore genres \
    coverImage{large color} nextAiringEpisode{episode airingAt}";
/// More for a show's page: description, banner, studio, episode titles.
const FULL: &str = "duration bannerImage description(asHtml:false) studios(isMain:true){nodes{name}} streamingEpisodes{title thumbnail}";
/// How long the rows are kept before the tab asks again.
const ROWS_FRESH: Duration = Duration::from_secs(15 * 60);

/// The rows in order: the query's alias for it, its title.
pub const ROWS: [(&str, &str); 5] = [
    ("trending", "Trending now"),
    ("season", "Popular this season"),
    ("next", "Coming next season"),
    ("popular", "All-time popular"),
    ("top", "Top rated"),
];

/// AniList's genres (its GenreCollection on 2026-11-30, without the adult
/// one). Picking several finds shows with all of them: on 2026-11-30 every
/// one of the 50 first results for Romance + Sci-Fi had both.
pub const GENRES: [&str; 18] = [
    "Action", "Adventure", "Comedy", "Drama", "Ecchi", "Fantasy", "Horror", "Mahou Shoujo", "Mecha", "Music", "Mystery",
    "Psychological", "Romance", "Sci-Fi", "Slice of Life", "Sports", "Supernatural", "Thriller",
];
/// Each filter's choices: AniList's value ("" leaves the filter out of the
/// query) and the label.
pub const SEASONS: [(&str, &str); 5] = [("", "Any season"), ("WINTER", "Winter"), ("SPRING", "Spring"), ("SUMMER", "Summer"), ("FALL", "Fall")];
pub const FORMATS: [(&str, &str); 8] = [
    ("", "Any format"),
    ("TV", "TV"),
    ("MOVIE", "Movie"),
    ("OVA", "OVA"),
    ("ONA", "ONA"),
    ("SPECIAL", "Special"),
    ("TV_SHORT", "TV short"),
    ("MUSIC", "Music video"),
];
pub const STATUSES: [(&str, &str); 6] = [
    ("", "Any status"),
    ("RELEASING", "Airing"),
    ("FINISHED", "Finished"),
    ("NOT_YET_RELEASED", "Not out yet"),
    ("CANCELLED", "Cancelled"),
    ("HIATUS", "On hiatus"),
];
/// "": best match for a search text, most popular without one.
pub const SORTS: [(&str, &str); 6] = [
    ("", "Best match"),
    ("POPULARITY_DESC", "Most popular"),
    ("TRENDING_DESC", "Trending"),
    ("SCORE_DESC", "Highest rated"),
    ("START_DATE_DESC", "Newest"),
    ("TITLE_ROMAJI", "Title A–Z"),
];
/// Shows per page of search results.
const PER_PAGE: u32 = 30;

/// A Discover search: the text and the filters. A filter left at "any" stays
/// out of the query, because AniList answered some filters sent as null with
/// an error or no shows at all (2026-11-30).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filters {
    pub text: String,
    /// In GENRES order; a show must have every one.
    pub genres: Vec<&'static str>,
    /// The year of the season a show started in (movies have one too).
    pub year: Option<i32>,
    /// Indexes into SEASONS, FORMATS, STATUSES and SORTS (0: any).
    pub season: usize,
    pub format: usize,
    pub status: usize,
    pub sort: usize,
}

/// A choice's AniList value; None for "any" (or an index out of range).
fn choice(list: &[(&'static str, &'static str)], i: usize) -> Option<&'static str> {
    list.get(i).map(|c| c.0).filter(|v| !v.is_empty())
}

/// A choice's label, None for "any".
fn choice_label(list: &[(&'static str, &'static str)], i: usize) -> Option<&'static str> {
    choice(list, i).and(list.get(i)).map(|c| c.1)
}

impl Filters {
    /// No text and nothing picked: the rows instead of results.
    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && !self.filtered()
    }

    /// Something other than the text is picked (the sort counts).
    pub fn filtered(&self) -> bool {
        !self.genres.is_empty()
            || self.year.is_some()
            || choice(&SEASONS, self.season).is_some()
            || choice(&FORMATS, self.format).is_some()
            || choice(&STATUSES, self.status).is_some()
            || choice(&SORTS, self.sort).is_some()
    }

    /// The filters back to "any"; the text stays.
    pub fn clear(&mut self) {
        *self = Filters { text: std::mem::take(&mut self.text), ..Filters::default() };
    }

    /// Adds or removes GENRES[i], keeping GENRES order.
    pub fn toggle_genre(&mut self, i: usize) {
        let Some(&g) = GENRES.get(i) else { return };
        if let Some(at) = self.genres.iter().position(|&x| x == g) {
            self.genres.remove(at);
        } else {
            self.genres.push(g);
            self.genres.sort_by_key(|x| GENRES.iter().position(|g| g == x));
        }
    }

    /// The sort sent: the one picked, else best match for a text and most
    /// popular without one.
    pub fn sort_value(&self) -> &'static str {
        match choice(&SORTS, self.sort) {
            Some(v) => v,
            None if self.text.trim().is_empty() => "POPULARITY_DESC",
            None => "SEARCH_MATCH",
        }
    }

    /// What is set, as query variables: name, GraphQL type, the media
    /// argument it goes to, value.
    fn arguments(&self) -> Vec<(&'static str, &'static str, &'static str, Value)> {
        let mut args = Vec::new();
        let text = self.text.trim();
        if !text.is_empty() {
            args.push(("q", "String", "search", json!(text)));
        }
        if !self.genres.is_empty() {
            args.push(("g", "[String]", "genre_in", json!(self.genres)));
        }
        if let Some(y) = self.year {
            args.push(("y", "Int", "seasonYear", json!(y)));
        }
        if let Some(v) = choice(&SEASONS, self.season) {
            args.push(("s", "MediaSeason", "season", json!(v)));
        }
        if let Some(v) = choice(&FORMATS, self.format) {
            args.push(("f", "[MediaFormat]", "format_in", json!([v])));
        }
        if let Some(v) = choice(&STATUSES, self.status) {
            args.push(("st", "MediaStatus", "status", json!(v)));
        }
        args.push(("sort", "[MediaSort]", "sort", json!([self.sort_value()])));
        args
    }

    /// The genre picker's button: "Action", "Action, Comedy", "Action + 2
    /// more"; "" for none (the button says "Any genre").
    pub fn genres_label(&self) -> String {
        match self.genres.as_slice() {
            [] => String::new(),
            [a] => a.to_string(),
            [a, b] => format!("{a}, {b}"),
            [a, rest @ ..] => format!("{a} + {} more", rest.len()),
        }
    }

    /// The results' heading: "“frieren” · Fantasy · Fall 2023 · TV".
    pub fn summary(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        let text = self.text.trim();
        if !text.is_empty() {
            parts.push(format!("“{text}”"));
        }
        parts.extend(self.genres.iter().map(|g| g.to_string()));
        match (choice_label(&SEASONS, self.season), self.year) {
            (Some(s), Some(y)) => parts.push(format!("{s} {y}")),
            (Some(s), None) => parts.push(s.into()),
            (None, Some(y)) => parts.push(y.to_string()),
            (None, None) => {}
        }
        parts.extend(choice_label(&FORMATS, self.format).map(String::from));
        parts.extend(choice_label(&STATUSES, self.status).map(String::from));
        if parts.is_empty() { "All anime".into() } else { parts.join(" · ") }
    }
}

/// What the year box holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum YearText {
    /// Empty: any year.
    Any,
    Year(i32),
    /// Fewer than four digits: the rest is still being typed.
    Typing,
    /// Not a year from 1900 to 2100.
    Bad,
}

pub fn year_text(text: &str) -> YearText {
    let t = text.trim();
    if t.is_empty() {
        return YearText::Any;
    }
    if !t.bytes().all(|b| b.is_ascii_digit()) {
        return YearText::Bad;
    }
    if t.len() < 4 {
        return YearText::Typing;
    }
    match t.parse::<i32>() {
        Ok(y) if (1900..=2100).contains(&y) => YearText::Year(y),
        _ => YearText::Bad,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    /// The five rows, in one request.
    Rows,
    /// A search and the page of its results (from 1).
    Search(Filters, u32),
    /// One show's page.
    Show(i64),
}

/// The anime season a month is in (shows start in January, April, July and
/// October) and the one after it, as AniList names them.
pub fn seasons(year: i32, month: u32) -> ((&'static str, i32), (&'static str, i32)) {
    match month {
        1..=3 => (("WINTER", year), ("SPRING", year)),
        4..=6 => (("SPRING", year), ("SUMMER", year)),
        7..=9 => (("SUMMER", year), ("FALL", year)),
        _ => (("FALL", year), ("WINTER", year + 1)),
    }
}

/// The GraphQL text and variables for a request; `now` is Unix time (UTC).
pub fn query(request: &Request, now: i64) -> (String, Value) {
    match request {
        Request::Rows => {
            let day = crate::meta::ymd(now);
            let year = day.get(0..4).and_then(|y| y.parse().ok()).unwrap_or(2026);
            let month = day.get(5..7).and_then(|m| m.parse().ok()).unwrap_or(1);
            let ((s, sy), (ns, ny)) = seasons(year, month);
            let row = |alias: &str, args: &str| format!("{alias}:Page(perPage:20){{media(type:ANIME,{args}isAdult:false){{...F}}}}");
            let q = format!(
                "query($s:MediaSeason,$y:Int,$ns:MediaSeason,$ny:Int){{{} {} {} {} {}}} fragment F on Media{{{LIGHT}}}",
                row("trending", "sort:TRENDING_DESC,"),
                row("season", "season:$s,seasonYear:$y,sort:POPULARITY_DESC,"),
                row("next", "season:$ns,seasonYear:$ny,sort:POPULARITY_DESC,"),
                row("popular", "sort:POPULARITY_DESC,"),
                row("top", "sort:SCORE_DESC,"),
            );
            (q, json!({ "s": s, "y": sy, "ns": ns, "ny": ny }))
        }
        // Only what is set is declared and passed (see Filters).
        Request::Search(f, page) => {
            let mut decl = vec!["$p:Int".to_string()];
            let mut args = String::new();
            let mut vars = json!({ "p": (*page).max(1) });
            for (name, ty, arg, value) in f.arguments() {
                decl.push(format!("${name}:{ty}"));
                args.push_str(&format!("{arg}:${name},"));
                vars[name] = value;
            }
            let q = format!(
                "query({}){{Page(page:$p,perPage:{PER_PAGE}){{pageInfo{{hasNextPage}} media(type:ANIME,{args}isAdult:false){{{LIGHT}}}}}}}",
                decl.join(",")
            );
            (q, vars)
        }
        Request::Show(id) => (format!("query($id:Int){{Media(id:$id,type:ANIME){{{LIGHT} {FULL}}}}}"), json!({ "id": id })),
    }
}

/// One anime as AniList describes it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Show {
    pub id: i64,
    pub romaji: String,
    pub english: String,
    pub native: String,
    pub synonyms: Vec<String>,
    /// TV, MOVIE, ONA, OVA, TV_SHORT, SPECIAL, MUSIC.
    pub format: String,
    /// FINISHED, RELEASING, NOT_YET_RELEASED, CANCELLED, HIATUS.
    pub status: String,
    pub episodes: Option<u32>,
    /// Minutes per episode.
    pub duration: Option<u32>,
    pub season: String,
    pub year: Option<i32>,
    /// 0-100.
    pub score: Option<u32>,
    pub genres: Vec<String>,
    pub cover: String,
    pub banner: String,
    pub description: String,
    /// The next episode and when it airs (Unix time).
    pub next: Option<(u32, i64)>,
    pub studio: String,
    /// Episode titles and thumbnails AniList lists, by number.
    pub episode_info: BTreeMap<u32, (String, String)>,
    /// The show page's fields came (description, banner, episode titles).
    pub full: bool,
}

impl Show {
    pub fn from_json(m: &Value) -> Option<Show> {
        let id = m.get("id")?.as_i64()?;
        let s = |p: &str| m.pointer(p).and_then(Value::as_str).unwrap_or("").trim().to_string();
        let n = |p: &str| m.pointer(p).and_then(Value::as_u64).and_then(|v| u32::try_from(v).ok());
        let strings = |k: &str| -> Vec<String> {
            m.get(k).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()).unwrap_or_default()
        };
        let mut episode_info = BTreeMap::new();
        for e in m.get("streamingEpisodes").and_then(Value::as_array).into_iter().flatten() {
            if let Some((n, title)) = e.get("title").and_then(Value::as_str).and_then(crate::meta::parse_episode_title) {
                let thumb = e.get("thumbnail").and_then(Value::as_str).unwrap_or("").to_string();
                episode_info.entry(n).or_insert((title, thumb));
            }
        }
        let next = m.get("nextAiringEpisode").filter(|v| !v.is_null()).and_then(|v| {
            Some((u32::try_from(v.get("episode")?.as_u64()?).ok()?, v.get("airingAt")?.as_i64()?))
        });
        Some(Show {
            id,
            romaji: s("/title/romaji"),
            english: s("/title/english"),
            native: s("/title/native"),
            synonyms: strings("synonyms"),
            format: s("/format"),
            status: s("/status"),
            episodes: n("/episodes"),
            duration: n("/duration"),
            season: s("/season"),
            year: m.get("seasonYear").and_then(Value::as_i64).and_then(|y| i32::try_from(y).ok()),
            score: n("/averageScore"),
            genres: strings("genres"),
            cover: s("/coverImage/large"),
            banner: s("/bannerImage"),
            description: crate::meta::strip_html(&s("/description")),
            next,
            studio: s("/studios/nodes/0/name"),
            episode_info,
            full: m.get("description").is_some(),
        })
    }

    /// A row's lighter copy of a show must not wipe its page's fields.
    pub fn merge(&mut self, newer: Show) {
        if newer.full || !self.full {
            *self = newer;
        } else {
            let old = std::mem::take(self);
            *self = Show {
                duration: old.duration,
                banner: old.banner,
                description: old.description,
                studio: old.studio,
                episode_info: old.episode_info,
                full: true,
                ..newer
            };
        }
    }

    /// English title, else romaji, else Japanese.
    pub fn title(&self) -> &str {
        [&self.english, &self.romaji, &self.native].into_iter().find(|t| !t.is_empty()).map(String::as_str).unwrap_or("")
    }

    /// The romaji title when the card shows the English one.
    pub fn other_title(&self) -> &str {
        if !self.english.is_empty() && !self.romaji.is_empty() && !self.romaji.eq_ignore_ascii_case(&self.english) { &self.romaji } else { "" }
    }

    /// Episodes out now (as far as AniList knows).
    pub fn aired(&self) -> u32 {
        match self.status.as_str() {
            "NOT_YET_RELEASED" => 0,
            "RELEASING" | "HIATUS" => self.next.map(|(e, _)| e.saturating_sub(1)).or(self.episodes).unwrap_or(0),
            _ => self.episodes.unwrap_or(0),
        }
    }

    pub fn format_label(&self) -> String {
        match self.format.as_str() {
            "TV" | "OVA" | "ONA" => self.format.clone(),
            "TV_SHORT" => "TV short".into(),
            "MOVIE" => "Movie".into(),
            "SPECIAL" => "Special".into(),
            "MUSIC" => "Music".into(),
            other => other.replace('_', " "),
        }
    }

    fn status_label(&self) -> &'static str {
        match self.status.as_str() {
            "RELEASING" => "Airing",
            "NOT_YET_RELEASED" => "Not out yet",
            "CANCELLED" => "Cancelled",
            "HIATUS" => "On hiatus",
            _ => "",
        }
    }

    /// Under a card: "TV · 28 eps · 91%".
    pub fn card_sub(&self) -> String {
        let mut p = vec![self.format_label()];
        match self.status.as_str() {
            "RELEASING" => p.push("Airing".into()),
            "NOT_YET_RELEASED" => p.push("Upcoming".into()),
            _ => {
                if let Some(e) = self.episodes.filter(|_| self.format != "MOVIE") {
                    p.push(format!("{e} ep{}", if e == 1 { "" } else { "s" }));
                }
            }
        }
        if let Some(s) = self.score {
            p.push(format!("{s}%"));
        }
        p.retain(|x| !x.is_empty());
        p.join(" · ")
    }

    /// The show page's line: "TV · Fall 2023 · 28 episodes · 24 min · 91% · MADHOUSE".
    pub fn facts(&self) -> String {
        let mut p = vec![self.format_label()];
        p.push(self.status_label().to_string());
        if let (false, Some(y)) = (self.season.is_empty(), self.year) {
            let mut c = self.season.to_lowercase();
            if let Some(f) = c.get_mut(0..1) {
                f.make_ascii_uppercase();
            }
            p.push(format!("{c} {y}"));
        } else if let Some(y) = self.year {
            p.push(y.to_string());
        }
        if let Some(e) = self.episodes {
            p.push(format!("{e} episode{}", if e == 1 { "" } else { "s" }));
        }
        if let Some(d) = self.duration {
            p.push(format!("{d} min"));
        }
        if let Some(s) = self.score {
            p.push(format!("{s}%"));
        }
        p.push(self.studio.clone());
        p.retain(|x| !x.is_empty());
        p.join(" · ")
    }

    /// "Episode 6 airs in 3 days" for an airing show.
    pub fn airing_text(&self, now: i64) -> String {
        let Some((e, at)) = self.next else { return String::new() };
        let d = at - now;
        let when = if d <= 0 {
            return format!("Episode {e} is out");
        } else if d >= 2 * 86_400 {
            format!("{} days", d / 86_400)
        } else if d >= 86_400 {
            "1 day".into()
        } else if d >= 7_200 {
            format!("{} hours", d / 3_600)
        } else if d >= 3_600 {
            "1 hour".into()
        } else {
            "under an hour".into()
        };
        format!("Episode {e} airs in {when}")
    }

    /// The season its titles name ("2nd Season", "Season 2", "S2"); None for
    /// a first season or a show with one.
    pub fn season(&self) -> Option<u32> {
        [&self.romaji, &self.english].into_iter().chain(&self.synonyms).find_map(|t| season_in(t))
    }

    /// Names to search a torrent site with: romaji first (most releases use
    /// it), English, then up to two short Latin-script synonyms. For a later
    /// season the title without its season words comes first: releases name
    /// it "S2", "2nd Season" or "Season 2", and the ranking sorts out which
    /// season a result is.
    pub fn search_titles(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        if self.season().is_some_and(|s| s >= 2) {
            let base = if self.romaji.is_empty() { &self.english } else { &self.romaji };
            add_title(&mut out, &strip_season(base));
        }
        for t in [self.romaji.as_str(), self.english.as_str()] {
            add_title(&mut out, t);
        }
        let mut synonyms = 0;
        for s in &self.synonyms {
            if synonyms < 2 && s.chars().count() <= 40 && add_title(&mut out, s) {
                synonyms += 1;
            }
        }
        if out.is_empty() && !self.native.is_empty() {
            out.push(self.native.clone());
        }
        out
    }
}

/// The season a name says: "S2", "S02E05", "2nd Season", "Season 2".
pub fn season_in(text: &str) -> Option<u32> {
    let lower = text.to_lowercase();
    let b = lower.as_bytes();
    for i in 0..b.len() {
        if b[i] != b's' || (i > 0 && b[i - 1].is_ascii_alphanumeric()) {
            continue;
        }
        let n = b[i + 1..].iter().take_while(|c| c.is_ascii_digit()).count();
        let after = b.get(i + 1 + n);
        if (1..=2).contains(&n) && after.is_none_or(|c| !c.is_ascii_alphanumeric() || *c == b'e') {
            return lower[i + 1..i + 1 + n].parse().ok().filter(|s| *s > 0);
        }
    }
    if let Some(i) = lower.find(" season") {
        let word = lower[..i].rsplit(|c: char| !c.is_ascii_alphanumeric()).next().unwrap_or("");
        let digits: String = word.chars().take_while(char::is_ascii_digit).collect();
        if !digits.is_empty() && matches!(&word[digits.len()..], "st" | "nd" | "rd" | "th") {
            return digits.parse().ok();
        }
    }
    let i = lower.find("season ")?;
    let digits: String = lower[i + 7..].chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// "Sousou no Frieren 2nd Season" -> "Sousou no Frieren"; "X Season 2" -> "X".
pub fn strip_season(title: &str) -> String {
    let words: Vec<&str> = title.split_whitespace().collect();
    let mut out: Vec<&str> = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let w = words[i].to_lowercase();
        let w = w.trim_matches(|c: char| !c.is_alphanumeric());
        let digits: String = w.chars().take_while(char::is_ascii_digit).collect();
        let ordinal = !digits.is_empty() && matches!(&w[digits.len()..], "st" | "nd" | "rd" | "th");
        let next = words.get(i + 1).map(|n| n.to_lowercase());
        if ordinal && next.as_deref().is_some_and(|n| n.starts_with("season")) {
            i += 2;
            continue;
        }
        if w == "season" && next.as_deref().is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())) {
            i += 2;
            continue;
        }
        out.push(words[i]);
        i += 1;
    }
    out.join(" ").trim_end_matches([':', '-', ' ', ',']).to_string()
}

/// Chinese, Japanese or Korean script (names that need a CJK font).
pub fn wide_script(s: &str) -> bool {
    s.chars().any(|c| matches!(c as u32, 0x3000..=0x30ff | 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xac00..=0xd7af | 0xff00..=0xffef))
}

fn add_title(out: &mut Vec<String>, t: &str) -> bool {
    let t = t.trim();
    if t.is_empty() || !latin(t) || out.iter().any(|o| o.eq_ignore_ascii_case(t)) {
        return false;
    }
    out.push(t.to_string());
    true
}

/// Mostly Latin script (torrent names are; Korean or Thai synonyms aren't).
fn latin(t: &str) -> bool {
    let all = t.chars().filter(|c| !c.is_whitespace()).count();
    let ok = t.chars().filter(|c| !c.is_whitespace() && (*c as u32) < 0x0250 || matches!(c, '’' | '‘' | '“' | '”' | '–' | '—')).count();
    all > 0 && ok * 10 >= all * 9
}

/// The search text for a torrent site: the title with quotes straightened
/// and characters search boxes treat as operators removed, then the episode
/// as releases number it ("Sousou no Frieren 05").
pub fn torrent_query(title: &str, episode: Option<u32>) -> String {
    let mut t = String::with_capacity(title.len() + 4);
    for c in title.chars() {
        match c {
            '’' | '‘' | '`' | '´' => t.push('\''),
            '“' | '”' | '"' | '(' | ')' | '[' | ']' | '{' | '}' | '|' | '*' => t.push(' '),
            _ => t.push(c),
        }
    }
    // "-word" excludes the word on many sites.
    let mut q = t.split_whitespace().map(|w| w.trim_start_matches('-')).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
    if let Some(e) = episode {
        q.push_str(&format!(" {e:02}"));
    }
    q
}

/// Which episodes a torrent's name says it holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Eps {
    One(u32),
    Range(u32, u32),
    /// A season or series without numbers ("Batch", "Complete", "S01").
    Batch,
    Unknown,
}

pub fn torrent_eps(name: &str) -> Eps {
    let lower = name.to_lowercase();
    if let Some((a, b)) = episode_range(&lower) {
        return Eps::Range(a, b);
    }
    if let Some(n) = crate::library::explicit_episode(name) {
        return Eps::One(n);
    }
    let batch = ["batch", "complete", "season pack"].iter().any(|w| lower.contains(w)) || season_marker(&lower);
    if batch {
        return Eps::Batch;
    }
    loose_number(name).map_or(Eps::Unknown, Eps::One)
}

/// A number standing alone between spaces or brackets ("[Group] Show 05
/// [1080p]"); "AAC2.0", "H.264" or "10bit" are not episode numbers.
fn loose_number(name: &str) -> Option<u32> {
    name.split(|c: char| c.is_whitespace() || matches!(c, '[' | ']' | '(' | ')' | '_'))
        .filter(|w| !w.is_empty() && w.len() <= 3 && w.chars().all(|c| c.is_ascii_digit()))
        .last()
        .and_then(|w| w.parse().ok())
}

/// "01-12", "01 ~ 12", "E01-E12", "(1-28)": a range of episode numbers, not
/// a date, a resolution or part of a release hash.
fn episode_range(lower: &str) -> Option<(u32, u32)> {
    let b = lower.as_bytes();
    let run = |i: usize| -> usize { b[i..].iter().take_while(|c| c.is_ascii_digit()).count() };
    let mut i = 0;
    while i < b.len() {
        if !b[i].is_ascii_digit() || (i > 0 && b[i - 1].is_ascii_digit()) {
            i += 1;
            continue;
        }
        let n = run(i);
        let start_ok = i == 0 || !b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'e';
        // A number chained to another by a dash ("2024-05-12") is a date.
        let chained = i >= 2 && b[i - 1] == b'-' && b[i - 2].is_ascii_digit();
        if n > 4 || !start_ok || chained {
            i += n;
            continue;
        }
        let mut j = i + n;
        while j < b.len() && b[j] == b' ' {
            j += 1;
        }
        let dash = lower[j..].chars().next().filter(|c| matches!(c, '-' | '~' | '–'));
        if let Some(d) = dash {
            j += d.len_utf8();
            while j < b.len() && b[j] == b' ' {
                j += 1;
            }
            if b.get(j) == Some(&b'e') {
                j += 1;
                if b.get(j) == Some(&b'p') {
                    j += 1;
                }
            }
            let m = if j < b.len() { run(j) } else { 0 };
            let end = j + m;
            let end_ok = end == b.len() || !(b[end].is_ascii_alphanumeric() || b[end] == b'-') || b[end] == b'v';
            if (1..=4).contains(&m) && end_ok {
                let (x, y): (u32, u32) = (lower[i..i + n].parse().ok()?, lower[j..end].parse().ok()?);
                if x < y && y < 3000 && y - x <= 2000 && !(x >= 1900 && y >= 1900) {
                    return Some((x, y));
                }
            }
        }
        i += n;
    }
    None
}

/// "S01" or "Season 2" without an episode: a season pack.
fn season_marker(lower: &str) -> bool {
    let b = lower.as_bytes();
    if let Some(i) = lower.find("season ") {
        if b.get(i + 7).is_some_and(u8::is_ascii_digit) {
            return true;
        }
    }
    (0..b.len()).any(|i| {
        b[i] == b's'
            && (i == 0 || !b[i - 1].is_ascii_alphanumeric())
            && b.get(i + 1).is_some_and(u8::is_ascii_digit)
            && {
                let n = b[i + 1..].iter().take_while(|c| c.is_ascii_digit()).count();
                n <= 2 && b.get(i + 1 + n).is_none_or(|c| !c.is_ascii_alphanumeric())
            }
    })
}

/// 2160, 1080, 720 or 480 from "1080p", "4K" or "1920x1080".
pub fn resolution(name: &str) -> Option<u32> {
    let lower = name.to_lowercase();
    for (marks, r) in [(&["2160p", "3840x2160", "4k"][..], 2160), (&["1080p", "1920x1080"][..], 1080), (&["720p", "1280x720"][..], 720), (&["480p"][..], 480)] {
        for m in marks {
            if let Some(i) = lower.find(m) {
                let before = lower[..i].chars().next_back();
                let after = lower[i + m.len()..].chars().next();
                if before.is_none_or(|c| !c.is_ascii_alphanumeric()) && after.is_none_or(|c| !c.is_ascii_alphanumeric()) {
                    return Some(r);
                }
            }
        }
    }
    None
}

/// How well a result fits what you asked for (better first).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fit {
    /// That episode alone, or a batch when you asked for the whole show.
    Exact,
    /// A batch that holds the episode.
    Contains,
    /// The name doesn't say.
    Unknown,
    /// Another episode, or a batch without it.
    Other,
}

pub fn fit(eps: Eps, episode: Option<u32>) -> Fit {
    match (episode, eps) {
        (Some(e), Eps::One(n)) => if n == e { Fit::Exact } else { Fit::Other },
        (Some(e), Eps::Range(a, b)) => if (a..=b).contains(&e) { Fit::Contains } else { Fit::Other },
        (Some(_), Eps::Batch) => Fit::Contains,
        (Some(_), Eps::Unknown) => Fit::Unknown,
        (None, Eps::Range(..) | Eps::Batch) => Fit::Exact,
        (None, _) => Fit::Unknown,
    }
}

/// A result for another season fits nothing; one without a season for a
/// later season may be its first season (or numbered as a whole).
pub fn season_fit(base: Fit, result: Option<u32>, show: Option<u32>) -> Fit {
    match (show, result) {
        (Some(s), Some(r)) if s != r => Fit::Other,
        (None, Some(r)) if r >= 2 => Fit::Other,
        (Some(s), None) if s >= 2 && base <= Fit::Contains => Fit::Unknown,
        _ => base,
    }
}

#[derive(Clone, Debug)]
pub struct Ranked {
    pub hit: search::Hit,
    pub eps: Eps,
    pub res: Option<u32>,
    /// The season its name says.
    pub season: Option<u32>,
    pub fit: Fit,
    pub best: bool,
}

impl Ranked {
    pub fn badges(&self) -> Vec<String> {
        let mut b = Vec::new();
        if self.best {
            b.push("Best match".to_string());
        }
        if let Some(s) = self.season {
            b.push(format!("Season {s}"));
        }
        match self.eps {
            Eps::One(n) => b.push(format!("Episode {n}")),
            Eps::Range(x, y) => b.push(format!("Episodes {x}–{y}")),
            Eps::Batch => b.push("Batch".into()),
            Eps::Unknown => {}
        }
        if let Some(r) = self.res {
            b.push(if r == 2160 { "4K".into() } else { format!("{r}p") });
        }
        if self.hit.seeds == 0 {
            b.push("No seeders".into());
        }
        b
    }

    /// Shown faded: another episode, or nobody sharing it.
    pub fn dim(&self) -> bool {
        self.fit == Fit::Other || self.hit.seeds == 0
    }
}

/// 1080p first, then 720p, 4K, unknown, smaller.
fn res_order(r: Option<u32>) -> u8 {
    match r {
        Some(1080) => 0,
        Some(720) => 1,
        Some(2160) => 2,
        None => 3,
        Some(_) => 4,
    }
}

/// Best first: what fits the request (episode and season), then results with
/// seeders, then resolution, then the most seeders. The first one, when it
/// fits and has seeders, is the best match.
pub fn rank(hits: Vec<search::Hit>, episode: Option<u32>, season: Option<u32>) -> Vec<Ranked> {
    order(
        hits.into_iter()
            .map(|hit| {
                let eps = torrent_eps(&hit.name);
                let res = resolution(&hit.name);
                let s = season_in(&hit.name);
                Ranked { fit: season_fit(fit(eps, episode), s, season), eps, res, season: s, hit, best: false }
            })
            .collect(),
    )
}

/// Results for a film: each one is the film (numbers in a film's name, "Dune
/// 2", aren't episodes).
pub fn rank_film(hits: Vec<search::Hit>) -> Vec<Ranked> {
    order(
        hits.into_iter()
            .map(|hit| {
                let res = resolution(&hit.name);
                Ranked { fit: Fit::Exact, eps: Eps::Unknown, res, season: None, hit, best: false }
            })
            .collect(),
    )
}

fn order(mut v: Vec<Ranked>) -> Vec<Ranked> {
    v.sort_by(|a, b| {
        a.fit.cmp(&b.fit).then((a.hit.seeds == 0).cmp(&(b.hit.seeds == 0))).then(res_order(a.res).cmp(&res_order(b.res))).then(b.hit.seeds.cmp(&a.hit.seeds))
    });
    if let Some(first) = v.first_mut() {
        first.best = first.hit.seeds != 0 && matches!(first.fit, Fit::Exact | Fit::Contains);
    }
    v
}

/// The files to get from a torrent for one episode (for the whole show when
/// `episode` is None: its first episode, to play): that video alone, its
/// subtitles follow when the download starts. True when that is exactly one
/// file, so it can start without asking; otherwise the likely files stay
/// ticked for you to choose.
pub fn choose_episode(files: &[torrent::FileEntry], on: &mut [bool], episode: Option<u32>, season: Option<u32>) -> bool {
    let videos: Vec<usize> = files.iter().enumerate().filter(|(_, f)| crate::torrents::is_video(&f.path)).map(|(i, _)| i).collect();
    if videos.len() <= 1 {
        return videos.len() == 1;
    }
    let name = |i: usize| Path::new(&files[i].path).file_name().and_then(|s| s.to_str()).unwrap_or("");
    let number = |i: usize| Path::new(&files[i].path).file_stem().and_then(|s| s.to_str()).and_then(crate::library::episode_number);
    // A show's season (from TMDB): a file whose name says another season
    // isn't it (a pack of every season has an episode 5 in each).
    let in_season = |i: usize| season.is_none_or(|s| season_in(name(i)).is_none_or(|x| x == s));
    let target = episode.or_else(|| videos.iter().filter(|&&i| in_season(i)).filter_map(|&i| number(i)).min());
    let chosen: Vec<usize> = match target {
        Some(t) => videos.iter().copied().filter(|&i| number(i) == Some(t) && in_season(i)).collect(),
        None => vec![videos[0]],
    };
    for o in on.iter_mut() {
        *o = false;
    }
    for &i in &chosen {
        on[i] = true;
    }
    chosen.len() == 1
}

/// A whole season picked (from TMDB) in a pack of several: only that
/// season's videos stay ticked; a file that names no season stays as it was.
/// False, changing nothing, when no file names that season.
pub fn choose_season(files: &[torrent::FileEntry], on: &mut [bool], season: u32) -> bool {
    let name = |f: &torrent::FileEntry| Path::new(&f.path).file_name().and_then(|s| s.to_str()).unwrap_or("").to_string();
    let videos: Vec<usize> = files.iter().enumerate().filter(|(_, f)| crate::torrents::is_video(&f.path)).map(|(i, _)| i).collect();
    if !videos.iter().any(|&i| season_in(&name(&files[i])) == Some(season)) {
        return false;
    }
    for &i in &videos {
        if season_in(&name(&files[i])).is_some_and(|s| s != season) {
            on[i] = false;
        }
    }
    true
}

/// What to do once a torrent picked in Find has its details.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Intent {
    pub episode: Option<u32>,
    pub play: bool,
    /// Stream it: play it without keeping it (App::dl_pick_stream).
    pub stream: bool,
    /// The show's AniList id (its episode goes in its folder if you have it).
    pub anilist: Option<i64>,
    /// A show's season, from TMDB: in a pack of several seasons, the
    /// episode's file is the one of this season.
    pub season: Option<u32>,
}

/// The Discover tab's state.
#[derive(Default)]
pub struct Discover {
    /// Every show seen, by AniList id.
    pub shows: HashMap<i64, Show>,
    pub rows: Vec<(&'static str, Vec<i64>)>,
    pub loaded: Option<Instant>,
    pub loading: bool,
    pub error: Option<String>,
    /// The filter bar as set (its text is the search box's).
    pub filters: Filters,
    /// The search on screen (None: the rows).
    pub search: Option<Filters>,
    /// A page of results is on its way.
    pub searching: bool,
    pub results: Vec<i64>,
    /// Pages of results shown, and whether AniList has another.
    pub page: u32,
    pub more: bool,
    pub search_error: Option<String>,
    /// The year box holds something that isn't a year.
    pub year_bad: bool,
    /// Show pages asked for and not answered yet.
    pub pending: HashSet<i64>,
    pub page_error: Option<(i64, String)>,
}

impl Discover {
    /// The rows were never loaded, or are older than a quarter of an hour.
    pub fn needs_rows(&self) -> bool {
        !self.loading && self.loaded.is_none_or(|t| t.elapsed() > ROWS_FRESH)
    }

    fn take(&mut self, list: Option<&Value>) -> Vec<i64> {
        let mut ids = Vec::new();
        for m in list.and_then(Value::as_array).into_iter().flatten() {
            let Some(s) = Show::from_json(m) else { continue };
            if ids.contains(&s.id) {
                continue;
            }
            ids.push(s.id);
            match self.shows.get_mut(&s.id) {
                Some(old) => old.merge(s),
                None => {
                    self.shows.insert(s.id, s);
                }
            }
        }
        ids
    }

    /// Shows the results for these filters, or the rows when nothing is set;
    /// the request to send.
    pub fn search_for(&mut self, f: Filters) -> Option<Request> {
        self.search_error = None;
        self.page = 0;
        self.more = false;
        self.searching = !f.is_empty();
        self.search = (!f.is_empty()).then_some(f);
        // Results already shown stay (dimmed) until the new ones come.
        if self.search.is_none() {
            self.results.clear();
        }
        self.search.clone().map(|f| Request::Search(f, 1))
    }

    /// The results on screen are an earlier search's: the new one's first
    /// page is on its way.
    pub fn stale(&self) -> bool {
        self.searching && self.page == 0 && !self.results.is_empty()
    }

    /// The next page of results, or the page that failed once more. None
    /// while one is on its way or when AniList has no more.
    pub fn next_page(&mut self) -> Option<Request> {
        let f = self.search.clone()?;
        if self.searching || !(self.more || self.search_error.is_some()) {
            return None;
        }
        self.searching = true;
        self.search_error = None;
        Some(Request::Search(f, self.page + 1))
    }

    /// An answer from AniList. False for a search nobody waits for anymore.
    pub fn accept(&mut self, request: &Request, result: Result<Value, String>) -> bool {
        match request {
            Request::Rows => {
                self.loading = false;
                match result {
                    Ok(v) => {
                        let mut rows = Vec::new();
                        for (alias, title) in ROWS {
                            let ids = self.take(v.pointer(&format!("/data/{alias}/media")));
                            rows.push((title, ids));
                        }
                        self.rows = rows;
                        self.loaded = Some(Instant::now());
                        self.error = None;
                    }
                    Err(e) => self.error = Some(e),
                }
                true
            }
            Request::Search(f, page) => {
                // Another search, or a page already shown.
                if self.search.as_ref() != Some(f) || *page != self.page + 1 {
                    return false;
                }
                self.searching = false;
                match result {
                    Ok(v) => {
                        if *page == 1 {
                            self.results.clear();
                        }
                        for id in self.take(v.pointer("/data/Page/media")) {
                            if !self.results.contains(&id) {
                                self.results.push(id);
                            }
                        }
                        self.page = *page;
                        self.more = v.pointer("/data/Page/pageInfo/hasNextPage").and_then(Value::as_bool).unwrap_or(false);
                        self.search_error = None;
                    }
                    // Page 1: the earlier search's results go. A later page:
                    // what's shown stays. Try again asks for the page again.
                    Err(e) => {
                        if *page == 1 {
                            self.results.clear();
                        }
                        self.search_error = Some(e);
                    }
                }
                true
            }
            Request::Show(id) => {
                self.pending.remove(id);
                match result.map(|v| v.pointer("/data/Media").and_then(Show::from_json)) {
                    Ok(Some(s)) => {
                        match self.shows.get_mut(&s.id) {
                            Some(old) => old.merge(s),
                            None => {
                                self.shows.insert(s.id, s);
                            }
                        }
                        self.page_error = None;
                    }
                    Ok(None) => self.page_error = Some((*id, "AniList has no anime with that id.".into())),
                    Err(e) => self.page_error = Some((*id, e)),
                }
                true
            }
        }
    }
}

/// The torrent search window for one show (and episode), or one film.
pub struct Find {
    /// The show's title, for the window's heading.
    pub show: String,
    /// An anime's AniList id.
    pub anilist: Option<i64>,
    /// The chips above the results: a name each…
    pub titles: Vec<String>,
    /// …and the search it runs (the first is run first).
    pub queries: Vec<String>,
    pub episode: Option<u32>,
    /// The show's season (None: first or only).
    pub season: Option<u32>,
    /// From TMDB (a film or a show): `queries` is [by IMDb id, by name], or
    /// [by name] when TMDB has no IMDb id for it.
    pub tmdb: bool,
    /// A film: every result is the whole of it.
    pub film: bool,
    pub query: String,
    pub busy: bool,
    pub status: Option<(String, bool)>,
    pub hits: Vec<Ranked>,
    /// Bumped by every search, so an older answer is dropped.
    pub generation: u64,
}

impl Find {
    pub fn new(show: &Show, episode: Option<u32>) -> Find {
        let titles = show.search_titles();
        let queries: Vec<String> = titles.iter().map(|t| torrent_query(t, episode)).collect();
        let query = queries.first().cloned().unwrap_or_else(|| torrent_query(show.title(), episode));
        Find {
            show: show.title().to_string(),
            anilist: Some(show.id),
            titles,
            queries,
            episode,
            season: show.season(),
            tmdb: false,
            film: false,
            query,
            busy: false,
            status: None,
            hits: Vec::new(),
            generation: 0,
        }
    }

    /// Find for a film, a show's season or one of its episodes, from TMDB.
    /// `by_imdb`: the plugin it starts with finds by IMDb id.
    pub fn for_title(t: &crate::tmdb::Title, season: Option<u32>, episode: Option<u32>, by_imdb: bool) -> Find {
        let (by_id, by_name) = t.searches(season, episode);
        let (titles, queries) = match by_id {
            Some(id) => (vec!["By IMDb id".to_string(), t.name.clone()], vec![id, by_name]),
            None => (vec![t.name.clone()], vec![by_name]),
        };
        let film = t.id.kind == crate::tmdb::Kind::Movie;
        let mut f = Find {
            show: t.name.clone(),
            anilist: None,
            titles,
            queries,
            episode: episode.filter(|_| !film),
            season: season.filter(|_| !film),
            tmdb: true,
            film,
            query: String::new(),
            busy: false,
            status: None,
            hits: Vec::new(),
            generation: 0,
        };
        f.query = f.query_for(by_imdb).unwrap_or_default();
        f
    }

    /// A film's or a show's search for a plugin that finds by IMDb id or by
    /// name; None for an anime's (its names suit both).
    pub fn query_for(&self, by_imdb: bool) -> Option<String> {
        if !self.tmdb {
            return None;
        }
        let i = if by_imdb { 0 } else { self.queries.len().saturating_sub(1) };
        self.queries.get(i).cloned()
    }

    pub fn subtitle(&self) -> String {
        match (self.film, self.tmdb, self.season, self.episode) {
            (true, ..) => "Film".into(),
            (_, true, Some(s), Some(e)) => format!("Season {s}, episode {e}"),
            (_, true, Some(s), None) => format!("Season {s}"),
            (_, _, _, Some(e)) => format!("Episode {e}"),
            _ => "Whole show".into(),
        }
    }

    /// A search came back (dropped when a newer one started since).
    pub fn done(&mut self, generation: u64, r: anyhow::Result<Vec<search::Hit>>) {
        if generation != self.generation {
            return;
        }
        self.busy = false;
        match r {
            Ok(hits) => {
                self.hits = if self.film { rank_film(hits) } else { rank(hits, self.episode, self.season) };
                self.hits.truncate(60);
                let fitting = self.hits.iter().filter(|h| h.fit != Fit::Other).count();
                self.status = Some((
                    match (self.hits.len(), fitting) {
                        (0, _) => "Nothing found. Try another name above, or fewer words.".into(),
                        (n, f) if f == n => format!("{n} result{}, best first", if n == 1 { "" } else { "s" }),
                        (n, f) => format!("{n} results, best first ({} for other episodes or seasons, faded)", n - f),
                    },
                    false,
                ));
            }
            Err(e) => {
                self.hits.clear();
                self.status = Some((format!("The search didn’t work: {e:#}"), true));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(name: &str, seeds: i64) -> search::Hit {
        search::Hit { name: name.into(), link: format!("magnet:?xt=urn:btih:{name}"), size: String::new(), bytes: 0, seeds, leech: 0, date: -1, page: String::new() }
    }

    /// The shape AniList answered with on 2026-11-29 (Frieren's page, trimmed).
    fn frieren() -> Value {
        json!({
            "id": 154587,
            "title": { "romaji": "Sousou no Frieren", "english": "Frieren: Beyond Journey’s End", "native": "葬送のフリーレン" },
            "synonyms": ["Frieren at the Funeral", "장송의 프리렌", "Frieren - Oltre la Fine del Viaggio", "คำอธิษฐานในวันที่จากลา Frieren"],
            "format": "TV", "status": "FINISHED", "episodes": 28, "season": "FALL", "seasonYear": 2023, "averageScore": 89,
            "genres": ["Adventure", "Drama", "Fantasy"],
            "coverImage": { "large": "https://s4.anilist.co/file/anilistcdn/media/anime/cover/medium/x.jpg", "color": "#d6f1f1" },
            "nextAiringEpisode": null,
            "duration": 24, "bannerImage": "https://s4.anilist.co/file/anilistcdn/media/anime/banner/x.jpg",
            "description": "The adventure is over but life goes on for an elf mage.<br><br>(Source: Crunchyroll)",
            "studios": { "nodes": [{ "name": "MADHOUSE" }] },
            "streamingEpisodes": [
                { "title": "Episode 1 - The Journey's End", "thumbnail": "https://img1.ak.crunchyroll.com/a.jpg" },
                { "title": "Episode 2 - It Didn't Have to Be Magic...", "thumbnail": "https://img1.ak.crunchyroll.com/b.jpg" }
            ]
        })
    }

    #[test]
    fn queries_are_well_formed() {
        // 2026-11-29: fall 2026 now, winter 2027 next.
        let (q, vars) = query(&Request::Rows, 1_796_000_000);
        assert_eq!((vars["s"].as_str(), vars["y"].as_i64(), vars["ns"].as_str(), vars["ny"].as_i64()), (Some("FALL"), Some(2026), Some("WINTER"), Some(2027)));
        let search = Request::Search(Filters { text: "frieren".into(), ..Filters::default() }, 1);
        for (q, _) in [(q, ()), (query(&search, 0).0, ()), (query(&Request::Show(1), 0).0, ())] {
            assert_eq!(q.matches('{').count(), q.matches('}').count(), "{q}");
            assert!(q.starts_with("query("), "{q}");
        }
        assert!(query(&Request::Rows, 0).0.contains("trending:Page(perPage:20){media(type:ANIME,sort:TRENDING_DESC,isAdult:false){...F}}"));
        assert_eq!(seasons(2026, 3), (("WINTER", 2026), ("SPRING", 2026)));
        assert_eq!(seasons(2026, 7), (("SUMMER", 2026), ("FALL", 2026)));
    }

    #[test]
    fn reads_a_show() {
        let s = Show::from_json(&frieren()).unwrap();
        assert_eq!((s.id, s.title(), s.other_title()), (154587, "Frieren: Beyond Journey’s End", "Sousou no Frieren"));
        assert_eq!(s.aired(), 28);
        assert_eq!(s.card_sub(), "TV · 28 eps · 89%");
        assert_eq!(s.facts(), "TV · Fall 2023 · 28 episodes · 24 min · 89% · MADHOUSE");
        assert_eq!(s.description, "The adventure is over but life goes on for an elf mage.\n\n(Source: Crunchyroll)");
        assert_eq!(s.episode_info.get(&2).map(|e| e.0.as_str()), Some("It Didn't Have to Be Magic..."));
        assert!(s.full);
        // Romaji first, English, then Latin synonyms only (two at most).
        assert_eq!(s.search_titles(), ["Sousou no Frieren", "Frieren: Beyond Journey’s End", "Frieren at the Funeral", "Frieren - Oltre la Fine del Viaggio"]);
    }

    #[test]
    fn airing_shows() {
        let mut m = frieren();
        m["status"] = json!("RELEASING");
        m["episodes"] = json!(null);
        m["nextAiringEpisode"] = json!({ "episode": 6, "airingAt": 1_000_000 + 3 * 86_400 + 60 });
        let s = Show::from_json(&m).unwrap();
        assert_eq!(s.aired(), 5);
        assert_eq!(s.card_sub(), "TV · Airing · 89%");
        assert_eq!(s.airing_text(1_000_000), "Episode 6 airs in 3 days");
        assert_eq!(s.airing_text(1_000_000 + 3 * 86_400 - 2 * 3_600 + 60), "Episode 6 airs in 2 hours");
        assert_eq!(s.airing_text(2_000_000), "Episode 6 is out");
    }

    #[test]
    fn a_row_keeps_the_page_fields() {
        let mut full = Show::from_json(&frieren()).unwrap();
        let mut light = frieren();
        for k in ["description", "bannerImage", "streamingEpisodes", "duration", "studios"] {
            light.as_object_mut().unwrap().remove(k);
        }
        light["averageScore"] = json!(90);
        full.merge(Show::from_json(&light).unwrap());
        assert!(full.full && !full.description.is_empty() && full.episode_info.len() == 2);
        assert_eq!(full.score, Some(90));
    }

    #[test]
    fn rows_and_searches() {
        let mut d = Discover::default();
        assert!(d.needs_rows());
        d.loading = true;
        assert!(!d.needs_rows());
        let v = json!({ "data": { "trending": { "media": [frieren(), frieren()] }, "season": { "media": [] } } });
        assert!(d.accept(&Request::Rows, Ok(v)));
        assert_eq!(d.rows.len(), 5);
        assert_eq!(d.rows[0], ("Trending now", vec![154587]));
        assert!(!d.needs_rows());
        // An older search's answer is dropped.
        let text = |t: &str| Filters { text: t.into(), ..Filters::default() };
        assert!(d.search_for(text("old")).is_some());
        assert_eq!(d.search_for(text("new")), Some(Request::Search(text("new"), 1)));
        assert!(!d.accept(&Request::Search(text("old"), 1), Ok(json!({}))));
        assert!(d.searching);
        assert!(d.accept(&Request::Search(text("new"), 1), Err("Couldn't reach AniList".into())));
        assert_eq!(d.search_error.as_deref(), Some("Couldn't reach AniList"));
        // Try again asks for the same page.
        assert_eq!(d.next_page(), Some(Request::Search(text("new"), 1)));
        // Nothing set: back to the rows.
        assert_eq!(d.search_for(text("  ")), None);
        assert!(d.search.is_none() && !d.searching);
    }

    /// Every variable sent is declared and used, and only those.
    fn variables_match(q: &str, vars: &Value) {
        let names: Vec<&String> = vars.as_object().unwrap().keys().collect();
        for n in &names {
            assert!(q.contains(&format!("${n}:")), "{n} not declared: {q}");
            assert!(q.contains(&format!(":${n},")) || q.contains(&format!(":${n})")), "{n} not used: {q}");
        }
        assert_eq!(q.matches(":$").count(), names.len(), "{q}");
        assert_eq!(q.matches('{').count(), q.matches('}').count(), "{q}");
    }

    #[test]
    fn search_queries() {
        // Text only: best match, nothing else declared.
        let f = Filters { text: " frieren ".into(), ..Filters::default() };
        let (q, vars) = query(&Request::Search(f, 1), 0);
        variables_match(&q, &vars);
        assert_eq!(vars, json!({ "p": 1, "q": "frieren", "sort": ["SEARCH_MATCH"] }));
        assert!(q.starts_with("query($p:Int,$q:String,$sort:[MediaSort]){Page(page:$p,perPage:30){pageInfo{hasNextPage} media(type:ANIME,search:$q,sort:$sort,isAdult:false){"), "{q}");
        // Filters without text, page 3: most popular.
        let mut f = Filters { year: Some(2025), format: 1, status: 1, ..Filters::default() };
        f.toggle_genre(5);
        f.toggle_genre(0);
        let (q, vars) = query(&Request::Search(f, 3), 0);
        variables_match(&q, &vars);
        assert_eq!(
            vars,
            json!({ "p": 3, "g": ["Action", "Fantasy"], "y": 2025, "f": ["TV"], "st": "RELEASING", "sort": ["POPULARITY_DESC"] })
        );
        assert!(q.contains("media(type:ANIME,genre_in:$g,seasonYear:$y,format_in:$f,status:$st,sort:$sort,isAdult:false)"), "{q}");
        assert!(!q.contains("$q") && !q.contains("$s:"), "{q}");
        // A season alone, and a sort picked with text.
        let f = Filters { text: "x".into(), season: 4, sort: 3, ..Filters::default() };
        let (q, vars) = query(&Request::Search(f, 0), 0);
        variables_match(&q, &vars);
        assert_eq!(vars, json!({ "p": 1, "q": "x", "s": "FALL", "sort": ["SCORE_DESC"] }));
        // Out-of-range indexes count as "any".
        let f = Filters { season: 9, format: 99, status: 6, sort: 6, ..Filters::default() };
        assert!(f.is_empty());
        assert_eq!(query(&Request::Search(f, 1), 0).1, json!({ "p": 1, "sort": ["POPULARITY_DESC"] }));
    }

    #[test]
    fn filter_labels() {
        let mut f = Filters::default();
        assert!(f.is_empty() && !f.filtered());
        assert_eq!((f.genres_label(), f.summary()), (String::new(), "All anime".to_string()));
        f.toggle_genre(13);
        assert_eq!(f.genres_label(), "Sci-Fi");
        f.toggle_genre(12);
        assert_eq!(f.genres, ["Romance", "Sci-Fi"]);
        assert_eq!(f.genres_label(), "Romance, Sci-Fi");
        f.toggle_genre(0);
        assert_eq!(f.genres_label(), "Action + 2 more");
        f.toggle_genre(12);
        f.toggle_genre(99);
        assert_eq!(f.genres, ["Action", "Sci-Fi"]);
        f.text = "gundam".into();
        f.season = 2;
        f.year = Some(2025);
        f.format = 2;
        f.status = 2;
        assert_eq!(f.summary(), "“gundam” · Action · Sci-Fi · Spring 2025 · Movie · Finished");
        assert!(f.filtered());
        f.clear();
        assert_eq!(f, Filters { text: "gundam".into(), ..Filters::default() });
        assert!(!f.filtered() && !f.is_empty());
        // A sort alone lists all anime that way.
        let f = Filters { sort: 3, ..Filters::default() };
        assert!(!f.is_empty() && f.filtered());
        assert_eq!((f.summary(), f.sort_value()), ("All anime".to_string(), "SCORE_DESC"));
        let f = Filters { year: Some(1999), ..Filters::default() };
        assert_eq!(f.summary(), "1999");
        assert_eq!(year_text(""), YearText::Any);
        assert_eq!(year_text(" 2024 "), YearText::Year(2024));
        assert_eq!(year_text("202"), YearText::Typing);
        assert_eq!(year_text("1899"), YearText::Bad);
        assert_eq!(year_text("20245"), YearText::Bad);
        assert_eq!(year_text("2024a"), YearText::Bad);
        assert_eq!(GENRES.len(), 18);
        assert!(!GENRES.contains(&"Hentai"));
    }

    #[test]
    fn search_pages() {
        let show = |id: i64| {
            let mut m = frieren();
            m["id"] = json!(id);
            m
        };
        let answer = |ids: &[i64], more: bool| json!({ "data": { "Page": { "pageInfo": { "hasNextPage": more }, "media": ids.iter().map(|&i| show(i)).collect::<Vec<_>>() } } });
        let mut d = Discover::default();
        let f = Filters { genres: vec!["Fantasy"], ..Filters::default() };
        assert_eq!(d.search_for(f.clone()), Some(Request::Search(f.clone(), 1)));
        // Nothing more to ask for while page 1 is on its way.
        assert_eq!(d.next_page(), None);
        assert!(d.accept(&Request::Search(f.clone(), 1), Ok(answer(&[1, 2], true))));
        assert_eq!((d.results.clone(), d.page, d.more, d.searching), (vec![1, 2], 1, true, false));
        assert_eq!(d.next_page(), Some(Request::Search(f.clone(), 2)));
        assert_eq!(d.next_page(), None);
        // Page 2 adds to the list; a show already there isn't repeated.
        assert!(d.accept(&Request::Search(f.clone(), 2), Ok(answer(&[2, 3], true))));
        assert_eq!((d.results.clone(), d.page), (vec![1, 2, 3], 2));
        // The same page again (sent twice) is dropped.
        assert!(!d.accept(&Request::Search(f.clone(), 2), Ok(answer(&[9], true))));
        // A failed page keeps what's shown; Try again asks for it again.
        assert_eq!(d.next_page(), Some(Request::Search(f.clone(), 3)));
        assert!(d.accept(&Request::Search(f.clone(), 3), Err("Couldn't reach AniList".into())));
        assert_eq!((d.results.len(), d.page, d.search_error.is_some()), (3, 2, true));
        assert_eq!(d.next_page(), Some(Request::Search(f.clone(), 3)));
        assert!(d.accept(&Request::Search(f.clone(), 3), Ok(answer(&[4], false))));
        assert_eq!((d.results.len(), d.page, d.more), (4, 3, false));
        // The last page: no more to ask for.
        assert_eq!(d.next_page(), None);
        // A new search starts over at page 1; the old results stay, dimmed,
        // until its answer replaces them.
        let g = Filters { genres: vec!["Comedy"], ..Filters::default() };
        assert_eq!(d.search_for(g.clone()), Some(Request::Search(g.clone(), 1)));
        assert_eq!((d.results.len(), d.page, d.stale()), (4, 0, true));
        assert!(!d.accept(&Request::Search(f, 4), Ok(answer(&[5], false))));
        assert!(d.accept(&Request::Search(g.clone(), 1), Ok(answer(&[7, 8], false))));
        assert_eq!((d.results.clone(), d.stale()), (vec![7, 8], false));
        // A failed first page doesn't leave another search's results up.
        let h = Filters { genres: vec!["Drama"], ..Filters::default() };
        assert!(d.search_for(h.clone()).is_some());
        assert!(d.accept(&Request::Search(h, 1), Err("Couldn't reach AniList".into())));
        assert!(d.results.is_empty() && !d.stale());
    }

    #[test]
    fn torrent_queries() {
        assert_eq!(torrent_query("Sousou no Frieren", Some(5)), "Sousou no Frieren 05");
        assert_eq!(torrent_query("Frieren: Beyond Journey’s End", None), "Frieren: Beyond Journey's End");
        assert_eq!(torrent_query("Oshi no Ko (2nd Season)", Some(112)), "Oshi no Ko 2nd Season 112");
        assert_eq!(torrent_query("Show -Special- \"Quoted\"", Some(1)), "Show Special- Quoted 01");
    }

    #[test]
    fn reads_torrent_names() {
        assert_eq!(torrent_eps("[SubsPlease] Sousou no Frieren - 05 (1080p) [ABCD1234].mkv"), Eps::One(5));
        assert_eq!(torrent_eps("[Erai-raws] Sousou no Frieren - 05v2 [1080p][Multiple Subtitle]"), Eps::One(5));
        assert_eq!(torrent_eps("Sousou.no.Frieren.S01E05.1080p.WEB.H264"), Eps::One(5));
        assert_eq!(torrent_eps("[Judas] Sousou no Frieren (Season 1) [1080p][HEVC x265 10bit][Multi-Subs] (Batch)"), Eps::Batch);
        assert_eq!(torrent_eps("[Group] Sousou no Frieren S01 [1080p]"), Eps::Batch);
        assert_eq!(torrent_eps("[Group] Sousou no Frieren - 01-28 [1080p] [Dual Audio]"), Eps::Range(1, 28));
        assert_eq!(torrent_eps("[Group] Sousou no Frieren (01 ~ 12) [BD 1080p]"), Eps::Range(1, 12));
        assert_eq!(torrent_eps("Sousou no Frieren S01E01-E28 1080p"), Eps::Range(1, 28));
        assert_eq!(torrent_eps("[Group] Show [2023-10-06] [1080p]"), Eps::Unknown);
        assert_eq!(torrent_eps("[Group] Show 2019-2020 Complete"), Eps::Batch);
        assert_eq!(torrent_eps("[Group] Show H.264-10bit AAC2.0"), Eps::Unknown);
        assert_eq!(resolution("[SubsPlease] Show - 05 (1080p) [ABCD1234]"), Some(1080));
        assert_eq!(resolution("Show 4K HDR"), Some(2160));
        assert_eq!(resolution("Show [1920x1080 x265]"), Some(1080));
        assert_eq!(resolution("Show 10800p"), None);
    }

    #[test]
    fn best_first() {
        let hits = vec![
            hit("[A] Show - 04 (1080p)", 900),
            hit("[B] Show - 05 (720p)", 400),
            hit("[C] Show - 05 (1080p)", 120),
            hit("[D] Show - 01-12 (1080p) [Batch]", 50),
            hit("[E] Show - 05 (1080p)", 0),
            hit("[F] Show something", 10),
        ];
        let r = rank(hits.clone(), Some(5), None);
        let names: Vec<&str> = r.iter().map(|h| &h.hit.name[..3]).collect();
        assert_eq!(names, ["[C]", "[B]", "[E]", "[D]", "[F]", "[A]"]);
        assert!(r[0].best && !r[1].best);
        assert_eq!(r[0].badges(), ["Best match", "Episode 5", "1080p"]);
        assert!(r[2].dim() && r[5].dim() && !r[3].dim());
        assert_eq!(r[3].badges(), ["Episodes 1–12", "1080p"]);
        // The whole show: batches first.
        let r = rank(hits, None, None);
        assert_eq!(&r[0].hit.name[..3], "[D]");
        assert!(r[0].best);
        // Nothing fitting with seeders: no best match.
        let r = rank(vec![hit("[X] Show - 07", 30)], Some(5), None);
        assert!(!r[0].best && r[0].dim());
    }

    #[test]
    fn chooses_the_episode_in_a_batch() {
        let f = |i: usize, p: &str| torrent::FileEntry { index: i, path: p.into(), len: 1 };
        let files = vec![
            f(0, "Show S1/[G] Show - 01 (1080p).mkv"),
            f(1, "Show S1/[G] Show - 02 (1080p).mkv"),
            f(2, "Show S1/[G] Show - 03 (1080p).mkv"),
            f(3, "Show S1/[G] Show - 02 (1080p).ass"),
        ];
        let mut on = vec![true; 4];
        assert!(choose_episode(&files, &mut on, Some(2), None));
        assert_eq!(on, [false, true, false, false]);
        // The whole show, to play: its first episode.
        assert!(choose_episode(&files, &mut on, None, None));
        assert_eq!(on, [true, false, false, false]);
        // Not in it: nothing ticked, you choose.
        assert!(!choose_episode(&files, &mut on, Some(9), None));
        assert_eq!(on, [false; 4]);
        // One video: nothing to choose.
        let mut on = vec![true];
        assert!(choose_episode(&files[..1], &mut on, Some(7), None));
        // A pack of every season (a show from TMDB): the season's episode.
        // A file that names no season may be it.
        let pack = vec![
            f(0, "Show S01-S02/Season 1/Show.S01E05.1080p.mkv"),
            f(1, "Show S01-S02/Season 2/Show.S02E05.1080p.mkv"),
            f(2, "Show S01-S02/Season 2/Show.S02E06.1080p.mkv"),
        ];
        let mut on = vec![true; 3];
        assert!(choose_episode(&pack, &mut on, Some(5), Some(2)));
        assert_eq!(on, [false, true, false]);
        assert!(choose_episode(&pack, &mut on, None, Some(2)), "the season's first episode, to play");
        assert_eq!(on, [false, true, false]);
        assert!(!choose_episode(&pack, &mut on, Some(5), None), "no season: both episode 5s stay for you to choose");
        let plain = vec![f(0, "Show/Show - 05.mkv"), f(1, "Show/Show - 06.mkv")];
        let mut on = vec![true; 2];
        assert!(choose_episode(&plain, &mut on, Some(5), Some(2)));
        // A whole season to download from that pack: its files, and a file
        // naming no season (an extra, say) as it was.
        let mut pack = pack;
        pack.push(f(3, "Show S01-S02/Extras/Behind the scenes.mkv"));
        let mut on = vec![true, true, true, false];
        assert!(choose_season(&pack, &mut on, 2));
        assert_eq!(on, [false, true, true, false]);
        let mut on = vec![true; 4];
        assert!(!choose_season(&pack, &mut on, 3), "no file of season 3: all as they were");
        assert_eq!(on, [true; 4]);
        assert!(!choose_season(&plain, &mut [true, true], 1));
    }

    #[test]
    fn find_for_films_and_shows() {
        let show = crate::tmdb::Title {
            id: crate::tmdb::Id { kind: crate::tmdb::Kind::Tv, id: 1396 },
            name: "Demo Show".into(),
            date: "2008-01-20".into(),
            imdb: "tt0903747".into(),
            full: true,
            ..Default::default()
        };
        let f = Find::for_title(&show, Some(1), Some(5), true);
        assert_eq!((f.query.as_str(), f.subtitle(), f.titles.len()), ("tt0903747 S01E05", "Season 1, episode 5".to_string(), 2));
        assert_eq!(f.query_for(false).as_deref(), Some("Demo Show S01E05"));
        let f = Find::for_title(&show, Some(2), None, false);
        assert_eq!((f.query.as_str(), f.subtitle()), ("Demo Show S02", "Season 2".to_string()));
        // TMDB has no IMDb id for it: by name for every plugin.
        let mut no_id = show.clone();
        no_id.imdb.clear();
        let f = Find::for_title(&no_id, Some(1), Some(1), true);
        assert_eq!((f.query.as_str(), f.titles.len()), ("Demo Show S01E01", 1));
        let film = crate::tmdb::Title {
            id: crate::tmdb::Id { kind: crate::tmdb::Kind::Movie, id: 11 },
            name: "Demo Film".into(),
            date: "1977-05-25".into(),
            imdb: "tt0076759".into(),
            ..Default::default()
        };
        let mut f = Find::for_title(&film, Some(1), Some(3), true);
        assert_eq!((f.query.as_str(), f.subtitle(), f.season, f.episode), ("tt0076759", "Film".to_string(), None, None));
        // Every result is the film: none is faded as "another episode".
        f.generation = 1;
        f.done(1, Ok(vec![hit("Demo Film 2 (1977) 720p", 5), hit("Demo.Film.1977.1080p.BluRay", 40), hit("Demo Film 1977 2160p", 0)]));
        assert_eq!(f.hits[0].hit.name, "Demo.Film.1977.1080p.BluRay");
        assert!(f.hits[0].best && f.hits.iter().all(|h| h.fit == Fit::Exact));
        assert_eq!(f.hits[1].badges(), ["720p"]);
        // An anime's Find keeps its query whatever the plugin.
        let anime = Find::new(&Show::from_json(&frieren()).unwrap(), Some(5));
        assert_eq!(anime.query_for(true), None);
    }

    #[test]
    fn find_window() {
        let s = Show::from_json(&frieren()).unwrap();
        let mut f = Find::new(&s, Some(5));
        assert_eq!((f.query.as_str(), f.subtitle()), ("Sousou no Frieren 05", "Episode 5".to_string()));
        f.generation = 2;
        f.busy = true;
        f.done(1, Ok(vec![hit("[A] Sousou no Frieren - 05 (1080p)", 9)]));
        assert!(f.busy && f.hits.is_empty(), "an older search's answer");
        f.done(2, Ok(vec![hit("[A] Sousou no Frieren - 05 (1080p)", 9), hit("[B] Sousou no Frieren - 06 (1080p)", 9)]));
        assert!(!f.busy);
        assert_eq!(f.status.as_ref().unwrap().0, "2 results, best first (1 for other episodes or seasons, faded)");
    }

    #[test]
    fn seasons_in_names_and_titles() {
        assert_eq!(season_in("[SubsPlease] Sousou no Frieren S2 - 05 (1080p) [6AAEC79A].mkv"), Some(2));
        assert_eq!(season_in("[Erai-raws] Sousou no Frieren 2nd Season - 05 [1080p CR WEB-DL AVC AAC]"), Some(2));
        assert_eq!(season_in("[Yameii] Frieren: Beyond Journey's End - S02E05 [English Dub]"), Some(2));
        assert_eq!(season_in("[Judas] Sousou no Frieren (Season 1) [1080p] (Batch)"), Some(1));
        assert_eq!(season_in("[ASW] Sousou no Frieren - 05 [1080p HEVC x265 10Bit][AAC]"), None);
        assert_eq!(season_in("Shingeki no Kyojin: The Final Season"), None);
        assert_eq!(season_in("[Group] Show [A1S2B3C4]"), None);
        assert_eq!(strip_season("Sousou no Frieren 2nd Season"), "Sousou no Frieren");
        assert_eq!(strip_season("Frieren: Beyond Journey’s End Season 2"), "Frieren: Beyond Journey’s End");
        assert_eq!(strip_season("Oshi no Ko"), "Oshi no Ko");
        assert!(wide_script("[北宇治字幕组] 葬送的芙莉莲 / Sousou no Frieren [05]") && wide_script("フリーレン") && !wide_script("Sousou no Frieren"));
    }

    /// The live search for episode 5 of the first season (2026-11-29): the
    /// second season's episode 5 had more seeders and came first.
    #[test]
    fn the_right_season_first() {
        let hits = vec![
            hit("[SubsPlease] Sousou no Frieren S2 - 05 (1080p) [6AAEC79A].mkv", 443),
            hit("[Erai-raws] Sousou no Frieren 2nd Season - 05 [1080p CR WEB-DL AVC AAC][MultiSub][42940134]", 175),
            hit("[Yameii] Frieren: Beyond Journey's End - S02E05 [English Dub] [CR WEB-DL 1080p H264 AAC]", 59),
            hit("[ASW] Sousou no Frieren - 05 [1080p HEVC x265 10Bit][AAC]", 26),
            hit("[Erai-raws] Sousou no Frieren - 05 [1080p][Multiple Subtitle][ENG][POR-BR]", 18),
        ];
        let first = rank(hits.clone(), Some(5), None);
        assert_eq!(&first[0].hit.name[..5], "[ASW]");
        assert!(first[0].best && first[1].fit == Fit::Exact);
        assert!(first[2..].iter().all(|h| h.fit == Fit::Other && h.dim()));
        assert_eq!(first[4].badges(), ["Season 2", "Episode 5", "1080p"]);
        // The second season's page: its releases first, the others after.
        let second = rank(hits, Some(5), Some(2));
        let names: Vec<&str> = second.iter().map(|h| &h.hit.name[..5]).collect();
        assert_eq!(names, ["[Subs", "[Erai", "[Yame", "[ASW]", "[Erai"]);
        assert!(second[0].best && second[3].fit == Fit::Unknown);
        // A sequel searches without its season words first.
        let mut m = frieren();
        m["title"] = json!({ "romaji": "Sousou no Frieren 2nd Season", "english": "Frieren: Beyond Journey’s End Season 2", "native": "" });
        m["synonyms"] = json!([]);
        let s = Show::from_json(&m).unwrap();
        assert_eq!(s.season(), Some(2));
        assert_eq!(s.search_titles(), ["Sousou no Frieren", "Sousou no Frieren 2nd Season", "Frieren: Beyond Journey’s End Season 2"]);
        let f = Find::new(&s, Some(5));
        assert_eq!((f.query.as_str(), f.season), ("Sousou no Frieren 05", Some(2)));
    }
}
