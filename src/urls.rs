//! Helpers for addresses (URLs): which ones are normal web pages, which are the
//! browser's own pages (lite://history and friends), and how typed text becomes
//! an address.

/// The browser's own pages.
pub const PAGES: &[&str] = &["newtab", "bookmarks", "history", "downloads", "sets", "memory", "settings"];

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

/// Parameters that only exist to follow you around. (`blocker`-style list; the
/// link-cleaning script in main.rs uses the same names, keep them in sync.)
const TRACKING_PARAMS: [&str; 16] = [
    "fbclid", "gclid", "dclid", "gbraid", "wbraid", "msclkid", "yclid", "igshid", "mc_eid",
    "mc_cid", "_ga", "_gl", "twclid", "ttclid", "li_fat_id", "vero_id",
];

fn is_tracking_param(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with("utm_") || TRACKING_PARAMS.contains(&name.as_str())
}

/// Remove tracking parameters. Returns `None` when there was nothing to remove.
pub fn strip_tracking(url: &str) -> Option<String> {
    if !is_web_url(url) {
        return None;
    }
    let (before_hash, hash) = match url.split_once('#') {
        Some((a, b)) => (a, Some(b)),
        None => (url, None),
    };
    let (base, query) = before_hash.split_once('?')?;
    let kept: Vec<&str> = query
        .split('&')
        .filter(|p| !p.is_empty() && !is_tracking_param(p.split('=').next().unwrap_or("")))
        .collect();
    if kept.len() == query.split('&').filter(|p| !p.is_empty()).count() {
        return None;
    }
    let mut out = base.to_string();
    if !kept.is_empty() {
        out.push('?');
        out.push_str(&kept.join("&"));
    }
    if let Some(h) = hash {
        out.push('#');
        out.push_str(h);
    }
    Some(out)
}

/// Hosts that normally have no HTTPS (your own computer, home network).
fn is_local_host(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    if host == "localhost" || host.ends_with(".localhost") || host.ends_with(".local") || !host.contains('.') {
        return true;
    }
    let parts: Vec<u32> = host.split('.').filter_map(|p| p.parse().ok()).collect();
    if parts.len() == 4 {
        return parts[0] == 10
            || parts[0] == 127
            || (parts[0] == 192 && parts[1] == 168)
            || (parts[0] == 172 && (16..=31).contains(&parts[1]));
    }
    false
}

/// "http://example.com/x" -> "https://example.com/x" (never for local addresses).
pub fn upgrade_https(url: &str) -> Option<String> {
    let rest = url.strip_prefix("http://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?.split(':').next()?;
    if is_local_host(host) || authority.contains(':') {
        return None; // a custom port almost never speaks HTTPS
    }
    Some(format!("https://{rest}"))
}

pub fn is_web_url(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}

/// Turn whatever was typed into an address: a web address, one of our pages,
/// or a search (using `search`).
/// Type "yt cats" or "w rust" in the address bar to search that site directly.
pub const SHORTCUTS: &[(&str, &str, &str)] = &[
    ("g", "Google", "https://www.google.com/search?q=%s"),
    ("ddg", "DuckDuckGo", "https://duckduckgo.com/?q=%s"),
    ("b", "Bing", "https://www.bing.com/search?q=%s"),
    ("yt", "YouTube", "https://www.youtube.com/results?search_query=%s"),
    ("w", "Wikipedia", "https://en.wikipedia.org/w/index.php?search=%s"),
    ("gh", "GitHub", "https://github.com/search?q=%s"),
    ("r", "Reddit", "https://www.reddit.com/search/?q=%s"),
    ("a", "Amazon", "https://www.amazon.com/s?k=%s"),
    ("maps", "Google Maps", "https://www.google.com/maps/search/%s"),
];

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
    if let Some((word, rest)) = s.split_once(' ') {
        let rest = rest.trim();
        if let Some(found) = SHORTCUTS.iter().find(|x| x.0.eq_ignore_ascii_case(word)) {
            if !rest.is_empty() {
                return found.2.replace("%s", &percent_encode(rest));
            }
        }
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

    #[test]
    fn tracking_parameters_are_removed() {
        assert_eq!(
            strip_tracking("https://a.com/p?id=7&utm_source=x&fbclid=abc#top").as_deref(),
            Some("https://a.com/p?id=7#top")
        );
        assert_eq!(strip_tracking("https://a.com/p?utm_medium=x").as_deref(), Some("https://a.com/p"));
        assert_eq!(strip_tracking("https://a.com/p?id=7&q=utm_source"), None);
        assert_eq!(strip_tracking("https://a.com/p"), None);
        assert_eq!(strip_tracking("lite://history"), None);
    }

    #[test]
    fn http_is_upgraded_except_for_local_addresses() {
        assert_eq!(upgrade_https("http://example.com/a?b=1").as_deref(), Some("https://example.com/a?b=1"));
        assert_eq!(upgrade_https("https://example.com"), None);
        assert_eq!(upgrade_https("http://localhost:8000/x"), None);
        assert_eq!(upgrade_https("http://192.168.1.5/router"), None);
        assert_eq!(upgrade_https("http://nas/files"), None);
        assert_eq!(upgrade_https("http://example.com:8080/"), None);
    }

    #[test]
    fn search_shortcuts() {
        let search = |q: &str| format!("SEARCH:{q}");
        assert_eq!(
            normalize_input("yt lo-fi beats", "home", search),
            "https://www.youtube.com/results?search_query=lo-fi+beats"
        );
        assert_eq!(normalize_input("W Rust lang", "home", search), "https://en.wikipedia.org/w/index.php?search=Rust+lang");
        assert_eq!(normalize_input("yt", "home", search), "SEARCH:yt"); // no words after it
        assert_eq!(normalize_input("hello world", "home", search), "SEARCH:hello world");
    }
}
