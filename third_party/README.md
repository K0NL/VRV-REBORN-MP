# Patched crates

VRV's torrent engine (`crates/torrent`) is [rqbit](https://github.com/ikatson/rqbit) by Igor Katson, Apache-2.0. Two of its crates are copied here from crates.io with changes. The workspace's `Cargo.toml` uses them in place of the crates.io versions (`[patch.crates-io]`). Each keeps its own licence (`LICENSE` in its folder), and VRV's changes to them are under that licence too.

## librqbit-dualstack-sockets 0.7.0

Upstream can't hold a socket to one network interface on Windows (it returns "binding to device is not supported on your OS"). VRV adds that, to keep all torrent traffic on a VPN's adapter.

| File | Change |
|---|---|
| `src/bind_device.rs` | `BindDevice::new_from_name` finds the interface by the name Windows shows for it (its FriendlyName, e.g. "ProtonVPN") and remembers its addresses. `bind_sref` sets `IP_UNICAST_IF` / `IPV6_UNICAST_IF`. New: `local_ip`, `replace_unspecified`. |
| `src/connect.rs` | With a bind device, an outgoing TCP connection is bound to the interface's own address before it connects. An interface without an address of the peer's family refuses the connection instead of letting Windows route it elsewhere. |
| `src/socket.rs` | With a bind device, listening and UDP sockets bind to the interface's own address instead of `0.0.0.0` / `[::]`. |
| `Cargo.toml` | The `windows-sys` dependency for the socket options. |

Why it holds: Windows sends by the strong host model, so a socket bound to an address can leave only through the interface that owns it, and stops working once that address is gone (a VPN that disconnects). `crates/torrent/tests/bind.rs` checks this on this PC: held to the loopback adapter, a connection or datagram to an outside address is refused at once instead of going out.

## librqbit 9.1.0

Copied without `webui/` (the web interface feature, unused) and `resources/` (test files).

| File | Change |
|---|---|
| `src/bound_http.rs` (new), `src/session.rs`, `src/lib.rs` | On Windows, rqbit's HTTP client (HTTP trackers, links to .torrent files) ignored the bind device. It now binds to the interface's address and resolves host names to that address family only. An HTTP tracker given as an IP address of the other family is skipped, because a connection to it would leave unbound. |
| `src/session.rs`, `src/torrent_state/mod.rs`, `src/torrent_state/streaming.rs` | Stream mode: a torrent added with `AddTorrentOptions::stream_cache` is a stream cache (`StreamCache`). It fetches only what its streams read next (each stream's window, its size set by `set_stream_window`), never the rest of its files. New on `ManagedTorrent`: `is_stream_cache`, `set_stream_window`, `stream_window`, `stream_positions`, `have_pieces`, `have_ranges`, `forget_pieces`. A stream of a cache checks again after reading that the piece is still there, and waits for it if it was let go meanwhile. |
| `src/piece_tracker.rs`, `src/chunk_tracker.rs` | `AcquireRequest::windows_only`: a stream cache's peers take pieces from the stream windows only, not from the queue. `forget_piece` undoes a finished piece (have, sizes, per-file bytes, chunk marks; queued again if its file is selected), never one in flight. |
| `src/torrent_state/live/mod.rs`, `src/peer_connection.rs` | `forget_pieces` lets a stream cache drop pieces it has played, never one a stream still wants, and gives their disk space back. A request from a peer for a piece the cache let go is answered with nothing instead of ending the connection, and a chunk whose piece goes while it is read isn't sent (`chunk_still_had`). Peers with nothing left to fetch wake when a stream window takes in new pieces (`wake_requesters`), not only on their 5 s timer: without that a stream cache fetched one window every 5 s. |
| `src/storage/mod.rs`, `src/storage/middleware/*.rs`, `src/storage/test_util.rs`, `src/file_ops.rs` | `TorrentStorage::discard` (the default keeps the data) and `FileOps::discard_piece`, for `forget_pieces`. |
| `src/storage/filesystem/fs.rs`, `src/storage/filesystem/sparse.rs` | On Windows, `discard` zeroes the range of the sparse file (`FSCTL_SET_ZERO_DATA`), which gives its disk space back. |
| `src/storage/filesystem/fs.rs`, `src/storage/filesystem/opened_file.rs`, `src/storage/mod.rs`, `src/storage/middleware/*.rs`, `src/session.rs`, `src/torrent_state/mod.rs`, `src/torrent_state/initializing.rs` | Only the chosen files are made. Upstream creates every file of a torrent, and a library then shows the ones nobody chose as empty episodes. A file is now created once it's chosen, also later on (`TorrentStorage::want_file`). Where a piece of a chosen file reaches into one beside it, those bytes are kept as `<name>.<hash>-<number>.vrvpart` in the torrent's folder (`part_path`), which becomes the file itself when that's chosen. A file that's there under its own name already is used as before. |
| `src/torrent_state/streaming.rs` | `FileStream::set_low_priority`: that stream's window is fetched only after every other stream's. VRV's stream server sets it on readers that aren't the player (previews, chapters, the subtitle scan of a file that isn't MKV), so the picture is never slowed by them. |
