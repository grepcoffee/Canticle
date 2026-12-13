//! The library filter: plain text, Malayalam typed in English letters ("yeshu" finds
//! യേശു), and song numbers ("123", "Hymns 12").

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use canticle_model::malayalam::search_key;

use super::song_numbers::Index;

thread_local! {
    // Loose keys of titles already seen; titles change rarely, so this stays small.
    static TITLE_KEYS: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
}

/// Whether `title`'s loose key contains `loose`, without allocating for titles seen before.
fn title_key_contains(title: &str, loose: &str) -> bool {
    TITLE_KEYS.with(|keys| {
        let mut keys = keys.borrow_mut();
        if let Some(key) = keys.get(title) {
            return key.contains(loose);
        }
        if keys.len() > 20_000 {
            keys.clear();
        }
        let key = search_key(title);
        let found = key.contains(loose);
        keys.insert(title.to_owned(), key);
        found
    })
}

/// A library filter query, prepared once per frame and owned so it can be moved into
/// the list's filter closure.
pub(super) struct LibrarySearch {
    plain: String,
    loose: String,
    numbered: HashSet<String>,
}

impl LibrarySearch {
    pub(super) fn new(query: &str, numbers: &Index) -> Self {
        let plain = query.trim().to_lowercase();
        Self {
            loose: search_key(&plain),
            numbered: numbers.starting_with(&plain).into_iter().collect(),
            plain,
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.plain.is_empty()
    }

    pub(super) fn matches(&self, id: &str, title: &str) -> bool {
        self.plain.is_empty()
            || title.to_lowercase().contains(&self.plain)
            || self.numbered.contains(id)
            || (!self.loose.is_empty() && title_key_contains(title, &self.loose))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use canticle_model::ShowMeta;

    fn numbers() -> Index {
        let mut index = Index::default();
        let meta = ShowMeta {
            number: Some("123".into()),
            song_book: Some("Hymns".into()),
            ..Default::default()
        };
        index.observe("amazing", &meta);
        index
    }

    fn finds(query: &str, id: &str, title: &str) -> bool {
        LibrarySearch::new(query, &numbers()).matches(id, title)
    }

    #[test]
    fn english_letters_find_malayalam_titles() {
        assert!(finds("yeshu", "a", "യേശു എൻ ദൈവം"));
        assert!(finds("Daivam", "a", "യേശു എൻ ദൈവം"));
        assert!(finds("sthothram", "b", "സ്തോത്രം പാടും"));
        assert!(finds("stotram", "b", "സ്തോത്രം പാടും"));
        assert!(!finds("krupa", "a", "യേശു എൻ ദൈവം"));
    }

    #[test]
    fn plain_text_still_works() {
        assert!(finds("grace", "a", "Amazing Grace"));
        assert!(finds("", "a", "Anything"));
        assert!(finds("യേശു", "a", "യേശു എൻ ദൈവം"));
        assert!(finds("holy, holy", "a", "Holy, Holy, Holy"));
        assert!(!finds("grace", "a", "Holy, Holy, Holy"));
    }

    #[test]
    fn numbers_find_their_songs() {
        assert!(finds("123", "amazing", "Amazing Grace"));
        assert!(finds("12", "amazing", "Amazing Grace"));
        assert!(finds("hymns 123", "amazing", "Amazing Grace"));
        assert!(!finds("124", "amazing", "Amazing Grace"));
        assert!(!finds("123", "other", "Holy, Holy, Holy"));
        // A title that contains the digits still matches by text.
        assert!(finds("23", "psalm", "Psalm 23"));
    }

    #[test]
    fn empty_query_is_empty() {
        assert!(LibrarySearch::new("  ", &numbers()).is_empty());
        assert!(!LibrarySearch::new("x", &numbers()).is_empty());
    }
}
