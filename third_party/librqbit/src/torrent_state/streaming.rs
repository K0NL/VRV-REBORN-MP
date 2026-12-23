use std::{
    collections::VecDeque,
    io::SeekFrom,
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    task::{Poll, Waker},
    time::Instant,
};

use anyhow::Context;
use dashmap::DashMap;

use librqbit_core::lengths::{CurrentPiece, Lengths, ValidPieceIndex};
use tokio::{
    io::{AsyncRead, AsyncSeek},
    sync::OwnedSemaphorePermit,
};
use tracing::{debug, trace};

use crate::{ManagedTorrent, file_info::FileInfo, storage::TorrentStorage};

use super::{ManagedTorrentHandle, TorrentMetadata};

type StreamId = usize;

// 32 mb lookahead by default.
const PER_STREAM_BUF_DEFAULT: u64 = 32 * 1024 * 1024;

/// VRV: a torrent that is a stream cache (`AddTorrentOptions::stream_cache`) fetches the
/// stream windows and nothing else, and may forget pieces it played
/// (`ManagedTorrent::forget_pieces`). Lives in the torrent's shared part, so it holds
/// across pause, resume and errors.
#[derive(Default)]
pub(crate) struct StreamCache {
    windows_only: AtomicBool,
    /// Bytes fetched ahead of each stream's position; 0 = PER_STREAM_BUF_DEFAULT.
    window: AtomicU64,
}

impl StreamCache {
    pub(crate) fn new(windows_only: bool) -> Self {
        Self {
            windows_only: AtomicBool::new(windows_only),
            window: AtomicU64::new(0),
        }
    }

    pub(crate) fn windows_only(&self) -> bool {
        self.windows_only.load(Ordering::Relaxed)
    }

    pub(crate) fn window(&self) -> u64 {
        match self.window.load(Ordering::Relaxed) {
            0 => PER_STREAM_BUF_DEFAULT,
            w => w,
        }
    }
}

/// VRV: of a film, this much comes before what can wait: a tenth of its window
/// (about 12 seconds), at least 8 MiB.
const NEAR: u64 = 8 << 20;
/// VRV: a stream that can wait has no more than this fetched ahead of it.
const LOW_WINDOW: u64 = 4 << 20;

struct StreamState {
    file_id: usize,
    file_len: u64,
    file_abs_offset: u64,
    position: u64,
    waker: Option<Waker>,
    /// VRV: fetched once the other streams have what comes next
    /// (`FileStream::set_low_priority`).
    low: bool,
}

impl StreamState {
    fn current_piece(&self, lengths: &Lengths) -> Option<CurrentPiece> {
        lengths.compute_current_piece(self.position, self.file_abs_offset)
    }

    fn queue<'a>(
        &self,
        lengths: &'a Lengths,
        window: u64,
    ) -> impl Iterator<Item = ValidPieceIndex> + use<'a> {
        let start = self.file_abs_offset + self.position;
        let end = (start + window).min(self.file_abs_offset + self.file_len);
        let dpl = lengths.default_piece_length();
        let start_id = (start / dpl as u64).try_into().unwrap();
        let end_id = end.div_ceil(dpl as u64).try_into().unwrap();
        (start_id..end_id).filter_map(|i| lengths.validate_piece_index(i))
    }
}

#[derive(Default)]
pub(crate) struct TorrentStreams {
    next_stream_id: AtomicUsize,
    streams: DashMap<StreamId, StreamState>,
}

impl TorrentStreams {
    fn next_id(&self) -> usize {
        self.next_stream_id.fetch_add(1, Ordering::Relaxed)
    }

    fn register_waker(&self, stream_id: StreamId, waker: Waker) {
        if let Some(mut s) = self.streams.get_mut(&stream_id) {
            let vm = s.value_mut();
            vm.waker = Some(waker);
        }
    }

    // Interleave 1st, 2nd etc pieces from each active stream in turn until they get 1/10th of the file .
    pub(crate) fn iter_next_pieces<'a>(
        &'a self,
        lengths: &'a Lengths,
        window: u64,
    ) -> impl Iterator<Item = ValidPieceIndex> + 'a {
        struct Interleave<I> {
            all: VecDeque<I>,
        }

        impl<I: Iterator<Item = ValidPieceIndex>> Iterator for Interleave<I> {
            type Item = ValidPieceIndex;

            fn next(&mut self) -> Option<Self::Item> {
                while let Some(mut it) = self.all.pop_front() {
                    if let Some(piece) = it.next() {
                        self.all.push_back(it);
                        return Some(piece);
                    }
                }
                None
            }
        }

        // VRV: first the seconds that come next, then the streams that can wait
        // (fonts, the next episode's start), then the rest of the windows. A
        // piece that comes up twice is taken once: it's in flight by then.
        // Shuffled to decrease determinism and make queueing fairer.
        use rand::seq::SliceRandom;
        let queues = |low: bool, window: u64| {
            let mut all: Vec<_> = self.streams.iter().filter(|s| s.low == low).map(|s| s.queue(lengths, window)).collect();
            all.shuffle(&mut rand::rng());
            Interleave { all: all.into() }
        };
        let near = (window / 10).max(NEAR).min(window);
        queues(false, near).chain(queues(true, LOW_WINDOW.min(window))).chain(queues(false, window))
    }

    pub(crate) fn wake_streams_on_piece_completed(
        &self,
        piece_id: ValidPieceIndex,
        lengths: &Lengths,
    ) {
        for mut w in self.streams.iter_mut() {
            if w.value().current_piece(lengths).map(|p| p.id) == Some(piece_id)
                && let Some(waker) = w.value_mut().waker.take()
            {
                debug!(
                    stream_id = *w.key(),
                    piece_id = piece_id.get(),
                    "waking stream"
                );
                waker.wake();
            }
        }
    }

    fn drop_stream(&self, stream_id: StreamId) -> Option<StreamState> {
        debug!(stream_id, "dropping stream");
        self.streams.remove(&stream_id).map(|s| s.1)
    }

    pub(crate) fn streamed_file_ids(&self) -> impl Iterator<Item = usize> + '_ {
        self.streams.iter().map(|s| s.value().file_id)
    }

    /// VRV: where each stream reads: (file id, position in the file).
    pub(crate) fn positions(&self) -> Vec<(usize, u64)> {
        self.streams
            .iter()
            .map(|s| (s.value().file_id, s.value().position))
            .collect()
    }

    /// VRV: the torrent bytes each stream still wants, from its position to `window` past
    /// it (to the end of its file at most). A stream cache never forgets a piece in one.
    pub(crate) fn wanted_spans(&self, window: u64) -> Vec<Range<u64>> {
        self.streams
            .iter()
            .map(|s| {
                let s = s.value();
                let start = s.file_abs_offset + s.position;
                start..(start + window).min(s.file_abs_offset + s.file_len)
            })
            .collect()
    }
}

pub struct FileStream {
    torrent: ManagedTorrentHandle,
    metadata: Arc<TorrentMetadata>,
    streams: Arc<TorrentStreams>,
    stream_id: usize,
    file_id: usize,
    position: u64,

    // file params
    file_len: u64,
    file_torrent_abs_offset: u64,

    _blocking_permit: OwnedSemaphorePermit,
}

macro_rules! map_io_err {
    ($e:expr) => {
        $e.map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))
    };
}

macro_rules! poll_try_io {
    ($e:expr) => {{
        let e = map_io_err!($e);
        match e {
            Ok(r) => r,
            Err(e) => {
                debug!("stream error {e:#}");
                return Poll::Ready(Err(e));
            }
        }
    }};
}

impl AsyncRead for FileStream {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        tbuf: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        // if the file is over, return 0
        if self.position == self.file_len {
            debug!(
                stream_id = self.stream_id,
                file_id = self.file_id,
                "stream completed, EOF"
            );
            return Poll::Ready(Ok(()));
        }

        let current = poll_try_io!(
            self.metadata
                .lengths()
                .compute_current_piece(self.position, self.file_torrent_abs_offset)
                .context("invalid position")
        );

        // if the piece is not there, register to wake when it is
        // check if we have the piece for real
        let have = poll_try_io!(self.torrent.with_chunk_tracker(|ct| {
            let have = ct.get_have_pieces().as_slice()[current.id.get() as usize];
            if !have {
                self.streams
                    .register_waker(self.stream_id, cx.waker().clone());
            }
            have
        }));
        if !have {
            debug!(stream_id = self.stream_id, file_id = self.file_id, piece_id = %current.id, "poll pending, not have");
            return Poll::Pending;
        }

        // actually stream the piece
        let buf = tbuf.initialize_unfilled();
        let file_remaining = self.file_len - self.position;
        let bytes_to_read: usize = poll_try_io!(
            (buf.len() as u64)
                .min(current.piece_remaining as u64)
                .min(file_remaining)
                .try_into()
        );

        let buf = &mut buf[..bytes_to_read];

        let start = Instant::now();
        poll_try_io!(poll_try_io!(self.torrent.shared.spawner.block_in_place(
            || {
                self.torrent.with_storage_and_file(
                    self.file_id,
                    |files, _fi| {
                        files.pread_exact(self.file_id, self.position, buf)?;
                        Ok::<_, anyhow::Error>(())
                    },
                    &self.metadata,
                )
            }
        )));

        // VRV: a stream cache can forget a piece (ManagedTorrent::forget_pieces) while it
        // is read: then what was read isn't the piece, so wait for it to come back. The
        // check after the read is what matters; the one before only saves a read.
        if self.torrent.shared.stream_cache.windows_only() {
            let still = poll_try_io!(self.torrent.with_chunk_tracker(|ct| {
                let have = ct.get_have_pieces().as_slice()[current.id.get() as usize];
                if !have {
                    self.streams
                        .register_waker(self.stream_id, cx.waker().clone());
                }
                have
            }));
            if !still {
                debug!(stream_id = self.stream_id, file_id = self.file_id, piece_id = %current.id, "piece forgotten while read, waiting for it again");
                return Poll::Pending;
            }
        }

        trace!(
            buflen = buf.len(),
            stream_id = self.stream_id,
            file_id = self.file_id,
            read_time = ?start.elapsed(),
            "will write bytes"
        );

        self.as_mut().advance(bytes_to_read as u64);
        tbuf.advance(bytes_to_read);

        Poll::Ready(Ok(()))
    }
}

impl AsyncSeek for FileStream {
    fn start_seek(
        mut self: std::pin::Pin<&mut Self>,
        position: std::io::SeekFrom,
    ) -> std::io::Result<()> {
        let end_i64 = map_io_err!(TryInto::<i64>::try_into(self.file_len))?;
        let new_pos: i64 = match position {
            SeekFrom::Start(s) => map_io_err!(s.try_into())?,
            SeekFrom::End(e) => map_io_err!(TryInto::<i64>::try_into(self.file_len))? + e,
            SeekFrom::Current(o) => map_io_err!(TryInto::<i64>::try_into(self.position))? + o,
        };

        if new_pos < 0 || new_pos > end_i64 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                anyhow::anyhow!("invalid seek"),
            ));
        }

        self.as_mut().set_position(map_io_err!(new_pos.try_into())?);
        debug!(stream_id = self.stream_id, position = self.position, "seek");
        Ok(())
    }

    fn poll_complete(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> Poll<std::io::Result<u64>> {
        Poll::Ready(Ok(self.position))
    }
}

impl Drop for FileStream {
    fn drop(&mut self) {
        self.streams.drop_stream(self.stream_id);
    }
}

impl ManagedTorrent {
    fn with_storage_and_file<F, R>(
        &self,
        file_id: usize,
        f: F,
        metadata: &TorrentMetadata,
    ) -> anyhow::Result<R>
    where
        F: FnOnce(&dyn TorrentStorage, &FileInfo) -> R,
    {
        self.with_state(|s| {
            let files = match s {
                crate::ManagedTorrentState::Paused(p) => &*p.files,
                crate::ManagedTorrentState::Live(l) => &*l.files,
                s => anyhow::bail!("with_storage_and_file: invalid state: {}", s.name()),
            };
            let fi = metadata.file_infos.get(file_id).context("invalid file")?;
            Ok(f(files, fi))
        })
    }

    fn streams(&self) -> anyhow::Result<Arc<TorrentStreams>> {
        self.with_state(|s| match s {
            crate::ManagedTorrentState::Paused(p) => Ok(p.streams.clone()),
            crate::ManagedTorrentState::Live(l) => Ok(l.streams.clone()),
            s => anyhow::bail!("streams: invalid state {}", s.name()),
        })
    }

    fn maybe_reconnect_needed_peers_for_file(&self, file_id: usize) -> bool {
        // If we have the full file, don't bother.
        if self.is_file_finished(file_id) {
            return false;
        }
        self.with_state(|state| {
            if let crate::ManagedTorrentState::Live(l) = &state {
                l.reconnect_all_not_needed_peers();
            }
        });
        true
    }

    fn is_file_finished(&self, file_id: usize) -> bool {
        let metadata = self.metadata.load();
        let metadata = match metadata.as_ref() {
            Some(r) => r,
            None => return false,
        };
        // TODO: would be nice to remove locking
        self.with_chunk_tracker(|ct| ct.is_file_finished(&metadata.file_infos[file_id]))
            .unwrap_or(false)
    }

    /// VRV: true for a torrent added with `AddTorrentOptions::stream_cache`.
    pub fn is_stream_cache(&self) -> bool {
        self.shared.stream_cache.windows_only()
    }

    /// VRV: how far ahead of each stream to fetch, in bytes (0 = the default 32 MiB).
    pub fn set_stream_window(&self, bytes: u64) {
        let before = self.shared.stream_cache.window.swap(bytes, Ordering::Relaxed);
        if before != bytes {
            self.wake_requesters();
        }
    }

    /// VRV: for a stream cache, wakes the peers that found nothing to fetch (see
    /// TorrentStateLive::wake_requesters).
    fn wake_requesters(&self) {
        if !self.shared.stream_cache.windows_only() {
            return;
        }
        self.with_state(|s| {
            if let crate::ManagedTorrentState::Live(l) = s {
                l.wake_requesters();
            }
        });
    }

    /// VRV: how far ahead of each stream pieces are fetched, in bytes.
    pub fn stream_window(&self) -> u64 {
        self.shared.stream_cache.window()
    }

    /// VRV: where each open stream reads: (file id, byte position in the file).
    pub fn stream_positions(&self) -> Vec<(usize, u64)> {
        self.streams().map(|s| s.positions()).unwrap_or_default()
    }

    /// VRV: the pieces we have, in order.
    pub fn have_pieces(&self) -> anyhow::Result<Vec<u32>> {
        self.with_chunk_tracker(|ct| {
            ct.get_have_pieces()
                .as_slice()
                .iter_ones()
                .filter_map(|i| u32::try_from(i).ok())
                .collect()
        })
    }

    /// VRV: the parts of a file we have, as byte ranges in the file, merged.
    pub fn have_ranges(&self, file_id: usize) -> anyhow::Result<Vec<Range<u64>>> {
        let metadata = self
            .metadata
            .load_full()
            .context("torrent metadata is not resolved")?;
        let fi = metadata.file_infos.get(file_id).context("invalid file")?;
        let lengths = metadata.lengths();
        let (start, end) = (fi.offset_in_torrent, fi.offset_in_torrent + fi.len);
        self.with_chunk_tracker(|ct| {
            let have = ct.get_have_pieces().as_slice();
            let mut out: Vec<Range<u64>> = Vec::new();
            for p in fi.piece_range.clone() {
                if !have.get(p as usize).map(|b| *b).unwrap_or(false) {
                    continue;
                }
                let Some(id) = lengths.validate_piece_index(p) else {
                    continue;
                };
                let ps = lengths.piece_offset(id).max(start);
                let pe = (lengths.piece_offset(id) + lengths.piece_length(id) as u64).min(end);
                if pe <= ps {
                    continue;
                }
                let r = (ps - start)..(pe - start);
                match out.last_mut() {
                    Some(last) if last.end == r.start => last.end = r.end,
                    _ => out.push(r),
                }
            }
            out
        })
    }

    /// VRV: a stream cache drops pieces it no longer needs, to stay under a size, and
    /// gives their disk space back. Skips pieces in flight, ones we don't have, and ones
    /// a stream still wants (its position to the window past it). A forgotten piece is
    /// fetched again if a stream comes back to it. Returns the bytes forgotten.
    pub fn forget_pieces(&self, pieces: &[u32]) -> anyhow::Result<u64> {
        anyhow::ensure!(
            self.is_stream_cache(),
            "only a stream cache forgets pieces"
        );
        let live = self.live().context("torrent is not live")?;
        live.forget_pieces(pieces)
    }

    pub async fn stream(self: Arc<Self>, file_id: usize) -> anyhow::Result<FileStream> {
        // Streams need live or paused state, so wait out the initial check
        // of existing data instead of failing while it runs.
        self.wait_until_initialized().await?;
        let metadata = self
            .metadata
            .load_full()
            .context("torrent metadata is not resolved")?;
        let (fd_len, fd_offset) = self.with_storage_and_file(
            file_id,
            |_fd, fi| (fi.len, fi.offset_in_torrent),
            &metadata,
        )?;
        let streams = self.streams()?;
        let blocking_permit = self.shared().spawner.semaphore().acquire_owned().await?;
        let s = FileStream {
            stream_id: streams.next_id(),
            streams: streams.clone(),
            file_id,
            position: 0,

            file_len: fd_len,
            file_torrent_abs_offset: fd_offset,
            _blocking_permit: blocking_permit,
            torrent: self,
            metadata,
        };
        s.torrent.maybe_reconnect_needed_peers_for_file(file_id);
        streams.streams.insert(
            s.stream_id,
            StreamState {
                file_id,
                position: 0,
                waker: None,
                file_len: fd_len,
                file_abs_offset: fd_offset,
                low: false,
            },
        );
        s.torrent.wake_requesters();

        debug!(stream_id = s.stream_id, file_id, "started stream");

        Ok(s)
    }
}

impl FileStream {
    pub fn position(&self) -> u64 {
        self.position
    }

    fn advance(&mut self, diff: u64) {
        self.set_position(self.position + diff)
    }

    fn set_position(&mut self, new_pos: u64) {
        let old_pos = self.position;
        self.position = new_pos;
        self.streams
            .streams
            .get_mut(&self.stream_id)
            .unwrap()
            .value_mut()
            .position = new_pos;
        // VRV: a stream cache's window moved onto other pieces: its peers may have
        // something to fetch again.
        let cache = &self.torrent.shared.stream_cache;
        if cache.windows_only() {
            let window = cache.window();
            let pl = self.metadata.lengths().default_piece_length() as u64;
            let pieces = |pos: u64| {
                let start = self.file_torrent_abs_offset + pos;
                let end = self.file_torrent_abs_offset + (pos + window).min(self.file_len);
                (start / pl, end.div_ceil(pl))
            };
            if pieces(old_pos) != pieces(new_pos) {
                self.torrent.wake_requesters();
            }
        }
    }

    pub fn len(&self) -> u64 {
        self.file_len
    }

    /// VRV: this stream can wait: its pieces come once every other stream has
    /// what it needs next. For a reader that isn't the player (fonts, the next
    /// episode's start), so that it never holds up what plays.
    pub fn set_low_priority(&self, low: bool) {
        if let Some(mut s) = self.streams.streams.get_mut(&self.stream_id) {
            s.value_mut().low = low;
        }
    }
}

#[cfg(test)]
mod tests {
    use librqbit_core::lengths::Lengths;

    use super::{StreamState, TorrentStreams};

    fn stream(position: u64, low: bool) -> StreamState {
        StreamState { file_id: 0, file_len: 100 << 20, file_abs_offset: 0, position, waker: None, low }
    }

    fn order(streams: &TorrentStreams, lengths: &Lengths, window: u64) -> Vec<u32> {
        let mut seen = std::collections::HashSet::new();
        streams.iter_next_pieces(lengths, window).map(|p| p.get()).filter(|p| seen.insert(*p)).collect()
    }

    #[test]
    fn what_can_wait_comes_once_the_film_has_its_next_seconds() {
        // 100 MiB in 1 MiB pieces; the film's window is 40 MiB, its first 8 come first.
        let lengths = Lengths::new(100 << 20, 1 << 20).unwrap();
        let streams = TorrentStreams::default();
        streams.streams.insert(0, stream(0, true));
        streams.streams.insert(1, stream(50 << 20, false));
        let order = order(&streams, &lengths, 40 << 20);
        assert_eq!(order[..8], (50..58).collect::<Vec<_>>());
        assert_eq!(order[8..12], [0, 1, 2, 3]);
        assert_eq!(order[12..], (58..90).collect::<Vec<_>>());
    }

    #[test]
    fn low_priority_streams_come_after_the_others() {
        // 100 MiB in 1 MiB pieces; windows of 3 MiB.
        let lengths = Lengths::new(100 << 20, 1 << 20).unwrap();
        let streams = TorrentStreams::default();
        streams.streams.insert(0, stream(50 << 20, true));
        streams.streams.insert(1, stream(10 << 20, false));
        streams.streams.insert(2, stream(20 << 20, false));
        let order = order(&streams, &lengths, 3 << 20);
        assert_eq!(order.len(), 9);
        let (first, last) = order.split_at(6);
        let mut first = first.to_vec();
        first.sort();
        assert_eq!(first, [10, 11, 12, 20, 21, 22]);
        assert_eq!(last, [50, 51, 52]);
    }
}
