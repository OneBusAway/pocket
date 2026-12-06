//! The bundled list of agencies' public feeds, for "Find Your Agency".
//!
//! `data/feed-catalog.json` is a snapshot of the Mobility Database catalog
//! (CC0), rebuilt by `scripts/feed-catalog.py`: schedule feeds anyone can
//! download, each with its real-time feeds when those need no key.

use std::sync::OnceLock;

use serde::Deserialize;

use oba_pocket_core::text::{self, Charset};

use crate::config::FeedConfig;

static SNAPSHOT: &str = include_str!("../data/feed-catalog.json");

/// An agency as the snapshot lists it.
#[derive(Deserialize)]
struct Listing {
    id: String,
    name: String,
    place: String,
    country: String,
    r#static: String,
    trip_updates: Option<String>,
    alerts: Option<String>,
}

/// An agency, and its name and place folded for matching.
struct Entry {
    words: String,
    feed: CatalogFeed,
}

/// An agency in the catalog, and the feeds to set the app up with.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CatalogFeed {
    /// The same from one snapshot of the catalog to the next.
    pub id: String,
    /// The agency, as the catalog names it.
    pub name: String,
    /// Its city and state or province, if the catalog says ("Boston,
    /// Massachusetts"). May be empty.
    pub place: String,
    /// Its country's ISO 3166-1 code: `US`.
    pub country: String,
    /// Whether it has predicted times: otherwise the app shows its schedule.
    pub has_realtime: bool,
    pub config: FeedConfig,
}

fn parse(snapshot: &str) -> Vec<Entry> {
    let listings: Vec<Listing> = serde_json::from_str(snapshot).unwrap_or_default();
    let mut entries: Vec<Entry> = listings
        .into_iter()
        .map(|l| Entry {
            words: fold(&format!("{} {}", l.name, l.place)),
            feed: CatalogFeed {
                id: l.id,
                name: l.name,
                place: l.place,
                country: l.country,
                has_realtime: l.trip_updates.is_some(),
                config: FeedConfig {
                    static_url: l.r#static,
                    trip_updates_url: l.trip_updates,
                    headers: Vec::new(),
                    alerts_url: l.alerts,
                },
            },
        })
        .collect();
    // In name order as a rider reads it: "Île-de-France" among the I's, not
    // after "Z" where the snapshot's order has it.
    entries.sort_by(|a, b| a.words.cmp(&b.words));
    entries
}

fn entries() -> &'static [Entry] {
    static ENTRIES: OnceLock<Vec<Entry>> = OnceLock::new();
    ENTRIES.get_or_init(|| parse(SNAPSHOT))
}

/// `text` in lowercase without the accents riders leave out when typing:
/// "Montréal" is found by "montreal". Other scripts are left as they are.
fn fold(text: &str) -> String {
    let mut folded = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            // Romanian's comma-below letters: "Iași", "Constanța".
            '\u{218}' | '\u{219}' => folded.push('s'),
            '\u{21A}' | '\u{21B}' => folded.push('t'),
            // The apostrophes of "Saint Maryʼs" and of a phone's keyboard.
            '\u{2BC}' | '\u{2018}'..='\u{201B}' => folded.push('\''),
            // Latin letters, and the combining accents of a decomposed "é".
            _ if c <= '\u{17F}' || ('\u{300}'..='\u{36F}').contains(&c) => {
                folded.push_str(&text::fold(c.encode_utf8(&mut [0; 4]), Charset::Ascii));
            }
            _ => folded.push(c),
        }
    }
    folded.to_lowercase()
}

fn search(entries: &[Entry], query: &str, country: Option<&str>, limit: usize) -> Vec<CatalogFeed> {
    let query = fold(query);
    // Without the punctuation around a word: "Boston, MA", "Raleigh - Durham".
    let wanted: Vec<&str> = query
        .split_whitespace()
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()))
        .filter(|w| !w.is_empty())
        .collect();
    let here = |e: &Entry| country.is_some_and(|c| c.eq_ignore_ascii_case(&e.feed.country));
    // Every word typed starts a word of the agency's name or place:
    // "port" finds Portland, not "Transport".
    let starts_a_word = |words: &str, w: &str| {
        words.match_indices(w).any(|(i, _)| {
            !words[..i]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric)
        })
    };
    let mut found: Vec<&Entry> = entries
        .iter()
        .filter(|e| wanted.iter().all(|w| starts_a_word(&e.words, w)))
        .collect();
    // The rider's country first, then agencies with predicted times; the
    // entries are already in name order, and the sort keeps it.
    found.sort_by_key(|e| (!here(e), !e.feed.has_realtime));
    found
        .into_iter()
        .take(limit)
        .map(|e| e.feed.clone())
        .collect()
}

/// Agencies whose name or place has every word of `query` (any, if it's
/// empty), at most `limit` of them: those in `country` (an ISO 3166-1 code,
/// such as the phone's region) first, then those with predicted times, in
/// name order.
#[uniffi::export]
pub fn find_feeds(query: String, country: Option<String>, limit: u32) -> Vec<CatalogFeed> {
    search(entries(), &query, country.as_deref(), limit as usize)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::Source;

    const SAMPLE: &str = r#"[
        {"id":"a","name":"Aalborg Bus","place":"Aalborg","country":"DK","static":"https://example.com/a.zip"},
        {"id":"m","name":"Société de transport de Montréal","place":"Montréal, Québec","country":"CA","static":"https://example.com/m.zip","trip_updates":"https://example.com/m.pb","alerts":"https://example.com/m-alerts.pb"},
        {"id":"p","name":"Portland Streetcar","place":"Portland, Oregon","country":"US","static":"https://example.com/p.zip"},
        {"id":"t","name":"TriMet","place":"Portland, Oregon","country":"US","static":"https://example.com/t.zip","trip_updates":"https://example.com/t.pb"},
        {"id":"x","name":"Transport for Exampleshire","place":"","country":"GB","static":"https://example.com/x.zip"}
    ]"#;

    fn ids(query: &str, country: Option<&str>) -> Vec<String> {
        search(&parse(SAMPLE), query, country, 10)
            .into_iter()
            .map(|f| f.id)
            .collect()
    }

    #[test]
    fn finds_agencies_by_the_start_of_words_in_their_name_or_place() {
        assert_eq!(ids("portland", None), ["t", "p"]);
        assert_eq!(ids("  Port  ORE ", None), ["t", "p"]);
        assert_eq!(ids("streetcar portland", None), ["p"]);
        // Not the middle of a word: "Transport".
        assert_eq!(ids("port", None), ["t", "p"]);
        assert_eq!(ids("montreal", None), ["m"]);
        assert_eq!(ids("Québec société", None), ["m"]);
        // An accent typed as its own character.
        assert_eq!(ids("que\u{301}bec", None), ["m"]);
        assert_eq!(ids("nowhere", None), [] as [&str; 0]);
        // Punctuation typed around a word, or alone.
        assert_eq!(ids("Portland, OR", None), ["t", "p"]);
        assert_eq!(ids("streetcar - portland", None), ["p"]);
    }

    #[test]
    fn folds_letters_and_apostrophes_riders_type_plainly() {
        assert_eq!(fold("Iași Constanța"), "iasi constanta");
        assert_eq!(fold("Saint Maryʼs"), fold("saint mary’s"));
        assert_eq!(fold("Saint Maryʼs"), "saint mary's");
    }

    #[test]
    fn lists_the_riders_country_first_then_agencies_with_predictions() {
        assert_eq!(ids("", None), ["m", "t", "a", "p", "x"]);
        assert_eq!(ids("", Some("us")), ["t", "p", "m", "a", "x"]);
        assert_eq!(ids("", Some("GB")), ["x", "m", "t", "a", "p"]);
        assert_eq!(search(&parse(SAMPLE), "", None, 2).len(), 2);
    }

    #[test]
    fn an_accented_name_is_listed_by_its_plain_letters() {
        let sample = r#"[
            {"id":"z","name":"Zurich Trams","place":"","country":"CH","static":"https://example.com/z.zip"},
            {"id":"i","name":"Île-de-France Mobilités","place":"","country":"FR","static":"https://example.com/i.zip"},
            {"id":"h","name":"Helsinki Transit","place":"","country":"FI","static":"https://example.com/h.zip"}
        ]"#;
        let found = search(&parse(sample), "", None, 10);
        let ids: Vec<&str> = found.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(ids, ["h", "i", "z"]);
    }

    #[test]
    fn an_agency_comes_with_the_feeds_to_set_up() {
        let found = search(&parse(SAMPLE), "montreal", None, 1);
        assert_eq!(
            found,
            [CatalogFeed {
                id: "m".into(),
                name: "Société de transport de Montréal".into(),
                place: "Montréal, Québec".into(),
                country: "CA".into(),
                has_realtime: true,
                config: FeedConfig {
                    static_url: "https://example.com/m.zip".into(),
                    trip_updates_url: Some("https://example.com/m.pb".into()),
                    headers: Vec::new(),
                    alerts_url: Some("https://example.com/m-alerts.pb".into()),
                },
            }]
        );
    }

    #[test]
    fn the_bundled_snapshot_is_readable_and_its_links_are_ones_the_app_fetches() {
        let all = find_feeds(String::new(), None, u32::MAX);
        assert!(all.len() > 1000, "{}", all.len());
        let mut ids: Vec<&str> = all.iter().map(|f| f.id.as_str()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), all.len());
        for feed in &all {
            assert!(!feed.name.trim().is_empty(), "{}", feed.id);
            assert_eq!(feed.country.len(), 2, "{}", feed.id);
            let c = &feed.config;
            let links = [
                Some(&c.static_url),
                c.trip_updates_url.as_ref(),
                c.alerts_url.as_ref(),
            ];
            for link in links.into_iter().flatten() {
                assert!(link.starts_with("https://"), "{}: {link}", feed.id);
                assert!(matches!(Source::parse(link), Ok(Source::Http(_))), "{link}");
            }
        }
        // Seattle, by name.
        let seattle = find_feeds("king county metro".into(), Some("US".into()), 1);
        assert!(seattle[0].has_realtime);
    }
}
