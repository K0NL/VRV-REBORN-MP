//! Settings > Library > Manage library: every show, this PC's and the
//! connected server's, with its size, and which of them are ticked: a whole
//! show, or some of its episodes once it's opened. The window is
//! ui/manage.slint; app.rs fills this and deletes.

use crate::delete::Plan;
use crate::far;

/// Where a show is, and what it takes to delete it.
#[derive(Clone, Debug)]
pub enum At {
    Here { videos: Vec<String>, folders: Vec<String>, plan: Plan },
    /// Its id there.
    There { id: String, going: far::Going },
}

/// One of a show's episodes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ep {
    /// Its file on this PC, or its id on the server.
    pub id: String,
    pub title: String,
    pub season: String,
    pub watched: bool,
    pub bytes: u64,
    pub on: bool,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub title: String,
    pub sub: String,
    pub done: bool,
    pub watched_at: u64,
    pub added: u64,
    /// Which of the library's cards has its picture.
    pub card: Option<String>,
    pub at: At,
    pub bytes: u64,
    /// All of it.
    pub on: bool,
    /// How many videos it has.
    pub videos: usize,
    /// Its episodes are in the list, below it.
    pub open: bool,
    /// None: not looked for yet.
    pub eps: Option<Vec<Ep>>,
    /// What it takes to delete the ticked episodes, looked for when asked.
    pub part: Option<At>,
}

impl Entry {
    pub fn there(&self) -> bool {
        matches!(self.at, At::There { .. })
    }

    /// The ticked episodes, when it isn't all of it.
    pub fn some(&self) -> impl Iterator<Item = &Ep> {
        self.eps.iter().flatten().filter(|e| e.on && !self.on)
    }

    pub fn ticked(&self) -> bool {
        self.on || self.some().next().is_some()
    }

    pub fn going(&self) -> u64 {
        if self.on { self.bytes } else { self.some().map(|e| e.bytes).sum() }
    }

    /// What it takes to delete what's ticked.
    pub fn goes(&self) -> Option<&At> {
        if self.on { Some(&self.at) } else { self.part.as_ref() }
    }

    /// "Bleach", "Bleach, 2 episodes", "Bleach, episode 5".
    pub fn name(&self) -> String {
        let n = self.some().count();
        match self.some().next() {
            Some(one) if n == 1 => format!("{}, {}", self.title, [one.season.as_str(), one.title.as_str()].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(", ")),
            Some(_) => format!("{}, {n} episodes", self.title),
            None => self.title.clone(),
        }
    }
}

#[derive(Default)]
pub struct Manage {
    pub entries: Vec<Entry>,
    /// What's in the list, in its order: a show, or an episode of it.
    pub shown: Vec<(usize, Option<usize>)>,
    pub query: String,
    /// 0 largest, 1 A to Z, 2 watched, 3 not watched for longest, 4 added first.
    pub sort: i32,
    /// How many are still being looked at: this PC, the server.
    pub waits: u8,
    /// The question before anything goes is on the screen.
    pub sure: bool,
    /// "Deleting 2 of 5…", else "".
    pub going: String,
    /// What came of it, and whether something couldn't be done.
    pub result: Option<(String, bool)>,
    /// Why the server's aren't there.
    pub note: String,
}

impl Manage {
    /// Which are shown, after the search or the order changed or some came.
    pub fn arrange(&mut self) {
        let words: Vec<String> = self.query.to_lowercase().split_whitespace().map(str::to_string).collect();
        let e = &self.entries;
        let mut all: Vec<usize> = (0..e.len()).filter(|&i| words.iter().all(|w| e[i].title.to_lowercase().contains(w.as_str()))).collect();
        all.sort_by(|&a, &b| {
            let (a, b) = (&e[a], &e[b]);
            let large = b.bytes.cmp(&a.bytes);
            let by = match self.sort {
                1 => std::cmp::Ordering::Equal,
                2 => b.done.cmp(&a.done).then(large),
                3 => a.watched_at.cmp(&b.watched_at),
                4 => a.added.cmp(&b.added),
                _ => large,
            };
            by.then_with(|| crate::library::natural_cmp(&a.title.to_lowercase(), &b.title.to_lowercase()))
        });
        let eps = |i: usize| if e[i].open { e[i].eps.as_ref().map_or(0, Vec::len) } else { 0 };
        self.shown = all.into_iter().flat_map(|i| std::iter::once((i, None)).chain((0..eps(i)).map(move |k| (i, Some(k))))).collect();
    }

    pub fn row(&self, row: i32) -> Option<(usize, Option<usize>)> {
        usize::try_from(row).ok().and_then(|r| self.shown.get(r)).copied()
    }

    /// A show's tick is all of its episodes', and the other way round.
    pub fn toggle(&mut self, row: i32) {
        let Some((i, ep)) = self.row(row) else { return };
        let e = &mut self.entries[i];
        e.part = None;
        let Some(k) = ep else {
            e.on = !e.on;
            e.eps.iter_mut().flatten().for_each(|x| x.on = e.on);
            return;
        };
        if let Some(l) = &mut e.eps {
            l[k].on = !l[k].on;
            e.on = l.iter().all(|x| x.on);
        }
    }

    pub fn untick(&mut self) {
        for e in &mut self.entries {
            (e.on, e.part) = (false, None);
            e.eps.iter_mut().flatten().for_each(|x| x.on = false);
        }
    }

    /// The ones with something ticked, also those the search hides right now.
    pub fn ticked(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(|e| e.ticked())
    }

    /// How many whole shows, and how many single episodes of others.
    pub fn count(&self) -> (usize, usize) {
        (self.entries.iter().filter(|e| e.on).count(), self.entries.iter().map(|e| e.some().count()).sum())
    }

    pub fn bytes(&self) -> u64 {
        self.ticked().map(Entry::going).sum()
    }

    /// While it deletes nothing else happens, and it stays open.
    pub fn free(&self) -> bool {
        self.going.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> Manage {
        let e = |title: &str, bytes, done, watched_at, added| Entry { title: title.into(), sub: String::new(), done, watched_at, added, card: None, at: At::Here { videos: Vec::new(), folders: Vec::new(), plan: Plan::default() }, bytes, on: false, videos: 3, open: false, eps: None, part: None };
        let mut m = Manage { entries: vec![e("Bleach", 90, false, 5, 1), e("Aoashi", 10, true, 9, 3), e("Call of the Night", 40, true, 0, 2)], ..Default::default() };
        m.arrange();
        m
    }

    #[test]
    fn its_orders() {
        let mut m = all();
        let mut names = |sort| {
            m.sort = sort;
            m.arrange();
            m.shown.iter().map(|&(i, _)| &m.entries[i].title[..1]).collect::<String>()
        };
        assert_eq!([names(0), names(1), names(2), names(3), names(4)], ["BCA", "ABC", "CAB", "CBA", "BCA"]);
    }

    #[test]
    fn a_tick_is_the_shows_not_the_rows() {
        let mut m = all();
        m.toggle(1);
        assert_eq!(m.ticked().map(|e| e.title.as_str()).collect::<Vec<_>>(), ["Call of the Night"]);
        // Searched for something else, it stays ticked; the first row is now another.
        m.query = "blea".into();
        m.arrange();
        m.toggle(0);
        m.toggle(1);
        m.toggle(-1);
        assert_eq!((m.shown.len(), m.ticked().count(), m.bytes()), (1, 2, 130));
    }

    #[test]
    fn single_episodes() {
        let mut m = all();
        let ep = |n: u32| Ep { id: format!("{n}"), title: format!("Episode {n}"), bytes: 30, ..Default::default() };
        (m.entries[0].eps, m.entries[0].open) = (Some(vec![ep(1), ep(2), ep(3)]), true);
        m.arrange();
        // Largest first: Bleach with its three, then the others.
        assert_eq!(m.shown[..5], [(0, None), (0, Some(0)), (0, Some(1)), (0, Some(2)), (2, None)]);
        m.toggle(2);
        assert_eq!((m.count(), m.bytes(), m.ticked().next().unwrap().name()), ((0, 1), 30, "Bleach, Episode 2".to_string()));
        // Nothing goes before it was looked what that takes.
        assert!(m.ticked().next().unwrap().goes().is_none());
        m.toggle(1);
        assert_eq!((m.count(), m.ticked().next().unwrap().name()), ((0, 2), "Bleach, 2 episodes".to_string()));
        // The last one: that's the show, with its folder.
        m.toggle(3);
        assert_eq!((m.count(), m.bytes()), ((1, 0), 90));
        assert!(m.ticked().next().unwrap().goes().is_some());
        // One less again, and the show's own tick takes or leaves them all.
        m.toggle(3);
        assert_eq!(m.count(), (0, 2));
        m.toggle(0);
        assert_eq!(m.count(), (1, 0));
        m.toggle(0);
        assert_eq!((m.count(), m.ticked().count()), ((0, 0), 0));
        m.toggle(1);
        m.untick();
        assert_eq!(m.bytes(), 0);
    }
}
