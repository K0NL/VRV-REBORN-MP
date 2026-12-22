//! The engine end to end without the internet: a seeder session and VRV's
//! engine on this PC, the engine held to the loopback interface (the Windows
//! binding patch carrying real rqbit traffic). No DHT, no trackers.
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use librqbit::{AddTorrent, AddTorrentOptions, ListenerOptions, Session, SessionOptions};
use torrent::{Config, Engine, State, Streamed, Trim};

pub fn temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("vrv-torrent-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Deterministic bytes that don't compress or repeat.
pub fn test_bytes(len: usize) -> Vec<u8> {
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

pub struct Seeder {
    pub rt: tokio::runtime::Runtime,
    pub session: std::sync::Arc<Session>,
    pub torrent_file: PathBuf,
    pub data: Vec<u8>,
}

/// A torrent of one file, seeded on 127.0.0.1.
pub fn seeder(dir: &Path, name: &str, len: usize) -> Seeder {
    seeder_of(dir, name, test_bytes(len))
}

/// A torrent of one file holding `data`, seeded on 127.0.0.1.
pub fn seeder_of(dir: &Path, name: &str, data: Vec<u8>) -> Seeder {
    let file = dir.join(name);
    std::fs::write(&file, &data).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let (session, torrent_file) = rt.block_on(async {
        let spawner = librqbit::spawn_utils::BlockingSpawner::new(1);
        let created = librqbit::create_torrent(
            &file,
            librqbit::CreateTorrentOptions { name: None, trackers: vec![], piece_length: Some(256 * 1024) },
            &spawner,
        )
        .await
        .unwrap();
        let bytes = created.as_bytes().unwrap();
        let torrent_file = dir.join(format!("{name}.torrent"));
        std::fs::write(&torrent_file, &bytes).unwrap();
        let session = Session::new_with_opts(
            dir.to_path_buf(),
            SessionOptions {
                dht: None,
                disable_local_service_discovery: true,
                listen: Some(ListenerOptions { listen_addr: "127.0.0.1:0".parse().unwrap(), ..Default::default() }),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let h = session
            .add_torrent(
                AddTorrent::TorrentFileBytes(bytes),
                Some(AddTorrentOptions { output_folder: Some(dir.to_string_lossy().into_owned()), overwrite: true, ..Default::default() }),
            )
            .await
            .unwrap()
            .into_handle()
            .unwrap();
        h.wait_until_completed().await.unwrap();
        (session, torrent_file)
    });
    Seeder { rt, session, torrent_file, data }
}

/// A torrent of a folder of files (a batch), seeded on 127.0.0.1. `data` is
/// the files one after another, as in the torrent.
pub fn batch_seeder(dir: &Path, name: &str, files: &[(&str, usize)]) -> Seeder {
    let folder = dir.join(name);
    std::fs::create_dir_all(&folder).unwrap();
    let mut data = Vec::new();
    for (i, (file, len)) in files.iter().enumerate() {
        let mut bytes = test_bytes(*len);
        bytes.iter_mut().for_each(|b| *b ^= i as u8 * 31 + 7);
        std::fs::write(folder.join(file), &bytes).unwrap();
        data.extend(bytes);
    }
    let rt = tokio::runtime::Runtime::new().unwrap();
    let (session, torrent_file) = rt.block_on(async {
        let spawner = librqbit::spawn_utils::BlockingSpawner::new(1);
        let created = librqbit::create_torrent(
            &folder,
            librqbit::CreateTorrentOptions { name: None, trackers: vec![], piece_length: Some(256 * 1024) },
            &spawner,
        )
        .await
        .unwrap();
        let bytes = created.as_bytes().unwrap();
        let torrent_file = dir.join(format!("{name}.torrent"));
        std::fs::write(&torrent_file, &bytes).unwrap();
        let session = Session::new_with_opts(
            dir.to_path_buf(),
            SessionOptions {
                dht: None,
                disable_local_service_discovery: true,
                listen: Some(ListenerOptions { listen_addr: "127.0.0.1:0".parse().unwrap(), ..Default::default() }),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let h = session
            .add_torrent(
                AddTorrent::TorrentFileBytes(bytes),
                Some(AddTorrentOptions { output_folder: Some(folder.to_string_lossy().into_owned()), overwrite: true, ..Default::default() }),
            )
            .await
            .unwrap()
            .into_handle()
            .unwrap();
        h.wait_until_completed().await.unwrap();
        (session, torrent_file)
    });
    Seeder { rt, session, torrent_file, data }
}

pub fn loopback() -> String {
    torrent::net::adapters().unwrap().into_iter().find(|a| a.loopback).unwrap().name
}

pub fn engine(tag: &str) -> (Engine, PathBuf) {
    let root = temp_dir(tag);
    let mut cfg = Config::new(root.join("downloads"), root.join("state"));
    cfg.interface = Some(loopback());
    cfg.dht = false;
    (Engine::start(&cfg).unwrap(), root)
}

#[test]
fn downloads_from_a_local_seeder_through_the_bound_interface() {
    let seed_dir = temp_dir("seed");
    let s = seeder(&seed_dir, "clip.bin", 6 * 1024 * 1024 + 12345);
    let (engine, root) = engine("leech");

    let mut listing = engine.resolve(&s.torrent_file.to_string_lossy(), Duration::from_secs(10), &AtomicBool::new(false)).unwrap();
    assert_eq!(listing.files.len(), 1);
    assert_eq!(listing.files[0].len, s.data.len() as u64);
    listing.peers.push(s.session.listen_addr().unwrap());
    let id = engine.add(&listing, &[0], None).unwrap();

    let start = Instant::now();
    let st = loop {
        let st = engine.status(id).unwrap();
        if st.finished() {
            break st;
        }
        assert!(start.elapsed() < Duration::from_secs(60), "not finished: {st:?}");
        std::thread::sleep(Duration::from_millis(200));
    };
    println!("finished in {:?}: {st:?}", start.elapsed());
    assert!(matches!(st.state, State::Seeding));
    let path = st.file_path(0).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), s.data, "{}", path.display());

    // Removing with its files deletes the download.
    engine.remove(id, true).unwrap();
    assert!(engine.status(id).is_none());
    assert!(!path.exists());
    engine.shutdown();
    let _ = std::fs::remove_dir_all(root);
    drop(s);
    let _ = std::fs::remove_dir_all(seed_dir);
}

#[test]
fn refuses_to_start_on_an_interface_that_is_not_there() {
    let root = temp_dir("noif");
    let mut cfg = Config::new(root.join("downloads"), root.join("state"));
    cfg.interface = Some("No Such Adapter 1234".into());
    cfg.dht = false;
    let e = Engine::start(&cfg).err().expect("must not start");
    println!("{e:#}");
    let _ = std::fs::remove_dir_all(root);
}

/// A plain HTTP/1.1 exchange on one connection: (status, head, body).
fn http(addr: &str, request: &str) -> (u16, String, Vec<u8>) {
    use std::io::{Read, Write};
    let mut s = std::net::TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    s.write_all(request.as_bytes()).unwrap();
    let mut all = Vec::new();
    s.read_to_end(&mut all).unwrap();
    let split = all.windows(4).position(|w| w == b"\r\n\r\n").expect("response head");
    let head = String::from_utf8_lossy(&all[..split]).into_owned();
    let code = head.split_whitespace().nth(1).unwrap().parse().unwrap();
    (code, head, all[split + 4..].to_vec())
}

fn get(url: &str, range: Option<&str>) -> (u16, String, Vec<u8>) {
    let rest = url.strip_prefix("http://").unwrap();
    let (addr, path) = rest.split_at(rest.find('/').unwrap());
    let range = range.map(|r| format!("Range: {r}\r\n")).unwrap_or_default();
    http(addr, &format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\n{range}Connection: close\r\n\r\n"))
}

#[test]
fn streams_a_file_while_it_downloads() {
    let seed_dir = temp_dir("seed2");
    let s = seeder(&seed_dir, "[Test] Clip - 01 (1080p).mkv", 9 * 1024 * 1024 + 777);
    let root = temp_dir("stream");
    let mut cfg = Config::new(root.join("downloads"), root.join("state"));
    cfg.interface = Some(loopback());
    cfg.dht = false;
    // Slow enough that the reads below happen before the download ends.
    cfg.download_limit_kib = Some(1024);
    let engine = Engine::start(&cfg).unwrap();

    let mut listing = engine.resolve(&s.torrent_file.to_string_lossy(), Duration::from_secs(10), &AtomicBool::new(false)).unwrap();
    listing.peers.push(s.session.listen_addr().unwrap());
    let id = engine.add(&listing, &[0], None).unwrap();
    let url = engine.stream_url(id, 0).unwrap();
    println!("{url}");
    assert!(url.ends_with("/%5BTest%5D%20Clip%20-%2001%20%281080p%29.mkv"), "{url}");
    let len = s.data.len();

    // The end first: rqbit fetches what a reader waits on ahead of the rest.
    let (code, head, body) = get(&url, Some(&format!("bytes={}-", len - 200_000)));
    let st = engine.status(id).unwrap();
    println!("tail read with {} of {} bytes downloaded", st.done, st.total);
    assert!(st.done < st.total, "the download had already finished; the test proves nothing");
    assert_eq!(code, 206, "{head}");
    assert!(head.contains(&format!("Content-Range: bytes {}-{}/{len}", len - 200_000, len - 1)), "{head}");
    assert!(head.contains("Content-Type: video/x-matroska"), "{head}");
    assert_eq!(body, s.data[len - 200_000..]);

    let (code, _, body) = get(&url, Some("bytes=3000000-3999999"));
    assert_eq!(code, 206);
    assert_eq!(body, s.data[3_000_000..4_000_000]);

    let (code, head, body) = get(&url, None);
    assert_eq!(code, 200, "{head}");
    assert!(head.contains(&format!("Content-Length: {len}")), "{head}");
    assert_eq!(body, s.data);

    // Two requests on one connection (FFmpeg keeps them open).
    let rest = url.strip_prefix("http://").unwrap();
    let (addr, path) = rest.split_at(rest.find('/').unwrap());
    let (code, _, body) = http(addr, &format!(
        "HEAD {path} HTTP/1.1\r\nHost: {addr}\r\n\r\nGET {path} HTTP/1.1\r\nHost: {addr}\r\nRange: bytes=0-9\r\nConnection: close\r\n\r\n"
    ));
    assert_eq!(code, 200);
    let second = String::from_utf8_lossy(&body);
    assert!(second.starts_with("HTTP/1.1 206"), "{second}");
    assert!(body.ends_with(&s.data[..10]));

    // Refusals.
    assert_eq!(get(&url, Some(&format!("bytes={len}-"))).0, 416);
    assert_eq!(http(addr, &format!("GET {path} HTTP/1.1\r\nHost: evil.example:80\r\n\r\n")).0, 403);
    let wrong = path.replacen('/', "/x", 1);
    assert_eq!(http(addr, &format!("GET {wrong} HTTP/1.1\r\nHost: {addr}\r\n\r\n")).0, 404);

    assert!(engine.prepare(id, 0, Duration::from_secs(30), &AtomicBool::new(false)).is_ok());
    engine.shutdown();
    drop(s);
    let _ = std::fs::remove_dir_all(root);
    let _ = std::fs::remove_dir_all(seed_dir);
}

#[test]
fn saves_to_a_chosen_folder_and_remove_keeps_finished_files() {
    let seed_dir = temp_dir("seed3");
    let s = seeder(&seed_dir, "Episode 07.mkv", 3 * 1024 * 1024 + 99);
    let (engine, root) = engine("custom");
    let chosen = root.join("Elsewhere").join("My Show");
    let mut listing = engine.resolve(&s.torrent_file.to_string_lossy(), Duration::from_secs(10), &AtomicBool::new(false)).unwrap();
    listing.peers.push(s.session.listen_addr().unwrap());
    let id = engine.add(&listing, &[0], Some(&chosen)).unwrap();
    let start = Instant::now();
    let st = loop {
        let st = engine.status(id).unwrap();
        if st.finished() {
            break st;
        }
        assert!(start.elapsed() < Duration::from_secs(60), "not finished: {st:?}");
        std::thread::sleep(Duration::from_millis(200));
    };
    let path = st.file_path(0).unwrap();
    assert_eq!(path, chosen.join("Episode 07.mkv"), "saved where chosen");
    assert_eq!(std::fs::read(&path).unwrap(), s.data);
    // Remove without deleting: off the list, the finished file stays.
    engine.remove(id, false).unwrap();
    assert!(engine.status(id).is_none());
    assert_eq!(std::fs::read(&path).unwrap(), s.data);
    engine.shutdown();
    drop(s);
    let _ = std::fs::remove_dir_all(root);
    let _ = std::fs::remove_dir_all(seed_dir);
}

const MIB: usize = 1 << 20;

/// Whether byte `at` of a `len`-byte file is in the fetched parts.
fn has(fetched: &[(f32, f32)], at: usize, len: usize) -> bool {
    let f = at as f64 / len as f64;
    fetched.iter().any(|(a, b)| *a as f64 <= f && f < *b as f64)
}

/// The disk space a file takes (less than its length when it is sparse),
/// once what Windows holds in memory for it is written.
fn on_disk(path: &Path) -> u64 {
    use std::os::windows::ffi::OsStrExt;
    std::fs::OpenOptions::new().write(true).open(path).unwrap().sync_all().unwrap();
    use windows_sys::Win32::Storage::FileSystem::GetCompressedFileSizeW;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut high = 0u32;
    let low = unsafe { GetCompressedFileSizeW(wide.as_ptr(), &mut high) };
    ((high as u64) << 32) | low as u64
}

fn wait_for(what: &str, secs: u64, mut ok: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ok() {
        assert!(start.elapsed() < Duration::from_secs(secs), "{what}: still not after {secs} s");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn stream_mode_fetches_only_the_window_and_stays_under_the_cap() {
    let seed_dir = temp_dir("seed4");
    let s = seeder(&seed_dir, "Movie (2024).mkv", 48 * MIB + 4321);
    let (engine, root) = engine("streammode");
    let len = s.data.len();
    let mut listing = engine.resolve(&s.torrent_file.to_string_lossy(), Duration::from_secs(10), &AtomicBool::new(false)).unwrap();
    listing.peers.push(s.session.listen_addr().unwrap());

    let id = match engine.stream(&listing, 0).unwrap() {
        Streamed::Cache(id) => id,
        other => panic!("{other:?}"),
    };
    let st = engine.status(id).unwrap();
    assert!(st.stream);
    let cache = root.join("state").join("stream").join(listing.info_hash.to_lowercase());
    assert_eq!(st.folder, cache);
    let file = cache.join("Movie (2024).mkv");
    engine.set_stream_window(id, 4 * MIB as u64).unwrap();

    // Nothing is fetched until something reads it.
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(engine.status(id).unwrap().done, 0);

    // Opening reads the start and the end.
    engine.prepare(id, 0, Duration::from_secs(30), &AtomicBool::new(false)).unwrap();
    std::thread::sleep(Duration::from_secs(2));
    let fetched = engine.fetched(id, 0).unwrap();
    let opened = engine.status(id).unwrap().done;
    println!("after opening, {opened} bytes: {fetched:?}");
    assert!(has(&fetched, 0, len) && has(&fetched, 7 * MIB, len) && has(&fetched, len - 1, len));
    // The middle stays out: the start and its window end near 12 MiB, the end
    // starts at 44.
    assert!(!has(&fetched, 24 * MIB, len) && !has(&fetched, 34 * MIB, len), "{fetched:?}");
    assert!(opened < 24 * MIB as u64, "{opened}");

    // The player jumps to 30 MiB: that part comes, the bytes are right.
    let url = engine.stream_url(id, 0).unwrap();
    let (code, _, body) = get(&url, Some(&format!("bytes={}-{}", 30 * MIB, 31 * MIB - 1)));
    assert_eq!(code, 206);
    assert!(body == s.data[30 * MIB..31 * MIB]);
    std::thread::sleep(Duration::from_secs(2));
    let had = engine.status(id).unwrap().done;
    let disk = on_disk(&file);
    let fetched = engine.fetched(id, 0).unwrap();
    println!("after the jump, {had} bytes, {disk} on disk: {fetched:?}");
    assert!(has(&fetched, 30 * MIB + MIB / 2, len) && !has(&fetched, 20 * MIB, len), "{fetched:?}");
    assert!(disk < had + 4 * MIB as u64, "the cache file isn't sparse: {disk} on disk for {had}");

    // A cache smaller than that: what is furthest behind the player (at
    // 31 MiB) goes; the start, the end and around the player stay.
    let trim = Trim { file: 0, playhead: 31 * MIB as u64, bytes_per_sec: 0, cap: 12 * MIB as u64, next: None, keep: vec![] };
    let freed = engine.trim_stream(id, &trim).unwrap();
    let after = engine.status(id).unwrap().done;
    let fetched = engine.fetched(id, 0).unwrap();
    let disk_after = on_disk(&file);
    println!("trimmed {freed}: {after} bytes, {disk_after} on disk: {fetched:?}");
    assert!(freed >= 2 * MIB as u64, "{freed}");
    assert_eq!(after, had - freed);
    assert!(has(&fetched, 0, len) && has(&fetched, len - 1, len) && has(&fetched, 30 * MIB + MIB / 2, len), "{fetched:?}");
    assert!(!has(&fetched, 9 * MIB, len), "{fetched:?}");
    assert!(disk_after + freed <= disk + MIB as u64, "the space wasn't given back: {disk} -> {disk_after}");

    // Going back there fetches it again, with the right bytes.
    let (code, _, body) = get(&url, Some(&format!("bytes={}-{}", 9 * MIB, 10 * MIB - 1)));
    assert_eq!(code, 206);
    assert!(body == s.data[9 * MIB..10 * MIB], "a part fetched again after it was dropped is wrong");

    // Removing it deletes the cache (with or without "delete files").
    engine.remove(id, false).unwrap();
    assert!(!cache.exists(), "{}", cache.display());
    engine.shutdown();
    drop(s);
    let _ = std::fs::remove_dir_all(root);
    let _ = std::fs::remove_dir_all(seed_dir);
}

/// One request on its own connection, read a bit at a time, as the player
/// (keep-alive) or the subtitle scan (close) reads it.
struct Reader {
    s: std::net::TcpStream,
    got: Vec<u8>,
}

impl Reader {
    fn open(url: &str, range: &str, keep_alive: bool) -> Reader {
        use std::io::{Read, Write};
        let rest = url.strip_prefix("http://").unwrap();
        let (addr, path) = rest.split_at(rest.find('/').unwrap());
        let mut s = std::net::TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        let conn = if keep_alive { "keep-alive" } else { "close" };
        s.write_all(format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nRange: {range}\r\nConnection: {conn}\r\n\r\n").as_bytes())
            .unwrap();
        let mut head = Vec::new();
        let mut b = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            s.read_exact(&mut b).unwrap();
            head.push(b[0]);
        }
        assert!(head.starts_with(b"HTTP/1.1 206"), "{}", String::from_utf8_lossy(&head));
        Reader { s, got: Vec::new() }
    }

    /// Reads until it has `upto` bytes of the body or `secs` have passed;
    /// how many it has.
    fn read(&mut self, upto: usize, secs: u64) -> usize {
        use std::io::Read;
        let end = Instant::now() + Duration::from_secs(secs);
        let mut buf = vec![0u8; 256 * 1024];
        while self.got.len() < upto {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            self.s.set_read_timeout(Some(left.min(Duration::from_millis(500)))).unwrap();
            let want = buf.len().min(upto - self.got.len());
            match self.s.read(&mut buf[..want]) {
                Ok(0) => break,
                Ok(n) => self.got.extend_from_slice(&buf[..n]),
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                Err(e) => panic!("{e}"),
            }
        }
        self.got.len()
    }
}

#[test]
fn stream_mode_holds_other_readers_behind_the_player() {
    let seed_dir = temp_dir("seed7");
    let s = seeder(&seed_dir, "Episode 01.mkv", 64 * MIB);
    let (engine, root) = engine("streamhold");
    let mut listing = engine.resolve(&s.torrent_file.to_string_lossy(), Duration::from_secs(10), &AtomicBool::new(false)).unwrap();
    listing.peers.push(s.session.listen_addr().unwrap());
    let id = match engine.stream(&listing, 0).unwrap() {
        Streamed::Cache(id) => id,
        other => panic!("{other:?}"),
    };
    engine.set_stream_window(id, 2 * MIB as u64).unwrap();
    let url = engine.stream_url(id, 0).unwrap();

    // The player (its requests keep the connection open) reads 1 MiB and
    // stops, as when paused.
    let mut player = Reader::open(&url, "bytes=0-", true);
    assert_eq!(player.read(MIB, 30), MIB);

    // The subtitle scan (its request closes it) reads its first 16 MiB, then
    // no further than 8 MiB past the player (and what the sockets buffer).
    let mut scan = Reader::open(&url, "bytes=0-", false);
    let held = scan.read(64 * MIB, 6);
    let fetched = engine.fetched(id, 0).unwrap();
    println!("the scan is held at {held} bytes; readers {:?}; fetched {fetched:?}", engine.readers(id).unwrap());
    assert!(held >= 16 * MIB, "a reader's first 16 MiB are held: {held}");
    assert!(held < 40 * MIB, "the scan ran ahead of the player: {held}");
    assert!(!has(&fetched, 48 * MIB, 64 * MIB), "fetched far ahead of the player: {fetched:?}");

    // The player reads on, and the scan follows it to the end.
    assert_eq!(player.read(64 * MIB, 60), 64 * MIB);
    assert_eq!(scan.read(64 * MIB, 60), 64 * MIB);
    assert!(player.got == s.data && scan.got == s.data, "wrong bytes");
    wait_for("both replies to end", 10, || engine.readers(id).unwrap().is_empty());

    // A held reader that hangs up lets go of its stream at once (its window
    // is no longer fetched or kept).
    let mut player = Reader::open(&url, "bytes=0-", true);
    assert_eq!(player.read(MIB, 30), MIB);
    let mut scan = Reader::open(&url, "bytes=0-", false);
    let held = scan.read(64 * MIB, 6);
    assert!(held < 40 * MIB, "{held}");
    assert_eq!(engine.readers(id).unwrap().len(), 2, "{:?}", engine.readers(id).unwrap());
    drop(scan);
    wait_for("the scan's stream to go", 5, || engine.readers(id).unwrap().len() == 1);

    drop(player);
    engine.remove(id, true).unwrap();
    engine.shutdown();
    drop(s);
    let _ = std::fs::remove_dir_all(root);
    let _ = std::fs::remove_dir_all(seed_dir);
}

#[test]
fn stream_caches_go_at_shutdown_and_after_a_crash() {
    let seed_dir = temp_dir("seed5");
    let s = seeder(&seed_dir, "Ep 01.mkv", 6 * MIB + 5);
    let root = temp_dir("sweep");
    let mut cfg = Config::new(root.join("downloads"), root.join("state"));
    cfg.interface = Some(loopback());
    cfg.dht = false;

    let engine = Engine::start(&cfg).unwrap();
    let mut listing = engine.resolve(&s.torrent_file.to_string_lossy(), Duration::from_secs(10), &AtomicBool::new(false)).unwrap();
    listing.peers.push(s.session.listen_addr().unwrap());
    let cache = cfg.state_dir.join("stream").join(listing.info_hash.to_lowercase());
    let Streamed::Cache(id) = engine.stream(&listing, 0).unwrap() else { panic!() };
    engine.prepare(id, 0, Duration::from_secs(30), &AtomicBool::new(false)).unwrap();
    assert!(cache.join("Ep 01.mkv").is_file());
    engine.shutdown();
    drop(engine);
    assert!(!cache.exists(), "shutdown left the cache");

    // VRV ends without shutting down: the next start deletes what was left.
    let engine = Engine::start(&cfg).unwrap();
    assert!(engine.torrents().is_empty(), "shutdown left the torrent: {:?}", engine.torrents());
    let Streamed::Cache(id) = engine.stream(&listing, 0).unwrap() else { panic!() };
    engine.prepare(id, 0, Duration::from_secs(30), &AtomicBool::new(false)).unwrap();
    drop(engine);
    assert!(cache.join("Ep 01.mkv").is_file());
    let engine = Engine::start(&cfg).unwrap();
    assert!(engine.torrents().is_empty(), "{:?}", engine.torrents());
    assert!(!cache.exists(), "the leftover cache is still there");

    // Download after stream: the cache makes way. Stream after download:
    // the download plays, as it is.
    let Streamed::Cache(sid) = engine.stream(&listing, 0).unwrap() else { panic!() };
    engine.prepare(sid, 0, Duration::from_secs(30), &AtomicBool::new(false)).unwrap();
    let did = engine.add(&listing, &[0], None).unwrap();
    assert!(!cache.exists());
    let st = engine.status(did).unwrap();
    assert!(!st.stream);
    assert_eq!(engine.torrents().len(), 1);
    assert_eq!(engine.stream(&listing, 0).unwrap(), Streamed::Download(did));
    wait_for("the download", 60, || engine.status(did).unwrap().finished());
    engine.shutdown();
    drop(engine);
    assert_eq!(std::fs::read(st.file_path(0).unwrap()).unwrap(), s.data, "shutdown touched a download");
    drop(s);
    let _ = std::fs::remove_dir_all(root);
    let _ = std::fs::remove_dir_all(seed_dir);
}

#[test]
fn stream_mode_moves_on_to_the_next_episode_of_a_batch() {
    let seed_dir = temp_dir("seed6");
    let s = batch_seeder(&seed_dir, "Show S01", &[("Show - 01.mkv", 20 * MIB + 3), ("Show - 02.mkv", 20 * MIB + 9)]);
    let (engine, root) = engine("batch");
    let mut listing = engine.resolve(&s.torrent_file.to_string_lossy(), Duration::from_secs(10), &AtomicBool::new(false)).unwrap();
    listing.peers.push(s.session.listen_addr().unwrap());
    assert_eq!(listing.files.len(), 2);
    let (len0, len1) = (listing.files[0].len as usize, listing.files[1].len as usize);

    let Streamed::Cache(id) = engine.stream(&listing, 0).unwrap() else { panic!() };
    engine.set_stream_window(id, 2 * MIB as u64).unwrap();
    engine.prepare(id, 0, Duration::from_secs(30), &AtomicBool::new(false)).unwrap();

    // Near the end of episode 1: the start and end of episode 2 come, not its middle.
    engine.prefetch(id, 1).unwrap();
    let mut tick = 0;
    wait_for("the next episode's start and end", 30, || {
        let f = engine.fetched(id, 1).unwrap();
        tick += 1;
        if tick % 20 == 0 {
            let st = engine.status(id).unwrap();
            println!("{} s: {} bytes, {} peers, ep 1 {:?}, ep 2 {f:?}", tick / 10, st.done, st.peers, engine.fetched(id, 0).unwrap());
        }
        has(&f, 0, len1) && has(&f, 7 * MIB, len1) && has(&f, len1 - 1, len1)
    });
    std::thread::sleep(Duration::from_secs(1));
    let next = engine.fetched(id, 1).unwrap();
    println!("episode 2 before it plays: {next:?}");
    assert!(!has(&next, 13 * MIB, len1), "{next:?}");
    let st = engine.status(id).unwrap();
    assert!(st.files.iter().find(|f| f.index == 1).is_some_and(|f| !f.wanted));

    // Episode 1's player is still reading (it closes as episode 2 opens).
    let url0 = engine.stream_url(id, 0).unwrap();
    let mut old = Reader::open(&url0, &format!("bytes={}-", 10 * MIB), true);
    assert_eq!(old.read(MIB / 2, 30), MIB / 2);
    // Where its stream is once the sockets' buffers are full, and its window.
    let reader_at = || engine.readers(id).unwrap().first().map(|r| r.1 as usize).expect("the reader's stream");
    let mut at = 0;
    wait_for("its window", 30, || {
        let before = reader_at();
        std::thread::sleep(Duration::from_millis(300));
        at = reader_at();
        at == before && has(&engine.fetched(id, 0).unwrap(), at + MIB, len0)
    });

    // Episode 2 plays: it is the one wanted, episode 1 goes but what its
    // reader still wants.
    engine.stream_switch(id, 1).unwrap();
    let st = engine.status(id).unwrap();
    assert!(st.files.iter().find(|f| f.index == 1).is_some_and(|f| f.wanted));
    assert!(st.files.iter().find(|f| f.index == 0).is_some_and(|f| !f.wanted));
    let first = engine.fetched(id, 0).unwrap();
    assert!(!has(&first, 0, len0) && has(&first, at + MIB, len0), "{first:?}");
    let next = engine.fetched(id, 1).unwrap();
    assert!(has(&next, 0, len1) && has(&next, len1 - 1, len1), "{next:?}");

    // Once that reader has gone, the next trim takes the rest, under the cap
    // too. A piece across the two files can stay; nothing else of episode 1.
    drop(old);
    wait_for("episode 1's reader to go", 10, || engine.readers(id).unwrap().is_empty());
    let trim = Trim { file: 1, playhead: 0, bytes_per_sec: 0, cap: 1 << 30, next: None, keep: vec![] };
    assert!(engine.trim_stream(id, &trim).unwrap() > 0);
    let first = engine.fetched(id, 0).unwrap();
    assert!(!has(&first, len0 / 2, len0) && !has(&first, at + MIB, len0), "{first:?}");
    let next = engine.fetched(id, 1).unwrap();
    assert!(has(&next, 0, len1) && has(&next, len1 - 1, len1), "{next:?}");

    // And it plays with the right bytes.
    let url = engine.stream_url(id, 1).unwrap();
    let (code, _, body) = get(&url, Some("bytes=0-99999"));
    assert_eq!(code, 206);
    assert!(body == s.data[len0..len0 + 100_000]);
    engine.shutdown();
    drop(s);
    let _ = std::fs::remove_dir_all(root);
    let _ = std::fs::remove_dir_all(seed_dir);
}

/// An EBML element, its size written in 8 bytes.
fn el(id: u32, data: &[u8]) -> Vec<u8> {
    let mut o = id.to_be_bytes()[(id.leading_zeros() / 8) as usize..].to_vec();
    o.push(0x01);
    o.extend(&(data.len() as u64).to_be_bytes()[1..]);
    o.extend(data);
    o
}

fn uint_el(id: u32, v: u64) -> Vec<u8> {
    el(id, &v.to_be_bytes())
}

/// A Matroska episode: video (track 1, 1 MiB a cluster) and English ASS
/// (track 2), a font, a cluster every 5 s holding the line "line N", Cues at
/// the end. Returns the file and where each cluster starts.
fn episode_mkv(clusters: usize) -> (Vec<u8>, Vec<usize>) {
    let ebml = el(0x1A45_DFA3, &el(0x4282, b"matroska"));
    let info = el(0x1549_A966, &[uint_el(0x2A_D7B1, 1_000_000), el(0x4489, &((clusters * 5000) as f64).to_be_bytes())].concat());
    let tracks = el(
        0x1654_AE6B,
        &[
            el(0xAE, &[uint_el(0xD7, 1), uint_el(0x83, 1), el(0x86, b"V_MPEG4/ISO/AVC")].concat()),
            el(0xAE, &[uint_el(0xD7, 2), uint_el(0x83, 0x11), el(0x86, b"S_TEXT/ASS"), el(0x22_B59C, b"eng")].concat()),
        ]
        .concat(),
    );
    let fonts = el(0x1941_A469, &el(0x61A7, &[el(0x466E, b"font.ttf"), el(0x4660, b"font/ttf"), el(0x465C, b"FONT"), uint_el(0x46AE, 1)].concat()));
    let seek_head = |cues: u64| el(0x114D_9B74, &el(0x4DBB, &[el(0x53AB, &0x1C53_BB6Bu32.to_be_bytes()), uint_el(0x53AC, cues)].concat()));
    let mut body = seek_head(0);
    body.extend(info);
    body.extend(tracks);
    body.extend(fonts);
    let video = test_bytes(MIB);
    let mut starts = Vec::new();
    for i in 0..clusters {
        starts.push(body.len());
        let mut c = uint_el(0xE7, (i * 5000) as u64);
        let mut v = vec![0x81, 0, 0, 0x80]; // track 1, at +0, a keyframe
        v.extend(&video);
        c.extend(el(0xA3, &v));
        let mut line = vec![0x82, 0x01, 0xF4, 0x00]; // track 2, at +500 ms
        line.extend(format!("{i},0,Default,,0,0,0,,line {i}.").as_bytes());
        c.extend(el(0xA0, &[el(0xA1, &line), uint_el(0x9B, 2000)].concat()));
        body.extend(el(0x1F43_B675, &c));
    }
    let cues_at = body.len();
    let points: Vec<u8> = starts
        .iter()
        .enumerate()
        .flat_map(|(i, &p)| el(0xBB, &[uint_el(0xB3, (i * 5000) as u64), el(0xB7, &[uint_el(0xF7, 1), uint_el(0xF1, p as u64)].concat())].concat()))
        .collect();
    body.extend(el(0x1C53_BB6B, &points));
    let sh = seek_head(cues_at as u64);
    body[..sh.len()].copy_from_slice(&sh);
    let mut file = ebml;
    let data = file.len() + 12;
    file.extend(el(0x1853_8067, &body));
    (file, starts.iter().map(|p| p + data).collect())
}

/// The subtitle view as Veyra's scan reads it: one request that closes,
/// a reply without a length that grows.
struct ViewReader {
    s: std::net::TcpStream,
    got: Vec<u8>,
}

impl ViewReader {
    fn open(url: &str) -> ViewReader {
        use std::io::{Read, Write};
        let rest = url.strip_prefix("http://").unwrap();
        let (addr, path) = rest.split_at(rest.find('/').unwrap());
        let mut s = std::net::TcpStream::connect(addr).unwrap();
        s.write_all(format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nRange: bytes=0-\r\nConnection: close\r\n\r\n").as_bytes()).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        let mut head = Vec::new();
        let mut b = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            s.read_exact(&mut b).unwrap();
            head.push(b[0]);
        }
        let head = String::from_utf8_lossy(&head).into_owned();
        assert!(head.starts_with("HTTP/1.1 200") && !head.contains("Content-Length"), "{head}");
        ViewReader { s, got: Vec::new() }
    }

    /// Reads what comes within `secs`, or until `done` holds.
    fn read_for(&mut self, secs: u64, mut done: impl FnMut(&[u8]) -> bool) {
        use std::io::Read;
        let end = Instant::now() + Duration::from_secs(secs);
        let mut buf = vec![0u8; 64 * 1024];
        while Instant::now() < end && !done(&self.got) {
            self.s.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
            match self.s.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => self.got.extend_from_slice(&buf[..n]),
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                Err(e) => panic!("{e}"),
            }
        }
    }

    fn has_line(&self, i: usize) -> bool {
        let want = format!("line {i}.");
        self.got.windows(want.len()).any(|w| w == want.as_bytes())
    }
}

#[test]
fn stream_mode_subtitles_come_from_what_is_fetched() {
    let seed_dir = temp_dir("seed8");
    let (mkv, clusters) = episode_mkv(40);
    let s = seeder_of(&seed_dir, "Episode 05.mkv", mkv);
    let (engine, root) = engine("streamsubs");
    let mut listing = engine.resolve(&s.torrent_file.to_string_lossy(), Duration::from_secs(10), &AtomicBool::new(false)).unwrap();
    listing.peers.push(s.session.listen_addr().unwrap());
    let Streamed::Cache(id) = engine.stream(&listing, 0).unwrap() else { panic!() };
    engine.set_stream_window(id, 2 * MIB as u64).unwrap();
    engine.prepare(id, 0, Duration::from_secs(30), &AtomicBool::new(false)).unwrap();
    let url = engine.subtitle_url(id, 0).unwrap().expect("a Matroska file with subtitles");
    assert!(url.contains("/subs/"), "{url}");
    wait_for("prepare's reads to end", 10, || engine.readers(id).unwrap().is_empty());
    std::thread::sleep(Duration::from_secs(1));
    let before = engine.status(id).unwrap().done;

    // The scan's view: the lines of the start and the end, nothing between.
    let mut view = ViewReader::open(&url);
    view.read_for(5, |got| got.len() > 8 * 1024 && got.windows(7).any(|w| w == b"line 3."));
    let start: Vec<usize> = (0..40).filter(|&i| view.has_line(i)).collect();
    println!("the view at the start: {} bytes, lines {start:?}", view.got.len());
    let ebml = el(0x1A45_DFA3, &el(0x4282, b"matroska")).len();
    assert!(view.got.starts_with(&s.data[..ebml]), "the EBML header as it is");
    let typed = b"application/x-truetype-font";
    assert!(view.got.windows(typed.len()).any(|w| w == typed), "the font, typed so FFmpeg knows it");
    assert!(start.contains(&0) && start.contains(&5) && start.contains(&38), "{start:?}");
    assert!(!(10..=30).any(|i| view.has_line(i)), "lines that aren't fetched: {start:?}");
    // Reading it fetched nothing and opened no stream.
    view.read_for(2, |_| false);
    assert_eq!(engine.status(id).unwrap().done, before, "the view fetched");
    assert!(engine.readers(id).unwrap().is_empty(), "{:?}", engine.readers(id).unwrap());

    // The player jumps to cluster 20: its lines come, the ones between don't.
    let mut player = Reader::open(&engine.stream_url(id, 0).unwrap(), &format!("bytes={}-", clusters[20]), true);
    assert_eq!(player.read(2 * MIB + 100, 30), 2 * MIB + 100);
    view.read_for(10, |got| got.windows(8).any(|w| w == b"line 21."));
    let after: Vec<usize> = (0..40).filter(|&i| view.has_line(i)).collect();
    println!("after the jump: lines {after:?}; counts {:?}", engine.subtitle_view_counts(id, 0));
    assert!(view.has_line(20) && view.has_line(21), "{after:?}");
    assert!(!(10..=18).any(|i| view.has_line(i)) && !view.has_line(30), "{after:?}");
    assert!(engine.subtitle_view_counts(id, 0).is_some_and(|(c, b)| c >= 10 && b >= 10));

    drop(view);
    drop(player);
    engine.remove(id, true).unwrap();
    engine.shutdown();
    drop(s);
    let _ = std::fs::remove_dir_all(root);
    let _ = std::fs::remove_dir_all(seed_dir);
}

/// The names in a folder, in order: a part's as "~C.mkv".
fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    for n in &mut v {
        if n.ends_with(".vrvpart") {
            *n = format!("~{}", n.rsplitn(3, '.').last().unwrap());
        }
    }
    v.sort();
    v
}

/// A torrent that's finished has its chosen files whole, at every moment: one
/// that didn't come whole is deleted with its torrent.
#[test]
fn what_is_finished_is_whole() {
    let seed_dir = temp_dir("seed-whole");
    let s = batch_seeder(&seed_dir, "Batch", &[("A.mkv", 700_001), ("B.mkv", 900_003)]);
    let (engine, root) = engine("whole");
    let mut listing = engine.resolve(&s.torrent_file.to_string_lossy(), Duration::from_secs(10), &AtomicBool::new(false)).unwrap();
    listing.peers.push(s.session.listen_addr().unwrap());
    for round in 0..16 {
        let folder = root.join(format!("Show {round}"));
        let id = engine.add(&listing, &[0, 1], Some(&folder)).unwrap();
        let begun = Instant::now();
        // Asked without a pause, to see the very moment it's finished.
        let st = loop {
            let st = engine.status(id).unwrap();
            if st.finished() {
                break st;
            }
            assert!(begun.elapsed() < Duration::from_secs(30), "round {round}: still not finished");
            std::thread::yield_now();
        };
        assert!(st.files.iter().all(|f| f.done == f.len), "round {round}: {:?}", st.files);
        engine.remove(id, false).unwrap();
        assert_eq!(names(&folder), ["A.mkv", "B.mkv"]);
    }
    engine.shutdown();
}

/// While its files are being checked a torrent doesn't say that finished ones
/// are unfinished: those would be deleted with it.
#[test]
fn what_nobody_knows_is_not_called_unfinished() {
    let seed_dir = temp_dir("seed-known");
    let s = batch_seeder(&seed_dir, "Batch", &[("A.mkv", 700_001), ("B.mkv", 900_003), ("C.mkv", 6 * MIB)]);
    let (engine, root) = engine("known");
    let mut listing = engine.resolve(&s.torrent_file.to_string_lossy(), Duration::from_secs(10), &AtomicBool::new(false)).unwrap();
    listing.peers.push(s.session.listen_addr().unwrap());
    let folder = root.join("Show");
    let id = engine.add(&listing, &[0, 1, 2], Some(&folder)).unwrap();
    wait_for("all of it", 60, || engine.status(id).unwrap().finished());
    // Every state on the way to the end of a check, asked without a pause.
    let look = |engine: &Engine, known: bool| {
        let id = engine.find(&listing.info_hash).unwrap();
        let (begun, mut checks) = (Instant::now(), 0);
        loop {
            let st = engine.status(id).unwrap();
            assert!(st.unfinished().is_empty(), "{:?}: {:?}", st.state, st.files);
            match st.state {
                State::Checking => {
                    assert!(!st.finished() && (st.known || !known), "{st:?}");
                    checks += 1;
                }
                State::Error(_) => break,
                _ if st.finished() => break,
                _ => {}
            }
            assert!(begun.elapsed() < Duration::from_secs(30), "{st:?}");
            std::thread::yield_now();
        }
        checks
    };
    // Added again over its own files: nothing is known at first.
    engine.remove(id, false).unwrap();
    engine.add(&listing, &[0, 1, 2], Some(&folder)).unwrap();
    println!("{} looks while it was checked", look(&engine, false));
    // Started again: its own list says what had come.
    let again = || {
        let mut cfg = Config::new(root.join("downloads"), root.join("state"));
        cfg.interface = Some(loopback());
        cfg.dht = false;
        Engine::start(&cfg).unwrap()
    };
    engine.shutdown();
    drop(engine);
    let engine = again();
    println!("{} looks after a new start", look(&engine, true));
    engine.shutdown();
}

/// Writing fails: the torrent says so, and which of its files are whole.
#[test]
fn a_failed_torrent_knows_its_whole_files() {
    let seed_dir = temp_dir("seed-failed");
    let s = batch_seeder(&seed_dir, "Batch", &[("A.mkv", 700_001), ("B.mkv", 900_003), ("C.mkv", 6 * MIB)]);
    let (engine, root) = engine("failed");
    let mut listing = engine.resolve(&s.torrent_file.to_string_lossy(), Duration::from_secs(10), &AtomicBool::new(false)).unwrap();
    listing.peers.push(s.session.listen_addr().unwrap());
    let folder = root.join("Show");
    let id = engine.add(&listing, &[0, 1], Some(&folder)).unwrap();
    wait_for("the first two", 60, || engine.status(id).unwrap().finished());
    // One more, and another program takes hold of it: nothing goes in any more.
    engine.add(&listing, &[2], None).unwrap();
    let held = std::fs::OpenOptions::new().read(true).write(true).open(folder.join("C.mkv")).unwrap();
    held.lock().unwrap();
    wait_for("its end", 60, || matches!(engine.status(id).unwrap().state, State::Error(_)));
    let st = engine.status(id).unwrap();
    assert!(st.known && !st.finished(), "{st:?}");
    assert_eq!(st.unfinished(), [2], "{st:?}");
    engine.remove(id, false).unwrap();
    assert!(names(&folder).starts_with(&["A.mkv".into(), "B.mkv".into()]));
    engine.shutdown();
}

/// Files that weren't chosen aren't made: what of them comes along with the
/// others is kept under a name no program takes for a video.
#[test]
fn only_the_chosen_files_are_made() {
    let seed_dir = temp_dir("seed-chosen");
    let files = [("A.mkv", 700_001), ("B.mkv", 900_003), ("C.mkv", 600_000), ("D.mkv", 2_000_000)];
    let s = batch_seeder(&seed_dir, "Batch", &files);
    let part = |i: usize| {
        let at: usize = files[..i].iter().map(|f| f.1).sum();
        &s.data[at..at + files[i].1]
    };
    let (engine, root) = engine("chosen");
    // The show's folder, with an episode of its own in it.
    let show = root.join("Show");
    std::fs::create_dir_all(&show).unwrap();
    std::fs::write(show.join("Z.mkv"), b"mine").unwrap();
    let mut listing = engine.resolve(&s.torrent_file.to_string_lossy(), Duration::from_secs(10), &AtomicBool::new(false)).unwrap();
    listing.peers.push(s.session.listen_addr().unwrap());
    let id = engine.add(&listing, &[1], Some(&show)).unwrap();
    assert!(show.join("B.mkv").is_file(), "there as soon as it's added");
    wait_for("the chosen file", 60, || engine.status(id).unwrap().finished());
    assert_eq!(names(&show), ["B.mkv", "Z.mkv", "~A.mkv", "~C.mkv"], "D wasn't touched, A and C only by pieces of B");
    assert!(std::fs::read(show.join("B.mkv")).unwrap() == part(1));

    // One more is chosen: it gets its own name, and the rest of it comes.
    engine.add(&listing, &[0], None).unwrap();
    assert_eq!(names(&show), ["A.mkv", "B.mkv", "Z.mkv", "~C.mkv"]);
    wait_for("the other file", 60, || engine.status(id).unwrap().finished());
    assert!(std::fs::read(show.join("A.mkv")).unwrap() == part(0) && std::fs::read(show.join("B.mkv")).unwrap() == part(1));

    // Started again, it goes on with what it has: nobody else is there now.
    engine.shutdown();
    drop(engine);
    let mut cfg = Config::new(root.join("downloads"), root.join("state"));
    cfg.interface = Some(loopback());
    cfg.dht = false;
    let engine = Engine::start(&cfg).unwrap();
    let id = engine.find(&listing.info_hash).unwrap();
    wait_for("the check", 30, || engine.status(id).unwrap().finished());
    assert_eq!(names(&show), ["A.mkv", "B.mkv", "Z.mkv", "~C.mkv"]);

    // Off the list, the finished files stay, and nothing else of it.
    engine.remove(id, false).unwrap();
    assert_eq!(names(&show), ["A.mkv", "B.mkv", "Z.mkv"]);
    // Once more with its files: only its own go.
    let id = engine.add(&listing, &[1, 2], Some(&show)).unwrap();
    wait_for("the third file", 60, || engine.status(id).unwrap().finished());
    assert!(std::fs::read(show.join("C.mkv")).unwrap() == part(2));
    engine.remove(id, true).unwrap();
    assert_eq!(names(&show), ["Z.mkv"]);
    engine.shutdown();
    drop(s);
    let _ = std::fs::remove_dir_all(root);
    let _ = std::fs::remove_dir_all(seed_dir);
}

/// A file that had come whole and was deleted since isn't fetched again.
#[test]
fn what_was_deleted_stays_deleted() {
    let seed_dir = temp_dir("seed-deleted");
    let s = batch_seeder(&seed_dir, "Batch", &[("A.mkv", 700_001), ("B.mkv", 900_003), ("C.mkv", 600_000), ("info.txt", 90)]);
    let (engine, root) = engine("deleted");
    let show = root.join("Library").join("Show");
    let mut listing = engine.resolve(&s.torrent_file.to_string_lossy(), Duration::from_secs(10), &AtomicBool::new(false)).unwrap();
    listing.peers.push(s.session.listen_addr().unwrap());
    let id = engine.add(&listing, &[0, 1, 2, 3], Some(&show)).unwrap();
    wait_for("all of it", 60, || engine.status(id).unwrap().finished());
    engine.shutdown();
    drop(engine);
    let again = || {
        let mut cfg = Config::new(root.join("downloads"), root.join("state"));
        cfg.interface = Some(loopback());
        cfg.dht = false;
        Engine::start(&cfg).unwrap()
    };
    let video = |n: &str| std::fs::read_dir(&show).is_ok_and(|d| d.flatten().any(|e| e.file_name() == n));

    // One episode: the others go on as they were.
    std::fs::remove_file(show.join("B.mkv")).unwrap();
    let engine = again();
    let id = engine.find(&listing.info_hash).unwrap();
    wait_for("the check", 30, || !matches!(engine.status(id).unwrap().state, State::Checking));
    let wanted: Vec<bool> = engine.status(id).unwrap().files.iter().map(|f| f.wanted).collect();
    assert_eq!(wanted, [true, false, true, true]);
    assert!(video("A.mkv") && !video("B.mkv") && video("C.mkv"));
    engine.shutdown();
    drop(engine);

    // The others too: a text alone keeps nothing going.
    std::fs::remove_file(show.join("A.mkv")).unwrap();
    std::fs::remove_file(show.join("C.mkv")).unwrap();
    let engine = again();
    assert!(engine.find(&listing.info_hash).is_none() && !video("A.mkv") && video("info.txt"));
    engine.shutdown();
    drop(engine);
    drop(s);
    let _ = std::fs::remove_dir_all(root);
    let _ = std::fs::remove_dir_all(seed_dir);
}
