//! Online show metadata from AniList (graphql.anilist.co): titles, cover,
//! banner, description, genres, year, score, total episodes, and per-episode
//! titles/thumbnails where AniList has them (its `streamingEpisodes`).
//! Episode details come from MyAnimeList (through Jikan, api.jikan.moe) and
//! Kitsu (kitsu.io) too: their titles fill AniList's gaps and tell whether
//! AniList's list is the entry's own (see list_is_own). What nobody has is
//! asked of TMDB, last (tmdb_names.rs).
//!
//! Privacy: the only thing sent is a show name to search for (or an AniList
//! id), and the show's AniList / MyAnimeList ids to Kitsu and Jikan. No
//! paths, files or watch history. Off switch in Settings.
//!
//! Stored in %APPDATA%\VRV-REBORN\metadata.json; images are cached once in
//! %APPDATA%\VRV-REBORN\meta\<anilist id>\ (ShowMeta holds "<id>/<file>").
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::find::{self, Wanted};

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
const JIKAN: &str = "https://api.jikan.moe/v4";
/// Jikan allows 3 requests a second and 60 a minute (its API docs, read
/// 2026-12-10): one a second keeps under both.
const JIKAN_GAP: Duration = Duration::from_millis(1100);
/// Jikan pages hold 100 episodes; long shows stop after this many pages.
const JIKAN_MAX_PAGES: u32 = 15;
/// After Jikan couldn't be reached it's left alone this long (seconds),
/// twice as long after each further failure, up to JIKAN_PAUSE_MAX.
const JIKAN_PAUSE: u64 = 600;
const JIKAN_PAUSE_MAX: u64 = 6 * 3600;
/// A show whose MyAnimeList episodes were missed is tried again (one show at
/// a time) once its details are this old (seconds).
const MAL_RETRY: u64 = 6 * 3600;
/// What episode details hold. 2: MyAnimeList's episodes, and AniList's list
/// checked against them and Kitsu's. Older details are rebuilt once.
const DETAILS_VERSION: u32 = 2;
const USER_AGENT: &str = "VRV-REBORN-MP (personal media player)";

/// Per-episode details from Kitsu and MyAnimeList (synopsis, Japanese title,
/// air date, length, filler/recap) and AniList's airing schedule.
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
    /// MyAnimeList marks the episode filler / a recap.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub filler: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub recap: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ShowMeta {
    pub id: Option<i64>,
    /// What was searched for (auto matches) — shown in "Fix match".
    pub query: String,
    /// Chosen by you in "Fix match": never replaced automatically.
    pub manual: bool,
    /// When someone last said by hand what this is, or that its name should
    /// say it again: the newest word counts, in VRV and on the server's pages
    /// alike. 0: never, or before this was kept.
    #[serde(default, skip_serializing_if = "never")]
    pub picked: u64,
    pub fetched: u64,
    /// How names were read when this was found by itself (find::READS).
    #[serde(default, skip_serializing_if = "unread")]
    pub looked: u32,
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
    /// DETAILS_VERSION when they were.
    #[serde(default)]
    pub details_version: u32,
    /// The entry is on MyAnimeList but Jikan couldn't be reached: tried again
    /// later (MAL_RETRY).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mal_missed: bool,
    /// Where this came from: AniList (anime folders), or TMDB (Films and TV
    /// folders, or a Fix match pick there). A search that found nothing says
    /// where it looked.
    #[serde(default, skip_serializing_if = "Source::is_anilist")]
    pub source: Source,
    /// The film or show TMDB matched (with `source` TMDB): its id, and what
    /// tmdb_meta needs to place the folder's episodes on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tmdb: Option<crate::tmdb_meta::TmdbRef>,
    /// A film's length in minutes (TMDB).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length_min: Option<u32>,
    /// What TMDB has for an AniList entry's episodes that the others don't
    /// (tmdb_names.rs; read it with `title_at`, `thumb_at` and `info_at`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tmdb_names: Option<crate::tmdb_names::Names>,
}

/// The service a show's info comes from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    #[default]
    Anilist,
    Tmdb,
}

impl Source {
    fn is_anilist(&self) -> bool {
        *self == Source::Anilist
    }

    /// "AniList", "TMDB".
    pub fn name(self) -> &'static str {
        match self {
            Source::Anilist => "AniList",
            Source::Tmdb => "TMDB",
        }
    }
}

fn never(t: &u64) -> bool {
    *t == 0
}

impl ShowMeta {
    /// See `picked`.
    pub fn decided(&self) -> u64 {
        if self.picked > 0 || !self.manual { self.picked } else { self.fetched }
    }

    /// What someone said by hand in the other program counts here, too: it's
    /// the newer word, and says something else.
    pub fn takes_over(mine: Option<&ShowMeta>, theirs: &ShowMeta) -> bool {
        theirs.decided() > mine.map_or(0, ShowMeta::decided) && mine.is_none_or(|m| m.manual != theirs.manual || !m.same_title(theirs))
    }

    /// Both are the same entry, or both none.
    pub fn same_title(&self, other: &ShowMeta) -> bool {
        let title = |m: &ShowMeta| (m.not_found, m.tmdb.as_ref().map(|r| r.tmdb_id().key()), m.id.filter(|_| m.tmdb.is_none()));
        title(self) == title(other)
    }

    /// Matched: AniList's entry or TMDB's title.
    pub fn is_matched(&self) -> bool {
        !self.not_found && (self.id.is_some() || self.tmdb.is_some())
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct MetaStore {
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub shows: BTreeMap<String, ShowMeta>,
    /// Episodes' titles that only their files' names had, before those were
    /// renamed (rename.rs): by the file.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub titles: BTreeMap<String, String>,
    #[serde(skip)]
    path: PathBuf,
    #[serde(skip)]
    pub cache_dir: PathBuf,
    #[serde(skip)]
    pending: HashSet<String>,
    /// The show being tried again for its MyAnimeList episodes (while it's
    /// pending, no other is).
    #[serde(skip)]
    mal_probe: Option<String>,
}

fn yes() -> bool {
    true
}

fn unread(n: &u32) -> bool {
    *n == 0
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
    /// Auto-match a show by what its folder says. `had`: what it was matched
    /// to before; if it's that again, nothing else is read again.
    Lookup { key: String, wanted: Wanted, had: Option<i64> },
    /// Load a specific AniList id for a show (Fix match / Refresh of a match).
    Fetch { key: String, id: i64, manual: bool, query: String },
    /// Search for the Fix match dialog.
    Search { query: String },
    /// The Discover tab: its rows, a search, or a show's page.
    Discover { request: crate::discover::Request },
}

pub enum MetaEvent {
    Updated { key: String, meta: ShowMeta },
    /// Looked up again: it's what it was matched to already.
    Same { key: String },
    /// Fix match's search, on AniList or on TMDB (`source`).
    SearchResults { results: Vec<Value>, source: Source },
    Failed { key: Option<String>, error: String },
    /// What TMDB has for an AniList entry's episodes (tmdb_names.rs): the
    /// folder, and the entry it was asked for.
    Names { key: String, id: Option<i64>, result: Result<crate::tmdb_names::Names, String> },
    Discover { request: crate::discover::Request, result: Result<Value, String> },
}

impl MetaStore {
    pub fn load(data_dir: &Path) -> Self {
        let path = data_dir.join("metadata.json");
        let mut s: MetaStore = crate::library::read_kept(&path).unwrap_or_else(|| MetaStore { enabled: true, ..Default::default() });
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
    pub fn queue_missing(&mut self, shows: &[(String, Wanted)], jobs: &Sender<Job>) -> usize {
        if !self.enabled {
            return 0;
        }
        let now = crate::library::now();
        let mut n = 0;
        // One show at a time is tried again for MyAnimeList's episodes, and
        // none while Jikan is known to be down.
        let mut probing = self.mal_probe.as_ref().is_some_and(|k| self.pending.contains(k)) || jikan_paused();
        for (key, wanted) in shows {
            if self.pending.contains(key) {
                continue;
            }
            let lookup = |had| (!wanted.nothing()).then(|| Job::Lookup { key: key.clone(), wanted: wanted.clone(), had });
            let fetch = |m: &ShowMeta| Some(Job::Fetch { key: key.clone(), id: m.id.unwrap_or_default(), manual: m.manual, query: m.query.clone() });
            let mut probe = false;
            let job = match self.shows.get(key) {
                None => lookup(None),
                // Looked up on TMDB while its folder was a Films and TV one:
                // AniList's turn now (your own pick stays).
                Some(m) if m.source != Source::Anilist && !m.manual => lookup(None),
                Some(m) if m.not_found && !m.manual && now.saturating_sub(m.fetched) > 86_400 => lookup(None),
                // Matched by itself before names were read this well: once more.
                Some(m) if !m.manual && m.looked < find::READS && !wanted.nothing() => lookup(m.id.filter(|_| m.details_checked && m.details_version >= DETAILS_VERSION)),
                // Matched before these episode details existed: load them once.
                Some(m) if m.id.is_some() && (!m.details_checked || m.details_version < DETAILS_VERSION) => fetch(m),
                Some(m) if m.id.is_some() && m.mal_missed && !probing && now.saturating_sub(m.fetched) > MAL_RETRY => {
                    probe = true;
                    fetch(m)
                }
                _ => None,
            };
            if probe {
                probing = true;
                self.mal_probe = Some(key.clone());
            }
            if let Some(job) = job {
                self.pending.insert(key.clone());
                let _ = jobs.send(job);
                n += 1;
            }
        }
        n
    }

    /// Read everything again: your own picks (Fix match) by id, the rest
    /// matched anew. (The app hands it the shows whose info comes from
    /// AniList; a TMDB pick of yours is left alone.)
    pub fn refresh_all(&mut self, shows: &[(String, Wanted)], jobs: &Sender<Job>) {
        for (key, wanted) in shows {
            if self.pending.contains(key) || self.shows.get(key).is_some_and(|m| m.manual && m.source == Source::Tmdb) {
                continue;
            }
            let job = match self.shows.get(key) {
                Some(m) if m.manual && let Some(id) = m.id => Job::Fetch { key: key.clone(), id, manual: true, query: m.query.clone() },
                _ if wanted.nothing() => continue,
                _ => Job::Lookup { key: key.clone(), wanted: wanted.clone(), had: None },
            };
            if let Some(t) = self.shows.get_mut(key).and_then(|m| m.tmdb_names.as_mut()) {
                t.again = true;
            }
            self.pending.insert(key.clone());
            let _ = jobs.send(job);
        }
    }

    /// Looked up again, and it was right.
    pub fn same(&mut self, key: &str) {
        self.pending.remove(key);
        if let Some(m) = self.shows.get_mut(key) {
            m.looked = find::READS;
            self.save();
        }
    }

    pub fn accept(&mut self, key: &str, mut meta: ShowMeta) {
        self.pending.remove(key);
        if meta.picked == 0 {
            // Reading its info again is no new word.
            meta.picked = match self.shows.get(key) {
                Some(had) if meta.manual && had.manual && had.same_title(&meta) => had.decided(),
                Some(had) if !meta.manual && !had.manual => had.picked,
                _ if meta.manual => crate::library::now(),
                _ => 0,
            };
        }
        // What TMDB has for its episodes stays until that's asked again.
        if let Some(had) = self.shows.get_mut(key).filter(|h| meta.tmdb_names.is_none() && h.same_title(&meta)) {
            meta.tmdb_names = had.tmdb_names.take();
        }
        self.shows.insert(key.to_string(), meta);
        self.save();
    }

    pub fn done(&mut self, key: &str) {
        self.pending.remove(key);
    }

    /// A lookup on TMDB starts for this show (it counts in busy() until it's
    /// done); false when one is under way already.
    pub fn start(&mut self, key: &str) -> bool {
        self.pending.insert(key.to_string())
    }

    pub fn is_pending(&self, key: &str) -> bool {
        self.pending.contains(key)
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
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(20)).user_agent(USER_AGENT).build();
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
                    let mut meta = build(&agent, &cache_dir, &b.media, &b.query, b.manual);
                    meta.looked = if b.manual { 0 } else { find::READS };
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
                            send(MetaEvent::SearchResults { results, source: Source::Anilist });
                        }
                        Err(e) => send(MetaEvent::Failed { key: None, error: e }),
                    },
                    Job::Lookup { key, wanted, had } => {
                        let query = wanted.query();
                        let mut asked = 0;
                        let r = find::look(&wanted, MEDIA_FIELDS, |q, vars| {
                            // The first request is this job's own; more of
                            // them (a season found by its sequels) keep to
                            // the limit too.
                            asked += 1;
                            if asked > 1 {
                                std::thread::sleep(pace.wait(false, Instant::now()));
                                pace.sent_at(Instant::now());
                            }
                            graphql(&agent, q, vars)
                        });
                        match r {
                            Ok(Some(m)) if had.is_some() && m.get("id").and_then(Value::as_i64) == had => send(MetaEvent::Same { key }),
                            Ok(Some(m)) => finish(key, m, query, false),
                            Ok(None) => send(MetaEvent::Updated {
                                meta: ShowMeta { query, not_found: true, looked: find::READS, fetched: crate::library::now(), ..Default::default() },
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

    // AniList's episode list (Crunchyroll's, through AniList): number, title
    // when it's a real one (not "Untitled" or "Episode 5"), thumbnail.
    let mut listed: Vec<(u32, Option<String>, Option<String>)> = Vec::new();
    for e in m.get("streamingEpisodes").and_then(Value::as_array).into_iter().flatten() {
        let raw = e.get("title").and_then(Value::as_str).unwrap_or("");
        if let Some((n, t)) = parse_episode_title(raw).filter(|(n, _)| !listed.iter().any(|(x, ..)| x == n)) {
            let thumb = e.get("thumbnail").and_then(Value::as_str).map(String::from);
            listed.push((n, Some(t).filter(|t| crate::names::real_title(t)), thumb));
        }
    }

    // Episode details: Kitsu (found through the AniList or MyAnimeList id)
    // and MyAnimeList (through Jikan).
    let mal_id = m.get("idMal").and_then(Value::as_i64).filter(|i| *i > 0);
    let kitsu_id = id.and_then(|i| kitsu_anime_id(agent, "anilist/anime", i)).or_else(|| mal_id.and_then(|i| kitsu_anime_id(agent, "myanimelist/anime", i)));
    let kitsu = kitsu_id.map(|kid| kitsu_episodes(agent, &kid)).unwrap_or_default();
    let mal = mal_id.and_then(mal_episodes);
    let mal_missed = mal_id.is_some() && mal.is_none();
    let mal = mal.unwrap_or_default();

    // Crunchyroll's listing sometimes puts another season's episodes under
    // an entry (Tokyo Ghoul √A carried Tokyo Ghoul's, The Apothecary Diaries
    // its second season's): AniList's list is left out when MyAnimeList's
    // and Kitsu's names for the entry's episodes say it isn't its own.
    let mut names: BTreeMap<u32, Vec<String>> = BTreeMap::new();
    for k in &kitsu {
        names.entry(k.n).or_default().extend(k.names.iter().cloned());
    }
    for e in &mal {
        names.entry(e.n).or_default().extend([&e.title, &e.title_romaji].into_iter().filter(|t| crate::names::real_title(t)).cloned());
    }
    let ours: Vec<(u32, &str)> = listed.iter().filter_map(|(n, t, _)| t.as_deref().map(|t| (*n, t))).collect();
    let check = list_check(&ours, &names);
    let own = list_is_own(check);
    if let Some((matched, of, offset)) = check {
        let what = if own == Some(true) { "kept" } else { "left out: another season's" };
        crate::app::tlog(&format!("meta: {title}: AniList's episode list matches {matched} of {of} by MyAnimeList's and Kitsu's (offset {offset}): {what}"));
    }
    if own == Some(false) {
        // Its thumbnails were saved as ep<n>; Kitsu's go to kitsu-ep<n> instead.
        for (n, ..) in &listed {
            for ext in ["jpg", "png"] {
                let _ = std::fs::remove_file(dir.join(format!("ep{n}.{ext}")));
            }
        }
        listed.clear();
    }

    // Titles: AniList's, then MyAnimeList's, then Kitsu's. Thumbnails:
    // AniList's, then Kitsu's (MyAnimeList has none).
    let mut episode_titles = BTreeMap::new();
    let mut episode_thumbs = BTreeMap::new();
    for (n, t, thumb) in &listed {
        if let Some(t) = t {
            episode_titles.entry(*n).or_insert_with(|| t.clone());
        }
        if !episode_thumbs.contains_key(n) {
            if let Some(f) = img(thumb.as_deref(), &format!("ep{n}")) {
                episode_thumbs.insert(*n, f);
            }
        }
    }
    for e in &mal {
        if crate::names::real_title(&e.title) {
            episode_titles.entry(e.n).or_insert_with(|| e.title.clone());
        }
    }
    let kitsu_thumb = if own == Some(false) { "kitsu-ep" } else { "ep" };
    let mut episode_info: BTreeMap<u32, EpisodeInfo> = BTreeMap::new();
    for k in kitsu {
        if !episode_thumbs.contains_key(&k.n) && k.n <= 200 {
            if let Some(f) = img(k.thumb.as_deref(), &format!("{kitsu_thumb}{}", k.n)) {
                episode_thumbs.insert(k.n, f);
            }
        }
        if !k.info.title.is_empty() {
            episode_titles.entry(k.n).or_insert_with(|| k.info.title.clone());
        }
        episode_info.insert(k.n, k.info);
    }
    for e in mal {
        let i = episode_info.entry(e.n).or_default();
        if i.title.is_empty() && crate::names::real_title(&e.title) {
            i.title = e.title;
        }
        if i.title_ja.is_empty() {
            i.title_ja = e.title_ja;
        }
        if i.aired.is_empty() {
            i.aired = e.aired;
        }
        i.filler = e.filler;
        i.recap = e.recap;
    }
    // Air dates from AniList's schedule for episodes the others lack.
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
        picked: 0,
        fetched: crate::library::now(),
        looked: 0,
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
        details_version: DETAILS_VERSION,
        mal_missed,
        source: Source::Anilist,
        tmdb: None,
        length_min: None,
        tmdb_names: None,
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

/// One episode Kitsu lists.
struct KitsuEpisode {
    n: u32,
    info: EpisodeInfo,
    thumb: Option<String>,
    /// All its real names (English, romaji): for list_is_own.
    names: Vec<String>,
}

/// Each episode Kitsu lists, by number.
fn kitsu_episodes(agent: &ureq::Agent, kitsu_id: &str) -> Vec<KitsuEpisode> {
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
            if !crate::names::real_title(&title) {
                title.clear();
            }
            let mut names: Vec<String> = [title.clone(), t("en"), t("en_us"), t("en_jp")].into_iter().filter(|n| crate::names::real_title(n)).collect();
            names.sort();
            names.dedup();
            let synopsis = if s("synopsis").is_empty() { s("description") } else { s("synopsis") };
            let info = EpisodeInfo {
                title,
                title_ja: t("ja_jp"),
                aired: s("airdate"),
                length_min: a.get("length").and_then(Value::as_u64).map(|l| l as u32).filter(|l| *l > 0),
                synopsis: synopsis.replace("\r\n", "\n"),
                ..EpisodeInfo::default()
            };
            let thumb = a.pointer("/thumbnail/original").and_then(Value::as_str).map(String::from);
            out.push(KitsuEpisode { n: n as u32, info, thumb, names });
        }
        if items.len() < 20 || v.pointer("/links/next").is_none() {
            break;
        }
    }
    out
}

/// One episode MyAnimeList lists (Jikan's /anime/{id}/episodes).
#[derive(Debug, Default, PartialEq)]
struct MalEpisode {
    n: u32,
    title: String,
    title_romaji: String,
    title_ja: String,
    /// YYYY-MM-DD
    aired: String,
    filler: bool,
    recap: bool,
}

/// Jikan isn't tried again before this (unix seconds); JIKAN_FAILS failures
/// in a row so far.
static JIKAN_PAUSED_UNTIL: AtomicU64 = AtomicU64::new(0);
static JIKAN_FAILS: AtomicU32 = AtomicU32::new(0);

/// Jikan couldn't be reached lately: it's left alone a while (JIKAN_PAUSE).
pub fn jikan_paused() -> bool {
    JIKAN_PAUSED_UNTIL.load(Ordering::Relaxed) > crate::library::now()
}

fn jikan_agent() -> &'static ureq::Agent {
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    // A short wait to connect: while Jikan is down, a show's details
    // shouldn't wait long on it.
    AGENT.get_or_init(|| ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(5)).timeout(Duration::from_secs(20)).user_agent(USER_AGENT).build())
}

/// MyAnimeList's episode list for an entry, through Jikan (api.jikan.moe,
/// which reads MyAnimeList's pages; no key needed). None when Jikan can't be
/// reached or fails: it's then paused, and the show tried again later.
fn mal_episodes(mal_id: i64) -> Option<Vec<MalEpisode>> {
    if jikan_paused() {
        return None;
    }
    let mut out = Vec::new();
    for page in 1..=JIKAN_MAX_PAGES {
        match jikan_get(&format!("{JIKAN}/anime/{mal_id}/episodes?page={page}")) {
            Ok(Some(v)) => {
                out.extend(mal_page(&v));
                if v.pointer("/pagination/has_next_page").and_then(Value::as_bool) != Some(true) {
                    break;
                }
            }
            // Not on MyAnimeList (404) or refused: nothing to add.
            Ok(None) => break,
            Err(e) => {
                let fails = JIKAN_FAILS.fetch_add(1, Ordering::Relaxed).min(8);
                let pause = (JIKAN_PAUSE << fails).min(JIKAN_PAUSE_MAX);
                JIKAN_PAUSED_UNTIL.store(crate::library::now() + pause, Ordering::Relaxed);
                crate::app::tlog(&format!("meta: MyAnimeList (Jikan) failed: {e}; left alone for {} min", pause / 60));
                return None;
            }
        }
    }
    JIKAN_FAILS.store(0, Ordering::Relaxed);
    Some(out)
}

/// One Jikan request, JIKAN_GAP after the last (builds run one at a time).
/// Ok(None): Jikan answered that it has nothing (404 and the like).
fn jikan_get(url: &str) -> Result<Option<Value>, String> {
    for attempt in 0..3 {
        std::thread::sleep(JIKAN_GAP);
        match jikan_agent().get(url).set("Accept", "application/json").call() {
            Ok(r) => {
                let text = r.into_string().map_err(|e| e.to_string())?;
                return serde_json::from_str(&text).map(Some).map_err(|e| format!("unreadable answer: {e}"));
            }
            Err(ureq::Error::Status(429, r)) if attempt < 2 => {
                let secs = r.header("Retry-After").and_then(|s| s.parse::<u64>().ok()).unwrap_or(2).clamp(1, 30);
                std::thread::sleep(Duration::from_secs(secs));
            }
            Err(ureq::Error::Status(code, _)) if code == 429 || code >= 500 => return Err(format!("HTTP {code}")),
            Err(ureq::Error::Status(_, _)) => return Ok(None),
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("rate limited".into())
}

/// The episodes on one page of Jikan's answer: {"data": [...], "pagination": ...}.
fn mal_page(v: &Value) -> Vec<MalEpisode> {
    let mut out = Vec::new();
    for e in v.get("data").and_then(Value::as_array).into_iter().flatten() {
        // An episode's "mal_id" is its number on MyAnimeList (Jikan reads it
        // from the page's episode-number column).
        let Some(n) = e.get("mal_id").and_then(Value::as_u64).filter(|n| (1..=10_000).contains(n)) else { continue };
        let s = |k: &str| e.get(k).and_then(Value::as_str).unwrap_or("").trim().to_string();
        let yes = |k: &str| e.get(k).and_then(Value::as_bool).unwrap_or(false);
        out.push(MalEpisode {
            n: n as u32,
            title: s("title"),
            title_romaji: s("title_romanji"),
            title_ja: s("title_japanese"),
            aired: iso_date(&s("aired")),
            filler: yes("filler"),
            recap: yes("recap"),
        });
    }
    out
}

/// "2015-01-09T00:00:00+00:00" -> "2015-01-09" (anything else: "").
fn iso_date(s: &str) -> String {
    let b = s.as_bytes();
    let digits = |r: std::ops::Range<usize>| b.get(r).is_some_and(|d| d.iter().all(u8::is_ascii_digit));
    if digits(0..4) && b.get(4) == Some(&b'-') && digits(5..7) && b.get(7) == Some(&b'-') && digits(8..10) {
        s[..10].to_string()
    } else {
        String::new()
    }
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
        let e1 = &eps[0];
        assert_eq!(e1.n, 1);
        assert_eq!(e1.info.aired, "2023-09-29");
        assert!(!e1.info.synopsis.is_empty() && !e1.names.is_empty());
    }

    fn names_of(list: &[(u32, &str)]) -> BTreeMap<u32, Vec<String>> {
        list.iter().map(|(n, t)| (*n, vec![t.to_string()])).collect()
    }

    #[test]
    fn another_seasons_list_is_left_out() {
        // Tokyo Ghoul √A on AniList carries Tokyo Ghoul's titles; Kitsu has √A's.
        let ours = [(1, "Tragedy"), (2, "Incubation"), (3, "Dove"), (4, "Supper"), (5, "Scars"), (6, "Cloudburst")];
        let kitsu = names_of(&[(1, "New Surge"), (2, "Dancing Flowers"), (3, "Hangman"), (4, "Deeper Layers"), (5, "Rift"), (6, "Thousand Paths")]);
        assert_eq!(list_check(&ours, &kitsu).map(|c| c.0), Some(0));
        assert_eq!(list_is_own(list_check(&ours, &kitsu)), Some(false));
        // Tokyo Ghoul itself: Kitsu names it in romaji and English.
        let mut own = names_of(&[(1, "Tragedy"), (2, "Incubation"), (3, "Dove"), (4, "Supper"), (5, "Scars")]);
        own.get_mut(&1).unwrap().insert(0, "Higeki".into());
        assert_eq!(list_is_own(list_check(&ours, &own)), Some(true));
    }

    #[test]
    fn a_shows_names_in_every_title_dont_make_a_match() {
        // Kaguya-sama's third season on AniList carries the first's titles.
        let ours = [
            (1, "I Will Make You Invite Me to a Movie / Kaguya Wants to Be Stopped / Kaguya Wants It"),
            (2, "Kaguya Wants to Trade / Chika Wants to Go Somewhere / Miyuki Wants to Hide His Ignorance"),
            (3, "Miyuki Shirogane Still Hasn't Done It / Kaguya Wants to Be Figured Out / Kaguya Wants to Walk"),
            (4, "Kaguya Wants Affection / The Student Council Wants It to Be Said / Kaguya Wants Him to Send It / Miyuki Shirogane Wants to Talk"),
            (5, "Kaguya Wants to Handle It / Miyuki Shirogane Wants to Show Off / Kaguya Wants to Be Covered"),
            (6, "Yu Ishigami Wants to Live / Chika Fujiwara Wants to Test You / Kaguya Wants to Be Noticed"),
        ];
        let third = names_of(&[
            (1, "Miko Iino Wants to Be Soothed / Kaguya Doesn’t Realize / Chika Fujiwara Wants to Battle"),
            (2, "Miyuki Shirogane Wants to Mediate / Kaguya Wants to Distract Him / Kaguya Preemptively Strikes"),
            (3, "Nagisa Kashiwagi Wants to Kill / Maki Shijo Wants to Take Action / Miyuki Shirogane Wants to Be Believed"),
            (4, "Kaguya Shinomiya's Impossible Demand: \"A Cowrie a Swallow Gave Birth To\" Part 1 / Yu Ishigami Wants to Prove Himself Worthy / Chika Fujiwara Wants to Stay Over"),
            (5, "Chika Fujiwara Wants to Beat a Rhythm / Ai Hayasaka Wants to Talk / Maki Shijo Wants Some Help"),
            (6, "The Student Council Wants to Move Forward / Miyuki Shirogane Wants to Make Her Confess, Part 2 / Miyuki Shirogane Wants to Make Her Confess, Part 3"),
        ]);
        let check = list_check(&ours, &third);
        assert_eq!(list_is_own(check), Some(false), "{check:?}");
        // The first season's own names: every one.
        assert_eq!(list_check(&ours, &names_of(&ours)), Some((6, 6, 0)));
    }

    #[test]
    fn a_list_numbered_on_from_the_last_season_still_lines_up() {
        // AniList numbers a second season 26-50, MyAnimeList 1-25 (made-up titles).
        let ours = [(26, "Birdman in Golem Paradise"), (27, "Clouds Over the Harbor"), (28, "Lanterns at Midnight")];
        let mal = names_of(&[(1, "Birdman in Golem Paradise"), (2, "Clouds Over the Harbor"), (3, "Lanterns at Midnight"), (4, "Quiet Rivers")]);
        assert_eq!(list_check(&ours, &mal), Some((3, 3, -25)));
        // Too few on either side to tell.
        assert_eq!(list_check(&ours[..2], &mal), None);
        assert_eq!(list_check(&ours, &names_of(&[(1, "Birdman in Golem Paradise")])), None);
    }

    /// Hits api.jikan.moe. Run: cargo test -p vrv jikan_live -- --ignored --nocapture
    #[test]
    #[ignore]
    fn jikan_live() {
        // Tokyo Ghoul √A on MyAnimeList: its own titles, not Tokyo Ghoul's.
        let eps = mal_episodes(27899).expect("Jikan answers");
        println!("{} episodes, first {:?}", eps.len(), eps.first());
        assert_eq!(eps.len(), 12);
        assert_eq!(eps[0].n, 1);
        assert!(eps[0].aired.starts_with("2015-01"), "{}", eps[0].aired);
        assert!(!crate::names::alike(&eps[0].title, "Tragedy"), "{}", eps[0].title);
    }

    /// Jikan's answer as its published API spec describes it (api-docs.json:
    /// anime_episodes + pagination).
    #[test]
    fn jikan_page_reads() {
        let v: Value = serde_json::from_str(
            r#"{"pagination":{"last_visible_page":2,"has_next_page":true},"data":[
                {"mal_id":1,"url":null,"title":"New Surge","title_japanese":"新章","title_romanji":"Shinshou","aired":"2015-01-09T00:00:00+00:00","score":4.1,"filler":false,"recap":false,"forum_url":null},
                {"mal_id":2,"url":null,"title":"Dancing Flowers","title_japanese":null,"title_romanji":null,"aired":null,"score":null,"filler":true,"recap":true,"forum_url":null},
                {"mal_id":0,"title":"not an episode"},
                {"title":"no number"}]}"#,
        )
        .unwrap();
        let eps = mal_page(&v);
        assert_eq!(eps.len(), 2);
        assert_eq!(eps[0], MalEpisode { n: 1, title: "New Surge".into(), title_romaji: "Shinshou".into(), title_ja: "新章".into(), aired: "2015-01-09".into(), filler: false, recap: false });
        assert_eq!((eps[1].n, eps[1].title_ja.as_str(), eps[1].aired.as_str(), eps[1].filler, eps[1].recap), (2, "", "", true, true));
        assert_eq!(v.pointer("/pagination/has_next_page").and_then(Value::as_bool), Some(true));
        for (s, want) in [("2015-01-09", "2015-01-09"), ("2015-1-9", ""), ("", ""), ("２０１５-01-09", ""), ("2015-01-09T00:00:00+00:00", "2015-01-09")] {
            assert_eq!(iso_date(s), want, "{s}");
        }
    }
}

pub(crate) fn download(agent: &ureq::Agent, url: &str, path: &Path) -> bool {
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

/// How well AniList's episode titles for an entry (`ours`, by number) match
/// MyAnimeList's and Kitsu's names for its episodes (`names`; any of an
/// episode's names counts): (episodes alike, out of how many, at what
/// offset). Episode n is compared with episode n + offset, the offset that
/// lines up most: the lists can number from different starts (Shangri-La
/// Frontier's second season is 26-50 on AniList, 1-25 on MyAnimeList).
/// None when either side has too few titles to tell.
fn list_check(ours: &[(u32, &str)], names: &BTreeMap<u32, Vec<String>>) -> Option<(usize, usize, i64)> {
    let theirs: Vec<(u32, Vec<(HashSet<String>, &str)>)> =
        names.iter().filter(|(_, v)| !v.is_empty()).map(|(n, v)| (*n, v.iter().map(|x| (name_words(x), x.as_str())).collect())).collect();
    if ours.len() < 3 || theirs.len() < 3 {
        return None;
    }
    let mut by_offset: BTreeMap<i64, usize> = BTreeMap::new();
    for &(a, t) in ours {
        let w = name_words(t);
        for (r, variants) in &theirs {
            if variants.iter().any(|(x, n)| names_alike(&w, x, t, n)) {
                *by_offset.entry(i64::from(*r) - i64::from(a)).or_default() += 1;
            }
        }
    }
    let (offset, matched) = by_offset.into_iter().max_by_key(|&(k, m)| (m, std::cmp::Reverse(k.abs()))).unwrap_or((0, 0));
    Some((matched, ours.len().min(theirs.len()), offset))
}

/// AniList's list is the entry's own when two in five of its episodes match
/// (list_check). Checked against Kitsu on 68 of AniList's lists on
/// 2026-12-10, 35 of them another season's (Tokyo Ghoul √A, Attack on
/// Titan, Demon Slayer and My Hero Academia sequels carrying their first
/// season's titles; Rurouni Kenshin (1996) the 2023 remake's): the entry's
/// own matched 68-100%, the others 0-25% (Kaguya-sama's formulaic titles,
/// all "Kaguya Wants to...", the most).
fn list_is_own(check: Option<(usize, usize, i64)>) -> Option<bool> {
    check.map(|(matched, of, _)| matched * 5 >= of * 2)
}

/// A name's words for list_is_own: lowercase, three letters or more (or a
/// number), the most common ones aside.
pub(crate) fn name_words(t: &str) -> HashSet<String> {
    const COMMON: &[&str] = &["the", "and", "for", "with", "from", "you", "your", "are", "was", "his", "her", "its", "that", "this", "not", "but", "into"];
    t.split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 3 || (!w.is_empty() && w.bytes().all(|b| b.is_ascii_digit())))
        .map(str::to_lowercase)
        .filter(|w| !COMMON.contains(&w.as_str()))
        .collect()
}

/// Two names of an episode read alike: half the words of the shorter are the
/// other's too, and two at least when both have two or more (a character's
/// name in common, "Kenshin", doesn't make it the same episode).
pub(crate) fn names_alike(x: &HashSet<String>, y: &HashSet<String>, a: &str, b: &str) -> bool {
    if x.is_empty() || y.is_empty() {
        let squash = |t: &str| t.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
        return squash(a) == squash(b);
    }
    let both = x.intersection(y).count();
    let small = x.len().min(y.len());
    both * 2 >= small && (both >= 2 || small == 1)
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

/// "S01E05 - The Raid", "E252 - Byakuya": a name that starts with the
/// episode's number (as VRV's renamer names episodes) carries no show.
pub(crate) fn leads_with_episode(title: &str) -> bool {
    let b = title.trim_start().as_bytes();
    let digits = |from: usize| b.get(from..).map_or(0, |r| r.iter().take_while(|c| c.is_ascii_digit()).count());
    let at = match b.first().map(u8::to_ascii_lowercase) {
        Some(b's') => {
            let s = digits(1);
            if s == 0 || !b.get(1 + s).is_some_and(|c| c.eq_ignore_ascii_case(&b'e')) {
                return false;
            }
            2 + s
        }
        Some(b'e') => 1,
        _ => return false,
    };
    let n = digits(at);
    n > 0 && !b.get(at + n).is_some_and(u8::is_ascii_alphanumeric)
}

/// The show a folder's name gives: its own, or for a season's folder
/// ("Season 02", "Season 1 - The Substitute") the folder above it with the
/// season, as a season's name alone isn't the show's:
/// "Shangri-La Frontier (2023)\Season 02" -> "Shangri-La Frontier Season 2".
pub fn folder_show_name(key: &str, folder_title: &str) -> String {
    let path = std::path::Path::new(key);
    let name_of = |p: &std::path::Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let own = name_of(path);
    let Some(season) = crate::series::season_named(&own).filter(|_| crate::series::is_generic(&own)) else {
        return folder_title.to_string();
    };
    let up = path.parent().map(name_of).unwrap_or_default();
    let show = crate::series::series_name(&up);
    if show.trim().is_empty() || crate::series::is_generic(&up) {
        return folder_title.to_string();
    }
    if season > 1 { format!("{show} Season {season}") } else { show }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fix match in VRV and on the server's pages: the newest word counts.
    #[test]
    fn the_newest_pick_counts() {
        let pick = |id, picked| ShowMeta { id: Some(id), manual: true, picked, fetched: 50, ..Default::default() };
        let found = |id, picked| ShowMeta { id: Some(id), picked, fetched: 900, ..Default::default() };
        let none = |picked| ShowMeta { manual: true, not_found: true, picked, ..Default::default() };
        // Nothing said here yet: it comes over, from before the time was kept, too.
        assert!(ShowMeta::takes_over(None, &pick(1, 100)) && ShowMeta::takes_over(Some(&found(2, 0)), &pick(1, 100)) && ShowMeta::takes_over(Some(&found(2, 0)), &pick(1, 0)));
        // What was only found by its name never does.
        assert!(!ShowMeta::takes_over(None, &found(1, 0)) && !ShowMeta::takes_over(Some(&pick(2, 100)), &found(1, 0)));
        // Two picks, "none of these", and "by its name again".
        assert!(ShowMeta::takes_over(Some(&pick(2, 100)), &pick(1, 101)) && !ShowMeta::takes_over(Some(&pick(2, 101)), &pick(1, 100)));
        assert!(!ShowMeta::takes_over(Some(&pick(1, 100)), &pick(1, 200)));
        assert!(ShowMeta::takes_over(Some(&pick(1, 100)), &none(101)) && !ShowMeta::takes_over(Some(&none(101)), &pick(1, 100)));
        assert!(ShowMeta::takes_over(Some(&pick(1, 100)), &found(1, 101)) && !ShowMeta::takes_over(Some(&found(1, 101)), &pick(1, 100)));
        // Its info read again is no new word; another pick is.
        let mut s = MetaStore { path: std::env::temp_dir().join(format!("vrv-picks-{}.json", std::process::id())), ..Default::default() };
        s.accept("a", pick(1, 100));
        s.accept("a", pick(1, 0));
        assert_eq!(s.shows["a"].picked, 100);
        s.accept("a", pick(2, 0));
        assert!(s.shows["a"].picked > 100);
        s.accept("b", found(1, 70));
        s.accept("b", found(3, 0));
        assert_eq!((s.shows["b"].picked, s.shows["b"].decided()), (70, 70));
        let _ = std::fs::remove_file(&s.path);
    }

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
            Job::Lookup { key: "k".into(), wanted: Wanted { names: vec!["show".into()], ..Default::default() }, had: None },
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
                Job::Lookup { wanted, .. } => format!("lookup {}", wanted.query()),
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

    /// Live (AniList, Kitsu, and MyAnimeList when Jikan answers): each
    /// entry's AniList list kept or left out, by its titles in the result.
    /// cargo test -p vrv live_list_check -- --ignored --nocapture
    #[test]
    #[ignore]
    fn live_list_check() {
        let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(20)).build();
        let dir = std::env::temp_dir().join(format!("vrv-list-test-{}", std::process::id()));
        let q = format!("query($id:Int){{Media(id:$id,type:ANIME){{{MEDIA_FIELDS}}}}}");
        // (AniList id, a title from its AniList list, whether the list is its own)
        let cases = [
            (20605, "Tragedy", true),            // Tokyo Ghoul
            (20850, "Tragedy", false),           // Tokyo Ghoul √A: Tokyo Ghoul's titles
            (100240, "Tragedy", false),          // Tokyo Ghoul:re: the same
            (161645, "Maomao and Maomao", false), // The Apothecary Diaries: season 2's (25-48)
            (45, "Kenshin - Himura Battosai", false), // Rurouni Kenshin (1996): the 2023 remake's titles
        ];
        for (id, title, own) in cases {
            std::thread::sleep(MIN_GAP);
            let v = graphql(&agent, &q, json!({ "id": id })).expect("AniList answers");
            let meta = build(&agent, &dir, &v["data"]["Media"], "", false);
            let first: Vec<_> = meta.episode_titles.iter().take(3).collect();
            println!("{id} {}: {} titles, mal_missed={}, first {first:?}", meta.title, meta.episode_titles.len(), meta.mal_missed);
            assert_eq!(meta.episode_titles.values().any(|t| t == title), own, "{id} {}", meta.title);
            // The others' titles fill in (Kitsu has 9 of Tokyo Ghoul:re's 12).
            assert!(meta.episode_titles.len() >= 9, "{id}: the others fill the titles");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn what_was_found_the_old_way_is_looked_up_once() {
        let mut store = MetaStore { enabled: true, ..Default::default() };
        let now = crate::library::now();
        let found = |looked, manual| ShowMeta { id: Some(136), manual, looked, fetched: now, details_checked: true, details_version: DETAILS_VERSION, ..Default::default() };
        store.shows.insert("old".into(), found(0, false));
        store.shows.insert("new".into(), found(find::READS, false));
        store.shows.insert("mine".into(), found(0, true));
        store.shows.insert("details".into(), ShowMeta { details_version: 1, ..found(0, false) });
        store.shows.insert("extras".into(), found(0, false));
        let of = |k: &str| (k.to_string(), Wanted { names: vec!["Show".into()], kind: (k == "extras").then_some(crate::series::Kind::Extras), ..Default::default() });
        let all: Vec<(String, Wanted)> = ["old", "new", "mine", "details", "extras", "none"].map(of).into();
        let (tx, rx) = std::sync::mpsc::channel();
        assert_eq!(store.queue_missing(&all, &tx), 3);
        let asked: Vec<(String, Option<i64>)> = rx.try_iter().map(|j| match j { Job::Lookup { key, had, .. } => (key, had), _ => panic!("a lookup") }).collect();
        // What it had counts only when its details are up to date, too.
        assert_eq!(asked, [("old".to_string(), Some(136)), ("details".to_string(), None), ("none".to_string(), None)]);
        assert_eq!(store.shows["old"].looked, 0);
    }

    #[test]
    fn names_that_start_with_the_episode() {
        for (t, yes) in [("S01E05 - The Raid", true), ("E252 - Byakuya", true), ("s2e3", true), ("Episode 5", false), ("86 - Eighty Six - 05", false), ("Solo Leveling S01E01", false), ("Steins;Gate 0 - 01", false), ("Eighty Six - 05", false)] {
            assert_eq!(leads_with_episode(t), yes, "{t}");
        }
    }
}
