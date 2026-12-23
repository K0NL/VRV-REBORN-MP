//! Small rules about names.

use std::path::Path;

use crate::library::at_the_end;
use crate::series::bare_title;

/// Lower-case runs of letters and digits: the words of a name.
pub(crate) fn words(t: &str) -> Vec<String> {
    t.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
}

/// A title AniList really has for an episode: not "Untitled", "TBA" or
/// "Episode 5".
pub fn real_title(t: &str) -> bool {
    let ws = words(t);
    let placeholder = match ws.as_slice() {
        [] => true,
        [one] => matches!(one.as_str(), "untitled" | "tba" | "tbd" | "tbc"),
        [first, n] => first == "episode" && n.bytes().all(|b| b.is_ascii_digit()),
        _ => false,
    };
    !placeholder
}

/// Letters and digits, lower case: how two titles are compared.
pub(crate) fn squash(t: &str) -> String {
    t.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// A name without its bracketed parts ("[Group]", "(1080p)"), "_" as a space,
/// and dots as spaces too when it has no space of its own (a scene name:
/// "Show.S01E03.The.Raid.1080p.WEB"). Unlike library::clean_title it keeps
/// the dots of a spaced name ("Ichigo vs. Ichigo").
pub(crate) fn plain(stem: &str) -> String {
    let mut out = String::new();
    let mut depth = 0i32;
    for c in stem.chars() {
        match c {
            '[' | '(' | '{' => depth += 1,
            ']' | ')' | '}' => depth = (depth - 1).max(0),
            '_' if depth == 0 => out.push(' '),
            c if depth == 0 => out.push(c),
            _ => {}
        }
    }
    // "Episode.mkv.mkv": the stem still ends in an extension.
    for ext in ["mkv", "mp4", "avi", "m4v", "mov", "webm"] {
        if out.len() > ext.len() + 1 && out.to_ascii_lowercase().ends_with(&format!(".{ext}")) {
            out.truncate(out.len() - ext.len() - 1);
        }
    }
    if !out.trim().contains(' ') {
        out = out.replace('.', " ");
    }
    out
}

/// Where the episode's number starts and ends in a (plain) name: "S01E05",
/// "E05" / "EP 05", or the number itself. The show's name is before it, the
/// episode's title after it (or first of all, see `own_title`).
pub(crate) fn marker(t: &str, episode: u32) -> Option<(usize, usize)> {
    marked(t, episode).map(|(a, z, _)| (a, z))
}

/// The last episode of a file that holds several: 6 for "S01E05-E06" and
/// "05-06".
pub(crate) fn through(stem: &str, episode: u32) -> Option<u32> {
    marked(&plain(stem), episode)?.2
}

/// `marker`, over "-E06" too when the number goes on to another one.
fn marked(t: &str, episode: u32) -> Option<(usize, usize, Option<u32>)> {
    let (start, end) = number_in(t, episode)?;
    let b = t.as_bytes();
    let digits = |from: usize| b[from..].iter().take_while(|c| c.is_ascii_digit()).count();
    let on = |from: usize| {
        let dash = usize::from(b.get(from) == Some(&b'-'));
        let e = usize::from(b.get(from + dash).is_some_and(|c| c.eq_ignore_ascii_case(&b'e')));
        let a = from + dash + e;
        let z = a + digits(a.min(b.len()));
        let n = (dash + e > 0 && z > a && z - a <= 4 && !b.get(z).is_some_and(u8::is_ascii_alphanumeric)).then(|| t[a..z].parse::<u32>().ok()).flatten()?;
        (n > episode && n - episode <= 12).then_some((z, n))
    };
    // A name that ends in it: "S01E05-E06" is all of it.
    if end == t.trim_end().len()
        && let Some(i) = t[start..end].rfind(['-', 'e', 'E']).map(|i| start + i)
        && let Some((z, n)) = on(if t[..i].ends_with('-') { i - 1 } else { i })
    {
        return Some((start, z, Some(n)));
    }
    match on(end) {
        Some((z, n)) => Some((start, z, Some(n))),
        None => Some((start, end, None)),
    }
}

fn number_in(t: &str, episode: u32) -> Option<(usize, usize)> {
    if let Some((i, _, n)) = at_the_end(t)
        && n == episode
    {
        return Some((i + 3, t.trim_end().len()));
    }
    let b = t.to_ascii_lowercase().into_bytes();
    let alnum = |i: usize| b.get(i).is_some_and(u8::is_ascii_alphanumeric);
    let digits = |from: usize| {
        let mut j = from;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        j
    };
    let value = |a: usize, z: usize| std::str::from_utf8(&b[a..z]).ok().and_then(|x| x.parse::<u32>().ok());
    // "v2" right after the number belongs to it.
    let version = |j: usize| if b.get(j) == Some(&b'v') && b.get(j + 1).is_some_and(u8::is_ascii_digit) && !alnum(j + 2) { j + 2 } else { j };
    // S01E05
    for i in 0..b.len() {
        if b[i] == b's' && (i == 0 || !alnum(i - 1)) {
            let j = digits(i + 1);
            if j > i + 1 && j - i <= 3 && b.get(j) == Some(&b'e') {
                let k = digits(j + 1);
                if k > j + 1 && k - j <= 5 {
                    return Some((i, version(k)));
                }
            }
        }
    }
    // E05, EP05, Ep 05, Episode 05
    for i in 0..b.len() {
        if b[i] != b'e' || (i > 0 && alnum(i - 1)) {
            continue;
        }
        let mut j = i + 1;
        let word = if b[j..].starts_with(b"pisode") {
            j += 6;
            true
        } else if b.get(j) == Some(&b'p') {
            j += 1;
            true
        } else {
            false
        };
        if word && b.get(j).is_some_and(|c| matches!(c, b' ' | b'.')) {
            j += 1;
        }
        let k = digits(j);
        if k > j && k - j <= 4 && !alnum(version(k)) && value(j, k) == Some(episode) {
            return Some((i, version(k)));
        }
    }
    // The number on its own: the one after a dash if there is one ("Show 2 -
    // 02 - Title"), else the last.
    let mut found: Vec<(usize, usize, bool)> = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if !b[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let k = digits(i);
        if (i == 0 || !alnum(i - 1)) && k - i <= 4 && !alnum(version(k)) && value(i, k) == Some(episode) {
            let before = t[..i].trim_end();
            found.push((i, version(k), before.ends_with('-') || before.ends_with('–')));
        }
        i = k;
    }
    found.iter().find(|f| f.2).or(found.last()).map(|f| (f.0, f.1))
}

/// Where the show's name begins in "Title - Show" (0: there is no title).
/// `show`: the names it goes by. A name that was too long for the path is
/// there as far as there was room.
pub(crate) fn show_from(before: &str, show: &[String]) -> Option<usize> {
    if show.contains(&squash(before)) {
        return Some(0);
    }
    let parts = || before.match_indices(" - ").map(|(i, _)| i + 3);
    let begun = |i: usize| {
        let s = squash(&before[i..]);
        before[i..].chars().count() >= 8 && show.iter().any(|n| n.starts_with(&s))
    };
    parts().find(|&i| show.contains(&squash(&before[i..]))).or_else(|| parts().find(|&i| begun(i)))
}

/// The title in "Title - Show - S01E05", the form the renaming gives.
pub(crate) fn title_in_front(stem: &str, episode: u32, show: &[String]) -> Option<String> {
    let (i, _, n) = at_the_end(stem)?;
    let before = &stem[..i];
    let at = show_from(before, show).filter(|&at| n == episode && at > 3)?;
    let title = numberless(before[..at - 3].trim(), episode);
    // "[Group] Show - Its other name - S01E05": no name of our making.
    let title = tidy(&if title.starts_with('[') { plain(title) } else { title.to_string() });
    let key = squash(&title);
    (!key.is_empty() && !show.contains(&key)).then_some(title)
}

/// The episode title a file's own name carries, if it has one: "The Raid -
/// Show - S01E05", "Show - 05 - The Raid" and "Show.S01E05.The.Raid.1080p.
/// WEB-DL" give "The Raid"; "[Group] Show - 05 [1080p]" gives none.
pub(crate) fn own_title(stem: &str, episode: u32, show: &[String]) -> Option<String> {
    if let Some(t) = title_in_front(stem, episode, show) {
        return Some(t);
    }
    let t = plain(stem);
    let scene = !stem.trim().contains(' ');
    let rest = &t[marker(&t, episode)?.1..];
    let mut kept: Vec<&str> = Vec::new();
    for w in rest.split_whitespace() {
        let l = w.to_lowercase();
        let l = l.trim_matches(|c: char| !c.is_alphanumeric());
        // What follows a title in a release name: "1080p", and in a scene
        // name its other tags.
        let size = l.len() >= 4 && l.ends_with('p') && l[..l.len() - 1].bytes().all(|b| b.is_ascii_digit());
        let tag = scene && matches!(l, "repack" | "proper" | "uncensored" | "uncut" | "bluray" | "bdrip" | "brrip" | "bd" | "remux" | "web" | "webrip" | "web-dl" | "webdl" | "hdtv" | "dvdrip" | "hevc" | "x264" | "x265" | "h264" | "h265" | "multi" | "dual");
        if size || tag {
            break;
        }
        kept.push(w);
    }
    let title = kept.join(" ");
    let title = tidy(title.trim_matches(|c: char| c.is_whitespace() || matches!(c, '-' | '–' | '_' | ':' | '.')));
    let key = squash(&title);
    let named = !key.is_empty() && title.chars().any(char::is_alphabetic) && !matches!(key.as_str(), "end" | "final" | "finale") && !show.contains(&key);
    named.then(|| numberless(&title, episode).to_string())
}

/// "Episode 11: The Raid" without its number, "The Raid". (Nothing but
/// "Episode 11" stays as it is.)
pub(crate) fn numberless(title: &str, episode: u32) -> &str {
    let low = title.to_ascii_lowercase();
    let Some(rest) = low.strip_prefix("episode").or_else(|| low.strip_prefix("ep")) else { return title };
    let rest = rest.trim_start_matches(['.', ' ', '#']);
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let after = &title[title.len() - (rest.len() - digits)..];
    let said = after.trim_start_matches(|c: char| !c.is_alphanumeric() && !matches!(c, '"' | '\'' | '“' | '‘' | '(' | '¿' | '¡'));
    if rest[..digits].parse() == Ok(episode) && said.len() < after.len() && !said.is_empty() { said } else { title }
}

/// The episode title a file's name carries, to show where AniList has none:
/// "The Raid - Show - S01E05.mkv" and "S01E05 - The Raid.mkv" give "The
/// Raid". `names` are the show's names, with a season in them or not
/// ("Aoashi Season 2" is "Aoashi" in its files' names): a file "titled" with
/// one of them only isn't titled.
pub fn title_in_name(file: &str, episode: u32, names: &[&str]) -> Option<String> {
    let stem = Path::new(file).file_stem()?.to_string_lossy().into_owned();
    let names: Vec<String> = names.iter().flat_map(|n| [squash(n), squash(&bare_title(n))]).filter(|n| !n.is_empty()).collect();
    own_title(&stem, episode, &names)
}

/// Spaces in a row become one.
fn tidy(t: &str) -> String {
    t.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Two titles of an episode read alike: a third of their words (the small
/// ones aside) are the same. Different translations still pass; another
/// show's titles don't.
pub(crate) fn alike(a: &str, b: &str) -> bool {
    let set = |t: &str| -> std::collections::HashSet<String> { words(t).into_iter().filter(|w| !matches!(w.as_str(), "the" | "a" | "an" | "of" | "to" | "and" | "in" | "on" | "is" | "for" | "no" | "wa")).collect() };
    let (x, y) = (set(a), set(b));
    if x.is_empty() || y.is_empty() {
        return squash(a) == squash(b);
    }
    let both = x.intersection(&y).count();
    both * 3 >= x.union(&y).count()
}

/// A name every system takes for a file or a folder: ": " becomes " - ", and
/// the characters Windows refuses go. "Re:ZERO" -> "Re-ZERO".
pub fn safe(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut out = String::new();
    for (i, &c) in chars.iter().enumerate() {
        match c {
            ':' => out.push_str(if chars.get(i + 1) == Some(&' ') { " -" } else { "-" }),
            '/' | '\\' | '|' => out.push('-'),
            '"' => out.push('\''),
            '?' | '*' | '<' | '>' => {}
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    tidy(&out).trim_end_matches(['.', ' ']).to_string()
}

#[cfg(test)]
mod tests {
    use super::{alike, real_title, safe, title_in_name};

    #[test]
    fn titles_that_say_nothing() {
        assert!(real_title("The Journey's End") && real_title("86"));
        assert!(!real_title("Episode 5") && !real_title("TBA") && !real_title(""));
    }

    #[test]
    fn names_windows_takes() {
        assert_eq!(safe("Kaguya-sama: Love is War?"), "Kaguya-sama - Love is War");
        assert_eq!(safe("Re:ZERO -Starting Life in Another World-"), "Re-ZERO -Starting Life in Another World-");
        assert_eq!(safe("Fate/stay night  <UBW> \"x\"."), "Fate-stay night UBW 'x'");
        assert_eq!(safe("  ...  "), "");
    }

    #[test]
    fn titles_that_read_alike() {
        assert!(alike("The Branded Swordsman", "The Black Swordsman") && alike("The Band of the Hawk", "Band of the Hawk") && alike("Ryozanpaku Where the Powerful Gather!", "Ryozanpaku: Where the Powerful Gather!"));
        assert!(!alike("Prologue to the Beginning and End", "Missing Link of the Annihilator -Absolute Zero-") && !alike("Time Travel Paranoia", "Epigraph of the Closed Curve"));
    }

    #[test]
    fn titles_from_file_names() {
        let of = |f: &str, n| title_in_name(f, n, &["Bleach"]);
        assert_eq!(of("E:\\Tv\\Bleach\\E252 - Byakuya.mkv", 252).as_deref(), Some("Byakuya"));
        assert_eq!(of("/tv/Show/S01E03.The.Raid.1080p.WEB.mkv", 3).as_deref(), Some("The Raid"));
        assert_eq!(of("[Group] Bleach - 05 [1080p].mkv", 5), None);
        assert_eq!(of("S01E11 - Episode 11_ The Knight's True Feelings [1080p].mkv", 11).as_deref(), Some("The Knight's True Feelings"));
        for (t, n, bare) in [("Episode 11: The Raid", 11, "The Raid"), ("Ep. 3 - “Go”", 3, "“Go”"), ("Episode 5", 5, "Episode 5"), ("Episode 7 Again", 5, "Episode 7 Again"), ("Epilogue", 5, "Epilogue"), ("Episode of Luffy", 5, "Episode of Luffy"), ("Episode 12th", 12, "Episode 12th")] {
            assert_eq!(super::numberless(t, n), bare, "{t}");
        }
        assert_eq!(of("E:\\Tv\\Bleach (2004)\\The Day I Became a Shinigami - Bleach - S01E01.mkv", 1).as_deref(), Some("The Day I Became a Shinigami"));
        assert_eq!(of("Bleach - S01E01.mkv", 1), None);
        assert_eq!(title_in_name("An Egoist's Prospects - Aoashi - S02E11.mkv", 11, &["Aoashi Season 2", "Season 02"]).as_deref(), Some("An Egoist's Prospects"));
        // Another show's file in the folder: its title isn't one of ours.
        assert_eq!(of("Kicking Turbo Granny's Ass - Dandadan - S01E04.mkv", 4), None);
    }
}
