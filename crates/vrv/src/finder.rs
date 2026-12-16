//! The Downloads page's search: the search plugins you add (crates/search:
//! site descriptions and scripts) in <data dir>\plugins, run with web
//! requests held to the torrents' network.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use slint::{ModelRc, VecModel};

use crate::{DlHit, DlSearch, Opt};

pub fn plugins_dir() -> PathBuf {
    crate::library::data_dir().join("plugins")
}

/// What the plugins folder holds: each plugin file's name, size and when it
/// was written. VRV lists the plugins again when this changes.
type Folder = Vec<(String, u64, Option<std::time::SystemTime>)>;

fn folder() -> Folder {
    let Ok(entries) = std::fs::read_dir(plugins_dir()) else { return Vec::new() };
    let mut files: Folder = entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("toml") || x.eq_ignore_ascii_case("lua")))
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((e.file_name().to_string_lossy().into_owned(), m.len(), m.modified().ok()))
        })
        .collect();
    files.sort();
    files
}

#[derive(Default)]
pub struct Finder {
    pub plugins: Vec<search::Plugin>,
    /// Plugins that didn't load, with why.
    pub broken: Vec<String>,
    /// The plugins folder as it was when they were listed.
    seen: Folder,
    plugin: usize,
    /// The file name of the plugin chosen last (kept in library.json): a new
    /// start, or a plugin put in the folder, doesn't change the choice.
    pub chosen: String,
    category: Option<String>,
    /// The plugin (by path) and category shown before a film's or show's
    /// Find switched them (see use_for_films).
    saved: Option<(Option<PathBuf>, Option<String>)>,
    pub busy: bool,
    status: Option<(String, bool)>,
    hits: Vec<search::Hit>,
}

impl Finder {
    /// `chosen`: the file name of the plugin chosen last.
    pub fn new(chosen: String) -> Self {
        Self { chosen, ..Default::default() }
    }

    /// Reads the plugins folder again (when the page opens, and when a file
    /// in it changes).
    pub fn reload(&mut self) {
        self.seen = folder();
        let (plugins, broken) = search::plugins(&plugins_dir());
        let shown = self.plugin().map(|p| p.path.clone());
        self.plugins = plugins;
        self.broken = broken;
        self.plugin = which(&self.plugins, shown.as_deref(), &self.chosen);
    }

    /// A plugin was added, changed or removed since they were listed. Then
    /// they are listed again, and the line under the search box says how
    /// that went (not what the last search did).
    pub fn reload_if_changed(&mut self) -> bool {
        if self.busy || folder() == self.seen {
            return false;
        }
        self.reload();
        self.status = None;
        true
    }

    pub fn plugin(&self) -> Option<&search::Plugin> {
        self.plugins.get(self.plugin)
    }

    pub fn choose_plugin(&mut self, i: i32) {
        if let Some(p) = usize::try_from(i).ok().and_then(|i| self.plugins.get(i)) {
            self.chosen = file_name(p);
            self.plugin = i as usize;
            self.category = None;
        }
    }

    /// Find for a film or a show (from TMDB) uses the plugin chosen last for
    /// those (`chosen`, a file name); without one, or when it's gone, one
    /// that finds by IMDb id unless the one shown does. The plugin shown
    /// before is put back by `restore` when that Find closes, and the anime
    /// choice (`self.chosen`) stays as it is.
    pub fn use_for_films(&mut self, chosen: &str) {
        if self.saved.is_none() {
            self.saved = Some((self.plugin().map(|p| p.path.clone()), self.category.clone()));
        }
        let named = |p: &search::Plugin| !chosen.is_empty() && file_name(p).eq_ignore_ascii_case(chosen);
        let by_imdb = || if self.plugin().is_some_and(|p| p.by_imdb) { None } else { self.plugins.iter().position(|p| p.by_imdb) };
        if let Some(i) = self.plugins.iter().position(named).or_else(by_imdb) {
            self.plugin = i;
            self.category = None;
        }
    }

    /// A plugin picked in a film's or show's Find: shown now, and its file
    /// name returned to keep for films and TV.
    pub fn pick_for_films(&mut self, i: i32) -> Option<String> {
        let p = usize::try_from(i).ok().and_then(|i| self.plugins.get(i))?;
        let name = file_name(p);
        self.plugin = i as usize;
        self.category = None;
        Some(name)
    }

    /// The plugin and category shown before a film's or show's Find.
    pub fn restore(&mut self) {
        let Some((path, category)) = self.saved.take() else { return };
        self.plugin = which(&self.plugins, path.as_deref(), &self.chosen);
        self.category = category;
    }

    pub fn choose_category(&mut self, i: i32) {
        if let Some(c) = self.categories().get(i as usize) {
            self.category = Some(c.clone());
        }
    }

    /// The plugin's categories: "anime" first when it has one (VRV is for anime).
    fn categories(&self) -> Vec<String> {
        let mut c = self.plugin().map(|p| p.categories.clone()).unwrap_or_default();
        if c.is_empty() {
            c.push("all".into());
        }
        if let Some(i) = c.iter().position(|x| x == "anime") {
            let a = c.remove(i);
            c.insert(0, a);
        }
        c
    }

    pub fn category(&self) -> String {
        self.category.clone().unwrap_or_else(|| self.categories()[0].clone())
    }

    pub fn set_status(&mut self, text: String, warn: bool) {
        self.status = Some((text, warn));
    }

    pub fn done(&mut self, r: anyhow::Result<Vec<search::Hit>>) {
        self.busy = false;
        match r {
            Ok(mut hits) => {
                hits.sort_by(|a, b| b.seeds.cmp(&a.seeds));
                self.status = Some((
                    match hits.len() {
                        0 => "Nothing found.".into(),
                        n => format!("{n} result{}{}", if n == 1 { "" } else { "s" }, if n > 50 { " (the 50 with the most seeders shown)" } else { "" }),
                    },
                    false,
                ));
                hits.truncate(50);
                self.hits = hits;
            }
            Err(e) => {
                self.hits.clear();
                self.status = Some((format!("The search didn’t work: {e:#}"), true));
            }
        }
    }

    pub fn view(&self) -> DlSearch {
        let cats = self.categories();
        let cat = self.category();
        let (mut status, mut warn) = self.status.clone().unwrap_or_default();
        if status.is_empty() && !self.broken.is_empty() {
            status = format!("Skipped a plugin: {}", self.broken.join("; "));
            warn = true;
        }
        DlSearch {
            has_plugins: !self.plugins.is_empty(),
            folder: plugins_dir().to_string_lossy().into_owned().into(),
            plugins: ModelRc::new(VecModel::from(
                self.plugins.iter().map(|p| Opt { value: p.name.as_str().into(), label: p.name.as_str().into() }).collect::<Vec<_>>(),
            )),
            plugin_index: self.plugin as i32,
            cat_index: cats.iter().position(|c| *c == cat).unwrap_or(0) as i32,
            cats: ModelRc::new(VecModel::from(cats.iter().map(|c| Opt { value: c.as_str().into(), label: title(c).into() }).collect::<Vec<_>>())),
            busy: self.busy,
            status: status.into(),
            warn,
            hits: ModelRc::new(VecModel::from(self.hits.iter().map(hit_row).collect::<Vec<_>>())),
        }
    }
}

/// The plugin to show after listing them: the one shown before if it's still
/// there, else the one chosen last (by file name), else the first.
fn which(plugins: &[search::Plugin], shown: Option<&std::path::Path>, chosen: &str) -> usize {
    let named = |p: &search::Plugin| !chosen.is_empty() && p.path.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(chosen));
    shown.and_then(|s| plugins.iter().position(|p| p.path == s)).or_else(|| plugins.iter().position(named)).unwrap_or(0)
}

fn file_name(p: &search::Plugin) -> String {
    p.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn title(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

fn hit_row(h: &search::Hit) -> DlHit {
    DlHit { name: h.name.as_str().into(), info: hit_info(h).into(), link: h.link.as_str().into(), page: h.page.as_str().into() }
}

/// "1.4 GiB · 120 seeders · 4 leechers · 2026-11-29".
pub fn hit_info(h: &search::Hit) -> String {
    // The site's own size text ("1.4 GiB"), so it matches the site.
    let mut info = vec![if !h.size.trim().is_empty() && h.size.parse::<u64>().is_err() { h.size.clone() } else { crate::torrents::size(h.bytes) }];
    if h.seeds >= 0 {
        info.push(format!("{} seeder{}", h.seeds, if h.seeds == 1 { "" } else { "s" }));
    }
    if h.leech >= 0 {
        info.push(format!("{} leecher{}", h.leech, if h.leech == 1 { "" } else { "s" }));
    }
    if h.date > 0 {
        info.push(date(h.date));
    }
    info.join(" · ")
}

/// Unix time -> "2026-11-29" (UTC).
fn date(t: i64) -> String {
    // Civil-from-days (Howard Hinnant's algorithm).
    let z = t.div_euclid(86_400) + 719_468;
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

/// Runs one search on a worker thread; the plugin's pages come through a web
/// client held to `interface` (None: any network).
pub fn run(plugin: &search::Plugin, query: &str, category: &str, interface: Option<&str>) -> anyhow::Result<Vec<search::Hit>> {
    let client = Arc::new(torrent::http::Client::new(interface, Duration::from_secs(20))?);
    let fetch: search::Fetch = Arc::new(move |url: &str| client.get_text(url, search::MAX_PAGE));
    search::search(plugin, query, category, fetch)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    #[test]
    fn dates() {
        assert_eq!(super::date(0), "1970-01-01");
        assert_eq!(super::date(1_732_900_000), "2024-11-29");
        assert_eq!(super::date(951_782_400), "2000-02-29");
    }

    #[test]
    fn the_plugin_chosen_last_stays_chosen() {
        let list = |names: &[&str]| -> Vec<search::Plugin> {
            names.iter().map(|n| search::Plugin { path: format!(r"C:\p\{n}").into(), name: n.to_string(), categories: Vec::new(), by_imdb: false }).collect()
        };
        let before = list(&["nekoBT.toml", "nyaasi.toml"]);
        // Films and shows added: comet.toml now comes first in the folder.
        let after = list(&["comet.toml", "nekoBT.toml", "nyaasi.toml", "torrentio.toml"]);
        // Nothing chosen yet: the first.
        assert_eq!(super::which(&before, None, ""), 0);
        assert_eq!(super::which(&after, None, ""), 0);
        // A new start: the one chosen last, by file name, in any case.
        assert_eq!(super::which(&after, None, "nyaasi.toml"), 2);
        assert_eq!(super::which(&after, None, "NEKOBT.TOML"), 1);
        // While VRV is open the one on screen stays, even with another saved.
        assert_eq!(super::which(&after, Some(before[1].path.as_path()), "nekoBT.toml"), 2);
        // The chosen file was removed: the first.
        assert_eq!(super::which(&after, None, "gone.toml"), 0);
        assert_eq!(super::which(&[], None, "nyaasi.toml"), 0);
    }

    #[test]
    fn films_and_shows_keep_their_own_plugin() {
        let plugin = |n: &str, by_imdb: bool| search::Plugin { path: format!(r"C:\p\{n}").into(), name: n.into(), categories: Vec::new(), by_imdb };
        let all = vec![plugin("comet.toml", true), plugin("nekoBT.toml", false), plugin("nyaasi.toml", false), plugin("torrentio.toml", true)];
        let mut f = super::Finder { plugins: all, chosen: "nyaasi.toml".into(), ..Default::default() };
        f.plugin = 2;
        f.choose_category(0);
        // Nothing kept for films yet: the first that finds by IMDb id.
        f.use_for_films("");
        assert_eq!(f.plugin().unwrap().name, "comet.toml");
        // Picked in that Find: kept for films, the anime choice stays.
        assert_eq!(f.pick_for_films(3).as_deref(), Some("torrentio.toml"));
        assert_eq!(f.chosen, "nyaasi.toml");
        // Closed: Nyaa again, with its category.
        f.restore();
        assert_eq!(f.plugin().unwrap().name, "nyaasi.toml");
        assert_eq!(f.category(), "all");
        // Next time: the one kept for films.
        f.use_for_films("TORRENTIO.toml");
        assert_eq!(f.plugin().unwrap().name, "torrentio.toml");
        f.restore();
        // One shown that finds by IMDb id already stays when none is kept.
        f.plugin = 0;
        f.use_for_films("");
        assert_eq!(f.plugin().unwrap().name, "comet.toml");
        f.restore();
        assert_eq!(f.plugin().unwrap().name, "comet.toml");
        // No plugin finds by IMDb id: the one shown stays.
        let mut g = super::Finder { plugins: vec![plugin("nyaasi.toml", false)], ..Default::default() };
        g.use_for_films("");
        assert_eq!(g.plugin().unwrap().name, "nyaasi.toml");
    }

    /// Every plugin in a folder against its real site, the way Search runs
    /// it, held to the torrents' network (it won't run over any other).
    /// Prints each address asked and the results with the most seeders. Run:
    ///   VRV_TEST_PLUGINS=<a folder of plugin files> VRV_TEST_QUERY="Dune;Show S01E01"
    ///   [VRV_TEST_INTERFACE=<network, default ProtonVPN>]
    ///   [VRV_TEST_SAVE=<a folder for each answer, for a_plugin_file_on_a_saved_answer>]
    ///   cargo test -p vrv live_search -- --ignored --nocapture
    #[test]
    #[ignore]
    fn live_search() {
        let dir = std::path::PathBuf::from(std::env::var("VRV_TEST_PLUGINS").expect("VRV_TEST_PLUGINS"));
        let queries = std::env::var("VRV_TEST_QUERY").expect("VRV_TEST_QUERY");
        let net = std::env::var("VRV_TEST_INTERFACE").unwrap_or_else(|_| "ProtonVPN".into());
        assert!(torrent::net::find(&net).is_some_and(|a| a.usable()), "{net} isn't connected, and these searches only go over it");
        let (list, broken) = search::plugins(&dir);
        assert!(broken.is_empty(), "{broken:?}");
        assert!(!list.is_empty(), "no plugins in {}", dir.display());
        let client = Arc::new(torrent::http::Client::new(Some(&net), Duration::from_secs(20)).unwrap());
        let save = std::env::var_os("VRV_TEST_SAVE").map(std::path::PathBuf::from);
        let saved = Arc::new(std::sync::atomic::AtomicU32::new(0));
        for p in &list {
            for q in queries.split(';').map(str::trim).filter(|q| !q.is_empty()) {
                println!("\n{} / “{q}”", p.name);
                let (c, save, saved) = (client.clone(), save.clone(), saved.clone());
                let fetch: search::Fetch = Arc::new(move |url: &str| {
                    let t = Instant::now();
                    let r = c.get_text(url, search::MAX_PAGE);
                    let how = match &r {
                        Ok(body) => format!("{} bytes", body.len()),
                        Err(e) => format!("failed: {e:#}"),
                    };
                    println!("  asked {url}\n    {how} in {} ms", t.elapsed().as_millis());
                    if let (Some(dir), Ok(body)) = (&save, &r) {
                        let file = dir.join(format!("{:03}.txt", saved.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
                        std::fs::create_dir_all(dir).and_then(|_| std::fs::write(&file, body)).unwrap();
                        println!("    saved as {}", file.display());
                    }
                    r
                });
                match search::search(p, q, "all", fetch) {
                    Ok(mut hits) => {
                        hits.sort_by_key(|h| std::cmp::Reverse(h.seeds));
                        let trackers = hits.iter().filter(|h| h.link.contains("&tr=")).count();
                        println!("  {} result(s), {trackers} with trackers in the magnet", hits.len());
                        for h in hits.iter().take(5) {
                            let link: String = h.link.chars().take(60).collect();
                            println!("    {} | {} | {link}…", h.name, super::hit_info(h));
                        }
                    }
                    Err(e) => println!("  error: {e:#}"),
                }
            }
        }
    }
}
