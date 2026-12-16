//! Stream mode's embedded subtitles. Veyra's subtitle scan reads a file from
//! start to end to collect every subtitle line; in stream mode that would
//! fetch the whole episode, so stream.rs holds it behind the player, and lines
//! past a seek came only once the scan caught up. For a Matroska file the
//! scan reads a live view instead (stream.rs, `/<token>/subs/...`): the file's
//! EBML header, Info and its subtitle tracks as they are, its fonts, then
//! every cluster the cache holds, cut down to its subtitle blocks, as the
//! player's reads fetch them. The view reads the cache file on disk,
//! only the parts we have, so it fetches nothing; Veyra still does all the
//! decoding (ASS with its fonts, SRT, PGS, compressed tracks).
//!
//! The fonts go with a MIME type Veyra's FFmpeg knows (it has no `font/ttf`):
//! an attachment it can't type makes its stream-info step read on until a
//! subtitle track has 30 s of lines, and on the view those come only as the
//! player fetches them. Other attachments (covers) aren't sent: the scan only
//! takes fonts.
//!
//! A PGS picture has no end of its own: the next picture of its track ends it,
//! and a scan that sees them out of order (after a seek) could leave one up.
//! So a PGS block without a BlockDuration is held until the next block of its
//! track is known, and goes out with the time between them as its duration.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context;
use librqbit::ManagedTorrent;

const EBML: u32 = 0x1A45_DFA3;
const DOC_TYPE: u32 = 0x4282;
const SEGMENT: u32 = 0x1853_8067;
const SEEK_HEAD: u32 = 0x114D_9B74;
const SEEK: u32 = 0x4DBB;
const SEEK_ID: u32 = 0x53AB;
const SEEK_POSITION: u32 = 0x53AC;
const INFO: u32 = 0x1549_A966;
const DURATION: u32 = 0x4489;
const TRACKS: u32 = 0x1654_AE6B;
const TRACK_ENTRY: u32 = 0xAE;
const TRACK_NUMBER: u32 = 0xD7;
const TRACK_TYPE: u32 = 0x83;
const CODEC_ID: u32 = 0x86;
const ATTACHMENTS: u32 = 0x1941_A469;
const ATTACHED_FILE: u32 = 0x61A7;
const FILE_NAME: u32 = 0x466E;
const FILE_MIME_TYPE: u32 = 0x4660;
const CHAPTERS: u32 = 0x1043_A770;
const TAGS: u32 = 0x1254_C367;
const CUES: u32 = 0x1C53_BB6B;
const CUE_POINT: u32 = 0xBB;
const CUE_TRACK_POSITIONS: u32 = 0xB7;
const CUE_CLUSTER_POSITION: u32 = 0xF1;
const CLUSTER: u32 = 0x1F43_B675;
const TIMECODE: u32 = 0xE7;
const SIMPLE_BLOCK: u32 = 0xA3;
const BLOCK_GROUP: u32 = 0xA0;
const BLOCK: u32 = 0xA1;
const BLOCK_DURATION: u32 = 0x9B;
const VOID: u32 = 0xEC;

/// Elements found at the Segment's top level: one ends a cluster of unknown size.
const TOP_LEVEL: [u32; 10] = [CLUSTER, CUES, TAGS, CHAPTERS, ATTACHMENTS, SEEK_HEAD, INFO, TRACKS, EBML, SEGMENT];

/// A cluster bigger than this is passed by (normal ones hold a few seconds).
const MAX_CLUSTER: u64 = 64 << 20;
/// Info, Tracks, a SeekHead or Cues bigger than this aren't read.
const MAX_HEAD_PART: u64 = 16 << 20;
/// Font attachments bigger than this are left out (Veyra takes 256 MiB of fonts).
const MAX_FONTS: u64 = 256 << 20;
/// How much of a part with no known cluster start one step searches.
const SEARCH: u64 = 16 << 20;
/// The view's start is at least this big: FFmpeg's format probe waits for 2 KiB.
const MIN_START: usize = 4096;
/// The font MIME types Veyra's FFmpeg gives a codec (its Matroska table,
/// matched by prefix).
const FFMPEG_FONT_TYPES: [&[u8]; 3] = [b"application/x-truetype-font", b"application/x-font", b"application/vnd.ms-opentype"];

/// A file being fetched: its length, the parts we have, and reads of those.
pub(crate) trait Source {
    fn len(&self) -> u64;
    /// The parts of the file we have, sorted and merged. Asked again after a
    /// read, to catch parts dropped (trimmed from the cache) meanwhile.
    fn have(&mut self) -> Vec<Range<u64>>;
    /// Fills `buf` from `pos`; only asked for parts we have.
    fn read_at(&mut self, pos: u64, buf: &mut [u8]) -> io::Result<()>;
}

/// A stream cache's file, read on disk (never through rqbit's streams, which
/// would fetch what's missing).
pub(crate) struct CacheFile {
    torrent: Arc<ManagedTorrent>,
    file: usize,
    len: u64,
    path: PathBuf,
    open: Option<std::fs::File>,
}

impl CacheFile {
    pub(crate) fn new(torrent: Arc<ManagedTorrent>, file: usize) -> anyhow::Result<CacheFile> {
        let (len, rel) = torrent
            .with_metadata(|m| m.file_infos.get(file).map(|f| (f.len, f.relative_filename.clone())))?
            .with_context(|| format!("the torrent has no file {file}"))?;
        let path = torrent.output_folder().join(rel);
        Ok(CacheFile { torrent, file, len, path, open: None })
    }
}

impl Source for CacheFile {
    fn len(&self) -> u64 {
        self.len
    }

    fn have(&mut self) -> Vec<Range<u64>> {
        self.torrent.have_ranges(self.file).unwrap_or_default()
    }

    fn read_at(&mut self, pos: u64, buf: &mut [u8]) -> io::Result<()> {
        if self.open.is_none() {
            self.open = Some(std::fs::File::open(&self.path)?);
        }
        let Some(f) = self.open.as_ref() else { return Err(io::Error::other("file not open")) };
        let mut done = 0;
        while done < buf.len() {
            #[cfg(windows)]
            let n = std::os::windows::fs::FileExt::seek_read(f, &mut buf[done..], pos + done as u64)?;
            #[cfg(unix)]
            let n = std::os::unix::fs::FileExt::read_at(f, &mut buf[done..], pos + done as u64)?;
            if n == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            done += n;
        }
        Ok(())
    }
}

/// Whether the view can serve this file: Some(subtitle tracks) for Matroska
/// with a duration and subtitle tracks, from what is fetched (the player reads
/// the same header before it plays).
pub(crate) fn probe(src: &mut dyn Source) -> io::Result<Option<usize>> {
    let have = src.have();
    let Got::Yes(h) = file_head(src, &have)? else { return Ok(None) };
    let (Some(info), Some(tracks)) = (h.info, h.tracks) else { return Ok(None) };
    let (Some(info), Some(tracks)) = (read(src, &have, info)?, read(src, &have, tracks)?) else { return Ok(None) };
    if !has_duration(&info) {
        return Ok(None);
    }
    let n = track_list(&tracks).subs.len();
    Ok((n > 0).then_some(n))
}

enum Got<T> {
    Yes(T),
    /// Not fetched yet.
    Later,
    /// Not there, or not Matroska.
    Never,
}

/// How a subtitle track's blocks are sent.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// As they are: each carries its own end.
    Text,
    /// PGS pictures: held until the next one of the track is known.
    Pgs,
}

/// A sent cluster: where it ends, and the time of its first PGS block of
/// each PGS track (what ends a held block of that track from before it).
struct Done {
    end: u64,
    pgs: Vec<(u64, u64)>,
}

/// A PGS block waiting for the next block of its track.
struct Held {
    track: u64,
    /// When it shows, in the file's timecode units.
    time: u64,
    /// Its cluster's timecode: its own timecode counts from it.
    cluster: u64,
    /// Where the clusters sent after it end: a cluster sent from there on
    /// may hold the next block.
    run_end: u64,
    /// The BlockGroup's children, without a duration.
    group: Vec<u8>,
}

/// A live, subtitle-only Matroska view of a file being fetched.
#[derive(Default)]
pub(crate) struct View {
    started: bool,
    finished: bool,
    /// Where the Segment's data starts (SeekHead and Cues positions count from here).
    data: u64,
    /// Where it ends.
    end: u64,
    first_cluster: Option<u64>,
    /// The Cues element, until it has been read.
    cues: Option<Range<u64>>,
    subs: HashMap<u64, Kind>,
    /// Subtracted from cluster timecodes: the first video or audio timecode,
    /// as Veyra's player counts time from it.
    shift: u64,
    /// Where clusters start, as far as is known.
    known: BTreeSet<u64>,
    /// Clusters sent, by start.
    done: BTreeMap<u64, Done>,
    /// Other elements between clusters (Cues, Tags, Void): start -> end.
    other: BTreeMap<u64, u64>,
    held: Vec<Held>,
    /// Parts with no known cluster start, searched for one: part start -> searched up to.
    searched: BTreeMap<u64, u64>,
    /// How far from the first cluster every cluster has been sent.
    chain: u64,
    /// Clusters read, and subtitle blocks sent (for the log).
    pub clusters: u64,
    pub blocks: u64,
}

impl View {
    pub(crate) fn new() -> View {
        View::default()
    }

    /// True once every cluster of the file has been sent: the view ends.
    pub(crate) fn finished(&self) -> bool {
        self.finished
    }

    /// Reads what is new in the file and returns the view's next bytes. While
    /// `patient`, the start waits for the font attachments and the rest of the
    /// file's header (the player fetches them when it opens the file); after
    /// that it goes without what isn't here. Err: the file can't be viewed.
    pub(crate) fn step(&mut self, src: &mut dyn Source, patient: bool) -> io::Result<Vec<u8>> {
        let mut out = Vec::new();
        if self.finished {
            return Ok(out);
        }
        let have = src.have();
        if !self.started && !self.start(src, &have, patient, &mut out)? {
            return Ok(out);
        }
        if let Some(r) = self.cues.clone()
            && let Some(b) = read(src, &have, r)?
        {
            self.cues = None;
            self.add_cues(&b);
        }
        for r in &have {
            self.walk(src, &have, r.clone(), &mut out)?;
        }
        if self.complete() {
            for h in std::mem::take(&mut self.held) {
                self.release(h, None, &mut out);
            }
            self.finished = true;
        }
        Ok(out)
    }

    /// The view's start: the EBML header, a Segment of unknown size, Info,
    /// the subtitle tracks, the fonts, padding, and an empty cluster (so the
    /// scan's demuxer finishes reading the header without waiting).
    fn start(&mut self, src: &mut dyn Source, have: &[Range<u64>], patient: bool, out: &mut Vec<u8>) -> io::Result<bool> {
        let not = |what: &str| Err(io::Error::other(format!("no subtitle view: {what}")));
        let h = match file_head(src, have)? {
            Got::Yes(h) => h,
            Got::Later => return if patient { Ok(false) } else { not("the file's start isn't here") },
            Got::Never => return not("not a Matroska file"),
        };
        let (Some(info), Some(tracks)) = (h.info.clone(), h.tracks.clone()) else {
            return if patient && !h.walked { Ok(false) } else { not("no Info or Tracks") };
        };
        let (Some(info), Some(tracks)) = (read(src, have, info)?, read(src, have, tracks)?) else {
            return if patient { Ok(false) } else { not("Info or Tracks isn't here") };
        };
        // Fonts: the player fetches them as it opens the file.
        let fonts = match h.attachments.clone() {
            Some(r) if r.end - r.start <= MAX_FONTS => match read(src, have, r)? {
                Some(b) => Some(b),
                None if patient => return Ok(false),
                None => None,
            },
            _ => None,
        };
        if !h.walked && h.attachments.is_none() && patient {
            return Ok(false); // fonts may follow further on
        }
        if !has_duration(&info) {
            return not("no duration"); // Veyra's scan skips a stream without one
        }
        let list = track_list(&tracks);
        if list.subs.is_empty() {
            return not("no subtitle tracks");
        }
        out.extend_from_slice(&h.ebml);
        put_id(out, SEGMENT);
        out.extend_from_slice(&[0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]); // unknown size: a live stream
        out.extend_from_slice(&info);
        put_element(out, TRACKS, &list.entries);
        if let Some(f) = fonts.as_deref().and_then(font_attachments) {
            out.extend_from_slice(&f);
        }
        if out.len() < MIN_START {
            put_void(out, (MIN_START - out.len()).max(9));
        }
        let mut empty = Vec::new();
        put_uint(&mut empty, TIMECODE, 0);
        put_element(out, CLUSTER, &empty);

        if let Some(p) = h.first_cluster {
            self.shift = first_media_time(src, have, p, &list.media)?;
            self.known.insert(p);
        }
        self.subs = list.subs;
        self.data = h.data;
        self.end = h.end;
        self.first_cluster = h.first_cluster;
        self.chain = h.first_cluster.unwrap_or(u64::MAX);
        self.cues = h.cues;
        self.started = true;
        Ok(true)
    }

    fn add_known(&mut self, pos: u64) {
        if pos < self.end {
            self.known.insert(pos);
        }
    }

    fn add_cues(&mut self, cues: &[u8]) {
        let Ok((_, _, hl)) = parse_head(cues) else { return };
        for (id, point, _) in children(&cues[hl..]) {
            if id != CUE_POINT {
                continue;
            }
            for (id, positions, _) in children(point) {
                if id != CUE_TRACK_POSITIONS {
                    continue;
                }
                for (id, v, _) in children(positions) {
                    if id == CUE_CLUSTER_POSITION {
                        self.add_known(self.data.saturating_add(uint(v)));
                    }
                }
            }
        }
    }

    /// Sends the clusters in a part we have, following each to the next.
    fn walk(&mut self, src: &mut dyn Source, have: &[Range<u64>], r: Range<u64>, out: &mut Vec<u8>) -> io::Result<()> {
        let mut from = r.start;
        let mut any = false;
        while let Some(&q) = self.known.range(from..r.end).next() {
            from = q + 1;
            any = true;
            if let Some(e) = self.done.get(&q).map(|d| d.end).or_else(|| self.other.get(&q).copied()) {
                self.add_known(e);
                continue;
            }
            let (id, size, hl) = match head_at(src, have, q)? {
                Got::Yes(x) => x,
                Got::Later => continue,
                Got::Never => {
                    self.known.remove(&q);
                    continue;
                }
            };
            if id != CLUSTER {
                // Something else between clusters: step over it.
                match size {
                    Some(s) if TOP_LEVEL.contains(&id) || id == VOID => {
                        let e = q.saturating_add(hl).saturating_add(s);
                        self.other.insert(q, e);
                        self.add_known(e);
                    }
                    _ => {
                        self.known.remove(&q);
                    }
                }
                continue;
            }
            self.cluster(src, q, size, hl, r.end, out)?;
        }
        // A part reached from no known cluster (no Cues, or a seek past where
        // they point): look for a cluster start in it.
        let inside_done = self.done.range(..=r.start).next_back().is_some_and(|(_, d)| d.end >= r.end);
        if !any && !inside_done {
            self.search(src, r)?;
        }
        Ok(())
    }

    /// Sends cluster `q` if all of it is here.
    fn cluster(&mut self, src: &mut dyn Source, q: u64, size: Option<u64>, hl: u64, part_end: u64, out: &mut Vec<u8>) -> io::Result<()> {
        let body_end = match size {
            Some(s) => {
                let e = q.saturating_add(hl).saturating_add(s);
                self.add_known(e);
                if s > MAX_CLUSTER {
                    self.mark_done(q, e, Vec::new());
                    return Ok(());
                }
                if e > part_end {
                    return Ok(()); // not all here yet
                }
                Some(e)
            }
            None => None,
        };
        let read_end = body_end.unwrap_or_else(|| part_end.min(q.saturating_add(hl + MAX_CLUSTER)));
        let mut b = vec![0u8; (read_end - q) as usize];
        src.read_at(q, &mut b)?;
        let body = &b[hl as usize..];
        let len = match body_end {
            Some(_) => body.len(),
            // Unknown size: it ends where the next top-level element starts.
            None => match unknown_end(body) {
                Ok(n) => n,
                Err(true) if read_end - q < hl + MAX_CLUSTER => return Ok(()), // wait for more
                Err(_) => {
                    self.known.remove(&q);
                    return Ok(());
                }
            },
        };
        let end = q + hl + len as u64;
        // Dropped from the cache while it was read: zeros, maybe. Next time.
        if !holds(&src.have(), &(q..end)) {
            return Ok(());
        }
        self.clusters += 1;
        let body = &body[..len];
        let tc = children(body).find(|c| c.0 == TIMECODE).map_or(0, |c| uint(c.1));
        let mut sent = Vec::new();
        let mut pgs_first: Vec<(u64, u64)> = Vec::new();
        // Held blocks whose run this cluster continues.
        let mut prev: HashMap<u64, Held> = HashMap::new();
        for h in std::mem::take(&mut self.held) {
            if h.run_end == q && !prev.contains_key(&h.track) {
                prev.insert(h.track, h);
            } else {
                self.held.push(h);
            }
        }
        for (id, data, whole) in children(body) {
            let Some(b) = block_of(id, data) else { continue };
            let Some(&kind) = self.subs.get(&b.track) else { continue };
            self.blocks += 1;
            let time = u64::try_from(tc as i64 + i64::from(b.rel)).unwrap_or(0);
            if kind == Kind::Text {
                sent.extend_from_slice(whole);
                continue;
            }
            if !pgs_first.iter().any(|f| f.0 == b.track) {
                pgs_first.push((b.track, time));
            }
            if let Some(p) = prev.remove(&b.track) {
                self.release(p, Some(time), out);
            }
            if b.duration {
                sent.extend_from_slice(whole);
            } else {
                let group = held_group(id, data);
                prev.insert(b.track, Held { track: b.track, time, cluster: tc, run_end: end, group });
            }
        }
        self.emit(tc, &sent, out);
        self.mark_done(q, end, pgs_first);
        self.add_known(end);
        for (_, h) in prev {
            self.hold(h, end, out);
        }
        Ok(())
    }

    fn mark_done(&mut self, q: u64, end: u64, pgs: Vec<(u64, u64)>) {
        self.done.insert(q, Done { end, pgs });
    }

    /// Holds a PGS block until the next one of its track is known: in a
    /// cluster already sent from `run_end` on, or one sent later.
    fn hold(&mut self, mut h: Held, run_end: u64, out: &mut Vec<u8>) {
        let mut p = run_end;
        loop {
            if let Some(d) = self.done.get(&p) {
                if let Some(&(_, t)) = d.pgs.iter().find(|f| f.0 == h.track) {
                    self.release(h, Some(t), out);
                    return;
                }
                p = d.end;
            } else if let Some(&e) = self.other.get(&p) {
                p = e;
            } else {
                break;
            }
        }
        h.run_end = p;
        self.held.push(h);
    }

    /// Sends a held PGS block, lasting until `until` (None: as it is).
    fn release(&mut self, h: Held, until: Option<u64>, out: &mut Vec<u8>) {
        let mut group = h.group;
        if let Some(t) = until {
            put_uint(&mut group, BLOCK_DURATION, t.saturating_sub(h.time));
        }
        let mut el = Vec::new();
        put_element(&mut el, BLOCK_GROUP, &group);
        self.emit(h.cluster, &el, out);
    }

    /// A cluster of the view: the original timecode (less the shift), so the
    /// blocks' own timecodes keep their meaning.
    fn emit(&self, tc: u64, elements: &[u8], out: &mut Vec<u8>) {
        if elements.is_empty() {
            return;
        }
        let Some(tc) = tc.checked_sub(self.shift) else { return }; // before the picture starts
        let mut body = Vec::with_capacity(elements.len() + 10);
        put_uint(&mut body, TIMECODE, tc);
        body.extend_from_slice(elements);
        put_element(out, CLUSTER, &body);
    }

    /// Looks for a cluster start in a part reached from no known cluster.
    fn search(&mut self, src: &mut dyn Source, r: Range<u64>) -> io::Result<()> {
        let from = self.searched.get(&r.start).copied().unwrap_or(r.start).max(r.start);
        if from >= r.end {
            return Ok(());
        }
        let to = r.end.min(from + SEARCH);
        let mut b = vec![0u8; (to - from) as usize];
        src.read_at(from, &mut b)?;
        let mut i = 0;
        while let Some(k) = b[i..].windows(4).position(|w| w == [0x1F, 0x43, 0xB6, 0x75]) {
            let at = i + k;
            if looks_like_cluster(&b[at..]) {
                self.add_known(from + at as u64);
                self.searched.remove(&r.start);
                return Ok(());
            }
            i = at + 1;
        }
        // Next time from near here (a start cut off at the end is looked at again).
        self.searched.insert(r.start, to.saturating_sub(32).max(from + 1));
        Ok(())
    }

    /// Whether every cluster from the first to the end has been sent.
    fn complete(&mut self) -> bool {
        loop {
            if self.chain >= self.end {
                return self.first_cluster.is_some();
            }
            if let Some(d) = self.done.get(&self.chain) {
                self.chain = d.end;
            } else if let Some(&e) = self.other.get(&self.chain) {
                self.chain = e;
            } else {
                return false;
            }
        }
    }
}

/// What a file's start says.
struct Head {
    /// The EBML header element.
    ebml: Vec<u8>,
    data: u64,
    end: u64,
    info: Option<Range<u64>>,
    tracks: Option<Range<u64>>,
    attachments: Option<Range<u64>>,
    cues: Option<Range<u64>>,
    first_cluster: Option<u64>,
    /// The walk over the top level reached the first cluster (or the end):
    /// nothing before it is missing from the list.
    walked: bool,
}

fn file_head(src: &mut dyn Source, have: &[Range<u64>]) -> io::Result<Got<Head>> {
    let len = src.len();
    let (id, size, hl) = match head_at(src, have, 0)? {
        Got::Yes(x) => x,
        Got::Later => return Ok(Got::Later),
        Got::Never => return Ok(Got::Never),
    };
    let Some(size) = size.filter(|&s| id == EBML && s <= 4096) else { return Ok(Got::Never) };
    let ebml_end = hl + size;
    let Some(ebml) = read(src, have, 0..ebml_end)? else { return Ok(Got::Later) };
    let doc = children(&ebml[hl as usize..]).find(|c| c.0 == DOC_TYPE).map(|c| trim_nul(c.1));
    if !matches!(doc, Some(b"matroska" | b"webm")) {
        return Ok(Got::Never);
    }
    let (id, size, hl) = match head_at(src, have, ebml_end)? {
        Got::Yes(x) => x,
        Got::Later => return Ok(Got::Later),
        Got::Never => return Ok(Got::Never),
    };
    if id != SEGMENT {
        return Ok(Got::Never);
    }
    let data = ebml_end + hl;
    let end = size.map_or(len, |s| data.saturating_add(s).min(len));
    let mut h = Head { ebml, data, end, info: None, tracks: None, attachments: None, cues: None, first_cluster: None, walked: false };
    let mut seek: HashMap<u32, u64> = HashMap::new();
    let mut q = data;
    loop {
        if q >= end {
            h.walked = true;
            break;
        }
        let (id, size, hl) = match head_at(src, have, q)? {
            Got::Yes(x) => x,
            Got::Later => break,
            Got::Never => {
                h.walked = true;
                break;
            }
        };
        if id == CLUSTER {
            h.first_cluster = Some(q);
            h.walked = true;
            break;
        }
        let Some(size) = size else {
            h.walked = true; // can't step over it
            break;
        };
        let r = q..q.saturating_add(hl).saturating_add(size);
        match id {
            SEEK_HEAD if size <= MAX_HEAD_PART => {
                if let Some(b) = read(src, have, r.clone())? {
                    for (id, entry, _) in children(&b[hl as usize..]) {
                        if id != SEEK {
                            continue;
                        }
                        let (mut what, mut pos) = (None, None);
                        for (id, v, _) in children(entry) {
                            match id {
                                SEEK_ID => what = u32::try_from(uint(v)).ok(),
                                SEEK_POSITION => pos = Some(data.saturating_add(uint(v))),
                                _ => {}
                            }
                        }
                        if let (Some(what), Some(pos)) = (what, pos) {
                            seek.entry(what).or_insert(pos);
                        }
                    }
                }
            }
            INFO => h.info = Some(r.clone()),
            TRACKS => h.tracks = Some(r.clone()),
            ATTACHMENTS => h.attachments = Some(r.clone()),
            CUES => h.cues = Some(r.clone()),
            _ => {}
        }
        q = r.end;
    }
    // What the SeekHead points at past the walk (Cues at the end, mostly).
    for id in [INFO, TRACKS, ATTACHMENTS, CUES] {
        let slot = match id {
            INFO => &mut h.info,
            TRACKS => &mut h.tracks,
            ATTACHMENTS => &mut h.attachments,
            _ => &mut h.cues,
        };
        if slot.is_some() {
            continue;
        }
        let Some(&pos) = seek.get(&id) else { continue };
        if let Got::Yes((got, Some(size), hl)) = head_at(src, have, pos)?
            && got == id
            && (id == ATTACHMENTS || size <= MAX_HEAD_PART)
        {
            *slot = Some(pos..pos.saturating_add(hl).saturating_add(size));
        }
    }
    Ok(Got::Yes(h))
}

struct TrackList {
    /// The subtitle tracks' TrackEntry elements, as they are.
    entries: Vec<u8>,
    subs: HashMap<u64, Kind>,
    /// Video and audio tracks.
    media: HashSet<u64>,
}

fn track_list(tracks: &[u8]) -> TrackList {
    let mut list = TrackList { entries: Vec::new(), subs: HashMap::new(), media: HashSet::new() };
    let Ok((_, _, hl)) = parse_head(tracks) else { return list };
    for (id, data, whole) in children(&tracks[hl..]) {
        if id != TRACK_ENTRY {
            continue; // CRC-32, Void
        }
        let (mut number, mut kind, mut codec) = (None, None, &[][..]);
        for (id, v, _) in children(data) {
            match id {
                TRACK_NUMBER => number = Some(uint(v)),
                TRACK_TYPE => kind = Some(uint(v)),
                CODEC_ID => codec = v,
                _ => {}
            }
        }
        let Some(n) = number else { continue };
        match kind {
            Some(0x11) => {
                list.entries.extend_from_slice(whole);
                list.subs.insert(n, if trim_nul(codec) == b"S_HDMV/PGS" { Kind::Pgs } else { Kind::Text });
            }
            Some(1 | 2) => {
                list.media.insert(n);
            }
            _ => {}
        }
    }
    list
}

/// The view's Attachments element: the fonts, picked as Veyra's scan picks
/// them (a MIME type with "font" in it, OpenType's, or a .ttf, .otf or .ttc
/// name), each with a MIME type FFmpeg knows; nothing else. None: no fonts.
fn font_attachments(attachments: &[u8]) -> Option<Vec<u8>> {
    let (_, _, hl) = parse_head(attachments).ok()?;
    let has = |b: &[u8], part: &[u8]| b.windows(part.len()).any(|w| w == part);
    let mut files = Vec::new();
    for (id, data, _) in children(&attachments[hl..]) {
        if id != ATTACHED_FILE {
            continue; // CRC-32, Void
        }
        let (mut name, mut mime) = (Vec::new(), None);
        for (id, v, _) in children(data) {
            match id {
                FILE_NAME => name = trim_nul(v).to_ascii_lowercase(),
                FILE_MIME_TYPE => mime = Some(trim_nul(v)),
                _ => {}
            }
        }
        // FFmpeg leaves out an attachment without a MIME type.
        let Some(mime) = mime else { continue };
        let ext = |e: &[u8]| name.ends_with(e);
        if !(has(mime, b"font") || mime == b"application/vnd.ms-opentype" || ext(b".ttf") || ext(b".otf") || ext(b".ttc")) {
            continue;
        }
        let typed: &[u8] = if FFMPEG_FONT_TYPES.iter().any(|t| mime.starts_with(t)) {
            mime
        } else if ext(b".otf") || has(mime, b"otf") || has(mime, b"opentype") {
            b"application/vnd.ms-opentype"
        } else {
            b"application/x-truetype-font"
        };
        let mut file = Vec::new();
        for (id, _, whole) in children(data) {
            if id == FILE_MIME_TYPE {
                put_element(&mut file, FILE_MIME_TYPE, typed);
            } else {
                file.extend_from_slice(whole);
            }
        }
        put_element(&mut files, ATTACHED_FILE, &file);
    }
    if files.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    put_element(&mut out, ATTACHMENTS, &files);
    Some(out)
}

fn has_duration(info: &[u8]) -> bool {
    parse_head(info).is_ok_and(|(_, _, hl)| children(&info[hl..]).any(|c| c.0 == DURATION))
}

/// The earliest video or audio timecode in the first cluster (from as much of
/// it as is here).
fn first_media_time(src: &mut dyn Source, have: &[Range<u64>], pos: u64, media: &HashSet<u64>) -> io::Result<u64> {
    let Some(end) = have_end(have, pos) else { return Ok(0) };
    let mut b = vec![0u8; (end - pos).min(1 << 20) as usize];
    src.read_at(pos, &mut b)?;
    let Ok((CLUSTER, _, hl)) = parse_head(&b) else { return Ok(0) };
    let (mut tc, mut first) = (0u64, None::<i64>);
    for (id, data, _) in children(&b[hl..]) {
        if id == TIMECODE {
            tc = uint(data);
        } else if let Some(blk) = block_of(id, data)
            && media.contains(&blk.track)
        {
            let t = tc as i64 + i64::from(blk.rel);
            first = Some(first.map_or(t, |f| f.min(t)));
        }
    }
    Ok(first.unwrap_or(0).max(0) as u64)
}

struct BlockHead {
    track: u64,
    rel: i16,
    /// It carries a BlockDuration.
    duration: bool,
}

/// A SimpleBlock's or BlockGroup's track, timecode and duration.
fn block_of(id: u32, data: &[u8]) -> Option<BlockHead> {
    match id {
        SIMPLE_BLOCK => block_head(data).map(|(track, rel, _)| BlockHead { track, rel, duration: false }),
        BLOCK_GROUP => {
            let mut head = None;
            let mut duration = false;
            for (id, v, _) in children(data) {
                match id {
                    BLOCK => head = block_head(v),
                    BLOCK_DURATION => duration = true,
                    _ => {}
                }
            }
            head.map(|(track, rel, _)| BlockHead { track, rel, duration })
        }
        _ => None,
    }
}

/// A block's start: (track number, timecode, where its flags byte is).
fn block_head(b: &[u8]) -> Option<(u64, i16, usize)> {
    let first = *b.first()?;
    let l = first.leading_zeros() as usize + 1;
    if l > 8 || b.len() < l + 3 {
        return None;
    }
    let mut v = u64::from(first) & (0xFF >> l);
    for &x in &b[1..l] {
        v = v << 8 | u64::from(x);
    }
    Some((v, i16::from_be_bytes([b[l], b[l + 1]]), l + 2))
}

/// A held PGS block's BlockGroup children: a SimpleBlock becomes a Block
/// (flags it has no place for cleared), a BlockGroup keeps its own.
fn held_group(id: u32, data: &[u8]) -> Vec<u8> {
    if id == BLOCK_GROUP {
        return data.to_vec();
    }
    let mut payload = data.to_vec();
    if let Some((_, _, flags)) = block_head(data) {
        payload[flags] &= 0x0E; // invisible + lacing; keyframe and discardable are SimpleBlock's
    }
    let mut out = Vec::new();
    put_element(&mut out, BLOCK, &payload);
    out
}

/// A cluster of unknown size: its data's length, up to the next top-level
/// element. Err(true): more data is needed; Err(false): broken.
fn unknown_end(body: &[u8]) -> Result<usize, bool> {
    let mut at = 0;
    loop {
        if at >= body.len() {
            return Err(true);
        }
        // The next element's ID alone says it (its size needn't be here yet).
        if TOP_LEVEL.contains(&parse_id(&body[at..])?.0) {
            return Ok(at);
        }
        let (_, size, hl) = parse_head(&body[at..])?;
        let size = usize::try_from(size.ok_or(false)?).map_err(|_| false)?;
        at = at.checked_add(hl + size).ok_or(false)?;
    }
}

/// A cluster start found by searching: the ID, a size, then a Timecode.
fn looks_like_cluster(b: &[u8]) -> bool {
    let Ok((CLUSTER, size, hl)) = parse_head(b) else { return false };
    if size.is_some_and(|s| s > MAX_CLUSTER * 4) {
        return false;
    }
    matches!(parse_head(&b[hl..]), Ok((TIMECODE, Some(1..=8), _)))
}

/// An element's header at `pos`: (id, size or None if unknown, header length).
fn head_at(src: &mut dyn Source, have: &[Range<u64>], pos: u64) -> io::Result<Got<(u32, Option<u64>, u64)>> {
    let Some(end) = have_end(have, pos) else { return Ok(Got::Later) };
    let n = (end - pos).min(12) as usize;
    let mut b = [0u8; 12];
    src.read_at(pos, &mut b[..n])?;
    Ok(match parse_head(&b[..n]) {
        Ok((id, size, hl)) => Got::Yes((id, size, hl as u64)),
        Err(true) if n < 12 => Got::Later,
        Err(_) => Got::Never,
    })
}

/// An element header at the start of `b`: (id, size or None if unknown,
/// header length). Err(true): `b` ends inside it; Err(false): not a header.
fn parse_head(b: &[u8]) -> Result<(u32, Option<u64>, usize), bool> {
    let (id, il) = parse_id(b)?;
    let sb = *b.get(il).ok_or(true)?;
    let sl = sb.leading_zeros() as usize + 1;
    if sl > 8 {
        return Err(false);
    }
    if b.len() < il + sl {
        return Err(true);
    }
    let mut v = u64::from(sb) & (0xFF >> sl);
    for &x in &b[il + 1..il + sl] {
        v = v << 8 | u64::from(x);
    }
    let unknown = v == (1u64 << (7 * sl)) - 1;
    Ok((id, (!unknown).then_some(v), il + sl))
}

/// An element ID at the start of `b`: (id with its length marker, length).
fn parse_id(b: &[u8]) -> Result<(u32, usize), bool> {
    let first = *b.first().ok_or(true)?;
    let il = first.leading_zeros() as usize + 1;
    if il > 4 {
        return Err(false);
    }
    if b.len() < il {
        return Err(true);
    }
    Ok((b[..il].iter().fold(0u32, |v, &x| v << 8 | u32::from(x)), il))
}

/// The child elements in a master element's data: (id, data, the whole
/// element). Stops at anything broken or cut off.
fn children(mut b: &[u8]) -> impl Iterator<Item = (u32, &[u8], &[u8])> {
    std::iter::from_fn(move || {
        let (id, size, hl) = parse_head(b).ok()?;
        let end = hl.checked_add(usize::try_from(size?).ok()?)?;
        if end > b.len() {
            return None;
        }
        let (whole, rest) = b.split_at(end);
        b = rest;
        Some((id, &whole[hl..], whole))
    })
}

fn uint(b: &[u8]) -> u64 {
    b.iter().take(8).fold(0, |v, &x| v << 8 | u64::from(x))
}

fn trim_nul(b: &[u8]) -> &[u8] {
    let n = b.iter().rposition(|&x| x != 0).map_or(0, |i| i + 1);
    &b[..n]
}

fn put_id(out: &mut Vec<u8>, id: u32) {
    let skip = (id.leading_zeros() / 8).min(3) as usize;
    out.extend_from_slice(&id.to_be_bytes()[skip..]);
}

fn put_size(out: &mut Vec<u8>, size: u64) {
    let mut len = 1;
    while len < 8 && size >= (1u64 << (7 * len)) - 1 {
        len += 1;
    }
    let v = size | (1u64 << (7 * len));
    out.extend_from_slice(&v.to_be_bytes()[8 - len..]);
}

fn put_element(out: &mut Vec<u8>, id: u32, data: &[u8]) {
    put_id(out, id);
    put_size(out, data.len() as u64);
    out.extend_from_slice(data);
}

fn put_uint(out: &mut Vec<u8>, id: u32, v: u64) {
    let skip = ((v.leading_zeros() / 8) as usize).min(7);
    put_element(out, id, &v.to_be_bytes()[skip..]);
}

/// A Void element `total` bytes long (at least 9).
fn put_void(out: &mut Vec<u8>, total: usize) {
    let data = total.saturating_sub(9);
    put_id(out, VOID);
    out.push(0x01);
    out.extend_from_slice(&(data as u64).to_be_bytes()[1..]);
    out.resize(out.len() + data, 0);
}

fn have_end(have: &[Range<u64>], pos: u64) -> Option<u64> {
    have.iter().find(|r| r.start <= pos && pos < r.end).map(|r| r.end)
}

fn holds(have: &[Range<u64>], r: &Range<u64>) -> bool {
    r.start >= r.end || have.iter().any(|h| h.start <= r.start && r.end <= h.end)
}

fn read(src: &mut dyn Source, have: &[Range<u64>], r: Range<u64>) -> io::Result<Option<Vec<u8>>> {
    if !holds(have, &r) {
        return Ok(None);
    }
    let mut b = vec![0u8; (r.end - r.start) as usize];
    src.read_at(r.start, &mut b)?;
    Ok(Some(b))
}

#[cfg(test)]
#[allow(clippy::single_range_in_vec_init)] // "have" lists of one part
mod tests {
    use super::*;

    /// A file in memory with the parts we "have": each `have()` call takes the
    /// next list, and the last one stays.
    struct Mem {
        data: Vec<u8>,
        haves: Vec<Vec<Range<u64>>>,
        /// Every list `have()` gave.
        given: Vec<Vec<Range<u64>>>,
    }

    impl Mem {
        fn new(data: &[u8], have: Vec<Range<u64>>) -> Mem {
            Mem { data: data.to_vec(), haves: vec![have], given: Vec::new() }
        }
        fn set(&mut self, have: Vec<Range<u64>>) {
            self.haves = vec![have];
        }
    }

    impl Source for Mem {
        fn len(&self) -> u64 {
            self.data.len() as u64
        }
        fn have(&mut self) -> Vec<Range<u64>> {
            let h = if self.haves.len() > 1 { self.haves.remove(0) } else { self.haves[0].clone() };
            self.given.push(h.clone());
            h
        }
        fn read_at(&mut self, pos: u64, buf: &mut [u8]) -> io::Result<()> {
            let r = pos..pos + buf.len() as u64;
            assert!(self.given.iter().any(|h| holds(h, &r)), "read of {r:?}, which it was never told we have");
            if holds(&self.haves[0], &r) {
                buf.copy_from_slice(&self.data[r.start as usize..r.end as usize]);
            } else {
                buf.fill(0); // dropped since: zeros on disk
            }
            Ok(())
        }
    }

    fn el(id: u32, data: &[u8]) -> Vec<u8> {
        let mut o = Vec::new();
        put_element(&mut o, id, data);
        o
    }

    /// An AttachedFile: name, MIME type (if any), data, UID.
    fn attached(name: &[u8], mime: Option<&[u8]>, data: &[u8]) -> Vec<u8> {
        let mut f = el(FILE_NAME, name);
        if let Some(m) = mime {
            f.extend(el(FILE_MIME_TYPE, m));
        }
        f.extend(el(0x465C, data));
        f.extend(u(0x46AE, 7));
        el(ATTACHED_FILE, &f)
    }

    fn u(id: u32, v: u64) -> Vec<u8> {
        let mut o = Vec::new();
        put_uint(&mut o, id, v);
        o
    }

    fn simple(track: u64, rel: i16, data: &[u8]) -> Vec<u8> {
        let mut p = vec![0x80 | track as u8];
        p.extend(rel.to_be_bytes());
        p.push(0x80);
        p.extend(data);
        el(SIMPLE_BLOCK, &p)
    }

    fn group(track: u64, rel: i16, duration: Option<u64>, data: &[u8]) -> Vec<u8> {
        let mut p = vec![0x80 | track as u8];
        p.extend(rel.to_be_bytes());
        p.push(0);
        p.extend(data);
        let mut g = el(BLOCK, &p);
        if let Some(d) = duration {
            g.extend(u(BLOCK_DURATION, d));
        }
        el(BLOCK_GROUP, &g)
    }

    fn track(n: u64, kind: u64, codec: &str) -> Vec<u8> {
        let mut t = u(TRACK_NUMBER, n);
        t.extend(u(TRACK_TYPE, kind));
        t.extend(el(CODEC_ID, codec.as_bytes()));
        el(TRACK_ENTRY, &t)
    }

    /// Tracks 1 video, 2 audio, 3 ASS, 4 PGS.
    fn tracks() -> Vec<u8> {
        [track(1, 1, "V_MPEG4/ISO/AVC"), track(2, 2, "A_AAC"), track(3, 0x11, "S_TEXT/ASS"), track(4, 0x11, "S_HDMV/PGS")].concat()
    }

    struct Built {
        bytes: Vec<u8>,
        /// Where each cluster is.
        clusters: Vec<Range<u64>>,
        /// Where the clusters end (Cues and the rest follow).
        tail: u64,
    }

    struct Opts {
        tracks: Vec<u8>,
        cues: bool,
        fonts: bool,
        unknown_sizes: bool,
        duration: bool,
    }

    fn opts() -> Opts {
        Opts { tracks: tracks(), cues: true, fonts: true, unknown_sizes: false, duration: true }
    }

    /// A Matroska file: SeekHead (Cues), Info, Tracks, Attachments, the
    /// clusters (timecode, elements), Cues. A video block starts each cluster.
    fn build(clusters: &[(u64, Vec<Vec<u8>>)], o: &Opts) -> Built {
        let ebml = el(EBML, &el(DOC_TYPE, b"matroska"));
        let mut info = u(0x2A_D7B1, 1_000_000);
        if o.duration {
            info.extend(el(DURATION, &60_000f32.to_be_bytes()));
        }
        let info = el(INFO, &info);
        let tracks = el(TRACKS, &o.tracks);
        let fonts = if o.fonts {
            el(ATTACHMENTS, &[attached(b"a.ttf", Some(b"font/ttf"), b"FONTDATA"), attached(b"cover.jpg", Some(b"image/jpeg"), b"JPEG")].concat())
        } else {
            Vec::new()
        };
        // Fixed size: the Cues position is filled in once known.
        let seek_head = |cues: u64| el(SEEK_HEAD, &el(SEEK, &[el(SEEK_ID, &CUES.to_be_bytes()), el(SEEK_POSITION, &cues.to_be_bytes())].concat()));
        let mut body = seek_head(0);
        body.extend(&info);
        body.extend(&tracks);
        body.extend(&fonts);
        let data_start = (ebml.len() + 12) as u64; // Segment ID + 8-byte size
        let mut at = Vec::new();
        for (tc, els) in clusters {
            let start = body.len() as u64;
            let mut c = u(TIMECODE, *tc);
            for e in els {
                c.extend(e);
            }
            if o.unknown_sizes {
                put_id(&mut body, CLUSTER);
                body.extend([0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
                body.extend(&c);
            } else {
                body.extend(el(CLUSTER, &c));
            }
            at.push(start..body.len() as u64);
        }
        let tail = body.len() as u64;
        if o.cues {
            let mut points = Vec::new();
            for ((tc, _), r) in clusters.iter().zip(&at) {
                let positions = el(CUE_TRACK_POSITIONS, &[u(0xF7, 1), u(CUE_CLUSTER_POSITION, r.start)].concat());
                points.extend(el(CUE_POINT, &[u(0xB3, *tc), positions].concat()));
            }
            let cues_at = body.len() as u64;
            body.extend(el(CUES, &points));
            let sh = seek_head(cues_at);
            body[..sh.len()].copy_from_slice(&sh);
        }
        let mut bytes = ebml;
        put_id(&mut bytes, SEGMENT);
        bytes.push(0x01);
        bytes.extend(&(body.len() as u64).to_be_bytes()[1..]);
        bytes.extend(&body);
        let clusters = at.into_iter().map(|r| r.start + data_start..r.end + data_start).collect();
        Built { bytes, clusters, tail: tail + data_start }
    }

    /// The view's top level, after its Segment header: (id, data).
    fn top(view: &[u8]) -> Vec<(u32, Vec<u8>)> {
        let (id, size, hl) = parse_head(view).unwrap();
        assert_eq!(id, EBML);
        let at = hl + size.unwrap() as usize;
        let (id, size, hl) = parse_head(&view[at..]).unwrap();
        assert_eq!((id, size), (SEGMENT, None), "a Segment of unknown size");
        let rest = &view[at + hl..];
        let out: Vec<(u32, Vec<u8>)> = children(rest).map(|(id, d, _)| (id, d.to_vec())).collect();
        let parsed: usize = children(rest).map(|c| c.2.len()).sum();
        assert_eq!(parsed, rest.len(), "the view is whole elements");
        out
    }

    /// The blocks in a view: (time, track, duration, data).
    fn blocks(view: &[u8]) -> Vec<(u64, u64, Option<u64>, Vec<u8>)> {
        let mut out = Vec::new();
        for (id, d) in top(view) {
            if id != CLUSTER {
                continue;
            }
            let tc = children(&d).find(|c| c.0 == TIMECODE).map(|c| uint(c.1)).expect("a timecode");
            for (id, data, _) in children(&d) {
                let (block, duration) = match id {
                    SIMPLE_BLOCK => (data.to_vec(), None),
                    BLOCK_GROUP => {
                        let b = children(data).find(|c| c.0 == BLOCK).map(|c| c.1.to_vec()).expect("a block");
                        (b, children(data).find(|c| c.0 == BLOCK_DURATION).map(|c| uint(c.1)))
                    }
                    _ => continue,
                };
                let (t, rel, f) = block_head(&block).unwrap();
                out.push(((tc as i64 + i64::from(rel)) as u64, t, duration, block[f + 1..].to_vec()));
            }
        }
        out
    }

    fn run(v: &mut View, src: &mut Mem, sent: &mut Vec<u8>) {
        let out = v.step(src, true).unwrap();
        sent.extend(out);
    }

    /// Five clusters, 5 s apart: video, audio, an ASS line each.
    fn episode() -> Vec<(u64, Vec<Vec<u8>>)> {
        (0..5u64)
            .map(|i| {
                let tc = i * 5000;
                (tc, vec![simple(1, 0, &[0xAA; 3000]), simple(2, 10, b"aac"), group(3, 500, Some(2000), format!("line {i}").as_bytes())])
            })
            .collect()
    }

    #[test]
    fn probe_says_which_files_it_can_view() {
        let f = build(&episode(), &opts());
        let all = vec![0..f.bytes.len() as u64];
        assert_eq!(probe(&mut Mem::new(&f.bytes, all.clone())).unwrap(), Some(2));
        assert_eq!(probe(&mut Mem::new(&f.bytes, vec![])).unwrap(), None, "nothing here yet");
        let no_subs = Opts { tracks: [track(1, 1, "V_AV1"), track(2, 2, "A_OPUS")].concat(), ..opts() };
        let f2 = build(&episode(), &no_subs);
        assert_eq!(probe(&mut Mem::new(&f2.bytes, vec![0..f2.bytes.len() as u64])).unwrap(), None);
        let f3 = build(&episode(), &Opts { duration: false, ..opts() });
        assert_eq!(probe(&mut Mem::new(&f3.bytes, vec![0..f3.bytes.len() as u64])).unwrap(), None, "Veyra skips a stream with no duration");
        let mp4 = b"\x00\x00\x00\x20ftypisom\x00\x00\x02\x00isomiso2avc1mp41".to_vec();
        assert_eq!(probe(&mut Mem::new(&mp4, vec![0..mp4.len() as u64])).unwrap(), None);
    }

    #[test]
    fn the_view_starts_with_the_header_and_only_the_subtitle_tracks() {
        let f = build(&episode(), &opts());
        let mut src = Mem::new(&f.bytes, vec![0..f.clusters[0].start]);
        let mut v = View::new();
        let out = v.step(&mut src, true).unwrap();
        let ebml_len = el(EBML, &el(DOC_TYPE, b"matroska")).len();
        assert_eq!(out[..ebml_len], f.bytes[..ebml_len], "the EBML header as it is");
        let top = top(&out);
        let ids: Vec<u32> = top.iter().map(|t| t.0).collect();
        assert_eq!(ids, [INFO, TRACKS, ATTACHMENTS, VOID, CLUSTER]);
        let entries: Vec<u64> = children(&top[1].1)
            .map(|(_, e, _)| children(e).find(|c| c.0 == TRACK_NUMBER).map(|c| uint(c.1)).unwrap())
            .collect();
        assert_eq!(entries, [3, 4], "subtitle tracks only");
        assert_eq!(top[2].1, attached(b"a.ttf", Some(b"application/x-truetype-font"), b"FONTDATA"), "the font, typed for FFmpeg; no cover");
        assert!(out.len() >= MIN_START, "big enough for FFmpeg's probe");
        assert!(blocks(&out).is_empty(), "an empty first cluster");
        assert!(!v.finished());
    }

    #[test]
    fn fonts_go_with_a_type_ffmpeg_knows_and_nothing_else_goes() {
        let file = |name: &[u8], mime: Option<&[u8]>| attached(name, mime, b"DATA");
        let given = [
            file(b"a.ttf", Some(b"font/ttf")),
            file(b"b.OTF", Some(b"font/otf")),
            file(b"c.ttf", Some(b"application/x-truetype-font")),
            file(b"d", Some(b"application/font-sfnt")),
            file(b"e.ttc", Some(b"application/octet-stream")),
            file(b"f", Some(b"application/vnd.ms-opentype")),
            file(b"cover.jpg", Some(b"image/jpeg")),
            file(b"notes.txt", Some(b"text/plain")),
            file(b"g.ttf", None),
            el(0xBF, &[0; 4]), // CRC-32
        ];
        let out = font_attachments(&el(ATTACHMENTS, &given.concat())).unwrap();
        let (id, _, hl) = parse_head(&out).unwrap();
        assert_eq!(id, ATTACHMENTS);
        let sent: Vec<Vec<u8>> = children(&out[hl..]).map(|(_, _, whole)| whole.to_vec()).collect();
        assert_eq!(
            sent,
            [
                file(b"a.ttf", Some(b"application/x-truetype-font")),
                file(b"b.OTF", Some(b"application/vnd.ms-opentype")),
                given[2].clone(),
                file(b"d", Some(b"application/x-truetype-font")),
                file(b"e.ttc", Some(b"application/x-truetype-font")),
                given[5].clone(),
            ]
        );
        assert_eq!(font_attachments(&el(ATTACHMENTS, &[given[6].clone(), given[7].clone()].concat())), None, "no fonts");
    }

    #[test]
    fn it_waits_for_the_fonts_while_patient() {
        let f = build(&episode(), &opts());
        let fonts_at = f.clusters[0].start - 10; // inside the attachments
        let mut src = Mem::new(&f.bytes, vec![0..fonts_at]);
        let mut v = View::new();
        assert!(v.step(&mut src, true).unwrap().is_empty(), "waits");
        let out = v.step(&mut src, false).unwrap();
        let ids: Vec<u32> = top(&out).iter().map(|t| t.0).collect();
        assert_eq!(ids, [INFO, TRACKS, VOID, CLUSTER], "then goes without them");
    }

    #[test]
    fn sends_the_subtitle_blocks_of_the_clusters_we_have_once() {
        let f = build(&episode(), &opts());
        let len = f.bytes.len() as u64;
        let c = &f.clusters;
        // The start and the end (prepare), the player at cluster 2 after a seek.
        let mut src = Mem::new(&f.bytes, vec![0..c[0].end, c[2].start - 7..c[2].end + 5, f.tail..len]);
        let (mut v, mut sent) = (View::new(), Vec::new());
        run(&mut v, &mut src, &mut sent);
        let got = blocks(&sent);
        assert_eq!(got.iter().map(|b| (b.0, b.1, b.2)).collect::<Vec<_>>(), [(500, 3, Some(2000)), (10_500, 3, Some(2000))]);
        assert_eq!(got[1].3, b"line 2", "the block as it is");
        // Nothing new: nothing sent.
        assert!(v.step(&mut src, true).unwrap().is_empty());
        // The player reads on: cluster 3, then the rest.
        src.set(vec![0..c[0].end, c[2].start..c[3].end, f.tail..len]);
        run(&mut v, &mut src, &mut sent);
        assert_eq!(blocks(&sent).len(), 3);
        assert!(!v.finished());
        src.set(vec![0..len]);
        run(&mut v, &mut src, &mut sent);
        let times: Vec<u64> = blocks(&sent).iter().map(|b| b.0).collect();
        assert_eq!(times, [500, 10_500, 15_500, 5_500, 20_500], "each line once, video and audio left out");
        assert!(v.finished(), "every cluster seen: the view ends");
        assert_eq!((v.clusters, v.blocks), (5, 5));
    }

    #[test]
    fn finds_clusters_without_cues() {
        let f = build(&episode(), &Opts { cues: false, ..opts() });
        let c = &f.clusters;
        let mut src = Mem::new(&f.bytes, vec![0..c[0].end, c[1].end + 3..c[4].end]);
        let (mut v, mut sent) = (View::new(), Vec::new());
        run(&mut v, &mut src, &mut sent);
        run(&mut v, &mut src, &mut sent);
        let times: Vec<u64> = blocks(&sent).iter().map(|b| b.0).collect();
        assert_eq!(times, [500, 15_500, 20_500], "cluster 3 found by searching, 4 by walking");
    }

    #[test]
    fn clusters_of_unknown_size_end_where_the_next_starts() {
        let f = build(&episode(), &Opts { unknown_sizes: true, ..opts() });
        let c = &f.clusters;
        let mut src = Mem::new(&f.bytes, vec![0..c[1].end + 4]);
        let (mut v, mut sent) = (View::new(), Vec::new());
        run(&mut v, &mut src, &mut sent);
        let times: Vec<u64> = blocks(&sent).iter().map(|b| b.0).collect();
        assert_eq!(times, [500, 5_500], "cluster 1 ends at cluster 2's ID, its size not here yet");
        src.set(vec![0..c[2].end - 1]);
        run(&mut v, &mut src, &mut sent);
        assert_eq!(blocks(&sent).len(), 2, "cluster 2 isn't known to be whole yet");
    }

    #[test]
    fn a_cluster_dropped_while_it_is_read_waits() {
        let f = build(&episode(), &opts());
        let len = f.bytes.len() as u64;
        let c = &f.clusters;
        let all = vec![0..len];
        let without_1 = vec![0..c[1].start, c[1].end..len];
        // have() at the start sees it all, then cluster 1 is trimmed.
        let mut src = Mem { data: f.bytes.clone(), haves: vec![all.clone(), all.clone(), without_1.clone()], given: Vec::new() };
        let (mut v, mut sent) = (View::new(), Vec::new());
        run(&mut v, &mut src, &mut sent);
        let times: Vec<u64> = blocks(&sent).iter().map(|b| b.0).collect();
        assert_eq!(times, [500, 10_500, 15_500, 20_500], "cluster 1 not sent");
        src.set(all);
        run(&mut v, &mut src, &mut sent);
        assert_eq!(blocks(&sent).last().map(|b| b.0), Some(5_500), "fetched again: sent");
        assert!(v.finished());
    }

    #[test]
    fn time_counts_from_the_first_video_or_audio_block() {
        let mut e = episode();
        for (tc, _) in &mut e {
            *tc += 120;
        }
        let f = build(&e, &opts());
        let (mut v, mut sent) = (View::new(), Vec::new());
        run(&mut v, &mut Mem::new(&f.bytes, vec![0..f.bytes.len() as u64]), &mut sent);
        assert_eq!(blocks(&sent)[0].0, 500, "120 ms before the first frame taken off, as Veyra's player does");
    }

    /// PGS: 1.0 s a picture, 3.0 s cleared, 12.0 s a picture, 13.5 s cleared.
    fn pgs_episode() -> Vec<(u64, Vec<Vec<u8>>)> {
        let mut e: Vec<(u64, Vec<Vec<u8>>)> = (0..5u64).map(|i| (i * 5000, vec![simple(1, 0, &[0xAA; 100])])).collect();
        e[0].1.push(simple(4, 1000, b"show A"));
        e[0].1.push(simple(4, 3000, b"clear"));
        e[2].1.push(simple(4, 2000, b"show B"));
        e[2].1.push(group(4, 3500, None, b"clear"));
        e
    }

    #[test]
    fn pgs_pictures_last_until_the_next_one() {
        let f = build(&pgs_episode(), &opts());
        let (mut v, mut sent) = (View::new(), Vec::new());
        run(&mut v, &mut Mem::new(&f.bytes, vec![0..f.bytes.len() as u64]), &mut sent);
        let mut got: Vec<(u64, Option<u64>, Vec<u8>)> = blocks(&sent).into_iter().map(|b| (b.0, b.2, b.3)).collect();
        got.sort();
        assert_eq!(
            got,
            [(1000, Some(2000), b"show A".to_vec()), (3000, Some(9000), b"clear".to_vec()), (12_000, Some(1500), b"show B".to_vec()), (13_500, None, b"clear".to_vec())],
            "the last one goes as it is once the whole file is seen"
        );
        assert!(v.finished());
    }

    #[test]
    fn pgs_pictures_fetched_out_of_order_still_end() {
        let f = build(&pgs_episode(), &opts());
        let len = f.bytes.len() as u64;
        let c = &f.clusters;
        // A seek to cluster 2 first: "show B" waits for the next picture.
        let mut src = Mem::new(&f.bytes, vec![0..c[0].start, c[2].start..c[2].end, f.tail..len]);
        let (mut v, mut sent) = (View::new(), Vec::new());
        run(&mut v, &mut src, &mut sent);
        let got: Vec<(u64, Option<u64>)> = blocks(&sent).iter().map(|b| (b.0, b.2)).collect();
        assert_eq!(got, [(12_000, Some(1500))], "its clear set is in the same cluster");
        // Then the start: "clear" at 3 s waits for cluster 1, then gets 12 s from cluster 2.
        src.set(vec![0..c[0].end, c[2].start..c[2].end, f.tail..len]);
        run(&mut v, &mut src, &mut sent);
        assert_eq!(blocks(&sent).len(), 2, "show A sent; the clear held at the end of what's here");
        src.set(vec![0..c[2].end, f.tail..len]);
        run(&mut v, &mut src, &mut sent);
        let mut got: Vec<(u64, Option<u64>)> = blocks(&sent).iter().map(|b| (b.0, b.2)).collect();
        got.sort();
        assert_eq!(got, [(1000, Some(2000)), (3000, Some(9000)), (12_000, Some(1500))], "the clear ends at the picture sent before");
    }

    #[test]
    fn element_encoding_round_trips() {
        for size in [0u64, 1, 126, 127, 128, 16_382, 16_383, 1 << 30, (1 << 56) - 2] {
            let mut b = Vec::new();
            put_id(&mut b, CLUSTER);
            put_size(&mut b, size);
            let (id, got, hl) = parse_head(&b).unwrap();
            assert_eq!((id, got, hl), (CLUSTER, Some(size), b.len()), "size {size}");
        }
        let mut v = Vec::new();
        put_void(&mut v, 100);
        assert_eq!(v.len(), 100);
        assert_eq!(parse_head(&v).unwrap(), (VOID, Some(91), 9));
        assert_eq!(parse_head(&[0x1F, 0x43]), Err(true), "cut off");
        assert_eq!(parse_head(&[0x00, 0x43]), Err(false), "not an element");
        assert_eq!(parse_head(&[0xEC, 0xFF]).unwrap().1, None, "unknown size");
    }
}
