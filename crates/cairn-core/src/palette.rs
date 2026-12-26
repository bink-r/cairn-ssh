//! Finding something by typing part of its name, as in a command palette.

/// Something that can be found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry<T> {
    /// What it is called.
    pub label: String,
    /// A little more about it. It is searched too, but counts for less.
    pub detail: String,
    /// What it stands for.
    pub target: T,
}

/// How well a word fits, the best first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Fit {
    LabelStart,
    LabelWord,
    LabelInside,
    DetailWord,
    DetailInside,
}

/// The entries that hold every word of `query`, the best first. Upper and lower
/// case are the same. Entries that fit equally well keep their order, and an
/// empty query finds everything.
pub fn find<'a, T>(entries: &'a [Entry<T>], query: &str) -> Vec<&'a Entry<T>> {
    let query = query.to_lowercase();
    let words: Vec<&str> = query.split_whitespace().collect();
    let mut found: Vec<(u32, &Entry<T>)> = entries
        .iter()
        .filter_map(|entry| Some((score(entry, &words)?, entry)))
        .collect();
    // Stable, so equals keep their order.
    found.sort_by_key(|(score, _)| *score);
    found.into_iter().map(|(_, entry)| entry).collect()
}

/// Lower is better. `None` if a word is missing.
fn score<T>(entry: &Entry<T>, words: &[&str]) -> Option<u32> {
    let label = entry.label.to_lowercase();
    let detail = entry.detail.to_lowercase();
    words
        .iter()
        .map(|word| fit(&label, &detail, word).map(|fit| fit as u32))
        .sum()
}

fn fit(label: &str, detail: &str, word: &str) -> Option<Fit> {
    if label.starts_with(word) {
        Some(Fit::LabelStart)
    } else if starts_a_word(label, word) {
        Some(Fit::LabelWord)
    } else if label.contains(word) {
        Some(Fit::LabelInside)
    } else if starts_a_word(detail, word) {
        Some(Fit::DetailWord)
    } else if detail.contains(word) {
        Some(Fit::DetailInside)
    } else {
        None
    }
}

/// Whether `text` has `word` at its start or right after something that is not a
/// letter or digit.
fn starts_a_word(text: &str, word: &str) -> bool {
    text.match_indices(word).any(|(index, _)| {
        let before = text.get(..index).and_then(|before| before.chars().last());
        before.is_none_or(|before| !before.is_alphanumeric())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(all: &[(&str, &str)]) -> Vec<Entry<usize>> {
        all.iter()
            .enumerate()
            .map(|(target, (label, detail))| Entry {
                label: (*label).to_owned(),
                detail: (*detail).to_owned(),
                target,
            })
            .collect()
    }

    fn found<'a>(entries: &'a [Entry<usize>], query: &str) -> Vec<&'a str> {
        let found = find(entries, query);
        found.iter().map(|entry| entry.label.as_str()).collect()
    }

    #[test]
    fn the_best_fit_comes_first() {
        let entries = entries(&[
            ("Backup", "root@tabs.example"),
            ("Stable", "me@other.example"),
            ("Close tab", "Ctrl+Shift+W"),
            ("Tablet", ""),
            ("Mail", "me@metab.example"),
            ("Web", "deploy@web.example"),
        ]);
        assert_eq!(
            found(&entries, "tab"),
            ["Tablet", "Close tab", "Stable", "Backup", "Mail"]
        );
        assert_eq!(found(&entries, "TAB"), found(&entries, " tab "));
    }

    #[test]
    fn every_word_has_to_be_there_in_any_order() {
        let entries = entries(&[
            ("Close tab", ""),
            ("New tab", ""),
            ("Web server", "deploy@web.example"),
            ("Mail server", "deploy@mail.example"),
        ]);
        for (query, expected) in [
            ("tab new", vec!["New tab"]),
            ("deploy mail", vec!["Mail server"]),
            ("server", vec!["Web server", "Mail server"]),
            ("server tab", vec![]),
            ("nothing", vec![]),
        ] {
            assert_eq!(found(&entries, query), expected, "{query}");
        }
    }

    #[test]
    fn an_empty_query_finds_everything_in_order() {
        let entries = entries(&[("b", ""), ("a", ""), ("", "c")]);
        assert_eq!(found(&entries, ""), ["b", "a", ""]);
        assert_eq!(found(&entries, "  "), ["b", "a", ""]);
        assert!(find::<()>(&[], "a").is_empty());
    }

    #[test]
    fn text_of_every_kind_can_be_searched() {
        let entries = entries(&[("Überwachung", ""), ("日本語 server", ""), ("a-b_c.d", "")]);
        for (query, expected) in [
            ("über", "Überwachung"),
            ("wachung", "Überwachung"),
            ("本", "日本語 server"),
            ("serv", "日本語 server"),
            ("d", "a-b_c.d"),
        ] {
            assert_eq!(found(&entries, query), [expected], "{query}");
        }
    }
}
