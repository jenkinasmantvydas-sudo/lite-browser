//! Helpers for addresses (URLs): which ones are normal web pages, which are the
//! browser's own pages (lite://history and friends), and how typed text becomes
//! an address.

/// The browser's own pages.
pub const PAGES: &[&str] = &["bookmarks", "history", "downloads", "sets", "settings"];

/// How an internal page is written in the address bar and in saved files.
pub fn canonical(page: &str) -> String {
    format!("lite://{page}")
}

/// How the web view itself addresses our pages on this operating system.
#[cfg(windows)]
const REAL_PREFIX: &str = "http://lite.localhost/";
#[cfg(not(windows))]
const REAL_PREFIX: &str = "lite://localhost/";

fn page_from(rest: &str) -> Option<&'static str> {
    let name = rest.split(['/', '?', '#']).next()?;
    PAGES.iter().copied().find(|p| *p == name)
}

/// "lite://history" (or the real address of that page) -> Some("history").
pub fn internal_page(url: &str) -> Option<&'static str> {
    page_from(
        url.strip_prefix(REAL_PREFIX)
            .or_else(|| url.strip_prefix("lite://"))?,
    )
}

/// Only the REAL address counts as proof that a message came from one of our
/// own pages. (A web page can't be served from it.)
pub fn trusted_page(url: &str) -> Option<&'static str> {
    page_from(url.strip_prefix(REAL_PREFIX)?)
}

/// Real address of an internal page -> the short "lite://..." spelling.
/// Any other address is returned unchanged.
pub fn to_canonical(url: &str) -> String {
    match url.strip_prefix(REAL_PREFIX).and_then(page_from) {
        Some(page) => canonical(page),
        None => url.to_string(),
    }
}

/// "lite://history" -> the address the web view must load. Other addresses unchanged.
pub fn to_real(url: &str) -> String {
    match internal_page(url) {
        Some(page) => format!("{REAL_PREFIX}{page}"),
        None => url.to_string(),
    }
}

pub fn is_web_url(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}

/// Turn whatever was typed into an address: a web address, one of our pages,
/// or a search (using `search`).
pub fn normalize_input(input: &str, home: &str, search: impl Fn(&str) -> String) -> String {
    let s = input.trim();
    if s.is_empty() {
        return home.to_string();
    }
    if let Some(page) = internal_page(s) {
        return canonical(page);
    }
    if is_web_url(s) || s == "about:blank" {
        return s.to_string();
    }
    let is_local = s.starts_with("localhost") || s.starts_with("127.0.0.1");
    let looks_like_address = !s.contains(' ') && (s.contains('.') || is_local);
    if looks_like_address {
        // Local servers usually don't have HTTPS.
        let scheme = if is_local { "http" } else { "https" };
        format!("{scheme}://{s}")
    } else {
        search(s)
    }
}

/// Minimal URL-encoding so search text is safe inside a query string.
pub fn percent_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_search(q: &str) -> String {
        format!("SEARCH:{}", percent_encode(q))
    }

    #[test]
    fn typed_text_becomes_the_right_address() {
        let n = |s: &str| normalize_input(s, "https://home.example", fake_search);
        assert_eq!(n(""), "https://home.example");
        assert_eq!(n("  "), "https://home.example");
        assert_eq!(n("example.com"), "https://example.com");
        assert_eq!(n("http://example.com/a b"), "http://example.com/a b");
        assert_eq!(n("localhost:8000/x"), "http://localhost:8000/x");
        assert_eq!(n("rust lang"), "SEARCH:rust+lang");
        assert_eq!(n("cats"), "SEARCH:cats");
        assert_eq!(n("a&b=c"), "SEARCH:a%26b%3Dc");
        assert_eq!(n("lite://history"), "lite://history");
        assert_eq!(n("lite://nonsense"), "SEARCH:lite%3A%2F%2Fnonsense");
    }

    #[test]
    fn internal_pages_map_both_ways() {
        let real = to_real("lite://bookmarks");
        assert_eq!(to_canonical(&real), "lite://bookmarks");
        assert_eq!(internal_page(&real), Some("bookmarks"));
        assert_eq!(internal_page("lite://settings"), Some("settings"));
        assert_eq!(internal_page("https://example.com/history"), None);
        assert_eq!(to_real("https://example.com"), "https://example.com");
        assert_eq!(to_canonical("https://example.com"), "https://example.com");
    }

    #[test]
    fn only_the_real_address_is_trusted() {
        assert_eq!(trusted_page(&to_real("lite://history")), Some("history"));
        // The short spelling is only for the address bar, never proof of origin.
        assert_eq!(trusted_page("lite://history"), None);
        assert_eq!(trusted_page("https://evil.example/history"), None);
        assert_eq!(trusted_page("lite://localhostevil/history"), None);
        assert_eq!(trusted_page("http://lite.localhost.evil.com/history"), None);
    }
}
