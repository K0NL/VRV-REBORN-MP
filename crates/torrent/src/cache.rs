//! Stream mode's cache: how far ahead to fetch, and which pieces to drop to stay
//! under the size the user chose. Pure arithmetic on byte offsets in the
//! torrent, so it can be tested without one; `Engine::trim_stream` applies it.

use std::ops::Range;

/// The start and end of a file that stay while it plays: the player reads
/// both when it opens a file and when it seeks (headers, fonts, the seek
/// index). The same amounts as `Engine::prepare` waits for.
pub const HEAD: u64 = 8 << 20;
pub const TAIL: u64 = 4 << 20;

/// The least the window ahead of the player can be (rqbit's own default).
pub const MIN_WINDOW: u64 = 32 << 20;

/// How much a stream fetches ahead of where the player reads: about two
/// minutes at the file's average bitrate, at least `MIN_WINDOW`, at most half
/// the cache, so what is ahead never crowds out what was just played.
pub fn window(bytes_per_sec: u64, cap: u64) -> u64 {
    let w = bytes_per_sec.saturating_mul(120).max(MIN_WINDOW);
    w.min((cap / 2).max(MIN_WINDOW))
}

/// What the player was just shown and could go back to: a minute at the
/// file's bitrate, at least 16 MiB, at most an eighth of the cache.
pub fn behind(bytes_per_sec: u64, cap: u64) -> u64 {
    let floor = 16 << 20;
    bytes_per_sec.saturating_mul(60).clamp(floor, (cap / 8).max(floor))
}

/// A file's place in the torrent, as byte offsets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub offset: u64,
    pub len: u64,
}

impl Span {
    pub fn end(&self) -> u64 {
        self.offset + self.len
    }

    /// The file's start and end (see HEAD and TAIL).
    pub fn ends(&self) -> [Range<u64>; 2] {
        [self.offset..self.offset + HEAD.min(self.len), self.end() - TAIL.min(self.len)..self.end()]
    }
}

/// What the cache is doing now.
pub struct Now<'a> {
    pub piece_len: u64,
    pub total_len: u64,
    /// The pieces we have.
    pub have: &'a [u32],
    /// The most the cache holds, in bytes.
    pub cap: u64,
    /// The file playing.
    pub file: Span,
    /// Where the player is in it, in bytes from its start.
    pub playhead: u64,
    /// See `window` and `behind`.
    pub window: u64,
    pub behind: u64,
    /// The next episode in the same torrent, whose start and end were fetched
    /// so it opens at once.
    pub next: Option<Span>,
    /// Files that stay whole while this one plays: its subtitle files, which
    /// the player read from the disk when it opened.
    pub keep: &'a [Span],
}

/// The pieces to drop, worst first. First every piece of no file that plays
/// now or next, nor one kept with it (the episode before, once the player
/// moved on), whatever the cap. Then nothing while the cache is under `cap`;
/// over it, enough to get back to 90% of it, so it isn't trimmed again on
/// every new piece. Kept: the playing file's start and end, the next
/// episode's, the kept files, and from `behind` before the playhead to
/// `window` past it. Dropped first: what is furthest behind the playhead
/// (what was watched), then what is furthest ahead of it (where a seek went
/// before coming back). rqbit also keeps whatever an open stream still wants.
pub fn trim(now: &Now) -> Vec<u32> {
    let piece = |p: u32| {
        let start = p as u64 * now.piece_len;
        start..(start + now.piece_len).min(now.total_len)
    };
    let touches = |r: &Range<u64>, s: &Span| s.offset < r.end && r.start < s.end();
    let belongs = |r: &Range<u64>| {
        touches(r, &now.file) || now.next.as_ref().is_some_and(|n| touches(r, n)) || now.keep.iter().any(|k| touches(r, k))
    };
    let (mut drop, rest): (Vec<u32>, Vec<u32>) = now.have.iter().partition(|&&p| !belongs(&piece(p)));
    let have: u64 = rest.iter().map(|&p| piece(p).end - piece(p).start).sum();
    if have <= now.cap {
        return drop;
    }
    let target = now.cap - now.cap / 10;

    let at = now.file.offset + now.playhead.min(now.file.len);
    let mut keep: Vec<Range<u64>> = now.file.ends().into();
    if let Some(n) = now.next {
        keep.extend(n.ends());
    }
    keep.extend(now.keep.iter().map(|k| k.offset..k.end()));
    keep.push(at.saturating_sub(now.behind).max(now.file.offset)..(at + now.window).min(now.file.end()));

    // (ahead of the playhead, distance from it, piece, bytes)
    let mut out: Vec<(bool, u64, u32, u64)> = rest
        .iter()
        .filter_map(|&p| {
            let r = piece(p);
            if keep.iter().any(|k| k.start < r.end && r.start < k.end) {
                return None;
            }
            let (ahead, distance) = if r.end <= at { (false, at - r.end) } else { (true, r.start.saturating_sub(at)) };
            Some((ahead, distance, p, r.end - r.start))
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));

    let mut left = have;
    for (_, _, p, bytes) in out {
        if left <= target {
            break;
        }
        drop.push(p);
        left -= bytes;
    }
    drop
}

/// The pieces of the torrent outside `file`: when a stream moves on to the
/// next episode, the one before goes.
pub fn outside(have: &[u32], piece_len: u64, total_len: u64, file: Span) -> Vec<u32> {
    have.iter()
        .copied()
        .filter(|&p| {
            let start = p as u64 * piece_len;
            let end = (start + piece_len).min(total_len);
            end <= file.offset || start >= file.end()
        })
        .collect()
}

/// Byte ranges of a file as fractions of it (for the seek bar), with gaps
/// under 0.2% of the file closed, so a long list of pieces makes few bars.
pub fn fractions(ranges: &[Range<u64>], len: u64) -> Vec<(f32, f32)> {
    if len == 0 {
        return Vec::new();
    }
    let gap = len / 500;
    let mut out: Vec<Range<u64>> = Vec::new();
    for r in ranges {
        match out.last_mut() {
            Some(last) if r.start <= last.end + gap => last.end = last.end.max(r.end),
            _ => out.push(r.clone()),
        }
    }
    out.iter()
        .map(|r| ((r.start as f64 / len as f64) as f32, (r.end.min(len) as f64 / len as f64) as f32))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: u64 = 1 << 20;

    // A 100-piece file of 1 MiB pieces, the whole torrent.
    fn now(have: &[u32], cap: u64, playhead: u64) -> Now<'_> {
        Now {
            piece_len: MIB,
            total_len: 100 * MIB,
            have,
            cap,
            file: Span { offset: 0, len: 100 * MIB },
            playhead,
            window: 10 * MIB,
            behind: 5 * MIB,
            next: None,
            keep: &[],
        }
    }

    #[test]
    fn window_is_two_minutes_within_bounds() {
        // 10 Mbit/s for two minutes is 150 MB.
        assert_eq!(window(1_250_000, 4 << 30), 150_000_000);
        // A low bitrate still gets rqbit's 32 MiB.
        assert_eq!(window(100_000, 4 << 30), MIN_WINDOW);
        // A remux under a small cache: half the cache.
        assert_eq!(window(10_000_000, 1 << 30), 512 * MIB);
        // Unknown bitrate (0): the minimum.
        assert_eq!(window(0, 4 << 30), MIN_WINDOW);
    }

    #[test]
    fn behind_is_a_minute_within_bounds() {
        assert_eq!(behind(1_250_000, 4 << 30), 75_000_000);
        assert_eq!(behind(0, 4 << 30), 16 * MIB);
        assert_eq!(behind(10_000_000, 1 << 30), 128 * MIB);
    }

    #[test]
    fn under_the_cap_nothing_goes() {
        let have: Vec<u32> = (0..50).collect();
        assert!(trim(&now(&have, 50 * MIB, 25 * MIB)).is_empty());
    }

    #[test]
    fn over_the_cap_the_furthest_behind_goes_first_down_to_ninety_percent() {
        // Had 20..60, playing at 50 MiB, cap 30 MiB: 40 MiB to get to 27.
        let have: Vec<u32> = (20..60).collect();
        let drop = trim(&now(&have, 30 * MIB, 50 * MIB));
        assert_eq!(drop.len(), 13);
        // From piece 20 up, never into the minute behind (45..50) or the window.
        let expect: Vec<u32> = (20..33).collect();
        assert_eq!(drop, expect);
    }

    #[test]
    fn then_the_furthest_ahead() {
        // Had 40..50 (around the playhead) and 80..99 (where a seek went),
        // playing at 45 MiB: what was ahead goes, from the far end back.
        let mut have: Vec<u32> = (40..50).collect();
        have.extend(80..96);
        let drop = trim(&now(&have, 20 * MIB, 45 * MIB));
        // 26 MiB had, down to 18: 8 pieces.
        assert_eq!(drop, (88..96).rev().collect::<Vec<u32>>());
    }

    #[test]
    fn the_ends_and_the_next_episode_stay() {
        // Two files: the episode playing (0..50 MiB) and the next (50..100).
        let have: Vec<u32> = (0..100).collect();
        let n = Now {
            file: Span { offset: 0, len: 50 * MIB },
            next: Some(Span { offset: 50 * MIB, len: 50 * MIB }),
            ..now(&have, 10 * MIB, 30 * MIB)
        };
        let drop = trim(&n);
        let kept: Vec<u32> = (0..100).filter(|p| !drop.contains(p)).collect();
        // Its start (8) and end (4), the next one's start and end, and 25..40.
        let mut expect: Vec<u32> = (0..8).collect();
        expect.extend(25..40);
        expect.extend(46..58);
        expect.extend(96..100);
        assert_eq!(kept, expect);
    }

    #[test]
    fn the_episode_before_goes_whatever_the_cap() {
        // A batch: the episode before (0..30 MiB), its subtitles (30..31), the
        // one playing (31..71), its subtitles (71..72) and the next (72..100).
        let have: Vec<u32> = (0..100).collect();
        let subs = [Span { offset: 71 * MIB, len: MIB }];
        let n = Now {
            file: Span { offset: 31 * MIB, len: 40 * MIB },
            next: Some(Span { offset: 72 * MIB, len: 28 * MIB }),
            keep: &subs,
            ..now(&have, 1000 * MIB, 40 * MIB)
        };
        // Under the cap: only the episode before and its subtitles go.
        assert_eq!(trim(&n), (0..31).collect::<Vec<u32>>());
        // Without a next episode, that goes too; the kept subtitles stay.
        let n = Now { next: None, ..n };
        let mut expect: Vec<u32> = (0..31).collect();
        expect.extend(72..100);
        assert_eq!(trim(&n), expect);
    }

    #[test]
    fn kept_files_stay_over_the_cap() {
        // The playing file is 0..90 MiB, its subtitles 90..92: over a small
        // cap, the subtitles stay like the file's start and end.
        let have: Vec<u32> = (0..92).collect();
        let subs = [Span { offset: 90 * MIB, len: 2 * MIB }];
        let n = Now { file: Span { offset: 0, len: 90 * MIB }, keep: &subs, ..now(&have, 20 * MIB, 50 * MIB) };
        let drop = trim(&n);
        assert!(!drop.contains(&90) && !drop.contains(&91), "{drop:?}");
        assert!(drop.contains(&20) && !drop.contains(&0) && !drop.contains(&89), "{drop:?}");
    }

    #[test]
    fn a_short_last_piece_counts_its_own_size() {
        // 20.5 MiB: the last piece is half a MiB, so all of it is 20.5 MiB, not 21.
        let have: Vec<u32> = (0..21).collect();
        let len = 41 * MIB / 2;
        let n = Now { total_len: len, file: Span { offset: 0, len }, ..now(&have, len, 15 * MIB) };
        assert!(trim(&n).is_empty());
        // Under 20.5, it trims towards 18: only 8 and 9 are outside the start
        // (0..8), the end (16.5..) and the minute behind the playhead (10..).
        let n = Now { cap: 20 * MIB, ..n };
        assert_eq!(trim(&n), vec![8, 9]);
    }

    #[test]
    fn outside_is_what_isnt_the_file() {
        let have: Vec<u32> = (0..10).collect();
        // The file starts half way into piece 3 and ends half way into piece 6.
        let f = Span { offset: 3 * MIB + MIB / 2, len: 3 * MIB };
        assert_eq!(outside(&have, MIB, 10 * MIB, f), vec![0, 1, 2, 7, 8, 9]);
    }

    #[test]
    fn fractions_merge_small_gaps() {
        let len = 1000 * MIB;
        let ranges = vec![0..10 * MIB, 10 * MIB + 1..20 * MIB, 500 * MIB..600 * MIB];
        assert_eq!(fractions(&ranges, len), vec![(0.0, 0.02), (0.5, 0.6)]);
        assert!(fractions(&ranges, 0).is_empty());
    }
}
