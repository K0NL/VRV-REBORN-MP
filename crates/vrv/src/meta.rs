//! Online show metadata from AniList (graphql.anilist.co): titles, cover,
//! banner, description, genres, year, score, total episodes, and per-episode
//! titles/thumbnails where AniList has them (its `streamingEpisodes`).
//!
//! Privacy: the only thing sent is a show name to search for (or an AniList
//! id). No paths, files or watch history. Off switch in Settings.
//!
//! Stored in %APPDATA%\VRV-REBORN\metadata.json; images are cached once in
//! %APPDATA%\VRV-REBORN\meta\<anilist id>\ (ShowMeta holds "<id>/<file>").
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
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

impl Job {
    /// You asked for it: it goes ahead of background lookups, at once.
    fn urgent(&self) -> bool {
        matches!(self, Job::Search { .. } | Job::Fetch { manual: true, .. } | Job::Discover { .. })
    }

    fn kind(&self) -> &'static str {
        match self {
            Job::Lookup { .. } => "lookup",
            Job::Fetch { .. } => "fetch",
            Job::Search { .. } => "match search",
            Job::Discover { request: crate::discover::Request::Rows } => "discover rows",
            Job::Discover { request: crate::discover::Request::Search(..) } => "discover search",
            Job::Discover { request: crate::discover::Request::Show(_) } => "discover show",
        }
    }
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

/// A matched show to finish: its images and Kitsu's episode list.
struct Build {
    key: String,
    media: Value,
    query: String,
    manual: bool,
}

/// The background worker: one AniList request at a time, paced for its
/// limit. A matched show's images and Kitsu's episode list (seconds for a
/// long show) are fetched on a second thread, so a search you ask for never
/// waits behind them; picks from Fix match go first there too.
pub fn spawn_worker(cache_dir: PathBuf, notify: impl Fn(MetaEvent) + Send + Sync + 'static) -> Sender<Job> {
    let (tx, rx): (Sender<Job>, Receiver<Job>) = channel();
    let (build_tx, build_rx): (Sender<Build>, Receiver<Build>) = channel();
    let notify = std::sync::Arc::new(notify);
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(20))
        .user_agent("VRV-REBORN-MP (personal media player)")
        .build();
    {
        let (notify, agent) = (notify.clone(), agent.clone());
        std::thread::Builder::new()
            .name("vrv-metadata-build".into())
            .spawn(move || {
                let mut queue: VecDeque<Build> = VecDeque::new();
                loop {
                    while let Ok(b) = build_rx.try_recv() {
                        queue.push_back(b);
                    }
                    if queue.is_empty() {
                        match build_rx.recv() {
                            Ok(b) => queue.push_back(b),
                            Err(_) => break,
                        }
                    }
                    let first = queue.iter().position(|b| b.manual).unwrap_or(0);
                    let Some(b) = queue.remove(first) else { continue };
                    let started = Instant::now();
                    let meta = build(&agent, &cache_dir, &b.media, &b.query, b.manual);
                    crate::app::tlog(&format!("meta: images and episodes took {} ms, {} waiting", started.elapsed().as_millis(), queue.len()));
                    notify(MetaEvent::Updated { meta, key: b.key });
                }
            })
            .expect("metadata build worker");
    }
    std::thread::Builder::new()
        .name("vrv-metadata".into())
        .spawn(move || {
            let mut pace = Pace::default();
            let send = |e: MetaEvent| notify(e);
            let finish = |key: String, media: Value, query: String, manual: bool| {
                let _ = build_tx.send(Build { key, media, query, manual });
            };
            let mut queue: VecDeque<Job> = VecDeque::new();
            loop {
                // Take everything waiting, then run what you asked for first
                // (Discover, Fix match) ahead of background lookups.
                while let Ok(j) = rx.try_recv() {
                    queue.push_back(j);
                }
                if queue.is_empty() {
                    match rx.recv() {
                        Ok(j) => queue.push_back(j),
                        Err(_) => break,
                    }
                }
                drop_stale_searches(&mut queue);
                let urgent = queue.iter().position(Job::urgent);
                // AniList's limit: wait, but take what you ask for meanwhile.
                let wait = pace.wait(urgent.is_some(), Instant::now());
                if !wait.is_zero() {
                    match rx.recv_timeout(wait) {
                        Ok(j) => queue.push_back(j),
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                    continue;
                }
                let Some(job) = urgent.and_then(|i| queue.remove(i)).or_else(|| queue.pop_front()) else { continue };
                // Every job makes one AniList request.
                pace.sent_at(Instant::now());
                // Test runs (VRV_TEST_PAGE) log what each job took.
                let (kind, started) = (job.kind(), Instant::now());
                crate::app::tlog(&format!("meta: {kind} starts, {} waiting", queue.len()));
                match job {
                    Job::Search { query } => match graphql(&agent, search_query(), json!({ "q": query, "n": 8 })) {
                        Ok(v) => {
                            let results = media_list(&v).into_iter().map(|m| summary(&m)).collect();
                            send(MetaEvent::SearchResults { query, results });
                        }
                        Err(e) => send(MetaEvent::Failed { key: None, error: e }),
                    },
                    Job::Lookup { key, query } => {
                        let r = graphql(&agent, search_query(), json!({ "q": query, "n": 1 }));
                        match r.map(|v| media_list(&v).into_iter().next()) {
                            Ok(Some(m)) => finish(key, m, query, false),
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
                        let result = graphql(&agent, &q, vars);
                        send(MetaEvent::Discover { request, result });
                    }
                    Job::Fetch { key, id, manual, query } => {
                        let q = format!("query($id:Int){{Media(id:$id,type:ANIME){{{MEDIA_FIELDS}}}}}");
                        match graphql(&agent, &q, json!({ "id": id })) {
                            Ok(v) => match v.pointer("/data/Media").cloned() {
                                Some(m) if !m.is_null() => finish(key, m, query, manual),
                                _ => send(MetaEvent::Failed { key: Some(key), error: format!("AniList id {id} not found") }),
                            },
                            Err(e) => send(MetaEvent::Failed { key: Some(key), error: e }),
                        }
                    }
                }
                crate::app::tlog(&format!("meta: {kind} took {} ms", started.elapsed().as_millis()));
            }
        })
        .expect("metadata worker");
    tx
}

/// Keeps only the newest Discover search waiting: the filters can change
/// several times while AniList's rate limit holds a request back, and only
/// the last one is still on screen.
fn drop_stale_searches(queue: &mut VecDeque<Job>) {
    let is_search = |j: &Job| matches!(j, Job::Discover { request: crate::discover::Request::Search(..) });
    let Some(newest) = queue.iter().rposition(is_search) else { return };
    let mut i = 0;
    queue.retain(|j| {
        let keep = i == newest || !is_search(j);
        i += 1;
        keep
    });
}

fn search_query() -> &'static str {
    // Leaked once: a 'static query string built from MEDIA_FIELDS.
    static Q: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    Q.get_or_init(|| format!("query($q:String,$n:Int){{Page(perPage:$n){{media(search:$q,type:ANIME,sort:SEARCH_MATCH){{{MEDIA_FIELDS}}}}}}}"))
}

/// AniList's rate limit: 30 requests a minute while it's "degraded" (its
/// X-RateLimit-Remaining counted down from 29 on 2026-11-30), taken in
/// bursts. What you ask for (Discover, Fix match) goes at once, up to LIMIT
/// in any minute; lookups in the background keep MIN_GAP apart and use at
/// most BACKGROUND of the minute, so they never hold a search back.
#[derive(Default)]
struct Pace {
    /// When the requests of the last minute went out, oldest first.
    sent: VecDeque<Instant>,
}

const WINDOW: Duration = Duration::from_secs(60);
const LIMIT: usize = 27;
const BACKGROUND: usize = 18;

impl Pace {
    /// How long a request has to wait at `now` (zero: send it).
    fn wait(&mut self, urgent: bool, now: Instant) -> Duration {
        while self.sent.front().is_some_and(|&t| now.saturating_duration_since(t) >= WINDOW) {
            self.sent.pop_front();
        }
        let cap = if urgent { LIMIT } else { BACKGROUND };
        let mut wait = Duration::ZERO;
        // Until enough of the minute's requests are a minute old.
        if self.sent.len() >= cap {
            let t = self.sent[self.sent.len() - cap];
            wait = WINDOW.saturating_sub(now.saturating_duration_since(t));
        }
        if let (false, Some(&last)) = (urgent, self.sent.back()) {
            wait = wait.max(MIN_GAP.saturating_sub(now.saturating_duration_since(last)));
        }
        wait
    }

    fn sent_at(&mut self, t: Instant) {
        self.sent.push_back(t);
    }
}

/// One AniList request; the worker paces them (see Pace).
fn graphql(agent: &ureq::Agent, query: &str, vars: Value) -> Result<Value, String> {
    let body = json!({ "query": query, "variables": vars }).to_string();
    for attempt in 0..3 {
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

    /// Discover's filter queries as AniList answers them (network).
    #[test]
    #[ignore]
    fn live_discover_filters() {
        use crate::discover::{Discover, Filters, query};
        let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(20)).build();
        let mut d = Discover::default();
        let run = |d: &mut Discover, r: crate::discover::Request| {
            let (q, vars) = query(&r, 0);
            let v = graphql(&agent, &q, vars).expect("AniList answers");
            assert!(d.accept(&r, Ok(v)));
        };
        // Action + Fantasy, TV, finished, 2023: every show has all of it.
        let mut f = Filters { year: Some(2023), format: 1, status: 2, ..Filters::default() };
        f.toggle_genre(0);
        f.toggle_genre(5);
        let r = d.search_for(f).unwrap();
        run(&mut d, r);
        assert!(!d.results.is_empty());
        for id in &d.results {
            let s = &d.shows[id];
            assert!(s.genres.iter().any(|g| g == "Action") && s.genres.iter().any(|g| g == "Fantasy"), "{} {:?}", s.title(), s.genres);
            assert_eq!((s.format.as_str(), s.status.as_str(), s.year), ("TV", "FINISHED", Some(2023)), "{}", s.title());
        }
        println!("Action+Fantasy TV finished 2023: {} shows, first {}", d.results.len(), d.shows[&d.results[0]].title());
        // Text and a season.
        let r = d.search_for(Filters { text: "frieren".into(), season: 4, ..Filters::default() }).unwrap();
        run(&mut d, r);
        let s = &d.shows[&d.results[0]];
        assert_eq!(s.season, "FALL");
        println!("frieren in fall: {} shows, first {} ({} {:?})", d.results.len(), s.title(), s.season, s.year);
        // A sort alone, and Load more: page 2 adds 30 other shows.
        let r = d.search_for(Filters { sort: 3, ..Filters::default() }).unwrap();
        run(&mut d, r);
        assert_eq!((d.results.len(), d.more), (30, true));
        let r = d.next_page().unwrap();
        run(&mut d, r);
        assert_eq!((d.results.len(), d.page), (60, 2));
        let scores: Vec<Option<u32>> = d.results.iter().map(|i| d.shows[i].score).collect();
        assert!(scores.windows(2).all(|w| w[0] >= w[1]), "{scores:?}");
        println!("highest rated, 2 pages: {} shows, scores {:?} .. {:?}", d.results.len(), scores[0], scores[59]);
    }

    #[test]
    fn pace_keeps_room_for_what_you_ask_for() {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut p = Pace::default();
        assert_eq!(p.wait(false, at(0)), Duration::ZERO);
        p.sent_at(at(0));
        // Lookups keep MIN_GAP apart; what you ask for goes at once.
        assert_eq!(p.wait(false, at(1000)), Duration::from_millis(1200));
        assert_eq!(p.wait(true, at(1000)), Duration::ZERO);
        // 18 lookups in a minute: the next waits until the first is a minute
        // old, while a search still goes at once.
        for i in 1..18 {
            p.sent_at(at(2200 * i));
        }
        assert_eq!(p.wait(false, at(39_600)), Duration::from_millis(20_400));
        assert_eq!(p.wait(true, at(39_600)), Duration::ZERO);
        // 27 in the minute: searches wait too.
        for i in 0..9 {
            p.sent_at(at(40_000 + 100 * i));
        }
        assert_eq!(p.wait(true, at(41_000)), Duration::from_millis(19_000));
        assert_eq!(p.wait(false, at(41_000)), Duration::from_millis(38_800));
        // A minute after the last one, nothing is left to wait for.
        assert_eq!(p.wait(false, at(101_000)), Duration::ZERO);
        assert!(p.sent.is_empty());
    }

    #[test]
    fn only_the_newest_discover_search_waits() {
        use crate::discover::{Filters, Request};
        let search = |t: &str| Job::Discover { request: Request::Search(Filters { text: t.into(), ..Filters::default() }, 1) };
        let mut queue: std::collections::VecDeque<Job> = [
            search("a"),
            Job::Lookup { key: "k".into(), query: "show".into() },
            Job::Discover { request: Request::Rows },
            search("ab"),
            Job::Discover { request: Request::Show(5) },
            search("abc"),
        ]
        .into();
        drop_stale_searches(&mut queue);
        let left: Vec<String> = queue
            .iter()
            .map(|j| match j {
                Job::Discover { request: Request::Search(f, _) } => format!("search {}", f.text),
                Job::Discover { request } => format!("{request:?}"),
                Job::Lookup { query, .. } => format!("lookup {query}"),
                _ => "other".into(),
            })
            .collect();
        assert_eq!(left, ["lookup show", "Rows", "Show(5)", "search abc"]);
        let mut empty = std::collections::VecDeque::new();
        drop_stale_searches(&mut empty);
        assert!(empty.is_empty());
    }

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
        let v = graphql(&agent, search_query(), json!({ "q": "Frieren", "n": 1 })).expect("AniList answers");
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
