//! Ad and tracker blocking.
//!
//! Three layers work together:
//!   1. A list of blocked domains (built in + your own `blocklist.txt`).
//!   2. A script (`blocker.js`) injected into every page and iframe that stops
//!      requests to those domains.
//!   3. A check in Rust that stops navigations to those domains.

use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    fs,
    path::Path,
};

const DEFAULT_LIST: &str = include_str!("blocklist_default.txt");
const SCRIPT_TEMPLATE: &str = include_str!("blocker.js");

const USER_LIST_TEMPLATE: &str = "\
# Your own blocked domains. One per line. Lines starting with # are ignored.
# A domain also blocks all of its subdomains.
#
# You can also paste a whole \"hosts\" format blocklist here, for example from
# https://github.com/StevenBlack/hosts (lines like: 0.0.0.0 ads.example.com).
# Note: every domain is loaded into every page, so very large lists use memory.
#
# Example:
# ads.annoying-site.com
";

pub struct Blocker {
    /// `Cell` lets us flip this on and off even though the blocker is shared.
    enabled: Cell<bool>,
    domains: HashSet<String>,
    /// Sites where the user switched the blocker off.
    exempt: RefCell<HashSet<String>>,
    /// The site the active tab is on (only for the Rust-side navigation check).
    current: RefCell<String>,
}

impl Blocker {
    /// Load the built-in list plus the user's `blocklist.txt` (created on first run).
    pub fn load(data_dir: &Path, enabled: bool) -> Self {
        let user_path = data_dir.join("blocklist.txt");
        if !user_path.exists() {
            let _ = fs::write(&user_path, USER_LIST_TEMPLATE);
        }
        let user = fs::read_to_string(&user_path).unwrap_or_default();
        Self::from_lists(enabled, &[DEFAULT_LIST, &user])
    }

    fn from_lists(enabled: bool, lists: &[&str]) -> Self {
        let mut domains = HashSet::new();
        for text in lists {
            for line in text.lines() {
                if let Some(domain) = parse_line(line) {
                    domains.insert(domain);
                }
            }
        }
        Blocker {
            enabled: Cell::new(enabled),
            domains,
            exempt: RefCell::new(HashSet::new()),
            current: RefCell::new(String::new()),
        }
    }

    pub fn set_exempt(&self, hosts: &[String]) {
        *self.exempt.borrow_mut() = hosts.iter().cloned().collect();
    }

    /// Tell the blocker which site is on screen.
    pub fn set_current(&self, url: &str) {
        *self.current.borrow_mut() = host_of(url).unwrap_or("").to_ascii_lowercase();
    }

    pub fn enabled(&self) -> bool {
        self.enabled.get()
    }

    pub fn set_enabled(&self, on: bool) {
        self.enabled.set(on);
    }

    /// "a.b.example.com" is blocked if it, or any parent domain, is on the list.
    fn host_blocked(&self, host: &str) -> bool {
        let mut host = host.to_ascii_lowercase();
        loop {
            if self.domains.contains(&host) {
                return true;
            }
            match host.split_once('.') {
                Some((_, parent)) => host = parent.to_string(),
                None => return false,
            }
        }
    }

    pub fn url_blocked(&self, url: &str) -> bool {
        self.enabled.get()
            && !self.exempt.borrow().contains(&*self.current.borrow())
            && host_of(url).is_some_and(|host| self.host_blocked(host))
    }

    /// The JavaScript to inject into pages, or `None` when blocking is off.
    pub fn script(&self) -> Option<String> {
        if !self.enabled.get() {
            return None;
        }
        let list: Vec<&str> = self.domains.iter().map(String::as_str).collect();
        let json = serde_json::to_string(&list).ok()?;
        let exempt: Vec<String> = self.exempt.borrow().iter().cloned().collect();
        let exempt = serde_json::to_string(&exempt).ok()?;
        Some(SCRIPT_TEMPLATE.replace("__DOMAINS__", &json).replace("__EXEMPT__", &exempt))
    }
}

/// Pull the domain out of one line of a blocklist. Accepts both plain
/// ("example.com") and hosts-file ("0.0.0.0 example.com") lines.
fn parse_line(line: &str) -> Option<String> {
    let line = line.split('#').next()?.trim();
    let token = line.split_whitespace().last()?;
    let domain = token.trim_start_matches("*.").to_ascii_lowercase();
    let valid = !domain.is_empty()
        && domain
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'_');
    let reserved = matches!(
        domain.as_str(),
        "localhost" | "localhost.localdomain" | "local" | "broadcasthost" | "0.0.0.0"
    );
    (valid && !reserved).then_some(domain)
}

/// Extract the host name from a URL: "https://user@a.b.com:8080/x?y" -> "a.b.com".
pub fn host_of(url: &str) -> Option<&str> {
    let rest = url.split_once("://")?.1;
    let authority = rest.split(['/', '?', '#']).next()?;
    let authority = authority.rsplit('@').next()?;
    if authority.starts_with('[') {
        return None; // IPv6 address
    }
    authority.split(':').next()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_hosts() {
        assert_eq!(host_of("https://a.b.com/x?y#z"), Some("a.b.com"));
        assert_eq!(host_of("http://u:p@a.com:8080/"), Some("a.com"));
        assert_eq!(host_of("http://a.com?x=1"), Some("a.com"));
        assert_eq!(host_of("about:blank"), None);
        assert_eq!(host_of("http://[::1]:80/"), None);
    }

    #[test]
    fn parses_list_lines() {
        assert_eq!(parse_line("Example.COM"), Some("example.com".into()));
        assert_eq!(parse_line("0.0.0.0 ads.example.com # note"), Some("ads.example.com".into()));
        assert_eq!(parse_line("127.0.0.1 localhost"), None);
        assert_eq!(parse_line("# comment"), None);
        assert_eq!(parse_line("https://evil.com/path"), None);
        assert_eq!(parse_line("*.tracker.net"), Some("tracker.net".into()));
        assert_eq!(parse_line(""), None);
    }

    #[test]
    fn matches_subdomains_but_not_lookalikes() {
        let b = Blocker::from_lists(true, &["doubleclick.net\n"]);
        assert!(b.url_blocked("https://doubleclick.net/x"));
        assert!(b.url_blocked("https://ad.g.doubleclick.net/x"));
        assert!(!b.url_blocked("https://notdoubleclick.net/x"));
        assert!(!b.url_blocked("https://doubleclick.net.example.org/x"));
        assert!(!b.url_blocked("https://example.com/"));
    }

    #[test]
    fn disabled_blocks_nothing() {
        let b = Blocker::from_lists(false, &["doubleclick.net\n"]);
        assert!(!b.url_blocked("https://doubleclick.net/x"));
        assert!(b.script().is_none());
    }

    #[test]
    fn default_list_loads() {
        let b = Blocker::from_lists(true, &[DEFAULT_LIST]);
        assert!(b.url_blocked("https://securepubads.g.doubleclick.net/tag.js"));
        assert!(b.script().unwrap().contains("doubleclick.net"));
    }
}
