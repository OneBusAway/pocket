//! Companies that host real-time feeds for many agencies at links of one
//! shape, so a rider gives only the agency's name there and a key.

use crate::config::{FeedKey, KeyPlacement};

/// An agency's real-time feeds, and the key they need.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RealtimeFeeds {
    pub trip_updates_url: Option<String>,
    pub alerts_url: Option<String>,
    pub key: Option<FeedKey>,
}

/// Swiftly's feeds for the agency it calls `agency_id` ("nctd",
/// "detroit-smartbus"), with `key` as its `Authorization` header.
#[uniffi::export]
pub fn swiftly_realtime(agency_id: String, key: String) -> RealtimeFeeds {
    // One path segment, whatever was typed.
    let agency: String = agency_id
        .trim()
        .bytes()
        .map(|b| match b {
            b if b.is_ascii_alphanumeric() || b"-._~".contains(&b) => (b as char).to_string(),
            b => format!("%{b:02X}"),
        })
        .collect();
    let feed = |name: &str| format!("https://api.goswift.ly/real-time/{agency}/{name}");
    RealtimeFeeds {
        trip_updates_url: Some(feed("gtfs-rt-trip-updates")),
        alerts_url: Some(feed("gtfs-rt-alerts/v2")),
        key: Some(FeedKey {
            placement: KeyPlacement::Header,
            name: "Authorization".into(),
            value: key.trim().into(),
        }),
    }
}

/// Swiftly's name for the agency whose feed `link` is, if it's one of
/// Swiftly's: to show feeds already set up as "Swiftly" and its agency.
#[uniffi::export]
pub fn swiftly_agency(link: String) -> Option<String> {
    let link = link.trim();
    let rest = ["https://", "http://"].iter().find_map(|scheme| {
        link.get(..scheme.len())?
            .eq_ignore_ascii_case(scheme)
            .then(|| &link[scheme.len()..])
    })?;
    let (host, path) = rest.split_once('/')?;
    if !host.eq_ignore_ascii_case("api.goswift.ly") {
        return None;
    }
    let agency = path.strip_prefix("real-time/")?.split('/').next()?;
    (!agency.is_empty()).then(|| agency.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swiftly_needs_only_the_agency_and_a_key() {
        let feeds = swiftly_realtime(" nctd ".into(), " k3y\n".into());
        assert_eq!(
            feeds.trip_updates_url.as_deref(),
            Some("https://api.goswift.ly/real-time/nctd/gtfs-rt-trip-updates")
        );
        assert_eq!(
            feeds.alerts_url.as_deref(),
            Some("https://api.goswift.ly/real-time/nctd/gtfs-rt-alerts/v2")
        );
        assert_eq!(
            feeds.key,
            Some(FeedKey {
                placement: KeyPlacement::Header,
                name: "Authorization".into(),
                value: "k3y".into(),
            })
        );
    }

    #[test]
    fn a_swiftly_link_names_its_agency() {
        let feeds = swiftly_realtime("nctd".into(), "k".into());
        for link in [feeds.trip_updates_url, feeds.alerts_url] {
            assert_eq!(swiftly_agency(link.unwrap()), Some("nctd".into()));
        }
        assert_eq!(
            swiftly_agency(" HTTPS://API.GOSWIFT.LY/real-time/abq-ride/gtfs-rt-alerts/ ".into()),
            Some("abq-ride".into())
        );
        for other in [
            "https://example.com/real-time/nctd/gtfs-rt-trip-updates",
            "https://api.goswift.ly/info/nctd",
            "https://api.goswift.ly/real-time/",
            "api.goswift.ly/real-time/nctd/x",
            "",
        ] {
            assert_eq!(swiftly_agency(other.into()), None, "{other}");
        }
    }

    #[test]
    fn an_agency_typed_oddly_stays_one_part_of_the_link() {
        let feeds = swiftly_realtime("a/b?c".into(), "k".into());
        assert_eq!(
            feeds.trip_updates_url.as_deref(),
            Some("https://api.goswift.ly/real-time/a%2Fb%3Fc/gtfs-rt-trip-updates")
        );
    }
}
