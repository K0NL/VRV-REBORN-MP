//! Online show metadata from AniList (graphql.anilist.co): titles, cover,
//! banner, description, genres, year, score, total episodes, and per-episode
//! titles/thumbnails where AniList has them (its `streamingEpisodes`).
//!
//! Privacy: the only thing sent is a show name to search for (or an AniList
//! id). No paths, files or watch history. Off switch in Settings.
//!
//! Stored in %APPDATA%\VRV-REBORN\metadata.json; images are cached once in
//! %APPDATA%\VRV-REBORN\meta\<anilist id>\ (ShowMeta holds "<id>/<file>").
use std::collections::{BTreeMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const API: &str = "https://graphql.anilist.co";
/// AniList reports X-RateLimit-Limit: 30/min (checked 2026-11-28): stay under it.
const MIN_GAP: Duration = Duration::from_millis(2200);
const MEDIA_FIELDS: &str = "id idMal title{romaji english native} format seasonYear episodes averageScore genres \
    coverImage{extraLarge large color} bannerImage description(asHtml:false) streamingEpisodes{title thumbnail} \
    airingSchedule(perPage:50){nodes{episode airingAt}}";
const KITSU: &str = "https://kitsu.io/api/edge";
/// Kitsu publishes no hard limit; keep requests well apart anyway.
const KITSU_GAP: Duration = Duration::from_millis(400);
/// Kitsu pages hold at most 20 episodes; long shows stop after this many pages.
const KITSU_MAX_PAGES: usize = 15;

/// Per-episode details from Kitsu (synopsis, Japanese title, air date,
/// length) and AniList's airing schedule.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EpisodeInfo {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub title_ja: String,
    /// YYYY-MM-DD
    #[serde(default)]
    pub aired: String,
    #[serde(default)]
    pub length_min: Option<u32>,
    #[serde(default)]
    pub synopsis: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ShowMeta {
    pub id: Option<i64>,
    /// What was searched for (auto matches) — shown in "Fix match".
    pub query: String,
    /// Chosen by you in "Fix match": never replaced automatically.
    pub manual: bool,
    pub fetched: u64,
    /// Searched but nothing found (retried after a day or on Refresh).
    pub not_found: bool,
    pub title: String,
    pub romaji: String,
    pub description: String,
    pub genres: Vec<String>,
    pub year: Option<i64>,
    pub format: String,
    pub episodes: Option<i64>,
    pub score: Option<i64>,
    pub color: Option<String>,
    pub cover: Option<String>,
    pub banner: Option<String>,
    /// Episode number -> title / cached thumbnail file name.
    #[serde(default)]
    pub episode_titles: BTreeMap<u32, String>,
    #[serde(default)]
    pub episode_thumbs: BTreeMap<u32, String>,
    /// Episode number -> details (Kitsu + AniList schedule).
    #[serde(default)]
    pub episode_info: BTreeMap<u32, EpisodeInfo>,
    /// Episode details were looked up (older metadata.json files lack them).
    #[serde(default)]
    pub details_checked: bool,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct MetaStore {
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub shows: BTreeMap<String, ShowMeta>,
    #[serde(skip)]
    path: PathBuf,
    #[serde(skip)]
    pub cache_dir: PathBuf,
    #[serde(skip)]
    pending: HashSet<String>,
}

fn yes() -> bool {
    true
}

pub enum Job {
    /// Auto-match a show by name.
    Lookup { key: String, query: String },
    /// Load a specific AniList id for a show (Fix match / Refresh of a match).
    Fetch { key: String, id: i64, manual: bool, query: String },
    /// Search for the Fix match dialog.
    Search { query: String },
    /// The Discover tab: its rows, a search, or a show's page.
    Discover { request: crate::discover::Request },
}

pub enum MetaEvent {
    Updated { key: String, meta: ShowMeta },
    SearchResults { query: String, results: Vec<Value> },
    Failed { key: Option<String>, error: String },
    Discover { request: crate::discover::Request, result: Result<Value, String> },
}

impl MetaStore {
    pub fn load(data_dir: &Path) -> Self {
        let path = data_dir.join("metadata.json");
        let mut s: MetaStore = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_else(|| MetaStore { enabled: true, ..Default::default() });
        s.path = path;
        s.cache_dir = data_dir.join("meta");
        s
    }

    pub fn save(&self) {
        if let Ok(json) = serde_json::to_vec_pretty(self) {
            let tmp = self.path.with_extension("json.tmp");
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(&tmp, &self.path);
            }
        }
    }

    /// Queue lookups for shows that have no metadata yet (or whose last
    /// search found nothing more than a day ago).
    pub fn queue_missing(&mut self, shows: &[(String, String)], jobs: &Sender<Job>) -> usize {
        if !self.enabled {
            return 0;
        }
        let now = crate::library::now();
        let mut n = 0;
        for (key, query) in shows {
            if self.pending.contains(key) {
                continue;
            }
            let job = match self.shows.get(key) {
                None if !query.trim().is_empty() => Some(Job::Lookup { key: key.clone(), query: query.clone() }),
                Some(m) if m.not_found && !m.manual && now.saturating_sub(m.fetched) > 86_400 && !query.trim().is_empty() => {
                    Some(Job::Lookup { key: key.clone(), query: query.clone() })
                }
                // Matched before episode details existed: load them once.
                Some(m) if m.id.is_some() && !m.details_checked => {
                    Some(Job::Fetch { key: key.clone(), id: m.id.unwrap(), manual: m.manual, query: m.query.clone() })
                }
                _ => None,
            };
            if let Some(job) = job {
                self.pending.insert(key.clone());
                let _ = jobs.send(job);
                n += 1;
            }
        }
        n
    }

    /// Re-fetch everything: matched shows by id (keeps your Fix match choices),
    /// unmatched ones by name.
    pub fn refresh_all(&mut self, shows: &[(String, String)], jobs: &Sender<Job>) {
        for (key, query) in shows {
            if self.pending.contains(key) {
                continue;
            }
            self.pending.insert(key.clone());
            match self.shows.get(key) {
                Some(m) if m.id.is_some() => {
                    let _ = jobs.send(Job::Fetch { key: key.clone(), id: m.id.unwrap(), manual: m.manual, query: m.query.clone() });
                }
                _ => {
                    let _ = jobs.send(Job::Lookup { key: key.clone(), query: query.clone() });
                }
            }
        }
    }

    pub fn accept(&mut self, key: &str, meta: ShowMeta) {
        self.pending.remove(key);
        self.shows.insert(key.to_string(), meta);
        self.save();
    }

    pub fn done(&mut self, key: &str) {
        self.pending.remove(key);
    }

    pub fn busy(&self) -> usize {
        self.pending.len()
    }
}

/// The background worker: one request at a time, paced for AniList's limit.
pub fn spawn_worker(cache_dir: PathBuf, notify: impl Fn(MetaEvent) + Send + 'static) -> Sender<Job> {
    let (tx, rx): (Sender<Job>, Receiver<Job>) = channel();
    std::thread::Builder::new()
        .name("vrv-metadata".into())
        .spawn(move || {
            let agent = ureq::AgentBuilder::new()
                .timeout(Duration::from_secs(20))
                .user_agent("VRV-REBORN-MP (personal media player)")
                .build();
            let mut last = Instant::now() - MIN_GAP;
            let send = |e: MetaEvent| notify(e);
            let mut queue: std::collections::VecDeque<Job> = std::collections::VecDeque::new();
            loop {
                // Take everything waiting, then run what you asked for first
                // (Fix match searches and picks) ahead of background lookups.
                while let Ok(j) = rx.try_recv() {
                    queue.push_back(j);
                }
                if queue.is_empty() {
                    match rx.recv() {
                        Ok(j) => queue.push_back(j),
                        Err(_) => break,
                    }
                }
                let urgent = queue.iter().position(|j| matches!(j, Job::Search { .. } | Job::Fetch { manual: true, .. } | Job::Discover { .. }));
                let Some(job) = urgent.and_then(|i| queue.remove(i)).or_else(|| queue.pop_front()) else { continue };
                match job {
                    Job::Search { query } => match graphql(&agent, &mut last, search_query(), json!({ "q": query, "n": 8 })) {
                        Ok(v) => {
                            let results = media_list(&v).into_iter().map(|m| summary(&m)).collect();
                            send(MetaEvent::SearchResults { query, results });
                        }
                        Err(e) => send(MetaEvent::Failed { key: None, error: e }),
                    },
                    Job::Lookup { key, query } => {
                        let r = graphql(&agent, &mut last, search_query(), json!({ "q": query, "n": 1 }));
                        match r.map(|v| media_list(&v).into_iter().next()) {
                            Ok(Some(m)) => send(MetaEvent::Updated { meta: build(&agent, &cache_dir, &m, &query, false), key }),
                            Ok(None) => send(MetaEvent::Updated {
                                meta: ShowMeta { query, not_found: true, fetched: crate::library::now(), ..Default::default() },
                                key,
                            }),
                            Err(e) => send(MetaEvent::Failed { key: Some(key), error: e }),
                        }
                    }
                    // Same client and pacing as the lookups: AniList allows 30 a minute.
                    Job::Discover { request } => {
                        let (q, vars) = crate::discover::query(&request, crate::library::now() as i64);
                        let result = graphql(&agent, &mut last, &q, vars);
                        send(MetaEvent::Discover { request, result });
                    }
                    Job::Fetch { key, id, manual, query } => {
                        let q = format!("query($id:Int){{Media(id:$id,type:ANIME){{{MEDIA_FIELDS}}}}}");
                        match graphql(&agent, &mut last, &q, json!({ "id": id })) {
                            Ok(v) => match v.pointer("/data/Media").cloned() {
                                Some(m) if !m.is_null() => send(MetaEvent::Updated { meta: build(&agent, &cache_dir, &m, &query, manual), key }),
                                _ => send(MetaEvent::Failed { key: Some(key), error: format!("AniList id {id} not found") }),
                            },
                            Err(e) => send(MetaEvent::Failed { key: Some(key), error: e }),
                        }
                    }
                }
            }
        })
        .expect("metadata worker");
    tx
}

fn search_query() -> &'static str {
    // Leaked once: a 'static query string built from MEDIA_FIELDS.
    static Q: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    Q.get_or_init(|| format!("query($q:String,$n:Int){{Page(perPage:$n){{media(search:$q,type:ANIME,sort:SEARCH_MATCH){{{MEDIA_FIELDS}}}}}}}"))
}

fn graphql(agent: &ureq::Agent, last: &mut Instant, query: &str, vars: Value) -> Result<Value, String> {
    let body = json!({ "query": query, "variables": vars }).to_string();
    for attempt in 0..3 {
        let wait = MIN_GAP.saturating_sub(last.elapsed());
        std::thread::sleep(wait);
        *last = Instant::now();
        match agent.post(API).set("Content-Type", "application/json").set("Accept", "application/json").send_string(&body) {
            Ok(r) => {
                let text = r.into_string().map_err(|e| e.to_string())?;
                let v: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
                if let Some(err) = v.get("errors").and_then(|e| e.get(0)).and_then(|e| e.get("message")).and_then(Value::as_str) {
                    return Err(format!("AniList: {err}"));
                }
                return Ok(v);
            }
            Err(ureq::Error::Status(429, r)) if attempt < 2 => {
                let secs = r.header("Retry-After").and_then(|s| s.parse::<u64>().ok()).unwrap_or(60).min(120);
                std::thread::sleep(Duration::from_secs(secs));
            }
            Err(ureq::Error::Status(code, _)) => return Err(format!("AniList returned HTTP {code}")),
            Err(e) => return Err(format!("Couldn't reach AniList: {e}")),
        }
    }
    Err("AniList rate limit".into())
}

fn media_list(v: &Value) -> Vec<Value> {
    v.pointer("/data/Page/media").and_then(Value::as_array).cloned().unwrap_or_default()
}

fn title_of(m: &Value) -> (String, String) {
    let s = |p: &str| m.pointer(p).and_then(Value::as_str).unwrap_or("").to_string();
    let romaji = s("/title/romaji");
    let english = s("/title/english");
    (if english.is_empty() { romaji.clone() } else { english }, romaji)
}

/// One search result for the Fix match dialog.
fn summary(m: &Value) -> Value {
    let (title, romaji) = title_of(m);
    json!({
        "id": m.get("id"),
        "title": title,
        "romaji": romaji,
        "year": m.get("seasonYear"),
        "format": m.get("format"),
        "episodes": m.get("episodes"),
        "cover": m.pointer("/coverImage/large"),
    })
}

/// Turn an AniList Media object into ShowMeta, downloading its images.
fn build(agent: &ureq::Agent, cache_dir: &Path, m: &Value, query: &str, manual: bool) -> ShowMeta {
    let id = m.get("id").and_then(Value::as_i64);
    let (title, romaji) = title_of(m);
    let dir = cache_dir.join(id.map(|i| i.to_string()).unwrap_or_else(|| "unknown".into()));
    let _ = std::fs::create_dir_all(&dir);
    let img = |url: Option<&str>, name: &str| -> Option<String> {
        let url = url.filter(|u| u.starts_with("https://"))?;
        let ext = if url.to_ascii_lowercase().contains(".png") { "png" } else { "jpg" };
        let file = format!("{name}.{ext}");
        let path = dir.join(&file);
        if path.is_file() || download(agent, url, &path) {
            Some(format!("{}/{}", id.unwrap_or(0), file))
        } else {
            None
        }
    };
    let cover = img(m.pointer("/coverImage/extraLarge").and_then(Value::as_str), "cover");
    let banner = img(m.get("bannerImage").and_then(Value::as_str), "banner");

    let mut episode_titles = BTreeMap::new();
    let mut episode_thumbs = BTreeMap::new();
    for e in m.get("streamingEpisodes").and_then(Value::as_array).into_iter().flatten() {
        let raw = e.get("title").and_then(Value::as_str).unwrap_or("");
        if let Some((n, t)) = parse_episode_title(raw) {
            episode_titles.entry(n).or_insert(t);
            if !episode_thumbs.contains_key(&n) {
                if let Some(f) = img(e.get("thumbnail").and_then(Value::as_str), &format!("ep{n}")) {
                    episode_thumbs.insert(n, f);
                }
            }
        }
    }

    // Episode details: Kitsu (found through the AniList or MyAnimeList id),
    // plus air dates from AniList's schedule for episodes Kitsu lacks.
    let mut episode_info: BTreeMap<u32, EpisodeInfo> = BTreeMap::new();
    let kitsu_id = id.and_then(|i| kitsu_anime_id(agent, "anilist/anime", i))
        .or_else(|| m.get("idMal").and_then(Value::as_i64).and_then(|i| kitsu_anime_id(agent, "myanimelist/anime", i)));
    if let Some(kid) = kitsu_id {
        for (n, info, thumb) in kitsu_episodes(agent, &kid) {
            if !episode_thumbs.contains_key(&n) && n <= 200 {
                if let Some(f) = img(thumb.as_deref(), &format!("ep{n}")) {
                    episode_thumbs.insert(n, f);
                }
            }
            if !info.title.is_empty() {
                episode_titles.entry(n).or_insert_with(|| info.title.clone());
            }
            episode_info.insert(n, info);
        }
    }
    for node in m.pointer("/airingSchedule/nodes").and_then(Value::as_array).into_iter().flatten() {
        let (Some(n), Some(at)) = (node.get("episode").and_then(Value::as_u64), node.get("airingAt").and_then(Value::as_i64)) else { continue };
        let e = episode_info.entry(n as u32).or_default();
        if e.aired.is_empty() {
            e.aired = ymd(at);
        }
    }
    ShowMeta {
        id,
        query: query.to_string(),
        manual,
        fetched: crate::library::now(),
        not_found: false,
        title,
        romaji,
        description: strip_html(m.get("description").and_then(Value::as_str).unwrap_or("")),
        genres: m.get("genres").and_then(Value::as_array).map(|a| a.iter().filter_map(|g| g.as_str().map(String::from)).collect()).unwrap_or_default(),
        year: m.get("seasonYear").and_then(Value::as_i64),
        format: m.get("format").and_then(Value::as_str).unwrap_or("").replace('_', " "),
        episodes: m.get("episodes").and_then(Value::as_i64),
        score: m.get("averageScore").and_then(Value::as_i64),
        color: m.pointer("/coverImage/color").and_then(Value::as_str).map(String::from),
        cover,
        banner,
        episode_titles,
        episode_thumbs,
        episode_info,
        details_checked: true,
    }
}

fn kitsu_get(agent: &ureq::Agent, url: &str) -> Option<Value> {
    std::thread::sleep(KITSU_GAP);
    let r = agent.get(url).set("Accept", "application/vnd.api+json").call().ok()?;
    serde_json::from_str(&r.into_string().ok()?).ok()
}

/// Kitsu's anime id for an AniList / MyAnimeList id.
fn kitsu_anime_id(agent: &ureq::Agent, site: &str, id: i64) -> Option<String> {
    let url = format!("{KITSU}/mappings?filter[externalSite]={site}&filter[externalId]={id}&include=item");
    let v = kitsu_get(agent, &url)?;
    v.get("included")?.as_array()?.iter().find(|i| i.get("type").and_then(Value::as_str) == Some("anime"))?.get("id")?.as_str().map(String::from)
}

/// (number, details, thumbnail url) for each episode Kitsu lists.
fn kitsu_episodes(agent: &ureq::Agent, kitsu_id: &str) -> Vec<(u32, EpisodeInfo, Option<String>)> {
    let mut out = Vec::new();
    for page in 0..KITSU_MAX_PAGES {
        let url = format!("{KITSU}/anime/{kitsu_id}/episodes?page[limit]=20&page[offset]={}&sort=number", page * 20);
        let Some(v) = kitsu_get(agent, &url) else { break };
        let items = v.get("data").and_then(Value::as_array).cloned().unwrap_or_default();
        for it in &items {
            let a = &it["attributes"];
            let Some(n) = a.get("number").and_then(Value::as_u64) else { continue };
            let s = |k: &str| a.get(k).and_then(Value::as_str).unwrap_or("").trim().to_string();
            let titles = &a["titles"];
            let t = |k: &str| titles.get(k).and_then(Value::as_str).unwrap_or("").trim().to_string();
            let mut title = s("canonicalTitle");
            // Kitsu fills missing titles with "Episode 12": not a real title.
            if title.to_ascii_lowercase().starts_with("episode ") && title[8..].trim().chars().all(|c| c.is_ascii_digit()) {
                title.clear();
            }
            let synopsis = if s("synopsis").is_empty() { s("description") } else { s("synopsis") };
            let info = EpisodeInfo {
                title,
                title_ja: t("ja_jp"),
                aired: s("airdate"),
                length_min: a.get("length").and_then(Value::as_u64).map(|l| l as u32).filter(|l| *l > 0),
                synopsis: synopsis.replace("\r\n", "\n"),
            };
            let thumb = a.pointer("/thumbnail/original").and_then(Value::as_str).map(String::from);
            out.push((n as u32, info, thumb));
        }
        if items.len() < 20 || v.pointer("/links/next").is_none() {
            break;
        }
    }
    out
}

/// Unix seconds -> "YYYY-MM-DD" (UTC).
pub fn ymd(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    // Civil-from-days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod details_tests {
    use super::*;

    #[test]
    fn ymd_matches_known_dates() {
        assert_eq!(ymd(0), "1970-01-01");
        // 2023-09-29 00:00 UTC (Frieren episode 1)
        assert_eq!(ymd(1_695_945_600), "2023-09-29");
        assert_eq!(ymd(951_782_400), "2000-02-29");
    }

    /// Hits kitsu.io. Run: cargo test -p vrv kitsu_live -- --ignored
    #[test]
    #[ignore]
    fn kitsu_live() {
        let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(20)).build();
        let kid = kitsu_anime_id(&agent, "anilist/anime", 154587).expect("mapping");
        let eps = kitsu_episodes(&agent, &kid);
        assert!(eps.len() >= 28, "got {}", eps.len());
        let (n, e1, _) = &eps[0];
        assert_eq!(*n, 1);
        assert_eq!(e1.aired, "2023-09-29");
        assert!(!e1.synopsis.is_empty());
    }
}

fn download(agent: &ureq::Agent, url: &str, path: &Path) -> bool {
    let Ok(r) = agent.get(url).call() else { return false };
    let mut bytes = Vec::new();
    if r.into_reader().take(20 * 1024 * 1024).read_to_end(&mut bytes).is_err() || bytes.len() < 64 {
        return false;
    }
    let tmp = path.with_extension("part");
    std::fs::write(&tmp, &bytes).is_ok() && std::fs::rename(&tmp, path).is_ok()
}

/// "Episode 3 - Killing Magic" -> (3, "Killing Magic").
pub fn parse_episode_title(raw: &str) -> Option<(u32, String)> {
    let rest = raw.trim().strip_prefix("Episode ").or_else(|| raw.trim().strip_prefix("Ep. "))?;
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    let n: u32 = digits.parse().ok()?;
    let title = rest[digits.len()..].trim_start_matches([' ', '-', ':', '.', '–']).trim().to_string();
    Some((n, title))
}

/// AniList descriptions carry a little HTML (<i>, <br>, <b>) and entities.
pub fn strip_html(s: &str) -> String {
    let s = s.replace("<br>", "\n").replace("<br/>", "\n").replace("<br />", "\n");
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    let out = out.replace("&amp;", "&").replace("&quot;", "\"").replace("&#039;", "'").replace("&lt;", "<").replace("&gt;", ">").replace("&mdash;", "—");
    let mut lines: Vec<&str> = out.lines().map(str::trim).collect();
    lines.dedup_by(|a, b| a.is_empty() && b.is_empty());
    lines.join("\n").trim().to_string()
}

/// What to search AniList for: the common name of the episode files when
/// they agree ("[SubsPlease] Frieren - 03" -> "Frieren"), else the folder.
/// Generic folder names ("anime", "videos") never become the search.
pub fn search_name(folder_title: &str, episode_titles: &[&str]) -> String {
    let strip_tail = |s: &str| -> String {
        let t = s.trim_end_matches(|c: char| c.is_ascii_digit() || c == ' ' || c == '-' || c == '.' || c == '_' || c == '#');
        let t = t.trim();
        // Drop a trailing "Episode", "Ep", "E" or "S01E" marker.
        let lower = t.to_lowercase();
        for marker in [" episode", " ep", " e"] {
            if lower.ends_with(marker) {
                return t[..t.len() - marker.len()].trim().to_string();
            }
        }
        if let Some(i) = lower.rfind(" s") {
            if lower[i + 2..].chars().all(|c| c.is_ascii_digit() || c == 'e') && lower.len() > i + 2 {
                return t[..i].trim().to_string();
            }
        }
        t.to_string()
    };
    let common = if episode_titles.len() >= 2 {
        let mut prefix = episode_titles[0].to_string();
        for t in &episode_titles[1..] {
            let n = prefix.chars().zip(t.chars()).take_while(|(a, b)| a.eq_ignore_ascii_case(b)).count();
            prefix = prefix.chars().take(n).collect();
        }
        strip_tail(&prefix)
    } else {
        episode_titles.first().map(|t| strip_tail(t)).unwrap_or_default()
    };
    const GENERIC: &[&str] = &["anime", "animes", "videos", "video", "downloads", "download", "tv", "shows", "series", "movies", "media", "new folder"];
    let folder_ok = !GENERIC.contains(&folder_title.trim().to_lowercase().as_str());
    if common.chars().filter(|c| c.is_alphabetic()).count() >= 3 {
        common
    } else if folder_ok {
        folder_title.to_string()
    } else {
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn episode_titles_from_anilist() {
        assert_eq!(parse_episode_title("Episode 1 - The Journey's End"), Some((1, "The Journey's End".into())));
        assert_eq!(parse_episode_title("Episode 12 - It Didn't Have to Be Magic..."), Some((12, "It Didn't Have to Be Magic...".into())));
        assert_eq!(parse_episode_title("Special"), None);
    }
    #[test]
    fn descriptions_lose_html() {
        assert_eq!(strip_html("The third season of <i>Sousou no Frieren</i>.<br><br>(Source: X)"), "The third season of Sousou no Frieren.\n\n(Source: X)");
    }
    /// Live: cargo test -p vrv live_anilist -- --ignored --nocapture
    #[test]
    #[ignore]
    fn live_anilist_lookup_and_images() {
        let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(20)).build();
        let mut last = Instant::now() - MIN_GAP;
        let v = graphql(&agent, &mut last, search_query(), json!({ "q": "Frieren", "n": 1 })).expect("AniList answers");
        let m = media_list(&v).into_iter().next().expect("a match");
        let dir = std::env::temp_dir().join(format!("vrv-meta-test-{}", std::process::id()));
        let meta = build(&agent, &dir, &m, "Frieren", false);
        println!("id={:?} title={} year={:?} eps={:?} score={:?} genres={:?}", meta.id, meta.title, meta.year, meta.episodes, meta.score, meta.genres);
        println!("cover={:?} banner={:?} episode titles={} thumbs={}", meta.cover, meta.banner, meta.episode_titles.len(), meta.episode_thumbs.len());
        println!("ep1={:?} ep3={:?}", meta.episode_titles.get(&1), meta.episode_titles.get(&3));
        assert!(meta.id.is_some() && !meta.title.is_empty());
        let cover = dir.join(meta.cover.as_ref().expect("cover saved")); // "<id>/cover.jpg"
        assert!(std::fs::metadata(&cover).map(|m| m.len() > 10_000).unwrap_or(false), "cover image downloaded");
        assert!(meta.episode_titles.len() >= 10, "episode titles parsed");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn search_names() {
        // Your D:\anime case: the folder name is generic, the files carry the show.
        assert_eq!(search_name("anime", &["Frieren - 01", "Frieren - 02", "Frieren - 03"]), "Frieren");
        assert_eq!(search_name("Dandadan", &["Dandadan - 01", "Dandadan - 02"]), "Dandadan");
        assert_eq!(search_name("Solo Leveling", &["Solo Leveling S01E01", "Solo Leveling S01E02"]), "Solo Leveling");
        assert_eq!(search_name("Frieren", &["01", "02"]), "Frieren");
        assert_eq!(search_name("anime", &["01", "02"]), "");
    }
}
