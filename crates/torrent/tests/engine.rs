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

    // Two requests on one connection, as the player asks.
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
    assert!(has(&fetched, 0, len) && has(&fetched, len - 1, len));
    // The middle stays out: the start and its window end near 5 MiB, the end
    // starts at 47.
    assert!(!has(&fetched, 12 * MIB, len) && !has(&fetched, 40 * MIB, len), "{fetched:?}");
    assert!(opened < 12 * MIB as u64, "{opened}");

    // The player reads its start and its index.
    let url = engine.stream_url(id, 0).unwrap();
    for (from, to) in [(0, 8 * MIB), (len - 4 * MIB, len)] {
        let (code, _, body) = get(&url, Some(&format!("bytes={from}-{}", to - 1)));
        assert!(code == 206 && body == s.data[from..to], "{from}");
    }

    // The player jumps to 30 MiB: that part comes, the bytes are right.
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

/// One request on its own connection, read a bit at a time.
struct Reader {
    s: std::net::TcpStream,
    got: Vec<u8>,
}

impl Reader {
    fn open(url: &str, range: &str) -> Reader {
        use std::io::{Read, Write};
        let rest = url.strip_prefix("http://").unwrap();
        let (addr, path) = rest.split_at(rest.find('/').unwrap());
        let mut s = std::net::TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        s.write_all(format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nRange: {range}\r\n\r\n").as_bytes()).unwrap();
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

/// As VRV's engine reads: small parts, one after the other on one connection,
/// and none while it has enough.
struct Parts {
    s: std::net::TcpStream,
    addr: String,
    path: String,
    /// More for each request's head.
    more: &'static str,
}

impl Parts {
    fn open(url: &str) -> Parts {
        let rest = url.strip_prefix("http://").unwrap();
        let (addr, path) = rest.split_at(rest.find('/').unwrap());
        let s = std::net::TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        Parts { s, addr: addr.into(), path: path.into(), more: "" }
    }

    fn part(&mut self, from: usize, len: usize) -> Vec<u8> {
        use std::io::{Read, Write};
        self.s.write_all(format!("GET {} HTTP/1.1\r\nHost: {}\r\nRange: bytes={from}-{}\r\n{}\r\n", self.path, self.addr, from + len - 1, self.more).as_bytes()).unwrap();
        let (mut head, mut b) = (Vec::new(), [0u8; 1]);
        while !head.ends_with(b"\r\n\r\n") {
            self.s.read_exact(&mut b).unwrap();
            head.push(b[0]);
        }
        let head = String::from_utf8_lossy(&head).into_owned();
        assert!(head.starts_with("HTTP/1.1 206") && head.contains(&format!("Content-Length: {len}\r\n")), "{head}");
        let mut body = vec![0; len];
        self.s.read_exact(&mut body).unwrap();
        body
    }
}

#[test]
fn stream_mode_goes_on_fetching_between_small_requests() {
    let seed_dir = temp_dir("seed7");
    let s = seeder(&seed_dir, "Episode 01.mkv", 64 * MIB);
    let (engine, root) = engine("streamparts");
    let mut listing = engine.resolve(&s.torrent_file.to_string_lossy(), Duration::from_secs(10), &AtomicBool::new(false)).unwrap();
    listing.peers.push(s.session.listen_addr().unwrap());
    let Streamed::Cache(id) = engine.stream(&listing, 0).unwrap() else { panic!() };
    engine.set_stream_window(id, 12 * MIB as u64).unwrap();
    let url = engine.stream_url(id, 0).unwrap();

    // One small part, and then nothing more is asked for: what follows comes
    // all the same, as far as the window goes, and no further.
    let half = MIB / 2;
    let mut player = Parts::open(&url);
    assert!(player.part(0, half) == s.data[..half]);
    wait_for("the window after the first part", 30, || has(&engine.fetched(id, 0).unwrap(), 11 * MIB, 64 * MIB));
    std::thread::sleep(Duration::from_secs(1));
    let fetched = engine.fetched(id, 0).unwrap();
    println!("with one part read: {fetched:?}, readers {:?}", engine.readers(id).unwrap());
    assert!(!has(&fetched, 20 * MIB, 64 * MIB), "{fetched:?}");
    assert_eq!(engine.readers(id).unwrap(), [(0, half as u64)]);

    // The next parts go on from there, on the same stream.
    for i in 1..8 {
        assert!(player.part(i * half, half) == s.data[i * half..(i + 1) * half], "part {i}");
    }
    assert_eq!(engine.readers(id).unwrap(), [(0, 8 * half as u64)]);

    // A jump takes it along: that part comes, and what follows it.
    assert!(player.part(40 * MIB, half) == s.data[40 * MIB..40 * MIB + half]);
    wait_for("the window after the jump", 30, || has(&engine.fetched(id, 0).unwrap(), 50 * MIB, 64 * MIB));
    let fetched = engine.fetched(id, 0).unwrap();
    assert!(!has(&fetched, 30 * MIB, 64 * MIB), "{fetched:?}");
    assert_eq!(engine.readers(id).unwrap().len(), 1);

    // Closed: nothing is fetched for it any more.
    drop(player);
    wait_for("the reader to go", 5, || engine.readers(id).unwrap().is_empty());

    // What can wait has a connection of its own; only a little is fetched
    // ahead of it.
    let mut fonts = Parts { more: "Priority: u=7\r\n", ..Parts::open(&url) };
    assert!(fonts.part(24 * MIB, half) == s.data[24 * MIB..24 * MIB + half]);
    wait_for("a little more", 30, || has(&engine.fetched(id, 0).unwrap(), 28 * MIB, 64 * MIB));
    std::thread::sleep(Duration::from_secs(1));
    let fetched = engine.fetched(id, 0).unwrap();
    assert!(!has(&fetched, 32 * MIB, 64 * MIB), "{fetched:?}");
    drop(fonts);
    engine.remove(id, true).unwrap();
    engine.shutdown();
    drop(s);
    let _ = std::fs::remove_dir_all(root);
    let _ = std::fs::remove_dir_all(seed_dir);
}

#[test]
fn what_can_wait_comes_after_the_films_next_seconds() {
    let seed_dir = temp_dir("seed8");
    let s = seeder(&seed_dir, "Episode 02.mkv", 64 * MIB);
    let (engine, root) = engine("streamorder");
    let mut listing = engine.resolve(&s.torrent_file.to_string_lossy(), Duration::from_secs(10), &AtomicBool::new(false)).unwrap();
    listing.peers.push(s.session.listen_addr().unwrap());
    // Slow enough to see what comes first.
    engine.set_limits(None, Some(5 * 1024));
    let Streamed::Cache(id) = engine.stream(&listing, 0).unwrap() else { panic!() };
    engine.set_stream_window(id, 24 * MIB as u64).unwrap();
    let url = engine.stream_url(id, 0).unwrap();
    let len = s.data.len();
    let part = MIB / 4;

    // The film plays at 36 MiB; its fonts, at the start, are asked for at the
    // same time.
    let mut film = Parts::open(&url);
    assert!(film.part(36 * MIB, part) == s.data[36 * MIB..36 * MIB + part]);
    let mut fonts = Parts { more: "Priority: u=7\r\n", ..Parts::open(&url) };
    assert!(fonts.part(0, part) == s.data[..part]);
    let fetched = engine.fetched(id, 0).unwrap();
    println!("when the fonts came: {fetched:?}");
    assert!(has(&fetched, 42 * MIB, len), "the film's next seconds come first: {fetched:?}");
    assert!(!has(&fetched, 56 * MIB, len), "the rest of its window comes later: {fetched:?}");

    // The same without saying that it can wait: at once, beside the film's.
    let mut other = Parts::open(&url);
    assert!(other.part(20 * MIB, part) == s.data[20 * MIB..20 * MIB + part]);
    assert!(!has(&engine.fetched(id, 0).unwrap(), 59 * MIB, len));
    engine.remove(id, true).unwrap();
    engine.shutdown();
    drop(s);
    let _ = std::fs::remove_dir_all(root);
    let _ = std::fs::remove_dir_all(seed_dir);
}

#[test]
fn a_part_nobody_waits_for_any_more_isnt_fetched() {
    let seed_dir = temp_dir("seed9");
    let s = seeder(&seed_dir, "Episode 03.mkv", 32 * MIB);
    let (engine, root) = engine("streamleft");
    let mut listing = engine.resolve(&s.torrent_file.to_string_lossy(), Duration::from_secs(10), &AtomicBool::new(false)).unwrap();
    listing.peers.push(s.session.listen_addr().unwrap());
    let Streamed::Cache(id) = engine.stream(&listing, 0).unwrap() else { panic!() };
    engine.set_stream_window(id, 8 * MIB as u64).unwrap();
    let url = engine.stream_url(id, 0).unwrap();

    // The player has read a part, and asks for another one that doesn't come:
    // hardly anything comes in any more.
    let part = MIB / 4;
    let mut film = Parts::open(&url);
    assert!(film.part(0, part) == s.data[..part]);
    engine.set_limits(None, Some(1));
    let ask = |p: &mut Parts, from: usize| {
        use std::io::Write;
        p.s.write_all(format!("GET {} HTTP/1.1\r\nHost: {}\r\nRange: bytes={from}-{}\r\n\r\n", p.path, p.addr, from + part - 1).as_bytes()).unwrap();
    };
    ask(&mut film, 20 * MIB);
    let at = |engine: &Engine| engine.readers(id).unwrap().iter().map(|r| r.1).collect::<Vec<_>>();
    wait_for("the part being asked for", 5, || at(&engine) == [20 * MIB as u64]);

    // It jumps: that connection is closed, a new one asks for another place.
    // Nothing is fetched for the old one from then on.
    drop(film);
    let mut film = Parts::open(&url);
    ask(&mut film, 28 * MIB);
    wait_for("the old place to be left", 5, || at(&engine) == [28 * MIB as u64]);
    drop(film);
    wait_for("nobody reading", 5, || at(&engine).is_empty());
    engine.set_limits(None, None);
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
    let mut old = Reader::open(&url0, &format!("bytes={}-", 10 * MIB));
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
    // What it has is known without the engine, too.
    let held = || {
        let mut all: Vec<String> = torrent::held(&root.join("state").join("session")).iter().map(|f| f.strip_prefix(&show).unwrap().to_string_lossy().into_owned()).collect();
        all.sort();
        all
    };
    assert_eq!(held(), ["A.mkv", "B.mkv", "C.mkv", "info.txt"]);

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
    assert_eq!(held(), ["A.mkv", "C.mkv", "info.txt"]);

    // The others too: a text alone keeps nothing going.
    std::fs::remove_file(show.join("A.mkv")).unwrap();
    std::fs::remove_file(show.join("C.mkv")).unwrap();
    let engine = again();
    assert!(engine.find(&listing.info_hash).is_none() && !video("A.mkv") && video("info.txt"));
    engine.shutdown();
    drop(engine);
    assert!(held().is_empty() && torrent::held(&root).is_empty());
    drop(s);
    let _ = std::fs::remove_dir_all(root);
    let _ = std::fs::remove_dir_all(seed_dir);
}
