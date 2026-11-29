//! Which chapters are the opening, ending and next-episode preview, so the
//! player can offer "Skip opening" / "Skip ending" and "Up next".
//!
//! Named chapters (most releases): OP / Opening, ED / Ending / Credits /
//! Outro, Preview / PV / Next Episode Preview. "Intro" is the opening only
//! when no OP chapter exists (with one, it is the cold open before it).
//! Unnamed chapters ("Chapter 01"): a 75-100 s chapter in the first third is
//! taken as the opening, one in the last third as the ending (anime OP/ED
//! songs run about 90 s). Anything else, like an epilogue or a post-credits
//! scene, is never skipped.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Opening,
    Ending,
    Preview,
    Other,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Chapter {
    pub start: f64,
    pub end: f64,
    pub title: String,
    pub kind: Kind,
}

fn words(title: &str) -> Vec<String> {
    title.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(String::from).collect()
}

fn named_kind(title: &str) -> Option<Kind> {
    let w = words(title);
    let has = |k: &str| w.iter().any(|x| x == k);
    let joined = w.join(" ");
    if has("op") || has("opening") || joined.starts_with("opening") {
        Some(Kind::Opening)
    } else if has("ed") || has("ending") || has("credits") || has("outro") || joined == "end credits" {
        Some(Kind::Ending)
    } else if has("preview") || has("pv") || joined.starts_with("next episode") || joined == "next time" {
        Some(Kind::Preview)
    } else {
        None
    }
}

/// A title like "Chapter 01", "Chapter 3" or an empty one: says nothing.
fn generic(title: &str) -> bool {
    let w = words(title);
    w.is_empty() || (w.len() <= 2 && w[0] == "chapter") || w.iter().all(|x| x.chars().all(|c| c.is_ascii_digit()))
        || title.chars().all(|c| c.is_ascii_digit() || c == ':' || c == '.')
}

/// Classifies a file's chapters (start/end seconds, title).
pub fn classify(raw: &[(f64, f64, String)], duration: f64) -> Vec<Chapter> {
    let dur = if duration > 0.0 { duration } else { raw.last().map(|c| c.1).unwrap_or(0.0) };
    // Many files only mark where chapters start (no end, or an end past the
    // next start): a chapter ends where the next one begins, the last at the end.
    let mut out: Vec<Chapter> = raw
        .iter()
        .enumerate()
        .map(|(i, (s, e, t))| {
            let next = raw.get(i + 1).map(|n| n.0).unwrap_or(dur.max(*s));
            let end = if *e > *s && *e <= next { *e } else { next };
            Chapter { start: *s, end, title: t.clone(), kind: named_kind(t).unwrap_or(Kind::Other) }
        })
        .collect();
    let has_op = out.iter().any(|c| c.kind == Kind::Opening);
    if !has_op {
        // "Intro" stands for the opening when there is no OP chapter.
        if let Some(c) = out.iter_mut().find(|c| words(&c.title).iter().any(|w| w == "intro")) {
            c.kind = Kind::Opening;
        }
    }
    // Unnamed chapters: go by length and position.
    if dur > 0.0 && !out.is_empty() && out.iter().all(|c| generic(&c.title)) {
        let song = |c: &Chapter| (75.0..=100.0).contains(&(c.end - c.start));
        if let Some(c) = out.iter_mut().find(|c| song(c) && c.start < dur / 3.0) {
            c.kind = Kind::Opening;
        }
        if let Some(c) = out.iter_mut().rev().find(|c| c.kind == Kind::Other && song(c) && c.start > dur * 2.0 / 3.0) {
            c.kind = Kind::Ending;
        }
    }
    out
}

/// What skipping from inside chapter `i` should do.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Skip {
    /// Seek to this time.
    To(f64),
    /// Nothing worth watching is left: go to the next episode.
    NextEpisode,
}

pub fn skip_from(chapters: &[Chapter], i: usize) -> Option<Skip> {
    let c = chapters.get(i)?;
    match c.kind {
        Kind::Other => None,
        Kind::Opening => Some(Skip::To(c.end)),
        Kind::Ending | Kind::Preview => {
            // After the ending only a preview (or nothing) left: the episode is over.
            if chapters[i + 1..].iter().all(|n| n.kind == Kind::Preview || n.kind == Kind::Ending) {
                Some(Skip::NextEpisode)
            } else {
                Some(Skip::To(c.end))
            }
        }
    }
}

pub fn at(chapters: &[Chapter], t: f64) -> Option<usize> {
    chapters.iter().position(|c| t >= c.start && t < c.end)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Even chapter lengths are enough to test names; times only matter for unnamed ones.
    fn ch(titles: &[&str]) -> Vec<(f64, f64, String)> {
        titles.iter().enumerate().map(|(i, t)| (i as f64 * 100.0, (i + 1) as f64 * 100.0, t.to_string())).collect()
    }
    fn kinds(titles: &[&str]) -> Vec<Kind> {
        classify(&ch(titles), titles.len() as f64 * 100.0).iter().map(|c| c.kind).collect()
    }
    use Kind::*;

    #[test]
    fn real_library_titles() {
        // Call of the Night S1: Intro is the cold open (there is an OP).
        assert_eq!(kinds(&["Intro", "OP", "Part A", "Part B", "ED", "PV"]), [Other, Opening, Other, Other, Ending, Preview]);
        assert_eq!(kinds(&["Opening", "Part A", "Part B", "Ending", "Next Episode Preview"]), [Opening, Other, Other, Ending, Preview]);
        assert_eq!(kinds(&["Avant", "OP", "Part A", "Part B", "ED", "Epilogue"]), [Other, Opening, Other, Other, Ending, Other]);
        assert_eq!(kinds(&["Prologue", "Opening", "Part A", "Eyecatch", "Part B", "Ending", "Doll Theater"]), [Other, Opening, Other, Other, Other, Ending, Other]);
        // Exiled Heavy Knight: no OP chapter, so Intro is the opening.
        assert_eq!(kinds(&["Prologue", "Intro", "Part 1", "Credits", "Epilogue"]), [Other, Opening, Other, Ending, Other]);
        assert_eq!(kinds(&["Intro", "Main EP", "ED"]), [Opening, Other, Ending]);
        assert_eq!(kinds(&["OP", "EP", "ED"]), [Opening, Other, Ending]);
        // Saiki: named parts are never skipped.
        assert_eq!(kinds(&["OP", "The Disastrous Life of a Psychic (Part 1)"]), [Opening, Other]);
    }

    #[test]
    fn unnamed_chapters_by_length() {
        // 24-minute episode: cold open, 90 s OP, two halves, 90 s ED, 30 s preview.
        let raw = vec![
            (0.0, 120.0, "Chapter 01".to_string()),
            (120.0, 210.0, "Chapter 02".to_string()),
            (210.0, 800.0, "Chapter 03".to_string()),
            (800.0, 1300.0, "Chapter 04".to_string()),
            (1300.0, 1390.0, "Chapter 05".to_string()),
            (1390.0, 1420.0, "Chapter 06".to_string()),
        ];
        let k: Vec<Kind> = classify(&raw, 1420.0).iter().map(|c| c.kind).collect();
        assert_eq!(k, [Other, Opening, Other, Other, Ending, Other]);
        // Nothing song-length: nothing is guessed.
        let raw = vec![(0.0, 700.0, "Chapter 1".to_string()), (700.0, 1400.0, "Chapter 2".to_string())];
        assert!(classify(&raw, 1400.0).iter().all(|c| c.kind == Other));
    }

    #[test]
    fn chapters_without_end_times() {
        // Start-only chapters (end 0 or past the next start) end at the next start.
        let raw = vec![(0.0, 0.0, "Opening".to_string()), (90.0, 1400.0, "Part A".to_string()), (700.0, 0.0, "Ending".to_string())];
        let c = classify(&raw, 800.0);
        assert_eq!((c[0].end, c[1].end, c[2].end), (90.0, 700.0, 800.0));
        assert_eq!(at(&c, 750.0), Some(2));
        assert_eq!(at(&c, 30.0), Some(0));
    }

    #[test]
    fn skipping() {
        let c = classify(&ch(&["Opening", "Part A", "Ending", "Next Episode Preview"]), 400.0);
        assert_eq!(skip_from(&c, 0), Some(Skip::To(100.0)));
        assert_eq!(skip_from(&c, 1), None);
        assert_eq!(skip_from(&c, 2), Some(Skip::NextEpisode));
        // A post-credits scene keeps the ending skip inside the episode.
        let c = classify(&ch(&["OP", "Part A", "ED", "Epilogue"]), 400.0);
        assert_eq!(skip_from(&c, 2), Some(Skip::To(300.0)));
        assert_eq!(at(&c, 250.0), Some(2));
    }
}
