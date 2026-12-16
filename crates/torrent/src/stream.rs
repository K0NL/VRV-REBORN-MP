//! Watch while downloading: a small HTTP server on 127.0.0.1 that serves a
//! torrent's files to Veyra's network player. Reads go through rqbit's file
//! streams, which wait for missing pieces and move them to the front of the
//! download queue (32 MB ahead of each reader).
//!
//! Only this PC can connect (127.0.0.1), every path starts with a random
//! token, and a Host header that isn't this server is refused, so a web page
//! can't reach it through DNS tricks either.
//!
//! Stream mode (a stream cache, `Engine::stream`) fetches only what is read,
//! so a reader that isn't the player may not run ahead of it: Veyra's
//! subtitle scan reads the whole file in order, as fast as it can, and would
//! fetch all of it. The player is the reader whose requests keep the
//! connection open (Veyra's demuxer sets FFmpeg's `multiple_requests`); a
//! request that closes it (the subtitle scan, a seek-bar preview, chapters)
//! reads `FREE` bytes freely, then no further than `MARGIN` past where the
//! player reads that file, with its pieces fetched after the player's. With no
//! player reading the file nothing is held, so a reader is never stuck.
//!
//! A Matroska file's embedded subtitles don't wait for that: the scan reads
//! `/<token>/subs/<id>/<file>/<name>` instead, a live view of the subtitle
//! blocks the cache already holds (mkv.rs), which fetches nothing.

use std::collections::HashMap;
use std::io::SeekFrom;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use anyhow::{Context, Result};
use librqbit::Session;
use librqbit::api::TorrentIdOrHash;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;

/// What a request that isn't the player's reads of a stream cache's file
/// before it is held behind the player: a file's header or index, a
/// seek-bar preview's picture.
const FREE: u64 = 16 << 20;
/// How far past the player such a request may read.
const MARGIN: u64 = 8 << 20;

pub(crate) struct Server {
    pub addr: SocketAddr,
    pub token: String,
    shared: Arc<Shared>,
}

impl Server {
    pub(crate) fn start(rt: &tokio::runtime::Runtime, session: Weak<Session>) -> Result<Server> {
        let listener = rt
            .block_on(TcpListener::bind(("127.0.0.1", 0)))
            .context("start the local stream server")?;
        let addr = listener.local_addr()?;
        let token: String = rand::random::<[u8; 16]>().iter().map(|b| format!("{b:02x}")).collect();
        let shared = Arc::new(Shared {
            session,
            token: token.clone(),
            port: addr.port(),
            players: Mutex::new(HashMap::new()),
            moved: Notify::new(),
            views: Mutex::new(HashMap::new()),
        });
        let accepting = shared.clone();
        rt.spawn(async move {
            loop {
                let Ok((sock, _)) = listener.accept().await else { continue };
                let shared = accepting.clone();
                tokio::spawn(async move {
                    let _ = sock.set_nodelay(true);
                    let _ = serve(sock, shared).await;
                });
            }
        });
        Ok(Server { addr, token, shared })
    }

    pub(crate) fn url(&self, id: usize, file: usize, name: &str) -> String {
        format!("http://{}/{}/{id}/{file}/{}", self.addr, self.token, encode(name))
    }

    /// The live view of a Matroska file's subtitle blocks (mkv.rs).
    pub(crate) fn subs_url(&self, id: usize, file: usize, name: &str) -> String {
        format!("http://{}/{}/subs/{id}/{file}/{}", self.addr, self.token, encode(name))
    }

    /// A subtitle view being read: (clusters read, subtitle blocks found).
    pub(crate) fn view_counts(&self, id: usize, file: usize) -> Option<(u64, u64)> {
        self.shared.views.lock().unwrap_or_else(|e| e.into_inner()).get(&(id, file)).copied()
    }
}

struct Shared {
    session: Weak<Session>,
    token: String,
    port: u16,
    /// Stream caches: where the player reads each file, (torrent, file) ->
    /// byte offset, from its latest request.
    players: Mutex<HashMap<(usize, usize), u64>>,
    /// The player read on (wakes the requests held behind it).
    moved: Notify,
    /// Subtitle views being read: (torrent, file) -> (clusters read, subtitle blocks).
    views: Mutex<HashMap<(usize, usize), (u64, u64)>>,
}

impl Shared {
    fn player_at(&self, id: usize, file: usize) -> Option<u64> {
        self.players.lock().unwrap_or_else(|e| e.into_inner()).get(&(id, file)).copied()
    }

    fn player_moved(&self, id: usize, file: usize, at: u64) {
        self.players.lock().unwrap_or_else(|e| e.into_inner()).insert((id, file), at);
        self.moved.notify_waiters();
    }

    /// Waits until a request that isn't the player's may read at `at`.
    async fn wait_for_player(&self, id: usize, file: usize, at: u64) -> std::io::Result<()> {
        loop {
            // Made before the check, so a move between the two still wakes it.
            let moved = self.moved.notified();
            if may_read(at, self.player_at(id, file)) {
                return Ok(());
            }
            // Stream mode ended (the torrent went away): nothing to wait for.
            if self.session.upgrade().and_then(|s| s.get(TorrentIdOrHash::Id(id))).is_none() {
                return Err(std::io::Error::other("the torrent went away"));
            }
            let _ = tokio::time::timeout(Duration::from_secs(1), moved).await;
        }
    }
}

/// Whether a request that isn't the player's, past its `FREE` bytes, may read
/// at `at` with the player reading at `player` (None: no player, nothing held).
fn may_read(at: u64, player: Option<u64>) -> bool {
    player.is_none_or(|p| at < p.saturating_add(MARGIN))
}

struct Request {
    method: String,
    path: String,
    host: Option<String>,
    range: Option<String>,
    close: bool,
}

/// One connection: requests one after another (FFmpeg keeps connections open).
async fn serve(sock: TcpStream, shared: Arc<Shared>) -> std::io::Result<()> {
    let (rd, mut wr) = sock.into_split();
    let mut rd = BufReader::new(rd);
    loop {
        let Some(req) = read_request(&mut rd).await? else { return Ok(()) };
        if req.close {
            // Nothing more comes on this connection, so reading it tells when
            // the client hangs up: a reply held behind the player, or waiting
            // for a piece, ends with it (and its stream stops being fetched).
            tokio::select! {
                _ = respond(&req, &shared, &mut wr) => {}
                _ = hung_up(&mut rd) => {}
            }
            return Ok(());
        }
        if respond(&req, &shared, &mut wr).await.is_err() {
            return Ok(());
        }
    }
}

/// Returns once the client has closed the connection.
async fn hung_up<R: AsyncRead + Unpin>(rd: &mut R) {
    let mut buf = [0u8; 64];
    while let Ok(n) = rd.read(&mut buf).await {
        if n == 0 {
            return;
        }
    }
}

/// Reads one request head; None when the client closed the connection.
async fn read_request<R: tokio::io::AsyncBufRead + Unpin>(rd: &mut R) -> std::io::Result<Option<Request>> {
    let mut head = Vec::new();
    let mut line = String::new();
    loop {
        line.clear();
        let n = rd.read_line(&mut line).await?;
        if n == 0 {
            return Ok(None);
        }
        if line == "\r\n" || line == "\n" {
            if head.is_empty() {
                continue; // stray blank line between requests
            }
            break;
        }
        head.push(line.trim_end().to_owned());
        if head.len() > 100 {
            return Err(std::io::Error::other("request head too long"));
        }
    }
    let mut first = head[0].split_whitespace();
    let method = first.next().unwrap_or("").to_owned();
    let path = first.next().unwrap_or("").to_owned();
    let version = first.next().unwrap_or("HTTP/1.0").to_owned();
    let mut req = Request { method, path, host: None, range: None, close: version == "HTTP/1.0" };
    for h in &head[1..] {
        let Some((k, v)) = h.split_once(':') else { continue };
        let v = v.trim();
        match k.trim().to_ascii_lowercase().as_str() {
            "host" => req.host = Some(v.to_ascii_lowercase()),
            "range" => req.range = Some(v.to_owned()),
            "connection" => {
                let v = v.to_ascii_lowercase();
                if v.contains("close") {
                    req.close = true;
                } else if v.contains("keep-alive") {
                    req.close = false;
                }
            }
            _ => {}
        }
    }
    Ok(Some(req))
}

async fn status(wr: &mut tokio::net::tcp::OwnedWriteHalf, code: &str, extra: &str) -> std::io::Result<()> {
    let msg = format!("HTTP/1.1 {code}\r\nContent-Length: 0\r\n{extra}Connection: close\r\n\r\n");
    wr.write_all(msg.as_bytes()).await?;
    Err(std::io::Error::other(code.to_owned())) // ends the connection
}

async fn respond(req: &Request, shared: &Shared, wr: &mut tokio::net::tcp::OwnedWriteHalf) -> std::io::Result<()> {
    let port = shared.port;
    let host_ok = req.host.as_deref().is_some_and(|h| {
        [format!("127.0.0.1:{port}"), format!("localhost:{port}"), format!("[::1]:{port}")].iter().any(|ok| ok == h)
    });
    if !host_ok {
        return status(wr, "403 Forbidden", "").await;
    }
    if req.method != "GET" && req.method != "HEAD" {
        return status(wr, "405 Method Not Allowed", "Allow: GET, HEAD\r\n").await;
    }
    let (id, file) = match route(&req.path, &shared.token) {
        Some(Route::File(id, file)) => (id, file),
        Some(Route::Subs(id, file)) => return subtitle_view(req, shared, wr, id, file).await,
        None => return status(wr, "404 Not Found", "").await,
    };
    let Some(session) = shared.session.upgrade() else {
        return status(wr, "503 Service Unavailable", "").await;
    };
    let Some(handle) = session.get(TorrentIdOrHash::Id(id)) else {
        return status(wr, "404 Not Found", "").await;
    };
    let Ok(Some((len, name))) = handle.with_metadata(|m| {
        m.file_infos.get(file).map(|f| (f.len, f.relative_filename.to_string_lossy().into_owned()))
    }) else {
        return status(wr, "404 Not Found", "").await;
    };

    let (start, end) = match parse_range(req.range.as_deref(), len) {
        Ok(r) => r,
        Err(()) => return status(wr, "416 Range Not Satisfiable", &format!("Content-Range: bytes */{len}\r\n")).await,
    };
    let partial = req.range.is_some();
    let mut head = format!(
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\n",
        if partial { "206 Partial Content" } else { "200 OK" },
        mime(&name),
        end - start
    );
    if partial {
        head += &format!("Content-Range: bytes {start}-{}/{len}\r\n", end.saturating_sub(1));
    }
    head += if req.close { "Connection: close\r\n\r\n" } else { "Connection: keep-alive\r\n\r\n" };

    if req.method == "HEAD" || end == start {
        wr.write_all(head.as_bytes()).await?;
        return Ok(());
    }
    // Open the stream before the head goes out, so a torrent that can't stream
    // (removed, broken) gets an error status, not a cut-off body.
    let mut stream = match handle.clone().stream(file).await {
        Ok(s) => s,
        Err(_) => return status(wr, "503 Service Unavailable", "").await,
    };
    if start > 0 {
        stream.seek(SeekFrom::Start(start)).await?;
    }
    // Stream mode: the player's reads mark where it is; others are held behind.
    let cache = handle.is_stream_cache();
    let player = cache && !req.close;
    let held = cache && req.close;
    if player {
        shared.player_moved(id, file, start);
    }
    wr.write_all(head.as_bytes()).await?;
    let mut at = start;
    let mut buf = vec![0u8; 256 * 1024];
    let mut low = false;
    while at < end {
        let mut want = buf.len().min((end - at) as usize);
        if held && at - start >= FREE {
            if !low {
                stream.set_low_priority(true);
                low = true;
            }
            shared.wait_for_player(id, file, at).await?;
            // No further than the margin in one read (the player may have
            // gone back since: then one byte, and the next read waits).
            if let Some(p) = shared.player_at(id, file) {
                want = want.min(p.saturating_add(MARGIN).saturating_sub(at).max(1) as usize);
            }
        }
        let n = stream.read(&mut buf[..want]).await?;
        if n == 0 {
            return Err(std::io::Error::other("stream ended early"));
        }
        wr.write_all(&buf[..n]).await?;
        at += n as u64;
        if player {
            shared.player_moved(id, file, at);
        }
    }
    Ok(())
}

/// Stream mode: a live Matroska view of a file's subtitle tracks for Veyra's
/// subtitle scan (mkv.rs). It holds only what the cache has, so nothing is
/// fetched for it; it grows as the player's reads fetch more, and ends once
/// every cluster has been seen, or with the stream. A live view can't seek:
/// no length, no ranges.
async fn subtitle_view(req: &Request, shared: &Shared, wr: &mut tokio::net::tcp::OwnedWriteHalf, id: usize, file: usize) -> std::io::Result<()> {
    let torrent = |shared: &Shared| shared.session.upgrade().and_then(|s| s.get(TorrentIdOrHash::Id(id))).filter(|t| t.is_stream_cache());
    if torrent(shared).is_none() {
        return status(wr, "404 Not Found", "").await;
    }
    if req.range.is_some() && !matches!(parse_range(req.range.as_deref(), u64::MAX), Ok((0, _))) {
        return status(wr, "416 Range Not Satisfiable", "").await;
    }
    let head = "HTTP/1.1 200 OK\r\nContent-Type: video/x-matroska\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n";
    wr.write_all(head.as_bytes()).await?;
    if req.method == "HEAD" {
        return Ok(());
    }
    let started = std::time::Instant::now();
    let mut view = crate::mkv::View::new();
    loop {
        // The stream ended: so does the view (the scan keeps what it read).
        let Some(t) = torrent(shared) else { return Ok(()) };
        // The fonts and the rest of the file's start come with the player's
        // first reads; past that, the view starts without what isn't here.
        let patient = started.elapsed() < Duration::from_secs(20);
        let (back, step) = tokio::task::spawn_blocking(move || {
            let step = crate::mkv::CacheFile::new(t, file)
                .map_err(std::io::Error::other)
                .and_then(|mut src| view.step(&mut src, patient));
            (view, step)
        })
        .await
        .map_err(std::io::Error::other)?;
        view = back;
        shared.views.lock().unwrap_or_else(|e| e.into_inner()).insert((id, file), (view.clusters, view.blocks));
        let out = step?;
        if !out.is_empty() {
            wr.write_all(&out).await?;
        }
        if view.finished() {
            return Ok(());
        }
        // Soon after the player's reads: Veyra shows new lines at most a
        // second apart, so the view shouldn't add much to that.
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

#[derive(Debug, PartialEq)]
enum Route {
    /// "/<token>/<id>/<file>/<name>": the file.
    File(usize, usize),
    /// "/<token>/subs/<id>/<file>/<name>": its subtitle view.
    Subs(usize, usize),
}

fn route(path: &str, token: &str) -> Option<Route> {
    let mut parts = path.trim_start_matches('/').split('/');
    if parts.next()? != token {
        return None;
    }
    let mut next = parts.next()?;
    let subs = next == "subs";
    if subs {
        next = parts.next()?;
    }
    let id = next.parse().ok()?;
    let file = parts.next()?.parse().ok()?;
    Some(if subs { Route::Subs(id, file) } else { Route::File(id, file) })
}

/// The byte range to send, end exclusive. Err: unsatisfiable.
fn parse_range(range: Option<&str>, len: u64) -> Result<(u64, u64), ()> {
    let Some(r) = range else { return Ok((0, len)) };
    let spec = r.trim().strip_prefix("bytes=").ok_or(())?;
    let first = spec.split(',').next().ok_or(())?.trim();
    let (a, b) = first.split_once('-').ok_or(())?;
    let (start, end) = if a.is_empty() {
        // "-N": the last N bytes
        let n: u64 = b.parse().map_err(|_| ())?;
        if n == 0 {
            return Err(());
        }
        (len.saturating_sub(n), len)
    } else {
        let start: u64 = a.parse().map_err(|_| ())?;
        let end = if b.is_empty() { len } else { b.parse::<u64>().map_err(|_| ())?.saturating_add(1).min(len) };
        (start, end)
    };
    if start >= len || end <= start {
        return Err(());
    }
    Ok((start, end))
}

fn mime(name: &str) -> &'static str {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "mkv" | "mka" | "mks" => "video/x-matroska",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "avi" => "video/x-msvideo",
        "ts" | "m2ts" => "video/mp2t",
        "mov" => "video/quicktime",
        "ass" | "ssa" => "text/x-ssa",
        "srt" => "application/x-subrip",
        _ => "application/octet-stream",
    }
}

/// Percent-encodes a file name for the end of the URL (FFmpeg logs it and
/// guesses formats from its extension). Backslashes in torrent paths become '_'.
fn encode(name: &str) -> String {
    let name = name.rsplit(['\\', '/']).next().unwrap_or(name);
    let mut out = String::new();
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out += &format!("%{b:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges() {
        assert_eq!(parse_range(None, 100), Ok((0, 100)));
        assert_eq!(parse_range(Some("bytes=0-"), 100), Ok((0, 100)));
        assert_eq!(parse_range(Some("bytes=10-19"), 100), Ok((10, 20)));
        assert_eq!(parse_range(Some("bytes=90-200"), 100), Ok((90, 100)));
        assert_eq!(parse_range(Some("bytes=-10"), 100), Ok((90, 100)));
        assert_eq!(parse_range(Some("bytes=0-9, 20-29"), 100), Ok((0, 10)));
        assert_eq!(parse_range(Some("bytes=100-"), 100), Err(()));
        assert_eq!(parse_range(Some("bytes=20-10"), 100), Err(()));
        assert_eq!(parse_range(Some("items=0-1"), 100), Err(()));
        assert_eq!(parse_range(Some("bytes=-0"), 100), Err(()));
    }

    #[test]
    fn readers_wait_for_the_player_only_past_the_margin() {
        assert!(may_read(500 << 20, None), "no player: nothing is held");
        assert!(may_read(0, Some(0)));
        assert!(may_read((10 << 20) + MARGIN - 1, Some(10 << 20)));
        assert!(!may_read((10 << 20) + MARGIN, Some(10 << 20)));
        assert!(!may_read(300 << 20, Some(10 << 20)));
        assert!(may_read(u64::MAX - 1, Some(u64::MAX - 5)), "no overflow at the end");
    }

    #[test]
    fn routes() {
        assert_eq!(route("/abc/3/1/x.mkv", "abc"), Some(Route::File(3, 1)));
        assert_eq!(route("/abc/subs/3/1/x.mkv", "abc"), Some(Route::Subs(3, 1)));
        assert_eq!(route("/abd/3/1/x.mkv", "abc"), None);
        assert_eq!(route("/abc/x/1/x.mkv", "abc"), None);
        assert_eq!(route("/abc/subs/x/1/x.mkv", "abc"), None);
    }

    #[test]
    fn names() {
        assert_eq!(encode("Show S1\\[Grp] Show - 01 (1080p).mkv"), "%5BGrp%5D%20Show%20-%2001%20%281080p%29.mkv");
        assert_eq!(mime("a.MKV"), "video/x-matroska");
    }
}
