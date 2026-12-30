//! Settings > Library > Manage library: every show, this PC's and the
//! connected server's, with its size, and which of them are ticked. The
//! window is ui/manage.slint; app.rs fills this and deletes.

use crate::delete::Plan;
use crate::far;

/// Where a show is, and what it takes to delete it.
#[derive(Clone, Debug)]
pub enum At {
    Here { videos: Vec<String>, folders: Vec<String>, plan: Plan },
    /// Its id there.
    There { id: String, going: far::Going },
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
    pub on: bool,
}

impl Entry {
    pub fn there(&self) -> bool {
        matches!(self.at, At::There { .. })
    }
}

#[derive(Default)]
pub struct Manage {
    pub entries: Vec<Entry>,
    /// Which of them are in the list, in its order.
    pub shown: Vec<usize>,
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
        self.shown = all;
    }

    pub fn toggle(&mut self, row: i32) {
        if let Some(&i) = usize::try_from(row).ok().and_then(|r| self.shown.get(r)) {
            self.entries[i].on = !self.entries[i].on;
        }
    }

    /// The ticked ones, also those the search hides right now.
    pub fn ticked(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(|e| e.on)
    }

    pub fn bytes(&self) -> u64 {
        self.ticked().map(|e| e.bytes).sum()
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
        let e = |title: &str, bytes, done, watched_at, added| Entry { title: title.into(), sub: String::new(), done, watched_at, added, card: None, at: At::Here { videos: Vec::new(), folders: Vec::new(), plan: Plan::default() }, bytes, on: false };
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
            m.shown.iter().map(|&i| &m.entries[i].title[..1]).collect::<String>()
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
}
