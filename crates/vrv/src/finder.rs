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
    category: Option<String>,
    pub busy: bool,
    status: Option<(String, bool)>,
    hits: Vec<search::Hit>,
}

impl Finder {
    /// Reads the plugins folder again (when the page opens, and when a file
    /// in it changes).
    pub fn reload(&mut self) {
        self.seen = folder();
        let (plugins, broken) = search::plugins(&plugins_dir());
        let keep = self.plugin().map(|p| p.path.clone());
        self.plugins = plugins;
        self.broken = broken;
        self.plugin = keep.and_then(|k| self.plugins.iter().position(|p| p.path == k)).unwrap_or(0);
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
        if (i as usize) < self.plugins.len() {
            self.plugin = i as usize;
            self.category = None;
        }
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
    #[test]
    fn dates() {
        assert_eq!(super::date(0), "1970-01-01");
        assert_eq!(super::date(1_732_900_000), "2024-11-29");
        assert_eq!(super::date(951_782_400), "2000-02-29");
    }
}
