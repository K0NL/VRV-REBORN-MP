//! The torrent engine: one rqbit session inside VRV, on its own tokio runtime.
//! Every method blocks the calling thread (VRV calls them from worker threads,
//! never from the UI thread for the slow ones: `resolve` and `add`).
//!
//! Stream mode (`stream`): a torrent played without keeping it. Its files go to
//! a cache in the state folder, `stream\<info hash>`; rqbit fetches only what
//! the player reads next (see cache.rs) and drops what was watched once the
//! cache is over its size (`trim_stream`). The cache is deleted when the
//! torrent is removed, and by `shutdown` and `start` for any left over.

use std::collections::{HashMap, HashSet};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use librqbit::api::TorrentIdOrHash;
use librqbit::dht::DhtPersistenceConfig;
use librqbit::limits::LimitsConfig;
use librqbit::storage::filesystem::part_path;
use librqbit::{
    AddTorrent, AddTorrentOptions, AddTorrentResponse, DhtSessionConfig, ListenerMode,
    ListenerOptions, ManagedTorrent, Session, SessionOptions, SessionPersistenceConfig,
    TorrentStatsState,
};

/// How the engine runs. Changing `interface`, `listen_port` or `dht` needs a
/// restart (a new `Engine`); limits and seeding change live.
#[derive(Clone, Debug)]
pub struct Config {
    /// Where downloads go (VRV's "VRV Downloads" folder).
    pub download_dir: PathBuf,
    /// rqbit's own state: the torrent list, resume data, DHT nodes.
    pub state_dir: PathBuf,
    /// Hold all torrent traffic to this network interface, by the name Windows
    /// shows (e.g. "ProtonVPN"). None: any interface. The engine refuses to
    /// start when the interface isn't up, rather than fall back to another.
    pub interface: Option<String>,
    /// Port for incoming connections from peers. None: one the system picks.
    pub listen_port: Option<u16>,
    /// KiB/s, None for no limit.
    pub upload_limit_kib: Option<u32>,
    pub download_limit_kib: Option<u32>,
    /// Keep uploading finished torrents while VRV is open. Off: a torrent is
    /// paused as soon as its wanted files are complete.
    pub seed: bool,
    /// Find peers through the DHT (normally on; tests switch it off).
    pub dht: bool,
}

impl Config {
    pub fn new(download_dir: PathBuf, state_dir: PathBuf) -> Self {
        Self {
            download_dir,
            state_dir,
            interface: None,
            listen_port: None,
            upload_limit_kib: None,
            download_limit_kib: None,
            seed: true,
            dht: true,
        }
    }
}

/// A torrent's identity inside this session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Id(pub usize);

/// A torrent's details, read before anything is downloaded (see `resolve`).
#[derive(Clone, Debug)]
pub struct Listing {
    pub info_hash: String,
    pub name: String,
    pub files: Vec<FileEntry>,
    /// Peers that answered while the details were fetched; `add` starts with
    /// them. Tests add their own.
    pub peers: Vec<SocketAddr>,
    torrent: bytes::Bytes,
}

impl Listing {
    /// A listing with file details only, for tests of code that chooses files.
    #[doc(hidden)]
    pub fn for_test(files: Vec<FileEntry>) -> Self {
        Self { info_hash: String::new(), name: "test".into(), files, peers: Vec::new(), torrent: bytes::Bytes::new() }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    /// The file's index in the torrent (what `add` and `stream` take).
    pub index: usize,
    /// Path inside the torrent, e.g. "Show S1\Show - 01.mkv".
    pub path: String,
    pub len: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// Checking data already on disk.
    Checking,
    Downloading,
    /// Wanted files complete, still uploading.
    Seeding,
    Paused,
    Error(String),
}

#[derive(Clone, Debug)]
pub struct Status {
    pub id: Id,
    pub info_hash: String,
    pub name: String,
    pub state: State,
    /// Bytes of the wanted files that are downloaded and checked.
    pub done: u64,
    /// Bytes of the wanted files.
    pub total: u64,
    pub down_bps: u64,
    pub up_bps: u64,
    /// Peers connected now.
    pub peers: u32,
    /// Peers known (connected or not).
    pub peers_seen: u32,
    pub uploaded: u64,
    /// The folder the torrent's files are in.
    pub folder: PathBuf,
    pub files: Vec<FileStatus>,
    /// Whether anyone knows what of its files is here. Not while they're being
    /// checked for the first time, or when that failed: they say 0 then.
    pub known: bool,
    /// Played in stream mode: nothing of it is kept (see `Engine::stream`).
    pub stream: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileStatus {
    pub index: usize,
    pub path: String,
    pub len: u64,
    /// Bytes downloaded and checked.
    pub done: u64,
    pub wanted: bool,
}

impl Status {
    /// Everything that was chosen is here. Not said while its files are being
    /// checked: `done` counts how much was looked at then.
    pub fn finished(&self) -> bool {
        self.state != State::Checking && self.total > 0 && self.done >= self.total
    }

    /// The files that didn't come whole, by their index: none of them while
    /// nobody knows. (They're deleted when the torrent leaves the list.)
    pub fn unfinished(&self) -> Vec<usize> {
        self.files.iter().filter(|f| self.known && f.done < f.len).map(|f| f.index).collect()
    }

    /// Where file `index` is (or will be) on disk.
    pub fn file_path(&self, index: usize) -> Option<PathBuf> {
        self.files.iter().find(|f| f.index == index).map(|f| self.folder.join(&f.path))
    }
}

pub struct Engine {
    // Declared before `rt`: dropped first, while the runtime still runs.
    session: Arc<Session>,
    server: crate::stream::Server,
    seed: Arc<AtomicBool>,
    interface: Option<String>,
    /// Where stream mode's caches go: `<state_dir>\stream`.
    stream_dir: PathBuf,
    /// rqbit's own list of torrents and what it has of them.
    session_dir: PathBuf,
    /// What was last known of each torrent's files, by its hash: rqbit doesn't
    /// say while it checks them, and after it failed.
    counted: Mutex<HashMap<String, Vec<u64>>>,
    rt: tokio::runtime::Runtime,
}

/// What `Engine::stream` started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Streamed {
    /// A stream cache: nothing is kept.
    Cache(Id),
    /// The torrent is already a download here, so it plays from that, and
    /// nothing about it changed (rqbit holds a torrent once).
    Download(Id),
}

/// Where the player is, for `Engine::trim_stream`.
#[derive(Clone, Debug)]
pub struct Trim {
    /// The file playing.
    pub file: usize,
    /// Where the player is in it, in bytes.
    pub playhead: u64,
    /// The file's average bitrate (its size over its duration); 0 if unknown.
    pub bytes_per_sec: u64,
    /// The most the cache may hold, in bytes.
    pub cap: u64,
    /// The next episode in the same torrent, whose start and end stay.
    pub next: Option<usize>,
    /// Files that stay whole: the playing file's subtitle files (the player
    /// read them from the disk). Any other file's pieces go.
    pub keep: Vec<usize>,
}

/// A path under a folder, ignoring case (Windows).
fn is_under(path: &Path, dir: &Path) -> bool {
    let (p, d) = (path.to_string_lossy().to_lowercase(), dir.to_string_lossy().to_lowercase());
    let d = d.trim_end_matches(['\\', '/']);
    p.len() > d.len() && p.starts_with(d) && matches!(p.as_bytes()[d.len()], b'\\' | b'/')
}

/// A file's path in a torrent leads nowhere else. rqbit refuses ".." and
/// slashes in names; on Windows "C:x" would lead to another drive, too, and
/// "a:b" into a hidden part of a file.
fn stays_inside(path: &str) -> bool {
    !path.contains(':') || !cfg!(windows)
}

fn bps(kib: Option<u32>) -> Option<NonZeroU32> {
    kib.and_then(|k| NonZeroU32::new(k.saturating_mul(1024)))
}

impl Engine {
    pub fn start(cfg: &Config) -> Result<Engine> {
        std::fs::create_dir_all(&cfg.download_dir)
            .with_context(|| format!("create {}", cfg.download_dir.display()))?;
        std::fs::create_dir_all(cfg.state_dir.join("session"))
            .with_context(|| format!("create {}", cfg.state_dir.display()))?;

        let adapter = match &cfg.interface {
            Some(name) => Some(
                crate::net::find(name)
                    .filter(|a| a.usable())
                    .with_context(|| format!("network interface {name:?} is not connected"))?,
            ),
            None => None,
        };
        // An interface without IPv6 can't carry it: say so to rqbit instead of
        // letting every IPv6 attempt fail.
        let ipv4_only = adapter.as_ref().is_some_and(|a| a.v6.is_empty());
        let bound = cfg.interface.is_some();
        let port = cfg.listen_port.unwrap_or(0);

        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .thread_name("vrv-torrent")
            .enable_all()
            .build()
            .context("start the torrent runtime")?;

        let opts = SessionOptions {
            dht: cfg.dht.then(|| DhtSessionConfig {
                bootstrap_addrs: None,
                // The same number as the TCP port: one forwarded port serves both.
                port: cfg.listen_port,
                persistence: Some(DhtPersistenceConfig {
                    dump_interval: None,
                    config_filename: Some(cfg.state_dir.join("dht.json")),
                }),
            }),
            bind_device_name: cfg.interface.clone(),
            fastresume: true,
            persistence: Some(SessionPersistenceConfig::Json {
                folder: Some(cfg.state_dir.join("session")),
            }),
            listen: Some(ListenerOptions {
                // rqbit's own default; its uTP listener is still experimental.
                mode: ListenerMode::TcpOnly,
                listen_addr: if ipv4_only {
                    (Ipv4Addr::UNSPECIFIED, port).into()
                } else {
                    (Ipv6Addr::UNSPECIFIED, port).into()
                },
                // UPnP asks the home router to forward a port to this PC's own
                // address: never while traffic is held to a VPN.
                enable_upnp_port_forwarding: !bound,
                ipv4_only,
                ..Default::default()
            }),
            // Local Service Discovery announces on the home network.
            disable_local_service_discovery: bound,
            ratelimits: LimitsConfig {
                upload_bps: bps(cfg.upload_limit_kib),
                download_bps: bps(cfg.download_limit_kib),
            },
            // Each open stream holds one of these for as long as it is open
            // (rqbit's default is 8): playback, the subtitle scan and their
            // reconnects can hold several at once.
            runtime_worker_threads: Some(16),
            ipv4_only,
            ..Default::default()
        };
        // Before rqbit reads what it was doing.
        if let Err(e) = crate::deleted::forget(&cfg.state_dir.join("session")) {
            eprintln!("torrents: {e:#}");
        }
        let session = rt
            .block_on(Session::new_with_opts(cfg.download_dir.clone(), opts))
            .context("start the torrent session")?;

        let server = crate::stream::Server::start(&rt, Arc::downgrade(&session))?;
        let engine = Engine {
            session,
            server,
            seed: Arc::new(AtomicBool::new(cfg.seed)),
            interface: cfg.interface.clone(),
            stream_dir: cfg.state_dir.join("stream"),
            session_dir: cfg.state_dir.join("session"),
            counted: Mutex::default(),
            rt,
        };
        engine.sweep_streams();
        engine.spawn_seed_policy();
        Ok(engine)
    }

    /// Deletes stream caches left by a run that didn't end cleanly (rqbit
    /// brings their torrents back, without the stream setting), and whatever
    /// else is in the folder: everything there is a cache.
    fn sweep_streams(&self) {
        let left: Vec<Id> = self.session.with_torrents(|it| {
            it.filter(|(_, h)| is_under(h.output_folder(), &self.stream_dir)).map(|(id, _)| Id(id)).collect()
        });
        for id in left {
            let _ = self.remove(id, true);
        }
        if self.stream_dir.is_absolute() && self.stream_dir.is_dir() {
            let _ = std::fs::remove_dir_all(&self.stream_dir);
        }
    }

    /// The interface traffic is held to, if any.
    pub fn interface(&self) -> Option<&str> {
        self.interface.as_deref()
    }

    /// The address peers can connect to (the port to forward).
    pub fn listen_addr(&self) -> Option<SocketAddr> {
        self.session.listen_addr()
    }

    pub fn set_limits(&self, upload_kib: Option<u32>, download_kib: Option<u32>) {
        self.session.ratelimits.set_upload_bps(bps(upload_kib));
        self.session.ratelimits.set_download_bps(bps(download_kib));
    }

    pub fn set_seeding(&self, on: bool) {
        self.seed.store(on, Ordering::Relaxed);
    }

    /// With seeding off, pause each torrent once its wanted files are complete.
    fn spawn_seed_policy(&self) {
        let session = Arc::downgrade(&self.session);
        let seed = self.seed.clone();
        self.rt.spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(2)).await;
                let Some(session) = session.upgrade() else { return };
                if seed.load(Ordering::Relaxed) {
                    continue;
                }
                let done: Vec<Arc<ManagedTorrent>> = session.with_torrents(|it| {
                    it.filter(|(_, h)| {
                        let s = h.stats();
                        matches!(s.state, TorrentStatsState::Live) && s.finished && !h.is_stream_cache()
                    })
                    .map(|(_, h)| h.clone())
                    .collect()
                });
                for h in done {
                    let _ = session.pause(&h).await;
                }
            }
        });
    }

    /// Reads a torrent's details without downloading it: `source` is a magnet
    /// link, an http(s) link to a .torrent, an info hash, or a .torrent file on
    /// this PC. For a magnet the details come from peers, so this can take a
    /// while; `cancel` stops waiting.
    pub fn resolve(&self, source: &str, timeout: Duration, cancel: &AtomicBool) -> Result<Listing> {
        let source = source.trim();
        let add = if Path::new(source).is_file() {
            AddTorrent::from_local_filename(source)?
        } else {
            AddTorrent::from_url(source)
        };
        let opts = AddTorrentOptions { list_only: true, ..Default::default() };
        let session = &self.session;
        let response = self.rt.block_on(async move {
            let work = tokio::time::timeout(timeout, session.add_torrent(add, Some(opts)));
            let stop = async {
                while !cancel.load(Ordering::Relaxed) {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            };
            tokio::select! {
                r = work => r.map_err(|_| anyhow::anyhow!("no peer sent the torrent's details within {} s", timeout.as_secs()))?,
                _ = stop => bail!("cancelled"),
            }
        })?;
        match response {
            AddTorrentResponse::ListOnly(l) => {
                let files: Vec<FileEntry> = l
                    .info
                    .iter_file_details()
                    .enumerate()
                    .filter(|(_, f)| !f.attrs().padding)
                    .map(|(index, f)| FileEntry {
                        index,
                        path: f.filename.to_pathbuf().to_string_lossy().into_owned(),
                        len: f.len,
                    })
                    .collect();
                if let Some(f) = files.iter().find(|f| !stays_inside(&f.path)) {
                    bail!("it holds a file Windows can't name: {}", f.path);
                }
                Ok(Listing {
                    info_hash: l.info_hash.as_string(),
                    name: l.info.name().map(|n| n.into_owned()).unwrap_or_else(|| l.info_hash.as_string()),
                    files,
                    peers: l.seen_peers,
                    torrent: l.torrent_bytes,
                })
            }
            AddTorrentResponse::AlreadyManaged(_, h) | AddTorrentResponse::Added(_, h) => {
                let st = status_of(h.id(), &h);
                let torrent = h.with_metadata(|m| m.torrent_bytes.clone())?;
                Ok(Listing {
                    info_hash: st.info_hash,
                    name: st.name,
                    files: st
                        .files
                        .into_iter()
                        .map(|f| FileEntry { index: f.index, path: f.path, len: f.len })
                        .collect(),
                    peers: Vec::new(),
                    torrent,
                })
            }
        }
    }

    /// Starts downloading `files` (indexes from the listing). A torrent already
    /// here gets them added to the files it wants. `folder`: where its files
    /// go, their paths in the torrent below it (None: the download folder,
    /// plus a folder named after the torrent when it has several files).
    pub fn add(&self, listing: &Listing, files: &[usize], folder: Option<&Path>) -> Result<Id> {
        if files.is_empty() {
            bail!("no files chosen");
        }
        let opts = AddTorrentOptions {
            only_files: Some(files.to_vec()),
            output_folder: folder.map(|f| f.to_string_lossy().into_owned()),
            // Lets rqbit pick up files already on disk (it checks them).
            overwrite: true,
            initial_peers: (!listing.peers.is_empty()).then(|| listing.peers.clone()),
            ..Default::default()
        };
        // Downloading a torrent that is streaming: the cache makes way.
        if let Some(id) = self.find(&listing.info_hash).filter(|id| self.is_stream(*id)) {
            self.remove(id, true)?;
        }
        let session = &self.session;
        let add = AddTorrent::TorrentFileBytes(listing.torrent.clone());
        self.rt.block_on(async move {
            match session.add_torrent(add, Some(opts)).await? {
                AddTorrentResponse::Added(id, _) => Ok(Id(id)),
                AddTorrentResponse::AlreadyManaged(id, h) => {
                    let all = h.with_metadata(|m| (0..m.file_infos.len()).collect::<Vec<_>>())?;
                    let mut wanted: HashSet<usize> = h.only_files().unwrap_or(all).into_iter().collect();
                    wanted.extend(files.iter().copied());
                    session.update_only_files(&h, &wanted).await?;
                    if h.is_paused() {
                        session.unpause(&h).await?;
                    }
                    Ok(Id(id))
                }
                AddTorrentResponse::ListOnly(_) => bail!("unexpected list-only response"),
            }
        })
    }

    /// The address Veyra plays file `file` of torrent `id` from, also while it
    /// downloads (see stream.rs).
    pub fn stream_url(&self, id: Id, file: usize) -> Result<String> {
        let name = self.file_name(id, file)?;
        Ok(self.server.url(id.0, file, &name))
    }

    /// Stream mode: where Veyra's subtitle scan reads a Matroska file's
    /// embedded subtitles without fetching anything: a live view of the
    /// subtitle blocks already here (stream.rs, mkv.rs). None for a file that
    /// isn't a stream cache's, isn't Matroska, has no subtitle tracks, or whose
    /// start isn't here (`prepare` fetches it): the scan reads the file then.
    pub fn subtitle_url(&self, id: Id, file: usize) -> Result<Option<String>> {
        let h = self.handle(id)?;
        if !h.is_stream_cache() {
            return Ok(None);
        }
        let mut src = crate::mkv::CacheFile::new(h, file)?;
        if crate::mkv::probe(&mut src)?.is_none() {
            return Ok(None);
        }
        let name = self.file_name(id, file)?;
        Ok(Some(self.server.subs_url(id.0, file, &name)))
    }

    /// A subtitle view being read (see `subtitle_url`): (clusters read,
    /// subtitle blocks found).
    pub fn subtitle_view_counts(&self, id: Id, file: usize) -> Option<(u64, u64)> {
        self.server.view_counts(id.0, file)
    }

    fn file_name(&self, id: Id, file: usize) -> Result<String> {
        self.handle(id)?
            .with_metadata(|m| m.file_infos.get(file).map(|f| f.relative_filename.to_string_lossy().into_owned()))?
            .with_context(|| format!("torrent {} has no file {file}", id.0))
    }

    /// Waits until the start and the end of a file are downloaded: the player
    /// reads both when it opens a file (headers, fonts, the seek index), and
    /// would give up on a slow start. Reading them also moves those pieces to
    /// the front of the queue. Progress: `status`.
    pub fn prepare(&self, id: Id, file: usize, timeout: Duration, cancel: &AtomicBool) -> Result<()> {
        use tokio::io::AsyncSeekExt;
        const HEAD: u64 = 8 << 20;
        const TAIL: u64 = 4 << 20;
        let h = self.handle(id)?;
        let len = h
            .with_metadata(|m| m.file_infos.get(file).map(|f| f.len))?
            .with_context(|| format!("torrent {} has no file {file}", id.0))?;
        self.rt.block_on(async move {
            let work = async {
                let mut s = h.clone().stream(file).await?;
                let mut buf = vec![0u8; 256 * 1024];
                skip(&mut s, &mut buf, len.min(HEAD)).await?;
                let tail = len.min(TAIL);
                s.seek(std::io::SeekFrom::Start(len - tail)).await?;
                skip(&mut s, &mut buf, tail).await?;
                Ok::<_, anyhow::Error>(())
            };
            let stop = async {
                while !cancel.load(Ordering::Relaxed) {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            };
            tokio::select! {
                r = tokio::time::timeout(timeout, work) => r.map_err(|_| anyhow::anyhow!("the start of the file didn't arrive within {} s", timeout.as_secs()))?,
                _ = stop => bail!("cancelled"),
            }
        })
    }

    /// Replaces the files a torrent wants.
    pub fn set_files(&self, id: Id, files: &[usize]) -> Result<()> {
        if files.is_empty() {
            bail!("no files chosen");
        }
        let h = self.handle(id)?;
        let wanted: HashSet<usize> = files.iter().copied().collect();
        let session = &self.session;
        self.rt.block_on(async move {
            session.update_only_files(&h, &wanted).await?;
            if h.is_paused() {
                session.unpause(&h).await?;
            }
            Ok(())
        })
    }

    /// Stream mode: plays file `file` without keeping it. The torrent goes to a
    /// cache in the state folder and fetches only what the player reads next
    /// (`set_stream_window`), never the rest; `trim_stream` keeps the cache
    /// under its size; `remove` deletes it. A torrent that is already a stream
    /// moves to `file`; one that is a download stays as it is.
    pub fn stream(&self, listing: &Listing, file: usize) -> Result<Streamed> {
        if let Some(id) = self.find(&listing.info_hash) {
            if !self.is_stream(id) {
                return Ok(Streamed::Download(id));
            }
            self.stream_switch(id, file)?;
            return Ok(Streamed::Cache(id));
        }
        let folder = self.stream_dir.join(listing.info_hash.to_lowercase());
        let opts = AddTorrentOptions {
            only_files: Some(vec![file]),
            output_folder: Some(folder.to_string_lossy().into_owned()),
            overwrite: true,
            initial_peers: (!listing.peers.is_empty()).then(|| listing.peers.clone()),
            stream_cache: true,
            ..Default::default()
        };
        let session = &self.session;
        let add = AddTorrent::TorrentFileBytes(listing.torrent.clone());
        self.rt.block_on(async move {
            match session.add_torrent(add, Some(opts)).await? {
                AddTorrentResponse::Added(id, _) => Ok(Streamed::Cache(Id(id))),
                AddTorrentResponse::AlreadyManaged(id, _) => Ok(Streamed::Download(Id(id))),
                AddTorrentResponse::ListOnly(_) => bail!("unexpected list-only response"),
            }
        })
    }

    /// Whether torrent `id` is a stream cache (also one rqbit brought back
    /// from a run that didn't end cleanly).
    pub fn is_stream(&self, id: Id) -> bool {
        self.handle(id).is_ok_and(|h| h.is_stream_cache() || is_under(h.output_folder(), &self.stream_dir))
    }

    /// A stream cache moves on to another of its files (the next episode of a
    /// batch): only that one is wanted, and the pieces outside it go.
    pub fn stream_switch(&self, id: Id, file: usize) -> Result<()> {
        self.set_files(id, &[file])?;
        let h = self.handle(id)?;
        let (span, piece_len, total_len) = span_of(&h, file)?;
        let drop = crate::cache::outside(&h.have_pieces()?, piece_len, total_len, span);
        h.forget_pieces(&drop)?;
        Ok(())
    }

    /// How far ahead of the player a stream cache fetches, in bytes (see
    /// `cache::window`).
    pub fn set_stream_window(&self, id: Id, bytes: u64) -> Result<()> {
        self.handle(id)?.set_stream_window(bytes);
        Ok(())
    }

    /// Keeps a stream cache under `t.cap` (see `cache::trim`). Returns the
    /// bytes it dropped.
    pub fn trim_stream(&self, id: Id, t: &Trim) -> Result<u64> {
        let h = self.handle(id)?;
        let (file, piece_len, total_len) = span_of(&h, t.file)?;
        let next = match t.next {
            Some(n) => Some(span_of(&h, n)?.0),
            None => None,
        };
        let keep = t.keep.iter().map(|&k| span_of(&h, k).map(|s| s.0)).collect::<Result<Vec<_>>>()?;
        let have = h.have_pieces()?;
        let drop = crate::cache::trim(&crate::cache::Now {
            piece_len,
            total_len,
            have: &have,
            cap: t.cap,
            file,
            playhead: t.playhead,
            window: h.stream_window(),
            behind: crate::cache::behind(t.bytes_per_sec, t.cap),
            next,
            keep: &keep,
        });
        if drop.is_empty() {
            return Ok(0);
        }
        h.forget_pieces(&drop)
    }

    /// What reads torrent `id` now: (file, byte offset in it) for each open
    /// stream (the player, a subtitle scan, a seek-bar preview).
    pub fn readers(&self, id: Id) -> Result<Vec<(usize, u64)>> {
        Ok(self.handle(id)?.stream_positions())
    }

    /// The parts of file `file` on disk, as fractions of it (0 to 1), for the
    /// seek bar.
    pub fn fetched(&self, id: Id, file: usize) -> Result<Vec<(f32, f32)>> {
        let h = self.handle(id)?;
        let len = h
            .with_metadata(|m| m.file_infos.get(file).map(|f| f.len))?
            .with_context(|| format!("torrent {} has no file {file}", id.0))?;
        Ok(crate::cache::fractions(&h.have_ranges(file)?, len))
    }

    /// Fetches the start and end of file `file` in the background (the next
    /// episode, so it opens at once), as `prepare` would, without waiting.
    pub fn prefetch(&self, id: Id, file: usize) -> Result<()> {
        use tokio::io::AsyncSeekExt;
        let h = self.handle(id)?;
        let len = h
            .with_metadata(|m| m.file_infos.get(file).map(|f| f.len))?
            .with_context(|| format!("torrent {} has no file {file}", id.0))?;
        self.rt.spawn(async move {
            let work = async {
                let mut s = h.clone().stream(file).await?;
                let mut buf = vec![0u8; 256 * 1024];
                skip(&mut s, &mut buf, len.min(crate::cache::HEAD)).await?;
                let tail = len.min(crate::cache::TAIL);
                s.seek(std::io::SeekFrom::Start(len - tail)).await?;
                skip(&mut s, &mut buf, tail).await?;
                Ok::<_, anyhow::Error>(())
            };
            let _ = tokio::time::timeout(Duration::from_secs(600), work).await;
        });
        Ok(())
    }

    pub fn torrents(&self) -> Vec<Status> {
        self.session.with_torrents(|it| it.map(|(id, h)| self.status_of(id, h)).collect())
    }

    pub fn status(&self, id: Id) -> Option<Status> {
        self.session.get(TorrentIdOrHash::Id(id.0)).map(|h| self.status_of(id.0, &h))
    }

    fn status_of(&self, id: usize, h: &Arc<ManagedTorrent>) -> Status {
        let mut st = status_of(id, h);
        st.stream = h.is_stream_cache() || is_under(&st.folder, &self.stream_dir);
        let mut counted = self.counted.lock().unwrap_or_else(|e| e.into_inner());
        if st.known {
            counted.insert(st.info_hash.clone(), st.files.iter().map(|f| f.done).collect());
            return st;
        }
        // From before, or as it was last saved.
        let last = counted.entry(st.info_hash.clone()).or_insert_with(|| {
            let saved = crate::deleted::saved(&self.session_dir, &st.info_hash).unwrap_or_default();
            st.files.iter().map_while(|f| saved.get(&f.index).map(|whole| if *whole { f.len } else { 0 })).collect()
        });
        if !last.is_empty() && last.len() == st.files.len() {
            st.known = true;
            st.files.iter_mut().zip(last.iter()).for_each(|(f, done)| f.done = *done);
        }
        st
    }

    pub fn find(&self, info_hash: &str) -> Option<Id> {
        self.session.with_torrents(|it| {
            for (id, h) in it {
                if h.info_hash().as_string().eq_ignore_ascii_case(info_hash) {
                    return Some(Id(id));
                }
            }
            None
        })
    }

    pub fn pause(&self, id: Id) -> Result<()> {
        let h = self.handle(id)?;
        self.rt.block_on(self.session.pause(&h))
    }

    pub fn resume(&self, id: Id) -> Result<()> {
        let h = self.handle(id)?;
        self.rt.block_on(self.session.unpause(&h))
    }

    /// Pauses every torrent (the bound interface went away).
    pub fn pause_all(&self) {
        for t in self.torrents() {
            if !matches!(t.state, State::Paused) {
                let _ = self.pause(t.id);
            }
        }
    }

    /// Removes a torrent; with `delete_files`, its downloaded files too. A
    /// stream cache always goes with its files and folder.
    pub fn remove(&self, id: Id, delete_files: bool) -> Result<()> {
        let cache = self
            .handle(id)
            .ok()
            .map(|h| h.output_folder().to_path_buf())
            .filter(|f| is_under(f, &self.stream_dir));
        let delete_files = delete_files || cache.is_some();
        // What's left of files that weren't chosen goes in any case.
        let parts: Vec<PathBuf> = self.status(id).map_or(Vec::new(), |s| s.files.iter().map(|f| part_path(&s.folder, &s.info_hash, f.index, Path::new(&f.path))).collect());
        let hash = self.handle(id).ok().map(|h| h.info_hash().as_string());
        self.rt.block_on(self.session.delete(TorrentIdOrHash::Id(id.0), delete_files))?;
        // Added again, it's looked at anew.
        if let Some(h) = hash {
            self.counted.lock().unwrap_or_else(|e| e.into_inner()).remove(&h);
        }
        for p in parts {
            let _ = std::fs::remove_file(p);
        }
        if let Some(folder) = cache {
            let _ = std::fs::remove_dir_all(folder);
        }
        Ok(())
    }

    /// Deletes the stream caches, then pauses every torrent (rqbit saves where
    /// each one is) and stops the session: no more connections. The engine
    /// can't be used after this.
    pub fn shutdown(&self) {
        for t in self.torrents().into_iter().filter(|t| t.stream) {
            let _ = self.remove(t.id, true);
        }
        let session = self.session.clone();
        self.rt.block_on(async move {
            let _ = tokio::time::timeout(Duration::from_secs(3), session.stop()).await;
        });
    }

    pub(crate) fn handle(&self, id: Id) -> Result<Arc<ManagedTorrent>> {
        self.session.get(TorrentIdOrHash::Id(id.0)).with_context(|| format!("no torrent {}", id.0))
    }
}

/// File `file`'s place in the torrent, the piece size and the torrent's size.
fn span_of(h: &ManagedTorrent, file: usize) -> Result<(crate::cache::Span, u64, u64)> {
    h.with_metadata(|m| {
        m.file_infos.get(file).map(|f| {
            (
                crate::cache::Span { offset: f.offset_in_torrent, len: f.len },
                m.lengths().default_piece_length() as u64,
                m.lengths().total_length(),
            )
        })
    })?
    .with_context(|| format!("no file {file}"))
}

/// Reads and drops `left` bytes (fewer at the end of the stream).
async fn skip<R: tokio::io::AsyncRead + Unpin>(s: &mut R, buf: &mut [u8], mut left: u64) -> std::io::Result<()> {
    use tokio::io::AsyncReadExt;
    while left > 0 {
        let want = buf.len().min(usize::try_from(left).unwrap_or(usize::MAX));
        let n = s.read(&mut buf[..want]).await?;
        if n == 0 {
            break;
        }
        left -= n as u64;
    }
    Ok(())
}

fn status_of(id: usize, h: &Arc<ManagedTorrent>) -> Status {
    let st = h.stats();
    let wanted: Option<HashSet<usize>> = h.only_files().map(|v| v.into_iter().collect());
    let wants = |index: usize| wanted.as_ref().is_none_or(|w| w.contains(&index));
    let files = h
        .with_metadata(|m| {
            m.file_infos
                .iter()
                .enumerate()
                .filter(|(_, f)| !f.attrs.padding)
                .map(|(index, f)| FileStatus {
                    index,
                    path: f.relative_filename.to_string_lossy().into_owned(),
                    len: f.len,
                    // The torrent is finished a moment before its last file's
                    // own count says so.
                    done: if st.finished && wants(index) { f.len } else { st.file_progress.get(index).copied().unwrap_or(0) },
                    wanted: wants(index),
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let state = match st.state {
        TorrentStatsState::Initializing { .. } => State::Checking,
        TorrentStatsState::Live if st.finished => State::Seeding,
        TorrentStatsState::Live => State::Downloading,
        TorrentStatsState::Paused => State::Paused,
        TorrentStatsState::Error => State::Error(st.error.clone().unwrap_or_else(|| "error".into())),
    };
    let (down_bps, up_bps, peers, peers_seen) = match &st.live {
        Some(l) => (
            l.download_speed.as_bytes(),
            l.upload_speed.as_bytes(),
            l.snapshot.peer_stats.live,
            l.snapshot.peer_stats.seen,
        ),
        None => (0, 0, 0, 0),
    };
    let info_hash = h.info_hash().as_string();
    Status {
        id: Id(id),
        name: h.name().unwrap_or_else(|| info_hash.clone()),
        info_hash,
        state,
        done: st.progress_bytes,
        total: st.total_bytes,
        down_bps,
        up_bps,
        peers,
        peers_seen,
        uploaded: st.uploaded_bytes,
        folder: h.output_folder().to_path_buf(),
        files,
        known: !st.file_progress.is_empty(),
        stream: h.is_stream_cache(),
    }
}

#[cfg(test)]
mod tests {
    use super::{is_under, stays_inside};
    use std::path::Path;

    #[test]
    fn names_that_lead_elsewhere() {
        assert!(stays_inside("Show S1\\Show - 01.mkv"));
        assert!(!cfg!(windows) || !stays_inside("C:Windows\\x.dll") && !stays_inside("Show\\a.mkv:hidden"));
    }

    #[test]
    fn under_a_folder_ignores_case_and_needs_a_separator() {
        let d = Path::new(r"C:\Data\torrents\stream");
        assert!(is_under(Path::new(r"c:\data\Torrents\STREAM\abc"), d));
        assert!(is_under(Path::new(r"C:\Data\torrents\stream\abc\x.mkv"), d));
        assert!(is_under(Path::new(r"C:\Data\torrents\stream\abc"), Path::new(r"C:\Data\torrents\stream\")));
        assert!(!is_under(Path::new(r"C:\Data\torrents\streams\abc"), d));
        assert!(!is_under(d, d));
        assert!(!is_under(Path::new(r"D:\Videos\VRV Downloads\abc"), d));
    }
}
