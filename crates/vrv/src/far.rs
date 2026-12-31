//! Settings > Connect to a server: a VRV Server on another PC, whose shows
//! join this library and play here with VRV's own engine. Their files stay
//! where they are; that PC only sends them, as they are.
//!
//! You sign in once with the server's password, which isn't kept: the server
//! gives this PC a token of its own, and that is saved (sealed by Windows for
//! your account). Before the token goes to an address, whoever answers there
//! has to prove that it's the same server: at another place another computer
//! can have its address.
//!
//! The server's videos go by paths that are on no disk (`TOP`), so everything
//! VRV keeps by a video's path works for them, too.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufReader, Read};
use std::net::{IpAddr, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::library::{self, Disk, Progress};
use crate::meta::ShowMeta;

/// What the paths of the server's videos begin with. Windows takes no colon
/// there, so nothing that asks a disk for one can find or change anything.
pub const TOP: &str = "vrv:\\server\\";

/// This video or folder is on the server.
pub fn is_far(path: &str) -> bool {
    path.starts_with(TOP)
}

// ---------------------------------------------------------------- what it has

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Library {
    pub name: String,
    pub version: String,
    /// Another one when anything but the progress changed.
    pub mark: String,
    /// The server's clock when it said this.
    #[serde(skip_serializing)]
    pub now: u64,
    pub addresses: Vec<String>,
    pub folders: Vec<Folder>,
    pub shows: Vec<Show>,
    /// By the videos' ids.
    #[serde(skip_serializing)]
    pub progress: BTreeMap<String, Progress>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Folder {
    pub name: String,
    pub films_tv: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Show {
    pub id: String,
    pub folder: usize,
    pub path: Vec<String>,
    /// There's a picture in its folder.
    pub poster: bool,
    pub videos: Vec<Video>,
    /// What it was found to be. Kept with VRV's own (metadata.json).
    #[serde(skip_serializing)]
    pub info: Option<ShowMeta>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Video {
    pub id: String,
    pub name: String,
    pub added: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// A name as a part of a path: whatever a server sends, it stays one part.
fn part(name: &str) -> String {
    let n = name.replace(['\\', '/'], "_");
    if n.trim_matches('.').is_empty() { "_".into() } else { n }
}

impl Library {
    /// Two folders there can have the same name ("D:\\Anime", "E:\\Anime").
    pub fn folder(&self, n: usize) -> Option<String> {
        let name = |f: &Folder| part(&f.name).to_lowercase();
        let f = self.folders.get(n)?;
        let twins = self.folders[..n].iter().filter(|x| name(x) == name(f)).count();
        Some(if twins == 0 { format!("{TOP}{}", part(&f.name)) } else { format!("{TOP}{} ({})", part(&f.name), twins + 1) })
    }

    /// A video of the show at `key`.
    pub fn file(&self, key: &str, v: &Video) -> String {
        format!("{key}\\{}", part(&v.name))
    }

    /// Where a show is, as this library calls it.
    pub fn key(&self, s: &Show) -> Option<String> {
        Some(s.path.iter().fold(self.folder(s.folder)?, |k, p| format!("{k}\\{}", part(p))))
    }

    /// Its folders, and which of them are for films and TV.
    pub fn roots(&self) -> Vec<(String, bool)> {
        self.folders.iter().enumerate().filter_map(|(n, f)| Some((self.folder(n)?, f.films_tv))).collect()
    }

    pub fn disk(&self) -> Disk {
        let shows = self.shows.iter().filter_map(|s| Some((self.key(s)?, s.videos.iter().map(|v| (part(&v.name), v.added)).collect())));
        Disk::made(self.roots().into_iter().map(|r| r.0).collect(), shows)
    }

    /// Each show's id by its path.
    pub fn show_ids(&self) -> HashMap<String, String> {
        self.shows.iter().filter_map(|s| Some((self.key(s)?, s.id.clone()))).collect()
    }

    /// Each video's id by its path.
    pub fn ids(&self) -> HashMap<String, String> {
        self.shows.iter().filter_map(|s| Some((self.key(s)?, s))).flat_map(|(k, s)| s.videos.iter().map(move |v| (self.file(&k, v), v.id.clone()))).collect()
    }

    fn kept() -> PathBuf {
        library::data_dir().join("connection-library.json")
    }

    /// As it was last time: it's there when VRV starts, before the server has
    /// answered.
    pub fn last() -> Option<Library> {
        serde_json::from_slice(&std::fs::read(Library::kept()).ok()?).ok()
    }

    pub fn keep(&self) {
        if let Ok(b) = serde_json::to_vec(self) {
            let _ = library::write_whole(&Library::kept(), &b);
        }
    }

    pub fn forget() {
        let _ = std::fs::remove_file(Library::kept());
        let _ = std::fs::remove_dir_all(posters());
    }
}

// ---------------------------------------------------------------- the sign-in

/// What's kept of the sign-in.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    /// As it was typed.
    address: String,
    /// Where else the server said it is.
    others: Vec<String>,
    name: String,
    device: String,
    /// Sealed for this Windows account.
    token: String,
}

fn saved_file() -> PathBuf {
    library::data_dir().join("connection.json")
}

impl Saved {
    fn load() -> Option<Saved> {
        let s: Saved = serde_json::from_slice(&std::fs::read(saved_file()).ok()?).ok()?;
        (!s.token.is_empty()).then_some(s)
    }

    fn save(&self) -> bool {
        serde_json::to_vec_pretty(self).is_ok_and(|b| library::write_whole(&saved_file(), &b).is_ok())
    }
}

/// There is a server to go to.
pub fn joined() -> bool {
    Saved::load().is_some()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

/// Windows seals it, or opens it again: only for this account on this PC.
fn sealed(bytes: &[u8], open: bool) -> Option<Vec<u8>> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData};
    let from = CRYPT_INTEGER_BLOB { cbData: bytes.len() as u32, pbData: bytes.as_ptr() as *mut u8 };
    let mut to = CRYPT_INTEGER_BLOB::default();
    // SAFETY: `from` points at `bytes`, which Windows only reads; what it
    // gives back is copied, then freed as it asks.
    unsafe {
        let done = if open { CryptUnprotectData(&from, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut to) } else { CryptProtectData(&from, windows::core::PCWSTR::null(), None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut to) };
        done.ok()?;
        let out = std::slice::from_raw_parts(to.pbData, to.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(to.pbData.cast())));
        Some(out)
    }
}

/// SHA-256 with a key (RFC 2104).
fn keyed(key: &[u8], words: &[u8]) -> [u8; 32] {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let inner = Sha256::new().chain_update(k.map(|b| b ^ 0x36)).chain_update(words).finalize();
    Sha256::new().chain_update(k.map(|b| b ^ 0x5c)).chain_update(inner).finalize().into()
}

/// What the server answers to `say` when it's the one that gave out `token`.
fn proof(token: &str, say: &str) -> String {
    hex(&keyed(hex(&Sha256::digest(token.as_bytes())).as_bytes(), format!("vrv server {say}").as_bytes()))
}

/// Letters nobody can foresee.
fn nonce() -> String {
    let mut b = [0u8; 16];
    use windows::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};
    // SAFETY: it fills the slice it's given.
    let done = unsafe { BCryptGenRandom(None, &mut b, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    // Without randomness no answer could prove anything.
    assert!(done.is_ok(), "Windows gives random numbers");
    hex(&b)
}

// ---------------------------------------------------------------- the way there

/// The way to the server that works now.
#[derive(Clone)]
struct Line {
    base: String,
    token: String,
    name: String,
    /// Not on this network: over Tailscale or another VPN.
    away: bool,
}

fn line() -> MutexGuard<'static, Option<Line>> {
    static LINE: Mutex<Option<Line>> = Mutex::new(None);
    LINE.lock().unwrap_or_else(|e| e.into_inner())
}

fn agent(seconds: u64) -> ureq::Agent {
    ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(4)).timeout(Duration::from_secs(seconds)).redirects(0).user_agent("VRV").build()
}

impl Line {
    fn ask(&self, method: &str, path: &str, seconds: u64) -> ureq::Request {
        agent(seconds).request(method, &format!("{}{path}", self.base)).set("Cookie", &format!("vrv_device={}", self.token))
    }
}

/// "vrv.example.com", "192.168.1.20:8780", "http://den-pc/": where a server
/// may answer. Without a port that's the usual one of the web, then the
/// server's own.
fn places(typed: &str) -> Result<Vec<String>, String> {
    let t = typed.trim();
    if t.to_lowercase().starts_with("https://") {
        return Err("VRV can’t use an https address yet. Type the server’s own address, like 192.168.1.20.".into());
    }
    let rest = if t.to_lowercase().starts_with("http://") { &t[7..] } else { t };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("").to_lowercase();
    if host.is_empty() || host.contains(|c: char| c.is_whitespace() || c.is_control() || matches!(c, '@' | '\\' | '"' | '<' | '>')) {
        return Err("Type the server’s address, like 192.168.1.20.".into());
    }
    let port = host.rsplit_once(':').is_some_and(|(_, p)| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    Ok(if port { vec![format!("http://{host}")] } else { vec![format!("http://{host}"), format!("http://{host}:8780")] })
}

/// How near an address is: 0 this PC, 1 the same network, 2 elsewhere.
fn nearness(base: &str) -> u8 {
    let host = base.trim_start_matches("http://");
    let whole = if host.rsplit_once(':').is_some_and(|(_, p)| p.parse::<u16>().is_ok()) { host.to_string() } else { format!("{host}:80") };
    let near = |ip: IpAddr| match ip.to_canonical() {
        IpAddr::V4(a) if a.is_loopback() => 0,
        IpAddr::V4(a) if a.is_private() || a.is_link_local() => 1,
        IpAddr::V6(a) if a.is_loopback() => 0,
        _ => 2,
    };
    whole.to_socket_addrs().ok().and_then(|mut a| a.next()).map_or(2, |a| near(a.ip()))
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Hello {
    vrv: u32,
    name: String,
    /// Its PC's name, unreadable.
    pc: String,
    ready: bool,
    proof: String,
}

enum Met {
    Server(Hello),
    /// Something answers there, but no server that knows VRV.
    Other,
    Nobody,
}

fn hello(base: &str, device: &str, say: &str) -> Met {
    let asked = agent(6).get(&format!("{base}/app/hello")).query("device", device).query("say", say).call();
    match asked {
        Ok(r) => match read::<Hello>(r) {
            Ok(h) if h.vrv > 0 => Met::Server(h),
            _ => Met::Other,
        },
        Err(ureq::Error::Status(..)) => Met::Other,
        Err(_) => Met::Nobody,
    }
}

fn read<T: serde::de::DeserializeOwned>(r: ureq::Response) -> Result<T, String> {
    serde_json::from_reader(BufReader::new(r.into_reader().take(256 << 20))).map_err(|e| e.to_string())
}

/// Asks everywhere the server may be at once, and takes the nearest place
/// where it is. Err(true): a server is there, but it doesn't know this PC.
fn find(s: &Saved, token: &str) -> Result<Line, bool> {
    let mut all: Vec<String> = places(&s.address).unwrap_or_default();
    all.extend(s.others.iter().filter(|a| a.starts_with("http://")).cloned());
    let mut seen = HashSet::new();
    all.retain(|a| seen.insert(a.clone()));
    all.truncate(12);
    let typed = places(&s.address).unwrap_or_default();
    let (tell, hear) = channel();
    let count = all.len();
    for base in all {
        let (tell, device, token) = (tell.clone(), s.device.clone(), token.to_string());
        std::thread::spawn(move || {
            let say = nonce();
            let met = hello(&base, &device, &say);
            let near = if matches!(met, Met::Server(_)) { nearness(&base) } else { 2 };
            let sure = matches!(&met, Met::Server(h) if h.proof == proof(&token, &say));
            let name = if let Met::Server(h) = met { Some(h.name) } else { None };
            let _ = tell.send((base, near, name, sure));
        });
    }
    drop(tell);
    let until = Instant::now() + Duration::from_secs(7);
    let (mut best, mut stranger): (Option<(u8, Line)>, bool) = (None, false);
    for _ in 0..count {
        // Once one was found, a nearer one has only a moment more.
        let left = until.saturating_duration_since(Instant::now()).min(if best.is_some() { Duration::from_millis(700) } else { Duration::MAX });
        let Ok((base, near, name, sure)) = hear.recv_timeout(left) else { break };
        let Some(name) = name else { continue };
        if !sure {
            stranger |= typed.contains(&base);
            continue;
        }
        if best.as_ref().is_none_or(|b| near < b.0) {
            best = Some((near, Line { base, token: token.into(), name, away: near > 1 }));
        }
        if near < 2 {
            break;
        }
    }
    best.map(|b| b.1).ok_or(stranger)
}

fn this_pc() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_default()
}

/// Signs this PC in. What went wrong, in words for the page.
fn sign_in(address: &str, password: &str) -> Result<Saved, String> {
    let all = places(address)?;
    let mut other = false;
    let found = all.iter().find_map(|b| match hello(b, "", "") {
        Met::Server(h) => Some((b.clone(), h)),
        Met::Other => {
            other = true;
            None
        }
        Met::Nobody => None,
    });
    let Some((base, h)) = found else {
        return Err(if other {
            "Something answers there, but no VRV Server that can do this. If it is yours, update VRV on that PC first.".into()
        } else {
            "Nothing answers at that address. Is that PC on, and its media server running?".into()
        });
    };
    if h.pc == hex(&keyed(this_pc().to_uppercase().as_bytes(), b"vrv server this pc")) && std::env::var_os("VRV_TEST_PAGE").is_none() {
        return Err("That’s the media server on this PC. Its shows are in your library already.".into());
    }
    if !h.ready {
        return Err("That server has no password yet. Finish its set-up first.".into());
    }
    let pc = this_pc();
    let name = if pc.is_empty() { "VRV".to_string() } else { format!("VRV on {pc}") };
    #[derive(Deserialize)]
    struct In {
        token: String,
        device: String,
        name: String,
    }
    let r = match agent(20).post(&format!("{base}/app/in")).set("Content-Type", "application/json").send_string(&serde_json::json!({ "password": password, "name": name }).to_string()) {
        Ok(r) => read::<In>(r)?,
        Err(ureq::Error::Status(401, _)) => return Err("That isn’t the server’s password.".into()),
        Err(ureq::Error::Status(_, r)) => return Err(r.into_string().ok().filter(|t| !t.is_empty() && t.len() < 200).unwrap_or_else(|| "The server didn’t let this PC in.".into())),
        Err(_) => return Err("The server stopped answering. Try again.".into()),
    };
    let token = sealed(r.token.as_bytes(), false).ok_or("Windows couldn’t keep the sign-in safe, so it wasn’t saved.")?;
    Ok(Saved { address: address.trim().into(), others: vec![base], name: r.name, device: r.device, token: hex(&token) })
}

// ---------------------------------------------------------------- in the background

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum How {
    /// No server.
    #[default]
    None,
    Joining,
    On,
    /// It doesn't answer.
    Off,
    /// It doesn't know this PC any more.
    Stranger,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub how: How,
    pub name: String,
    pub address: String,
    pub version: String,
    /// Reached over a VPN, not on the same network.
    pub away: bool,
    /// Why signing in didn't work.
    pub error: String,
}

pub enum News {
    State(State),
    Library(Box<Library>),
    /// By the videos' ids, in this PC's time. `all`: everything it knows.
    Watched { progress: BTreeMap<String, Progress>, all: bool },
    /// Pictures came.
    Pictures,
}

enum Word {
    In { address: String, password: String },
    Out,
    Look,
    Set { id: String, on: bool },
    At(At),
    Quit(Sender<()>),
}

/// How far a video is.
#[derive(Clone, Debug)]
pub struct At {
    pub id: String,
    pub key: String,
    pub pos: f64,
    pub dur: f64,
    /// It's being closed.
    pub end: bool,
}

static WORDS: OnceLock<Sender<Word>> = OnceLock::new();

fn say(w: Word) {
    if let Some(t) = WORDS.get() {
        let _ = t.send(w);
    }
}

pub fn join(address: String, password: String) {
    say(Word::In { address, password });
}

pub fn leave() {
    say(Word::Out);
}

/// Asks now, not at the next turn; also for new files.
pub fn look() {
    say(Word::Look);
}

pub fn set_watched(id: String, on: bool) {
    say(Word::Set { id, on });
}

pub fn at(a: At) {
    say(Word::At(a));
}

/// VRV closes: what was watched last still goes out, if that's quick.
pub fn quit() {
    let (t, r) = channel();
    if line().is_some() {
        say(Word::Quit(t));
        let _ = r.recv_timeout(Duration::from_millis(1500));
    }
}

/// How often it's asked what was watched elsewhere.
const EVERY: Duration = Duration::from_secs(10);
/// How often it's looked for while it doesn't answer.
const AGAIN: Duration = Duration::from_secs(20);
/// How often it looks for new files by itself, and VRV for a nearer way.
const NOW_AND_THEN: Duration = Duration::from_secs(600);

struct Keeper {
    tell: fn(News),
    state: State,
    saved: Option<Saved>,
    token: String,
    mark: String,
    /// By the server's clock.
    since: u64,
    looked: Option<Instant>,
    /// What couldn't be sent yet, and when that was.
    unsent: BTreeMap<String, (At, u64)>,
    /// The same for what was marked as watched, or not watched.
    marks: BTreeMap<String, (bool, u64)>,
}

/// Starts looking after the connection. `mark`: the library's that VRV shows
/// from last time.
pub fn follow(mark: String, tell: fn(News)) {
    let (t, words) = channel();
    if WORDS.set(t).is_err() {
        return;
    }
    let _ = std::thread::Builder::new().name("vrv-connection".into()).spawn(move || {
        let mut k = Keeper { tell, state: State::default(), saved: None, token: String::new(), mark, since: 0, looked: None, unsent: BTreeMap::new(), marks: BTreeMap::new() };
        k.take(Saved::load());
        k.run(words);
    });
}

impl Keeper {
    fn take(&mut self, s: Option<Saved>) {
        self.token = s.as_ref().and_then(|s| sealed(&unhex(&s.token)?, true)).and_then(|t| String::from_utf8(t).ok()).unwrap_or_default();
        let how = match &s {
            None => How::None,
            // From another account or PC: only signing in again helps.
            Some(_) if self.token.is_empty() => How::Stranger,
            Some(_) => How::Joining,
        };
        self.saved = s;
        *line() = None;
        self.become_(how);
    }

    fn become_(&mut self, how: How) {
        let l = line().clone();
        let s = self.saved.as_ref();
        let new = State {
            how,
            name: l.as_ref().map(|l| l.name.clone()).or(s.map(|s| s.name.clone())).unwrap_or_default(),
            address: l.as_ref().map(|l| l.base.trim_start_matches("http://").to_string()).or(s.map(|s| s.address.clone())).unwrap_or_default(),
            version: self.state.version.clone(),
            away: l.is_some_and(|l| l.away),
            error: String::new(),
        };
        if new != self.state {
            self.state = new;
            (self.tell)(News::State(self.state.clone()));
        }
    }

    fn run(&mut self, words: Receiver<Word>) {
        loop {
            self.turn();
            let wait = if self.state.how == How::On { EVERY } else { AGAIN };
            let mut next = words.recv_timeout(wait);
            loop {
                match next {
                    Err(RecvTimeoutError::Disconnected) => return,
                    Err(RecvTimeoutError::Timeout) => break,
                    Ok(w) => {
                        if let Word::Quit(done) = w {
                            let _ = done.send(());
                            return;
                        }
                        let turn = matches!(w, Word::In { .. } | Word::Look);
                        self.hear(w);
                        if turn {
                            break;
                        }
                    }
                }
                next = words.recv_timeout(wait);
            }
        }
    }

    fn hear(&mut self, w: Word) {
        match w {
            Word::In { address, password } => match sign_in(&address, &password) {
                Ok(s) => {
                    if !s.save() {
                        crate::app::tlog("connection: the sign-in couldn't be saved");
                    }
                    (self.mark, self.since, self.looked) = (String::new(), 0, None);
                    self.unsent.clear();
                    self.marks.clear();
                    self.take(Some(s));
                }
                Err(e) => {
                    self.state.error = e;
                    (self.tell)(News::State(self.state.clone()));
                }
            },
            Word::Out => {
                // So it's gone from the server's list, too.
                if let Some(l) = line().take() {
                    let _ = l.ask("POST", "/app/out", 4).call();
                }
                let _ = std::fs::remove_file(saved_file());
                Library::forget();
                self.unsent.clear();
                self.marks.clear();
                (self.mark, self.since) = (String::new(), 0);
                self.take(None);
            }
            Word::Look => self.looked = None,
            Word::Set { id, on } => {
                // Where it stood before that doesn't matter any more.
                self.unsent.remove(&id);
                if !self.mark_as(&id, on) {
                    self.marks.insert(id, (on, library::now()));
                }
            }
            Word::At(a) => {
                if !self.send(&a) {
                    self.unsent.insert(a.id.clone(), (a, library::now()));
                }
            }
            Word::Quit(_) => {}
        }
    }

    fn mark_as(&self, id: &str, on: bool) -> bool {
        line().clone().is_some_and(|l| matches!(l.ask("POST", "/watched", 8).send_form(&[("id", id), ("on", if on { "1" } else { "0" })]), Ok(r) if r.status() < 400))
    }

    fn send(&self, a: &At) -> bool {
        let Some(l) = line().clone() else { return false };
        let form = [("id", a.id.as_str()), ("key", a.key.as_str()), ("pos", &format!("{:.2}", a.pos)), ("dur", &format!("{:.2}", a.dur)), ("how", "Played by VRV"), ("end", if a.end { "1" } else { "0" })];
        l.ask("POST", "/progress", 5).send_form(&form).is_ok()
    }

    /// One look at the server.
    fn turn(&mut self) {
        let Some(saved) = self.saved.clone().filter(|_| !self.token.is_empty()) else { return };
        let fresh = self.looked.is_none_or(|t| t.elapsed() > NOW_AND_THEN);
        let had = line().clone();
        // No way there, or a long one: maybe it's nearer now.
        if had.is_none() || fresh && had.is_some_and(|l| l.away) {
            match find(&saved, &self.token) {
                Ok(l) => {
                    crate::app::tlog(&format!("connection: {} ({})", l.base, if l.away { "away" } else { "near" }));
                    *line() = Some(l);
                }
                Err(stranger) => {
                    *line() = None;
                    return self.become_(if stranger { How::Stranger } else { How::Off });
                }
            }
        }
        let Some(mut l) = line().clone() else { return };
        #[derive(Deserialize)]
        struct News1 {
            mark: String,
            now: u64,
            version: String,
            addresses: Vec<String>,
            progress: BTreeMap<String, Progress>,
        }
        let r = l.ask("GET", &format!("/app/progress?since={}&look={}", self.since, u8::from(fresh)), 15).call();
        let n = match r.map(read::<News1>) {
            Ok(Ok(n)) => n,
            Err(ureq::Error::Status(401, _)) => {
                *line() = None;
                return self.become_(How::Stranger);
            }
            e => {
                crate::app::tlog(&format!("connection: lost ({})", if let Err(e) = e { e.to_string() } else { "a strange answer".into() }));
                *line() = None;
                return self.become_(How::Off);
            }
        };
        if fresh {
            self.looked = Some(Instant::now());
        }
        self.state.version = n.version;
        if n.addresses != saved.others || l.name != saved.name {
            let s = Saved { others: n.addresses, name: l.name.clone(), ..saved };
            s.save();
            // Signed in at an address that leads around the world, and now it
            // said its home address: from here on that's the way.
            if l.away && let Ok(near) = find(&s, &self.token) {
                crate::app::tlog(&format!("connection: {} ({})", near.base, if near.away { "away" } else { "near" }));
                l = near.clone();
                *line() = Some(near);
            }
            self.saved = Some(s);
        }
        self.become_(How::On);
        // Its clock may be another: what it says is put into this PC's time.
        let ahead = library::now() as i64 - n.now as i64;
        let all = self.since == 0;
        self.since = n.now.saturating_sub(5);
        let mut news = here(n.progress, ahead);
        for (id, (on, when)) in std::mem::take(&mut self.marks) {
            if news.get(&id).is_some_and(|p| p.updated > when) {
                continue;
            }
            news.remove(&id);
            if !self.mark_as(&id, on) {
                self.marks.insert(id, (on, when));
            }
        }
        for (id, (a, when)) in std::mem::take(&mut self.unsent) {
            // Someone went on with it elsewhere meanwhile.
            if news.get(&id).is_some_and(|p| p.updated > when) {
                continue;
            }
            news.remove(&id);
            if !self.send(&a) {
                self.unsent.insert(id, (a, when));
            }
        }
        if n.mark != self.mark {
            match l.ask("GET", "/app/library", 60).call().map_err(|e| e.to_string()).and_then(read::<Library>) {
                Ok(mut lib) => {
                    self.mark = lib.mark.clone();
                    lib.progress = here(std::mem::take(&mut lib.progress), ahead);
                    lib.keep();
                    (self.tell)(News::Library(Box::new(lib)));
                    return;
                }
                Err(e) => crate::app::tlog(&format!("connection: its library didn't come: {e}")),
            }
        }
        if all || !news.is_empty() {
            (self.tell)(News::Watched { progress: news, all });
        }
    }
}

fn here(p: BTreeMap<String, Progress>, ahead: i64) -> BTreeMap<String, Progress> {
    p.into_iter().map(|(id, p)| (id, Progress { updated: p.updated.saturating_add_signed(ahead), ..p })).collect()
}

/// What the server knows newer than VRV does; `not` is playing here. Whether
/// anything changed that shows.
pub fn merge(mine: &mut BTreeMap<String, Progress>, theirs: impl Iterator<Item = (String, Progress)>, not: Option<&str>) -> bool {
    let mut any = false;
    for (file, p) in theirs {
        let same = |had: &Progress| had.watched == p.watched && (had.pos - p.pos).abs() < 1.0;
        if Some(file.as_str()) != not && mine.get(&file).is_none_or(|had| p.updated > had.updated && !same(had)) {
            mine.insert(file, p);
            any = true;
        }
    }
    any
}

// ---------------------------------------------------------------- playing

/// A video of the server's, ready to be played.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Opened {
    pub key: String,
    /// Where its file is; after `open` the whole address.
    pub file: String,
    pub size: u64,
    pub resume: f64,
    /// The subtitle files beside it.
    beside: Vec<String>,
}

/// Looks for the server once more, and waits for that.
fn again(wanted: &dyn Fn() -> bool) {
    look();
    for _ in 0..80 {
        if line().is_some() || !wanted() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Opens a video on the server. Takes a moment: its drive may sleep.
/// `wanted` says whether it's still asked for.
pub fn open(id: &str, wanted: &dyn Fn() -> bool) -> Result<Opened, String> {
    let mut lost = false;
    loop {
        // It's being looked for (VRV just started, say): a moment's patience.
        let Some(l) = line().clone() else {
            if lost {
                return Err("The server can’t be reached. Is that PC on, and its media server running?".into());
            }
            lost = true;
            again(wanted);
            continue;
        };
        match l.ask("GET", &format!("/app/open/{id}"), 45).call() {
            // It's being fetched there: asked again until it's there.
            Ok(r) if r.status() == 202 => std::thread::sleep(Duration::from_secs(1)),
            Ok(r) => {
                let mut o: Opened = read(r)?;
                o.file = format!("{}{}", l.base, o.file);
                return Ok(o);
            }
            Err(ureq::Error::Status(401, _)) => {
                look();
                return Err("The server doesn’t know this PC any more. Sign in again in Settings > Connect to a server.".into());
            }
            Err(ureq::Error::Status(_, r)) => return Err(r.into_string().ok().filter(|t| !t.is_empty() && t.len() < 300).unwrap_or_else(|| "The server couldn’t open it.".into())),
            // The way there may just have changed: one more try.
            Err(_) if !lost => {
                lost = true;
                *line() = None;
                again(wanted);
            }
            Err(_) => return Err("The server stopped answering.".into()),
        }
        if !wanted() {
            return Err(String::new());
        }
    }
}

/// Fetches the subtitle files beside a video into a folder of VRV's own, for
/// the engine to read.
pub fn subtitles(o: &Opened) -> Vec<PathBuf> {
    let Some(l) = line().clone() else { return Vec::new() };
    let dir = library::data_dir().join("connection-subtitles");
    // Those of the last video.
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::create_dir_all(&dir);
    let mut out = Vec::new();
    for (n, name) in o.beside.iter().enumerate().take(40) {
        let name: String = part(name).chars().map(|c| if c.is_control() || "<>:\"|?*".contains(c) { '_' } else { c }).collect();
        let kind = Path::new(&name).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        if !["ass", "ssa", "srt", "vtt"].contains(&kind.as_str()) {
            continue;
        }
        let mut bytes = Vec::new();
        let Ok(r) = l.ask("GET", &format!("/m/{}/beside/{n}", o.key), 20).call() else { continue };
        let to = dir.join(&name);
        if r.into_reader().take(32 << 20).read_to_end(&mut bytes).is_ok() && std::fs::write(&to, bytes).is_ok() {
            out.push(to);
        }
    }
    out
}

// ---------------------------------------------------------------- its downloads (there.rs)

/// Why the server didn't do something.
#[derive(Clone, Debug, PartialEq)]
pub enum Trouble {
    /// It can't be reached.
    Away,
    /// Its VRV is from before this could be asked.
    Old,
    /// It doesn't know this PC any more.
    Stranger,
    /// Its own words.
    Said(String),
}

impl Trouble {
    pub fn say(&self, name: &str) -> String {
        match self {
            Trouble::Away => format!("{name} can’t be reached. Is that PC on, and its media server running?"),
            Trouble::Old => format!("{name} can’t take downloads from here yet: update VRV on that PC first."),
            Trouble::Stranger => format!("{name} doesn’t know this PC any more. Sign in again in Settings > Connect to a server."),
            Trouble::Said(s) => s.clone(),
        }
    }
}

pub enum Body<'a> {
    None,
    Json(serde_json::Value),
    Bytes(&'a [u8]),
}

// ---------------------------------------------------------------- deleting there

/// What can go from the server's disks, in its words.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Doomed {
    pub title: String,
    pub choices: Vec<Going>,
    /// What else changes with it.
    pub more: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Going {
    which: String,
    /// What was shown: when it's something else by then, nothing goes.
    mark: String,
    /// Only these of its episodes, by their ids there.
    #[serde(skip)]
    pub episodes: Vec<String>,
    pub label: String,
    pub info: String,
    pub place: String,
}

/// One of its shows, for Settings > Library > Manage library.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Whole {
    pub id: String,
    pub title: String,
    pub sub: String,
    pub done: bool,
    pub watched_at: u64,
    pub added: u64,
    pub bytes: u64,
    #[serde(flatten)]
    pub going: Going,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Went {
    pub name: String,
    pub bytes: u64,
}

impl Going {
    pub fn whole(&self) -> bool {
        self.which == "show"
    }
}

/// The disks there may be asleep, and a large folder takes its time.
const DISKS: u64 = 120;

fn told<T: serde::de::DeserializeOwned>(v: serde_json::Value) -> Result<T, Trouble> {
    serde_json::from_value(v).map_err(|_| Trouble::Old)
}

pub fn delete_look(show: &str) -> Result<Doomed, Trouble> {
    told(ask_for(DISKS, "GET", &format!("/app/delete/{show}"), &[], Body::None)?)
}

/// All its shows, and how large they are.
pub fn manage() -> Result<Vec<Whole>, Trouble> {
    #[derive(Deserialize)]
    struct All {
        shows: Vec<Whole>,
    }
    told::<All>(ask_for(DISKS, "GET", "/app/manage", &[], Body::None)?).map(|a| a.shows)
}

/// One of its episodes, to tick it alone.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct One {
    pub id: String,
    pub number: Option<u32>,
    pub title: String,
    /// "Season 2" where there's more than one.
    pub season: String,
    pub watched: bool,
    pub bytes: u64,
}

pub fn episodes(show: &str) -> Result<Vec<One>, Trouble> {
    #[derive(Deserialize)]
    struct All {
        episodes: Vec<One>,
    }
    told::<All>(ask_for(DISKS, "GET", &format!("/app/delete/{show}/episodes"), &[], Body::None)?).map(|a| a.episodes)
}

/// What goes with these of its episodes.
pub fn delete_look_some(show: &str, ids: &[String]) -> Result<Doomed, Trouble> {
    let mut d: Doomed = told(ask_for(DISKS, "POST", &format!("/app/delete/{show}/look"), &[], Body::Json(serde_json::json!({ "episodes": ids })))?)?;
    d.choices.iter_mut().for_each(|g| g.episodes = ids.to_vec());
    Ok(d)
}

/// `more`: another one follows, so the library there isn't read yet.
pub fn delete(show: &str, g: &Going, more: bool) -> Result<Went, Trouble> {
    let r = ask_for(DISKS, "POST", &format!("/app/delete/{show}"), &[], Body::Json(serde_json::json!({ "which": g.which, "mark": g.mark, "episodes": g.episodes, "more": more })));
    if !more {
        // Whatever came of it, the library there is looked at again.
        look();
    }
    told(r?)
}

/// A moment's patience while the server is being looked for.
pub fn wait(wanted: &dyn Fn() -> bool) {
    if line().is_none() {
        again(wanted);
    }
}

/// Asks the server something that VRV on this PC may ask.
pub fn ask(method: &str, path: &str, query: &[(&str, String)], body: Body) -> Result<serde_json::Value, Trouble> {
    ask_for(25, method, path, query, body)
}

fn ask_for(seconds: u64, method: &str, path: &str, query: &[(&str, String)], body: Body) -> Result<serde_json::Value, Trouble> {
    let Some(l) = line().clone() else { return Err(Trouble::Away) };
    let r = query.iter().fold(l.ask(method, path, seconds), |r, (k, v)| r.query(k, v));
    let r = match body {
        Body::None => r.call(),
        Body::Json(v) => r.set("Content-Type", "application/json").send_string(&v.to_string()),
        Body::Bytes(b) => r.set("Content-Type", "application/octet-stream").send_bytes(b),
    };
    match r {
        Ok(r) if r.status() == 204 => Ok(serde_json::Value::Null),
        Ok(r) => read(r).map_err(|_| Trouble::Old),
        Err(ureq::Error::Status(401, _)) => {
            look();
            Err(Trouble::Stranger)
        }
        Err(ureq::Error::Status(404 | 405, _)) => Err(Trouble::Old),
        Err(ureq::Error::Status(_, r)) => Err(Trouble::Said(r.into_string().ok().filter(|t| !t.is_empty() && t.len() < 400).unwrap_or_else(|| "The server couldn’t do that.".into()))),
        Err(_) => Err(Trouble::Away),
    }
}

// ---------------------------------------------------------------- pictures

fn posters() -> PathBuf {
    library::data_dir().join("connection-posters")
}

/// Where the picture from a show's own folder is kept here.
pub fn poster(id: &str) -> Option<PathBuf> {
    (!id.is_empty() && id.bytes().all(|b| b.is_ascii_hexdigit())).then(|| posters().join(id))
}

/// The pictures of a show's info, the most needed first, by their names.
pub fn pictures(m: &ShowMeta) -> impl Iterator<Item = (u8, &String)> {
    let names = m.tmdb_names.iter().flat_map(|t| t.episodes.values()).filter_map(|x| x.thumb.as_ref());
    m.cover.iter().map(|p| (0, p)).chain(m.banner.iter().map(|p| (1, p))).chain(m.episode_thumbs.values().chain(names).map(|p| (2, p)))
}

/// "9/cover.jpg", and nothing that leads elsewhere, whatever a server says.
fn plain(name: &str) -> bool {
    let fine = |x: &str| !x.is_empty() && x.len() < 100 && !x.starts_with('.') && !x.ends_with('.') && x.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'));
    name.split('/').all(fine) && name.split('/').count() < 5
}

/// A picture to fetch: how much it's needed, its name with the show's info or
/// (with `false`) the show's id, and whether an older one is replaced.
pub struct Wanted {
    pub first: u8,
    pub name: String,
    pub info: bool,
    pub again: bool,
}

/// Fetches pictures VRV hasn't got into its own folder for them (`cache`).
pub fn fetch(mut all: Vec<Wanted>, cache: PathBuf, tell: fn(News)) {
    static TURN: AtomicU64 = AtomicU64::new(0);
    // A newer list takes over from this one.
    let turn = TURN.fetch_add(1, Ordering::SeqCst) + 1;
    all.sort_by_key(|w| w.first);
    let _ = std::thread::Builder::new().name("vrv-connection-art".into()).spawn(move || {
        let (mut came, mut told, mut missed) = (0, Instant::now(), 0);
        for w in all {
            if TURN.load(Ordering::SeqCst) != turn || missed > 5 {
                break;
            }
            let (to, path) = if w.info {
                let name = w.name.replace('\\', "/");
                if !plain(&name) {
                    continue;
                }
                (cache.join(&name), format!("/app/art/{name}"))
            } else {
                let Some(p) = poster(&w.name) else { continue };
                (p, format!("/i/{}/cover", w.name))
            };
            if to.exists() && !w.again {
                continue;
            }
            let Some(l) = line().clone() else { break };
            let mut b = Vec::new();
            match l.ask("GET", &path, 20).call() {
                Ok(r) => {
                    if r.into_reader().take(32 << 20).read_to_end(&mut b).is_err() || b.is_empty() {
                        missed += 1;
                        continue;
                    }
                    let made = to.parent().is_some_and(|d| std::fs::create_dir_all(d).is_ok());
                    came += u32::from(made && library::write_whole(&to, &b).is_ok());
                }
                // It has none (yet).
                Err(ureq::Error::Status(..)) => {}
                _ => missed += 1,
            }
            if came > 0 && told.elapsed() > Duration::from_millis(1500) {
                (came, told) = (0, Instant::now());
                tell(News::Pictures);
            }
        }
        if came > 0 {
            tell(News::Pictures);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Library {
        serde_json::from_str(
            r#"{"name":"DEN","mark":"1","now":100,"folders":[{"name":"Anime"},{"name":"Films","films_tv":true}],"shows":[
            {"id":"a1","folder":0,"path":["Alpha","Season 1"],"videos":[{"id":"e1","name":"Alpha - 01.mkv","added":5},{"id":"e2","name":"Alpha - 02.mkv","added":6}],"info":{"id":9,"query":"","manual":false,"fetched":1,"not_found":false,"title":"Alpha!","romaji":"","description":"","genres":[],"year":null,"format":"TV","episodes":null,"score":null,"color":null,"cover":"9/cover.jpg","banner":null}},
            {"id":"b1","folder":1,"path":["..","Heat (1995)"],"videos":[{"id":"f1","name":"..\\Heat.mkv"}]},
            {"id":"c1","folder":7,"path":["Nowhere"],"videos":[{"id":"g1","name":"x.mkv"}]}],
            "progress":{"e1":{"pos":300.0,"dur":1400.0,"updated":90,"watched":false}}}"#,
        )
        .unwrap()
    }

    #[test]
    fn its_videos_join_the_library() {
        let l = sample();
        assert_eq!(l.roots(), [("vrv:\\server\\Anime".to_string(), false), ("vrv:\\server\\Films".to_string(), true)]);
        let ids = l.ids();
        assert_eq!(ids["vrv:\\server\\Anime\\Alpha\\Season 1\\Alpha - 02.mkv"], "e2");
        // Names that would lead elsewhere are only names.
        assert_eq!(ids["vrv:\\server\\Films\\_\\Heat (1995)\\.._Heat.mkv"], "f1");
        assert_eq!(ids.len(), 3);
        let mut st = library::Store::default();
        st.folders = vec!["E:\\Tv".into()];
        st.far = l.roots();
        let theirs = l.progress.clone().into_iter().map(|(id, p)| (ids.iter().find(|x| *x.1 == id).unwrap().0.clone(), p));
        assert!(merge(&mut st.progress, theirs, None));
        let v = st.view_of(&Disk::default().and(&l.disk()));
        assert_eq!(v.shows.iter().map(|s| (s.key.as_str(), s.episodes.len())).collect::<Vec<_>>(), [("vrv:\\server\\Films\\_\\Heat (1995)", 1), ("vrv:\\server\\Anime\\Alpha\\Season 1", 2)]);
        assert_eq!((v.continue_watching.len(), v.continue_watching[0].pos), (1, 300.0));
        assert!(st.films_tv(&v.shows[0].key) && !st.films_tv(&v.shows[1].key));
        // Left: none of it shows.
        st.far.clear();
        assert!(st.view_of(&Disk::default().and(&l.disk())).shows.is_empty());
        // No disk is ever asked for one in earnest.
        assert!(std::fs::metadata("vrv:\\server\\Anime").is_err() && std::fs::write("vrv:\\server\\x", b"x").is_err());
    }

    #[test]
    fn what_is_kept_for_the_next_start() {
        let kept = serde_json::to_string(&sample()).unwrap();
        assert!(!kept.contains("Alpha!") && !kept.contains("progress"));
        let back: Library = serde_json::from_str(&kept).unwrap();
        assert_eq!(back.ids(), sample().ids());
    }

    #[test]
    fn the_newer_progress_counts() {
        let p = |pos: f64, updated: u64, watched: bool| Progress { pos, dur: 100.0, updated, watched };
        let mut mine = BTreeMap::from([("a".to_string(), p(10.0, 50, false)), ("b".to_string(), p(10.0, 50, false)), ("c".to_string(), p(10.0, 50, false)), ("now".to_string(), p(1.0, 50, false))]);
        let theirs = [("a", p(60.0, 60, false)), ("b", p(60.0, 40, false)), ("c", p(10.4, 60, false)), ("d", p(5.0, 1, true)), ("now", p(90.0, 99, false))];
        assert!(merge(&mut mine, theirs.into_iter().map(|(f, p)| (f.to_string(), p)), Some("now")));
        assert_eq!(mine.iter().map(|(f, p)| (f.as_str(), p.pos)).collect::<Vec<_>>(), [("a", 60.0), ("b", 10.0), ("c", 10.0), ("d", 5.0), ("now", 1.0)]);
        // Its own words coming back are no news.
        assert!(!merge(&mut mine, [("a".to_string(), p(60.5, 61, false))].into_iter(), None));
        assert_eq!(here(BTreeMap::from([("x".to_string(), p(1.0, 100, false))]), -30)["x"].updated, 70);
    }

    #[test]
    fn addresses_as_they_are_typed() {
        assert_eq!(places(" vrv.example.com ").unwrap(), ["http://vrv.example.com", "http://vrv.example.com:8780"]);
        assert_eq!(places("HTTP://192.168.1.20:8780/library?x=1").unwrap(), ["http://192.168.1.20:8780"]);
        for bad in ["", "  ", "https://vrv.example.com", "a b", "me@host", "http://"] {
            assert!(places(bad).is_err(), "{bad}");
        }
        assert_eq!((nearness("http://127.0.0.1:8780"), nearness("http://192.168.1.20"), nearness("http://100.101.102.103:8780")), (0, 1, 2));
    }

    #[test]
    fn only_the_same_server_can_answer() {
        // RFC 4231, test case 2, and a key longer than a block (case 6).
        assert_eq!(hex(&keyed(b"Jefe", b"what do ya want for nothing?")), "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
        assert_eq!(hex(&keyed(&[0xaa; 131], b"Test Using Larger Than Block-Size Key - Hash Key First")), "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54");
        assert_ne!(proof("token", "one"), proof("token", "two"));
        let (a, b) = (nonce(), nonce());
        assert!(a.len() == 32 && a != b);
    }

    #[test]
    fn the_token_is_sealed() {
        let s = sealed(b"a token", false).unwrap();
        assert!(!s.windows(7).any(|w| w == b"a token"));
        assert_eq!(sealed(&unhex(&hex(&s)).unwrap(), true).unwrap(), b"a token");
        assert!(sealed(b"rubbish", true).is_none());
    }

    #[test]
    fn pictures_stay_in_their_folder() {
        assert!(plain("9/cover.jpg") && plain("tmdb/tv-1396/s01e01.jpg"));
        for bad in ["../library.json", "9/..", "C:/x.jpg", "/x.jpg", "9//x.jpg", "9/.x", "a b/c", ""] {
            assert!(!plain(bad), "{bad}");
        }
        assert!(poster("a1b2").is_some() && poster("..").is_none() && poster("").is_none());
    }
}
