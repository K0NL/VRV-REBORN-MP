//! What the encoder gives, written as fragmented MP4: a start that says what
//! the track is, then one fragment a part.

/// H.265 or H.264, as its headers describe it.
#[derive(Clone, Debug)]
pub struct Track {
    pub hevc: bool,
    pub width: u32,
    pub height: u32,
    /// The shape it's shown in, 0 when its pixels are square.
    pub aspect: f64,
    pub hdr: bool,
    /// Ticks a second.
    pub scale: u32,
    /// VPS, SPS and PPS (or SPS and PPS), without start codes.
    pub sets: Vec<Vec<u8>>,
}

pub struct Sample {
    pub data: Vec<u8>,
    /// Ticks.
    pub at: u64,
    pub key: bool,
}

/// The pieces (NAL units) between start codes.
pub fn units(b: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= b.len() {
        if b[i] == 0 && b[i + 1] == 0 && b[i + 2] == 1 {
            starts.push(i);
            i += 3;
        } else {
            i += 1;
        }
    }
    let end = |n: usize| {
        let mut e = starts.get(n + 1).copied().unwrap_or(b.len());
        // Zeros before the next start code aren't part of it.
        while e > starts[n] + 3 && b[e - 1] == 0 {
            e -= 1;
        }
        e
    };
    (0..starts.len()).map(|n| &b[starts[n] + 3..end(n)]).filter(|u| !u.is_empty()).collect()
}

fn kind(hevc: bool, unit: &[u8]) -> u8 {
    if hevc { unit[0] >> 1 & 0x3F } else { unit[0] & 0x1F }
}

/// VPS, SPS, PPS: they're in the start, not among the pictures.
fn is_set(hevc: bool, unit: &[u8]) -> bool {
    let k = kind(hevc, unit);
    if hevc { (32..=34).contains(&k) } else { matches!(k, 7 | 8) }
}

/// A picture as MP4 has it: each piece behind its length.
pub fn picture(hevc: bool, b: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(b.len() + 16);
    // 35 and 9: "a new picture begins", which MP4 says by itself.
    let marker = if hevc { 35 } else { 9 };
    for u in units(b).into_iter().filter(|u| !is_set(hevc, u) && kind(hevc, u) != marker) {
        v.extend((u.len() as u32).to_be_bytes());
        v.extend(u);
    }
    v
}

pub fn sets(hevc: bool, headers: &[u8]) -> Vec<Vec<u8>> {
    units(headers).into_iter().filter(|u| is_set(hevc, u)).map(<[u8]>::to_vec).collect()
}

/// Without the 3s that keep start codes out of the data.
fn plain(unit: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(unit.len());
    let mut zeros = 0;
    for &b in unit {
        if zeros >= 2 && b == 3 {
            zeros = 0;
            continue;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        v.push(b);
    }
    v
}

fn boxed(name: &[u8; 4], parts: &[&[u8]]) -> Vec<u8> {
    let size = 8 + parts.iter().map(|p| p.len()).sum::<usize>();
    let mut v = Vec::with_capacity(size);
    v.extend((size as u32).to_be_bytes());
    v.extend(name);
    parts.iter().for_each(|p| v.extend(*p));
    v
}

fn numbers(v: &[u32]) -> Vec<u8> {
    v.iter().flat_map(|n| n.to_be_bytes()).collect()
}

const UPRIGHT: [u32; 9] = [1 << 16, 0, 0, 0, 1 << 16, 0, 0, 0, 1 << 30];

impl Track {
    /// "hvc1.2.4.L153.B0" or "avc1.640034".
    pub fn codec(&self) -> String {
        let Some(sps) = self.sps() else { return String::new() };
        if !self.hevc {
            return format!("avc1.{:02x}{:02x}{:02x}", sps[1], sps[2], sps[3]);
        }
        // The profile, tier and level: from the 4th byte on, 12 of them.
        let p = &sps[3..15];
        let space = ["", "A", "B", "C"][(p[0] >> 6) as usize];
        let fits = u32::from_be_bytes([p[1], p[2], p[3], p[4]]).reverse_bits();
        let mut s = format!("hvc1.{space}{}.{fits:X}.{}{}", p[0] & 31, if p[0] & 32 != 0 { 'H' } else { 'L' }, p[11]);
        let last = p[5..11].iter().rposition(|b| *b != 0).map_or(0, |i| i + 1);
        p[5..5 + last].iter().for_each(|b| s += &format!(".{b:X}"));
        s
    }

    /// The picture's description, readable; None: the headers are broken.
    fn sps(&self) -> Option<Vec<u8>> {
        let (wanted, least) = if self.hevc { (33, 15) } else { (7, 4) };
        self.sets.iter().find(|u| kind(self.hevc, u) == wanted).map(|u| plain(u)).filter(|u| u.len() >= least)
    }

    fn description(&self) -> Option<Vec<u8>> {
        let sps = self.sps()?;
        let listed = |u: &Vec<u8>| [&(u.len() as u16).to_be_bytes()[..], u].concat();
        if !self.hevc {
            let of = |k: u8| self.sets.iter().filter(move |u| kind(false, u) == k).collect::<Vec<_>>();
            let (s, p) = (of(7), of(8));
            let mut v = vec![1, sps[1], sps[2], sps[3], 0xFF, 0xE0 | s.len() as u8];
            s.iter().for_each(|u| v.extend(listed(u)));
            v.push(p.len() as u8);
            p.iter().for_each(|u| v.extend(listed(u)));
            // High profile: 4:2:0, 8 bits, nothing more.
            v.extend([0xFD, 0xF8, 0xF8, 0]);
            return Some(boxed(b"avcC", &[&v]));
        }
        let deep = 0xF8 | 2;
        let mut v = vec![1];
        v.extend(&sps[3..15]);
        v.extend([0xF0, 0, 0xFC, 0xFC | 1, deep, deep, 0, 0, 0b0000_1111, 3]);
        for k in 32..=34u8 {
            let all: Vec<_> = self.sets.iter().filter(|u| kind(true, u) == k).collect();
            v.push(0x80 | k);
            v.extend((all.len() as u16).to_be_bytes());
            all.iter().for_each(|u| v.extend(listed(u)));
        }
        Some(boxed(b"hvcC", &[&v]))
    }

    /// The start of the stream. None: the encoder's headers aren't whole.
    pub fn start(&self) -> Option<Vec<u8>> {
        let (w, h) = (self.width, self.height);
        let [primaries, curve, matrix] = if self.hdr { [9u16, 16, 9] } else { [1, 1, 1] };
        let colour = boxed(b"colr", &[b"nclx", &primaries.to_be_bytes(), &curve.to_be_bytes(), &matrix.to_be_bytes(), &[0]]);
        // How wide a pixel is, in thousandths of its height.
        let wide = if self.aspect > 0.0 { (self.aspect * h as f64 / w as f64 * 1000.0).round() as u32 } else { 1000 };
        let wide = if (990..=1010).contains(&wide) { 1000 } else { wide };
        let shape = boxed(b"pasp", &[&numbers(&[wide, 1000])]);
        let entry = boxed(
            if self.hevc { b"hvc1" } else { b"avc1" },
            &[&[0; 6], &[0, 1], &[0; 16], &(w as u16).to_be_bytes(), &(h as u16).to_be_bytes(), &numbers(&[72 << 16, 72 << 16, 0]), &[0, 1], &[0; 32], &[0, 24, 0xFF, 0xFF], &self.description()?, &colour, &shape],
        );
        let table = boxed(
            b"stbl",
            &[
                &boxed(b"stsd", &[&numbers(&[0, 1]), &entry]),
                &boxed(b"stts", &[&numbers(&[0, 0])]),
                &boxed(b"stsc", &[&numbers(&[0, 0])]),
                &boxed(b"stsz", &[&numbers(&[0, 0, 0])]),
                &boxed(b"stco", &[&numbers(&[0, 0])]),
            ],
        );
        let here = boxed(b"dinf", &[&boxed(b"dref", &[&numbers(&[0, 1]), &boxed(b"url ", &[&numbers(&[1])])])]);
        let media = boxed(b"minf", &[&boxed(b"vmhd", &[&numbers(&[1, 0, 0])]), &here, &table]);
        let shown = (w as u64 * wide as u64 / 1000) as u32;
        let track = boxed(
            b"trak",
            &[
                &boxed(b"tkhd", &[&numbers(&[7, 0, 0, 1, 0, 0, 0, 0, 0, 0]), &numbers(&UPRIGHT), &numbers(&[shown << 16, h << 16])]),
                &boxed(b"mdia", &[&boxed(b"mdhd", &[&numbers(&[0, 0, 0, self.scale, 0, 0x55C4_0000])]), &boxed(b"hdlr", &[&numbers(&[0, 0]), b"vide", &[0; 12], b"Video\0"]), &media]),
            ],
        );
        let more = boxed(b"mvex", &[&boxed(b"trex", &[&numbers(&[0, 1, 1, 0, 0, 0])])]);
        let film = boxed(b"mvhd", &[&numbers(&[0, 0, 0, 1000, 0, 1 << 16, 1 << 24, 0, 0]), &numbers(&UPRIGHT), &[0; 24], &numbers(&[2])]);
        Some([boxed(b"ftyp", &[b"iso6\0\0\0\0iso5iso6mp41"]), boxed(b"moov", &[&film, &track, &more])].concat())
    }
}

/// A fragment: `number` counts from 1, `end` is when its last picture ends.
pub fn fragment(number: u32, samples: &[Sample], end: u64) -> Vec<u8> {
    let Some(first) = samples.first() else { return Vec::new() };
    let mut run = numbers(&[0x0100_0701, samples.len() as u32, 0]);
    for (i, s) in samples.iter().enumerate() {
        let next = samples.get(i + 1).map_or(end, |n| n.at);
        run.extend(numbers(&[next.saturating_sub(s.at) as u32, s.data.len() as u32, if s.key { 0x0200_0000 } else { 0x0101_0000 }]));
    }
    let time = [&numbers(&[1 << 24])[..], &first.at.to_be_bytes()].concat();
    let head = |run: &[u8]| boxed(b"moof", &[&boxed(b"mfhd", &[&numbers(&[0, number])]), &boxed(b"traf", &[&boxed(b"tfhd", &[&numbers(&[0x02_0000, 1])]), &boxed(b"tfdt", &[&time]), &boxed(b"trun", &[run])])]);
    // Where the pictures begin, counted from the fragment's start.
    let size = head(&run).len() as u32 + 8;
    run[8..12].copy_from_slice(&size.to_be_bytes());
    let mut v = head(&run);
    let all: usize = samples.iter().map(|s| s.data.len()).sum();
    v.reserve(all + 8);
    v.extend((all as u32 + 8).to_be_bytes());
    v.extend(b"mdat");
    samples.iter().for_each(|s| v.extend(&s.data));
    v
}

/// A word to whoever reads the stream, where players see an empty box.
pub fn word(text: &str) -> Vec<u8> {
    boxed(b"free", &[b"vrv ", text.as_bytes()])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// NVENC's headers for 2560x1440, H.265 Main 10, level 5.1.
    fn headers() -> Vec<u8> {
        let vps = [0x40, 0x01, 0x0c, 0x01, 0xff, 0xff, 0x02, 0x20, 0x00, 0x00, 0x03, 0x00, 0x90, 0x00, 0x00, 0x03, 0x00, 0x00, 0x03, 0x00, 0x99];
        let sps = [0x42, 0x01, 0x01, 0x02, 0x20, 0x00, 0x00, 0x03, 0x00, 0x90, 0x00, 0x00, 0x03, 0x00, 0x00, 0x03, 0x00, 0x99, 0xa0, 0x01];
        let pps = [0x44, 0x01, 0xc0, 0x73];
        [&[0, 0, 0, 1][..], &vps, &[0, 0, 0, 1], &sps, &[0, 0, 1], &pps].concat()
    }

    fn track() -> Track {
        Track { hevc: true, width: 2560, height: 1440, aspect: 0.0, hdr: false, scale: 120_000, sets: sets(true, &headers()) }
    }

    #[test]
    fn pieces_between_start_codes() {
        let b = [0, 0, 0, 1, 0x40, 1, 9, 0, 0, 1, 0x26, 1, 7, 7, 0, 0, 0, 1, 0x46, 1, 0x50];
        assert_eq!(units(&b), [&[0x40, 1, 9][..], &[0x26, 1, 7, 7], &[0x46, 1, 0x50]]);
        // Its headers and the marker (35) stay out of the picture.
        assert_eq!(picture(true, &b), [0, 0, 0, 4, 0x26, 1, 7, 7]);
        assert!(units(&[1, 2, 3]).is_empty());
        assert_eq!(plain(&[1, 0, 0, 3, 1, 0, 0, 3, 0]), [1, 0, 0, 1, 0, 0, 0]);
    }

    #[test]
    fn what_players_are_told() {
        let t = track();
        assert_eq!(t.sets.len(), 3);
        assert_eq!(t.codec(), "hvc1.2.4.L153.90");
        let s = t.start().unwrap();
        let has = |x: &[u8]| s.windows(x.len()).any(|w| w == x);
        assert!(has(b"hvc1") && has(b"hvcC") && has(b"nclx\0\x01\0\x01\0\x01") && has(&120_000u32.to_be_bytes()));
        assert_eq!(u32::from_be_bytes(s[..4].try_into().unwrap()) as usize + u32::from_be_bytes(s[28..32].try_into().unwrap()) as usize, s.len());
        let h264 = Track { hevc: false, sets: sets(false, &[0, 0, 1, 0x67, 0x64, 0, 0x34, 0xAC, 0, 0, 1, 0x68, 0xEE, 0x3C]), ..track() };
        assert_eq!(h264.codec(), "avc1.640034");
        assert!(h264.start().is_some());
        assert!(Track { sets: Vec::new(), ..track() }.start().is_none());
    }

    #[test]
    fn a_fragment_holds_its_pictures() {
        let s = |at, n, key| Sample { data: vec![n; 3], at, key };
        let f = fragment(8, &[s(1001, 5, true), s(2002, 6, false)], 3003);
        let word = |i: usize| u32::from_be_bytes(f[i..i + 4].try_into().unwrap());
        let moof = word(0) as usize;
        assert_eq!((word(moof) as usize, &f[moof + 4..moof + 8], &f[moof + 8..]), (14, &b"mdat"[..], &[5, 5, 5, 6, 6, 6][..]));
        // Its number, where it begins, and where its pictures are.
        assert_eq!(word(8 + 12), 8);
        let run = f.windows(4).position(|w| w == b"trun").unwrap() + 4;
        assert_eq!((word(run + 4), word(run + 8) as usize, word(run + 12), word(run + 16), word(run + 24)), (2, moof + 8, 1001, 3, 1001));
        assert!(fragment(1, &[], 0).is_empty());
        assert_eq!(word_of(&super::word("go 7")), "vrv go 7");
    }

    fn word_of(b: &[u8]) -> String {
        String::from_utf8_lossy(&b[8..]).into()
    }
}
