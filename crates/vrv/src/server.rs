//! Settings > Media server: VRV Server, a program of its own that shows the
//! library in any browser on the network (an iPad, a phone, a TV). VRV
//! switches it on and off, asks it how it is, and takes back what was
//! watched there.
//!
//! The server keeps its own files in <VRV's data>\server and reads VRV's
//! library itself (`--app`); nothing here ever writes to its files. While it
//! runs, running.json there names its port and a token: the two only talk on
//! this PC.
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use serde::Deserialize;

use crate::library::{self, Progress};
use crate::meta::ShowMeta;

/// The server's program: beside VRV (the installer puts it there), or the one
/// VRV_SERVER_EXE names (tests).
pub fn exe() -> Option<PathBuf> {
    let p = match std::env::var_os("VRV_SERVER_EXE") {
        Some(p) => PathBuf::from(p),
        None => std::env::current_exe().ok()?.parent()?.join("server").join("VRV Server.exe"),
    };
    p.is_file().then_some(p)
}

/// The server's own data.
pub fn data() -> PathBuf {
    library::data_dir().join("server")
}

#[derive(Deserialize)]
struct Running {
    port: u16,
    token: String,
}

fn running() -> Option<Running> {
    serde_json::from_slice(&std::fs::read(data().join("running.json")).ok()?).ok()
}

/// What the server says about itself.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct State {
    pub version: String,
    /// Its password is chosen.
    pub ready: bool,
    pub addresses: Vec<String>,
    pub devices: usize,
    /// (device, what, how)
    pub watching: Vec<(String, String, String)>,
    /// The files that are being watched there.
    pub open: Vec<String>,
    pub busy: usize,
    pub with_windows: bool,
}

/// A link that signs one device in, and the same as a QR code.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Link {
    pub path: String,
    pub addresses: Vec<String>,
    /// Squares in a row, and all of them ("0" white, "1" dark).
    pub size: usize,
    pub squares: String,
}

fn ask(method: &str, path: &str) -> Option<ureq::Response> {
    let r = running()?;
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(4)).build();
    agent.request(method, &format!("http://127.0.0.1:{}{path}", r.port)).set("Authorization", &format!("Bearer {}", r.token)).call().ok()
}

/// None when it doesn't run (or doesn't answer).
pub fn state() -> Option<State> {
    serde_json::from_str(&ask("GET", "/local/state")?.into_string().ok()?).ok()
}

pub fn link() -> Option<Link> {
    serde_json::from_str(&ask("POST", "/local/link")?.into_string().ok()?).ok()
}

/// Its pages for this PC's browser: signed in, or the set-up.
pub fn own_page(ready: bool) -> Option<String> {
    let port = running()?.port;
    Some(if ready { format!("http://localhost:{port}{}", link()?.path) } else { format!("http://localhost:{port}/setup") })
}

/// Starts it unless it runs. One that has no password yet opens its set-up
/// page in the browser by itself.
pub fn start() -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let exe = exe().ok_or("The media server isn't part of this copy of VRV.")?;
    let mut c = std::process::Command::new(exe);
    c.arg("--data").arg(data()).arg("--app").arg(library::data_dir());
    if set_up() {
        c.arg("--quiet");
    }
    // Of its own: it goes on when VRV closes.
    const DETACHED_PROCESS: u32 = 8;
    c.creation_flags(DETACHED_PROCESS);
    c.spawn().map(drop).map_err(|e| format!("The media server didn't start: {e}"))
}

/// Its password was chosen (it's a hash in its settings).
fn set_up() -> bool {
    let c: Option<serde_json::Value> = std::fs::read(data().join("config.json")).ok().and_then(|b| serde_json::from_slice(&b).ok());
    c.is_some_and(|c| c["password"].as_str().is_some_and(|p| !p.is_empty()))
}

/// Stops it, and waits until it has ended.
pub fn stop() {
    if ask("POST", "/local/stop").is_some() {
        let t = Instant::now();
        while running().is_some() && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// Lets in the TV or console that shows this code; false when none does.
pub fn allow(code: &str) -> bool {
    let code: String = code.chars().filter(char::is_ascii_alphanumeric).take(12).collect();
    !code.is_empty() && ask("POST", &format!("/local/allow?code={code}")).is_some()
}

pub fn start_with_windows(on: bool) {
    let _ = ask("POST", &format!("/local/with-windows?on={on}"));
}

/// How far things were watched there, when that changed since `had`.
fn progress(had: &mut Option<SystemTime>) -> Option<BTreeMap<String, Progress>> {
    let file = data().join("progress.json");
    let now = std::fs::metadata(&file).and_then(|m| m.modified()).ok()?;
    if *had == Some(now) {
        return None;
    }
    let p = serde_json::from_slice(&std::fs::read(&file).ok()?).ok()?;
    *had = Some(now);
    Some(p)
}

/// What was picked by hand there (Fix match), when that changed since `had`.
fn picks(had: &mut Option<SystemTime>) -> Option<Vec<(String, ShowMeta)>> {
    #[derive(serde::Deserialize)]
    struct Matches {
        shows: BTreeMap<String, ShowMeta>,
    }
    let file = data().join("metadata.json");
    let now = std::fs::metadata(&file).and_then(|m| m.modified()).ok()?;
    if *had == Some(now) {
        return None;
    }
    let all: Matches = serde_json::from_slice(&std::fs::read(&file).ok()?).ok()?;
    *had = Some(now);
    Some(all.shows.into_iter().filter(|(_, m)| m.decided() > 0).collect())
}

/// The newer of the two for each episode; `not` is the one playing here.
/// Returns whether anything changed.
pub fn merge(mine: &mut BTreeMap<String, Progress>, theirs: BTreeMap<String, Progress>, not: Option<&str>) -> bool {
    let mut any = false;
    for (file, p) in theirs {
        if Some(file.as_str()) != not && mine.get(&file).is_none_or(|had| p.updated > had.updated) {
            mine.insert(file, p);
            any = true;
        }
    }
    any
}

/// Looks after the server in the background as long as VRV runs: `told` gets
/// its state every few seconds while it's switched on (None: it doesn't
/// run), `watched` what changed in its progress, `picked` what shows were
/// taken for by hand, `renamed` is called when files were renamed there. What
/// happened there while VRV was closed comes with the first look, also when
/// it's switched off now.
pub fn follow(on: &'static AtomicBool, told: fn(Option<State>), watched: fn(BTreeMap<String, Progress>), picked: fn(Vec<(String, ShowMeta)>), renamed: fn()) {
    std::thread::spawn(move || {
        let (mut had, mut matches) = (None, None);
        // (The library was read just now, and that went after it.)
        let mut names = crate::rename::Told::when(&data());
        let mut was_on = false;
        loop {
            let now = crate::rename::Told::when(&data());
            if now != names {
                names = now;
                renamed();
            }
            if let Some(p) = progress(&mut had) {
                watched(p);
            }
            if let Some(p) = picks(&mut matches).filter(|p| !p.is_empty()) {
                picked(p);
            }
            let is_on = on.load(Ordering::Relaxed);
            if is_on || was_on {
                told(state());
            }
            was_on = is_on;
            std::thread::sleep(Duration::from_secs(3));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newer_progress_stays() {
        let p = |pos: f64, updated: u64| Progress { pos, dur: 100.0, updated, watched: false };
        let mut mine = BTreeMap::from([("a".to_string(), p(1.0, 10)), ("b".to_string(), p(2.0, 10)), ("playing".to_string(), p(3.0, 10))]);
        let theirs = BTreeMap::from([("a".to_string(), p(50.0, 11)), ("b".to_string(), p(60.0, 9)), ("c".to_string(), p(70.0, 1)), ("playing".to_string(), p(80.0, 99))]);
        assert!(merge(&mut mine, theirs.clone(), Some("playing")));
        assert_eq!(mine.iter().map(|(f, p)| (f.as_str(), p.pos)).collect::<Vec<_>>(), [("a", 50.0), ("b", 2.0), ("c", 70.0), ("playing", 3.0)]);
        assert!(!merge(&mut mine, theirs, Some("playing")));
    }
}
