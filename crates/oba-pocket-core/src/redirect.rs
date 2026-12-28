//! Following HTTP redirects, for platforms whose HTTP client won't do it
//! safely by itself.
//!
//! Pure string work on URLs; the platform makes the requests, with
//! [`Redirects`] keeping track. A feed URL that answers 301/302/303/307/308
//! (to a CDN, say) is followed for at most [`MAX_REDIRECTS`] hops, never
//! from `https` down to `http`, and the feed's custom headers (API keys) go
//! only to the origin they were set up for (or its move up to `https`).
//!
//! The URL handling is a deliberate subset of RFC 3986, enough for the
//! `Location` headers feed servers send: absolute, scheme-relative,
//! absolute-path, query-only, fragment-only, and plain relative paths.
//! `.` and `..` path segments are resolved as RFC 3986 requires.

use alloc::format;
use alloc::string::String;

/// The most redirects to follow for one feed request before giving up.
pub const MAX_REDIRECTS: usize = 5;

/// One feed request's trip through its redirects.
#[derive(Debug, Clone)]
pub struct Redirects {
    /// The URL the feed was set up with, whose origin its headers are for.
    start: String,
    at: String,
    hops: usize,
}

/// Why a redirect isn't followed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// More than [`MAX_REDIRECTS`].
    TooMany,
    /// No usable `Location`, a scheme other than `http` or `https`, or a
    /// step down from `https` to `http`.
    Unusable,
}

impl core::fmt::Display for Refused {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Refused::TooMany => write!(f, "more than {MAX_REDIRECTS} redirects"),
            Refused::Unusable => f.write_str("redirect not followed"),
        }
    }
}

impl Redirects {
    pub fn new(url: &str) -> Redirects {
        Redirects {
            start: String::from(url),
            at: String::from(url),
            hops: 0,
        }
    }

    /// The URL to request next.
    pub fn url(&self) -> &str {
        &self.at
    }

    /// Whether the request to [`url`](Self::url) may carry the feed's
    /// custom headers: only on the origin they were set up for (or that
    /// origin moved up from `http` to `https`).
    pub fn send_headers(&self) -> bool {
        // The URL as set up always gets its headers, even one this
        // module's parser doesn't understand.
        self.hops == 0 || keeps_headers(&self.start, &self.at)
    }

    /// Moves on to where a redirect status's `Location` leads. On an error
    /// the URL stays as it was.
    pub fn follow(&mut self, location: &str) -> Result<(), Refused> {
        if self.hops >= MAX_REDIRECTS {
            return Err(Refused::TooMany);
        }
        self.at = target(&self.at, location).ok_or(Refused::Unusable)?;
        self.hops += 1;
        Ok(())
    }
}

/// Whether `status` is a redirect to follow.
pub fn is_redirect(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

/// Where a redirect from `from` with `Location: location` leads, as an
/// absolute URL. `None` for a redirect not to follow: an empty or
/// unusable `Location`, a scheme other than `http` or `https`, or a step
/// down from `https` to `http`.
fn target(from: &str, location: &str) -> Option<String> {
    let location = location.trim();
    if location.is_empty() {
        return None;
    }
    let base = Url::parse(from)?;
    let origin = format!("{}://{}", base.scheme, base.authority);
    let (scheme, to) = if let Some(rest) = location.strip_prefix("//") {
        (base.scheme, format!("{}://{rest}", base.scheme))
    } else if let Some(url) = Url::parse(location) {
        (url.scheme, String::from(location))
    } else if location.starts_with('/') {
        (base.scheme, format!("{origin}{location}"))
    } else if location.starts_with('?') {
        (base.scheme, format!("{origin}{}{location}", base.path))
    } else if location.starts_with('#') {
        (
            base.scheme,
            format!("{origin}{}{}{location}", base.path, base.query),
        )
    } else if location
        .split(['/', '?', '#'])
        .next()
        .is_some_and(|s| s.contains(':'))
    {
        // Another scheme (ftp://, mailto:): not one to follow.
        return None;
    } else {
        // A relative path: replaces the last segment of the base's path.
        let dir = base.path.rfind('/').map_or("/", |i| &base.path[..=i]);
        (base.scheme, format!("{origin}{dir}{location}"))
    };
    if base.scheme.eq_ignore_ascii_case("https") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let to = normalize_url_path(&to);
    // A host or port that won't parse ("//:x", "//h:abc") isn't one to try.
    Url::parse(&to)?;
    Some(escape(&to))
}

/// Resolves `.` and `..` segments in the path part of an absolute `url`,
/// leaving its authority, query, and fragment alone.
fn normalize_url_path(url: &str) -> String {
    let Some(scheme_end) = url.find("://") else {
        return String::from(url);
    };
    let after = scheme_end + 3;
    let path_start = match url[after..].find(['/', '?', '#']) {
        Some(i) if url.as_bytes()[after + i] == b'/' => after + i,
        _ => return String::from(url),
    };
    let path_end = url[path_start..]
        .find(['?', '#'])
        .map_or(url.len(), |i| path_start + i);
    format!(
        "{}{}{}",
        &url[..path_start],
        remove_dot_segments(&url[path_start..path_end]),
        &url[path_end..]
    )
}

/// RFC 3986 section 5.2.4: removes `.` and `..` segments from a path.
fn remove_dot_segments(path: &str) -> String {
    let mut input = path;
    let mut output = String::with_capacity(path.len());
    while !input.is_empty() {
        if let Some(rest) = input.strip_prefix("../") {
            input = rest;
        } else if let Some(rest) = input.strip_prefix("./") {
            input = rest;
        } else if input.starts_with("/./") {
            input = &input[2..];
        } else if input == "/." {
            input = "/";
        } else if input.starts_with("/../") || input == "/.." {
            input = if input == "/.." { "/" } else { &input[3..] };
            let cut = output.rfind('/').unwrap_or(0);
            output.truncate(cut);
        } else if input == "." || input == ".." {
            input = "";
        } else {
            let start = usize::from(input.starts_with('/'));
            let end = input[start..].find('/').map_or(input.len(), |i| start + i);
            output.push_str(&input[..end]);
            input = &input[end..];
        }
    }
    output
}

/// `url` with spaces, control characters, non-ASCII bytes, and `<`, `>`,
/// and `` ` `` percent-encoded, as some servers send them raw in `Location`
/// and an HTTP client won't put them on the request line.
fn escape(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    for b in url.bytes() {
        if b <= b' ' || b >= 0x7f || matches!(b, b'<' | b'>' | b'`') {
            out.push_str(&format!("%{b:02X}"));
        } else {
            out.push(char::from(b));
        }
    }
    out
}

/// Whether `a` and `b` have the same origin (scheme, host, and port), so a
/// request to `b` may carry headers that were set up for `a`.
fn same_origin(a: &str, b: &str) -> bool {
    match (Url::parse(a), Url::parse(b)) {
        (Some(a), Some(b)) => {
            a.scheme.eq_ignore_ascii_case(b.scheme)
                && a.host.eq_ignore_ascii_case(b.host)
                && a.port == b.port
        }
        _ => false,
    }
}

/// Whether a request redirected from `start` to `at` may carry the custom
/// headers set up for `start`: on the same origin, or that origin moved up
/// from `http` to `https`. For platforms that follow redirects themselves.
pub fn keeps_headers(start: &str, at: &str) -> bool {
    same_origin(start, at) || upgraded(start, at)
}

/// Whether `b` is `a` moved from `http` up to `https` on the same host,
/// both on their default ports: a common redirect for feed links, and one
/// that only makes the headers safer.
fn upgraded(a: &str, b: &str) -> bool {
    match (Url::parse(a), Url::parse(b)) {
        (Some(a), Some(b)) => {
            a.scheme.eq_ignore_ascii_case("http")
                && b.scheme.eq_ignore_ascii_case("https")
                && a.host.eq_ignore_ascii_case(b.host)
                && a.port == 80
                && b.port == 443
        }
        _ => false,
    }
}

/// An absolute `http` or `https` URL, split.
struct Url<'a> {
    scheme: &'a str,
    /// Host and optional port (any user info dropped).
    authority: &'a str,
    host: &'a str,
    /// With the scheme's default filled in.
    port: u16,
    /// From the first `/` to before any `?` or `#`; may be empty.
    path: &'a str,
    /// From any `?` to before any `#`; may be empty.
    query: &'a str,
}

impl<'a> Url<'a> {
    fn parse(url: &'a str) -> Option<Url<'a>> {
        let (scheme, rest) = url.split_once("://")?;
        let default_port = if scheme.eq_ignore_ascii_case("https") {
            443
        } else if scheme.eq_ignore_ascii_case("http") {
            80
        } else {
            return None;
        };
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let authority = &rest[..end];
        let authority = authority.rsplit_once('@').map_or(authority, |(_, a)| a);
        // An IPv6 literal is bracketed: [::1]:8080.
        let host_end = if authority.starts_with('[') {
            authority.find(']').map_or(authority.len(), |i| i + 1)
        } else {
            0
        };
        let (host, port) = match authority[host_end..].rfind(':') {
            Some(i) => {
                let i = host_end + i;
                // An empty port ("host:") means the default (RFC 3986).
                let port = match &authority[i + 1..] {
                    "" => default_port,
                    p => p.parse().ok()?,
                };
                (&authority[..i], port)
            }
            None => (authority, default_port),
        };
        if host.is_empty() {
            return None;
        }
        let rest = &rest[end..];
        let path_end = rest.find(['?', '#']).unwrap_or(rest.len());
        let query_end = rest.find('#').unwrap_or(rest.len()).max(path_end);
        Some(Url {
            scheme,
            authority,
            host,
            port,
            path: &rest[..path_end],
            query: &rest[path_end..query_end],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FROM: &str = "https://feeds.example.com/rt/tripupdates.pb?key=1#x";

    #[test]
    fn redirect_statuses() {
        for s in [301, 302, 303, 307, 308] {
            assert!(is_redirect(s), "{s}");
        }
        for s in [200, 204, 300, 304, 305, 400, 404, 500] {
            assert!(!is_redirect(s), "{s}");
        }
    }

    #[test]
    fn absolute_locations_are_used_as_they_are() {
        assert_eq!(
            target(FROM, "https://cdn.example.net/a/b.pb").as_deref(),
            Some("https://cdn.example.net/a/b.pb")
        );
        assert_eq!(
            target("http://a.example/x", " http://b.example/y ").as_deref(),
            Some("http://b.example/y")
        );
    }

    #[test]
    fn relative_locations_resolve_against_the_request_url() {
        assert_eq!(
            target(FROM, "//cdn.example.net/b.pb").as_deref(),
            Some("https://cdn.example.net/b.pb")
        );
        assert_eq!(
            target(FROM, "/v2/tripupdates.pb").as_deref(),
            Some("https://feeds.example.com/v2/tripupdates.pb")
        );
        assert_eq!(
            target(FROM, "tripupdates2.pb").as_deref(),
            Some("https://feeds.example.com/rt/tripupdates2.pb")
        );
        assert_eq!(
            target(FROM, "?key=2").as_deref(),
            Some("https://feeds.example.com/rt/tripupdates.pb?key=2")
        );
        assert_eq!(
            target(FROM, "#y").as_deref(),
            Some("https://feeds.example.com/rt/tripupdates.pb?key=1#y")
        );
        // A colon in the query or fragment doesn't make it a scheme.
        assert_eq!(
            target(FROM, "tripupdates2.pb?at=12:00").as_deref(),
            Some("https://feeds.example.com/rt/tripupdates2.pb?at=12:00")
        );
        assert_eq!(
            target(FROM, "tripupdates2.pb#t=1:2").as_deref(),
            Some("https://feeds.example.com/rt/tripupdates2.pb#t=1:2")
        );
        // Raw spaces and non-ASCII are percent-encoded.
        assert_eq!(
            target(FROM, "/a b/caf\u{e9}.pb").as_deref(),
            Some("https://feeds.example.com/a%20b/caf%C3%A9.pb")
        );
        assert_eq!(
            target(FROM, "/<a>`b`.pb").as_deref(),
            Some("https://feeds.example.com/%3Ca%3E%60b%60.pb")
        );
        assert_eq!(
            target("https://feeds.example.com", "x.pb").as_deref(),
            Some("https://feeds.example.com/x.pb")
        );
        assert_eq!(
            target("https://u:p@feeds.example.com:8443/a/b", "/c").as_deref(),
            Some("https://feeds.example.com:8443/c")
        );
        // Dot segments are resolved before the request is made.
        assert_eq!(
            target(FROM, "../feed.pb").as_deref(),
            Some("https://feeds.example.com/feed.pb")
        );
        assert_eq!(
            target(FROM, "./feed.pb?key=2").as_deref(),
            Some("https://feeds.example.com/rt/feed.pb?key=2")
        );
        assert_eq!(
            target(FROM, "/v2/../feed.pb").as_deref(),
            Some("https://feeds.example.com/feed.pb")
        );
        assert_eq!(
            target(FROM, "../../../../feed.pb").as_deref(),
            Some("https://feeds.example.com/feed.pb")
        );
        assert_eq!(
            target(FROM, "https://cdn.example.net/a/../b.pb").as_deref(),
            Some("https://cdn.example.net/b.pb")
        );
    }

    #[test]
    fn redirects_not_to_follow() {
        assert_eq!(target(FROM, ""), None);
        assert_eq!(target(FROM, "   "), None);
        // Never from https down to http, where the key would go in the clear.
        assert_eq!(
            target(FROM, "http://feeds.example.com/rt/tripupdates.pb"),
            None
        );
        assert_eq!(target(FROM, "ftp://feeds.example.com/x"), None);
        assert_eq!(target(FROM, "mailto:someone@example.com"), None);
        assert_eq!(target("not a url", "/x"), None);
        assert_eq!(target(FROM, "///x"), None);
        assert_eq!(target(FROM, "//cdn.example.net:abc/x"), None);
        // Up from http to https is fine.
        assert_eq!(
            target("http://a.example/x", "https://a.example/x").as_deref(),
            Some("https://a.example/x")
        );
    }

    #[test]
    fn origins() {
        assert!(same_origin(FROM, "https://feeds.example.com/other"));
        assert!(same_origin(FROM, "https://FEEDS.example.com:443/other"));
        assert!(same_origin("http://a.example/x", "http://a.example:80/y"));
        assert!(same_origin("http://[::1]:8080/x", "http://[::1]:8080/y"));
        assert!(!same_origin(FROM, "https://cdn.example.net/other"));
        assert!(!same_origin(FROM, "https://feeds.example.com:8443/other"));
        assert!(!same_origin("http://a.example/x", "https://a.example/x"));
        assert!(!same_origin("http://[::1]:8080/x", "http://[::1]:8081/x"));
        // Not fooled by user info that looks like the host.
        assert!(!same_origin(
            FROM,
            "https://feeds.example.com@evil.example/x"
        ));
        assert!(!same_origin("garbage", "garbage"));
    }

    #[test]
    fn redirects_follow_up_to_the_limit_and_keep_headers_on_the_origin() {
        let mut r = Redirects::new("https://feeds.example.com/rt.pb");
        assert_eq!(r.url(), "https://feeds.example.com/rt.pb");
        assert!(r.send_headers());
        r.follow("/v2/rt.pb").unwrap();
        assert_eq!(r.url(), "https://feeds.example.com/v2/rt.pb");
        assert!(r.send_headers());
        r.follow("https://cdn.example.net/rt.pb").unwrap();
        assert!(!r.send_headers(), "an API key must not go to the CDN");
        // Back to the feed's own origin: its headers again.
        r.follow("https://feeds.example.com/rt.pb").unwrap();
        assert!(r.send_headers());
        for _ in 3..MAX_REDIRECTS {
            r.follow("/again").unwrap();
        }
        assert_eq!(r.follow("/again"), Err(Refused::TooMany));
    }

    #[test]
    fn headers_survive_an_upgrade_to_https_on_the_same_host() {
        let mut r = Redirects::new("http://feeds.example.com/rt.pb");
        r.follow("https://feeds.example.com/rt.pb").unwrap();
        assert!(r.send_headers());
        let mut r = Redirects::new("http://feeds.example.com/rt.pb");
        r.follow("https://cdn.example.net/rt.pb").unwrap();
        assert!(!r.send_headers());
    }

    #[test]
    fn the_url_as_set_up_always_gets_its_headers() {
        assert!(Redirects::new("https://feeds.example.com:/rt.pb").send_headers());
    }

    #[test]
    fn an_empty_port_is_the_default_one() {
        let mut r = Redirects::new("https://feeds.example.com:/rt.pb");
        r.follow("/v2/rt.pb").unwrap();
        assert_eq!(r.url(), "https://feeds.example.com:/v2/rt.pb");
        assert!(r.send_headers());
    }

    #[test]
    fn a_refused_redirect_leaves_the_url_alone() {
        let mut r = Redirects::new("https://feeds.example.com/rt.pb");
        assert_eq!(
            r.follow("http://feeds.example.com/rt.pb"),
            Err(Refused::Unusable)
        );
        assert_eq!(r.follow(""), Err(Refused::Unusable));
        assert_eq!(r.url(), "https://feeds.example.com/rt.pb");
    }
}
