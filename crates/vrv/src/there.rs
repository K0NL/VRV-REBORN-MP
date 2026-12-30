//! Downloads > Download to: The server. The connected server (far.rs) fetches
//! the torrents itself, over its own network, into its own library; VRV hands
//! them over, shows its list and steers it. Nothing falls back to this PC:
//! what the server can't take isn't downloaded.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use slint::{ModelRc, SharedString, VecModel};

use crate::far::{self, Body, Trouble};
use crate::torrents::{size, speed};
use crate::{DlFile, DlPick, DlPickFile, DlRow, Opt};

/// The largest .torrent file the server takes.
const LARGEST: u64 = 24 << 20;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct List {
    /// Its network, in words.
    pub say: String,
    /// "on", "start", "wait", or "shut" when only its own settings help.
    pub net: String,
    pub items: Vec<Item>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Item {
    pub hash: String,
    pub name: String,
    /// "checking", "loading", "sharing", "paused", "failed".
    at: String,
    problem: String,
    done: u64,
    total: u64,
    shared: u64,
    down: u64,
    up: u64,
    peers: u32,
    pub finished: bool,
    pub files: Vec<File>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct File {
    index: usize,
    name: String,
    len: u64,
    done: u64,
    wanted: bool,
    video: bool,
    /// The server's library has it by this id.
    pub id: String,
}

impl File {
    pub fn whole(&self) -> bool {
        self.len > 0 && self.done >= self.len
    }
}

/// What a torrent was looked for as: by that the server ticks its files and
/// finds its show.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Aim {
    pub title: String,
    /// "anilist-21", "movie-11", "tv-1396".
    pub is: String,
    pub films_tv: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub season: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub episode: Option<u32>,
}

impl Aim {
    fn query(&self) -> Vec<(&'static str, String)> {
        let mut q = vec![("title", self.title.clone()), ("is", self.is.clone()), ("films_tv", self.films_tv.to_string())];
        q.extend(self.season.map(|n| ("season", n.to_string())));
        q.extend(self.episode.map(|n| ("episode", n.to_string())));
        q
    }
}

/// A torrent's files on the server, waiting for you to choose, and where
/// they can go there.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Pick {
    step: String,
    why: String,
    /// Its place in the server's list, when it's there already.
    pub hash: String,
    #[serde(skip)]
    pub key: String,
    name: String,
    files: Vec<PickFile>,
    pub note: Option<String>,
    spots: Vec<Spot>,
    first: String,
    /// So many of the first places belong to its show.
    its: usize,
    /// It's in the list: what's ticked now comes to it.
    already: bool,
    /// The place that's picked; None: the first one offered.
    #[serde(skip)]
    pub spot: Option<usize>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
struct PickFile {
    index: usize,
    name: String,
    len: u64,
    video: bool,
    on: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
struct Spot {
    id: String,
    label: String,
}

impl Pick {
    /// The server has it in its list, and there's nothing to choose.
    pub fn listed(&self) -> bool {
        self.step == "listed"
    }

    pub fn toggle(&mut self, index: i32) {
        if let Some(f) = self.files.iter_mut().find(|f| f.index as i32 == index) {
            f.on = !f.on;
        }
    }

    pub fn all(&mut self, on: bool) {
        for f in &mut self.files {
            f.on = on && f.video;
        }
    }

    /// Exactly one file is ticked, and there's no doubt about it.
    pub fn clear(&self) -> bool {
        self.note.is_none() && self.files.iter().filter(|f| f.on).count() == 1
    }

    fn at(&self) -> usize {
        self.spot.or_else(|| self.spots.iter().position(|s| s.id == self.first)).unwrap_or(0)
    }

    /// The ticked files and the place, as the server takes them.
    pub fn chosen(&self) -> Option<Value> {
        let files: Vec<usize> = self.files.iter().filter(|f| f.on).map(|f| f.index).collect();
        let spot = self.spots.get(self.at()).map_or("", |s| s.id.as_str());
        (!files.is_empty()).then(|| serde_json::json!({ "files": files, "spot": spot }))
    }

    pub fn view(&self) -> DlPick {
        let on = || self.files.iter().filter(|f| f.on);
        let files: Vec<DlPickFile> = self.files.iter().map(|f| DlPickFile { index: f.index as i32, name: f.name.as_str().into(), size: size(f.len).into(), video: f.video, on: f.on }).collect();
        let spots: Vec<Opt> = self.spots.iter().map(|s| Opt { value: s.id.as_str().into(), label: s.label.as_str().into() }).collect();
        DlPick {
            open: true,
            name: self.name.as_str().into(),
            total: size(on().map(|f| f.len).sum()).into(),
            count: on().count() as i32,
            single: self.files.len() == 1,
            files: ModelRc::new(VecModel::from(files)),
            folder: SharedString::new(),
            show_folder: self.at() < self.its,
            there: true,
            spots: ModelRc::new(VecModel::from(spots)),
            spot: self.at() as i32,
            already: self.already,
        }
    }
}

/// The server's downloads, as VRV last heard of them.
#[derive(Default)]
pub struct There {
    pub list: Option<Result<List, Trouble>>,
    /// It's being asked for its list, since then.
    pub asking: Option<Instant>,
    /// It gets a torrent's details; to cancel that.
    pub adding: Option<Arc<AtomicBool>>,
    pub pick: Option<Pick>,
    /// "Download and play": plays once the library here has the video (its
    /// id), until then.
    pub play: Option<(String, Instant)>,
    /// Torrents whose file list is open on the page.
    pub open: HashSet<String>,
    /// Their rows' numbers on the page: -1 is the first one's.
    rows: Vec<String>,
}

impl There {
    pub fn items(&self) -> &[Item] {
        if let Some(Ok(l)) = &self.list { &l.items } else { &[] }
    }

    /// The torrent of a row: this PC's rows have numbers from 0 on.
    pub fn hash(&self, row: i32) -> Option<&String> {
        self.rows.get(usize::try_from(-1 - i64::from(row)).ok()?)
    }

    /// `paths`: the library's videos on the server, by their paths here.
    pub fn rows(&mut self, paths: &HashMap<String, String>) -> Vec<DlRow> {
        let Some(Ok(list)) = &self.list else { return Vec::new() };
        for i in &list.items {
            if !self.rows.contains(&i.hash) {
                self.rows.push(i.hash.clone());
            }
        }
        let wanted: HashSet<&str> = list.items.iter().flat_map(|i| &i.files).map(|f| f.id.as_str()).filter(|i| !i.is_empty()).collect();
        let known: HashMap<&str, &str> = paths.iter().filter(|(_, id)| wanted.contains(id.as_str())).map(|(p, id)| (id.as_str(), p.as_str())).collect();
        let number = |hash: &str| self.rows.iter().position(|h| h == hash).map_or(-1, |n| -1 - n as i32);
        list.items.iter().map(|i| i.row(number(&i.hash), self.open.contains(&i.hash), &known)).collect()
    }
}

fn pct(done: u64, len: u64) -> f32 {
    if len > 0 { (done as f64 * 100.0 / len as f64) as f32 } else { 0.0 }
}

impl Item {
    fn row(&self, id: i32, open: bool, known: &HashMap<&str, &str>) -> DlRow {
        let part = pct(self.done, self.total);
        let (state, tone) = match self.at.as_str() {
            "checking" => ("Checking files".to_string(), 0),
            "sharing" => ("Done · sharing".to_string(), 1),
            "paused" if self.finished => ("Done".to_string(), 1),
            "paused" => ("Paused".to_string(), 2),
            "failed" => (format!("Error: {}", self.problem), 3),
            _ => (format!("{part:.0}%"), 0),
        };
        let mut detail = format!("{} of {}", size(self.done), size(self.total));
        if matches!(self.at.as_str(), "loading" | "sharing") {
            detail += &format!(" · ↓ {} · ↑ {} · {} peer{}", speed(self.down), speed(self.up), self.peers, if self.peers == 1 { "" } else { "s" });
        }
        if self.shared > 0 {
            detail += &format!(" · shared {}", size(self.shared));
        }
        let files: Vec<DlFile> = self
            .files
            .iter()
            .map(|f| DlFile {
                index: f.index as i32,
                name: f.name.as_str().into(),
                size: size(f.len).into(),
                pct: pct(f.done, f.len),
                done: f.whole(),
                wanted: f.wanted,
                video: f.video,
                path: known.get(f.id.as_str()).copied().unwrap_or_default().into(),
            })
            .collect();
        let first_video = files.iter().find(|f| f.video && f.wanted && !f.path.is_empty()).map(|f| f.path.clone()).unwrap_or_default();
        DlRow {
            id,
            name: self.name.as_str().into(),
            state: state.into(),
            tone,
            pct: part,
            detail: detail.into(),
            paused: self.at == "paused",
            open,
            has_video: !first_video.is_empty(),
            first_video,
            done: self.finished,
            files: ModelRc::new(VecModel::from(files)),
            there: true,
        }
    }
}

// ---------------------------------------------------------------- asking it (on threads of their own)

pub fn list() -> Result<List, Trouble> {
    from(far::ask("GET", "/app/downloads", &[], Body::None)?)
}

fn from<T: serde::de::DeserializeOwned>(v: Value) -> Result<T, Trouble> {
    serde_json::from_value(v).map_err(|_| Trouble::Old)
}

/// Hands a link, or a .torrent file of this PC, to the server and waits for
/// its details.
pub fn add(link: &str, aim: &Aim, cancelled: &dyn Fn() -> bool) -> Result<Pick, Trouble> {
    far::wait(&|| !cancelled());
    let file = Path::new(link);
    let made = if file.is_file() {
        let b = std::fs::metadata(file).and_then(|m| if m.len() > LARGEST { Err(std::io::Error::other("it's too large for a .torrent")) } else { std::fs::read(file) });
        let b = b.map_err(|e| Trouble::Said(format!("The .torrent file couldn’t be read: {e}")))?;
        far::ask("POST", "/app/downloads/file", &aim.query(), Body::Bytes(&b))?
    } else {
        let mut v = serde_json::to_value(aim).unwrap_or_default();
        v["link"] = link.into();
        far::ask("POST", "/app/downloads/add", &[], Body::Json(v))?
    };
    let key = made["key"].as_str().filter(|k| !k.is_empty() && k.bytes().all(|b| b.is_ascii_alphanumeric())).ok_or(Trouble::Old)?.to_string();
    // The server gives up by itself before that.
    let until = Instant::now() + Duration::from_secs(180);
    let mut missed = 0;
    loop {
        if cancelled() || Instant::now() > until {
            forget(&key);
            return Err(Trouble::Said("Its details didn’t come.".into()));
        }
        match far::ask("GET", &format!("/app/downloads/add/{key}"), &[], Body::None) {
            Ok(v) => {
                missed = 0;
                let p: Pick = from(v)?;
                match p.step.as_str() {
                    "asking" => {}
                    "failed" => {
                        forget(&key);
                        return Err(Trouble::Said(p.why));
                    }
                    _ => return Ok(Pick { key, ..p }),
                }
            }
            // The network blinked.
            Err(Trouble::Away) if missed < 3 => {
                missed += 1;
                far::wait(&|| !cancelled());
            }
            Err(e) => return Err(e),
        }
        std::thread::sleep(Duration::from_millis(400));
    }
}

/// Not after all.
pub fn forget(key: &str) {
    let _ = far::ask("DELETE", &format!("/app/downloads/add/{key}"), &[], Body::None);
}

/// Starts it. The torrent's hash, and the first video's id in the library.
pub fn take(key: &str, chosen: Value) -> Result<(String, Option<String>), Trouble> {
    let v = far::ask("POST", &format!("/app/downloads/add/{key}"), &[], Body::Json(chosen))?;
    Ok((v["hash"].as_str().unwrap_or_default().to_string(), v["id"].as_str().map(str::to_string)))
}

/// "pause", "resume", "want" (one more file: `i`), "remove", "delete" (its
/// files, too), "clear" (what's finished leaves the list).
pub fn act(hash: &str, what: &str, i: i32) -> Result<(), Trouble> {
    far::ask("POST", "/app/downloads/do", &[], Body::Json(serde_json::json!({ "hash": hash, "do": what, "i": i.max(0) }))).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list() -> List {
        serde_json::from_str(
            r#"{"say":"Only ProtonVPN carries its torrents.","net":"on","items":[
            {"hash":"aa","name":"Alpha","at":"loading","problem":"","done":50,"total":200,"shared":0,"down":2048,"up":0,"peers":1,"finished":false,
             "files":[{"index":0,"name":"Alpha - 01.mkv","len":200,"done":50,"wanted":true,"video":true,"id":"e1"},{"index":1,"name":"x.txt","len":9,"done":0,"wanted":false,"video":false,"id":""}]},
            {"hash":"bb","name":"Beta","at":"paused","done":10,"total":10,"finished":true,"files":[{"index":0,"name":"Beta.mkv","len":10,"done":10,"wanted":true,"video":true,"id":"e2"}]}]}"#,
        )
        .unwrap()
    }

    #[test]
    fn its_rows_are_told_from_this_pcs() {
        let mut t = There { list: Some(Ok(list())), ..There::default() };
        let paths = HashMap::from([("vrv:\\server\\Anime\\Alpha\\Alpha - 01.mkv".to_string(), "e1".to_string())]);
        let r = t.rows(&paths);
        assert_eq!(r.iter().map(|r| (r.id, r.state.as_str(), r.has_video, r.done, r.there)).collect::<Vec<_>>(), [(-1, "25%", true, false, true), (-2, "Done", false, true, true)]);
        assert_eq!(r[0].first_video, "vrv:\\server\\Anime\\Alpha\\Alpha - 01.mkv");
        // The first one left: the second keeps its number.
        if let Some(Ok(l)) = &mut t.list {
            l.items.remove(0);
        }
        assert_eq!(t.rows(&paths)[0].id, -2);
        assert_eq!((t.hash(-2).map(String::as_str), t.hash(-9), t.hash(0), t.hash(i32::MIN)), (Some("bb"), None, None, None));
        t.list = Some(Err(Trouble::Away));
        assert!(t.rows(&paths).is_empty() && t.items().is_empty());
    }

    #[test]
    fn what_is_chosen_goes_by_the_places_id() {
        let mut p: Pick = serde_json::from_str(
            r#"{"step":"choose","name":"Pack","note":null,"first":"b","its":1,"already":false,"spots":[{"id":"a","label":"Alpha"},{"id":"b","label":"Download folder"}],
            "files":[{"index":3,"name":"1.mkv","len":5,"video":true,"on":true},{"index":1,"name":"2.mkv","len":6,"video":true,"on":true},{"index":2,"name":"r.txt","len":1,"video":false,"on":false}]}"#,
        )
        .unwrap();
        assert!(!p.listed() && !p.clear());
        assert_eq!(p.chosen().unwrap(), serde_json::json!({ "files": [3, 1], "spot": "b" }));
        assert!(!p.view().show_folder);
        p.toggle(3);
        p.spot = Some(0);
        assert!(p.clear() && p.view().show_folder);
        assert_eq!(p.chosen().unwrap(), serde_json::json!({ "files": [1], "spot": "a" }));
        p.all(false);
        assert_eq!(p.chosen(), None);
        p.all(true);
        assert_eq!(p.view().count, 2);
    }

    #[test]
    fn what_it_was_looked_for_as() {
        let a = Aim { title: "Alpha & Co".into(), is: "tv-9".into(), films_tv: true, season: Some(2), episode: None };
        assert_eq!(serde_json::to_value(&a).unwrap(), serde_json::json!({ "title": "Alpha & Co", "is": "tv-9", "films_tv": true, "season": 2 }));
        assert_eq!(a.query().iter().map(|q| q.0).collect::<Vec<_>>(), ["title", "is", "films_tv", "season"]);
    }
}
