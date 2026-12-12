// On Windows, release builds run as a normal window app (no black console
// window behind it). Debug builds keep the console so you can see error messages.
#![cfg_attr(all(not(debug_assertions), target_os = "windows"), windows_subsystem = "windows")]

//! lite-browser: a small, lightweight browser written in Rust.
//!
//! How it works (the big picture):
//!
//!   * `tao` creates the native window and runs the event loop.
//!   * `wry` gives us "webviews": the operating system's own web engine
//!     (WebView2 on Windows, WebKit on macOS and Linux) that renders pages.
//!   * The window holds ONE small webview for the toolbar (tabs + address bar,
//!     written in plain HTML/JS: see `ui.html`) and ONE webview per open tab.
//!   * The toolbar talks to Rust by sending JSON messages ("IPC"), and Rust
//!     talks back by running JavaScript in the toolbar.
//!   * To save RAM, tabs you haven't looked at for a while are SUSPENDED:
//!     their webview is destroyed (freeing its memory) and recreated from the
//!     saved URL when you come back to them.
//!
//! Reading tips for Rust beginners:
//!   * `enum` = "one of several possibilities". `match` = "handle each one".
//!   * `Option<T>` = "maybe a T": either `Some(value)` or `None`.
//!   * `let _ = something();` = "I know this can fail, and I don't care".
//!   * `&self` = a method that reads the struct, `&mut self` = one that changes it.

mod blocker;

use std::{
    fs,
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

use blocker::Blocker;
use serde::{Deserialize, Serialize};
use tao::{
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy},
    window::{Window, WindowBuilder},
};
use wry::{
    dpi::{LogicalPosition, LogicalSize},
    NewWindowResponse, PageLoadEvent, Rect, WebContext, WebView, WebViewBuilder,
};

// ---------------------------------------------------------------------------
// Settings you can tweak
// ---------------------------------------------------------------------------

/// Height of the toolbar (tab strip + address bar) in logical pixels.
/// Must match the two rows in `ui.html` (40px + 44px).
const TOOLBAR_HEIGHT: u32 = 84;

/// Page opened for new tabs.
const HOME_URL: &str = "https://duckduckgo.com";

/// Search engine used when you type something that isn't a web address.
const SEARCH_URL: &str = "https://duckduckgo.com/?q=";

/// A background tab is suspended after this many seconds without being viewed.
/// Override with the environment variable LITE_SUSPEND_SECS (handy for testing).
const DEFAULT_SUSPEND_SECS: u64 = 300;

// ---------------------------------------------------------------------------
// Messages
// ---------------------------------------------------------------------------

/// Everything that can wake up the main event loop from "outside".
#[derive(Debug)]
enum UserEvent {
    /// A message from the toolbar (the user clicked something).
    Toolbar(ToolbarMsg),
    /// A message from a web page (only a tiny, safe set: see `TabMsg`).
    Tab(u32, TabMsg),
    /// The main page of a tab started or finished loading. (Iframes don't
    /// trigger this, so the address bar never shows an ad iframe's address.)
    PageLoad { id: u32, started: bool, url: String },
    /// A page's title changed.
    TitleChanged(u32, String),
    /// A page asked to open a link in a new window (target="_blank").
    OpenInNewTab(String),
    /// Periodic timer used for suspending idle tabs and saving the session.
    Tick,
}

/// Messages the TOOLBAR may send. `serde` turns the JSON text from JavaScript
/// into one of these variants, for example {"cmd":"close_tab","id":3}.
#[derive(Debug, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
enum ToolbarMsg {
    Ready,
    NewTab,
    CloseTab { id: u32 },
    CloseTabActive,
    SwitchTab { id: u32 },
    NextTab,
    PrevTab,
    Navigate { input: String },
    Back,
    Forward,
    Reload,
    Home,
    ToggleBlocker,
}

/// Messages a WEB PAGE may send. Web pages are untrusted, so this list is
/// deliberately tiny: they can report their address and report keyboard
/// shortcuts, and that's all. Anything else fails to parse and is ignored.
#[derive(Debug, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
enum TabMsg {
    Url { url: String },
    Shortcut { action: Shortcut },
    /// "I stopped `n` requests to ad/tracker domains" (from blocker.js).
    Blocked { n: u32 },
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Shortcut {
    NewTab,
    CloseTab,
    FocusAddress,
    NextTab,
    PrevTab,
    Reload,
    Back,
    Forward,
}

/// JavaScript injected into the top frame of every page. It reports address
/// changes of single-page apps and forwards keyboard shortcuts, because once a
/// web page has keyboard focus, the toolbar can't see your key presses.
const TAB_INIT_SCRIPT: &str = r#"
(() => {
  const send = (m) => { try { window.ipc.postMessage(JSON.stringify(m)); } catch (_) {} };
  const reportUrl = () => send({ cmd: 'url', url: location.href });

  for (const fn of ['pushState', 'replaceState']) {
    const original = history[fn];
    history[fn] = function () { const r = original.apply(this, arguments); reportUrl(); return r; };
  }
  addEventListener('popstate', reportUrl);
  addEventListener('hashchange', reportUrl);

  addEventListener('keydown', (e) => {
    const mod = e.ctrlKey || e.metaKey;
    const key = (e.key || '').toLowerCase();
    let action = null;
    if (mod && key === 't') action = 'new_tab';
    else if (mod && key === 'w') action = 'close_tab';
    else if (mod && key === 'l') action = 'focus_address';
    else if ((mod && key === 'r') || e.key === 'F5') action = 'reload';
    else if (e.altKey && e.key === 'ArrowLeft') action = 'back';
    else if (e.altKey && e.key === 'ArrowRight') action = 'forward';
    else if (e.ctrlKey && e.key === 'Tab') action = e.shiftKey ? 'prev_tab' : 'next_tab';
    if (action) { e.preventDefault(); send({ cmd: 'shortcut', action }); }
  }, true);
})();
"#;

// ---------------------------------------------------------------------------
// Saved session (so your tabs come back next time)
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Default)]
struct Session {
    tabs: Vec<SavedTab>,
    active: usize,
}

#[derive(Serialize, Deserialize)]
struct SavedTab {
    url: String,
    title: String,
}

/// Where we keep our files, e.g. ~/.config/lite-browser on Linux.
fn data_dir() -> PathBuf {
    let dir = dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("lite-browser");
    let _ = fs::create_dir_all(&dir);
    dir
}

fn session_file() -> PathBuf {
    data_dir().join("session.json")
}

fn load_session() -> Session {
    fs::read_to_string(session_file())
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Saved settings
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize)]
struct Settings {
    /// Is the ad/tracker blocker on? (`default` = on, if the setting is missing)
    #[serde(default = "default_true")]
    blocker: bool,
}

fn default_true() -> bool {
    true
}

impl Default for Settings {
    fn default() -> Self {
        Settings { blocker: true }
    }
}

fn settings_file() -> PathBuf {
    data_dir().join("settings.json")
}

fn load_settings() -> Settings {
    fs::read_to_string(settings_file())
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save_settings(settings: &Settings) {
    if let Ok(text) = serde_json::to_string_pretty(settings) {
        let _ = fs::write(settings_file(), text);
    }
}

// ---------------------------------------------------------------------------
// Turning what you type into a URL
// ---------------------------------------------------------------------------

fn normalize_input(input: &str) -> String {
    let s = input.trim();
    if s.is_empty() {
        return HOME_URL.to_string();
    }
    if s.starts_with("http://") || s.starts_with("https://") || s == "about:blank" {
        return s.to_string();
    }
    let is_local = s.starts_with("localhost") || s.starts_with("127.0.0.1");
    let looks_like_address = !s.contains(' ') && (s.contains('.') || is_local);
    if looks_like_address {
        // Local servers usually don't have HTTPS.
        let scheme = if is_local { "http" } else { "https" };
        format!("{scheme}://{s}")
    } else {
        format!("{SEARCH_URL}{}", percent_encode(s))
    }
}

/// Minimal URL-encoding so search text is safe inside a query string.
fn percent_encode(text: &str) -> String {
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

fn is_web_url(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}

// ---------------------------------------------------------------------------
// The window + the place where webviews get attached
// ---------------------------------------------------------------------------

/// Wraps the window. On Linux, webviews live inside a GTK container, on
/// Windows and macOS they are child views of the window. This struct hides
/// that difference so the rest of the code doesn't care.
struct Host {
    window: Window,
    #[cfg(target_os = "linux")]
    fixed: gtk::Fixed,
}

impl Host {
    fn new(window: Window) -> Self {
        #[cfg(target_os = "linux")]
        {
            use gtk::prelude::*;
            use tao::platform::unix::WindowExtUnix;
            let fixed = gtk::Fixed::new();
            let vbox = window
                .default_vbox()
                .expect("the window has no GTK container");
            vbox.pack_start(&fixed, true, true, 0);
            fixed.show_all();
            Host { window, fixed }
        }
        #[cfg(not(target_os = "linux"))]
        {
            Host { window }
        }
    }

    /// Put a webview (described by `builder`) inside the window.
    fn attach(&self, builder: WebViewBuilder<'_>) -> wry::Result<WebView> {
        #[cfg(target_os = "linux")]
        {
            use wry::WebViewBuilderExtUnix;
            builder.build_gtk(&self.fixed)
        }
        #[cfg(not(target_os = "linux"))]
        {
            builder.build_as_child(&self.window)
        }
    }

    /// Current window size in logical pixels.
    fn size(&self) -> (u32, u32) {
        let s = self
            .window
            .inner_size()
            .to_logical::<u32>(self.window.scale_factor());
        (s.width, s.height)
    }

    fn toolbar_bounds(&self) -> Rect {
        let (w, _) = self.size();
        Rect {
            position: LogicalPosition::new(0, 0).into(),
            size: LogicalSize::new(w, TOOLBAR_HEIGHT).into(),
        }
    }

    fn content_bounds(&self) -> Rect {
        let (w, h) = self.size();
        Rect {
            position: LogicalPosition::new(0, TOOLBAR_HEIGHT).into(),
            size: LogicalSize::new(w, h.saturating_sub(TOOLBAR_HEIGHT)).into(),
        }
    }
}

// ---------------------------------------------------------------------------
// Tabs and the app itself
// ---------------------------------------------------------------------------

struct Tab {
    id: u32,
    url: String,
    title: String,
    /// `Some` = loaded and using memory. `None` = suspended (just a URL + title).
    webview: Option<WebView>,
    /// Last time this tab was on screen. Used to decide when to suspend it.
    last_active: Instant,
    /// How many ad/tracker requests were blocked on the current page.
    blocked: u32,
}

/// What we send to the toolbar so it can draw itself.
#[derive(Serialize)]
struct TabView<'a> {
    id: u32,
    title: &'a str,
    url: &'a str,
    active: bool,
    suspended: bool,
    blocked: u32,
}

#[derive(Serialize)]
struct UiState<'a> {
    tabs: Vec<TabView<'a>>,
    blocker: bool,
}

struct App {
    host: Host,
    /// Shared browser profile (cookies, logins, cache) stored on disk.
    web_context: WebContext,
    toolbar: WebView,
    proxy: EventLoopProxy<UserEvent>,
    /// Shared (`Rc`) because every tab's navigation handler needs to use it too.
    blocker: Rc<Blocker>,
    tabs: Vec<Tab>,
    active: u32,
    next_id: u32,
    suspend_after: Duration,
    /// True when the session on disk is out of date.
    dirty: bool,
}

impl App {
    fn new(window: Window, proxy: EventLoopProxy<UserEvent>) -> wry::Result<Self> {
        let host = Host::new(window);
        let mut web_context = WebContext::new(Some(data_dir().join("webdata")));

        let ipc_proxy = proxy.clone();
        let toolbar = host.attach(
            WebViewBuilder::new_with_web_context(&mut web_context)
                .with_bounds(host.toolbar_bounds())
                .with_html(include_str!("ui.html"))
                .with_ipc_handler(move |request| {
                    if let Ok(msg) = serde_json::from_str::<ToolbarMsg>(request.body()) {
                        let _ = ipc_proxy.send_event(UserEvent::Toolbar(msg));
                    }
                })
                // Don't let files dropped on the toolbar navigate it away.
                .with_drag_drop_handler(|_| true),
        )?;

        let suspend_secs = std::env::var("LITE_SUSPEND_SECS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(DEFAULT_SUSPEND_SECS);

        let blocker = Rc::new(Blocker::load(&data_dir(), load_settings().blocker));

        Ok(App {
            host,
            web_context,
            toolbar,
            proxy,
            blocker,
            tabs: Vec::new(),
            active: 0,
            next_id: 1,
            suspend_after: Duration::from_secs(suspend_secs),
            dirty: false,
        })
    }

    // ----- starting up ------------------------------------------------------

    /// Open the tabs given on the command line, or else restore last session.
    fn start(&mut self, urls_from_args: Vec<String>) {
        if !urls_from_args.is_empty() {
            for url in urls_from_args {
                self.open_tab(normalize_input(&url));
            }
            return;
        }

        let session = load_session();
        if session.tabs.is_empty() {
            self.open_tab(HOME_URL.to_string());
            return;
        }
        // Restored tabs start out suspended: no RAM is used until you look at them.
        for saved in session.tabs {
            let id = self.next_id;
            self.next_id += 1;
            self.tabs.push(Tab {
                id,
                url: saved.url,
                title: saved.title,
                webview: None,
                last_active: Instant::now(),
                blocked: 0,
            });
        }
        let idx = session.active.min(self.tabs.len() - 1);
        let id = self.tabs[idx].id;
        self.switch_tab(id);
    }

    // ----- building webviews ----------------------------------------------

    /// Create the actual web page view for a tab.
    fn spawn_webview(&mut self, id: u32, url: &str) -> wry::Result<WebView> {
        let bounds = self.host.content_bounds();
        let (p_ipc, p_nav, p_load, p_title, p_new) = (
            self.proxy.clone(),
            self.proxy.clone(),
            self.proxy.clone(),
            self.proxy.clone(),
            self.proxy.clone(),
        );
        let nav_blocker = Rc::clone(&self.blocker);

        let builder = WebViewBuilder::new_with_web_context(&mut self.web_context)
            .with_bounds(bounds)
            .with_url(url)
            .with_initialization_script_for_main_only(TAB_INIT_SCRIPT, true)
            .with_hotkeys_zoom(true)
            .with_back_forward_navigation_gestures(true)
            .with_ipc_handler(move |request| {
                if let Ok(msg) = serde_json::from_str::<TabMsg>(request.body()) {
                    let _ = p_ipc.send_event(UserEvent::Tab(id, msg));
                }
            })
            .with_navigation_handler(move |url| {
                // This runs for the main page AND for iframes.
                // 1) Refuse navigations to ad/tracker domains.
                if nav_blocker.url_blocked(&url) {
                    let _ = p_nav.send_event(UserEvent::Tab(id, TabMsg::Blocked { n: 1 }));
                    return false;
                }
                // 2) Only allow normal web content. This stops pages from
                //    opening file:// and other risky schemes.
                is_web_url(&url) || url.starts_with("about:") || url.starts_with("blob:")
            })
            .with_on_page_load_handler(move |event, url| {
                // Main page only (never iframes): keeps the address bar honest.
                let started = matches!(event, PageLoadEvent::Started);
                let _ = p_load.send_event(UserEvent::PageLoad { id, started, url });
            })
            .with_document_title_changed_handler(move |title| {
                let _ = p_title.send_event(UserEvent::TitleChanged(id, title));
            })
            .with_new_window_req_handler(move |url, _features| {
                // Links that want a new window become a new tab instead.
                let _ = p_new.send_event(UserEvent::OpenInNewTab(url));
                NewWindowResponse::Deny
            })
            .with_download_started_handler(|_url, path| {
                // Save downloads straight into the Downloads folder.
                if let (Some(dir), Some(name)) = (dirs::download_dir(), path.file_name()) {
                    *path = dir.join(name);
                }
                true
            });

        // Add the ad/tracker blocking script (to every frame) when it's turned on.
        let builder = match self.blocker.script() {
            Some(js) => builder.with_initialization_script(js),
            None => builder,
        };

        self.host.attach(builder)
    }

    // ----- tab operations ---------------------------------------------------

    fn index_of(&self, id: u32) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    fn open_tab(&mut self, url: String) {
        self.open_tab_with(url, true);
    }

    /// `focus_page` = give keyboard focus to the new page. We pass `false`
    /// when the address bar is about to take focus instead (focusing both in
    /// a row makes the page steal focus back and swallow your first keystroke).
    fn open_tab_with(&mut self, url: String, focus_page: bool) {
        let id = self.next_id;
        self.next_id += 1;
        self.tabs.push(Tab {
            id,
            url,
            title: String::new(),
            webview: None, // show_tab will create it
            last_active: Instant::now(),
            blocked: 0,
        });
        self.show_tab(id, focus_page);
    }

    fn switch_tab(&mut self, id: u32) {
        self.show_tab(id, true);
    }

    fn show_tab(&mut self, id: u32, focus_page: bool) {
        let Some(new_idx) = self.index_of(id) else {
            return;
        };

        // Hide the tab we're leaving.
        if let Some(old_idx) = self.index_of(self.active) {
            let old = &mut self.tabs[old_idx];
            old.last_active = Instant::now();
            if let Some(webview) = &old.webview {
                let _ = webview.set_visible(false);
            }
        }
        self.active = id;

        // Wake the new tab up if it was suspended (or brand new).
        if self.tabs[new_idx].webview.is_none() {
            let url = self.tabs[new_idx].url.clone();
            match self.spawn_webview(id, &url) {
                Ok(webview) => self.tabs[new_idx].webview = Some(webview),
                Err(err) => eprintln!("could not create tab: {err}"),
            }
        }

        let tab = &mut self.tabs[new_idx];
        tab.last_active = Instant::now();
        if let Some(webview) = &tab.webview {
            let _ = webview.set_visible(true);
            if focus_page {
                let _ = webview.focus();
            }
        }
        self.push_state();
    }

    fn close_tab(&mut self, id: u32) {
        let Some(idx) = self.index_of(id) else {
            return;
        };
        // Removing the tab drops its WebView, which destroys the page and frees memory.
        self.tabs.remove(idx);

        if self.tabs.is_empty() {
            self.open_tab(HOME_URL.to_string());
        } else if id == self.active {
            let next = self.tabs[idx.min(self.tabs.len() - 1)].id;
            self.switch_tab(next);
        } else {
            self.push_state();
        }
    }

    /// Move to the next (`step = 1`) or previous (`step = -1`) tab, wrapping around.
    fn cycle_tab(&mut self, step: i32) {
        let Some(idx) = self.index_of(self.active) else {
            return;
        };
        let count = self.tabs.len() as i32;
        let next = (idx as i32 + step).rem_euclid(count) as usize;
        let id = self.tabs[next].id;
        self.switch_tab(id);
    }

    fn navigate(&mut self, input: &str) {
        let url = normalize_input(input);
        let active = self.active;
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == active) {
            tab.url = url.clone();
            if let Some(webview) = &tab.webview {
                let _ = webview.load_url(&url);
                let _ = webview.focus();
            }
        }
        self.push_state();
    }

    /// The live webview of the tab you're looking at (if any).
    fn active_webview(&self) -> Option<&WebView> {
        self.tabs
            .iter()
            .find(|t| t.id == self.active)
            .and_then(|t| t.webview.as_ref())
    }

    fn focus_address_bar(&self) {
        let _ = self.toolbar.focus();
        let _ = self.toolbar.evaluate_script("window.focusAddress && window.focusAddress()");
    }

    // ----- memory saving ----------------------------------------------------

    /// Destroy the webviews of tabs that have been in the background too long.
    fn suspend_idle_tabs(&mut self) {
        let now = Instant::now();
        let active = self.active;
        let limit = self.suspend_after;
        let mut changed = false;
        for tab in &mut self.tabs {
            let idle = now.duration_since(tab.last_active);
            if tab.id != active && tab.webview.is_some() && idle >= limit {
                tab.webview = None; // <- this frees the page's memory
                changed = true;
            }
        }
        if changed {
            self.push_state();
        }
    }

    // ----- talking to the toolbar -------------------------------------------

    /// Send the current tab list to the toolbar so it can redraw.
    fn push_state(&mut self) {
        let state = UiState {
            tabs: self
                .tabs
                .iter()
                .map(|t| TabView {
                    id: t.id,
                    title: &t.title,
                    url: &t.url,
                    active: t.id == self.active,
                    suspended: t.webview.is_none(),
                    blocked: t.blocked,
                })
                .collect(),
            blocker: self.blocker.enabled(),
        };
        if let Ok(json) = serde_json::to_string(&state) {
            let _ = self
                .toolbar
                .evaluate_script(&format!("window.setState && window.setState({json})"));
        }
        self.dirty = true;
    }

    fn save_session(&mut self) {
        let session = Session {
            tabs: self
                .tabs
                .iter()
                .map(|t| SavedTab {
                    url: t.url.clone(),
                    title: t.title.clone(),
                })
                .collect(),
            active: self.index_of(self.active).unwrap_or(0),
        };
        if let Ok(text) = serde_json::to_string_pretty(&session) {
            let _ = fs::write(session_file(), text);
        }
        self.dirty = false;
    }

    fn layout(&self) {
        let _ = self.toolbar.set_bounds(self.host.toolbar_bounds());
        for tab in &self.tabs {
            if let Some(webview) = &tab.webview {
                let _ = webview.set_bounds(self.host.content_bounds());
            }
        }
    }

    // ----- handling events --------------------------------------------------

    fn on_user_event(&mut self, event: UserEvent) {
        match event {
            UserEvent::Toolbar(msg) => self.on_toolbar(msg),
            UserEvent::Tab(id, msg) => self.on_tab_msg(id, msg),
            UserEvent::PageLoad { id, started, url } => {
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
                    if is_web_url(&url) || url == "about:blank" {
                        tab.url = url;
                    }
                    if started {
                        tab.blocked = 0; // new page, fresh counter
                    }
                    self.push_state();
                }
            }
            UserEvent::TitleChanged(id, title) => {
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
                    tab.title = title;
                    self.push_state();
                }
            }
            UserEvent::OpenInNewTab(url) => {
                if is_web_url(&url) {
                    self.open_tab(url);
                }
            }
            UserEvent::Tick => {
                self.suspend_idle_tabs();
                if self.dirty {
                    self.save_session();
                }
            }
        }
    }

    fn on_toolbar(&mut self, msg: ToolbarMsg) {
        match msg {
            ToolbarMsg::Ready => self.push_state(),
            ToolbarMsg::NewTab => self.new_tab_and_focus_address(),
            ToolbarMsg::CloseTab { id } => self.close_tab(id),
            ToolbarMsg::CloseTabActive => self.close_tab(self.active),
            ToolbarMsg::SwitchTab { id } => self.switch_tab(id),
            ToolbarMsg::NextTab => self.cycle_tab(1),
            ToolbarMsg::PrevTab => self.cycle_tab(-1),
            ToolbarMsg::Navigate { input } => self.navigate(&input),
            ToolbarMsg::Back => self.go_back(),
            ToolbarMsg::Forward => self.go_forward(),
            ToolbarMsg::Reload => self.reload(),
            ToolbarMsg::Home => self.navigate(HOME_URL),
            ToolbarMsg::ToggleBlocker => self.toggle_blocker(),
        }
    }

    /// Turn the blocker on/off. The blocking script is baked into each page
    /// when it's created, so we destroy all pages and re-create the one you
    /// are looking at (the others are rebuilt lazily when you switch to them).
    fn toggle_blocker(&mut self) {
        let on = !self.blocker.enabled();
        self.blocker.set_enabled(on);
        save_settings(&Settings { blocker: on });
        for tab in &mut self.tabs {
            tab.webview = None;
            tab.blocked = 0;
        }
        self.show_tab(self.active, true);
    }

    fn on_tab_msg(&mut self, id: u32, msg: TabMsg) {
        // Ignore anything from tabs that aren't the one on screen.
        if id != self.active {
            return;
        }
        match msg {
            TabMsg::Url { url } => {
                if is_web_url(&url) {
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
                        tab.url = url;
                        self.push_state();
                    }
                }
            }
            TabMsg::Blocked { n } => {
                // A page could lie about this, so keep it within reason.
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
                    tab.blocked = tab.blocked.saturating_add(n.min(1000));
                    self.push_state();
                }
            }
            TabMsg::Shortcut { action } => match action {
                Shortcut::NewTab => self.new_tab_and_focus_address(),
                Shortcut::CloseTab => self.close_tab(id),
                Shortcut::FocusAddress => self.focus_address_bar(),
                Shortcut::NextTab => self.cycle_tab(1),
                Shortcut::PrevTab => self.cycle_tab(-1),
                Shortcut::Reload => self.reload(),
                Shortcut::Back => self.go_back(),
                Shortcut::Forward => self.go_forward(),
            },
        }
    }

    fn new_tab_and_focus_address(&mut self) {
        // Start on a blank page: nothing is loading, so nothing can interrupt
        // you while you start typing in the address bar.
        self.open_tab_with("about:blank".to_string(), false);
        self.focus_address_bar();
    }

    fn go_back(&self) {
        if let Some(webview) = self.active_webview() {
            let _ = webview.evaluate_script("history.back()");
        }
    }

    fn go_forward(&self) {
        if let Some(webview) = self.active_webview() {
            let _ = webview.evaluate_script("history.forward()");
        }
    }

    fn reload(&self) {
        if let Some(webview) = self.active_webview() {
            let _ = webview.reload();
        }
    }
}

// ---------------------------------------------------------------------------
// main: set everything up and run forever
// ---------------------------------------------------------------------------

fn main() -> wry::Result<()> {
    // The event loop is the heart of any GUI app: it waits for things to
    // happen (clicks, resizes, our own messages) and hands them to us.
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let window = WindowBuilder::new()
        .with_title("lite-browser")
        .with_inner_size(LogicalSize::new(1200.0, 800.0))
        .build(&event_loop)
        .expect("could not create the window");

    let mut app = App::new(window, proxy.clone())?;
    app.start(std::env::args().skip(1).collect());

    // A background thread that pokes the event loop every 15 seconds.
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(15));
        if proxy.send_event(UserEvent::Tick).is_err() {
            break; // the app has exited
        }
    });

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait; // sleep until something happens

        match event {
            Event::UserEvent(user_event) => app.on_user_event(user_event),
            Event::WindowEvent {
                event: WindowEvent::Resized(_),
                ..
            } => app.layout(),
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                app.save_session();
                *control_flow = ControlFlow::Exit;
            }
            _ => {}
        }
    });
}
