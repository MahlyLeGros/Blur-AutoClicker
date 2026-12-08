//! Macro library: every recording is kept as a file in the app's data folder
//! and listed in the Macro tab, where one click loads it.
//!
//! Pure helpers (names, ids, sorting) live here so they can be tested; file
//! access is in `mod.rs`.

use serde::Serialize;

pub const LIBRARY_DIR: &str = "macros";
pub const FILE_EXT: &str = "blurmacro";
pub const MAX_NAME_CHARS: usize = 40;
const DEFAULT_PREFIX: &str = "Macro ";

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryEntry {
    pub id: String,
    pub name: String,
    pub event_count: usize,
    pub duration_ms: u64,
    /// When the file was created or last renamed (ms since the Unix epoch).
    pub modified_ms: u64,
}

/// "Macro N", one more than the highest "Macro N" already in the library.
pub fn next_default_name<'a>(existing: impl IntoIterator<Item = &'a str>) -> String {
    let highest = existing
        .into_iter()
        .filter_map(|n| n.strip_prefix(DEFAULT_PREFIX))
        .filter_map(|n| n.trim().parse::<u32>().ok())
        .max()
        .unwrap_or(0);
    format!("{DEFAULT_PREFIX}{}", highest.saturating_add(1))
}

/// Trims, collapses inner whitespace and caps the length. None if empty.
pub fn clean_name(raw: &str) -> Option<String> {
    let collapsed = raw
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME_CHARS)
        .collect::<String>();
    let trimmed = collapsed.trim().to_string();
    (!trimmed.is_empty()).then_some(trimmed)
}

/// Ids come back from the webview, so only accept what `new_id` makes:
/// lower-case letters, digits and dashes. This also rules out paths.
pub fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// A new file id from the current time, unique among `existing`.
pub fn new_id<'a>(epoch_ms: u64, existing: impl IntoIterator<Item = &'a str> + Clone) -> String {
    let base = format!("macro-{epoch_ms}");
    if !existing.clone().into_iter().any(|e| e == base) {
        return base;
    }
    (2..)
        .map(|n| format!("{base}-{n}"))
        .find(|candidate| !existing.clone().into_iter().any(|e| e == candidate))
        .unwrap_or(base)
}

/// Newest first, then by name.
pub fn sort_entries(entries: &mut [LibraryEntry]) {
    entries.sort_by(|a, b| {
        b.modified_ms
            .cmp(&a.modified_ms)
            .then_with(|| a.name.cmp(&b.name))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_names_count_up() {
        assert_eq!(next_default_name([]), "Macro 1");
        assert_eq!(
            next_default_name(["Macro 1", "Farm", "Macro 7", "Macro x"]),
            "Macro 8"
        );
    }

    #[test]
    fn names_are_cleaned() {
        assert_eq!(
            clean_name("  my   farm\tloop "),
            Some("my farm loop".into())
        );
        assert_eq!(clean_name("   "), None);
        assert_eq!(clean_name(&"a".repeat(100)).unwrap().len(), MAX_NAME_CHARS);
    }

    #[test]
    fn ids_reject_paths() {
        assert!(is_valid_id("macro-1733700000000"));
        assert!(is_valid_id("macro-1733700000000-2"));
        assert!(!is_valid_id("../settings"));
        assert!(!is_valid_id("C:\\x"));
        assert!(!is_valid_id(""));
        assert!(!is_valid_id("Macro 1"));
    }

    #[test]
    fn new_ids_are_unique() {
        assert_eq!(new_id(5, ["a"]), "macro-5");
        assert_eq!(new_id(5, ["macro-5", "macro-5-2"]), "macro-5-3");
    }

    #[test]
    fn newest_first() {
        let e = |id: &str, t| LibraryEntry {
            id: id.into(),
            name: id.into(),
            event_count: 0,
            duration_ms: 0,
            modified_ms: t,
        };
        let mut v = vec![e("a", 1), e("b", 3), e("c", 2)];
        sort_entries(&mut v);
        let ids: Vec<_> = v.iter().map(|x| x.id.as_str()).collect();
        assert_eq!(ids, ["b", "c", "a"]);
    }
}
