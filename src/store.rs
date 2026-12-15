//! Everything the browser remembers: settings, bookmarks, history, downloads and
//! saved sets of tabs. Each lives in its own small JSON file in the data folder.

use std::{
    fs,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{de::DeserializeOwned, Deserialize, Serialize};

use crate::urls::percent_encode;

// ---------------------------------------------------------------------------
// Search engines
// ---------------------------------------------------------------------------

pub struct Engine {
    pub key: &'static str,
    pub name: &'static str,
    /// Search address; `%s` is replaced by what you typed.
    pub search: &'static str,
    pub home: &'static str,
}

pub const ENGINES: &[Engine] = &[
    Engine {
        key: "duckduckgo",
        name: "DuckDuckGo",
        search: "https://duckduckgo.com/?q=%s",
        home: "https://duckduckgo.com",
    },
    Engine {
        key: "google",
        name: "Google",
        search: "https://www.google.com/search?q=%s",
        home: "https://www.google.com",
    },
    Engine {
        key: "bing",
        name: "Bing",
        search: "https://www.bing.com/search?q=%s",
        home: "https://www.bing.com",
    },
    Engine {
        key: "brave",
        name: "Brave Search",
        search: "https://search.brave.com/search?q=%s",
        home: "https://search.brave.com",
    },
    Engine {
        key: "startpage",
        name: "Startpage",
        search: "https://www.startpage.com/do/search?q=%s",
        home: "https://www.startpage.com",
    },
    Engine {
        key: "ecosia",
        name: "Ecosia",
        search: "https://www.ecosia.org/search?q=%s",
        home: "https://www.ecosia.org",
    },
];

fn engine(key: &str) -> &'static Engine {
    ENGINES.iter().find(|e| e.key == key).unwrap_or(&ENGINES[0])
}

/// A custom search address must be a web address containing `%s`.
pub fn valid_custom_search(url: &str) -> bool {
    (url.starts_with("http://") || url.starts_with("https://"))
        && url.contains("%s")
        && !url.contains(char::is_whitespace)
        && url.len() <= 500
}

/// "https://example.com/search?q=%s" -> "https://example.com"
fn origin_of(url: &str) -> String {
    let after_scheme = url.find("://").map_or(0, |i| i + 3);
    match url[after_scheme..].find(['/', '?', '#']) {
        Some(i) => url[..after_scheme + i].to_string(),
        None => url.to_string(),
    }
}

// ---------------------------------------------------------------------------
// Saved data
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone)]
pub struct Settings {
    /// Is the ad/tracker blocker on? (Missing setting = on.)
    #[serde(default = "yes")]
    pub blocker: bool,
    /// Key of the search engine, or "custom".
    #[serde(default = "default_engine")]
    pub engine: String,
    #[serde(default)]
    pub custom_search: String,
    /// "dark", "light" or "system".
    #[serde(default = "default_theme")]
    pub theme: String,
    /// Key of an entry in `ACCENTS`.
    #[serde(default = "default_accent")]
    pub accent: String,
    /// Remove tracking parameters (utm_*, fbclid ...) from links you open.
    #[serde(default = "yes")]
    pub strip_tracking: bool,
    /// Open http:// links as https://.
    #[serde(default = "yes")]
    pub https_upgrade: bool,
    /// Sites where the blocker is switched off.
    #[serde(default)]
    pub shield_off: Vec<String>,
    /// Zoom you chose per site (1.0 = 100% is not stored).
    #[serde(default)]
    pub site_zoom: std::collections::BTreeMap<String, f64>,
    /// "last" (restore tabs), "newtab" or "url".
    #[serde(default = "default_startup")]
    pub startup: String,
    #[serde(default)]
    pub startup_url: String,
}

fn default_startup() -> String {
    "last".to_string()
}

/// What the Tabs & memory page shows about one open tab.
#[derive(Serialize, Clone)]
pub struct TabInfo {
    pub id: u32,
    pub title: String,
    pub host: String,
    /// "active", "awake" or "asleep"
    pub state: &'static str,
    pub pinned: bool,
    pub private: bool,
    pub idle_secs: u64,
}

pub const THEMES: [&str; 6] = ["dark", "light", "system", "midnight", "ocean", "forest"];

/// (key, colour on dark backgrounds, colour on light backgrounds)
pub const ACCENTS: [(&str, &str, &str); 8] = [
    ("blue", "#8ab4f8", "#1a5fd0"),
    ("teal", "#5eead4", "#0f766e"),
    ("green", "#86efac", "#15803d"),
    ("yellow", "#fde047", "#a16207"),
    ("orange", "#fdba74", "#c2410c"),
    ("pink", "#f9a8d4", "#be185d"),
    ("purple", "#c4b5fd", "#6d28d9"),
    ("red", "#fca5a5", "#b91c1c"),
];

fn default_theme() -> String {
    "dark".to_string()
}

fn default_accent() -> String {
    "blue".to_string()
}

fn yes() -> bool {
    true
}

fn default_engine() -> String {
    "duckduckgo".to_string()
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            blocker: true,
            engine: default_engine(),
            custom_search: String::new(),
            theme: default_theme(),
            accent: default_accent(),
            strip_tracking: true,
            https_upgrade: true,
            shield_off: Vec::new(),
            site_zoom: Default::default(),
            startup: default_startup(),
            startup_url: String::new(),
        }
    }
}

/// One address-bar suggestion.
#[derive(Serialize, Clone, Debug)]
pub struct Suggestion {
    pub title: String,
    pub url: String,
    /// "bookmark" or "history"
    pub kind: &'static str,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Bookmark {
    pub id: u64,
    pub title: String,
    pub url: String,
    pub added: u64,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct HistoryEntry {
    pub id: u64,
    pub title: String,
    pub url: String,
    pub time: u64,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Download {
    pub id: u64,
    pub name: String,
    pub path: String,
    pub url: String,
    pub time: u64,
    pub ok: bool,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct SavedTab {
    pub url: String,
    pub title: String,
    #[serde(default)]
    pub pinned: bool,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct TabSet {
    pub id: u64,
    pub name: String,
    pub saved: u64,
    pub tabs: Vec<SavedTab>,
}

const MAX_HISTORY: usize = 5000;
const MAX_DOWNLOADS: usize = 500;
const MAX_SETS: usize = 100;

/// Where we keep our files, e.g. ~/.config/lite-browser on Linux or
/// %APPDATA%\lite-browser on Windows.
pub fn data_dir() -> PathBuf {
    let dir = dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("lite-browser");
    let _ = fs::create_dir_all(&dir);
    dir
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

pub struct Store {
    dir: PathBuf,
    /// False in unit tests: nothing is written to disk.
    persist: bool,
    pub settings: Settings,
    pub bookmarks: Vec<Bookmark>,
    /// Oldest first.
    pub history: Vec<HistoryEntry>,
    pub downloads: Vec<Download>,
    pub sets: Vec<TabSet>,
    history_dirty: bool,
    last_id: u64,
    /// Live facts the internal pages want to show. The app keeps these current.
    pub ui_tabs_open: usize,
    pub ui_blocker: bool,
    pub ui_tabs: Vec<TabInfo>,
    /// Result of the last import (shown on the Settings page).
    pub import_note: String,
}

impl Store {
    pub fn load(dir: PathBuf) -> Store {
        let read = |name: &str| fs::read_to_string(dir.join(name)).ok();
        fn parse<T: DeserializeOwned + Default>(text: Option<String>) -> T {
            text.and_then(|t| serde_json::from_str(&t).ok())
                .unwrap_or_default()
        }
        let settings: Settings = parse(read("settings.json"));
        let mut store = Store {
            persist: true,
            ui_blocker: settings.blocker,
            settings,
            bookmarks: parse(read("bookmarks.json")),
            history: parse(read("history.json")),
            downloads: parse(read("downloads.json")),
            sets: parse(read("sets.json")),
            history_dirty: false,
            last_id: 0,
            ui_tabs_open: 0,
            ui_tabs: Vec::new(),
            import_note: String::new(),
            dir,
        };
        store.last_id = store
            .bookmarks
            .iter()
            .map(|b| b.id)
            .chain(store.history.iter().map(|h| h.id))
            .chain(store.downloads.iter().map(|d| d.id))
            .chain(store.sets.iter().map(|s| s.id))
            .max()
            .unwrap_or(0);
        store
    }

    #[cfg(test)]
    pub fn in_memory() -> Store {
        let mut store = Store::load(PathBuf::from("."));
        store.persist = false;
        store.settings = Settings::default();
        store.bookmarks.clear();
        store.history.clear();
        store.downloads.clear();
        store.sets.clear();
        store.last_id = 0;
        store
    }

    pub fn dir_display(&self) -> String {
        self.dir.display().to_string()
    }

    fn write<T: Serialize>(&self, name: &str, value: &T) {
        if !self.persist {
            return;
        }
        if let Ok(text) = serde_json::to_string(value) {
            let _ = fs::write(self.dir.join(name), text);
        }
    }

    /// Unique, increasing ids (based on the clock so they stay unique across runs).
    fn new_id(&mut self) -> u64 {
        let id = (now_secs() * 1000).max(self.last_id + 1);
        self.last_id = id;
        id
    }

    // ----- settings and search ---------------------------------------------

    pub fn save_settings(&self) {
        self.write("settings.json", &self.settings);
    }

    fn search_template(&self) -> &str {
        if self.settings.engine == "custom" && valid_custom_search(&self.settings.custom_search) {
            &self.settings.custom_search
        } else {
            engine(&self.settings.engine).search
        }
    }

    pub fn search_url(&self, query: &str) -> String {
        self.search_template().replace("%s", &percent_encode(query))
    }

    pub fn home_url(&self) -> String {
        if self.settings.engine == "custom" && valid_custom_search(&self.settings.custom_search) {
            origin_of(&self.settings.custom_search)
        } else {
            engine(&self.settings.engine).home.to_string()
        }
    }

    pub fn set_engine(&mut self, key: &str) {
        if ENGINES.iter().any(|e| e.key == key)
            || (key == "custom" && valid_custom_search(&self.settings.custom_search))
        {
            self.settings.engine = key.to_string();
            self.save_settings();
        }
    }

    fn background_file(&self) -> PathBuf {
        self.dir.join("background.jpg")
    }

    pub fn has_background(&self) -> bool {
        self.persist && self.background_file().is_file()
    }

    pub fn set_background(&mut self, jpeg: &[u8]) {
        if self.persist && !jpeg.is_empty() && jpeg.len() < 9_000_000 {
            let _ = fs::write(self.background_file(), jpeg);
        }
    }

    pub fn clear_background(&mut self) {
        if self.persist {
            let _ = fs::remove_file(self.background_file());
        }
    }

    /// The photo as a `data:` URL (only the new-tab page asks for it).
    pub fn background_data_url(&self) -> Option<String> {
        if !self.persist {
            return None;
        }
        let bytes = fs::read(self.background_file()).ok()?;
        Some(format!("data:image/jpeg;base64,{}", crate::b64::encode(&bytes)))
    }

    pub fn site_zoom(&self, host: &str) -> Option<f64> {
        self.settings.site_zoom.get(host).copied()
    }

    pub fn set_site_zoom(&mut self, host: &str, zoom: f64) {
        if host.is_empty() || !(0.25..=5.0).contains(&zoom) {
            return;
        }
        if (zoom - 1.0).abs() < 0.001 {
            self.settings.site_zoom.remove(host);
        } else if self.settings.site_zoom.len() < 500 || self.settings.site_zoom.contains_key(host) {
            self.settings.site_zoom.insert(host.to_string(), zoom);
        }
        self.save_settings();
    }

    pub fn set_startup(&mut self, mode: &str, url: &str) {
        let url = url.trim();
        match mode {
            "last" | "newtab" => self.settings.startup = mode.to_string(),
            "url" if crate::urls::is_web_url(url) && url.len() <= 500 => {
                self.settings.startup = "url".to_string();
                self.settings.startup_url = url.to_string();
            }
            _ => return,
        }
        self.save_settings();
    }

    /// Add a bookmark unless the address is already saved. Only web addresses.
    pub fn bookmark_add(&mut self, title: &str, url: &str) -> bool {
        if !crate::urls::is_web_url(url)
            || url.len() > 2000
            || self.bookmarks.len() >= 10_000
            || self.bookmarks.iter().any(|b| b.url == url)
        {
            return false;
        }
        let id = self.new_id();
        self.bookmarks.push(Bookmark {
            id,
            title: title.trim().chars().take(300).collect(),
            url: url.to_string(),
            added: now_secs(),
        });
        self.write("bookmarks.json", &self.bookmarks);
        true
    }

    /// Everything worth moving to another computer, as one JSON text.
    pub fn export_backup(&self) -> String {
        serde_json::to_string_pretty(&serde_json::json!({
            "app": "lite-browser",
            "version": 1,
            "exported": now_secs(),
            "bookmarks": self.bookmarks.iter().map(|b| serde_json::json!({"title": b.title, "url": b.url})).collect::<Vec<_>>(),
            "sets": self.sets.iter().map(|s| serde_json::json!({"name": s.name, "tabs": s.tabs})).collect::<Vec<_>>(),
            "settings": {
                "theme": self.settings.theme,
                "accent": self.settings.accent,
                "engine": self.settings.engine,
                "custom_search": self.settings.custom_search,
                "strip_tracking": self.settings.strip_tracking,
                "https_upgrade": self.settings.https_upgrade,
                "shield_off": self.settings.shield_off,
                "site_zoom": self.settings.site_zoom,
                "startup": self.settings.startup,
                "startup_url": self.settings.startup_url,
            },
        }))
        .unwrap_or_default()
    }

    /// Merge a backup made by `export_backup`. Every value is re-checked; nothing
    /// in the file is trusted. Returns a sentence for the user.
    pub fn import_backup(&mut self, text: &str) -> Result<String, String> {
        let v: serde_json::Value = serde_json::from_str(text)
            .map_err(|_| "That file is not a Lite Browser backup.".to_string())?;
        if v["app"] != "lite-browser" {
            return Err("That file is not a Lite Browser backup.".to_string());
        }
        let (mut marks, mut sets) = (0, 0);
        for b in v["bookmarks"].as_array().into_iter().flatten() {
            if self.bookmark_add(b["title"].as_str().unwrap_or(""), b["url"].as_str().unwrap_or("")) {
                marks += 1;
            }
        }
        for s in v["sets"].as_array().into_iter().flatten() {
            let name = s["name"].as_str().unwrap_or("").trim().to_string();
            if self.sets.iter().any(|x| x.name == name) {
                continue;
            }
            let tabs: Vec<SavedTab> = s["tabs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|t| {
                    let url = t["url"].as_str()?;
                    crate::urls::is_web_url(url).then(|| SavedTab {
                        url: url.to_string(),
                        title: t["title"].as_str().unwrap_or("").chars().take(300).collect(),
                        pinned: false,
                    })
                })
                .take(200)
                .collect();
            if !tabs.is_empty() {
                self.set_save(&name, tabs);
                sets += 1;
            }
        }
        let st = &v["settings"];
        if let Some(x) = st["theme"].as_str() {
            self.set_theme(x);
        }
        if let Some(x) = st["accent"].as_str() {
            self.set_accent(x);
        }
        if let Some(x) = st["custom_search"].as_str() {
            if !x.is_empty() {
                self.set_custom_search(x);
            }
        }
        if let Some(x) = st["engine"].as_str() {
            self.set_engine(x);
        }
        for key in ["strip_tracking", "https_upgrade"] {
            if let Some(on) = st[key].as_bool() {
                self.set_privacy(key, on);
            }
        }
        for h in st["shield_off"].as_array().into_iter().flatten().filter_map(|h| h.as_str()) {
            self.set_shield_off(h, true);
        }
        if let Some(map) = st["site_zoom"].as_object() {
            for (host, z) in map {
                if let Some(z) = z.as_f64() {
                    self.set_site_zoom(&host.to_ascii_lowercase(), z);
                }
            }
        }
        if let Some(mode) = st["startup"].as_str() {
            self.set_startup(mode, st["startup_url"].as_str().unwrap_or(""));
        }
        Ok(format!("Imported {marks} bookmarks and {sets} saved tab sets, and your settings."))
    }

    pub fn set_theme(&mut self, theme: &str) {
        if THEMES.contains(&theme) {
            self.settings.theme = theme.to_string();
            self.save_settings();
        }
    }

    pub fn set_accent(&mut self, key: &str) {
        if ACCENTS.iter().any(|a| a.0 == key) {
            self.settings.accent = key.to_string();
            self.save_settings();
        }
    }

    /// The theme as the small JSON object the pages apply to themselves.
    pub fn theme_json(&self) -> String {
        let (_, dark, light) = ACCENTS
            .iter()
            .find(|a| a.0 == self.settings.accent)
            .copied()
            .unwrap_or(ACCENTS[0]);
        serde_json::json!({
            "theme": self.settings.theme,
            "accent": self.settings.accent,
            "ad": dark,
            "al": light,
        })
        .to_string()
    }

    pub fn set_privacy(&mut self, key: &str, on: bool) {
        match key {
            "strip_tracking" => self.settings.strip_tracking = on,
            "https_upgrade" => self.settings.https_upgrade = on,
            _ => return,
        }
        self.save_settings();
    }

    pub fn shield_is_off(&self, host: &str) -> bool {
        self.settings.shield_off.iter().any(|h| h == host)
    }

    /// Switch the blocker off/on for one site. Returns the new list.
    pub fn set_shield_off(&mut self, host: &str, off: bool) {
        let host = host.trim().to_ascii_lowercase();
        if host.is_empty() || host.len() > 253 {
            return;
        }
        self.settings.shield_off.retain(|h| *h != host);
        if off {
            self.settings.shield_off.push(host);
            self.settings.shield_off.sort();
            self.settings.shield_off.truncate(500);
        }
        self.save_settings();
    }

    /// Up to `limit` address-bar suggestions: bookmarks first, then recent history.
    pub fn suggest(&self, query: &str, limit: usize) -> Vec<Suggestion> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        let mut found: Vec<(u32, Suggestion)> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut consider = |title: &str, url: &str, kind: &'static str, base: u32| {
            let (lt, lu) = (title.to_lowercase(), url.to_lowercase());
            if !lt.contains(&q) && !lu.contains(&q) {
                return;
            }
            if !seen.insert(url.to_string()) || !seen.insert(format!("t:{lt}")) {
                return;
            }
            let bare = lu.split_once("://").map_or(lu.as_str(), |x| x.1);
            let bare = bare.strip_prefix("www.").unwrap_or(bare);
            let mut score = base;
            if bare.starts_with(&q) {
                score += 3;
            }
            if lt.starts_with(&q) {
                score += 1;
            }
            found.push((score, Suggestion { title: title.to_string(), url: url.to_string(), kind }));
        };
        for b in self.bookmarks.iter().rev() {
            consider(&b.title, &b.url, "bookmark", 2);
        }
        for h in self.history.iter().rev() {
            consider(&h.title, &h.url, "history", 0);
        }
        // Stable sort: equal scores keep the newest first.
        found.sort_by(|a, b| b.0.cmp(&a.0));
        found.into_iter().take(limit).map(|x| x.1).collect()
    }

    pub fn set_custom_search(&mut self, url: &str) {
        let url = url.trim();
        if valid_custom_search(url) {
            self.settings.custom_search = url.to_string();
            self.settings.engine = "custom".to_string();
            self.save_settings();
        }
    }

    // ----- bookmarks ----------------------------------------------------------

    pub fn is_bookmarked(&self, url: &str) -> bool {
        self.bookmarks.iter().any(|b| b.url == url)
    }

    /// Add the page, or remove it if it is already bookmarked. Returns the new state.
    pub fn toggle_bookmark(&mut self, url: &str, title: &str) -> bool {
        if let Some(pos) = self.bookmarks.iter().position(|b| b.url == url) {
            self.bookmarks.remove(pos);
            self.write("bookmarks.json", &self.bookmarks);
            return false;
        }
        let id = self.new_id();
        self.bookmarks.push(Bookmark {
            id,
            title: title.trim().to_string(),
            url: url.to_string(),
            added: now_secs(),
        });
        self.write("bookmarks.json", &self.bookmarks);
        true
    }

    pub fn bookmark_remove(&mut self, id: u64) {
        self.bookmarks.retain(|b| b.id != id);
        self.write("bookmarks.json", &self.bookmarks);
    }

    // ----- history ------------------------------------------------------------

    /// Record a page visit. Reloading the same page within 30 seconds only
    /// refreshes the last entry instead of adding a duplicate.
    pub fn history_visit(&mut self, url: &str, title: &str) {
        let now = now_secs();
        if let Some(last) = self.history.last_mut() {
            if last.url == url && now.saturating_sub(last.time) < 30 {
                last.time = now;
                if !title.is_empty() {
                    last.title = title.to_string();
                }
                self.history_dirty = true;
                return;
            }
        }
        let id = self.new_id();
        self.history.push(HistoryEntry {
            id,
            title: title.trim().to_string(),
            url: url.to_string(),
            time: now,
        });
        if self.history.len() > MAX_HISTORY {
            let extra = self.history.len() - MAX_HISTORY;
            self.history.drain(..extra);
        }
        self.history_dirty = true;
    }

    /// A page's title often arrives just after the visit was recorded.
    pub fn history_retitle(&mut self, url: &str, title: &str) {
        let title = title.trim();
        if title.is_empty() {
            return; // WebKit resets the title to "" on navigation: never blank a good one
        }
        if let Some(last) = self.history.last_mut() {
            if last.url == url && last.title != title {
                last.title = title.to_string();
                self.history_dirty = true;
            }
        }
    }

    pub fn history_remove(&mut self, id: u64) {
        self.history.retain(|h| h.id != id);
        self.history_dirty = true;
    }

    pub fn history_clear(&mut self) {
        self.history.clear();
        self.history_dirty = true;
    }

    /// Write history to disk if it changed (called every few seconds and on exit).
    pub fn flush(&mut self) {
        if self.history_dirty {
            self.write("history.json", &self.history);
            self.history_dirty = false;
        }
    }

    // ----- downloads ----------------------------------------------------------

    pub fn download_add(&mut self, name: &str, path: &str, url: &str, ok: bool) {
        // Some webview backends report one finished download twice. A real second
        // download never reuses the same file path (unique_path picks a new name).
        let now = now_secs();
        if !path.is_empty()
            && self
                .downloads
                .last()
                .is_some_and(|d| d.path == path && d.url == url && now.saturating_sub(d.time) < 10)
        {
            return;
        }
        let id = self.new_id();
        self.downloads.push(Download {
            id,
            name: name.to_string(),
            path: path.to_string(),
            url: url.to_string(),
            time: now_secs(),
            ok,
        });
        if self.downloads.len() > MAX_DOWNLOADS {
            let extra = self.downloads.len() - MAX_DOWNLOADS;
            self.downloads.drain(..extra);
        }
        self.write("downloads.json", &self.downloads);
    }

    pub fn download_remove(&mut self, id: u64) {
        self.downloads.retain(|d| d.id != id);
        self.write("downloads.json", &self.downloads);
    }

    pub fn downloads_clear(&mut self) {
        self.downloads.clear();
        self.write("downloads.json", &self.downloads);
    }

    pub fn download_path(&self, id: u64) -> Option<PathBuf> {
        self.downloads
            .iter()
            .find(|d| d.id == id)
            .map(|d| PathBuf::from(&d.path))
    }

    // ----- saved sets of tabs -------------------------------------------------

    pub fn set_save(&mut self, name: &str, tabs: Vec<SavedTab>) {
        if tabs.is_empty() {
            return;
        }
        let name: String = name.trim().chars().take(60).collect();
        let name = if name.is_empty() {
            "Saved tabs".to_string()
        } else {
            name
        };
        let id = self.new_id();
        self.sets.push(TabSet {
            id,
            name,
            saved: now_secs(),
            tabs,
        });
        if self.sets.len() > MAX_SETS {
            self.sets.remove(0);
        }
        self.write("sets.json", &self.sets);
    }

    pub fn set_delete(&mut self, id: u64) {
        self.sets.retain(|s| s.id != id);
        self.write("sets.json", &self.sets);
    }

    pub fn set_get(&self, id: u64) -> Option<&TabSet> {
        self.sets.iter().find(|s| s.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_engines_and_home() {
        let mut s = Store::in_memory();
        assert_eq!(s.search_url("rust lang"), "https://duckduckgo.com/?q=rust+lang");
        assert_eq!(s.home_url(), "https://duckduckgo.com");
        s.set_engine("google");
        assert_eq!(s.search_url("a&b"), "https://www.google.com/search?q=a%26b");
        assert_eq!(s.home_url(), "https://www.google.com");
        s.set_engine("does-not-exist");
        assert_eq!(s.settings.engine, "google");
        s.set_engine("custom"); // refused: no valid custom address yet
        assert_eq!(s.settings.engine, "google");
    }

    #[test]
    fn custom_search_validation() {
        let mut s = Store::in_memory();
        s.set_custom_search("javascript:alert(%s)");
        assert_eq!(s.settings.engine, "duckduckgo");
        s.set_custom_search("https://example.com/no-placeholder");
        assert_eq!(s.settings.engine, "duckduckgo");
        s.set_custom_search("https://my engine.com/?q=%s");
        assert_eq!(s.settings.engine, "duckduckgo");
        s.set_custom_search("  https://example.org/find?term=%s  ");
        assert_eq!(s.settings.engine, "custom");
        assert_eq!(s.search_url("hi there"), "https://example.org/find?term=hi+there");
        assert_eq!(s.home_url(), "https://example.org");
    }

    #[test]
    fn bookmarks_toggle() {
        let mut s = Store::in_memory();
        assert!(s.toggle_bookmark("https://a.com", " A "));
        assert!(s.is_bookmarked("https://a.com"));
        assert_eq!(s.bookmarks[0].title, "A");
        assert!(!s.toggle_bookmark("https://a.com", "A"));
        assert!(!s.is_bookmarked("https://a.com"));
        s.toggle_bookmark("https://b.com", "B");
        let id = s.bookmarks[0].id;
        s.bookmark_remove(id);
        assert!(s.bookmarks.is_empty());
    }

    #[test]
    fn history_dedupes_and_retitles() {
        let mut s = Store::in_memory();
        s.history_visit("https://a.com", "");
        s.history_visit("https://a.com", "Page A"); // quick reload: same entry
        assert_eq!(s.history.len(), 1);
        assert_eq!(s.history[0].title, "Page A");
        s.history_visit("https://b.com", "");
        s.history_retitle("https://b.com", "Page B");
        assert_eq!(s.history.len(), 2);
        assert_eq!(s.history[1].title, "Page B");
        s.history_retitle("https://a.com", "wrong entry"); // not the latest: ignored
        s.history_retitle("https://b.com", "  "); // blank titles never overwrite
        assert_eq!(s.history.last().unwrap().title, "Page B");
        assert_eq!(s.history[0].title, "Page A");
        let id = s.history[0].id;
        s.history_remove(id);
        assert_eq!(s.history.len(), 1);
        s.history_clear();
        assert!(s.history.is_empty());
    }

    #[test]
    fn history_is_capped_and_ids_are_unique() {
        let mut s = Store::in_memory();
        for i in 0..(MAX_HISTORY + 50) {
            s.history_visit(&format!("https://site{i}.com"), "t");
        }
        assert_eq!(s.history.len(), MAX_HISTORY);
        let mut ids: Vec<u64> = s.history.iter().map(|h| h.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), MAX_HISTORY);
    }

    #[test]
    fn downloads_and_sets() {
        let mut s = Store::in_memory();
        s.download_add("a.zip", "/tmp/a.zip", "https://x.com/a.zip", true);
        s.download_add("a.zip", "/tmp/a.zip", "https://x.com/a.zip", true); // duplicate report
        let id = s.downloads[0].id;
        assert_eq!(s.download_path(id), Some(PathBuf::from("/tmp/a.zip")));
        assert_eq!(s.download_path(id + 1), None);
        s.download_remove(id);
        assert!(s.downloads.is_empty());

        let tab = |u: &str| SavedTab { url: u.into(), title: u.into(), pinned: false };
        s.set_save("   ", vec![]); // nothing to save
        assert!(s.sets.is_empty());
        s.set_save("   ", vec![tab("https://a.com"), tab("https://b.com")]);
        assert_eq!(s.sets[0].name, "Saved tabs");
        let id = s.sets[0].id;
        assert_eq!(s.set_get(id).unwrap().tabs.len(), 2);
        s.set_delete(id);
        assert!(s.set_get(id).is_none());
    }

    #[test]
    fn suggestions_prefer_bookmarks_and_address_starts() {
        let mut s = Store::in_memory();
        s.history_visit("https://news.example.com/story", "Story about rust");
        s.history_visit("https://rust-lang.org/", "Rust language");
        s.toggle_bookmark("https://docs.rs/", "Docs for rust crates");
        let got = s.suggest("rust", 5);
        assert_eq!(got.len(), 3);
        assert_eq!(got[0].url, "https://rust-lang.org/"); // address starts with the text
        assert!(got.iter().any(|x| x.kind == "bookmark"));
        assert!(s.suggest("   ", 5).is_empty());
        assert!(s.suggest("zzzz", 5).is_empty());
    }

    #[test]
    fn theme_accent_and_shield_settings_are_checked() {
        let mut s = Store::in_memory();
        s.set_theme("neon");
        assert_eq!(s.settings.theme, "dark");
        s.set_theme("light");
        s.set_accent("not-a-colour");
        assert_eq!(s.settings.accent, "blue");
        s.set_accent("pink");
        assert!(s.theme_json().contains("#f9a8d4"));
        s.set_shield_off("Example.com", true);
        s.set_shield_off("example.com", true);
        assert!(s.shield_is_off("example.com"));
        assert_eq!(s.settings.shield_off.len(), 1);
        s.set_shield_off("example.com", false);
        assert!(!s.shield_is_off("example.com"));
        s.set_privacy("https_upgrade", false);
        assert!(!s.settings.https_upgrade);
    }

    #[test]
    fn backup_round_trip_checks_everything() {
        let mut a = Store::in_memory();
        a.toggle_bookmark("https://example.com/", "Example");
        a.set_save("Work", vec![SavedTab { url: "https://a.com/".into(), title: "A".into(), pinned: false }]);
        a.set_theme("ocean");
        a.set_site_zoom("example.com", 1.5);
        a.set_startup("url", "https://start.example/");
        let text = a.export_backup();

        let mut b = Store::in_memory();
        let note = b.import_backup(&text).unwrap();
        assert!(note.contains("1 bookmarks") && note.contains("1 saved"));
        assert_eq!(b.settings.theme, "ocean");
        assert_eq!(b.site_zoom("example.com"), Some(1.5));
        assert_eq!(b.settings.startup_url, "https://start.example/");
        // importing twice adds nothing new
        assert!(b.import_backup(&text).unwrap().contains("0 bookmarks"));
        assert_eq!(b.bookmarks.len(), 1);

        // hostile / broken files are refused or sanitised
        assert!(b.import_backup("not json").is_err());
        assert!(b.import_backup(r#"{"app":"other"}"#).is_err());
        let evil = r#"{"app":"lite-browser","bookmarks":[{"title":"x","url":"javascript:alert(1)"},{"title":"y","url":"file:///etc/passwd"}],
            "settings":{"theme":"<script>","startup":"url","startup_url":"javascript:1","site_zoom":{"a.com":99}}}"#;
        b.import_backup(evil).unwrap();
        assert_eq!(b.bookmarks.len(), 1);
        assert_eq!(b.settings.theme, "ocean");
        assert_eq!(b.settings.startup_url, "https://start.example/");
        assert_eq!(b.site_zoom("a.com"), None);
    }
}
