//! The FieldWorks `SpellingStatus` overlay: what a person already decided about a wordform, held by the session and applied by `check` after the source's verdict. Read-only; nothing here is written back.

use std::collections::{BTreeSet, HashSet};

use unicode_normalization::UnicodeNormalization;

/// What a person decided about one wordform.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpellingMark {
    Approved,
    Rejected,
}

/// The wordforms a person approved or rejected, keyed on their NFD form like the verdict cache.
#[derive(Debug, Clone, Default)]
pub struct SpellingOverlay {
    /// Sorted, so a scan takes the words in the same order everywhere.
    approved: BTreeSet<String>,
    rejected: HashSet<String>,
}

impl SpellingOverlay {
    /// Builds the overlay from `(form, mark)` pairs, in any normalization. A form marked both ways is rejected: the stricter decision wins.
    pub fn new<'a>(marks: impl IntoIterator<Item = (&'a str, SpellingMark)>) -> Self {
        let mut overlay = Self::default();
        for (form, mark) in marks {
            let key: String = form.nfd().collect();
            match mark {
                SpellingMark::Approved => overlay.approved.insert(key),
                SpellingMark::Rejected => overlay.rejected.insert(key),
            };
        }
        overlay
    }

    /// The NFD forms a person approved.
    pub(crate) fn approved(&self) -> impl Iterator<Item = &str> {
        self.approved.iter().map(String::as_str)
    }

    /// The decision on an NFD `form`, if a person made one.
    pub(crate) fn mark_of(&self, form: &str) -> Option<SpellingMark> {
        if self.rejected.contains(form) {
            Some(SpellingMark::Rejected)
        } else if self.approved.contains(form) {
            Some(SpellingMark::Approved)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_are_found_whatever_the_normalization_they_were_given_in() {
        let overlay = SpellingOverlay::new([
            ("caf\u{e9}", SpellingMark::Approved),
            ("bad", SpellingMark::Rejected),
            ("bad", SpellingMark::Approved),
        ]);
        assert_eq!(overlay.mark_of("cafe\u{301}"), Some(SpellingMark::Approved));
        assert_eq!(overlay.mark_of("bad"), Some(SpellingMark::Rejected));
        assert_eq!(overlay.mark_of("good"), None);
    }
}
